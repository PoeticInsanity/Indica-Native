//! Native mods: selective startup loading for approved optional packages,
//! plus the retained folder loader used by the host-delegation route.
//!
//! N2 disabled automatic scanning of Darner's legacy `mods` folders, proxies
//! and `DARNER_HOST_NAME` hooks. [`crate::optional_mods`] now verifies one
//! explicitly opted-in, allowlisted package and passes only its verified
//! loadable files to [`load_verified_folders`] before input detection.
//!
//! The `.asi` files beside a plugin host ([`ASI_HOSTS`], ViceHook) are left
//! to that host, which loads them itself once it has loaded. For the managed
//! verified route a host load failure fails closed with no standalone ASI
//! fallback; the ordinary folder loader keeps its upstream fallback behavior.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub(crate) mod file_reads;
pub(crate) mod host_name;

/// Plugin hosts that load the `.asi` files beside them themselves.
pub(crate) const ASI_HOSTS: &[&str] = &["vicehook.dll"];

/// What happened to one mod file in [`load_folders`].
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ModEvent {
    /// Loaded.
    Loaded(PathBuf),
    /// `LoadLibraryW` failed with this Windows error.
    Failed(PathBuf, u32),
    /// An `.asi` beside a plugin host that loaded: the host loads it. Loaded
    /// here as well, it would run twice, or fail with error 126 when it sorts
    /// before the host DLL it imports.
    LeftToHost { asi: PathBuf, host: PathBuf },
}

#[cfg(windows)]
fn load_library(path: &Path) -> Result<(), u32> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut std::ffi::c_void;
        fn GetLastError() -> u32;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: a NUL-terminated UTF-16 path; the module stays loaded for the process.
    let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
    if handle.is_null() {
        // SAFETY: plain query of this thread's last error.
        Err(unsafe { GetLastError() })
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn load_library(_path: &Path) -> Result<(), u32> {
    Err(0)
}

fn has_ext(path: &Path, ext: &str) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn file_stem(path: &Path) -> String {
    path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostFailure {
    /// Ordinary folder loading: load waiting `.asi` files standalone if the
    /// host fails (upstream behavior).
    LoadAsis,
    /// Managed verified route: fail closed and leave waiting `.asi` files
    /// unloaded when the host fails.
    FailClosed,
}

/// Loads the mods of `folders` (each one's `.dll` and `.asi` files, the
/// folders in search order) with `load`, by file name within a folder, a file
/// name already seen in an earlier folder skipped, and tells `event` what
/// happened to each. In a folder with a plugin host, the `.asi` files wait
/// for the host's result: left to the host once it has loaded, else loaded
/// after it, as without a host.
fn load_folders(folders: Vec<Vec<PathBuf>>, load: impl FnMut(&Path) -> Result<(), u32>, event: impl FnMut(ModEvent)) {
    load_folders_with(folders, load, event, HostFailure::LoadAsis);
}

/// Managed-route variant of [`load_folders`]: same host detection and
/// delegation, but if the detected host fails to load, waiting `.asi` files
/// are not loaded standalone. The caller inspects the returned events and
/// fails closed on any [`ModEvent::Failed`].
pub(crate) fn load_verified_folders(folders: Vec<Vec<PathBuf>>, load: impl FnMut(&Path) -> Result<(), u32>) -> Vec<ModEvent> {
    let mut events = Vec::new();
    load_folders_with(folders, load, |event| events.push(event), HostFailure::FailClosed);
    events
}

fn load_folders_with(
    folders: Vec<Vec<PathBuf>>,
    mut load: impl FnMut(&Path) -> Result<(), u32>,
    mut event: impl FnMut(ModEvent),
    host_failure: HostFailure,
) {
    let lower = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase());
    let mut seen: HashSet<String> = HashSet::new();
    let mut load_one = |path: PathBuf, event: &mut dyn FnMut(ModEvent)| -> bool {
        match load(&path) {
            Ok(()) => {
                event(ModEvent::Loaded(path));
                true
            }
            Err(code) => {
                event(ModEvent::Failed(path, code));
                false
            }
        }
    };
    for mut files in folders {
        files.sort();
        let host = files
            .iter()
            .find(|p| lower(p).is_some_and(|n| ASI_HOSTS.contains(&n.as_str()) && !seen.contains(&n)))
            .cloned();
        let mut waiting: Vec<PathBuf> = Vec::new();
        let mut host_loaded = false;
        for path in files {
            let Some(name) = lower(&path) else { continue };
            if !seen.insert(name) {
                continue;
            }
            if host.is_some() && has_ext(&path, "asi") {
                waiting.push(path);
            } else if host.as_ref() == Some(&path) {
                host_loaded = load_one(path, &mut event);
            } else {
                load_one(path, &mut event);
            }
        }
        for asi in waiting {
            match &host {
                Some(host) if host_loaded => event(ModEvent::LeftToHost { asi, host: host.clone() }),
                Some(_) if host_failure == HostFailure::FailClosed => {
                    // Fail closed: the host failure was already reported as
                    // ModEvent::Failed; do not load the .asi standalone.
                }
                _ => {
                    load_one(asi, &mut event);
                }
            }
        }
    }
}

/// The folder of this program's parts beside `darner.exe` (`apps/darner/src/native.rs`).
const NATIVE: &str = "native";

/// The folder `darner.exe` is in: the one above `program`, this program's, if that is called [`NATIVE`]; else this program stands where it would.
fn darners(program: &Path) -> Option<&Path> {
    if program.file_name().is_some_and(|name| name.eq_ignore_ascii_case(NATIVE)) { program.parent() } else { Some(program) }
}

/// The folder `darner.exe` is in.
pub(crate) fn darners_folder() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    darners(exe.parent()?).map(Path::to_owned)
}

/// Where another maker's MFG Unlocker for the RTX 20 and 30 is looked for: `named` (`DARNER_MFG_UNLOCKER_DLL`) alone if that is set; else the folders `mfg`
/// and `mfg-unlocker` in Darner's own folder `home`, beside `darner.exe` (`program`) and above it, and `winmm.dll` beside it. (Darner's `mods.rs`.)
fn unlocker_places(named: Option<PathBuf>, home: Option<&Path>, program: Option<&Path>) -> Vec<PathBuf> {
    if let Some(named) = named {
        return vec![named];
    }
    let folders = [home, program, program.and_then(Path::parent)].into_iter().flatten().flat_map(|f| [f.join("mfg"), f.join("mfg-unlocker")]);
    folders.flat_map(|f| [f.join("winmm.dll"), f.join("MFGUnlocker.dll")]).chain(program.map(|p| p.join("winmm.dll"))).collect()
}

