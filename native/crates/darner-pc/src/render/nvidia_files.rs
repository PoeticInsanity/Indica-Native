//! Where NVIDIA's files for DLSS are looked for, which the player has: this program brings none.
//!
//! The folder list comes from the shared `darner_core::paths::SdkPaths` (same resolution as the
//! outer offer): `DARNER_DLSS_PATH`; `dlss` beside the native program, the outer `Indica.exe`
//! and the folder above the native program; a program folder holding the neural library or
//! upscaler; the isolated `Indica.exe get-dlss` folder under `<root>\downloads` once every file
//! is there; and finally a complete read-only stock SDK folder under `%LOCALAPPDATA%\darner`.
//! NGX gets the folders in that order.
//!
//! The library for neural rendering goes about in two kinds with one name: NVIDIA's own, and
//! the one of Darner's releases, which nobody signed and which NGX refuses. So a folder with
//! one that is not signed goes behind the others where one of those has a signed one.
use std::path::{Path, PathBuf};

use darner_core::paths::Roots;

pub(super) const NEURAL: &str = darner_core::paths::NVIDIA_NEURAL;
/// DLSS' own.
pub(super) const UPSCALER: &str = darner_core::paths::NVIDIA_UPSCALER;
/// Ray Reconstruction's. (A fetch from before Darner fetched it lacks it, and still counts.)
pub(super) const RAYS: &str = darner_core::paths::NVIDIA_RAYS;

/// The folders there are, in the order they count.
pub(super) fn folders() -> Vec<PathBuf> {
    let Ok(roots) = Roots::resolve() else { return Vec::new() };
    let exe = std::env::current_exe().ok();
    let paths = roots.sdk_paths(exe.as_deref(), &|name| std::env::var_os(name));
    in_order(paths.nvidia_folders(), signed)
}

/// Those with a library for neural rendering that is not signed go last, if there is a signed one. (To look takes a while, so only where there is a choice.)
fn in_order(all: Vec<PathBuf>, signed: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let with: Vec<_> = all.iter().map(|f| f.join(NEURAL)).filter(|f| f.is_file()).collect();
    if with.len() < 2 || signed(&with[0]) {
        return all;
    }
    let not: Vec<_> = with.iter().filter(|f| !signed(f)).filter_map(|f| f.parent()).collect();
    if not.len() == with.len() {
        return all;
    }
    let (last, first): (Vec<_>, Vec<_>) = all.iter().cloned().partition(|f| not.contains(&f.as_path()));
    first.into_iter().chain(last).collect()
}

