//! Indica Native's vendor-SDK start offer and explicit fetches: `Indica.exe get-dlss`,
//! `get-fsr` and `get-xess`.
//!
//! NVIDIA's DLSS, DLSS frame generation, Ray Reconstruction and Streamline files, AMD's FSR
//! files and Intel's XeSS files are theirs and not part of this program. After the first-run
//! choices, and before preparation (including the fast path), a start that would use files
//! that are not found asks once in a console-free Windows Yes/No box whether to fetch them
//! from the vendor's own GitHub. A "no" is kept as a `declined` file in the download folder;
//! a missing or failed box asks nothing, records no refusal, fetches nothing and leaves the
//! game without those files. A "yes" runs the existing fetcher with its checks: Authenticode
//! signatures by NVIDIA for NVIDIA's files, the tested SHA-256 copies for AMD's and Intel's.
//! Files are always written under the isolated root's `downloads` folder
//! (`nvidia-sdk`, `amd-fidelityfx`, `intel-xess`), where the native render lookups find them
//! on that same start and later ones.
//!
//! A pick of DLSS or FSR made in the settings (or by its variable) asks again after a "no"
//! given without that pick, but not after a "no" given with it. The explicit `get-*`
//! commands forget an earlier "no".

mod portable_fetch;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use darner_core::i18n::{format as tr_format, text as tr};
use darner_core::paths::{AMD_FRAMEGEN, NVIDIA_FETCHED, NVIDIA_FRAMEGEN, NVIDIA_RAYS, NVIDIA_UPSCALER, Roots, SdkPaths, first_sdk_place};
use darner_gpu::fetched;

/// `scripts\get-nvidia-sdks.ps1`.
const FETCH_NVIDIA: &str = include_str!("../scripts/get-nvidia-sdks.ps1");
/// `scripts\get-amd-fsr.ps1`.
const FETCH_AMD: &str = include_str!("../scripts/get-amd-fsr.ps1");
/// `scripts\get-intel-xess.ps1`.
const FETCH_INTEL: &str = include_str!("../scripts/get-intel-xess.ps1");

/// The marker a "no" leaves in the download folder.
const DECLINED: &str = "declined";
/// Its line that says the "no" was given with DLSS or FSR picked.
const DECLINED_PICKED: &str = "picked";

/// What an option asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    /// Not set, `default`, or a value that is no choice: the layer's default.
    Default,
    Off,
    Dlss,
    Fsr,
    /// Intel XeSS, a frame generator only.
    Xess,
    /// DittoSR, MVFG: neither NVIDIA's nor AMD's files.
    Other,
}

/// The upscaler option (`upscaler`, `DARNER_UPSCALER`), by its text or its number.
fn upscaler_pick(value: Option<&str>) -> Pick {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("off" | "0") => Pick::Off,
        Some("dlss" | "1") => Pick::Dlss,
        Some("fsr" | "2") => Pick::Fsr,
        Some("dittosr" | "3") => Pick::Other,
        _ => Pick::Default,
    }
}

/// The frame generator option (`frame_generator`, `DARNER_FRAME_GENERATOR`).
fn generator_pick(value: Option<&str>) -> Pick {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("dlss" | "1") => Pick::Dlss,
        Some("fsr" | "2") => Pick::Fsr,
        Some("mvfg" | "3" | "ditto" | "4") => Pick::Other,
        Some("xess" | "5") => Pick::Xess,
        _ => Pick::Default,
    }
}

/// Whether the frame generation option (`frame_generation`, `DARNER_FRAME_GENERATION`) is on
/// at the start: `2x` to `6x`, or the variable's 1 to 6. Off by default.
fn generation_on(value: Option<&str>) -> bool {
    let v = value.map(|v| v.trim().to_ascii_lowercase()).unwrap_or_default();
    matches!(v.as_str(), "1" | "2" | "3" | "4" | "5" | "6" | "2x" | "3x" | "4x" | "5x" | "6x")
}

/// What a start would use, from its options and the card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Plan {
    /// DLSS (upscaling, frame generation or Streamline) would run: NVIDIA's files are wanted.
    dlss: bool,
    /// ... and DLSS frame generation's model is wanted too.
    dlssg: bool,
    /// ... and Streamline is wanted (`DARNER_FG_BACKEND=streamline`).
    streamline: bool,
    /// DLSS was picked, not taken by default.
    dlss_picked: bool,
    /// AMD FSR (upscaling or frame generation) would run.
    fsr: bool,
    /// ... and AMD's frame generation library is wanted too.
    fsr_fg: bool,
    /// FSR was picked, not taken by default.
    fsr_picked: bool,
    /// XeSS was picked as the frame generator, and frame generation is on.
    xess: bool,
}

/// [`Plan`] of the options and the card's RTX generation (20, 30, 40, 50; `None`: no RTX
/// card, so no DLSS). As the layer takes its defaults: the upscaler is DLSS where it runs,
/// else FSR (`darner_gpu::dlss`); the frame generator is DLSS where it generates (RTX 40 and
/// later), else FSR (`darner_gpu::dlssfg`). On an RTX 40 or later card DLSS frame generation's
/// model is wanted with DLSS even while frame generation is off: the menu turns it on at any
/// time, and without the model in the model folder NGX takes the driver's older one.
fn plan(upscaler: Pick, generation: bool, generator: Pick, streamline: bool, rtx: Option<u32>) -> Plan {
    let rtx_card = rtx.is_some();
    let fg_card = rtx.is_some_and(|g| g >= 40);
    let dlss_up = rtx_card && matches!(upscaler, Pick::Dlss | Pick::Default);
    let dlss_fg = rtx_card && generation && (generator == Pick::Dlss || generator == Pick::Default && fg_card);
    let streamline = rtx_card && streamline;
    let fsr_up = upscaler == Pick::Fsr || upscaler == Pick::Default && !rtx_card;
    let fsr_fg = generation && (generator == Pick::Fsr || generator == Pick::Default && !fg_card);
    Plan {
        dlss: dlss_up || dlss_fg || streamline,
        dlssg: dlss_fg || streamline || dlss_up && fg_card,
        streamline,
        dlss_picked: rtx_card && (upscaler == Pick::Dlss || generation && generator == Pick::Dlss || streamline),
        fsr: fsr_up || fsr_fg,
        fsr_fg,
        fsr_picked: upscaler == Pick::Fsr || generation && generator == Pick::Fsr,
        xess: generation && generator == Pick::Xess,
    }
}

