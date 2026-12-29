use super::*;

/// Figures as a game has them.
fn facts() -> Facts {
    let mut numbers = Figures::of_frames(&(0..3000).map(|i| if i % 97 == 0 { 31.0 } else { 16.4 + (i % 7) as f32 * 0.1 }).collect::<Vec<_>>());
    (numbers.card, numbers.processor, numbers.waiting) = (Some(97.0), Some([41.0, 55.0]), 12);
    let mut held = [0.0; KINDS];
    for (on, us) in [(On::Card, 5200.0), (On::Screen, 900.0), (On::Lists, 700.0), (On::Buffers, 610.0), (On::Pages, 90.0), (On::Heaps, 20.0)] {
        held[on as usize] = us;
    }
    let gb = |n: f64| (n * f64::from(1 << 30)) as u64;
    Facts {
        numbers,
        size: [2560, 1440],
        model: "Xbox Series X",
        build: "v2026.12.23.01",
        made: Made { output: [2560, 1440], upscaler: Some(("DLSS", [1704, 960])), hdr: true, reflex: 1, rays: true, reconstruction: State::Off },
        each: Some(Each { draws: 5312.0, late: 0.0, held }),
        reflex: Some(37.4),
        pipelines: 8421,
        card: Some([[gb(8.6), gb(11.0)], [gb(0.7), gb(15.6)]]),
        kept: Kept { files: gb(4.1), later: 0, free: gb(0.3), drawn: gb(1.7), buffers: gb(1.9) },
        memory: Some(Memory { game: gb(9.4), committed: gb(14.2), free: gb(12.6), all: gb(31.2), left: gb(30.1) }),
        warm: Some(("64 °C".into(), temps::Heat::Normal)),
        lanes: None,
        specs: ["CPU RYZEN 7 7800X3D 8-CORE", "CPU 4.85 GHZ  16 THREADS", "RAM 31 GB  6000 MT/S  2 STICKS", "GPU GEFORCE RTX 5070  12 GB"].map(str::to_owned).to_vec(),
        graphs: std::array::from_fn(|g| (0..HISTORY).map(|i| 0.55 + 0.2 * ((i + g * 30) as f32 / 17.0).sin()).collect()),
        cost: 12.0,
    }
}

fn values(rows: &[Row]) -> Vec<(&str, &str)> {
    rows.iter().filter_map(|r| if let Row::Metric { label, value, .. } = r { Some((*label, value.as_str())) } else { None }).collect()
}

#[test]
fn f3_shows_all_or_nothing() {
    assert_eq!([0, 1, 2, 3].map(shown_or_not), [3, 0, 0, 0]);
}

#[test]
fn the_upscaler_s_line_says_what_ray_reconstruction_does() {
    let mut facts = facts();
    let mut line = |state, upscaler| {
        (facts.made.reconstruction, facts.made.upscaler) = (state, upscaler);
        let rows = facts.stats(&Look::default()).rows;
        rows.iter().find_map(|r| if let Row::Metric { label: "UPSCALER", value, colour, .. } = r { Some((value.clone(), *colour == indica::AMBER)) } else { None }).unwrap()
    };
    let dlss = Some(("DLSS", [1704, 960]));
    for (state, want) in [
        (State::Off, ("DLSS", false)),
        (State::Waits, ("DLSS + RR WAITS", false)),
        (State::Makes, ("DLSS + RR", false)),
        (State::Filtered { next: true }, ("DLSS + RR (RESTART)", true)),
        (State::Filtered { next: false }, ("DLSS + RR (FILTERED)", true)),
        (State::Not("ray tracing is off".into()), ("DLSS, NO RR", true)),
    ] {
        assert_eq!(line(state, dlss), (want.0.to_owned(), want.1));
    }
    assert_eq!(line(State::Not("DLSS is not the upscaler".into()), None), ("TITLE'S OWN, NO RR".to_owned(), true));
}

#[test]
fn a_picture_larger_than_the_window_has_both_sizes() {
    let mut facts = facts();
    let line = |facts: &Facts, of: &str| values(&facts.stats(&Look::default()).rows).iter().find(|(label, _)| *label == of).map(|(_, v)| (*v).to_owned());
    assert_eq!(line(&facts, "WINDOW"), None);
    facts.size = [1920, 1080];
    assert_eq!([line(&facts, "OUTPUT"), line(&facts, "WINDOW")], [Some("2560X1440  HDR".into()), Some("1920X1080".into())]);
}

