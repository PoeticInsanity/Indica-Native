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
//!
//! On later starts, the exact runtime-generated files the pinned mods write
//! (`RUNTIME_FILES`) and the pinned seed files the runtime legitimately
//! rewrites (`MUTABLE_SEED_FILES`) are accepted and preserved byte-for-byte.
//! The embedded fresh `live/Kerosene/settings.ini` seed selects the existing
//! Purple Haze theme (`theme_file=indica-purple-haze.ini`); existing seeds are
//! never overwritten, so explicit user themes and existing Alpha4 seeds stay
//! untouched. Every other embedded payload file is still verified against its
//! embedded hash; missing embedded files are still written atomically, and
//! unexpected files/directories, executable additions, reparse points and
//! oversized allowed runtime/seed entries are still rejected.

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

/// Runtime-generated files that the pinned preview package may leave in its
/// package store after a successful start. Later starts accept them only at
/// these exact relative paths, as regular bounded files, and never modify,
/// delete or normalize them.
const RUNTIME_FILES: &[&str] = &[
    "live/FairRaces.log",
    "live/ViceConsole.log",
    "live/ViceHook.log",
    "live/vi_radio.log",
    "live/vi_radio_state.json",
    "live/Kerosene/restore_point.ini",
    "live/Kerosene/state.ini",
];

/// Pinned seed files that the running mods legitimately rewrite. Later starts
/// preserve an existing regular file's bytes exactly (never rewritten or
/// normalized); a missing seed is written atomically from the embedded payload
/// as on the first start.
const MUTABLE_SEED_FILES: &[&str] = &[
    "live/Kerosene/settings.ini",
    "live/ViceHook.ini",
    "live/vi_radio.toml",
];

/// Upper bound for an allowed runtime or mutable seed file (64 MiB each).
const MAX_MUTABLE_FILE_BYTES: u64 = 64 * 1024 * 1024;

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

fn is_runtime_file(rel: &str) -> bool {
    RUNTIME_FILES.contains(&rel)
}

fn is_mutable_seed_file(rel: &str) -> bool {
    MUTABLE_SEED_FILES.contains(&rel)
}

