//! The lit ask and its answer sheet (T-1607). A selected typed ask wears a
//! bar in the needs-you colour down its rows and a bold head that names what
//! Enter finds; everything else in PREVIEW recedes. Enter hangs a framed
//! sheet from it, over a page receded whole but for the ask's head and
//! question. Nothing unsent is ever drawn in the conversation.
use super::*;
use crate::app::hand_answers::{Act, Row, Sheet, Step};
use mesimon_core::person_hand::OpenHand;

/// The bar's glyph: a quarter block, the description bar's stroke, and `|`
/// on the profiles that draw no block.
pub(crate) fn bar_char(theme: &crate::theme::Theme) -> char {
    if matches!(theme.profile, crate::theme::Profile::Mono | crate::theme::Profile::Ansi8) {
        '|'
    } else {
        '▎'
    }
}

fn bar_style(theme: &crate::theme::Theme) -> Style {
    theme.attn_text().add_modifier(Modifier::BOLD)
}

/// The bar span that takes a lit row's gutter.
fn bar(theme: &crate::theme::Theme) -> Span<'static> {
    Span::styled(format!("{} ", bar_char(theme)), bar_style(theme))
}

/// The words an earlier occurrence's `→ latest ask` row says.
pub(crate) const LATEST_WORDS: &str = "latest ask";

/// The link an earlier occurrence of a renewed ask leads by.
pub(super) fn latest_link(id: &str) -> crate::app::TicketLink {
    crate::app::TicketLink {
        label: None,
        text: LATEST_WORDS.into(),
        target: crate::app::LinkTarget::Ask(id.to_string()),
    }
}

/// An earlier occurrence's `→ latest ask` row, the pick's ink while picked.
pub(super) fn latest_row(theme: &crate::theme::Theme, picked: bool) -> Line<'static> {
    let arrow = if theme.glyph_tier() == crate::glyphs::Tier::Ascii { "->" } else { "→" };
    let style = if picked {
        theme.selected_row().fg(theme.sel.base).add_modifier(Modifier::BOLD)
    } else {
        theme.dim1().add_modifier(Modifier::UNDERLINED)
    };
    Line::from(vec![Span::raw(GUTTER), Span::styled(format!("{arrow} {LATEST_WORDS}"), style)])
}

/// What a lit ask's head says Enter finds, and the key at its right.
fn head_words(app: &App, h: &OpenHand) -> (String, &'static str) {
    let who = app.asker_word(h);
    let Some(spec) = &h.ask else { return (String::new(), "") };
    if app.kept_for(&h.id).is_some_and(|k| !app.kept_changed(k)) {
        return ("kept, not sent".into(), if folded(app, &h.id) { "" } else { "enter review" });
    }
    if folded(app, &h.id) {
        let (what, _) = head_words_open(app, h, spec, who);
        return (what, "");
    }
    head_words_open(app, h, spec, who)
}

fn head_words_open(
    _app: &App,
    h: &OpenHand,
    spec: &mesimon_core::person_hand::AskSpec,
    who: &str,
) -> (String, &'static str) {
    match h.status.as_str() {
        "open" => (
            match spec.kind.as_str() {
                "decision" => format!("{} choices", spec.options.len()),
                "question" => "your written answer".into(),
                "step" => "a step for you".into(),
                _ => "a notice".into(),
            },
            "enter answer",
        ),
        "unsafe_input" => ("held: edit your answer".into(), "enter answer"),
        "queued" | "sending" => (format!("sending to {who}"), ""),
        "waiting" | "delivered" => (format!("waiting for {who}"), ""),
        "delivery_unknown" => ("delivery unknown".into(), "enter review"),
        "asker_unavailable" => ("undelivered".into(), "enter review"),
        "stale" => ("target changed".into(), "enter review"),
        _ => (String::new(), ""),
    }
}

