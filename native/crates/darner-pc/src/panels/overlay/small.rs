//! The small F9 panel: a rounded Indica dark-violet card with the leaf mark, a large FPS figure and clearly stepped
//! units (FPS, ms, 1% low, optional FG value) in IBM Plex. Visibility, shade choice and text semantics are preserved.
use windows_sys::Win32::Graphics::Gdi::*;

use super::super::page::Colour;
use super::super::paint::Canvas;
use super::draw::{ensure_indica_fonts, indica, indica_family, leaf_sample, mix, rounded_coverage, wide, width};

/// It is laid out for a screen so many lines high.
const LINES: f32 = 941.0;
/// Base panel height and horizontal padding at the base scale.
const PANEL_H: f32 = 50.0;
const PAD_L: f32 = 14.0;
const PAD_R: f32 = 15.0;
const MARK_W: f32 = 17.0;
const MARK_GAP: f32 = 9.0;

/// What it says.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Said {
    words: Vec<(String, Kind)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Figure,
    /// ... of the pictures a second with generated ones.
    Shown,
    Label,
    /// A label its figure follows.
    Before,
}

impl Said {
    /// `frame`, `slow`: milliseconds; `shown`: pictures a second, if some are generated; `detail`: more than how fast it is.
    pub(super) fn of(frame: Option<f32>, slow: Option<f32>, shown: Option<u32>, detail: bool) -> Said {
        let rate = |ms: f32| format!("{:.0}", 1000.0 / ms.max(0.001));
        let mut words = vec![(frame.map_or("-".into(), rate), Kind::Figure), ("FPS".into(), Kind::Label)];
        if let Some(n) = shown {
            words.extend([("FG".into(), Kind::Before), (n.to_string(), Kind::Shown)]);
        }
        if let Some(ms) = frame.filter(|_| detail) {
            words.extend([(format!("{ms:.1}"), Kind::Figure), ("ms".into(), Kind::Label)]);
        }
        if let Some(ms) = slow.filter(|_| detail) {
            words.extend([("1%".into(), Kind::Before), (rate(ms), Kind::Figure)]);
        }
        Said { words }
    }

