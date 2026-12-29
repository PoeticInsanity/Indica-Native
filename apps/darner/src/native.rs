//! The game as a Windows program of its own (`native/`, from Hustler by CoinTosser, GPL-3.0-or-later): a start without arguments makes that program
//! from the player's own copy of the game and starts it.
//!
//! All of it lies in the isolated root's folder `runtime\native`, and a player is given `Indica.exe` alone:
//!
//! - `darner_native.dll`, `darner-native.exe` and Microsoft's `D3D12\D3D12Core.dll` are carried and written there ([`parts`]);
//! - `render.pack` is made there once from the game's files ([`making`]);
//! - `render.raw.pack` is made there for players who want raw reflections (`rr_raw`), beside the other, which stays as it is ([`raw`]);
//! - `render.more.pack` is made there of programs the game asked for that its own files do not have, as mods bring them ([`more`]);
//! - `render.pipelines`, the list of the engine's pipelines, is no part of the game's files: only the game having run says it. `Indica.exe` carries one,
//!   and it is joined with what the engine created here ([`making::list`]), so a first start has everything made before play ([`prepare`]). A build
//!   without that list does without: before play only what needs none is made, and the rest once the first session is over;
//! - `darner.exe`, the game's program, is made by `darner-native.exe` at every start that finds another version of it;
//! - what this card's driver makes of the pipelines goes into the cache folder before the first play ([`prepare`]).
//!
//! Files the game itself lacks are named before all that, and the player decides ([`files`]).
//! None of that can be put there while an earlier game has not ended; where that would leave out a new version, the player is asked to end it ([`still`]).
//! Where any of this cannot be, the game does not start, and the player is told why.

mod card;
mod files;
mod label;
mod making;
mod parts;
mod pending;
mod pending_ui;
mod prepare;
mod programs;
mod still;

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::preload_ui::{self, Look, Outcome, PREPARING};

/// Hidden helpers allocate no console window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The build of the game `native/` is for: the BLAKE3 of its executable (`native/`'s `title::BUILD`).
const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
/// Its file.
const GAME: &str = "game_scarlett_master.exe";
/// The program made: NVIDIA's profile goes by this name.
const PROGRAM: &str = "darner.exe";
/// What the program's log says once all of ours is in place, and how long a start may take to get there.
const BEGINS: &str = "everything is in place; the game begins";
const START: Duration = Duration::from_secs(90);
/// The fallback log's file name under `<root>\logs` when the play log cannot
/// be made (`native/crates/darner-core/src/logging.rs`).
const LOG_FALLBACK: &str = "native.log";
/// How long converting what mods brought may take. (It is seconds.)
const PATIENCE_FOR_MODS: Duration = Duration::from_secs(180);
/// Behind it, or without a log, the program is watched for so long.
const WATCHED: Duration = Duration::from_secs(10);

const MAKING: Look = Look {
    title: "native.make.title",
    about: "native.make.about",
    // (Nothing begins without them.)
    play: None,
    kept: "native.make.kept",
    check: false,
};
static MAKING_KNOWN: Look = MAKING;
/// The same where no list of pipelines is there yet.
static MAKING_FIRST: Look = Look { about: "native.make.first", ..MAKING };
/// Starts the game's Windows program. `console`: which one the command line says it is, before the menu's choice. `log`: this start's; the program's own
/// lies beside it.
pub(crate) fn start(game: &Path, console: Option<crate::Console>, log: Option<&Path>) -> Result<()> {
    let beside = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.to_owned())).context("this program's folder")?;
    let roots = darner_core::paths::Roots::resolve()?;
    let folder = roots.native_runtime_dir();
    if parts::PARTS.is_empty() && !folder.is_dir() {
        bail!("this build of Indica.exe was made without the game's Windows program");
    }
    // (It runs in that folder, where the way to the game from here leads elsewhere.)
    let game = &std::path::absolute(game).unwrap_or_else(|_| game.to_owned());
    let settings = crate::title::settings_file(game);
    let kept = |key: &str| settings.as_deref().and_then(|s| darner_hle::settings::menu_value(s, key));
    // (What is shown before the game is there speaks the menu's language too.)
    darner_core::i18n::initialize(kept("language").as_deref());
    if std::env::var("DARNER_ENGINE").ok().or_else(|| kept("engine")).is_some_and(|engine| engine.trim().eq_ignore_ascii_case("classic")) {
        println!("native         the settings ask for Classic, which this version no longer has");
    }
    let threads = threads(std::env::var("DARNER_PRELOAD_JOBS").ok().or_else(|| workers(settings.as_deref())).as_deref());
    let cvv = cvv(std::env::var("DARNER_CVV").ok().as_deref(), settings.as_deref().and_then(|s| darner_hle::settings::layer_value(s, "nvapi_cvv")).as_deref());
    match native(game, console, &beside, &folder, log, threads, cvv) {
        // (Two games would write over each other's saves.)
        Err(why) if runs(&folder.join(PROGRAM)) => {
            println!("native         the game is running already ({why:#})");
            Ok(())
        }
        came => came,
    }
}

/// The preload's workers as they are kept: by the menu in the settings, and where it has nothing, by an earlier version's in the menu's file.
fn workers(settings: Option<&Path>) -> Option<String> {
    let (settings, key) = (settings?, "preload_workers");
    let chosen = darner_hle::settings::layer_value(settings, key).filter(|n| !n.trim().eq_ignore_ascii_case("default"));
    chosen.or_else(|| darner_hle::settings::menu_value(settings, key))
}

/// The preload's workers as the program that compiles takes them, for which 1 is all of the processor's threads but two.
fn threads(asked: Option<&str>) -> usize {
    match asked.and_then(|n| n.trim().parse::<usize>().ok()) {
        None | Some(0) => 1,
        Some(n) => n.max(2),
    }
}

/// Whether the native program will ask NVIDIA's driver for memory of the card the processor writes (`nvapi_cvv`): as it reads its environment, then the
/// settings.
fn cvv(asked: Option<&str>, kept: Option<&str>) -> bool {
    is_on(asked, kept)
}