/// Whether NVIDIA's files are missing from the folders the native renderer checks: DLSS's
/// model, frame generation's where `dlssg` wants it, Ray Reconstruction's where `rr` wants it,
/// or Streamline where `streamline_found` was required.
fn nvidia_missing(folders: &[PathBuf], dlssg: bool, streamline_found: bool, rr: bool) -> bool {
    let has = |file: &str| folders.iter().any(|folder| folder.join(file).is_file());
    let model_ok = has(NVIDIA_UPSCALER)
        && (!dlssg || has(NVIDIA_FRAMEGEN))
        && (!rr || has(NVIDIA_RAYS));
    !model_ok || !streamline_found
}

fn nvidia_wanted_missing(plan: &Plan, rr: bool, paths: &SdkPaths) -> bool {
    let folders = paths.nvidia_folders();
    let streamline_found = !plan.streamline || paths.streamline_present();
    nvidia_missing(&folders, plan.dlssg, streamline_found, rr)
}

/// Whether AMD's files are missing for what the start wants. The shared `SdkPaths` selection
/// is the same one `render/fsr_files.rs` uses; frame generation additionally needs its effect
/// library in the selected folder.
fn fsr_wanted_missing(plan: &Plan, paths: &SdkPaths) -> bool {
    match first_sdk_place(&paths.fsr_places()) {
        Ok((folder, _)) => plan.fsr_fg && !folder.join(AMD_FRAMEGEN).is_file(),
        Err(_) => true,
    }
}

/// Whether Intel's files are in one of the places `render/fsr_files.rs` checks.
fn intel_present(paths: &SdkPaths) -> bool {
    first_sdk_place(&paths.intel_places()).is_ok()
}

/// Which vendor SDK offers this start needs, in the upstream order NVIDIA, AMD, Intel.
fn missing_kinds(plan: &Plan, rr: bool, paths: &SdkPaths) -> Vec<Kind> {
    let mut kinds = Vec::new();
    if plan.dlss && nvidia_wanted_missing(plan, rr, paths) {
        kinds.push(Kind::Nvidia);
    }
    if plan.fsr && fsr_wanted_missing(plan, paths) {
        kinds.push(Kind::Amd);
    }
    if plan.xess && !intel_present(paths) {
        kinds.push(Kind::Intel);
    }
    kinds
}

/// The SDK paths for the current outer process. Both the outer offer and the native renderer
/// resolve through `Roots::sdk_paths`, with the same root and outer-install handoff.
fn current_sdk_paths() -> Option<SdkPaths> {
    let roots = Roots::resolve().ok()?;
    let exe = std::env::current_exe().ok();
    Some(roots.sdk_paths(exe.as_deref(), &|name| std::env::var_os(name)))
}

/// Whether to ask: never asked (no `declined` file), or DLSS or FSR is `picked` now and the
/// "no" was not given with a pick.
fn should_ask(declined: Option<&str>, picked: bool) -> bool {
    match declined {
        None => true,
        Some(text) => picked && !text.lines().any(|l| l.trim() == DECLINED_PICKED),
    }
}

/// The `declined` file's text for a "no", given with DLSS or FSR `picked` or not.
fn declined_text(command: &str, picked: bool) -> String {
    let mut text = format!("asked once; `Indica.exe {command}` fetches them\r\n");
    if picked {
        text.push_str(DECLINED_PICKED);
        text.push_str("\r\n");
    }
    text
}

/// The three downloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Nvidia,
    Amd,
    Intel,
}

impl Kind {
    /// The fetch's folder (the script's `-To`) under the isolated root's `downloads` folder.
    fn folder(self, home: &Path) -> PathBuf {
        match self {
            Kind::Nvidia => fetched::nvidia_home_in(home),
            Kind::Amd => fetched::amd_home_in(home),
            Kind::Intel => fetched::intel_home_in(home),
        }
    }

    fn command(self) -> &'static str {
        match self {
            Kind::Nvidia => "get-dlss",
            Kind::Amd => "get-fsr",
            Kind::Intel => "get-xess",
        }
    }
}

/// Windows PowerShell running a fetcher `script` into `to`. Without the caller's
/// `PSModulePath`: started from PowerShell 7, it names 7's modules first, Windows PowerShell
/// then loads 7's Microsoft.PowerShell.Utility, which it cannot use, and `Get-FileHash` and
/// `Get-AuthenticodeSignature` are missing. Windows PowerShell rebuilds its own path when the
/// variable is not set.
fn hidden_fetcher(has_console: bool) -> bool {
    // Only an intentional terminal launch shows the fetcher's console; hidden
    // starts (F1 fetch, redirect/desktop) get CREATE_NO_WINDOW and null stdio.
    !has_console
}

fn run_fetcher(script: &Path, to: &Path) -> std::io::Result<std::process::ExitStatus> {
    let mut command = std::process::Command::new("powershell.exe");
    command
        .env_remove("PSModulePath")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(script)
        .arg("-To")
        .arg(to);
    if hidden_fetcher(crate::bare_start::has_console()) {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(CREATE_NO_WINDOW);
        }
    }
    command.status()
}

/// Detect Wine without relying on launcher variables (also works outside Steam).
fn on_wine() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    // SAFETY: ntdll is a loaded module; only look up the export, do not call it.
    unsafe {
        let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
        !ntdll.is_null() && GetProcAddress(ntdll, c"wine_get_version".as_ptr().cast()).is_some()
    }
}

/// Explicit fetches also require Ray Reconstruction's model (`nvngx_dlssd.dll`), which the
/// native renderer looks for beside DLSS's model.
fn nvidia_fetched_complete(bin: &Path) -> bool {
    fetched::fetched_nvidia(bin) && bin.join(NVIDIA_RAYS).is_file()
}

