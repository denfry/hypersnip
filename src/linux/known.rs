use std::path::PathBuf;

pub fn pictures() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    if let Some(base) = crate::linux::config_base()
        && let Ok(dirs) = std::fs::read_to_string(PathBuf::from(base).join("user-dirs.dirs"))
        && let Some(path) = dirs.lines().find_map(|s| s.trim().strip_prefix("XDG_PICTURES_DIR=\"")?.strip_suffix('"'))
    {
        if let Some(dir) = path.strip_prefix("$HOME/") { return Some(home.join(dir)); }
        if std::path::Path::new(path).is_absolute() { return Some(path.into()); }
    }
    Some(home.join("Pictures"))
}
