//! Discord Rich Presence core for Indica Native (in-process; on by default for public and
//! personal RC1 builds, with an explicit opt-out).
//!
//! # App ID and default policy
//!
//! The built-in Discord application ID is `1445160676522856458`
//! ([`BUILT_IN_DISCORD_APP_ID`], [`BUILT_IN_APP_ID`]). Rich Presence defaults ON when no
//! explicit setting or environment value exists. Explicit settings/environment `Off` always
//! wins; invalid opt-in or app-ID values never enable or connect. A valid custom 17-20 digit
//! app ID (`INDICA_DISCORD_APP_ID` or `discord_app_id` in `menu_style.ini`) overrides the
//! built-in ID; an invalid non-empty override stays dormant and never falls back. The
//! built-in app ID may display the associated game title externally in Discord; live Discord
//! compatibility has not been verified.
//!
//! The compile-time `INDICA_PERSONAL_BUILD` marker still identifies the user's personal build
//! (exact value `1`); it is left unset in public release builds and does not change the Rich
//! Presence default, which is ON for both public and personal RC1 builds.
//!
//! Nothing is sent unless presence is enabled and a valid app ID (custom override or
//! built-in) is available. The only payload is the minimal activity
//! `{"details":"In game","timestamps":{"start":<unix-seconds>}}` (no character, account,
//! assets, state or other private data). The start timestamp is captured once when the
//! session starts and reused across reconnects/refreshes.
//!
//! # Configuration (read-only for this module; no files are written)
//!
//! Beside `settings.ini` (the existing Native menu preferences file):
//! - `menu_style.ini`: `discord_presence = on` (or `1`, `true`, `yes`) or `off` (or `0`,
//!   `false`, `no`). Absent: ON by default; explicit Off opts out.
//! - `menu_style.ini`: `discord_app_id = <17-20 ASCII digits, no leading zero>` (optional
//!   custom override of the built-in Discord app ID).
//!
//! Environment overrides (win over the file):
//! - `INDICA_DISCORD_PRESENCE` (`on`/`off`, `1`/`0`, `true`/`false`, `yes`/`no`)
//! - `INDICA_DISCORD_APP_ID` (a valid 17-20 digit ID; an invalid non-empty value keeps
//!   presence dormant instead of falling back to a file ID or the built-in ID)
//! - `INDICA_PERSONAL_BUILD` (build-time only; exact `1` marks the personal build; public
//!   release builds leave it unset; it does not change the Rich Presence default)
//!
//! Invalid opt-in values never enable presence and never fall through to the default. A
//! missing/invalid app ID stays dormant and logs one non-fatal warning; a disabled
//! configuration creates no worker thread and makes no transport call.
//!
//! # Transport and lifecycle
//!
//! [`Transport`] isolates the IPC boundary. Production uses [`NamedPipeTransport`] (the local
//! Discord `discord-ipc-0..9` named pipes, handshake op 0, `SET_ACTIVITY` op 1 with a unique
//! per-request string nonce, clear/close op 2). All tests use a fake transport and simulated
//! frames; no live pipe or network is touched in tests. Only a single in-process worker thread
//! is spawned, only when enabled; it warns once when Discord is unavailable, backs off with
//! bounded retries, and stops/clears with bounded waits. `crate::start` starts it at
//! game-session start; `crate::system::ending` clears it on a clean exit/session ending.
//! [`enable`] and [`opt_out`] are the hooks the F10 row uses for runtime enable/disable
//! (enable re-reads config and reuses the reset/re-enable-safe controller; opt_out clears/stops
//! and remains re-enableable).
//!
//! Responses are parsed as bounded structured JSON with opcode and command/nonce checks;
//! substring matching is never used. Each `SET_ACTIVITY` attempt carries a fresh nonce;
//! matching ACK/ERROR replies are correlated by that nonce, stale/wrong-nonce replies are
//! ignored, and a missing or mismatched nonce is treated as an error. Diagnostics are bounded
//! stage/kind/numeric-code records without remote message content. A handshake/connect timeout
//! is a failure. A `SET_ACTIVITY` response timeout is explicitly *pending*, never success:
//! the connection stays up, late matching ACK/ERROR frames are processed, and a retry with a
//! fresh nonce is scheduled on the backoff cadence if still enabled. Clean stop/opt-out sends
//! one op-2 CLOSE frame (`{}`, no reply/nonce) then closes the pipe, matching the Classic
//! protocol path; it is sent only when connected after an activity was attempted.

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::System::Pipes::{PeekNamedPipe, WaitNamedPipeW};

/// Existing Native menu preferences file key for the explicit opt-in.
pub const OPT_IN_KEY: &str = "discord_presence";
/// Existing Native menu preferences file key for the custom app ID.
pub const APP_ID_KEY: &str = "discord_app_id";
/// Environment override for the explicit opt-in.
pub const OPT_IN_ENV: &str = "INDICA_DISCORD_PRESENCE";
/// Environment override for the app ID.
pub const APP_ID_ENV: &str = "INDICA_DISCORD_APP_ID";
/// Built-in Discord application ID retained for public and personal RC1 builds.
pub const BUILT_IN_DISCORD_APP_ID: &str = "1445160676522856458";
/// Built-in app ID used when no valid custom override is configured.
pub const BUILT_IN_APP_ID: Option<&str> = Some(BUILT_IN_DISCORD_APP_ID);
/// Build-time marker env for the user's personal build (exact value `"1"`); retained as a
/// build-identity marker. Public release builds leave it unset, and Rich Presence defaults ON
/// for both public and personal RC1 builds.
pub const PERSONAL_BUILD_ENV: &str = "INDICA_PERSONAL_BUILD";
/// Default Windows named-pipe prefix for Discord local IPC (`discord-ipc-N`, N = 0..9).
pub const PIPE_PREFIX: &str = r"\\.\pipe\discord-ipc-";

/// Exact-value build marker: conservatively only `"1"` is personal; everything else is public.
fn personal_build_marker(marker: Option<&str>) -> bool {
    matches!(marker, Some("1"))
}

/// Whether this binary was deliberately built as the user's personal build. Compile-time only;
/// public/unmarked builds are `false`. Retained as a build-identity marker; it does not change
/// the Rich Presence default (public and personal RC1 builds both default ON).
pub fn personal_build_default() -> bool {
    personal_build_marker(option_env!("INDICA_PERSONAL_BUILD"))
}

/// Whether Rich Presence defaults ON when no explicit setting/env exists. Public and personal
/// RC1 builds both return `true`; an explicit Off (F10 row, `discord_presence = off`, or
/// `INDICA_DISCORD_PRESENCE=off`) opts out. The F10 row uses this (plus the persisted
/// `discord_presence` key) to show the effective default before an explicit On/Off choice.
pub fn default_opt_in_enabled() -> bool {
    true
}

const PIPE_INSTANCES: u8 = 10;
const MAX_FRAME_BYTES: usize = 64 * 1024;
const MAX_PIPE_BUFFER_BYTES: usize = MAX_FRAME_BYTES + 8 + 4096;
const MAX_JSON_DEPTH: usize = 24;
const MAX_POLL_EVENTS_PER_TICK: usize = 8;
const ERROR_MESSAGE_CHARS: usize = 160;
const HANDSHAKE_WAIT: Duration = Duration::from_millis(500);
const RESPONSE_WAIT: Duration = Duration::from_millis(120);
const CONFIG_READ_LIMIT: u64 = 64 * 1024;

/// A validated, explicitly configured app ID (never logged).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresenceConfig {
    pub app_id: String,
}

/// Why presence is dormant despite an enabled/default-on configuration (no thread, no transport call).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DormantReason {
    InvalidOptIn,
    MissingAppId,
    InvalidAppId,
}

/// Result of resolving the read-only configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresenceGate {
    /// Explicitly off (or a default-OFF policy): no thread, no transport, no activity.
    Disabled,
    /// Enabled/default-on but unusable configuration: no thread, no transport, no activity.
    Dormant(DormantReason),
    /// Enabled with a valid configured or built-in app ID.
    Ready(PresenceConfig),
}

/// Outcome of an explicit enable/start attempt, for callers such as the F10 row that
/// need to show honest status without inspecting logs. `Disabled`/`Dormant`/`Busy`/`Failed`
/// never create a worker or transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresenceEnableOutcome {
    Disabled,
    Dormant(DormantReason),
    Started,
    AlreadyActive,
    Busy,
    Failed,
}

/// True for a 17-20 digit ASCII decimal ID with no leading zero that fits in a Discord
/// snowflake (`u64`). Matches the prior launcher validation.
pub fn valid_app_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    (17..=20).contains(&bytes.len())
        && bytes[0] != b'0'
        && bytes.iter().all(u8::is_ascii_digit)
        && id.parse::<u64>().is_ok()
}

fn parse_opt_in(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Some(true),
        "0" | "off" | "false" | "no" => Some(false),
        _ => None,
    }
}

/// Reads one `key = value` from menu_style text; the last occurrence wins, inline `#`/`;`
/// comments are ignored, and keys are matched case-insensitively.
fn setting_from_text(text: &str, wanted: &str) -> Option<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut found = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(['#', ';', '[']) {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        if key.trim().eq_ignore_ascii_case(wanted) {
            let value = value.split(['#', ';']).next().unwrap_or("").trim();
            found = Some(value.to_owned());
        }
    }
    found
}

fn env_text(env: &impl Fn(&str) -> Option<String>, name: &str) -> Option<String> {
    env(name).map(|value| value.trim().to_owned()).filter(|value| !value.is_empty())
}

/// Pure configuration resolution for an explicit default policy (no I/O, no environment
/// mutation). `default_on` is `true` for production (public and personal RC1 default ON);
/// tests pass both values to cover default-OFF/opt-in and default-ON policies explicitly.
///
/// Precedence: env opt-in > file opt-in > default; explicit Off always wins; invalid opt-in
/// values never fall through to the default. For a valid/implied opt-in: env app ID > file app
/// ID > built-in Discord app ID; an invalid non-empty override stays dormant.
pub fn resolve_gate_for_build(settings_text: Option<&str>, env: &impl Fn(&str) -> Option<String>, default_on: bool) -> PresenceGate {
    let file_value = |key: &str| settings_text.and_then(|text| setting_from_text(text, key));
    let file_opt = file_value(OPT_IN_KEY).map(|value| value.trim().to_owned());
    match env_text(env, OPT_IN_ENV).or(file_opt) {
        Some(opt_text) => match parse_opt_in(&opt_text) {
            Some(true) => {}
            Some(false) => return PresenceGate::Disabled,
            None => return PresenceGate::Dormant(DormantReason::InvalidOptIn),
        },
        // No explicit choice: follow the build's default policy (ON for Indica Native RC1).
        None if default_on => {}
        None => return PresenceGate::Disabled,
    }

    let env_id = env_text(env, APP_ID_ENV);
    let file_id = file_value(APP_ID_KEY).map(|value| value.trim().to_owned()).filter(|value| !value.is_empty());
    let candidate = env_id.or(file_id).or_else(|| BUILT_IN_APP_ID.map(str::to_owned));
    match candidate {
        None => PresenceGate::Dormant(DormantReason::MissingAppId),
        Some(id) if valid_app_id(&id) => PresenceGate::Ready(PresenceConfig { app_id: id }),
        Some(_) => PresenceGate::Dormant(DormantReason::InvalidAppId),
    }
}

/// Pure configuration resolution for the compiled build (default ON; explicit Off opts out).
pub fn resolve_gate(settings_text: Option<&str>, env: &impl Fn(&str) -> Option<String>) -> PresenceGate {
    resolve_gate_for_build(settings_text, env, default_opt_in_enabled())
}

fn read_settings_text(settings_path: &Path) -> Option<String> {
    let path = settings_path.with_file_name("menu_style.ini");
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(CONFIG_READ_LIMIT).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn resolve_gate_from_path_with(settings_path: &Path, env: &impl Fn(&str) -> Option<String>) -> PresenceGate {
    let text = read_settings_text(settings_path);
    resolve_gate(text.as_deref(), env)
}

/// Resolves configuration from `menu_style.ini` beside `settings_path` and the process
/// environment. Reads only; never creates or rewrites a file.
pub fn resolve_gate_from_path(settings_path: &Path) -> PresenceGate {
    resolve_gate_from_path_with(settings_path, &|key| std::env::var(key).ok())
}

// ---- Frame and payload helpers (pure; deterministic) ------------------------------------------------------

/// The handshake body (op 0): exactly `v` and `client_id`.
pub fn handshake_json(app_id: &str) -> String {
    format!("{{\"v\":1,\"client_id\":\"{app_id}\"}}")
}

/// The neutral minimal activity: only `details` and elapsed `timestamps.start`.
/// No assets, state, buttons, game title, character, account or other private data.
pub fn in_game_activity_json(start_unix: u64) -> String {
    format!("{{\"details\":\"In game\",\"timestamps\":{{\"start\":{start_unix}}}}}")
}

fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out
}

static NEXT_NONCE_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// A fresh local correlation string for one `SET_ACTIVITY` request. The Classic launcher
/// used a new GUID per request; this is an opaque bounded string unique within this process
/// (process id + nanosecond time + monotonic sequence), never logged or sent as activity data.
fn next_activity_nonce() -> String {
    let sequence = NEXT_NONCE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_nanos());
    format!("indica-{:x}-{:x}-{:x}", std::process::id(), nanos, sequence)
}

/// The complete op-1 `SET_ACTIVITY` body: deterministic key order with the request's
/// correlation nonce ahead of `args`. The activity payload itself remains only `details` and
/// elapsed `timestamps.start`.
pub fn set_activity_json(pid: u32, start_unix: u64, nonce: &str) -> String {
    let activity = in_game_activity_json(start_unix);
    let nonce = json_escape(nonce);
    format!("{{\"cmd\":\"SET_ACTIVITY\",\"nonce\":\"{nonce}\",\"args\":{{\"pid\":{pid},\"activity\":{activity}}}}}")
}

/// Discord IPC frame: little-endian `u32` opcode, little-endian `u32` byte length, UTF-8 body.
pub fn encode_frame(opcode: u32, body: &str) -> Vec<u8> {
    let bytes = body.as_bytes();
    let mut frame = Vec::with_capacity(8 + bytes.len());
    frame.extend_from_slice(&opcode.to_le_bytes());
    frame.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    frame.extend_from_slice(bytes);
    frame
}

/// Takes one complete frame from `buffer` without blocking. `Ok(None)`: more bytes needed.
fn take_frame(buffer: &mut Vec<u8>) -> io::Result<Option<(u32, String)>> {
    if buffer.len() < 8 {
        return Ok(None);
    }
    let mut header = [0u8; 8];
    header.copy_from_slice(&buffer[..8]);
    let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let length = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Discord IPC frame too long"));
    }
    let end = 8 + length;
    if buffer.len() < end {
        return Ok(None);
    }
    let body = std::str::from_utf8(&buffer[8..end])
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Discord IPC frame is not UTF-8"))?
        .to_owned();
    buffer.drain(..end);
    Ok(Some((opcode, body)))
}

// ---- Structured bounded JSON parser (no dependencies) ------------------------------------------------------

/// A parsed JSON value. Arrays/bools/null are validated and need not keep their payloads;
/// objects keep their entries for field lookup (last duplicate wins, as in common parsers).
#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool,
    Number(String),
    String(String),
    Array,
    Object(Vec<(String, Json)>),
}

impl Json {
    fn field(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(entries) => entries.iter().rev().find(|(name, _)| name == key).map(|(_, value)| value),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn parse(text: &'a str) -> Result<Json, ()> {
        let mut parser = Self { bytes: text.as_bytes(), pos: 0 };
        parser.skip_ws();
        let value = parser.value(0)?;
        parser.skip_ws();
        if parser.pos != parser.bytes.len() {
            return Err(());
        }
        Ok(value)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.pos += 1;
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, ()> {
        if depth > MAX_JSON_DEPTH {
            return Err(());
        }
        match self.peek().ok_or(())? {
            b'n' => {
                self.literal(b"null")?;
                Ok(Json::Null)
            }
            b't' => {
                self.literal(b"true")?;
                Ok(Json::Bool)
            }
            b'f' => {
                self.literal(b"false")?;
                Ok(Json::Bool)
            }
            b'"' => Ok(Json::String(self.string()?)),
            b'-' | b'0'..=b'9' => Ok(Json::Number(self.number()?)),
            b'[' => self.array(depth),
            b'{' => self.object(depth),
            _ => Err(()),
        }
    }

    fn literal(&mut self, word: &[u8]) -> Result<(), ()> {
        let end = self.pos.checked_add(word.len()).ok_or(())?;
        if self.bytes.get(self.pos..end) == Some(word) {
            self.pos = end;
            Ok(())
        } else {
            Err(())
        }
    }

    fn hex4(&mut self) -> Result<u16, ()> {
        let end = self.pos.checked_add(4).ok_or(())?;
        let digits = self.bytes.get(self.pos..end).ok_or(())?;
        let mut value = 0u16;
        for &byte in digits {
            let digit = match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => return Err(()),
            };
            value = (value << 4) | u16::from(digit);
        }
        self.pos = end;
        Ok(value)
    }

    fn string(&mut self) -> Result<String, ()> {
        if self.peek() != Some(b'"') {
            return Err(());
        }
        self.pos += 1;
        let mut out = Vec::new();
        loop {
            let byte = self.peek().ok_or(())?;
            self.pos += 1;
            match byte {
                b'"' => return String::from_utf8(out).map_err(|_| ()),
                b'\\' => {
                    let escaped = self.peek().ok_or(())?;
                    self.pos += 1;
                    match escaped {
                        b'"' | b'\\' | b'/' => out.push(escaped),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let first = self.hex4()?;
                            let scalar = if (0xD800..=0xDBFF).contains(&first) {
                                if self.peek() != Some(b'\\') {
                                    return Err(());
                                }
                                self.pos += 1;
                                if self.peek() != Some(b'u') {
                                    return Err(());
                                }
                                self.pos += 1;
                                let second = self.hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&second) {
                                    return Err(());
                                }
                                0x1_0000 + (((u32::from(first) - 0xD800) << 10) | (u32::from(second) - 0xDC00))
                            } else if (0xDC00..=0xDFFF).contains(&first) {
                                return Err(());
                            } else {
                                u32::from(first)
                            };
                            let ch = char::from_u32(scalar).ok_or(())?;
                            let mut encoded = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut encoded).as_bytes());
                        }
                        _ => return Err(()),
                    }
                }
                0x00..=0x1f => return Err(()),
                _ => out.push(byte),
            }
        }
    }

    fn number(&mut self) -> Result<String, ()> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek().ok_or(())? {
            b'0' => self.pos += 1,
            b'1'..=b'9' => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(()),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(());
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(());
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        std::str::from_utf8(&self.bytes[start..self.pos]).map(str::to_owned).map_err(|_| ())
    }

    fn array(&mut self, depth: usize) -> Result<Json, ()> {
        self.pos += 1; // '['
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Array);
        }
        loop {
            self.skip_ws();
            let _ = self.value(depth + 1)?;
            self.skip_ws();
            match self.peek().ok_or(())? {
                b',' => {
                    self.pos += 1;
                }
                b']' => {
                    self.pos += 1;
                    return Ok(Json::Array);
                }
                _ => return Err(()),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, ()> {
        self.pos += 1; // '{'
        self.skip_ws();
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Object(entries));
        }
        loop {
            self.skip_ws();
            let key = self.string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(());
            }
            self.pos += 1;
            self.skip_ws();
            let value = self.value(depth + 1)?;
            entries.push((key, value));
            self.skip_ws();
            match self.peek().ok_or(())? {
                b',' => {
                    self.pos += 1;
                }
                b'}' => {
                    self.pos += 1;
                    return Ok(Json::Object(entries));
                }
                _ => return Err(()),
            }
        }
    }
}

