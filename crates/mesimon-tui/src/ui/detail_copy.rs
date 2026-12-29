//! A drag that starts in an open hand's detail stays there (T-1884): it
//! lights and copies the detail's words alone, never the bar, the rule, the
//! answer rows, the rail or the shin. A row the board wrapped joins the row
//! above with a space. A line kept as written (a command, a fence's line)
//! copies as the agent wrote it, however many rows it takes: what the drag
//! covered of it, or all of it where the drag covered every row of it on
//! screen, the rows scrolled off with them (T-2164). Full screen the conversation's rows
//! are such rows too (T-2029). Anywhere else, a drag is today's.
use crate::app::hand_open::{CodeRow, ScreenRow};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use std::rc::Rc;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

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
    // The line the row above was a piece of: copied already.
    let mut copied: Option<&CodeRow> = None;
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
        let reach = if r.y == to.1 { to.0.saturating_add(1) } else { u16::MAX };
        let hi = reach.min(end);
        for x in lo..hi {
            if x < buf.area.right() && r.y < buf.area.bottom() {
                buf[(x, r.y)].set_style(style);
            }
        }
        let same = |c: Option<&CodeRow>| match (c, &r.row.code) {
            (Some(a), Some(b)) => Rc::ptr_eq(&a.text, &b.text),
            _ => false,
        };
        if same(copied) {
            continue;
        }
        copied = r.row.code.as_ref();
        let words = match &r.row.code {
            Some(_) => {
                let line = || rows.iter().filter(|o| same(o.row.code.as_ref()));
                code_words(line(), from, to)
            }
            None => cells.iter().filter(|(_, x)| *x >= lo && *x < hi).map(|(c, _)| *c).collect(),
        };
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

/// What a drag `from`..`to` copies of a line kept as written, `rows` its
/// rows on screen, the drag on one of them at least. A row's column is
/// counted from its words, so a drag begun left of them takes them all.
fn code_words<'a>(
    rows: impl Iterator<Item = &'a ScreenRow>,
    from: (u16, u16),
    to: (u16, u16),
) -> String {
    let rows: Vec<&ScreenRow> = rows.collect();
    let (Some(top), Some(low)) = (rows.first(), rows.last()) else { return String::new() };
    let Some(line) = &top.row.code else { return String::new() };
    // The characters of `r` before column `x`.
    let before = |r: &ScreenRow, x: u16| {
        let mut at = r.x + r.row.x;
        r.row
            .drawn
            .chars()
            .take_while(|c| {
                let here = at;
                at += c.width().unwrap_or(0) as u16;
                here < x
            })
            .count()
    };
    let len = |r: &ScreenRow| r.row.drawn.chars().count();
    let at = |r: &ScreenRow| r.row.code.as_ref().map_or(0, |c| c.at);
    let first = rows.iter().find(|r| r.y >= from.1).unwrap_or(top);
    let last = rows.iter().rev().find(|r| r.y <= to.1).unwrap_or(low);
    let skipped = if first.y == from.1 { before(first, from.0) } else { 0 };
    let ends = |r: &ScreenRow| {
        let words = r.row.drawn.width() as u16;
        r.y < to.1 || to.0.saturating_add(1) >= r.x + r.row.x + words
    };
    let reached = ends(last);
    let taken = if reached { len(last) } else { before(last, to.0.saturating_add(1)) };
    // Every row of it on screen, to its end: the rest below comes with it,
    // and from its first cell the rest above.
    let across = reached && first.y == top.y && last.y == low.y;
    let start = if across && skipped == 0 { 0 } else { at(first) + skipped };
    let end = if across { usize::MAX } else { at(last) + taken };
    line.text.chars().skip(start).take(end.saturating_sub(start)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::hand_open::CopyRow;
    use crate::theme::{Flavor, Profile};
    use ratatui::layout::Rect;

    fn row(y: u16, x: u16, drawn: &str, joins: bool) -> ScreenRow {
        let row = CopyRow { x, drawn: drawn.into(), code: None, joins, in_word: false };
        ScreenRow { y, x: 1, right: 80, row }
    }

    /// `text`'s rows from `y`, `n` letters each, those in `seen` on screen.
    fn code(y: u16, text: &str, n: usize, seen: std::ops::Range<usize>) -> Vec<ScreenRow> {
        let line: Rc<str> = text.into();
        let letters: Vec<char> = text.chars().collect();
        let rows = letters.chunks(n).enumerate().map(|(i, part)| {
            let mut r = row(0, 2, &part.iter().collect::<String>(), i > 0);
            r.row.code = Some(CodeRow { text: line.clone(), at: i * n });
            r
        });
        let seen = rows.skip(seen.start).take(seen.len());
        seen.zip(y..).map(|(r, y)| ScreenRow { y, ..r }).collect()
    }

    fn copied(rows: &[ScreenRow], a: (u16, u16), b: (u16, u16)) -> String {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 12));
        paint(&mut buf, rows, a, b, &theme).expect("the drag began on a row")
    }

    #[test]
    fn a_drag_in_the_detail_copies_its_words_joined_and_a_command_as_written() {
        let mut rows =
            vec![row(2, 0, "Frames 2 to 6 and the", false), row(3, 0, "plan are linked.", true)];
        rows.extend(code(4, "make  a-very-long-target", 8, 0..3));
        let said = "Frames 2 to 6 and the plan are linked.";
        assert_eq!(copied(&rows, (1, 2), (40, 6)), format!("{said}\nmake  a-very-long-target"));
        // Stopping short copies what it covered.
        assert_eq!(copied(&rows, (1, 2), (6, 4)), format!("{said}\nmake"));
        // Started outside the detail: today's drag.
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 10));
        assert_eq!(paint(&mut buf, &rows, (1, 1), (9, 3), &theme), None);
    }

    /// Words of a line are three cells in, four letters a row.
    #[test]
    fn a_line_past_the_window_copies_whole_only_from_all_its_rows() {
        let text = "aaaabbbbccccddddeeee";
        // Its head and its end scrolled off, both or one.
        for seen in [0..3, 1..4, 2..5, 1..2] {
            let rows = code(5, text, 4, seen.clone());
            let low = 4 + seen.len() as u16;
            assert_eq!(copied(&rows, (3, 5), (6, low)), text, "{seen:?}");
            assert_eq!(copied(&rows, (39, low), (1, 5)), text, "{seen:?}, upwards");
        }
        let rows = code(5, text, 4, 1..4);
        // From inside its first row on screen: to the line's own end.
        assert_eq!(copied(&rows, (5, 5), (6, 7)), "bbccccddddeeee");
        // Any less is what the drag covered, and no more.
        assert_eq!(copied(&rows, (3, 5), (5, 7)), "bbbbccccddd");
        assert_eq!(copied(&rows, (3, 5), (6, 6)), "bbbbcccc");
        assert_eq!(copied(&rows, (3, 6), (6, 7)), "ccccdddd");
        assert_eq!(copied(&rows, (4, 6), (5, 6)), "cc");
    }

    /// Two equal lines are two lines, and a drag over both keeps the break.
    #[test]
    fn a_drag_over_two_lines_keeps_each_apart() {
        let mut rows = code(2, "aaaabbbb", 4, 0..2);
        rows.extend(code(4, "aaaabbbb", 4, 0..2));
        assert_eq!(copied(&rows, (3, 2), (6, 5)), "aaaabbbb\naaaabbbb");
        assert_eq!(copied(&rows, (3, 3), (4, 4)), "bbbb\naa");
    }
}
