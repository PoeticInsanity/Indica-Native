//! F10 save management page: browse verified native backups, create a manual backup,
//! and restore a selected backup after a two-step confirmation.
//!
//! Everything destructive goes through the existing N4 `player::save_recovery` APIs:
//! the UI never removes or edits a backup directory, never writes outside a profile's
//! `save-backups` store, and never touches the active-session marker. The read-only
//! marker check below only warns before confirmation; the backend remains the authority.
use std::fs;
use std::path::{Path, PathBuf};

use crate::panels::f1::base::core::i18n;
use crate::player::profiles;
use crate::player::save_pending::{self, PendingAction, PendingRead, PendingRequest};
use crate::player::save_recovery::{self, BackupInfo, BackupKind, ProfileSave};

const STATE_DIR: &str = ".save-recovery";
const ACTIVE: &str = "active";

fn t(key: &'static str) -> &'static str {
    i18n::text(key)
}

fn tf(key: &str, args: &[&dyn std::fmt::Display]) -> String {
    i18n::format(key, args)
}

#[cfg(test)]
static TEST_DATA: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// The shared profile data folder: production uses the existing profile seam, tests use
/// [`use_test_data`] so they never resolve or touch personal folders.
pub(super) fn shared_data() -> Option<PathBuf> {
    #[cfg(test)]
    {
        if let Some(data) = TEST_DATA.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return Some(data);
        }
    }
    profiles::data_folder()
}

#[cfg(test)]
pub(super) struct TestDataGuard {
    previous: Option<PathBuf>,
}

#[cfg(test)]
impl Drop for TestDataGuard {
    fn drop(&mut self) {
        *TEST_DATA.lock().unwrap_or_else(|e| e.into_inner()) = self.previous.take();
    }
}

/// Points [`shared_data`] at a synthetic store for the guard's lifetime.
#[cfg(test)]
pub(super) fn use_test_data(path: &Path) -> TestDataGuard {
    let previous = TEST_DATA.lock().unwrap_or_else(|e| e.into_inner()).replace(path.to_path_buf());
    TestDataGuard { previous }
}

/// Read-only check of the save-recovery active-session marker. Any present or unreadable
/// marker is reported as active so the UI can warn before confirmation; the backend still
/// performs the authoritative check and refuses with its real error.
pub(super) fn guard_active(shared_data: &Path, profile_folder: &Path) -> bool {
    let present = |dir: &Path| match fs::symlink_metadata(dir.join(STATE_DIR).join(ACTIVE)) {
        Ok(_) => true,
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    };
    present(shared_data) || (profile_folder != shared_data && present(profile_folder))
}