fn check_mutable_size(rel: &str, meta: &std::fs::Metadata) -> Result<(), String> {
    if meta.len() > MAX_MUTABLE_FILE_BYTES {
        return Err(format!(
            "allowed runtime or seed file is too large: {rel} ({} bytes; maximum {MAX_MUTABLE_FILE_BYTES})",
            meta.len()
        ));
    }
    Ok(())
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
            if is_runtime_file(&rel) {
                check_mutable_size(&rel, &meta)?;
                continue;
            }
            let Some(want) = expected.get(&rel) else {
                return Err(format!("unexpected file in optional preview package: {rel}"));
            };
            if is_mutable_seed_file(&rel) {
                check_mutable_size(&rel, &meta)?;
                continue;
            }
            if meta.len() != want.len() as u64 {
                return Err(format!("existing file differs from embedded preview payload: {rel}"));
            }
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
        // Packaged fresh extraction gets the Purple Haze default via the embedded seed;
        // existing mutable seeds are preserved on later starts (tested below).
        let fresh_seed = std::fs::read(base.join("live/Kerosene/settings.ini")).unwrap();
        assert_eq!(fresh_seed.len(), 878, "fresh Kerosene settings seed size");
        let theme_lines: Vec<&[u8]> = fresh_seed.split(|&b| b == b'\n').filter(|line| line.starts_with(b"theme_file=")).collect();
        assert_eq!(theme_lines, [b"theme_file=indica-purple-haze.ini".as_slice()], "fresh seed selects Purple Haze once");
        assert!(fresh_seed.ends_with(b"theme_file=indica-purple-haze.ini\n"), "fresh seed ends with Purple Haze line");
        assert!(base.join("live/Kerosene/themes/indica-purple-haze.ini").is_file(), "Purple Haze theme asset extracted beside seed");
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

    const OBSERVED_RUNTIME_FILES: [&str; 7] = [
        "live/FairRaces.log",
        "live/ViceConsole.log",
        "live/ViceHook.log",
        "live/vi_radio.log",
        "live/vi_radio_state.json",
        "live/Kerosene/restore_point.ini",
        "live/Kerosene/state.ini",
    ];
    const OBSERVED_MUTABLE_SEEDS: [&str; 3] = [
        "live/Kerosene/settings.ini",
        "live/ViceHook.ini",
        "live/vi_radio.toml",
    ];

    fn runtime_fixture(rel: &str) -> Vec<u8> {
        let mut bytes = vec![0, 1, 0xff];
        bytes.extend_from_slice(format!("synthetic runtime content for {rel}\r\nsecond line\n").as_bytes());
        bytes
    }

    fn seed_fixture(rel: &str) -> Vec<u8> {
        let mut bytes = b"\xef\xbb\xbf; synthetic mutated seed ".to_vec();
        bytes.extend_from_slice(rel.as_bytes());
        bytes.extend_from_slice(b"\r\nuser_setting = changed\n\x00\xff");
        bytes
    }

    fn files_under(base: &Path) -> Vec<String> {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    walk(root, &path, out);
                } else {
                    out.push(path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        let mut files = Vec::new();
        walk(base, base, &mut files);
        files.sort();
        files
    }

    /// Extracts the real embedded payload and simulates the observed second
    /// start: all 7 runtime files exist and all 3 mutable seeds were changed.
    fn valid_second_start(temp: &tempfile::TempDir, tag: &str) -> (PathBuf, BTreeMap<&'static str, Vec<u8>>) {
        let base = temp.path().join(tag).join("mods/optional/kerosene");
        assert_eq!(extract_package(&base, PARTS).unwrap(), PARTS.len());
        let mut fixtures = BTreeMap::new();
        for &rel in OBSERVED_RUNTIME_FILES.iter().chain(OBSERVED_MUTABLE_SEEDS.iter()) {
            let bytes = if OBSERVED_RUNTIME_FILES.contains(&rel) { runtime_fixture(rel) } else { seed_fixture(rel) };
            std::fs::write(base.join(rel), &bytes).unwrap();
            fixtures.insert(rel, bytes);
        }
        (base, fixtures)
    }

    #[test]
    fn second_start_accepts_and_preserves_observed_runtime_files_and_mutated_seeds() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("mods/optional/kerosene");
        assert!(PARTS.iter().any(|p| p.name == "manifest.txt"), "real embedded preview payload expected");
        assert!(PARTS.len() > 200, "embedded preview payload: {} parts", PARTS.len());
        assert_eq!(extract_package(&base, PARTS).unwrap(), PARTS.len());
        for rel in OBSERVED_MUTABLE_SEEDS {
            assert!(PARTS.iter().any(|p| p.name == rel), "seed in embedded payload: {rel}");
        }
        let mut expected_files: BTreeSet<String> = PARTS.iter().map(|p| p.name.to_owned()).collect();
        let mut preserved: BTreeMap<&str, Vec<u8>> = BTreeMap::new();
        for rel in OBSERVED_RUNTIME_FILES {
            let bytes = runtime_fixture(rel);
            std::fs::write(base.join(rel), &bytes).unwrap();
            preserved.insert(rel, bytes);
            expected_files.insert(rel.to_owned());
        }
        for rel in OBSERVED_MUTABLE_SEEDS {
            let bytes = seed_fixture(rel);
            std::fs::write(base.join(rel), &bytes).unwrap();
            preserved.insert(rel, bytes);
        }
        let before: BTreeMap<&str, (Vec<u8>, std::time::SystemTime)> = preserved
            .keys()
            .map(|&rel| {
                let path = base.join(rel);
                let bytes = std::fs::read(&path).unwrap();
                (rel, (bytes, std::fs::metadata(&path).unwrap().modified().unwrap()))
            })
            .collect();
        assert_eq!(extract_package(&base, PARTS).unwrap(), 0, "second start writes nothing");
        for (&rel, (bytes, modified)) in &before {
            let path = base.join(rel);
            assert_eq!(&std::fs::read(&path).unwrap(), bytes, "preserved byte-for-byte: {rel}");
            assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), *modified, "not rewritten: {rel}");
        }
        // Immutable embedded payload files are still intact; changed seeds were
        // accepted as-is rather than normalized to the embedded seed bytes.
        for part in PARTS {
            let path = base.join(part.name);
            let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", part.name));
            if OBSERVED_MUTABLE_SEEDS.contains(&part.name) {
                assert_eq!(bytes, seed_fixture(part.name), "mutated seed preserved: {}", part.name);
            } else {
                assert_eq!(blake3::hash(&bytes).to_hex().as_str(), part.hash, "immutable payload intact: {}", part.name);
            }
        }
        let files = files_under(&base);
        assert_eq!(files, expected_files.into_iter().collect::<Vec<_>>(), "exact tree after second start");
        assert!(!files.iter().any(|f| f.contains(".preview-") || f.ends_with(".part")));
        // A third start remains idempotent with the same allowed runtime/seed files.
        assert_eq!(extract_package(&base, PARTS).unwrap(), 0);
        for (&rel, (bytes, _)) in &before {
            assert_eq!(&std::fs::read(base.join(rel)).unwrap(), bytes, "third start preserved: {rel}");
        }
    }

    #[test]
    fn missing_embedded_files_are_restored_atomically_while_runtime_and_changed_seeds_survive() {
        let temp = tempfile::tempdir().unwrap();
        let (base, fixtures) = valid_second_start(&temp, "missing");
        for rel in ["live/FairRaces.asi", "licenses/Kerosene/Kerosene-LICENSE.txt", "live/vi_radio.toml"] {
            std::fs::remove_file(base.join(rel)).unwrap();
        }
        let runtime_before: Vec<(&str, Vec<u8>)> = fixtures
            .iter()
            .filter(|(rel, _)| OBSERVED_RUNTIME_FILES.contains(rel))
            .map(|(rel, bytes)| (*rel, bytes.clone()))
            .collect();
        let changed_seeds_before: Vec<(&str, Vec<u8>)> = fixtures
            .iter()
            .filter(|(rel, _)| OBSERVED_MUTABLE_SEEDS.contains(rel) && **rel != "live/vi_radio.toml")
            .map(|(rel, bytes)| (*rel, bytes.clone()))
            .collect();
        assert_eq!(extract_package(&base, PARTS).unwrap(), 3, "three missing embedded payload files restored");
        for rel in ["live/FairRaces.asi", "licenses/Kerosene/Kerosene-LICENSE.txt", "live/vi_radio.toml"] {
            let part = PARTS.iter().find(|p| p.name == rel).expect("payload part");
            let bytes = std::fs::read(base.join(rel)).unwrap();
            assert_eq!(blake3::hash(&bytes).to_hex().as_str(), part.hash, "restored embedded bytes: {rel}");
        }
        for (rel, bytes) in runtime_before.iter().chain(changed_seeds_before.iter()) {
            assert_eq!(&std::fs::read(base.join(rel)).unwrap(), bytes, "preserved through missing-file restore: {rel}");
        }
        let files = files_under(&base);
        assert_eq!(files.len(), PARTS.len() + OBSERVED_RUNTIME_FILES.len(), "missing seed restored; no extra files: {files:?}");
        assert!(!files.iter().any(|f| f.contains(".preview-") || f.ends_with(".part")));
    }

    #[test]
    fn tampered_immutable_and_executable_payload_files_are_rejected_and_preserved() {
        let temp = tempfile::tempdir().unwrap();
        for (tag, rel, shorter) in [
            ("executable", "live/FairRaces.asi", true),
            ("host-dll", "live/ViceHook.dll", false),
            ("license", "licenses/Kerosene/Kerosene-LICENSE.txt", false),
            ("manifest", "manifest.txt", false),
        ] {
            let (base, fixtures) = valid_second_start(&temp, tag);
            let path = base.join(rel);
            let original = std::fs::read(&path).unwrap();
            let changed = if shorter {
                original[..original.len() / 2].to_vec()
            } else {
                let mut changed = original.clone();
                changed[0] ^= 0xff;
                changed
            };
            std::fs::write(&path, &changed).unwrap();
            let error = extract_package(&base, PARTS).expect_err("tampered immutable payload must be rejected");
            assert!(error.contains(&format!("differs from embedded preview payload: {rel}")), "{tag}: {error}");
            assert_eq!(std::fs::read(&path).unwrap(), changed, "{tag}: tampered file must be preserved, not repaired or deleted");
            for &allowed in OBSERVED_RUNTIME_FILES.iter().chain(OBSERVED_MUTABLE_SEEDS.iter()) {
                assert_eq!(std::fs::read(base.join(allowed)).unwrap(), fixtures[allowed], "{tag}: allowed fixture untouched: {allowed}");
            }
        }
    }

    #[test]
    fn second_start_rejects_executables_extra_entries_wrong_paths_and_oversized_mutable_files() {
        let temp = tempfile::tempdir().unwrap();
        let cases: Vec<(&str, Box<dyn Fn(&Path)>, &str)> = vec![
            (
                "extra-file",
                Box::new(|b: &Path| std::fs::write(b.join("live/unknown.txt"), b"extra").unwrap()),
                "unexpected file in optional preview package: live/unknown.txt",
            ),
            (
                "extra-dir",
                Box::new(|b: &Path| std::fs::create_dir(b.join("live/unexpected_dir")).unwrap()),
                "unexpected directory in optional preview package: live/unexpected_dir",
            ),
            (
                "dll-in-allowed-dir",
                Box::new(|b: &Path| std::fs::write(b.join("live/Kerosene/evil.dll"), b"mz").unwrap()),
                "unexpected file in optional preview package: live/Kerosene/evil.dll",
            ),
            (
                "asi-in-live",
                Box::new(|b: &Path| std::fs::write(b.join("live/evil.asi"), b"mz").unwrap()),
                "unexpected file in optional preview package: live/evil.asi",
            ),
            (
                "exe-in-allowed-dir",
                Box::new(|b: &Path| std::fs::write(b.join("live/Kerosene/evil.exe"), b"mz").unwrap()),
                "unexpected file in optional preview package: live/Kerosene/evil.exe",
            ),
            (
                "dll-in-root",
                Box::new(|b: &Path| std::fs::write(b.join("evil.dll"), b"mz").unwrap()),
                "unexpected file in optional preview package: evil.dll",
            ),
            (
                "allowed-basename-wrong-dir",
                Box::new(|b: &Path| std::fs::write(b.join("live/Kerosene/ViceConsole.log"), b"log").unwrap()),
                "unexpected file in optional preview package: live/Kerosene/ViceConsole.log",
            ),
            (
                "allowed-name-suffix",
                Box::new(|b: &Path| std::fs::write(b.join("live/Kerosene/state.ini.bak"), b"x").unwrap()),
                "unexpected file in optional preview package: live/Kerosene/state.ini.bak",
            ),
            (
                "allowed-basename-in-root",
                Box::new(|b: &Path| std::fs::write(b.join("state.ini"), b"x").unwrap()),
                "unexpected file in optional preview package: state.ini",
            ),
            (
                "runtime-path-as-dir",
                Box::new(|b: &Path| {
                    std::fs::remove_file(b.join("live/Kerosene/restore_point.ini")).unwrap();
                    std::fs::create_dir(b.join("live/Kerosene/restore_point.ini")).unwrap();
                }),
                "unexpected directory in optional preview package: live/Kerosene/restore_point.ini",
            ),
            (
                "seed-path-as-dir",
                Box::new(|b: &Path| {
                    std::fs::remove_file(b.join("live/vi_radio.toml")).unwrap();
                    std::fs::create_dir(b.join("live/vi_radio.toml")).unwrap();
                }),
                "unexpected directory in optional preview package: live/vi_radio.toml",
            ),
            (
                "runtime-too-large",
                Box::new(|b: &Path| {
                    let file = std::fs::OpenOptions::new().write(true).open(b.join("live/FairRaces.log")).unwrap();
                    file.set_len(MAX_MUTABLE_FILE_BYTES + 1).unwrap();
                }),
                "allowed runtime or seed file is too large: live/FairRaces.log",
            ),
            (
                "seed-too-large",
                Box::new(|b: &Path| {
                    let file = std::fs::OpenOptions::new().write(true).open(b.join("live/ViceHook.ini")).unwrap();
                    file.set_len(MAX_MUTABLE_FILE_BYTES + 1).unwrap();
                }),
                "allowed runtime or seed file is too large: live/ViceHook.ini",
            ),
        ];
        for (tag, setup, needle) in cases {
            let (base, _fixtures) = valid_second_start(&temp, tag);
            setup(&base);
            let error = extract_package(&base, PARTS).expect_err("strict second-start rejection expected");
            assert!(error.contains(needle), "{tag}: expected {needle:?}, got {error:?}");
        }
    }

    #[test]
    fn second_start_rejects_reparse_points_at_package_root_and_allowed_runtime_paths() {
        use std::os::windows::process::CommandExt;
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("outside");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("kept.txt"), b"outside untouched").unwrap();
        let junction = |link: &Path, to: &Path| {
            // `cmd` treats forward slashes as switches; pass native backslash paths.
            let link = link.to_string_lossy().replace('/', "\\");
            let to = to.to_string_lossy().replace('/', "\\");
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J", &link, &to])
                .creation_flags(0x0800_0000)
                .status()
                .unwrap();
            assert!(status.success(), "junction creation for test: {link}");
        };
        // Junction at an exact allowed runtime file path.
        let (base, _fixtures) = valid_second_start(&temp, "runtime-junction");
        let link = base.join("live/Kerosene/state.ini");
        std::fs::remove_file(&link).unwrap();
        junction(&link, &target);
        let error = extract_package(&base, PARTS).expect_err("junction at an allowed runtime path must be rejected");
        assert!(error.contains("reparse point: live/Kerosene/state.ini"), "{error}");
        assert_eq!(std::fs::read(target.join("kept.txt")).unwrap(), b"outside untouched");
        std::fs::remove_dir(&link).unwrap();
        // Junction as the package root itself.
        let root_link = temp.path().join("root-junction").join("mods/optional/kerosene");
        std::fs::create_dir_all(root_link.parent().unwrap()).unwrap();
        junction(&root_link, &target);
        let error = extract_package(&root_link, PARTS).expect_err("junction package root must be rejected");
        assert!(error.contains("optional preview package path is unsafe:") && error.contains("root-junction"), "{error}");
        std::fs::remove_dir(&root_link).unwrap();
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
