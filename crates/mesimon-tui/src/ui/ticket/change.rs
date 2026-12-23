//! A crown's setup proposal unfolded under its hand's bar (T-1573 S3,
//! T-1836): one line per change in the Settings dialog's words, a new
//! column's settings indented under it, a short `CROWN.md` diff under its
//! line (a long one behind Enter), one grey sentence for what the board will
//! do without the person, then Approve and Reject, a note beside the answer
//! it was written for (T-1871).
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

/// The cells a line's later rows stand in by, as its right words' row does.
const HANG: usize = 8;

/// A line and its right words: on one row where both fit, else the words
/// on a row of their own under it, so neither is cut. A line wider than its
/// row wraps under itself (T-1877): what the person approves is read whole,
/// never cut with `~` where its tail would hide.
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
    if rw == 0 && lw < width || lw + rw + 3 <= width {
        return vec![line(app, lit, selected, left, right, width)];
    }
    let theme = &app.theme;
    let ground = if selected { theme.selected_row() } else { Style::default() };
    let mut under = vec![Span::raw(" ".repeat(HANG))];
    under.extend(right);
    let mut out: Vec<Line<'static>> = if lw < width {
        vec![line(app, lit, selected, left, Vec::new(), width)]
    } else {
        wrapped(left, width).into_iter().map(|r| bar_row(theme, lit, r, width, ground)).collect()
    };
    if rw > 0 && HANG + rw <= width {
        out.push(bar_row(theme, lit, under, width, ground));
    } else if rw > 0 {
        out.extend(
            wrapped(under, width).into_iter().map(|r| bar_row(theme, lit, r, width, ground)),
        );
    }
    out
}

/// `spans` laid on rows of `width` cells less the last, each span keeping
/// its ink: broken after a space where one is, a word wider than a row at
/// its cells, every row after the first `HANG` cells in.
fn wrapped(spans: Vec<Span<'static>>, width: usize) -> Vec<Vec<Span<'static>>> {
    use unicode_segmentation::UnicodeSegmentation;
    let room = width.saturating_sub(1).max(HANG + 8);
    let mut rows = vec![Vec::new()];
    let mut used = 0;
    // Whether the row holds nothing yet but its hang.
    let mut fresh = true;
    let new_row = |rows: &mut Vec<Vec<Span<'static>>>, used: &mut usize, fresh: &mut bool| {
        rows.push(vec![Span::raw(" ".repeat(HANG))]);
        (*used, *fresh) = (HANG, true);
    };
    for s in spans {
        for piece in s.content.split_inclusive(' ') {
            if !fresh && used + piece.trim_end().width() > room {
                new_row(&mut rows, &mut used, &mut fresh);
            }
            let mut run = String::new();
            for g in piece.graphemes(true) {
                let w = g.width();
                // A space that falls at the break is the break's.
                if g == " " && used + w > room {
                    continue;
                }
                if used + w > room && !(fresh && run.is_empty()) {
                    rows.last_mut().expect("a row").push(Span::styled(run.clone(), s.style));
                    run.clear();
                    new_row(&mut rows, &mut used, &mut fresh);
                }
                run.push_str(g);
                used += w;
                fresh &= g == " ";
            }
            if !run.is_empty() {
                rows.last_mut().expect("a row").push(Span::styled(run, s.style));
            }
        }
    }
    rows
}

/// What a line says it changes: `before → after`, or what it makes where
/// nothing stands yet.
fn change_words(app: &App, l: &mesimon_core::proposal::Line) -> String {
    let words = if l.before.is_empty() {
        l.after.clone()
    } else {
        format!("{} {} {}", l.before, arrow(&app.theme), l.after)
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

const DIFF_LEAD: &str = "      ";

/// The columns a diff row's words have on a row of `width`: past the lead and
/// the mark, one kept at the edge.
fn diff_width(width: usize) -> usize {
    width.saturating_sub(DIFF_LEAD.width() + 2 + 1).max(8)
}

/// A `CROWN.md` line's diff rows: `+` for an added line, `−` for a removed
/// one, a list item's dash read as a bullet so it never reads as a removal.
fn diff_rows(app: &App, lit: bool, c: &ChangeSheet, k: usize, width: usize) -> Vec<Built> {
    let theme = &app.theme;
    let w = app.proposal_world();
    let lead = DIFF_LEAD;
    let text_w = diff_width(width);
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

/// The proposal's rows under the hand's words (T-1836).
pub(super) fn block(app: &App, s: &Sheet, h: &OpenHand, c: &ChangeSheet, width: usize) -> Laid {
    let theme = &app.theme;
    let lit = needs(app, h);
    let who = app.asker_word(h);
    let items = c.items();
    let cursor = crate::app::App::change_item(s);
    let typing = s.note_edit.is_some();
    let w = app.proposal_world();
    let mut out: Vec<Built> = vec![blank(theme, lit)];
    let mut focus: Option<(usize, usize)> = None;
    let mut caret = None;
    app.answers.diff_head.set(None);
    let diff_w = diff_width(width);
    if app.answers.diff_width.replace(diff_w) != diff_w {
        app.ctx_dirty();
    }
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
        if l.diffs() && c.long_diff(k, &w, diff_w) {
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
        if l.diffs() && c.diff_open(k, &w, diff_w) {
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
    for item in [Item::Apply, Item::Reject, Item::Lower] {
        let Some(idx) = items.iter().position(|it| *it == item) else { continue };
        let label = crate::app::App::change_label(item).unwrap_or("Lower the hand");
        // The cursor stays on the answer while its note is written.
        let selected = cursor == Some(item);
        // The note sits beside the answer it was written for and goes with
        // it alone, as on an ordinary decision's option (T-1633, T-1871).
        let noted = s.note_on.as_deref() == Some(label) && !s.note.is_empty();
        let extra = match &s.note_edit {
            Some(buf) if selected => Extra::Field(buf),
            _ if noted => Extra::Note(&s.note),
            None if selected && item != Item::Lower => Extra::Hint("n note"),
            _ => Extra::None,
        };
        let row = Row {
            label: format!("  {label}"),
            detail: String::new(),
            key: String::new(),
            act: Act::Close,
            digit: None,
        };
        let from = out.len();
        let (mut lines, at) = row_lines(app, lit, &row, idx, selected, width, extra);
        if let Some((y, x)) = at {
            caret = Some((from + y, x));
        }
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
