//! N6 optional plugin store staging, atomic publish and fail-closed recovery.
//!
//! Everything here lives under `<root>/mods/optional` only. No network, no
//! game-folder writes, no legacy Indica/Darner store reuse. A journal records
//! the transaction before the published directory is touched; an interrupted
//! or corrupt state is reported to the gate, which fails closed (no binary
//! reads and no loader calls) until recovery succeeds.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use darner_core::paths::Roots;

use crate::optional_mods::{
    MANIFEST_FILE, PluginManifest, optional_root, plugin_dir, render_manifest, safe_file_name, safe_plugin_id,
    sanitize_reason, sha256_hex, validate_manifest_shape,
};

const STAGING_DIR: &str = ".staging";
const BACKUP_DIR: &str = ".backup";
const JOURNAL_FILE: &str = ".journal";
const JOURNAL_TMP: &str = ".journal.tmp";

static NEXT_NONCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreHealth {
    Clean,
    Interrupted(String),
    Corrupt(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JournalState {
    Prepared,
    OldMoved,
    Installed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Journal {
    plugin: String,
    state: JournalState,
    staging: String,
    backup: String,
}

impl JournalState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::OldMoved => "old_moved",
            Self::Installed => "installed",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "prepared" => Some(Self::Prepared),
            "old_moved" => Some(Self::OldMoved),
            "installed" => Some(Self::Installed),
            _ => None,
        }
    }
}

fn journal_path(roots: &Roots) -> PathBuf {
    optional_root(roots).join(JOURNAL_FILE)
}

fn staging_dir(roots: &Roots, name: &str) -> PathBuf {
    optional_root(roots).join(STAGING_DIR).join(name)
}

fn backup_dir(roots: &Roots, name: &str) -> PathBuf {
    optional_root(roots).join(BACKUP_DIR).join(name)
}

fn parse_journal(text: &str) -> Result<Journal, String> {
    let mut plugin = None;
    let mut state = None;
    let mut staging = None;
    let mut backup = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err("invalid recovery journal line".to_owned());
        };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "plugin" => {
                if plugin.replace(v.to_owned()).is_some() {
                    return Err("duplicate plugin in recovery journal".to_owned());
                }
            }
            "state" => {
                let parsed = JournalState::parse(v).ok_or("unknown recovery journal state".to_owned())?;
                if state.replace(parsed).is_some() {
                    return Err("duplicate state in recovery journal".to_owned());
                }
            }
            "staging" => {
                if staging.replace(v.to_owned()).is_some() {
                    return Err("duplicate staging in recovery journal".to_owned());
                }
            }
            "backup" => {
                if backup.replace(v.to_owned()).is_some() {
                    return Err("duplicate backup in recovery journal".to_owned());
                }
            }
            _ => return Err("unknown key in recovery journal".to_owned()),
        }
    }
    let plugin = plugin.ok_or("missing plugin in recovery journal")?;
    let state = state.ok_or("missing state in recovery journal")?;
    let staging = staging.ok_or("missing staging in recovery journal")?;
    let backup = backup.ok_or("missing backup in recovery journal")?;
    if !safe_plugin_id(&plugin) || !safe_file_name(&staging) || !safe_file_name(&backup) {
        return Err("unsafe path in recovery journal".to_owned());
    }
    Ok(Journal { plugin, state, staging, backup })
}

fn render_journal(journal: &Journal) -> String {
    format!(
        "plugin = {}\nstate = {}\nstaging = {}\nbackup = {}\n",
        journal.plugin,
        journal.state.as_str(),
        journal.staging,
        journal.backup
    )
}

