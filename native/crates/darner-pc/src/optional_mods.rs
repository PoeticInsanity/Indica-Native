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
//! fallback, Native activates Native, and Off activates Off (both trainers inert).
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
//! any verified enablement. The optional loader route now uses the
//! handle-locked verified helper in `mods` (restrictive-sharing handle held
//! across restricted `LoadLibraryExW` plus post-load module path/file identity
//! checks); parent-directory rename/ACL residuals, Authenticode, the multi-file
//! Kerosene/ViceHook host chain and live load verification remain future gates.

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
#[cfg(test)]
pub(crate) static TEST_ACTIVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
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

/// Load the preserved menu-key preference into runtime state (read-only on disk).
pub fn load_menu_preferences(settings: &Path) {
    set_kerosene_menu_key(menu_key_from_settings_file(settings));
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
fn metadata_is_reparse(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn metadata_is_reparse(meta: &std::fs::Metadata) -> bool {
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
/// root containing the published store, and `entry_path` is the published
/// entry under `file_name` with the verified manifest `size` and `sha256`.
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
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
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

fn validate_files(files: &[PluginFilePin], entry: &str) -> Result<(), String> {
    if files.is_empty() || files.len() > MAX_FILES {
        return Err(format!("files count must be 1..={MAX_FILES}"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for pin in files {
        if !safe_file_name(&pin.name) {
            return Err(format!("unsafe or invalid filename '{}'", sanitize_reason(&pin.name)));
        }
        // Case-insensitive dedup: Windows folders treat Helper.dll and helper.dll
        // as the same file, so pins must not alias each other.
        if !seen.insert(pin.name.to_ascii_lowercase()) {
            return Err(format!("duplicate file pin '{}'", pin.name));
        }
        if pin.size == 0 || pin.size > MAX_FILE_BYTES {
            return Err(format!("invalid size for '{}'", pin.name));
        }
        if !is_hex_digest(&pin.sha256) {
            return Err(format!("invalid SHA-256 pin for '{}'", pin.name));
        }
    }
    if !safe_file_name(entry) || !files.iter().any(|p| p.name == entry) {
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
/// which is checked); no extra/alias entries, subdirectories, symlinks or
/// junctions are accepted. The manifest is always supplied explicitly.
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
    let mut seen = std::collections::BTreeSet::new();
    let mut entries_seen = 0usize;
    let mut io = FsIo;
    for entry in std::fs::read_dir(root).map_err(|_| "package source directory could not be listed".to_owned())? {
        let entry = entry.map_err(|_| "package source directory entry could not be read".to_owned())?;
        entries_seen += 1;
        if entries_seen > MAX_FILES + 1 {
            return Err("package source directory has too many entries".to_owned());
        }
        let raw = entry.file_name();
        let name = raw.to_str().ok_or_else(|| "package source directory has a non-UTF-8 filename".to_owned())?;
        let path = entry.path();
        let file_meta = std::fs::symlink_metadata(&path).map_err(|_| "package source entry could not be inspected".to_owned())?;
        if metadata_is_reparse(&file_meta) || !file_meta.is_file() {
            return Err(format!("package source entry '{}' is not a regular file", sanitize_reason(name)));
        }
        if name == MANIFEST_FILE {
            // Optional manifest copy in the directory must match the explicit
            // manifest argument exactly (parsed shape, pins and proof).
            let bytes = io.read_limited(&path, MAX_MANIFEST_BYTES).map_err(|_| "package source manifest.txt could not be read within bounds".to_owned())?;
            let text = String::from_utf8(bytes).map_err(|_| "package source manifest.txt is not valid UTF-8".to_owned())?;
            let parsed = parse_manifest(&text).map_err(|why| format!("package source manifest.txt is invalid: {why}"))?;
            if parsed != *manifest {
                return Err("package source manifest.txt does not match the supplied manifest".to_owned());
            }
            continue;
        }
        if !manifest.files.iter().any(|pin| pin.name == name) {
            return Err(format!("unexpected file or case alias '{}' in package source directory", sanitize_reason(name)));
        }
        if !seen.insert(name.to_owned()) {
            return Err(format!("duplicate source entry '{}'", sanitize_reason(name)));
        }
    }
    if seen.len() != manifest.files.len() {
        return Err("package source directory file set does not match manifest pins".to_owned());
    }
    let mut files = BTreeMap::new();
    for pin in &manifest.files {
        let path = root.join(&pin.name);
        if path.parent() != Some(root) {
            return Err(format!("package source path escapes source root for '{}'", pin.name));
        }
        let len = source_regular_file(&path, root, &pin.name)?;
        if len != pin.size {
            return Err(format!("package size mismatch for '{}'", pin.name));
        }
        let bytes = io.read_limited(&path, pin.size).map_err(|_| format!("package source file '{}' could not be read within bounds", pin.name))?;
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
    for pin in &entry.files {
        if !safe_file_name(&pin.name) {
            return unavailable("unsafe allowlist filename");
        }
        let path = dir.join(&pin.name);
        if path.parent() != Some(dir.as_path()) || !path.starts_with(&optional_base) {
            return unavailable("plugin file path escapes the isolated optional store");
        }
        if let Err(why) = io.verify_contained(&path, &optional_base) {
            return unavailable(&format!("unsafe pinned plugin path '{}': {why}", pin.name));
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
    let Some(entry_pin) = entry.files.iter().find(|pin| pin.name == entry.entry) else {
        return unavailable("allowlisted entry pin is missing");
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
    let request = PluginLoadRequest {
        containment_root: roots.root().to_path_buf(),
        entry_path: entry_path.clone(),
        file_name: entry.entry.clone(),
        size: entry_pin.size,
        sha256: entry_pin.sha256.clone(),
    };
    match loader.load(&request) {
        Ok(()) => GateOutcome::Loaded {
            plugin_id: entry.id.clone(),
            version: entry.version.clone(),
            entry: entry_path,
        },
        Err(why) => unavailable(&format!("verified plugin loader rejected entry: {why}")),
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

/// Pure menu-boundary resolution honoring DARNER_NO_MODS and keeping a future
/// verified Kerosene selection fail-closed until a verified startup load.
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
/// Kerosene explicitly fail-closed (no filesystem, manifest or loader call).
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
            (TrainerPreference::Kerosene, &production[..], false, ActiveTrainer::Native),
            (TrainerPreference::Kerosene, &verified[..], true, ActiveTrainer::Native),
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
        for (pref, expected) in [(TrainerPreference::Off, ActiveTrainer::Off), (TrainerPreference::Native, ActiveTrainer::Native), (TrainerPreference::Kerosene, ActiveTrainer::Native)] {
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
        assert_eq!(kerosene_opt_out.active, ActiveTrainer::Native);
        assert!(!kerosene_opt_out.kerosene_available);
        assert!(kerosene_opt_out.unavailable_reason.as_deref().is_some_and(|r| r.contains("DARNER_NO_MODS=1 opt-out")));
        assert_eq!(menu_runtime_for(TrainerPreference::Off, true, &verified).active, ActiveTrainer::Off);
        assert_eq!(menu_runtime_for(TrainerPreference::Native, true, &verified).active, ActiveTrainer::Native);
        assert!(!menu_runtime_for(TrainerPreference::Off, true, &verified).kerosene_available);
        // Future verified menu selection without opt-out stays fail-closed until startup load.
        let verified_menu = menu_runtime_for(TrainerPreference::Kerosene, false, &verified);
        assert_eq!(verified_menu.active, ActiveTrainer::Native);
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
            fs::write(root.join(file), bytes).unwrap();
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
        let pairs = synthetic_non_executable_files("v1");
        let file_slices: Vec<(&str, &[u8])> = pairs.iter().map(|(n, b)| (*n, b.as_slice())).collect();
        let map = owned_files(&file_slices);
        let m1 = synthetic_manifest(KEROSENE_ID, &file_slices, "entry.bin");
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
}
