//! A hand's detail as the open hand draws it (T-1884): under its rule, no
//! bar in front, its words starting in the bar's own column, so a drag
//! copies them clean. Each line the agent wrote is a row of its own, wrapped
//! to the width (a wrapped row joins the one above when copied); a list item
//! hangs under its mark; a table is set in columns and a line's inline
//! markdown read by `rich`, as everywhere else (T-2037); a fence's lines and
//! a step's command are kept as written, on as many rows as each needs, and
//! copied as the one line they are (T-2164). The command is a stop `^n`
//! picks: under the detail's first line where that line leads into it (it
//! ends with a colon, as "Run in any terminal:"), else first.
use super::*;
use crate::app::hand_open::CopyRow;
use crate::rich::{letters, RowMeets};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// One row of the detail, with what the board's drag copies from it.
pub(super) struct DetailRow {
    pub line: Line<'static>,
    pub copy: Option<CopyRow>,
}

/// The rows of `detail` and a step's `command`, `width` cells wide. The
/// command's row is drawn in `command_style` where it is picked, and a
/// table's cells mark `picked`, whose words may wrap within a column.
pub(super) fn lay(
    theme: &crate::theme::Theme,
    detail: &str,
    command: &str,
    width: usize,
    command_style: Option<Style>,
    picked: Option<&mesimon_core::links::Found>,
) -> Vec<DetailRow> {
    let width = width.max(8);
    let ink = theme.dim1();
    let strong = theme.base().add_modifier(Modifier::BOLD);
    let mark = theme.dim2();
    let mut out = Vec::new();
    let command_row = |out: &mut Vec<DetailRow>| {
        let command = mesimon_core::text::scrub_cells(command, false);
        let style = command_style.unwrap_or_else(|| theme.base());
        out.extend(code_rows(&command, 2, width, style, true));
    };
    let lead = detail.lines().next().is_some_and(|l| l.trim_end().ends_with(':'));
    if !command.is_empty() && !lead {
        command_row(&mut out);
        if !detail.is_empty() {
            out.push(blank());
        }
    }
    let mut fence = false;
    let clean: Vec<String> =
        detail.lines().map(|l| mesimon_core::text::scrub_cells(l, false)).collect();
    let lines: Vec<&str> = clean.iter().map(String::as_str).collect();
    let mut next = 0;
    while next < lines.len() {
        let (n, line) = (next, lines[next]);
        next += 1;
        if n == 1 && lead && !command.is_empty() {
            command_row(&mut out);
        }
        if line.trim_start().starts_with("```") {
            fence = !fence;
            continue;
        }
        if fence {
            out.extend(code_rows(line, 2, width, ink, false));
            continue;
        }
        // A break is a blank row: a rule is the page's own (L1).
        if line.trim().is_empty() || crate::rich::is_break(line.trim()) {
            out.push(blank());
            continue;
        }
        // In columns: a no-break or ideographic space is one or two.
        let indent = line[..line.len() - line.trim_start().len()].width();
        let body = line.trim_start();
        let inset = indent.min(width / 2);
        if let Some((rows, taken)) =
            crate::rich::leading_table(&lines[n..], width - inset, theme, picked)
        {
            out.extend(rows.into_iter().map(|l| table_row(l, inset)));
            next = n + taken;
        } else if let Some((_, text)) = crate::rich::heading(body) {
            out.extend(wrapped(&letters(text, strong, theme), 0, "", mark, width));
        } else if let Some(text) = body.strip_prefix("> ").or_else(|| body.strip_prefix('>')) {
            out.extend(wrapped(&letters(text, ink, theme), 2, "", mark, width));
        } else if let Some((lead, text)) = item(body) {
            out.extend(wrapped(&letters(text, ink, theme), inset, &lead, mark, width));
        } else {
            out.extend(wrapped(&letters(body, ink, theme), inset, "", mark, width));
        }
    }
    if lead && !command.is_empty() && detail.lines().count() == 1 {
        command_row(&mut out);
    }
    out
}

