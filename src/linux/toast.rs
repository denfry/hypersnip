//! Keep a clicked notification working after a one-off snip has exited (#6357).
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};

pub fn show(title: &str, lines: &[&str], image: Option<&Path>, launch: Option<&str>) -> Result<(), String> {
    let mut cmd = Command::new("notify-send");
    cmd.args(["--app-name=HyperSnip", "--expire-time=7000"]);
    if let Some(path) = image { cmd.arg("--icon").arg(path); }
    let text = lines.join("\n").replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    if let Some(uri) = launch && crate::snip::kept::parse_uri(uri).is_some() {
        // The helper waits for just this notification. User text and the URI are positional arguments.
        let mut child = Command::new("sh").args(["-c", r#"
notify-send --app-name=HyperSnip --print-id --wait --action=default=HyperSnip --expire-time=7000 --icon "$1" -- "$2" "$3" |
{
    IFS= read -r id || exit 1
    printf '%s\n' "$id"
    exec >/dev/null
    if IFS= read -r result && [ "$result" = default ]; then exec "$4" --open "$5"; fi
}"#, "hypersnip"])
            .arg(image.unwrap_or_else(|| Path::new("hypersnip"))).args([title, &text])
            .arg(std::env::current_exe().map_err(|e| e.to_string())?).arg(uri)
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
        // A running helper does not mean the desktop accepted the notification. Wait only for its ID.
        let out = child.stdout.take().ok_or("no notification output")?;
        std::thread::spawn(move || { let _ = child.wait(); });
        let mut line = String::new();
        BufReader::new(out).read_line(&mut line).map_err(|e| e.to_string())?;
        return line.trim().parse::<u32>().map(|_| ()).map_err(|_| "no desktop notification".into());
    }
    let sent = cmd.args(["--", title, &text]).output().map_err(|e| e.to_string())?;
    if sent.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&sent.stderr).trim().into()) }
}
