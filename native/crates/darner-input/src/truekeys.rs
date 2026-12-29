//! TrueKeys (`native/truekeys`, by FiveNine): what the keyboard and the mouse do unless the player wants Darner's own controls ([`crate::mnk`]).
//! It gives the engine its own actions, by the player's state, and draws the keys in the prompts. Here is what it needs of this program: when it
//! plays, its file, and the pads, which it takes from [`crate::engine`] ([`Pad`]).
//!
//! Its keys are in `truekeys.ini` in Darner's folder, which it reads again within a second of a change. Darner's own controls are off meanwhile: both
//! would answer the same key, and hook the same places.

use std::collections::BTreeMap;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use darner_core::text::read as text_of;

use crate::keys::{Keys, MOUSE};

const FILE: &str = "truekeys.ini";
/// The file as it is made for a player who has none.
const USUAL: &str = include_str!("../../../truekeys/config/truekeys.ini");
/// Radians the camera turns for a count of the mouse at its sensitivity 1.
pub const RADIANS: f32 = 0.0007;

/// Whether TrueKeys has the keyboard and the mouse in this run: unless the player turned them off, or wants Darner's own controls
/// (`DARNER_PC_CONTROLS=darner`, the menu's row).
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let own = std::env::var("DARNER_PC_CONTROLS").ok();
        plays(own.as_deref(), crate::mnk::turned_off())
    })
}

fn plays(asked: Option<&str>, off: bool) -> bool {
    !off && !asked.is_some_and(|asked| asked.trim().eq_ignore_ascii_case("darner"))
}

fn folder() -> Option<PathBuf> {
    darner_core::paths::Roots::resolve().ok().map(|roots| roots.truekeys_dir())
}

/// The player's file.
pub fn file() -> Option<PathBuf> {
    folder().map(|folder| folder.join(FILE))
}

/// The first root-local file: embedded usual keys, carrying over only the
/// camera feel of an existing root-local `bindings.ini` (never a game-folder
/// or legacy `truekeys.ini`).
fn first(before: Option<(f32, bool)>) -> String {
    let Some((radians, inverted)) = before else { return USUAL.to_owned() };
    let text = with(USUAL, "sensitivity", &format!("{:.2}", (radians / RADIANS).clamp(0.05, 20.0)));
    if inverted { with(&text, "invert_y", "true") } else { text }
}

/// Startup on one explicit file (also the testable boundary; never touches global paths).
/// Existing files with an explicit legacy `pressure_key = LAlt` are preserved byte-for-byte:
/// no option is added/modified and no upgrade write happens on load. Returns a guidance message
/// only when the legacy override suppresses the walk; caller logs it once.
fn begin_at(file: &Path) -> std::io::Result<Option<&'static str>> {
    if file.exists() {
        let theirs = text_of(file)?;
        let guidance = truekeys_controls::guidance::legacy_pressure_walk_guidance(theirs.as_str());
        if guidance.has_explicit_legacy_pressure() {
            // Never auto-add/modify pressure_key/walk_key or rewrite this user's file on load.
            return Ok(guidance.guidance_message());
        }
        let boosts = boosting(&theirs);
        if boosts.is_some() {
            tracing::info!(file = %file.display(), "keyboard and mouse: the key for nitro has the horn's action with it now, without which it did nothing");
        }
        let turns = turning(boosts.as_ref().unwrap_or(&theirs));
        if let Some(how) = unlike(&theirs) {
            tracing::info!(file = %file.display(), "keyboard and mouse: truekeys.ini is not the usual one: {how}");
        }
        if turns.is_some() {
            tracing::info!(file = %file.display(), "keyboard and mouse: I J K L are the right stick in stores and on screens now");
        }
        let leans = leaning(turns.as_ref().or(boosts.as_ref()).unwrap_or(&theirs));
        if leans.is_some() {
            tracing::info!(file = %file.display(), "keyboard and mouse: Num8 and Num5 lean on motorbikes and bicycles now");
        }
        let answers = answering(leans.as_ref().or(turns.as_ref()).or(boosts.as_ref()).unwrap_or(&theirs));
        if answers.is_some() {
            tracing::info!(file = %file.display(), "keyboard and mouse: G answers at the wheel too now, not only with the horn");
        }
        let plays = playing(answers.as_ref().or(leans.as_ref()).or(turns.as_ref()).or(boosts.as_ref()).unwrap_or(&theirs));
        if plays.is_some() {
            tracing::info!(file = %file.display(), "keyboard and mouse: I J K L are the right stick in the arcade's games too now");
        }
        if let Some(text) = plays.or(answers).or(leans).or(turns).or(boosts) {
            crate::mnk::save_atomic(file, &text)?;
        }
        return Ok(None);
    }
    // First run uses only the embedded defaults (plus root-local bindings
    // feel, if present). A `truekeys.ini` in the game folder is never read or
    // imported.
    tracing::info!(file = %file.display(), "keyboard and mouse: truekeys.ini is made");
    crate::mnk::save_first(file, &first(crate::mnk::look_before()))?;
    Ok(None)
}

fn begin() -> std::io::Result<()> {
    let Some(file) = file() else { return Ok(()) };
    if let Some(guidance) = begin_at(&file)? {
        tracing::info!(file = %file.display(), "keyboard and mouse: {guidance}");
    }
    Ok(())
}

/// The lines of a file that set something, but for those about the mouse: section, name, and what it says.
fn lines_of(text: &str) -> BTreeMap<(String, String), String> {
    let mut section = String::new();
    let mut lines = BTreeMap::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some(name) = line.strip_prefix('[') {
            section = name.split(']').next().unwrap_or("").trim().to_ascii_lowercase();
        } else if let Some((name, what)) = line.split_once('=').filter(|_| section != "mouse") {
            let what = what.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
            // (A key may have several lines: on foot, in a car, in the menus.)
            let all: &mut String = lines.entry((section.clone(), name.trim().to_ascii_lowercase())).or_default();
            all.push_str(&what);
            all.push('\n');
        }
    }
    lines
}