/// The lit ask's head (State 1): the bar, `! <agent> raised a hand`, its
/// time, what Enter finds, all bold in the needs-you ink but the time, and
/// `enter answer` at the right in `dim1`. `width` is the row's cells.
pub(super) fn lit_head(app: &App, h: &OpenHand, width: usize) -> Line<'static> {
    let theme = &app.theme;
    let now = mesimon_core::clock::now_ms();
    let ink = theme.attn_text().add_modifier(Modifier::BOLD);
    let time = super::super::transcript::when(Some(h.at_ms), now);
    let (what, key) = head_words(app, h);
    let mut spans = vec![
        bar(theme),
        Span::styled(format!("! {} raised a hand", app.asker_word(h)), ink),
        Span::styled(format!("  {time}"), theme.dim2()),
    ];
    if !what.is_empty() {
        spans.push(Span::styled(format!(" ∙ {what}"), ink));
    }
    let used = super::super::spans_width(&spans);
    if !key.is_empty() && used + key.width() + 2 <= width {
        spans.push(Span::raw(" ".repeat(width - used - key.width())));
        spans.push(Span::styled(key, theme.dim1()));
    }
    Line::from(spans)
}

/// A lit ask's word rows: the bar where the gutter was.
pub(super) fn lit_body(app: &App, rows: &mut [Line<'static>]) {
    for row in rows {
        match row.spans.first_mut() {
            Some(first) if first.content == GUTTER => *first = bar(&app.theme),
            _ => row.spans.insert(0, bar(&app.theme)),
        }
    }
}

/// Whether the sheet is open on `id`: its ask folds to its head and
/// question.
pub(super) fn folded(app: &App, id: &str) -> bool {
    app.sheet_hand().is_some_and(|(s, _)| s.id == id)
}

/// What a page row's lit ask stamp depends on: the sheet over it, its
/// state and whether an answer is kept for it.
pub(super) fn lit_stamp(app: &App, id: Option<&str>) -> u64 {
    let Some(id) = id else { return 0 };
    let h = app.open_hand(id);
    crate::text::hash64((
        folded(app, id),
        h.map(|h| (h.status.as_str(), h.revision, h.ask.is_some())),
        app.kept_for(id).map(|k| (k.answer.revision, app.kept_changed(k))),
    ))
}

/// The lit rows on screen inside `area`: the rows whose gutter holds the
/// bar, and the bar's column.
fn lit_rows(f: &mut Frame, app: &App, area: Rect) -> Option<(u16, std::ops::Range<u16>)> {
    let buf = f.buffer_mut();
    let theme = &app.theme;
    let glyph = bar_char(theme).to_string();
    // The bar stands in the gutter's first cell, in the needs-you ink where
    // the profile has colour: a bold `|` or `▎` a line of words begins with
    // is never it.
    let inked = |c: &ratatui::buffer::Cell| {
        theme.profile == crate::theme::Profile::Mono || c.fg == theme.attn
    };
    let mut found: Option<(u16, u16, u16)> = None;
    for y in area.y..area.bottom() {
        let x = Some(area.x).filter(|&x| {
            let c = &buf[(x, y)];
            c.symbol() == glyph && c.modifier.contains(Modifier::BOLD) && inked(c)
        });
        match (x, &mut found) {
            (Some(x), None) => found = Some((x, y, y + 1)),
            (Some(_), Some((_, _, end))) if *end == y => *end = y + 1,
            _ => {}
        }
    }
    found.map(|(x, from, to)| (x, from..to))
}

/// The `→ latest ask` rows on screen, each the pointer's (T-1607): in the
/// order drawn, as `App::visible_latest` lists their asks.
fn latest_hits(f: &mut Frame, app: &App, area: Rect) {
    let buf = f.buffer_mut();
    let mut n = 0;
    for y in area.y..area.bottom() {
        let row: String = (area.x..area.right()).map(|x| buf[(x, y)].symbol()).collect();
        let Some(at) = row.find(LATEST_WORDS) else { continue };
        let lead = row[..at].width() as u16;
        if lead > 5 {
            continue;
        }
        let rect = Rect {
            x: area.x,
            y,
            width: (lead + LATEST_WORDS.width() as u16).min(area.width),
            height: 1,
        };
        app.hits.borrow_mut().record(rect, crate::mouse::Target::Latest(n));
        n += 1;
    }
}

/// Recedes every cell of `area` but those of `keep` (a row range across
/// `keep_x`).
fn recede(
    f: &mut Frame,
    app: &App,
    area: Rect,
    keep: Option<(std::ops::Range<u16>, std::ops::Range<u16>)>,
) {
    let theme = &app.theme;
    let buf = f.buffer_mut();
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            if keep.as_ref().is_some_and(|(rows, xs)| rows.contains(&y) && xs.contains(&x)) {
                continue;
            }
            let cell = &mut buf[(x, y)];
            cell.fg = theme.recede(cell.fg);
            if cell.bg != ratatui::style::Color::Reset && Some(cell.bg) != theme.bg {
                cell.bg = theme.recede_ground(cell.bg);
            }
        }
    }
}

