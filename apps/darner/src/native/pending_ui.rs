//! Indica preparation/launch window for a queued save-management request.
//!
//! Shown only when a pending request exists at startup (normal launches stay no-prompt, even on
//! the fast path). The game applies the request before its session guard is acquired; this window
//! shows the queued state, then the applied outcome, the skipped-profile mismatch notice, or the
//! fail-closed failure with explicit "Discard pending and continue" / "Retry" / "Quit" choices.

use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use darner_core::i18n::{format as tr_format, text as tr};
use darner_hle::profiles::{self, Profile};

use crate::preload_draw::{PendingPart, PendingScene, PendingTone, Script};
use super::pending::{
    self, AppliedOutcome, FOLLOW_UP_CONTINUE, FOLLOW_UP_DISCARD, FOLLOW_UP_QUIT, FOLLOW_UP_RETRY, LaunchPhase, PendingAction,
    PendingRequest, PendingResult, ResultStatus,
};

pub(crate) enum Source {
    Invalid(String),
    Game { child: Child, request: PendingRequest },
}

pub(crate) enum WindowResult {
    Continue(Child),
    DiscardAndContinue,
    Retry,
    Quit,
    NoWindow(Option<Child>),
    /// The old game child could not be safely stopped before Retry/Discard/Quit; the caller
    /// must fail closed (no respawn, no clean quit as if nothing is running).
    ChildStopFailed(String),
}

pub(crate) enum FallbackDecision {
    DiscardAndContinue,
    Retry,
    Quit,
}

/// Everything the queued save request screen shows for one state.
#[derive(Clone, Debug)]
pub(crate) enum ViewData {
    Waiting { request: PendingRequest },
    Applied { request: PendingRequest, result: PendingResult },
    Mismatch { request: PendingRequest, result: PendingResult },
    Failed { request: Option<PendingRequest>, error: String, child_ended: bool, invalid: bool, discard_error: Option<String> },
}

fn heading(text: &str) -> String {
    if text.split_whitespace().count() <= 4 { text.to_uppercase() } else { text.to_owned() }
}

fn profile_label(profiles: &[Profile], id: &str, name: &str) -> String {
    if name.trim().is_empty() {
        pending::profile_display(profiles, id)
    } else {
        tr_format("save.profile_value", &[&name, &id])
    }
}

