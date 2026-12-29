//! Discord Rich Presence core for Indica Native (in-process, opt-in, off by default).
//!
//! # Privacy and app-ID gate
//!
//! Presence is disabled unless the player explicitly opts in **and** supplies a valid app ID.
//! There is no compiled-in app ID: the launcher-era official app ID was documented as a
//! title-branded application (see the A3 handoff's provenance finding), which conflicts with
//! the neutral-naming rule, and no Indica-owned Discord application ID has been verified
//! offline. `BUILT_IN_APP_ID` therefore stays `None`; presence is dormant until a verified
//! Indica-owned ID is approved or the player configures a valid custom application ID.
//!
//! Nothing is sent unless both are present. The only payload is the neutral minimal activity
//! `{"details":"In game","timestamps":{"start":<unix-seconds>}}` (no game title, character,
//! account, assets, state or other private data). The start timestamp is captured once when
//! the session starts and reused across reconnects/refreshes.
//!
//! # Configuration (read-only for this module; no files are written)
//!
//! Beside `settings.ini` (the existing Native menu preferences file):
//! - `menu_style.ini`: `discord_presence = on` (or `1`, `true`, `yes`; off by default)
//! - `menu_style.ini`: `discord_app_id = <17-20 ASCII digits, no leading zero>`
//!
//! Environment overrides (win over the file):
//! - `INDICA_DISCORD_PRESENCE` (`on`/`off`, `1`/`0`, `true`/`false`, `yes`/`no`)
//! - `INDICA_DISCORD_APP_ID` (a valid 17-20 digit ID; an invalid non-empty value keeps
//!   presence dormant instead of falling back to a file ID)
//!
//! Invalid values never enable presence. An explicit opt-in with a missing/invalid app ID
//! stays dormant and logs one non-fatal warning; a disabled/unopted configuration creates
//! no worker thread and makes no transport call.
//!
//! # Transport and lifecycle
//!
//! [`Transport`] isolates the IPC boundary. Production uses [`NamedPipeTransport`] (the local
//! Discord `discord-ipc-0..9` named pipes, handshake op 0, `SET_ACTIVITY` op 1, clear op 2).
//! All tests use a fake transport; no live pipe or network is touched in tests. Only a
//! single in-process worker thread is spawned, only after valid opt-in; it warns once when
//! Discord is unavailable, backs off with bounded retries, and stops/clears with bounded
//! waits. `crate::start` starts it at game-session start; `crate::system::ending` clears it
//! on a clean exit/session ending. [`opt_out`] clears and stops it for a future runtime
//! toggle (F10 UI/localization are a follow-up slice).

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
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
/// No verified Indica-owned (or otherwise neutral) Discord app ID is built in.
pub const BUILT_IN_APP_ID: Option<&str> = None;
/// Default Windows named-pipe prefix for Discord local IPC (`discord-ipc-N`, N = 0..9).
pub const PIPE_PREFIX: &str = r"\\.\pipe\discord-ipc-";

const PIPE_INSTANCES: u8 = 10;
const MAX_FRAME_BYTES: usize = 64 * 1024;
const HANDSHAKE_WAIT: Duration = Duration::from_millis(500);
const RESPONSE_WAIT: Duration = Duration::from_millis(120);
const CONFIG_READ_LIMIT: u64 = 64 * 1024;

/// A validated, explicitly configured app ID (never logged).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresenceConfig {
    pub app_id: String,
}

/// Why an explicit opt-in is dormant (no thread, no transport call).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DormantReason {
    InvalidOptIn,
    MissingAppId,
    InvalidAppId,
}

/// Result of resolving the read-only configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresenceGate {
    /// Default/unopted or explicitly off: no thread, no transport, no activity.
    Disabled,
    /// Opted in but unusable configuration: no thread, no transport, no activity.
    Dormant(DormantReason),
    /// Explicit opt-in plus a valid configured app ID.
    Ready(PresenceConfig),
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

