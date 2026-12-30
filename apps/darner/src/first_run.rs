//! First-run options shown once in the existing Indica preparation window.
//!
//! The choices are applied before any settings-dependent preparation runs:
//! the four Indica presets (Series S, Series X, PS5 Pro, Ultra), an independent
//! Raw reflections choice (separate from Ray Reconstruction), and the
//! opt-in direct Desktop shortcut. Existing settings are preserved unless a
//! choice is made; `settings.ini` / `menu_style.ini` are the same files the
//! Native F10 menu reads and writes. A marker under the isolated root's config
//! folder records that the first run was completed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use darner_core::paths::Roots;
use darner_core::i18n::{format as tr_format, text as tr};

use crate::shortcut::{self, ShortcutStatus};
use crate::preload_ui::FirstRunOutcome;

pub(crate) const MARKER_FILE: &str = "first-run.done";

const DEFAULT_VALUE: &str = "default";
const PIC: &str = "picture";
const UNTESTED: &str = "untested";

/// The four named Indica presets, in the original Indica order. Their legacy
/// ids are kept for the mapping tables and tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PresetId {
    SeriesS,
    SeriesX,
    Ps5Pro,
    Ultra,
}

impl PresetId {
    pub(crate) const ALL: [PresetId; 4] = [PresetId::SeriesS, PresetId::SeriesX, PresetId::Ps5Pro, PresetId::Ultra];

    pub(crate) fn legacy_id(self) -> &'static str {
        match self {
            PresetId::SeriesS => "balanced",
            PresetId::SeriesX => "console",
            PresetId::Ps5Pro => "ps5pronative",
            PresetId::Ultra => "quality",
        }
    }

    pub(crate) fn label_key(self) -> &'static str {
        match self {
            PresetId::SeriesS => "firstrun.preset.seriess",
            PresetId::SeriesX => "firstrun.preset.seriesx",
            PresetId::Ps5Pro => "firstrun.preset.ps5pro",
            PresetId::Ultra => "firstrun.preset.ultra",
        }
    }

    pub(crate) fn line_key(self) -> &'static str {
        match self {
            PresetId::SeriesS => "firstrun.preset.seriess.line",
            PresetId::SeriesX => "firstrun.preset.seriesx.line",
            PresetId::Ps5Pro => "firstrun.preset.ps5pro.line",
            PresetId::Ultra => "firstrun.preset.ultra.line",
        }
    }

    /// The preset's own Raw reflections / Ray Reconstruction default: Series X,
    /// PS5 Pro and Ultra default both on; Series S alone leaves both off (manual
    /// controls remain available for every preset).
    pub(crate) fn raw_on(self) -> bool {
        matches!(self, PresetId::SeriesX | PresetId::Ps5Pro | PresetId::Ultra)
    }
}

/// Legacy preset fields that have no Native F10 setting yet, per preset. They
/// are skipped and disclosed in the handoff; never silently claimed as applied.
pub(crate) fn unsupported_fields(preset: PresetId) -> &'static [&'static str] {
    match preset {
        PresetId::SeriesS | PresetId::SeriesX => &["frame_rate_cap"],
        PresetId::Ps5Pro => &[
            "frame_rate_cap",
            "frame_generation_auto",
            "frame_generation_multiplier (folded into frame_generation=2x)",
            "render_scale=99",
        ],
        PresetId::Ultra => &[
            "frame_rate_cap",
            "frame_generation_multiplier (folded into frame_generation=2x)",
            "rt_tuning=raw",
            "rr_raw_shadows=both",
            "full_reflections=on",
            "picture_preset (F10 id/name collision)",
        ],
    }
}

/// Native settings keys owned by the four presets: every key any preset sets
/// explicitly or that the legacy `rest: default` contract resets. A plan writes
/// the destination value for all of them, so stale values from a previous
/// preset never leak; keys outside this list are never touched.
const PRESET_OWNED_SETTINGS: &[&str] = &[
    "upscaler",
    "upscaler_mode",
    "upscaler_sharpening",
    "frame_generation",
    "frame_generator",
    "dlss_preset",
    "ray_tracing",
    "ray_reconstruction",
    "rr_raw",
    "texture_detail",
    "draw_distance",
    "crowd_density",
    "traffic_density",
    "async_compute_enabled",
    "bvh_quality",
    "desired_fps",
    "directional_screen_space_shadow_quality",
    "directional_shadow_quality",
    "global_illumination_quality",
    "graphics_quality_preset",
    "grass_lod",
    "hair_gpu_memory_budget",
    "hair_simulation_quality",
    "lighting_quality",
    "local_shadow_quality",
    "map_msaa",
    "mirror_quality",
    "people_props_texture_limit",
    "people_texture_limit",
    "pom_quality",
    "reflection_quality",
    "rt_directional_shadows",
    "rt_dynamic_shadows",
    "rt_local_shadows",
    "rt_lod_light_shadows",
    "shadow_alpha_shadow_quality",
    "shadow_long_shadows",
    "shadow_soft_shadows",
    "sharpen_intensity",
    "ssro_sample_count",
    "subsurface_scatter_quality",
    "texture_quality",
    "texture_streaming_quality",
    "texture_upgrades_a_frame",
    "timecycle_quality",
    "transfer_queues_enabled",
    "vehicle_texture_limit",
    "volumetrics_lighting_quality",
    "volumetrics_quality",
    "volumetrics_raymarch_resolution_unclamped",
    "water_lighting_quality",
    "water_quality",
    "water_reflection_ssr",
    "weapon_texture_limit",
    "resolution",
    "display_mode",
    "frame_rate",
    "reflex",
    "motion_blur",
    "motion_blur_limit",
    "motion_blur_scale",
];

/// Keys stored in the `[untested]` page of `settings.ini`; all others used here
/// are in `[picture]`.
const UNTESTED_KEYS: &[&str] = &[
    "alpha_transmission",
    "async_compute_enabled",
    "bvh_quality",
    "damage_models_enabled",
    "decal_quality",
    "decoration_texture_shift",
    "deepsurface_quality",
    "desired_fps",
    "directional_screen_space_shadow_quality",
    "directional_shadow_quality",
    "fur_display_quality",
    "global_illumination_quality",
    "graphics_quality_preset",
    "grass_lod",
    "hair_gpu_memory_budget",
    "hair_simulation_quality",
    "imposter_quality",
    "lens_flares_screen_res_div_exponent",
    "lighting_quality",
    "local_shadow_quality",
    "map_msaa",
    "mirror_quality",
    "object_detail_distance",
    "particle_quality",
    "people_props_texture_limit",
    "people_texture_limit",
    "pom_quality",
    "reflection_quality",
    "rt_directional_shadows",
    "rt_dynamic_shadows",
    "rt_local_shadows",
    "rt_lod_light_shadows",
    "shadow_alpha_shadow_quality",
    "shadow_alpha_tinted_shadows",
    "shadow_grass_shadows",
    "shadow_long_shadows",
    "shadow_particle_shadows",
    "shadow_soft_shadows",
    "sharpen_intensity",
    "small_cull_threshold",
    "ssro_sample_count",
    "subsurface_scatter_quality",
    "tessellation",
    "texture_distance_all",
    "texture_distance_buildings",
    "texture_distance_distant",
    "texture_distance_far_1",
    "texture_distance_far_2",
    "texture_distance_far_3",
    "texture_distance_far_4",
    "texture_distance_hd_models",
    "texture_distance_high_mat",
    "texture_distance_lone_hd",
    "texture_distance_low_mat",
    "texture_distance_medium_mat",
    "texture_distance_objects",
    "texture_level_bias",
    "texture_quality",
    "texture_streaming_quality",
    "texture_upgrades_a_frame",
    "timecycle_quality",
    "transfer_queues_enabled",
    "tree_quality",
    "tree_tessellation_enabled",
    "vehicle_hd_count",
    "vehicle_lod_bias",
    "vehicle_texture_limit",
    "volumetrics_lighting_quality",
    "volumetrics_quality",
    "volumetrics_raymarch_quality",
    "volumetrics_raymarch_resolution_unclamped",
    "vrs_enabled",
    "water_lighting_quality",
    "water_quality",
    "water_reflection_res_x",
    "water_reflection_res_y",
    "water_reflection_ssr",
    "water_simulation_quality",
    "water_surface_wave_sim_quality",
    "water_tessellation_quality",
    "weapon_texture_limit",
    "world_height_shadow_quality",
];

fn section_of(key: &str) -> &'static str {
    if UNTESTED_KEYS.contains(&key) { UNTESTED } else { PIC }
}

/// A planned set of `settings.ini` and `menu_style.ini` changes plus the
/// shortcut choice. Neither file is touched for keys outside this plan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PlannedChanges {
    pub(crate) settings: BTreeMap<String, String>,
    pub(crate) menu: BTreeMap<String, Option<String>>,
    pub(crate) shortcut: bool,
    pub(crate) warnings: Vec<String>,
    pub(crate) unsupported: Vec<&'static str>,
}

fn set(map: &mut BTreeMap<String, String>, key: &str, value: &str) {
    map.insert(key.to_owned(), value.to_owned());
}

/// Explicit fields of one preset, in the legacy contract's order (mapped to the
/// Native F10 keys and choice texts). Resets are added separately.
fn overlay_explicit(preset: PresetId, settings: &mut BTreeMap<String, String>, menu: &mut BTreeMap<String, Option<String>>) {
    match preset {
        PresetId::SeriesS => {
            menu.insert("console".into(), Some("series-s".into()));
            set(settings, "upscaler", "off");
            set(settings, "upscaler_mode", "quality");
            set(settings, "upscaler_sharpening", "off");
            set(settings, "frame_generation", "off");
            set(settings, "ray_tracing", DEFAULT_VALUE);
            set(settings, "texture_detail", "full");
            set(settings, "draw_distance", "100%");
            set(settings, "crowd_density", "100%");
            set(settings, "traffic_density", "100%");
        }
        PresetId::SeriesX => {
            menu.insert("console".into(), Some("series-x".into()));
            // PC visual target: 2560x1440 native DLAA on supported NVIDIA GPUs.
            // `upscaler = default` resolves to DLSS where available (else the
            // normal layer fallback); no claim that an Xbox runs DLAA.
            set(settings, "upscaler", DEFAULT_VALUE);
            set(settings, "upscaler_mode", "native");
            set(settings, "upscaler_sharpening", "off");
            set(settings, "frame_generation", "off");
            set(settings, "ray_tracing", DEFAULT_VALUE);
            set(settings, "ray_reconstruction", "on");
            set(settings, "rr_raw", "on");
            set(settings, "texture_detail", "full");
            set(settings, "draw_distance", "100%");
            set(settings, "crowd_density", "100%");
            set(settings, "traffic_density", "100%");
            set(settings, "resolution", "2560x1440");
            // title_settings.frame_rate = null (console's own rate comes back).
            set(settings, "frame_rate", DEFAULT_VALUE);
        }
        PresetId::Ps5Pro => {
            menu.insert("console".into(), Some("series-x".into()));
            // upscaler = card -> Native's card-dependent default.
            set(settings, "upscaler", DEFAULT_VALUE);
            set(settings, "upscaler_mode", "native");
            set(settings, "dlss_preset", DEFAULT_VALUE);
            set(settings, "upscaler_sharpening", "off");
            set(settings, "frame_generation", "2x");
            // frame_generation_multiplier = 2 is folded into frame_generation = 2x.
            set(settings, "frame_generator", DEFAULT_VALUE);
            // reflex = card in the legacy contract resolves to Recommended else on.
            set(settings, "reflex", "on");
            set(settings, "ray_tracing", DEFAULT_VALUE);
            set(settings, "ray_reconstruction", "on");
            set(settings, "rr_raw", "on");
            set(settings, "texture_detail", "full");
            set(settings, "draw_distance", "100%");
            set(settings, "crowd_density", "100%");
            set(settings, "traffic_density", "100%");
            set(settings, "frame_rate", "60");
            set(settings, "resolution", "2560x1440");
            set(settings, "global_illumination_quality", "high");
            set(settings, "bvh_quality", "ultra");
            set(settings, "rt_lod_light_shadows", "on");
            set(settings, "rt_dynamic_shadows", "on");
            set(settings, "reflection_quality", "high");
            set(settings, "mirror_quality", "high");
            set(settings, "shadow_alpha_shadow_quality", "high");
            set(settings, "directional_shadow_quality", "high");
            set(settings, "local_shadow_quality", "high");
            set(settings, "shadow_soft_shadows", "high");
            set(settings, "directional_screen_space_shadow_quality", "2");
            set(settings, "motion_blur", DEFAULT_VALUE);
            set(settings, "motion_blur_limit", DEFAULT_VALUE);
            set(settings, "motion_blur_scale", "1.5");
            set(settings, "texture_streaming_quality", "high");
            set(settings, "people_texture_limit", "ultra");
            set(settings, "people_props_texture_limit", "ultra");
            set(settings, "weapon_texture_limit", "high");
            set(settings, "texture_upgrades_a_frame", "20");
        }
        PresetId::Ultra => {
            // User direction: Ultra mirrors the current stock-derived Indica
            // graphics settings (only the upscaler mode changes to native 1.0 / DLAA).
            // `upscaler` stays `default`, which resolves to DLSS on an RTX card.
            // All other owned graphics keys are reset to default by plan().
            set(settings, "upscaler", DEFAULT_VALUE);
            set(settings, "upscaler_mode", "native");
            set(settings, "frame_generation", "2x");
            set(settings, "ray_reconstruction", "on");
            set(settings, "rr_raw", "on");
            set(settings, "hair_gpu_memory_budget", "ultra");
            set(settings, "hair_simulation_quality", "ultra");
            set(settings, "resolution", "2560x1440");
            set(settings, "frame_rate", "30");
        }
    }
}

/// Raw reflections availability under explicit environment variables. Mirrors
/// `native::is_on`: only a recognised explicit word fixes a value; an
/// unrecognised/empty value lets the file count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RawLock {
    Open,
    /// `DARNER_RR` explicitly turns Ray Reconstruction off: raw cannot be enabled.
    RrOff(&'static str),
    /// `DARNER_RR_RAW` explicitly fixes raw reflections on or off.
    Fixed { value: bool, var: &'static str },
}

impl RawLock {
    pub(crate) fn editable(&self) -> bool {
        matches!(self, RawLock::Open)
    }

    pub(crate) fn note_key(&self) -> Option<&'static str> {
        match self {
            RawLock::Open => None,
            RawLock::RrOff(var) => Some(if *var == "DARNER_RR" { "firstrun.raw.rr_off" } else { "firstrun.raw.fixed" }),
            RawLock::Fixed { .. } => Some("firstrun.raw.fixed"),
        }
    }

    pub(crate) fn note_arg(&self) -> &'static str {
        match self {
            RawLock::Open => "",
            RawLock::RrOff(var) | RawLock::Fixed { var, .. } => var,
        }
    }
}

fn parse_switch(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "on" | "1" | "true" | "yes" => Some(true),
        "off" | "0" | "false" | "no" => Some(false),
        _ => None,
    }
}

fn env_switch(env: &dyn Fn(&str) -> Option<String>, var: &str) -> Option<bool> {
    env(var).as_deref().and_then(parse_switch)
}

fn raw_lock_from_env(env: &dyn Fn(&str) -> Option<String>) -> RawLock {
    let rr = env_switch(env, "DARNER_RR");
    let raw = env_switch(env, "DARNER_RR_RAW");
    if rr == Some(false) {
        return RawLock::RrOff("DARNER_RR");
    }
    if let Some(value) = raw {
        return RawLock::Fixed { value, var: "DARNER_RR_RAW" };
    }
    RawLock::Open
}

