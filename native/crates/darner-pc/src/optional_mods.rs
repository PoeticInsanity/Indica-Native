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
//! Startup (`panels::load`) resolves the persisted trainer choice through
//! [`apply_production_preference`] (recovery + gate + active-trainer apply) and
//! F10 changes apply through [`apply_menu_preference`]. With production
//! Kerosene unverified, Kerosene remains explicitly unavailable with a Native
//! fallback, Native activates Native, and Off activates Off (both trainers inert,
//! F4 remains the native FPS line); zero plugin reads/loads happen.
//!
//! Enabling Kerosene later (N6 gate) also requires its license/notice gate:
//! Kerosene 0.14.1-alpha is MIT (ACDevkit and contributors); SDL3,
//! THIRD-PARTY and ViceHook license/NOTICE texts must ship visibly before
//! any enablement. No Kerosene payload binaries or Indica Purple Haze art are
//! committed here.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

use darner_core::paths::Roots;

use crate::plugin_recovery;

pub const OPTIONAL_DIR: &str = "optional";
pub const MANIFEST_FILE: &str = "manifest.txt";
pub const MANIFEST_FORMAT: &str = "indica-optional-plugin-v1";
pub const KEROSENE_ID: &str = "kerosene";
pub const KEROSENE_VERSION: &str = "0.14.1-alpha";
pub const KEROSENE_CREDITS_GATE: &str =
    "Kerosene 0.14.1-alpha is MIT (ACDevkit and contributors); SDL3, THIRD-PARTY and ViceHook license/NOTICE gates must be satisfied before enabling";
pub const F4_VK: u8 = 0x73;
pub const DEFAULT_KEROSENE_MENU_KEY: u8 = F4_VK;

const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_FILES: usize = 16;
const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_REASON_CHARS: usize = 240;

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