/// The same for this player: only an explicit path or the reserved
/// root-local `mods` folder. Legacy `%LOCALAPPDATA%\darner` and beside-exe
/// folders are not scanned.
fn places_of_unlocker() -> Vec<PathBuf> {
    let of = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let local = darner_core::paths::Roots::resolve().ok().map(|roots| roots.mods_dir());
    unlocker_places(of("DARNER_MFG_UNLOCKER_DLL"), local.as_deref(), None)
}

/// That library, if the player has it.
pub(crate) fn unlocker() -> Option<PathBuf> {
    places_of_unlocker().into_iter().find(|file| file.is_file())
}

/// The player asked for it on an RTX 20 or 30, and there is none: the log says where it was looked for.
pub(crate) fn no_unlocker() {
    let places: Vec<String> = places_of_unlocker().iter().map(|file| file.display().to_string()).collect();
    tracing::warn!("mods: the MFG Unlocker is asked for, but its file is in none of these places: {}", places.join("; "));
}

static UNLOCKER: AtomicBool = AtomicBool::new(false);

pub(crate) fn unlocker_loaded() -> bool {
    UNLOCKER.load(Relaxed)
}

/// Loads it. It has to be there before Streamline, and without Streamline it lets no frame generation through.
pub(crate) fn load_unlocker(dll: &Path) {
    match load_library(dll) {
        Ok(()) => {
            UNLOCKER.store(true, Relaxed);
            tracing::info!(path = %dll.display(), "mods: the MFG Unlocker is loaded");
            tracing::warn!("mods: on an RTX 20 or 30 DLSS's upscaler often fails beside it (0xBAD00004); frame generation by Streamline does not need that one");
        }
        Err(code) => tracing::warn!(path = %dll.display(), error = code, "mods: the MFG Unlocker did not load"),
    }
}

/// N2: automatic mod loading is disabled and legacy/install-adjacent scan
/// folders are retired. Root-local mods are reserved for N6 and never
/// enumerated here.
fn dirs_of(_named: Option<PathBuf>, _program: Option<&Path>, _local: Option<&Path>) -> Vec<PathBuf> {
    Vec::new()
}

/// The names of Windows' libraries under which mods' loaders lie beside `darner.exe`: Windows takes them for that program, and the title is not in it.
/// (`winmm.dll`: the MFG Unlocker and others; `xinput1_4.dll`: VISE's. Those of the graphics are not among them: they have to be there before a device.)
const PROXIES: [&str; 2] = ["winmm.dll", "xinput1_4.dll"];

/// The [`PROXIES`] that lie beside `darner.exe`, if this program, whose folder is `program`, runs from the folder below it. (One beside this program is
/// Windows' to load.)
fn proxies(program: &Path, is_file: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let Some(above) = darners(program).filter(|&dir| dir != program) else { return Vec::new() };
    PROXIES.iter().filter(|name| !is_file(&program.join(name))).map(|name| above.join(name)).filter(|file| is_file(file)).collect()
}

/// Loads them. (By their full path, so ours go on calling Windows' own: a pad is read as without one.)
fn load_proxies(program: &Path) {
    for proxy in proxies(program, Path::is_file) {
        match load_library(&proxy) {
            Ok(()) => tracing::info!(path = %proxy.display(), "mods: the loader beside darner.exe is loaded"),
            Err(code) => tracing::warn!(path = %proxy.display(), error = code, "mods: the loader beside darner.exe did not load"),
        }
    }
}

/// Names of mods' loaders nobody loads from beside `darner.exe`: Windows takes them for the program they lie beside, and that is not the title.
const NOT_FROM_THERE: [&str; 2] = ["dxgi.dll", "version.dll"];

/// Those of [`NOT_FROM_THERE`] that lie beside `darner.exe` and not beside this program, whose folder is `program`: their place is this one's. (Only a hint for
/// the log: another library may go by such a name.)
fn misplaced(program: &Path, is_file: impl Fn(&Path) -> bool) -> Vec<&'static str> {
    let Some(above) = darners(program).filter(|&dir| dir != program) else { return Vec::new() };
    NOT_FROM_THERE.into_iter().filter(|name| is_file(&above.join(name)) && !is_file(&program.join(name))).collect()
}

/// N2: automatic scanning of legacy mod folders, proxies and host-name
/// changes remains disabled. Approved optional packages load only through
/// [`crate::optional_mods`] at the selective startup slot.
pub fn load_mods() {
    tracing::info!("mods: automatic loading is disabled in Indica Native (N2; optional mods are gated by optional_mods)");
}

/// Verified metadata for the one optional library file whose handle remains
/// locked across the load call. `canonical_path` is the handle-derived final
/// path, and `size`/`sha256` were re-verified from that same locked handle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VerifiedLibraryInfo {
    pub canonical_path: PathBuf,
    pub size: u64,
    pub sha256: String,
}

/// Handle-locked verification state. The read-only file handle uses
/// `FILE_SHARE_READ` only (no write/delete sharing), so the verified file name
/// cannot be modified, replaced, renamed or deleted while held. The handle is
/// kept open through the load call and post-load module identity check, then
/// closed (including on every error path) via `Drop`.
struct VerifiedLibraryLock {
    info: VerifiedLibraryInfo,
    #[cfg(windows)]
    file: std::fs::File,
    #[cfg(windows)]
    identity: FileIdentity,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileIdentity {
    volume_serial: u64,
    file_id: [u8; 16],
}

/// Actual-load seam for the handle-locked optional loader. Production uses the
/// restricted Windows `LoadLibraryExW` backend; tests inject a fake backend and
/// never invoke real `LoadLibraryExW` on synthetic files.
pub(crate) trait OptionalLibraryBackend {
    type Module;
    fn load(&mut self, verified: &VerifiedLibraryInfo) -> Result<Self::Module, String>;
    fn module_path(&mut self, module: &Self::Module) -> Result<PathBuf, String>;
    fn unload(&mut self, module: Self::Module);
}

impl VerifiedLibraryLock {
    fn verify_loaded_module_path(&self, module_path: &Path) -> Result<(), String> {
        #[cfg(windows)]
        {
            handle_locked::verify_loaded_module_path(self, module_path)
        }
        #[cfg(not(windows))]
        {
            let _ = module_path;
            Err("handle-locked optional library loading is only implemented on Windows".to_owned())
        }
    }
}

#[cfg(windows)]
mod handle_locked {
    use super::{FileIdentity, VerifiedLibraryInfo, VerifiedLibraryLock};
    use std::ffi::{OsStr, OsString};
    use std::fs::OpenOptions;
    use std::io::Read;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::{Component, Path, PathBuf};
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_FLAG_SEQUENTIAL_SCAN, FILE_ID_INFO, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FILE_TYPE_DISK, FileIdInfo, GetFileInformationByHandle, GetFileInformationByHandleEx, GetFileType,
        GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
    };

