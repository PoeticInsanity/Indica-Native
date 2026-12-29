//! Trainer choice for F10: Kerosene / Native / Off, wired to the fail-closed N6 gate.
//!
//! The preference is stored in `menu_style.ini` (`trainer_choice`) and applied to the active
//! runtime through [`crate::optional_mods::apply_menu_preference`] when changed (Native is
//! active; Off disables both trainers). Production Kerosene compatibility is not live-verified,
//! so the gate is always unavailable: choosing Kerosene explicitly reports it unavailable and
//! falls back to the safe built-in Native trainer for this session (never silently substituting
//! or loading an unverified plugin). Startup resolves the persisted preference through
//! [`crate::optional_mods::apply_production_preference`]; no loader/filesystem call happens in
//! this UI module.

use super::{State, menu};
use crate::optional_mods::{ActiveTrainer, KeroseneGate, TrainerPreference};

/// Independent persisted preference key in `menu_style.ini` (not `trainer.ini`, `settings.ini` or any Trainer config).
pub(super) const KEY: &str = "trainer_choice";

/// `base/ready.rs` is outside A2 N3 ownership and matches `look::Item` exhaustively, so the row is
/// carried by an out-of-range `Item::Trainer` index that `look.rs` intercepts before every trainer
/// action. No trainer runtime or `base/ready.rs` edit is needed.
pub(super) const ITEM_INDEX: usize = usize::MAX;

pub(super) fn is_item(index: usize) -> bool {
    index == ITEM_INDEX
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum TrainerChoice {
    Kerosene,
    Native,
    Off,
}

impl Default for TrainerChoice {
    fn default() -> Self {
        Self::Kerosene
    }
}

impl TrainerChoice {
    /// Menu order approved by Lead: Kerosene / Native / Off.
    pub(super) const ALL: [Self; 3] = [Self::Kerosene, Self::Native, Self::Off];

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Kerosene => "kerosene",
            Self::Native => "native",
            Self::Off => "off",
        }
    }

    /// Missing or unknown values keep the preferred default (Kerosene); unknown values never fall back to an active backend.
    pub(super) fn from_pref(value: Option<&str>) -> Self {
        match value.map(|text| text.trim().to_ascii_lowercase()).as_deref() {
            Some("native") => Self::Native,
            Some("off") => Self::Off,
            Some("kerosene") | None => Self::Kerosene,
            Some(_) => Self::Kerosene,
        }
    }

    pub(super) fn index(self) -> usize {
        match self {
            Self::Kerosene => 0,
            Self::Native => 1,
            Self::Off => 2,
        }
    }

    pub(super) fn from_index(index: usize) -> Self {
        Self::ALL.get(index % Self::ALL.len()).copied().unwrap_or_default()
    }

    pub(super) fn label_key(self) -> &'static str {
        match self {
            Self::Kerosene => "trainer.choice.kerosene",
            Self::Native => "trainer.choice.native",
            Self::Off => "trainer.choice.off",
        }
    }

    pub(super) fn tag_key(self) -> &'static str {
        match self {
            Self::Kerosene => "trainer.choice.tag.kerosene",
            Self::Native => "trainer.choice.tag.native",
            Self::Off => "trainer.choice.tag.off",
        }
    }

    pub(super) fn note_key(self) -> &'static str {
        match self {
            Self::Kerosene => "trainer.choice.note.kerosene",
            Self::Native => "trainer.choice.note.native",
            Self::Off => "trainer.choice.note.off",
        }
    }

    fn preference(self) -> TrainerPreference {
        match self {
            Self::Kerosene => TrainerPreference::Kerosene,
            Self::Native => TrainerPreference::Native,
            Self::Off => TrainerPreference::Off,
        }
    }

    fn from_active(active: ActiveTrainer) -> Self {
        match active {
            ActiveTrainer::Kerosene => Self::Kerosene,
            ActiveTrainer::Native => Self::Native,
            ActiveTrainer::Off => Self::Off,
        }
    }
}

/// Gate-aware status: preferred choice from the user, truthful active backend, and Kerosene availability.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Status {
    pub preferred: TrainerChoice,
    pub active: TrainerChoice,
    pub kerosene_available: bool,
}

/// Production status: gate is honestly unavailable offline (explicit unavailable notice,
/// zero plugin reads/loads). Off is genuinely Off; unavailable Kerosene explicitly reports
/// unavailable with the safe built-in Native fallback; Native stays Native.
pub(super) fn status(preference: Option<&str>) -> Status {
    let preferred = TrainerChoice::from_pref(preference);
    status_with_gate(preferred, &crate::optional_mods::production_kerosene_gate())
}

