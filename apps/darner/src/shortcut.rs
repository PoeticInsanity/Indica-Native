//! Opt-in direct Desktop shortcut for the first-run options.
//!
//! The shortcut points straight at this program (`Indica.exe`), with no bridge or
//! launcher and no arguments. Its name comes from the local title metadata
//! (`MicrosoftGame.config`, `ShellVisuals@DefaultDisplayName`, with the same
//! fallbacks as the legacy launcher's `GamePackage.Read(root).Title`) and is
//! sanitised like the legacy `GameShortcut.FileName`. Its icon is the verified
//! VI-only `game.ico` asset, written under the isolated root's config folder.
//!
//! Everything here is isolated: the Desktop folder is injectable, and tests only
//! ever use temporary directories. Nothing touches the Start Menu, pinned items,
//! icon cache, registry or any unrelated Desktop entry.

use std::ffi::c_void;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use windows::core::{Interface, HSTRING};
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile, STGM_READ,
    CoUninitialize,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath};

/// The verified VI-only game icon shipped with the launcher assets
/// (76,630 B, SHA-256 b31c16c70b6aeced57087992574c497f56ad61005dfc3b0ea14479ba6f6af63a).
pub(crate) const GAME_ICON: &[u8] = include_bytes!("../assets/prep/game.ico");

const SLGP_RAWPATH: u32 = 0x0000_0004;
const LINK_LIMIT: u64 = 1 << 20;

/// What became of the opt-in shortcut attempt. Never fatal to the launch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ShortcutStatus {
    /// A new direct shortcut was written.
    Created(PathBuf),
    /// A matching shortcut was already there and was left untouched.
    AlreadyPresent(PathBuf),
    /// A different file already uses the name: left untouched.
    ForeignPresent(PathBuf),
    /// No Desktop folder could be found (or the injected probe returned none).
    NoDesktop,
    /// Another problem; the message is safe to log/show.
    Failed(String),
}

impl ShortcutStatus {
    /// A stable machine-readable word for logs.
    pub(crate) fn word(&self) -> &'static str {
        match self {
            ShortcutStatus::Created(_) => "created",
            ShortcutStatus::AlreadyPresent(_) => "already-present",
            ShortcutStatus::ForeignPresent(_) => "skipped-existing-different-file",
            ShortcutStatus::NoDesktop => "skipped-no-desktop-folder",
            ShortcutStatus::Failed(_) => "failed",
        }
    }

}

/// Where the Desktop folder is. Production uses the known folder; tests inject
/// a temporary directory through [`ensure_on_desktop`].
pub(crate) fn desktop_folder() -> Option<PathBuf> {
    // SAFETY: plain known-folder query; the returned string is freed below.
    unsafe {
        let mut raw: *mut u16 = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DONT_VERIFY as u32, std::ptr::null_mut(), &mut raw);
        if hr < 0 || raw.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *raw.add(len) != 0 {
            len += 1;
        }
        let path = PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(raw, len)));
        CoTaskMemFree(raw as *const c_void);
        (!path.as_os_str().is_empty()).then_some(path)
    }
}

/// Characters Windows does not allow in a file name (`Path.GetInvalidFileNameChars()`),
/// besides control characters below 0x20 which are filtered first.
fn invalid_file_char(c: char) -> bool {
    matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
}

/// The shortcut's file name from the local title, matching the legacy
/// `GameShortcut.FileName`: control and invalid file-name characters are removed,
/// the result is trimmed and trailing dots are trimmed, capped at 80 characters
/// (trailing space trimmed after the cap), and `Indica.lnk` is the fallback.
pub(crate) fn shortcut_file_name(title: &str) -> String {
    let cleaned: String = title.chars().filter(|&c| c >= ' ' && !invalid_file_char(c)).collect();
    let trimmed = cleaned.trim().trim_end_matches('.');
    let mut clean: String = trimmed.chars().take(80).collect();
    while clean.ends_with(' ') {
        clean.pop();
    }
    let clean = if clean.is_empty() { "Indica" } else { clean.as_str() };
    format!("{clean}.lnk")
}

