//! Claim only the shortcut chosen in Settings, and release it as soon as
//! the user clears the setting or closes the resident copy (#6357).
use crate::hotkey::{self, Hotkey};
use crate::linux::{self, x11};
use futures::channel::mpsc::UnboundedSender;
use std::io::{BufRead, BufReader};
use std::process::Stdio;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc};
use std::time::Duration;

pub struct HotkeyHost {
    updates: mpsc::Sender<Option<Hotkey>>,
    registered: Arc<AtomicBool>,
}

impl HotkeyHost {
    pub fn start(tx: UnboundedSender<()>, hotkey: Option<Hotkey>) -> Option<Self> {
        let (updates, rx) = mpsc::channel();
        let registered = Arc::new(AtomicBool::new(false));
        let ready = registered.clone();
        std::thread::Builder::new().name("hypersnip-shortcut".into()).spawn(move || {
            let mut next = hotkey;
            loop {
                ready.store(false, Ordering::Release);
                let update = match next {
                    Some(key) if linux::wayland() => portal(&rx, &tx, &ready, key),
                    Some(key) => desktop(&rx, &tx, &ready, key),
                    None => rx.recv().ok(),
                };
                let Some(change) = update else { return };
                next = change;
            }
        }).ok()?;
        Some(Self { updates, registered })
    }

    pub fn set_hotkey(&self, hotkey: Option<Hotkey>) {
        self.registered.store(false, Ordering::Release);
        let _ = self.updates.send(hotkey);
    }

    pub fn hotkey_registered(&self) -> bool { self.registered.load(Ordering::Acquire) }
}

type Updates = mpsc::Receiver<Option<Hotkey>>;

fn desktop(rx: &Updates, tx: &UnboundedSender<()>, ready: &AtomicBool, key: Hotkey) -> Option<Option<Hotkey>> {
    let Some(display) = x11::Display::open() else { return rx.recv().ok() };
    let mut mask = 0;
    for (flag, bit) in [(hotkey::CTRL, x11::CTRL), (hotkey::ALT, x11::ALT), (hotkey::SHIFT, x11::SHIFT), (hotkey::WIN, x11::SUPER)] {
        if key.mods & flag != 0 { mask |= bit; }
    }
    if !display.bind(key.vk, mask) || !display.flush_keys() {
        display.unbind();
        return rx.recv().ok();
    }
    ready.store(true, Ordering::Release);
    let mut held = false;
    loop {
        match rx.recv_timeout(Duration::from_millis(32)) {
            Ok(value) => return Some(value),
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        while let Some(e) = display.poll(false) {
            if e.vk != key.vk { continue; }
            if e.down && !held && tx.unbounded_send(()).is_err() { return None; }
            held = e.down;
        }
    }
}

fn trigger(key: Hotkey) -> String {
    let mut name = String::new();
    for (flag, part) in [(hotkey::CTRL, "CTRL+"), (hotkey::ALT, "ALT+"), (hotkey::SHIFT, "SHIFT+"), (hotkey::WIN, "LOGO+")] {
        if key.mods & flag != 0 { name.push_str(part); }
    }
    let base = Hotkey { mods: 0, ..key }.text();
    let lower = base.to_ascii_lowercase();
    name.push_str(match base.as_str() {
        "PrintScreen" => "Print", "ScrollLock" => "Scroll_Lock", "Space" => "space", "Enter" => "Return",
        "PageUp" => "Page_Up", "PageDown" => "Page_Down", single if single.len() == 1 => &lower, other => other,
    });
    name
}

fn portal(rx: &Updates, tx: &UnboundedSender<()>, ready: &AtomicBool, key: Hotkey) -> Option<Option<Hotkey>> {
    let Ok(mut child) = linux::command("gjs").args(["-c", concat!(include_str!("portal.js"), "\n", include_str!("shortcut.js")), &trigger(key), crate::text::snip_name()])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn() else { return rx.recv().ok() };
    let (events, lines) = mpsc::channel();
    let stdout = child.stdout.take()?;
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if events.send(line).is_err() { break; }
        }
    });
    let update = loop {
        match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(value) => break Some(value),
            Err(mpsc::RecvTimeoutError::Disconnected) => break None,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        while let Ok(event) = lines.try_recv() {
            match event.as_str() {
                "ready" => ready.store(true, Ordering::Release),
                "snip" => { let _ = tx.unbounded_send(()); }
                _ => {}
            }
        }
        if child.try_wait().ok().flatten().is_some() {
            ready.store(false, Ordering::Release);
            return rx.recv().ok();
        }
    };
    drop(child.stdin.take());
    // An unanswered permission dialog must not hold up the next key the user chooses.
    for _ in 0..20 {
        if child.try_wait().ok().flatten().is_some() { return update; }
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = child.kill();
    let _ = child.wait();
    update
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_desktop_shortcut_uses_the_unshifted_key() {
        assert_eq!(trigger(Hotkey::parse("Win+Shift+S").unwrap()), "SHIFT+LOGO+s");
        assert_eq!(trigger(Hotkey::parse("Ctrl+PrintScreen").unwrap()), "CTRL+Print");
        assert_eq!(trigger(Hotkey::parse("Alt+F9").unwrap()), "ALT+F9");
    }
}
