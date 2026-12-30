//! `Indica.exe nv-profile`: read-only NVIDIA shader-heap status for the game.
//!
//! Indica Native N2 removes all NVIDIA driver-profile writes, power-setting
//! changes, administrator elevation and profile deletion. Only an explicit
//! read-only status query remains; `--mb` and `--remove` are rejected by the
//! CLI before this module is called. Nothing here calls any `NvAPI_DRS_*`
//! write function.

use std::ffi::c_void;

use anyhow::{Context, Result, bail};

/// The driver setting: the size of the shader heap, in bytes (a DWORD).
pub const SHADER_HEAP_SETTING: u32 = 0x001A_BC0F;
/// The driver setting: the power management mode (`PREFERRED_PSTATE_ID`, a DWORD).
pub const POWER_SETTING: u32 = 0x1057_EB71;
/// Its value "Prefer maximum performance" (`PREFERRED_PSTATE_PREFER_MAX`).
pub const POWER_PREFER_MAX: u32 = 1;
/// The sizes formerly offered for writes, MiB (reported in help/UI only).
pub const SIZES_MB: [u32; 2] = [1024, 2048];

const UNICODE_LEN: usize = 2048;
type Unicode = [u16; UNICODE_LEN];

const OK: i32 = 0;
const SETTING_NOT_FOUND: i32 = -160;
const PROFILE_NOT_FOUND: i32 = -163;
const EXECUTABLE_NOT_FOUND: i32 = -166;

const fn version<T>(v: u32) -> u32 {
    size_of::<T>() as u32 | (v << 16)
}

#[repr(C)]
struct Profile {
    version: u32,
    name: Unicode,
    gpu_support: u32,
    is_predefined: u32,
    num_apps: u32,
    num_settings: u32,
}

#[repr(C)]
struct Application {
    version: u32,
    is_predefined: u32,
    app_name: Unicode,
    friendly_name: Unicode,
    launcher: Unicode,
}

#[repr(C)]
struct Setting {
    version: u32,
    name: Unicode,
    id: u32,
    kind: u32,
    location: u32,
    is_current_predefined: u32,
    is_predefined_valid: u32,
    predefined: [u8; 4100],
    current: [u8; 4100],
}

const _: () = assert!(size_of::<Profile>() == 4116);
const _: () = assert!(size_of::<Application>() == 12296);
const _: () = assert!(size_of::<Setting>() == 12320);

fn unicode(s: &str) -> Box<Unicode> {
    let mut out = Box::new([0u16; UNICODE_LEN]);
    for (slot, unit) in out.iter_mut().take(UNICODE_LEN - 1).zip(s.encode_utf16()) {
        *slot = unit;
    }
    out
}

fn from_unicode(s: &Unicode) -> String {
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end])
}

fn zeroed<T>() -> Box<T> {
    // SAFETY: every structure here is plain integers and arrays of them; all zero is valid.
    unsafe { Box::new(std::mem::zeroed()) }
}

/// Capture the real executable before `DARNER_HOST_NAME` masks it for mods.
pub fn own_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "Indica.exe".to_owned())
}

/// NvAPI only promises the profile used at launch for a fully qualified path.
/// Its application key is a NUL-terminated NvAPI_UnicodeString, not a Win32 device path.
fn lookup_name(exe: &str) -> Result<String> {
    use std::path::{Component, Path, Prefix};

    let mut name = exe.replace('/', "\\");
    if name.starts_with(r"\\?\") && name.split('\\').any(|part| part.ends_with(['.', ' '])) {
        bail!("stripping the verbatim path prefix would change the executable name");
    }
    let path = Path::new(&name);
    match path.components().next() {
        Some(Component::Prefix(p)) if path.is_absolute() => match p.kind() {
            Prefix::VerbatimDisk(_) => name.replace_range(..4, ""),
            Prefix::VerbatimUNC(_, _) => name.replace_range(..8, r"\\"),
            Prefix::Disk(_) | Prefix::UNC(_, _) => (),
            _ => bail!("not a DOS or UNC executable path"),
        },
        Some(Component::Normal(_)) if !name.contains(['\\', ':']) => {
            if !name.to_ascii_lowercase().ends_with(".exe") {
                name.push_str(".exe");
            }
        }
        _ => bail!("use a full executable path or a bare executable name"),
    }
    if name.contains('\0') || name.encode_utf16().count() >= UNICODE_LEN {
        bail!("executable name does not fit the driver's {UNICODE_LEN}-unit NUL-terminated string");
    }
    Ok(name)
}

pub fn own_path() -> Result<String> {
    let path = std::env::current_exe()?;
    lookup_name(path.to_str().context("executable path is not valid Unicode")?)
}

fn is_there(path: &str) -> bool {
    std::path::Path::new(path).is_file()
}

