//! The X server supplies the image and window stacking order together.
//! GPUI's popup windows already have override_redirect, so raising them
//! never has to change the user's input focus (#6357).
use super::library::library;
use crate::rect::Rect;
use crate::snip::frame::Frame;
use crate::snip::geom::Win;
use crate::win::monitors::MonitorInfo;
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::ptr::{null, null_mut};
use std::sync::{Once, OnceLock, RwLock, mpsc};

type Handle = *mut c_void;
type Id = c_ulong;
type Handler = Option<unsafe extern "C" fn(Handle, Handle) -> c_int>;

#[repr(C)]
#[derive(Default)]
struct Attributes {
    x: c_int, y: c_int, width: c_int, height: c_int, border: c_int, depth: c_int,
    visual: Handle, root: Id, class: c_int, bit_gravity: c_int, win_gravity: c_int,
    backing_store: c_int, backing_planes: c_ulong, backing_pixel: c_ulong, save_under: c_int,
    colormap: Id, map_installed: c_int, map_state: c_int, all_events: c_long, events: c_long,
    do_not_propagate: c_long, override_redirect: c_int, screen: Handle,
}

#[repr(C)]
struct Monitor {
    name: Id, primary: c_int, automatic: c_int, outputs: c_int, x: c_int, y: c_int,
    width: c_int, height: c_int, mm_width: c_int, mm_height: c_int, devices: *mut Id,
}

// The data and functions after the masks are owned by XDestroyImage.
#[repr(C)]
struct Image {
    width: c_int, height: c_int, offset: c_int, format: c_int, data: *mut u8,
    order: c_int, unit: c_int, bit_order: c_int, pad: c_int, depth: c_int,
    stride: c_int, bits: c_int, red: c_ulong, green: c_ulong, blue: c_ulong,
}

#[repr(C)]
struct KeyEvent {
    kind: c_int, serial: c_ulong, synthetic: c_int, display: Handle, window: Id, root: Id,
    subwindow: Id, time: c_ulong, x: c_int, y: c_int, root_x: c_int, root_y: c_int,
    state: c_uint, code: c_uint, same_screen: c_int,
}

library!(Xlib, c"libX11.so.6", {
    XInitThreads() -> c_int;
    XOpenDisplay(*const c_char) -> Handle;
    XCloseDisplay(Handle) -> c_int;
    XDefaultRootWindow(Handle) -> Id;
    XResourceManagerString(Handle) -> *const c_char;
    XSetErrorHandler(Handler) -> Handler;
    XGetWindowAttributes(Handle, Id, *mut Attributes) -> c_int;
    XQueryTree(Handle, Id, *mut Id, *mut Id, *mut *mut Id, *mut c_uint) -> c_int;
    XFree(Handle) -> c_int;
    XGetInputFocus(Handle, *mut Id, *mut c_int) -> c_int;
    XQueryPointer(Handle, Id, *mut Id, *mut Id, *mut c_int, *mut c_int, *mut c_int, *mut c_int, *mut c_uint) -> c_int;
    XGetImage(Handle, Id, c_int, c_int, c_uint, c_uint, c_ulong, c_int) -> *mut Image;
    XDestroyImage(*mut Image) -> c_int;
    XGetPixel(*mut Image, c_int, c_int) -> c_ulong;
    XMoveResizeWindow(Handle, Id, c_int, c_int, c_uint, c_uint) -> c_int;
    XMapRaised(Handle, Id) -> c_int;
    XInternAtom(Handle, *const c_char, c_int) -> Id;
    XGetWindowProperty(Handle, Id, Id, c_long, c_long, c_int, Id, *mut Id, *mut c_int, *mut c_ulong, *mut c_ulong, *mut *mut u8) -> c_int;
    XFlush(Handle) -> c_int;
    XSync(Handle, c_int) -> c_int;
    XGrabKey(Handle, c_int, c_uint, Id, c_int, c_int, c_int) -> c_int;
    XUngrabKey(Handle, c_int, c_uint, Id) -> c_int;
    XKeysymToKeycode(Handle, c_ulong) -> u8;
    XkbKeycodeToKeysym(Handle, u8, c_int, c_int) -> c_ulong;
    XkbLookupKeySym(Handle, u8, c_uint, *mut c_uint, *mut c_ulong) -> c_int;
    XkbSetDetectableAutoRepeat(Handle, c_int, *mut c_int) -> c_int;
    XPending(Handle) -> c_int;
    XNextEvent(Handle, *mut [c_long; 24]) -> c_int;
});

