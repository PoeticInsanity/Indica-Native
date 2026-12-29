//! Drawing for the F9 panels: the Indica dark-violet system (tokens from `design/tokens.json`), rounded panels,
//! IBM Plex typography and composite-alpha output.
//!
//! The small F4 frame-rate line still uses the legacy `theme` aliases and `ground`/`text`/`texels` path below so its
//! behaviour and metrics stay unchanged; F9 uses `indica` and the rounded/styled paths.
use std::ptr::null_mut;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::SIZE;
use windows_sys::Win32::Graphics::Gdi::*;

use super::super::page::Colour;
use super::super::paint::Canvas;

/// Indica dark-violet palette for F9 (from the launcher/overlay design tokens).
pub(super) mod indica {
    use super::Colour;
    /// Near-black/ink grounds: page `#07040D`, deep `#0A0612`, field `#120B1D`.
    pub const INK_GROUND: Colour = [7, 4, 13];
    pub const DEEP: Colour = [10, 6, 18];
    pub const FIELD: Colour = [18, 11, 29];
    /// Card/panel `#1A0E26`, raised surface `#241434`.
    pub const PANEL: Colour = [26, 14, 38];
    pub const RAISED: Colour = [36, 20, 52];
    /// Subtle `#F4ECFF` edge (~13% over panel) and hairlines.
    pub const EDGE: Colour = [54, 43, 66];
    pub const EDGE_STRONG: Colour = [74, 60, 92];
    pub const DIVIDER: Colour = [50, 38, 64];
    pub const GRAPH_BG: Colour = FIELD;
    pub const GRAPH_GRID: Colour = [38, 27, 52];
    /// Ink `#F4ECFF`, muted `#B9A8D6`, faint `#8A75AD`.
    pub const TEXT: Colour = [244, 236, 255];
    pub const MUTED: Colour = [185, 168, 214];
    pub const FAINT: Colour = [138, 117, 173];
    /// Orchid accent `#B45CFF`/`#C77DFF`, copper `#9D6BFF`, brass `#D8B4FE`.
    pub const ORCHID: Colour = [180, 92, 255];
    pub const ORCHID_BRIGHT: Colour = [199, 125, 255];
    pub const COPPER: Colour = [157, 107, 255];
    pub const BRASS: Colour = [216, 180, 254];
    /// Leaf `#4ADE80`, amber `#FBBF24`, danger `#FB7185`.
    pub const LEAF: Colour = [74, 222, 128];
    pub const AMBER: Colour = [251, 191, 36];
    pub const DANGER: Colour = [251, 113, 133];
    /// Shadow under small-panel text (near-black, never pure black).
    pub const SHADOW: Colour = INK_GROUND;
    pub const WHITE: Colour = TEXT;
}

/// Legacy Purple Haze aliases kept only for the F4 frame-rate line (`line.rs`). F9 never reads these.
#[allow(dead_code, reason = "legacy F4 line compatibility aliases; F9 uses indica")]
pub(super) mod theme {
    use super::Colour;
    use crate::panels::theme as shared;
    pub const BG: Colour = shared::BG;
    pub const BORDER: Colour = shared::BORDER;
    pub const DIVIDER: Colour = shared::DIVIDER;
    pub const GRAPH_BG: Colour = shared::GRAPH_BG;
    pub const PINK: Colour = shared::PINK;
    pub const CYAN: Colour = shared::CYAN;
    pub const MINT: Colour = shared::MINT;
    pub const AMBER: Colour = shared::AMBER;
    pub const CORAL: Colour = shared::CORAL;
    pub const TEXT: Colour = shared::TEXT;
    pub const LABEL: Colour = shared::LABEL;
    pub const MUTED: Colour = shared::MUTED;
    pub const SHADOW: Colour = shared::SHADOW;
}

/// The scale of a box in percent for a picture so many lines high.
pub(super) fn scale_for(height: u32) -> u32 {
    (height * 117 / 1080).clamp(95, 275)
}

/// `base` texels (at 100 %) at `pct` percent.
pub(super) const fn s(base: u32, pct: u32) -> u32 {
    (base * pct + 50) / 100
}

