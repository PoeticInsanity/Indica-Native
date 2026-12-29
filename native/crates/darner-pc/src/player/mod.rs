//! What the player has besides the game's own (docs/PC_SYSTEM.md, "The player's things"): profiles, saves to share, logs to send, and the game
//! begun anew. The menu's rows call these; each of them comes back at once or after some reading and writing, and none asks anybody anything: what
//! could lose something says [`Done::AsksFirst`] until it is called with `sure`.
pub mod logs;
pub mod profiles;
pub mod save_pending;
pub mod save_recovery;
pub mod save_share;
pub mod zip;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use crate::system;
use profiles::Profile;

/// Which profile plays.
pub(crate) const PROFILE: &str = "DARNER_PROFILE";

/// What came of a wish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Done {
    Yes,
    /// Nothing has changed yet: the player has to say yes to this first.
    AsksFirst(&'static str),
}

/// The folder of the player's data that all profiles share (`settings.ini`, `crashes.log`).
static SHARED: OnceLock<PathBuf> = OnceLock::new();

/// Serializes tests that drive `player::begins` / the global save-recovery session or the
/// isolated root environment across player modules.
#[cfg(test)]
pub(crate) static TEST_ROOT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// At the start, once nobody else plays: settles who does, applies any queued save-management
/// request, puts a save in place that waits for it, and says where the profile's `saves` and
/// `storage` are. `data`: the player's folder, `game`: the one with the game's files. Fails
/// closed on a critical save-recovery guard or journal failure before applying any pending
/// import, and on a failed/invalid queued save request (preserving the pending file).
pub(crate) fn begins(data: &Path, game: &Path) -> Result<PathBuf, String> {
    let pending_config = match darner_core::paths::Roots::resolve() {
        Ok(roots) => Some(roots.config_dir()),
        Err(error) => {
            // Fail-safe visibility: without a resolvable isolated root there is no config
            // area to read the queued request from. Log it clearly; normal startup continues
            // exactly as before and the pending file (if one exists somewhere else) is never
            // guessed or applied.
            tracing::warn!("queued save request not checked: isolated root config directory unavailable: {error}");
            None
        }
    };
    let wanted = std::env::var(PROFILE).ok().map(|id| id.trim().to_owned()).filter(|id| !id.is_empty());
    begins_for(data, game, pending_config.as_deref(), wanted.as_deref())
}

/// [`begins`] with an explicit pending-request config directory and requested profile (tests use
/// synthetic directories and explicit profile ids; production passes the isolated root config
/// directory and `DARNER_PROFILE`).
pub(crate) fn begins_for(data: &Path, game: &Path, pending_config: Option<&Path>, wanted: Option<&str>) -> Result<PathBuf, String> {
    let _ = SHARED.set(data.to_owned());
    let mut all = profiles::load(data);
    let listed = all.len();
    all.push(profiles::benchmark());
    let wanted = wanted.map(|id| id.trim().to_owned()).filter(|id| !id.is_empty());
    let found = wanted.as_ref().and_then(|id| all.iter().find(|p| p.id == *id));
    if let (Some(id), None) = (&wanted, found) {
        tracing::warn!("{PROFILE}={id}: there is no such profile; the first one plays");
    }
    let plays = found.unwrap_or(&all[0]).clone();
    let own = profiles::folder(data, &plays.id);
    if listed > 1 || plays.id != profiles::MAIN {
        tracing::info!("profile {} of {} plays ({}), with its saves in {}", plays.id, listed, plays.name, own.display());
    }
    profiles::set_active(data, plays.clone());
    // Queued save-management requests are applied BEFORE session_start acquires the active
    // guard or writes the pre-launch automatic backup. The N4 APIs re-check inactivity.
    if let Some(config) = pending_config {
        match save_pending::apply_before_session(config, data, &plays) {
            Ok(save_pending::PendingDisposition::None) => {}
            Ok(save_pending::PendingDisposition::Applied(result)) => {
                tracing::info!("queued save request applied before session start: profile={} action={:?}", result.profile_id, result.action);
            }
            Ok(save_pending::PendingDisposition::SkippedMismatch(result)) => {
                tracing::warn!(
                    "queued save request for profile {} skipped while {} plays; request remains queued",
                    result.profile_id,
                    plays.id
                );
            }
            Err(error) => return Err(format!("save request refused to start: {error}")),
        }
    }
    match save_recovery::session_start(data, &own) {
        save_recovery::SessionStart::Ready(_) => {}
        save_recovery::SessionStart::SnapshotWarning(error) => {
            tracing::warn!("save recovery: guard active; optional pre-launch snapshot skipped: {error}");
        }
        save_recovery::SessionStart::Critical(error) => {
            return Err(format!("save recovery refused to start: {error}"));
        }
    }
    if let Some(said) = save_share::start(&own, game) {
        tracing::info!("{said}");
    }
    Ok(own)
}