/// The lit ask's page, after everything else is drawn: State 1 recedes the
/// rest of PREVIEW (`preview`); an open sheet recedes the whole page but the
/// ask's head and question, then hangs from it.
pub(super) fn overlay(f: &mut Frame, app: &App, preview: Option<Rect>, two_zone: bool) {
    let screen = f.area();
    let Some(preview) = preview else { return };
    // A muted conversation (T-1611) is a picture: none of its rows is the
    // pointer's.
    if !app.preview_muted.get() {
        latest_hits(f, app, preview);
    }
    let lit = lit_rows(f, app, preview);
    let keep_x = preview.x..preview.right();
    if app.sheet_hand().is_none() {
        if app.lit_ask().is_some() && lit.is_some() {
            recede(f, app, preview, lit.clone().map(|(_, rows)| (rows, keep_x)));
        }
        return;
    }
    let page = Rect { height: screen.height.saturating_sub(1), ..screen };
    // The narrow page's sheet stands over the ask and carries its question:
    // nothing of the page stays lit beside it.
    let keep = lit.clone().filter(|_| two_zone).map(|(_, rows)| (rows, keep_x.clone()));
    recede(f, app, page, keep);
    draw_sheet(f, app, preview, lit, two_zone);
}

/// One drawn line of the sheet's body, and the row it belongs to.
struct Drawn {
    line: Line<'static>,
    row: Option<usize>,
}

fn words_lines(text: &str, width: usize, style: Style, lead: &str) -> Vec<Drawn> {
    let mut out = Vec::new();
    for para in text.split('\n') {
        let clean = mesimon_core::text::scrub_cells(para, true);
        let rows = crate::peek::wrap(&clean, width.saturating_sub(lead.width()).max(1), usize::MAX);
        if rows.is_empty() {
            out.push(Drawn { line: Line::default(), row: None });
        }
        for r in rows {
            out.push(Drawn {
                line: Line::from(vec![Span::raw(lead.to_string()), Span::styled(r, style)]),
                row: None,
            });
        }
    }
    out
}

fn blank() -> Drawn {
    Drawn { line: Line::default(), row: None }
}