/// A switch as the native program reads it: the environment, then what is kept; off if neither says anything.
pub(crate) fn is_on(asked: Option<&str>, kept: Option<&str>) -> bool {
    let chosen = |text: Option<&str>| match text?.trim().to_ascii_lowercase().as_str() {
        "on" | "1" | "true" | "yes" => Some(true),
        "off" | "0" | "false" | "no" => Some(false),
        _ => None,
    };
    chosen(asked).or_else(|| chosen(kept)).unwrap_or(false)
}

fn native(game: &Path, console: Option<crate::Console>, beside: &Path, folder: &Path, log: Option<&Path>, threads: usize, cvv: bool) -> Result<()> {
    let program = folder.join(PROGRAM);
    let build = blake3::hash(&std::fs::read(game).with_context(|| format!("reading {}", game.display()))?).to_hex();
    if build.as_str() != BUILD {
        bail!("this is another version of the game than the native program is for (its BLAKE3 is {build})");
    }
    // First-run choices appear once in the prep window before anything that
    // depends on the settings (presets, Raw reflections/pack, parts, pipelines).
    if !crate::first_run::gate(game)? {
        return Ok(());
    }
    #[cfg(darner_private_preview)]
    {
        let written = crate::preview_mods::install(crate::title::settings_file(game).as_deref())
            .map_err(|why| anyhow::anyhow!("embedded private-preview optional-mod payload setup failed: {why}"))?;
        if written > 0 {
            println!("native         wrote {written} embedded private-preview optional-mod files");
        }
    }
    let card = card::ask(cvv)?;
    if let Some(why) = card::without_resizable_bar(&card, cvv) {
        println!("native         no Resizable BAR ({why}): what the processor writes goes to the card by copies, which is slower");
    }
    // (Its programs are made for one kind of card, and again when another is put in.)
    let made_for = format!("{build} {}", card::kind(&card));
    let config = darner_core::Config::load()?;
    let named = |what: &str| log.map(|log| log.with_file_name(format!("{}-{what}.log", log.file_stem().unwrap_or_default().to_string_lossy())));
    let job = prepare::Job { program: program.clone(), threads, log: named("native-pipelines"), card, cache: config.cache_dir.clone() };
    // (Closed a moment ago, it is still there for a little. All that is done before play would be left out.)
    let mut list_error: Option<String> = None;
    let renew = gone(&program, CLOSING)
        || match still::ask(&program, parts::outdated(folder, parts::PARTS)) {
            still::Then::Renew => true,
            still::Then::Old => false,
            still::Then::Nothing => return Ok(()),
        };
    // After the first-run choices and before any preparation, on the fast path too: offer any
    // vendor SDK files the start would use that the native renderer cannot find. The offer is
    // console-free explicit GUI consent; no UI/no answer fetches nothing and fails closed.
    crate::sdk_offer::start_offer(game);
    if renew {
        // (Before the long work, so that nobody has to wait for the question; so is the next.)
        if !files::go_on(game, folder) {
            return Ok(());
        }
        if let Some(data) = crate::title::settings_file(game).as_deref().and_then(Path::parent)
            && !crate::profile_pick::before_play(data)
        {
            return Ok(());
        }
        let written = parts::write(folder, parts::PARTS)?;
        if !written.is_empty() {
            println!("native         wrote {} to {}", written.join(", "), folder.display());
        }
        parts::runtime(folder, beside)?;
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join("System32");
        let put = parts::cpp_runtime(folder, game.parent().context("the game's folder")?, &system)?;
        if !put.is_empty() {
            println!("native         Windows lacks {}: the game's own go beside its program", put.join(", "));
        }
        // The vendor-SDK offer above has already run (on every start that reaches play).
        // Only the isolated root's cache is used; legacy carry-over lists are retired.
        let from = crate::pipeline_list::lists_in(&config.cache_dir.join("pipelines"));
        list_error = list(folder, game, &from);
        if !make(game, folder, &made_for, &job)? {
            return Ok(());
        }
        if wants_raw(crate::title::settings_file(game).as_deref(), |var| std::env::var(var).ok()) && making::wants_raw(folder, &made_for) {
            // (The game goes without them.)
            raw(game, folder, &made_for).unwrap_or_else(|why| {
                println!("native         no raw reflections: {why:#}");
                // (One for another card or game would be taken for them.)
                making::forget_raw(folder);
            });
        }
        // (Nor does it need these.)
        more(game, folder, &made_for, &config.cache_dir.join("pipelines/pc/programs-wanted.bin"))
            .unwrap_or_else(|why| println!("native         programs of mods are left out: {why:#}"));
        let made = Command::new(folder.join(parts::MAKER))
            .arg("pc-program")
            .args([game, &program])
            .arg(crate::header::build_name())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .context("making the game's Windows program")?;
        if !made.status.success() {
            bail!("the game's Windows program was not made: {}", String::from_utf8_lossy(&made.stderr).trim());
        }
    }
    // (A game that runs already has read its settings, and may write them.)
    if !runs(&program)
        && let Some(settings) = crate::title::settings_file(game)
    {
        crate::title::fit_to_monitor(&settings, console);
    }
    let around = |run: &mut Command| -> Result<()> {
        run.current_dir(folder)
            .env("DARNER_GAME_DIR", game.parent().context("the game's folder")?)
            .env("DARNER_OUTER_WATCH", "1");
        // The child resolves the same isolated root from INDICA_ROOT / the
        // default; no legacy DARNER_* storage markers are passed.
        // (It may start itself again with raw reflections turned on, and has them made by us then.)
        if let Some(by) = std::env::current_exe().ok().and_then(|own| raw_by(&own, game, &made_for)) {
            run.env(RAW_BY, by);
        }
        let models = beside.join("dlss");
        if std::env::var_os("DARNER_DLSS_PATH").is_none() && models.is_dir() {
            run.env("DARNER_DLSS_PATH", models);
        }
        if let Some(console) = console {
            run.env("DARNER_CONSOLE", console.name());
        }
        Ok(())
    };
    // N2: anything not prepared before play is deferred to the next direct
    // start. No background `native-later` process is spawned.
    let (mut deferred, mut skipped) = (false, String::new());
    // (Twice where the first time finds that the programs came to harm on the disk: they are made again in between.)
    for again in [true, false] {
        if runs(&program) || job.is_done() {
            break;
        }
        skipped.clear();
        // (Before a first session only what needs no list is made.)
        let first = !job.has_list();
        deferred = first;
        if first {
            let why = list_error.as_deref().map(|why| format!(" ({why})")).unwrap_or_default();
            println!("native         no list of the game's pipelines yet: those of compute are made before play, the rest at the next start; this first session may stutter{why}");
        }
        if let Some(why) = job.no_room() {
            println!("native         pipelines are not made before play: {why}");
            skipped = why;
        } else {
            let mut other = job.command("native-prepare")?;
            around(&mut other)?;
            match preload_ui::show(other, &PREPARING) {
                Outcome::Finished(ended) => {
                    let finished = preload_ui::finished();
                    if completed(&ended, finished) {
                        deferred = first;
                    } else {
                        let why = preload_ui::why().unwrap_or_else(|| match &ended {
                            Ok(status) if status.success() => "the work ended before its last line".to_owned(),
                            Ok(status) => status.to_string(),
                            Err(error) => error.to_string(),
                        });
                        println!("native         not every pipeline was made before play: {why}");
                        skipped = format!("not all were made: {why}");
                        deferred = true;
                    }
                }
                Outcome::PlayNow => {
                    deferred = true;
                    skipped = "the player did not want to wait".to_owned();
                    break;
                }
                Outcome::Quit => return Ok(()),
            }
        }
        if !again || making::missing(folder, &made_for, &making::STEPS).is_empty() {
            break;
        }
        println!("native         the file of the game's programs came to harm on the disk since it was made");
        if !make(game, folder, &made_for, &job)? {
            return Ok(());
        }
    }
    let mut run = Command::new(&program);
    around(&mut run)?;
    if deferred && std::env::var_os("DARNER_PC_RENDER_PREPARE").is_none() {
        // (It would open the same window once more. The game's log says why, and a start the menu asks for to have them made does not heed it.)
        let why = if skipped.is_empty() { "what needs no list was made; the rest waits for the next start" } else { &skipped };
        run.env("DARNER_PC_RENDER_PREPARE", format!("deferred: {}", why.replace('\0', " ")));
    }
    let its = named("native");
    if let Some(its) = &its {
        run.env("DARNER_LOG_FILE", its);
    }
    // (Not our pipes: they end with this process. The host is GUI-subsystem;
    // CREATE_NO_WINDOW keeps any console helper from flashing.)
    run.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    let roots = darner_core::paths::Roots::resolve()?;
    let config_dir = roots.config_dir();
    let fallback_log = roots.logs_dir().join(LOG_FALLBACK);
    let data_dir = crate::title::settings_file(game).and_then(|settings| settings.parent().map(Path::to_path_buf));
    // Normal launches without a queued save request stay no-prompt, even on the fast path.
    // A queued request (valid or invalid) always shows the preparation/launch window.
    let pending = pending::read_pending(&config_dir);
    let running = if pending.requires_prompt() {
        supervise_pending(&mut run, &config_dir, data_dir.as_deref(), its.as_deref(), folder, &fallback_log)?
    } else {
        let running = run.spawn().with_context(|| format!("starting {}", program.display()))?;
        println!("native         {}", program.display());
        Some(running)
    };
    if let Some(running) = running {
        watch(running, its.as_deref(), folder, &fallback_log)?;
    }
    Ok(())
}