/// Pure configuration resolution (no I/O, no environment mutation).
pub fn resolve_gate(settings_text: Option<&str>, env: &impl Fn(&str) -> Option<String>) -> PresenceGate {
    let file_value = |key: &str| settings_text.and_then(|text| setting_from_text(text, key));
    let opt_text = env_text(env, OPT_IN_ENV).or_else(|| file_value(OPT_IN_KEY).map(|value| value.trim().to_owned()).filter(|value| !value.is_empty()));
    let Some(opt_text) = opt_text else { return PresenceGate::Disabled };
    match parse_opt_in(&opt_text) {
        Some(false) => return PresenceGate::Disabled,
        Some(true) => {}
        None => return PresenceGate::Dormant(DormantReason::InvalidOptIn),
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

/// The complete op-1 `SET_ACTIVITY` body, with deterministic key order and no nonce.
pub fn set_activity_json(pid: u32, start_unix: u64) -> String {
    let activity = in_game_activity_json(start_unix);
    format!("{{\"cmd\":\"SET_ACTIVITY\",\"args\":{{\"pid\":{pid},\"activity\":{activity}}}}}")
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

fn frame_is_ready(body: &str) -> bool {
    body.contains("\"evt\"") && body.contains("\"READY\"")
}

fn frame_is_error(body: &str) -> bool {
    body.contains("\"evt\"") && body.contains("\"ERROR\"")
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

// ---- Transport boundary ------------------------------------------------------------------------------------

/// The local IPC boundary. Implementations must never be constructed for disabled/dormant
/// configuration; production uses [`NamedPipeTransport`], tests use a fake.
pub trait Transport: Send + 'static {
    /// Connect and complete the op-0 handshake with `app_id`; returns only after READY.
    fn connect(&mut self, app_id: &str) -> io::Result<()>;
    /// Send the complete op-1 `SET_ACTIVITY` JSON body built from the session's fixed start.
    fn send_activity(&mut self, activity_command_json: &str) -> io::Result<()>;
    /// Send the op-2 clear frame (`{}`); used on clean exit and opt-out.
    fn clear(&mut self) -> io::Result<()>;
    /// Non-blocking health check; false makes the worker reconnect with the same start.
    fn is_connected(&mut self) -> bool;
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
        if available == 0 {
            return Ok(0);
        }
        let want = (available as usize).min(4096);
        let mut bytes = [0u8; 4096];
        let read = self.file.read(&mut bytes[..want])?;
        if read == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "Discord IPC pipe closed"));
        }
        self.buffer.extend_from_slice(&bytes[..read]);
        if self.buffer.len() > MAX_FRAME_BYTES + 8 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Discord IPC response too long"));
        }
        Ok(read)
    }

    fn next_frame(&mut self) -> io::Result<Option<(u32, String)>> {
        take_frame(&mut self.buffer)
    }

    fn wait_for_ready(&mut self) -> io::Result<()> {
        let deadline = Instant::now() + HANDSHAKE_WAIT;
        loop {
            while let Some((_opcode, body)) = self.next_frame()? {
                if frame_is_ready(&body) {
                    return Ok(());
                }
                if frame_is_error(&body) {
                    return Err(io::Error::other("Discord rejected the presence handshake"));
                }
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "Discord presence handshake timed out"));
            }
            if self.pump()? == 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn await_response(&mut self) -> io::Result<()> {
        let deadline = Instant::now() + RESPONSE_WAIT;
        loop {
            while let Some((_opcode, body)) = self.next_frame()? {
                if frame_is_error(&body) {
                    return Err(io::Error::other("Discord rejected the presence activity"));
                }
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Ok(());
            }
            if self.pump()? == 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

/// Production transport: local Discord named pipes (`\\.\pipe\discord-ipc-0` .. `-9`).
/// Constructing it does no I/O; all calls happen on the single presence worker thread.
pub struct NamedPipeTransport {
    prefix: String,
    pipe: Option<DiscordPipe>,
}

impl NamedPipeTransport {
    pub fn new() -> Self {
        Self { prefix: PIPE_PREFIX.to_owned(), pipe: None }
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
        pipe.wait_for_ready()?;
        self.pipe = Some(pipe);
        Ok(())
    }

    fn send_activity(&mut self, activity_command_json: &str) -> io::Result<()> {
        let Some(pipe) = self.pipe.as_mut() else {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "Discord IPC is not connected"));
        };
        pipe.write_frame(1, activity_command_json)?;
        pipe.await_response()
    }

    fn clear(&mut self) -> io::Result<()> {
        let Some(pipe) = self.pipe.as_mut() else { return Ok(()) };
        pipe.write_frame(2, "{}")
    }

    fn is_connected(&mut self) -> bool {
        let Some(pipe) = self.pipe.as_mut() else { return false };
        if pipe.pump().is_err() {
            return false;
        }
        loop {
            match pipe.next_frame() {
                Ok(Some(_)) => {}
                Ok(None) => return true,
                Err(_) => return false,
            }
        }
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
    health_check: Duration,
    stop_timeout: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            retry_initial: Duration::from_secs(2),
            retry_max: Duration::from_secs(30),
            health_check: Duration::from_secs(15),
            stop_timeout: Duration::from_millis(600),
        }
    }
}

