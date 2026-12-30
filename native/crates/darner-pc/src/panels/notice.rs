//! Words that come over the picture by themselves for a few seconds: an achievement, a picture taken.
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::page::*;
use super::theme::{IND_ACCENT_HOVER, IND_BRASS, IND_INK, IND_SURFACE};
use super::{Event, lock, tell};

/// How long each is seen.
const STAYS: Duration = Duration::from_secs(6);
/// How long one is seen that says why the game may not go on: it can come while somebody waits for the game to begin and looks away.
const LASTS: Duration = Duration::from_secs(40);
/// How long what a key just did is seen.
const BRIEF: Duration = Duration::from_millis(1800);
/// So many may wait; what comes then is only in the log.
const MOST: usize = 16;

/// How a notice is drawn. Only the achievement unlock uses the Purple Haze unlock page; every
/// other notice keeps the existing shared notice look.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Style {
    Normal,
    Achievement,
}

/// What one says: a line in small letters, and what it is about.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Notice {
    /// (Nothing: only the text, and for a shorter time.)
    head: String,
    text: String,
    stays: Duration,
    style: Style,
}

static WAITING: Mutex<VecDeque<Notice>> = Mutex::new(VecDeque::new());
static AT_ONCE: Mutex<Option<Notice>> = Mutex::new(None);

/// Shows it as soon as those before it have been seen. From any thread; it does not wait.
pub(crate) fn show(head: impl Into<String>, text: impl Into<String>) {
    put(Notice { head: head.into(), text: text.into(), stays: STAYS, style: Style::Normal });
}

/// The same for what may keep the game from going on: it is seen for longer.
pub(crate) fn lasting(head: impl Into<String>, text: impl Into<String>) {
    put(Notice { head: head.into(), text: text.into(), stays: LASTS, style: Style::Normal });
}

/// An achievement unlocked: same six-second queue and placement as a notice, with the Indica
/// Purple Haze unlock look used only by this notification.
fn achievement_notice(head: impl Into<String>, text: impl Into<String>) -> Notice {
    Notice { head: head.into(), text: text.into(), stays: STAYS, style: Style::Achievement }
}

pub(crate) fn achievement(head: impl Into<String>, text: impl Into<String>) {
    put(achievement_notice(head, text));
}

/// Whether one waits to be seen. (One may come before there is anybody to show it.)
pub(super) fn waits() -> bool {
    !lock(&WAITING).is_empty()
}

fn put(notice: Notice) {
    tracing::info!("notice: {}: {}", notice.head, notice.text);
    let mut waiting = lock(&WAITING);
    if waiting.len() < MOST {
        waiting.push_back(notice);
        drop(waiting);
        tell(Event::Changed);
    }
}

/// Shows what a key just did, at once and in the place of what is seen: that comes again afterwards, unless it was one of these.
pub(crate) fn brief(text: &str) {
    tracing::info!("notice: {text}");
    *lock(&AT_ONCE) = Some(Notice { head: String::new(), text: text.into(), stays: BRIEF, style: Style::Normal });
    tell(Event::Changed);
}

/// The one that is seen, and until when.
#[derive(Default)]
pub(super) struct Notices {
    now: Option<(Notice, Instant)>,
}

impl Notices {
    pub(super) fn until(&self) -> Option<Instant> {
        self.now.as_ref().map(|&(_, until)| until)
    }

    /// Goes on to the next one when it is time. Whether another is seen now, or none any more.
    pub(super) fn turn(&mut self, now: Instant) -> bool {
        let at_once = lock(&AT_ONCE).take();
        let mut waiting = lock(&WAITING);
        if let Some(brief) = at_once {
            self.interrupt(brief, &mut waiting, now);
            return true;
        }
        self.turn_with(&mut waiting, now)
    }

    fn interrupt(&mut self, brief: Notice, waiting: &mut VecDeque<Notice>, now: Instant) {
        if let Some((seen, until)) = self.now.replace((brief, now + BRIEF))
            && !seen.head.is_empty()
            && now < until
        {
            waiting.push_front(seen);
        }
    }