/// Builds the display scene from a queued/outcome state; shared by the window and previews.
pub(crate) fn scene(data: &ViewData, profiles: &[Profile], log: Option<&Path>) -> PendingScene {
    let log_text = log.map(|path| tr_format("preload.log", &[&path.display()])).unwrap_or_default();
    let script = Script::from_language(darner_core::i18n::language());
    let mut scene = PendingScene { log: log_text, script, ..PendingScene::default() };
    match data {
        ViewData::Waiting { request } => {
            scene.heading = heading(tr("save.launch.title_pending"));
            scene.hint = tr("save.launch.about_pending").to_owned();
            scene.status = tr("save.launch.status_pending").to_owned();
            scene.tone = PendingTone::Neutral;
            let profile = pending::profile_display(profiles, &request.profile_id);
            let queued = pending::format_timestamp(request.created_unix_ns);
            let action_line = match request.action {
                PendingAction::Backup => tr_format("save.launch.action_backup", &[&profile, &queued]),
                PendingAction::Restore => tr_format(
                    "save.launch.action_restore",
                    &[&request.backup_id.clone().unwrap_or_default(), &profile, &queued],
                ),
            };
            scene.lines = vec![
                action_line,
                tr(match request.action {
                    PendingAction::Backup => "save.launch.backup_note",
                    PendingAction::Restore => "save.launch.restore_note",
                })
                .to_owned(),
            ];
        }
        ViewData::Applied { request, result } => {
            scene.heading = heading(tr("save.launch.title_applied"));
            scene.hint = tr("save.launch.about_applied").to_owned();
            scene.status = tr("save.launch.status_applied").to_owned();
            scene.tone = PendingTone::Success;
            let _ = request;
            match &result.status {
                ResultStatus::Applied(AppliedOutcome::Backup(info)) => {
                    scene.lines = vec![tr_format("save.backup.ok", &[&pending::summary_text(info)])];
                }
                ResultStatus::Applied(AppliedOutcome::Restore { backup_id, files, bytes, pre_restore }) => {
                    scene.lines.push(tr_format("save.outcome.restored", &[files, &pending::format_size(*bytes), backup_id]));
                    scene.lines.push(match pre_restore {
                        Some(pre) => tr_format("save.outcome.pre_restore", &[&pending::summary_text(pre)]),
                        None => tr("save.outcome.no_pre_restore").to_owned(),
                    });
                }
                _ => {}
            }
            scene.primary = Some(tr("save.launch.continue").to_owned());
        }
        ViewData::Mismatch { request, result } => {
            scene.heading = heading(tr("save.launch.title_mismatch"));
            scene.hint = tr("save.launch.about_mismatch").to_owned();
            scene.status = tr("save.launch.status_mismatch").to_owned();
            scene.tone = PendingTone::Warning;
            let target = pending::profile_display(profiles, &request.profile_id);
            let (active_id, active_name) = match &result.status {
                ResultStatus::Mismatch { active_profile_id, active_profile_name } => (active_profile_id.as_str(), active_profile_name.as_str()),
                _ => (result.active_profile_id.as_str(), result.active_profile_name.as_str()),
            };
            let active = profile_label(profiles, active_id, active_name);
            let queued = pending::format_timestamp(request.created_unix_ns);
            let action_line = match request.action {
                PendingAction::Backup => tr_format("save.launch.action_backup", &[&target, &queued]),
                PendingAction::Restore => tr_format(
                    "save.launch.action_restore",
                    &[&request.backup_id.clone().unwrap_or_default(), &target, &queued],
                ),
            };
            scene.lines = vec![action_line, tr_format("save.launch.mismatch_detail", &[&target, &active])];
            scene.primary = Some(tr("save.launch.continue").to_owned());
        }
        ViewData::Failed { request, error, child_ended, invalid, discard_error } => {
            scene.heading = heading(tr("save.launch.title_failed"));
            scene.hint = tr("save.launch.about_failed").to_owned();
            scene.status = tr("save.launch.status_failed").to_owned();
            scene.tone = PendingTone::Warning;
            if *invalid {
                scene.lines.push(tr_format("save.launch.invalid_detail", &[error]));
            } else {
                if let Some(request) = request {
                    let profile = pending::profile_display(profiles, &request.profile_id);
                    let queued = pending::format_timestamp(request.created_unix_ns);
                    match request.action {
                        PendingAction::Backup => scene.lines.push(tr_format("save.launch.action_backup", &[&profile, &queued])),
                        PendingAction::Restore => scene.lines.push(tr_format(
                            "save.launch.action_restore",
                            &[&request.backup_id.clone().unwrap_or_default(), &profile, &queued],
                        )),
                    }
                }
                if *child_ended {
                    scene.lines.push(tr_format("save.launch.child_failed", &[error]));
                } else {
                    scene.lines.push(tr_format("save.launch.failure_detail", &[error]));
                }
            }
            if let Some(discard_error) = discard_error {
                scene.lines.push(tr_format("save.launch.discard_failed", &[discard_error]));
            }
            scene.note = tr("save.launch.failed_help").to_owned();
            scene.primary = Some(tr("save.launch.discard_continue").to_owned());
            scene.secondary = Some(tr("save.launch.retry").to_owned());
            scene.quit = Some(tr("save.launch.quit").to_owned());
        }
    }
    scene
}

struct Live {
    config_dir: PathBuf,
    profiles: Vec<Profile>,
    log_path: Option<PathBuf>,
    fallback_log: PathBuf,
    invalid_error: Option<String>,
    request: Option<PendingRequest>,
    child: Option<Child>,
    phase: Option<LaunchPhase>,
    discard_error: Option<String>,
}

static STATE: Mutex<Option<Live>> = Mutex::new(None);
static HOVER: AtomicU8 = AtomicU8::new(0);
static FOCUS: AtomicU8 = AtomicU8::new(0);
/// 0 open, 1 continue, 2 discard and continue, 3 retry, 4 quit.
static RESULT: AtomicU8 = AtomicU8::new(0);
static DARK_NOW: AtomicBool = AtomicBool::new(true);

fn encode(part: PendingPart) -> u8 {
    match part {
        PendingPart::None => 0,
        PendingPart::Primary => 1,
        PendingPart::Secondary => 2,
        PendingPart::Quit => 3,
    }
}

fn decode(code: u8) -> PendingPart {
    match code {
        1 => PendingPart::Primary,
        2 => PendingPart::Secondary,
        3 => PendingPart::Quit,
        _ => PendingPart::None,
    }
}

