//! The FPS-only state of the F9 performance overlay: a single-line Indica Purple Haze rate box
//! (dark `IND_SURFACE` ground, violet `IND_ACCENT_HOVER` bar, `IND_INK` IBM Plex Mono text).
//! Its geometry, placement and FPS/FG text semantics are unchanged; F4 no longer toggles it.
use std::sync::Arc;

use super::super::Pane;
use super::draw::{Sheet, TextFace, border, layout_scale, s, scale_for, text_px};
use super::look;
use crate::panels::theme::{IND_ACCENT_HOVER, IND_EDGE, IND_INK, IND_SURFACE};
use crate::settings;

/// As it was painted last: from which text, for which picture, in which corner.
#[derive(Default)]
pub(in super::super) struct Line {
    before: Option<(String, [u32; 2], [bool; 2], Option<u32>, Arc<Pane>)>,
}

/// `frame`: milliseconds; `shown`: pictures a second, if some are generated.
fn said(frame: f32, shown: Option<u32>) -> String {
    let text = darner_core::i18n::text;
    let line = format!("{} {:.1}", text("hud.fps"), 1000.0 / frame.max(0.001));
    shown.map_or(line.clone(), |n| format!("{line}  {} {n}", text("hud.frame_generation")))
}

fn paint(text: &str, pct: u32) -> Result<([u32; 2], Vec<u32>), String> {
    let of = |base| s(base, layout_scale(pct));
    let layout = layout_scale(pct);
    let (room, high, pad, face) = (of(340), of(30), of(10), TextFace::mono(text_px(14, pct), 600));
    let wide = (Sheet::new([room, high])?.width_styled(text, face).max(0) as u32 + 2 * pad).min(room);
    let mut c = Sheet::new([wide, high])?;
    // Same box dimensions/padding/metrics as before; Indica Purple Haze rounded surface, violet bar and ink text.
    let radius = s(7, layout).max(4) as f32;
    c.rounded_panel([0.0, 0.0, wide as f32, high as f32], radius, IND_SURFACE, IND_EDGE, border(pct));
    let accent = s(3, layout).max(2);
    c.fill([0, 0], [accent, high], IND_ACCENT_HOVER);
    let text = c.fitted_styled(text, face, wide.saturating_sub(2 * pad) as i32);
    let text_y = high.saturating_sub(face.px) as i32 / 2;
    c.text_styled([pad as i32, text_y], text, face, IND_INK, 0, false);
    Ok(([wide, high], c.panel_texels(1.0, IND_SURFACE)))
}