fn status_names(own: &str, extra: &[String]) -> Result<Vec<String>> {
    let mut names = vec![lookup_name(own)?];
    for exe in extra {
        let name = lookup_name(exe)?;
        if !names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
            names.push(name);
        }
    }
    Ok(names)
}

type Session = *mut c_void;
type Handle = *mut c_void;

struct MatchedApp {
    profile: Handle,
    name: String,
}

/// Keep the path's match even if the basename lookup is ambiguous.
fn effective_application(
    exe: &str,
    mut find: impl FnMut(&str) -> Result<Option<MatchedApp>>,
) -> Result<(Option<MatchedApp>, bool)> {
    let effective = find(exe)?;
    let same_profile = exe.rsplit_once('\\').is_none_or(|(_, bare)| {
        find(bare).is_ok_and(|other| other.map(|a| a.profile) == effective.as_ref().map(|a| a.profile))
    });
    Ok((effective, same_profile))
}

/// Read-only driver functions only. No write/create/delete/save entry points
/// exist in this module in N2.
struct Api {
    create_session: unsafe extern "C" fn(*mut Session) -> i32,
    destroy_session: unsafe extern "C" fn(Session) -> i32,
    load_settings: unsafe extern "C" fn(Session) -> i32,
    find_profile: unsafe extern "C" fn(Session, *const u16, *mut Handle) -> i32,
    find_application: unsafe extern "C" fn(Session, *const u16, *mut Handle, *mut Application) -> i32,
    get_setting: unsafe extern "C" fn(Session, Handle, u32, *mut Setting) -> i32,
    get_profile_info: unsafe extern "C" fn(Session, Handle, *mut Profile) -> i32,
}

impl Api {
    fn load() -> Result<Self> {
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
        let name: Vec<u16> = "nvapi64.dll\0".encode_utf16().collect();
        let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            bail!("nvapi64.dll is not on this PC: no NVIDIA driver, nothing to do");
        }
        let query = unsafe { GetProcAddress(module, c"nvapi_QueryInterface".as_ptr().cast()) }
            .context("nvapi64.dll has no nvapi_QueryInterface")?;
        let query: unsafe extern "C" fn(u32) -> *mut c_void = unsafe { std::mem::transmute(query) };
        let get = |id: u32, what: &str| -> Result<*mut c_void> {
            let f = unsafe { query(id) };
            if f.is_null() {
                bail!("this NVIDIA driver does not give {what}")
            } else {
                Ok(f)
            }
        };
        let initialize = get(0x0150_E828, "NvAPI_Initialize")?;
        let status = unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> i32>(initialize)() };
        if status != OK {
            bail!("NvAPI_Initialize failed ({status}): no NVIDIA card in use?");
        }
        unsafe {
            Ok(Self {
                create_session: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut Session) -> i32>(get(0x0694_D52E, "NvAPI_DRS_CreateSession")?),
                destroy_session: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Session) -> i32>(get(0xDAD9_CFF8, "NvAPI_DRS_DestroySession")?),
                load_settings: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Session) -> i32>(get(0x375D_BD6B, "NvAPI_DRS_LoadSettings")?),
                find_profile: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Session, *const u16, *mut Handle) -> i32>(get(0x7E4A_9A0B, "NvAPI_DRS_FindProfileByName")?),
                find_application: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Session, *const u16, *mut Handle, *mut Application) -> i32>(get(0xEEE5_66B2, "NvAPI_DRS_FindApplicationByName")?),
                get_setting: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Session, Handle, u32, *mut Setting) -> i32>(get(0x73BF_8338, "NvAPI_DRS_GetSetting")?),
                get_profile_info: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Session, Handle, *mut Profile) -> i32>(get(0x61CD_6FD6, "NvAPI_DRS_GetProfileInfo")?),
            })
        }
    }
}

struct Drs {
    api: Api,
    session: Session,
}

impl Drs {
    fn open() -> Result<Self> {
        let api = Api::load()?;
        let mut session: Session = std::ptr::null_mut();
        let status = unsafe { (api.create_session)(&mut session) };
        if status != OK {
            bail!("NvAPI_DRS_CreateSession failed ({status})");
        }
        let drs = Self { api, session };
        let status = unsafe { (drs.api.load_settings)(drs.session) };
        if status != OK {
            bail!("NvAPI_DRS_LoadSettings failed ({status})");
        }
        Ok(drs)
    }

    fn find_profile(&self, name: &str) -> Result<Option<Handle>> {
        let name = unicode(name);
        let mut handle: Handle = std::ptr::null_mut();
        match unsafe { (self.api.find_profile)(self.session, name.as_ptr(), &mut handle) } {
            OK => Ok(Some(handle)),
            PROFILE_NOT_FOUND => Ok(None),
            status => bail!("NvAPI_DRS_FindProfileByName failed ({status})"),
        }
    }

