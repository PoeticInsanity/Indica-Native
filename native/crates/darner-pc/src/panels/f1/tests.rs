use super::*;

/// Serializes tests that drive the global F10 menu state and painted overlay.
pub(super) static MENU_STATE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Restores a process environment variable when the test ends (even on panic).
struct EnvVarGuard(&'static str, Option<std::ffi::OsString>);

impl EnvVarGuard {
    fn take(name: &'static str) -> Self {
        EnvVarGuard(name, std::env::var_os(name))
    }
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        // SAFETY: tests that touch process env hold MENU_STATE_LOCK.
        unsafe {
            match &self.1 {
                Some(value) => std::env::set_var(self.0, value),
                None => std::env::remove_var(self.0),
            }
        }
    }
}

/// Native reread + F10 readback after first-run selected Ultra: the exact
/// `settings.ini` / `menu_style.ini` layout `first_run::apply_choices` writes
/// over realistic existing settings is loaded by the native settings reader
/// and the F10 menu, read without changing the files, and read again on a
/// restart. F10's Raw pick still writes only `rr_raw`, never RR.
#[test]
fn first_run_ultra_settings_read_back_through_native_and_f10_and_survive_restart() {
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _console_guard = EnvVarGuard::take("DARNER_CONSOLE");
    // SAFETY: held under MENU_STATE_LOCK for the test.
    unsafe { std::env::remove_var("DARNER_CONSOLE") };
    let folder = std::env::temp_dir().join(format!("indica-f10-firstrun-ultra-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    // What `first_run::apply_choices` writes for Ultra over existing settings:
    // every preset-owned key in [picture]/[untested] at its destination value
    // (current graphics mirrored, only upscaler_mode native), and menu_style.ini
    // with no aniso and no stale console request.
    let settings_text = EXISTING_QUALITY_SETTINGS;
    let menu_text = EXISTING_QUALITY_MENU;
    let file = folder.join("settings.ini");
    let menu_file = folder.join("menu_style.ini");
    std::fs::write(&file, settings_text).unwrap();
    std::fs::write(&menu_file, menu_text).unwrap();
    let settings_bytes = std::fs::read(&file).unwrap();
    let menu_bytes = std::fs::read(&menu_file).unwrap();

    let read_back = || {
        // Native start path: settings::load then panels/f10 load, both from disk.
        crate::settings::load(file.clone());
        load(file.clone());
        let guard = state();
        let s = guard.as_ref().expect("F10 state loaded");
        let opt = |key: &str| s.opts.iter().find(|o| o.def.key == key).unwrap_or_else(|| panic!("missing setting {key}"));
        let chosen = |key: &str| opt(key).wanted.map(|i| opt(key).def.choices[i].text);
        assert_eq!(chosen("upscaler"), None, "upscaler stays default");
        let upscaler_display = opt("upscaler").display_text(None).to_lowercase();
        assert!(upscaler_display.contains("default") && upscaler_display.contains("dlss"), "{upscaler_display}");
        assert_eq!(chosen("upscaler_mode"), Some("native"));
        assert_eq!(chosen("upscaler_sharpening"), None, "sharpening mirrors current default");
        assert_eq!(chosen("frame_generation"), Some("2x"));
        // `frame_generator = default` is the layer default: DLSS.
        assert_eq!(opt("frame_generator").wanted, None);
        assert_eq!(opt("frame_generator").display_text(None).to_lowercase(), "default (dlss)");
        assert_eq!(chosen("reflex"), None, "reflex mirrors current default");
        assert_eq!(chosen("resolution"), Some("2560x1440"));
        assert_eq!(opt("resolution").display_text(opt("resolution").wanted), "2560x1440");
        assert_eq!(chosen("frame_rate"), Some("30"));
        assert_eq!(chosen("texture_detail"), None);
        assert_eq!(chosen("async_compute_enabled"), None);
        assert_eq!(chosen("bvh_quality"), None);
        assert_eq!(chosen("global_illumination_quality"), None);
        assert_eq!(chosen("graphics_quality_preset"), None);
        assert_eq!(chosen("lighting_quality"), None);
        assert_eq!(chosen("texture_quality"), None);
        assert_eq!(chosen("texture_streaming_quality"), None);
        assert_eq!(chosen("water_quality"), None);
        assert_eq!(chosen("hair_gpu_memory_budget"), Some("ultra"));
        assert_eq!(chosen("hair_simulation_quality"), Some("ultra"));
        // F10's start rows (not in the settings-page table) read the same settings.ini values.
        let row = |key: &str| extra::current(s, extra::start(key).expect("start row"));
        let row_value = |key: &str| {
            let i = extra::start(key).unwrap();
            extra::STARTS[i].values[row(key)].0
        };
        assert_eq!(row_value("ray_reconstruction"), "1");
        assert_eq!(row_value("rr_raw"), "1");
        assert_eq!(row_value("ray_tracing"), "hardware", "stored default resolves to hardware");
        assert_eq!(row_value("display_mode"), "borderless", "stored default resolves to borderless");
        assert_eq!(row_value("aniso"), "16", "menu aniso absent resolves to 16x default");
        // menu_style.ini: Ultra resets console and leaves aniso absent,
        // while unrelated menu values stay as they are.
        assert_eq!(menu::value(s, "console"), None);
        assert!(!menu::series_s(s));
        assert_eq!(menu::value(s, "aniso"), None, "Ultra leaves aniso absent");
        assert_eq!(menu::value(s, "language").as_deref(), Some("en"));
        assert_eq!(menu::value(s, "ultrawide").as_deref(), Some("enabled"));
        assert_eq!(menu::value(s, "unknown_menu_key").as_deref(), Some("keep"));
        // F10's PRESETS row derives the matching preset from the stored settings.
        let presets = extra::start("picture_preset").unwrap();
        assert_eq!(picture::current(s, presets), 4, "Ultra is the fourth named preset");
    };

    read_back();
    assert_eq!(std::fs::read(&file).unwrap(), settings_bytes, "native/F10 readback must not rewrite settings.ini");
    assert_eq!(std::fs::read(&menu_file).unwrap(), menu_bytes, "native/F10 readback must not rewrite menu_style.ini");
    // Restart: the next start reads the same Ultra rows from disk again.
    read_back();

    // F10 Raw pick remains an independent opt-in: turning Raw off writes only rr_raw and keeps RR on.
    crate::settings::load(file.clone());
    load(file.clone());
    let raw = extra::start("rr_raw").unwrap();
    extra::pick(state().as_mut().unwrap(), raw, 0);
    let kept = std::fs::read_to_string(&file).unwrap();
    assert!(kept.contains("rr_raw = off") && kept.contains("ray_reconstruction = on"), "{kept}");
    assert_eq!(extra::current(state().as_ref().unwrap(), raw), 0);
    extra::pick(state().as_mut().unwrap(), raw, 1);
    assert!(std::fs::read_to_string(&file).unwrap().contains("rr_raw = on"));
    assert_eq!(extra::current(state().as_ref().unwrap(), raw), 1);
    let _ = std::fs::remove_dir_all(&folder);
}

// Exact `settings.ini` / `menu_style.ini` outputs of the four first-run presets
// (`apps/darner/src/first_run.rs`) over the realistic Alpha 2-style fixture,
// generated by `first_run::apply_choices` and kept here for native/F10 readback.
const EXISTING_BALANCED_SETTINGS: &str = r#"
; Alpha 2 user settings
[picture]
resolution = default ; chosen earlier
upscaler = off
upscaler_mode = quality
upscaler_sharpening = off
frame_generation = off
frame_generator = default
reflex = default
ray_tracing = default
ray_reconstruction = default
rr_raw = default
display_mode = default
frame_rate = default
motion_blur = default
motion_blur_limit = default
motion_blur_scale = default
texture_detail = full
draw_distance = 100%
crowd_density = 100%
traffic_density = 100%
mystery_picture_key = keep
dlss_preset = default

[untested]
async_compute_enabled = default
bvh_quality = default
texture_quality = default
unknown_untested_key = keep
desired_fps = default
directional_screen_space_shadow_quality = default
directional_shadow_quality = default
global_illumination_quality = default
graphics_quality_preset = default
grass_lod = default
hair_gpu_memory_budget = default
hair_simulation_quality = default
lighting_quality = default
local_shadow_quality = default
map_msaa = default
mirror_quality = default
people_props_texture_limit = default
people_texture_limit = default
pom_quality = default
reflection_quality = default
rt_directional_shadows = default
rt_dynamic_shadows = default
rt_local_shadows = default
rt_lod_light_shadows = default
shadow_alpha_shadow_quality = default
shadow_long_shadows = default
shadow_soft_shadows = default
sharpen_intensity = default
ssro_sample_count = default
subsurface_scatter_quality = default
texture_streaming_quality = default
texture_upgrades_a_frame = default
timecycle_quality = default
transfer_queues_enabled = default
vehicle_texture_limit = default
volumetrics_lighting_quality = default
volumetrics_quality = default
volumetrics_raymarch_resolution_unclamped = default
water_lighting_quality = default
water_quality = default
water_reflection_ssr = default
weapon_texture_limit = default

[controller]
bind_a = x
bind_b = y
"#;
const EXISTING_BALANCED_MENU: &str = r#"
language = en
console = series-s
ultrawide = enabled
unknown_menu_key = keep
"#;
const EXISTING_CONSOLE_SETTINGS: &str = r#"
; Alpha 2 user settings
[picture]
resolution = 2560x1440 ; chosen earlier
upscaler = default
upscaler_mode = native
upscaler_sharpening = off
frame_generation = off
frame_generator = default
reflex = default
ray_tracing = default
ray_reconstruction = on
rr_raw = on
display_mode = default
frame_rate = default
motion_blur = default
motion_blur_limit = default
motion_blur_scale = default
texture_detail = full
draw_distance = 100%
crowd_density = 100%
traffic_density = 100%
mystery_picture_key = keep
dlss_preset = default

[untested]
async_compute_enabled = default
bvh_quality = default
texture_quality = default
unknown_untested_key = keep
desired_fps = default
directional_screen_space_shadow_quality = default
directional_shadow_quality = default
global_illumination_quality = default
graphics_quality_preset = default
grass_lod = default
hair_gpu_memory_budget = default
hair_simulation_quality = default
lighting_quality = default
local_shadow_quality = default
map_msaa = default
mirror_quality = default
people_props_texture_limit = default
people_texture_limit = default
pom_quality = default
reflection_quality = default
rt_directional_shadows = default
rt_dynamic_shadows = default
rt_local_shadows = default
rt_lod_light_shadows = default
shadow_alpha_shadow_quality = default
shadow_long_shadows = default
shadow_soft_shadows = default
sharpen_intensity = default
ssro_sample_count = default
subsurface_scatter_quality = default
texture_streaming_quality = default
texture_upgrades_a_frame = default
timecycle_quality = default
transfer_queues_enabled = default
vehicle_texture_limit = default
volumetrics_lighting_quality = default
volumetrics_quality = default
volumetrics_raymarch_resolution_unclamped = default
water_lighting_quality = default
water_quality = default
water_reflection_ssr = default
weapon_texture_limit = default

[controller]
bind_a = x
bind_b = y
"#;
const EXISTING_CONSOLE_MENU: &str = r#"
language = en
console = series-x
ultrawide = enabled
unknown_menu_key = keep
"#;
const EXISTING_PS5PRONATIVE_SETTINGS: &str = r#"
; Alpha 2 user settings
[picture]
resolution = 2560x1440 ; chosen earlier
upscaler = default
upscaler_mode = native
upscaler_sharpening = off
frame_generation = 2x
frame_generator = default
reflex = on
ray_tracing = default
ray_reconstruction = on
rr_raw = on
display_mode = default
frame_rate = 60
motion_blur = default
motion_blur_limit = default
motion_blur_scale = 1.5
texture_detail = full
draw_distance = 100%
crowd_density = 100%
traffic_density = 100%
mystery_picture_key = keep
dlss_preset = default

[untested]
async_compute_enabled = default
bvh_quality = ultra
texture_quality = default
unknown_untested_key = keep
desired_fps = default
directional_screen_space_shadow_quality = 2
directional_shadow_quality = high
global_illumination_quality = high
graphics_quality_preset = default
grass_lod = default
hair_gpu_memory_budget = default
hair_simulation_quality = default
lighting_quality = default
local_shadow_quality = high
map_msaa = default
mirror_quality = high
people_props_texture_limit = ultra
people_texture_limit = ultra
pom_quality = default
reflection_quality = high
rt_directional_shadows = default
rt_dynamic_shadows = on
rt_local_shadows = default
rt_lod_light_shadows = on
shadow_alpha_shadow_quality = high
shadow_long_shadows = default
shadow_soft_shadows = high
sharpen_intensity = default
ssro_sample_count = default
subsurface_scatter_quality = default
texture_streaming_quality = high
texture_upgrades_a_frame = 20
timecycle_quality = default
transfer_queues_enabled = default
vehicle_texture_limit = default
volumetrics_lighting_quality = default
volumetrics_quality = default
volumetrics_raymarch_resolution_unclamped = default
water_lighting_quality = default
water_quality = default
water_reflection_ssr = default
weapon_texture_limit = high

[controller]
bind_a = x
bind_b = y
"#;
const EXISTING_PS5PRONATIVE_MENU: &str = r#"
language = en
console = series-x
ultrawide = enabled
unknown_menu_key = keep
"#;
const EXISTING_QUALITY_SETTINGS: &str = r#"
; Alpha 2 user settings
[picture]
resolution = 2560x1440 ; chosen earlier
upscaler = default
upscaler_mode = native
upscaler_sharpening = default
frame_generation = 2x
frame_generator = default
reflex = default
ray_tracing = default
ray_reconstruction = on
rr_raw = on
display_mode = default
frame_rate = 30
motion_blur = default
motion_blur_limit = default
motion_blur_scale = default
texture_detail = default
draw_distance = default
crowd_density = default
traffic_density = default
mystery_picture_key = keep
dlss_preset = default

[untested]
async_compute_enabled = default
bvh_quality = default
texture_quality = default
unknown_untested_key = keep
desired_fps = default
directional_screen_space_shadow_quality = default
directional_shadow_quality = default
global_illumination_quality = default
graphics_quality_preset = default
grass_lod = default
hair_gpu_memory_budget = ultra
hair_simulation_quality = ultra
lighting_quality = default
local_shadow_quality = default
map_msaa = default
mirror_quality = default
people_props_texture_limit = default
people_texture_limit = default
pom_quality = default
reflection_quality = default
rt_directional_shadows = default
rt_dynamic_shadows = default
rt_local_shadows = default
rt_lod_light_shadows = default
shadow_alpha_shadow_quality = default
shadow_long_shadows = default
shadow_soft_shadows = default
sharpen_intensity = default
ssro_sample_count = default
subsurface_scatter_quality = default
texture_streaming_quality = default
texture_upgrades_a_frame = default
timecycle_quality = default
transfer_queues_enabled = default
vehicle_texture_limit = default
volumetrics_lighting_quality = default
volumetrics_quality = default
volumetrics_raymarch_resolution_unclamped = default
water_lighting_quality = default
water_quality = default
water_reflection_ssr = default
weapon_texture_limit = default

[controller]
bind_a = x
bind_b = y
"#;
const EXISTING_QUALITY_MENU: &str = r#"
language = en
ultrawide = enabled
unknown_menu_key = keep
"#;

/// All four first-run presets reread through native `settings::load` and F10:
/// stored picks, F10 rows and menu values, byte preservation, and a restart
/// (second load from disk). Series S keeps its original contract; Series X
/// targets 2560x1440 native DLAA on PC via default upscaler + native mode while
/// keeping its other contract values; PS5 Pro keeps its original contract; Ultra
/// mirrors the current stock-derived graphics settings with only `upscaler_mode = native`.
#[test]
fn first_run_all_four_presets_read_back_through_native_and_f10_and_survive_restart() {
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _console_guard = EnvVarGuard::take("DARNER_CONSOLE");
    let fixtures = [
        ("balanced", EXISTING_BALANCED_SETTINGS, EXISTING_BALANCED_MENU),
        ("console", EXISTING_CONSOLE_SETTINGS, EXISTING_CONSOLE_MENU),
        ("ps5pronative", EXISTING_PS5PRONATIVE_SETTINGS, EXISTING_PS5PRONATIVE_MENU),
        ("quality", EXISTING_QUALITY_SETTINGS, EXISTING_QUALITY_MENU),
    ];
    for (tag, settings_text, menu_text) in fixtures {
        let folder = std::env::temp_dir().join(format!("indica-f10-all-presets-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("settings.ini");
        let menu_file = folder.join("menu_style.ini");
        std::fs::write(&file, settings_text).unwrap();
        std::fs::write(&menu_file, menu_text).unwrap();
        let settings_bytes = std::fs::read(&file).unwrap();
        let menu_bytes = std::fs::read(&menu_file).unwrap();
        let read_back = || {
            crate::settings::load(file.clone());
            load(file.clone());
            let guard = state();
            let s = guard.as_ref().expect("F10 state loaded");
            let opt = |key: &str| s.opts.iter().find(|o| o.def.key == key).unwrap_or_else(|| panic!("{tag}: missing setting {key}"));
            let chosen = |key: &str| opt(key).wanted.map(|i| opt(key).def.choices[i].text);
            let row_value = |key: &str| {
                let i = extra::start(key).unwrap_or_else(|| panic!("{tag}: missing start row {key}"));
                extra::STARTS[i].values[extra::current(s, i)].0
            };
            let expect_chosen = |key: &str, want: &[(&str, Option<&str>)]| {
                let at = want.iter().position(|(t, _)| *t == tag).unwrap();
                assert_eq!(chosen(key), want[at].1, "{tag}: {key}");
            };
            // S/X/PS5 Pro keep their contract (sharpening off); Ultra mirrors the
            // current stock-derived graphics (sharpening default, mode native).
            expect_chosen("upscaler_sharpening", &[("balanced", Some("off")), ("console", Some("off")), ("ps5pronative", Some("off")), ("quality", None)]);
            expect_chosen("upscaler", &[("balanced", Some("off")), ("console", None), ("ps5pronative", None), ("quality", None)]);
            if tag == "console" || tag == "quality" {
                let upscaler_display = opt("upscaler").display_text(None).to_lowercase();
                assert!(upscaler_display.contains("default") && upscaler_display.contains("dlss"), "{tag}: {upscaler_display}");
            }
            expect_chosen("upscaler_mode", &[("balanced", Some("quality")), ("console", Some("native")), ("ps5pronative", Some("native")), ("quality", Some("native"))]);
            expect_chosen("frame_generation", &[("balanced", Some("off")), ("console", Some("off")), ("ps5pronative", Some("2x")), ("quality", Some("2x"))]);
            expect_chosen("frame_generator", &[("balanced", None), ("console", None), ("ps5pronative", None), ("quality", None)]);
            assert!(opt("frame_generator").display_text(None).to_lowercase().contains("default"), "{tag}: frame_generator shows a default value");
            expect_chosen("reflex", &[("balanced", None), ("console", None), ("ps5pronative", Some("on")), ("quality", None)]);
            expect_chosen("texture_detail", &[("balanced", Some("full")), ("console", Some("full")), ("ps5pronative", Some("full")), ("quality", None)]);
            expect_chosen("draw_distance", &[("balanced", Some("100%")), ("console", Some("100%")), ("ps5pronative", Some("100%")), ("quality", None)]);
            expect_chosen("crowd_density", &[("balanced", Some("100%")), ("console", Some("100%")), ("ps5pronative", Some("100%")), ("quality", None)]);
            expect_chosen("traffic_density", &[("balanced", Some("100%")), ("console", Some("100%")), ("ps5pronative", Some("100%")), ("quality", None)]);
            // Preset-owned former non-reset keys are deterministic destination values too.
            expect_chosen("resolution", &[("balanced", None), ("console", Some("2560x1440")), ("ps5pronative", Some("2560x1440")), ("quality", Some("2560x1440"))]);
            assert_eq!(effective_text(s, "display_mode"), "default", "{tag}: display_mode destination");
            expect_chosen("frame_rate", &[("balanced", None), ("console", None), ("ps5pronative", Some("60")), ("quality", Some("30"))]);
            expect_chosen("motion_blur", &[("balanced", None), ("console", None), ("ps5pronative", None), ("quality", None)]);
            expect_chosen("motion_blur_limit", &[("balanced", None), ("console", None), ("ps5pronative", None), ("quality", None)]);
            expect_chosen("motion_blur_scale", &[("balanced", None), ("console", None), ("ps5pronative", Some("1.5")), ("quality", None)]);
            // Title rows: defaults for S/X; PS5 Pro original contract; Ultra current defaults + hair ultra.
            expect_chosen("bvh_quality", &[("balanced", None), ("console", None), ("ps5pronative", Some("ultra")), ("quality", None)]);
            expect_chosen("global_illumination_quality", &[("balanced", None), ("console", None), ("ps5pronative", Some("high")), ("quality", None)]);
            expect_chosen("reflection_quality", &[("balanced", None), ("console", None), ("ps5pronative", Some("high")), ("quality", None)]);
            expect_chosen("mirror_quality", &[("balanced", None), ("console", None), ("ps5pronative", Some("high")), ("quality", None)]);
            expect_chosen("shadow_alpha_shadow_quality", &[("balanced", None), ("console", None), ("ps5pronative", Some("high")), ("quality", None)]);
            expect_chosen("directional_shadow_quality", &[("balanced", None), ("console", None), ("ps5pronative", Some("high")), ("quality", None)]);
            expect_chosen("local_shadow_quality", &[("balanced", None), ("console", None), ("ps5pronative", Some("high")), ("quality", None)]);
            expect_chosen("shadow_soft_shadows", &[("balanced", None), ("console", None), ("ps5pronative", Some("high")), ("quality", None)]);
            expect_chosen("directional_screen_space_shadow_quality", &[("balanced", None), ("console", None), ("ps5pronative", Some("2")), ("quality", None)]);
            expect_chosen("rt_lod_light_shadows", &[("balanced", None), ("console", None), ("ps5pronative", Some("on")), ("quality", None)]);
            expect_chosen("rt_dynamic_shadows", &[("balanced", None), ("console", None), ("ps5pronative", Some("on")), ("quality", None)]);
            expect_chosen("texture_quality", &[("balanced", None), ("console", None), ("ps5pronative", None), ("quality", None)]);
            expect_chosen("water_quality", &[("balanced", None), ("console", None), ("ps5pronative", None), ("quality", None)]);
            expect_chosen("async_compute_enabled", &[("balanced", None), ("console", None), ("ps5pronative", None), ("quality", None)]);
            expect_chosen("texture_streaming_quality", &[("balanced", None), ("console", None), ("ps5pronative", Some("high")), ("quality", None)]);
            expect_chosen("people_texture_limit", &[("balanced", None), ("console", None), ("ps5pronative", Some("ultra")), ("quality", None)]);
            expect_chosen("people_props_texture_limit", &[("balanced", None), ("console", None), ("ps5pronative", Some("ultra")), ("quality", None)]);
            expect_chosen("weapon_texture_limit", &[("balanced", None), ("console", None), ("ps5pronative", Some("high")), ("quality", None)]);
            expect_chosen("texture_upgrades_a_frame", &[("balanced", None), ("console", None), ("ps5pronative", Some("20")), ("quality", None)]);
            expect_chosen("hair_gpu_memory_budget", &[("balanced", None), ("console", None), ("ps5pronative", None), ("quality", Some("ultra"))]);
            expect_chosen("hair_simulation_quality", &[("balanced", None), ("console", None), ("ps5pronative", None), ("quality", Some("ultra"))]);
            // F10 start rows read the same settings.ini values.
            let expect_row = |key: &str, want: &[(&str, &str)]| {
                let at = want.iter().position(|(t, _)| *t == tag).unwrap();
                assert_eq!(row_value(key), want[at].1, "{tag}: F10 row {key}");
            };
            expect_row("dlss_preset", &[("balanced", "default"), ("console", "default"), ("ps5pronative", "default"), ("quality", "default")]);
            expect_row("ray_tracing", &[("balanced", "hardware"), ("console", "hardware"), ("ps5pronative", "hardware"), ("quality", "hardware")]);
            expect_row("ray_reconstruction", &[("balanced", "0"), ("console", "1"), ("ps5pronative", "1"), ("quality", "1")]);
            expect_row("rr_raw", &[("balanced", "0"), ("console", "1"), ("ps5pronative", "1"), ("quality", "1")]);
            expect_row("display_mode", &[("balanced", "borderless"), ("console", "borderless"), ("ps5pronative", "borderless"), ("quality", "borderless")]);
            expect_row("aniso", &[("balanced", "16"), ("console", "16"), ("ps5pronative", "16"), ("quality", "16")]);
            // menu_style.ini: console destination and unrelated keys survive.
            let console = menu::value(s, "console");
            assert_eq!(
                console.as_deref(),
                match tag {
                    "balanced" => Some("series-s"),
                    "console" | "ps5pronative" => Some("series-x"),
                    "quality" => None,
                    _ => unreachable!(),
                },
                "{tag}: console"
            );
            assert_eq!(menu::series_s(s), tag == "balanced", "{tag}: series_s");
            assert_eq!(menu::value(s, "aniso"), None, "{tag}: aniso absent (default 16x)");
            assert_eq!(menu::value(s, "language").as_deref(), Some("en"));
            assert_eq!(menu::value(s, "ultrawide").as_deref(), Some("enabled"));
            assert_eq!(menu::value(s, "unknown_menu_key").as_deref(), Some("keep"));
            assert_eq!(menu::value(s, "picture_preset"), None, "{tag}: first-run never writes F10 picture_preset");
            // F10 PRESETS row derives the matching Indica preset from stored settings.
            let presets = extra::start("picture_preset").unwrap();
            let want = match tag {
                "balanced" => 1,
                "console" => 2,
                "ps5pronative" => 3,
                "quality" => 4,
                _ => unreachable!(),
            };
            assert_eq!(picture::current(s, presets), want, "{tag}: F10 PRESETS derives the first-run preset");
        };
        read_back();
        assert_eq!(std::fs::read(&file).unwrap(), settings_bytes, "{tag}: native/F10 readback must not rewrite settings.ini");
        assert_eq!(std::fs::read(&menu_file).unwrap(), menu_bytes, "{tag}: native/F10 readback must not rewrite menu_style.ini");
        // Restart: second load from the same files gives the same rows.
        read_back();
        let _ = std::fs::remove_dir_all(&folder);
    }
}

/// Independent expected explicit values from the original Indica contract
/// (`lead-ref` `graphics-contract.json` / `GraphicsPresetsChecks.cs`), mapped
/// to native keys exactly as the first-run four. Anything in
/// `picture::OWNED_SETTINGS` not listed here is expected `default`.
fn contract_explicit(preset: picture::NamedPreset) -> &'static [(&'static str, &'static str)] {
    use picture::NamedPreset::*;
    match preset {
        SeriesS => &[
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
        SeriesX => &[
            // PC visual target: 2560x1440 native DLAA via default upscaler.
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
        Ps5Pro => &[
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
        Ultra => &[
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

fn contract_text(preset: picture::NamedPreset, key: &str) -> &'static str {
    contract_explicit(preset).iter().find(|(k, _)| *k == key).map(|(_, v)| *v).unwrap_or("default")
}

fn contract_console(preset: picture::NamedPreset) -> Option<&'static str> {
    use picture::NamedPreset::*;
    match preset {
        SeriesS => Some("series-s"),
        SeriesX | Ps5Pro => Some("series-x"),
        Ultra => None,
    }
}

fn preset_index(preset: picture::NamedPreset) -> usize {
    use picture::NamedPreset::*;
    match preset {
        SeriesS => 1,
        SeriesX => 2,
        Ps5Pro => 3,
        Ultra => 4,
    }
}

fn opt_text(s: &State, key: &str) -> String {
    let o = s.opts.iter().find(|o| o.def.key == key).unwrap_or_else(|| panic!("missing setting {key}"));
    match o.wanted {
        Some(i) => o.def.choices[i].text.to_owned(),
        None => "default".to_owned(),
    }
}

/// Stored setting text for one of the preset-owned keys, whether it lives in
/// F10's own option list or (start-row settings) in the settings engine list.
fn effective_text(s: &State, key: &str) -> String {
    if let Some(o) = s.opts.iter().find(|o| o.def.key == key) {
        return match o.wanted {
            Some(i) => o.def.choices[i].text.to_owned(),
            None => "default".to_owned(),
        };
    }
    let shown = crate::settings::shown();
    let entry = shown.iter().find(|entry| entry.def.key == key).unwrap_or_else(|| panic!("missing setting {key}"));
    if let Some((value, _)) = &entry.fixed {
        return value.clone();
    }
    match entry.pick {
        Some(i) => entry.def.choices[i].text.to_owned(),
        None => "default".to_owned(),
    }
}

fn row_text(s: &State, key: &str) -> String {
    let i = extra::start(key).unwrap_or_else(|| panic!("missing start row {key}"));
    extra::STARTS[i].values[extra::current(s, i)].0.to_owned()
}

fn ini_value(text: &str, key: &str) -> Option<String> {
    let mut found = None;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with([';', '#', '[']) {
            continue;
        }
        let Some((k, v)) = t.split_once('=') else { continue };
        if k.trim() == key {
            found = Some(v.split([';', '#']).next().unwrap_or("").trim().to_owned());
        }
    }
    found
}

fn load_fixture(file: &Path, settings: &str, menu_text: &str) {
    std::fs::write(file, settings).unwrap();
    std::fs::write(file.with_file_name("menu_style.ini"), menu_text).unwrap();
    crate::settings::load(file.to_path_buf());
    load(file.to_path_buf());
}

fn reload_fixture(file: &Path) {
    crate::settings::load(file.to_path_buf());
    load(file.to_path_buf());
}

/// Every preset-owned setting and menu key of the loaded state matches the
/// independent contract destination; `check_raw` also checks the stored file.
fn assert_destination_state(file: &Path, preset: picture::NamedPreset, check_raw: bool) {
    let guard = state();
    let s = guard.as_ref().expect("F10 state loaded");
    let row = extra::start("picture_preset").unwrap();
    for &key in picture::OWNED_SETTINGS {
        assert_eq!(effective_text(s, key), contract_text(preset, key), "{preset:?}: effective {key}");
    }
    assert_eq!(menu::value(s, "console").as_deref(), contract_console(preset), "{preset:?}: console");
    assert_eq!(menu::value(s, "aniso"), None, "{preset:?}: aniso key absent");
    assert_eq!(row_text(s, "aniso"), "16", "{preset:?}: effective aniso is 16x default");
    assert_eq!(menu::value(s, "picture_preset").as_deref(), Some(preset.id()), "{preset:?}: stored picture_preset id");
    assert_eq!(picture::current(s, row), preset_index(preset), "{preset:?}: readback selects the preset");
    drop(guard);
    if check_raw {
        let settings = std::fs::read_to_string(file).unwrap();
        for &key in picture::OWNED_SETTINGS {
            let want = contract_text(preset, key);
            let stored = ini_value(&settings, key);
            assert!(
                stored.as_deref() == Some(want) || (want == "default" && stored.is_none()),
                "{preset:?}: stored {key} = {stored:?}, expected {want}"
            );
        }
        let menu = std::fs::read_to_string(file.with_file_name("menu_style.ini")).unwrap();
        assert_eq!(ini_value(&menu, "console").as_deref(), contract_console(preset), "{preset:?}: stored console");
        assert_eq!(ini_value(&menu, "aniso"), None, "{preset:?}: stored aniso absent");
        assert_eq!(ini_value(&menu, "picture_preset").as_deref(), Some(preset.id()), "{preset:?}: stored picture_preset");
    }
}

/// Verified current stock-derived graphics reference (settings 86de5423...):
/// current personal settings have upscaler_mode = quality; Ultra changes only
/// that to native while mirroring every other owned graphics key. No personal
/// data is stored here - only the graphics values.
#[test]
fn f10_ultra_matches_current_graphics_reference_except_native_mode() {
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _console_guard = EnvVarGuard::take("DARNER_CONSOLE");
    unsafe { std::env::remove_var("DARNER_CONSOLE") };
    let folder = std::env::temp_dir().join(format!("indica-f10-ultra-reference-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.ini");
    let row = extra::start("picture_preset").unwrap();
    let reference = EXISTING_QUALITY_SETTINGS.replacen("upscaler_mode = native", "upscaler_mode = quality", 1);
    let reference_menu = "language = en\nconsole = series-x\naniso = 16\nultrawide = enabled\nunknown_menu_key = keep\n";
    // Current personal graphics + stale aniso/console (not Ultra's destination yet).
    load_fixture(&file, &reference, reference_menu);
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0, "mode Quality is Custom, not named Ultra");
    let reference_effective: Vec<(&str, String)> = {
        let guard = state();
        let s = guard.as_ref().unwrap();
        picture::OWNED_SETTINGS.iter().map(|&key| (key, effective_text(s, key))).collect()
    };
    // Ultra applies; compare per-key against current graphics reference.
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(picture::NamedPreset::Ultra));
    assert_destination_state(&file, picture::NamedPreset::Ultra, true);
    let mut differing: Vec<&str> = Vec::new();
    for (key, before) in &reference_effective {
        let after = effective_text(state().as_ref().unwrap(), key);
        let want = if *key == "upscaler_mode" { "native".to_owned() } else { before.clone() };
        assert_eq!(after, want, "Ultra {key} compared with current graphics reference");
        if after != *before {
            differing.push(*key);
        }
    }
    assert_eq!(differing, ["upscaler_mode"], "only upscaler_mode differs from current graphics");
    {
        let guard = state();
        let s = guard.as_ref().unwrap();
        assert_eq!(menu::value(s, "console"), None, "Ultra clears stale console");
        assert_eq!(menu::value(s, "aniso"), None, "Ultra clears stale aniso 16");
        assert_eq!(menu::value(s, "language").as_deref(), Some("en"));
        assert_eq!(menu::value(s, "ultrawide").as_deref(), Some("enabled"));
        assert_eq!(menu::value(s, "unknown_menu_key").as_deref(), Some("keep"));
    }
    let stored = std::fs::read_to_string(&file).unwrap();
    assert!(stored.contains("bind_a = x") && stored.contains("mystery_picture_key = keep"));
    assert!(!stored.contains("trainer_choice") && !stored.contains("aniso ="), "graphics-only settings output");
    // Restart readback derives Ultra without rewriting files.
    let sb = std::fs::read(&file).unwrap();
    let mb = std::fs::read(&file.with_file_name("menu_style.ini")).unwrap();
    reload_fixture(&file);
    assert_destination_state(&file, picture::NamedPreset::Ultra, true);
    assert_eq!(std::fs::read(&file).unwrap(), sb);
    assert_eq!(std::fs::read(&file.with_file_name("menu_style.ini")).unwrap(), mb);
    // Changing the newly owned hair simulation key derives Custom, then re-apply returns Ultra.
    let hair_broken = stored.replacen("hair_simulation_quality = ultra", "hair_simulation_quality = default", 1);
    load_fixture(&file, &hair_broken, reference_menu);
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0, "changed hair_simulation_quality derives Custom");
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(picture::NamedPreset::Ultra));
    assert_destination_state(&file, picture::NamedPreset::Ultra, true);
    let _ = std::fs::remove_dir_all(&folder);
}

/// Old Ultra's heavy overrides (hero values, 60 fps, aniso 16, forced shadow/
/// texture/water/volumetrics, graphics_quality_preset 3, desired_fps 60, Reflex
/// Boost, etc.) are cleared when any of the four F10 presets is applied; stale
/// aniso/console never survive, unrelated keys stay, and restart readback derives
/// the chosen destination.
#[test]
fn f10_stale_old_ultra_switches_to_every_preset_and_clears_heavy_overrides() {
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _console_guard = EnvVarGuard::take("DARNER_CONSOLE");
    unsafe { std::env::remove_var("DARNER_CONSOLE") };
    let folder = std::env::temp_dir().join(format!("indica-f10-stale-ultra-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.ini");
    let row = extra::start("picture_preset").unwrap();
    let stale_menu = "language = en\nconsole = series-x\naniso = 16\nultrawide = enabled\nunknown_menu_key = keep\n";
    let old_ultra = "[picture]\nresolution = 2560x1440\nupscaler = dlss\nupscaler_mode = native\nupscaler_sharpening = off\nframe_generation = 2x\nframe_generator = default\nreflex = boost\nray_tracing = hardware\nray_reconstruction = on\nrr_raw = on\ndisplay_mode = borderless\nframe_rate = 60\nmotion_blur = default\nmotion_blur_limit = default\nmotion_blur_scale = default\ntexture_detail = full\ndraw_distance = 100%\ncrowd_density = 100%\ntraffic_density = 100%\nmystery_picture_key = keep\ndlss_preset = default\n\n[untested]\nasync_compute_enabled = on\nbvh_quality = high\ntexture_quality = ultra\nunknown_untested_key = keep\ndesired_fps = 60\ndirectional_screen_space_shadow_quality = default\ndirectional_shadow_quality = ultra\nglobal_illumination_quality = ultra\ngraphics_quality_preset = 3\ngrass_lod = 4\nhair_gpu_memory_budget = ultra\nhair_simulation_quality = default\nlighting_quality = medium\nlocal_shadow_quality = ultra\nmap_msaa = on\nmirror_quality = default\npeople_props_texture_limit = ultra\npeople_texture_limit = ultra\npom_quality = ultra\nreflection_quality = medium\nrt_directional_shadows = medium\nrt_dynamic_shadows = on\nrt_local_shadows = medium\nrt_lod_light_shadows = on\nshadow_alpha_shadow_quality = high\nshadow_long_shadows = on\nshadow_soft_shadows = medium\nsharpen_intensity = 2\nssro_sample_count = 8\nsubsurface_scatter_quality = high\ntexture_streaming_quality = medium\ntexture_upgrades_a_frame = default\ntimecycle_quality = high\ntransfer_queues_enabled = on\nvehicle_texture_limit = high\nvolumetrics_lighting_quality = ultra\nvolumetrics_quality = ultra\nvolumetrics_raymarch_resolution_unclamped = on\nwater_lighting_quality = medium\nwater_quality = ultra\nwater_reflection_ssr = on\nweapon_texture_limit = default\n\n[controller]\nbind_a = x\nbind_b = y\n";
    for preset in picture::NamedPreset::ALL {
        load_fixture(&file, old_ultra, stale_menu);
        picture::apply_preset(state().as_mut().unwrap(), row, preset_index(preset));
        assert_destination_state(&file, preset, true);
        let stored = std::fs::read_to_string(&file).unwrap();
        let menu = std::fs::read_to_string(&file.with_file_name("menu_style.ini")).unwrap();
        assert_eq!(ini_value(&menu, "aniso"), None, "{preset:?}: stale aniso 16 removed");
        assert_eq!(ini_value(&menu, "console").as_deref(), contract_console(preset), "{preset:?}: console destination");
        assert!(stored.contains("mystery_picture_key = keep") && stored.contains("bind_a = x"), "{preset:?}: unrelated settings preserved");
        assert!(menu.contains("language = en") && menu.contains("ultrawide = enabled") && menu.contains("unknown_menu_key = keep"), "{preset:?}: unrelated menu preserved");
        if preset == picture::NamedPreset::Ultra {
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
                assert_eq!(ini_value(&stored, key).as_deref(), Some("default"), "Ultra old override cleared: {key}");
            }
        }
        reload_fixture(&file);
        assert_destination_state(&file, preset, true);
    }
    let _ = std::fs::remove_dir_all(&folder);
}

/// Series X PC visual target: 2560x1440 native DLAA via `upscaler = default`
/// (resolves DLSS/native 1.0 on supported NVIDIA GPUs, normal default fallback
/// elsewhere). Ray Reconstruction + Raw stay on by default, frame generation
/// stays off, remaining Series X behavior is unchanged; manual changes derive
/// Custom without global coupling and re-apply/restart restores Series X.
#[test]
fn f10_series_x_targets_1440p_native_dlaa_and_manual_changes_derive_custom() {
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _console_guard = EnvVarGuard::take("DARNER_CONSOLE");
    unsafe { std::env::remove_var("DARNER_CONSOLE") };
    let folder = std::env::temp_dir().join(format!("indica-f10-seriesx-dlaa-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.ini");
    let menu_file = folder.join("menu_style.ini");
    let row = extra::start("picture_preset").unwrap();
    load_fixture(&file, EXISTING_QUALITY_SETTINGS, EXISTING_QUALITY_MENU);
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(picture::NamedPreset::SeriesX));
    assert_destination_state(&file, picture::NamedPreset::SeriesX, true);
    {
        let guard = state();
        let s = guard.as_ref().unwrap();
        assert_eq!(effective_text(s, "upscaler"), "default", "Series X uses default upscaler, not off or fixed dlss");
        assert_eq!(effective_text(s, "upscaler_mode"), "native", "Series X asks native 1.0 (DLAA)");
        assert_eq!(effective_text(s, "resolution"), "2560x1440");
        assert_eq!(effective_text(s, "frame_generation"), "off");
        assert_eq!(effective_text(s, "ray_reconstruction"), "on");
        assert_eq!(effective_text(s, "rr_raw"), "on");
        assert_eq!(effective_text(s, "upscaler_sharpening"), "off");
        assert_eq!(menu::value(s, "console").as_deref(), Some("series-x"));
        assert_eq!(menu::value(s, "aniso"), None);
        let upscaler_display = opt_text(s, "upscaler");
        assert_eq!(upscaler_display, "default");
    }
    let stored = std::fs::read_to_string(&file).unwrap();
    assert!(stored.contains("upscaler = default") && stored.contains("upscaler_mode = native") && stored.contains("resolution = 2560x1440"), "{stored}");
    assert!(!stored.contains("upscaler = dlss") && !stored.contains("upscaler = off"), "Series X uses default upscaler target");
    // Restart readback derives Series X without rewriting files.
    let sb = std::fs::read(&file).unwrap();
    let mb = std::fs::read(&menu_file).unwrap();
    reload_fixture(&file);
    assert_destination_state(&file, picture::NamedPreset::SeriesX, true);
    assert_eq!(std::fs::read(&file).unwrap(), sb);
    assert_eq!(std::fs::read(&menu_file).unwrap(), mb);
    // Manual Quality change: only mode changes; no global coupling of other Series X values; Custom.
    let (mode_o, quality_pick) = {
        let guard = state();
        let s = guard.as_ref().unwrap();
        let o = s.opts.iter().position(|o| o.def.key == "upscaler_mode").unwrap();
        let pick = s.opts[o].def.choices.iter().position(|c| c.text == "quality").expect("Quality choice");
        (o, pick)
    };
    menu::change(state().as_mut().unwrap(), mode_o, Some(quality_pick));
    {
        let guard = state();
        let s = guard.as_ref().unwrap();
        assert_eq!(effective_text(s, "upscaler_mode"), "quality");
        assert_eq!(effective_text(s, "upscaler"), "default", "no upscaler coupling");
        assert_eq!(effective_text(s, "frame_generation"), "off", "no FG coupling");
        assert_eq!(effective_text(s, "ray_reconstruction"), "on", "no RR coupling");
        assert_eq!(effective_text(s, "rr_raw"), "on", "no Raw coupling");
        assert_eq!(effective_text(s, "resolution"), "2560x1440");
        assert_eq!(picture::current(s, row), 0, "manual Quality derives Custom");
    }
    reload_fixture(&file);
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0, "manual Quality persists as Custom after restart");
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(picture::NamedPreset::SeriesX));
    assert_destination_state(&file, picture::NamedPreset::SeriesX, true);
    // Manual upscaler off also derives Custom; re-apply returns Series X.
    let (up_o, off_pick) = {
        let guard = state();
        let s = guard.as_ref().unwrap();
        let o = s.opts.iter().position(|o| o.def.key == "upscaler").unwrap();
        let pick = s.opts[o].def.choices.iter().position(|c| c.text == "off").unwrap();
        (o, pick)
    };
    menu::change(state().as_mut().unwrap(), up_o, Some(off_pick));
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0, "manual upscaler off derives Custom");
    reload_fixture(&file);
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0);
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(picture::NamedPreset::SeriesX));
    assert_destination_state(&file, picture::NamedPreset::SeriesX, true);
    let _ = std::fs::remove_dir_all(&folder);
}