/// What sets a player's file apart from the usual one, for the log: a file from an older version, or one that came from somewhere else, has keys that
/// do nothing, and nobody sees why. `None`: they say the same.
fn unlike(theirs: &str) -> Option<String> {
    let (usual, theirs) = (lines_of(USUAL), lines_of(theirs));
    let of = |(section, name): &(String, String)| format!("[{section}] {name}");
    let missing: Vec<_> = usual.keys().filter(|key| !theirs.contains_key(*key)).map(of).collect();
    let other: Vec<_> = usual.iter().filter(|(key, what)| theirs.get(*key).is_some_and(|its| its != *what)).map(|(key, _)| of(key)).collect();
    if missing.is_empty() && other.is_empty() {
        return None;
    }
    let some = |of: &[String]| match of {
        [] => String::new(),
        [some @ .., last] if some.len() < 8 => format!(" ({}{}{last})", some.join(", "), if some.is_empty() { "" } else { ", " }),
        _ => format!(" ({} …)", of[..8].join(", ")),
    };
    Some(format!("of its {} keys {} are missing{} and {} say something else{}", usual.len(), missing.len(), some(&missing), other.len(), some(&other)))
}

/// A file made before the usual one had it, with the horn's action beside the boost's: alone, as a key of the game's own, the boost does nothing.
/// `None`: it says something about that itself, or has no such key.
fn boosting(text: &str) -> Option<String> {
    const BOOST: &str = "VEH_CAR_BOOST";
    let mut section = "";
    let (mut key, mut vehicle) = (None, None);
    let mut in_vehicle = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some(name) = line.strip_prefix('[') {
            section = name.split([']', ':']).next().unwrap_or("").trim();
            if section.eq_ignore_ascii_case("vehicle") {
                vehicle = Some(n);
            }
            continue;
        }
        let Some((its, what)) = line.split_once('=') else { continue };
        let boosts = what.split_whitespace().any(|w| w.eq_ignore_ascii_case(BOOST));
        if section.eq_ignore_ascii_case("native") {
            if boosts {
                key = Some(its.trim());
            }
        } else if what.contains(BOOST) {
            return None;
        } else if section.eq_ignore_ascii_case("vehicle") {
            in_vehicle.push(its.trim());
        }
    }
    let (key, at) = (key?, vehicle?);
    if in_vehicle.iter().any(|k| k.eq_ignore_ascii_case(key)) {
        return None;
    }
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut new = vec![format!("# Nitro, put in by Darner: the game wants the horn's action with the boost's own. (To have none: {key} = with nothing behind it.)")];
    new.push(format!("{key} = {BOOST} VEH_HORN"));
    // (Then prompts for the horn go on showing its own key.)
    if !in_vehicle.iter().any(|k| k.eq_ignore_ascii_case("G")) && !key.eq_ignore_ascii_case("G") && native_has(text, "G", "VEH_HORN") {
        new.push("G = VEH_HORN".into());
    }
    lines.splice(at + 1..at + 1, new);
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    Some(lines.join(end) + end)
}

/// A file made before the usual one had them, with its keys for the right stick on foot. `None`: one of the four is the player's for something else, or
/// the file has a key for that stick already.
fn turning(text: &str) -> Option<String> {
    const STICK: [&str; 3] = ["SCRIPT_RIGHT_AXIS_", "FRONTEND_RIGHT_AXIS_", "GAME_MENU_RIGHT_AXIS_"];
    const KEYS: [&str; 4] = ["I", "J", "K", "L"];
    let mut foot = None;
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some(name) = line.strip_prefix('[') {
            if name.split([']', ':']).next().unwrap_or("").trim().eq_ignore_ascii_case("foot") {
                foot = Some(n);
            }
            continue;
        }
        let Some((its, what)) = line.split_once('=') else { continue };
        // (`key:J` as well, and a setting that is a key.)
        let named = its.split(|c: char| !c.is_ascii_alphanumeric()).chain(what.split_whitespace().map(|w| w.rsplit(':').next().unwrap_or(w)));
        if named.into_iter().any(|w| KEYS.iter().any(|k| w.eq_ignore_ascii_case(k))) || STICK.iter().any(|s| what.contains(s)) || what.contains("pad:RS_") {
            return None;
        }
    }
    let at = foot? + 1;
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut new = vec!["# The right stick in stores and on screens, put in by Darner. (To have none: J = with nothing behind it.)".to_owned()];
    new.extend(USUAL.lines().filter(|line| line.contains(STICK[0])).map(str::to_owned));
    lines.splice(at..at, new);
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    Some(lines.join(end) + end)
}

/// A file made before the usual one had it, with the lean's own actions on the keys that pressed the pad's stick for it, which does not lean.
/// `None`: those keys are the player's for something else, or the file has no such actions.
fn leaning(text: &str) -> Option<String> {
    const KEYS: [(&str, &str, &str); 2] = [("Num8", "pad:LS_UP", "@LEAN_FORWARD"), ("Num5", "pad:LS_DOWN", "@LEAN_BACK")];
    if !KEYS.iter().all(|(_, _, group)| text.lines().any(|line| named(line, group).is_some())) {
        return None;
    }
    let mut section = "";
    let mut changed = false;
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            let bare = line.split('#').next().unwrap_or("").trim();
            if let Some(name) = bare.strip_prefix('[') {
                section = name.split([']', ':']).next().unwrap_or("").trim();
            }
            let vehicle = ["vehicle", "motorbike", "bicycle"].iter().any(|s| section.eq_ignore_ascii_case(s));
            let its = KEYS.iter().find(|(key, stick, _)| vehicle && bare.split_once('=').is_some_and(|(k, what)| k.trim().eq_ignore_ascii_case(key) && what.trim().eq_ignore_ascii_case(stick)));
            changed |= its.is_some();
            its.map_or_else(|| line.to_owned(), |(key, _, group)| format!("{key} = {group}"))
        })
        .collect();
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    changed.then(|| lines.join(end) + end)
}