    fn application(&self, exe: &str) -> Result<Option<MatchedApp>> {
        let name = unicode(exe);
        let mut handle: Handle = std::ptr::null_mut();
        let mut app = zeroed::<Application>();
        app.version = version::<Application>(1);
        match unsafe { (self.api.find_application)(self.session, name.as_ptr(), &mut handle, &mut *app) } {
            OK => Ok(Some(MatchedApp { profile: handle, name: from_unicode(&app.app_name) })),
            EXECUTABLE_NOT_FOUND => Ok(None),
            status => bail!("NvAPI_DRS_FindApplicationByName({exe}) failed ({status})"),
        }
    }

    fn report_heap(&self, exe: &str, label: Option<&str>) -> Result<(Option<u32>, bool)> {
        let (app, same_profile) = effective_application(exe, |key| self.application(key))?;
        let label = label.unwrap_or_else(|| if same_profile { exe.rsplit('\\').next().unwrap_or(exe) } else { exe });
        let bytes = if let Some(app) = app {
            let name = self.profile_name(app.profile)?;
            let bytes = self.heap(app.profile)?;
            let power = self.dword(app.profile, POWER_SETTING).unwrap_or(None);
            println!(
                "{label}: profile \"{name}\", matched application \"{}\" (lookup \"{exe}\"), shader heap {}, power management {}",
                app.name, describe(bytes), describe_power(power)
            );
            bytes
        } else {
            println!("{label}: in no profile, shader heap not set (the driver's 512 MiB); lookup \"{exe}\"");
            None
        };
        if !same_profile {
            eprintln!("{label}: the driver uses a profile made for this path (often by the NVIDIA app), not the one found by name. Profile writes are disabled in Indica Native N2; status is read-only.");
        }
        Ok((bytes.map(|b| b >> 20), same_profile))
    }

    fn profile_name(&self, handle: Handle) -> Result<String> {
        Ok(from_unicode(&self.profile_info(handle)?.name))
    }

    fn profile_info(&self, handle: Handle) -> Result<Box<Profile>> {
        let mut info = zeroed::<Profile>();
        info.version = version::<Profile>(1);
        let status = unsafe { (self.api.get_profile_info)(self.session, handle, &mut *info) };
        if status != OK {
            bail!("NvAPI_DRS_GetProfileInfo failed ({status})");
        }
        Ok(info)
    }

    fn heap(&self, profile: Handle) -> Result<Option<u32>> {
        self.dword(profile, SHADER_HEAP_SETTING)
    }

    fn dword(&self, profile: Handle, id: u32) -> Result<Option<u32>> {
        let mut setting = zeroed::<Setting>();
        setting.version = version::<Setting>(1);
        match unsafe { (self.api.get_setting)(self.session, profile, id, &mut *setting) } {
            OK => Ok(Some(u32::from_le_bytes(setting.current[..4].try_into().expect("4 bytes")))),
            SETTING_NOT_FOUND => Ok(None),
            status => bail!("NvAPI_DRS_GetSetting failed ({status})"),
        }
    }
}

impl Drop for Drs {
    fn drop(&mut self) {
        unsafe {
            (self.api.destroy_session)(self.session);
        }
    }
}

/// The power management mode as the log says it.
fn describe_power(value: Option<u32>) -> &'static str {
    match value {
        Some(POWER_PREFER_MAX) => "Prefer maximum performance",
        Some(_) => "set (not maximum performance)",
        None => "the driver's default",
    }
}

fn describe(value: Option<u32>) -> String {
    match value {
        Some(bytes) => format!("{} MiB (0x{bytes:08X})", bytes >> 20),
        None => "not set (the driver's 512 MiB)".to_owned(),
    }
}

/// Explicit read-only status. Profile writes and removals are disabled in N2.
pub fn status(extra: &[String]) -> Result<()> {
    let own = own_path()?;
    let mut extra = extra.to_vec();
    if let Ok(roots) = darner_core::paths::Roots::resolve() {
        let host = roots.native_runtime_dir().join("darner.exe");
        if is_there(&host.to_string_lossy()) {
            extra.push(host.to_string_lossy().into_owned());
        }
    }
    let names = status_names(&own, &extra)?;
    let drs = Drs::open()?;
    for exe in names {
        drs.report_heap(&exe, None)?;
    }
    Ok(())
}

/// Writing NVIDIA driver profiles is disabled in Indica Native N2.
pub fn install(_mb: u32, _exes: &[String]) -> Result<()> {
    bail!("writing NVIDIA driver profiles is disabled in Indica Native N2 (read-only status only)")
}

