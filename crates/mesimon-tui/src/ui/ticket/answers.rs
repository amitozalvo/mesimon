//! The lit hand and its answer, unfolded in place (T-1607, T-1633). A
//! selected hand wears a bar down its rows, in the needs-you colour while
//! it waits on the person and faded once it does not, and a bold head that
//! names what Enter finds; everything else in PREVIEW recedes. Enter grows
//! the same bar downward: the ask's choices or its field, then a foot row
//! holding the note and the question back. One structure, one head: no
//! frame, no second title. Nothing unsent enters a document: the open
//! hand's rows are spliced in at draw time (`splice`), never laid out into
//! the conversation's cache.
use super::*;
use crate::app::hand_answers::{Act, Drawn, DrawnLine, Row, Sheet, Spliced, Step};
use crate::app::hand_open::{CopyRow, Folding, ScreenRow};
use crate::doc_rows::DocRows;
use mesimon_core::person_hand::{HandStatus, OpenHand};
use unicode_width::UnicodeWidthStr;

#[path = "change.rs"]
mod change;

/// The bar's glyph: a quarter block, the description bar's stroke, and `|`
/// on the profiles that draw no block.
pub(crate) fn bar_char(theme: &crate::theme::Theme) -> char {
    if matches!(theme.profile, crate::theme::Profile::Mono | crate::theme::Profile::Ansi8) {
        '|'
    } else {
        '▎'
    }
}

/// The bar's ink: the needs-you colour while the hand waits on the person,
/// faded once it does not (T-1633): the one saturated colour is never on a
/// hand that needs no one.
fn bar_style(theme: &crate::theme::Theme, needs: bool) -> Style {
    attn_ink(theme, needs).add_modifier(Modifier::BOLD)
}

/// The needs-you ink, faded once the hand needs no one.
fn attn_ink(theme: &crate::theme::Theme, needs: bool) -> Style {
    if needs {
        theme.attn_text()
    } else {
        theme.attn_faded()
    }
}

/// The cursor's mark and the cell after it.
fn cursor_mark(theme: &crate::theme::Theme) -> &'static str {
    if theme.glyph_tier() == crate::glyphs::Tier::Ascii {
        "> "
    } else {
        "❯ "
    }
}

/// A row's words, in the pick's ink while the cursor is on it.
fn label_style(theme: &crate::theme::Theme, selected: bool) -> Style {
    if selected {
        Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD)
    } else {
        theme.base()
    }
}

/// The bar span that takes a lit row's gutter.
pub(super) fn bar(theme: &crate::theme::Theme, needs: bool) -> Span<'static> {
    Span::styled(format!("{} ", bar_char(theme)), bar_style(theme, needs))
}

/// Whether `h` waits on the person now, as its ink says.
fn needs(app: &App, h: &OpenHand) -> bool {
    app.hand_needs_you(h)
        && !app.sheet_hand().is_some_and(|(s, o)| o.id == h.id && s.closed.is_some())
}

/// The arrow a row leads by or a change reads through: `→`, `->` in ASCII.
fn arrow(theme: &crate::theme::Theme) -> &'static str {
    if theme.glyph_tier() == crate::glyphs::Tier::Ascii {
        "->"
    } else {
        "→"
    }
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
    let arrow = arrow(theme);
    let style = if picked {
        theme.selected_row().fg(theme.sel.base).add_modifier(Modifier::BOLD)
    } else {
        theme.dim1().add_modifier(Modifier::UNDERLINED)
    };
    let words = Span::styled(format!("{arrow} {LATEST_WORDS}"), style);
    super::hand_words::chrome(Line::from(vec![Span::raw(GUTTER), words]))
}

/// Whether the open hand is `id`'s: its rows unfold under its head.
pub(super) fn folded(app: &App, id: &str) -> bool {
    app.sheet_hand().is_some_and(|(s, _)| s.id == id)
}

/// Whether hand `id`'s own answer rows give way to its open sheet: an
/// answered hand opened to read keeps them in view (T-1884).
pub(super) fn hides_answer(app: &App, id: &str) -> bool {
    app.sheet_hand().is_some_and(|(s, _)| s.id == id && !s.read)
}

/// The line a folded setup proposal closes its words with (T-1573 S3):
/// that nothing changes before the person's Apply (N1), or, where its body
/// is another computer's, where to apply it (N9).
pub(super) fn change_trailer(app: &App, id: &str) -> Option<&'static str> {
    let h = app.open_hand(id)?;
    if !crate::app::proposals::live(h) || folded(app, id) {
        return None;
    }
    Some(if app.proposal_elsewhere(id) {
        "Proposed on another computer ∙ answer it there."
    } else {
        "Nothing changes until you approve it."
    })
}

/// What a folded lit hand's head says Enter finds, and the key at its right.
fn head_words(app: &App, h: &OpenHand) -> (String, &'static str) {
    if mesimon_core::person_hand::is_change(h) {
        return change_words(app, h);
    }
    let who = app.asker_word(h);
    let Some(spec) = &h.ask else {
        return match &h.status {
            HandStatus::Unset | HandStatus::Open => (String::new(), "enter answer"),
            other => status_words(other, who),
        };
    };
    match &h.status {
        HandStatus::Open => (
            match spec.kind.as_str() {
                "decision" => format!("{} choices", spec.options.len()),
                "question" => "your written answer".into(),
                "step" => "a step for you".into(),
                _ => "a notice".into(),
            },
            "enter answer",
        ),
        other => status_words(other, who),
    }
}

/// A setup proposal's folded head (T-1573 S3, N1, N8, N9): how many changes
/// to review, what the person did with it, or where it can be applied.
pub(crate) fn change_words(app: &App, h: &OpenHand) -> (String, &'static str) {
    if let Some(done) = crate::app::proposals::answered(h) {
        // N8: the settings Approve wrote can be undone from here (T-1573
        // S5); a merge the board made since cannot (T-1836).
        let undo = match app.proposal_undo() {
            Some((_, id)) if id == h.id => {
                if app.undo_armed.as_ref().is_some_and(|(_, a)| *a == h.id) {
                    "u again undoes"
                } else {
                    "u undo settings"
                }
            }
            _ => "",
        };
        let done = if matches!(h.status, HandStatus::AskerUnavailable | HandStatus::Stale) {
            format!("{done} ∙ undelivered")
        } else {
            done
        };
        return (done, undo);
    }
    if app.proposal_elsewhere(&h.id) {
        return ("a setup proposal on another computer".into(), "");
    }
    if h.status != HandStatus::Open {
        return status_words(&h.status, app.asker_word(h));
    }
    let n =
        app.ticket_page().and_then(|t| app.proposal_body(t, &h.id)).map(|(p, _)| p.changes.len());
    match n {
        Some(n) => (
            format!("{} to this board's setup", crate::app::proposals::changes_word(n)),
            "enter review",
        ),
        None => ("a setup proposal".into(), "enter review"),
    }
}

fn status_words(status: &HandStatus, who: &str) -> (String, &'static str) {
    match status {
        HandStatus::UnsafeInput => ("held: edit your answer".into(), "enter answer"),
        HandStatus::Queued | HandStatus::Sending => (format!("sending to {who}"), ""),
        HandStatus::Waiting => (format!("waiting for {who}"), ""),
        // The daemon closes an answered ask (T-1661); one a linked computer's
        // older build left open has still had its answer.
        HandStatus::Delivered => ("answered".into(), ""),
        HandStatus::DeliveryUnknown => ("delivery unknown".into(), "enter review"),
        HandStatus::AskerUnavailable => ("undelivered".into(), "enter review"),
        HandStatus::Stale => ("target changed".into(), "enter review"),
        HandStatus::Unset
        | HandStatus::Open
        | HandStatus::NotSent
        | HandStatus::Withdrawn
        | HandStatus::Cancelled
        | HandStatus::Acknowledged
        | HandStatus::Other(_) => (String::new(), ""),
    }
}

/// An open hand's head word, where it is not plainly open (T-1633).
fn open_words(s: &Sheet, h: &OpenHand) -> String {
    if let Some(closed) = &s.closed {
        return closed.clone();
    }
    if s.revision != h.revision {
        return "changed".into();
    }
    match &h.status {
        status @ (HandStatus::UnsafeInput
        | HandStatus::DeliveryUnknown
        | HandStatus::AskerUnavailable
        | HandStatus::Stale) => status_words(status, "").0,
        _ => String::new(),
    }
}

