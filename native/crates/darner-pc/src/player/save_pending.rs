//! Queued save-management requests (Option A): one small, versioned pending request file in the
//! isolated root's config area, applied before the session guard is acquired at prelaunch.
//!
//! The pending file lives at `<root>\config\save-pending.txt` (never in a profile's saves,
//! backups or backup store) and is written atomically (temp file + fsync + rename). The game
//! reads and validates it in `player::begins` before `save_recovery::session_start`; the N4
//! `backup_profile` / `restore_profile` APIs remain the authority and re-check inactivity.
//! A small result record (`save-pending-result.txt`, same directory) lets the launcher show the
//! pending/outcome state; the pending file is cleared only after verified success.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::profiles::{self, Profile};
use super::save_recovery::{self, BackupInfo, BackupKind, RecoveryError, RestoreOutcome};

/// Pending request file name under the isolated root config directory.
pub(crate) const PENDING_FILE: &str = "save-pending.txt";
/// Outcome record file name under the isolated root config directory.
pub(crate) const RESULT_FILE: &str = "save-pending-result.txt";
/// The pending file is rejected above this size.
pub(crate) const MAX_PENDING_BYTES: u64 = 512;
/// The result record is bounded generously so long multibyte profile names and sanitized
/// error messages (itself bounded with an explicit truncation marker) always fit; larger
/// files are rejected safely by both the game and the launcher.
pub(crate) const MAX_RESULT_BYTES: u64 = 4096;
const FORMAT_VERSION: &str = "1";
const MAX_ERROR_CHARS: usize = 240;
const MAX_ERROR_BYTES: usize = 1024;
const MAX_NAME_CHARS: usize = 64;
const MAX_NAME_BYTES: usize = 192;
const TRUNCATION_MARKER: &str = "...[truncated]";

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PendingAction {
    Backup,
    Restore,
}

impl PendingAction {
    fn as_str(self) -> &'static str {
        match self {
            Self::Backup => "backup",
            Self::Restore => "restore",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "backup" => Some(Self::Backup),
            "restore" => Some(Self::Restore),
            _ => None,
        }
    }
}

/// One queued request for the next launch.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct PendingRequest {
    pub(crate) profile_id: String,
    pub(crate) action: PendingAction,
    pub(crate) backup_id: Option<String>,
    pub(crate) created_unix_ns: u128,
}

impl PendingRequest {
    fn validate(&self) -> Result<(), String> {
        if !profiles::valid_id(&self.profile_id) {
            return Err(format!("invalid profile id: {}", self.profile_id));
        }
        match (self.action, self.backup_id.as_deref()) {
            (PendingAction::Backup, None) => {}
            (PendingAction::Backup, Some(_)) => return Err("a backup request must not name a backup id".into()),
            (PendingAction::Restore, Some(id)) if save_recovery::valid_backup_id(id) => {}
            (PendingAction::Restore, Some(id)) => return Err(format!("invalid backup id: {id}")),
            (PendingAction::Restore, None) => return Err("a restore request needs a backup id".into()),
        }
        Ok(())
    }
}

/// Reading the pending file: absent, valid, or rejected safely with the reason.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum PendingRead {
    Missing,
    Valid(PendingRequest),
    Invalid(String),
}

impl Default for PendingRead {
    fn default() -> Self {
        Self::Missing
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct BackupSummary {
    pub(crate) id: String,
    pub(crate) files: usize,
    pub(crate) bytes: u64,
    pub(crate) created_unix_ns: u128,
    pub(crate) pinned: bool,
}

impl From<&BackupInfo> for BackupSummary {
    fn from(info: &BackupInfo) -> Self {
        Self { id: info.id.clone(), files: info.files, bytes: info.bytes, created_unix_ns: info.created_unix_ns, pinned: info.pinned }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum AppliedOutcome {
    Backup(BackupSummary),
    Restore { backup_id: String, files: usize, bytes: u64, pre_restore: Option<BackupSummary> },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum ResultStatus {
    Applied(AppliedOutcome),
    Mismatch { active_profile_id: String, active_profile_name: String },
    Failed { error: String },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct PendingResult {
    pub(crate) profile_id: String,
    pub(crate) action: PendingAction,
    pub(crate) backup_id: Option<String>,
    pub(crate) created_unix_ns: u128,
    pub(crate) active_profile_id: String,
    pub(crate) active_profile_name: String,
    pub(crate) status: ResultStatus,
}

impl PendingResult {
    pub(crate) fn matches_request(&self, request: &PendingRequest) -> bool {
        self.profile_id == request.profile_id
            && self.action == request.action
            && self.backup_id == request.backup_id
            && self.created_unix_ns == request.created_unix_ns
    }
}

/// What `player::begins` did with a pending request before acquiring the session guard.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum PendingDisposition {
    None,
    Applied(PendingResult),
    SkippedMismatch(PendingResult),
}

fn pending_path(config_dir: &Path) -> PathBuf {
    config_dir.join(PENDING_FILE)
}

fn result_path(config_dir: &Path) -> PathBuf {
    config_dir.join(RESULT_FILE)
}

fn sync_dir_best_effort(path: &Path) {
    if let Ok(dir) = File::open(path) {
        let _ = dir.sync_all();
    }
}

fn sanitize_text(text: &str) -> String {
    let mut out = String::new();
    let mut last_space = false;
    for ch in text.chars() {
        let ch = if ch.is_control() { ' ' } else { ch };
        if ch == ' ' {
            if last_space {
                continue;
            }
            last_space = true;
        } else {
            last_space = false;
        }
        out.push(ch);
    }
    out.trim().to_owned()
}

/// Sanitizes controls/whitespace and bounds by both characters and UTF-8 bytes. If either
/// bound is exceeded, truncates on a UTF-8 character boundary and appends an explicit
/// `TRUNCATION_MARKER` so callers can see that the field was shortened (no split code point,
/// no silent drop, no invalid UTF-8).
fn bounded_marked(text: &str, max_chars: usize, max_bytes: usize) -> String {
    let clean = sanitize_text(text);
    if clean.chars().count() <= max_chars && clean.len() <= max_bytes {
        return clean;
    }
    let marker_chars = TRUNCATION_MARKER.chars().count();
    let char_budget = max_chars.saturating_sub(marker_chars);
    let byte_budget = max_bytes.saturating_sub(TRUNCATION_MARKER.len());
    let mut end = 0usize;
    let mut chars = 0usize;
    for (idx, ch) in clean.char_indices() {
        if chars >= char_budget || idx + ch.len_utf8() > byte_budget {
            break;
        }
        chars += 1;
        end = idx + ch.len_utf8();
    }
    let mut out = clean[..end].trim_end().to_owned();
    out.push_str(TRUNCATION_MARKER);
    out
}

fn ensure_config_dir(config_dir: &Path) -> Result<(), String> {
    match fs::symlink_metadata(config_dir) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
            return Err(format!("config path is not a plain directory: {}", config_dir.display()));
        }
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    fs::create_dir_all(config_dir).map_err(|error| format!("{}: {error}", config_dir.display()))?;
    match fs::symlink_metadata(config_dir) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
            Err(format!("config path is not a plain directory: {}", config_dir.display()))
        }
        Ok(_) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

fn atomic_write(path: &Path, bytes: &[u8], max_bytes: u64) -> Result<(), String> {
    if bytes.len() as u64 > max_bytes {
        return Err(format!("state would exceed {max_bytes} bytes"));
    }
    let parent = path.parent().ok_or_else(|| "state file has no folder".to_owned())?;
    ensure_config_dir(parent)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
            return Err(format!("{} is not a plain file", path.display()));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("state");
    let seq = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{name}.{}.{seq}.tmp", std::process::id()));
    let written = (|| -> io::Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        sync_dir_best_effort(parent);
        Ok(())
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&tmp);
        return Err(format!("{}: {error}", path.display()));
    }
    Ok(())
}

fn read_small(path: &Path, max_bytes: u64) -> Result<Option<String>, String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!("{} is not a plain file", path.display()));
    }
    if meta.len() > max_bytes {
        return Err(format!("file is too large ({} bytes, at most {max_bytes})", meta.len()));
    }
    let mut file = File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut bytes = Vec::new();
    Read::by_ref(&mut file).take(max_bytes + 1).read_to_end(&mut bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    if bytes.len() as u64 > max_bytes {
        return Err(format!("file is too large (more than {max_bytes} bytes)"));
    }
    String::from_utf8(bytes).map(Some).map_err(|_| "file is not valid UTF-8".to_owned())
}

fn parse_fields(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut fields = BTreeMap::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("line {} has no key=value pair", number + 1));
        };
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_' || b.is_ascii_digit()) {
            return Err(format!("line {} has an invalid key", number + 1));
        }
        if value.chars().any(|c| c.is_control()) {
            return Err(format!("line {} has control characters", number + 1));
        }
        if fields.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(format!("duplicate field {key}"));
        }
    }
    if fields.is_empty() {
        return Err("empty state file".into());
    }
    Ok(fields)
}