#[test]
fn generated_pictures_have_a_line_while_there_are_any() {
    let mut facts = facts();
    let line = |facts: &Facts| values(&facts.stats(&Look::default()).rows).iter().find(|(label, _)| *label == "WITH FRAME GEN").map(|(_, v)| (*v).to_owned());
    assert_eq!(line(&facts), None);
    facts.numbers.shown = Some(118);
    assert_eq!(line(&facts), Some("118 FPS".into()));
}

#[test]
fn fewer_generated_pictures_than_asked_for_have_a_line() {
    let mut facts = facts();
    let line = |facts: &Facts| values(&facts.stats(&Look::default()).rows).iter().find(|(label, _)| *label == "FRAME GEN").map(|(_, v)| (*v).to_owned());
    assert_eq!(line(&facts), None);
    facts.numbers.less = Some([3, 2]);
    assert_eq!(line(&facts), Some("2X OF 3X".into()));
}

#[test]
fn a_card_with_too_few_lanes_has_a_line() {
    let mut facts = facts();
    let line = |facts: &Facts| values(&facts.stats(&Look::default()).rows).iter().find(|(label, _)| *label == "PCIE LANES").map(|(_, v)| (*v).to_owned());
    assert_eq!(line(&facts), None);
    facts.lanes = Some(2);
    assert_eq!(line(&facts), Some("ONLY 2".into()));
}

#[test]
fn only_what_is_known_has_a_line() {
    let look = Look::default();
    let all = facts().stats(&look);
    let said = values(&all.rows);
    for want in [
        ("SCENE", "1704X960"),
        ("OUTPUT", "2560X1440  HDR"),
        ("UPSCALER", "DLSS"),
        ("REFLEX", "ON"),
        ("CONSOLE", "SERIES X"),
        ("DRAWS", "5312"),
        ("WAITS FOR GPU", "5.2 MS"),
        ("REFLEX WAITS", "37.4 MS"),
        ("VRAM", "8.6/11.0 GB"),
        ("SHADERS", "12 QUEUED"),
    ] {
        assert!(said.contains(&want), "{want:?}: {said:?}");
    }
    assert!(!said.iter().any(|(name, _)| ["FRAME GEN", "THIS PANEL"].contains(name)), "{said:?}");
    let below = values(&all.below);
    assert_eq!(below[..2], [("HELD UP, ALL THREADS", "7.5 MS"), ("WAITS FOR GPU", "5.2 MS")]);
    assert!(below.contains(&("FILES' TEXTURES", "4.10 GB")) && below.contains(&("NAMED BY NO POOL", "0.60 GB")), "{below:?}");
    // Before there is a frame or a card there is little to say, and nothing is divided by nought.
    let none = Facts::default().stats(&look);
    assert_eq!(values(&none.rows)[..3], [("FPS", "-"), ("FRAME", "-"), ("LONGEST", "-")]);
    assert!(none.below.is_empty() && !values(&none.rows).iter().any(|v| ["VRAM", "DRAWS", "CPU PC"].contains(&v.0)));
    assert!(none.rows.windows(2).all(|two| two != [Row::Divider, Row::Divider]));
}

#[test]
fn reflex_that_rests_for_xess_is_not_called_off() {
    let mut facts = facts();
    facts.made.reflex = crate::render::reflex::RESTING;
    assert!(values(&facts.stats(&Look::default()).rows).contains(&("REFLEX", "RESTS (XESS)")));
}

/// Textures that only stay while there is room fill a large card. That is no lack of memory, and the panel says what it is.
#[test]
fn a_card_filled_with_what_stays_for_later_is_not_called_full() {
    let gb = |n: f64| (n * f64::from(1 << 30)) as u64;
    let row = |later: f64| {
        let mut f = facts();
        f.card = Some([[gb(10.4), gb(11.0)], [0, gb(8.0)]]);
        f.kept.later = gb(later);
        let said = f.stats(&Look::default());
        let colour = said.rows.iter().find_map(|r| match r {
            Row::Metric { label: "VRAM", colour, .. } => Some(*colour),
            _ => None,
        });
        (colour.unwrap(), values(&said.below).iter().any(|v| *v == ("KEPT FOR LATER", "2.00 GB")))
    };
    assert_eq!(row(2.0), (indica::TEXT, true));
    assert_eq!(row(0.0), (indica::DANGER, false));
}

