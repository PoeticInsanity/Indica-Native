//! Where AMD's files for FSR are looked for, which the player has: this program brings none.
//!
//! In this order: the folder `DARNER_FSR_PATH` names; `fsr` beside this program; `fsr` beside the outer `Indica.exe` when its
//! handoff (`DARNER_NATIVE_RAW_BY`) names the install folder; and the folder `Indica.exe get-fsr` fills under `<root>\downloads`,
//! once every file of that is there. The first with what it takes is it.
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::{LIBRARY, UPSCALER, generated::PART};

/// What it takes to make a picture larger.
const USED: [&str; 2] = [LIBRARY, UPSCALER];
/// What `Indica.exe get-fsr` fetches: only with all of them did it come to its end.
const FETCHED: [&str; 3] = [LIBRARY, UPSCALER, PART];

/// Where Intel's for its frame generation are looked for: the same places, by other names.
pub(in super::super) fn places_of_intels(home: Option<&Path>) -> Vec<Place> {
    use super::super::xess::{LATENCY, PART};
    const FILES: [&str; 2] = [PART, LATENCY];
    let program = std::env::current_exe().ok().and_then(|exe| exe.parent().map(PathBuf::from));
    let install = install_dir();
    let fetched = Place { what: "what Indica.exe get-xess fetches", folder: home.map(|h| h.join("intel-xess")), files: &FILES };
    beside(Place { what: "DARNER_XESS_PATH", folder: of("DARNER_XESS_PATH"), files: &FILES }, "xess", program.as_deref(), install.as_deref(), fetched)
}

/// A folder to look in, what it is, and the files it has to have.
pub(in super::super) struct Place {
    what: &'static str,
    folder: Option<PathBuf>,
    files: &'static [&'static str],
}

