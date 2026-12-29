//! Panels of ours over the picture (`docs/PC_RENDER.md`, "Panels"): how the game runs (F3, F9: [`overlay`]) and the player's settings (F1, or F10).
//!
//! A thread of its own has them. The settings are Darner's menu ([`f1`]). The thread hears the keys from the window, reads the pads, does what the
//! player wants, and paints a panel anew when something on it has changed. The renderer asks with every picture what lies over it: a look at one number as long as nothing does.
pub(crate) mod awards;
mod awards_glyphs;
pub(crate) mod building;
mod f1;
pub(crate) use f1::{benchmark_goes_on, set_by_rows};
pub(crate) use f1::base::folders::home as darner_folder;
pub(crate) use f1::base::rig::{on_wine, windows_build};
mod figures;
mod limits;
mod load;
mod notice;
mod overlay;
/// Has the log say what the card itself does (`overlay/temps.rs`).
pub(crate) use overlay::temps::for_the_log as card_in_the_log;
mod page;
mod paint;
pub(crate) mod theme;
pub(crate) mod waiting;

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::*};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use darner_input::{Asked, mnk, pad};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VSC_TO_VK_EX, MapVirtualKeyW};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClientRect, HTCLIENT, IDC_ARROW, LoadCursorW, SetCursor, WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_MOUSEWHEEL, WM_SETCURSOR, WM_SYSCHAR, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::{render, rows, screenshot, settings};
use crate::achievements::page::{self as awards_page, Go};
use figures::Figures;
use load::Load;
use notice::Notices;
pub(crate) use notice::{achievement as achievement_unlocked, brief, lasting as lasting_notice, show as notice};
use page::Page;

/// A panel as it lies over a picture.
pub(crate) struct Pane {
    /// Its upper left corner in the picture.
    pub(crate) at: [u32; 2],
    pub(crate) size: [u32; 2],
    /// Row by row: blue in the lowest byte, green, red, and how much it covers. The colours are multiplied by that.
    pub(crate) texels: Vec<u32>,
}

/// The menu is open, or what closed it is still held.
static OPEN: AtomicBool = AtomicBool::new(false);
/// How much there is of the figures: off, FPS-only line, compact card, or full stats.
static FIGURES: AtomicU8 = AtomicU8::new(0);
/// F9's four performance-overlay states (session-only cycle Off -> FPS-only -> Compact -> Full -> Off).
const FIGURES_OFF: u8 = 0;
const FIGURES_FPS_ONLY: u8 = 1;
const FIGURES_COMPACT: u8 = 2;
const FIGURES_FULL: u8 = 3;

fn shows_card(figures: u8) -> bool {
    matches!(figures, FIGURES_COMPACT | FIGURES_FULL)
}

fn shows_fps_only(figures: u8, fps_line: bool) -> bool {
    figures == FIGURES_FPS_ONLY && fps_line
}
/// The size of the pictures the panels lie over: width, height.
static PICTURE: AtomicU64 = AtomicU64::new(0);
/// Something lies over them.
static ANY: AtomicBool = AtomicBool::new(false);
static PANES: Mutex<Vec<Arc<Pane>>> = Mutex::new(Vec::new());
static THREAD: OnceLock<Sender<Event>> = OnceLock::new();

/// What the thread hears of.
enum Event {
    /// The menu was opened or closed, there are more or fewer figures, or the picture has another size.
    Changed,
    /// A key went down or up.
    Key { vk: u8, down: bool },
    /// The player's input method has finished these words.
    Text(String),
    /// A pad asks for the menu, or to have it closed.
    Menu,
    /// The window is no longer in front: no key is held any more as far as it hears.
    Away,
    /// The achievements' page is to be looked at again.
    Page,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

fn tell(event: Event) {
    if let Some(thread) = THREAD.get() {
        let _ = thread.send(event);
    }
}

/// Something that a panel shows was turned on or off elsewhere.
pub(crate) fn changed() {
    tell(Event::Changed);
}

/// The F9 performance overlay's starting state from `DARNER_PERF_OVERLAY` (or the F10 menu's startup preference).
/// Legacy values stay compatible: `0`/`off` -> Off; `mini`/`small`/`simple` -> Compact card; `1`/`medium`/`full`
/// (and any other legacy value) -> Full stats. The new explicit FPS-only state accepts `fps`/`fps_only`/`fps-only`/
/// `fps only`/`line`/`only`/`rate`; `compact` is accepted as an explicit Compact spelling.
fn figures_from_start(value: Option<&str>) -> u8 {
    match value.unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "" | "0" | "off" => FIGURES_OFF,
        "fps" | "fps_only" | "fps-only" | "fps only" | "line" | "only" | "rate" => FIGURES_FPS_ONLY,
        "compact" | "mini" | "small" | "simple" => FIGURES_COMPACT,
        _ => FIGURES_FULL,
    }
}