/// F10 applies and derives RR/raw defaults per preset: Series S leaves both
/// off (default), while Series X, PS5 Pro and Ultra set both on; manual Raw
/// changes stay independent, derive Custom and survive restart until re-applied.
#[test]
fn f10_presets_default_rr_raw_per_preset_and_manual_raw_override() {
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _console_guard = EnvVarGuard::take("DARNER_CONSOLE");
    // SAFETY: held under MENU_STATE_LOCK for the test.
    unsafe { std::env::remove_var("DARNER_CONSOLE") };
    let folder = std::env::temp_dir().join(format!("indica-f10-preset-rrraw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.ini");
    let row = extra::start("picture_preset").unwrap();
    use picture::NamedPreset::*;
    for preset in picture::NamedPreset::ALL {
        load_fixture(&file, EXISTING_QUALITY_SETTINGS, EXISTING_QUALITY_MENU);
        picture::apply_preset(state().as_mut().unwrap(), row, preset_index(preset));
        assert_destination_state(&file, preset, true);
        let want = if preset == SeriesS { ("default", "default") } else { ("on", "on") };
        {
            let guard = state();
            let s = guard.as_ref().unwrap();
            assert_eq!((effective_text(s, "ray_reconstruction").as_str(), effective_text(s, "rr_raw").as_str()), want, "{preset:?}");
        }
        reload_fixture(&file);
        assert_destination_state(&file, preset, true);
        assert_eq!(picture::current(state().as_ref().unwrap(), row), preset_index(preset), "{preset:?}: readback after restart");
    }
    // Manual Raw off after Series X: only rr_raw changes, RR stays on, derives Custom, persists.
    let raw_row = extra::start("rr_raw").unwrap();
    load_fixture(&file, EXISTING_QUALITY_SETTINGS, EXISTING_QUALITY_MENU);
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(SeriesX));
    extra::pick(state().as_mut().unwrap(), raw_row, 0);
    {
        let guard = state();
        let s = guard.as_ref().unwrap();
        assert_eq!(effective_text(s, "ray_reconstruction"), "on", "manual Raw off keeps RR on");
        assert_eq!(effective_text(s, "rr_raw"), "off");
        assert_eq!(picture::current(s, row), 0, "manual Raw off derives Custom");
    }
    reload_fixture(&file);
    assert_eq!(effective_text(state().as_ref().unwrap(), "rr_raw"), "off");
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0, "manual Raw off persists as Custom");
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(SeriesX));
    assert_destination_state(&file, SeriesX, true);
    // Series S manual Raw on: RR stays default/off, Custom, persists; re-apply Series S restores default/off.
    load_fixture(&file, EXISTING_QUALITY_SETTINGS, EXISTING_QUALITY_MENU);
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(SeriesS));
    extra::pick(state().as_mut().unwrap(), raw_row, 1);
    {
        let guard = state();
        let s = guard.as_ref().unwrap();
        assert_eq!(effective_text(s, "ray_reconstruction"), "default", "Series S manual Raw on leaves RR off/default");
        assert_eq!(effective_text(s, "rr_raw"), "on");
        assert_eq!(picture::current(s, row), 0, "Series S manual Raw on derives Custom");
    }
    reload_fixture(&file);
    assert_eq!(effective_text(state().as_ref().unwrap(), "rr_raw"), "on");
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0, "Series S manual Raw on persists as Custom");
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(SeriesS));
    assert_destination_state(&file, SeriesS, true);
    let _ = std::fs::remove_dir_all(&folder);
}

