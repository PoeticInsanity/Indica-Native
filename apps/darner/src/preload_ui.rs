//! The window shown while a start makes what the game needs (`native::making`, `native::prepare`): what step it is at, how far, about how long it
//! still takes, and its buttons: play now, where the game can begin with what is made (the work stops, what it made is kept, and the rest goes on
//! later), and quit (nothing starts; the next start goes on from there).
//! A box, "Start the game when the preload is done", is checked by default (the window closes when the work ends and the game starts); unchecked, the
//! window stays at 100 % saying "Done" until Play now or Quit. The choice is kept for this run only.
//!
//! The work is a process of its own (`darner native-...`); this reads the [`step_line`]s it prints (they still go to the console too, when there is
//! one) and shows them as a bar.
//!
//! The window says what is done as well as how far: the time in the step, and a note when the count of pipelines has stood still for a minute (a large
//! pipeline, not a hang). The lines, printed and logged, are also written to `<root>\logs\indica-preload-<time>-<pid>.log`, which a player can
//! attach to a report. Older `darner-preload-*.log` files are left untouched.
//!
//! Drawn with GDI+ in the Indica Purple Haze design (`preload_draw.rs`): near-black ground, one
//! `#1A0E26` panel, the official Indica lockup, Archivo and IBM Plex faces, violet/orchid accents
//! and restrained leaf green. The window title and on-screen brand are `Indica` only (no edition,
//! milestone or product suffix); the current task is shown in the body. It needs no manifest and
//! no common controls. It follows Windows' light or dark app theme (`theme`): chosen when it
//! opens, changed live when the system changes it.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use darner_core::i18n::{format as tr_format, text as tr};
use crate::first_run::{FirstRunModel, PresetId};
use crate::preload_draw::{self, OptionsPart, Part, Scene, Script};

/// What the window's title bar says: `Indica` only. The work shown lives in the body.
pub(crate) fn window_title() -> String {
    "Indica".to_owned()
}

/// What the window says of the work it shows, and which of its controls that work has.
pub(crate) struct Look {
    pub(crate) title: &'static str,
    pub(crate) about: &'static str,
    /// The button that stops the work and starts the game, where the game can begin without the rest.
    pub(crate) play: Option<&'static str>,
    /// What becomes of what is made when the work is stopped.
    pub(crate) kept: &'static str,
    /// The box "Start the game when the preload is done".
    pub(crate) check: bool,
}

/// The game's pipelines.
pub(crate) static PREPARING: Look =
    Look { title: "preload.title", about: "preload.description", play: Some("preload.play_now"), kept: "native.prepare.play_about", check: true };
static LOOK: Mutex<&'static Look> = Mutex::new(&PREPARING);

fn look() -> &'static Look {
    *lock(&LOOK)
}

/// How the preload ended.
pub(crate) enum Outcome {
    /// It ran to its end (or could not be started).
    Finished(std::io::Result<ExitStatus>),
    /// "Play now": stopped by the player; what was made is kept.
    PlayNow,
    /// The window was closed or "Quit" pressed: nothing is started.
    Quit,
}

/// What the preload is doing, from the last line that said.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Activity {
    None,
    /// Making pipelines; a slow one takes seconds.
    Building,
}

/// A count of pipelines standing still this long gets a note.
const STILL_AFTER: Duration = Duration::from_secs(60);

/// The time left follows the pace of the last this long to twice this long: what the cache
/// already had goes by at once at the start, and big pipelines come in runs.
const PACE_OVER: Duration = Duration::from_secs(60);
/// No time left is said before the pace has been taken over this long.
const PACE_AFTER: f64 = 20.0;
/// Nor before one in this many is made: the slowest pipelines tend to come first (a player's window
/// said over 90 minutes where the whole step took about 9).
const PACE_SHARE: u64 = 20;

#[derive(Clone)]
struct Progress {
    /// 0 before the first line.
    step: usize,
    done: u64,
    total: u64,
    /// The counts the pace is taken from, for the time left: when, and how many were done. The
    /// first is one to two [`PACE_OVER`] old, once the step has run that long.
    pace: [Option<(Instant, u64)>; 2],
    /// When the step began, for the time in it.
    step_since: Option<Instant>,
    /// When the count last changed.
    changed: Option<Instant>,
    activity: Activity,
    /// The work's last line ([`STEPS_DONE`]) was seen and no failure line came.
    finished: bool,
    /// A failure line came ([`FAILED`]): the work did not finish, whatever else was printed.
    failed: bool,
    /// What the step is, as the work says it ([`step_line`]).
    named: Option<Named>,
}

/// A step: of how many, what it is called, and what is counted where that is not what the bar goes by.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Named {
    steps: usize,
    label: &'static str,
    pipelines: Option<(u64, u64)>,
}

impl Progress {
    const NEW: Progress = Progress {
        step: 0,
        done: 0,
        total: 0,
        pace: [None; 2],
        step_since: None,
        changed: None,
        activity: Activity::None,
        finished: false,
        failed: false,
        named: None,
    };
}

static PROGRESS: Mutex<Progress> = Mutex::new(Progress::NEW);
/// The log file of this preload, for the window.
static LOG_PATH: Mutex<String> = Mutex::new(String::new());
/// The preload's process ended by itself.
static ENDED: AtomicBool = AtomicBool::new(false);
/// 0: nothing chosen; 1: play now; 2: quit.
static CHOICE: AtomicU8 = AtomicU8::new(0);
/// The button under the pointer: 0 none, 1 play now, 2 quit, 8 the box.
static HOVER: AtomicU8 = AtomicU8::new(0);
/// The control with keyboard focus (Tab): 0 none, 1 play now, 2 quit, 8 the box. Nothing starts
/// focused, so an Enter meant for another window cannot skip the work.
static FOCUS: AtomicU8 = AtomicU8::new(0);
/// The window's box "Start the game when the preload is done". Checked is what a start did
/// before the box existed (the window closed when the preload ended and the game started), so
/// that is the default; the choice is kept for this run only, as the presets are.
static START_WHEN_DONE: AtomicBool = AtomicBool::new(true);

/// Whether a window whose preload process has `ended` stays open at its end: only for a preload
/// that really `finished` (its last line came), with the box unchecked. A preload that ended
/// otherwise (it failed) closes the window, as it always did, and the start goes on.
fn stays_open(ended: bool, finished: bool, start_when_done: bool) -> bool {
    ended && finished && !start_when_done
}