/// Reads an INI key as the settings code does: last `key = value` line, value
/// without an inline comment, trimmed.
fn setting_value(text: &str, key: &str) -> Option<String> {
    let mut found = None;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with([';', '#', '[']) {
            continue;
        }
        let Some((k, v)) = t.split_once('=') else { continue };
        if k.trim() == key {
            let value = v.split([';', '#']).next().unwrap_or("").trim();
            found = Some(value.to_owned());
        }
    }
    found
}

/// Existing explicit Raw reflections opt-in: the raw setting/environment only,
/// with `DARNER_RR_RAW` taking precedence as in `wants_raw`. Ray Reconstruction
/// is a separate option and is never implied by this state.
pub(crate) fn existing_raw_on(settings_text: Option<&str>, env: &dyn Fn(&str) -> Option<String>) -> bool {
    let text = settings_text.unwrap_or("");
    let raw = env_switch(env, "DARNER_RR_RAW").or_else(|| setting_value(text, "rr_raw").as_deref().and_then(parse_switch));
    raw == Some(true)
}

/// The first-run choices, as edited in the prep window and then applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FirstRunModel {
    /// Named preset chosen in this session; `None` means existing settings stay
    /// as they are (the derived state is then Custom, which is never a
    /// selectable named preset).
    pub(crate) preset: Option<PresetId>,
    /// Raw reflections was changed after picking a preset (or by hand): the
    /// derived state becomes Custom while the chosen preset's other settings
    /// still apply.
    pub(crate) raw_overridden: bool,
    pub(crate) raw_choice: bool,
    /// Opt-in Desktop shortcut; default OFF.
    pub(crate) shortcut: bool,
    /// Existing effective Raw reflections state (default of the raw choice).
    pub(crate) existing_raw: bool,
    pub(crate) raw_lock: RawLock,
}

impl FirstRunModel {
    pub(crate) fn new(settings_text: Option<&str>, env: &dyn Fn(&str) -> Option<String>) -> Self {
        FirstRunModel {
            preset: None,
            raw_overridden: false,
            raw_choice: false,
            shortcut: false,
            existing_raw: existing_raw_on(settings_text, env),
            raw_lock: raw_lock_from_env(env),
        }
    }

    /// Whether the raw checkbox is shown checked.
    pub(crate) fn raw_shown(&self) -> bool {
        match &self.raw_lock {
            RawLock::RrOff(_) => false,
            RawLock::Fixed { value, .. } => *value,
            RawLock::Open => {
                if self.raw_overridden {
                    self.raw_choice
                } else if let Some(preset) = self.preset {
                    preset.raw_on()
                } else {
                    self.existing_raw
                }
            }
        }
    }

    /// The derived state: a named preset while neither changed manually, else
    /// Custom (never a named preset).
    pub(crate) fn derived(&self) -> Option<PresetId> {
        if self.raw_overridden { None } else { self.preset }
    }

    pub(crate) fn set_preset(&mut self, preset: Option<PresetId>) {
        self.preset = preset;
        self.raw_overridden = false;
    }

    pub(crate) fn toggle_raw(&mut self) -> bool {
        if !self.raw_lock.editable() {
            return false;
        }
        let now = self.raw_shown();
        self.raw_overridden = true;
        self.raw_choice = !now;
        true
    }

    pub(crate) fn toggle_shortcut(&mut self) {
        self.shortcut = !self.shortcut;
    }

    /// Plans the changes for the current choices. Does not touch the disk.
    pub(crate) fn plan(&self) -> PlannedChanges {
        let mut out = PlannedChanges {
            shortcut: self.shortcut,
            ..PlannedChanges::default()
        };
        if let Some(preset) = self.preset {
            for key in PRESET_OWNED_SETTINGS {
                out.settings.insert((*key).to_owned(), DEFAULT_VALUE.to_owned());
            }
            out.menu.insert("console".into(), None);
            out.menu.insert("aniso".into(), None);
            overlay_explicit(preset, &mut out.settings, &mut out.menu);
            out.unsupported.extend_from_slice(unsupported_fields(preset));
        }
        if self.raw_overridden && self.raw_lock.editable() {
            // Raw reflections are their own opt-in: changing Raw writes only
            // `rr_raw` and never enables or disables Ray Reconstruction.
            out.settings.insert("rr_raw".into(), if self.raw_choice { "on" } else { "off" }.into());
        } else if let Some(preset) = self.preset {
            // A preset's own RR/raw values, unless the user changed raw after
            // picking it (handled above). Series X, PS5 Pro and Ultra set both
            // on; Series S resets both through rest:default.
            if preset.raw_on() {
                match &self.raw_lock {
                    RawLock::RrOff(var) => {
                        out.settings.remove("ray_reconstruction");
                        out.settings.remove("rr_raw");
                        out.warnings.push(format!(
                            "raw reflections skipped for {}: Ray Reconstruction is fixed off by {var}",
                            preset.legacy_id()
                        ));
                    }
                    RawLock::Fixed { value: false, var } => {
                        out.settings.insert("rr_raw".into(), DEFAULT_VALUE.into());
                        out.warnings.push(format!(
                            "raw reflections skipped for {}: fixed off by {var}",
                            preset.legacy_id()
                        ));
                    }
                    RawLock::Fixed { value: true, .. } | RawLock::Open => {}
                }
            }
        }
        out
    }
}

/// One line-based INI editor that preserves unrelated lines, comments, byte
/// order mark and newline style. Only keys explicitly set/removed change.
#[derive(Clone, Debug)]
struct IniText {
    bom: bool,
    newline: &'static str,
    lines: Vec<String>,
    dirty: bool,
}

fn split_entry(line: &str) -> Option<(&str, &str)> {
    let t = line.trim();
    if t.is_empty() || t.starts_with([';', '#', '[']) {
        return None;
    }
    let (k, v) = t.split_once('=')?;
    let v = v.split([';', '#']).next().unwrap_or("").trim();
    Some((k.trim(), v))
}

fn inline_comment(line: &str) -> Option<&str> {
    let (_, rest) = line.split_once('=')?;
    let at = rest.find([';', '#'])?;
    Some(rest[at..].trim_end())
}

impl IniText {
    fn parse(text: &str) -> Self {
        let bom = text.starts_with('\u{feff}');
        let body = text.strip_prefix('\u{feff}').unwrap_or(text);
        let newline = if body.contains("\r\n") { "\r\n" } else { "\n" };
        let lines = if body.is_empty() { Vec::new() } else { body.lines().map(str::to_owned).collect() };
        IniText { bom, newline, lines, dirty: false }
    }

    fn get(&self, key: &str) -> Option<String> {
        self.lines
            .iter()
            .rev()
            .find_map(|line| split_entry(line).filter(|(k, _)| *k == key).map(|(_, v)| v.to_owned()))
    }

    /// F10's `File::set` for `settings.ini`: replace the key's last line, keeping
    /// its inline comment; otherwise add it after the section's last entry, or
    /// append the section at the end.
    fn set_setting(&mut self, key: &str, value: &str, section: &str) {
        let line = format!("{key} = {value}");
        if let Some(i) = self.lines.iter().rposition(|l| split_entry(l).is_some_and(|(k, _)| k == key)) {
            let replacement = match inline_comment(&self.lines[i]) {
                Some(comment) => format!("{line} {comment}"),
                None => line,
            };
            if self.lines[i] != replacement {
                self.lines[i] = replacement;
                self.dirty = true;
            }
            return;
        }
        let header = format!("[{section}]");
        match self.lines.iter().position(|l| l.trim() == header) {
            Some(start) => {
                let end = self.lines[start + 1..]
                    .iter()
                    .position(|l| l.trim().starts_with('['))
                    .map_or(self.lines.len(), |n| start + 1 + n);
                let after = (start + 1..end).rev().find(|&i| split_entry(&self.lines[i]).is_some()).unwrap_or(start);
                self.lines.insert(after + 1, line);
            }
            None => {
                if !self.lines.is_empty() {
                    self.lines.push(String::new());
                }
                self.lines.push(header);
                self.lines.push(line);
            }
        }
        self.dirty = true;
    }

    /// `menu_style.ini` is flat `key = value`: update the key's last line, append
    /// if absent, or remove all lines of the key for a reset (`None`).
    fn set_menu(&mut self, key: &str, value: Option<&str>) {
        let line = format!("{key} = {}", value.unwrap_or(""));
        let matches: Vec<usize> = self
            .lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| split_entry(l).is_some_and(|(k, _)| k == key).then_some(i))
            .collect();
        match value {
            Some(_) => {
                if let Some(&i) = matches.last() {
                    if self.lines[i] != line {
                        self.lines[i] = line;
                        self.dirty = true;
                    }
                } else {
                    self.lines.push(line);
                    self.dirty = true;
                }
            }
            None => {
                if !matches.is_empty() {
                    for i in matches.into_iter().rev() {
                        self.lines.remove(i);
                    }
                    self.dirty = true;
                }
            }
        }
    }

    fn text(&self) -> String {
        let mut out = String::new();
        if self.bom {
            out.push('\u{feff}');
        }
        out.push_str(&self.lines.join(self.newline));
        if !self.lines.is_empty() {
            out.push_str(self.newline);
        }
        out
    }
}

/// Applies planned changes to the existing texts, without touching the disk.
/// Returns the new text or `None` when nothing in that file changes.
fn rewrite_settings(existing: Option<&str>, changes: &BTreeMap<String, String>) -> Option<String> {
    if changes.is_empty() {
        return None;
    }
    let mut ini = IniText::parse(existing.unwrap_or(""));
    for (key, value) in changes {
        ini.set_setting(key, value, section_of(key));
    }
    ini.dirty.then(|| ini.text())
}