    use crate::optional_mods::Sha256;

    fn reparse(meta: &std::fs::Metadata) -> bool {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }

    fn last_error(context: &str) -> String {
        format!("{context}: {}", std::io::Error::last_os_error())
    }

    fn valid_sha256_hex(text: &str) -> bool {
        text.len() == 64 && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }

    fn windows_reserved_name(name: &str) -> bool {
        let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ').to_ascii_uppercase();
        matches!(
            stem.as_str(),
            "CON"
                | "PRN"
                | "AUX"
                | "NUL"
                | "COM0"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT0"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        )
    }

    fn valid_expected_file_name(name: &str) -> bool {
        if name.is_empty() || name.len() > 240 || name == "." || name == ".." || name.ends_with('.') || name.ends_with(' ') {
            return false;
        }
        if name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        {
            return false;
        }
        if windows_reserved_name(name) {
            return false;
        }
        let mut components = Path::new(name).components();
        matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
    }

    fn normalized_windows_path(path: &Path) -> String {
        path.as_os_str().to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
    }

    fn windows_paths_equal(a: &Path, b: &Path) -> bool {
        normalized_windows_path(a) == normalized_windows_path(b)
    }

    fn windows_path_within(path: &Path, root: &Path) -> bool {
        let path = normalized_windows_path(path);
        let root = normalized_windows_path(root);
        if root.is_empty() {
            return false;
        }
        if path == root {
            return true;
        }
        path.strip_prefix(&root).is_some_and(|rest| rest.starts_with('\\'))
    }

    /// `LoadLibraryExW` consumes a standard DOS/UNC path: strip the extended
    /// `\\?\` prefix from handle-derived drive and UNC paths while preserving
    /// other namespaces (for example volume-GUID paths) unchanged. The result
    /// is still the same absolute, handle-canonicalized path that was verified.
    pub(super) fn load_path_wide(canonical: &Path) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        let raw: Vec<u16> = canonical.as_os_str().encode_wide().collect();
        let mut out = if raw.len() >= 4
            && raw[0] == b'\\' as u16
            && raw[1] == b'\\' as u16
            && raw[2] == b'?' as u16
            && raw[3] == b'\\' as u16
        {
            let ascii = |i: usize| raw.get(i).copied().filter(|&c| c < 128).map(|c| (c as u8).to_ascii_uppercase());
            if ascii(4) == Some(b'U') && ascii(5) == Some(b'N') && ascii(6) == Some(b'C') && raw.get(7) == Some(&(b'\\' as u16)) {
                let mut unc = vec![b'\\' as u16, b'\\' as u16];
                unc.extend_from_slice(&raw[8..]);
                unc
            } else if ascii(4).is_some_and(|c| c.is_ascii_alphabetic())
                && raw.get(5) == Some(&(b':' as u16))
                && raw.get(6) == Some(&(b'\\' as u16))
            {
                raw[4..].to_vec()
            } else {
                raw
            }
        } else {
            raw
        };
        out.push(0);
        out
    }

    fn final_path_for_handle(handle: HANDLE) -> Result<PathBuf, String> {
        let mut buffer = vec![0u16; 260];
        loop {
            // SAFETY: handle is a live file handle; buffer is valid for its stated length.
            let len = unsafe {
                GetFinalPathNameByHandleW(handle, buffer.as_mut_ptr(), buffer.len() as u32, VOLUME_NAME_DOS | FILE_NAME_NORMALIZED)
            };
            if len == 0 {
                return Err(last_error("could not resolve locked library final path"));
            }
            let len = len as usize;
            if len < buffer.len() {
                return Ok(PathBuf::from(OsString::from_wide(&buffer[..len])));
            }
            if len > 32_768 {
                return Err("locked library final path is too long".to_owned());
            }
            buffer.resize(len + 1, 0);
        }
    }

