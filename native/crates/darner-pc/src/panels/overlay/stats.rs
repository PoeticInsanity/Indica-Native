//! The whole F9 panel: an Indica dark-violet rounded card with IBM Plex typography, a hero FPS readout, grouped
//! metric rows with subtle section dividers, rounded graph cards with distinguishable Indica traces, and component
//! bars with readable labels. Rows, metrics and values keep the same meaning as before.
use super::super::page::Colour;
use super::draw::{Sheet, TextFace, border, indica, layout_scale, mix, s, text_px};

pub(super) const GRAPHS: usize = 4;
/// Samples across a graph, the newest on the right.
pub(super) const HISTORY: usize = 240;
const GRAPH_LOOKS: [(&str, Colour); GRAPHS] = [
    ("FPS/60", indica::ORCHID_BRIGHT),
    ("CPU", indica::BRASS),
    ("RAM", indica::AMBER),
    ("VRAM", indica::LEAF),
];
/// The ground of a bar beyond its mark (dark danger tint, never neon pink).
const OVER_BG: Colour = [60, 29, 48];
const WIDTH: u32 = 360;
/// The short name of the small parts together.
pub(super) const OTHER: &str = "OTH";

/// A part of a bar: its short name and its whole one, how much it is, and its colour.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Piece {
    pub(super) short: &'static str,
    pub(super) name: &'static str,
    pub(super) amount: u64,
    pub(super) colour: Colour,
}

/// The largest first; those below `least` together at the end.
pub(super) fn largest_first(all: &[Piece], least: u64) -> Vec<Piece> {
    let (mut out, small): (Vec<_>, Vec<_>) = all.iter().cloned().partition(|p| p.amount >= least);
    out.sort_by_key(|p| std::cmp::Reverse(p.amount));
    let amount = small.iter().map(|p| p.amount).sum();
    if amount > 0 {
        out.push(Piece { short: OTHER, name: "", amount, colour: indica::MUTED });
    }
    out
}

