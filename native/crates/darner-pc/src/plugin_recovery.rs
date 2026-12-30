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
    MANIFEST_FILE, PluginManifest, create_contained_parents, metadata_is_reparse, optional_root, plugin_dir,
    render_manifest, safe_file_name, safe_plugin_id, sanitize_reason, scan_and_match_tree, sha256_hex,
    validate_manifest_shape, verify_fs_contained,
};

const STAGING_DIR: &str = ".staging";
const BACKUP_DIR: &str = ".backup";
const JOURNAL_FILE: &str = ".journal";
const JOURNAL_TMP: &str = ".journal.tmp";
const MAX_STORE_WALK_ENTRIES: usize = 4096;
const MAX_STORE_WALK_DEPTH: usize = 16;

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
    // Atomic replace: either the previous journal or the new journal is visible
    // at `.journal`; a crash before the rename leaves only `.journal.tmp` beside
    // an intact previous journal (or tmp-only on the very first write), which
    // health() reports and recover_optional_store() cleans.
    fs::rename(&tmp, opt.join(JOURNAL_FILE)).inspect_err(|_| {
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

fn walk_store_entries(roots: &Roots, dir: &Path, depth: usize, seen: &mut usize) -> Result<(), String> {
    if depth > MAX_STORE_WALK_DEPTH {
        return Err("optional store tree exceeds maximum depth".to_owned());
    }
    let entries = fs::read_dir(dir).map_err(|_| "optional store directory could not be inspected".to_owned())?;
    for entry in entries {
        let entry = entry.map_err(|_| "optional store entry could not be read".to_owned())?;
        *seen += 1;
        if *seen > MAX_STORE_WALK_ENTRIES {
            return Err("optional store tree has too many entries".to_owned());
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| "optional store entry could not be inspected".to_owned())?;
        if metadata_is_reparse(&meta) {
            return Err("optional store contains a reparse point".to_owned());
        }
        verify_fs_contained(&path, roots.root()).map_err(|_| "optional store contains a reparse point".to_owned())?;
        if meta.is_dir() {
            walk_store_entries(roots, &path, depth + 1, seen)?;
        }
    }
    Ok(())
}

fn verify_store_entries(roots: &Roots, opt: &Path) -> Result<(), String> {
    match fs::symlink_metadata(opt) {
        Ok(meta) => {
            if metadata_is_reparse(&meta) {
                return Err("optional store contains a reparse point".to_owned());
            }
            if !meta.is_dir() {
                return Err("optional store path is not a directory".to_owned());
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err("optional store directory could not be inspected".to_owned()),
    }
    let mut seen = 0usize;
    walk_store_entries(roots, opt, 0, &mut seen)
}

fn real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| !metadata_is_reparse(&meta) && meta.is_dir())
}

/// Fail-closed view of the optional store used by the gate before any read/load.
pub(crate) fn health(roots: &Roots) -> StoreHealth {
    let opt = optional_root(roots);
    if verify_fs_contained(&opt, roots.root()).is_err() {
        return StoreHealth::Corrupt("optional store path contains a reparse point or escapes the isolated root".to_owned());
    }
    if let Err(reason) = verify_store_entries(roots, &opt) {
        return StoreHealth::Corrupt(reason);
    }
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
        return StoreHealth::Interrupted("stale recovery journal temporary file".to_owned());
    }
    if dir_has_entries(&opt.join(STAGING_DIR)) {
        return StoreHealth::Interrupted("stale optional plugin staging directory".to_owned());
    }
    if dir_has_entries(&opt.join(BACKUP_DIR)) {
        return StoreHealth::Corrupt("orphan optional plugin backup without a journal".to_owned());
    }
    StoreHealth::Clean
}

pub(crate) fn validate_package(manifest: &PluginManifest, files: &BTreeMap<String, Vec<u8>>) -> Result<(), String> {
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
pub(crate) fn publish_package(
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
    verify_fs_contained(&opt, roots.root()).map_err(|why| format!("optional store path is unsafe: {why}"))?;
    fs::create_dir_all(&opt).map_err(|e| format!("cannot create optional store: {e}"))?;
    let published = plugin_dir(roots, &manifest.id)?;
    match fs::symlink_metadata(&published) {
        Ok(meta) if metadata_is_reparse(&meta) || !meta.is_dir() => {
            return Err("published optional plugin path is not a plain directory".to_owned());
        }
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err("published optional plugin path could not be inspected".to_owned()),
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
        verify_fs_contained(&staging, roots.root()).map_err(|why| format!("unsafe staging directory: {why}"))?;
        let manifest_text = render_manifest(manifest)?;
        fs::write(staging.join(MANIFEST_FILE), manifest_text.as_bytes()).map_err(|e| format!("cannot stage manifest: {e}"))?;
        let mut staged = BTreeMap::new();
        for pin in &manifest.files {
            let bytes = files.get(&pin.name).ok_or("missing file in package")?;
            let destination = create_contained_parents(&staging, &pin.name)?;
            fs::write(&destination, bytes).map_err(|e| format!("cannot stage '{}': {e}", pin.name))?;
            staged.insert(
                pin.name.clone(),
                fs::read(&destination).map_err(|e| format!("cannot verify staged '{}': {e}", pin.name))?,
            );
        }
        // Verify the staged copy and exact nested tree before touching the published directory.
        for pin in &manifest.files {
            let bytes = staged.get(&pin.name).ok_or("missing staged file")?;
            if bytes.len() as u64 != pin.size || sha256_hex(bytes) != pin.sha256 {
                return Err(format!("staged verification failed for '{}'", pin.name));
            }
        }
        scan_and_match_tree(&staging, manifest, true).map_err(|why| format!("staged tree verification failed: {why}"))?;
        if fail_at == Some("after_stage") {
            return Err("simulated failure after staging".to_owned());
        }
        let had_old = match fs::symlink_metadata(&published) {
            Ok(meta) => {
                if metadata_is_reparse(&meta) || !meta.is_dir() {
                    return Err("published optional plugin path is not a plain directory".to_owned());
                }
                true
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(_) => return Err("published optional plugin path could not be inspected".to_owned()),
        };
        if had_old {
            fs::create_dir_all(backup.parent().expect("backup parent")).map_err(|e| format!("cannot prepare backup parent: {e}"))?;
            // Crash after this rename (before the OldMoved journal write) leaves
            // journal=prepared + backup=old; recover_optional_store's Prepared
            // branch restores the backup instead of deleting it.
            fs::rename(&published, &backup).map_err(|e| format!("cannot move old version to backup: {e}"))?;
        }
        let old_moved = Journal { state: JournalState::OldMoved, ..journal.clone() };
        write_journal(roots, &old_moved).map_err(|e| format!("cannot update recovery journal: {e}"))?;
        if fail_at == Some("after_old_moved") {
            return Err("simulated failure after moving old version".to_owned());
        }
        // Crash after this rename (before the Installed journal write) leaves
        // journal=old_moved + published (+ backup when there was an old version);
        // recover_optional_store's OldMoved branch rolls back to backup when
        // present and rolls forward/keeps the first installed copy otherwise.
        fs::rename(&staging, &published).map_err(|e| format!("cannot publish staged plugin: {e}"))?;
        if fail_at == Some("after_installed") {
            return Err("simulated failure after installing new version".to_owned());
        }
        let installed = Journal { state: JournalState::Installed, ..journal.clone() };
        write_journal(roots, &installed).map_err(|e| format!("cannot finish recovery journal: {e}"))?;
        let _ = fs::remove_dir_all(&backup);
        remove_journal(roots).map_err(|e| format!("cannot remove recovery journal: {e}"))?;
        cleanup_empty_dirs(roots);
        Ok(published.clone())
    })();
    if result.is_err() {
        // Deterministic synchronous rollback/cleanup through the same recovery
        // state machine used after a crash; if recovery itself fails, the journal
        // stays in place and the gate remains fail-closed.
        if let Err(why) = recover_optional_store(roots) {
            tracing::warn!("optional plugin publish cleanup failed closed: {why}");
        }
    }
    result
}

/// Recover an interrupted optional store under the isolated root. The recovery
/// is idempotent at every crash leg: a Prepared journal with a backup restores
/// the previous version; OldMoved rolls back to backup when present and keeps a
/// first-install copy with no backup; Installed keeps the published copy and
/// clears backups. Corrupt/ambiguous journals fail closed and are left intact.
/// A tmp-only journal is reported by health() and cleaned here consistently.
pub fn recover_optional_store(roots: &Roots) -> Result<String, String> {
    let opt = optional_root(roots);
    verify_fs_contained(&opt, roots.root()).map_err(|why| format!("fail-closed: unsafe optional store path: {why}"))?;
    verify_store_entries(roots, &opt).map_err(|why| format!("fail-closed: {why}"))?;
    if !opt.exists() {
        return Ok("clean: no optional plugin store".to_owned());
    }
    let journal_file = opt.join(JOURNAL_FILE);
    let tmp_file = opt.join(JOURNAL_TMP);
    if !journal_file.exists() {
        let had_tmp = tmp_file.exists();
        if had_tmp {
            fs::remove_file(&tmp_file).map_err(|e| format!("fail-closed: cannot clear stale journal temporary file: {e}"))?;
        }
        if dir_has_entries(&opt.join(STAGING_DIR)) || dir_has_entries(&opt.join(BACKUP_DIR)) {
            return Err("fail-closed: orphan staging/backup without a recovery journal".to_owned());
        }
        cleanup_empty_dirs(roots);
        return match health(roots) {
            StoreHealth::Clean if had_tmp => Ok("recovered: cleaned stale recovery journal temporary file".to_owned()),
            StoreHealth::Clean => Ok("clean: no recovery journal".to_owned()),
            other => Err(format!("fail-closed: store remains {other:?} after cleaning journal temporary file")),
        };
    }
    let text = fs::read_to_string(&journal_file).map_err(|e| format!("fail-closed: unreadable recovery journal: {e}"))?;
    let journal = parse_journal(&text).map_err(|e| format!("fail-closed: corrupt recovery journal: {e}"))?;
    let published = plugin_dir(roots, &journal.plugin)?;
    let staging = staging_dir(roots, &journal.staging);
    let backup = backup_dir(roots, &journal.backup);
    let detail = match journal.state {
        JournalState::Prepared => {
            if fs::symlink_metadata(&backup).is_ok() {
                if !real_dir(&backup) {
                    return Err("fail-closed: prepared journal backup is not a plain directory".to_owned());
                }
                if fs::symlink_metadata(&published).is_ok() {
                    return Err("fail-closed: ambiguous prepared journal with published and backup present".to_owned());
                }
                fs::rename(&backup, &published).map_err(|e| format!("fail-closed: cannot restore prepared backup: {e}"))?;
                let _ = fs::remove_dir_all(&staging);
                "restored previous published version from backup after prepared crash"
            } else {
                let _ = fs::remove_dir_all(&staging);
                "rolled back unprepared staging"
            }
        }
        JournalState::OldMoved => {
            if fs::symlink_metadata(&backup).is_ok() {
                if !real_dir(&backup) {
                    return Err("fail-closed: old_moved journal backup is not a plain directory".to_owned());
                }
                if fs::symlink_metadata(&published).is_ok() {
                    if !real_dir(&published) {
                        return Err("fail-closed: uncommitted published path is not a plain directory".to_owned());
                    }
                    fs::remove_dir_all(&published).map_err(|e| format!("fail-closed: cannot remove uncommitted published copy: {e}"))?;
                }
                fs::rename(&backup, &published).map_err(|e| format!("fail-closed: cannot restore backup: {e}"))?;
                let _ = fs::remove_dir_all(&staging);
                "restored previous published version from backup"
            } else if fs::symlink_metadata(&published).is_ok() {
                if !real_dir(&published) {
                    return Err("fail-closed: published path is not a plain directory".to_owned());
                }
                // First install: no previous version exists, so keeping the
                // published copy (roll forward) is idempotent even if recovery
                // itself is interrupted after the restore/decision.
                let _ = fs::remove_dir_all(&staging);
                "kept published first install (no backup)"
            } else {
                let _ = fs::remove_dir_all(&staging);
                "cleaned interrupted first install (nothing published)"
            }
        }
        JournalState::Installed => {
            if !real_dir(&published) {
                return Err("fail-closed: installed journal lacks published directory".to_owned());
            }
            let _ = fs::remove_dir_all(&staging);
            let _ = fs::remove_dir_all(&backup);
            "completed installed publish cleanup"
        }
    };
    if tmp_file.exists() {
        fs::remove_file(&tmp_file).map_err(|e| format!("fail-closed: cannot clear stale journal temporary file: {e}"))?;
    }
    remove_journal(roots).map_err(|e| format!("fail-closed: cannot clear journal: {e}"))?;
    cleanup_empty_dirs(roots);
    match health(roots) {
        StoreHealth::Clean => Ok(format!("recovered: {detail}")),
        other => Err(format!("fail-closed: store remains {other:?} after recovery")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optional_mods::{MANIFEST_FORMAT, MANIFEST_FORMAT_V2, PluginFilePin, sha256_hex};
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

    fn manifest_v2(version: &str, files: &[(&str, &[u8])], entry: &str) -> PluginManifest {
        let mut m = manifest(version, files, entry);
        m.format = MANIFEST_FORMAT_V2.to_owned();
        m
    }

    fn file_map(files: &[(&str, &[u8])]) -> BTreeMap<String, Vec<u8>> {
        files.iter().map(|(n, b)| ((*n).to_owned(), b.to_vec())).collect()
    }

    fn snapshot_tree(path: &Path) -> BTreeMap<String, Vec<u8>> {
        fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
            let mut entries: Vec<_> = fs::read_dir(dir).unwrap().flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
                let p = entry.path();
                let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
                if entry.file_type().unwrap().is_dir() {
                    out.insert(format!("{rel}/"), Vec::new());
                    walk(base, &p, out);
                } else {
                    out.insert(rel, fs::read(&p).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        if path.exists() {
            walk(path, path, &mut out);
        }
        out
    }

    fn write_tree(root: &Path, files: &[(&str, &[u8])]) {
        fs::create_dir_all(root).unwrap();
        for (name, bytes) in files {
            let path = root.join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(path, bytes).unwrap();
        }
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

    #[test]
    fn crash_legs_recover_without_data_loss_or_dead_ends() {
        let (base, roots) = temp_roots("crash-legs");
        let opt = optional_root(&roots);
        let published = plugin_dir(&roots, "kerosene").unwrap();

        // Leg 1: crash after published->backup rename but before OldMoved journal:
        // journal=prepared + backup holds the only previous version. Recovery must
        // restore it, never delete it.
        fs::create_dir_all(backup_dir(&roots, "b1")).unwrap();
        fs::write(backup_dir(&roots, "b1").join("plugin.asi"), b"old-prepared").unwrap();
        fs::create_dir_all(staging_dir(&roots, "s1")).unwrap();
        fs::write(staging_dir(&roots, "s1").join("plugin.asi"), b"new-prepared").unwrap();
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::Prepared, staging: "s1".into(), backup: "b1".into() }).unwrap();
        assert!(matches!(health(&roots), StoreHealth::Interrupted(_)));
        assert!(recover_optional_store(&roots).unwrap().contains("restored previous published version from backup after prepared crash"));
        assert_eq!(fs::read(published.join("plugin.asi")).unwrap(), b"old-prepared");
        assert!(!staging_dir(&roots, "s1").exists() && !backup_dir(&roots, "b1").exists());
        assert_eq!(health(&roots), StoreHealth::Clean);

        // Leg 2: crash after staging->published rename but before Installed journal:
        // journal=old_moved + published(new) + backup(old). Recovery rolls back to old.
        fs::create_dir_all(backup_dir(&roots, "b2")).unwrap();
        fs::write(backup_dir(&roots, "b2").join("plugin.asi"), b"old-two").unwrap();
        fs::write(published.join("plugin.asi"), b"new-two").unwrap();
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::OldMoved, staging: "s2".into(), backup: "b2".into() }).unwrap();
        assert!(matches!(health(&roots), StoreHealth::Interrupted(_)));
        assert!(recover_optional_store(&roots).unwrap().contains("restored previous published version from backup"));
        assert_eq!(fs::read(published.join("plugin.asi")).unwrap(), b"old-two");
        assert!(!backup_dir(&roots, "b2").exists());
        assert_eq!(health(&roots), StoreHealth::Clean);

        // Leg 3: first install crashed after staging->published with no previous
        // version and no backup (roll forward idempotently; keep installed copy).
        fs::write(published.join("plugin.asi"), b"first-installed").unwrap();
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::OldMoved, staging: "s3".into(), backup: "b3".into() }).unwrap();
        assert!(matches!(health(&roots), StoreHealth::Interrupted(_)));
        assert!(recover_optional_store(&roots).unwrap().contains("kept published first install"));
        assert_eq!(fs::read(published.join("plugin.asi")).unwrap(), b"first-installed");
        assert_eq!(health(&roots), StoreHealth::Clean);

        // Leg 4: first install crashed before staging->published: journal=old_moved,
        // no backup, no published, staging still present. Recovery cleans to empty.
        fs::remove_dir_all(&published).unwrap();
        fs::create_dir_all(staging_dir(&roots, "s4")).unwrap();
        fs::write(staging_dir(&roots, "s4").join("plugin.asi"), b"first-staged").unwrap();
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::OldMoved, staging: "s4".into(), backup: "b4".into() }).unwrap();
        assert!(matches!(health(&roots), StoreHealth::Interrupted(_)));
        assert!(recover_optional_store(&roots).unwrap().contains("cleaned interrupted first install"));
        assert!(!published.exists() && !staging_dir(&roots, "s4").exists());
        assert_eq!(health(&roots), StoreHealth::Clean);

        // Leg 5: journal.tmp-only (crash during first journal write): health reports
        // it and recovery cleans it to Clean (health/recovery agree).
        fs::write(opt.join(JOURNAL_TMP), b"partial journal").unwrap();
        assert!(matches!(health(&roots), StoreHealth::Interrupted(_)));
        assert!(recover_optional_store(&roots).unwrap().contains("cleaned stale recovery journal temporary file"));
        assert!(!opt.join(JOURNAL_TMP).exists());
        assert_eq!(health(&roots), StoreHealth::Clean);

        // Leg 6: stale tmp beside a valid Prepared journal: recovery processes the
        // journal and clears both tmp and journal; atomic replace leaves no tmp.
        fs::write(opt.join(JOURNAL_TMP), b"stale tmp").unwrap();
        fs::create_dir_all(staging_dir(&roots, "s6")).unwrap();
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::Prepared, staging: "s6".into(), backup: "b6".into() }).unwrap();
        assert!(!opt.join(JOURNAL_TMP).exists());
        fs::write(opt.join(JOURNAL_TMP), b"stale tmp again").unwrap();
        assert!(matches!(health(&roots), StoreHealth::Interrupted(_)));
        assert!(recover_optional_store(&roots).unwrap().contains("rolled back unprepared staging"));
        assert!(!opt.join(JOURNAL_TMP).exists() && !journal_path(&roots).exists());
        assert_eq!(health(&roots), StoreHealth::Clean);

        // Atomic journal replace keeps the latest state readable with no tmp left.
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::Prepared, staging: "s7".into(), backup: "b7".into() }).unwrap();
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::Installed, staging: "s7".into(), backup: "b7".into() }).unwrap();
        assert!(!opt.join(JOURNAL_TMP).exists());
        assert!(fs::read_to_string(journal_path(&roots)).unwrap().contains("state = installed"));
        remove_journal(&roots).unwrap();
        cleanup_empty_dirs(&roots);
        assert_eq!(health(&roots), StoreHealth::Clean);
        let _ = fs::remove_dir_all(&base);
    }

    // ---- Nested v2 package recovery/publish tests (synthetic temp dirs only) ----

    #[test]
    fn nested_publish_verifies_writes_and_publishes_exact_tree() {
        let (base, roots) = temp_roots("nested-publish");
        let outside = base.join("outside.txt");
        fs::write(&outside, b"outside-sentinel").unwrap();
        let files: &[(&str, &[u8])] = &[
            ("ViceHook.dll", b"adapter"),
            ("ViceHook.ini", b"seed"),
            ("Kerosene/settings.ini", b"settings"),
            ("Kerosene/locales/en.ini", b"locale"),
            ("Kerosene/themes/sub/indica.ini", b"theme"),
        ];
        let m = manifest_v2("1.0.0", files, "ViceHook.dll");
        let published = publish_package(&roots, &m, &file_map(files)).unwrap();
        assert_eq!(published, roots.mods_dir().join("optional").join("kerosene"));
        for (name, bytes) in files {
            assert_eq!(fs::read(published.join(name)).unwrap(), *bytes, "nested {name}");
        }
        assert!(published.join(MANIFEST_FILE).is_file());
        assert!(scan_and_match_tree(&published, &m, true).is_ok());
        assert_eq!(health(&roots), StoreHealth::Clean);
        let opt = optional_root(&roots);
        assert!(!opt.join(".journal").exists() && !opt.join(".journal.tmp").exists());
        assert!(!opt.join(".staging").exists() && !opt.join(".backup").exists());
        assert_eq!(fs::read(&outside).unwrap(), b"outside-sentinel");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn nested_failed_publish_rolls_back_previous_nested_tree() {
        let (base, roots) = temp_roots("nested-rollback");
        let outside = base.join("outside.txt");
        fs::write(&outside, b"outside-sentinel").unwrap();
        let v1: &[(&str, &[u8])] = &[
            ("entry.bin", b"entry-v1"),
            ("Kerosene/a.ini", b"a-v1"),
            ("Kerosene/sub/b.ini", b"b-v1"),
        ];
        let v2: &[(&str, &[u8])] = &[
            ("entry.bin", b"entry-v2"),
            ("Kerosene/a.ini", b"a-v2"),
            ("Kerosene/new/c.ini", b"c-v2"),
        ];
        let m1 = manifest_v2("1.0.0", v1, "entry.bin");
        let m2 = manifest_v2("2.0.0", v2, "entry.bin");
        let published = publish_package(&roots, &m1, &file_map(v1)).unwrap();
        let before = snapshot_tree(&published);
        assert!(before.contains_key("Kerosene/sub/b.ini"));
        for fail in ["after_stage", "after_old_moved", "after_installed"] {
            let err = publish_package_with(&roots, &m2, &file_map(v2), Some(fail)).unwrap_err();
            assert!(err.contains("simulated"), "{err}");
            assert_eq!(snapshot_tree(&published), before, "nested rollback failed at {fail}");
            assert_eq!(health(&roots), StoreHealth::Clean, "health after fail {fail}");
            let opt = optional_root(&roots);
            assert!(!opt.join(".staging").exists() && !opt.join(".backup").exists() && !opt.join(".journal").exists());
        }
        publish_package(&roots, &m2, &file_map(v2)).unwrap();
        for (name, bytes) in v2 {
            assert_eq!(fs::read(published.join(name)).unwrap(), *bytes, "upgraded {name}");
        }
        assert!(!published.join("Kerosene/sub/b.ini").exists(), "old nested file remained after upgrade");
        assert!(scan_and_match_tree(&published, &m2, true).is_ok());
        assert_eq!(health(&roots), StoreHealth::Clean);
        assert_eq!(fs::read(&outside).unwrap(), b"outside-sentinel");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn nested_crash_recovery_legs_restore_or_complete_nested_trees() {
        let (base, roots) = temp_roots("nested-crash-legs");
        let opt = optional_root(&roots);
        let published = plugin_dir(&roots, "kerosene").unwrap();
        let old: &[(&str, &[u8])] = &[("entry.bin", b"old-entry"), ("Kerosene/a.ini", b"old-a")];
        let new: &[(&str, &[u8])] = &[("entry.bin", b"new-entry"), ("Kerosene/new/b.ini", b"new-b")];

        // Prepared crash after old published moved to backup: restore nested backup, drop nested staging.
        write_tree(&backup_dir(&roots, "b1"), old);
        write_tree(&staging_dir(&roots, "s1"), new);
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::Prepared, staging: "s1".into(), backup: "b1".into() }).unwrap();
        assert!(matches!(health(&roots), StoreHealth::Interrupted(_)));
        assert!(recover_optional_store(&roots).unwrap().contains("restored previous published version from backup after prepared crash"));
        assert_eq!(fs::read(published.join("Kerosene/a.ini")).unwrap(), b"old-a");
        assert!(!published.join("Kerosene/new/b.ini").exists());
        assert!(!staging_dir(&roots, "s1").exists() && !backup_dir(&roots, "b1").exists());
        assert_eq!(health(&roots), StoreHealth::Clean);

        // OldMoved with nested backup and nested published new: roll back to old nested tree.
        fs::remove_dir_all(&published).unwrap();
        write_tree(&backup_dir(&roots, "b2"), old);
        write_tree(&published, new);
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::OldMoved, staging: "s2".into(), backup: "b2".into() }).unwrap();
        assert!(matches!(health(&roots), StoreHealth::Interrupted(_)));
        assert!(recover_optional_store(&roots).unwrap().contains("restored previous published version from backup"));
        assert_eq!(fs::read(published.join("Kerosene/a.ini")).unwrap(), b"old-a");
        assert!(!published.join("Kerosene/new/b.ini").exists());
        assert!(!backup_dir(&roots, "b2").exists());
        assert_eq!(health(&roots), StoreHealth::Clean);

        // OldMoved first install with no backup: keep nested published new copy.
        fs::remove_dir_all(&published).unwrap();
        write_tree(&published, new);
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::OldMoved, staging: "s3".into(), backup: "b3".into() }).unwrap();
        assert!(matches!(health(&roots), StoreHealth::Interrupted(_)));
        assert!(recover_optional_store(&roots).unwrap().contains("kept published first install"));
        assert_eq!(fs::read(published.join("Kerosene/new/b.ini")).unwrap(), b"new-b");
        assert_eq!(health(&roots), StoreHealth::Clean);

        // OldMoved first install before publish: clean nested staging, nothing published.
        fs::remove_dir_all(&published).unwrap();
        write_tree(&staging_dir(&roots, "s4"), new);
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::OldMoved, staging: "s4".into(), backup: "b4".into() }).unwrap();
        assert!(matches!(health(&roots), StoreHealth::Interrupted(_)));
        assert!(recover_optional_store(&roots).unwrap().contains("cleaned interrupted first install"));
        assert!(!published.exists() && !staging_dir(&roots, "s4").exists());
        assert_eq!(health(&roots), StoreHealth::Clean);

        // Installed: keep nested published new copy and remove nested backup/staging.
        write_tree(&published, new);
        write_tree(&backup_dir(&roots, "b5"), old);
        write_tree(&staging_dir(&roots, "s5"), old);
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::Installed, staging: "s5".into(), backup: "b5".into() }).unwrap();
        assert!(matches!(health(&roots), StoreHealth::Interrupted(_)));
        assert!(recover_optional_store(&roots).unwrap().contains("completed installed publish cleanup"));
        assert_eq!(fs::read(published.join("Kerosene/new/b.ini")).unwrap(), b"new-b");
        assert!(!backup_dir(&roots, "b5").exists() && !staging_dir(&roots, "s5").exists());
        assert_eq!(health(&roots), StoreHealth::Clean);

        // Corrupt journal fails closed and leaves nested published data untouched.
        fs::write(opt.join(JOURNAL_FILE), b"plugin = ../evil\nstate = ???\n").unwrap();
        assert!(matches!(health(&roots), StoreHealth::Corrupt(_)));
        assert!(recover_optional_store(&roots).is_err());
        assert_eq!(fs::read(published.join("Kerosene/new/b.ini")).unwrap(), b"new-b");
        fs::remove_file(opt.join(JOURNAL_FILE)).unwrap();
        assert_eq!(health(&roots), StoreHealth::Clean);

        // Stale journal tmp cleans up with nested published data intact.
        fs::write(opt.join(JOURNAL_TMP), b"partial").unwrap();
        assert!(matches!(health(&roots), StoreHealth::Interrupted(_)));
        assert!(recover_optional_store(&roots).unwrap().contains("cleaned stale recovery journal temporary file"));
        assert_eq!(fs::read(published.join("Kerosene/new/b.ini")).unwrap(), b"new-b");
        assert_eq!(health(&roots), StoreHealth::Clean);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn nested_validate_and_publish_reject_extra_missing_wrong_pins_and_unsafe_paths() {
        let (base, roots) = temp_roots("nested-badpkg");
        let outside = base.join("outside-sentinel.txt");
        fs::write(&outside, b"outside").unwrap();
        let files: &[(&str, &[u8])] = &[("entry.bin", b"entry"), ("Kerosene/a.ini", b"a")];
        let m = manifest_v2("1.0.0", files, "entry.bin");
        let map = file_map(files);
        assert!(validate_package(&m, &map).is_ok());
        let mut extra = map.clone();
        extra.insert("Kerosene/extra.ini".into(), b"extra".to_vec());
        assert!(validate_package(&m, &extra).unwrap_err().contains("file set"));
        let mut missing = map.clone();
        missing.remove("Kerosene/a.ini");
        assert!(validate_package(&m, &missing).is_err());
        let mut wrong_hash = map.clone();
        wrong_hash.insert("Kerosene/a.ini".into(), b"X".to_vec());
        assert!(validate_package(&m, &wrong_hash).unwrap_err().contains("SHA-256 mismatch"));
        let mut wrong_size = map.clone();
        wrong_size.insert("Kerosene/a.ini".into(), b"longer".to_vec());
        assert!(validate_package(&m, &wrong_size).unwrap_err().contains("size mismatch"));

        for bad_name in ["../outside-sentinel.txt", "Kerosene/../outside-sentinel.txt", "/abs.ini", "C:/abs.ini", "Kerosene/a:b.ini"] {
            let mut evil = m.clone();
            evil.files[1].name = bad_name.to_owned();
            assert!(publish_package(&roots, &evil, &BTreeMap::new()).is_err(), "accepted unsafe nested name {bad_name:?}");
            assert!(!plugin_dir(&roots, "kerosene").unwrap().exists());
            assert_eq!(fs::read(&outside).unwrap(), b"outside");
        }
        let mut reserved = m.clone();
        reserved.files.push(PluginFilePin { name: MANIFEST_FILE.to_owned(), size: 1, sha256: sha256_hex(b"x") });
        assert!(publish_package(&roots, &reserved, &map).is_err());
        assert!(!plugin_dir(&roots, "kerosene").unwrap().exists());
        assert_eq!(fs::read(&outside).unwrap(), b"outside");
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

    #[cfg(windows)]
    #[test]
    fn nested_junction_in_store_tree_fails_closed_and_preserves_data() {
        let (base, roots) = temp_roots("nested-junction-store");
        let files: &[(&str, &[u8])] = &[("entry.bin", b"entry"), ("Kerosene/a.ini", b"a")];
        let m = manifest_v2("1.0.0", files, "entry.bin");
        let published = publish_package(&roots, &m, &file_map(files)).unwrap();
        let outside = base.join("outside-dir");
        write_tree(&outside, &[("secret.txt", b"outside-sentinel")]);
        let link = published.join("Kerosene").join("link");
        if !try_junction(&link, &outside) {
            let _ = fs::remove_dir_all(&base);
            panic!("could not create nested store junction (mklink /J failed)");
        }
        assert!(matches!(health(&roots), StoreHealth::Corrupt(_)));
        assert!(recover_optional_store(&roots).is_err());
        assert_eq!(fs::read(published.join("Kerosene/a.ini")).unwrap(), b"a");
        assert_eq!(fs::read(outside.join("secret.txt")).unwrap(), b"outside-sentinel");
        let _ = fs::remove_dir(&link);
        assert_eq!(health(&roots), StoreHealth::Clean);

        // A nested junction in recovery staging also fails closed before deletion.
        let opt = optional_root(&roots);
        let staging = staging_dir(&roots, "jstage");
        fs::create_dir_all(staging.join("Kerosene")).unwrap();
        let staging_link = staging.join("Kerosene").join("link");
        if !try_junction(&staging_link, &outside) {
            let _ = fs::remove_dir_all(&base);
            panic!("could not create nested staging junction (mklink /J failed)");
        }
        write_journal(&roots, &Journal { plugin: "kerosene".into(), state: JournalState::Prepared, staging: "jstage".into(), backup: "jbak".into() }).unwrap();
        assert!(matches!(health(&roots), StoreHealth::Corrupt(_)));
        assert!(recover_optional_store(&roots).is_err());
        assert!(staging_link.exists(), "staging junction was deleted despite fail-closed");
        assert_eq!(fs::read(outside.join("secret.txt")).unwrap(), b"outside-sentinel");
        let _ = fs::remove_dir(&staging_link);
        fs::remove_dir_all(&staging).unwrap();
        fs::remove_file(opt.join(JOURNAL_FILE)).unwrap();
        assert_eq!(health(&roots), StoreHealth::Clean);
        let _ = fs::remove_dir_all(&base);
    }
}