/// F10 PRESETS offers exactly the four first-run Indica presets (Series S,
/// Series X, PS5 Pro, Ultra=quality) with Custom derived; no old Darner
/// seven-preset list is exposed.
#[test]
fn f10_presets_row_exposes_only_the_four_indica_presets_and_derived_custom() {
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _console_guard = EnvVarGuard::take("DARNER_CONSOLE");
    // SAFETY: held under MENU_STATE_LOCK for the test.
    unsafe { std::env::remove_var("DARNER_CONSOLE") };
    let folder = std::env::temp_dir().join(format!("indica-f10-presets-row-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.ini");
    load_fixture(&file, EXISTING_QUALITY_SETTINGS, EXISTING_QUALITY_MENU);
    let row = extra::start("picture_preset").unwrap();
    let values: Vec<&str> = extra::STARTS[row].values.iter().map(|(value, _)| *value).collect();
    assert_eq!(values, ["custom", "balanced", "console", "ps5pronative", "quality"]);
    let names: Vec<String> = extra::STARTS[row]
        .values
        .iter()
        .map(|(_, key)| crate::panels::f1::base::core::i18n::text(key).to_owned())
        .collect();
    assert_eq!(names, ["Custom", "Series S", "Series X", "PS5 Pro", "Ultra"]);
    for old in ["ultra", "low", "medium", "high", "veryhigh", "max"] {
        assert!(!values.contains(&old), "old Darner picture preset {old} must not be offered");
    }
    // The first-run Ultra layout already derives Ultra, even without a stored picture_preset.
    assert_eq!(ini_value(&std::fs::read_to_string(&file).unwrap(), "picture_preset"), None);
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 4);
    // A fresh/default file matches none of the four -> Custom (index 0).
    let fresh = folder.join("fresh.ini");
    load_fixture(&fresh, "[picture]\nupscaler = fsr\n", "language = en\n");
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0, "unmatched settings derive Custom");
    // Existing Alpha2-style settings that match no preset derive Custom and
    // stay byte-identical on readback/restart.
    let alpha2 = EXISTING_QUALITY_SETTINGS.replacen("resolution = 2560x1440", "resolution = 3840x2160", 1);
    let alpha_file = folder.join("alpha2.ini");
    load_fixture(&alpha_file, &alpha2, "language = en\nconsole = series-x\n");
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0, "Alpha2 custom settings are not falsely named");
    let before = std::fs::read(&alpha_file).unwrap();
    reload_fixture(&alpha_file);
    assert_eq!(std::fs::read(&alpha_file).unwrap(), before, "readback does not rewrite existing Alpha2 settings");
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0);
    let _ = std::fs::remove_dir_all(&folder);
}

/// Ultra now derives from DLSS native 1.0 (DLAA), while Quality remains a
/// valid manual upscaler_mode choice and derives Custom after Ultra.
#[test]
fn ultra_uses_dlss_native_and_manual_quality_derives_custom() {
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _console_guard = EnvVarGuard::take("DARNER_CONSOLE");
    // SAFETY: held under MENU_STATE_LOCK for the test.
    unsafe { std::env::remove_var("DARNER_CONSOLE") };
    let folder = std::env::temp_dir().join(format!("indica-f10-ultra-native-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.ini");
    let row = extra::start("picture_preset").unwrap();
    load_fixture(&file, EXISTING_QUALITY_SETTINGS, EXISTING_QUALITY_MENU);
    assert_eq!(effective_text(state().as_ref().unwrap(), "upscaler"), "default", "upscaler stays default (resolves to DLSS on RTX)");
    assert_eq!(effective_text(state().as_ref().unwrap(), "upscaler_mode"), "native");
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 4, "Ultra derives from default upscaler + native mode readback");
    let (mode_o, quality_pick) = {
        let guard = state();
        let s = guard.as_ref().unwrap();
        let o = s.opts.iter().position(|o| o.def.key == "upscaler_mode").unwrap();
        let pick = s.opts[o]
            .def
            .choices
            .iter()
            .position(|c| c.text == "quality")
            .expect("quality remains a manual upscaler_mode choice");
        (o, pick)
    };
    menu::change(state().as_mut().unwrap(), mode_o, Some(quality_pick));
    assert_eq!(effective_text(state().as_ref().unwrap(), "upscaler"), "default", "manual Quality keeps default upscaler");
    assert_eq!(effective_text(state().as_ref().unwrap(), "upscaler_mode"), "quality");
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0, "manual Quality derives Custom");
    let stored = std::fs::read_to_string(&file).unwrap();
    assert!(stored.contains("upscaler_mode = quality"), "{stored}");
    reload_fixture(&file);
    assert_eq!(effective_text(state().as_ref().unwrap(), "upscaler_mode"), "quality");
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0, "manual Quality persists as Custom");
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(picture::NamedPreset::Ultra));
    assert_destination_state(&file, picture::NamedPreset::Ultra, true);
    assert_eq!(effective_text(state().as_ref().unwrap(), "upscaler"), "default");
    assert_eq!(effective_text(state().as_ref().unwrap(), "upscaler_mode"), "native");
    let _ = std::fs::remove_dir_all(&folder);
}

/// Applying each F10 preset persists the same contract mapping as first-run and
/// survives restart; manual edits to a preset-owned field derive Custom, while
/// unrelated personal fields stay as they are and do not break readback.
#[test]
fn f10_preset_apply_persists_contract_mapping_and_readback_after_restart() {
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _console_guard = EnvVarGuard::take("DARNER_CONSOLE");
    unsafe { std::env::remove_var("DARNER_CONSOLE") };
    let folder = std::env::temp_dir().join(format!("indica-f10-preset-apply-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.ini");
    let menu_file = folder.join("menu_style.ini");
    let row = extra::start("picture_preset").unwrap();
    let settings = EXISTING_QUALITY_SETTINGS.replacen(
        "[picture]\n",
        "[picture]\nupscaler_sharpener = cas\ngamma = 20\ntaa = 1\n",
        1,
    );
    let menu = format!("{EXISTING_QUALITY_MENU}aspect_ratio = 21:9\nultrawide_scale = 80\n");
    for preset in picture::NamedPreset::ALL {
        load_fixture(&file, &settings, &menu);
        picture::apply_preset(state().as_mut().unwrap(), row, preset_index(preset));
        assert_destination_state(&file, preset, true);
        let stored = std::fs::read_to_string(&file).unwrap();
        for line in ["upscaler_sharpener = cas", "gamma = 20", "taa = 1", "mystery_picture_key = keep", "unknown_untested_key = keep", "bind_a = x", "bind_b = y"] {
            assert!(stored.contains(line), "{preset:?}: preserved {line}:\n{stored}");
        }
        let stored_menu = std::fs::read_to_string(&menu_file).unwrap();
        for (key, value) in [("language", "en"), ("ultrawide", "enabled"), ("aspect_ratio", "21:9"), ("ultrawide_scale", "80"), ("unknown_menu_key", "keep")] {
            assert_eq!(ini_value(&stored_menu, key).as_deref(), Some(value), "{preset:?}: preserved menu {key}");
        }
        // Readback/restart does not rewrite the files.
        let settings_bytes = std::fs::read(&file).unwrap();
        let menu_bytes = std::fs::read(&menu_file).unwrap();
        reload_fixture(&file);
        assert_eq!(std::fs::read(&file).unwrap(), settings_bytes, "{preset:?}: restart readback leaves settings.ini");
        assert_eq!(std::fs::read(&menu_file).unwrap(), menu_bytes, "{preset:?}: restart readback leaves menu_style.ini");
        assert_destination_state(&file, preset, true);
    }
    // Manual change of a preset-owned field -> Custom, persists across restart;
    // re-applying the preset restores the contract destination.
    load_fixture(&file, &settings, &menu);
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(picture::NamedPreset::Ultra));
    let (reflex_o, reflex_off) = {
        let guard = state();
        let s = guard.as_ref().unwrap();
        let o = s.opts.iter().position(|o| o.def.key == "reflex").unwrap();
        let off = s.opts[o].def.choices.iter().position(|c| c.text == "off").unwrap();
        (o, off)
    };
    menu::change(state().as_mut().unwrap(), reflex_o, Some(reflex_off));
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0, "manual owned change derives Custom");
    assert_eq!(ini_value(&std::fs::read_to_string(&menu_file).unwrap(), "picture_preset").as_deref(), Some("quality"), "stored hint is not rewritten by readback");
    reload_fixture(&file);
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0, "manual change persists across restart");
    assert_eq!(opt_text(state().as_ref().unwrap(), "reflex"), "off");
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(picture::NamedPreset::Ultra));
    assert_destination_state(&file, picture::NamedPreset::Ultra, true);
    // Manual change of a non-owned field (sharpener filter CAS) keeps the preset derived.
    {
        let raw = extra::start("sharpener").unwrap();
        super::extra::pick(state().as_mut().unwrap(), raw, 1); // CAS
    }
    assert_eq!(row_text(state().as_ref().unwrap(), "sharpener"), "cas");
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 4, "personal sharpener filter does not break Ultra readback");
    reload_fixture(&file);
    assert_eq!(row_text(state().as_ref().unwrap(), "sharpener"), "cas");
    assert_eq!(ini_value(&std::fs::read_to_string(&file).unwrap(), "upscaler_sharpener").as_deref(), Some("cas"));
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 4, "CAS filter survives restart and Ultra still matches");
    let _ = std::fs::remove_dir_all(&folder);
}

/// ALL 12 ordered cross-preset switches (4x3): each destination resets ONLY
/// the preset-owned fields to the independent contract values, stale values
/// from the prior preset (console series-s, resolution 2560x1440,
/// motion_blur_scale 1.5, reflex boost, stale aniso 16, sharpen/upscaler/RR/raw/framegen) do
/// not leak, and unrelated personal settings/keybinds/ultrawide stay intact.
#[test]
fn all_twelve_f10_preset_switches_reset_owned_fields_and_preserve_unrelated() {
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _console_guard = EnvVarGuard::take("DARNER_CONSOLE");
    unsafe { std::env::remove_var("DARNER_CONSOLE") };
    let folder = std::env::temp_dir().join(format!("indica-f10-preset-switches-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.ini");
    let menu_file = folder.join("menu_style.ini");
    let controls_file = folder.join("controls.ini");
    std::fs::write(&controls_file, "mouse_sensitivity = 2\n").unwrap();
    let row = extra::start("picture_preset").unwrap();
    let settings = EXISTING_QUALITY_SETTINGS.replacen(
        "[picture]\n",
        "[picture]\n; personal comment\nupscaler_sharpener = cas\ngamma = 20\ntaa = 1\n",
        1,
    );
    let menu = format!("{EXISTING_QUALITY_MENU}aspect_ratio = 21:9\nultrawide_scale = 80\n");
    use picture::NamedPreset::*;
    for source in picture::NamedPreset::ALL {
        for dest in picture::NamedPreset::ALL {
            if source == dest {
                continue;
            }
            load_fixture(&file, &settings, &menu);
            picture::apply_preset(state().as_mut().unwrap(), row, preset_index(source));
            assert_destination_state(&file, source, true);
            picture::apply_preset(state().as_mut().unwrap(), row, preset_index(dest));
            assert_destination_state(&file, dest, true);
            let stored = std::fs::read_to_string(&file).unwrap();
            assert!(stored.contains("; Alpha 2 user settings"), "{source:?}->{dest:?}: comment kept");
            assert!(stored.contains("; personal comment"), "{source:?}->{dest:?}: personal comment kept");
            for line in [
                "upscaler_sharpener = cas",
                "gamma = 20",
                "taa = 1",
                "mystery_picture_key = keep",
                "unknown_untested_key = keep",
                "bind_a = x",
                "bind_b = y",
            ] {
                assert!(stored.contains(line), "{source:?}->{dest:?}: preserved {line}:\n{stored}");
            }
            let stored_menu = std::fs::read_to_string(&menu_file).unwrap();
            for (key, value) in [
                ("language", "en"),
                ("ultrawide", "enabled"),
                ("aspect_ratio", "21:9"),
                ("ultrawide_scale", "80"),
                ("unknown_menu_key", "keep"),
            ] {
                assert_eq!(ini_value(&stored_menu, key).as_deref(), Some(value), "{source:?}->{dest:?}: menu {key}");
            }
            assert_eq!(std::fs::read(&controls_file).unwrap(), b"mouse_sensitivity = 2\n", "{source:?}->{dest:?}: controls.ini untouched");
            // Stale prior-preset values never leak to destinations that do not own them.
            if dest != SeriesS {
                assert_ne!(ini_value(&stored_menu, "console").as_deref(), Some("series-s"), "{source:?}->{dest:?}: stale console series-s");
            }
            if dest != SeriesX && dest != Ps5Pro && dest != Ultra {
                assert_ne!(ini_value(&stored, "resolution").as_deref(), Some("2560x1440"), "{source:?}->{dest:?}: stale resolution 2560x1440");
            }
            if dest != Ps5Pro {
                assert_ne!(ini_value(&stored, "motion_blur_scale").as_deref(), Some("1.5"), "{source:?}->{dest:?}: stale motion_blur_scale 1.5");
            }
            assert_ne!(ini_value(&stored, "reflex").as_deref(), Some("boost"), "{source:?}->{dest:?}: stale reflex boost");
            assert_eq!(
                ini_value(&stored, "upscaler_sharpening").as_deref(),
                Some(contract_text(dest, "upscaler_sharpening")),
                "{source:?}->{dest:?}: sharpen destination"
            );
            assert_eq!(ini_value(&stored_menu, "aniso"), None, "{source:?}->{dest:?}: aniso absent");
            // Restart from disk: no writes, same derived preset and stored destination.
            let sb = std::fs::read(&file).unwrap();
            let mb = std::fs::read(&menu_file).unwrap();
            reload_fixture(&file);
            assert_eq!(std::fs::read(&file).unwrap(), sb, "{source:?}->{dest:?}: restart leaves settings.ini");
            assert_eq!(std::fs::read(&menu_file).unwrap(), mb, "{source:?}->{dest:?}: restart leaves menu_style.ini");
            assert_destination_state(&file, dest, true);
        }
    }
    let _ = std::fs::remove_dir_all(&folder);
}

/// Personal CAS sharpener filter `[picture] upscaler_sharpener = cas` is not
/// preset-owned and survives every preset apply; the preset-owned `sharpen`
/// field `[picture] upscaler_sharpening` takes the destination value (off for
/// Series S/X/PS5 Pro, default for Ultra matching current graphics). A manual
/// 0.2 choice afterward derives Custom and survives restart; re-applying the
/// preset restores its destination while CAS stays.
#[test]
fn personal_cas_sharpener_filter_is_preserved_while_presets_set_contract_sharpen() {
    use picture::NamedPreset::Ultra;
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _console_guard = EnvVarGuard::take("DARNER_CONSOLE");
    unsafe { std::env::remove_var("DARNER_CONSOLE") };
    let folder = std::env::temp_dir().join(format!("indica-f10-preset-cas-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.ini");
    let row = extra::start("picture_preset").unwrap();
    let personal = "[picture]\nupscaler_sharpener = cas\nupscaler_sharpening = 0.2\nmystery_picture_key = keep\n\n[untested]\nbvh_quality = low\n";
    for preset in picture::NamedPreset::ALL {
        load_fixture(&file, personal, "language = en\n");
        assert_eq!(opt_text(state().as_ref().unwrap(), "upscaler_sharpening"), "0.2");
        assert_eq!(row_text(state().as_ref().unwrap(), "sharpener"), "cas");
        picture::apply_preset(state().as_mut().unwrap(), row, preset_index(preset));
        assert_destination_state(&file, preset, true);
        let stored = std::fs::read_to_string(&file).unwrap();
        assert!(stored.contains("upscaler_sharpener = cas"), "{preset:?}: personal CAS filter kept:\n{stored}");
        let sharpen = contract_text(preset, "upscaler_sharpening");
        assert!(stored.contains(&format!("upscaler_sharpening = {sharpen}")), "{preset:?}: preset sharpen {sharpen}:\n{stored}");
        assert!(stored.contains("mystery_picture_key = keep"), "{preset:?}: unrelated key kept");
        assert_eq!(row_text(state().as_ref().unwrap(), "sharpener"), "cas", "{preset:?}: CAS filter readback");
        assert_eq!(opt_text(state().as_ref().unwrap(), "upscaler_sharpening"), sharpen, "{preset:?}: sharpen destination readback");
        reload_fixture(&file);
        assert_eq!(picture::current(state().as_ref().unwrap(), row), preset_index(preset));
        assert_eq!(row_text(state().as_ref().unwrap(), "sharpener"), "cas");
    }
    // Manual personal CAS 0.2 after a preset -> derived Custom, kept on restart.
    load_fixture(&file, personal, "language = en\n");
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(Ultra));
    let (sharpen_o, sharpen_02) = {
        let guard = state();
        let s = guard.as_ref().unwrap();
        let o = s.opts.iter().position(|o| o.def.key == "upscaler_sharpening").unwrap();
        let pick = s.opts[o].def.choices.iter().position(|c| c.text == "0.2").unwrap();
        (o, pick)
    };
    menu::change(state().as_mut().unwrap(), sharpen_o, Some(sharpen_02));
    assert_eq!(row_text(state().as_ref().unwrap(), "sharpener"), "cas");
    assert_eq!(opt_text(state().as_ref().unwrap(), "upscaler_sharpening"), "0.2");
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0, "manual 0.2 derives Custom");
    reload_fixture(&file);
    let stored = std::fs::read_to_string(&file).unwrap();
    assert!(stored.contains("upscaler_sharpener = cas") && stored.contains("upscaler_sharpening = 0.2"), "{stored}");
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0, "manual CAS 0.2 persists as Custom");
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(Ultra));
    assert_destination_state(&file, Ultra, true);
    assert!(std::fs::read_to_string(&file).unwrap().contains("upscaler_sharpener = cas"), "CAS filter still kept after re-apply");
    let _ = std::fs::remove_dir_all(&folder);
}