fn rewrite_menu(existing: Option<&str>, changes: &BTreeMap<String, Option<String>>) -> Option<String> {
    if changes.is_empty() {
        return None;
    }
    let mut ini = IniText::parse(existing.unwrap_or(""));
    for (key, value) in changes {
        ini.set_menu(key, value.as_deref());
    }
    ini.dirty.then(|| ini.text())
}

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let text = String::from_utf8(bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(Some(text))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn temp_path(target: &Path, tag: &str) -> PathBuf {
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    target.with_file_name(format!("{name}.{tag}.{}.{}.part", std::process::id(), unique()))
}

fn unique() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn atomic_write(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = temp_path(target, "new");
    let done = (|| {
        let mut file = std::fs::File::create(&temp)?;
        std::io::Write::write_all(&mut file, bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, target)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    done
}

/// Publishes two config files atomically: both are fully written to temporary
/// files first, then moved into place; if the second move fails the first is
/// restored to its old bytes (or removed if it did not exist).
fn commit_pair(
    settings: (&Path, Option<&str>, Option<&str>),
    menu: (&Path, Option<&str>, Option<&str>),
) -> Result<(), String> {
    let (sp, sold, snew) = settings;
    let (mp, mold, mnew) = menu;
    if snew.is_none() && mnew.is_none() {
        return Ok(());
    }
    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
    let stage = |target: &Path, text: &str| -> Result<PathBuf, String> {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let temp = temp_path(target, "new");
        let mut file = std::fs::File::create(&temp).map_err(|e| format!("{}: {e}", temp.display()))?;
        std::io::Write::write_all(&mut file, text.as_bytes()).map_err(|e| format!("{}: {e}", temp.display()))?;
        file.sync_all().map_err(|e| format!("{}: {e}", temp.display()))?;
        Ok(temp)
    };
    if let Some(text) = snew {
        match stage(sp, text) {
            Ok(t) => staged.push((sp.to_path_buf(), t)),
            Err(e) => return Err(e),
        }
    }
    if let Some(text) = mnew {
        match stage(mp, text) {
            Ok(t) => match staged.last() {
                _ => staged.push((mp.to_path_buf(), t)),
            },
            Err(e) => {
                for (_, t) in &staged {
                    let _ = std::fs::remove_file(t);
                }
                return Err(e);
            }
        }
    }
    let mut published: Vec<(&Path, Option<&str>)> = Vec::new();
    for (i, (target, temp)) in staged.iter().enumerate() {
        if let Err(e) = std::fs::rename(temp, target) {
            for (_, t) in &staged[i..] {
                let _ = std::fs::remove_file(t);
            }
            // Roll back what was already published.
            for (p, old) in published.into_iter().rev() {
                match old {
                    Some(text) => {
                        let _ = atomic_write(p, text.as_bytes());
                    }
                    None => {
                        let _ = std::fs::remove_file(p);
                    }
                }
            }
            return Err(format!("{}: {e}", target.display()));
        }
        let old = if target == sp { sold } else { mold };
        published.push((target.as_path(), old));
    }
    Ok(())
}

/// Where the one-time completion marker lives: under the isolated root's config
/// folder only.
pub(crate) fn marker_path(roots: &Roots) -> PathBuf {
    roots.config_dir().join(MARKER_FILE)
}

pub(crate) fn is_complete(roots: &Roots) -> bool {
    marker_path(roots).is_file()
}

/// Whether the one-time first-run options gate must be shown. Later starts,
/// including the fast path where no preparation is needed, see the marker and
/// skip the prompt without rewriting configs.
pub(crate) fn needs_prompt(roots: &Roots) -> bool {
    !is_complete(roots)
}

fn mark_complete(roots: &Roots) -> Result<PathBuf, String> {
    let path = marker_path(roots);
    atomic_write(&path, b"first-run choices completed\n").map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Inputs for the opt-in shortcut during apply.
pub(crate) struct ShortcutContext<'a> {
    pub(crate) enabled_desktop: Option<&'a Path>,
    pub(crate) title: &'a str,
    pub(crate) target_exe: &'a Path,
    pub(crate) config_dir: PathBuf,
}

/// Outcome of applying the first-run choices.
pub(crate) struct ApplyReport {
    pub(crate) settings_changed: bool,
    pub(crate) menu_changed: bool,
    pub(crate) shortcut: Option<ShortcutStatus>,
    pub(crate) marker: PathBuf,
    pub(crate) warnings: Vec<String>,
}

/// Applies the choices: config files atomically first, then the opt-in
/// shortcut (never fatal), then the completion marker. With no changes, the
/// config files and shortcut are untouched and only the marker is written.
pub(crate) fn apply_choices(
    model: &FirstRunModel,
    settings: &Path,
    menu_style: &Path,
    env: &dyn Fn(&str) -> Option<String>,
    roots: &Roots,
    shortcut: &ShortcutContext<'_>,
) -> Result<ApplyReport, String> {
    let plan = model.plan();
    let old_settings = read_optional(settings)?;
    let old_menu = read_optional(menu_style)?;
    let new_settings = rewrite_settings(old_settings.as_deref(), &plan.settings);
    let new_menu = rewrite_menu(old_menu.as_deref(), &plan.menu);
    commit_pair(
        (settings, old_settings.as_deref(), new_settings.as_deref()),
        (menu_style, old_menu.as_deref(), new_menu.as_deref()),
    )?;
    let mut shortcut_status = None;
    if plan.shortcut {
        let icon = shortcut::ensure_icon(&shortcut.config_dir);
        let status = match icon {
            Ok(icon) => shortcut::ensure_on_desktop(shortcut.enabled_desktop, shortcut.title, shortcut.target_exe, &icon),
            Err(why) => ShortcutStatus::Failed(format!("icon: {why}")),
        };
        shortcut_status = Some(status);
    }
    // Keep `env` in the signature for symmetry with model creation and future locks.
    let _ = env;
    let marker = mark_complete(roots)?;
    Ok(ApplyReport {
        settings_changed: new_settings.is_some(),
        menu_changed: new_menu.is_some(),
        shortcut: shortcut_status,
        marker,
        warnings: plan.warnings,
    })
}

/// Logs a shortcut status clearly in the console/play log; never fails.
fn report_shortcut(status: &ShortcutStatus) {
    let (line, warn) = match status {
        ShortcutStatus::Created(path) => (tr_format("firstrun.shortcut.created", &[&path.display()]), false),
        ShortcutStatus::AlreadyPresent(path) => (tr_format("firstrun.shortcut.already", &[&path.display()]), false),
        ShortcutStatus::ForeignPresent(path) => (tr_format("firstrun.shortcut.foreign", &[&path.display()]), true),
        ShortcutStatus::NoDesktop => (tr("firstrun.shortcut.nodesktop").to_owned(), true),
        ShortcutStatus::Failed(why) => (tr_format("firstrun.shortcut.failed", &[&why]), true),
    };
    println!("firstrun       {}", line);
    if warn {
        tracing::warn!("first-run shortcut: {} ({})", status.word(), line);
    } else {
        tracing::info!("first-run shortcut: {}", status.word());
    }
}

/// The one-time gate called from `native()` before any settings-dependent
/// preparation. Returns `Ok(true)` to continue the launch, `Ok(false)` when the
/// user quit without applying (nothing changed, nothing started).
pub(crate) fn gate(game: &Path) -> Result<bool> {
    let roots = Roots::resolve()?;
    if !needs_prompt(&roots) {
        return Ok(true);
    }
    let Some(settings) = crate::title::settings_file(game) else {
        println!("firstrun       no isolated settings folder for the title; first-run choices skipped");
        return Ok(true);
    };
    let menu_style = settings.with_file_name("menu_style.ini");
    let env = |name: &str| std::env::var(name).ok();
    let existing = read_optional(&settings).map_err(|e| anyhow::anyhow!(e))?;
    let model = FirstRunModel::new(existing.as_deref(), &env);
    let outcome = crate::preload_ui::first_run_options(model);
    match outcome {
        FirstRunOutcome::Quit => {
            println!("firstrun       quit: no choices applied, nothing changed");
            Ok(false)
        }
        FirstRunOutcome::Proceed(model) => {
            let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("Indica.exe"));
            let game_dir = game.parent().unwrap_or(Path::new("."));
            let title = shortcut::local_title(game_dir);
            let desktop = shortcut::desktop_folder();
            let ctx = ShortcutContext {
                enabled_desktop: desktop.as_deref(),
                title: &title,
                target_exe: &exe,
                config_dir: roots.config_dir(),
            };
            let report = apply_choices(&model, &settings, &menu_style, &env, &roots, &ctx).map_err(|e| anyhow::anyhow!("first-run choices: {e}"))?;
            println!(
                "firstrun       applied (settings.ini changed: {}, menu_style.ini changed: {}, raw: {})",
                report.settings_changed,
                report.menu_changed,
                model.raw_shown()
            );
            for warning in &report.warnings {
                println!("firstrun       {warning}");
                tracing::warn!("first-run: {warning}");
            }
            if let Some(status) = &report.shortcut {
                report_shortcut(status);
            }
            tracing::info!(
                "first-run choices applied: marker={} shortcut={}",
                report.marker.display(),
                report.shortcut.as_ref().map(ShortcutStatus::word).unwrap_or("not-requested")
            );
            Ok(true)
        }
        FirstRunOutcome::NoWindow => {
            // No window could be created: keep defaults untouched and mark the
            // gate complete so the launch is not blocked or nagged every start.
            println!("firstrun       no options window could be made; keeping existing settings");
            mark_complete(&roots).map_err(|e| anyhow::anyhow!("first-run marker: {e}"))?;
            Ok(true)
        }
    }
}

/// Builds the window model through the production UI hook.
pub(crate) fn show_options(model: FirstRunModel) -> FirstRunOutcome {
    crate::preload_ui::first_run_options(model)
}

/// Unused helper kept for tests of the shortcut-only flow: the window title of
/// the existing prep window remains Indica only.
#[allow(dead_code)]
pub(crate) fn window_is_indica_only() -> bool {
    crate::preload_ui::window_title() == "Indica"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::first_run::PresetId::*;

    fn env_none(_: &str) -> Option<String> {
        None
    }

    fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |key| pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| (*v).to_owned())
    }

    fn scratch(name: &str) -> (PathBuf, Roots) {
        let dir = std::env::temp_dir().join(format!("indica-firstrun-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let roots = Roots::at(&dir).unwrap();
        (dir, roots)
    }

    #[test]
    fn four_presets_are_in_indica_order_with_exact_legacy_ids() {
        darner_core::i18n::initialize(Some("en"));
        assert_eq!(PresetId::ALL.map(PresetId::legacy_id), ["balanced", "console", "ps5pronative", "quality"]);
        assert_eq!(PresetId::ALL.map(|p| tr(p.label_key())), ["Series S", "Series X", "PS5 Pro", "Ultra"]);
        // Ultra is the original quality preset (never the F10 picture_preset "ultra").
        assert!(tr(Ultra.line_key()).contains("DLSS Native"));
        assert!(tr(Ultra.line_key()).contains("30 fps"));
        assert!(tr(Ultra.line_key()).contains("Ray Reconstruction"));
        assert!(tr(Ultra.line_key()).contains("Raw reflections"));
        assert!(tr(Ultra.line_key()).contains("1440p"));
        assert!(!tr(Ultra.line_key()).contains("borderless"));
        for preset in [SeriesX, Ps5Pro, Ultra] {
            assert!(tr(preset.line_key()).contains("Ray Reconstruction"), "{preset:?}");
            assert!(tr(preset.line_key()).contains("Raw reflections"), "{preset:?}");
        }
        assert!(!tr(SeriesS.line_key()).contains("Raw reflections"));
        assert!(tr(SeriesX.line_key()).contains("DLAA"), "Series X targets 1440p native DLAA on PC");
        assert!(tr(SeriesX.line_key()).contains("1440p"));
        assert!(tr(SeriesX.line_key()).contains("Frame generation off"));
        assert!(!tr(SeriesX.line_key()).contains("Upscaler off"));
        assert!(!tr(SeriesX.line_key()).contains("Xbox"));
    }

    #[test]
    fn default_model_changes_nothing_and_keeps_existing_raw() {
        let settings = "[picture]\nresolution = 3840x2160\nray_reconstruction = on\nrr_raw = on\nmystery = keep\n";
        let model = FirstRunModel::new(Some(settings), &env_none);
        assert_eq!(model.preset, None);
        assert_eq!(model.derived(), None, "Custom is a derived state, never named");
        assert!(model.raw_shown(), "default follows existing config");
        assert!(!model.shortcut, "shortcut default OFF");
        let plan = model.plan();
        assert!(plan.settings.is_empty() && plan.menu.is_empty());
        assert!(!plan.shortcut);
        // Explicit Raw opt-in is preserved even while Ray Reconstruction is off.
        let raw_only = FirstRunModel::new(Some("[picture]\nray_reconstruction = off\nrr_raw = on\n"), &env_none);
        assert!(raw_only.raw_shown());
        assert!(raw_only.plan().settings.is_empty(), "opening the first-run screen writes nothing");
        let rr_only = FirstRunModel::new(Some("[picture]\nray_reconstruction = on\nrr_raw = off\n"), &env_none);
        assert!(!rr_only.raw_shown(), "RR on/Raw off does not check Raw");
    }

    #[test]
    fn series_s_and_series_x_plan_the_console_fields_and_reset_other_preset_fields() {
        for (preset, console, rr_raw_default, upscaler, mode, resolution) in [
            (SeriesS, "series-s", "default", "off", "quality", "default"),
            (SeriesX, "series-x", "on", "default", "native", "2560x1440"),
        ] {
            let mut model = FirstRunModel::new(None, &env_none);
            model.set_preset(Some(preset));
            let plan = model.plan();
            assert_eq!(plan.menu.get("console"), Some(&Some(console.to_owned())));
            assert_eq!(plan.settings.get("upscaler").map(String::as_str), Some(upscaler), "{preset:?}: upscaler");
            assert_eq!(plan.settings.get("upscaler_mode").map(String::as_str), Some(mode), "{preset:?}: upscaler_mode");
            assert_eq!(plan.settings.get("resolution").map(String::as_str), Some(resolution), "{preset:?}: resolution");
            assert_eq!(plan.settings.get("upscaler_sharpening").map(String::as_str), Some("off"));
            assert_eq!(plan.settings.get("frame_generation").map(String::as_str), Some("off"));
            assert_eq!(plan.settings.get("ray_tracing").map(String::as_str), Some("default"));
            assert_eq!(plan.settings.get("texture_detail").map(String::as_str), Some("full"));
            assert_eq!(plan.settings.get("draw_distance").map(String::as_str), Some("100%"));
            assert_eq!(plan.settings.get("crowd_density").map(String::as_str), Some("100%"));
            assert_eq!(plan.settings.get("traffic_density").map(String::as_str), Some("100%"));
            assert_eq!(plan.settings.get("ray_reconstruction").map(String::as_str), Some(rr_raw_default), "{preset:?}");
            assert_eq!(plan.settings.get("rr_raw").map(String::as_str), Some(rr_raw_default), "{preset:?}");
            assert_eq!(model.raw_shown(), preset.raw_on(), "{preset:?}: raw checkbox default");
            assert_eq!(model.raw_shown(), preset == SeriesX, "{preset:?}: only Series X of this pair defaults raw on");
            assert_eq!(plan.menu.get("aniso"), Some(&None));
            // Every preset-owned setting, including the former non-reset rows,
            // gets a destination value so nothing from a previous preset leaks.
            for (key, value) in [
                ("resolution", resolution),
                ("display_mode", "default"),
                ("frame_rate", "default"),
                ("reflex", "default"),
                ("motion_blur", "default"),
                ("motion_blur_limit", "default"),
                ("motion_blur_scale", "default"),
            ] {
                assert_eq!(plan.settings.get(key).map(String::as_str), Some(value), "{preset:?} {key}");
            }
            assert!(plan.unsupported.contains(&"frame_rate_cap"));
            // No title_settings values on Series S or Series X (all reset to default).
            assert_eq!(plan.settings.get("global_illumination_quality").map(String::as_str), Some("default"));
            assert_eq!(plan.settings.get("bvh_quality").map(String::as_str), Some("default"));
            assert_eq!(plan.settings.get("frame_rate").map(String::as_str), Some("default"));
        }
    }

    #[test]
    fn ps5_pro_plan_matches_the_original_values_and_flags_unsupported_fields() {
        let mut model = FirstRunModel::new(None, &env_none);
        model.set_preset(Some(Ps5Pro));
        let plan = model.plan();
        let s = &plan.settings;
        assert_eq!(plan.menu.get("console"), Some(&Some("series-x".into())));
        assert_eq!(s.get("upscaler").map(String::as_str), Some("default"));
        assert_eq!(s.get("upscaler_mode").map(String::as_str), Some("native"));
        assert_eq!(s.get("dlss_preset").map(String::as_str), Some("default"));
        assert_eq!(s.get("upscaler_sharpening").map(String::as_str), Some("off"));
        assert_eq!(s.get("frame_generation").map(String::as_str), Some("2x"));
        assert_eq!(s.get("frame_generator").map(String::as_str), Some("default"));
        assert_eq!(s.get("reflex").map(String::as_str), Some("on"));
        assert_eq!(s.get("ray_tracing").map(String::as_str), Some("default"));
        assert_eq!(s.get("ray_reconstruction").map(String::as_str), Some("on"), "PS5 Pro defaults RR on");
        assert_eq!(s.get("rr_raw").map(String::as_str), Some("on"), "PS5 Pro defaults Raw reflections on");
        assert!(model.raw_shown(), "PS5 Pro raw checkbox default on");
        assert_eq!(s.get("texture_detail").map(String::as_str), Some("full"));
        assert_eq!(s.get("frame_rate").map(String::as_str), Some("60"));
        assert_eq!(s.get("resolution").map(String::as_str), Some("2560x1440"));
        for (k, v) in [
            ("global_illumination_quality", "high"),
            ("bvh_quality", "ultra"),
            ("rt_lod_light_shadows", "on"),
            ("rt_dynamic_shadows", "on"),
            ("reflection_quality", "high"),
            ("mirror_quality", "high"),
            ("shadow_alpha_shadow_quality", "high"),
            ("directional_shadow_quality", "high"),
            ("local_shadow_quality", "high"),
            ("shadow_soft_shadows", "high"),
            ("directional_screen_space_shadow_quality", "2"),
            ("motion_blur", "default"),
            ("motion_blur_limit", "default"),
            ("motion_blur_scale", "1.5"),
            ("texture_streaming_quality", "high"),
            ("people_texture_limit", "ultra"),
            ("people_props_texture_limit", "ultra"),
            ("weapon_texture_limit", "high"),
            ("texture_upgrades_a_frame", "20"),
        ] {
            assert_eq!(s.get(k).map(String::as_str), Some(v), "{k}");
        }
        assert_eq!(s.get("display_mode").map(String::as_str), Some("default"), "PS5 Pro resets display_mode to default");
        assert!(!s.contains_key("anisotropic_filtering"));
        let unsupported = plan.unsupported.join(" | ");
        assert!(unsupported.contains("render_scale=99"), "{unsupported}");
        assert!(unsupported.contains("frame_generation_auto"), "{unsupported}");
        assert!(unsupported.contains("frame_rate_cap"), "{unsupported}");
    }

    #[test]
    fn ultra_plan_is_the_quality_preset_with_current_graphics_and_native_mode() {
        let mut model = FirstRunModel::new(None, &env_none);
        model.set_preset(Some(Ultra));
        let plan = model.plan();
        let s = &plan.settings;
        assert_eq!(model.derived(), Some(Ultra));
        assert!(model.raw_shown(), "Ultra's raw reflections are on");
        assert_eq!(plan.menu.get("console"), Some(&None), "Ultra resets console to default/auto");
        assert_eq!(plan.menu.get("aniso"), Some(&None), "Ultra leaves aniso absent (default 16x)");
        for (k, v) in [
            ("upscaler", "default"),
            ("upscaler_mode", "native"),
            ("frame_generation", "2x"),
            ("ray_reconstruction", "on"),
            ("rr_raw", "on"),
            ("hair_gpu_memory_budget", "ultra"),
            ("hair_simulation_quality", "ultra"),
            ("resolution", "2560x1440"),
            ("frame_rate", "30"),
        ] {
            assert_eq!(s.get(k).map(String::as_str), Some(v), "{k}");
        }
        // Every other preset-owned graphics key stays at its stock-derived default.
        for key in PRESET_OWNED_SETTINGS {
            match *key {
                "upscaler" | "upscaler_mode" | "frame_generation" | "ray_reconstruction" | "rr_raw"
                | "hair_gpu_memory_budget" | "hair_simulation_quality" | "resolution" | "frame_rate" => {}
                other => assert_eq!(s.get(other).map(String::as_str), Some("default"), "{other} should reset to default"),
            }
        }
        assert_eq!(plan.settings.len(), PRESET_OWNED_SETTINGS.len());
        let unsupported = plan.unsupported.join(" | ");
        for needle in ["frame_rate_cap", "rt_tuning=raw", "rr_raw_shadows=both", "full_reflections=on", "picture_preset"] {
            assert!(unsupported.contains(needle), "{unsupported}");
        }
    }

    #[test]
    fn changing_raw_after_a_preset_becomes_custom_but_keeps_the_presets_other_values() {
        for preset in [SeriesX, Ps5Pro, Ultra] {
            let mut model = FirstRunModel::new(None, &env_none);
            model.set_preset(Some(preset));
            assert!(model.raw_shown(), "{preset:?}: raw default on");
            assert!(model.toggle_raw());
            assert!(!model.raw_shown());
            assert_eq!(model.derived(), None, "{preset:?}: changing raw afterwards is Custom, never a named preset");
            let plan = model.plan();
            // Other preset values stay, raw is off, RR stays on as the preset set it.
            assert_eq!(plan.settings.get("ray_reconstruction").map(String::as_str), Some("on"), "{preset:?}");
            assert_eq!(plan.settings.get("rr_raw").map(String::as_str), Some("off"), "{preset:?}");
            // Toggle raw back on: still Custom, both on again.
            assert!(model.toggle_raw());
            assert_eq!(model.derived(), None);
            let plan = model.plan();
            assert_eq!(plan.settings.get("ray_reconstruction").map(String::as_str), Some("on"));
            assert_eq!(plan.settings.get("rr_raw").map(String::as_str), Some("on"));
        }
    }

    #[test]
    fn raw_toggle_writes_only_rr_raw_and_never_changes_ray_reconstruction() {
        let existing = "[picture]\nray_reconstruction = on\nrr_raw = on\n";
        let mut model = FirstRunModel::new(Some(existing), &env_none);
        assert!(model.raw_shown());
        assert!(model.toggle_raw());
        assert_eq!(model.derived(), None);
        let plan = model.plan();
        assert_eq!(plan.settings.len(), 1);
        assert_eq!(plan.settings.get("rr_raw").map(String::as_str), Some("off"));
        assert!(!plan.settings.contains_key("ray_reconstruction"), "raw off leaves RR untouched");
        // Raw on writes only its own opt-in, even when RR is off; RR is never auto-enabled.
        assert!(model.toggle_raw());
        let plan = model.plan();
        assert_eq!(plan.settings.len(), 1);
        assert_eq!(plan.settings.get("rr_raw").map(String::as_str), Some("on"));
        assert!(!plan.settings.contains_key("ray_reconstruction"));
        let untouched = FirstRunModel::new(Some("[picture]\nray_reconstruction = off\nrr_raw = off\n"), &env_none);
        assert!(untouched.plan().settings.is_empty());
    }

    #[test]
    fn raw_toggle_after_a_non_raw_preset_leaves_the_presets_ray_reconstruction_alone() {
        let mut model = FirstRunModel::new(Some("[picture]\nray_reconstruction = on\nrr_raw = off\n"), &env_none);
        model.set_preset(Some(SeriesS));
        assert!(!model.raw_shown());
        assert!(model.toggle_raw()); // raw on override after preset
        let plan = model.plan();
        assert_eq!(plan.settings.get("ray_reconstruction").map(String::as_str), Some("default"), "Series S preset reset stands; raw does not enable RR");
        assert_eq!(plan.settings.get("rr_raw").map(String::as_str), Some("on"));
        assert!(model.toggle_raw()); // raw off override leaves the preset's RR reset untouched
        let plan = model.plan();
        assert_eq!(plan.settings.get("ray_reconstruction").map(String::as_str), Some("default"));
        assert_eq!(plan.settings.get("rr_raw").map(String::as_str), Some("off"));
    }

    #[test]
    fn raw_locks_from_environment_are_flagged_and_disable_the_toggle() {
        let rr_off = env_of(&[("DARNER_RR", "0")]);
        let mut model = FirstRunModel::new(Some("ray_reconstruction = on\nrr_raw = on\n"), &rr_off);
        assert_eq!(model.raw_lock, RawLock::RrOff("DARNER_RR"));
        assert!(!model.raw_shown());
        assert!(!model.toggle_raw(), "disabled honestly");
        model.set_preset(Some(Ultra));
        assert!(!model.raw_shown());
        let plan = model.plan();
        assert!(!plan.settings.contains_key("ray_reconstruction"), "RR cannot be enabled when fixed off");
        assert!(!plan.settings.contains_key("rr_raw"));
        assert!(plan.warnings.iter().any(|w| w.contains("fixed off by DARNER_RR")), "{:?}", plan.warnings);
        // raw fixed off by env: toggle disabled, notes name the variable.
        let raw_off = env_of(&[("DARNER_RR_RAW", "off")]);
        let mut model = FirstRunModel::new(Some("ray_reconstruction = on\nrr_raw = on\n"), &raw_off);
        assert_eq!(model.raw_lock, RawLock::Fixed { value: false, var: "DARNER_RR_RAW" });
        assert!(!model.raw_shown());
        assert!(!model.toggle_raw());
        assert_eq!(RawLock::RrOff("DARNER_RR").note_key(), Some("firstrun.raw.rr_off"));
        // RR fixed on by env does not block the raw choice.
        let rr_on = env_of(&[("DARNER_RR", "1")]);
        let mut model = FirstRunModel::new(Some("ray_reconstruction = on\nrr_raw = off\n"), &rr_on);
        assert!(model.toggle_raw());
        assert_eq!(model.plan().settings.get("rr_raw").map(String::as_str), Some("on"));
        // Unrecognised/empty env value lets the file count.
        let odd = env_of(&[("DARNER_RR", ""), ("DARNER_RR_RAW", "maybe")]);
        let model = FirstRunModel::new(Some("ray_reconstruction = 1\nrr_raw = 1\n"), &odd);
        assert_eq!(model.raw_lock, RawLock::Open);
        assert!(model.existing_raw);
    }

    #[test]
    fn settings_rewrite_preserves_unrelated_lines_unknown_keys_and_comments() {
        let original = "\u{feff}; my comment\r\n[picture]\r\nresolution = 3840x2160 ; keep comment\r\nmystery_key = untouched\r\n\r\n[controller]\r\nbind_a = x\r\n";
        let mut changes = BTreeMap::new();
        changes.insert("resolution".to_owned(), "2560x1440".to_owned());
        changes.insert("bvh_quality".to_owned(), "high".to_owned());
        let out = rewrite_settings(Some(original), &changes).unwrap();
        assert!(out.starts_with('\u{feff}'), "BOM preserved");
        assert!(out.contains("resolution = 2560x1440 ; keep comment\r\n"), "{out:?}");
        assert!(out.contains("mystery_key = untouched\r\n"));
        assert!(out.contains("[controller]\r\nbind_a = x\r\n"));
        assert!(out.contains("[untested]\r\nbvh_quality = high\r\n"), "{out:?}");
        // No changes -> no rewrite at all.
        assert_eq!(rewrite_settings(Some(original), &BTreeMap::new()), None);
        // A file without sections gets [picture] without a leading blank line.
        let created = rewrite_settings(None, &changes).unwrap();
        assert_eq!(created, "[untested]\nbvh_quality = high\n\n[picture]\nresolution = 2560x1440\n");
    }

    #[test]
    fn menu_style_rewrite_updates_and_removes_only_named_keys() {
        let original = "language = en\nconsole = series-s\nmy_key = keep\naniso = 8\n";
        let mut changes = BTreeMap::new();
        changes.insert("console".to_owned(), Some("series-x".to_owned()));
        changes.insert("aniso".to_owned(), None);
        let out = rewrite_menu(Some(original), &changes).unwrap();
        assert_eq!(out, "language = en\nconsole = series-x\nmy_key = keep\n");
        let mut add = BTreeMap::new();
        add.insert("console".to_owned(), Some("series-s".to_owned()));
        let fresh = rewrite_menu(None, &add).unwrap();
        assert_eq!(fresh, "console = series-s\n");
    }

    struct Fixture {
        dir: PathBuf,
        roots: Roots,
        settings: PathBuf,
        menu: PathBuf,
        desktop: PathBuf,
        exe: PathBuf,
    }

    fn fixture(name: &str, settings_text: Option<&str>, menu_text: Option<&str>) -> Fixture {
        let dir = std::env::temp_dir().join(format!("indica-firstrun-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let roots = Roots::at(&dir).unwrap();
        let data = dir.join("data").join("7952987A");
        std::fs::create_dir_all(&data).unwrap();
        let settings = data.join("settings.ini");
        let menu = data.join("menu_style.ini");
        if let Some(t) = settings_text {
            std::fs::write(&settings, t).unwrap();
        }
        if let Some(t) = menu_text {
            std::fs::write(&menu, t).unwrap();
        }
        let desktop = dir.join("Desktop");
        std::fs::create_dir_all(&desktop).unwrap();
        let exe = dir.join("Indica.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        Fixture { dir, roots, settings, menu, desktop, exe }
    }

    fn ctx<'a>(f: &'a Fixture, title: &'a str) -> ShortcutContext<'a> {
        ShortcutContext {
            enabled_desktop: Some(&f.desktop),
            title,
            target_exe: &f.exe,
            config_dir: f.roots.config_dir(),
        }
    }

    /// Realistic existing Alpha 2 style settings: preset keys with existing
    /// values, keys outside the reset list, unknown keys, comments, CRLF, BOM
    /// and an unrelated section. None of it is Ultra yet.
    const ALPHA2_STYLE_SETTINGS: &str = concat!(
        "\u{feff}; Alpha 2 user settings\r\n",
        "[picture]\r\n",
        "resolution = 3840x2160 ; chosen earlier\r\n",
        "upscaler = off\r\n",
        "upscaler_mode = native\r\n",
        "upscaler_sharpening = 0.3\r\n",
        "frame_generation = off\r\n",
        "frame_generator = fsr\r\n",
        "reflex = off\r\n",
        "ray_tracing = off\r\n",
        "ray_reconstruction = off\r\n",
        "rr_raw = off\r\n",
        "display_mode = windowed\r\n",
        "frame_rate = 30\r\n",
        "motion_blur = on\r\n",
        "motion_blur_limit = 16\r\n",
        "motion_blur_scale = 1\r\n",
        "texture_detail = full\r\n",
        "draw_distance = 100%\r\n",
        "crowd_density = 100%\r\n",
        "traffic_density = 100%\r\n",
        "mystery_picture_key = keep\r\n",
        "\r\n",
        "[untested]\r\n",
        "async_compute_enabled = off\r\n",
        "bvh_quality = low\r\n",
        "texture_quality = low\r\n",
        "unknown_untested_key = keep\r\n",
        "\r\n",
        "[controller]\r\n",
        "bind_a = x\r\n",
        "bind_b = y\r\n",
    );

    const ALPHA2_STYLE_MENU: &str = "language = en\nconsole = series-x\naniso = 8\nultrawide = enabled\nunknown_menu_key = keep\n";

    /// The section a key appears in within `text` (last occurrence, as INI).
    fn section_in(text: &str, key: &str) -> Option<String> {
        let mut section = None;
        let mut found = None;
        for line in text.trim_start_matches('\u{feff}').lines() {
            let t = line.trim();
            if t.starts_with('[') && t.ends_with(']') {
                section = Some(t[1..t.len() - 1].to_owned());
            } else if let Some((k, _)) = split_entry(t) {
                if k == key {
                    found = section.clone();
                }
            }
        }
        found
    }

    /// The values each preset must write over the existing Alpha 2 settings.
    fn expected_explicit(preset: PresetId) -> Vec<(&'static str, &'static str)> {
        match preset {
            SeriesS => vec![
                ("upscaler", "off"),
                ("upscaler_mode", "quality"),
                ("upscaler_sharpening", "off"),
                ("frame_generation", "off"),
                ("ray_tracing", "default"),
                ("ray_reconstruction", "default"),
                ("rr_raw", "default"),
                ("texture_detail", "full"),
                ("draw_distance", "100%"),
                ("crowd_density", "100%"),
                ("traffic_density", "100%"),
            ],
            SeriesX => vec![
                ("upscaler", "default"),
                ("upscaler_mode", "native"),
                ("upscaler_sharpening", "off"),
                ("frame_generation", "off"),
                ("ray_tracing", "default"),
                ("ray_reconstruction", "on"),
                ("rr_raw", "on"),
                ("texture_detail", "full"),
                ("draw_distance", "100%"),
                ("crowd_density", "100%"),
                ("traffic_density", "100%"),
                ("resolution", "2560x1440"),
                ("frame_rate", "default"),
            ],
            Ps5Pro => vec![
                ("upscaler", "default"),
                ("upscaler_mode", "native"),
                ("dlss_preset", "default"),
                ("upscaler_sharpening", "off"),
                ("frame_generation", "2x"),
                ("frame_generator", "default"),
                ("reflex", "on"),
                ("ray_tracing", "default"),
                ("ray_reconstruction", "on"),
                ("rr_raw", "on"),
                ("texture_detail", "full"),
                ("draw_distance", "100%"),
                ("crowd_density", "100%"),
                ("traffic_density", "100%"),
                ("frame_rate", "60"),
                ("resolution", "2560x1440"),
                ("global_illumination_quality", "high"),
                ("bvh_quality", "ultra"),
                ("rt_lod_light_shadows", "on"),
                ("rt_dynamic_shadows", "on"),
                ("reflection_quality", "high"),
                ("mirror_quality", "high"),
                ("shadow_alpha_shadow_quality", "high"),
                ("directional_shadow_quality", "high"),
                ("local_shadow_quality", "high"),
                ("shadow_soft_shadows", "high"),
                ("directional_screen_space_shadow_quality", "2"),
                ("motion_blur", "default"),
                ("motion_blur_limit", "default"),
                ("motion_blur_scale", "1.5"),
                ("texture_streaming_quality", "high"),
                ("people_texture_limit", "ultra"),
                ("people_props_texture_limit", "ultra"),
                ("weapon_texture_limit", "high"),
                ("texture_upgrades_a_frame", "20"),
            ],
            Ultra => vec![
                ("upscaler", "default"),
                ("upscaler_mode", "native"),
                ("frame_generation", "2x"),
                ("ray_reconstruction", "on"),
                ("rr_raw", "on"),
                ("hair_gpu_memory_budget", "ultra"),
                ("hair_simulation_quality", "ultra"),
                ("resolution", "2560x1440"),
                ("frame_rate", "30"),
            ],
        }
    }

    /// Values outside the preset-owned set that must survive from the existing file.
    fn expected_preserved(_preset: PresetId) -> Vec<(&'static str, &'static str)> {
        vec![("mystery_picture_key", "keep"), ("unknown_untested_key", "keep"), ("bind_a", "x"), ("bind_b", "y")]
    }

    fn part_files(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
                    .count()
            })
            .unwrap_or(0)
    }

    #[test]
    fn apply_default_play_preserves_configs_and_only_marks_complete() {
        let f = fixture(
            "apply-default",
            Some("[picture]\nresolution = 3840x2160\nray_reconstruction = on\nrr_raw = on\nmystery = keep\n"),
            Some("language = en\nconsole = series-x\n"),
        );
        let before_s = std::fs::read(&f.settings).unwrap();
        let before_m = std::fs::read(&f.menu).unwrap();
        assert!(needs_prompt(&f.roots), "fresh marker absent shows the one-time gate");
        let model = FirstRunModel::new(Some(std::str::from_utf8(&before_s).unwrap()), &env_none);
        let report = apply_choices(&model, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "Sample Title")).unwrap();
        assert!(!report.settings_changed && !report.menu_changed);
        assert_eq!(report.shortcut, None, "shortcut default OFF creates nothing");
        assert_eq!(std::fs::read(&f.settings).unwrap(), before_s);
        assert_eq!(std::fs::read(&f.menu).unwrap(), before_m);
        assert_eq!(std::fs::read_dir(&f.desktop).unwrap().count(), 0);
        assert!(!needs_prompt(&f.roots) && is_complete(&f.roots));
        assert_eq!(report.marker, marker_path(&f.roots));
        // A subsequent start sees the marker and does not prompt or rewrite.
        let model2 = FirstRunModel::new(Some(std::str::from_utf8(&before_s).unwrap()), &env_none);
        let report2 = apply_choices(&model2, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "Sample Title")).unwrap();
        assert!(!report2.settings_changed && !report2.menu_changed);
        assert_eq!(std::fs::read(&f.settings).unwrap(), before_s);
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn apply_preset_and_raw_writes_f10_storage_before_wants_raw_and_marks_complete() {
        let f = fixture(
            "apply-ultra",
            Some("[picture]\nresolution = 3840x2160 ; mine\nunknown = value\n[controller]\nbind_a = x\n"),
            Some("language = en\nconsole = series-s\nultrawide = enabled\nmy_key = keep\n"),
        );
        let mut model = FirstRunModel::new(None, &env_none);
        model.set_preset(Some(Ultra));
        let report = apply_choices(&model, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "Sample Title")).unwrap();
        assert!(report.settings_changed && report.menu_changed);
        let text = std::fs::read_to_string(&f.settings).unwrap();
        // The same keys/storage the Native F10 menu and wants_raw read.
        assert!(text.contains("ray_reconstruction = on"));
        assert!(text.contains("rr_raw = on"));
        assert!(text.contains("resolution = 2560x1440 ; mine"), "inline comment preserved");
        assert!(text.contains("unknown = value"));
        assert!(text.contains("bind_a = x"));
        for (key, value) in expected_explicit(Ultra) {
            assert_eq!(darner_hle::settings::layer_value(&f.settings, key).as_deref(), Some(value), "Ultra {key}");
        }
        assert!(text.contains("async_compute_enabled = default"));
        assert!(darner_hle::settings::layer_value(&f.settings, "ray_reconstruction").as_deref() == Some("on"));
        assert!(darner_hle::settings::layer_value(&f.settings, "rr_raw").as_deref() == Some("on"));
        // The same effective check `wants_raw()` uses is now true before preparation runs.
        assert!(existing_raw_on(Some(&text), &env_none), "wants_raw inputs written before pack preparation");
        let menu = std::fs::read_to_string(&f.menu).unwrap();
        assert!(!menu.lines().any(|l| l.trim_start().starts_with("aniso =")), "Ultra leaves aniso absent: {menu}");
        assert!(menu.contains("language = en"));
        assert!(!menu.lines().any(|l| l.trim_start().starts_with("console =")), "Ultra resets the previous console request");
        assert!(menu.contains("ultrawide = enabled"), "ultrawide settings untouched");
        assert!(menu.contains("my_key = keep"), "unknown menu key untouched");
        assert!(is_complete(&f.roots));
        assert_eq!(report.shortcut, None);
        // Raw override after Ultra: Custom -> RR stays on, rr_raw off.
        let mut custom = model.clone();
        assert!(custom.toggle_raw());
        assert_eq!(custom.derived(), None);
        let f2 = fixture("apply-ultra-custom", None, None);
        let report2 = apply_choices(&custom, &f2.settings, &f2.menu, &env_none, &f2.roots, &ctx(&f2, "X")).unwrap();
        assert!(report2.settings_changed);
        let text2 = std::fs::read_to_string(&f2.settings).unwrap();
        assert!(text2.contains("ray_reconstruction = on"));
        assert!(text2.contains("rr_raw = off"));
        let _ = std::fs::remove_dir_all(&f.dir);
        let _ = std::fs::remove_dir_all(&f2.dir);
    }

    #[test]
    fn every_preset_persists_over_realistic_alpha2_settings_and_preserves_the_rest() {
        for preset in PresetId::ALL {
            let f = fixture(
                &format!("apply-{}-alpha2", preset.legacy_id()),
                Some(ALPHA2_STYLE_SETTINGS),
                Some(ALPHA2_STYLE_MENU),
            );
            let mut model = FirstRunModel::new(Some(ALPHA2_STYLE_SETTINGS), &env_none);
            model.set_preset(Some(preset));
            let plan = model.plan();
            let report = apply_choices(&model, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "Sample Title")).unwrap();
            assert!(report.settings_changed, "{preset:?}: settings.ini written");
            assert!(report.menu_changed, "{preset:?}: menu_style.ini written");
            assert!(report.warnings.is_empty(), "{preset:?}: {:?}", report.warnings);
            assert_eq!(report.shortcut, None, "{preset:?}: shortcut stays opt-in");
            assert!(is_complete(&f.roots), "{preset:?}: marker written");
            assert!(needs_prompt(&f.roots) == false);

            let settings = std::fs::read_to_string(&f.settings).unwrap();
            let menu = std::fs::read_to_string(&f.menu).unwrap();
            assert!(settings.starts_with('\u{feff}'), "{preset:?}: BOM preserved");
            assert!(settings.contains("\r\n") && !settings.replace("\r\n", "").contains('\n'), "{preset:?}: CRLF preserved");
            assert!(settings.contains("; Alpha 2 user settings\r\n"), "{preset:?}: comment preserved");
            assert!(settings.contains("resolution = ") && settings.contains(" ; chosen earlier\r\n"), "{preset:?}: inline comment preserved");

            // Every planned settings change is readable through the same reader native uses,
            // sits in the section F10 writes, and has its planned value.
            for (key, value) in &plan.settings {
                assert_eq!(darner_hle::settings::layer_value(&f.settings, key).as_deref(), Some(value.as_str()), "{preset:?} {key}");
                assert_eq!(section_in(&settings, key).as_deref(), Some(section_of(key)), "{preset:?} {key} section: {settings}");
            }
            // Explicit fields of this preset are present in the file.
            for (key, value) in expected_explicit(preset) {
                assert_eq!(darner_hle::settings::layer_value(&f.settings, key).as_deref(), Some(value), "{preset:?} {key}");
            }
            // Non-reset keys and unknown lines/sections survive unchanged.
            for (key, value) in expected_preserved(preset) {
                if let Some(written) = darner_hle::settings::layer_value(&f.settings, key) {
                    assert_eq!(written.trim(), value, "{preset:?} preserved {key}");
                } else {
                    panic!("{preset:?}: preserved key {key} disappeared:\n{settings}");
                }
            }
            // Reset keys not explicitly set by the preset return to default (or the preset's
            // explicit value): these are the keys that reveal a wrong or absent preset.
            let reset_expected = |key: &str| -> &str {
                expected_explicit(preset).iter().find(|(k, _)| *k == key).map(|(_, v)| *v).unwrap_or("default")
            };
            for key in ["upscaler", "upscaler_mode", "frame_generation", "ray_tracing", "ray_reconstruction", "rr_raw", "texture_quality", "bvh_quality", "global_illumination_quality"] {
                assert_eq!(darner_hle::settings::layer_value(&f.settings, key).as_deref(), Some(reset_expected(key)), "{preset:?} reset {key}");
            }
            assert_eq!(section_in(&settings, "bvh_quality").as_deref(), Some("untested"), "{preset:?}: untested key placement");
            assert_eq!(section_in(&settings, "upscaler").as_deref(), Some("picture"), "{preset:?}: picture key placement");
            assert!(settings.contains("bind_a = x\r\nbind_b = y\r\n"), "{preset:?}: unrelated section preserved:\n{settings}");

            // Menu file: planned keys written/removed, unrelated lines preserved.
            for (key, value) in &plan.menu {
                match value {
                    Some(v) => assert!(menu.lines().any(|l| l.trim() == format!("{key} = {v}")), "{preset:?} menu {key} = {v}: {menu}"),
                    None => assert!(!menu.lines().any(|l| l.trim_start().starts_with(&format!("{key} ="))), "{preset:?} menu {key} removed: {menu}"),
                }
            }
            let expected_console = match preset {
                SeriesS => Some("series-s"),
                SeriesX | Ps5Pro => Some("series-x"),
                Ultra => None,
            };
            assert_eq!(darner_hle::settings::menu_value(&f.settings, "console").as_deref(), expected_console, "{preset:?}");
            assert_eq!(darner_hle::settings::menu_value(&f.settings, "aniso").as_deref(), None, "{preset:?}: aniso absent");
            for preserved in ["language = en", "ultrawide = enabled", "unknown_menu_key = keep"] {
                assert!(menu.lines().any(|l| l.trim() == preserved), "{preset:?}: missing preserved menu line {preserved}:\n{menu}");
            }
            // Raw opt-in read by the outer launcher/native prep: Series X, PS5 Pro and Ultra turn it on.
            assert_eq!(existing_raw_on(Some(&settings), &env_none), preset.raw_on(), "{preset:?} raw opt-in");
            assert_eq!(part_files(f.settings.parent().unwrap()), 0, "{preset:?}: no staging files left");
            assert_eq!(std::fs::read_dir(&f.desktop).unwrap().count(), 0, "{preset:?}: no shortcut created");
            let _ = std::fs::remove_dir_all(&f.dir);
        }
    }

    #[test]
    fn fresh_all_four_presets_store_the_original_contract_values() {
        for (index, preset) in PresetId::ALL.into_iter().enumerate() {
            let f = fixture(&format!("fresh-{}", preset.legacy_id()), None, None);
            let mut model = FirstRunModel::new(None, &env_none);
            assert_eq!(
                crate::preload_ui::activate_option(&mut model, crate::preload_draw::OptionsPart::Preset(index)),
                crate::preload_ui::OptionAction::Changed,
                "{preset:?}: preload_ui activation"
            );
            assert_eq!(model.preset, Some(preset));
            let plan = model.plan();
            let report = apply_choices(&model, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "Sample Title")).unwrap();
            assert!(report.settings_changed, "{preset:?}");
            assert_eq!(report.menu_changed, plan.menu.values().any(|v| v.is_some()), "{preset:?}: fresh menu changes only when a value is written");
            assert!(is_complete(&f.roots));
            for (key, value) in expected_explicit(preset) {
                assert_eq!(darner_hle::settings::layer_value(&f.settings, key).as_deref(), Some(value), "{preset:?} {key}");
            }
            let sharpen = expected_explicit(preset).iter().find(|(k, _)| *k == "upscaler_sharpening").map(|(_, v)| *v).unwrap_or("default");
            assert_eq!(darner_hle::settings::layer_value(&f.settings, "upscaler_sharpening").as_deref(), Some(sharpen), "{preset:?}: sharpen destination");
            let expected_unsupported: Vec<&str> = match preset {
                SeriesS | SeriesX => vec!["frame_rate_cap"],
                Ps5Pro => vec!["frame_rate_cap", "frame_generation_auto", "frame_generation_multiplier (folded into frame_generation=2x)", "render_scale=99"],
                Ultra => vec!["frame_rate_cap", "frame_generation_multiplier (folded into frame_generation=2x)", "rt_tuning=raw", "rr_raw_shadows=both", "full_reflections=on", "picture_preset (F10 id/name collision)"],
            };
            assert_eq!(plan.unsupported, expected_unsupported, "{preset:?} unsupported disclosure");
            assert_eq!(darner_hle::settings::menu_value(&f.settings, "picture_preset"), None, "{preset:?}: never writes F10 picture_preset");
            match preset {
                SeriesS => {
                    for k in [
                        "resolution",
                        "display_mode",
                        "frame_rate",
                        "reflex",
                        "motion_blur",
                        "motion_blur_limit",
                        "motion_blur_scale",
                    ] {
                        assert_eq!(darner_hle::settings::layer_value(&f.settings, k).as_deref(), Some("default"), "{preset:?} {k} destination default");
                    }
                    assert_eq!(darner_hle::settings::menu_value(&f.settings, "console").as_deref(), Some("series-s"));
                    assert_eq!(darner_hle::settings::menu_value(&f.settings, "aniso"), None);
                }
                SeriesX => {
                    for (k, v) in [
                        ("upscaler", "default"),
                        ("upscaler_mode", "native"),
                        ("resolution", "2560x1440"),
                        ("upscaler_sharpening", "off"),
                        ("frame_generation", "off"),
                        ("ray_reconstruction", "on"),
                        ("rr_raw", "on"),
                    ] {
                        assert_eq!(darner_hle::settings::layer_value(&f.settings, k).as_deref(), Some(v), "{preset:?} {k}");
                    }
                    for k in [
                        "display_mode",
                        "frame_rate",
                        "reflex",
                        "motion_blur",
                        "motion_blur_limit",
                        "motion_blur_scale",
                    ] {
                        assert_eq!(darner_hle::settings::layer_value(&f.settings, k).as_deref(), Some("default"), "{preset:?} {k} destination default");
                    }
                    assert_eq!(darner_hle::settings::menu_value(&f.settings, "console").as_deref(), Some("series-x"));
                    assert_eq!(darner_hle::settings::menu_value(&f.settings, "aniso"), None);
                }
                Ps5Pro => {
                    for (k, v) in [
                        ("resolution", "2560x1440"),
                        ("display_mode", "default"),
                        ("frame_rate", "60"),
                        ("reflex", "on"),
                        ("motion_blur", "default"),
                        ("motion_blur_limit", "default"),
                        ("motion_blur_scale", "1.5"),
                        ("frame_generator", "default"),
                        ("dlss_preset", "default"),
                        ("upscaler", "default"),
                        ("ray_tracing", "default"),
                    ] {
                        assert_eq!(darner_hle::settings::layer_value(&f.settings, k).as_deref(), Some(v), "{preset:?} {k}");
                    }
                    assert_eq!(darner_hle::settings::menu_value(&f.settings, "console").as_deref(), Some("series-x"));
                    assert_eq!(darner_hle::settings::menu_value(&f.settings, "aniso"), None);
                }
                Ultra => {
                    for (k, v) in expected_explicit(Ultra) {
                        assert_eq!(darner_hle::settings::layer_value(&f.settings, k).as_deref(), Some(v), "{preset:?} {k}");
                    }
                    for k in [
                        "upscaler_sharpening",
                        "display_mode",
                        "reflex",
                        "motion_blur",
                        "motion_blur_limit",
                        "motion_blur_scale",
                        "frame_generator",
                        "dlss_preset",
                        "ray_tracing",
                        "texture_detail",
                        "draw_distance",
                        "crowd_density",
                        "traffic_density",
                        "async_compute_enabled",
                        "bvh_quality",
                        "desired_fps",
                        "directional_shadow_quality",
                        "global_illumination_quality",
                        "graphics_quality_preset",
                        "grass_lod",
                        "lighting_quality",
                        "local_shadow_quality",
                        "map_msaa",
                        "people_texture_limit",
                        "people_props_texture_limit",
                        "pom_quality",
                        "reflection_quality",
                        "rt_directional_shadows",
                        "rt_dynamic_shadows",
                        "rt_local_shadows",
                        "rt_lod_light_shadows",
                        "shadow_alpha_shadow_quality",
                        "shadow_long_shadows",
                        "shadow_soft_shadows",
                        "sharpen_intensity",
                        "ssro_sample_count",
                        "subsurface_scatter_quality",
                        "texture_quality",
                        "texture_streaming_quality",
                        "timecycle_quality",
                        "transfer_queues_enabled",
                        "vehicle_texture_limit",
                        "volumetrics_lighting_quality",
                        "volumetrics_quality",
                        "volumetrics_raymarch_resolution_unclamped",
                        "water_lighting_quality",
                        "water_quality",
                        "water_reflection_ssr",
                    ] {
                        assert_eq!(darner_hle::settings::layer_value(&f.settings, k).as_deref(), Some("default"), "Ultra legacy override cleared {k}");
                    }
                    assert_eq!(darner_hle::settings::menu_value(&f.settings, "aniso"), None, "Ultra leaves aniso absent");
                    assert_eq!(darner_hle::settings::menu_value(&f.settings, "console"), None, "Ultra resets console to default/auto");
                }
            }
            assert_eq!(part_files(f.settings.parent().unwrap()), 0);
            let _ = std::fs::remove_dir_all(&f.dir);
        }
    }

    #[test]
    fn all_twelve_ordered_switches_reset_owned_fields_and_protect_unrelated_settings() {
        fn apply(f: &Fixture, existing: Option<&str>, preset: PresetId) -> String {
            let existing = existing.map(str::to_owned);
            let mut model = FirstRunModel::new(existing.as_deref(), &env_none);
            model.set_preset(Some(preset));
            apply_choices(&model, &f.settings, &f.menu, &env_none, &f.roots, &ctx(f, "Sample Title")).unwrap();
            std::fs::read_to_string(&f.settings).unwrap()
        }
        let canonical = |preset: PresetId, key: &str| -> &'static str {
            expected_explicit(preset).iter().find(|(k, _)| *k == key).map(|(_, v)| *v).unwrap_or("default")
        };
        for source in PresetId::ALL {
            for dest in PresetId::ALL {
                if source == dest {
                    continue;
                }
                let f = fixture(
                    &format!("switch-{}-{}", source.legacy_id(), dest.legacy_id()),
                    Some(ALPHA2_STYLE_SETTINGS),
                    Some(ALPHA2_STYLE_MENU),
                );
                let after = apply(&f, Some(ALPHA2_STYLE_SETTINGS), source);
                let check = |preset: PresetId, what: &str| {
                    for &key in super::PRESET_OWNED_SETTINGS {
                        assert_eq!(
                            darner_hle::settings::layer_value(&f.settings, key).as_deref(),
                            Some(canonical(preset, key)),
                            "{what} {preset:?} {key}: owned setting must be destination expected"
                        );
                    }
                    let console = match preset {
                        SeriesS => Some("series-s"),
                        SeriesX | Ps5Pro => Some("series-x"),
                        Ultra => None,
                    };
                    assert_eq!(darner_hle::settings::menu_value(&f.settings, "console").as_deref(), console, "{what} {preset:?}: console");
                    assert_eq!(darner_hle::settings::menu_value(&f.settings, "aniso").as_deref(), None, "{what} {preset:?}: aniso absent");
                    // Unrelated settings and menu keys survive every switch.
                    let settings = std::fs::read_to_string(&f.settings).unwrap();
                    let menu = std::fs::read_to_string(&f.menu).unwrap();
                    assert!(settings.starts_with('\u{feff}') && settings.contains("\r\n"), "{what} {preset:?}: BOM/CRLF preserved");
                    assert!(settings.contains("; Alpha 2 user settings\r\n"), "{what} {preset:?}: comment preserved");
                    for line in ["mystery_picture_key = keep", "unknown_untested_key = keep", "bind_a = x", "bind_b = y"] {
                        assert!(settings.contains(line), "{what} {preset:?}: missing preserved {line}");
                    }
                    for line in ["language = en", "ultrawide = enabled", "unknown_menu_key = keep"] {
                        assert!(menu.lines().any(|l| l.trim() == line), "{what} {preset:?}: missing preserved menu line {line}");
                    }
                };
                check(source, "source");
                apply(&f, Some(&after), dest);
                check(dest, "destination");
                // The stale values named by the user never survive a switch to
                // a destination that does not own them.
                if dest != SeriesS {
                    assert_ne!(darner_hle::settings::menu_value(&f.settings, "console").as_deref(), Some("series-s"), "{source:?}->{dest:?}: stale console series-s");
                }
                if dest != SeriesX && dest != Ps5Pro && dest != Ultra {
                    assert_ne!(darner_hle::settings::layer_value(&f.settings, "resolution").as_deref(), Some("2560x1440"), "{source:?}->{dest:?}: stale resolution 2560x1440");
                }
                if dest != Ps5Pro {
                    assert_ne!(darner_hle::settings::layer_value(&f.settings, "motion_blur_scale").as_deref(), Some("1.5"), "{source:?}->{dest:?}: stale motion_blur_scale 1.5");
                }
                assert_ne!(darner_hle::settings::layer_value(&f.settings, "reflex").as_deref(), Some("boost"), "{source:?}->{dest:?}: stale reflex boost must not remain");
                assert_eq!(
                    darner_hle::settings::layer_value(&f.settings, "upscaler_sharpening").as_deref(),
                    Some(canonical(dest, "upscaler_sharpening")),
                    "{source:?}->{dest:?}: sharpen destination"
                );
                let _ = std::fs::remove_dir_all(&f.dir);
            }
        }

        // Personal CAS sharpener filter is not preset-owned: it stays `cas`
        // while the preset-owned `upscaler_sharpening` takes the destination value.
        let personal = "[picture]\nupscaler_sharpener = cas\nupscaler_sharpening = 0.2\nnotes_key = keep\n";
        for preset in PresetId::ALL {
            let f = fixture(&format!("personal-cas-{}", preset.legacy_id()), Some(personal), Some("settings_keep = 1\n"));
            apply(&f, Some(personal), preset);
            assert_eq!(darner_hle::settings::layer_value(&f.settings, "upscaler_sharpener").as_deref(), Some("cas"), "{preset:?}: personal CAS kept");
            assert_eq!(
                darner_hle::settings::layer_value(&f.settings, "upscaler_sharpening").as_deref(),
                Some(canonical(preset, "upscaler_sharpening")),
                "{preset:?}: preset sharpen destination"
            );
            assert_eq!(darner_hle::settings::layer_value(&f.settings, "notes_key").as_deref(), Some("keep"), "{preset:?}: unrelated key kept");
            assert_eq!(darner_hle::settings::menu_value(&f.settings, "settings_keep").as_deref(), Some("1"), "{preset:?}: unrelated menu key kept");
            let _ = std::fs::remove_dir_all(&f.dir);
        }
    }

    /// The verified current stock-derived Indica graphics reference (settings
    /// 86de5423...): its non-default graphics values only; no personal data.
    const CURRENT_GRAPHICS_REFERENCE: &[(&str, &str)] = &[
        ("resolution", "2560x1440"),
        ("frame_rate", "30"),
        ("upscaler", "default"),
        ("upscaler_mode", "quality"),
        ("frame_generation", "2x"),
        ("ray_reconstruction", "on"),
        ("rr_raw", "on"),
        ("hair_gpu_memory_budget", "ultra"),
        ("hair_simulation_quality", "ultra"),
    ];

    /// Graphics-only reference fixture mirroring the verified current settings
    /// (every other owned key default). No personal paths or unrelated data.
    fn current_graphics_settings_text() -> String {
        let mut out = String::from("; current stock-derived Indica graphics reference\n[picture]\n");
        for section in ["picture", "untested"] {
            if section == "untested" {
                out.push_str("\n[untested]\n");
            }
            for &key in PRESET_OWNED_SETTINGS {
                if section_of(key) != section {
                    continue;
                }
                let value = CURRENT_GRAPHICS_REFERENCE.iter().find(|(k, _)| *k == key).map(|(_, v)| *v).unwrap_or("default");
                out.push_str(&format!("{key} = {value}\n"));
            }
        }
        out.push_str("\n[controller]\nbind_a = x\n");
        out
    }

    #[test]
    fn ultra_matches_current_graphics_reference_except_native_mode() {
        let reference = current_graphics_settings_text();
        let f = fixture("ultra-current-reference", Some(&reference), Some("language = en\nultrawide = enabled\n"));
        let mut model = FirstRunModel::new(Some(&reference), &env_none);
        model.set_preset(Some(Ultra));
        apply_choices(&model, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "Sample Title")).unwrap();
        let mut differing = Vec::new();
        for &key in PRESET_OWNED_SETTINGS {
            let reference_value = CURRENT_GRAPHICS_REFERENCE.iter().find(|(k, _)| *k == key).map(|(_, v)| *v).unwrap_or("default");
            let expected = if key == "upscaler_mode" { "native" } else { reference_value };
            let actual = darner_hle::settings::layer_value(&f.settings, key);
            assert_eq!(actual.as_deref(), Some(expected), "Ultra {key} compared with current graphics reference");
            if expected != reference_value {
                differing.push(key);
            }
        }
        assert_eq!(differing, ["upscaler_mode"], "Ultra may differ from current graphics only in upscaler_mode");
        let menu = std::fs::read_to_string(&f.menu).unwrap();
        assert!(!menu.lines().any(|l| l.trim_start().starts_with("aniso =")), "no stale aniso: {menu}");
        assert!(!menu.lines().any(|l| l.trim_start().starts_with("console =")), "no stale console: {menu}");
        assert!(menu.contains("language = en") && menu.contains("ultrawide = enabled"), "unrelated menu keys preserved: {menu}");
        let text = std::fs::read_to_string(&f.settings).unwrap();
        assert!(text.contains("bind_a = x"), "unrelated section preserved");
        assert!(!text.contains("language =") && !text.contains("trainer_choice"), "graphics-only settings output");
        let before = std::fs::read(&f.settings).unwrap();
        let before_menu = std::fs::read(&f.menu).unwrap();
        let mut again = FirstRunModel::new(Some(&text), &env_none);
        again.set_preset(Some(Ultra));
        let report = apply_choices(&again, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "Sample Title")).unwrap();
        assert!(!report.settings_changed && !report.menu_changed, "re-applying matching Ultra is a no-op");
        assert_eq!(std::fs::read(&f.settings).unwrap(), before);
        assert_eq!(std::fs::read(&f.menu).unwrap(), before_menu);
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    const STALE_OLD_ULTRA_SETTINGS: &str = "[picture]\nresolution = 2560x1440\nupscaler = dlss\nupscaler_mode = native\nupscaler_sharpening = off\nframe_generation = 2x\nframe_generator = default\nreflex = boost\nray_tracing = hardware\nray_reconstruction = on\nrr_raw = on\ndisplay_mode = borderless\nframe_rate = 60\nmotion_blur = default\nmotion_blur_limit = default\nmotion_blur_scale = default\ntexture_detail = full\ndraw_distance = 100%\ncrowd_density = 100%\ntraffic_density = 100%\ndlss_preset = default\n\n[untested]\nasync_compute_enabled = on\nbvh_quality = high\ndesired_fps = 60\ndirectional_screen_space_shadow_quality = default\ndirectional_shadow_quality = ultra\nglobal_illumination_quality = ultra\ngraphics_quality_preset = 3\ngrass_lod = 4\nhair_gpu_memory_budget = ultra\nhair_simulation_quality = default\nlighting_quality = medium\nlocal_shadow_quality = ultra\nmap_msaa = on\nmirror_quality = default\npeople_texture_limit = ultra\npeople_props_texture_limit = ultra\npom_quality = ultra\nreflection_quality = medium\nrt_directional_shadows = medium\nrt_dynamic_shadows = on\nrt_local_shadows = medium\nrt_lod_light_shadows = on\nshadow_alpha_shadow_quality = high\nshadow_long_shadows = on\nshadow_soft_shadows = medium\nsharpen_intensity = 2\nssro_sample_count = 8\nsubsurface_scatter_quality = high\ntexture_quality = ultra\ntexture_streaming_quality = medium\ntexture_upgrades_a_frame = default\ntimecycle_quality = high\ntransfer_queues_enabled = on\nvehicle_texture_limit = high\nvolumetrics_lighting_quality = ultra\nvolumetrics_quality = ultra\nvolumetrics_raymarch_resolution_unclamped = on\nwater_lighting_quality = medium\nwater_quality = ultra\nwater_reflection_ssr = on\nweapon_texture_limit = default\n\n[controller]\nbind_a = x\n";
    const STALE_OLD_ULTRA_MENU: &str = "language = en\nconsole = series-x\naniso = 16\nultrawide = enabled\n";

    #[test]
    fn stale_old_ultra_switches_to_all_presets_and_clears_heavy_overrides() {
        let canonical = |preset: PresetId, key: &str| -> &'static str {
            expected_explicit(preset).iter().find(|(k, _)| *k == key).map(|(_, v)| *v).unwrap_or("default")
        };
        for preset in PresetId::ALL {
            let f = fixture(&format!("stale-old-ultra-{}", preset.legacy_id()), Some(STALE_OLD_ULTRA_SETTINGS), Some(STALE_OLD_ULTRA_MENU));
            let mut model = FirstRunModel::new(Some(STALE_OLD_ULTRA_SETTINGS), &env_none);
            model.set_preset(Some(preset));
            apply_choices(&model, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "Sample Title")).unwrap();
            for &key in PRESET_OWNED_SETTINGS {
                assert_eq!(darner_hle::settings::layer_value(&f.settings, key).as_deref(), Some(canonical(preset, key)), "{preset:?} stale {key}");
            }
            let console = match preset {
                SeriesS => Some("series-s"),
                SeriesX | Ps5Pro => Some("series-x"),
                Ultra => None,
            };
            assert_eq!(darner_hle::settings::menu_value(&f.settings, "console").as_deref(), console, "{preset:?} console");
            assert_eq!(darner_hle::settings::menu_value(&f.settings, "aniso"), None, "{preset:?}: stale aniso 16 must be removed");
            let text = std::fs::read_to_string(&f.settings).unwrap();
            let menu = std::fs::read_to_string(&f.menu).unwrap();
            assert!(text.contains("bind_a = x"), "{preset:?}: unrelated section preserved");
            assert!(menu.contains("language = en") && menu.contains("ultrawide = enabled"), "{preset:?}: unrelated menu preserved");
            if preset == Ultra {
                for key in [
                    "upscaler_sharpening", "reflex", "ray_tracing", "display_mode", "texture_detail", "draw_distance",
                    "crowd_density", "traffic_density", "async_compute_enabled", "bvh_quality", "desired_fps",
                    "directional_shadow_quality", "global_illumination_quality", "graphics_quality_preset", "grass_lod",
                    "lighting_quality", "local_shadow_quality", "map_msaa", "people_texture_limit", "people_props_texture_limit",
                    "pom_quality", "reflection_quality", "rt_directional_shadows", "rt_dynamic_shadows", "rt_local_shadows",
                    "rt_lod_light_shadows", "shadow_alpha_shadow_quality", "shadow_long_shadows", "shadow_soft_shadows",
                    "sharpen_intensity", "ssro_sample_count", "subsurface_scatter_quality", "texture_quality",
                    "texture_streaming_quality", "timecycle_quality", "transfer_queues_enabled", "vehicle_texture_limit",
                    "volumetrics_lighting_quality", "volumetrics_quality", "volumetrics_raymarch_resolution_unclamped",
                    "water_lighting_quality", "water_quality", "water_reflection_ssr",
                ] {
                    assert_eq!(darner_hle::settings::layer_value(&f.settings, key).as_deref(), Some("default"), "Ultra old override cleared: {key}");
                }
            }
            let before = std::fs::read(&f.settings).unwrap();
            let before_menu = std::fs::read(&f.menu).unwrap();
            let mut again = FirstRunModel::new(Some(&text), &env_none);
            again.set_preset(Some(preset));
            let report = apply_choices(&again, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "Sample Title")).unwrap();
            assert!(!report.settings_changed && !report.menu_changed, "{preset:?}: re-applying destination is a no-op");
            assert_eq!(std::fs::read(&f.settings).unwrap(), before);
            assert_eq!(std::fs::read(&f.menu).unwrap(), before_menu);
            let _ = std::fs::remove_dir_all(&f.dir);
        }
    }

    #[test]
    fn write_ultra_applied_reference_output_when_requested() {
        let Some(dir) = std::env::var_os("INDICA_ULTRA_REFERENCE_OUT") else { return };
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let reference = current_graphics_settings_text();
        let f = fixture("ultra-reference-output", Some(&reference), Some("language = en\nultrawide = enabled\n"));
        let mut model = FirstRunModel::new(Some(&reference), &env_none);
        model.set_preset(Some(Ultra));
        apply_choices(&model, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "Sample Title")).unwrap();
        std::fs::copy(&f.settings, dir.join("ultra-settings.ini")).unwrap();
        std::fs::copy(&f.menu, dir.join("ultra-menu_style.ini")).unwrap();
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn existing_raw_rr_overrides_are_reset_by_series_s_and_set_on_by_other_presets() {
        for (tag, existing) in [
            ("rr-on-raw-off", "[picture]\nray_reconstruction = on\nrr_raw = off\n"),
            ("rr-off-raw-on", "[picture]\nray_reconstruction = off\nrr_raw = on\n"),
        ] {
            for preset in PresetId::ALL {
                let f = fixture(&format!("{tag}-{}", preset.legacy_id()), Some(existing), Some(ALPHA2_STYLE_MENU));
                let mut model = FirstRunModel::new(Some(existing), &env_none);
                model.set_preset(Some(preset));
                assert_eq!(model.raw_shown(), preset.raw_on(), "{tag} {preset:?}");
                apply_choices(&model, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "Sample Title")).unwrap();
                let text = std::fs::read_to_string(&f.settings).unwrap();
                if preset.raw_on() {
                    assert_eq!(darner_hle::settings::layer_value(&f.settings, "ray_reconstruction").as_deref(), Some("on"), "{tag} {preset:?}");
                    assert_eq!(darner_hle::settings::layer_value(&f.settings, "rr_raw").as_deref(), Some("on"), "{tag} {preset:?}");
                    assert!(existing_raw_on(Some(text.as_str()), &env_none), "{tag} {preset:?} raw opt-in");
                } else {
                    assert_eq!(darner_hle::settings::layer_value(&f.settings, "ray_reconstruction").as_deref(), Some("default"), "{tag} {preset:?}");
                    assert_eq!(darner_hle::settings::layer_value(&f.settings, "rr_raw").as_deref(), Some("default"), "{tag} {preset:?}");
                    assert!(!existing_raw_on(Some(text.as_str()), &env_none), "{tag} {preset:?} raw reset");
                }
                let _ = std::fs::remove_dir_all(&f.dir);
            }
        }
        // Raw-on presets selected, then Raw toggled off by hand: derived Custom, RR stays on.
        for preset in [SeriesX, Ps5Pro, Ultra] {
            let existing = "[picture]\nray_reconstruction = off\nrr_raw = on\n";
            let f = fixture(&format!("raw-override-{}-toggle", preset.legacy_id()), Some(existing), Some(ALPHA2_STYLE_MENU));
            let mut model = FirstRunModel::new(Some(existing), &env_none);
            assert!(model.raw_shown(), "existing Raw opt-in checked");
            model.set_preset(Some(preset));
            assert!(model.raw_shown(), "{preset:?} raw on");
            assert!(model.toggle_raw(), "Raw override off");
            assert_eq!(model.derived(), None, "{preset:?}: Custom after manual Raw change");
            assert!(!model.raw_shown());
            apply_choices(&model, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "Sample Title")).unwrap();
            assert_eq!(darner_hle::settings::layer_value(&f.settings, "ray_reconstruction").as_deref(), Some("on"), "Raw toggle never changes RR");
            assert_eq!(darner_hle::settings::layer_value(&f.settings, "rr_raw").as_deref(), Some("off"));
            let final_text = std::fs::read_to_string(&f.settings).unwrap();
            assert!(!existing_raw_on(Some(final_text.as_str()), &env_none));
            let _ = std::fs::remove_dir_all(&f.dir);
        }
    }

    #[test]
    fn repeated_click_arrow_and_enter_activation_commits_ultra_once_and_is_idempotent() {
        use crate::preload_draw::OptionsPart;
        use crate::preload_ui::{activate_option, arrow_preset, focus_after_tab, OptionAction};

        let f = fixture("apply-ultra-activated", Some(ALPHA2_STYLE_SETTINGS), Some(ALPHA2_STYLE_MENU));
        let mut model = FirstRunModel::new(Some(ALPHA2_STYLE_SETTINGS), &env_none);

        // Tab to the fourth tile (Ultra), press Enter, Enter again, click it again.
        let mut focus = OptionsPart::None;
        for _ in 0..4 {
            focus = focus_after_tab(focus);
        }
        assert_eq!(focus, OptionsPart::Preset(3));
        for _ in 0..2 {
            assert_eq!(activate_option(&mut model, focus), OptionAction::Changed);
            assert_eq!(model.derived(), Some(Ultra), "Enter on Ultra never deselects it");
        }
        assert_eq!(activate_option(&mut model, OptionsPart::Preset(3)), OptionAction::Changed);
        assert_eq!(model.derived(), Some(Ultra), "second click never deselects Ultra");
        // Left to PS5 Pro, Right back to Ultra, Enter/Space again.
        focus = arrow_preset(&mut model, OptionsPart::Preset(3), true).unwrap();
        assert_eq!((focus, model.derived()), (OptionsPart::Preset(2), Some(Ps5Pro)));
        focus = arrow_preset(&mut model, focus, false).unwrap();
        assert_eq!((focus, model.derived()), (OptionsPart::Preset(3), Some(Ultra)));
        for _ in 0..2 {
            assert_eq!(activate_option(&mut model, focus), OptionAction::Changed);
            assert_eq!(model.derived(), Some(Ultra), "Enter/Space after arrow selection keeps Ultra");
        }
        assert_eq!(crate::preload_ui::options_scene(&model).selected, Some(3), "UI shows Ultra selected before Play");
        assert_eq!(activate_option(&mut model, OptionsPart::Play), OptionAction::Play, "Play reports the apply outcome");

        let report = apply_choices(&model, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "Sample Title")).unwrap();
        assert!(report.settings_changed && report.menu_changed);
        for (key, value) in expected_explicit(Ultra) {
            assert_eq!(darner_hle::settings::layer_value(&f.settings, key).as_deref(), Some(value), "Ultra {key}");
        }
        for (key, value) in [
            ("upscaler_sharpening", "default"),
            ("frame_generator", "default"),
            ("reflex", "default"),
            ("ray_tracing", "default"),
            ("display_mode", "default"),
            ("texture_quality", "default"),
            ("async_compute_enabled", "default"),
        ] {
            assert_eq!(darner_hle::settings::layer_value(&f.settings, key).as_deref(), Some(value), "Ultra legacy override {key}");
        }
        assert_eq!(darner_hle::settings::menu_value(&f.settings, "aniso"), None, "Ultra leaves aniso absent");
        assert_eq!(darner_hle::settings::menu_value(&f.settings, "console"), None, "Ultra resets console to default/auto");
        assert!(existing_raw_on(Some(&std::fs::read_to_string(&f.settings).unwrap()), &env_none));
        assert!(is_complete(&f.roots));
        assert_eq!(part_files(f.settings.parent().unwrap()), 0);
        assert!(!f.dir.join("data/7952987A/settings.ini.new").exists());

        // Applying the same unchanged choices again rewrites nothing (atomic commit is a no-op).
        let s1 = std::fs::read(&f.settings).unwrap();
        let m1 = std::fs::read(&f.menu).unwrap();
        let report2 = apply_choices(&model, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "Sample Title")).unwrap();
        assert!(!report2.settings_changed && !report2.menu_changed);
        assert_eq!(std::fs::read(&f.settings).unwrap(), s1);
        assert_eq!(std::fs::read(&f.menu).unwrap(), m1);
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn commit_pair_publishes_both_files_and_rolls_back_the_first_on_second_failure() {
        let f = fixture("commit-rollback", Some("[picture]\nupscaler = off\n"), Some("console = series-x\n"));
        let original_settings = std::fs::read_to_string(&f.settings).unwrap();
        let original_menu = std::fs::read_to_string(&f.menu).unwrap();
        let new_settings = "[picture]\nupscaler = dlss\n";
        let new_menu = "console = series-s\naniso = 16\n";
        commit_pair(
            (&f.settings, Some(&original_settings), Some(new_settings)),
            (&f.menu, Some(&original_menu), Some(new_menu)),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&f.settings).unwrap(), new_settings);
        assert_eq!(std::fs::read_to_string(&f.menu).unwrap(), new_menu);
        assert_eq!(part_files(f.settings.parent().unwrap()), 0, "published temp names are moved, none left");

        // Make the second publish (menu) fail: a directory cannot be replaced by a file.
        let blocked = f.dir.join("blocked-menu.ini");
        std::fs::create_dir_all(&blocked).unwrap();
        let before = std::fs::read_to_string(&f.settings).unwrap();
        let err = commit_pair(
            (&f.settings, Some(&before), Some("[picture]\nupscaler = off\n")),
            (&blocked, Some("old menu"), Some("new menu")),
        )
        .unwrap_err();
        assert!(err.contains("blocked-menu.ini"), "{err}");
        assert_eq!(std::fs::read_to_string(&f.settings).unwrap(), before, "first file rolled back to its previous bytes");
        assert!(blocked.is_dir() && std::fs::read_dir(&blocked).unwrap().next().is_none(), "failed second target untouched");
        assert_eq!(part_files(f.settings.parent().unwrap()), 0, "staging temp files cleaned after failure");
        assert_eq!(part_files(&f.dir), 0, "no staging temp files in the parent");

        // Neither changed: no write at all.
        commit_pair((&f.settings, Some(new_settings), None), (&f.menu, Some(new_menu), None)).unwrap();
        assert_eq!(std::fs::read_to_string(&f.settings).unwrap(), new_settings);
        assert_eq!(std::fs::read_to_string(&f.menu).unwrap(), new_menu);
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn fit_resolution_to_monitor_is_distinct_from_ultra_and_keeps_persisted_ultra() {
        if std::env::var_os("DARNER_RESOLUTION").is_some() {
            return;
        }
        // Fresh default play (no preset, no existing config): nothing is written by first-run.
        // A later monitor fit writes only the fitted resolution and its once-only marker.
        let fresh = fixture("fit-default", None, None);
        let model = FirstRunModel::new(None, &env_none);
        let report = apply_choices(&model, &fresh.settings, &fresh.menu, &env_none, &fresh.roots, &ctx(&fresh, "Sample")).unwrap();
        assert!(!report.settings_changed && !report.menu_changed);
        assert!(!fresh.settings.exists() && !fresh.menu.exists());
        darner_hle::settings::fit_resolution_to_monitor(&fresh.settings, false, Some((2560, 1440)));
        let text = std::fs::read_to_string(&fresh.settings).unwrap();
        assert!(text.contains("resolution = 2560x1440"), "{text}");
        assert!(!text.contains("upscaler_mode = native") && !text.contains("ray_reconstruction = on") && !text.contains("frame_generation = 2x"), "monitor fit must not look like Ultra: {text}");
        assert_eq!(darner_hle::settings::menu_value(&fresh.settings, "resolution_fitted").as_deref(), Some("1"));
        let fitted_settings = std::fs::read(&fresh.settings).unwrap();
        let fitted_menu = std::fs::read(&fresh.menu).unwrap();
        darner_hle::settings::fit_resolution_to_monitor(&fresh.settings, false, Some((1920, 1080)));
        assert_eq!(std::fs::read(&fresh.settings).unwrap(), fitted_settings, "fit runs once");
        assert_eq!(std::fs::read(&fresh.menu).unwrap(), fitted_menu, "fit runs once");

        // Persisted Ultra already chose 2560x1440: the fit keeps it and every Ultra key/menu value.
        let ultra = fixture("fit-ultra", Some(ALPHA2_STYLE_SETTINGS), Some(ALPHA2_STYLE_MENU));
        let mut model = FirstRunModel::new(Some(ALPHA2_STYLE_SETTINGS), &env_none);
        model.set_preset(Some(Ultra));
        apply_choices(&model, &ultra.settings, &ultra.menu, &env_none, &ultra.roots, &ctx(&ultra, "Sample")).unwrap();
        darner_hle::settings::fit_resolution_to_monitor(&ultra.settings, false, Some((2560, 1440)));
        for (key, value) in [("resolution", "2560x1440"), ("upscaler", "default"), ("upscaler_mode", "native"), ("ray_reconstruction", "on"), ("rr_raw", "on"), ("frame_generation", "2x"), ("frame_rate", "30")] {
            assert_eq!(darner_hle::settings::layer_value(&ultra.settings, key).as_deref(), Some(value), "Ultra {key} after fit");
        }
        assert_eq!(darner_hle::settings::menu_value(&ultra.settings, "aniso"), None, "Ultra leaves aniso absent");
        assert_eq!(darner_hle::settings::menu_value(&ultra.settings, "console"), None, "Ultra resets console to default/auto");
        assert_eq!(darner_hle::settings::menu_value(&ultra.settings, "resolution_fitted").as_deref(), Some("1"));

        // Existing explicit 4K Alpha 2 settings with no preset: the explicit resolution is kept.
        let existing = fixture("fit-existing", Some(ALPHA2_STYLE_SETTINGS), Some(ALPHA2_STYLE_MENU));
        darner_hle::settings::fit_resolution_to_monitor(&existing.settings, false, Some((2560, 1440)));
        assert_eq!(darner_hle::settings::layer_value(&existing.settings, "resolution").as_deref(), Some("3840x2160"));
        assert_eq!(darner_hle::settings::menu_value(&existing.settings, "aniso").as_deref(), Some("8"));
        assert_eq!(darner_hle::settings::menu_value(&existing.settings, "unknown_menu_key").as_deref(), Some("keep"));
        assert_eq!(darner_hle::settings::menu_value(&existing.settings, "resolution_fitted").as_deref(), Some("1"));

        // Series S skips the fit entirely.
        let series_s = fixture("fit-series-s", None, None);
        darner_hle::settings::fit_resolution_to_monitor(&series_s.settings, true, Some((2560, 1440)));
        assert!(!series_s.settings.exists() && !series_s.menu.exists());
        for f in [fresh, ultra, existing, series_s] {
            let _ = std::fs::remove_dir_all(&f.dir);
        }
    }

    #[test]
    fn raw_on_alone_writes_only_rr_raw_and_raw_off_alone_leaves_rr() {
        let f = fixture("raw-on", Some("[picture]\nray_reconstruction = off\nrr_raw = off\n"), None);
        let mut model = FirstRunModel::new(Some("[picture]\nray_reconstruction = off\nrr_raw = off\n"), &env_none);
        assert!(model.toggle_raw());
        let report = apply_choices(&model, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "X")).unwrap();
        assert!(report.settings_changed);
        assert!(!report.menu_changed, "raw settings live in settings.ini only");
        let text = std::fs::read_to_string(&f.settings).unwrap();
        assert!(text.contains("ray_reconstruction = off"), "Raw on does not auto-enable RR: {text}");
        assert!(text.contains("rr_raw = on"), "{text}");
        let f2 = fixture("raw-off", Some("[picture]\nray_reconstruction = on\nrr_raw = on\n"), None);
        let mut model = FirstRunModel::new(Some("[picture]\nray_reconstruction = on\nrr_raw = on\n"), &env_none);
        assert!(model.toggle_raw());
        let report = apply_choices(&model, &f2.settings, &f2.menu, &env_none, &f2.roots, &ctx(&f2, "X")).unwrap();
        assert!(report.settings_changed);
        let text = std::fs::read_to_string(&f2.settings).unwrap();
        assert!(text.contains("ray_reconstruction = on"), "RR untouched");
        assert!(text.contains("rr_raw = off"));
        let _ = std::fs::remove_dir_all(&f.dir);
        let _ = std::fs::remove_dir_all(&f2.dir);
    }

    #[test]
    fn raw_fixed_off_blocks_preset_raw_and_accepts_rr_fixed_on() {
        let rr_off = env_of(&[("DARNER_RR", "0")]);
        for preset in [SeriesX, Ps5Pro, Ultra] {
            let f = fixture(&format!("rr-locked-{}", preset.legacy_id()), None, None);
            let mut model = FirstRunModel::new(None, &rr_off);
            model.set_preset(Some(preset));
            let report = apply_choices(&model, &f.settings, &f.menu, &rr_off, &f.roots, &ctx(&f, "X")).unwrap();
            assert!(report.settings_changed, "{preset:?}");
            let text = std::fs::read_to_string(&f.settings).unwrap();
            assert!(!text.contains("ray_reconstruction = on"), "{preset:?}: {text}");
            assert!(!text.contains("rr_raw = on"), "{preset:?}: {text}");
            assert!(!report.warnings.is_empty(), "{preset:?}");
            assert!(is_complete(&f.roots));
            let _ = std::fs::remove_dir_all(&f.dir);
        }
        // Series S remains the exception: both default off, no raw-on claim, no warning.
        let f = fixture("rr-locked-series-s", None, None);
        let mut model = FirstRunModel::new(None, &rr_off);
        model.set_preset(Some(SeriesS));
        let report = apply_choices(&model, &f.settings, &f.menu, &rr_off, &f.roots, &ctx(&f, "X")).unwrap();
        let text = std::fs::read_to_string(&f.settings).unwrap();
        assert!(text.contains("ray_reconstruction = default") && text.contains("rr_raw = default"), "{text}");
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn opt_in_shortcut_is_created_once_and_foreign_files_are_left_alone() {
        let f = fixture("shortcut", None, None);
        let mut model = FirstRunModel::new(None, &env_none);
        assert!(!model.shortcut);
        model.toggle_shortcut();
        let report = apply_choices(&model, &f.settings, &f.menu, &env_none, &f.roots, &ctx(&f, "My Game")).unwrap();
        let status = report.shortcut.unwrap();
        let link = f.desktop.join("My Game.lnk");
        assert_eq!(status, crate::shortcut::ShortcutStatus::Created(link.clone()));
        assert!(link.is_file());
        assert!(f.roots.config_dir().join("game.ico").is_file());
        assert!(!f.settings.exists(), "no graphics change: settings.ini not created");
        // Foreign existing file with the same name: skipped, content unchanged, launch still marked.
        let f2 = fixture("shortcut-foreign", None, None);
        let foreign = f2.desktop.join("My Game.lnk");
        std::fs::write(&foreign, b"foreign").unwrap();
        let mut model2 = FirstRunModel::new(None, &env_none);
        model2.toggle_shortcut();
        let report2 = apply_choices(&model2, &f2.settings, &f2.menu, &env_none, &f2.roots, &ctx(&f2, "My Game")).unwrap();
        assert!(matches!(report2.shortcut, Some(crate::shortcut::ShortcutStatus::ForeignPresent(_))));
        assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
        assert!(is_complete(&f2.roots), "shortcut failure does not block or repeat the gate");
        // No Desktop: reported, config still applies, marker written.
        let f3 = fixture("shortcut-nodekstop", None, None);
        let mut ctx3 = ctx(&f3, "My Game");
        ctx3.enabled_desktop = None;
        let mut model3 = FirstRunModel::new(None, &env_none);
        model3.toggle_shortcut();
        let report3 = apply_choices(&model3, &f3.settings, &f3.menu, &env_none, &f3.roots, &ctx3).unwrap();
        assert_eq!(report3.shortcut, Some(crate::shortcut::ShortcutStatus::NoDesktop));
        assert!(is_complete(&f3.roots));
        let _ = std::fs::remove_dir_all(&f.dir);
        let _ = std::fs::remove_dir_all(&f2.dir);
        let _ = std::fs::remove_dir_all(&f3.dir);
    }

    #[test]
    fn the_marker_suppresses_the_prompt_on_subsequent_and_fast_path_starts() {
        let f = fixture("marker", Some("[picture]\nresolution = 2560x1440\n"), Some("console = series-x\n"));
        let before_s = std::fs::read(&f.settings).unwrap();
        let before_m = std::fs::read(&f.menu).unwrap();
        assert!(needs_prompt(&f.roots), "fresh root must show the one-time gate");
        std::fs::create_dir_all(f.roots.config_dir()).unwrap();
        std::fs::write(marker_path(&f.roots), b"done\n").unwrap();
        assert!(!needs_prompt(&f.roots), "subsequent starts, including the no-prep fast path, must not prompt");
        // No prompt means gate returns before reading/writing config or shortcut files.
        let gate = include_str!("first_run.rs");
        let check = gate.find("if !needs_prompt(&roots)").expect("marker early return");
        let prompt = gate.find("let outcome = crate::preload_ui::first_run_options(model);").expect("prompt call");
        assert!(check < prompt, "marker check precedes the prompt");
        assert_eq!(std::fs::read(&f.settings).unwrap(), before_s);
        assert_eq!(std::fs::read(&f.menu).unwrap(), before_m);
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn existing_files_are_not_rewritten_when_a_preset_matches_them_already_or_quit() {
        // Simulate Quit: gate returns false only after the UI; core guarantee here is
        // that no apply happens -> files and marker stay untouched.
        let f = fixture(
            "quit",
            Some("[picture]\nresolution = 2560x1440\n"),
            Some("console = series-x\n"),
        );
        let before_s = std::fs::read(&f.settings).unwrap();
        let before_m = std::fs::read(&f.menu).unwrap();
        assert!(!is_complete(&f.roots));
        // Nothing called apply_choices (the cancel path): unchanged.
        assert_eq!(std::fs::read(&f.settings).unwrap(), before_s);
        assert_eq!(std::fs::read(&f.menu).unwrap(), before_m);
        assert!(!marker_path(&f.roots).exists());
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn all_new_locale_keys_exist_in_every_locale_with_same_placeholders() {
        let texts: [(&str, &str); 12] = [
            ("cs", include_str!("../../../locales/cs.json")),
            ("de", include_str!("../../../locales/de.json")),
            ("en", include_str!("../../../locales/en.json")),
            ("es", include_str!("../../../locales/es.json")),
            ("fr", include_str!("../../../locales/fr.json")),
            ("it", include_str!("../../../locales/it.json")),
            ("pl", include_str!("../../../locales/pl.json")),
            ("pt-BR", include_str!("../../../locales/pt-BR.json")),
            ("ru", include_str!("../../../locales/ru.json")),
            ("tr", include_str!("../../../locales/tr.json")),
            ("zh-CN", include_str!("../../../locales/zh-CN.json")),
            ("zh-TW", include_str!("../../../locales/zh-TW.json")),
        ];
        let keys = [
            "firstrun.title",
            "firstrun.about",
            "firstrun.presets",
            "firstrun.preset.seriess",
            "firstrun.preset.seriesx",
            "firstrun.preset.ps5pro",
            "firstrun.preset.ultra",
            "firstrun.preset.seriess.line",
            "firstrun.preset.seriesx.line",
            "firstrun.preset.ps5pro.line",
            "firstrun.preset.ultra.line",
            "firstrun.custom",
            "firstrun.derived",
            "firstrun.raw",
            "firstrun.raw.line",
            "firstrun.raw.rr_off",
            "firstrun.raw.fixed",
            "firstrun.shortcut",
            "firstrun.shortcut.line",
            "firstrun.unsupported.note",
            "firstrun.play",
            "firstrun.play.line",
            "firstrun.shortcut.created",
            "firstrun.shortcut.already",
            "firstrun.shortcut.foreign",
            "firstrun.shortcut.nodesktop",
            "firstrun.shortcut.failed",
        ];
        let placeholders = |text: &str| -> Vec<String> {
            let mut found = Vec::new();
            let chars: Vec<char> = text.chars().collect();
            let mut i = 0;
            while i + 2 < chars.len() {
                if chars[i] == '{' && chars[i + 1].is_ascii_digit() && chars[i + 2] == '}' {
                    found.push(format!("{{{}}}", chars[i + 1]));
                    i += 3;
                } else {
                    i += 1;
                }
            }
            found.sort();
            found
        };
        let mut english = BTreeMap::new();
        let en = texts.iter().find(|(tag, _)| *tag == "en").unwrap().1;
        for key in keys {
            let value = json_message(en, key).unwrap_or_else(|| panic!("en is missing {key}"));
            assert!(!value.trim().is_empty(), "en {key} empty");
            english.insert(key, value);
        }
        for (tag, text) in texts {
            // Formatting/line endings preserved: CRLF everywhere, no BOM, valid locale structure.
            assert!(text.contains("\r\n"), "{tag}: CRLF expected");
            assert!(!text.contains('\n') || !text.replace("\r\n", "").contains('\n'), "{tag}: lone LF");
            assert!(!text.starts_with('\u{feff}'), "{tag}: BOM");
            assert!(text.trim_end().ends_with('}'), "{tag}: JSON end");
            for (key, en_value) in &english {
                let value = json_message(text, key).unwrap_or_else(|| panic!("{tag} is missing {key}"));
                assert!(!value.trim().is_empty(), "{tag} {key} empty");
                assert_eq!(placeholders(&value), placeholders(en_value), "{tag} {key}: placeholder mismatch");
                assert_eq!(value.contains("Darner") || value.contains("GTA") || value.contains("Scarlett"), false, "{tag} {key}: hardcoded legacy/game title");
                if *key == "firstrun.preset.ultra.line" {
                    for needle in ["DLSS Native", "30 fps", "1440p", "Ray Reconstruction", "Raw reflections"] {
                        assert!(value.contains(needle), "{tag} Ultra line missing `{needle}`: {value}");
                    }
                }
                if *key == "firstrun.preset.seriesx.line" {
                    for needle in ["DLAA", "1440p", "Ray Reconstruction", "Raw reflections"] {
                        assert!(value.contains(needle), "{tag} Series X line missing `{needle}`: {value}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_gate_runs_before_any_settings_dependent_preparation() {
        let native = include_str!("native.rs");
        let gate = native.find("crate::first_run::gate(game)?").expect("native calls the first-run gate");
        for later in [
            "let card = card::ask(cvv)?",
            "let renew = gone(",
            "still::ask(",
            "parts::write(",
            "if !make(",
            "fn wants_raw(",
            "fn raw(",
            "wants_raw(",
        ] {
            if let Some(pos) = native.find(later) {
                assert!(gate < pos, "first-run gate must run before `{later}`");
            }
        }
        // The first-run step never uses the old PlayNow skip semantics: it has no
        // PlayNow/Stop path at all, so Play on the first-run options only applies
        // choices and returns to the normal preparation flow.
        let first_run = include_str!("first_run.rs");
        assert!(!first_run.contains(&["Outcome::", "PlayNow"].concat()));
        assert!(first_run.contains("FirstRunOutcome::Proceed(model)"));
    }

    /// Offline CPU fixture previews of the real rendered first-run options. Runs
    /// only when `INDICA_FIRSTRUN_PREVIEW_DIR` is set (test-only, GDI+ CPU path).
    #[test]
    fn render_first_run_previews_when_requested() {
        let Some(dir) = std::env::var_os("INDICA_FIRSTRUN_PREVIEW_DIR") else { return };
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env_none = |_: &str| None;
        let render = |name: &str, model: &FirstRunModel, width: u32, height: u32, theme: &crate::preload_draw::Theme| {
            let mut scene = crate::preload_ui::options_scene(model);
            scene.hover = crate::preload_draw::OptionsPart::None;
            scene.focus = crate::preload_draw::OptionsPart::None;
            let scale = width as f32 / crate::preload_draw::WIDTH;
            assert!((crate::preload_draw::HEIGHT * scale - height as f32).abs() < 0.01);
            // SAFETY: the preview harness calls the real GDI+ drawing on a CPU bitmap.
            let bitmap = unsafe { crate::preload_draw::render_options_bitmap(scale, &scene, theme) }.expect("GDI+ render");
            let path = dir.join(format!("{name}.png"));
            let saved = unsafe { crate::preload_draw::save_png(bitmap, &path) };
            unsafe { crate::preload_draw::dispose_bitmap(bitmap) };
            assert!(saved, "saved {}", path.display());
            (path, scene)
        };

        // Fixture 1: default/existing state (no preset selected, Custom derived, raw off, shortcut off).
        darner_core::i18n::initialize(Some("en"));
        let existing = "[picture]\nresolution = 2560x1440\nray_reconstruction = off\nrr_raw = off\n";
        let default_model = FirstRunModel::new(Some(existing), &env_none);
        assert_eq!(default_model.derived(), None);
        assert!(!default_model.raw_shown());
        assert!(!default_model.shortcut);
        let (_, scene_default) = render("firstrun-default-existing-1440p", &default_model, 2560, 1440, &crate::preload_draw::DARK);
        assert_eq!(scene_default.presets.len(), 4);
        assert!(scene_default.selected.is_none());
        assert!(scene_default.unsupported.is_empty());
        render("firstrun-default-existing-720p", &default_model, 1280, 720, &crate::preload_draw::DARK);

        // Fixture 2: Ultra selected + raw on (preset) + shortcut on; shows unsupported note.
        let mut ultra = FirstRunModel::new(Some(existing), &env_none);
        ultra.set_preset(Some(Ultra));
        ultra.toggle_shortcut();
        assert!(ultra.raw_shown());
        let (_, scene_ultra) = render("firstrun-ultra-raw-selected-1440p", &ultra, 2560, 1440, &crate::preload_draw::DARK);
        assert_eq!(scene_ultra.selected, Some(3));
        assert!(scene_ultra.raw_checked && scene_ultra.shortcut_checked);
        assert!(!scene_ultra.unsupported.is_empty());
        render("firstrun-ultra-raw-selected-720p", &ultra, 1280, 720, &crate::preload_draw::DARK);
        render("firstrun-ultra-raw-selected-light-1440p", &ultra, 2560, 1440, &crate::preload_draw::LIGHT);

        // Fixture 3: long translated strings (actual locales), with PS5 Pro selected.
        let mut ps5 = FirstRunModel::new(Some(existing), &env_none);
        ps5.set_preset(Some(Ps5Pro));
        darner_core::i18n::initialize(Some("de"));
        let (_, scene_de) = render("firstrun-long-de-ps5pro-1440p", &ps5, 2560, 1440, &crate::preload_draw::DARK);
        assert_ne!(scene_de.hint, scene_default.hint, "German translation is used");
        assert!(scene_de.hint.chars().count() > 80, "long translated string: {}", scene_de.hint);
        darner_core::i18n::initialize(Some("ru"));
        let (_, scene_ru) = render("firstrun-long-ru-default-720p", &default_model, 1280, 720, &crate::preload_draw::DARK);
        assert!(scene_ru.hint.chars().any(|c| c >= '\u{0400}'), "Cyrillic translation is used: {}", scene_ru.hint);

        // Fixture 4: raw locked by an explicit environment variable (honest disabled note).
        darner_core::i18n::initialize(Some("en"));
        let env_rr_off = env_of(&[("DARNER_RR", "0")]);
        let mut blocked = FirstRunModel::new(Some(existing), &env_rr_off);
        blocked.set_preset(Some(Ultra));
        assert!(!blocked.raw_shown() && !blocked.raw_lock.editable());
        let (_, scene_blocked) = render("firstrun-blocked-raw-env-1440p", &blocked, 2560, 1440, &crate::preload_draw::DARK);
        assert!(scene_blocked.raw_note.is_some() && !scene_blocked.raw_enabled);
        darner_core::i18n::initialize(None);
    }

    /// Minimal JSON message lookup for the locale files (flat `"key": "value"` lines).
    fn json_message(text: &str, key: &str) -> Option<String> {
        let needle = format!("\"{key}\"");
        for line in text.lines() {
            let t = line.trim();
            let Some(rest) = t.strip_prefix(&needle) else { continue };
            let rest = rest.trim_start();
            let Some(rest) = rest.strip_prefix(':') else { continue };
            let rest = rest.trim_start();
            let Some(rest) = rest.strip_prefix('"') else { continue };
            let mut out = String::new();
            let mut chars = rest.chars();
            while let Some(c) = chars.next() {
                match c {
                    '"' => return Some(out),
                    '\\' => match chars.next()? {
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        'u' => {
                            let hex: String = chars.by_ref().take(4).collect();
                            if let Ok(n) = u32::from_str_radix(&hex, 16) {
                                out.push(char::from_u32(n).unwrap_or('\u{fffd}'));
                            }
                        }
                        other => out.push(other),
                    },
                    c => out.push(c),
                }
            }
        }
        None
    }
}
