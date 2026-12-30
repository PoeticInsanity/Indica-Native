//! N6 compatible optional plugin isolation and fail-closed Kerosene gate.
//!
//! Production Kerosene compatibility with native guest build `b99f876b` is
//! **not** live-verified. [`production_allowlist`] therefore carries only an
//! unverified Kerosene entry with no proof/pins: every production path fails
//! closed before reading any manifest or plugin binary and before any loader
//! call. A verified allowlist entry is a compile-time trust anchor; only a
//! manifest whose id, version, guest build, proof digest, entry and every file
//! pin (relative-safe filename, byte size, SHA-256) matches that anchor can
//! ever reach the injectable loader, exactly once.
//!
//! The store lives only under `Roots::mods_dir()/optional/<plugin>` (never the
//! legacy Indica/Darner folders, game folder or network). `DARNER_NO_MODS=1`
//! is an absolute short-circuit. No optional plugin is scanned automatically.
//! Startup (`start.rs`, before `mods_are_in`/input detection) resolves the
//! persisted trainer choice through the selective approved-mod route: recovery
//! + gate + active-trainer apply, and only a verified package's pinned
//! loadable files reach [`mods::load_verified_folders`]. `panels::load` only
//! reads menu preferences and never loads a plugin a second time. F10 changes
//! apply through [`apply_menu_preference`]. With production Kerosene
//! unverified, Kerosene (the default preference) remains explicitly unavailable
//! and active stays Off (no silent stock-Native fallback); an explicit legacy
//! Native preference still activates Native, and Off activates Off.
//! F4 has no native FPS toggle/fallback: it routes only to an active verified
//! Kerosene configured with F4 (default), once per press; zero plugin reads/loads happen.
//!
//! Enabling Kerosene later (N6 gate) also requires its license/notice gate:
//! Kerosene 0.14.1-alpha is MIT (ACDevkit and contributors); SDL3,
//! THIRD-PARTY and ViceHook license/NOTICE texts must ship visibly before
//! any enablement. No Kerosene payload binaries or Indica Purple Haze art are
//! committed here.
//!
//! Gated offline install: [`install_verified_package`] accepts a testable
//! [`InstallerContext`], an explicit [`AllowlistEntry`] and a [`PackageSource`]
//! (manifest plus bounded directory or in-memory file map); it validates the
//! gate, exact allowlist/manifest pins and source containment/bounds before
//! calling [`plugin_recovery::publish_package`]. [`install_production_package`]
//! uses the production allowlist and stays closed while Kerosene is
//! unverified. Neither entry point loads a plugin or changes the allowlist;
//! the credits/NOTICE gate and live compatibility proof remain blockers before
//! any verified enablement. The managed loader reuses the existing
//! `mods.rs` folder/host delegation (`load_folders`/`ASI_HOSTS`, ViceHook)
//! and the handle-locked verified helper per pinned file: a verified host
//! delegates adjacent `.asi` files (`LeftToHost`), while host failure fails
//! closed with no standalone ASI fallback. Parent-directory rename/ACL
//! residuals, Authenticode, the multi-file Kerosene/ViceHook host chain and
//! live load verification remain future gates.
//!
//! Package formats: legacy `indica-optional-plugin-v1` stays accepted with its
//! original flat single-component filenames and 1..=16 file cap. The additive
//! `indica-optional-plugin-v2` format supports normalized forward-slash nested
//! relative paths (for example `Kerosene/locales/en.ini`) with explicit bounds:
//! 1..=512 files, at most 8 path components, at most 160 ASCII bytes per
//! component, at most 240 bytes per relative path, 128 MiB per file, 512 MiB
//! total declared package bytes, and a 256 KiB manifest cap. Both formats
//! reject absolute/drive/UNC paths, backslashes, traversal/dot/empty components,
//! ADS/colon, wildcards, control characters, trailing dot/space, Windows
//! reserved device names, duplicate/case-colliding paths and file/directory
//! prefix conflicts. All stores/staging remain under `<root>/mods/optional`;
//! nested packages are verified fail-closed and production Kerosene stays
//! unverified/unavailable.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

use darner_core::paths::Roots;

use crate::plugin_recovery;

pub const OPTIONAL_DIR: &str = "optional";
pub const MANIFEST_FILE: &str = "manifest.txt";
/// Legacy flat manifest format: single-component filenames, 1..=16 files.
pub const MANIFEST_FORMAT: &str = "indica-optional-plugin-v1";
/// Additive nested manifest format: normalized forward-slash relative paths with bounded caps.
pub const MANIFEST_FORMAT_V2: &str = "indica-optional-plugin-v2";
pub const KEROSENE_ID: &str = "kerosene";
pub const KEROSENE_VERSION: &str = "0.14.1-alpha";
/// Existing packaged Indica Purple Haze theme filename (under `live/Kerosene/themes/`).
pub const KEROSENE_DEFAULT_THEME_FILE: &str = "indica-purple-haze.ini";
/// Kerosene's own selected-theme preference key in `live/Kerosene/settings.ini`.
pub const KEROSENE_SETTINGS_THEME_KEY: &str = "theme_file";
/// Relative package path of the mutable Kerosene settings seed.
pub const KEROSENE_SETTINGS_SEED_RELATIVE: &str = "live/Kerosene/settings.ini";
pub const KEROSENE_CREDITS_GATE: &str =
    "Kerosene 0.14.1-alpha is MIT (ACDevkit and contributors); SDL3, THIRD-PARTY and ViceHook license/NOTICE gates must be satisfied before enabling";
pub const F4_VK: u8 = 0x73;
pub const DEFAULT_KEROSENE_MENU_KEY: u8 = F4_VK;

const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
const MAX_FILES: usize = 16;
pub(crate) const MAX_FILES_V2: usize = 512;
pub(crate) const MAX_PATH_DEPTH_V2: usize = 8;
pub(crate) const MAX_COMPONENT_BYTES_V2: usize = 160;
pub(crate) const MAX_RELATIVE_PATH_BYTES_V2: usize = 240;
pub(crate) const MAX_PACKAGE_BYTES_V2: u64 = 512 * 1024 * 1024;
pub(crate) const MAX_DIRS_V2: usize = MAX_FILES_V2;
const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_REASON_CHARS: usize = 240;

/// Private-preview-only second-start allowance for files the pinned plugins legitimately create
/// at runtime. Exact relative paths only, regular non-reparse files bounded in size; they are
/// never manifest pins and never passed to the loader.
#[cfg(indica_private_preview)]
const PREVIEW_RUNTIME_FILES: [(&str, u64); 7] = [
    ("live/FairRaces.log", PREVIEW_RUNTIME_MAX_BYTES),
    ("live/ViceConsole.log", PREVIEW_RUNTIME_MAX_BYTES),
    ("live/ViceHook.log", PREVIEW_RUNTIME_MAX_BYTES),
    ("live/vi_radio.log", PREVIEW_RUNTIME_MAX_BYTES),
    ("live/vi_radio_state.json", PREVIEW_RUNTIME_MAX_BYTES),
    ("live/Kerosene/restore_point.ini", PREVIEW_RUNTIME_MAX_BYTES),
    ("live/Kerosene/state.ini", PREVIEW_RUNTIME_MAX_BYTES),
];
/// Exact mutable seed pins whose bytes may change after a user edits them; they stay
/// manifest/allowlist pins and are never rewritten or passed to the loader.
#[cfg(indica_private_preview)]
const PREVIEW_MUTABLE_SEEDS: [(&str, u64); 3] = [
    ("live/Kerosene/settings.ini", PREVIEW_SEED_MAX_BYTES),
    ("live/ViceHook.ini", PREVIEW_SEED_MAX_BYTES),
    ("live/vi_radio.toml", PREVIEW_SEED_MAX_BYTES),
];
#[cfg(indica_private_preview)]
const PREVIEW_RUNTIME_MAX_BYTES: u64 = 64 * 1024 * 1024;
#[cfg(indica_private_preview)]
const PREVIEW_SEED_MAX_BYTES: u64 = 64 * 1024 * 1024;

#[cfg(indica_private_preview)]
fn preview_mutable_seed_limit(name: &str) -> Option<u64> {
    PREVIEW_MUTABLE_SEEDS.iter().find(|(path, _)| *path == name).map(|(_, limit)| *limit)
}

/// What one verified plugin file must be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginFilePin {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

/// An untrusted on-disk plugin manifest, parsed strictly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginManifest {
    pub format: String,
    pub id: String,
    pub version: String,
    pub guest_build: String,
    pub proof: String,
    pub entry: String,
    pub files: Vec<PluginFilePin>,
}

/// A trusted allowlist entry. Production Kerosene is intentionally `verified: false`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllowlistEntry {
    pub id: String,
    pub version: String,
    pub guest_build: String,
    pub proof: String,
    pub entry: String,
    pub files: Vec<PluginFilePin>,
    pub verified: bool,
}

impl AllowlistEntry {
    pub fn unverified(id: &str, version: &str) -> Self {
        Self {
            id: id.to_owned(),
            version: version.to_owned(),
            guest_build: String::new(),
            proof: String::new(),
            entry: String::new(),
            files: Vec::new(),
            verified: false,
        }
    }

    pub fn verified(
        id: &str,
        version: &str,
        guest_build: &str,
        proof: &str,
        entry: &str,
        files: Vec<PluginFilePin>,
    ) -> Self {
        Self {
            id: id.to_owned(),
            version: version.to_owned(),
            guest_build: guest_build.to_owned(),
            proof: proof.to_owned(),
            entry: entry.to_owned(),
            files,
            verified: true,
        }
    }
}

#[cfg(indica_private_preview)]
include!(concat!(env!("OUT_DIR"), "/preview_allowlist.rs"));

/// Production allowlist: Kerosene stays unverified/unavailable offline.
/// A private-preview build compiled with `INDICA_PRIVATE_PREVIEW=1` carries
/// the compile-time test-pin entry generated from the embedded package
/// manifest; public builds never set that marker and keep the unverified
/// fail-closed entry unchanged.
pub fn production_allowlist() -> Vec<AllowlistEntry> {
    #[cfg(indica_private_preview)]
    {
        private_preview_allowlist()
    }
    #[cfg(not(indica_private_preview))]
    {
        vec![AllowlistEntry::unverified(KEROSENE_ID, KEROSENE_VERSION)]
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeroseneGate {
    Unavailable { reason: String },
    Verified { plugin_id: String, version: String },
}

impl KeroseneGate {
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self::Unavailable { reason: sanitize_reason(&reason.into()) }
    }

    pub fn available(&self) -> bool {
        matches!(self, Self::Verified { .. })
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Verified { .. } => None,
            Self::Unavailable { reason } => Some(reason),
        }
    }
}

/// Production gate status: no IO and no plugin load; always honest unavailable.
/// `DARNER_NO_MODS=1` is an absolute opt-out and wins over any future verified allowlist.
pub fn production_kerosene_gate() -> KeroseneGate {
    production_gate_with_opt_out(KEROSENE_ID, crate::title::BUILD, &production_allowlist(), production_no_mods())
}

/// Gate with explicit opt-out, used by production and synthetic tests. A `no_mods`
/// opt-out returns `Unavailable("DARNER_NO_MODS=1 opt-out")` before allowlist checks,
/// so status/menu/runtime never claim Kerosene available while opted out.
pub fn production_gate_with_opt_out(id: &str, current_build: &str, allowlist: &[AllowlistEntry], no_mods: bool) -> KeroseneGate {
    if no_mods {
        return KeroseneGate::unavailable("DARNER_NO_MODS=1 opt-out");
    }
    production_gate_for(id, current_build, allowlist)
}

pub fn production_gate_for(id: &str, current_build: &str, allowlist: &[AllowlistEntry]) -> KeroseneGate {
    let Some(entry) = allowlist.iter().find(|e| e.id == id) else {
        return KeroseneGate::unavailable(format!("optional plugin {id} is not in the allowlist"));
    };
    if !entry.verified {
        return KeroseneGate::unavailable(format!(
            "Kerosene {KEROSENE_VERSION} compatibility with guest build {current_build} is not live-verified/allowlisted; no compatibility proof/manifest is pinned; plugin stays unavailable ({KEROSENE_CREDITS_GATE})"
        ));
    }
    if let Err(why) = validate_allowlist_entry(entry) {
        return KeroseneGate::unavailable(format!("allowlist entry is invalid: {why}"));
    }
    if entry.guest_build != current_build {
        return KeroseneGate::unavailable(format!(
            "guest build mismatch: allowlist pins {} but current build is {current_build}",
            entry.guest_build
        ));
    }
    KeroseneGate::Verified { plugin_id: entry.id.clone(), version: entry.version.clone() }
}

/// Trainer preference chosen in the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrainerPreference {
    Kerosene,
    Native,
    Off,
}

impl TrainerPreference {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Kerosene => "kerosene",
            Self::Native => "native",
            Self::Off => "off",
        }
    }
}

/// Trainer backend actually active for this session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveTrainer {
    Kerosene,
    Native,
    Off,
}

impl ActiveTrainer {
    fn code(self) -> u8 {
        match self {
            Self::Kerosene => 0,
            Self::Native => 1,
            Self::Off => 2,
        }
    }

    fn from_code(code: u8) -> Self {
        match code {
            0 => Self::Kerosene,
            2 => Self::Off,
            _ => Self::Native,
        }
    }
}

/// Resolved runtime state for the selected preference and gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrainerRuntime {
    pub preference: TrainerPreference,
    pub active: ActiveTrainer,
    pub kerosene_available: bool,
    pub unavailable_reason: Option<String>,
}

/// Resolve the truthful runtime state. Off always disables both trainers, even
/// when Kerosene is unavailable. An unavailable Kerosene preference is reported
/// explicitly and leaves active Off for this session (no silent stock-Native
/// fallback; `kerosene_available = false` plus the unavailable reason; never a
/// silent substitution and never an unverified load). An explicit legacy Native
/// preference still maps to Native; once a verified allowlist/gate exists,
/// Kerosene/Native/Off map directly to their backends.
pub fn resolve_trainer_runtime(preference: TrainerPreference, gate: &KeroseneGate) -> TrainerRuntime {
    match gate {
        KeroseneGate::Unavailable { reason } => {
            let active = match preference {
                TrainerPreference::Native => ActiveTrainer::Native,
                TrainerPreference::Kerosene | TrainerPreference::Off => ActiveTrainer::Off,
            };
            TrainerRuntime { preference, active, kerosene_available: false, unavailable_reason: Some(reason.clone()) }
        }
        KeroseneGate::Verified { .. } => {
            let active = match preference {
                TrainerPreference::Kerosene => ActiveTrainer::Kerosene,
                TrainerPreference::Native => ActiveTrainer::Native,
                TrainerPreference::Off => ActiveTrainer::Off,
            };
            TrainerRuntime { preference, active, kerosene_available: true, unavailable_reason: None }
        }
    }
}

static ACTIVE_TRAINER: AtomicU8 = AtomicU8::new(2); // RC1 safe default: Off (stock Native hidden; Kerosene is default preference)
#[cfg(test)]
pub(crate) static TEST_ACTIVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static KEROSENE_MENU_KEY: AtomicU8 = AtomicU8::new(DEFAULT_KEROSENE_MENU_KEY);
static KEROSENE_UI_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Currently active trainer backend (safe initial value is Off until startup resolves).
pub fn active_trainer() -> ActiveTrainer {
    ActiveTrainer::from_code(ACTIVE_TRAINER.load(Ordering::Relaxed))
}

/// Applies a resolved runtime state. Kerosene resolves Off while unverified;
/// an explicit legacy Native choice resolves Native; Off resolves Off.
pub fn set_active_trainer(active: ActiveTrainer) {
    ACTIVE_TRAINER.store(active.code(), Ordering::Relaxed);
}

/// Whether the built-in Native trainer may act/hotkey/tick for `active`.
pub fn builtin_trainer_enabled(active: ActiveTrainer) -> bool {
    active == ActiveTrainer::Native
}

/// Kerosene menu key preference (default F4); preserved as configured.
pub fn kerosene_menu_key() -> u8 {
    KEROSENE_MENU_KEY.load(Ordering::Relaxed)
}

pub fn set_kerosene_menu_key(vk: u8) {
    let vk = if allowed_kerosene_menu_key(vk) { vk } else { DEFAULT_KEROSENE_MENU_KEY };
    KEROSENE_MENU_KEY.store(vk, Ordering::Relaxed);
}

/// Keys that must never be taken as the Kerosene menu key: W/S (TrueKeys primary
/// movement/throttle) and native/conflict keys F1/F2/F3/F7/F9/F10/F11. F4 stays
/// allowed as the preserved default (when Kerosene is active it is routed to the
/// Kerosene menu once; Alt+F4 remains a Windows system chord handled outside).
pub fn allowed_kerosene_menu_key(vk: u8) -> bool {
    if vk == 0 || matches!(vk, b'W' | b'S') {
        return false;
    }
    !matches!(vk, 0x70 | 0x71 | 0x72 | 0x76 | 0x78 | 0x79 | 0x7A)
}

/// Parse a preserved menu-key preference (`F1`..`F12`, decimal or 0x hex);
/// missing/invalid/conflicting values (W/S, F1/F2/F3/F7/F9/F10/F11) normalize
/// to the safe F4 default, never silently rewritten on disk.
pub fn parse_menu_key(value: Option<&str>) -> u8 {
    let Some(text) = value.map(str::trim).filter(|s| !s.is_empty()) else {
        return DEFAULT_KEROSENE_MENU_KEY;
    };
    let upper = text.to_ascii_uppercase();
    if let Some(num) = upper.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
        if (1..=12).contains(&num) {
            let vk = 0x70 + num - 1;
            return if allowed_kerosene_menu_key(vk) { vk } else { DEFAULT_KEROSENE_MENU_KEY };
        }
        return DEFAULT_KEROSENE_MENU_KEY;
    }
    let parsed = if let Some(hex) = upper.strip_prefix("0X") {
        u8::from_str_radix(hex, 16).ok()
    } else {
        upper.parse::<u8>().ok()
    };
    parsed.filter(|vk| allowed_kerosene_menu_key(*vk)).unwrap_or(DEFAULT_KEROSENE_MENU_KEY)
}

fn menu_style_value(text: &str, wanted: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((key, value)) = line.split_once('=') else { continue };
        if key.trim() == wanted {
            return Some(value.trim().to_owned());
        }
    }
    None
}

/// Read only the preserved Kerosene menu-key preference from menu_style text
/// (no writes; default F4).
pub fn menu_key_from_menu_style(text: &str) -> u8 {
    parse_menu_key(menu_style_value(text, "kerosene_menu_key").as_deref())
}

fn menu_style_text(settings: &Path) -> Option<String> {
    let path = settings.with_file_name("menu_style.ini");
    let mut file = std::fs::File::open(&path).ok()?;
    let mut bytes = Vec::new();
    file.by_ref().take(MAX_MANIFEST_BYTES).read_to_end(&mut bytes).ok()?;
    String::from_utf8(bytes).ok()
}

/// Read the preserved menu-key preference from `<settings folder>/menu_style.ini`
/// without mutating any state (default F4 on missing/invalid; never writes).
pub fn menu_key_from_settings_file(settings: &Path) -> u8 {
    menu_style_text(settings).map(|text| menu_key_from_menu_style(&text)).unwrap_or(DEFAULT_KEROSENE_MENU_KEY)
}

/// Parse the persisted trainer choice (`menu_style.ini` key `trainer_choice`) with
/// the same defaults as the F10 row: missing/unknown values keep Kerosene.
pub fn parse_trainer_preference(value: Option<&str>) -> TrainerPreference {
    match value.map(|text| text.trim().to_ascii_lowercase()).as_deref() {
        Some("native") => TrainerPreference::Native,
        Some("off") => TrainerPreference::Off,
        Some("kerosene") | None => TrainerPreference::Kerosene,
        Some(_) => TrainerPreference::Kerosene,
    }
}

pub fn trainer_preference_from_menu_style(text: &str) -> TrainerPreference {
    parse_trainer_preference(menu_style_value(text, "trainer_choice").as_deref())
}

/// Read the persisted trainer preference from `<settings folder>/menu_style.ini`
/// without writing and with no plugin/manifest read.
pub fn trainer_preference_from_settings_file(settings: &Path) -> TrainerPreference {
    menu_style_text(settings).map(|text| trainer_preference_from_menu_style(&text)).unwrap_or(TrainerPreference::Kerosene)
}

/// Startup preference resolution for RC1: missing/unknown keeps the Kerosene
/// default (which loads only through the verified gate), explicit Off stays Off,
/// and an explicit legacy `native` preference remains honored (file untouched).
#[cfg(not(indica_private_preview))]
fn explicit_startup_preference_from_settings_file(settings: &Path) -> TrainerPreference {
    match menu_style_text(settings)
        .and_then(|text| menu_style_value(&text, "trainer_choice"))
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("off") => TrainerPreference::Off,
        Some("native") => TrainerPreference::Native,
        Some("kerosene") | None => TrainerPreference::Kerosene,
        Some(_) => TrainerPreference::Kerosene,
    }
}

/// Private-preview startup default: the embedded pinned test package loads
/// when no explicit choice exists (or it is Kerosene/unknown); explicit Off
/// and Native remain exact choices and `DARNER_NO_MODS` is checked first by
/// the gate. Public builds never compile this variant.
#[cfg(indica_private_preview)]
fn explicit_startup_preference_from_settings_file(settings: &Path) -> TrainerPreference {
    match menu_style_text(settings)
        .and_then(|text| menu_style_value(&text, "trainer_choice"))
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("off") => TrainerPreference::Off,
        Some("native") => TrainerPreference::Native,
        Some("kerosene") | None => TrainerPreference::Kerosene,
        Some(_) => TrainerPreference::Kerosene,
    }
}

/// Load the preserved menu-key preference into runtime state (read-only on disk).
pub fn load_menu_preferences(settings: &Path) {
    set_kerosene_menu_key(menu_key_from_settings_file(settings));
}

/// The selected `theme_file` value in Kerosene settings text, if non-empty.
pub fn kerosene_theme_file(settings: &str) -> Option<String> {
    menu_style_value(settings, KEROSENE_SETTINGS_THEME_KEY).filter(|value| !value.trim().is_empty())
}

/// Punch the existing Purple Haze Kerosene theme into a **fresh** settings seed:
/// `theme_file=indica-purple-haze.ini`. This does not touch an existing user file;
/// callers pass seed bytes only when creating an absent seed. An explicit non-empty
/// `theme_file` already present in the seed is preserved; a blank one is filled.
/// All other lines, comments, CRLF/LF style and BOM are kept byte-for-byte.
pub fn fresh_kerosene_settings_seed(seed: &[u8]) -> Result<Vec<u8>, String> {
    let text = std::str::from_utf8(seed).map_err(|_| "Kerosene settings seed is not valid UTF-8".to_owned())?;
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut replaced = false;
    let mut saw_explicit = false;
    let mut rebuilt = String::with_capacity(text.len() + 48);
    for piece in text.split_inclusive('\n') {
        let (line, ending) = match piece.strip_suffix('\n') {
            Some(body) => match body.strip_suffix('\r') {
                Some(body) => (body, "\r\n"),
                None => (body, "\n"),
            },
            None => (piece, ""),
        };
        let uncommented = line.split('#').next().unwrap_or("");
        let parsed = uncommented.split_once('=').map(|(key, value)| (key.trim(), value.trim()));
        if let Some((key, value)) = parsed
            && key.eq_ignore_ascii_case(KEROSENE_SETTINGS_THEME_KEY)
        {
            if value.is_empty() {
                rebuilt.push_str(KEROSENE_SETTINGS_THEME_KEY);
                rebuilt.push('=');
                rebuilt.push_str(KEROSENE_DEFAULT_THEME_FILE);
                rebuilt.push_str(ending);
                replaced = true;
            } else {
                saw_explicit = true;
                rebuilt.push_str(piece);
            }
        } else {
            rebuilt.push_str(piece);
        }
    }
    if saw_explicit {
        return Ok(seed.to_vec());
    }
    if !replaced {
        if !rebuilt.is_empty() && !rebuilt.ends_with('\n') {
            rebuilt.push_str(newline);
        }
        rebuilt.push_str(KEROSENE_SETTINGS_THEME_KEY);
        rebuilt.push('=');
        rebuilt.push_str(KEROSENE_DEFAULT_THEME_FILE);
        rebuilt.push_str(newline);
    }
    Ok(rebuilt.into_bytes())
}

/// Seed a fresh Kerosene settings file only when `settings_path` is absent. Existing
/// mutable files (explicit user themes, edited settings, legacy files, directories or
/// links) are never opened for writing, rewritten or normalized. The Purple Haze theme
/// is selected only when the existing packaged theme file sits beside the seed under
/// `themes/indica-purple-haze.ini`; otherwise the seed is copied without a theme key.
/// Returns `true` only when this call created the file.
pub fn seed_fresh_kerosene_settings(settings_path: &Path, seed: &[u8]) -> io::Result<bool> {
    if fs_metadata_exists(settings_path) {
        return Ok(false);
    }
    let theme_beside = settings_path
        .parent()
        .map(|dir| dir.join("themes").join(KEROSENE_DEFAULT_THEME_FILE))
        .is_some_and(|path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()));
    let bytes = if theme_beside {
        fresh_kerosene_settings_seed(seed).map_err(io::Error::other)?
    } else {
        seed.to_vec()
    };
    if let Some(parent) = settings_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(settings_path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(error) => return Err(error),
    };
    use std::io::Write as _;
    let outcome = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = outcome {
        let _ = std::fs::remove_file(settings_path);
        return Err(error);
    }
    Ok(true)
}

fn fs_metadata_exists(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(error) => error.kind() != io::ErrorKind::NotFound,
    }
}

/// The isolated root owning `settings.ini`. Real layouts are
/// `<root>/data/<8-hex-title-ID>/settings.ini` and the benchmark copy
/// `<root>/data/benchmark/<8-hex-title-ID>/settings.ini`; both resolve to
/// `<root>` (never to `<root>/data`).
pub fn roots_from_settings(settings: &Path) -> Option<Roots> {
    if settings.file_name()?.to_str()? != "settings.ini" {
        return None;
    }
    let id_dir = settings.parent()?;
    let expected_id = format!("{:08X}", crate::title::ID);
    if !id_dir.file_name()?.to_str()?.eq_ignore_ascii_case(&expected_id) {
        return None;
    }
    let data_ancestor = id_dir.parent()?;
    let root = if data_ancestor.file_name()?.to_str()?.eq_ignore_ascii_case("data") {
        data_ancestor.parent()?
    } else if data_ancestor.file_name()?.to_str()?.eq_ignore_ascii_case("benchmark") {
        let data = data_ancestor.parent()?;
        if !data.file_name()?.to_str()?.eq_ignore_ascii_case("data") {
            return None;
        }
        data.parent()?
    } else {
        return None;
    };
    Roots::at(root).ok()
}

/// Fail-closed recovery entry point for interrupted optional store state.
pub fn recover_optional_store(roots: &Roots) -> Result<String, String> {
    plugin_recovery::recover_optional_store(roots)
}

/// F4/input routing result. One key event has at most one action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyRoute {
    None,
    KeroseneMenu,
}

/// Route the Kerosene menu key. F4 is reserved for Kerosene and has no native
/// FPS toggle/fallback: when active verified Kerosene is configured with its
/// menu key (F4 default, or a preserved custom key such as F8) that key routes
/// to the Kerosene menu once per press. On repeat, Native/Off/unavailable, or
/// any other key (including F4 when a custom menu key is configured), the route
/// is `None`. F1 and TrueKeys/W/S are never routed here.
pub fn route_trainer_key(active: ActiveTrainer, vk: u8, kerosene_menu_key: u8, repeat: bool) -> KeyRoute {
    if repeat || active != ActiveTrainer::Kerosene {
        return KeyRoute::None;
    }
    if allowed_kerosene_menu_key(kerosene_menu_key) && vk == kerosene_menu_key {
        KeyRoute::KeroseneMenu
    } else {
        KeyRoute::None
    }
}

/// Invoked once by the Kerosene menu-key route when Kerosene is active.
/// Production Kerosene is unavailable, so this is never reached with an unverified plugin.
pub fn kerosene_menu_action() {
    tracing::debug!("optional mods: Kerosene menu key routed once (no unverified plugin loaded)");
}

/// Held/capture seam: only a verified-active Kerosene plugin whose own UI is
/// open may own menu-open input capture; native panels stay independent.
pub fn plugin_owns_ui_capture(active: ActiveTrainer, plugin_ui_open: bool) -> bool {
    active == ActiveTrainer::Kerosene && plugin_ui_open
}

/// Mark the (future, verified) Kerosene UI open state; fail-closed unless
/// Kerosene is active.
pub fn set_kerosene_ui_open(open: bool) {
    KEROSENE_UI_OPEN.store(open && active_trainer() == ActiveTrainer::Kerosene, Ordering::Relaxed);
}

pub fn kerosene_ui_open() -> bool {
    KEROSENE_UI_OPEN.load(Ordering::Relaxed)
}

/// Pure view of whether menu-open held/capture belongs to the plugin now.
pub fn plugin_capture_active() -> bool {
    plugin_owns_ui_capture(active_trainer(), kerosene_ui_open())
}

/// `DARNER_NO_MODS=1` (or true/on/yes) is an absolute opt-out.
pub fn no_mods_from_env(get: impl Fn(&str) -> Option<String>) -> bool {
    get("DARNER_NO_MODS").is_some_and(|v| {
        let v = v.trim().to_ascii_lowercase();
        !v.is_empty() && !matches!(v.as_str(), "0" | "false" | "off" | "no")
    })
}

pub fn production_no_mods() -> bool {
    no_mods_from_env(|k| std::env::var(k).ok())
}

#[cfg(windows)]
pub(crate) fn metadata_is_reparse(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub(crate) fn metadata_is_reparse(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Rejects symlinks, junctions and other reparse points on every existing
/// component from `root` to `path`, and verifies canonical containment inside
/// `root`. Missing trailing components are allowed here so callers keep their
/// normal NotFound/missing-file behavior.
pub(crate) fn verify_fs_contained(path: &Path, root: &Path) -> Result<(), String> {
    let relative = path.strip_prefix(root).map_err(|_| "path escapes isolated store".to_owned())?;
    if let Ok(root_meta) = std::fs::symlink_metadata(root)
        && metadata_is_reparse(&root_meta)
    {
        return Err("isolated root is a reparse point".to_owned());
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err("invalid path component in isolated store".to_owned());
        };
        current.push(part);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) => {
                if metadata_is_reparse(&meta) {
                    return Err("reparse point (symlink/junction) in isolated store path".to_owned());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err("cannot inspect isolated store path".to_owned()),
        }
    }
    let canon_root = std::fs::canonicalize(root).map_err(|_| "cannot resolve isolated store root".to_owned())?;
    let canon_path = std::fs::canonicalize(path).map_err(|_| "cannot resolve isolated store path".to_owned())?;
    if !canon_path.starts_with(&canon_root) {
        return Err("path escapes isolated store after canonicalization".to_owned());
    }
    Ok(())
}

/// Injectable read seam used by the gate/tests to record every plugin-related
/// read without executing any plugin code.
pub trait PluginIo {
    fn read_limited(&mut self, path: &Path, max: u64) -> io::Result<Vec<u8>>;
    fn is_file(&self, path: &Path) -> bool;
    /// Verify containment/no reparse points before reading; synthetic test IO may
    /// keep the default no-op, FsIo performs the real filesystem checks.
    fn verify_contained(&self, _path: &Path, _root: &Path) -> Result<(), String> {
        Ok(())
    }
}

#[derive(Default)]
pub struct FsIo;

impl PluginIo for FsIo {
    fn read_limited(&mut self, path: &Path, max: u64) -> io::Result<Vec<u8>> {
        let meta = std::fs::symlink_metadata(path)?;
        if metadata_is_reparse(&meta) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "reparse point is not allowed in optional store"));
        }
        let file = File::open(path)?;
        let mut bytes = Vec::new();
        file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "file exceeds size limit"));
        }
        Ok(bytes)
    }

    fn is_file(&self, path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok_and(|meta| !metadata_is_reparse(&meta) && meta.is_file())
    }

    fn verify_contained(&self, path: &Path, root: &Path) -> Result<(), String> {
        verify_fs_contained(path, root)
    }
}