    fn file_identity(handle: HANDLE) -> Result<FileIdentity, String> {
        // SAFETY: FILE_ID_INFO is plain old data; zeroed initialization is valid.
        let mut info: FILE_ID_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: live handle; buffer is properly sized for FileIdInfo.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FileIdInfo,
                (&mut info as *mut FILE_ID_INFO).cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        };
        if ok == 0 {
            return Err(last_error("could not query locked library file identity"));
        }
        Ok(FileIdentity { volume_serial: info.VolumeSerialNumber, file_id: info.FileId.Identifier })
    }

    fn query_file_metadata(handle: HANDLE, context: &str) -> Result<(u64, u32), String> {
        // SAFETY: BY_HANDLE_FILE_INFORMATION is plain old data; zeroed initialization is valid.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: live handle; output points to a valid structure.
        if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
            return Err(last_error(context));
        }
        let attrs = info.dwFileAttributes;
        if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(format!("{context}: reparse point (symlink/junction) is not allowed"));
        }
        if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
            return Err(format!("{context}: path is not a regular file"));
        }
        // SAFETY: plain query on a live handle.
        if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
            return Err(format!("{context}: path is not a regular disk file"));
        }
        let size = ((info.nFileSizeHigh as u64) << 32) | info.nFileSizeLow as u64;
        Ok((size, attrs))
    }

    pub(super) fn open(
        containment_root: &Path,
        entry_path: &Path,
        expected_file_name: &str,
        expected_size: u64,
        expected_sha256: &str,
    ) -> Result<VerifiedLibraryLock, String> {
        if !valid_expected_file_name(expected_file_name) {
            return Err("unsafe or invalid expected library file name".to_owned());
        }
        if expected_size == 0 {
            return Err("expected library size must be non-zero".to_owned());
        }
        if !valid_sha256_hex(expected_sha256) {
            return Err("expected library SHA-256 pin is invalid".to_owned());
        }
        if !containment_root.is_absolute() || !entry_path.is_absolute() {
            return Err("library verification requires absolute containment and entry paths".to_owned());
        }
        if entry_path.file_name() != Some(OsStr::new(expected_file_name)) {
            return Err("library path file name does not match the expected pinned name".to_owned());
        }
        let relative = entry_path.strip_prefix(containment_root).map_err(|_| "library path escapes containment root".to_owned())?;
        let relative_parts: Vec<&OsStr> = relative
            .components()
            .map(|component| match component {
                Component::Normal(part) => Ok(part),
                _ => Err("library path contains parent, root or prefix components".to_owned()),
            })
            .collect::<Result<_, String>>()?;
        if relative_parts.is_empty() {
            return Err("library path must name a file inside containment root".to_owned());
        }

        let root_meta = std::fs::symlink_metadata(containment_root).map_err(|_| "containment root is missing or unreadable".to_owned())?;
        if reparse(&root_meta) {
            return Err("containment root is a reparse point (symlink/junction)".to_owned());
        }
        if !root_meta.is_dir() {
            return Err("containment root is not a directory".to_owned());
        }
        let mut parent = containment_root.to_path_buf();
        for part in &relative_parts[..relative_parts.len() - 1] {
            parent.push(part);
            let meta = std::fs::symlink_metadata(&parent).map_err(|_| "library parent directory is missing or unreadable".to_owned())?;
            if reparse(&meta) {
                return Err("library parent path contains a reparse point (symlink/junction)".to_owned());
            }
            if !meta.is_dir() {
                return Err("library parent path is not a directory".to_owned());
            }
        }
        let file_meta = std::fs::symlink_metadata(entry_path).map_err(|_| "library file is missing or unreadable".to_owned())?;
        if reparse(&file_meta) {
            return Err("library file path is a reparse point (symlink/junction)".to_owned());
        }
        if !file_meta.is_file() {
            return Err("library file path is not a regular file".to_owned());
        }
        let canonical_root = std::fs::canonicalize(containment_root).map_err(|_| "could not resolve containment root".to_owned())?;
        let canonical_parent = std::fs::canonicalize(&parent).map_err(|_| "could not resolve library parent directory".to_owned())?;
        if !windows_path_within(&canonical_parent, &canonical_root) {
            return Err("library parent escapes containment root after canonicalization".to_owned());
        }

        // Restrictive sharing: allow only other readers; deny write/delete/rename
        // of this file name while the verification/load/identity check runs.
        // OPEN_REPARSE_POINT ensures a swapped-in link is observed as a link on
        // the handle instead of silently following it.
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_SEQUENTIAL_SCAN)
            .open(entry_path)
            .map_err(|e| format!("could not open library with restrictive sharing: {e}"))?;
        let handle = file.as_raw_handle();
        let (size, _attrs) = query_file_metadata(handle, "locked library handle")?;
        if size != expected_size {
            return Err(format!("library size mismatch: expected {expected_size} bytes, found {size} bytes"));
        }
        let identity = file_identity(handle)?;
        let final_path = final_path_for_handle(handle)?;
        let final_parent = final_path.parent().ok_or_else(|| "locked library final path has no parent".to_owned())?;
        let final_name = final_path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| "locked library final path has no valid file name".to_owned())?;
        if !windows_paths_equal(final_parent, &canonical_parent) || !final_name.eq_ignore_ascii_case(expected_file_name) {
            return Err(format!(
                "locked library final path does not match the expected contained path: {}",
                final_path.to_string_lossy()
            ));
        }
        if !windows_path_within(&final_path, &canonical_root) {
            return Err("locked library final path escapes containment root".to_owned());
        }

        let mut hasher = Sha256::new();
        let mut reader = &file;
        let mut buffer = [0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let read = reader.read(&mut buffer).map_err(|e| format!("could not read locked library: {e}"))?;
            if read == 0 {
                break;
            }
            total = total.checked_add(read as u64).ok_or_else(|| "locked library read length overflow".to_owned())?;
            if total > expected_size {
                return Err("locked library grew beyond the pinned size while reading".to_owned());
            }
            hasher.update(&buffer[..read]);
        }
        if total != expected_size {
            return Err(format!("library size changed while reading: expected {expected_size}, read {total}"));
        }
        let digest = hasher.finish().iter().map(|b| format!("{b:02x}")).collect::<String>();
        if digest != expected_sha256 {
            return Err(format!("library SHA-256 mismatch for '{expected_file_name}'"));
        }

        Ok(VerifiedLibraryLock {
            info: VerifiedLibraryInfo { canonical_path: final_path, size, sha256: digest },
            file,
            identity,
        })
    }

    pub(super) fn verify_loaded_module_path(lock: &VerifiedLibraryLock, module_path: &Path) -> Result<(), String> {
        let query = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(module_path)
            .map_err(|e| format!("loaded module path could not be inspected: {e}"))?;
        let handle = query.as_raw_handle();
        let _ = query_file_metadata(handle, "loaded module path")?;
        let final_path = final_path_for_handle(handle)?;
        if !windows_paths_equal(&final_path, &lock.info.canonical_path) {
            return Err("loaded module path does not match the verified locked library path".to_owned());
        }
        if file_identity(handle)? != lock.identity {
            return Err("loaded module file identity does not match the verified locked library".to_owned());
        }
        let locked_handle = lock.file.as_raw_handle();
        if file_identity(locked_handle)? != lock.identity {
            return Err("verified locked library file identity changed during load".to_owned());
        }
        Ok(())
    }
}

