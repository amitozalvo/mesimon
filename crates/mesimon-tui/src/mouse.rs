//! The pointer (T-716): what the last frame put where, so a click, the
//! wheel and a hover land on exactly what the person sees.
//!
//! The draw records a [`Spot`] for everything a pointer can stand on — a
//! card, a column's header, a row of the open list — and `ui::draw` adds
//! every key hint left visible on the finished frame (`scrape_hints`), so
//! a hint that is drawn is a hint that clicks, on any surface that spells
//! one through `chrome::hint_spans`. Nothing here acts: `App::on_mouse`
//! turns a spot into the keypress it stands for, through the same keymap a
//! key goes through, so a click can do nothing a key could not.
//!
//! Dialogs stack: each frame `ui::dialog::frame` draws opens a layer, and
//! only the top layer's spots answer. A click off the top dialog is that
//! dialog's Esc — except on the footer's own keys, which stay reachable
//! under any dialog.

use std::cell::RefCell;

use mesimon_core::keymap::{HeaderChip, Key};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier};
use unicode_width::UnicodeWidthStr;

use crate::theme::Theme;

/// A cell on screen, `(x, y)`.
pub(crate) type At = (u16, u16);

/// What a spot stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    /// A key hint: a click presses the key.
    Key(Key),
    /// The ticket preview's End action, even while End edits a draft.
    PreviewEnd,
    /// The full-screen preview's `raised hand` pill, up or down (T-2029).
    HandPill(bool),
    /// A dialog row, by list index or Duplicate field (Name, Notes, Worktree).
    Row(usize),
    /// A section in the Settings dialog's list, by its place in
    /// `SettingsSection::ALL`.
    Section(usize),
    /// A linked Summary key opens its child.
    Subtask(ulid::Ulid),
    /// A board card.
    Card(ulid::Ulid),
    /// The board's *Add a crown* card (T-2079).
    CrownCard,
    /// An example on a new crown's page, by its place in the list (T-2079).
    Example(usize),
    /// A ticket's pull requests — the card's brief, the page's rows
    /// (T-759): a click is that ticket's `^h`.
    Prs(ulid::Ulid),
    /// A board column's header (or a folded column's title, T-1142).
    Column(usize),
    /// A board column's whole body, for the wheel.
    Lane(usize),
    /// A chip on the board's top row.
    Chip(HeaderChip),
    /// The ticket header's board-wide attention count.
    NeedsYou,
    /// The standing warnings' chip (T-2177), on the board's advisory row
    /// and a ticket page's top row: a click is its `i`.
    Warnings,
    /// A ticket page's rail row, by `rail_idx`.
    Rail(usize),
    /// A tag picker cell, by its row and its cell along it.
    Tag(usize, usize),
    /// A diff's file row, by `file_idx`.
    File(usize),
    /// The row of the one-line field being typed in, and the cell its
    /// cursor stands on: a click moves the cursor by the cells between.
    Field { cursor_x: u16 },
    /// The rows of the ticket page's ask field: its words' `cell`, a row
    /// and a cell along it, is drawn at `at`.
    Ask { at: (u16, u16), cell: (usize, usize) },
    /// The composer's title: cell `x0` shows the title from `skip` cells in.
    Title { x0: u16, skip: u16 },
    /// A note body: cell `(x0, y0)` is displayed row `top`'s first cell.
    Body { x0: u16, y0: u16, top: u16 },
    /// The ticket page's shin: a click blinks it (T-1177). The one spot no
    /// key presses, as the blink is the person playing, not working.
    Shin,
    /// A row of the answer sheet (T-1607), by its index among the rows.
    Answer(usize),
    /// The open hand's foot-row `ask … first` (T-1633): the question back,
    /// on every terminal.
    AnswerClarify,
    /// An earlier occurrence's `→ latest ask` row (T-1607), by its place
    /// among those the page shows.
    Latest(usize),
}