/// What the start does with a `choice` (0 none, 1 play now, 2 quit) made when the preload
/// process had `ended` or not. "Play now" after the end is not a stop: everything was made,
/// so it is the finished preload's outcome, not a kept partial one.
fn resolve(choice: u8, ended: bool) -> Resolved {
    match choice {
        1 if !ended => Resolved::PlayNow,
        2 => Resolved::Quit,
        _ => Resolved::Finished,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Resolved {
    Finished,
    PlayNow,
    Quit,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn progress() -> Progress {
    lock(&PROGRESS).clone()
}

/// The preload is at `step` with `done` of `total`.
fn at(step: usize, done: u64, total: u64, p: &mut Progress) {
    let now = Instant::now();
    if p.step != step {
        p.pace = [None; 2];
        p.step_since = Some(now);
        p.changed = Some(now);
    }
    if done > 0 {
        match p.pace {
            [None, _] => p.pace = [Some((now, done)); 2],
            [_, Some((when, _))] if now.duration_since(when) >= PACE_OVER => p.pace = [p.pace[1], Some((now, done))],
            _ => {}
        }
    }
    if (p.done, p.total) != (done, total) {
        p.changed = Some(now);
    }
    (p.step, p.done, p.total) = (step, done, total);
}

/// The steps the work may name.
const LABELS: [&str; 2] = ["native.step.programs", "preload.step.build"];
const STEP: &str = "step ";
/// Its last line, and the one that says why it stopped.
pub(crate) const STEPS_DONE: &str = "steps done";
pub(crate) const FAILED: &str = "failed: ";
/// Why the work shown last stopped, as it said itself.
static WHY: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn why() -> Option<String> {
    lock(&WHY).clone()
}

/// Whether the last work shown printed its last line ([`STEPS_DONE`]) and no failure line since.
pub(crate) fn finished() -> bool {
    lock(&PROGRESS).finished
}

/// The line that says how far the work is: step `step` of `steps`, called `label` (one of [`LABELS`]), `done` of `total` by
/// what it costs, and the pipelines made of those there are, where it makes some.
pub(crate) fn step_line(step: usize, steps: usize, label: &str, (done, total): (u64, u64), pipelines: Option<(u64, u64)>) -> String {
    let counted = pipelines.map_or(String::new(), |(made, of)| format!(" {made} {of}"));
    format!("{STEP}{step} {steps} {label} {done} {total}{counted}")
}

fn read_step(text: &str, p: &mut Progress) -> Option<()> {
    let words: Vec<&str> = text.split(' ').collect();
    let (&[step, steps, label, done, total], rest) = words.split_first_chunk::<5>()?;
    let label = LABELS.into_iter().find(|l| *l == label)?;
    let (step, steps, done, total) = (step.parse().ok()?, steps.parse().ok()?, done.parse().ok()?, total.parse().ok()?);
    let pipelines = match rest {
        [made, of] => Some((made.parse().ok()?, of.parse().ok()?)),
        _ => None,
    };
    at(step, done, total, p);
    p.activity = if pipelines.is_some() && total > 0 { Activity::Building } else { Activity::None };
    p.named = Some(Named { steps, label, pipelines });
    Some(())
}

/// What a line of the work says of its progress; any other line changes nothing.
fn note(line: &str, p: &mut Progress) {
    let line = line.trim_end();
    if let Some(step) = line.strip_prefix(STEP) {
        let _ = read_step(step, p);
    } else if let Some(why) = line.strip_prefix(FAILED) {
        *lock(&WHY) = Some(why.to_owned());
        p.finished = false;
        p.failed = true;
        p.activity = Activity::None;
    } else if line == STEPS_DONE && !p.failed {
        p.finished = true;
    }
}

/// `n` with a comma every three digits.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "about 32 min left" from the step's recent pace, once there is enough of it to go by.
fn time_left(p: &Progress, now: Instant) -> Option<String> {
    let (when, was) = p.pace[0]?;
    let secs = now.duration_since(when).as_secs_f64();
    if secs < PACE_AFTER || p.done <= was || p.total <= p.done || p.done.saturating_mul(PACE_SHARE) < p.total {
        return None;
    }
    let left = secs * (p.total - p.done) as f64 / (p.done - was) as f64;
    Some(if left < 90.0 {
        tr("preload.progress.minute_left").to_owned()
    } else {
        tr_format("preload.progress.minutes_left", &[&format!("{:.0}", left / 60.0)])
    })
}

/// "7:05" or "1:02:09".
fn clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// The line naming what the preload is doing, for the window; `None` when it has nothing to
/// say. After [`STILL_AFTER`] without a new count of pipelines one in the making is said to
/// be slow, not stuck.
fn activity_line(p: &Progress, now: Instant) -> Option<String> {
    match p.activity {
        Activity::None => None,
        Activity::Building => Some(match p.changed.map(|c| now.duration_since(c)).filter(|q| *q >= STILL_AFTER) {
            Some(quiet) => tr_format("preload.activity.still_working", &[&quiet.as_secs()]),
            None => tr("preload.activity.building").to_owned(),
        }),
    }
}

/// The percentage shown big in the panel (`100 %` when done).
fn percent(p: &Progress) -> String {
    if p.finished {
        return "100 %".to_owned();
    }
    let part = if p.total > 0 { p.done.min(p.total) * 100 / p.total } else { 0 };
    format!("{part} %")
}

/// The lines of the window for `p`: the step with the time in it, the count under the bar (no
/// repeated percentage: the big percentage beside it already says that), the time left and what
/// it is doing.
fn lines(p: &Progress, now: Instant) -> (String, String, String, String) {
    if p.finished {
        return (tr("preload.done").to_owned(), String::new(), String::new(), String::new());
    }
    let activity = activity_line(p, now).unwrap_or_default();
    let Some(named) = p.named else {
        return (
            tr("preload.progress.starting").to_owned(),
            tr("preload.progress.reading_cache").to_owned(),
            String::new(),
            activity,
        );
    };
    let mut step = tr_format("preload.progress.step", &[&p.step, &named.steps, &tr(named.label)]);
    if let Some(began) = p.step_since {
        step = tr_format("preload.progress.step_time", &[&step, &clock(now.duration_since(began).as_secs())]);
    }
    if p.total == 0 {
        return (step, tr("preload.progress.counting").to_owned(), String::new(), activity);
    }
    let detail = match named.pipelines {
        Some((made, of)) => {
            tr_format("preload.progress.count_detail", &[&grouped(made), &grouped(of), &tr("preload.progress.pipelines")])
        }
        None => String::new(),
    };
    let eta = time_left(p, now).unwrap_or_default();
    (step, detail, eta, activity)
}

/// `seconds` since 1970 as `YYYYMMDD-HHMMSS` (UTC), for a log's name.
fn stamp(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // (Howard Hinnant's civil-from-days.)
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// The log file prefix for new user-visible preload logs; the five newest of them are kept.
/// Older `darner-preload-*.log` files are preserved and are not rotated by this new prefix.
const LOG_PREFIX: &str = "indica-preload-";

/// Where this preload's log goes: `<logs>\indica-preload-<time>-<pid>.log`, the five newest
/// of those kept. `None` when the folder cannot be made (the lines then go to the console only).
fn log_path_in(logs: &Path, now: u64, pid: u32) -> Option<PathBuf> {
    std::fs::create_dir_all(logs).ok()?;
    let mut old: Vec<_> = std::fs::read_dir(logs)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            e.file_name().to_str().is_some_and(|n| n.starts_with(LOG_PREFIX) && n.ends_with(".log"))
                && e.file_type().is_ok_and(|t| t.is_file())
        })
        .map(|e| (e.file_name(), e.path()))
        .collect();
    // The stamp in the name sorts by time.
    old.sort();
    for (_, gone) in old.iter().rev().skip(4) {
        let _ = std::fs::remove_file(gone);
    }
    Some(logs.join(format!("{LOG_PREFIX}{}-{pid}.log", stamp(now))))
}

/// The log of this preload under `<root>\logs` only (no beside-exe/legacy folder).
fn log_path() -> Option<PathBuf> {
    let logs = darner_core::paths::Roots::resolve().ok()?.logs_dir();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    log_path_in(&logs, now, std::process::id())
}

/// Reads `from` line by line: each line goes to `echo` (the console and the progress), and
/// to the log file. The preload logs to its stderr only, so both streams go to the file.
fn read_lines(from: impl std::io::Read, file: Option<&Mutex<std::fs::File>>, mut echo: impl FnMut(&str)) {
    for line in BufReader::new(from).lines().map_while(Result::ok) {
        echo(&line);
        if let Some(file) = file {
            let _ = writeln!(darner_core::masked::Masked::new(&mut *lock(file)), "{line}");
        }
    }
}

/// Runs a process that prints [`step_line`]s and shows its window until it ends or the player chooses. Without a window (none could be made) it runs to
/// its end.
pub(crate) fn show(mut command: Command, look: &'static Look) -> Outcome {
    *lock(&LOOK) = look;
    *lock(&WHY) = None;
    *lock(&PROGRESS) = Progress::NEW;
    ENDED.store(false, Ordering::Relaxed);
    CHOICE.store(0, Ordering::Relaxed);
    HOVER.store(0, Ordering::Relaxed);
    FOCUS.store(0, Ordering::Relaxed);
    START_WHEN_DONE.store(true, Ordering::Relaxed);
    let log = log_path();
    *lock(&LOG_PATH) = log.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
    command.stdin(Stdio::null());
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Translating the shaders takes every core in the preload itself (its children, which
        // make the pipelines, run at idle priority): the player's other programs go first.
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
        // Unconditionally hidden: the progress window shows the lines, so the
        // helper never allocates or flashes a console, whether or not the
        // launcher itself was started from a terminal.
        command.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
    let child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(e) => return Outcome::Finished(Err(e)),
    };
    let file = log
        .as_ref()
        .and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok())
        .map(|f| std::sync::Arc::new(Mutex::new(f)));
    let err_file = file.clone();
    // `writeln!`, not `println!`: a console that is gone must not end the start.
    let reader = child.stdout.take().map(|out| {
        std::thread::spawn(move || {
            read_lines(out, file.as_deref(), |line| {
                let _ = writeln!(std::io::stdout(), "{line}");
                note(line, &mut lock(&PROGRESS));
            });
            ENDED.store(true, Ordering::Relaxed);
        })
    });
    let err_reader = child.stderr.take().map(|err| {
        std::thread::spawn(move || {
            read_lines(err, err_file.as_deref(), |line| {
                let _ = writeln!(std::io::stderr(), "{line}");
            });
        })
    });
    window::show();
    let choice = CHOICE.load(Ordering::Relaxed);
    // Stopping the child closes stdout and sets ENDED too. Keep the state at the decision.
    let ended = ENDED.load(Ordering::Relaxed);
    if choice != 0 && !ended {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // The preload makes pipelines in processes of its own: all of them go.
        let _ = Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    let status = child.wait();
    if let Some(reader) = reader {
        let _ = reader.join();
    }
    if let Some(reader) = err_reader {
        let _ = reader.join();
    }
    if let Some(log) = &log {
        let _ = writeln!(std::io::stdout(), "{}", tr_format("preload.log", &[&log.display()]));
    }
    match resolve(choice, ended) {
        Resolved::PlayNow => Outcome::PlayNow,
        Resolved::Quit => Outcome::Quit,
        Resolved::Finished => Outcome::Finished(status),
    }
}

mod window {
    use super::{
        CHOICE, ENDED, FOCUS, HOVER, Ordering, Part, Progress, START_WHEN_DONE, Scene, Script, lines, look, percent,
        progress, stays_open,
    };
    use crate::preload_draw::{self, DARK, HEIGHT, LIGHT, Theme, WIDTH};
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, EndPaint, HDC,
        InvalidateRect, PAINTSTRUCT, SelectObject, SRCCOPY,
    };
    use windows_sys::Win32::Graphics::GdiPlus::{GdipCreateFromHDC, GdipDeleteGraphics, GpGraphics, Ok as GpOk};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRect, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetClientRect, GetMessageW, GetSystemMetrics, IDC_ARROW, KillTimer, LoadCursorW, LoadIconW, MSG,
        PostQuitMessage, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SetForegroundWindow, SetTimer, ShowWindow,
        TranslateMessage, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
        WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_MINIMIZEBOX, WS_SYSMENU,
    };

    /// Whether the window is drawn dark; set from the system's theme when it is made and when
    /// the system changes it.
    static DARK_NOW: AtomicBool = AtomicBool::new(true);

    /// The colours now (the Indica Purple Haze tokens in `preload_draw`).
    fn theme() -> &'static Theme {
        if DARK_NOW.load(Ordering::Relaxed) { &DARK } else { &LIGHT }
    }

    /// Takes the system's theme: the colours, and the title bar's.
    ///
    /// # Safety
    /// `hwnd` is the window's.
    unsafe fn follow_system(hwnd: HWND) {
        let dark = darner_hle::modules::theme::system_is_dark();
        DARK_NOW.store(dark, Ordering::Relaxed);
        // SAFETY: the caller's window.
        unsafe { darner_hle::modules::theme::set_title_dark(hwnd, dark) };
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn dpi() -> i32 {
        // SAFETY: a plain query.
        (unsafe { GetDpiForSystem() } as i32).max(96)
    }

    fn part(code: u8) -> Part {
        match code {
            1 => Part::Play,
            2 => Part::Quit,
            8 => Part::Check,
            _ => Part::None,
        }
    }

    /// Original Indica heading treatment: short titles are set in uppercase; long ones keep
    /// their case so a sentence-like localized title still reads naturally.
    fn heading(title: &str) -> String {
        if title.split_whitespace().count() <= 4 { title.to_uppercase() } else { title.to_owned() }
    }

    /// What the window shows: everything [`paint`] reads, so a test can draw any state.
    pub(super) struct View {
        pub(super) progress: Progress,
        pub(super) log: String,
        /// The control under the pointer (0 none, 1 play now, 2 quit, 8 the box).
        pub(super) hover: u8,
        /// The control with keyboard focus (same codes; 0 none).
        pub(super) focus: u8,
        pub(super) start_when_done: bool,
        pub(super) now: Instant,
    }

    impl View {
        fn current() -> View {
            View {
                progress: progress(),
                log: super::lock(&super::LOG_PATH).clone(),
                hover: HOVER.load(Ordering::Relaxed),
                focus: FOCUS.load(Ordering::Relaxed),
                start_when_done: START_WHEN_DONE.load(Ordering::Relaxed),
                now: Instant::now(),
            }
        }
    }

    /// The display scene for the shared drawing module: localized task in the body, Indica-only
    /// lockup above, percentage separated from the count so nothing is said twice.
    fn make_scene(v: &View) -> Scene {
        let p = &v.progress;
        let (step, detail, eta, activity) = lines(p, v.now);
        let current = look();
        let log = if v.log.is_empty() { String::new() } else { super::tr_format("preload.log", &[&v.log]) };
        let fraction = if p.total > 0 { (p.done.min(p.total) as f64 / p.total as f64) as f32 } else { 0.0 };
        Scene {
            heading: heading(super::tr(current.title)),
            hint: super::tr(current.about).to_owned(),
            percent: percent(p),
            step,
            detail,
            eta,
            activity,
            kept: super::tr(current.kept).to_owned(),
            log,
            check: current.check.then(|| super::tr("preload.start_when_done").to_owned()),
            checked: v.start_when_done,
            play: current.play.map(|label| super::tr(label).to_owned()),
            quit: super::tr("preload.quit").to_owned(),
            hover: part(v.hover),
            focus: part(v.focus),
            finished: p.finished,
            fraction,
            script: Script::from_language(darner_core::i18n::language()),
        }
    }

    /// # Safety
    /// `dc` is a device context to draw into; `client` is its pixel size.
    pub(super) unsafe fn paint(dc: HDC, client: &RECT, v: &View) {
        let scale = (client.right.max(1) as f32 / WIDTH).max(0.1);
        let scene = make_scene(v);
        let theme = theme();
        // SAFETY: `dc` is valid for the call; the GDI+ graphics context is made from it and
        // deleted here.
        unsafe {
            let mut g: *mut GpGraphics = std::ptr::null_mut();
            if GdipCreateFromHDC(dc, &mut g) == GpOk && !g.is_null() {
                preload_draw::draw(g, scale, &scene, theme);
                GdipDeleteGraphics(g);
            }
        }
    }

    /// The control at a client-area pixel: 0 none, 1 play now, 2 quit, 8 the checkbox row.
    fn hit_at(hwnd: HWND, x: i32, y: i32) -> u8 {
        let mut client: RECT = unsafe { std::mem::zeroed() };
        // SAFETY: `hwnd` is our window; `client` is a live local.
        unsafe { GetClientRect(hwnd, &mut client) };
        let scale = (client.right.max(1) as f32 / WIDTH).max(0.1);
        let scene = make_scene(&View::current());
        match preload_draw::hit_test(&scene, x as f32 / scale, y as f32 / scale) {
            Part::Play => 1,
            Part::Quit => 2,
            Part::Check => 8,
            Part::None => 0,
        }
    }

    /// The controls Tab visits, in visual order.
    fn tab_order() -> Vec<u8> {
        let current = look();
        let mut order = Vec::new();
        if current.check {
            order.push(8);
        }
        if current.play.is_some() {
            order.push(1);
        }
        order.push(2);
        order
    }

    /// Applies Space/Enter to the focused control. Returns true if the window was closed.
    fn activate(hwnd: HWND, focused: u8) -> bool {
        match focused {
            8 if look().check => {
                START_WHEN_DONE.fetch_xor(true, Ordering::Relaxed);
                // SAFETY: our window; null rect means the whole client area.
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
                false
            }
            1 if look().play.is_some() => {
                CHOICE.store(1, Ordering::Relaxed);
                // SAFETY: our window; WM_DESTROY ends the loop.
                unsafe { DestroyWindow(hwnd) };
                true
            }
            2 => {
                CHOICE.store(2, Ordering::Relaxed);
                // SAFETY: our window; WM_DESTROY ends the loop.
                unsafe { DestroyWindow(hwnd) };
                true
            }
            _ => false,
        }
    }

    unsafe extern "system" fn proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let point = || ((lparam & 0xFFFF) as i16 as i32, (lparam >> 16 & 0xFFFF) as i16 as i32);
        // SAFETY: the system calls this window procedure on the window's thread with a valid
        // `hwnd`. `ps` and `client` are zeroed locals filled by the system and live for the
        // branch. The memory DC and bitmap are made from the paint DC, the bitmap is selected
        // out before deletion, and GDI+ is created and deleted for each paint. Null RECT means
        // the whole client area. Unhandled messages go to DefWindowProcW.
        unsafe {
            match message {
                WM_ERASEBKGND => 1,
                WM_PAINT => {
                    let mut ps: PAINTSTRUCT = std::mem::zeroed();
                    let dc = BeginPaint(hwnd, &mut ps);
                    let mut client: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut client);
                    // Drawn off screen and copied over, so nothing flickers.
                    let mem = CreateCompatibleDC(dc);
                    let bitmap = CreateCompatibleBitmap(dc, client.right.max(1), client.bottom.max(1));
                    let old = SelectObject(mem, bitmap);
                    paint(mem, &client, &View::current());
                    BitBlt(dc, 0, 0, client.right, client.bottom, mem, 0, 0, SRCCOPY);
                    SelectObject(mem, old);
                    DeleteObject(bitmap);
                    DeleteDC(mem);
                    EndPaint(hwnd, &ps);
                    0
                }
                WM_TIMER => {
                    if ENDED.load(Ordering::Relaxed)
                        && !stays_open(true, progress().finished, START_WHEN_DONE.load(Ordering::Relaxed))
                    {
                        DestroyWindow(hwnd);
                    } else {
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    0
                }
                WM_MOUSEMOVE => {
                    let (x, y) = point();
                    let over = hit_at(hwnd, x, y);
                    if HOVER.swap(over, Ordering::Relaxed) != over {
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    0
                }
                WM_LBUTTONUP => {
                    let (x, y) = point();
                    let pressed = hit_at(hwnd, x, y);
                    if pressed == 8 {
                        START_WHEN_DONE.fetch_xor(true, Ordering::Relaxed);
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    } else if pressed != 0 {
                        CHOICE.store(pressed, Ordering::Relaxed);
                        DestroyWindow(hwnd);
                    }
                    0
                }
                WM_KEYDOWN => {
                    const VK_TAB: usize = 0x09;
                    const VK_RETURN: usize = 0x0D;
                    const VK_SPACE: usize = 0x20;
                    let key = wparam as usize;
                    if key == VK_TAB {
                        let order = tab_order();
                        let current = FOCUS.load(Ordering::Relaxed);
                        let next = match order.iter().position(|&c| c == current) {
                            Some(pos) => order[(pos + 1) % order.len()],
                            None => order[0],
                        };
                        if FOCUS.swap(next, Ordering::Relaxed) != next {
                            InvalidateRect(hwnd, std::ptr::null(), 0);
                        }
                        0
                    } else if key == VK_RETURN || key == VK_SPACE {
                        let focused = FOCUS.load(Ordering::Relaxed);
                        if activate(hwnd, focused) {
                            return 0;
                        }
                        if focused != 0 {
                            InvalidateRect(hwnd, std::ptr::null(), 0);
                        }
                        0
                    } else {
                        DefWindowProcW(hwnd, message, wparam, lparam)
                    }
                }
                // No key plays now without first tabbing to it: the window comes to the front
                // when it opens, and an Enter meant for another window (2026-12-10: 2.3 min into
                // 83,495 pipelines) skipped the preload and left them all to the loading screen.
                // Tab moves focus, Space/Enter activates the focused control, Play now is a click
                // or focused activation.
                WM_SETTINGCHANGE if darner_hle::modules::theme::is_setting_change(lparam) => {
                    follow_system(hwnd);
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                    0
                }
                WM_CLOSE => {
                    CHOICE.store(2, Ordering::Relaxed);
                    DestroyWindow(hwnd);
                    0
                }
                WM_DESTROY => {
                    KillTimer(hwnd, 1);
                    PostQuitMessage(0);
                    0
                }
                _ => DefWindowProcW(hwnd, message, wparam, lparam),
            }
        }
    }

    /// Shows the window and returns once it is gone: the preload ended, or a choice was made.
    /// Without a window it waits for the preload's end.
    pub(super) fn show() {
        // SAFETY: a window of our own class on this thread, with its message loop.
        let made = unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let class = wide("IndicaNativePreload");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(proc),
                hInstance: instance,
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                // The program's Indica leaf icon (resource 1, `build.rs` prefers `indica.ico`).
                hIcon: LoadIconW(instance, std::ptr::without_provenance(1)),
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassExW(&wc);
            let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            // 96-dpi logical 960 × 540 scaled by the system DPI, capped to fit the screen so a
            // 200 % display on 1080p still shows the whole window and its caption.
            let screen_w = GetSystemMetrics(SM_CXSCREEN).max(1) as f32;
            let screen_h = GetSystemMetrics(SM_CYSCREEN).max(1) as f32;
            let scale = (dpi() as f32 / 96.0).min(screen_w * 0.92 / WIDTH).min(screen_h * 0.86 / HEIGHT).max(0.75);
            let cw = (WIDTH * scale).round().max(1.0) as i32;
            let ch = (HEIGHT * scale).round().max(1.0) as i32;
            let mut r = RECT { left: 0, top: 0, right: cw, bottom: ch };
            AdjustWindowRect(&mut r, style, 0);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let (x, y) = ((screen_w as i32 - w) / 2, (screen_h as i32 - h) / 2);
            let title = wide(&super::window_title());
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                style,
                x.max(0),
                y.max(0),
                w,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                use std::io::Write;
                let _ = writeln!(
                    std::io::stdout(),
                    "(The preload's window could not be made: {}. It goes on here.)",
                    std::io::Error::last_os_error()
                );
            } else {
                follow_system(hwnd);
                SetTimer(hwnd, 1, 250, None);
                ShowWindow(hwnd, SW_SHOW);
                SetForegroundWindow(hwnd);
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            !hwnd.is_null()
        };
        if !made {
            while !ENDED.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }
}