fn write_journal(roots: &Roots, journal: &Journal) -> io::Result<()> {
    let opt = optional_root(roots);
    fs::create_dir_all(&opt)?;
    let tmp = opt.join(JOURNAL_TMP);
    fs::write(&tmp, render_journal(journal))?;
    let final_path = opt.join(JOURNAL_FILE);
    if final_path.exists() {
        fs::remove_file(&final_path)?;
    }
    fs::rename(&tmp, &final_path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

fn remove_journal(roots: &Roots) -> io::Result<()> {
    match fs::remove_file(journal_path(roots)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn cleanup_empty_dirs(roots: &Roots) {
    let opt = optional_root(roots);
    for name in [STAGING_DIR, BACKUP_DIR] {
        let _ = fs::remove_dir(opt.join(name));
    }
}

fn dir_has_entries(path: &Path) -> bool {
    fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_some())
}

/// Fail-closed view of the optional store used by the gate before any read/load.
pub(crate) fn health(roots: &Roots) -> StoreHealth {
    let opt = optional_root(roots);
    if !opt.exists() {
        return StoreHealth::Clean;
    }
    let journal = opt.join(JOURNAL_FILE);
    if journal.exists() {
        let text = match fs::read_to_string(&journal) {
            Ok(text) => text,
            Err(_) => return StoreHealth::Corrupt("recovery journal is unreadable".to_owned()),
        };
        return match parse_journal(&text) {
            Ok(j) => StoreHealth::Interrupted(sanitize_reason(&format!(
                "interrupted optional plugin publish ({}) for {}",
                j.state.as_str(),
                j.plugin
            ))),
            Err(_) => StoreHealth::Corrupt("recovery journal is corrupt".to_owned()),
        };
    }
    if opt.join(JOURNAL_TMP).exists() {
        return StoreHealth::Corrupt("stale recovery journal temporary file".to_owned());
    }
    if dir_has_entries(&opt.join(STAGING_DIR)) {
        return StoreHealth::Interrupted("stale optional plugin staging directory".to_owned());
    }
    if dir_has_entries(&opt.join(BACKUP_DIR)) {
        return StoreHealth::Corrupt("orphan optional plugin backup without a journal".to_owned());
    }
    StoreHealth::Clean
}

fn validate_package(manifest: &PluginManifest, files: &BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    validate_manifest_shape(manifest)?;
    if files.len() != manifest.files.len() {
        return Err("package file set does not match manifest pins".to_owned());
    }
    for pin in &manifest.files {
        let Some(bytes) = files.get(&pin.name) else {
            return Err(format!("package is missing pinned file '{}'", pin.name));
        };
        if bytes.len() as u64 != pin.size {
            return Err(format!("package size mismatch for '{}'", pin.name));
        }
        if sha256_hex(bytes) != pin.sha256 {
            return Err(format!("package SHA-256 mismatch for '{}'", pin.name));
        }
    }
    if !files.contains_key(&manifest.entry) {
        return Err("package entry is not in the pinned files".to_owned());
    }
    Ok(())
}

/// Publish a synthetic/verified optional package under `<root>/mods/optional/<id>`
/// using stage -> verify -> atomic rename with journal/rollback.
pub fn publish_package(
    roots: &Roots,
    manifest: &PluginManifest,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<PathBuf, String> {
    publish_package_with(roots, manifest, files, None)
}

fn publish_package_with(
    roots: &Roots,
    manifest: &PluginManifest,
    files: &BTreeMap<String, Vec<u8>>,
    fail_at: Option<&str>,
) -> Result<PathBuf, String> {
    validate_package(manifest, files)?;
    match health(roots) {
        StoreHealth::Clean => {}
        other => return Err(format!("optional plugin store is not clean: {other:?}")),
    }
    let opt = optional_root(roots);
    fs::create_dir_all(&opt).map_err(|e| format!("cannot create optional store: {e}"))?;
    let published = plugin_dir(roots, &manifest.id)?;
    if published.exists() && !published.is_dir() {
        return Err("published optional plugin path is not a directory".to_owned());
    }
    let nonce = format!("{}-{}-{}", manifest.id, std::process::id(), NEXT_NONCE.fetch_add(1, Ordering::Relaxed));
    let staging_name = nonce.clone();
    let backup_name = nonce;
    let staging = staging_dir(roots, &staging_name);
    let backup = backup_dir(roots, &backup_name);
    let journal = Journal { plugin: manifest.id.clone(), state: JournalState::Prepared, staging: staging_name, backup: backup_name };

    write_journal(roots, &journal).map_err(|e| format!("cannot write recovery journal: {e}"))?;
    let result = (|| -> Result<PathBuf, String> {
        fs::create_dir_all(&staging).map_err(|e| format!("cannot create staging dir: {e}"))?;
        let manifest_text = render_manifest(manifest)?;
        fs::write(staging.join(MANIFEST_FILE), manifest_text.as_bytes()).map_err(|e| format!("cannot stage manifest: {e}"))?;
        let mut staged = BTreeMap::new();
        for pin in &manifest.files {
            let bytes = files.get(&pin.name).ok_or("missing file in package")?;
            fs::write(staging.join(&pin.name), bytes).map_err(|e| format!("cannot stage '{}': {e}", pin.name))?;
            staged.insert(pin.name.clone(), fs::read(staging.join(&pin.name)).map_err(|e| format!("cannot verify staged '{}': {e}", pin.name))?);
        }
        // Verify the staged copy before touching the published directory.
        for pin in &manifest.files {
            let bytes = staged.get(&pin.name).ok_or("missing staged file")?;
            if bytes.len() as u64 != pin.size || sha256_hex(bytes) != pin.sha256 {
                return Err(format!("staged verification failed for '{}'", pin.name));
            }
        }
        if fail_at == Some("after_stage") {
            return Err("simulated failure after staging".to_owned());
        }
        let had_old = published.exists();
        if had_old {
            fs::create_dir_all(backup.parent().expect("backup parent")) .map_err(|e| format!("cannot prepare backup parent: {e}"))?;
            fs::rename(&published, &backup).map_err(|e| format!("cannot move old version to backup: {e}"))?;
        }
        let restore_old = || {
            let _ = fs::remove_dir_all(&published);
            if had_old {
                let _ = fs::rename(&backup, &published);
            }
        };
        let old_moved = Journal { state: JournalState::OldMoved, ..journal.clone() };
        if let Err(e) = write_journal(roots, &old_moved) {
            restore_old();
            return Err(format!("cannot update recovery journal: {e}"));
        }
        if fail_at == Some("after_old_moved") {
            restore_old();
            return Err("simulated failure after moving old version".to_owned());
        }
        if let Err(e) = fs::rename(&staging, &published) {
            restore_old();
            return Err(format!("cannot publish staged plugin: {e}"));
        }
        if fail_at == Some("after_installed") {
            restore_old();
            return Err("simulated failure after installing new version".to_owned());
        }
        let installed = Journal { state: JournalState::Installed, ..journal.clone() };
        if let Err(e) = write_journal(roots, &installed) {
            restore_old();
            return Err(format!("cannot finish recovery journal: {e}"));
        }
        let _ = fs::remove_dir_all(&backup);
        remove_journal(roots).map_err(|e| format!("cannot remove recovery journal: {e}"))?;
        cleanup_empty_dirs(roots);
        Ok(published.clone())
    })();
    if result.is_err() {
        // If the journal still exists, keep it for fail-closed recovery; if the
        // closure rolled back cleanly and removed nothing, clean staging and rollback.
        if journal_path(roots).exists() {
            if let Ok(text) = fs::read_to_string(journal_path(roots)) {
                if let Ok(j) = parse_journal(&text) {
                    match j.state {
                        JournalState::Prepared | JournalState::Installed => {
                            let _ = fs::remove_dir_all(staging_dir(roots, &j.staging));
                            let _ = fs::remove_dir_all(backup_dir(roots, &j.backup));
                            let _ = remove_journal(roots);
                            cleanup_empty_dirs(roots);
                        }
                        JournalState::OldMoved => {
                            // The closure attempted rollback; verify and finish if restored.
                            if published.exists() {
                                let _ = fs::remove_dir_all(staging_dir(roots, &j.staging));
                                let _ = fs::remove_dir_all(backup_dir(roots, &j.backup));
                                let _ = remove_journal(roots);
                            }
                            cleanup_empty_dirs(roots);
                        }
                    }
                }
            }
        } else {
            let _ = fs::remove_dir_all(&staging);
            if published.exists() && backup.exists() {
                let _ = fs::remove_dir_all(&backup);
            }
            cleanup_empty_dirs(roots);
        }
    }
    result
}

/// Recover an interrupted optional store under the isolated root. Any corrupt
/// or ambiguous journal fails closed and leaves the journal for inspection.
pub fn recover_optional_store(roots: &Roots) -> Result<String, String> {
    let opt = optional_root(roots);
    if !opt.exists() {
        return Ok("clean: no optional plugin store".to_owned());
    }
    let journal_file = opt.join(JOURNAL_FILE);
    if !journal_file.exists() {
        if dir_has_entries(&opt.join(STAGING_DIR)) || dir_has_entries(&opt.join(BACKUP_DIR)) {
            return Err("fail-closed: orphan staging/backup without a recovery journal".to_owned());
        }
        cleanup_empty_dirs(roots);
        return Ok("clean: no recovery journal".to_owned());
    }
    let text = fs::read_to_string(&journal_file).map_err(|e| format!("fail-closed: unreadable recovery journal: {e}"))?;
    let journal = parse_journal(&text).map_err(|e| format!("fail-closed: corrupt recovery journal: {e}"))?;
    let published = plugin_dir(roots, &journal.plugin)?;
    let staging = staging_dir(roots, &journal.staging);
    let backup = backup_dir(roots, &journal.backup);
    let detail = match journal.state {
        JournalState::Prepared => {
            let _ = fs::remove_dir_all(&staging);
            let _ = fs::remove_dir_all(&backup);
            remove_journal(roots).map_err(|e| format!("fail-closed: cannot clear journal: {e}"))?;
            "rolled back unprepared staging"
        }
        JournalState::OldMoved => {
            if published.exists() {
                return Err("fail-closed: ambiguous old_moved journal with published directory present".to_owned());
            }
            if !backup.is_dir() {
                return Err("fail-closed: old_moved journal lacks backup directory".to_owned());
            }
            fs::rename(&backup, &published).map_err(|e| format!("fail-closed: cannot restore backup: {e}"))?;
            let _ = fs::remove_dir_all(&staging);
            remove_journal(roots).map_err(|e| format!("fail-closed: cannot clear journal: {e}"))?;
            "restored previous published version from backup"
        }
        JournalState::Installed => {
            if !published.is_dir() {
                return Err("fail-closed: installed journal lacks published directory".to_owned());
            }
            let _ = fs::remove_dir_all(&staging);
            let _ = fs::remove_dir_all(&backup);
            remove_journal(roots).map_err(|e| format!("fail-closed: cannot clear journal: {e}"))?;
            "completed installed publish cleanup"
        }
    };
    cleanup_empty_dirs(roots);
    match health(roots) {
        StoreHealth::Clean => Ok(format!("recovered: {detail}")),
        other => Err(format!("fail-closed: store remains {other:?} after recovery")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optional_mods::{MANIFEST_FORMAT, PluginFilePin, sha256_hex};
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_ID: AtomicU64 = AtomicU64::new(1);

    fn temp_roots(tag: &str) -> (PathBuf, Roots) {
        let base = std::env::temp_dir().join(format!(
            "indica-n6-recovery-{tag}-{}-{}",
            std::process::id(),
            TEST_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let roots = Roots::at(base.join("root")).unwrap();
        (base, roots)
    }

    fn proof() -> String {
        sha256_hex(b"synthetic-recovery-proof")
    }

    fn manifest(version: &str, files: &[(&str, &[u8])], entry: &str) -> PluginManifest {
        PluginManifest {
            format: MANIFEST_FORMAT.to_owned(),
            id: "kerosene".to_owned(),
            version: version.to_owned(),
            guest_build: crate::title::BUILD.to_owned(),
            proof: proof(),
            entry: entry.to_owned(),
            files: files
                .iter()
                .map(|(n, b)| PluginFilePin { name: (*n).to_owned(), size: b.len() as u64, sha256: sha256_hex(b) })
                .collect(),
        }
    }

    fn file_map(files: &[(&str, &[u8])]) -> BTreeMap<String, Vec<u8>> {
        files.iter().map(|(n, b)| ((*n).to_owned(), b.to_vec())).collect()
    }

    #[test]
    fn publish_verifies_and_writes_only_under_isolated_root() {
        let (base, roots) = temp_roots("publish");
        let outside = base.join("outside.txt");
        fs::write(&outside, b"outside-sentinel").unwrap();
        let files: &[(&str, &[u8])] = &[("helper.dll", b"helper"), ("plugin.asi", b"entry")];
        let m = manifest("1.0.0", files, "plugin.asi");
        let published = publish_package(&roots, &m, &file_map(files)).unwrap();
        assert_eq!(published, roots.mods_dir().join("optional").join("kerosene"));
        assert_eq!(fs::read(published.join("plugin.asi")).unwrap(), b"entry");
        assert_eq!(fs::read(published.join("helper.dll")).unwrap(), b"helper");
        assert!(published.join(MANIFEST_FILE).is_file());
        assert_eq!(health(&roots), StoreHealth::Clean);
        assert_eq!(fs::read(&outside).unwrap(), b"outside-sentinel");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn failed_publish_rolls_back_previous_published_version() {
        let (base, roots) = temp_roots("rollback");
        let v1: &[(&str, &[u8])] = &[("plugin.asi", b"version-one")];
        let v2: &[(&str, &[u8])] = &[("plugin.asi", b"version-two")];
        let m1 = manifest("1.0.0", v1, "plugin.asi");
        let m2 = manifest("2.0.0", v2, "plugin.asi");
        let published = publish_package(&roots, &m1, &file_map(v1)).unwrap();
        assert_eq!(fs::read(published.join("plugin.asi")).unwrap(), b"version-one");
        for fail in ["after_stage", "after_old_moved", "after_installed"] {
            let err = publish_package_with(&roots, &m2, &file_map(v2), Some(fail)).unwrap_err();
            assert!(err.contains("simulated"), "{err}");
            assert_eq!(fs::read(published.join("plugin.asi")).unwrap(), b"version-one", "rollback failed at {fail}");
            assert_eq!(health(&roots), StoreHealth::Clean, "health after fail {fail}");
        }
        // A valid v2 then publishes normally.
        publish_package(&roots, &m2, &file_map(v2)).unwrap();
        assert_eq!(fs::read(published.join("plugin.asi")).unwrap(), b"version-two");
        assert_eq!(health(&roots), StoreHealth::Clean);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn recover_handles_interrupted_states_and_corrupt_journal_fails_closed() {
        let (base, roots) = temp_roots("recover");
        let opt = optional_root(&roots);
        let published = plugin_dir(&roots, "kerosene").unwrap();
        let stale = staging_dir(&roots, "kerosene-stale");
        let backup = backup_dir(&roots, "kerosene-stale");

        // prepared: staging left, no published touched
        fs::create_dir_all(&stale).unwrap();
        fs::write(stale.join("x"), b"staged").unwrap();
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::Prepared, staging: "kerosene-stale".into(), backup: "kerosene-stale".into() }).unwrap();
        assert!(matches!(health(&roots), StoreHealth::Interrupted(_)));
        assert!(recover_optional_store(&roots).unwrap().contains("rolled back"));
        assert!(!stale.exists());
        assert_eq!(health(&roots), StoreHealth::Clean);

        // old_moved: old version sits only in backup, staging has new
        fs::create_dir_all(&published).unwrap();
        fs::write(published.join("plugin.asi"), b"old").unwrap();
        fs::create_dir_all(backup.parent().unwrap()).unwrap();
        fs::rename(&published, &backup).unwrap();
        fs::create_dir_all(&stale).unwrap();
        fs::write(stale.join("plugin.asi"), b"new").unwrap();
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::OldMoved, staging: "kerosene-stale".into(), backup: "kerosene-stale".into() }).unwrap();
        assert!(matches!(health(&roots), StoreHealth::Interrupted(_)));
        assert!(recover_optional_store(&roots).unwrap().contains("restored"));
        assert_eq!(fs::read(published.join("plugin.asi")).unwrap(), b"old");
        assert!(!stale.exists() && !backup.exists());
        assert_eq!(health(&roots), StoreHealth::Clean);

        // installed: new version published, backup old still there
        fs::create_dir_all(&published).unwrap();
        fs::write(published.join("plugin.asi"), b"new").unwrap();
        fs::create_dir_all(&backup).unwrap();
        fs::write(backup.join("plugin.asi"), b"old").unwrap();
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::Installed, staging: "kerosene-stale".into(), backup: "kerosene-stale".into() }).unwrap();
        assert!(recover_optional_store(&roots).unwrap().contains("completed"));
        assert_eq!(fs::read(published.join("plugin.asi")).unwrap(), b"new");
        assert!(!backup.exists());
        assert_eq!(health(&roots), StoreHealth::Clean);

        // corrupt journal fails closed and does not delete published data
        fs::write(opt.join(JOURNAL_FILE), b"plugin = ../evil\nstate = ???\n").unwrap();
        assert!(matches!(health(&roots), StoreHealth::Corrupt(_)));
        assert!(recover_optional_store(&roots).is_err());
        assert!(published.join("plugin.asi").is_file());
        assert!(matches!(health(&roots), StoreHealth::Corrupt(_)));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn corrupt_package_and_traversal_are_rejected_without_writes_outside_root() {
        let (base, roots) = temp_roots("badpkg");
        let outside = base.join("outside-sentinel.txt");
        fs::write(&outside, b"outside").unwrap();
        let files: &[(&str, &[u8])] = &[("plugin.asi", b"entry")];
        let m = manifest("1.0.0", files, "plugin.asi");
        // Tampered bytes fail stage validation, no published dir is created.
        let mut bad = file_map(files);
        bad.insert("plugin.asi".to_owned(), b"tampered".to_vec());
        assert!(publish_package(&roots, &m, &bad).is_err());
        assert!(!plugin_dir(&roots, "kerosene").unwrap().exists());
        // Path traversal names are rejected before writing.
        let mut evil = m.clone();
        evil.files[0].name = "../outside-sentinel.txt".to_owned();
        evil.entry = "../outside-sentinel.txt".to_owned();
        assert!(publish_package(&roots, &evil, &BTreeMap::new()).is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"outside");
        // Orphan staging without journal is fail-closed for recovery and health.
        fs::create_dir_all(staging_dir(&roots, "orphan")).unwrap();
        fs::write(staging_dir(&roots, "orphan").join("x"), b"x").unwrap();
        assert!(matches!(health(&roots), StoreHealth::Interrupted(_)));
        assert!(recover_optional_store(&roots).is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"outside");
        let _ = fs::remove_dir_all(&base);
    }
}