/// Reads the local title the way the legacy `GamePackage.Read(root).Title` did:
/// `ShellVisuals@DefaultDisplayName` from the local manifest, then the folder
/// title, then `Identity@Name`'s last segment, then the drive root's title.
pub(crate) fn local_title(root: &Path) -> String {
    let manifest = manifest_in(root).and_then(|path| std::fs::read_to_string(path).ok());
    if let Some(text) = manifest.as_deref() {
        if let Some(name) = manifest_display_name(text)
            && !(manifest_executable_matches(text, &name))
        {
            return name;
        }
        if let Some(name) = folder_title(root) {
            return name;
        }
        if let Some(name) = manifest_identity_title(text) {
            return name;
        }
    } else if let Some(name) = folder_title(root) {
        return name;
    }
    root_title(root)
}

/// `MicrosoftGame.Config`/`MicrosoftGame.config` (case-insensitive on Windows),
/// then `MicrosoftGame.Config.txt` as the legacy `GameFolder.ManifestIn` did.
fn manifest_in(root: &Path) -> Option<PathBuf> {
    for name in ["MicrosoftGame.config", "MicrosoftGame.Config"] {
        let path = root.join(name);
        if path.is_file() {
            return Some(path);
        }
    }
    let mut fallback = None;
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.eq_ignore_ascii_case("MicrosoftGame.Config") && entry.path().is_file() {
                return Some(entry.path());
            }
            if fallback.is_none() && name.eq_ignore_ascii_case("MicrosoftGame.Config.txt") && entry.path().is_file() {
                fallback = Some(entry.path());
            }
        }
    }
    fallback
}

fn readable(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() || t.get(..12).is_some_and(|p| p.eq_ignore_ascii_case("ms-resource:")) {
        return None;
    }
    let joined = t.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(joined.chars().take(120).collect())
}

fn decode_xml(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Finds the first opening tag named `name` (local name, case-sensitive like the
/// legacy XML checks) and returns its attribute text without `<name` and `>`.
fn tag_attributes<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = xml;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if rest.starts_with(['/', '!', '?']) {
            continue;
        }
        // Find the matching '>' respecting quoted attribute values.
        let bytes = rest.as_bytes();
        let mut quote = 0u8;
        let mut end = None;
        for (i, &b) in bytes.iter().enumerate() {
            if quote != 0 {
                if b == quote {
                    quote = 0;
                }
            } else if b == b'"' || b == b'\'' {
                quote = b;
            } else if b == b'>' {
                end = Some(i);
                break;
            }
        }
        let Some(end) = end else { return None };
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        let name_end = tag.find(|c: char| c.is_ascii_whitespace() || c == '/').unwrap_or(tag.len());
        if &tag[..name_end] == name {
            return Some(&tag[name_end..]);
        }
    }
    None
}

fn attr(attrs: &str, name: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' && bytes[i] != b'/' {
            i += 1;
        }
        if start == i {
            i += 1;
            continue;
        }
        let key = &attrs[start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || (bytes[i] != b'"' && bytes[i] != b'\'') {
            continue;
        }
        let quote = bytes[i];
        i += 1;
        let val_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        let value = &attrs[val_start..i];
        if i < bytes.len() {
            i += 1;
        }
        if key.eq_ignore_ascii_case(name) {
            return Some(decode_xml(value));
        }
    }
    None
}

fn manifest_display_name(xml: &str) -> Option<String> {
    let attrs = tag_attributes(xml, "ShellVisuals")?;
    let value = attr(attrs, "DefaultDisplayName")?;
    readable(&value)
}

fn manifest_executable_matches(xml: &str, name: &str) -> bool {
    let mut rest = xml;
    let wanted = name.trim();
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if !rest.starts_with("Executable") {
            continue;
        }
        let synthetic = format!("<{rest}");
        let Some(attrs) = tag_attributes(&synthetic, "Executable") else { continue };
        if let Some(file) = attr(attrs, "Name") {
            let stem = Path::new(file.trim()).file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if !stem.is_empty() && stem.eq_ignore_ascii_case(wanted) {
                return true;
            }
        }
        // Move past this tag so the loop cannot revisit it.
        if let Some(end) = rest.find('>') {
            rest = &rest[end + 1..];
        } else {
            break;
        }
    }
    false
}

fn manifest_identity_title(xml: &str) -> Option<String> {
    let attrs = tag_attributes(xml, "Identity")?;
    let name = attr(attrs, "Name")?;
    let last = name.split('.').next_back().unwrap_or("");
    readable(last)
}