#[repr(C)]
struct CursorImage {
    x: i16, y: i16, width: u16, height: u16, hot_x: u16, hot_y: u16,
    serial: c_ulong, pixels: *const c_ulong,
}

library!(Fixes, c"libXfixes.so.3", {
    XFixesGetCursorImage(Handle) -> *mut CursorImage;
});

library!(Randr, c"libXrandr.so.2", {
    XRRGetMonitors(Handle, Id, c_int, *mut c_int) -> *mut Monitor;
    XRRFreeMonitors(*mut Monitor);
});

thread_local!(static FAILED: Cell<bool> = const { Cell::new(false) });

// A client may close while its bounds are being read. Xlib otherwise
// exits the entire process on BadWindow or an already claimed shortcut.
// Xlib installs one handler for the process. Leave other connections to their own handler.
static PREVIOUS: OnceLock<Handler> = OnceLock::new();
thread_local!(static OURS: RefCell<Vec<Handle>> = const { RefCell::new(Vec::new()) });

unsafe extern "C" fn error(display: Handle, event: Handle) -> c_int {
    if OURS.try_with(|v| v.borrow().contains(&display)).unwrap_or(false) {
        let _ = FAILED.try_with(|f| f.set(true));
    } else if let Some(Some(handle)) = PREVIOUS.get() {
        return unsafe { handle(display, event) };
    }
    0
}

pub struct Display {
    x: &'static Xlib,
    connection: Handle,
    root: Id,
}

impl Drop for Display {
    fn drop(&mut self) {
        unsafe { (self.x.XCloseDisplay)(self.connection); }
        OURS.with(|v| v.borrow_mut().retain(|p| *p != self.connection));
    }
}

pub struct Pointer {
    pub position: (i32, i32),
    pub child: isize,
    pub left: bool,
}

impl Display {
    pub fn open() -> Option<Self> {
        let x = Xlib::get()?;
        static START: Once = Once::new();
        // One connection per worker. No Display pointer is shared across threads.
        unsafe {
            START.call_once(|| {
                (x.XInitThreads)();
                let _ = PREVIOUS.set((x.XSetErrorHandler)(Some(error)));
            });
            let connection = (x.XOpenDisplay)(null());
            if connection.is_null() { return None; }
            OURS.with(|v| v.borrow_mut().push(connection));
            let root = (x.XDefaultRootWindow)(connection);
            Some(Self { x, connection, root })
        }
    }

    fn attrs(&self, id: Id) -> Option<Attributes> {
        let mut a = Attributes::default();
        (unsafe { (self.x.XGetWindowAttributes)(self.connection, id, &mut a) } != 0).then_some(a)
    }

    pub fn bounds(&self, hwnd: isize) -> Option<Rect> {
        let a = self.attrs(hwnd as Id)?;
        Some(Rect::new(a.x, a.y, a.x + a.width, a.y + a.height))
    }

    pub fn root_bounds(&self) -> Option<Rect> { self.bounds(self.root as isize) }

