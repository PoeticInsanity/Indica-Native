//! The start's question for more room for the game's shaders in NVIDIA's driver ([`super::driver_profile`]).
//!
//! The driver reads its size when the game's process begins, and only an administrator may change it. So a start that finds too little has this program
//! do it as administrator (`nv-profile --mb`), for which Windows asks the player, and the game begins again with it. If nothing came of it, the file
//! [`DECLINED`] stays in Darner's folder, and later starts only say what to do. `DARNER_NV_HEAP_OFFER=0`: never asked.
use std::path::Path;

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

const DECLINED: &str = "nv-heap-declined";

/// MiB for a card with so much memory: less if it has only 8 GB (`docs/troubleshooting-and-crashes.md`).
fn enough_for(memory: u64) -> u32 {
    if memory < 10 << 30 { 1024 } else { 2048 }
}

/// Whether there is more now, for which the game has to begin again: `ask` has it changed, `there` looks whether it is.
fn raised(home: &Path, setting: Option<&str>, ask: impl FnOnce() -> Result<(), String>, there: impl FnOnce() -> bool) -> bool {
    let declined = home.join(DECLINED);
    if setting.is_some_and(|text| text.trim() == "0") || declined.exists() {
        return false;
    }
    let why = match ask() {
        Ok(()) if there() => return true,
        Ok(()) => "the driver has no more than before".to_owned(),
        Err(why) => why,
    };
    // (Or every start would ask.)
    let left = std::fs::create_dir_all(home).and_then(|()| std::fs::write(&declined, "asked once; F1 > Memory > NVIDIA shader heap sets it\r\n"));
    let next = left.map_or_else(|e| format!("could not be kept: {e}"), |()| "keeps later starts from asking".to_owned());
    tracing::warn!("PC renderer: no more room for this program's programs: {why}; {} {next}", declined.display());
    false
}

/// Has Windows ask the player for more room on the card with so much memory. True: it is `there`, and the game has to begin again for it.
pub(super) fn asked_for(memory: u64, there: impl FnOnce() -> bool) -> bool {
    // (A process that only compiles works for a game that has asked.)
    let Some(home) = crate::panels::darner_folder().filter(|_| super::only_compiles().is_none()) else { return false };
    let mib = enough_for(memory);
    let ask = || {
        tracing::info!("PC renderer: the driver keeps too little room for this program's programs; Windows asks for an administrator's yes to {mib} MiB");
        as_administrator(mib)
    };
    raised(&home, std::env::var("DARNER_NV_HEAP_OFFER").ok().as_deref(), ask, there)
}

/// This program as administrator, to tell the driver (`start.rs`), until it is done.
fn as_administrator(mib: u32) -> Result<(), String> {
    let wide = |text: &std::ffi::OsStr| std::os::windows::ffi::OsStrExt::encode_wide(text).chain([0]).collect::<Vec<u16>>();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (verb, file, arguments) = (wide("runas".as_ref()), wide(exe.as_os_str()), wide(format!("nv-profile --mb {mib}").as_ref()));
    let mut asked = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: arguments.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    // SAFETY: texts with an end that live through the call; the process it gives is ours to close.
    unsafe {
        if ShellExecuteExW(&mut asked) == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        if asked.hProcess.is_null() {
            return Err("Windows began no process".into());
        }
        let mut code = 1;
        WaitForSingleObject(asked.hProcess, INFINITE);
        GetExitCodeProcess(asked.hProcess, &mut code);
        CloseHandle(asked.hProcess);
        if code == 0 { Ok(()) } else { Err(format!("nv-profile ended with {code}")) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// An empty folder of the test's own, not made yet.
    fn folder(name: &str) -> std::path::PathBuf {
        let at = std::env::temp_dir().join(format!("darner-room-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&at);
        at
    }

    #[test]
    fn the_game_begins_again_once_there_is_room() {
        let home = folder("yes");
        let asked = Cell::new(0);
        let ask = || {
            asked.set(asked.get() + 1);
            Ok(())
        };
        assert!(raised(&home, None, ask, || true));
        assert_eq!(asked.get(), 1);
        assert!(!home.join(DECLINED).exists());
        // (Any other value than 0 asks too.)
        assert!(raised(&home, Some("1"), || Ok(()), || true));
    }

    #[test]
    fn after_a_no_later_starts_do_not_ask_until_the_file_is_gone() {
        let home = folder("no");
        assert!(!raised(&home, None, || Err("the player said no".into()), || unreachable!("nothing was changed")));
        assert!(home.join(DECLINED).is_file());
        assert!(!raised(&home, None, || unreachable!("asked again"), || true));
        std::fs::remove_file(home.join(DECLINED)).unwrap();
        assert!(raised(&home, None, || Ok(()), || true));
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// Else every start would ask, begin again, and ask.
    #[test]
    fn a_yes_that_changed_nothing_does_not_begin_again() {
        let home = folder("nothing");
        assert!(!raised(&home, None, || Ok(()), || false));
        assert!(!raised(&home, None, || unreachable!("asked again"), || true));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn who_turned_it_off_is_not_asked() {
        let home = folder("off");
        assert!(!raised(&home, Some(" 0"), || unreachable!("asked"), || true));
        assert!(!home.exists());
    }

    #[test]
    fn a_card_of_8_gb_gives_less() {
        // (As Windows tells of an RTX 3060 Ti and of an RTX 5070.)
        assert_eq!((enough_for(8018 << 20), enough_for(11_867 << 20)), (1024, 2048));
    }
}