fn blank() -> DetailRow {
    let copy = CopyRow { x: 0, drawn: String::new(), whole: None, joins: false, in_word: false };
    DetailRow { line: Line::default(), copy: Some(copy) }
}

/// A line kept as written, `indent` cells in, on as many rows as it needs
/// (T-2164): cut with `~`, its end could not be read anywhere. It breaks at
/// a lone space late in a row, else inside a word, its later rows two
/// cells further in; copied, the rows are the one line again. A `command`
/// on one row is copied whole however little of it a drag reached.
fn code_rows(
    text: &str,
    indent: usize,
    width: usize,
    style: Style,
    command: bool,
) -> Vec<DetailRow> {
    let hang = indent + 2;
    let cells = |c: &char| c.width().unwrap_or(0);
    let letters: Vec<char> = text.trim_end().chars().collect();
    let mut out: Vec<DetailRow> = Vec::new();
    let mut from = 0;
    // Whether the row begins inside a word, or in a run of spaces.
    let mut in_word = false;
    loop {
        let x = if from == 0 { indent } else { hang };
        let room = width.saturating_sub(x).max(2);
        let mut to = from;
        let mut used = 0;
        while to < letters.len() && (used + cells(&letters[to]) <= room || to == from) {
            used += cells(&letters[to]);
            to += 1;
        }
        let mut next = to;
        let mut broke = false;
        if to < letters.len() {
            // A lone space is what a drag puts back between two rows.
            let lone = |i: usize| {
                letters[i] == ' '
                    && i > from
                    && letters[i - 1] != ' '
                    && letters.get(i + 1).is_some_and(|c| *c != ' ')
            };
            // A space in the row's second half, so a long path after a short
            // command does not leave the command alone on its row.
            match (from + (to - from).div_ceil(2)..=to).rev().find(|&i| lone(i)) {
                Some(i) => (to, next) = (i, i + 1),
                None => {
                    // Spaces end no row: a copy drops them there.
                    while to > from + 1 && letters[to - 1] == ' ' {
                        to -= 1;
                    }
                    (next, broke) = (to, true);
                }
            }
        }
        let shown: String = letters[from..to].iter().collect();
        let line = Line::from(vec![Span::raw(" ".repeat(x)), Span::styled(shown.clone(), style)]);
        let whole = (command && from == 0 && next >= letters.len()).then(|| text.to_string());
        let copy = CopyRow { x: x as u16, drawn: shown, whole, joins: from > 0, in_word };
        out.push(DetailRow { line, copy: Some(copy) });
        if next >= letters.len() {
            return out;
        }
        (from, in_word) = (next, broke);
    }
}

/// A list item's mark and its words: `• ` for `-`, `*` or `+`, the number
/// as written for `1.` or `1)`.
fn item(body: &str) -> Option<(String, &str)> {
    for bullet in ["- ", "* ", "+ ", "• "] {
        if let Some(rest) = body.strip_prefix(bullet) {
            return Some(("• ".into(), rest));
        }
    }
    let digits = body.chars().take_while(char::is_ascii_digit).count();
    let rest = &body[digits..];
    if digits > 0 && digits < 4 {
        for close in [". ", ") "] {
            if let Some(words) = rest.strip_prefix(close) {
                return Some((format!("{}{}", &body[..digits], close), words));
            }
        }
    }
    None
}

/// A table's row as `rich` set it, `indent` cells in, with what a drag
/// copies from it: its words from their first, a wrapped one joining the row
/// above.
fn table_row(mut line: Line<'static>, indent: usize) -> DetailRow {
    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    let words = text.trim_start();
    let x = indent + text[..text.len() - words.len()].width();
    let meets = RowMeets::of(&line);
    let copy = CopyRow {
        x: x as u16,
        drawn: words.trim_end().to_string(),
        whole: None,
        joins: matches!(meets, Some(RowMeets::Wrapped | RowMeets::Broken)),
        in_word: meets == Some(RowMeets::Broken),
    };
    if indent > 0 {
        line.spans.insert(0, Span::raw(" ".repeat(indent)));
    }
    DetailRow { line, copy: Some(copy) }
}