fn open_verified_library(
    containment_root: &Path,
    entry_path: &Path,
    expected_file_name: &str,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<VerifiedLibraryLock, String> {
    #[cfg(windows)]
    {
        handle_locked::open(containment_root, entry_path, expected_file_name, expected_size, expected_sha256)
    }
    #[cfg(not(windows))]
    {
        let _ = (containment_root, entry_path, expected_file_name, expected_size, expected_sha256);
        Err("handle-locked optional library loading is only implemented on Windows".to_owned())
    }
}

/// Verifies and loads one optional library through the injectable actual-load
/// backend while holding a read-only/FILE_SHARE_READ handle across the load and
/// post-load module identity check. On success the module remains loaded and
/// the file handle is closed. On post-load identity failure the module is
/// unloaded with `backend.unload` and the lock is closed before returning Err.
pub(crate) fn load_verified_optional_library_with<B: OptionalLibraryBackend>(
    containment_root: &Path,
    entry_path: &Path,
    expected_file_name: &str,
    expected_size: u64,
    expected_sha256: &str,
    backend: &mut B,
) -> Result<VerifiedLibraryInfo, String> {
    let lock = open_verified_library(containment_root, entry_path, expected_file_name, expected_size, expected_sha256)?;
    let module = backend.load(&lock.info)?;
    match backend
        .module_path(&module)
        .and_then(|module_path| lock.verify_loaded_module_path(&module_path))
    {
        Ok(()) => {
            let info = lock.info.clone();
            drop(lock);
            Ok(info)
        }
        Err(why) => {
            backend.unload(module);
            drop(lock);
            Err(why)
        }
    }
}

#[cfg(windows)]
struct WindowsLibraryBackend;

#[cfg(windows)]
impl OptionalLibraryBackend for WindowsLibraryBackend {
    type Module = windows_sys::Win32::Foundation::HMODULE;

    fn load(&mut self, verified: &VerifiedLibraryInfo) -> Result<Self::Module, String> {
        use windows_sys::Win32::System::LibraryLoader::{
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
        };
        let wide = handle_locked::load_path_wide(&verified.canonical_path);
        // SAFETY: NUL-terminated UTF-16 path from the handle-derived final path;
        // hFile is null as required; restricted DLL-load-dir/system32 search flags
        // exclude current directory and application search paths.
        let module = unsafe {
            LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)
        };
        if module.is_null() {
            Err(format!("restricted LoadLibraryExW failed: {}", std::io::Error::last_os_error()))
        } else {
            Ok(module)
        }
    }

    fn module_path(&mut self, module: &Self::Module) -> Result<PathBuf, String> {
        use std::os::windows::ffi::OsStringExt;
        use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
        let mut buffer = vec![0u16; 260];
        loop {
            // SAFETY: module came from LoadLibraryExW; buffer is valid for its length.
            let len = unsafe { GetModuleFileNameW(*module, buffer.as_mut_ptr(), buffer.len() as u32) };
            if len == 0 {
                return Err(format!("could not query loaded module path: {}", std::io::Error::last_os_error()));
            }
            let len = len as usize;
            if len < buffer.len() {
                return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len])));
            }
            if buffer.len() >= 32_768 {
                return Err("loaded module path is too long".to_owned());
            }
            let next = (buffer.len() * 2).min(32_768);
            buffer.resize(next, 0);
        }
    }

    fn unload(&mut self, module: Self::Module) {
        use windows_sys::Win32::Foundation::FreeLibrary;
        // SAFETY: module was returned by LoadLibraryExW and is freed once here.
        unsafe {
            FreeLibrary(module);
        }
    }
}