/// Loader request supplied only after the gate verified an allowlisted package,
/// its manifest pins and the entry bytes. `containment_root` is the isolated
/// root containing the published store, `entry_path` is the published entry
/// (possibly nested under the plugin directory for v2 packages), `file_name`
/// is the single final path component expected by the handle-locked loader,
/// and `size`/`sha256` are the verified manifest pins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginLoadRequest {
    pub containment_root: PathBuf,
    pub entry_path: PathBuf,
    pub file_name: String,
    pub size: u64,
    pub sha256: String,
}

/// Injectable loader seam. Production uses [`ProductionLoader`] (handle-locked
/// verification plus restricted native load); tests inject fakes and never
/// invoke real `LoadLibraryExW` on synthetic files.
pub trait PluginLoader {
    fn load(&mut self, request: &PluginLoadRequest) -> Result<(), String>;
}

pub struct ProductionLoader;

impl PluginLoader for ProductionLoader {
    fn load(&mut self, request: &PluginLoadRequest) -> Result<(), String> {
        crate::mods::load_optional_library_verified(
            &request.containment_root,
            &request.entry_path,
            &request.file_name,
            request.size,
            &request.sha256,
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateOutcome {
    Disabled { reason: String },
    NotRequested { preference: TrainerPreference },
    Unavailable { reason: String },
    Loaded { plugin_id: String, version: String, entry: PathBuf },
}

impl GateOutcome {
    pub fn loaded(&self) -> bool {
        matches!(self, Self::Loaded { .. })
    }
}

/// Sanitize a fail-closed reason for logs (single line, bounded length, no
/// control characters or path separators from untrusted input).
pub fn sanitize_reason(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else if c == '/' || c == '\\' { '_' } else { c })
        .collect();
    let mut out = String::new();
    for word in cleaned.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(word.chars());
        if out.chars().count() >= MAX_REASON_CHARS {
            break;
        }
    }
    out.chars().take(MAX_REASON_CHARS).collect()
}

fn safe_piece(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && !text.starts_with('.')
}

/// Windows device names are reserved even with an extension (`CON`, `NUL.txt`,
/// `COM1.asi`, ...). Reject them so pins cannot alias devices or fail unpredictably.
fn windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM0" | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT0" | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

/// Relative-safe single filename: no separators, drive/root/prefix/parent,
/// hidden name, traversal, alternate data stream, trailing dot, or Windows
/// reserved device name.
pub fn safe_file_name(name: &str) -> bool {
    if !safe_piece(name, 160) || name == "." || name == ".." || name.ends_with('.') || windows_reserved_name(name) {
        return false;
    }
    let path = Path::new(name);
    let mut comps = path.components();
    matches!(comps.next(), Some(Component::Normal(_))) && comps.next().is_none()
}

/// One nested relative-path component: ASCII alphanumeric plus `.`, `_`, `-`;
/// no empty/dot/leading-dot/trailing-dot/space, no reserved Windows device name.
fn safe_relative_component(component: &str) -> bool {
    !component.is_empty()
        && component.len() <= MAX_COMPONENT_BYTES_V2
        && component != "."
        && component != ".."
        && !component.starts_with('.')
        && !component.ends_with('.')
        && !component.ends_with(' ')
        && component.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !windows_reserved_name(component)
}

/// Normalized forward-slash relative package path (v2): bounded total length,
/// component count and component length; rejects absolute/UNC/drive/root paths,
/// backslashes, traversal/dot/empty components, ADS/colon, wildcards,
/// whitespace/control characters, trailing dots and reserved device names.
pub fn safe_relative_path(path: &str) -> bool {
    if path.is_empty()
        || path.len() > MAX_RELATIVE_PATH_BYTES_V2
        || path.starts_with('/')
        || path.ends_with('/')
        || path.contains('\\')
        || path.contains(':')
        || path.contains("//")
        || path.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    let mut components = 0usize;
    for component in path.split('/') {
        components += 1;
        if components > MAX_PATH_DEPTH_V2 || !safe_relative_component(component) {
            return false;
        }
    }
    components > 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PackageLimits {
    pub(crate) nested: bool,
    pub(crate) max_files: usize,
    pub(crate) max_depth: usize,
    pub(crate) max_total_bytes: Option<u64>,
}

const LEGACY_LIMITS: PackageLimits =
    PackageLimits { nested: false, max_files: MAX_FILES, max_depth: 1, max_total_bytes: None };
const NESTED_LIMITS: PackageLimits = PackageLimits {
    nested: true,
    max_files: MAX_FILES_V2,
    max_depth: MAX_PATH_DEPTH_V2,
    max_total_bytes: Some(MAX_PACKAGE_BYTES_V2),
};

pub(crate) fn package_limits(format: &str) -> Result<PackageLimits, String> {
    match format {
        MANIFEST_FORMAT => Ok(LEGACY_LIMITS),
        MANIFEST_FORMAT_V2 => Ok(NESTED_LIMITS),
        other => Err(format!("unsupported manifest format '{}'", sanitize_reason(other))),
    }
}

fn pin_name_allowed(limits: PackageLimits, name: &str) -> bool {
    if limits.nested { safe_relative_path(name) } else { safe_file_name(name) }
}

pub fn safe_plugin_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
        && id != "."
        && id != ".."
        && !windows_reserved_name(id)
}

fn is_hex_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn validate_files(files: &[PluginFilePin], entry: &str, limits: PackageLimits) -> Result<(), String> {
    if files.is_empty() || files.len() > limits.max_files {
        return Err(format!("files count must be 1..={}", limits.max_files));
    }
    let mut seen_files = std::collections::BTreeSet::new();
    let mut dir_spellings: BTreeMap<String, String> = BTreeMap::new();
    let mut total_bytes = 0u64;
    for pin in files {
        if !pin_name_allowed(limits, &pin.name) {
            return Err(format!("unsafe or invalid filename '{}'", sanitize_reason(&pin.name)));
        }
        if pin.name.eq_ignore_ascii_case(MANIFEST_FILE) {
            return Err(format!("filename '{MANIFEST_FILE}' is reserved for the manifest"));
        }
        // Case-insensitive dedup: Windows folders treat Helper.dll and helper.dll
        // as the same file, so pins must not alias each other.
        if !seen_files.insert(pin.name.to_ascii_lowercase()) {
            return Err(format!("duplicate file pin '{}'", pin.name));
        }
        if limits.nested {
            let parts: Vec<&str> = pin.name.split('/').collect();
            for depth in 1..parts.len() {
                let prefix = parts[..depth].join("/");
                let lower = prefix.to_ascii_lowercase();
                match dir_spellings.get(&lower) {
                    Some(spelling) if spelling != &prefix => {
                        return Err(format!("case-colliding directory component in '{}'", sanitize_reason(&pin.name)));
                    }
                    Some(_) => {}
                    None => {
                        dir_spellings.insert(lower, prefix);
                    }
                }
            }
        }
        if pin.size == 0 || pin.size > MAX_FILE_BYTES {
            return Err(format!("invalid size for '{}'", pin.name));
        }
        if !is_hex_digest(&pin.sha256) {
            return Err(format!("invalid SHA-256 pin for '{}'", pin.name));
        }
        if let Some(limit) = limits.max_total_bytes {
            total_bytes = total_bytes.checked_add(pin.size).ok_or_else(|| "package total size overflow".to_owned())?;
            if total_bytes > limit {
                return Err(format!("package total size exceeds {limit} bytes"));
            }
        }
    }
    if dir_spellings.keys().any(|dir| seen_files.contains(dir)) {
        return Err("file pin conflicts with a directory path".to_owned());
    }
    if !pin_name_allowed(limits, entry) || !files.iter().any(|p| p.name == entry) {
        return Err("entry must be one of the pinned files".to_owned());
    }
    Ok(())
}

pub(crate) fn validate_manifest_shape(manifest: &PluginManifest) -> Result<(), String> {
    let limits = package_limits(&manifest.format)?;
    if !safe_plugin_id(&manifest.id) {
        return Err("invalid plugin id".to_owned());
    }
    if !safe_piece(&manifest.version, 64) {
        return Err("invalid version".to_owned());
    }
    if manifest.guest_build.len() < 8
        || manifest.guest_build.len() > 128
        || !manifest.guest_build.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("guest_build must be a hexadecimal build id".to_owned());
    }
    if !is_hex_digest(&manifest.proof) {
        return Err("compatibility proof must be a 64-hex SHA-256 digest".to_owned());
    }
    validate_files(&manifest.files, &manifest.entry, limits)
}

fn validate_allowlist_entry(entry: &AllowlistEntry) -> Result<(), String> {
    if !entry.verified {
        return Err("allowlist entry is not verified".to_owned());
    }
    if !safe_plugin_id(&entry.id) || !safe_piece(&entry.version, 64) {
        return Err("invalid allowlist id/version".to_owned());
    }
    if entry.guest_build.len() < 8
        || entry.guest_build.len() > 128
        || !entry.guest_build.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("invalid allowlist guest_build".to_owned());
    }
    if !is_hex_digest(&entry.proof) {
        return Err("invalid allowlist compatibility proof".to_owned());
    }
    // Allowlist entries have no format field; validate against the v2 superset
    // (flat legacy names remain valid) and require exact matching to a manifest.
    validate_files(&entry.files, &entry.entry, NESTED_LIMITS)
}

fn same_files(a: &[PluginFilePin], b: &[PluginFilePin]) -> bool {
    let norm = |files: &[PluginFilePin]| -> BTreeMap<String, (u64, String)> {
        files.iter().map(|f| (f.name.clone(), (f.size, f.sha256.clone()))).collect()
    };
    norm(a) == norm(b)
}

fn manifests_equivalent(a: &PluginManifest, b: &PluginManifest) -> bool {
    a.format == b.format
        && a.id == b.id
        && a.version == b.version
        && a.guest_build == b.guest_build
        && a.proof == b.proof
        && a.entry == b.entry
        && same_files(&a.files, &b.files)
}

pub(crate) fn manifest_matches_allowlist(manifest: &PluginManifest, entry: &AllowlistEntry) -> Result<(), String> {
    validate_allowlist_entry(entry)?;
    validate_manifest_shape(manifest)?;
    if manifest.id != entry.id || manifest.version != entry.version {
        return Err("manifest id/version does not match allowlist".to_owned());
    }
    if manifest.guest_build != entry.guest_build {
        return Err(format!(
            "manifest guest_build does not match allowlist ({} != {})",
            manifest.guest_build, entry.guest_build
        ));
    }
    if manifest.proof != entry.proof {
        return Err("compatibility proof does not match allowlist".to_owned());
    }
    if manifest.entry != entry.entry {
        return Err("entry file does not match allowlist".to_owned());
    }
    if !same_files(&manifest.files, &entry.files) {
        return Err("file pins (name, size, SHA-256) do not match allowlist".to_owned());
    }
    Ok(())
}

/// Strict manifest text format (`key = value`, `file = name | size | sha256`).
pub(crate) fn parse_manifest(text: &str) -> Result<PluginManifest, String> {
    if text.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("manifest exceeds size limit".to_owned());
    }
    let mut format = None;
    let mut id = None;
    let mut version = None;
    let mut guest_build = None;
    let mut proof = None;
    let mut entry = None;
    let mut files = Vec::new();
    for (idx, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("manifest line {}: expected key = value", idx + 1));
        };
        let (key, value) = (key.trim(), value.trim());
        let set_once = |slot: &mut Option<String>, v: &str| -> Result<(), String> {
            if slot.is_some() {
                return Err(format!("manifest line {}: duplicate {key}", idx + 1));
            }
            if v.is_empty() {
                return Err(format!("manifest line {}: empty {key}", idx + 1));
            }
            *slot = Some(v.to_owned());
            Ok(())
        };
        match key {
            "format" => set_once(&mut format, value)?,
            "id" => set_once(&mut id, value)?,
            "version" => set_once(&mut version, value)?,
            "guest_build" => set_once(&mut guest_build, value)?,
            "proof" => set_once(&mut proof, value)?,
            "entry" => set_once(&mut entry, value)?,
            "file" => {
                let parts: Vec<&str> = value.split('|').map(str::trim).collect();
                if parts.len() != 3 {
                    return Err(format!("manifest line {}: file wants name | size | sha256", idx + 1));
                }
                let size = parts[1].parse::<u64>().map_err(|_| format!("manifest line {}: invalid size", idx + 1))?;
                files.push(PluginFilePin { name: parts[0].to_owned(), size, sha256: parts[2].to_owned() });
            }
            other => return Err(format!("manifest line {}: unknown key {}", idx + 1, sanitize_reason(other))),
        }
    }
    let manifest = PluginManifest {
        format: format.ok_or("manifest missing format")?,
        id: id.ok_or("manifest missing id")?,
        version: version.ok_or("manifest missing version")?,
        guest_build: guest_build.ok_or("manifest missing guest_build")?,
        proof: proof.ok_or("manifest missing proof")?,
        entry: entry.ok_or("manifest missing entry")?,
        files,
    };
    validate_manifest_shape(&manifest)?;
    Ok(manifest)
}

pub(crate) fn render_manifest(manifest: &PluginManifest) -> Result<String, String> {
    validate_manifest_shape(manifest)?;
    let mut text = String::new();
    text.push_str(&format!("format = {}\n", manifest.format));
    text.push_str(&format!("id = {}\n", manifest.id));
    text.push_str(&format!("version = {}\n", manifest.version));
    text.push_str(&format!("guest_build = {}\n", manifest.guest_build));
    text.push_str(&format!("proof = {}\n", manifest.proof));
    text.push_str(&format!("entry = {}\n", manifest.entry));
    let mut files = manifest.files.clone();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    for pin in files {
        text.push_str(&format!("file = {} | {} | {}\n", pin.name, pin.size, pin.sha256));
    }
    Ok(text)
}

/// Files and directories found in a verified package tree (relative paths use
/// normalized forward slashes; `manifest.txt` at the root is listed in `files`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TreeScan {
    pub(crate) files: std::collections::BTreeSet<String>,
    pub(crate) dirs: std::collections::BTreeSet<String>,
}

fn scan_tree_dir(
    dir: &Path,
    rel_dir: &str,
    limits: PackageLimits,
    max_dirs: usize,
    out: &mut TreeScan,
) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|_| "package directory could not be listed".to_owned())?;
    for entry in entries {
        let entry = entry.map_err(|_| "package directory entry could not be read".to_owned())?;
        let raw = entry.file_name();
        let name = raw.to_str().ok_or_else(|| "package directory has a non-UTF-8 entry name".to_owned())?;
        let rel = if rel_dir.is_empty() { name.to_owned() } else { format!("{rel_dir}/{name}") };
        if rel.len() > MAX_RELATIVE_PATH_BYTES_V2 {
            return Err("package tree entry path exceeds length limit".to_owned());
        }
        let depth = rel.split('/').count();
        if depth > limits.max_depth {
            return Err("package tree exceeds maximum depth".to_owned());
        }
        if depth > 1 && !limits.nested {
            return Err(format!("package source entry '{}' is not a regular file", sanitize_reason(name)));
        }
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|_| "package entry could not be inspected".to_owned())?;
        if metadata_is_reparse(&meta) {
            return Err(format!("package tree contains a reparse point: '{}'", sanitize_reason(&rel)));
        }
        if meta.is_dir() {
            if !limits.nested {
                return Err(format!("package source entry '{}' is not a regular file", sanitize_reason(name)));
            }
            if out.dirs.len() >= max_dirs {
                return Err("package directory has too many subdirectories".to_owned());
            }
            out.dirs.insert(rel.clone());
            scan_tree_dir(&path, &rel, limits, max_dirs, out)?;
        } else if meta.is_file() {
            if out.files.len() >= limits.max_files.saturating_add(1) {
                return Err("package directory has too many files".to_owned());
            }
            out.files.insert(rel);
        } else {
            return Err(format!("package source entry '{}' is not a regular file", sanitize_reason(name)));
        }
    }
    Ok(())
}

/// Scans a real (non-reparse) package tree and verifies its exact file and
/// directory set against the manifest pins (plus optional/required root
/// `manifest.txt`). Bounded by the format's file/depth/component caps.
pub(crate) fn scan_and_match_tree(root: &Path, manifest: &PluginManifest, require_manifest: bool) -> Result<(), String> {
    scan_and_match_tree_allowed(root, manifest, require_manifest, &[])
}

fn scan_and_match_tree_allowed(
    root: &Path,
    manifest: &PluginManifest,
    require_manifest: bool,
    allowed_extra: &[(&str, u64)],
) -> Result<(), String> {
    validate_manifest_shape(manifest)?;
    let limits = package_limits(&manifest.format)?;
    let root_meta = std::fs::symlink_metadata(root).map_err(|_| "package directory is missing or unreadable".to_owned())?;
    if metadata_is_reparse(&root_meta) {
        return Err("package directory is a reparse point (symlink/junction)".to_owned());
    }
    if !root_meta.is_dir() {
        return Err("package path is not a directory".to_owned());
    }
    let mut scan = TreeScan::default();
    let max_dirs = if limits.nested { MAX_DIRS_V2 } else { 0 };
    scan_tree_dir(root, "", limits, max_dirs, &mut scan)?;
    let manifest_present = scan.files.contains(MANIFEST_FILE);
    if require_manifest && !manifest_present {
        return Err(format!("package directory is missing '{MANIFEST_FILE}'"));
    }
    let mut expected_files: std::collections::BTreeSet<String> = manifest.files.iter().map(|p| p.name.clone()).collect();
    if manifest_present {
        expected_files.insert(MANIFEST_FILE.to_owned());
    }
    // Private-preview only (empty for public builds): accept exact listed extra regular files
    // within their individual byte bounds; missing extras are fine, directories/reparse/unknown
    // names are not admitted. `scan.files` holds the on-disk spelling, so this is exact-case.
    for &(rel, max_bytes) in allowed_extra {
        if !safe_relative_path(rel) {
            return Err("unsafe preview runtime allowance path".to_owned());
        }
        if !scan.files.contains(rel) {
            continue;
        }
        let path = root.join(rel);
        let meta = std::fs::symlink_metadata(&path).map_err(|_| "package entry could not be inspected".to_owned())?;
        if metadata_is_reparse(&meta) {
            return Err(format!("package tree contains a reparse point: '{}'", sanitize_reason(rel)));
        }
        if !meta.is_file() {
            return Err(format!("preview runtime allowance '{}' is not a regular file", sanitize_reason(rel)));
        }
        if meta.len() > max_bytes {
            return Err(format!("preview runtime file '{}' exceeds size limit", sanitize_reason(rel)));
        }
        expected_files.insert(rel.to_owned());
    }
    if scan.files != expected_files {
        if scan.files.iter().any(|file| !expected_files.contains(file)) {
            return Err("package directory contains a file not in manifest pins".to_owned());
        }
        return Err("package directory file set does not match manifest pins".to_owned());
    }
    let mut expected_dirs = std::collections::BTreeSet::new();
    if limits.nested {
        for pin in &manifest.files {
            let parts: Vec<&str> = pin.name.split('/').collect();
            for depth in 1..parts.len() {
                expected_dirs.insert(parts[..depth].join("/"));
            }
        }
    }
    if scan.dirs != expected_dirs {
        if scan.dirs.iter().any(|dir| !expected_dirs.contains(dir)) {
            return Err("package directory contains a directory not required by manifest pins".to_owned());
        }
        return Err("package directory set does not match manifest pins".to_owned());
    }
    Ok(())
}

/// Creates only the contained parent directories for a validated relative
/// package path under `base` (no symlink/junction, no escape, no reparse).
pub(crate) fn create_contained_parents(base: &Path, rel: &str) -> Result<PathBuf, String> {
    if !safe_relative_path(rel) {
        return Err("unsafe relative package path".to_owned());
    }
    let parts: Vec<&str> = rel.split('/').collect();
    let (file_name, dirs) = parts.split_last().ok_or_else(|| "empty relative package path".to_owned())?;
    let mut current = base.to_path_buf();
    for part in dirs {
        current.push(part);
        if !current.starts_with(base) || !safe_relative_component(part) {
            return Err("package path escapes the staging directory".to_owned());
        }
        match std::fs::symlink_metadata(&current) {
            Ok(meta) => {
                if metadata_is_reparse(&meta) || !meta.is_dir() {
                    return Err("package parent path is not a plain directory".to_owned());
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                std::fs::create_dir(&current).map_err(|e| format!("cannot create package subdirectory: {e}"))?;
                let meta = std::fs::symlink_metadata(&current).map_err(|_| "cannot inspect created package subdirectory".to_owned())?;
                if metadata_is_reparse(&meta) || !meta.is_dir() {
                    return Err("created package subdirectory is unsafe".to_owned());
                }
            }
            Err(_) => return Err("package parent directory could not be inspected".to_owned()),
        }
    }
    let destination = current.join(file_name);
    if !destination.starts_with(base) {
        return Err("package destination escapes the staging directory".to_owned());
    }
    Ok(destination)
}

/// Root-local optional plugin directory: `<root>/mods/optional/<plugin>`.
pub fn optional_root(roots: &Roots) -> PathBuf {
    roots.mods_dir().join(OPTIONAL_DIR)
}

pub fn plugin_dir(roots: &Roots, plugin_id: &str) -> Result<PathBuf, String> {
    if !safe_plugin_id(plugin_id) {
        return Err("invalid plugin id".to_owned());
    }
    let base = optional_root(roots);
    let dir = base.join(plugin_id);
    if !dir.starts_with(&base) {
        return Err("plugin path escapes optional store".to_owned());
    }
    Ok(dir)
}

fn package_parent(name: &str) -> &str {
    name.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn package_file_name(name: &str) -> &str {
    name.rsplit_once('/').map_or(name, |(_, file)| file)
}

/// Files from one verified package that the managed route may hand to the
/// existing folder loader: the pinned entry, any pinned host ([`ASI_HOSTS`])
/// and any pinned adjacent `.asi` in the entry's folder. Non-loadable package
/// assets and nested data stay untouched. Every returned pin was already
/// checked against the allowlist and manifest by the caller.
fn managed_loadable_pins<'a>(entry: &str, pins: &'a [PluginFilePin]) -> Vec<&'a PluginFilePin> {
    let entry_parent = package_parent(entry);
    pins.iter()
        .filter(|pin| {
            if pin.name == entry {
                return true;
            }
            if package_parent(&pin.name) != entry_parent {
                return false;
            }
            let name = package_file_name(&pin.name);
            let lower = name.to_ascii_lowercase();
            crate::mods::ASI_HOSTS.contains(&lower.as_str())
                || Path::new(name).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("asi"))
        })
        .collect()
}

fn pin_is_asi(name: &str) -> bool {
    Path::new(package_file_name(name)).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("asi"))
}

fn pin_is_host(name: &str) -> bool {
    let lower = package_file_name(name).to_ascii_lowercase();
    crate::mods::ASI_HOSTS.contains(&lower.as_str())
}

/// Reject unsupported managed package load shapes before any loader call.
/// Supported shapes are the existing ViceHook host+ASI route (verified host
/// plus adjacent verified ASIs, with entry being the host or an adjacent ASI)
/// and one standalone verified ASI. A host package cannot load a non-host DLL
/// entry, a no-host package cannot chain multiple ASIs (a later failure would
/// leave earlier modules loaded), and generic non-library entries are not a
/// managed plugin shape. Every accepted multi-file case loads the host first
/// and either delegates all ASIs (`LeftToHost`) or fails before loading any
/// ASI/module; ordinary single-ASI/loader tests remain supported.
fn validate_managed_load_shape(entry: &str, pins: &[PluginFilePin]) -> Result<(), String> {
    let selected = managed_loadable_pins(entry, pins);
    let hosts: Vec<&PluginFilePin> = selected.iter().copied().filter(|pin| pin_is_host(&pin.name)).collect();
    if hosts.len() > 1 {
        return Err("unsupported managed plugin load shape: multiple plugin hosts".to_owned());
    }
    if let Some(host) = hosts.first() {
        if !(entry == host.name || pin_is_asi(entry)) {
            return Err(
                "unsupported managed plugin load shape: entry must be the verified ViceHook host or an adjacent verified ASI (entry/host mismatch or non-host DLL entry)"
                    .to_owned(),
            );
        }
        if let Some(other) = selected.iter().find(|pin| pin.name != host.name && !pin_is_asi(&pin.name)) {
            return Err(format!(
                "unsupported managed plugin load shape: verified file '{}' is not a host/ASI alongside the host",
                sanitize_reason(&other.name)
            ));
        }
        return Ok(());
    }
    if selected.len() != 1 {
        return Err(
            "unsupported managed plugin load shape: no-host multi-file chain could partially load; only the host+ASI route or one verified ASI is supported"
                .to_owned(),
        );
    }
    if pin_is_asi(entry) {
        return Ok(());
    }
    if Path::new(package_file_name(entry)).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("dll")) {
        return Err("unsupported managed plugin load shape: non-host DLL entry is not supported".to_owned());
    }
    Err("unsupported managed plugin load shape: entry must be a verified ASI or ViceHook host".to_owned())
}

/// Testable, offline-safe installer context. A production caller must pass the
/// real production allowlist and `DARNER_NO_MODS` state; synthetic verified
/// entries are test seams only, exactly like [`evaluate_and_maybe_load`].
#[derive(Clone, Copy)]
pub struct InstallerContext<'a> {
    pub roots: &'a Roots,
    pub current_build: &'a str,
    pub allowlist: &'a [AllowlistEntry],
    pub no_mods: bool,
}

/// Caller-supplied package source for [`install_verified_package`]: a manifest
/// plus either an in-memory file map or a bounded source directory. A directory
/// must contain only the pinned files (and may contain a matching `manifest.txt`,
/// which is checked); v2 packages may contain exactly the nested directories
/// required by their pins. Extra/alias entries, unexpected/empty directories,
/// symlinks and junctions are rejected. The manifest is always supplied
/// explicitly.
pub enum PackageSource<'a> {
    Files {
        manifest: &'a PluginManifest,
        files: &'a BTreeMap<String, Vec<u8>>,
    },
    Directory {
        manifest: &'a PluginManifest,
        root: &'a Path,
    },
}

impl<'a> PackageSource<'a> {
    pub fn manifest(&self) -> &'a PluginManifest {
        match self {
            PackageSource::Files { manifest, .. } | PackageSource::Directory { manifest, .. } => manifest,
        }
    }
}

/// Serializes gated installs so two concurrent calls cannot race the store's
/// journal; a second concurrent install is rejected (fail-closed) rather than
/// interleaving publish transactions.
static INSTALL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn check_install_gate(ctx: &InstallerContext<'_>, entry: &AllowlistEntry) -> Result<(), String> {
    if ctx.no_mods {
        return Err("DARNER_NO_MODS=1 opt-out".to_owned());
    }
    validate_allowlist_entry(entry).map_err(|why| format!("install allowlist entry invalid: {why}"))?;
    let mut listed = ctx.allowlist.iter().filter(|candidate| candidate.id == entry.id);
    let Some(first) = listed.next() else {
        return Err(format!("optional plugin {} is not in the allowlist", sanitize_reason(&entry.id)));
    };
    if listed.next().is_some() {
        return Err(format!("allowlist has duplicate/ambiguous entries for {}", sanitize_reason(&entry.id)));
    }
    if first != entry {
        return Err("explicit allowlist entry does not match the installer allowlist".to_owned());
    }
    match production_gate_for(&entry.id, ctx.current_build, ctx.allowlist) {
        KeroseneGate::Verified { plugin_id, version } if plugin_id == entry.id && version == entry.version => Ok(()),
        KeroseneGate::Verified { .. } => Err("install gate resolved a different plugin/version".to_owned()),
        KeroseneGate::Unavailable { reason } => Err(format!("plugin install refused: {reason}")),
    }
}

fn validate_source_manifest(ctx: &InstallerContext<'_>, entry: &AllowlistEntry, manifest: &PluginManifest) -> Result<(), String> {
    validate_manifest_shape(manifest).map_err(|why| format!("invalid package manifest: {why}"))?;
    manifest_matches_allowlist(manifest, entry).map_err(|why| format!("manifest is not allowlisted: {why}"))?;
    if manifest.guest_build != ctx.current_build {
        return Err(format!(
            "manifest guest build mismatch: manifest {} vs current {}",
            manifest.guest_build, ctx.current_build
        ));
    }
    Ok(())
}

fn source_regular_file(path: &Path, root: &Path, label: &str) -> Result<u64, String> {
    verify_fs_contained(path, root).map_err(|why| format!("unsafe package source path for '{label}': {why}"))?;
    let meta = std::fs::symlink_metadata(path).map_err(|_| format!("package source file '{label}' is missing or unreadable"))?;
    if metadata_is_reparse(&meta) {
        return Err(format!("package source path for '{label}' is a reparse point (symlink/junction)"));
    }
    if !meta.is_file() {
        return Err(format!("package source entry '{label}' is not a regular file"));
    }
    Ok(meta.len())
}

