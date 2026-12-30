//! The achievements' page, which the pause menu's entry opens (`super::pause`): what it lists and what is chosen; [`crate::panels`] gives it the
//! player's keys and pads, which the game does not get meanwhile, and paints it. (Darner's `achievements/hub.rs`, GPL-3.0-or-later.)
//!
//! Up and down go through a page, left and right to another, LB and RB (Q and E) to another tab, X or Space to another order (the game's,
//! the rarest first, the most common first), A or Enter pins the chosen one or no longer, B, Esc or Backspace goes back to the pause menu.
//! Pins are kept beside the progress, in Darner's `pinned-achievements.txt`. The derived completion trophy is pinned above the list in
//! every filter (never counted in the 54 base achievements or their gamerscore) and is selected by going up from the first base row.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::completion;
use super::rarity::{self, Order};
use super::{Progress, SECRET, WORTH, text};
use crate::panels::awards::{HubDetail, HubRow, HubView, Prompts, set_background, set_icons};

/// Base rows a page (the pinned trophy row occupies the first of the eight row slots).
const ROWS: usize = 7;
/// The filter tabs.
const TABS: [&str; 5] =
    ["achievements.hub.all", "achievements.hub.unlocked", "achievements.hub.locked", "achievements.hub.pinned", "achievements.hub.rare"];

/// What the player wants of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Go {
    Up,
    Down,
    PageBefore,
    PageAfter,
    TabBefore,
    TabAfter,
    Order,
    Pin,
    Back,
}

#[derive(Debug)]
struct Hub {
    tab: usize,
    order: Order,
    /// The chosen base achievement's place in the tab's list.
    at: usize,
    /// The derived completion trophy (above the base list) is chosen instead of a base row.
    trophy_selected: bool,
    /// Read once.
    pins: Option<Vec<usize>>,
    save_failed: bool,
    /// A pad was used last: its buttons are shown.
    pad: bool,
    opened: Option<Instant>,
}

/// The key that opened the page may be heard of only now, and pins nothing.
const LATE: Duration = Duration::from_millis(200);

static OPEN: AtomicBool = AtomicBool::new(false);
static HUB: Mutex<Hub> = Mutex::new(Hub {
    tab: 0,
    order: Order::Title,
    at: 0,
    trophy_selected: false,
    pins: None,
    save_failed: false,
    pad: false,
    opened: None,
});

fn hub() -> MutexGuard<'static, Hub> {
    HUB.lock().unwrap_or_else(PoisonError::into_inner)
}

fn pins_paths() -> Option<(std::path::PathBuf, Option<std::path::PathBuf>)> {
    super::paths().map(|(primary, legacy)| {
        (primary.with_file_name("pinned-achievements.txt"), legacy.map(|path| path.with_file_name("pinned-achievements.txt")))
    })
}

fn pins_file() -> Option<std::path::PathBuf> {
    pins_paths().map(|(primary, _)| primary)
}

/// Reads the profile's pins from `primary`; only when `primary` does not exist yet does it
/// fall back to `legacy` (the first profile's old root-level pins).
fn read_saved_pins(primary: &std::path::Path, legacy: Option<&std::path::Path>) -> Vec<usize> {
    if let Ok(text) = std::fs::read_to_string(primary) {
        return read_pins(&text);
    }
    if primary.exists() {
        return Vec::new();
    }
    legacy.and_then(|path| std::fs::read_to_string(path).ok()).map_or_else(Vec::new, |text| read_pins(&text))
}

fn load_pins() -> Vec<usize> {
    let Some((primary, legacy)) = pins_paths() else { return Vec::new() };
    read_saved_pins(&primary, legacy.as_deref())
}

/// The ids (1-based) in the pins file, one a line.
fn read_pins(text: &str) -> Vec<usize> {
    let mut pins = Vec::new();
    for id in text.lines().filter_map(|l| l.trim().parse::<usize>().ok()) {
        if (1..=WORTH.len()).contains(&id) && !pins.contains(&(id - 1)) {
            pins.push(id - 1);
        }
    }
    pins
}

