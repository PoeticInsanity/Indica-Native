//! What Darner's versions with the console's program of their own ("Classic") left in the cache: the list of the game's pipelines, which the Windows
//! program is glad of ([`list_of`]), and the shaders and pipelines made for it, which nothing uses any more (`darner clear-shaders`).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use darner_core::i18n;

/// The folder of the marks of finished preloads, in the cache.
const MARKS: &str = "warmed";
const PIPELINE_LIST: &str = "created-pipelines.bin";
const SHADER_STORE: &str = "created-shaders.bin";
const BOOK_HEADER_BYTES: u64 = 8;

/// No list (or just its eight-byte header) means the game has yet to record a pipeline.
fn has_list(pipelines: &Path) -> bool {
    match std::fs::metadata(pipelines.join(PIPELINE_LIST)) {
        Ok(m) => m.len() > BOOK_HEADER_BYTES,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound, // let the preloader report read errors
    }
}

/// The list of the game's pipelines that earlier runs of the title at `exe`
/// wrote under the isolated root cache, if there is one. No legacy cache is
/// searched or carried over.
#[cfg(windows)]
pub(crate) fn list_of(exe: &Path) -> Option<std::path::PathBuf> {
    let dir = crate::title::pipelines_for(Some(exe)).ok()?;
    has_list(&dir).then(|| dir.join(PIPELINE_LIST)).filter(|list| list.is_file())
}

/// The pipelines' folder's entries `clear_shaders` deletes: the blobs' folders,
/// the game's list of pipelines with its shaders and the lists beside it, and the preload's
/// own files. Nothing else in a folder the settings may have named is touched.
fn is_shader_entry(name: &str, dir: bool) -> bool {
    if dir {
        return name == "blobs" || name.starts_with("blobs-");
    }
    matches!(
        name,
        "created-pipelines.bin"
            | "created-shaders.bin"
            | "quad-pipelines.txt"
            | "drawn-pipelines.txt"
            | "warm-done.txt"
            | "warm-bad.txt"
            | "slow-pipelines.txt"
            | "preload-index.bin"
    )
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

/// Deletes the preload marks and translated shaders in `cache` and the pipelines' entries
/// ([`is_shader_entry`]) in `pipelines`; returns how many bytes they held. What is not there
/// is not an error.
fn clear_shaders_in(cache: &Path, pipelines: &Path) -> std::io::Result<u64> {
    let mut freed = 0;
    // Invalidate every build's records: they refer to the shaders about to be cleared.
    let marks = cache.join(MARKS);
    if marks.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        for entry in std::fs::read_dir(marks)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let stem = name.strip_suffix(".partial").unwrap_or(name);
            let hash = stem.strip_prefix("shared-").unwrap_or(stem);
            if hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && entry.file_type()?.is_file() {
                freed += entry.metadata()?.len();
                std::fs::remove_file(entry.path())?;
            }
        }
    }
    let shaders = cache.join("shaders");
    if shaders.is_dir() {
        freed += dir_size(&shaders);
        std::fs::remove_dir_all(&shaders)?;
    }
    let entries = match std::fs::read_dir(pipelines) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(freed),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        let is_dir = entry.file_type()?.is_dir();
        if !is_shader_entry(&entry.file_name().to_string_lossy(), is_dir) {
            continue;
        }
        if is_dir {
            freed += dir_size(&entry.path());
            std::fs::remove_dir_all(entry.path())?;
        } else {
            freed += entry.metadata().map_or(0, |m| m.len());
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(freed)
}

/// `darner clear-shaders [EXE]`: deletes what is kept there. Settings, saves and logs are not in the cache and stay; so does what the Windows program
/// goes by, in the folder `native` beside `darner.exe`, and the graphics driver's own shader cache, which Windows' Disk Cleanup clears.
pub(crate) fn clear_shaders(exe: Option<&Path>) -> Result<()> {
    let cfg = darner_core::Config::load()?;
    let pipelines = crate::title::pipelines_for(exe)?;
    println!("{}", i18n::format("preload.clear.clearing", &[&cfg.cache_dir.display()]));
    let freed = clear_shaders_in(&cfg.cache_dir, &pipelines)
        .with_context(|| format!("clearing the shader cache in {} (is the game still running?)", cfg.cache_dir.display()))?;
    println!("{}", i18n::format("preload.clear.done", &[&format!("{:.0}", freed as f64 / 1e6)]));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("darner-preload-start-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn clearing_deletes_the_shaders_and_pipelines_and_nothing_else() {
        let cache = scratch("clear");
        let pipelines = cache.join("pipelines");
        for (path, bytes) in [
            ("shaders/ab/entry", 10usize),
            ("warmed/0123456789abcdef", 0),
            ("warmed/0123456789abcdef.partial", 12),
            ("warmed/shared-fedcba9876543210", 0),
            ("warmed/other.txt", 3),
            ("pipelines/blobs-windows-v1-x/ab/cd", 20),
            ("pipelines/blobs/ab/cd", 11),
            ("pipelines/created-pipelines.bin", 30),
            ("pipelines/created-shaders.bin", 40),
            ("pipelines/drawn-pipelines.txt", 1),
            ("pipelines/warm-done.txt", 2),
            ("pipelines/preload-index.bin", 3),
            ("pipelines/someone-elses.txt", 4),
            ("images/kept", 5),
        ] {
            let path = cache.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, vec![0u8; bytes]).unwrap();
        }
        let freed = clear_shaders_in(&cache, &pipelines).unwrap();
        let left: Vec<bool> = ["shaders", "pipelines/blobs-windows-v1-x", "pipelines/blobs", "pipelines/created-pipelines.bin", "pipelines/someone-elses.txt", "images/kept"]
            .iter()
            .map(|p| cache.join(p).exists())
            .collect();
        assert!(!cache.join("warmed/0123456789abcdef").exists());
        assert!(!cache.join("warmed/0123456789abcdef.partial").exists());
        assert!(!cache.join("warmed/shared-fedcba9876543210").exists());
        assert!(cache.join("warmed/other.txt").is_file());
        let again = clear_shaders_in(&cache, &cache.join("not-there")).unwrap();
        let _ = std::fs::remove_dir_all(&cache);
        assert_eq!(freed, 10 + 12 + 20 + 11 + 30 + 40 + 1 + 2 + 3);
        assert_eq!(left, [false, false, false, false, true, true]);
        assert_eq!(again, 0);
    }
}
