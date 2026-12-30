//! Indica's picture presets in F10, aligned with the first-run four: Series S
//! (legacy `balanced`), Series X (`console`), PS5 Pro (`ps5pronative`) and
//! Ultra (`quality`). The PRESETS row chooses one of those four; Custom is
//! derived whenever the stored preset-owned settings do not match any of the
//! four destination states (for example after a manual change).
//!
//! A preset owns exactly the settings any of the four presets writes or resets
//! in the Indica contract (`apps/darner/src/first_run.rs`): the 53 reset keys,
//! the seven explicit non-reset keys (resolution, display_mode, frame_rate,
//! reflex, motion_blur, motion_blur_limit, motion_blur_scale) and the menu
//! console/aniso keys. Applying a preset writes every owned key to the
//! destination's explicit value or default, so stale values from a previous
//! preset never leak, and never touches anything else (personal CAS sharpener
//! filter, controls/keybinds, ultrawide, unknown keys, comments and unrelated
//! sections stay as they are).
//!
//! The other rows of Darner's F1 (SHARPENER, TEXTURE LOD BIAS, card names and
//! dimmed unavailable rows) are unchanged.

use std::sync::Mutex;

use super::State;
use super::extra::{self, STARTS};
use super::menu;

/// The PRESETS row's key, a `STARTS` entry.
pub(super) const PRESET: &str = "picture_preset";

/// The four named Indica presets, in the first-run order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NamedPreset {
    SeriesS,
    SeriesX,
    Ps5Pro,
    Ultra,
}

impl NamedPreset {
    pub(super) const ALL: [NamedPreset; 4] =
        [NamedPreset::SeriesS, NamedPreset::SeriesX, NamedPreset::Ps5Pro, NamedPreset::Ultra];

    /// The legacy contract id stored in menu_style.ini as `picture_preset`.
    pub(super) fn id(self) -> &'static str {
        match self {
            NamedPreset::SeriesS => "balanced",
            NamedPreset::SeriesX => "console",
            NamedPreset::Ps5Pro => "ps5pronative",
            NamedPreset::Ultra => "quality",
        }
    }

    fn from_id(id: &str) -> Option<NamedPreset> {
        NamedPreset::ALL.into_iter().find(|preset| preset.id() == id)
    }

    /// The console key this preset writes in menu_style.ini; `None` resets it.
    fn console(self) -> Option<&'static str> {
        match self {
            NamedPreset::SeriesS => Some("series-s"),
            NamedPreset::SeriesX | NamedPreset::Ps5Pro => Some("series-x"),
            NamedPreset::Ultra => None,
        }
    }

    /// The anisotropic filtering key this preset writes in menu_style.ini;
    /// `None` removes it (the layer's 16x default).
    fn aniso(self) -> Option<&'static str> {
        match self {
            NamedPreset::Ultra => Some("16"),
            _ => None,
        }
    }

    /// Explicit values of this preset, matching the legacy contract / first-run
    /// mapping. Anything in [`OWNED_SETTINGS`] not listed here is reset to its
    /// default (`None`).
    fn explicit(self) -> &'static [(&'static str, &'static str)] {
        match self {
            NamedPreset::SeriesS => &[
                ("upscaler", "off"),
                ("upscaler_mode", "quality"),
                ("upscaler_sharpening", "off"),
                ("frame_generation", "off"),
                ("ray_tracing", "default"),
                ("texture_detail", "full"),
                ("draw_distance", "100%"),
                ("crowd_density", "100%"),
                ("traffic_density", "100%"),
            ],
            NamedPreset::SeriesX => &[
                ("upscaler", "off"),
                ("upscaler_mode", "quality"),
                ("upscaler_sharpening", "off"),
                ("frame_generation", "off"),
                ("ray_tracing", "default"),
                ("ray_reconstruction", "on"),
                ("rr_raw", "on"),
                ("texture_detail", "full"),
                ("draw_distance", "100%"),
                ("crowd_density", "100%"),
                ("traffic_density", "100%"),
                ("frame_rate", "default"),
            ],
            NamedPreset::Ps5Pro => &[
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
            NamedPreset::Ultra => &[
                ("upscaler", "dlss"),
                // User direction: Ultra is DLSS at native 1.0 (DLAA); manual Quality stays available.
                ("upscaler_mode", "native"),
                ("upscaler_sharpening", "off"),
                ("ray_reconstruction", "on"),
                ("frame_generation", "2x"),
                ("frame_generator", "default"),
                ("reflex", "boost"),
                ("ray_tracing", "hardware"),
                ("rr_raw", "on"),
                ("texture_detail", "full"),
                ("draw_distance", "100%"),
                ("crowd_density", "100%"),
                ("traffic_density", "100%"),
                ("display_mode", "borderless"),
                ("resolution", "2560x1440"),
                ("async_compute_enabled", "on"),
                ("bvh_quality", "high"),
                ("desired_fps", "60"),
                ("directional_shadow_quality", "ultra"),
                ("frame_rate", "60"),
                ("global_illumination_quality", "ultra"),
                ("graphics_quality_preset", "3"),
                ("grass_lod", "4"),
                ("hair_gpu_memory_budget", "ultra"),
                ("lighting_quality", "medium"),
                ("local_shadow_quality", "ultra"),
                ("map_msaa", "on"),
                ("people_texture_limit", "ultra"),
                ("people_props_texture_limit", "ultra"),
                ("pom_quality", "ultra"),
                ("reflection_quality", "medium"),
                ("rt_directional_shadows", "medium"),
                ("rt_dynamic_shadows", "on"),
                ("rt_local_shadows", "medium"),
                ("rt_lod_light_shadows", "on"),
                ("shadow_alpha_shadow_quality", "high"),
                ("shadow_long_shadows", "on"),
                ("shadow_soft_shadows", "medium"),
                ("sharpen_intensity", "2"),
                ("ssro_sample_count", "8"),
                ("subsurface_scatter_quality", "high"),
                ("texture_quality", "ultra"),
                ("texture_streaming_quality", "medium"),
                ("timecycle_quality", "high"),
                ("transfer_queues_enabled", "on"),
                ("vehicle_texture_limit", "high"),
                ("volumetrics_lighting_quality", "ultra"),
                ("volumetrics_quality", "ultra"),
                ("volumetrics_raymarch_resolution_unclamped", "on"),
                ("water_lighting_quality", "medium"),
                ("water_quality", "ultra"),
                ("water_reflection_ssr", "on"),
            ],
        }
    }

    fn setting_text(self, key: &str) -> Option<&'static str> {
        self.explicit().iter().find(|(name, _)| *name == key).map(|(_, value)| *value)
    }
}