fn read_source_directory(manifest: &PluginManifest, root: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    // The source root itself must be a real, non-reparse directory contained in
    // itself by canonicalization; each pinned file is then checked again below.
    verify_fs_contained(root, root).map_err(|why| format!("unsafe package source directory: {why}"))?;
    let meta = std::fs::symlink_metadata(root).map_err(|_| "package source directory is missing or unreadable".to_owned())?;
    if metadata_is_reparse(&meta) || !meta.is_dir() {
        return Err("package source root must be a real directory (no reparse point)".to_owned());
    }
    scan_and_match_tree(root, manifest, false).map_err(|why| format!("unsafe or invalid package source tree: {why}"))?;
    let mut io = FsIo;
    let manifest_copy = root.join(MANIFEST_FILE);
    if std::fs::symlink_metadata(&manifest_copy).is_ok() {
        // Optional manifest copy in the directory must match the explicit
        // manifest argument exactly (parsed shape, pins and proof).
        let bytes = io
            .read_limited(&manifest_copy, MAX_MANIFEST_BYTES)
            .map_err(|_| "package source manifest.txt could not be read within bounds".to_owned())?;
        let text = String::from_utf8(bytes).map_err(|_| "package source manifest.txt is not valid UTF-8".to_owned())?;
        let parsed = parse_manifest(&text).map_err(|why| format!("package source manifest.txt is invalid: {why}"))?;
        if !manifests_equivalent(&parsed, manifest) {
            return Err("package source manifest.txt does not match the supplied manifest".to_owned());
        }
    }
    let mut files = BTreeMap::new();
    for pin in &manifest.files {
        let path = root.join(&pin.name);
        if !path.starts_with(root) {
            return Err(format!("package source path escapes source root for '{}'", pin.name));
        }
        let len = source_regular_file(&path, root, &pin.name)?;
        if len != pin.size {
            return Err(format!("package size mismatch for '{}'", pin.name));
        }
        let bytes = io
            .read_limited(&path, pin.size)
            .map_err(|_| format!("package source file '{}' could not be read within bounds", pin.name))?;
        if bytes.len() as u64 != pin.size {
            return Err(format!("package size mismatch for '{}'", pin.name));
        }
        if sha256_hex(&bytes) != pin.sha256 {
            return Err(format!("package SHA-256 mismatch for '{}'", pin.name));
        }
        files.insert(pin.name.clone(), bytes);
    }
    Ok(files)
}

fn verified_source_files(manifest: &PluginManifest, source: &PackageSource<'_>) -> Result<BTreeMap<String, Vec<u8>>, String> {
    match source {
        PackageSource::Directory { root, .. } => read_source_directory(manifest, root),
        PackageSource::Files { files, .. } => {
            if files.len() != manifest.files.len() {
                return Err("package file set does not match manifest pins".to_owned());
            }
            let mut loaded = BTreeMap::new();
            for pin in &manifest.files {
                let Some(bytes) = files.get(&pin.name) else {
                    return Err(format!("package is missing pinned file '{}'", pin.name));
                };
                if bytes.len() as u64 != pin.size {
                    return Err(format!("package size mismatch for '{}'", pin.name));
                }
                if bytes.len() as u64 > MAX_FILE_BYTES {
                    return Err(format!("package file '{}' exceeds size limit", pin.name));
                }
                if sha256_hex(bytes) != pin.sha256 {
                    return Err(format!("package SHA-256 mismatch for '{}'", pin.name));
                }
                loaded.insert(pin.name.clone(), bytes.clone());
            }
            // Reject extra keys, including case aliases, even if lengths matched.
            if files.keys().any(|key| !manifest.files.iter().any(|pin| pin.name == *key)) {
                return Err("package contains a file not in manifest pins".to_owned());
            }
            Ok(loaded)
        }
    }
}

/// Gated optional-plugin installer entry point: validates an explicit allowlist
/// entry against the installer context and gate, validates the caller-supplied
/// manifest and source files (bounded, contained, no reparse/symlink/escape),
/// then publishes through the existing journal/staging/recovery store machine.
/// No plugin is loaded or executed and no allowlist is modified. Refusals before
/// `publish_package` perform zero store writes; publication failures are rolled
/// back by the existing recovery state machine.
pub fn install_verified_package(
    ctx: &InstallerContext<'_>,
    entry: &AllowlistEntry,
    source: &PackageSource<'_>,
) -> Result<PathBuf, String> {
    let _guard = match INSTALL_LOCK.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::WouldBlock) => return Err("another optional plugin install is already in progress".to_owned()),
        Err(std::sync::TryLockError::Poisoned(_)) => return Err("optional plugin installer lock is poisoned".to_owned()),
    };
    check_install_gate(ctx, entry)?;
    let manifest = source.manifest();
    validate_source_manifest(ctx, entry, manifest)?;
    let files = verified_source_files(manifest, source)?;
    // Same pure package validator used by the publisher, before any store write.
    plugin_recovery::validate_package(manifest, &files)?;
    plugin_recovery::publish_package(ctx.roots, manifest, &files)
}

fn install_production_package_with_env(
    roots: &Roots,
    source: &PackageSource<'_>,
    get_env: impl Fn(&str) -> Option<String>,
) -> Result<PathBuf, String> {
    let no_mods = no_mods_from_env(&get_env);
    let allowlist = production_allowlist();
    let gate = production_gate_with_opt_out(KEROSENE_ID, crate::title::BUILD, &allowlist, no_mods);
    if let KeroseneGate::Unavailable { reason } = gate {
        return Err(format!("plugin install refused: {reason}"));
    }
    let entry = allowlist
        .iter()
        .find(|entry| entry.id == KEROSENE_ID)
        .ok_or_else(|| "production allowlist has no Kerosene entry".to_owned())?;
    let ctx = InstallerContext { roots, current_build: crate::title::BUILD, allowlist: &allowlist, no_mods };
    install_verified_package(&ctx, entry, source)
}

/// Production entry point. Today the production Kerosene allowlist is
/// unverified, so this fails closed with the honest gate reason (and
/// `DARNER_NO_MODS` is honored first) before touching any source or store.
pub fn install_production_package(roots: &Roots, source: &PackageSource<'_>) -> Result<PathBuf, String> {
    install_production_package_with_env(roots, source, |key| std::env::var(key).ok())
}

/// Read health of the optional store under the isolated root only.
pub(crate) fn gate_store_health(roots: &Roots) -> Result<(), String> {
    match plugin_recovery::health(roots) {
        plugin_recovery::StoreHealth::Clean => Ok(()),
        plugin_recovery::StoreHealth::Interrupted(reason) | plugin_recovery::StoreHealth::Corrupt(reason) => {
            Err(format!("optional plugin store is fail-closed ({})", sanitize_reason(&reason)))
        }
    }
}

/// Evaluate the fail-closed gate and, only when every pin/proof matches a
/// verified allowlist entry, load the one allowlisted entry exactly once.
pub fn evaluate_and_maybe_load(
    roots: &Roots,
    preference: TrainerPreference,
    current_build: &str,
    allowlist: &[AllowlistEntry],
    no_mods: bool,
    io: &mut dyn PluginIo,
    loader: &mut dyn PluginLoader,
) -> GateOutcome {
    let unavailable = |reason: &str| GateOutcome::Unavailable { reason: sanitize_reason(reason) };
    if no_mods {
        return GateOutcome::Disabled { reason: "DARNER_NO_MODS=1 opt-out".to_owned() };
    }
    if preference != TrainerPreference::Kerosene {
        return GateOutcome::NotRequested { preference };
    }
    let Some(entry) = allowlist.iter().find(|e| e.id == KEROSENE_ID) else {
        return unavailable("optional plugin kerosene is not in the allowlist");
    };
    if !entry.verified {
        return unavailable(&format!(
            "Kerosene {KEROSENE_VERSION} compatibility with guest build {current_build} is not live-verified; no compatibility proof/manifest is pinned; plugin stays unavailable ({KEROSENE_CREDITS_GATE})"
        ));
    }
    if let Err(why) = validate_allowlist_entry(entry) {
        return unavailable(&format!("allowlist entry invalid: {why}"));
    }
    if entry.guest_build != current_build {
        return unavailable(&format!("guest build mismatch: allowlisted {} vs current {current_build}", entry.guest_build));
    }
    let optional_base = optional_root(roots);
    if let Err(why) = gate_store_health(roots) {
        return unavailable(&why);
    }
    let Ok(dir) = plugin_dir(roots, KEROSENE_ID) else {
        return unavailable("invalid optional plugin path");
    };
    let manifest_path = dir.join(MANIFEST_FILE);
    if let Err(why) = io.verify_contained(&manifest_path, &optional_base) {
        return unavailable(&format!("unsafe plugin manifest path: {why}"));
    }
    let manifest_bytes = match io.read_limited(&manifest_path, MAX_MANIFEST_BYTES) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return unavailable("missing plugin manifest"),
        Err(_) => return unavailable("plugin manifest could not be read"),
    };
    let manifest_text = match String::from_utf8(manifest_bytes) {
        Ok(text) => text,
        Err(_) => return unavailable("plugin manifest is not valid UTF-8"),
    };
    let manifest = match parse_manifest(&manifest_text) {
        Ok(m) => m,
        Err(why) => return unavailable(&format!("invalid plugin manifest: {why}")),
    };
    if let Err(why) = manifest_matches_allowlist(&manifest, entry) {
        return unavailable(&format!("manifest is not allowlisted: {why}"));
    }
    if manifest.guest_build != current_build {
        return unavailable(&format!(
            "manifest guest build mismatch: manifest {} vs current {current_build}",
            manifest.guest_build
        ));
    }
    let limits = match package_limits(&manifest.format) {
        Ok(limits) => limits,
        Err(why) => return unavailable(&format!("invalid plugin manifest: {why}")),
    };
    if let Err(why) = io.verify_contained(&dir, &optional_base) {
        return unavailable(&format!("unsafe plugin directory: {why}"));
    }
    // Private-preview-only second-start allowance here at the gate; source-tree
    // validation/install and public builds keep the strict `scan_and_match_tree` path.
    #[cfg(indica_private_preview)]
    let scan_result = scan_and_match_tree_allowed(&dir, &manifest, true, &PREVIEW_RUNTIME_FILES);
    #[cfg(not(indica_private_preview))]
    let scan_result = scan_and_match_tree(&dir, &manifest, true);
    if let Err(why) = scan_result {
        return unavailable(&format!("invalid plugin package tree: {why}"));
    }
    for pin in &entry.files {
        if !pin_name_allowed(limits, &pin.name) {
            return unavailable("unsafe allowlist filename");
        }
        let path = dir.join(&pin.name);
        if !path.starts_with(&dir) || !path.starts_with(&optional_base) {
            return unavailable("plugin file path escapes the isolated optional store");
        }
        if let Err(why) = io.verify_contained(&path, &optional_base) {
            return unavailable(&format!("unsafe pinned plugin path '{}': {why}", pin.name));
        }
        if !io.is_file(&path) {
            return unavailable(&format!("pinned plugin file '{}' is missing", pin.name));
        }
        #[cfg(indica_private_preview)]
        if let Some(limit) = preview_mutable_seed_limit(&pin.name) {
            if io.read_limited(&path, limit).is_err() {
                return unavailable(&format!("mutable preview seed '{}' could not be read or exceeds its size limit", pin.name));
            }
            continue;
        }
        let bytes = match io.read_limited(&path, pin.size.min(MAX_FILE_BYTES)) {
            Ok(bytes) => bytes,
            Err(_) => return unavailable(&format!("pinned plugin file '{}' could not be read", pin.name)),
        };
        if bytes.len() as u64 != pin.size {
            return unavailable(&format!("size mismatch for pinned plugin file '{}'", pin.name));
        }
        if sha256_hex(&bytes) != pin.sha256 {
            return unavailable(&format!("SHA-256 mismatch for pinned plugin file '{}'", pin.name));
        }
    }
    let entry_path = dir.join(&entry.entry);
    let Some(entry_pin) = entry.files.iter().find(|pin| pin.name == entry.entry) else {
        return unavailable("allowlisted entry pin is missing");
    };
    let Some(entry_file_name) = Path::new(&entry.entry).file_name().and_then(|name| name.to_str()) else {
        return unavailable("allowlisted entry has no safe file name");
    };
    // Re-verify containment and pinned entry bytes immediately before the loader
    // call so an entry swapped after the loop is rejected without a loader call.
    if let Err(why) = io.verify_contained(&entry_path, &optional_base) {
        return unavailable(&format!("unsafe entry path before load: {why}"));
    }
    if !io.is_file(&entry_path) {
        return unavailable("allowlisted entry disappeared before load");
    }
    let entry_bytes = match io.read_limited(&entry_path, entry_pin.size.min(MAX_FILE_BYTES)) {
        Ok(bytes) => bytes,
        Err(_) => return unavailable("allowlisted entry could not be re-read before load"),
    };
    if entry_bytes.len() as u64 != entry_pin.size || sha256_hex(&entry_bytes) != entry_pin.sha256 {
        return unavailable("allowlisted entry changed before load (pin mismatch)");
    }
    // Hand only this verified package's pinned entry, pinned host and pinned
    // adjacent ASIs to the existing folder/host loader. Reject unsupported
    // shapes before any loader call so no partial multi-file load can occur;
    // non-loadable package assets and nested data are never passed to a
    // loader, and no unverified folder is scanned.
    if let Err(why) = validate_managed_load_shape(&entry.entry, &entry.files) {
        return unavailable(&why);
    }
    let selected = managed_loadable_pins(&entry.entry, &entry.files);
    let mut load_paths = Vec::with_capacity(selected.len());
    let mut requests = BTreeMap::new();
    for pin in selected {
        let path = dir.join(&pin.name);
        if !path.starts_with(&dir) || !path.starts_with(&optional_base) {
            return unavailable("plugin library path escapes the isolated optional store");
        }
        let file_name = if pin.name == entry.entry { entry_file_name } else { package_file_name(&pin.name) };
        load_paths.push(path.clone());
        requests.insert(
            path.clone(),
            PluginLoadRequest {
                containment_root: roots.root().to_path_buf(),
                entry_path: path,
                file_name: file_name.to_owned(),
                size: pin.size,
                sha256: pin.sha256.clone(),
            },
        );
    }
    let mut loader_error: Option<String> = None;
    let load_events = {
        let mut load = |path: &Path| -> Result<(), u32> {
            let Some(request) = requests.get(path) else {
                if loader_error.is_none() {
                    loader_error = Some("unverified plugin path reached loader".to_owned());
                }
                return Err(1);
            };
            match loader.load(request) {
                Ok(()) => Ok(()),
                Err(why) => {
                    if loader_error.is_none() {
                        loader_error = Some(why);
                    }
                    Err(1)
                }
            }
        };
        crate::mods::load_verified_folders(vec![load_paths.clone()], &mut load)
    };
    let mut handled = 0usize;
    let mut failed: Option<(PathBuf, u32)> = None;
    for event in &load_events {
        match event {
            crate::mods::ModEvent::Loaded(path) => {
                handled += 1;
                tracing::info!(path = %path.display(), "mods: verified optional library loaded");
            }
            crate::mods::ModEvent::LeftToHost { asi, host } => {
                handled += 1;
                tracing::info!(asi = %asi.display(), host = %host.display(), "mods: verified optional ASI left to its host");
            }
            crate::mods::ModEvent::Failed(path, code) => {
                tracing::warn!(path = %path.display(), error = code, "mods: verified optional library did not load");
                if failed.is_none() {
                    failed = Some((path.clone(), *code));
                }
            }
        }
    }
    if let Some((_, code)) = failed {
        let why = loader_error.unwrap_or_else(|| format!("Windows error {code}"));
        return unavailable(&format!("verified plugin loader rejected entry: {why}"));
    }
    if handled != load_paths.len() {
        return unavailable("verified plugin loader rejected entry: not every verified library was handled");
    }
    GateOutcome::Loaded {
        plugin_id: entry.id.clone(),
        version: entry.version.clone(),
        entry: entry_path,
    }
}

/// Production gate entry point: cannot load Kerosene while the production
/// allowlist entry has no compatibility proof; no manifest/binary is read.
pub fn evaluate_production(roots: &Roots, preference: TrainerPreference) -> GateOutcome {
    let no_mods = production_no_mods();
    let allowlist = production_allowlist();
    let mut io = FsIo;
    let mut loader = ProductionLoader;
    evaluate_and_maybe_load(roots, preference, crate::title::BUILD, &allowlist, no_mods, &mut io, &mut loader)
}

/// Injectable startup recovery seam so tests can prove that Off/Native/
/// unavailable/DARNER_NO_MODS startup paths perform zero optional-store reads
/// or recovery calls. Production uses `FsRecovery` only for a verified gate.
pub trait StartupRecovery {
    fn recover(&mut self, roots: &Roots) -> Result<String, String>;
}

pub struct FsRecovery;

impl StartupRecovery for FsRecovery {
    fn recover(&mut self, roots: &Roots) -> Result<String, String> {
        recover_optional_store(roots)
    }
}

/// Truthful runtime state for a gate outcome. Only a `Loaded` verified plugin
/// makes Kerosene active; `Disabled`/`Unavailable` stay explicit and fail closed
/// (Kerosene preference leaves active Off with `kerosene_available = false`;
/// explicit Native remains Native; Off remains Off).
pub fn runtime_for_outcome(preference: TrainerPreference, outcome: &GateOutcome) -> TrainerRuntime {
    match outcome {
        GateOutcome::Loaded { plugin_id, version, .. } => resolve_trainer_runtime(
            preference,
            &KeroseneGate::Verified { plugin_id: plugin_id.clone(), version: version.clone() },
        ),
        GateOutcome::Disabled { reason } | GateOutcome::Unavailable { reason } => {
            resolve_trainer_runtime(preference, &KeroseneGate::unavailable(reason))
        }
        GateOutcome::NotRequested { .. } => resolve_trainer_runtime(preference, &production_kerosene_gate()),
    }
}

/// Store recovery/access is allowed only for a requested, non-opted-out,
/// verified-build allowlisted Kerosene gate. Production's unverified allowlist
/// therefore does zero optional-store reads at startup (and Off/Native/
/// DARNER_NO_MODS do zero reads even with a future verified allowlist).
fn startup_store_access_allowed(
    preference: TrainerPreference,
    no_mods: bool,
    current_build: &str,
    allowlist: &[AllowlistEntry],
) -> bool {
    !no_mods
        && preference == TrainerPreference::Kerosene
        && matches!(production_gate_for(KEROSENE_ID, current_build, allowlist), KeroseneGate::Verified { .. })
}

/// Apply an already evaluated gate outcome to the active trainer and log a
/// sanitized summary.
fn finish_preference_apply(preference: TrainerPreference, outcome: GateOutcome) -> (GateOutcome, TrainerRuntime) {
    let runtime = runtime_for_outcome(preference, &outcome);
    set_active_trainer(runtime.active);
    match &outcome {
        GateOutcome::Loaded { plugin_id, version, .. } => {
            tracing::info!("optional mods: active trainer kerosene ({plugin_id} {version}); preference {}", preference.as_str());
        }
        GateOutcome::Disabled { reason } => {
            tracing::info!("optional mods: {}; active trainer {} (preference {})", sanitize_reason(reason), active_name(runtime.active), preference.as_str());
        }
        GateOutcome::Unavailable { reason } => {
            tracing::info!("optional mods: {}; active trainer {} (preference {})", sanitize_reason(reason), active_name(runtime.active), preference.as_str());
        }
        GateOutcome::NotRequested { .. } => {
            tracing::info!("optional mods: plugin load not requested; active trainer {} (preference {})", active_name(runtime.active), preference.as_str());
        }
    }
    (outcome, runtime)
}

/// Injectable startup boundary: only a requested, non-opted-out verified gate
/// calls the recovery seam; all other paths skip every optional-store read and
/// call the gate directly. Tests use recording IO/loader/recovery to prove zero
/// store reads/probes for Off, Native, unavailable Kerosene and DARNER_NO_MODS.
pub fn apply_preference_with(
    roots: &Roots,
    preference: TrainerPreference,
    current_build: &str,
    allowlist: &[AllowlistEntry],
    no_mods: bool,
    io: &mut dyn PluginIo,
    loader: &mut dyn PluginLoader,
    recovery: &mut dyn StartupRecovery,
) -> (GateOutcome, TrainerRuntime) {
    if startup_store_access_allowed(preference, no_mods, current_build, allowlist)
        && let Err(why) = recovery.recover(roots)
    {
        tracing::warn!("optional mods: store recovery failed closed: {}", sanitize_reason(&why));
    }
    let outcome = evaluate_and_maybe_load(roots, preference, current_build, allowlist, no_mods, io, loader);
    finish_preference_apply(preference, outcome)
}

/// Safe production startup boundary: evaluate the production gate for the
/// persisted preference first (zero optional-store reads for Off/Native/
/// unverified Kerosene/DARNER_NO_MODS), recover only if a verified gate would
/// proceed, then apply the resolved active trainer and log a sanitized outcome.
pub fn apply_production_preference(roots: &Roots, preference: TrainerPreference) -> (GateOutcome, TrainerRuntime) {
    let no_mods = production_no_mods();
    let allowlist = production_allowlist();
    let current_build = crate::title::BUILD;
    if startup_store_access_allowed(preference, no_mods, current_build, &allowlist) {
        let mut recovery = FsRecovery;
        if let Err(why) = recovery.recover(roots) {
            tracing::warn!("optional mods: store recovery failed closed: {}", sanitize_reason(&why));
        }
    }
    let outcome = evaluate_production(roots, preference);
    finish_preference_apply(preference, outcome)
}

/// Selective startup boundary called from `start.rs` in the upstream mod-load
/// slot, before `mods_are_in`/input detection. Reads only the persisted trainer
/// preference (menu state), then runs the same fail-closed gate/recovery/loader
/// exactly once. `DARNER_NO_MODS` is checked before any optional-store access.
pub fn apply_startup_settings(settings: &Path) -> Option<(GateOutcome, TrainerRuntime)> {
    let no_mods = production_no_mods();
    let allowlist = production_allowlist();
    let mut io = FsIo;
    let mut loader = ProductionLoader;
    let mut recovery = FsRecovery;
    apply_startup_settings_with(
        settings,
        crate::title::BUILD,
        &allowlist,
        no_mods,
        &mut io,
        &mut loader,
        &mut recovery,
    )
}

/// Injectable startup-settings seam for synthetic tests (temp roots/fake IO
/// and loader only). Production calls [`apply_startup_settings`].
pub(crate) fn apply_startup_settings_with(
    settings: &Path,
    current_build: &str,
    allowlist: &[AllowlistEntry],
    no_mods: bool,
    io: &mut dyn PluginIo,
    loader: &mut dyn PluginLoader,
    recovery: &mut dyn StartupRecovery,
) -> Option<(GateOutcome, TrainerRuntime)> {
    let Some(roots) = roots_from_settings(settings) else {
        tracing::warn!("optional mods: settings path is outside an isolated root; keeping fail-closed trainer Off");
        return None;
    };
    let preference = explicit_startup_preference_from_settings_file(settings);
    Some(apply_preference_with(
        &roots,
        preference,
        current_build,
        allowlist,
        no_mods,
        io,
        loader,
        recovery,
    ))
}

/// Panel startup only loads menu preferences/display state. The one verified
/// mod load already ran at the selective startup slot; panels never invoke the
/// gate, recovery or loader again.
pub(crate) fn apply_panel_preferences(settings: &Path) {
    load_menu_preferences(settings);
}

/// Pure menu-boundary resolution honoring DARNER_NO_MODS and keeping a future
/// verified Kerosene selection fail-closed (active Off) until a verified startup load.
pub fn menu_runtime_for(preference: TrainerPreference, no_mods: bool, gate: &KeroseneGate) -> TrainerRuntime {
    if no_mods {
        return resolve_trainer_runtime(preference, &KeroseneGate::unavailable("DARNER_NO_MODS=1 opt-out"));
    }
    match (preference, gate) {
        (TrainerPreference::Kerosene, KeroseneGate::Verified { .. }) => resolve_trainer_runtime(
            preference,
            &KeroseneGate::unavailable("verified Kerosene is loaded at startup; restart required"),
        ),
        _ => resolve_trainer_runtime(preference, gate),
    }
}

/// Menu boundary: apply Native/Off immediately, keep unavailable or opted-out
/// Kerosene explicitly fail-closed with active Off (no filesystem, manifest or loader call).
pub fn apply_menu_preference(preference: TrainerPreference) -> TrainerRuntime {
    let gate = production_kerosene_gate();
    let runtime = menu_runtime_for(preference, production_no_mods(), &gate);
    set_active_trainer(runtime.active);
    runtime
}

