//! The portal owns the screen share. Closing the socket ends the helper and its session (issue 6357).
use crate::linux;
use crate::rect::Rect;
use crate::win::monitors::MonitorInfo;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub struct Stream {
    socket: UnixStream,
    child: Child,
    bounds: Rect,
    crop: Rect,
    first: Option<Vec<u8>>,
}

fn monitor(area: Rect, displays: &[MonitorInfo]) -> Option<Rect> {
    if area.is_empty() { return None; }
    displays.iter().map(|m| m.rect).find(|r| r.intersect(&area) == area)
}

fn frame_rect(width: u32, height: u32) -> io::Result<Rect> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 128 * 1024 * 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Rect::new(0, 0, width as i32, height as i32))
}

// Mutter may send a monitor-sized buffer with the rest of the window's surface fully transparent.
// Keep even completely black pixels. Only the alpha channel identifies the unused rows and columns.
fn window_rect(bounds: Rect, pixels: &[u8]) -> Option<Rect> {
    let stride = bounds.width() as usize * 4;
    let (mut l, mut t, mut r, mut b) = (bounds.right, bounds.bottom, 0, 0);
    for (y, row) in pixels.chunks_exact(stride).enumerate() {
        let mut cols = row.as_chunks::<4>().0.iter();
        if let Some(first) = cols.position(|p| p[3] != 0) {
            l = l.min(first as i32);
            t = t.min(y as i32);
            let end = cols.rposition(|p| p[3] != 0).map_or(first + 1, |i| first + i + 2);
            r = r.max(end as i32);
            b = y as i32 + 1;
        }
    }
    (l < r && t < b).then(|| Rect::new(l, t, r, b))
}

impl Stream {
    pub fn open(area: Rect, stop: &AtomicBool) -> io::Result<Self> {
        let displays = linux::displays();
        let screen = monitor(area, &displays)
            .ok_or_else(|| io::Error::other("a portal recording must be inside one monitor"))?;
        let args = [screen.left, screen.top, screen.width(), screen.height(), area.left - screen.left, area.top - screen.top,
            area.width(), area.height(), displays.len() as i32].map(|v| v.to_string());
        let stream = Self::connect(&args, stop)?;
        if stream.size() != (area.width(), area.height()) {
            return Err(io::Error::other("the recording size changed"));
        }
        Ok(stream)
    }

    pub fn window(stop: &AtomicBool, recording: bool) -> io::Result<Self> {
        let kind = if recording { "record" } else { "still" };
        let mut stream = Self::connect(&["window".into(), kind.into()], stop)?;
        let frame = stream.read()?;
        stream.crop = window_rect(stream.bounds, &frame).ok_or_else(|| io::Error::other("the window is empty"))?;
        stream.first = Some(frame);
        Ok(stream)
    }

    pub fn size(&self) -> (i32, i32) { (self.crop.width(), self.crop.height()) }

    fn connect(args: &[String], stop: &AtomicBool) -> io::Result<Self> {
        let (socket, peer) = UnixStream::pair()?;
        socket.set_read_timeout(Some(Duration::from_millis(150)))?;
        let child = linux::command("gjs")
            .args(["-c", concat!(include_str!("portal.js"), "\n", include_str!("screencast.js"))])
            .args(args)
            .stdin(OwnedFd::from(peer.try_clone()?)).stdout(OwnedFd::from(peer)).spawn()?;
        let mut stream = Self { socket, child, bounds: Rect::default(), crop: Rect::default(), first: None };
        let start = Instant::now();
        let mut ready = [0; 8];
        let mut have = 0;
        while !stop.load(Ordering::Relaxed) && start.elapsed() < Duration::from_secs(100) {
            match stream.socket.read(&mut ready[have..]) {
                Ok(0) => break,
                Ok(n) => {
                    have += n;
                    if have < ready.len() { continue; }
                    let [a, b, c, d, e, f, g, h] = ready;
                    stream.bounds = frame_rect(u32::from_le_bytes([a, b, c, d]), u32::from_le_bytes([e, f, g, h]))?;
                    stream.crop = stream.bounds;
                    stream.socket.set_read_timeout(Some(Duration::from_secs(3)))?;
                    stream.socket.set_write_timeout(Some(Duration::from_secs(1)))?;
                    return Ok(stream);
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => {}
                _ => break,
            }
        }
        Err(io::Error::other("the desktop did not start the recording"))
    }

    pub fn frame(&mut self) -> io::Result<Vec<u8>> {
        let mut bytes = match self.first.take() { Some(first) => first, None => self.read()? };
        if self.crop != self.bounds {
            let (w, h) = self.size();
            let stride = self.bounds.width() as usize * 4;
            let row = w as usize * 4;
            for y in 0..h as usize {
                let from = (self.crop.top as usize + y) * stride + self.crop.left as usize * 4;
                bytes.copy_within(from..from + row, y * row);
            }
            bytes.truncate(row * h as usize);
        }
        Ok(bytes)
    }

    fn read(&mut self) -> io::Result<Vec<u8>> {
        let size = self.bounds.width() as usize * self.bounds.height() as usize * 4;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(io::Error::other)?;
        bytes.resize(size, 0);
        self.socket.write_all(&[1])?;
        self.socket.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(Shutdown::Both);
        for _ in 0..25 {
            if self.child.try_wait().ok().flatten().is_some() { return; }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_fully_transparent_border_is_outside_the_window() {
        let mut pixels = [0u8; 7 * 4 * 4];
        let bounds = frame_rect(7, 4).unwrap();
        assert_eq!(window_rect(bounds, &pixels), None);
        pixels[(7 + 4) * 4 + 3] = 255;
        assert_eq!(window_rect(bounds, &pixels), Some(Rect::new(4, 1, 5, 2)));
        pixels[(14 + 2) * 4 + 3] = 1;
        pixels[(14 + 5) * 4 + 3] = 255;
        assert_eq!(window_rect(bounds, &pixels), Some(Rect::new(2, 1, 6, 3)));
        assert!(frame_rect(0, 1).is_err());
        assert!(frame_rect(u32::MAX, u32::MAX).is_err());
    }

    #[test]
    fn a_portal_stream_never_crops_a_second_monitor_by_mistake() {
        let screens = [Rect::new(0, 0, 800, 600), Rect::new(-1024, -200, 0, 568)]
            .map(|rect| MonitorInfo { rect, work: rect, primary: rect.left == 0, dpi: 96 });
        assert_eq!(monitor(Rect::new(-400, 0, 0, 500), &screens), Some(screens[1].rect));
        assert_eq!(monitor(Rect::new(-1, 0, 500, 300), &screens), None);
        assert_eq!(monitor(Rect::default(), &screens), None);
    }
}