/// Production optional-library loader boundary. Only call after
/// [`crate::optional_mods::evaluate_and_maybe_load`] verified an allowlisted
/// package, its manifest and pins. Re-opens the entry with restrictive sharing,
/// re-verifies contained final path, file identity, size and SHA-256 from the
/// locked handle, keeps the handle open across restricted `LoadLibraryExW`, and
/// verifies the loaded module path/file identity before releasing the handle.
///
/// Residual limits (not claimed closed by this helper): ancestor directories
/// are checked for reparse points/canonical containment but are not themselves
/// handle-locked, so a same-user process able to rename/replace a parent
/// directory could in theory redirect the pathname before the loader opens it;
/// post-load path/file-ID verification detects that and unloads, but the wrong
/// image's initializer may already have run. Only the entry file is
/// handle-locked; other package files/transitive DLL dependencies are not
/// individually locked by this helper (the gate verifies pinned package files
/// first). There is no Authenticode/signature check, and no live
/// `LoadLibraryExW` run is part of the synthetic tests. Manual mapping is
/// deliberately rejected; production Kerosene remains unavailable until a
/// verified allowlist proof and the remaining live/legal gates are approved.
pub(crate) fn load_optional_library_verified(
    containment_root: &Path,
    entry_path: &Path,
    expected_file_name: &str,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        let mut backend = WindowsLibraryBackend;
        load_verified_optional_library_with(
            containment_root,
            entry_path,
            expected_file_name,
            expected_size,
            expected_sha256,
            &mut backend,
        )
        .map(|_info| ())
    }
    #[cfg(not(windows))]
    {
        let _ = (containment_root, entry_path, expected_file_name, expected_size, expected_sha256);
        Err("handle-locked optional library loading is only implemented on Windows".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::{ModEvent, dirs_of, load_folders, load_verified_folders, misplaced, proxies, unlocker_places};
    use std::path::{Path, PathBuf};

    #[test]
    fn automatic_mod_folders_are_not_scanned() {
        let local = Path::new("L");
        assert!(dirs_of(None, Some(Path::new("root/bin/native")), Some(local)).is_empty());
        assert!(dirs_of(Some("mine".into()), Some(Path::new("root/bin")), Some(local)).is_empty());
        assert!(dirs_of(None, None, None).is_empty());
    }

    #[test]
    fn a_loader_beside_darner_is_taken_unless_one_lies_beside_this_program() {
        let there = |files: &'static [&'static str]| move |file: &Path| files.iter().any(|f| Path::new(f) == file);
        let native = Path::new("game/native");
        assert_eq!(proxies(native, there(&["game/xinput1_4.dll", "game/version.dll"])), [PathBuf::from("game/xinput1_4.dll")]);
        assert_eq!(proxies(native, there(&["game/winmm.dll", "game/xinput1_4.dll"])), ["game/winmm.dll", "game/xinput1_4.dll"].map(PathBuf::from));
        // Windows has taken that one already.
        assert!(proxies(native, there(&["game/xinput1_4.dll", "game/native/xinput1_4.dll"])).is_empty());
        // This program stands where `darner.exe` would: Windows takes them all.
        assert!(proxies(Path::new("game"), there(&["game/xinput1_4.dll"])).is_empty());
    }

    #[test]
    fn what_nobody_loads_beside_darner_is_named_once() {
        let there = |files: &'static [&'static str]| move |file: &Path| files.iter().any(|f| Path::new(f) == file);
        let native = Path::new("game/native");
        assert!(misplaced(native, there(&[])).is_empty());
        // Those are loaded from there.
        assert!(misplaced(native, there(&["game/winmm.dll", "game/xinput1_4.dll"])).is_empty());
        assert_eq!(misplaced(native, there(&["game/version.dll", "game/dxgi.dll"])), ["dxgi.dll", "version.dll"]);
        // One beside the title is the one it takes.
        assert_eq!(misplaced(native, there(&["game/version.dll", "game/dxgi.dll", "game/native/dxgi.dll"])), ["version.dll"]);
        // This program stands where `darner.exe` would.
        assert!(misplaced(Path::new("game"), there(&["game/dxgi.dll"])).is_empty());
    }

    #[test]
    fn the_unlocker_is_where_darner_looks_for_it() {
        let all = unlocker_places(None, Some(Path::new("H")), Some(Path::new("root/bin")));
        let first = ["H/mfg/winmm.dll", "H/mfg/MFGUnlocker.dll", "H/mfg-unlocker/winmm.dll", "H/mfg-unlocker/MFGUnlocker.dll", "root/bin/mfg/winmm.dll"];
        assert_eq!(all[..5], first.map(PathBuf::from));
        assert!(all.contains(&PathBuf::from("root/mfg-unlocker/winmm.dll")));
        assert_eq!(all.last(), Some(&PathBuf::from("root/bin/winmm.dll")));
        assert_eq!(unlocker_places(Some("mine.dll".into()), Some(Path::new("H")), None), [PathBuf::from("mine.dll")]);
    }

    fn run(folders: Vec<Vec<&str>>, fail: &[&str]) -> Vec<ModEvent> {
        let folders = folders.into_iter().map(|f| f.into_iter().map(PathBuf::from).collect()).collect();
        let mut events = Vec::new();
        load_folders(
            folders,
            |p| if fail.iter().any(|f| p.ends_with(f)) { Err(126) } else { Ok(()) },
            |e| events.push(e),
        );
        events
    }

    #[test]
    fn loads_dlls_and_asis_and_skips_duplicate_names() {
        let events = run(vec![vec!["a/menu.dll", "a/trainer.asi"], vec!["b/MENU.dll", "b/other.dll"]], &[]);
        assert_eq!(
            events,
            vec![
                ModEvent::Loaded("a/menu.dll".into()),
                ModEvent::Loaded("a/trainer.asi".into()),
                ModEvent::Loaded("b/other.dll".into()),
            ]
        );
    }

    #[test]
    fn asis_beside_vicehook_are_left_to_it_unless_it_fails() {
        let events = run(vec![vec!["m/x.asi", "m/ViceHook.dll"]], &[]);
        assert_eq!(
            events,
            vec![
                ModEvent::Loaded("m/ViceHook.dll".into()),
                ModEvent::LeftToHost { asi: "m/x.asi".into(), host: "m/ViceHook.dll".into() },
            ]
        );
        let events = run(vec![vec!["m/x.asi", "m/ViceHook.dll"]], &["ViceHook.dll"]);
        assert_eq!(
            events,
            vec![ModEvent::Failed("m/ViceHook.dll".into(), 126), ModEvent::Loaded("m/x.asi".into())]
        );
    }

    #[test]
    fn managed_verified_route_delegates_to_host_and_never_falls_back_to_standalone_asi() {
        let folders = vec![vec![PathBuf::from("m/x.asi"), PathBuf::from("m/Kerosene.asi"), PathBuf::from("m/ViceHook.dll")]];
        let ok = load_verified_folders(folders.clone(), |_| Ok(()));
        assert_eq!(
            ok,
            vec![
                ModEvent::Loaded("m/ViceHook.dll".into()),
                ModEvent::LeftToHost { asi: "m/Kerosene.asi".into(), host: "m/ViceHook.dll".into() },
                ModEvent::LeftToHost { asi: "m/x.asi".into(), host: "m/ViceHook.dll".into() },
            ]
        );
        let mut attempted = Vec::new();
        let failed = load_verified_folders(folders, |path| {
            attempted.push(path.to_path_buf());
            if path.ends_with("ViceHook.dll") { Err(126) } else { Ok(()) }
        });
        assert_eq!(failed, vec![ModEvent::Failed("m/ViceHook.dll".into(), 126)]);
        assert_eq!(attempted, vec![PathBuf::from("m/ViceHook.dll")], "managed host failure must not load ASIs standalone");
    }
}

#[cfg(all(test, windows))]
mod verified_optional_tests {
    use super::{
        OptionalLibraryBackend, VerifiedLibraryInfo, load_verified_optional_library_with,
    };
    use std::cell::RefCell;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(1);

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct ObservedLock {
        read_allowed: bool,
        write_denied: bool,
        delete_denied: bool,
        rename_denied: bool,
    }

    struct FakeBackend {
        reported_path: PathBuf,
        load_calls: Rc<RefCell<Vec<VerifiedLibraryInfo>>>,
        observed: Rc<RefCell<Option<ObservedLock>>>,
        unloads: Rc<RefCell<usize>>,
        load_fails: bool,
        module_path_fails: bool,
    }

    impl FakeBackend {
        fn new(reported_path: PathBuf) -> Self {
            Self {
                reported_path,
                load_calls: Rc::new(RefCell::new(Vec::new())),
                observed: Rc::new(RefCell::new(None)),
                unloads: Rc::new(RefCell::new(0)),
                load_fails: false,
                module_path_fails: false,
            }
        }
    }

    impl OptionalLibraryBackend for FakeBackend {
        type Module = usize;