/// A selectable row, wrapped, never cut: its lead (`❯` on the cursor's),
/// its digit or key letter, its words, and its quiet detail and key at the
/// right of its first line.
fn row_lines(app: &App, row: &Row, idx: usize, selected: bool, width: usize) -> Vec<Drawn> {
    let theme = &app.theme;
    let mark = if theme.glyph_tier() == crate::glyphs::Tier::Ascii { '>' } else { '❯' };
    let lead = if selected { format!(" {mark} ") } else { "   ".to_string() };
    let num = match (row.digit, row.act == Act::Clarify) {
        (Some(d), _) => format!("{d}  "),
        (None, true) => "c  ".to_string(),
        _ => String::new(),
    };
    let label_style = if selected {
        Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD)
    } else {
        theme.base()
    };
    let right = if row.act == Act::Clarify { String::new() } else { row.key.clone() };
    let detail = row.detail.clone();
    let after = |w: &str| if w.is_empty() { 0 } else { w.width() + 2 };
    let room = width.saturating_sub(lead.width() + num.width() + after(&right) + 1).max(8);
    let inline_detail = !detail.is_empty() && row.label.width() + 2 + detail.width() <= room;
    let label_room = if inline_detail { room.saturating_sub(detail.width() + 2) } else { room };
    let words = crate::peek::wrap(
        &mesimon_core::text::scrub_cells(&row.label, false),
        label_room.max(1),
        usize::MAX,
    );
    let row_style = if selected { theme.selected_row() } else { Style::default() };
    let mut out = Vec::new();
    for (i, w) in words.iter().enumerate() {
        let mut spans = vec![
            Span::styled(if i == 0 { lead.clone() } else { "   ".into() }, label_style),
            Span::styled(
                if i == 0 { num.clone() } else { " ".repeat(num.width()) },
                if selected { label_style } else { theme.dim2() },
            ),
            Span::styled(w.clone(), label_style),
        ];
        if i == 0 && inline_detail {
            spans.push(Span::styled(format!("  {detail}"), theme.dim2()));
        }
        let used = super::super::spans_width(&spans);
        if i == 0 && !right.is_empty() {
            spans.push(Span::raw(" ".repeat(width.saturating_sub(used + right.width() + 1))));
            spans.push(Span::styled(right.clone(), theme.dim2()));
            spans.push(Span::raw(" "));
        } else {
            spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
        }
        out.push(Drawn { line: Line::from(spans).style(row_style), row: Some(idx) });
    }
    if !inline_detail && !detail.is_empty() {
        let pad = " ".repeat(lead.width() + num.width());
        for w in crate::peek::wrap(&detail, room.max(1), usize::MAX) {
            let used = pad.width() + w.width();
            out.push(Drawn {
                line: Line::from(vec![
                    Span::raw(pad.clone()),
                    Span::styled(w, theme.dim2()),
                    Span::raw(" ".repeat(width.saturating_sub(used))),
                ])
                .style(row_style),
                row: Some(idx),
            });
        }
    }
    out
}

/// A text field's rows: `label`, then the words behind `❯`, at most five
/// rows, the cursor's row kept in. Returns the lines and where the cursor
/// stands among them (row, cell).
fn field_lines(
    app: &App,
    label: &str,
    buf: &crate::text::EditBuffer,
    width: usize,
) -> (Vec<Drawn>, (usize, u16)) {
    let theme = &app.theme;
    let mark = if theme.glyph_tier() == crate::glyphs::Tier::Ascii { '>' } else { '❯' };
    let mut out = vec![Drawn {
        line: Line::from(Span::styled(
            format!(" {label}"),
            theme.dim1().add_modifier(Modifier::BOLD),
        )),
        row: None,
    }];
    let (rows, cx, cy) = crate::text::edit_rows(buf, width.saturating_sub(4).max(1), 5);
    for (i, r) in rows.into_iter().enumerate() {
        out.push(Drawn {
            line: Line::from(vec![
                Span::styled(if i == 0 { format!(" {mark} ") } else { "   ".into() }, theme.dim2()),
                Span::styled(r, theme.base()),
            ]),
            row: None,
        });
    }
    (out, (1 + cy, 3 + cx))
}

/// The sheet's title: `!` in the needs-you colour, the rest `dim1` bold.
fn title(app: &App, words: String) -> Vec<Span<'static>> {
    let theme = &app.theme;
    let mut spans =
        vec![Span::styled("! ".to_string(), theme.attn_text().add_modifier(Modifier::BOLD))];
    spans.extend(super::super::dialog::title(&theme.rest, words));
    spans
}

/// The ask's place among NEEDS YOU's rows, `1 of 2`.
fn place(app: &App, h: &OpenHand) -> String {
    let Some(t) = app.ticket_page() else { return String::new() };
    let hands = app.visit_hands(t);
    match hands.iter().position(|v| v.id == h.id) {
        Some(i) => format!("{} of {}", i + 1, hands.len()),
        None => String::new(),
    }
}