struct Shared {
    /// `None`: keep running. `Some(clear)`: stop, sending the op-2 clear when connected if true.
    stop: Mutex<Option<bool>>,
    wake: Condvar,
}

impl Shared {
    fn stop_requested(&self) -> Option<bool> {
        *self.stop.lock().unwrap_or_else(PoisonError::into_inner)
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

fn run_worker(
    mut transport: Box<dyn Transport>,
    config: PresenceConfig,
    shared: Arc<Shared>,
    started_unix: u64,
    pid: u32,
    timing: Timing,
    done: mpsc::Sender<()>,
) {
    // Built once: reconnects and health refreshes never reset the elapsed timer.
    let command = set_activity_json(pid, started_unix);
    let mut connected = false;
    let mut next_attempt = Instant::now();
    let mut backoff = timing.retry_initial;
    let mut warned = false;
    let mut announced = false;
    loop {
        if let Some(clear) = shared.stop_requested() {
            if clear && connected {
                if let Err(error) = transport.clear() {
                    tracing::debug!("discord presence: clear on stop failed: {error}");
                }
            }
            transport.close();
            let _ = done.send(());
            return;
        }
        if connected {
            if transport.is_connected() {
                wait_for_wake(&shared, timing.health_check);
                continue;
            }
            transport.close();
            connected = false;
            next_attempt = Instant::now() + backoff;
            backoff = backoff.saturating_mul(2).min(timing.retry_max);
            continue;
        }
        let now = Instant::now();
        if now < next_attempt {
            wait_for_wake(&shared, next_attempt - now);
            continue;
        }
        if let Err(error) = transport.connect(&config.app_id) {
            transport.close();
            if !warned {
                warned = true;
                tracing::warn!("discord presence: Discord is not available; the game continues without presence");
                tracing::debug!("discord presence: connection failed: {error}");
            } else {
                tracing::debug!("discord presence: connection retry failed: {error}");
            }
            next_attempt = Instant::now() + backoff;
            backoff = backoff.saturating_mul(2).min(timing.retry_max);
            continue;
        }
        if shared.stop_requested().is_some() {
            transport.close();
            let _ = done.send(());
            return;
        }
        if let Err(error) = transport.send_activity(&command) {
            transport.close();
            if !warned {
                warned = true;
                tracing::warn!("discord presence: Discord is not available; the game continues without presence");
                tracing::debug!("discord presence: activity could not be sent: {error}");
            } else {
                tracing::debug!("discord presence: activity retry failed: {error}");
            }
            next_attempt = Instant::now() + backoff;
            backoff = backoff.saturating_mul(2).min(timing.retry_max);
            continue;
        }
        connected = true;
        backoff = timing.retry_initial;
        if !announced {
            announced = true;
            tracing::info!("discord presence: In game is shown");
        }
        wait_for_wake(&shared, timing.health_check);
    }
}

/// One running worker. Stopping is idempotent and bounded: the caller waits at most
/// `timing.stop_timeout` for the worker acknowledgement and never blocks unboundedly.
struct PresenceSession {
    shared: Arc<Shared>,
    worker: Option<std::thread::JoinHandle<()>>,
    done: Option<mpsc::Receiver<()>>,
    timing: Timing,
    stopped: bool,
}

impl PresenceSession {
    fn spawn(config: PresenceConfig, transport: Box<dyn Transport>, started_unix: u64, pid: u32, timing: Timing) -> io::Result<Self> {
        let shared = Arc::new(Shared { stop: Mutex::new(None), wake: Condvar::new() });
        let (done_tx, done_rx) = mpsc::channel();
        let worker_shared = Arc::clone(&shared);
        let handle = std::thread::Builder::new().name("indica-discord-presence".to_owned()).spawn(move || {
            run_worker(transport, config, worker_shared, started_unix, pid, timing, done_tx);
        })?;
        Ok(Self { shared, worker: Some(handle), done: Some(done_rx), timing, stopped: false })
    }

    fn stop(&mut self, clear: bool) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        {
            let mut stop = self.shared.stop.lock().unwrap_or_else(PoisonError::into_inner);
            let clear = clear || stop.unwrap_or(false);
            *stop = Some(clear);
            self.shared.wake.notify_all();
        }
        let finished = match self.done.take() {
            Some(done) => match done.recv_timeout(self.timing.stop_timeout) {
                Ok(()) | Err(RecvTimeoutError::Disconnected) => true,
                Err(RecvTimeoutError::Timeout) => false,
            },
            None => true,
        };
        if finished {
            if let Some(handle) = self.worker.take() {
                let _ = handle.join();
            }
        } else {
            // Bounded exit: never wait indefinitely on a stalled local pipe; process exit ends it.
            self.worker.take();
        }
    }
}

impl Drop for PresenceSession {
    fn drop(&mut self) {
        self.stop(false);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaunchOutcome {
    Disabled,
    Dormant(DormantReason),
    Started,
    AlreadyStarted,
}

/// Owns at most one presence session. `start` is idempotent; disabled/dormant gates never
/// call `make_transport`, so zero transport or thread work happens for them.
#[derive(Default)]
struct PresenceController {
    started: bool,
    session: Option<PresenceSession>,
}

impl PresenceController {
    fn new() -> Self {
        Self::default()
    }

    fn is_started(&self) -> bool {
        self.started
    }

    #[cfg(test)]
    fn is_active(&self) -> bool {
        self.session.is_some()
    }

    fn start(
        &mut self,
        gate: PresenceGate,
        make_transport: impl FnOnce() -> Box<dyn Transport>,
        started_unix: u64,
        pid: u32,
        timing: Timing,
    ) -> io::Result<LaunchOutcome> {
        if self.started {
            return Ok(LaunchOutcome::AlreadyStarted);
        }
        self.started = true;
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
                    Err(error) => {
                        self.started = false;
                        Err(error)
                    }
                }
            }
        }
    }