// ---- Profiles ----------------------------------------------------------------------------------------------------------------------------

/// All profiles, the first one first.
pub fn all_profiles() -> Vec<Profile> {
    SHARED.get().map(|data| profiles::load(data)).unwrap_or_default()
}

/// One more, with saves of its own; `None`: there are as many as there can be. It plays once it is switched to.
pub fn add_profile() -> std::io::Result<Option<Profile>> {
    profiles::add(shared()?)
}

/// Starts the game again with this profile.
pub fn switch_profile(id: &str) -> Result<(), String> {
    if !all_profiles().iter().any(|p| p.id == id) {
        return Err(format!("there is no profile {id}"));
    }
    system::again(vec![(PROFILE, id.to_owned())], Vec::new());
    Ok(())
}

fn shared() -> std::io::Result<&'static Path> {
    SHARED.get().map(PathBuf::as_path).ok_or_else(|| std::io::Error::other("the game has not begun"))
}

// ---- Saves -------------------------------------------------------------------------------------------------------------------------------

fn save_folders() -> std::io::Result<(PathBuf, PathBuf)> {
    save_share::data().zip(save_share::share()).ok_or_else(|| std::io::Error::other("the game has not begun"))
}

/// The save of the profile that plays, in a new zip under `<root>\exports`. (What the game handed in is on disk first.)
pub fn export_save() -> std::io::Result<PathBuf> {
    const AT_MOST: Duration = Duration::from_secs(5);
    let (data, share) = save_folders()?;
    if !system::saves_settle(AT_MOST) {
        return Err(std::io::Error::other("the game is still saving"));
    }
    save_share::export(&data, &share, &format!("save {}", save_share::stamp()))
}

/// What [`import_save`] can take, the newest first.
pub fn saves_to_import() -> Vec<String> {
    save_share::share().map(|share| save_share::exports(&share)).unwrap_or_default()
}

/// Has the save `name` of `Saves` wait for the next start, which puts the one it replaces into a zip first. Behind a yes [`restart`] is next: what
/// the game saves until then is in that zip only.
pub fn import_save(name: &str, sure: bool) -> std::io::Result<Done> {
    let (data, share) = save_folders()?;
    import(&data, &share, name, sure)
}

fn import(data: &Path, share: &Path, name: &str, sure: bool) -> std::io::Result<Done> {
    if !saves_to(share, name) {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("{name} is not in {}", share.display())));
    }
    if !sure && has_a_save(data) {
        return Ok(Done::AsksFirst("This save takes the place of the one you have. That one is zipped into the Saves folder first."));
    }
    save_share::stage(data, share, name)?;
    tracing::info!("the save {name} takes the place of the one there is at the next start");
    Ok(Done::Yes)
}

/// (Only what is offered: a name is no path to somewhere else.)
fn saves_to(share: &Path, name: &str) -> bool {
    save_share::exports(share).iter().any(|n| n == name)
}

