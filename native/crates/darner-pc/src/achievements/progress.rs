//! Per-profile achievement progress: the file format, quiet initial sync, and atomic writes.
//! The `<id> <percent> <unlocked_unix>` lines keep the format Darner and earlier builds wrote;
//! comments carry optional quiet-sync metadata and are ignored by older readers.
//! (Format from Darner's achievements, GPL-3.0-or-later.)

use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::WORTH;

/// How long the quiet initial sync lasts from the first accepted progress report.
/// Title reports accepted while it is open are stored without unlock dates or notices;
/// once it elapses, a fresh observed unlock gets its real date and a notice.
pub(crate) const QUIET_SYNC_SECS: u64 = 60;
const HEADER: &str = "# id percent unlocked_unix\n";
const SYNC_PREFIX: &str = "# sync ";
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) percent: u8,
    /// Unix seconds of the first observed unlock; 0 while locked or when the unlock date is unknown.
    pub(crate) got: u64,
}

impl Entry {
    /// Unlocked exactly at 100%; the date may still be unknown (`got == 0`).
    pub(crate) fn unlocked(self) -> bool {
        self.percent >= 100
    }

    /// The observed unlock date, or `None` when the unlock date is unknown.
    pub(crate) fn date(self) -> Option<u64> {
        (self.unlocked() && self.got > 0).then_some(self.got)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Progress(pub(crate) [Entry; WORTH.len()]);

impl Default for Progress {
    fn default() -> Self {
        Progress([Entry::default(); WORTH.len()])
    }
}

impl Progress {
    pub(crate) fn unlocked_count(&self) -> usize {
        self.0.iter().filter(|entry| entry.unlocked()).count()
    }

    pub(crate) fn score(&self) -> u32 {
        self.0.iter().zip(WORTH).filter(|(entry, _)| entry.unlocked()).map(|(_, worth)| worth).sum()
    }

    /// The legacy text form (header and progress lines, no sync comment).
    pub(crate) fn text(&self) -> String {
        let mut text = String::from(HEADER);
        text.push_str(&self.entries_text());
        text
    }

    fn entries_text(&self) -> String {
        let mut text = String::new();
        for (i, e) in self.0.iter().enumerate().filter(|(_, e)| **e != Entry::default()) {
            let _ = writeln!(text, "{} {} {}", i + 1, e.percent, e.got);
        }
        text
    }

    /// Reads the progress lines. Malformed lines are skipped; of duplicate lines for one
    /// achievement the higher percent and earliest known unlock date win (a known date wins
    /// over an unknown one). An unlock date on a line below 100% is ignored.
    pub(crate) fn of(text: &str) -> Progress {
        let mut all = Progress::default();
        for line in text.lines() {
            if line.trim_start().starts_with('#') {
                continue;
            }
            let numbers: Option<Vec<u64>> = line.split_ascii_whitespace().map(|n| n.parse().ok()).collect();
            let Some([number, percent, got]) = numbers.as_deref() else { continue };
            if *percent > 100 {
                continue;
            }
            let Some(e) = usize::try_from(*number).ok().and_then(|n| all.0.get_mut(n.checked_sub(1)?)) else { continue };
            let pct = *percent as u8;
            e.percent = e.percent.max(pct);
            if pct == 100 {
                if e.got == 0 {
                    e.got = *got;
                } else if *got > 0 {
                    e.got = e.got.min(*got);
                }
            }
        }
        all
    }
}

/// Quiet initial-sync state persisted beside progress in a `# sync` comment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sync {
    pub(crate) quiet_started: u64,
    pub(crate) seeded: bool,
}

/// What changed when one title report was applied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Applied {
    pub(crate) changed: bool,
    /// The report crossed from below 100% to exactly 100%.
    pub(crate) unlocked: bool,
    /// A real unlock date was recorded (false during the quiet window, so no notice).
    pub(crate) dated: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Store {
    pub(crate) progress: Progress,
    pub(crate) sync: Sync,
}

impl Store {
    pub(crate) fn of(text: &str) -> Self {
        let mut sync = Sync::default();
        for line in text.lines() {
            let Some(rest) = line.trim_start().strip_prefix(SYNC_PREFIX) else { continue };
            let mut parts = rest.split_ascii_whitespace();
            let (Some(start), Some(seed), None) = (parts.next(), parts.next(), parts.next()) else { continue };
            let (Ok(quiet_started), Ok(seed)) = (start.parse::<u64>(), seed.parse::<u8>()) else { continue };
            if seed <= 1 {
                sync = Sync { quiet_started, seeded: seed == 1 };
            }
        }
        Store { progress: Progress::of(text), sync }
    }