/// The smallest text that can still be read, and the scale below which the room for a text does not shrink any more.
const SMALLEST: u32 = 8;
const LEAST_LAYOUT: u32 = 73;

pub(super) fn text_px(base: u32, pct: u32) -> u32 {
    s(base, pct).max(SMALLEST)
}

pub(super) fn layout_scale(pct: u32) -> u32 {
    pct.max(LEAST_LAYOUT)
}

/// How thick a line is, and how far a text's shadow lies from it.
pub(super) fn border(pct: u32) -> u32 {
    if pct < 200 { 1 } else { pct / 100 }
}

pub(super) fn shadow(pct: u32) -> i32 {
    if pct < 220 { 1 } else { (pct / 110) as i32 }
}

pub(super) fn mix(a: Colour, b: Colour, t: f32) -> Colour {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * t).round() as u8)
}

pub(super) fn texel([r, g, b]: Colour) -> u32 {
    u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
}

fn from_texel(t: u32) -> Colour {
    [(t >> 16) as u8, (t >> 8) as u8, t as u8]
}

pub(super) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// How a F4 line text looks: its height in texels, and whether it is bold (legacy Consolas path).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Face(pub(super) u32, pub(super) bool);

/// How an F9 text looks: size in texels, GDI weight (400/500/600), sans or mono family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TextFace {
    pub(super) px: u32,
    pub(super) weight: u16,
    pub(super) mono: bool,
}

impl TextFace {
    pub(super) const fn sans(px: u32, weight: u16) -> Self {
        Self { px, weight, mono: false }
    }

    pub(super) const fn mono(px: u32, weight: u16) -> Self {
        Self { px, weight, mono: true }
    }
}

const FONT_SANS_REGULAR: &[u8] = include_bytes!("../../../assets/n3-f9/IBMPlexSans-Regular.ttf");
const FONT_SANS_MEDIUM: &[u8] = include_bytes!("../../../assets/n3-f9/IBMPlexSans-Medium.ttf");
const FONT_SANS_SEMIBOLD: &[u8] = include_bytes!("../../../assets/n3-f9/IBMPlexSans-SemiBold.ttf");
const FONT_MONO_REGULAR: &[u8] = include_bytes!("../../../assets/n3-f9/IBMPlexMono-Regular.ttf");
const FONT_MONO_MEDIUM: &[u8] = include_bytes!("../../../assets/n3-f9/IBMPlexMono-Medium.ttf");
const FONT_MONO_SEMIBOLD: &[u8] = include_bytes!("../../../assets/n3-f9/IBMPlexMono-SemiBold.ttf");

/// Registers the bundled OFL IBM Plex fonts for this process (once). Falls back to Segoe UI/Consolas if GDI
/// could not add them; the previews/tests use the embedded TTFs when available.
pub(super) fn ensure_indica_fonts() -> bool {
    static LOADED: OnceLock<bool> = OnceLock::new();
    *LOADED.get_or_init(|| {
        let mut all = true;
        for bytes in [FONT_SANS_REGULAR, FONT_SANS_MEDIUM, FONT_SANS_SEMIBOLD, FONT_MONO_REGULAR, FONT_MONO_MEDIUM, FONT_MONO_SEMIBOLD] {
            let mut added = 0u32;
            // SAFETY: the bytes are a static embedded TTF; GDI only reads them while the resource is registered.
            let handle = unsafe { AddFontMemResourceEx(bytes.as_ptr().cast(), bytes.len() as u32, null_mut(), &mut added) };
            if handle.is_null() || added == 0 {
                all = false;
            }
        }
        all
    })
}

pub(super) fn indica_family(mono: bool) -> &'static str {
    match (ensure_indica_fonts(), mono) {
        (true, false) => "IBM Plex Sans",
        (true, true) => "IBM Plex Mono",
        (false, false) => "Segoe UI",
        (false, true) => "Consolas",
    }
}

