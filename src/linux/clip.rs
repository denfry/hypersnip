//! The selection has to outlive a one-off capture. wl-copy and xclip hand
//! ownership to a child before they return (#6357).
use super::{ClipApi, Format};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn publish(mime: &str, data: &[u8]) -> Result<(), String> {
    let wayland = crate::linux::wayland();
    let mut command = if wayland {
        let mut c = crate::linux::command("wl-copy");
        c.args(["--type", mime]);
        c
    } else {
        let mut c = Command::new("xclip");
        c.args(["-selection", "clipboard", "-in", "-target", mime]);
        c
    };
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    let result = child.stdin.take().ok_or("no clipboard input")?.write_all(data);
    let status = child.wait().map_err(|e| e.to_string())?;
    result.map_err(|e| e.to_string())?;
    if status.success() { Ok(()) } else { Err(status.to_string()) }
}

pub struct SystemClipboard;

impl SystemClipboard {
    pub fn new() -> Result<Self, String> {
        if crate::linux::wayland() || std::env::var_os("DISPLAY").is_some() { Ok(Self) }
        else { Err("no clipboard on this display".into()) }
    }
}

impl ClipApi for SystemClipboard {
    fn open(&mut self) -> Result<(), String> { Ok(()) }
    fn empty(&mut self) -> Result<(), String> { Ok(()) }
    fn close(&mut self) {}
    fn png_only(&self) -> bool { true }
    fn file(&mut self, path: &Path) -> Result<(), String> {
        publish("text/uri-list", file_list(path)?.as_bytes())
    }
    fn set(&mut self, format: Format, bytes: &[u8]) -> Result<(), String> {
        if format != Format::Png { return Err("unsupported image format".into()); }
        publish("image/png", bytes)
    }
}

fn file_list(path: &Path) -> Result<String, String> {
    let uri = gpui_kit::http_client::Url::from_file_path(path).map_err(|_| "expected an absolute path")?;
    Ok(format!("{uri}\r\n"))
}

pub fn write_text(text: &str) -> Result<(), String> {
    publish("text/plain;charset=utf-8", text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_path_stays_one_item_even_with_a_hash_or_newline() {
        assert_eq!(file_list(Path::new("/a #b\nc.gif")).unwrap(), "file:///a%20%23b%0Ac.gif\r\n");
        assert!(file_list(Path::new("relative")).is_err());
    }
}