    pub(crate) fn text(&self) -> String {
        let mut text = String::from(HEADER);
        if self.sync.quiet_started != 0 || self.sync.seeded {
            let _ = writeln!(text, "# sync {} {}", self.sync.quiet_started, u8::from(self.sync.seeded));
        }
        text.push_str(&self.progress.entries_text());
        text
    }

    /// A missing file is empty progress; any other read error is returned so a file that
    /// cannot be read is never written over.
    pub(crate) fn read(file: &Path) -> io::Result<Store> {
        match std::fs::read_to_string(file) {
            Ok(text) => Ok(Store::of(&text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Store::default()),
            Err(e) => Err(e),
        }
    }

    /// Writes through a unique temporary file, reads it back, then replaces `file`.
    pub(crate) fn write(&self, file: &Path) -> io::Result<()> {
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let bytes = self.text();
        let tmp = temp_sibling(file)?;
        let result = (|| {
            let mut handle = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
            handle.write_all(bytes.as_bytes())?;
            handle.sync_all()?;
            drop(handle);
            if std::fs::read(&tmp)? != bytes.as_bytes() {
                return Err(io::Error::other("achievement progress read-back mismatch"));
            }
            std::fs::rename(&tmp, file)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }

    /// Merges another store's progress without losing anything: higher percent wins, a known
    /// unlock date wins over an unknown one and the earliest known date wins when both are known.
    /// Sync state keeps a seeded window; otherwise the earlier quiet-window start is kept.
    pub(crate) fn merge(&mut self, other: &Store) {
        for (i, other_entry) in other.progress.0.iter().enumerate() {
            let entry = &mut self.progress.0[i];
            let other_unlocked = other_entry.unlocked();
            entry.percent = entry.percent.max(other_entry.percent);
            if entry.percent >= 100 {
                if entry.got == 0 {
                    entry.got = if other_unlocked { other_entry.got } else { 0 };
                } else if other_unlocked && other_entry.got > 0 {
                    entry.got = entry.got.min(other_entry.got);
                }
            } else {
                entry.got = 0;
            }
        }
        let seeded = self.sync.seeded || other.sync.seeded;
        let quiet_started = match (self.sync.quiet_started, other.sync.quiet_started) {
            (0, b) => b,
            (a, 0) => a,
            (a, b) => a.min(b),
        };
        self.sync = Sync { quiet_started, seeded };
    }

    /// Prepares the quiet-sync state for this start from the active profile's pre-existing
    /// save state. A genuinely new game (no save in the profile before launch) has no old
    /// progress to absorb, so its live reports are dated and noticed from the first unlock.
    /// Existing/imported saves keep the quiet initial sync unchanged.
    pub(crate) fn begin_session(&mut self, existing_save: bool) -> bool {
        if !existing_save && !self.sync.seeded {
            self.sync = Sync { quiet_started: 0, seeded: true };
            true
        } else {
            false
        }
    }

    /// Applies one report. Percent never goes down; equal or lower reports are ignored (and
    /// never backfill an unknown unlock date). The first accepted report starts the quiet
    /// window and is itself quiet; reports during the window record a 100% unlock with an
    /// unknown date (`got == 0`) and no notice; once the window has elapsed, a fresh 100%
    /// transition records the observed date and returns `dated` for the notice.
    pub(crate) fn apply(&mut self, number: u32, percent: u32, now: u64) -> Applied {
        let Some(entry) = (number as usize).checked_sub(1).and_then(|i| self.progress.0.get_mut(i)) else {
            return Applied::default();
        };
        if percent > 100 || percent <= u32::from(entry.percent) {
            return Applied::default();
        }
        let mut quiet = false;
        if !self.sync.seeded {
            if self.sync.quiet_started == 0 {
                self.sync.quiet_started = now.max(1);
                quiet = true;
            } else if now.saturating_sub(self.sync.quiet_started) >= QUIET_SYNC_SECS {
                self.sync.seeded = true;
            } else {
                quiet = true;
            }
        }
        let unlocked = percent == 100;
        entry.percent = percent as u8;
        let dated = unlocked && !quiet;
        if unlocked {
            entry.got = if dated { now.max(1) } else { 0 };
        }
        Applied { changed: true, unlocked, dated }
    }
}

fn temp_sibling(file: &Path) -> io::Result<PathBuf> {
    let folder = file.parent().unwrap_or_else(|| Path::new("."));
    let stem = file.file_name().and_then(|name| name.to_str()).unwrap_or("progress.txt");
    for _ in 0..32 {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = folder.join(format!(".{stem}.{}.{seq}.tmp", std::process::id()));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(io::Error::other("no free temporary file name"))
}