/// The isolated root config folder that holds the queued save-management request. Production
/// resolves the one Indica root's `config` folder; tests keep it inside the synthetic root so no
/// personal folder is ever read or written.
fn pending_config(data: Option<&Path>) -> Option<PathBuf> {
    #[cfg(test)]
    {
        return data.map(|dir| dir.join(".test-config"));
    }
    #[cfg(not(test))]
    {
        let _ = data;
        darner_core::paths::Roots::resolve().ok().map(|roots| roots.config_dir())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SaveRow {
    Profile,
    Guard,
    Pending,
    Refresh,
    Create,
    Backup(usize),
    StoreError,
    Empty,
    LastResult,
    Back,
}

#[derive(Default)]
pub(super) struct SaveUi {
    pub(super) data: Option<PathBuf>,
    pub(super) config: Option<PathBuf>,
    pub(super) profiles: Vec<ProfileSave>,
    pub(super) profile_at: usize,
    pub(super) backups: Vec<BackupInfo>,
    pub(super) pending: PendingRead,
    pub(super) list_error: Option<String>,
    pub(super) guard_active: bool,
    pub(super) last_result: Option<String>,
}

impl SaveUi {
    /// Open or re-enter the page: reload the profile list, selected profile's verified
    /// backups, and session-guard state from disk.
    pub(super) fn open(&mut self, data: Option<PathBuf>) {
        self.data = data;
        self.config = pending_config(self.data.as_deref());
        self.last_result = None;
        self.profile_at = 0;
        self.profiles.clear();
        self.backups.clear();
        self.pending = PendingRead::Missing;
        self.list_error = None;
        self.guard_active = false;
        let Some(data) = self.data.clone() else { return };
        self.profiles = save_recovery::profile_saves(&data);
        let active = profiles::active().map(|profile| profile.id);
        self.profile_at = active
            .and_then(|id| self.profiles.iter().position(|entry| entry.profile.id == id))
            .unwrap_or(0)
            .min(self.profiles.len().saturating_sub(1));
        self.reload_pending();
        self.reload_backups();
    }

    pub(super) fn selected(&self) -> Option<&ProfileSave> {
        self.profiles.get(self.profile_at)
    }

    pub(super) fn has_pending(&self) -> bool {
        !matches!(self.pending, PendingRead::Missing)
    }

    fn reload_pending(&mut self) {
        self.pending = match (&self.data, &self.config) {
            (Some(_), Some(config)) => save_pending::read_pending(config),
            _ => PendingRead::Missing,
        };
    }

    fn profile_display(&self, profile_id: &str) -> (String, bool) {
        match self.profiles.iter().find(|entry| entry.profile.id == profile_id) {
            Some(entry) => (tf("save.profile_value", &[&entry.profile.name, &entry.profile.id]), true),
            None => (tf("save.pending.profile_missing", &[&profile_id]), false),
        }
    }

    fn selected_profile_display(&self) -> String {
        self.selected()
            .map(|entry| tf("save.profile_value", &[&entry.profile.name, &entry.profile.id]))
            .unwrap_or_else(|| t("save.unknown").to_owned())
    }

    fn reload_backups(&mut self) {
        self.backups.clear();
        self.list_error = None;
        self.guard_active = false;
        let Some(data) = self.data.clone() else { return };
        let Some(entry) = self.selected().cloned() else { return };
        self.guard_active = guard_active(&data, &entry.folder);
        match save_recovery::backups(&entry.backups_dir) {
            Ok(list) => self.backups = list,
            Err(error) => self.list_error = Some(error.to_string()),
        }
    }

    /// Re-read the profile list, backup store, guard state and queued request without changing
    /// the selected profile when it still exists.
    pub(super) fn refresh(&mut self) {
        let selected_id = self.selected().map(|entry| entry.profile.id.clone());
        if let Some(data) = self.data.clone() {
            self.profiles = save_recovery::profile_saves(&data);
            self.profile_at = selected_id
                .and_then(|id| self.profiles.iter().position(|entry| entry.profile.id == id))
                .unwrap_or(0)
                .min(self.profiles.len().saturating_sub(1));
        }
        self.reload_pending();
        self.reload_backups();
    }

    /// Cycle the selected native profile (LEFT goes back, RIGHT/CONFIRM forward). Returns
    /// whether the selection changed; switching clears the last result and reloads backups.
    pub(super) fn select_profile(&mut self, back: bool) -> bool {
        let count = self.profiles.len();
        if count < 2 {
            return false;
        }
        self.profile_at = if back {
            (self.profile_at + count - 1) % count
        } else {
            (self.profile_at + 1) % count
        };
        self.last_result = None;
        self.reload_backups();
        true
    }

    pub(super) fn profile_options(&self) -> Vec<(String, bool)> {
        self.profiles
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                (
                    tf("save.profile_value", &[&entry.profile.name, &entry.profile.id]),
                    i == self.profile_at,
                )
            })
            .collect()
    }

    /// Create a manual backup of the selected profile. Returns the visible result text and
    /// stores it as the last result. Only called from an explicit user action.
    pub(super) fn create_manual(&mut self) -> String {
        let outcome = self.try_create_manual();
        let message = match outcome {
            Ok(info) => {
                let message = tf("save.backup.ok", &[&format_summary(&info)]);
                self.reload_backups();
                message
            }
            Err(error) => tf("save.backup.failed", &[&error]),
        };
        self.last_result = Some(message.clone());
        message
    }

    fn try_create_manual(&self) -> Result<BackupInfo, String> {
        let Some(data) = self.data.as_deref() else {
            return Err(t("save.error.no_data").to_owned());
        };
        let Some(entry) = self.selected() else {
            return Err(t("save.error.no_data").to_owned());
        };
        save_recovery::backup_profile(data, &entry.profile.id, BackupKind::Manual).map_err(|error| error.to_string())
    }

    /// Restore backup `index` of the selected profile. Returns the visible result text and
    /// stores it as the last result. On failure the list is left untouched.
    pub(super) fn restore_selected(&mut self, index: usize) -> String {
        let outcome = self.try_restore(index);
        let message = match outcome {
            Ok(outcome) => {
                let message = format_restore_outcome(&outcome);
                self.reload_backups();
                message
            }
            Err(error) => tf("save.outcome.failed", &[&error]),
        };
        self.last_result = Some(message.clone());
        message
    }

    fn try_restore(&self, index: usize) -> Result<save_recovery::RestoreOutcome, String> {
        let Some(data) = self.data.as_deref() else {
            return Err(t("save.error.no_data").to_owned());
        };
        let Some(entry) = self.selected() else {
            return Err(t("save.error.no_data").to_owned());
        };
        let Some(backup) = self.backups.get(index) else {
            return Err(t("save.unknown").to_owned());
        };
        save_recovery::restore_profile(data, &entry.profile.id, &backup.id).map_err(|error| error.to_string())
    }

    // (Kept so direct backend refusal remains covered; the UI queues while the guard is active.)

    /// Queue a manual backup for the selected profile for the next launch. Never writes a
    /// backup now; refuses to replace an existing queued request.
    pub(super) fn queue_backup(&mut self) -> String {
        let message = if self.has_pending() {
            t("save.pending.exists").to_owned()
        } else {
            let outcome = match (&self.config, &self.data, self.selected()) {
                (Some(config), Some(_), Some(entry)) => save_pending::queue_backup(config, &entry.profile.id).map(|_| entry.profile.id.clone()),
                _ => Err(t("save.error.no_data").to_owned()),
            };
            match outcome {
                Ok(profile_id) => {
                    self.reload_pending();
                    let display = self
                        .profiles
                        .iter()
                        .find(|entry| entry.profile.id == profile_id)
                        .map(|entry| tf("save.profile_value", &[&entry.profile.name, &entry.profile.id]))
                        .unwrap_or(profile_id);
                    tf("save.queue_backup.ok", &[&display])
                }
                Err(error) => tf("save.queue_backup.failed", &[&error]),
            }
        };
        self.last_result = Some(message.clone());
        message
    }

    /// Queue a restore of backup `index` of the selected profile for the next launch. Never
    /// restores now; refuses to replace an existing queued request.
    pub(super) fn queue_restore(&mut self, index: usize) -> String {
        let message = if self.has_pending() {
            t("save.pending.exists").to_owned()
        } else {
            let outcome = match (&self.config, &self.data, self.selected(), self.backups.get(index)) {
                (Some(config), Some(_), Some(entry), Some(backup)) => {
                    save_pending::queue_restore(config, &entry.profile.id, &backup.id).map(|_| (entry.profile.id.clone(), backup.kind, backup.id.clone()))
                }
                _ => Err(t("save.error.no_data").to_owned()),
            };
            match outcome {
                Ok((profile_id, kind, backup_id)) => {
                    self.reload_pending();
                    let display = self
                        .profiles
                        .iter()
                        .find(|entry| entry.profile.id == profile_id)
                        .map(|entry| tf("save.profile_value", &[&entry.profile.name, &entry.profile.id]))
                        .unwrap_or(profile_id);
                    tf("save.queue_restore.ok", &[&kind_label(kind), &backup_id, &display])
                }
                Err(error) => tf("save.queue_restore.failed", &[&error]),
            }
        };
        self.last_result = Some(message.clone());
        message
    }

    /// Cancel the queued request (whatever profile it names, including a deleted or renamed
    /// one). Removes only the pending request file; saves and backups are untouched.
    pub(super) fn cancel_pending(&mut self) -> String {
        let outcome = match (&self.config, &self.data) {
            (Some(config), Some(_)) => save_pending::clear_pending(config),
            _ => Err(t("save.error.no_data").to_owned()),
        };
        let message = match outcome {
            Ok(_) => {
                self.reload_pending();
                t("save.pending.cancelled").to_owned()
            }
            Err(error) => tf("save.pending.cancel_failed", &[&error]),
        };
        self.last_result = Some(message.clone());
        message
    }

    /// Row layout for the page. A pending request row is present whenever ANY queued request
    /// file exists (valid or invalid, for any profile). Backup rows follow the verified list
    /// exactly as returned by `save_recovery::backups` (newest first).
    pub(super) fn rows(&self) -> Vec<SaveRow> {
        let mut rows = vec![SaveRow::Profile, SaveRow::Guard];
        if self.has_pending() {
            rows.push(SaveRow::Pending);
        }
        rows.push(SaveRow::Refresh);
        rows.push(SaveRow::Create);
        if self.data.is_none() || self.list_error.is_some() {
            rows.push(SaveRow::StoreError);
        } else if self.backups.is_empty() {
            rows.push(SaveRow::Empty);
        } else {
            rows.extend((0..self.backups.len()).map(SaveRow::Backup));
        }
        rows.push(SaveRow::LastResult);
        rows.push(SaveRow::Back);
        rows
    }

    pub(super) fn entries(&self) -> Vec<(String, String)> {
        self.rows()
            .into_iter()
            .map(|row| match row {
                SaveRow::Profile => (
                    t("save.row.profile").to_owned(),
                    match self.selected() {
                        Some(entry) => tf("save.profile_value", &[&entry.profile.name, &entry.profile.id]),
                        None => t("save.unknown").to_owned(),
                    },
                ),
                SaveRow::Guard => (
                    t("save.row.guard").to_owned(),
                    if self.data.is_none() {
                        t("save.guard.unknown").to_owned()
                    } else if self.guard_active {
                        t("save.guard.active_queued").to_owned()
                    } else {
                        t("save.guard.inactive").to_owned()
                    },
                ),
                SaveRow::Pending => match &self.pending {
                    PendingRead::Valid(request) => {
                        let (profile, _) = self.profile_display(&request.profile_id);
                        let label = match request.action {
                            PendingAction::Backup => tf("save.pending.label_backup", &[&profile]),
                            PendingAction::Restore => tf("save.pending.label_restore", &[&profile]),
                        };
                        (label, t("save.pending.value").to_owned())
                    }
                    PendingRead::Invalid(_) => (t("save.row.pending").to_owned(), t("save.pending.value").to_owned()),
                    PendingRead::Missing => (t("save.row.pending").to_owned(), String::new()),
                },
                SaveRow::Refresh => (t("save.row.refresh").to_owned(), t("save.refresh_value").to_owned()),
                SaveRow::Create => (
                    t("save.row.create").to_owned(),
                    if self.guard_active { t("save.queue_backup_value").to_owned() } else { t("save.create_value").to_owned() },
                ),
                SaveRow::Backup(i) => match self.backups.get(i) {
                    Some(info) => (kind_label(info.kind), format_summary(info)),
                    None => (t("save.unknown").to_owned(), String::new()),
                },
                SaveRow::StoreError => (
                    t("save.row.store_error").to_owned(),
                    if self.data.is_none() {
                        t("save.error.no_data").to_owned()
                    } else {
                        self.list_error.clone().unwrap_or_else(|| t("save.unknown").to_owned())
                    },
                ),
                SaveRow::Empty => (t("save.row.no_backups").to_owned(), t("save.no_backups_value").to_owned()),
                SaveRow::LastResult => (
                    t("save.row.last_result").to_owned(),
                    match &self.last_result {
                        Some(text) => text.replace('\n', " · "),
                        None => t("save.result_none").to_owned(),
                    },
                ),
                SaveRow::Back => (t("save.row.back").to_owned(), t("save.back_value").to_owned()),
            })
            .collect()
    }

    fn pending_help(&self, request: &PendingRequest, armed: bool) -> String {
        let (profile, exists) = self.profile_display(&request.profile_id);
        let queued = format_timestamp(request.created_unix_ns);
        let mut detail = match request.action {
            PendingAction::Backup => tf("save.pending.help_backup", &[&profile, &queued]),
            PendingAction::Restore => tf(
                "save.pending.help_restore",
                &[&request.backup_id.clone().unwrap_or_default(), &profile, &queued],
            ),
        };
        if !exists {
            detail.push_str("\n\n");
            detail.push_str(t("save.pending.missing_warning"));
        }
        if armed {
            tf("save.pending.confirm_cancel", &[&detail])
        } else {
            detail.push_str("\n\n");
            detail.push_str(t("save.pending.cancel_hint"));
            detail
        }
    }

    fn invalid_pending_detail(&self) -> String {
        let reason = match &self.pending {
            PendingRead::Invalid(error) => error.clone(),
            _ => String::new(),
        };
        tf("save.pending.invalid", &[&reason])
    }

    /// Help text for `row`. When `armed` is true for a backup row, this is the explicit
    /// restore confirmation explanation (replace warning, automatic pre-restore backup, and
    /// an active-session warning when applicable).
    pub(super) fn help(&self, row: SaveRow, armed: bool) -> String {
        let text = self.help_text(row, armed);
        wrap_long_words(&text)
    }

    fn help_text(&self, row: SaveRow, armed: bool) -> String {
        match row {
            SaveRow::Profile => t("save.profile_help").to_owned(),
            SaveRow::Guard => {
                if self.guard_active {
                    t("save.guard_help_queued").to_owned()
                } else {
                    t("save.guard_help").to_owned()
                }
            }
            SaveRow::Pending => match &self.pending {
                PendingRead::Valid(request) => self.pending_help(request, armed),
                PendingRead::Invalid(_) => {
                    let detail = self.invalid_pending_detail();
                    if armed {
                        tf("save.pending.confirm_cancel", &[&detail])
                    } else {
                        tf("save.pending.invalid_help", &[&detail])
                    }
                }
                PendingRead::Missing => t("save.unknown").to_owned(),
            },
            SaveRow::Refresh => t("save.refresh_help").to_owned(),
            SaveRow::Create => {
                if self.guard_active {
                    if armed {
                        let profile = self.selected_profile_display();
                        tf("save.confirm_queue_backup", &[&profile])
                    } else {
                        t("save.create_help_queued").to_owned()
                    }
                } else {
                    t("save.create_help").to_owned()
                }
            }
            SaveRow::Backup(i) => match self.backups.get(i) {
                Some(info) if armed && self.guard_active => {
                    let profile = self
                        .selected()
                        .map(|entry| entry.profile.name.clone())
                        .unwrap_or_else(|| t("save.unknown").to_owned());
                    tf("save.confirm_queue_restore", &[&kind_label(info.kind), &info.id, &profile])
                }
                Some(info) if armed => {
                    let profile = self
                        .selected()
                        .map(|entry| entry.profile.name.clone())
                        .unwrap_or_else(|| t("save.unknown").to_owned());
                    tf("save.confirm_restore", &[&kind_label(info.kind), &info.id, &profile])
                }
                Some(info) => {
                    let text = tf(
                        "save.detail_backup",
                        &[
                            &info.id,
                            &format_timestamp(info.created_unix_ns),
                            &kind_label(info.kind),
                            &pinned_label(info.pinned),
                            &info.files,
                            &format_size(info.bytes),
                        ],
                    );
                    let mut text = text.replace("\n\n", " — ").replace('\n', " · ");
                    if self.guard_active {
                        text.push_str(" — ");
                        text.push_str(t("save.queue_restore_hint"));
                    }
                    text
                }
                None => t("save.unknown").to_owned(),
            },
            SaveRow::StoreError => {
                if self.data.is_none() {
                    format!("{}\n\n{}", t("save.error.no_data"), t("save.refresh_help"))
                } else {
                    tf(
                        "save.help.error_detail",
                        &[&t("save.help.error_intro"), &self.list_error.clone().unwrap_or_default()],
                    )
                }
            }
            SaveRow::Empty => t("save.help.empty").to_owned(),
            SaveRow::LastResult => match &self.last_result {
                Some(text) => text.clone(),
                None => t("save.result_none").to_owned(),
            },
            SaveRow::Back => t("save.help.back").to_owned(),
        }
    }
}