/// F9's cycle: Off -> FPS only -> Compact -> Full -> Off (session-only; no persistence and no native capture).
fn next_figures(current: u8) -> u8 {
    match current {
        FIGURES_OFF => FIGURES_FPS_ONLY,
        FIGURES_FPS_ONLY => FIGURES_COMPACT,
        FIGURES_COMPACT => FIGURES_FULL,
        _ => FIGURES_OFF,
    }
}

/// Begins the thread that has the panels. Without it there are none, and the game runs as well.
pub fn install() {
    let (say, heard) = channel();
    match std::thread::Builder::new().name("pc-panels".into()).spawn(move || Panels::default().run(&heard)) {
        Ok(_) => _ = THREAD.set(say),
        Err(e) => tracing::warn!("panels: there are none: {e}"),
    }
    let begins = std::env::var("DARNER_PERF_OVERLAY").ok();
    let figures = figures_from_start(begins.as_deref());
    FIGURES.store(figures, Relaxed);
    if shows_card(figures) || shows_fps_only(figures, rows::fps_line()) || rows::limits() || notice::waits() {
        tell(Event::Changed);
    }
}

/// What this PC is, in a line for the log.
pub(crate) fn pc() -> String {
    let mut memory = windows_sys::Win32::System::SystemInformation::MEMORYSTATUSEX { dwLength: 64, ..Default::default() };
    // SAFETY: a structure of the size it says.
    unsafe { windows_sys::Win32::System::SystemInformation::GlobalMemoryStatusEx(&mut memory) };
    let gib = |bytes: u64| bytes as f64 / f64::from(1 << 30);
    let windows = f1::base::rig::windows_build().map_or("?".into(), |build| build.to_string());
    let (all, free, kept) = (gib(memory.ullTotalPhys), gib(memory.ullAvailPhys), gib(memory.ullTotalPageFile));
    format!("{}; {all:.1} GiB of memory, {free:.1} free, {kept:.1} with the page file; Windows build {windows}", overlay::pc())
}

/// The menu or the achievements' page is open: pads, keys and the mouse are its own.
pub fn open() -> bool {
    OPEN.load(Relaxed) || awards_page::is_open()
}

/// Whether there is anybody to paint panels and to close them again.
pub(crate) fn there_are_any() -> bool {
    THREAD.get().is_some()
}

/// Opens the menu.
pub(crate) fn open_menu() {
    if there_are_any() {
        // (The thread opens it, as for the pad's combination.)
        if !OPEN.load(Relaxed) {
            tell(Event::Menu);
        }
    }
}

/// The same, with closing the game chosen.
pub(crate) fn open_menu_to_quit() {
    if there_are_any() && !OPEN.load(Relaxed) {
        f1::asks_to_quit();
        tell(Event::Menu);
    }
}

/// The achievements' page was opened, or shows something else.
pub(crate) fn page_changed() {
    tell(Event::Page);
}

fn more_figures() {
    FIGURES.store(next_figures(FIGURES.load(Relaxed)), Relaxed);
    tell(Event::Changed);
}

/// What an option of the trainer's did that a key or a pad's buttons asked for, over the picture.
pub(crate) fn trainer_ran(what: &str) {
    notice::brief(what);
}

/// Does what the player asked with a pad.
pub(crate) fn asked(what: Asked) {
    match what {
        // (Without the thread nobody would close it again.)
        Asked::Menu if THREAD.get().is_some() => tell(Event::Menu),
        Asked::Figures => more_figures(),
        Asked::FirstPerson => settings::change_first_person(),
        Asked::Screenshot => screenshot::take(),
        Asked::Trainer(name) if crate::trainer::action_index(name).is_some() => {
            crate::trainer::action_index(name).into_iter().for_each(|i| trainer_ran(&crate::trainer::rows::run(i)));
        }
        Asked::Menu | Asked::Trainer(_) => tracing::warn!("panels: {what:?} was asked for, which is not here"),
    }
}

/// What lies over a picture of this size.
pub(crate) fn over(size: [u32; 2]) -> Vec<Arc<Pane>> {
    let picture = u64::from(size[0]) << 32 | u64::from(size[1]);
    if PICTURE.load(Relaxed) != picture {
        PICTURE.store(picture, Relaxed);
        tell(Event::Changed);
    }
    if ANY.load(Acquire) { lock(&PANES).clone() } else { Vec::new() }
}