fn pins_text(pins: &[usize]) -> String {
    pins.iter().map(|i| format!("{}\n", i + 1)).collect()
}

/// The base achievements a tab lists, in the order asked for (never the derived trophy).
fn listed(tab: usize, order: Order, p: &Progress, pins: &[usize]) -> Vec<usize> {
    let mut list: Vec<usize> = (0..WORTH.len())
        .filter(|&i| match tab {
            1 => p.0[i].unlocked(),
            2 => !p.0[i].unlocked(),
            3 => pins.contains(&i),
            4 => rarity::rare(i),
            _ => true,
        })
        .collect();
    order.sort(&mut list);
    list
}

pub(crate) fn is_open() -> bool {
    OPEN.load(Relaxed)
}

/// Opens it over the pause menu, which the pads and keys then no longer reach.
pub(super) fn open() {
    if !crate::panels::there_are_any() {
        return;
    }
    // The pictures are read once, by a thread of their own; the page has them once they are there.
    static PICTURES: std::sync::Once = std::sync::Once::new();
    PICTURES.call_once(|| {
        let read = || {
            set_icons(super::pictures::load());
            if let Some((w, h, bgr)) = super::pictures::background() {
                set_background(w, h, bgr);
            }
            crate::panels::page_changed();
        };
        let _ = std::thread::Builder::new().name("pc-achievement-pictures".into()).spawn(read);
    });
    {
        let mut h = hub();
        h.pins.get_or_insert_with(load_pins);
        h.pad = darner_input::last_pad_used().is_some();
        h.opened = Some(Instant::now());
    }
    OPEN.store(true, Relaxed);
    tracing::info!("achievements: the page is open");
    crate::panels::page_changed();
}

/// Does what the player wants, with a pad or key.
pub(crate) fn go(what: Go, pad: bool) {
    let mut h = hub();
    if what == Go::Pin && !pad && h.opened.is_some_and(|at| at.elapsed() < LATE) {
        return;
    }
    h.pad = pad;
    if what == Go::Back {
        OPEN.store(false, Relaxed);
        return tracing::info!("achievements: the page is closed");
    }
    let list = listed(h.tab, h.order, &super::progress(), h.pins());
    let last = list.len().saturating_sub(1);
    if list.is_empty() {
        h.at = 0;
        h.trophy_selected = true;
    } else {
        h.at = h.at.min(last);
    }
    match what {
        Go::Up => {
            if !h.trophy_selected {
                if h.at == 0 {
                    h.trophy_selected = true;
                } else {
                    h.at -= 1;
                }
            }
        }
        Go::Down => {
            if h.trophy_selected {
                if !list.is_empty() {
                    h.trophy_selected = false;
                    h.at = h.at.min(last);
                }
            } else {
                h.at = (h.at + 1).min(last);
            }
        }
        Go::PageBefore => {
            if !h.trophy_selected {
                if h.at >= ROWS {
                    h.at -= ROWS;
                } else {
                    h.trophy_selected = true;
                }
            }
        }
        Go::PageAfter => {
            if h.trophy_selected {
                if !list.is_empty() {
                    h.trophy_selected = false;
                    h.at = h.at.min(last);
                }
            } else {
                h.at = (h.at + ROWS).min(last);
            }
        }
        Go::TabBefore => {
            h.tab = (h.tab + TABS.len() - 1) % TABS.len();
            h.at = 0;
            h.trophy_selected = false;
        }
        Go::TabAfter => {
            h.tab = (h.tab + 1) % TABS.len();
            h.at = 0;
            h.trophy_selected = false;
        }
        Go::Order => {
            h.order = h.order.next();
            h.at = 0;
            h.trophy_selected = false;
        }
        Go::Pin | Go::Back => {
            if !h.trophy_selected {
                if let Some(&id) = list.get(h.at) {
                    let pins = h.pins.get_or_insert_default();
                    match pins.iter().position(|&x| x == id) {
                        Some(at) => {
                            pins.remove(at);
                        }
                        None => pins.push(id),
                    }
                    h.save_failed = save_pins(h.pins()).inspect_err(|e| tracing::warn!("achievements: the pins are not kept: {e}")).is_err();
                }
            }
        }
    }
}

