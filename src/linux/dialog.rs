use std::path::{Path, PathBuf};
use std::process::Command;

pub fn choose(initial: Option<&Path>, name: &str, ext: &str) -> Result<Option<PathBuf>, String> {
    let mut file = initial.unwrap_or_else(|| Path::new("")).join(name);
    if file.extension().is_none() { file.set_extension(ext); }
    let out = Command::new("zenity").args(["--file-selection", "--save", "--confirm-overwrite", "--filename"])
        .arg(&file).arg(format!("--file-filter=*.{ext}")).output().map_err(|e| e.to_string())?;
    if out.status.code() == Some(1) { return Ok(None); }
    if !out.status.success() { return Err(String::from_utf8_lossy(&out.stderr).trim().into()); }
    let text = String::from_utf8(out.stdout).map_err(|e| e.to_string())?;
    let path = PathBuf::from(text.trim_end_matches('\n'));
    Ok(path.is_absolute().then_some(path))
}

pub fn save_as(initial_dir: Option<&Path>, default_name: &str, ext: &str) -> Option<PathBuf> {
    choose(initial_dir, default_name, ext).unwrap_or_else(|e| {
        log::warn!("save: {e}");
        None
    })
}
