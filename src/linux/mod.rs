//! Use XDG folders and keep test copies in the profile that started them (#6357).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

pub mod library;
pub mod ocr;
pub mod screencast;
pub mod sound;
pub mod x11;

pub fn config_base() -> Option<OsString> {
    std::env::var_os("XDG_CONFIG_HOME").filter(|p| Path::new(p).is_absolute())
        .or_else(|| std::env::home_dir().map(|p| p.join(".config").into_os_string()))
}

pub fn profile() -> Option<OsString> {
    std::env::var_os("RUSTYFILES_CONFIG_DIR").filter(|d| !d.is_empty()).or_else(config_base)
}

pub fn cache() -> PathBuf {
    if std::env::var_os("HYPERSNIP_CONFIG_DIR").is_some_and(|p| !p.is_empty())
        || std::env::var_os("RUSTYFILES_CONFIG_DIR").is_some_and(|p| !p.is_empty()) {
        return crate::settings::config_dir().unwrap_or_default().join("cache");
    }
    std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|p| p.is_absolute())
        .or_else(|| std::env::home_dir().map(|p| p.join(".cache")))
        .unwrap_or_else(std::env::temp_dir).join("hypersnip")
}

pub fn native_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|s| !s.is_empty())
}

pub fn wayland() -> bool {
    native_wayland() || std::env::var_os("HYPERSNIP_WAYLAND").is_some()
}

pub fn layer_shell() -> bool {
    std::env::var_os("SWAYSOCK").is_some() || std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
        || std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|s| s.split(':').any(|name| {
            matches!(name.to_ascii_lowercase().as_str(), "sway" | "hyprland" | "wayfire" | "river" | "labwc" | "niri")
        }))
}

pub fn command(name: &str) -> Command {
    let mut command = Command::new(name);
    if let Some(socket) = std::env::var_os("HYPERSNIP_WAYLAND") {
        command.env("WAYLAND_DISPLAY", socket).env_remove("HYPERSNIP_WAYLAND");
    }
    command
}

// An ordinary Wayland window goes full screen on the active monitor. With no layer shell,
// use Xwayland to place one overlay on each monitor, keeping capture and clipboard on Wayland.
pub fn desktop() {
    use std::os::unix::process::CommandExt;
    if native_wayland() && !layer_shell() && std::env::var_os("DISPLAY").is_some_and(|s| !s.is_empty())
        && x11::Display::open().is_some_and(|d| d.monitors().len() > 1)
        && let Ok(exe) = std::env::current_exe() {
        let err = Command::new(exe).args(std::env::args_os().skip(1))
            .env("HYPERSNIP_WAYLAND", std::env::var_os("WAYLAND_DISPLAY").unwrap_or_default())
            .env_remove("WAYLAND_DISPLAY").exec();
        log::warn!("could not open Xwayland overlays: {err}");
    }
}

pub fn remember_screens(cx: &gpui_kit::App) {
    use crate::rect::Rect;
    let primary = cx.primary_display().map(|d| d.id());
    let mut layout = Vec::new();
    for d in cx.displays() {
        let b = d.bounds();
        let x = f32::from(b.origin.x) as i32;
        let y = f32::from(b.origin.y) as i32;
        let rect = Rect::new(x, y, x + f32::from(b.size.width) as i32, y + f32::from(b.size.height) as i32);
        if !rect.is_empty() {
            layout.push(crate::win::monitors::MonitorInfo { rect, work: rect, primary: Some(d.id()) == primary, dpi: 96 });
        }
    }
    layout.sort_by_key(|m| !m.primary);
    x11::remember(layout);
}

pub fn popup(x: f32, y: f32, overlay: bool) -> gpui_kit::WindowKind {
    use gpui_kit::{WindowKind, layer_shell, px};
    if !native_wayland() { return WindowKind::PopUp; }
    if !layer_shell() { return WindowKind::Normal; }
    // Layer margins start at the edge of the selected output, even if it is left of the primary.
    let (x, y) = displays().iter().find_map(|m| {
        let scale = m.dpi as f32 / 96.;
        let (left, top, w, h) = crate::win::monitors::logical_bounds(m.rect, scale);
        (x >= left && y >= top && x < left + w && y < top + h).then_some((x - left, y - top))
    }).unwrap_or((x, y));
    let anchor = layer_shell::Anchor::LEFT | layer_shell::Anchor::TOP;
    let keys = if overlay { layer_shell::KeyboardInteractivity::OnDemand } else { layer_shell::KeyboardInteractivity::None };
    WindowKind::LayerShell(layer_shell::LayerShellOptions {
        namespace: "hypersnip".into(),
        anchor,
        exclusive_zone: Some(px(-1.)),
        margin: Some((px(y), px(0.), px(0.), px(x))),
        keyboard_interactivity: keys,
        ..Default::default()
    })
}

pub fn displays() -> Vec<crate::win::monitors::MonitorInfo> {
    x11::displays()
}

pub fn local_time() -> crate::snip::save::LocalTime {
    use crate::snip::save::LocalTime;
    use std::ffi::{c_int, c_long, c_char};
    #[repr(C)]
    #[derive(Default)]
    struct BrokenDown {
        sec: c_int, min: c_int, hour: c_int, day: c_int, month: c_int, year: c_int,
        weekday: c_int, yearday: c_int, dst: c_int, offset: c_long, zone: *const c_char,
    }
    unsafe extern "C" {
        fn time(value: *mut c_long) -> c_long;
        fn localtime_r(seconds: *const c_long, when: *mut BrokenDown) -> *mut BrokenDown;
    }
    let mut t = BrokenDown::default();
    // Linux x86_64 and aarch64 both use a signed long for time_t.
    unsafe { localtime_r(&time(std::ptr::null_mut()), &mut t); }
    LocalTime { year: (t.year + 1900) as u16, month: (t.month + 1) as u16, day: t.day as u16,
        hour: t.hour as u16, minute: t.min as u16, second: t.sec as u16 }
}

pub fn show_in_folder(path: &Path) {
    let path = PathBuf::from(path);
    std::thread::spawn(move || {
        let Ok(uri) = gpui_kit::http_client::Url::from_file_path(&path) else { return };
        let shown = Command::new("gdbus").args(["call", "--session", "--timeout", "3", "--dest", "org.freedesktop.FileManager1",
            "--object-path", "/org/freedesktop/FileManager1", "--method", "org.freedesktop.FileManager1.ShowItems",
            &format!("[\"{uri}\"]"), ""]).output().is_ok_and(|o| o.status.success());
        if !shown && let Some(parent) = path.parent() {
            let _ = Command::new("xdg-open").arg(parent).status();
        }
    });
}