    /// Its size and texels for a picture so many lines high, `scale` times as large as usual. The shade: how strong it is, and its colours at the
    /// corners (top left, top right, bottom left, bottom right). The chosen shade tints the Indica dark-violet card so every option stays
    /// readable; the default ("black") is Indica's own dark/violet.
    pub(super) fn paint(&self, pen: &mut Pen, height: u32, scale: f32, strength: f32, colours: &[Colour; 4]) -> ([u32; 2], Vec<u32>) {
        let k = (height as f32 / LINES).max(0.5) * scale;
        // Measure every word first (masks are in output pixels), keeping the hierarchy: big FPS, then detail figures.
        let mut measured: Vec<(String, Kind, f32, u16, bool, Colour, Mask)> = Vec::new();
        for (i, (text, kind)) in self.words.iter().enumerate() {
            let (size, weight, mono, colour) = match (*kind, i, text.as_str()) {
                (Kind::Figure, 0, _) => (27.0, 600, true, indica::TEXT),
                (Kind::Shown, _, _) => (15.0, 600, true, indica::ORCHID_BRIGHT),
                (Kind::Figure, _, _) => (15.0, 500, true, indica::TEXT),
                (Kind::Label, 1, _) => (10.0, 600, true, indica::MUTED),
                (Kind::Label, _, _) => (10.0, 500, false, indica::MUTED),
                (Kind::Before, _, _) => (10.0, 500, true, indica::MUTED),
            };
            let mask = pen.write(text, size * k, mono, weight);
            measured.push((text.clone(), *kind, size, weight, mono, colour, mask));
        }
        let gap_before = |i: usize, prev: Option<Kind>, kind: Kind| -> f32 {
            if i == 0 {
                0.0
            } else if i == 1 {
                5.0
            } else if i == 2 {
                14.0 // separator between the hero FPS group and the detail group
            } else {
                match (prev, kind) {
                    (Some(Kind::Before), _) => 4.0,
                    (Some(Kind::Figure), Kind::Label) => 4.0,
                    (Some(Kind::Label), Kind::Before) => 12.0,
                    (Some(Kind::Shown), Kind::Figure) => 12.0,
                    _ => 5.0,
                }
            }
        };
        let mut x = PAD_L + MARK_W + MARK_GAP;
        let mut placed: Vec<(i32, i32, Mask, Colour, f32, Kind)> = Vec::new();
        let mut separator_x: Option<f32> = None;
        for (i, (text, kind, size, _weight, _mono, colour, mask)) in measured.into_iter().enumerate() {
            let gap = gap_before(i, i.checked_sub(1).map(|j| self.words[j].1), kind);
            x += gap;
            if i == 2 && self.words.len() > 2 {
                separator_x = Some((x - gap * 0.5) * k);
            }
            placed.push(((x * k).round() as i32, 0, mask, colour, size * k, kind));
            x += placed.last().unwrap().2.size[0] as f32 / k;
            let _ = (text, kind);
        }
        let panel_w = ((x + PAD_R) * k).ceil() as u32;
        let panel_h = (PANEL_H * k).ceil() as u32;
        let mut laid = Laid { size: [panel_w.max(1), panel_h.max(1)], texels: vec![[0; 4]; (panel_w.max(1) * panel_h.max(1)) as usize] };

        // Rounded Indica card: gradient tinted toward the selected shade, subtle edge hairline, alpha follows shade strength
        // (0 stays fully transparent, preserving the opacity option).
        let panel_alpha = (strength * 1.55).clamp(0.0, 1.0);
        let radius = 14.0 * k;
        let line = (1.15 * k).max(1.0);
        let rect = [0.0, 0.0, panel_w as f32, panel_h as f32];
        let inner_rect = [line, line, (panel_w as f32 - line).max(line), (panel_h as f32 - line).max(line)];
        for y in 0..panel_h {
            for xx in 0..panel_w {
                let mut outer_cov = 0.0;
                let mut inner_cov = 0.0;
                for sy in 0..2 {
                    for sx in 0..2 {
                        let px = xx as f32 + (sx as f32 + 0.5) * 0.5;
                        let py = y as f32 + (sy as f32 + 0.5) * 0.5;
                        outer_cov += rounded_coverage(px, py, rect, radius);
                        inner_cov += rounded_coverage(px, py, inner_rect, (radius - line).max(0.0));
                    }
                }
                let (outer_cov, inner_cov) = (outer_cov / 4.0, inner_cov / 4.0);
                if outer_cov <= 0.0 {
                    continue;
                }
                let (u, v) = (xx as f32 / (panel_w.max(2) - 1) as f32, y as f32 / (panel_h.max(2) - 1) as f32);
                let top = mix(colours[0], colours[1], u);
                let bottom = mix(colours[2], colours[3], u);
                let gradient = mix(top, bottom, v);
                let base = mix(indica::PANEL, gradient, 0.58);
                laid.blend(xx as i32, y as i32, base, outer_cov * panel_alpha);
                let edge_cov = (outer_cov - inner_cov).clamp(0.0, 1.0);
                if edge_cov > 0.0 {
                    laid.blend(xx as i32, y as i32, mix(base, indica::TEXT, 0.14), edge_cov * panel_alpha);
                }
            }
        }

        // Indica leaf mark (purple leaves, green stem) at the left.
        let mark_cx = (PAD_L + MARK_W * 0.5) * k;
        let mark_cy = panel_h as f32 * 0.5;
        let mark_size = 16.0 * k;
        if panel_alpha > 0.0 && k > 0.0 {
            let [mx0, my0] = [(mark_cx - mark_size * 1.05).max(0.0) as i32, (mark_cy - mark_size * 1.1).max(0.0) as i32];
            let [mx1, my1] = [(mark_cx + mark_size * 1.05).min(panel_w as f32 - 1.0) as i32, (mark_cy + mark_size * 1.1).min(panel_h as f32 - 1.0) as i32];
            for py in my0..=my1 {
                for px in mx0..=mx1 {
                    let (mut l, mut st) = (0.0, 0.0);
                    for sy in 0..2 {
                        for sx in 0..2 {
                            let (l1, s1) = leaf_sample(px as f32 + (sx as f32 + 0.5) * 0.5, py as f32 + (sy as f32 + 0.5) * 0.5, mark_cx, mark_cy, mark_size);
                            if l1 {
                                l += 0.25;
                            }
                            if s1 {
                                st += 0.25;
                            }
                        }
                    }
                    laid.blend(px, py, indica::ORCHID_BRIGHT, l * panel_alpha);
                    laid.blend(px, py, indica::LEAF, st * panel_alpha);
                }
            }
        }

        // Subtle separator between the FPS hero group and the detail readouts.
        if let Some(sep) = separator_x && panel_alpha > 0.0 {
            let sx = sep.round() as i32;
            let sw = (1.2 * k).round().max(1.0) as i32;
            let (y0, y1) = ((panel_h as f32 * 0.25) as i32, (panel_h as f32 * 0.75) as i32);
            for py in y0..=y1 {
                for dx in 0..sw {
                    laid.blend(sx + dx, py, mix(indica::PANEL, indica::TEXT, 0.16), 0.9 * panel_alpha);
                }
            }
        }

        // Place the text masks vertically centred in the card.
        for (at_x, _at_y, mask, colour, size_px, kind) in placed {
            let at = [at_x, ((panel_h as i32 - mask.size[1] as i32) / 2).max(0)];
            let off = ((size_px / 14.0).round().max(1.0)) as i32;
            // A subtle Indica-ink halo keeps the text legible over bright game imagery.
            let halo = indica::SHADOW;
            for (by, covers) in [
                ([off, off], 0.75),
                ([off, 0], 0.5),
                ([0, off], 0.5),
                ([-off, 0], 0.3),
                ([0, -off], 0.3),
            ] {
                laid.put([at[0] + by[0], at[1] + by[1]], &mask, halo, covers);
            }
            let _ = kind;
            laid.put(at, &mask, colour, 1.0);
        }
        (laid.size, laid.texels.iter().map(|&[r, g, b, a]| u32::from_be_bytes([a, r, g, b])).collect())
    }
}