/// Launches the game with a queued save-management request present, keeping the Indica
/// preparation/launch window (or its notice fallback) in front until the outcome is known.
/// Returns the running game child to watch, or `None` when the player quit or discarded nothing.
fn supervise_pending(
    run: &mut Command,
    config_dir: &Path,
    data_dir: Option<&Path>,
    log: Option<&Path>,
    folder: &Path,
    fallback_log: &Path,
) -> Result<Option<std::process::Child>> {
    let profiles = data_dir.map(darner_hle::profiles::load).unwrap_or_default();
    loop {
        match pending::read_pending(config_dir) {
            pending::PendingRead::Missing => {
                let child = run.spawn().with_context(|| format!("starting the game from {}", folder.display()))?;
                println!("native         starting the game");
                return Ok(Some(child));
            }
            pending::PendingRead::Invalid(error) => {
                let outcome = pending_ui::run(
                    config_dir.to_path_buf(),
                    pending_ui::Source::Invalid(error.clone()),
                    data_dir,
                    log,
                    fallback_log,
                );
                match outcome {
                    pending_ui::WindowResult::DiscardAndContinue => continue,
                    pending_ui::WindowResult::Retry => continue,
                    pending_ui::WindowResult::Quit => return Ok(None),
                    pending_ui::WindowResult::Continue(_) => continue,
                    pending_ui::WindowResult::ChildStopFailed(error) => {
                        bail!("could not stop the previous game process safely: {error}")
                    }
                    pending_ui::WindowResult::NoWindow(_) => match fallback_invalid(config_dir, &error, &profiles, log) {
                        pending_ui::FallbackDecision::DiscardAndContinue => continue,
                        pending_ui::FallbackDecision::Retry => continue,
                        pending_ui::FallbackDecision::Quit => return Ok(None),
                    },
                }
            }
            pending::PendingRead::Valid(request) => {
                let _ = pending::clear_result(config_dir);
                let child = run.spawn().with_context(|| format!("starting the game from {}", folder.display()))?;
                println!("native         starting the game");
                let outcome = pending_ui::run(
                    config_dir.to_path_buf(),
                    pending_ui::Source::Game { child, request: request.clone() },
                    data_dir,
                    log,
                    fallback_log,
                );
                match outcome {
                    pending_ui::WindowResult::Continue(child) => return Ok(Some(child)),
                    pending_ui::WindowResult::DiscardAndContinue => continue,
                    pending_ui::WindowResult::Retry => continue,
                    pending_ui::WindowResult::Quit => return Ok(None),
                    pending_ui::WindowResult::ChildStopFailed(error) => {
                        bail!("could not stop the previous game process safely: {error}")
                    }
                    pending_ui::WindowResult::NoWindow(child) => {
                        let Some(child) = child else { continue };
                        match fallback_game(config_dir, &request, child, &profiles, log, fallback_log)? {
                            FallbackFlow::Continue(child) => return Ok(Some(child)),
                            FallbackFlow::Retry => continue,
                            FallbackFlow::Quit => return Ok(None),
                        }
                    }
                }
            }
        }
    }
}