impl Hub {
    fn pins(&self) -> &[usize] {
        self.pins.as_deref().unwrap_or_default()
    }
}

/// The page as it is to be painted; none while it is not open.
pub(crate) fn shown() -> Option<HubView> {
    is_open().then(|| view(&mut hub(), &super::progress()))
}

fn save_pins(pins: &[usize]) -> std::io::Result<()> {
    let Some(f) = pins_file() else { return Ok(()) };
    if let Some(dir) = f.parent() {
        std::fs::create_dir_all(dir)?;
    }
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = f.with_file_name(format!(
        ".pinned-achievements.{}.{}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let text = pins_text(pins);
    let result = (|| {
        use std::io::Write as _;
        let mut handle = std::fs::File::create(&tmp)?;
        handle.write_all(text.as_bytes())?;
        handle.sync_all()?;
        drop(handle);
        if std::fs::read_to_string(&tmp)? != text {
            return Err(std::io::Error::other("pins read-back mismatch"));
        }
        std::fs::rename(&tmp, f)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn view(h: &mut Hub, p: &Progress) -> HubView {
    let list = listed(h.tab, h.order, p, h.pins());
    if list.is_empty() {
        h.at = 0;
        h.trophy_selected = true;
    } else {
        h.at = h.at.min(list.len().saturating_sub(1));
    }
    let show_trophy = h.trophy_selected || list.is_empty();
    let (page, selected) = if show_trophy { (h.at / ROWS, 0) } else { (h.at / ROWS, 1 + (h.at % ROWS)) };
    let pages = list.len().div_ceil(ROWS).max(1);
    let name = |i: usize| text(&format!("achievements.{:02}.name", i + 1));
    let completion = completion::derive(p);
    let trophy_row = HubRow {
        index: WORTH.len(),
        name: text("achievements.hub.trophy_name"),
        points: 0,
        share: format!("{}/{}", completion.completed, completion.total),
        rare: false,
        unlocked: completion.unlocked,
        pinned: false,
        trophy: true,
        flag: text("achievements.hub.trophy"),
    };
    let mut rows = vec![trophy_row];
    rows.extend(list.iter().skip(page * ROWS).take(ROWS).map(|&i| {
        let e = p.0[i];
        HubRow {
            index: i,
            name: name(i),
            points: WORTH[i],
            share: rarity::share(i),
            rare: rarity::rare(i),
            unlocked: e.unlocked(),
            pinned: h.pins().contains(&i),
            trophy: false,
            flag: String::new(),
        }
    }));
    let detail = if show_trophy {
        let note = if completion.unlocked {
            match completion.date {
                Some(at) => filled("achievements.unlocked_on", &date(at)),
                None => text("achievements.date_unknown"),
            }
        } else {
            String::new()
        };
        Some(HubDetail {
            index: WORTH.len(),
            name: text("achievements.hub.trophy_name"),
            description: text("achievements.hub.trophy_desc"),
            status: text(if completion.unlocked { "achievements.hub.unlocked_one" } else { "achievements.hub.locked_one" }),
            unlocked: completion.unlocked,
            points: 0,
            share: filled2("achievements.hub.trophy_progress", &completion.completed.to_string(), &completion.total.to_string()),
            note,
            trophy: true,
        })
    } else {
        list.get(h.at).map(|&i| {
            let e = p.0[i];
            let mut description = text(&format!("achievements.{:02}.desc", i + 1));
            if SECRET.contains(&(i + 1)) {
                description = filled("achievements.secret", &description);
            }
            let note = if e.unlocked() {
                match e.date() {
                    Some(at) => filled("achievements.unlocked_on", &date(at)),
                    None => text("achievements.date_unknown"),
                }
            } else if e.percent > 0 {
                format!("{}%", e.percent)
            } else {
                String::new()
            };
            HubDetail {
                index: i,
                name: name(i),
                description,
                status: text(if e.unlocked() { "achievements.hub.unlocked_one" } else { "achievements.hub.locked_one" }),
                unlocked: e.unlocked(),
                points: WORTH[i],
                share: filled("achievements.hub.share", &rarity::share(i)),
                note,
                trophy: false,
            }
        })
    };
    let n = p.unlocked_count();
    let score = p.score();
    let pinned = !show_trophy && list.get(h.at).is_some_and(|i| h.pins().contains(i));
    let count = filled("achievements.hub.count", &list.len().to_string());
    HubView {
        title: text("achievements.title"),
        tabs: TABS.iter().map(|k| text(k)).collect(),
        tab: h.tab,
        count_left: h.order.key().map_or_else(|| count.clone(), |key| format!("{count} · {}", text(key))),
        count_right: filled("achievements.hub.count_unlocked", &n.to_string()),
        rows,
        selected,
        page,
        pages,
        counter: if list.is_empty() { String::new() } else { format!("{} / {}", h.at + 1, list.len()) },
        empty: list.is_empty().then(|| text("achievements.hub.empty")),
        detail,
        progress_label: text("achievements.hub.progress"),
        progress: n as f32 / WORTH.len() as f32,
        score: format!("{score} / {}", WORTH.iter().sum::<u32>()),
        score_label: text("achievements.hub.gamerscore"),
        earned: format!("{n} / {}", WORTH.len()),
        earned_label: text("achievements.hub.unlocked"),
        sort: text("achievements.hub.sort"),
        primary: (!show_trophy && list.get(h.at).is_some())
            .then(|| text(if pinned { "achievements.hub.unpin" } else { "achievements.hub.pin" })),
        back: text("achievements.hub.back"),
        prompts: match darner_input::last_pad_used() {
            _ if !h.pad => Prompts::Keys,
            Some(true) => Prompts::PlayStation,
            _ => Prompts::Xbox,
        },
        note: if h.save_failed { text("achievements.hub.pins_not_saved") } else { String::new() },
    }
}

fn filled(key: &str, with: &str) -> String {
    text(key).replace("{0}", with)
}

fn filled2(key: &str, first: &str, second: &str) -> String {
    text(key).replace("{0}", first).replace("{1}", second)
}

/// The day, as Howard Hinnant counts them.
fn date(seconds: u64) -> String {
    let z = (seconds / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reset(tab: usize, order: Order, at: usize, trophy_selected: bool) {
        *hub() = Hub { tab, order, at, trophy_selected, pins: None, save_failed: false, pad: false, opened: None };
    }

    #[test]
    fn pins_read_back_and_skip_bad_lines() {
        assert_eq!(read_pins("3\n1\nx\n0\n55\n3\n"), vec![2, 0]);
        assert_eq!(read_pins(&pins_text(&[5, 0, 53])), vec![5, 0, 53]);
    }

    #[test]
    fn pins_prefer_the_profile_file_and_fall_back_to_legacy_only_until_it_exists() {
        let dir = std::env::temp_dir().join(format!("indica-achievement-pins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let primary = dir.join("pinned-achievements.txt");
        let legacy = dir.join("legacy-pins.txt");
        std::fs::write(&legacy, "3\n7\n").unwrap();
        assert_eq!(read_saved_pins(&primary, Some(&legacy)), vec![2, 6], "legacy read only before a profile file exists");
        std::fs::write(&primary, "1\n").unwrap();
        assert_eq!(read_saved_pins(&primary, Some(&legacy)), vec![0], "profile pins win once present");
        std::fs::write(&primary, "").unwrap();
        assert_eq!(read_saved_pins(&primary, Some(&legacy)), Vec::<usize>::new(), "an empty profile file means no pins, not legacy");
        assert_eq!(read_saved_pins(&dir.join("missing"), None), Vec::<usize>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tabs_filter_unlocked_locked_and_pinned() {
        let p = Progress::of("2 100 10\n4 100 0\n6 50 0\n");
        assert!(p.0[1].unlocked() && p.0[3].unlocked() && p.0[3].date().is_none(), "unknown date is still unlocked");
        let title = Order::Title;
        assert_eq!(listed(0, title, &p, &[]).len(), WORTH.len());
        assert_eq!(listed(1, title, &p, &[]), vec![1, 3]);
        assert_eq!(listed(2, title, &p, &[]).len(), WORTH.len() - 2);
        assert_eq!(listed(3, title, &p, &[7, 0]), vec![0, 7]);
        assert_eq!(listed(1, Order::Rarest, &p, &[]), vec![3, 1]);
        let rare = listed(4, Order::Rarest, &p, &[]);
        assert_eq!((rare.len(), rare[0]), (21, 12), "all of the game done is the rarest");
    }

    #[test]
    fn the_view_names_the_order_and_shows_the_shares() {
        reset(0, Order::Rarest, 0, false);
        let mut h = hub();
        let v = view(&mut h, &Progress::default());
        assert!(v.count_left.ends_with(&text("achievements.hub.rarest")), "{}", v.count_left);
        assert!(v.rows[0].trophy, "the derived trophy is pinned above the base list");
        assert_eq!((v.rows[1].index, v.rows[1].share.as_str(), v.rows[1].rare), (12, "0.6%", true));
        assert!(v.detail.as_ref().is_some_and(|d| d.index == 12 && d.share.contains("0.6%") && !d.trophy));
    }

    /// The order is kept from tab to tab, and each change of either starts at the top.
    #[test]
    fn the_order_button_starts_the_list_anew() {
        reset(0, Order::Title, 0, false);
        let now = || {
            let h = hub();
            (h.tab, h.order, h.at, h.trophy_selected)
        };
        go(Go::Down, true);
        assert_eq!(now(), (0, Order::Title, 1, false));
        go(Go::Order, true);
        assert_eq!(now(), (0, Order::Rarest, 0, false));
        go(Go::Down, true);
        assert_eq!(now(), (0, Order::Rarest, 1, false));
        go(Go::TabBefore, true);
        assert_eq!(now(), (4, Order::Rarest, 0, false));
        go(Go::PageAfter, false);
        assert_eq!(now(), (4, Order::Rarest, ROWS, false));
        go(Go::Order, false);
        assert_eq!(now(), (4, Order::Common, 0, false));
        go(Go::Order, false);
        assert_eq!(now(), (4, Order::Title, 0, false));
    }

    #[test]
    fn the_view_pages_seven_base_rows_and_keeps_the_cursor_in_the_list() {
        reset(0, Order::Title, 9, false);
        {
            let mut h = hub();
            let v = view(&mut h, &Progress::default());
            assert_eq!((v.page, v.selected, v.pages, v.rows.len()), (1, 3, 8, 8));
            assert!(v.rows[0].trophy && !v.rows[1].trophy && v.rows[1].index == 7);
            assert_eq!(v.counter, "10 / 54");
        }
        reset(1, Order::Title, 30, false);
        let mut h = hub();
        let v = view(&mut h, &Progress::default());
        assert!(v.rows.len() == 1 && v.rows[0].trophy && v.detail.as_ref().is_some_and(|d| d.trophy) && v.empty.is_some() && h.at == 0 && h.trophy_selected);
    }

    #[test]
    fn the_completion_trophy_is_derived_pinned_and_never_counted_in_the_base_list() {
        let mut p = Progress::default();
        p.0[0] = super::super::Entry { percent: 100, got: 1_000 };
        p.0[1] = super::super::Entry { percent: 100, got: 0 };
        for tab in 0..TABS.len() {
            reset(tab, Order::Title, 0, false);
            let mut h = hub();
            let v = view(&mut h, &p);
            assert!(v.rows[0].trophy && v.rows[0].flag == text("achievements.hub.trophy"));
            assert_eq!(v.rows[0].name, text("achievements.hub.trophy_name"));
            assert_eq!((v.rows[0].share.as_str(), v.rows[0].unlocked), ("2/54", false));
            assert_eq!(v.count_right, filled("achievements.hub.count_unlocked", "2"));
            assert_eq!(v.earned, "2 / 54");
            assert!((v.progress - 2.0 / 54.0).abs() < 1e-6);
            assert!(v.count_left.starts_with(&filled("achievements.hub.count", &listed(tab, Order::Title, &p, &[]).len().to_string())));
            assert!(v.rows.iter().skip(1).all(|row| !row.trophy && row.index < WORTH.len()));
        }
        // Selecting the trophy and pressing Pin never adds it to pins; its detail is the trophy.
        reset(0, Order::Title, 0, true);
        go(Go::Pin, true);
        {
            let mut h = hub();
            assert!(h.pins().is_empty());
            let v = view(&mut h, &p);
            assert_eq!(v.selected, 0);
            assert_eq!(v.primary, None);
            let d = v.detail.expect("trophy detail");
            assert!(d.trophy && d.name == text("achievements.hub.trophy_name") && d.description == text("achievements.hub.trophy_desc"));
            assert_eq!(d.status, text("achievements.hub.locked_one"));
            assert!(d.share.contains("2") && d.share.contains("54"));
            assert_eq!(d.note, "");
        }
    }

    #[test]
    fn navigation_reaches_the_trophy_and_unknown_dates_are_never_invented() {
        reset(0, Order::Title, 0, false);
        go(Go::Up, true);
        assert!(hub().trophy_selected);
        go(Go::Down, true);
        assert!(!hub().trophy_selected && hub().at == 0);
        go(Go::PageBefore, true);
        assert!(hub().trophy_selected);

        let mut p = Progress::default();
        p.0[0] = super::super::Entry { percent: 100, got: 0 };
        p.0[1] = super::super::Entry { percent: 50, got: 0 };
        reset(0, Order::Title, 0, false);
        {
            let mut h = hub();
            let v = view(&mut h, &p);
            assert_eq!(v.detail.as_ref().unwrap().note, text("achievements.date_unknown"));
        }
        go(Go::Down, true);
        {
            let mut h = hub();
            let v = view(&mut h, &p);
            assert_eq!(v.detail.as_ref().unwrap().note, "50%");
        }

        // All 54 unlocked: with every date known the trophy shows the latest; one unknown date leaves it unknown.
        let mut all = Progress::default();
        for (i, entry) in all.0.iter_mut().enumerate() {
            *entry = super::super::Entry { percent: 100, got: 1_000 + i as u64 };
        }
        reset(0, Order::Title, 0, true);
        let mut h = hub();
        let v = view(&mut h, &all);
        let d = v.detail.as_ref().unwrap();
        assert!(d.unlocked && d.trophy);
        assert_eq!(d.note, filled("achievements.unlocked_on", &date(1_053)));
        all.0[7] = super::super::Entry { percent: 100, got: 0 };
        let v = view(&mut h, &all);
        let d = v.detail.as_ref().unwrap();
        assert!(d.unlocked && d.note == text("achievements.date_unknown"));
    }

    #[test]
    fn days() {
        assert_eq!([0, 951_782_400, 1_797_379_200].map(date), ["1970-01-01", "2000-02-29", "2026-12-16"]);
    }
}