/// Texels: red, green, blue, all multiplied by the fourth, how much they cover.
struct Laid {
    size: [u32; 2],
    texels: Vec<[u8; 4]>,
}

impl Laid {
    fn blend(&mut self, x: i32, y: i32, [r, g, b]: Colour, alpha: f32) {
        if alpha <= 0.0 || x < 0 || y < 0 || x >= self.size[0] as i32 || y >= self.size[1] as i32 {
            return;
        }
        let sa = alpha.min(1.0);
        let texel = &mut self.texels[y as usize * self.size[0] as usize + x as usize];
        let da = f32::from(texel[3]) / 255.0;
        let oa = sa + da * (1.0 - sa);
        if oa <= 0.0 {
            return;
        }
        for (old, new) in texel.iter_mut().zip([r, g, b, 255]) {
            *old = ((f32::from(new) * sa + f32::from(*old) * da * (1.0 - sa)) / oa).round() as u8;
        }
        texel[3] = (oa * 255.0).round() as u8;
    }

    fn put(&mut self, at: [i32; 2], mask: &Mask, colour: Colour, covers: f32) {
        for (i, &m) in mask.covers.iter().enumerate().filter(|(_, m)| **m > 0) {
            let [x, y] = [at[0] + (i as u32 % mask.size[0]) as i32, at[1] + (i as u32 / mask.size[0]) as i32];
            self.blend(x, y, colour, covers * f32::from(m) / 255.0);
        }
    }
}

/// How much a text covers of each texel (0 to 255).
struct Mask {
    size: [u32; 2],
    covers: Vec<u8>,
}

/// Draws words larger than they are wanted and makes them smaller: Windows fits small letters to the texels, which leaves holes in words.
pub(super) struct Pen(Canvas);

impl Pen {
    const ROOM: [u32; 2] = [4096, 512];

    pub(super) fn new() -> Result<Pen, String> {
        ensure_indica_fonts();
        Ok(Pen(Canvas::new(Self::ROOM.map(|n| n as usize))?))
    }