fn active_name(active: ActiveTrainer) -> &'static str {
    match active {
        ActiveTrainer::Kerosene => "Kerosene",
        ActiveTrainer::Native => "Native",
        ActiveTrainer::Off => "Off",
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    sha256(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Pure Rust streaming SHA-256 (no new dependency needed). Also used by the
/// handle-locked optional-library verifier so pinned bytes are hashed directly
/// from the locked handle instead of a second path read.
pub(crate) struct Sha256 {
    h: [u32; 8],
    buffer: [u8; 64],
    buffered: usize,
    total: u64,
}

impl Sha256 {
    pub(crate) fn new() -> Self {
        Self {
            h: [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19],
            buffer: [0u8; 64],
            buffered: 0,
            total: 0,
        }
    }

    pub(crate) fn update(&mut self, mut data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        if self.buffered > 0 {
            let take = (64 - self.buffered).min(data.len());
            self.buffer[self.buffered..self.buffered + take].copy_from_slice(&data[..take]);
            self.buffered += take;
            data = &data[take..];
            if self.buffered == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buffered = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buffer[..data.len()].copy_from_slice(data);
            self.buffered = data.len();
        }
    }

    pub(crate) fn finish(mut self) -> [u8; 32] {
        let bit_len = self.total.wrapping_mul(8);
        let mut tail = Vec::with_capacity(128);
        tail.extend_from_slice(&self.buffer[..self.buffered]);
        tail.push(0x80);
        while tail.len() % 64 != 56 {
            tail.push(0);
        }
        tail.extend_from_slice(&bit_len.to_be_bytes());
        for chunk in tail.chunks_exact(64) {
            let mut block = [0u8; 64];
            block.copy_from_slice(chunk);
            self.compress(&block);
        }
        let mut out = [0u8; 32];
        for (i, word) in self.h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, chunk: &[u8; 64]) {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
            0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
            0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
            0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
            0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
            0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
            0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
        ];
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = self.h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        let vals = [a, b, c, d, e, f, g, hh];
        for i in 0..8 {
            self.h[i] = self.h[i].wrapping_add(vals[i]);
        }
    }
}

/// Pure Rust SHA-256 (no new dependency needed).
pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::fs;
    use std::path::Path;
    use std::rc::Rc;

    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

    fn temp_root(tag: &str) -> (PathBuf, Roots) {
        let base = std::env::temp_dir().join(format!(
            "indica-n6-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let roots = Roots::at(base.join("root")).unwrap();
        (base, roots)
    }

    struct RecordingIo {
        inner: FsIo,
        reads: Rc<RefCell<Vec<PathBuf>>>,
    }

    impl PluginIo for RecordingIo {
        fn read_limited(&mut self, path: &Path, max: u64) -> io::Result<Vec<u8>> {
            self.reads.borrow_mut().push(path.to_path_buf());
            self.inner.read_limited(path, max)
        }
        fn is_file(&self, path: &Path) -> bool {
            self.inner.is_file(path)
        }
        fn verify_contained(&self, path: &Path, root: &Path) -> Result<(), String> {
            self.inner.verify_contained(path, root)
        }
    }

    struct RecordingLoader {
        calls: Rc<RefCell<Vec<PathBuf>>>,
        fail: bool,
    }

    impl PluginLoader for RecordingLoader {
        fn load(&mut self, request: &PluginLoadRequest) -> Result<(), String> {
            self.calls.borrow_mut().push(request.entry_path.clone());
            if self.fail { Err("synthetic loader failure".to_owned()) } else { Ok(()) }
        }
    }

    struct RequestRecorder {
        requests: Rc<RefCell<Vec<PluginLoadRequest>>>,
        fail: bool,
    }

    impl PluginLoader for RequestRecorder {
        fn load(&mut self, request: &PluginLoadRequest) -> Result<(), String> {
            self.requests.borrow_mut().push(request.clone());
            if self.fail { Err("synthetic request loader failure".to_owned()) } else { Ok(()) }
        }
    }

    #[cfg(windows)]
    #[derive(Clone, Debug)]
    struct HardenedLockProbe {
        read_allowed: bool,
        write_denied: bool,
        delete_denied: bool,
        rename_denied: bool,
    }

    /// Fake actual-LoadLibrary backend used through the real handle-locked
    /// verification helper. Synthetic files only; never calls LoadLibraryExW.
    #[cfg(windows)]
    struct HardenedFakeBackend {
        reported_path: PathBuf,
        calls: Rc<RefCell<Vec<(PathBuf, u64, String)>>>,
        probes: Rc<RefCell<Option<HardenedLockProbe>>>,
        unloads: Rc<RefCell<usize>>,
    }

    #[cfg(windows)]
    impl crate::mods::OptionalLibraryBackend for HardenedFakeBackend {
        type Module = usize;

        fn load(&mut self, verified: &crate::mods::VerifiedLibraryInfo) -> Result<usize, String> {
            self.calls.borrow_mut().push((verified.canonical_path.clone(), verified.size, verified.sha256.clone()));
            let read_allowed = fs::File::open(&verified.canonical_path).is_ok();
            let write_denied = fs::OpenOptions::new().write(true).open(&verified.canonical_path).is_err();
            let delete_denied = fs::remove_file(&verified.canonical_path).is_err();
            let moved = verified.canonical_path.with_extension("moved-by-test");
            let rename_denied = fs::rename(&verified.canonical_path, &moved).is_err();
            *self.probes.borrow_mut() = Some(HardenedLockProbe { read_allowed, write_denied, delete_denied, rename_denied });
            Ok(4242)
        }

        fn module_path(&mut self, _module: &usize) -> Result<PathBuf, String> {
            Ok(self.reported_path.clone())
        }

        fn unload(&mut self, _module: usize) {
            *self.unloads.borrow_mut() += 1;
        }
    }

    #[cfg(windows)]
    struct HardenedFakeLoader {
        backend: HardenedFakeBackend,
    }

    #[cfg(windows)]
    impl PluginLoader for HardenedFakeLoader {
        fn load(&mut self, request: &PluginLoadRequest) -> Result<(), String> {
            crate::mods::load_verified_optional_library_with(
                &request.containment_root,
                &request.entry_path,
                &request.file_name,
                request.size,
                &request.sha256,
                &mut self.backend,
            )
            .map(|_| ())
        }
    }

    struct RecordingRecovery {
        calls: Rc<RefCell<Vec<PathBuf>>>,
    }

    impl StartupRecovery for RecordingRecovery {
        fn recover(&mut self, roots: &Roots) -> Result<String, String> {
            self.calls.borrow_mut().push(roots.root().to_path_buf());
            Ok("recorded synthetic recovery".to_owned())
        }
    }

    struct SwapIo {
        inner: FsIo,
        target: PathBuf,
        reads: Rc<RefCell<usize>>,
    }

    impl PluginIo for SwapIo {
        fn read_limited(&mut self, path: &Path, max: u64) -> io::Result<Vec<u8>> {
            if path == self.target {
                let mut count = self.reads.borrow_mut();
                *count += 1;
                if *count >= 2 {
                    return Ok(b"swapped-after-verification".to_vec());
                }
            }
            self.inner.read_limited(path, max)
        }
        fn is_file(&self, path: &Path) -> bool {
            self.inner.is_file(path)
        }
        fn verify_contained(&self, path: &Path, root: &Path) -> Result<(), String> {
            self.inner.verify_contained(path, root)
        }
    }

    const BUILD: &str = crate::title::BUILD;

    fn proof() -> String {
        sha256_hex(b"indica-n6-synthetic-proof")
    }

    fn synthetic_manifest(id: &str, files: &[(&str, &[u8])], entry: &str) -> PluginManifest {
        PluginManifest {
            format: MANIFEST_FORMAT.to_owned(),
            id: id.to_owned(),
            version: KEROSENE_VERSION.to_owned(),
            guest_build: BUILD.to_owned(),
            proof: proof(),
            entry: entry.to_owned(),
            files: files.iter().map(|(n, b)| PluginFilePin { name: (*n).to_owned(), size: b.len() as u64, sha256: sha256_hex(b) }).collect(),
        }
    }

    fn synthetic_manifest_v2(id: &str, files: &[(&str, &[u8])], entry: &str) -> PluginManifest {
        let mut manifest = synthetic_manifest(id, files, entry);
        manifest.format = MANIFEST_FORMAT_V2.to_owned();
        manifest
    }

    fn allowlist_for(m: &PluginManifest) -> AllowlistEntry {
        AllowlistEntry::verified(&m.id, &m.version, &m.guest_build, &m.proof, &m.entry, m.files.clone())
    }

    fn write_package(roots: &Roots, m: &PluginManifest, files: &[(&str, &[u8])]) {
        let dir = plugin_dir(roots, &m.id).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(MANIFEST_FILE), render_manifest(m).unwrap()).unwrap();
        for (name, bytes) in files {
            let path = dir.join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(path, bytes).unwrap();
        }
    }

    fn run_gate(
        roots: &Roots,
        pref: TrainerPreference,
        current_build: &str,
        allowlist: &[AllowlistEntry],
        no_mods: bool,
    ) -> (GateOutcome, Vec<PathBuf>, Vec<PathBuf>) {
        let reads = Rc::new(RefCell::new(Vec::new()));
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut io = RecordingIo { inner: FsIo, reads: reads.clone() };
        let mut loader = RecordingLoader { calls: calls.clone(), fail: false };
        let out = evaluate_and_maybe_load(roots, pref, current_build, allowlist, no_mods, &mut io, &mut loader);
        let r = reads.borrow().clone();
        let c = calls.borrow().clone();
        (out, r, c)
    }

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // Streaming updates across block boundaries must match one-shot hashing.
        let data: Vec<u8> = (0..2048u32).map(|i| (i.wrapping_mul(37).wrapping_add(11)) as u8).collect();
        let expected = sha256_hex(&data);
        for chunk in [1usize, 2, 7, 31, 63, 64, 65, 127, 128, 333, 2048] {
            let mut hasher = Sha256::new();
            for part in data.chunks(chunk) {
                hasher.update(part);
            }
            let got: String = hasher.finish().iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(got, expected, "streaming chunk size {chunk}");
        }
        let mut empty = Sha256::new();
        empty.update(b"");
        let empty_digest: String = empty.finish().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(empty_digest, sha256_hex(b""));
    }

    #[test]
    fn manifest_parses_roundtrips_and_rejects_traversal_or_invalid_pins() {
        let files: &[(&str, &[u8])] = &[("helper.dll", b"h"), ("plugin.asi", b"p")];
        let m = synthetic_manifest(KEROSENE_ID, files, "plugin.asi");
        let text = render_manifest(&m).unwrap();
        assert_eq!(parse_manifest(&text).unwrap(), m);
        for bad in [
            "../evil.dll",
            "sub/evil.dll",
            "sub\\evil.dll",
            "C:\\evil.dll",
            "/evil.dll",
            ".hidden",
            "",
            "..",
            "CON",
            "con.dll",
            "NUL.txt",
            "COM1.asi",
            "LPT9.dll",
            "trailing.",
        ] {
            assert!(!safe_file_name(bad), "accepted bad filename {bad:?}");
            let mut bad_m = m.clone();
            bad_m.files[0].name = bad.to_owned();
            assert!(validate_manifest_shape(&bad_m).is_err(), "accepted manifest bad filename {bad:?}");
            let bad_pin = format!("file = {bad} | 1 | {}\n", sha256_hex(b"x"));
            let tampered = text.replace(&format!("file = helper.dll | 1 | {}\n", sha256_hex(b"h")), &bad_pin);
            if tampered != text {
                assert!(parse_manifest(&tampered).is_err(), "parser accepted {bad:?}");
            }
        }
        assert!(!safe_plugin_id("../kerosene"));
        assert!(!safe_plugin_id("con"));
        assert!(!safe_plugin_id("nul"));
        assert!(!safe_plugin_id("com1"));
        assert!(safe_plugin_id("kerosene"));
        assert!(plugin_dir(&Roots::at(std::env::temp_dir().join("x")).unwrap(), "../x").is_err());
        // Case-insensitive duplicate pins (Windows aliases) must be rejected.
        let mut dup = m.clone();
        dup.files = vec![
            PluginFilePin { name: "Helper.dll".to_owned(), size: 1, sha256: sha256_hex(b"h") },
            PluginFilePin { name: "helper.dll".to_owned(), size: 1, sha256: sha256_hex(b"h") },
        ];
        dup.entry = "helper.dll".to_owned();
        assert!(validate_manifest_shape(&dup).is_err(), "case-insensitive duplicate pins accepted");
        assert!(parse_manifest(&text.replace("format = ", "format = evil")).is_err());
        assert!(parse_manifest(&text.replace("proof = ", "proof = nothex")).is_err());
        // Duplicate / unknown / missing keys rejected.
        assert!(parse_manifest(&format!("{text}id = kerosene\n")).is_err());
        assert!(parse_manifest("format = indica-optional-plugin-v1\nbogus = 1\n").is_err());
        let mut no_files = m.clone();
        no_files.files.clear();
        assert!(validate_manifest_shape(&no_files).is_err());
    }

    #[test]
    fn production_allowlist_is_honestly_unavailable_and_reads_nothing() {
        let (base, roots) = temp_root("prod");
        let files: &[(&str, &[u8])] = &[("helper.dll", b"h"), ("plugin.asi", b"p")];
        let m = synthetic_manifest(KEROSENE_ID, files, "plugin.asi");
        write_package(&roots, &m, files);
        let gate = production_kerosene_gate();
        assert!(!gate.available());
        assert!(gate.reason().unwrap_or_default().contains("not live-verified"));
        let runtime = resolve_trainer_runtime(TrainerPreference::Kerosene, &gate);
        assert_eq!(runtime.active, ActiveTrainer::Off);
        assert!(!runtime.kerosene_available);
        assert!(runtime.unavailable_reason.is_some());
        let (out, reads, calls) = run_gate(&roots, TrainerPreference::Kerosene, BUILD, &production_allowlist(), false);
        assert!(matches!(out, GateOutcome::Unavailable { .. }));
        assert!(reads.is_empty(), "production unavailable must not read manifest/binary: {reads:?}");
        assert!(calls.is_empty());
        // Production public entry point also stays unavailable with fixture present.
        assert!(matches!(evaluate_production(&roots, TrainerPreference::Kerosene), GateOutcome::Unavailable { .. }));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn verified_allowlist_loads_entry_once_and_only_reads_inside_root() {
        let (base, roots) = temp_root("load");
        let outside = base.join("outside-sentinel.txt");
        fs::write(&outside, b"do-not-touch").unwrap();
        let files: &[(&str, &[u8])] = &[("helper.dll", b"helper-bytes"), ("plugin.asi", b"plugin-entry-bytes")];
        let m = synthetic_manifest(KEROSENE_ID, files, "plugin.asi");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        let runtime = resolve_trainer_runtime(TrainerPreference::Kerosene, &KeroseneGate::Verified { plugin_id: KEROSENE_ID.to_owned(), version: KEROSENE_VERSION.to_owned() });
        assert_eq!(runtime.active, ActiveTrainer::Kerosene);
        assert!(runtime.kerosene_available);
        let (out, reads, calls) = run_gate(&roots, TrainerPreference::Kerosene, BUILD, &allow, false);
        assert!(matches!(out, GateOutcome::Loaded { .. }), "{out:?}");
        let expected_entry = plugin_dir(&roots, KEROSENE_ID).unwrap().join("plugin.asi");
        assert_eq!(calls, vec![expected_entry]);
        assert!(reads.iter().all(|p| p.starts_with(optional_root(&roots))), "reads escaped root: {reads:?}");
        assert!(reads.iter().any(|p| p.ends_with(MANIFEST_FILE)));
        assert!(reads.iter().any(|p| p.ends_with("helper.dll")) && reads.iter().any(|p| p.ends_with("plugin.asi")));
        assert_eq!(fs::read(&outside).unwrap(), b"do-not-touch");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn disabled_and_unavailable_states_have_zero_loader_calls_and_zero_binary_reads() {
        let (base, roots) = temp_root("zero");
        let files: &[(&str, &[u8])] = &[("helper.dll", b"h"), ("plugin.asi", b"p")];
        let m = synthetic_manifest(KEROSENE_ID, files, "plugin.asi");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        let prod_allow = production_allowlist();
        let manifest = optional_root(&roots).join(KEROSENE_ID).join(MANIFEST_FILE);
        let binary_reads = |r: &Vec<PathBuf>| r.iter().filter(|p| p.as_path() != manifest.as_path()).count();

        // Off / Native / DARNER_NO_MODS with a verified package: zero reads/loads.
        for (pref, no_mods, expect) in [
            (TrainerPreference::Off, false, "not_requested"),
            (TrainerPreference::Native, false, "not_requested"),
            (TrainerPreference::Kerosene, true, "disabled"),
        ] {
            let (out, reads, calls) = run_gate(&roots, pref, BUILD, &allow, no_mods);
            match expect {
                "disabled" => assert!(matches!(out, GateOutcome::Disabled { .. }), "{out:?}"),
                _ => assert!(matches!(out, GateOutcome::NotRequested { .. }), "{out:?}"),
            }
            assert!(reads.is_empty(), "{pref:?}/{no_mods}: reads={reads:?}");
            assert!(calls.is_empty(), "{pref:?}/{no_mods}: calls={calls:?}");
        }
        // Unverified production allowlist: zero reads/loads.
        let (out, reads, calls) = run_gate(&roots, TrainerPreference::Kerosene, BUILD, &prod_allow, false);
        assert!(matches!(out, GateOutcome::Unavailable { .. }));
        assert!(reads.is_empty() && calls.is_empty());
        // Allowlist guest-build mismatch: zero reads/loads.
        let (out, reads, calls) = run_gate(&roots, TrainerPreference::Kerosene, "0000000000000000", &allow, false);
        assert!(matches!(out, GateOutcome::Unavailable { .. }));
        assert!(reads.is_empty() && calls.is_empty());
        // Missing manifest: manifest read attempted only, zero binary reads/loader.
        fs::remove_file(&manifest).unwrap();
        let (out, reads, calls) = run_gate(&roots, TrainerPreference::Kerosene, BUILD, &allow, false);
        assert!(matches!(out, GateOutcome::Unavailable { .. }));
        assert_eq!(binary_reads(&reads), 0);
        assert!(calls.is_empty());
        // Restore and tamper manifest guest_build -> manifest read only, zero binary reads/loader.
        write_package(&roots, &m, files);
        let mut bad_build = m.clone();
        bad_build.guest_build = "deadbeefdeadbeef".to_owned();
        fs::write(&manifest, render_manifest(&bad_build).unwrap()).unwrap();
        let (out, reads, calls) = run_gate(&roots, TrainerPreference::Kerosene, BUILD, &allow, false);
        assert!(matches!(out, GateOutcome::Unavailable { .. }));
        assert_eq!(binary_reads(&reads), 0);
        assert!(calls.is_empty());
        // Manifest pin hash mismatch (tampered manifest hash) -> rejected before binary reads/loader.
        write_package(&roots, &m, files);
        let original_manifest = fs::read_to_string(&manifest).unwrap();
        let tampered_manifest = original_manifest.replace(&sha256_hex(b"h"), &sha256_hex(b"wrong"));
        assert_ne!(tampered_manifest, original_manifest, "test tamper must change manifest");
        fs::write(&manifest, tampered_manifest).unwrap();
        let (out, reads, calls) = run_gate(&roots, TrainerPreference::Kerosene, BUILD, &allow, false);
        assert!(matches!(out, GateOutcome::Unavailable { .. }));
        assert_eq!(binary_reads(&reads), 0, "manifest pin mismatch must not read binaries: {reads:?}");
        assert!(calls.is_empty());
        // Binary tamper: verification read happens to detect SHA-256 mismatch, loader still zero.
        write_package(&roots, &m, files);
        fs::write(plugin_dir(&roots, KEROSENE_ID).unwrap().join("helper.dll"), b"tampered").unwrap();
        let (out, reads, calls) = run_gate(&roots, TrainerPreference::Kerosene, BUILD, &allow, false);
        assert!(matches!(out, GateOutcome::Unavailable { .. }));
        assert_eq!(binary_reads(&reads), 1, "one verification read detects binary hash mismatch: {reads:?}");
        assert!(calls.is_empty());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn loader_failure_never_falls_back() {
        let (base, roots) = temp_root("loader-fail");
        let files: &[(&str, &[u8])] = &[("plugin.asi", b"p")];
        let m = synthetic_manifest(KEROSENE_ID, files, "plugin.asi");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        let reads = Rc::new(RefCell::new(Vec::new()));
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut io = RecordingIo { inner: FsIo, reads: reads.clone() };
        let mut loader = RecordingLoader { calls: calls.clone(), fail: true };
        let out = evaluate_and_maybe_load(&roots, TrainerPreference::Kerosene, BUILD, &allow, false, &mut io, &mut loader);
        assert!(matches!(out, GateOutcome::Unavailable { .. }));
        assert_eq!(calls.borrow().len(), 1);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn corrupt_or_interrupted_optional_store_fails_closed_before_reads_or_loads() {
        let (base, roots) = temp_root("recovery-gate");
        let files: &[(&str, &[u8])] = &[("plugin.asi", b"p")];
        let m = synthetic_manifest(KEROSENE_ID, files, "plugin.asi");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        let opt = optional_root(&roots);
        fs::create_dir_all(opt.join(".staging").join("leftover")).unwrap();
        fs::write(opt.join(".staging").join("leftover").join("x"), b"x").unwrap();
        let (out, reads, calls) = run_gate(&roots, TrainerPreference::Kerosene, BUILD, &allow, false);
        assert!(matches!(out, GateOutcome::Unavailable { .. }), "{out:?}");
        assert!(reads.is_empty() && calls.is_empty());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn routing_matrix_single_action_mutual_exclusion_and_input_seams() {
        let _guard = TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(parse_menu_key(None), F4_VK);
        assert_eq!(parse_menu_key(Some("F8")), 0x77);
        assert_eq!(parse_menu_key(Some("0x77")), 0x77);
        assert_eq!(parse_menu_key(Some("garbage")), F4_VK);
        assert_eq!(menu_key_from_menu_style("kerosene_menu_key = F8\n"), 0x77);
        assert_eq!(menu_key_from_menu_style("other = 1\n"), F4_VK);
        // W/S and native/conflict keys normalize to F4; route also rejects raw forbidden menu keys.
        for forbidden in [b'W', b'S', 0x70u8, 0x71, 0x72, 0x76, 0x78, 0x79, 0x7A] {
            assert!(!allowed_kerosene_menu_key(forbidden), "forbidden key accepted: {forbidden:#x}");
            assert_eq!(parse_menu_key(Some(&format!("0x{forbidden:02X}"))), F4_VK);
        }
        for forbidden in ["F1", "F2", "F3", "F7", "F9", "F10", "F11"] {
            assert_eq!(parse_menu_key(Some(forbidden)), F4_VK, "{forbidden} must normalize to F4");
        }
        assert!(allowed_kerosene_menu_key(F4_VK) && allowed_kerosene_menu_key(0x77));
        set_kerosene_menu_key(b'W');
        assert_eq!(kerosene_menu_key(), F4_VK, "raw W menu key must normalize to F4");
        set_kerosene_menu_key(0x77);
        assert_eq!(kerosene_menu_key(), 0x77);
        set_kerosene_menu_key(F4_VK);
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, b'W', b'W', false), KeyRoute::None);
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, b'S', b'S', false), KeyRoute::None);
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, b'W', F4_VK, false), KeyRoute::None);
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, F4_VK, b'W', false), KeyRoute::None, "F4 is not a fallback native FPS toggle");
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, 0x7A, 0x7A, false), KeyRoute::None);

        assert!(builtin_trainer_enabled(ActiveTrainer::Native));
        assert!(!builtin_trainer_enabled(ActiveTrainer::Kerosene));
        assert!(!builtin_trainer_enabled(ActiveTrainer::Off));

        // Kerosene active with default menu key: F4 routes to Kerosene menu once per press, never native FPS line.
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, F4_VK, F4_VK, false), KeyRoute::KeroseneMenu);
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, F4_VK, F4_VK, true), KeyRoute::None);
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, 0x77, F4_VK, false), KeyRoute::None);
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, 0x70, F4_VK, false), KeyRoute::None);
        // Preserved custom menu key: F8 routes Kerosene menu; F4 does nothing (never a native FPS fallback).
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, 0x77, 0x77, false), KeyRoute::KeroseneMenu);
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, 0x77, 0x77, true), KeyRoute::None);
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, F4_VK, 0x77, false), KeyRoute::None);
        // Native active: Kerosene never loaded; F4 and F8 do nothing (no native FPS toggle/fallback).
        assert_eq!(route_trainer_key(ActiveTrainer::Native, F4_VK, F4_VK, false), KeyRoute::None);
        assert_eq!(route_trainer_key(ActiveTrainer::Native, F4_VK, 0x77, false), KeyRoute::None);
        assert_eq!(route_trainer_key(ActiveTrainer::Native, 0x77, 0x77, false), KeyRoute::None);
        // Off active/unavailable: neither trainer active; F4 and F8 do nothing.
        assert_eq!(route_trainer_key(ActiveTrainer::Off, F4_VK, F4_VK, false), KeyRoute::None);
        assert_eq!(route_trainer_key(ActiveTrainer::Off, 0x77, 0x77, false), KeyRoute::None);
        // F1, W/S are never consumed by the trainer route.
        for active in [ActiveTrainer::Kerosene, ActiveTrainer::Native, ActiveTrainer::Off] {
            for vk in [0x70u8, b'W', b'S'] {
                assert_eq!(route_trainer_key(active, vk, F4_VK, false), KeyRoute::None);
            }
        }
        // Menu-open held/capture seam only when Kerosene owns an open UI.
        assert!(plugin_owns_ui_capture(ActiveTrainer::Kerosene, true));
        assert!(!plugin_owns_ui_capture(ActiveTrainer::Kerosene, false));
        assert!(!plugin_owns_ui_capture(ActiveTrainer::Native, true));
        assert!(!plugin_owns_ui_capture(ActiveTrainer::Off, true));
        // Verified gate maps all three preferences; unavailable keeps only explicit legacy Native active (Kerosene -> Off).
        let verified = KeroseneGate::Verified { plugin_id: KEROSENE_ID.to_owned(), version: KEROSENE_VERSION.to_owned() };
        assert_eq!(resolve_trainer_runtime(TrainerPreference::Kerosene, &verified).active, ActiveTrainer::Kerosene);
        assert_eq!(resolve_trainer_runtime(TrainerPreference::Native, &verified).active, ActiveTrainer::Native);
        assert_eq!(resolve_trainer_runtime(TrainerPreference::Off, &verified).active, ActiveTrainer::Off);
        let unavailable = KeroseneGate::unavailable("not verified");
        let kerosene_off = resolve_trainer_runtime(TrainerPreference::Kerosene, &unavailable);
        assert_eq!(kerosene_off.active, ActiveTrainer::Off);
        assert!(!kerosene_off.kerosene_available && kerosene_off.unavailable_reason.is_some());
        assert_eq!(resolve_trainer_runtime(TrainerPreference::Native, &unavailable).active, ActiveTrainer::Native);
        // True Off semantics: Off disables both trainers regardless of Kerosene availability.
        assert_eq!(resolve_trainer_runtime(TrainerPreference::Off, &unavailable).active, ActiveTrainer::Off);
        assert!(!resolve_trainer_runtime(TrainerPreference::Off, &unavailable).kerosene_available);
        assert_eq!(builtin_trainer_enabled(resolve_trainer_runtime(TrainerPreference::Off, &unavailable).active), false);
        // DARNER_NO_MODS absolute opt-out parsing.
        assert!(no_mods_from_env(|k| (k == "DARNER_NO_MODS").then(|| "1".to_owned())));
        assert!(!no_mods_from_env(|k| (k == "DARNER_NO_MODS").then(|| "0".to_owned())));
        assert!(!no_mods_from_env(|_| None));
        // reason sanitization
        let bad = "bad\npath\\with/slash and a very long tail ".repeat(20);
        let clean = sanitize_reason(&bad);
        assert!(!clean.contains('\n') && !clean.contains('/') && !clean.contains('\\'));
        assert!(clean.chars().count() <= MAX_REASON_CHARS);
    }

    #[test]
    fn menu_key_preference_is_read_without_rewriting_file() {
        let (base, roots) = temp_root("menu-key");
        fs::create_dir_all(roots.config_dir()).unwrap();
        let settings = roots.config_dir().join("settings.ini");
        let style = roots.config_dir().join("menu_style.ini");
        let original = "kerosene_menu_key = F8\ntrainer_choice = kerosene\n";
        fs::write(&style, original).unwrap();
        assert_eq!(menu_key_from_menu_style(original), 0x77);
        assert_eq!(menu_key_from_settings_file(&settings), 0x77);
        // A missing preference file keeps the default F4.
        let missing_settings = base.join("missing-folder").join("settings.ini");
        assert_eq!(menu_key_from_settings_file(&missing_settings), F4_VK);
        assert_eq!(fs::read_to_string(&style).unwrap(), original, "menu key preference must not be rewritten");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn fresh_purple_haze_theme_seed_and_mutable_file_preservation() {
        let seed = b"# Indica QoL defaults for Kerosene 0.14.1-alpha\r\n# seed comments stay\r\nmenu_key=F4\r\nupdate_check=0\r\nworkshop_auto_themes=0\r\n";
        let fresh = fresh_kerosene_settings_seed(seed).unwrap();
        assert_eq!(
            String::from_utf8(fresh.clone()).unwrap(),
            "# Indica QoL defaults for Kerosene 0.14.1-alpha\r\n# seed comments stay\r\nmenu_key=F4\r\nupdate_check=0\r\nworkshop_auto_themes=0\r\ntheme_file=indica-purple-haze.ini\r\n"
        );
        assert_eq!(kerosene_theme_file(std::str::from_utf8(&fresh).unwrap()).as_deref(), Some("indica-purple-haze.ini"));
        // Applying the default helper to its own fresh output is idempotent.
        assert_eq!(fresh_kerosene_settings_seed(&fresh).unwrap(), fresh);

        // Explicit user-selected themes in a seed are never replaced or normalized.
        for explicit in [
            "menu_key=F4\r\ntheme_file=indica.ini\r\n",
            "theme_file = my-own-theme.ini\n",
            "theme_file=supporter.ini",
        ] {
            assert_eq!(fresh_kerosene_settings_seed(explicit.as_bytes()).unwrap(), explicit.as_bytes(), "{explicit:?}");
        }
        // Blank default key is filled; comments mentioning the key are ignored.
        assert_eq!(
            String::from_utf8(fresh_kerosene_settings_seed(b"# theme_file=comment\nmenu_key=F4\ntheme_file = \n").unwrap()).unwrap(),
            "# theme_file=comment\nmenu_key=F4\ntheme_file=indica-purple-haze.ini\n"
        );
        // BOM/comments stay in place when appending.
        let bom = b"\xef\xbb\xbf# seed\nmenu_key=F4";
        let with_bom = fresh_kerosene_settings_seed(bom).unwrap();
        assert_eq!(&with_bom[..bom.len()], bom);
        assert!(with_bom.ends_with(b"\ntheme_file=indica-purple-haze.ini\n"));
        assert!(fresh_kerosene_settings_seed(b"\xff\xfe").is_err());
    }

    #[test]
    fn fresh_theme_seed_only_writes_absent_file_and_preserves_existing_mutable_files() {
        let (base, roots) = temp_root("theme-seed");
        let dir = roots.root().join("mods/optional/kerosene/live/Kerosene");
        let settings = dir.join("settings.ini");
        let theme = dir.join("themes").join(KEROSENE_DEFAULT_THEME_FILE);
        fs::create_dir_all(theme.parent().unwrap()).unwrap();
        fs::write(&theme, b"synthetic theme bytes").unwrap();
        let seed = b"menu_key=F4\nupdate_check=0\n";
        assert!(seed_fresh_kerosene_settings(&settings, seed).unwrap());
        let fresh = fs::read(&settings).unwrap();
        assert_eq!(fresh, b"menu_key=F4\nupdate_check=0\ntheme_file=indica-purple-haze.ini\n");
        assert_eq!(kerosene_theme_file(std::str::from_utf8(&fresh).unwrap()).as_deref(), Some("indica-purple-haze.ini"));

        // Second call and an existing explicit/custom mutable file are never rewritten.
        assert!(!seed_fresh_kerosene_settings(&settings, b"different seed").unwrap());
        assert_eq!(fs::read(&settings).unwrap(), fresh);
        let custom = b"# user modified\r\nmenu_key=F8\r\ntheme_file=indica.ini\r\ncustom=1\r\n";
        fs::write(&settings, custom).unwrap();
        assert!(!seed_fresh_kerosene_settings(&settings, seed).unwrap());
        assert_eq!(fs::read(&settings).unwrap(), custom);
        // Existing Alpha4 generated Kerosene config with the old blank theme selection is also
        // mutable user state and is preserved (not silently rewritten to Purple Haze).
        let existing_alpha4_default = b"# Kerosene settings (written by the menu; safe to edit while the game is closed)\nmenu_key=F4\ntheme_file=\nnew_seen=0.14.0:15f29b09\n";
        fs::write(&settings, existing_alpha4_default).unwrap();
        assert!(!seed_fresh_kerosene_settings(&settings, seed).unwrap());
        assert_eq!(fs::read(&settings).unwrap(), existing_alpha4_default);
        assert_eq!(kerosene_theme_file(std::str::from_utf8(existing_alpha4_default).unwrap()), None);

        // Missing packaged theme asset: fresh seed is still created byte-identical, no dangling selection.
        fs::remove_file(&theme).unwrap();
        fs::remove_file(&settings).unwrap();
        assert!(seed_fresh_kerosene_settings(&settings, seed).unwrap());
        assert_eq!(fs::read(&settings).unwrap(), seed);
        assert_eq!(kerosene_theme_file(std::str::from_utf8(&fs::read(&settings).unwrap()).unwrap()), None);
        // A directory at the mutable path is also left untouched, not replaced.
        fs::remove_file(&settings).unwrap();
        fs::create_dir_all(&settings).unwrap();
        assert!(!seed_fresh_kerosene_settings(&settings, seed).unwrap());
        assert!(settings.is_dir());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn rc1_trainer_fixtures_fresh_and_existing_alpha4_profiles() {
        let _guard = TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_active_trainer(ActiveTrainer::Off);
        let (base, roots) = temp_root("rc1-trainer-profiles");
        let id = format!("{:08X}", crate::title::ID);
        let settings = roots.data_dir().join(&id).join("settings.ini");
        let menu_style = settings.parent().unwrap().join("menu_style.ini");
        fs::create_dir_all(settings.parent().unwrap()).unwrap();
        fs::write(&settings, b"frame_rate = 30\n").unwrap();

        // Fresh/default profile: missing menu_style selects Kerosene with F4 menu key;
        // production gate unavailable leaves active Off (no hidden stock Native fallback).
        assert!(!menu_style.exists());
        let (out, runtime) = apply_startup_settings(&settings).expect("isolated root");
        assert!(matches!(out, GateOutcome::Unavailable { .. }), "{out:?}");
        assert_eq!(runtime.preference, TrainerPreference::Kerosene);
        assert_eq!(runtime.active, ActiveTrainer::Off);
        assert_eq!(active_trainer(), ActiveTrainer::Off);
        assert!(!builtin_trainer_enabled(active_trainer()));
        assert_eq!(menu_key_from_settings_file(&settings), F4_VK);
        assert!(!menu_style.exists(), "startup must not write a fresh menu_style.ini");
        assert_eq!(fs::read(&settings).unwrap(), b"frame_rate = 30\n");

        // Existing Alpha4 profile menu_style values: Kerosene and Off stay Off-active;
        // legacy explicit Native is preserved byte-for-byte and remains active Native.
        for (text, want_pref, want_active) in [
            ("trainer_choice = kerosene\nkerosene_menu_key = F4\n", TrainerPreference::Kerosene, ActiveTrainer::Off),
            ("trainer_choice = off\n", TrainerPreference::Off, ActiveTrainer::Off),
            ("trainer_choice = native\n", TrainerPreference::Native, ActiveTrainer::Native),
            ("trainer_choice = unknown\n", TrainerPreference::Kerosene, ActiveTrainer::Off),
            ("other = 1\n", TrainerPreference::Kerosene, ActiveTrainer::Off),
        ] {
            fs::write(&menu_style, text).unwrap();
            let (out, runtime) = apply_startup_settings(&settings).expect("isolated root");
            assert_eq!(runtime.preference, want_pref, "{text:?}");
            assert_eq!(runtime.active, want_active, "{text:?}");
            assert_eq!(active_trainer(), want_active, "{text:?}");
            assert_eq!(builtin_trainer_enabled(active_trainer()), want_active == ActiveTrainer::Native, "{text:?}");
            assert_eq!(fs::read_to_string(&menu_style).unwrap(), text, "mutable menu_style must stay unchanged");
            if want_pref == TrainerPreference::Off {
                assert!(matches!(out, GateOutcome::NotRequested { preference: TrainerPreference::Off }), "{out:?}");
            } else if want_pref == TrainerPreference::Native {
                assert!(matches!(out, GateOutcome::NotRequested { preference: TrainerPreference::Native }), "{out:?}");
            } else {
                assert!(matches!(out, GateOutcome::Unavailable { .. }), "{out:?}");
            }
        }

        // F4 routing stays Kerosene-only once a verified Kerosene is active; Off never consumes it.
        let f4 = route_trainer_key(ActiveTrainer::Kerosene, F4_VK, F4_VK, false);
        assert_eq!(f4, KeyRoute::KeroseneMenu);
        assert_eq!(route_trainer_key(ActiveTrainer::Off, F4_VK, F4_VK, false), KeyRoute::None);
        assert_eq!(route_trainer_key(ActiveTrainer::Native, F4_VK, F4_VK, false), KeyRoute::None);

        set_active_trainer(ActiveTrainer::Off);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn preference_resolution_off_is_truly_off_and_menu_wiring_applies_runtime() {
        let _guard = TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(parse_trainer_preference(None), TrainerPreference::Kerosene);
        assert_eq!(parse_trainer_preference(Some("native")), TrainerPreference::Native);
        assert_eq!(parse_trainer_preference(Some(" OFF ")), TrainerPreference::Off);
        assert_eq!(parse_trainer_preference(Some("unknown")), TrainerPreference::Kerosene);
        assert_eq!(trainer_preference_from_menu_style("trainer_choice = off\n"), TrainerPreference::Off);
        assert_eq!(trainer_preference_from_menu_style("other = 1\n"), TrainerPreference::Kerosene);

        // Menu boundary updates the actual active trainer without any plugin read/load.
        let off = apply_menu_preference(TrainerPreference::Off);
        assert_eq!(off.active, ActiveTrainer::Off);
        assert_eq!(active_trainer(), ActiveTrainer::Off);
        assert!(!builtin_trainer_enabled(active_trainer()));
        let native = apply_menu_preference(TrainerPreference::Native);
        assert_eq!(native.active, ActiveTrainer::Native);
        assert_eq!(active_trainer(), ActiveTrainer::Native);
        assert!(builtin_trainer_enabled(active_trainer()));
        let kerosene = apply_menu_preference(TrainerPreference::Kerosene);
        assert_eq!(kerosene.active, ActiveTrainer::Off);
        assert!(!kerosene.kerosene_available);
        assert!(kerosene.unavailable_reason.is_some());
        assert_eq!(active_trainer(), ActiveTrainer::Off);

        // Outcome mapping: only a Loaded verified plugin makes Kerosene active.
        let loaded = GateOutcome::Loaded {
            plugin_id: KEROSENE_ID.to_owned(),
            version: KEROSENE_VERSION.to_owned(),
            entry: PathBuf::from("plugin.asi"),
        };
        assert_eq!(runtime_for_outcome(TrainerPreference::Kerosene, &loaded).active, ActiveTrainer::Kerosene);
        let unavailable = GateOutcome::Unavailable { reason: "not verified".to_owned() };
        assert_eq!(runtime_for_outcome(TrainerPreference::Kerosene, &unavailable).active, ActiveTrainer::Off);
        assert_eq!(runtime_for_outcome(TrainerPreference::Off, &unavailable).active, ActiveTrainer::Off);
        let disabled = GateOutcome::Disabled { reason: "DARNER_NO_MODS=1 opt-out".to_owned() };
        assert_eq!(runtime_for_outcome(TrainerPreference::Kerosene, &disabled).active, ActiveTrainer::Off);
        assert_eq!(runtime_for_outcome(TrainerPreference::Off, &disabled).active, ActiveTrainer::Off);
        set_active_trainer(ActiveTrainer::Off);
    }

    #[test]
    fn startup_preference_wiring_resolves_root_and_keeps_kerosene_unavailable() {
        let _guard = TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (base, roots) = temp_root("startup-wire");
        let id = format!("{:08X}", crate::title::ID);
        let settings = roots.data_dir().join(&id).join("settings.ini");
        let benchmark_settings = roots.data_dir().join("benchmark").join(&id).join("settings.ini");
        fs::create_dir_all(settings.parent().unwrap()).unwrap();
        fs::create_dir_all(benchmark_settings.parent().unwrap()).unwrap();
        fs::create_dir_all(roots.config_dir()).unwrap();
        fs::write(settings.parent().unwrap().join("menu_style.ini"), "trainer_choice = off\nkerosene_menu_key = F8\n").unwrap();
        assert_eq!(roots_from_settings(&settings), Some(roots.clone()));
        assert_eq!(roots_from_settings(&benchmark_settings), Some(roots.clone()), "benchmark root must resolve to <root>, not <root>/data");
        assert_eq!(roots_from_settings(&roots.data_dir().join(crate::title::BUILD).join("settings.ini")), None, "64-hex BUILD dir is not the title-ID data folder");
        assert_eq!(trainer_preference_from_settings_file(&settings), TrainerPreference::Off);
        let (startup_out, startup_runtime) = apply_startup_settings(&settings).expect("isolated settings resolve");
        assert!(matches!(startup_out, GateOutcome::NotRequested { preference: TrainerPreference::Off }), "{startup_out:?}");
        assert_eq!(startup_runtime.active, ActiveTrainer::Off);
        // Fixture present under the isolated root must still never load in production.
        let files: &[(&str, &[u8])] = &[("plugin.asi", b"unverified-fixture")];
        let m = synthetic_manifest(KEROSENE_ID, files, "plugin.asi");
        write_package(&roots, &m, files);

        let (off_out, off_runtime) = apply_production_preference(&roots, TrainerPreference::Off);
        assert!(matches!(off_out, GateOutcome::NotRequested { preference: TrainerPreference::Off } | GateOutcome::Disabled { .. }));
        assert_eq!(off_runtime.active, ActiveTrainer::Off);
        assert_eq!(active_trainer(), ActiveTrainer::Off);
        let (kerosene_out, kerosene_runtime) = apply_production_preference(&roots, TrainerPreference::Kerosene);
        assert!(matches!(kerosene_out, GateOutcome::Unavailable { .. } | GateOutcome::Disabled { .. }), "{kerosene_out:?}");
        assert_eq!(kerosene_runtime.active, ActiveTrainer::Off);
        assert!(!kerosene_runtime.kerosene_available && kerosene_runtime.unavailable_reason.is_some());
        assert_eq!(active_trainer(), ActiveTrainer::Off);
        let (native_out, native_runtime) = apply_production_preference(&roots, TrainerPreference::Native);
        assert!(matches!(native_out, GateOutcome::NotRequested { preference: TrainerPreference::Native } | GateOutcome::Disabled { .. }));
        assert_eq!(native_runtime.active, ActiveTrainer::Native);
        set_active_trainer(ActiveTrainer::Native);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn startup_preference_paths_have_zero_store_io_unless_verified() {
        let _guard = TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (base, roots) = temp_root("startup-zero");
        let files: &[(&str, &[u8])] = &[("plugin.asi", b"fixture")];
        let m = synthetic_manifest(KEROSENE_ID, files, "plugin.asi");
        let verified = vec![allowlist_for(&m)];
        let production = production_allowlist();
        let opt = optional_root(&roots);

        // Plant a corrupt/interrupted store; non-access startup paths must not
        // read, recover, clean or mutate it.
        fs::create_dir_all(opt.join(".staging").join("leftover")).unwrap();
        fs::write(opt.join(".staging").join("leftover").join("x"), b"x").unwrap();
        let corrupt_journal = opt.join(".journal");
        let corrupt_bytes = b"plugin = ../evil\nstate = ???\n";
        fs::write(&corrupt_journal, corrupt_bytes).unwrap();
        let run = |pref: TrainerPreference, allow: &[AllowlistEntry], no_mods: bool| {
            let reads = Rc::new(RefCell::new(Vec::new()));
            let calls = Rc::new(RefCell::new(Vec::new()));
            let recoveries = Rc::new(RefCell::new(Vec::new()));
            let mut io = RecordingIo { inner: FsIo, reads: reads.clone() };
            let mut loader = RecordingLoader { calls: calls.clone(), fail: false };
            let mut recovery = RecordingRecovery { calls: recoveries.clone() };
            let (out, runtime) = apply_preference_with(&roots, pref, BUILD, allow, no_mods, &mut io, &mut loader, &mut recovery);
            let state = (out, runtime, reads.borrow().clone(), calls.borrow().clone(), recoveries.borrow().clone());
            state
        };

        // Off / Native / unverified Kerosene / DARNER_NO_MODS: zero reads, zero loader calls, zero recovery calls.
        for (pref, allow, no_mods, expected_active) in [
            (TrainerPreference::Off, &production[..], false, ActiveTrainer::Off),
            (TrainerPreference::Native, &production[..], false, ActiveTrainer::Native),
            (TrainerPreference::Kerosene, &production[..], false, ActiveTrainer::Off),
            (TrainerPreference::Kerosene, &verified[..], true, ActiveTrainer::Off),
        ] {
            let (out, runtime, reads, calls, recoveries) = run(pref, allow, no_mods);
            assert!(reads.is_empty(), "{pref:?}/{no_mods}: unexpected store reads {reads:?}");
            assert!(calls.is_empty(), "{pref:?}/{no_mods}: unexpected loader calls {calls:?}");
            assert!(recoveries.is_empty(), "{pref:?}/{no_mods}: unexpected recovery calls {recoveries:?}");
            assert_eq!(runtime.active, expected_active, "{pref:?}/{no_mods}");
            if pref == TrainerPreference::Kerosene {
                assert!(matches!(out, GateOutcome::Unavailable { .. } | GateOutcome::Disabled { .. }), "{out:?}");
                assert!(!runtime.kerosene_available);
            }
        }
        // Public production startup path with corrupt store: no mutation for Off/Native/unverified Kerosene.
        for (pref, expected) in [(TrainerPreference::Off, ActiveTrainer::Off), (TrainerPreference::Native, ActiveTrainer::Native), (TrainerPreference::Kerosene, ActiveTrainer::Off)] {
            let (out, runtime) = apply_production_preference(&roots, pref);
            assert_eq!(runtime.active, expected);
            if pref == TrainerPreference::Kerosene {
                assert!(matches!(out, GateOutcome::Unavailable { .. } | GateOutcome::Disabled { .. }));
                assert!(!runtime.kerosene_available);
            }
        }
        assert_eq!(fs::read(&corrupt_journal).unwrap(), corrupt_bytes, "corrupt journal was mutated by a zero-access startup path");
        assert!(opt.join(".staging").join("leftover").join("x").is_file(), "staging was cleaned by a zero-access startup path");

        // Control: only a verified gate with no opt-out calls recovery and can read/load.
        fs::remove_file(&corrupt_journal).unwrap();
        fs::remove_dir_all(opt.join(".staging")).unwrap();
        write_package(&roots, &m, files);
        let (out, runtime, reads, calls, recoveries) = run(TrainerPreference::Kerosene, &verified, false);
        assert!(matches!(out, GateOutcome::Loaded { .. }), "{out:?}");
        assert_eq!(runtime.active, ActiveTrainer::Kerosene);
        assert_eq!(recoveries.len(), 1, "verified gate must call recovery once");
        assert!(!reads.is_empty());
        assert_eq!(calls.len(), 1);
        set_active_trainer(ActiveTrainer::Native);
        let _ = fs::remove_dir_all(&base);
    }

    fn assert_managed_shape_rejected(tag: &str, files: &[(&str, &[u8])], entry: &str) {
        let (base, roots) = temp_root(tag);
        let m = synthetic_manifest_v2(KEROSENE_ID, files, entry);
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut loader = RecordingLoader { calls: calls.clone(), fail: false };
        let mut io = FsIo;
        let out = evaluate_and_maybe_load(&roots, TrainerPreference::Kerosene, BUILD, &allow, false, &mut io, &mut loader);
        assert!(
            matches!(&out, GateOutcome::Unavailable { reason } if reason.contains("unsupported managed plugin load shape")),
            "{tag}: {out:?}"
        );
        assert!(calls.borrow().is_empty(), "{tag}: loader was called for rejected shape: {:?}", calls.borrow());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn managed_route_rejects_unsupported_shapes_before_any_loader_call() {
        // Non-host DLL entry alongside a host (entry/host mismatch) would sort
        // before/after the host and could leave a DLL loaded on host failure.
        assert_managed_shape_rejected(
            "shape-dll-with-host",
            &[("AHelper.dll", b"helper"), ("ViceHook.dll", b"host"), ("Kerosene.asi", b"plugin")],
            "AHelper.dll",
        );
        // A non-host DLL entry without a host is not a supported managed shape.
        assert_managed_shape_rejected("shape-single-dll", &[("helper.dll", b"helper")], "helper.dll");
        // No-host multi-ASI chains could partially load if a later ASI fails.
        assert_managed_shape_rejected(
            "shape-no-host-multi-asi",
            &[("A.asi", b"first"), ("B.asi", b"second")],
            "A.asi",
        );
        // Non-library entries (legacy synthetic payloads) are not a loadable
        // managed Kerosene/ViceHook shape.
        assert_managed_shape_rejected("shape-bin-entry", &[("entry.bin", b"entry")], "entry.bin");
        assert_managed_shape_rejected(
            "shape-data-entry-with-host",
            &[("ViceHook.dll", b"host"), ("readme.txt", b"data")],
            "readme.txt",
        );
    }

    #[test]
    fn managed_route_supports_verified_asi_entry_with_host_and_multiple_asis() {
        let (base, roots) = temp_root("managed-asi-entry");
        let files: &[(&str, &[u8])] = &[
            ("ViceHook.dll", b"host-bytes"),
            ("Kerosene.asi", b"entry-plugin-bytes"),
            ("Extra.asi", b"adjacent-plugin-bytes"),
            ("helper.bin", b"data-not-loaded"),
        ];
        let m = synthetic_manifest_v2(KEROSENE_ID, files, "Kerosene.asi");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        assert!(validate_managed_load_shape(&m.entry, &m.files).is_ok());
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut loader = RecordingLoader { calls: calls.clone(), fail: false };
        let mut io = FsIo;
        let out = evaluate_and_maybe_load(&roots, TrainerPreference::Kerosene, BUILD, &allow, false, &mut io, &mut loader);
        assert!(matches!(out, GateOutcome::Loaded { .. }), "{out:?}");
        let dir = plugin_dir(&roots, KEROSENE_ID).unwrap();
        assert_eq!(
            *calls.borrow(),
            vec![dir.join("ViceHook.dll")],
            "host loads first/once and both verified ASIs are delegated, not loaded standalone"
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn managed_route_loads_verified_host_once_and_delegates_adjacent_verified_asi() {
        let (base, roots) = temp_root("managed-host");
        let files: &[(&str, &[u8])] = &[
            ("ViceHook.dll", b"host-bytes"),
            ("Kerosene.asi", b"plugin-bytes"),
            ("helper.bin", b"data-not-a-plugin"),
            ("Kerosene/settings.ini", b"nested-data"),
        ];
        let m = synthetic_manifest_v2(KEROSENE_ID, files, "ViceHook.dll");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        let selected: Vec<String> = managed_loadable_pins(&m.entry, &m.files).into_iter().map(|pin| pin.name.clone()).collect();
        assert!(selected.contains(&"ViceHook.dll".to_owned()));
        assert!(selected.contains(&"Kerosene.asi".to_owned()));
        assert_eq!(selected.len(), 2, "non-loadable assets and nested data stay out of the loader: {selected:?}");

        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut loader = RecordingLoader { calls: calls.clone(), fail: false };
        let mut io = FsIo;
        let out = evaluate_and_maybe_load(&roots, TrainerPreference::Kerosene, BUILD, &allow, false, &mut io, &mut loader);
        assert!(matches!(out, GateOutcome::Loaded { .. }), "{out:?}");
        let dir = plugin_dir(&roots, KEROSENE_ID).unwrap();
        assert_eq!(
            *calls.borrow(),
            vec![dir.join("ViceHook.dll")],
            "host loads once; the verified adjacent ASI is delegated to the host, not loaded standalone"
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn managed_route_host_failure_fails_closed_without_asi_fallback() {
        let (base, roots) = temp_root("managed-host-fail");
        let files: &[(&str, &[u8])] = &[("ViceHook.dll", b"host"), ("Kerosene.asi", b"plugin")];
        let m = synthetic_manifest_v2(KEROSENE_ID, files, "ViceHook.dll");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut loader = RecordingLoader { calls: calls.clone(), fail: true };
        let mut io = FsIo;
        let out = evaluate_and_maybe_load(&roots, TrainerPreference::Kerosene, BUILD, &allow, false, &mut io, &mut loader);
        assert!(
            matches!(&out, GateOutcome::Unavailable { reason } if reason.contains("verified plugin loader rejected entry")),
            "{out:?}"
        );
        let dir = plugin_dir(&roots, KEROSENE_ID).unwrap();
        assert_eq!(
            *calls.borrow(),
            vec![dir.join("ViceHook.dll")],
            "host failure must fail closed with zero standalone ASI loader attempts"
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn startup_settings_route_defaults_to_kerosene_and_preserves_explicit_choices() {
        let _guard = TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_active_trainer(ActiveTrainer::Off);
        let (base, roots) = temp_root("startup-defaults");
        let id = format!("{:08X}", crate::title::ID);
        let settings = roots.data_dir().join(&id).join("settings.ini");
        fs::create_dir_all(settings.parent().unwrap()).unwrap();
        let files: &[(&str, &[u8])] = &[("ViceHook.dll", b"host"), ("Kerosene.asi", b"plugin")];
        let m = synthetic_manifest_v2(KEROSENE_ID, files, "ViceHook.dll");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        let menu_style = settings.parent().unwrap().join("menu_style.ini");

        // Missing/unknown/kerosene preferences keep the Kerosene default; with a
        // verified allowlist the existing gate loads the host once (no duplicate route).
        for content in [None, Some("trainer_choice = unknown\n"), Some("trainer_choice = kerosene\n")] {
            if let Some(content) = content {
                fs::write(&menu_style, content).unwrap();
            } else {
                let _ = fs::remove_file(&menu_style);
            }
            let reads = Rc::new(RefCell::new(Vec::new()));
            let calls = Rc::new(RefCell::new(Vec::new()));
            let recoveries = Rc::new(RefCell::new(Vec::new()));
            let mut io = RecordingIo { inner: FsIo, reads: reads.clone() };
            let mut loader = RecordingLoader { calls: calls.clone(), fail: false };
            let mut recovery = RecordingRecovery { calls: recoveries.clone() };
            let (out, runtime) =
                apply_startup_settings_with(&settings, BUILD, &allow, false, &mut io, &mut loader, &mut recovery).expect("isolated root resolves");
            assert!(matches!(out, GateOutcome::Loaded { .. }), "{content:?}: {out:?}");
            assert_eq!(runtime.active, ActiveTrainer::Kerosene);
            assert_eq!(calls.borrow().len(), 1, "{content:?}: host loads once");
            assert_eq!(recoveries.borrow().len(), 1, "{content:?}: recovery once");
            assert!(!reads.borrow().is_empty(), "{content:?}: verified store reads");
        }

        // Explicit Off and legacy explicit Native stay honored with zero store IO.
        for (content, expected_pref, expected_active) in [
            ("trainer_choice = off\n", TrainerPreference::Off, ActiveTrainer::Off),
            ("trainer_choice = native\n", TrainerPreference::Native, ActiveTrainer::Native),
        ] {
            fs::write(&menu_style, content).unwrap();
            let reads = Rc::new(RefCell::new(Vec::new()));
            let calls = Rc::new(RefCell::new(Vec::new()));
            let recoveries = Rc::new(RefCell::new(Vec::new()));
            let mut io = RecordingIo { inner: FsIo, reads: reads.clone() };
            let mut loader = RecordingLoader { calls: calls.clone(), fail: false };
            let mut recovery = RecordingRecovery { calls: recoveries.clone() };
            let (out, runtime) =
                apply_startup_settings_with(&settings, BUILD, &allow, false, &mut io, &mut loader, &mut recovery).expect("isolated root resolves");
            assert!(matches!(out, GateOutcome::NotRequested { preference } if preference == expected_pref), "{content:?}: {out:?}");
            assert_eq!(runtime.active, expected_active, "{content:?}");
            assert!(reads.borrow().is_empty() && calls.borrow().is_empty() && recoveries.borrow().is_empty(), "{content:?}");
        }

        // Production (unverified allowlist) keeps Kerosene unavailable and active Off,
        // with zero store reads even when a fixture package is present.
        fs::remove_file(&menu_style).unwrap();
        let reads = Rc::new(RefCell::new(Vec::new()));
        let calls = Rc::new(RefCell::new(Vec::new()));
        let recoveries = Rc::new(RefCell::new(Vec::new()));
        let mut io = RecordingIo { inner: FsIo, reads: reads.clone() };
        let mut loader = RecordingLoader { calls: calls.clone(), fail: false };
        let mut recovery = RecordingRecovery { calls: recoveries.clone() };
        let (out, runtime) = apply_startup_settings_with(
            &settings,
            BUILD,
            &production_allowlist(),
            false,
            &mut io,
            &mut loader,
            &mut recovery,
        )
        .expect("isolated root resolves");
        assert!(matches!(out, GateOutcome::Unavailable { .. }), "{out:?}");
        assert_eq!(runtime.preference, TrainerPreference::Kerosene);
        assert_eq!(runtime.active, ActiveTrainer::Off);
        assert!(!runtime.kerosene_available);
        assert!(reads.borrow().is_empty() && calls.borrow().is_empty() && recoveries.borrow().is_empty());

        set_active_trainer(ActiveTrainer::Off);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn startup_settings_route_loads_once_and_panels_never_reload_or_reset_it() {
        let _guard = TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_active_trainer(ActiveTrainer::Native);
        let (base, roots) = temp_root("startup-managed");
        let id = format!("{:08X}", crate::title::ID);
        let settings = roots.data_dir().join(&id).join("settings.ini");
        fs::create_dir_all(settings.parent().unwrap()).unwrap();
        fs::write(settings.parent().unwrap().join("menu_style.ini"), "trainer_choice = kerosene\n").unwrap();
        let files: &[(&str, &[u8])] = &[("ViceHook.dll", b"host"), ("Kerosene.asi", b"plugin"), ("Kerosene/settings.ini", b"data")];
        let m = synthetic_manifest_v2(KEROSENE_ID, files, "ViceHook.dll");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];

        let reads = Rc::new(RefCell::new(Vec::new()));
        let calls = Rc::new(RefCell::new(Vec::new()));
        let recoveries = Rc::new(RefCell::new(Vec::new()));
        let mut io = RecordingIo { inner: FsIo, reads: reads.clone() };
        let mut loader = RecordingLoader { calls: calls.clone(), fail: false };
        let mut recovery = RecordingRecovery { calls: recoveries.clone() };
        let (out, runtime) =
            apply_startup_settings_with(&settings, BUILD, &allow, false, &mut io, &mut loader, &mut recovery).expect("isolated root resolves");
        assert!(matches!(out, GateOutcome::Loaded { .. }), "{out:?}");
        assert_eq!(runtime.active, ActiveTrainer::Kerosene);
        assert_eq!(active_trainer(), ActiveTrainer::Kerosene);
        let host = plugin_dir(&roots, KEROSENE_ID).unwrap().join("ViceHook.dll");
        assert_eq!(*calls.borrow(), vec![host.clone()], "startup route loads host once and delegates ASI");
        assert_eq!(recoveries.borrow().len(), 1);
        assert!(reads.borrow().iter().all(|p| p.starts_with(optional_root(&roots))));
        let reads_after_startup = reads.borrow().len();
        let store_after_startup = snapshot_tree(&optional_root(&roots));

        // The late panel preference path only reads menu_style.ini: it must not
        // call the gate/recovery/loader again, read the optional store, or reset
        // the startup-loaded active trainer.
        apply_panel_preferences(&settings);
        assert_eq!(*calls.borrow(), vec![host]);
        assert_eq!(reads.borrow().len(), reads_after_startup, "panel path performed plugin-store reads");
        assert_eq!(recoveries.borrow().len(), 1, "panel path ran store recovery again");
        assert_eq!(snapshot_tree(&optional_root(&roots)), store_after_startup, "panel path mutated the store");
        assert_eq!(active_trainer(), ActiveTrainer::Kerosene);

        // Explicit DARNER_NO_MODS opt-out wins before any optional-store read,
        // recovery call or loader call, even with a verified allowlist/package.
        let no_reads = Rc::new(RefCell::new(Vec::new()));
        let no_calls = Rc::new(RefCell::new(Vec::new()));
        let no_recoveries = Rc::new(RefCell::new(Vec::new()));
        let mut io = RecordingIo { inner: FsIo, reads: no_reads.clone() };
        let mut loader = RecordingLoader { calls: no_calls.clone(), fail: false };
        let mut recovery = RecordingRecovery { calls: no_recoveries.clone() };
        let (out, runtime) =
            apply_startup_settings_with(&settings, BUILD, &allow, true, &mut io, &mut loader, &mut recovery).expect("isolated root resolves");
        assert!(matches!(out, GateOutcome::Disabled { .. }), "{out:?}");
        assert_eq!(runtime.active, ActiveTrainer::Off);
        assert!(no_reads.borrow().is_empty() && no_calls.borrow().is_empty() && no_recoveries.borrow().is_empty());

        set_active_trainer(ActiveTrainer::Native);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn entry_swap_after_verification_is_rejected_before_load() {
        let (base, roots) = temp_root("swap");
        let files: &[(&str, &[u8])] = &[("helper.dll", b"helper"), ("plugin.asi", b"entry")];
        let m = synthetic_manifest(KEROSENE_ID, files, "plugin.asi");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        let entry = plugin_dir(&roots, KEROSENE_ID).unwrap().join("plugin.asi");
        let reads = Rc::new(RefCell::new(0usize));
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut io = SwapIo { inner: FsIo, target: entry, reads: reads.clone() };
        let mut loader = RecordingLoader { calls: calls.clone(), fail: false };
        let out = evaluate_and_maybe_load(&roots, TrainerPreference::Kerosene, BUILD, &allow, false, &mut io, &mut loader);
        assert!(matches!(&out, GateOutcome::Unavailable { reason } if reason.contains("changed before load")), "{out:?}");
        assert!(calls.borrow().is_empty(), "loader called after swap: {:?}", calls.borrow());
        assert_eq!(*reads.borrow(), 2, "entry must be re-read immediately before load");
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn verified_package_routes_through_handle_locked_fake_loader_and_verifies_identity() {
        let (base, roots) = temp_root("hardened-load");
        let files: &[(&str, &[u8])] = &[("helper.dll", b"helper-bytes"), ("plugin.asi", b"plugin-entry-bytes")];
        let m = synthetic_manifest(KEROSENE_ID, files, "plugin.asi");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        let entry = plugin_dir(&roots, KEROSENE_ID).unwrap().join("plugin.asi");
        let calls = Rc::new(RefCell::new(Vec::new()));
        let probes = Rc::new(RefCell::new(None));
        let unloads = Rc::new(RefCell::new(0));
        let mut loader = HardenedFakeLoader {
            backend: HardenedFakeBackend {
                reported_path: entry.clone(),
                calls: calls.clone(),
                probes: probes.clone(),
                unloads: unloads.clone(),
            },
        };
        let mut io = FsIo;
        let out = evaluate_and_maybe_load(&roots, TrainerPreference::Kerosene, BUILD, &allow, false, &mut io, &mut loader);
        assert!(matches!(out, GateOutcome::Loaded { .. }), "{out:?}");
        let calls = calls.borrow();
        assert_eq!(calls.len(), 1, "fake loader must be called once after verification");
        let (canonical, size, digest) = &calls[0];
        assert_eq!(*canonical, fs::canonicalize(&entry).unwrap());
        assert_eq!(*size, files[1].1.len() as u64);
        assert_eq!(digest, &sha256_hex(files[1].1));
        let probe = probes.borrow().clone().expect("fake loader called");
        assert!(probe.read_allowed, "loader-compatible read while locked");
        assert!(probe.write_denied, "write must be denied while locked");
        assert!(probe.delete_denied, "delete must be denied while locked");
        assert!(probe.rename_denied, "rename must be denied while locked");
        assert_eq!(*unloads.borrow(), 0);
        assert_eq!(fs::read(&entry).unwrap(), files[1].1);
        fs::OpenOptions::new().write(true).open(&entry).expect("handle closed after success");
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn hardened_fake_loader_identity_mismatch_refuses_and_unloads() {
        let (base, roots) = temp_root("hardened-identity");
        let files: &[(&str, &[u8])] = &[("helper.dll", b"helper-bytes"), ("plugin.asi", b"plugin-entry-bytes")];
        let m = synthetic_manifest(KEROSENE_ID, files, "plugin.asi");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        let dir = plugin_dir(&roots, KEROSENE_ID).unwrap();
        let entry = dir.join("plugin.asi");
        // Fake loader reports a different loaded module path than the verified entry.
        let calls = Rc::new(RefCell::new(Vec::new()));
        let probes = Rc::new(RefCell::new(None));
        let unloads = Rc::new(RefCell::new(0));
        let mut loader = HardenedFakeLoader {
            backend: HardenedFakeBackend {
                reported_path: dir.join("helper.dll"),
                calls: calls.clone(),
                probes: probes.clone(),
                unloads: unloads.clone(),
            },
        };
        let mut io = FsIo;
        let out = evaluate_and_maybe_load(&roots, TrainerPreference::Kerosene, BUILD, &allow, false, &mut io, &mut loader);
        match out {
            GateOutcome::Unavailable { reason } => {
                assert!(reason.contains("loaded module path does not match"), "{reason}");
            }
            other => panic!("identity mismatch must fail closed: {other:?}"),
        }
        assert_eq!(calls.borrow().len(), 1);
        assert_eq!(*unloads.borrow(), 1, "mismatched loaded module must be unloaded");
        assert_eq!(fs::read(&entry).unwrap(), files[1].1);
        assert_eq!(fs::read(dir.join("helper.dll")).unwrap(), files[0].1);
        fs::OpenOptions::new().write(true).open(&entry).expect("handle closed after refusal");
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn hardened_fake_loader_not_called_on_gate_refusals_and_store_unchanged() {
        let (base, roots) = temp_root("hardened-refuse");
        let files: &[(&str, &[u8])] = &[("plugin.asi", b"plugin-entry-bytes")];
        let m = synthetic_manifest(KEROSENE_ID, files, "plugin.asi");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        let entry = plugin_dir(&roots, KEROSENE_ID).unwrap().join("plugin.asi");
        let before = snapshot_tree(&optional_root(&roots));
        let calls = Rc::new(RefCell::new(Vec::new()));
        let probes = Rc::new(RefCell::new(None));
        let unloads = Rc::new(RefCell::new(0));
        let mut loader = HardenedFakeLoader {
            backend: HardenedFakeBackend {
                reported_path: entry.clone(),
                calls: calls.clone(),
                probes: probes.clone(),
                unloads: unloads.clone(),
            },
        };
        let mut io = FsIo;
        // Unverified production allowlist: refused before any loader/verification call.
        let out = evaluate_and_maybe_load(&roots, TrainerPreference::Kerosene, BUILD, &production_allowlist(), false, &mut io, &mut loader);
        assert!(matches!(out, GateOutcome::Unavailable { .. }), "{out:?}");
        // DARNER_NO_MODS opt-out with a verified allowlist: refused with zero calls.
        let out = evaluate_and_maybe_load(&roots, TrainerPreference::Kerosene, BUILD, &allow, true, &mut io, &mut loader);
        assert!(matches!(out, GateOutcome::Disabled { .. }), "{out:?}");
        // Wrong guest build: refused with zero calls.
        let out = evaluate_and_maybe_load(&roots, TrainerPreference::Kerosene, "0000000000000000", &allow, false, &mut io, &mut loader);
        assert!(matches!(out, GateOutcome::Unavailable { .. }), "{out:?}");
        assert!(calls.borrow().is_empty(), "gate refusal must not call fake loader");
        assert!(probes.borrow().is_none());
        assert_eq!(*unloads.borrow(), 0);
        assert_eq!(snapshot_tree(&optional_root(&roots)), before, "gate refusal must not write the store");
        assert_eq!(fs::read(&entry).unwrap(), files[0].1);
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    fn try_junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .is_ok_and(|out| out.status.success())
    }

    #[test]
    #[cfg(windows)]
    fn junction_in_optional_store_is_rejected_before_reads_or_load() {
        let (base, roots) = temp_root("junction");
        let files: &[(&str, &[u8])] = &[("plugin.asi", b"entry")];
        let m = synthetic_manifest(KEROSENE_ID, files, "plugin.asi");
        let outside = base.join("outside-package");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join(MANIFEST_FILE), render_manifest(&m).unwrap()).unwrap();
        fs::write(outside.join("plugin.asi"), b"entry").unwrap();
        let opt = optional_root(&roots);
        fs::create_dir_all(&opt).unwrap();
        let link = opt.join(KEROSENE_ID);
        if !try_junction(&link, &outside) {
            let _ = fs::remove_dir_all(&base);
            panic!("could not create test junction (mklink /J failed)");
        }
        let allow = vec![allowlist_for(&m)];
        let (out, reads, calls) = run_gate(&roots, TrainerPreference::Kerosene, BUILD, &allow, false);
        assert!(matches!(out, GateOutcome::Unavailable { .. }), "junction store accepted: {out:?}");
        assert!(reads.is_empty(), "reads followed junction: {reads:?}");
        assert!(calls.is_empty(), "loader called through junction: {calls:?}");
        assert!(matches!(plugin_recovery::health(&roots), plugin_recovery::StoreHealth::Corrupt(_)));
        assert!(recover_optional_store(&roots).is_err());
        let _ = fs::remove_dir(&link);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn menu_and_gate_honor_no_mods_with_verified_allowlist() {
        let _guard = TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let files: &[(&str, &[u8])] = &[("plugin.asi", b"fixture")];
        let m = synthetic_manifest(KEROSENE_ID, files, "plugin.asi");
        let allow = vec![allowlist_for(&m)];
        let opt_out_gate = production_gate_with_opt_out(KEROSENE_ID, BUILD, &allow, true);
        assert!(matches!(opt_out_gate, KeroseneGate::Unavailable { .. }));
        assert!(!opt_out_gate.available());
        assert!(opt_out_gate.reason().is_some_and(|r| r.contains("DARNER_NO_MODS=1 opt-out")));
        let verified_gate = production_gate_with_opt_out(KEROSENE_ID, BUILD, &allow, false);
        assert!(verified_gate.available());

        let verified = KeroseneGate::Verified { plugin_id: KEROSENE_ID.to_owned(), version: KEROSENE_VERSION.to_owned() };
        let kerosene_opt_out = menu_runtime_for(TrainerPreference::Kerosene, true, &verified);
        assert_eq!(kerosene_opt_out.active, ActiveTrainer::Off);
        assert!(!kerosene_opt_out.kerosene_available);
        assert!(kerosene_opt_out.unavailable_reason.as_deref().is_some_and(|r| r.contains("DARNER_NO_MODS=1 opt-out")));
        assert_eq!(menu_runtime_for(TrainerPreference::Off, true, &verified).active, ActiveTrainer::Off);
        assert_eq!(menu_runtime_for(TrainerPreference::Native, true, &verified).active, ActiveTrainer::Native);
        assert!(!menu_runtime_for(TrainerPreference::Off, true, &verified).kerosene_available);
        // Future verified menu selection without opt-out stays fail-closed (Off) until startup load.
        let verified_menu = menu_runtime_for(TrainerPreference::Kerosene, false, &verified);
        assert_eq!(verified_menu.active, ActiveTrainer::Off);
        assert!(!verified_menu.kerosene_available);
        assert!(verified_menu.unavailable_reason.as_deref().is_some_and(|r| r.contains("restart required")));
        // Status gate under opt-out is Unavailable, so status_with_gate reports unavailable.
        assert!(!opt_out_gate.available());
    }

    #[test]
    fn manifest_matches_allowlist_exact_pins_and_build_proof() {
        let files: &[(&str, &[u8])] = &[("a.dll", b"a"), ("b.asi", b"b")];
        let m = synthetic_manifest(KEROSENE_ID, files, "b.asi");
        let mut entry = allowlist_for(&m);
        assert!(manifest_matches_allowlist(&m, &entry).is_ok());
        entry.proof = sha256_hex(b"other-proof");
        assert!(manifest_matches_allowlist(&m, &entry).is_err());
        let mut bad = m.clone();
        bad.proof = sha256_hex(b"other-proof");
        assert!(manifest_matches_allowlist(&bad, &allowlist_for(&m)).is_err());
        let mut unverified = allowlist_for(&m);
        unverified.verified = false;
        assert!(manifest_matches_allowlist(&m, &unverified).is_err());
        let mut wrong_entry = m.clone();
        wrong_entry.entry = "a.dll".to_owned();
        assert!(manifest_matches_allowlist(&wrong_entry, &allowlist_for(&m)).is_err());
    }

    // ---- Gated installer tests (synthetic manifests/files/temp roots only) ----

    /// Installs share one store-wide install lock in production; serialize the
    /// installer tests so the concurrency-rejection test cannot interfere with
    /// another installer test under default parallel test execution.
    static INSTALL_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn install_test_serial() -> std::sync::MutexGuard<'static, ()> {
        INSTALL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn owned_files(files: &[(&str, &[u8])]) -> BTreeMap<String, Vec<u8>> {
        files.iter().map(|(name, bytes)| ((*name).to_owned(), (*bytes).to_vec())).collect()
    }

    fn write_source_dir(base: &Path, name: &str, files: &[(&str, &[u8])]) -> PathBuf {
        let root = base.join(name);
        fs::create_dir_all(&root).unwrap();
        for (file, bytes) in files {
            let path = root.join(file);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(path, bytes).unwrap();
        }
        root
    }

    fn snapshot_tree(path: &Path) -> BTreeMap<String, Vec<u8>> {
        fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
            let mut entries: Vec<_> = fs::read_dir(dir).unwrap().flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
                let p = entry.path();
                let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
                if entry.file_type().unwrap().is_dir() {
                    out.insert(format!("{rel}/"), Vec::new());
                    walk(base, &p, out);
                } else {
                    out.insert(rel, fs::read(&p).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        if path.exists() {
            walk(path, path, &mut out);
        }
        out
    }

    fn assert_clean_published(roots: &Roots, published: &Path, files: &[(&str, &[u8])]) {
        assert_eq!(published, plugin_dir(roots, KEROSENE_ID).unwrap());
        assert_eq!(plugin_recovery::health(roots), plugin_recovery::StoreHealth::Clean);
        let opt = optional_root(roots);
        assert!(!opt.join(".journal").exists(), "journal left behind");
        assert!(!opt.join(".journal.tmp").exists(), "journal tmp left behind");
        assert!(!opt.join(".staging").exists(), "staging left behind");
        assert!(!opt.join(".backup").exists(), "backup left behind");
        assert!(published.join(MANIFEST_FILE).is_file());
        for (name, bytes) in files {
            assert_eq!(fs::read(published.join(name)).unwrap(), *bytes, "published bytes for {name}");
        }
    }

    fn synthetic_non_executable_files(tag: &str) -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("entry.bin", format!("synthetic entry bytes {tag}").into_bytes()),
            ("helper.bin", format!("synthetic helper bytes {tag}").into_bytes()),
        ]
    }

    #[test]
    fn install_production_gate_and_missing_or_unverified_allowlist_refuse_with_zero_writes() {
        let _serial = install_test_serial();
        let (base, roots) = temp_root("install-prod");
        let outside = base.join("outside-sentinel.txt");
        fs::write(&outside, b"do-not-touch").unwrap();
        let files: &[(&str, &[u8])] = &[("entry.bin", b"synthetic entry"), ("helper.bin", b"synthetic helper")];
        let m = synthetic_manifest(KEROSENE_ID, files, "entry.bin");
        let src_dir = write_source_dir(&base, "source", files);
        let source = PackageSource::Directory { manifest: &m, root: &src_dir };
        // Production allowlist is unverified: both source kinds fail at the gate,
        // without creating the store or touching the source/outside files.
        let err = install_production_package(&roots, &source).unwrap_err();
        assert!(err.contains("not live-verified"), "{err}");
        let map = owned_files(files);
        let mem_source = PackageSource::Files { manifest: &m, files: &map };
        let err = install_production_package(&roots, &mem_source).unwrap_err();
        assert!(err.contains("not live-verified"), "{err}");
        assert!(!optional_root(&roots).exists(), "production refusal wrote store");
        assert_eq!(fs::read(&outside).unwrap(), b"do-not-touch");
        // DARNER_NO_MODS is honored before the unverified production gate.
        let err = install_production_package_with_env(&roots, &mem_source, |k| (k == "DARNER_NO_MODS").then(|| "1".to_owned())).unwrap_err();
        assert!(err.contains("DARNER_NO_MODS"), "{err}");
        assert!(!optional_root(&roots).exists());
        // Production allowlist/gate state is never marked verified by an install attempt.
        let prod = production_allowlist();
        assert_eq!(prod.len(), 1);
        assert!(!prod[0].verified);
        assert!(!production_kerosene_gate().available());
        assert!(matches!(evaluate_production(&roots, TrainerPreference::Kerosene), GateOutcome::Unavailable { .. }));

        // Testable context: empty allowlist (absent) refuses even for a verified explicit entry.
        let entry = allowlist_for(&m);
        let empty: [AllowlistEntry; 0] = [];
        let ctx_empty = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &empty, no_mods: false };
        let err = install_verified_package(&ctx_empty, &entry, &source).unwrap_err();
        assert!(err.contains("not in the allowlist"), "{err}");
        // Unverified production allowlist entry refuses.
        let ctx_unverified = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &prod, no_mods: false };
        let err = install_verified_package(&ctx_unverified, &prod[0], &source).unwrap_err();
        assert!(err.contains("not verified"), "{err}");
        // Build mismatch refuses at the gate before consulting source.
        let verified = vec![entry.clone()];
        let ctx_build = InstallerContext { roots: &roots, current_build: "0000000000000000", allowlist: &verified, no_mods: false };
        let err = install_verified_package(&ctx_build, &entry, &source).unwrap_err();
        assert!(err.contains("guest build mismatch"), "{err}");
        // Explicit verified entry not matching the allowlist slice refuses.
        let mut other = entry.clone();
        other.version = "9.9.9".to_owned();
        let ctx_match = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &verified, no_mods: false };
        let err = install_verified_package(&ctx_match, &other, &source).unwrap_err();
        assert!(err.contains("does not match the installer allowlist"), "{err}");
        assert!(!optional_root(&roots).exists(), "refusals wrote store");
        assert_eq!(fs::read(&outside).unwrap(), b"do-not-touch");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn install_refuses_darner_no_mods_and_unverified_entries_even_with_verified_allowlist() {
        let _serial = install_test_serial();
        let (base, roots) = temp_root("install-nomods");
        let files: &[(&str, &[u8])] = &[("entry.bin", b"entry"), ("helper.bin", b"helper")];
        let m = synthetic_manifest(KEROSENE_ID, files, "entry.bin");
        let map = owned_files(files);
        let source = PackageSource::Files { manifest: &m, files: &map };
        let entry = allowlist_for(&m);
        let allow = vec![entry.clone()];
        let ctx = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow, no_mods: true };
        let err = install_verified_package(&ctx, &entry, &source).unwrap_err();
        assert!(err.contains("DARNER_NO_MODS=1 opt-out"), "{err}");
        assert!(!optional_root(&roots).exists());
        // An explicit entry whose verified bit is false refuses, even if listed.
        let mut unverified = entry.clone();
        unverified.verified = false;
        let allow_unverified = vec![unverified.clone()];
        let ctx2 = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow_unverified, no_mods: false };
        let err = install_verified_package(&ctx2, &unverified, &source).unwrap_err();
        assert!(err.contains("not verified"), "{err}");
        assert!(!optional_root(&roots).exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn install_refuses_invalid_manifest_pins_and_source_errors_before_any_writes() {
        let _serial = install_test_serial();
        let files: &[(&str, &[u8])] = &[("entry.bin", b"synthetic entry"), ("helper.bin", b"synthetic helper")];
        let good = synthetic_manifest(KEROSENE_ID, files, "entry.bin");
        let entry = allowlist_for(&good);
        let allow = vec![entry.clone()];
        let map = owned_files(files);
        let outside_sentinel = b"outside-untouched";

        let cases: Vec<(&str, PluginManifest, BTreeMap<String, Vec<u8>>, Option<Vec<(&str, &[u8])>>, Option<String>)> = {
            let mut list: Vec<(&str, PluginManifest, BTreeMap<String, Vec<u8>>, Option<Vec<(&str, &[u8])>>, Option<String>)> = Vec::new();
            let mut bad = good.clone();
            bad.format = "indica-optional-plugin-v0".into();
            list.push(("wrong format", bad, map.clone(), None, None));
            let mut bad = good.clone();
            bad.proof = "not-a-digest".into();
            list.push(("invalid proof digest", bad, map.clone(), None, None));
            let mut bad = good.clone();
            bad.proof = sha256_hex(b"different-proof");
            list.push(("proof mismatch", bad, map.clone(), None, None));
            let mut bad = good.clone();
            bad.guest_build = "deadbeefdeadbeef".into();
            list.push(("guest build mismatch", bad, map.clone(), None, None));
            let mut bad = good.clone();
            bad.files[0].name = "../escape.bin".into();
            bad.entry = "../escape.bin".into();
            list.push(("unsafe filename", bad, map.clone(), None, None));
            let mut bad = good.clone();
            bad.files[1].name = "Entry.bin".into();
            bad.files.push(PluginFilePin { name: "entry.bin".into(), size: 1, sha256: sha256_hex(b"x") });
            list.push(("case-alias duplicate pins", bad, map.clone(), None, None));
            let mut bad = good.clone();
            bad.entry = "missing.bin".into();
            list.push(("entry not pinned", bad, map.clone(), None, None));
            let mut bad = good.clone();
            bad.files[0].size = 999;
            list.push(("manifest pin size mismatch", bad, map.clone(), None, None));
            let mut bad_map = map.clone();
            bad_map.insert("entry.bin".into(), b"short".to_vec());
            list.push(("source size mismatch", good.clone(), bad_map, None, None));
            let mut bad_map = map.clone();
            bad_map.insert("entry.bin".into(), b"synthetic entrX".to_vec()); // same length as "synthetic entry"
            list.push(("source hash mismatch", good.clone(), bad_map, None, None));
            let mut extra_map = map.clone();
            extra_map.insert("extra.bin".into(), b"x".to_vec());
            list.push(("extra in-memory file", good.clone(), extra_map, None, None));
            list.push(("missing source directory", good.clone(), map.clone(), None, Some("missing-dir".into())));
            list
        };

        for (index, (name, manifest, mem, dir_files, dir_name)) in cases.into_iter().enumerate() {
            let (base, roots) = temp_root(&format!("install-invalid-{index}"));
            let outside = base.join("outside.txt");
            fs::write(&outside, outside_sentinel).unwrap();
            let allow_local = vec![entry.clone()];
            let ctx = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow_local, no_mods: false };
            let err = if let Some(dir) = dir_name {
                let source = PackageSource::Directory { manifest: &manifest, root: &base.join(dir) };
                install_verified_package(&ctx, &entry, &source).unwrap_err()
            } else if let Some(df) = dir_files {
                let root = write_source_dir(&base, "source", &df);
                let source = PackageSource::Directory { manifest: &manifest, root: &root };
                install_verified_package(&ctx, &entry, &source).unwrap_err()
            } else {
                let source = PackageSource::Files { manifest: &manifest, files: &mem };
                install_verified_package(&ctx, &entry, &source).unwrap_err()
            };
            assert!(!err.is_empty(), "empty error for {name}");
            assert!(!optional_root(&roots).exists(), "case {name} wrote store; err={err}");
            assert_eq!(fs::read(&outside).unwrap(), outside_sentinel, "case {name} touched outside");
            let _ = fs::remove_dir_all(&base);
        }

        // Directory source errors: missing pinned file, extra file, case alias, bad manifest.txt, mismatched manifest.txt copy.
        for (index, kind) in ["missing", "extra", "alias", "bad-manifest-copy", "mismatch-manifest-copy"].into_iter().enumerate() {
            let (base, roots) = temp_root(&format!("install-dir-invalid-{index}"));
            let root = write_source_dir(&base, "source", files);
            let mut manifest = good.clone();
            match kind {
                "missing" => {
                    fs::remove_file(root.join("helper.bin")).unwrap();
                }
                "extra" => {
                    fs::write(root.join("extra.bin"), b"extra").unwrap();
                }
                "alias" => {
                    fs::remove_file(root.join("entry.bin")).unwrap();
                    fs::write(root.join("Entry.bin"), b"synthetic entry").unwrap();
                }
                "bad-manifest-copy" => {
                    fs::write(root.join(MANIFEST_FILE), b"format = broken\n").unwrap();
                }
                "mismatch-manifest-copy" => {
                    let mut other = manifest.clone();
                    other.proof = sha256_hex(b"other-proof");
                    fs::write(root.join(MANIFEST_FILE), render_manifest(&other).unwrap()).unwrap();
                }
                _ => unreachable!(),
            }
            // For alias case on Windows, pin name entry.bin resolves case-insensitively;
            // the strict directory listing must still reject the case mismatch.
            let allow_local = vec![entry.clone()];
            let ctx = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow_local, no_mods: false };
            let source = PackageSource::Directory { manifest: &manifest, root: &root };
            let err = install_verified_package(&ctx, &entry, &source).unwrap_err();
            assert!(!err.is_empty(), "{kind}");
            assert!(!optional_root(&roots).exists(), "directory case {kind} wrote store; err={err}");
            manifest.version = KEROSENE_VERSION.to_owned();
            let _ = fs::remove_dir_all(&base);
        }

        // Oversized pinned file: pin and source within per-file cap? source bigger than pin refuses before publish.
        {
            let (base, roots) = temp_root("install-oversize");
            let root = write_source_dir(&base, "source", &[("entry.bin", b"12345")]);
            let m = synthetic_manifest(KEROSENE_ID, &[("entry.bin", b"1234")], "entry.bin");
            let e = allowlist_for(&m);
            let allow_local = vec![e.clone()];
            let ctx = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow_local, no_mods: false };
            let source = PackageSource::Directory { manifest: &m, root: &root };
            let err = install_verified_package(&ctx, &e, &source).unwrap_err();
            assert!(err.contains("size mismatch"), "{err}");
            assert!(!optional_root(&roots).exists());
            let _ = fs::remove_dir_all(&base);
        }

        // Reparse source directory (junction) is refused before any read/writes.
        #[cfg(windows)]
        {
            let (base, roots) = temp_root("install-junction-source");
            let outside = write_source_dir(&base, "outside-source", files);
            let link = base.join("source-link");
            if !try_junction(&link, &outside) {
                let _ = fs::remove_dir_all(&base);
                panic!("could not create test junction (mklink /J failed)");
            }
            let allow_local = vec![entry.clone()];
            let ctx = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow_local, no_mods: false };
            let source = PackageSource::Directory { manifest: &good, root: &link };
            let err = install_verified_package(&ctx, &entry, &source).unwrap_err();
            assert!(err.contains("unsafe package source directory") || err.contains("reparse"), "{err}");
            assert!(!optional_root(&roots).exists());
            assert_eq!(fs::read(outside.join("entry.bin")).unwrap(), b"synthetic entry");
            let _ = fs::remove_dir(&link);
            let _ = fs::remove_dir_all(&base);
        }
    }

    #[test]
    fn install_verified_synthetic_packages_publish_upgrade_and_keep_recovery_sound() {
        let _serial = install_test_serial();
        let (base, roots) = temp_root("install-ok");
        let outside = base.join("outside.txt");
        fs::write(&outside, b"outside-sentinel").unwrap();
        let file_slices: &[(&str, &[u8])] = &[("plugin.asi", b"synthetic entry bytes v1"), ("helper.bin", b"synthetic helper bytes v1")];
        let map = owned_files(file_slices);
        let m1 = synthetic_manifest(KEROSENE_ID, file_slices, "plugin.asi");
        let entry1 = allowlist_for(&m1);
        let allow1 = vec![entry1.clone()];
        let ctx1 = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow1, no_mods: false };
        let source1 = PackageSource::Files { manifest: &m1, files: &map };
        let published = install_verified_package(&ctx1, &entry1, &source1).unwrap();
        assert_clean_published(&roots, &published, &file_slices);
        // Existing gate can read the published install (synthetic RecordingLoader only; no real loader).
        let reads = Rc::new(RefCell::new(Vec::new()));
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut io = RecordingIo { inner: FsIo, reads: reads.clone() };
        let mut loader = RecordingLoader { calls: calls.clone(), fail: false };
        let outcome = evaluate_and_maybe_load(&roots, TrainerPreference::Kerosene, BUILD, &allow1, false, &mut io, &mut loader);
        assert!(matches!(outcome, GateOutcome::Loaded { .. }), "{outcome:?}");
        assert_eq!(calls.borrow().len(), 1, "only the synthetic recording loader was invoked");
        assert_eq!(calls.borrow()[0], plugin_dir(&roots, KEROSENE_ID).unwrap().join("plugin.asi"));
        assert_eq!(fs::read(&outside).unwrap(), b"outside-sentinel");

        // Upgrade to v2 from a bounded source directory with a matching manifest.txt copy.
        let v2_entry = b"synthetic entry bytes v2";
        let v2_helper = b"synthetic helper bytes v2";
        let v2_files: &[(&str, &[u8])] = &[("entry.bin", v2_entry), ("helper.bin", v2_helper)];
        let mut m2 = synthetic_manifest(KEROSENE_ID, v2_files, "entry.bin");
        m2.version = "1.1.0".to_owned();
        let entry2 = allowlist_for(&m2);
        let allow2 = vec![entry2.clone()];
        let src_root = write_source_dir(&base, "source-v2", v2_files);
        fs::write(src_root.join(MANIFEST_FILE), render_manifest(&m2).unwrap()).unwrap();
        let before_source = snapshot_tree(&src_root);
        let ctx2 = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow2, no_mods: false };
        let source2 = PackageSource::Directory { manifest: &m2, root: &src_root };
        let published = install_verified_package(&ctx2, &entry2, &source2).unwrap();
        assert_clean_published(&roots, &published, v2_files);
        assert_eq!(snapshot_tree(&src_root), before_source, "source directory was modified");
        assert_eq!(fs::read(&outside).unwrap(), b"outside-sentinel");
        // Default store health/recovery sees a clean published install.
        assert_eq!(plugin_recovery::health(&roots), plugin_recovery::StoreHealth::Clean);
        assert!(recover_optional_store(&roots).unwrap().contains("clean"));
        // Production allowlist/gate remain unverified/unavailable after synthetic installs.
        assert!(!production_allowlist()[0].verified);
        assert!(!production_kerosene_gate().available());
        assert!(matches!(evaluate_production(&roots, TrainerPreference::Kerosene), GateOutcome::Unavailable { .. }));
        // Even with a valid installed package, production install still fails closed.
        let mem2 = owned_files(v2_files);
        let prod_source = PackageSource::Files { manifest: &m2, files: &mem2 };
        let err = install_production_package(&roots, &prod_source).unwrap_err();
        assert!(err.contains("not live-verified"), "{err}");
        assert_eq!(plugin_recovery::health(&roots), plugin_recovery::StoreHealth::Clean);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn install_refusals_leave_existing_published_store_untouched() {
        let _serial = install_test_serial();
        let (base, roots) = temp_root("install-untouched");
        let pairs1 = synthetic_non_executable_files("v1");
        let slices1: Vec<(&str, &[u8])> = pairs1.iter().map(|(n, b)| (*n, b.as_slice())).collect();
        let map1 = owned_files(&slices1);
        let m1 = synthetic_manifest(KEROSENE_ID, &slices1, "entry.bin");
        let entry1 = allowlist_for(&m1);
        let allow1 = vec![entry1.clone()];
        let ctx1 = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow1, no_mods: false };
        let source1 = PackageSource::Files { manifest: &m1, files: &map1 };
        let published = install_verified_package(&ctx1, &entry1, &source1).unwrap();
        let before = snapshot_tree(&optional_root(&roots));
        assert!(!before.is_empty() && published.is_dir());

        let v2_files: &[(&str, &[u8])] = &[("entry.bin", b"synthetic entry bytes v2"), ("helper.bin", b"synthetic helper bytes v2")];
        let mut m2 = synthetic_manifest(KEROSENE_ID, v2_files, "entry.bin");
        m2.version = "1.1.0".to_owned();
        let entry2 = allowlist_for(&m2);
        let map2 = owned_files(v2_files);

        // Valid v2 manifest but caller passes v1 allowlist entry: not allowlisted exact.
        {
            let ctx = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow1, no_mods: false };
            let source = PackageSource::Files { manifest: &m2, files: &map2 };
            assert!(install_verified_package(&ctx, &entry1, &source).is_err());
        }
        // Valid v2 allowlist/manifest but wrong guest build context.
        {
            let allow2 = vec![entry2.clone()];
            let ctx = InstallerContext { roots: &roots, current_build: "0000000000000000", allowlist: &allow2, no_mods: false };
            let source = PackageSource::Files { manifest: &m2, files: &map2 };
            assert!(install_verified_package(&ctx, &entry2, &source).is_err());
        }
        // Valid v2 allowlist/manifest but tampered in-memory bytes (hash mismatch) or size mismatch.
        {
            let allow2 = vec![entry2.clone()];
            let ctx = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow2, no_mods: false };
            let mut bad = map2.clone();
            bad.insert("entry.bin".into(), b"synthetic entry bytes XX".to_vec());
            let source = PackageSource::Files { manifest: &m2, files: &bad };
            assert!(install_verified_package(&ctx, &entry2, &source).is_err());
            bad.insert("entry.bin".into(), b"short".to_vec());
            let source = PackageSource::Files { manifest: &m2, files: &bad };
            assert!(install_verified_package(&ctx, &entry2, &source).is_err());
        }
        // Valid v2 source directory with an extra file -> refused.
        {
            let allow2 = vec![entry2.clone()];
            let ctx = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow2, no_mods: false };
            let root = write_source_dir(&base, "source-v2-extra", v2_files);
            fs::write(root.join("extra.bin"), b"extra").unwrap();
            let source = PackageSource::Directory { manifest: &m2, root: &root };
            assert!(install_verified_package(&ctx, &entry2, &source).is_err());
        }
        // DARNER_NO_MODS and unverified explicit entry also leave existing install untouched.
        {
            let allow2 = vec![entry2.clone()];
            let ctx = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow2, no_mods: true };
            let source = PackageSource::Files { manifest: &m2, files: &map2 };
            assert!(install_verified_package(&ctx, &entry2, &source).unwrap_err().contains("DARNER_NO_MODS"));
            let mut unverified = entry2.clone();
            unverified.verified = false;
            let allow_unverified = vec![unverified.clone()];
            let ctx = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow_unverified, no_mods: false };
            assert!(install_verified_package(&ctx, &unverified, &source).is_err());
        }
        // Nothing changed in the store: same files, no transient state, health clean, recovery clean.
        assert_eq!(snapshot_tree(&optional_root(&roots)), before);
        assert_eq!(plugin_recovery::health(&roots), plugin_recovery::StoreHealth::Clean);
        assert!(recover_optional_store(&roots).unwrap().contains("clean"));
        assert_eq!(fs::read(published.join("entry.bin")).unwrap(), map1["entry.bin"]);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn install_refuses_unhealthy_store_without_mutating_it_and_recovery_cleans_it_after() {
        let _serial = install_test_serial();
        let (base, roots) = temp_root("install-unhealthy");
        let files: &[(&str, &[u8])] = &[("entry.bin", b"synthetic entry"), ("helper.bin", b"synthetic helper")];
        let m = synthetic_manifest(KEROSENE_ID, files, "entry.bin");
        let entry = allowlist_for(&m);
        let allow = vec![entry.clone()];
        let map = owned_files(files);
        let source = PackageSource::Files { manifest: &m, files: &map };
        let ctx = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow, no_mods: false };
        // Plant an interrupted-looking prepared journal + staging; no published dir.
        let opt = optional_root(&roots);
        fs::create_dir_all(opt.join(".staging").join("stale")).unwrap();
        fs::write(opt.join(".staging").join("stale").join("x"), b"staged").unwrap();
        fs::write(
            opt.join(".journal"),
            "plugin = kerosene\nstate = prepared\nstaging = stale\nbackup = stale\n",
        )
        .unwrap();
        let before = snapshot_tree(&opt);
        assert!(matches!(plugin_recovery::health(&roots), plugin_recovery::StoreHealth::Interrupted(_)));
        let err = install_verified_package(&ctx, &entry, &source).unwrap_err();
        assert!(err.contains("not clean"), "{err}");
        // The installer must not add staging/temp/backup/journal state or touch the interrupted store.
        assert_eq!(snapshot_tree(&opt), before);
        assert!(matches!(plugin_recovery::health(&roots), plugin_recovery::StoreHealth::Interrupted(_)));
        // Existing recovery state machine still cleans the interrupted store afterwards.
        assert!(recover_optional_store(&roots).unwrap().contains("rolled back"));
        assert_eq!(plugin_recovery::health(&roots), plugin_recovery::StoreHealth::Clean);
        assert!(!opt.join(".journal").exists() && !opt.join(".staging").exists());
        // Now the valid verified install succeeds.
        let published = install_verified_package(&ctx, &entry, &source).unwrap();
        assert_clean_published(&roots, &published, files);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn install_rejects_concurrent_ambiguous_allowlists_and_source_case_aliases() {
        let _serial = install_test_serial();
        let (base, roots) = temp_root("install-concurrent");
        let files: &[(&str, &[u8])] = &[("entry.bin", b"synthetic entry"), ("helper.bin", b"synthetic helper")];
        let m = synthetic_manifest(KEROSENE_ID, files, "entry.bin");
        let entry = allowlist_for(&m);
        let map = owned_files(files);
        let source = PackageSource::Files { manifest: &m, files: &map };
        let allow = vec![entry.clone()];
        let ctx = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow, no_mods: false };
        // Holding the installer lock makes a concurrent call fail closed with zero writes.
        let held = super::INSTALL_LOCK.lock().unwrap();
        let err = install_verified_package(&ctx, &entry, &source).unwrap_err();
        assert!(err.contains("already in progress"), "{err}");
        assert!(!optional_root(&roots).exists());
        drop(held);
        // After release, a normal install succeeds (lock not poisoned).
        let published = install_verified_package(&ctx, &entry, &source).unwrap();
        assert_eq!(plugin_recovery::health(&roots), plugin_recovery::StoreHealth::Clean);
        assert!(published.join("entry.bin").is_file());
        // Duplicate/ambiguous allowlist entries for the same id are rejected before writes.
        let (base2, roots2) = temp_root("install-duplicate-allow");
        let dup_allow = vec![entry.clone(), entry.clone()];
        let ctx2 = InstallerContext { roots: &roots2, current_build: BUILD, allowlist: &dup_allow, no_mods: false };
        let err = install_verified_package(&ctx2, &entry, &source).unwrap_err();
        assert!(err.contains("duplicate/ambiguous"), "{err}");
        assert!(!optional_root(&roots2).exists());
        // Case-alias pins in the manifest/allowlist are rejected.
        let mut dup_pins = m.clone();
        dup_pins.files = vec![
            PluginFilePin { name: "Entry.bin".into(), size: 1, sha256: sha256_hex(b"x") },
            PluginFilePin { name: "entry.bin".into(), size: 1, sha256: sha256_hex(b"x") },
        ];
        dup_pins.entry = "entry.bin".into();
        assert!(validate_manifest_shape(&dup_pins).is_err());
        let mut dup_entry = allowlist_for(&m);
        dup_entry.files = dup_pins.files.clone();
        dup_entry.entry = "entry.bin".into();
        let dup_allow2 = vec![dup_entry.clone()];
        let ctx3 = InstallerContext { roots: &roots2, current_build: BUILD, allowlist: &dup_allow2, no_mods: false };
        assert!(install_verified_package(&ctx3, &dup_entry, &source).is_err());
        assert!(!optional_root(&roots2).exists());
        let _ = fs::remove_dir_all(&base);
        let _ = fs::remove_dir_all(&base2);
    }

    // ---- Nested v2 package tests (synthetic files/temp roots only) ----

    #[test]
    fn nested_v2_manifest_roundtrips_and_legacy_v1_stays_flat() {
        let legacy_files: &[(&str, &[u8])] = &[("helper.dll", b"h"), ("plugin.asi", b"p")];
        let legacy = synthetic_manifest(KEROSENE_ID, legacy_files, "plugin.asi");
        assert_eq!(legacy.format, MANIFEST_FORMAT);
        let legacy_text = render_manifest(&legacy).unwrap();
        assert_eq!(parse_manifest(&legacy_text).unwrap(), legacy);
        assert!(validate_manifest_shape(&legacy).is_ok());

        let nested_files: &[(&str, &[u8])] = &[
            ("ViceHook.dll", b"adapter"),
            ("Kerosene/settings.ini", b"settings"),
            ("Kerosene/locales/en.ini", b"locale"),
            ("Kerosene/themes/sub/indica.ini", b"theme"),
            ("shared/ViceHook.ini", b"seed"),
        ];
        let nested = synthetic_manifest_v2(KEROSENE_ID, nested_files, "ViceHook.dll");
        assert_eq!(nested.format, MANIFEST_FORMAT_V2);
        let text = render_manifest(&nested).unwrap();
        assert!(text.starts_with("format = indica-optional-plugin-v2\n"), "{text}");
        // render_manifest writes pins sorted by name; parsed manifest has that order.
        let mut sorted_nested = nested.clone();
        sorted_nested.files.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(parse_manifest(&text).unwrap(), sorted_nested);
        assert!(validate_manifest_shape(&nested).is_ok());
        // Nested entry is also valid in v2 when pinned.
        let mut nested_entry = nested.clone();
        nested_entry.entry = "Kerosene/locales/en.ini".to_owned();
        assert!(validate_manifest_shape(&nested_entry).is_ok());
        let entry_text = render_manifest(&nested_entry).unwrap();
        let mut sorted_entry = nested_entry.clone();
        sorted_entry.files.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(parse_manifest(&entry_text).unwrap(), sorted_entry);

        // Legacy v1 stays flat-only: nested pin/entry and >16 files are rejected.
        let mut v1_nested = nested.clone();
        v1_nested.format = MANIFEST_FORMAT.to_owned();
        assert!(validate_manifest_shape(&v1_nested).unwrap_err().contains("unsafe or invalid filename"));
        let mut v1_entry_nested = legacy.clone();
        v1_entry_nested.entry = "sub/plugin.asi".to_owned();
        assert!(validate_manifest_shape(&v1_entry_nested).is_err());
        let mut v1_too_many = legacy.clone();
        v1_too_many.files = (0..17)
            .map(|i| PluginFilePin { name: format!("f{i}.bin"), size: 1, sha256: sha256_hex(b"x") })
            .collect();
        v1_too_many.entry = "f0.bin".to_owned();
        assert!(validate_manifest_shape(&v1_too_many).unwrap_err().contains("files count must be 1..=16"));

        // Reserved manifest.txt pin is rejected in both formats.
        let mut reserved_v1 = legacy.clone();
        reserved_v1.files.push(PluginFilePin { name: MANIFEST_FILE.to_owned(), size: 1, sha256: sha256_hex(b"x") });
        assert!(validate_manifest_shape(&reserved_v1).is_err());
        let mut reserved_v2 = nested.clone();
        reserved_v2.files.push(PluginFilePin { name: MANIFEST_FILE.to_owned(), size: 1, sha256: sha256_hex(b"x") });
        assert!(validate_manifest_shape(&reserved_v2).is_err());

        let mut unknown = nested.clone();
        unknown.format = "indica-optional-plugin-v0".to_owned();
        assert!(validate_manifest_shape(&unknown).unwrap_err().contains("unsupported manifest format"));
        // Nested allowlist entries validate (they have no format field; v2 superset).
        let allow = AllowlistEntry::verified(
            &nested.id,
            &nested.version,
            &nested.guest_build,
            &nested.proof,
            &nested.entry,
            nested.files.clone(),
        );
        assert!(validate_allowlist_entry(&allow).is_ok());
    }

    #[test]
    fn nested_relative_path_rules_caps_and_conflicts_are_bounded() {
        for good in [
            "a",
            "Kerosene/locales/en.ini",
            "Kerosene/themes/indica-purple-haze/indica.ini",
            "a/b/c/d/e/f/g/h",
        ] {
            assert!(safe_relative_path(good), "rejected valid path {good:?}");
        }
        assert!(safe_relative_path(&"a".repeat(MAX_COMPONENT_BYTES_V2)));
        assert!(!safe_relative_path(&"a".repeat(MAX_COMPONENT_BYTES_V2 + 1)));
        let path240 = format!("{}/{}/{}", "a".repeat(78), "b".repeat(78), "c".repeat(82));
        assert_eq!(path240.len(), 240);
        assert!(safe_relative_path(&path240));
        assert!(!safe_relative_path(&format!("{path240}d")));
        assert!(!safe_relative_path("a/b/c/d/e/f/g/h/i"));

        let bad = [
            "",
            "/a",
            "a/",
            "//a",
            "//server/share/a.ini",
            "a//b",
            "a\\b",
            "\\\\server\\share\\a.ini",
            "C:/a",
            "C:a",
            "a:b",
            "a/../b",
            "../a",
            "./a",
            "a/.",
            "a/..",
            "a /b",
            "a/b ",
            "a./b",
            ".hidden",
            "a/.hidden",
            "a/*",
            "a/?",
            "a/\"b",
            "a/<b",
            "a/>b",
            "a/|b",
            "CON",
            "a/con.txt",
            "NUL.txt",
            "a/COM1.ini",
            "a/LPT9",
            "a/COM0",
            "a/\0b",
            "a/\tb",
            "Kerosene/ /x",
        ];
        for bad in bad {
            assert!(!safe_relative_path(bad), "accepted invalid path {bad:?}");
        }

        // 512-file v2 cap accepted; 513 rejected.
        let mut files = Vec::new();
        for i in 0..MAX_FILES_V2 {
            files.push(PluginFilePin { name: format!("dir{}/file{i}.bin", i / 16), size: 1, sha256: sha256_hex(b"x") });
        }
        let capped = PluginManifest {
            format: MANIFEST_FORMAT_V2.to_owned(),
            id: KEROSENE_ID.to_owned(),
            version: KEROSENE_VERSION.to_owned(),
            guest_build: BUILD.to_owned(),
            proof: proof(),
            entry: files[0].name.clone(),
            files: files.clone(),
        };
        assert!(validate_manifest_shape(&capped).is_ok(), "512-file v2 manifest should be accepted");
        let mut too_many = capped.clone();
        too_many.files.push(PluginFilePin { name: "dir0/overflow.bin".to_owned(), size: 1, sha256: sha256_hex(b"y") });
        assert!(validate_manifest_shape(&too_many).unwrap_err().contains("files count"));

        // Worst-case 512 pins at max path length still render/parse within the 256 KiB manifest cap.
        let prefix = format!("{}/{}/", "a".repeat(78), "b".repeat(78));
        let worst_files: Vec<PluginFilePin> = (0..MAX_FILES_V2)
            .map(|i| PluginFilePin {
                name: format!("{}{}{:08}", prefix, "c".repeat(74), i),
                size: 1,
                sha256: sha256_hex(b"x"),
            })
            .collect();
        assert!(worst_files.iter().all(|pin| pin.name.len() == 240));
        let mut worst = capped.clone();
        worst.files = worst_files;
        worst.entry = worst.files[0].name.clone();
        assert!(validate_manifest_shape(&worst).is_ok());
        let worst_text = render_manifest(&worst).unwrap();
        assert!(worst_text.len() <= MAX_MANIFEST_BYTES as usize, "worst-case manifest {} bytes", worst_text.len());
        assert_eq!(parse_manifest(&worst_text).unwrap().files.len(), MAX_FILES_V2);
        let oversized = format!("format = {MANIFEST_FORMAT_V2}\n{}", "#".repeat(MAX_MANIFEST_BYTES as usize));
        assert!(parse_manifest(&oversized).unwrap_err().contains("size limit"));

        // Total declared size cap: 4 x 128 MiB accepted, 5 x 110 MiB rejected.
        let mut at_cap = capped.clone();
        at_cap.files = (0..4)
            .map(|i| PluginFilePin { name: format!("f{i}.bin"), size: MAX_FILE_BYTES, sha256: sha256_hex(b"x") })
            .collect();
        at_cap.entry = "f0.bin".to_owned();
        assert!(validate_manifest_shape(&at_cap).is_ok());
        let mut over = capped.clone();
        over.files = (0..5)
            .map(|i| PluginFilePin { name: format!("f{i}.bin"), size: 110 * 1024 * 1024, sha256: sha256_hex(b"x") })
            .collect();
        over.entry = "f0.bin".to_owned();
        assert!(validate_manifest_shape(&over).unwrap_err().contains("total size"));

        let conflict_cases: Vec<Vec<PluginFilePin>> = vec![
            vec![
                PluginFilePin { name: "Kerosene/A.ini".into(), size: 1, sha256: sha256_hex(b"a") },
                PluginFilePin { name: "kerosene/a.ini".into(), size: 1, sha256: sha256_hex(b"b") },
            ],
            vec![
                PluginFilePin { name: "Kerosene/a.ini".into(), size: 1, sha256: sha256_hex(b"a") },
                PluginFilePin { name: "kerosene/b.ini".into(), size: 1, sha256: sha256_hex(b"b") },
            ],
            vec![
                PluginFilePin { name: "Kerosene".into(), size: 1, sha256: sha256_hex(b"a") },
                PluginFilePin { name: "Kerosene/a.ini".into(), size: 1, sha256: sha256_hex(b"b") },
            ],
            vec![PluginFilePin { name: "Kerosene/../evil.ini".into(), size: 1, sha256: sha256_hex(b"a") }],
            vec![PluginFilePin { name: "Kerosene/ads:stream.ini".into(), size: 1, sha256: sha256_hex(b"a") }],
            vec![PluginFilePin { name: "Kerosene/CON.ini".into(), size: 1, sha256: sha256_hex(b"a") }],
            vec![PluginFilePin { name: "C:/absolute.ini".into(), size: 1, sha256: sha256_hex(b"a") }],
        ];
        for files in conflict_cases {
            let m = PluginManifest { files, ..capped.clone() };
            assert!(validate_manifest_shape(&m).is_err(), "unsafe/conflicting pin set accepted");
        }
        let mut missing_entry = capped.clone();
        missing_entry.entry = "dir0/not-pinned.bin".to_owned();
        assert!(validate_manifest_shape(&missing_entry).is_err());
        let mut zero_files = capped.clone();
        zero_files.files.clear();
        zero_files.entry = "entry.bin".to_owned();
        assert!(validate_manifest_shape(&zero_files).is_err());
    }

    #[test]
    fn nested_v2_gate_validates_exact_tree_pins_and_entry_before_load() {
        let (base, roots) = temp_root("nested-gate");
        let outside = base.join("outside.txt");
        fs::write(&outside, b"outside-do-not-touch").unwrap();
        let files: &[(&str, &[u8])] = &[
            ("ViceHook.dll", b"adapter-entry-bytes"),
            ("Kerosene/settings.ini", b"settings-bytes"),
            ("Kerosene/locales/en.ini", b"locale-bytes"),
            ("Kerosene/themes/indica.ini", b"theme-bytes"),
            ("shared/ViceHook.ini", b"seed-bytes"),
        ];
        let m = synthetic_manifest_v2(KEROSENE_ID, files, "ViceHook.dll");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        let dir = plugin_dir(&roots, KEROSENE_ID).unwrap();
        let before = snapshot_tree(&optional_root(&roots));
        let requests = Rc::new(RefCell::new(Vec::new()));
        let mut io = FsIo;
        let mut loader = RequestRecorder { requests: requests.clone(), fail: false };
        let out = evaluate_and_maybe_load(&roots, TrainerPreference::Kerosene, BUILD, &allow, false, &mut io, &mut loader);
        assert!(matches!(out, GateOutcome::Loaded { .. }), "{out:?}");
        {
            let reqs = requests.borrow();
            assert_eq!(reqs.len(), 1);
            assert_eq!(reqs[0].entry_path, dir.join("ViceHook.dll"));
            assert_eq!(reqs[0].file_name, "ViceHook.dll");
            assert_eq!(reqs[0].containment_root, roots.root());
        }
        assert_eq!(snapshot_tree(&optional_root(&roots)), before, "gate load must not mutate the store");
        assert_eq!(fs::read(&outside).unwrap(), b"outside-do-not-touch");

        let binary_reads = |reads: &[PathBuf]| reads.iter().filter(|p| !p.ends_with(MANIFEST_FILE)).count();

        // Extra nested file is rejected before binary reads/loader.
        let extra = dir.join("Kerosene/extra.txt");
        fs::write(&extra, b"extra").unwrap();
        let (out, reads, calls) = run_gate(&roots, TrainerPreference::Kerosene, BUILD, &allow, false);
        assert!(matches!(&out, GateOutcome::Unavailable { reason } if reason.contains("invalid plugin package tree")), "{out:?}");
        assert_eq!(binary_reads(&reads), 0, "extra nested file must not trigger binary reads: {reads:?}");
        assert!(calls.is_empty());
        fs::remove_file(&extra).unwrap();

        // Extra empty directory is rejected before binary reads/loader.
        let empty = dir.join("Kerosene/empty");
        fs::create_dir_all(&empty).unwrap();
        let (out, reads, calls) = run_gate(&roots, TrainerPreference::Kerosene, BUILD, &allow, false);
        assert!(matches!(out, GateOutcome::Unavailable { .. }), "{out:?}");
        assert_eq!(binary_reads(&reads), 0, "{reads:?}");
        assert!(calls.is_empty());
        fs::remove_dir(&empty).unwrap();

        // Missing nested pinned file fails closed with zero loader calls.
        fs::remove_file(dir.join("Kerosene/locales/en.ini")).unwrap();
        let (out, reads, calls) = run_gate(&roots, TrainerPreference::Kerosene, BUILD, &allow, false);
        assert!(matches!(out, GateOutcome::Unavailable { .. }), "{out:?}");
        assert_eq!(binary_reads(&reads), 0, "{reads:?}");
        assert!(calls.is_empty());
        write_package(&roots, &m, files);

        // Tampered nested helper bytes (same size, wrong hash) are detected and never reach the loader.
        fs::write(dir.join("Kerosene/settings.ini"), b"tampered-settX").unwrap();
        let (out, reads, calls) = run_gate(&roots, TrainerPreference::Kerosene, BUILD, &allow, false);
        assert!(matches!(&out, GateOutcome::Unavailable { reason } if reason.contains("SHA-256 mismatch")), "{out:?}");
        assert!(reads.iter().any(|p| p.ends_with("Kerosene/settings.ini")));
        assert!(calls.is_empty());
        write_package(&roots, &m, files);

        // Nested entry swap after verification is rejected before load.
        let target = dir.join("Kerosene/locales/en.ini");
        let mut swapped = m.clone();
        swapped.entry = "Kerosene/locales/en.ini".to_owned();
        let allow_swap = vec![allowlist_for(&swapped)];
        write_package(&roots, &swapped, files);
        let swap_reads = Rc::new(RefCell::new(0usize));
        let swap_calls = Rc::new(RefCell::new(Vec::new()));
        let mut swap_io = SwapIo { inner: FsIo, target, reads: swap_reads.clone() };
        let mut swap_loader = RecordingLoader { calls: swap_calls.clone(), fail: false };
        let out = evaluate_and_maybe_load(&roots, TrainerPreference::Kerosene, BUILD, &allow_swap, false, &mut swap_io, &mut swap_loader);
        assert!(matches!(&out, GateOutcome::Unavailable { reason } if reason.contains("changed before load")), "{out:?}");
        assert!(swap_calls.borrow().is_empty());
        assert_eq!(*swap_reads.borrow(), 2, "nested entry must be re-read immediately before load");

        // Off/Native/DARNER_NO_MODS/unverified production: zero reads/calls with nested package present.
        write_package(&roots, &m, files);
        for (pref, allow_list, no_mods, expect) in [
            (TrainerPreference::Off, &allow, false, "not_requested"),
            (TrainerPreference::Native, &allow, false, "not_requested"),
            (TrainerPreference::Kerosene, &allow, true, "disabled"),
            (TrainerPreference::Kerosene, &production_allowlist(), false, "unavailable"),
        ] {
            let (out, reads, calls) = run_gate(&roots, pref, BUILD, allow_list, no_mods);
            match expect {
                "not_requested" => assert!(matches!(out, GateOutcome::NotRequested { .. }), "{out:?}"),
                "disabled" => assert!(matches!(out, GateOutcome::Disabled { .. }), "{out:?}"),
                _ => assert!(matches!(out, GateOutcome::Unavailable { .. }), "{out:?}"),
            }
            assert!(reads.is_empty(), "{pref:?}/{no_mods}: reads={reads:?}");
            assert!(calls.is_empty(), "{pref:?}/{no_mods}: calls={calls:?}");
        }
        // Production allowlist/gate remain unverified/unavailable; synthetic load does not enable anything.
        assert!(!production_allowlist()[0].verified);
        assert!(!production_kerosene_gate().available());
        assert!(matches!(evaluate_production(&roots, TrainerPreference::Kerosene), GateOutcome::Unavailable { .. }));
        assert_eq!(fs::read(&outside).unwrap(), b"outside-do-not-touch");
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn nested_entry_routes_through_handle_locked_fake_loader_with_basename() {
        let (base, roots) = temp_root("nested-hardened");
        let files: &[(&str, &[u8])] = &[
            ("ViceHook.dll", b"adapter-bytes"),
            ("Kerosene/entry.asi", b"nested-entry-bytes"),
            ("Kerosene/locales/en.ini", b"locale-bytes"),
        ];
        let m = synthetic_manifest_v2(KEROSENE_ID, files, "Kerosene/entry.asi");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        let entry = plugin_dir(&roots, KEROSENE_ID).unwrap().join("Kerosene/entry.asi");
        let calls = Rc::new(RefCell::new(Vec::new()));
        let probes = Rc::new(RefCell::new(None));
        let unloads = Rc::new(RefCell::new(0));
        let mut loader = HardenedFakeLoader {
            backend: HardenedFakeBackend {
                reported_path: entry.clone(),
                calls: calls.clone(),
                probes: probes.clone(),
                unloads: unloads.clone(),
            },
        };
        let mut io = FsIo;
        let out = evaluate_and_maybe_load(&roots, TrainerPreference::Kerosene, BUILD, &allow, false, &mut io, &mut loader);
        assert!(matches!(out, GateOutcome::Loaded { .. }), "{out:?}");
        let calls = calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, fs::canonicalize(&entry).unwrap());
        let probe = probes.borrow().clone().expect("fake loader called");
        assert!(probe.read_allowed && probe.write_denied && probe.delete_denied && probe.rename_denied);
        assert_eq!(*unloads.borrow(), 0);
        fs::OpenOptions::new().write(true).open(&entry).expect("handle closed after success");
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn nested_junction_in_published_store_fails_closed_before_reads_or_load() {
        let (base, roots) = temp_root("nested-junction");
        let files: &[(&str, &[u8])] = &[("entry.bin", b"entry"), ("Kerosene/a.ini", b"a")];
        let m = synthetic_manifest_v2(KEROSENE_ID, files, "entry.bin");
        write_package(&roots, &m, files);
        let allow = vec![allowlist_for(&m)];
        let outside = base.join("outside-dir");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.txt"), b"outside-sentinel").unwrap();
        let link = plugin_dir(&roots, KEROSENE_ID).unwrap().join("Kerosene").join("link");
        if !try_junction(&link, &outside) {
            let _ = fs::remove_dir_all(&base);
            panic!("could not create nested test junction (mklink /J failed)");
        }
        let (out, reads, calls) = run_gate(&roots, TrainerPreference::Kerosene, BUILD, &allow, false);
        assert!(matches!(out, GateOutcome::Unavailable { .. }), "nested junction package accepted: {out:?}");
        assert!(reads.is_empty(), "reads followed nested junction: {reads:?}");
        assert!(calls.is_empty(), "loader called through nested junction: {calls:?}");
        assert!(matches!(plugin_recovery::health(&roots), plugin_recovery::StoreHealth::Corrupt(_)));
        assert!(recover_optional_store(&roots).is_err());
        assert_eq!(fs::read(outside.join("secret.txt")).unwrap(), b"outside-sentinel");
        let _ = fs::remove_dir(&link);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn nested_v2_install_publishes_exact_tree_and_upgrade_removes_old_nested_files() {
        let _serial = install_test_serial();
        let (base, roots) = temp_root("nested-install-ok");
        let outside = base.join("outside.txt");
        fs::write(&outside, b"outside-sentinel").unwrap();
        let files1: &[(&str, &[u8])] = &[
            ("ViceHook.dll", b"adapter-v1"),
            ("ViceHook.ini", b"seed-v1"),
            ("Kerosene/settings.ini", b"settings-v1"),
            ("Kerosene/locales/en.ini", b"locale-v1"),
            ("Kerosene/themes/sub/indica.ini", b"theme-v1"),
            ("Kerosene/obsolete.txt", b"old-only-v1"),
        ];
        let m1 = synthetic_manifest_v2(KEROSENE_ID, files1, "ViceHook.dll");
        let entry1 = allowlist_for(&m1);
        let allow1 = vec![entry1.clone()];
        let ctx1 = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow1, no_mods: false };
        let map1 = owned_files(files1);
        let source1 = PackageSource::Files { manifest: &m1, files: &map1 };
        let published = install_verified_package(&ctx1, &entry1, &source1).unwrap();
        assert_eq!(published, plugin_dir(&roots, KEROSENE_ID).unwrap());
        assert_eq!(plugin_recovery::health(&roots), plugin_recovery::StoreHealth::Clean);
        for (name, bytes) in files1 {
            assert_eq!(fs::read(published.join(name)).unwrap(), *bytes, "published {name}");
        }
        assert!(scan_and_match_tree(&published, &m1, true).is_ok());
        let opt = optional_root(&roots);
        assert!(!opt.join(".journal").exists() && !opt.join(".journal.tmp").exists());
        assert!(!opt.join(".staging").exists() && !opt.join(".backup").exists());

        // Upgrade through a nested Directory source with matching manifest copy.
        let files2: &[(&str, &[u8])] = &[
            ("ViceHook.dll", b"adapter-v2"),
            ("ViceHook.ini", b"seed-v2"),
            ("Kerosene/settings.ini", b"settings-v2"),
            ("Kerosene/locales/en.ini", b"locale-v2"),
            ("Kerosene/themes/sub/indica.ini", b"theme-v2"),
            ("Kerosene/pricedown/icon.png", b"png-v2"),
        ];
        let mut m2 = synthetic_manifest_v2(KEROSENE_ID, files2, "Kerosene/pricedown/icon.png");
        m2.version = "1.1.0".to_owned();
        let entry2 = allowlist_for(&m2);
        let allow2 = vec![entry2.clone()];
        let src_root = write_source_dir(&base, "nested-source", files2);
        fs::write(src_root.join(MANIFEST_FILE), render_manifest(&m2).unwrap()).unwrap();
        let before_source = snapshot_tree(&src_root);
        let ctx2 = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow2, no_mods: false };
        let source2 = PackageSource::Directory { manifest: &m2, root: &src_root };
        let published = install_verified_package(&ctx2, &entry2, &source2).unwrap();
        assert_eq!(plugin_recovery::health(&roots), plugin_recovery::StoreHealth::Clean);
        for (name, bytes) in files2 {
            assert_eq!(fs::read(published.join(name)).unwrap(), *bytes, "upgraded {name}");
        }
        assert!(!published.join("Kerosene/obsolete.txt").exists(), "old nested file left after upgrade");
        assert!(scan_and_match_tree(&published, &m2, true).is_ok());
        assert_eq!(snapshot_tree(&src_root), before_source, "nested source directory was modified");
        assert_eq!(fs::read(&outside).unwrap(), b"outside-sentinel");

        // Installed synthetic nested package neither verifies nor enables production Kerosene.
        assert!(!production_allowlist()[0].verified);
        assert!(!production_kerosene_gate().available());
        assert!(matches!(evaluate_production(&roots, TrainerPreference::Kerosene), GateOutcome::Unavailable { .. }));
        let map2 = owned_files(files2);
        let prod_source = PackageSource::Files { manifest: &m2, files: &map2 };
        let err = install_production_package(&roots, &prod_source).unwrap_err();
        assert!(err.contains("not live-verified"), "{err}");
        assert_eq!(plugin_recovery::health(&roots), plugin_recovery::StoreHealth::Clean);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn nested_v2_install_refusals_leave_existing_store_untouched() {
        let _serial = install_test_serial();
        let (base, roots) = temp_root("nested-install-refuse");
        let outside = base.join("outside.txt");
        fs::write(&outside, b"outside-sentinel").unwrap();
        let good_files: &[(&str, &[u8])] = &[("entry.bin", b"synthetic entry"), ("Kerosene/a.ini", b"synthetic a")];
        let good = synthetic_manifest_v2(KEROSENE_ID, good_files, "entry.bin");
        let entry = allowlist_for(&good);
        let allow = vec![entry.clone()];
        let map = owned_files(good_files);
        let ctx = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &allow, no_mods: false };
        let source = PackageSource::Files { manifest: &good, files: &map };
        let published = install_verified_package(&ctx, &entry, &source).unwrap();
        let before = snapshot_tree(&optional_root(&roots));
        assert!(published.join("Kerosene/a.ini").is_file());

        let assert_untouched = |label: &str| {
            assert_eq!(snapshot_tree(&optional_root(&roots)), before, "store changed after refusal: {label}");
            assert_eq!(plugin_recovery::health(&roots), plugin_recovery::StoreHealth::Clean, "health after {label}");
            assert_eq!(fs::read(&outside).unwrap(), b"outside-sentinel", "outside touched after {label}");
        };

        // In-memory map errors: extra nested key, missing nested key, case-alias key, wrong hash, wrong size.
        {
            let mut extra = map.clone();
            extra.insert("Kerosene/extra.bin".into(), b"extra".to_vec());
            let s = PackageSource::Files { manifest: &good, files: &extra };
            assert!(install_verified_package(&ctx, &entry, &s).is_err());
            assert_untouched("extra in-memory nested key");
            let mut missing = map.clone();
            missing.remove("Kerosene/a.ini");
            let s = PackageSource::Files { manifest: &good, files: &missing };
            assert!(install_verified_package(&ctx, &entry, &s).is_err());
            assert_untouched("missing in-memory nested key");
            let mut alias = map.clone();
            alias.remove("Kerosene/a.ini");
            alias.insert("kerosene/a.ini".into(), b"synthetic a".to_vec());
            let s = PackageSource::Files { manifest: &good, files: &alias };
            assert!(install_verified_package(&ctx, &entry, &s).is_err());
            assert_untouched("case-alias in-memory nested key");
            let mut bad_hash = map.clone();
            bad_hash.insert("Kerosene/a.ini".into(), b"synthetic X".to_vec());
            let s = PackageSource::Files { manifest: &good, files: &bad_hash };
            assert!(install_verified_package(&ctx, &entry, &s).is_err());
            assert_untouched("wrong nested hash");
            let mut bad_size = map.clone();
            bad_size.insert("Kerosene/a.ini".into(), b"short".to_vec());
            let s = PackageSource::Files { manifest: &good, files: &bad_size };
            assert!(install_verified_package(&ctx, &entry, &s).is_err());
            assert_untouched("wrong nested size");
        }

        // Directory source errors: extra nested file, extra empty dir, missing nested file, case-alias dir.
        for kind in ["extra-file", "extra-empty-dir", "missing-file", "case-alias-dir"] {
            let root = write_source_dir(&base, &format!("nested-src-{kind}"), good_files);
            match kind {
                "extra-file" => fs::write(root.join("Kerosene/extra.bin"), b"extra").unwrap(),
                "extra-empty-dir" => fs::create_dir_all(root.join("Kerosene/empty")).unwrap(),
                "missing-file" => fs::remove_file(root.join("Kerosene/a.ini")).unwrap(),
                "case-alias-dir" => {
                    fs::remove_file(root.join("Kerosene/a.ini")).unwrap();
                    fs::remove_dir(root.join("Kerosene")).unwrap();
                    fs::create_dir_all(root.join("kerosene")).unwrap();
                    fs::write(root.join("kerosene/a.ini"), b"synthetic a").unwrap();
                }
                _ => unreachable!(),
            }
            let s = PackageSource::Directory { manifest: &good, root: &root };
            let err = install_verified_package(&ctx, &entry, &s).unwrap_err();
            assert!(!err.is_empty(), "{kind}");
            assert_untouched(kind);
        }

        // Invalid nested manifest pins fail before any source/store work.
        for bad_name in ["../escape.bin", "Kerosene/../escape.ini", "/abs.ini", "C:/drive.ini", "Kerosene/a:b.ini", "Kerosene/CON.ini"] {
            let mut bad = good.clone();
            bad.files[1].name = bad_name.to_owned();
            let bad_entry = allowlist_for(&bad);
            let bad_allow = vec![bad_entry.clone()];
            let c = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &bad_allow, no_mods: false };
            let s = PackageSource::Files { manifest: &bad, files: &map };
            assert!(install_verified_package(&c, &bad_entry, &s).is_err(), "accepted nested bad name {bad_name:?}");
            assert_untouched(bad_name);
        }

        // Nested junction in a directory source is rejected without reading outside or writing store.
        #[cfg(windows)]
        {
            let outside_dir = base.join("outside-nested-source");
            fs::create_dir_all(&outside_dir).unwrap();
            fs::write(outside_dir.join("a.ini"), b"outside-a").unwrap();
            let root = write_source_dir(&base, "nested-junction-source", &[("entry.bin", b"synthetic entry")]);
            fs::create_dir_all(root.join("Kerosene")).unwrap();
            let link = root.join("Kerosene").join("link");
            if !try_junction(&link, &outside_dir) {
                let _ = fs::remove_dir_all(&base);
                panic!("could not create nested source junction (mklink /J failed)");
            }
            // Pin Kerosene/link/a.ini so the junction is exactly on a pinned directory.
            let mut jm = good.clone();
            jm.files[1] = PluginFilePin { name: "Kerosene/link/a.ini".into(), size: 9, sha256: sha256_hex(b"outside-a") };
            let je = allowlist_for(&jm);
            let ja = vec![je.clone()];
            let jc = InstallerContext { roots: &roots, current_build: BUILD, allowlist: &ja, no_mods: false };
            let s = PackageSource::Directory { manifest: &jm, root: &root };
            let err = install_verified_package(&jc, &je, &s).unwrap_err();
            assert!(err.contains("reparse") || err.contains("junction"), "{err}");
            assert_untouched("nested junction source");
            assert_eq!(fs::read(outside_dir.join("a.ini")).unwrap(), b"outside-a");
            let _ = fs::remove_dir(&link);
        }

        // Production install remains closed even with valid nested synthetic package.
        let prod_source = PackageSource::Files { manifest: &good, files: &map };
        let err = install_production_package(&roots, &prod_source).unwrap_err();
        assert!(err.contains("not live-verified"), "{err}");
        assert_untouched("production nested install");
        let _ = fs::remove_dir_all(&base);
    }
}