/// Raw reflections stays an independent opt-in after a preset: manual Raw off
/// writes only `rr_raw`, leaves Ray Reconstruction on, and derives Custom;
/// restart preserves it; applying a preset resets the owned RR/raw pair.
#[test]
fn f10_raw_toggle_after_ultra_writes_only_rr_raw_and_preset_reset_restores_it() {
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _console_guard = EnvVarGuard::take("DARNER_CONSOLE");
    unsafe { std::env::remove_var("DARNER_CONSOLE") };
    let folder = std::env::temp_dir().join(format!("indica-f10-preset-raw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.ini");
    let row = extra::start("picture_preset").unwrap();
    let raw_row = extra::start("rr_raw").unwrap();
    load_fixture(&file, EXISTING_QUALITY_SETTINGS, EXISTING_QUALITY_MENU);
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 4, "Ultra on");
    assert_eq!(row_text(state().as_ref().unwrap(), "rr_raw"), "1");
    extra::pick(state().as_mut().unwrap(), raw_row, 0); // Raw off
    {
        let guard = state();
        let s = guard.as_ref().unwrap();
        assert_eq!(effective_text(s, "rr_raw"), "off");
        assert_eq!(effective_text(s, "ray_reconstruction"), "on", "manual Raw toggle never changes RR");
        assert_eq!(row_text(s, "rr_raw"), "0");
        assert_eq!(picture::current(s, row), 0, "manual Raw off derives Custom");
    }
    let stored = std::fs::read_to_string(&file).unwrap();
    assert!(stored.contains("rr_raw = off") && stored.contains("ray_reconstruction = on"), "{stored}");
    assert!(stored.contains("mystery_picture_key = keep"), "{stored}");
    reload_fixture(&file);
    assert_eq!(picture::current(state().as_ref().unwrap(), row), 0, "Raw override persists as Custom");
    assert_eq!(effective_text(state().as_ref().unwrap(), "rr_raw"), "off");
    // Applying Series S resets both owned RR/raw fields to default (off/off).
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(picture::NamedPreset::SeriesS));
    assert_destination_state(&file, picture::NamedPreset::SeriesS, true);
    assert_eq!(row_text(state().as_ref().unwrap(), "rr_raw"), "0");
    let stored = std::fs::read_to_string(&file).unwrap();
    assert!(stored.contains("ray_reconstruction = default") && stored.contains("rr_raw = default"), "{stored}");
    // Ultra sets both on again.
    picture::apply_preset(state().as_mut().unwrap(), row, preset_index(picture::NamedPreset::Ultra));
    assert_destination_state(&file, picture::NamedPreset::Ultra, true);
    assert_eq!(row_text(state().as_ref().unwrap(), "rr_raw"), "1");
    let stored = std::fs::read_to_string(&file).unwrap();
    assert!(stored.contains("ray_reconstruction = on") && stored.contains("rr_raw = on"), "{stored}");
    let _ = std::fs::remove_dir_all(&folder);
}

