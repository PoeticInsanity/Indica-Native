//! UI-only Trainer choice for the N3 F10 menu: Kerosene / Native / Off.
//!
//! N3 stores the user's preference in `menu_style.ini` (`trainer_choice`) and shows the N6-gated
//! status, conflict notices and future restart need. It never loads, scans for or switches to a
//! trainer backend: the active trainer remains the existing Native built-in trainer in N3.
//! Kerosene remains gated on loader/build compatibility verification and N6 scope (contract 5.2).

use super::{State, menu};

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
}

/// N3 status: preferred choice from the user, fixed active backend, and Kerosene availability (false in N3).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Status {
    pub preferred: TrainerChoice,
    pub active: TrainerChoice,
    pub kerosene_available: bool,
}

pub(super) fn status(preference: Option<&str>) -> Status {
    Status {
        preferred: TrainerChoice::from_pref(preference),
        active: TrainerChoice::Native,
        kerosene_available: false,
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_preference_is_kerosene_and_n3_active_remains_native() {
        let status = status(None);
        assert_eq!(status.preferred, TrainerChoice::Kerosene);
        assert_eq!(status.active, TrainerChoice::Native);
        assert!(!status.kerosene_available);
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
}