fn folder_title(root: &Path) -> Option<String> {
    let trimmed = root.to_string_lossy();
    let trimmed = trimmed.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return None;
    }
    let dir = Path::new(trimmed);
    let dir = if dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Content"))
        && dir.parent().and_then(Path::parent).is_some()
    {
        dir.parent()?
    } else {
        dir
    };
    dir.parent()?;
    let name = dir.file_name()?.to_string_lossy().replace('_', " ");
    readable(&name)
}

fn root_title(root: &Path) -> String {
    let mut components = root.components();
    let text = match (components.next(), components.next()) {
        (Some(prefix), Some(_)) => prefix.as_os_str().to_string_lossy().into_owned(),
        (Some(one), None) => one.as_os_str().to_string_lossy().into_owned(),
        _ => String::new(),
    };
    text.trim_end_matches(['\\', '/']).to_owned()
}

fn win_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        text.into_owned()
    }
}

fn same_path(a: &str, b: &str) -> bool {
    let clean = |s: &str| {
        let s = s.trim().replace('/', "\\").trim_end_matches('\\').to_owned();
        let s = s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned();
        s.to_lowercase()
    };
    clean(a) == clean(b)
}

/// What an existing `.lnk` file says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkInfo {
    pub(crate) target: String,
    pub(crate) arguments: String,
    pub(crate) working_dir: String,
    pub(crate) icon: String,
}

struct ComGuard {
    uninit: bool,
}

impl ComGuard {
    fn new() -> Result<ComGuard, String> {
        // SAFETY: plain COM initialization for this thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr == S_OK || hr == S_FALSE {
            Ok(ComGuard { uninit: true })
        } else if hr == RPC_E_CHANGED_MODE {
            // The thread already uses another apartment model; COM objects still work.
            Ok(ComGuard { uninit: false })
        } else {
            Err(format!("COM could not start (0x{:08x})", hr.0 as u32))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninit {
            // SAFETY: balances our successful CoInitializeEx.
            unsafe { CoUninitialize() };
        }
    }
}

/// Reads a `.lnk`'s target, arguments, working folder and icon location.
pub(crate) fn read_link(link: &Path) -> Option<LinkInfo> {
    let meta = std::fs::symlink_metadata(link).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > LINK_LIMIT {
        return None;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return None;
        }
    }
    let _com = ComGuard::new().ok()?;
    // SAFETY: ShellLink is the registered Shell Link coclass; all calls are plain COM.
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = shell.cast().ok()?;
        persist.Load(&HSTRING::from(win_path(link)), STGM_READ).ok()?;
        let mut target = vec![0u16; 32768];
        let mut args = vec![0u16; 32768];
        let mut dir = vec![0u16; 32768];
        let mut icon = vec![0u16; 32768];
        shell.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH).ok()?;
        shell.GetArguments(&mut args).ok()?;
        shell.GetWorkingDirectory(&mut dir).ok()?;
        let mut index = 0i32;
        shell.GetIconLocation(&mut icon, &mut index).ok()?;
        let text = |buf: &[u16]| {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..end])
        };
        Some(LinkInfo {
            target: text(&target),
            arguments: text(&args),
            working_dir: text(&dir),
            icon: text(&icon),
        })
    }
}

/// Writes a direct Shell Link to `target` at `link` with no arguments, the
/// executable's folder as working directory, and `icon` as its icon.
fn write_link(link: &Path, target: &Path, description: &str, icon: &Path) -> Result<(), String> {
    let parent = link.parent().ok_or("the shortcut has no folder")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let _com = ComGuard::new()?;
    let temp = PathBuf::from(format!("{}.indica-new-{}", link.display(), std::process::id()));
    let done = (|| -> Result<(), String> {
        // SAFETY: ShellLink is the registered Shell Link coclass; all calls are plain COM.
        unsafe {
            let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("the Shell Link object could not be made ({e})"))?;
            let persist: IPersistFile = shell.cast().map_err(|e| format!("the Shell Link does not expose IPersistFile ({e})"))?;
            let set = |result: windows::core::Result<()>| result.map_err(|e| format!("the Shell Link could not be filled ({e})"));
            set(shell.SetPath(&HSTRING::from(win_path(target))))?;
            set(shell.SetArguments(&HSTRING::from("")))?;
            set(shell.SetWorkingDirectory(&HSTRING::from(win_path(target.parent().unwrap_or(Path::new("."))))))?;
            set(shell.SetDescription(&HSTRING::from(description)))?;
            set(shell.SetShowCmd(SW_SHOWNORMAL))?;
            set(shell.SetIconLocation(&HSTRING::from(win_path(icon)), 0))?;
            persist
                .Save(&HSTRING::from(win_path(&temp)), true)
                .map_err(|e| format!("the shortcut file could not be written ({e})"))?;
        }
        // Publish: only if nothing appeared under that name meanwhile.
        if link.exists() {
            let _ = std::fs::remove_file(&temp);
            return Err("a file appeared under the shortcut name meanwhile".into());
        }
        std::fs::rename(&temp, link)
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&temp);
            })
            .map_err(|e| format!("{}: {e}", link.display()))?;
        Ok(())
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    done
}

