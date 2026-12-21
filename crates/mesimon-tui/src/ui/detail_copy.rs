//! A drag that starts in an open hand's detail stays there (T-1884): it
//! lights and copies the detail's words alone, never the bar, the rule, the
//! answer rows, the rail or the shin. A row the board wrapped joins the row
//! above with a space; a row cut with `~` (a command, a fence row) comes
//! whole once the drag reaches its end. Full screen the conversation's rows
//! are such rows too (T-2029). Anywhere else, a drag is today's.
use crate::app::hand_open::ScreenRow;
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use unicode_width::UnicodeWidthChar;

/// The words a drag from `a` to `b` copies, painted as selected, when it
/// starts on one of `rows`; `None` when it starts elsewhere.
pub(crate) fn paint(
    buf: &mut Buffer,
    rows: &[ScreenRow],
    a: (u16, u16),
    b: (u16, u16),
    theme: &Theme,
) -> Option<String> {
    rows.iter().find(|r| r.y == a.1 && a.0 >= r.x && a.0 < r.right)?;
    let (from, to) = if (a.1, a.0) <= (b.1, b.0) { (a, b) } else { (b, a) };
    let style = theme.selection();
    let mut out = String::new();
    for r in rows.iter().filter(|r| (from.1..=to.1).contains(&r.y)) {
        let start = r.x + r.row.x;
        let cells: Vec<(char, u16)> = {
            let mut x = start;
            r.row
                .drawn
                .chars()
                .map(|c| {
                    let at = x;
                    x += c.width().unwrap_or(0) as u16;
                    (c, at)
                })
                .collect()
        };
        let end = cells.last().map_or(start, |&(c, x)| x + c.width().unwrap_or(0) as u16);
        let lo = if r.y == from.1 { from.0.max(start) } else { start };
        // A cut row's `~` stands just past its words: reaching it is
        // reaching the end.
        let reach = if r.y == to.1 { to.0.saturating_add(1) } else { u16::MAX };
        let hi = reach.min(end);
        let skipped = cells.iter().take_while(|(_, x)| *x < lo).count();
        let taken: String =
            cells.iter().filter(|(_, x)| *x >= lo && *x < hi).map(|(c, _)| *c).collect();
        let whole = r.row.whole.as_ref().filter(|_| reach >= end && lo < end.max(lo + 1));
        let words = match whole {
            Some(w) => w.chars().skip(skipped).collect(),
            None => taken,
        };
        let paint_to = if whole.is_some() { (end + 1).min(buf.area.right()) } else { hi };
        for x in lo..paint_to {
            if x < buf.area.right() && r.y < buf.area.bottom() {
                buf[(x, r.y)].set_style(style);
            }
        }
        // The first words begin the copy, whatever blank rows it began on.
        if !out.is_empty() {
            match (r.row.joins, r.row.in_word) {
                // A word the board broke comes out whole.
                (true, true) => {}
                (true, false) => out.push(' '),
                _ => out.push('\n'),
            }
        }
        out.push_str(words.trim_end());
    }
    Some(out.trim_end().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::hand_open::CopyRow;
    use crate::theme::{Flavor, Profile};
    use ratatui::layout::Rect;

    fn row(y: u16, x: u16, drawn: &str, joins: bool, whole: Option<&str>) -> ScreenRow {
        let row =
            CopyRow { x, drawn: drawn.into(), whole: whole.map(Into::into), joins, in_word: false };
        ScreenRow { y, x: 1, right: 80, row }
    }

    #[test]
    fn a_drag_in_the_detail_copies_its_words_joined_and_a_cut_command_whole() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 10));
        let rows = [
            row(2, 0, "Frames 2 to 6 and the", false, None),
            row(3, 0, "plan are linked.", true, None),
            row(4, 2, "make a-very-long-", false, Some("make a-very-long-target")),
        ];
        // From the first word to the end of the cut command, rows apart.
        let got = paint(&mut buf, &rows, (1, 2), (40, 4), &theme);
        assert_eq!(
            got.as_deref(),
            Some("Frames 2 to 6 and the plan are linked.\nmake a-very-long-target")
        );
        // Stopping short of the cut row's end copies what it covered.
        let got = paint(&mut buf, &rows, (1, 2), (6, 4), &theme);
        assert_eq!(got.as_deref(), Some("Frames 2 to 6 and the plan are linked.\nmake"));
        // Started outside the detail: today's drag.
        assert_eq!(paint(&mut buf, &rows, (1, 1), (9, 3), &theme), None);
    }
}