fn parse_json(text: &str) -> Result<Json, ()> {
    JsonParser::parse(text)
}

/// Sanitizes untrusted Discord error text kept only in the transport reply type: control
/// characters become spaces, long ASCII digit runs (Discord/app IDs) are redacted, and output
/// is bounded. It is never copied into worker diagnostics or logs.
fn safe_message(text: &str) -> String {
    let cleaned: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut out = String::new();
    let mut chars = cleaned.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch.is_ascii_digit() {
            let mut run = String::new();
            run.push(ch);
            while let Some(&next) = chars.peek() {
                if next.is_ascii_digit() {
                    run.push(next);
                    chars.next();
                } else {
                    break;
                }
            }
            if run.len() >= 13 {
                out.push_str("[id]");
            } else {
                out.push_str(&run);
            }
        } else {
            out.push(ch);
        }
    }
    out.chars().take(ERROR_MESSAGE_CHARS).collect()
}

fn json_i64(value: &Json) -> Option<i64> {
    match value {
        Json::Number(text) => text.parse::<i64>().ok(),
        Json::String(text) => text.parse::<i64>().ok(),
        _ => None,
    }
}

fn optional_string_field(json: &Json, key: &str) -> Result<Option<String>, PresenceFailure> {
    match json.field(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(PresenceFailure::protocol(FailureStage::Protocol, "Discord IPC field has an unexpected type")),
    }
}

fn extract_error_data(json: &Json) -> (Option<i64>, Option<String>) {
    let Some(data) = json.field("data") else { return (None, None) };
    let code = data.field("code").and_then(json_i64);
    let message = match data.field("message") {
        Some(Json::String(text)) => Some(safe_message(text)),
        _ => None,
    };
    (code, message)
}

fn extract_close_fields(json: &Json) -> (Option<i64>, Option<String>) {
    let data = json.field("data");
    let code = json.field("code").and_then(json_i64).or_else(|| data.and_then(|d| d.field("code")).and_then(json_i64));
    let message = match json.field("message").or_else(|| data.and_then(|d| d.field("message"))) {
        Some(Json::String(text)) => Some(safe_message(text)),
        _ => None,
    };
    (code, message)
}

/// A decoded Discord IPC server frame. Only op-1 FRAME and op-2 CLOSE are valid responses
/// in this protocol; other opcodes fail as mismatched. `evt` is `None` for JSON null or a
/// missing field (the normal `SET_ACTIVITY` success ack is `evt: null`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum ServerFrame {
    Ready { cmd: Option<String>, nonce: Option<String> },
    Rejected { cmd: Option<String>, nonce: Option<String>, code: Option<i64>, message: Option<String> },
    Frame { evt: Option<String>, cmd: Option<String>, nonce: Option<String> },
    Close { code: Option<i64>, message: Option<String> },
}

fn parse_server_frame(opcode: u32, body: &str) -> Result<ServerFrame, PresenceFailure> {
    if body.len() > MAX_FRAME_BYTES {
        return Err(PresenceFailure::protocol(FailureStage::Protocol, "Discord IPC frame too long"));
    }
    match opcode {
        1 => {
            let json = parse_json(body).map_err(|()| PresenceFailure::protocol(FailureStage::Protocol, "malformed JSON in Discord IPC frame"))?;
            if !matches!(json, Json::Object(_)) {
                return Err(PresenceFailure::protocol(FailureStage::Protocol, "Discord IPC frame JSON is not an object"));
            }
            let cmd = optional_string_field(&json, "cmd")?;
            let evt = optional_string_field(&json, "evt")?;
            let nonce = optional_string_field(&json, "nonce")?;
            let (code, message) = extract_error_data(&json);
            match evt.as_deref() {
                Some("READY") => Ok(ServerFrame::Ready { cmd, nonce }),
                Some("ERROR") => Ok(ServerFrame::Rejected { cmd, nonce, code, message }),
                _ => Ok(ServerFrame::Frame { evt, cmd, nonce }),
            }
        }
        2 => {
            let json = parse_json(body).map_err(|()| PresenceFailure::protocol(FailureStage::Protocol, "malformed JSON in Discord CLOSE frame"))?;
            if !matches!(json, Json::Object(_)) {
                return Err(PresenceFailure::protocol(FailureStage::Protocol, "Discord CLOSE frame JSON is not an object"));
            }
            let (code, message) = extract_close_fields(&json);
            Ok(ServerFrame::Close { code, message })
        }
        _ => Err(PresenceFailure::mismatched(FailureStage::Protocol, "unexpected Discord IPC opcode")),
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

// ---- Structured failures / response classification ---------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureKind {
    Io,
    Timeout,
    Protocol,
    Rejected,
    Closed,
    Mismatched,
}

/// Bounded diagnostic record of the most recent protocol/transport failure. Stored in the
/// worker status and logged with only a kind, a local stage, an optional numeric Discord error
/// code, and a generic local detail. Remote message text, command/nonce echoes, app IDs and
/// raw frames are never copied into this record.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PresenceFailure {
    kind: FailureKind,
    stage: FailureStage,
    code: Option<i64>,
    detail: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureStage {
    Protocol,
    Connect,
    Handshake,
    Activity,
    Poll,
    Clear,
}

impl FailureStage {
    fn as_str(self) -> &'static str {
        match self {
            FailureStage::Protocol => "protocol",
            FailureStage::Connect => "connect",
            FailureStage::Handshake => "handshake",
            FailureStage::Activity => "activity",
            FailureStage::Poll => "poll",
            FailureStage::Clear => "clear",
        }
    }
}

impl PresenceFailure {
    fn protocol(stage: FailureStage, detail: &'static str) -> Self {
        Self { kind: FailureKind::Protocol, stage, code: None, detail: Some(detail) }
    }

    fn mismatched(stage: FailureStage, detail: &'static str) -> Self {
        Self { kind: FailureKind::Mismatched, stage, code: None, detail: Some(detail) }
    }

    fn from_remote(stage: FailureStage, remote: RemoteError) -> Self {
        Self { kind: FailureKind::Rejected, stage, code: remote.code, detail: None }
    }

    fn from_io(stage: FailureStage, error: &io::Error) -> Self {
        if let Some(inner) = error.get_ref().and_then(|inner| inner.downcast_ref::<Self>()) {
            return inner.clone();
        }
        let (kind, detail) = match error.kind() {
            io::ErrorKind::TimedOut => (FailureKind::Timeout, "transport timed out"),
            io::ErrorKind::InvalidData => (FailureKind::Protocol, "invalid transport data"),
            io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::UnexpectedEof
            | io::ErrorKind::NotConnected
            | io::ErrorKind::ConnectionReset => (FailureKind::Closed, "transport closed"),
            _ => (FailureKind::Io, "transport unavailable"),
        };
        Self { kind, stage, code: None, detail: Some(detail) }
    }
}

impl fmt::Display for PresenceFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.kind {
            FailureKind::Io => "I/O",
            FailureKind::Timeout => "timeout",
            FailureKind::Protocol => "protocol",
            FailureKind::Rejected => "rejected",
            FailureKind::Closed => "closed",
            FailureKind::Mismatched => "mismatched",
        };
        write!(f, "{kind} stage={}", self.stage.as_str())?;
        if let Some(code) = self.code {
            write!(f, " code={code}")?;
        }
        if let Some(detail) = self.detail {
            write!(f, ": {detail}")?;
        }
        Ok(())
    }
}

impl std::error::Error for PresenceFailure {}

fn failure_to_io(failure: PresenceFailure) -> io::Error {
    let kind = match failure.kind {
        FailureKind::Timeout => io::ErrorKind::TimedOut,
        FailureKind::Rejected => io::ErrorKind::PermissionDenied,
        FailureKind::Closed => io::ErrorKind::ConnectionAborted,
        FailureKind::Protocol | FailureKind::Mismatched => io::ErrorKind::InvalidData,
        FailureKind::Io => io::ErrorKind::Other,
    };
    io::Error::new(kind, failure)
}

fn cmd_matches(cmd: Option<&str>, expected: &str) -> bool {
    cmd.is_none_or(|text| text.eq_ignore_ascii_case(expected))
}

/// Validates a response received before READY. A handshake timeout/ERROR/CLOSE or any
/// non-READY frame is an error; READY must not carry a nonce and its `cmd`, when present,
/// must be `DISPATCH`.
fn classify_handshake(frame: ServerFrame) -> Result<(), PresenceFailure> {
    match frame {
        ServerFrame::Ready { cmd, nonce } => {
            if cmd_matches(cmd.as_deref(), "DISPATCH") && nonce.is_none() {
                Ok(())
            } else {
                Err(PresenceFailure::mismatched(FailureStage::Handshake, "READY did not match the handshake"))
            }
        }
        ServerFrame::Rejected { cmd, nonce, code, message } => {
            Err(PresenceFailure::from_remote(FailureStage::Handshake, RemoteError { code, message, cmd, nonce }))
        }
        ServerFrame::Close { code, .. } => Err(PresenceFailure {
            kind: FailureKind::Closed,
            stage: FailureStage::Handshake,
            code,
            detail: Some("connection closed during handshake"),
        }),
        ServerFrame::Frame { evt, .. } => Err(PresenceFailure::mismatched(
            FailureStage::Handshake,
            if evt.is_some() { "unexpected event before READY" } else { "unexpected frame before READY" },
        )),
    }
}

/// Result of classifying an incoming frame after the handshake. `Ignored` means a well-formed
/// activity reply whose nonce belongs to a stale or unrelated request; it must not resolve or
/// fail the current request.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ActivityResponse {
    Acked,
    Rejected(RemoteError),
    Ignored,
}

fn activity_nonce_matches(
    nonce: Option<&str>,
    expected: Option<&str>,
    missing_detail: &'static str,
) -> Result<bool, PresenceFailure> {
    match nonce {
        None => Err(PresenceFailure::mismatched(FailureStage::Activity, missing_detail)),
        Some(actual) => Ok(expected.is_some_and(|expected| actual == expected)),
    }
}

/// Validates a reply to our op-1 `SET_ACTIVITY` command against the nonce of the request it is
/// supposed to answer. A success ACK has `evt` null/absent and a matching nonce; an ERROR needs
/// the same matching nonce and command rules to be treated as a rejection of this activity.
/// A missing nonce is an error; a valid reply for a different/stale nonce is ignored; malformed
/// frames or unexpected events fail the connection safely.
fn classify_activity(frame: ServerFrame, expected_nonce: Option<&str>) -> Result<ActivityResponse, PresenceFailure> {
    match frame {
        ServerFrame::Frame { evt: None, cmd, nonce } => {
            if !activity_nonce_matches(nonce.as_deref(), expected_nonce, "SET_ACTIVITY response is missing nonce")? {
                return Ok(ActivityResponse::Ignored);
            }
            if cmd_matches(cmd.as_deref(), "SET_ACTIVITY") {
                Ok(ActivityResponse::Acked)
            } else {
                Err(PresenceFailure::mismatched(FailureStage::Activity, "SET_ACTIVITY response command mismatch"))
            }
        }
        ServerFrame::Frame { evt: Some(_), .. } => {
            Err(PresenceFailure::mismatched(FailureStage::Activity, "unexpected event for SET_ACTIVITY"))
        }
        ServerFrame::Rejected { cmd, nonce, code, message } => {
            if !activity_nonce_matches(nonce.as_deref(), expected_nonce, "ERROR response is missing nonce")? {
                return Ok(ActivityResponse::Ignored);
            }
            if cmd_matches(cmd.as_deref(), "SET_ACTIVITY") {
                Ok(ActivityResponse::Rejected(RemoteError { code, message, cmd, nonce }))
            } else {
                Err(PresenceFailure::mismatched(FailureStage::Activity, "ERROR response command mismatch"))
            }
        }
        ServerFrame::Ready { .. } => {
            Err(PresenceFailure::mismatched(FailureStage::Activity, "unexpected READY after handshake"))
        }
        ServerFrame::Close { code, .. } => Err(PresenceFailure {
            kind: FailureKind::Closed,
            stage: FailureStage::Activity,
            code,
            detail: Some("connection closed"),
        }),
    }
}

// ---- Transport boundary ------------------------------------------------------------------------------------

/// Bounded error detail reported by Discord (or a fake transport) for a rejected activity.
/// Only `code` (and the local stage) is copied into worker diagnostics/logs; remote message,
/// command and nonce text stay on this transport reply value and are never logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteError {
    pub code: Option<i64>,
    pub message: Option<String>,
    pub cmd: Option<String>,
    pub nonce: Option<String>,
}

/// Outcome of sending one `SET_ACTIVITY` frame. A response timeout is [`Self::Pending`],
/// never success; the caller must keep the connection open and either receive a late
/// ACK/ERROR through [`Transport::poll_event`] or retry on its backoff schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendActivityResult {
    Acked,
    Pending,
    Rejected(RemoteError),
}

/// A late or asynchronously received response on an established connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportEvent {
    Acked,
    Rejected(RemoteError),
}

/// The local IPC boundary. Implementations must never be constructed for disabled/dormant
/// configuration; production uses [`NamedPipeTransport`], tests use a fake. All waits inside
/// implementations are bounded so the single worker can obey stop signaling.
pub trait Transport: Send + 'static {
    /// Connect and complete the op-0 handshake with `app_id`; returns only after a validated
    /// READY. Timeouts, ERROR/CLOSE and malformed/mismatched frames are errors.
    fn connect(&mut self, app_id: &str) -> io::Result<()>;
    /// Write the complete op-1 `SET_ACTIVITY` JSON body (containing `nonce`) built from the
    /// session's fixed start and wait a bounded time for a matching response. Replies for other
    /// nonces are ignored; silence is never success.
    fn send_activity(&mut self, activity_command_json: &str, nonce: &str) -> io::Result<SendActivityResult>;
    /// Non-blocking drain of one validated late response matching `awaiting_nonce` (or any
    /// stale reply is ignored when none is expected); `Ok(None)` when none is ready, `Err` on
    /// EOF/protocol/mismatch/malformed/oversized frames.
    fn poll_event(&mut self, awaiting_nonce: Option<&str>) -> io::Result<Option<TransportEvent>>;
    /// Send the op-2 CLOSE frame (`{}`) once; used on clean exit and opt-out. Opcode 2 is a
    /// connection teardown, not a request/reply command, so it has no nonce or reply wait.
    fn clear(&mut self) -> io::Result<()>;
    /// Close the local connection if any (idempotent).
    fn close(&mut self);
}

fn pipe_path(prefix: &str, index: u8) -> String {
    format!("{prefix}{index}")
}

struct DiscordPipe {
    file: File,
    buffer: Vec<u8>,
}

impl DiscordPipe {
    fn write_frame(&mut self, opcode: u32, body: &str) -> io::Result<()> {
        self.file.write_all(&encode_frame(opcode, body))?;
        self.file.flush()
    }

    /// Peeks and reads only bytes already available, so the worker can never block here.
    fn pump(&mut self) -> io::Result<usize> {
        let mut available: u32 = 0;
        let handle = self.file.as_raw_handle();
        // SAFETY: `handle` is this open pipe's handle; PeekNamedPipe only writes the count.
        let ok = unsafe { PeekNamedPipe(handle, std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut available, std::ptr::null_mut()) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if available == 0 || self.buffer.len() >= MAX_PIPE_BUFFER_BYTES {
            if self.buffer.len() >= MAX_PIPE_BUFFER_BYTES && available > 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "Discord IPC response too long"));
            }
            return Ok(0);
        }
        let room = MAX_PIPE_BUFFER_BYTES - self.buffer.len();
        let want = (available as usize).min(4096).min(room);
        let mut bytes = [0u8; 4096];
        let read = self.file.read(&mut bytes[..want])?;
        if read == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "Discord IPC pipe closed"));
        }
        self.buffer.extend_from_slice(&bytes[..read]);
        Ok(read)
    }

    fn next_frame(&mut self) -> io::Result<Option<(u32, String)>> {
        take_frame(&mut self.buffer)
    }
}

/// Drains already-buffered op-1 activity replies until one matching `expected_nonce` is found
/// or no complete frame remains. Stale/wrong-nonce replies are discarded without resolving or
/// failing the current request; a missing nonce or malformed/unsupported frame returns an error.
fn take_activity_response(
    buffer: &mut Vec<u8>,
    expected_nonce: Option<&str>,
) -> Result<Option<ActivityResponse>, PresenceFailure> {
    loop {
        let (opcode, body) = match take_frame(buffer) {
            Ok(Some(frame)) => frame,
            Ok(None) => return Ok(None),
            Err(error) => return Err(PresenceFailure::from_io(FailureStage::Activity, &error)),
        };
        let frame = parse_server_frame(opcode, &body)?;
        match classify_activity(frame, expected_nonce)? {
            ActivityResponse::Ignored => continue,
            response => return Ok(Some(response)),
        }
    }
}

/// Production transport: local Discord named pipes (`\\.\pipe\discord-ipc-0` .. `-9`).
/// Constructing it does no I/O; all calls happen on the single presence worker thread and
/// every wait is bounded (handshake 500 ms, activity response 120 ms, poll non-blocking).
pub struct NamedPipeTransport {
    prefix: String,
    pipe: Option<DiscordPipe>,
}

impl NamedPipeTransport {
    pub fn new() -> Self {
        Self { prefix: PIPE_PREFIX.to_owned(), pipe: None }
    }

    fn wait_for_ready(pipe: &mut DiscordPipe) -> io::Result<()> {
        let deadline = Instant::now() + HANDSHAKE_WAIT;
        loop {
            while let Some((opcode, body)) = pipe.next_frame()? {
                let frame = parse_server_frame(opcode, &body).map_err(failure_to_io)?;
                classify_handshake(frame).map_err(failure_to_io)?;
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(failure_to_io(PresenceFailure {
                    kind: FailureKind::Timeout,
                    stage: FailureStage::Handshake,
                    code: None,
                    detail: Some("handshake timed out"),
                }));
            }
            if pipe.pump()? == 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

impl Default for NamedPipeTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl Transport for NamedPipeTransport {
    fn connect(&mut self, app_id: &str) -> io::Result<()> {
        self.close();
        let mut opened = None;
        for index in 0..PIPE_INSTANCES {
            let path = pipe_path(&self.prefix, index);
            let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: `wide` is a NUL-terminated UTF-16 pipe name; timeout 0 only checks availability.
            let available = unsafe { WaitNamedPipeW(wide.as_ptr(), 0) };
            if available == 0 {
                continue;
            }
            if let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) {
                opened = Some(DiscordPipe { file, buffer: Vec::new() });
                break;
            }
        }
        let Some(mut pipe) = opened else {
            return Err(io::Error::new(io::ErrorKind::NotFound, "Discord IPC pipe is not available"));
        };
        pipe.write_frame(0, &handshake_json(app_id))?;
        Self::wait_for_ready(&mut pipe)?;
        self.pipe = Some(pipe);
        Ok(())
    }

    fn send_activity(&mut self, activity_command_json: &str, nonce: &str) -> io::Result<SendActivityResult> {
        let Some(pipe) = self.pipe.as_mut() else {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "Discord IPC is not connected"));
        };
        pipe.write_frame(1, activity_command_json)?;
        let deadline = Instant::now() + RESPONSE_WAIT;
        loop {
            if let Some(response) = take_activity_response(&mut pipe.buffer, Some(nonce)).map_err(failure_to_io)? {
                return Ok(match response {
                    ActivityResponse::Acked => SendActivityResult::Acked,
                    ActivityResponse::Rejected(remote) => SendActivityResult::Rejected(remote),
                    ActivityResponse::Ignored => unreachable!("stale replies are skipped before returning"),
                });
            }
            if Instant::now() >= deadline {
                // Explicitly pending/unknown, never a success ack. Keep the connection open
                // so a late matching ACK/ERROR can be observed through poll_event.
                return Ok(SendActivityResult::Pending);
            }
            if pipe.pump()? == 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn poll_event(&mut self, awaiting_nonce: Option<&str>) -> io::Result<Option<TransportEvent>> {
        let Some(pipe) = self.pipe.as_mut() else {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "Discord IPC is not connected"));
        };
        loop {
            if let Some(response) = take_activity_response(&mut pipe.buffer, awaiting_nonce).map_err(failure_to_io)? {
                return Ok(Some(match response {
                    ActivityResponse::Acked => TransportEvent::Acked,
                    ActivityResponse::Rejected(remote) => TransportEvent::Rejected(remote),
                    ActivityResponse::Ignored => unreachable!("stale replies are skipped before returning"),
                }));
            }
            if pipe.pump()? == 0 {
                return Ok(None);
            }
        }
    }