#[test]
fn what_is_counted_is_said_for_each_frame() {
    let before = Counted { frames: 100, draws: 1000, ..Default::default() };
    let mut now = Counted { frames: 110, draws: 51_000, late: 20, ..Default::default() };
    now.held[On::Mapping as usize] = 30_000_000;
    now.held[On::Heaps as usize] = 10_000_000;
    let each = Each::between(&before, &now).unwrap();
    assert_eq!((each.draws, each.late), (5000.0, 2.0));
    assert_eq!((each.held[On::Mapping as usize], each.held[On::Heaps as usize]), (2000.0, 1000.0), "microseconds, and none of them twice");
    assert_eq!(Each::between(&now, &now), None);
}

#[test]
fn what_says_the_same_is_not_painted_again() {
    let mut overlay = Overlay::default();
    let mut paint = |says: &Says, picture, scale, right| overlay.painted(says.clone(), Look::default(), picture, scale, right).unwrap();
    let all = Says::All(facts().stats(&Look::default()));
    let first = paint(&all, [2560, 1440], 1.0, false);
    assert!(Arc::ptr_eq(&first, &paint(&all, [2560, 1440], 1.0, false)));
    assert_eq!(first.at, [22, 22]);
    let right = paint(&all, [2560, 1440], 1.0, true);
    assert_eq!(right.at, [2560 - 22 - right.size[0], 22]);
    // However small the picture and however large the player wants it, it lies in it.
    for picture in [[1280, 720], [3840, 2160], [640, 360]] {
        let pane = paint(&all, picture, 2.5, true);
        assert!((0..2).all(|i| pane.at[i] + pane.size[i] <= picture[i]), "{picture:?}: {:?} at {:?}", pane.size, pane.at);
    }
    let little = Says::Little(Said::of(Some(16.7), None, None, true));
    assert!(paint(&little, [2560, 1440], 1.0, false).size[1] < 100);
}

/// This PC and nothing drawn: every question has an answer or none, and the panel is there.
#[test]
fn it_is_there_before_the_first_frame() {
    let (mut overlay, now) = (Overlay::default(), Instant::now());
    let numbers = Figures::of_frames(&[]);
    for (i, all) in [true, true, false].into_iter().enumerate() {
        assert!(overlay.pane(&numbers, all, [1920, 1080], now + EVERY * i as u32).is_some());
    }
    assert_eq!(overlay.graphs[0].len(), 2);
}

