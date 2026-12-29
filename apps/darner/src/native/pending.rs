//! Launcher-side view of the queued save-management request (Option A).
//!
//! The game applies a queued request in `player::begins` before `session_start` acquires the
//! save-recovery guard. The launcher reads the same small versioned pending file under the
//! isolated root's config area (`<root>\config\save-pending.txt`) so it can show pending and
//! outcome status in the Indica preparation/launch window even on the fast path, show a mismatch
//! notice, and offer Discard pending and continue / Retry / Quit on failure. The result record
//! (`save-pending-result.txt`, same directory) is written by the game; the pending file is
//! cleared by the game only after verified success.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use darner_hle::profiles::Profile;

pub(crate) const PENDING_FILE: &str = "save-pending.txt";
pub(crate) const RESULT_FILE: &str = "save-pending-result.txt";
pub(crate) const MAX_PENDING_BYTES: u64 = 512;
pub(crate) const MAX_RESULT_BYTES: u64 = 1024;
const FORMAT_VERSION: &str = "1";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PendingAction {
    Backup,
    Restore,
}

impl PendingAction {
    #[cfg(test)]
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

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct PendingRequest {
    pub(crate) profile_id: String,
    pub(crate) action: PendingAction,
    pub(crate) backup_id: Option<String>,
    pub(crate) created_unix_ns: u128,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum PendingRead {
    Missing,
    Valid(PendingRequest),
    Invalid(String),
}

impl PendingRead {
    pub(crate) fn requires_prompt(&self) -> bool {
        !matches!(self, Self::Missing)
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

pub(crate) fn pending_path(config_dir: &Path) -> PathBuf {
    config_dir.join(PENDING_FILE)
}

pub(crate) fn result_path(config_dir: &Path) -> PathBuf {
    config_dir.join(RESULT_FILE)
}

fn valid_profile_id(id: &str) -> bool {
    id == "main" || (id.len() <= 4 && id.strip_prefix('p').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
}

fn valid_backup_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 160 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn sync_dir_best_effort(path: &Path) {
    if let Ok(dir) = File::open(path) {
        let _ = dir.sync_all();
    }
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

fn parse_pending(text: &str) -> Result<PendingRequest, String> {
    let mut fields = parse_fields(text)?;
    let version = fields.remove("version").ok_or_else(|| "missing version".to_owned())?;
    if version != FORMAT_VERSION {
        return Err(format!("unsupported version {version}"));
    }
    let profile_id = fields.remove("profile_id").ok_or_else(|| "missing profile_id".to_owned())?;
    if !valid_profile_id(&profile_id) {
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
            if !valid_backup_id(&backup_raw) {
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
    Ok(PendingRequest { profile_id, action, backup_id, created_unix_ns })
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

/// Removes the pending request file. `Ok(true)` when removed, `Ok(false)` when absent.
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
        if let Some(extra) = fields.keys().next() {
            return Err(format!("unknown field {extra}"));
        }
        let action = PendingAction::parse(&action_text).unwrap_or(PendingAction::Backup);
        let backup_id = (!backup_raw.is_empty()).then_some(backup_raw);
        let created_unix_ns = created_raw.parse::<u128>().unwrap_or(0);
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
    if !valid_profile_id(&profile_id) {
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
            if !valid_backup_id(&backup_raw) {
                return Err(format!("invalid backup_id {backup_raw}"));
            }
            Some(backup_raw)
        }
    };
    let created_unix_ns = parse_u128("created_unix_ns", &created_raw)?;
    if !valid_profile_id(&active_profile_id) {
        return Err(format!("invalid active_profile_id {active_profile_id}"));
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
                if !valid_backup_id(&id) {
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
                if !valid_backup_id(&restored) || Some(restored.as_str()) != backup_id.as_deref() {
                    return Err(format!("invalid restored_backup_id {restored}"));
                }
                let files = parse_u64("restored_files", &fields.remove("restored_files").ok_or_else(|| "missing restored_files".to_owned())?)? as usize;
                let bytes = parse_u64("restored_bytes", &fields.remove("restored_bytes").ok_or_else(|| "missing restored_bytes".to_owned())?)?;
                let pre_id = fields.remove("pre_restore_id").ok_or_else(|| "missing pre_restore_id".to_owned())?;
                let pre_restore = if pre_id.is_empty() {
                    None
                } else {
                    if !valid_backup_id(&pre_id) {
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

/// Reads and validates the game's result record, if present.
pub(crate) fn read_result(config_dir: &Path) -> Result<Option<PendingResult>, String> {
    let path = result_path(config_dir);
    match read_small(&path, MAX_RESULT_BYTES)? {
        None => Ok(None),
        Some(text) => parse_result(&text).map(Some),
    }
}

#[cfg(test)]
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

#[cfg(test)]
fn render_result(result: &PendingResult) -> Vec<u8> {
    let clean = |text: &str, max: usize| -> String {
        let mut out = String::new();
        let mut space = false;
        for ch in text.chars() {
            let ch = if ch.is_control() { ' ' } else { ch };
            if ch == ' ' {
                if space {
                    continue;
                }
                space = true;
            } else {
                space = false;
            }
            out.push(ch);
        }
        out.trim().chars().take(max).collect()
    };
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
        format!("active_profile_id={}", clean(&result.active_profile_id, 16)),
        format!("active_profile_name={}", clean(&result.active_profile_name, 64)),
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
        ResultStatus::Failed { error } => lines.push(format!("error={}", clean(error, 240))),
    }
    let mut text = lines.join("\n");
    text.push('\n');
    text.into_bytes()
}

#[cfg(test)]
fn atomic_write(path: &Path, bytes: &[u8], max_bytes: u64) -> Result<(), String> {
    if bytes.len() as u64 > max_bytes {
        return Err(format!("state would exceed {max_bytes} bytes"));
    }
    let parent = path.parent().ok_or_else(|| "state file has no folder".to_owned())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("state");
    let tmp = parent.join(format!(".{name}.{}.tmp", std::process::id()));
    let written = fs::write(&tmp, bytes)
        .and_then(|()| fs::OpenOptions::new().write(true).open(&tmp)?.sync_all())
        .and_then(|()| fs::rename(&tmp, path));
    if let Err(error) = written {
        let _ = fs::remove_file(&tmp);
        return Err(error.to_string());
    }
    sync_dir_best_effort(parent);
    Ok(())
}

#[cfg(test)]
pub(crate) fn write_pending(config_dir: &Path, request: &PendingRequest) -> Result<(), String> {
    atomic_write(&pending_path(config_dir), &render_pending(request), MAX_PENDING_BYTES)
}

#[cfg(test)]
pub(crate) fn write_result(config_dir: &Path, result: &PendingResult) -> Result<(), String> {
    atomic_write(&result_path(config_dir), &render_result(result), MAX_RESULT_BYTES)
}

/// One launcher polling step over the game's pending/result files.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum LaunchPhase {
    Waiting,
    Applied(PendingResult),
    Mismatch(PendingResult),
    Failed { error: String, child_ended: bool },
}

/// What the launcher shows for the game's queued request right now.
///
/// `child_exited` means the spawned game process has ended; `game_begun` means its log already
/// says the game begins (so a still-pending request must have been skipped as a mismatch while
/// the result record could not be written). `active` is the playing profile's id and name for
/// that fallback and for mismatch notices.
pub(crate) fn phase_from(
    config_dir: &Path,
    request: &PendingRequest,
    child_exited: bool,
    game_begun: bool,
    active: Option<(String, String)>,
    log_error: Option<String>,
) -> LaunchPhase {
    let pending = read_pending(config_dir);
    let result = read_result(config_dir).ok().flatten().filter(|result| result.matches_request(request));
    if let Some(result) = result {
        match &result.status {
            ResultStatus::Applied(_) => {
                if matches!(pending, PendingRead::Missing) {
                    return LaunchPhase::Applied(result);
                }
                if child_exited {
                    return LaunchPhase::Failed {
                        error: "the request was applied but the queued request file was not cleared".into(),
                        child_ended: false,
                    };
                }
                return LaunchPhase::Waiting;
            }
            ResultStatus::Mismatch { .. } => {
                if matches!(&pending, PendingRead::Valid(current) if current == request) {
                    return LaunchPhase::Mismatch(result);
                }
                if child_exited {
                    return LaunchPhase::Failed {
                        error: "the queued request changed before the skipped outcome could be confirmed".into(),
                        child_ended: false,
                    };
                }
                return LaunchPhase::Waiting;
            }
            ResultStatus::Failed { error } => {
                if child_exited {
                    return LaunchPhase::Failed { error: error.clone(), child_ended: false };
                }
                return LaunchPhase::Waiting;
            }
        }
    }
    match pending {
        PendingRead::Missing => {
            if child_exited {
                LaunchPhase::Failed {
                    error: "the queued request file disappeared before an outcome was recorded".into(),
                    child_ended: false,
                }
            } else {
                LaunchPhase::Waiting
            }
        }
        PendingRead::Valid(current) if current == *request => {
            if child_exited {
                LaunchPhase::Failed {
                    error: log_error.unwrap_or_else(|| "the game ended before reporting an outcome".into()),
                    child_ended: true,
                }
            } else if game_begun {
                let (id, name) = active.unwrap_or_else(|| ("main".into(), "Player 1".into()));
                let result = PendingResult {
                    profile_id: request.profile_id.clone(),
                    action: request.action,
                    backup_id: request.backup_id.clone(),
                    created_unix_ns: request.created_unix_ns,
                    active_profile_id: id.clone(),
                    active_profile_name: name.clone(),
                    status: ResultStatus::Mismatch { active_profile_id: id, active_profile_name: name },
                };
                LaunchPhase::Mismatch(result)
            } else {
                LaunchPhase::Waiting
            }
        }
        PendingRead::Valid(_) => {
            // The pending file was replaced by another request while the game was starting.
            LaunchPhase::Failed {
                error: "the queued request was replaced while the game was starting".into(),
                child_ended: false,
            }
        }
        PendingRead::Invalid(error) => {
            if child_exited {
                LaunchPhase::Failed { error: format!("invalid queued save request: {error}"), child_ended: false }
            } else {
                LaunchPhase::Waiting
            }
        }
    }
}

/// Display label for a queued request's target profile (current name or "profile missing").
pub(crate) fn profile_display(profiles: &[Profile], id: &str) -> String {
    match profiles.iter().find(|profile| profile.id == id) {
        Some(profile) => darner_core::i18n::format("save.profile_value", &[&profile.name, &profile.id]),
        None => darner_core::i18n::format("save.pending.profile_missing", &[&id]),
    }
}

pub(crate) fn format_timestamp(created_unix_ns: u128) -> String {
    let seconds = (created_unix_ns / 1_000_000_000) as i64;
    let days = seconds.div_euclid(86_400);
    let within = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02} UTC", within / 3600, (within % 3600) / 60)
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn decimal_one(value: f64) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").map_or(text.clone(), str::to_owned)
}

pub(crate) fn format_size(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;
    const GIB: u64 = 1024 * MIB;
    if bytes >= GIB {
        darner_core::i18n::format("save.size.gib", &[&decimal_one(bytes as f64 / GIB as f64)])
    } else if bytes >= MIB {
        darner_core::i18n::format("save.size.mib", &[&decimal_one(bytes as f64 / MIB as f64)])
    } else if bytes >= KIB {
        darner_core::i18n::format("save.size.kib", &[&decimal_one(bytes as f64 / KIB as f64)])
    } else {
        darner_core::i18n::format("save.size.b", &[&bytes])
    }
}

/// Same summary wording as F10 Save management (`save.summary`).
pub(crate) fn summary_text(info: &BackupSummary) -> String {
    let pinned = darner_core::i18n::text(if info.pinned { "save.pinned" } else { "save.unpinned" }).to_owned();
    darner_core::i18n::format(
        "save.summary",
        &[&pinned, &format_timestamp(info.created_unix_ns), &info.files, &format_size(info.bytes), &info.id],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Scratch {
        root: PathBuf,
        config: PathBuf,
    }

    impl Scratch {
        fn new(name: &str) -> Self {
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("indica-launch-pending-{name}-{}-{seq}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let config = root.join("config");
            fs::create_dir_all(&config).unwrap();
            Self { root, config }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn request(action: PendingAction, profile: &str, backup: Option<&str>) -> PendingRequest {
        PendingRequest { profile_id: profile.to_owned(), action, backup_id: backup.map(str::to_owned), created_unix_ns: 1_790_000_000_000_000_000 }
    }

    fn applied_backup(request: &PendingRequest) -> PendingResult {
        PendingResult {
            profile_id: request.profile_id.clone(),
            action: PendingAction::Backup,
            backup_id: None,
            created_unix_ns: request.created_unix_ns,
            active_profile_id: "main".into(),
            active_profile_name: "Player 1".into(),
            status: ResultStatus::Applied(AppliedOutcome::Backup(BackupSummary {
                id: "manual-0123456789abcdef".into(),
                files: 9,
                bytes: 8_752,
                created_unix_ns: 1_790_000_000_100_000_000,
                pinned: false,
            })),
        }
    }

    #[test]
    fn pending_file_round_trips_and_rejects_corrupt_oversize_or_invalid() {
        let t = Scratch::new("file");
        let backup = request(PendingAction::Backup, "main", None);
        write_pending(&t.config, &backup).unwrap();
        let text = fs::read_to_string(t.pending_path()).unwrap();
        assert!(text.starts_with("version=1\n"));
        assert_eq!(read_pending(&t.config), PendingRead::Valid(backup.clone()));
        assert!(read_pending(&t.config).requires_prompt());
        assert!(!PendingRead::Missing.requires_prompt());
        // Atomic write leaves no temporary file.
        let leftovers: Vec<_> = fs::read_dir(&t.config).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let restore = request(PendingAction::Restore, "p2", Some("manual-0123456789abcdef"));
        write_pending(&t.config, &restore).unwrap();
        assert_eq!(read_pending(&t.config), PendingRead::Valid(restore));
        let path = t.pending_path();
        for (name, body) in [
            ("garbage", b"not a pending request".to_vec()),
            ("empty", Vec::new()),
            ("version", b"version=2\nprofile_id=main\naction=backup\nbackup_id=\ncreated_unix_ns=1\n".to_vec()),
            ("unknown", b"version=1\nprofile_id=main\naction=backup\nbackup_id=\ncreated_unix_ns=1\nextra=1\n".to_vec()),
            ("profile", b"version=1\nprofile_id=p9999\naction=backup\nbackup_id=\ncreated_unix_ns=1\n".to_vec()),
            ("action", b"version=1\nprofile_id=main\naction=delete\nbackup_id=\ncreated_unix_ns=1\n".to_vec()),
            ("restore_no_id", b"version=1\nprofile_id=main\naction=restore\nbackup_id=\ncreated_unix_ns=1\n".to_vec()),
            ("backup_with_id", b"version=1\nprofile_id=main\naction=backup\nbackup_id=manual-1\ncreated_unix_ns=1\n".to_vec()),
            ("time", b"version=1\nprofile_id=main\naction=backup\nbackup_id=\ncreated_unix_ns=123x\n".to_vec()),
        ] {
            fs::write(&path, &body).unwrap();
            let got = read_pending(&t.config);
            assert!(matches!(got, PendingRead::Invalid(_)), "{name}: {got:?}");
            assert!(got.requires_prompt(), "{name}");
            assert_eq!(fs::read(&path).unwrap(), body, "{name}: rejected file preserved");
        }
        // Oversize is rejected safely; clearing removes it as an explicit discard.
        fs::write(&path, vec![b'a'; (MAX_PENDING_BYTES + 1) as usize]).unwrap();
        let got = read_pending(&t.config);
        assert!(matches!(got, PendingRead::Invalid(ref error) if error.contains("too large")), "{got:?}");
        assert_eq!(clear_pending(&t.config), Ok(true));
        assert_eq!(read_pending(&t.config), PendingRead::Missing);
        assert_eq!(clear_pending(&t.config), Ok(false));
        // A directory in place of the state file is rejected and cannot be cleared as a file.
        fs::create_dir(&path).unwrap();
        assert!(matches!(read_pending(&t.config), PendingRead::Invalid(_)));
        assert!(clear_pending(&t.config).is_err());
        fs::remove_dir(&path).unwrap();
    }

    impl Scratch {
        fn pending_path(&self) -> PathBuf {
            pending_path(&self.config)
        }
        fn result_path(&self) -> PathBuf {
            result_path(&self.config)
        }
    }

    #[test]
    fn result_record_round_trips_for_applied_backup_restore_mismatch_and_failure() {
        let t = Scratch::new("result");
        let req = request(PendingAction::Backup, "main", None);
        let mut result = applied_backup(&req);
        write_result(&t.config, &result).unwrap();
        assert_eq!(read_result(&t.config).unwrap(), Some(result.clone()));
        assert!(result.matches_request(&req));
        assert!(!result.matches_request(&request(PendingAction::Backup, "p2", None)));

        let restore_req = request(PendingAction::Restore, "main", Some("manual-0123456789abcdef"));
        result = PendingResult {
            profile_id: restore_req.profile_id.clone(),
            action: PendingAction::Restore,
            backup_id: restore_req.backup_id.clone(),
            created_unix_ns: restore_req.created_unix_ns,
            active_profile_id: "main".into(),
            active_profile_name: "Player 1".into(),
            status: ResultStatus::Applied(AppliedOutcome::Restore {
                backup_id: "manual-0123456789abcdef".into(),
                files: 9,
                bytes: 8_752,
                pre_restore: Some(BackupSummary {
                    id: "pre-restore-0123".into(),
                    files: 9,
                    bytes: 8_700,
                    created_unix_ns: 1_790_000_000_200_000_000,
                    pinned: false,
                }),
            }),
        };
        write_result(&t.config, &result).unwrap();
        assert_eq!(read_result(&t.config).unwrap(), Some(result.clone()));
        assert!(result.matches_request(&restore_req));
        let parsed = read_result(&t.config).unwrap().unwrap();
        let ResultStatus::Applied(AppliedOutcome::Restore { pre_restore: Some(pre), .. }) = &parsed.status else {
            panic!("restore outcome with pre-restore backup");
        };
        assert_eq!(pre.id, "pre-restore-0123");
        assert_eq!(pre.files, 9);

        let mismatch = PendingResult {
            profile_id: restore_req.profile_id.clone(),
            action: PendingAction::Restore,
            backup_id: restore_req.backup_id.clone(),
            created_unix_ns: restore_req.created_unix_ns,
            active_profile_id: "p2".into(),
            active_profile_name: "Player 2".into(),
            status: ResultStatus::Mismatch { active_profile_id: "p2".into(), active_profile_name: "Player 2".into() },
        };
        write_result(&t.config, &mismatch).unwrap();
        assert_eq!(read_result(&t.config).unwrap(), Some(mismatch));

        let failed = PendingResult {
            profile_id: req.profile_id.clone(),
            action: PendingAction::Backup,
            backup_id: None,
            created_unix_ns: req.created_unix_ns,
            active_profile_id: "main".into(),
            active_profile_name: "Player 1".into(),
            status: ResultStatus::Failed { error: "a game session is active; save restore refused".into() },
        };
        write_result(&t.config, &failed).unwrap();
        assert_eq!(read_result(&t.config).unwrap(), Some(failed));

        // Corrupt/oversize result records fail closed as read errors (ignored as stale by phase_from).
        fs::write(t.result_path(), b"version=1\nstatus=applied\n").unwrap();
        assert!(read_result(&t.config).is_err());
        fs::write(t.result_path(), vec![b'x'; (MAX_RESULT_BYTES + 1) as usize]).unwrap();
        assert!(read_result(&t.config).unwrap_err().contains("too large"));
        clear_result(&t.config).unwrap();
        assert_eq!(read_result(&t.config).unwrap(), None);
        clear_result(&t.config).unwrap();
    }

    #[test]
    fn phase_tracks_waiting_applied_mismatch_failure_child_exit_and_game_begun_fallback() {
        let t = Scratch::new("phase");
        let req = request(PendingAction::Restore, "main", Some("manual-0123456789abcdef"));
        write_pending(&t.config, &req).unwrap();
        assert_eq!(phase_from(&t.config, &req, false, false, None, None), LaunchPhase::Waiting);

        // Applied result only counts once the pending file has been cleared; the game clears it
        // only after verified success, so a still-present pending file stays Waiting while running.
        let mut applied = applied_backup(&request(PendingAction::Backup, "main", None));
        applied.profile_id = req.profile_id.clone();
        applied.action = req.action;
        applied.backup_id = req.backup_id.clone();
        applied.created_unix_ns = req.created_unix_ns;
        applied.status = ResultStatus::Applied(AppliedOutcome::Restore {
            backup_id: "manual-0123456789abcdef".into(),
            files: 9,
            bytes: 8_752,
            pre_restore: None,
        });
        write_result(&t.config, &applied).unwrap();
        assert_eq!(phase_from(&t.config, &req, false, false, None, None), LaunchPhase::Waiting);
        assert!(matches!(
            phase_from(&t.config, &req, true, false, None, None),
            LaunchPhase::Failed { child_ended: false, .. }
        ));
        assert_eq!(clear_pending(&t.config), Ok(true));
        assert_eq!(phase_from(&t.config, &req, false, false, None, None), LaunchPhase::Applied(applied.clone()));

        // Mismatch requires the pending request to remain queued; it is a terminal notice.
        write_result(
            &t.config,
            &PendingResult {
                profile_id: req.profile_id.clone(),
                action: req.action,
                backup_id: req.backup_id.clone(),
                created_unix_ns: req.created_unix_ns,
                active_profile_id: "p2".into(),
                active_profile_name: "Player 2".into(),
                status: ResultStatus::Mismatch { active_profile_id: "p2".into(), active_profile_name: "Player 2".into() },
            },
        )
        .unwrap();
        // Pending is missing after the applied check: still waiting while the child runs.
        assert_eq!(phase_from(&t.config, &req, false, false, None, None), LaunchPhase::Waiting);
        write_pending(&t.config, &req).unwrap();
        assert!(matches!(phase_from(&t.config, &req, false, false, None, None), LaunchPhase::Mismatch(_)));

        // Failed result waits for the child to exit, then reports the stored error.
        write_result(
            &t.config,
            &PendingResult {
                profile_id: req.profile_id.clone(),
                action: req.action,
                backup_id: req.backup_id.clone(),
                created_unix_ns: req.created_unix_ns,
                active_profile_id: "main".into(),
                active_profile_name: "Player 1".into(),
                status: ResultStatus::Failed { error: "a game session is active; save restore refused".into() },
            },
        )
        .unwrap();
        assert_eq!(phase_from(&t.config, &req, false, false, None, None), LaunchPhase::Waiting);
        assert_eq!(
            phase_from(&t.config, &req, true, false, None, None),
            LaunchPhase::Failed { error: "a game session is active; save restore refused".into(), child_ended: false }
        );

        // No result and the child exited: report the child-ended failure with the log/detail.
        clear_result(&t.config).unwrap();
        assert_eq!(
            phase_from(&t.config, &req, true, false, None, Some("there is no card".into())),
            LaunchPhase::Failed { error: "there is no card".into(), child_ended: true }
        );
        // Game already began while the request is still pending: mismatch fallback notice.
        assert!(matches!(
            phase_from(&t.config, &req, false, true, Some(("p2".into(), "Player 2".into())), None),
            LaunchPhase::Mismatch(PendingResult { active_profile_id, active_profile_name, .. })
                if active_profile_id == "p2" && active_profile_name == "Player 2"
        ));
        // Replacing the pending file while the game starts is reported safely.
        let other = request(PendingAction::Backup, "main", None);
        write_pending(&t.config, &other).unwrap();
        assert!(matches!(phase_from(&t.config, &req, false, false, None, None), LaunchPhase::Failed { .. }));
    }

    #[test]
    fn profile_display_summary_and_timestamps_use_the_shared_save_wording() {
        let profiles = vec![Profile { id: "main".into(), colour: 0, name: "Player 1".into() }];
        assert_eq!(profile_display(&profiles, "main"), "Player 1 (main)");
        assert_eq!(profile_display(&profiles, "p2"), "p2 (profile missing)");
        assert_eq!(format_timestamp(0), "1970-01-01 00:00 UTC");
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(8_752), "8.5 KiB");
        let summary = summary_text(&BackupSummary { id: "manual-1".into(), files: 9, bytes: 8_752, created_unix_ns: 0, pinned: false });
        assert!(summary.contains("Not pinned") && summary.contains("1970-01-01 00:00 UTC") && summary.contains("9 files") && summary.contains("8.5 KiB") && summary.contains("manual-1"), "{summary}");
        // Fixture bytes are compatible with the native game's schema (same literal sample).
        let sample = "version=1\nprofile_id=main\naction=restore\nbackup_id=manual-0123456789abcdef\ncreated_unix_ns=1790000000000000000\n";
        assert_eq!(parse_pending(sample).unwrap(), request(PendingAction::Restore, "main", Some("manual-0123456789abcdef")));
    }

    #[test]
    fn discard_clears_pending_and_returns_to_normal_no_prompt_launch() {
        let t = Scratch::new("discard");
        let req = request(PendingAction::Restore, "main", Some("manual-0123456789abcdef"));
        write_pending(&t.config, &req).unwrap();
        let failed = PendingResult {
            profile_id: req.profile_id.clone(),
            action: req.action,
            backup_id: req.backup_id.clone(),
            created_unix_ns: req.created_unix_ns,
            active_profile_id: "main".into(),
            active_profile_name: "Player 1".into(),
            status: ResultStatus::Failed { error: "corrupt backup".into() },
        };
        write_result(&t.config, &failed).unwrap();
        assert!(matches!(
            phase_from(&t.config, &req, true, false, None, None),
            LaunchPhase::Failed { error, child_ended: false } if error == "corrupt backup"
        ));
        // "Discard pending and continue": clear both state files, then the next launch has no prompt.
        assert_eq!(clear_pending(&t.config), Ok(true));
        clear_result(&t.config).unwrap();
        assert_eq!(read_pending(&t.config), PendingRead::Missing);
        assert!(!read_pending(&t.config).requires_prompt(), "no pending request after discard -> normal no-prompt launch");
        assert_eq!(read_result(&t.config).unwrap(), None);
    }

    const NEW_KEYS: &[&str] = &[
        "save.row.pending",
        "save.pending.value",
        "save.pending.label_backup",
        "save.pending.label_restore",
        "save.pending.profile_missing",
        "save.pending.help_backup",
        "save.pending.help_restore",
        "save.pending.missing_warning",
        "save.pending.cancel_hint",
        "save.pending.cancel_footer",
        "save.pending.confirm_cancel",
        "save.pending.cancelled",
        "save.pending.cancel_failed",
        "save.pending.invalid",
        "save.pending.invalid_help",
        "save.pending.exists",
        "save.guard.active_queued",
        "save.guard.help_queued",
        "save.queue_backup_value",
        "save.create_help_queued",
        "save.confirm_queue_backup",
        "save.queue_backup_footer",
        "save.queue_backup.ok",
        "save.queue_backup.failed",
        "save.queue_restore_hint",
        "save.confirm_queue_restore",
        "save.queue_restore_footer",
        "save.queue_restore.ok",
        "save.queue_restore.failed",
        "save.launch.title_pending",
        "save.launch.title_applied",
        "save.launch.title_mismatch",
        "save.launch.title_failed",
        "save.launch.about_pending",
        "save.launch.about_applied",
        "save.launch.about_mismatch",
        "save.launch.about_failed",
        "save.launch.status_pending",
        "save.launch.status_applied",
        "save.launch.status_mismatch",
        "save.launch.status_failed",
        "save.launch.action_backup",
        "save.launch.action_restore",
        "save.launch.backup_note",
        "save.launch.restore_note",
        "save.launch.mismatch_detail",
        "save.launch.failure_detail",
        "save.launch.invalid_detail",
        "save.launch.failed_help",
        "save.launch.continue",
        "save.launch.discard_continue",
        "save.launch.retry",
        "save.launch.quit",
        "save.launch.discard_failed",
        "save.launch.child_failed",
        "save.launch.fallback_choices",
    ];

    fn placeholder_set(text: &str) -> std::collections::BTreeSet<String> {
        let mut out = std::collections::BTreeSet::new();
        let mut rest = text;
        while let Some((_, after)) = rest.split_once('{') {
            let Some((token, after_close)) = after.split_once('}') else { break };
            if token.bytes().all(|b| b.is_ascii_digit()) && !token.is_empty() {
                out.insert(token.to_owned());
            }
            rest = after_close;
        }
        out
    }

    fn locale_value(text: &str, key: &str) -> Option<String> {
        let needle = format!("\"{key}\": \"");
        let start = text.find(&needle)? + needle.len();
        let rest = &text[start..];
        let end = rest.find('"')?;
        Some(rest[..end].to_owned())
    }

    #[test]
    fn new_locale_keys_exist_in_all_twelve_catalogs_with_matching_placeholders_and_crlf() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales");
        let tags = ["en", "cs", "de", "es", "fr", "it", "pl", "pt-BR", "ru", "tr", "zh-CN", "zh-TW"];
        let english_text = fs::read_to_string(dir.join("en.json")).unwrap();
        let mut english_placeholders = std::collections::BTreeMap::new();
        for key in NEW_KEYS {
            let value = locale_value(&english_text, key).unwrap_or_else(|| panic!("en.json missing {key}"));
            assert!(!value.is_empty(), "{key}");
            let lower = value.to_ascii_lowercase();
            assert!(!lower.contains("grand theft") && !lower.contains("gta"), "neutral wording violated by {key}: {value}");
            english_placeholders.insert(*key, placeholder_set(&value));
        }
        for tag in tags {
            let bytes = fs::read(dir.join(format!("{tag}.json"))).unwrap();
            let text = String::from_utf8(bytes).unwrap();
            assert_eq!(text.matches('\n').count(), text.matches("\r\n").count(), "{tag}: mixed line endings");
            for key in NEW_KEYS {
                let value = locale_value(&text, key).unwrap_or_else(|| panic!("{tag}.json missing {key}"));
                assert!(!value.is_empty(), "{tag}: empty {key}");
                assert_eq!(placeholder_set(&value), english_placeholders[*key], "{tag}: placeholders differ for {key}: {value}");
            }
        }
        darner_core::i18n::in_english(|| {
            for key in NEW_KEYS {
                assert!(darner_core::i18n::lookup(key).is_some(), "compiled English catalog missing {key}");
                assert_ne!(darner_core::i18n::text(key), *key, "missing text for {key}");
            }
        });
    }
}
