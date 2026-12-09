//! A crown's setup proposal unfolded under its hand's bar (T-1573 S3,
//! T-1836): one line per change in the Settings dialog's words, a new
//! column's settings indented under it, a short `CROWN.md` diff under its
//! line (a long one behind Enter), one grey sentence for what the board will
//! do without the person, the note on its own row, then Approve and Reject.
//! Every row wears the bar, blank ones too, so the lit run is never broken.
use super::*;
use crate::app::change_sheet::{ChangeSheet, Item};
use crate::app::hand_answers::Sheet;
use mesimon_core::proposal::{LineState, Mark};

/// What one block of the proposal is: its lines, the caret where a field
/// types, and the lines the cursor's item spans (the window keeps them).
pub(super) struct Laid {
    pub lines: Vec<Built>,
    pub caret: Option<(usize, u16)>,
    pub focus: Option<(usize, usize)>,
}

fn arrow(app: &App) -> &'static str {
    if app.theme.glyph_tier() == crate::glyphs::Tier::Ascii {
        "->"
    } else {
        "→"
    }
}

/// A row of `left` spans with `right` at the row's right edge, the cursor's
/// ground behind it where selected. The left side gives up its last cells
/// to the right side's words.
fn line(
    app: &App,
    lit: bool,
    selected: bool,
    left: Vec<Span<'static>>,
    right: Vec<Span<'static>>,
    width: usize,
) -> Line<'static> {
    let theme = &app.theme;
    let ground = if selected { theme.selected_row() } else { Style::default() };
    let right_w = super::super::super::spans_width(&right);
    let room = width.saturating_sub(right_w + if right_w > 0 { 3 } else { 1 });
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    for s in left {
        let w = s.content.width();
        if used + w <= room {
            used += w;
            spans.push(s);
        } else {
            let cut = truncate(&s.content, room.saturating_sub(used));
            used += cut.width();
            spans.push(Span::styled(cut, s.style));
            break;
        }
    }
    if right_w > 0 {
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used + right_w + 1))));
        spans.extend(right);
        spans.push(Span::raw(" "));
    }
    bar_row(theme, lit, spans, width, ground)
}

/// A line and its right words: on one row where both fit, else the words
/// on a row of their own under it, so neither is cut.
fn line_rows(
    app: &App,
    lit: bool,
    selected: bool,
    left: Vec<Span<'static>>,
    right: Vec<Span<'static>>,
    width: usize,
) -> Vec<Line<'static>> {
    let spans_width = super::super::super::spans_width;
    let (lw, rw) = (spans_width(&left), spans_width(&right));
    if rw == 0 || lw + rw + 3 <= width {
        return vec![line(app, lit, selected, left, right, width)];
    }
    let theme = &app.theme;
    let ground = if selected { theme.selected_row() } else { Style::default() };
    let mut under = vec![Span::raw("        ")];
    under.extend(right);
    vec![
        line(app, lit, selected, left, Vec::new(), width),
        bar_row(theme, lit, under, width, ground),
    ]
}

/// What a line says it changes: `before → after`, or what it makes where
/// nothing stands yet.
fn change_words(app: &App, l: &mesimon_core::proposal::Line) -> String {
    let words = if l.before.is_empty() {
        l.after.clone()
    } else {
        format!("{} {} {}", l.before, arrow(app), l.after)
    };
    mesimon_core::text::scrub_cells(&words, false)
}

/// A line's state at its right: quiet where it is already so or new since
/// the crown's renewal, in the needs-you ink where the board moved since the
/// crown asked.
fn state_words(
    app: &App,
    lit: bool,
    c: &ChangeSheet,
    l: &mesimon_core::proposal::Line,
    who: &str,
) -> Vec<Span<'static>> {
    let theme = &app.theme;
    match &l.state {
        LineState::Open if c.new.contains(&l.change) => {
            vec![Span::styled("new".to_string(), theme.dim2())]
        }
        LineState::Open => Vec::new(),
        LineState::AlreadySo => vec![Span::styled("already so".to_string(), theme.dim2())],
        LineState::Changed(now) => vec![Span::styled(
            mesimon_core::text::scrub_cells(&format!("changed since {who} asked: {now}"), false),
            attn_ink(theme, lit),
        )],
    }
}

