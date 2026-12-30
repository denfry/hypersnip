//! Use the desktop portal on Wayland, where an Xwayland root image would
//! be blank. On wlroots, grim can also supply frames for a recording (#6357).
use crate::linux::{self, x11};
use crate::rect::Rect;
use crate::win::monitors::MonitorInfo;
use super::frame::{Frame, Shot};
use super::geom::{Monitor, Win};
use std::process::Command;
use std::time::{Duration, Instant};

pub struct Captured {
    pub shot: Shot,
    pub monitors: Vec<Monitor>,
    pub windows: Vec<Win>,
    pub took: Duration,
}

pub fn monitors() -> Vec<Monitor> {
    linux::displays().into_iter().map(|m| Monitor { rect: m.rect, scale: m.dpi as f32 / 96. }).collect()
}

fn decode(bytes: &[u8]) -> Result<Frame, String> {
    let image = image::load_from_memory(bytes).map_err(|e| e.to_string())?.into_rgba8();
    let (width, height) = image.dimensions();
    let mut bgra = image.into_raw();
    for pixel in bgra.as_chunks_mut::<4>().0 { pixel.swap(0, 2); }
    Ok(Frame { width, height, bgra })
}

// grim takes logical coordinates. A selection can start or end between two logical pixels.
fn grim_area(area: Rect, dpi: u32) -> (Rect, Rect) {
    let scale = f64::from(dpi.max(1)) / 96.;
    let start = |v| (f64::from(v) / scale).floor() as i32;
    let end = |v| (f64::from(v) / scale).ceil() as i32;
    let logical = Rect::new(start(area.left), start(area.top), end(area.right), end(area.bottom));
    let x = (f64::from(logical.left) * scale).round() as i32;
    let y = (f64::from(logical.top) * scale).round() as i32;
    (logical, Rect::new(area.left - x, area.top - y, area.right - x, area.bottom - y))
}

fn wayland_picture(region: Option<Rect>) -> Result<Frame, String> {
    if linux::layer_shell() {
        let mut command = Command::new("grim");
        command.args(["-l", "0"]);
        let crop = region.map(|area| {
            let dpi = linux::displays().first().map_or(96, |m| m.dpi);
            let (r, crop) = grim_area(area, dpi);
            command.args(["-c", "-g", &format!("{},{} {}x{}", r.left, r.top, r.width(), r.height())]);
            crop
        });
        if let Ok(result) = command.arg("-").output() && result.status.success() {
            let frame = decode(&result.stdout)?;
            let bounds = Rect::new(0, 0, frame.width as i32, frame.height as i32);
            if let Some(crop) = crop && crop != bounds {
                let shot = Shot { parts: vec![(bounds, frame)], lights: Vec::new() };
                if bounds.intersect(&crop) != crop { return Err("the display size changed".into()); }
                return shot.crop(crop).ok_or_else(|| "could not crop the recording".into());
            }
            return Ok(frame);
        }
    }
    if region.is_some() { return Err("this desktop does not offer region recording through grim".into()); }
    let result = linux::command("gjs")
        .args(["-c", concat!(include_str!("portal.js"), "\n", include_str!("screenshot.js"))])
        .arg(linux::cache().join("gnome-capture"))
        .args([crate::text::screen_access(), crate::text::take_snip()])
        .output().map_err(|e| e.to_string())?;
    if !result.status.success() { return Err("the desktop declined screen capture".into()); }
    decode(&result.stdout)
}

// Wayland reports logical coordinates. A portal screenshot and grim can both return a scaled image.
// Scale shared edges once so two neighbouring monitors never duplicate or lose a column (#6357).
fn scale_layout(bounds: Rect, layout: &mut Vec<MonitorInfo>) -> f64 {
    let virtual_screen = layout.iter().fold(Rect::default(), |r, m| r.union(&m.rect));
    if !virtual_screen.is_empty() {
        let scale = f64::from(bounds.width()) / f64::from(virtual_screen.width());
        let delta = f64::from(virtual_screen.height()) * scale - f64::from(bounds.height());
        if (0.25..=8.0).contains(&scale) && delta.abs() < 1.5 {
            let x = |v| (f64::from(v - virtual_screen.left) * scale).round() as i32;
            let y = |v| (f64::from(v - virtual_screen.top) * f64::from(bounds.height()) / f64::from(virtual_screen.height())).round() as i32;
            let left = (f64::from(virtual_screen.left) * scale).round() as i32;
            let top = (f64::from(virtual_screen.top) * scale).round() as i32;
            for m in layout {
                let r = m.rect;
                m.rect = Rect::new(left + x(r.left), top + y(r.top), left + x(r.right), top + y(r.bottom));
                m.work = m.rect;
                m.dpi = (96. * scale).round() as u32;
            }
            return scale;
        }
    }
    *layout = vec![MonitorInfo { rect: bounds, work: bounds, primary: true, dpi: 96 }];
    1.
}

