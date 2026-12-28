//! The old F1 folder picker (`DARNER_HOME`, `DARNER_CACHE_DIR`, `folders.txt`)
//! is retired for Indica Native.
//!
//! All storage lives under the isolated root in [`crate::paths`]. Legacy
//! `folders.txt`, `MOVE_*`, `*_PICKED` and old home/cache moves are neither
//! read nor written; `apply` is a no-op kept for callers that still ask for
//! the start-up hook. The remaining constants/functions keep older callers
//! compiling while they report the fixed root.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The file's old name (kept for references; no longer read or written).
pub const FILE: &str = "folders.txt";
pub const PICKED_HOME: &str = "DARNER_HOME_PICKED";
pub const PICKED_CACHE: &str = "DARNER_CACHE_DIR_PICKED";
pub const PICKED_DATA: &str = "DARNER_DATA_DIR_PICKED";
pub const HOME: &str = "DARNER_HOME";
pub const CACHE: &str = "DARNER_CACHE_DIR";
pub const DATA: &str = "DARNER_DATA_DIR";
pub const MOVE_HOME_FROM: &str = "MOVE_HOME_FROM";
pub const MOVE_CACHE_FROM: &str = "MOVE_CACHE_FROM";
/// The cache's folder under the root.
pub const CACHE_IN_HOME: &str = "cache";

/// The isolated root (`INDICA_ROOT` or `%LOCALAPPDATA%\IndicaNative`).
pub fn default_home() -> Option<PathBuf> {
    crate::paths::Roots::resolve().ok().map(|roots| roots.root().to_path_buf())
}

/// The retired picker's file, under `<root>\config` for reference only.
pub fn file() -> Option<PathBuf> {
    crate::paths::Roots::resolve().ok().map(|roots| roots.config_dir().join(FILE))
}

/// The old home is the isolated root; `DARNER_HOME` is ignored.
pub fn home() -> Option<PathBuf> {
    default_home()
}

/// Parses the old `KEY=value` text (kept for compatibility; not applied).
pub fn parse(text: &str) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = Vec::new();
    for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
        let (k, v) = (k.trim().to_owned(), v.trim().to_owned());
        if k.starts_with('#') {
            continue;
        }
        all.retain(|(old, _)| *old != k);
        all.push((k, v));
    }
    all
}

pub fn value<'a>(lines: &'a [(String, String)], key: &str) -> Option<&'a str> {
    lines.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// No picked folders are read: legacy `folders.txt` is ignored.
pub fn read() -> Vec<(String, String)> {
    Vec::new()
}

/// The file's text for `lines` (kept for compatibility).
pub fn text(lines: &[(String, String)]) -> String {
    let mut text = String::from("# Retired: Indica Native keeps all storage under its isolated root.\r\n");
    for (k, v) in lines {
        text.push_str(&format!("{k}={v}\r\n"));
    }
    text
}

/// No environment variable is treated as an outside folder pick.
pub fn outside(_var: &str) -> bool {
    false
}

/// At a start: nothing is migrated, moved, or read from legacy roots.
///
/// # Safety
/// Kept safe to call before threads: it changes no environment variables.
pub unsafe fn apply() -> Vec<String> {
    Vec::new()
}

/// Writes `text` to `path` through a new file put in its place.
pub fn write_whole(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let new = path.with_extension(format!("new-{}", std::process::id()));
    {
        let mut f = fs::File::create(&new)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    fs::rename(&new, path).inspect_err(|_| drop(fs::remove_file(&new)))
}

/// Retired: moving data/cache folders outside the root is disabled.
pub fn save_picks(_picked: &[(&str, String)], _home: &Path, _cache: Option<&Path>) -> io::Result<()> {
    Err(io::Error::other("storage folders are fixed under the Indica Native root"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_legacy_folder_file_and_moves_are_retired() {
        assert!(read().is_empty());
        assert!(save_picks(&[(HOME, r"D:\elsewhere".into())], Path::new(r"D:\now"), None).is_err());
        assert!(!outside(HOME) && !outside(CACHE) && !outside(DATA));
        let lines = unsafe { apply() };
        assert!(lines.is_empty());
    }

    #[test]
    fn home_is_the_isolated_root_not_the_legacy_darner_folder() {
        if let Some(home) = home() {
            assert!(home.ends_with(crate::paths::APP_DIR), "{}", home.display());
            assert!(!home.ends_with("darner") && !home.ends_with("Indica"));
        }
    }
}