/// A `CROWN.md` line's diff rows: `+` for an added line, `−` for a removed
/// one, a list item's dash read as a bullet so it never reads as a removal.
fn diff_rows(app: &App, lit: bool, c: &ChangeSheet, k: usize, width: usize) -> Vec<Built> {
    let theme = &app.theme;
    let w = app.proposal_world();
    let lead = "      ";
    let text_w = width.saturating_sub(lead.width() + 2 + 1).max(8);
    let minus = if theme.glyph_tier() == crate::glyphs::Tier::Ascii { "- " } else { "− " };
    let bullet = if theme.glyph_tier() == crate::glyphs::Tier::Ascii { "* " } else { "• " };
    let mut out = Vec::new();
    let l = &c.lines[k];
    if c.waits(l.change) {
        let why = l.doc.and_then(|scope| app.proposal_doc_error(scope));
        let words = why.map_or_else(|| "Reading CROWN.md…".to_string(), str::to_string);
        out.extend(words_lines(theme, lit, &words, width, theme.dim2(), lead));
        return out;
    }
    if let Some(scope) = l.doc {
        if mesimon_core::mcp::crown_doc_truncated(w.doc(scope).text) {
            out.extend(words_lines(
                theme,
                lit,
                "Crown’s inline view ended at 16 KiB",
                width,
                theme.dim2(),
                lead,
            ));
        }
    }
    let mut last = theme.dim1();
    for row in c.diff(k, &w, text_w) {
        let (mark, ink) = match row.mark {
            Mark::Add => ("+ ", theme.base()),
            Mark::Remove => (minus, theme.dim2()),
            Mark::More => ("  ", last),
            _ => ("  ", theme.dim1()),
        };
        if row.mark != Mark::More {
            last = ink;
        }
        let text = match row.text.strip_prefix("- ").or_else(|| row.text.strip_prefix("* ")) {
            Some(rest) if row.mark != Mark::More => format!("{bullet}{rest}"),
            _ => row.text.clone(),
        };
        let text = truncate(&mesimon_core::text::scrub_cells(&text, false), text_w);
        out.push(Built::of(bar_row(
            theme,
            lit,
            vec![
                Span::raw(lead),
                Span::styled(mark.to_string(), theme.dim1()),
                Span::styled(text, ink),
            ],
            width,
            Style::default(),
        )));
    }
    out
}

/// The note's field on its own row, the cursor's ground behind it: `Note ❯`
/// and the words, at most five rows, the caret's kept in.
fn note_field(
    app: &App,
    lit: bool,
    buf: &crate::text::EditBuffer,
    width: usize,
) -> (Vec<Built>, (usize, u16)) {
    let theme = &app.theme;
    let mark = cursor_mark(theme);
    let lead = format!("  Note {mark}");
    let pad = " ".repeat(lead.width());
    let ground = theme.selected_row();
    let (rows, cx, cy) =
        crate::text::edit_rows(buf, width.saturating_sub(lead.width() + 1).max(1), 5);
    let head = || {
        vec![
            Span::raw("  "),
            Span::styled("Note".to_string(), theme.dim1().add_modifier(Modifier::BOLD)),
            Span::styled(format!(" {mark}"), theme.dim2()),
        ]
    };
    let mut out = Vec::new();
    for (i, r) in rows.into_iter().enumerate() {
        let mut spans = if i == 0 { head() } else { vec![Span::raw(pad.clone())] };
        spans.push(Span::styled(r, theme.base()));
        out.push(Built::of(bar_row(theme, lit, spans, width, ground)));
    }
    if out.is_empty() {
        out.push(Built::of(bar_row(theme, lit, head(), width, ground)));
    }
    (out, (cy, 2 + lead.width() as u16 + cx))
}