fn view_of(live: &Live) -> ViewData {
    if let Some(error) = &live.invalid_error {
        return ViewData::Failed {
            request: None,
            error: error.clone(),
            child_ended: false,
            invalid: true,
            discard_error: live.discard_error.clone(),
        };
    }
    let request = live.request.clone().expect("game state has a request");
    match live.phase.clone().unwrap_or(LaunchPhase::Waiting) {
        LaunchPhase::Waiting => ViewData::Waiting { request },
        LaunchPhase::Applied(result) => ViewData::Applied { request, result },
        LaunchPhase::Mismatch(result) => ViewData::Mismatch { request, result },
        LaunchPhase::Failed { error, child_ended } => ViewData::Failed {
            request: Some(request),
            error,
            child_ended,
            invalid: false,
            discard_error: live.discard_error.clone(),
        },
    }
}

fn scene_now() -> PendingScene {
    let guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let mut scene = match guard.as_ref() {
        Some(live) => scene(&view_of(live), &live.profiles, live.log_path.as_deref()),
        None => PendingScene::default(),
    };
    scene.hover = decode(HOVER.load(Ordering::Relaxed));
    scene.focus = decode(FOCUS.load(Ordering::Relaxed));
    scene
}

fn active_profile(profiles: &[Profile]) -> (String, String) {
    let wanted = std::env::var("DARNER_PROFILE").ok().map(|id| id.trim().to_owned()).filter(|id| !id.is_empty());
    let id = wanted.or_else(|| profiles.first().map(|profile| profile.id.clone())).unwrap_or_else(|| profiles::MAIN.to_owned());
    let name = profiles.iter().find(|profile| profile.id == id).map(|profile| profile.name.clone()).unwrap_or_else(|| "Player 1".to_owned());
    (id, name)
}

/// Polls the game's process and result/pending files; returns true when the displayed state changed.
fn poll_once() -> bool {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(live) = guard.as_mut() else { return false };
    if live.invalid_error.is_some() {
        return false;
    }
    if !matches!(live.phase, Some(LaunchPhase::Waiting) | None) {
        return false;
    }
    let Some(request) = live.request.clone() else { return false };
    let (exited, log_error) = match live.child.as_mut() {
        Some(child) => match child.try_wait() {
            Ok(Some(status)) => {
                let said = super::said(live.log_path.as_deref(), &live.fallback_log);
                let err = said
                    .as_ref()
                    .and_then(|(_, text)| super::cannot(text))
                    .unwrap_or_else(|| format!("exit status {status}"));
                (true, Some(err))
            }
            Ok(None) => (false, None),
            Err(error) => (true, Some(error.to_string())),
        },
        None => (false, None),
    };
    let game_begun = super::said(live.log_path.as_deref(), &live.fallback_log)
        .is_some_and(|(_, text)| text.contains(super::BEGINS));
    let active = active_profile(&live.profiles);
    let phase = pending::phase_from(&live.config_dir, &request, exited, game_begun, Some(active), log_error);
    if live.phase.as_ref() == Some(&phase) {
        return false;
    }
    live.phase = Some(phase.clone());
    true
}

fn try_discard_and_record() -> Result<(), String> {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(live) = guard.as_mut() else { return Err("no queued request state".into()) };
    let result = pending::clear_pending(&live.config_dir).and_then(|_| pending::clear_result(&live.config_dir));
    if let Err(error) = result {
        live.discard_error = Some(error.clone());
        return Err(error);
    }
    Ok(())
}

fn buttons_now() -> (bool, bool, bool) {
    let scene = scene_now();
    (scene.primary.is_some(), scene.secondary.is_some(), scene.quit.is_some())
}

fn activate(hwnd: windows_sys::Win32::Foundation::HWND, part: PendingPart) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow;
    let waiting = {
        let guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
        guard.as_ref().is_some_and(|live| live.invalid_error.is_none() && matches!(live.phase, Some(LaunchPhase::Waiting) | None))
    };
    if waiting {
        return false;
    }
    match part {
        PendingPart::Primary => {
            let failure = {
                let guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
                guard.as_ref().is_some_and(|live| live.invalid_error.is_some() || matches!(live.phase, Some(LaunchPhase::Failed { .. })))
            };
            if failure {
                if try_discard_and_record().is_err() {
                    // SAFETY: our window; redraw the updated failure text.
                    unsafe { windows_sys::Win32::Graphics::Gdi::InvalidateRect(hwnd, std::ptr::null(), 0) };
                    return false;
                }
                RESULT.store(FOLLOW_UP_DISCARD, Ordering::Relaxed);
            } else {
                RESULT.store(FOLLOW_UP_CONTINUE, Ordering::Relaxed);
            }
        }
        PendingPart::Secondary => RESULT.store(FOLLOW_UP_RETRY, Ordering::Relaxed),
        PendingPart::Quit => RESULT.store(FOLLOW_UP_QUIT, Ordering::Relaxed),
        PendingPart::None => return false,
    }
    // SAFETY: our window; WM_DESTROY ends the loop.
    unsafe { DestroyWindow(hwnd) };
    true
}