/// Runs the fetcher of `kind` into `to`; Ok: the folder of the DLLs, every file there.
fn fetch(kind: Kind, to: &Path) -> Result<PathBuf> {
    if on_wine() {
        let bin = portable_fetch::fetch(kind, to)?;
        let ready = match kind {
            Kind::Nvidia => nvidia_fetched_complete(&bin),
            Kind::Amd => fetched::fetched_amd(&bin),
            Kind::Intel => fetched::fetched_intel(&bin),
        };
        anyhow::ensure!(ready, "SDK installation did not contain every required file");
        return Ok(bin);
    }
    std::fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
    let (name, text) = match kind {
        Kind::Nvidia => ("get-nvidia-sdks.ps1", FETCH_NVIDIA),
        Kind::Amd => ("get-amd-fsr.ps1", FETCH_AMD),
        Kind::Intel => ("get-intel-xess.ps1", FETCH_INTEL),
    };
    let script = to.join(name);
    std::fs::write(&script, text).with_context(|| format!("writing {}", script.display()))?;
    let status = run_fetcher(&script, to).context("starting Windows PowerShell");
    let _ = std::fs::remove_file(&script);
    let status = status?;
    let (bin, done, whose) = match kind {
        Kind::Nvidia => {
            let bin = fetched::nvidia_bin(to);
            let done = nvidia_fetched_complete(&bin);
            (bin, done, "NVIDIA's")
        }
        Kind::Amd => (to.to_path_buf(), fetched::fetched_amd(to), "AMD's"),
        Kind::Intel => (to.to_path_buf(), fetched::fetched_intel(to), "Intel's"),
    };
    anyhow::ensure!(status.success() && done, "{whose} files did not arrive (see above); the game runs without them");
    Ok(bin)
}

/// Explicit fetch (`get-dlss` / `get-fsr` / `get-xess`) into `<root>\downloads` only.
fn get(kind: Kind) -> Result<()> {
    let roots = darner_core::paths::Roots::resolve()?;
    let to = kind.folder(&roots.downloads_dir());
    let _ = std::fs::remove_file(to.join(DECLINED));
    let bin = fetch(kind, &to).inspect_err(|_| println!("{}", by_hand(kind, &to)))?;
    say_ready(kind, &bin);
    Ok(())
}

/// What a player can do whose PC does not reach the server the files come from (some countries' networks do not).
fn by_hand(kind: Kind, to: &Path) -> String {
    let (files, folder) = match kind {
        Kind::Nvidia => {
            let mut files: Vec<&str> = NVIDIA_FETCHED.to_vec();
            files.push(NVIDIA_RAYS);
            (files.join(", "), fetched::nvidia_bin(to))
        }
        Kind::Amd => (fetched::AMD_FILES.join(", "), to.to_path_buf()),
        Kind::Intel => (fetched::INTEL_FILES.join(", "), to.to_path_buf()),
    };
    let folder = folder.display().to_string();
    tr_format("play.fetch.by_hand", &[&files, &folder])
}

fn say_ready(kind: Kind, bin: &Path) {
    println!("{}", ready_text(kind, bin));
}

fn ready_text(kind: Kind, bin: &Path) -> String {
    let key = match kind {
        Kind::Nvidia => "play.dlss.ready",
        Kind::Amd => "play.fsr.ready",
        Kind::Intel => "play.xess.ready",
    };
    tr_format(key, &[&bin.display()])
}

/// `Indica.exe get-dlss`.
pub(crate) fn get_dlss() -> Result<()> {
    get(Kind::Nvidia)
}

/// `Indica.exe get-fsr`.
pub(crate) fn get_fsr() -> Result<()> {
    get(Kind::Amd)
}

/// `Indica.exe get-xess`.
pub(crate) fn get_xess() -> Result<()> {
    get(Kind::Intel)
}

/// Shows `text` in a box titled Indica Native with `flags`; the button pressed.
#[cfg(windows)]
fn message_box(text: &str, flags: u32) -> i32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (text, title) = (wide(text), wide("Indica Native"));
    // SAFETY: both strings end with a nul and live through the call; no owner window.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), flags | MB_TOPMOST | MB_SETFOREGROUND) }
}

/// A failed dialog supplies no answer and must not be recorded as a choice.
#[cfg(windows)]
fn box_answer(result: i32) -> Option<bool> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDNO, IDYES};
    match result {
        IDYES => Some(true),
        IDNO => Some(false),
        _ => None,
    }
}

/// A question with Yes and No, wherever this was started from. Yes where no box can be shown.
#[cfg(windows)]
pub(crate) fn yes_in_box(text: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_YESNO};
    box_answer(message_box(text, MB_YESNO | MB_ICONWARNING)).unwrap_or(true)
}

/// The same where only a yes the player gave may count. None: no box could be shown.
#[cfg(windows)]
pub(crate) fn answer_in_box(text: &str) -> Option<bool> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO};
    box_answer(message_box(text, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2))
}

/// Something the player should know before the game comes.
#[cfg(windows)]
pub(crate) fn say_in_box(text: &str) {
    box_says(text, true);
}

/// Says how a fetch asked in a box went.
#[cfg(windows)]
fn box_says(text: &str, failed: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_ICONINFORMATION, MB_OK};
    message_box(text, MB_OK | if failed { MB_ICONERROR } else { MB_ICONINFORMATION });
}

#[cfg(not(windows))]
pub(crate) fn yes_in_box(_text: &str) -> bool {
    true
}

#[cfg(not(windows))]
pub(crate) fn answer_in_box(_text: &str) -> Option<bool> {
    None
}

#[cfg(not(windows))]
pub(crate) fn say_in_box(_text: &str) {}

/// An option's value at this start: its variable where set (it wins over the file, as the
/// layer reads it), else the settings file's line.
fn option(settings: Option<&Path>, var: &str, key: &str) -> Option<String> {
    std::env::var(var)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| settings.and_then(|s| darner_hle::settings::layer_value(s, key)))
}

/// A switch as the native program reads it: environment, then what is kept; off if neither.
fn on_option(asked: Option<&str>, kept: Option<&str>) -> bool {
    let chosen = |text: Option<&str>| match text?.trim().to_ascii_lowercase().as_str() {
        "on" | "1" | "true" | "yes" => Some(true),
        "off" | "0" | "false" | "no" => Some(false),
        _ => None,
    };
    chosen(asked).or_else(|| chosen(kept)).unwrap_or(false)
}

/// The console's question without its `[Y/n]`, for the box's Yes and No buttons.
fn box_question(question: &str) -> &str {
    let question = question.trim_end();
    question.strip_suffix("[Y/n]").unwrap_or(question).trim_end()
}

