//! Local per-session performance summaries (Option A).
//!
//! One v1 JSON line is recorded per real, non-benchmark profile session in
//! `<profile data>/.session-stats/sessions.jsonl`. The collector keeps only
//! bounded whole-session atomics and a fixed 1 ms histogram (1024 bins plus an
//! exact overflow count/sum); it never keeps every frame time, starts no
//! thread, performs no network I/O and writes only once when the existing
//! ending hook runs. Hard kills/power loss therefore produce no record.
//!
//! Schema v1 fields: `schema` (`indica-session-stats-v1`), `profile`,
//! `started_unix`/`ended_unix` (UTC seconds),
//! `duration_ms` (monotonic session length), `frames`, `avg_fps` (frames over
//! the sum of measured frame intervals), `low_1_fps` (1% low from the bounded
//! histogram), `longest_ms`, `console`, `resolution` (`WxH` or null), `clean`.
//! `low_1_fps` averages the slowest `ceil(frames/100)` frames: each 1 ms bin
//! keeps its count and exact nanosecond sum (partial-bin selection uses that
//! bin's mean); >=1024 ms uses an exact overflow count/sum. `longest_ms` is
//! the exact maximum. Console/resolution are captured at start, with actual
//! engine output size from `render::figures` used at finish when available.
//!
//! Compiled only with the non-default feature `session-history`; normal builds
//! exclude the module and its hooks entirely. When enabled, default is ON.
//! `DARNER_SESSION_STATS=0|off|false|no` (checked first) or
//! `session_stats = 0|off|false|no` in `settings.ini` opts out. Canonical
//! values `on/off`, `true/false`, `1/0`, `yes/no` are accepted
//! case-insensitively with surrounding whitespace; config lines may carry
//! `;`/`#` inline comments like the rest of `settings.ini`. The env value
//! wins when recognized; absent/blank/unrecognized values fall through to
//! config and then the default ON. The F10 toggle/history page is a later slice.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Schema identifier written in every record and required by the v1 parser.
pub const SCHEMA_V1: &str = "indica-session-stats-v1";
/// Per-profile directory holding session history.
pub const STATS_DIR: &str = ".session-stats";
/// History file name inside [`STATS_DIR`].
pub const SESSIONS_FILE: &str = "sessions.jsonl";
/// Newest records retained per profile.
pub const MAX_SESSIONS: usize = 50;
/// Upper bound read from `sessions.jsonl` (newest 50 records need far less).
pub const MAX_STATS_FILE_BYTES: u64 = 256 * 1024;
/// Environment opt-out (recognized values `0|off|false|no` disable; default ON).
pub const OPT_OUT_ENV: &str = "DARNER_SESSION_STATS";
/// Future F10 settings key / settings.ini key for opt-out.
pub const OPT_OUT_KEY: &str = "session_stats";

const MAX_LINE_BYTES: usize = 4096;
const MAX_STRING_BYTES: usize = 512;
const MAX_CONSOLE_CHARS: usize = 128;
const MAX_SETTINGS_BYTES: u64 = 64 * 1024;
/// Histogram bins cover `[0,1024)` ms at 1 ms resolution; >=1024 ms is overflow.
const HIST_BINS: usize = 1024;
const MS_NS: u64 = 1_000_000;

/// One stored v1 session summary. Fields are non-personal local performance
/// metrics; `profile` is the internal non-display profile id.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionRecord {
    pub profile: String,
    pub started_unix: u64,
    pub ended_unix: u64,
    pub duration_ms: u64,
    pub frames: u64,
    pub avg_fps: f64,
    pub low_1_fps: f64,
    pub longest_ms: f64,
    pub console: String,
    pub resolution: Option<(u32, u32)>,
    pub clean: bool,
}

struct ActiveSession {
    profile: String,
    profile_dir: PathBuf,
    started: Instant,
    started_unix: u64,
    console: String,
    resolution: Option<(u32, u32)>,
}

struct HistBin {
    count: AtomicU64,
    sum_ns: AtomicU64,
}

static HIST: [HistBin; HIST_BINS] = [const {
    HistBin { count: AtomicU64::new(0), sum_ns: AtomicU64::new(0) }
}; HIST_BINS];

static OVERFLOW_COUNT: AtomicU64 = AtomicU64::new(0);
static OVERFLOW_SUM_NS: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);
static SUM_NS: AtomicU64 = AtomicU64::new(0);
static MAX_NS: AtomicU64 = AtomicU64::new(0);
static IN_FLIGHT: AtomicU64 = AtomicU64::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static STATE: Mutex<Option<ActiveSession>> = Mutex::new(None);