/// The proposal's rows under the hand's words (T-1836).
pub(super) fn block(app: &App, s: &Sheet, h: &OpenHand, c: &ChangeSheet, width: usize) -> Laid {
    let theme = &app.theme;
    let lit = needs(app, h);
    let who = app.asker_word(h);
    let noted = crate::app::App::change_noted(s);
    let items = c.items(noted);
    let cursor = crate::app::App::change_item(s);
    let typing = s.note_edit.is_some();
    let w = app.proposal_world();
    let mut out: Vec<Built> = vec![blank(theme, lit)];
    let mut focus: Option<(usize, usize)> = None;
    let mut caret = None;
    app.answers.diff_head.set(None);
    let row_of = |item: Item| if typing { None } else { items.iter().position(|it| *it == item) };

    let mut k = 0;
    while k < c.lines.len() {
        let l = &c.lines[k];
        let selected = !typing && cursor == Some(Item::Line(k));
        if k > 0 {
            out.push(blank(theme, lit));
        }
        let from = out.len();
        let lead = if selected { cursor_mark(theme) } else { "  " };
        let ls = label_style(theme, selected).add_modifier(Modifier::BOLD);
        let mut left = vec![
            Span::styled(lead.to_string(), label_style(theme, selected)),
            Span::styled(mesimon_core::text::scrub_cells(&l.what, false), ls),
        ];
        let words = change_words(app, l);
        if !words.is_empty() {
            left.push(Span::raw("  "));
            left.push(Span::styled(words, theme.dim1()));
        }
        let mut right = state_words(app, lit, c, l, who);
        if l.doc.is_some() && c.long_diff(k, &w) {
            if !right.is_empty() {
                right.push(Span::styled(" ∙ ".to_string(), theme.dim2()));
            }
            let word = if c.shown.contains(&k) { "Hide" } else { "Show" };
            right.push(Span::styled(word.to_string(), theme.dim2()));
        }
        for r in line_rows(app, lit, selected, left, right, width) {
            out.push(Built { row: row_of(Item::Line(k)), ..Built::of(r) });
        }
        // The lines under it: a new column's settings, a place's settings.
        let mut j = k + 1;
        while j < c.lines.len() && c.lines[j].indent {
            let u = &c.lines[j];
            let mut left = vec![
                Span::raw("      "),
                Span::styled(
                    format!("{}: ", mesimon_core::text::scrub_cells(&u.what, false)),
                    theme.dim1(),
                ),
                Span::styled(change_words(app, u), theme.base()),
            ];
            if u.before.is_empty() && u.after.is_empty() {
                left.pop();
            }
            let right = state_words(app, lit, c, u, who);
            for r in line_rows(app, lit, false, left, right, width) {
                out.push(Built { row: row_of(Item::Line(k)), ..Built::of(r) });
            }
            j += 1;
        }
        if l.doc.is_some() && c.diff_open(k, &w) {
            out.extend(diff_rows(app, lit, c, k, width));
        }
        if selected {
            // A diff is read down from its line's first row (`diff_scroll`),
            // the same row the window measures how far it went from.
            app.answers.diff_head.set(Some(from));
            let top = (from + c.diff_scroll).min(out.len() - 1);
            focus = Some((top, out.len() - 1));
        }
        k = j;
    }
    out.push(blank(theme, lit));
    // What the board will do without the person, and who else sees it.
    for n in &c.notes {
        out.extend(words_lines(theme, lit, n, width, theme.dim1(), "  "));
        out.push(blank(theme, lit));
    }
    // Why Approve is off, and a refusal, above the rows that act.
    if let Some(b) = &c.blocked {
        out.extend(words_lines(theme, lit, b, width, theme.err_text(), "  "));
        out.push(blank(theme, lit));
    }
    if !app.answers.error.is_empty() {
        out.extend(words_lines(theme, lit, &app.answers.error, width, theme.err_text(), "  "));
        out.push(blank(theme, lit));
    }
    // The note, on its own row, goes with whichever answer is chosen.
    if let Some(buf) = &s.note_edit {
        let from = out.len();
        let (lines, (y, x)) = note_field(app, lit, buf, width);
        caret = Some((from + y, x));
        out.extend(lines);
        focus = Some((from, out.len() - 1));
        out.push(blank(theme, lit));
    } else if !s.note.is_empty() {
        let selected = cursor == Some(Item::Note);
        let lead = if selected { cursor_mark(theme) } else { "  " };
        let from = out.len();
        let head = format!("Note to {who}: ");
        let room = width.saturating_sub(lead.width() + head.width() + 1).max(8);
        let words = mesimon_core::text::scrub_cells(&s.note, false);
        let ground = if selected { theme.selected_row() } else { Style::default() };
        for (i, part) in crate::peek::wrap(&words, room, usize::MAX).into_iter().enumerate() {
            let spans = if i == 0 {
                vec![
                    Span::styled(lead.to_string(), label_style(theme, selected)),
                    Span::styled(head.clone(), theme.dim1()),
                    Span::styled(part, theme.base()),
                ]
            } else {
                vec![
                    Span::raw(" ".repeat(lead.width() + head.width())),
                    Span::styled(part, theme.base()),
                ]
            };
            out.push(Built {
                row: row_of(Item::Note),
                ..Built::of(bar_row(theme, lit, spans, width, ground))
            });
        }
        if selected {
            focus = Some((from, out.len() - 1));
        }
        out.push(blank(theme, lit));
    }
    for (item, label) in [(Item::Apply, "Approve"), (Item::Reject, "Reject")] {
        let Some(idx) = items.iter().position(|it| *it == item) else { continue };
        let selected = !typing && cursor == Some(item);
        let row = Row {
            label: format!("  {label}"),
            detail: String::new(),
            key: String::new(),
            act: Act::Close,
            digit: None,
        };
        let from = out.len();
        let (mut lines, _) = row_lines(app, lit, &row, idx, selected, width, Extra::None);
        if typing {
            unclickable(&mut lines);
        }
        // An Approve that is off reads quiet.
        if item == Item::Apply && c.blocked.is_some() {
            for b in &mut lines {
                for sp in b.line.spans.iter_mut().skip(1) {
                    sp.style = sp.style.patch(theme.dim2());
                }
            }
        }
        out.extend(lines);
        if selected {
            focus = Some((from, out.len() - 1));
        }
    }
    Laid { lines: out, caret, focus }
}

/// The open hand's rows while its proposal is not read yet, or could not be.
pub(super) fn reading(app: &App, h: &OpenHand, width: usize) -> Vec<Built> {
    let theme = &app.theme;
    let lit = needs(app, h);
    let t = app.ticket_page();
    let words = match t.and_then(|t| app.proposal_entry(t, &h.id)).map(|e| &e.body) {
        Some(crate::app::proposals::Body::Failed(why)) => {
            format!("The proposal could not be read: {why}")
        }
        _ => "Reading the proposal…".into(),
    };
    let mut out = vec![blank(theme, lit)];
    out.extend(words_lines(theme, lit, &words, width, theme.dim1(), "  "));
    out
}