/// A file made before the usual one had it, with the pad's A for prompts at the wheel on G: they showed G, which was the horn alone.
/// `None`: G is something else there.
fn answering(text: &str) -> Option<String> {
    let mut section = "";
    let mut changed = false;
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            let bare = line.split('#').next().unwrap_or("").trim();
            if let Some(name) = bare.strip_prefix('[') {
                section = name.split([']', ':']).next().unwrap_or("").trim();
            }
            let horn = section.eq_ignore_ascii_case("vehicle")
                && bare.split_once('=').is_some_and(|(key, what)| key.trim().eq_ignore_ascii_case("G") && what.trim().eq_ignore_ascii_case("VEH_HORN"));
            changed |= horn;
            if horn { "G = VEH_HORN INTERACT_LOCKON_POS INTERACT_POS".to_owned() } else { line.to_owned() }
        })
        .collect();
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    changed.then(|| lines.join(end) + end)
}

/// A file made before the usual one had them, with the right stick's actions of the arcade's games on the keys that are that stick in stores. `None`: none
/// of them is as the usual one was then.
fn playing(text: &str) -> Option<String> {
    const NEW: &str = " MINIGAME_ROTATE_RIGHT_STICK_";
    let usual: Vec<(&str, &str)> = USUAL.lines().filter_map(|line| Some((line.split_once(NEW)?.0, line))).filter(|(was, _)| was.contains("SCRIPT_RIGHT_AXIS_")).collect();
    let mut changed = false;
    let lines: Vec<&str> = text
        .lines()
        .map(|line| {
            let new = usual.iter().find(|(was, _)| line.trim() == *was).map(|(_, new)| *new);
            changed |= new.is_some();
            new.unwrap_or(line)
        })
        .collect();
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    changed.then(|| lines.join(end) + end)
}

/// Whether a key of the file's section `[native]` has an action.
fn native_has(text: &str, key: &str, action: &str) -> bool {
    let within = text.lines().skip_while(|line| !line.trim().eq_ignore_ascii_case("[native]")).skip(1);
    within.take_while(|line| !line.trim().starts_with('[')).filter_map(|line| named(line, key)).any(|what| what.split_whitespace().any(|w| w == action))
}

static BEGAN: AtomicBool = AtomicBool::new(false);

/// The keys that confirm in the game's menus, by its file as it was at the start.
static CONFIRMS: OnceLock<Keys> = OnceLock::new();

/// Those of a file: the game's own key for it, and what stands for that key in menus.
fn confirming(text: &str) -> Keys {
    let (mut section, mut own, mut others) = ("", Vec::new(), Vec::new());
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some(name) = line.strip_prefix('[') {
            section = name.split([']', ':']).next().unwrap_or("").trim();
        } else if let Some((key, what)) = line.split_once('=') {
            let mut what = what.split_whitespace();
            if section.eq_ignore_ascii_case("native") && what.clone().any(|w| w == "FRONTEND_ACCEPT") {
                own.push(key.trim());
            } else if section.eq_ignore_ascii_case("menu") {
                others.extend(what.find_map(|w| w.strip_prefix("key:")).map(|stands_for| (key.trim(), stands_for)));
            }
        }
    }
    let stand_ins = others.iter().filter(|(_, stands_for)| own.iter().any(|key| key.eq_ignore_ascii_case(stands_for))).map(|(key, _)| *key);
    own.iter().copied().chain(stand_ins).filter_map(pad::key).collect()
}

/// Whether one of these keys confirms in the game's menus: TrueKeys presses it there itself, and no pad shows it.
pub(crate) fn confirms(held: Keys) -> bool {
    let of = CONFIRMS.get().map_or(Keys::default(), |keys| keys.and(held));
    takes_pads() && (!of.without(MOUSE).is_empty() || !of.is_empty() && pad::click_confirms())
}

/// It leaves mouse and keys alone: a panel has them, or what is pressed was for an entry of ours in the game's menu.
fn held_out() -> bool {
    crate::held_out() || crate::frame::kept()
}

/// What turns the camera while TrueKeys plays, for [`crate::aim`].
static CAMERA: truekeys_controls::darner_camera::Camera = truekeys_controls::darner_camera::Camera {
    looked: |block, now_ms| {
        // SAFETY: TrueKeys gives the block the game's look just filled.
        unsafe { crate::mouselook::looked(block as u64, now_ms) };
    },
    counts: |right, down| {
        if let Some(told) = crate::aim::told() {
            (told.counts)(right, down);
        }
    },
    taken: |radians| {
        if let Some(told) = crate::aim::told() {
            (told.taken)(radians);
        }
    },
    dropped: || {
        if let Some(told) = crate::aim::told() {
            (told.dropped)();
        }
    },
};

/// Puts TrueKeys into the game, if it is to play. (Its controls begin with the game's first picture of the interface, on the game's thread.)
///
/// # Safety
/// `base` is where the program of this build is mapped, and nothing of it runs yet.
pub(crate) unsafe fn install(base: usize, _game: &Path) {
    if !on() {
        return;
    }
    if let Err(e) = begin() {
        tracing::warn!("keyboard and mouse: truekeys.ini could not be made ({e}); TrueKeys plays with its usual keys");
    }
    let theirs = file().and_then(|file| text_of(&file).ok());
    let _ = CONFIRMS.set(confirming(theirs.as_deref().unwrap_or(USUAL)));
    let Some(folder) = folder() else { return };
    crate::mouselook::watched_elsewhere(base);
    truekeys_controls::darner_camera::tell_of_camera(&CAMERA);
    let folder = folder.as_os_str().encode_wide().chain([u16::from(b'\\')]).collect();
    // SAFETY: the caller's promise.
    let began = unsafe { truekeys_runtime::truekeys_start(base, folder, held_out, |line| tracing::info!("TrueKeys: {}", line.trim_end())) };
    BEGAN.store(began, Relaxed);
    if !began {
        tracing::warn!("keyboard and mouse: TrueKeys could not begin; F1 has Darner's own controls instead");
    }
}