    fn turn_with(&mut self, waiting: &mut VecDeque<Notice>, now: Instant) -> bool {
        if self.until().is_some_and(|until| now < until) {
            return false;
        }
        let before = self.now.take().is_some();
        self.now = waiting.pop_front().map(|notice| {
            let until = now + notice.stays;
            (notice, until)
        });
        before || self.now.is_some()
    }

    pub(super) fn page(&self) -> Option<Page> {
        let (notice, _) = self.now.as_ref()?;
        if notice.style == Style::Achievement {
            return Some(unlock_page(notice));
        }
        const MARGIN: f32 = 1.0;
        let letters = notice.text.chars().count().max(notice.head.chars().count()) as f32;
        let wide = (0.62 * letters + 2.0 * MARGIN).clamp(16.0, 44.0);
        let mut p = Page::wide(wide);
        p.more(0.5);
        if !notice.head.is_empty() {
            let y = p.more(1.4);
            p.words([MARGIN, y], [wide - 2.0 * MARGIN, 1.4], &*notice.head, How::of(VALUE).em(0.85).bold());
        }
        let y = p.more(1.7);
        p.words([MARGIN, y], [wide - 2.0 * MARGIN, 1.7], &*notice.text, How::of(TEXT).bold());
        p.more(0.5);
        p.fill([0.0, 0.0], [0.24, p.size[1]], ACCENT);
        Some(p)
    }
}

const UNLOCK_MARGIN: f32 = 1.0;
const UNLOCK_ICON_INSET: f32 = 0.05;
const UNLOCK_ICON_W: f32 = 1.45;
const UNLOCK_ICON_GAP: f32 = 0.55;
const UNLOCK_ICON_H: f32 = 1.64;