    fn dpi(&self) -> u32 {
        if let Some(scale) = std::env::var("GPUI_X11_SCALE_FACTOR").ok().and_then(|v| v.parse::<f32>().ok())
            && (0.25..=8.0).contains(&scale) {
            return (scale * 96.).round() as u32;
        }
        let resources = unsafe { (self.x.XResourceManagerString)(self.connection) };
        if !resources.is_null()
            && let Ok(s) = unsafe { CStr::from_ptr(resources) }.to_str()
            && let Some(dpi) = s.lines().find_map(|s| s.strip_prefix("Xft.dpi:")?.trim().parse::<f32>().ok()) {
            return dpi.round().clamp(24., 768.) as u32;
        }
        96
    }

    pub fn monitors(&self) -> Vec<MonitorInfo> {
        let mut result = Vec::new();
        let dpi = self.dpi();
        if let Some(rr) = Randr::get() {
            let mut n = 0;
            let data = unsafe { (rr.XRRGetMonitors)(self.connection, self.root, 1, &mut n) };
            if !data.is_null() {
                if (1..=256).contains(&n) {
                    for m in unsafe { std::slice::from_raw_parts(data, n as usize) } {
                        let rect = Rect::new(m.x, m.y, m.x + m.width, m.y + m.height);
                        if !rect.is_empty() && !result.iter().any(|other: &MonitorInfo| other.rect == rect) {
                            result.push(MonitorInfo { rect, work: rect, primary: m.primary != 0, dpi });
                        }
                    }
                }
                unsafe { (rr.XRRFreeMonitors)(data); }
            }
        }
        ordered_monitors(result, dpi, || self.root_bounds())
    }

    pub fn windows(&self) -> Vec<Win> {
        let (mut root, mut parent, mut children, mut n) = (0, 0, null_mut(), 0);
        let mut result = Vec::new();
        if unsafe { (self.x.XQueryTree)(self.connection, self.root, &mut root, &mut parent, &mut children, &mut n) } != 0
            && !children.is_null() {
            // XQueryTree gives the backmost window first. Skip menus, input-only windows and unmapped clients.
            for &id in unsafe { std::slice::from_raw_parts(children, n as usize) }.iter().rev() {
                let Some(a) = self.attrs(id) else { continue };
                if a.map_state == 2 && a.class == 1 && a.override_redirect == 0 && a.width >= 4 && a.height >= 4 {
                    result.push(Win { hwnd: id as isize, rect: Rect::new(a.x, a.y, a.x + a.width, a.y + a.height) });
                }
            }
            unsafe { (self.x.XFree)(children.cast()); }
        }
        result
    }

    pub fn focus(&self) -> isize {
        let (mut id, mut revert) = (0, 0);
        unsafe { (self.x.XGetInputFocus)(self.connection, &mut id, &mut revert); }
        id as isize
    }

    pub fn pointer(&self) -> Option<Pointer> {
        let (mut root, mut child, mut x, mut y, mut wx, mut wy, mut state) = (0, 0, 0, 0, 0, 0, 0);
        let ok = unsafe { (self.x.XQueryPointer)(self.connection, self.root, &mut root, &mut child, &mut x, &mut y, &mut wx, &mut wy, &mut state) };
        (ok != 0).then_some(Pointer { position: (x, y), child: child as isize, left: state & 256 != 0 })
    }

    pub fn frame(&self, rect: Rect) -> Option<Frame> {
        if rect.is_empty() { return None; }
        let (w, h) = (rect.width() as u32, rect.height() as u32);
        let raw = unsafe { (self.x.XGetImage)(self.connection, self.root, rect.left, rect.top, w, h, !0, 2) };
        if raw.is_null() { return None; }
        let pixels = self.read(raw, w, h);
        unsafe { (self.x.XDestroyImage)(raw); }
        Some(Frame { width: w, height: h, bgra: pixels? })
    }

