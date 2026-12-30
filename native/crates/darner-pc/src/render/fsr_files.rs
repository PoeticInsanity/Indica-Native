//! Where AMD's files for FSR and Intel's for XeSS are looked for, which the player has: this
//! program brings none. The folder lists and file requirements come from the shared
//! `darner_core::paths::SdkPaths` (same resolution as the outer offer): `DARNER_FSR_PATH` /
//! `DARNER_XESS_PATH`, the folder beside the native program, the folder beside the outer
//! `Indica.exe` (from `DARNER_NATIVE_RAW_BY`), the isolated `Indica.exe get-*` folder under
//! `<root>\downloads`, and finally a complete read-only stock SDK folder under
//! `%LOCALAPPDATA%\darner`. The first folder with what it takes is used.
use std::path::{Path, PathBuf};

use darner_core::paths::{Roots, SdkPaths, SdkPlace, first_sdk_place};

/// Where Intel's for its frame generation are looked for.
pub(in super::super) fn places_of_intels(home: Option<&Path>) -> Vec<SdkPlace> {
    sdk_paths(home).map(|paths| paths.intel_places()).unwrap_or_default()
}

/// Explicit fetches live under the isolated root's `downloads` folder only.
pub(in super::super) fn home() -> Option<PathBuf> {
    darner_core::paths::Roots::resolve().ok().map(|roots| roots.downloads_dir())
}

fn sdk_paths(home: Option<&Path>) -> Option<SdkPaths> {
    let roots = Roots::resolve().ok()?;
    let exe = std::env::current_exe().ok();
    let mut paths = roots.sdk_paths(exe.as_deref(), &|name| std::env::var_os(name));
    if let Some(home) = home {
        paths.downloads = home.to_path_buf();
    }
    Some(paths)
}

pub(super) fn places(home: Option<&Path>) -> Vec<SdkPlace> {
    sdk_paths(home).map(|paths| paths.fsr_places()).unwrap_or_default()
}

/// The first folder with its files, and in words those before it that are there without them;
/// or in words where it was looked for.
pub(in super::super) fn first(places: &[SdkPlace]) -> Result<(PathBuf, String), String> {
    first_sdk_place(places)
}

#[cfg(test)]
mod tests {
    use super::*;
    use darner_core::paths::{AMD_FETCHED, AMD_FRAMEGEN, AMD_USED, INTEL_FILES, SdkPaths};
    use std::ffi::OsString;

    fn put(folder: &Path, files: &[&str]) {
        std::fs::create_dir_all(folder).unwrap();
        files.iter().for_each(|f| std::fs::write(folder.join(f), b"x").unwrap());
    }