/// Outcome of the first-run options window: Proceed applies choices, Quit
/// leaves everything unchanged, NoWindow means no window could be created.
pub(crate) enum FirstRunOutcome {
    Proceed(crate::first_run::FirstRunModel),
    Quit,
    NoWindow,
}

/// What activating a first-run option did to the model, with no window or disk involved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OptionAction {
    /// The model may have changed; repaint.
    Changed,
    /// Play chosen; the window closes and the choices are applied.
    Play,
    /// Quit chosen; nothing is applied.
    Quit,
    /// Nothing to do.
    None,
}

/// Applies a click, or Return/Space on the focused control, to the first-run model.
/// A preset tile always selects that named preset (idempotent): clicking it again,
/// or confirming the tile Left/Right left focused, never deselects it back to Custom.
pub(crate) fn activate_option(model: &mut FirstRunModel, part: OptionsPart) -> OptionAction {
    match part {
        OptionsPart::Preset(i) => match PresetId::ALL.get(i).copied() {
            Some(preset) => {
                model.set_preset(Some(preset));
                OptionAction::Changed
            }
            None => OptionAction::None,
        },
        OptionsPart::Raw => {
            model.toggle_raw();
            OptionAction::Changed
        }
        OptionsPart::Shortcut => {
            model.toggle_shortcut();
            OptionAction::Changed
        }
        OptionsPart::Play => OptionAction::Play,
        OptionsPart::Quit => OptionAction::Quit,
        OptionsPart::None => OptionAction::None,
    }
}