/// The ask's reason, link and forge target, as the sheet carries them.
fn reason_lines(app: &App, s: &Sheet, h: &OpenHand, width: usize) -> Vec<Drawn> {
    let theme = &app.theme;
    let Some(spec) = &h.ask else { return Vec::new() };
    let mut out = Vec::new();
    if !spec.why.trim().is_empty() {
        out.extend(words_lines(&spec.why, width, theme.dim1(), " "));
    }
    for (i, url) in crate::app::App::sheet_links(h).iter().enumerate() {
        let picked = s.link == Some(i);
        let mut style = theme.dim1().add_modifier(Modifier::UNDERLINED);
        if picked {
            style = theme.selected_row().fg(theme.sel.base).add_modifier(Modifier::BOLD);
        }
        for w in crate::peek::wrap(url, width.saturating_sub(2).max(1), usize::MAX) {
            out.push(Drawn {
                line: Line::from(vec![Span::raw(" "), Span::styled(w, style)]),
                row: None,
            });
        }
    }
    if let Some(f) = &spec.forge_target {
        let mut words =
            format!("{} ∙ {} ∙ #{} ∙ head {}", f.action, f.project, f.number, f.head_oid);
        if let Some(run) = f.run {
            words.push_str(&format!(" ∙ run {run}"));
        }
        if let Some(env) = &f.environment {
            words.push_str(&format!(" ∙ {env}"));
        }
        out.extend(words_lines(&words, width, theme.dim2(), " "));
    }
    out
}