/// Pure gate status seam: Off is always Off; unavailable Kerosene reports unavailable with the
/// explicit Native fallback; available -> selected backend.
pub(super) fn status_with_gate(preferred: TrainerChoice, gate: &KeroseneGate) -> Status {
    let runtime = crate::optional_mods::resolve_trainer_runtime(preferred.preference(), gate);
    Status {
        preferred,
        active: TrainerChoice::from_active(runtime.active),
        kerosene_available: runtime.kerosene_available,
    }
}

/// The notes shown beside the Trainer choice row: restart note and F4/W-S/F9-F11/TrueKeys conflict notices.
pub(super) fn shared_note_keys() -> [&'static str; 5] {
    [
        "trainer.choice.note.restart",
        "trainer.choice.conflict.f4",
        "trainer.choice.conflict.ws",
        "trainer.choice.conflict.hotkeys",
        "trainer.choice.conflict.truekeys",
    ]
}

pub(super) fn current(s: &State) -> TrainerChoice {
    TrainerChoice::from_pref(menu::value(s, KEY).as_deref())
}

pub(super) fn set(s: &mut State, choice: TrainerChoice) {
    menu::set_value(s, KEY, Some(choice.as_str()));
    let _ = crate::optional_mods::apply_menu_preference(choice.preference());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_preference_is_kerosene_and_unavailable_falls_back_to_explicit_native() {
        let default_status = status(None);
        assert_eq!(default_status.preferred, TrainerChoice::Kerosene);
        assert_eq!(default_status.active, TrainerChoice::Native);
        assert!(!default_status.kerosene_available);
        assert_eq!(status(Some("off")).active, TrainerChoice::Off);
        assert_eq!(TrainerChoice::ALL.map(TrainerChoice::as_str), ["kerosene", "native", "off"]);
        assert_eq!(TrainerChoice::ALL.map(TrainerChoice::index), [0, 1, 2]);
    }

    #[test]
    fn preferences_round_trip_and_unknown_values_keep_the_default() {
        for choice in TrainerChoice::ALL {
            assert_eq!(TrainerChoice::from_pref(Some(choice.as_str())), choice);
            assert_eq!(TrainerChoice::from_index(choice.index()), choice);
        }
        assert_eq!(TrainerChoice::from_pref(Some("  NATIVE ")), TrainerChoice::Native);
        assert_eq!(TrainerChoice::from_pref(Some("unknown")), TrainerChoice::Kerosene);
    }

    #[test]
    fn every_choice_has_labels_status_notes_and_conflict_notices() {
        for choice in TrainerChoice::ALL {
            assert!(choice.label_key().starts_with("trainer.choice."));
            assert!(choice.tag_key().starts_with("trainer.choice.tag."));
            assert!(choice.note_key().starts_with("trainer.choice.note."));
        }
        let notes = shared_note_keys();
        assert!(notes.contains(&"trainer.choice.note.restart"));
        assert!(notes.contains(&"trainer.choice.conflict.f4"));
        assert!(notes.contains(&"trainer.choice.conflict.ws"));
        assert!(notes.contains(&"trainer.choice.conflict.hotkeys"));
        assert!(notes.contains(&"trainer.choice.conflict.truekeys"));
    }

    #[test]
    fn the_sentinel_row_is_only_the_ui_choice() {
        assert!(is_item(ITEM_INDEX));
        assert!(!is_item(0));
        assert!(!is_item(usize::MAX - 1));
    }

    #[test]
    fn gate_status_is_truthful_for_unavailable_and_verified_seams() {
        let unavailable = KeroseneGate::unavailable("not verified");
        for (choice, expected_active) in [
            (TrainerChoice::Kerosene, TrainerChoice::Native),
            (TrainerChoice::Native, TrainerChoice::Native),
            (TrainerChoice::Off, TrainerChoice::Off),
        ] {
            let status = status_with_gate(choice, &unavailable);
            assert_eq!(status.preferred, choice);
            assert_eq!(status.active, expected_active, "unavailable gate must keep Off truly Off");
            assert!(!status.kerosene_available);
        }
        let opt_out = KeroseneGate::unavailable("DARNER_NO_MODS=1 opt-out");
        let opt_out_status = status_with_gate(TrainerChoice::Kerosene, &opt_out);
        assert!(!opt_out_status.kerosene_available);
        assert_eq!(opt_out_status.active, TrainerChoice::Native);
        let verified = KeroseneGate::Verified {
            plugin_id: crate::optional_mods::KEROSENE_ID.to_owned(),
            version: crate::optional_mods::KEROSENE_VERSION.to_owned(),
        };
        assert_eq!(status_with_gate(TrainerChoice::Kerosene, &verified).active, TrainerChoice::Kerosene);
        assert_eq!(status_with_gate(TrainerChoice::Native, &verified).active, TrainerChoice::Native);
        assert_eq!(status_with_gate(TrainerChoice::Off, &verified).active, TrainerChoice::Off);
        assert!(status_with_gate(TrainerChoice::Kerosene, &verified).kerosene_available);
    }
}
