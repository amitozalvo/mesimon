//! A ticket key's tip (T-1576, the author: "hover using mouse or walk with
//! ^n ^p should reveal it like a tooltip"; then "the tooltip needs to be
//! very distinctive"). Walked to with `^n ^p`, or under the pointer, a key
//! that names another ticket on the board hangs a small box with that
//! ticket's title and its column.
//!
//! It is drawn last over the finished frame, so no hint is scraped from it,
//! no spot is recorded on it and no selection copies it. Its look:
//!
//! - the board's dialog frame, small, in `dim1`, with T-817's notch in the
//!   edge toward the key, over the key's middle cell;
//! - the raised ground (`Theme::tip_ground`), the words under it covered;
//! - a shadow, one column right and one row below (`Theme::tip_shadow`),
//!   never on the key's own row;
//! - the key lit while the pointer rests on it (a walked key keeps the
//!   pick's own look);
//! - `enter open` in the bottom edge while walked, a plain edge under the
//!   pointer, where a click does nothing;
//! - a rise from the receded ink in `TIP_RISE_MS`, with motion on.
//!
//! The box lives inside the surface's words (`App::tip_area`): below the
//! key, else above it, else shrunk to fit, else not at all.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use crate::app::{App, LinkTarget, Mode, Screen};
use crate::theme::Theme;

/// Where a surface drew the words a tip may hang in, and what it knows of
/// them: the ticket they belong to (its own key gets no tip, as Enter's
/// link resolution skips it) and whether the rows are cut on either side
/// (the note reader unwrapped, `w`), where a key at the cut edge may be
/// part of a longer one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TipArea {
    pub rect: Rect,
    pub ticket: Option<ulid::Ulid>,
    pub cut_left: bool,
    pub cut_right: bool,
}

impl TipArea {
    pub(crate) fn of(rect: Rect, ticket: Option<ulid::Ulid>) -> Self {
        TipArea { rect, ticket, cut_left: false, cut_right: false }
    }
}

/// The widest a tip is drawn: a tooltip's size, never a dialog's.
const MAX_W: u16 = 52;
/// The narrowest worth drawing: a frame, its pads and a few letters.
const MIN_W: u16 = 12;
/// What Enter does on a walked key, in the bottom edge.
const KEYS: &str = "enter open";

/// The key a tip hangs from: its ticket, its row and its first and last
/// cells, and whether it was walked to (the keys go in the edge) or is
/// under the pointer (the key is lit here).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Anchor {
    ticket: ulid::Ulid,
    y: u16,
    x0: u16,
    x1: u16,
    walked: bool,
}

pub(super) fn paint(f: &mut Frame, app: &App, picked: &[Position]) {
    let found = anchor(f.buffer_mut(), app, picked);
    let Some((anchor, area)) = found else {
        app.tip_rise.set(None);
        return;
    };
    let Some((title, meta)) = app.ticket_tip(anchor.ticket) else {
        app.tip_rise.set(None);
        return;
    };
    let now = (app.now)();
    let began = match app.tip_rise.get() {
        Some((id, at)) if id == anchor.ticket => at,
        _ => {
            app.tip_rise.set(Some((anchor.ticket, now)));
            now
        }
    };
    let rise = if app.motion() {
        1.0 - (now.saturating_sub(began) as f32 / crate::theme::TIP_RISE_MS as f32).min(1.0)
    } else {
        0.0
    };
    let Some(tip) = place(area.rect, anchor, &title, &meta) else {
        app.tip_rise.set(None);
        return;
    };
    let buf = f.buffer_mut();
    if !anchor.walked {
        light_key(buf, &app.theme, anchor);
    }
    draw(buf, app, &tip, anchor.walked, rise);
}

/// Who owns a tip this frame, and from which key it hangs. Nothing over
/// the surface (help, a tag chord, the merge dialog, a selection, any other
/// mode); then a live walk's ticket key, and only it; an act's flash hangs
/// none; with no pick, the key under the pointer.
fn anchor(buf: &Buffer, app: &App, picked: &[Position]) -> Option<(Anchor, TipArea)> {
    let area = app.tip_area.get()?;
    if app.help
        || app.tag_armed.is_some()
        || app.merge_dialog.is_some()
        || app.selection.get().is_some()
    {
        return None;
    }
    let surface = match (&app.mode, &app.screen) {
        (Mode::Normal, Screen::Ticket { .. }) | (Mode::Transcript { .. }, _) => true,
        (Mode::Editor(ed), _) => ed.reading,
        _ => false,
    };
    if !surface {
        return None;
    }
    match app.pick_drawn() {
        Some(None) => {
            let LinkTarget::Ticket(ticket) = app.picked_link()?.target else { return None };
            let first = picked.first()?;
            let row = picked.iter().filter(|p| p.y == first.y);
            let x1 = row.map(|p| p.x).max()?;
            if !area.rect.contains(*first) {
                return None;
            }
            Some((Anchor { ticket, y: first.y, x0: first.x, x1, walked: true }, area))
        }
        Some(Some(_)) => None,
        None => {
            if !app.prefs.mouse {
                return None;
            }
            let at = app.pointer.get()?;
            let (key, x0, x1) = pointed(buf, area, at)?;
            let ticket = app.board.ticket_by_key(&key).map(|t| t.id)?;
            if Some(ticket) == area.ticket {
                return None;
            }
            Some((Anchor { ticket, y: at.1, x0, x1, walked: false }, area))
        }
    }
}

