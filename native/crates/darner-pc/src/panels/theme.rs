//! Indica Purple Haze design tokens for the F1/F10 control center and shared brand titles.
//!
//! Values follow the original Indica launcher `design/tokens.json` (dark theme): near-black
//! haze grounds, violet surfaces, hairline ink edges, orchid/brass accents and restrained leaf
//! green. F1/F10 (`panels/f1/**`) use these tokens exclusively. The older Purple Haze constants
//! (`BG`, `PINK`, `CYAN`, ...) are retained only as backward-compatible aliases for untouched
//! non-F1 overlay code (A3 owns the F9/F3/F4 overlay pass) and must not be used by new F1 work.

/// A colour as the canvas and overlay sheets use them.
pub(crate) type Colour = [u8; 3];
/// A colour as the menu font layer uses it.
pub(crate) type Rgb = (u8, u8, u8);

/// Indica-only brand wordmark and Tools context (no `Native` suffix, no Darner brand chrome).
pub(crate) const MENU_TITLE: &str = "INDICA";

/// The F10/F1 header brand wordmark.
pub(crate) fn menu_title() -> String {
    MENU_TITLE.to_owned()
}

/// The Tools page header: Indica brand plus Tools context.
pub(crate) fn tools_title() -> String {
    format!("{MENU_TITLE} TOOLS")
}

/// Convert a palette colour for the tuple-based menu font layer.
pub(crate) const fn rgb(colour: Colour) -> Rgb {
    (colour[0], colour[1], colour[2])
}

// ---- Original Indica dark tokens (`launcher/design/tokens.json`) ------------------------------------

/// Grounds: base `#07040D`, rail/field `#0A0612`, sheet `#1E1132`.
pub(crate) const IND_BG: Colour = [7, 4, 13];
pub(crate) const IND_RAIL: Colour = [10, 6, 18];
pub(crate) const IND_FIELD: Colour = [10, 6, 18];
/// Surfaces: `#1A0E26`, raised `#241434`, deep `#2E1A44`, sheet `#1E1132`.
pub(crate) const IND_SURFACE: Colour = [26, 14, 38];
pub(crate) const IND_RAISED: Colour = [36, 20, 52];
pub(crate) const IND_DEEP: Colour = [46, 26, 68];
pub(crate) const IND_SHEET: Colour = [30, 17, 50];
/// Text/ink and edges (`#F4ECFF`; callers use 8-20% alpha for hairline edges).
pub(crate) const IND_INK: Colour = [244, 236, 255];
/// Secondary text `#B9A8D6`, faint metadata `#8A75AD`.
pub(crate) const IND_MUTED: Colour = [185, 168, 214];
pub(crate) const IND_FAINT: Colour = [138, 117, 173];
/// Accent/orchid `#B45CFF`, hover `#C77DFF`, ink on accent `#07040D`.
pub(crate) const IND_ACCENT: Colour = [180, 92, 255];
pub(crate) const IND_ACCENT_HOVER: Colour = [199, 125, 255];
pub(crate) const IND_ACCENT_INK: Colour = [7, 4, 13];
/// Copper `#9D6BFF`, brass `#D8B4FE`.
pub(crate) const IND_COPPER: Colour = [157, 107, 255];
pub(crate) const IND_BRASS: Colour = [216, 180, 254];
/// Restrained semantic states: leaf `#4ADE80`, amber `#FBBF24`, danger `#FB7185`.
pub(crate) const IND_LEAF: Colour = [74, 222, 128];
pub(crate) const IND_AMBER: Colour = [251, 191, 36];
pub(crate) const IND_DANGER: Colour = [251, 113, 133];
/// Hairline edges/divider composite over `IND_SURFACE` (edge at 8-20% ink alpha).
pub(crate) const IND_EDGE: Colour = [48, 34, 70];
pub(crate) const IND_EDGE_STRONG: Colour = [79, 62, 105];
pub(crate) const IND_SHADOW: Colour = [0, 0, 0];

// ---- Legacy aliases (untouched non-F1 overlay code only; A3 owns F9/F3/F4) --------------------------