fn luminance(colour: [u8; 3]) -> f64 {
    let channel = |value: u8| {
        let v = f64::from(value) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * channel(colour[0]) + 0.7152 * channel(colour[1]) + 0.0722 * channel(colour[2])
}

fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[test]
fn f9_indica_tokens_keep_aa_contrast_and_replace_legacy_pink_cyan() {
    assert_eq!(indica::PANEL, [26, 14, 38]); // #1A0E26
    assert_eq!(indica::TEXT, [244, 236, 255]); // #F4ECFF
    assert_eq!(indica::ORCHID_BRIGHT, [199, 125, 255]); // #C77DFF
    assert_eq!(indica::LEAF, [74, 222, 128]); // #4ADE80
    assert_ne!(indica::ORCHID_BRIGHT, crate::panels::theme::PINK);
    assert_ne!(indica::BRASS, crate::panels::theme::CYAN);
    assert_ne!(indica::LEAF, crate::panels::theme::MINT);
    assert_ne!(indica::EDGE, indica::PANEL);
    // Readable ink/semantic colours on the card, field and small-label surfaces.
    for surface in [indica::PANEL, indica::FIELD, indica::DEEP] {
        for ink in [
            indica::TEXT,
            indica::MUTED,
            indica::FAINT,
            indica::ORCHID,
            indica::ORCHID_BRIGHT,
            indica::COPPER,
            indica::BRASS,
            indica::LEAF,
            indica::AMBER,
            indica::DANGER,
        ] {
            let ratio = contrast(ink, surface);
            assert!(ratio >= 4.5, "{ink:?} on {surface:?}: {ratio:.2}:1");
        }
    }
}

#[test]
fn f9_small_and_full_panels_paint_with_indica_dark_violet_geometry() {
    // F9 visibility remains session-only Off/Small/Medium; both painted sizes use the Indica dark-violet card
    // with rounded corners and stay inside the picture at 1080/1440/2160.
    let mut overlay = Overlay::default();
    let numbers = facts().numbers;
    let sizes = [
        ("small", Says::Little(Said::of(numbers.frame, numbers.slow.map(|s| s[0]), None, true))),
        ("full", Says::All(facts().stats(&Look::default()))),
    ];
    for (name, says) in sizes {
        for (w, h) in [(1920, 1080), (2560, 1440), (3840, 2160)] {
            let pane = overlay.painted(says.clone(), Look::default(), [w, h], 1.0, false).expect("F9 panel paints");
            assert!(pane.at[0] + pane.size[0] <= w && pane.at[1] + pane.size[1] <= h, "{name} {w}x{h}");
            let [pw, ph] = pane.size;
            assert!(pw > 100 && ph > 30, "{name}: {}x{}", pw, ph);
            // Rounded outer corners are transparent; the card interior is painted.
            assert_eq!(pane.texels[0] >> 24, 0, "{name} top-left corner must be rounded transparent");
            assert_eq!(pane.texels[pw as usize - 1] >> 24, 0, "{name} top-right corner must be rounded transparent");
            let centre = (ph / 2 * pw + pw / 2) as usize;
            assert!(pane.texels[centre] >> 24 >= 100, "{name} interior alpha");
            // No legacy neon pink/cyan/mint pixels survive on the F9 panels.
            for &t in &pane.texels {
                if t >> 24 == 255 {
                    let rgb = [t >> 16 & 255, t >> 8 & 255, t & 255].map(|v| v as u8);
                    assert!(
                        rgb != crate::panels::theme::PINK && rgb != crate::panels::theme::CYAN && rgb != crate::panels::theme::MINT,
                        "{name} kept legacy colour {rgb:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn f9_small_default_shade_is_indica() {
    let default = Look::default();
    assert_eq!(default.colours(), &[[7, 4, 13], [26, 14, 38], [10, 6, 18], [18, 11, 29]]);
}

#[test]
fn f9_fits_all_sections_graphs_and_below_rows_at_1080_1440_2160() {
    let all = facts().stats(&Look::default());
    for &(w, h) in &[(1920u32, 1080u32), (2560, 1440), (3840, 2160)] {
        let mut of = all.clone();
        let usual = draw::scale_for(h);
        let margin = (14 * h).div_ceil(941);
        let room = [w.saturating_sub(2 * margin), h.saturating_sub(2 * margin)];
        let pct = stats::fit(&mut of, usual, usual, room);
        assert_eq!(pct, usual, "{w}x{h}: usual scale should fit");
        assert_eq!(of.rows.len(), all.rows.len(), "{w}x{h}: metric rows dropped");
        assert_eq!(of.graphs, all.graphs, "{w}x{h}: graphs dropped");
        assert_eq!(of.below.len(), all.below.len(), "{w}x{h}: below rows dropped");
    }
}

#[test]
fn f9_semantic_rows_use_indica_colours() {
    let rows = facts().stats(&Look::default()).rows;
    let colour_of = |label: &str| {
        rows.iter().find_map(|r| match r {
            Row::Metric { label: l, colour, .. } if *l == label => Some(*colour),
            _ => None,
        })
    };
    assert_eq!(colour_of("FPS"), Some(indica::ORCHID_BRIGHT));
    assert_eq!(colour_of("FRAME"), Some(indica::TEXT));
    assert_eq!(colour_of("RAY TRACING"), Some(indica::ORCHID_BRIGHT));
    assert_eq!(colour_of("DROPPED"), Some(indica::LEAF));
    assert_eq!(colour_of("VRAM"), Some(indica::TEXT));
    assert_eq!(colour_of("BUILD"), Some(indica::MUTED));
}

/// F9 four-state cycle previews (actual paint code): FPS-only line box, Compact small card and Full stats at
/// 1440p (2560x1440) and 720p (1280x720), over the same synthetic green→blue backdrop used by the F9 previews.
#[test]
fn preview_f9_cycle_states() {
    let Some(out) = std::env::var_os("OVERLAY_PREVIEW_OUT").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&out).unwrap();
    let facts = facts();
    for (h, w, height) in [(1440u32, 2560u32, 1440u32), (720, 1280, 720)] {
        let picture = [w, height];
        // FPS-only state: the single-line rate box (line.rs).
        let fps = super::line::Line::default().pane(Some(16.7), None, picture).expect("FPS-only box paints");
        // Compact state: the small F9 card.
        let compact = {
            let mut overlay = Overlay::default();
            overlay
                .painted(
                    Says::Little(Said::of(Some(16.7), Some(20.0), None, true)),
                    Look::default(),
                    picture,
                    1.0,
                    false,
                )
                .expect("Compact card paints")
        };
        // Full state: the complete stats panel.
        let full = {
            let mut overlay = Overlay::default();
            overlay
                .painted(Says::All(facts.stats(&Look::default())), Look::default(), picture, 1.0, false)
                .expect("Full stats panel paints")
        };
        for (name, pane) in [("fps-only", &fps), ("compact", &compact), ("full", &full)] {
            let margin = 24u32;
            let size = [pane.size[0] + 2 * margin, pane.size[1] + 2 * margin];
            let mut texels: Vec<u8> = (0..size[0] * size[1])
                .flat_map(|i| {
                    let (x, y) = (i % size[0], i / size[0]);
                    [70 + (x * 120 / size[0]) as u8, 110, 90 + (y * 100 / size[1]) as u8]
                })
                .collect();
            for (i, &t) in pane.texels.iter().enumerate() {
                let at = (margin + i as u32 / pane.size[0]) * size[0] + margin + i as u32 % pane.size[0];
                let under = &mut texels[3 * at as usize..][..3];
                for (c, shift) in under.iter_mut().zip([16, 8, 0]) {
                    *c = (u32::from(*c) * (255 - (t >> 24)) / 255 + (t >> shift & 255)).min(255) as u8;
                }
            }
            assert!(pane.size[0] > 0 && pane.size[1] > 0);
            std::fs::write(out.join(format!("f9-cycle-{name}-{h}.png")), render::pictures::png(size, &texels)).unwrap();
        }
    }
}

/// Both sizes over a picture, as files to look at: in the folder `pictures` of the folder that was built in.
#[test]
fn pictures_of_both_sizes() {
    let folder = std::env::current_exe().unwrap().ancestors().nth(3).unwrap().join("pictures");
    std::fs::create_dir_all(&folder).unwrap();
    let mut overlay = Overlay::default();
    let n = facts().numbers;
    let little = Says::Little(Said::of(n.frame, n.slow.map(|s| s[0]), None, true));
    for (name, says) in [("small", little), ("full", Says::All(facts().stats(&Look::default())))] {
        for picture in [[1920, 1080], [2560, 1440], [3840, 2160]] {
            let pane = overlay.painted(says.clone(), Look::default(), picture, 1.0, false).unwrap();
            // (Of the picture only the corner.)
            let size = [0, 1].map(|i| (pane.at[i] * 2 + pane.size[i]).min(picture[i]));
            let mut texels: Vec<u8> = (0..size[0] * size[1]).flat_map(|i| [70 + (i % size[0] * 120 / size[0]) as u8, 110, 90 + (i / size[0] * 100 / size[1]) as u8]).collect();
            for (i, &t) in pane.texels.iter().enumerate() {
                let at = (pane.at[1] + i as u32 / pane.size[0]) * size[0] + pane.at[0] + i as u32 % pane.size[0];
                let under = &mut texels[3 * at as usize..][..3];
                for (c, shift) in under.iter_mut().zip([16, 8, 0]) {
                    *c = (u32::from(*c) * (255 - (t >> 24)) / 255 + (t >> shift & 255)).min(255) as u8;
                }
            }
            std::fs::write(folder.join(format!("{name}-{}.png", picture[1])), render::pictures::png(size, &texels)).unwrap();
        }
    }
}