/// The ticket key under the pointer at `at`, as the link finder reads the
/// words there: the whole run of letters between blanks on that row, read
/// by `links::extract` as one ticket key whose cells hold the pointer. A
/// key inside a URL, an assignment or a path is no key (`MESIMON_TICKET=
/// T-12`, `?id=T-12`, `msmn/T-12-x`), and neither is a run the surface cut
/// at its edge or one ending in the cut mark, which may be a longer key.
/// Returns the key and its first and last cells.
fn pointed(buf: &Buffer, area: TipArea, at: (u16, u16)) -> Option<(String, u16, u16)> {
    let r = area.rect;
    let (px, y) = at;
    if !r.contains(Position { x: px, y }) {
        return None;
    }
    let blank = |x: u16| buf[(x, y)].symbol().trim().is_empty();
    if blank(px) {
        return None;
    }
    let (mut a, mut b) = (px, px);
    while a > r.left() && !blank(a - 1) {
        a -= 1;
    }
    while b + 1 < r.right() && !blank(b + 1) {
        b += 1;
    }
    if (area.cut_left && a == r.left()) || (area.cut_right && b + 1 == r.right()) {
        return None;
    }
    let run: String = (a..=b).map(|x| buf[(x, y)].symbol()).collect();
    if run.ends_with('~') {
        return None;
    }
    let links = mesimon_core::links::extract(&run);
    let [link] = links.as_slice() else { return None };
    let mesimon_core::links::Found::Ticket(key) = &link.target else { return None };
    let at = run.find(key.as_str())?;
    let x0 = a + run[..at].width() as u16;
    let x1 = x0 + key.width() as u16 - 1;
    (x0..=x1).contains(&px).then(|| (key.clone(), x0, x1))
}

/// The key under the pointer, lit as T-716's hover lights what it is over:
/// its ink a step up, underlined, on the hover ground where there is one.
fn light_key(buf: &mut Buffer, theme: &Theme, a: Anchor) {
    for x in a.x0..=a.x1 {
        let cell = &mut buf[(x, a.y)];
        if let Some(fg) = theme.lift(cell.fg) {
            cell.fg = fg;
        }
        if let Some(bg) = theme.hover_bg() {
            cell.bg = bg;
        }
        cell.modifier.insert(Modifier::UNDERLINED);
        cell.underline_color = Color::Reset;
    }
}

/// A tip laid out: its box, which edge its notch is in and where, its
/// rows of words in their inks, and whether it hangs below the key.
#[derive(Debug, Clone, PartialEq)]
struct Tip {
    rect: Rect,
    below: bool,
    notch: u16,
    rows: Vec<(String, Row)>,
    /// The surface's words: the shadow is cut to them.
    area: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Title,
    Meta,
}

/// The box for `title` and `meta` hung from the key: the fullest that
/// fits, below the key first, then above it. Fullest is the title on up to
/// two rows over the column row; then the title on one; then one row,
/// `title ∙ COLUMN`. A surface with no room for even that, or too narrow
/// for a frame and a few letters, hangs none.
fn place(area: Rect, a: Anchor, title: &str, meta: &str) -> Option<Tip> {
    let max_w = MAX_W.min(area.width);
    if max_w < MIN_W {
        return None;
    }
    let text_w = (max_w - 4) as usize;
    let meta = crate::text::truncate(meta, text_w);
    let shapes: [Vec<(String, Row)>; 3] = [
        wrap(title, text_w, 2)
            .into_iter()
            .map(|t| (t, Row::Title))
            .chain([(meta.clone(), Row::Meta)])
            .collect(),
        vec![
            (crate::text::truncate(title, text_w), Row::Title),
            (meta.clone(), Row::Meta),
        ],
        vec![(
            format!(
                "{} ∙ {meta}",
                crate::text::truncate(title, text_w.saturating_sub(meta.width() + 3).max(1))
            ),
            Row::Title,
        )],
    ];
    let below_room = area.bottom().saturating_sub(a.y + 1);
    let above_room = a.y.saturating_sub(area.top());
    for rows in shapes {
        let h = rows.len() as u16 + 2;
        let words = rows.iter().map(|(t, _)| t.width()).max().unwrap_or(0) as u16;
        let w = (words + 4).max(KEYS.width() as u16 + 6).min(max_w);
        let below = if h <= below_room {
            true
        } else if h <= above_room {
            false
        } else {
            continue;
        };
        let mut x = a.x0.saturating_sub(2).max(area.left());
        if x + w > area.right() {
            x = area.right().saturating_sub(w).max(area.left());
        }
        let y = if below { a.y + 1 } else { a.y - h };
        let mid = a.x0 + (a.x1 - a.x0) / 2;
        let notch = mid.clamp(x + 1, x + w - 2);
        let rect = Rect { x, y, width: w, height: h };
        return Some(Tip { rect, below, notch, rows, area });
    }
    None
}

