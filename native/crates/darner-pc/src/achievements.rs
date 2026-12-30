//! The game's achievements, kept on this PC.
//!
//! The engine counts how far each of them is and keeps that in a table; what it then sends to the console's online library arrives nowhere here. The
//! one function that puts a new count into the table is looked at on its way in: the achievement's number and its percent. They are kept per
//! active player profile in the file Darner keeps them in, line by line the same, so a player has one list whichever of the two they play with.
//! A quiet initial sync absorbs an existing save's first reports without notices or invented unlock dates; an unlock with no observed date
//! stays dated unknown (`100 0`), and a distinct completion trophy is derived from all 54 base achievements without being stored as a 55th.
//! On personal builds only, an accepted fresh unlock may also play the optional local sound from the user's Downloads folder; missing
//! files and playback errors are silent and the visual toast is unchanged.
//!
//! `DARNER_ACHIEVEMENTS=0`: none of this. (List, file and rules from Darner, `darner-hle` `achievements.rs`, GPL-3.0-or-later.)
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use darner_loader::callhook::{Regs, hook_entry};

use crate::panels;

pub(crate) mod completion;
pub(crate) mod page;
pub(crate) mod pause;
mod pictures;
mod progress;
mod sound;
/// (The classic version's own file: one place for the numbers.)
#[path = "../../../../crates/darner-hle/src/achievements/rarity.rs"]
mod rarity;

pub(crate) use progress::{Applied, Entry, Progress, Store, Sync};

/// `(which, its place in the table, flags)`: the place holds the achievement's number and its percent. Eight registers are saved first.
const COUNTED: usize = 0x220_C530;
const ENTRY: [u8; 12] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53];
const NUMBER: u64 = 0x10;
const PERCENT: u64 = 0x14;

/// How many there are, by number from 1 on, and what each is worth.
const WORTH: [u32; 54] = [
    5, 20, 20, 20, 20, 50, 10, 25, 15, 15, 25, 25, 100, 40, 20, 40, 15, 20, 10, 10, 15, 15, 15, 30, 20, 15, 10, 15, 30, 30, 5, 20, 20, 20, 10, 10, 10,
    10, 40, 10, 20, 20, 5, 5, 5, 5, 5, 5, 5, 5, 20, 15, 15, 15,
];
/// Of these the game does not say how they are come by.
const SECRET: std::ops::RangeInclusive<usize> = 46..=49;

/// Darner's own texts, by language, named as [`darner_core::i18n::language_tag`] names them.
const TEXTS: [(&str, &str); 12] = [
    ("en", include_str!("../../../../locales/en.json")),
    ("cs", include_str!("../../../../locales/cs.json")),
    ("de", include_str!("../../../../locales/de.json")),
    ("es", include_str!("../../../../locales/es.json")),
    ("fr", include_str!("../../../../locales/fr.json")),
    ("it", include_str!("../../../../locales/it.json")),
    ("pl", include_str!("../../../../locales/pl.json")),
    ("pt-BR", include_str!("../../../../locales/pt-BR.json")),
    ("ru", include_str!("../../../../locales/ru.json")),
    ("tr", include_str!("../../../../locales/tr.json")),
    ("zh-CN", include_str!("../../../../locales/zh-CN.json")),
    ("zh-TW", include_str!("../../../../locales/zh-TW.json")),
];

/// Where one profile's progress lives: `<profile folder>\Achievements\progress.txt`. The
/// active profile folder is `<game data>\<title id>` for the first profile and
/// `<game data>\<title id>\profiles\<id>` for the others. A legacy root-level
/// `<root>\data\Achievements\progress.txt` (written before per-profile storage) is read and
/// merged into the first profile's store, never overwritten or removed.
fn profile_folder(data_folder: &Path, profile: Option<&crate::player::profiles::Profile>) -> Option<PathBuf> {
    use crate::player::profiles;
    match profile {
        None => Some(data_folder.to_path_buf()),
        Some(profile) if profile.id == profiles::MAIN => Some(profiles::folder(data_folder, &profile.id)),
        Some(profile) if profiles::valid_id(&profile.id) || profile.id == profiles::BENCHMARK => Some(profiles::folder(data_folder, &profile.id)),
        Some(_) => None,
    }
}

fn profile_paths(data_folder: &Path, legacy_data_dir: &Path, profile: Option<&crate::player::profiles::Profile>) -> Option<(PathBuf, Option<PathBuf>)> {
    use crate::player::profiles;
    let folder = profile_folder(data_folder, profile)?;
    let primary = folder.join("Achievements").join("progress.txt");
    let legacy = profile
        .is_none_or(|profile| profile.id == profiles::MAIN)
        .then(|| legacy_data_dir.join("Achievements").join("progress.txt"))
        .filter(|legacy| *legacy != primary);
    Some((primary, legacy))
}

/// The active profile's data folder (`saves`, `storage`, `Achievements`, ...).
fn active_profile_folder() -> Option<PathBuf> {
    let roots = darner_core::paths::Roots::resolve().ok()?;
    let data = crate::player::profiles::data_folder().unwrap_or_else(|| roots.data_dir());
    profile_folder(&data, crate::player::profiles::active().as_ref())
}

/// Whether this startup belongs to an existing/imported save rather than a genuinely new
/// game. Unknown/unreadable state fails safe to the existing-save quiet sync.
fn existing_save_for_start(profile_folder: Option<&Path>) -> bool {
    match profile_folder {
        Some(folder) => match crate::player::save_share::has_existing_save(folder) {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!("achievements: could not inspect existing save state in {}: {error}; keeping quiet sync", folder.display());
                true
            }
        },
        None => true,
    }
}

/// The active profile's progress path and (for the first profile) the legacy path to merge.
fn paths() -> Option<(PathBuf, Option<PathBuf>)> {
    let roots = darner_core::paths::Roots::resolve().ok()?;
    let data = crate::player::profiles::data_folder().unwrap_or_else(|| roots.data_dir());
    profile_paths(&data, &roots.data_dir(), crate::player::profiles::active().as_ref())
}

/// Reads the active profile's store, merging the first profile's legacy root-level file when
/// present. Writes the merged result once when it changed; a read error on the primary file
/// is returned (and the caller keeps achievements off instead of overwriting it).
fn load_store(primary: &Path, legacy: Option<&Path>) -> std::io::Result<Store> {
    let primary_exists = std::fs::symlink_metadata(primary).is_ok();
    let mut store = if primary_exists { Store::read(primary)? } else { Store::default() };
    if let Some(legacy_path) = legacy
        && std::fs::symlink_metadata(legacy_path).is_ok()
    {
        match Store::read(legacy_path) {
            Ok(legacy_store) => {
                let before = store.clone();
                store.merge(&legacy_store);
                if store != before {
                    store.write(primary)?;
                    tracing::info!("achievements: merged legacy progress {} into {}", legacy_path.display(), primary.display());
                }
            }
            Err(e) if !primary_exists => return Err(e),
            Err(e) => tracing::warn!("achievements: legacy progress {} not read: {e}", legacy_path.display()),
        }
    }
    Ok(store)
}

/// The shared artwork folder under the isolated root (`<root>\data\Achievements`): local
/// icons and background are read from here, independent of the active profile.
fn art_dir_in(roots: &darner_core::paths::Roots) -> PathBuf {
    roots.data_dir().join("Achievements")
}

