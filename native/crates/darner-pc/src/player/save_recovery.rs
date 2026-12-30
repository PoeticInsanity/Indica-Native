//! N4 save/data integrity: transactional manifests, automatic session backups and profile recovery.
//!
//! Every operation takes explicit directories (a profile's save data folder and its backup store);
//! nothing here resolves personal, game, product or legacy paths. The production hooks in
//! `player::begins` and `system::ending` pass the isolated profile data folder selected by the
//! existing profile/save layout, and the backup store is `<profile data>\save-backups`.
//!
//! A save is `saves` and `storage` under a profile's data folder (`player::save_share::PARTS`).
//! The game's settings containers (`SettingsProfileSettings*`) are excluded from snapshots and
//! preserved across restore; other data in the folder is never touched. A backup is a directory
//! with `manifest` (SHA-256, sizes and paths of every backed-up file) and `data/`; it is staged
//! under `.staging-*`, fsynced and renamed into place. Restore verifies the whole backup, keeps a
//! pre-restore backup, stages a replacement, writes a journal before swapping save parts, rolls
//! back on failure and lets the next start recover an interrupted apply. An active-session marker
//! in `.save-recovery/active` fails restores closed.
//!
//! Gap: a portable profile bundle export/import is not implemented here; native per-profile
//! backup/restore and the existing `save_share` zip export/import cover native saves.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::profiles;

/// The folders of a profile's data that make a save (same layout as `save_share::PARTS`).
pub const PARTS: [&str; 2] = ["saves", "storage"];
/// Automatic (unpinned) backups kept by retention.
pub const AUTO_KEEP: usize = 5;
/// Backup store inside a profile's data folder.
pub const BACKUP_DIR: &str = "save-backups";

const SETTINGS: &str = "SettingsProfileSettings";
const MANIFEST: &str = "manifest";
const DATA: &str = "data";
const STATE_DIR: &str = ".save-recovery";
const ACTIVE: &str = "active";
const JOURNAL: &str = "journal";
const MANIFEST_FORMAT: &str = "indica-save-backup-v1";
const STAGING_PREFIX: &str = ".staging-";
const APPLY_PREFIX: &str = "apply-";

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum RecoveryError {
    Io(io::Error),
    InvalidManifest(String),
    Corrupt(String),
    Missing(String),
    SizeMismatch { path: String, expected: u64, actual: u64 },
    HashMismatch { path: String, expected: String, actual: String },
    PathRejected(String),
    SessionActive,
    ProfileNotFound(String),
    InvalidBackupId(String),
    NoSaveData,
    JournalInvalid(String),
    Injected(&'static str),
    RollbackFailed(String),
}

impl std::fmt::Display for RecoveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::InvalidManifest(what) => write!(f, "invalid backup manifest: {what}"),
            Self::Corrupt(what) => write!(f, "corrupt or partial backup: {what}"),
            Self::Missing(what) => write!(f, "missing: {what}"),
            Self::SizeMismatch { path, expected, actual } => write!(f, "size mismatch for {path}: expected {expected}, got {actual}"),
            Self::HashMismatch { path, expected, actual } => write!(f, "SHA-256 mismatch for {path}: expected {expected}, got {actual}"),
            Self::PathRejected(path) => write!(f, "unsafe path rejected: {path}"),
            Self::SessionActive => write!(f, "a game session is active; save restore refused"),
            Self::ProfileNotFound(id) => write!(f, "no such native profile: {id}"),
            Self::InvalidBackupId(id) => write!(f, "invalid backup id: {id}"),
            Self::NoSaveData => write!(f, "no save data to back up"),
            Self::JournalInvalid(what) => write!(f, "invalid save-recovery journal: {what}"),
            Self::Injected(what) => write!(f, "injected failure: {what}"),
            Self::RollbackFailed(what) => write!(f, "restore rollback failed: {what}"),
        }
    }
}

impl std::error::Error for RecoveryError {}

impl From<io::Error> for RecoveryError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

type Result<T> = std::result::Result<T, RecoveryError>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BackupKind {
    Auto,
    Manual,
    PreImport,
    PreRestore,
}

impl BackupKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Manual => "manual",
            Self::PreImport => "pre-import",
            Self::PreRestore => "pre-restore",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "auto" => Some(Self::Auto),
            "manual" => Some(Self::Manual),
            "pre-import" => Some(Self::PreImport),
            "pre-restore" => Some(Self::PreRestore),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupInfo {
    pub id: String,
    pub kind: BackupKind,
    pub pinned: bool,
    pub created_unix_ns: u128,
    pub files: usize,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreOutcome {
    pub backup_id: String,
    pub pre_restore_backup: Option<BackupInfo>,
    pub files: usize,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecoveryOutcome {
    Clean,
    CleanedStale,
    RolledBack(String),
    Committed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileSave {
    pub profile: profiles::Profile,
    pub folder: PathBuf,
    pub backups_dir: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileEntry {
    path: String,
    size: u64,
    sha256: [u8; 32],
}

#[derive(Clone, Debug)]
struct Manifest {
    id: String,
    kind: BackupKind,
    pinned: bool,
    created_unix_ns: u128,
    files: Vec<FileEntry>,
}

impl Manifest {
    fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    fn info(&self) -> BackupInfo {
        BackupInfo {
            id: self.id.clone(),
            kind: self.kind,
            pinned: self.pinned,
            created_unix_ns: self.created_unix_ns,
            files: self.files.len(),
            bytes: self.total_bytes(),
        }
    }
}

// ---- SHA-256 -----------------------------------------------------------------------------------------------------------------------------

/// A small, self-contained SHA-256 so manifests do not depend on a network or extra crate.
struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffered: usize,
    length: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19],
            buffer: [0; 64],
            buffered: 0,
            length: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.length = self.length.wrapping_add(data.len() as u64);
        if self.buffered > 0 {
            let take = (64 - self.buffered).min(data.len());
            self.buffer[self.buffered..self.buffered + take].copy_from_slice(&data[..take]);
            self.buffered += take;
            data = &data[take..];
            if self.buffered == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buffered = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buffer[..data.len()].copy_from_slice(data);
            self.buffered = data.len();
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.length.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buffered != 56 {
            self.update(&[0]);
        }
        // `update` added the pad bytes to `length`, so the stored bit length was saved first.
        self.buffer[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buffer;
        self.compress(&block);
        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        const K: [u32; 64] = [
            0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5,
            0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174,
            0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
            0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7, 0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967,
            0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
            0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
            0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
            0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
        ];
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(block[i * 4..i * 4 + 4].try_into().expect("four bytes"));
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize()
}

fn sha256_file(path: &Path) -> Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize())
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    for pair in text.as_bytes().chunks_exact(2) {
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        };
        out.push((digit(pair[0])? << 4) | digit(pair[1])?);
    }
    Some(out)
}

// ---- Paths and filesystem helpers ---------------------------------------------------------------------------------------------------------

fn is_settings(name: &str) -> bool {
    name.starts_with(SETTINGS)
}

fn validate_relative(path: &str) -> Result<()> {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') {
        return Err(RecoveryError::PathRejected(path.to_owned()));
    }
    for part in path.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
            || part.ends_with([' ', '.'])
        {
            return Err(RecoveryError::PathRejected(path.to_owned()));
        }
        if is_settings(part) {
            return Err(RecoveryError::PathRejected(path.to_owned()));
        }
    }
    if !PARTS.contains(&path.split('/').next().unwrap_or("")) {
        return Err(RecoveryError::PathRejected(path.to_owned()));
    }
    Ok(())
}

/// Whether `id` is a valid backup id (`save_recovery::validate_id`'s rule, shared with the
/// pending-request file validation).
pub(crate) fn valid_backup_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 160 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn validate_id(id: &str) -> Result<()> {
    if !valid_backup_id(id) {
        return Err(RecoveryError::InvalidBackupId(id.to_owned()));
    }
    Ok(())
}

fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'/') {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn decode_path(text: &str) -> Result<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(RecoveryError::InvalidManifest(format!("bad escaped path {text}")));
            }
            let decoded = unhex(&text[i + 1..i + 3]).ok_or_else(|| RecoveryError::InvalidManifest(format!("bad escaped path {text}")))?;
            out.push(decoded[0]);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| RecoveryError::InvalidManifest(format!("path is not UTF-8: {text}")))
}

fn path_from_rel(base: &Path, rel: &str) -> Result<PathBuf> {
    validate_relative(rel)?;
    let mut path = base.to_path_buf();
    for part in rel.split('/') {
        path.push(part);
    }
    Ok(path)
}

fn is_symlink(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

fn sync_dir_best_effort(path: &Path) {
    if let Ok(file) = File::open(path) {
        let _ = file.sync_all();
    }
}

fn remove_dir_if_exists(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => Err(RecoveryError::Corrupt(format!("{} is not a plain directory", path.display()))),
        Ok(_) => {
            fs::remove_dir_all(path)?;
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn remove_live_part(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => Err(RecoveryError::Corrupt(format!("{} is not a plain save directory", path.display()))),
        Ok(_) => {
            fs::remove_dir_all(path)?;
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn copy_file_hashed(from: &Path, to: &Path) -> Result<(u64, [u8; 32])> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut input = File::open(from)?;
    let mut output = OpenOptions::new().write(true).create_new(true).open(to)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        output.write_all(&buffer[..read])?;
        total += read as u64;
    }
    output.sync_all()?;
    Ok((total, hasher.finalize()))
}

fn copy_file_plain(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut input = File::open(from)?;
    let mut output = OpenOptions::new().write(true).create_new(true).open(to)?;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        output.write_all(&buffer[..read])?;
    }
    output.sync_all()?;
    Ok(())
}

fn sorted_entries(dir: &Path) -> Result<Vec<fs::DirEntry>> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<io::Result<_>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    Ok(entries)
}

fn scan_part(root: &Path, part: &str, out: &mut Vec<FileEntry>) -> Result<()> {
    match fs::symlink_metadata(root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
        Ok(meta) if is_symlink(&meta) => return Err(RecoveryError::PathRejected(root.display().to_string())),
        Ok(meta) if !meta.is_dir() => return Err(RecoveryError::Corrupt(format!("{} is not a save directory", root.display()))),
        Ok(_) => {}
    }
    fn walk(dir: &Path, relative: &str, out: &mut Vec<FileEntry>) -> Result<()> {
        for entry in sorted_entries(dir)? {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                return Err(RecoveryError::PathRejected(format!("{relative}: non-UTF-8 name")));
            };
            if is_settings(&name) {
                continue;
            }
            let rel = format!("{relative}/{name}");
            validate_relative(&rel)?;
            let meta = fs::symlink_metadata(entry.path())?;
            if is_symlink(&meta) {
                return Err(RecoveryError::PathRejected(rel));
            }
            if meta.is_dir() {
                walk(&entry.path(), &rel, out)?;
            } else if meta.is_file() {
                out.push(FileEntry { path: rel, size: meta.len(), sha256: sha256_file(&entry.path())? });
            } else {
                return Err(RecoveryError::Corrupt(format!("{} is not a regular file or directory", rel)));
            }
        }
        Ok(())
    }
    walk(root, part, out)
}