fn split(frame: Frame, mut layout: Vec<MonitorInfo>) -> (Shot, f64) {
    let rect = Rect::new(0, 0, frame.width as i32, frame.height as i32);
    let whole = Shot { parts: vec![(rect, frame)], lights: Vec::new() };
    let scale = scale_layout(rect, &mut layout);
    let min_x = layout.iter().map(|m| m.rect.left).min().unwrap_or(0);
    let min_y = layout.iter().map(|m| m.rect.top).min().unwrap_or(0);
    x11::remember(layout.clone());
    if layout.len() == 1 && layout[0].rect == rect { return (whole, scale); }
    let parts = layout.iter().filter_map(|m| {
        let r = m.rect;
        let area = Rect::new(r.left - min_x, r.top - min_y, r.right - min_x, r.bottom - min_y);
        Some((r, whole.crop(area)?))
    }).collect();
    (Shot { parts, lights: Vec::new() }, scale)
}

fn sway_tree() -> Option<serde_json::Value> {
    std::env::var_os("SWAYSOCK")?;
    let result = Command::new("swaymsg").args(["-r", "-t", "get_tree"]).output().ok()?;
    if !result.status.success() { return None; }
    serde_json::from_slice(&result.stdout).ok()
}

fn sway_rect(node: &serde_json::Value) -> Option<Rect> {
    let coordinate = |name: &str| i32::try_from(node["rect"][name].as_i64()?).ok();
    let (x, y) = (coordinate("x")?, coordinate("y")?);
    let rect = Rect::new(x, y, x.checked_add(coordinate("width")?)?, y.checked_add(coordinate("height")?)?);
    (!rect.is_empty()).then_some(rect)
}

// wl_output can report 2 for both 125 % and 200 %. The tree has the logical output size Sway
// actually used, in the same units as its windows. The scratchpad has no active output.
fn sway_layout(tree: &serde_json::Value) -> Option<Vec<MonitorInfo>> {
    let mut monitors = Vec::new();
    for node in tree["nodes"].as_array()? {
        if node["type"] == "output" && node["active"] == true {
            let rect = sway_rect(node)?;
            monitors.push(MonitorInfo { rect, work: rect, primary: monitors.is_empty(), dpi: 96 });
        }
    }
    (!monitors.is_empty()).then_some(monitors)
}

fn windows_in(tree: &serde_json::Value, scale: f64) -> Vec<Win> {
    use serde_json::Value;
    fn window(node: &Value, scale: f64) -> Option<Win> {
        if node["visible"] != true || !node["pid"].is_number() { return None; }
        let hwnd = isize::try_from(node["id"].as_u64()?).ok()?;
        let r = sway_rect(node)?;
        let px = |v| (f64::from(v) * scale).round() as i32;
        let rect = Rect::new(px(r.left), px(r.top), px(r.right), px(r.bottom));
        (!rect.is_empty()).then_some(Win { hwnd, rect })
    }
    fn visit(node: &Value, scale: f64, out: &mut Vec<Win>) {
        // Floating windows cover the tiles. In each list the last window is on top.
        for group in ["floating_nodes", "nodes"] {
            if let Some(children) = node[group].as_array() {
                for child in children.iter().rev() { visit(child, scale, out); }
            }
        }
        if let Some(w) = window(node, scale) { out.push(w); }
    }
    let mut windows = Vec::new();
    visit(tree, scale, &mut windows);
    windows
}

pub fn capture_all() -> Result<Captured, String> {
    let start = Instant::now();
    if linux::wayland() {
        let frame = wayland_picture(None)?;
        let tree = sway_tree();
        let layout = tree.as_ref().and_then(sway_layout).unwrap_or_else(linux::displays);
        let (shot, scale) = split(frame, layout);
        let windows = tree.as_ref().map(|t| windows_in(t, scale)).unwrap_or_default();
        if !linux::native_wayland() && let Some(d) = x11::Display::open() { super::place::sample(&d); }
        return Ok(Captured { shot, monitors: monitors(), windows, took: start.elapsed() });
    }
    let d = x11::Display::open().ok_or("no X11 display")?;
    x11::remember(d.monitors());
    let monitors = monitors();
    if monitors.is_empty() { return Err("no connected monitor".into()); }
    super::place::sample(&d);
    let mut shot = Shot::default();
    for monitor in &monitors {
        let frame = d.frame(monitor.rect).ok_or("could not read the X11 root window")?;
        shot.parts.push((monitor.rect, frame));
    }
    let windows = d.windows();
    Ok(Captured { shot, monitors, windows, took: start.elapsed() })
}