    fn clear(&mut self) -> io::Result<()> {
        let Some(pipe) = self.pipe.as_mut() else { return Ok(()) };
        pipe.write_frame(2, "{}")
    }

    fn close(&mut self) {
        self.pipe = None;
    }
}

// ---- Worker and session ------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Timing {
    retry_initial: Duration,
    retry_max: Duration,
    poll_interval: Duration,
    stop_timeout: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            retry_initial: Duration::from_secs(2),
            retry_max: Duration::from_secs(30),
            poll_interval: Duration::from_millis(250),
            // Covers the bounded handshake (500 ms) + response (120 ms) waits with margin.
            stop_timeout: Duration::from_millis(800),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ActivityPhase {
    #[default]
    None,
    Pending,
    Acked,
    Rejected,
}

/// Observable worker state (also inspected by tests). `last_error` is the most recent
/// bounded/sanitized failure; it is cleared on a successful connect/ACK.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct WorkerStatus {
    connected: bool,
    activity: ActivityPhase,
    last_error: Option<PresenceFailure>,
    connect_attempts: u32,
    send_attempts: u32,
}

struct Shared {
    /// `None`: keep running. `Some(clear)`: stop, sending the op-2 clear when connected and
    /// an activity was actually attempted if true.
    stop: Mutex<Option<bool>>,
    wake: Condvar,
    status: Mutex<WorkerStatus>,
}