fn offer_lines(kind: Kind, card: Option<&str>) -> Vec<String> {
    match kind {
        Kind::Nvidia => vec![tr("play.dlss.offer").to_owned(), tr("play.dlss.licence").to_owned()],
        Kind::Amd => {
            let mut lines = match card {
                Some(card) => vec![tr_format("play.fsr.instead_of_dlss", &[&card]), tr("play.fsr.offer_supported").to_owned()],
                None => vec![tr("play.fsr.offer").to_owned()],
            };
            lines.push(tr("play.fsr.licence").to_owned());
            lines.push(tr("play.fsr.download_size").to_owned());
            lines
        }
        Kind::Intel => vec![tr("play.xess.offer").to_owned(), tr("play.xess.licence").to_owned()],
    }
}

fn missing_key(kind: Kind) -> &'static str {
    match kind {
        Kind::Nvidia => "play.dlss.missing",
        Kind::Amd => "play.fsr.missing",
        Kind::Intel => "play.xess.missing",
    }
}

fn skipped_key(kind: Kind) -> &'static str {
    match kind {
        Kind::Nvidia => "play.dlss.skipped",
        Kind::Amd => "play.fsr.skipped",
        Kind::Intel => "play.xess.skipped",
    }
}

/// What came of an offer; kept separate from the dialog and the fetcher for offline tests.
#[derive(Debug, PartialEq, Eq)]
enum OfferResult {
    AlreadyDeclined,
    NoAnswer,
    Declined,
    Ready(PathBuf),
    FetchFailed(String),
}

/// Explicit GUI yes/no consent, console-free. `None` is no UI/no answer and fails closed.
fn ask_consent(lines: &[String]) -> Option<bool> {
    let text = format!("{}\n\n{}", lines.join("\n"), box_question(tr("play.download_multiple")));
    answer_in_box(&text)
}

/// Decides and, on an explicit Yes, runs the injected fetcher; no network happens without Yes.
fn offer_run(
    kind: Kind,
    picked: bool,
    card: Option<&str>,
    downloads: &Path,
    ask: impl FnOnce(&[String]) -> Option<bool>,
    fetch_fn: impl FnOnce(Kind, &Path) -> Result<PathBuf>,
) -> OfferResult {
    let to = kind.folder(downloads);
    let declined = to.join(DECLINED);
    if !should_ask(std::fs::read_to_string(&declined).ok().as_deref(), picked) {
        return OfferResult::AlreadyDeclined;
    }
    let lines = offer_lines(kind, card);
    let Some(yes) = ask(&lines) else {
        return OfferResult::NoAnswer;
    };
    if !yes {
        let _ = std::fs::create_dir_all(&to);
        let _ = std::fs::write(&declined, declined_text(kind.command(), picked));
        return OfferResult::Declined;
    }
    let _ = std::fs::remove_file(&declined);
    match fetch_fn(kind, &to) {
        Ok(bin) => OfferResult::Ready(bin),
        Err(error) => OfferResult::FetchFailed(format!("{error:#}\n{}", by_hand(kind, &to))),
    }
}

#[cfg(windows)]
fn show_outcome(text: &str, failed: bool) {
    box_says(text, failed);
}

#[cfg(not(windows))]
fn show_outcome(_text: &str, _failed: bool) {}

/// Asks once whether to fetch `kind`'s files (`picked`: DLSS or FSR was picked; `card`: the
/// card's name where FSR is taken on it by default), and fetches them on an explicit Yes.
fn offer(kind: Kind, picked: bool, card: Option<&str>) {
    let Some(paths) = current_sdk_paths() else { return };
    let result = offer_run(kind, picked, card, &paths.downloads, ask_consent, fetch);
    match result {
        OfferResult::AlreadyDeclined | OfferResult::NoAnswer => println!("{}", tr(missing_key(kind))),
        OfferResult::Declined => println!("{}", tr(skipped_key(kind))),
        OfferResult::Ready(bin) => {
            let text = ready_text(kind, &bin);
            println!("{text}");
            show_outcome(&text, false);
        }
        OfferResult::FetchFailed(text) => {
            println!("{text}");
            show_outcome(&text, true);
        }
    }
}