enum FallbackFlow {
    Continue(std::process::Child),
    Retry,
    Quit,
}

fn fallback_invalid(config_dir: &Path, error: &str, profiles: &[darner_hle::profiles::Profile], log: Option<&Path>) -> pending_ui::FallbackDecision {
    let mut discard_error = None;
    loop {
        let view = pending_ui::ViewData::Failed {
            request: None,
            error: error.to_owned(),
            child_ended: false,
            invalid: true,
            discard_error: discard_error.clone(),
        };
        let scene = pending_ui::scene(&view, profiles, log);
        match pending_ui::fallback_decision(&scene) {
            pending_ui::FallbackDecision::DiscardAndContinue => match pending::clear_pending(config_dir).and_then(|_| pending::clear_result(config_dir)) {
                Ok(()) => return pending_ui::FallbackDecision::DiscardAndContinue,
                Err(failure) => discard_error = Some(failure),
            },
            other => return other,
        }
    }
}

fn stop_fallback_child(child: &mut std::process::Child, code: u8) -> Result<()> {
    match pending::prepare_follow_up(code, Some(child), pending::ChildStopPolicy::PRODUCTION, |tick| std::thread::sleep(tick)) {
        Ok(_) => Ok(()),
        Err(error) => bail!("could not stop the previous game process safely: {error}"),
    }
}

fn fallback_game(
    config_dir: &Path,
    request: &pending::PendingRequest,
    mut child: std::process::Child,
    profiles: &[darner_hle::profiles::Profile],
    log: Option<&Path>,
    fallback_log: &Path,
) -> Result<FallbackFlow> {
    loop {
        let phase = loop {
            let exited = match child.try_wait()? {
                Some(status) => Some(status.to_string()),
                None => None,
            };
            let exited_now = exited.is_some();
            let said = said(log, fallback_log);
            let begun = said.as_ref().is_some_and(|(_, text)| text.contains(BEGINS));
            let log_error = said.as_ref().and_then(|(_, text)| cannot(text)).or(exited.map(|status| format!("exit status {status}")));
            let active = active_profile(profiles);
            let phase = pending::phase_from(config_dir, request, exited_now, begun, Some(active), log_error);
            if !matches!(phase, pending::LaunchPhase::Waiting) {
                break phase;
            }
            std::thread::sleep(Duration::from_millis(120));
        };
        match phase {
            pending::LaunchPhase::Applied(result) => {
                let view = pending_ui::ViewData::Applied { request: request.clone(), result };
                pending_ui::fallback_notice(&pending_ui::scene(&view, profiles, log));
                return Ok(FallbackFlow::Continue(child));
            }
            pending::LaunchPhase::Mismatch(result) => {
                let view = pending_ui::ViewData::Mismatch { request: request.clone(), result };
                pending_ui::fallback_notice(&pending_ui::scene(&view, profiles, log));
                return Ok(FallbackFlow::Continue(child));
            }
            pending::LaunchPhase::Failed { error, child_ended } => {
                let mut discard_error = None;
                loop {
                    let view = pending_ui::ViewData::Failed {
                        request: Some(request.clone()),
                        error: error.clone(),
                        child_ended,
                        invalid: false,
                        discard_error: discard_error.clone(),
                    };
                    let scene = pending_ui::scene(&view, profiles, log);
                    match pending_ui::fallback_decision(&scene) {
                        pending_ui::FallbackDecision::DiscardAndContinue => {
                            // Stop the old game child before clearing/continuing so it cannot
                            // overlap the normal launch that follows; fail closed if it cannot
                            // be stopped.
                            stop_fallback_child(&mut child, pending::FOLLOW_UP_DISCARD)?;
                            match pending::clear_pending(config_dir).and_then(|_| pending::clear_result(config_dir)) {
                                Ok(()) => return Ok(FallbackFlow::Retry),
                                Err(failure) => discard_error = Some(failure),
                            }
                        }
                        pending_ui::FallbackDecision::Retry => {
                            stop_fallback_child(&mut child, pending::FOLLOW_UP_RETRY)?;
                            return Ok(FallbackFlow::Retry);
                        }
                        pending_ui::FallbackDecision::Quit => {
                            // Quit must not leave a still-starting game attached to nothing.
                            stop_fallback_child(&mut child, pending::FOLLOW_UP_QUIT)?;
                            return Ok(FallbackFlow::Quit);
                        }
                    }
                }
            }
            pending::LaunchPhase::Waiting => unreachable!(),
        }
    }
}

fn active_profile(profiles: &[darner_hle::profiles::Profile]) -> (String, String) {
    let wanted = std::env::var("DARNER_PROFILE").ok().map(|id| id.trim().to_owned()).filter(|id| !id.is_empty());
    let id = wanted.or_else(|| profiles.first().map(|profile| profile.id.clone())).unwrap_or_else(|| darner_hle::profiles::MAIN.to_owned());
    let name = profiles.iter().find(|profile| profile.id == id).map(|profile| profile.name.clone()).unwrap_or_else(|| "Player 1".to_owned());
    (id, name)
}