/// What the pads read goes through TrueKeys from now on: it adds the buttons its keys press, and leaves the pad out while the keys are in use.
pub(crate) fn takes_pads() -> bool {
    BEGAN.load(Relaxed) && truekeys_controls::darner_pad::takes()
}

pub(crate) use truekeys_controls::darner_pad as pad;

/// The map is open, as TrueKeys sees it: with TrueKeys on, its hook on the map is the one that is in.
pub(crate) fn map_open() -> bool {
    BEGAN.load(Relaxed) && pad::map_open()
}

/// `text` with `value` for a name of its section `[mouse]`.
fn with(text: &str, name: &str, value: &str) -> String {
    let head = |line: &str| line.trim().starts_with('[');
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let line = format!("{name} = {value}");
    let Some(begin) = lines.iter().position(|line| line.trim().eq_ignore_ascii_case("[mouse]")) else {
        lines.extend(["[mouse]".to_owned(), line]);
        return lines.join("\n") + "\n";
    };
    let end = lines[begin + 1..].iter().position(|line| head(line)).map_or(lines.len(), |n| begin + 1 + n);
    match lines[begin + 1..end].iter().position(|line| named(line, name).is_some()) {
        Some(n) => lines[begin + 1 + n] = line,
        None => lines.insert(begin + 1, line),
    }
    lines.join("\n") + "\n"
}

fn named<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let (its, value) = line.split_once('=')?;
    its.trim().eq_ignore_ascii_case(name).then(|| value.split('#').next().unwrap_or("").trim())
}

fn value<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let within = text.lines().skip_while(|line| !line.trim().eq_ignore_ascii_case("[mouse]")).skip(1);
    within.take_while(|line| !line.trim().starts_with('[')).find_map(|line| named(line, name))
}

static READ: Mutex<Option<(Instant, Option<String>)>> = Mutex::new(None);

/// A line of the file's section about the mouse, as the menu shows it.
pub fn mouse(name: &str) -> Option<String> {
    // (The menu asks in every frame while it is open.)
    let mut read = READ.lock().unwrap_or_else(PoisonError::into_inner);
    if read.as_ref().is_none_or(|(at, _)| at.elapsed() > Duration::from_millis(500)) {
        *read = Some((Instant::now(), file().and_then(|file| text_of(&file).ok())));
    }
    let text = read.as_ref().and_then(|(_, text)| text.as_deref());
    value(text.unwrap_or(USUAL), name).or_else(|| value(USUAL, name)).map(str::to_owned)
}