/// Insert display break opportunities into long unbroken tokens (backup ids, paths) while
/// keeping all characters; the overlay wraps at whitespace only.
fn wrap_long_words(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for (index, word) in text.split_whitespace().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        if word.chars().count() <= 28 {
            out.push_str(word);
            continue;
        }
        let mut chunk = String::new();
        let mut count = 0usize;
        for ch in word.chars() {
            chunk.push(ch);
            count += 1;
            if (count >= 24 && ch == '-') || count >= 28 {
                out.push_str(&chunk);
                out.push(' ');
                chunk.clear();
                count = 0;
            }
        }
        if !chunk.is_empty() {
            out.push_str(&chunk);
        }
    }
    out
}

pub(super) fn kind_label(kind: BackupKind) -> String {
    match kind {
        BackupKind::Auto => t("save.kind.auto"),
        BackupKind::Manual => t("save.kind.manual"),
        BackupKind::PreRestore => t("save.kind.pre_restore"),
        BackupKind::PreImport => t("save.kind.pre_import"),
    }
    .to_owned()
}

pub(super) fn pinned_label(pinned: bool) -> String {
    if pinned { t("save.pinned") } else { t("save.unpinned") }.to_owned()
}

/// Readable UTC timestamp derived from the backup manifest's `created_unix_ns`.
pub(super) fn format_timestamp(created_unix_ns: u128) -> String {
    let seconds = (created_unix_ns / 1_000_000_000) as i64;
    let days = seconds.div_euclid(86_400);
    let within = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        within / 3600,
        (within % 3600) / 60
    )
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