    pub fn recording_frame(&self, area: Rect) -> Option<Frame> {
        let mut frame = self.frame(area)?;
        // XGetImage omits the pointer. Only a recording includes it (issue 6357).
        if let Some(api) = Fixes::get() {
            let ptr = unsafe { (api.XFixesGetCursorImage)(self.connection) };
            // SAFETY: XFixes returns the image and its width * height pixels in one allocation owned by XFree.
            if let Some(cursor) = unsafe { ptr.as_ref() } {
                let (w, h) = (usize::from(cursor.width), usize::from(cursor.height));
                if !cursor.pixels.is_null() && (1..=4096).contains(&w) && (1..=4096).contains(&h) {
                    let x = i32::from(cursor.x) - i32::from(cursor.hot_x) - area.left;
                    let y = i32::from(cursor.y) - i32::from(cursor.hot_y) - area.top;
                    let pixels = unsafe { std::slice::from_raw_parts(cursor.pixels, w * h) };
                    draw_cursor(&mut frame, x, y, w, pixels);
                }
                unsafe { (self.x.XFree)(ptr.cast()); }
            }
        }
        Some(frame)
    }

    fn read(&self, raw: *mut Image, w: u32, h: u32) -> Option<Vec<u8>> {
        let image = unsafe { &*raw };
        if image.data.is_null() || image.width != w as i32 || image.height != h as i32 { return None; }
        let size = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        if size > 1 << 30 { return None; }
        let mut bytes = Vec::with_capacity(size);
        if image.bits == 32 && image.order == 0 && image.stride >= 4 * image.width
            && (image.red, image.green, image.blue) == (0xff0000, 0xff00, 0xff) {
            for y in 0..h as usize {
                let row = unsafe { image.data.add(y * image.stride as usize) };
                bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(row, w as usize * 4) });
            }
            for px in bytes.as_chunks_mut::<4>().0 { px[3] = 255; }
        } else {
            for y in 0..image.height {
                for x in 0..image.width {
                    let pixel = unsafe { (self.x.XGetPixel)(raw, x, y) };
                    bytes.extend([channel(pixel, image.blue), channel(pixel, image.green), channel(pixel, image.red), 255]);
                }
            }
        }
        Some(bytes)
    }

    // A window can close before a queued move runs and the server can give its number to another client.
    fn own_window(&self, id: Id) -> bool {
        let (mut kind, mut format, mut count, mut after, mut data) = (0, 0, 0, 0, null_mut());
        unsafe {
            let pid = (self.x.XInternAtom)(self.connection, c"_NET_WM_PID".as_ptr(), 1);
            if pid == 0 { return false; }
            let status = (self.x.XGetWindowProperty)(self.connection, id, pid, 0, 1, 0, 6, &mut kind, &mut format, &mut count, &mut after, &mut data);
            if data.is_null() { return false; }
            // Xlib returns a 32-bit property as an array of longs even on a 64-bit machine.
            let ours = status == 0 && kind == 6 && format == 32 && count == 1
                && *data.cast::<c_ulong>() == std::process::id() as c_ulong;
            (self.x.XFree)(data.cast());
            ours
        }
    }

    pub fn place(&self, hwnd: isize, rect: Rect) {
        if hwnd <= 0 || rect.is_empty() || !self.own_window(hwnd as Id) { return; }
        unsafe {
            (self.x.XMoveResizeWindow)(self.connection, hwnd as Id, rect.left, rect.top, rect.width() as u32, rect.height() as u32);
            (self.x.XMapRaised)(self.connection, hwnd as Id);
            (self.x.XFlush)(self.connection);
        }
    }
}

fn draw_cursor(frame: &mut Frame, x: i32, y: i32, width: usize, pixels: &[c_ulong]) {
    for (row, line) in pixels.chunks_exact(width).enumerate() {
        let top = y + row as i32;
        if !(0..frame.height as i32).contains(&top) { continue; }
        for (col, &pixel) in line.iter().enumerate() {
            let left = x + col as i32;
            if !(0..frame.width as i32).contains(&left) { continue; }
            let at = (top as usize * frame.width as usize + left as usize) * 4;
            let [b, g, r, a] = (pixel as u32).to_le_bytes();
            // The pointer's RGB channels already include its alpha.
            for (dst, src) in frame.bgra[at..at + 3].iter_mut().zip([b, g, r]) {
                *dst = src.saturating_add(((u16::from(*dst) * u16::from(255 - a) + 127) / 255) as u8);
            }
        }
    }
}