/// The sheet's title, body and rows for its step. Returns the lines, the
/// line the text cursor stands on (row, cell) if a field is open, and the
/// line of the cursor's row.
fn sheet_body(
    app: &App,
    s: &Sheet,
    h: &OpenHand,
    width: usize,
    with_question: bool,
) -> (Vec<Span<'static>>, Vec<Drawn>, Option<(usize, u16)>, usize) {
    let theme = &app.theme;
    let who = app.asker_word(h);
    let rows = app.sheet_rows(s, h);
    let mut lines: Vec<Drawn> = Vec::new();
    let mut caret = None;
    let kind = h.ask.as_ref().map_or("", |a| a.kind.as_str());
    let at = place(app, h);
    let question = mesimon_core::text::scrub_cells(&h.reason, true);
    let push_rows = |lines: &mut Vec<Drawn>, gap_before: &[usize]| {
        for (i, r) in rows.iter().enumerate() {
            if gap_before.contains(&i) {
                lines.push(blank());
            }
            lines.extend(row_lines(
                app,
                r,
                i,
                s.link.is_none() && i == s.cursor.min(rows.len().saturating_sub(1)),
                width,
            ));
        }
    };
    let title_words;
    if h.ask.is_none() {
        title_words = title(app, format!("{who} raised a hand ∙ {at}"));
        lines.extend(words_lines(&format!("{who} gave no choices."), width, theme.dim1(), " "));
        lines.push(blank());
        push_rows(&mut lines, &[]);
    } else if s.revision != h.revision {
        title_words = title(app, format!("ANSWER {who} ∙ {kind} ∙ changed"));
        lines.extend(words_lines(
            &format!("{who} changed this ask since you opened it."),
            width,
            theme.dim1(),
            " ",
        ));
        if !s.note.is_empty() || !s.clarify.as_str().is_empty() {
            lines.extend(words_lines(
                "Your words are kept for the new one.",
                width,
                theme.dim2(),
                " ",
            ));
        }
        lines.push(blank());
        push_rows(&mut lines, &[]);
    } else if matches!(h.status.as_str(), "delivery_unknown" | "asker_unavailable" | "stale") {
        let (name, say) = match h.status.as_str() {
            "delivery_unknown" => (
                "DELIVERY UNKNOWN",
                format!("Your answer may not have reached {who}. The words as sent:"),
            ),
            "asker_unavailable" => (
                "UNDELIVERED",
                format!("The conversation that asked is gone. Your words are kept:"),
            ),
            _ => (
                "HELD",
                "The target changed or could not be verified. Your words are kept:".to_string(),
            ),
        };
        title_words = title(app, format!("{name} ∙ {who} ∙ {at}"));
        lines.extend(words_lines(&say, width, theme.dim1(), " "));
        for r in h
            .responses
            .iter()
            .filter(|r| Some(r.operation) == h.responses.last().map(|l| l.operation))
        {
            lines.extend(words_lines(&r.text, width, theme.base(), " ▎ "));
            if let Some(n) = &r.note {
                lines.extend(words_lines(&format!("Note: {n}"), width, theme.dim1(), "   "));
            }
        }
        lines.push(blank());
        push_rows(&mut lines, &[]);
    } else {
        match s.step {
            Step::Choose => {
                title_words = title(app, format!("ANSWER {who} ∙ {kind} ∙ {at}"));
                if with_question {
                    lines.extend(words_lines(
                        &question,
                        width,
                        theme.base().add_modifier(Modifier::BOLD),
                        " ",
                    ));
                }
                lines.extend(reason_lines(app, s, h, width));
                if !lines.is_empty() {
                    lines.push(blank());
                }
                let clarify = rows.iter().position(|r| r.act == Act::Clarify);
                push_rows(&mut lines, &clarify.into_iter().filter(|i| *i > 0).collect::<Vec<_>>());
            }
            Step::Write => {
                title_words = title(app, format!("ANSWER {who} ∙ {kind} ∙ {at}"));
                if with_question {
                    lines.extend(words_lines(
                        &question,
                        width,
                        theme.base().add_modifier(Modifier::BOLD),
                        " ",
                    ));
                }
                lines.extend(reason_lines(app, s, h, width));
                if h.status == "unsafe_input" {
                    lines.extend(words_lines(
                        "Held: these words would run a command in the agent’s pane. Edit them.",
                        width,
                        theme.dim1(),
                        " ",
                    ));
                }
                if !lines.is_empty() {
                    lines.push(blank());
                }
                let (field, (cy, cx)) = field_lines(app, "Your answer", &s.field, width);
                caret = Some((lines.len() + cy, cx));
                lines.extend(field);
            }
            Step::Clarify(_) => {
                title_words = title(app, format!("CLARIFY ∙ ask {who} about this"));
                lines.extend(words_lines(&question, width, theme.dim1(), " "));
                lines.push(blank());
                let (field, (cy, cx)) = field_lines(app, "Your question", &s.clarify, width);
                caret = Some((lines.len() + cy, cx));
                lines.extend(field);
                lines.push(blank());
                lines.extend(words_lines(
                    &format!(
                        "{who} gets your question with this ask quoted, and is asked to update the ask or withdraw it. The ask stays open meanwhile."
                    ),
                    width,
                    theme.dim2(),
                    " ",
                ));
            }
            Step::Confirm => {
                let last = rows.first().is_some_and(|r| {
                    r.label.starts_with("Send both") || r.label.starts_with("Send all")
                });
                let state = if s.note_edit.is_some() {
                    "writing a note".to_string()
                } else if s.kept {
                    "kept, not sent".to_string()
                } else if last {
                    format!("not sent yet ∙ {at}")
                } else {
                    "not sent yet".to_string()
                };
                title_words = title(app, format!("YOUR ANSWER TO {who} ∙ {state}"));
                lines.extend(words_lines(&question, width, theme.dim1(), " "));
                let words = crate::app::App::sheet_answer_words(s, h);
                for w in words.split('\n') {
                    for r in crate::peek::wrap(
                        &mesimon_core::text::scrub_cells(w, true),
                        width.saturating_sub(4).max(1),
                        usize::MAX,
                    ) {
                        lines.push(Drawn {
                            line: Line::from(vec![
                                Span::raw(" "),
                                Span::styled(format!("{} ", bar_char(theme)), bar_style(theme)),
                                Span::styled(r, theme.base().add_modifier(Modifier::BOLD)),
                            ]),
                            row: None,
                        });
                    }
                }
                if last {
                    let kept: Vec<String> = app
                        .answers
                        .kept
                        .iter()
                        .filter(|k| {
                            Some(k.ticket) == app.ticket_page()
                                && k.by == h.by
                                && k.conversation == h.conversation
                                && k.answer.id != h.id
                        })
                        .map(|k| match &k.answer.note {
                            Some(n) => format!("{} ∙ Note: “{n}”", k.answer.text),
                            None => k.answer.text.clone(),
                        })
                        .collect();
                    lines.push(blank());
                    for k in kept {
                        lines.extend(words_lines(
                            &format!("Kept for {who}: {k}"),
                            width,
                            theme.dim1(),
                            " ",
                        ));
                    }
                }
                lines.push(blank());
                // The rows, the note row a field while it is written.
                for (i, r) in rows.iter().enumerate() {
                    if r.act == Act::Note {
                        if let Some(buf) = &s.note_edit {
                            let mark = if theme.glyph_tier() == crate::glyphs::Tier::Ascii {
                                '>'
                            } else {
                                '❯'
                            };
                            let lead = format!(" {mark} Note: ");
                            let (shown, x) = crate::text::edit_window(
                                buf.as_str(),
                                buf.width_before_cursor(),
                                width.saturating_sub(lead.width() + 1).max(1),
                            );
                            caret = Some((lines.len(), lead.width() as u16 + x));
                            let used = lead.width() + shown.width();
                            lines.push(Drawn {
                                line: Line::from(vec![
                                    Span::styled(
                                        lead,
                                        Style::default()
                                            .fg(theme.sel.base)
                                            .add_modifier(Modifier::BOLD),
                                    ),
                                    Span::styled(shown, theme.base()),
                                    Span::raw(" ".repeat(width.saturating_sub(used))),
                                ])
                                .style(theme.selected_row()),
                                row: Some(i),
                            });
                            continue;
                        }
                    }
                    let selected = s.note_edit.is_none()
                        && s.link.is_none()
                        && i == s.cursor.min(rows.len().saturating_sub(1));
                    lines.extend(row_lines(app, r, i, selected, width));
                }
            }
        }
    }
    if !app.answers.error.is_empty() {
        lines.push(blank());
        lines.extend(words_lines(&app.answers.error, width, theme.err_text(), " "));
    }
    // The line kept in view: a picked link's, else the cursor's row's.
    let picked = s.link.and_then(|i| crate::app::App::sheet_links(h).get(i).cloned());
    let link_line = picked.and_then(|url| {
        let head: String = url.chars().take(24).collect();
        lines.iter().position(|d| {
            d.line.spans.iter().map(|sp| sp.content.as_ref()).collect::<String>().contains(&head)
        })
    });
    let cursor_line = link_line
        .or_else(|| lines.iter().position(|d| d.row == Some(s.cursor)))
        .or(caret.map(|(y, _)| y))
        .unwrap_or(0);
    (title_words, lines, caret, cursor_line)
}