/// `text` wrapped by words into at most `rows` rows of `width` cells, the
/// last cut with `~` where words are left over. A word wider than a row is
/// cut where it stands.
fn wrap(text: &str, width: usize, rows: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut words = text.split_whitespace().peekable();
    while let Some(word) = words.next() {
        let fits = if line.is_empty() {
            word.width() <= width
        } else {
            line.width() + 1 + word.width() <= width
        };
        if fits {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
            continue;
        }
        if line.is_empty() {
            line = crate::text::truncate(word, width);
            if words.peek().is_none() {
                break;
            }
        }
        if out.len() + 1 == rows {
            let rest: Vec<&str> = std::iter::once(word).chain(words).collect();
            let joined = format!("{line} {}", rest.join(" "));
            out.push(crate::text::truncate(&joined, width));
            return out;
        }
        out.push(std::mem::take(&mut line));
        if word.width() <= width {
            line.push_str(word);
        } else {
            line = crate::text::truncate(word, width);
        }
    }
    if !line.is_empty() || out.is_empty() {
        out.push(line);
    }
    out
}

/// The box onto the frame: its ground over every cell it covers, the
/// frame, the notch, the words, the keys while walked, then the shadow;
/// `rise` of the way back toward the receded ink while it comes up.
fn draw(buf: &mut Buffer, app: &App, tip: &Tip, walked: bool, rise: f32) {
    let theme = &app.theme;
    let g = crate::glyphs::frame_set(theme.glyph_tier());
    let ground = theme.tip_ground();
    let Rect { x, y, width: w, height: h } = tip.rect;
    let rise_ink = |c: Option<Color>| c.map(|c| theme.recede_by(c, rise));
    let rise_ground = |c: Option<Color>| c.map(|c| theme.recede_ground_k(c, rise));
    let put = |buf: &mut Buffer, cx: u16, cy: u16, ch: &str, style: Style| {
        let cell = &mut buf[(cx, cy)];
        cell.reset();
        cell.set_symbol(ch);
        let style = Style {
            fg: rise_ink(style.fg),
            bg: rise_ground(ground).or(Some(Color::Reset)),
            ..style
        };
        cell.set_style(style);
    };
    // A wide letter whose second cell the box's left edge covers would be
    // left half drawn: it goes blank.
    if x > tip.area.left() {
        for cy in y..y + h {
            if buf[(x - 1, cy)].symbol().width() > 1 {
                buf[(x - 1, cy)].set_symbol(" ");
            }
        }
    }
    let frame = theme.tip_frame();
    // The edges and the inside, blank, on the ground.
    for cy in y..y + h {
        for cx in x..x + w {
            let top = cy == y;
            let bottom = cy == y + h - 1;
            let (left, right) = (cx == x, cx == x + w - 1);
            let ch = match (top, bottom, left, right) {
                (true, _, true, _) => g.tl,
                (true, _, _, true) => g.tr,
                (_, true, true, _) => g.bl,
                (_, true, _, true) => g.br,
                (true, _, _, _) | (_, true, _, _) => g.h,
                (_, _, true, _) | (_, _, _, true) => g.v,
                _ => ' ',
            };
            put(buf, cx, cy, ch.encode_utf8(&mut [0; 4]), frame);
        }
    }
    // The notch, turned toward the key: T-817's tee.
    let (ny, nch) = if tip.below { (y, g.up) } else { (y + h - 1, g.down) };
    put(buf, tip.notch, ny, nch.encode_utf8(&mut [0; 4]), frame);
    // The words, one cell in from the frame.
    for (i, (text, row)) in tip.rows.iter().enumerate() {
        let style = match row {
            Row::Title => theme.tip_title(),
            Row::Meta => theme.tip_meta(),
        };
        let cy = y + 1 + i as u16;
        let mut cx = x + 2;
        for grapheme in unicode_segmentation::UnicodeSegmentation::graphemes(text.as_str(), true)
        {
            let gw = grapheme.width() as u16;
            if gw == 0 || cx + gw > x + w - 2 {
                break;
            }
            put(buf, cx, cy, grapheme, style);
            for tail in 1..gw {
                put(buf, cx + tail, cy, " ", style);
            }
            cx += gw;
        }
    }
    // The keys in the bottom edge while walked, as a dialog's are: two
    // cells of rule before the corner. Not over the notch.
    if walked {
        let kw = KEYS.width() as u16;
        let kx = (x + w).saturating_sub(kw + 4);
        let clear = tip.below || tip.notch < kx.saturating_sub(1) || tip.notch > kx + kw;
        if kx > x + 1 && clear {
            put(buf, kx - 1, y + h - 1, " ", frame);
            for (i, ch) in KEYS.chars().enumerate() {
                put(buf, kx + i as u16, y + h - 1, ch.encode_utf8(&mut [0; 4]), theme.tip_keys());
            }
            put(buf, kx + kw, y + h - 1, " ", frame);
        }
    }
    shadow(buf, theme, tip, rise);
}

