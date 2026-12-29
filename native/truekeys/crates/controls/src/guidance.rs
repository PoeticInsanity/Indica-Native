//! Pure guidance detection for legacy `truekeys.ini` files that explicitly keep the old
//! `[options] pressure_key = LAlt` override. Under the N5 defaults `walk_key` is Left Alt too,
//! so pressure wins and walk is off (never cross-triggering). Detection is read-only: callers
//! decide how to log/help and never rewrite the player's file on load.

use crate::config::{VK_LALT, key_code};

/// What a legacy `pressure_key = LAlt` option means for the N5 Left Alt walk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyWalkGuidance {
    /// No explicit `pressure_key = LAlt` in `[options]` (or no file): nothing to guide.
    NotLegacy,
    /// Explicit `pressure_key = LAlt` and omitted/`LAlt` walk key: pressure wins, walk stays off.
    PressureSuppressesWalk,
    /// Explicit `pressure_key = LAlt` and a different non-empty `walk_key`: walk is not suppressed.
    CustomWalkUnaffected,
    /// Explicit `pressure_key = LAlt` and explicit empty `walk_key =`: walk intentionally off.
    WalkIntentionallyDisabled,
}

/// Concise, non-alarming guidance for [`LegacyWalkGuidance::PressureSuppressesWalk`].
pub const LEGACY_PRESSURE_WALK_GUIDANCE: &str = "truekeys.ini keeps Left Alt as pressure (explicit pressure_key = LAlt). Pressure wins over the new Left Alt walk, so walk stays off (no cross-trigger). To opt in: F10 > Controls > Reset keys and mouse (press twice; keeps your old truekeys.ini backup), or edit truekeys.ini to pressure_key = RAlt (or choose another walk key); changes count within a second. truekeys.ini was not changed.";

impl LegacyWalkGuidance {
    /// Whether the legacy explicit pressure key was present (any of the three legacy states).
    pub fn has_explicit_legacy_pressure(self) -> bool {
        !matches!(self, Self::NotLegacy)
    }

    /// Whether the legacy override actually suppresses the N5 walk key.
    pub fn suppresses_walk(self) -> bool {
        matches!(self, Self::PressureSuppressesWalk)
    }

    /// The startup guidance message, only when the legacy override suppresses the walk.
    pub fn guidance_message(self) -> Option<&'static str> {
        match self {
            Self::PressureSuppressesWalk => Some(LEGACY_PRESSURE_WALK_GUIDANCE),
            _ => None,
        }
    }
}