/// Where the sheet stands (State 2's placer): on a two-zone page inside
/// the conversation zone, at most `dialog::MAX_W` wide, hung one row under
/// the ask's lit rows from its bar, or clamped upward inside the zone; on
/// the narrow page under NEEDS YOU, centred. The footer and the row above
/// it stay the page's. Returns the area and whether it hangs from the ask.
fn placed(
    app: &App,
    screen: Rect,
    zone: Rect,
    lit: Option<(u16, std::ops::Range<u16>)>,
    rows: u16,
    two_zone: bool,
) -> (Rect, bool) {
    let limit = screen.bottom().saturating_sub(2);
    let want_h = rows + 2;
    if two_zone {
        // Its left edge one cell before the bar, so the notch in its top
        // edge stands under the bar it hangs from.
        let x = lit.as_ref().map_or(zone.x, |(x, _)| x.saturating_sub(1)).max(screen.x);
        let mut w = (super::super::dialog::MAX_W + 2).min(zone.right().saturating_sub(x));
        let x = if w < 40 {
            w = (super::super::dialog::MAX_W + 2).min(zone.width);
            zone.x
        } else {
            x
        };
        let top = zone.y;
        let below = lit.as_ref().map_or(top, |(_, r)| r.end);
        if below + want_h <= limit {
            return (Rect { x, y: below, width: w, height: want_h }, lit.is_some());
        }
        let h = want_h.min(limit.saturating_sub(top));
        let y = limit.saturating_sub(h).max(top);
        return (Rect { x, y, width: w, height: h.max(3) }, false);
    }
    let w = (super::super::dialog::MAX_W + 2).min(screen.width.saturating_sub(2));
    let x = screen.x + screen.width.saturating_sub(w) / 2;
    let top = app.needs_you_bottom.get().map_or(zone.y, |y| y + 1).min(limit.saturating_sub(3));
    let h = want_h.min(limit.saturating_sub(top)).max(3);
    (Rect { x, y: top, width: w, height: h }, false)
}

