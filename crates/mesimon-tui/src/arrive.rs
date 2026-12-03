//! How new words arrive on the ticket page's conversation (T-1601).
//!
//! Three things, each bounded so it never runs behind the agent:
//!
//! - **Line by line.** Rows added at the conversation's foot, under a reader
//!   who follows it, come in a few at a time: a step every `LINE_MS`, at most
//!   `MAX_STEPS` steps, so the last row is in place `LINE_MS × MAX_STEPS` after
//!   it landed however many came. More rows than steps go several to a step.
//!   Another arrival mid-way starts the rest again from where the eye is. The
//!   window always reaches the true end (the person: always follow).
//! - **The thinking block.** The newest thought of a turn still running is
//!   drawn in one bounded block at the conversation's foot, never as rows of
//!   its own; held, still, for `HOLD_MS` across the turn's end, so the zone
//!   does not shrink and grow again while the reply is on its way.
//! - **In place.** Words that change in a row of the foot (the block's, the
//!   working row's) cross over left to right in `WIPE_MS`: the new words
//!   come in over the old ones as they go, never a blank row between them.
//!
//! Nothing here asks for the 16 ms frames (`App::animating`): each frame it
//! wants is booked on the frame clock (`frame_clock::after_ms`), and a frame
//! that changes nothing writes nothing (`quiet.rs`).

use std::collections::HashMap;
use std::rc::Rc;

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// A line-by-line step.
pub(crate) const LINE_MS: u64 = 35;
/// The most steps an arrival takes: its last row is in place by
/// `LINE_MS × MAX_STEPS` (420 ms), so the page is never further behind.
pub(crate) const MAX_STEPS: usize = 12;
/// How long the thinking block stays, still, after its turn ends while the
/// reply is on its way.
pub(crate) const HOLD_MS: u64 = 500;
/// Changed words cross over in this long.
pub(crate) const WIPE_MS: u64 = 360;
/// A crossover's frames.
pub(crate) const WIPE_STEP_MS: u64 = 40;
/// Cells over which the crossover's front softens.
const WIPE_EDGE: f32 = 5.0;
/// agy dates a step by its start, in whole seconds (T-1549): a thought dated
/// up to this long before its turn began is still the turn's.
pub(crate) const STALE_SLACK_MS: u64 = 1_000;

/// One arrival coming in: `from` rows are visible at `at`, then `per` more
/// every `LINE_MS` until `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Reveal {
    pub from: usize,
    pub to: usize,
    pub at: u64,
    pub per: usize,
}

impl Reveal {
    pub(crate) fn new(from: usize, to: usize, at: u64) -> Self {
        let per = to.saturating_sub(from).div_ceil(MAX_STEPS).max(1);
        Reveal { from: from.saturating_add(per).min(to), to, at, per }
    }

    /// The rows drawn at `now`: the first step's at once.
    pub(crate) fn end(&self, now: u64) -> usize {
        let steps = (now.saturating_sub(self.at) / LINE_MS) as usize;
        self.from.saturating_add(steps.saturating_mul(self.per)).min(self.to)
    }

    /// When the next step is due, while one is.
    pub(crate) fn next_in(&self, now: u64) -> Option<u64> {
        (self.end(now) < self.to).then(|| LINE_MS - now.saturating_sub(self.at) % LINE_MS)
    }
}

/// What the last frame drew of a conversation: its document, the message
/// it began with (an earlier page landing on top changes it), its rows and
/// width, and how many of its rows were drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tail {
    key: u64,
    first: (u64, usize),
    total: usize,
    width: usize,
    shown: usize,
    frame: u64,
}

/// The thinking block's words as the running turn last showed them.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen {
    session: uuid::Uuid,
    text: String,
    at: u64,
    body: usize,
}

/// The conversation's rows with the block under them, built once per
/// conversation, words and width.
struct BlockDoc {
    base: Rc<Vec<Line<'static>>>,
    text: String,
    width: usize,
    held: bool,
    rows: Rc<Vec<Line<'static>>>,
}

/// Words crossing over in one row of the foot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Wipe {
    old: String,
    new: String,
    at: u64,
    /// The frame that last drew the row.
    drawn: u64,
}