impl Shared {
    fn stop_requested(&self) -> Option<bool> {
        *self.stop.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update_status(&self, update: impl FnOnce(&mut WorkerStatus)) {
        let mut status = self.status.lock().unwrap_or_else(PoisonError::into_inner);
        update(&mut status);
    }

    #[cfg(test)]
    fn status_snapshot(&self) -> WorkerStatus {
        self.status.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

fn wait_for_wake(shared: &Shared, duration: Duration) {
    if duration.is_zero() {
        return;
    }
    let guard = shared.stop.lock().unwrap_or_else(PoisonError::into_inner);
    if guard.is_some() {
        return;
    }
    let _ = shared.wake.wait_timeout(guard, duration);
}

fn advance_backoff(backoff: &mut Duration, timing: &Timing) -> Duration {
    let delay = *backoff;
    *backoff = backoff.saturating_mul(2).min(timing.retry_max);
    delay
}

fn note_failure(shared: &Shared, warned: &mut bool, failure: PresenceFailure) {
    shared.update_status(|status| status.last_error = Some(failure.clone()));
    if !*warned {
        *warned = true;
        tracing::warn!("discord presence: {failure}; the game continues without presence");
    } else {
        tracing::debug!("discord presence: {failure}");
    }
}

fn announce_acked(shared: &Shared, announced: &mut bool, backoff: &mut Duration, timing: &Timing) {
    shared.update_status(|status| {
        status.activity = ActivityPhase::Acked;
        status.last_error = None;
    });
    *backoff = timing.retry_initial;
    if !*announced {
        *announced = true;
        tracing::info!("discord presence: In game is shown");
    }
}

fn run_worker(
    mut transport: Box<dyn Transport>,
    config: PresenceConfig,
    shared: Arc<Shared>,
    started_unix: u64,
    pid: u32,
    timing: Timing,
    done: mpsc::Sender<()>,
) {
    // The elapsed timer is fixed for the session; a fresh correlation nonce is generated for
    // every SET_ACTIVITY attempt (including retries and reconnects).
    let mut connected = false;
    let mut activity = ActivityPhase::None;
    let mut awaiting_nonce: Option<String> = None;
    let mut next_connect = Instant::now();
    let mut next_retry: Option<Instant> = None;
    let mut backoff = timing.retry_initial;
    let mut warned = false;
    let mut announced = false;

    loop {
        if let Some(clear) = shared.stop_requested() {
            if clear && connected && activity != ActivityPhase::None {
                if let Err(error) = transport.clear() {
                    let failure = PresenceFailure::from_io(FailureStage::Clear, &error);
                    shared.update_status(|status| status.last_error = Some(failure.clone()));
                    tracing::debug!("discord presence: clear on stop failed: {failure}");
                }
            }
            transport.close();
            shared.update_status(|status| {
                status.connected = false;
                status.activity = ActivityPhase::None;
            });
            let _ = done.send(());
            return;
        }

        if !connected {
            let now = Instant::now();
            if now < next_connect {
                wait_for_wake(&shared, next_connect - now);
                continue;
            }
            shared.update_status(|status| status.connect_attempts += 1);
            match transport.connect(&config.app_id) {
                Ok(()) => {
                    connected = true;
                    activity = ActivityPhase::None;
                    awaiting_nonce = None;
                    next_retry = None;
                    shared.update_status(|status| {
                        status.connected = true;
                        status.activity = ActivityPhase::None;
                        status.last_error = None;
                    });
                    continue;
                }
                Err(error) => {
                    transport.close();
                    let failure = PresenceFailure::from_io(FailureStage::Connect, &error);
                    note_failure(&shared, &mut warned, failure);
                    next_connect = Instant::now() + advance_backoff(&mut backoff, &timing);
                    continue;
                }
            }
        }

        let mut disconnected = false;
        for _ in 0..MAX_POLL_EVENTS_PER_TICK {
            match transport.poll_event(awaiting_nonce.as_deref()) {
                Ok(Some(TransportEvent::Acked)) => {
                    if activity != ActivityPhase::Acked {
                        activity = ActivityPhase::Acked;
                        awaiting_nonce = None;
                        next_retry = None;
                        announce_acked(&shared, &mut announced, &mut backoff, &timing);
                        tracing::debug!("discord presence: late matching ACK received");
                    }
                }
                Ok(Some(TransportEvent::Rejected(remote))) => {
                    let failure = PresenceFailure::from_remote(FailureStage::Activity, remote);
                    activity = ActivityPhase::Rejected;
                    awaiting_nonce = None;
                    let delay = advance_backoff(&mut backoff, &timing);
                    next_retry = Some(Instant::now() + delay);
                    shared.update_status(|status| status.activity = ActivityPhase::Rejected);
                    note_failure(&shared, &mut warned, failure);
                    tracing::debug!("discord presence: late matching ERROR received; retry scheduled in {} ms", delay.as_millis());
                }
                Ok(None) => break,
                Err(error) => {
                    let failure = PresenceFailure::from_io(FailureStage::Poll, &error);
                    note_failure(&shared, &mut warned, failure);
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected {
            transport.close();
            connected = false;
            activity = ActivityPhase::None;
            awaiting_nonce = None;
            next_retry = None;
            next_connect = Instant::now() + advance_backoff(&mut backoff, &timing);
            shared.update_status(|status| {
                status.connected = false;
                status.activity = ActivityPhase::None;
            });
            continue;
        }

        let now = Instant::now();
        let should_send = activity == ActivityPhase::None || (activity != ActivityPhase::Acked && next_retry.is_some_and(|at| now >= at));
        if should_send {
            let nonce = next_activity_nonce();
            let command = set_activity_json(pid, started_unix, &nonce);
            shared.update_status(|status| status.send_attempts += 1);
            match transport.send_activity(&command, &nonce) {
                Ok(SendActivityResult::Acked) => {
                    activity = ActivityPhase::Acked;
                    awaiting_nonce = None;
                    next_retry = None;
                    announce_acked(&shared, &mut announced, &mut backoff, &timing);
                }
                Ok(SendActivityResult::Pending) => {
                    activity = ActivityPhase::Pending;
                    awaiting_nonce = Some(nonce);
                    let delay = advance_backoff(&mut backoff, &timing);
                    next_retry = Some(Instant::now() + delay);
                    shared.update_status(|status| status.activity = ActivityPhase::Pending);
                    // Explicitly unknown: no matching ACK was received, so the timer is not reset
                    // and a fresh-nonce retry is scheduled.
                    tracing::debug!("discord presence: activity response pending; retry scheduled in {} ms", delay.as_millis());
                }
                Ok(SendActivityResult::Rejected(remote)) => {
                    let failure = PresenceFailure::from_remote(FailureStage::Activity, remote);
                    activity = ActivityPhase::Rejected;
                    awaiting_nonce = None;
                    let delay = advance_backoff(&mut backoff, &timing);
                    next_retry = Some(Instant::now() + delay);
                    shared.update_status(|status| status.activity = ActivityPhase::Rejected);
                    note_failure(&shared, &mut warned, failure);
                    tracing::debug!("discord presence: activity rejected; retry scheduled in {} ms", delay.as_millis());
                }
                Err(error) => {
                    let failure = PresenceFailure::from_io(FailureStage::Activity, &error);
                    note_failure(&shared, &mut warned, failure);
                    transport.close();
                    connected = false;
                    activity = ActivityPhase::None;
                    awaiting_nonce = None;
                    next_retry = None;
                    next_connect = Instant::now() + advance_backoff(&mut backoff, &timing);
                    shared.update_status(|status| {
                        status.connected = false;
                        status.activity = ActivityPhase::None;
                    });
                    continue;
                }
            }
        }

        let wait = match activity {
            ActivityPhase::Acked => timing.poll_interval,
            ActivityPhase::Pending | ActivityPhase::Rejected => {
                let until_retry = next_retry.map_or(timing.poll_interval, |at| at.saturating_duration_since(Instant::now()));
                until_retry.min(timing.poll_interval)
            }
            ActivityPhase::None => Duration::ZERO,
        };
        if wait.is_zero() {
            continue;
        }
        wait_for_wake(&shared, wait);
    }
}

/// One running worker. Stopping is idempotent and bounded: the caller waits at most
/// `timing.stop_timeout` for the worker acknowledgement and never blocks unboundedly.
/// Production transport calls are themselves bounded (non-blocking poll, 500 ms handshake,
/// 120 ms response wait), so the worker exits after at most one such bounded call when the
/// stop flag is set. If a blocking OS pipe write/stall or an unresponsive transport ever
/// outlives the timeout, the handle is detached rather than blocking game exit; the worker
/// still observes the stop flag as soon as the call returns, and process termination ends it.
struct PresenceSession {
    shared: Arc<Shared>,
    worker: Option<std::thread::JoinHandle<()>>,
    done: Option<mpsc::Receiver<()>>,
    timing: Timing,
    stopped: bool,
}

impl PresenceSession {
    fn spawn(config: PresenceConfig, transport: Box<dyn Transport>, started_unix: u64, pid: u32, timing: Timing) -> io::Result<Self> {
        let shared = Arc::new(Shared { stop: Mutex::new(None), wake: Condvar::new(), status: Mutex::new(WorkerStatus::default()) });
        let (done_tx, done_rx) = mpsc::channel();
        let worker_shared = Arc::clone(&shared);
        let handle = std::thread::Builder::new().name("indica-discord-presence".to_owned()).spawn(move || {
            run_worker(transport, config, worker_shared, started_unix, pid, timing, done_tx);
        })?;
        Ok(Self { shared, worker: Some(handle), done: Some(done_rx), timing, stopped: false })
    }

    /// Stops the worker with the bounded timeout. Returns `Some` only when the worker did not
    /// acknowledge in time; the caller must keep that retired worker until it exits.
    fn stop(&mut self, clear: bool) -> Option<RetiredWorker> {
        if self.stopped {
            return None;
        }
        self.stopped = true;
        {
            let mut stop = self.shared.stop.lock().unwrap_or_else(PoisonError::into_inner);
            let clear = clear || stop.unwrap_or(false);
            *stop = Some(clear);
            self.shared.wake.notify_all();
        }
        let Some(done) = self.done.take() else {
            if let Some(handle) = self.worker.take() {
                let _ = handle.join();
            }
            return None;
        };
        match done.recv_timeout(self.timing.stop_timeout) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                if let Some(handle) = self.worker.take() {
                    let _ = handle.join();
                }
                None
            }
            // Bounded exit: never wait indefinitely on a stalled local pipe; the stop flag is
            // already set and the worker exits on its next check. Process exit is the final bound.
            Err(RecvTimeoutError::Timeout) => Some(RetiredWorker { done, worker: self.worker.take(), finished: false }),
        }
    }
}

impl Drop for PresenceSession {
    fn drop(&mut self) {
        let _ = self.stop(false);
    }
}

/// A worker whose bounded stop timed out. Its stop flag is already set, but it may still be
/// inside a blocking OS call; the controller keeps its completion receiver and join handle
/// and refuses to spawn another worker until this one exits. This preserves the single-worker
/// invariant and prevents a late clear from racing a freshly re-enabled session. Dropping it
/// detaches the handle; the worker still exits on its next stop check (process exit is the
/// final bound).
struct RetiredWorker {
    done: mpsc::Receiver<()>,
    worker: Option<std::thread::JoinHandle<()>>,
    finished: bool,
}

impl RetiredWorker {
    /// Non-blocking completion check (joins only when the worker has already signalled or the
    /// channel disconnected). `false`: the worker is still running.
    fn finish_now(&mut self) -> bool {
        if !self.finished {
            match self.done.try_recv() {
                Ok(()) | Err(TryRecvError::Disconnected) => self.finished = true,
                Err(TryRecvError::Empty) => return false,
            }
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaunchOutcome {
    Disabled,
    Dormant(DormantReason),
    Started,
    AlreadyStarted,
    /// A previous timed-out stop left a worker still exiting; no new worker was created.
    Busy,
}

/// Owns at most one live presence session, plus at most one retired worker that is still
/// exiting after a timed-out bounded stop. `start` is idempotent while a session is active,
/// and re-enableable after `stop`/`opt_out` or a `Disabled`/`Dormant` result: each later
/// explicit `start` with a `Ready` gate creates a fresh worker, transport and worker status,
/// using the session start timestamp passed by the caller. Disabled/dormant gates never call
/// `make_transport`, so zero transport or thread work happens for them.
#[derive(Default)]
struct PresenceController {
    session: Option<PresenceSession>,
    retired: Option<RetiredWorker>,
}

impl PresenceController {
    fn new() -> Self {
        Self::default()
    }

    fn is_active(&self) -> bool {
        self.session.is_some()
    }

    #[cfg(test)]
    fn has_retired(&self) -> bool {
        self.retired.is_some()
    }

    #[cfg(test)]
    fn status(&self) -> Option<WorkerStatus> {
        self.session.as_ref().map(|session| session.shared.status_snapshot())
    }

    /// Reaps a finished retired worker (joining its handle) without blocking. `false` means
    /// an earlier timed-out worker is still alive, so no new worker may be created yet.
    fn reap_retired_now(&mut self) -> bool {
        let Some(retired) = self.retired.as_mut() else { return true };
        if retired.finish_now() {
            self.retired = None;
            true
        } else {
            false
        }
    }

    fn start(
        &mut self,
        gate: PresenceGate,
        make_transport: impl FnOnce() -> Box<dyn Transport>,
        started_unix: u64,
        pid: u32,
        timing: Timing,
    ) -> io::Result<LaunchOutcome> {
        if self.session.is_some() {
            return Ok(LaunchOutcome::AlreadyStarted);
        }
        if !self.reap_retired_now() {
            return Ok(LaunchOutcome::Busy);
        }
        match gate {
            PresenceGate::Disabled => Ok(LaunchOutcome::Disabled),
            PresenceGate::Dormant(reason) => Ok(LaunchOutcome::Dormant(reason)),
            PresenceGate::Ready(config) => {
                let transport = make_transport();
                match PresenceSession::spawn(config, transport, started_unix, pid, timing) {
                    Ok(session) => {
                        self.session = Some(session);
                        Ok(LaunchOutcome::Started)
                    }
                    Err(error) => Err(error),
                }
            }
        }
    }

    /// Stops the active session, if any. Returns whether a session was stopped. A timed-out
    /// stop is retained in `retired` until the worker exits; repeated calls never double-clear.
    fn stop(&mut self, clear: bool) -> bool {
        let _ = self.reap_retired_now();
        let Some(mut session) = self.session.take() else { return false };
        if let Some(retired) = session.stop(clear) {
            self.retired = Some(retired);
        }
        true
    }

    /// Runtime opt-out: clears and stops the active session, if any. Idempotent and not
    /// terminal; a later `start`/re-enable may create a fresh session.
    fn opt_out(&mut self) -> bool {
        self.stop(true)
    }
}

fn warn_dormant(reason: DormantReason) {
    match reason {
        DormantReason::InvalidOptIn => tracing::warn!(
            "discord presence: {OPT_IN_KEY}/{OPT_IN_ENV} is not a valid on/off value; presence stays off and no connection is made"
        ),
        DormantReason::MissingAppId => tracing::warn!(
            "discord presence: opted in but no app ID is configured ({APP_ID_KEY}/{APP_ID_ENV}); presence is dormant and no connection is made"
        ),
        DormantReason::InvalidAppId => tracing::warn!(
            "discord presence: configured app ID is invalid; presence is dormant and no connection is made"
        ),
    }
}

// ---- Process lifecycle hooks (used by start.rs and system/ending.rs) ---------------------------------------

static GLOBAL: OnceLock<Mutex<PresenceController>> = OnceLock::new();

/// The transport factory used by the process-wide enable/start path. Production uses the local
/// Discord named pipe; in test builds it uses the test-support fake when installed and a
/// never-connecting stub otherwise, so no test can open a real pipe even by accident.
#[cfg(not(test))]
fn make_transport() -> Box<dyn Transport> {
    Box::new(NamedPipeTransport::new())
}

#[cfg(test)]
fn make_transport() -> Box<dyn Transport> {
    test_support::fake_transport().unwrap_or_else(|| Box::new(test_support::DisabledTransport))
}

/// Enables presence using the reset/re-enable-safe controller: while a session is active this
/// is idempotent (`AlreadyActive`, no second worker/transport and no config re-read); otherwise
/// it re-reads the current opt-in/app-ID configuration and starts a fresh session with a fresh
/// start timestamp when the gate is `Ready`. Disabled/dormant gates never build a transport or
/// spawn a worker. A still-exiting retired worker yields `Busy` without creating a duplicate.
/// Never blocks startup on Discord and never fails the game. The outcome lets F10 show honest
/// status/help for missing/invalid app IDs, env overrides and busy/failed starts.
pub fn enable(settings_path: &Path) -> PresenceEnableOutcome {
    let lock = GLOBAL.get_or_init(|| Mutex::new(PresenceController::new()));
    let mut controller = lock.lock().unwrap_or_else(PoisonError::into_inner);
    if controller.is_active() {
        return PresenceEnableOutcome::AlreadyActive;
    }
    let gate = resolve_gate_from_path(settings_path);
    let outcome = controller.start(gate, make_transport, unix_now(), std::process::id(), Timing::default());
    match outcome {
        Ok(LaunchOutcome::Disabled) => PresenceEnableOutcome::Disabled,
        Ok(LaunchOutcome::Dormant(reason)) => {
            warn_dormant(reason);
            PresenceEnableOutcome::Dormant(reason)
        }
        Ok(LaunchOutcome::Started) => {
            tracing::info!("discord presence: enabled (In game + elapsed time only)");
            PresenceEnableOutcome::Started
        }
        Ok(LaunchOutcome::AlreadyStarted) => PresenceEnableOutcome::AlreadyActive,
        Ok(LaunchOutcome::Busy) => {
            tracing::debug!("discord presence: previous worker is still stopping; enable skipped");
            PresenceEnableOutcome::Busy
        }
        Err(error) => {
            tracing::warn!("discord presence: not started ({error}); the game continues");
            PresenceEnableOutcome::Failed
        }
    }
}

/// Starts presence at game-session start, or re-enables it after a previous `stop`/`opt_out`
/// or a `Disabled`/`Dormant` result. Same semantics as [`enable`]; ignores the returned
/// outcome for existing callers (`start.rs`).
pub fn start(settings_path: &Path) {
    let _ = enable(settings_path);
}

/// Called at session ending. Clean exits clear the activity exactly once; unclean exits
/// stop without clear. Both are bounded and non-fatal. The controller is not marked terminal,
/// so a later explicit start could re-enable if the process continued.
pub fn session_ending(clean: bool) {
    let Some(lock) = GLOBAL.get() else { return };
    let stopped = lock.lock().unwrap_or_else(PoisonError::into_inner).stop(clean);
    if stopped {
        tracing::info!("discord presence: stopped ({} exit)", if clean { "clean" } else { "unclean" });
    }
}

/// Clears and stops presence on an explicit opt-out (the F10 toggle disable hook).
/// Idempotent and NOT terminal: a later [`enable`]/[`start`] re-reads the opt-in and may
/// create a fresh session/worker/transport with a fresh session start timestamp (opt-in gate
/// still applies).
pub fn opt_out() {
    let Some(lock) = GLOBAL.get() else { return };
    let stopped = lock.lock().unwrap_or_else(PoisonError::into_inner).opt_out();
    if stopped {
        tracing::info!("discord presence: cleared on opt-out");
    }
}

/// Test-only seam for F10 integration tests: lets the real process-wide enable/opt-out
/// controller run against a fake transport with the same reset/re-enable lifecycle, without
/// ever constructing the named-pipe transport. Not compiled into production.
#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    #[derive(Debug, Default)]
    pub(crate) struct FakeLog {
        pub connects: usize,
        pub connect_ids: Vec<String>,
        pub activities: Vec<String>,
        pub clears: usize,
        pub closes: usize,
        online: bool,
    }

    type Shared = Arc<Mutex<FakeLog>>;

    struct FakeTransport {
        log: Shared,
    }

    impl Transport for FakeTransport {
        fn connect(&mut self, app_id: &str) -> io::Result<()> {
            let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
            log.connects += 1;
            log.connect_ids.push(app_id.to_owned());
            log.online = true;
            Ok(())
        }

        fn send_activity(&mut self, activity_command_json: &str, _nonce: &str) -> io::Result<SendActivityResult> {
            let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
            if !log.online {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe is closed"));
            }
            log.activities.push(activity_command_json.to_owned());
            Ok(SendActivityResult::Acked)
        }

        fn poll_event(&mut self, _awaiting_nonce: Option<&str>) -> io::Result<Option<TransportEvent>> {
            let log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
            if log.online { Ok(None) } else { Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe is closed")) }
        }

        fn clear(&mut self) -> io::Result<()> {
            self.log.lock().unwrap_or_else(PoisonError::into_inner).clears += 1;
            Ok(())
        }

        fn close(&mut self) {
            let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
            log.closes += 1;
            log.online = false;
        }
    }

    /// Never-connecting fallback for test builds when no fake is installed: no OS calls.
    pub(super) struct DisabledTransport;

    impl Transport for DisabledTransport {
        fn connect(&mut self, _app_id: &str) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::NotFound, "test transport disabled"))
        }
        fn send_activity(&mut self, _activity_command_json: &str, _nonce: &str) -> io::Result<SendActivityResult> {
            Err(io::Error::new(io::ErrorKind::NotConnected, "test transport disabled"))
        }
        fn poll_event(&mut self, _awaiting_nonce: Option<&str>) -> io::Result<Option<TransportEvent>> {
            Ok(None)
        }
        fn clear(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn close(&mut self) {}
    }

    static FAKE: Mutex<Option<Shared>> = Mutex::new(None);

    pub(super) fn fake_transport() -> Option<Box<dyn Transport>> {
        FAKE.lock().unwrap_or_else(PoisonError::into_inner).clone().map(|log| Box::new(FakeTransport { log }) as Box<dyn Transport>)
    }

    /// Stops any process-wide presence session and returns the controller to a fresh state.
    pub(crate) fn reset_global() {
        if let Some(lock) = GLOBAL.get() {
            let mut controller = lock.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = controller.stop(false);
            *controller = PresenceController::new();
        }
    }

    /// Installs a fake transport for the process-wide enable path and returns its log.
    /// Call [`cleanup`] when done so no session/worker outlives the test.
    pub(crate) fn install_fake() -> Shared {
        reset_global();
        let log: Shared = Arc::new(Mutex::new(FakeLog::default()));
        *FAKE.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&log));
        log
    }

    /// Stops the process-wide session, clears the fake transport and resets the controller.
    pub(crate) fn cleanup() {
        reset_global();
        *FAKE.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const TEST_ID: &str = "1585909274608013455";
    const OTHER_ID: &str = "1234567890123456789";
    const START: u64 = 1_767_323_045;
    const PID: u32 = 4242;

    fn none_env(_: &str) -> Option<String> {
        None
    }

    fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |key| pairs.iter().find(|(name, _)| *name == key).map(|(_, value)| (*value).to_owned())
    }

    fn test_timing() -> Timing {
        Timing {
            retry_initial: Duration::from_millis(2),
            retry_max: Duration::from_millis(8),
            poll_interval: Duration::from_millis(2),
            stop_timeout: Duration::from_millis(500),
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum FakeSendBehavior {
        Ack,
        Pending,
        Rejected(RemoteError),
        MissingNonceReply,
    }

    #[derive(Default)]
    struct FakeLog {
        connects: Vec<String>,
        activities: Vec<String>,
        clears: usize,
        closes: usize,
        online: bool,
        connect_failures_left: u32,
        connect_error_kind: Option<io::ErrorKind>,
        send_behaviors: VecDeque<FakeSendBehavior>,
        frames: VecDeque<(u32, String)>,
        ignored_replies: usize,
        poll_failures_left: u32,
        poll_error_kind: Option<io::ErrorKind>,
        clear_failures_left: u32,
    }

    type FakeShared = Arc<(Mutex<FakeLog>, Condvar)>;

    struct FakeTransport {
        log: FakeShared,
        drop_signal: Option<mpsc::Sender<()>>,
    }

    impl FakeTransport {
        fn new(log: &FakeShared) -> Self {
            Self { log: Arc::clone(log), drop_signal: None }
        }
    }

    impl Drop for FakeTransport {
        fn drop(&mut self) {
            if let Some(signal) = self.drop_signal.take() {
                let _ = signal.send(());
            }
        }
    }

    impl Transport for FakeTransport {
        fn connect(&mut self, app_id: &str) -> io::Result<()> {
            let (lock, wake) = &*self.log;
            let mut log = lock.lock().unwrap();
            log.connects.push(app_id.to_owned());
            if log.connect_failures_left > 0 {
                log.connect_failures_left -= 1;
                let kind = log.connect_error_kind.unwrap_or(io::ErrorKind::NotFound);
                wake.notify_all();
                return Err(io::Error::new(kind, "configured connect failure"));
            }
            log.online = true;
            wake.notify_all();
            Ok(())
        }

        fn send_activity(&mut self, activity_command_json: &str, nonce: &str) -> io::Result<SendActivityResult> {
            let (lock, wake) = &*self.log;
            let mut log = lock.lock().unwrap();
            if !log.online {
                wake.notify_all();
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe is closed"));
            }
            assert_eq!(
                activity_nonce(activity_command_json).as_deref(),
                Some(nonce),
                "transport send_activity must receive the nonce embedded in the request"
            );
            log.activities.push(activity_command_json.to_owned());
            let behavior = log.send_behaviors.pop_front().unwrap_or(FakeSendBehavior::Ack);
            wake.notify_all();
            Ok(match behavior {
                FakeSendBehavior::Ack => SendActivityResult::Acked,
                FakeSendBehavior::Pending => SendActivityResult::Pending,
                FakeSendBehavior::Rejected(error) => SendActivityResult::Rejected(error),
                FakeSendBehavior::MissingNonceReply => {
                    let frame = parse_server_frame(1, r#"{"cmd":"SET_ACTIVITY","evt":null,"nonce":null}"#)
                        .expect("static missing-nonce reply frame parses");
                    match classify_activity(frame, Some(nonce)) {
                        Ok(_) => panic!("a missing-nonce reply must never resolve the current request"),
                        Err(failure) => return Err(failure_to_io(failure)),
                    }
                }
            })
        }

        fn poll_event(&mut self, awaiting_nonce: Option<&str>) -> io::Result<Option<TransportEvent>> {
            let (lock, wake) = &*self.log;
            let mut log = lock.lock().unwrap();
            if !log.online {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe is closed"));
            }
            if log.poll_failures_left > 0 {
                log.poll_failures_left -= 1;
                let kind = log.poll_error_kind.unwrap_or(io::ErrorKind::InvalidData);
                return Err(io::Error::new(kind, "configured poll failure"));
            }
            loop {
                let Some((opcode, body)) = log.frames.pop_front() else { return Ok(None) };
                let frame = parse_server_frame(opcode, &body).map_err(failure_to_io)?;
                match classify_activity(frame, awaiting_nonce) {
                    Ok(ActivityResponse::Ignored) => {
                        log.ignored_replies += 1;
                        wake.notify_all();
                        continue;
                    }
                    Ok(ActivityResponse::Acked) => {
                        wake.notify_all();
                        return Ok(Some(TransportEvent::Acked));
                    }
                    Ok(ActivityResponse::Rejected(remote)) => {
                        wake.notify_all();
                        return Ok(Some(TransportEvent::Rejected(remote)));
                    }
                    Err(failure) => return Err(failure_to_io(failure)),
                }
            }
        }

        fn clear(&mut self) -> io::Result<()> {
            let (lock, wake) = &*self.log;
            let mut log = lock.lock().unwrap();
            log.clears += 1;
            if log.clear_failures_left > 0 {
                log.clear_failures_left -= 1;
                wake.notify_all();
                return Err(io::Error::other("configured clear failure"));
            }
            wake.notify_all();
            Ok(())
        }

        fn close(&mut self) {
            let (lock, wake) = &*self.log;
            let mut log = lock.lock().unwrap();
            log.closes += 1;
            log.online = false;
            wake.notify_all();
        }
    }

    fn new_fake() -> (FakeShared, Box<dyn Transport>) {
        let log: FakeShared = Arc::new((Mutex::new(FakeLog::default()), Condvar::new()));
        let transport = Box::new(FakeTransport::new(&log)) as Box<dyn Transport>;
        (log, transport)
    }

    struct BlockingTransport {
        entered: mpsc::Sender<()>,
        dropped: mpsc::Sender<()>,
        gate: Arc<(Mutex<bool>, Condvar)>,
        clears: Arc<AtomicUsize>,
    }

    impl Transport for BlockingTransport {
        fn connect(&mut self, _app_id: &str) -> io::Result<()> {
            let _ = self.entered.send(());
            let (lock, wake) = &*self.gate;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = wake.wait(released).unwrap();
            }
            Err(io::Error::new(io::ErrorKind::TimedOut, "blocked connect released by test"))
        }

        fn send_activity(&mut self, _activity_command_json: &str, _nonce: &str) -> io::Result<SendActivityResult> {
            Err(io::Error::other("no activity can be sent before a handshake completes"))
        }

        fn poll_event(&mut self, _awaiting_nonce: Option<&str>) -> io::Result<Option<TransportEvent>> {
            Ok(None)
        }

        fn clear(&mut self) -> io::Result<()> {
            self.clears.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn close(&mut self) {}
    }

    impl Drop for BlockingTransport {
        fn drop(&mut self) {
            let _ = self.dropped.send(());
        }
    }

    struct BlockingFixture {
        gate: Arc<(Mutex<bool>, Condvar)>,
        clears: Arc<AtomicUsize>,
        entered: mpsc::Receiver<()>,
        dropped: mpsc::Receiver<()>,
        transport: Option<BlockingTransport>,
    }

    impl BlockingFixture {
        fn new() -> Self {
            let gate = Arc::new((Mutex::new(false), Condvar::new()));
            let clears = Arc::new(AtomicUsize::new(0));
            let (entered_tx, entered_rx) = mpsc::channel();
            let (dropped_tx, dropped_rx) = mpsc::channel();
            let transport = BlockingTransport {
                entered: entered_tx,
                dropped: dropped_tx,
                gate: Arc::clone(&gate),
                clears: Arc::clone(&clears),
            };
            Self { gate, clears, entered: entered_rx, dropped: dropped_rx, transport: Some(transport) }
        }

        fn take_transport(&mut self) -> BlockingTransport {
            self.transport.take().expect("one blocking transport")
        }

        fn release(&self) {
            let (lock, wake) = &*self.gate;
            *lock.lock().unwrap() = true;
            wake.notify_all();
        }
    }

    fn wait_for(log: &FakeShared, mut done: impl FnMut(&FakeLog) -> bool, timeout: Duration) -> bool {
        let (lock, wake) = &**log;
        let mut guard = lock.lock().unwrap();
        let deadline = Instant::now() + timeout;
        loop {
            if done(&guard) {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            let (next, _) = wake.wait_timeout(guard, left).unwrap();
            guard = next;
        }
    }

    fn wait_until(mut condition: impl FnMut() -> bool, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if condition() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn ready_gate(id: &str) -> PresenceGate {
        PresenceGate::Ready(PresenceConfig { app_id: id.to_owned() })
    }

    fn activity_nonce(command: &str) -> Option<String> {
        match parse_json(command).ok()?.field("nonce") {
            Some(Json::String(nonce)) if !nonce.is_empty() => Some(nonce.clone()),
            _ => None,
        }
    }

    fn assert_activity_command(command: &str, pid: u32, start: u64) -> String {
        let nonce = activity_nonce(command).unwrap_or_else(|| panic!("missing string nonce in {command}"));
        assert_eq!(command, set_activity_json(pid, start, &nonce), "canonical SET_ACTIVITY body with nonce");
        for absent in ["assets", "state", "buttons", "game title", "character", "account", "token", "secret"] {
            assert!(!command.to_ascii_lowercase().contains(&absent.to_ascii_lowercase()), "activity leaked {absent}: {command}");
        }
        nonce
    }

    fn assert_activity_commands(activities: &[String], pid: u32, start: u64) -> Vec<String> {
        let nonces: Vec<String> = activities.iter().map(|command| assert_activity_command(command, pid, start)).collect();
        let unique: std::collections::BTreeSet<&String> = nonces.iter().collect();
        assert_eq!(unique.len(), nonces.len(), "each SET_ACTIVITY request must use a fresh nonce: {nonces:?}");
        nonces
    }

    fn push_server_frame(log: &FakeShared, body: String) {
        let (lock, wake) = &**log;
        lock.lock().unwrap().frames.push_back((1, body));
        wake.notify_all();
    }

    #[test]
    fn built_in_discord_app_id_defaults_on_and_strict_personal_marker() {
        assert_eq!(BUILT_IN_DISCORD_APP_ID, "1445160676522856458");
        assert!(valid_app_id(BUILT_IN_DISCORD_APP_ID), "the built-in Discord app ID is a valid Discord ID");
        assert_eq!(BUILT_IN_APP_ID, Some(BUILT_IN_DISCORD_APP_ID));
        for public in [None, Some(""), Some("0"), Some("false"), Some("true"), Some("personal"), Some(" 1"), Some("1 "), Some("PERSONAL"), Some("yes")] {
            assert!(!personal_build_marker(public), "marker {public:?} must not identify a personal build");
        }
        assert!(personal_build_marker(Some("1")), "only the exact value 1 marks a personal build");
        let compiled_personal = personal_build_default();
        assert_eq!(compiled_personal, personal_build_marker(option_env!("INDICA_PERSONAL_BUILD")));
        assert!(default_opt_in_enabled(), "Rich Presence defaults ON for public and personal RC1 builds");
        let builtin = || PresenceGate::Ready(PresenceConfig { app_id: BUILT_IN_DISCORD_APP_ID.to_owned() });
        // The pure helper still supports an explicit default-OFF policy for tests/comparison.
        assert_eq!(resolve_gate_for_build(None, &none_env, false), PresenceGate::Disabled);
        assert_eq!(resolve_gate_for_build(None, &none_env, true), builtin());
        // Compiled production default is ON with the built-in app ID; absent/empty keeps ON.
        assert_eq!(resolve_gate(None, &none_env), builtin(), "compiled default is ON");
        assert_eq!(resolve_gate(Some(""), &none_env), builtin(), "empty file keeps default ON");
        assert_eq!(resolve_gate(Some("# comment only\n"), &none_env), builtin());
        // Explicit Off (file or environment) opts out despite default ON.
        for off in ["off", "OFF", " 0 ", "false", "No"] {
            assert_eq!(resolve_gate(Some(&format!("discord_presence = {off}\n")), &none_env), PresenceGate::Disabled, "{off}");
        }
        assert_eq!(resolve_gate(None, &env_of(&[(OPT_IN_ENV, "off")])), PresenceGate::Disabled, "env opt-out wins over default ON");
        assert_eq!(resolve_gate(Some("discord_presence = on\n"), &env_of(&[(OPT_IN_ENV, "off")])), PresenceGate::Disabled, "env opt-out wins over file on");
        // Under a default-OFF policy, an app ID alone never opts in; under default ON it overrides the ID.
        assert_eq!(resolve_gate_for_build(Some(&format!("discord_app_id = {TEST_ID}\n")), &none_env, false), PresenceGate::Disabled, "an app ID alone does not opt in to a default-OFF policy");
        assert_eq!(resolve_gate_for_build(Some(&format!("discord_app_id = {TEST_ID}\n")), &none_env, true), ready_gate(TEST_ID), "default-ON honors a custom file override");
        assert_eq!(resolve_gate(None, &env_of(&[(APP_ID_ENV, TEST_ID)])), ready_gate(TEST_ID), "default-ON honors a custom env override");
        // Explicit On also uses the built-in Discord app ID when no custom override exists.
        assert_eq!(resolve_gate(Some("discord_presence = on\n"), &none_env), builtin());
        assert_eq!(resolve_gate(None, &env_of(&[(OPT_IN_ENV, "1")])), builtin());
    }

    #[test]
    fn default_on_with_builtin_id_and_explicit_off_wins() {
        let builtin = || PresenceGate::Ready(PresenceConfig { app_id: BUILT_IN_DISCORD_APP_ID.to_owned() });
        // Default-ON policy: unset/empty/no key resolves to the built-in ID; default-OFF stays Off.
        assert_eq!(resolve_gate_for_build(None, &none_env, true), builtin());
        assert_eq!(resolve_gate_for_build(Some(""), &none_env, true), builtin());
        assert_eq!(resolve_gate_for_build(Some("# comment only\n"), &none_env, true), builtin());
        assert_eq!(resolve_gate_for_build(None, &none_env, false), PresenceGate::Disabled);
        assert_eq!(resolve_gate_for_build(None, &env_of(&[(OPT_IN_ENV, "   ")]), true), builtin(), "empty env opt-in is unset, so the default applies");
        assert_eq!(
            resolve_gate_for_build(Some("discord_presence =\n"), &env_of(&[(OPT_IN_ENV, "   ")]), true),
            PresenceGate::Dormant(DormantReason::InvalidOptIn),
            "a present but empty file opt-in is invalid and never falls through to the default"
        );
        // Explicit Off in the file or environment wins over default ON.
        for off in ["off", "OFF", " 0 ", "false", "No"] {
            assert_eq!(
                resolve_gate_for_build(Some(&format!("discord_presence = {off}\n")), &none_env, true),
                PresenceGate::Disabled,
                "file opt-out {off:?} must win over default ON"
            );
        }
        assert_eq!(resolve_gate_for_build(Some("discord_presence = on\n"), &env_of(&[(OPT_IN_ENV, "off")]), true), PresenceGate::Disabled, "env off wins over file on and default ON");
        assert_eq!(resolve_gate_for_build(Some("discord_presence = off\n"), &env_of(&[(OPT_IN_ENV, "on")]), true), builtin(), "explicit env on wins over file off");
        assert_eq!(resolve_gate_for_build(Some("discord_presence = off\n"), &env_of(&[(OPT_IN_ENV, "  ")]), true), PresenceGate::Disabled, "empty env opt-in is unset, file off wins");

        // Invalid opt-in values never enable (or fall through to the default).
        assert_eq!(resolve_gate_for_build(Some("discord_presence = maybe\n"), &none_env, true), PresenceGate::Dormant(DormantReason::InvalidOptIn));
        assert_eq!(resolve_gate_for_build(Some("discord_presence =\n"), &none_env, true), PresenceGate::Dormant(DormantReason::InvalidOptIn));
        assert_eq!(
            resolve_gate_for_build(Some("discord_presence = on\n"), &env_of(&[(OPT_IN_ENV, "maybe")]), true),
            PresenceGate::Dormant(DormantReason::InvalidOptIn),
            "invalid env opt-in wins over valid file and never enables"
        );
        assert_eq!(
            resolve_gate_for_build(Some("discord_presence = maybe\n"), &env_of(&[(OPT_IN_ENV, "yes")]), true),
            builtin(),
            "valid env opt-in wins over invalid file"
        );
    }

    #[test]
    fn custom_app_id_overrides_builtin_with_env_precedence_and_fail_closed() {
        for default_on in [false, true] {
            let opt_file = if default_on { String::new() } else { "discord_presence = on\n".to_owned() };
            let with_opt = |extra: &str| format!("{opt_file}{extra}");
            let none = |_: &str| None;
            // No custom override: built-in Discord app ID.
            assert_eq!(resolve_gate_for_build((!opt_file.is_empty()).then_some(opt_file.as_str()), &none, default_on), PresenceGate::Ready(PresenceConfig { app_id: BUILT_IN_DISCORD_APP_ID.to_owned() }));
            // Valid file override wins over built-in (with or without an explicit opt-in line under default ON).
            let custom_file = format!("discord_app_id = {TEST_ID}\n");
            assert_eq!(resolve_gate_for_build(Some(&with_opt(&custom_file)), &none, default_on), PresenceGate::Ready(PresenceConfig { app_id: TEST_ID.to_owned() }));
            // Valid env override wins over file and built-in.
            assert_eq!(
                resolve_gate_for_build(Some(&with_opt(&custom_file)), &env_of(&[(APP_ID_ENV, OTHER_ID)]), default_on),
                PresenceGate::Ready(PresenceConfig { app_id: OTHER_ID.to_owned() })
            );
            // Invalid non-empty env override fails closed (no fallback to file or built-in).
            assert_eq!(
                resolve_gate_for_build(Some(&with_opt(&custom_file)), &env_of(&[(APP_ID_ENV, "bad")]), default_on),
                PresenceGate::Dormant(DormantReason::InvalidAppId)
            );
            assert_eq!(
                resolve_gate_for_build(Some(&with_opt("")), &env_of(&[(APP_ID_ENV, "bad")]), default_on),
                PresenceGate::Dormant(DormantReason::InvalidAppId)
            );
            // Invalid file override fails closed (no fallback to built-in).
            assert_eq!(
                resolve_gate_for_build(Some(&with_opt("discord_app_id = bad\n")), &none, default_on),
                PresenceGate::Dormant(DormantReason::InvalidAppId)
            );
            // Empty env override is unset and falls back to file, then built-in.
            assert_eq!(
                resolve_gate_for_build(Some(&with_opt(&custom_file)), &env_of(&[(APP_ID_ENV, "   ")]), default_on),
                PresenceGate::Ready(PresenceConfig { app_id: TEST_ID.to_owned() })
            );
            assert_eq!(
                resolve_gate_for_build((!opt_file.is_empty()).then_some(opt_file.as_str()), &env_of(&[(APP_ID_ENV, "   ")]), default_on),
                PresenceGate::Ready(PresenceConfig { app_id: BUILT_IN_DISCORD_APP_ID.to_owned() })
            );
        }
        // Default ON with an invalid custom file ID stays dormant, not built-in.
        assert_eq!(
            resolve_gate_for_build(Some("discord_app_id = bad\n"), &none_env, true),
            PresenceGate::Dormant(DormantReason::InvalidAppId)
        );
    }

    #[test]
    fn default_on_resolves_builtin_id_in_worker_payload() {
        let gate = resolve_gate(None, &none_env);
        assert_eq!(gate, PresenceGate::Ready(PresenceConfig { app_id: BUILT_IN_DISCORD_APP_ID.to_owned() }));
        let (log, transport) = new_fake();
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(gate, move || transport, START, PID, test_timing()).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        {
            let state = log.0.lock().unwrap();
            assert_eq!(state.connects, vec![BUILT_IN_DISCORD_APP_ID.to_owned()], "handshake uses the built-in Discord app ID");
            assert_eq!(state.activities.len(), 1);
            assert_activity_command(&state.activities[0], PID, START);
        }
        assert!(controller.stop(true));
        assert_eq!(log.0.lock().unwrap().clears, 1);
    }

    #[test]
    fn app_id_validation_matches_prior_policy() {
        for good in ["12345678901234567", "1234567890123456789", "18446744073709551615"] {
            assert!(valid_app_id(good), "{good}");
        }
        for bad in [
            "",
            " ",
            "abc",
            "123",
            "1234567890123456",
            "0123456789012345678",
            "123456789012345678901",
            "99999999999999999999",
            "+1234567890123456789",
            "-1234567890123456789",
            "12345678901234567 ",
            " 1234567890123456789",
            "0000000000000000001",
            "1234567890123456789\n",
            "\u{ff11}234567890123456789",
            "12345678x0123456789",
        ] {
            assert!(!valid_app_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn gate_defaults_on_and_requires_valid_app_id_with_env_precedence() {
        let file = format!("\u{feff}# saved menu preferences\r\ndiscord_presence = on # opt in\r\ndiscord_app_id = {TEST_ID}\r\nother = kept\r\n");
        assert_eq!(resolve_gate(Some(&file), &none_env), ready_gate(TEST_ID));
        assert_eq!(resolve_gate(None, &env_of(&[(OPT_IN_ENV, "1"), (APP_ID_ENV, OTHER_ID)])), ready_gate(OTHER_ID));
        assert_eq!(resolve_gate(Some(&file), &env_of(&[(OPT_IN_ENV, "off")])), PresenceGate::Disabled, "env opt-out wins");
        assert_eq!(resolve_gate(Some(&file), &env_of(&[(APP_ID_ENV, OTHER_ID)])), ready_gate(OTHER_ID), "env app ID wins");
        assert_eq!(
            resolve_gate(Some(&file), &env_of(&[(APP_ID_ENV, "not-an-id")])),
            PresenceGate::Dormant(DormantReason::InvalidAppId),
            "an invalid env app ID does not silently fall back to the file"
        );
        assert_eq!(
            resolve_gate(Some(&file), &env_of(&[(APP_ID_ENV, "   ")])),
            ready_gate(TEST_ID),
            "an empty env app ID is treated as unset"
        );
        assert_eq!(
            resolve_gate(Some("discord_presence = on\n"), &none_env),
            PresenceGate::Ready(PresenceConfig { app_id: BUILT_IN_DISCORD_APP_ID.to_owned() }),
            "explicit opt-in uses the built-in Discord app ID when no custom ID is configured"
        );
        assert_eq!(
            resolve_gate(Some(&format!("discord_presence = on\ndiscord_app_id = bad\n")), &none_env),
            PresenceGate::Dormant(DormantReason::InvalidAppId)
        );
        assert_eq!(
            resolve_gate(Some(&format!("discord_presence = maybe\ndiscord_app_id = {TEST_ID}\n")), &none_env),
            PresenceGate::Dormant(DormantReason::InvalidOptIn)
        );
        assert_eq!(
            resolve_gate(Some(&format!("discord_presence = maybe\ndiscord_app_id = {TEST_ID}\n")), &env_of(&[(OPT_IN_ENV, "yes")])),
            ready_gate(TEST_ID),
            "valid env opt-in wins over an invalid file value"
        );
        assert_eq!(resolve_gate(Some(&file), &env_of(&[(OPT_IN_ENV, "maybe")])), PresenceGate::Dormant(DormantReason::InvalidOptIn));
        for on in ["on", "ON", " 1 ", "true", "Yes"] {
            assert_eq!(
                resolve_gate(Some(&format!("Discord_Presence = {on}\nDISCORD_APP_ID = {TEST_ID}\n")), &none_env),
                ready_gate(TEST_ID),
                "{on}"
            );
        }
        for off in ["off", "OFF", " 0 ", "false", "No"] {
            assert_eq!(
                resolve_gate(Some(&format!("discord_presence = {off}\ndiscord_app_id = {TEST_ID}\n")), &none_env),
                PresenceGate::Disabled,
                "{off}"
            );
        }
        assert_eq!(
            resolve_gate(Some(&format!("discord_presence = off\ndiscord_presence = on\ndiscord_app_id = {TEST_ID}\n")), &none_env),
            ready_gate(TEST_ID),
            "last file line wins"
        );
        assert_eq!(
            resolve_gate(Some(&format!("discord_presence = on\ndiscord_app_id = {OTHER_ID}\ndiscord_app_id = {TEST_ID}\n")), &none_env),
            ready_gate(TEST_ID)
        );
    }

    #[test]
    fn disabled_and_dormant_gates_never_build_a_transport_or_thread() {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&calls);
        let factory = |count: Arc<AtomicUsize>| move || -> Box<dyn Transport> {
            count.fetch_add(1, Ordering::SeqCst);
            panic!("disabled or dormant presence must not construct a transport")
        };
        let mut controller = PresenceController::new();
        for gate in [
            PresenceGate::Disabled,
            PresenceGate::Dormant(DormantReason::InvalidOptIn),
            PresenceGate::Dormant(DormantReason::MissingAppId),
            PresenceGate::Dormant(DormantReason::InvalidAppId),
        ] {
            let outcome = controller.start(gate.clone(), factory(Arc::clone(&count)), START, PID, test_timing()).unwrap();
            assert!(!matches!(outcome, LaunchOutcome::Started), "{gate:?}: {outcome:?}");
            assert!(!controller.is_active());
            assert!(!controller.has_retired());
            assert!(!controller.stop(true), "nothing to stop for {gate:?}");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0, "the transport factory was never called");
        // Re-enable: a later Ready start on the same controller starts fresh; while active,
        // repeated start stays idempotent and never constructs a second transport/worker.
        let (log, transport) = new_fake();
        let ready_calls = Arc::new(AtomicUsize::new(0));
        let ready_count = Arc::clone(&ready_calls);
        let outcome = controller
            .start(
                ready_gate(TEST_ID),
                move || {
                    ready_count.fetch_add(1, Ordering::SeqCst);
                    transport
                },
                START,
                PID,
                test_timing(),
            )
            .unwrap();
        assert_eq!(outcome, LaunchOutcome::Started);
        assert_eq!(ready_calls.load(Ordering::SeqCst), 1);
        assert!(controller.is_active());
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        let outcome = controller
            .start(
                ready_gate(TEST_ID),
                || -> Box<dyn Transport> { panic!("active controller must not build another transport") },
                START + 1,
                PID,
                test_timing(),
            )
            .unwrap();
        assert_eq!(outcome, LaunchOutcome::AlreadyStarted);
        assert_eq!(ready_calls.load(Ordering::SeqCst), 1);
        assert!(controller.stop(true));
        assert_eq!(log.0.lock().unwrap().clears, 1);
    }

    #[test]
    fn payloads_are_minimal_neutral_and_deterministic() {
        assert_eq!(handshake_json("1234567890123456789"), r#"{"v":1,"client_id":"1234567890123456789"}"#);
        assert_eq!(in_game_activity_json(START), r#"{"details":"In game","timestamps":{"start":1767323045}}"#);
        let command = set_activity_json(PID, START, "nonce-test-1");
        assert_eq!(
            command,
            r#"{"cmd":"SET_ACTIVITY","nonce":"nonce-test-1","args":{"pid":4242,"activity":{"details":"In game","timestamps":{"start":1767323045}}}}"#
        );
        for absent in ["assets", "state", "buttons", "game title", "character", "account", "token", "secret"] {
            assert!(!command.to_ascii_lowercase().contains(&absent.to_ascii_lowercase()), "{absent}");
        }
        // Canonical payload is stable for fixed inputs; the nonce changes per request, and the
        // elapsed start stays fixed across retries when passed unchanged.
        assert_eq!(set_activity_json(PID, START, "nonce-test-1"), command);
        assert_ne!(set_activity_json(PID, START, "nonce-test-2"), command);
        assert!(set_activity_json(PID, START + 1, "nonce-test-1").contains("\"start\":1767323046"));
        assert_eq!(set_activity_json(1, 2, "a\"b\\c"), r#"{"cmd":"SET_ACTIVITY","nonce":"a\"b\\c","args":{"pid":1,"activity":{"details":"In game","timestamps":{"start":2}}}}"#);
        let fresh: Vec<String> = (0..64).map(|_| next_activity_nonce()).collect();
        assert!(fresh.iter().all(|nonce| nonce.starts_with("indica-") && nonce.is_ascii() && !nonce.is_empty()), "{fresh:?}");
        let unique: std::collections::BTreeSet<&String> = fresh.iter().collect();
        assert_eq!(unique.len(), fresh.len(), "every request gets a fresh nonce: {fresh:?}");

        // Frame encoding: little-endian opcode (4 bytes), little-endian UTF-8 length (4 bytes), body.
        let body = handshake_json("1234567890123456789");
        let frame = encode_frame(0, &body);
        assert_eq!(&frame[..4], &0u32.to_le_bytes());
        assert_eq!(&frame[4..8], &(body.len() as u32).to_le_bytes());
        assert_eq!(&frame[8..], body.as_bytes());
        let set_frame = encode_frame(1, &command);
        assert_eq!(&set_frame[..4], &1u32.to_le_bytes());
        assert_eq!(&set_frame[4..8], &(command.len() as u32).to_le_bytes());
        assert_eq!(&set_frame[8..], command.as_bytes());
        let clear_frame = encode_frame(2, "{}");
        assert_eq!(&clear_frame, &[2, 0, 0, 0, 2, 0, 0, 0, b'{', b'}']);
        // Structured parsing replaces substring READY/ERROR matching.
        assert_eq!(parse_server_frame(1, r#"{"evt":"READY"}"#).unwrap(), ServerFrame::Ready { cmd: None, nonce: None });
        assert!(matches!(parse_server_frame(1, r#"{"evt":"ERROR"}"#).unwrap(), ServerFrame::Rejected { .. }));
    }

    #[test]
    fn frame_decoder_handles_partial_and_oversized_frames() {
        let body = r#"{"evt":"READY"}"#;
        let full = encode_frame(1, body);
        let mut buffer = Vec::new();
        assert_eq!(take_frame(&mut buffer).unwrap(), None);
        buffer.extend_from_slice(&full[..5]);
        assert_eq!(take_frame(&mut buffer).unwrap(), None);
        buffer.extend_from_slice(&full[5..11]);
        assert_eq!(take_frame(&mut buffer).unwrap(), None);
        buffer.extend_from_slice(&full[11..]);
        assert_eq!(take_frame(&mut buffer).unwrap(), Some((1, body.to_owned())));
        assert_eq!(take_frame(&mut buffer).unwrap(), None);
        let mut too_long = (MAX_FRAME_BYTES as u32 + 1).to_le_bytes().to_vec();
        too_long.splice(0..0, 1u32.to_le_bytes());
        assert!(take_frame(&mut too_long).is_err());
        // Malformed UTF-8 body is rejected without panicking.
        let mut bad_utf8 = Vec::from(1u32.to_le_bytes());
        bad_utf8.extend_from_slice(&2u32.to_le_bytes());
        bad_utf8.extend_from_slice(&[0xff, 0xfe]);
        assert!(take_frame(&mut bad_utf8).is_err());
    }

    #[test]
    fn named_pipe_paths_are_pure_and_constructing_transport_does_no_io() {
        for index in 0..10u8 {
            assert_eq!(pipe_path(PIPE_PREFIX, index), format!(r"\\.\pipe\discord-ipc-{index}"));
        }
        let transport = NamedPipeTransport::new();
        assert_eq!(transport.prefix, PIPE_PREFIX);
        assert!(transport.pipe.is_none());
        // No connect/send/poll/clear is called here; tests never open a real pipe.
    }

    #[test]
    fn worker_sends_minimal_activity_and_clears_once_on_stop() {
        let app_id = "1234567890123456789";
        let (log, transport) = new_fake();
        let once = Arc::new(AtomicUsize::new(0));
        let factory_count = Arc::clone(&once);
        let mut controller = PresenceController::new();
        let outcome = controller
            .start(
                ready_gate(app_id),
                move || {
                    factory_count.fetch_add(1, Ordering::SeqCst);
                    transport
                },
                START,
                PID,
                test_timing(),
            )
            .unwrap();
        assert_eq!(outcome, LaunchOutcome::Started);
        assert_eq!(once.load(Ordering::SeqCst), 1);
        assert!(controller.is_active());
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Acked), Duration::from_secs(2)));
        {
            let state = log.0.lock().unwrap();
            assert_eq!(state.connects, vec![app_id.to_owned()]);
            assert_eq!(state.activities.len(), 1);
            assert_activity_commands(&state.activities, PID, START);
            assert_eq!(state.clears, 0);
        }
        let status = controller.status().unwrap();
        assert_eq!(status.activity, ActivityPhase::Acked);
        assert_eq!(status.last_error, None);
        assert_eq!(status.send_attempts, 1);
        // While active, a repeated start is idempotent: no second worker or transport.
        let outcome = controller
            .start(
                ready_gate(app_id),
                || -> Box<dyn Transport> { panic!("active controller must not build another transport") },
                START,
                PID,
                test_timing(),
            )
            .unwrap();
        assert_eq!(outcome, LaunchOutcome::AlreadyStarted);
        assert_eq!(once.load(Ordering::SeqCst), 1);
        assert!(controller.stop(true), "the live session is stopped");
        assert!(!controller.is_active());
        assert!(!controller.has_retired());
        {
            let state = log.0.lock().unwrap();
            assert_eq!(state.clears, 1, "clean stop sends exactly one clear");
            assert!(state.closes >= 1, "the transport is closed");
            assert!(!state.online);
        }
        assert!(!controller.stop(true), "a second stop is idempotent");
        assert_eq!(log.0.lock().unwrap().clears, 1);
    }

    #[test]
    fn reconnect_and_refresh_keep_the_original_elapsed_start() {
        let (log, transport) = new_fake();
        let mut controller = PresenceController::new();
        let outcome = controller.start(ready_gate(TEST_ID), move || transport, START, PID, test_timing()).unwrap();
        assert_eq!(outcome, LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        // Simulate Discord closing the pipe: the next non-blocking poll reports the close and reconnects.
        {
            let (lock, wake) = &*log;
            let mut state = lock.lock().unwrap();
            state.online = false;
            wake.notify_all();
        }
        assert!(wait_for(&log, |log| log.activities.len() >= 2, Duration::from_secs(2)), "worker reconnects and re-sends");
        {
            let state = log.0.lock().unwrap();
            assert!(state.connects.len() >= 2, "reconnect attempts recorded");
            let nonces = assert_activity_commands(&state.activities, PID, START);
            assert!(nonces.len() >= 2 && nonces[0] != nonces[1], "reconnect gets a fresh nonce with the original elapsed start");
        }
        assert!(controller.stop(true));
        assert_eq!(log.0.lock().unwrap().clears, 1);
    }

    #[test]
    fn unavailable_discord_is_nonfatal_and_retries_with_backoff_until_ready() {
        // Two failed connects, then Discord comes up: the game-side API never blocks or fails.
        let log: FakeShared = Arc::new((Mutex::new(FakeLog { connect_failures_left: 2, ..FakeLog::default() }), Condvar::new()));
        let transport = Box::new(FakeTransport::new(&log)) as Box<dyn Transport>;
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, test_timing()).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        {
            let state = log.0.lock().unwrap();
            assert_eq!(state.connects.len(), 3, "two failures then one success");
            assert_eq!(state.activities.len(), 1);
            assert_activity_commands(&state.activities, PID, START);
        }
        let started = Instant::now();
        assert!(controller.stop(true));
        assert!(started.elapsed() < Duration::from_secs(1), "stop wait is bounded");
        assert_eq!(log.0.lock().unwrap().clears, 1);

        // Always unavailable: the worker still retries in the background and stops promptly with no clear.
        let log: FakeShared = Arc::new((Mutex::new(FakeLog { connect_failures_left: u32::MAX, ..FakeLog::default() }), Condvar::new()));
        let transport = Box::new(FakeTransport::new(&log)) as Box<dyn Transport>;
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, test_timing()).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.connects.len() >= 2, Duration::from_secs(2)), "retry loop makes progress without busy-looping");
        let started = Instant::now();
        assert!(controller.stop(true));
        assert!(started.elapsed() < Duration::from_secs(1));
        {
            let state = log.0.lock().unwrap();
            assert_eq!(state.clears, 0, "nothing was ever shown, so nothing to clear");
            assert!(state.closes >= 1);
            assert!(state.connects.len() < 100, "bounded backoff, not a busy loop");
        }
    }

    #[test]
    fn stop_without_clear_does_not_send_clear_for_unclean_exit() {
        let (log, transport) = new_fake();
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, test_timing()).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(controller.stop(false));
        {
            let state = log.0.lock().unwrap();
            assert_eq!(state.clears, 0, "unclean exit path stops the worker without promising a clear");
            assert!(state.closes >= 1);
        }
    }

    #[test]
    fn config_file_is_read_only_and_missing_file_defaults_on() {
        let folder = std::env::temp_dir().join(format!("indica-presence-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let settings = folder.join("settings.ini");
        let menu = folder.join("menu_style.ini");
        std::fs::write(&settings, "resolution = default\n").unwrap();
        let builtin = PresenceGate::Ready(PresenceConfig { app_id: BUILT_IN_DISCORD_APP_ID.to_owned() });
        // Missing menu_style.ini uses the default-ON policy; resolution never creates the file.
        assert_eq!(resolve_gate_from_path_with(&settings, &none_env), builtin);
        assert!(!menu.exists(), "resolution does not create menu_style.ini");
        let menu_text = format!("discord_presence = on\ndiscord_app_id = {TEST_ID}\n");
        std::fs::write(&menu, &menu_text).unwrap();
        assert_eq!(resolve_gate_from_path_with(&settings, &none_env), ready_gate(TEST_ID));
        assert_eq!(std::fs::read_to_string(&menu).unwrap(), menu_text, "configuration is never rewritten");
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "resolution = default\n");
        // Explicit Off in the file opts out and remains read-only.
        let off_text = "discord_presence = off\n";
        std::fs::write(&menu, off_text).unwrap();
        assert_eq!(resolve_gate_from_path_with(&settings, &none_env), PresenceGate::Disabled);
        assert_eq!(std::fs::read_to_string(&menu).unwrap(), off_text);
        std::fs::remove_file(&menu).unwrap();
        assert_eq!(resolve_gate_from_path_with(&settings, &none_env), builtin);
        assert!(!menu.exists(), "resolution does not create menu_style.ini");
        let _ = std::fs::remove_dir_all(&folder);
    }

    // ---- Hardening tests: structured protocol, timeouts, late frames, bounded lifecycle ------------------------

    #[test]
    fn structured_json_parser_is_strict_and_bounded() {
        assert_eq!(parse_json("null").unwrap(), Json::Null);
        assert_eq!(parse_json("true").unwrap(), Json::Bool);
        assert_eq!(parse_json(" false ").unwrap(), Json::Bool);
        assert_eq!(parse_json(" 123 ").unwrap(), Json::Number("123".into()));
        let object = parse_json(r#"{"cmd":"SET_ACTIVITY","args":{"pid":1,"flag":true,"none":null,"arr":[1,2,{}]}}"#).unwrap();
        assert_eq!(object.field("cmd"), Some(&Json::String("SET_ACTIVITY".into())));
        assert_eq!(object.field("missing"), None);
        let escaped = parse_json(r#"{"evt":"REA\u0044Y","s":"a\n\"\\\/\b\f\r\t","u":"\uD83D\uDE00"}"#).unwrap();
        assert_eq!(escaped.field("evt"), Some(&Json::String("READY".into())));
        assert_eq!(escaped.field("s"), Some(&Json::String("a\n\"\\/\u{8}\u{c}\r\t".into())));
        assert_eq!(escaped.field("u"), Some(&Json::String("\u{1F600}".into())));
        // Duplicate keys: last wins, matching common JSON object semantics.
        assert_eq!(parse_json(r#"{"evt":"ERROR","evt":"READY"}"#).unwrap().field("evt"), Some(&Json::String("READY".into())));

        for bad in [
            "",
            " ",
            "{",
            "}",
            "[1,]",
            "{\"a\":1,}",
            "{\"a\":}",
            "{a:1}",
            "\"unterminated",
            "\"bad\\x\"",
            "\"line\nbreak\"",
            "\"\\u12\"",
            "\"\\uD800\"",
            "\"\\uDC00\"",
            "01",
            "-",
            "1.",
            "1e",
            "true false",
            "nul",
            "{\"a\":1}x",
            "[1 2]",
            "\u{feff}{}",
        ] {
            assert!(parse_json(bad).is_err(), "{bad:?}");
        }
        let too_deep = format!("{}0{}", "[".repeat(MAX_JSON_DEPTH + 1), "]".repeat(MAX_JSON_DEPTH + 1));
        assert!(parse_json(&too_deep).is_err(), "depth limit rejects without unbounded recursion");
        let at_limit = format!("{}0{}", "[".repeat(MAX_JSON_DEPTH), "]".repeat(MAX_JSON_DEPTH));
        assert!(parse_json(&at_limit).is_ok());
    }

    #[test]
    fn server_frames_are_opcode_and_structure_aware() {
        let ready = parse_server_frame(1, r#"{"cmd":"DISPATCH","data":{"v":1},"evt":"READY","nonce":null}"#).unwrap();
        assert_eq!(ready, ServerFrame::Ready { cmd: Some("DISPATCH".into()), nonce: None });
        assert_eq!(classify_handshake(ready), Ok(()));

        let old_rejected = parse_server_frame(
            1,
            r#"{"cmd":"SET_ACTIVITY","data":{"code":4000,"message":"bad app"},"evt":"ERROR","nonce":null}"#,
        )
        .unwrap();
        assert_eq!(
            old_rejected,
            ServerFrame::Rejected { cmd: Some("SET_ACTIVITY".into()), nonce: None, code: Some(4000), message: Some("bad app".into()) }
        );
        // An old missing-nonce reply is rejected as a protocol mismatch, never as a rejection
        // or acknowledgement of the current nonce-bearing request.
        let old_failure = classify_activity(old_rejected, Some("n1")).unwrap_err();
        assert_eq!(old_failure.kind, FailureKind::Mismatched);
        assert_eq!(old_failure.stage, FailureStage::Activity);
        assert_eq!(old_failure.code, None);
        assert_eq!(format!("{old_failure}"), "mismatched stage=activity: ERROR response is missing nonce");
        assert!(!format!("{old_failure}").contains("bad app"));

        let rejected = parse_server_frame(
            1,
            r#"{"cmd":"SET_ACTIVITY","data":{"code":4000,"message":"bad app"},"evt":"ERROR","nonce":"n1"}"#,
        )
        .unwrap();
        assert_eq!(classify_activity(rejected, Some("n1")).unwrap(), ActivityResponse::Rejected(RemoteError { code: Some(4000), message: Some("bad app".into()), cmd: Some("SET_ACTIVITY".into()), nonce: Some("n1".into()) }));
        let stale_rejected = parse_server_frame(
            1,
            r#"{"cmd":"SET_ACTIVITY","data":{"code":4000,"message":"stale secret"},"evt":"ERROR","nonce":"stale"}"#,
        )
        .unwrap();
        assert_eq!(classify_activity(stale_rejected, Some("n1")).unwrap(), ActivityResponse::Ignored);

        // Substring traps: an ERROR whose message says READY is still an ERROR, and vice versa.
        let error_with_ready_text = parse_server_frame(1, r#"{"evt":"ERROR","data":{"message":"READY"}}"#).unwrap();
        assert!(matches!(error_with_ready_text, ServerFrame::Rejected { code: None, .. }));
        assert!(classify_handshake(error_with_ready_text).is_err());
        let ready_with_error_text = parse_server_frame(1, r#"{"evt":"READY","data":{"message":"ERROR"}}"#).unwrap();
        assert_eq!(ready_with_error_text, ServerFrame::Ready { cmd: None, nonce: None });
        assert_eq!(classify_handshake(ready_with_error_text), Ok(()));
        assert_eq!(
            parse_server_frame(1, r#"{"evt":"READY_EXTRA"}"#).unwrap(),
            ServerFrame::Frame { evt: Some("READY_EXTRA".into()), cmd: None, nonce: None }
        );
        assert_eq!(
            parse_server_frame(1, r#"{"foo":"READY"}"#).unwrap(),
            ServerFrame::Frame { evt: None, cmd: None, nonce: None }
        );

        // Normal SET_ACTIVITY ack has evt null or absent and echoes the request nonce;
        // command matches when present.
        for body in [
            r#"{"cmd":"SET_ACTIVITY","data":{},"evt":null,"nonce":"n1"}"#,
            r#"{"cmd":"SET_ACTIVITY","nonce":"n1"}"#,
            r#"{"nonce":"n1"}"#,
        ] {
            let frame = parse_server_frame(1, body).unwrap();
            assert_eq!(classify_activity(frame, Some("n1")).unwrap(), ActivityResponse::Acked, "{body}");
        }
        // Old nonce-less replies and replies for another/stale request never acknowledge the
        // current request: missing nonce is an error, wrong nonce is ignored.
        for body in [
            r#"{"cmd":"SET_ACTIVITY","data":{},"evt":null,"nonce":null}"#,
            r#"{"cmd":"SET_ACTIVITY"}"#,
            "{}",
        ] {
            let frame = parse_server_frame(1, body).unwrap();
            let failure = classify_activity(frame, Some("n1")).unwrap_err();
            assert_eq!(failure.kind, FailureKind::Mismatched, "{body}: {failure}");
            assert!(format!("{failure}").contains("missing nonce"), "{body}: {failure}");
        }
        let stale_ack = parse_server_frame(1, r#"{"cmd":"SET_ACTIVITY","evt":null,"nonce":"stale"}"#).unwrap();
        assert_eq!(classify_activity(stale_ack, Some("n1")).unwrap(), ActivityResponse::Ignored);
        let stale_ack_without_request = parse_server_frame(1, r#"{"nonce":"n1"}"#).unwrap();
        assert_eq!(classify_activity(stale_ack_without_request, None).unwrap(), ActivityResponse::Ignored);

        // CLOSE (op 2) is valid JSON with optional code/message; other opcodes are mismatched.
        assert_eq!(parse_server_frame(2, "{}").unwrap(), ServerFrame::Close { code: None, message: None });
        assert_eq!(
            parse_server_frame(2, r#"{"code":4000,"message":"going away"}"#).unwrap(),
            ServerFrame::Close { code: Some(4000), message: Some("going away".into()) }
        );
        assert_eq!(
            parse_server_frame(2, r#"{"data":{"code":4001,"message":"nested"}}"#).unwrap(),
            ServerFrame::Close { code: Some(4001), message: Some("nested".into()) }
        );

        for (opcode, body) in [
            (1, "not json"),
            (1, "[]"),
            (1, r#"{"evt":5}"#),
            (1, r#"{"cmd":5}"#),
            (1, r#"{"nonce":{}}"#),
            (1, r#"{"evt":"READY","nonce":5}"#),
            (2, "not json"),
            (2, "[]"),
            (0, r#"{"evt":"READY"}"#),
            (3, "{}"),
            (99, "{}"),
        ] {
            assert!(parse_server_frame(opcode, body).is_err(), "{opcode}: {body}");
        }
        let oversized = format!("{{\"pad\":\"{}\"}}", "a".repeat(MAX_FRAME_BYTES));
        assert!(parse_server_frame(1, &oversized).is_err());
        let exact_limit = format!("{{\"pad\":\"{}\"}}", "a".repeat(MAX_FRAME_BYTES - 10));
        assert_eq!(exact_limit.len(), MAX_FRAME_BYTES);
        assert!(parse_server_frame(1, &exact_limit).is_ok());

        // Untrusted remote error text is sanitized, bounded, and long digit runs are redacted.
        let raw = format!(
            r#"{{"evt":"ERROR","cmd":"SET_ACTIVITY","data":{{"code":4000,"message":"bad 1234567890123456789 {}"}}}}"#,
            "x".repeat(500)
        );
        match parse_server_frame(1, &raw).unwrap() {
            ServerFrame::Rejected { message: Some(message), code: Some(4000), .. } => {
                assert!(message.contains("[id]") && !message.contains("1234567890123456789"));
                assert!(message.chars().count() <= ERROR_MESSAGE_CHARS);
            }
            other => panic!("unexpected parse: {other:?}"),
        }
    }

    #[test]
    fn mismatched_nonce_or_command_fails_safely() {
        let ready_with_nonce = ServerFrame::Ready { cmd: Some("DISPATCH".into()), nonce: Some("n1".into()) };
        let failure = classify_handshake(ready_with_nonce).unwrap_err();
        assert_eq!(failure.kind, FailureKind::Mismatched);
        assert_eq!(failure.stage, FailureStage::Handshake);
        assert!(!format!("{failure}").contains("n1"), "remote nonce must not leak into diagnostics");
        let ready_wrong_cmd = ServerFrame::Ready { cmd: Some("WRONG".into()), nonce: None };
        assert_eq!(classify_handshake(ready_wrong_cmd).unwrap_err().kind, FailureKind::Mismatched);
        assert_eq!(classify_handshake(ServerFrame::Ready { cmd: None, nonce: None }), Ok(()));
        let close = ServerFrame::Close { code: Some(4000), message: Some("bye".into()) };
        let close_failure = classify_handshake(close).unwrap_err();
        assert_eq!(close_failure.kind, FailureKind::Closed);
        assert!(!format!("{close_failure}").contains("bye"));

        for frame in [
            ServerFrame::Frame { evt: None, cmd: Some("OTHER".into()), nonce: Some("n1".into()) },
            ServerFrame::Frame { evt: None, cmd: None, nonce: None },
            ServerFrame::Frame { evt: Some("DISPATCH".into()), cmd: Some("SET_ACTIVITY".into()), nonce: Some("n1".into()) },
            ServerFrame::Frame { evt: Some("DISPATCH".into()), cmd: None, nonce: None },
            ServerFrame::Ready { cmd: Some("DISPATCH".into()), nonce: None },
        ] {
            let failure = classify_activity(frame, Some("n1")).unwrap_err();
            assert_eq!(failure.kind, FailureKind::Mismatched, "{failure}");
            assert_eq!(failure.stage, FailureStage::Activity, "{failure}");
        }
        // Matching nonce with absent command is accepted; stale/wrong nonce is ignored even
        // when the stale frame carries another command or an error payload.
        assert_eq!(
            classify_activity(ServerFrame::Frame { evt: None, cmd: None, nonce: Some("n1".into()) }, Some("n1")).unwrap(),
            ActivityResponse::Acked
        );
        for frame in [
            ServerFrame::Frame { evt: None, cmd: Some("SET_ACTIVITY".into()), nonce: Some("stale".into()) },
            ServerFrame::Frame { evt: None, cmd: Some("OTHER".into()), nonce: Some("stale".into()) },
            ServerFrame::Rejected { cmd: Some("SET_ACTIVITY".into()), nonce: Some("stale".into()), code: Some(4000), message: Some("secret remote text".into()) },
            ServerFrame::Rejected { cmd: Some("OTHER".into()), nonce: Some("stale".into()), code: Some(4000), message: None },
        ] {
            assert_eq!(classify_activity(frame, Some("n1")).unwrap(), ActivityResponse::Ignored);
        }
        // A matching-nonce ERROR with a mismatched command is a protocol mismatch whose
        // diagnostics retain only stage/kind and never remote command/message content.
        let wrong_cmd = ServerFrame::Rejected {
            cmd: Some("SECRET_CMD".into()),
            nonce: Some("n1".into()),
            code: Some(4000),
            message: Some("SECRET_MESSAGE_1234567890123456789".into()),
        };
        let wrong_cmd_failure = classify_activity(wrong_cmd, Some("n1")).unwrap_err();
        assert_eq!(wrong_cmd_failure.kind, FailureKind::Mismatched);
        assert_eq!(wrong_cmd_failure.stage, FailureStage::Activity);
        assert_eq!(wrong_cmd_failure.code, None);
        let rendered = format!("{wrong_cmd_failure}");
        assert_eq!(rendered, "mismatched stage=activity: ERROR response command mismatch");
        for leaked in ["SECRET_CMD", "SECRET_MESSAGE", "1234567890123456789", "n1"] {
            assert!(!rendered.contains(leaked), "{leaked} leaked into {rendered}");
        }
        let missing_nonce = ServerFrame::Rejected { cmd: Some("SET_ACTIVITY".into()), nonce: None, code: Some(4000), message: Some("secret".into()) };
        assert_eq!(classify_activity(missing_nonce, Some("n1")).unwrap_err().kind, FailureKind::Mismatched);
        let activity_close = ServerFrame::Close { code: Some(4000), message: Some("secret close".into()) };
        let close_failure = classify_activity(activity_close, Some("n1")).unwrap_err();
        assert_eq!(close_failure.kind, FailureKind::Closed);
        assert_eq!(close_failure.stage, FailureStage::Activity);
        assert!(!format!("{close_failure}").contains("secret close"));
    }

    #[test]
    fn frame_buffer_correlates_ack_and_error_by_nonce_and_ignores_stale_replies() {
        let mut buffer = Vec::new();
        buffer.extend_from_slice(&encode_frame(1, r#"{"cmd":"SET_ACTIVITY","nonce":"stale-1","evt":null}"#));
        buffer.extend_from_slice(&encode_frame(
            1,
            r#"{"cmd":"SET_ACTIVITY","nonce":"stale-2","evt":"ERROR","data":{"code":4000,"message":"SECRET_STALE"}}"#,
        ));
        buffer.extend_from_slice(&encode_frame(1, r#"{"cmd":"SET_ACTIVITY","nonce":"current","evt":null}"#));
        assert_eq!(take_activity_response(&mut buffer, Some("current")).unwrap(), Some(ActivityResponse::Acked));
        assert!(buffer.is_empty());

        // A partial frame stays buffered until the remaining bytes arrive.
        buffer.extend_from_slice(&encode_frame(1, r#"{"cmd":"SET_ACTIVITY","nonce":"next","evt":null}"#));
        let partial = buffer.split_off(buffer.len() - 3);
        assert_eq!(take_activity_response(&mut buffer, Some("next")).unwrap(), None);
        assert!(!buffer.is_empty());
        buffer.extend_from_slice(&partial);
        assert_eq!(take_activity_response(&mut buffer, Some("next")).unwrap(), Some(ActivityResponse::Acked));

        let mut error_buffer = encode_frame(
            1,
            r#"{"cmd":"SET_ACTIVITY","nonce":"cur","evt":"ERROR","data":{"code":4011,"message":"SECRET_REMOTE_MESSAGE"}}"#,
        );
        let Some(ActivityResponse::Rejected(remote)) = take_activity_response(&mut error_buffer, Some("cur")).unwrap() else {
            panic!("matching nonce ERROR must be returned as rejection");
        };
        assert_eq!(remote.code, Some(4011));
        let failure = PresenceFailure::from_remote(FailureStage::Activity, remote);
        assert_eq!(format!("{failure}"), "rejected stage=activity code=4011");
        assert!(!format!("{failure}").contains("SECRET_REMOTE_MESSAGE"));

        // A wrong-nonce reply only is consumed and ignored (no response for the current request).
        let mut stale = encode_frame(1, r#"{"cmd":"SET_ACTIVITY","nonce":"old","evt":null}"#);
        assert_eq!(take_activity_response(&mut stale, Some("new")).unwrap(), None);
        assert!(stale.is_empty());

        // An old missing-nonce reply is an error, never an ACK.
        let mut old = encode_frame(1, r#"{"cmd":"SET_ACTIVITY","evt":null,"nonce":null}"#);
        let failure = take_activity_response(&mut old, Some("new")).unwrap_err();
        assert_eq!(failure.kind, FailureKind::Mismatched);
        assert_eq!(failure.stage, FailureStage::Activity);
        assert!(format!("{failure}").contains("missing nonce"), "{failure}");
    }

    #[test]
    fn diagnostics_distinguish_activity_rejection_from_transport_unavailable() {
        let rejected = PresenceFailure::from_remote(
            FailureStage::Activity,
            RemoteError {
                code: Some(4000),
                message: Some("SECRET_REMOTE_MESSAGE".into()),
                cmd: Some("SECRET_CMD".into()),
                nonce: Some("SECRET_NONCE".into()),
            },
        );
        assert_eq!(rejected.kind, FailureKind::Rejected);
        assert_eq!(rejected.stage, FailureStage::Activity);
        assert_eq!(rejected.code, Some(4000));
        assert_eq!(format!("{rejected}"), "rejected stage=activity code=4000");
        for leaked in ["SECRET_REMOTE_MESSAGE", "SECRET_CMD", "SECRET_NONCE"] {
            assert!(!format!("{rejected}").contains(leaked));
            assert!(!format!("{rejected:?}").contains(leaked));
        }

        let unavailable = PresenceFailure::from_io(FailureStage::Connect, &io::Error::new(io::ErrorKind::NotFound, "SECRET_PIPE_PATH"));
        assert_eq!(unavailable.kind, FailureKind::Io);
        assert_eq!(unavailable.stage, FailureStage::Connect);
        assert_eq!(unavailable.code, None);
        assert_eq!(format!("{unavailable}"), "I/O stage=connect: transport unavailable");
        assert!(!format!("{unavailable}").contains("SECRET_PIPE_PATH"));

        let timeout = PresenceFailure::from_io(FailureStage::Handshake, &io::Error::new(io::ErrorKind::TimedOut, "SECRET_TIMEOUT"));
        assert_eq!(timeout.kind, FailureKind::Timeout);
        assert_eq!(timeout.stage, FailureStage::Handshake);
        assert_eq!(format!("{timeout}"), "timeout stage=handshake: transport timed out");
        assert!(!format!("{timeout}").contains("SECRET_TIMEOUT"));

        let closed = PresenceFailure::from_io(FailureStage::Activity, &io::Error::new(io::ErrorKind::BrokenPipe, "SECRET_PIPE"));
        assert_eq!(closed.kind, FailureKind::Closed);
        assert_eq!(closed.stage, FailureStage::Activity);
        assert_eq!(format!("{closed}"), "closed stage=activity: transport closed");
        assert!(!format!("{closed}").contains("SECRET_PIPE"));

        let mismatch = PresenceFailure::mismatched(FailureStage::Activity, "SET_ACTIVITY response is missing nonce");
        let roundtrip = PresenceFailure::from_io(FailureStage::Connect, &failure_to_io(mismatch.clone()));
        assert_eq!(roundtrip, mismatch, "wrapped transport failures preserve kind/stage/detail");
        assert_ne!(format!("{rejected}"), format!("{unavailable}"));
    }

    #[test]
    fn missing_nonce_response_is_rejected_then_reconnect_uses_fresh_nonce() {
        let timing = Timing {
            retry_initial: Duration::from_millis(150),
            retry_max: Duration::from_millis(300),
            poll_interval: Duration::from_millis(2),
            stop_timeout: Duration::from_millis(500),
        };
        let log: FakeShared = Arc::new((
            Mutex::new(FakeLog {
                send_behaviors: VecDeque::from([FakeSendBehavior::MissingNonceReply, FakeSendBehavior::Ack]),
                ..FakeLog::default()
            }),
            Condvar::new(),
        ));
        let transport = Box::new(FakeTransport::new(&log)) as Box<dyn Transport>;
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, timing).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(
            wait_until(
                || controller.status().is_some_and(|s| !s.connected
                    && s.last_error.as_ref().is_some_and(|f| f.kind == FailureKind::Mismatched && f.stage == FailureStage::Activity)),
                Duration::from_secs(2)
            ),
            "old missing-nonce response is recorded as a mismatch error"
        );
        let failure = controller.status().unwrap().last_error.expect("mismatch recorded");
        assert!(format!("{failure}").contains("missing nonce"), "{failure}");
        assert_eq!(controller.status().unwrap().activity, ActivityPhase::None);
        assert!(wait_for(&log, |log| log.activities.len() == 2, Duration::from_secs(2)), "reconnects after mismatch");
        assert!(wait_until(|| controller.status().is_some_and(|s| s.connected && s.activity == ActivityPhase::Acked), Duration::from_secs(2)));
        {
            let state = log.0.lock().unwrap();
            assert_eq!(state.connects.len(), 2, "one reconnect after the missing-nonce error");
            let nonces = assert_activity_commands(&state.activities, PID, START);
            assert_eq!(nonces.len(), 2);
            assert_ne!(nonces[0], nonces[1], "the reconnected request uses a fresh nonce");
            assert_eq!(state.clears, 0);
        }
        let status = controller.status().unwrap();
        assert_eq!(status.last_error, None);
        assert_eq!(status.send_attempts, 2);
        assert!(controller.stop(true));
        assert_eq!(log.0.lock().unwrap().clears, 1);
    }

    #[test]
    fn matching_error_code_is_classified_safely_and_retried_with_fresh_nonce() {
        let timing = Timing {
            retry_initial: Duration::from_millis(150),
            retry_max: Duration::from_millis(300),
            poll_interval: Duration::from_millis(2),
            stop_timeout: Duration::from_millis(500),
        };
        let log: FakeShared = Arc::new((
            Mutex::new(FakeLog {
                send_behaviors: VecDeque::from([FakeSendBehavior::Rejected(RemoteError {
                    code: Some(4011),
                    message: Some("SECRET_REMOTE_MESSAGE 1234567890123456789".into()),
                    cmd: Some("SECRET_CMD".into()),
                    nonce: Some("SECRET_REMOTE_NONCE".into()),
                })]),
                ..FakeLog::default()
            }),
            Condvar::new(),
        ));
        let transport = Box::new(FakeTransport::new(&log)) as Box<dyn Transport>;
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, timing).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Rejected), Duration::from_secs(2)));
        let failure = controller.status().unwrap().last_error.expect("matching ERROR recorded");
        assert_eq!(failure.kind, FailureKind::Rejected);
        assert_eq!(failure.stage, FailureStage::Activity);
        assert_eq!(failure.code, Some(4011));
        let rendered = format!("{failure}");
        assert_eq!(rendered, "rejected stage=activity code=4011");
        for leaked in ["SECRET_REMOTE_MESSAGE", "1234567890123456789", "SECRET_CMD", "SECRET_REMOTE_NONCE"] {
            assert!(!rendered.contains(leaked), "{leaked} leaked into {rendered}");
            assert!(!format!("{failure:?}").contains(leaked), "{leaked} leaked into debug {failure:?}");
        }
        assert!(wait_for(&log, |log| log.activities.len() == 2, Duration::from_secs(2)), "rejection retries after backoff");
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Acked), Duration::from_secs(2)));
        {
            let state = log.0.lock().unwrap();
            assert_eq!(state.connects.len(), 1, "rejection retries on the same connection");
            let nonces = assert_activity_commands(&state.activities, PID, START);
            assert_eq!(nonces.len(), 2);
            assert_ne!(nonces[0], nonces[1], "retry after rejection uses a fresh nonce");
        }
        let status = controller.status().unwrap();
        assert_eq!(status.last_error, None);
        assert_eq!(status.send_attempts, 2);
        assert!(controller.stop(true));
        assert_eq!(log.0.lock().unwrap().clears, 1);
    }

    #[test]
    fn stale_wrong_nonce_replies_are_ignored_while_pending_and_after_ack() {
        let timing = Timing {
            retry_initial: Duration::from_millis(600),
            retry_max: Duration::from_millis(1200),
            poll_interval: Duration::from_millis(2),
            stop_timeout: Duration::from_millis(500),
        };
        let log: FakeShared = Arc::new((
            Mutex::new(FakeLog { send_behaviors: VecDeque::from([FakeSendBehavior::Pending]), ..FakeLog::default() }),
            Condvar::new(),
        ));
        let transport = Box::new(FakeTransport::new(&log)) as Box<dyn Transport>;
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, timing).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Pending), Duration::from_secs(2)));
        let nonce = {
            let state = log.0.lock().unwrap();
            assert_activity_command(&state.activities[0], PID, START)
        };
        push_server_frame(&log, r#"{"cmd":"SET_ACTIVITY","nonce":"stale-wrong-1","evt":null}"#.into());
        push_server_frame(
            &log,
            r#"{"cmd":"SET_ACTIVITY","nonce":"stale-wrong-2","evt":"ERROR","data":{"code":4000,"message":"SECRET_STALE"}}"#.into(),
        );
        assert!(wait_for(&log, |log| log.ignored_replies == 2, Duration::from_secs(2)), "stale replies are drained/ignored");
        {
            let status = controller.status().unwrap();
            assert_eq!(status.activity, ActivityPhase::Pending, "stale replies do not resolve the current request");
            assert_eq!(status.last_error, None, "stale replies do not fail the current request");
            assert!(status.connected);
            let state = log.0.lock().unwrap();
            assert_eq!(state.activities.len(), 1, "stale replies do not trigger a send or duplicate");
            assert_eq!(state.connects.len(), 1);
        }
        // A matching ACK resolves the pending request; afterwards duplicate/stale replies are
        // ignored and never trigger another activity send.
        push_server_frame(&log, format!(r#"{{"cmd":"SET_ACTIVITY","nonce":"{nonce}","evt":null}}"#));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Acked), Duration::from_secs(2)));
        assert_eq!(controller.status().unwrap().last_error, None);
        push_server_frame(&log, format!(r#"{{"cmd":"SET_ACTIVITY","nonce":"{nonce}","evt":null}}"#));
        assert!(wait_for(&log, |log| log.ignored_replies >= 3, Duration::from_secs(2)), "duplicate ACK is ignored after resolution");
        std::thread::sleep(Duration::from_millis(650));
        {
            let status = controller.status().unwrap();
            assert_eq!(status.activity, ActivityPhase::Acked, "matching ACK cancels the pending retry");
            assert_eq!(status.send_attempts, 1, "no duplicate send on ACK/refresh");
            assert_eq!(status.last_error, None);
            let state = log.0.lock().unwrap();
            assert_eq!(state.activities.len(), 1, "no duplicate SET_ACTIVITY was sent");
            assert_eq!(state.connects.len(), 1);
        }
        assert!(controller.stop(true));
        assert_eq!(log.0.lock().unwrap().clears, 1);
    }

    #[test]
    fn handshake_timeout_is_not_success_and_retries_without_sending_activity() {
        let timing = Timing {
            retry_initial: Duration::from_millis(80),
            retry_max: Duration::from_millis(160),
            poll_interval: Duration::from_millis(2),
            stop_timeout: Duration::from_millis(500),
        };
        let log: FakeShared = Arc::new((
            Mutex::new(FakeLog { connect_failures_left: 2, connect_error_kind: Some(io::ErrorKind::TimedOut), ..FakeLog::default() }),
            Condvar::new(),
        ));
        let transport = Box::new(FakeTransport::new(&log)) as Box<dyn Transport>;
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, timing).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.connects.len() == 1, Duration::from_secs(2)));
        assert!(
            wait_until(
                || controller.status().is_some_and(|s| s.last_error.as_ref().is_some_and(|f| f.kind == FailureKind::Timeout)),
                Duration::from_secs(2)
            ),
            "handshake timeout is recorded as a failure before the retry"
        );
        assert_eq!(controller.status().unwrap().activity, ActivityPhase::None);
        assert!(log.0.lock().unwrap().activities.is_empty(), "no activity is sent before READY");
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(3)), "retries until handshake succeeds");
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Acked), Duration::from_secs(2)));
        {
            let state = log.0.lock().unwrap();
            assert_eq!(state.connects.len(), 3, "two handshake timeouts then success");
            assert_eq!(state.activities.len(), 1);
            assert_activity_commands(&state.activities, PID, START);
        }
        let status = controller.status().unwrap();
        assert_eq!(status.last_error, None);
        assert_eq!(status.send_attempts, 1);
        assert!(controller.stop(true));
        assert_eq!(log.0.lock().unwrap().clears, 1);
    }

    #[test]
    fn activity_timeout_is_pending_and_retries_same_start_until_acked() {
        let log: FakeShared = Arc::new((
            Mutex::new(FakeLog {
                send_behaviors: VecDeque::from([FakeSendBehavior::Pending, FakeSendBehavior::Pending, FakeSendBehavior::Ack]),
                ..FakeLog::default()
            }),
            Condvar::new(),
        ));
        let transport = Box::new(FakeTransport::new(&log)) as Box<dyn Transport>;
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, test_timing()).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Pending), Duration::from_secs(2)));
        assert!(wait_for(&log, |log| log.activities.len() == 2, Duration::from_secs(2)), "pending response retries");
        assert!(wait_for(&log, |log| log.activities.len() == 3, Duration::from_secs(2)), "second pending retries again");
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Acked), Duration::from_secs(2)));
        {
            let state = log.0.lock().unwrap();
            assert_eq!(state.connects.len(), 1, "pending retries reuse the same connection");
            assert_eq!(state.activities.len(), 3);
            assert_activity_commands(&state.activities, PID, START);
        }
        let status = controller.status().unwrap();
        assert_eq!(status.activity, ActivityPhase::Acked);
        assert_eq!(status.send_attempts, 3);
        assert_eq!(status.last_error, None);
        assert!(controller.stop(true));
        assert_eq!(log.0.lock().unwrap().clears, 1);
    }

    #[test]
    fn late_error_is_recorded_and_schedules_retry_then_ack_clears_it() {
        let timing = Timing {
            retry_initial: Duration::from_millis(100),
            retry_max: Duration::from_millis(200),
            poll_interval: Duration::from_millis(2),
            stop_timeout: Duration::from_millis(500),
        };
        let log: FakeShared = Arc::new((
            Mutex::new(FakeLog { send_behaviors: VecDeque::from([FakeSendBehavior::Pending]), ..FakeLog::default() }),
            Condvar::new(),
        ));
        let transport = Box::new(FakeTransport::new(&log)) as Box<dyn Transport>;
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, timing).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Pending), Duration::from_secs(2)));
        let first_nonce = {
            let state = log.0.lock().unwrap();
            assert_activity_command(&state.activities[0], PID, START)
        };
        // A late matching ERROR arrives after the bounded send wait already returned Pending.
        push_server_frame(
            &log,
            format!(
                r#"{{"cmd":"SET_ACTIVITY","nonce":"{first_nonce}","evt":"ERROR","data":{{"code":4000,"message":"late rejection for 1234567890123456789 SECRET_REMOTE_TEXT"}}}}"#
            ),
        );
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Rejected), Duration::from_secs(2)));
        let status = controller.status().unwrap();
        let failure = status.last_error.as_ref().expect("late matching ERROR recorded");
        assert_eq!(failure.kind, FailureKind::Rejected);
        assert_eq!(failure.stage, FailureStage::Activity);
        assert_eq!(failure.code, Some(4000));
        let rendered = format!("{failure}");
        assert_eq!(rendered, "rejected stage=activity code=4000");
        for leaked in ["1234567890123456789", "SECRET_REMOTE_TEXT", &first_nonce, "SET_ACTIVITY"] {
            assert!(!rendered.contains(leaked), "diagnostic leaked {leaked}: {rendered}");
            assert!(!format!("{failure:?}").contains(leaked), "debug leaked {leaked}: {failure:?}");
        }
        {
            let state = log.0.lock().unwrap();
            assert_eq!(state.activities.len(), 1, "no immediate send while backoff wait is pending");
            assert_eq!(state.connects.len(), 1, "late ERROR does not drop the connection");
        }
        // Next scheduled attempt gets a fresh nonce and is ACKed; the error record clears and the
        // original elapsed start is unchanged.
        assert!(wait_for(&log, |log| log.activities.len() == 2, Duration::from_secs(3)), "retry after late ERROR");
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Acked), Duration::from_secs(2)));
        let status = controller.status().unwrap();
        assert_eq!(status.last_error, None);
        assert_eq!(status.send_attempts, 2);
        {
            let state = log.0.lock().unwrap();
            assert_eq!(state.connects.len(), 1);
            let nonces = assert_activity_commands(&state.activities, PID, START);
            assert_eq!(nonces.len(), 2);
            assert_ne!(nonces[0], nonces[1], "retry after late ERROR uses a new nonce");
        }
        assert!(controller.stop(true));
        assert_eq!(log.0.lock().unwrap().clears, 1);
    }

    #[test]
    fn late_ack_after_timeout_acknowledges_without_extra_send() {
        let timing = Timing {
            retry_initial: Duration::from_millis(80),
            retry_max: Duration::from_millis(160),
            poll_interval: Duration::from_millis(2),
            stop_timeout: Duration::from_millis(500),
        };
        let log: FakeShared = Arc::new((
            Mutex::new(FakeLog { send_behaviors: VecDeque::from([FakeSendBehavior::Pending]), ..FakeLog::default() }),
            Condvar::new(),
        ));
        let transport = Box::new(FakeTransport::new(&log)) as Box<dyn Transport>;
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, timing).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Pending), Duration::from_secs(2)));
        let nonce = {
            let state = log.0.lock().unwrap();
            assert_activity_command(&state.activities[0], PID, START)
        };
        push_server_frame(&log, format!(r#"{{"cmd":"SET_ACTIVITY","nonce":"{nonce}","evt":null}}"#));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Acked), Duration::from_secs(2)));
        assert_eq!(controller.status().unwrap().last_error, None);
        // Wait past the originally scheduled retry: the late matching ACK cancelled it.
        std::thread::sleep(Duration::from_millis(130));
        {
            let state = log.0.lock().unwrap();
            assert_eq!(state.activities.len(), 1, "late matching ACK prevents the pending retry");
            assert_eq!(state.connects.len(), 1);
        }
        assert_eq!(controller.status().unwrap().send_attempts, 1);
        assert!(controller.stop(true));
        assert_eq!(log.0.lock().unwrap().clears, 1);
    }

    #[test]
    fn poll_protocol_failure_is_recorded_then_reconnects_with_same_start() {
        let timing = Timing {
            retry_initial: Duration::from_millis(80),
            retry_max: Duration::from_millis(160),
            poll_interval: Duration::from_millis(80),
            stop_timeout: Duration::from_millis(500),
        };
        let log: FakeShared = Arc::new((Mutex::new(FakeLog::default()), Condvar::new()));
        let transport = Box::new(FakeTransport::new(&log)) as Box<dyn Transport>;
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, timing).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        // The worker is now in its poll-interval wait; arm a protocol failure for the next poll.
        {
            let mut state = log.0.lock().unwrap();
            state.poll_failures_left = 1;
            state.poll_error_kind = Some(io::ErrorKind::InvalidData);
        }
        assert!(
            wait_until(
                || controller.status().is_some_and(|s| !s.connected && s.last_error.as_ref().is_some_and(|f| f.kind == FailureKind::Protocol)),
                Duration::from_secs(2)
            ),
            "malformed poll frame recorded as protocol failure"
        );
        assert!(wait_for(&log, |log| log.activities.len() == 2, Duration::from_secs(2)), "reconnects after protocol failure");
        assert!(wait_until(|| controller.status().is_some_and(|s| s.connected && s.activity == ActivityPhase::Acked), Duration::from_secs(2)));
        {
            let state = log.0.lock().unwrap();
            assert!(state.connects.len() >= 2, "reconnected after protocol error");
            let nonces = assert_activity_commands(&state.activities, PID, START);
            assert!(nonces.len() >= 2);
            let unique: std::collections::BTreeSet<&String> = nonces.iter().collect();
            assert_eq!(unique.len(), nonces.len(), "reconnect retry uses a fresh nonce: {nonces:?}");
        }
        assert_eq!(controller.status().unwrap().last_error, None);
        assert!(controller.stop(true));
        assert_eq!(log.0.lock().unwrap().clears, 1);
    }

    #[test]
    fn clean_stop_clears_once_for_pending_and_rejected_but_not_unclean() {
        // Pending activity: clean stop still sends exactly one clear.
        let log: FakeShared = Arc::new((
            Mutex::new(FakeLog { send_behaviors: VecDeque::from([FakeSendBehavior::Pending, FakeSendBehavior::Pending]), ..FakeLog::default() }),
            Condvar::new(),
        ));
        let transport = Box::new(FakeTransport::new(&log)) as Box<dyn Transport>;
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, test_timing()).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Pending), Duration::from_secs(2)));
        assert!(controller.stop(true));
        assert_eq!(log.0.lock().unwrap().clears, 1);
        assert!(!controller.stop(true));
        assert_eq!(log.0.lock().unwrap().clears, 1, "repeated stop never double-clears");