/// The menu reads what the player chose in it. (`settings`: the file they are in, which has been read.)
/// This startup boundary also resolves the persisted trainer preference through
/// the fail-closed production gate and applies the active trainer.
pub fn load(settings: std::path::PathBuf) {
    crate::optional_mods::load_menu_preferences(&settings);
    match crate::optional_mods::roots_from_settings(&settings) {
        Some(roots) => {
            let preference = crate::optional_mods::trainer_preference_from_settings_file(&settings);
            let _ = crate::optional_mods::apply_production_preference(&roots, preference);
        }
        None => tracing::warn!("optional mods: settings path is outside an isolated root; keeping fail-closed Native trainer"),
    }
    f1::load(settings);
}

/// Whether a keydown message routes to the Kerosene menu. Only ordinary
/// WM_KEYDOWN is taken; WM_SYSKEYDOWN (including Alt+F4 / system chords) is
/// never swallowed by the plugin menu route.
pub(crate) fn kerosene_menu_key_message(message: u32, wparam: usize, active: crate::optional_mods::ActiveTrainer, menu_key: u8) -> bool {
    message == WM_KEYDOWN
        && u8::try_from(wparam).ok().is_some_and(|vk| {
            crate::optional_mods::route_trainer_key(active, vk, menu_key, false) == crate::optional_mods::KeyRoute::KeroseneMenu
        })
}