/// Whether there is a file in the save's folder.
fn has_a_save(data: &Path) -> bool {
    fn file_in(folder: &Path) -> bool {
        // (A folder that cannot be read may have one.)
        std::fs::read_dir(folder).map_or_else(|e| e.kind() != std::io::ErrorKind::NotFound, |all| all.flatten().any(|e| e.path().is_file() || file_in(&e.path())))
    }
    file_in(&data.join("saves"))
}

// ---- Logs --------------------------------------------------------------------------------------------------------------------------------

/// The logs and settings in a new zip under `<root>\logs`, with the player's
/// name left out of paths. No legacy home or beside-game log folder is read.
pub fn zip_logs() -> std::io::Result<PathBuf> {
    let data = shared()?;
    let roots = darner_core::paths::Roots::resolve().map_err(std::io::Error::other)?;
    let logs_dir = roots.logs_dir();
    let config = roots.config_dir();
    let mut logs: Vec<(&str, PathBuf)> = vec![("logs", logs_dir.clone())];
    let keys = logs::keys(&config);
    let to = logs_dir.clone();
    let mut files = vec![("settings.ini", data.join("settings.ini")), ("crashes.log", data.join("crashes.log"))];
    files.extend(darner_input::mnk::bindings_path().map(|path| ("bindings.ini", path)));
    files.extend(darner_input::controls_ini_path().map(|path| ("controls.ini", path)));
    files.extend(keys.iter().map(|(name, path)| (name.as_str(), path.clone())));
    let named_log = std::env::var_os("DARNER_LOG_FILE").filter(|v| !v.is_empty()).map(PathBuf::from);
    files.extend(named_log.filter(|own| own.parent() != Some(logs_dir.as_path())).map(|own| ("this-run.log", own)));
    logs.retain(|(_, folder)| folder.is_dir());
    logs::collect(&logs, &files, &to, &save_share::stamp().replace(' ', "_"), save_share::dos_now())
}

// ---- The end, and anew -------------------------------------------------------------------------------------------------------------------

/// The game ends as if its window were closed: it is told, and what it handed in to be saved is on disk before it is gone. (Every setting is written
/// as it is changed.)
pub fn save_and_quit() {
    system::end("the player leaves by the menu");
}

/// The same, and it begins again with the profile that plays now.
pub fn restart() {
    system::again(Vec::new(), Vec::new());
}

/// Begins again, and looks before play whether every pipeline is there for this card and its driver; those that are not are compiled.
pub fn preload_and_restart() {
    system::again(vec![(crate::render::ANEW, "look".to_owned())], Vec::new());
}

/// Begins again without the pipelines compiled for this card, which are then all compiled anew. (The programs and lists they are made of stay.)
pub fn clear_shaders_and_restart(sure: bool) -> Done {
    if !sure {
        return Done::AsksFirst("Every shader is compiled again before the game starts. That takes many minutes.");
    }
    system::again(vec![(crate::render::ANEW, "clear".to_owned())], Vec::new());
    Done::Yes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_that_is_there_is_not_replaced_without_a_yes() {
        let at = std::env::temp_dir().join(format!("larp-player-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&at);
        let (data, share) = (at.join("data"), at.join("share"));
        let put = |path: PathBuf, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        put(share.join("theirs/saves/a/0"), "theirs");
        // Nothing to lose.
        std::fs::create_dir_all(data.join("saves/a")).unwrap();
        assert!(!has_a_save(&data) && !has_a_save(&at.join("nowhere")));
        assert_eq!(import(&data, &share, "theirs", false).unwrap(), Done::Yes);
        std::fs::remove_dir_all(data.join("import-pending")).unwrap();
        put(data.join("saves/a/0"), "mine");
        assert!(matches!(import(&data, &share, "theirs", false).unwrap(), Done::AsksFirst(_)));
        assert!(!save_share::staged(&data));
        assert_eq!(import(&data, &share, "theirs", true).unwrap(), Done::Yes);
        assert!(save_share::staged(&data) && std::fs::read_to_string(data.join("saves/a/0")).unwrap() == "mine");
        assert!(import(&data, &share, r"..\data", true).is_err());
        std::fs::remove_dir_all(&at).unwrap();
    }
}