#[cfg(all(test, indica_private_preview))]
mod private_preview_tests {
    use super::*;

    #[test]
    fn private_preview_allowlist_is_verified_and_selects_host_and_adjacent_asis() {
        let allowlist = production_allowlist();
        assert_eq!(allowlist.len(), 1);
        let entry = &allowlist[0];
        assert!(entry.verified);
        assert_eq!(entry.id, KEROSENE_ID);
        assert_eq!(entry.version, KEROSENE_VERSION);
        assert_eq!(entry.guest_build, crate::title::BUILD);
        assert_eq!(entry.entry, "live/Kerosene.asi");
        assert!(validate_allowlist_entry(entry).is_ok());
        assert!(matches!(production_gate_for(KEROSENE_ID, crate::title::BUILD, &allowlist), KeroseneGate::Verified { .. }));
        assert!(!matches!(production_gate_for(KEROSENE_ID, "0000000000000000", &allowlist), KeroseneGate::Verified { .. }));
        assert!(matches!(
            production_gate_with_opt_out(KEROSENE_ID, crate::title::BUILD, &allowlist, true),
            KeroseneGate::Unavailable { .. }
        ));
        validate_managed_load_shape(&entry.entry, &entry.files).unwrap();
        let selected: Vec<&str> = managed_loadable_pins(&entry.entry, &entry.files).into_iter().map(|pin| pin.name.as_str()).collect();
        assert_eq!(selected, vec!["live/FairRaces.asi", "live/Kerosene.asi", "live/ViceHook.dll", "live/vi_radio.asi"]);
        assert_eq!(entry.files.len(), 261);
        for pin in &entry.files {
            assert!(!pin.name.to_ascii_lowercase().contains("vicehookkelvaroq"), "obsolete Coroq adapter must not be pinned");
            assert!(!pin.name.to_ascii_lowercase().contains("motels"), "Motels must not be pinned");
            assert!(!pin.name.to_ascii_lowercase().contains("homestead"), "Homestead must not be pinned");
            assert!(!pin.name.to_ascii_lowercase().contains("truekeys"), "no duplicate TrueKeys payload");
            assert!(safe_relative_path(&pin.name), "unsafe pin {}", pin.name);
        }
    }

