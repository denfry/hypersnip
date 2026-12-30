//! Never replace an entry the user created in their own autostart folder (#6357).
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const APP: &str = "[Desktop Entry]\nType=Application\nName=HyperSnip\nCategories=Graphics;\nStartupWMClass=io.github.gelenmedya.HyperSnip\nX-HyperSnip-Launcher=true\n";
const START: &str = "[Desktop Entry]\nType=Application\nName=HyperSnip\nX-HyperSnip-Autostart=true\n";

fn path() -> Option<PathBuf> {
    let base = std::env::var_os("HYPERSNIP_CONFIG_DIR").filter(|v| !v.is_empty()).or_else(crate::linux::profile)?;
    Some(PathBuf::from(base).join("autostart/hypersnip.desktop"))
}

fn launcher(profile: Option<PathBuf>, data: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    let dir = data.filter(|p| p.is_absolute()).or_else(|| home.map(|h| h.join(".local/share")))?;
    // A test copy cannot create a shortcut in the real application menu.
    if let Some(profile) = profile && (!profile.is_absolute() || !dir.starts_with(profile)) { return None; }
    Some(dir.join("applications/io.github.gelenmedya.HyperSnip.desktop"))
}

// GNOME needs a desktop entry to give a keyboard shortcut to this program alone (issue 6357).
pub fn application(on: bool, exe: &Path) {
    let profile = ["HYPERSNIP_CONFIG_DIR", "RUSTYFILES_CONFIG_DIR"].into_iter()
        .find_map(|k| std::env::var_os(k).filter(|v| !v.is_empty())).map(PathBuf::from);
    if let Some(path) = launcher(profile, std::env::var_os("XDG_DATA_HOME").map(PathBuf::from), std::env::home_dir())
        && let Err(e) = write(&path, on, exe, APP, "--settings") {
        log::warn!("could not update the HyperSnip launcher: {e}");
    }
}

fn ours(path: &Path, header: &str, action: &str) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_file())
        && fs::read_to_string(path).is_ok_and(|s| s.starts_with(header) && s.contains("\nExec=") && s.ends_with(&format!(" {action}\n")))
}

fn current(path: &Path) -> bool { ours(path, START, "--resident") }

pub fn is_on() -> bool { path().is_some_and(|p| current(&p)) }

fn entry(exe: &Path) -> Option<String> {
    let path = exe.to_str()?;
    if !exe.is_absolute() || path.chars().any(char::is_control) { return None; }
    let mut command = String::new();
    for c in path.chars() {
        if matches!(c, '\\' | '"' | '$' | '`') { command.push_str("\\\\"); }
        if c == '\\' { command.push('\\'); }
        if c == '%' { command.push('%'); }
        command.push(c);
    }
    Some(format!("\"{command}\""))
}

fn update(path: &Path, on: bool, exe: &Path) -> io::Result<()> {
    write(path, on, exe, START, "--resident")
}

fn write(path: &Path, on: bool, exe: &Path, header: &str, action: &str) -> io::Result<()> {
    let existed = ours(path, header, action);
    if !on {
        if existed { fs::remove_file(path)?; }
        return Ok(());
    }
    let command = entry(exe).ok_or(io::ErrorKind::InvalidInput)?;
    let mut text = header.to_string();
    if header == APP {
        let icon = exe.with_file_name("hypersnip-256.png");
        let icon = icon.to_str().filter(|_| icon.is_file()).unwrap_or("applets-screenshooter");
        text.push_str(&format!("Icon={}\n", icon.replace('\\', "\\\\")));
    }
    text.push_str(&format!("Exec={command} {action}\n"));
    if existed && fs::read_to_string(path).is_ok_and(|s| s == text) { return Ok(()); }
    fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut out = fs::File::create_new(&temp)?;
    let result = out.write_all(text.as_bytes()).and_then(|_| {
        if existed && ours(path, header, action) { fs::rename(&temp, path) } else { fs::hard_link(&temp, path) }
    });
    let _ = fs::remove_file(temp);
    result
}

pub fn set(on: bool, exe: &Path) -> bool {
    path().is_some_and(|p| update(&p, on, exe).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_private_profile_leaves_the_desktop_menu_alone() {
        let home = || Some(PathBuf::from("/home/me"));
        let test = || Some(PathBuf::from("/test"));
        assert!(launcher(test(), None, home()).is_none());
        assert!(launcher(test(), Some("/test-user/data".into()), home()).is_none());
        assert!(launcher(test(), Some("/test/data".into()), home()).unwrap().starts_with("/test/data"));
        assert!(launcher(None, Some("relative".into()), home()).unwrap().starts_with("/home/me/.local/share"));
        let file = std::env::temp_dir().join(format!("hs-menu-{}.desktop", std::process::id()));
        let install = |on| write(&file, on, Path::new("/test/hs"), APP, "--settings").unwrap();
        install(true);
        assert!(ours(&file, APP, "--settings"));
        assert!(!current(&file));
        update(&file, false, Path::new("/test/hs")).unwrap();
        assert!(file.is_file());
        install(false);
        assert!(!file.exists());
    }

    #[test]
    fn only_our_own_entry_follows_an_update() {
        let path = std::env::temp_dir().join(format!("hs-{}.desktop", std::process::id()));
        let exe = Path::new("/a b/100%/hypersnip");
        update(&path, true, exe).unwrap();
        assert!(fs::read_to_string(&path).unwrap().ends_with("\"/a b/100%%/hypersnip\" --resident\n"));
        update(&path, true, Path::new("/other/hypersnip")).unwrap();
        assert!(current(&path));
        update(&path, false, exe).unwrap();
        assert!(!path.exists());
        fs::write(&path, "other").unwrap();
        assert!(update(&path, true, exe).is_err());
        update(&path, false, exe).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "other");
        fs::remove_file(path).unwrap();
        assert!(entry(Path::new("/a\nb")).is_none());
    }
}