/// The lit hand's head: the bar, `! <agent> raised a hand`, its time, all
/// bold in the bar's ink but the time. Folded, it names what Enter finds,
/// with the key at its right in `dim1`; open, only a state that is not
/// plainly open, with `i of N` at its right (T-1633). `width` is the row's
/// cells.
pub(super) fn lit_head(app: &App, h: &OpenHand, width: usize) -> Line<'static> {
    let theme = &app.theme;
    let now = mesimon_core::clock::now_ms();
    let lit = needs(app, h);
    let ink = bar_style(theme, lit);
    let time = super::super::transcript::when(Some(h.at_ms), now);
    let open = app.sheet_hand().filter(|(s, _)| s.id == h.id);
    // An answered ask lit this visit keeps its closed head (T-1661), and
    // so does one opened to read (T-1884).
    // A hand opened to read says how it closed, whoever closed it (T-1931).
    let read = open.filter(|(s, _)| s.read).map(|(s, _)| s.ticket);
    let record = read
        .and_then(|t| app.board.ticket(t))
        .and_then(|t| t.closed_hands.iter().rev().find(|c| c.hand.id == h.id));
    let read = read.is_some();
    let answered = record
        .or_else(|| app.lit_answered().filter(|c| (open.is_none() || read) && c.hand.id == h.id));
    // While it opens or folds (T-1884), the closed head's tail fades out
    // or back in with it, as the approved motion has it.
    let moving = app.hand_open_fraction(&h.id).filter(|f| *f < 1.0);
    let (what, right) = match (open, answered) {
        (Some(_), Some(c)) if read => {
            let who = app.asker_word(h);
            (crate::transcript::closed_clause(c, who), String::new())
        }
        (Some((s, o)), _) if moving.is_some() && open_words(s, o).is_empty() => {
            let (what, key) = head_words(app, h);
            (what, key.to_string())
        }
        (Some((s, o)), _) => {
            let at = app.hand_place(o).map(|(i, n)| format!("{i} of {n}")).unwrap_or_default();
            (open_words(s, o), at)
        }
        (None, Some(c)) => {
            let who = app.asker_word(h);
            let clause = crate::transcript::closed_clause(c, who);
            (clause, String::new())
        }
        (None, None) => {
            let (what, key) = head_words(app, h);
            (what, key.to_string())
        }
    };
    let mark = if answered.is_some() || open.is_some_and(|(s, _)| s.closed.is_some()) {
        crate::glyphs::lowered_mark(theme.glyph_tier()).to_string()
    } else {
        "!".to_string()
    };
    let mut spans = vec![
        bar(theme, lit),
        Span::styled(format!("{mark} {} raised a hand", app.asker_word(h)), ink),
        Span::styled(format!("  {time}"), theme.dim2()),
    ];
    let fade = |st: Style| -> Option<Style> {
        let Some(f) = moving else { return Some(st) };
        match (st.fg, theme.bg) {
            (Some(fg @ Color::Rgb(..)), Some(bg @ Color::Rgb(..))) => {
                Some(st.fg(crate::theme::mix(fg, bg, 1.0 - f)))
            }
            _ => (f <= 0.5).then_some(st),
        }
    };
    let style = if open.is_some() && moving.is_none() { theme.dim2() } else { theme.dim1() };
    // The key that dismisses it, at the head's right after its step
    // (T-1962), while no sheet is open over it.
    let x = open.is_none()
        && answered.is_none()
        && app.ticket_page().is_some_and(|t| app.x_dismisses(t, h));
    let mut tail: Vec<Span<'static>> = Vec::new();
    if let Some(st) = fade(style).filter(|_| !right.is_empty()) {
        tail.push(Span::styled(right, st));
    }
    if x {
        if !tail.is_empty() {
            tail.push(Span::styled(" ∙ ", theme.dim2()));
        }
        tail.extend(super::dismiss_key(theme));
    }
    let base = super::super::spans_width(&spans);
    let words = |w: &str| if w.is_empty() { 0 } else { 3 + w.width() };
    // Too narrow for both: the key alone. The key's room is kept before the
    // step's words are fitted, so a head that offers `X` always shows it.
    let mut need = super::super::spans_width(&tail);
    if x && base + words(&what) + need + 2 > width && tail.len() > 2 {
        tail.drain(..tail.len() - 2);
        need = super::super::spans_width(&tail);
    }
    let mut what = what;
    if x && base + words(&what) + need + 2 > width {
        let room = width.saturating_sub(base + need + 2 + 3);
        what = if room >= 2 { crate::text::truncate(&what, room) } else { String::new() };
    }
    if let Some(st) = fade(ink).filter(|_| !what.is_empty()) {
        spans.push(Span::styled(format!(" ∙ {what}"), st));
    }
    let used = super::super::spans_width(&spans);
    if !tail.is_empty() && used + need + 2 <= width {
        spans.push(Span::raw(" ".repeat(width - used - need)));
        spans.extend(tail);
    }
    Line::from(spans)
}