/// BOM, CRLF, comments, unknown/unsupported keys, keybind [controller]
/// lines, personal non-preset fields, ultrawide menu keys and controls.ini
/// survive preset apply byte-for-byte/value-for-value.
#[test]
fn f10_preset_apply_preserves_unrelated_overrides_byte_for_byte() {
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _console_guard = EnvVarGuard::take("DARNER_CONSOLE");
    unsafe { std::env::remove_var("DARNER_CONSOLE") };
    let folder = std::env::temp_dir().join(format!("indica-f10-preset-preserve-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.ini");
    let menu_file = folder.join("menu_style.ini");
    let controls_file = folder.join("controls.ini");
    std::fs::write(&controls_file, "mouse_sensitivity = 2\ninvert_y = 1\n").unwrap();
    let settings = "\u{feff}; my personal settings\r\n[picture]\r\nresolution = 3840x2160 ; mine\r\nupscaler_sharpener = cas\r\nupscaler_sharpening = 0.2\r\ngamma = 20\r\ntaa = 1\r\nunknown_picture_key = keep ; keep\r\nframe_rate_cap = 30\r\nrender_scale = 99\r\n\r\n[controller]\r\nbind_a = x\r\nbind_b = y\r\n\r\n[custom]\r\nmy_section_key = keep\r\n";
    let menu = "language = en\nconsole = series-s\naniso = 8\nultrawide = disabled\naspect_ratio = 21:9\nultrawide_scale = 80\nunknown_menu_key = keep\n";
    let row = extra::start("picture_preset").unwrap();
    for preset in picture::NamedPreset::ALL {
        load_fixture(&file, settings, menu);
        let before = std::fs::read_to_string(&file).unwrap();
        let menu_before = std::fs::read_to_string(&menu_file).unwrap();
        picture::apply_preset(state().as_mut().unwrap(), row, preset_index(preset));
        assert_destination_state(&file, preset, true);
        let after = std::fs::read_to_string(&file).unwrap();
        assert!(after.starts_with('\u{feff}'), "{preset:?}: BOM preserved");
        assert!(after.contains("\r\n") && !after.replace("\r\n", "").contains('\n'), "{preset:?}: CRLF preserved");
        for line in [
            "; my personal settings",
            "upscaler_sharpener = cas",
            "gamma = 20",
            "taa = 1",
            "unknown_picture_key = keep ; keep",
            "frame_rate_cap = 30",
            "render_scale = 99",
            "bind_a = x",
            "bind_b = y",
            "my_section_key = keep",
        ] {
            assert!(after.contains(line), "{preset:?}: kept line `{line}`:\n{after}");
        }
        assert_eq!(
            before.lines().find(|l| l.contains("upscaler_sharpener =")).map(str::trim),
            after.lines().find(|l| l.contains("upscaler_sharpener =")).map(str::trim),
            "{preset:?}: personal CAS line unchanged"
        );
        let menu_after = std::fs::read_to_string(&menu_file).unwrap();
        for (key, value) in [
            ("language", "en"),
            ("ultrawide", "disabled"),
            ("aspect_ratio", "21:9"),
            ("ultrawide_scale", "80"),
            ("unknown_menu_key", "keep"),
        ] {
            assert_eq!(ini_value(&menu_after, key).as_deref(), Some(value), "{preset:?}: menu {key}");
            assert_eq!(ini_value(&menu_before, key).as_deref(), Some(value), "{preset:?}: menu {key} was already");
        }
        assert_eq!(std::fs::read(&controls_file).unwrap(), b"mouse_sensitivity = 2\ninvert_y = 1\n", "{preset:?}: controls.ini untouched");
        // Restart from disk: readback derives the same preset; files unchanged by readback.
        let sb = std::fs::read(&file).unwrap();
        let mb = std::fs::read(&menu_file).unwrap();
        reload_fixture(&file);
        assert_eq!(std::fs::read(&file).unwrap(), sb);
        assert_eq!(std::fs::read(&menu_file).unwrap(), mb);
        assert_destination_state(&file, preset, true);
    }
    let _ = std::fs::remove_dir_all(&folder);
}

/// Actual-code CPU previews of the F10 PRESETS row on the Quick page for the
/// derived Custom state and the four Indica presets. Runs only when
/// `DARNER_TEST_PRESET_PICTURES` is set; paints through `look::show` and the
/// real `overlay::dmenu` chips, no mock.
#[test]
fn render_f10_preset_picker_previews_when_requested() {
    let Some(dir) = std::env::var_os("DARNER_TEST_PRESET_PICTURES").map(PathBuf::from) else { return };
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _console_guard = EnvVarGuard::take("DARNER_CONSOLE");
    unsafe { std::env::remove_var("DARNER_CONSOLE") };
    std::fs::create_dir_all(&dir).unwrap();
    let folder = std::env::temp_dir().join(format!("indica-f10-preset-previews-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.ini");
    let row = extra::start("picture_preset").unwrap();
    let output = [2560u32, 1440u32];
    let base_menu = "language = en\nultrawide = enabled\nunknown_menu_key = keep\n";
    let custom = EXISTING_QUALITY_SETTINGS.replacen("resolution = 2560x1440", "resolution = 3840x2160", 1);
    let cases: Vec<(&str, Option<picture::NamedPreset>, usize)> = vec![
        ("custom", None, 0),
        ("series-s", Some(picture::NamedPreset::SeriesS), 1),
        ("series-x", Some(picture::NamedPreset::SeriesX), 2),
        ("ps5-pro", Some(picture::NamedPreset::Ps5Pro), 3),
        ("ultra", Some(picture::NamedPreset::Ultra), 4),
    ];
    for (name, preset, want) in cases {
        let settings = if preset.is_some() { EXISTING_QUALITY_SETTINGS } else { &custom };
        load_fixture(&file, settings, base_menu);
        if let Some(preset) = preset {
            picture::apply_preset(state().as_mut().unwrap(), row, preset_index(preset));
        }
        assert_eq!(picture::current(state().as_ref().unwrap(), row), want, "{name}: derived state");
        menu::open_now(state().as_mut().unwrap());
        assert!(look::show(state().as_ref().unwrap()), "{name}: F10 paints");
        menu::show(state().as_ref().unwrap());
        let pane = overlay::painted((output[0], output[1])).expect("F10 preset preview painted");
        let (_, rects) = overlay::dmenu::hit_rects().expect("hit rects after paint");
        let chips: Vec<usize> = rects
            .iter()
            .filter_map(|(hit, _)| match hit {
                overlay::dmenu::Hit::Preset(index) => Some(*index),
                _ => None,
            })
            .collect();
        assert_eq!(chips, vec![0, 1, 2, 3, 4], "{name}: four presets + derived Custom chips painted");
        let path = dir.join(format!("f10-presets-{name}-2560.png"));
        png(&path, output, &pane);
        assert!(path.is_file(), "{name}: preview saved {}", path.display());
        // Close the menu before loading the next fixture.
        menu::close(state().as_mut().unwrap());
    }
    let _ = std::fs::remove_dir_all(&folder);
}

/// One picture as a PNG file, over a grey that stands for the game.
fn png(path: &Path, output: [u32; 2], pane: &crate::panels::Pane) {
    let [w, h] = output;
    let mut rows = Vec::new();
    for y in 0..h {
        rows.push(0u8);
        for x in 0..w {
            let (px, py) = (x.wrapping_sub(pane.at[0]), y.wrapping_sub(pane.at[1]));
            let texel = if px < pane.size[0] && py < pane.size[1] { pane.texels[(py * pane.size[0] + px) as usize] } else { 0 };
            let under = 96 * (255 - (texel >> 24)) / 255;
            rows.extend([16, 8, 0].map(|at| ((texel >> at & 255) + under).min(255) as u8));
        }
    }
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

#[test]
fn the_menu_draws_from_indica_tokens_without_the_legacy_neon_palette() {
    use crate::panels::theme as shared;
    use overlay::dfont::theme as t;
    let rgb = shared::rgb;
    for (actual, expected) in [
        (t::BG, shared::IND_BG),
        (t::RAIL, shared::IND_RAIL),
        (t::FIELD, shared::IND_FIELD),
        (t::SURFACE, shared::IND_SURFACE),
        (t::ROW_HI, shared::IND_RAISED),
        (t::DEEP, shared::IND_DEEP),
        (t::MENU_BG, shared::IND_SHEET),
        (t::GRAPH_BG, shared::IND_FIELD),
        (t::BORDER, shared::IND_EDGE),
        (t::EDGE_STRONG, shared::IND_EDGE_STRONG),
        (t::DIVIDER, shared::IND_DEEP),
        (t::SHADOW, shared::IND_SHADOW),
        (t::INK, shared::IND_INK),
        (t::TEXT, shared::IND_INK),
        (t::LABEL, shared::IND_MUTED),
        (t::MUTED, shared::IND_MUTED),
        (t::FAINT, shared::IND_FAINT),
        (t::ACCENT, shared::IND_ACCENT),
        (t::ACCENT_HOVER, shared::IND_ACCENT_HOVER),
        (t::ACCENT_INK, shared::IND_ACCENT_INK),
        (t::COPPER, shared::IND_COPPER),
        (t::BRASS, shared::IND_BRASS),
        (t::LEAF, shared::IND_LEAF),
        (t::AMBER, shared::IND_AMBER),
        (t::DANGER, shared::IND_DANGER),
    ] {
        assert_eq!(actual, rgb(expected));
    }
    // The F1/F10 ground/token set is the Indica palette, not the old pink/cyan neon one.
    assert_ne!(t::BG, rgb(shared::BG));
    assert_ne!(t::ROW_HI, rgb(shared::ROW_HI));
    assert_ne!(t::ACCENT, rgb(shared::PINK));
    assert_ne!(t::BRASS, rgb(shared::CYAN));
    assert_ne!(t::LEAF, rgb(shared::MINT));
    let paint = include_str!("overlay/dmenu.rs");
    for banned in ["theme::PINK", "theme::CYAN", "theme::MINT", "theme::CORAL", "theme::WHITE", "INDICA NATIVE"] {
        assert!(!paint.contains(banned), "F1/F10 paint path still references {banned}");
    }
    assert_eq!(shared::menu_title(), "INDICA");
    assert_eq!(shared::tools_title(), "INDICA TOOLS");
}

#[test]
fn indica_only_brand_leaf_and_credits_replace_native_chrome_and_wing() {
    use crate::panels::theme as shared;
    assert_eq!(shared::MENU_TITLE, "INDICA");
    assert_eq!(shared::menu_title(), "INDICA");
    assert_eq!(shared::tools_title(), "INDICA TOOLS");
    for visible in [shared::menu_title(), shared::tools_title()] {
        let lower = visible.to_ascii_lowercase();
        assert!(!lower.contains("native"), "{visible}");
        assert!(!lower.contains("darner"), "{visible}");
        assert!(!visible.contains("F10"), "F10 stays a key hint, not brand text: {visible}");
    }
    let dmenu = include_str!("overlay/dmenu.rs");
    assert!(dmenu.contains("super::leaf::draw"), "the official leaf mark is drawn in the header");
    assert!(!dmenu.contains("Draw the four tapered wings"), "the old wing logo must be gone");
    assert!(!dmenu.contains("INDICA NATIVE"));
    assert!(!dmenu.contains("INDICA NATIVE  -  F10"));
    // The official Indica fan-leaf mark is embedded as vector leaves/veins/stem.
    let leaf = include_str!("overlay/leaf.rs");
    assert!(leaf.contains("const LEAVES") && leaf.contains("const VEINS") && leaf.contains("const STEM"));
    // About keeps credits (Darner/TrueKeys/etc.) but its own brand row is Indica-only.
    let studio = include_str!("studio.rs");
    assert!(studio.contains("row(\"Indica\", \"Working title\")"));
    assert!(!studio.contains("row(\"Indica Native\""));
    assert!(studio.contains("row(\"Darner\","));
    assert!(studio.contains("row(\"Trainer credit\", \"worldsmith by worldsmithh\")"));
    assert!(studio.contains("row(\"Controls credit\", \"TrueKeys by FiveNine\")"));
    assert!(studio.contains("row(\"Credits\", \"CREDITS.md / NOTICE.md / THIRD-PARTY-NOTICES.md\")"));
    // F10/Tools hints and Trainer semantics stay present in the view/menu code.
    let look = include_str!("look.rs");
    assert!(look.contains("title: crate::panels::theme::menu_title()"));
    assert!(studio.contains("v.title = crate::panels::theme::tools_title()"));
    assert!(look.contains("trainer.choice.label"));
}

#[test]
fn indica_fonts_are_embedded_and_measure_text_on_this_host() {
    use overlay::dfont::{Canvas, DISPLAY, Face, MONO, MONO_BOLD, TITLE, UI, UI_BOLD};
    assert_eq!(DISPLAY, "Archivo Expanded ExtraBold");
    assert_eq!(TITLE, "Archivo SemiExpanded");
    assert_eq!(UI, "IBM Plex Sans");
    assert_eq!(UI_BOLD, "IBM Plex Sans SmBld");
    assert_eq!(MONO, "IBM Plex Mono");
    assert_eq!(MONO_BOLD, "IBM Plex Mono SmBld");
    let mut c = Canvas::new(320, 64).expect("offscreen GDI canvas");
    for face in [Face::display(22), Face::title(20), Face::ui(14, false), Face::ui(14, true), Face::mono(11, false), Face::mono(11, true)] {
        let (w, h) = c.text_size("INDICA 0123", face);
        assert!(w > 0 && h > 0, "embedded face measured as empty: {w}x{h}");
    }
}

#[test]
fn selection_button_and_state_colours_follow_indica_tokens() {
    use crate::panels::theme as shared;
    use overlay::dmenu::{Mark, Tone, mark_colour, tone_colour};
    let rgb = shared::rgb;
    assert_eq!(tone_colour(Tone::On), rgb(shared::IND_LEAF));
    assert_eq!(tone_colour(Tone::Off), rgb(shared::IND_MUTED));
    assert_eq!(tone_colour(Tone::Choice), rgb(shared::IND_BRASS));
    assert_eq!(tone_colour(Tone::Plain), rgb(shared::IND_INK));
    assert_eq!(mark_colour(Mark::Good), rgb(shared::IND_LEAF));
    assert_eq!(mark_colour(Mark::Warn), rgb(shared::IND_AMBER));
    assert_eq!(mark_colour(Mark::Bad), rgb(shared::IND_DANGER));
    assert_eq!(mark_colour(Mark::Info), rgb(shared::IND_BRASS));
    assert_eq!(mark_colour(Mark::Quiet), rgb(shared::IND_MUTED));
    let paint = include_str!("overlay/dmenu.rs");
    // Primary buttons: vertical orchid gradient (#C77DFF → #B45CFF) in both the action bar and
    // the simple footer; selection is soft orchid tint + orchid edge/bar, never neon pink/cyan.
    assert!(paint.contains("round_rect_v((half.0, half.1, half.2, half.3), r, theme::ACCENT_HOVER, theme::ACCENT, 1.0, None)"));
    assert!(paint.contains("round_rect_v(btn, p(8.0), theme::ACCENT_HOVER, theme::ACCENT, 1.0, None)"));
    assert!(paint.contains("theme::ACCENT, theme::ACCENT, 0.16"));
    assert!(paint.contains("theme::ACCENT_HOVER, theme::ACCENT, 0.70"));
    assert!(!paint.contains("0.95*ease"));
    assert!(paint.contains("theme::LEAF") && paint.contains("theme::AMBER") && paint.contains("theme::DANGER"));
    // Legacy pill radii / white pills are gone from the action bar.
    assert!(!paint.contains("theme::TEXT, theme::TEXT, 1.0, None"));
    assert!(!paint.contains("p(pill)"));
}

#[test]
fn trainer_choice_fresh_default_is_kerosene_off_and_explicit_legacy_native_is_preserved() {
    let status = trainer_choice::status(None);
    // Private preview builds pin the Kerosene test allowlist, so the default Kerosene
    // preference is verified/active there; public builds remain honestly unavailable/Off.
    #[cfg(indica_private_preview)]
    let expected_default = ("kerosene", "kerosene", true);
    #[cfg(not(indica_private_preview))]
    let expected_default = ("kerosene", "off", false);
    assert_eq!((status.preferred.as_str(), status.active.as_str(), status.kerosene_available), expected_default);
    let native = trainer_choice::status(Some("native"));
    assert_eq!((native.preferred, native.active), (trainer_choice::TrainerChoice::Native, trainer_choice::TrainerChoice::Native));
    let off = trainer_choice::status(Some("off"));
    assert_eq!((off.preferred, off.active), (trainer_choice::TrainerChoice::Off, trainer_choice::TrainerChoice::Off));
    assert_eq!(trainer_choice::TrainerChoice::VISIBLE.map(trainer_choice::TrainerChoice::as_str), ["kerosene", "off"]);
    // The notice keys are covered by all 12 catalogs (i18n completeness test); conflict notices remain visible.
    assert_eq!(trainer_choice::shared_note_keys().len(), 5);
}

#[test]
fn trainer_choice_locales_are_valid_utf8_translations_without_ascii_substitution() {
    const TAGS: [&str; 12] = ["cs", "de", "en", "es", "fr", "it", "pl", "pt-BR", "ru", "tr", "zh-CN", "zh-TW"];
    const KEYS: [&str; 16] = [
        "trainer.choice.about",
        "trainer.choice.conflict.f4",
        "trainer.choice.conflict.hotkeys",
        "trainer.choice.conflict.truekeys",
        "trainer.choice.conflict.ws",
        "trainer.choice.kerosene",
        "trainer.choice.label",
        "trainer.choice.native",
        "trainer.choice.note.kerosene",
        "trainer.choice.note.native",
        "trainer.choice.note.off",
        "trainer.choice.note.restart",
        "trainer.choice.off",
        "trainer.choice.tag.kerosene",
        "trainer.choice.tag.native",
        "trainer.choice.tag.off",
    ];
    const PRODUCT_NAMES: [&str; 2] = ["trainer.choice.kerosene", "trainer.choice.native"];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../locales");
    for tag in TAGS {
        let path = root.join(format!("{tag}.json"));
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut found = std::collections::BTreeMap::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if !trimmed.starts_with("\"trainer.choice.") {
                continue;
            }
            let (key_json, rest) = trimmed.split_once(": ").expect("trainer.choice key/value line");
            let key = key_json.strip_prefix('"').and_then(|k| k.strip_suffix('"')).expect("quoted key");
            assert!(KEYS.contains(&key), "{tag}: unexpected key {key}");
            let rest = rest.strip_suffix(',').unwrap_or(rest);
            let value = rest.strip_prefix('"').and_then(|v| v.strip_suffix('"')).expect("quoted value");
            assert!(found.insert(key, value).is_none(), "{tag}: duplicate key {key}");
            assert!(!value.is_empty(), "{tag}: empty value for {key}");
            assert!(!value.contains('?') && !value.contains('\u{FFFD}'), "{tag}: corrupted substitution in {key}: {value}");
        }
        assert_eq!(found.len(), KEYS.len(), "{tag}: missing trainer.choice keys");
        if tag != "en" {
            let about = *found.get("trainer.choice.about").expect("about");
            assert!(about.chars().any(|c| !c.is_ascii()), "{tag}: about must be a real non-English translation");
            let non_ascii = KEYS.iter().filter(|&&key| !PRODUCT_NAMES.contains(&key) && found.get(key).is_some_and(|value| value.chars().any(|c| !c.is_ascii()))).count();
            assert!(non_ascii >= 6, "{tag}: expected non-ASCII translated text, got {non_ascii}");
        }
    }
}

#[test]
fn pause_menu_locales_use_indica_name_and_keep_other_pause_strings() {
    const TAGS: [&str; 12] = ["cs", "de", "en", "es", "fr", "it", "pl", "pt-BR", "ru", "tr", "zh-CN", "zh-TW"];
    // Pause achievements and quit entries stay exactly as they were (not replaced by the Indica name).
    const UNCHANGED: [(&str, &str, &str); 12] = [
        ("cs", "Úspěchy", "Ukončit hru"),
        ("de", "Erfolge", "Spiel beenden"),
        ("en", "Achievements", "Quit game"),
        ("es", "Logros", "Salir del juego"),
        ("fr", "Succès", "Quitter le jeu"),
        ("it", "Obiettivi", "Esci dal gioco"),
        ("pl", "Osiągnięcia", "Wyjdź z gry"),
        ("pt-BR", "Conquistas", "Sair do jogo"),
        ("ru", "Достижения", "Выйти из игры"),
        ("tr", "Başarımlar", "Oyundan çık"),
        ("zh-CN", "成就", "退出游戏"),
        ("zh-TW", "成就", "離開遊戲"),
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../locales");
    let mut abouts: Vec<String> = Vec::new();
    for tag in TAGS {
        let path = root.join(format!("{tag}.json"));
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut found = std::collections::BTreeMap::new();
        for key in [
            "achievements.pause_entry",
            "achievements.pause_menu_entry",
            "achievements.pause_quit_entry",
            "look.start.pause_entries.about",
        ] {
            let needle = format!("\"{key}\": ");
            let mut values = text.lines().filter_map(|line| {
                let trimmed = line.trim().trim_end_matches(',');
                let rest = trimmed.strip_prefix(&needle)?;
                let value = rest.strip_prefix('"')?.strip_suffix('"')?;
                Some(value.to_owned())
            });
            let value = values.next().unwrap_or_else(|| panic!("{tag}: missing {key}"));
            assert!(values.next().is_none(), "{tag}: duplicate {key}");
            found.insert(key, value);
        }
        // The pause menu's new entry is the proper name "Indica" in every locale (no Darner/translation).
        assert_eq!(found["achievements.pause_menu_entry"], "Indica", "{tag}");
        let (_, entry, quit) = UNCHANGED.iter().find(|(t, _, _)| *t == tag).expect("tag listed");
        assert_eq!(found["achievements.pause_entry"], *entry, "{tag}: pause_entry must stay unchanged");
        assert_eq!(found["achievements.pause_quit_entry"], *quit, "{tag}: pause_quit_entry must stay unchanged");
        // The help keeps ON/OFF behavior, the F1 note, next-start/default wording and mentions Indica (not Darner).
        let about = &found["look.start.pause_entries.about"];
        let lower = about.to_ascii_lowercase();
        assert!(lower.contains("indica"), "{tag}: help does not name the Indica menu: {about}");
        assert!(!lower.contains("darner"), "{tag}: help still says Darner: {about}");
        assert!(about.contains("F1"), "{tag}: help lost the F1 note: {about}");
        assert!(about.chars().count() >= 40, "{tag}: help lost its OFF/next-start/default text: {about}");
        abouts.push(about.clone());
    }
    abouts.sort();
    abouts.dedup();
    assert_eq!(abouts.len(), 12, "each locale keeps its own translated help text");
}

#[test]
fn the_pacing_row_shows_what_the_variable_makes_the_program_do() {
    let row = &extra::STARTS[extra::start("fg_backend").unwrap()];
    let shows = |variable, kept| row.values[extra::shown_of(row, variable, kept)].0;
    assert_eq!(["ngx", "darner", "sl", "Streamline"].map(|v| shows(Some(v), 0)), ["darner", "darner", "streamline", "streamline"]);
    // Whatever else is said there leaves it to the program, also over what is kept.
    assert_eq!(["auto", "x"].map(|v| shows(Some(v), 2)), ["auto", "auto"]);
    assert_eq!([0, 1, 2].map(|kept| shows(None, kept)), ["auto", "darner", "streamline"]);
}

/// Nothing chosen is DLSS here, and nothing else.
#[test]
fn who_generates_frames_is_in_the_simple_view() {
    use super::look::simple;
    assert!(simple("frame_generator") && simple("frame_generation") && !simple("fsr4_int8"));
}

#[test]
fn the_help_names_only_what_makes_pictures_here() {
    for key in ["upscaler", "frame_generation", "frame_generator"] {
        let def = SETTINGS.iter().find(|def| def.key == key).unwrap();
        for text in [menu::setting_about(def), def.about] {
            assert!(text.contains("DLSS") && !text.contains("MVFG") && !text.contains("DittoSR"), "{key}: {text}");
        }
    }
}

#[test]
fn the_frame_generator_by_itself_is_named() {
    i18n::initialize(Some("en"));
    let opt = |key| Opt { def: SETTINGS.iter().find(|def| def.key == key).unwrap(), wanted: None, running: None, title: None, env: None, ready: true };
    let text = opt("frame_generator").display_text(None).to_lowercase();
    assert!(text.contains("dlss") && !text.contains("fsr"), "{text}");
    assert!(opt("upscaler").display_text(None).to_lowercase().contains("fsr"));
    assert_eq!(opt("frame_generation").def.target.layer_default(), Some("off"));
}

/// (Part of the test below: the menu is open.)
fn words_of_an_input_method_reach_the_search(panels: &mut crate::panels::Panels) {
    use crate::panels::Event;
    let option = |key: &str| state().as_ref().unwrap().opts.iter().position(|o| o.def.key == key).unwrap();
    let language = option("language");
    let speak = |tag| {
        let choice = SETTINGS[language].choices.iter().position(|c| c.text == tag);
        menu::change(state().as_mut().unwrap(), language, choice);
        assert_eq!(i18n::language(), tag);
    };
    let mut hears = |event| panels.turn(Some(event), std::time::Instant::now());
    let words = |text: &str| Event::Text(text.into());
    let box_has = || look::searched(state().as_ref().unwrap());
    let found = || look::found(state().as_ref().unwrap());

    speak("zh-CN");
    let name = menu::setting_label(&SETTINGS[option("crowd_density")]).to_owned();
    assert!(!name.is_ascii(), "{name}");
    // Nobody asked for words: the window's input method stays away, and what comes all the same goes nowhere.
    hears(words(&name));
    assert_eq!((box_has(), takes_text()), (None, false));
    hears(Event::Key { vk: 0xBF, down: true });
    hears(Event::Key { vk: 0xBF, down: false });
    assert_eq!((box_has().as_deref(), takes_text()), (Some(""), true));
    // Word by word, as they are finished; a wide space is a space.
    let (first, rest) = name.split_at(name.chars().next().unwrap().len_utf8());
    hears(words(first));
    assert!(found().contains(&name), "{:?}", found());
    hears(words(rest));
    hears(words("\u{3000}"));
    assert_eq!(box_has(), Some(format!("{} ", name.to_lowercase())));
    assert!(found().contains(&name) && found().len() < 6, "{:?}", found());
    // What was typed before the method was done with it comes as plain letters, and finds the English names.
    for _ in 0..32 {
        hears(Event::Key { vk: 0x08, down: true });
        hears(Event::Key { vk: 0x08, down: false });
    }
    assert_eq!(box_has().as_deref(), Some(""));
    hears(words("Crowd"));
    assert!(box_has().as_deref() == Some("crowd") && found().contains(&name), "{:?}", found());
    hears(Event::Key { vk: 0x1B, down: true });
    hears(Event::Key { vk: 0x1B, down: false });
    assert!(box_has().is_none() && !takes_text() && menu_open());
    speak("en");
}

/// (Part of the test below: the menu is open.)
fn the_search_leads_to_the_benchmark(panels: &mut crate::panels::Panels) {
    use crate::panels::Event;
    let mut press = |vk| {
        for down in [true, false] {
            panels.turn(Some(Event::Key { vk, down }), std::time::Instant::now());
        }
    };
    let advisor = || look::tools_open(state().as_ref().unwrap());
    press(0xBF);
    for letter in *b"BENCHMARK" {
        press(letter);
    }
    let found = look::found(state().as_ref().unwrap());
    assert_eq!(found, [i18n::text("look.benchmark.label").to_owned()]);
    assert!(!advisor());
    // Its page is there, and the search box has none of its keys.
    press(0x0D);
    assert!(advisor() && look::searched(state().as_ref().unwrap()).is_none() && !takes_text());
    press(0x1B);
    assert!(!advisor() && menu_open());
}

/// (Part of the test below: the menu is open.) In the middle and at a side.
fn the_logs_zip_is_in_the_simple_footer(output: [u32; 2], pictures: Option<&Path>) {
    use overlay::dmenu::{BarSpot, Hit, hit_at};
    for place in ["middle", "left"] {
        menu::set_value(state().as_mut().unwrap(), "menu_layout", Some(place));
        menu::show(state().as_ref().unwrap());
        let pane = overlay::painted((output[0], output[1])).unwrap();
        if let Some(to) = pictures {
            png(&to.join(format!("footer-{place}.png")), output, &pane);
        }
        let all: Vec<Hit> = (0..pane.size[1]).step_by(6).flat_map(|y| (0..pane.size[0]).step_by(12).map(move |x| (x, y))).filter_map(|(x, y)| hit_at((pane.at[0] + x, pane.at[1] + y))).collect();
        for button in [Hit::Bar(BarSpot::Zip), Hit::More, Hit::Bar(BarSpot::Close), Hit::Bar(BarSpot::Save), Hit::Bar(BarSpot::SaveMore)] {
            assert!(all.contains(&button), "{place}: {button:?}");
        }
    }
    menu::set_value(state().as_mut().unwrap(), "menu_layout", None);
    menu::show(state().as_ref().unwrap());
    overlay::painted((output[0], output[1])).unwrap();
}

/// (Part of the test below: the menu is open.)
fn the_mouse_reaches_the_lines_of_a_list(output: [u32; 2]) {
    use overlay::dmenu::{Hit, hit_at};
    let note = || state().as_ref().unwrap().menu.note.clone();
    let picked = || tools::list_view(state().as_ref().unwrap()).map(|list| list.picked);
    // Where line `n` is: found in the picture, under a heading of its own.
    let line = |n: usize| {
        let pane = overlay::painted((output[0], output[1])).unwrap();
        let points = (0..pane.size[1]).step_by(6).flat_map(|y| (0..pane.size[0]).step_by(40).map(move |x| (x, y)));
        points.map(|(x, y)| (pane.at[0] + x, pane.at[1] + y)).filter_map(hit_at).find(|hit| matches!(hit, Hit::Row { row, .. } if *row == n + 1)).unwrap_or_else(|| panic!("line {n} is nowhere"))
    };
    let click = |n| {
        let hit = line(n);
        look::click(state().as_mut().unwrap(), hit);
    };
    let again = i18n::text("look.import_save.again");
    tools::open_import_of(&["one.zip", "two.zip"]);
    // The first click picks and asks; on another line it asks again.
    click(1);
    assert_eq!((picked(), note().as_deref()), (Some(1), Some(again)));
    click(0);
    assert_eq!((picked(), note().as_deref()), (Some(0), Some(again)));
    // Add-ons the game is not told of are said here, by the name of their row, until it is on.
    let row = extra::start("dlc_owned").unwrap();
    let says = || tools::list_view(state().as_ref().unwrap()).unwrap().about.contains(i18n::text("look.start.dlc_owned.label"));
    assert_eq!(extra::current(state().as_ref().unwrap(), row), 0);
    assert!(says());
    extra::set(state().as_mut().unwrap(), row, 1);
    assert!(!says());
    extra::set(state().as_mut().unwrap(), row, 0);
    // BACK, behind the saves.
    click(2);
    assert_eq!(picked(), None);
    // Without a save the line that says so does nothing.
    tools::open_import_of(&[]);
    click(0);
    assert_eq!(picked(), Some(1));
    click(1);
    assert_eq!(picked(), None);
    // Another tab leaves the list.
    tools::open_import_of(&["one.zip"]);
    look::click(state().as_mut().unwrap(), Hit::Tab(0));
    assert_eq!(picked(), None);
}

/// (Part of the test below: the menu is open.) Paints the full/left/right layouts at `output`,
/// asserts the Indica header/brand/search/Expert/tab/row hit regions stay inside the pane with no
/// overlap (including the narrow-dock second search row), and optionally saves previews.
fn the_header_and_docks_do_not_collide(output: [u32; 2], pictures: Option<&Path>, tag: &str, save: bool) {
    use overlay::dmenu::{Hit, hit_rects};
    let intersects = |a: [u32; 4], b: [u32; 4]| a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3];
    for (layout, name) in [(None, "full"), (Some("left"), "dock-left"), (Some("right"), "dock-right")] {
        menu::set_value(state().as_mut().unwrap(), "menu_layout", layout);
        assert!(look::show(state().as_ref().unwrap()), "{tag} {name}: menu fits {output:?}");
        let pane = overlay::painted((output[0], output[1])).unwrap_or_else(|| panic!("{tag} {name}: menu paints at {output:?}"));
        assert!(pane.at[0] + pane.size[0] <= output[0] && pane.at[1] + pane.size[1] <= output[1], "{tag} {name}: pane stays inside output");
        if save && let Some(to) = pictures {
            png(&to.join(format!("{name}-{tag}.png")), output, &pane);
        }
        let (_, rects) = hit_rects().expect("hit rects kept after paint");
        let rect_of = |want: Hit| rects.iter().find(|(h, _)| *h == want).map(|(_, r)| *r).unwrap_or_else(|| panic!("{tag} {name}: {want:?} missing from hit rects"));
        let search = rect_of(Hit::Search);
        let expert = rect_of(Hit::Expert);
        let pane_rect = [pane.at[0], pane.at[1], pane.at[0] + pane.size[0], pane.at[1] + pane.size[1]];
        for (what, r) in [("search", search), ("expert", expert)] {
            assert!(r[0] >= pane_rect[0] && r[1] >= pane_rect[1] && r[2] <= pane_rect[2] && r[3] <= pane_rect[3], "{tag} {name}: {what} {r:?} clips pane {pane_rect:?}");
        }
        assert!(!intersects(search, expert), "{tag} {name}: search {search:?} overlaps Expert {expert:?}");
        let tabs: Vec<[u32; 4]> = rects.iter().filter(|(h, _)| matches!(h, Hit::Tab(_))).map(|(_, r)| *r).collect();
        let rows: Vec<[u32; 4]> = rects.iter().filter(|(h, _)| matches!(h, Hit::Row { .. })).map(|(_, r)| *r).collect();
        assert!(!tabs.is_empty(), "{tag} {name}: tabs painted");
        assert!(!rows.is_empty(), "{tag} {name}: rows painted");
        for t in &tabs {
            assert!(!intersects(search, *t) && !intersects(expert, *t), "{tag} {name}: header/search overlaps tab {t:?}");
            assert!(t[1] >= search[3], "{tag} {name}: tab {t:?} must sit below the header/search {search:?}");
        }
        for r in &rows {
            assert!(!intersects(search, *r) && !intersects(expert, *r), "{tag} {name}: header/search overlaps row {r:?}");
            assert!(r[1] >= search[3], "{tag} {name}: row {r:?} must sit below the header/search {search:?}");
        }
        if layout.is_some() {
            // Narrow left/right dock: search moves to its own row below leaf/brand and Expert.
            assert!(search[1] >= expert[3], "{tag} {name}: dock search {search:?} must sit below Expert {expert:?}");
        }
        let shortcuts = [Hit::Search, Hit::Expert, Hit::More, Hit::Optimize];
        for i in 0..shortcuts.len() {
            for j in i + 1..shortcuts.len() {
                let (a, b) = (shortcuts[i], shortcuts[j]);
                if let (Some(ra), Some(rb)) = (
                    rects.iter().find(|(h, _)| *h == a).map(|(_, r)| *r),
                    rects.iter().find(|(h, _)| *h == b).map(|(_, r)| *r),
                ) {
                    assert!(!intersects(ra, rb), "{tag} {name}: {a:?} {ra:?} overlaps {b:?} {rb:?}");
                }
            }
        }
        for pair in tabs.windows(2) {
            assert!(!intersects(pair[0], pair[1]), "{tag} {name}: tabs overlap {pair:?}");
        }
        for pair in rows.windows(2) {
            assert!(!intersects(pair[0], pair[1]), "{tag} {name}: rows overlap {pair:?}");
        }
    }
    menu::set_value(state().as_mut().unwrap(), "menu_layout", None);
    menu::show(state().as_ref().unwrap());
    overlay::painted((output[0], output[1])).expect("the full menu repaints after dock checks");
}

/// (The menu and its settings are there once in a program, so all of it is one test.)
#[test]
fn the_menu_opens_changes_what_it_shows_and_closes() {
    // This test drives trainer_choice::set, which updates the global active trainer.
    let _active_guard = crate::optional_mods::TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let folder = std::env::temp_dir().join(format!("hustler-menu-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("menu_style.ini"), "language = en\n").unwrap();
    let file = folder.join("settings.ini");
    crate::settings::load(file.clone());
    load(file.clone());
    let output = [2560, 1440];
    let press = |what| {
        input_with_state(what, 0, &[]);
        input_with_state(0, 0, &[])
    };
    assert!(!input_with_state(0, 0, &[]) && overlay::painted((output[0], output[1])).is_none());
    assert!(press(TOGGLE) && menu_open());

    tools::list_clicks();

    let pictures = std::env::var_os("DARNER_TEST_PICTURES").map(PathBuf::from);
    if let Some(to) = &pictures {
        std::fs::create_dir_all(to).unwrap();
    }
    for page in 0..12 {
        let pane = overlay::painted((output[0], output[1])).expect("the menu can be painted");
        assert!(pane.texels.iter().any(|t| t >> 24 == 255) && pane.at[0] + pane.size[0] <= output[0] && pane.at[1] + pane.size[1] <= output[1]);
        if let Some(to) = &pictures {
            png(&to.join(format!("menu-{page:02}.png")), output, &pane);
        }
        press(NEXT_PAGE);
    }

    // The Indica header/brand/search/Expert/tabs/rows must fit and never collide in the full box or
    // the narrow left/right dock at 1280x720 and 2560x1440 (the narrow dock moves search to row 2).
    the_header_and_docks_do_not_collide(output, pictures.as_deref(), "2560", true);
    the_header_and_docks_do_not_collide([1280, 720], pictures.as_deref(), "1280", true);

    if let Some(to) = &pictures {
        // Tools (More actions) page: INDICA wordmark + TOOLS context, then its About page with the
        // Indica-only brand row and preserved Darner/TrueKeys/credits rows.
        look::click(state().as_mut().unwrap(), overlay::dmenu::Hit::More);
        assert!(look::show(state().as_ref().unwrap()), "Tools page paints");
        menu::show(state().as_ref().unwrap());
        let pane = overlay::painted((output[0], output[1])).expect("Tools page paints at 2560x1440");
        png(&to.join("tools-2560.png"), output, &pane);
        for _ in 0..4 {
            look::act_on(state().as_mut().unwrap(), NEXT_PAGE);
        }
        assert!(look::show(state().as_ref().unwrap()), "Tools About page paints");
        menu::show(state().as_ref().unwrap());
        let about = overlay::painted((output[0], output[1])).expect("Tools About page paints at 2560x1440");
        png(&to.join("about-2560.png"), output, &about);
        look::act_on(state().as_mut().unwrap(), BACK);
        assert!(look::show(state().as_ref().unwrap()), "F1 repaints after Tools previews");
        menu::show(state().as_ref().unwrap());
        overlay::painted((output[0], output[1])).expect("F1 repaints after Tools previews");
    }

    the_logs_zip_is_in_the_simple_footer(output, pictures.as_deref());

    // A key that goes down and up at once counts once, however long nobody looks.
    let mut panels = crate::panels::Panels::default();
    words_of_an_input_method_reach_the_search(&mut panels);
    the_search_leads_to_the_benchmark(&mut panels);
    the_mouse_reaches_the_lines_of_a_list(output);
    let mut key = |vk, down| panels.turn(Some(crate::panels::Event::Key { vk, down }), std::time::Instant::now());
    let page = || look::page_now(state().as_ref().unwrap());
    let before = page();
    key(0x22, true);
    key(0x22, false);
    assert_eq!(page(), before + 1);
    key(0x21, true);
    key(0x21, false);
    assert_eq!(page(), before);

    // What is chosen in it is in the settings, and in their file.
    let option = |key: &str| state().as_ref().unwrap().opts.iter().position(|o| o.def.key == key).unwrap();
    let kept = || std::fs::read_to_string(&file).unwrap();
    let crowd = option("crowd_density");
    menu::change(state().as_mut().unwrap(), crowd, Some(0));
    let word = SETTINGS[crowd].choices[0].text;
    assert!(kept().contains(&format!("crowd_density = {word}")), "{}", kept());
    let row = extra::start("vignette").unwrap();
    let before = extra::current(state().as_ref().unwrap(), row);
    extra::set(state().as_mut().unwrap(), row, 1 - before);
    assert_eq!(extra::current(state().as_ref().unwrap(), row), 1 - before);
    // Alt+Enter is the window's row: the row says what is on the screen, and the file has it for the next start.
    let row = extra::start("display_mode").unwrap();
    for (whole, shown, line) in [(false, 0, "display_mode = windowed"), (true, 1, "display_mode = borderless")] {
        crate::settings::window_covers(whole);
        assert_eq!(extra::current(state().as_ref().unwrap(), row), shown);
        // (A thread of its own writes it.)
        let there = || std::fs::read_to_string(&file).unwrap_or_default().contains(line);
        let waited = |_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            there()
        };
        assert!(there() || (0..500).any(waited), "{}", kept());
    }
    // The pause menu's "Quit game" opens it with closing the game chosen; opened again it is as ever.
    for quits in [true, false] {
        menu::close(state().as_mut().unwrap());
        if quits {
            asks_to_quit();
        }
        menu::open_now(state().as_mut().unwrap());
        assert_eq!(look::quit_is_chosen(state().as_ref().unwrap()), quits);
    }
    // F7 and the game's own prompt switch the view: the row says so when the menu is opened after that.
    let view = option("first_person");
    for (shown, line) in [(Some(1), "first_person = on"), (Some(0), "first_person = off")] {
        menu::close(state().as_mut().unwrap());
        crate::settings::change_first_person();
        menu::open_now(state().as_mut().unwrap());
        assert_eq!(state().as_ref().unwrap().opts[view].wanted, shown);
        let waited = |_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            kept().contains(line)
        };
        assert!(kept().contains(line) || (0..500).any(waited), "{}", kept());
    }
    // Raw reflections are their own opt-in: picking Raw neither turns Ray Reconstruction on nor off.
    let [rr, raw] = ["ray_reconstruction", "rr_raw"].map(|key| extra::start(key).unwrap());
    let both = || [rr, raw].map(|row| extra::current(state().as_ref().unwrap(), row));
    assert_eq!(both(), [0, 0]);
    extra::pick(state().as_mut().unwrap(), raw, 1);
    assert_eq!(both(), [0, 1]);
    assert!(kept().contains("rr_raw = on") && !kept().contains("ray_reconstruction = on"), "{}", kept());
    extra::pick(state().as_mut().unwrap(), rr, 1);
    assert_eq!(both(), [1, 1]);
    extra::pick(state().as_mut().unwrap(), raw, 0);
    assert_eq!(both(), [1, 0]);
    extra::pick(state().as_mut().unwrap(), rr, 0);
    assert_eq!(both(), [0, 0]);
    for (page, row, why) in look::dim_rows(state().as_ref().unwrap()) {
        println!("dim: {page} / {row}: {why}");
    }
    // The words for a changed view: there by themselves, gone at once and at the next start if the player wants none, and there again.
    let words = || [true, false].map(crate::settings::words_for_the_view);
    let notice = extra::start("view_notice").unwrap();
    assert!(base::ready::not_ready(state().as_ref().unwrap(), look::Item::Start(notice)).is_none());
    let menus = || std::fs::read_to_string(folder.join("menu_style.ini")).unwrap();
    for (key, picks) in [("ultrawide", ["enabled", "disabled"]), ("ultrawide_scale", ["80", "120"])] {
        let i = extra::start(key).unwrap();
        assert!(base::ready::start(key));
        for (j, value) in picks.into_iter().enumerate() {
            extra::set(state().as_mut().unwrap(), i, j + 1);
            assert_eq!(menu_value(&file, key).as_deref(), Some(value));
        }
        extra::set(state().as_mut().unwrap(), i, 0);
        assert_eq!(menu_value(&file, key), None);
        assert_eq!(menu_value(&file, "language").as_deref(), Some("en"));
    }
    base::begin::rows(&file);
    assert_eq!(words(), [Some("First person"), Some("Third person")]);
    extra::set(state().as_mut().unwrap(), notice, 1);
    assert!(words() == [None; 2] && menus().contains("view_notice = 0"), "{}", menus());
    crate::settings::say_the_view(true);
    base::begin::rows(&file);
    assert_eq!(words(), [None; 2]);
    extra::set(state().as_mut().unwrap(), notice, 0);
    assert!(words()[0].is_some());
    base::begin::rows(&file);
    assert!(words()[0].is_some());
    // The window that says the picture waits for shaders stays away if the player wants that, now and at the next start.
    let told = extra::start("building_notice").unwrap();
    assert!(base::ready::not_ready(state().as_ref().unwrap(), look::Item::Start(told)).is_none() && crate::panels::building::tells());
    extra::set(state().as_mut().unwrap(), told, 1);
    assert!(!crate::panels::building::tells() && menus().contains("building_notice = 0"), "{}", menus());
    crate::panels::building::tell(true);
    base::begin::rows(&file);
    assert!(!crate::panels::building::tells());
    extra::set(state().as_mut().unwrap(), told, 0);
    base::begin::rows(&file);
    assert!(crate::panels::building::tells());
    // F7 changes the view unless the player wants it left alone, now and at the next start.
    let switch = extra::start("view_key").unwrap();
    assert!(base::ready::not_ready(state().as_ref().unwrap(), look::Item::Start(switch)).is_none() && crate::settings::f7_counts());
    extra::set(state().as_mut().unwrap(), switch, 1);
    assert!(!crate::settings::f7_counts() && menus().contains("view_key = 0"), "{}", menus());
    crate::settings::let_f7(true);
    base::begin::rows(&file);
    assert!(!crate::settings::f7_counts());
    extra::set(state().as_mut().unwrap(), switch, 0);
    base::begin::rows(&file);
    assert!(crate::settings::f7_counts());
    // The language of its texts is chosen in it, and kept.
    let language = option("language");
    let german = SETTINGS[language].choices.iter().position(|c| c.text == "de");
    menu::change(state().as_mut().unwrap(), language, german);
    assert_eq!(i18n::language(), "de");
    assert!(std::fs::read_to_string(folder.join("menu_style.ini")).unwrap().contains("language = de"));
    let english = SETTINGS[language].choices.iter().position(|c| c.text == "en");
    menu::change(state().as_mut().unwrap(), language, english);
    // The trainer's rows are the trainer's.
    let trainer = crate::trainer::action_index("invincible_vehicle").unwrap();
    assert!(base::ready::not_ready(state().as_ref().unwrap(), look::Item::Trainer(trainer)).is_none());
    trainer::set(&file, trainer, true);
    assert!(crate::trainer::is_on(trainer));
    trainer::set(&file, trainer, false);

    // The sentinel Trainer-choice row hides stock Native by default: fresh/default offers
    // Kerosene / Off (no Native fallback), preference persisted in this isolated temp
    // menu_style.ini, labels/tags/notes rendered through the real input action path, and the
    // selected active trainer applied (Off for default/unavailable Kerosene and Off; no plugin/loader call).
    let probe = || look::trainer_choice_ui_probe(state().as_mut().unwrap());
    let first = probe();
    if let Some(to) = &pictures {
        // Trainer page previews: full 2560x1440 and narrow left dock 1280x720 (Trainer choice row selected).
        assert!(look::show(state().as_ref().unwrap()), "Trainer page paints");
        menu::show(state().as_ref().unwrap());
        let pane = overlay::painted((output[0], output[1])).expect("Trainer page paints at 2560x1440");
        png(&to.join("trainer-2560.png"), output, &pane);
        menu::set_value(state().as_mut().unwrap(), "menu_layout", Some("left"));
        assert!(look::show(state().as_ref().unwrap()), "Trainer page dock paints");
        menu::show(state().as_ref().unwrap());
        let docked = overlay::painted((1280, 720)).expect("Trainer page paints in left dock at 1280x720");
        png(&to.join("trainer-dock-left-1280.png"), [1280, 720], &docked);
        menu::set_value(state().as_mut().unwrap(), "menu_layout", None);
        menu::show(state().as_ref().unwrap());
        overlay::painted((output[0], output[1])).expect("menu repaints after Trainer previews");
    }
    assert_eq!((first.values, first.value.as_str()), ((2, 0), i18n::text("trainer.choice.kerosene")));
    assert!(!first.native_options_visible, "stock Native trainer cards are hidden for fresh/default Trainer tab");
    assert_eq!(first.label, i18n::text("trainer.choice.label"));
    assert_eq!(first.choices, ["trainer.choice.kerosene", "trainer.choice.off"].map(i18n::text).map(str::to_owned));
    for (index, (pref, value_key, tag_key, note_key)) in [
        ("kerosene", "trainer.choice.kerosene", "trainer.choice.tag.kerosene", "trainer.choice.note.kerosene"),
        ("off", "trainer.choice.off", "trainer.choice.tag.off", "trainer.choice.note.off"),
    ]
    .into_iter()
    .enumerate()
    {
        if index == 0 {
            look::act_on(state().as_mut().unwrap(), RESET);
        } else {
            look::act_on(state().as_mut().unwrap(), RIGHT);
        }
        assert_eq!(state().as_ref().unwrap().menu.note.as_deref(), Some(i18n::text(note_key)));
        assert_eq!(menu_value(&file, "trainer_choice").as_deref(), Some(pref));
        assert!(menus().contains(&format!("trainer_choice = {pref}")));
        let shown = probe();
        assert_eq!(shown.values, (2, index));
        assert_eq!(shown.label, i18n::text("trainer.choice.label"));
        assert_eq!(shown.value, i18n::text(value_key));
        assert_eq!(shown.choices, ["trainer.choice.kerosene", "trainer.choice.off"].map(i18n::text).map(str::to_owned));
        assert!(shown.tags.iter().any(|tag| tag.eq_ignore_ascii_case(i18n::text(tag_key))), "tag {tag_key}: {:?}", shown.tags);
        assert!(shown.help_title.eq_ignore_ascii_case(i18n::text("trainer.choice.label")));
        assert!(shown.help_text.starts_with(i18n::text("trainer.choice.about")), "about text was not shown: {:?}", shown.help_text);
        assert!(shown.help_text.contains("worldsmith by worldsmithh"), "trainer credit stays below the Trainer help: {:?}", shown.help_text);
        for key in ["trainer.choice.note.restart", "trainer.choice.conflict.f4", "trainer.choice.conflict.ws", "trainer.choice.conflict.hotkeys", "trainer.choice.conflict.truekeys"] {
            assert!(shown.notes.iter().any(|note| note == i18n::text(key)), "missing note {key}: {:?}", shown.notes);
        }
        assert!(shown.notes.iter().any(|note| note == i18n::text(note_key)));
        // Truthful active backend: public builds have unavailable Kerosene and Off both Off
        // (no stock Native fallback); private preview builds verify pinned Kerosene for Kerosene/Off.
        #[cfg(indica_private_preview)]
        let (want_active, want_available) = if pref == "kerosene" {
            (trainer_choice::TrainerChoice::Kerosene, true)
        } else {
            (trainer_choice::TrainerChoice::Off, true)
        };
        #[cfg(not(indica_private_preview))]
        let (want_active, want_available) = (trainer_choice::TrainerChoice::Off, false);
        assert_eq!(trainer_choice::status(Some(pref)).active, want_active);
        assert_eq!(trainer_choice::status(Some(pref)).kerosene_available, want_available);
        // The menu boundary never loads a plugin: verified Kerosene selected here activates
        // on restart, so the active trainer stays Off until then (same as Off choice).
        assert_eq!(
            crate::optional_mods::active_trainer(),
            crate::optional_mods::ActiveTrainer::Off,
            "menu selection must not load/activate Kerosene before restart; Off stays Off"
        );
    }
    // The input path wraps with RIGHT, steps back with LEFT and resets to the default preference with RESET.
    look::act_on(state().as_mut().unwrap(), RIGHT);
    assert_eq!(menu_value(&file, "trainer_choice").as_deref(), Some("kerosene"));
    let wrapped = probe();
    assert_eq!((wrapped.values, wrapped.value.as_str()), ((2, 0), i18n::text("trainer.choice.kerosene")));
    look::act_on(state().as_mut().unwrap(), LEFT);
    assert_eq!(menu_value(&file, "trainer_choice").as_deref(), Some("off"));
    let stepped_back = probe();
    assert_eq!((stepped_back.values, stepped_back.value.as_str()), ((2, 1), i18n::text("trainer.choice.off")));
    look::act_on(state().as_mut().unwrap(), RESET);
    assert_eq!(menu_value(&file, "trainer_choice").as_deref(), Some("kerosene"));

    // Legacy explicit Native in menu_style is never silently overwritten: it remains active
    // and its own current value is shown alongside Kerosene/Off so it can be changed.
    trainer_choice::set(state().as_mut().unwrap(), trainer_choice::TrainerChoice::Native);
    assert_eq!(menu_value(&file, "trainer_choice").as_deref(), Some("native"));
    assert_eq!(crate::optional_mods::active_trainer(), crate::optional_mods::ActiveTrainer::Native);
    let legacy = probe();
    assert_eq!((legacy.values, legacy.value.as_str()), ((3, 1), i18n::text("trainer.choice.native")));
    assert!(legacy.native_options_visible, "legacy explicit Native keeps its stock trainer rows visible");
    assert_eq!(legacy.choices, ["trainer.choice.kerosene", "trainer.choice.native", "trainer.choice.off"].map(i18n::text).map(str::to_owned));
    if let Some(to) = &pictures {
        // Legacy explicit Native keeps its stock cards visible plus the three-value choice row.
        // Direct test set bypassed the UI note; clear any earlier Kerosene note for the preview.
        state().as_mut().unwrap().menu.note = None;
        assert!(look::show(state().as_ref().unwrap()), "Trainer legacy Native page paints");
        menu::show(state().as_ref().unwrap());
        let pane = overlay::painted((output[0], output[1])).expect("Trainer legacy Native page paints at 2560x1440");
        png(&to.join("trainer-legacy-native-2560.png"), output, &pane);
    }
    look::act_on(state().as_mut().unwrap(), RIGHT);
    assert_eq!(menu_value(&file, "trainer_choice").as_deref(), Some("off"));
    assert_eq!(crate::optional_mods::active_trainer(), crate::optional_mods::ActiveTrainer::Off);
    look::act_on(state().as_mut().unwrap(), RESET);
    assert_eq!(menu_value(&file, "trainer_choice").as_deref(), Some("kerosene"));

    assert!(!press(TOGGLE) && !menu_open() && overlay::painted((output[0], output[1])).is_none());
    // (That the menu is closed is known to the window too.)
    key(0x21, false);
    assert!(!crate::panels::open());
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Waits (bounded) for a condition on the test fake presence transport's log.
fn wait_presence_log(
    log: &std::sync::Mutex<crate::presence::test_support::FakeLog>,
    mut done: impl FnMut(&crate::presence::test_support::FakeLog) -> bool,
) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        if done(&log.lock().unwrap_or_else(|e| e.into_inner())) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Restores the two presence environment overrides and stops/cleans the process-wide fake
/// presence controller/session even if an assertion panics.
struct PresenceTestGuard {
    opt_in: Option<std::ffi::OsString>,
    app_id: Option<std::ffi::OsString>,
}

impl PresenceTestGuard {
    fn isolate() -> Self {
        let opt_in = std::env::var_os("INDICA_DISCORD_PRESENCE");
        let app_id = std::env::var_os("INDICA_DISCORD_APP_ID");
        // SAFETY: this test holds MENU_STATE_LOCK and restores both variables in Drop; no
        // other test mutates these presence variables.
        unsafe {
            std::env::remove_var("INDICA_DISCORD_PRESENCE");
            std::env::remove_var("INDICA_DISCORD_APP_ID");
        }
        crate::presence::test_support::cleanup();
        Self { opt_in, app_id }
    }
}

impl Drop for PresenceTestGuard {
    fn drop(&mut self) {
        crate::presence::test_support::cleanup();
        // SAFETY: restores the values saved under MENU_STATE_LOCK.
        unsafe {
            match self.opt_in.take() {
                Some(value) => std::env::set_var("INDICA_DISCORD_PRESENCE", value),
                None => std::env::remove_var("INDICA_DISCORD_PRESENCE"),
            }
            match self.app_id.take() {
                Some(value) => std::env::set_var("INDICA_DISCORD_APP_ID", value),
                None => std::env::remove_var("INDICA_DISCORD_APP_ID"),
            }
        }
    }
}

#[test]
fn presence_ui_row_persists_toggles_builtin_custom_and_re_enables_with_fake() {
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _presence_guard = PresenceTestGuard::isolate();
    let folder = std::env::temp_dir().join(format!("indica-presence-ui-menu-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    // Absent key exercises the compiled build default: On for public and personal RC1 builds.
    std::fs::write(folder.join("menu_style.ini"), "language = en\n").unwrap();
    let file = folder.join("settings.ini");
    crate::settings::load(file.clone());
    load(file.clone());
    let menu_file = folder.join("menu_style.ini");
    let kept = || std::fs::read_to_string(&menu_file).unwrap_or_default();
    let fake = crate::presence::test_support::install_fake();
    let pictures = std::env::var_os("DARNER_TEST_PRESENCE_PICTURES").map(PathBuf::from);
    if let Some(to) = &pictures {
        std::fs::create_dir_all(to).unwrap();
    }
    let output = [2560u32, 1440];
    let press = |what| {
        input_with_state(what, 0, &[]);
        input_with_state(0, 0, &[])
    };
    let paint = |w: u32, h: u32| {
        assert!(look::show(state().as_ref().unwrap()), "Presence page paints at {w}x{h}");
        menu::show(state().as_ref().unwrap());
        overlay::painted((w, h)).expect("Presence page painted")
    };
    let save_preview = |name: &str, w: u32, h: u32, dock: bool| {
        let Some(to) = &pictures else { return };
        if dock {
            menu::set_value(state().as_mut().unwrap(), "menu_layout", Some("left"));
        }
        let pane = paint(w, h);
        png(&to.join(name), [w, h], &pane);
        if dock {
            menu::set_value(state().as_mut().unwrap(), "menu_layout", None);
        }
        // Repaint the full layout so later captures/hit checks use it.
        let _ = paint(output[0], output[1]);
    };
    let localized = |key: &str| i18n::text(key).to_owned();
    let probe = || look::presence_ui_probe(state().as_mut().unwrap());
    let snapshot = || look::presence_ui_snapshot(state().as_ref().unwrap());

    assert!(overlay::painted((output[0], output[1])).is_none());
    assert!(press(TOGGLE) && menu_open());

    // Default is On; the row is on the simple Advanced page (Tools sections merged), with
    // the localized label/about/status, shows the configured note, and writes no key.
    let first = probe();
    assert!(first.selected, "Discord Rich Presence row is present and selected");
    assert_eq!(first.row, 0, "presence row is the first row of the Integrations section");
    assert!(first.tab >= 1, "presence row sits on its real Advanced/Tools page");
    assert_eq!(first.values, (2, 1));
    assert_eq!(first.label, localized("look.presence.label"));
    assert_eq!(first.value, localized("menu.choice.on"));
    assert_eq!(first.choices, [localized("menu.choice.off"), localized("menu.choice.on")]);
    assert!(first.help_title.eq_ignore_ascii_case(&localized("look.presence.label")), "{:?}", first.help_title);
    assert!(first.help_text.contains(&localized("look.presence.about")), "{:?}", first.help_text);
    assert!(first.notes.iter().any(|note| note == &localized("look.presence.note.configured")), "{:?}", first.notes);
    assert!(!kept().contains("discord_presence ="), "default On writes no opt-in key: {}", kept());
    assert_eq!(fake.lock().unwrap().connects, 0, "default row display alone does not create a transport");
    save_preview("presence-default-on-2560.png", output[0], output[1], false);
    save_preview("presence-default-on-dock-1280.png", 1280, 720, true);

    // Navigation through the real input action path: Down leaves the row, Up returns to it.
    look::act_on(state().as_mut().unwrap(), DOWN);
    assert!(!snapshot().selected, "Down moves off the presence row");
    look::act_on(state().as_mut().unwrap(), UP);
    assert!(snapshot().selected, "Up returns to the presence row");

    // Enter from default On persists explicit Off, shows Off, and sends nothing (no session yet).
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    let off = probe();
    assert_eq!(off.values, (2, 0));
    assert_eq!(off.value, localized("menu.choice.off"));
    assert!(kept().contains("discord_presence = off"), "{}", kept());
    assert_eq!(state().as_ref().unwrap().menu.note.as_deref(), Some(localized("look.presence.note.off").as_str()));
    assert!(off.notes.iter().any(|note| note == &localized("look.presence.note.off")), "{:?}", off.notes);
    assert_eq!(fake.lock().unwrap().connects, 0, "explicit Off creates no transport/worker");
    save_preview("presence-off-2560.png", output[0], output[1], false);
    save_preview("presence-off-dock-1280.png", 1280, 720, true);

    // Enter toggles On: with no custom app ID, the built-in Discord app ID is used. It persists
    // on, starts the real process-wide controller through the fake transport, and sends only the
    // minimal In game + elapsed-time activity.
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    let builtin = probe();
    assert_eq!(builtin.values, (2, 1));
    assert_eq!(builtin.value, localized("menu.choice.on"));
    assert!(kept().contains("discord_presence = on"), "{}", kept());
    assert_eq!(state().as_ref().unwrap().menu.note.as_deref(), Some(localized("look.presence.note.started").as_str()));
    assert!(builtin.notes.iter().any(|note| note == &localized("look.presence.note.configured")), "{:?}", builtin.notes);
    assert!(wait_presence_log(&fake, |log| log.activities.len() == 1), "fake transport received built-in-ID activity");
    {
        let log = fake.lock().unwrap();
        assert_eq!(log.connects, 1);
        assert_eq!(log.connect_ids, vec![crate::presence::BUILT_IN_DISCORD_APP_ID.to_owned()], "built-in Discord app ID handshake");
        assert!(log.activities[0].contains("\"details\":\"In game\"") && log.activities[0].contains("\"timestamps\":{\"start\":"));
        assert!(!log.activities[0].contains("assets") && !log.activities[0].contains("state") && !log.activities[0].contains("buttons"));
    }
    save_preview("presence-on-builtin-2560.png", output[0], output[1], false);
    save_preview("presence-on-builtin-dock-1280.png", 1280, 720, true);

    // Enter again turns it Off, persists off, clears once, and sends nothing more.
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    let off = probe();
    assert_eq!(off.values, (2, 0));
    assert_eq!(off.value, localized("menu.choice.off"));
    assert!(kept().contains("discord_presence = off"), "{}", kept());
    assert_eq!(state().as_ref().unwrap().menu.note.as_deref(), Some(localized("look.presence.note.off").as_str()));
    assert!(wait_presence_log(&fake, |log| log.clears == 1), "Off stops/clears once");
    assert_eq!(fake.lock().unwrap().activities.len(), 1, "stopped session sends nothing more");

    // Right/Left also toggle the two-state row and persist the same key. Right re-enables a
    // fresh worker/transport after the stop (controller reset); Left turns it off again.
    look::act_on(state().as_mut().unwrap(), RIGHT);
    assert!(kept().contains("discord_presence = on"), "{}", kept());
    assert_eq!(probe().values, (2, 1));
    assert!(wait_presence_log(&fake, |log| log.activities.len() == 2), "right re-enables after stop");
    {
        let log = fake.lock().unwrap();
        assert_eq!(log.connects, 2);
        assert_eq!(log.connect_ids, vec![crate::presence::BUILT_IN_DISCORD_APP_ID.to_owned(); 2]);
        assert_eq!(log.clears, 1);
    }
    look::act_on(state().as_mut().unwrap(), LEFT);
    assert!(kept().contains("discord_presence = off"), "{}", kept());
    assert_eq!(probe().values, (2, 0));
    assert!(wait_presence_log(&fake, |log| log.clears == 2), "left turns it off and clears once");
    assert_eq!(fake.lock().unwrap().activities.len(), 2);

    // Invalid custom override: On is persisted but stays dormant with the invalid-ID note;
    // no fallback to the built-in ID and no new transport/worker.
    menu::set_value(state().as_mut().unwrap(), "discord_app_id", Some("bad"));
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    let invalid = probe();
    assert_eq!(invalid.values, (2, 1));
    assert!(kept().contains("discord_presence = on") && kept().contains("discord_app_id = bad"), "{}", kept());
    assert_eq!(state().as_ref().unwrap().menu.note.as_deref(), Some(localized("look.presence.note.invalid_id").as_str()));
    assert!(invalid.notes.iter().any(|note| note == &localized("look.presence.note.invalid_id")), "{:?}", invalid.notes);
    {
        let log = fake.lock().unwrap();
        assert_eq!((log.connects, log.activities.len(), log.clears), (2, 2, 2), "invalid custom ID stays dormant: no fallback/transport");
    }
    save_preview("presence-on-invalid-custom-2560.png", output[0], output[1], false);
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    assert!(kept().contains("discord_presence = off"), "{}", kept());
    assert_eq!(fake.lock().unwrap().clears, 2, "no active session to clear for invalid override");

    // Valid custom 17-20 digit override: On starts a fresh worker using the custom app ID
    // (not the built-in ID); Off clears once.
    let custom_id = "1585909274608013455";
    menu::set_value(state().as_mut().unwrap(), "discord_app_id", Some(custom_id));
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    let configured = probe();
    assert_eq!(configured.values, (2, 1));
    assert_eq!(state().as_ref().unwrap().menu.note.as_deref(), Some(localized("look.presence.note.started").as_str()));
    assert!(configured.notes.iter().any(|note| note == &localized("look.presence.note.configured")), "{:?}", configured.notes);
    assert!(kept().contains("discord_presence = on"), "{}", kept());
    assert!(wait_presence_log(&fake, |log| log.activities.len() == 3), "fake transport received custom-ID activity");
    {
        let log = fake.lock().unwrap();
        assert_eq!(log.connects, 3);
        assert_eq!(log.connect_ids.last().map(String::as_str), Some(custom_id), "valid custom override wins over built-in");
        assert!(log.activities[2].contains("\"details\":\"In game\"") && log.activities[2].contains("\"timestamps\":{\"start\":"));
        assert!(!log.activities[2].contains("assets") && !log.activities[2].contains("state"));
        assert_eq!(log.clears, 2);
    }
    save_preview("presence-on-custom-2560.png", output[0], output[1], false);
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    assert!(kept().contains("discord_presence = off"), "{}", kept());
    assert_eq!(state().as_ref().unwrap().menu.note.as_deref(), Some(localized("look.presence.note.off").as_str()));
    assert!(wait_presence_log(&fake, |log| log.clears == 3), "custom session clears once");
    assert_eq!(fake.lock().unwrap().activities.len(), 3);
    assert!(!press(TOGGLE) && !menu_open());
    drop(_presence_guard);
    drop(_menu_guard);
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn presence_locales_are_complete_and_keep_save_keys() {
    const TAGS: [&str; 12] = ["cs", "de", "en", "es", "fr", "it", "pl", "pt-BR", "ru", "tr", "zh-CN", "zh-TW"];
    const PRESENCE_KEYS: [&str; 11] = [
        "look.presence.about",
        "look.presence.label",
        "look.presence.note.busy",
        "look.presence.note.configured",
        "look.presence.note.disabled",
        "look.presence.note.failed",
        "look.presence.note.invalid_id",
        "look.presence.note.missing_id",
        "look.presence.note.off",
        "look.presence.note.started",
        "look.section.presence",
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../locales");
    for tag in TAGS {
        let text = std::fs::read_to_string(root.join(format!("{tag}.json"))).unwrap_or_else(|e| panic!("{tag}: {e}"));
        let mut found = std::collections::BTreeMap::new();
        let mut save_count = 0usize;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("\"save.") && trimmed.contains("\": ") {
                save_count += 1;
            }
            for key in PRESENCE_KEYS {
                let needle = format!("\"{key}\": ");
                if let Some(rest) = trimmed.strip_prefix(&needle) {
                    let rest = rest.strip_suffix(',').unwrap_or(rest);
                    let value = rest.strip_prefix('"').and_then(|v| v.strip_suffix('"')).expect("quoted locale value");
                    assert!(found.insert(key, value.to_owned()).is_none(), "{tag}: duplicate {key}");
                }
            }
        }
        assert_eq!(save_count, 107, "{tag}: existing save keys must be preserved");
        for key in PRESENCE_KEYS {
            let value = found.get(key).unwrap_or_else(|| panic!("{tag}: missing {key}"));
            assert!(!value.is_empty(), "{tag}: empty {key}");
            assert!(!value.contains('?') && !value.contains('\u{FFFD}'), "{tag}: corrupted {key}: {value}");
            let lower = value.to_lowercase();
            assert!(!lower.contains("darner"), "{tag}: Darner branded {key}: {value}");
        }
        let about = found["look.presence.about"].to_lowercase();
        for phrase in ["discord_app_id", "indica_discord_app_id", "in game", "discord_presence = off", "indica_discord_presence=off"] {
            assert!(about.contains(phrase), "{tag}: about missing {phrase:?}: {}", found["look.presence.about"]);
        }
        assert!(found["look.presence.note.configured"].to_lowercase().contains("discord"), "{tag}: configured note must mention Discord");
        let missing = found["look.presence.note.missing_id"].to_lowercase();
        for phrase in ["discord_app_id", "indica_discord_app_id"] {
            assert!(missing.contains(phrase), "{tag}: missing-ID note lost {phrase:?}");
        }
        assert!(found["look.presence.note.invalid_id"].contains("17-20"), "{tag}: invalid-ID note lost digit count");
        if tag == "en" {
            let about = &found["look.presence.about"];
            for phrase in [
                "Optional local Discord Rich Presence, On by default",
                "built-in Discord app ID by default",
                "discord_presence = off or INDICA_DISCORD_PRESENCE=off",
                "Only In game and elapsed time are sent",
                "no character, account, state or other private data",
                "with no helper process",
                "Discord may display the associated game title externally",
                "Live Discord compatibility has not been verified.",
                "clears when turned off or when the game exits",
            ] {
                assert!(about.contains(phrase), "English about missing {phrase:?}: {about}");
            }
        } else {
            assert!(found["look.presence.about"].chars().any(|c| !c.is_ascii()), "{tag}: about must be translated");
        }
    }
}

#[test]
fn achievement_identities_are_preserved_in_all_locales() {
    const EXPECTED: [(&str, &str, &str); 12] = [
        ("cs", "Vice City, zlato!", "Král Leonidy"),
        ("de", "Vice City, Baby!", "König von Leonida"),
        ("en", "Vice City, baby!", "King of Leonida"),
        ("es", "¡Vice City, nena!", "Rey de Leonida"),
        ("fr", "Vice City, bébé !", "Roi de Leonida"),
        ("it", "Vice City, baby!", "Re di Leonida"),
        ("pl", "Vice City, bejbi!", "Król Leonidy"),
        ("pt-BR", "Vice City, meu bem!", "Rei de Leonida"),
        ("ru", "Вайс-Сити, детка!", "Король Леониды"),
        ("tr", "Vice City, bebeğim!", "Leonida Kralı"),
        ("zh-CN", "罪恶都市，宝贝！", "莱奥尼达之王"),
        ("zh-TW", "罪惡都市，寶貝！", "里歐尼達之王"),
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../locales");
    for (tag, fourth, trophy) in EXPECTED {
        let text = std::fs::read_to_string(root.join(format!("{tag}.json"))).unwrap_or_else(|e| panic!("{tag}: {e}"));
        for (key, want) in [("achievements.04.name", fourth), ("achievements.hub.trophy_name", trophy)] {
            let needle = format!("\"{key}\": \"{want}\"");
            assert!(text.contains(&needle), "{tag}: {key} identity changed; expected {want:?}");
        }
    }
    let awards = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/panels/awards.rs")).unwrap();
    assert!(awards.contains("name: \"King of Leonida\".into()"), "completion trophy fallback identity must be preserved");
}

#[test]
fn a_small_card_starts_as_the_smaller_console_unless_the_player_chose() {
    let of = |kept: Option<&str>, mib: u64| console_of(kept.map(str::to_owned), mib << 20);
    // (8 GB as Windows says it, a little less, and 6.)
    for small in [8192, 7957, 6144] {
        assert_eq!(of(None, small).as_deref(), Some("series-s"));
        assert_eq!(of(Some("series-x"), small).as_deref(), Some("series-x"));
    }
    assert_eq!(of(None, 10240), None);
    assert_eq!(of(None, 0), None);
    assert_eq!(of(Some("series-s"), 24576).as_deref(), Some("series-s"));
}

#[test]
fn save_management_ui_actions_previews_and_existing_tools_remain() {
    use crate::player::profiles;
    use crate::player::save_pending::{self, PendingRead};
    use crate::player::save_recovery::{self, BackupKind};
    let _menu_guard = MENU_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let folder = std::env::temp_dir().join(format!("indica-save-ui-menu-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("menu_style.ini"), "language = en\n").unwrap();
    let file = folder.join("settings.ini");
    crate::settings::load(file.clone());
    load(file.clone());

    let data = save_ui::fixture::temp_root("ui-main");
    save_ui::fixture::seed_saves(&data, "v1");
    let second = profiles::add(&data).unwrap().unwrap();
    let p2_folder = profiles::folder(&data, &second.id);
    save_ui::fixture::seed_saves(&p2_folder, "p2");
    let pre_import = save_ui::fixture::make_backup(&data, BackupKind::PreImport);
    std::thread::sleep(std::time::Duration::from_millis(6));
    let pre_restore = save_ui::fixture::make_backup(&data, BackupKind::PreRestore);
    std::thread::sleep(std::time::Duration::from_millis(6));
    let auto = save_ui::fixture::make_backup(&data, BackupKind::Auto);
    std::thread::sleep(std::time::Duration::from_millis(6));
    let manual = save_ui::fixture::make_backup(&data, BackupKind::Manual);
    let manual = save_recovery::pin_backup(&data.join("save-backups"), &manual.id).unwrap();
    std::fs::write(data.join("saves").join("save-slot-1.dat"), b"live-changed").unwrap();
    let settings = data.join("saves").join("SettingsProfileSettings0");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(settings.join("settings.dat"), b"settings-live").unwrap();
    let store = data.join("save-backups");
    let _data_guard = save_ui::use_test_data(&data);
    assert_eq!(save_ui::shared_data().as_deref(), Some(data.as_path()));

    let pictures = std::env::var_os("DARNER_TEST_SAVE_PICTURES").map(PathBuf::from);
    if let Some(to) = &pictures {
        std::fs::create_dir_all(to).unwrap();
    }
    let press = |what| {
        input_with_state(what, 0, &[]);
        input_with_state(0, 0, &[])
    };
    let paint = |w: u32, h: u32| {
        assert!(look::show(state().as_ref().unwrap()), "Saves page paints at {w}x{h}");
        menu::show(state().as_ref().unwrap());
        overlay::painted((w, h)).expect("Saves page painted")
    };
    let down = |n: usize| {
        for _ in 0..n {
            look::act_on(state().as_mut().unwrap(), DOWN);
        }
    };
    let up = |n: usize| {
        for _ in 0..n {
            look::act_on(state().as_mut().unwrap(), UP);
        }
    };
    let home_then_saves = || {
        look::act_on(state().as_mut().unwrap(), BACK);
        assert!(look::studio::on_home(state().as_ref().unwrap()));
        for _ in 0..8 {
            look::act_on(state().as_mut().unwrap(), DOWN);
        }
        look::act_on(state().as_mut().unwrap(), CONFIRM);
    };

    assert!(overlay::painted((2560, 1440)).is_none());
    assert!(press(TOGGLE) && menu_open());
    look::click(state().as_mut().unwrap(), overlay::dmenu::Hit::More);
    let home = paint(2560, 1440);
    assert!(look::studio::on_home(state().as_ref().unwrap()) && final_home_has_save_row(&home));

    // Open Save management from the Tools home row with the keyboard.
    down(8);
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    let rows = look::studio::saves_rows(state().as_ref().unwrap()).expect("Save management page opens");
    assert_eq!(rows.len(), 10);
    assert_eq!(rows[0].0, "Profile");
    assert!(rows[0].1.contains("Player 1") && rows[0].1.contains("(main)"), "{:?}", rows[0]);
    assert_eq!(rows[1].1, "Inactive");
    for (offset, info) in [&manual, &auto, &pre_restore, &pre_import].iter().enumerate() {
        let (label, value) = &rows[4 + offset];
        assert!(value.contains(&info.id), "{label} {value} missing {}", info.id);
        assert!(value.contains("files") && value.contains("UTC"), "{label} {value}");
    }
    assert_eq!(rows[4].0, "Manual backup");
    assert!(rows[4].1.contains("Pinned"));
    assert_eq!(rows[5].0, "Automatic backup");
    assert_eq!(rows[6].0, "Pre-restore backup");
    assert_eq!(rows[7].0, "Pre-import backup");

    // Full 2560x1440 list preview, with the newest backup selected (detail pane).
    down(4);
    let list_help = look::studio::saves_help(state().as_ref().unwrap()).unwrap();
    assert!(list_help.split_whitespace().collect::<String>().contains(&manual.id));
    assert!(list_help.contains("Pinned") && list_help.contains("8.5 KiB"));
    let full = paint(2560, 1440);
    assert!(full.texels.iter().any(|t| t >> 24 == 255) && full.at[0] + full.size[0] <= 2560 && full.at[1] + full.size[1] <= 1440);
    if let Some(to) = &pictures {
        png(&to.join("save-management-2560.png"), [2560, 1440], &full);
        png(&to.join("f10-backup-list-plain-1440p.png"), [2560, 1440], &full);
    }

    // Narrow left dock 1280x720 preview: select Pre-restore (row 6) so the scrolled dock shows
    // the backup variants; then return to the newest Manual backup for the confirm preview.
    down(2);
    menu::set_value(state().as_mut().unwrap(), "menu_layout", Some("left"));
    let docked = paint(1280, 720);
    assert!(docked.at[0] + docked.size[0] <= 1280 && docked.at[1] + docked.size[1] <= 720);
    if let Some(to) = &pictures {
        png(&to.join("save-management-dock-1280.png"), [1280, 720], &docked);
        png(&to.join("f10-backup-list-plain-720p.png"), [1280, 720], &docked);
    }
    menu::set_value(state().as_mut().unwrap(), "menu_layout", None);
    up(2);
    paint(2560, 1440);

    // First Enter only arms: explicit replace/pre-restore explanation, no disk change yet.
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    assert_eq!(look::studio::saves_armed(state().as_ref().unwrap()), Some(4));
    assert_eq!(
        state().as_ref().unwrap().menu.note.as_deref(),
        Some("Press Enter/A again to restore, or Esc/B to cancel")
    );
    let confirm_help = look::studio::saves_help(state().as_ref().unwrap()).unwrap();
    assert!(confirm_help.contains("Confirm restore of Manual backup"), "{confirm_help}");
    assert!(confirm_help.contains("Restoring replaces the current saves and storage for profile Player 1"), "{confirm_help}");
    assert!(confirm_help.contains("Other profiles and settings are not changed"), "{confirm_help}");
    assert!(confirm_help.contains("A pre-restore backup of current save data is created automatically first"), "{confirm_help}");
    assert!(confirm_help.contains("Press Enter/A again to restore, or Esc/B to cancel"), "{confirm_help}");
    assert_eq!(save_recovery::backups(&store).unwrap().len(), 4, "arming must not write");
    assert_eq!(std::fs::read(data.join("saves").join("save-slot-1.dat")).unwrap(), b"live-changed");
    let confirm = paint(2560, 1440);
    if let Some(to) = &pictures {
        png(&to.join("save-management-confirm-2560.png"), [2560, 1440], &confirm);
    }

    // Back cancels the armed restore, returns to Home, and changes nothing.
    look::act_on(state().as_mut().unwrap(), BACK);
    assert!(look::studio::on_home(state().as_ref().unwrap()));
    assert_eq!(look::studio::saves_armed(state().as_ref().unwrap()), None);
    assert_eq!(save_recovery::backups(&store).unwrap().len(), 4);
    assert_eq!(std::fs::read(data.join("saves").join("save-slot-1.dat")).unwrap(), b"live-changed");

    // Re-enter (re-read on open), then create a manual backup on explicit action only.
    for _ in 0..8 {
        look::act_on(state().as_mut().unwrap(), DOWN);
    }
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    assert_eq!(look::studio::saves_rows(state().as_ref().unwrap()).unwrap().len(), 10);
    assert_eq!(save_recovery::backups(&store).unwrap().len(), 4, "re-entering must not write");
    down(3);
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    let after_manual = save_recovery::backups(&store).unwrap();
    assert_eq!(after_manual.len(), 5);
    assert_eq!(after_manual[0].kind, BackupKind::Manual);
    let manual_note = state().as_ref().unwrap().menu.note.clone().unwrap();
    assert!(manual_note.starts_with("Manual backup created:"), "{manual_note}");
    assert!(manual_note.contains(&after_manual[0].id), "{manual_note}");
    assert!(after_manual[0].created_unix_ns > manual.created_unix_ns);
    assert_eq!(save_recovery::backups(&store).unwrap().iter().filter(|b| b.kind == BackupKind::Manual).count(), 2);

    // Restore through the real two-step confirmation: pre-restore backup is made first and reported.
    home_then_saves();
    let rows = look::studio::saves_rows(state().as_ref().unwrap()).unwrap();
    assert_eq!(rows.len(), 11);
    let auto_row = rows.iter().position(|(_, value)| value.contains(&auto.id)).expect("auto backup row");
    down(auto_row);
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    assert_eq!(look::studio::saves_armed(state().as_ref().unwrap()), Some(auto_row));
    assert_eq!(save_recovery::backups(&store).unwrap().len(), 5, "arming must not restore");
    assert_eq!(std::fs::read(data.join("saves").join("save-slot-1.dat")).unwrap(), b"live-changed");
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    let restored_note = state().as_ref().unwrap().menu.note.clone().unwrap();
    assert!(restored_note.starts_with("Restore complete:"), "{restored_note}");
    assert!(restored_note.contains(&auto.id), "{restored_note}");
    assert!(restored_note.contains("Pre-restore backup created first:"), "{restored_note}");
    let after_restore = save_recovery::backups(&store).unwrap();
    assert_eq!(after_restore.len(), 6);
    let newest_pre = after_restore
        .iter()
        .filter(|info| info.kind == BackupKind::PreRestore)
        .max_by_key(|info| info.created_unix_ns)
        .expect("new pre-restore backup");
    assert!(restored_note.contains(&newest_pre.id), "{restored_note} missing {}", newest_pre.id);
    assert!(restored_note.contains("files") && restored_note.contains("KiB") && restored_note.contains("UTC"));
    let original_slot: Vec<u8> = {
        let pattern = b"v1|";
        (0..1024).map(|i| pattern[i % pattern.len()]).collect()
    };
    assert_eq!(std::fs::read(data.join("saves").join("save-slot-1.dat")).unwrap(), original_slot);
    assert_eq!(
        std::fs::read(data.join("saves").join("SettingsProfileSettings0").join("settings.dat")).unwrap(),
        b"settings-live"
    );
    // Last result row keeps the full outcome with the pre-restore id.
    let rows = look::studio::saves_rows(state().as_ref().unwrap()).unwrap();
    assert_eq!(rows.len(), 12);
    let last_row = rows.iter().position(|(label, _)| label == "Last result").unwrap();
    assert_eq!(last_row, 10);
    down((last_row + rows.len() - auto_row) % rows.len());
    let outcome_help = look::studio::saves_help(state().as_ref().unwrap()).unwrap();
    assert_eq!(
        outcome_help.split_whitespace().collect::<String>(),
        restored_note.split_whitespace().collect::<String>()
    );
    assert!(outcome_help.split_whitespace().collect::<String>().contains(&newest_pre.id));

    // Empty store state on the second profile (chosen with LEFT/RIGHT on Profile row).
    home_then_saves();
    look::act_on(state().as_mut().unwrap(), RIGHT);
    let empty_rows = look::studio::saves_rows(state().as_ref().unwrap()).unwrap();
    assert!(empty_rows[0].1.contains("(p2)"), "{:?}", empty_rows[0]);
    assert_eq!(empty_rows[4].0, "No backups yet");
    assert_eq!(empty_rows[4].1, "Use Create manual backup to make the first one");
    let empty = paint(2560, 1440);
    if let Some(to) = &pictures {
        png(&to.join("save-management-empty-2560.png"), [2560, 1440], &empty);
    }
    look::act_on(state().as_mut().unwrap(), LEFT);
    let main_rows = look::studio::saves_rows(state().as_ref().unwrap()).unwrap();
    assert!(main_rows[0].1.contains("(main)"), "{:?}", main_rows[0]);
    assert_eq!(main_rows.len(), 12);

    // Active session: browsing/refresh still work; Create and Restore queue explicit two-step
    // requests for the next start. Nothing is written to saves/backups and the marker is untouched.
    let marker = save_ui::fixture::write_marker(&data, "pid=777777\ntoken=save-ui-preview\n");
    let marker_bytes = std::fs::read(&marker).unwrap();
    let live_bytes = std::fs::read(data.join("saves").join("save-slot-1.dat")).unwrap();
    let backups_before_queue = save_recovery::backups(&store).unwrap();
    let config = data.join(".test-config");
    home_then_saves();
    let rows = look::studio::saves_rows(state().as_ref().unwrap()).unwrap();
    assert_eq!(rows[1].1, "Active — backup and restore are queued for the next start");
    assert_eq!(rows[3].1, "Queue backup for next start");
    // Row kinds: backup rows (and store error/empty) are plain information (no chevrons/button);
    // navigable/action rows are Action. No Save management row uses choice arrows (Plain).
    let current_rows = look::studio::saves_rows(state().as_ref().unwrap()).unwrap();
    let current_kinds = look::studio::saves_kinds(state().as_ref().unwrap()).unwrap();
    assert_eq!(current_rows.len(), current_kinds.len());
    assert_eq!(current_kinds[0], crate::panels::f1::overlay::dmenu::RowKind::Action);
    assert_eq!(current_kinds[1], crate::panels::f1::overlay::dmenu::RowKind::Action);
    assert_eq!(current_kinds[2], crate::panels::f1::overlay::dmenu::RowKind::Action);
    assert_eq!(current_kinds[3], crate::panels::f1::overlay::dmenu::RowKind::Action);
    for kind in &current_kinds[4..current_kinds.len() - 2] {
        assert_eq!(*kind, crate::panels::f1::overlay::dmenu::RowKind::Info, "backup rows must be plain info rows");
    }
    assert!(current_kinds.iter().all(|k| *k != crate::panels::f1::overlay::dmenu::RowKind::Plain), "no save row uses choice arrows");

    // Refresh works while the guard is active (from cursor 0 down to Refresh row 2).
    down(2);
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    assert_eq!(state().as_ref().unwrap().menu.note.as_deref(), Some("Backup list refreshed"));
    assert_eq!(std::fs::read(&marker).unwrap(), marker_bytes);
    assert_eq!(look::studio::saves_rows(state().as_ref().unwrap()).unwrap().len(), rows.len());

    // Queue backup: first Enter only arms with the on-disk wording; second Enter queues.
    down(1);
    assert_eq!(look::studio::saves_rows(state().as_ref().unwrap()).unwrap()[3].1, "Queue backup for next start");
    let create_help = look::studio::saves_help(state().as_ref().unwrap()).unwrap();
    assert!(create_help.contains("queues a backup for the next start"), "{create_help}");
    assert!(create_help.contains("not unsaved in-memory state"), "{create_help}");
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    assert_eq!(look::studio::saves_armed(state().as_ref().unwrap()), Some(3));
    assert_eq!(
        state().as_ref().unwrap().menu.note.as_deref(),
        Some("Press Enter/A again to queue backup for next start, or Esc/B to cancel")
    );
    let queue_backup_help = look::studio::saves_help(state().as_ref().unwrap()).unwrap();
    assert!(queue_backup_help.contains("Confirm queue backup for next start for profile Player 1"), "{queue_backup_help}");
    assert!(queue_backup_help.contains("not unsaved in-memory state"), "{queue_backup_help}");
    assert!(!config.join("save-pending.txt").exists(), "arming must not write the queued request");
    let queue_backup_confirm = paint(2560, 1440);
    if let Some(to) = &pictures {
        png(&to.join("f10-queue-backup-confirm-1440p.png"), [2560, 1440], &queue_backup_confirm);
    }
    menu::set_value(state().as_mut().unwrap(), "menu_layout", Some("left"));
    let queue_backup_confirm_720 = paint(1280, 720);
    if let Some(to) = &pictures {
        png(&to.join("f10-queue-backup-confirm-720p.png"), [1280, 720], &queue_backup_confirm_720);
    }
    menu::set_value(state().as_mut().unwrap(), "menu_layout", None);
    paint(2560, 1440);
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    let queued_backup_note = state().as_ref().unwrap().menu.note.clone().unwrap();
    assert!(queued_backup_note.starts_with("Backup queued for next start for Player 1 (main):"), "{queued_backup_note}");
    assert!(queued_backup_note.contains("not unsaved in-memory state"), "{queued_backup_note}");
    assert!(config.join("save-pending.txt").is_file());
    assert_eq!(std::fs::read(&marker).unwrap(), marker_bytes, "marker must remain untouched");
    assert_eq!(std::fs::read(data.join("saves").join("save-slot-1.dat")).unwrap(), live_bytes);
    assert_eq!(save_recovery::backups(&store).unwrap(), backups_before_queue, "queuing writes no backup");
    let rows_pending = look::studio::saves_rows(state().as_ref().unwrap()).unwrap();
    assert_eq!(rows_pending.len(), 13);
    assert_eq!(rows_pending[2].0, "Queued backup for Player 1 (main)");
    assert_eq!(rows_pending[2].1, "Cancel");
    assert_eq!(look::studio::saves_armed(state().as_ref().unwrap()), None);
    let pending_help = look::studio::saves_help(state().as_ref().unwrap()).unwrap();
    assert!(pending_help.contains("not unsaved in-memory state"), "{pending_help}");
    assert!(pending_help.contains("Press Enter/A to cancel this queued request."), "{pending_help}");
    let pending_1440 = paint(2560, 1440);
    if let Some(to) = &pictures {
        png(&to.join("f10-pending-row-1440p.png"), [2560, 1440], &pending_1440);
    }
    menu::set_value(state().as_mut().unwrap(), "menu_layout", Some("left"));
    let pending_720 = paint(1280, 720);
    if let Some(to) = &pictures {
        png(&to.join("f10-pending-row-720p.png"), [1280, 720], &pending_720);
    }
    menu::set_value(state().as_mut().unwrap(), "menu_layout", None);
    paint(2560, 1440);

    // Pending row is cancellable (two-step explicit cancel).
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    assert_eq!(look::studio::saves_armed(state().as_ref().unwrap()), Some(2));
    assert_eq!(
        state().as_ref().unwrap().menu.note.as_deref(),
        Some("Press Enter/A again to cancel the queued request, or Esc/B to keep it")
    );
    let cancel_help = look::studio::saves_help(state().as_ref().unwrap()).unwrap();
    assert!(cancel_help.contains("Confirm cancel of queued request?"), "{cancel_help}");
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    assert_eq!(state().as_ref().unwrap().menu.note.as_deref(), Some("Queued request cancelled"));
    assert!(!config.join("save-pending.txt").exists());
    assert_eq!(look::studio::saves_rows(state().as_ref().unwrap()).unwrap().len(), 12);
    assert_eq!(std::fs::read(&marker).unwrap(), marker_bytes);

    // Queue restore with explicit replace/pre-restore warning: first Enter arms, second queues.
    home_then_saves();
    let rows = look::studio::saves_rows(state().as_ref().unwrap()).unwrap();
    let manual_row = rows
        .iter()
        .position(|(label, value)| label == "Manual backup" && value.contains(&manual.id))
        .expect("original manual backup row");
    down(manual_row);
    let restore_hint = look::studio::saves_help(state().as_ref().unwrap()).unwrap();
    assert!(restore_hint.contains("Press Enter/A to queue restore for next start."), "{restore_hint}");
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    assert_eq!(look::studio::saves_armed(state().as_ref().unwrap()), Some(manual_row));
    assert_eq!(
        state().as_ref().unwrap().menu.note.as_deref(),
        Some("Press Enter/A again to queue restore for next start, or Esc/B to cancel")
    );
    let queue_restore_help = look::studio::saves_help(state().as_ref().unwrap()).unwrap();
    assert!(queue_restore_help.contains("Confirm queue restore of Manual backup"), "{queue_restore_help}");
    assert!(queue_restore_help.replace(' ', "").contains(&manual.id), "{queue_restore_help}");
    assert!(queue_restore_help.contains("current saves and storage for profile Player 1 are replaced"), "{queue_restore_help}");
    assert!(queue_restore_help.contains("pre-restore backup of current save data is created automatically first"), "{queue_restore_help}");
    assert!(queue_restore_help.contains("Nothing is restored now."), "{queue_restore_help}");
    assert!(!config.join("save-pending.txt").exists(), "arming must not queue the restore");
    assert_eq!(std::fs::read(data.join("saves").join("save-slot-1.dat")).unwrap(), live_bytes);
    assert_eq!(save_recovery::backups(&store).unwrap(), backups_before_queue);
    let queue_restore_confirm = paint(2560, 1440);
    if let Some(to) = &pictures {
        png(&to.join("f10-queue-restore-confirm-1440p.png"), [2560, 1440], &queue_restore_confirm);
    }
    menu::set_value(state().as_mut().unwrap(), "menu_layout", Some("left"));
    let queue_restore_confirm_720 = paint(1280, 720);
    if let Some(to) = &pictures {
        png(&to.join("f10-queue-restore-confirm-720p.png"), [1280, 720], &queue_restore_confirm_720);
    }
    menu::set_value(state().as_mut().unwrap(), "menu_layout", None);
    paint(2560, 1440);
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    let queued_restore_note = state().as_ref().unwrap().menu.note.clone().unwrap();
    assert!(queued_restore_note.starts_with("Restore queued for next start: Manual backup"), "{queued_restore_note}");
    assert!(queued_restore_note.contains(&manual.id), "{queued_restore_note}");
    assert!(queued_restore_note.contains("Player 1 (main)"), "{queued_restore_note}");
    assert!(queued_restore_note.contains("pre-restore backup is made first"), "{queued_restore_note}");
    assert_eq!(std::fs::read(&marker).unwrap(), marker_bytes);
    assert_eq!(std::fs::read(data.join("saves").join("save-slot-1.dat")).unwrap(), live_bytes, "queuing must not restore");
    assert_eq!(save_recovery::backups(&store).unwrap(), backups_before_queue, "queuing must not create backups");
    let rows_restore_pending = look::studio::saves_rows(state().as_ref().unwrap()).unwrap();
    assert_eq!(rows_restore_pending.len(), 13);
    assert_eq!(rows_restore_pending[2].0, "Queued restore for Player 1 (main)");
    assert_eq!(rows_restore_pending[2].1, "Cancel");
    let pending_restore_help = look::studio::saves_help(state().as_ref().unwrap()).unwrap();
    assert!(pending_restore_help.replace(' ', "").contains(&manual.id), "{pending_restore_help}");
    assert!(pending_restore_help.contains("replaces the current saves and storage for profile Player 1"), "{pending_restore_help}");
    let pending_restore_1440 = paint(2560, 1440);
    if let Some(to) = &pictures {
        png(&to.join("f10-pending-restore-row-1440p.png"), [2560, 1440], &pending_restore_1440);
    }

    // Pending request whose target profile was deleted: re-entering F10 re-reads profiles and
    // keeps the row visible and cancellable ("profile missing").
    assert!(profiles::remove(&data, "p2").unwrap());
    let removed = save_pending::queue_restore(&config, "p2", &manual.id).unwrap();
    home_then_saves();
    let rows_missing = look::studio::saves_rows(state().as_ref().unwrap()).unwrap();
    assert_eq!(rows_missing[2].0, "Queued restore for p2 (profile missing)");
    assert_eq!(rows_missing[2].1, "Cancel");
    down(2);
    let missing_help = look::studio::saves_help(state().as_ref().unwrap()).unwrap();
    assert!(missing_help.contains("The target profile no longer exists."), "{missing_help}");
    assert!(missing_help.contains("Saves and backups are not changed."), "{missing_help}");
    let missing_1440 = paint(2560, 1440);
    if let Some(to) = &pictures {
        png(&to.join("f10-pending-missing-profile-1440p.png"), [2560, 1440], &missing_1440);
    }
    menu::set_value(state().as_mut().unwrap(), "menu_layout", Some("left"));
    let missing_720 = paint(1280, 720);
    if let Some(to) = &pictures {
        png(&to.join("f10-pending-missing-profile-720p.png"), [1280, 720], &missing_720);
    }
    menu::set_value(state().as_mut().unwrap(), "menu_layout", None);
    paint(2560, 1440);
    // Pending row is selected; cancel it; marker and saves stay untouched.
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    assert_eq!(look::studio::saves_armed(state().as_ref().unwrap()), Some(2));
    look::act_on(state().as_mut().unwrap(), CONFIRM);
    assert_eq!(state().as_ref().unwrap().menu.note.as_deref(), Some("Queued request cancelled"));
    assert_eq!(save_pending::read_pending(&config), PendingRead::Missing);
    assert!(!config.join("save-pending.txt").exists());
    assert_eq!(std::fs::read(&marker).unwrap(), marker_bytes);
    assert_eq!(std::fs::read(data.join("saves").join("save-slot-1.dat")).unwrap(), live_bytes);
    assert_eq!(save_recovery::backups(&store).unwrap(), backups_before_queue);
    let _ = removed;

    menu::set_value(state().as_mut().unwrap(), "menu_layout", None);
    assert!(!press(TOGGLE) && !menu_open());
    assert!(overlay::painted((2560, 1440)).is_none());
    drop(_data_guard);
    save_ui::fixture::cleanup(&data);
    let _ = std::fs::remove_dir_all(&folder);
}

/// The Tools home page has a clickable Save management row (entries row 8 = hit row 9).
fn final_home_has_save_row(pane: &crate::panels::Pane) -> bool {
    use overlay::dmenu::{Hit, hit_at};
    let points = (0..pane.size[1]).step_by(4).flat_map(|y| (0..pane.size[0]).step_by(24).map(move |x| (x, y)));
    points
        .filter_map(|(x, y)| hit_at((pane.at[0] + x, pane.at[1] + y)))
        .any(|hit| matches!(hit, Hit::Row { row: 9, .. }))
}