    /// Stops and clears the session, if any. Returns whether a session was stopped.
    fn stop(&mut self, clear: bool) -> bool {
        let Some(mut session) = self.session.take() else { return false };
        session.stop(clear);
        true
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

/// Starts presence at game-session start. Reads the opt-in configuration once; disabled or
/// dormant configuration does nothing (except a single non-fatal warning for dormant).
/// Never blocks startup on Discord and never fails the game.
pub fn start(settings_path: &Path) {
    let lock = GLOBAL.get_or_init(|| Mutex::new(PresenceController::new()));
    let mut controller = lock.lock().unwrap_or_else(PoisonError::into_inner);
    if controller.is_started() {
        return;
    }
    let gate = resolve_gate_from_path(settings_path);
    let outcome = controller.start(gate, || Box::new(NamedPipeTransport::new()), unix_now(), std::process::id(), Timing::default());
    match outcome {
        Ok(LaunchOutcome::Disabled) => {}
        Ok(LaunchOutcome::Dormant(reason)) => warn_dormant(reason),
        Ok(LaunchOutcome::Started) => tracing::info!("discord presence: enabled (In game + elapsed time only)"),
        Ok(LaunchOutcome::AlreadyStarted) => {}
        Err(error) => tracing::warn!("discord presence: not started ({error}); the game continues"),
    }
}

/// Called at session ending. Clean exits clear the activity; unclean exits stop without
/// waiting beyond the bounded shutdown timeout.
pub fn session_ending(clean: bool) {
    let Some(lock) = GLOBAL.get() else { return };
    let stopped = lock.lock().unwrap_or_else(PoisonError::into_inner).stop(clean);
    if stopped {
        tracing::info!("discord presence: stopped ({} exit)", if clean { "clean" } else { "unclean" });
    }
}

/// Clears and stops presence on an explicit opt-out (future F10 toggle hook). Idempotent.
pub fn opt_out() {
    let Some(lock) = GLOBAL.get() else { return };
    let stopped = lock.lock().unwrap_or_else(PoisonError::into_inner).stop(true);
    if stopped {
        tracing::info!("discord presence: cleared on opt-out");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
            health_check: Duration::from_millis(5),
            stop_timeout: Duration::from_millis(500),
        }
    }

    #[derive(Default)]
    struct FakeLog {
        connects: Vec<String>,
        activities: Vec<String>,
        clears: usize,
        closes: usize,
        online: bool,
        connect_failures_left: u32,
    }

    type FakeShared = Arc<(Mutex<FakeLog>, Condvar)>;

    struct FakeTransport {
        log: FakeShared,
    }

    impl FakeTransport {
        fn new(log: &FakeShared) -> Self {
            Self { log: Arc::clone(log) }
        }
    }

    impl Transport for FakeTransport {
        fn connect(&mut self, app_id: &str) -> io::Result<()> {
            let (lock, wake) = &*self.log;
            let mut log = lock.lock().unwrap();
            log.connects.push(app_id.to_owned());
            if log.connect_failures_left > 0 {
                log.connect_failures_left -= 1;
                wake.notify_all();
                return Err(io::Error::new(io::ErrorKind::NotFound, "Discord is not running"));
            }
            log.online = true;
            wake.notify_all();
            Ok(())
        }

        fn send_activity(&mut self, activity_command_json: &str) -> io::Result<()> {
            let (lock, wake) = &*self.log;
            let mut log = lock.lock().unwrap();
            if !log.online {
                wake.notify_all();
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe is closed"));
            }
            log.activities.push(activity_command_json.to_owned());
            wake.notify_all();
            Ok(())
        }

        fn clear(&mut self) -> io::Result<()> {
            let (lock, wake) = &*self.log;
            let mut log = lock.lock().unwrap();
            log.clears += 1;
            wake.notify_all();
            Ok(())
        }

        fn is_connected(&mut self) -> bool {
            self.log.0.lock().unwrap().online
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

    fn ready_gate(id: &str) -> PresenceGate {
        PresenceGate::Ready(PresenceConfig { app_id: id.to_owned() })
    }

    #[test]
    fn no_built_in_app_id_and_default_is_off() {
        assert_eq!(BUILT_IN_APP_ID, None, "no unverified or title-branded official app ID is baked in");
        assert_eq!(resolve_gate(None, &none_env), PresenceGate::Disabled);
        assert_eq!(resolve_gate(Some(""), &none_env), PresenceGate::Disabled);
        assert_eq!(resolve_gate(Some("# comment only\n"), &none_env), PresenceGate::Disabled);
        assert_eq!(resolve_gate(Some(&format!("discord_app_id = {TEST_ID}\n")), &none_env), PresenceGate::Disabled, "an app ID alone does not opt in");
        assert_eq!(resolve_gate(None, &env_of(&[(APP_ID_ENV, TEST_ID)])), PresenceGate::Disabled, "an app ID env alone does not opt in");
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
    fn gate_requires_opt_in_and_valid_app_id_with_env_precedence() {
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
            resolve_gate(Some(&format!("discord_presence = on\n")), &none_env),
            PresenceGate::Dormant(DormantReason::MissingAppId)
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
        let mut checked = None;
        for gate in [
            PresenceGate::Disabled,
            PresenceGate::Dormant(DormantReason::InvalidOptIn),
            PresenceGate::Dormant(DormantReason::MissingAppId),
            PresenceGate::Dormant(DormantReason::InvalidAppId),
        ] {
            let mut controller = PresenceController::new();
            let outcome = controller.start(gate.clone(), factory(Arc::clone(&count)), START, PID, test_timing()).unwrap();
            assert!(!matches!(outcome, LaunchOutcome::Started), "{gate:?}: {outcome:?}");
            assert!(!controller.is_active());
            assert!(controller.is_started());
            assert!(!controller.stop(true), "nothing to stop for {gate:?}");
            checked = Some(controller);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0, "the transport factory was never called");
        // A second start on an already-resolved controller is inert even with a Ready gate.
        let mut controller = checked.expect("one controller checked");
        let outcome = controller.start(ready_gate(TEST_ID), factory(Arc::clone(&count)), START, PID, test_timing()).unwrap();
        assert_eq!(outcome, LaunchOutcome::AlreadyStarted);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn payloads_are_minimal_neutral_and_deterministic() {
        assert_eq!(handshake_json("1234567890123456789"), r#"{"v":1,"client_id":"1234567890123456789"}"#);
        assert_eq!(in_game_activity_json(START), r#"{"details":"In game","timestamps":{"start":1767323045}}"#);
        let command = set_activity_json(PID, START);
        assert_eq!(
            command,
            r#"{"cmd":"SET_ACTIVITY","args":{"pid":4242,"activity":{"details":"In game","timestamps":{"start":1767323045}}}}"#
        );
        for absent in ["assets", "state", "buttons", "Grand Theft", "character", "account", "token", "secret"] {
            assert!(!command.to_ascii_lowercase().contains(&absent.to_ascii_lowercase()), "{absent}");
        }
        // Exact payload is stable across calls (no nonce, timestamps or map-order drift).
        assert_eq!(set_activity_json(PID, START), command);
        assert!(set_activity_json(PID, START + 1).contains("\"start\":1767323046"));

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
        assert!(frame_is_ready(r#"{"evt":"READY","data":{}}"#));
        assert!(!frame_is_ready(r#"{"evt":"ERROR"}"#));
        assert!(frame_is_error(r#"{"evt":"ERROR","data":{"message":"bad"}}"#));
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
    }

    #[test]
    fn named_pipe_paths_are_pure_and_constructing_transport_does_no_io() {
        for index in 0..10u8 {
            assert_eq!(pipe_path(PIPE_PREFIX, index), format!(r"\\.\pipe\discord-ipc-{index}"));
        }
        let transport = NamedPipeTransport::new();
        assert_eq!(transport.prefix, PIPE_PREFIX);
        assert!(transport.pipe.is_none());
        // No connect/send/clear is called here; tests never open a real pipe.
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
        {
            let state = log.0.lock().unwrap();
            assert_eq!(state.connects, vec![app_id.to_owned()]);
            assert_eq!(state.activities, vec![set_activity_json(PID, START)]);
            assert_eq!(state.clears, 0);
        }
        assert!(controller.stop(true), "the live session is stopped");
        assert!(!controller.is_active());
        {
            let state = log.0.lock().unwrap();
            assert_eq!(state.clears, 1, "clean stop sends exactly one clear");
            assert!(state.closes >= 1, "the transport is closed");
            assert!(!state.online);
        }
        assert!(!controller.stop(true), "a second stop is idempotent");
        assert_eq!(log.0.lock().unwrap().clears, 1);
        // Starting again on the same controller is idempotent: no second worker or transport.
        let outcome = controller
            .start(
                ready_gate(app_id),
                || -> Box<dyn Transport> { panic!("already-started controller must not build another transport") },
                START,
                PID,
                test_timing(),
            )
            .unwrap();
        assert_eq!(outcome, LaunchOutcome::AlreadyStarted);
        assert_eq!(once.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn reconnect_and_refresh_keep_the_original_elapsed_start() {
        let (log, transport) = new_fake();
        let mut controller = PresenceController::new();
        let outcome = controller.start(ready_gate(TEST_ID), move || transport, START, PID, test_timing()).unwrap();
        assert_eq!(outcome, LaunchOutcome::Started);
        assert!(wait_for(&log, |log| log.activities.len() == 1, Duration::from_secs(2)));
        let expected = set_activity_json(PID, START);
        // Simulate Discord closing the pipe: the worker detects it on the health check and reconnects.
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
            assert!(state.activities.iter().all(|activity| activity == &expected), "every refresh keeps the original start");
            assert_eq!(state.activities[0], state.activities[1]);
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
            assert_eq!(state.activities, vec![set_activity_json(PID, START)]);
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
    fn config_file_is_read_only_and_missing_file_is_off() {
        let folder = std::env::temp_dir().join(format!("indica-presence-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let settings = folder.join("settings.ini");
        let menu = folder.join("menu_style.ini");
        std::fs::write(&settings, "resolution = default\n").unwrap();
        let menu_text = format!("discord_presence = on\ndiscord_app_id = {TEST_ID}\n");
        std::fs::write(&menu, &menu_text).unwrap();
        assert_eq!(resolve_gate_from_path_with(&settings, &none_env), ready_gate(TEST_ID));
        assert_eq!(std::fs::read_to_string(&menu).unwrap(), menu_text, "configuration is never rewritten");
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "resolution = default\n");
        std::fs::remove_file(&menu).unwrap();
        assert_eq!(resolve_gate_from_path_with(&settings, &none_env), PresenceGate::Disabled);
        assert!(!menu.exists(), "resolution does not create menu_style.ini");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