    #[test]
    fn private_preview_default_enabled_except_explicit_opt_outs() {
        let base = std::env::temp_dir().join(format!("indica-preview-pref-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let settings = base.join("settings.ini");
        assert_eq!(explicit_startup_preference_from_settings_file(&settings), TrainerPreference::Kerosene);
        for (text, want) in [
            ("trainer_choice = off\n", TrainerPreference::Off),
            ("trainer_choice = native\n", TrainerPreference::Native),
            ("trainer_choice = kerosene\n", TrainerPreference::Kerosene),
            ("trainer_choice = unknown\n", TrainerPreference::Kerosene),
            ("other = 1\n", TrainerPreference::Kerosene),
        ] {
            std::fs::write(base.join("menu_style.ini"), text).unwrap();
            assert_eq!(explicit_startup_preference_from_settings_file(&settings), want, "{text:?}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    use std::io;

    struct RecordingIo {
        reads: usize,
    }

    impl PluginIo for RecordingIo {
        fn read_limited(&mut self, _path: &Path, _max: u64) -> io::Result<Vec<u8>> {
            self.reads += 1;
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "read blocked in zero-read assertion"))
        }
        fn is_file(&self, _path: &Path) -> bool {
            false
        }
    }

    #[derive(Default)]
    struct RecordingLoader {
        requests: Vec<PluginLoadRequest>,
        fail: bool,
    }

    impl PluginLoader for RecordingLoader {
        fn load(&mut self, request: &PluginLoadRequest) -> Result<(), String> {
            self.requests.push(request.clone());
            if self.fail {
                Err("synthetic host load failure".to_owned())
            } else {
                Ok(())
            }
        }
    }

    #[derive(Default)]
    struct RecordingRecovery {
        calls: usize,
    }

    impl StartupRecovery for RecordingRecovery {
        fn recover(&mut self, _roots: &Roots) -> Result<String, String> {
            self.calls += 1;
            Ok("ok".to_owned())
        }
    }

    fn copy_tree(src: &Path, dst: &Path) {
        std::fs::create_dir_all(dst).unwrap();
        for entry in std::fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name();
            let from = entry.path();
            let to = dst.join(&name);
            let meta = std::fs::symlink_metadata(&from).unwrap();
            assert!(!metadata_is_reparse(&meta), "unexpected reparse point in test payload");
            if meta.is_dir() {
                copy_tree(&from, &to);
            } else {
                std::fs::copy(&from, &to).unwrap();
            }
        }
    }

    #[test]
    #[ignore = "requires INDICA_PRIVATE_PREVIEW_TEST_PACKAGE pointing at the staged preview package"]
    fn private_preview_real_payload_reaches_startup_route_and_fails_closed_on_tamper() {
        let src = PathBuf::from(
            std::env::var_os("INDICA_PRIVATE_PREVIEW_TEST_PACKAGE")
                .expect("INDICA_PRIVATE_PREVIEW_TEST_PACKAGE must point at the staged package"),
        );
        let base = std::env::temp_dir().join(format!("indica-preview-route-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let roots = Roots::at(&base).unwrap();
        let pkg = roots.mods_dir().join("optional").join("kerosene");
        copy_tree(&src, &pkg);
        let settings = roots.data_dir().join(format!("{:08X}", crate::title::ID)).join("settings.ini");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, b"").unwrap();

        // Default preview startup (no menu_style): existing selective route loads
        // only the verified ViceHook host; the three adjacent ASIs are delegated.
        let mut io = FsIo;
        let mut loader = RecordingLoader::default();
        let mut recovery = RecordingRecovery::default();
        let (out, runtime) =
            apply_startup_settings_with(&settings, crate::title::BUILD, &production_allowlist(), false, &mut io, &mut loader, &mut recovery)
                .unwrap();
        assert!(matches!(out, GateOutcome::Loaded { .. }), "{out:?}");
        assert_eq!(runtime.active, ActiveTrainer::Kerosene);
        assert_eq!(loader.requests.len(), 1, "only the host may reach the library loader directly");
        assert_eq!(loader.requests[0].file_name, "ViceHook.dll");
        assert_eq!(recovery.calls, 1);

        // Explicit Off and Native keep zero store reads, zero recovery and zero loader calls.
        for (choice, expected) in [("off", ActiveTrainer::Off), ("native", ActiveTrainer::Native)] {
            std::fs::write(settings.with_file_name("menu_style.ini"), format!("trainer_choice = {choice}\n")).unwrap();
            let mut io = RecordingIo { reads: 0 };
            let mut loader = RecordingLoader::default();
            let mut recovery = RecordingRecovery::default();
            let (out, runtime) =
                apply_startup_settings_with(&settings, crate::title::BUILD, &production_allowlist(), false, &mut io, &mut loader, &mut recovery)
                    .unwrap();
            assert!(matches!(out, GateOutcome::NotRequested { .. }), "{choice}: {out:?}");
            assert_eq!(runtime.active, expected);
            assert_eq!(io.reads, 0);
            assert_eq!(recovery.calls, 0);
            assert!(loader.requests.is_empty());
        }

        // DARNER_NO_MODS wins before any store read/recovery/load.
        std::fs::remove_file(settings.with_file_name("menu_style.ini")).unwrap();
        let mut io = RecordingIo { reads: 0 };
        let mut loader = RecordingLoader::default();
        let mut recovery = RecordingRecovery::default();
        let (out, runtime) =
            apply_startup_settings_with(&settings, crate::title::BUILD, &production_allowlist(), true, &mut io, &mut loader, &mut recovery)
                .unwrap();
        assert!(matches!(out, GateOutcome::Disabled { .. }), "{out:?}");
        assert_eq!(runtime.active, ActiveTrainer::Off, "disabled Kerosene leaves active Off (no stock Native fallback)");
        assert_eq!(io.reads, 0);
        assert_eq!(recovery.calls, 0);
        assert!(loader.requests.is_empty());

        // Observed second start: all 7 runtime files exist and the 3 exact
        // mutable seeds changed; production allowlist still loads only the host.
        let expected_second = write_second_session_files(&pkg);
        let manifest_before = std::fs::read(pkg.join(MANIFEST_FILE)).unwrap();
        let mut io = FsIo;
        let mut loader = RecordingLoader::default();
        let mut recovery = RecordingRecovery::default();
        let (out, runtime) =
            apply_startup_settings_with(&settings, crate::title::BUILD, &production_allowlist(), false, &mut io, &mut loader, &mut recovery)
                .unwrap();
        assert!(matches!(out, GateOutcome::Loaded { .. }), "real payload second start: {out:?}");
        assert_eq!(runtime.active, ActiveTrainer::Kerosene);
        assert_eq!(loader.requests.len(), 1, "second start loads only the host");
        assert_eq!(loader.requests[0].file_name, "ViceHook.dll");
        for (rel, bytes) in &expected_second {
            assert_eq!(&std::fs::read(pkg.join(rel)).unwrap(), bytes, "preserved: {rel}");
        }
        assert_eq!(std::fs::read(pkg.join(MANIFEST_FILE)).unwrap(), manifest_before);

        // A tampered immutable pinned file fails closed with zero loader calls.
        let target = pkg.join("live/FairRaces.ini");
        let mut bytes = std::fs::read(&target).unwrap();
        bytes.push(b' ');
        std::fs::write(&target, bytes).unwrap();
        let mut io = FsIo;
        let mut loader = RecordingLoader::default();
        let mut recovery = RecordingRecovery::default();
        let (out, runtime) =
            apply_startup_settings_with(&settings, crate::title::BUILD, &production_allowlist(), false, &mut io, &mut loader, &mut recovery)
                .unwrap();
        assert!(matches!(out, GateOutcome::Unavailable { .. }), "{out:?}");
        assert_eq!(runtime.active, ActiveTrainer::Off, "tampered Kerosene leaves active Off (no stock Native fallback)");
        assert!(loader.requests.is_empty());

        let _ = std::fs::remove_dir_all(&base);
    }

    // ---- Private-preview second-start runtime data/mutable-seed allowance tests ----

    const SECOND_START_RUNTIME_PATHS: [&str; 7] = [
        "live/FairRaces.log",
        "live/ViceConsole.log",
        "live/ViceHook.log",
        "live/vi_radio.log",
        "live/vi_radio_state.json",
        "live/Kerosene/restore_point.ini",
        "live/Kerosene/state.ini",
    ];
    const SECOND_START_SEED_PATHS: [&str; 3] = [
        "live/Kerosene/settings.ini",
        "live/ViceHook.ini",
        "live/vi_radio.toml",
    ];

    fn preview_test_files() -> Vec<(&'static str, &'static [u8])> {
        vec![
            ("live/ViceHook.dll", b"host".as_slice()),
            ("live/Kerosene.asi", b"plugin".as_slice()),
            ("live/FairRaces.asi", b"fairraces".as_slice()),
            ("live/FairRaces.ini", b"immutable-ini\n".as_slice()),
            ("live/Kerosene/settings.ini", b"menu_key=F4\n".as_slice()),
            ("live/ViceHook.ini", b"[keys]\nconsole_key=none\n".as_slice()),
            ("live/vi_radio.toml", b"auto_update = false\n".as_slice()),
        ]
    }

    fn preview_test_manifest() -> PluginManifest {
        let files = preview_test_files();
        PluginManifest {
            format: MANIFEST_FORMAT_V2.to_owned(),
            id: KEROSENE_ID.to_owned(),
            version: KEROSENE_VERSION.to_owned(),
            guest_build: crate::title::BUILD.to_owned(),
            proof: "a".repeat(64),
            entry: "live/Kerosene.asi".to_owned(),
            files: files
                .iter()
                .map(|(name, bytes)| PluginFilePin {
                    name: (*name).to_owned(),
                    size: bytes.len() as u64,
                    sha256: sha256_hex(bytes),
                })
                .collect(),
        }
    }

    fn preview_allowlist_for(manifest: &PluginManifest) -> AllowlistEntry {
        AllowlistEntry::verified(
            &manifest.id,
            &manifest.version,
            &manifest.guest_build,
            &manifest.proof,
            &manifest.entry,
            manifest.files.clone(),
        )
    }

    fn write_preview_package(roots: &Roots, manifest: &PluginManifest, files: &[(&str, &[u8])]) -> PathBuf {
        let dir = plugin_dir(roots, KEROSENE_ID).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        for (rel, bytes) in files {
            let path = dir.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(path, bytes).unwrap();
        }
        std::fs::write(dir.join(MANIFEST_FILE), render_manifest(manifest).unwrap()).unwrap();
        dir
    }

    fn preview_fixture(tag: &str) -> (PathBuf, PathBuf, Vec<AllowlistEntry>, PathBuf) {
        let base = std::env::temp_dir().join(format!("indica-preview-second-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let roots = Roots::at(base.join("root")).unwrap();
        let settings = roots.data_dir().join(format!("{:08X}", crate::title::ID)).join("settings.ini");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, b"").unwrap();
        let manifest = preview_test_manifest();
        let dir = write_preview_package(&roots, &manifest, &preview_test_files());
        let allow = vec![preview_allowlist_for(&manifest)];
        (base, settings, allow, dir)
    }

    fn startup_with_fs(settings: &Path, allow: &[AllowlistEntry]) -> (GateOutcome, TrainerRuntime, RecordingLoader) {
        let mut io = FsIo;
        let mut loader = RecordingLoader::default();
        let mut recovery = FsRecovery;
        let (out, runtime) = apply_startup_settings_with(
            settings,
            crate::title::BUILD,
            allow,
            false,
            &mut io,
            &mut loader,
            &mut recovery,
        )
        .expect("settings under isolated root");
        (out, runtime, loader)
    }

    fn write_second_session_files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut expected = BTreeMap::new();
        for (index, rel) in SECOND_START_RUNTIME_PATHS.iter().enumerate() {
            let bytes = format!("synthetic runtime log/state {index} for {rel}\nsecond line\r\n").into_bytes();
            std::fs::write(dir.join(rel), &bytes).unwrap();
            expected.insert((*rel).to_owned(), bytes);
        }
        for rel in SECOND_START_SEED_PATHS {
            let bytes = format!("; synthetic user-edited seed {rel}\nuser_setting = changed\n").into_bytes();
            std::fs::write(dir.join(rel), &bytes).unwrap();
            expected.insert(rel.to_owned(), bytes);
        }
        expected
    }

    fn flip_first_byte(path: &Path) {
        let mut bytes = std::fs::read(path).unwrap();
        assert!(!bytes.is_empty(), "fixture file empty: {}", path.display());
        bytes[0] ^= 0x01;
        std::fs::write(path, bytes).unwrap();
    }

    fn make_oversized(path: &Path, limit: u64) {
        let file = std::fs::File::create(path).unwrap();
        file.set_len(limit + 1).unwrap();
        file.sync_all().unwrap();
    }

    #[cfg(windows)]
    fn try_junction_preview(link: &Path, target: &Path) -> Result<(), String> {
        let output = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .map_err(|error| format!("spawn failed: {error}"))?;
        if output.status.success() && link.exists() {
            Ok(())
        } else {
            Err(format!(
                "status={:?} link_exists={} stdout={} stderr={}",
                output.status,
                link.exists(),
                String::from_utf8_lossy(&output.stdout).trim(),
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }

    #[test]
    fn preview_allowance_lists_are_exact_bounded_nonexecutable_and_match_pins() {
        assert_eq!(PREVIEW_RUNTIME_FILES.map(|(path, _)| path), SECOND_START_RUNTIME_PATHS);
        assert_eq!(PREVIEW_MUTABLE_SEEDS.map(|(path, _)| path), SECOND_START_SEED_PATHS);
        for (rel, limit) in PREVIEW_RUNTIME_FILES {
            assert!(safe_relative_path(rel), "{rel}");
            assert!(limit > 0 && limit <= PREVIEW_RUNTIME_MAX_BYTES, "{rel}");
            let ext = Path::new(rel).extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
            assert!(!matches!(ext.as_str(), "dll" | "asi" | "exe"), "runtime allowance must not be executable: {rel}");
        }
        for (rel, limit) in PREVIEW_MUTABLE_SEEDS {
            assert!(safe_relative_path(rel), "{rel}");
            assert!(limit > 0 && limit <= PREVIEW_SEED_MAX_BYTES, "{rel}");
            let ext = Path::new(rel).extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
            assert!(matches!(ext.as_str(), "ini" | "toml"), "unexpected mutable seed type: {rel}");
        }
        let allowlist = production_allowlist();
        assert_eq!(allowlist.len(), 1);
        let entry = &allowlist[0];
        assert_eq!(entry.files.len(), 261, "embedded preview manifest pins");
        assert_eq!(
            entry.files.iter().filter(|pin| SECOND_START_SEED_PATHS.contains(&pin.name.as_str())).count(),
            3,
            "only the three exact mutable seeds may accept changed bytes"
        );
        assert_eq!(
            entry.files.len() - SECOND_START_SEED_PATHS.len(),
            258,
            "all other pins stay strict size + SHA-256 (261 pins - 3 mutable seeds)"
        );
        assert!(SECOND_START_RUNTIME_PATHS.iter().all(|rel| !SECOND_START_SEED_PATHS.contains(rel)));
        let pinned: std::collections::BTreeSet<&str> = entry.files.iter().map(|pin| pin.name.as_str()).collect();
        for seed in SECOND_START_SEED_PATHS {
            assert!(pinned.contains(seed), "mutable seed must remain an allowlisted pin: {seed}");
        }
        for runtime in SECOND_START_RUNTIME_PATHS {
            assert!(!pinned.contains(runtime), "runtime data must not be an allowlisted/loadable pin: {runtime}");
        }
        assert!(pinned.contains("live/FairRaces.ini"), "FairRaces.ini stays an immutable pin");
        assert!(!SECOND_START_SEED_PATHS.contains(&"live/FairRaces.ini"));
    }

    #[test]
    fn second_start_accepts_runtime_files_and_changed_seeds_and_loads_host_once() {
        let _guard = TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_active_trainer(ActiveTrainer::Native);
        let (base, settings, allow, dir) = preview_fixture("second-start");

        // First start: pristine package loads only the verified host and delegates ASIs.
        let (out, runtime, loader) = startup_with_fs(&settings, &allow);
        assert!(matches!(out, GateOutcome::Loaded { .. }), "{out:?}");
        assert_eq!(runtime.active, ActiveTrainer::Kerosene);
        assert_eq!(loader.requests.len(), 1, "only the host may reach the library loader directly");
        assert_eq!(loader.requests[0].file_name, "ViceHook.dll");
        assert_eq!(loader.requests[0].sha256, sha256_hex(b"host"));

        // Second start: observed runtime files exist and the three exact seeds have user-changed bytes.
        let expected = write_second_session_files(&dir);
        let manifest_before = std::fs::read(dir.join(MANIFEST_FILE)).unwrap();
        let (out, runtime, loader) = startup_with_fs(&settings, &allow);
        assert!(matches!(out, GateOutcome::Loaded { .. }), "second start rejected valid runtime files/mutated seeds: {out:?}");
        assert_eq!(runtime.active, ActiveTrainer::Kerosene);
        assert_eq!(loader.requests.len(), 1, "host still loads once; ASIs remain delegated");
        assert_eq!(loader.requests[0].file_name, "ViceHook.dll");
        assert_eq!(loader.requests[0].size, 4);
        assert_eq!(loader.requests[0].sha256, sha256_hex(b"host"));
        assert!(loader.requests.iter().all(|request| {
            let name = request.entry_path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            name != "settings.ini" && name != "FairRaces.log" && !name.ends_with(".log") && !name.ends_with(".json")
        }));
        for (rel, bytes) in &expected {
            assert_eq!(&std::fs::read(dir.join(rel)).unwrap(), bytes, "runtime/seed file must not be rewritten: {rel}");
        }
        assert_eq!(std::fs::read(dir.join(MANIFEST_FILE)).unwrap(), manifest_before, "manifest must not be rewritten");
        let entry = &allow[0];
        for seed in SECOND_START_SEED_PATHS {
            let pin = entry.files.iter().find(|pin| pin.name == seed).unwrap();
            let bytes = &expected[seed];
            assert!(
                pin.sha256 != sha256_hex(bytes) || pin.size != bytes.len() as u64,
                "fixture must really change seed bytes: {seed}"
            );
        }
        set_active_trainer(ActiveTrainer::Native);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn preview_opt_outs_stay_zero_read_zero_loader_with_runtime_files_and_changed_seeds() {
        let _guard = TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_active_trainer(ActiveTrainer::Native);
        let (base, settings, allow, dir) = preview_fixture("preview-opt-out");
        let _ = write_second_session_files(&dir);
        let style = settings.with_file_name("menu_style.ini");

        for (choice, expected) in [("off", ActiveTrainer::Off), ("native", ActiveTrainer::Native)] {
            std::fs::write(&style, format!("trainer_choice = {choice}\n")).unwrap();
            let mut io = RecordingIo { reads: 0 };
            let mut loader = RecordingLoader::default();
            let mut recovery = RecordingRecovery::default();
            let (out, runtime) = apply_startup_settings_with(
                &settings,
                crate::title::BUILD,
                &allow,
                false,
                &mut io,
                &mut loader,
                &mut recovery,
            )
            .unwrap();
            assert!(matches!(out, GateOutcome::NotRequested { .. }), "{choice}: {out:?}");
            assert_eq!(runtime.active, expected);
            assert_eq!(io.reads, 0);
            assert_eq!(recovery.calls, 0);
            assert!(loader.requests.is_empty());
        }
        let _ = std::fs::remove_file(&style);
        let mut io = RecordingIo { reads: 0 };
        let mut loader = RecordingLoader::default();
        let mut recovery = RecordingRecovery::default();
        let (out, runtime) = apply_startup_settings_with(
            &settings,
            crate::title::BUILD,
            &allow,
            true,
            &mut io,
            &mut loader,
            &mut recovery,
        )
        .unwrap();
        assert!(matches!(out, GateOutcome::Disabled { .. }), "{out:?}");
        assert_eq!(runtime.active, ActiveTrainer::Off, "disabled Kerosene leaves active Off (no stock Native fallback)");
        assert_eq!(io.reads, 0);
        assert_eq!(recovery.calls, 0);
        assert!(loader.requests.is_empty());
        set_active_trainer(ActiveTrainer::Native);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn second_start_rejects_unknown_executable_tamper_oversize_and_missing_seed_cases() {
        let _guard = TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_active_trainer(ActiveTrainer::Native);
        let scenarios = [
            "unknown_file",
            "unknown_dll",
            "unknown_asi",
            "unknown_exe",
            "wrong_case_runtime",
            "new_dir",
            "tampered_immutable_ini",
            "tampered_host",
            "tampered_entry",
            "tampered_adjacent_asi",
            "runtime_as_dir",
            "oversize_runtime",
            "oversize_seed",
            "missing_seed",
        ];
        for scenario in scenarios {
            let (base, settings, allow, dir) = preview_fixture(&format!("reject-{scenario}"));
            // Every rejection case starts from the valid second-start state:
            // all 7 runtime files present and all 3 mutable seeds changed.
            let _ = write_second_session_files(&dir);
            match scenario {
                "unknown_file" => std::fs::write(dir.join("live/unknown.log"), b"unknown").unwrap(),
                "unknown_dll" => std::fs::write(dir.join("live/evil.dll"), b"not-a-real-dll").unwrap(),
                "unknown_asi" => std::fs::write(dir.join("live/Kerosene/evil.asi"), b"not-a-real-asi").unwrap(),
                "unknown_exe" => std::fs::write(dir.join("live/Kerosene/evil.exe"), b"not-a-real-exe").unwrap(),
                "wrong_case_runtime" => {
                    // Without the correctly-cased runtime file, a lowercase-only
                    // spelling must not match the exact-case allowance.
                    std::fs::remove_file(dir.join("live/FairRaces.log")).unwrap();
                    std::fs::write(dir.join("live/fairraces.log"), b"wrong case must not count").unwrap();
                }
                "new_dir" => std::fs::create_dir_all(dir.join("live/Kerosene/extra")).unwrap(),
                "tampered_immutable_ini" => flip_first_byte(&dir.join("live/FairRaces.ini")),
                "tampered_host" => flip_first_byte(&dir.join("live/ViceHook.dll")),
                "tampered_entry" => flip_first_byte(&dir.join("live/Kerosene.asi")),
                "tampered_adjacent_asi" => flip_first_byte(&dir.join("live/FairRaces.asi")),
                "runtime_as_dir" => {
                    std::fs::remove_file(dir.join("live/FairRaces.log")).unwrap();
                    std::fs::create_dir_all(dir.join("live/FairRaces.log")).unwrap();
                }
                "oversize_runtime" => make_oversized(&dir.join("live/FairRaces.log"), PREVIEW_RUNTIME_MAX_BYTES),
                "oversize_seed" => make_oversized(&dir.join("live/ViceHook.ini"), PREVIEW_SEED_MAX_BYTES),
                "missing_seed" => std::fs::remove_file(dir.join("live/ViceHook.ini")).unwrap(),
                _ => unreachable!(),
            }
            let (out, runtime, loader) = startup_with_fs(&settings, &allow);
            assert!(matches!(out, GateOutcome::Unavailable { .. }), "{scenario} must fail closed: {out:?}");
            assert_eq!(runtime.active, ActiveTrainer::Off, "{scenario}: unavailable Kerosene leaves active Off");
            assert!(loader.requests.is_empty(), "{scenario} reached loader: {:?}", loader.requests);
            let _ = std::fs::remove_dir_all(&base);
        }
        set_active_trainer(ActiveTrainer::Native);
    }

    #[cfg(windows)]
    #[test]
    fn preview_reparse_junctions_at_allowed_runtime_and_seed_paths_are_rejected() {
        let _guard = TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_active_trainer(ActiveTrainer::Native);
        for rel in ["live/Kerosene/state.ini", "live/ViceHook.ini"] {
            let (base, settings, allow, dir) = preview_fixture(&format!("junction-{}", rel.replace(['/', '.'], "-")));
            let outside = base.join("outside");
            std::fs::create_dir_all(&outside).unwrap();
            std::fs::write(outside.join("state.ini"), b"outside").unwrap();
            // Build with native separators: cmd.exe parses `live/...` as switches for mklink.
            let link = rel.split('/').fold(dir.clone(), |path, part| path.join(part));
            // Seed paths already exist as pinned files in the fixture; replace with the junction.
            if std::fs::symlink_metadata(&link).is_ok() {
                std::fs::remove_file(&link).unwrap();
            }
            if let Err(error) = try_junction_preview(&link, &outside) {
                let _ = std::fs::remove_dir_all(&base);
                panic!("could not create preview test junction for {rel}: {error}");
            }
            let (out, runtime, loader) = startup_with_fs(&settings, &allow);
            assert!(matches!(out, GateOutcome::Unavailable { .. }), "{rel} junction accepted: {out:?}");
            assert_eq!(runtime.active, ActiveTrainer::Off, "rejected junction Kerosene leaves active Off");
            assert!(loader.requests.is_empty(), "{rel} junction reached loader: {:?}", loader.requests);
            let _ = std::fs::remove_dir(&link);
            let _ = std::fs::remove_dir_all(&base);
        }
        set_active_trainer(ActiveTrainer::Native);
    }

    #[test]
    fn second_start_host_failure_fails_closed_without_asi_fallback() {
        let _guard = TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_active_trainer(ActiveTrainer::Native);
        let (base, settings, allow, dir) = preview_fixture("second-start-host-fail");
        let expected = write_second_session_files(&dir);
        let mut io = FsIo;
        let mut loader = RecordingLoader { fail: true, ..Default::default() };
        let mut recovery = FsRecovery;
        let (out, runtime) = apply_startup_settings_with(
            &settings,
            crate::title::BUILD,
            &allow,
            false,
            &mut io,
            &mut loader,
            &mut recovery,
        )
        .expect("settings under isolated root");
        assert!(matches!(out, GateOutcome::Unavailable { .. }), "host failure must fail closed: {out:?}");
        assert_eq!(runtime.active, ActiveTrainer::Off, "host failure Kerosene leaves active Off (no stock Native fallback)");
        assert_eq!(loader.requests.len(), 1, "only the failing host is attempted; no ASI fallback");
        assert_eq!(loader.requests[0].file_name, "ViceHook.dll");
        assert!(loader.requests.iter().all(|request| request.file_name != "Kerosene.asi" && request.file_name != "FairRaces.asi"));
        for (rel, bytes) in &expected {
            assert_eq!(&std::fs::read(dir.join(rel)).unwrap(), bytes, "failure must not rewrite runtime/seed files: {rel}");
        }
        set_active_trainer(ActiveTrainer::Native);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn empty_allowance_still_rejects_extra_runtime_files_for_public_scan_path() {
        let (base, _settings, _allow, dir) = preview_fixture("public-empty-allowance");
        let manifest = preview_test_manifest();
        std::fs::write(dir.join("live/FairRaces.log"), b"runtime").unwrap();
        let err = scan_and_match_tree_allowed(&dir, &manifest, true, &[]).unwrap_err();
        assert!(err.contains("file not in manifest pins"), "{err}");
        let err = scan_and_match_tree(&dir, &manifest, true).unwrap_err();
        assert!(err.contains("file not in manifest pins"), "strict scan must stay unchanged: {err}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn source_tree_validation_stays_strict_under_preview_cfg() {
        let (base, _settings, _allow, dir) = preview_fixture("source-strict");
        let manifest = preview_test_manifest();
        // Runtime extras are rejected by the strict source-tree/install path.
        std::fs::write(dir.join("live/FairRaces.log"), b"runtime").unwrap();
        let err = read_source_directory(&manifest, &dir).unwrap_err();
        assert!(err.contains("file not in manifest pins"), "{err}");
        std::fs::remove_file(dir.join("live/FairRaces.log")).unwrap();
        // A same-size changed mutable seed is still rejected by source validation.
        flip_first_byte(&dir.join("live/ViceHook.ini"));
        let err = read_source_directory(&manifest, &dir).unwrap_err();
        assert!(err.contains("SHA-256 mismatch for 'live/ViceHook.ini'"), "{err}");
        let _ = std::fs::remove_dir_all(&base);
    }

}