#[cfg(windows)]
fn metadata_is_reparse(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn metadata_is_reparse(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn sessions_path(profile_dir: &Path) -> PathBuf {
    profile_dir.join(STATS_DIR).join(SESSIONS_FILE)
}

fn safe_profile_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

fn bounded_console(text: &str) -> String {
    text.trim().chars().take(MAX_CONSOLE_CHARS).collect()
}

fn normalize_resolution(resolution: Option<(u32, u32)>) -> Option<(u32, u32)> {
    resolution.filter(|&(width, height)| width > 0 && height > 0)
}

/// Decides whether recording is enabled. Default is ON. `env_value` and
/// `config_value` are tested independently (the caller supplies values so the
/// decision is pure for tests): recognized env wins; otherwise config is
/// checked; `0/off/false/no` disable and `1/on/true/yes` enable
/// case-insensitively with whitespace trimmed; absent/blank/unrecognized
/// values fall through and ultimately leave the default ON. Config strings
/// may include `;`/`#` inline comments; env strings are trimmed only.
pub fn enabled_from(env_value: Option<&str>, config_value: Option<&str>) -> bool {
    let parse = |value: Option<&str>, strip_comment: bool| -> Option<bool> {
        let value = value?;
        let value = if strip_comment {
            value.split([';', '#']).next().unwrap_or("")
        } else {
            value
        };
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        match value.to_ascii_lowercase().as_str() {
            "0" | "off" | "false" | "no" => Some(false),
            "1" | "on" | "true" | "yes" => Some(true),
            _ => None,
        }
    };
    parse(env_value, false).or_else(|| parse(config_value, true)).unwrap_or(true)
}

/// Bounded raw `settings.ini` scan for the future F10 opt-out key. It follows
/// the existing INI conventions: strips a UTF-8 BOM, skips blank/comment/section
/// lines, trims key/value, drops `;`/`#` inline comments from values, matches
/// the key case-insensitively, and lets the last matching entry within the
/// bounded read win (matching the settings file's last-line update semantics).
fn config_opt_out_value(settings_path: &Path) -> Option<String> {
    let file = open_read_regular(settings_path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_SETTINGS_BYTES).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut found = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') || line.starts_with('[') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        if key.trim().eq_ignore_ascii_case(OPT_OUT_KEY) {
            let value = value.split([';', '#']).next().unwrap_or("").trim();
            found = Some(value.to_owned());
        }
    }
    found
}

fn reset_counters() {
    FRAMES.store(0, Ordering::Relaxed);
    SUM_NS.store(0, Ordering::Relaxed);
    MAX_NS.store(0, Ordering::Relaxed);
    OVERFLOW_COUNT.store(0, Ordering::Relaxed);
    OVERFLOW_SUM_NS.store(0, Ordering::Relaxed);
    for bin in &HIST {
        bin.count.store(0, Ordering::Relaxed);
        bin.sum_ns.store(0, Ordering::Relaxed);
    }
}

/// Feeds one presented frame interval into the active session collector.
/// Called from [`crate::render::frames::shown`]. Zero intervals (the first
/// present whose previous timestamp is unknown) are ignored. The fast path is
/// a single atomic load when no session is active.
pub(crate) fn frame(took: Duration) {
    if took.is_zero() || !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    IN_FLIGHT.fetch_add(1, Ordering::AcqRel);
    if !ACTIVE.load(Ordering::Acquire) {
        IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
        return;
    }
    let ns = u64::try_from(took.as_nanos()).unwrap_or(u64::MAX);
    FRAMES.fetch_add(1, Ordering::Relaxed);
    SUM_NS.fetch_add(ns, Ordering::Relaxed);
    MAX_NS.fetch_max(ns, Ordering::Relaxed);
    let bin = (ns / MS_NS) as usize;
    if bin < HIST_BINS {
        let slot = &HIST[bin];
        slot.count.fetch_add(1, Ordering::Relaxed);
        slot.sum_ns.fetch_add(ns, Ordering::Relaxed);
    } else {
        OVERFLOW_COUNT.fetch_add(1, Ordering::Relaxed);
        OVERFLOW_SUM_NS.fetch_add(ns, Ordering::Relaxed);
    }
    IN_FLIGHT.fetch_sub(1, Ordering::Release);
}

struct Metrics {
    frames: u64,
    avg_fps: f64,
    low_1_fps: f64,
    longest_ms: f64,
}

fn snapshot_metrics() -> Option<Metrics> {
    let frames = FRAMES.load(Ordering::Relaxed);
    let sum_ns = SUM_NS.load(Ordering::Relaxed);
    if frames == 0 || sum_ns == 0 {
        return None;
    }
    let avg_fps = frames as f64 * 1e9 / sum_ns as f64;
    let k = frames.div_ceil(100).max(1);
    let mut need = k;
    let mut selected_ns: u128 = 0;

    let overflow_count = OVERFLOW_COUNT.load(Ordering::Relaxed);
    if overflow_count > 0 && need > 0 {
        let take = overflow_count.min(need);
        let sum = u128::from(OVERFLOW_SUM_NS.load(Ordering::Relaxed));
        selected_ns += sum * u128::from(take) / u128::from(overflow_count);
        need -= take;
    }
    if need > 0 {
        for index in (0..HIST_BINS).rev() {
            let bin = &HIST[index];
            let count = bin.count.load(Ordering::Relaxed);
            if count == 0 {
                continue;
            }
            let take = count.min(need);
            let sum = u128::from(bin.sum_ns.load(Ordering::Relaxed));
            selected_ns += sum * u128::from(take) / u128::from(count);
            need -= take;
            if need == 0 {
                break;
            }
        }
    }
    if need != 0 || selected_ns == 0 {
        // Defensive fallback only; the histogram counts always match frames.
        let fallback = u128::from(MAX_NS.load(Ordering::Relaxed).max(1));
        selected_ns = fallback.saturating_mul(u128::from(k));
    }
    let low_1_fps = k as f64 * 1e9 / selected_ns as f64;
    let longest_ms = MAX_NS.load(Ordering::Relaxed) as f64 / 1e6;
    Some(Metrics { frames, avg_fps, low_1_fps, longest_ms })
}

/// Resolves opt-out from env/config and starts a session collector. Production
/// calls this from `start.rs` after the active profile is known.
pub(crate) fn start(
    profile_dir: &Path,
    profile_id: Option<&str>,
    console: &str,
    resolution: Option<(u32, u32)>,
    settings_path: &Path,
) -> bool {
    let env = std::env::var(OPT_OUT_ENV).ok();
    let config = config_opt_out_value(settings_path);
    start_configured(profile_dir, profile_id, console, resolution, env.as_deref(), config.as_deref())
}

/// Testable start with explicit env/config values. Starts only for a real,
/// non-benchmark profile whose existing real directory is usable.
pub(crate) fn start_configured(
    profile_dir: &Path,
    profile_id: Option<&str>,
    console: &str,
    resolution: Option<(u32, u32)>,
    env_value: Option<&str>,
    config_value: Option<&str>,
) -> bool {
    if !enabled_from(env_value, config_value) {
        return false;
    }
    let Some(profile) = profile_id.map(str::trim).filter(|id| safe_profile_id(id)) else {
        return false;
    };
    if profile.eq_ignore_ascii_case(crate::player::profiles::BENCHMARK) {
        return false;
    }
    if profile_dir.as_os_str().is_empty() {
        return false;
    }
    let Ok(meta) = fs::symlink_metadata(profile_dir) else {
        return false;
    };
    if !meta.is_dir() || metadata_is_reparse(&meta) {
        return false;
    }
    let mut guard = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    if guard.is_some() {
        return false;
    }
    reset_counters();
    let console = bounded_console(console);
    let console = if console.is_empty() { "Unknown".to_owned() } else { console };
    *guard = Some(ActiveSession {
        profile: profile.to_owned(),
        profile_dir: profile_dir.to_path_buf(),
        started: Instant::now(),
        started_unix: unix_now(),
        console,
        resolution: normalize_resolution(resolution),
    });
    ACTIVE.store(true, Ordering::Release);
    true
}

/// Production ending hook (`system::ending::last_things(clean)`). Reads only
/// lock-free model state; resolution is the one captured at session start so
/// this is safe on the existing crash thread without taking settings locks.
pub(crate) fn finish(clean: bool) {
    let model = crate::system::model();
    let end_console = (!model.trim().is_empty()).then_some(model);
    let end_resolution = crate::render::figures::output_size().map(|[width, height]| (width, height));
    match finish_with(clean, end_console, end_resolution) {
        Ok(Some(record)) => tracing::info!(
            frames = record.frames,
            avg_fps = record.avg_fps,
            low_1_fps = record.low_1_fps,
            clean = record.clean,
            "session stats: recorded session summary"
        ),
        Ok(None) => {}
        Err(why) => tracing::warn!("session stats: session summary not recorded: {why}"),
    }
}

/// Testable finish with optional end-time console/resolution overrides. Takes
/// and clears the active session before returning, so repeated calls are
/// no-ops. Returns `Ok(None)` for no active session or zero measured frames.
/// It may briefly wait (spin/yield) for an in-flight frame update and performs
/// one bounded synchronous storage write+rename, so it can block on filesystem
/// I/O; callers on the ending hook treat `Err` as non-fatal (warn and continue).
pub(crate) fn finish_with(clean: bool, end_console: Option<&str>, end_resolution: Option<(u32, u32)>) -> Result<Option<SessionRecord>, String> {
    let mut guard = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(session) = guard.take() else {
        return Ok(None);
    };
    ACTIVE.store(false, Ordering::Release);
    while IN_FLIGHT.load(Ordering::Acquire) != 0 {
        std::thread::yield_now();
    }
    let Some(metrics) = snapshot_metrics() else {
        return Ok(None);
    };
    let console = end_console
        .map(bounded_console)
        .filter(|text| !text.is_empty())
        .unwrap_or(session.console);
    let record = SessionRecord {
        profile: session.profile,
        started_unix: session.started_unix,
        ended_unix: unix_now().max(session.started_unix),
        duration_ms: u64::try_from(session.started.elapsed().as_millis()).unwrap_or(u64::MAX),
        frames: metrics.frames,
        avg_fps: metrics.avg_fps,
        low_1_fps: metrics.low_1_fps,
        longest_ms: metrics.longest_ms,
        console,
        resolution: normalize_resolution(end_resolution).or(session.resolution),
        clean,
    };
    store_record(&session.profile_dir, &record)?;
    Ok(Some(record))
}

/// Reads at most [`MAX_SESSIONS`] (50) valid newest-first summaries from a
/// profile's history file. Missing/unreadable/corrupt/reparse files or
/// malformed lines yield an empty/partial safe list, never a panic or an error
/// to the caller. Reading is bounded to [`MAX_STATS_FILE_BYTES`].
pub fn read_sessions(profile_dir: &Path) -> Vec<SessionRecord> {
    let path = sessions_path(profile_dir);
    if ensure_regular_or_missing(&path, "session stats file").is_err() {
        return Vec::new();
    }
    let Ok(file) = open_read_regular(&path) else {
        return Vec::new();
    };
    let mut bytes = Vec::new();
    if file.take(MAX_STATS_FILE_BYTES).read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let mut records: Vec<SessionRecord> = parse_lines(&bytes).into_iter().map(|(record, _)| record).collect();
    records.sort_by_key(|record| (record.started_unix, record.ended_unix));
    records.reverse();
    records.truncate(MAX_SESSIONS);
    records
}

#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
#[cfg(windows)]
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

fn ensure_regular_or_missing(path: &Path, label: &str) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if metadata_is_reparse(&meta) => Err(format!("{label} is a reparse point (symlink/junction): {}", path.display())),
        Ok(meta) if !meta.is_file() => Err(format!("{label} is not a regular file: {}", path.display())),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("could not inspect {label} {}: {error}", path.display())),
    }
}