fn render_pending(request: &PendingRequest) -> Vec<u8> {
    format!(
        "version={FORMAT_VERSION}\nprofile_id={}\naction={}\nbackup_id={}\ncreated_unix_ns={}\n",
        request.profile_id,
        request.action.as_str(),
        request.backup_id.as_deref().unwrap_or(""),
        request.created_unix_ns
    )
    .into_bytes()
}

fn parse_pending(text: &str) -> Result<PendingRequest, String> {
    let mut fields = parse_fields(text)?;
    let version = fields.remove("version").ok_or_else(|| "missing version".to_owned())?;
    if version != FORMAT_VERSION {
        return Err(format!("unsupported version {version}"));
    }
    let profile_id = fields.remove("profile_id").ok_or_else(|| "missing profile_id".to_owned())?;
    if !profiles::valid_id(&profile_id) {
        return Err(format!("invalid profile_id {profile_id}"));
    }
    let action_text = fields.remove("action").ok_or_else(|| "missing action".to_owned())?;
    let action = PendingAction::parse(&action_text).ok_or_else(|| format!("invalid action {action_text}"))?;
    let backup_raw = fields.remove("backup_id").ok_or_else(|| "missing backup_id".to_owned())?;
    let backup_id = match action {
        PendingAction::Backup => {
            if !backup_raw.is_empty() {
                return Err("a backup request must not name a backup id".into());
            }
            None
        }
        PendingAction::Restore => {
            if !save_recovery::valid_backup_id(&backup_raw) {
                return Err(format!("invalid backup_id {backup_raw}"));
            }
            Some(backup_raw)
        }
    };
    let created_raw = fields.remove("created_unix_ns").ok_or_else(|| "missing created_unix_ns".to_owned())?;
    if created_raw.is_empty() || !created_raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid created_unix_ns {created_raw}"));
    }
    let created_unix_ns: u128 = created_raw.parse().map_err(|_| "created_unix_ns is out of range".to_owned())?;
    if let Some(extra) = fields.keys().next() {
        return Err(format!("unknown field {extra}"));
    }
    let request = PendingRequest { profile_id, action, backup_id, created_unix_ns };
    request.validate()?;
    Ok(request)
}

/// Reads and validates the pending request file in `config_dir`.
pub(crate) fn read_pending(config_dir: &Path) -> PendingRead {
    let path = pending_path(config_dir);
    match read_small(&path, MAX_PENDING_BYTES) {
        Err(error) => PendingRead::Invalid(error),
        Ok(None) => PendingRead::Missing,
        Ok(Some(text)) => match parse_pending(&text) {
            Ok(request) => PendingRead::Valid(request),
            Err(error) => PendingRead::Invalid(error),
        },
    }
}

/// Writes a validated pending request atomically (temp file + fsync + rename).
pub(crate) fn write_pending(config_dir: &Path, request: &PendingRequest) -> Result<(), String> {
    request.validate()?;
    let bytes = render_pending(request);
    atomic_write(&pending_path(config_dir), &bytes, MAX_PENDING_BYTES)
}

fn now_unix_ns() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()
}

/// Queues a manual backup for the next launch for `profile_id`.
pub(crate) fn queue_backup(config_dir: &Path, profile_id: &str) -> Result<PendingRequest, String> {
    let request = PendingRequest { profile_id: profile_id.to_owned(), action: PendingAction::Backup, backup_id: None, created_unix_ns: now_unix_ns() };
    write_pending(config_dir, &request)?;
    Ok(request)
}

/// Queues a restore of verified backup `backup_id` for the next launch for `profile_id`.
pub(crate) fn queue_restore(config_dir: &Path, profile_id: &str, backup_id: &str) -> Result<PendingRequest, String> {
    let request = PendingRequest {
        profile_id: profile_id.to_owned(),
        action: PendingAction::Restore,
        backup_id: Some(backup_id.to_owned()),
        created_unix_ns: now_unix_ns(),
    };
    write_pending(config_dir, &request)?;
    Ok(request)
}