fn has_buttons() -> bool {
    let (primary, secondary, quit) = buttons_now();
    primary || secondary || quit
}

fn closed_choice() -> Option<u8> {
    let guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(live) = guard.as_ref() else { return None };
    if live.invalid_error.is_some() || matches!(live.phase, Some(LaunchPhase::Failed { .. })) {
        Some(FOLLOW_UP_QUIT)
    } else if matches!(live.phase, Some(LaunchPhase::Waiting) | None) {
        None
    } else {
        Some(FOLLOW_UP_CONTINUE)
    }
}

mod window {
    use super::{
        DARK_NOW, FOCUS, HOVER, PendingPart, RESULT, activate, closed_choice, decode, encode, has_buttons, poll_once, scene_now,
    };
    use crate::preload_draw::{DARK, HEIGHT, LIGHT, Theme, WIDTH};
    use std::sync::atomic::Ordering;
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

    // SAFETY: `dc` is a device context to draw into; `client` is its pixel size.
    unsafe fn paint(dc: HDC, client: &RECT) {
        let scale = (client.right.max(1) as f32 / WIDTH).max(0.1);
        let scene = scene_now();
        let theme = theme();
        // SAFETY: live GDI+ drawing on the caller's off-screen DC.
        unsafe {
            let mut g: *mut GpGraphics = std::ptr::null_mut();
            if GdipCreateFromHDC(dc, &mut g) == GpOk && !g.is_null() {
                crate::preload_draw::draw_pending(g, scale, &scene, theme);
                GdipDeleteGraphics(g);
            }
        }
    }

    fn hit_at(hwnd: HWND, x: i32, y: i32) -> PendingPart {
        let mut client: RECT = unsafe { std::mem::zeroed() };
        // SAFETY: `hwnd` is our window; `client` is a live local.
        unsafe { GetClientRect(hwnd, &mut client) };
        let scale = (client.right.max(1) as f32 / WIDTH).max(0.1);
        let scene = scene_now();
        crate::preload_draw::pending_hit_test(&scene, x as f32 / scale, y as f32 / scale)
    }

    fn tab_order() -> Vec<PendingPart> {
        let scene = scene_now();
        let mut order = Vec::new();
        if scene.primary.is_some() {
            order.push(PendingPart::Primary);
        }
        if scene.secondary.is_some() {
            order.push(PendingPart::Secondary);
        }
        if scene.quit.is_some() {
            order.push(PendingPart::Quit);
        }
        order
    }

    unsafe extern "system" fn proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let point = || ((lparam & 0xFFFF) as i16 as i32, (lparam >> 16 & 0xFFFF) as i16 as i32);
        // SAFETY: standard window-procedure calls; the DC/bitmap/GDI+ objects are created and
        // released within each paint; null RECT means the whole client area.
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
                    if poll_once() {
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    0
                }
                WM_MOUSEMOVE => {
                    let (x, y) = point();
                    let over = hit_at(hwnd, x, y);
                    if HOVER.swap(encode(over), Ordering::Relaxed) != encode(over) {
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    0
                }
                WM_LBUTTONUP => {
                    let (x, y) = point();
                    let pressed = hit_at(hwnd, x, y);
                    if pressed != PendingPart::None && activate(hwnd, pressed) {
                        return 0;
                    }
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                    0
                }
                WM_KEYDOWN => {
                    const VK_TAB: usize = 0x09;
                    const VK_RETURN: usize = 0x0D;
                    const VK_SPACE: usize = 0x20;
                    const VK_ESCAPE: usize = 0x1B;
                    let key = wparam as usize;
                    if key == VK_TAB {
                        let order = tab_order();
                        if order.is_empty() {
                            return 0;
                        }
                        let current = decode(FOCUS.load(Ordering::Relaxed));
                        let next = match order.iter().position(|&part| part == current) {
                            Some(pos) => order[(pos + 1) % order.len()],
                            None => order[0],
                        };
                        if FOCUS.swap(encode(next), Ordering::Relaxed) != encode(next) {
                            InvalidateRect(hwnd, std::ptr::null(), 0);
                        }
                        0
                    } else if key == VK_RETURN || key == VK_SPACE {
                        let focused = decode(FOCUS.load(Ordering::Relaxed));
                        if focused != PendingPart::None && activate(hwnd, focused) {
                            return 0;
                        }
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                        0
                    } else if key == VK_ESCAPE && has_buttons() {
                        if let Some(choice) = closed_choice() {
                            RESULT.store(choice, Ordering::Relaxed);
                            DestroyWindow(hwnd);
                        }
                        0
                    } else {
                        DefWindowProcW(hwnd, message, wparam, lparam)
                    }
                }
                WM_SETTINGCHANGE if darner_hle::modules::theme::is_setting_change(lparam) => {
                    follow_system(hwnd);
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                    0
                }
                WM_CLOSE => {
                    if let Some(choice) = closed_choice() {
                        RESULT.store(choice, Ordering::Relaxed);
                        DestroyWindow(hwnd);
                    }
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

    /// Shows the window and returns once an action was chosen (or the window could not be made).
    pub(super) fn show() -> bool {
        // SAFETY: a window of our own class on this thread, with its message loop.
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let class = wide("IndicaPendingSave");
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
            let title = wide(&crate::preload_ui::window_title());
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
                return false;
            }
            follow_system(hwnd);
            SetTimer(hwnd, 1, 120, None);
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            true
        }
    }
}