fn open_read_regular(path: &Path) -> std::io::Result<File> {
    ensure_regular_or_missing(path, "file").map_err(|why| std::io::Error::new(std::io::ErrorKind::InvalidInput, why))?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if metadata_is_reparse(&meta) || !meta.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "opened handle is not a regular non-reparse file"));
    }
    Ok(file)
}

fn open_write_regular(path: &Path) -> std::io::Result<File> {
    ensure_regular_or_missing(path, "temporary stats file").map_err(|why| std::io::Error::new(std::io::ErrorKind::InvalidInput, why))?;
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if metadata_is_reparse(&meta) || !meta.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "opened handle is not a regular non-reparse file"));
    }
    Ok(file)
}

#[cfg(unix)]
fn sync_dir_best_effort(dir: &Path) {
    if let Ok(file) = File::open(dir) {
        let _ = file.sync_all();
    }
}

#[cfg(windows)]
fn sync_dir_best_effort(dir: &Path) {
    use std::os::windows::fs::OpenOptionsExt;
    if let Ok(file) = OpenOptions::new().read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(dir) {
        // FlushFileBuffers on a directory handle is best-effort and may be
        // unsupported; ignore failures and make no durability guarantee.
        let _ = file.sync_all();
    }
}

#[cfg(not(any(unix, windows)))]
fn sync_dir_best_effort(_dir: &Path) {}

fn parse_lines(bytes: &[u8]) -> Vec<(SessionRecord, String)> {
    let mut records = Vec::new();
    for raw in bytes.split(|&byte| byte == b'\n') {
        let line = raw.strip_suffix(b"\r").unwrap_or(raw);
        if line.is_empty() || line.len() > MAX_LINE_BYTES {
            continue;
        }
        let Ok(text) = std::str::from_utf8(line) else { continue };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        if let Ok(record) = parse_record(text) {
            records.push((record, text.to_owned()));
        }
    }
    records
}

fn load_existing(path: &Path) -> Result<Vec<(SessionRecord, String)>, String> {
    ensure_regular_or_missing(path, "session stats file")?;
    let file = match open_read_regular(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("could not open {}: {error}", path.display())),
    };
    let mut bytes = Vec::new();
    file.take(MAX_STATS_FILE_BYTES).read_to_end(&mut bytes).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    Ok(parse_lines(&bytes))
}