        // Immediately rejected activity: clean stop still clears once.
        let log: FakeShared = Arc::new((
            Mutex::new(FakeLog {
                send_behaviors: VecDeque::from([FakeSendBehavior::Rejected(RemoteError {
                    code: Some(4000),
                    message: Some("bad activity".into()),
                    cmd: Some("SET_ACTIVITY".into()),
                    nonce: None,
                })]),
                ..FakeLog::default()
            }),
            Condvar::new(),
        ));
        let transport = Box::new(FakeTransport::new(&log)) as Box<dyn Transport>;
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, test_timing()).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Rejected), Duration::from_secs(2)));
        let failure = controller.status().unwrap().last_error.expect("rejected failure recorded");
        assert_eq!(failure.kind, FailureKind::Rejected);
        assert_eq!(failure.stage, FailureStage::Activity);
        assert_eq!(failure.code, Some(4000));
        assert_eq!(format!("{failure}"), "rejected stage=activity code=4000");
        assert!(!format!("{failure}").contains("bad activity"));
        assert_activity_command(&log.0.lock().unwrap().activities[0], PID, START);
        assert!(controller.stop(true));
        assert_eq!(log.0.lock().unwrap().clears, 1);

        // Unclean stop never clears.
        let (log, transport) = new_fake();
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, test_timing()).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(controller.stop(false));
        assert_eq!(log.0.lock().unwrap().clears, 0, "unclean exit must not send clear");
    }

    #[test]
    fn clear_failure_on_stop_is_nonfatal_and_single_attempt() {
        let (log, transport) = new_fake();
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, test_timing()).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        log.0.lock().unwrap().clear_failures_left = 1;
        let started = Instant::now();
        assert!(controller.stop(true));
        assert!(started.elapsed() < Duration::from_secs(1));
        let state = log.0.lock().unwrap();
        assert_eq!(state.clears, 1, "clear is attempted once on clean stop, even if the write fails");
        assert!(state.closes >= 1);
        assert!(!state.online);
    }

    #[test]
    fn pending_retries_back_off_instead_of_busy_looping() {
        let log: FakeShared = Arc::new((
            Mutex::new(FakeLog {
                send_behaviors: std::iter::repeat_n(FakeSendBehavior::Pending, 10_000).collect(),
                ..FakeLog::default()
            }),
            Condvar::new(),
        ));
        let transport = Box::new(FakeTransport::new(&log)) as Box<dyn Transport>;
        let timing = Timing {
            retry_initial: Duration::from_millis(5),
            retry_max: Duration::from_millis(20),
            poll_interval: Duration::from_millis(1),
            stop_timeout: Duration::from_millis(500),
        };
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport, START, PID, timing).unwrap(), LaunchOutcome::Started);
        std::thread::sleep(Duration::from_millis(110));
        let attempts = {
            let state = log.0.lock().unwrap();
            let nonces = assert_activity_commands(&state.activities, PID, START);
            assert_eq!(nonces.len(), state.activities.len());
            state.activities.len()
        };
        assert!(attempts >= 2, "pending activity is retried: {attempts}");
        assert!(attempts < 38, "exponential backoff avoids a busy loop: {attempts}");
        assert!(controller.stop(true));
        assert_eq!(log.0.lock().unwrap().clears, 1);
    }

    #[test]
    fn blocked_transport_stop_is_bounded_and_worker_exits_when_released() {
        let mut fixture = BlockingFixture::new();
        let transport = fixture.take_transport();
        let timing = Timing {
            retry_initial: Duration::from_millis(10),
            retry_max: Duration::from_millis(20),
            poll_interval: Duration::from_millis(2),
            stop_timeout: Duration::from_millis(30),
        };
        let mut controller = PresenceController::new();
        assert_eq!(
            controller.start(ready_gate(TEST_ID), move || Box::new(transport) as Box<dyn Transport>, START, PID, timing).unwrap(),
            LaunchOutcome::Started
        );
        assert!(fixture.entered.recv_timeout(Duration::from_secs(1)).is_ok(), "worker entered blocked connect");
        let started = Instant::now();
        assert!(controller.stop(true), "session exists and stop is requested");
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_millis(400), "stop returns within its bounded timeout, not the blocked call: {elapsed:?}");
        assert_eq!(fixture.clears.load(Ordering::SeqCst), 0, "no activity was ever shown; no clear");
        assert!(controller.has_retired(), "timed-out stop keeps the worker tracked until exit");
        // Release the blocked transport call: the worker observes the already-set stop flag and exits.
        fixture.release();
        assert!(fixture.dropped.recv_timeout(Duration::from_secs(1)).is_ok(), "worker exits and drops the transport once released");
        assert_eq!(fixture.clears.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn controller_re_enable_after_stop_creates_fresh_worker_transport_and_timestamp() {
        let (log1, transport1) = new_fake();
        let (log2, transport2) = new_fake();
        let mut controller = PresenceController::new();
        let factory_calls = Arc::new(AtomicUsize::new(0));
        let calls1 = Arc::clone(&factory_calls);
        assert_eq!(
            controller
                .start(
                    ready_gate(TEST_ID),
                    move || {
                        calls1.fetch_add(1, Ordering::SeqCst);
                        transport1
                    },
                    START,
                    PID,
                    test_timing(),
                )
                .unwrap(),
            LaunchOutcome::Started
        );
        assert_eq!(factory_calls.load(Ordering::SeqCst), 1);
        assert!(wait_for(&log1, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Acked), Duration::from_secs(2)));
        // Repeated start while active: no second worker/transport.
        assert_eq!(
            controller
                .start(
                    ready_gate(TEST_ID),
                    || -> Box<dyn Transport> { panic!("active controller must not build another transport") },
                    START + 1,
                    PID,
                    test_timing(),
                )
                .unwrap(),
            LaunchOutcome::AlreadyStarted
        );
        assert_eq!(factory_calls.load(Ordering::SeqCst), 1);
        assert!(controller.stop(true));
        assert!(!controller.is_active());
        assert!(!controller.has_retired());
        assert_eq!(log1.0.lock().unwrap().clears, 1);
        assert!(!controller.stop(true), "repeated stop is idempotent");
        assert_eq!(log1.0.lock().unwrap().clears, 1);

        // Re-enable after stop: fresh transport, fresh worker/status, fresh session timestamp.
        let fresh_start = START + 777;
        let calls2 = Arc::clone(&factory_calls);
        assert_eq!(
            controller
                .start(
                    ready_gate(TEST_ID),
                    move || {
                        calls2.fetch_add(1, Ordering::SeqCst);
                        transport2
                    },
                    fresh_start,
                    PID + 1,
                    test_timing(),
                )
                .unwrap(),
            LaunchOutcome::Started
        );
        assert_eq!(factory_calls.load(Ordering::SeqCst), 2, "a new transport is built for the re-enabled session");
        assert!(controller.is_active());
        assert!(wait_for(&log2, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Acked), Duration::from_secs(2)));
        {
            let first = log1.0.lock().unwrap();
            assert_eq!(first.activities.len(), 1, "stopped session gets no stale retries");
            assert_activity_commands(&first.activities, PID, START);
            assert_eq!(first.clears, 1);
            assert_eq!(first.connects, vec![TEST_ID.to_owned()]);
            let second = log2.0.lock().unwrap();
            assert_eq!(second.connects, vec![TEST_ID.to_owned()], "new worker/transport connects fresh");
            assert_eq!(second.activities.len(), 1);
            assert_activity_commands(&second.activities, PID + 1, fresh_start);
            assert_eq!(second.clears, 0);
        }
        let status = controller.status().unwrap();
        assert_eq!(status.activity, ActivityPhase::Acked);
        assert_eq!(status.last_error, None);
        assert_eq!(status.send_attempts, 1, "status is fresh, not carried over");
        assert_eq!(status.connect_attempts, 1);
        assert!(controller.stop(true));
        assert_eq!(log2.0.lock().unwrap().clears, 1);
        assert_eq!(log1.0.lock().unwrap().clears, 1);
    }

    #[test]
    fn opt_out_is_idempotent_and_controller_can_re_enable() {
        let (log1, transport1) = new_fake();
        let (log2, transport2) = new_fake();
        let mut controller = PresenceController::new();
        assert!(!controller.opt_out(), "opt-out before start is a harmless no-op");
        assert!(!controller.has_retired());
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport1, START, PID, test_timing()).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log1, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Acked), Duration::from_secs(2)));

        assert!(controller.opt_out(), "opt-out stops and clears the live session");
        assert!(!controller.is_active());
        assert!(!controller.has_retired());
        assert_eq!(log1.0.lock().unwrap().clears, 1, "opt-out clears exactly once");
        assert!(!controller.opt_out(), "repeated opt-out is idempotent");
        assert_eq!(log1.0.lock().unwrap().clears, 1, "no double clear on repeated opt-out");

        // opt_out is not terminal: a later start re-reads nothing here (gate passed explicitly)
        // and creates a fresh worker/transport/session timestamp.
        let fresh_start = START + 60;
        assert_eq!(
            controller.start(ready_gate(TEST_ID), move || transport2, fresh_start, PID, test_timing()).unwrap(),
            LaunchOutcome::Started
        );
        assert!(wait_for(&log2, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Acked), Duration::from_secs(2)));
        {
            let state = log2.0.lock().unwrap();
            assert_eq!(state.activities.len(), 1);
            assert_activity_commands(&state.activities, PID, fresh_start);
        }
        assert_eq!(log1.0.lock().unwrap().clears, 1);
        assert!(controller.opt_out());
        assert_eq!(log2.0.lock().unwrap().clears, 1);
        assert_eq!(log1.0.lock().unwrap().clears, 1);
        assert!(!controller.has_retired());
    }

    #[test]
    fn pending_retry_state_is_cleared_on_stop_and_re_enable_starts_fresh() {
        let timing = Timing {
            retry_initial: Duration::from_millis(40),
            retry_max: Duration::from_millis(80),
            poll_interval: Duration::from_millis(2),
            stop_timeout: Duration::from_millis(500),
        };
        let log1: FakeShared = Arc::new((
            Mutex::new(FakeLog { send_behaviors: VecDeque::from([FakeSendBehavior::Pending]), ..FakeLog::default() }),
            Condvar::new(),
        ));
        let transport1 = Box::new(FakeTransport::new(&log1)) as Box<dyn Transport>;
        let mut controller = PresenceController::new();
        assert_eq!(controller.start(ready_gate(TEST_ID), move || transport1, START, PID, timing).unwrap(), LaunchOutcome::Started);
        assert!(wait_for(&log1, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Pending), Duration::from_secs(2)));
        assert!(controller.stop(true));
        assert_eq!(log1.0.lock().unwrap().clears, 1);
        assert!(!controller.has_retired());
        // Wait past the pending retry delay: the stopped worker must not send again.
        std::thread::sleep(Duration::from_millis(90));
        {
            let old = log1.0.lock().unwrap();
            assert_eq!(old.activities.len(), 1, "stale pending retry was discarded on stop");
            assert_eq!(old.clears, 1);
        }

        let (log2, transport2) = new_fake();
        let fresh_start = START + 111;
        assert_eq!(
            controller.start(ready_gate(TEST_ID), move || transport2, fresh_start, PID, test_timing()).unwrap(),
            LaunchOutcome::Started
        );
        assert!(wait_for(&log2, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Acked), Duration::from_secs(2)));
        let status = controller.status().unwrap();
        assert_eq!(status.activity, ActivityPhase::Acked);
        assert_eq!(status.last_error, None);
        assert_eq!(status.send_attempts, 1, "fresh session has no pending/retry counters");
        {
            let state = log2.0.lock().unwrap();
            assert_eq!(state.activities.len(), 1);
            assert_activity_commands(&state.activities, PID, fresh_start);
        }
        assert_eq!(log2.0.lock().unwrap().clears, 0);
        assert!(controller.stop(true));
        assert_eq!(log2.0.lock().unwrap().clears, 1);
    }

    #[test]
    fn busy_while_retired_then_re_enable_after_lingering_worker_exits() {
        let mut fixture = BlockingFixture::new();
        let transport = fixture.take_transport();
        let timing = Timing {
            retry_initial: Duration::from_millis(10),
            retry_max: Duration::from_millis(20),
            poll_interval: Duration::from_millis(2),
            stop_timeout: Duration::from_millis(30),
        };
        let mut controller = PresenceController::new();
        assert_eq!(
            controller.start(ready_gate(TEST_ID), move || Box::new(transport) as Box<dyn Transport>, START, PID, timing).unwrap(),
            LaunchOutcome::Started
        );
        assert!(fixture.entered.recv_timeout(Duration::from_secs(1)).is_ok(), "first worker entered blocked connect");
        let started = Instant::now();
        assert!(controller.stop(true));
        assert!(started.elapsed() < Duration::from_millis(400), "stop bounded while connect is blocked");
        assert!(!controller.is_active());
        assert!(controller.has_retired(), "timed-out worker remains tracked");
        assert_eq!(fixture.clears.load(Ordering::SeqCst), 0);

        // Re-enable while the old worker still lingers: Busy, no transport/factory, no second worker.
        let factory_calls = Arc::new(AtomicUsize::new(0));
        let calls = Arc::clone(&factory_calls);
        let outcome = controller
            .start(
                ready_gate(TEST_ID),
                move || -> Box<dyn Transport> {
                    calls.fetch_add(1, Ordering::SeqCst);
                    panic!("must not construct a transport while the retired worker is alive")
                },
                START + 5,
                PID,
                timing,
            )
            .unwrap();
        assert_eq!(outcome, LaunchOutcome::Busy);
        assert_eq!(factory_calls.load(Ordering::SeqCst), 0, "no duplicate worker/transport while retired");
        assert!(!controller.is_active());
        assert!(controller.has_retired());
        assert!(!controller.stop(true), "nothing active to stop while busy/retired");
        assert!(controller.has_retired());

        // Release the old blocked worker; once it exits, re-enable succeeds with a fresh transport/timestamp.
        fixture.release();
        assert!(fixture.dropped.recv_timeout(Duration::from_secs(1)).is_ok(), "retired worker exited and dropped its transport");
        let (log2, transport2) = new_fake();
        let fresh_start = START + 9;
        let calls2 = Arc::clone(&factory_calls);
        let outcome = controller
            .start(
                ready_gate(TEST_ID),
                move || {
                    calls2.fetch_add(1, Ordering::SeqCst);
                    transport2
                },
                fresh_start,
                PID,
                timing,
            )
            .unwrap();
        assert_eq!(outcome, LaunchOutcome::Started);
        assert_eq!(factory_calls.load(Ordering::SeqCst), 1);
        assert!(!controller.has_retired(), "retired worker reaped/joined before the fresh worker started");
        assert!(wait_for(&log2, |log| log.activities.len() == 1, Duration::from_secs(2)));
        assert!(wait_until(|| controller.status().is_some_and(|s| s.activity == ActivityPhase::Acked), Duration::from_secs(2)));
        {
            let state = log2.0.lock().unwrap();
            assert_eq!(state.activities.len(), 1);
            assert_activity_commands(&state.activities, PID, fresh_start);
        }
        assert_eq!(fixture.clears.load(Ordering::SeqCst), 0);
        assert!(controller.stop(true));
        assert_eq!(log2.0.lock().unwrap().clears, 1);
    }
}