/// After the first-run choices, before preparation and on the fast path too: offers the files
/// of NVIDIA, AMD and Intel that this start would use and that the native renderer cannot find.
/// The dialog is always the console-free GUI; no UI means no answer, no download, fail closed.
pub(crate) fn start_offer(exe: &Path) {
    let Some(paths) = current_sdk_paths() else { return };
    let settings = crate::title::settings_file(exe);
    let settings = settings.as_deref();
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    let upscaler = upscaler_pick(option(settings, "DARNER_UPSCALER", "upscaler").as_deref());
    let generation = generation_on(option(settings, "DARNER_FRAME_GENERATION", "frame_generation").as_deref());
    let generator = generator_pick(option(settings, "DARNER_FRAME_GENERATOR", "frame_generator").as_deref());
    // F1's pacing row is in the menu's own file.
    let backend = env("DARNER_FG_BACKEND")
        .or_else(|| settings.and_then(|s| darner_hle::settings::menu_value(s, "fg_backend")));
    let streamline = backend.is_some_and(|b| b.trim().eq_ignore_ascii_case("streamline"));
    if upscaler == Pick::Off && !generation && !streamline {
        return;
    }
    let gpu = darner_hle::rig::detect().gpu;
    let rtx = gpu.as_ref().and_then(darner_hle::rig::Gpu::rtx).map(|(generation, _)| generation);
    let plan = plan(upscaler, generation, generator, streamline, rtx);
    let rr = plan.dlss && on_option(option(settings, "DARNER_RR", "ray_reconstruction").as_deref(), None);
    let card = gpu.as_ref().map(|g| g.name.as_str());
    for kind in missing_kinds(&plan, rr, &paths) {
        match kind {
            Kind::Nvidia => offer(Kind::Nvidia, plan.dlss_picked, None),
            Kind::Amd => offer(Kind::Amd, plan.fsr_picked, card.filter(|_| !plan.fsr_picked)),
            Kind::Intel => offer(Kind::Intel, true, None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use darner_core::paths::Roots;
    use std::ffi::OsString;

    const NVIDIA_ALL: [&str; 9] = [
        "sl.interposer.dll",
        "sl.common.dll",
        "sl.dlss.dll",
        "sl.dlss_g.dll",
        "sl.reflex.dll",
        "sl.pcl.dll",
        "nvngx_dlss.dll",
        "nvngx_dlssg.dll",
        "nvngx_dlssd.dll",
    ];
    const AMD_ALL: [&str; 3] = [
        "amd_fidelityfx_loader_dx12.dll",
        "amd_fidelityfx_upscaler_dx12.dll",
        "amd_fidelityfx_framegeneration_dx12.dll",
    ];
    const INTEL_ALL: [&str; 2] = ["libxess_fg.dll", "libxell.dll"];

    fn put(folder: &Path, files: &[&str]) {
        std::fs::create_dir_all(folder).unwrap();
        for file in files {
            std::fs::write(folder.join(file), b"x").unwrap();
        }
    }

    fn lookup(pairs: &[(String, OsString)], name: &str) -> Option<OsString> {
        pairs.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone())
    }

    struct Fixture {
        root: PathBuf,
        roots: Roots,
        install: PathBuf,
        exe: PathBuf,
        local: PathBuf,
        outer_env: Vec<(String, OsString)>,
        native_env: Vec<(String, OsString)>,
    }

    impl Fixture {
        fn new(name: &str) -> Fixture {
            let root = std::env::temp_dir().join(format!("indica-sdk-offer-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let install = root.join("install");
            let exe = install.join("Indica.exe");
            let root_dir = root.join("root");
            let native_runtime = root_dir.join("runtime").join("native");
            let native_exe = native_runtime.join("darner.exe");
            let local = root.join("local");
            std::fs::create_dir_all(&install).unwrap();
            std::fs::create_dir_all(&native_runtime).unwrap();
            std::fs::write(&exe, b"x").unwrap();
            std::fs::write(&native_exe, b"x").unwrap();
            let roots = Roots::at(root_dir).unwrap();
            let outer_env = vec![("LOCALAPPDATA".to_owned(), local.clone().into_os_string())];
            let mut native_env = outer_env.clone();
            native_env.push(("DARNER_NATIVE_RAW_BY".to_owned(), OsString::from(format!("{}|game|build", exe.display()))));
            Fixture { root, roots, install, exe, local, outer_env, native_env }
        }

        fn outer_paths(&self) -> SdkPaths {
            self.roots.sdk_paths(Some(&self.exe), &|name| lookup(&self.outer_env, name))
        }

        fn native_paths(&self) -> SdkPaths {
            let native_exe = self.roots.native_runtime_dir().join("darner.exe");
            self.roots.sdk_paths(Some(&native_exe), &|name| lookup(&self.native_env, name))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn hidden_fetches_use_no_window() {
        assert!(hidden_fetcher(false), "F1/hidden/desktop fetch never shows a console");
        assert!(!hidden_fetcher(true), "intentional terminal fetch may show its output");
    }

    #[test]
    #[cfg(windows)]
    fn a_failed_download_dialog_does_not_count_as_declined() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IDNO, IDYES};
        assert_eq!(box_answer(0), None);
        assert_eq!(box_answer(IDNO), Some(false));
        assert_eq!(box_answer(IDYES), Some(true));
    }

    #[test]
    fn files_put_by_hand_where_the_text_says_are_found() {
        darner_core::i18n::initialize(None);
        let to = std::env::temp_dir().join(format!("darner_by_hand_{}", std::process::id()));
        for (kind, files, folder) in [
            (Kind::Nvidia, &fetched::NVIDIA_FILES[..], fetched::nvidia_bin(&to)),
            (Kind::Amd, &fetched::AMD_FILES[..], to.clone()),
            (Kind::Intel, &fetched::INTEL_FILES[..], to.clone()),
        ] {
            let text = by_hand(kind, &to);
            assert!(files.iter().all(|f| text.contains(f)) && text.contains(&folder.display().to_string()), "{text}");
            std::fs::create_dir_all(&folder).unwrap();
            files.iter().for_each(|f| std::fs::write(folder.join(f), b"").unwrap());
            assert!(match kind {
                Kind::Nvidia => fetched::fetched_nvidia(&folder),
                Kind::Amd => fetched::fetched_amd(&folder),
                Kind::Intel => fetched::fetched_intel(&folder),
            });
        }
        let _ = std::fs::remove_dir_all(&to);
    }

    #[test]
    fn options_are_read_by_their_text_or_their_number() {
        assert_eq!(upscaler_pick(None), Pick::Default);
        assert_eq!(upscaler_pick(Some("default")), Pick::Default);
        assert_eq!(upscaler_pick(Some(" OFF ")), Pick::Off);
        assert_eq!(upscaler_pick(Some("0")), Pick::Off);
        assert_eq!(upscaler_pick(Some("DLSS")), Pick::Dlss);
        assert_eq!(upscaler_pick(Some("2")), Pick::Fsr);
        assert_eq!(upscaler_pick(Some("dittosr")), Pick::Other);
        assert_eq!(generator_pick(Some("1")), Pick::Dlss);
        assert_eq!(generator_pick(Some("fsr")), Pick::Fsr);
        assert_eq!(generator_pick(Some("mvfg")), Pick::Other);
        assert_eq!(generator_pick(Some("4")), Pick::Other);
        assert_eq!([generator_pick(Some("XeSS")), generator_pick(Some("5"))], [Pick::Xess; 2]);
        assert_eq!(generator_pick(Some("default")), Pick::Default);
        for off in [None, Some("off"), Some("0"), Some("default"), Some("")] {
            assert!(!generation_on(off), "{off:?}");
        }
        for on in ["1", "2x", " 4X ", "6"] {
            assert!(generation_on(Some(on)), "{on}");
        }
    }

    #[test]
    fn an_rtx_card_wants_nvidias_files_by_default_and_frame_generations_from_rtx_40() {
        let p = plan(Pick::Default, false, Pick::Default, false, Some(50));
        assert!(p.dlss && p.dlssg && !p.dlss_picked && !p.fsr && !p.streamline);
        // RTX 30: DLSS, not DLSS frame generation; FSR generates where frame generation is on.
        let p = plan(Pick::Default, false, Pick::Default, false, Some(30));
        assert!(p.dlss && !p.dlssg && !p.fsr);
        let p = plan(Pick::Default, true, Pick::Default, false, Some(30));
        assert!(p.dlss && !p.dlssg && p.fsr && p.fsr_fg && !p.fsr_picked);
        // DLSS frame generation picked on an RTX 30 (MFG Unlocker): its model too.
        let p = plan(Pick::Default, true, Pick::Dlss, false, Some(30));
        assert!(p.dlss && p.dlssg && p.dlss_picked);
        // Streamline's pacing wants Streamline.
        let p = plan(Pick::Default, false, Pick::Default, true, Some(40));
        assert!(p.streamline && p.dlss_picked);
    }

    #[test]
    fn another_card_takes_fsr_by_default_and_never_nvidias_files() {
        let p = plan(Pick::Default, false, Pick::Default, false, None);
        assert!(!p.dlss && p.fsr && !p.fsr_picked && !p.fsr_fg);
        let p = plan(Pick::Dlss, true, Pick::Dlss, true, None);
        assert!(!p.dlss && !p.dlss_picked && !p.streamline);
        let p = plan(Pick::Fsr, false, Pick::Default, false, Some(50));
        assert!(!p.dlss && p.fsr && p.fsr_picked);
        // Off, DittoSR and MVFG want neither.
        assert_eq!(plan(Pick::Off, false, Pick::Default, false, None), Plan::default());
        assert_eq!(plan(Pick::Other, true, Pick::Other, false, Some(50)), Plan::default());
        // XeSS is wanted where it was picked and is on, whatever the card, and nobody else's frame generation then.
        for rtx in [None, Some(30), Some(50)] {
            let p = plan(Pick::Default, true, Pick::Xess, false, rtx);
            assert!(p.xess && p.fsr == rtx.is_none() && !p.fsr_picked, "{rtx:?}");
            assert!(!plan(Pick::Default, false, Pick::Xess, false, rtx).xess && !plan(Pick::Default, true, Pick::Default, false, rtx).xess);
        }
    }

    #[test]
    fn nvidia_missing_requires_the_requested_models_and_streamline() {
        let root = std::env::temp_dir().join(format!("darner-sdk-offer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let model = root.join("dlss");
        std::fs::create_dir_all(&model).unwrap();
        let folders = [model.clone()];
        assert!(nvidia_missing(&folders, false, true, false));
        assert!(nvidia_missing(&folders, false, true, false));
        std::fs::write(model.join(NVIDIA_UPSCALER), b"x").unwrap();
        assert!(!nvidia_missing(&folders, false, true, false));
        // nvngx_dlss.dll alone (the RTX 5070 start): frame generation's model is missing.
        assert!(nvidia_missing(&folders, true, true, false));
        std::fs::write(model.join(NVIDIA_FRAMEGEN), b"x").unwrap();
        assert!(!nvidia_missing(&folders, true, true, false));
        assert!(nvidia_missing(&folders, true, false, false), "Streamline wanted and not found");
        // Ray Reconstruction asked: its model is wanted too.
        assert!(nvidia_missing(&folders, true, true, true));
        std::fs::write(model.join(NVIDIA_RAYS), b"x").unwrap();
        assert!(!nvidia_missing(&folders, true, true, true));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_no_is_kept_and_only_a_pick_after_an_unpicked_no_asks_again() {
        assert!(should_ask(None, false));
        assert!(should_ask(None, true));
        let plain = declined_text("get-dlss", false);
        assert!(plain.contains("Indica.exe get-dlss"));
        assert!(!should_ask(Some(&plain), false));
        assert!(should_ask(Some(&plain), true), "DLSS picked after a no without it (#514)");
        let with_pick = declined_text("get-fsr", true);
        assert!(!should_ask(Some(&with_pick), true));
        assert!(!should_ask(Some(&with_pick), false));
        // Darner's own marker reads as a no without a pick.
        assert!(!should_ask(Some("asked once; `darner get-dlss` fetches them\r\n"), false));
    }

    #[test]
    fn the_fetch_folders_are_under_the_isolated_roots_downloads_folder() {
        let downloads = Path::new(r"C:\Users\x\AppData\Local\IndicaNative\downloads");
        assert_eq!(Kind::Nvidia.folder(downloads), downloads.join("nvidia-sdk"));
        assert_eq!(Kind::Amd.folder(downloads), downloads.join("amd-fidelityfx"));
        assert_eq!(Kind::Nvidia.command(), "get-dlss");
        assert_eq!(Kind::Amd.command(), "get-fsr");
        assert_eq!((Kind::Intel.folder(downloads), Kind::Intel.command()), (downloads.join("intel-xess"), "get-xess"));
        assert!(!downloads.to_string_lossy().contains("darner"));
    }

    #[test]
    fn the_built_in_fetchers_check_signatures_and_hashes_and_take_a_folder() {
        assert!(FETCH_NVIDIA.contains("Get-AuthenticodeSignature"));
        assert!(FETCH_NVIDIA.contains("-notmatch 'NVIDIA'"));
        assert!(FETCH_NVIDIA.contains("https://github.com/NVIDIA-RTX/Streamline/releases/download/"));
        for f in fetched::NVIDIA_FILES {
            assert!(FETCH_NVIDIA.contains(&format!("'{f}'")), "{f} is fetched");
        }
        assert!(FETCH_NVIDIA.contains("'sl.dlss.dll'"));
        assert!(FETCH_NVIDIA.contains("'nvngx_dlssd.dll'"));
        assert_eq!(fetched::NVIDIA_FILES, NVIDIA_FETCHED);
        assert_eq!(fetched::AMD_FILES, darner_core::paths::AMD_FETCHED);
        assert_eq!(fetched::INTEL_FILES, darner_core::paths::INTEL_FILES);
        assert!(FETCH_AMD.contains("Get-FileHash"));
        assert!(FETCH_AMD.contains("https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/"));
        for f in fetched::AMD_FILES {
            assert!(FETCH_AMD.contains(&format!("'{f}'")), "{f} is fetched");
        }
        assert!(FETCH_INTEL.contains("Get-FileHash"));
        assert!(FETCH_INTEL.contains("https://github.com/intel/xess/releases/download/"));
        for f in fetched::INTEL_FILES {
            assert!(FETCH_INTEL.contains(&format!("'{f}'")), "{f} is fetched");
        }
        for script in [FETCH_NVIDIA, FETCH_AMD, FETCH_INTEL] {
            assert!(script.contains("[string]$To"));
        }
    }

    #[test]
    fn explicit_nvidia_fetch_requires_ray_reconstruction_model_too() {
        let root = std::env::temp_dir().join(format!("darner-nvidia-fetch-complete-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        put(&root, &NVIDIA_FETCHED);
        assert!(!nvidia_fetched_complete(&root));
        put(&root, &[NVIDIA_RAYS]);
        assert!(nvidia_fetched_complete(&root));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn offer_and_native_lookup_agree_on_isolated_downloads_for_all_requested_files() {
        let f = Fixture::new("isolated");
        let downloads = f.roots.downloads_dir();
        let nvidia = downloads.join(r"nvidia-sdk\Streamline\bin\x64");
        let amd = downloads.join("amd-fidelityfx");
        let intel = downloads.join("intel-xess");
        put(&nvidia, &NVIDIA_ALL);
        put(&amd, &AMD_ALL);
        put(&intel, &INTEL_ALL);
        let outer = f.outer_paths();
        let native = f.native_paths();
        assert_eq!(outer, native, "outer offer and native lookup resolve one set of folders");
        assert!(outer.nvidia_folders().iter().any(|folder| folder == &nvidia));
        let rtx = plan(Pick::Default, true, Pick::Default, true, Some(50));
        assert!(rtx.dlss && rtx.dlssg && rtx.streamline);
        assert!(missing_kinds(&rtx, true, &outer).is_empty(), "complete NVIDIA set counts, including sl.dlss, FG and RR");
        let fsr = plan(Pick::Fsr, true, Pick::Fsr, false, Some(50));
        assert!(fsr.fsr && fsr.fsr_fg);
        assert!(missing_kinds(&fsr, false, &outer).is_empty());
        let xess = plan(Pick::Off, true, Pick::Xess, false, Some(50));
        assert!(xess.xess);
        assert!(missing_kinds(&xess, false, &outer).is_empty());

        // Missing individual files are detected at the same isolated paths.
        std::fs::remove_file(nvidia.join("nvngx_dlss.dll")).unwrap();
        assert!(missing_kinds(&rtx, true, &outer).contains(&Kind::Nvidia));
        put(&nvidia, &["nvngx_dlss.dll"]);
        assert!(missing_kinds(&rtx, true, &outer).is_empty());
        std::fs::remove_file(nvidia.join("sl.interposer.dll")).unwrap();
        assert!(missing_kinds(&rtx, true, &outer).contains(&Kind::Nvidia));
        put(&nvidia, &["sl.interposer.dll"]);
        std::fs::remove_file(amd.join(AMD_FRAMEGEN)).unwrap();
        assert!(missing_kinds(&fsr, false, &outer).contains(&Kind::Amd));
        put(&amd, &[AMD_FRAMEGEN]);
        std::fs::remove_file(intel.join("libxell.dll")).unwrap();
        assert!(missing_kinds(&xess, false, &outer).contains(&Kind::Intel));
    }

    #[test]
    fn stock_layout_is_read_only_discovery_and_agrees_between_offer_and_native_lookup() {
        let f = Fixture::new("stock");
        let stock = f.local.join("darner");
        let nvidia = stock.join(r"nvidia-sdk\Streamline\bin\x64");
        let amd = stock.join("amd-fidelityfx");
        let intel = stock.join("intel-xess");
        put(&nvidia, &NVIDIA_ALL);
        put(&amd, &AMD_ALL);
        put(&intel, &INTEL_ALL);
        let outer = f.outer_paths();
        let native = f.native_paths();
        assert_eq!(outer, native);
        assert_eq!(outer.stock_root.as_deref(), Some(stock.as_path()));
        assert!(outer.nvidia_folders().contains(&nvidia));
        assert_eq!(first_sdk_place(&outer.fsr_places()).unwrap().0, amd);
        assert_eq!(first_sdk_place(&outer.intel_places()).unwrap().0, intel);
        let rtx = plan(Pick::Default, true, Pick::Default, true, Some(50));
        assert!(missing_kinds(&rtx, true, &outer).is_empty(), "stock NVIDIA set is found read-only, no prompt");
        let fsr = plan(Pick::Fsr, true, Pick::Fsr, false, Some(50));
        assert!(missing_kinds(&fsr, false, &outer).is_empty());
        let xess = plan(Pick::Off, true, Pick::Xess, false, Some(50));
        assert!(missing_kinds(&xess, false, &outer).is_empty());
        // Read-only: reaching the stock set never creates or copies into the isolated root.
        assert!(!f.roots.downloads_dir().exists());
        assert!(!f.roots.root().join("nvidia-sdk").exists());
        // An explicit INDICA_ROOT test/review root keeps the stock fallback out.
        let mut with_override = f.outer_env.clone();
        with_override.push(("INDICA_ROOT".to_owned(), f.roots.root().as_os_str().to_owned()));
        let p = f.roots.sdk_paths(Some(&f.exe), &|name| lookup(&with_override, name));
        assert_eq!(p.stock_root, None);
    }

    #[test]
    fn install_layout_agrees_between_offer_and_native_lookup() {
        let f = Fixture::new("install");
        put(&f.install.join("dlss"), &NVIDIA_ALL);
        put(&f.install.join("fsr"), &AMD_ALL);
        put(&f.install.join("xess"), &INTEL_ALL);
        let outer = f.outer_paths();
        let native = f.native_paths();
        assert_eq!(outer, native);
        assert_eq!(outer.outer_install.as_deref(), Some(f.install.as_path()));
        assert!(outer.nvidia_folders().contains(&f.install.join("dlss")));
        assert_eq!(first_sdk_place(&outer.fsr_places()).unwrap().0, f.install.join("fsr"));
        assert_eq!(first_sdk_place(&outer.intel_places()).unwrap().0, f.install.join("xess"));
        let rtx = plan(Pick::Default, true, Pick::Default, true, Some(50));
        assert!(missing_kinds(&rtx, true, &outer).is_empty());
        let fsr = plan(Pick::Fsr, true, Pick::Fsr, false, Some(50));
        assert!(missing_kinds(&fsr, false, &outer).is_empty());
        let xess = plan(Pick::Off, true, Pick::Xess, false, Some(50));
        assert!(missing_kinds(&xess, false, &outer).is_empty());
    }

    #[test]
    fn no_ui_no_answer_fails_closed_without_fetching_or_recording_refusal() {
        let f = Fixture::new("no-ui");
        let downloads = f.roots.downloads_dir();
        let fetched = std::cell::Cell::new(false);
        let result = offer_run(
            Kind::Nvidia,
            false,
            None,
            &downloads,
            |_| None,
            |_, _| {
                fetched.set(true);
                Ok(PathBuf::new())
            },
        );
        assert_eq!(result, OfferResult::NoAnswer);
        assert!(!fetched.get());
        assert!(!Kind::Nvidia.folder(&downloads).join(DECLINED).exists());
        assert!(!Kind::Nvidia.folder(&downloads).exists());
    }

    #[test]
    fn refusal_is_persisted_and_honored_and_pick_semantics_are_preserved() {
        let f = Fixture::new("refusal");
        let downloads = f.roots.downloads_dir();
        let fetched = std::cell::Cell::new(false);
        let result = offer_run(
            Kind::Nvidia,
            false,
            None,
            &downloads,
            |_| Some(false),
            |_, _| {
                fetched.set(true);
                Ok(PathBuf::new())
            },
        );
        assert_eq!(result, OfferResult::Declined);
        assert!(!fetched.get());
        let declined = Kind::Nvidia.folder(&downloads).join(DECLINED);
        let text = std::fs::read_to_string(&declined).unwrap();
        assert!(text.contains("Indica.exe get-dlss"));
        assert!(!text.contains("picked"));
        // Next start with no new pick: no dialog, no fetch.
        let again = offer_run(
            Kind::Nvidia,
            false,
            None,
            &downloads,
            |_| panic!("declined unpicked must not prompt again without a new pick"),
            |_, _| panic!("declined must not fetch"),
        );
        assert_eq!(again, OfferResult::AlreadyDeclined);
        // A new pick asks once more (the declined refusal had no picked marker).
        let asked = std::cell::Cell::new(false);
        let result = offer_run(
            Kind::Nvidia,
            true,
            None,
            &downloads,
            |_| {
                asked.set(true);
                Some(false)
            },
            |_, _| panic!("refusal must not fetch"),
        );
        assert_eq!(result, OfferResult::Declined);
        assert!(asked.get());
        let text = std::fs::read_to_string(&declined).unwrap();
        assert!(text.contains("picked"));
        let again = offer_run(
            Kind::Nvidia,
            true,
            None,
            &downloads,
            |_| panic!("declined picked must not prompt again"),
            |_, _| panic!("declined picked must not fetch"),
        );
        assert_eq!(again, OfferResult::AlreadyDeclined);
    }

    #[test]
    fn yes_calls_the_existing_fetcher_once_into_the_shared_isolated_destination() {
        let f = Fixture::new("yes");
        let downloads = f.roots.downloads_dir();
        let asked: std::cell::RefCell<Vec<String>> = std::cell::RefCell::new(Vec::new());
        let calls = std::cell::Cell::new(0);
        let result = offer_run(
            Kind::Nvidia,
            true,
            None,
            &downloads,
            |lines| {
                *asked.borrow_mut() = lines.to_vec();
                Some(true)
            },
            |kind, to| {
                calls.set(calls.get() + 1);
                assert_eq!(kind, Kind::Nvidia);
                assert_eq!(to, Kind::Nvidia.folder(&downloads));
                Ok(to.join("Streamline").join("bin").join("x64"))
            },
        );
        assert_eq!(calls.get(), 1);
        assert_eq!(result, OfferResult::Ready(Kind::Nvidia.folder(&downloads).join("Streamline").join("bin").join("x64")));
        assert!(asked.borrow().iter().any(|line| line.contains("NVIDIA") || line.contains("Streamline")));
        assert!(!Kind::Nvidia.folder(&downloads).join(DECLINED).exists());
    }

    #[test]
    fn offline_fetch_failure_is_reported_and_does_not_record_a_refusal() {
        let f = Fixture::new("offline");
        let downloads = f.roots.downloads_dir();
        let calls = std::cell::Cell::new(0);
        let result = offer_run(
            Kind::Amd,
            true,
            None,
            &downloads,
            |_| Some(true),
            |kind, to| {
                calls.set(calls.get() + 1);
                assert_eq!(kind, Kind::Amd);
                assert_eq!(to, Kind::Amd.folder(&downloads));
                Err(anyhow::anyhow!("offline or server unreachable"))
            },
        );
        assert_eq!(calls.get(), 1);
        match result {
            OfferResult::FetchFailed(text) => {
                assert!(text.contains("offline or server unreachable"), "{text}");
                assert!(text.contains("amd_fidelityfx_upscaler_dx12.dll"), "{text}");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(!Kind::Amd.folder(&downloads).join(DECLINED).exists());
    }

    #[test]
    fn consent_copy_strips_console_suffix_and_names_source_license_and_size() {
        darner_core::i18n::initialize(Some("en"));
        assert_eq!(box_question("Download them now? [Y/n] "), "Download them now?");
        assert_eq!(box_question("Download them now?"), "Download them now?");
        assert!(!box_question(tr("play.download_multiple")).contains("[Y/n]"));
        let lines = offer_lines(Kind::Nvidia, None).join("\n");
        assert!(lines.contains("github.com/NVIDIA-RTX/Streamline") && lines.to_ascii_lowercase().contains("licen"));
        let lines = offer_lines(Kind::Amd, Some("Radeon RX 7900")).join("\n");
        assert!(lines.contains("github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK") && lines.contains("85 MB"));
        let lines = offer_lines(Kind::Intel, None).join("\n");
        assert!(lines.contains("github.com/intel/xess") && lines.to_ascii_lowercase().contains("licen"));
    }

    #[test]
    fn sdk_offer_has_no_console_prompt_path() {
        let source = include_str!("sdk_offer.rs");
        assert!(!source.contains(&format!("std::io::{}", "stdin")));
        assert!(!source.contains(&format!("fn {}(", "can_ask")));
        assert!(!source.contains(&format!("Ask{}", "In")));
    }

    #[test]
    fn start_offer_runs_after_first_run_and_before_prep_including_fast_path() {
        let native = include_str!("native.rs");
        let gate = native.find("crate::first_run::gate(game)?").expect("first-run gate");
        let offer = native.find("crate::sdk_offer::start_offer(game);").expect("start offer call");
        let renew = native.find("if renew {").expect("renew block");
        let prep = native.find("parts::write(folder, parts::PARTS)").expect("prep write");
        assert!(gate < offer, "SDK offer must follow first-run choices");
        assert!(offer < renew, "SDK offer must run outside the renew block (fast path included)");
        assert!(offer < prep, "SDK offer must precede preparation");
        assert_eq!(native.matches("crate::sdk_offer::start_offer(game);").count(), 1);
    }
}