/// The controls Tab visits in the first-run window, in visual order.
const FOCUS_ORDER: [OptionsPart; 8] = [
    OptionsPart::Preset(0),
    OptionsPart::Preset(1),
    OptionsPart::Preset(2),
    OptionsPart::Preset(3),
    OptionsPart::Raw,
    OptionsPart::Shortcut,
    OptionsPart::Play,
    OptionsPart::Quit,
];

/// Tab moves focus to the next control (wrapping); from nothing, to the first preset.
pub(crate) fn focus_after_tab(current: OptionsPart) -> OptionsPart {
    match FOCUS_ORDER.iter().position(|&part| part == current) {
        Some(pos) => FOCUS_ORDER[(pos + 1) % FOCUS_ORDER.len()],
        None => FOCUS_ORDER[0],
    }
}

/// Left/Right on a focused preset tile wraps through the four presets and selects
/// the newly focused named preset. `None` when focus is not on a preset tile.
pub(crate) fn arrow_preset(model: &mut FirstRunModel, current: OptionsPart, left: bool) -> Option<OptionsPart> {
    let OptionsPart::Preset(i) = current else { return None };
    let count = PresetId::ALL.len();
    if i >= count {
        return None;
    }
    let next = if left { (i + count - 1) % count } else { (i + 1) % count };
    model.set_preset(Some(PresetId::ALL[next]));
    Some(OptionsPart::Preset(next))
}

/// Builds the display scene for the first-run options from the live model and
/// the active locale. Shared by the window and the offline preview fixtures.
pub(crate) fn options_scene(model: &crate::first_run::FirstRunModel) -> crate::preload_draw::OptionsScene {
    use crate::first_run::PresetId;
    use crate::preload_draw::{OptionsScene, PresetTile};
    let title = tr("firstrun.title");
    let heading = if title.split_whitespace().count() <= 4 { title.to_uppercase() } else { title.to_owned() };
    let custom = tr("firstrun.custom");
    let derived_name = match model.derived() {
        Some(preset) => tr(preset.label_key()).to_owned(),
        None => custom.to_owned(),
    };
    let presets = PresetId::ALL
        .iter()
        .map(|&preset| PresetTile { name: tr(preset.label_key()).to_owned(), line: tr(preset.line_key()).to_owned() })
        .collect();
    let selected = model.derived().and_then(|preset| PresetId::ALL.iter().position(|&p| p == preset));
    let raw_note = model.raw_lock.note_key().map(|key| {
        let arg = model.raw_lock.note_arg();
        tr_format(key, &[&arg])
    });
    let unsupported = if model.preset.is_some() { tr("firstrun.unsupported.note").to_owned() } else { String::new() };
    OptionsScene {
        heading,
        hint: tr("firstrun.about").to_owned(),
        presets_label: tr("firstrun.presets").to_owned(),
        derived: tr_format("firstrun.derived", &[&derived_name]),
        presets,
        selected,
        raw: tr("firstrun.raw").to_owned(),
        raw_line: tr("firstrun.raw.line").to_owned(),
        raw_checked: model.raw_shown(),
        raw_enabled: model.raw_lock.editable(),
        raw_note,
        shortcut: tr("firstrun.shortcut").to_owned(),
        shortcut_line: tr("firstrun.shortcut.line").to_owned(),
        shortcut_checked: model.shortcut,
        unsupported,
        play: tr("firstrun.play").to_owned(),
        play_line: tr("firstrun.play.line").to_owned(),
        quit: tr("preload.quit").to_owned(),
        hover: crate::preload_draw::OptionsPart::None,
        focus: crate::preload_draw::OptionsPart::None,
        script: Script::from_language(darner_core::i18n::language()),
    }
}