fn of(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Explicit fetches live under the isolated root's `downloads` folder only:
/// no `DARNER_HOME`, `%LOCALAPPDATA%\darner` or beside-exe fallback.
pub(in super::super) fn home() -> Option<PathBuf> {
    darner_core::paths::Roots::resolve().ok().map(|roots| roots.downloads_dir())
}

pub(super) fn places(home: Option<&Path>) -> Vec<Place> {
    let program = std::env::current_exe().ok().and_then(|exe| exe.parent().map(PathBuf::from));
    all(of("DARNER_FSR_PATH"), program.as_deref(), home, install_dir().as_deref())
}

fn all(named: Option<PathBuf>, program: Option<&Path>, home: Option<&Path>, install: Option<&Path>) -> Vec<Place> {
    let fetched = Place { what: "what Indica.exe get-fsr fetches", folder: home.map(|h| h.join("amd-fidelityfx")), files: &FETCHED };
    beside(Place { what: "DARNER_FSR_PATH", folder: named, files: &USED }, "fsr", program, install, fetched)
}

/// The outer `Indica.exe`'s install folder, from the outer program's handoff
/// `DARNER_NATIVE_RAW_BY=<outer exe>|<game>|<build>`. The native program lives
/// in `<root>\runtime\native`, so the folder above it is not the install folder.
fn install_of(handoff: Option<&OsStr>) -> Option<PathBuf> {
    let exe = PathBuf::from(handoff?.to_str()?.split('|').next()?);
    if !exe.is_absolute() || !exe.is_file() {
        return None;
    }
    exe.parent().filter(|parent| !parent.as_os_str().is_empty()).map(Path::to_path_buf)
}

fn install_dir() -> Option<PathBuf> {
    install_of(std::env::var_os("DARNER_NATIVE_RAW_BY").as_deref())
}

/// The folder that is `named`, those called `folder` beside the program and beside `Indica.exe` (only when the outer handoff names its install folder), and the one with what was `fetched`.
fn beside(named: Place, folder: &str, program: Option<&Path>, install: Option<&Path>, fetched: Place) -> Vec<Place> {
    let files = named.files;
    let mut all = vec![named, Place { what: "beside the program", folder: program.map(|p| p.join(folder)), files }];
    if let Some(install) = install {
        all.push(Place { what: "beside Indica.exe", folder: Some(install.join(folder)), files });
    }
    all.push(fetched);
    all
}

/// The first folder with its files, and in words those before it that are there without them; or in words where it was looked for.
pub(in super::super) fn first(places: &[Place]) -> Result<(PathBuf, String), String> {
    let (mut looked, mut passed) = (Vec::new(), Vec::new());
    for Place { what, folder, files } in places {
        let Some(folder) = folder else {
            looked.push(format!("{what} (not set)"));
            continue;
        };
        let lacks: Vec<_> = files.iter().copied().filter(|file| !folder.join(file).is_file()).collect();
        if lacks.is_empty() {
            return Ok((folder.clone(), passed.join(", ")));
        }
        if folder.is_dir() {
            passed.push(format!("{} ({what}: lacks {})", folder.display(), lacks.join(" and ")));
            looked.extend(passed.last().cloned());
        } else {
            looked.push(format!("{} ({what}: no such folder)", folder.display()));
        }
    }
    Err(looked.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(folder: &Path, files: &[&str]) {
        std::fs::create_dir_all(folder).unwrap();
        files.iter().for_each(|f| std::fs::write(folder.join(f), b"x").unwrap());
    }

    #[test]
    fn the_first_folder_with_all_it_takes_is_it() {
        let root = std::env::temp_dir().join(format!("hustler-fsr-files-{}", std::process::id()));
        let (program, home, named, install) = (root.join("root").join("runtime").join("native"), root.join("home"), root.join("named"), root.join("install"));
        let (beside_program, beside_install, fetched) = (program.join("fsr"), install.join("fsr"), home.join("amd-fidelityfx"));
        let look = |named: Option<&PathBuf>| first(&all(named.cloned(), Some(&program), Some(&home), Some(&install)));
        // Nowhere: it says every place.
        let said = look(None).unwrap_err();
        assert!(said.starts_with("DARNER_FSR_PATH (not set)"), "{said}");
        for folder in [&beside_program, &beside_install, &fetched] {
            assert!(said.contains(&format!("{} (", folder.display())), "{said}");
        }
        // Half a fetch is none, also with what the upscaler takes.
        put(&fetched, &USED);
        let said = look(None).unwrap_err();
        assert!(said.contains("lacks amd_fidelityfx_framegeneration_dx12.dll"), "{said}");
        put(&fetched, &FETCHED);
        assert_eq!(look(None), Ok((fetched.clone(), String::new())));
        // From the last to the first; one with the loader alone is passed by, and named.
        for (folder, next) in [(&beside_install, &fetched), (&beside_program, &beside_install), (&named, &beside_program)] {
            let given = (folder == &named).then_some(&named);
            put(folder, &[LIBRARY]);
            let (found, passed) = look(given).unwrap();
            assert_eq!(&found, next);
            assert!(passed.contains(&folder.display().to_string()) && passed.contains(UPSCALER), "{passed}");
            put(folder, &USED);
            assert_eq!(look(given), Ok((folder.clone(), String::new())));
        }
        // Without the outer install folder there is no beside-Indica.exe place.
        assert_eq!(all(None, Some(&program), None, None).len(), 3);
        assert_eq!(all(None, Some(&program), None, Some(&install)).len(), 4);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_install_folder_comes_only_from_the_outer_exe_handoff() {
        use std::ffi::OsString;
        let root = std::env::temp_dir().join(format!("hustler-fsr-install-{}", std::process::id()));
        let install = root.join("install");
        std::fs::create_dir_all(&install).unwrap();
        let exe = install.join("Indica.exe");
        std::fs::write(&exe, b"x").unwrap();
        let handoff = OsString::from(format!("{}|D:\\game\\game.exe|build", exe.display()));
        assert_eq!(install_of(Some(handoff.as_os_str())), Some(install.clone()));
        assert_eq!(install_of(None), None);
        assert_eq!(install_of(Some(OsStr::new(""))), None);
        assert_eq!(install_of(Some(OsStr::new(r"C:\no such dir\Indica.exe|g|b"))), None);
        assert_eq!(install_of(Some(OsStr::new(r"relative\Indica.exe|g|b"))), None);
        // `<root>\runtime\native` no longer invents a folder above it.
        let program = root.join("root").join("runtime").join("native");
        let places = all(None, Some(&program), None, None);
        assert_eq!(places.len(), 3);
        assert!(places.iter().all(|place| place.what != "beside Indica.exe"));
        let places = all(None, Some(&program), None, Some(&install));
        assert_eq!(places.iter().find(|place| place.what == "beside Indica.exe").and_then(|place| place.folder.clone()), Some(install.join("fsr")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