/// Coverage (0..1) of a pixel (sample point `x,y`) inside a rounded rectangle `[x0,y0,x1,y1]` with `radius`.
pub(super) fn rounded_coverage(x: f32, y: f32, rect: [f32; 4], radius: f32) -> f32 {
    let [x0, y0, x1, y1] = rect;
    if x1 <= x0 || y1 <= y0 {
        return 0.0;
    }
    let r = radius.clamp(0.0, (x1 - x0).min(y1 - y0) * 0.5);
    let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    let (qx, qy) = ((x - cx).abs() - ((x1 - x0) * 0.5 - r), (y - cy).abs() - ((y1 - y0) * 0.5 - r));
    let sdf = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
    (0.5 - sdf).clamp(0.0, 1.0)
}

/// Sample point test for the small Indica leaf mark: three purple leaves and a green stem. Returns
/// `(leaf, stem)` booleans for supersampling.
pub(super) fn leaf_sample(x: f32, y: f32, cx: f32, cy: f32, size: f32) -> (bool, bool) {
    let ellipse = |px: f32, py: f32, rx: f32, ry: f32, rot: f32| -> bool {
        let (dx, dy) = (x - px, y - py);
        let (sn, cs) = rot.sin_cos();
        let lx = dx * cs + dy * sn;
        let ly = -dx * sn + dy * cs;
        (lx / rx).powi(2) + (ly / ry).powi(2) <= 1.0
    };
    let leaf = ellipse(cx, cy - 0.12 * size, 0.21 * size, 0.50 * size, 0.0)
        || ellipse(cx - 0.27 * size, cy + 0.06 * size, 0.15 * size, 0.42 * size, -0.72)
        || ellipse(cx + 0.27 * size, cy + 0.06 * size, 0.15 * size, 0.42 * size, 0.72);
    let stem = (x - cx).abs() <= 0.055 * size && y >= cy + 0.12 * size && y <= cy + 0.66 * size;
    (leaf, stem)
}

fn shape_covers(x0: f32, y0: f32, w: u32, h: u32, f: impl Fn(f32, f32) -> f32) -> Vec<f32> {
    let mut out = vec![0.0; (w * h) as usize];
    for row in 0..h {
        for col in 0..w {
            let mut sum = 0.0;
            for sy in 0..2 {
                for sx in 0..2 {
                    sum += f(x0 + col as f32 + (sx as f32 + 0.5) * 0.5, y0 + row as f32 + (sy as f32 + 0.5) * 0.5);
                }
            }
            out[(row * w + col) as usize] = sum * 0.25;
        }
    }
    out
}

/// A box that is drawn.
pub(super) struct Sheet {
    canvas: Canvas,
    pub(super) size: [u32; 2],
    fonts: Vec<(Face, HFONT)>,
    styled_fonts: Vec<(TextFace, HFONT)>,
    /// Per-pixel alpha mask (0..255) for rounded F9 panels; None means every pixel is fully in the sheet.
    mask: Option<Vec<u8>>,
}

impl Sheet {
    pub(super) fn new(size: [u32; 2]) -> Result<Sheet, String> {
        ensure_indica_fonts();
        Ok(Sheet { canvas: Canvas::new(size.map(|n| n.max(1) as usize))?, size, fonts: Vec::new(), styled_fonts: Vec::new(), mask: None })
    }

    /// From one corner to before the other, as far as it lies in the box.
    pub(super) fn fill(&mut self, [x0, y0]: [u32; 2], [x1, y1]: [u32; 2], colour: Colour) {
        let [w, h] = self.size;
        let (x0, x1, y0, y1) = (x0.min(w) as usize, x1.min(w) as usize, y0.min(h) as usize, y1.min(h) as usize);
        if x0 < x1 && y0 < y1 {
            let t = texel(colour);
            self.canvas.texels().chunks_exact_mut(w as usize).take(y1).skip(y0).for_each(|row| row[x0..x1].fill(t));
        }
    }

    fn put(&mut self, x: u32, y: u32, colour: Colour, covers: f32) {
        if covers <= 0.0 || x >= self.size[0] || y >= self.size[1] {
            return;
        }
        let at = (y * self.size[0] + x) as usize;
        let old = from_texel(self.canvas.texels()[at]);
        let new = mix(old, colour, covers);
        self.canvas.texels()[at] = texel(new) | 0xff00_0000;
    }

