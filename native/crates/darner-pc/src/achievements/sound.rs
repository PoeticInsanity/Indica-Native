//! Personal-build-only optional sound for a genuine achievement unlock.
//!
//! The user supplied one local MP3 in place:
//! `%USERPROFILE%\Downloads\xbox-360-achievement-sound.mp3` (resolved through
//! Windows' Downloads known folder, with a `USERPROFILE\Downloads` fallback).
//! The file is never copied, embedded, transformed or distributed; it is only
//! opened at its original path by Windows' MCI player on a short-lived worker
//! thread. Public builds, missing files and playback errors are silent. No
//! window, helper process, system setting or engine audio mixer is touched.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Exact filename in the user's Downloads folder. There is deliberately no
/// fallback to another folder or an older notification sound.
pub(super) const FILE_NAME: &str = "xbox-360-achievement-sound.mp3";

static NEXT_ALIAS: AtomicU64 = AtomicU64::new(0);

/// A regular, non-reparse file at the exact path (missing or any error is silent).
fn regular_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if metadata_is_reparse(&meta) || !meta.is_file() {
        return false;
    }
    true
}

fn metadata_is_reparse(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Resolves the sound path from injected known-folder / profile values. The
/// known Downloads folder wins; only if it is absent does `USERPROFILE\Downloads`
/// apply. Relative/empty roots are rejected. No other folder is consulted.
fn sound_path_in(downloads: Option<&Path>, userprofile: Option<&Path>) -> Option<PathBuf> {
    let base = downloads
        .filter(|path| !path.as_os_str().is_empty() && path.is_absolute())
        .map(Path::to_path_buf)
        .or_else(|| {
            userprofile
                .filter(|path| !path.as_os_str().is_empty() && path.is_absolute())
                .map(|home| home.join("Downloads"))
        })?;
    Some(base.join(FILE_NAME))
}

/// The seam used by production and tests: no playback when the build is not
/// personal, the file is missing/not a regular non-reparse file, or the player
/// fails. The injected player is called at most once per trigger.
pub(super) fn trigger_with(
    personal: bool,
    downloads: Option<&Path>,
    userprofile: Option<&Path>,
    play: &mut dyn FnMut(&Path) -> Result<(), String>,
) {
    if !personal {
        return;
    }
    let Some(path) = sound_path_in(downloads, userprofile) else {
        return;
    };
    if !regular_file(&path) {
        return;
    }
    // Playback failure is intentionally silent: the visual toast is independent.
    let _ = play(&path);
}

/// Production trigger for one accepted fresh unlock. Personal builds only;
/// resolves the real Downloads folder and spawns off-thread OS playback. Any
/// failure (missing file, MCI error, thread spawn failure) is silent.
pub(super) fn play_unlock_sound() {
    if !crate::presence::personal_build_default() {
        return;
    }
    let downloads = known_downloads();
    let home = std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()).map(PathBuf::from);
    trigger_with(true, downloads.as_deref(), home.as_deref(), &mut |path| spawn_playback(path.to_path_buf()));
}

#[cfg(windows)]
fn known_downloads() -> Option<PathBuf> {
    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath};

    // SAFETY: plain known-folder query; the returned buffer is read up to its
    // NUL terminator and freed with the matching allocator before returning.
    unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DONT_VERIFY, None).ok()?;
        let ptr = raw.0;
        if ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        let path = PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(ptr, len)));
        CoTaskMemFree(Some(ptr as *const c_void));
        (!path.as_os_str().is_empty() && path.is_absolute()).then_some(path)
    }
}

#[cfg(not(windows))]
fn known_downloads() -> Option<PathBuf> {
    None
}

/// Runs blocking OS playback on a dedicated worker thread; the caller (already
/// the achievements worker, never the render thread) returns without waiting.
fn spawn_playback(path: PathBuf) -> Result<(), String> {
    std::thread::Builder::new()
        .name("ach-sound".into())
        .spawn(move || play_file_os(&path))
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(windows)]
fn play_file_os(path: &Path) {
    use windows_sys::Win32::Media::Multimedia::mciSendStringW;

    let alias = format!("indica_ach_{}_{}", std::process::id(), NEXT_ALIAS.fetch_add(1, Ordering::Relaxed));
    let wide = |command: &str| command.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    // `open`/`play wait`/`close` all run on this dedicated thread only. MCI
    // errors are ignored; no return buffer or callback window is used.
    // SAFETY: every command is a live NUL-terminated UTF-16 string for the call;
    // MCI receives a null callback window and no return buffer.
    unsafe {
        let open = format!("open \"{}\" type mpegvideo alias {alias}", path.display());
        let open = wide(&open);
        if mciSendStringW(open.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut()) != 0 {
            return;
        }
        let play = wide(&format!("play {alias} wait"));
        let _ = mciSendStringW(play.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut());
        let close = wide(&format!("close {alias}"));
        let _ = mciSendStringW(close.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut());
    }
}