/// Words wrapped to `width`: the first row `indent` cells in after `lead`
/// (a list item's mark, which it copies with), every later row under the
/// words, joining the row above when copied.
fn wrapped(
    text: &[(char, Style)],
    indent: usize,
    lead: &str,
    mark: Style,
    width: usize,
) -> Vec<DetailRow> {
    let hang = indent + lead.width();
    let room = width.saturating_sub(hang).max(4);
    let mut rows: Vec<Vec<(char, Style)>> = vec![Vec::new()];
    // Whether each row begins inside a word the board broke: copied, it
    // joins the row above with nothing, so a path or a hash comes out whole.
    let mut in_word = vec![false];
    let mut used = 0;
    // A run of spaces between words is the agent's (an aligned table, a
    // quoted sheet): kept within a row, dropped at a break.
    let mut gap = 0;
    for word in text.split(|(c, _)| *c == ' ') {
        if word.is_empty() {
            gap += 1;
            continue;
        }
        let space = gap + 1;
        gap = 0;
        let w: usize = word.iter().map(|(c, _)| c.width().unwrap_or(0)).sum();
        if used > 0 && used + space + w > room {
            rows.push(Vec::new());
            in_word.push(false);
            used = 0;
        }
        let row = rows.last_mut().expect("one row at least");
        if used > 0 {
            // Keep the next word's ink, but only join its link where both
            // words belong to the same occurrence (a multi-word label).
            let mut style = word[0].1;
            if style.underline_color.and_then(crate::rich::ticket_mark_of).is_some()
                && row.last().and_then(|(_, s)| s.underline_color) != style.underline_color
            {
                style = style.remove_modifier(Modifier::UNDERLINED);
                style.underline_color = None;
            }
            row.extend(std::iter::repeat_n((' ', style), space));
            used += space;
        }
        for &(c, s) in word {
            let cw = c.width().unwrap_or(0);
            if used + cw > room && used > 0 {
                rows.push(Vec::new());
                in_word.push(true);
                used = 0;
            }
            rows.last_mut().expect("one row at least").push((c, s));
            used += cw;
        }
    }
    rows.into_iter()
        .enumerate()
        .map(|(i, row)| {
            let words: String = row.iter().map(|(c, _)| *c).collect();
            let mut spans = Vec::new();
            if i == 0 {
                spans.push(Span::raw(" ".repeat(indent)));
                if !lead.is_empty() {
                    spans.push(Span::styled(lead.to_string(), mark));
                }
            } else {
                spans.push(Span::raw(" ".repeat(hang)));
            }
            let mut run = String::new();
            let mut style = None;
            for (c, s) in row {
                if style.is_some_and(|st| st != s) {
                    spans.push(Span::styled(std::mem::take(&mut run), style.unwrap_or_default()));
                }
                style = Some(s);
                run.push(c);
            }
            if !run.is_empty() {
                spans.push(Span::styled(run, style.unwrap_or_default()));
            }
            let (x, drawn) =
                if i == 0 { (indent, format!("{lead}{words}")) } else { (hang, words) };
            let copy =
                CopyRow { x: x as u16, drawn, whole: None, joins: i > 0, in_word: in_word[i] };
            DetailRow { line: Line::from(spans), copy: Some(copy) }
        })
        .collect()
}