impl Target {
    /// Whether a hover lights it. A lane is only where the wheel turns,
    /// text being typed is not a button, and the shin keeps its own inks.
    fn lit(self) -> bool {
        !matches!(
            self,
            Target::Lane(_)
                | Target::Field { .. }
                | Target::Ask { .. }
                | Target::Title { .. }
                | Target::Body { .. }
                | Target::Shin
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Spot {
    pub rect: Rect,
    pub target: Target,
    /// How many dialogs were open when it was drawn.
    pub layer: usize,
}

/// What the pointer is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hit {
    Spot(Spot),
    /// Off the top dialog: a click there closes it.
    Outside,
    Nothing,
}

/// One frame's spots and dialog layers. `ui::draw` empties it first.
#[derive(Debug, Default)]
pub(crate) struct Map {
    /// The frame's whole area: its last row is the footer.
    area: Rect,
    spots: Vec<Spot>,
    /// Each open dialog's frames, bottom first.
    layers: Vec<Vec<Rect>>,
}

impl Map {
    pub fn clear(&mut self, area: Rect) {
        self.area = area;
        self.spots.clear();
        self.layers.clear();
    }

    /// A dialog frame was drawn: a new layer over everything before it.
    pub fn open(&mut self, frame: Rect) {
        self.layers.push(vec![frame]);
    }

    /// The last frame drawn is part of the dialog under it, not a dialog
    /// of its own — the search picker's preview beside its list.
    pub fn join_top(&mut self) {
        if self.layers.len() >= 2 {
            let top = self.layers.pop().unwrap_or_default();
            if let Some(below) = self.layers.last_mut() {
                below.extend(top);
            }
        }
    }

    /// How many spots are recorded: where `rewind` returns to.
    pub fn mark(&self) -> usize {
        self.spots.len()
    }

    /// Forgets the spots recorded since `mark`: what a draw taken back
    /// recorded.
    pub fn rewind(&mut self, mark: usize) {
        self.spots.truncate(mark);
    }

    /// `target` covers `rect`, on whatever layer is open now.
    pub fn record(&mut self, rect: Rect, target: Target) {
        if rect.width > 0 && rect.height > 0 {
            self.spots.push(Spot { rect, target, layer: self.layers.len() });
        }
    }

    /// The topmost layer whose frames hold `p`, or 0 for the page.
    fn layer_at(&self, p: Position) -> usize {
        self.layers.iter().rposition(|l| l.iter().any(|r| r.contains(p))).map_or(0, |i| i + 1)
    }

    /// `target` covers `rect`, on the layer drawn there — for a spot found
    /// on the finished frame, after every layer is open.
    fn record_found(&mut self, rect: Rect, target: Target) {
        let layer = self.layer_at(rect.as_position());
        self.spots.push(Spot { rect, target, layer });
    }

    /// What `(x, y)` is over. The screen's last row is the footer, whose
    /// keys answer under any dialog.
    pub fn at(&self, x: u16, y: u16) -> Hit {
        let footer_y = self.area.bottom().saturating_sub(1);
        let p = Position { x, y };
        let top = self.layers.len();
        let find = |ok: &dyn Fn(&Spot) -> bool| {
            self.spots.iter().rev().find(|s| s.rect.contains(p) && ok(s)).copied()
        };
        if top == 0 {
            return find(&|_| true).map_or(Hit::Nothing, Hit::Spot);
        }
        if self.layers[top - 1].iter().any(|r| r.contains(p)) {
            return find(&|s| s.layer == top).map_or(Hit::Nothing, Hit::Spot);
        }
        if y == footer_y {
            if let Some(s) = find(&|s| s.layer == 0 && matches!(s.target, Target::Key(_))) {
                return Hit::Spot(s);
            }
        }
        Hit::Outside
    }

    /// Whether any dialog is open.
    pub fn dialog(&self) -> bool {
        !self.layers.is_empty()
    }
}

thread_local! {
    /// The hints this frame's draw spelled (`note_hint`), each as the text
    /// it put on screen, the key a click on it presses, and whether that
    /// text starts bold.
    static HINTS: RefCell<Vec<(String, Key, bool)>> = const { RefCell::new(Vec::new()) };
}

/// A hint was spelled: `show` in bold, then ` word`. `chrome::hint_spans`
/// calls this for every binding whose hint a click can press.
pub(crate) fn note_hint(show: &str, word: &str, key: Key) {
    HINTS.with(|h| h.borrow_mut().push((format!("{show} {word}"), key, true)));
}

/// A key was spelled alone in the ink of the words before it, after a
/// bullet (`∙ ^j`, the summary fold, T-819): those words say what it does,
/// and the bullet is what tells it from running text, as bold does a hint.
/// A spot over the bullet and the key.
pub(crate) fn note_key(show: &str, key: Key) {
    HINTS.with(|h| h.borrow_mut().push((format!("∙ {show}"), key, false)));
}

/// Forget the hints of the frame before.
pub(crate) fn forget_hints() {
    HINTS.with(|h| h.borrow_mut().clear());
}

/// The hints spelled so far, taken: a board drawn inside this frame (the
/// tour's practice board, T-763) spells and scrapes its own in between,
/// and [`restore_hints`] puts these back.
pub(crate) fn stash_hints() -> Vec<(String, Key, bool)> {
    HINTS.with(|h| std::mem::take(&mut *h.borrow_mut()))
}

pub(crate) fn restore_hints(hints: Vec<(String, Key, bool)>) {
    HINTS.with(|h| *h.borrow_mut() = hints);
}

/// Every hint this frame spelled that is still whole on `buf` — not cut by
/// a frame's edge, not drawn over by a dialog — recorded as a spot over
/// its key and its word. A hint's key is bold (06 §5.1 clause 3), which is
/// what tells it from the same words in running text.
pub(crate) fn scrape_hints(buf: &Buffer, map: &mut Map) {
    let mut hints = HINTS.with(|h| std::mem::take(&mut *h.borrow_mut()));
    hints.sort_by(|a, b| a.0.cmp(&b.0));
    hints.dedup_by(|a, b| a.0 == b.0);
    if hints.is_empty() {
        return;
    }
    let area = buf.area;
    let bullet_keys = hints.iter().any(|(_, _, bold)| !bold);
    let mut text = String::new();
    let mut cells = Vec::new();
    for (row, line) in buf.content.chunks(usize::from(area.width).max(1)).enumerate() {
        // Every hint starts with either a bold key or the bullet in note_key.
        if !line
            .iter()
            .any(|c| c.modifier.contains(Modifier::BOLD) || (bullet_keys && c.symbol() == "∙"))
        {
            continue;
        }
        let y = area.y + row as u16;
        text.clear();
        cells.clear();
        for (col, cell) in line.iter().enumerate() {
            let sym =
                if cell.underline_color == crate::rich::GENERATED { " " } else { cell.symbol() };
            if !sym.is_empty() {
                cells.push((text.len(), area.x + col as u16));
                text.push_str(sym);
            }
        }
        let cell_at =
            |byte: usize| cells.binary_search_by_key(&byte, |&(b, _)| b).ok().map(|i| cells[i].1);
        for (words, key, bold) in &hints {
            let mut from = 0;
            while let Some(i) = text[from..].find(words.as_str()) {
                let start = from + i;
                let end = start + words.len();
                from = end;
                let before = text[..start].chars().next_back();
                let after = text[end..].chars().next();
                // A whole hint: nothing word-like either side of it.
                if before.is_some_and(char::is_alphanumeric)
                    || after.is_some_and(char::is_alphanumeric)
                {
                    continue;
                }
                let Some(x) = cell_at(start) else { continue };
                if *bold && !buf[(x, y)].modifier.contains(Modifier::BOLD) {
                    continue;
                }
                let width = u16::try_from(words.width()).unwrap_or(u16::MAX);
                let rect = Rect { x, y, width, height: 1 }.intersection(area);
                map.record_found(rect, Target::Key(*key));
            }
        }
    }
}

/// The hover (T-716): the spot under the pointer, its ink one step up the
/// ramp and — where the theme paints a page ground in true colour — its
/// ground halfway to the cursor card's surface, so the row reads as
/// reachable without reading as selected. Cells on a surface of their own
/// (the cursor's row, a tag's bar, the needs-you row) keep it.
pub(crate) fn paint_hover(
    buf: &mut Buffer,
    map: &Map,
    at: (u16, u16),
    theme: &Theme,
    ticket: bool,
) {
    let Hit::Spot(spot) = map.at(at.0, at.1) else { return };
    if !spot.target.lit() {
        return;
    }
    let on_frame = ticket
        && spot.layer == 0
        && (matches!(spot.target, Target::Rail(_) | Target::Prs(_))
            || at.1 + 1 == map.area.bottom());
    let resting = if on_frame { theme.selected_bg.or(theme.bg) } else { theme.bg };
    let ground = theme.hover_bg();
    let rect = spot.rect.intersection(buf.area);
    for y in rect.top()..rect.bottom() {
        for x in rect.left()..rect.right() {
            let cell = &mut buf[(x, y)];
            if let Some(fg) = theme.lift(cell.fg) {
                cell.fg = fg;
            }
            if let Some(g) = ground {
                if cell.bg == Color::Reset || Some(cell.bg) == resting {
                    cell.bg = g;
                }
            }
        }
    }
}

/// The text selection (T-716): the cells from `a` to `b` in reading order,
/// the way a terminal selects — the first row from `a` on, the rows between
/// whole, the last row up to `b`. Painted inverted (`Theme::selection`),
/// and returned as the text it covers, one line a row, trailing blanks
/// trimmed.
pub(crate) fn paint_selection(
    buf: &mut Buffer,
    a: (u16, u16),
    b: (u16, u16),
    theme: &Theme,
) -> String {
    let area = buf.area;
    let (from, to) = if (a.1, a.0) <= (b.1, b.0) { (a, b) } else { (b, a) };
    let style = theme.selection();
    let mut rows: Vec<String> = Vec::new();
    for y in from.1.max(area.top())..=to.1.min(area.bottom().saturating_sub(1)) {
        let first = if y == from.1 { from.0 } else { area.left() };
        let last = if y == to.1 { to.0 } else { area.right().saturating_sub(1) };
        let mut row = String::new();
        for x in first.max(area.left())..=last.min(area.right().saturating_sub(1)) {
            // A wide letter's second cell is the letter's, not a blank.
            let tail = x > area.left()
                && buf[(x, y)].symbol() == " "
                && buf[(x - 1, y)].symbol().width() > 1;
            let cell = &mut buf[(x, y)];
            if cell.underline_color == crate::rich::GENERATED {
                continue;
            }
            if !tail {
                row.push_str(
                    crate::rich::block_symbol(cell.symbol()).unwrap_or_else(|| cell.symbol()),
                );
            }
            cell.set_style(style);
        }
        rows.push(row.trim_end().to_string());
    }
    rows.join("\n")
}

/// The word drawn at `at` (T-1209), as the ends a selection paints: the
/// run of word cells on its row either side of it. A word is what a path,
/// a ticket key, a branch or an address needs whole: letters and digits
/// with `/ - + \ ~ _ .` (iTerm2's default set), less a sentence's closing
/// `.`. A wide letter's second cell stays with its letter. None on a blank
/// or a mark between words.
pub(crate) fn word_at(buf: &Buffer, at: At) -> Option<(At, At)> {
    let area = buf.area;
    if !area.contains(Position { x: at.0, y: at.1 }) {
        return None;
    }
    let symbol = |x: u16| buf[(x, at.1)].symbol();
    // The cell a wide letter covers past its own reads as a blank.
    let tail = |x: u16| x > area.left() && symbol(x) == " " && symbol(x - 1).width() > 1;
    let letter = |x: u16| {
        symbol(x).chars().next().is_some_and(|c| c.is_alphanumeric() || r"/-+\~_.".contains(c))
    };
    let wordy = |x: u16| letter(x) || (tail(x) && letter(x - 1));
    let start = if tail(at.0) { at.0 - 1 } else { at.0 };
    if !letter(start) {
        return None;
    }
    let (mut a, mut b) = (start, at.0);
    while a > area.left() && wordy(a - 1) {
        a -= 1;
    }
    while b + 1 < area.right() && wordy(b + 1) {
        b += 1;
    }
    while b > a && symbol(b) == "." {
        b -= 1;
    }
    (b >= start).then_some(((a, at.1), (b, at.1)))
}

/// A double-click's selection from its word at `a` to the pointer at `b`
/// (T-1209), grown to whole words at both ends in reading order: each end
/// on a word takes that word whole, an end off one stays its cell. None
/// when the press is on no word and the pointer has not left it.
pub(crate) fn word_span(buf: &Buffer, a: At, b: At) -> Option<(At, At)> {
    let (lo, hi) = if (a.1, a.0) <= (b.1, b.0) { (a, b) } else { (b, a) };
    if lo == hi {
        return word_at(buf, lo);
    }
    let start = word_at(buf, lo).map_or(lo, |w| w.0);
    let end = word_at(buf, hi).map_or(hi, |w| w.1);
    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect { x, y, width: w, height: h }
    }

    /// A double-click's word (T-1209): a path, a key or a branch whole,
    /// a sentence's period and the marks around it left out, a wide
    /// letter's two cells together, nothing on a blank.
    #[test]
    fn a_word_is_what_a_path_or_a_key_needs_whole() {
        let line = "see (crates/mesimon-tui/src/app.rs) and T-1209. 日本語 ok";
        let mut buf = Buffer::empty(rect(0, 0, 60, 1));
        buf.set_string(0, 0, line, ratatui::style::Style::default());
        let theme = Theme::new(crate::theme::Flavor::ALL[0], crate::theme::Profile::TrueColor);
        let word = |x: u16| {
            let mut buf = buf.clone();
            word_at(&buf, (x, 0)).map(|(a, b)| paint_selection(&mut buf, a, b, &theme))
        };
        let x = |s: &str| line[..line.find(s).expect(s)].width() as u16;
        assert_eq!(word(x("mesimon-tui") + 3).as_deref(), Some("crates/mesimon-tui/src/app.rs"));
        assert_eq!(word(x("T-1209")).as_deref(), Some("T-1209"), "the period is the sentence's");
        assert_eq!(word(x("T-1209") + 5).as_deref(), Some("T-1209"));
        assert_eq!(word(x("T-1209") + 6), None, "on the period itself");
        // A wide letter: from its first cell or its second, the whole run.
        let wide = x("日本語");
        assert_eq!(word(wide).as_deref(), Some("日本語"));
        assert_eq!(word(wide + 5).as_deref(), Some("日本語"));
        assert_eq!(word(x("see") + 3), None, "a blank");
        assert_eq!(word(x("(crates")), None, "a mark");
    }

    #[test]
    fn the_top_dialog_answers_and_a_click_off_it_is_outside() {
        let mut m = Map::default();
        m.clear(rect(0, 0, 30, 10));
        m.record(rect(0, 0, 10, 1), Target::Card(ulid::Ulid::nil()));
        m.record(rect(0, 9, 10, 1), Target::Key(Key::Char('?')));
        m.open(rect(2, 2, 6, 5));
        m.record(rect(3, 3, 4, 1), Target::Row(0));
        assert_eq!(
            m.at(4, 3),
            Hit::Spot(Spot { rect: rect(3, 3, 4, 1), target: Target::Row(0), layer: 1 })
        );
        assert_eq!(m.at(4, 5), Hit::Nothing, "inside the frame, on nothing");
        assert_eq!(m.at(0, 0), Hit::Outside, "a card under a dialog is not there");
        assert!(
            matches!(m.at(1, 9), Hit::Spot(Spot { target: Target::Key(_), .. })),
            "the footer's keys stay"
        );
        m.clear(rect(0, 0, 30, 10));
        assert!(matches!(m.at(0, 0), Hit::Nothing));
    }

    #[test]
    fn a_joined_frame_is_part_of_the_dialog_under_it() {
        let mut m = Map::default();
        m.clear(rect(0, 0, 30, 10));
        m.open(rect(0, 0, 5, 5));
        m.record(rect(1, 1, 3, 1), Target::Row(2));
        m.open(rect(6, 0, 5, 5));
        m.join_top();
        assert!(matches!(m.at(2, 1), Hit::Spot(Spot { target: Target::Row(2), .. })));
        assert_eq!(m.at(7, 1), Hit::Nothing, "the preview is inside the dialog");
        assert_eq!(m.at(12, 1), Hit::Outside);
    }

    #[test]
    fn a_hint_clicks_only_where_it_is_drawn_whole_and_bold() {
        use ratatui::style::Style;
        let mut buf = Buffer::empty(rect(0, 0, 30, 2));
        buf.set_string(1, 0, "e", Style::default().add_modifier(Modifier::BOLD));
        buf.set_string(2, 0, " edit ∙ ", Style::default());
        // The same words in running text, not bold: not a hint.
        buf.set_string(1, 1, "e edit", Style::default());
        forget_hints();
        note_hint("e", "edit", Key::Char('e'));
        let mut m = Map::default();
        m.clear(rect(0, 0, 30, 10));
        scrape_hints(&buf, &mut m);
        assert!(matches!(
            m.at(3, 0),
            Hit::Spot(Spot {
                target: Target::Key(Key::Char('e')),
                rect: Rect { x: 1, width: 6, .. },
                ..
            })
        ));
        assert_eq!(m.at(3, 1), Hit::Nothing);
    }
}