fn art_dir() -> Option<PathBuf> {
    darner_core::paths::Roots::resolve().ok().map(|roots| art_dir_in(&roots))
}

/// The value of `key` in one of the files of texts, which have one text a line.
fn text_in(all: &str, key: &str) -> Option<String> {
    let name = format!("\"{key}\":");
    let value = all.lines().find_map(|line| line.trim_start().strip_prefix(&name))?;
    let value = value.trim().trim_end_matches(',').strip_prefix('"')?.strip_suffix('"')?;
    let (mut text, mut letters) = (String::new(), value.chars());
    while let Some(c) = letters.next() {
        text.push(match c {
            '\\' => match letters.next()? {
                'n' => '\n',
                't' => '\t',
                'u' => char::from_u32(u32::from_str_radix(&letters.by_ref().take(4).collect::<String>(), 16).ok()?)?,
                other => other,
            },
            c => c,
        });
    }
    Some(text)
}

/// The texts in the player's language: the one named, else that of Windows.
fn texts() -> &'static str {
    static TEXT: OnceLock<&str> = OnceLock::new();
    TEXT.get_or_init(|| {
        let named = std::env::var("DARNER_LANGUAGE").ok().filter(|tag| !matches!(tag.trim(), "" | "auto" | "system"));
        let tag = named.unwrap_or_else(|| {
            let mut name = [0; 85];
            // SAFETY: room for a name as long as they get.
            let n = unsafe { windows_sys::Win32::Globalization::GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
            String::from_utf16_lossy(&name[..(n.max(1) - 1) as usize])
        });
        language(&tag)
    })
}

fn language(tag: &str) -> &'static str {
    let known = darner_core::i18n::language_tag(tag);
    TEXTS.iter().find(|(name, _)| Some(*name) == known).unwrap_or(&TEXTS[0]).1
}

fn text(key: &str) -> String {
    text_in(texts(), key).or_else(|| text_in(TEXTS[0].1, key)).unwrap_or_else(|| key.to_owned())
}

/// The achievements page's trophy glyph (white straight-alpha BGRA 64 x 64), reused from the
/// pause menu's trophy picture (no new artwork).
pub(crate) fn trophy_icon(filled: bool) -> &'static [u8] {
    pause::page_trophy(filled)
}

/// Says on the picture how hard keys press the triggers when one of the player's keys has changed that.
pub(crate) fn tell_of_steps() {
    use darner_input::strength;
    strength::on_step(|lt, rt| {
        let line = text("look.strength.note").replace("{0}", &strength::shown(lt)).replace("{1}", &strength::shown(rt));
        panels::notice(text("look.section.key_strength"), line);
    });
}

/// One as a player reads of it.
pub(crate) struct Shown {
    pub(crate) name: String,
    pub(crate) about: String,
    pub(crate) state: String,
}

static ON: OnceLock<Sender<(u32, u32)>> = OnceLock::new();
static NOW: Mutex<Option<Store>> = Mutex::new(None);

/// Whether they are kept in this run.
fn kept() -> bool {
    ON.get().is_some()
}

fn progress() -> Progress {
    NOW.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(|store| store.progress.clone()).unwrap_or_default()
}

/// All of them as they are; none if they are not kept.
pub(crate) fn shown() -> Vec<Shown> {
    let now = NOW.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(store) = &*now else { return Vec::new() };
    let of = |(i, e): (usize, &Entry)| {
        let about = text(&format!("achievements.{:02}.desc", i + 1));
        Shown {
            name: text(&format!("achievements.{:02}.name", i + 1)),
            about: if SECRET.contains(&(i + 1)) { text("achievements.secret").replace("{0}", &about) } else { about },
            state: if e.unlocked() {
                format!("{}, {} G", text("achievements.hub.unlocked_one"), WORTH[i])
            } else {
                format!("{} %, {} G", e.percent, WORTH[i])
            },
        }
    };
    store.progress.0.iter().enumerate().map(of).collect()
}