fn store_record(profile_dir: &Path, record: &SessionRecord) -> Result<(), String> {
    let profile_meta = fs::symlink_metadata(profile_dir).map_err(|e| format!("profile directory is missing or unreadable: {e}"))?;
    if !profile_meta.is_dir() || metadata_is_reparse(&profile_meta) {
        return Err("profile path is not a real directory".to_owned());
    }
    let dir = profile_dir.join(STATS_DIR);
    fs::create_dir_all(&dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    let dir_meta = fs::symlink_metadata(&dir).map_err(|e| format!("could not inspect {}: {e}", dir.display()))?;
    if !dir_meta.is_dir() || metadata_is_reparse(&dir_meta) {
        return Err(format!("{} is not a real directory", dir.display()));
    }
    let path = dir.join(SESSIONS_FILE);
    let mut all = load_existing(&path)?;
    all.push((record.clone(), serialize_record(record)));
    all.sort_by_key(|(record, _)| (record.started_unix, record.ended_unix));
    if all.len() > MAX_SESSIONS {
        let drop_count = all.len() - MAX_SESSIONS;
        all.drain(..drop_count);
    }
    let mut text = String::new();
    for (_, line) in &all {
        text.push_str(line);
        text.push('\n');
    }
    atomic_write(&dir, &path, text.as_bytes())
}

fn atomic_write(dir: &Path, dest: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = dir.join(format!("{SESSIONS_FILE}.tmp"));
    let mut touched = false;
    let result = (|| -> Result<(), String> {
        ensure_regular_or_missing(&tmp, "temporary session stats file")?;
        touched = true;
        let mut file = open_write_regular(&tmp).map_err(|e| format!("could not create {}: {e}", tmp.display()))?;
        file.write_all(bytes).map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
        file.sync_all().map_err(|e| format!("could not sync {}: {e}", tmp.display()))?;
        drop(file);
        ensure_regular_or_missing(dest, "session stats file")?;
        fs::rename(&tmp, dest).map_err(|e| format!("could not replace {}: {e}", dest.display()))?;
        sync_dir_best_effort(dir);
        Ok(())
    })();
    if result.is_err() && touched {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn json_string(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn serialize_record(record: &SessionRecord) -> String {
    let resolution = match record.resolution {
        Some((width, height)) => format!("\"{width}x{height}\""),
        None => "null".to_owned(),
    };
    format!(
        "{{\"schema\":\"{SCHEMA_V1}\",\"profile\":{},\"started_unix\":{},\"ended_unix\":{},\"duration_ms\":{},\"frames\":{},\"avg_fps\":{},\"low_1_fps\":{},\"longest_ms\":{},\"console\":{},\"resolution\":{},\"clean\":{}}}",
        json_string(&record.profile),
        record.started_unix,
        record.ended_unix,
        record.duration_ms,
        record.frames,
        record.avg_fps,
        record.low_1_fps,
        record.longest_ms,
        json_string(&record.console),
        resolution,
        record.clean
    )
}

#[derive(Debug)]
enum JsonValue {
    Str(String),
    Num(String),
    Bool(bool),
    Null,
}

struct JsonParser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    at: usize,
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while matches!(self.bytes.get(self.at), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.at += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn expect(&mut self, byte: u8) -> Result<(), String> {
        if self.peek() == Some(byte) {
            self.at += 1;
            Ok(())
        } else {
            Err("unexpected JSON token".to_owned())
        }
    }

    fn take_hex4(&mut self) -> Result<u16, String> {
        let end = self.at.checked_add(4).filter(|&end| end <= self.bytes.len()).ok_or_else(|| "truncated unicode escape".to_owned())?;
        let mut value = 0u16;
        for &byte in &self.bytes[self.at..end] {
            let digit = match byte {
                b'0'..=b'9' => u16::from(byte - b'0'),
                b'a'..=b'f' => u16::from(byte - b'a') + 10,
                b'A'..=b'F' => u16::from(byte - b'A') + 10,
                _ => return Err("invalid unicode escape".to_owned()),
            };
            value = (value << 4) | digit;
        }
        self.at = end;
        Ok(value)
    }

    fn string(&mut self) -> Result<String, String> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            let Some(&byte) = self.bytes.get(self.at) else {
                return Err("unterminated JSON string".to_owned());
            };
            self.at += 1;
            match byte {
                b'"' => return Ok(out),
                b'\\' => {
                    let Some(&escape) = self.bytes.get(self.at) else {
                        return Err("truncated JSON escape".to_owned());
                    };
                    self.at += 1;
                    match escape {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{08}'),
                        b'f' => out.push('\u{0c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let high = self.take_hex4()?;
                            let code = if (0xD800..=0xDBFF).contains(&high) {
                                self.expect(b'\\')?;
                                self.expect(b'u')?;
                                let low = self.take_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err("invalid unicode surrogate".to_owned());
                                }
                                0x10000 + ((u32::from(high) - 0xD800) << 10) + (u32::from(low) - 0xDC00)
                            } else if (0xDC00..=0xDFFF).contains(&high) {
                                return Err("unpaired unicode surrogate".to_owned());
                            } else {
                                u32::from(high)
                            };
                            let ch = char::from_u32(code).ok_or_else(|| "invalid unicode escape".to_owned())?;
                            out.push(ch);
                        }
                        _ => return Err("unsupported JSON escape".to_owned()),
                    }
                }
                0..=0x1f => return Err("raw control character in JSON string".to_owned()),
                0x20..=0x7f => out.push(byte as char),
                _ => {
                    self.at -= 1;
                    let ch = self.text[self.at..].chars().next().ok_or_else(|| "invalid UTF-8 in JSON string".to_owned())?;
                    self.at += ch.len_utf8();
                    out.push(ch);
                }
            }
            if out.len() > MAX_STRING_BYTES {
                return Err("JSON string too long".to_owned());
            }
        }
    }

    fn literal(&mut self, word: &str) -> Result<(), String> {
        if self.text[self.at..].starts_with(word) {
            self.at += word.len();
            Ok(())
        } else {
            Err("invalid JSON literal".to_owned())
        }
    }

    fn number(&mut self) -> Result<String, String> {
        let start = self.at;
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.at += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err("leading zero in JSON number".to_owned());
                }
            }
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.at += 1;
                }
            }
            _ => return Err("invalid JSON number".to_owned()),
        }
        if self.peek() == Some(b'.') {
            self.at += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err("invalid JSON fraction".to_owned());
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.at += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err("invalid JSON exponent".to_owned());
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.at += 1;
            }
        }
        let raw = &self.text[start..self.at];
        if raw.len() > 64 {
            return Err("JSON number too long".to_owned());
        }
        Ok(raw.to_owned())
    }

    fn value(&mut self) -> Result<JsonValue, String> {
        match self.peek() {
            Some(b'"') => Ok(JsonValue::Str(self.string()?)),
            Some(b't') => {
                self.literal("true")?;
                Ok(JsonValue::Bool(true))
            }
            Some(b'f') => {
                self.literal("false")?;
                Ok(JsonValue::Bool(false))
            }
            Some(b'n') => {
                self.literal("null")?;
                Ok(JsonValue::Null)
            }
            Some(b'-' | b'0'..=b'9') => Ok(JsonValue::Num(self.number()?)),
            _ => Err("unsupported JSON value".to_owned()),
        }
    }

    fn object(&mut self) -> Result<BTreeMap<String, JsonValue>, String> {
        self.skip_ws();
        self.expect(b'{')?;
        let mut fields = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.at += 1;
        } else {
            loop {
                self.skip_ws();
                let key = self.string()?;
                self.skip_ws();
                self.expect(b':')?;
                self.skip_ws();
                let value = self.value()?;
                if fields.insert(key, value).is_some() {
                    return Err("duplicate JSON field".to_owned());
                }
                self.skip_ws();
                match self.peek() {
                    Some(b',') => self.at += 1,
                    Some(b'}') => {
                        self.at += 1;
                        break;
                    }
                    _ => return Err("expected ',' or '}'".to_owned()),
                }
            }
        }
        self.skip_ws();
        if self.at != self.bytes.len() {
            return Err("trailing characters after JSON object".to_owned());
        }
        Ok(fields)
    }
}

