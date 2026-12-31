//! A picked link's look (T-1192), one pass over the finished frame for every
//! surface that picks one: the ticket page's conversation, the transcript
//! dialog and the note reader (the author: "consolidate them"). The
//! renderers mark the pick's cells (`rich::PICK_MARK`) and know nothing
//! more; this pass finds the mark wherever it was drawn and paints it.
//!
//! While a pick is live its words are inverted under a slow crest
//! (`Theme::link_pick`) and every other cell but the footer's recedes, so
//! the state cannot be forgotten and the footer's keys are the ones that
//! read. Acted on (Enter or `c`), the pick flashes up to the brightest ink,
//! holds, and eases back while the frame comes forward again
//! (`Theme::link_ack`, `Theme::pick_recess`); then it is let go.

use ratatui::buffer::Buffer;
use ratatui::layout::Position;
use ratatui::style::{Color, Modifier};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use crate::app::App;
use crate::theme::Theme;

/// The renderers' marks this pass took off the frame (T-1576): the picked
/// link's cells and every ticket key's cells with its number, in reading
/// order. A ticket key's tip hangs from them.
#[derive(Debug, Default)]
pub(super) struct Marks {
    pub picked: Vec<Position>,
    pub keys: Vec<(Position, u32)>,
    /// Beside `picked`, which of the picked target's occurrences each cell
    /// is, by parity: two that touch are two runs (T-1576).
    pub picked_next: Vec<bool>,
}

/// Every link's mark taken off the frame, drawn or not: it is the renderers'
/// word to this pass, never the terminal's.
pub(super) fn take(buf: &mut Buffer) -> Marks {
    let area = buf.area;
    let mut picked: Vec<Position> = Vec::new();
    let mut keys: Vec<(Position, u32)> = Vec::new();
    let mut picked_next: Vec<bool> = Vec::new();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let cell = &mut buf[(x, y)];
            if !cell.modifier.contains(Modifier::UNDERLINED) {
                continue;
            }
            let key = crate::rich::ticket_mark_of(cell.underline_color);
            let next = cell.underline_color == crate::rich::PICK_MARK_NEXT;
            if crate::rich::is_pick_mark(cell.underline_color) || key.is_some() {
                cell.modifier.remove(Modifier::UNDERLINED);
                cell.underline_color = Color::Reset;
                // A wide letter's cells past its own are the letter's too
                // (T-1576 review: `[界](T-2)`'s right half hung nothing).
                let span = cell.symbol().width().max(1) as u16;
                for dx in 0..span.min(area.right() - x) {
                    let at = Position { x: x + dx, y };
                    match key {
                        Some(n) => keys.push((at, n)),
                        None => {
                            picked.push(at);
                            picked_next.push(next);
                        }
                    }
                }
            }
        }
    }
    Marks { picked, keys, picked_next }
}

pub(super) fn paint(f: &mut Frame, app: &App) -> Marks {
    question(f, app);
    let area = f.area();
    let theme = &app.theme;
    let buf = f.buffer_mut();
    let marks = take(buf);
    let picked = &marks.picked;
    let Some(ack) = app.pick_drawn().filter(|_| !picked.is_empty()) else { return marks };
    // The footer row is the pick's keys: it stays as drawn. So does the
    // card a picked ticket link names (T-820): the board blinks it out of
    // its own recess behind the dialog, and that blink is how the board
    // says which card the link is.
    let named = app.link_hovered().and_then(|id| {
        app.spots.borrow().card(id).map(|c| ratatui::layout::Rect {
            x: c.x,
            y: c.y,
            width: c.width,
            height: c.rows,
        })
    });
    let recess = Theme::pick_recess(ack);
    if recess > 0.0 {
        let foot = area.bottom().saturating_sub(1);
        for y in area.top()..foot {
            for x in area.left()..area.right() {
                if picked.binary_search_by(|p| (p.y, p.x).cmp(&(y, x))).is_ok()
                    || named.is_some_and(|r| r.contains(Position { x, y }))
                {
                    continue;
                }
                let cell = &mut buf[(x, y)];
                cell.fg = theme.recede_by(cell.fg, recess);
                if cell.bg != Color::Reset && Some(cell.bg) != theme.bg {
                    cell.bg = theme.recede_ground_k(cell.bg, recess);
                }
                if recess >= 0.5 {
                    cell.modifier.remove(Modifier::BOLD);
                }
            }
        }
    }
    let now = (app.now)();
    let cells = picked.len();
    for (i, &at) in picked.iter().enumerate() {
        let cell = &mut buf[at];
        let style = match ack {
            None => theme.link_pick(now, cells, i),
            Some(ms) => theme.link_ack(ms, cell.fg, cell.bg),
        };
        cell.set_style(style);
    }
    marks
}

/// The selected open ask's heading on the ticket page (T-1479): the
/// renderers mark who raised it and "raised a hand" (`rich::QUESTION_MARK`,
/// `ticket::picked_row`), and those letters wear the crest
/// (`Theme::question_ink`, its own clock and wake). Foreground only: the
/// transcript's ground stays, no inversion, nothing of a picked link's, and
/// no other cell changes: the mark, the time, `X`, the question under it
/// and the rail are still. A row's blanks before its first word and after
/// its last are not marked words. With motion off the letters rest
/// (`Theme::question_rest`) and book no frame.
fn question(f: &mut Frame, app: &App) {
    let area = f.area();
    let buf = f.buffer_mut();
    let mut cells: Vec<Position> = Vec::new();
    for y in area.top()..area.bottom() {
        let mut row: Vec<Position> = Vec::new();
        for x in area.left()..area.right() {
            let cell = &mut buf[(x, y)];
            if cell.modifier.contains(Modifier::UNDERLINED)
                && cell.underline_color == crate::rich::QUESTION_MARK
            {
                cell.modifier.remove(Modifier::UNDERLINED);
                cell.underline_color = Color::Reset;
                row.push(Position { x, y });
            }
        }
        let blank = |p: &Position| buf[*p].symbol().trim().is_empty();
        let from = row.iter().position(|p| !blank(p));
        let to = row.iter().rposition(|p| !blank(p));
        if let (Some(from), Some(to)) = (from, to) {
            cells.extend_from_slice(&row[from..=to]);
        }
    }
    if cells.is_empty() {
        return;
    }
    let theme = &app.theme;
    let now = (app.now)();
    let n = cells.len();
    for (i, at) in cells.into_iter().enumerate() {
        let style =
            if app.motion() { theme.question_ink(now, n, i) } else { theme.question_rest() };
        let cell = &mut buf[at];
        cell.modifier.remove(Modifier::UNDERLINED | Modifier::DIM | Modifier::REVERSED);
        cell.set_style(style);
    }
}