/// The ticket page's arrivals, kept beside its pager (`App::page_arrive`).
#[derive(Default)]
pub(crate) struct Arrive {
    /// The block the last `conversation` laid on: its document, that
    /// document's rows, its words, whether the turn runs and the whole
    /// thought on one line, uncut.
    pub(crate) drawn_block: Option<(u64, usize, String, bool, String)>,
    tail: Option<Tail>,
    reveal: Option<(u64, Reveal)>,
    seen: Option<Seen>,
    block: Option<BlockDoc>,
    wipes: HashMap<u64, Wipe>,
    /// Frames drawn so far (`next_frame`).
    frame: u64,
}

impl Arrive {
    /// A frame begins (`ui::draw`). A row the last frame did not draw is
    /// forgotten: words seen again after it was off the screen (another
    /// turn, a page left and come back to, a reader paged up) are simply
    /// there, never crossing over from what it said before.
    pub(crate) fn next_frame(&mut self) {
        let last = self.frame;
        self.frame += 1;
        self.wipes.retain(|_, w| w.drawn == last);
        if self.tail.is_some_and(|t| t.frame != last) {
            self.tail = None;
            self.reveal = None;
        }
    }

    /// How many of a conversation's `total` rows to draw this frame. A
    /// follower (`eligible`) of the same document, at the same width, whose
    /// rows grew at the end, gets them line by line; anything else is drawn
    /// whole, as it is: the first draw, rows gone, an earlier page landing
    /// on top, a resize, a reader paged up.
    pub(crate) fn visible(
        &mut self,
        key: u64,
        first: (u64, usize),
        total: usize,
        width: usize,
        now: u64,
        eligible: bool,
    ) -> usize {
        let last = self.tail.filter(|t| t.key == key && t.width == width && t.first == first);
        let running = self.reveal.filter(|(k, _)| *k == key).map(|(_, r)| r);
        let shown = match last.filter(|_| eligible) {
            Some(t) => {
                let eye = running.map_or(t.shown, |r| r.end(now));
                if total <= eye {
                    self.reveal = None;
                    total
                } else {
                    let r = match running {
                        Some(r) if r.to == total => r,
                        _ => Reveal::new(eye, total, now),
                    };
                    let end = r.end(now);
                    self.reveal = (end < total).then_some((key, r));
                    end
                }
            }
            None => {
                self.reveal = None;
                total
            }
        };
        self.tail = Some(Tail { key, first, total, width, shown, frame: self.frame });
        shown
    }

    /// When the running arrival's next step is due.
    pub(crate) fn next_in(&self, now: u64) -> Option<u64> {
        self.reveal.and_then(|(_, r)| r.next_in(now))
    }

    /// Carry an active reveal's visible and final rows into the new layout.
    /// Keep its next step on the original clock, even between two frames.
    pub(crate) fn history_changed(
        &mut self,
        key: u64,
        first: (u64, usize),
        now: u64,
        restore_row: impl Fn(usize) -> Option<usize>,
    ) {
        let Some(tail) = self.tail.filter(|t| t.key == key) else { return };
        let restored = self.reveal.and_then(|(_, r)| {
            let end = r.end(now);
            let left = r.to.saturating_sub(end).div_ceil(r.per);
            if left == 0 {
                return None;
            }
            // A reveal counts rows; its anchor is the last row included.
            let from = restore_row(end - 1)? + 1;
            let to = restore_row(r.to - 1)? + 1;
            let per = r.per.max(to.saturating_sub(from).div_ceil(left));
            let at = now - now.saturating_sub(r.at) % LINE_MS;
            Some(Reveal { from, to, at, per })
        });
        self.reveal = restored.map(|r| (key, r));
        self.tail = restored.map(|r| Tail { first, shown: r.from, total: r.to, ..tail });
    }

    /// Whether an arrival is coming in on document `key`.
    #[cfg(test)]
    pub(crate) fn revealing(&self, key: u64) -> bool {
        self.reveal.is_some_and(|(k, _)| k == key)
    }

    /// A key, a click or the wheel: whatever is coming in is all there
    /// before the press acts. The document and its whole length, when an
    /// arrival was cut short.
    pub(crate) fn land(&mut self) -> Option<(u64, usize)> {
        let (key, _) = self.reveal.take()?;
        let t = self.tail.as_mut().filter(|t| t.key == key)?;
        t.shown = t.total;
        Some((key, t.total))
    }

