//! The folders F1 picks (`DARNER_HOME`, `DARNER_CACHE_DIR`): retired for
//! Indica Native. Storage is fixed under the isolated root in
//! `darner_core::paths`; legacy `folders.txt`, `MOVE_*`, `*_PICKED` and
//! home/cache copies or moves are neither read nor written.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const FILE: &str = "folders.txt";
pub const PICKED_HOME: &str = "DARNER_HOME_PICKED";
pub const PICKED_CACHE: &str = "DARNER_CACHE_DIR_PICKED";
pub const PICKED_DATA: &str = "DARNER_DATA_DIR_PICKED";
pub const HOME: &str = "DARNER_HOME";
pub const CACHE: &str = "DARNER_CACHE_DIR";
pub const DATA: &str = "DARNER_DATA_DIR";
pub const MOVE_HOME_FROM: &str = "MOVE_HOME_FROM";
pub const MOVE_CACHE_FROM: &str = "MOVE_CACHE_FROM";
/// The cache folder under the isolated root.
pub const CACHE_IN_HOME: &str = "cache";

/// The isolated root.
pub fn default_home() -> Option<PathBuf> {
    darner_core::paths::Roots::resolve().ok().map(|roots| roots.root().to_path_buf())
}

/// The retired picker's file under `<root>\config` for reference only.
pub fn file() -> Option<PathBuf> {
    darner_core::paths::Roots::resolve().ok().map(|roots| roots.config_dir().join(FILE))
}

/// Root-local configuration folder (`<root>\config`) for input config files
/// such as keybind presets; `DARNER_HOME` is ignored.
pub fn home() -> Option<PathBuf> {
    darner_core::paths::Roots::resolve().ok().map(|roots| roots.config_dir())
}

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

/// No picks are read; legacy `folders.txt` is ignored.
pub fn read() -> Vec<(String, String)> {
    Vec::new()
}

pub fn text(lines: &[(String, String)]) -> String {
    let mut text = String::from("# Retired: storage lives under the isolated Indica Native root.\r\n");
    for (k, v) in lines {
        text.push_str(&format!("{k}={v}\r\n"));
    }
    text
}

pub fn outside(_var: &str) -> bool {
    false
}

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

/// Retired: moving data/cache outside the root is disabled.
pub fn save_picks(_picked: &[(&str, String)], _home: &Path, _cache: Option<&Path>) -> io::Result<()> {
    Err(io::Error::other("storage folders are fixed under the Indica Native root"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_folder_picks_are_retired() {
        assert!(read().is_empty());
        assert!(save_picks(&[(HOME, r"D:\elsewhere".into())], Path::new(r"D:\now"), None).is_err());
        assert!(!outside(HOME) && !outside(CACHE) && !outside(DATA));
        if let Some(folder) = home() {
            assert!(folder.ends_with("config"), "{}", folder.display());
        }
        if let Some(root) = default_home() {
            assert!(root.ends_with(darner_core::paths::APP_DIR), "{}", root.display());
        }
    }
}