/// Changes such a line; the game has it within a second.
pub fn set_mouse(name: &str, value: &str) -> Result<PathBuf, String> {
    let file = file().ok_or("there is no folder for truekeys.ini")?;
    let text = match text_of(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => USUAL.to_owned(),
        // (It is not written over.)
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    *READ.lock().unwrap_or_else(PoisonError::into_inner) = None;
    crate::mnk::save_atomic(&file, &with(&text, name, value)).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(file)
}

/// Keeps the old truekeys.ini beside it with the established `truekeys.ini.old[N]` naming,
/// preserving the exact original bytes (including UTF-8/UTF-16 BOMs, CRLF and encoding).
/// Nothing is kept when the file already says no more than the bundled usual file.
fn keep_old_exact(file: &Path, usual: &str) -> std::io::Result<()> {
    let old = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if text_of(file)? == usual {
        return Ok(());
    }
    let names = std::iter::once("ini.old".to_owned()).chain((2..100).map(|n| format!("ini.old{n}")));
    for name in names {
        match std::fs::OpenOptions::new().write(true).create_new(true).open(file.with_extension(name)) {
            Ok(mut kept) => {
                std::io::Write::write_all(&mut kept, &old)?;
                kept.sync_all()?;
                return Ok(());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

/// The usual keys and options again; what the player had is kept beside the file (exact old bytes).
pub fn reset() -> Result<PathBuf, String> {
    let file = file().ok_or("there is no folder for truekeys.ini")?;
    keep_old_exact(&file, USUAL).map_err(|e| format!("what truekeys.ini says now cannot be kept: {e}"))?;
    *READ.lock().unwrap_or_else(PoisonError::into_inner) = None;
    crate::mnk::save_atomic(&file, USUAL).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::MutexGuard;

    static ROOT_LOCK: Mutex<()> = Mutex::new(());

    /// Synthetic INDICA_ROOT temp root; restores the previous environment value and removes the temp tree.
    struct TempRoot {
        base: PathBuf,
        old: Option<std::ffi::OsString>,
        _guard: MutexGuard<'static, ()>,
    }

    impl TempRoot {
        fn new(tag: &str) -> (TempRoot, PathBuf) {
            let guard = ROOT_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
            let base = std::env::temp_dir().join(format!("indica-truekeys-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(&base).unwrap();
            let root = base.join("root");
            let old = std::env::var_os("INDICA_ROOT");
            // SAFETY: this focused test module serialises env access with ROOT_LOCK; no other threads read it here.
            unsafe { std::env::set_var("INDICA_ROOT", &root) };
            (TempRoot { base, old, _guard: guard }, root)
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            match &self.old {
                Some(old) => unsafe { std::env::set_var("INDICA_ROOT", old) },
                None => unsafe { std::env::remove_var("INDICA_ROOT") },
            }
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    #[test]
    fn legacy_startup_guidance_preserves_user_bytes_and_never_rewrites_on_load() {
        let base = std::env::temp_dir().join(format!("indica-truekeys-begin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join(FILE);
        // Legacy explicit LAlt pressure with BOM, CRLF, inline comment and no walk_key: pressure suppresses walk.
        let original = "\u{feff}[options]\r\npressure_key = LAlt # legacy override\r\npressure_note = on\r\n\r\n[foot]\r\nW = MOVE_UP_ONLY\r\n";
        std::fs::write(&file, original.as_bytes()).unwrap();
        let before = std::fs::read(&file).unwrap();
        assert_eq!(begin_at(&file).unwrap(), Some(truekeys_controls::guidance::LEGACY_PRESSURE_WALK_GUIDANCE));
        assert_eq!(std::fs::read(&file).unwrap(), before, "load must keep legacy truekeys.ini byte-for-byte");
        assert!(!file.with_extension("ini.old").exists(), "load must not create a backup or rewrite");
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 1, "no extra files from load");
        let msg = truekeys_controls::guidance::LEGACY_PRESSURE_WALK_GUIDANCE;
        for phrase in ["Left Alt as pressure", "Pressure wins", "walk stays off", "no cross-trigger", "Reset keys and mouse", "press twice", "old truekeys.ini backup", "pressure_key = RAlt", "changes count within a second", "not changed"] {
            assert!(msg.contains(phrase), "guidance missing {phrase:?}");
        }
        assert!(!msg.to_ascii_lowercase().contains("darner"), "guidance uses Indica/F10 controls wording, not Darner branding");
        // Explicit LAlt pressure with a different walk key or empty walk is also left byte-for-byte (no warning message).
        for (extra, expected) in [("walk_key = G\r\n", None), ("walk_key =\r\n", None), ("walk_key = LAlt\r\n", Some(truekeys_controls::guidance::LEGACY_PRESSURE_WALK_GUIDANCE))] {
            let text = format!("\u{feff}[options]\r\npressure_key = LAlt\r\n{extra}");
            std::fs::write(&file, text.as_bytes()).unwrap();
            assert_eq!(begin_at(&file).unwrap(), expected);
            assert_eq!(std::fs::read(&file).unwrap(), text.as_bytes());
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn fresh_start_writes_bundled_defaults_without_guidance_in_synthetic_root() {
        let (_guard, root) = TempRoot::new("fresh");
        let file = file().expect("truekeys file in synthetic root");
        assert_eq!(file, root.join("config").join(FILE));
        assert!(!file.exists());
        assert_eq!(begin_at(&file).unwrap(), None);
        let text = text_of(&file).unwrap();
        assert_eq!(text, USUAL);
        for line in ["pressure_key = RAlt", "walk_key = LAlt", "walk_scale = 0.4", "pressure_note = off"] {
            assert!(text.lines().any(|l| l.trim() == line), "missing fresh default {line}");
        }
        assert_eq!(truekeys_controls::guidance::legacy_pressure_walk_guidance(&text), truekeys_controls::guidance::LegacyWalkGuidance::NotLegacy);
        assert!(!file.with_extension("ini.old").exists());
    }

    #[test]
    fn explicit_reset_keeps_exact_legacy_backup_and_is_the_only_file_change() {
        let (_guard, root) = TempRoot::new("reset");
        let file = file().expect("truekeys file in synthetic root");
        assert_eq!(file, root.join("config").join(FILE));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let original = b"\xEF\xBB\xBF[options]\r\npressure_key = LAlt # old override\r\npressure_note = on\r\n[mouse]\r\nsensitivity = 2.50\r\n".to_vec();
        assert!(original.starts_with(&[0xEF, 0xBB, 0xBF]));
        std::fs::write(&file, &original).unwrap();
        // Startup load: guidance only; bytes and directory stay untouched (no silent migration/backup).
        assert_eq!(begin_at(&file).unwrap(), Some(truekeys_controls::guidance::LEGACY_PRESSURE_WALK_GUIDANCE));
        assert_eq!(std::fs::read(&file).unwrap(), original);
        assert!(!file.with_extension("ini.old").exists());
        assert!(truekeys_controls::guidance::legacy_pressure_walk_guidance(&text_of(&file).unwrap()).suppresses_walk());
        // The startup wrapper (which emits the single tracing guidance line) also never rewrites the file.
        super::begin().unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), original, "begin must not rewrite legacy truekeys.ini");
        assert!(!file.with_extension("ini.old").exists());
        // Explicit reset (F10 > Controls > Reset keys and mouse second press -> mouse::reset_defaults -> truekeys::reset).
        assert_eq!(super::reset().unwrap(), file);
        let reset_bytes = std::fs::read(&file).unwrap();
        assert_eq!(reset_bytes, USUAL.as_bytes(), "fresh bundled defaults written");
        let now = text_of(&file).unwrap();
        for line in ["pressure_key = RAlt", "walk_key = LAlt", "walk_scale = 0.4", "pressure_note = off"] {
            assert!(now.lines().any(|l| l.trim() == line), "missing reset default {line}");
        }
        assert_eq!(truekeys_controls::guidance::legacy_pressure_walk_guidance(&now), truekeys_controls::guidance::LegacyWalkGuidance::NotLegacy);
        // Existing backup mechanism kept the old file under truekeys.ini.old; UTF-8 BOM/CRLF bytes exact.
        let backup = file.with_extension("ini.old");
        assert!(backup.is_file(), "old truekeys.ini kept as backup");
        assert_eq!(std::fs::read(&backup).unwrap(), original, "backup holds exact old bytes");
        // Loading fresh defaults neither logs guidance nor rewrites anything; a second reset adds no backup when already usual.
        assert_eq!(begin_at(&file).unwrap(), None);
        assert_eq!(std::fs::read(&file).unwrap(), reset_bytes);
        super::reset().unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), reset_bytes);
        assert!(!file.with_extension("ini.old2").exists());
        assert_eq!(std::fs::read(&backup).unwrap(), original);
    }

    #[test]
    fn explicit_reset_preserves_exact_utf16_legacy_backup_bytes() {
        let (_guard, _root) = TempRoot::new("reset-utf16");
        let file = file().expect("truekeys file in synthetic root");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let text = "[options]\r\npressure_key = LAlt # legacy\r\n";
        let mut original = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            original.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(&file, &original).unwrap();
        assert_eq!(begin_at(&file).unwrap(), Some(truekeys_controls::guidance::LEGACY_PRESSURE_WALK_GUIDANCE));
        assert_eq!(std::fs::read(&file).unwrap(), original, "load preserves UTF-16 bytes");
        super::reset().unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), USUAL.as_bytes());
        assert_eq!(std::fs::read(file.with_extension("ini.old")).unwrap(), original, "backup keeps exact UTF-16 BOM/bytes");
    }

    #[test]
    fn controls_guidance_locales_cover_reset_and_controls_help() {
        const TAGS: [&str; 12] = ["cs", "de", "en", "es", "fr", "it", "pl", "pt-BR", "ru", "tr", "zh-CN", "zh-TW"];
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../locales");
        for tag in TAGS {
            let path = root.join(format!("{tag}.json"));
            let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let mut found = BTreeMap::new();
            for line in text.lines() {
                let trimmed = line.trim();
                let Some(rest) = trimmed.strip_prefix('"') else { continue };
                let Some((key, value)) = rest.split_once("\": ") else { continue };
                if matches!(key, "look.reset_controls.about" | "look.start.pc_controls.about") {
                    found.insert(key, value.trim_end_matches(',').trim_matches('"').to_owned());
                }
            }
            for key in ["look.reset_controls.about", "look.start.pc_controls.about"] {
                let value = found.get(key).unwrap_or_else(|| panic!("{tag}: missing {key}"));
                assert!(!value.is_empty() && !value.contains('?') && !value.contains('\u{FFFD}'), "{tag}: bad {key}");
                for phrase in ["truekeys.ini", "pressure_key = LAlt", "pressure_key = RAlt", "F10"] {
                    assert!(value.contains(phrase), "{tag}: {key} missing {phrase:?}");
                }
            }
        }
        let en = std::fs::read_to_string(root.join("en.json")).unwrap();
        for phrase in [
            "Left Alt as pressure",
            "new Left Alt walk is then off",
            "pressure wins, no cross-trigger",
            "Reset keys and mouse twice",
            "old file is kept as a backup",
            "pressure_key = RAlt in truekeys.ini",
            "changes count within a second",
        ] {
            assert!(en.contains(phrase), "English locale missing {phrase:?}");
        }
    }

    #[test]
    fn it_plays_unless_the_player_wants_something_else() {
        assert!(plays(None, false) && plays(Some("truekeys"), false) && plays(Some(""), false));
        assert!(!plays(Some(" Darner "), false) && !plays(None, true) && !plays(Some("truekeys"), true));
    }

    #[test]
    fn the_menu_changes_a_line_of_the_mouses_and_nothing_else() {
        let new = with(USUAL, "sensitivity", "2.50");
        assert_eq!((value(USUAL, "sensitivity"), value(&new, "sensitivity")), (Some("1.0"), Some("2.50")));
        let differ: Vec<_> = USUAL.lines().zip(new.lines()).filter(|(a, b)| a != b).collect();
        assert_eq!(differ, [("sensitivity = 1.0", "sensitivity = 2.50")]);
        assert_eq!(USUAL.lines().count(), new.lines().count());
        // (A name that is also in another section, and one that is not there yet.)
        let text = "[options]\nx = 1\n[mouse]\n# x = 5\n[groups]\nx = 2\n";
        assert_eq!(value(text, "x"), None);
        assert_eq!(with(text, "x", "3"), "[options]\nx = 1\n[mouse]\nx = 3\n# x = 5\n[groups]\nx = 2\n");
        assert_eq!(value(&with("a = 1", "x", "3"), "x"), Some("3"));
    }

    #[test]
    fn the_log_says_how_a_file_differs_from_the_usual_one() {
        assert_eq!(unlike(USUAL), None);
        assert_eq!(unlike(&with(USUAL, "sensitivity", "2.50").replace('\n', "\r\n")), None, "the mouse is the player's");
        let map = USUAL.lines().find(|line| line.starts_with("M = MAP")).expect("the map's key");
        let total = lines_of(USUAL).len();
        assert!(total > 50, "{total}");
        // One of the key's lines, the others are there: it says something else.
        for other in ["", "M = SOMETHING"] {
            assert_eq!(unlike(&USUAL.replacen(map, other, 1)).as_deref(), Some(&*format!("of its {total} keys 0 are missing and 1 say something else ([native] m)")));
        }
        // Without any it is missing.
        let gone: String = USUAL.lines().filter(|line| !line.starts_with("M =")).map(|line| format!("{line}\n")).collect();
        assert!(unlike(&gone).is_some_and(|how| how.contains("[native] m") && how.ends_with(") and 0 say something else")), "{:?}", unlike(&gone));
        let empty = unlike("").expect("everything is missing");
        assert!(empty.contains(&format!("{total} are missing (")) && empty.contains(" …)") && empty.len() < 600, "{empty}");
    }

    #[test]
    fn a_file_from_before_gets_its_boost() {
        // The usual one as it was, with a player's own change in it.
        let before: String = with(USUAL, "sensitivity", "2.50")
            .lines()
            .filter(|l| *l != "B = VEH_CAR_BOOST VEH_HORN" && *l != "G = VEH_HORN INTERACT_LOCKON_POS INTERACT_POS")
            .map(|l| format!("{l}\r\n"))
            .collect::<String>()
            .replace("H = VEH_HEADLIGHT_NEXT", "G = VEH_HORN\r\nH = VEH_HEADLIGHT_NEXT");
        assert!(native_has(&before, "G", "VEH_HORN") && !before.contains("VEH_CAR_BOOST VEH_HORN"));
        let after = boosting(&before).expect("it is put in");
        let new: Vec<_> = after.lines().filter(|l| !before.lines().any(|b| b == *l)).collect();
        assert_eq!((new.len(), new[1]), (2, "B = VEH_CAR_BOOST VEH_HORN"), "{new:?}");
        assert_eq!(after.lines().count(), before.lines().count() + 3);
        assert_eq!(value(&after, "sensitivity"), Some("2.50"));
        assert!(after.lines().skip_while(|l| *l != "[vehicle]").nth(2) == Some("B = VEH_CAR_BOOST VEH_HORN") && !after.replace("\r\n", "").contains('\n'));
        // Once. And who says something about it is left alone, as is who has no such key.
        assert_eq!((boosting(&after), boosting(USUAL)), (None, None));
        assert_eq!(boosting("[native]\nN = VEH_CAR_BOOST # nitro\n[vehicle]\nLShift = VEH_CAR_BOOST VEH_HORN\n"), None);
        assert_eq!(boosting("[native]\nN = VEH_CAR_BOOST\n[vehicle]\nn =\n"), None);
        assert_eq!(boosting("[native]\nG = VEH_HORN\n[vehicle]\n"), None);
        assert_eq!(boosting("[native]\nN = VEH_CAR_BOOST\n[foot]\n"), None);
        // His own key for it.
        let own = boosting("[native]\nN = PHONE VEH_CAR_BOOST\n[vehicle]\nA = @STEER_LEFT\n").unwrap();
        assert!(own.starts_with("[native]\nN = PHONE VEH_CAR_BOOST\n[vehicle]\n# Nitro") && own.ends_with("\nN = VEH_CAR_BOOST VEH_HORN\nA = @STEER_LEFT\n"), "{own}");
    }

    #[test]
    fn a_file_from_before_gets_keys_for_the_right_stick() {
        let before: String = with(USUAL, "sensitivity", "2.50").lines().filter(|l| !l.contains("SCRIPT_RIGHT_AXIS_")).map(|l| format!("{l}\r\n")).collect();
        let after = turning(&before).expect("they are put in");
        let new: Vec<_> = after.lines().filter(|l| !before.lines().any(|b| b == *l)).collect();
        assert_eq!(new.iter().skip(1).map(|l| &l[..4]).collect::<Vec<_>>(), ["J = ", "L = ", "I = ", "K = "], "{new:?}");
        assert_eq!((after.lines().count(), value(&after, "sensitivity")), (before.lines().count() + 5, Some("2.50")));
        assert!(after.lines().skip_while(|l| *l != "[foot]").nth(2).unwrap().starts_with("J = SCRIPT_RIGHT_AXIS_X*-1 ") && !after.replace("\r\n", "").contains('\n'));
        // Once, and not in the usual one.
        assert_eq!((turning(&after), turning(USUAL)), (None, None));
        // Who has something on one of the keys, or a key for the stick, is left alone.
        for own in ["[common]\nj = PHONE\n", "[foot]\nJ =\n", "[options]\npressure_key = K\n", "[foot]\nX = tap:key:L\n", "[foot]\nLShift+I = PHONE\n", "[foot]\nN = SCRIPT_RIGHT_AXIS_X\n", "[foot]\nN = pad:RS_LEFT\n"] {
            assert_eq!(turning(&format!("[foot]\nW = MOVE_UP_ONLY\n{own}")), None, "{own}");
        }
        assert_eq!(turning("[vehicle]\nW = VEH_ACCELERATE\n"), None);
        // (Its other sections' names for the wheel's stick are none of this.)
        assert!(turning("[foot : common]\nW = tap:HUD_QUICK_SELECT_RIGHT_AXIS_Y # J\n").is_some());
    }

    #[test]
    fn a_file_from_before_plays_the_arcades_games() {
        let was = |line: &str| line.split(" MINIGAME_ROTATE_RIGHT_STICK_").next().unwrap().to_owned();
        let old = |line: &str| if line.contains("SCRIPT_RIGHT_AXIS_") { was(line) } else { line.to_owned() };
        let before: String = USUAL.lines().map(|l| old(l) + "\r\n").collect();
        assert_eq!(before.lines().zip(USUAL.lines()).filter(|(a, b)| a != b).count(), 4);
        let after = playing(&before).expect("they are put in");
        assert!(after.lines().eq(USUAL.lines()) && !after.replace("\r\n", "").contains('\n'));
        // Once, and not where the player has something of their own on the key.
        assert_eq!((playing(&after), playing("[foot]\nJ = PHONE\nL = SCRIPT_RIGHT_AXIS_X\n")), (None, None));
        // All six axes both ways.
        for axis in ["ROTATE_RIGHT_STICK_X", "ROTATE_RIGHT_STICK_Y", "TOPDOWN_AIM_LR", "TOPDOWN_AIM_UD", "ARCADE_HUNTER_CROSSHAIR_X", "ARCADE_HUNTER_CROSSHAIR_Y"] {
            let of = |end: &str| USUAL.lines().filter(|l| !l.starts_with('#') && l.split_whitespace().any(|w| w == format!("MINIGAME_{axis}{end}"))).count();
            assert_eq!((of(""), of("*-1")), (1, 1), "{axis}");
        }
    }

    #[test]
    fn a_file_from_before_answers_at_the_wheel() {
        let own = with(USUAL, "sensitivity", "2.50");
        let before = own.replace("G = VEH_HORN INTERACT_LOCKON_POS INTERACT_POS", "G = VEH_HORN");
        assert_ne!(before, own);
        assert_eq!(answering(&before), Some(own.clone()));
        // Once, not in the usual one, and only the horn's own line at the wheel.
        assert_eq!((answering(&own), answering(USUAL)), (None, None));
        assert_eq!(answering("[native]\nG = VEH_HORN\n[vehicle]\nG = VEH_HORN PHONE\nN = VEH_HORN\n[foot]\nG = VEH_HORN\n"), None);
        // With the nitro key put in just before.
        let new = answering(&boosting("[native]\nG = VEH_HORN\nB = VEH_CAR_BOOST\n[vehicle]\nA = @STEER_LEFT\n").unwrap()).unwrap();
        assert!(new.contains("\nG = VEH_HORN INTERACT_LOCKON_POS INTERACT_POS\n"), "{new}");
    }

    #[test]
    fn the_keys_that_confirm_are_the_files() {
        let of = |text: &str| confirming(text).iter().collect::<Vec<_>>();
        // The left button, Enter, Space.
        assert_eq!(of(USUAL), [0x01, 0x0D, 0x20]);
        assert_eq!(of("[native]\nE = JUMP FRONTEND_ACCEPT # so\n[menu : -]\nenter = key:e\nMouse1 = key:Space\nWheelUp = key:E\n[foot]\nQ = key:E\n"), [0x0D, 0x45]);
        assert!(of("[native]\nSpace = JUMP\n[menu]\nEnter = key:Space\n").is_empty());
    }

    #[test]
    fn a_file_from_before_leans_with_the_actions_for_it() {
        let own = with(USUAL, "sensitivity", "2.50").replace("\r\n", "\n");
        let before = own.replace("Num8 = @LEAN_FORWARD", "Num8 = pad:LS_UP").replace("Num5 = @LEAN_BACK", "Num5 = pad:LS_DOWN   # back");
        assert_ne!(before, own);
        assert_eq!(leaning(&before.replace('\n', "\r\n")), Some(own.replace('\n', "\r\n")));
        // Once, not in the usual one, and only what was the usual one's.
        assert_eq!((leaning(&own), leaning(USUAL)), (None, None));
        let groups = "[groups]\n@LEAN_FORWARD = A\n@LEAN_BACK = B\n";
        assert_eq!(leaning(&format!("{groups}[vehicle]\nNum8 = PHONE\nX = pad:LS_UP\n[foot]\nNum8 = pad:LS_UP\n")), None);
        assert_eq!(leaning("[vehicle]\nNum8 = pad:LS_UP\n"), None);
        let new = leaning(&format!("{groups}[motorbike : vehicle]\nnum8 = PAD:LS_UP\n")).unwrap();
        assert!(new.ends_with("[motorbike : vehicle]\nNum8 = @LEAN_FORWARD\n"), "{new}");
    }

    #[test]
    fn the_first_file_is_the_embedded_usual_or_turns_as_the_root_local_bindings_did() {
        assert_eq!(first(None), USUAL);
        let text = first(Some((0.0014, true)));
        assert_eq!((value(&text, "sensitivity"), value(&text, "invert_y")), (Some("2.00"), Some("true")));
    }

    #[test]
    fn truekeys_files_are_under_the_root_config_folder_and_not_legacy_or_game_paths() {
        let base = std::env::temp_dir().join(format!("hustler-truekeys-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let roots = darner_core::paths::Roots::at(base.join("root")).unwrap();
        let folder = roots.truekeys_dir();
        assert_eq!(folder, base.join("root").join("config"));
        assert_eq!(folder.join(FILE), base.join("root").join("config").join("truekeys.ini"));
        assert!(!folder.to_string_lossy().to_ascii_lowercase().contains("darner"));
        assert!(!folder.to_string_lossy().to_ascii_lowercase().contains("game"));
    }

    #[test]
    fn fresh_file_carries_n5_defaults_and_old_key_preferences_are_not_rewritten() {
        for line in ["pressure_key = RAlt", "pressure_note = off", "walk_key = LAlt", "walk_scale = 0.4"] {
            assert!(USUAL.lines().any(|l| l.trim() == line), "missing {line}");
        }
        assert!(!USUAL.lines().any(|l| l.trim() == "pressure_key = LAlt"), "fresh default pressure key is not LAlt");
        assert!(!USUAL.lines().any(|l| l.trim() == "pressure_note = on"), "fresh default pressure note is off");
        // An existing file with the old explicit pressure_key=LAlt and no walk_key stays as it is:
        // no N5 migration rewrites user option lines; the controls config suppresses the colliding walk default.
        let old: String = USUAL
            .lines()
            .filter(|line| !matches!(line.trim(), "walk_key = LAlt" | "walk_scale = 0.4"))
            .map(|line| format!("{line}\n"))
            .collect::<String>()
            .replace("pressure_key = RAlt", "pressure_key = LAlt")
            .replace("pressure_note = off", "pressure_note = on");
        let option = |line: &str| old.lines().any(|l| l.trim() == line);
        assert!(option("pressure_key = LAlt") && option("pressure_note = on"));
        assert!(!option("walk_key = LAlt") && !option("walk_scale = 0.4"));
        assert!(!option("pressure_key = RAlt") && !option("pressure_note = off"));
        assert_eq!(boosting(&old), None);
        assert_eq!(turning(&old), None);
        assert_eq!(leaning(&old), None);
        assert_eq!(answering(&old), None);
        assert_eq!(playing(&old), None);
        assert!(unlike(&old).is_some(), "existing preferences stay, only logged as differing from the fresh usual file");
    }
}