fn draw_sheet(
    f: &mut Frame,
    app: &App,
    zone: Rect,
    lit: Option<(u16, std::ops::Range<u16>)>,
    two_zone: bool,
) {
    let Some((s, h)) = app.sheet_hand() else { return };
    let theme = &app.theme;
    let screen = f.area();
    let inner_w = usize::from(super::super::dialog::MAX_W)
        .min(usize::from(if two_zone { zone.width } else { screen.width }).saturating_sub(4));
    let (title_words, lines, caret, cursor_line) = sheet_body(app, s, h, inner_w, !two_zone);
    let (area, hung) = placed(app, screen, zone, lit.clone(), lines.len() as u16, two_zone);
    let scope = if s.link.is_some() {
        mesimon_core::keymap::Scope::Link
    } else {
        app.sheet_scope().unwrap_or(mesimon_core::keymap::Scope::Answer)
    };
    let inner_w = usize::from(area.width.saturating_sub(2));
    let tail = super::super::dialog::keys(app, scope, &theme.rest, inner_w.saturating_sub(4));
    let inner = super::super::dialog::frame(
        f,
        app,
        area,
        None,
        &theme.rest,
        super::super::dialog::Edges { title: title_words, tail },
    );
    if hung && theme.glyph_tier() == crate::glyphs::Tier::Unicode {
        if let Some((x, _)) = lit {
            let g = crate::glyphs::frame_set(theme.glyph_tier());
            let nx = x.clamp(area.x + 1, area.right().saturating_sub(2));
            let cell = &mut f.buffer_mut()[(nx, area.y)];
            if cell.symbol().chars().eq([g.h]) {
                cell.set_char(g.up);
            }
        }
    }
    // A list taller than its room scrolls, the cursor's line kept in.
    let room = usize::from(inner.height);
    let first = if lines.len() <= room {
        0
    } else {
        let end = lines
            .iter()
            .rposition(|d| d.row.is_some_and(|r| Some(r) == lines[cursor_line].row))
            .unwrap_or(cursor_line);
        (end + 1).saturating_sub(room).min(lines.len() - room)
    };
    let mut hits = app.hits.borrow_mut();
    let mut shown = Vec::new();
    for (i, d) in lines.iter().enumerate().skip(first).take(room) {
        if let Some(r) = d.row {
            let y = inner.y + (i - first) as u16;
            hits.record(Rect { y, height: 1, ..inner }, crate::mouse::Target::Answer(r));
        }
        shown.push(d.line.clone());
    }
    drop(hits);
    f.render_widget(Paragraph::new(shown), inner);
    if let Some((y, x)) = caret {
        if y >= first && y < first + room {
            let at = (inner.x + x.min(inner.width.saturating_sub(1)), inner.y + (y - first) as u16);
            f.set_cursor_position(at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Flavor, Profile, Theme};

    /// The lit rows are the gutter's bar alone: a bold bar glyph a line of
    /// words begins with, or one in another ink, is never taken for it.
    #[test]
    fn the_lit_rows_are_the_gutters_needs_you_bar_alone() {
        for profile in [Profile::TrueColor, Profile::Mono] {
            let app = App::for_test(Default::default(), Theme::new(Flavor::Graphite, profile));
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 10)).unwrap();
            let area = Rect { x: 1, y: 1, width: 30, height: 8 };
            let mut found = None;
            terminal
                .draw(|f| {
                    let theme = &app.theme;
                    let glyph = bar_char(theme).to_string();
                    let buf = f.buffer_mut();
                    // A content line two cells in, bold in the needs-you ink.
                    buf[(area.x + 2, 2)].set_symbol(&glyph).set_style(bar_style(theme));
                    // One in the gutter, bold, another ink (a tag's stripe).
                    if theme.has_colour() {
                        buf[(area.x, 3)]
                            .set_symbol(&glyph)
                            .set_style(theme.base().add_modifier(Modifier::BOLD));
                    }
                    for y in 5..7 {
                        buf[(area.x, y)].set_symbol(&glyph).set_style(bar_style(theme));
                    }
                    found = lit_rows(f, &app, area);
                })
                .unwrap();
            assert_eq!(found, Some((area.x, 5..7)), "{profile:?}");
        }
    }
}