/// A message for the game's window. True: it was for a panel, and Windows has nothing more to do with it.
pub(crate) fn message(message: u32, wparam: usize, lparam: isize) -> bool {
    const F1: usize = 0x70;
    const F2: usize = 0x71;
    const F3: usize = 0x72;
    const F9: usize = 0x78;
    const F10: usize = 0x79;
    const STILL_DOWN: isize = 1 << 30;
    const IN_THE_MAKING: usize = 0xE5;
    if THREAD.get().is_none() {
        return false;
    }
    // (The input method has the key: what comes of it is [`typed`]. When it goes up it is an ordinary one.)
    if message == WM_KEYDOWN && wparam == IN_THE_MAKING {
        return open();
    }
    let again = lparam & STILL_DOWN != 0;
    let key = |down| tell(Event::Key { vk: which(wparam, lparam), down });
    // (While the menu waits for a key, any may be it.)
    let ours = !mnk::capturing_rebind();
    match message {
        // Optional plugin menu key (Kerosene active): one action per press, repeats swallowed without a second action.
        // Ordinary WM_KEYDOWN only: Alt+F4/WM_SYSKEYDOWN stays a Windows system chord.
        WM_KEYDOWN
            if ours
                && kerosene_menu_key_message(
                    message,
                    wparam,
                    crate::optional_mods::active_trainer(),
                    crate::optional_mods::kerosene_menu_key(),
                ) =>
        {
            if !again {
                crate::optional_mods::kerosene_menu_action();
            }
            true
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if ours && wparam == F2 => {
            if !again {
                rows::turn_limits();
            }
            true
        }
        // F4 is reserved for Kerosene: handled only by the KeroseneMenu arm above when active and
        // configured for F4 (or a custom menu key). It has no native FPS toggle/fallback action.
        WM_KEYDOWN | WM_SYSKEYDOWN if ours && wparam == F9 => {
            if !again {
                more_figures();
            }
            true
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if ours && wparam == F3 => {
            if !again {
                FIGURES.store(overlay::shown_or_not(FIGURES.load(Relaxed)), Relaxed);
                tell(Event::Changed);
            }
            true
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if ours && screenshot::is_key(wparam) => {
            if !again {
                screenshot::take();
            }
            true
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if open() || matches!(wparam, F1 | F10) => {
            if !again {
                key(true);
            }
            true
        }
        WM_KEYUP | WM_SYSKEYUP if open() || matches!(wparam, F1 | F2 | F3 | F9 | F10) => {
            key(false);
            true
        }
        WM_CHAR | WM_SYSCHAR => open(),
        // (The game has its cursor hidden. The low half says what part of the window the mouse is over.)
        WM_SETCURSOR if open() && lparam as u16 == HTCLIENT as u16 => {
            // SAFETY: Windows' own arrow, on the window's thread.
            unsafe { SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_ARROW)) };
            true
        }
        WM_KILLFOCUS => {
            tell(Event::Away);
            false
        }
        _ => false,
    }
}

/// Words the player's input method has finished, for the box that takes text.
pub(crate) fn typed(text: String) {
    if open() {
        tell(Event::Text(text));
    }
}

/// The mouse over the game's window: its clicks and its wheel are the menu's while that is open.
pub(crate) fn pointer(window: HWND, message: u32, wparam: usize, lparam: isize) {
    if !open() {
        return;
    }
    use f1::base::mouse;
    match message {
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let at = (i32::from(lparam as u16 as i16), i32::from((lparam >> 16) as u16 as i16));
            let mut inside = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            // SAFETY: a plain question about the window whose message this is.
            if unsafe { GetClientRect(window, &mut inside) } != 0 {
                mouse::clicked((at, (inside.right, inside.bottom)));
            }
        }
        WM_MOUSEWHEEL => mouse::wheel(i32::from((wparam >> 16) as u16 as i16)),
        _ => {}
    }
}

/// The key that went down: of those there are two of, which one.
fn which(wparam: usize, lparam: isize) -> u8 {
    const EXTENDED: isize = 1 << 24;
    const SHIFT: usize = 0x10;
    const CONTROL: usize = 0x11;
    const ALT: usize = 0x12;
    let right = lparam & EXTENDED != 0;
    match wparam {
        // SAFETY: a plain question.
        SHIFT => match unsafe { MapVirtualKeyW((lparam >> 16 & 0xff) as u32, MAPVK_VSC_TO_VK_EX) } {
            0xa1 => 0xa1,
            _ => 0xa0,
        },
        CONTROL => 0xa2 + u8::from(right),
        ALT => 0xa4 + u8::from(right),
        other => other as u8,
    }
}

/// What the menu is asked by the keys that are held, as Darner has them.
fn wanted(keys: &[u8]) -> u32 {
    let of = |&vk: &u8| match vk {
        0x70 | 0x79 => f1::TOGGLE,
        0x26 => f1::UP,
        0x28 => f1::DOWN,
        0x25 => f1::LEFT,
        0x27 => f1::RIGHT,
        0x0d => f1::CONFIRM,
        0x1b => f1::BACK,
        0x21 | b'Q' => f1::PREV_PAGE,
        0x22 | 0x09 | b'E' => f1::NEXT_PAGE,
        b' ' => f1::RESET,
        b'F' => f1::RESET_ALL,
        _ => 0,
    };
    keys.iter().map(of).fold(0, |all, one| all | one)
}

/// ... and by a pad.
fn wanted_of_pad(now: &pad::PadState) -> u32 {
    let held = now.buttons;
    let far = |v: f32, less: u32, more: u32| match v {
        ..=-0.5 => less,
        0.5.. => more,
        _ => 0,
    };
    let of = [
        (pad::UP, f1::UP),
        (pad::DOWN, f1::DOWN),
        (pad::LEFT, f1::LEFT),
        (pad::RIGHT, f1::RIGHT),
        (pad::A, f1::CONFIRM),
        (pad::B, f1::BACK),
        (pad::X, f1::RESET),
        (pad::Y, f1::RESET_ALL),
        (pad::LEFT_SHOULDER, f1::PREV_PAGE),
        (pad::RIGHT_SHOULDER, f1::NEXT_PAGE),
    ];
    let buttons = of.iter().filter(|(button, _)| held & button != 0).fold(0, |all, (_, what)| all | what);
    buttons | far(now.left_y, f1::DOWN, f1::UP) | far(now.left_x, f1::LEFT, f1::RIGHT)
}

/// What a wish for the menu means on the achievements' page.
fn there(what: u32) -> Option<Go> {
    let of = [
        (f1::UP, Go::Up),
        (f1::DOWN, Go::Down),
        (f1::LEFT, Go::PageBefore),
        (f1::RIGHT, Go::PageAfter),
        (f1::CONFIRM, Go::Pin),
        (f1::BACK, Go::Back),
        (f1::PREV_PAGE, Go::TabBefore),
        (f1::NEXT_PAGE, Go::TabAfter),
        (f1::RESET, Go::Order),
    ];
    of.into_iter().find(|&(bit, _)| what & bit != 0).map(|(_, go)| go)
}

/// What the thread has.
#[derive(Default)]
struct Panels {
    /// The keys that are held, and the pad's buttons as they were.
    keys: Vec<u8>,
    pad: u32,
    /// A box in the menu takes text, and the window was told.
    typing: bool,
    /// What the menu was when it was painted last ([`f1::overlay::changed`]).
    menu: u64,
    /// The achievements' page as it was painted last.
    awards: Option<awards::HubView>,
    /// What the pad held there.
    held: u32,
    /// When a direction that is held on a pad counts again on that page.
    again: Option<Instant>,
    /// The figures: how much of them is painted, and when they are painted anew.
    figures: u8,
    load: Option<Load>,
    overlay: overlay::Overlay,
    next: Option<Instant>,
    notices: Notices,
    /// What limits the frames is painted.
    limits: bool,
    /// The frame rate is, while there are no figures.
    rate: Option<overlay::line::Line>,
    /// The panels as they were painted last: the menu, the figures, a notice, what limits the frames, the achievements' page or the frame rate.
    painted: [Option<Arc<Pane>>; 6],
    /// The size of the picture they were painted for.
    picture: [u32; 2],
    failed: bool,
}

impl Panels {
    /// How often the menu looks at pads and the mouse while it is open, and at pads that might open it.
    const OPEN: Duration = Duration::from_millis(10);
    const CLOSED: Duration = Duration::from_millis(50);
    /// How often there are new figures.
    const FIGURES: Duration = overlay::EVERY;

    fn run(mut self, heard: &Receiver<Event>) {
        loop {
            let look = if open() { Self::OPEN } else { Self::CLOSED };
            let next = self.next.into_iter().chain(self.notices.until()).min();
            let wait = next.map_or(look, |next| next.saturating_duration_since(Instant::now()).min(look));
            let event = heard.recv_timeout(wait);
            let event = match event {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            self.turn(event, Instant::now());
        }
    }

    fn turn(&mut self, event: Option<Event>, now: Instant) {
        let packed = PICTURE.load(Relaxed);
        let picture = [(packed >> 32) as u32, packed as u32];
        let another = std::mem::replace(&mut self.picture, picture) != picture;
        let figures = FIGURES.load(Relaxed);
        let asked = matches!(event, Some(Event::Menu));
        let of_page = matches!(event, Some(Event::Page));
        let event_key = match event {
            Some(Event::Key { vk, down: true }) => Some((vk, self.keys.contains(&vk))),
            _ => None,
        };
        match event {
            Some(Event::Key { vk, down }) => {
                self.keys.retain(|&held| held != vk);
                if down {
                    self.keys.push(vk);
                }
            }
            Some(Event::Away) => self.keys.clear(),
            Some(Event::Text(text)) => f1::typed(&text),
            _ => {}
        }
        let limits = rows::limits();
        let card = shows_card(figures);
        let rate = shows_fps_only(figures, rows::fps_line());
        let another_kind = figures != self.figures || limits != self.limits || rate != self.rate.is_some();
        let figures_due = (card || limits || rate) && (another || another_kind || self.next.is_none_or(|next| now >= next));
        if awards_page::is_open() && !OPEN.load(Relaxed) {
            self.ask_awards(event_key, now);
        } else {
            self.ask_menu(asked);
        }
        // (Its pictures come later than the page.)
        let awards = awards_page::shown();
        let awards_changed = awards != self.awards || (awards.is_some() && (another || of_page));
        self.awards = awards;
        let menu = f1::overlay::changed();
        let menu_changed = std::mem::replace(&mut self.menu, menu) != menu || another && open();
        // (Without a picture nobody would see it: it waits.)
        let notice_changed = picture[0] != 0 && (self.notices.turn(now) || another);
        if !menu_changed && !awards_changed && !figures_due && !notice_changed && !another_kind {
            return;
        }
        (self.figures, self.limits) = (figures, limits);
        if rate != self.rate.is_some() {
            (self.rate, self.painted[5]) = (rate.then(Default::default), None);
        }
        if picture[0] == 0 {
            return;
        }
        if menu_changed {
            let began = Instant::now();
            self.painted[0] = f1::overlay::painted((picture[0], picture[1])).map(Arc::new);
            tracing::debug!("panels: the menu is painted in {:.1} ms", began.elapsed().as_secs_f32() * 1000.0);
        }
        if awards_changed {
            self.painted[4] = self.awards.as_ref().and_then(|view| awards::paint(view, picture)).map(Arc::new);
        }
        if notice_changed {
            self.painted[2] = self.notices.page().and_then(|page| self.paint(&page, 1.0, Place::Below));
        }
        if !card {
            (self.painted[1], self.overlay) = (None, Default::default());
        }
        if !limits {
            self.painted[3] = None;
        }
        if figures != FIGURES_FULL && !limits {
            self.load = None;
        }
        if !card && !limits && !rate {
            self.next = None;
        } else if figures_due {
            self.next = Some(now + Self::FIGURES);
            let all = figures == FIGURES_FULL;
            let mut numbers = Figures::of_frames(&render::frames::last_minute());
            numbers.shown = render::frames::with_generated();
            numbers.less = render::streamline::less();
            if all || limits {
                self.load.get_or_insert_with(Load::default).fill(&mut numbers, now);
            }
            if let Some(line) = &mut self.rate {
                self.painted[5] = line.pane(numbers.frame, numbers.shown, picture);
            }
            let [place, other] = if settings::panel_left() { [Place::Left, Place::Right] } else { [Place::Right, Place::Left] };
            if card {
                // (The plain panel stands in where Darner's cannot be painted.)
                let own = self.overlay.pane(&numbers, all, picture, now);
                self.painted[1] = own.or_else(|| self.paint(&numbers.page(all), settings::panel_scale(), place));
            }
            if limits {
                self.painted[3] = self.paint(&limits::page(&numbers, &limits::Also::now()), settings::panel_scale(), other);
            }
        }
        let panes: Vec<_> = self.painted.iter().rev().flatten().cloned().collect();
        let any = !panes.is_empty();
        *lock(&PANES) = panes;
        ANY.store(any, Release);
    }

    /// The menu gets what is held, and does what comes of it.
    fn ask_menu(&mut self, by_pad: bool) {
        let pads = darner_input::pads_now();
        // (The combination of buttons for it never comes here: `darner_input` hears it, and keeps it from everyone else.)
        let held = wanted(&self.keys) | wanted_of_pad(&pads) | if by_pad { f1::TOGGLE } else { 0 };
        let new = pads.buttons & !self.pad;
        self.pad = pads.buttons;
        if !self.keys.is_empty() || new != 0 || by_pad {
            f1::from_pad(self.keys.is_empty());
        }
        OPEN.store(f1::input_with_state(held, pads.buttons, &self.keys), Relaxed);
        let typing = f1::takes_text();
        if std::mem::replace(&mut self.typing, typing) != typing {
            crate::system::window::takes_text(typing);
        }
    }

    /// The keys and pads on the achievements' page. `key`: one that went down, and whether it was down already.
    fn ask_awards(&mut self, key: Option<(u8, bool)>, now: Instant) {
        const AROUND: u32 = f1::UP | f1::DOWN | f1::LEFT | f1::RIGHT;
        if let Some((vk, again)) = key
            && let Some(what) = there(if vk == 0x08 { f1::BACK } else { wanted(&[vk]) })
            && (!again || wanted(&[vk]) & AROUND != 0)
        {
            awards_page::go(what, false);
        }
        let pads = darner_input::pads_now();
        let held = wanted_of_pad(&pads);
        // (What was held while the page opened was meant for the game.)
        let before = if self.awards.is_none() { held } else { self.held };
        self.held = held;
        self.pad = pads.buttons;
        let mut what = held & !before;
        if what & AROUND != 0 {
            self.again = Some(now + Duration::from_millis(350));
        } else if held & AROUND == 0 {
            self.again = None;
        } else if self.again.is_some_and(|at| now >= at) {
            self.again = Some(now + Duration::from_millis(90));
            what |= held & AROUND;
        }
        if let Some(what) = there(what) {
            awards_page::go(what, true);
        }
    }

    /// A panel for the picture as it is; `scale`: of the usual size of its text.
    fn paint(&mut self, page: &Page, scale: f32, place: Place) -> Option<Arc<Pane>> {
        let [width, height] = self.picture.map(|n| n as f32);
        // Text is a little over a sixtieth of the picture high, and smaller where the panel would not fit.
        let em = (height / 64.0 * scale).min(0.94 * width / page.size[0]).min(0.94 * height / page.size[1]).max(6.0);
        match paint::paint(page, em) {
            Ok((size, texels)) => {
                let free = [0, 1].map(|i| self.picture[i].saturating_sub(size[i]));
                let margin = em.round() as u32;
                let at = match place {
                    Place::Below => [free[0] / 2, free[1].saturating_sub(4 * margin)],
                    Place::Left => free.map(|n| margin.min(n)),
                    Place::Right => [free[0].saturating_sub(margin), margin.min(free[1])],
                };
                Some(Arc::new(Pane { at, size, texels }))
            }
            Err(why) => {
                if !std::mem::replace(&mut self.failed, true) {
                    tracing::warn!("panels: {why}");
                }
                None
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Place {
    /// In the middle, near the lower edge.
    Below,
    Left,
    Right,
}

#[cfg(test)]
pub(crate) fn preview_current_notice(picture: [u32; 2]) -> Option<Arc<Pane>> {
    let mut panels = Panels { picture, ..Default::default() };
    if !panels.notices.turn(Instant::now()) {
        return None;
    }
    let page = panels.notices.page()?;
    panels.paint(&page, 1.0, Place::Below)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_pads_ask_the_menu() {
        assert_eq!((wanted(&[0x70]), wanted(&[0x26, 0x0d]), wanted(b"W")), (f1::TOGGLE, f1::UP | f1::CONFIRM, 0));
        // F1 and F10 are the same toggle; F9/F4/F11 are not menu actions (F9 cycles the overlay; F4 is reserved for Kerosene; no native F9 capture).
        assert_eq!((wanted(&[0x79]), wanted(&[0x78]), wanted(&[0x73]), wanted(&[0x7a])), (f1::TOGGLE, 0, 0, 0));
        const RIGHT: isize = 1 << 24;
        assert_eq!([which(0x11, 0), which(0x11, RIGHT), which(0x12, RIGHT), which(b'Q'.into(), RIGHT)], [0xa2, 0xa3, 0xa5, b'Q']);
        // (The left and the right one have places of their own on every keyboard.)
        assert_eq!([which(0x10, 0x2a << 16), which(0x10, 0x36 << 16)], [0xa0, 0xa1]);
        // Without the thread nobody would close it again.
        assert!([0x70, 0x79].iter().all(|&key| !message(WM_KEYDOWN, key, 0)) && !open());
        asked(Asked::Menu);
        assert!(!open());
    }

    #[test]
    fn f9_cycles_four_states_and_maps_legacy_start_values_compatibly() {
        // F9: Off -> FPS only -> Compact -> Full -> Off, session-only, in every control mode.
        assert_eq!([0, 1, 2, 3].map(next_figures), [1, 2, 3, 0]);
        assert_eq!(next_figures(99), FIGURES_OFF, "unknown state falls back to Off");
        // Legacy values keep their visual meaning: off -> Off, mini/small/simple -> Compact, 1/medium/full -> Full.
        assert_eq!([None, Some(""), Some("0"), Some("off")].map(figures_from_start), [0, 0, 0, 0]);
        assert_eq!([Some("mini"), Some("small"), Some("simple"), Some("compact")].map(figures_from_start), [2, 2, 2, 2]);
        assert_eq!([Some("1"), Some("medium"), Some("full"), Some("large"), Some("2"), Some("unknown")].map(figures_from_start), [3, 3, 3, 3, 3, 3]);
        // Explicit FPS-only start spellings.
        assert_eq!([Some("fps"), Some("fps_only"), Some("fps-only"), Some("FPS ONLY"), Some("line"), Some("only"), Some("rate")].map(figures_from_start), [1; 7]);
        // State behavior: card only for Compact/Full; FPS-only line is gated by the legacy fps_line setting; Off shows neither.
        assert!(!shows_card(FIGURES_OFF) && !shows_card(FIGURES_FPS_ONLY) && shows_card(FIGURES_COMPACT) && shows_card(FIGURES_FULL));
        assert!(!shows_fps_only(FIGURES_OFF, true) && shows_fps_only(FIGURES_FPS_ONLY, true) && !shows_fps_only(FIGURES_FPS_ONLY, false));
        assert!(!shows_fps_only(FIGURES_COMPACT, true) && !shows_fps_only(FIGURES_FULL, true));
    }

    #[test]
    fn f10_perf_choices_map_to_legacy_compatible_f9_states() {
        use crate::panels::f1::base::gpu::overlay::perf::{self, Size};
        let _guard = crate::optional_mods::TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let old = FIGURES.load(Relaxed);
        // F10 menu indices 0/1/2 ("off"/"mini"/"1") map to runtime states Off(0)/Compact(2)/Full(3).
        for (index, state, shown) in [(0u32, 0u8, Size::Off), (1, 2, Size::Small), (2, 3, Size::Medium)] {
            let size = Size::of(index);
            assert_eq!(size, shown, "legacy F10 index {index}");
            perf::set_size(size);
            assert_eq!(FIGURES.load(Relaxed), state, "F10 index {index} -> runtime state {state}");
            assert_eq!(perf::size(), shown, "runtime state {state} displays as legacy {shown:?}");
        }
        // The new FPS-only runtime state (1) is shown as the legacy non-off Small row in F10;
        // F9 cycles it, and the explicit env/start mapping accepts it directly.
        perf::set_size(Size::Off);
        FIGURES.store(FIGURES_FPS_ONLY, Relaxed);
        assert_eq!(perf::size(), Size::Small);
        FIGURES.store(old, Relaxed);
    }

    #[test]
    fn f3_toggles_between_all_and_none_with_the_four_states() {
        assert_eq!(overlay::shown_or_not(FIGURES_OFF), FIGURES_FULL);
        assert_eq!(overlay::shown_or_not(FIGURES_FPS_ONLY), FIGURES_OFF);
        assert_eq!(overlay::shown_or_not(FIGURES_COMPACT), FIGURES_OFF);
        assert_eq!(overlay::shown_or_not(FIGURES_FULL), FIGURES_OFF);
    }

    #[test]
    fn a_pad_goes_through_the_menu() {
        let of = |buttons, left_x, left_y| wanted_of_pad(&pad::PadState { buttons, left_x, left_y, ..Default::default() });
        assert_eq!([of(pad::A, 0.0, 0.9), of(0, -0.7, 0.3)], [f1::CONFIRM | f1::UP, f1::LEFT]);
    }

    #[test]
    fn overlay_followup_locales_are_complete_for_f4_reserved_and_f9_cycle() {
        const TAGS: [&str; 12] = ["cs", "de", "en", "es", "fr", "it", "pl", "pt-BR", "ru", "tr", "zh-CN", "zh-TW"];
        const KEYS: [&str; 8] = [
            "look.start.fps_line.about",
            "look.start.fps_line.label",
            "look.start.panel_shown.about",
            "look.start.perf_overlay.about",
            "trainer.choice.about",
            "trainer.choice.note.off",
            "trainer.choice.conflict.f4",
            "trainer.choice.conflict.hotkeys",
        ];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../locales");
        for tag in TAGS {
            let path = root.join(format!("{tag}.json"));
            let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let mut found = std::collections::BTreeMap::new();
            for line in text.lines() {
                let trimmed = line.trim();
                let Some(rest) = trimmed.strip_prefix('"') else { continue };
                let Some((key, value)) = rest.split_once("\": ") else { continue };
                if !KEYS.contains(&key) {
                    continue;
                }
                let value = value.trim_end_matches(',').trim_matches('"');
                assert!(found.insert(key, value.to_owned()).is_none(), "{tag}: duplicate {key}");
            }
            for key in KEYS {
                let value = found.get(key).unwrap_or_else(|| panic!("{tag}: missing {key}"));
                assert!(!value.is_empty(), "{tag}: empty {key}");
                assert!(!value.contains('?') && !value.contains('\u{FFFD}'), "{tag}: corrupted substitution in {key}: {value}");
            }
            // F4 is no longer advertised for the FPS line; it is reserved for Kerosene where trainer text mentions it.
            assert!(!found["look.start.fps_line.about"].contains("F4"), "{tag}: fps_line.about still promises F4 toggling");
            assert!(!found["look.start.fps_line.label"].contains("F4"), "{tag}: fps_line.label still names F4");
            assert!(found["trainer.choice.about"].contains("F4"), "{tag}: trainer help must mention reserved F4");
            assert!(found["trainer.choice.note.off"].contains("F4"), "{tag}: off note must mention reserved F4");
            assert!(found["trainer.choice.conflict.f4"].contains("F4"), "{tag}: F4 conflict text must mention F4");
            assert!(found["look.start.perf_overlay.about"].contains("F9"), "{tag}: F9 cycle help must mention F9");
            assert!(found["look.start.panel_shown.about"].contains("F9"), "{tag}: shown-state help must mention F9");
        }
        // English meaning checks: four-state cycle and F4 reserved, never native FPS line.
        let en = std::fs::read_to_string(root.join("en.json")).unwrap();
        for phrase in [
            "FPS-ONLY",
            "FPS only, compact or full",
            "F9 cycles FPS only, compact, full and off",
            "F4 does nothing unless active verified Kerosene",
            "never a native FPS line",
            "F4 is reserved and does nothing here",
        ] {
            assert!(en.contains(phrase), "English locale missing {phrase:?}");
        }
    }

    #[test]
    fn kerosene_menu_key_route_rejects_w_s_and_never_swallows_alt_f4_system_key() {
        let kerosene = crate::optional_mods::ActiveTrainer::Kerosene;
        assert!(kerosene_menu_key_message(WM_KEYDOWN, 0x73, kerosene, 0x73));
        // Alt+F4 arrives as WM_SYSKEYDOWN; it must stay a Windows system chord, not a Kerosene action.
        assert!(!kerosene_menu_key_message(WM_SYSKEYDOWN, 0x73, kerosene, 0x73));
        assert!(!kerosene_menu_key_message(WM_KEYDOWN, b'W' as usize, kerosene, b'W'));
        assert!(!kerosene_menu_key_message(WM_KEYDOWN, b'S' as usize, kerosene, b'S'));
        assert!(!kerosene_menu_key_message(WM_KEYDOWN, 0x73, crate::optional_mods::ActiveTrainer::Off, 0x73));
        // F4 is reserved: no native FPS action when Kerosene is native/off/unavailable or uses a custom menu key.
        for inactive in [crate::optional_mods::ActiveTrainer::Native, crate::optional_mods::ActiveTrainer::Off] {
            assert!(!kerosene_menu_key_message(WM_KEYDOWN, 0x73, inactive, 0x73));
        }
        assert!(!kerosene_menu_key_message(WM_KEYDOWN, 0x73, kerosene, 0x77));
        assert!(kerosene_menu_key_message(WM_KEYDOWN, 0x77, kerosene, 0x77));
    }
}