/// Whether Windows finds the file signed by somebody it trusts, and unchanged since.
pub(super) fn signed(file: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::WinTrust::*;
    let path: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        hFile: std::ptr::null_mut(),
        pgKnownSubject: std::ptr::null_mut(),
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_NONE,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: filled descriptions that live through both calls; the second gives back what the first one opened.
    unsafe {
        let said = WinVerifyTrust(std::ptr::null_mut(), &mut action, (&raw mut data).cast());
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(std::ptr::null_mut(), &mut action, (&raw mut data).cast());
        said == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use darner_core::paths::{NVIDIA_FETCHED, SdkPaths};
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
    fn the_players_folders_count_and_a_signed_library_goes_first() {
        let root = std::env::temp_dir().join(format!("hustler-nvidia-{}", std::process::id()));
        let (program, home) = (root.join("program"), root.join("home"));
        let (dlss, fetched) = (program.join("dlss"), home.join(r"nvidia-sdk\Streamline\bin\x64"));
        let all = || paths(&program, None, &program, &home, None).nvidia_folders();
        put(&program, &[]);
        put(&dlss, &["nvngx_dlss.dll"]);
        // Half a fetch is none.
        put(&fetched, &["sl.interposer.dll", NEURAL]);
        assert_eq!(all(), [dlss.clone()]);
        put(&fetched, &NVIDIA_FETCHED);
        assert_eq!(all(), [dlss.clone(), fetched.clone()]);
        put(&program, &[NEURAL]);
        assert_eq!(all(), [dlss.clone(), program.clone(), fetched.clone()]);
        let mut named = paths(&program, None, &program, &root.join("elsewhere"), None);
        named.named_dlss = Some(dlss.clone());
        assert_eq!(named.nvidia_folders(), [dlss.clone(), program.clone()]);
        // The one beside the program is not signed, the fetched one is.
        let sorted = || in_order(all(), |f| f.starts_with(&home));
        assert_eq!(sorted(), [dlss.clone(), fetched.clone(), program.clone()]);
        assert_eq!(in_order(all(), |_| false), all());
        assert_eq!(in_order(all(), |_| true), all());
        assert!(!signed(&program.join(NEURAL)));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn what_lies_beside_darner_counts_for_the_program_in_the_folder_below() {
        let root = std::env::temp_dir().join(format!("hustler-nvidia-above-{}", std::process::id()));
        let (darner, named, home) = (root.join("darner"), root.join("named"), root.join("moved"));
        let (program, above) = (darner.join("native"), darner.clone());
        let fetched = home.join(r"nvidia-sdk\Streamline\bin\x64");
        put(&program, &[]);
        put(&named, &["nvngx_dlss.dll"]);
        put(&above, &["nvngx_dlss.dll"]);
        put(&darner.join("dlss"), &["nvngx_dlss.dll"]);
        put(&fetched, &NVIDIA_FETCHED);
        let mut all = paths(&program, Some(&above), &above, &home, None);
        all.named_dlss = Some(named.clone());
        // (Also where the player names another folder, and Darner's own folder is moved.)
        assert_eq!(all.nvidia_folders(), [named, darner.join("dlss"), darner.clone(), fetched]);
        // One folder for both counts once.
        assert_eq!(
            paths(&above, Some(&above), &above, &root.join("elsewhere"), None).nvidia_folders(),
            [darner.join("dlss"), above]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn outer_offer_and_native_renderer_resolve_the_same_stock_and_isolated_folders() {
        let root = std::env::temp_dir().join(format!("hustler-nvidia-agree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let install = root.join("install");
        let exe = install.join("Indica.exe");
        let native_runtime = root.join("root").join("runtime").join("native");
        let native_exe = native_runtime.join("darner.exe");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(&native_runtime).unwrap();
        std::fs::write(&exe, b"x").unwrap();
        std::fs::write(&native_exe, b"x").unwrap();
        let local = root.join("local");
        let stock_bin = local.join("darner").join(r"nvidia-sdk\Streamline\bin\x64");
        let isolated_bin = root.join("root").join("downloads").join(r"nvidia-sdk\Streamline\bin\x64");
        put(&stock_bin, &NVIDIA_FETCHED);
        put(&isolated_bin, &NVIDIA_FETCHED);
        put(&install.join("dlss"), &["nvngx_dlss.dll", "nvngx_dlssg.dll", "nvngx_dlssd.dll"]);

        let roots = Roots::at(root.join("root")).unwrap();
        let outer_env = env(&[("LOCALAPPDATA", local.to_str().unwrap())]);
        let native_env = env(&[
            ("LOCALAPPDATA", local.to_str().unwrap()),
            ("DARNER_NATIVE_RAW_BY", &format!("{}|game|build", exe.display())),
        ]);
        let from_outer = roots.sdk_paths(Some(&exe), &outer_env);
        let from_native = roots.sdk_paths(Some(&native_exe), &native_env);
        assert_eq!(from_outer, from_native);
        let folders = from_outer.nvidia_folders();
        assert_eq!(
            folders,
            [install.join("dlss"), isolated_bin.clone(), stock_bin.clone()],
            "outer install first, isolated fetch next, read-only stock last"
        );
        // The stock folder is read-only: nothing was copied into the isolated downloads folder.
        assert!(!root.join("root").join("downloads").join("dlss").exists());
        assert!(folders.iter().any(|f| f.ends_with(r"nvidia-sdk\Streamline\bin\x64") && f.starts_with(&isolated_bin)));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