/// Removing NVIDIA driver profiles is disabled in Indica Native N2.
pub fn remove() -> Result<()> {
    bail!("removing NVIDIA driver profiles is disabled in Indica Native N2 (read-only status only)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_writes_are_disabled_and_status_helpers_are_read_only() {
        assert!(install(2048, &[]).is_err());
        assert!(remove().is_err());
        let path = r"C:\Games\game\darner.exe";
        let app = |id, name: &str| MatchedApp { profile: std::ptr::without_provenance_mut(id), name: name.to_owned() };
        // Full path and bare name resolve to the same profile: same_profile is true.
        let (found, same) = effective_application(path, |key| {
            let id = if key == path {
                7
            } else {
                assert_eq!(key, "darner.exe");
                7
            };
            Ok(Some(app(id, if key == path { "game" } else { "bare" })))
        })
        .unwrap();
        assert_eq!(found.map(|a| a.name), Some("game".to_owned()));
        assert!(same);
        // Full path and bare name resolve to different profiles: same_profile is false.
        let (found, same) = effective_application(path, |key| {
            let id = if key == path {
                7
            } else {
                assert_eq!(key, "darner.exe");
                8
            };
            Ok(Some(app(id, "game")))
        })
        .unwrap();
        assert!(found.is_some());
        assert!(!same);
    }

    #[test]
    fn status_names_are_the_own_path_and_extra_paths() {
        let own = r"C:\Games\darner.exe";
        let extra = [r"D:\Games\darner.exe".to_owned(), "darner.exe".to_owned()];
        assert_eq!(status_names(own, &extra).unwrap(), [own, r"D:\Games\darner.exe", "darner.exe"]);
        let host = r"C:\Users\x\AppData\Local\IndicaNative\runtime\native\darner.exe";
        assert_eq!(status_names(own, &[host.to_owned()]).unwrap(), [own, host]);
    }

    #[test]
    fn lookup_names_use_dos_and_unc_paths_without_verbatim_prefixes() {
        for (input, expected) in [
            (r"\\?\C:\Games\darner.exe", r"C:\Games\darner.exe"),
            ("C:/Games/darner.exe", r"C:\Games\darner.exe"),
            (r"\\?\UNC\server\share\darner.exe", r"\\server\share\darner.exe"),
            ("//server/share/darner.exe", r"\\server\share\darner.exe"),
            ("runner", "runner.exe"),
        ] {
            assert_eq!(lookup_name(input).unwrap(), expected);
        }
        for invalid in [r"C:darner.exe", r"\Games\darner.exe", r"\\.\pipe\darner", r"\\?\GLOBALROOT\Device\darner", "foo\0bar.exe"] {
            assert!(lookup_name(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn a_driver_key_needs_room_for_its_utf16_terminator() {
        // 3 ("C:\") + 2039 + 5 ("d.exe") = 2047 UTF-16 units: fits under UNICODE_LEN = 2048.
        // Adding one unit gives 2048, which lookup_name rejects (>= UNICODE_LEN).
        let fits = format!("C:\\{}d.exe", "a".repeat(2039));
        assert_eq!(fits.encode_utf16().count(), 2047);
        assert_eq!(lookup_name(&fits).unwrap(), fits);
        let too_long = format!("{fits}x");
        assert_eq!(too_long.encode_utf16().count(), 2048);
        assert!(lookup_name(&too_long).is_err());
    }

    #[test]
    fn the_effective_match_is_not_replaced_by_the_install_targets_match() {
        let path = r"C:\Games\darner.exe";
        let app = |id, name: &str| MatchedApp { profile: std::ptr::without_provenance_mut(id), name: name.to_owned() };
        for (actual, bare, same) in [(1, 2, false), (2, 1, false), (1, 1, true), (0, 1, false), (1, 0, false), (0, 0, true)] {
            let (found, can_install) = effective_application(path, |key| {
                let id = if key == path { actual } else { assert_eq!(key, "darner.exe"); bare };
                Ok((id != 0).then(|| app(id, key)))
            })
            .unwrap();
            assert_eq!(found.as_ref().map(|a| a.name.as_str()), (actual != 0).then_some(path));
            assert_eq!(can_install, same);
        }
        let (found, can_install) = effective_application(path, |key| {
            if key == path {
                Ok(Some(app(1, path)))
            } else {
                bail!("ambiguous basename")
            }
        })
        .unwrap();
        assert_eq!(found.unwrap().name, path);
        assert!(!can_install);
        assert!(effective_application(path, |_| bail!("effective lookup failed")).is_err());
    }

    #[test]
    fn the_power_mode_is_said_plainly() {
        assert_eq!(describe_power(Some(POWER_PREFER_MAX)), "Prefer maximum performance");
        assert_eq!(describe_power(Some(0)), "set (not maximum performance)");
        assert_eq!(describe_power(None), "the driver's default");
        assert_eq!(describe(None), "not set (the driver's 512 MiB)");
        assert_eq!(describe(Some(1024 << 20)), "1024 MiB (0x40000000)");
    }
}
