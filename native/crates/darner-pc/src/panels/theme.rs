//! Shared Purple Haze palette and working menu titles for the F10 control center and F9/F3/F4 overlays.
//! One source for the box colours so the menu (`f1/overlay/dfont.rs`) and the overlay (`overlay/draw.rs`,
//! `overlay/small.rs`) cannot drift apart. Colours are sRGB, 0 to 255 each.

/// A colour as the canvas and overlay sheets use them.
pub(crate) type Colour = [u8; 3];
/// A colour as the menu font layer uses it.
pub(crate) type Rgb = (u8, u8, u8);

/// The working title approved for N3; no engine co-branding tagline on primary branding.
pub(crate) const MENU_TITLE: &str = "INDICA NATIVE";

/// The F10 control-center header: working title and primary key.
pub(crate) fn menu_title() -> String {
    format!("{MENU_TITLE}  -  F10")
}

/// The Tools page header: working title kept.
pub(crate) fn tools_title() -> String {
    format!("{MENU_TITLE} TOOLS")
}

/// Convert a palette colour for the tuple-based menu font layer.
pub(crate) const fn rgb(colour: Colour) -> Rgb {
    (colour[0], colour[1], colour[2])
}

/// Deep violet ground and surfaces.
pub(crate) const BG: Colour = [20, 10, 38];
pub(crate) const ROW_HI: Colour = [44, 22, 74];
pub(crate) const GRAPH_BG: Colour = [28, 14, 52];
pub(crate) const MENU_BG: Colour = [34, 16, 60];
/// Frame, dividers and shadows (decorative; not used for text).
pub(crate) const BORDER: Colour = [104, 64, 154];
pub(crate) const DIVIDER: Colour = [74, 44, 112];
pub(crate) const SHADOW: Colour = [8, 3, 16];
pub(crate) const WHITE: Colour = [255, 255, 255];
/// Magenta-haze primary accent and cool haze secondary accent.
pub(crate) const PINK: Colour = [255, 86, 196];
pub(crate) const CYAN: Colour = [124, 226, 255];
/// On/live, notes, and warnings.
pub(crate) const MINT: Colour = [104, 255, 190];
pub(crate) const AMBER: Colour = [255, 190, 110];
pub(crate) const CORAL: Colour = [255, 120, 150];
/// Text, labels, and less important text.
pub(crate) const TEXT: Colour = [240, 232, 255];
pub(crate) const LABEL: Colour = [206, 192, 232];
pub(crate) const MUTED: Colour = [166, 150, 196];
/// The F9 small panel's text tokens (the shade behind them stays user-selectable).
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

    /// The same selectable shades as `overlay/look.rs::COLOURS` (corners top-left, top-right, bottom-left, bottom-right).
    const SMALL_SHADES: [[[u8; 3]; 4]; 10] = [
        [[0, 0, 0], [22, 22, 26], [0, 0, 0], [8, 8, 10]],
        [[90, 46, 99], [146, 77, 138], [69, 36, 86], [91, 37, 101]],
        [[38, 40, 44], [62, 65, 70], [30, 32, 35], [44, 46, 50]],
        [[14, 24, 58], [32, 52, 104], [10, 18, 44], [18, 30, 70]],
        [[8, 50, 60], [18, 88, 100], [6, 38, 46], [10, 58, 68]],
        [[16, 52, 30], [34, 90, 52], [12, 40, 22], [20, 58, 34]],
        [[76, 14, 30], [124, 30, 52], [58, 10, 22], [86, 18, 34]],
        [[52, 26, 96], [90, 52, 150], [40, 18, 76], [60, 30, 106]],
        [[64, 40, 22], [104, 70, 42], [50, 30, 16], [72, 46, 26]],
        [[10, 12, 30], [26, 30, 64], [6, 8, 22], [14, 16, 38]],
    ];

    #[test]
    fn purple_haze_text_and_accents_keep_aa_contrast_on_every_surface() {
        for surface in [BG, ROW_HI, MENU_BG, GRAPH_BG] {
            for ink in [TEXT, LABEL, MUTED, PINK, CYAN, MINT, AMBER, CORAL] {
                let ratio = contrast(ink, surface);
                assert!(ratio >= 4.5, "{ink:?} on {surface:?}: {ratio:.2}:1");
            }
        }
    }

    #[test]
    fn small_panel_tokens_keep_aa_contrast_on_the_default_half_shade() {
        // The default shade strength is 0.9 * panel_opacity (0.5), i.e. 0.45; using 0.5 here is conservative.
        for ink_name in ["SMALL_WHITE", "SMALL_LABEL", "SMALL_SHOWN"] {
            let ink = match ink_name {
                "SMALL_WHITE" => SMALL_WHITE,
                "SMALL_LABEL" => SMALL_LABEL,
                _ => SMALL_SHOWN,
            };
            for corners in SMALL_SHADES {
                for corner in corners {
                    let under = corner.map(|value| (f32::from(value) * 0.5).round() as u8);
                    let ratio = contrast(ink, under);
                    assert!(ratio >= 4.5, "{ink_name} on {under:?}: {ratio:.2}:1");
                }
            }
        }
    }

    #[test]
    fn approved_titles_keep_the_working_name_and_f10_without_an_engine_tagline() {
        assert_eq!(MENU_TITLE, "INDICA NATIVE");
        assert_eq!(menu_title(), "INDICA NATIVE  -  F10");
        assert_eq!(tools_title(), "INDICA NATIVE TOOLS");
        assert!(!menu_title().to_ascii_lowercase().contains("darner"));
        assert!(!tools_title().to_ascii_lowercase().contains("darner"));
    }
}