/// Shows the queued request window for one launch attempt and returns the player's choice.
pub(crate) fn run(
    config_dir: PathBuf,
    source: Source,
    profiles_data: Option<&Path>,
    log_path: Option<&Path>,
    fallback_log: &Path,
) -> WindowResult {
    let profiles = profiles_data.map(profiles::load).unwrap_or_default();
    let live = match source {
        Source::Invalid(error) => Live {
            config_dir,
            profiles,
            log_path: log_path.map(Path::to_path_buf),
            fallback_log: fallback_log.to_path_buf(),
            invalid_error: Some(error),
            request: None,
            child: None,
            phase: None,
            discard_error: None,
        },
        Source::Game { child, request } => Live {
            config_dir,
            profiles,
            log_path: log_path.map(Path::to_path_buf),
            fallback_log: fallback_log.to_path_buf(),
            invalid_error: None,
            request: Some(request),
            child: Some(child),
            phase: Some(LaunchPhase::Waiting),
            discard_error: None,
        },
    };
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(live);
    // Like the preparation window, no control is focused on open: the player tabs to a button
    // or clicks it, so an Enter meant for another window cannot discard a queued request.
    HOVER.store(0, Ordering::Relaxed);
    FOCUS.store(0, Ordering::Relaxed);
    RESULT.store(0, Ordering::Relaxed);
    let made = window::show();
    let code = RESULT.load(Ordering::Relaxed);
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let mut child = guard.as_mut().and_then(|live| live.child.take());
    *guard = None;
    drop(guard);
    if !made {
        return WindowResult::NoWindow(child);
    }
    // Continue (applied/mismatch) leaves the child for the normal watch. Retry, Discard and
    // continue, and Quit must not return while the old game process is still running: wait for
    // its exit (bounded) and/or terminate it and observe the exit before the supervisor may
    // respawn or exit. An unknown action code is treated like Quit and cleaned the same way.
    if let Err(error) = pending::prepare_follow_up(code, child.as_mut(), pending::ChildStopPolicy::PRODUCTION, |tick| {
        std::thread::sleep(tick)
    }) {
        return WindowResult::ChildStopFailed(error);
    }
    match code {
        FOLLOW_UP_CONTINUE => match child {
            Some(child) => WindowResult::Continue(child),
            None => WindowResult::Quit,
        },
        FOLLOW_UP_DISCARD => WindowResult::DiscardAndContinue,
        FOLLOW_UP_RETRY => WindowResult::Retry,
        _ => WindowResult::Quit,
    }
}

#[cfg(windows)]
fn message_box(text: &str, flags: u32) -> i32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (text, title) = (wide(text), wide(&crate::preload_ui::window_title()));
    // SAFETY: both strings end with a nul and live through the call; no owner window.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), flags | MB_TOPMOST | MB_SETFOREGROUND) }
}