fn field<'a>(fields: &'a BTreeMap<String, JsonValue>, name: &str) -> Result<&'a JsonValue, String> {
    fields.get(name).ok_or_else(|| format!("missing field '{name}'"))
}

fn string_field<'a>(fields: &'a BTreeMap<String, JsonValue>, name: &str) -> Result<&'a str, String> {
    match field(fields, name)? {
        JsonValue::Str(text) => Ok(text),
        _ => Err(format!("field '{name}' is not a string")),
    }
}

fn u64_field(fields: &BTreeMap<String, JsonValue>, name: &str) -> Result<u64, String> {
    match field(fields, name)? {
        JsonValue::Num(raw) if raw.bytes().all(|b| b.is_ascii_digit()) => raw.parse::<u64>().map_err(|_| format!("invalid integer field '{name}'")),
        _ => Err(format!("field '{name}' is not an unsigned integer")),
    }
}

fn f64_field(fields: &BTreeMap<String, JsonValue>, name: &str) -> Result<f64, String> {
    match field(fields, name)? {
        JsonValue::Num(raw) => {
            let value = raw.parse::<f64>().map_err(|_| format!("invalid number field '{name}'"))?;
            if value.is_finite() && value >= 0.0 {
                Ok(value)
            } else {
                Err(format!("out-of-range number field '{name}'"))
            }
        }
        _ => Err(format!("field '{name}' is not a number")),
    }
}

fn bool_field(fields: &BTreeMap<String, JsonValue>, name: &str) -> Result<bool, String> {
    match field(fields, name)? {
        JsonValue::Bool(value) => Ok(*value),
        _ => Err(format!("field '{name}' is not a boolean")),
    }
}

fn resolution_field(fields: &BTreeMap<String, JsonValue>, name: &str) -> Result<Option<(u32, u32)>, String> {
    match field(fields, name)? {
        JsonValue::Null => Ok(None),
        JsonValue::Str(text) => {
            let (width, height) = text.split_once('x').ok_or_else(|| "invalid resolution format".to_owned())?;
            let width = width.parse::<u32>().map_err(|_| "invalid resolution width".to_owned())?;
            let height = height.parse::<u32>().map_err(|_| "invalid resolution height".to_owned())?;
            if width == 0 || height == 0 {
                return Err("resolution dimensions must be non-zero".to_owned());
            }
            Ok(Some((width, height)))
        }
        _ => Err("resolution is not a string or null".to_owned()),
    }
}

