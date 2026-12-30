//! Only the overlay's shortcuts are claimed, for the lifetime of a snip.
//! Text reaches the editor only while it has a text field open (#6357).
use super::*;
use crate::linux::{self, x11};
use std::sync::Arc;
use std::time::Duration;

pub struct KeyGrab {
    stop: Arc<AtomicBool>,
}

impl KeyGrab {
    pub fn start() -> Option<Self> {
        if ACTIVE.swap(true, Ordering::AcqRel) { return None; }
        PRESSED.store(0, Ordering::Release);
        let stop = Arc::new(AtomicBool::new(false));
        let grab = KeyGrab { stop: stop.clone() };
        if !linux::native_wayland() {
            std::thread::Builder::new().name("hypersnip-overlay".into()).spawn(move || {
                listen(&stop);
            }).ok()?;
        }
        Some(grab)
    }
}

impl Drop for KeyGrab {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        end_annotate();
        PRESSED.store(0, Ordering::Release);
        ACTIVE.store(false, Ordering::Release);
    }
}

fn listen(stop: &AtomicBool) {
    let Some(display) = x11::Display::open() else { return };
    let mut keys = [KeyState::new(false); 3];
    let mut last_layout_check = std::time::Instant::now();
    let mut last = None;
    let mut next = std::time::Instant::now();
    while !stop.load(Ordering::Acquire) {
        let mode = live_mode();
        let selection = MODE.load(Ordering::Acquire) == 0;
        let wanted = (selection, mode > 0);
        if last != Some(wanted) {
            display.unbind();
            if selection {
                for key in Key::ALL { display.bind(key.vk(), 0); }
            } else if mode > 0 {
                for vk in (1..=255).filter(|&v| annot_candidate(v)) {
                    for mods in [0, x11::SHIFT, x11::CTRL, x11::CTRL | x11::SHIFT] {
                        let m = modifiers(mods);
                        if annot_wants(vk, m) { display.bind(vk, mods); }
                    }
                }
            }
            if !display.flush_keys() { log::info!("some snip keys are already in use"); }
            last = Some(wanted);
        }
        if !linux::wayland() && last_layout_check.elapsed() >= Duration::from_secs(1) {
            x11::remember(display.monitors());
            last_layout_check = std::time::Instant::now();
        }
        if std::time::Instant::now() >= next {
            crate::snip::place::sample(&display);
            next = std::time::Instant::now() + Duration::from_millis(40);
        }
        while let Some(event) = display.poll(mode == 2) {
            if stop.load(Ordering::Acquire) { return; }
            if selection {
                if let Some(key) = Key::of_vk(event.vk) && keys[key.index()].on_key(event.down, true).press {
                    PRESSED.fetch_or(1 << key.index(), Ordering::Release);
                }
            } else if mode > 0 && let Some(k) = ANNOT.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
                k.on_key(mode == 2, event.vk, event.down, modifiers(event.state), || event.text);
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

fn modifiers(state: u32) -> Mods {
    Mods {
        ctrl: state & x11::CTRL != 0,
        shift: state & x11::SHIFT != 0,
        win: state & x11::SUPER != 0,
        alt: state & x11::ALT != 0,
        altgr: state & 128 != 0,
    }
}

pub fn install(cx: &mut gpui_kit::App) {
    if !linux::native_wayland() { return; }
    cx.intercept_keystrokes(|ev, _, cx| {
        if !active() { return; }
        let k = &ev.keystroke;
        let m = Mods {
            ctrl: k.modifiers.control, shift: k.modifiers.shift, alt: k.modifiers.alt,
            win: k.modifiers.platform, altgr: false,
        };
        let vk = match k.key.as_str() {
            "escape" => 0x1b, "backspace" => 8,
            name => crate::hotkey::vk_from_key_name(name).unwrap_or(0xdf),
        };
        let mode = live_mode();
        if mode > 0 {
            if let Some(a) = ANNOT.lock().unwrap_or_else(|p| p.into_inner()).as_mut()
                && a.on_key(mode == 2, vk, true, m, || k.key_char.clone().unwrap_or_default()) {
                cx.stop_propagation();
            }
        } else if m == Mods::default() && let Some(key) = Key::of_vk(vk) {
            PRESSED.fetch_or(1 << key.index(), Ordering::Release);
            cx.stop_propagation();
        }
    }).detach();
}