/// Shows the first-run options in the same Indica window design as the prep
/// window and returns once Play or Quit has been chosen.
pub(crate) fn first_run_options(model: crate::first_run::FirstRunModel) -> FirstRunOutcome {
    first_run_window::run(model)
}

mod first_run_window {
    use super::{
        FirstRunOutcome, options_scene, window_title,
    };
    use crate::first_run::FirstRunModel;
    use crate::preload_draw::{self, DARK, HEIGHT, LIGHT, OptionsPart, Theme, WIDTH};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, EndPaint, HDC,
        InvalidateRect, PAINTSTRUCT, SelectObject, SRCCOPY,
    };
    use windows_sys::Win32::Graphics::GdiPlus::{GdipCreateFromHDC, GdipDeleteGraphics, GpGraphics, Ok as GpOk};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRect, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetClientRect, GetMessageW, GetSystemMetrics, IDC_ARROW, KillTimer, LoadCursorW, LoadIconW, MSG,
        PostQuitMessage, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SetForegroundWindow, SetTimer, ShowWindow,
        TranslateMessage, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
        WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_MINIMIZEBOX, WS_SYSMENU,
    };

    static MODEL: Mutex<Option<FirstRunModel>> = Mutex::new(None);
    /// 0 open, 1 proceed (Play), 2 quit (Quit/Esc/close).
    static FINISHED: AtomicU8 = AtomicU8::new(0);
    static HOVER: AtomicU8 = AtomicU8::new(0);
    static FOCUS: AtomicU8 = AtomicU8::new(0);
    static DARK_NOW: AtomicBool = AtomicBool::new(true);

    fn theme() -> &'static Theme {
        if DARK_NOW.load(Ordering::Relaxed) { &DARK } else { &LIGHT }
    }

    // SAFETY: `hwnd` is the window's.
    unsafe fn follow_system(hwnd: HWND) {
        let dark = darner_hle::modules::theme::system_is_dark();
        DARK_NOW.store(dark, Ordering::Relaxed);
        // SAFETY: the caller's window.
        unsafe { darner_hle::modules::theme::set_title_dark(hwnd, dark) };
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn dpi() -> i32 {
        // SAFETY: a plain query.
        (unsafe { GetDpiForSystem() } as i32).max(96)
    }

    fn encode(part: OptionsPart) -> u8 {
        match part {
            OptionsPart::None => 0,
            OptionsPart::Preset(i) => (1 + i as u8).min(4),
            OptionsPart::Raw => 5,
            OptionsPart::Shortcut => 6,
            OptionsPart::Play => 7,
            OptionsPart::Quit => 8,
        }
    }

    fn decode(code: u8) -> OptionsPart {
        match code {
            1..=4 => OptionsPart::Preset((code - 1) as usize),
            5 => OptionsPart::Raw,
            6 => OptionsPart::Shortcut,
            7 => OptionsPart::Play,
            8 => OptionsPart::Quit,
            _ => OptionsPart::None,
        }
    }

    fn current_hover() -> OptionsPart {
        decode(HOVER.load(Ordering::Relaxed))
    }

    fn current_focus() -> OptionsPart {
        decode(FOCUS.load(Ordering::Relaxed))
    }

    fn with_model<R>(f: impl FnOnce(&mut FirstRunModel) -> R) -> Option<R> {
        let mut guard = MODEL.lock().unwrap_or_else(|e| e.into_inner());
        guard.as_mut().map(f)
    }

    fn scene_now() -> crate::preload_draw::OptionsScene {
        let guard = MODEL.lock().unwrap_or_else(|e| e.into_inner());
        let model = guard.as_ref().cloned().unwrap_or_else(|| FirstRunModel::new(None, &|_| None));
        let mut scene = options_scene(&model);
        scene.hover = current_hover();
        scene.focus = current_focus();
        scene
    }

    // SAFETY: `dc` is a device context to draw into; `client` is its pixel size.
    unsafe fn paint(dc: HDC, client: &RECT) {
        let scale = (client.right.max(1) as f32 / WIDTH).max(0.1);
        let scene = scene_now();
        let theme = theme();
        // SAFETY: `dc` is valid for the call; GDI+ graphics is made and deleted here.
        unsafe {
            let mut g: *mut GpGraphics = std::ptr::null_mut();
            if GdipCreateFromHDC(dc, &mut g) == GpOk && !g.is_null() {
                preload_draw::draw_options(g, scale, &scene, theme);
                GdipDeleteGraphics(g);
            }
        }
    }

    fn hit_at(hwnd: HWND, x: i32, y: i32) -> OptionsPart {
        let mut client: RECT = unsafe { std::mem::zeroed() };
        // SAFETY: `hwnd` is our window; `client` is a live local.
        unsafe { GetClientRect(hwnd, &mut client) };
        let scale = (client.right.max(1) as f32 / WIDTH).max(0.1);
        preload_draw::options_hit_test(&scene_now(), x as f32 / scale, y as f32 / scale)
    }

    fn activate(hwnd: HWND, part: OptionsPart) -> bool {
        let action = with_model(|model| super::activate_option(model, part));
        match (action, part) {
            (_, OptionsPart::Play) => {
                FINISHED.store(1, Ordering::Relaxed);
                // SAFETY: our window; WM_DESTROY ends the loop.
                unsafe { DestroyWindow(hwnd) };
                true
            }
            (_, OptionsPart::Quit) => {
                FINISHED.store(2, Ordering::Relaxed);
                // SAFETY: as above.
                unsafe { DestroyWindow(hwnd) };
                true
            }
            (Some(super::OptionAction::Changed), _) => {
                // SAFETY: our window; null rect invalidates the whole client area.
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
                false
            }
            _ => false,
        }
    }

    unsafe extern "system" fn proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let point = || ((lparam & 0xFFFF) as i16 as i32, (lparam >> 16 & 0xFFFF) as i16 as i32);
        // SAFETY: standard window procedure; every pointer is a live local for its call.
        unsafe {
            match message {
                WM_ERASEBKGND => 1,
                WM_PAINT => {
                    let mut ps: PAINTSTRUCT = std::mem::zeroed();
                    let dc = BeginPaint(hwnd, &mut ps);
                    let mut client: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut client);
                    let mem = CreateCompatibleDC(dc);
                    let bitmap = CreateCompatibleBitmap(dc, client.right.max(1), client.bottom.max(1));
                    let old = SelectObject(mem, bitmap);
                    paint(mem, &client);
                    BitBlt(dc, 0, 0, client.right, client.bottom, mem, 0, 0, SRCCOPY);
                    SelectObject(mem, old);
                    DeleteObject(bitmap);
                    DeleteDC(mem);
                    EndPaint(hwnd, &ps);
                    0
                }
                WM_TIMER => {
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                    0
                }
                WM_MOUSEMOVE => {
                    let (x, y) = point();
                    let over = encode(hit_at(hwnd, x, y));
                    if HOVER.swap(over, Ordering::Relaxed) != over {
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    0
                }
                WM_LBUTTONUP => {
                    let (x, y) = point();
                    let part = hit_at(hwnd, x, y);
                    if activate(hwnd, part) {
                        return 0;
                    }
                    // Give the clicked control keyboard focus too.
                    let code = encode(part);
                    if code != 0 {
                        FOCUS.store(code, Ordering::Relaxed);
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    0
                }
                WM_KEYDOWN => {
                    const VK_TAB: usize = 0x09;
                    const VK_RETURN: usize = 0x0D;
                    const VK_ESCAPE: usize = 0x1B;
                    const VK_SPACE: usize = 0x20;
                    const VK_LEFT: usize = 0x25;
                    const VK_RIGHT: usize = 0x27;
                    let key = wparam as usize;
                    match key {
                        VK_TAB => {
                            let next = super::focus_after_tab(current_focus());
                            FOCUS.store(encode(next), Ordering::Relaxed);
                            InvalidateRect(hwnd, std::ptr::null(), 0);
                            0
                        }
                        VK_LEFT | VK_RIGHT => {
                            let left = key == VK_LEFT;
                            if let Some(Some(next)) = with_model(|model| super::arrow_preset(model, current_focus(), left)) {
                                FOCUS.store(encode(next), Ordering::Relaxed);
                                InvalidateRect(hwnd, std::ptr::null(), 0);
                            }
                            0
                        }
                        VK_ESCAPE => {
                            FINISHED.store(2, Ordering::Relaxed);
                            DestroyWindow(hwnd);
                            0
                        }
                        VK_RETURN | VK_SPACE => {
                            let focused = current_focus();
                            if !matches!(focused, OptionsPart::None) {
                                activate(hwnd, focused);
                            }
                            0
                        }
                        _ => DefWindowProcW(hwnd, message, wparam, lparam),
                    }
                }
                WM_SETTINGCHANGE if darner_hle::modules::theme::is_setting_change(lparam) => {
                    follow_system(hwnd);
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                    0
                }
                WM_CLOSE => {
                    FINISHED.store(2, Ordering::Relaxed);
                    DestroyWindow(hwnd);
                    0
                }
                WM_DESTROY => {
                    KillTimer(hwnd, 1);
                    PostQuitMessage(0);
                    0
                }
                _ => DefWindowProcW(hwnd, message, wparam, lparam),
            }
        }
    }

    /// Shows the options window; returns `None` when no window could be made.
    fn show() -> Option<()> {
        // SAFETY: a window of our own class on this thread, with its message loop.
        let made = unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let class = wide("IndicaNativeFirstRun");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(proc),
                hInstance: instance,
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hIcon: LoadIconW(instance, std::ptr::without_provenance(1)),
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassExW(&wc);
            let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let screen_w = GetSystemMetrics(SM_CXSCREEN).max(1) as f32;
            let screen_h = GetSystemMetrics(SM_CYSCREEN).max(1) as f32;
            let scale = (dpi() as f32 / 96.0).min(screen_w * 0.92 / WIDTH).min(screen_h * 0.86 / HEIGHT).max(0.75);
            let cw = (WIDTH * scale).round().max(1.0) as i32;
            let ch = (HEIGHT * scale).round().max(1.0) as i32;
            let mut r = RECT { left: 0, top: 0, right: cw, bottom: ch };
            AdjustWindowRect(&mut r, style, 0);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let (x, y) = ((screen_w as i32 - w) / 2, (screen_h as i32 - h) / 2);
            let title = wide(&window_title());
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                style,
                x.max(0),
                y.max(0),
                w,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                false
            } else {
                follow_system(hwnd);
                SetTimer(hwnd, 1, 250, None);
                ShowWindow(hwnd, SW_SHOW);
                SetForegroundWindow(hwnd);
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                true
            }
        };
        made.then_some(())
    }

    pub(super) fn run(model: FirstRunModel) -> FirstRunOutcome {
        *MODEL.lock().unwrap_or_else(|e| e.into_inner()) = Some(model);
        FINISHED.store(0, Ordering::Relaxed);
        HOVER.store(0, Ordering::Relaxed);
        FOCUS.store(0, Ordering::Relaxed);
        if show().is_none() {
            *MODEL.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return FirstRunOutcome::NoWindow;
        }
        let choice = FINISHED.load(Ordering::Relaxed);
        let model = MODEL.lock().unwrap_or_else(|e| e.into_inner()).take();
        match (choice, model) {
            (1, Some(model)) => FirstRunOutcome::Proceed(model),
            _ => FirstRunOutcome::Quit,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_box_decides_whether_a_finished_preload_closes_the_window() {
        // checked (the default, as before the box): the end closes the window and the game starts
        assert!(START_WHEN_DONE.load(Ordering::Relaxed));
        assert!(!stays_open(true, true, true));
        // unchecked: it stays open at 100 % until Play now or Quit
        assert!(stays_open(true, true, false));
        // still running: nothing to close, either way
        assert!(!stays_open(false, false, false));
        assert!(!stays_open(false, true, false));
        // a preload that ended without its last line (it failed) closes the window whatever the box says
        assert!(!stays_open(true, false, false));
    }

    /// WCAG relative luminance and contrast ratio of two sRGB colours.
    fn contrast(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
        let lum = |(r, g, b): (u8, u8, u8)| {
            let lin = |c: u8| {
                let c = f64::from(c) / 255.0;
                if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn both_themes_read_at_wcag_aa() {
        for (name, t) in [("dark", &preload_draw::DARK), ("light", &preload_draw::LIGHT)] {
            // Text tokens on the grounds they are drawn on (base, panel card, hovered raised).
            for (what, ink, grounds) in [
                ("ink", t.ink, &[t.base, t.card, t.raised][..]),
                ("muted", t.muted, &[t.base, t.card][..]),
                ("faint", t.faint, &[t.base, t.card][..]),
                ("accent_line", t.accent_line, &[t.card][..]),
                ("teal", t.teal, &[t.card][..]),
                ("brass", t.brass, &[t.card][..]),
            ] {
                for ground in grounds {
                    let c = contrast(ink, *ground);
                    assert!(c >= 4.5, "{name} {what} {ink:?} on {ground:?}: {c:.2}");
                }
            }
            // Primary button label and check tick on the accent / hover gradient.
            for accent in [t.accent_hover, t.accent] {
                let c = contrast(t.accent_ink, accent);
                assert!(c >= 4.5, "{name} accent_ink on {accent:?}: {c:.2}");
            }
        }
    }

    #[test]
    fn the_light_theme_is_light_and_keeps_the_accent_family() {
        let (d, l) = (&preload_draw::DARK, &preload_draw::LIGHT);
        assert_eq!((l.accent, l.accent_hover), (d.accent, d.accent_hover));
        assert!(contrast(l.base, (255, 255, 255)) < contrast(d.base, (255, 255, 255)));
        assert!(contrast(l.ink, l.base) > 10.0);
    }

    #[test]
    fn the_prep_window_is_indica_only_in_the_original_purple_haze_tokens() {
        assert_eq!(LOG_PREFIX, "indica-preload-");
        let title = window_title();
        assert_eq!(title, "Indica");
        assert!(!title.contains("Native") && !title.contains("Purple Haze") && !title.contains("Alpha 1"), "{title}");
        // Authoritative Indica design tokens (`launcher/design/tokens.json`): near-black,
        // violet surface, orchid accent, copper/brass and restrained leaf green. No pink/cyan.
        let d = &preload_draw::DARK;
        assert_eq!(d.base, (7, 4, 13));
        assert_eq!(d.card, (26, 14, 38));
        assert_eq!(d.raised, (36, 20, 52));
        assert_eq!((d.ink, d.muted, d.faint), ((244, 236, 255), (185, 168, 214), (138, 117, 173)));
        assert_eq!((d.accent, d.accent_hover), ((180, 92, 255), (199, 125, 255)));
        assert_eq!((d.copper, d.brass), ((157, 107, 255), (216, 180, 254)));
        assert_eq!((d.teal, d.amber, d.accent_ink), ((74, 222, 128), (251, 191, 36), (7, 4, 13)));
        let l = &preload_draw::LIGHT;
        assert_eq!((l.base, l.card, l.ink), ((244, 240, 250), (251, 249, 255), (18, 11, 29)));
        assert_eq!((l.accent_line, l.teal, l.amber), ((109, 40, 217), (21, 128, 61), (138, 90, 0)));
        // Layout keeps the original Indica preparation geometry.
        assert_eq!(preload_draw::CARD_RECT, [32.0, 294.0, 896.0, 216.0]);
        assert_eq!(preload_draw::LOCKUP_RECT[1], 18.748);
    }

    #[test]
    fn a_choice_and_the_end_make_the_outcome() {
        assert_eq!(resolve(0, true), Resolved::Finished);
        assert_eq!(resolve(0, false), Resolved::Finished);
        // Play now while it runs stops it; after the end it is the finished preload
        assert_eq!(resolve(1, false), Resolved::PlayNow);
        assert_eq!(resolve(1, true), Resolved::Finished);
        assert_eq!(resolve(2, false), Resolved::Quit);
        assert_eq!(resolve(2, true), Resolved::Quit);
    }

    fn after(lines_in: &[&str]) -> Progress {
        let mut p = Progress::NEW;
        for line in lines_in {
            note(line, &mut p);
        }
        p
    }

    #[test]
    fn other_work_says_its_own_steps() {
        let now = Instant::now();
        let p = after(&[&step_line(2, 2, "native.step.programs", (30, 120), None)]);
        assert_eq!((p.step, p.done, p.total, p.activity), (2, 30, 120, Activity::None));
        assert_eq!(percent(&p), "25 %");
        let (step, detail, eta, _) = lines(&p, now);
        assert!(step.starts_with("Step 2 of 2: "));
        assert_eq!((detail.as_str(), eta.as_str()), ("", ""));
        // (The bar goes by the work, the count by the pipelines; the percentage is not repeated.)
        let p = after(&[&step_line(1, 1, "preload.step.build", (500, 1000), Some((7000, 99000)))]);
        let (_, detail, _, activity) = lines(&p, now);
        assert_eq!((percent(&p).as_str(), detail.as_str(), p.activity), ("50 %", "7,000 of 99,000 pipelines", Activity::Building));
        // No estimate yet, so the ETA is blank; the building note is shown once.
        assert_eq!(activity, "Making pipelines. A slow one can take seconds.");
        let p = after(&["step 1 1 no.such.step 1 2", "step 1", "step 1 1 preload.step.build x 2"]);
        assert_eq!((p.step, p.named), (0, None));
        let p = after(&[&step_line(1, 1, "preload.step.build", (1, 1), None), STEPS_DONE]);
        assert_eq!(lines(&p, now), ("Done".into(), String::new(), String::new(), String::new()));
        assert_eq!(percent(&p), "100 %");
    }

    #[test]
    fn a_failure_line_wins_over_steps_done_and_an_end_alone_is_not_finished() {
        let now = Instant::now();
        let step = step_line(1, 1, "preload.step.build", (1, 2), None);
        let p = after(&[&step, STEPS_DONE]);
        assert!(p.finished && !p.failed && lines(&p, now).0 == "Done");
        let p = after(&[&step, STEPS_DONE, "failed: disk full"]);
        assert!(!p.finished && p.failed);
        assert_ne!(lines(&p, now).0, "Done");
        assert!(!stays_open(true, p.finished, false));
        // A failure line first is not undone by a later last line.
        let p = after(&["failed: disk full", STEPS_DONE]);
        assert!(!p.finished && p.failed);
        // The process ending without the last line is not a finished preload either.
        let p = after(&[&step]);
        assert!(!p.finished && !p.failed);
        assert!(!stays_open(true, p.finished, false));
    }

    #[test]
    fn the_window_says_how_far_and_how_long() {
        assert_eq!(grouped(83559), "83,559");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1000000), "1,000,000");
        let now = Instant::now();
        // (All of those there are, counted one by one.)
        let made = |made: u64, of: u64| Some(Named { steps: 1, label: "preload.step.build", pipelines: Some((made, of)) });
        let p = Progress::NEW;
        assert_eq!(lines(&p, now), ("Getting started".into(), "Reading what is already made".into(), String::new(), String::new()));
        assert_eq!(percent(&p), "0 %");
        let from = |secs, was| [now.checked_sub(Duration::from_secs(secs)).map(|when| (when, was)), None];
        // Only what was done since the pace began counts, not what the cache had.
        let p = Progress { step: 1, named: made(21000, 84000), done: 21000, total: 84000, pace: from(100, 17500), ..Progress::NEW };
        let (step, detail, eta, activity) = lines(&p, now);
        assert_eq!(step, "Step 1 of 1: Building pipelines");
        assert_eq!(percent(&p), "25 %");
        assert_eq!(detail, "21,000 of 84,000 pipelines");
        assert_eq!(eta, "about 30 min left");
        assert_eq!(activity, "");
        let p = Progress { named: made(0, 0).map(|n| Named { pipelines: None, ..n }), step: 1, done: 812, total: 2410, ..Progress::NEW };
        assert_eq!(percent(&p), "33 %");
        assert_eq!(lines(&p, now), ("Step 1 of 1: Building pipelines".into(), String::new(), String::new(), String::new()));
        // too early to say
        let p = Progress { step: 1, named: made(100, 84000), done: 100, total: 84000, pace: from(2, 1), ..Progress::NEW };
        assert_eq!(lines(&p, now).1, "100 of 84,000 pipelines");
        assert_eq!(lines(&p, now).2, "");
        // the slow ones at the start say nothing about the rest
        let p = Progress { step: 1, named: made(1056, 88945), done: 1056, total: 88945, pace: from(100, 1), ..Progress::NEW };
        assert_eq!(lines(&p, now).1, "1,056 of 88,945 pipelines");
        // nothing new since the pace began
        let p = Progress { step: 1, named: made(21000, 84000), done: 21000, total: 84000, pace: from(90, 21000), ..Progress::NEW };
        assert_eq!(lines(&p, now).1, "21,000 of 84,000 pipelines");
        assert_eq!(lines(&p, now).2, "");
        let p = Progress { step: 1, named: made(0, 0), ..Progress::NEW };
        assert_eq!(lines(&p, now).1, "Counting");
    }

    #[test]
    fn the_step_has_its_time_and_a_still_count_its_note() {
        assert_eq!(clock(5), "0:05");
        assert_eq!(clock(725), "12:05");
        assert_eq!(clock(3729), "1:02:09");
        let now = Instant::now();
        let ago = |s: u64| now.checked_sub(Duration::from_secs(s));
        let named = Some(Named { steps: 1, label: "preload.step.build", pipelines: Some((0, 822)) });
        let p = Progress { step: 1, named, total: 822, step_since: ago(125), changed: ago(30), activity: Activity::Building, ..Progress::NEW };
        let (step, detail, eta, activity) = lines(&p, now);
        assert_eq!(step, "Step 1 of 1: Building pipelines  (2:05 in this step)");
        assert_eq!(detail, "0 of 822 pipelines");
        assert_eq!(percent(&p), "0 %");
        assert_eq!(eta, "");
        assert_eq!(activity, "Making pipelines. A slow one can take seconds.");
        let p = Progress { changed: ago(90), ..p };
        assert_eq!(activity_line(&p, now).unwrap(), "Still working: no new count for 90 s. Large pipelines take a while.");
        assert_eq!(activity_line(&Progress::NEW, now), None);
    }

    #[test]
    fn the_logs_name_has_its_time_and_five_are_kept() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_796_385_600), "20261204-120000");
        let dir = std::env::temp_dir().join(format!("darner-preload-ui-logs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..7 {
            std::fs::write(dir.join(format!("{LOG_PREFIX}2026120{i}-000000-1.log")), "x").unwrap();
        }
        std::fs::write(dir.join("play.log"), "kept").unwrap();
        let report = format!("{LOG_PREFIX}20261201-report.zip");
        std::fs::write(dir.join(&report), "saved report").unwrap();
        std::fs::write(dir.join("darner-preload-20261201-000000-1.log"), "legacy preload").unwrap();
        std::fs::write(dir.join("darner-play-20261201-000000-1.log"), "legacy play").unwrap();
        let path = log_path_in(&dir, 1_796_385_600, 42).unwrap();
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(path.file_name().unwrap(), "indica-preload-20261204-120000-42.log");
        // Four old Indica preload logs, play.log, the report ZIP, and both legacy-brand logs preserved.
        assert_eq!(left.len(), 8, "{left:?}");
        assert!(left.contains(&report));
        assert!(left.contains(&"play.log".to_owned()));
        assert!(!left.contains(&format!("{LOG_PREFIX}20261202-000000-1.log")));
        assert!(left.contains(&format!("{LOG_PREFIX}20261206-000000-1.log")));
        assert!(left.contains(&"darner-preload-20261201-000000-1.log".to_owned()));
        assert!(left.contains(&"darner-play-20261201-000000-1.log".to_owned()));
    }

    #[test]
    fn every_line_reaches_the_log_and_the_echo() {
        let path = std::env::temp_dir().join(format!("darner-preload-ui-test-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let file = Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&path).unwrap());
        let text = "2026-12-09T10:00:00.000000Z  INFO darner: hello\nError: creating C:/cache/shaders\n\nCaused by:\n";
        let mut echoed = 0;
        read_lines(text.as_bytes(), Some(&file), |_| echoed += 1);
        drop(file);
        let log = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(echoed, 4);
        assert_eq!(log.lines().count(), 4);
        assert_eq!(log.matches("INFO darner: hello").count(), 1);
        assert_eq!(log.matches("Error: creating C:/cache/shaders").count(), 1);
    }

    /// Realistic existing Alpha 2 style settings: picture and untested keys,
    /// comments, CRLF, BOM, unknown keys and an unrelated section.
    const ALPHA2_SETTINGS: &str = concat!(
        "\u{feff}; Alpha 2 user settings\r\n",
        "[picture]\r\n",
        "resolution = 3840x2160 ; chosen earlier\r\n",
        "upscaler = off\r\n",
        "upscaler_mode = native\r\n",
        "upscaler_sharpening = 0.3\r\n",
        "frame_generation = off\r\n",
        "frame_generator = fsr\r\n",
        "reflex = off\r\n",
        "ray_tracing = off\r\n",
        "ray_reconstruction = off\r\n",
        "rr_raw = off\r\n",
        "display_mode = windowed\r\n",
        "frame_rate = 30\r\n",
        "motion_blur = on\r\n",
        "unknown_picture_key = keep\r\n",
        "\r\n",
        "[untested]\r\n",
        "async_compute_enabled = off\r\n",
        "bvh_quality = low\r\n",
        "unknown_untested_key = keep\r\n",
        "\r\n",
        "[controller]\r\n",
        "bind_a = x\r\n",
    );

    fn model_with_alpha2() -> FirstRunModel {
        FirstRunModel::new(Some(ALPHA2_SETTINGS), &|_| None)
    }

    #[test]
    fn default_alpha2_model_has_nothing_selected_and_plans_no_change() {
        let model = model_with_alpha2();
        assert_eq!(model.preset, None);
        assert_eq!(model.derived(), None, "existing settings are Custom until a preset is chosen");
        assert!(!model.raw_shown(), "existing rr_raw = off");
        assert!(model.plan().settings.is_empty() && model.plan().menu.is_empty());
        assert_eq!(options_scene(&model).selected, None);
    }

    #[test]
    fn activating_a_preset_tile_is_idempotent_for_all_four_presets() {
        for (index, preset) in PresetId::ALL.into_iter().enumerate() {
            let mut model = model_with_alpha2();
            let part = OptionsPart::Preset(index);
            for attempt in 1..=3 {
                assert_eq!(activate_option(&mut model, part), OptionAction::Changed);
                assert_eq!(model.preset, Some(preset), "{preset:?} attempt {attempt}");
                assert_eq!(model.derived(), Some(preset), "{preset:?} attempt {attempt}");
                assert_eq!(options_scene(&model).selected, Some(index), "{preset:?} attempt {attempt}");
            }
            let plan = model.plan();
            assert!(!plan.settings.is_empty() && !plan.menu.is_empty(), "{preset:?} keeps its plan");
        }
    }

    #[test]
    fn repeated_activation_after_raw_override_reselects_the_named_preset() {
        let mut model = model_with_alpha2();
        let ultra = OptionsPart::Preset(3);
        assert_eq!(activate_option(&mut model, ultra), OptionAction::Changed);
        assert!(model.raw_shown(), "Ultra's own raw reflections are on");
        // Raw is changed by hand: derived state is Custom, the tile is unselected,
        // but the chosen preset's other values still apply.
        assert_eq!(activate_option(&mut model, OptionsPart::Raw), OptionAction::Changed);
        assert_eq!(model.derived(), None);
        assert_eq!(options_scene(&model).selected, None);
        assert!(!model.raw_shown());
        assert_eq!(model.plan().settings.get("upscaler").map(String::as_str), Some("dlss"));
        assert_eq!(model.plan().settings.get("rr_raw").map(String::as_str), Some("off"));
        // Activating the Ultra tile again re-selects the named preset (never clears it).
        for _ in 0..2 {
            assert_eq!(activate_option(&mut model, ultra), OptionAction::Changed);
            assert_eq!(model.derived(), Some(PresetId::Ultra));
            assert_eq!(options_scene(&model).selected, Some(3));
            assert!(model.raw_shown());
            assert_eq!(model.plan().settings.get("rr_raw").map(String::as_str), Some("on"));
        }
    }

    #[test]
    fn click_then_enter_or_space_keeps_ultra_selected() {
        let mut model = model_with_alpha2();
        // Click Ultra: the tile is activated and receives keyboard focus.
        assert_eq!(activate_option(&mut model, OptionsPart::Preset(3)), OptionAction::Changed);
        let focus = OptionsPart::Preset(3);
        // Return/Space on the focused tile activates it again: still Ultra.
        for _ in 0..2 {
            assert_eq!(activate_option(&mut model, focus), OptionAction::Changed);
            assert_eq!(model.derived(), Some(PresetId::Ultra));
            assert_eq!(options_scene(&model).selected, Some(3));
        }
        // A second click on the same tile is also idempotent.
        assert_eq!(activate_option(&mut model, OptionsPart::Preset(3)), OptionAction::Changed);
        assert_eq!(model.derived(), Some(PresetId::Ultra));
        assert_eq!(model.plan().settings.get("upscaler").map(String::as_str), Some("dlss"));
        assert_eq!(model.plan().settings.get("ray_reconstruction").map(String::as_str), Some("on"));
        assert_eq!(model.plan().settings.get("rr_raw").map(String::as_str), Some("on"));
    }

    #[test]
    fn tab_to_ultra_and_arrow_then_enter_or_space_keeps_ultra_selected() {
        let mut model = model_with_alpha2();
        let mut focus = OptionsPart::None;
        // Tab from nothing reaches the four tiles in visual order: 0,1,2,3.
        for expected in 0..4 {
            focus = focus_after_tab(focus);
            assert_eq!(focus, OptionsPart::Preset(expected));
        }
        // Enter selects the focused Ultra tile.
        assert_eq!(activate_option(&mut model, focus), OptionAction::Changed);
        assert_eq!(model.derived(), Some(PresetId::Ultra));
        // Return/Space again on the same tile keeps Ultra.
        assert_eq!(activate_option(&mut model, focus), OptionAction::Changed);
        assert_eq!(model.derived(), Some(PresetId::Ultra));
        // Left steps focus and selection together to PS5 Pro; Right returns to Ultra.
        focus = arrow_preset(&mut model, focus, true).unwrap();
        assert_eq!((focus, model.derived()), (OptionsPart::Preset(2), Some(PresetId::Ps5Pro)));
        focus = arrow_preset(&mut model, focus, false).unwrap();
        assert_eq!((focus, model.derived()), (OptionsPart::Preset(3), Some(PresetId::Ultra)));
        // Return/Space after the arrow selected Ultra: still Ultra, not Custom.
        for _ in 0..2 {
            assert_eq!(activate_option(&mut model, focus), OptionAction::Changed);
            assert_eq!(model.derived(), Some(PresetId::Ultra));
            assert_eq!(options_scene(&model).selected, Some(3));
        }
        // Arrows wrap through all four presets in both directions.
        assert_eq!(arrow_preset(&mut model, OptionsPart::Preset(3), false), Some(OptionsPart::Preset(0)));
        assert_eq!(model.derived(), Some(PresetId::SeriesS));
        assert_eq!(arrow_preset(&mut model, OptionsPart::Preset(0), true), Some(OptionsPart::Preset(3)));
        assert_eq!(model.derived(), Some(PresetId::Ultra));
        // Arrows on a non-preset control do nothing and change no selection.
        let before = model.clone();
        assert_eq!(arrow_preset(&mut model, OptionsPart::Raw, false), None);
        assert_eq!(model, before);
        // Tab continues past the tiles through Raw, Shortcut, Play, Quit and wraps.
        let mut tail = OptionsPart::Preset(3);
        for expected in [OptionsPart::Raw, OptionsPart::Shortcut, OptionsPart::Play, OptionsPart::Quit, OptionsPart::Preset(0)] {
            tail = focus_after_tab(tail);
            assert_eq!(tail, expected);
        }
    }

    #[test]
    fn quit_and_play_report_the_action_without_toggling_or_clearing_the_model() {
        let mut model = model_with_alpha2();
        assert_eq!(activate_option(&mut model, OptionsPart::Preset(3)), OptionAction::Changed);
        let chosen = model.clone();
        assert_eq!(activate_option(&mut model, OptionsPart::Play), OptionAction::Play);
        assert_eq!(model, chosen, "Play does not change the selections");
        assert_eq!(activate_option(&mut model, OptionsPart::Quit), OptionAction::Quit);
        assert_eq!(model, chosen, "Quit does not change the selections");
        // Out-of-range tile indices are ignored.
        let mut untouched = model_with_alpha2();
        let before = untouched.clone();
        assert_eq!(activate_option(&mut untouched, OptionsPart::Preset(4)), OptionAction::None);
        assert_eq!(untouched, before);
        // Shortcut is still an independent opt-in toggle.
        assert_eq!(activate_option(&mut model, OptionsPart::Shortcut), OptionAction::Changed);
        assert!(model.shortcut);
        assert_eq!(model.derived(), Some(PresetId::Ultra));
    }
}

#[cfg(test)]
mod demo {
    use super::*;

    /// `DARNER_PRELOAD_DEMO=<seconds>`: the window with a count that moves, to look at it.
    #[test]
    #[ignore = "opens a window; run with DARNER_PRELOAD_DEMO"]
    fn the_window_for_a_look() {
        let Some(secs) = std::env::var("DARNER_PRELOAD_DEMO").ok().and_then(|v| v.parse::<u64>().ok()) else { return };
        ENDED.store(false, Ordering::Relaxed);
        *lock(&PROGRESS) = Progress {
            step: 1,
            named: Some(Named { steps: 1, label: "preload.step.build", pipelines: None }),
            done: 21000,
            total: 83559,
            pace: [Instant::now().checked_sub(Duration::from_secs(640)).map(|when| (when, 0)), None],
            activity: Activity::Building,
            ..Progress::NEW
        };
        std::thread::spawn(move || {
            for _ in 0..secs * 4 {
                std::thread::sleep(Duration::from_millis(250));
                lock(&PROGRESS).done += 40;
            }
            ENDED.store(true, Ordering::Relaxed);
        });
        window::show();
    }
}