/// Inspect `truekeys.ini` text for an explicit legacy `pressure_key = LAlt` in `[options]`.
///
/// Tolerant of UTF-8 BOM, CRLF/LF, spaces around names/`=`, inline `#` comments, and
/// case-insensitive option names/values (matching `key_code`), while only reading the
/// lowercase `[options]` section like the runtime parser. Invalid non-empty option values are
/// ignored just as the parser leaves the prior/default value; later valid lines win.
pub fn legacy_pressure_walk_guidance(text: &str) -> LegacyWalkGuidance {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut in_options = false;
    // None = omitted; Some(None) = explicit empty; Some(Some(code)) = last valid non-empty code.
    let mut pressure: Option<Option<u16>> = None;
    let mut walk: Option<Option<u16>> = None;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(inner) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            let name = inner.split(':').next().unwrap_or("").trim();
            in_options = name == "options";
            continue;
        }
        if !in_options {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = key.trim();
        let value = value.trim();
        if key.eq_ignore_ascii_case("pressure_key") {
            if value.is_empty() {
                pressure = Some(None);
            } else if let Some(code) = key_code(value) {
                pressure = Some(Some(code));
            }
        } else if key.eq_ignore_ascii_case("walk_key") {
            if value.is_empty() {
                walk = Some(None);
            } else if let Some(code) = key_code(value) {
                walk = Some(Some(code));
            }
        }
    }
    if pressure != Some(Some(VK_LALT)) {
        return LegacyWalkGuidance::NotLegacy;
    }
    match walk {
        // Omitted walk_key means the N5 default LAlt, which collides with legacy LAlt pressure.
        None | Some(Some(VK_LALT)) => LegacyWalkGuidance::PressureSuppressesWalk,
        Some(None) => LegacyWalkGuidance::WalkIntentionallyDisabled,
        Some(Some(_)) => LegacyWalkGuidance::CustomWalkUnaffected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(text: &str) -> LegacyWalkGuidance {
        legacy_pressure_walk_guidance(text)
    }

    #[test]
    fn default_ralt_and_unrelated_sections_are_not_legacy() {
        assert_eq!(state(""), LegacyWalkGuidance::NotLegacy);
        assert_eq!(state("[options]\npressure_key = RAlt\nwalk_key = LAlt\n"), LegacyWalkGuidance::NotLegacy);
        assert_eq!(state("[options]\nwalk_key = LAlt\n"), LegacyWalkGuidance::NotLegacy);
        assert_eq!(state("[foot]\npressure_key = LAlt\n"), LegacyWalkGuidance::NotLegacy, "other section");
        assert_eq!(state("# pressure_key = LAlt\n[options]\npressure_note = on\n"), LegacyWalkGuidance::NotLegacy, "commented out");
        assert_eq!(state("[Options]\npressure_key = LAlt\n"), LegacyWalkGuidance::NotLegacy, "only lowercase [options] like the runtime parser");
        assert_eq!(state("[options]\npressure_key = NotAKey\n"), LegacyWalkGuidance::NotLegacy, "invalid value ignored");
    }

    #[test]
    fn explicit_lalt_pressure_with_omitted_or_lalt_walk_suppresses_walk() {
        for text in [
            "[options]\npressure_key = LAlt\n",
            "[options]\npressure_key = lalt\n",
            "[options]\npressure_key = LALT\n",
            "[options]\n  pressure_key   =   LAlt   # legacy pressure\n",
            "\u{feff}[options]\r\nPRESSURE_KEY = lAlT # keep\r\npressure_note = on\r\n\r\n[foot]\r\nW = MOVE_UP_ONLY\r\n",
            "[options]\npressure_key = LAlt\nwalk_key = LAlt\n",
            "[options]\npressure_key = LAlt\nwalk_key = lalt # same key\n",
            "[options]\npressure_key = LAlt\npressure_key = lalt\n",
            "[options]\npressure_key = RAlt\npressure_key = LAlt\n",
            "[options]\nwalk_key = LAlt\npressure_key = LAlt\r\n",
            "[ options ]\npressure_key = LAlt\n",
            "[options : ignored]\npressure_key = LAlt\n",
        ] {
            assert_eq!(state(text), LegacyWalkGuidance::PressureSuppressesWalk, "{text:?}");
        }
        for value in ["LAlt", "lalt", "LALT"] {
            let s = state(&format!("[options]\npressure_key = {value}\n"));
            assert!(s.suppresses_walk());
            let msg = s.guidance_message().expect("guidance message");
            assert_eq!(msg, LEGACY_PRESSURE_WALK_GUIDANCE);
            for phrase in ["Left Alt as pressure", "Pressure wins", "walk stays off", "no cross-trigger", "F10 > Controls > Reset keys and mouse", "press twice", "keeps your old truekeys.ini backup", "pressure_key = RAlt", "changes count within a second", "not changed"] {
                assert!(msg.contains(phrase), "missing {phrase:?}");
            }
        }
    }

    #[test]
    fn explicit_walk_values_distinguish_custom_off_and_suppressed() {
        // A different non-empty walk key means the collision does not suppress walk (no warning).
        for walk in ["G", "RAlt", "Space", "F8"] {
            let s = state(&format!("[options]\npressure_key = LAlt\nwalk_key = {walk}\n"));
            assert_eq!(s, LegacyWalkGuidance::CustomWalkUnaffected, "{walk}");
            assert!(!s.suppresses_walk() && s.guidance_message().is_none() && s.has_explicit_legacy_pressure());
        }
        // Empty walk_key intentionally turns walk off: no collision guidance.
        for text in [
            "[options]\npressure_key = LAlt\nwalk_key =\n",
            "[options]\npressure_key = LAlt\nwalk_key =   # off\n",
            "[options]\npressure_key = LAlt\nwalk_key = LAlt\nwalk_key =\n",
            "[options]\nwalk_key = LAlt\nwalk_key =\npressure_key = lalt\n",
        ] {
            let s = state(text);
            assert_eq!(s, LegacyWalkGuidance::WalkIntentionallyDisabled, "{text:?}");
            assert!(!s.suppresses_walk() && s.guidance_message().is_none() && s.has_explicit_legacy_pressure());
        }
        // Explicit LAlt walk remains suppressed.
        assert_eq!(state("[options]\npressure_key = LAlt\nwalk_key = LAlt\n"), LegacyWalkGuidance::PressureSuppressesWalk);
        // Later valid lines win; invalid lines leave the prior value.
        assert_eq!(state("[options]\npressure_key = LAlt\nwalk_key = G\nwalk_key = LAlt\n"), LegacyWalkGuidance::PressureSuppressesWalk);
        assert_eq!(state("[options]\npressure_key = LAlt\nwalk_key = G\nwalk_key = NotAKey\n"), LegacyWalkGuidance::CustomWalkUnaffected);
        assert_eq!(state("[options]\npressure_key = LAlt\nwalk_key =\nwalk_key = G\n"), LegacyWalkGuidance::CustomWalkUnaffected);
        // Changing pressure away or clearing it makes the file not legacy.
        assert_eq!(state("[options]\npressure_key = LAlt\npressure_key = RAlt\n"), LegacyWalkGuidance::NotLegacy);
        assert_eq!(state("[options]\npressure_key = LAlt\npressure_key =\n"), LegacyWalkGuidance::NotLegacy);
    }
}