/// Human-readable size using the active language's unit templates.
pub(super) fn format_size(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;
    const GIB: u64 = 1024 * MIB;
    if bytes >= GIB {
        tf("save.size.gib", &[&decimal_one(bytes as f64 / GIB as f64)])
    } else if bytes >= MIB {
        tf("save.size.mib", &[&decimal_one(bytes as f64 / MIB as f64)])
    } else if bytes >= KIB {
        tf("save.size.kib", &[&decimal_one(bytes as f64 / KIB as f64)])
    } else {
        tf("save.size.b", &[&bytes])
    }
}

/// One-line backup summary: pinned status, timestamp, file count, size, and id.
pub(super) fn format_summary(info: &BackupInfo) -> String {
    tf(
        "save.summary",
        &[
            &pinned_label(info.pinned),
            &format_timestamp(info.created_unix_ns),
            &info.files,
            &format_size(info.bytes),
            &info.id,
        ],
    )
}

/// Outcome text includes the restored backup id and the pre-restore backup's id and summary
/// (or explicitly states that none was needed).
pub(super) fn format_restore_outcome(outcome: &save_recovery::RestoreOutcome) -> String {
    let restored = tf(
        "save.outcome.restored",
        &[&outcome.files, &format_size(outcome.bytes), &outcome.backup_id],
    );
    let pre_restore = match &outcome.pre_restore_backup {
        Some(info) => tf("save.outcome.pre_restore", &[&format_summary(info)]),
        None => t("save.outcome.no_pre_restore").to_owned(),
    };
    format!("{restored}\n{pre_restore}")
}

#[cfg(test)]
pub(in crate::panels::f1) mod fixture {
    use super::*;
    use crate::player::save_recovery::{self, BackupInfo, BackupKind};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(1);

