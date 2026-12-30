//! Personal-build-only optional sound for a genuine achievement unlock.
//!
//! The user supplied one exact MP3 at build time through
//! `INDICA_ACHIEVEMENT_SOUND_PATH`; its bytes are embedded in the binary and
//! never read from Downloads at runtime. Playback writes a short-lived private
//! copy under the user's temp folder and opens that copy with Windows' MCI
//! player on a dedicated worker thread, removing the copy after `close`. Public
//! builds, missing/absent embedded bytes and playback errors are silent. No
//! Downloads path, window, helper process, system setting or engine audio mixer
//! is touched.

use std::sync::atomic::{AtomicU64, Ordering};

/// Exact size of the user-supplied `xbox-360-achievement-sound.mp3`.
pub(super) const EXPECTED_SIZE: usize = 20_826;
/// SHA-256 of the exact user-supplied MP3 embedded by the personal build.
pub(super) const EXPECTED_SHA256: &str = "fc91ac82495869b191e70a3bf555f7f5b44ef63704da0bae4106414bb1f40bae";

include!(concat!(env!("OUT_DIR"), "/embedded_achievement_sound.rs"));

static NEXT_ALIAS: AtomicU64 = AtomicU64::new(0);

/// The bytes embedded when this build was compiled with the user-supplied
/// private audio asset; `None` for builds without it.
pub(super) fn embedded_sound() -> Option<&'static [u8]> {
    EMBEDDED_SOUND
}

/// The seam used by production and tests: no playback when the build is not
/// personal, no embedded sound is present, or the player fails. The injected
/// player is called at most once per trigger. Playback failure is silent: the
/// visual toast is independent.
pub(super) fn trigger_with(
    personal: bool,
    embedded: Option<&'static [u8]>,
    play: &mut dyn FnMut(&'static [u8]) -> Result<(), String>,
) {
    if !personal {
        return;
    }
    let Some(bytes) = embedded else {
        return;
    };
    let _ = play(bytes);
}

/// Production trigger for one accepted fresh unlock. Personal builds only;
/// dispatches the embedded bytes off-thread to OS playback. Any failure
/// (missing embedded asset, temp write error, MCI error, thread spawn failure)
/// is silent.
pub(super) fn play_unlock_sound() {
    if !crate::presence::personal_build_default() {
        return;
    }
    trigger_with(true, embedded_sound(), &mut |bytes| spawn_playback(bytes));
}

/// Runs blocking OS playback on a dedicated worker thread; the caller returns
/// without waiting and never plays in-process on the achievements worker.
fn spawn_playback(bytes: &'static [u8]) -> Result<(), String> {
    std::thread::Builder::new()
        .name("ach-sound".into())
        .spawn(move || play_file_os(bytes))
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Writes an exact private copy of the embedded bytes under the OS temp folder
/// using create-new, returning its path only when the whole file was written.
fn write_private_temp_copy(bytes: &[u8], alias: &str) -> Option<std::path::PathBuf> {
    use std::io::Write;

    let path = std::env::temp_dir().join(format!("{alias}.mp3"));
    let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).ok();
    let mut file = match file {
        Some(file) => file,
        None => return None,
    };
    if file.write_all(bytes).is_err() || file.flush().is_err() {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return None;
    }
    Some(path)
}

#[cfg(windows)]
fn play_file_os(bytes: &'static [u8]) {
    use windows_sys::Win32::Media::Multimedia::mciSendStringW;

    let alias = format!("indica_ach_{}_{}", std::process::id(), NEXT_ALIAS.fetch_add(1, Ordering::Relaxed));
    let Some(path) = write_private_temp_copy(bytes, &alias) else {
        return;
    };
    let wide = |command: &str| command.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    // `open`/`play wait`/`close` all run on this dedicated thread only. MCI
    // errors are ignored; no return buffer or callback window is used.
    // SAFETY: every command is a live NUL-terminated UTF-16 string for the call;
    // MCI receives a null callback window and no return buffer.
    unsafe {
        let open = wide(&format!("open \"{}\" type mpegvideo alias {alias}", path.display()));
        if mciSendStringW(open.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut()) == 0 {
            let play = wide(&format!("play {alias} wait"));
            let _ = mciSendStringW(play.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut());
            let close = wide(&format!("close {alias}"));
            let _ = mciSendStringW(close.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut());
        }
    }
    let _ = std::fs::remove_file(&path);
}

#[cfg(not(windows))]
fn play_file_os(bytes: &'static [u8]) {
    let alias = format!("indica_ach_{}_{}", std::process::id(), NEXT_ALIAS.fetch_add(1, Ordering::Relaxed));
    if let Some(path) = write_private_temp_copy(bytes, &alias) {
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_sound_is_exact_user_supplied_mp3() {
        let bytes = embedded_sound().expect("personal test build must embed the supplied MP3");
        assert_eq!(bytes.len(), EXPECTED_SIZE, "exact user-supplied MP3 size");
        assert_eq!(crate::optional_mods::sha256_hex(bytes), EXPECTED_SHA256, "exact user-supplied MP3 SHA-256");
    }

    #[test]
    fn public_build_never_touches_playback() {
        let mut calls = 0usize;
        trigger_with(false, embedded_sound(), &mut |_| {
            calls += 1;
            Ok(())
        });
        assert_eq!(calls, 0, "non-personal build must stay silent");
    }

    #[test]
    fn absent_embedded_sound_is_silent() {
        let mut calls = 0usize;
        trigger_with(true, None, &mut |_| {
            calls += 1;
            Ok(())
        });
        assert_eq!(calls, 0, "a build without embedded bytes stays silent");
    }

    #[test]
    fn embedded_bytes_are_dispatched_once_and_errors_are_silent() {
        let embedded = embedded_sound().expect("personal test build must embed the supplied MP3");
        let mut seen = Vec::new();
        trigger_with(true, Some(embedded), &mut |bytes| {
            seen.push(bytes);
            Err("simulated playback error".to_owned())
        });
        assert_eq!(seen.len(), 1, "one trigger invokes the seam at most once");
        assert_eq!(seen[0].as_ptr(), embedded.as_ptr(), "the embedded bytes themselves are dispatched");
        assert_eq!(seen[0].len(), EXPECTED_SIZE);
        let mut later = 0usize;
        trigger_with(true, Some(embedded), &mut |_| {
            later += 1;
            Ok(())
        });
        assert_eq!(later, 1, "a later fresh unlock can try again");
    }

    #[test]
    fn private_temp_copy_is_exact_and_removed_by_caller() {
        let bytes = embedded_sound().expect("personal test build must embed the supplied MP3");
        let alias = format!("indica-ach-test-{}-{}", std::process::id(), NEXT_ALIAS.fetch_add(1, Ordering::Relaxed));
        let path = write_private_temp_copy(bytes, &alias).expect("temp copy");
        assert!(path.starts_with(std::env::temp_dir()));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(&path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn sound_source_has_no_downloads_or_profile_fallback_and_uses_embedded_bytes() {
        let source = include_str!("sound.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        // Doc comments describe the removed behavior; audit the compiled code only.
        let production = production
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let lower = production.to_ascii_lowercase();
        assert!(production.contains("EMBEDDED_SOUND"));
        assert!(production.contains("personal_build_default"));
        assert!(!lower.contains("downloads"));
        assert!(!lower.contains("userprofile"));
        assert!(!lower.contains("folderid_downloads"));
        assert!(!lower.contains("shgetknownfolderpath"));
        assert!(!lower.contains("xbox_notification"));
        assert!(!production.contains("Rudy"));
        assert!(!production.contains("C:\\Users\\"));
    }
}