    fn paths(native: &Path, outer: Option<&Path>, above: &Path, downloads: &Path, stock: Option<&Path>) -> SdkPaths {
        SdkPaths {
            downloads: downloads.to_owned(),
            native_runtime: native.to_owned(),
            runtime_parent: above.to_owned(),
            outer_install: outer.map(Path::to_owned),
            stock_root: stock.map(Path::to_owned),
            named_dlss: None,
            named_streamline: None,
            named_fsr: None,
            named_xess: None,
        }
    }

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let map: Vec<(String, OsString)> = pairs.iter().map(|(k, v)| ((*k).to_owned(), OsString::from(v))).collect();
        move |key| map.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    #[test]
    fn the_first_folder_with_all_it_takes_is_it() {
        let root = std::env::temp_dir().join(format!("hustler-fsr-files-{}", std::process::id()));
        let (program, home, named, install) = (root.join("root").join("runtime").join("native"), root.join("home"), root.join("named"), root.join("install"));
        let (beside_program, beside_install, fetched) = (program.join("fsr"), install.join("fsr"), home.join("amd-fidelityfx"));
        let base = paths(&program, Some(&install), &root.join("root").join("runtime"), &home, None);
        let look = |named: Option<PathBuf>| {
            let mut p = base.clone();
            p.named_fsr = named;
            first(&p.fsr_places())
        };
        // Nowhere: it says every place.
        let said = look(None).unwrap_err();
        assert!(said.starts_with("DARNER_FSR_PATH (not set)"), "{said}");
        for folder in [&beside_program, &beside_install, &fetched] {
            assert!(said.contains(&format!("{} (", folder.display())), "{said}");
        }
        // Half a fetch is none, also with what the upscaler takes.
        put(&fetched, &AMD_USED);
        let said = look(None).unwrap_err();
        assert!(said.contains(&format!("lacks {AMD_FRAMEGEN}")), "{said}");
        put(&fetched, &AMD_FETCHED);
        assert_eq!(look(None), Ok((fetched.clone(), String::new())));
        // From the last to the first; one with the loader alone is passed by, and named.
        for (folder, next) in [(&beside_install, &fetched), (&beside_program, &beside_install), (&named, &beside_program)] {
            let given = (folder == &named).then_some(named.clone());
            put(folder, &[AMD_USED[0]]);
            let (found, passed) = look(given).unwrap();
            assert_eq!(&found, next);
            assert!(passed.contains(&folder.display().to_string()) && passed.contains(AMD_USED[1]), "{passed}");
            put(folder, &AMD_USED);
            let mut p = base.clone();
            if let Some(named) = (folder == &named).then_some(named.clone()) {
                p.named_fsr = Some(named);
            }
            assert_eq!(first(&p.fsr_places()), Ok((folder.clone(), String::new())));
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_install_folder_comes_only_from_the_outer_exe_handoff() {
        let root = std::env::temp_dir().join(format!("hustler-fsr-install-{}", std::process::id()));
        let install = root.join("install");
        let runtime = root.join("root").join("runtime");
        let native_runtime = runtime.join("native");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(&native_runtime).unwrap();
        let exe = install.join("Indica.exe");
        let native_exe = native_runtime.join("darner.exe");
        std::fs::write(&exe, b"x").unwrap();
        std::fs::write(&native_exe, b"x").unwrap();
        let roots = Roots::at(root.join("root")).unwrap();
        let p = roots.sdk_paths(Some(&exe), &env(&[]));
        assert_eq!(p.outer_install, Some(install.clone()));
        let p = roots.sdk_paths(Some(&native_exe), &env(&[]));
        assert_eq!(p.outer_install, None, "native runtime without the handoff is not the outer install");
        let handoff = format!("{}|D:\\game\\game.exe|build", exe.display());
        let p = roots.sdk_paths(Some(&native_exe), &env(&[("DARNER_NATIVE_RAW_BY", &handoff)]));
        assert_eq!(p.outer_install, Some(install.clone()));
        let p = roots.sdk_paths(Some(&native_exe), &env(&[("DARNER_NATIVE_RAW_BY", r"C:\no such dir\Indica.exe|g|b")]));
        assert_eq!(p.outer_install, None);
        let places = p.fsr_places();
        assert!(places.iter().all(|place| place.folder.as_deref() != Some(install.join("fsr").as_path())));
        let p = roots.sdk_paths(Some(&native_exe), &env(&[("DARNER_NATIVE_RAW_BY", &handoff)]));
        assert!(p.fsr_places().iter().any(|place| place.folder == Some(install.join("fsr"))));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn intel_and_amd_places_agree_between_outer_offer_and_native_lookup_for_stock_and_isolated() {
        let root = std::env::temp_dir().join(format!("hustler-fsr-agree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let install = root.join("install");
        let exe = install.join("Indica.exe");
        let runtime = root.join("root").join("runtime");
        let native_runtime = runtime.join("native");
        let native_exe = native_runtime.join("darner.exe");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(&native_runtime).unwrap();
        std::fs::write(&exe, b"x").unwrap();
        std::fs::write(&native_exe, b"x").unwrap();
        let local = root.join("local");
        let stock = local.join("darner");
        put(&install.join("fsr"), &AMD_USED);
        put(&install.join("xess"), &INTEL_FILES);
        put(&root.join("root").join("downloads").join("amd-fidelityfx"), &AMD_FETCHED);
        put(&root.join("root").join("downloads").join("intel-xess"), &INTEL_FILES);
        put(&stock.join("amd-fidelityfx"), &AMD_FETCHED);
        put(&stock.join("intel-xess"), &INTEL_FILES);
        let roots = Roots::at(root.join("root")).unwrap();
        let outer_env = env(&[("LOCALAPPDATA", local.to_str().unwrap())]);
        let native_env = env(&[
            ("LOCALAPPDATA", local.to_str().unwrap()),
            ("DARNER_NATIVE_RAW_BY", &format!("{}|game|build", exe.display())),
        ]);
        let from_outer = roots.sdk_paths(Some(&exe), &outer_env);
        let from_native = roots.sdk_paths(Some(&native_exe), &native_env);
        assert_eq!(from_outer, from_native);
        assert_eq!(from_outer.fsr_places(), from_native.fsr_places());
        assert_eq!(from_outer.intel_places(), from_native.intel_places());
        let fsr_folders: Vec<_> = from_outer.fsr_places().into_iter().filter_map(|p| p.folder).collect();
        assert_eq!(
            fsr_folders,
            [
                native_runtime.join("fsr"),
                install.join("fsr"),
                root.join("root").join("downloads").join("amd-fidelityfx"),
                stock.join("amd-fidelityfx"),
            ]
        );
        let intel_folders: Vec<_> = from_outer.intel_places().into_iter().filter_map(|p| p.folder).collect();
        assert_eq!(
            intel_folders,
            [
                native_runtime.join("xess"),
                install.join("xess"),
                root.join("root").join("downloads").join("intel-xess"),
                stock.join("intel-xess"),
            ]
        );
        // Install folders hold only the two upscaler files; fetched/stock folders require all three.
        assert_eq!(first(&from_outer.fsr_places()), Ok((install.join("fsr"), String::new())));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