/// A lit hand's word rows: the bar where the gutter was.
pub(super) fn lit_body(app: &App, h: &OpenHand, rows: &mut [Line<'static>]) {
    let lit = needs(app, h);
    for row in rows {
        match row.spans.first_mut() {
            Some(first) if first.content == GUTTER => *first = bar(&app.theme, lit),
            _ => row.spans.insert(0, bar(&app.theme, lit)),
        }
    }
}

/// The elbow occupies the two ask-gutter cells and the old arrow cell.
pub(super) fn connector(
    app: &App,
    h: &OpenHand,
    ask: &mut [Line<'static>],
    lit: bool,
) -> [Span<'static>; 3] {
    let theme = &app.theme;
    let ascii = theme.glyph_tier() == crate::glyphs::Tier::Ascii;
    let glyphs = if ascii { ["+", "-", "> "] } else { ["╰", "─", "▸ "] };
    let quiet = theme.dim2();
    let styles = if lit {
        let bar = bar_style(theme, needs(app, h));
        let middle = crate::theme::mix(bar.fg.unwrap_or(theme.rest.base), theme.rest.base, 0.5);
        [bar, Style::default().fg(middle), theme.base()]
    } else {
        let stem = Span::styled(if ascii { "| " } else { "│ " }, quiet);
        for row in ask {
            if let Some(gutter) = row.spans.first_mut().filter(|g| g.content == GUTTER) {
                *gutter = stem.clone();
            }
        }
        [quiet; 3]
    };
    std::array::from_fn(|i| Span::styled(glyphs[i], styles[i]))
}

/// What a page row's lit hand stamp depends on: its open hand, its state.
pub(super) fn lit_stamp(app: &App, id: Option<&str>) -> u64 {
    let Some(id) = id else { return 0 };
    let h = app.open_hand(id);
    let open = app
        .sheet_hand()
        .filter(|(s, _)| s.id == id)
        .map(|(s, o)| (s.closed.clone(), s.revision, app.hand_place(o), o.status.clone()));
    // A proposal's head says what was read of it, and where (T-1573 S3).
    let change = h.filter(|h| mesimon_core::person_hand::is_change(h)).map(|h| {
        let n = app
            .ticket_page()
            .and_then(|t| app.proposal_body(t, &h.id))
            .map(|(p, _)| p.changes.len());
        (n, app.proposal_elsewhere(&h.id), h.responses.len(), app.undo_armed.clone())
    });
    crate::text::hash64((open, h.map(|h| (h.status.as_str(), h.revision, h.ask.is_some())), change))
}

/// The lit rows on screen inside `area`: the rows whose gutter holds the
/// bar, and the bar's column.
fn lit_rows(f: &mut Frame, app: &App, area: Rect) -> Option<(u16, std::ops::Range<u16>)> {
    let buf = f.buffer_mut();
    let theme = &app.theme;
    let glyph = bar_char(theme).to_string();
    // The bar stands in the gutter's first cell, in the needs-you ink or its
    // faded twin where the profile has colour: a bold `|` or `▎` a line of
    // words begins with is never it.
    let faded = theme.attn_faded().fg;
    let inked = |c: &ratatui::buffer::Cell| {
        theme.profile == crate::theme::Profile::Mono || c.fg == theme.attn || Some(c.fg) == faded
    };
    let is_lit = |y: u16| {
        let c = &buf[(area.x, y)];
        c.symbol() == glyph && c.modifier.contains(Modifier::BOLD) && inked(c)
    };
    let from = (area.y..area.bottom()).find(|&y| is_lit(y))?;
    let mut end = from + 1;
    // The open hand's detail rows carry no bar (T-1884): the run goes on
    // past them, to the answer rows under them or the detail's end.
    let gap = app
        .answers
        .drawn
        .borrow()
        .as_ref()
        .map_or(0, |d| d.lines.iter().filter(|l| l.bare).count() as u16);
    let mut bridged = gap == 0;
    loop {
        if end < area.bottom() && is_lit(end) {
            end += 1;
            continue;
        }
        if !bridged {
            bridged = true;
            let reach = (end + gap + 1).min(area.bottom());
            end = match (end..reach).find(|&y| is_lit(y)) {
                Some(next) => next + 1,
                None => (end + gap).min(area.bottom()),
            };
            continue;
        }
        break;
    }
    Some((area.x, from..end))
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

/// Recede the preview outside the selected hand and its answer.
fn recede(
    f: &mut Frame,
    app: &App,
    area: Rect,
    keep: std::ops::Range<u16>,
    surface: Option<&super::ScreenGround>,
) {
    let theme = &app.theme;
    let buf = f.buffer_mut();
    let pills = app.full_page.pills.get();
    let on_pill =
        |x, y| pills.iter().flatten().any(|r| r.contains(ratatui::layout::Position { x, y }));
    for y in area.y..area.bottom() {
        if keep.contains(&y) {
            continue;
        }
        for x in (area.x..area.right()).filter(|&x| !on_pill(x, y)) {
            let cell = &mut buf[(x, y)];
            cell.fg = theme.recede(cell.fg);
            if cell.bg != ratatui::style::Color::Reset && Some(cell.bg) != theme.bg {
                cell.bg = theme.recede_ground(cell.bg);
            }
        }
        if let Some((surface, rect)) = surface.zip(app.live_rect.get()) {
            surface.recede_edge(buf, theme, y, rect.bottom());
        }
    }
}

/// The words of a lit hand's answer rows, as `answer_end` reads them off
/// the screen.
pub(super) fn tail_words(rows: &[Line<'static>]) -> std::rc::Rc<Vec<String>> {
    let words = |l: &Line<'static>| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>();
    std::rc::Rc::new(rows.iter().map(|l| words(l).trim_end().to_string()).collect())
}

/// Where the lit hand's own answer rows end on screen (T-1660): the
/// person's answer is drawn under the bar, outside it, and reads with the
/// hand, not with the page that recedes. Only the rows the document drew
/// under the run: each row on from `end` is kept while it reads as the
/// answer's next row (its connector and label, then its words), so a
/// window cut inside the answer keeps nothing of what is drawn under it,
/// the pane's rows or the working row.
fn answer_end(f: &mut Frame, app: &App, area: Rect, x: u16, end: u16) -> u16 {
    let tail = std::rc::Rc::clone(&app.answers.tail.borrow());
    let buf = f.buffer_mut();
    let mut kept = end;
    for (y, want) in (end..area.bottom()).zip(tail.iter()) {
        let got: String = (x..area.right()).map(|x| buf[(x, y)].symbol()).collect();
        if got.trim_end() != want {
            break;
        }
        kept = y + 1;
    }
    kept
}

/// The lit hand's page, after everything else is drawn: the rest of
/// PREVIEW recedes, and an open hand's rows take the pointer and its field
/// the terminal's cursor.
pub(super) fn overlay(
    f: &mut Frame,
    app: &App,
    preview: Option<Rect>,
    surface: Option<&super::ScreenGround>,
) {
    let Some(preview) = preview else { return };
    // The open sheet's hand is drawn, and takes keys (T-1884), only where
    // rows of its own run overlap the window this frame drew, in motion
    // as at rest. Not drawn means none of it is.
    let sheet = app.answers.sheet.as_ref().map(|s| s.id.clone());
    let mine = sheet.is_some() && *app.answers.spliced_id.borrow() == sheet;
    if let Some(sp) = app.answers.spliced.get().filter(|_| mine) {
        let run = sp.head..sp.head + sp.run;
        if app.preview.drawn_rows(sp.key).is_some_and(|w| w.start < run.end && run.start < w.end) {
            app.answers.shown.set(true);
        }
    }
    // A muted conversation (T-1611) is a picture: none of its rows is the
    // pointer's.
    if !app.preview_muted.get() {
        latest_hits(f, app, preview);
    }
    let lit = lit_rows(f, app, preview);
    // Where the whole screen's motion lifts the hand from (T-1931).
    app.answers.open.lit_at.set(lit.as_ref().map(|(_, rows)| rows.start));
    if app.lit_hand().is_some() || app.sheet_hand().is_some() {
        if let Some((x, rows)) = lit.clone() {
            let keep = rows.start..answer_end(f, app, preview, x, rows.end);
            let left = preview.x.saturating_sub(1);
            let ground = Rect::new(left, preview.y, preview.right() - left, preview.height);
            recede(f, app, ground, keep, surface);
        }
    }
    let Some((x, rows)) = lit else { return };
    let Some(drawn) = app.answers.drawn.borrow().clone() else { return };
    let Some(sp) = app.answers.spliced.get() else { return };
    // Where the lit run's first drawn row stands in the document: the
    // window's top where it cuts the run, else the head; a document drawn
    // under no pager is the run's end on screen.
    let first = app.preview.drawn_rows(sp.key).map_or_else(
        || (sp.head + sp.run).saturating_sub((rows.end - rows.start) as usize),
        |window| window.start.max(sp.head),
    );
    let y_of = |doc: usize| -> Option<u16> {
        let y = rows.start as usize + doc.checked_sub(first)?;
        (y < rows.end as usize).then_some(y as u16)
    };
    // A document drawn under no pager: the run's rows mapped on screen.
    if mine && (sp.head..sp.head + sp.run).any(|doc| y_of(doc).is_some()) {
        app.answers.shown.set(true);
    }
    place(f, app, preview, x, &y_of, &drawn, sp);
}

/// The whole-screen hand's document drawn from `area`'s top (T-1931): its
/// rows take the pointer, its field the cursor, its words the drag.
pub(super) fn overlay_full(f: &mut Frame, app: &App, area: Rect) {
    let Some(drawn) = app.answers.drawn.borrow().clone() else { return };
    let Some(sp) = app.answers.spliced.get() else { return };
    let y_of = |doc: usize| -> Option<u16> {
        let y = area.y as usize + doc;
        (y < area.bottom() as usize).then_some(y as u16)
    };
    let sheet = app.answers.sheet.as_ref().map(|s| s.id.clone());
    if sheet.is_some() && *app.answers.spliced_id.borrow() == sheet && y_of(sp.head).is_some() {
        app.answers.shown.set(true);
    }
    place(f, app, area, area.x, &y_of, &drawn, sp);
}

/// The open hand's drawn lines where `y_of` puts them on screen: the
/// pointer's rows, the drag's, the field's cursor.
fn place(
    f: &mut Frame,
    app: &App,
    preview: Rect,
    x: u16,
    y_of: &dyn Fn(usize) -> Option<u16>,
    drawn: &Drawn,
    sp: Spliced,
) {
    let mut hits = app.hits.borrow_mut();
    let width = preview.right().saturating_sub(x);
    let mut copy = app.answers.open.rows.borrow_mut();
    for (i, d) in drawn.lines.iter().enumerate() {
        let Some(y) = y_of(sp.at + i) else { continue };
        if let Some(row) = &d.copy {
            copy.push(ScreenRow { y, x, right: preview.right(), row: row.clone() });
        }
        if let Some(r) = d.row {
            hits.record(Rect { x, y, width, height: 1 }, crate::mouse::Target::Answer(r));
        }
        if let Some((from, w)) = d.clarify {
            let rect = Rect { x: x + from, y, width: w.min(width.saturating_sub(from)), height: 1 };
            hits.record(rect, crate::mouse::Target::AnswerClarify);
        }
    }
    drop(hits);
    if let Some((line, cell)) = drawn.caret {
        if let Some(y) = y_of(sp.at + line) {
            f.set_cursor_position(((x + cell).min(preview.right().saturating_sub(1)), y));
        }
    }
}

/// One built line of the open hand, with what the pointer reads off it.
struct Built {
    line: Line<'static>,
    row: Option<usize>,
    clarify: Option<(u16, u16)>,
    /// A detail row, drawn with no bar (T-1884), and what a drag copies.
    bare: bool,
    copy: Option<CopyRow>,
}

impl Built {
    fn of(line: Line<'static>) -> Self {
        Built { line, row: None, clarify: None, bare: false, copy: None }
    }
    fn bare(line: Line<'static>, copy: Option<CopyRow>) -> Self {
        Built { line, row: None, clarify: None, bare: true, copy }
    }
    fn drawn(&self) -> DrawnLine {
        DrawnLine { row: self.row, clarify: self.clarify, bare: self.bare, copy: self.copy.clone() }
    }
}

/// A bar row of `spans`, padded to `width`, `ground` behind all but the bar.
fn bar_row(
    theme: &crate::theme::Theme,
    lit: bool,
    spans: Vec<Span<'static>>,
    width: usize,
    ground: Style,
) -> Line<'static> {
    let used = super::super::spans_width(&spans);
    let mut out = vec![bar(theme, lit)];
    out.extend(spans.into_iter().map(|s| {
        let style = ground.patch(s.style);
        Span::styled(s.content, style)
    }));
    if ground != Style::default() {
        out.push(Span::styled(" ".repeat(width.saturating_sub(used)), ground));
    }
    Line::from(out)
}

/// Lines no click reaches as a row.
fn unclickable(lines: &mut [Built]) {
    for b in lines {
        b.row = None;
    }
}

fn blank(theme: &crate::theme::Theme, lit: bool) -> Built {
    Built::of(Line::from(vec![bar(theme, lit)]))
}

/// Words wrapped under the bar, each line led by `lead`.
fn words_lines(
    theme: &crate::theme::Theme,
    lit: bool,
    text: &str,
    width: usize,
    style: Style,
    lead: &str,
) -> Vec<Built> {
    let mut out = Vec::new();
    for para in text.split('\n') {
        let clean = mesimon_core::text::scrub_cells(para, true);
        let rows = crate::peek::wrap(&clean, width.saturating_sub(lead.width()).max(1), usize::MAX);
        for r in rows {
            out.push(Built::of(bar_row(
                theme,
                lit,
                vec![Span::raw(lead.to_string()), Span::styled(r, style)],
                width,
                Style::default(),
            )));
        }
    }
    out
}

/// A selectable row, wrapped, never cut: `❯` on the cursor's, its digit,
/// its words, its quiet detail and the key at its right.
/// What an option row carries beside its words (T-1633): the note's field
/// while it is written, the note attached to it, or the quiet `n note`.
enum Extra<'a> {
    None,
    Hint(&'static str),
    Note(&'a str),
    Field(&'a crate::text::EditBuffer),
}

/// The note's spans for an option's row in `room` cells: its field (and the
/// caret's cell among them) or the attached words, `None` where they do not
/// fit.
fn note_spans(
    app: &App,
    extra: &Extra,
    room: usize,
    beside: bool,
) -> Option<(Vec<Span<'static>>, Option<u16>)> {
    let theme = &app.theme;
    let mark = cursor_mark(theme);
    match extra {
        Extra::Field(buf) => {
            let lead = format!("Note {mark}");
            // Beside the option only with room to write in; else under it.
            let field = room.checked_sub(lead.width() + 1)?;
            if !beside || field < 40 || buf.as_str().width() > field {
                return None;
            }
            let shown = buf.as_str().to_string();
            let x = buf.width_before_cursor() as u16;
            let spans = vec![
                Span::styled("Note ".to_string(), theme.dim1().add_modifier(Modifier::BOLD)),
                Span::styled(mark, theme.dim2()),
                Span::styled(shown, theme.base()),
            ];
            Some((spans, Some(lead.width() as u16 + x)))
        }
        Extra::Note(words) => {
            let lead = "Note ";
            let whole = format!("“{words}”").width();
            let w = room
                .checked_sub(lead.width() + 2)
                .filter(|w| *w >= if beside { whole } else { 8 })?;
            let words = truncate(&format!("“{words}”"), w);
            let spans = vec![
                Span::styled(lead.to_string(), theme.dim1().add_modifier(Modifier::BOLD)),
                Span::styled(words, theme.base()),
            ];
            Some((spans, None))
        }
        _ => None,
    }
}

fn row_lines(
    app: &App,
    lit: bool,
    row: &Row,
    idx: usize,
    selected: bool,
    width: usize,
    extra: Extra,
) -> (Vec<Built>, Option<(usize, u16)>) {
    let theme = &app.theme;
    let lead = if selected { cursor_mark(theme) } else { "  " };
    let num = row.digit.map_or(String::new(), |d| format!("{d}  "));
    let label_style = label_style(theme, selected);
    let ground = if selected { theme.selected_row() } else { Style::default() };
    let right = match (&extra, row.key.is_empty()) {
        (Extra::Hint(h), true) => h.to_string(),
        _ => row.key.clone(),
    };
    let mut caret = None;
    let after = |w: &str| if w.is_empty() { 0 } else { w.width() + 2 };
    let room = width.saturating_sub(lead.width() + num.width() + after(&right) + 1).max(8);
    let detail = row.detail.clone();
    let mut inline_note = false;
    let inline_detail = !detail.is_empty() && row.label.width() + 2 + detail.width() <= room;
    let label_room = if inline_detail { room.saturating_sub(detail.width() + 2) } else { room };
    let words = crate::peek::wrap(
        &mesimon_core::text::scrub_cells(&row.label, false),
        label_room.max(1),
        usize::MAX,
    );
    let mut out = Vec::new();
    for (i, w) in words.iter().enumerate() {
        let mut spans = vec![
            Span::styled(if i == 0 { lead } else { "  " }, label_style),
            Span::styled(
                if i == 0 { num.clone() } else { " ".repeat(num.width()) },
                if selected { label_style } else { theme.dim2() },
            ),
            Span::styled(w.clone(), label_style),
        ];
        if i == 0 && inline_detail {
            spans.push(Span::styled(format!("  {detail}"), theme.dim2()));
        }
        // The note beside the option, where it fits on its first line.
        if i == 0 && words.len() == 1 && matches!(extra, Extra::Field(_) | Extra::Note(_)) {
            let used = super::super::spans_width(&spans) + 2;
            if let Some((note, x)) = note_spans(app, &extra, width.saturating_sub(used), true) {
                spans.push(Span::raw("  "));
                if let Some(x) = x {
                    caret = Some((out.len(), 2 + used as u16 + x));
                }
                spans.extend(note);
                inline_note = true;
            }
        }
        if i == 0 && !right.is_empty() {
            let used = super::super::spans_width(&spans);
            spans.push(Span::raw(" ".repeat(width.saturating_sub(used + right.width() + 1))));
            spans.push(Span::styled(right.clone(), theme.dim2()));
            spans.push(Span::raw(" "));
        }
        out.push(Built { row: Some(idx), ..Built::of(bar_row(theme, lit, spans, width, ground)) });
    }
    if !inline_detail && !detail.is_empty() {
        let pad = " ".repeat(lead.width() + num.width());
        for w in crate::peek::wrap(&detail, room.max(1), usize::MAX) {
            let spans = vec![Span::raw(pad.clone()), Span::styled(w, theme.dim2())];
            out.push(Built {
                row: Some(idx),
                ..Built::of(bar_row(theme, lit, spans, width, ground))
            });
        }
    }
    // A note that does not fit beside the option stays attached under it.
    if !inline_note && matches!(extra, Extra::Field(_) | Extra::Note(_)) {
        let pad = " ".repeat(lead.width() + num.width());
        let room = width.saturating_sub(pad.width());
        if let Extra::Field(buf) = extra {
            let mark = cursor_mark(theme);
            let prefix = format!("{pad}Note {mark}").width();
            let field = width.saturating_sub(prefix + 1).max(1);
            let (_, rows, (y, x)) =
                crate::text::wrapped_window(buf.as_str(), buf.cursor(), 0, 5, field);
            caret = Some((out.len() + y as usize, 2 + prefix as u16 + x));
            for (i, words) in rows.into_iter().enumerate() {
                let mut spans = if i == 0 {
                    vec![
                        Span::raw(pad.clone()),
                        Span::styled("Note ", theme.dim1().add_modifier(Modifier::BOLD)),
                        Span::styled(mark, theme.dim2()),
                    ]
                } else {
                    vec![Span::raw(" ".repeat(prefix))]
                };
                spans.push(Span::styled(words, theme.base()));
                out.push(Built::of(bar_row(theme, lit, spans, width, ground)));
            }
        } else if let Some((note, _)) = note_spans(app, &extra, room, false) {
            let mut spans = vec![Span::raw(pad)];
            spans.extend(note);
            out.push(Built {
                row: Some(idx),
                ..Built::of(bar_row(theme, lit, spans, width, ground))
            });
        }
    }
    (out, caret)
}

/// A text field's rows under the bar: `label ❯ words`, wrapped (T-2020), its
/// later rows under its words, at most five rows, the caret's kept in. Returns the lines and
/// the caret (line, cell from the bar).
fn field_lines(
    app: &App,
    lit: bool,
    label: &str,
    buf: &crate::text::EditBuffer,
    width: usize,
) -> (Vec<Built>, (usize, u16)) {
    let theme = &app.theme;
    let mark = cursor_mark(theme);
    let lead = format!("  {label} {mark}");
    let pad = " ".repeat(lead.width());
    let room = width.saturating_sub(lead.width() + 1).max(1);
    app.answers.wrap.set(crate::text::Wrap { width: room, bang: false });
    let (rows, cx, cy) = crate::text::edit_rows(buf, room, room, 5);
    let head = || {
        vec![
            Span::raw("  "),
            Span::styled(label.to_string(), theme.dim1().add_modifier(Modifier::BOLD)),
            Span::styled(format!(" {mark}"), theme.dim2()),
        ]
    };
    let mut out = Vec::new();
    for (i, r) in rows.into_iter().enumerate() {
        let mut spans = if i == 0 { head() } else { vec![Span::raw(pad.clone())] };
        spans.push(Span::styled(r, theme.base()));
        out.push(Built::of(bar_row(theme, lit, spans, width, Style::default())));
    }
    if out.is_empty() {
        out.push(Built::of(bar_row(theme, lit, head(), width, Style::default())));
    }
    // The bar takes two cells before the lead.
    (out, (cy, 2 + lead.width() as u16 + cx))
}

/// The foot row: the note's slot at its left, the question back's offer at
/// its right (T-1633).
fn foot_line(
    app: &App,
    lit: bool,
    left: Vec<Span<'static>>,
    ask: Option<String>,
    width: usize,
) -> Built {
    let theme = &app.theme;
    let mut spans = vec![Span::raw("  ")];
    spans.extend(left);
    let mut clarify = None;
    if let Some(words) = ask {
        let used = super::super::spans_width(&spans);
        let room = width.saturating_sub(used + 1);
        if words.width() + 2 <= room {
            let pad = width.saturating_sub(used + words.width() + 1);
            spans.push(Span::raw(" ".repeat(pad)));
            // The bar's two cells come first.
            clarify = Some(((2 + used + pad) as u16, words.width() as u16));
            spans.push(Span::styled(words, theme.dim2()));
        }
    }
    Built { clarify, ..Built::of(bar_row(theme, lit, spans, width, Style::default())) }
}

/// The words the person's last operation carried, as the recovery states
/// show them.
fn sent_words(app: &App, lit: bool, h: &OpenHand, width: usize) -> Vec<Built> {
    let theme = &app.theme;
    let mut out = Vec::new();
    let last = h.responses.last().map(|l| l.operation);
    for r in h.responses.iter().filter(|r| Some(r.operation) == last) {
        out.extend(words_lines(
            theme,
            lit,
            &format!("“{}”", crate::image_paste::unpack(&r.text).0),
            width,
            theme.base(),
            "  ",
        ));
        if let Some(n) = &r.note {
            out.extend(words_lines(
                theme,
                lit,
                &format!("Note: {}", crate::image_paste::unpack(n).0),
                width,
                theme.dim1(),
                "  ",
            ));
        }
    }
    out
}

/// The person's own unsent words, quoted, as a stale draft shows them.
fn draft_words(app: &App, lit: bool, s: &Sheet, who: &str, width: usize) -> Vec<Built> {
    let theme = &app.theme;
    let mut out = Vec::new();
    if !s.field.as_str().trim().is_empty() {
        let w = format!("“{}”", s.field.as_str().trim_end());
        out.extend(words_lines(theme, lit, &w, width, theme.base(), "  "));
    }
    if !s.clarify.as_str().trim().is_empty() {
        let w = format!("Ask {who}: “{}”", s.clarify.as_str().trim_end());
        out.extend(words_lines(theme, lit, &w, width, theme.base(), "  "));
    }
    if !s.note.trim().is_empty() {
        let w = format!("Note: {}", s.note.trim());
        out.extend(words_lines(theme, lit, &w, width, theme.dim1(), "  "));
    }
    out
}

/// The open hand's rows under its words (T-1633): what follows its last
/// lit row, with its caret. `width` is the row's cells after the bar.
/// What `block` lays: its lines, the caret, and the lines the cursor's
/// item spans (a proposal's: the window keeps them).
type Block = (Vec<Built>, Option<(usize, u16)>, Option<(usize, usize)>);

/// The rows hand `id`'s open sheet lays under its words, none where its
/// sheet is not open: what its folded `why` leaves room for (T-1786).
pub(super) fn sheet_lines(app: &App, id: &str, width: usize) -> usize {
    match app.sheet_hand() {
        Some((s, h)) if s.id == id => block(app, s, h, width).0.len(),
        _ => 0,
    }
}

fn block(app: &App, s: &Sheet, h: &OpenHand, width: usize) -> Block {
    // An answered hand opened to read (T-1884): its words, no answer rows.
    if s.read {
        return (Vec::new(), None, None);
    }
    // A crown's setup proposal on its own rows (T-1573 S3).
    if let Some(c) = s.change.as_ref().filter(|_| crate::app::App::change_live(s, h)) {
        let laid = change::block(app, s, h, c, width);
        return (laid.lines, laid.caret, laid.focus);
    }
    let theme = &app.theme;
    let lit = needs(app, h);
    let who = app.asker_word(h);
    let rows = app.sheet_rows(s, h);
    let mut out: Vec<Built> = Vec::new();
    // A gap with no bar between the hand's words and its answer rows, the
    // bar starting on the first of them (the person's note, T-1931).
    out.push(Built::bare(Line::default(), None));
    let mut caret = None;
    let notes = crate::app::App::sheet_notes(s, h);
    let push_rows = |out: &mut Vec<Built>, caret: &mut Option<(usize, u16)>| {
        for (i, r) in rows.iter().enumerate() {
            let selected = s.link.is_none() && i == s.cursor.min(rows.len() - 1);
            // The question back stands apart from the hand's own rows: a gap
            // between, the bar carried through it (T-1633).
            if r.act == Act::Clarify && i > 0 {
                out.push(blank(theme, lit));
            }
            let option = matches!(r.act, Act::Choose(_) | Act::Done) && notes;
            let noted = s.note_on.as_deref() == Some(r.label.as_str()) && !s.note.is_empty();
            let extra = match &s.note_edit {
                Some(buf) if option && selected => Extra::Field(buf),
                _ if option && noted => Extra::Note(&s.note),
                None if option && selected => Extra::Hint("n note"),
                _ => Extra::None,
            };
            let (mut lines, at) = row_lines(app, lit, r, i, selected, width, extra);
            // While the note is written the rows take no click: one would
            // send an option and drop the words (T-1633).
            if s.note_edit.is_some() {
                unclickable(&mut lines);
            }
            if let Some((y, x)) = at {
                *caret = Some((out.len() + y, x));
            }
            out.extend(lines);
        }
    };
    let copy_foot = |out: &mut Vec<Built>| {
        out.push(blank(theme, lit));
        out.push(foot_line(
            app,
            lit,
            vec![Span::styled("c copy your words", theme.dim2())],
            None,
            width,
        ));
    };
    let say = |out: &mut Vec<Built>, words: &str| {
        out.extend(words_lines(theme, lit, words, width, theme.dim1(), ""));
    };
    if s.closed.is_some() {
        out.pop();
        say(
            &mut out,
            &format!("{who} closed this ask while you wrote. Nothing was sent. Your words:"),
        );
        out.extend(draft_words(app, lit, s, who, width));
        out.push(blank(theme, lit));
        push_rows(&mut out, &mut caret);
        copy_foot(&mut out);
    } else if s.revision != h.revision {
        out.pop();
        say(&mut out, &format!("{who} changed this ask since you opened it."));
        let words = draft_words(app, lit, s, who, width);
        if !words.is_empty() {
            say(&mut out, "Your words are kept for the new one:");
            out.extend(words);
        }
        out.push(blank(theme, lit));
        push_rows(&mut out, &mut caret);
        if !s.words().is_empty() {
            copy_foot(&mut out);
        }
    } else if crate::app::App::recovery(h) {
        out.pop();
        let line = match h.status {
            HandStatus::DeliveryUnknown => {
                format!("Your answer may not have reached {who}. The words as sent:")
            }
            HandStatus::AskerUnavailable => {
                "The conversation that asked is gone. Your words are kept:".into()
            }
            _ => "The target changed or could not be verified. Your words are kept:".into(),
        };
        say(&mut out, &line);
        out.extend(sent_words(app, lit, h, width));
        out.push(blank(theme, lit));
        push_rows(&mut out, &mut caret);
        if h.status != HandStatus::DeliveryUnknown {
            copy_foot(&mut out);
        }
    } else {
        match s.step {
            Step::Choose => {
                // A proposal whose body is still on its way (T-1573 S3).
                if crate::app::proposals::live(h) {
                    out.pop();
                    out.extend(change::reading(app, h, width));
                    out.push(blank(theme, lit));
                }
                push_rows(&mut out, &mut caret)
            }
            Step::Write => {
                if h.status == HandStatus::UnsafeInput {
                    out.pop();
                    say(
                        &mut out,
                        &format!(
                            "Held: these words would run a command in {who}’s pane. Edit them."
                        ),
                    );
                    out.push(blank(theme, lit));
                }
                let (field, (cy, cx)) = field_lines(app, lit, "Your answer", &s.field, width);
                caret = Some((out.len() + cy, cx));
                out.extend(field);
                // The question back, apart from the field as from the
                // choices (T-1633): its key while the field is empty (with
                // words it is a newline), a click on it everywhere.
                if app.clarifiable(h) && s.revision == h.revision {
                    let typed = !s.field.as_str().trim().is_empty();
                    let key = if typed { "" } else { app.frame_ctx().spell("shift+enter") };
                    let row = Row {
                        label: "Clarify…".into(),
                        detail: format!("ask {who} a question first"),
                        key: key.into(),
                        act: Act::Clarify,
                        digit: None,
                    };
                    out.push(blank(theme, lit));
                    let (lines, _) = row_lines(app, lit, &row, 0, false, width, Extra::None);
                    out.extend(lines.into_iter().map(|mut b| {
                        b.row = None;
                        b.clarify = Some((2, width as u16));
                        b
                    }));
                }
            }
            Step::Clarify(_) => {
                let label = format!("Ask {who}");
                let (field, (cy, cx)) = field_lines(app, lit, &label, &s.clarify, width);
                caret = Some((out.len() + cy, cx));
                out.extend(field);
                out.push(blank(theme, lit));
                let what = if h.ask.is_some() { "the ask" } else { "the hand" };
                let words =
                    format!("{who} gets this with {what} quoted; the hand goes back to {who}.");
                out.extend(words_lines(theme, lit, &words, width, theme.dim2(), "  "));
            }
        }
    }
    if !app.answers.error.is_empty() {
        out.extend(words_lines(theme, lit, &app.answers.error, width, theme.err_text(), "  "));
    }
    (out, caret, None)
}

/// `line` with nothing in the needs-you ink: each such span takes its faded
/// twin, as an answered hand's rows are drawn.
fn unsaturated(theme: &crate::theme::Theme, mut line: Line<'static>) -> Line<'static> {
    let faded = theme.attn_faded().fg;
    for sp in &mut line.spans {
        if sp.style.fg == Some(theme.attn) {
            sp.style.fg = faded;
        }
    }
    line
}

/// The row an open hand's lines keep in view: its caret's, else its cursor
/// row's, else its last.
fn active_line(lines: &[Built], caret: Option<(usize, u16)>, cursor: usize) -> usize {
    caret
        .map(|(y, _)| y)
        .or_else(|| lines.iter().rposition(|b| b.row == Some(cursor)))
        .unwrap_or(lines.len().saturating_sub(1))
}

/// The open hand's rows spliced into `rows` (T-1633), the document drawn
/// under pager `key`: after the lit run (its head and words), so the
/// structure is the hand's own. A run taller than the room the page last
/// gave it keeps its head and shows the rest as a window around the active
/// line, a cue row at each cut edge. `None` where no hand is open in it.
/// The answer is the hand's rows, for the caller to lay in the place of
/// `Spliced::cut`: the conversation around them is not copied (T-2092).
///
/// `heads` is each hand's run of `rows` by its id (T-1884): the open hand is
/// found by its id, never by which bar is lit.
pub(super) fn splice(
    app: &App,
    key: u64,
    rows: &impl DocRows,
    heads: &[(String, std::ops::Range<usize>)],
    width: usize,
) -> Option<(Vec<Line<'static>>, Spliced)> {
    let (mut run, sp) = splice_rows(app, key, rows, heads, width)?;
    // Whatever `^n` picked in the open hand is drawn picked (T-1884).
    mark_pick(app, &mut run);
    Some((run, sp))
}

/// The open hand's picked stop marked where its words are drawn in `lines`:
/// within a row, or across the wrap between two.
fn mark_pick(app: &App, lines: &mut [Line<'static>]) {
    use crate::app::hand_open::Stop;
    if !app.sheet_picked() {
        return;
    }
    let Some((s, h)) = app.sheet_hand() else { return };
    let Some(stop) = s.link.and_then(|i| app.sheet_stops(h).get(i).cloned()) else { return };
    let needle = match stop {
        Stop::Link(t) | Stop::Command(t) => t,
    };
    if needle.is_empty() {
        return;
    }
    let text = |l: &Line<'static>| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>();
    let mut marks: Vec<Vec<std::ops::Range<usize>>> = vec![Vec::new(); lines.len()];
    for (i, l) in lines.iter().enumerate() {
        let t = text(l);
        marks[i].extend(t.match_indices(needle.as_str()).map(|(at, m)| at..at + m.len()));
    }
    for i in 0..lines.len().saturating_sub(1) {
        if !marks[i].is_empty() || !marks[i + 1].is_empty() {
            continue;
        }
        let (a, b) = (text(&lines[i]), text(&lines[i + 1]));
        let (a_end, b_lead) = (a.trim_end().len(), b.len() - b.trim_start().len());
        let cut = (1..needle.len())
            .filter(|&k| needle.is_char_boundary(k))
            .find(|&k| a[..a_end].ends_with(&needle[..k]) && b[b_lead..].starts_with(&needle[k..]));
        if let Some(k) = cut {
            marks[i].push(a_end - k..a_end);
            marks[i + 1].push(b_lead..b_lead + needle.len() - k);
        }
    }
    for (l, ranges) in lines.iter_mut().zip(marks) {
        if !ranges.is_empty() {
            *l = marked(std::mem::take(l), &ranges);
        }
    }
}

/// `line` with the bytes in `ranges` (of its joined text) in the pick's mark.
fn marked(line: Line<'static>, ranges: &[std::ops::Range<usize>]) -> Line<'static> {
    let inside = |at: usize| ranges.iter().any(|r| r.contains(&at));
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut at = 0;
    for sp in line.spans {
        let mut run = String::new();
        let mut run_in = None;
        for (i, c) in sp.content.char_indices() {
            let is = inside(at + i);
            if run_in.is_some_and(|r| r != is) {
                let style =
                    if run_in == Some(true) { crate::rich::picked(sp.style) } else { sp.style };
                spans.push(Span::styled(std::mem::take(&mut run), style));
            }
            run_in = Some(is);
            run.push(c);
        }
        if !run.is_empty() {
            let style = if run_in == Some(true) { crate::rich::picked(sp.style) } else { sp.style };
            spans.push(Span::styled(run, style));
        }
        at += sp.content.len();
    }
    Line { spans, ..line }
}

fn splice_rows(
    app: &App,
    key: u64,
    rows: &impl DocRows,
    heads: &[(String, std::ops::Range<usize>)],
    width: usize,
) -> Option<(Vec<Line<'static>>, Spliced)> {
    // Whether `j`/`k` scroll is this frame's: the footer's keys go with it.
    let was_windowed = app.answers.open.windowed.replace(false);
    let _windowed = Windowed { app, was: was_windowed };
    let theme = &app.theme;
    let glyph = format!("{} ", bar_char(theme));
    let is_bar = |l: &Line<'static>| {
        l.spans
            .first()
            .is_some_and(|sp| sp.content == glyph && sp.style.add_modifier.contains(Modifier::BOLD))
    };
    // The open hand's run, found by its id: its head, and the rows under it
    // that wear its bar (an ask asked again is the occurrence lit, else its
    // latest).
    let run_of = |id: &str| -> Option<(usize, usize, usize)> {
        let runs: Vec<_> = heads.iter().filter(|(h, r)| h == id && r.start < rows.len()).collect();
        let (_, run) = runs.iter().find(|(_, r)| is_bar(rows.line(r.start))).or(runs.last())?;
        let stop = run.end.clamp(run.start + 1, rows.len());
        let n = (run.start..stop).take_while(|&i| is_bar(rows.line(i))).count();
        Some((run.start, run.start + n.max(1), stop))
    };
    app.answers.spliced_id.borrow_mut().take();
    let Some((s, h)) = app.sheet_hand() else {
        // A hand folding with no sheet left: the rows it last drew.
        let (id, f) = app.hand_folding()?;
        let folding = app.answers.open.folding.borrow().clone().filter(|k| k.id == id)?;
        let (head, end, _) = run_of(&id)?;
        let anchor = usize::from(end > head + 1 && is_anchor(rows.line(end - 1)));
        // The saved detail's marks belonged to the previous layout. Never
        // read them against a newly drawn hand's table as it folds away.
        let mut marks = crate::rich::Gathered::default();
        let mid = folding
            .detail
            .into_iter()
            .map(|mut l| {
                marks.remap(&mut l, 0, &[]);
                Built::bare(l, None)
            })
            .collect();
        // Lit only while its hand still needs the person: an answered hand's
        // fold has nothing saturated (T-1884), its docked rows re-inked when
        // the answer came from elsewhere while it folds.
        let lit = folding.lit && app.open_hand(&id).is_some_and(|h| needs(app, h));
        let dock = folding
            .dock
            .into_iter()
            .map(|l| match l.spans.is_empty() {
                // The gap above the answer rows stays a gap as they fold.
                true => Built::bare(l, None),
                false => Built::of(if lit { l } else { unsaturated(theme, l) }),
            })
            .collect();
        let rule = Built::of(super::detail_rows::rule(theme, lit, f, width));
        let (lines, _) = reveal(vec![rule], mid, dock, None, f, usize::MAX);
        return Some(put(app, key, head, rows.part(head..end - anchor), anchor, lines, None));
    };
    let (head, mut end, run_end) = run_of(&s.id)?;
    *app.answers.spliced_id.borrow_mut() = Some(s.id.clone());
    let room = app.answers.room.get().max(4);
    let (mut lines, mut caret, mut focus) = block(app, s, h, width);

    // A hand with a detail (T-1884): its rule takes the closed hand's
    // `+ detail` row's place, its detail under it, its answer rows under that.
    let mut cut = 0;
    let detailed = crate::app::hand_texts::has_detail(h);
    if detailed && end > head + 1 && is_anchor(rows.line(end - 1)) {
        end -= 1;
        cut = 1;
    }
    // An answered hand opened to read docks its own answer rows (the rest
    // of its run) where a live hand's answer rows stand, in view (T-1884).
    let tail = if s.read { run_end.saturating_sub(end + cut) } else { 0 };
    if tail > 0 {
        lines.extend(rows.part(end + cut..end + cut + tail).into_iter().map(Built::of));
    }
    // A typed ask opens whole (T-1884): its why and any detail scroll under
    // its head where the room is short, its answer rows docked under them.
    let moving = app.hand_open_fraction(&h.id).is_some();
    // While it moves, laid for the room it opens into.
    let room_now = room;
    let room = if moving { room + app.answers.open.room_gain.get() } else { room };
    let full = app.hand_full();
    let wide = full || app.page_full();
    if whole(s, h, wide) && (moving || wide || docks(room, lines.len())) {
        // Full screen no `tab` opens more, so its words never fold (T-2164):
        // they scroll, and answer rows too tall to dock window under them.
        let mut lead = Vec::new();
        if wide && !docks(room, lines.len()) {
            (lead, lines, caret) = window_dock(theme, needs(app, h), lines, caret, s, room, width);
        }
        let lit = needs(app, h);
        let f = app.hand_open_fraction(&h.id).unwrap_or(1.0);
        let body = end - head - 1;
        let detail: Vec<Built> = if detailed {
            detail_of(app, s, h, width).into_iter().map(|r| Built::bare(r.line, r.copy)).collect()
        } else {
            Vec::new()
        };
        // The rule and the detail under it, where there is one.
        let ruled = usize::from(detailed);
        let dock_n = lines.len();
        // On the whole screen the rule wears no bar either (T-1931).
        let rule = || {
            let mut l = super::detail_rows::rule(theme, lit, f, width);
            if full {
                l.spans.remove(0);
            }
            Built::of(l)
        };
        // The fold is the page's (T-1931): the whole screen's rows are laid
        // for it, never for the page the hand folds back onto.
        if detailed && !full {
            *app.answers.open.folding.borrow_mut() = Some(Folding {
                id: h.id.clone(),
                lit,
                detail: detail.iter().map(|b| b.line.clone()).collect(),
                dock: lines.iter().map(|b| b.line.clone()).collect(),
            });
        }
        let plain_fits = lead.is_empty() && 1 + body + ruled + detail.len() + dock_n <= room;
        // While it moves, the room grows as SESSIONS steps aside.
        let avail = room.saturating_sub(2 + dock_n).max(1);
        if plain_fits {
            let mut mid = Vec::new();
            if detailed && 1 + body + 2 + detail.len() + dock_n <= room {
                mid.push(Built::bare(Line::default(), None));
            }
            mid.extend(detail);
            // Its fold folds the rows it drew, the blank under the rule too.
            if let Some(k) =
                app.answers.open.folding.borrow_mut().as_mut().filter(|_| detailed && !full)
            {
                k.detail = mid.iter().map(|b| b.line.clone()).collect();
            }
            // On the whole screen its words come with it, barless, to copy.
            let mut pre =
                if full { full_words(theme, &rows.part(head + 1..end), h) } else { Vec::new() };
            if detailed {
                pre.push(rule());
            }
            if full {
                let (lines, caret) = reveal(pre, mid, lines, caret, f, room_now.saturating_sub(1));
                return Some(put(
                    app,
                    key,
                    head,
                    rows.part(head..head + 1),
                    body + cut + tail,
                    lines,
                    caret,
                ));
            }
            let cap = room_now.saturating_sub(1 + body);
            let (lines, caret) = reveal(pre, mid, lines, caret, f, cap);
            return Some(put(app, key, head, rows.part(head..end), cut + tail, lines, caret));
        }
        {
            // Longer than the room: the head stays, the why, rule and detail
            // scroll under it (`j`/`k`), the answer rows stay docked.
            let mut flow: Vec<Built> = if full {
                full_words(theme, &rows.part(head + 1..end), h)
            } else {
                rows.part(head + 1..end).into_iter().map(Built::of).collect()
            };
            if detailed {
                flow.push(rule());
            }
            flow.extend(detail);
            flow.extend(lead);
            let most = flow.len().saturating_sub(avail + 1);
            let open = &app.answers.open;
            // Its keys are offered once it stands open, as the preview has it.
            open.windowed.set(!moving);
            open.max_scroll.set(most);
            let from = open.scroll.get().min(most);
            open.scroll.set(from);
            let rest = flow.len() - from;
            let shown = if rest <= avail + 1 { rest } else { avail };
            open.page.set(avail.saturating_sub(1).max(1));
            let mut window: Vec<Built> = flow.into_iter().skip(from).take(shown).collect();
            if rest > shown {
                let keys = cue_keys(app, crate::app::App::sheet_typing_live(s, h));
                window.push(Built::bare(super::detail_rows::more(theme, rest - shown, keys), None));
            }
            let at = window.iter().position(|b| b.bare).unwrap_or(window.len());
            let mid = window.split_off(at);
            // Its fold folds what was on screen.
            if let Some(k) = app.answers.open.folding.borrow_mut().as_mut().filter(|_| !full) {
                k.detail = mid.iter().map(|b| b.line.clone()).collect();
            }
            let (lines, caret) = reveal(window, mid, lines, caret, f, room_now.saturating_sub(1));
            return Some(put(
                app,
                key,
                head,
                rows.part(head..head + 1),
                end - head - 1 + cut + tail,
                lines,
                caret,
            ));
        }
    }
    if detailed {
        // Answer rows that fill the room: the hand folds as before the
        // detail, which windows with them under its rule.
        let lit = needs(app, h);
        let mut pre = vec![Built::of(super::detail_rows::rule(theme, lit, 1.0, width))];
        pre.extend(detail_of(app, s, h, width).into_iter().map(|r| Built::bare(r.line, r.copy)));
        let n = pre.len();
        pre.extend(lines);
        lines = pre;
        caret = caret.map(|(y, x)| (y + n, x));
        focus = focus.map(|(a, b)| (a + n, b + n));
    }
    let body = end - head - 1;
    // On the whole screen its words wear no bar here either (T-1931).
    let words = || {
        let mut words = rows.part(head + 1..end);
        if full {
            let glyph = format!("{} ", bar_char(theme));
            words.iter_mut().for_each(|l| *l = unbar(l, &glyph));
        }
        words
    };
    let mut drawn = Drawn::default();
    app.answers.diff_more.set(false);
    app.answers.diff_at.set(0);
    let (insert, removed) = if 1 + body + lines.len() <= room {
        drawn.caret = caret;
        drawn.lines = lines.iter().map(Built::drawn).collect();
        (lines.into_iter().map(|b| b.line).collect::<Vec<_>>(), 0)
    } else {
        // The head stays; the ask's words and the rows scroll under it.
        let mut all: Vec<Built> = words().into_iter().map(Built::of).collect();
        let off = all.len();
        all.extend(lines);
        // The cursor's item, its last line kept in, its first too where
        // it fits: a diff is read down from its head (`diff_scroll`).
        let focus = focus.map(|(top, bottom)| (top + off, bottom + off));
        let active = match focus {
            Some((_, bottom)) => bottom,
            None => active_line(&all, caret.map(|(y, x)| (y + off, x)), s.cursor),
        };
        let want = room - 1;
        let lit = needs(app, h);
        let cue = |n: usize, up: bool| cue_row(theme, lit, n, up, width);
        // A note can leave just the question above its choices. Put the
        // cut cue in the blank before those choices, keeping the field,
        // its neighbours and Clarify together while they fit.
        if s.note_edit.is_some() && s.change.is_none() && !detailed && off > 1 {
            let dock = all.len() - off;
            if dock + 2 <= room {
                let keep = room - dock - 1;
                let mut visible = all.split_off(off);
                visible[0] = Built::of(cue(off - keep + 1, true));
                let mut kept = rows.part(head..head + 1);
                kept.extend(words().into_iter().take(keep));
                return Some(put(app, key, head, kept, off - keep, visible, caret));
            }
        }
        // The window under the head, a cue row taking each cut edge's place,
        // moved until the active line is inside it with a line after it.
        let total = all.len();
        let shown_of = |from: usize| {
            let avail = want - usize::from(from > 0);
            avail - usize::from(from + avail < total)
        };
        let mut from = (active + 2).saturating_sub(want).min(total.saturating_sub(want));
        app.answers.lift_more.set(false);
        loop {
            let n = shown_of(from);
            if active >= from + n {
                from += active + 1 - (from + n);
            } else if active < from {
                from = active;
            } else {
                break;
            }
        }
        if let Some((top, bottom)) = focus {
            if from > top {
                from = top;
            }
            let n = shown_of(from);
            app.answers.diff_more.set(bottom >= from + n);
            app.answers.diff_page.set(n.saturating_sub(1).max(1));
            if let Some(head) = app.answers.diff_head.get() {
                app.answers.diff_at.set(from.saturating_sub(head + off));
            }
        }
        // A proposal's words over its first row, read upwards (T-2164).
        if full {
            from = from.saturating_sub(app.answers.lift.get());
            app.answers.lift_more.set(from > 0);
        }
        let shown_n = shown_of(from);
        let top_cut = from > 0;
        let mut out = Vec::new();
        let mut meta = Vec::new();
        if top_cut {
            out.push(cue(from, true));
            meta.push(DrawnLine::default());
        }
        let stop = (from + shown_n).min(all.len());
        for (i, b) in all.iter().enumerate().take(stop).skip(from) {
            if let Some((y, x)) = caret {
                if i == y + off {
                    drawn.caret = Some((meta.len(), x));
                }
            }
            out.push(b.line.clone());
            meta.push(b.drawn());
        }
        if stop < all.len() {
            out.push(cue(all.len() - stop, false));
            meta.push(DrawnLine::default());
        }
        drawn.lines = meta;
        (out, body)
    };
    let mut doc = rows.part(head..head + 1);
    doc.extend(words().into_iter().take(end - removed - head - 1));
    let inserted = insert.len();
    doc.extend(insert);
    // The anchor row, and a read hand's own answer rows where it docked
    // them (T-1884), are the hand's lines now: drawn once.
    let cut = cut + tail;
    *app.answers.drawn.borrow_mut() = Some(drawn);
    let removed = removed + cut;
    let run = end + cut - removed - head + inserted;
    let spliced = Spliced { key, head, run, at: end + cut - removed, removed, inserted };
    app.answers.spliced.set(Some(spliced));
    Some((doc, spliced))
}

/// The keys a windowed detail's cue names, as the keymap spells them: `j`
/// `k`, or the page keys where the field types those (T-1884).
fn cue_keys(app: &App, typing: bool) -> Option<String> {
    use mesimon_core::keymap::{hint_for, Verb};
    let mut c = app.ctx();
    c.answer_scrolls = !typing;
    c.answer_pages = typing;
    let verb = if typing { Verb::PageDown } else { Verb::ScrollDown };
    let scope = app.sheet_scope()?;
    hint_for(scope, verb, &c).map(|(show, hint)| format!("{show} {hint}"))
}

/// Clears the frame's cached keys when this splice changed whether the
/// open hand's words scroll (`answer_scrolls`), however it returns.
struct Windowed<'a> {
    app: &'a App,
    was: bool,
}

impl Drop for Windowed<'_> {
    fn drop(&mut self) {
        if self.app.answers.open.windowed.get() != self.was {
            self.app.ctx_dirty();
        }
    }
}

/// Whether the open sheet draws hand `h` whole, its why and detail
/// scrolling under its head (T-1884): a typed ask with a detail, never a
/// setup proposal, which keeps its own rows. A hand without a detail opens
/// as it always did, its `why` folded and read whole on `tab` (T-1786).
pub(super) fn whole_open(s: &Sheet, h: &OpenHand) -> bool {
    h.ask.is_some() && crate::app::hand_texts::has_detail(h) && !crate::app::App::change_live(s, h)
}

/// `whole_open`, or any hand but a live setup proposal full screen, alone
/// (T-1931) or in its conversation (T-2164): its why whole, detail or not.
fn whole(s: &Sheet, h: &OpenHand, wide: bool) -> bool {
    whole_open(s, h) || (wide && !crate::app::App::change_live(s, h))
}

/// `l` without the bar `glyph` that leads it.
fn unbar(l: &Line<'static>, glyph: &str) -> Line<'static> {
    let mut line = l.clone();
    if line.spans.first().is_some_and(|sp| sp.content == glyph) {
        line.spans.remove(0);
    }
    line
}

/// The hand's word rows on the whole screen (T-1931): no bar beside them,
/// so a drag copies only words, and each a row a drag that starts in it
/// copies as the detail's are. How a row meets the row above is read from
/// the hand's own words (`Joins`): a row the board wrapped joins it with a
/// space, a word it broke rejoins with nothing, a line of the agent's
/// keeps its break.
fn full_words(theme: &crate::theme::Theme, rows: &[Line<'static>], h: &OpenHand) -> Vec<Built> {
    let glyph = format!("{} ", bar_char(theme));
    let mut joins = Joins::of(h);
    let mut prev = String::new();
    rows.iter()
        .map(|l| {
            let line = unbar(l, &glyph);
            let text: String = line.spans.iter().map(|sp| sp.content.as_ref()).collect();
            let drawn = text.trim().to_string();
            // An indented row (a list item's wrap) copies from its words.
            let x = text[..text.len() - text.trim_start().len()].width() as u16;
            let (join, in_word) = joins.between(&prev, &drawn);
            prev.clone_from(&drawn);
            let copy = CopyRow { x, drawn, whole: None, joins: join, in_word };
            Built { line, row: None, clarify: None, bare: false, copy: Some(copy) }
        })
        .collect()
}

/// The hand's words as written (its reason, why and links, a line each),
/// read in order to tell how two drawn rows met (T-1931). Emphasis marks
/// the board draws as ink are not drawn, so neither side counts them.
struct Joins {
    src: Vec<char>,
    at: usize,
}

impl Joins {
    fn of(h: &OpenHand) -> Self {
        let ask = h.ask.as_ref();
        let parts = std::iter::once(h.reason.as_str())
            .chain(ask.map(|a| a.why.as_str()))
            .chain(ask.and_then(|a| a.url.as_deref()))
            .chain(ask.and_then(|a| a.context_url.as_deref()));
        let src = parts.map(crate::peek::sanitize).collect::<Vec<_>>().join("\n");
        Self { src: Self::plain(&src), at: 0 }
    }

    fn plain(s: &str) -> Vec<char> {
        s.chars().filter(|c| !matches!(c, '*' | '`')).collect()
    }

    /// Whether row `b` joins row `a` above it, and with nothing: the end
    /// of `a` and the start of `b` found together in the words, with only
    /// spaces between them (a wrap), none (a broken word), or a line
    /// break. Not found (words the board drew otherwise, a bullet), the
    /// break is kept.
    fn between(&mut self, a: &str, b: &str) -> (bool, bool) {
        let (a, b) = (Self::plain(a), Self::plain(b));
        if a.is_empty() || b.is_empty() {
            return (false, false);
        }
        let tail = &a[a.len().saturating_sub(16)..];
        let head = &b[..b.len().min(16)];
        let src = &self.src;
        for i in self.at..src.len().saturating_sub(tail.len() - 1) {
            if &src[i..i + tail.len()] != tail {
                continue;
            }
            let gap_from = i + tail.len();
            let gap = src[gap_from..].iter().take_while(|c| c.is_whitespace()).count();
            let next = gap_from + gap;
            if src.len() >= next + head.len() && &src[next..next + head.len()] == head {
                self.at = next;
                let broke = src[gap_from..next].contains(&'\n');
                return (!broke, gap == 0);
            }
        }
        (false, false)
    }
}

/// Whether `dock` answer rows leave a `room` its head, three rows of words
/// and the scroll cue: else the hand folds its words as before (T-1786)
/// and every row windows as one.
fn docks(room: usize, dock: usize) -> bool {
    dock + 5 <= room
}

/// Whether hand `id`'s open sheet draws it whole (`whole_open`, `docks`),
/// `below` the rows its sheet lays (`sheet_lines`), asked only at rest.
/// Alone on the whole screen every hand is whole, a proposal too: its `tab`
/// goes back, so a fold there could never be opened (T-2164).
pub(super) fn opens_whole(app: &App, id: &str, below: impl Fn() -> usize) -> bool {
    let wide = app.hand_full() || app.page_full();
    match app.sheet_hand() {
        Some((s, _)) if s.id == id && app.hand_full() => true,
        Some((s, h)) if s.id == id && whole(s, h, wide) => {
            wide || app.hand_open_fraction(id).is_some()
                || docks(app.answers.room.get().max(4), below())
        }
        _ => false,
    }
}

/// Answer rows too tall to dock, windowed around the cursor's row or the
/// caret under a full-screen hand's words (T-2164): the rows that scroll
/// with the words instead, the rows docked, and the caret among them. What
/// is said over the choices (the words as sent) scrolls, and so do the
/// choices themselves where the cursor's one is taller than its window.
fn window_dock(
    theme: &crate::theme::Theme,
    lit: bool,
    mut lines: Vec<Built>,
    mut caret: Option<(usize, u16)>,
    s: &Sheet,
    room: usize,
    width: usize,
) -> (Vec<Built>, Vec<Built>, Option<(usize, u16)>) {
    let mut lead = Vec::new();
    if caret.is_none() {
        let first = lines.iter().position(|b| b.row.is_some()).unwrap_or(lines.len());
        // The gap over the first row stays with it.
        let said = first.saturating_sub(usize::from(first < lines.len()));
        let rest = lines.split_off(said);
        lead = std::mem::replace(&mut lines, rest);
    }
    // The head, a row of words and their cue are the hand's always; three
    // rows of words where the cursor's row does not need the room.
    let most = room.saturating_sub(3).max(1);
    let active = active_line(&lines, caret, s.cursor);
    let own = lines.get(active).and_then(|b| b.row);
    let top = match own {
        Some(_) if caret.is_none() => {
            lines.iter().position(|b| b.row == own).unwrap_or(active).min(active)
        }
        _ => active,
    };
    let item = active + 1 - top;
    let cap = room.saturating_sub(5).max((item + 2).min(most)).max(1);
    if lines.len() <= cap {
        return (lead, lines, caret);
    }
    let cues = if cap >= 3 { 2 } else { 0 };
    if item + cues > cap {
        lead.extend(lines.iter().map(|b| Built::of(b.line.clone())));
    }
    // The rows from `from`, less a cue row at each cut edge.
    let total = lines.len();
    let shown = |from: usize| {
        let n = cap - usize::from(cues > 0 && from > 0);
        n - usize::from(cues > 0 && from + n < total)
    };
    let mut from = top.saturating_sub(1);
    while from > 0 && from - 1 + shown(from - 1) > active + 1 {
        from -= 1;
    }
    while from < top && active >= from + shown(from) {
        from += 1;
    }
    from = from.min(total - 1);
    let n = shown(from).min(total - from);
    let cue = |n: usize, up: bool| cue_row(theme, lit, n, up, width);
    let mut out: Vec<Built> = Vec::new();
    if cues > 0 && from > 0 {
        out.push(Built::of(cue(from, true)));
    }
    caret = caret.map(|(y, x)| ((y + out.len()).saturating_sub(from), x));
    out.extend(lines.drain(from..from + n));
    let below = total - from - n;
    if cues > 0 && below > 0 {
        out.push(Built::of(cue(below, false)));
    }
    (lead, out, caret)
}

/// The cue row at a cut edge of the open hand's rows.
fn cue_row(
    theme: &crate::theme::Theme,
    lit: bool,
    n: usize,
    up: bool,
    width: usize,
) -> Line<'static> {
    let tier = theme.glyph_tier();
    let arrow = if up { crate::glyphs::ahead_mark(tier) } else { crate::glyphs::behind_mark(tier) };
    let words = if n == 1 { "1 more row".to_string() } else { format!("{n} more rows") };
    let spans = vec![Span::styled(format!("  {arrow} {words}"), theme.dim2())];
    bar_row(theme, lit, spans, width, Style::default())
}

/// Whether `line` is a closed hand's last row naming its detail or the
/// rows it folds (`+ detail ∙ enter more`): the open hand's rule takes its
/// place (T-1884).
fn is_anchor(line: &Line<'static>) -> bool {
    let words: String = line.spans.iter().skip(1).map(|s| s.content.as_ref()).collect();
    words.starts_with("+ ") && (words.ends_with("∙ tab more") || words.ends_with("∙ enter more"))
        || words.starts_with(crate::app::hand_texts::GONE_PREFIX)
}

/// The open hand's rows as far as it has opened (`f`, 0 to 1): `pre`
/// always, then the answer rows first and the detail from its top, as the
/// approved motion reveals them (T-1884), never more than `cap` rows while
/// the room grows. The caret moves with its line.
fn reveal(
    pre: Vec<Built>,
    mid: Vec<Built>,
    dock: Vec<Built>,
    caret: Option<(usize, u16)>,
    f: f32,
    cap: usize,
) -> (Vec<Built>, Option<(usize, u16)>) {
    let total = mid.len() + dock.len();
    let n = ((total as f32) * f.clamp(0.0, 1.0)).round() as usize;
    let n = if f < 1.0 { n.min(cap.saturating_sub(pre.len())) } else { n };
    let k = n.min(dock.len());
    let d = n - k;
    let at = pre.len() + d;
    let caret = caret.filter(|(y, _)| *y < k).map(|(y, x)| (y + at, x));
    let mut out = pre;
    out.extend(mid.into_iter().take(d));
    out.extend(dock.into_iter().take(k));
    (out, caret)
}

/// `lines` put after the rows `kept` of the open hand's run, which starts
/// at `head`, in place of the `removed` rows that follow them: that run and
/// where it goes.
fn put(
    app: &App,
    key: u64,
    head: usize,
    kept: Vec<Line<'static>>,
    removed: usize,
    lines: Vec<Built>,
    caret: Option<(usize, u16)>,
) -> (Vec<Line<'static>>, Spliced) {
    let drawn = Drawn { lines: lines.iter().map(Built::drawn).collect(), caret };
    let inserted = lines.len();
    let at = head + kept.len();
    let mut doc = kept;
    doc.extend(lines.into_iter().map(|b| b.line));
    *app.answers.drawn.borrow_mut() = Some(drawn);
    let run = at - head + inserted;
    let spliced = Spliced { key, head, run, at, removed, inserted };
    app.answers.spliced.set(Some(spliced));
    (doc, spliced)
}

/// The open hand's detail rows (T-1884): its words and a step's command as
/// read here, or what stands in their place.
fn detail_of(
    app: &App,
    s: &Sheet,
    h: &OpenHand,
    width: usize,
) -> Vec<super::detail_rows::DetailRow> {
    use crate::app::hand_texts::Text;
    use mesimon_core::links::Found;
    let theme = &app.theme;
    let said = |words: String| super::detail_rows::said(theme, &words, width);
    match app.hand_text(h) {
        Some(Text::Ready { detail, command, kept: true }) => {
            let step = h.ask.as_ref().is_some_and(|a| a.kind == "step");
            let command = if step { command.as_str() } else { "" };
            let picked = app.command_picked(s, h);
            let ink = theme.base();
            let style = match app.command_ack_ms() {
                Some(ms) => Some(theme.link_ack(ms, ink.fg.unwrap_or_default(), Color::Reset)),
                None => picked.then(|| crate::rich::picked(ink)),
            };
            let stop = s.link.filter(|_| app.sheet_picked());
            let stop = stop.and_then(|i| app.sheet_stops(h).get(i).cloned()).map(|stop| {
                use crate::app::hand_open::Stop;
                match stop {
                    Stop::Link(url) => Found::Url(url),
                    Stop::Command(c) => Found::Command(c),
                }
            });
            super::detail_rows::lay(theme, detail, command, width, style, stop.as_ref())
        }
        Some(Text::Ready { kept: false, .. }) => said(match app.detail_host(s.ticket) {
            Some(host) => format!("The detail is on {host}: read it there."),
            None => "This computer no longer keeps this detail.".into(),
        }),
        Some(Text::Failed(why)) => said(format!("The detail could not be read: {why}")),
        Some(Text::Reading) | None => said("Reading the detail…".into()),
    }
}

/// The open hand's rows as the block lays them, each the raw words of its
/// spans: what reaches the terminal before any buffer drops a byte.
#[cfg(test)]
pub(crate) fn open_block_words(app: &App, width: usize) -> Vec<String> {
    let Some((s, h)) = app.sheet_hand() else { return Vec::new() };
    block(app, s, h, width)
        .0
        .iter()
        .map(|b| b.line.spans.iter().map(|sp| sp.content.as_ref()).collect())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Flavor, Profile, Theme};

    /// The lit rows are the gutter's bar alone: a bold bar glyph a line of
    /// words begins with, or one in another ink, is never taken for it; the
    /// faded bar of a hand that waits on no one is (T-1633).
    #[test]
    fn the_lit_rows_are_the_gutters_bar_alone() {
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
                    buf[(area.x + 2, 2)].set_symbol(&glyph).set_style(bar_style(theme, true));
                    // One in the gutter, bold, another ink (a tag's stripe).
                    if theme.has_colour() {
                        buf[(area.x, 3)]
                            .set_symbol(&glyph)
                            .set_style(theme.base().add_modifier(Modifier::BOLD));
                    }
                    buf[(area.x, 5)].set_symbol(&glyph).set_style(bar_style(theme, true));
                    buf[(area.x, 6)].set_symbol(&glyph).set_style(bar_style(theme, false));
                    found = lit_rows(f, &app, area);
                })
                .unwrap();
            assert_eq!(found, Some((area.x, 5..7)), "{profile:?}");
        }
    }

    /// The lit hand's answer is kept only as far as the document drew it
    /// (T-1660): a window cut inside it, or a run cut at its foot, keeps
    /// none of what is drawn under the document; in ASCII too, where the
    /// connector is `+->` and a pane row may begin with `+`.
    #[test]
    fn the_kept_answer_ends_where_the_document_drew_it() {
        for profile in [Profile::TrueColor, Profile::Mono] {
            let app = App::for_test(Default::default(), Theme::new(Flavor::Graphite, profile));
            let arrow = if profile == Profile::Mono { "+->" } else { "╰─▸" };
            let label = format!("{arrow} Your answer  >1y");
            let row = |w: &str| Line::from(vec![Span::raw(GUTTER), Span::raw(w.to_string())]);
            let answer =
                [Line::from(label.clone()), row("  Silk"), row("  Reason 1"), row("  Reason 2")];
            app.answers.tail.replace(tail_words(&answer));
            let area = Rect { x: 1, y: 1, width: 30, height: 10 };
            // What the screen holds under the run (it ends at row 4), and
            // the row the kept span ends at.
            let cases: [(&[&str], u16); 4] = [
                // Drawn whole, the page's rows under it.
                (&[&label, "    Silk", "    Reason 1", "    Reason 2", "", "+ pane"], 8),
                // The window cut inside it: its cue row, then the pane.
                (&[&label, "    Silk", "    Reason 1~", "", "+ pane"], 6),
                // The run cut at its foot: the pane's rows at once.
                (&["+ pane", "    Silk"], 4),
                // Only the header fits. It still keeps its ink.
                (&[&label], 5),
            ];
            for (under, want) in cases {
                let mut terminal =
                    ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 12)).unwrap();
                let mut got = 0;
                terminal
                    .draw(|f| {
                        let buf = f.buffer_mut();
                        for (i, words) in under.iter().enumerate() {
                            buf.set_string(area.x, 4 + i as u16, words, Style::default());
                        }
                        got = answer_end(f, &app, area, area.x, 4);
                    })
                    .unwrap();
                assert_eq!(got, want, "{profile:?}: {under:?}");
            }
        }
    }
}
