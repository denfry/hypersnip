//! Requests stay in the user's private runtime folder. A lock survives
//! a stopped listener and is released by the kernel on exit (#6357).
use futures::channel::mpsc;
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Show,
    Snip,
    Nothing,
    Open(u64),
}

impl Signal {
    fn bytes(self) -> Vec<u8> {
        match self {
            Self::Show => b"show".to_vec(),
            Self::Snip => b"snip".to_vec(),
            Self::Nothing => b"none".to_vec(),
            Self::Open(id) => format!("open:{id}").into_bytes(),
        }
    }

    fn parse(raw: &[u8]) -> Option<Self> {
        if let Some(id) = raw.strip_prefix(b"open:") {
            if !id.iter().all(u8::is_ascii_digit) { return None; }
            return std::str::from_utf8(id).ok()?.parse().ok().map(Self::Open);
        }
        [Self::Show, Self::Snip, Self::Nothing].into_iter().find(|s| s.bytes() == raw)
    }
}

pub enum Claim {
    First(mpsc::UnboundedReceiver<Signal>),
    Shown,
    Alone,
}

fn claim_in(root: &Path, signal: Signal) -> std::io::Result<Claim> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(root)?;
    if !root.symlink_metadata()?.is_dir() { return Ok(Claim::Alone); }
    let path = root.join("requests");
    let lock = File::options().write(true).create(true).truncate(false).mode(0o600).custom_flags(0o400000)
        .open(root.join("instance"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            let client = UnixDatagram::unbound()?;
            client.set_write_timeout(Some(Duration::from_millis(250)))?;
            for _ in 0..10 {
                if client.send_to(&signal.bytes(), &path).is_ok() { return Ok(Claim::Shown); }
                std::thread::sleep(Duration::from_millis(10));
            }
            return Ok(Claim::Alone);
        }
        Err(std::fs::TryLockError::Error(e)) => return Err(e),
    }
    let _ = fs::remove_file(&path);
    let server = UnixDatagram::bind(&path)?;
    let (tx, rx) = mpsc::unbounded();
    std::thread::spawn(move || {
        let _lock = lock;
        let mut bytes = [0; 48];
        while let Ok(n) = server.recv(&mut bytes) {
            if let Some(request) = Signal::parse(&bytes[..n]) && tx.unbounded_send(request).is_err() { break; }
        }
        let _ = fs::remove_file(path);
    });
    Ok(Claim::First(rx))
}

pub fn claim(signal: Signal) -> Claim {
    if std::env::var_os("HYPERSNIP_MULTI_INSTANCE").is_some_and(|s| s == "1") { return Claim::Alone; }
    let Some(settings) = crate::settings::config_dir() else { return Claim::Alone };
    let mut name = DefaultHasher::new();
    settings.hash(&mut name);
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute())
        .unwrap_or(settings).join(format!("hypersnip-{:x}", name.finish()));
    claim_in(&dir, signal).unwrap_or(Claim::Alone)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_second_start_reaches_only_the_same_profile() {
        let root = std::env::temp_dir().join(format!("hs-test-{}", std::process::id()));
        let signal = Signal::Open(42);
        let Claim::First(mut messages) = claim_in(&root, Signal::Nothing).unwrap() else { panic!("no listener") };
        for request in [Signal::Show, Signal::Snip, signal] {
            assert!(matches!(claim_in(&root, request).unwrap(), Claim::Shown));
            let started = std::time::Instant::now();
            let received = loop {
                if let Ok(value) = messages.try_recv() { break value; }
                assert!(started.elapsed() < Duration::from_secs(3), "the listener did not answer");
                std::thread::sleep(Duration::from_millis(5));
            };
            assert_eq!(received, request);
        }
        drop(messages);
        assert!(matches!(claim_in(&root, Signal::Nothing).unwrap(), Claim::Shown));
        fs::remove_file(root.join("instance")).unwrap();
        let _ = fs::remove_file(root.join("requests"));
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn only_a_known_action_or_a_kept_picture_can_be_requested() {
        for request in [Signal::Snip, Signal::Nothing, Signal::Show, Signal::Open(u64::MAX)] {
            assert_eq!(Signal::parse(&request.bytes()), Some(request));
        }
        for other in ["", "open:", "open:+2", "open:/tmp/test", "snip\nopen:1"] {
            assert_eq!(Signal::parse(other.as_bytes()), None);
        }
    }
}
