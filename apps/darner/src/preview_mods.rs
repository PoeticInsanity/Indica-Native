//! Private-preview-only embedded optional-mod package.
//!
//! Builds compiled with `INDICA_PRIVATE_PREVIEW=1` carry the exact local
//! pinned package bytes and install them under the isolated root's existing
//! optional-plugin store (`mods/optional/kerosene`) before the native child
//! starts. The existing selective startup route verifies the manifest and
//! file pins and loads the host/ASIs only when the persisted trainer choice
//! selects it (or by the preview default), while explicit Off, Native and
//! `DARNER_NO_MODS` remain fail-closed opt-outs. Nothing here downloads,
//! overwrites an existing file, or accepts unexpected/tampered files.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use darner_core::paths::Roots;

pub(super) struct Part {
    pub(super) name: &'static str,
    pub(super) hash: &'static str,
    pub(super) packed: &'static [u8],
}

include!(concat!(env!("OUT_DIR"), "/bundled_preview.rs"));

const PACKAGE_ID: &str = "kerosene";
const MAX_MENU_STYLE_BYTES: u64 = 256 * 1024;

pub(crate) fn install(settings: Option<&Path>) -> Result<usize, String> {
    if no_mods_from_env(|key| std::env::var(key).ok()) {
        return Ok(0);
    }
    if let Some(settings) = settings
        && explicit_opt_out(settings)?
    {
        return Ok(0);
    }
    let roots = Roots::resolve().map_err(|e| format!("resolving isolated root: {e}"))?;
    let dest = roots.mods_dir().join("optional").join(PACKAGE_ID);
    if !dest.starts_with(roots.root()) {
        return Err("optional preview package path escapes isolated root".to_owned());
    }
    extract_package(&dest, PARTS)
}

fn no_mods_from_env(get: impl Fn(&str) -> Option<String>) -> bool {
    get("DARNER_NO_MODS").is_some_and(|value| {
        let value = value.trim().to_ascii_lowercase();
        !value.is_empty() && !matches!(value.as_str(), "0" | "false" | "off" | "no")
    })
}

fn explicit_opt_out(settings: &Path) -> Result<bool, String> {
    let path = settings.with_file_name("menu_style.ini");
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("reading menu_style.ini: {error}")),
    };
    let mut bytes = Vec::new();
    file.take(MAX_MENU_STYLE_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("reading menu_style.ini: {e}"))?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(matches!(trainer_choice(&text).as_deref(), Some("off" | "native")))
}

fn trainer_choice(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((key, value)) = line.split_once('=') else { continue };
        if key.trim() == "trainer_choice" {
            return Some(value.trim().to_ascii_lowercase());
        }
    }
    None
}

fn validate_relative(name: &str) -> Result<Vec<&str>, String> {
    if name.is_empty()
        || name.len() > 240
        || name.contains('\\')
        || name.contains(':')
        || name.chars().any(char::is_control)
    {
        return Err(format!("unsafe embedded payload path: {name:?}"));
    }
    let parts: Vec<&str> = name.split('/').collect();
    if parts.len() > 8 {
        return Err(format!("embedded payload path is too deep: {name}"));
    }
    for part in &parts {
        if part.is_empty()
            || part.len() > 160
            || *part == "."
            || *part == ".."
            || part.starts_with(' ')
            || part.ends_with(' ')
            || part.ends_with('.')
            || windows_reserved(part)
        {
            return Err(format!("unsafe embedded payload path component in {name:?}"));
        }
    }
    Ok(parts)
}

fn windows_reserved(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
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

fn extract_package(base: &Path, parts: &[Part]) -> Result<usize, String> {
    if parts.is_empty() {
        return Err("embedded preview payload is empty".to_owned());
    }
    let mut expected: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut expected_dirs: BTreeSet<String> = BTreeSet::new();
    for part in parts {
        let segments = validate_relative(part.name)?;
        let mut rel_dir = String::new();
        for (index, segment) in segments.iter().enumerate() {
            if index + 1 < segments.len() {
                if !rel_dir.is_empty() {
                    rel_dir.push('/');
                }
                rel_dir.push_str(segment);
                expected_dirs.insert(rel_dir.clone());
            }
        }
        let bytes = crate::packed::inflate(part.packed)
            .map_err(|error| format!("unpacking embedded payload {}: {error}", part.name))?;
        if blake3::hash(&bytes).to_hex().as_str() != part.hash {
            return Err(format!("embedded payload is damaged: {}", part.name));
        }
        if expected.insert(part.name.to_owned(), bytes).is_some() {
            return Err(format!("duplicate embedded payload path: {}", part.name));
        }
    }
    if let Ok(meta) = std::fs::symlink_metadata(base) {
        if metadata_is_reparse(&meta) || !meta.is_dir() {
            return Err(format!("optional preview package path is unsafe: {}", base.display()));
        }
        verify_existing_tree(base, "", &expected, &expected_dirs)?;
    }
    std::fs::create_dir_all(base).map_err(|e| format!("creating {}: {e}", base.display()))?;
    let meta = std::fs::symlink_metadata(base).map_err(|e| format!("inspecting {}: {e}", base.display()))?;
    if metadata_is_reparse(&meta) || !meta.is_dir() {
        return Err(format!("optional preview package path is unsafe: {}", base.display()));
    }
    let mut written = 0usize;
    for (name, bytes) in &expected {
        let segments = validate_relative(name)?;
        let mut dest: PathBuf = base.to_path_buf();
        for segment in &segments {
            dest.push(segment);
        }
        if !dest.starts_with(base) {
            return Err(format!("embedded payload path escapes package root: {name}"));
        }
        if dest.is_file() {
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
        }
        write_atomic_new(&dest, bytes)?;
        written += 1;
    }
    Ok(written)
}

fn verify_existing_tree(
    dir: &Path,
    rel_dir: &str,
    expected: &BTreeMap<String, Vec<u8>>,
    expected_dirs: &BTreeSet<String>,
) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("listing {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("reading {}: {e}", dir.display()))?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "optional preview package has a non-UTF-8 entry".to_owned())?;
        let rel = if rel_dir.is_empty() { name } else { format!("{rel_dir}/{name}") };
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|e| format!("inspecting {}: {e}", path.display()))?;
        if metadata_is_reparse(&meta) {
            return Err(format!("optional preview package contains a reparse point: {rel}"));
        }
        if meta.is_dir() {
            if !expected_dirs.contains(&rel) {
                return Err(format!("unexpected directory in optional preview package: {rel}"));
            }
            verify_existing_tree(&path, &rel, expected, expected_dirs)?;
        } else if meta.is_file() {
            let Some(want) = expected.get(&rel) else {
                return Err(format!("unexpected file in optional preview package: {rel}"));
            };
            let have = std::fs::read(&path).map_err(|e| format!("reading existing {rel}: {e}"))?;
            if have != *want {
                return Err(format!("existing file differs from embedded preview payload: {rel}"));
            }
        } else {
            return Err(format!("unsupported entry in optional preview package: {rel}"));
        }
    }
    Ok(())
}

