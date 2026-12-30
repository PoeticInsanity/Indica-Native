//! N5 on-foot Left Alt walk and Left Alt / Right Alt / AltGr separation helpers (pure, testable).
//!
//! TrueKeys drives the game's own `INPUT_*` actions. On foot the left stick's movement comes from
//! the `MOVE_*` actions the stock `[foot]` bindings send (`@LS_UP` / `@LS_DOWN` / `@LS_LEFT` /
//! `@LS_RIGHT`). While the walk key is held on foot, those six on-foot movement action values are
//! scaled by `walk_scale` (default 0.4 = 40% walk) for that tick only. Vehicles, flight, menus,
//! minigames, fishing, the controller path and all other actions are untouched.

use alloc::collections::BTreeMap;

use crate::config;

/// The six on-foot movement actions the stock bindings drive from the left stick.
pub const ACTIONS: [&str; 6] = ["MOVE_UD", "MOVE_UP_ONLY", "MOVE_DOWN_ONLY", "MOVE_LR", "MOVE_LEFT_ONLY", "MOVE_RIGHT_ONLY"];

/// AltGr is Windows' left Ctrl + right Alt chord (the right Alt scan path).
pub fn altgr(left_ctrl: bool, right_alt: bool) -> bool {
    left_ctrl && right_alt
}

/// Whether `vk` is an Alt key (generic or a side).
pub fn is_alt(vk: u16) -> bool {
    matches!(vk, config::VK_ALT | config::VK_LALT | config::VK_RALT)
}

/// Whether `vk` belongs to the AltGr chord and so must not act as the pressure or walk key.
/// Other keys and custom bindings are left alone.
pub fn altgr_consumes(vk: u16, left_ctrl: bool, right_alt: bool) -> bool {
    altgr(left_ctrl, right_alt) && is_alt(vk)
}

/// The walk key in effect: none when unset, or when it equals the pressure key (pressure wins).
pub fn effective_key(walk_key: Option<u16>, pressure_key: Option<u16>) -> Option<u16> {
    walk_key.filter(|key| Some(*key) != pressure_key)
}

/// Whether the pressure meter key is active: configured, down, and not a consumed AltGr key.
pub fn pressure_key_down(pressure_key: Option<u16>, is_down: impl FnOnce(u16) -> bool, left_ctrl: bool, right_alt: bool) -> bool {
    pressure_key.is_some_and(|key| !altgr_consumes(key, left_ctrl, right_alt) && is_down(key))
}

/// Whether the walk key is active: effective, down, and not a consumed AltGr key.
pub fn walk_key_down(walk_key: Option<u16>, pressure_key: Option<u16>, is_down: impl FnOnce(u16) -> bool, left_ctrl: bool, right_alt: bool) -> bool {
    effective_key(walk_key, pressure_key).is_some_and(|key| !altgr_consumes(key, left_ctrl, right_alt) && is_down(key))
}

/// Whether walk scaling applies this tick: on foot, not in a blocked UI/minigame/vehicle/controller
/// context, and the walk key is held.
pub fn applies(state: &str, blocked: bool, walk_held: bool) -> bool {
    state == "foot" && !blocked && walk_held
}

/// Scale one action value: clamp as the publisher does, then apply the walk scale.
pub fn scale_value(value: f32, scale: f32) -> f32 {
    let clamped = if value.is_finite() { value.clamp(-1.0, 1.0) } else { 0.0 };
    clamped * scale
}