    /// A synthetic root under the OS temp directory; never a personal profile path.
    pub(in crate::panels::f1) fn temp_root(name: &str) -> PathBuf {
        let base = std::env::temp_dir();
        let root = base.join(format!(
            "indica-save-ui-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        assert!(root.starts_with(&base));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    /// Synthetic save data with nine files totalling 8,752 bytes (about 8.5 KiB).
    pub(in crate::panels::f1) fn seed_saves(data_dir: &Path, label: &str) {
        let saves = data_dir.join("saves");
        let storage = data_dir.join("storage");
        fs::create_dir_all(&saves).unwrap();
        fs::create_dir_all(&storage).unwrap();
        for (name, size) in [
            ("save-slot-1.dat", 1024u64),
            ("save-slot-2.dat", 1024),
            ("save-profile.dat", 512),
            ("meta.json", 128),
        ] {
            fs::write(saves.join(name), filled(label, size)).unwrap();
        }
        for (name, size) in [
            ("cache-a.bin", 2048u64),
            ("cache-b.bin", 1536),
            ("config.dat", 768),
            ("index.dat", 512),
            ("thumbnail.bin", 1200),
        ] {
            fs::write(storage.join(name), filled(label, size)).unwrap();
        }
    }

    fn filled(label: &str, size: u64) -> Vec<u8> {
        let pattern = format!("{label}|").into_bytes();
        (0..size as usize).map(|i| pattern[i % pattern.len()]).collect()
    }

    pub(in crate::panels::f1) fn make_backup(data_dir: &Path, kind: BackupKind) -> BackupInfo {
        save_recovery::create_backup(data_dir, &data_dir.join(save_recovery::BACKUP_DIR), kind).unwrap()
    }

    pub(in crate::panels::f1) fn write_marker(data_dir: &Path, body: &str) -> PathBuf {
        let marker = data_dir.join(".save-recovery").join("active");
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
        fs::write(&marker, body).unwrap();
        marker
    }

    pub(in crate::panels::f1) fn cleanup(root: &Path) {
        let _ = fs::remove_dir_all(root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::save_recovery::{self, BackupKind};
    use std::time::Duration;

    fn english<T>(f: impl FnOnce() -> T) -> T {
        i18n::in_english(f)
    }

    #[test]
    fn backups_are_newest_first_with_kind_pinned_timestamp_files_size_and_id() {
        let root = fixture::temp_root("list");
        fixture::seed_saves(&root, "original");
        // A second native profile with its own backup, plus a benchmark folder that must never be listed.
        let second = profiles::add(&root).unwrap().unwrap();
        assert_eq!(second.id, "p2");
        let p2_folder = profiles::folder(&root, &second.id);
        fixture::seed_saves(&p2_folder, "p2");
        let p2_backup = fixture::make_backup(&p2_folder, BackupKind::Manual);
        let benchmark_folder = root.join("profiles").join(profiles::BENCHMARK);
        fixture::seed_saves(&benchmark_folder, "benchmark");
        let _benchmark_backup = fixture::make_backup(&benchmark_folder, BackupKind::Manual);

        let auto = fixture::make_backup(&root, BackupKind::Auto);
        std::thread::sleep(Duration::from_millis(5));
        let manual = fixture::make_backup(&root, BackupKind::Manual);
        std::thread::sleep(Duration::from_millis(5));
        let pre_restore = fixture::make_backup(&root, BackupKind::PreRestore);
        std::thread::sleep(Duration::from_millis(5));
        let pre_import = fixture::make_backup(&root, BackupKind::PreImport);
        let pinned = save_recovery::pin_backup(&root.join("save-backups"), &manual.id).unwrap();
        assert!(pinned.pinned);

        let mut ui = SaveUi::default();
        ui.open(Some(root.clone()));
        assert_eq!(ui.profiles.len(), 2);
        assert_eq!(ui.profiles[0].profile.id, "main");
        assert_eq!(ui.profiles[1].profile.id, "p2");
        assert!(ui.profiles.iter().all(|entry| entry.profile.id != profiles::BENCHMARK));
        assert!(ui.list_error.is_none());
        assert!(!ui.guard_active);
        assert_eq!(ui.backups, save_recovery::backups(&root.join("save-backups")).unwrap());
        assert_eq!(ui.backups.len(), 4);
        assert_eq!(
            ui.backups.iter().map(|info| info.kind).collect::<Vec<_>>(),
            vec![BackupKind::PreImport, BackupKind::PreRestore, BackupKind::Manual, BackupKind::Auto]
        );
        assert!(!ui.backups.iter().any(|info| info.id == p2_backup.id));
        assert!(ui.backups.windows(2).all(|pair| pair[0].created_unix_ns >= pair[1].created_unix_ns));
        assert_eq!(ui.backups[2].id, manual.id);
        assert!(ui.backups[2].pinned);
        assert_eq!(ui.backups[3].files, 9);
        assert_eq!(ui.backups[3].bytes, 8_752);
        for info in [&auto, &manual, &pre_restore, &pre_import] {
            let found = ui.backups.iter().find(|candidate| candidate.id == info.id).expect("backup listed");
            assert_eq!(found.kind, info.kind);
            assert_eq!(found.created_unix_ns, info.created_unix_ns);
            assert_eq!(found.files, info.files);
            assert_eq!(found.bytes, info.bytes);
        }

        let rows = ui.rows();
        assert_eq!(
            rows,
            vec![
                SaveRow::Profile,
                SaveRow::Guard,
                SaveRow::Refresh,
                SaveRow::Create,
                SaveRow::Backup(0),
                SaveRow::Backup(1),
                SaveRow::Backup(2),
                SaveRow::Backup(3),
                SaveRow::LastResult,
                SaveRow::Back,
            ]
        );
        let entries = english(|| ui.entries());
        assert!(entries[0].1.contains("main"));
        assert_eq!(entries[1].1, "Inactive");
        assert_eq!(entries[4].0, "Pre-import backup");
        assert_eq!(entries[5].0, "Pre-restore backup");
        assert_eq!(entries[6].0, "Manual backup");
        assert_eq!(entries[7].0, "Automatic backup");
        for (i, info) in ui.backups.iter().enumerate() {
            let summary = &entries[4 + i].1;
            assert!(summary.contains(&info.id), "{summary}");
            assert!(summary.contains("files"), "{summary}");
            assert!(summary.contains("UTC"), "{summary}");
            assert!(summary.contains(if info.pinned { "Pinned" } else { "Not pinned" }), "{summary}");
        }
        let manual_summary = english(|| format_summary(ui.backups.iter().find(|b| b.id == manual.id).unwrap()));
        assert!(manual_summary.contains("Pinned"));
        assert!(manual_summary.contains("Manual backup") == false);
        assert!(manual_summary.contains("9 files"));
        assert!(manual_summary.contains("8.5 KiB"));
        assert!(manual_summary.contains(&manual.id));
        assert!(manual_summary.contains("UTC"));
        let help = english(|| ui.help(SaveRow::Backup(2), false));
        assert!(help.replace(' ', "").contains(&manual.id));
        assert!(help.contains("Manual backup"));
        assert!(help.contains("Pinned"));
        assert!(help.contains("9"));
        assert!(help.contains("8.5 KiB"));
        assert!(english(|| kind_label(BackupKind::Auto)) == "Automatic backup");
        assert!(english(|| kind_label(BackupKind::PreRestore)) == "Pre-restore backup");
        assert!(english(|| pinned_label(true)) == "Pinned");
        assert!(english(|| pinned_label(false)) == "Not pinned");
        assert!(english(|| format_timestamp(0)) == "1970-01-01 00:00 UTC");
        assert!(english(|| format_size(512)) == "512 B");
        assert!(english(|| format_size(1024)) == "1 KiB");
        assert!(english(|| format_size(8_752)) == "8.5 KiB");
        assert!(english(|| format_size(2 * 1024 * 1024)) == "2 MiB");

        // Switching profiles reloads only the selected profile's store; benchmark never appears.
        assert!(ui.select_profile(false));
        assert_eq!(ui.selected().unwrap().profile.id, "p2");
        assert_eq!(ui.backups, vec![p2_backup]);
        assert!(ui.select_profile(false));
        assert_eq!(ui.selected().unwrap().profile.id, "main");
        assert_eq!(ui.backups.len(), 4);
        assert!(ui.select_profile(true));
        assert_eq!(ui.selected().unwrap().profile.id, "p2");
        fixture::cleanup(&root);
    }

    #[test]
    fn manual_backup_is_created_only_by_the_explicit_action_for_the_selected_profile() {
        let root = fixture::temp_root("manual");
        fixture::seed_saves(&root, "original");
        let second = profiles::add(&root).unwrap().unwrap();
        let _ = second;
        let mut ui = SaveUi::default();
        ui.open(Some(root.clone()));
        assert!(ui.backups.is_empty());
        assert_eq!(ui.rows()[4], SaveRow::Empty);
        assert!(!root.join("save-backups").exists(), "opening and refreshing must not create a backup");
        ui.refresh();
        assert!(!root.join("save-backups").exists());
        assert_eq!(english(|| ui.entries()[4].0.clone()), "No backups yet");

        let message = english(|| ui.create_manual());
        assert!(message.starts_with("Manual backup created:"), "{message}");
        let stored = save_recovery::backups(&root.join("save-backups")).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].kind, BackupKind::Manual);
        assert_eq!(stored[0].files, 9);
        assert_eq!(stored[0].bytes, 8_752);
        assert!(message.contains(&stored[0].id));
        assert_eq!(ui.backups, stored);
        assert_eq!(ui.last_result.as_deref(), Some(message.as_str()));
        assert!(ui.rows().contains(&SaveRow::Backup(0)));
        assert_eq!(
            english(|| ui.help(SaveRow::LastResult, false)).split_whitespace().collect::<String>(),
            message.split_whitespace().collect::<String>()
        );
        // The other native profile's store was not touched.
        assert!(!root.join("profiles").join("p2").join("save-backups").exists());

        // A second explicit action makes another manual backup.
        let second_message = english(|| ui.create_manual());
        assert!(second_message.starts_with("Manual backup created:"));
        let stored = save_recovery::backups(&root.join("save-backups")).unwrap();
        assert_eq!(stored.len(), 2);
        assert!(stored.iter().all(|info| info.kind == BackupKind::Manual));
        assert_eq!(ui.backups, stored);
        fixture::cleanup(&root);
    }

    #[test]
    fn restore_creates_pre_restore_backup_and_reports_its_summary() {
        let root = fixture::temp_root("restore");
        fixture::seed_saves(&root, "original");
        let original = fixture::make_backup(&root, BackupKind::Manual);
        // Change the live save and add a settings container directory that restore must preserve.
        fs::write(root.join("saves").join("save-slot-1.dat"), b"changed-live").unwrap();
        let settings = root.join("saves").join("SettingsProfileSettings0");
        fs::create_dir_all(&settings).unwrap();
        fs::write(settings.join("settings.dat"), b"settings-live").unwrap();

        let mut ui = SaveUi::default();
        ui.open(Some(root.clone()));
        assert_eq!(ui.backups.len(), 1);
        assert_eq!(ui.backups[0].id, original.id);
        let message = english(|| ui.restore_selected(0));
        assert!(message.starts_with("Restore complete:"), "{message}");
        assert!(message.contains(&original.id), "{message}");
        assert!(message.contains("9 files"), "{message}");
        assert!(message.contains("8.5 KiB"), "{message}");
        assert!(message.contains("Pre-restore backup created first:"), "{message}");
        assert_eq!(ui.last_result.as_deref(), Some(message.as_str()));

        let after = save_recovery::backups(&root.join("save-backups")).unwrap();
        assert_eq!(after.len(), 2);
        let pre = after.iter().find(|info| info.kind == BackupKind::PreRestore).expect("pre-restore backup");
        assert!(message.contains(&pre.id), "pre-restore id must be in the visible outcome: {message}");
        assert!(message.contains("Not pinned") || message.contains("Pinned"));
        assert!(message.contains("UTC"));
        assert_eq!(ui.backups, after);
        // Restored content is back; settings container in live saves was preserved.
        assert_eq!(
            fs::read(root.join("saves").join("save-slot-1.dat")).unwrap(),
            fixture_filled("original", 1024)
        );
        assert_eq!(
            fs::read(root.join("saves").join("SettingsProfileSettings0").join("settings.dat")).unwrap(),
            b"settings-live"
        );
        // The pre-restore backup captured the changed live data.
        let pre_data = root.join("save-backups").join(&pre.id).join("data").join("saves").join("save-slot-1.dat");
        assert_eq!(fs::read(pre_data).unwrap(), b"changed-live");

        // With no current save data, no pre-restore backup is needed and the outcome says so.
        fs::remove_dir_all(root.join("saves")).unwrap();
        fs::remove_dir_all(root.join("storage")).unwrap();
        ui.refresh();
        let original_index = ui.backups.iter().position(|info| info.id == original.id).unwrap();
        let message = english(|| ui.restore_selected(original_index));
        assert!(message.starts_with("Restore complete:"), "{message}");
        assert!(
            message.contains("No pre-restore backup was needed because there was no current save data."),
            "{message}"
        );
        fixture::cleanup(&root);
    }

    fn fixture_filled(label: &str, size: u64) -> Vec<u8> {
        let pattern = format!("{label}|").into_bytes();
        (0..size as usize).map(|i| pattern[i % pattern.len()]).collect()
    }

    #[test]
    fn active_session_refusal_leaves_data_and_marker_untouched() {
        let root = fixture::temp_root("guard");
        fixture::seed_saves(&root, "original");
        let original = fixture::make_backup(&root, BackupKind::Manual);
        fs::write(root.join("saves").join("save-slot-1.dat"), b"live-before").unwrap();
        let marker = fixture::write_marker(&root, "pid=424242\ntoken=save-ui-test\n");
        let marker_bytes = fs::read(&marker).unwrap();
        let live_bytes = fs::read(root.join("saves").join("save-slot-1.dat")).unwrap();
        let before_backups = save_recovery::backups(&root.join("save-backups")).unwrap();

        let mut ui = SaveUi::default();
        ui.open(Some(root.clone()));
        assert!(ui.guard_active);
        let entries = english(|| ui.entries());
        assert_eq!(entries[1].1, "Active — backup and restore are queued for the next start");
        assert!(english(|| ui.help(SaveRow::Backup(0), false)).contains("Press Enter/A to queue restore for next start."));
        let confirm = english(|| ui.help(SaveRow::Backup(0), true));
        assert!(confirm.contains("Confirm queue restore of Manual backup"), "{confirm}");
        assert!(confirm.contains("current saves and storage for profile Player 1 are replaced"), "{confirm}");
        assert!(confirm.contains("pre-restore backup"), "{confirm}");
        assert!(confirm.contains("queue restore for next start"), "{confirm}");
        assert!(confirm.contains("Press Enter/A again to queue restore for next start, or Esc/B to cancel"), "{confirm}");
        let create_help = english(|| ui.help(SaveRow::Create, false));
        assert!(create_help.contains("queues a backup for the next start"), "{create_help}");
        assert!(create_help.contains("not unsaved in-memory state"), "{create_help}");
        let create_confirm = english(|| ui.help(SaveRow::Create, true));
        assert!(create_confirm.contains("Confirm queue backup for next start for profile Player 1"), "{create_confirm}");
        assert!(create_confirm.contains("not unsaved in-memory state"), "{create_confirm}");

        let message = english(|| ui.restore_selected(0));
        assert!(message.starts_with("Restore failed:"), "{message}");
        assert!(message.contains("a game session is active; save restore refused"), "{message}");
        assert_eq!(fs::read(&marker).unwrap(), marker_bytes, "active marker must not be removed or changed");
        assert_eq!(
            fs::read(root.join("saves").join("save-slot-1.dat")).unwrap(),
            live_bytes,
            "refused restore must not change live saves"
        );
        assert_eq!(
            save_recovery::backups(&root.join("save-backups")).unwrap(),
            before_backups,
            "refused restore must not create or delete backups"
        );
        assert_eq!(ui.backups, before_backups, "failure leaves the displayed list unchanged");
        assert_eq!(ui.last_result.as_deref(), Some(message.as_str()));

        let backup_message = english(|| ui.create_manual());
        assert!(backup_message.starts_with("Manual backup failed:"), "{backup_message}");
        assert!(backup_message.contains("a game session is active; save restore refused"), "{backup_message}");
        assert_eq!(fs::read(&marker).unwrap(), marker_bytes);
        assert_eq!(fs::read(root.join("saves").join("save-slot-1.dat")).unwrap(), live_bytes);
        assert_eq!(save_recovery::backups(&root.join("save-backups")).unwrap().len(), before_backups.len());
        assert_eq!(before_backups[0].id, original.id);
        fixture::cleanup(&root);
    }

    #[test]
    fn empty_and_corrupt_stores_and_missing_data_are_reported_honestly() {
        // Empty store: no error, explicit empty row, nothing created or deleted.
        let root = fixture::temp_root("empty");
        fixture::seed_saves(&root, "original");
        let mut ui = SaveUi::default();
        ui.open(Some(root.clone()));
        assert!(ui.backups.is_empty());
        assert!(ui.list_error.is_none());
        assert_eq!(ui.rows()[4], SaveRow::Empty);
        let entries = english(|| ui.entries());
        assert_eq!(entries[4].0, "No backups yet");
        assert_eq!(entries[4].1, "Use Create manual backup to make the first one");
        assert_eq!(english(|| ui.help(SaveRow::Empty, false)), "No verified backups exist for this profile yet. Create a manual backup to make the first one.");
        assert!(!root.join("save-backups").exists());
        assert!(!ui.has_pending());

        // Corrupt store: existing API error shown verbatim; corrupt directory is not deleted.
        let broken = root.join("save-backups").join("broken");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("manifest"), "not a manifest").unwrap();
        ui.refresh();
        assert!(ui.backups.is_empty());
        let error = ui.list_error.clone().expect("corrupt store must report an error");
        assert!(error.contains("invalid backup manifest") || error.contains("corrupt"), "{error}");
        assert_eq!(ui.rows()[4], SaveRow::StoreError);
        let entries = english(|| ui.entries());
        assert!(entries[4].1.contains(&error), "{:?}", entries[4]);
        let help = english(|| ui.help(SaveRow::StoreError, false));
        assert!(help.contains(&error), "{help}");
        assert!(help.contains("Nothing was changed or deleted."), "{help}");
        assert!(broken.exists(), "corrupt entry must not be deleted by the UI");
        assert_eq!(fs::read_to_string(broken.join("manifest")).unwrap(), "not a manifest");

        // Missing data folder (not started): honest unavailable state, no panic.
        let mut missing = SaveUi::default();
        missing.open(None);
        assert_eq!(missing.rows()[4], SaveRow::StoreError);
        let entries = english(|| missing.entries());
        assert_eq!(entries[4].1, "Profile data folder is not available yet.");
        assert!(english(|| missing.help(SaveRow::StoreError, false)).contains("Profile data folder is not available yet."));
        fixture::cleanup(&root);
    }

    #[test]
    fn guard_active_queues_backup_and_restore_with_pending_row_and_cancel() {
        let root = fixture::temp_root("queue");
        fixture::seed_saves(&root, "original");
        let backup = fixture::make_backup(&root, BackupKind::Manual);
        fs::write(root.join("saves").join("save-slot-1.dat"), b"live-changed").unwrap();
        let marker = fixture::write_marker(&root, "pid=888888\ntoken=queue-test\n");
        let marker_bytes = fs::read(&marker).unwrap();
        let backups_before = save_recovery::backups(&root.join("save-backups")).unwrap();
        let mut ui = SaveUi::default();
        ui.open(Some(root.clone()));
        assert!(ui.guard_active);
        let entries = english(|| ui.entries());
        assert_eq!(entries[2].0, "Refresh backup list");
        assert_eq!(entries[3].1, "Queue backup for next start");
        assert_eq!(entries.len(), 7, "no pending row before queuing");

        // Queue backup: on-disk wording, no backup written, marker untouched, pending row visible.
        let message = english(|| ui.queue_backup());
        assert!(message.starts_with("Backup queued for next start for Player 1 (main):"), "{message}");
        assert!(message.contains("captures on-disk save state at the next launch, not unsaved in-memory state"), "{message}");
        assert!(matches!(ui.pending, PendingRead::Valid(_)));
        assert_eq!(ui.pending, save_pending::read_pending(&root.join(".test-config")));
        assert!(root.join(".test-config").join("save-pending.txt").is_file());
        assert_eq!(save_recovery::backups(&root.join("save-backups")).unwrap(), backups_before, "queuing writes no backup");
        assert_eq!(fs::read(root.join("saves").join("save-slot-1.dat")).unwrap(), b"live-changed");
        assert_eq!(fs::read(&marker).unwrap(), marker_bytes);
        let rows = ui.rows();
        assert_eq!(rows[2], SaveRow::Pending);
        assert_eq!(rows.len(), 8);
        let entries = english(|| ui.entries());
        assert_eq!(entries[2].0, "Queued backup for Player 1 (main)");
        assert_eq!(entries[2].1, "Cancel");
        let help = english(|| ui.help(SaveRow::Pending, false));
        assert!(help.contains("Queued backup for Player 1 (main)"), "{help}");
        assert!(help.contains("not unsaved in-memory state"), "{help}");
        assert!(help.contains("Press Enter/A to cancel this queued request."), "{help}");
        let armed = english(|| ui.help(SaveRow::Pending, true));
        assert!(armed.contains("Confirm cancel of queued request?"), "{armed}");
        assert!(armed.contains("Saves and backups are not changed."), "{armed}");
        // A second queued request is refused while one is pending.
        let refused = english(|| ui.queue_backup());
        assert!(refused.contains("A queued request already exists"), "{refused}");
        let refused_restore = english(|| ui.queue_restore(0));
        assert!(refused_restore.contains("A queued request already exists"), "{refused_restore}");
        // Cancel clears only the pending file; marker and data stay untouched.
        let cancelled = english(|| ui.cancel_pending());
        assert_eq!(cancelled, "Queued request cancelled");
        assert!(!ui.has_pending());
        assert!(!root.join(".test-config").join("save-pending.txt").exists());
        assert_eq!(fs::read(&marker).unwrap(), marker_bytes);
        assert_eq!(save_recovery::backups(&root.join("save-backups")).unwrap(), backups_before);

        // Queue restore: explicit replace/pre-restore warning, nothing restored now.
        ui.refresh();
        let message = english(|| ui.queue_restore(0));
        assert!(message.starts_with("Restore queued for next start: Manual backup"), "{message}");
        assert!(message.contains(&backup.id), "{message}");
        assert!(message.contains("pre-restore backup is made first"), "{message}");
        let rows = ui.rows();
        assert_eq!(rows[2], SaveRow::Pending);
        let entries = english(|| ui.entries());
        assert_eq!(entries[2].0, "Queued restore for Player 1 (main)");
        let help = english(|| ui.help(SaveRow::Pending, false));
        assert!(help.replace(' ', "").contains(&backup.id), "{help}");
        assert!(help.contains("before the game session starts, the backup is restored"), "{help}");
        assert!(help.contains("replaces the current saves and storage for profile Player 1"), "{help}");
        assert!(help.contains("pre-restore backup of current save data is created automatically first"), "{help}");
        assert_eq!(fs::read(root.join("saves").join("save-slot-1.dat")).unwrap(), b"live-changed", "queuing does not restore");
        assert_eq!(save_recovery::backups(&root.join("save-backups")).unwrap(), backups_before);
        assert_eq!(fs::read(&marker).unwrap(), marker_bytes);
        assert_eq!(english(|| ui.cancel_pending()), "Queued request cancelled");
        fixture::cleanup(&root);
    }

    #[test]
    fn pending_row_is_visible_and_cancellable_for_a_deleted_or_invalid_target() {
        // Target profile deleted after the request was queued: row still visible and cancellable.
        let root = fixture::temp_root("pending-missing");
        fixture::seed_saves(&root, "main");
        let second = profiles::add(&root).unwrap().unwrap();
        let p2 = profiles::folder(&root, &second.id);
        fixture::seed_saves(&p2, "p2");
        let backup = fixture::make_backup(&p2, BackupKind::Manual);
        let config = root.join(".test-config");
        let request = save_pending::queue_restore(&config, &second.id, &backup.id).unwrap();
        assert!(profiles::remove(&root, &second.id).unwrap());
        let mut ui = SaveUi::default();
        ui.open(Some(root.clone()));
        assert_eq!(ui.pending, PendingRead::Valid(request));
        assert!(ui.rows().contains(&SaveRow::Pending), "pending row must remain visible when target profile is gone");
        let entries = english(|| ui.entries());
        assert_eq!(entries[2].0, "Queued restore for p2 (profile missing)");
        assert_eq!(entries[2].1, "Cancel");
        let help = english(|| ui.help(SaveRow::Pending, false));
        assert!(help.contains("The target profile no longer exists."), "{help}");
        assert!(help.contains("Saves and backups are not changed."), "{help}");
        assert_eq!(english(|| ui.cancel_pending()), "Queued request cancelled");
        assert!(!ui.has_pending());
        assert!(!ui.rows().contains(&SaveRow::Pending));
        assert!(!config.join("save-pending.txt").exists());

        // Corrupt/invalid pending file: row visible with Cancel; help reports the real reason.
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("save-pending.txt"), b"not a pending request").unwrap();
        ui.open(Some(root.clone()));
        assert!(matches!(ui.pending, PendingRead::Invalid(_)));
        assert_eq!(ui.rows()[2], SaveRow::Pending);
        let entries = english(|| ui.entries());
        assert_eq!(entries[2], ("Pending request".to_owned(), "Cancel".to_owned()));
        let help = english(|| ui.help(SaveRow::Pending, false));
        assert!(help.contains("could not be read safely"), "{help}");
        let armed = english(|| ui.help(SaveRow::Pending, true));
        assert!(armed.contains("Confirm cancel of queued request?"), "{armed}");
        assert_eq!(english(|| ui.cancel_pending()), "Queued request cancelled");
        assert!(!config.join("save-pending.txt").exists());
        assert!(!ui.has_pending());

        // Refresh re-reads the pending file from disk.
        let _ = save_pending::queue_backup(&config, "main").unwrap();
        ui.refresh();
        assert!(ui.has_pending());
        assert!(ui.rows().contains(&SaveRow::Pending));
        fixture::cleanup(&root);
    }

    #[test]
    fn queued_request_for_main_can_be_removed_after_profile_rename() {
        let root = fixture::temp_root("pending-rename");
        fixture::seed_saves(&root, "main");
        let config = root.join(".test-config");
        let _ = save_pending::queue_backup(&config, "main").unwrap();
        assert!(profiles::rename(&root, "main", "Renamed").unwrap());
        let mut ui = SaveUi::default();
        ui.open(Some(root.clone()));
        let entries = english(|| ui.entries());
        assert_eq!(entries[2].0, "Queued backup for Renamed (main)");
        assert_eq!(entries[2].1, "Cancel");
        assert_eq!(english(|| ui.cancel_pending()), "Queued request cancelled");
        assert!(!ui.has_pending());
        fixture::cleanup(&root);
    }

    const SAVE_KEYS: &[&str] = &[
        "save.title",
        "save.home_value",
        "save.row.profile",
        "save.row.guard",
        "save.row.refresh",
        "save.row.create",
        "save.row.store_error",
        "save.row.no_backups",
        "save.row.last_result",
        "save.row.back",
        "save.profile_value",
        "save.unknown",
        "save.guard.active",
        "save.guard.inactive",
        "save.guard.unknown",
        "save.refresh_value",
        "save.create_value",
        "save.no_backups_value",
        "save.back_value",
        "save.result_none",
        "save.kind.auto",
        "save.kind.manual",
        "save.kind.pre_restore",
        "save.kind.pre_import",
        "save.pinned",
        "save.unpinned",
        "save.summary",
        "save.size.b",
        "save.size.kib",
        "save.size.mib",
        "save.size.gib",
        "save.profile_help",
        "save.guard_help",
        "save.refresh_help",
        "save.create_help",
        "save.help.empty",
        "save.help.error_intro",
        "save.help.error_detail",
        "save.help.back",
        "save.detail_backup",
        "save.confirm_restore",
        "save.guard_warning",
        "save.confirm_footer",
        "save.backup.ok",
        "save.backup.failed",
        "save.outcome.restored",
        "save.outcome.pre_restore",
        "save.outcome.no_pre_restore",
        "save.outcome.failed",
        "save.refreshed",
        "save.error.no_data",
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
    fn save_locale_keys_are_in_all_twelve_catalogs_with_matching_placeholders() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../locales");
        let tags = ["en", "cs", "de", "es", "fr", "it", "pl", "pt-BR", "ru", "tr", "zh-CN", "zh-TW"];
        let english_text = fs::read_to_string(dir.join("en.json")).unwrap();
        let mut english_placeholders = std::collections::BTreeMap::new();
        for key in SAVE_KEYS {
            let value = locale_value(&english_text, key).unwrap_or_else(|| panic!("en.json missing {key}"));
            assert!(!value.is_empty(), "{key}");
            let lower = value.to_ascii_lowercase();
            assert!(!lower.contains("grand theft") && !lower.contains("gta"), "neutral wording violated by {key}: {value}");
            english_placeholders.insert(*key, placeholder_set(&value));
        }
        for tag in tags {
            let text = fs::read_to_string(dir.join(format!("{tag}.json"))).unwrap();
            assert_eq!(text.matches('\n').count(), text.matches("\r\n").count(), "{tag}: mixed line endings");
            for key in SAVE_KEYS {
                let value = locale_value(&text, key).unwrap_or_else(|| panic!("{tag}.json missing {key}"));
                assert!(!value.is_empty(), "{tag}: empty {key}");
                assert_eq!(
                    placeholder_set(&value),
                    english_placeholders[*key],
                    "{tag}: placeholders differ for {key}: {value}"
                );
            }
        }
        // The compiled catalogs built by build.rs include every new English key.
        english(|| {
            for key in SAVE_KEYS {
                assert_eq!(i18n::lookup(key).is_some(), true, "compiled English catalog missing {key}");
                assert_ne!(i18n::text(key), *key, "missing text for {key}");
            }
        });
    }

    #[test]
    fn existing_save_share_export_and_stage_engine_is_untouched_and_works_on_temp_dirs() {
        let root = fixture::temp_root("share");
        let data = root.join("profile-data");
        let share = root.join("exports");
        fixture::seed_saves(&data, "shared");
        let zip = crate::player::save_share::export(&data, &share, "save smoke").unwrap();
        assert!(zip.is_file());
        let names = crate::player::save_share::exports(&share);
        assert_eq!(names, vec!["save smoke.zip".to_owned()]);
        crate::player::save_share::stage(&data, &share, "save smoke.zip").unwrap();
        assert!(crate::player::save_share::staged(&data));
        // Existing F10 export/import functions are still present and wired in tools.rs.
        let tools = include_str!("tools.rs");
        assert!(tools.contains("pub(super) fn export_save"));
        assert!(tools.contains("pub(super) fn open_import"));
        assert!(tools.contains("fn import_save"));
        fixture::cleanup(&root);
    }
}