fn channel(pixel: c_ulong, mask: c_ulong) -> u8 {
    if mask == 0 { return 0; }
    let shift = mask.trailing_zeros();
    (((pixel & mask) >> shift) * 255 / (mask >> shift)) as u8
}

pub(crate) fn ordered_monitors(mut result: Vec<MonitorInfo>, dpi: u32, root: impl FnOnce() -> Option<Rect>) -> Vec<MonitorInfo> {
    if result.is_empty() && let Some(rect) = root().filter(|r| !r.is_empty()) {
        result.push(MonitorInfo { rect, work: rect, primary: true, dpi });
    }
    result.sort_by_key(|m| (!m.primary, m.rect.left, m.rect.top));
    if let Some(first) = result.first_mut() { first.primary = true; }
    result
}

static LAYOUT: RwLock<Vec<MonitorInfo>> = RwLock::new(Vec::new());

pub fn remember(monitors: Vec<MonitorInfo>) {
    *LAYOUT.write().unwrap_or_else(|e| e.into_inner()) = monitors;
}

pub fn displays() -> Vec<MonitorInfo> {
    LAYOUT.read().unwrap_or_else(|e| e.into_inner()).clone()
}

type Job = Box<dyn FnOnce(&Display) + Send>;

pub fn post(job: impl FnOnce(&Display) + Send + 'static) -> bool {
    static QUEUE: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::spawn(move || {
            if let Some(d) = Display::open() {
                for job in rx { job(&d); }
            }
        });
        tx
    });
    queue.send(Box::new(job)).is_ok()
}

pub const SHIFT: u32 = 1;
pub const CTRL: u32 = 4;
pub const ALT: u32 = 8;
pub const SUPER: u32 = 64;
const LOCKS: [u32; 4] = [0, 2, 16, 18];

pub fn symbol(vk: u32) -> c_ulong {
    match vk {
        0x41..=0x5a => (vk + 32).into(),
        0x30..=0x39 | 0x20 => vk.into(),
        0x70..=0x87 => (0xffbe + vk - 0x70).into(),
        0x08 => 0xff08, 0x09 => 0xff09, 0x0d => 0xff0d, 0x13 => 0xff13,
        0x1b => 0xff1b, 0x21 => 0xff55, 0x22 => 0xff56, 0x23 => 0xff57, 0x24 => 0xff50,
        0x25 => 0xff51, 0x26 => 0xff52, 0x27 => 0xff53, 0x28 => 0xff54,
        0x2c => 0xff61, 0x2d => 0xff63, 0x2e => 0xffff, 0x91 => 0xff14,
        0x60..=0x69 => (0xffb0 + vk - 0x60).into(),
        0x6a => 0xffaa, 0x6b => 0xffab, 0x6d => 0xffad, 0x6e => 0xffae, 0x6f => 0xffaf,
        0xba => 59, 0xbb => 61, 0xbc => 44, 0xbd => 45, 0xbe => 46, 0xbf => 47,
        0xc0 => 96, 0xdb => 91, 0xdc => 92, 0xdd => 93, 0xde => 39, 0xe2 => 60,
        _ => 0,
    }
}

library!(Keyboard, c"libxkbcommon.so.0", {
    xkb_keysym_to_utf32(c_uint) -> c_uint;
});

pub struct Press {
    pub vk: u32,
    pub down: bool,
    pub state: u32,
    pub text: String,
}

impl Display {
    // Passive grabs are for the requested shortcut only. A second X client
    // pressing a different key never sends a keyboard event to HyperSnip.
    pub fn bind(&self, key: u32, modifiers: u32) -> bool {
        let sym = symbol(key);
        if sym == 0 { return false; }
        let code = unsafe { (self.x.XKeysymToKeycode)(self.connection, sym) };
        if code == 0 { return false; }
        for state in LOCKS {
            unsafe { (self.x.XGrabKey)(self.connection, code.into(), state | modifiers, self.root, 0, 1, 1); }
        }
        true
    }