/// Materialises the verified icon under the isolated root and returns its path.
pub(crate) fn ensure_icon(config_dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(config_dir).map_err(|e| format!("{}: {e}", config_dir.display()))?;
    let path = config_dir.join("game.ico");
    if std::fs::read(&path).ok().as_deref() != Some(GAME_ICON) {
        let temp = config_dir.join(format!("game.ico.tmp-{}", std::process::id()));
        std::fs::write(&temp, GAME_ICON).map_err(|e| format!("{}: {e}", temp.display()))?;
        std::fs::rename(&temp, &path).inspect_err(|_| {
            let _ = std::fs::remove_file(&temp);
        }).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(path)
}

/// Ensures a direct Desktop shortcut to `target` exists in `desktop`.
/// Matching shortcut: success/no-op. A different existing file: left untouched
/// and reported. Never touches any other file.
pub(crate) fn ensure_on_desktop(
    desktop: Option<&Path>,
    title: &str,
    target: &Path,
    icon: &Path,
) -> ShortcutStatus {
    let Some(desktop) = desktop else {
        return ShortcutStatus::NoDesktop;
    };
    let link = desktop.join(shortcut_file_name(title));
    if std::fs::symlink_metadata(&link).is_ok() {
        let ours = read_link(&link).is_some_and(|info| {
            same_path(&info.target, &win_path(target)) && info.arguments.trim().is_empty()
        });
        return if ours {
            ShortcutStatus::AlreadyPresent(link)
        } else {
            ShortcutStatus::ForeignPresent(link)
        };
    }
    if !desktop.is_dir() {
        return ShortcutStatus::Failed(format!("{} is not a folder", desktop.display()));
    }
    match write_link(&link, target, title, icon) {
        Ok(()) => ShortcutStatus::Created(link),
        Err(e) => ShortcutStatus::Failed(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("indica-shortcut-unit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_icon_asset_is_the_verified_vi_only_file() {
        assert_eq!(GAME_ICON.len(), 76_630);
        assert_eq!(GAME_ICON[0..4], [0, 0, 1, 0], "ICO header");
        // Full SHA-256 is recorded in the handoff and verified against the copied asset.
    }

    #[test]
    fn shortcut_name_follows_the_legacy_sanitisation() {
        assert_eq!(shortcut_file_name("Indica"), "Indica.lnk");
        assert_eq!(shortcut_file_name("  Game: Title?  "), "Game Title.lnk");
        assert_eq!(shortcut_file_name("dots..."), "dots.lnk");
        assert_eq!(shortcut_file_name("a/b\\c<d>e\"f|g?h*i"), "abcdefghi.lnk");
        assert_eq!(shortcut_file_name("bad\u{0001}control"), "badcontrol.lnk");
        assert_eq!(shortcut_file_name("   ...   "), "Indica.lnk");
        assert_eq!(shortcut_file_name(""), "Indica.lnk");
        let long = "A".repeat(100);
        assert_eq!(shortcut_file_name(&long), format!("{}.lnk", "A".repeat(80)));
        let spaced = format!("{}   tail", "B".repeat(78));
        assert_eq!(shortcut_file_name(&spaced), format!("{}.lnk", "B".repeat(78)));
    }

    #[test]
    fn local_title_reads_shell_visuals_then_fallbacks() {
        let dir = temp("title");
        let root = dir.join("My_Game_Folder");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("MicrosoftGame.config"),
            r#"<?xml version="1.0"?><Game><Identity Name="Publisher.SampleGame"/><ShellVisuals DefaultDisplayName="  Sample   Title  " Square44x44Logo="x.png"/></Game>"#,
        )
        .unwrap();
        assert_eq!(local_title(&root), "Sample Title");
        // Folder fallback when the manifest has no display name.
        std::fs::write(root.join("MicrosoftGame.config"), "<Game><Identity Name='Pub.SampleGame'/></Game>").unwrap();
        assert_eq!(local_title(&root), "My Game Folder");
        // Identity fallback when the folder is a drive-like or unnamed location: use Content folder's parent traversal.
        let content = root.join("Content");
        std::fs::create_dir_all(&content).unwrap();
        std::fs::write(content.join("MicrosoftGame.Config"), "<Game><Identity Name='Pub.IdentityTitle'/></Game>").unwrap();
        assert_eq!(local_title(&content), "My Game Folder");
        // Resource names are ignored, leading to the folder fallback.
        std::fs::write(content.join("MicrosoftGame.Config"), r#"<Game><ShellVisuals DefaultDisplayName="ms-resource:AppName"/><Identity Name="Pub.LastPart"/></Game>"#).unwrap();
        assert_eq!(local_title(&content), "My Game Folder");
        // No manifest at all: still folder title, never a hardcoded game title.
        let bare = dir.join("Folder_Only");
        std::fs::create_dir_all(&bare).unwrap();
        assert_eq!(local_title(&bare), "Folder Only");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn desktop_link_round_trips_and_matches_in_a_temp_folder() {
        let dir = temp("roundtrip");
        let desktop = dir.join("Desktop");
        std::fs::create_dir_all(&desktop).unwrap();
        let exe_dir = dir.join("app");
        std::fs::create_dir_all(&exe_dir).unwrap();
        let exe = exe_dir.join("Indica.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let icon = ensure_icon(&dir.join("config")).unwrap();
        assert_eq!(std::fs::read(&icon).unwrap(), GAME_ICON);
        let status = ensure_on_desktop(Some(&desktop), "Sample: Title?", &exe, &icon);
        let link = desktop.join("Sample Title.lnk");
        assert_eq!(status, ShortcutStatus::Created(link.clone()));
        assert!(link.is_file());
        let info = read_link(&link).expect("the link can be read back");
        assert!(same_path(&info.target, &win_path(&exe)), "{}", info.target);
        assert_eq!(info.arguments.trim(), "");
        assert!(same_path(&info.working_dir, &win_path(&exe_dir)), "{}", info.working_dir);
        assert!(same_path(&info.icon, &win_path(&icon)), "{}", info.icon);
        // Matching existing shortcut is a no-op and is not rewritten.
        let before = std::fs::read(&link).unwrap();
        assert_eq!(ensure_on_desktop(Some(&desktop), "Sample: Title?", &exe, &icon), ShortcutStatus::AlreadyPresent(link.clone()));
        assert_eq!(std::fs::read(&link).unwrap(), before);
        // Only the one file exists in the injected Desktop.
        let names: Vec<_> = std::fs::read_dir(&desktop).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["Sample Title.lnk".to_owned()]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_foreign_file_with_the_shortcut_name_is_left_untouched() {
        let dir = temp("foreign");
        let desktop = dir.join("Desktop");
        std::fs::create_dir_all(&desktop).unwrap();
        let exe = dir.join("Indica.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let icon = ensure_icon(&dir.join("config")).unwrap();
        let link = desktop.join("Other Game.lnk");
        std::fs::write(&link, b"not ours at all").unwrap();
        let status = ensure_on_desktop(Some(&desktop), "Other Game", &exe, &icon);
        assert_eq!(status, ShortcutStatus::ForeignPresent(link.clone()));
        assert_eq!(std::fs::read(&link).unwrap(), b"not ours at all");
        // A shortcut to another program is also foreign and stays as it is.
        let other = dir.join("Other.exe");
        std::fs::write(&other, b"MZ").unwrap();
        assert!(matches!(ensure_on_desktop(Some(&desktop), "Another", &other, &icon), ShortcutStatus::Created(_)));
        let other_link = desktop.join("Another.lnk");
        let before = std::fs::read(&other_link).unwrap();
        assert_eq!(ensure_on_desktop(Some(&desktop), "Another", &exe, &icon), ShortcutStatus::ForeignPresent(other_link.clone()));
        assert_eq!(std::fs::read(&other_link).unwrap(), before);
        // No injected Desktop folder: reported, nothing created anywhere.
        assert_eq!(ensure_on_desktop(None, "Other Game", &exe, &icon), ShortcutStatus::NoDesktop);
        let _ = std::fs::remove_dir_all(dir);
    }
}