/// Removes the pending request file. `Ok(true)` when a file was removed, `Ok(false)` when none was there.
pub(crate) fn clear_pending(config_dir: &Path) -> Result<bool, String> {
    let path = pending_path(config_dir);
    match fs::remove_file(&path) {
        Ok(()) => {
            sync_dir_best_effort(config_dir);
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn render_result(result: &PendingResult) -> Vec<u8> {
    let mut lines = vec![
        format!("version={FORMAT_VERSION}"),
        format!(
            "status={}",
            match &result.status {
                ResultStatus::Applied(_) => "applied",
                ResultStatus::Mismatch { .. } => "mismatch",
                ResultStatus::Failed { .. } => "failed",
            }
        ),
        format!("profile_id={}", result.profile_id),
        format!("action={}", result.action.as_str()),
        format!("backup_id={}", result.backup_id.as_deref().unwrap_or("")),
        format!("created_unix_ns={}", result.created_unix_ns),
        format!("active_profile_id={}", bounded_marked(&result.active_profile_id, 16, 16)),
        format!("active_profile_name={}", bounded_marked(&result.active_profile_name, MAX_NAME_CHARS, MAX_NAME_BYTES)),
    ];
    match &result.status {
        ResultStatus::Applied(AppliedOutcome::Backup(info)) => {
            lines.push(format!("result_backup_id={}", info.id));
            lines.push(format!("result_files={}", info.files));
            lines.push(format!("result_bytes={}", info.bytes));
            lines.push(format!("result_created_unix_ns={}", info.created_unix_ns));
            lines.push(format!("result_pinned={}", u8::from(info.pinned)));
        }
        ResultStatus::Applied(AppliedOutcome::Restore { backup_id, files, bytes, pre_restore }) => {
            lines.push(format!("restored_backup_id={backup_id}"));
            lines.push(format!("restored_files={files}"));
            lines.push(format!("restored_bytes={bytes}"));
            match pre_restore {
                Some(pre) => {
                    lines.push(format!("pre_restore_id={}", pre.id));
                    lines.push(format!("pre_restore_files={}", pre.files));
                    lines.push(format!("pre_restore_bytes={}", pre.bytes));
                    lines.push(format!("pre_restore_created_unix_ns={}", pre.created_unix_ns));
                    lines.push(format!("pre_restore_pinned={}", u8::from(pre.pinned)));
                }
                None => lines.push("pre_restore_id=".into()),
            }
        }
        ResultStatus::Mismatch { .. } => {}
        ResultStatus::Failed { error } => lines.push(format!("error={}", bounded_marked(error, MAX_ERROR_CHARS, MAX_ERROR_BYTES))),
    }
    let mut text = lines.join("\n");
    text.push('\n');
    text.into_bytes()
}

fn parse_result(text: &str) -> Result<PendingResult, String> {
    let mut fields = parse_fields(text)?;
    let version = fields.remove("version").ok_or_else(|| "missing version".to_owned())?;
    if version != FORMAT_VERSION {
        return Err(format!("unsupported version {version}"));
    }
    let status_text = fields.remove("status").ok_or_else(|| "missing status".to_owned())?;
    let profile_id = fields.remove("profile_id").ok_or_else(|| "missing profile_id".to_owned())?;
    let action_text = fields.remove("action").ok_or_else(|| "missing action".to_owned())?;
    let backup_raw = fields.remove("backup_id").ok_or_else(|| "missing backup_id".to_owned())?;
    let created_raw = fields.remove("created_unix_ns").ok_or_else(|| "missing created_unix_ns".to_owned())?;
    let active_profile_id = fields.remove("active_profile_id").ok_or_else(|| "missing active_profile_id".to_owned())?;
    let active_profile_name = fields.remove("active_profile_name").ok_or_else(|| "missing active_profile_name".to_owned())?;
    let parse_u64 = |name: &str, raw: &str| -> Result<u64, String> { raw.parse::<u64>().map_err(|_| format!("invalid {name}")) };
    let parse_u128 = |name: &str, raw: &str| -> Result<u128, String> {
        if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("invalid {name}"));
        }
        raw.parse::<u128>().map_err(|_| format!("{name} is out of range"))
    };
    let parse_bool = |name: &str, raw: &str| -> Result<bool, String> {
        match raw {
            "0" => Ok(false),
            "1" => Ok(true),
            _ => Err(format!("invalid {name}")),
        }
    };
    if status_text == "failed" {
        let error = fields.remove("error").ok_or_else(|| "missing error".to_owned())?;
        if error.is_empty() {
            return Err("empty error".into());
        }
        if let Some(extra) = fields.keys().next() {
            return Err(format!("unknown field {extra}"));
        }
        if !profiles::valid_id(&active_profile_id) {
            return Err(format!("invalid active_profile_id {active_profile_id}"));
        }
        if active_profile_name.is_empty() {
            return Err("empty active_profile_name".into());
        }
        let (action, backup_id, created_unix_ns) = if profile_id.is_empty() {
            // Detached sentinel written for an invalid pending file (no valid profile echo
            // exists): only the exact empty-echo shape is accepted.
            if action_text != "backup" || !backup_raw.is_empty() || created_raw != "0" {
                return Err("invalid failed result request echo".into());
            }
            (PendingAction::Backup, None, 0)
        } else {
            if !profiles::valid_id(&profile_id) {
                return Err(format!("invalid profile_id {profile_id}"));
            }
            let action = PendingAction::parse(&action_text).ok_or_else(|| format!("invalid action {action_text}"))?;
            let backup_id = match action {
                PendingAction::Backup => {
                    if !backup_raw.is_empty() {
                        return Err("backup result must not name a backup id".into());
                    }
                    None
                }
                PendingAction::Restore => {
                    if !save_recovery::valid_backup_id(&backup_raw) {
                        return Err(format!("invalid backup_id {backup_raw}"));
                    }
                    Some(backup_raw)
                }
            };
            let created_unix_ns = parse_u128("created_unix_ns", &created_raw)?;
            (action, backup_id, created_unix_ns)
        };
        return Ok(PendingResult {
            profile_id,
            action,
            backup_id,
            created_unix_ns,
            active_profile_id,
            active_profile_name,
            status: ResultStatus::Failed { error },
        });
    }
    if !profiles::valid_id(&profile_id) {
        return Err(format!("invalid profile_id {profile_id}"));
    }
    let action = PendingAction::parse(&action_text).ok_or_else(|| format!("invalid action {action_text}"))?;
    let backup_id = match action {
        PendingAction::Backup => {
            if !backup_raw.is_empty() {
                return Err("backup result must not name a backup id".into());
            }
            None
        }
        PendingAction::Restore => {
            if !save_recovery::valid_backup_id(&backup_raw) {
                return Err(format!("invalid backup_id {backup_raw}"));
            }
            Some(backup_raw)
        }
    };
    let created_unix_ns = parse_u128("created_unix_ns", &created_raw)?;
    if !profiles::valid_id(&active_profile_id) {
        return Err(format!("invalid active_profile_id {active_profile_id}"));
    }
    if active_profile_name.is_empty() {
        return Err("empty active_profile_name".into());
    }
    let status = match status_text.as_str() {
        "mismatch" => {
            if let Some(extra) = fields.keys().next() {
                return Err(format!("unknown field {extra}"));
            }
            ResultStatus::Mismatch { active_profile_id: active_profile_id.clone(), active_profile_name: active_profile_name.clone() }
        }
        "applied" => match action {
            PendingAction::Backup => {
                let id = fields.remove("result_backup_id").ok_or_else(|| "missing result_backup_id".to_owned())?;
                if !save_recovery::valid_backup_id(&id) {
                    return Err(format!("invalid result_backup_id {id}"));
                }
                let files = parse_u64("result_files", &fields.remove("result_files").ok_or_else(|| "missing result_files".to_owned())?)? as usize;
                let bytes = parse_u64("result_bytes", &fields.remove("result_bytes").ok_or_else(|| "missing result_bytes".to_owned())?)?;
                let created = parse_u128("result_created_unix_ns", &fields.remove("result_created_unix_ns").ok_or_else(|| "missing result_created_unix_ns".to_owned())?)?;
                let pinned = parse_bool("result_pinned", &fields.remove("result_pinned").ok_or_else(|| "missing result_pinned".to_owned())?)?;
                if let Some(extra) = fields.keys().next() {
                    return Err(format!("unknown field {extra}"));
                }
                ResultStatus::Applied(AppliedOutcome::Backup(BackupSummary { id, files, bytes, created_unix_ns: created, pinned }))
            }
            PendingAction::Restore => {
                let restored = fields.remove("restored_backup_id").ok_or_else(|| "missing restored_backup_id".to_owned())?;
                if !save_recovery::valid_backup_id(&restored) || Some(restored.as_str()) != backup_id.as_deref() {
                    return Err(format!("invalid restored_backup_id {restored}"));
                }
                let files = parse_u64("restored_files", &fields.remove("restored_files").ok_or_else(|| "missing restored_files".to_owned())?)? as usize;
                let bytes = parse_u64("restored_bytes", &fields.remove("restored_bytes").ok_or_else(|| "missing restored_bytes".to_owned())?)?;
                let pre_id = fields.remove("pre_restore_id").ok_or_else(|| "missing pre_restore_id".to_owned())?;
                let pre_restore = if pre_id.is_empty() {
                    None
                } else {
                    if !save_recovery::valid_backup_id(&pre_id) {
                        return Err(format!("invalid pre_restore_id {pre_id}"));
                    }
                    let pre_files = parse_u64("pre_restore_files", &fields.remove("pre_restore_files").ok_or_else(|| "missing pre_restore_files".to_owned())?)? as usize;
                    let pre_bytes = parse_u64("pre_restore_bytes", &fields.remove("pre_restore_bytes").ok_or_else(|| "missing pre_restore_bytes".to_owned())?)?;
                    let pre_created = parse_u128("pre_restore_created_unix_ns", &fields.remove("pre_restore_created_unix_ns").ok_or_else(|| "missing pre_restore_created_unix_ns".to_owned())?)?;
                    let pre_pinned = parse_bool("pre_restore_pinned", &fields.remove("pre_restore_pinned").ok_or_else(|| "missing pre_restore_pinned".to_owned())?)?;
                    Some(BackupSummary { id: pre_id, files: pre_files, bytes: pre_bytes, created_unix_ns: pre_created, pinned: pre_pinned })
                };
                if let Some(extra) = fields.keys().next() {
                    return Err(format!("unknown field {extra}"));
                }
                ResultStatus::Applied(AppliedOutcome::Restore { backup_id: restored, files, bytes, pre_restore })
            }
        },
        other => return Err(format!("invalid status {other}")),
    };
    Ok(PendingResult { profile_id, action, backup_id, created_unix_ns, active_profile_id, active_profile_name, status })
}

/// Reads and validates the last written result record, if any.
pub(crate) fn read_result(config_dir: &Path) -> Result<Option<PendingResult>, String> {
    let path = result_path(config_dir);
    match read_small(&path, MAX_RESULT_BYTES)? {
        None => Ok(None),
        Some(text) => parse_result(&text).map(Some),
    }
}

/// Writes the result record atomically (temp file + fsync + rename).
pub(crate) fn write_result(config_dir: &Path, result: &PendingResult) -> Result<(), String> {
    let bytes = render_result(result);
    atomic_write(&result_path(config_dir), &bytes, MAX_RESULT_BYTES)
}

/// Removes the result record, if present.
pub(crate) fn clear_result(config_dir: &Path) -> Result<(), String> {
    let path = result_path(config_dir);
    match fs::remove_file(&path) {
        Ok(()) => {
            sync_dir_best_effort(config_dir);
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn failed_result(request: Option<&PendingRequest>, error: &str, playing: &Profile) -> PendingResult {
    PendingResult {
        profile_id: request.map(|r| r.profile_id.clone()).unwrap_or_default(),
        action: request.map(|r| r.action).unwrap_or(PendingAction::Backup),
        backup_id: request.and_then(|r| r.backup_id.clone()),
        created_unix_ns: request.map(|r| r.created_unix_ns).unwrap_or(0),
        active_profile_id: playing.id.clone(),
        active_profile_name: playing.name.clone(),
        status: ResultStatus::Failed { error: error.to_owned() },
    }
}

fn profile_entry(shared_data: &Path, profile_id: &str) -> Result<save_recovery::ProfileSave, String> {
    save_recovery::profile_saves(shared_data)
        .into_iter()
        .find(|entry| entry.profile.id == profile_id)
        .ok_or_else(|| RecoveryError::ProfileNotFound(profile_id.to_owned()).to_string())
}

fn verify_created_backup(shared_data: &Path, profile_id: &str, info: &BackupInfo) -> Result<BackupSummary, String> {
    let entry = profile_entry(shared_data, profile_id)?;
    let verified = save_recovery::verify_backup(&entry.backups_dir, &info.id)
        .map_err(|error| format!("created backup failed verification: {error}"))?;
    if verified.id != info.id || verified.files != info.files || verified.bytes != info.bytes || verified.kind != BackupKind::Manual {
        return Err("created backup failed verification: manifest does not match the created backup".into());
    }
    Ok(BackupSummary::from(&verified))
}

fn verify_restore_outcome(shared_data: &Path, profile_id: &str, backup_id: &str, outcome: RestoreOutcome) -> Result<AppliedOutcome, String> {
    let entry = profile_entry(shared_data, profile_id)?;
    let verified = save_recovery::verify_backup(&entry.backups_dir, backup_id)
        .map_err(|error| format!("restored backup failed verification: {error}"))?;
    if outcome.backup_id != backup_id || outcome.files != verified.files || outcome.bytes != verified.bytes {
        return Err("restore outcome does not match the verified backup".into());
    }
    let pre_restore = match &outcome.pre_restore_backup {
        Some(info) => {
            let verified_pre = save_recovery::verify_backup(&entry.backups_dir, &info.id)
                .map_err(|error| format!("pre-restore backup failed verification: {error}"))?;
            if verified_pre.id != info.id || verified_pre.files != info.files || verified_pre.bytes != info.bytes {
                return Err("pre-restore backup failed verification: manifest does not match".into());
            }
            Some(BackupSummary::from(&verified_pre))
        }
        None => None,
    };
    Ok(AppliedOutcome::Restore { backup_id: backup_id.to_owned(), files: verified.files, bytes: verified.bytes, pre_restore })
}

fn apply_for_playing(config_dir: &Path, shared_data: &Path, playing: &Profile, request: &PendingRequest) -> Result<PendingDisposition, String> {
    let applied = match request.action {
        PendingAction::Backup => save_recovery::backup_profile(shared_data, &request.profile_id, BackupKind::Manual)
            .map_err(|error| error.to_string())
            .and_then(|info| verify_created_backup(shared_data, &request.profile_id, &info).map(AppliedOutcome::Backup)),
        PendingAction::Restore => {
            let backup_id = request.backup_id.as_deref().unwrap_or("");
            save_recovery::restore_profile(shared_data, &request.profile_id, backup_id)
                .map_err(|error| error.to_string())
                .and_then(|outcome| verify_restore_outcome(shared_data, &request.profile_id, backup_id, outcome))
        }
    };
    match applied {
        Ok(outcome) => {
            let result = PendingResult {
                profile_id: request.profile_id.clone(),
                action: request.action,
                backup_id: request.backup_id.clone(),
                created_unix_ns: request.created_unix_ns,
                active_profile_id: playing.id.clone(),
                active_profile_name: playing.name.clone(),
                status: ResultStatus::Applied(outcome),
            };
            if let Err(error) = write_result(config_dir, &result) {
                return Err(format!("the request was applied but its outcome could not be recorded: {error}"));
            }
            if let Err(error) = clear_pending(config_dir) {
                let failed = failed_result(Some(request), &format!("the request was applied but the queued request file could not be cleared: {error}"), playing);
                let _ = write_result(config_dir, &failed);
                return Err(failed_error(&failed));
            }
            Ok(PendingDisposition::Applied(result))
        }
        Err(error) => {
            let result = failed_result(Some(request), &error, playing);
            if let Err(write_error) = write_result(config_dir, &result) {
                tracing::warn!("save request: failed outcome could not be recorded: {write_error}");
            }
            Err(error)
        }
    }
}

fn failed_error(result: &PendingResult) -> String {
    match &result.status {
        ResultStatus::Failed { error } => error.clone(),
        _ => "queued save request failed".into(),
    }
}

/// Applies the pending request (if any) before the session guard is acquired.
///
/// - No pending file: clears a stale result record and returns [`PendingDisposition::None`].
/// - Invalid/oversized/corrupt pending: fails closed, preserves the file, records the failure.
/// - Valid request for another profile: does not apply, leaves it pending, records the mismatch
///   and lets the launch continue.
/// - Valid request for the playing profile: calls the N4 API, verifies its result, records the
///   applied outcome, then clears the pending file. Any failure preserves the pending file.
pub(crate) fn apply_before_session(config_dir: &Path, shared_data: &Path, playing: &Profile) -> Result<PendingDisposition, String> {
    match read_pending(config_dir) {
        PendingRead::Missing => {
            let _ = clear_result(config_dir);
            Ok(PendingDisposition::None)
        }
        PendingRead::Invalid(error) => {
            let result = failed_result(None, &format!("invalid queued save request: {error}"), playing);
            if let Err(write_error) = write_result(config_dir, &result) {
                tracing::warn!("save request: invalid-request outcome could not be recorded: {write_error}");
            }
            Err(format!("invalid queued save request: {error}"))
        }
        PendingRead::Valid(request) => {
            if request.profile_id != playing.id {
                let result = PendingResult {
                    profile_id: request.profile_id.clone(),
                    action: request.action,
                    backup_id: request.backup_id.clone(),
                    created_unix_ns: request.created_unix_ns,
                    active_profile_id: playing.id.clone(),
                    active_profile_name: playing.name.clone(),
                    status: ResultStatus::Mismatch { active_profile_id: playing.id.clone(), active_profile_name: playing.name.clone() },
                };
                if let Err(error) = write_result(config_dir, &result) {
                    tracing::warn!("save request: mismatch notice could not be written: {error}");
                }
                Ok(PendingDisposition::SkippedMismatch(result))
            } else {
                apply_for_playing(config_dir, shared_data, playing, &request)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::{profiles, save_recovery::{self, BackupKind}, TEST_ROOT_LOCK};
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Scratch {
        root: PathBuf,
        data: PathBuf,
        config: PathBuf,
        game: PathBuf,
    }

    impl Scratch {
        fn new(name: &str) -> Self {
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("indica-save-pending-{name}-{}-{seq}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let data = root.join("data");
            let config = root.join("config");
            let game = root.join("game");
            fs::create_dir_all(data.join("saves")).unwrap();
            fs::create_dir_all(data.join("storage")).unwrap();
            fs::create_dir_all(&config).unwrap();
            fs::create_dir_all(&game).unwrap();
            Self { root, data, config, game }
        }

        fn seed(&self, label: &str) {
            put(&self.data.join("saves/slot.dat"), format!("{label} save").as_bytes());
            put(&self.data.join("storage/cache.dat"), format!("{label} storage").as_bytes());
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.data.join(rel)
        }
    }

    impl Drop for Scratch {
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

    fn temp_files(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect()
    }

    #[test]
    fn pending_file_is_versioned_atomic_round_trips_and_rejects_corrupt_oversize_invalid() {
        let t = Scratch::new("file");
        assert_eq!(read_pending(&t.config), PendingRead::Missing);
        let request = queue_backup(&t.config, "main").unwrap();
        assert!(request.created_unix_ns > 0);
        let bytes = fs::read(t.config.join(PENDING_FILE)).unwrap();
        assert!(bytes.len() <= MAX_PENDING_BYTES as usize);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.starts_with("version=1\n"));
        assert!(text.contains("profile_id=main\naction=backup\nbackup_id=\n"));
        assert!(temp_files(&t.config).is_empty(), "atomic write leaves no temp file");
        assert_eq!(read_pending(&t.config), PendingRead::Valid(request.clone()));

        // Overwrite atomically with a restore request.
        let restore = queue_restore(&t.config, "p2", "manual-0123456789abcdef").unwrap();
        assert_eq!(read_pending(&t.config), PendingRead::Valid(restore.clone()));
        assert!(temp_files(&t.config).is_empty());
        let rendered = render_result(&PendingResult {
            profile_id: restore.profile_id.clone(),
            action: restore.action,
            backup_id: restore.backup_id.clone(),
            created_unix_ns: restore.created_unix_ns,
            active_profile_id: "main".into(),
            active_profile_name: "Player 1".into(),
            status: ResultStatus::Mismatch { active_profile_id: "main".into(), active_profile_name: "Player 1".into() },
        });
        let parsed = parse_result(std::str::from_utf8(&rendered).unwrap()).unwrap();
        assert!(parsed.matches_request(&restore));
        assert_eq!(parsed.active_profile_id, "main");

        // Invalid requests are never written.
        let bad = PendingRequest { profile_id: "../outside".into(), action: PendingAction::Backup, backup_id: None, created_unix_ns: 1 };
        assert!(write_pending(&t.config, &bad).is_err());
        assert_eq!(read_pending(&t.config), PendingRead::Valid(restore.clone()));
        let bad = PendingRequest { profile_id: "main".into(), action: PendingAction::Restore, backup_id: Some("../x".into()), created_unix_ns: 1 };
        assert!(write_pending(&t.config, &bad).is_err());
        let bad = PendingRequest { profile_id: "main".into(), action: PendingAction::Backup, backup_id: Some("manual-1".into()), created_unix_ns: 1 };
        assert!(write_pending(&t.config, &bad).is_err());

        let path = t.config.join(PENDING_FILE);
        for (name, body) in [
            ("garbage", b"not a pending file".to_vec()),
            ("empty", Vec::new()),
            ("version", b"version=2\nprofile_id=main\naction=backup\nbackup_id=\ncreated_unix_ns=1\n".to_vec()),
            ("unknown", b"version=1\nprofile_id=main\naction=backup\nbackup_id=\ncreated_unix_ns=1\nextra=1\n".to_vec()),
            ("duplicate", b"version=1\nprofile_id=main\nprofile_id=main\naction=backup\nbackup_id=\ncreated_unix_ns=1\n".to_vec()),
            ("profile", b"version=1\nprofile_id=p9999\naction=backup\nbackup_id=\ncreated_unix_ns=1\n".to_vec()),
            ("action", b"version=1\nprofile_id=main\naction=delete\nbackup_id=\ncreated_unix_ns=1\n".to_vec()),
            ("restore_no_id", b"version=1\nprofile_id=main\naction=restore\nbackup_id=\ncreated_unix_ns=1\n".to_vec()),
            ("time", b"version=1\nprofile_id=main\naction=backup\nbackup_id=\ncreated_unix_ns=-1\n".to_vec()),
            ("newline", b"version=1\nprofile_id=main\naction=backup\nbackup_id=\ncreated_unix_ns=1\n\n".to_vec()),
            ("utf8", vec![0xff, 0xfe, 0x00]),
        ] {
            fs::write(&path, &body).unwrap();
            let got = read_pending(&t.config);
            assert!(matches!(got, PendingRead::Invalid(_)), "{name}: {got:?}");
            assert_eq!(read(&path), body, "{name}: rejected file must be preserved");
        }
        // Oversize file is rejected by size before parsing.
        let big = vec![b'a'; (MAX_PENDING_BYTES + 1) as usize];
        fs::write(&path, &big).unwrap();
        match read_pending(&t.config) {
            PendingRead::Invalid(error) => assert!(error.contains("too large"), "{error}"),
            other => panic!("expected invalid, got {other:?}"),
        }
        // A directory where the file should be is rejected, and clearing it fails safely.
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(matches!(read_pending(&t.config), PendingRead::Invalid(_)));
        assert!(clear_pending(&t.config).is_err());
        assert!(path.is_dir());
        fs::remove_dir(&path).unwrap();
        assert_eq!(read_pending(&t.config), PendingRead::Missing);
        assert_eq!(clear_pending(&t.config), Ok(false));
    }

    #[test]
    fn queued_backup_is_applied_before_session_guard_and_cleared_only_after_verified_success() {
        let _serial = TEST_ROOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let t = Scratch::new("apply-backup");
        t.seed("live");
        let request = queue_backup(&t.config, "main").unwrap();
        let own = crate::player::begins_for(&t.data, &t.game, Some(&t.config), Some("main")).expect("queued backup start");
        assert_eq!(own, t.data);
        assert_eq!(read_pending(&t.config), PendingRead::Missing, "pending cleared after verified success");
        let result = read_result(&t.config).unwrap().expect("applied result record");
        assert!(result.matches_request(&request));
        let ResultStatus::Applied(AppliedOutcome::Backup(info)) = &result.status else {
            panic!("expected applied backup, got {:?}", result.status);
        };
        let verified = save_recovery::verify_backup(&t.data.join(save_recovery::BACKUP_DIR), &info.id).unwrap();
        assert_eq!((verified.id.as_str(), verified.files, verified.bytes, verified.kind), (info.id.as_str(), 2, info.bytes, BackupKind::Manual));
        assert_eq!(verified.files, 2);
        assert!(save_recovery::backups(&t.data.join(save_recovery::BACKUP_DIR)).unwrap().iter().any(|b| b.id == info.id && b.kind == BackupKind::Manual));
        // Session guard is active after begins_for, and session_end releases it.
        assert!(t.path(".save-recovery/active").exists());
        assert!(matches!(save_recovery::session_end(false), Some(Ok(None))));
        assert!(!t.path(".save-recovery/active").exists());
        assert_eq!(read_result(&t.config).unwrap(), Some(result));
    }

    #[test]
    fn queued_restore_is_applied_before_session_guard_with_pre_restore_backup_and_outcome() {
        let _serial = TEST_ROOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let t = Scratch::new("apply-restore");
        t.seed("original");
        let snapshot = save_recovery::create_backup(&t.data, &t.data.join(save_recovery::BACKUP_DIR), BackupKind::Manual).unwrap();
        put(&t.data.join("saves/slot.dat"), b"changed save");
        put(&t.data.join("storage/cache.dat"), b"changed storage");
        let restore = queue_restore(&t.config, "main", &snapshot.id).unwrap();
        let own = crate::player::begins_for(&t.data, &t.game, Some(&t.config), Some("main")).expect("queued restore start");
        assert_eq!(own, t.data);
        assert_eq!(read(&t.data.join("saves/slot.dat")), b"original save");
        assert_eq!(read(&t.data.join("storage/cache.dat")), b"original storage");
        assert_eq!(read_pending(&t.config), PendingRead::Missing);
        let result = read_result(&t.config).unwrap().expect("applied result");
        assert!(result.matches_request(&restore));
        let ResultStatus::Applied(AppliedOutcome::Restore { backup_id, files, bytes, pre_restore }) = &result.status else {
            panic!("expected applied restore, got {:?}", result.status);
        };
        assert_eq!((backup_id.as_str(), *files, *bytes), (snapshot.id.as_str(), snapshot.files, snapshot.bytes));
        let pre = pre_restore.as_ref().expect("pre-restore backup summary");
        let verified_pre = save_recovery::verify_backup(&t.data.join(save_recovery::BACKUP_DIR), &pre.id).unwrap();
        assert_eq!(verified_pre.kind, BackupKind::PreRestore);
        assert_eq!(verified_pre.files, 2);
        assert_eq!(read(&t.data.join(save_recovery::BACKUP_DIR).join(&pre.id).join("data/saves/slot.dat")), b"changed save");
        assert!(t.path(".save-recovery/active").exists());
        assert!(matches!(save_recovery::session_end(false), Some(Ok(None))));
        assert!(!t.path(".save-recovery/active").exists());
    }

    #[test]
    fn profile_mismatch_skips_without_aborting_and_leaves_pending_queued() {
        let _serial = TEST_ROOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let t = Scratch::new("mismatch");
        t.seed("main");
        let second = profiles::add(&t.data).unwrap().unwrap();
        let p2 = profiles::folder(&t.data, &second.id);
        fs::create_dir_all(p2.join("saves")).unwrap();
        fs::write(p2.join("saves/slot.dat"), b"p2 save").unwrap();
        let snapshot = save_recovery::create_backup(&p2, &p2.join(save_recovery::BACKUP_DIR), BackupKind::Manual).unwrap();
        fs::write(p2.join("saves/slot.dat"), b"p2 changed").unwrap();
        let request = queue_restore(&t.config, &second.id, &snapshot.id).unwrap();

        let own = crate::player::begins_for(&t.data, &t.game, Some(&t.config), Some("main")).expect("mismatch must not abort launch");
        assert_eq!(own, t.data);
        assert_eq!(read_pending(&t.config), PendingRead::Valid(request.clone()), "pending left intact");
        assert_eq!(read(&p2.join("saves/slot.dat")), b"p2 changed", "other profile untouched");
        let result = read_result(&t.config).unwrap().expect("mismatch result");
        assert!(result.matches_request(&request));
        assert_eq!(result.active_profile_id, "main");
        assert_eq!(result.active_profile_name, "Player 1");
        assert!(matches!(result.status, ResultStatus::Mismatch { .. }));
        assert!(t.path(".save-recovery/active").exists());
        assert!(matches!(save_recovery::session_end(false), Some(Ok(None))));

        // A deleted target profile still yields a mismatch, keeps the pending file intact and does not abort.
        assert!(profiles::remove(&t.data, &second.id).unwrap());
        let own = crate::player::begins_for(&t.data, &t.game, Some(&t.config), Some("main")).expect("deleted target must not abort");
        assert_eq!(own, t.data);
        assert_eq!(read_pending(&t.config), PendingRead::Valid(request));
        assert!(matches!(read_result(&t.config).unwrap().unwrap().status, ResultStatus::Mismatch { .. }));
        assert!(matches!(save_recovery::session_end(false), Some(Ok(None))));
    }

    #[test]
    fn failure_for_restore_and_backup_preserves_pending_aborts_and_leaves_no_guard() {
        let _serial = TEST_ROOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Queued restore with a corrupt/partial backup fails closed and preserves the pending file.
        let t = Scratch::new("fail-restore");
        t.seed("live");
        let snapshot = save_recovery::create_backup(&t.data, &t.data.join(save_recovery::BACKUP_DIR), BackupKind::Manual).unwrap();
        fs::write(t.data.join(save_recovery::BACKUP_DIR).join(&snapshot.id).join("manifest"), "corrupt").unwrap();
        let request = queue_restore(&t.config, "main", &snapshot.id).unwrap();
        let error = crate::player::begins_for(&t.data, &t.game, Some(&t.config), Some("main")).expect_err("corrupt backup must abort");
        assert!(error.contains("save request refused to start"), "{error}");
        assert_eq!(read_pending(&t.config), PendingRead::Valid(request.clone()));
        assert_eq!(read(&t.path("saves/slot.dat")), b"live save", "live save unchanged");
        assert!(!t.path(".save-recovery/active").exists(), "no session guard acquired on failure");
        assert!(save_recovery::session_end(false).is_none());
        let result = read_result(&t.config).unwrap().expect("failed result");
        assert!(result.matches_request(&request));
        assert!(matches!(result.status, ResultStatus::Failed { .. }));

        // Discard clears pending then continues launch without applying anything.
        assert_eq!(clear_pending(&t.config), Ok(true));
        let own = crate::player::begins_for(&t.data, &t.game, Some(&t.config), Some("main")).expect("discard then continue");
        assert_eq!(own, t.data);
        assert_eq!(read_pending(&t.config), PendingRead::Missing);
        assert_eq!(read_result(&t.config).unwrap(), None, "stale failure result cleared when the next launch has no pending request");
        assert!(t.path(".save-recovery/active").exists());
        assert!(matches!(save_recovery::session_end(false), Some(Ok(None))));

        // Queued backup with a backup store blocked by a file fails closed and preserves pending.
        let t = Scratch::new("fail-backup");
        t.seed("live");
        fs::write(t.data.join(save_recovery::BACKUP_DIR), b"blocked by a file").unwrap();
        let request = queue_backup(&t.config, "main").unwrap();
        let error = crate::player::begins_for(&t.data, &t.game, Some(&t.config), Some("main")).expect_err("blocked backup store must abort");
        assert!(error.contains("save request refused to start"), "{error}");
        assert_eq!(read_pending(&t.config), PendingRead::Valid(request.clone()));
        assert!(matches!(read_result(&t.config).unwrap().unwrap().status, ResultStatus::Failed { .. }));
        assert!(!t.path(".save-recovery/active").exists());
        assert!(save_recovery::session_end(false).is_none());

        // An existing active-session marker is never weakened: the N4 API refuses the queued apply.
        let t = Scratch::new("fail-guard");
        t.seed("live");
        let marker_dir = t.path(".save-recovery");
        fs::create_dir_all(&marker_dir).unwrap();
        let marker = marker_dir.join("active");
        fs::write(&marker, format!("pid={}\ntoken=other-session\n", std::process::id())).unwrap();
        let marker_bytes = fs::read(&marker).unwrap();
        let request = queue_backup(&t.config, "main").unwrap();
        let error = crate::player::begins_for(&t.data, &t.game, Some(&t.config), Some("main")).expect_err("active guard must refuse queued apply");
        assert!(error.contains("save request refused to start"), "{error}");
        assert_eq!(read(&marker), marker_bytes, "existing marker untouched");
        assert_eq!(read_pending(&t.config), PendingRead::Valid(request));
        assert_eq!(read(&t.path("saves/slot.dat")), b"live save");
        assert!(save_recovery::session_end(false).is_none());
    }

    #[test]
    fn invalid_pending_fails_closed_preserves_file_and_discard_clears_it() {
        let _serial = TEST_ROOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let t = Scratch::new("invalid");
        t.seed("live");
        let path = t.config.join(PENDING_FILE);
        let corrupt = b"version=1\nprofile_id=main\naction=restore\nbackup_id=../escape\ncreated_unix_ns=9\n".to_vec();
        fs::write(&path, &corrupt).unwrap();
        let error = crate::player::begins_for(&t.data, &t.game, Some(&t.config), Some("main")).expect_err("invalid pending must abort");
        assert!(error.contains("save request refused to start"), "{error}");
        assert!(error.contains("invalid queued save request"), "{error}");
        assert_eq!(read(&path), corrupt, "invalid pending file preserved for explicit discard");
        assert_eq!(read(&t.path("saves/slot.dat")), b"live save");
        assert!(!t.path(".save-recovery/active").exists());
        assert!(matches!(read_result(&t.config).unwrap().unwrap().status, ResultStatus::Failed { .. }));

        // Oversize pending is rejected safely the same way.
        let big = vec![b'x'; (MAX_PENDING_BYTES + 1) as usize];
        fs::write(&path, &big).unwrap();
        assert!(crate::player::begins_for(&t.data, &t.game, Some(&t.config), Some("main")).is_err());
        assert_eq!(read(&path), big);

        // Explicit discard clears the file, then the launch continues normally (no apply).
        assert_eq!(clear_pending(&t.config), Ok(true));
        let own = crate::player::begins_for(&t.data, &t.game, Some(&t.config), Some("main")).expect("continue after discard");
        assert_eq!(own, t.data);
        assert_eq!(read_result(&t.config).unwrap(), None);
        assert!(matches!(save_recovery::session_end(false), Some(Ok(None))));
    }

    #[test]
    fn result_record_handles_long_multibyte_names_and_errors_within_widened_bound() {
        let t = Scratch::new("long-result");
        let request = PendingRequest {
            profile_id: "main".into(),
            action: PendingAction::Restore,
            backup_id: Some("manual-0123456789abcdef".into()),
            created_unix_ns: 1_790_000_000_000_000_000,
        };
        // Near the old 1024-B cap: 64 CJK name chars (192 B) + 240 CJK error chars (720 B).
        let long_name = "汉".repeat(64);
        let long_error = "错".repeat(240);
        let failed = PendingResult {
            profile_id: "main".into(),
            action: PendingAction::Restore,
            backup_id: Some("manual-0123456789abcdef".into()),
            created_unix_ns: request.created_unix_ns,
            active_profile_id: "main".into(),
            active_profile_name: long_name.clone(),
            status: ResultStatus::Failed { error: long_error.clone() },
        };
        let rendered = render_result(&failed);
        assert!(rendered.len() > 1024, "fixture must exceed old 1024-B cap: {}", rendered.len());
        assert!(rendered.len() as u64 <= MAX_RESULT_BYTES);
        write_result(&t.config, &failed).unwrap();
        let read = read_result(&t.config).unwrap().unwrap();
        let ResultStatus::Failed { error } = &read.status else { panic!("failed result") };
        assert_eq!(error, &long_error);
        assert_eq!(read.active_profile_name, long_name);
        assert!(read.matches_request(&request));

        // Over field budgets: UTF-8 char-boundary truncation with explicit marker, never invalid UTF-8.
        let over = PendingResult {
            profile_id: "main".into(),
            action: PendingAction::Restore,
            backup_id: Some("manual-0123456789abcdef".into()),
            created_unix_ns: request.created_unix_ns,
            active_profile_id: "main".into(),
            active_profile_name: "名".repeat(100),
            status: ResultStatus::Failed { error: "字".repeat(400) },
        };
        write_result(&t.config, &over).unwrap();
        let bytes = fs::read(t.config.join(RESULT_FILE)).unwrap();
        assert!(bytes.len() as u64 <= MAX_RESULT_BYTES);
        assert!(std::str::from_utf8(&bytes).is_ok());
        let read = read_result(&t.config).unwrap().unwrap();
        assert!(read.active_profile_name.ends_with(TRUNCATION_MARKER), "{}", read.active_profile_name);
        assert!(read.active_profile_name.len() <= MAX_NAME_BYTES);
        let ResultStatus::Failed { error } = &read.status else { panic!("failed result") };
        assert!(error.ends_with(TRUNCATION_MARKER), "{error}");
        assert!(error.chars().count() <= MAX_ERROR_CHARS);
        assert!(error.len() <= MAX_ERROR_BYTES);
        // Count of characters before the marker stays on a char boundary (valid UTF-8 string).
        assert!(error.trim_end_matches(TRUNCATION_MARKER).chars().all(|ch| ch == '字'));

        // Worst-case applied restore with maximum ids and multibyte name fits the widened bound.
        let long_id = format!("manual-{}", "a".repeat(153));
        assert_eq!(long_id.len(), 160);
        let pre_id = format!("pre-{}", "b".repeat(156));
        assert_eq!(pre_id.len(), 160);
        let worst = PendingResult {
            profile_id: "p123".into(),
            action: PendingAction::Restore,
            backup_id: Some(long_id.clone()),
            created_unix_ns: u128::MAX,
            active_profile_id: "p123".into(),
            active_profile_name: "汉".repeat(64),
            status: ResultStatus::Applied(AppliedOutcome::Restore {
                backup_id: long_id,
                files: usize::MAX,
                bytes: u64::MAX,
                pre_restore: Some(BackupSummary { id: pre_id, files: usize::MAX, bytes: u64::MAX, created_unix_ns: u128::MAX, pinned: true }),
            }),
        };
        let bytes = render_result(&worst);
        assert!(bytes.len() as u64 <= MAX_RESULT_BYTES, "worst-case {} <= {}", bytes.len(), MAX_RESULT_BYTES);
        write_result(&t.config, &worst).unwrap();
        assert!(read_result(&t.config).unwrap().is_some());
    }

    #[test]
    fn failed_result_validation_matches_schema_and_long_multibyte_profile_failure_records() {
        let _serial = TEST_ROOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let t = Scratch::new("long-failure");
        let mut listed = profiles::load(&t.data);
        let mut main = listed.remove(0);
        main.name = "测试名字很长很长很长很长很长".chars().take(16).collect();
        let expected_name = main.name.clone();
        profiles::save(&t.data, &[main]).unwrap();
        t.seed("live");
        // Invalid pending failure record with a long multibyte active profile name writes/reads.
        let path = t.config.join(PENDING_FILE);
        fs::write(&path, b"not a pending request").unwrap();
        let error = crate::player::begins_for(&t.data, &t.game, Some(&t.config), Some("main")).expect_err("invalid pending aborts");
        assert!(error.contains("invalid queued save request"), "{error}");
        assert_eq!(read(&path), b"not a pending request");
        let result = read_result(&t.config).unwrap().expect("invalid-pending failure record written");
        assert!(matches!(result.status, ResultStatus::Failed { .. }));
        assert_eq!(result.active_profile_id, "main");
        assert_eq!(result.active_profile_name, expected_name);
        assert!(result.active_profile_name.chars().any(|ch| ch >= '\u{4e00}'));
        assert_eq!(result.profile_id, "");

        // Queued restore failure for a profile with a long multibyte name still records the
        // failed outcome (no silent `let _ = write_result` data loss path) and preserves pending.
        let second = profiles::add(&t.data).unwrap().unwrap();
        let long_name: String = "错".repeat(16);
        assert!(profiles::rename(&t.data, &second.id, &long_name).unwrap());
        let t2 = Scratch::new("long-failure2");
        fs::create_dir_all(profiles::folder(&t2.data, &second.id).join("saves")).unwrap();
        put(&profiles::folder(&t2.data, &second.id).join("saves/slot.dat"), b"p2 save");
        profiles::save(&t2.data, &profiles::load(&t.data)).unwrap();
        let snapshot = save_recovery::create_backup(
            &profiles::folder(&t2.data, &second.id),
            &profiles::folder(&t2.data, &second.id).join(save_recovery::BACKUP_DIR),
            BackupKind::Manual,
        )
        .unwrap();
        fs::write(profiles::folder(&t2.data, &second.id).join(save_recovery::BACKUP_DIR).join(&snapshot.id).join("manifest"), "corrupt").unwrap();
        let request = queue_restore(&t2.config, &second.id, &snapshot.id).unwrap();
        let error = crate::player::begins_for(&t2.data, &t2.game, Some(&t2.config), Some(&second.id)).expect_err("corrupt backup aborts");
        assert!(error.contains("save request refused to start"), "{error}");
        assert_eq!(read_pending(&t2.config), PendingRead::Valid(request));
        assert!(!profiles::folder(&t2.data, &second.id).join(".save-recovery/active").exists());
        let result = read_result(&t2.config).unwrap().expect("failed result recorded");
        assert!(matches!(result.status, ResultStatus::Failed { .. }));
        assert_eq!(result.active_profile_name, long_name);
        assert_eq!(result.profile_id, second.id);

        // Schema validation of failed result echoes (invalid fields rejected safely).
        let base = |profile: &str, action: &str, backup: &str, created: &str, active: &str, name: &str, error: &str| {
            format!(
                "version=1\nstatus=failed\nprofile_id={profile}\naction={action}\nbackup_id={backup}\ncreated_unix_ns={created}\nactive_profile_id={active}\nactive_profile_name={name}\nerror={error}\n"
            )
        };
        assert!(parse_result(&base("", "backup", "", "0", "main", "Player 1", "invalid queued save request: bad")).is_ok());
        for text in [
            base("", "restore", "manual-1", "0", "main", "Player 1", "bad"),
            base("", "backup", "manual-1", "0", "main", "Player 1", "bad"),
            base("main", "restore", "", "1", "main", "Player 1", "bad"),
            base("main", "restore", "../x", "1", "main", "Player 1", "bad"),
            base("main", "backup", "manual-1", "1", "main", "Player 1", "bad"),
            base("../x", "backup", "", "1", "main", "Player 1", "bad"),
            base("p9999", "backup", "", "1", "main", "Player 1", "bad"),
            base("main", "backup", "", "1", "p9999", "Player 1", "bad"),
            base("main", "backup", "", "1", "main", "", "bad"),
            base("main", "backup", "", "1", "main", "Player 1", ""),
            base("main", "delete", "", "1", "main", "Player 1", "bad"),
            base("main", "backup", "", "12x", "main", "Player 1", "bad"),
        ] {
            assert!(parse_result(&text).is_err(), "invalid failed result must be rejected: {text}");
        }
        // Deleted/renamed valid-form pNNN ids are accepted in failed and mismatch results.
        assert!(parse_result(&base("p123", "restore", "manual-1", "9", "main", "Player 1", "disk full")).is_ok());
        let mismatch = "version=1\nstatus=mismatch\nprofile_id=p123\naction=restore\nbackup_id=manual-1\ncreated_unix_ns=9\nactive_profile_id=main\nactive_profile_name=Player 1\n";
        assert!(parse_result(mismatch).is_ok());
    }

    #[test]
    fn queue_helpers_validate_profile_and_backup_ids() {
        let t = Scratch::new("validate");
        assert!(queue_backup(&t.config, "../x").is_err());
        assert!(queue_backup(&t.config, "benchmark").is_err());
        assert!(queue_restore(&t.config, "main", "../x").is_err());
        assert!(queue_restore(&t.config, "main", "").is_err());
        assert_eq!(read_pending(&t.config), PendingRead::Missing);
        assert!(queue_backup(&t.config, "p123").is_ok());
        assert!(queue_restore(&t.config, "main", "manual-1").is_ok());
    }
}
