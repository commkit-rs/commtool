//! Application preferences are independent of workspaces and imported logs.
use crate::{Result, logfile, trace::BufferLimits};
use std::{env, fs, path::PathBuf};

fn path() -> Result<PathBuf> {
    #[cfg(windows)]
    if let Ok(exe) = env::current_exe()
        && exe.with_extension("portable").is_file()
    {
        return Ok(exe.with_file_name("buffer.json"));
    }
    #[cfg(windows)]
    let root = env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let root = env::home_dir().map(|p| p.join("Library/Application Support"));
    #[cfg(all(unix, not(target_os = "macos")))]
    let root = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::home_dir().map(|p| p.join(".config")));
    Ok(root
        .ok_or("Cannot locate user settings")?
        .join("commtool")
        .join("buffer.json"))
}

pub fn load() -> BufferLimits {
    path()
        .ok()
        .and_then(|p| fs::read(p).ok())
        .and_then(|v| serde_json::from_slice::<BufferLimits>(&v).ok())
        .and_then(|limits| limits.validate().ok())
        .unwrap_or_default()
}

pub fn save(limits: BufferLimits) -> Result<()> {
    let path = path()?;
    fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    logfile::save(&path, |w| {
        serde_json::to_writer_pretty(w, &limits).map_err(|e| e.to_string())
    })
}