/// Native settings keys owned by the four presets (the same list and order as
/// `PRESET_OWNED_SETTINGS` in `apps/darner/src/first_run.rs`). The personal
/// sharpener filter `upscaler_sharpener` (CAS/NIS/RCAS) is deliberately NOT
/// here: the preset maps the contract `sharpen` field to
/// `upscaler_sharpening = off` and leaves the personal filter untouched.
pub(super) const OWNED_SETTINGS: &[&str] = &[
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

/// The preset shown but not applied yet (left and right on the row), by
/// its index in the row's values.
static PENDING: Mutex<Option<usize>> = Mutex::new(None);

pub(super) fn pending() -> Option<usize> {
    *PENDING.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn set_pending(to: Option<usize>) {
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = to;
}

fn opt_index(s: &State, key: &str) -> Option<usize> {
    s.opts.iter().position(|o| o.def.key == key)
}

fn expected_pick(opt: &super::Opt, preset: NamedPreset, key: &str) -> Option<super::Pick> {
    match preset.setting_text(key) {
        Some(text) => super::parse(opt.def, text),
        None => Some(None),
    }
}

/// Whether every preset-owned setting currently matches `preset`'s destination
/// state. Rows fixed by an environment variable are left out (their displayed
/// value comes from the variable; the preset does not overwrite them).
fn matches(s: &State, preset: NamedPreset) -> bool {
    let shown = crate::settings::shown();
    for key in OWNED_SETTINGS {
        if let Some(o) = opt_index(s, key) {
            let opt = &s.opts[o];
            if !opt.ready || opt.env.is_some() {
                continue;
            }
            let Some(want) = expected_pick(opt, preset, key) else { return false };
            if opt.wanted != want {
                return false;
            }
        } else if let Some(entry) = shown.iter().find(|entry| entry.def.key == *key) {
            // Settings that are also F10 start rows (display_mode, dlss_preset,
            // ray_tracing, ray_reconstruction, rr_raw) live in the settings
            // engine's own list, not in `s.opts`.
            if entry.fixed.is_some() {
                continue;
            }
            let want = match preset.setting_text(key) {
                Some(text) => match crate::settings::named(key, text) {
                    Ok(pick) => pick,
                    Err(_) => return false,
                },
                None => None,
            };
            if entry.pick != want {
                return false;
            }
        } else {
            return false;
        }
    }
    if !menu::console_fixed() && menu::value(s, "console").as_deref() != preset.console() {
        return false;
    }
    if let Some(i) = extra::start("aniso")
        && !extra::fixed(i)
        && extra::current(s, i) != 0
    {
        return false;
    }
    true
}

/// The row's value (an index into its values) for start row `i`: for
/// PRESETS the preset shown (while pending), else the matching named preset
/// derived from the stored settings, else CUSTOM (0). For any other row its
/// kept value.
pub(super) fn current(s: &State, i: usize) -> usize {
    if STARTS[i].key != PRESET {
        return extra::current(s, i);
    }
    if let Some(p) = pending().filter(|&p| p < STARTS[i].values.len()) {
        return p;
    }
    for (index, (name, _)) in STARTS[i].values.iter().enumerate().skip(1) {
        if let Some(preset) = NamedPreset::from_id(name)
            && matches(s, preset)
        {
            return index;
        }
    }
    0
}

/// Whether start row `i` is PRESETS.
pub(super) fn is_preset(i: usize) -> bool {
    STARTS[i].key == PRESET
}

/// Left or right on PRESETS: the preset before or after the one shown,
/// not applied yet. Its note asks for Enter.
pub(super) fn step_preset(s: &mut State, i: usize, back: bool) {
    let n = STARTS[i].values.len();
    let now = current(s, i);
    set_pending(Some(if back { (now + n - 1) % n } else { (now + 1) % n }));
    s.menu.note = Some(crate::panels::f1::base::core::i18n::text("look.start.picture_preset.ask").to_owned());
}

/// Applies one named preset to every owned setting and menu key. Anything not
/// owned by the presets is left untouched.
fn apply_named(s: &mut State, preset: NamedPreset) {
    let shown = crate::settings::shown();
    for &key in OWNED_SETTINGS {
        if let Some(o) = opt_index(s, key) {
            // A row fixed by an environment variable is left as it is, as in
            // the menu (the variable wins anyway).
            if !s.opts[o].ready || s.opts[o].env.is_some() {
                continue;
            }
            let Some(target) = expected_pick(&s.opts[o], preset, key) else {
                tracing::warn!("settings       menu: preset {}: {key} has no value {}", preset.id(), preset.setting_text(key).unwrap_or("default"));
                continue;
            };
            if s.opts[o].wanted != target {
                super::menu::change(s, o, target);
            }
        } else if let Some(entry) = shown.iter().find(|entry| entry.def.key == key) {
            if entry.fixed.is_some() {
                continue;
            }
            let target = match preset.setting_text(key) {
                Some(text) => match crate::settings::named(key, text) {
                    Ok(pick) => pick,
                    Err(why) => {
                        tracing::warn!("settings       menu: preset {}: {key}: {why}", preset.id());
                        continue;
                    }
                },
                None => None,
            };
            if entry.pick != target
                && let Err(why) = crate::settings::choose(key, target)
            {
                tracing::warn!("settings       menu: preset {}: {key}: {why}", preset.id());
            }
        } else {
            tracing::warn!("settings       menu: preset {}: setting {key} is unknown", preset.id());
        }
    }
    if !menu::console_fixed() {
        let want = preset.console();
        if menu::value(s, "console").as_deref() != want {
            menu::set_value(s, "console", want);
        }
    }
    if let Some(i) = extra::start("aniso")
        && !extra::fixed(i)
    {
        let want = preset.aniso();
        if menu::value(s, "aniso").as_deref() != want {
            menu::set_value(s, "aniso", want);
        }
    }
    super::renew(s);
    tracing::info!("settings       menu: preset {} applied", preset.id());
}

/// Enter on PRESETS: the preset shown is applied (CUSTOM: nothing changes).
pub(super) fn apply_preset(s: &mut State, i: usize, at: usize) {
    set_pending(None);
    let Some(&(name, _)) = STARTS[i].values.get(at) else { return };
    extra::set(s, i, at);
    let Some(preset) = NamedPreset::from_id(name) else {
        return;
    };
    apply_named(s, preset);
    s.menu.note = Some(crate::panels::f1::base::core::i18n::text("look.start.picture_preset.done").to_owned());
}

/// Space on PRESETS: the preset shown goes back to the one in use.
pub(super) fn reset_preset(s: &mut State) {
    set_pending(None);
    s.menu.note = None;
}

/// Start row `key` was set to `value`: the rows that act at once in Darner
/// do so here too.
pub(super) fn after_set(key: &str, value: &str) {
    match key {
        "sharpener" => crate::panels::f1::base::gpu::sharpen::set_sharpener(value),
        "mip_bias" => crate::panels::f1::base::gpu::mip_bias::set(value),
        _ => {}
    }
}

/// Whether start row `key` acts at once (no "at the next start" note).
pub(super) fn live(key: &str) -> bool {
    matches!(key, "sharpener" | "dlss_preset" | "picture_preset")
}

/// The name a start row's value is shown by: for the GPU row's cards, the
/// card's name (`crate::panels::f1::base::gpu::adapter::cards`), else the value's own.
pub(super) fn value_name(key: &str, value: &str, name: &'static str) -> String {
    if key == "adapter"
        && let Some(n) = value.strip_prefix('#').and_then(|n| n.parse::<usize>().ok())
    {
        return match crate::panels::f1::base::gpu::adapter::cards().get(n.wrapping_sub(1)) {
            Some(card) => card.clone(),
            None => crate::panels::f1::base::core::i18n::format("look.start.adapter.none", &[&n]),
        };
    }
    if key == "monitor"
        && let Some(n) = value.strip_prefix('#').and_then(|n| n.parse::<usize>().ok())
    {
        use crate::panels::f1::base::core::i18n::format;
        return match crate::system::screens::all().get(n.wrapping_sub(1)) {
            Some(screen) => {
                let [w, h] = screen.size();
                format(if screen.main() { "look.start.monitor.main" } else { "look.start.monitor.there" }, &[&n, &w, &h])
            }
            None => format("look.start.monitor.none", &[&n]),
        };
    }
    extra::name(name).to_owned()
}