/// Parses and validates one v1 JSON line. Unknown fields are ignored for
/// forward compatibility; wrong schema, duplicate/missing fields, wrong types,
/// invalid numbers or malformed JSON return an error (callers skip the line).
pub fn parse_record(line: &str) -> Result<SessionRecord, String> {
    let line = line.trim();
    if line.is_empty() || line.len() > MAX_LINE_BYTES {
        return Err("empty or oversized record".to_owned());
    }
    let mut parser = JsonParser { text: line, bytes: line.as_bytes(), at: 0 };
    let fields = parser.object()?;
    if string_field(&fields, "schema")? != SCHEMA_V1 {
        return Err("unsupported session stats schema".to_owned());
    }
    let profile = string_field(&fields, "profile")?;
    if !safe_profile_id(profile) {
        return Err("invalid profile id".to_owned());
    }
    let started_unix = u64_field(&fields, "started_unix")?;
    let ended_unix = u64_field(&fields, "ended_unix")?;
    if ended_unix < started_unix {
        return Err("ended_unix precedes started_unix".to_owned());
    }
    let duration_ms = u64_field(&fields, "duration_ms")?;
    let frames = u64_field(&fields, "frames")?;
    if frames == 0 {
        return Err("frames must be positive".to_owned());
    }
    let console = string_field(&fields, "console")?;
    if console.is_empty() || console.chars().count() > MAX_CONSOLE_CHARS {
        return Err("invalid console".to_owned());
    }
    Ok(SessionRecord {
        profile: profile.to_owned(),
        started_unix,
        ended_unix,
        duration_ms,
        frames,
        avg_fps: f64_field(&fields, "avg_fps")?,
        low_1_fps: f64_field(&fields, "low_1_fps")?,
        longest_ms: f64_field(&fields, "longest_ms")?,
        console: console.to_owned(),
        resolution: resolution_field(&fields, "resolution")?,
        clean: bool_field(&fields, "clean")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64 as TestAtomicU64, Ordering as TestOrdering};

    static NEXT: TestAtomicU64 = TestAtomicU64::new(1);
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn test_lock() -> std::sync::MutexGuard<'static, ()> {
        TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn temp_base(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "indica-session-stats-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, TestOrdering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        base
    }

    fn profile_dir(base: &Path, name: &str) -> PathBuf {
        let dir = base.join(name);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() <= 1e-9 * expected.abs().max(1.0), "expected {expected}, got {actual}");
    }

    fn complete(profile: &Path, id: Option<&str>, frames: &[Duration]) -> Option<SessionRecord> {
        assert!(start_configured(profile, id, "Xbox Series X", Some((1920, 1080)), None, None));
        for &frame_time in frames {
            frame(frame_time);
        }
        finish_with(true, None, None).unwrap()
    }

    fn fixture_record(started_unix: u64) -> SessionRecord {
        SessionRecord {
            profile: "main".to_owned(),
            started_unix,
            ended_unix: started_unix + 60,
            duration_ms: 60_000,
            frames: 600,
            avg_fps: 60.125,
            low_1_fps: 45.5,
            longest_ms: 123.456,
            console: "Xbox Series X".to_owned(),
            resolution: Some((2560, 1440)),
            clean: started_unix % 2 == 0,
        }
    }

    #[test]
    fn schema_v1_roundtrip_parser_and_malformed_lines() {
        let _lock = test_lock();
        let record = SessionRecord {
            profile: "main".to_owned(),
            started_unix: 1_767_000_000,
            ended_unix: 1_767_000_060,
            duration_ms: 60_123,
            frames: 600,
            avg_fps: 60.0,
            low_1_fps: 45.25,
            longest_ms: 120.5,
            console: "Xbox \"Series\" \\ X".to_owned(),
            resolution: Some((2560, 1440)),
            clean: true,
        };
        let line = serialize_record(&record);
        assert!(line.starts_with("{\"schema\":\"indica-session-stats-v1\""));
        assert_eq!(parse_record(&line).unwrap(), record);
        let unknown = format!("{},\"future_field\":123}}", &line[..line.len() - 1]);
        assert_eq!(parse_record(&unknown).unwrap(), record);

        let mut no_resolution = record.clone();
        no_resolution.resolution = None;
        let no_resolution_line = serialize_record(&no_resolution);
        assert!(no_resolution_line.contains("\"resolution\":null"));
        assert_eq!(parse_record(&no_resolution_line).unwrap(), no_resolution);

        let mut unicode = record.clone();
        unicode.console = "Xbox \u{00e9} \u{1f3ae}".to_owned();
        assert_eq!(parse_record(&serialize_record(&unicode)).unwrap(), unicode);

        let bad = [
            String::new(),
            "{}".to_owned(),
            "not json".to_owned(),
            line[..line.len() - 1].to_owned(),
            line.replace(SCHEMA_V1, "indica-session-stats-v2"),
            line.replace("\"profile\":\"main\"", "\"profile\":\"../bad\""),
            line.replace("\"frames\":600", "\"frames\":0"),
            line.replace("\"frames\":600", "\"frames\":\"600\""),
            line.replace("\"clean\":true", "\"clean\":\"yes\""),
            line.replace("\"resolution\":\"2560x1440\"", "\"resolution\":\"0x1440\""),
            line.replace("\"avg_fps\":60", "\"avg_fps\":-1"),
            line.replace("\"console\":", ""),
            format!("{},\"frames\":600}}", &line[..line.len() - 1]),
            format!("{line} trailing"),
            "{\"schema\":\"indica-session-stats-v1\",\"profile\":\"main\",\"started_unix\":1,\"ended_unix\":2,\"duration_ms\":1,\"frames\":1,\"avg_fps\":1,\"low_1_fps\":1,\"longest_ms\":1,\"console\":\"\\u\u{00e9}xx\",\"resolution\":null,\"clean\":true}".to_owned(),
        ];
        for text in bad {
            assert!(parse_record(&text).is_err(), "accepted malformed record: {text}");
        }
        assert_eq!(read_sessions(Path::new("Z:\\definitely-missing-indica-profile")), Vec::new());
    }

    #[test]
    fn collector_computes_avg_low_1_and_longest_and_clean_flag() {
        let _lock = test_lock();
        let base = temp_base("metrics");
        let profile = profile_dir(&base, "main");

        assert!(start_configured(&profile, Some("main"), "Xbox Series X", Some((1920, 1080)), None, None));
        frame(Duration::ZERO);
        for _ in 0..99 {
            frame(ms(20));
        }
        frame(ms(100));
        let record = finish_with(true, Some("Xbox Series S"), Some((3840, 2160))).unwrap().unwrap();
        assert_eq!(record.profile, "main");
        assert_eq!(record.frames, 100);
        close(record.avg_fps, 100.0 / 2.08);
        close(record.low_1_fps, 10.0);
        close(record.longest_ms, 100.0);
        assert_eq!(record.console, "Xbox Series S");
        assert_eq!(record.resolution, Some((3840, 2160)));
        assert!(record.clean);
        assert!(record.ended_unix >= record.started_unix);
        assert_eq!(read_sessions(&profile), vec![record.clone()]);

        // Partial slowest-1% bin: 1000 frames, top 10 = 5 x 50 ms + 5 x 10 ms.
        assert!(start_configured(&profile, Some("main"), "Xbox Series X", Some((1920, 1080)), None, None));
        for _ in 0..995 {
            frame(ms(10));
        }
        for _ in 0..5 {
            frame(ms(50));
        }
        let second = finish_with(false, None, None).unwrap().unwrap();
        assert_eq!(second.frames, 1000);
        close(second.avg_fps, 1000.0 / 10.2);
        close(second.low_1_fps, 10.0 / 0.3);
        close(second.longest_ms, 50.0);
        assert!(!second.clean);
        assert_eq!(second.console, "Xbox Series X");
        assert_eq!(second.resolution, Some((1920, 1080)));
        let stored = read_sessions(&profile);
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0], second);
        assert_eq!(stored[1], record);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn histogram_overflow_submillisecond_and_exact_boundary_frames() {
        let _lock = test_lock();
        let base = temp_base("histogram");

        let overflow = profile_dir(&base, "overflow");
        let mut frames = vec![ms(10); 99];
        frames.push(ms(2500));
        let record = complete(&overflow, Some("overflow"), &frames).unwrap();
        assert_eq!(record.frames, 100);
        close(record.avg_fps, 100.0 / 3.49);
        close(record.low_1_fps, 0.4);
        close(record.longest_ms, 2500.0);

        let boundary = profile_dir(&base, "boundary");
        let mut frames = vec![ms(10); 99];
        frames.push(ms(1024));
        let record = complete(&boundary, Some("boundary"), &frames).unwrap();
        close(record.low_1_fps, 1000.0 / 1024.0);
        close(record.longest_ms, 1024.0);

        let short = profile_dir(&base, "short");
        let frames = vec![Duration::from_micros(500); 100];
        let record = complete(&short, Some("short"), &frames).unwrap();
        assert_eq!(record.frames, 100);
        close(record.avg_fps, 2000.0);
        close(record.low_1_fps, 2000.0);
        close(record.longest_ms, 0.5);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn benchmark_missing_profile_and_opt_out_default_on_resolution() {
        let _lock = test_lock();
        let base = temp_base("config");

        assert!(enabled_from(None, None));
        for off in ["0", "off", "OFF", "false", "no", " false ", " OFF "] {
            assert!(!enabled_from(Some(off), None), "env {off:?}");
            assert!(!enabled_from(None, Some(off)), "config {off:?}");
        }
        for on in ["1", "on", "ON", "true", "True", "yes", " YES "] {
            assert!(enabled_from(Some(on), Some("off")), "env on {on:?} beats config off");
            assert!(enabled_from(None, Some(on)), "config on {on:?}");
        }
        assert!(!enabled_from(None, Some(" OFF ; inline ")));
        assert!(enabled_from(None, Some(" on # inline ")));
        assert!(!enabled_from(Some(""), Some("off")));
        assert!(!enabled_from(Some("unrecognized"), Some("off")));
        assert!(enabled_from(Some("unrecognized"), Some("on")));
        assert!(enabled_from(None, Some("unrecognized")));
        assert!(enabled_from(None, Some("  unknown # comment")));
        assert!(!enabled_from(Some("off"), Some("on")));

        let settings = base.join("settings.ini");
        fs::write(&settings, "# comment\n[general]\nsession_stats = off\n").unwrap();
        assert_eq!(config_opt_out_value(&settings).as_deref(), Some("off"));
        fs::write(&settings, "other = 1\nsession_stats = on\n").unwrap();
        assert_eq!(config_opt_out_value(&settings).as_deref(), Some("on"));
        fs::write(&settings, "\u{feff}; leading comment\n[general]\n  SESSION_STATS = OFF # inline comment\n").unwrap();
        assert_eq!(config_opt_out_value(&settings).as_deref(), Some("OFF"));
        assert!(!enabled_from(None, config_opt_out_value(&settings).as_deref()));
        fs::write(&settings, "session_stats = Yes ; inline\n").unwrap();
        assert_eq!(config_opt_out_value(&settings).as_deref(), Some("Yes"));
        assert!(enabled_from(None, config_opt_out_value(&settings).as_deref()));
        fs::write(&settings, "session_stats = on\nsession_stats = 0 # last wins\n").unwrap();
        assert_eq!(config_opt_out_value(&settings).as_deref(), Some("0"));
        assert!(!enabled_from(None, config_opt_out_value(&settings).as_deref()));
        fs::write(&settings, "other = 1\nsession_stats = maybe # unrecognized -> default ON\n").unwrap();
        assert_eq!(config_opt_out_value(&settings).as_deref(), Some("maybe"));
        assert!(enabled_from(None, config_opt_out_value(&settings).as_deref()));
        assert_eq!(config_opt_out_value(&base.join("missing.ini")), None);
        let huge = format!("{}session_stats = off\n", "other = 1\n".repeat(7000));
        assert!(huge.len() > MAX_SETTINGS_BYTES as usize);
        fs::write(&settings, huge).unwrap();
        assert_eq!(config_opt_out_value(&settings), None, "bounded scan must not see past its cap");

        let bench = profile_dir(&base, "bench");
        assert!(!start_configured(&bench, Some(crate::player::profiles::BENCHMARK), "Xbox Series X", None, None, None));
        assert!(!start_configured(&bench, Some("Benchmark"), "Xbox Series X", None, None, None));
        frame(ms(10));
        assert!(finish_with(true, None, None).unwrap().is_none());
        assert!(!sessions_path(&bench).exists());

        let missing = base.join("missing-profile");
        assert!(!start_configured(&missing, Some("main"), "Xbox Series X", None, None, None));
        assert!(!missing.exists());
        let file = base.join("profile-file");
        fs::write(&file, b"not a directory").unwrap();
        assert!(!start_configured(&file, Some("main"), "Xbox Series X", None, None, None));

        let profile = profile_dir(&base, "profile");
        assert!(!start_configured(&profile, None, "Xbox Series X", None, None, None));
        assert!(!start_configured(&profile, Some(""), "Xbox Series X", None, None, None));
        assert!(!start_configured(&profile, Some("bad id"), "Xbox Series X", None, None, None));
        assert!(!start_configured(&profile, Some(".."), "Xbox Series X", None, None, None));

        assert!(!start_configured(&profile, Some("main"), "Xbox Series X", None, Some("off"), None));
        assert!(!start_configured(&profile, Some("main"), "Xbox Series X", None, None, Some("off")));
        frame(ms(10));
        assert!(finish_with(true, None, None).unwrap().is_none());

        assert!(start_configured(&profile, Some("main"), "Xbox Series X", None, Some("on"), Some("off")));
        frame(ms(10));
        let record = finish_with(false, None, None).unwrap().unwrap();
        assert!(!record.clean);
        assert!(start_configured(&profile, Some("main"), "Xbox Series X", None, None, None));
        frame(ms(10));
        let record = finish_with(true, None, None).unwrap().unwrap();
        assert!(record.clean);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn production_finish_hook_records_once_and_repeated_calls_are_noops() {
        let _lock = test_lock();
        let base = temp_base("hook");
        let profile = profile_dir(&base, "main");
        assert!(start_configured(&profile, Some("main"), "Xbox Series X", Some((1920, 1080)), None, None));
        frame(ms(10));
        frame(ms(20));
        finish(true);
        let records = read_sessions(&profile);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].frames, 2);
        close(records[0].avg_fps, 2.0 / 0.03);
        assert!(records[0].clean);
        finish(true);
        finish(false);
        assert_eq!(read_sessions(&profile).len(), 1);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn per_profile_isolation_zero_frames_and_inactive_frames_are_safe() {
        let _lock = test_lock();
        let base = temp_base("profiles");
        let a = profile_dir(&base, "a");
        let b = profile_dir(&base, "b");

        let first = complete(&a, Some("main"), &[ms(10); 10]).unwrap();
        let second = complete(&b, Some("p2"), &[ms(20); 10]).unwrap();
        assert_eq!(first.frames, 10);
        close(first.avg_fps, 100.0);
        assert_eq!(second.frames, 10);
        close(second.avg_fps, 50.0);
        assert!(sessions_path(&a).exists());
        assert!(sessions_path(&b).exists());
        assert!(!base.join(STATS_DIR).exists());
        assert_eq!(read_sessions(&a), vec![first]);
        assert_eq!(read_sessions(&b), vec![second]);

        let zero = profile_dir(&base, "zero");
        assert!(start_configured(&zero, Some("main"), "Xbox Series X", None, None, None));
        frame(Duration::ZERO);
        assert!(finish_with(true, None, None).unwrap().is_none());
        assert!(!sessions_path(&zero).exists());
        finish(false);
        finish(true);
        assert!(finish_with(false, None, None).unwrap().is_none());

        // Frames after finish are ignored, and the next session starts clean.
        frame(ms(33));
        assert!(start_configured(&zero, Some("main"), "Xbox Series X", None, None, None));
        frame(ms(10));
        let record = finish_with(true, None, None).unwrap().unwrap();
        assert_eq!(record.frames, 1);
        close(record.avg_fps, 100.0);
        assert!(!sessions_path(&zero).parent().unwrap().join(format!("{SESSIONS_FILE}.tmp")).exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn retention_keeps_newest_50_skips_malformed_lines_and_recovers_corrupt_files() {
        let _lock = test_lock();
        let base = temp_base("retention");
        let profile = profile_dir(&base, "main");
        let dir = profile.join(STATS_DIR);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(SESSIONS_FILE);
        let mut raw: Vec<u8> = Vec::new();
        raw.extend_from_slice(b"garbage\n\n\xff\xfe\n{\"schema\":\"indica-session-stats-v1\",\"profile\":\"main\"\n");
        for i in 1..=60u64 {
            raw.extend_from_slice(serialize_record(&fixture_record(i)).as_bytes());
            raw.push(b'\n');
            if i == 10 {
                raw.extend_from_slice(b"{\"schema\":\"indica-session-stats-v1\",\"profile\":\"main\",\"future\":true}\n");
            }
        }
        fs::write(&path, raw).unwrap();
        let read_before_compaction = read_sessions(&profile);
        assert_eq!(read_before_compaction.len(), MAX_SESSIONS);
        assert_eq!(
            read_before_compaction.iter().map(|record| record.started_unix).collect::<Vec<_>>(),
            (11..=60).rev().collect::<Vec<_>>()
        );
        let newest = fixture_record(61);
        store_record(&profile, &newest).unwrap();

        let bytes = fs::read(&path).unwrap();
        let parsed = parse_lines(&bytes);
        let starts: Vec<u64> = parsed.iter().map(|(record, _)| record.started_unix).collect();
        assert_eq!(starts, (12..=61).collect::<Vec<_>>());
        assert_eq!(parsed.len(), MAX_SESSIONS);
        assert!(!dir.join(format!("{SESSIONS_FILE}.tmp")).exists());
        let read = read_sessions(&profile);
        assert_eq!(read.len(), MAX_SESSIONS);
        assert_eq!(read.first().unwrap().started_unix, 61);
        assert_eq!(read.last().unwrap().started_unix, 12);

        let corrupt = profile_dir(&base, "corrupt");
        fs::create_dir_all(corrupt.join(STATS_DIR)).unwrap();
        fs::write(corrupt.join(STATS_DIR).join(SESSIONS_FILE), b"\xff\xfe\ngarbage\n{\"broken\":\n").unwrap();
        let only = fixture_record(5);
        store_record(&corrupt, &only).unwrap();
        assert_eq!(read_sessions(&corrupt), vec![only]);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn read_sessions_is_bounded_and_caps_valid_records_to_newest_50() {
        let _lock = test_lock();
        let base = temp_base("read-bounded");
        let profile = profile_dir(&base, "main");
        let dir = profile.join(STATS_DIR);
        fs::create_dir_all(&dir).unwrap();
        let first = fixture_record(1);
        let last = fixture_record(2);
        let mut raw = serialize_record(&first).into_bytes();
        raw.push(b'\n');
        raw.extend(std::iter::repeat_n(b'x', MAX_STATS_FILE_BYTES as usize + 1024));
        raw.push(b'\n');
        raw.extend_from_slice(serialize_record(&last).as_bytes());
        raw.push(b'\n');
        fs::write(dir.join(SESSIONS_FILE), raw).unwrap();
        let read = read_sessions(&profile);
        assert_eq!(read, vec![first], "records beyond the bounded read must be ignored");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn non_regular_sessions_and_temp_paths_are_refused() {
        let _lock = test_lock();
        let base = temp_base("nonregular");
        let profile = profile_dir(&base, "main");
        let dir = profile.join(STATS_DIR);
        fs::create_dir_all(&dir).unwrap();
        let record = fixture_record(1);

        fs::create_dir_all(dir.join(SESSIONS_FILE)).unwrap();
        assert!(read_sessions(&profile).is_empty());
        let error = store_record(&profile, &record).unwrap_err();
        assert!(error.contains("not a regular file"), "{error}");
        assert!(dir.join(SESSIONS_FILE).is_dir(), "foreign directory must not be removed");
        fs::remove_dir(dir.join(SESSIONS_FILE)).unwrap();

        fs::create_dir_all(dir.join(format!("{SESSIONS_FILE}.tmp"))).unwrap();
        let error = store_record(&profile, &record).unwrap_err();
        assert!(error.contains("not a regular file"), "{error}");
        assert!(dir.join(format!("{SESSIONS_FILE}.tmp")).is_dir(), "foreign temp directory must not be removed");
        fs::remove_dir(dir.join(format!("{SESSIONS_FILE}.tmp"))).unwrap();

        store_record(&profile, &record).unwrap();
        assert_eq!(read_sessions(&profile), vec![record]);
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
    fn windows_junction_sessions_and_temp_paths_are_refused_without_outside_writes() {
        let _lock = test_lock();
        let base = temp_base("junction");
        let profile = profile_dir(&base, "main");
        let dir = profile.join(STATS_DIR);
        fs::create_dir_all(&dir).unwrap();
        let outside = base.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("marker.txt"), b"outside sentinel").unwrap();
        let outside_entries = || {
            let mut names: Vec<String> = fs::read_dir(&outside).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            names
        };
        let record = fixture_record(1);

        let sessions_link = dir.join(SESSIONS_FILE);
        if !try_junction(&sessions_link, &outside) {
            let _ = fs::remove_dir_all(&base);
            panic!("could not create sessions.jsonl junction (mklink /J failed)");
        }
        assert!(read_sessions(&profile).is_empty(), "junction target must not be read as history");
        let error = store_record(&profile, &record).unwrap_err();
        assert!(error.contains("reparse") || error.contains("not a regular file"), "{error}");
        assert_eq!(outside_entries(), ["marker.txt"], "junction target must remain untouched");
        let _ = fs::remove_dir(&sessions_link);
        assert_eq!(fs::read(outside.join("marker.txt")).unwrap(), b"outside sentinel");

        let temp_link = dir.join(format!("{SESSIONS_FILE}.tmp"));
        if !try_junction(&temp_link, &outside) {
            let _ = fs::remove_dir_all(&base);
            panic!("could not create sessions.jsonl.tmp junction (mklink /J failed)");
        }
        let error = store_record(&profile, &record).unwrap_err();
        assert!(error.contains("reparse") || error.contains("not a regular file"), "{error}");
        assert_eq!(outside_entries(), ["marker.txt"], "temp junction target must remain untouched");
        assert!(temp_link.exists(), "refused reparse temp path must not be removed");
        let _ = fs::remove_dir(&temp_link);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn storage_unwritable_is_nonfatal_and_does_not_leave_active_state() {
        let _lock = test_lock();
        let base = temp_base("unwritable");
        let profile = profile_dir(&base, "main");
        let dir = profile.join(STATS_DIR);
        fs::write(&dir, b"blocker").unwrap();
        assert!(start_configured(&profile, Some("main"), "Xbox Series X", None, None, None));
        for _ in 0..10 {
            frame(ms(10));
        }
        let error = finish_with(true, None, None).unwrap_err();
        assert!(error.contains(".session-stats"), "{error}");
        assert!(finish_with(true, None, None).unwrap().is_none());
        assert_eq!(fs::read(&dir).unwrap(), b"blocker");
        assert!(read_sessions(&profile).is_empty());

        // A profile directory that disappears mid-session is not recreated just
        // for stats; the finish fails non-fatally and leaves no directory behind.
        let gone = profile_dir(&base, "gone");
        assert!(start_configured(&gone, Some("main"), "Xbox Series X", None, None, None));
        frame(ms(10));
        fs::remove_dir_all(&gone).unwrap();
        assert!(finish_with(true, None, None).is_err());
        assert!(!gone.exists());

        fs::remove_file(&dir).unwrap();
        let record = complete(&profile, Some("main"), &[ms(10)]).unwrap();
        assert_eq!(record.frames, 1);
        assert_eq!(read_sessions(&profile), vec![record]);
        let _ = fs::remove_dir_all(&base);
    }
}