fn scan_snapshot(data_dir: &Path) -> Result<Vec<FileEntry>> {
    let mut entries = Vec::new();
    if data_dir.exists() {
        for part in PARTS {
            scan_part(&data_dir.join(part), part, &mut entries)?;
        }
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

fn copy_part_to_staging(root: &Path, part: &str, staging_data: &Path, out: &mut Vec<FileEntry>) -> Result<()> {
    match fs::symlink_metadata(root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
        Ok(meta) if is_symlink(&meta) => return Err(RecoveryError::PathRejected(root.display().to_string())),
        Ok(meta) if !meta.is_dir() => return Err(RecoveryError::Corrupt(format!("{} is not a save directory", root.display()))),
        Ok(_) => {}
    }
    fn walk(dir: &Path, relative: &str, staging_data: &Path, out: &mut Vec<FileEntry>) -> Result<()> {
        for entry in sorted_entries(dir)? {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                return Err(RecoveryError::PathRejected(format!("{relative}: non-UTF-8 name")));
            };
            if is_settings(&name) {
                continue;
            }
            let rel = format!("{relative}/{name}");
            validate_relative(&rel)?;
            let meta = fs::symlink_metadata(entry.path())?;
            if is_symlink(&meta) {
                return Err(RecoveryError::PathRejected(rel));
            }
            if meta.is_dir() {
                walk(&entry.path(), &rel, staging_data, out)?;
            } else if meta.is_file() {
                let to = path_from_rel(staging_data, &rel)?;
                let (size, sha256) = copy_file_hashed(&entry.path(), &to)?;
                out.push(FileEntry { path: rel, size, sha256 });
            } else {
                return Err(RecoveryError::Corrupt(format!("{} is not a regular file or directory", rel)));
            }
        }
        Ok(())
    }
    walk(root, part, staging_data, out)
}

fn copy_snapshot_to_staging(data_dir: &Path, staging_data: &Path) -> Result<Vec<FileEntry>> {
    let mut entries = Vec::new();
    if !data_dir.exists() {
        return Ok(entries);
    }
    for part in PARTS {
        copy_part_to_staging(&data_dir.join(part), part, staging_data, &mut entries)?;
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

fn copy_settings_tree(from: &Path, to: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(from)?;
    if is_symlink(&meta) {
        return Err(RecoveryError::PathRejected(from.display().to_string()));
    }
    if meta.is_dir() {
        fs::create_dir_all(to)?;
        for entry in sorted_entries(from)? {
            copy_settings_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else if meta.is_file() {
        copy_file_plain(from, to)?;
    } else {
        return Err(RecoveryError::Corrupt(format!("{} is not a regular settings entry", from.display())));
    }
    Ok(())
}

fn copy_settings_from(live_part: &Path, staged_part: &Path) -> Result<()> {
    let meta = match fs::symlink_metadata(live_part) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if is_symlink(&meta) {
        return Err(RecoveryError::PathRejected(live_part.display().to_string()));
    }
    if !meta.is_dir() {
        return Err(RecoveryError::Corrupt(format!("{} is not a save directory", live_part.display())));
    }
    fn walk(dir: &Path, staged_dir: &Path) -> Result<()> {
        for entry in sorted_entries(dir)? {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                return Err(RecoveryError::PathRejected(format!("{}: non-UTF-8 name", dir.display())));
            };
            let meta = fs::symlink_metadata(entry.path())?;
            if is_symlink(&meta) {
                return Err(RecoveryError::PathRejected(entry.path().display().to_string()));
            }
            if meta.is_dir() {
                if is_settings(&name) {
                    let to = staged_dir.join(&name);
                    if fs::symlink_metadata(&to).is_ok() {
                        return Err(RecoveryError::Corrupt(format!("staged snapshot already has settings path {}", to.display())));
                    }
                    copy_settings_tree(&entry.path(), &to)?;
                } else {
                    walk(&entry.path(), &staged_dir.join(&name))?;
                }
            }
        }
        Ok(())
    }
    walk(live_part, staged_part)
}

// ---- Manifest ----------------------------------------------------------------------------------------------------------------------------

fn render_manifest(manifest: &Manifest) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    let _ = writeln!(text, "format={MANIFEST_FORMAT}");
    let _ = writeln!(text, "id={}", manifest.id);
    let _ = writeln!(text, "kind={}", manifest.kind.as_str());
    let _ = writeln!(text, "pinned={}", u8::from(manifest.pinned));
    let _ = writeln!(text, "created_unix_ns={}", manifest.created_unix_ns);
    let _ = writeln!(text, "count={}", manifest.files.len());
    let _ = writeln!(text, "bytes={}", manifest.total_bytes());
    for file in &manifest.files {
        let _ = writeln!(text, "F\t{}\t{}\t{}", file.size, hex(&file.sha256), encode_path(&file.path));
    }
    text
}

fn parse_manifest(text: &str) -> Result<Manifest> {
    let mut fields: BTreeMap<&str, &str> = BTreeMap::new();
    let mut files = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for line in text.lines() {
        if line.is_empty() {
            return Err(RecoveryError::InvalidManifest("blank line".into()));
        }
        if let Some(rest) = line.strip_prefix("F\t") {
            let mut parts = rest.splitn(3, '\t');
            let (Some(size), Some(hash), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
                return Err(RecoveryError::InvalidManifest(format!("bad file line: {line}")));
            };
            let size: u64 = size.parse().map_err(|_| RecoveryError::InvalidManifest(format!("bad size: {size}")))?;
            if hash.len() != 64 {
                return Err(RecoveryError::InvalidManifest(format!("bad SHA-256: {hash}")));
            }
            let bytes = unhex(hash).ok_or_else(|| RecoveryError::InvalidManifest(format!("bad SHA-256: {hash}")))?;
            let sha256: [u8; 32] = bytes.try_into().map_err(|_| RecoveryError::InvalidManifest("bad SHA-256 length".into()))?;
            if hex(&sha256) != hash {
                return Err(RecoveryError::InvalidManifest(format!("SHA-256 is not lowercase hex: {hash}")));
            }
            let path = decode_path(path)?;
            validate_relative(&path)?;
            if !seen.insert(path.clone()) {
                return Err(RecoveryError::InvalidManifest(format!("duplicate file path: {path}")));
            }
            files.push(FileEntry { path, size, sha256 });
        } else {
            let (key, value) = line.split_once('=').ok_or_else(|| RecoveryError::InvalidManifest(format!("bad line: {line}")))?;
            if fields.insert(key, value).is_some() {
                return Err(RecoveryError::InvalidManifest(format!("duplicate field: {key}")));
            }
        }
    }
    let mut take = |key: &str| fields.remove(key).ok_or_else(|| RecoveryError::InvalidManifest(format!("missing {key}")));
    if take("format")? != MANIFEST_FORMAT {
        return Err(RecoveryError::InvalidManifest("unsupported format".into()));
    }
    let id = take("id")?.to_owned();
    validate_id(&id).map_err(|_| RecoveryError::InvalidManifest(format!("bad id: {id}")))?;
    let kind = BackupKind::parse(take("kind")?).ok_or_else(|| RecoveryError::InvalidManifest("unknown backup kind".into()))?;
    let pinned = match take("pinned")? {
        "0" => false,
        "1" => true,
        other => return Err(RecoveryError::InvalidManifest(format!("bad pinned: {other}"))),
    };
    let created_unix_ns: u128 = take("created_unix_ns")?.parse().map_err(|_| RecoveryError::InvalidManifest("bad created_unix_ns".into()))?;
    let count: usize = take("count")?.parse().map_err(|_| RecoveryError::InvalidManifest("bad count".into()))?;
    let bytes: u64 = take("bytes")?.parse().map_err(|_| RecoveryError::InvalidManifest("bad bytes".into()))?;
    drop(take);
    if !fields.is_empty() {
        return Err(RecoveryError::InvalidManifest(format!("unknown fields: {:?}", fields.keys().collect::<Vec<_>>())));
    }
    if count == 0 || files.is_empty() {
        return Err(RecoveryError::Corrupt("backup has no files".into()));
    }
    if files.len() != count {
        return Err(RecoveryError::InvalidManifest(format!("count says {count}, found {}", files.len())));
    }
    let total: u64 = files.iter().map(|f| f.size).sum();
    if total != bytes {
        return Err(RecoveryError::InvalidManifest(format!("bytes says {bytes}, files total {total}")));
    }
    if !files.windows(2).all(|pair| pair[0].path < pair[1].path) {
        return Err(RecoveryError::InvalidManifest("file entries are not sorted".into()));
    }
    Ok(Manifest { id, kind, pinned, created_unix_ns, files })
}

fn write_manifest_in(dir: &Path, manifest: &Manifest) -> Result<()> {
    let bytes = render_manifest(manifest);
    let tmp = dir.join("manifest.tmp");
    let dest = dir.join(MANIFEST);
    {
        let mut file = OpenOptions::new().write(true).create(true).truncate(true).open(&tmp)?;
        file.write_all(bytes.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&tmp, &dest)?;
    sync_dir_best_effort(dir);
    Ok(())
}

fn read_manifest(dir: &Path) -> Result<Manifest> {
    let path = dir.join(MANIFEST);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(RecoveryError::Corrupt(format!("{} has no manifest", dir.display()))),
        Err(error) => return Err(error.into()),
    };
    let manifest = parse_manifest(&text)?;
    let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
        return Err(RecoveryError::Corrupt(format!("{} has no usable backup id", dir.display())));
    };
    if manifest.id != name {
        return Err(RecoveryError::Corrupt(format!("{}: manifest id {} does not match folder", dir.display(), manifest.id)));
    }
    Ok(manifest)
}

fn verify_backup_dir(dir: &Path) -> Result<Manifest> {
    if !dir.is_dir() {
        return Err(RecoveryError::Missing(dir.display().to_string()));
    }
    let manifest = read_manifest(dir)?;
    let data = dir.join(DATA);
    let meta = fs::symlink_metadata(&data).map_err(|_| RecoveryError::Corrupt(format!("{} has no data folder", dir.display())))?;
    if is_symlink(&meta) || !meta.is_dir() {
        return Err(RecoveryError::Corrupt(format!("{} is not a data folder", data.display())));
    }
    let mut actual = std::collections::BTreeSet::new();
    fn walk(dir: &Path, prefix: &str, out: &mut std::collections::BTreeSet<String>) -> Result<()> {
        for entry in sorted_entries(dir)? {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                return Err(RecoveryError::PathRejected(format!("{prefix}: non-UTF-8 name")));
            };
            let rel = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            let meta = fs::symlink_metadata(entry.path())?;
            if is_symlink(&meta) {
                return Err(RecoveryError::PathRejected(rel));
            }
            if meta.is_dir() {
                walk(&entry.path(), &rel, out)?;
            } else if meta.is_file() {
                out.insert(rel);
            } else {
                return Err(RecoveryError::Corrupt(format!("{rel} is not a regular file")));
            }
        }
        Ok(())
    }
    walk(&data, "", &mut actual)?;
    let mut expected = std::collections::BTreeSet::new();
    for entry in &manifest.files {
        validate_relative(&entry.path)?;
        let path = path_from_rel(&data, &entry.path)?;
        let meta = fs::symlink_metadata(&path).map_err(|error| if error.kind() == io::ErrorKind::NotFound { RecoveryError::Missing(entry.path.clone()) } else { error.into() })?;
        if is_symlink(&meta) || !meta.is_file() {
            return Err(RecoveryError::Corrupt(format!("{} is not a regular file", entry.path)));
        }
        if meta.len() != entry.size {
            return Err(RecoveryError::SizeMismatch { path: entry.path.clone(), expected: entry.size, actual: meta.len() });
        }
        let actual_hash = sha256_file(&path)?;
        if actual_hash != entry.sha256 {
            return Err(RecoveryError::HashMismatch { path: entry.path.clone(), expected: hex(&entry.sha256), actual: hex(&actual_hash) });
        }
        expected.insert(entry.path.clone());
    }
    if actual != expected {
        let extra: Vec<_> = actual.difference(&expected).cloned().collect();
        return Err(RecoveryError::Corrupt(format!("backup has files not in manifest: {extra:?}")));
    }
    Ok(manifest)
}

fn cleanup_stale_staging(backups_dir: &Path) -> Result<()> {
    match fs::read_dir(backups_dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
        Ok(entries) => {
            for entry in entries {
                let entry = entry?;
                let name = entry.file_name();
                if name.to_str().is_some_and(|name| name.starts_with(STAGING_PREFIX)) {
                    let meta = fs::symlink_metadata(entry.path())?;
                    if meta.is_dir() && !is_symlink(&meta) {
                        fs::remove_dir_all(entry.path())?;
                    } else {
                        fs::remove_file(entry.path())?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn list_backups(backups_dir: &Path) -> Result<Vec<BackupInfo>> {
    cleanup_stale_staging(backups_dir)?;
    let mut found = Vec::new();
    let entries = match fs::read_dir(backups_dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(found),
        Err(error) => return Err(error.into()),
        Ok(entries) => entries,
    };
    for entry in entries {
        let entry = entry?;
        let meta = fs::symlink_metadata(entry.path())?;
        if is_symlink(&meta) {
            return Err(RecoveryError::Corrupt(format!("{} is a symlink", entry.path().display())));
        }
        if !meta.is_dir() {
            // The existing save_share import fallback puts zips directly in this folder; leave them.
            continue;
        }
        let name = entry.file_name();
        let name = name.to_str().ok_or_else(|| RecoveryError::Corrupt("non-UTF-8 entry in backup store".into()))?;
        if name.starts_with(STAGING_PREFIX) {
            return Err(RecoveryError::Corrupt(format!("stale staging directory remained: {name}")));
        }
        let manifest = read_manifest(&entry.path())?;
        let _ = verify_backup_dir(&entry.path())?;
        found.push(manifest.info());
    }
    found.sort_by(|a, b| b.created_unix_ns.cmp(&a.created_unix_ns).then_with(|| b.id.cmp(&a.id)));
    Ok(found)
}

fn new_id(kind: BackupKind) -> String {
    let ns = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    format!("{}-{ns:020}-{seq:06}-{}", kind.as_str(), std::process::id())
}

/// Create a transactional backup of `data_dir`'s saves/storage under `backups_dir`.
pub fn create_backup(data_dir: &Path, backups_dir: &Path, kind: BackupKind) -> Result<BackupInfo> {
    match fs::symlink_metadata(data_dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(RecoveryError::NoSaveData),
        Err(error) => return Err(error.into()),
        Ok(meta) if is_symlink(&meta) || !meta.is_dir() => return Err(RecoveryError::Corrupt(format!("{} is not a data folder", data_dir.display()))),
        Ok(_) => {}
    }
    if fs::symlink_metadata(journal_path(data_dir)).is_ok() {
        return Err(RecoveryError::JournalInvalid("an unresolved save-recovery journal is present; recover or repair it before backing up".into()));
    }
    match fs::symlink_metadata(backups_dir) {
        Ok(meta) if is_symlink(&meta) || !meta.is_dir() => return Err(RecoveryError::Corrupt(format!("{} is not a backup directory", backups_dir.display()))),
        _ => {}
    }
    fs::create_dir_all(backups_dir)?;
    cleanup_stale_staging(backups_dir)?;
    for _ in 0..16 {
        let id = new_id(kind);
        let staging = backups_dir.join(format!("{STAGING_PREFIX}{id}"));
        match fs::create_dir(&staging) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
            Ok(()) => {}
        }
        let result = (|| -> Result<Manifest> {
            let entries = copy_snapshot_to_staging(data_dir, &staging.join(DATA))?;
            if entries.is_empty() {
                return Err(RecoveryError::NoSaveData);
            }
            let manifest = Manifest {
                id: id.clone(),
                kind,
                pinned: false,
                created_unix_ns: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos(),
                files: entries,
            };
            write_manifest_in(&staging, &manifest)?;
            sync_dir_best_effort(&staging);
            Ok(manifest)
        })();
        let manifest = match result {
            Ok(manifest) => manifest,
            Err(error) => {
                let _ = fs::remove_dir_all(&staging);
                return Err(error);
            }
        };
        let final_dir = backups_dir.join(&id);
        match fs::rename(&staging, &final_dir) {
            Ok(()) => {
                sync_dir_best_effort(backups_dir);
                if kind == BackupKind::Auto {
                    prune_automatic(backups_dir)?;
                }
                return Ok(manifest.info());
            }
            Err(_error) if final_dir.exists() => {
                let _ = fs::remove_dir_all(&staging);
                continue;
            }
            Err(error) => {
                let _ = fs::remove_dir_all(&staging);
                return Err(error.into());
            }
        }
    }
    Err(RecoveryError::Corrupt("could not allocate a unique backup id".into()))
}

/// Keep the newest [`AUTO_KEEP`] unpinned automatic backups; manual, pinned, pre-import and
/// pre-restore backups are never deleted by retention.
pub fn prune_automatic(backups_dir: &Path) -> Result<()> {
    let infos = list_backups(backups_dir)?;
    let mut automatic: Vec<_> = infos.into_iter().filter(|info| info.kind == BackupKind::Auto && !info.pinned).collect();
    automatic.sort_by(|a, b| b.created_unix_ns.cmp(&a.created_unix_ns).then_with(|| b.id.cmp(&a.id)));
    for old in automatic.into_iter().skip(AUTO_KEEP) {
        validate_id(&old.id)?;
        let path = backups_dir.join(&old.id);
        if path.is_dir() {
            fs::remove_dir_all(path)?;
        }
    }
    Ok(())
}

/// Mark a verified backup pinned so automatic retention exempts it.
pub fn pin_backup(backups_dir: &Path, id: &str) -> Result<BackupInfo> {
    validate_id(id)?;
    let dir = backups_dir.join(id);
    let mut manifest = verify_backup_dir(&dir)?;
    manifest.pinned = true;
    write_manifest_in(&dir, &manifest)?;
    Ok(manifest.info())
}

/// List verified backups newest first. Files that are not backup directories (such as the
/// existing `save_share` pre-import zips) are ignored; a corrupt or partial backup directory
/// fails closed.
pub fn backups(backups_dir: &Path) -> Result<Vec<BackupInfo>> {
    list_backups(backups_dir)
}

/// Verify a single backup's manifest, file set, sizes and SHA-256 hashes.
pub fn verify_backup(backups_dir: &Path, id: &str) -> Result<BackupInfo> {
    validate_id(id)?;
    let manifest = verify_backup_dir(&backups_dir.join(id))?;
    Ok(manifest.info())
}

// ---- Transactional restore / journal -----------------------------------------------------------------------------------------------------

fn state_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(STATE_DIR)
}

fn active_marker(data_dir: &Path) -> PathBuf {
    state_dir(data_dir).join(ACTIVE)
}

fn active_marker_exists(data_dir: &Path) -> Result<bool> {
    match fs::symlink_metadata(active_marker(data_dir)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn ensure_inactive(data_dir: &Path) -> Result<()> {
    if active_marker_exists(data_dir)? {
        Err(RecoveryError::SessionActive)
    } else {
        Ok(())
    }
}

#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, GetLastError, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    if pid == 0 {
        return false;
    }
    // SAFETY: plain process query; handle is closed before returning.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        // SAFETY: plain error query.
        return unsafe { GetLastError() } != ERROR_INVALID_PARAMETER;
    }
    let mut code: u32 = 0;
    // SAFETY: valid handle opened above, out pointer valid.
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
    // SAFETY: handle opened above.
    unsafe { CloseHandle(handle) };
    ok != 0 && code == STILL_ACTIVE as u32
}

#[cfg(not(windows))]
fn process_alive(_pid: u32) -> bool {
    true
}

fn read_marker_pid(path: &Path) -> Option<u32> {
    let text = fs::read_to_string(path).ok()?;
    text.lines().find_map(|line| line.strip_prefix("pid=")).and_then(|value| value.trim().parse().ok())
}

struct ActiveMarker {
    markers: Vec<(PathBuf, String)>,
}

impl ActiveMarker {
    fn acquire(shared_data: &Path, profile_data: &Path) -> Result<Self> {
        let mut dirs = vec![profile_data.to_path_buf()];
        if shared_data != profile_data {
            dirs.push(shared_data.to_path_buf());
        }
        let token = format!("{}-{}", std::process::id(), NEXT_ID.fetch_add(1, Ordering::Relaxed));
        let mut markers = Vec::new();
        for dir in dirs {
            let state = state_dir(&dir);
            let marker = state.join(ACTIVE);
            let acquired = (|| -> Result<()> {
                match fs::symlink_metadata(&marker) {
                    Ok(meta) => {
                        if meta.is_file() && !is_symlink(&meta) {
                            match read_marker_pid(&marker) {
                                Some(pid) if !process_alive(pid) => {
                                    fs::remove_file(&marker)?;
                                }
                                _ => return Err(RecoveryError::SessionActive),
                            }
                        } else {
                            return Err(RecoveryError::SessionActive);
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
                fs::create_dir_all(&state)?;
                let text = format!("pid={}\ntoken={token}\n", std::process::id());
                let mut file = OpenOptions::new().write(true).create_new(true).open(&marker)?;
                if let Err(error) = file.write_all(text.as_bytes()).and_then(|()| file.sync_all()) {
                    drop(file);
                    let _ = fs::remove_file(&marker);
                    return Err(error.into());
                }
                Ok(())
            })();
            if let Err(error) = acquired {
                for (path, _) in &markers {
                    let _ = fs::remove_file(path);
                }
                return Err(error);
            }
            markers.push((marker, token.clone()));
        }
        Ok(Self { markers })
    }
}

impl Drop for ActiveMarker {
    fn drop(&mut self) {
        for (path, token) in &self.markers {
            if let Ok(text) = fs::read_to_string(path)
                && text.contains(&format!("token={token}"))
            {
                let _ = fs::remove_file(path);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum JournalPhase {
    Prepared,
    Applying,
    Applied,
}

impl JournalPhase {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::Applying => "applying",
            Self::Applied => "applied",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "prepared" => Some(Self::Prepared),
            "applying" => Some(Self::Applying),
            "applied" => Some(Self::Applied),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StagedPart {
    name: String,
    had: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Journal {
    phase: JournalPhase,
    token: String,
    backup_id: String,
    parts: Vec<StagedPart>,
}

fn render_journal(journal: &Journal) -> String {
    let mut text = String::new();
    text.push_str("version=1\n");
    text.push_str(&format!("phase={}\n", journal.phase.as_str()));
    text.push_str(&format!("token={}\n", journal.token));
    text.push_str(&format!("backup={}\n", journal.backup_id));
    for part in &journal.parts {
        text.push_str(&format!("part={}\n", part.name));
    }
    for part in &journal.parts {
        text.push_str(&format!("had_{}={}\n", part.name, u8::from(part.had)));
    }
    text
}

fn parse_journal(text: &str) -> Result<Journal> {
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    let mut parts = Vec::new();
    for line in text.lines() {
        let (key, value) = line.split_once('=').ok_or_else(|| RecoveryError::JournalInvalid(format!("bad line: {line}")))?;
        if key == "part" {
            if !PARTS.contains(&value) || parts.iter().any(|part: &String| part == value) {
                return Err(RecoveryError::JournalInvalid(format!("bad part: {value}")));
            }
            parts.push(value.to_owned());
        } else if fields.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(RecoveryError::JournalInvalid(format!("duplicate field: {key}")));
        }
    }
    if fields.remove("version").as_deref() != Some("1") {
        return Err(RecoveryError::JournalInvalid("unsupported version".into()));
    }
    let phase = JournalPhase::parse(fields.remove("phase").as_deref().unwrap_or("")).ok_or_else(|| RecoveryError::JournalInvalid("bad phase".into()))?;
    let token = fields.remove("token").ok_or_else(|| RecoveryError::JournalInvalid("missing token".into()))?;
    validate_id(&token).map_err(|_| RecoveryError::JournalInvalid("bad token".into()))?;
    let backup_id = fields.remove("backup").ok_or_else(|| RecoveryError::JournalInvalid("missing backup".into()))?;
    validate_id(&backup_id).map_err(|_| RecoveryError::JournalInvalid("bad backup id".into()))?;
    if parts.is_empty() {
        return Err(RecoveryError::JournalInvalid("no parts".into()));
    }
    let mut staged = Vec::new();
    for part in parts {
        let key = format!("had_{part}");
        let value = fields.remove(&key).ok_or_else(|| RecoveryError::JournalInvalid(format!("missing {key}")))?;
        let had = match value.as_str() {
            "0" => false,
            "1" => true,
            _ => return Err(RecoveryError::JournalInvalid(format!("bad {key}: {value}"))),
        };
        staged.push(StagedPart { name: part, had });
    }
    if !fields.is_empty() {
        return Err(RecoveryError::JournalInvalid(format!("unknown fields: {:?}", fields.keys().collect::<Vec<_>>())));
    }
    Ok(Journal { phase, token, backup_id, parts: staged })
}

fn journal_path(data_dir: &Path) -> PathBuf {
    state_dir(data_dir).join(JOURNAL)
}

fn write_journal(data_dir: &Path, journal: &Journal) -> Result<()> {
    let state = state_dir(data_dir);
    fs::create_dir_all(&state)?;
    let tmp = state.join("journal.tmp");
    let dest = journal_path(data_dir);
    {
        let mut file = OpenOptions::new().write(true).create(true).truncate(true).open(&tmp)?;
        file.write_all(render_journal(journal).as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&tmp, &dest)?;
    sync_dir_best_effort(&state);
    Ok(())
}

fn remove_journal(data_dir: &Path) -> Result<()> {
    let path = journal_path(data_dir);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let _ = fs::remove_file(state_dir(data_dir).join("journal.tmp"));
    Ok(())
}

fn read_journal(data_dir: &Path) -> Result<Option<Journal>> {
    let path = journal_path(data_dir);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    Ok(Some(parse_journal(&text)?))
}

fn rollback_apply(data_dir: &Path, apply_dir: &Path, journal: &Journal) -> Result<()> {
    if journal.phase == JournalPhase::Prepared {
        return Ok(());
    }
    if journal.phase != JournalPhase::Applying {
        return Err(RecoveryError::JournalInvalid("rollback needs applying phase".into()));
    }
    for part in &journal.parts {
        let live = data_dir.join(&part.name);
        let previous = apply_dir.join("previous").join(&part.name);
        let staged = apply_dir.join("new").join(&part.name);
        if part.had {
            if previous.exists() {
                remove_live_part(&live)?;
                fs::rename(&previous, &live)?;
            } else if !live.exists() {
                return Err(RecoveryError::Corrupt(format!("{}: original part vanished during apply", part.name)));
            }
        } else {
            let has_staged = fs::symlink_metadata(&staged).is_ok();
            let has_live = fs::symlink_metadata(&live).is_ok();
            if !has_staged && has_live {
                remove_live_part(&live)?;
            } else if has_staged && has_live {
                return Err(RecoveryError::Corrupt(format!("{}: both live and staged part exist during rollback", part.name)));
            }
        }
    }
    Ok(())
}

/// Journal / stale apply-dir recovery only. Kept separate from optional backup-staging cleanup
/// so a pre-launch backup-store problem cannot mask unresolved journal recovery.
fn recover_journal(data_dir: &Path) -> Result<RecoveryOutcome> {
    let state = state_dir(data_dir);
    let some_journal = read_journal(data_dir)?;
    let mut outcome = RecoveryOutcome::Clean;
    if let Some(journal) = some_journal {
        let apply_dir = state.join(format!("{APPLY_PREFIX}{}", journal.token));
        match journal.phase {
            JournalPhase::Prepared => {
                if apply_dir.exists() {
                    remove_dir_if_exists(&apply_dir)?;
                }
                remove_journal(data_dir)?;
                outcome = RecoveryOutcome::RolledBack(journal.backup_id);
            }
            JournalPhase::Applying => {
                if !apply_dir.is_dir() {
                    return Err(RecoveryError::JournalInvalid(format!("{} is missing for an applying journal", apply_dir.display())));
                }
                rollback_apply(data_dir, &apply_dir, &journal)?;
                remove_dir_if_exists(&apply_dir)?;
                remove_journal(data_dir)?;
                outcome = RecoveryOutcome::RolledBack(journal.backup_id);
            }
            JournalPhase::Applied => {
                if apply_dir.exists() {
                    remove_dir_if_exists(&apply_dir)?;
                }
                remove_journal(data_dir)?;
                outcome = RecoveryOutcome::Committed(journal.backup_id);
            }
        }
    }
    if state.is_dir() {
        for entry in sorted_entries(&state)? {
            let name = entry.file_name();
            if name.to_str().is_some_and(|name| name.starts_with(APPLY_PREFIX)) {
                let path = entry.path();
                if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir() && !is_symlink(&meta)) {
                    fs::remove_dir_all(&path)?;
                    if outcome == RecoveryOutcome::Clean {
                        outcome = RecoveryOutcome::CleanedStale;
                    }
                }
            }
        }
        match fs::remove_file(state.join("journal.tmp")) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(outcome)
}

/// Recover an interrupted restore at the next start: roll back an `applying` journal, commit
/// cleanup of an `applied` journal, remove stale apply/staging directories.
pub fn recover_interrupted(data_dir: &Path, backups_dir: &Path) -> Result<RecoveryOutcome> {
    let outcome = recover_journal(data_dir)?;
    cleanup_stale_staging(backups_dir)?;
    Ok(outcome)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FailEvent {
    BeforeMoveOld(&'static str),
    AfterMoveOld(&'static str),
    AfterSwap(&'static str),
    BeforeApplied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HookControl {
    Continue,
    Fail(&'static str),
    Interrupt(&'static str),
}

struct ApplyFail {
    error: RecoveryError,
    interrupted: bool,
}

impl From<RecoveryError> for ApplyFail {
    fn from(error: RecoveryError) -> Self {
        Self { error, interrupted: false }
    }
}

impl From<io::Error> for ApplyFail {
    fn from(error: io::Error) -> Self {
        Self { error: error.into(), interrupted: false }
    }
}

fn hook_step(hook: &mut impl FnMut(FailEvent) -> HookControl, event: FailEvent) -> std::result::Result<(), ApplyFail> {
    match hook(event) {
        HookControl::Continue => Ok(()),
        HookControl::Fail(what) => Err(ApplyFail { error: RecoveryError::Injected(what), interrupted: false }),
        HookControl::Interrupt(what) => Err(ApplyFail { error: RecoveryError::Injected(what), interrupted: true }),
    }
}

fn apply_journal(data_dir: &Path, apply_dir: &Path, journal: &mut Journal, hook: &mut impl FnMut(FailEvent) -> HookControl) -> std::result::Result<(), ApplyFail> {
    journal.phase = JournalPhase::Applying;
    write_journal(data_dir, journal)?;
    for part in journal.parts.clone() {
        let live = data_dir.join(&part.name);
        let previous = apply_dir.join("previous").join(&part.name);
        let staged = apply_dir.join("new").join(&part.name);
        let part_name: &'static str = if part.name == "saves" { "saves" } else { "storage" };
        hook_step(hook, FailEvent::BeforeMoveOld(part_name))?;
        if part.had {
            if !live.is_dir() {
                return Err(RecoveryError::Corrupt(format!("{} disappeared before apply", part.name)).into());
            }
            if previous.exists() {
                return Err(RecoveryError::Corrupt(format!("{} previous already exists", part.name)).into());
            }
            fs::rename(&live, &previous)?;
            hook_step(hook, FailEvent::AfterMoveOld(part_name))?;
        } else if fs::symlink_metadata(&live).is_ok() {
            return Err(RecoveryError::Corrupt(format!("{} appeared before apply", part.name)).into());
        }
        if !staged.is_dir() {
            return Err(RecoveryError::Corrupt(format!("{} staged part is missing", part.name)).into());
        }
        fs::rename(&staged, &live)?;
        hook_step(hook, FailEvent::AfterSwap(part_name))?;
    }
    hook_step(hook, FailEvent::BeforeApplied)?;
    journal.phase = JournalPhase::Applied;
    write_journal(data_dir, journal)?;
    Ok(())
}

fn restore_inner(
    data_dir: &Path,
    backups_dir: &Path,
    backup_id: &str,
    mut hook: impl FnMut(FailEvent) -> HookControl,
) -> Result<RestoreOutcome> {
    validate_id(backup_id)?;
    ensure_inactive(data_dir)?;
    let backup_dir = backups_dir.join(backup_id);
    let manifest = verify_backup_dir(&backup_dir).map_err(|error| match error {
        RecoveryError::Missing(_) => RecoveryError::Missing(format!("backup {backup_id} not found")),
        other => other,
    })?;
    let _ = recover_interrupted(data_dir, backups_dir)?;
    cleanup_stale_staging(backups_dir)?;
    fs::create_dir_all(data_dir)?;

    let mut staged_parts = Vec::new();
    for part in PARTS {
        let prefix = format!("{part}/");
        if manifest.files.iter().any(|file| file.path.starts_with(&prefix)) {
            match fs::symlink_metadata(data_dir.join(part)) {
                Ok(meta) if is_symlink(&meta) => return Err(RecoveryError::PathRejected(data_dir.join(part).display().to_string())),
                Ok(meta) if !meta.is_dir() => return Err(RecoveryError::Corrupt(format!("{} is not a save directory", data_dir.join(part).display()))),
                Ok(_) => staged_parts.push(StagedPart { name: part.to_owned(), had: true }),
                Err(error) if error.kind() == io::ErrorKind::NotFound => staged_parts.push(StagedPart { name: part.to_owned(), had: false }),
                Err(error) => return Err(error.into()),
            }
        }
    }
    if staged_parts.is_empty() {
        return Err(RecoveryError::Corrupt("backup has no save parts to restore".into()));
    }

    let pre_restore_backup = if scan_snapshot(data_dir)?.is_empty() {
        None
    } else {
        Some(create_backup(data_dir, backups_dir, BackupKind::PreRestore)?)
    };

    let state = state_dir(data_dir);
    fs::create_dir_all(&state)?;
    let token = new_id(BackupKind::Manual);
    let apply_dir = state.join(format!("{APPLY_PREFIX}{token}"));
    fs::create_dir(&apply_dir)?;
    let setup = (|| -> Result<Journal> {
        fs::create_dir_all(apply_dir.join("new"))?;
        fs::create_dir_all(apply_dir.join("previous"))?;
        for entry in &manifest.files {
            let from = path_from_rel(&backup_dir.join(DATA), &entry.path)?;
            let to = path_from_rel(&apply_dir.join("new"), &entry.path)?;
            let (size, hash) = copy_file_hashed(&from, &to)?;
            if size != entry.size {
                return Err(RecoveryError::SizeMismatch { path: entry.path.clone(), expected: entry.size, actual: size });
            }
            if hash != entry.sha256 {
                return Err(RecoveryError::HashMismatch { path: entry.path.clone(), expected: hex(&entry.sha256), actual: hex(&hash) });
            }
        }
        for part in &staged_parts {
            copy_settings_from(&data_dir.join(&part.name), &apply_dir.join("new").join(&part.name))?;
        }
        write_journal(
            data_dir,
            &Journal { phase: JournalPhase::Prepared, token: token.clone(), backup_id: backup_id.to_owned(), parts: staged_parts.clone() },
        )?;
        Ok(Journal { phase: JournalPhase::Prepared, token: token.clone(), backup_id: backup_id.to_owned(), parts: staged_parts.clone() })
    })();
    let mut journal = match setup {
        Ok(journal) => journal,
        Err(error) => {
            let _ = fs::remove_dir_all(&apply_dir);
            let _ = remove_journal(data_dir);
            return Err(error);
        }
    };
    let applied = apply_journal(data_dir, &apply_dir, &mut journal, &mut hook);
    match applied {
        Ok(()) => {
            remove_dir_if_exists(&apply_dir)?;
            remove_journal(data_dir)?;
            let total: u64 = manifest.files.iter().map(|f| f.size).sum();
            Ok(RestoreOutcome { backup_id: backup_id.to_owned(), pre_restore_backup, files: manifest.files.len(), bytes: total })
        }
        Err(failure) if failure.interrupted => Err(failure.error),
        Err(failure) => match rollback_apply(data_dir, &apply_dir, &journal) {
            Ok(()) => {
                let _ = remove_dir_if_exists(&apply_dir);
                let _ = remove_journal(data_dir);
                Err(failure.error)
            }
            Err(rollback) => Err(RecoveryError::RollbackFailed(format!("{}; {rollback}", failure.error))),
        },
    }
}

/// Restore a verified snapshot transactionally. Refuses while a session guard is active; keeps a
/// pre-restore backup; preserves settings containers; rolls back on failure.
pub fn restore_snapshot(data_dir: &Path, backups_dir: &Path, backup_id: &str) -> Result<RestoreOutcome> {
    restore_inner(data_dir, backups_dir, backup_id, |_| HookControl::Continue)
}

// ---- Automatic session boundaries --------------------------------------------------------------------------------------------------------

fn prepare_launch_backup(data_dir: &Path, backups_dir: &Path) -> Result<(Vec<FileEntry>, Option<BackupInfo>)> {
    cleanup_stale_staging(backups_dir)?;
    let baseline = scan_snapshot(data_dir)?;
    if baseline.is_empty() {
        return Ok((baseline, None));
    }
    let backup = create_backup(data_dir, backups_dir, BackupKind::Auto)?;
    Ok((baseline, Some(backup)))
}

fn finish_launch_backup(data_dir: &Path, backups_dir: &Path, baseline: &[FileEntry]) -> Result<Option<BackupInfo>> {
    let now = scan_snapshot(data_dir)?;
    if now.is_empty() || now == baseline {
        return Ok(None);
    }
    Ok(Some(create_backup(data_dir, backups_dir, BackupKind::Auto)?))
}

struct Session {
    guard: ActiveMarker,
    profile_data: PathBuf,
    backups_dir: PathBuf,
    baseline: Vec<FileEntry>,
    allow_post: bool,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

/// Outcome of [`session_start`]: a critical guard/journal failure must stop startup; an optional
/// snapshot warning keeps the acquired guard/session active and lets startup continue.
#[derive(Debug)]
pub(crate) enum SessionStart {
    Ready(Option<BackupInfo>),
    SnapshotWarning(RecoveryError),
    Critical(RecoveryError),
}

/// Called at pre-launch after profile selection and before the title runs: acquire the active
/// guard, critically recover any interrupted restore/journal, then optionally clean backup staging
/// and write the pre-launch automatic backup. Critical failures store no session and release only
/// the marker acquired by this call (never an existing marker or unresolved journal/apply state);
/// optional snapshot failures store the session with the guard held so restores remain refused
/// while the title runs and post-exit backup is skipped cleanly.
pub(crate) fn session_start(shared_data: &Path, profile_data: &Path) -> SessionStart {
    let guard = match ActiveMarker::acquire(shared_data, profile_data) {
        Ok(guard) => guard,
        Err(error) => return SessionStart::Critical(error),
    };
    {
        let slot = SESSION.lock().unwrap_or_else(|error| error.into_inner());
        if slot.is_some() {
            drop(slot);
            drop(guard);
            return SessionStart::Critical(RecoveryError::Corrupt("a save-recovery session is already active".into()));
        }
    }
    if let Err(error) = recover_journal(profile_data) {
        // No session starts. Release only this call's marker; unresolved journal/apply state is
        // preserved and keeps future starts/restores fail-closed until repaired.
        drop(guard);
        return SessionStart::Critical(error);
    }
    let backups_dir = profile_data.join(BACKUP_DIR);
    let mut baseline = Vec::new();
    let optional = (|| -> Result<Option<BackupInfo>> {
        cleanup_stale_staging(&backups_dir)?;
        baseline = scan_snapshot(profile_data)?;
        if baseline.is_empty() {
            return Ok(None);
        }
        Ok(Some(create_backup(profile_data, &backups_dir, BackupKind::Auto)?))
    })();
    let (result, allow_post) = match optional {
        Ok(backup) => (SessionStart::Ready(backup), true),
        Err(error) => (SessionStart::SnapshotWarning(error), false),
    };
    let mut slot = SESSION.lock().unwrap_or_else(|error| error.into_inner());
    if slot.is_some() {
        drop(slot);
        drop(guard);
        return SessionStart::Critical(RecoveryError::Corrupt("a save-recovery session is already active".into()));
    }
    *slot = Some(Session { guard, profile_data: profile_data.to_path_buf(), backups_dir, baseline, allow_post });
    result
}

/// Called at the end: on a clean end write a post-exit automatic backup only if saves changed;
/// release the active guard on every end.
pub(crate) fn session_end(clean: bool) -> Option<Result<Option<BackupInfo>>> {
    let session = {
        let mut slot = SESSION.lock().unwrap_or_else(|error| error.into_inner());
        slot.take()?
    };
    let result = if clean && session.allow_post {
        finish_launch_backup(&session.profile_data, &session.backups_dir, &session.baseline)
    } else {
        Ok(None)
    };
    drop(session.guard);
    Some(result)
}

// ---- Profile recovery --------------------------------------------------------------------------------------------------------------------

/// The native profiles and the data folder each belongs to (main = shared data folder, others =
/// `data/profiles/<id>`), without touching any folder.
pub fn profile_saves(shared_data: &Path) -> Vec<ProfileSave> {
    profiles::load(shared_data)
        .into_iter()
        .map(|profile| {
            let folder = profiles::folder(shared_data, &profile.id);
            let backups_dir = folder.join(BACKUP_DIR);
            ProfileSave { profile, folder, backups_dir }
        })
        .collect()
}

fn profile_save(shared_data: &Path, profile_id: &str) -> Result<ProfileSave> {
    if profile_id == profiles::BENCHMARK {
        return Err(RecoveryError::ProfileNotFound(profile_id.to_owned()));
    }
    profile_saves(shared_data)
        .into_iter()
        .find(|entry| entry.profile.id == profile_id)
        .ok_or_else(|| RecoveryError::ProfileNotFound(profile_id.to_owned()))
}

/// Back up one selected native profile's save data, never touching other profiles.
pub fn backup_profile(shared_data: &Path, profile_id: &str, kind: BackupKind) -> Result<BackupInfo> {
    ensure_inactive(shared_data)?;
    let entry = profile_save(shared_data, profile_id)?;
    ensure_inactive(&entry.folder)?;
    create_backup(&entry.folder, &entry.backups_dir, kind)
}

/// Restore one selected native profile from its own backup store, never touching other profiles.
pub fn restore_profile(shared_data: &Path, profile_id: &str, backup_id: &str) -> Result<RestoreOutcome> {
    ensure_inactive(shared_data)?;
    let entry = profile_save(shared_data, profile_id)?;
    ensure_inactive(&entry.folder)?;
    restore_snapshot(&entry.folder, &entry.backups_dir, backup_id)
}

// ---- Tests -------------------------------------------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::TEST_ROOT_LOCK;
    use std::sync::atomic::AtomicU64;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct RootEnv {
        previous: Option<std::ffi::OsString>,
    }

    impl RootEnv {
        fn set(path: &Path) -> Self {
            let previous = std::env::var_os("INDICA_ROOT");
            // SAFETY: tests using INDICA_ROOT are serialized by SESSION_TEST_LOCK.
            unsafe { std::env::set_var("INDICA_ROOT", path) };
            Self { previous }
        }
    }

    impl Drop for RootEnv {
        fn drop(&mut self) {
            // SAFETY: as above; tests are still serialized while this guard drops.
            unsafe {
                match &self.previous {
                    Some(value) => std::env::set_var("INDICA_ROOT", value),
                    None => std::env::remove_var("INDICA_ROOT"),
                }
            }
        }
    }

    struct Temp {
        root: PathBuf,
        data: PathBuf,
        backups: PathBuf,
    }

    impl Temp {
        fn new(name: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("n4-save-recovery-{name}-{}-{seq}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let data = root.join("data");
            let backups = root.join("backups");
            fs::create_dir_all(&data).unwrap();
            fs::create_dir_all(&backups).unwrap();
            Self { root, data, backups }
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.data.join(rel)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn put(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    fn read(path: &Path) -> Vec<u8> {
        fs::read(path).unwrap_or_default()
    }

    fn slot_text(text: &str) -> String {
        format!("saves/0009000000000001/00000000-0000-0000-0000-00007952987a/Player~333dc56ddffd8ea0/v34/{text}")
    }

    const SETTINGS_SLOT: &str = "saves/0009000000000001/00000000-0000-0000-0000-00007952987a/SettingsProfileSettings~0123456789abcdef/v1/0";

    #[test]
    fn sha256_matches_known_vectors() {
        assert_eq!(hex(&sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(hex(&sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")), "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
        let big = vec![b'a'; 1_000_000];
        assert_eq!(hex(&sha256(&big)), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
    }

    #[test]
    fn backup_manifest_has_hashes_sizes_and_rejects_corruption() {
        let t = Temp::new("corrupt");
        put(&t.path(&slot_text("0")), b"progress");
        put(&t.path("storage/cache/a"), b"storage");
        put(&t.path(SETTINGS_SLOT), b"settings");
        let info = create_backup(&t.data, &t.backups, BackupKind::Manual).unwrap();
        assert_eq!((info.kind, info.files, info.bytes), (BackupKind::Manual, 2, 15));
        let dir = t.backups.join(&info.id);
        let text = fs::read_to_string(dir.join(MANIFEST)).unwrap();
        assert!(text.contains("format=indica-save-backup-v1"));
        assert!(text.contains(&info.id));
        assert!(text.contains(&hex(&sha256(b"progress"))));
        assert!(!text.contains("SettingsProfileSettings"));
        assert!(verify_backup(&t.backups, &info.id).is_ok());

        // Missing file, size mismatch, hash mismatch, partial/corrupt manifest all fail closed.
        let file = path_from_rel(&dir.join(DATA), &slot_text("0")).unwrap();
        let held = read(&file);
        fs::write(&file, b"progress!").unwrap();
        assert!(matches!(verify_backup(&t.backups, &info.id), Err(RecoveryError::SizeMismatch { .. })));
        fs::write(&file, b"PROGRESS").unwrap();
        assert!(matches!(verify_backup(&t.backups, &info.id), Err(RecoveryError::HashMismatch { .. })));
        fs::remove_file(&file).unwrap();
        assert!(matches!(verify_backup(&t.backups, &info.id), Err(RecoveryError::Missing(_))));
        fs::write(&file, &held).unwrap();
        assert!(verify_backup(&t.backups, &info.id).is_ok());

        let manifest_path = dir.join(MANIFEST);
        let good_manifest = fs::read_to_string(&manifest_path).unwrap();
        fs::write(&manifest_path, good_manifest.replace("bytes=", "bytes=9")).unwrap();
        assert!(matches!(verify_backup(&t.backups, &info.id), Err(RecoveryError::InvalidManifest(_))));
        fs::remove_file(&manifest_path).unwrap();
        assert!(matches!(verify_backup(&t.backups, &info.id), Err(RecoveryError::Corrupt(_))));
        assert!(matches!(backups(&t.backups), Err(RecoveryError::Corrupt(_))));
    }

    #[test]
    fn retention_keeps_five_automatic_and_exempts_pinned_manual_preimport_and_prerestore() {
        let t = Temp::new("retention");
        let mut autos = Vec::new();
        for n in 0..7 {
            put(&t.path(&slot_text("0")), format!("progress {n}").as_bytes());
            autos.push(create_backup(&t.data, &t.backups, BackupKind::Auto).unwrap().id);
        }
        let after_seven = backups(&t.backups).unwrap();
        assert_eq!(after_seven.len(), 5);
        let kept_after_seven: Vec<_> = after_seven.iter().map(|b| b.id.clone()).collect();
        for id in &autos[..2] {
            assert!(!kept_after_seven.contains(id));
        }
        for id in &autos[2..] {
            assert!(kept_after_seven.contains(id));
        }
        // Pin the oldest remaining automatic one.
        let pinned_id = autos[2].clone();
        assert!(pin_backup(&t.backups, &pinned_id).unwrap().pinned);
        let manual = create_backup(&t.data, &t.backups, BackupKind::Manual).unwrap();
        let pre_import = create_backup(&t.data, &t.backups, BackupKind::PreImport).unwrap();
        let pre_restore = create_backup(&t.data, &t.backups, BackupKind::PreRestore).unwrap();
        put(&t.path(&slot_text("0")), b"progress 7");
        let newest = create_backup(&t.data, &t.backups, BackupKind::Auto).unwrap();
        put(&t.path(&slot_text("0")), b"progress 8");
        let newest2 = create_backup(&t.data, &t.backups, BackupKind::Auto).unwrap();
        let all = backups(&t.backups).unwrap();
        let ids: Vec<_> = all.iter().map(|b| b.id.clone()).collect();
        assert!(ids.contains(&pinned_id), "pinned auto kept: {ids:?}");
        assert_eq!(all.iter().find(|b| b.id == pinned_id).unwrap().pinned, true);
        assert!(ids.contains(&manual.id) && ids.contains(&pre_import.id) && ids.contains(&pre_restore.id));
        assert!(ids.contains(&newest.id) && ids.contains(&newest2.id));
        let unpinned_autos: Vec<_> = all.iter().filter(|b| b.kind == BackupKind::Auto && !b.pinned).collect();
        assert_eq!(unpinned_autos.len(), 5);
        assert!(!ids.contains(&autos[3]), "oldest unpinned automatic one pruned: {ids:?}");
        for id in &autos[4..] {
            assert!(ids.contains(id), "recent automatic kept: {id}");
        }
        // The ZIP files that save_share may place in the same folder are ignored.
        fs::write(t.backups.join("backup before import t.zip"), b"zip").unwrap();
        assert_eq!(backups(&t.backups).unwrap().len(), all.len());
    }

    #[test]
    fn stale_staging_is_cleaned_and_no_partial_backup_is_accepted() {
        let t = Temp::new("staging");
        let stale = t.backups.join(".staging-stale");
        fs::create_dir_all(&stale).unwrap();
        fs::write(stale.join("manifest.tmp"), b"partial").unwrap();
        put(&t.path(&slot_text("0")), b"progress");
        let info = create_backup(&t.data, &t.backups, BackupKind::Auto).unwrap();
        assert!(!stale.exists(), "stale backup staging is removed");
        assert!(verify_backup(&t.backups, &info.id).is_ok());
        let stale_apply = state_dir(&t.data).join("apply-stale");
        fs::create_dir_all(stale_apply.join("new")).unwrap();
        fs::write(stale_apply.join("new/partial"), b"x").unwrap();
        let outcome = recover_interrupted(&t.data, &t.backups).unwrap();
        assert_eq!(outcome, RecoveryOutcome::CleanedStale);
        assert!(!stale_apply.exists());
        assert_eq!(read(&t.path(&slot_text("0"))), b"progress");
    }

    #[test]
    fn restore_round_trip_preserves_settings_and_keeps_pre_restore_backup() {
        let t = Temp::new("roundtrip");
        put(&t.path(&slot_text("0")), b"old progress");
        put(&t.path("storage/cache/a"), b"old storage");
        put(&t.path(SETTINGS_SLOT), b"live settings");
        put(&t.data.join("profiles.txt"), b"main\t0\tMe\n");
        put(&t.data.join("settings.ini"), b"resolution = 1920x1080\n");
        let snapshot = create_backup(&t.data, &t.backups, BackupKind::Manual).unwrap();

        put(&t.path(&slot_text("0")), b"new progress");
        put(&t.path("storage/cache/a"), b"new storage");
        put(&t.path("storage/cache/extra"), b"extra storage");
        put(&t.path(SETTINGS_SLOT), b"changed settings");

        let outcome = restore_snapshot(&t.data, &t.backups, &snapshot.id).unwrap();
        assert_eq!(outcome.backup_id, snapshot.id);
        assert_eq!((outcome.files, outcome.bytes), (2, 23));
        assert_eq!(read(&t.path(&slot_text("0"))), b"old progress");
        assert_eq!(read(&t.path("storage/cache/a")), b"old storage");
        assert!(!t.path("storage/cache/extra").exists());
        assert_eq!(read(&t.path(SETTINGS_SLOT)), b"changed settings", "settings container preserved");
        assert_eq!(read(&t.data.join("profiles.txt")), b"main\t0\tMe\n");
        assert_eq!(read(&t.data.join("settings.ini")), b"resolution = 1920x1080\n");
        let pre = outcome.pre_restore_backup.expect("pre-restore backup");
        assert_eq!(pre.kind, BackupKind::PreRestore);
        let pre_dir = t.backups.join(&pre.id);
        assert_eq!(read(&path_from_rel(&pre_dir.join(DATA), &slot_text("0")).unwrap()), b"new progress");
        let mut pre_settings = pre_dir.join(DATA);
        for component in SETTINGS_SLOT.split('/') {
            pre_settings.push(component);
        }
        assert!(!pre_settings.exists());
        assert!(verify_backup(&t.backups, &pre.id).is_ok());
        assert!(!state_dir(&t.data).join(JOURNAL).exists());
        assert!(backups(&t.backups).unwrap().iter().all(|b| !b.id.starts_with("apply-")));
    }

    #[test]
    fn restore_rolls_back_on_injected_failure() {
        let t = Temp::new("rollback");
        put(&t.path(&slot_text("0")), b"old progress");
        put(&t.path("storage/cache/a"), b"old storage");
        put(&t.path(SETTINGS_SLOT), b"settings");
        let snapshot = create_backup(&t.data, &t.backups, BackupKind::Manual).unwrap();
        put(&t.path(&slot_text("0")), b"new progress");
        put(&t.path("storage/cache/a"), b"new storage");
        put(&t.path(&slot_text("extra")), b"new extra");

        let result = restore_inner(&t.data, &t.backups, &snapshot.id, |event| {
            if event == FailEvent::AfterSwap("saves") { HookControl::Fail("injected after saves swap") } else { HookControl::Continue }
        });
        assert!(matches!(result, Err(RecoveryError::Injected(_))));
        assert_eq!(read(&t.path(&slot_text("0"))), b"new progress");
        assert_eq!(read(&t.path(&slot_text("extra"))), b"new extra");
        assert_eq!(read(&t.path("storage/cache/a")), b"new storage");
        assert_eq!(read(&t.path(SETTINGS_SLOT)), b"settings");
        assert!(!journal_path(&t.data).exists());
        assert!(recover_interrupted(&t.data, &t.backups).is_ok());
        let state_entries: Vec<_> = fs::read_dir(state_dir(&t.data)).unwrap().flatten().map(|e| e.file_name()).collect();
        assert!(!state_entries.iter().any(|name| name.to_string_lossy().starts_with(APPLY_PREFIX)));
    }

    #[test]
    fn restore_rolls_back_on_each_injected_failure_point() {
        for (name, target) in [
            ("before-old", FailEvent::BeforeMoveOld("saves")),
            ("after-old", FailEvent::AfterMoveOld("saves")),
            ("after-swap", FailEvent::AfterSwap("saves")),
            ("before-applied", FailEvent::BeforeApplied),
        ] {
            let t = Temp::new(&format!("rollback-step-{name}"));
            put(&t.path(&slot_text("0")), b"old progress");
            put(&t.path("storage/cache/a"), b"old storage");
            put(&t.path(SETTINGS_SLOT), b"settings");
            let snapshot = create_backup(&t.data, &t.backups, BackupKind::Manual).unwrap();
            put(&t.path(&slot_text("0")), b"new progress");
            put(&t.path("storage/cache/a"), b"new storage");
            put(&t.path(&slot_text("extra")), b"new extra");
            let result = restore_inner(&t.data, &t.backups, &snapshot.id, |event| if event == target { HookControl::Fail("injected") } else { HookControl::Continue });
            assert!(matches!(result, Err(RecoveryError::Injected(_))), "{name}: {result:?}");
            assert_eq!(read(&t.path(&slot_text("0"))), b"new progress", "{name}");
            assert_eq!(read(&t.path(&slot_text("extra"))), b"new extra", "{name}");
            assert_eq!(read(&t.path("storage/cache/a")), b"new storage", "{name}");
            assert_eq!(read(&t.path(SETTINGS_SLOT)), b"settings", "{name}");
            assert!(!journal_path(&t.data).exists(), "{name}");
            assert!(recover_interrupted(&t.data, &t.backups).is_ok(), "{name}");
        }
    }

    #[test]
    fn interrupted_apply_rolls_back_at_next_start_recovery() {
        let t = Temp::new("interrupted");
        put(&t.path(&slot_text("0")), b"old progress");
        put(&t.path("storage/cache/a"), b"old storage");
        put(&t.path(SETTINGS_SLOT), b"settings");
        let snapshot = create_backup(&t.data, &t.backups, BackupKind::Manual).unwrap();
        put(&t.path(&slot_text("0")), b"new progress");
        put(&t.path("storage/cache/a"), b"new storage");

        let result = restore_inner(&t.data, &t.backups, &snapshot.id, |event| {
            if event == FailEvent::AfterSwap("saves") { HookControl::Interrupt("simulated power loss") } else { HookControl::Continue }
        });
        assert!(matches!(result, Err(RecoveryError::Injected(_))));
        assert!(journal_path(&t.data).exists(), "journal survives simulated interruption");
        assert_eq!(read(&t.path(&slot_text("0"))), b"old progress", "first part swapped before interruption");
        assert_eq!(read(&t.path("storage/cache/a")), b"new storage", "second part not swapped yet");
        assert_eq!(read(&t.path(SETTINGS_SLOT)), b"settings");

        let outcome = recover_interrupted(&t.data, &t.backups).unwrap();
        assert!(matches!(outcome, RecoveryOutcome::RolledBack(ref id) if id == &snapshot.id), "{outcome:?}");
        assert!(!journal_path(&t.data).exists());
        assert_eq!(read(&t.path(&slot_text("0"))), b"new progress");
        assert_eq!(read(&t.path("storage/cache/a")), b"new storage");
        assert_eq!(read(&t.path(SETTINGS_SLOT)), b"settings");
        let state_entries: Vec<_> = fs::read_dir(state_dir(&t.data)).map(|entries| entries.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
        assert!(!state_entries.iter().any(|name| name.to_string_lossy().starts_with(APPLY_PREFIX)));
    }

    #[test]
    fn applied_journal_recovery_commits_cleanup() {
        let t = Temp::new("applied-journal");
        put(&t.path(&slot_text("0")), b"old progress");
        put(&t.path("storage/cache/a"), b"old storage");
        let snapshot = create_backup(&t.data, &t.backups, BackupKind::Manual).unwrap();
        put(&t.path(&slot_text("0")), b"new progress");
        restore_snapshot(&t.data, &t.backups, &snapshot.id).unwrap();
        assert_eq!(read(&t.path(&slot_text("0"))), b"old progress");
        let token = new_id(BackupKind::Manual);
        let apply = state_dir(&t.data).join(format!("{APPLY_PREFIX}{token}"));
        fs::create_dir_all(apply.join("previous")).unwrap();
        fs::write(apply.join("previous/marker"), b"old").unwrap();
        write_journal(
            &t.data,
            &Journal {
                phase: JournalPhase::Applied,
                token: token.clone(),
                backup_id: snapshot.id.clone(),
                parts: vec![StagedPart { name: "saves".into(), had: true }, StagedPart { name: "storage".into(), had: true }],
            },
        )
        .unwrap();
        let outcome = recover_interrupted(&t.data, &t.backups).unwrap();
        assert_eq!(outcome, RecoveryOutcome::Committed(snapshot.id.clone()));
        assert!(!apply.exists());
        assert!(!journal_path(&t.data).exists());
        assert_eq!(read(&t.path(&slot_text("0"))), b"old progress");
    }

    #[test]
    fn active_session_guard_fails_restore_closed() {
        let t = Temp::new("guard");
        put(&t.path(&slot_text("0")), b"old progress");
        let snapshot = create_backup(&t.data, &t.backups, BackupKind::Manual).unwrap();
        put(&t.path(&slot_text("0")), b"live progress");
        let guard = ActiveMarker::acquire(&t.data, &t.data).unwrap();
        assert!(matches!(restore_snapshot(&t.data, &t.backups, &snapshot.id), Err(RecoveryError::SessionActive)));
        assert_eq!(read(&t.path(&slot_text("0"))), b"live progress");
        drop(guard);
        assert!(restore_snapshot(&t.data, &t.backups, &snapshot.id).is_ok());
        assert_eq!(read(&t.path(&slot_text("0"))), b"old progress");

        // Even a malformed marker fails closed and is not silently discarded by restore.
        fs::create_dir_all(state_dir(&t.data)).unwrap();
        fs::write(active_marker(&t.data), b"not a marker").unwrap();
        assert!(matches!(restore_snapshot(&t.data, &t.backups, &snapshot.id), Err(RecoveryError::SessionActive)));
        assert!(active_marker(&t.data).exists());
        // A stale marker from a dead process still blocks restore until the next pre-launch
        // guard acquisition replaces it; that acquisition cleans it and succeeds.
        fs::write(active_marker(&t.data), b"pid=0\ntoken=stale\n").unwrap();
        assert!(matches!(restore_snapshot(&t.data, &t.backups, &snapshot.id), Err(RecoveryError::SessionActive)));
        let guard = ActiveMarker::acquire(&t.data, &t.data).unwrap();
        assert!(active_marker(&t.data).exists());
        drop(guard);
        assert!(!active_marker(&t.data).exists());
    }

    #[test]
    fn session_start_and_end_wire_boundaries_and_release_guard() {
        let _serial = TEST_ROOT_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let t = Temp::new("session");
        put(&t.path(&slot_text("0")), b"one");
        let first = match session_start(&t.data, &t.data) {
            SessionStart::Ready(Some(info)) => info,
            other => panic!("expected ready pre-launch backup, got {other:?}"),
        };
        assert_eq!(first.kind, BackupKind::Auto);
        let backups_dir = t.data.join(BACKUP_DIR);
        assert!(active_marker(&t.data).exists());
        assert!(matches!(restore_snapshot(&t.data, &backups_dir, &first.id), Err(RecoveryError::SessionActive)));
        drop(first);
        put(&t.path(&slot_text("0")), b"two");
        let post = session_end(true).expect("session end").unwrap().expect("post-exit backup");
        assert_eq!(post.kind, BackupKind::Auto);
        assert!(!active_marker(&t.data).exists());
        assert_eq!(backups(&backups_dir).unwrap().iter().filter(|b| b.kind == BackupKind::Auto).count(), 2);

        // No change: clean end writes no duplicate; abnormal end writes none and still releases guard.
        assert!(matches!(session_start(&t.data, &t.data), SessionStart::Ready(Some(_))));
        assert!(session_end(true).unwrap().unwrap().is_none());
        assert!(!active_marker(&t.data).exists());
        assert_eq!(backups(&backups_dir).unwrap().iter().filter(|b| b.kind == BackupKind::Auto).count(), 3);
        assert!(matches!(session_start(&t.data, &t.data), SessionStart::Ready(Some(_))));
        put(&t.path(&slot_text("0")), b"three");
        assert!(session_end(false).unwrap().unwrap().is_none());
        assert!(!active_marker(&t.data).exists());
        // Pre-launch backups happened on both later starts, the abnormal end added none.
        assert_eq!(backups(&backups_dir).unwrap().iter().filter(|b| b.kind == BackupKind::Auto).count(), 4);

        // An optional pre-launch backup failure is a snapshot warning, not a critical refusal:
        // the guard stays active until the session ends and post-exit backup is skipped cleanly.
        let bad = Temp::new("session-failure");
        put(&bad.path(&slot_text("0")), b"progress");
        fs::create_dir_all(bad.data.join(BACKUP_DIR).join("partial")).unwrap();
        let bad_start = session_start(&bad.data, &bad.data);
        assert!(matches!(bad_start, SessionStart::SnapshotWarning(_)), "{bad_start:?}");
        assert!(active_marker(&bad.data).exists(), "guard stays active after a pre-launch backup warning");
        assert!(matches!(restore_snapshot(&bad.data, &bad.data.join(BACKUP_DIR), "manual-not-there"), Err(RecoveryError::SessionActive)));
        assert!(session_end(false).unwrap().unwrap().is_none());
        assert!(!active_marker(&bad.data).exists());
    }

    #[test]
    fn player_begins_refuses_live_and_malformed_markers_without_applying_pending_import() {
        let _serial = TEST_ROOT_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let env_root = Temp::new("begins-env-markers");
        let _env = RootEnv::set(&env_root.root.join("isolated-root"));
        let game = env_root.root.join("game");
        for (name, marker) in [
            ("live", format!("pid={}\ntoken=live\n", std::process::id()).into_bytes()),
            ("malformed", b"not a marker".to_vec()),
        ] {
            let t = Temp::new(&format!("begins-marker-{name}"));
            put(&t.path(&slot_text("0")), b"live progress");
            put(&t.path("import-pending/saves/pending-slot"), b"pending import sentinel");
            fs::create_dir_all(state_dir(&t.data)).unwrap();
            fs::write(active_marker(&t.data), &marker).unwrap();

            let error = crate::player::begins(&t.data, &game).expect_err("marker must refuse start");
            assert!(error.contains("save recovery refused to start"), "{error}");
            assert_eq!(fs::read(active_marker(&t.data)).unwrap(), marker, "existing marker preserved");
            assert_eq!(read(&t.path(&slot_text("0"))), b"live progress");
            assert_eq!(read(&t.path("import-pending/saves/pending-slot")), b"pending import sentinel", "pending import untouched on critical refusal");
            assert!(session_end(false).is_none(), "no partial session stored on marker refusal");

            // Repair the marker and pending import; the next start must be clean (no guard/session leak).
            fs::remove_file(active_marker(&t.data)).unwrap();
            fs::remove_dir_all(t.path("import-pending")).unwrap();
            let own = crate::player::begins(&t.data, &game).expect("clean start after marker repair");
            assert_eq!(own, t.data);
            assert!(active_marker(&t.data).exists());
            assert!(matches!(session_end(false), Some(Ok(None))));
            assert!(!active_marker(&t.data).exists());
        }
    }

    #[test]
    fn player_begins_refuses_corrupt_journal_and_preserves_unresolved_state() {
        let _serial = TEST_ROOT_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let env_root = Temp::new("begins-env-corrupt");
        let _env = RootEnv::set(&env_root.root.join("isolated-root"));
        let game = env_root.root.join("game");
        let t = Temp::new("begins-corrupt-journal");
        put(&t.path(&slot_text("0")), b"live progress");
        put(&t.path("import-pending/saves/pending-slot"), b"pending import sentinel");
        let state = state_dir(&t.data);
        fs::create_dir_all(&state).unwrap();
        let journal = state.join(JOURNAL);
        let corrupt = b"phase=applying\nnot a valid journal\n";
        fs::write(&journal, corrupt).unwrap();
        let stale_apply = state.join("apply-stale-corrupt");
        fs::create_dir_all(stale_apply.join("new/saves")).unwrap();
        fs::write(stale_apply.join("marker"), b"apply sentinel").unwrap();

        let error = crate::player::begins(&t.data, &game).expect_err("corrupt journal must refuse start");
        assert!(error.contains("save recovery refused to start"), "{error}");
        assert_eq!(fs::read(&journal).unwrap(), corrupt, "corrupt journal preserved");
        assert_eq!(fs::read(stale_apply.join("marker")).unwrap(), b"apply sentinel", "apply state preserved");
        assert_eq!(read(&t.path(&slot_text("0"))), b"live progress");
        assert_eq!(read(&t.path("import-pending/saves/pending-slot")), b"pending import sentinel");
        assert!(!active_marker(&t.data).exists(), "our acquired guard is released on critical recovery failure");
        assert!(session_end(false).is_none());
        assert!(matches!(create_backup(&t.data, &t.data.join(BACKUP_DIR), BackupKind::Manual), Err(RecoveryError::JournalInvalid(_))), "no backup while unresolved journal exists");

        // A retry with the unresolved journal still fails closed and preserves it.
        assert!(crate::player::begins(&t.data, &game).is_err());
        assert_eq!(fs::read(&journal).unwrap(), corrupt);
        assert!(stale_apply.join("marker").exists());
        assert!(!active_marker(&t.data).exists());

        // Repair the corrupt journal and remove pending import: next clean start cleans stale apply.
        fs::remove_file(&journal).unwrap();
        fs::remove_dir_all(t.path("import-pending")).unwrap();
        let own = crate::player::begins(&t.data, &game).expect("clean start after journal repair");
        assert_eq!(own, t.data);
        assert!(!stale_apply.exists(), "stale apply directory cleaned at next start");
        assert!(active_marker(&t.data).exists());
        assert!(matches!(session_end(false), Some(Ok(None))));
        assert!(!active_marker(&t.data).exists());

        // Unresolved partial restore: a valid applying journal whose apply directory is missing.
        let t2 = Temp::new("begins-missing-apply");
        put(&t2.path(&slot_text("0")), b"live progress");
        put(&t2.path("import-pending/saves/pending-slot"), b"pending import sentinel");
        write_journal(
            &t2.data,
            &Journal {
                phase: JournalPhase::Applying,
                token: new_id(BackupKind::Manual),
                backup_id: "manual-0123456789abcdef".into(),
                parts: vec![StagedPart { name: "saves".into(), had: true }],
            },
        )
        .unwrap();
        let error = crate::player::begins(&t2.data, &game).expect_err("missing apply dir must refuse start");
        assert!(error.contains("save recovery refused to start"), "{error}");
        assert!(journal_path(&t2.data).exists(), "journal preserved for unresolved partial restore");
        assert_eq!(read(&t2.path(&slot_text("0"))), b"live progress");
        assert_eq!(read(&t2.path("import-pending/saves/pending-slot")), b"pending import sentinel");
        assert!(!active_marker(&t2.data).exists(), "no guard leak on unresolved partial restore");
        assert!(session_end(false).is_none());
        assert!(crate::player::begins(&t2.data, &game).is_err());
        assert!(journal_path(&t2.data).exists());
        fs::remove_file(journal_path(&t2.data)).unwrap();
        fs::remove_dir_all(t2.path("import-pending")).unwrap();
        let own = crate::player::begins(&t2.data, &game).expect("clean start after unresolved journal repair");
        assert_eq!(own, t2.data);
        assert!(active_marker(&t2.data).exists());
        assert!(matches!(session_end(false), Some(Ok(None))));
        assert!(!active_marker(&t2.data).exists());
    }

    #[cfg(windows)]
    #[test]
    fn player_begins_refuses_rollback_failure_journal_and_preserves_live_save_and_pending_import() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

        let _serial = TEST_ROOT_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let env_root = Temp::new("begins-env-rollback");
        let _env = RootEnv::set(&env_root.root.join("isolated-root"));
        let game = env_root.root.join("game");
        let t = Temp::new("begins-rollback-failure");
        put(&t.path(&slot_text("0")), b"live progress");
        put(&t.path("import-pending/saves/pending-slot"), b"pending import sentinel");
        let token = new_id(BackupKind::Manual);
        let state = state_dir(&t.data);
        let apply = state.join(format!("{APPLY_PREFIX}{token}"));
        fs::create_dir_all(apply.join("previous/saves")).unwrap();
        fs::write(apply.join("previous/saves/slot"), b"previous copy").unwrap();
        fs::create_dir_all(apply.join("new/saves")).unwrap();
        fs::write(apply.join("new/saves/slot"), b"snapshot copy").unwrap();
        write_journal(
            &t.data,
            &Journal {
                phase: JournalPhase::Applying,
                token: token.clone(),
                backup_id: "manual-0123456789abcdef".into(),
                parts: vec![StagedPart { name: "saves".into(), had: true }],
            },
        )
        .unwrap();
        let locked_slot = t.path(&slot_text("0"));
        // Hold the live save file without delete sharing so rollback's remove_live_part fails.
        let held = std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(&locked_slot).unwrap();

        let error = crate::player::begins(&t.data, &game).expect_err("rollback failure must refuse start");
        assert!(error.contains("save recovery refused to start"), "{error}");
        assert_eq!(read(&locked_slot), b"live progress", "live save untouched on rollback failure");
        assert_eq!(read(&t.path("import-pending/saves/pending-slot")), b"pending import sentinel");
        assert!(journal_path(&t.data).exists(), "journal preserved");
        assert!(apply.join("previous/saves/slot").exists() && apply.join("new/saves/slot").exists(), "apply state preserved");
        assert!(!active_marker(&t.data).exists(), "our acquired guard is released on critical recovery failure");
        assert!(session_end(false).is_none());

        // Still unresolved and critical on retry while the rollback obstacle remains; state stays intact.
        assert!(crate::player::begins(&t.data, &game).is_err());
        assert!(journal_path(&t.data).exists() && apply.exists());
        assert_eq!(read(&locked_slot), b"live progress");
        assert!(!active_marker(&t.data).exists());
        drop(held);

        // Once the obstacle is gone, the next start recovers the rollback journal and starts cleanly.
        fs::remove_dir_all(t.path("import-pending")).unwrap();
        let own = crate::player::begins(&t.data, &game).expect("clean start recovering rollback journal");
        assert_eq!(own, t.data);
        assert!(!journal_path(&t.data).exists() && !apply.exists(), "rollback journal/apply consumed by next start recovery");
        assert_eq!(read(&t.path("saves/slot")), b"previous copy", "rollback restored previous save state");
        assert!(active_marker(&t.data).exists());
        assert!(matches!(session_end(false), Some(Ok(None))));
        assert!(!active_marker(&t.data).exists());
    }

    #[test]
    fn optional_prelaunch_snapshot_failure_is_nonfatal_and_guard_releases_on_session_end() {
        let _serial = TEST_ROOT_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let env_root = Temp::new("begins-env-optional");
        let _env = RootEnv::set(&env_root.root.join("isolated-root"));
        let game = env_root.root.join("game");
        let t = Temp::new("begins-optional-failure");
        put(&t.path(&slot_text("0")), b"progress");
        let backups_path = t.data.join(BACKUP_DIR);
        fs::write(&backups_path, b"blocked by a file").unwrap();
        assert!(backups_path.is_file());

        let own = crate::player::begins(&t.data, &game).expect("optional pre-launch backup failure is non-fatal");
        assert_eq!(own, t.data);
        assert!(active_marker(&t.data).exists(), "guard remains active after snapshot warning");
        assert_eq!(read(&t.path(&slot_text("0"))), b"progress");
        assert_eq!(fs::read(&backups_path).unwrap(), b"blocked by a file");
        assert!(matches!(restore_snapshot(&t.data, &backups_path, "manual-x"), Err(RecoveryError::SessionActive)));

        put(&t.path(&slot_text("0")), b"changed");
        let ended = session_end(true).expect("session stored on snapshot warning");
        assert!(matches!(ended, Ok(None)), "post-exit backup skipped cleanly: {ended:?}");
        assert!(!active_marker(&t.data).exists(), "session_end releases guard");
        assert_eq!(read(&t.path(&slot_text("0"))), b"changed");
        assert_eq!(fs::read(&backups_path).unwrap(), b"blocked by a file");
    }

    #[test]
    fn restore_rejects_path_traversal_and_invalid_backup_ids() {
        let t = Temp::new("unsafe");
        put(&t.path(&slot_text("0")), b"progress");
        let snapshot = create_backup(&t.data, &t.backups, BackupKind::Manual).unwrap();
        put(&t.path(&slot_text("0")), b"changed");
        assert!(matches!(restore_snapshot(&t.data, &t.backups, "../outside"), Err(RecoveryError::InvalidBackupId(_))));
        assert!(matches!(restore_snapshot(&t.data, &t.backups, "manual-does-not-exist"), Err(RecoveryError::Missing(_))));
        assert!(matches!(pin_backup(&t.backups, "..\\outside"), Err(RecoveryError::InvalidBackupId(_))));
        // A manifest that tries to escape the backup root is rejected before any write.
        let bad_dir = t.backups.join("bad-manual");
        fs::create_dir_all(&bad_dir).unwrap();
        let bad = Manifest {
            id: "bad-manual".into(),
            kind: BackupKind::Manual,
            pinned: false,
            created_unix_ns: 1,
            files: vec![FileEntry { path: "saves/../../outside".into(), size: 1, sha256: sha256(b"x") }],
        };
        fs::write(bad_dir.join(MANIFEST), render_manifest(&bad)).unwrap();
        put(&bad_dir.join(DATA).join("saves").join("ok"), b"x");
        let result = restore_snapshot(&t.data, &t.backups, "bad-manual");
        assert!(matches!(result, Err(RecoveryError::PathRejected(_))), "{result:?}");
        assert!(!t.root.join("outside").exists());
        assert_eq!(read(&t.path(&slot_text("0"))), b"changed");
        assert!(restore_snapshot(&t.data, &t.backups, &snapshot.id).is_ok());
        assert_eq!(read(&t.path(&slot_text("0"))), b"progress");
    }

    #[test]
    fn automatic_boundaries_back_up_and_only_back_up_changed_saves() {
        let t = Temp::new("auto");
        put(&t.path(&slot_text("0")), b"one");
        put(&t.path(SETTINGS_SLOT), b"settings 1");
        let (baseline, pre) = prepare_launch_backup(&t.data, &t.backups).unwrap();
        let pre = pre.expect("pre-launch automatic backup");
        assert_eq!((pre.kind, pre.files), (BackupKind::Auto, 1));
        assert_eq!(finish_launch_backup(&t.data, &t.backups, &baseline).unwrap().map(|b| b.id.clone()), None, "unchanged saves are not re-backed up");

        put(&t.path(SETTINGS_SLOT), b"settings 2");
        assert!(finish_launch_backup(&t.data, &t.backups, &baseline).unwrap().is_none(), "settings-only change ignored");
        put(&t.path(&slot_text("0")), b"two");
        let post = finish_launch_backup(&t.data, &t.backups, &baseline).unwrap().expect("post-exit backup after save change");
        assert_eq!(post.kind, BackupKind::Auto);
        assert_eq!(backups(&t.backups).unwrap().iter().filter(|b| b.kind == BackupKind::Auto).count(), 2);
        assert!(backups(&t.backups).unwrap().iter().any(|b| b.id == pre.id && b.id != post.id));

        let empty = Temp::new("empty");
        assert!(prepare_launch_backup(&empty.data, &empty.backups).unwrap().1.is_none());
    }

    #[test]
    fn profile_recovery_enumerates_native_layout_and_isolates_selected_profile() {
        let t = Temp::new("profiles");
        let shared = t.root.join("shared");
        fs::create_dir_all(&shared).unwrap();
        // main uses the shared data folder; p2/p3 use data/profiles/<id>.
        put(&shared.join("saves").join("main-slot"), b"main progress");
        let p2 = profiles::add(&shared).unwrap().unwrap();
        let p3 = profiles::add(&shared).unwrap().unwrap();
        assert_eq!((p2.id.as_str(), p3.id.as_str()), ("p2", "p3"));
        let main_folder = shared.clone();
        let p2_folder = shared.join("profiles").join(&p2.id);
        let p3_folder = shared.join("profiles").join(&p3.id);
        put(&p2_folder.join("saves").join("p2-slot"), b"p2 progress");
        put(&p2_folder.join("saves").join("SettingsProfileSettings~0123456789abcdef").join("v1").join("0"), b"p2 settings");
        put(&p3_folder.join("saves").join("p3-slot"), b"p3 progress");

        let listed = profile_saves(&shared);
        assert_eq!(listed.iter().map(|entry| entry.profile.id.as_str()).collect::<Vec<_>>(), ["main", "p2", "p3"]);
        assert_eq!(listed[0].folder, main_folder);
        assert_eq!(listed[1].folder, p2_folder);
        assert_eq!(listed[2].folder, p3_folder);
        assert_eq!(listed[1].backups_dir, p2_folder.join(BACKUP_DIR));

        let snapshot = backup_profile(&shared, "p2", BackupKind::Manual).unwrap();
        assert!(snapshot.id.starts_with("manual-"));
        assert!(p2_folder.join(BACKUP_DIR).join(&snapshot.id).is_dir());
        assert!(!main_folder.join(BACKUP_DIR).join(&snapshot.id).exists());
        assert!(!p3_folder.join(BACKUP_DIR).join(&snapshot.id).exists());
        put(&p2_folder.join("saves").join("p2-slot"), b"p2 changed");
        put(&p2_folder.join("saves").join("SettingsProfileSettings~0123456789abcdef").join("v1").join("0"), b"p2 settings live");
        let active = ActiveMarker::acquire(&shared, &p2_folder).unwrap();
        assert!(matches!(restore_profile(&shared, "p2", &snapshot.id), Err(RecoveryError::SessionActive)));
        assert_eq!(read(&p2_folder.join("saves").join("p2-slot")), b"p2 changed");
        drop(active);
        let outcome = restore_profile(&shared, "p2", &snapshot.id).unwrap();
        assert_eq!(read(&p2_folder.join("saves").join("p2-slot")), b"p2 progress");
        assert_eq!(read(&p2_folder.join("saves").join("SettingsProfileSettings~0123456789abcdef").join("v1").join("0")), b"p2 settings live");
        assert_eq!(read(&main_folder.join("saves").join("main-slot")), b"main progress");
        assert_eq!(read(&p3_folder.join("saves").join("p3-slot")), b"p3 progress");
        assert_eq!(outcome.pre_restore_backup.expect("pre-restore").kind, BackupKind::PreRestore);
        assert!(matches!(restore_profile(&shared, "missing", &snapshot.id), Err(RecoveryError::ProfileNotFound(_))));
        assert!(matches!(restore_profile(&shared, "..", &snapshot.id), Err(RecoveryError::ProfileNotFound(_))));
        assert!(matches!(backup_profile(&shared, profiles::BENCHMARK, BackupKind::Manual), Err(RecoveryError::ProfileNotFound(_))));
    }

    #[test]
    fn operations_write_only_inside_supplied_data_and_backup_dirs() {
        let t = Temp::new("bounded");
        let outside = t.root.join("outside.txt");
        fs::write(&outside, b"untouched").unwrap();
        put(&t.path(&slot_text("0")), b"progress 1");
        let snapshot = create_backup(&t.data, &t.backups, BackupKind::Manual).unwrap();
        put(&t.path(&slot_text("0")), b"progress 2");
        restore_snapshot(&t.data, &t.backups, &snapshot.id).unwrap();
        let mut names: Vec<_> = fs::read_dir(&t.root).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["backups", "data", "outside.txt"]);
        assert_eq!(read(&outside), b"untouched");
        assert_eq!(read(&t.path(&slot_text("0"))), b"progress 1");
    }
}
