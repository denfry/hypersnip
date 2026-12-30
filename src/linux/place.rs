//! Only the X11 worker contacts the server. The interface reads the last
//! pointer and screen state without waiting for the server (#6357).
use crate::linux::{self, x11};
use crate::rect::Rect;
use std::sync::Mutex;

#[derive(Default)]
struct State {
    focus: isize,
    cursor: Option<(i32, i32)>,
    signature: [i32; 5],
    shown: Vec<isize>,
}

static STATE: std::sync::LazyLock<Mutex<State>> = std::sync::LazyLock::new(Mutex::default);

fn state() -> std::sync::MutexGuard<'static, State> { STATE.lock().unwrap_or_else(|e| e.into_inner()) }

pub fn sample(d: &x11::Display) {
    let focus = d.focus();
    let cursor = d.pointer().map(|p| p.position);
    let root = d.root_bounds().unwrap_or_default();
    let layout = linux::displays();
    let mut s = state();
    s.focus = focus;
    s.cursor = cursor;
    let arrangement = layout.iter().fold(0i32, |v, m| {
        [m.rect.left, m.rect.top, m.rect.right, m.rect.bottom, m.dpi as i32].into_iter().fold(v, |n, i| n.rotate_left(5) ^ i)
    });
    s.signature = [root.left, root.top, root.right, root.bottom, arrangement];
}

pub fn cursor() -> Option<(i32, i32)> { state().cursor }
pub fn foreground() -> isize { state().focus }
pub fn screen_signature() -> [i32; 5] { state().signature }
pub fn is_ours(hwnd: isize) -> bool { state().shown.contains(&hwnd) }

pub fn cursor_over(hwnd: isize) -> bool {
    if linux::native_wayland() { return true; }
    static CHILD: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
    use std::sync::atomic::Ordering;
    x11::post(|d| CHILD.store(d.pointer().map_or(0, |p| p.child), Ordering::Release));
    CHILD.load(Ordering::Acquire) == hwnd
}

pub fn prepare(hwnd: isize) -> anyhow::Result<()> {
    anyhow::ensure!(hwnd > 0 || linux::native_wayland(), "invalid overlay window");
    let mut s = state();
    if s.shown.len() > 128 { s.shown.drain(..64); }
    s.shown.push(hwnd);
    Ok(())
}

pub fn prepare_small(hwnd: isize) -> bool { prepare(hwnd).is_ok() }

pub fn place(hwnd: isize, rect: Rect) -> bool {
    if rect.is_empty() { return false; }
    linux::native_wayland() || (hwnd > 0 && x11::post(move |d| d.place(hwnd, rect)))
}

pub fn place_small(hwnd: isize, rect: Rect) -> bool { place(hwnd, rect) }
pub fn place_pinned(hwnd: isize, rect: Rect) { place(hwnd, rect); }

pub fn resize_pinned(hwnd: isize, width: i32, height: i32) {
    x11::post(move |d| {
        if let Some(r) = d.bounds(hwnd) {
            d.place(hwnd, Rect::new(r.left, r.top, r.left + width, r.top + height));
        }
    });
}

pub fn refit_width(hwnd: isize, width: i32) -> bool {
    !linux::native_wayland() && width > 0 && x11::post(move |d| {
        if let Some(r) = d.bounds(hwnd) {
            let left = r.left + (r.width() - width) / 2;
            d.place(hwnd, Rect { left, right: left + width, ..r });
        }
    })
}

pub fn begin_native_drag(hwnd: isize) {
    // A popup is unmanaged, so the window manager cannot drag it.
    std::thread::spawn(move || {
        let Some(d) = x11::Display::open() else { return };
        let (Some(rect), Some(start)) = (d.bounds(hwnd), d.pointer()) else { return };
        while let Some(p) = d.pointer() {
            if !p.left { break; }
            let left = rect.left + p.position.0 - start.position.0;
            let top = rect.top + p.position.1 - start.position.1;
            d.place(hwnd, Rect::new(left, top, left + rect.width(), top + rect.height()));
            std::thread::sleep(std::time::Duration::from_millis(12));
        }
    });
}

// The portal and X11 both deliver Escape to the active grab.
pub fn escape_down() -> bool { false }