pub struct Grabber {
    display: Option<x11::Display>,
    stream: Option<linux::screencast::Stream>,
    area: Rect,
}

impl Grabber {
    pub fn new(area: Rect, stop: &std::sync::atomic::AtomicBool) -> Result<Self, String> {
        let display = if linux::wayland() { None } else { Some(x11::Display::open().ok_or("no X11 display")?) };
        let stream = if display.is_none() && !linux::layer_shell() {
            Some(linux::screencast::Stream::open(area, stop).map_err(|e| e.to_string())?)
        } else { None };
        Ok(Self { display, stream, area })
    }

    pub fn window(stop: &std::sync::atomic::AtomicBool, recording: bool) -> Result<(Rect, Self), String> {
        let stream = linux::screencast::Stream::window(stop, recording).map_err(|e| e.to_string())?;
        let (w, h) = stream.size();
        let area = Rect::new(0, 0, w, h);
        Ok((area, Self { display: None, stream: Some(stream), area }))
    }

    pub fn take(&mut self) -> Result<Vec<u8>, String> {
        if let Some(stream) = &mut self.stream { return stream.frame().map_err(|e| e.to_string()); }
        let frame = match &self.display {
            Some(d) => d.recording_frame(self.area).ok_or("the display is no longer available")?,
            None => wayland_picture(Some(self.area))?,
        };
        if (frame.width, frame.height) != (self.area.width() as u32, self.area.height() as u32) {
            return Err("the recording size changed".into());
        }
        Ok(frame.bgra)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_scaled_picture_keeps_the_edge_between_two_monitors() {
        let mut layout = vec![Rect::new(0, 0, 960, 720), Rect::new(-1024, -80, 0, 560)].into_iter()
            .map(|r| MonitorInfo { rect: r, work: r, primary: r.left == 0, dpi: 96 }).collect();
        assert_eq!(scale_layout(Rect::new(0, 0, 2480, 1000), &mut layout), 1.25);
        assert_eq!(layout[0].rect, Rect::new(0, 0, 1200, 900));
        assert_eq!(layout[1].rect, Rect::new(-1280, -100, 0, 700));
        assert_eq!(layout[0].dpi, 120);
    }

    #[test]
    fn sway_uses_the_logical_monitor_size_at_fractional_scale() {
        let tree = serde_json::json!({"nodes": [{"type":"output"}, {"type":"output", "active":true,
            "rect":{"x":0, "y":0, "width":1440, "height":960},
            "nodes":[{"id":5, "visible":true, "pid":2, "rect":{"x":110,"y":144,"width":600,"height":750}}]}]});
        let mut layout = sway_layout(&tree).unwrap();
        assert_eq!(layout.len(), 1);
        let scale = scale_layout(Rect::new(0, 0, 1800, 1200), &mut layout);
        assert_eq!(layout[0].dpi, 120);
        assert_eq!(windows_in(&tree, scale)[0].rect, Rect::new(138, 180, 888, 1118));
    }

    #[test]
    fn on_sway_only_visible_windows_snap_and_the_top_one_wins() {
        let window = |id, visible, x| serde_json::json!({"id": id, "visible": visible, "pid": 42,
            "rect":{"x": x, "y":20, "width": 100, "height": 80}});
        let tree = serde_json::json!({"nodes": [{"nodes": [window(4, true, 0), window(3, false, 0)],
            "floating_nodes": [window(5, true, -5), window(6, true, -10), window(7, true, i32::MAX)]}]});
        let found = windows_in(&tree, 2.);
        assert_eq!(found.iter().map(|w| w.hwnd).collect::<Vec<_>>(), [6, 5, 4]);
        assert_eq!(found[0].rect, Rect::new(-20, 40, 180, 200));
    }

    #[test]
    fn the_recorded_area_keeps_an_odd_first_and_last_pixel() {
        let area = Rect::new(-111, 23, 80, 907);
        assert_eq!(grim_area(area, 192), (Rect::new(-56, 11, 40, 454), Rect::new(1, 1, 192, 885)));
        assert_eq!(grim_area(area, 96), (area, Rect::new(0, 0, 191, 884)));
    }

    #[test]
    fn png_capture_keeps_red_and_blue_in_their_channels() {
        let frame = Frame::filled(16, 8, [1, 23, 45, 255]);
        assert_eq!(decode(&crate::snip::encode::png(&frame)).unwrap(), frame);
    }
}