/// Indica Purple Haze unlock toast: compact bottom-center two-line layout, dark `IND_SURFACE`
/// ground, violet accent bar/heading, small original simple trophy glyph back at the original
/// left gutter, and both text lines individually centered on a common axis in the room between
/// that gutter and the right padding. The two-line block stays vertically centered.
/// Used only by notice style Achievement; all other notices keep the existing shared page.
fn unlock_page(notice: &Notice) -> Page {
    let letters = notice.text.chars().count().max(notice.head.chars().count()) as f32;
    let wide = (0.62 * letters + 2.0 * UNLOCK_MARGIN + UNLOCK_ICON_W + UNLOCK_ICON_GAP).clamp(18.0, 46.0);
    let mut p = Page::wide(wide);
    p.more(0.5);
    let head_y = p.more(1.4);
    let body_y = p.more(1.7);
    p.more(0.5);
    p.fill([0.0, 0.0], [wide, p.size[1]], IND_SURFACE);
    p.fill([0.0, 0.0], [0.22, p.size[1]], IND_ACCENT_HOVER);
    let icon_x = UNLOCK_MARGIN + UNLOCK_ICON_INSET;
    let icon_y = (p.size[1] - UNLOCK_ICON_H) * 0.5;
    p.marks.push(Mark::Trophy { at: [icon_x, icon_y], size: [UNLOCK_ICON_W, UNLOCK_ICON_H], colour: IND_ACCENT_HOVER });
    let text_x = UNLOCK_MARGIN + UNLOCK_ICON_W + UNLOCK_ICON_GAP;
    let room = wide - text_x - UNLOCK_MARGIN;
    if !notice.head.is_empty() {
        p.words([text_x, head_y], [room, 1.4], &*notice.head, How::of(IND_BRASS).em(0.85).bold().at(Side::Middle));
    }
    p.words([text_x, body_y], [room, 1.7], &*notice.text, How::of(IND_INK).bold().at(Side::Middle));
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_after_the_other_each_for_its_time() {
        let of = |text: &str| Notice { head: "head".into(), text: text.into(), stays: STAYS, style: Style::Normal };
        let mut waiting = VecDeque::from([of("first"), of("second")]);
        let (mut notices, t) = (Notices::default(), Instant::now());
        assert!(notices.page().is_none());
        assert!(notices.turn_with(&mut waiting, t));
        assert_eq!(notices.page().unwrap().text(), ["head", "first"]);
        assert!(!notices.turn_with(&mut waiting, t + STAYS / 2));
        assert!(notices.turn_with(&mut waiting, t + STAYS));
        assert_eq!(notices.page().unwrap().text(), ["head", "second"]);
        assert!(notices.turn_with(&mut waiting, t + 2 * STAYS));
        assert!(notices.page().is_none() && !notices.turn_with(&mut waiting, t + 3 * STAYS));
        // One that matters more is still there when others would be gone.
        waiting.push_back(Notice { stays: LASTS, ..of("third") });
        assert!(notices.turn_with(&mut waiting, t + 4 * STAYS));
        assert!(!notices.turn_with(&mut waiting, t + 6 * STAYS) && notices.page().unwrap().text() == ["head", "third"]);
        assert!(notices.turn_with(&mut waiting, t + 4 * STAYS + LASTS) && notices.page().is_none());
    }

    #[test]
    fn what_a_key_did_is_seen_at_once_and_the_last_of_it_only() {
        let of = |head: &str, text: &str| Notice { head: head.into(), text: text.into(), stays: if head.is_empty() { BRIEF } else { STAYS }, style: Style::Normal };
        let mut waiting = VecDeque::from([of("head", "first")]);
        let (mut notices, t) = (Notices::default(), Instant::now());
        notices.turn_with(&mut waiting, t);
        notices.interrupt(of("", "on"), &mut waiting, t + STAYS / 2);
        notices.interrupt(of("", "off"), &mut waiting, t + STAYS / 2);
        assert_eq!(notices.page().unwrap().text(), ["off"]);
        assert!(!notices.turn_with(&mut waiting, t + STAYS / 2 + BRIEF / 2));
        assert!(notices.turn_with(&mut waiting, t + STAYS / 2 + BRIEF));
        assert_eq!(notices.page().unwrap().text(), ["head", "first"]);
    }

    #[test]
    fn unlock_notice_is_purple_haze_with_trophy_while_other_notices_keep_shared_style() {
        let unlock = achievement_notice("Achievement unlocked", "Like paradise · 5 G");
        let normal = Notice { head: "head".into(), text: "text".into(), stays: STAYS, style: Style::Normal };
        let up = unlock_page(&unlock);
        let (mut notices, t) = (Notices::default(), Instant::now());
        let mut waiting = VecDeque::from([normal.clone()]);
        assert!(notices.turn_with(&mut waiting, t));
        let normal_page = notices.page().unwrap();
        assert!(normal_page.marks.iter().all(|m| !matches!(m, Mark::Trophy { .. })), "unrelated notices keep current look");
        assert!(normal_page.marks.iter().any(|m| matches!(m, Mark::Box { colour, .. } if *colour == ACCENT)), "normal notice keeps old accent");
        assert_eq!(normal_page.text(), ["head", "text"]);

        assert!(up.marks.iter().any(|m| matches!(m, Mark::Box { colour, .. } if *colour == IND_SURFACE)), "dark Purple Haze ground");
        assert!(up.marks.iter().any(|m| matches!(m, Mark::Box { colour, .. } if *colour == IND_ACCENT_HOVER)), "violet accent bar");
        let trophy = up.marks.iter().find_map(|m| if let Mark::Trophy { at, size, colour } = m { Some((*at, *size, *colour)) } else { None }).expect("small trophy glyph");
        assert_eq!(trophy.2, IND_ACCENT_HOVER);
        let ink: Vec<Colour> = up.marks.iter().filter_map(|m| if let Mark::Words { how, .. } = m { Some(how.colour) } else { None }).collect();
        assert_eq!(ink, vec![IND_BRASS, IND_INK], "violet heading + clear name/Gamerscore ink");
        let texts = up.text();
        assert_eq!(texts, ["Achievement unlocked", "Like paradise · 5 G"]);
        assert!(!texts.iter().any(|t| t == &"INDICA" || t == &"Indica"), "no logo/extra labels");
        // Trophy is back at the original left gutter; both lines are individually centered on
        // one common axis in the room between that gutter and the right padding; the two-line
        // block and trophy are vertically centered.
        let words: Vec<([f32; 2], [f32; 2], Side)> = up.marks.iter().filter_map(|m| if let Mark::Words { at, size, how, .. } = m { Some((*at, *size, how.side)) } else { None }).collect();
        assert_eq!(words.len(), 2);
        let text_x = UNLOCK_MARGIN + UNLOCK_ICON_W + UNLOCK_ICON_GAP;
        let room = up.size[0] - text_x - UNLOCK_MARGIN;
        assert!(words.iter().all(|(at, sz, side)| at[0] == text_x && sz[0] == room && *side == Side::Middle), "both lines centered in common room between trophy gutter and right padding");
        let centers: Vec<f32> = words.iter().map(|(at, sz, _)| at[0] + sz[0] * 0.5).collect();
        assert!((centers[0] - centers[1]).abs() < 0.001, "common centered axis");
        let (tat, tsz, _) = trophy;
        assert!((tat[0] - (UNLOCK_MARGIN + UNLOCK_ICON_INSET)).abs() < 0.001, "trophy back at original left gutter");
        assert!((tat[1] + tsz[1] * 0.5 - up.size[1] * 0.5).abs() < 0.001, "trophy vertically centered");
        let block_top = words.iter().map(|(at, _, _)| at[1]).fold(f32::INFINITY, f32::min);
        let block_bottom = words.iter().map(|(at, sz, _)| at[1] + sz[1]).fold(f32::NEG_INFINITY, f32::max);
        assert!(((block_top + block_bottom) * 0.5 - up.size[1] * 0.5).abs() < 0.001, "two-line block vertically centered");
        let gutter = text_x - (tat[0] + tsz[0]);
        assert!((gutter - (UNLOCK_ICON_GAP - UNLOCK_ICON_INSET)).abs() < 0.001 && gutter >= 0.5, "reserved icon gutter; no overlap");
    }

    #[test]
    fn unlock_keeps_six_second_queue_and_fits_long_localized_names_and_small_viewports() {
        assert_eq!(STAYS, Duration::from_secs(6));
        let long_head = "Достижение получено";
        let long_name = "Зарабатывать надо деньги, а не признание · 15 G";
        let long = achievement_notice(long_head, long_name);
        let mut waiting = VecDeque::from([long.clone(), achievement_notice("Erfolg freigeschaltet", "Die Wahrheit ist irgendwo da draußen · 15 G")]);
        let (mut notices, t) = (Notices::default(), Instant::now());
        assert!(notices.turn_with(&mut waiting, t));
        assert_eq!(notices.until(), Some(t + Duration::from_secs(6)));
        assert!(!notices.turn_with(&mut waiting, t + Duration::from_secs(5)));
        assert!(notices.turn_with(&mut waiting, t + Duration::from_secs(6)));
        assert_eq!(notices.page().unwrap().text()[0], "Erfolg freigeschaltet");
        let page = unlock_page(&long);
        assert!(page.size[0] <= 46.0 && page.text() == [long_head, long_name]);
        for picture in [[2560u32, 1440u32], [1920, 1080], [1280, 720], [1024, 576]] {
            let [fw, fh] = picture.map(|n| n as f32);
            let em = (fh / 64.0).min(0.94 * fw / page.size[0]).min(0.94 * fh / page.size[1]).max(6.0);
            let (size, texels) = crate::panels::paint::paint(&page, em).expect("unlock page paints at small viewport");
            assert!(size[0] as f32 <= fw && size[1] as f32 <= fh, "fits {picture:?}: {size:?}");
            assert_eq!(texels.len(), (size[0] * size[1]) as usize);
            assert!(texels.iter().any(|&t| t >> 24 >= 240), "painted pixels present");
        }
    }
}