    /// The thinking block's words this frame and whether they are live
    /// (the turn runs) or held (it just ended). `since` is when the turn
    /// began; a thought from before it is an earlier turn's. `body` is the
    /// conversation's rows without the block: the reply landing ends a hold.
    pub(crate) fn block(
        &mut self,
        session: uuid::Uuid,
        running: bool,
        since: Option<u64>,
        thought: Option<(&str, Option<u64>)>,
        body: usize,
        now: u64,
    ) -> Option<(String, bool)> {
        if running {
            let current = thought.filter(|(_, ms)| match (*ms, since) {
                (Some(ms), Some(since)) => ms.saturating_add(STALE_SLACK_MS) >= since,
                _ => true,
            });
            let Some((text, _)) = current else {
                self.seen = None;
                return None;
            };
            self.seen = Some(Seen { session, text: text.to_string(), at: now, body });
            return Some((text.to_string(), true));
        }
        let held = self.seen.as_ref().filter(|s| {
            s.session == session && s.body == body && now.saturating_sub(s.at) < HOLD_MS
        });
        match held {
            Some(s) => Some((s.text.clone(), false)),
            None => {
                self.seen = None;
                None
            }
        }
    }

    /// When a held block goes.
    pub(crate) fn hold_left(&self, now: u64) -> Option<u64> {
        let s = self.seen.as_ref()?;
        HOLD_MS.checked_sub(now.saturating_sub(s.at)).filter(|&ms| ms > 0)
    }

    /// `base` with the block's rows under it, built by `rows` only when the
    /// conversation, the words or the width changed.
    pub(crate) fn block_doc(
        &mut self,
        base: &Rc<Vec<Line<'static>>>,
        text: &str,
        width: usize,
        held: bool,
        rows: impl FnOnce() -> Vec<Line<'static>>,
    ) -> Rc<Vec<Line<'static>>> {
        if let Some(b) = self.block.as_ref().filter(|b| {
            Rc::ptr_eq(&b.base, base) && b.text == text && b.width == width && b.held == held
        }) {
            return Rc::clone(&b.rows);
        }
        let mut all = Vec::with_capacity(base.len() + 3);
        all.extend(base.iter().cloned());
        all.extend(rows());
        let rows = Rc::new(all);
        self.block = Some(BlockDoc {
            base: Rc::clone(base),
            text: text.to_string(),
            width,
            held,
            rows: Rc::clone(&rows),
        });
        rows
    }

    /// The words of row `slot` this frame: `Some((old, ms))` while they cross
    /// over from `old`, `ms` into it. Words seen for the first time, or with
    /// `motion` off, are simply there.
    pub(crate) fn wipe(
        &mut self,
        slot: u64,
        words: &str,
        now: u64,
        motion: bool,
    ) -> Option<(String, u64)> {
        let frame = self.frame;
        let w = self.wipes.entry(slot).or_insert_with(|| Wipe {
            old: String::new(),
            new: words.to_string(),
            at: 0,
            drawn: frame,
        });
        w.drawn = frame;
        if w.new != words {
            let old = std::mem::replace(&mut w.new, words.to_string());
            (w.old, w.at) = if motion { (old, now) } else { (String::new(), 0) };
        }
        let ms = now.saturating_sub(w.at);
        (motion && !w.old.is_empty() && ms < WIPE_MS).then(|| (w.old.clone(), ms))
    }
}