/// The rule the closed hand's `+ detail` row becomes (T-1884): the bar, a
/// stroke, `detail` where it stood, and the stroke drawn out to the edge as
/// the hand opens (`open`, 0 to 1).
pub(super) fn rule(
    theme: &crate::theme::Theme,
    lit: bool,
    open: f32,
    width: usize,
) -> Line<'static> {
    let stroke = if theme.glyph_tier() == crate::glyphs::Tier::Ascii { "-" } else { "─" };
    let full = width.saturating_sub(10);
    let open = open.clamp(0.0, 1.0);
    let n = (full as f32 * open).round() as usize;
    let mut spans = vec![
        super::answers::bar(theme, lit),
        Span::styled(stroke, theme.dim3()),
        Span::raw(" "),
        Span::styled("detail", theme.dim2()),
        Span::raw(" "),
    ];
    if open >= 1.0 || n >= full {
        spans.push(Span::styled(stroke.repeat(full), theme.dim3()));
        return Line::from(spans);
    }
    spans.push(Span::styled(stroke.repeat(n), theme.dim3()));
    // Past the closed row's words a lighter stroke leads it; over them,
    // their last moment of fading still shows behind it (the approved
    // motion's anchor: "∙ enter more" gives way in the first frame).
    const CLOSED: [(&str, bool); 4] =
        [("∙ ", false), ("enter", true), (" ", false), ("more", false)];
    let words: usize = CLOSED.iter().map(|(w, _)| w.chars().count()).sum();
    if n >= words {
        spans.push(Span::styled(if stroke == "─" { "╌" } else { stroke }, theme.dim3()));
    } else if open * 12.0 < 0.5 {
        let mut skip = n;
        for (w, key) in CLOSED {
            let rest: String = w.chars().skip(skip).collect();
            skip = skip.saturating_sub(w.chars().count());
            if !rest.is_empty() {
                spans.push(Span::styled(rest, if key { theme.dim2() } else { theme.dim3() }));
            }
        }
    }
    Line::from(spans)
}

/// The row a windowed detail ends on: how many rows are below it, and the
/// keys that scroll them.
/// `keys` is the keymap's words for them (T-1884).
pub(super) fn more(theme: &crate::theme::Theme, n: usize, keys: Option<String>) -> Line<'static> {
    let arrow = crate::glyphs::behind_mark(theme.glyph_tier());
    let rows = if n == 1 { "row" } else { "rows" };
    let how = keys.map(|k| format!(" ∙ {k}")).unwrap_or_default();
    Line::from(Span::styled(format!("{arrow} {n} more {rows}{how}"), theme.dim3()))
}