    pub fn unbind(&self) {
        unsafe {
            (self.x.XUngrabKey)(self.connection, 0, 1 << 15, self.root);
            (self.x.XSync)(self.connection, 0);
        }
        FAILED.set(false);
    }

    pub fn flush_keys(&self) -> bool {
        let mut supported = 0;
        unsafe {
            (self.x.XkbSetDetectableAutoRepeat)(self.connection, 1, &mut supported);
            (self.x.XSync)(self.connection, 0);
        }
        !FAILED.replace(false)
    }

    pub fn poll(&self, typing: bool) -> Option<Press> {
        // XEvent is a union padded to 24 longs. Only keyboard events
        // obtained from the passive grabs above have a KeyEvent layout.
        while unsafe { (self.x.XPending)(self.connection) } > 0 {
            let mut raw = [0; 24];
            unsafe { (self.x.XNextEvent)(self.connection, &mut raw); }
            let event = unsafe { &*raw.as_ptr().cast::<KeyEvent>() };
            if !matches!(event.kind, 2 | 3) { continue; }
            let code = event.code as u8;
            let sym = unsafe { (self.x.XkbKeycodeToKeysym)(self.connection, code, 0, 0) };
            let Some(vk) = (1..=0xfe).find(|&v| sym != 0 && symbol(v) == sym) else { continue };
            let mut text = String::new();
            if typing && event.kind == 2 && event.state & (CTRL | ALT | SUPER) == 0
                && let Some(keyboard) = Keyboard::get() {
                let (mut consumed, mut actual) = (0, 0);
                let found = unsafe { (self.x.XkbLookupKeySym)(self.connection, code, event.state, &mut consumed, &mut actual) };
                if found != 0 && let Some(c) = char::from_u32(unsafe { (keyboard.xkb_keysym_to_utf32)(actual as u32) })
                    && !c.is_control() {
                    text.push(c);
                }
            }
            return Some(Press { vk, down: event.kind == 2, state: event.state, text });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_pointer_across_the_recording_edge_blends_only_inside_it() {
        let mut frame = Frame::filled(2, 1, [0, 100, 200, 255]);
        draw_cursor(&mut frame, -1, 0, 3, &[0xffffffff, 0x80000080, 0, 0, 0, 0]);
        assert_eq!(frame.pixel(0, 0), [128, 50, 100, 255]);
        assert_eq!(frame.pixel(1, 0), [0, 100, 200, 255]);
    }

    #[test]
    fn a_rotated_primary_screen_comes_before_one_on_its_left() {
        let screen = |left, right, bottom, primary| {
            let rect = Rect::new(left, 0, right, bottom);
            MonitorInfo { rect, work: rect, primary, dpi: 144 }
        };
        let screens = vec![screen(-1920, 0, 1080, false), screen(0, 1080, 1920, true)];
        let sorted = ordered_monitors(screens, 96, || None);
        assert!(sorted[0].primary);
        assert_eq!(sorted[0].rect.height(), 1920);
        let mut unmarked = sorted;
        unmarked[0].primary = false;
        let sorted = ordered_monitors(unmarked, 96, || None);
        assert!(sorted[0].primary);
        assert_eq!(sorted[0].rect.left, -1920);
        assert!(ordered_monitors(Vec::new(), 96, || Some(Rect::default())).is_empty());
    }

    #[test]
    fn both_sixteen_and_thirty_bit_displays_use_the_full_range() {
        assert_eq!(channel(0xf800, 0xf800), 255);
        assert_eq!(channel(0x0400, 0x07e0), 129);
        assert_eq!(channel(0x3ff00000, 0x3ff00000), 255);
    }
}