fn write_atomic_new(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    let name = dest.file_name().and_then(|n| n.to_str()).ok_or_else(|| "destination has no file name".to_owned())?;
    let parent = dest.parent().ok_or_else(|| "destination has no parent".to_owned())?;
    let temp = parent.join(format!(".{name}.preview-{}.part", std::process::id()));
    let _ = std::fs::remove_file(&temp);
    let outcome = (|| -> io::Result<()> {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        publish_new(&temp, dest)
    })();
    if let Err(error) = outcome {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("writing {}: {error}", dest.display()));
    }
    Ok(())
}

fn publish_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let from: Vec<u16> = from.as_os_str().encode_wide().chain([0]).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: both paths are terminated and remain live for the call.
    let moved = unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileExW(from.as_ptr(), to.as_ptr(), 0) };
    if moved == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deflate(bytes: &[u8]) -> &'static [u8] {
        let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(bytes).unwrap();
        Box::leak(encoder.finish().unwrap().into_boxed_slice())
    }

    #[test]
    fn embedded_preview_payload_extracts_whole_and_rejects_tamper_or_extras() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("mods/optional/kerosene");
        assert_eq!(extract_package(&base, PARTS).unwrap(), PARTS.len());
        for part in PARTS {
            let path = base.join(part.name);
            let bytes = std::fs::read(&path).unwrap();
            assert_eq!(blake3::hash(&bytes).to_hex().as_str(), part.hash, "{}", part.name);
        }
        assert_eq!(extract_package(&base, PARTS).unwrap(), 0);

        let first = &PARTS[0];
        let first_path = base.join(first.name);
        let original = std::fs::read(&first_path).unwrap();
        std::fs::write(&first_path, b"user-modified").unwrap();
        let error = extract_package(&base, PARTS).unwrap_err();
        assert!(error.contains("differs from embedded preview payload"), "{error}");
        assert_eq!(std::fs::read(&first_path).unwrap(), b"user-modified", "existing file must be preserved");
        std::fs::write(&first_path, &original).unwrap();

        let extra = base.join("unexpected.txt");
        std::fs::write(&extra, b"extra").unwrap();
        let error = extract_package(&base, PARTS).unwrap_err();
        assert!(error.contains("unexpected file"), "{error}");
    }

    #[test]
    fn embedded_preview_rejects_unsafe_names_and_damaged_hashes() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("package");
        let bad = Part { name: "../escape.dll", hash: "0", packed: &[] };
        assert!(extract_package(&base, &[bad]).unwrap_err().contains("unsafe embedded payload path"));
        let packed = deflate(b"payload");
        let wrong = Part { name: "live/file.txt", hash: "0", packed };
        assert!(extract_package(&base, &[wrong]).unwrap_err().contains("damaged"));
        assert!(!base.exists());
    }

    #[test]
    fn opt_out_flags_and_menu_style_disable_preview_materialization() {
        assert!(no_mods_from_env(|key| (key == "DARNER_NO_MODS").then(|| "1".to_owned())));
        assert!(!no_mods_from_env(|key| (key == "DARNER_NO_MODS").then(|| "0".to_owned())));
        assert!(!no_mods_from_env(|_| None));

        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings.ini");
        assert!(!explicit_opt_out(&settings).unwrap());
        std::fs::write(temp.path().join("menu_style.ini"), "trainer_choice = off\n").unwrap();
        assert!(explicit_opt_out(&settings).unwrap());
        std::fs::write(temp.path().join("menu_style.ini"), "trainer_choice = native\n").unwrap();
        assert!(explicit_opt_out(&settings).unwrap());
        std::fs::write(temp.path().join("menu_style.ini"), "trainer_choice = kerosene\n").unwrap();
        assert!(!explicit_opt_out(&settings).unwrap());
        std::fs::write(temp.path().join("menu_style.ini"), "trainer_choice = unknown\n").unwrap();
        assert!(!explicit_opt_out(&settings).unwrap());
    }
}
