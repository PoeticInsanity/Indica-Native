//! VODKA (a larp-based host) has a keyboard and mouse mode of its own: a pretend controller from the
//! keys, mouse look, its own game-action bindings and key prompts. They change the same places in
//! the game as truekeys, so with truekeys they have to be off.
//!
//! Under Indica Native the VODKA start-up check is read-only: it never reads or writes VODKA's
//! `bindings.ini` or any other game file, and `vodka = on` never edits or restores that file. If
//! VODKA's launcher hands over its bindings file (`LARP_MNK_BINDINGS`), the check only writes a
//! warning to the log telling the player to put `Enabled = 0` in that file by hand (or to start
//! without VODKA). TrueKeys by FiveNine keeps its own settings in the isolated root; user overrides
//! are untouched.

use alloc::string::String;

/// VODKA's on / off words (its `parse_flag`); `None`: neither.
pub fn flag(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Some(true),
        "0" | "off" | "false" | "no" => Some(false),
        _ => None,
    }
}

/// What the start-up check found (for the log only; never a file change).
#[derive(Debug, PartialEq)]
pub enum Found {
    /// Not started by VODKA's launcher (no `LARP_MNK_BINDINGS`), or `LARP_MNK=0` has the mode off.
    NoFile,
    /// Started by VODKA; its own keyboard mode may be on and a warning is logged.
    Warned,
}

/// The start-up check for the environment's VODKA handoff. `vodka`: the `vodka = on` option; it
/// changes only the warning text, never a file. Returns what was found and a log line.
fn check_with(vodka: bool, larp_mnk: Option<&str>, bindings: Option<&str>) -> (Found, String) {
    if larp_mnk.is_some_and(|v| flag(v) == Some(false)) {
        return (Found::NoFile, String::from("VODKA: its own keyboard mode is off (LARP_MNK=0)"));
    }
    let Some(shown) = bindings.filter(|b| !b.is_empty()) else {
        let l = if vodka {
            "VODKA: vodka = on, but the game wasn't started by VODKA's launcher (no LARP_MNK_BINDINGS): nothing to check; Indica Native never modifies VODKA's files"
        } else {
            ""
        };
        return (Found::NoFile, String::from(l));
    };
    if vodka {
        (
            Found::Warned,
            alloc::format!(
                "VODKA WARNING: vodka = on, but Indica Native does not read or write VODKA's bindings file ({shown}); if its own keyboard mode is on, put Enabled = 0 in that file by hand"
            ),
        )
    } else {
        (
            Found::Warned,
            alloc::format!(
                "VODKA WARNING: VODKA's launcher is in use ({shown}) and its own keyboard and mouse mode may be on, fighting truekeys' keys and mouse: Indica Native does not read or modify its bindings file; put Enabled = 0 in that file by hand, or start without VODKA"
            ),
        )
    }
}

/// The start-up check: `vodka`: the `vodka = on` option. Returns what it found and a log line; it
/// only reads the environment variables and never touches game files.
#[cfg(not(test))]
pub fn check(vodka: bool) -> (Found, String) {
    let larp = host::sys::env_var("LARP_MNK").map(|v| String::from_utf16_lossy(&v));
    let bindings = host::sys::env_var("LARP_MNK_BINDINGS").map(|v| String::from_utf16_lossy(&v));
    check_with(vodka, larp.as_deref(), bindings.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_detected_vodka_launcher_only_logs_a_warning() {
        for vodka in [false, true] {
            let (found, said) = check_with(vodka, None, Some(r"D:\game\bindings.ini"));
            assert_eq!(found, Found::Warned);
            assert!(said.contains("Indica Native does not") && said.contains(r"D:\game\bindings.ini"), "{said}");
            assert!(said.contains("by hand"), "{said}");
        }
        let (found, said) = check_with(true, Some("0"), None);
        assert_eq!(found, Found::NoFile);
        assert!(said.contains("LARP_MNK=0"));
        let (found, said) = check_with(false, None, None);
        assert_eq!(found, Found::NoFile);
        assert!(said.is_empty());
        let (found, said) = check_with(true, None, None);
        assert_eq!(found, Found::NoFile);
        assert!(said.contains("no LARP_MNK_BINDINGS"));
        assert_eq!(check_with(true, None, Some("")).0, Found::NoFile);
    }

    #[test]
    fn the_check_leaves_game_folder_files_untouched() {
        extern crate std;
        let folder = std::env::temp_dir().join(std::format!("indica-vodka-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("bindings.ini");
        let before = "Enabled = 1\nMoveUp = W\nEnabled = 0 # player\n";
        std::fs::write(&file, before).unwrap();
        let path = file.to_string_lossy().into_owned();
        for vodka in [false, true] {
            let (_, said) = check_with(vodka, None, Some(&path));
            assert!(!said.is_empty());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
        }
        let names: std::vec::Vec<std::string::String> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["bindings.ini"], "no .tmp or restored copy is made");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_runtime_check_has_no_file_read_or_write_api() {
        let production = include_str!("vodka.rs").split("#[cfg(test)]").next().unwrap();
        for forbidden in [
            concat!("write_", "file_atomic"),
            concat!("read_", "file"),
            concat!("delete_", "file"),
            concat!("std::", "fs"),
            concat!("File::", "create"),
            concat!("host::sys::", "read"),
            concat!("host::sys::", "write"),
        ] {
            assert!(!production.contains(forbidden), "unexpected file API in vodka.rs: {forbidden}");
        }
    }
}