impl Line {
    /// The box for a picture of this size. None: there is no frame yet, or it cannot be painted.
    pub(in super::super) fn pane(&mut self, frame: Option<f32>, shown: Option<u32>, picture: [u32; 2]) -> Option<Arc<Pane>> {
        let (text, look) = (said(frame?, shown), look::now());
        let corner = look.corner.unwrap_or([!settings::panel_left(), false]);
        if let Some((said, over, at, large, pane)) = &self.before
            && (said, over, at, large) == (&text, &picture, &corner, &look.percent)
        {
            return Some(pane.clone());
        }
        let pct = look.percent.unwrap_or_else(|| scale_for(picture[1]));
        let (size, texels) = match paint(&text, pct) {
            Ok(painted) => painted,
            Err(why) => {
                tracing::debug!("panels: the frame rate: {why}");
                return None;
            }
        };
        let margin = s(10, layout_scale(pct));
        let at = std::array::from_fn(|i| {
            let free = picture[i].saturating_sub(size[i]);
            if corner[i] { free.saturating_sub(margin) } else { margin.min(free) }
        });
        let pane = Arc::new(Pane { at, size, texels });
        self.before = Some((text, picture, corner, look.percent, pane.clone()));
        Some(pane)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_the_shown_pictures_with_frame_generation() {
        let plain = said(16.9, None);
        assert!(plain.ends_with(" 59.2"), "{plain}");
        let more = said(16.9, Some(118));
        assert!(more.starts_with(&plain) && more.ends_with(" 118"), "{more}");
    }

    #[test]
    fn fps_only_box_uses_indica_purple_haze_and_keeps_metrics() {
        let ([w, h], texels) = paint("60.0 FPS", 117).unwrap();
        assert_eq!(h, s(30, layout_scale(117)));
        assert!(w > 0);
        let part = |t: u32| [(t >> 16 & 255) as u8, (t >> 8 & 255) as u8, (t & 255) as u8];
        // Rounded corners are transparent; the card is IND_SURFACE with a violet accent bar and ink text.
        assert_eq!(texels[0] >> 24, 0, "top-left rounded corner is transparent");
        assert_eq!(texels[w as usize - 1] >> 24, 0, "top-right rounded corner is transparent");
        assert!(texels.iter().any(|&t| t >> 24 == 255 && part(t) == IND_SURFACE), "IND_SURFACE ground painted");
        assert!(texels.iter().any(|&t| t >> 24 == 255 && part(t) == IND_ACCENT_HOVER), "violet #C77DFF accent bar painted");
        assert!(texels.iter().any(|&t| t >> 24 == 255 && part(t) == IND_INK), "INK text painted");
        // No legacy pink/cyan rule, ground or text colour remains.
        for &t in &texels {
            let rgb = part(t);
            assert!(rgb != crate::panels::theme::PINK && rgb != crate::panels::theme::CYAN, "legacy colour {rgb:?} in FPS-only box");
        }
        // AA contrast: INK on IND_SURFACE >= 4.5, violet accent distinguishable from ground.
        let lum = |c: [u8; 3]| {
            let ch = |v: u8| {
                let v = f64::from(v) / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * ch(c[0]) + 0.7152 * ch(c[1]) + 0.0722 * ch(c[2])
        };
        let contrast = |a: [u8; 3], b: [u8; 3]| {
            let (la, lb) = (lum(a), lum(b));
            (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
        };
        assert!(contrast(IND_INK, IND_SURFACE) >= 4.5, "INK on IND_SURFACE contrast");
        assert!(contrast(IND_ACCENT_HOVER, IND_SURFACE) >= 4.5, "violet accent on IND_SURFACE contrast");
        // Same FG/FPS text semantics as before: width grows for the FG suffix up to the same room.
        let ([w_fg, h_fg], _) = paint(&said(16.9, Some(118)), 117).unwrap();
        assert_eq!(h_fg, h);
        assert!(w_fg > w);
    }

    #[test]
    fn preview_fps_only_box() {
        let Some(out) = std::env::var_os("OVERLAY_PREVIEW_OUT").map(std::path::PathBuf::from) else { return };
        std::fs::create_dir_all(&out).unwrap();
        let pct = scale_for(1440);
        let ([w, h], texels) = paint(&said(16.7, None), pct).unwrap();
        let margin = 24u32;
        let size = [w + 2 * margin, h + 2 * margin];
        let mut rgb = Vec::with_capacity((size[0] * size[1] * 3) as usize);
        for y in 0..size[1] {
            for x in 0..size[0] {
                let mut rgb_px = [70 + (x * 120 / size[0]) as u8, 110, 90 + (y * 100 / size[1]) as u8];
                if x >= margin && y >= margin && x < margin + w && y < margin + h {
                    let t = texels[((y - margin) * w + (x - margin)) as usize];
                    let alpha = t >> 24;
                    for (c, shift) in rgb_px.iter_mut().zip([16, 8, 0]) {
                        *c = ((u32::from(*c) * (255 - alpha) / 255) + (t >> shift & 255)).min(255) as u8;
                    }
                }
                rgb.extend(rgb_px);
            }
        }
        std::fs::write(out.join("fps-only-box-1440.png"), crate::render::pictures::png(size, &rgb)).unwrap();
    }
}