/// Waits until the game has begun. `Err`: it ended before.
fn watch(mut game: std::process::Child, log: Option<&Path>, folder: &Path, fallback_log: &Path) -> Result<()> {
    let started = Instant::now();
    let mut begun = log.is_none().then_some(started);
    while begun.map_or(started.elapsed() < START, |begun| begun.elapsed() < WATCHED) {
        if let Some(ended) = game.try_wait()? {
            if ended.success() {
                return Ok(());
            }
            let said = said(log, fallback_log);
            let why = said.as_ref().and_then(|(_, text)| cannot(text)).unwrap_or_else(|| in_words(ended.code()).map_or_else(|| ended.to_string(), str::to_owned));
            let its = match said {
                None if wrong_library(ended.code()) => strange_libraries(folder),
                Some((at, _)) => format!(" (its log: {})", at.display()),
                None if log.is_some() => match label::says(&folder.join(PROGRAM)) {
                    Some(why) => format!(" ({why})"),
                    None => " (it left no log: something ended it before it began, or lets it write nowhere)".to_owned(),
                },
                None => String::new(),
            };
            bail!("the game ended while starting: {why}{its}");
        }
        if begun.is_none() && said(log, fallback_log).is_some_and(|(_, text)| text.contains(BEGINS)) {
            begun = Some(Instant::now());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

/// What an exit code of the game's stands for, where the number alone helps nobody: the one it ends with once the card is lost.
fn in_words(code: Option<i32>) -> Option<&'static str> {
    const REMOVED: i32 = 0x887A_0005_u32 as i32;
    (code == Some(REMOVED)).then_some("the graphics card or its driver stopped answering. Restart the PC, then start the game again")
}

/// Windows could not put the program together: a library lacks what is asked of it, is missing, or is no 64-bit one.
fn wrong_library(code: Option<i32>) -> bool {
    const CODES: [u32; 3] = [0xC000_0139, 0xC000_0135, 0xC000_007B];
    code.is_some_and(|code| CODES.contains(&(code as u32)))
}

/// The libraries in the program's folder that are none of ours: Windows takes them in place of its own.
fn strange_libraries(folder: &Path) -> String {
    const OURS: [&str; 2] = ["darner_native.dll", "darner_nvngx.dll"];
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().filter_map(|file| file.file_name().into_string().ok());
    let mut names: Vec<_> = files.filter(|name| name.to_ascii_lowercase().ends_with(".dll") && !OURS.iter().any(|ours| name.eq_ignore_ascii_case(ours))).collect();
    names.sort_unstable();
    if names.is_empty() {
        return " (Windows found a library it needs missing or damaged: install Microsoft's Visual C++ Redistributable for x64 again)".to_owned();
    }
    format!(" (Windows could not use a library it found. These are not Darner's: {}. Move them out of {} and start again)", names.join(", "), folder.display())
}

/// What the program has said so far, and where: in the log it was given, else in the root logs fallback.
fn said(log: Option<&Path>, fallback: &Path) -> Option<(PathBuf, String)> {
    log.into_iter().map(Path::to_path_buf).chain(std::iter::once(fallback.to_path_buf())).find_map(|at| {
        let text = std::fs::read(&at).ok().filter(|text| !text.is_empty())?;
        Some((at, String::from_utf8_lossy(&text).into_owned()))
    })
}

/// Why the program's log says that the game cannot start, or where and why it ended.
fn cannot(log: &str) -> Option<String> {
    let why = |line: &str| ["the game cannot start: ", "the game ends here: "].iter().find_map(|mark| Some(line.split_once(mark)?.1.trim().to_owned()));
    log.lines().rev().find_map(why)
}

/// The list of pipelines this program carries, if it was built with one.
pub(crate) fn given_list() -> Result<Option<Vec<u8>>> {
    parts::GIVEN.as_ref().map(|given| given.bytes()).transpose()
}

/// Has the list of pipelines made from the one this program carries and those of earlier runs. (That it cannot be is no reason for anything: the program
/// does without.) Returns the reason when making it failed, so the start can say why preparation fell back to no list.
fn list(folder: &Path, game: &Path, from: &[PathBuf]) -> Option<String> {
    match making::list(folder, game, from, parts::GIVEN.as_ref()) {
        Ok(None) => None,
        Ok(Some(what)) => {
            println!("native         made {}: {what}", making::LIST);
            None
        }
        Err(why) => {
            let why = format!("{why:#}");
            println!("native         no list of pipelines: {why}");
            Some(why)
        }
    }
}

/// Whether a preparation or make process exited successfully and printed its `steps done` line.
fn completed(status: &std::io::Result<std::process::ExitStatus>, finished: bool) -> bool {
    finished && status.as_ref().is_ok_and(|ended| ended.success())
}

/// Has the files made that are missing or of another version, in a process of its own, with the window. Whether they are there now: the player may have
/// ended it, and the next start goes on there.
fn make(game: &Path, folder: &Path, build: &str, job: &prepare::Job) -> Result<bool> {
    let missing = making::missing(folder, build, &making::STEPS);
    if missing.is_empty() {
        return Ok(true);
    }
    making::can(folder, build, &missing)?;
    println!("native         made from the game's files now: {}", missing.iter().map(|step| step.file).collect::<Vec<_>>().join(", "));
    let mut other = Command::new(std::env::current_exe()?);
    other.arg("native-make").args([game, folder]).arg(build);
    match preload_ui::show(other, if job.has_list() { &MAKING_KNOWN } else { &MAKING_FIRST }) {
        Outcome::Finished(ended) => {
            let finished = preload_ui::finished();
            let left: Vec<&str> = making::missing(folder, build, &making::STEPS).iter().map(|step| step.file).collect();
            if completed(&ended, finished) && left.is_empty() {
                Ok(true)
            } else {
                let why = preload_ui::why().unwrap_or_else(|| match &ended {
                    Ok(status) if status.success() && !finished => "the work ended before its last line".to_owned(),
                    Ok(status) if status.success() => format!("still missing {}", left.join(", ")),
                    Ok(status) => status.to_string(),
                    Err(error) => error.to_string(),
                });
                bail!("the files were not made: {why}")
            }
        }
        Outcome::PlayNow | Outcome::Quit => Ok(false),
    }
}

/// Whether the program will make the raw forms of the programs behind the reflections: raw reflections are explicitly on by the environment or in the
/// settings (`rr_raw`, `DARNER_RR_RAW`). Ray Reconstruction is a separate choice and is not enabled or required here; the renderer uses the raw forms
/// only while Ray Reconstruction itself is making the picture, and otherwise falls back to the usual programs.
fn wants_raw(settings: Option<&Path>, asked: impl Fn(&str) -> Option<String>) -> bool {
    let kept = settings.and_then(|s| darner_hle::settings::layer_value(s, "rr_raw"));
    is_on(asked("DARNER_RR_RAW").as_deref(), kept.as_deref())
}

/// How the native program has the raw forms made if it finds them missing (`render/rr/made.rs` there): this program, the game's and what they are made
/// for, with a sign between them that no path has.
const RAW_BY: &str = "DARNER_NATIVE_RAW_BY";

fn raw_by(own: &Path, game: &Path, build: &str) -> Option<String> {
    Some([own.to_str()?, game.to_str()?, build].join("|"))
}

/// Has the raw forms of the programs behind the reflections made.
fn raw(game: &Path, folder: &Path, build: &str) -> Result<()> {
    println!("native         made from the game's files now: the programs for raw reflections");
    unseen("native-raw", game, folder, build)
}

/// Has the programs converted that the game asked for in vain in earlier runs, if there are new ones: its own files do not have them, so mods brought
/// them. `wanted`: where the native program wrote them down.
fn more(game: &Path, folder: &Path, build: &str, wanted: &Path) -> Result<()> {
    let new = programs::gather(folder, wanted)?;
    if !making::wants_more(folder, build, new > 0) {
        return Ok(());
    }
    println!("native         programs the game's own files do not have are converted now ({new} new): mods bring such");
    unseen("native-more", game, folder, build).inspect_err(|_| making::no_more(folder, build))
}

/// Has a few programs made in a process of its own: what the converter is told of the card counts for all of a process. (Some seconds, without a window.)
fn unseen(what: &str, game: &Path, folder: &Path, build: &str) -> Result<()> {
    let mut other = Command::new(std::env::current_exe()?);
    let ended = other
        .arg(what)
        .args([game, folder])
        .arg(build)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    let said = String::from_utf8_lossy(&ended.stdout);
    said.lines().filter(|line| line.starts_with("native ")).for_each(|line| println!("{line}"));
    if !ended.status.success() {
        bail!("{}", said.lines().find_map(|line| line.strip_prefix(preload_ui::FAILED)).unwrap_or("its process ended early"));
    }
    Ok(())
}

/// Whether the program is running: Windows lets nobody write a file that is.
fn runs(program: &Path) -> bool {
    const SHARING_VIOLATION: i32 = 32;
    std::fs::OpenOptions::new().write(true).open(program).is_err_and(|e| e.raw_os_error() == Some(SHARING_VIOLATION))
}

/// How long a game that was closed may take to be gone.
const CLOSING: Duration = Duration::from_secs(8);

/// Whether the program is not running, or no longer after `most`.
fn gone(program: &Path, most: Duration) -> bool {
    let since = Instant::now();
    while runs(program) {
        if since.elapsed() >= most {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

/// What a start has done in a process of its own (`darner native-...`, not for players): its exit code. `None`: this process is something else.
pub(crate) fn helper() -> Option<i32> {
    let mut given = std::env::args_os().skip(1);
    let what = given.next()?;
    let what = what.to_str().filter(|what| what.starts_with("native-"))?.to_owned();
    let given: Vec<PathBuf> = given.map(PathBuf::from).collect();
    darner_core::logging::init();
    let came = match (&*what, &given[..]) {
        ("native-card", []) => (|| -> Result<i32> {
            card::say_where_it_crashes();
            if let Err(why) = crate::agility::choose() {
                // The outer watcher reads `no card:` lines and shows this actionable
                // error (for example an unwritable loader-required D3D12 folder).
                println!("no card: D3D12 runtime: {why}");
                return Ok(0);
            }
            card::windows_own_libraries();
            // (As the native program does before its device, or a card would be sent away here that has them there.)
            crate::agility::ask_for_upload_heaps();
            println!("{}", card::look());
            Ok(0)
        })(),
        ("native-make", [game, folder, build]) => making::all(game, folder, &build.to_string_lossy(), &making::STEPS).map(|()| 0),
        ("native-raw", [game, folder, build]) => making::raw(game, folder, &build.to_string_lossy()).map(|()| 0),
        ("native-more", [game, folder, build]) => {
            // (What a mod brings may be anything: the game does not wait for ever for it.)
            std::thread::spawn(|| {
                std::thread::sleep(PATIENCE_FOR_MODS);
                println!("{}not done within {} s", preload_ui::FAILED, PATIENCE_FOR_MODS.as_secs());
                std::process::exit(1);
            });
            making::more(game, folder, &build.to_string_lossy()).map(|()| 0)
        }
        ("native-prepare", job) => prepare::Job::read(job).and_then(|job| job.before_play()),
        _ => return None,
    };
    Some(came.unwrap_or_else(|why| {
        println!("{}{why:#}", preload_ui::FAILED);
        1
    }))
}

/// Whole or not at all: under another name first, then in the place of what is there.
fn put(to: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut part = to.as_os_str().to_owned();
    part.push(format!(".{}.part", std::process::id()));
    std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, to)).inspect_err(|_| {
        let _ = std::fs::remove_file(&part);
    })
}

/// The bytes free for this user on the disk of a folder that is there.
fn free(folder: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut bytes = 0;
    // SAFETY: a path with its end, and a number to write to; the other two are not asked for.
    let known = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut bytes, std::ptr::null_mut(), std::ptr::null_mut())
    };
    (known != 0).then_some(bytes)
}

fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of a test's own, gone with it.
    pub(super) struct Scratch(pub(super) PathBuf);

    impl Scratch {
        pub(super) fn new(name: &str) -> Scratch {
            let at = std::env::temp_dir().join(format!("darner-native-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&at);
            std::fs::create_dir_all(&at).unwrap();
            Scratch(at)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_game_that_is_closing_is_waited_for() {
        use std::os::windows::fs::OpenOptionsExt;
        let at = Scratch::new("gone");
        let program = at.0.join("darner.exe");
        assert!(gone(&program, Duration::ZERO), "there is none yet");
        std::fs::write(&program, b"MZ").unwrap();
        assert!(gone(&program, Duration::ZERO));
        // Held as Windows holds the file of a program that runs: nobody may write it.
        let held = || std::fs::OpenOptions::new().read(true).share_mode(1).open(&program).unwrap();
        let running = held();
        assert!(!gone(&program, Duration::from_millis(250)));
        drop(running);
        let closing = held();
        let ends = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(closing);
        });
        assert!(gone(&program, Duration::from_secs(20)));
        ends.join().unwrap();
    }

    #[test]
    fn the_native_program_is_told_who_makes_the_raw_forms() {
        assert_eq!(raw_by(Path::new(r"C:\a b\darner.exe"), Path::new(r"D:\g\game.exe"), "0f nvidia-32").as_deref(), Some(r"C:\a b\darner.exe|D:\g\game.exe|0f nvidia-32"));
    }

    #[test]
    fn the_driver_is_asked_for_memory_only_if_the_player_says_so() {
        assert!(!cvv(None, None) && !cvv(None, Some("off")) && !cvv(None, Some("default")));
        assert!(cvv(None, Some("on")) && cvv(Some("1"), Some("off")) && cvv(Some("what"), Some("On")));
        assert!(!cvv(Some("0"), Some("on")));
    }

    /// Raw reflections are their own explicit opt-in: Ray Reconstruction neither enables nor blocks their preparation.
    #[test]
    fn raw_reflections_are_wanted_by_explicit_raw_opt_in_only() {
        let at = Scratch::new("wants-raw");
        let settings = at.0.join("settings.ini");
        let wants = |text: &str, set: &'static [(&str, &str)]| {
            std::fs::write(&settings, text).unwrap();
            wants_raw(Some(&settings), |var| set.iter().find(|(name, _)| *name == var).map(|(_, value)| (*value).to_owned()))
        };
        // RR on / Raw off stays RR-only (stock reflection path, no raw pack).
        assert!(!wants("[picture]\nray_reconstruction = on\nrr_raw = off\n", &[]));
        // Raw on / RR off still honours the explicit Raw opt-in (pack prepared; renderer falls back stock without RR).
        assert!(wants("ray_reconstruction = off\nrr_raw = on\n", &[]));
        // Raw on / RR on prepares raw forms for the active Ray Reconstruction path.
        assert!(wants("[picture]\nray_reconstruction = on\nrr_raw = on\n", &[]));
        assert!(wants("rr_raw = on\n", &[("DARNER_RR_RAW", "1")]));
        assert!(!wants("rr_raw = on\n", &[("DARNER_RR_RAW", "0")]));
        // The environment overrides the file; absent settings and defaults are off.
        assert!(wants("rr_raw = off\n", &[("DARNER_RR_RAW", "1")]));
        assert!(!wants("rr_raw = default\n", &[]) && !wants("", &[]) && !wants_raw(None, |_| None));
        std::fs::write(settings.with_file_name("menu_style.ini"), "ray_reconstruction = 1\nrr_raw = 1\n").unwrap();
        assert!(!wants("", &[]), "menu_style alone does not turn on explicit Raw opt-in");
    }

    #[test]
    fn the_workers_are_those_of_the_menu_before_an_earlier_versions() {
        let at = Scratch::new("workers");
        let settings = at.0.join("settings.ini");
        let kept = |text: &str| {
            std::fs::write(&settings, text).unwrap();
            workers(Some(&settings))
        };
        assert_eq!((kept("preload_workers = 4\n").as_deref(), kept("preload_workers = default\n"), workers(None)), (Some("4"), None, None));
        std::fs::write(settings.with_file_name("menu_style.ini"), "preload_workers = 8\n").unwrap();
        assert_eq!(["preload_workers = 4\n", "preload_workers = auto\n", "preload_workers = default\n", ""].map(|text| threads(kept(text).as_deref())), [4, 1, 8, 8]);
    }

    #[test]
    fn one_worker_is_not_taken_for_all_of_them() {
        assert_eq!([None, Some(""), Some("0"), Some("1"), Some("8")].map(threads), [1, 1, 1, 2, 8]);
    }

    #[test]
    fn a_program_runs_only_while_it_does() {
        let at = Scratch::new("runs");
        let program = at.0.join("wait.exe");
        assert!(!runs(&program));
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/ping.exe");
        std::fs::copy(system, &program).unwrap();
        assert!(!runs(&program));
        let mut child = Command::new(&program).args(["-n", "30", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
        assert!(runs(&program));
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn a_game_that_ends_while_starting_says_why() {
        let at = Scratch::new("watch");
        let log = at.0.join("game.log");
        let fallback = at.0.join("logs").join(LOG_FALLBACK);
        std::fs::create_dir_all(fallback.parent().unwrap()).unwrap();
        std::fs::write(&log, "INFO one\nERROR darner_pc::start: the game cannot start: there is no card\nINFO gone\n").unwrap();
        let ends = |code: &str| Command::new("cmd").args(["/c", "exit", code]).stdout(Stdio::null()).spawn().unwrap();
        let why = watch(ends("1"), Some(&log), &at.0, &fallback).unwrap_err().to_string();
        assert!(why.starts_with("the game ended while starting: there is no card (its log: "), "{why}");
        watch(ends("0"), Some(&log), &at.0, &fallback).unwrap();
        std::fs::write(&log, "INFO one\nERROR darner_pc::system::ending: the game ends here: a crash at darner.exe+0x12\nINFO gone\n").unwrap();
        let why = watch(ends("1"), Some(&log), &at.0, &fallback).unwrap_err().to_string();
        assert!(why.starts_with("the game ended while starting: a crash at darner.exe+0x12 (its log: "), "{why}");
        assert!(watch(ends("3"), None, &at.0, &fallback).unwrap_err().to_string().contains('3'));
        // The card was lost: in words, not as a number.
        std::fs::write(&log, "INFO one\nERROR darner_pc::system::ending: host GPU device removed: a present\n").unwrap();
        let why = watch(ends(&(0x887A_0005_u32 as i32).to_string()), Some(&log), &at.0, &fallback).unwrap_err().to_string();
        assert!(why.contains("Restart the PC") && why.contains("its log: ") && !why.contains("0x887"), "{why}");
        assert_eq!([None, Some(1), Some(0)].map(in_words), [None; 3]);
        // Without that log: the root logs fallback, or that there is none.
        let none = at.0.join("none.log");
        // Another program's library is in the way: it is named, ours are not.
        let wrong = || ends(&(0xC000_0139_u32 as i32).to_string());
        let why = watch(wrong(), Some(&none), &at.0, &fallback).unwrap_err().to_string();
        assert!(why.contains("Visual C++"), "{why}");
        for name in ["darner_native.dll", "winmm.dll", "DXGI.DLL", "notes.txt"] {
            std::fs::write(at.0.join(name), "").unwrap();
        }
        let why = watch(wrong(), Some(&none), &at.0, &fallback).unwrap_err().to_string();
        assert!(why.contains("not Darner's: DXGI.DLL, winmm.dll. Move them out of "), "{why}");
        let why = watch(ends("1"), Some(&none), &at.0, &fallback).unwrap_err().to_string();
        assert!(why.contains("it left no log"), "{why}");
        std::fs::write(&fallback, "WARN one\nERROR darner_pc::start: the game cannot start: the disk is full\n").unwrap();
        let why = watch(ends("1"), Some(&none), &at.0, &fallback).unwrap_err().to_string();
        assert!(why.starts_with("the game ended while starting: the disk is full (its log: ") && why.contains("native.log"), "{why}");
    }

    #[test]
    fn a_child_already_observed_exited_is_still_reported_by_watch() {
        let at = Scratch::new("watch-reaped");
        let fallback = at.0.join("logs").join(LOG_FALLBACK);
        let log = at.0.join("none.log");
        let mut child = Command::new("cmd").args(["/c", "exit", "3"]).stdout(Stdio::null()).spawn().unwrap();
        let mut polls = 0;
        while child.try_wait().unwrap().is_none() {
            polls += 1;
            assert!(polls < 200, "test child did not exit");
            std::thread::sleep(Duration::from_millis(20));
        }
        // Applied/mismatch confirmed after the child exited hands this child to watch; it must
        // report the exit status (not hang or silently succeed).
        let why = watch(child, Some(&log), &at.0, &fallback).unwrap_err().to_string();
        assert!(why.contains('3'), "{why}");
    }

    #[test]
    fn only_a_queued_request_prompts_and_the_launch_checks_it_before_spawning() {
        assert!(!pending::PendingRead::Missing.requires_prompt());
        assert!(pending::PendingRead::Invalid("corrupt".into()).requires_prompt());
        assert!(pending::PendingRead::Valid(pending::PendingRequest {
            profile_id: "main".into(),
            action: pending::PendingAction::Backup,
            backup_id: None,
            created_unix_ns: 1,
        })
        .requires_prompt());
        let source = include_str!("native.rs");
        let check = source.find("let pending = pending::read_pending(&config_dir);").expect("pending checked before spawn");
        let prompt = source.find("if pending.requires_prompt() {").expect("pending prompt branch");
        let supervise = source.find("supervise_pending(&mut run").expect("supervised launch");
        let normal_spawn = source.find("let running = run.spawn().with_context(|| format!(\"starting {}\", program.display()))?;").expect("normal no-prompt spawn");
        assert!(check < prompt && prompt < supervise && prompt < normal_spawn, "pending check happens before spawning the game");
        // The only normal (no pending) branch spawns directly with no window.
        assert!(source[normal_spawn..].starts_with("let running = run.spawn()"));
    }

    fn exit(code: u32) -> std::io::Result<std::process::ExitStatus> {
        use std::os::windows::process::ExitStatusExt;
        Ok(std::process::ExitStatus::from_raw(code))
    }

    #[test]
    fn completion_needs_exit_zero_and_the_workers_last_line() {
        assert!(completed(&exit(0), true));
        assert!(!completed(&exit(0), false));
        assert!(!completed(&exit(3), true));
        assert!(!completed(&Err(std::io::Error::other("no start")), true));
    }

    #[test]
    fn a_list_error_is_reported_and_not_hidden() {
        let at = Scratch::new("list-error");
        let folder = at.0.join("native");
        std::fs::create_dir_all(&folder).unwrap();
        let game = at.0.join("game.exe");
        let bad = at.0.join("bad.bin");
        std::fs::write(&bad, b"not a list of pipelines").unwrap();
        let problem = list(&folder, &game, &[bad]).expect("a bad list is reported");
        assert!(problem.contains("bad.bin") && problem.contains("no list of pipelines"), "{problem}");
        assert!(!folder.join(making::LIST).exists());
        let good = at.0.join("good.bin");
        let record = [&[1u8, 5][..], &7u64.to_le_bytes(), &[0]].concat();
        let mut bytes = b"VICPSOS1".to_vec();
        bytes.extend((record.len() as u32).to_le_bytes());
        bytes.extend(record);
        std::fs::write(&good, bytes).unwrap();
        assert!(list(&folder, &game, &[good]).is_none());
        assert!(folder.join(making::LIST).is_file() && folder.join(format!("{}.from", making::LIST)).is_file());
    }

    #[test]
    fn make_checks_completion_and_outputs_while_preserving_cancel_semantics() {
        let source = include_str!("native.rs");
        let make = &source[source.find("fn make(game: &Path").expect("make function")..];
        assert!(make.contains("completed(&ended, finished) && left.is_empty()"));
        assert!(make.contains("Outcome::PlayNow | Outcome::Quit => Ok(false)"));
        let prepare = &source[source.find("match preload_ui::show(other, &PREPARING)").expect("prepare UI call")..];
        assert!(prepare.contains("if completed(&ended, finished)"));
        assert!(source.contains("list_error = list(folder, game, &from)"));
    }
}