    fn write(&mut self, text: &str, size: f32, mono: bool, weight: u16) -> Mask {
        let size = size.round().max(1.0) as u32;
        let times = (Self::ROOM[1] / (size * 2)).clamp(1, 4);
        let family = indica_family(mono);
        let (name, text) = (wide(&format!("{family}\0")), wide(text));
        self.0.texels().fill(0);
        let dc = self.0.dc();
        // SAFETY: the canvas's own; the letters are made and let go here; texts are as long as is said, or end with a nought.
        let wide = unsafe {
            let (set, precision, clip) = (DEFAULT_CHARSET as u32, OUT_TT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32);
            let pitch = if mono { u32::from(FIXED_PITCH | FF_MODERN) } else { u32::from(VARIABLE_PITCH | FF_SWISS) };
            let font = CreateFontW(-((size * times) as i32), 0, 0, 0, i32::from(weight), 0, 0, 0, set, precision, clip, ANTIALIASED_QUALITY as u32, pitch, name.as_ptr());
            let before = SelectObject(dc, font);
            SetTextColor(dc, 0xff_ffff);
            TextOutW(dc, 0, 0, text.as_ptr(), text.len() as i32);
            let wide = width(dc, &text);
            SelectObject(dc, before);
            DeleteObject(font);
            wide.max(1) as u32
        };
        // (A little room for what reaches beyond the text's own.)
        let [w, h] = [(wide.div_ceil(times) + 4).min(Self::ROOM[0] / times), (size * 3 / 2).min(Self::ROOM[1] / times)];
        let mut sums = vec![0u32; (w * h) as usize];
        for (y, row) in self.0.texels().chunks_exact(Self::ROOM[0] as usize).take((h * times) as usize).enumerate() {
            for (x, &t) in row[..(w * times) as usize].iter().enumerate() {
                let covers = (t & 255).max(t >> 8 & 255).max(t >> 16 & 255);
                sums[y / times as usize * w as usize + x / times as usize] += covers;
            }
        }
        // (Thin strokes made smaller look faint: they are lifted a little.)
        let lifted = |sum: u32| ((sum as f32 / (times * times * 255) as f32).powf(0.8) * 255.0).round() as u8;
        Mask { size: [w, h], covers: sums.into_iter().map(lifted).collect() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_what_is_known() {
        let words = |said: Said| said.words.into_iter().map(|w| w.0).collect::<Vec<_>>().join(" ");
        assert_eq!(words(Said::of(Some(16.7), Some(20.0), None, true)), "60 FPS 16.7 ms 1% 50");
        assert_eq!(words(Said::of(Some(16.7), None, Some(118), true)), "60 FPS FG 118 16.7 ms");
        assert_eq!(words(Said::of(Some(16.7), Some(20.0), None, false)), "60 FPS");
        assert_eq!(words(Said::of(None, None, None, true)), "- FPS");
    }

    #[test]
    fn the_small_panel_uses_indica_tokens_not_legacy_pink() {
        assert_eq!(indica::TEXT, [244, 236, 255]);
        assert_eq!(indica::MUTED, [185, 168, 214]);
        assert_eq!(indica::ORCHID_BRIGHT, [199, 125, 255]);
        assert_eq!(indica::LEAF, [74, 222, 128]);
        assert_ne!(indica::ORCHID_BRIGHT, crate::panels::theme::SMALL_SHOWN);
        assert_ne!(indica::MUTED, crate::panels::theme::SMALL_LABEL);
    }

    #[test]
    fn its_panel_is_rounded_indica_with_legible_text_and_alpha_strength() {
        let said = Said::of(Some(16.7), Some(20.0), None, true);
        let mut pen = Pen::new().unwrap();
        let colours = [[10, 6, 18], [26, 14, 38], [18, 11, 29], [7, 4, 13]];
        let ([w, h], texels) = said.paint(&mut pen, 1080, 1.0, 0.45, &colours);
        assert_eq!(texels.len(), (w * h) as usize);
        assert!(h >= 55 && h <= 65, "small panel height {h}");
        // Rounded corners are transparent; interior is dark violet and legible.
        assert_eq!(texels[0] >> 24, 0);
        assert_eq!(texels[w as usize - 1] >> 24, 0);
        let mid = texels[(h as usize / 2) * w as usize + (w as usize - 6)];
        assert!(mid >> 24 > 100, "panel alpha at default strength: {mid:#x}");
        let [r, g, b] = [mid >> 16 & 255, mid >> 8 & 255, mid & 255];
        assert!(b >= r && b >= g && r < 90, "expected dark violet panel, got {:?}", [r, g, b]);
        // Text mask paints bright ink pixels and accent/orchid/leaf pixels.
        assert!(texels.iter().any(|&t| t >> 24 == 255 && (t >> 16 & 255) > 210 && (t >> 8 & 255) > 200), "missing bright ink text");
        // Opacity 0 hides the card shade (background/accent) while text/halo remain; strength 1 is more opaque than default.
        let (_, clear) = said.paint(&mut pen, 1080, 1.0, 0.0, &colours);
        assert_eq!(clear[(h as usize / 2) * w as usize + (w as usize - 6)] >> 24, 0, "zero strength must hide the panel shade");
        assert!(clear.iter().any(|&t| t >> 24 > 0), "text stays visible when the shade is off");
        let (_, strong) = said.paint(&mut pen, 1080, 1.0, 1.0, &colours);
        let alpha_sum = |of: &[u32]| of.iter().map(|&t| t >> 24).sum::<u32>();
        assert!(alpha_sum(&strong) > alpha_sum(&texels));
        let (large, _) = said.paint(&mut pen, 1080, 2.0, 0.45, &colours);
        assert!(large[1] > h);
    }
}