/// Words said where the detail would be: one or more rows in `dim2`.
pub(super) fn said(theme: &crate::theme::Theme, words: &str, width: usize) -> Vec<DetailRow> {
    // A daemon's or a host's words cross the scrub as every drawn word does.
    let words = mesimon_core::text::scrub_cells(words, false);
    let letters: Vec<_> = words.chars().map(|c| (c, theme.dim2())).collect();
    wrapped(&letters, 0, "", theme.dim2(), width.max(8))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Flavor, Profile, Theme};

    fn words(rows: &[DetailRow]) -> Vec<String> {
        rows.iter().map(|r| r.line.spans.iter().map(|s| s.content.as_ref()).collect()).collect()
    }

    #[test]
    fn a_command_wraps_whole_and_a_list_hangs_under_its_mark() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let rows = lay(
            &theme,
            "Run it:\n- one two three four five six seven\n```\nlong fenced line that is cut\n```",
            "make a-very-long-target",
            20,
            None,
            None,
        );
        assert_eq!(
            words(&rows),
            [
                "Run it:",
                "  make a-very-long-t",
                "    arget",
                "• one two three four",
                "  five six seven",
                "  long fenced line",
                "    that is cut",
            ]
        );
        let copy: Vec<_> = rows.iter().map(|r| r.copy.clone().unwrap()).collect();
        assert!(copy[2].joins && copy[2].in_word, "a broken word comes back whole");
        assert!(copy[4].joins && !copy[3].joins);
        assert_eq!((copy[4].x, copy[4].drawn.as_str()), (2, "five six seven"));
        assert!(copy[6].joins && !copy[6].in_word && !copy[5].joins);
        // With no line leading into it, the command comes first.
        let rows = lay(&theme, "It builds the trial.", "make trial", 20, None, None);
        assert_eq!(words(&rows), ["  make trial", "", "It builds the trial."]);
        let rows = lay(&theme, "Run it:", "make trial", 20, None, None);
        assert_eq!(words(&rows), ["Run it:", "  make trial"]);
    }

    /// T-2164: a line kept as written loses nothing at any width: no row is
    /// cut or runs past it, and copied, its rows are the line again.
    #[test]
    fn a_code_line_is_whole_at_every_width() {
        let lines = [
            "python3 -B ~/.local/state/mesimon/0f3c2a91d7e45b18/worktrees/T-1729/trial.py --all",
            "    let  spaced   =    \"two  runs   of    spaces\";     // and a tail",
            "| wide | 表の行は二つの桁を取る | ends |",
            "        ",
            "x",
            "",
        ];
        for text in lines {
            for width in 16..90 {
                let rows = code_rows(text, 2, width, Style::default(), false);
                let mut back = String::new();
                for (i, r) in rows.iter().enumerate() {
                    let copy = r.copy.as_ref().unwrap();
                    if i > 0 {
                        assert!(copy.joins, "{width}: {text}");
                        if !copy.in_word {
                            back.push(' ');
                        }
                    }
                    // The drag trims each row's end (`detail_copy`).
                    back.push_str(copy.drawn.trim_end());
                    assert!(r.line.width() <= width, "{width}: {:?}", r.line);
                }
                assert_eq!(back, text.trim_end(), "{width}");
            }
        }
    }

    /// T-2037: a table is set in columns, not shown as its pipes; too narrow
    /// for columns it is read out a row at a time.
    #[test]
    fn a_table_is_set_in_columns() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let detail = "Runs:\n| road | passed |\n|:-----|-------:|\n| **hooks** | 5,611 |\n| `mod` | 419 |\nAll of them.";
        let rows = lay(&theme, detail, "", 40, None, None);
        assert_eq!(
            words(&rows),
            ["Runs:", "road    passed", "hooks    5,611", "mod        419", "All of them."]
        );
        let copy = rows[2].copy.clone().unwrap();
        assert_eq!((copy.x, copy.drawn.as_str(), copy.joins), (0, "hooks    5,611", false));
        assert!(rows[1].line.spans[0].style.add_modifier.contains(Modifier::BOLD), "the header");
        let narrow = words(&lay(&theme, detail, "", 12, None, None));
        assert!(narrow.iter().all(|r| !r.contains('|') && r.width() <= 12), "{narrow:?}");
        assert!(narrow.contains(&"road: hooks".to_string()), "{narrow:?}");
        // In a fence it is what the agent wrote.
        let fenced = lay(&theme, "```\n| a | b |\n|---|---|\n```", "", 40, None, None);
        assert_eq!(words(&fenced), ["  | a | b |", "  |---|---|"]);
    }

    /// T-2037: inline marks are read, never drawn; what is no mark stays.
    #[test]
    fn a_lines_inline_markdown_is_read() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let drawn = |s: &str| words(&lay(&theme, s, "", 80, None, None));
        assert_eq!(
            drawn("*Read* ~~this~~ [the log](https://example.com/7)   __now__"),
            ["Read this the log https://example.com/7   now"]
        );
        assert_eq!(
            drawn("#123 keeps snake_case_names and 2 * 3 * 4"),
            ["#123 keeps snake_case_names and 2 * 3 * 4"]
        );
        assert_eq!(drawn("## Next\n---\nWords"), ["Next", "", "Words"]);
    }

    /// Carbon: an indent is measured in the columns it takes, an
    /// ideographic space two, never in its bytes (three).
    #[test]
    fn an_indent_is_its_columns() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let rows = lay(&theme, "\u{3000}word", "", 20, None, None);
        assert_eq!(rows[0].copy.as_ref().unwrap().x, 2, "{:?}", words(&rows));
    }

    /// Carbon: words the board says itself (a host, a daemon's error)
    /// cross the scrub as every drawn word does.
    #[test]
    fn what_the_board_says_crosses_the_scrub() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let rows = said(&theme, "could not read: \u{1b}]0;owned\u{7}\u{1b}[31mred", 60);
        let drawn = words(&rows).concat();
        assert!(!drawn.contains('\u{1b}') && !drawn.contains('\u{7}'), "{drawn:?}");
    }
}