/// Production allowlist: Kerosene stays unverified/unavailable offline.
pub fn production_allowlist() -> Vec<AllowlistEntry> {
    vec![AllowlistEntry::unverified(KEROSENE_ID, KEROSENE_VERSION)]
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
pub fn production_kerosene_gate() -> KeroseneGate {
    production_gate_for(KEROSENE_ID, crate::title::BUILD, &production_allowlist())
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
/// explicitly and falls back to the built-in Native trainer for this session
/// (`kerosene_available = false` plus the unavailable reason; never a silent
/// substitution and never an unverified load). Once a verified allowlist/gate
/// exists, Kerosene/Native/Off map directly to their backends.
pub fn resolve_trainer_runtime(preference: TrainerPreference, gate: &KeroseneGate) -> TrainerRuntime {
    match gate {
        KeroseneGate::Unavailable { reason } => {
            let active = match preference {
                TrainerPreference::Off => ActiveTrainer::Off,
                TrainerPreference::Native | TrainerPreference::Kerosene => ActiveTrainer::Native,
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

static ACTIVE_TRAINER: AtomicU8 = AtomicU8::new(1); // N3 production safe default: Native
static KEROSENE_MENU_KEY: AtomicU8 = AtomicU8::new(DEFAULT_KEROSENE_MENU_KEY);
static KEROSENE_UI_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Currently active trainer backend (production defaults to Native safe behavior).
pub fn active_trainer() -> ActiveTrainer {
    ActiveTrainer::from_code(ACTIVE_TRAINER.load(Ordering::Relaxed))
}

/// Applies a resolved runtime state; production currently resolves to Native
/// while Kerosene is unverified. Future verified activation can call this.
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
    KEROSENE_MENU_KEY.store(vk, Ordering::Relaxed);
}

/// Parse a preserved menu-key preference (`F1`..`F12`, decimal or 0x hex);
/// missing/invalid values fall back to F4, never silently rewritten on disk.
pub fn parse_menu_key(value: Option<&str>) -> u8 {
    let Some(text) = value.map(str::trim).filter(|s| !s.is_empty()) else {
        return DEFAULT_KEROSENE_MENU_KEY;
    };
    let upper = text.to_ascii_uppercase();
    if let Some(num) = upper.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
        if (1..=12).contains(&num) {
            return 0x70 + num - 1;
        }
        return DEFAULT_KEROSENE_MENU_KEY;
    }
    let parsed = if let Some(hex) = upper.strip_prefix("0X") {
        u8::from_str_radix(hex, 16).ok()
    } else {
        upper.parse::<u8>().ok()
    };
    parsed.filter(|vk| *vk != 0).unwrap_or(DEFAULT_KEROSENE_MENU_KEY)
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

/// Load the preserved menu-key preference into runtime state (read-only on disk).
pub fn load_menu_preferences(settings: &Path) {
    set_kerosene_menu_key(menu_key_from_settings_file(settings));
}

/// The isolated root owning `settings.ini` (`<root>/data/<build>/settings.ini`,
/// including the benchmark copy under `<root>/data/benchmark/settings.ini`).
pub fn roots_from_settings(settings: &Path) -> Option<Roots> {
    let root = settings.parent()?.parent()?.parent()?;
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
    NativeFpsLine,
    KeroseneMenu,
}

/// Route a trainer-related key. Kerosene active: its menu key (F4 default)
/// goes to the plugin menu once and suppresses the native FPS line; if the
/// user kept a custom Kerosene menu key, F4 stays the native FPS line.
/// Native active: F4 keeps native FPS line. Off: neither trainer active; F4
/// keeps native FPS line. F1 and TrueKeys/W/S are never routed here.
pub fn route_trainer_key(active: ActiveTrainer, vk: u8, kerosene_menu_key: u8, repeat: bool) -> KeyRoute {
    if repeat {
        return KeyRoute::None;
    }
    match active {
        ActiveTrainer::Kerosene => {
            if vk == kerosene_menu_key && vk != 0x70 && vk != 0x72 && vk != 0x76 && vk != 0x78 && vk != 0x79 {
                KeyRoute::KeroseneMenu
            } else if vk == F4_VK {
                KeyRoute::NativeFpsLine
            } else {
                KeyRoute::None
            }
        }
        ActiveTrainer::Native | ActiveTrainer::Off => {
            if vk == F4_VK {
                KeyRoute::NativeFpsLine
            } else {
                KeyRoute::None
            }
        }
    }
}

/// Invoked once by the F4/menu-key route when Kerosene is active. Production
/// Kerosene is unavailable, so this is never reached with an unverified plugin.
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

/// Injectable read seam used by the gate/tests to record every plugin-related
/// read without executing any plugin code.
pub trait PluginIo {
    fn read_limited(&mut self, path: &Path, max: u64) -> io::Result<Vec<u8>>;
    fn is_file(&self, path: &Path) -> bool;
}

#[derive(Default)]
pub struct FsIo;

impl PluginIo for FsIo {
    fn read_limited(&mut self, path: &Path, max: u64) -> io::Result<Vec<u8>> {
        let file = File::open(path)?;
        let mut bytes = Vec::new();
        file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "file exceeds size limit"));
        }
        Ok(bytes)
    }

    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }
}

/// Injectable loader seam. Production implementation calls the native loader
/// only after the gate verified an allowlisted package; tests record calls.
pub trait PluginLoader {
    fn load(&mut self, path: &Path) -> Result<(), u32>;
}

pub struct ProductionLoader;

impl PluginLoader for ProductionLoader {
    fn load(&mut self, path: &Path) -> Result<(), u32> {
        crate::mods::load_optional_library(path)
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

/// Relative-safe single filename: no separators, drive/root/prefix/parent,
/// hidden name, traversal, or alternate data stream.
pub fn safe_file_name(name: &str) -> bool {
    if !safe_piece(name, 160) || name == "." || name == ".." {
        return false;
    }
    let path = Path::new(name);
    let mut comps = path.components();
    matches!(comps.next(), Some(Component::Normal(_))) && comps.next().is_none()
}

pub fn safe_plugin_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
        && id != "."
        && id != ".."
}

fn is_hex_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn validate_files(files: &[PluginFilePin], entry: &str) -> Result<(), String> {
    if files.is_empty() || files.len() > MAX_FILES {
        return Err(format!("files count must be 1..={MAX_FILES}"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for pin in files {
        if !safe_file_name(&pin.name) {
            return Err(format!("unsafe or invalid filename '{}'", sanitize_reason(&pin.name)));
        }
        if !seen.insert(pin.name.as_str()) {
            return Err(format!("duplicate file pin '{}'", pin.name));
        }
        if pin.size == 0 || pin.size > MAX_FILE_BYTES {
            return Err(format!("invalid size for '{}'", pin.name));
        }
        if !is_hex_digest(&pin.sha256) {
            return Err(format!("invalid SHA-256 pin for '{}'", pin.name));
        }
    }
    if !safe_file_name(entry) || !seen.contains(entry) {
        return Err("entry must be one of the pinned files".to_owned());
    }
    Ok(())
}

pub(crate) fn validate_manifest_shape(manifest: &PluginManifest) -> Result<(), String> {
    if manifest.format != MANIFEST_FORMAT {
        return Err(format!("unsupported manifest format '{}'", sanitize_reason(&manifest.format)));
    }
    if !safe_plugin_id(&manifest.id) {
        return Err("invalid plugin id".to_owned());
    }
    if !safe_piece(&manifest.version, 64) || !safe_piece(&manifest.entry, 160) {
        return Err("invalid version or entry".to_owned());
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
    validate_files(&manifest.files, &manifest.entry)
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
    validate_files(&entry.files, &entry.entry)
}

fn same_files(a: &[PluginFilePin], b: &[PluginFilePin]) -> bool {
    let norm = |files: &[PluginFilePin]| -> BTreeMap<String, (u64, String)> {
        files.iter().map(|f| (f.name.clone(), (f.size, f.sha256.clone()))).collect()
    };
    norm(a) == norm(b)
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
    if let Err(why) = gate_store_health(roots) {
        return unavailable(&why);
    }
    let Ok(dir) = plugin_dir(roots, KEROSENE_ID) else {
        return unavailable("invalid optional plugin path");
    };
    let manifest_path = dir.join(MANIFEST_FILE);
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
    let optional_base = optional_root(roots);
    for pin in &entry.files {
        if !safe_file_name(&pin.name) {
            return unavailable("unsafe allowlist filename");
        }
        let path = dir.join(&pin.name);
        if path.parent() != Some(dir.as_path()) || !path.starts_with(&optional_base) {
            return unavailable("plugin file path escapes the isolated optional store");
        }
        if !io.is_file(&path) {
            return unavailable(&format!("pinned plugin file '{}' is missing", pin.name));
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
    match loader.load(&entry_path) {
        Ok(()) => GateOutcome::Loaded {
            plugin_id: entry.id.clone(),
            version: entry.version.clone(),
            entry: entry_path,
        },
        Err(code) => unavailable(&format!("verified plugin loader rejected entry (error {code})")),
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

/// Truthful runtime state for a gate outcome. Only a `Loaded` verified plugin
/// makes Kerosene active; `Disabled`/`Unavailable` stay explicit and fail closed
/// (Kerosene preference falls back to Native with `kerosene_available = false`;
/// Off remains Off).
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

/// Safe startup boundary: recover any interrupted store state under the
/// isolated root, run the production gate for the persisted preference, apply
/// the resolved active trainer, and log a sanitized outcome. With the current
/// unverified production allowlist a Kerosene preference returns `Unavailable`
/// before any manifest/binary read or loader call; Native/Off do no plugin IO.
/// `DARNER_NO_MODS=1` never loads and never activates Kerosene.
pub fn apply_production_preference(roots: &Roots, preference: TrainerPreference) -> (GateOutcome, TrainerRuntime) {
    if let Err(why) = recover_optional_store(roots) {
        tracing::warn!("optional mods: store recovery failed closed: {}", sanitize_reason(&why));
    }
    let outcome = evaluate_production(roots, preference);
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

/// Menu boundary: apply Native/Off immediately and keep unavailable Kerosene
/// explicitly fail-closed (no filesystem, manifest or loader call). A future
/// verified Kerosene load happens only at the startup boundary, so selecting it
/// here stays fail-closed (restart needed) rather than claiming an unloaded plugin.
pub fn apply_menu_preference(preference: TrainerPreference) -> TrainerRuntime {
    let gate = production_kerosene_gate();
    let runtime = match (preference, &gate) {
        (TrainerPreference::Kerosene, KeroseneGate::Verified { .. }) => resolve_trainer_runtime(
            preference,
            &KeroseneGate::unavailable("verified Kerosene is loaded at startup; restart required"),
        ),
        _ => resolve_trainer_runtime(preference, &gate),
    };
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

/// Pure Rust SHA-256 (no new dependency needed).
pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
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
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = data.to_vec();
    let bit_len = (msg.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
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
            h[i] = h[i].wrapping_add(vals[i]);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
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
    }

    struct RecordingLoader {
        calls: Rc<RefCell<Vec<PathBuf>>>,
        fail: bool,
    }

    impl PluginLoader for RecordingLoader {
        fn load(&mut self, path: &Path) -> Result<(), u32> {
            self.calls.borrow_mut().push(path.to_path_buf());
            if self.fail { Err(126) } else { Ok(()) }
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

    fn allowlist_for(m: &PluginManifest) -> AllowlistEntry {
        AllowlistEntry::verified(&m.id, &m.version, &m.guest_build, &m.proof, &m.entry, m.files.clone())
    }

    fn write_package(roots: &Roots, m: &PluginManifest, files: &[(&str, &[u8])]) {
        let dir = plugin_dir(roots, &m.id).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(MANIFEST_FILE), render_manifest(m).unwrap()).unwrap();
        for (name, bytes) in files {
            fs::write(dir.join(name), bytes).unwrap();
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
        assert!(plugin_dir(&Roots::at(std::env::temp_dir().join("x")).unwrap(), "../x").is_err());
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
        assert_eq!(runtime.active, ActiveTrainer::Native);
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
        assert_eq!(parse_menu_key(None), F4_VK);
        assert_eq!(parse_menu_key(Some("F8")), 0x77);
        assert_eq!(parse_menu_key(Some("0x77")), 0x77);
        assert_eq!(parse_menu_key(Some("garbage")), F4_VK);
        assert_eq!(menu_key_from_menu_style("kerosene_menu_key = F8\n"), 0x77);
        assert_eq!(menu_key_from_menu_style("other = 1\n"), F4_VK);

        assert!(builtin_trainer_enabled(ActiveTrainer::Native));
        assert!(!builtin_trainer_enabled(ActiveTrainer::Kerosene));
        assert!(!builtin_trainer_enabled(ActiveTrainer::Off));

        // Kerosene active: F4 routes to Kerosene menu once, never native FPS line.
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, F4_VK, F4_VK, false), KeyRoute::KeroseneMenu);
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, F4_VK, F4_VK, true), KeyRoute::None);
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, 0x77, F4_VK, false), KeyRoute::None);
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, 0x70, F4_VK, false), KeyRoute::None);
        // Preserved custom menu_key: F8 routes Kerosene menu; F4 remains native FPS line.
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, 0x77, 0x77, false), KeyRoute::KeroseneMenu);
        assert_eq!(route_trainer_key(ActiveTrainer::Kerosene, F4_VK, 0x77, false), KeyRoute::NativeFpsLine);
        // Native active: Kerosene never loaded, F4 keeps native FPS line.
        assert_eq!(route_trainer_key(ActiveTrainer::Native, F4_VK, F4_VK, false), KeyRoute::NativeFpsLine);
        assert_eq!(route_trainer_key(ActiveTrainer::Native, 0x77, 0x77, false), KeyRoute::None);
        // Off active: neither trainer active, F4 native line documented default; F1 reaches native menu path.
        assert_eq!(route_trainer_key(ActiveTrainer::Off, F4_VK, F4_VK, false), KeyRoute::NativeFpsLine);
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
        // Verified gate maps all three preferences; unavailable keeps explicit safe Native behavior.
        let verified = KeroseneGate::Verified { plugin_id: KEROSENE_ID.to_owned(), version: KEROSENE_VERSION.to_owned() };
        assert_eq!(resolve_trainer_runtime(TrainerPreference::Kerosene, &verified).active, ActiveTrainer::Kerosene);
        assert_eq!(resolve_trainer_runtime(TrainerPreference::Native, &verified).active, ActiveTrainer::Native);
        assert_eq!(resolve_trainer_runtime(TrainerPreference::Off, &verified).active, ActiveTrainer::Off);
        let unavailable = KeroseneGate::unavailable("not verified");
        let kerosene_off = resolve_trainer_runtime(TrainerPreference::Kerosene, &unavailable);
        assert_eq!(kerosene_off.active, ActiveTrainer::Native);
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

    static TEST_ACTIVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
        assert_eq!(kerosene.active, ActiveTrainer::Native);
        assert!(!kerosene.kerosene_available);
        assert!(kerosene.unavailable_reason.is_some());
        assert_eq!(active_trainer(), ActiveTrainer::Native);

        // Outcome mapping: only a Loaded verified plugin makes Kerosene active.
        let loaded = GateOutcome::Loaded {
            plugin_id: KEROSENE_ID.to_owned(),
            version: KEROSENE_VERSION.to_owned(),
            entry: PathBuf::from("plugin.asi"),
        };
        assert_eq!(runtime_for_outcome(TrainerPreference::Kerosene, &loaded).active, ActiveTrainer::Kerosene);
        let unavailable = GateOutcome::Unavailable { reason: "not verified".to_owned() };
        assert_eq!(runtime_for_outcome(TrainerPreference::Kerosene, &unavailable).active, ActiveTrainer::Native);
        assert_eq!(runtime_for_outcome(TrainerPreference::Off, &unavailable).active, ActiveTrainer::Off);
        let disabled = GateOutcome::Disabled { reason: "DARNER_NO_MODS=1 opt-out".to_owned() };
        assert_eq!(runtime_for_outcome(TrainerPreference::Kerosene, &disabled).active, ActiveTrainer::Native);
        assert_eq!(runtime_for_outcome(TrainerPreference::Off, &disabled).active, ActiveTrainer::Off);
        set_active_trainer(ActiveTrainer::Native);
    }

    #[test]
    fn startup_preference_wiring_resolves_root_and_keeps_kerosene_unavailable() {
        let _guard = TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (base, roots) = temp_root("startup-wire");
        let settings = roots.data_dir().join(crate::title::BUILD).join("settings.ini");
        fs::create_dir_all(settings.parent().unwrap()).unwrap();
        fs::create_dir_all(roots.config_dir()).unwrap();
        fs::write(settings.parent().unwrap().join("menu_style.ini"), "trainer_choice = off\nkerosene_menu_key = F8\n").unwrap();
        assert_eq!(roots_from_settings(&settings), Some(roots.clone()));
        assert_eq!(trainer_preference_from_settings_file(&settings), TrainerPreference::Off);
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
        assert_eq!(kerosene_runtime.active, ActiveTrainer::Native);
        assert!(!kerosene_runtime.kerosene_available && kerosene_runtime.unavailable_reason.is_some());
        assert_eq!(active_trainer(), ActiveTrainer::Native);
        let (native_out, native_runtime) = apply_production_preference(&roots, TrainerPreference::Native);
        assert!(matches!(native_out, GateOutcome::NotRequested { preference: TrainerPreference::Native } | GateOutcome::Disabled { .. }));
        assert_eq!(native_runtime.active, ActiveTrainer::Native);
        set_active_trainer(ActiveTrainer::Native);
        let _ = fs::remove_dir_all(&base);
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
}