/// Where the parts of a bar lie: a texel each at least, and none beyond the end.
fn spans(pieces: &[Piece], whole: u64, from: u32, to: u32) -> Vec<(u32, u32)> {
    let (across, whole, mut at) = (u64::from(to.saturating_sub(from)), whole.max(1), from);
    let mut span = |p: &Piece| {
        let end = (at + ((p.amount * across + whole / 2) / whole).max(1) as u32).min(to);
        (at < end).then(|| (std::mem::replace(&mut at, end), end))
    };
    pieces.iter().map_while(&mut span).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Row {
    /// A name and its number; `small`: what matters less.
    Metric { label: &'static str, value: String, colour: Colour, bold: bool, small: bool },
    Line(String),
    Divider,
    /// Parts side by side over `whole`, with a line at `mark`; `over`: what lies beyond that is too much.
    Bar { name: &'static str, pieces: Vec<Piece>, whole: u64, mark: u64, over: bool },
}

pub(super) fn metric(label: &'static str, value: String, colour: Colour) -> Row {
    Row::Metric { label, value, colour, bold: false, small: false }
}

pub(super) fn strong(label: &'static str, value: String, colour: Colour) -> Row {
    Row::Metric { label, value, colour, bold: true, small: false }
}

pub(super) fn small(label: &'static str, value: String, colour: Colour) -> Row {
    Row::Metric { label, value, colour, bold: false, small: true }
}

/// All that is on it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Stats {
    pub(super) rows: Vec<Row>,
    /// The samples of each graph, the oldest first, 0 to 1.
    pub(super) graphs: Option<[Vec<f32>; GRAPHS]>,
    pub(super) below: Vec<Row>,
}

/// Its measures at a scale, in texels.
struct Measures {
    pct: u32,
    pad: u32,
    top: u32,
    bottom: u32,
    step: u32,
    small_step: u32,
    line_step: u32,
    hero: u32,
    /// The room of a line between two parts, and how far down in it the line is.
    divider: u32,
    divider_at: u32,
    graph: u32,
    gap: u32,
}

impl Measures {
    fn of(pct: u32) -> Measures {
        let of = |base| s(base, layout_scale(pct));
        Measures {
            pct,
            pad: of(18),
            top: of(15),
            bottom: of(12),
            step: of(16),
            small_step: of(13),
            line_step: of(14),
            hero: of(38),
            divider: of(9),
            divider_at: of(3),
            graph: of(18),
            gap: of(4),
        }
    }

    fn is_hero(row: &Row) -> bool {
        matches!(row, Row::Metric { label: "FPS", bold: true, small: false, .. })
    }

    fn step(&self, row: &Row) -> u32 {
        if Self::is_hero(row) {
            return self.hero;
        }
        match row {
            Row::Metric { small: false, .. } => self.step,
            Row::Metric { small: true, .. } => self.small_step,
            Row::Line(_) => self.line_step,
            Row::Divider => self.divider,
            Row::Bar { .. } => self.graph + self.gap,
        }
    }
}

/// Its size at a scale.
fn size(of: &Stats, pct: u32) -> [u32; 2] {
    let m = Measures::of(pct);
    let rows = |rows: &[Row]| rows.iter().map(|r| m.step(r)).sum::<u32>();
    let more = of.graphs.is_some() || !of.below.is_empty();
    let line = if more && !of.rows.is_empty() { m.divider } else { 0 };
    let graphs = if of.graphs.is_some() { GRAPHS as u32 * (m.graph + m.gap) - if of.below.is_empty() { m.gap } else { 0 } } else { 0 };
    [s(WIDTH, layout_scale(pct)), m.top + rows(&of.rows) + line + graphs + rows(&of.below) + m.bottom]
}

/// The scale and what of the panel there is room for: one the player wants larger than usual (`usual`, `wanted`: percent) is made smaller until it
/// fits, down to the usual one. After that what is lowest goes first: the rows below the graphs, the graphs, the rows.
pub(super) fn fit(of: &mut Stats, usual: u32, wanted: u32, room: [u32; 2]) -> u32 {
    let fits = |of: &Stats, pct| size(of, pct).iter().zip(room).all(|(&n, room)| n <= room);
    let mut pct = wanted;
    while pct > usual && !fits(of, pct) {
        pct = (pct - pct / 20).max(usual);
    }
    while size(of, pct)[1] > room[1] {
        if of.below.pop().is_some() || of.graphs.take().is_some() {
            continue;
        }
        if of.rows.pop().is_none() {
            break;
        }
        while of.rows.last() == Some(&Row::Divider) {
            of.rows.pop();
        }
    }
    pct
}

/// A dark rounded field/card with a subtle Indica edge hairline.
fn field(c: &mut Sheet, rect: [f32; 4], radius: f32, fill: Colour, line: u32) {
    let edge = mix(fill, indica::TEXT, 0.13);
    c.fill_rounded(rect, radius, edge);
    let l = line as f32;
    let inner = [rect[0] + l, rect[1] + l, (rect[2] - l).max(rect[0] + l), (rect[3] - l).max(rect[1] + l)];
    c.fill_rounded(inner, (radius - l).max(0.0), fill);
}

fn ink_on(colour: Colour) -> Colour {
    let luma = 0.299 * f32::from(colour[0]) + 0.587 * f32::from(colour[1]) + 0.114 * f32::from(colour[2]);
    if luma >= 118.0 { indica::INK_GROUND } else { indica::TEXT }
}

/// It as texels; `ground`: how much its ground covers.
pub(super) fn paint(of: &Stats, pct: u32, ground: f32) -> Result<([u32; 2], Vec<u32>), String> {
    let size = size(of, pct);
    let (m, w, line) = (Measures::of(pct), size[0], border(pct));
    let layout = layout_scale(pct);
    let mut c = Sheet::new(size)?;
    let radius = s(20, layout) as f32;
    c.rounded_panel([0.0, 0.0, w as f32, size[1] as f32], radius, indica::PANEL, indica::EDGE, line);
    let mut y = m.top;
    for row in &of.rows {
        draw(&mut c, row, y, &m);
        y += m.step(row);
    }
    if (of.graphs.is_some() || !of.below.is_empty()) && !of.rows.is_empty() {
        draw(&mut c, &Row::Divider, y, &m);
        y += m.divider;
    }
    let (x0, x1) = (m.pad, w - m.pad);
    let graph_radius = s(6, layout) as f32;
    for (samples, (name, colour)) in of.graphs.iter().flatten().zip(GRAPH_LOOKS) {
        let rect = [x0 as f32, y as f32, x1 as f32, (y + m.graph) as f32];
        field(&mut c, rect, graph_radius, indica::GRAPH_BG, line);
        let low = (y + m.graph - s(2, layout)).max(y + 1);
        let inner_top = y + s(2, layout);
        let (gx0, gx1) = (x0 + s(2, layout), x1 - s(2, layout));
        let span = gx1.saturating_sub(gx0);
        if span > 0 && low > inner_top {
            // Subtle horizontal guides.
            let guide = mix(indica::GRAPH_BG, indica::GRAPH_GRID, 0.8);
            let mid = (inner_top + low) / 2;
            c.fill([gx0, mid], [gx1, mid + line.min(1)], guide);
            let trace = s(1, layout).max(1);
            let area = mix(indica::GRAPH_BG, colour, 0.40);
            let mut previous: Option<u32> = None;
            for dx in 0..span {
                // (All of the history across it, however wide it is.)
                let back = (span - 1 - dx) as usize * HISTORY / span as usize;
                let Some(&value) = samples.len().checked_sub(1 + back).and_then(|k| samples.get(k)) else {
                    previous = None;
                    continue;
                };
                let high = (value.clamp(0.0, 1.0) * (low - inner_top) as f32).round() as u32;
                let top = low.saturating_sub(high);
                let x = gx0 + dx;
                if let Some(prev) = previous {
                    let (a, b) = (prev.min(top), prev.max(top));
                    if b > a {
                        c.fill([x, a], [x + 1, (b + trace).min(low)], colour);
                    }
                }
                if top + trace < low {
                    c.fill([x, top + trace], [x + 1, low], area);
                }
                c.fill([x, top], [x + 1, (top + trace).min(low)], colour);
                previous = Some(top);
            }
        }
        // Label pill in the graph's own trace colour, readable on a dark ink ground.
        let face = TextFace::mono(text_px(9, pct), 500);
        let tw = c.width_styled(name, face).max(0) as u32;
        let dot = s(3, layout).max(2);
        let pad_x = s(4, layout);
        let pill_h = (face.px + s(3, layout)).min(m.graph.saturating_sub(s(2, layout)));
        let pill_w = (dot + s(4, layout) + tw + 2 * pad_x).min(x1.saturating_sub(x0));
        let px = x0 + s(2, layout);
        let py = y + s(2, layout);
        c.fill_rounded([px as f32, py as f32, (px + pill_w) as f32, (py + pill_h) as f32], (pill_h / 2) as f32, indica::INK_GROUND);
        c.fill_rounded([(px + pad_x) as f32, (py + (pill_h.saturating_sub(dot)) / 2) as f32, (px + pad_x + dot) as f32, (py + (pill_h + dot) / 2) as f32], (dot / 2) as f32, colour);
        let ty = py as i32 + ((pill_h as i32 - face.px as i32) / 2).max(0);
        c.text_styled([(px + pad_x + dot + s(3, layout)) as i32, ty], name, face, mix(colour, indica::TEXT, 0.22), 0, false);
        y += m.graph + m.gap;
    }
    for row in &of.below {
        draw(&mut c, row, y, &m);
        y += m.step(row);
    }
    let texels = c.panel_texels(ground, indica::PANEL);
    Ok((size, texels))
}

fn draw_hero(c: &mut Sheet, value: &str, colour: Colour, y: u32, m: &Measures) {
    let layout = layout_scale(m.pct);
    let (x0, x1) = (m.pad, c.size[0] - m.pad);
    let line = border(m.pct);
    let card_h = m.hero.saturating_sub(s(6, layout));
    let rect = [x0 as f32, y as f32, x1 as f32, (y + card_h) as f32];
    field(c, rect, s(10, layout) as f32, indica::RAISED, line);
    // Indica leaf mark and FPS label at the left; the big FPS value at the right.
    let mark = s(16, layout) as f32;
    let leaf_cx = x0 + s(10, layout) + (mark * 0.55) as u32;
    let leaf_cy = y + card_h / 2;
    c.leaf([leaf_cx as i32, leaf_cy as i32], mark, indica::ORCHID_BRIGHT, indica::LEAF);
    let label_face = TextFace::mono(text_px(10, m.pct), 500);
    let label_x = x0 + s(10, layout) + (mark as u32) + s(10, layout);
    let label_y = y as i32 + ((card_h as i32 - label_face.px as i32) / 2).max(0);
    c.text_styled([label_x as i32, label_y], "FPS", label_face, indica::MUTED, 0, false);
    let value_face = TextFace::mono(text_px(25, m.pct), 600);
    let value_x = (x1 - s(12, layout)) as i32;
    let value_y = y as i32 + ((card_h as i32 - value_face.px as i32) / 2).max(0) - s(1, layout) as i32;
    let room = value_x - (label_x + s(34, layout)) as i32;
    let value = c.fitted_styled(value, value_face, room);
    c.text_styled([value_x, value_y], value, value_face, colour, 0, true);
}

fn draw(c: &mut Sheet, row: &Row, y: u32, m: &Measures) {
    let layout = layout_scale(m.pct);
    let line = border(m.pct);
    let (x0, x1) = (m.pad, c.size[0] - m.pad);
    let (left, right, top) = (x0 as i32, x1 as i32, y as i32);
    match row {
        Row::Metric { label, value, colour, bold, small } => {
            if *label == "FPS" && *bold && !*small {
                draw_hero(c, value, *colour, y, m);
                return;
            }
            let (lpx, vpx, lface, vface) = if *small {
                (text_px(9, m.pct), text_px(10, m.pct), TextFace::sans(text_px(9, m.pct), 400), TextFace::mono(text_px(10, m.pct), 400))
            } else if *bold {
                (text_px(11, m.pct), text_px(12, m.pct), TextFace::sans(text_px(11, m.pct), 600), TextFace::mono(text_px(12, m.pct), 600))
            } else {
                (text_px(11, m.pct), text_px(11, m.pct), TextFace::sans(text_px(11, m.pct), 500), TextFace::mono(text_px(11, m.pct), 500))
            };
            let _ = (lpx, vpx);
            let indent = if *small { s(8, layout) } else { 0 };
            let label_x = left + indent as i32;
            let label_colour = if *small { indica::FAINT } else { indica::MUTED };
            let label = c.fitted_styled(label, lface, (right - label_x) * 3 / 5);
            c.text_styled([label_x, top], label, lface, label_colour, 0, false);
            let room = right - label_x - c.width_styled(label, lface) - c.width_styled(" ", lface);
            let value = c.fitted_styled(value, vface, room);
            c.text_styled([right, top], value, vface, *colour, 0, true);
        }
        Row::Line(text) => {
            let face = TextFace::mono(text_px(10, m.pct), 400);
            let text = c.fitted_styled(text, face, right - left);
            c.text_styled([left, top], text, face, indica::FAINT, 0, false);
        }
        Row::Divider => {
            let at = y + m.divider_at;
            c.fill([x0, at], [x1, at + line], indica::DIVIDER);
            // A short orchid tick marks the section break without a noisy bar.
            let tick = s(18, layout);
            c.fill([x0, at], [x0 + tick, at + line], mix(indica::DIVIDER, indica::ORCHID_BRIGHT, 0.55));
        }
        Row::Bar { name, pieces, whole, mark, over } => {
            let whole = (*whole).max(1);
            let low = y + m.graph;
            let rect = [x0 as f32, y as f32, x1 as f32, low as f32];
            field(c, rect, s(6, layout) as f32, indica::GRAPH_BG, line);
            let inset_x = s(3, layout);
            let inset_y = s(3, layout);
            let (bx0, bx1) = (x0 + inset_x, x1.saturating_sub(inset_x));
            let (by0, by1) = (y + inset_y, low.saturating_sub(inset_y));
            let at_mark = bx0 + (mark.min(&whole) * u64::from(bx1.saturating_sub(bx0)) / whole) as u32;
            if *over {
                c.fill([at_mark, by0], [bx1, by1], OVER_BG);
            }
            let face = TextFace::mono(text_px(8, m.pct), 500);
            for (piece, (at, end)) in pieces.iter().zip(spans(pieces, whole, bx0, bx1)) {
                // (A line of the ground between two of them.)
                let end = if end - at > 2 { end - s(1, layout).max(1) } else { end };
                c.fill([at, by0], [end, by1], piece.colour);
                if c.width_styled(piece.short, face) + 2 <= end.saturating_sub(at) as i32 {
                    c.text_styled([at as i32 + 2, by0 as i32 + 1], piece.short, face, ink_on(piece.colour), 0, false);
                }
            }
            if *mark > 0 && (*over || *mark < whole) {
                let mark_w = line.max(1) + 1;
                c.fill([at_mark, by0], [(at_mark + mark_w).min(bx1), by1], indica::TEXT);
            }
            // (Its name is a warning if its parts are more than it is long.)
            let cut = pieces.iter().map(|p| p.amount).sum::<u64>() > whole;
            let name_face = TextFace::mono(text_px(9, m.pct), 500);
            let tw = c.width_styled(name, name_face).max(0) as u32;
            let pad = s(4, layout);
            let pill_h = name_face.px + s(3, layout);
            let pill_w = (tw + 2 * pad).min(x1.saturating_sub(x0));
            let px = x1.saturating_sub(pill_w + s(2, layout));
            let py = y + s(2, layout);
            if pill_h < m.graph {
                c.fill_rounded([px as f32, py as f32, (px + pill_w) as f32, (py + pill_h) as f32], (pill_h / 2) as f32, indica::INK_GROUND);
                let ty = py as i32 + ((pill_h as i32 - name_face.px as i32) / 2).max(0);
                c.text_styled([(px + pad) as i32, ty], name, name_face, if cut { indica::DANGER } else { indica::TEXT }, 0, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(short: &'static str, amount: u64) -> Piece {
        Piece { short, name: short, amount, colour: indica::LEAF }
    }

    #[test]
    fn a_bar_has_its_largest_part_first_and_the_small_ones_together() {
        let out = largest_first(&[piece("A", 600), piece("B", 9000), piece("C", 100), piece("D", 200)], 500);
        assert_eq!(out.iter().map(|p| (p.short, p.amount)).collect::<Vec<_>>(), [("B", 9000), ("A", 600), (OTHER, 300)]);
        let parts = [piece("A", 30), piece("B", 20)];
        assert_eq!(spans(&parts, 100, 10, 110), [(10, 40), (40, 60)]);
        assert_eq!(spans(&parts, 40, 0, 40).last(), Some(&(30, 40)), "none goes beyond the end");
    }

    #[test]
    fn what_there_is_no_room_for_goes_from_below() {
        let row = || metric("FPS", "60".into(), indica::TEXT);
        let all = Stats { rows: vec![row(); 10], graphs: Some(Default::default()), below: vec![Row::Line("a part".into()); 5] };
        // As large as is wanted if there is room; else smaller, but not smaller than usual.
        let mut of = all.clone();
        assert_eq!((fit(&mut of, 100, 200, [2000, 2000]), &of), (200, &all));
        let pct = fit(&mut of, 100, 200, [2000, size(&all, 150)[1]]);
        assert!((130..=150).contains(&pct) && of == all, "{pct}");
        assert_eq!(fit(&mut of, 100, 200, [2000, size(&all, 100)[1] - 1]), 100);
        assert_eq!((of.rows.len(), of.graphs.is_some(), of.below.len()), (10, true, 4));
        let mut long = Stats { rows: vec![row(), Row::Divider, row()], ..all };
        fit(&mut long, 100, 100, [2000, 45]);
        assert_eq!((long.rows.len(), long.graphs.is_some(), long.below.len()), (1, false, 0), "and no line is the last");
    }

    #[test]
    fn a_box_is_as_large_as_is_said_and_covers_what_is_under_it() {
        let bar = Row::Bar { name: "FRAME", pieces: vec![piece("A", 20), piece("B", 13)], whole: 50, mark: 33, over: true };
        let of = Stats { rows: vec![metric("FPS", "30.0".into(), indica::ORCHID_BRIGHT)], graphs: Some([const { Vec::new() }; GRAPHS]), below: vec![bar] };
        let (at, texels) = paint(&of, 117, 1.0).unwrap();
        assert_eq!((at, texels.len()), (size(&of, 117), (at[0] * at[1]) as usize));
        let part = |t: u32| [(t >> 16 & 255) as u8, (t >> 8 & 255) as u8, (t & 255) as u8];
        // Rounded outer corners are transparent, interior ground is opaque at full visibility.
        assert_eq!(texels[0] >> 24, 0);
        assert_eq!(texels[at[0] as usize - 1] >> 24, 0);
        let centre = ((at[1] / 2) * at[0] + at[0] / 2) as usize;
        assert_eq!(texels[centre] >> 24, 0xff);
        assert!(texels.iter().any(|&t| t >> 24 == 0xff && part(t) == indica::PANEL), "Indica panel ground #1A0E26 is painted");
        // Indica palette, never the legacy pink/cyan bar endpoints or top gradient.
        assert!(!texels.iter().any(|&t| part(t) == [255, 86, 196] || part(t) == [124, 226, 255]));
        // Its ground alone lets something through on panel-base pixels while content stays opaque.
        let (_, half) = paint(&of, 117, 0.5).unwrap();
        assert!(
            half.iter().any(|&t| t >> 24 == 0x80 && part(t) == indica::PANEL),
            "panel ground uses half alpha"
        );
        assert!(half.iter().any(|&t| t >> 24 == 0xff), "text/chrome stays opaque");
        let (_, clear) = paint(&of, 117, 0.0).unwrap();
        assert!(clear.iter().any(|&t| t >> 24 == 0), "fully transparent see keeps only content");
        assert!(clear.iter().any(|&t| t >> 24 == 0xff), "fully transparent see keeps text/chrome");
    }

    #[test]
    fn graph_traces_are_distinct_indica_colours_not_legacy_neon() {
        assert_eq!(GRAPH_LOOKS.map(|g| g.0), ["FPS/60", "CPU", "RAM", "VRAM"]);
        assert_eq!(GRAPH_LOOKS[0].1, indica::ORCHID_BRIGHT);
        assert_eq!(GRAPH_LOOKS[2].1, indica::AMBER);
        assert_eq!(GRAPH_LOOKS[3].1, indica::LEAF);
        for i in 0..GRAPHS {
            for j in i + 1..GRAPHS {
                assert_ne!(GRAPH_LOOKS[i].1, GRAPH_LOOKS[j].1, "traces {} and {} must differ", GRAPH_LOOKS[i].0, GRAPH_LOOKS[j].0);
            }
            assert_ne!(GRAPH_LOOKS[i].1, crate::panels::theme::PINK);
            assert_ne!(GRAPH_LOOKS[i].1, crate::panels::theme::CYAN);
            assert_ne!(GRAPH_LOOKS[i].1, crate::panels::theme::MINT);
        }
        // Painting graphs with flat samples emits each trace colour inside the graph cards.
        let samples = std::array::from_fn::<Vec<f32>, GRAPHS, _>(|_| vec![0.45; 8]);
        let of = Stats { rows: vec![strong("FPS", "60".into(), indica::ORCHID_BRIGHT)], graphs: Some(samples), below: Vec::new() };
        let (_, texels) = paint(&of, 156, 1.0).unwrap();
        let part = |t: u32| [(t >> 16 & 255) as u8, (t >> 8 & 255) as u8, (t & 255) as u8];
        for (name, colour) in GRAPH_LOOKS {
            assert!(texels.iter().any(|&t| part(t) == colour || part(t) == mix(indica::GRAPH_BG, colour, 0.34)), "trace {name} not painted");
        }
    }
}