/// The shadow: the column right of the box and, hung below, the row under
/// it, their ground taken darker and their ink receded, inside the
/// surface's words only. Hung above, the row under the box is the key's,
/// which keeps its look: the right column alone.
fn shadow(buf: &mut Buffer, theme: &Theme, tip: &Tip, rise: f32) {
    let Some(dark) = theme.tip_shadow() else { return };
    let dark = match theme.bg {
        Some(bg) => crate::theme::mix(bg, dark, rise),
        None => dark,
    };
    let Rect { x, y, width: w, height: h } = tip.rect;
    let mut cells: Vec<(u16, u16)> = (y + 1..y + h).map(|cy| (x + w, cy)).collect();
    if tip.below {
        cells.push((x + w, y + h));
        cells.extend((x + 1..x + w).map(|cx| (cx, y + h)));
    }
    for (cx, cy) in cells {
        if !tip.area.contains(Position { x: cx, y: cy }) {
            continue;
        }
        let cell = &mut buf[(cx, cy)];
        cell.bg = dark;
        cell.fg = theme.recede_by(cell.fg, 0.7);
        cell.modifier.remove(Modifier::BOLD);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_wraps_to_two_rows_and_is_cut_after() {
        assert_eq!(wrap("one two three", 20, 2), vec!["one two three"]);
        assert_eq!(wrap("one two three four", 9, 2), vec!["one two", "three fo~"]);
        assert_eq!(wrap("aaaaaaaaaaaaaa", 6, 2), vec!["aaaaa~"]);
        assert_eq!(wrap("", 6, 2), vec![""]);
    }

    fn anchor_at(x0: u16, x1: u16, y: u16) -> Anchor {
        Anchor { ticket: ulid::Ulid::nil(), y, x0, x1, walked: true }
    }

    #[test]
    fn a_tip_hangs_below_then_above_then_shrinks_then_none() {
        let area = Rect { x: 0, y: 0, width: 80, height: 20 };
        let tip = place(area, anchor_at(10, 15, 2), "A title", "DONE for 2d").unwrap();
        assert!(tip.below);
        assert_eq!(tip.rect.y, 3);
        assert!((tip.rect.x..tip.rect.right()).contains(&tip.notch));
        assert_eq!(tip.notch, 12, "over the key's middle");
        // The key on the last row: above.
        let tip = place(area, anchor_at(10, 15, 19), "A title", "DONE for 2d").unwrap();
        assert!(!tip.below);
        assert_eq!(tip.rect.bottom(), 19);
        // Three rows free either side: one row, `title ∙ column`.
        let short = Rect { x: 0, y: 0, width: 80, height: 7 };
        let tip = place(short, anchor_at(10, 15, 3), "A title", "DONE for 2d").unwrap();
        assert_eq!(tip.rows, vec![("A title ∙ DONE for 2d".to_string(), Row::Title)]);
        // Two rows either side: none.
        let tiny = Rect { x: 0, y: 0, width: 80, height: 5 };
        assert_eq!(place(tiny, anchor_at(10, 15, 2), "A title", "DONE"), None);
        // Too narrow for a frame and its words.
        let thin = Rect { x: 0, y: 0, width: 10, height: 20 };
        assert_eq!(place(thin, anchor_at(1, 5, 2), "A title", "DONE"), None);
    }

    #[test]
    fn a_tip_near_the_right_edge_moves_left_and_keeps_its_notch_over_the_key() {
        let area = Rect { x: 0, y: 0, width: 60, height: 20 };
        let title = "a long title that runs past the width of any tip and on and on and on and on and on and on and on and on";
        let tip = place(area, anchor_at(52, 57, 2), title, "DONE for 2d").unwrap();
        assert!(tip.rect.right() <= area.right());
        assert_eq!(tip.rect.width, MAX_W);
        assert_eq!(tip.notch, 54);
        assert!(tip.rows[1].0.ends_with('~'));
    }
}