pub(crate) const BG: Colour = [20, 10, 38];
pub(crate) const ROW_HI: Colour = [44, 22, 74];
pub(crate) const GRAPH_BG: Colour = [28, 14, 52];
pub(crate) const MENU_BG: Colour = [34, 16, 60];
pub(crate) const BORDER: Colour = [104, 64, 154];
pub(crate) const DIVIDER: Colour = [74, 44, 112];
pub(crate) const SHADOW: Colour = [8, 3, 16];
pub(crate) const WHITE: Colour = [255, 255, 255];
pub(crate) const PINK: Colour = [255, 86, 196];
pub(crate) const CYAN: Colour = [124, 226, 255];
pub(crate) const MINT: Colour = [104, 255, 190];
pub(crate) const AMBER: Colour = [255, 190, 110];
pub(crate) const CORAL: Colour = [255, 120, 150];
pub(crate) const TEXT: Colour = [240, 232, 255];
pub(crate) const LABEL: Colour = [206, 192, 232];
pub(crate) const MUTED: Colour = [166, 150, 196];
pub(crate) const SMALL_WHITE: Colour = [255, 255, 255];
pub(crate) const SMALL_LABEL: Colour = [216, 178, 232];
pub(crate) const SMALL_SHOWN: Colour = [255, 128, 214];

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(colour: Colour) -> f64 {
        let channel = |value: u8| {
            let v = f64::from(value) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * channel(colour[0]) + 0.7152 * channel(colour[1]) + 0.0722 * channel(colour[2])
    }

    fn contrast(a: Colour, b: Colour) -> f64 {
        let (la, lb) = (luminance(a), luminance(b));
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn indica_tokens_match_the_original_launcher_palette() {
        assert_eq!(IND_BG, [7, 4, 13]);
        assert_eq!(IND_RAIL, [10, 6, 18]);
        assert_eq!(IND_SURFACE, [26, 14, 38]);
        assert_eq!(IND_RAISED, [36, 20, 52]);
        assert_eq!(IND_DEEP, [46, 26, 68]);
        assert_eq!(IND_SHEET, [30, 17, 50]);
        assert_eq!(IND_INK, [244, 236, 255]);
        assert_eq!(IND_MUTED, [185, 168, 214]);
        assert_eq!(IND_FAINT, [138, 117, 173]);
        assert_eq!(IND_ACCENT, [180, 92, 255]);
        assert_eq!(IND_ACCENT_HOVER, [199, 125, 255]);
        assert_eq!(IND_ACCENT_INK, [7, 4, 13]);
        assert_eq!(IND_COPPER, [157, 107, 255]);
        assert_eq!(IND_BRASS, [216, 180, 254]);
        assert_eq!(IND_LEAF, [74, 222, 128]);
        assert_eq!(IND_AMBER, [251, 191, 36]);
        assert_eq!(IND_DANGER, [251, 113, 133]);
        // The old neon pink/cyan must not be part of the Indica F1/F10 token set.
        assert_ne!(IND_ACCENT, PINK);
        assert_ne!(IND_ACCENT_HOVER, CYAN);
    }

    #[test]
    fn indica_text_and_state_tokens_keep_aa_contrast_on_every_surface() {
        let surfaces = [IND_BG, IND_RAIL, IND_SURFACE, IND_RAISED, IND_DEEP, IND_SHEET];
        for surface in surfaces {
            for ink in [IND_INK, IND_MUTED, IND_BRASS, IND_LEAF, IND_AMBER, IND_DANGER, IND_ACCENT_HOVER] {
                let ratio = contrast(ink, surface);
                assert!(ratio >= 4.5, "{ink:?} on {surface:?}: {ratio:.2}:1");
            }
        }
        // Faint metadata tokens are only placed on the dark grounds/surfaces where they keep AA
        // (on IND_RAISED/IND_DEEP/IND_SHEET they measure 4.27/3.88/4.43:1, so the menu uses the
        // muted token there instead).
        for surface in [IND_BG, IND_RAIL, IND_SURFACE] {
            let ratio = contrast(IND_FAINT, surface);
            assert!(ratio >= 4.5, "IND_FAINT on {surface:?}: {ratio:.2}:1");
        }
        assert!(contrast(IND_FAINT, IND_SHEET) < 4.5, "IND_FAINT stays a ground/surface-only metadata token");
        // Dark ink on the primary orchid gradient stays well above AA at both stops.
        for fill in [IND_ACCENT, IND_ACCENT_HOVER] {
            let ratio = contrast(IND_ACCENT_INK, fill);
            assert!(ratio >= 4.5, "accent ink on {fill:?}: {ratio:.2}:1");
        }
    }

    #[test]
    fn indica_only_brand_titles_keep_tools_context_without_native_or_engine_branding() {
        assert_eq!(MENU_TITLE, "INDICA");
        assert_eq!(menu_title(), "INDICA");
        assert_eq!(tools_title(), "INDICA TOOLS");
        for visible in [menu_title(), tools_title()] {
            let lower = visible.to_ascii_lowercase();
            assert!(!lower.contains("native"), "{visible}");
            assert!(!lower.contains("darner"), "{visible}");
            assert!(!visible.contains("F10"), "F10 is a key hint, not brand text: {visible}");
        }
    }
}