#[cfg(not(windows))]
fn play_file_os(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("indica-ach-sound-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        base
    }

    fn put_sound(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(FILE_NAME), b"synthetic fixture, never played").unwrap();
    }

    #[test]
    fn public_build_never_touches_paths_or_playback() {
        let dir = scratch("public");
        put_sound(&dir);
        let mut calls = Vec::new();
        trigger_with(false, Some(&dir), None, &mut |path| {
            calls.push(path.to_path_buf());
            Ok(())
        });
        assert!(calls.is_empty(), "non-personal build must stay silent: {calls:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn known_downloads_wins_then_userprofile_fallback() {
        let root = scratch("paths");
        let downloads = root.join("known-downloads");
        let home = root.join("profile-home");
        put_sound(&home.join("Downloads"));
        // Known Downloads folder exists; it wins over USERPROFILE/Downloads.
        put_sound(&downloads);
        let mut calls = Vec::new();
        trigger_with(true, Some(&downloads), Some(&home), &mut |path| {
            calls.push(path.to_path_buf());
            Ok(())
        });
        assert_eq!(calls, vec![downloads.join(FILE_NAME)], "known Downloads folder first");
        // Without a known Downloads folder, USERPROFILE/Downloads is the fallback.
        calls.clear();
        trigger_with(true, None, Some(&home), &mut |path| {
            calls.push(path.to_path_buf());
            Ok(())
        });
        assert_eq!(calls, vec![home.join("Downloads").join(FILE_NAME)], "USERPROFILE Downloads fallback");
        // Relative/empty values are rejected; an invalid known folder falls back
        // only to an absolute USERPROFILE, never to a relative/current path.
        assert_eq!(sound_path_in(Some(Path::new("relative")), Some(&home)), Some(home.join("Downloads").join(FILE_NAME)));
        assert!(sound_path_in(Some(Path::new("relative")), None).is_none());
        assert!(sound_path_in(None, Some(Path::new(""))).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn old_notification_in_music_is_never_a_fallback() {
        let root = scratch("old-music");
        let home = root.join("home");
        let downloads = home.join("Downloads");
        std::fs::create_dir_all(home.join("Music")).unwrap();
        std::fs::write(home.join("Music").join("xbox_notification.mp3"), b"old fixture").unwrap();
        std::fs::create_dir_all(&downloads).unwrap();
        let mut calls = Vec::new();
        trigger_with(true, None, Some(&home), &mut |path| {
            calls.push(path.to_path_buf());
            Ok(())
        });
        assert!(calls.is_empty(), "missing new Downloads file must be silent even with old Music file: {calls:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_or_non_regular_file_is_silent() {
        let root = scratch("missing");
        let downloads = root.join("Downloads");
        // Missing Downloads/file.
        let mut calls = 0usize;
        trigger_with(true, Some(&downloads), None, &mut |_| {
            calls += 1;
            Ok(())
        });
        assert_eq!(calls, 0);
        // Exact path is a directory, not a regular file.
        std::fs::create_dir_all(downloads.join(FILE_NAME)).unwrap();
        trigger_with(true, Some(&downloads), None, &mut |_| {
            calls += 1;
            Ok(())
        });
        assert_eq!(calls, 0, "non-regular file must be silent");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn playback_error_is_silent_and_attempted_once_per_trigger() {
        let dir = scratch("error");
        put_sound(&dir);
        let mut attempts = 0usize;
        let mut seen = Vec::new();
        trigger_with(true, Some(&dir), None, &mut |path| {
            attempts += 1;
            seen.push(path.to_path_buf());
            Err("simulated playback error".to_owned())
        });
        assert_eq!(attempts, 1, "one trigger invokes the seam at most once");
        assert_eq!(seen, vec![dir.join(FILE_NAME)]);
        // The failure is swallowed; a later accepted fresh unlock can try again.
        trigger_with(true, Some(&dir), None, &mut |_| {
            attempts += 1;
            Ok(())
        });
        assert_eq!(attempts, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sound_source_has_one_exact_downloads_file_and_no_legacy_music_path() {
        let source = include_str!("sound.rs");
        // Strip the test module so test fixtures for the old path do not count.
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(production.contains("xbox-360-achievement-sound.mp3"));
        assert!(production.contains("FOLDERID_Downloads"));
        assert!(production.contains("USERPROFILE"));
        assert!(!production.contains("xbox_notification"));
        assert!(!production.to_ascii_lowercase().contains("music"));
        assert!(!production.contains("Rudy"));
        assert!(!production.contains("C:\\Users\\"));
    }
}