/// Fallback notice when the preparation/launch window cannot be created (success/mismatch).
pub(crate) fn fallback_notice(scene: &PendingScene) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK};
    let mut text = format!("{}\n{}\n\n{}", scene.heading, scene.status, scene.lines.join("\n"));
    if !scene.note.is_empty() {
        text.push_str("\n\n");
        text.push_str(&scene.note);
    }
    let _ = message_box(&text, MB_OK | MB_ICONINFORMATION);
}

/// Fallback choice when the preparation/launch window cannot be created (failure/invalid).
pub(crate) fn fallback_decision(scene: &PendingScene) -> FallbackDecision {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_YESNOCANCEL};
    let mut base = format!("{}\n{}\n\n{}", scene.heading, scene.status, scene.lines.join("\n"));
    if !scene.note.is_empty() {
        base.push_str("\n\n");
        base.push_str(&scene.note);
    }
    let text = tr_format("save.launch.fallback_choices", &[&base]);
    fallback_decision_for_box(message_box(&text, MB_YESNOCANCEL | MB_ICONWARNING))
}

/// Maps a MessageBox result to a fallback decision (testable without opening a box).
pub(crate) fn fallback_decision_for_box(answer: i32) -> FallbackDecision {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDNO, IDYES};
    match answer {
        IDYES => FallbackDecision::DiscardAndContinue,
        IDNO => FallbackDecision::Retry,
        IDCANCEL => FallbackDecision::Quit,
        _ => FallbackDecision::Quit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::pending::{AppliedOutcome, BackupSummary, PendingAction, PendingRequest, PendingResult, ResultStatus};

    fn profiles() -> Vec<Profile> {
        vec![
            Profile { id: "main".into(), colour: 0, name: "Player 1".into() },
            Profile { id: "p2".into(), colour: 1, name: "Player 2".into() },
        ]
    }

    fn backup_request() -> PendingRequest {
        PendingRequest { profile_id: "main".into(), action: PendingAction::Backup, backup_id: None, created_unix_ns: 1_790_000_000_000_000_000 }
    }

    fn restore_request() -> PendingRequest {
        PendingRequest {
            profile_id: "main".into(),
            action: PendingAction::Restore,
            backup_id: Some("manual-0123456789abcdef".into()),
            created_unix_ns: 1_790_000_000_000_000_000,
        }
    }

    fn restore_result() -> PendingResult {
        PendingResult {
            profile_id: "main".into(),
            action: PendingAction::Restore,
            backup_id: Some("manual-0123456789abcdef".into()),
            created_unix_ns: 1_790_000_000_000_000_000,
            active_profile_id: "main".into(),
            active_profile_name: "Player 1".into(),
            status: ResultStatus::Applied(AppliedOutcome::Restore {
                backup_id: "manual-0123456789abcdef".into(),
                files: 9,
                bytes: 8_752,
                pre_restore: Some(BackupSummary {
                    id: "pre-restore-0123456789".into(),
                    files: 9,
                    bytes: 8_700,
                    created_unix_ns: 1_790_000_000_100_000_000,
                    pinned: false,
                }),
            }),
        }
    }

    fn backup_result() -> PendingResult {
        PendingResult {
            profile_id: "main".into(),
            action: PendingAction::Backup,
            backup_id: None,
            created_unix_ns: 1_790_000_000_000_000_000,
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

    fn mismatch_result() -> PendingResult {
        PendingResult {
            profile_id: "p2".into(),
            action: PendingAction::Restore,
            backup_id: Some("manual-0123456789abcdef".into()),
            created_unix_ns: 1_790_000_000_000_000_000,
            active_profile_id: "main".into(),
            active_profile_name: "Player 1".into(),
            status: ResultStatus::Mismatch { active_profile_id: "main".into(), active_profile_name: "Player 1".into() },
        }
    }

    #[test]
    fn pending_scene_covers_queued_applied_mismatch_failure_and_buttons() {
        let profiles = profiles();
        darner_core::i18n::in_english(|| {
            let waiting = scene(&ViewData::Waiting { request: backup_request() }, &profiles, None);
            assert_eq!(waiting.heading, "QUEUED SAVE REQUEST");
            assert_eq!(waiting.status, "Waiting for the game to apply the queued request...");
            assert_eq!(waiting.tone, PendingTone::Neutral);
            assert!(waiting.lines[0].contains("Queued backup for Player 1 (main)"), "{:?}", waiting.lines);
            assert!(waiting.lines[1].contains("not unsaved in-memory state"), "{:?}", waiting.lines);
            assert!(waiting.primary.is_none() && waiting.secondary.is_none() && waiting.quit.is_none());

            let waiting_restore = scene(&ViewData::Waiting { request: restore_request() }, &profiles, None);
            assert!(waiting_restore.lines[0].contains("manual-0123456789abcdef"), "{:?}", waiting_restore.lines);
            assert!(waiting_restore.lines[1].contains("pre-restore backup"), "{:?}", waiting_restore.lines);

            let applied = scene(&ViewData::Applied { request: restore_request(), result: restore_result() }, &profiles, None);
            assert_eq!(applied.heading, "SAVE REQUEST APPLIED");
            assert_eq!(applied.status, "Applied");
            assert_eq!(applied.tone, PendingTone::Success);
            assert!(applied.lines[0].contains("Restore complete: 9 files, 8.5 KiB, from backup manual-0123456789abcdef."), "{:?}", applied.lines);
            assert!(applied.lines[1].contains("Pre-restore backup created first:"), "{:?}", applied.lines);
            assert_eq!(applied.primary.as_deref(), Some("Continue"));
            assert!(applied.secondary.is_none() && applied.quit.is_none());

            let applied_backup = scene(&ViewData::Applied { request: backup_request(), result: backup_result() }, &profiles, None);
            assert!(applied_backup.lines[0].starts_with("Manual backup created:"), "{:?}", applied_backup.lines);
            assert!(applied_backup.lines[0].contains("manual-0123456789abcdef"), "{:?}", applied_backup.lines);

            let mismatch_req = PendingRequest { profile_id: "p2".into(), ..restore_request() };
            let mismatch = scene(&ViewData::Mismatch { request: mismatch_req, result: mismatch_result() }, &profiles, None);
            assert_eq!(mismatch.heading, "QUEUED SAVE REQUEST SKIPPED");
            assert_eq!(mismatch.status, "Skipped — another profile is playing");
            assert_eq!(mismatch.tone, PendingTone::Warning);
            assert!(mismatch.lines[0].contains("Player 2 (p2)"), "{:?}", mismatch.lines);
            assert!(mismatch.lines[1].contains("Queued for Player 2 (p2), but Player 1 (main) is playing"), "{:?}", mismatch.lines);
            assert!(mismatch.lines[1].contains("F10"), "{:?}", mismatch.lines);
            assert_eq!(mismatch.primary.as_deref(), Some("Continue"));

            let failed = scene(
                &ViewData::Failed {
                    request: Some(restore_request()),
                    error: "a game session is active; save restore refused".into(),
                    child_ended: false,
                    invalid: false,
                    discard_error: None,
                },
                &profiles,
                Some(Path::new(r"C:\root\logs\indica-play.log")),
            );
            assert_eq!(failed.heading, "QUEUED SAVE REQUEST FAILED");
            assert_eq!(failed.status, "Failed — launch stopped");
            assert!(failed.lines.iter().any(|line| line.contains("Error: a game session is active; save restore refused")), "{:?}", failed.lines);
            assert!(failed.note.contains("Retry applies the queued request again"), "{}", failed.note);
            assert_eq!(failed.primary.as_deref(), Some("Discard pending and continue"));
            assert_eq!(failed.secondary.as_deref(), Some("Retry"));
            assert_eq!(failed.quit.as_deref(), Some("Quit"));
            assert!(failed.log.contains("indica-play.log"), "{}", failed.log);

            let child_ended = scene(
                &ViewData::Failed {
                    request: Some(backup_request()),
                    error: "no card".into(),
                    child_ended: true,
                    invalid: false,
                    discard_error: None,
                },
                &profiles,
                None,
            );
            assert!(child_ended.lines.iter().any(|line| line.contains("The game ended before reporting an outcome for the queued request: no card")), "{:?}", child_ended.lines);

            let invalid = scene(
                &ViewData::Failed {
                    request: None,
                    error: "unsupported version 2".into(),
                    child_ended: false,
                    invalid: true,
                    discard_error: Some("access denied".into()),
                },
                &profiles,
                None,
            );
            assert!(invalid.lines.iter().any(|line| line.contains("The queued request could not be read safely: unsupported version 2")), "{:?}", invalid.lines);
            assert!(invalid.lines.iter().any(|line| line.contains("Could not discard the queued request: access denied")), "{:?}", invalid.lines);
            assert_eq!(invalid.primary.as_deref(), Some("Discard pending and continue"));
        });
    }

    #[test]
    fn waiting_close_is_ignored_and_terminal_close_choices_match_action_codes() {
        let request = backup_request();
        let live = |invalid_error: Option<String>, phase: Option<LaunchPhase>| Live {
            config_dir: PathBuf::from("unused"),
            profiles: profiles(),
            log_path: None,
            fallback_log: PathBuf::from("unused.log"),
            invalid_error,
            request: Some(request.clone()),
            child: None,
            phase,
            discard_error: None,
        };
        // Waiting: close/escape is ignored (no buttons, no accidental continue/quit).
        *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(live(None, Some(LaunchPhase::Waiting)));
        assert_eq!(closed_choice(), None);
        // Applied/mismatch: close/escape acts as Continue (child goes to watch).
        let result = restore_result();
        *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(live(None, Some(LaunchPhase::Applied(result.clone()))));
        assert_eq!(closed_choice(), Some(FOLLOW_UP_CONTINUE));
        *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(live(None, Some(LaunchPhase::Mismatch(result))));
        assert_eq!(closed_choice(), Some(FOLLOW_UP_CONTINUE));
        // Failure: close/escape acts as Quit (after child cleanup in run()).
        *STATE.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(live(None, Some(LaunchPhase::Failed { error: "replaced".into(), child_ended: false })));
        assert_eq!(closed_choice(), Some(FOLLOW_UP_QUIT));
        *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(live(Some("bad pending".into()), None));
        assert_eq!(closed_choice(), Some(FOLLOW_UP_QUIT));
        *STATE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    #[test]
    fn fallback_box_answers_map_to_discard_retry_quit() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDNO, IDYES};
        assert!(matches!(fallback_decision_for_box(IDYES), FallbackDecision::DiscardAndContinue));
        assert!(matches!(fallback_decision_for_box(IDNO), FallbackDecision::Retry));
        assert!(matches!(fallback_decision_for_box(IDCANCEL), FallbackDecision::Quit));
        assert!(matches!(fallback_decision_for_box(0), FallbackDecision::Quit));
    }

    /// Offline CPU previews of the actual queued save request window. Runs only when
    /// `INDICA_SAVE_WORKFLOW_PREVIEW_DIR` is set (test-only, GDI+ CPU path).
    #[test]
    fn render_pending_window_previews_when_requested() {
        let Some(dir) = std::env::var_os("INDICA_SAVE_WORKFLOW_PREVIEW_DIR") else { return };
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        darner_core::i18n::initialize(Some("en"));
        let profiles = profiles();
        let states: Vec<(&str, ViewData, bool)> = vec![
            ("pending-window-queued-backup", ViewData::Waiting { request: backup_request() }, true),
            ("pending-window-applied-restore", ViewData::Applied { request: restore_request(), result: restore_result() }, true),
            ("pending-window-applied-backup", ViewData::Applied { request: backup_request(), result: backup_result() }, false),
            (
                "pending-window-mismatch",
                ViewData::Mismatch { request: PendingRequest { profile_id: "p2".into(), ..restore_request() }, result: mismatch_result() },
                true,
            ),
            (
                "pending-window-failure-discard-retry-quit",
                ViewData::Failed {
                    request: Some(restore_request()),
                    error: "a game session is active; save restore refused".into(),
                    child_ended: false,
                    invalid: false,
                    discard_error: None,
                },
                true,
            ),
            (
                "pending-window-invalid",
                ViewData::Failed {
                    request: None,
                    error: "unsupported version 2".into(),
                    child_ended: false,
                    invalid: true,
                    discard_error: None,
                },
                true,
            ),
        ];
        let render = |name: &str, scene: &PendingScene, width: u32, height: u32| {
            let scale = width as f32 / crate::preload_draw::WIDTH;
            assert!((crate::preload_draw::HEIGHT * scale - height as f32).abs() < 0.01);
            // SAFETY: the preview harness calls the real GDI+ drawing on a CPU bitmap.
            let bitmap = unsafe { crate::preload_draw::render_pending_bitmap(scale, scene, &crate::preload_draw::DARK) }.expect("GDI+ render");
            let path = dir.join(format!("{name}-{height}p.png"));
            let saved = unsafe { crate::preload_draw::save_png(bitmap, &path) };
            unsafe { crate::preload_draw::dispose_bitmap(bitmap) };
            assert!(saved, "saved {}", path.display());
        };
        for (name, view, both) in &states {
            let mut scene = scene(view, &profiles, None);
            scene.hover = PendingPart::None;
            scene.focus = PendingPart::None;
            render(name, &scene, 2560, 1440);
            if *both {
                render(name, &scene, 1280, 720);
            }
        }
        darner_core::i18n::initialize(None);
    }
}