        fn load(&mut self, verified: &VerifiedLibraryInfo) -> Result<usize, String> {
            self.load_calls.borrow_mut().push(verified.clone());
            // The callback runs only after locked verification; probe the lock
            // from inside the load call (no real LoadLibrary is invoked here).
            let read_allowed = fs::File::open(&verified.canonical_path).is_ok();
            let write_denied = fs::OpenOptions::new().write(true).open(&verified.canonical_path).is_err();
            let delete_denied = fs::remove_file(&verified.canonical_path).is_err();
            let moved = verified.canonical_path.with_extension("moved-by-test");
            let rename_denied = fs::rename(&verified.canonical_path, &moved).is_err();
            *self.observed.borrow_mut() = Some(ObservedLock { read_allowed, write_denied, delete_denied, rename_denied });
            if self.load_fails {
                return Err("synthetic backend load failure".to_owned());
            }
            Ok(42)
        }

        fn module_path(&mut self, _module: &usize) -> Result<PathBuf, String> {
            if self.module_path_fails {
                Err("synthetic backend module path failure".to_owned())
            } else {
                Ok(self.reported_path.clone())
            }
        }

        fn unload(&mut self, _module: usize) {
            *self.unloads.borrow_mut() += 1;
        }
    }

    fn temp_base(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "indica-loader-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        base
    }

    fn fixture(base: &Path, bytes: &[u8]) -> (PathBuf, PathBuf) {
        let root = base.join("root");
        let dir = root.join("mods").join("optional").join("kerosene");
        fs::create_dir_all(&dir).unwrap();
        let entry = dir.join("plugin.asi");
        fs::write(&entry, bytes).unwrap();
        (root, entry)
    }

    fn sha(bytes: &[u8]) -> String {
        crate::optional_mods::sha256_hex(bytes)
    }