/// # Safety
/// `regs` are the registers the engine's function was called with.
unsafe extern "C" fn counted(regs: *mut Regs) {
    // SAFETY: by contract; the second argument is the achievement's place, whose percent the function itself reads first of all.
    let (number, percent) = unsafe {
        let place = (*regs).rdx;
        (((place + NUMBER) as *const u32).read(), ((place + PERCENT) as *const u32).read())
    };
    // (Files and panels are not for the engine's thread to wait for.)
    if let Some(on) = ON.get() {
        let _ = on.send((number, percent));
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Applies one report to `store`; writes only when something actually changed (so repeated or
/// lower reports neither duplicate lines nor touch the file), then logs any write failure.
fn record_with(
    store: &mut Store,
    file: &Path,
    number: u32,
    percent: u32,
    now: u64,
    write: impl FnOnce(&Path, &Store) -> std::io::Result<()>,
) -> Applied {
    let applied = store.apply(number, percent, now);
    if applied.changed {
        if let Err(e) = write(file, store) {
            tracing::warn!("achievements: not kept in {}: {e}", file.display());
        }
        tracing::info!("achievements: {number} is at {percent} %");
    }
    applied
}

/// The game said something of one of them, with an explicit clock (tests use synthetic time).
fn heard_at(file: &Path, number: u32, percent: u32, seconds: u64) -> Applied {
    heard_at_with(
        file,
        number,
        percent,
        seconds,
        &mut |head, line| panels::achievement_unlocked(head, line),
        &mut || sound::play_unlock_sound(),
    )
}

/// Shared flow with injectable visual and sound seams for tests. Only an
/// accepted, dated fresh unlock queues the visual toast and asks for the
/// optional personal sound; quiet-sync, repeat, lower/equal and load reports
/// stay silent. The visual toast is queued before the sound is requested.
fn heard_at_with(
    file: &Path,
    number: u32,
    percent: u32,
    seconds: u64,
    announce: &mut dyn FnMut(&str, &str),
    play_sound: &mut dyn FnMut(),
) -> Applied {
    let mut now = NOW.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(store) = &mut *now else { return Applied::default() };
    let applied = record_with(store, file, number, percent, seconds, |path, state| state.write(path));
    drop(now);
    if applied.changed {
        panels::page_changed();
        // Only a fresh unlock with an observed date shows the notice and plays
        // the optional personal sound; quiet-window reports and unknown-date
        // entries stay silent.
        if applied.dated
            && let Some(worth) = (number as usize).checked_sub(1).and_then(|i| WORTH.get(i))
        {
            let name = text(&format!("achievements.{number:02}.name"));
            let line = text("achievements.unlocked.line").replace("{0}", &name).replace("{1}", &worth.to_string());
            let head = text("achievements.unlocked");
            announce(&head, &line);
            play_sound();
        }
    }
    applied
}

/// The game said something of one of them.
fn heard(file: &Path, number: u32, percent: u32) {
    let _ = heard_at(file, number, percent, unix_now());
}

/// Begins to listen. Without it the game runs as well.
///
/// # Safety
/// The program of this build ([`crate::title::BUILD`]) is mapped at `base` and nothing of it runs yet.
pub(crate) unsafe fn install(base: usize) {
    if std::env::var("DARNER_ACHIEVEMENTS").is_ok_and(|v| matches!(v.trim(), "0" | "off" | "false")) {
        return tracing::info!("achievements: none are kept (DARNER_ACHIEVEMENTS)");
    }
    let begin = || -> Result<PathBuf, String> {
        let (file, legacy) = paths().ok_or("there is no folder for them")?;
        let mut store = load_store(&file, legacy.as_deref()).map_err(|e| format!("{}: {e}", file.display()))?;
        // Existing/imported saves at startup keep the quiet catch-up sync. A genuinely new
        // game (no pre-existing save in this profile) has no old progress to absorb, so its
        // first live unlock is dated and noticed. A failed save-state read fails safe to the
        // quiet sync rather than inventing dates or notices.
        let existing_save = existing_save_for_start(active_profile_folder().as_deref());
        if store.begin_session(existing_save) {
            tracing::info!("achievements: no pre-existing save in this profile; first live unlock notices enabled");
        }
        let (say, says) = channel();
        let its = file.clone();
        let listen = move || says.iter().for_each(|(number, percent)| heard(&its, number, percent));
        std::thread::Builder::new().name("pc-achievements".into()).spawn(listen).map_err(|e| e.to_string())?;
        // SAFETY: by contract; the bytes are compared, and are whole instructions that name no place.
        unsafe { hook_entry(base + COUNTED, &ENTRY, counted) }.map_err(|e| e.to_string())?;
        let _ = ON.set(say);
        *NOW.lock().unwrap_or_else(PoisonError::into_inner) = Some(store);
        Ok(file)
    };
    match begin() {
        Ok(file) => tracing::info!("achievements: kept in {}", file.display()),
        Err(why) => tracing::warn!("achievements: none are kept: {why}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static FLOW_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn flow_lock() -> std::sync::MutexGuard<'static, ()> {
        FLOW_LOCK.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn seeded_store() -> Store {
        Store { progress: Progress::default(), sync: Sync { quiet_started: 0, seeded: true } }
    }

    fn unlock_words(number: u32) -> (String, String) {
        let name = text(&format!("achievements.{number:02}.name"));
        let line = text("achievements.unlocked.line").replace("{0}", &name).replace("{1}", &WORTH[number as usize - 1].to_string());
        (text("achievements.unlocked"), line)
    }

    fn reset_flow(store: Store) {
        *NOW.lock().unwrap_or_else(PoisonError::into_inner) = Some(store);
    }

    fn freeze_flow() {
        *NOW.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    fn drain_global_notices() {
        while crate::panels::preview_current_notice([2560, 1440]).is_some() {}
    }

    fn profile(id: &str, name: &str) -> crate::player::profiles::Profile {
        crate::player::profiles::Profile { id: id.to_owned(), colour: 0, name: name.to_owned() }
    }

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("indica-achievements-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        base
    }

    fn put_save_container(profile_folder: &Path, container: &str) {
        let dir = profile_folder
            .join("saves")
            .join("0009000000000001")
            .join("00000000-0000-0000-0000-00007952987a")
            .join(container)
            .join("v1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("0"), b"synthetic save").unwrap();
    }

    #[test]
    fn startup_existing_save_state_seeds_new_game_and_keeps_quiet_for_existing_save() {
        let folder = scratch("startup-save-state");
        let profile = folder.join("profile");
        assert!(!crate::player::save_share::has_existing_save(&profile).unwrap(), "absent profile has no save");
        assert!(!existing_save_for_start(Some(&profile)), "absent profile is a genuinely new game");
        let mut fresh = Store::default();
        assert!(fresh.begin_session(existing_save_for_start(Some(&profile))));
        assert_eq!(fresh.sync, Sync { quiet_started: 0, seeded: true }, "fresh game skips quiet catch-up");
        let mut existing = Store::default();
        assert!(!existing.begin_session(true));
        assert_eq!(existing.sync, Sync::default(), "existing save keeps the quiet catch-up window");
        std::fs::create_dir_all(profile.join("storage/cache")).unwrap();
        std::fs::write(profile.join("storage/cache/item"), b"storage").unwrap();
        assert!(!crate::player::save_share::has_existing_save(&profile).unwrap());
        let settings = profile
            .join("saves")
            .join("0009000000000001")
            .join("00000000-0000-0000-0000-00007952987a")
            .join("SettingsProfileSettings~0123456789abcdef")
            .join("v1");
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::write(settings.join("0"), b"settings").unwrap();
        assert!(!crate::player::save_share::has_existing_save(&profile).unwrap(), "settings-only container is not a game save");
        put_save_container(&profile, "Player~333dc56ddffd8ea0");
        assert!(crate::player::save_share::has_existing_save(&profile).unwrap(), "real save container detected at startup");
        assert!(existing_save_for_start(Some(&profile)), "real save container is an existing save at startup");
        assert!(existing_save_for_start(None), "missing profile folder fails safe to existing-save quiet sync");
        let mut stale = Store { progress: Progress::default(), sync: Sync { quiet_started: 1_000, seeded: false } };
        assert!(stale.begin_session(false));
        assert_eq!(stale.sync, Sync { quiet_started: 0, seeded: true });
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn fresh_game_delayed_first_report_notifies_and_plays_sound_once() {
        let _flow = flow_lock();
        let folder = scratch("fresh-delayed-first-report-personal");
        let file = folder.join("Achievements").join("progress.txt");
        let profile = folder.join("profile");
        let downloads = folder.join("Downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::write(downloads.join(sound::FILE_NAME), b"synthetic fixture").unwrap();
        assert!(!crate::player::save_share::has_existing_save(&profile).unwrap());
        let mut store = Store::default();
        assert!(store.begin_session(existing_save_for_start(Some(&profile))));
        drain_global_notices();
        reset_flow(store);
        let t0 = 1_800_000_000u64;
        let mut visual = 0usize;
        let sound_attempts = std::cell::Cell::new(0usize);
        let mut play = || {
            sound::trigger_with(true, Some(&downloads), None, &mut |_| {
                sound_attempts.set(sound_attempts.get() + 1);
                Ok(())
            });
        };
        for (number, percent) in [(13, 34), (34, 74), (41, 7)] {
            let before = heard_at_with(&file, number, percent, t0 + 3_180, &mut |_, _| visual += 1, &mut play);
            assert_eq!(before, Applied { changed: true, unlocked: false, dated: false });
            assert_eq!((visual, sound_attempts.get()), (0, 0), "partial report {number} makes no notice/sound");
        }
        let unlock = heard_at_with(&file, 1, 100, t0 + 3_204, &mut |_, _| visual += 1, &mut play);
        assert_eq!(unlock, Applied { changed: true, unlocked: true, dated: true });
        assert_eq!((visual, sound_attempts.get()), (1, 1), "delayed first live unlock: one visual and one personal sound");
        {
            let now = NOW.lock().unwrap_or_else(PoisonError::into_inner);
            assert_eq!(now.as_ref().unwrap().progress.0[0], Entry { percent: 100, got: t0 + 3_204 });
        }
        let duplicate = heard_at_with(&file, 1, 100, t0 + 3_210, &mut |_, _| visual += 1, &mut play);
        assert_eq!(duplicate, Applied::default());
        assert_eq!((visual, sound_attempts.get()), (1, 1), "duplicate adds no second visual or sound");
        let stored = Store::read(&file).unwrap();
        assert_eq!(stored.sync, Sync { quiet_started: 0, seeded: true });
        assert_eq!(stored.progress.0[0], Entry { percent: 100, got: t0 + 3_204 });
        freeze_flow();
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn fresh_game_first_report_100_percent_and_restart_notify_and_sound_once() {
        let _flow = flow_lock();
        let folder = scratch("fresh-first-100-restart-personal");
        let file = folder.join("Achievements").join("progress.txt");
        let profile = folder.join("profile");
        let mut store = Store::default();
        assert!(store.begin_session(existing_save_for_start(Some(&profile))));
        reset_flow(store);
        let t0 = 1_800_000_000u64;
        let mut visual = 0usize;
        let mut sounds = 0usize;
        let first = heard_at_with(&file, 1, 100, t0 + 10, &mut |_, _| visual += 1, &mut || sounds += 1);
        assert_eq!(first, Applied { changed: true, unlocked: true, dated: true });
        assert_eq!((visual, sounds), (1, 1));
        let duplicate = heard_at_with(&file, 1, 100, t0 + 11, &mut |_, _| visual += 1, &mut || sounds += 1);
        assert_eq!(duplicate, Applied::default());
        assert_eq!((visual, sounds), (1, 1));
        put_save_container(&profile, "Player~333dc56ddffd8ea0");
        assert!(existing_save_for_start(Some(&profile)));
        let reloaded = Store::read(&file).unwrap();
        assert_eq!(reloaded.sync, Sync { quiet_started: 0, seeded: true });
        let mut restarted = reloaded;
        assert!(!restarted.begin_session(existing_save_for_start(Some(&profile))));
        reset_flow(restarted);
        let duplicate = heard_at_with(&file, 1, 100, t0 + 20, &mut |_, _| visual += 1, &mut || sounds += 1);
        assert_eq!(duplicate, Applied::default());
        assert_eq!((visual, sounds), (1, 1));
        let next = heard_at_with(&file, 2, 100, t0 + 30, &mut |_, _| visual += 1, &mut || sounds += 1);
        assert_eq!(next, Applied { changed: true, unlocked: true, dated: true });
        assert_eq!((visual, sounds), (2, 2), "restart: new unlock notices and sounds once, duplicate stays silent");
        let stored = Store::read(&file).unwrap();
        assert_eq!(stored.progress.0[0], Entry { percent: 100, got: t0 + 10 });
        assert_eq!(stored.progress.0[1], Entry { percent: 100, got: t0 + 30 });
        freeze_flow();
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn existing_save_quiet_catchup_is_silent_then_fresh_unlock_notifies_and_sounds_once() {
        let _flow = flow_lock();
        let folder = scratch("existing-save-catchup-personal");
        let file = folder.join("Achievements").join("progress.txt");
        let profile = folder.join("profile");
        put_save_container(&profile, "Player~333dc56ddffd8ea0");
        assert!(existing_save_for_start(Some(&profile)));
        let mut store = Store::default();
        assert!(!store.begin_session(existing_save_for_start(Some(&profile))));
        reset_flow(store);
        let t0 = 1_800_000_000u64;
        let mut visual = 0usize;
        let mut sounds = 0usize;
        let partial = heard_at_with(&file, 13, 34, t0, &mut |_, _| visual += 1, &mut || sounds += 1);
        assert_eq!(partial, Applied { changed: true, unlocked: false, dated: false });
        let catchup = heard_at_with(&file, 1, 100, t0 + 24, &mut |_, _| visual += 1, &mut || sounds += 1);
        assert_eq!(catchup, Applied { changed: true, unlocked: true, dated: false });
        assert_eq!((visual, sounds), (0, 0), "existing-save catch-up is silent (no notice or sound)");
        {
            let now = NOW.lock().unwrap_or_else(PoisonError::into_inner);
            assert_eq!(now.as_ref().unwrap().progress.0[0], Entry { percent: 100, got: 0 });
        }
        let duplicate = heard_at_with(&file, 1, 100, t0 + 30, &mut |_, _| visual += 1, &mut || sounds += 1);
        assert_eq!(duplicate, Applied::default());
        assert_eq!((visual, sounds), (0, 0));
        let reloaded = Store::read(&file).unwrap();
        assert_eq!(reloaded.sync, Sync { quiet_started: t0, seeded: false });
        let mut restarted = reloaded;
        assert!(!restarted.begin_session(existing_save_for_start(Some(&profile))));
        reset_flow(restarted);
        let still_quiet = heard_at_with(&file, 2, 50, t0 + 59, &mut |_, _| visual += 1, &mut || sounds += 1);
        assert_eq!(still_quiet, Applied { changed: true, unlocked: false, dated: false });
        assert_eq!((visual, sounds), (0, 0));
        let fresh = heard_at_with(&file, 2, 100, t0 + 60, &mut |_, _| visual += 1, &mut || sounds += 1);
        assert_eq!(fresh, Applied { changed: true, unlocked: true, dated: true });
        assert_eq!((visual, sounds), (1, 1), "after quiet window: one visual and one personal sound");
        let stored = Store::read(&file).unwrap();
        assert!(stored.sync.seeded);
        assert_eq!(stored.progress.0[0], Entry { percent: 100, got: 0 });
        assert_eq!(stored.progress.0[1], Entry { percent: 100, got: t0 + 60 });
        freeze_flow();
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_file_is_under_the_isolated_root_and_follows_the_active_profile() {
        let base = scratch("path");
        let roots = darner_core::paths::Roots::at(&base).unwrap();
        let main = profile("main", "Player 1");
        let second = profile("p2", "Player 2");
        let invalid = profile("../escape", "Bad");
        let shared = base.join("data");
        let data = shared.join("7952987A");
        let legacy = shared.join("Achievements").join("progress.txt");
        assert_eq!(profile_paths(&shared, &shared, None), Some((legacy.clone(), None)));
        assert_eq!(
            profile_paths(&data, &shared, Some(&main)),
            Some((data.join("Achievements").join("progress.txt"), Some(legacy.clone())))
        );
        assert_eq!(
            profile_paths(&data, &shared, Some(&second)),
            Some((data.join("profiles").join("p2").join("Achievements").join("progress.txt"), None))
        );
        assert_eq!(profile_paths(&data, &shared, Some(&invalid)), None, "invalid profile ids never choose a path");
        assert_eq!(art_dir_in(&roots), legacy.parent().unwrap());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn legacy_progress_is_merged_into_the_first_profile_without_duplicate_writes() {
        let base = scratch("legacy");
        let data = base.join("data").join("7952987A");
        let legacy = base.join("data").join("Achievements").join("progress.txt");
        let primary = data.join("Achievements").join("progress.txt");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, "# id percent unlocked_unix\n1 100 500\n2 40 0\n3 100 0\n").unwrap();
        let legacy_before = std::fs::read(&legacy).unwrap();
        // First load merges the legacy file into the first profile's store; legacy file is untouched.
        let first = load_store(&primary, Some(&legacy)).unwrap();
        assert_eq!(first.progress.0[0], Entry { percent: 100, got: 500 });
        assert_eq!(first.progress.0[1], Entry { percent: 40, got: 0 });
        assert_eq!(first.progress.0[2], Entry { percent: 100, got: 0 });
        assert_eq!(std::fs::read(&legacy).unwrap(), legacy_before);
        let primary_bytes = std::fs::read(&primary).unwrap();
        // Reloading with unchanged legacy progress does not rewrite the primary file.
        let second = load_store(&primary, Some(&legacy)).unwrap();
        assert_eq!(second, first);
        assert_eq!(std::fs::read(&primary).unwrap(), primary_bytes);
        // Existing primary progress wins over lower legacy values; a known date upgrades an unknown one.
        let primary_store = Store {
            progress: Progress::of("1 100 400\n2 100 0\n4 70 0\n"),
            sync: Sync { quiet_started: 1_000, seeded: true },
        };
        primary_store.write(&primary).unwrap();
        let merged = load_store(&primary, Some(&legacy)).unwrap();
        assert_eq!(merged.progress.0[0], Entry { percent: 100, got: 400 }, "earliest known date wins");
        assert_eq!(merged.progress.0[1], Entry { percent: 100, got: 0 }, "40 does not lower 100; unknown date stays unknown");
        assert_eq!(merged.progress.0[2], Entry { percent: 100, got: 0 }, "legacy unknown date carried");
        assert_eq!(merged.progress.0[3], Entry { percent: 70, got: 0 }, "primary-only progress kept");
        assert!(merged.sync.seeded && merged.sync.quiet_started == 1_000);
        // A directory in place of the primary file is a read error (never written over).
        let bad = base.join("bad-primary");
        std::fs::create_dir_all(&bad).unwrap();
        assert!(load_store(&bad, None).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_file_is_darners_and_dates_are_honest() {
        let old = "# id percent unlocked_unix\n1 100 123\n34 74 0\n";
        let p = Progress::of(old);
        assert_eq!(p.text(), old);
        assert_eq!(p.unlocked_count(), 1);
        // 100 with no observed date is unlocked, with an unknown date; it never becomes a known date.
        let unknown = Progress::of("# id percent unlocked_unix\n7 100 0\n");
        assert_eq!(unknown.0[6], Entry { percent: 100, got: 0 });
        assert!(unknown.0[6].unlocked() && unknown.0[6].date().is_none());
        // Malformed lines and dates on incomplete entries are ignored; duplicates keep the best.
        assert_eq!(Progress::of("x\n0 100 5\n55 100 5\n2 100\n3 50 0 9\n4 101 0\n5 50 999\n"), Progress::of("5 50 0\n"));
        assert_eq!(Progress::of("5 40 0\n5 100 900\n5 90 300\n").0[4], Entry { percent: 100, got: 900 });
        assert_eq!(Progress::of("5 100 0\n5 100 900\n").0[4], Entry { percent: 100, got: 900 });
        assert_eq!(Progress::of("5 100 900\n5 100 0\n").0[4], Entry { percent: 100, got: 900 });
        assert_eq!(Progress::of("5 100 900\n5 100 300\n").0[4], Entry { percent: 100, got: 300 });
        // Progress never goes down; equal/lower and invalid reports change nothing.
        let mut store = Store::default();
        assert_eq!(store.apply(34, 74, 10), Applied { changed: true, unlocked: false, dated: false });
        assert!(!store.apply(34, 74, 10).changed);
        assert!(!store.apply(34, 20, 55).changed && store.progress.0[33].percent == 74, "it never goes back");
        assert!(![0, 55, u32::MAX].iter().any(|&n| store.apply(n, 100, 1).changed) && !store.apply(2, 101, 1).changed);
    }

    #[test]
    fn quiet_initial_sync_stores_progress_silently_then_dates_fresh_unlocks() {
        let mut store = Store::default();
        // First accepted report starts the 60 s quiet window and is itself quiet.
        let first = store.apply(7, 30, 1_000);
        assert_eq!(first, Applied { changed: true, unlocked: false, dated: false });
        assert_eq!(store.sync, Sync { quiet_started: 1_000, seeded: false });
        // A 100% report during the window is stored unlocked with an unknown date and no notice.
        let quiet_unlock = store.apply(7, 100, 1_030);
        assert_eq!(quiet_unlock, Applied { changed: true, unlocked: true, dated: false });
        assert_eq!(store.progress.0[6], Entry { percent: 100, got: 0 });
        // A second 100 (same or after the window) never backfills or duplicates.
        let before = store.clone();
        assert!(!store.apply(7, 100, 2_000).changed && store == before);
        // Another progress report at 1_059 s is still quiet.
        let still_quiet = store.apply(8, 10, 1_059);
        assert_eq!(still_quiet, Applied { changed: true, unlocked: false, dated: false });
        // The first accepted report at or after 60 s ends the quiet window; a fresh 100 gets its date/notice.
        let fresh = store.apply(9, 100, 1_060);
        assert_eq!(fresh, Applied { changed: true, unlocked: true, dated: true });
        assert_eq!(store.progress.0[8], Entry { percent: 100, got: 1_060 });
        assert!(store.sync.seeded);
        // After seeding, every fresh 100 is dated immediately (including after a reload).
        let encoded = store.text();
        let mut reloaded = Store::of(&encoded);
        assert_eq!(reloaded, store);
        let after = reloaded.apply(10, 100, 2_000);
        assert_eq!(after, Applied { changed: true, unlocked: true, dated: true });
        assert_eq!(reloaded.progress.0[9], Entry { percent: 100, got: 2_000 });
        // Legacy progress without sync metadata parses with no quiet window yet; its dates stay intact.
        let legacy = Store::of("# id percent unlocked_unix\n1 100 123\n");
        assert!(legacy.progress.0[0].unlocked() && legacy.progress.0[0].date() == Some(123));
        assert_eq!(legacy.sync, Sync::default());
        assert_eq!(legacy.text(), "# id percent unlocked_unix\n1 100 123\n");
        // An unlock report below 100 during the quiet window cannot create a date.
        let mut partial = Store::default();
        partial.apply(2, 50, 100);
        assert_eq!(partial.progress.0[1], Entry { percent: 50, got: 0 });
    }

    #[test]
    fn quiet_metadata_round_trips_and_bad_metadata_is_ignored() {
        let store = Store {
            progress: Progress::of("1 100 0\n2 40 0\n"),
            sync: Sync { quiet_started: 1_700_000_000, seeded: false },
        };
        let text = store.text();
        assert_eq!(text, "# id percent unlocked_unix\n# sync 1700000000 0\n1 100 0\n2 40 0\n");
        assert_eq!(Store::of(&text), store);
        let seeded = Store { sync: Sync { quiet_started: 1_700_000_000, seeded: true }, ..store.clone() };
        assert_eq!(seeded.text(), "# id percent unlocked_unix\n# sync 1700000000 1\n1 100 0\n2 40 0\n");
        assert_eq!(Store::of(&seeded.text()), seeded);
        assert_eq!(Store::of("# sync nope 1\n1 20 0\n").sync, Sync::default());
        assert_eq!(Store::of("# sync 50 2\n1 20 0\n").sync, Sync::default());
        assert_eq!(Store::of("# sync 50\n1 20 0\n").sync, Sync::default());
    }

    #[test]
    fn no_duplicate_writes_when_a_report_changes_nothing() {
        let folder = scratch("dup");
        let file = folder.join("Achievements").join("progress.txt");
        let mut store = Store::default();
        let writes = std::cell::Cell::new(0usize);
        let mut record = |number: u32, percent: u32, now: u64| {
            let file = &file;
            record_with(&mut store, file, number, percent, now, |_, state| {
                writes.set(writes.get() + 1);
                state.write(file)
            })
        };
        assert_eq!(record(1, 50, 1_000), Applied { changed: true, unlocked: false, dated: false });
        assert_eq!(writes.get(), 1);
        assert_eq!(record(1, 50, 1_001), Applied::default(), "equal report ignored");
        assert_eq!(record(1, 40, 1_002), Applied::default(), "lower report ignored");
        assert_eq!(record(0, 100, 1_003), Applied::default(), "unknown id ignored");
        assert_eq!(writes.get(), 1, "unchanged reports never rewrite the file");
        assert_eq!(store.apply(1, 100, 1_060), Applied { changed: true, unlocked: true, dated: true });
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn completion_trophy_is_derived_from_all_54_with_honest_dates() {
        let partial = Progress::default();
        let c = completion::derive(&partial);
        assert_eq!((c.id, c.unlocked, c.completed, c.total, c.date), (completion::COMPLETION_ID, false, 0, 54, None));
        let mut p = Progress::default();
        for id in 1..=53 {
            p.0[id - 1] = Entry { percent: 100, got: 1_000 + id as u64 };
        }
        assert!(!completion::derive(&p).unlocked && completion::derive(&p).completed == 53);
        p.0[53] = Entry { percent: 100, got: 2_000 };
        let known = completion::derive(&p);
        assert_eq!((known.unlocked, known.completed, known.total, known.date), (true, 54, 54, Some(2_000)));
        // Any base unlock with an unknown date makes the completion date unknown (never invented).
        p.0[10] = Entry { percent: 100, got: 0 };
        let unknown = completion::derive(&p);
        assert_eq!((unknown.unlocked, unknown.completed, unknown.date), (true, 54, None));
        // A locked entry with a corrupt-looking date is not unlocked and not counted.
        p.0[3] = Entry { percent: 40, got: 0 };
        assert!(!completion::derive(&p).unlocked && completion::derive(&p).completed == 53);
        assert_ne!(completion::COMPLETION_ID, 54);
    }

    #[test]
    fn it_is_written_and_read_again() {
        let folder = scratch("write");
        let file = folder.join("Achievements").join("progress.txt");
        assert_eq!(Store::read(&file).unwrap(), Store::default());
        let mut store = Store::default();
        store.apply(7, 30, 1_000);
        store.write(&file).unwrap();
        assert_eq!(Store::read(&file).unwrap(), store);
        store.apply(7, 100, 1_060);
        store.write(&file).unwrap();
        assert_eq!(Store::read(&file).unwrap(), store);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("# sync 1000 1\n"), "{text}");
        assert!(text.contains("7 100 1060\n"), "{text}");
        // No temporary file is left behind.
        let leftovers: Vec<_> = std::fs::read_dir(file.parent().unwrap()).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".tmp")).collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        // A write that cannot replace the target cleans up its temporary file and leaves the target alone.
        let impossible = folder.join("target-is-a-directory");
        std::fs::create_dir_all(&impossible).unwrap();
        assert!(store.write(&impossible).is_err());
        let leftovers: Vec<_> = std::fs::read_dir(&folder).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".tmp")).collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        assert!(impossible.is_dir());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn every_one_has_its_texts_in_every_language() {
        assert_eq!(WORTH.iter().sum::<u32>(), 1000);
        for (tag, all) in TEXTS {
            for key in (1..=WORTH.len()).flat_map(|n| [format!("achievements.{n:02}.name"), format!("achievements.{n:02}.desc")]) {
                assert!(text_in(all, &key).is_some_and(|t| !t.is_empty()), "{tag}: {key}");
            }
            for key in [
                "achievements.unlocked",
                "achievements.unlocked.line",
                "achievements.title",
                "achievements.hub.unlocked_one",
                "achievements.hub.locked_one",
                "achievements.secret",
                "achievements.date_unknown",
                "achievements.hub.trophy",
                "achievements.hub.trophy_name",
                "achievements.hub.trophy_desc",
                "achievements.hub.trophy_progress",
            ] {
                assert!(text_in(all, key).is_some_and(|t| !t.is_empty()), "{tag}: {key}");
            }
            for key in ["rare", "share", "sort", "rarest", "common"] {
                assert!(text_in(all, &format!("achievements.hub.{key}")).is_some(), "{tag}: {key}");
            }
            let progress = text_in(all, "achievements.hub.trophy_progress").unwrap();
            assert!(progress.contains("{0}") && progress.contains("{1}"), "{tag}: trophy progress placeholders: {progress}");
            assert!(!progress.contains('?') && !progress.contains('\u{FFFD}'), "{tag}: trophy progress corrupted: {progress}");
            let unknown = text_in(all, "achievements.date_unknown").unwrap();
            assert!(!unknown.contains('?') && !unknown.contains('\u{FFFD}'), "{tag}: unknown date corrupted: {unknown}");
        }
        assert!(language("pt-BR") == TEXTS[7].1 && language("xx") == TEXTS[0].1);
        // Every language F1 offers has its texts here, too.
        for (tag, _) in darner_core::i18n::languages() {
            assert!(TEXTS.iter().any(|(name, all)| *name == tag && language(tag) == *all), "{tag}");
        }
        for (asked, tag) in [("tr-TR", "tr"), ("zh_CN.UTF-8", "zh-CN"), ("zh-Hans-CN", "zh-CN"), ("zh-HK", "zh-TW"), ("zh-Hant-TW", "zh-TW"), ("de-AT", "de")] {
            assert!(TEXTS.iter().any(|(name, all)| *name == tag && language(asked) == *all), "{asked}");
        }
        assert_eq!(text_in(r#"  "a": "x \"y\" \u00e9\\","#, "a").as_deref(), Some(r#"x "y" é\"#));
    }

    #[test]
    fn number_and_percent_are_read_from_the_place() {
        let place: [u32; 10] = [0, 0, 0, 0, 12, 40, 0, 0, 0, 0];
        let (say, says) = channel();
        ON.set(say).unwrap();
        // SAFETY: plain numbers.
        let mut regs: Regs = unsafe { std::mem::zeroed() };
        regs.rdx = place.as_ptr() as u64;
        // SAFETY: a place as the engine has them.
        unsafe { counted(&mut regs) };
        assert_eq!(says.try_recv(), Ok((12, 40)));
    }

    fn write_png(path: &Path, w: u32, h: u32, rows: &[u8]) {
        let crc = |bytes: &[u8]| {
            !bytes.iter().fold(!0u32, |c, &b| (0..8).fold(c ^ u32::from(b), |c, _| if c & 1 != 0 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 }))
        };
        let (a, b) = rows.iter().fold((1u32, 0u32), |(a, b), &v| ((a + u32::from(v)) % 65521, (b + (a + u32::from(v)) % 65521) % 65521));
        let mut packed = vec![0x78, 1];
        let last = rows.chunks(65535).count() - 1;
        for (i, part) in rows.chunks(65535).enumerate() {
            packed.push(u8::from(i == last));
            packed.extend((part.len() as u16).to_le_bytes());
            packed.extend((!(part.len() as u16)).to_le_bytes());
            packed.extend(part);
        }
        packed.extend((b << 16 | a).to_be_bytes());
        let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
        let head = [&w.to_be_bytes()[..], &h.to_be_bytes(), &[8, 2, 0, 0, 0]].concat();
        for (kind, data) in [(b"IHDR", head), (b"IDAT", packed), (b"IEND", Vec::new())] {
            let chunk = [&kind[..], &data].concat();
            file.extend((data.len() as u32).to_be_bytes());
            file.extend(&chunk);
            file.extend(crc(&chunk).to_be_bytes());
        }
        std::fs::write(path, file).unwrap();
    }

    /// Isolated CPU-only preview of the CURRENT unmodified unlock toast path:
    /// synthetic first unlock (achievement 1 -> 100%) through heard_at(), real localized English label,
    /// current shared notice/page defaults. Writes a 2560x1440 full-frame PNG over synthetic grey.
    #[test]
    fn preview_current_unlock_toast() {
        let _flow = flow_lock();
        let Some(out) = std::env::var_os("TOAST_PREVIEW_OUT").map(PathBuf::from) else { return };
        std::fs::create_dir_all(&out).unwrap();
        let lang = std::env::var("TOAST_PREVIEW_LANG").unwrap_or_else(|_| "en".into());
        // SAFETY: single filtered test process; set before first locale read.
        unsafe { std::env::set_var("DARNER_LANGUAGE", &lang) };
        let number: u32 = std::env::var("TOAST_PREVIEW_ACHIEVEMENT").unwrap_or_else(|_| "1".into()).parse().unwrap();
        let size_text = std::env::var("TOAST_PREVIEW_PICTURE").unwrap_or_else(|_| "2560x1440".into());
        let (ws, hs) = size_text.split_once('x').unwrap();
        let picture = [ws.parse::<u32>().unwrap(), hs.parse::<u32>().unwrap()];
        let png_name = std::env::var("TOAST_PREVIEW_NAME").unwrap_or_else(|_| "achievement-unlock-toast-current-full-2560x1440.png".into());
        let meta_name = std::env::var("TOAST_PREVIEW_META").unwrap_or_else(|_| "toast-current-metadata.json".into());
        let progress = std::env::temp_dir().join(format!("indica-toast-preview-{}-progress.txt", std::process::id()));
        let _ = std::fs::remove_file(&progress);
        // Seeded state: this fixture is an unlock already past the quiet initial sync, so it paints a notice.
        *NOW.lock().unwrap_or_else(PoisonError::into_inner) = Some(Store {
            progress: Progress::default(),
            sync: Sync { quiet_started: 0, seeded: true },
        });
        assert!(heard_at_with(&progress, number, 100, 1_800_000_000, &mut |head, line| crate::panels::achievement_unlocked(head, line), &mut || {}).dated);
        let pane = crate::panels::preview_current_notice(picture).expect("current unlock toast paints");
        assert!(pane.at[0] + pane.size[0] <= picture[0] && pane.at[1] + pane.size[1] <= picture[1], "toast fits picture");
        let head = text("achievements.unlocked");
        let name = text(&format!("achievements.{number:02}.name"));
        let line = text("achievements.unlocked.line").replace("{0}", &name).replace("{1}", &WORTH[number as usize - 1].to_string());
        let [w, h] = picture;
        let mut rows = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
        for y in 0..h {
            rows.push(0u8);
            for x in 0..w {
                let (px, py) = (x.wrapping_sub(pane.at[0]), y.wrapping_sub(pane.at[1]));
                let [r, g, b] = if px < pane.size[0] && py < pane.size[1] {
                    let t = pane.texels[(py * pane.size[0] + px) as usize];
                    let under = 96 * (255 - (t >> 24)) / 255;
                    [16, 8, 0].map(|at| ((t >> at & 255) + under).min(255) as u8)
                } else {
                    [96, 96, 96]
                };
                rows.extend([r, g, b]);
            }
        }
        write_png(&out.join(&png_name), w, h, &rows);
        let meta = format!("{{\n  \"fixture\": \"isolated CPU fixture: synthetic first unlock through achievements::heard_at -> panels::achievement_unlocked -> notice/page/paint\",\n  \"picture\": [{}, {}],\n  \"pane_at\": [{}, {}],\n  \"pane_size\": [{}, {}],\n  \"head\": \"{}\",\n  \"line\": \"{}\",\n  \"synthetic_unlock\": \"achievement {} -> 100% via achievements::heard_at\",\n  \"language\": \"{}\",\n  \"background\": \"synthetic neutral grey 96,96,96\",\n  \"png\": \"{}\"\n}}\n", w, h, pane.at[0], pane.at[1], pane.size[0], pane.size[1], head, line, number, lang, png_name);
        std::fs::write(out.join(&meta_name), meta).unwrap();
        assert!(progress.is_file(), "synthetic progress write occurred");
        let _ = std::fs::remove_file(&progress);
        let _ = std::fs::remove_file(progress.with_extension("tmp"));
    }

    #[test]
    fn fresh_unlock_plays_sound_once_and_keeps_visual_toast_unchanged() {
        let _flow = flow_lock();
        let folder = scratch("sound-fresh");
        let progress = folder.join("progress.txt");
        let downloads = folder.join("Downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::write(downloads.join(sound::FILE_NAME), b"synthetic fixture").unwrap();
        drain_global_notices();
        reset_flow(seeded_store());

        let mut visual = Vec::new();
        let mut played = Vec::new();
        let applied = heard_at_with(
            &progress,
            1,
            100,
            1_800_000_000,
            &mut |head, line| {
                visual.push((head.to_owned(), line.to_owned()));
                crate::panels::achievement_unlocked(head, line);
            },
            &mut || {
                sound::trigger_with(true, Some(&downloads), None, &mut |path| {
                    played.push(path.to_path_buf());
                    Ok(())
                });
            },
        );
        assert_eq!(applied, Applied { changed: true, unlocked: true, dated: true });
        assert_eq!(visual, vec![unlock_words(1)], "visual toast call and text unchanged");
        assert_eq!(played, vec![downloads.join(sound::FILE_NAME)], "accepted fresh unlock plays once");
        let pane = crate::panels::preview_current_notice([2560, 1440]).expect("unlock toast paints");
        let (head, line) = unlock_words(1);
        crate::panels::achievement_unlocked(head, line);
        let baseline = crate::panels::preview_current_notice([2560, 1440]).expect("direct unlock toast paints");
        assert_eq!(
            (pane.at, pane.size, pane.texels.clone()),
            (baseline.at, baseline.size, baseline.texels.clone()),
            "sound does not change the unlock toast visuals"
        );

        // Repeats, lower/equal and unknown reports stay silent and show no toast.
        let before = NOW.lock().unwrap_or_else(PoisonError::into_inner).as_ref().unwrap().clone();
        for (number, percent, at) in [(1, 100, 1_800_000_001), (1, 99, 1_800_000_002), (1, 40, 1_800_000_003), (0, 100, 1_800_000_004)] {
            let again = heard_at_with(
                &progress,
                number,
                percent,
                at,
                &mut |head, line| panic!("unexpected visual notice: {head}: {line}"),
                &mut || panic!("unexpected sound for ignored report"),
            );
            assert!(!again.changed && !again.dated, "{number}/{percent}: {again:?}");
        }
        assert_eq!(NOW.lock().unwrap_or_else(PoisonError::into_inner).as_ref().unwrap(), &before, "ignored reports do not change stored progress");
        let mut second_sound = 0usize;
        let second = heard_at_with(&progress, 2, 100, 1_800_000_005, &mut |_, _| {}, &mut || second_sound += 1);
        assert_eq!(second, Applied { changed: true, unlocked: true, dated: true });
        assert_eq!(second_sound, 1, "a different accepted fresh unlock plays its own sound once");
        drain_global_notices();
        freeze_flow();
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn quiet_initial_sync_load_is_silent_then_fresh_unlock_plays_once() {
        let _flow = flow_lock();
        let folder = scratch("sound-quiet");
        let progress = folder.join("progress.txt");
        drain_global_notices();
        reset_flow(Store::default());
        let mut visual = 0usize;
        let mut sounds = 0usize;
        let first = heard_at_with(&progress, 7, 30, 1_000, &mut |_, _| visual += 1, &mut || sounds += 1);
        assert_eq!(first, Applied { changed: true, unlocked: false, dated: false });
        assert_eq!((visual, sounds), (0, 0));
        let quiet_unlock = heard_at_with(&progress, 7, 100, 1_030, &mut |_, _| visual += 1, &mut || sounds += 1);
        assert_eq!(quiet_unlock, Applied { changed: true, unlocked: true, dated: false }, "quiet initial sync/load unlock has unknown date and no notice");
        assert_eq!((visual, sounds), (0, 0), "quiet sync/load must stay silent");
        let still_quiet = heard_at_with(&progress, 8, 10, 1_059, &mut |_, _| visual += 1, &mut || sounds += 1);
        assert_eq!(still_quiet, Applied { changed: true, unlocked: false, dated: false });
        assert_eq!((visual, sounds), (0, 0));
        let fresh = heard_at_with(
            &progress,
            9,
            100,
            1_060,
            &mut |head, line| {
                visual += 1;
                assert_eq!((head.to_owned(), line.to_owned()), unlock_words(9));
            },
            &mut || sounds += 1,
        );
        assert_eq!(fresh, Applied { changed: true, unlocked: true, dated: true });
        assert_eq!((visual, sounds), (1, 1), "only the post-sync fresh unlock gets toast and sound once");
        assert!(NOW.lock().unwrap_or_else(PoisonError::into_inner).as_ref().unwrap().progress.0[6].date().is_none());
        freeze_flow();
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn missing_new_sound_file_is_silent_and_visual_toast_is_preserved() {
        let _flow = flow_lock();
        let folder = scratch("sound-missing");
        let progress = folder.join("progress.txt");
        let downloads = folder.join("Downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        drain_global_notices();
        reset_flow(seeded_store());
        let mut visual = Vec::new();
        let mut calls = Vec::new();
        let applied = heard_at_with(
            &progress,
            3,
            100,
            1_700_000_000,
            &mut |head, line| {
                visual.push((head.to_owned(), line.to_owned()));
                crate::panels::achievement_unlocked(head, line);
            },
            &mut || {
                sound::trigger_with(true, Some(&downloads), None, &mut |path| {
                    calls.push(path.to_path_buf());
                    Ok(())
                });
            },
        );
        assert_eq!(applied, Applied { changed: true, unlocked: true, dated: true });
        assert_eq!(visual, vec![unlock_words(3)]);
        assert!(calls.is_empty(), "missing sound file is silent");
        let pane = crate::panels::preview_current_notice([2560, 1440]).expect("toast still paints");
        let (head, line) = unlock_words(3);
        crate::panels::achievement_unlocked(head, line);
        let baseline = crate::panels::preview_current_notice([2560, 1440]).expect("direct unlock toast paints");
        assert_eq!((pane.at, pane.size, pane.texels.clone()), (baseline.at, baseline.size, baseline.texels.clone()));
        freeze_flow();
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn playback_error_is_silent_and_visual_toast_is_preserved() {
        let _flow = flow_lock();
        let folder = scratch("sound-error");
        let progress = folder.join("progress.txt");
        let downloads = folder.join("Downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::write(downloads.join(sound::FILE_NAME), b"synthetic fixture").unwrap();
        drain_global_notices();
        reset_flow(seeded_store());
        let mut visual = Vec::new();
        let mut attempts = Vec::new();
        let applied = heard_at_with(
            &progress,
            4,
            100,
            1_700_000_000,
            &mut |head, line| {
                visual.push((head.to_owned(), line.to_owned()));
                crate::panels::achievement_unlocked(head, line);
            },
            &mut || {
                sound::trigger_with(true, Some(&downloads), None, &mut |path| {
                    attempts.push(path.to_path_buf());
                    Err("simulated playback error".to_owned())
                });
            },
        );
        assert_eq!(applied, Applied { changed: true, unlocked: true, dated: true });
        assert_eq!(visual, vec![unlock_words(4)]);
        assert_eq!(attempts, vec![downloads.join(sound::FILE_NAME)], "playback attempt is bounded once per unlock");
        let pane = crate::panels::preview_current_notice([2560, 1440]).expect("toast still paints after sound error");
        let (head, line) = unlock_words(4);
        crate::panels::achievement_unlocked(head, line);
        let baseline = crate::panels::preview_current_notice([2560, 1440]).expect("direct unlock toast paints");
        assert_eq!((pane.at, pane.size, pane.texels.clone()), (baseline.at, baseline.size, baseline.texels.clone()));
        // A playback error does not disable sound for a later fresh unlock.
        let mut later = 0usize;
        let second = heard_at_with(&progress, 5, 100, 1_700_000_001, &mut |_, _| {}, &mut || {
            sound::trigger_with(true, Some(&downloads), None, &mut |_| {
                later += 1;
                Ok(())
            });
        });
        assert_eq!(second, Applied { changed: true, unlocked: true, dated: true });
        assert_eq!(later, 1);
        freeze_flow();
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn non_personal_build_keeps_visual_toast_and_stays_silent() {
        let _flow = flow_lock();
        let folder = scratch("sound-public");
        let progress = folder.join("progress.txt");
        let downloads = folder.join("Downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::write(downloads.join(sound::FILE_NAME), b"synthetic fixture").unwrap();
        drain_global_notices();
        reset_flow(seeded_store());
        let mut visual = Vec::new();
        let mut calls = Vec::new();
        let applied = heard_at_with(
            &progress,
            1,
            100,
            1_650_000_000,
            &mut |head, line| visual.push((head.to_owned(), line.to_owned())),
            &mut || {
                sound::trigger_with(false, Some(&downloads), None, &mut |path| {
                    calls.push(path.to_path_buf());
                    Ok(())
                });
            },
        );
        assert_eq!(applied, Applied { changed: true, unlocked: true, dated: true });
        assert_eq!(visual, vec![unlock_words(1)], "public visual toast unchanged");
        assert!(calls.is_empty(), "non-personal build never plays sound");
        freeze_flow();
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn unrelated_notices_and_direct_visual_preview_never_play_unlock_sound() {
        let _flow = flow_lock();
        let folder = scratch("sound-unrelated");
        let progress = folder.join("progress.txt");
        drain_global_notices();
        reset_flow(seeded_store());
        let mut visual = 0usize;
        let mut sound = 0usize;
        let partial = heard_at_with(&progress, 2, 40, 1_600_000_000, &mut |_, _| visual += 1, &mut || sound += 1);
        assert_eq!(partial, Applied { changed: true, unlocked: false, dated: false });
        assert_eq!((visual, sound), (0, 0));
        // Other notices and a direct visual preview call are not a fresh unlock.
        crate::panels::notice("Screenshot", "saved.png");
        crate::panels::lasting_notice("Save import", "not applied");
        crate::panels::brief("settings changed");
        let (head, line) = unlock_words(1);
        crate::panels::achievement_unlocked(head, line);
        assert_eq!((visual, sound), (0, 0), "unrelated notices/direct preview stay silent");
        drain_global_notices();
        freeze_flow();
        let _ = std::fs::remove_dir_all(&folder);
    }
}