    /// Rounded-rectangle coverage mask for the whole sheet: outside pixels become transparent in `panel_texels`.
    pub(super) fn rounded_mask(&mut self, rect: [f32; 4], radius: f32) {
        let [w, h] = self.size;
        let mut mask = vec![0u8; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let cov = rounded_coverage(x as f32 + 0.5, y as f32 + 0.5, rect, radius);
                mask[(y * w + x) as usize] = (cov * 255.0).round() as u8;
            }
        }
        self.mask = Some(mask);
    }

    /// Draws the outer rounded Indica panel: subtle edge hairline, panel ground and outer alpha mask.
    pub(super) fn rounded_panel(&mut self, rect: [f32; 4], radius: f32, base: Colour, edge: Colour, line: u32) {
        self.rounded_mask(rect, radius);
        let [x0, y0, x1, y1] = rect;
        self.fill([x0.floor().max(0.0) as u32, y0.floor().max(0.0) as u32], [x1.ceil() as u32, y1.ceil() as u32], edge);
        let l = line as f32;
        let inner = [x0 + l, y0 + l, (x1 - l).max(x0 + l), (y1 - l).max(y0 + l)];
        self.fill_rounded(inner, (radius - l).max(0.0), base);
    }

    /// Draws a filled rounded rectangle, anti-aliased over what is already there.
    pub(super) fn fill_rounded(&mut self, rect: [f32; 4], radius: f32, colour: Colour) {
        let [x0, y0] = [rect[0].floor().max(0.0) as u32, rect[1].floor().max(0.0) as u32];
        let [x1, y1] = [rect[2].ceil().min(self.size[0] as f32) as u32, rect[3].ceil().min(self.size[1] as f32) as u32];
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let cov = shape_covers(x0 as f32, y0 as f32, x1 - x0, y1 - y0, |x, y| rounded_coverage(x, y, rect, radius));
        for (i, c) in cov.into_iter().enumerate() {
            if c > 0.0 {
                let x = x0 + i as u32 % (x1 - x0);
                let y = y0 + i as u32 / (x1 - x0);
                self.put(x, y, colour, c);
            }
        }
    }

    /// The Indica leaf mark (three purple leaves, green stem), anti-aliased.
    pub(super) fn leaf(&mut self, [cx, cy]: [i32; 2], size: f32, leaf: Colour, stem: Colour) {
        let extent = (size * 1.1).ceil() as i32;
        let [x0, y0] = [(cx - extent).max(0) as u32, (cy - extent).max(0) as u32];
        let [x1, y1] = [(cx + extent).min(self.size[0] as i32).max(0) as u32, (cy + extent).min(self.size[1] as i32).max(0) as u32];
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let (w, h) = (x1 - x0, y1 - y0);
        let mut leaf_cov = vec![0.0f32; (w * h) as usize];
        let mut stem_cov = vec![0.0f32; (w * h) as usize];
        for row in 0..h {
            for col in 0..w {
                let (mut l, mut st) = (0, 0);
                for sy in 0..2 {
                    for sx in 0..2 {
                        let x = x0 as f32 + col as f32 + (sx as f32 + 0.5) * 0.5;
                        let y = y0 as f32 + row as f32 + (sy as f32 + 0.5) * 0.5;
                        let (l1, s1) = leaf_sample(x, y, cx as f32, cy as f32, size);
                        l += u8::from(l1);
                        st += u8::from(s1);
                    }
                }
                leaf_cov[(row * w + col) as usize] = f32::from(l) / 4.0;
                stem_cov[(row * w + col) as usize] = f32::from(st) / 4.0;
            }
        }
        for row in 0..h {
            for col in 0..w {
                let at = (row * w + col) as usize;
                self.put(x0 + col, y0 + row, leaf, leaf_cov[at]);
                self.put(x0 + col, y0 + row, stem, stem_cov[at]);
            }
        }
    }

    /// The box's ground, a line around it, and the coloured bar along its top (legacy F4 line only).
    pub(super) fn ground(&mut self, line: u32, bar: u32) {
        let [w, h] = self.size;
        self.fill([0, 0], [w, h], theme::BORDER);
        self.fill([line, line], [w.saturating_sub(line), h.saturating_sub(line)], theme::BG);
        let across: Vec<u32> = (0..w).map(|x| texel(mix(theme::PINK, theme::CYAN, x as f32 / w.saturating_sub(1).max(1) as f32))).collect();
        self.canvas.texels().chunks_exact_mut(w as usize).take(bar as usize).for_each(|row| row.copy_from_slice(&across));
    }

    /// Runs `with` while the letters of `face` are chosen.
    fn chosen<R>(&mut self, face: Face, with: impl FnOnce(HDC) -> R) -> R {
        let font = match self.fonts.iter().find(|f| f.0 == face) {
            Some(f) => f.1,
            None => {
                let name: Vec<u16> = wide("Consolas\0");
                let weight = if face.1 { FW_BOLD } else { FW_NORMAL } as i32;
                let family = u32::from(FIXED_PITCH | FF_MODERN);
                // SAFETY: a plain creation; the name ends with a nought.
                let font = unsafe { CreateFontW(-(face.0 as i32), 0, 0, 0, weight, 0, 0, 0, 0, 0, 0, ANTIALIASED_QUALITY as u32, family, name.as_ptr()) };
                self.fonts.push((face, font));
                font
            }
        };
        let dc = self.canvas.dc();
        // SAFETY: the canvas's own; the letters live as long as the sheet, and are not chosen any more after this.
        unsafe {
            let before = SelectObject(dc, font);
            let done = with(dc);
            SelectObject(dc, before);
            done
        }
    }

    /// Runs `with` while the Indica styled letters (IBM Plex) are chosen.
    fn chosen_styled<R>(&mut self, face: TextFace, with: impl FnOnce(HDC) -> R) -> R {
        let font = match self.styled_fonts.iter().find(|f| f.0 == face) {
            Some(f) => f.1,
            None => {
                let family = indica_family(face.mono);
                let name: Vec<u16> = wide(&format!("{family}\0"));
                let pitch = if face.mono { u32::from(FIXED_PITCH | FF_MODERN) } else { u32::from(VARIABLE_PITCH | FF_SWISS) };
                // SAFETY: a plain creation; the name ends with a nought.
                let font = unsafe {
                    CreateFontW(
                        -(face.px as i32),
                        0,
                        0,
                        0,
                        i32::from(face.weight),
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        ANTIALIASED_QUALITY as u32,
                        pitch,
                        name.as_ptr(),
                    )
                };
                self.styled_fonts.push((face, font));
                font
            }
        };
        let dc = self.canvas.dc();
        // SAFETY: the canvas's own; the letters live as long as the sheet, and are not chosen any more after this.
        unsafe {
            let before = SelectObject(dc, font);
            let done = with(dc);
            SelectObject(dc, before);
            done
        }
    }

    pub(super) fn width(&mut self, text: &str, face: Face) -> i32 {
        let text = wide(text);
        self.chosen(face, |dc| width(dc, &text))
    }

    /// As much of a text from its beginning as fits.
    pub(super) fn fitted<'a>(&mut self, text: &'a str, face: Face, room: i32) -> &'a str {
        let units = wide(text);
        let (mut fits, mut size) = (0, SIZE::default());
        // SAFETY: the text is as long as is said; there is room for the answers.
        self.chosen(face, |dc| unsafe { GetTextExtentExPointW(dc, units.as_ptr(), units.len() as i32, room.max(0), &mut fits, null_mut(), &mut size) });
        let mut left = fits.max(0) as usize;
        let end = text.char_indices().find(|(_, c)| {
            let fits = c.len_utf16() <= left;
            left = left.saturating_sub(c.len_utf16());
            !fits
        });
        &text[..end.map_or(text.len(), |(at, _)| at)]
    }

    /// A text with its upper left corner there, or (`from_right`) its upper right one, over a shadow so far away (0: none).
    pub(super) fn text(&mut self, [x, y]: [i32; 2], text: &str, face: Face, colour: Colour, shadow: i32, from_right: bool) {
        let text = wide(text);
        self.chosen(face, |dc| {
            let x = if from_right { x - width(dc, &text) } else { x };
            let put = |by: i32, [r, g, b]: Colour| {
                // SAFETY: the canvas's own; the text is as long as is said, and Windows draws nothing outside of the canvas.
                unsafe {
                    SetTextColor(dc, u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16);
                    TextOutW(dc, x + by, y + by, text.as_ptr(), text.len() as i32);
                }
            };
            if shadow > 0 {
                put(shadow, theme::SHADOW);
            }
            put(0, colour);
        });
    }

    pub(super) fn width_styled(&mut self, text: &str, face: TextFace) -> i32 {
        let text = wide(text);
        self.chosen_styled(face, |dc| width(dc, &text))
    }

    pub(super) fn fitted_styled<'a>(&mut self, text: &'a str, face: TextFace, room: i32) -> &'a str {
        let units = wide(text);
        let (mut fits, mut size) = (0, SIZE::default());
        // SAFETY: the text is as long as is said; there is room for the answers.
        self.chosen_styled(face, |dc| unsafe { GetTextExtentExPointW(dc, units.as_ptr(), units.len() as i32, room.max(0), &mut fits, null_mut(), &mut size) });
        let mut left = fits.max(0) as usize;
        let end = text.char_indices().find(|(_, c)| {
            let fits = c.len_utf16() <= left;
            left = left.saturating_sub(c.len_utf16());
            !fits
        });
        &text[..end.map_or(text.len(), |(at, _)| at)]
    }

    /// F9 styled text (IBM Plex Sans/Mono) with optional soft shadow (0: none).
    pub(super) fn text_styled(&mut self, [x, y]: [i32; 2], text: &str, face: TextFace, colour: Colour, shadow: i32, from_right: bool) {
        let text = wide(text);
        self.chosen_styled(face, |dc| {
            let x = if from_right { x - width(dc, &text) } else { x };
            let put = |by: i32, [r, g, b]: Colour| {
                // SAFETY: the canvas's own; the text is as long as is said, and Windows draws nothing outside of the canvas.
                unsafe {
                    SetTextColor(dc, u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16);
                    TextOutW(dc, x + by, y + by, text.as_ptr(), text.len() as i32);
                }
            };
            if shadow > 0 {
                put(shadow, indica::SHADOW);
            }
            put(0, colour);
        });
    }

    /// The box as [`super::Pane`] has it (legacy F4 path): all of it covers, but for its ground, which does so much (0 to 1).
    pub(super) fn texels(&mut self, ground: f32) -> Vec<u32> {
        let covers = (ground.clamp(0.0, 1.0) * 255.0).round() as u32;
        let part = |shift: u32, c: u8| (u32::from(c) * covers + 127) / 255 << shift;
        let [r, g, b] = theme::BG;
        let (plain, laid) = (texel(theme::BG), covers << 24 | part(16, r) | part(8, g) | part(0, b));
        self.canvas.texels().iter().map(|&t| if t & 0xff_ffff == plain { laid } else { t | 0xff00_0000 }).collect()
    }

    /// Final F9 texels: rounded-mask alpha, `ground` alpha on panel-base pixels, opaque content/chrome.
    pub(super) fn panel_texels(&mut self, ground: f32, base: Colour) -> Vec<u32> {
        let g = ground.clamp(0.0, 1.0);
        let plain = texel(base);
        let mask = self.mask.as_ref();
        let [w, h] = self.size;
        let mut out = Vec::with_capacity((w * h) as usize);
        for (i, &t) in self.canvas.texels().iter().enumerate() {
            let m = mask.map_or(255, |m| u32::from(m[i]));
            if m == 0 {
                out.push(0);
                continue;
            }
            let rgb = t & 0xff_ffff;
            let alpha = if rgb == plain { (m as f32 / 255.0 * g * 255.0).round() as u32 } else { m };
            out.push(alpha << 24 | rgb);
        }
        out
    }
}

/// How wide a text is in the letters chosen now.
pub(super) fn width(dc: HDC, text: &[u16]) -> i32 {
    let mut size = SIZE::default();
    // SAFETY: the text is as long as is said, and there is room for the answer.
    unsafe { GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32, &mut size) };
    size.cx
}

impl Drop for Sheet {
    fn drop(&mut self) {
        // SAFETY: made here, once each, and not chosen any more.
        self.fonts.iter().for_each(|&(_, font)| _ = unsafe { DeleteObject(font) });
        self.styled_fonts.iter().for_each(|&(_, font)| _ = unsafe { DeleteObject(font) });
    }
}