    #[test]
    fn load_library_path_strips_extended_drive_and_unc_prefixes_only() {
        let wide = |path: &str| {
            let mut value = super::handle_locked::load_path_wide(Path::new(path));
            assert_eq!(value.pop(), Some(0));
            String::from_utf16_lossy(&value)
        };
        assert_eq!(wide(r"\\?\C:\root\mods\plugin.dll"), r"C:\root\mods\plugin.dll");
        assert_eq!(wide(r"\\?\c:\root\mods\plugin.dll"), r"c:\root\mods\plugin.dll");
        assert_eq!(wide(r"\\?\UNC\server\share\plugin.dll"), r"\\server\share\plugin.dll");
        assert_eq!(wide(r"\\?\unc\server\share\plugin.dll"), r"\\server\share\plugin.dll");
        assert_eq!(
            wide(r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\plugin.dll"),
            r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\plugin.dll"
        );
        assert_eq!(wide(r"C:\already\standard.dll"), r"C:\already\standard.dll");
    }

    #[test]
    fn verified_optional_helper_locks_handle_verifies_pins_and_checks_module_identity() {
        let base = temp_base("lock");
        // Larger than one 64 KiB read chunk to exercise the streaming hash loop.
        let bytes: Vec<u8> = (0..70_000u32).map(|i| (i.wrapping_mul(31).wrapping_add(7)) as u8).collect();
        let (root, entry) = fixture(&base, &bytes);
        let expected_sha = sha(&bytes);
        let mut backend = FakeBackend::new(entry.clone());
        let calls = backend.load_calls.clone();
        let observed = backend.observed.clone();
        let unloads = backend.unloads.clone();

        let info = load_verified_optional_library_with(&root, &entry, "plugin.asi", bytes.len() as u64, &expected_sha, &mut backend)
            .expect("verified synthetic entry should pass with a fake loader backend");

        assert_eq!(info.canonical_path, fs::canonicalize(&entry).unwrap());
        assert_eq!(info.size, bytes.len() as u64);
        assert_eq!(info.sha256, expected_sha);
        assert_eq!(*calls.borrow(), vec![info.clone()], "fake loader receives the verified canonical path/size/digest after checks");
        let lock = observed.borrow().clone().expect("fake loader called");
        assert!(lock.read_allowed, "loader-compatible read must be allowed while the lock is held");
        assert!(lock.write_denied, "write access must be denied while the lock is held");
        assert!(lock.delete_denied, "delete must be denied while the lock is held");
        assert!(lock.rename_denied, "rename/replacement must be denied while the lock is held");
        assert_eq!(*unloads.borrow(), 0);
        assert_eq!(fs::read(&entry).unwrap(), bytes);
        // The handle is closed after the load/identity check completes.
        fs::OpenOptions::new().write(true).open(&entry).expect("handle must be closed after success");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn verified_optional_helper_refuses_bad_pins_paths_types_and_restricted_open_conflicts_before_loader() {
        let base = temp_base("reject");
        let bytes = b"synthetic pinned bytes";
        let (root, entry) = fixture(&base, bytes);
        let good_sha = sha(bytes);
        let size = bytes.len() as u64;
        let mut backend = FakeBackend::new(entry.clone());
        let calls = backend.load_calls.clone();

        let err = load_verified_optional_library_with(&root, &entry, "plugin.asi", size + 1, &good_sha, &mut backend).unwrap_err();
        assert!(err.contains("size mismatch"), "{err}");
        let err = load_verified_optional_library_with(&root, &entry, "plugin.asi", size, &sha(b"wrong"), &mut backend).unwrap_err();
        assert!(err.contains("SHA-256 mismatch"), "{err}");
        let err = load_verified_optional_library_with(&root, &entry, "plugin.asi", size, "not-a-digest", &mut backend).unwrap_err();
        assert!(err.contains("SHA-256 pin"), "{err}");
        let err = load_verified_optional_library_with(&root, &entry, "other.asi", size, &good_sha, &mut backend).unwrap_err();
        assert!(err.contains("does not match"), "{err}");
        let err = load_verified_optional_library_with(&root, &entry, r"..\plugin.asi", size, &good_sha, &mut backend).unwrap_err();
        assert!(err.contains("invalid expected library file name"), "{err}");

        let outside = base.join("outside").join("plugin.asi");
        fs::create_dir_all(outside.parent().unwrap()).unwrap();
        fs::write(&outside, bytes).unwrap();
        let err = load_verified_optional_library_with(&root, &outside, "plugin.asi", size, &good_sha, &mut backend).unwrap_err();
        assert!(err.contains("escapes containment root"), "{err}");
        let parent_escape = root.join("..").join("outside").join("plugin.asi");
        let err = load_verified_optional_library_with(&root, &parent_escape, "plugin.asi", size, &good_sha, &mut backend).unwrap_err();
        assert!(err.contains("parent, root or prefix") || err.contains("escapes containment root"), "{err}");

        let dir_as_file = root.join("mods").join("optional").join("kerosene").join("dir.bin");
        fs::create_dir_all(&dir_as_file).unwrap();
        let err = load_verified_optional_library_with(&root, &dir_as_file, "dir.bin", 1, &good_sha, &mut backend).unwrap_err();
        assert!(err.contains("not a regular file"), "{err}");
        let missing = root.join("mods").join("optional").join("kerosene").join("missing.bin");
        let err = load_verified_optional_library_with(&root, &missing, "missing.bin", 1, &good_sha, &mut backend).unwrap_err();
        assert!(err.contains("missing"), "{err}");

        // An already-writable open handle conflicts with FILE_SHARE_READ-only open.
        let held = fs::OpenOptions::new().read(true).write(true).open(&entry).unwrap();
        let err = load_verified_optional_library_with(&root, &entry, "plugin.asi", size, &good_sha, &mut backend).unwrap_err();
        assert!(err.contains("restrictive sharing"), "{err}");
        drop(held);

        assert!(calls.borrow().is_empty(), "loader backend must not be called after any refused check: {:?}", calls.borrow());
        assert_eq!(fs::read(&entry).unwrap(), bytes);
        assert_eq!(fs::read(&outside).unwrap(), bytes);
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    fn try_junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .is_ok_and(|out| out.status.success())
    }

    #[test]
    fn verified_optional_helper_refuses_reparse_junction_and_root_link_paths() {
        let base = temp_base("junction");
        let bytes = b"outside synthetic bytes";
        let outside = base.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("plugin.asi"), bytes).unwrap();
        let root = base.join("root");
        let plugin = root.join("mods").join("optional").join("kerosene");
        fs::create_dir_all(plugin.parent().unwrap()).unwrap();
        if !try_junction(&plugin, &outside) {
            let _ = fs::remove_dir_all(&base);
            panic!("could not create test junction (mklink /J failed)");
        }
        let entry = plugin.join("plugin.asi");
        let mut backend = FakeBackend::new(entry.clone());
        let calls = backend.load_calls.clone();
        let err = load_verified_optional_library_with(&root, &entry, "plugin.asi", bytes.len() as u64, &sha(bytes), &mut backend).unwrap_err();
        assert!(err.contains("reparse"), "{err}");
        assert!(calls.borrow().is_empty());
        assert_eq!(fs::read(outside.join("plugin.asi")).unwrap(), bytes);
        fs::remove_dir(&plugin).unwrap();

        // Containment root itself as a junction must also be refused.
        let real_root = base.join("real-root");
        fs::create_dir_all(&real_root).unwrap();
        fs::write(real_root.join("plugin.asi"), bytes).unwrap();
        let root_link = base.join("root-link");
        if !try_junction(&root_link, &real_root) {
            let _ = fs::remove_dir_all(&base);
            panic!("could not create containment-root junction (mklink /J failed)");
        }
        let linked_entry = root_link.join("plugin.asi");
        let mut backend = FakeBackend::new(linked_entry.clone());
        let calls = backend.load_calls.clone();
        let err = load_verified_optional_library_with(
            &root_link,
            &linked_entry,
            "plugin.asi",
            bytes.len() as u64,
            &sha(bytes),
            &mut backend,
        )
        .unwrap_err();
        assert!(err.contains("reparse"), "{err}");
        assert!(calls.borrow().is_empty());
        fs::remove_dir(&root_link).unwrap();
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn verified_optional_helper_unloads_and_refuses_on_post_load_identity_or_backend_failures() {
        let base = temp_base("post-load");
        let bytes = b"pinned entry bytes";
        let (root, entry) = fixture(&base, bytes);
        let size = bytes.len() as u64;
        let good_sha = sha(bytes);
        let wrong_dir = root.join("mods").join("optional").join("other");
        fs::create_dir_all(&wrong_dir).unwrap();
        let wrong = wrong_dir.join("plugin.asi");
        fs::write(&wrong, b"different synthetic bytes").unwrap();

        // Fake backend reports a different loaded module path: refused + unloaded.
        let mut backend = FakeBackend::new(wrong.clone());
        let calls = backend.load_calls.clone();
        let unloads = backend.unloads.clone();
        let err = load_verified_optional_library_with(&root, &entry, "plugin.asi", size, &good_sha, &mut backend).unwrap_err();
        assert!(err.contains("does not match"), "{err}");
        assert_eq!(calls.borrow().len(), 1);
        assert_eq!(*unloads.borrow(), 1, "mismatched loaded module must be unloaded");
        assert_eq!(fs::read(&entry).unwrap(), bytes);
        fs::OpenOptions::new().write(true).open(&entry).expect("handle must be closed after post-load refusal");

        // Fake backend reports a missing loaded module path: refused + unloaded.
        let mut backend = FakeBackend::new(root.join("mods").join("optional").join("missing.asi"));
        let unloads = backend.unloads.clone();
        let err = load_verified_optional_library_with(&root, &entry, "plugin.asi", size, &good_sha, &mut backend).unwrap_err();
        assert!(err.contains("could not be inspected"), "{err}");
        assert_eq!(*unloads.borrow(), 1);

        // Fake backend load failure: propagated, no module unload, handle closed.
        let mut backend = FakeBackend::new(entry.clone());
        backend.load_fails = true;
        let unloads = backend.unloads.clone();
        let err = load_verified_optional_library_with(&root, &entry, "plugin.asi", size, &good_sha, &mut backend).unwrap_err();
        assert!(err.contains("synthetic backend load failure"), "{err}");
        assert_eq!(*unloads.borrow(), 0);
        fs::OpenOptions::new().write(true).open(&entry).expect("handle must be closed after load failure");

        // Fake backend module path query failure: refused + unloaded.
        let mut backend = FakeBackend::new(entry.clone());
        backend.module_path_fails = true;
        let unloads = backend.unloads.clone();
        let err = load_verified_optional_library_with(&root, &entry, "plugin.asi", size, &good_sha, &mut backend).unwrap_err();
        assert!(err.contains("synthetic backend module path failure"), "{err}");
        assert_eq!(*unloads.borrow(), 1);
        let _ = fs::remove_dir_all(&base);
    }
}