/// Apply walk scaling in place to the six cached movement action values (absent ids are skipped).
pub fn scale_values(values: &mut BTreeMap<usize, f32>, ids: &[Option<usize>; 6], scale: f32) {
    if !scale.is_finite() || !(0.05..=1.0).contains(&scale) {
        return;
    }
    for id in ids.iter().flatten() {
        if let Some(value) = values.get_mut(id) {
            *value = scale_value(*value, scale);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, DEFAULT_PRESSURE_KEY, DEFAULT_WALK_KEY, DEFAULT_WALK_SCALE, VK_LALT, VK_LCTRL, VK_RALT, What};

    #[test]
    fn defaults_are_left_alt_walk_right_alt_pressure_and_note_off() {
        let c = Config::default();
        assert_eq!((c.pressure_key, c.walk_key), (Some(VK_RALT), Some(VK_LALT)));
        assert_eq!(c.walk_scale, DEFAULT_WALK_SCALE);
        assert!(!c.pressure_note);
        assert_eq!(c.walk_key_effective(), Some(VK_LALT));
        assert_eq!(effective_key(Some(DEFAULT_WALK_KEY), Some(DEFAULT_PRESSURE_KEY)), Some(VK_LALT));
        assert_eq!(effective_key(Some(VK_LALT), Some(VK_LALT)), None, "pressure wins on a key collision");
        assert_eq!(effective_key(None, Some(VK_RALT)), None);
    }

    #[test]
    fn left_and_right_alt_are_separate_and_altgr_triggers_neither() {
        let pressure = Some(DEFAULT_PRESSURE_KEY);
        let walk = Some(DEFAULT_WALK_KEY);
        // LAlt alone: walk only, never the RAlt pressure meter.
        assert!(walk_key_down(walk, pressure, |vk| vk == VK_LALT, false, false));
        assert!(!pressure_key_down(pressure, |vk| vk == VK_LALT, false, false));
        // RAlt alone: pressure only, never the LAlt walk.
        assert!(!walk_key_down(walk, pressure, |vk| vk == VK_RALT, false, false));
        assert!(pressure_key_down(pressure, |vk| vk == VK_RALT, false, false));
        // AltGr = left Ctrl + right Alt: neither default role fires.
        let altgr_keys = |vk| vk == VK_LCTRL || vk == VK_RALT;
        assert!(!pressure_key_down(pressure, altgr_keys, true, true), "AltGr right Alt must not open the pressure meter");
        assert!(!walk_key_down(walk, pressure, |vk| altgr_keys(vk) || vk == VK_LALT, true, true), "AltGr (even with LAlt also down) must not walk");
        assert!(altgr(true, true) && !altgr(true, false) && !altgr(false, true));
        // Left Ctrl alone does not suppress RAlt pressure; RAlt alone does not suppress LAlt walk.
        assert!(pressure_key_down(pressure, altgr_keys, true, false));
        assert!(walk_key_down(walk, pressure, |vk| vk == VK_LALT, true, false));
        // Disabled / empty pressure key stays off.
        assert!(!pressure_key_down(None, |_| true, false, false));
        assert!(!walk_key_down(None, pressure, |_| true, false, false));
    }

    #[test]
    fn altgr_leaves_custom_keys_and_bindings_alone() {
        // A custom non-Alt walk/pressure key is not consumed by AltGr.
        let g = u16::from(b'G');
        assert!(walk_key_down(Some(g), Some(VK_RALT), |vk| vk == g, true, true));
        assert!(pressure_key_down(Some(0x06), |vk| vk == 0x06, true, true));
        // A custom binding on RAlt still resolves; AltGr only guards the pressure/walk roles.
        let (cfg, notes) = Config::parse("[foot]\nRAlt = JUMP\n[options]\npressure_key = RAlt\nwalk_key = LAlt\n");
        assert!(notes.is_empty(), "{notes:?}");
        let chain = cfg.chain("foot", false);
        let targets = cfg.lookup(&chain, VK_RALT).expect("custom RAlt binding");
        assert!(targets.iter().any(|t| matches!(&t.what, What::Action(n, _, _) if n.as_str() == "JUMP")));
        assert!(cfg.lookup(&chain, VK_LALT).is_none());
    }

    #[test]
    fn walk_scales_only_the_six_on_foot_movement_actions_when_active() {
        for name in ACTIONS {
            assert!(ACTIONS.contains(&name), "{name}");
        }
        for other in ["VEH_MOVE_UD", "VEH_ACCELERATE", "JUMP", "MOVE_UD_EXTRA", "ATTACK", "move_ud"] {
            assert!(!ACTIONS.contains(&other), "{other}");
        }
        assert!(applies("foot", false, true));
        for state in ["car", "motorbike", "bicycle", "boat", "heli", "plane", "vehicle", "passenger", "menu"] {
            assert!(!applies(state, false, true), "{state}");
        }
        assert!(!applies("foot", true, true), "menu/minigame/fishing/controller context blocks walk");
        assert!(!applies("foot", false, false), "walk key not held");
        let mut values = BTreeMap::new();
        let ids = [Some(1), Some(2), Some(3), Some(4), Some(5), Some(6)];
        values.insert(1, -1.0); // MOVE_UD forward
        values.insert(2, 1.0); // MOVE_UP_ONLY
        values.insert(4, 2.0); // MOVE_LR right (clamped then scaled)
        values.insert(7, 1.0); // other action untouched
        values.insert(8, 0.5); // non-walk action id
        scale_values(&mut values, &ids, 0.4);
        assert_eq!(values[&1], -0.4);
        assert_eq!(values[&2], 0.4);
        assert_eq!(values[&4], 0.4, "clamped to a full stick then 40%");
        assert_eq!(values[&7], 1.0);
        assert_eq!(values[&8], 0.5);
        // Invalid scales change nothing; an absent action id is skipped.
        let before = values.clone();
        scale_values(&mut values, &ids, f32::NAN);
        assert_eq!(values, before);
        scale_values(&mut values, &ids, 0.0);
        assert_eq!(values, before);
        let sparse = [Some(1), None, None, None, None, None];
        let mut only = BTreeMap::from([(1, 1.0), (2, 1.0)]);
        scale_values(&mut only, &sparse, 0.4);
        assert_eq!(only, BTreeMap::from([(1, 0.4), (2, 1.0)]));
        // 100% scale preserves full movement.
        let mut full = BTreeMap::from([(1, 1.0)]);
        scale_values(&mut full, &ids, 1.0);
        assert_eq!(full[&1], 1.0);
    }
}