/// Cubic ease-out: a front that leaves at once and settles.
fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// `new` crossing over `old` (`ms` into `WIPE_MS`), left to right, in `ink`
/// over the page's ground: cells the front has passed hold the new words,
/// coming up from the ground over the front's soft edge, and the cells ahead
/// of it still hold the old words, going down toward the ground. No cell is
/// ever empty that either holds a word.
pub(crate) fn wipe_spans(
    theme: &crate::theme::Theme,
    old: &str,
    new: &str,
    ms: u64,
    ink: Color,
) -> Vec<Span<'static>> {
    let t = ms as f32 / WIPE_MS as f32;
    let cells = new.width().max(old.width()) as f32;
    let front = -WIPE_EDGE + (cells + 2.0 * WIPE_EDGE) * ease_out(t);
    let mut out = Vec::new();
    let mut at = 0usize;
    for g in new.graphemes(true) {
        let d = front - at as f32;
        if d <= 0.0 {
            break;
        }
        let keep = (d / WIPE_EDGE).min(1.0);
        out.push(Span::styled(
            g.to_string(),
            Style::default().fg(theme.recede_ground_by(ink, 0.25 + 0.75 * keep)),
        ));
        at += g.width();
    }
    // The old words from the first cell the front has not passed: where the
    // new words are shorter, the cells it passed are left to the ground.
    let from = at.max(front.max(0.0).ceil() as usize);
    let old_ink = theme.recede_ground_by(ink, 1.0 - 0.6 * ease_out(t));
    let mut cell = 0usize;
    let mut rest = " ".repeat(from - at);
    for g in old.graphemes(true) {
        if cell >= from {
            rest.push_str(g);
        } else if cell + g.width() > from {
            // A wide old cell the front half passed: a space keeps the
            // columns.
            rest.push(' ');
        }
        cell += g.width();
    }
    let rest = if rest.trim().is_empty() { String::new() } else { rest };
    if !rest.is_empty() {
        out.push(Span::styled(rest, Style::default().fg(old_ink)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: u64 = 7;

    fn drawn(a: &mut Arrive, total: usize, now: u64) -> usize {
        a.visible(K, (1, 0), total, 80, now, true)
    }

    #[test]
    fn a_few_rows_come_in_one_a_step() {
        let mut a = Arrive::default();
        assert_eq!(drawn(&mut a, 20, 0), 20, "the first draw is whole");
        assert_eq!(drawn(&mut a, 24, 1_000), 21, "the first step is at once");
        assert_eq!(a.next_in(1_000), Some(LINE_MS));
        assert_eq!(drawn(&mut a, 24, 1_000 + LINE_MS), 22);
        assert_eq!(drawn(&mut a, 24, 1_000 + 2 * LINE_MS), 23);
        assert_eq!(drawn(&mut a, 24, 1_000 + 3 * LINE_MS), 24);
        assert_eq!(a.next_in(1_000 + 3 * LINE_MS), None, "landed: no frame asked for");
        assert!(!a.revealing(K));
    }

    #[test]
    fn many_rows_go_several_to_a_step_and_never_take_longer_than_the_ceiling() {
        for added in [13, 30, 100, 2_000] {
            let mut a = Arrive::default();
            drawn(&mut a, 10, 0);
            let mut now = 1_000;
            let mut steps = 0;
            let mut last = 10;
            loop {
                let shown = drawn(&mut a, 10 + added, now);
                assert!(shown > last || shown == 10 + added, "{added}: every step moves");
                last = shown;
                steps += 1;
                match a.next_in(now) {
                    Some(ms) => now += ms,
                    None => break,
                }
            }
            assert_eq!(last, 10 + added);
            assert!(steps <= MAX_STEPS, "{added}: {steps} steps");
            assert!(now - 1_000 < LINE_MS * MAX_STEPS as u64, "{added}: {} ms", now - 1_000);
        }
    }

    #[test]
    fn another_arrival_mid_way_retargets_from_the_eye_and_nothing_queues() {
        let mut a = Arrive::default();
        drawn(&mut a, 10, 0);
        assert_eq!(drawn(&mut a, 22, 1_000), 11);
        assert_eq!(drawn(&mut a, 22, 1_000 + 4 * LINE_MS), 15);
        // 30 more rows while 7 were still to come.
        let at = 1_000 + 4 * LINE_MS + 10;
        assert_eq!(drawn(&mut a, 52, at), 15 + 37usize.div_ceil(MAX_STEPS));
        let mut now = at;
        while let Some(ms) = a.next_in(now) {
            now += ms;
            drawn(&mut a, 52, now);
        }
        assert_eq!(drawn(&mut a, 52, now), 52);
        assert!(now - at < LINE_MS * MAX_STEPS as u64, "done within the ceiling of the latest");
    }

    #[test]
    fn anything_but_a_follower_s_growth_at_the_end_is_drawn_whole() {
        let mut a = Arrive::default();
        drawn(&mut a, 10, 0);
        assert_eq!(a.visible(K, (1, 0), 14, 80, 10, false), 14, "not following");
        assert_eq!(a.visible(K, (0, 0), 20, 80, 20, true), 20, "an earlier page on top");
        assert_eq!(a.visible(K, (0, 0), 24, 100, 30, true), 24, "a resize");
        assert_eq!(a.visible(K + 1, (0, 0), 30, 100, 40, true), 30, "another document");
        assert_eq!(a.visible(K + 1, (0, 0), 25, 100, 50, true), 25, "rows gone");
        assert!(!a.revealing(K) && !a.revealing(K + 1));
    }

    #[test]
    fn a_press_lands_the_arrival_whole() {
        let mut a = Arrive::default();
        drawn(&mut a, 10, 0);
        drawn(&mut a, 30, 1_000);
        assert!(a.revealing(K));
        assert_eq!(a.land(), Some((K, 30)));
        assert_eq!(a.land(), None, "nothing more to land");
        assert_eq!(drawn(&mut a, 30, 1_010), 30);
    }

    #[test]
    fn the_block_is_the_running_turn_s_and_holds_across_its_end_until_the_reply() {
        let s = uuid::Uuid::from_u128(1);
        let mut a = Arrive::default();
        let since = Some(10_000);
        // A thought from an earlier turn is not this one's.
        assert_eq!(a.block(s, true, since, Some(("old", Some(8_500))), 5, 10_100), None);
        // A thought dated the same second the turn began, before it, is.
        assert_eq!(
            a.block(s, true, since, Some(("new", Some(9_400))), 5, 10_200),
            Some(("new".into(), true))
        );
        assert_eq!(
            a.block(s, true, since, Some(("undated", None)), 5, 10_300).unwrap().0,
            "undated"
        );
        // The turn ends: held, still, while the conversation is as it was.
        assert_eq!(a.block(s, false, since, None, 5, 10_500), Some(("undated".into(), false)));
        assert_eq!(a.hold_left(10_500), Some(HOLD_MS - 200));
        assert_eq!(a.block(s, false, since, None, 5, 10_300 + HOLD_MS), None, "the hold ends");
        // The reply ends a hold at once.
        a.block(s, true, since, Some(("again", None)), 5, 20_000);
        assert_eq!(a.block(s, false, since, None, 9, 20_010), None);
        // So does another session.
        a.block(s, true, since, Some(("again", None)), 5, 30_000);
        assert_eq!(a.block(uuid::Uuid::from_u128(2), false, since, None, 5, 30_010), None);
    }

    #[test]
    fn changed_words_cross_over_only_with_motion_and_only_for_a_while() {
        let mut a = Arrive::default();
        assert_eq!(a.wipe(1, "first", 0, true), None, "first seen: simply there");
        assert_eq!(a.wipe(1, "second", 100, true), Some(("first".into(), 0)));
        assert_eq!(a.wipe(1, "second", 200, true), Some(("first".into(), 100)));
        assert_eq!(a.wipe(1, "second", 100 + WIPE_MS, true), None);
        assert_eq!(a.wipe(1, "third", 1_000, false), None, "motion off");
        assert_eq!(a.wipe(1, "third", 1_010, true), None, "and it does not play later");
    }

    #[test]
    fn a_row_off_the_screen_for_a_frame_comes_back_without_its_old_words() {
        let mut a = Arrive::default();
        a.next_frame();
        assert_eq!(a.wipe(1, "turn one", 0, true), None);
        a.next_frame();
        assert_eq!(a.wipe(1, "turn one", 100, true), None);
        // A frame that does not draw the row (the reply, the board, a page up).
        a.next_frame();
        a.next_frame();
        assert_eq!(a.wipe(1, "turn two", 60_000, true), None, "simply there");
        // Drawn on consecutive frames, a change still crosses over.
        a.next_frame();
        assert_eq!(a.wipe(1, "turn two, later", 60_100, true), Some(("turn two".into(), 0)));
    }

    #[test]
    fn a_crossover_never_leaves_a_cell_empty_that_a_word_holds() {
        let theme = crate::theme::Theme::new(
            crate::theme::Flavor::Graphite,
            crate::theme::Profile::TrueColor,
        );
        let (old, new) = ("Reading main.rs", "Patching strip_hints in live.rs");
        for ms in (0..=WIPE_MS).step_by(20) {
            let spans = wipe_spans(&theme, old, new, ms, Color::Rgb(180, 180, 180));
            let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
            // Every cell the shorter words cover holds a word: no blank row,
            // ever, between the old words and the new.
            assert!(text.width() >= old.width().min(new.width()), "{ms}: {text:?}");
        }
        // Longer old words go as the front passes them.
        let shorter: String = wipe_spans(&theme, new, old, WIPE_MS, Color::Rgb(1, 2, 3))
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(shorter, old);
        let done: String = wipe_spans(&theme, old, new, WIPE_MS, Color::Rgb(1, 2, 3))
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(done, new, "settled: the new words alone");
        let start: String = wipe_spans(&theme, old, new, 0, Color::Rgb(1, 2, 3))
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(start, old, "at its start: the old words alone");
    }
}
