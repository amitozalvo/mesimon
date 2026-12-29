//! Framed dialogs — the one place structure is DRAWN (author 2026-09-03,
//! T-158). A floating surface over the board or a page gets a frame with its
//! title set into the top edge and its keys set into the bottom edge, so a
//! dialog names itself and teaches itself in the same cells, and the footer
//! under it has nothing to repeat. Every frame is recorded on `App::frames`
//! for the frame it was drawn in: `test_no_drawn_structure` admits a box
//! glyph on a recorded perimeter and nowhere else, which is what keeps L1
//! ("no drawn structure") a law with one allowlisted role rather than a
//! preference. The board, its cards and the ticket page stay painted.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use mesimon_core::keymap::{self, Scope};

use crate::app::App;
use crate::text::{marquee_offset, marquee_window, truncate};
use crate::theme::{mix, Ground, Profile, Ramp, Theme};

use super::chrome;

/// The one width every centred dialog settles at, terminal permitting —
/// the menu, the theme picker, the archived list and the drawer were 54, 62
/// and 64 wide before, for no reason anyone could name.
pub(super) const MAX_W: u16 = 64;

/// A centred rectangle holding `rows` inner rows inside a frame, at most
/// `max_w` inner cells wide (plus the frame's two), never wider than the
/// screen less a two-cell margin a side.
pub(super) fn centred(screen: Rect, rows: u16, max_w: u16) -> Rect {
    let w = (max_w + 2).min(screen.width.saturating_sub(4)).max(4);
    let h = (rows + 2).min(screen.height.saturating_sub(2)).max(3);
    Rect {
        x: screen.x + screen.width.saturating_sub(w) / 2,
        y: screen.y + screen.height.saturating_sub(h) / 2,
        width: w,
        height: h,
    }
}

/// Where a dialog about one card stands (T-817): hung one row under the
/// card it was opened from, or over it when the card sits too low, centred
/// on the card and kept on the screen, so the card stays in sight beside
/// what it opened. No such card on screen, or no room either side, is
/// `centred`. The footer and the row above it stay the screen's, and the
/// board's top row and the one under it.
pub(super) fn placed(app: &App, screen: Rect, rows: u16, max_w: u16) -> Rect {
    let area = centred(screen, rows, max_w);
    let Some(card) = app.dialog_anchor() else { return area };
    let (w, h) = (area.width, area.height);
    let margin = (screen.width.saturating_sub(w) / 2).min(2);
    let lo = screen.x + margin;
    let hi = screen.right().saturating_sub(w + margin).max(lo);
    let x = (card.x + card.width / 2).saturating_sub(w / 2).clamp(lo, hi);
    let below = card.bottom() + 1;
    if below + h <= screen.bottom().saturating_sub(2) {
        return Rect { x, y: below, width: w, height: h };
    }
    match card.y.checked_sub(h + 1) {
        Some(y) if y >= screen.y + 2 => Rect { x, y, width: w, height: h },
        _ => area,
    }
}

/// The notch a dialog hung from its card wears (T-817): one cell of its
/// edge, the one nearest the card's middle, turned toward the card — a
/// tee in the top edge of a dialog under the card, in the bottom edge of
/// one over it. Still a frame cell, on the recorded perimeter; never one
/// the title or the keys stand in.
pub(super) fn notch(f: &mut Frame, app: &App, area: Rect) {
    let Some(card) = app.dialog_anchor() else { return };
    if area.width < 4 || area.height < 3 {
        return;
    }
    let g = crate::glyphs::frame_set(app.theme.glyph_tier());
    let (y, ch) = if area.y >= card.bottom() {
        (area.y, g.up)
    } else if area.bottom() <= card.y {
        (area.bottom() - 1, g.down)
    } else {
        return;
    };
    let x = (card.x + card.width / 2).clamp(area.x + 1, area.right() - 2);
    // In a narrow column the midpoint can fall on the duplicate title.
    // Keep its notch on the closest free rule cell.
    let x = if matches!(app.mode, crate::app::Mode::Duplicate(_)) {
        (area.x + 1..area.right() - 1)
            .filter(|i| f.buffer_mut()[(*i, y)].symbol().chars().eq([g.h]))
            .min_by_key(|i| i.abs_diff(x))
            .unwrap_or(x)
    } else {
        x
    };
    let cell = &mut f.buffer_mut()[(x, y)];
    if cell.symbol().chars().eq([g.h]) {
        cell.set_char(ch);
    }
}

/// What the frame carries: the title in its top edge, the keys in its
/// bottom edge. Either may be empty; the edge is then a plain rule.
pub(super) struct Edges {
    pub title: Vec<Span<'static>>,
    pub tail: Vec<Span<'static>>,
}

/// The dialog's name, in the frame's own register: `dim1` + bold, the
/// weight every section heading carries.
pub(super) fn title(ink: &Ramp, text: impl Into<String>) -> Vec<Span<'static>> {
    vec![Span::styled(text.into(), Style::default().fg(ink.dim1).add_modifier(Modifier::BOLD))]
}

/// The dialog's own keys for its bottom edge — the left cluster of its
/// scope's footer (the app-level keys stay in the footer under it, which is
/// where `? keys` lives), its own before the inherited ones where not all
/// fit (`keymap::frame_keys`, T-1012).
pub(super) fn keys(app: &App, scope: Scope, ink: &Ramp, budget: usize) -> Vec<Span<'static>> {
    let ctx = app.frame_ctx();
    chrome::hint_spans(&keymap::frame_keys(scope, &ctx, budget), &ctx, ink, budget)
}

/// A reading dialog's keys for its bottom edge, the note reader's and the
/// transcript's: its scope's own cluster without Esc, which is the footer's.
/// A live pick's keys are the edge's too (T-1192): Enter is the pick's.
pub(super) fn reading_keys(
    app: &App,
    rest: Scope,
    ink: &Ramp,
    budget: usize,
) -> Vec<Span<'static>> {
    let ctx = app.frame_ctx();
    let scope = if app.pick_live() { Scope::Link } else { rest };
    let (own, _) = keymap::footer_split(scope, &ctx);
    let own: Vec<_> = own
        .into_iter()
        .filter(|b| b.verb != keymap::Verb::Back && b.verb != keymap::Verb::LinkLetGo)
        .collect();
    chrome::hint_spans(&own, &ctx, ink, budget)
}

/// Clears `area`, paints it `surface` (the page ground when `None`), draws
/// the frame in `ink.dim3` with `edges` set into it, records the frame, and
/// returns the inner rectangle. Below three rows or four columns there is
/// no frame to draw and the whole area is returned as it is.
pub(super) fn frame(
    f: &mut Frame,
    app: &App,
    area: Rect,
    surface: Option<Color>,
    ink: &Ramp,
    edges: Edges,
) -> Rect {
    backdrop(f.buffer_mut(), app);
    let inner = bare_frame(f, &app.theme, area, surface, ink, edges);
    if inner != area {
        app.frames.borrow_mut().push(area);
        app.hits.borrow_mut().open(area);
    }
    inner
}

/// `frame` without the board's record of it: for the one screen drawn
/// before there is a board (`ui::home`, T-2134).
pub(super) fn bare_frame(
    f: &mut Frame,
    theme: &Theme,
    area: Rect,
    surface: Option<Color>,
    ink: &Ramp,
    edges: Edges,
) -> Rect {
    let ground = surface.or(theme.bg);
    f.render_widget(Clear, area);
    if let Some(bg) = ground {
        f.render_widget(Block::default().style(Style::default().bg(bg)), area);
    }
    if area.width < 4 || area.height < 3 {
        return area;
    }
    let g = crate::glyphs::frame_set(theme.glyph_tier());
    let rule = Style::default().fg(ink.dim3);
    let w = area.width as usize;
    // Corners, one rule cell, a space each side of the words, one rule cell.
    let budget = w.saturating_sub(6);

    let mut top: Vec<Span<'static>> = vec![Span::styled(g.tl.to_string(), rule)];
    let words = fit(edges.title, budget);
    if words.is_empty() {
        top.push(Span::styled(g.h.to_string().repeat(w - 2), rule));
    } else {
        let used: usize = super::spans_width(&words);
        top.push(Span::styled(format!("{} ", g.h), rule));
        top.extend(words);
        top.push(Span::styled(format!(" {}", g.h.to_string().repeat(w - 5 - used)), rule));
    }
    top.push(Span::styled(g.tr.to_string(), rule));

    let mut bottom: Vec<Span<'static>> = vec![Span::styled(g.bl.to_string(), rule)];
    let words = fit(edges.tail, budget);
    if words.is_empty() {
        bottom.push(Span::styled(g.h.to_string().repeat(w - 2), rule));
    } else {
        let used: usize = super::spans_width(&words);
        bottom.push(Span::styled(format!("{} ", g.h.to_string().repeat(w - 5 - used)), rule));
        bottom.extend(words);
        bottom.push(Span::styled(format!(" {}", g.h), rule));
    }
    bottom.push(Span::styled(g.br.to_string(), rule));

    f.render_widget(
        Paragraph::new(Line::from(top)),
        Rect { x: area.x, y: area.y, width: area.width, height: 1 },
    );
    f.render_widget(
        Paragraph::new(Line::from(bottom)),
        Rect { x: area.x, y: area.y + area.height - 1, width: area.width, height: 1 },
    );
    let side: Vec<Line<'static>> =
        (0..area.height - 2).map(|_| Line::from(Span::styled(g.v.to_string(), rule))).collect();
    f.render_widget(
        Paragraph::new(side.clone()),
        Rect { x: area.x, y: area.y + 1, width: 1, height: area.height - 2 },
    );
    f.render_widget(
        Paragraph::new(side),
        Rect { x: area.x + area.width - 1, y: area.y + 1, width: 1, height: area.height - 2 },
    );
    Rect { x: area.x + 1, y: area.y + 1, width: area.width - 2, height: area.height - 2 }
}

/// The spans that fit in `budget` cells, in order; the first that does not
/// is cut to the room left and ends the run.
fn fit(spans: Vec<Span<'static>>, budget: usize) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut used = 0usize;
    for s in spans {
        let w = s.content.width();
        if used + w <= budget {
            used += w;
            out.push(s);
            continue;
        }
        let room = budget.saturating_sub(used);
        if room > 0 {
            out.push(Span::styled(truncate(&s.content, room), s.style));
        }
        break;
    }
    out
}

/// One row of a framed selectable list — what the menu, the settings and
/// notifications lists, the theme picker, the archived list, the links list
/// and the External drawer differ in, and nothing else.
pub(super) struct ListRow {
    /// The cells before the head: the menu's suggestion mark, or spaces.
    /// Drawn a step quieter than the head unless the row is selected, so a
    /// marked row reads as a label with a mark, never as a bulleted list.
    pub lead: String,
    /// The lead's own ink where it is a mark that means something (a pull
    /// request's state, T-759), on every row, the cursor's too; `None`
    /// draws it as above.
    pub lead_ink: Option<Style>,
    pub head: String,
    /// What sits at the right edge, dim — a key, a ground word — or `""`.
    pub right: String,
    /// A dim line under the head. A list is two lines a row when any row
    /// carries one, and the selected row's detail marquee-reveals when it
    /// overflows.
    pub detail: Option<String>,
    /// A subtitle over the rows under it (T-610): one dim line, never the
    /// cursor's — a caller keeps its cursor over its own rows and passes
    /// `idx` already past every heading above it.
    pub heading: bool,
}

/// A centred framed list: `name` in the top edge, `scope`'s keys in the
/// bottom one, one selected row. Nothing to draw when `rows` is empty.
/// A list dialog, sized to its rows up to the screen and scrolled past
/// that (T-437): the window keeps the cursor at its middle once the list
/// outgrows it, so both directions move smoothly with no offset to keep.
/// `count` puts the row count in the title (`ARCHIVED ∙ 3`); a list that
/// overflows shows the position instead (`EXTERNAL ∙ 12/459`), counted
/// or not — a menu on a short terminal scrolls too.
pub(super) fn list(
    f: &mut Frame,
    app: &App,
    name: &str,
    count: bool,
    scope: Scope,
    idx: usize,
    rows: &[ListRow],
) {
    list_rows(f, app, name, count, scope, idx, (rows, None));
}

fn list_rows(
    f: &mut Frame,
    app: &App,
    name: &str,
    count: bool,
    scope: Scope,
    idx: usize,
    (rows, summary): (&[ListRow], Option<&crate::app::TicketSummary>),
) {
    let theme = &app.theme;
    if rows.is_empty() {
        return;
    }
    let idx = idx.min(rows.len() - 1);
    let tall = rows.iter().any(|r| r.detail.is_some());
    let per = if tall { 2 } else { 1 };
    let height = |r: &ListRow| if r.heading { 1 } else { per };
    let wanted = u16::try_from(rows.iter().map(height).sum::<usize>()).unwrap_or(u16::MAX);
    // The links and the summary are about the cursor's card (T-817).
    let mut area = if matches!(scope, Scope::Links | Scope::Summary) {
        placed(app, f.area(), wanted, MAX_W)
    } else {
        centred(f.area(), wanted, MAX_W)
    };
    // The row above the footer stays the frame's (`whole_row`): a list as
    // tall as the screen gives it up, and scrolls one row sooner.
    let whole_y = f.area().bottom().saturating_sub(2);
    area.height = area.height.min(whole_y.saturating_sub(area.y)).max(3);
    let room = usize::from(area.height.saturating_sub(2));
    let heights: Vec<usize> = rows.iter().map(height).collect();
    let (first, last) = window(&heights, idx, room);
    // The count is of the rows a cursor can stand on: a heading is a label.
    let selectable = rows.iter().filter(|r| !r.heading).count();
    let name = if last - first < rows.len() {
        format!("{name} ∙ {}/{selectable}", rows[..=idx].iter().filter(|r| !r.heading).count())
    } else if count {
        format!("{name} ∙ {selectable}")
    } else {
        name.to_string()
    };
    let inner_w = area.width.saturating_sub(2) as usize;
    let mut budget = inner_w.saturating_sub(4);
    let mut tail = Vec::new();
    if let Some(child) = summary.and_then(|s| s.rows[idx].child.as_ref()) {
        let state = mesimon_core::text::scrub_cells(child.state(), false);
        let label = format!("automatic {}  ", truncate(&state, budget.saturating_sub(44)));
        budget = budget.saturating_sub(label.width());
        tail.push(Span::styled(label, theme.dim2()));
    }
    tail.extend(keys(app, scope, &theme.rest, budget));
    let inner =
        frame(f, app, area, None, &theme.rest, Edges { title: title(&theme.rest, name), tail });
    if matches!(scope, Scope::Links | Scope::Summary) {
        notch(f, app, area);
    }
    if let (Some(s), crate::app::Mode::Summary { ticket, .. }) = (summary, &app.mode) {
        app.tip_area.replace(super::TipArea::summary(inner, *ticket, s));
    }
    // The right edge keeps one cell of margin after it.
    let edge = |row: &ListRow| if row.right.is_empty() { 0 } else { row.right.width() + 1 };
    // The cursor's row, whole, cut or not, as the board's row names the
    // cursor card: its head, and in a two-line list its detail after it.
    let cursor = &rows[idx];
    match cursor.detail.as_deref().filter(|d| tall && !d.is_empty()) {
        Some(d) => whole_row(f, app, whole_y, &format!("{} ∙ {d}", cursor.head), false),
        None => whole_row(f, app, whole_y, &cursor.head, true),
    }
    let mut lines: Vec<Line<'static>> = Vec::new();
    // Each drawn row is the mouse's to pick (T-716), by the cursor's own
    // count: the rows a cursor can stand on, headings skipped.
    let mut hits = app.hits.borrow_mut();
    let mut ordinal = rows[..first].iter().filter(|r| !r.heading).count();
    for (i, row) in rows.iter().enumerate().take(last).skip(first) {
        if !row.heading {
            let y = inner.y + lines.len() as u16;
            let h = (per as u16).min(inner.bottom().saturating_sub(y));
            hits.record(Rect { y, height: h, ..inner }, crate::mouse::Target::Row(ordinal));
            ordinal += 1;
        }
        if row.heading {
            // One cell in, its rows three: the indent is the group, the
            // way the sharing dialog's headings read.
            let head = truncate(&row.head, inner_w.saturating_sub(2));
            let pad = inner_w.saturating_sub(1 + head.width());
            lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(head, theme.dim3()),
                Span::raw(" ".repeat(pad)),
            ]));
            continue;
        }
        let selected = i == idx;
        let style = if selected {
            theme.selected_row().fg(theme.sel.base).add_modifier(Modifier::BOLD)
        } else {
            theme.base()
        };
        let row_style = if selected { theme.selected_row() } else { Style::default() };
        let lead_style = row.lead_ink.unwrap_or(if selected { style } else { theme.dim3() });
        let edge = edge(row);
        // The cursor's head reveals what a cut hides, the board card
        // title's way (T-702); a two-line list reveals its detail instead,
        // since the two would share one clock.
        let budget = inner_w.saturating_sub(row.lead.width() + edge);
        if let Some(child) = summary
            .and_then(|s| super::card::child_row(s, &s.rows[i], theme.glyph_tier(), budget, style))
        {
            let mut spans = vec![Span::raw(" ")];
            spans.extend(child);
            spans.push(Span::raw(" ".repeat(inner_w.saturating_sub(super::spans_width(&spans)))));
            lines.push(Line::from(spans).style(row_style));
            continue;
        }
        let head = if selected && !tall {
            reveal(app, &row.head, budget)
        } else {
            truncate(&row.head, budget)
        };
        let pad = inner_w.saturating_sub(row.lead.width() + head.width() + edge);
        let mut spans = vec![
            Span::styled(row.lead.clone(), lead_style),
            Span::styled(head, style),
            Span::raw(" ".repeat(pad)),
        ];
        if edge > 0 {
            spans.push(Span::styled(row.right.clone(), theme.dim2()));
            spans.push(Span::raw(" "));
        }
        lines.push(Line::from(spans).style(row_style));
        if tall {
            let detail = row.detail.as_deref().unwrap_or("");
            let budget = inner_w.saturating_sub(6);
            let body =
                if selected { reveal(app, detail, budget) } else { truncate(detail, budget) };
            let text = format!("     {body}");
            let pad = inner_w.saturating_sub(text.width());
            lines.push(
                Line::from(vec![Span::styled(text, theme.dim3()), Span::raw(" ".repeat(pad))])
                    .style(row_style),
            );
        }
    }
    f.render_widget(Paragraph::new(lines), inner);
}

/// The rows `[first, last)` a list shows in `room` lines with the cursor on
/// `idx`, each row `heights[i]` lines tall: the cursor's row, about half the
/// room above it, the rest below, and above again where the list ends
/// first. With every row one height this is plain row arithmetic; a heading
/// (T-610) is one line in a list of two, and a pull request whose title
/// wraps (T-805) is as tall as its title.
pub(super) fn window(heights: &[usize], idx: usize, room: usize) -> (usize, usize) {
    let (mut first, mut last, mut used) = (idx, idx + 1, heights[idx]);
    while first > 0 && used + heights[first - 1] <= room / 2 + heights[idx] {
        first -= 1;
        used += heights[first];
    }
    while last < heights.len() && used + heights[last] <= room {
        used += heights[last];
        last += 1;
    }
    while first > 0 && used + heights[first - 1] <= room {
        first -= 1;
        used += heights[first];
    }
    (first, last)
}

/// The cursor row's words in full across the row above the footer (T-741),
/// the board's hover row's place and its register (`chrome::hover_line`):
/// a dialog is at most `MAX_W` wide and the frame is the terminal's, so a
/// checklist item or a link the row cut reads whole without waiting on the
/// marquee. Past even that width a one-line list's head reveals on the
/// row's own clock (`scroll`); a head and detail together are cut, since
/// two reveals keyed on different words would reset that clock each frame.
pub(super) fn whole_row(f: &mut Frame, app: &App, y: u16, text: &str, scroll: bool) {
    if text.trim().is_empty() {
        return;
    }
    let screen = f.area();
    let rect = Rect { x: screen.x, y, width: screen.width, height: 1 };
    f.render_widget(Clear, rect);
    if let Some(bg) = app.theme.bg {
        f.render_widget(Block::default().style(Style::default().bg(bg)), rect);
    }
    // One cell of page padding at each edge, the advisory row's inset.
    let room = (screen.width as usize).saturating_sub(2);
    let words = if scroll { reveal(app, text, room) } else { truncate(text, room) };
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(format!(" {words}"), app.theme.dim1()))),
        rect,
    );
}

/// The selected row's detail (or, in a one-line list, its head),
/// marquee-revealed when it overflows `budget` — the board card title's clock, its reveal and its one pass. A menu
/// row's detail is where a preference says what it will do, so `~` was
/// cutting the half that matters. The clock is keyed on the words
/// themselves: a toggle that rewrites its own detail restarts the reveal,
/// and a list that reorders under the cursor cannot carry a half-scrolled
/// clock onto somebody else's words.
pub(super) fn reveal(app: &App, detail: &str, budget: usize) -> String {
    let overflow = detail.width().saturating_sub(budget);
    if overflow == 0 {
        return truncate(detail, budget);
    }
    let key = crate::text::hash64(detail);
    let ms = match app.menu_marquee.get() {
        Some((k, epoch)) if k == key => epoch.elapsed().as_millis() as u64,
        _ => {
            app.menu_marquee.set(Some((key, std::time::Instant::now())));
            0
        }
    };
    let scroll = marquee_offset(ms, overflow);
    if scroll > 0 {
        marquee_window(detail, budget, scroll)
    } else {
        truncate(detail, budget)
    }
}

/// The archived-tickets dialog: restore or open.
pub(super) fn draw_archived(f: &mut Frame, app: &App, idx: usize) {
    let archived = app.board.archived_tickets();
    let now = mesimon_core::clock::now_ms();
    let rows: Vec<ListRow> = archived
        .iter()
        .map(|t| {
            // A snoozed ticket says when it comes back; a plain archive says
            // how long it has been gone. Unparsable stamps show nothing.
            let age = match t.snooze_until_secs() {
                Some(until) => format!("wakes {}", crate::text::until_word(now, until * 1000)),
                None => t
                    .archived
                    .as_ref()
                    .and_then(|a| mesimon_core::board::stamp_secs(&a.at))
                    .map(|secs| crate::text::age_slot(now, secs * 1000, false))
                    .unwrap_or_default(),
            };
            ListRow {
                lead: " ".into(),
                lead_ink: None,
                head: format!(
                    "{}  {} ∙ {} ∙ {}",
                    t.short_key,
                    truncate(&t.title, 28),
                    t.column,
                    age
                ),
                right: String::new(),
                detail: None,
                heading: false,
            }
        })
        .collect();
    list(f, app, "ARCHIVED", true, Scope::Archived, idx, &rows);
}

/// The links dialog (T-256): what the ticket's notes point at, one row per
/// target — the kind word, then the markdown label if the note gave one,
/// then the target as written (a ticket row names the ticket). Enter opens,
/// `c` copies, and a row that will not fit is cut with `~`, never wrapped;
/// the cursor's row scrolls the rest into view, as a card title does.
pub(super) fn draw_links(
    f: &mut Frame,
    app: &App,
    ticket: ulid::Ulid,
    links: &[crate::app::TicketLink],
    idx: usize,
) {
    let key = app.board.ticket(ticket).map(|t| t.short_key.clone()).unwrap_or_default();
    // The first column: a ticket's key in place of its kind (T-820), every
    // row padded to the widest so the bodies stand in one column.
    let lead = |l: &crate::app::TicketLink| match l.target {
        crate::app::LinkTarget::Ticket(_) => l.text.clone(),
        _ => l.kind().to_string(),
    };
    let width = links.iter().map(|l| lead(l).width()).max().unwrap_or(0);
    let rows: Vec<ListRow> = links
        .iter()
        .map(|l| {
            let body = match (&l.target, &l.label) {
                (crate::app::LinkTarget::Ticket(id), _) => {
                    let title = app.board.ticket(*id).map(|t| t.title.as_str()).unwrap_or("");
                    title.to_string()
                }
                (crate::app::LinkTarget::Attachment { ticket, attachment }, label) => {
                    let label = label.as_deref().unwrap_or("Picture");
                    let available = app.board.ticket(*ticket).is_some_and(|t| {
                        let dir = app
                            .repo_root
                            .join(".mesimon/board/tickets")
                            .join(&t.short_key)
                            .join("attachments");
                        mesimon_core::attachment::PICTURE_EXTENSIONS
                            .iter()
                            .any(|ext| dir.join(format!("{attachment}.{ext}")).is_file())
                    });
                    if available {
                        format!("[{label}]")
                    } else {
                        format!("[{label}] ∙ image unavailable on this machine")
                    }
                }
                (_, Some(label)) => format!("{label} ∙ {}", l.text),
                (_, None) => l.text.clone(),
            };
            ListRow {
                lead: " ".into(),
                lead_ink: None,
                head: format!(
                    "{:<width$} {}",
                    lead(l),
                    crate::text::one_line(&mesimon_core::text::scrub_cells(&body, true))
                ),
                right: String::new(),
                detail: None,
                heading: false,
            }
        })
        .collect();
    list(f, app, &format!("LINKS ∙ {key}"), true, Scope::Links, idx, &rows);
}

/// The summary dialog (T-696): one row per box of the ticket's `Summary`
/// sections, in the card's own marks. Read off the cache each frame, so a tick shows on
/// the frame it lands; `idx` is clamped to the rows there are.
pub(super) fn draw_summary(f: &mut Frame, app: &App, ticket: ulid::Ulid, idx: usize) {
    let key = app.board.ticket(ticket).map(|t| t.short_key.clone()).unwrap_or_default();
    let Some(s) = app.ticket_summary(ticket) else {
        return;
    };
    let tier = app.theme.glyph_tier();
    let rows: Vec<ListRow> = s
        .rows
        .iter()
        .map(|r| {
            let words = mesimon_core::text::scrub_cells(&crate::rich::plain_inline(&r.text), false);
            let words = crate::text::one_line(&words);
            let head = format!("{} {words}", super::card::box_mark(tier, Some(r.done)));
            ListRow {
                lead: " ".into(),
                lead_ink: None,
                head,
                right: String::new(),
                detail: None,
                heading: false,
            }
        })
        .collect();
    let idx = idx.min(rows.len().saturating_sub(1));
    list_rows(f, app, &format!("SUMMARY ∙ {key}"), true, Scope::Summary, idx, (&rows, Some(&s)));
}

/// The merge dialog (T-431). Two rows under a `MERGE ∙ T-n` title: what the
/// next `m` does and the reason to stay on this page, with the keys in the
/// bottom edge from the `MergeChord` scope — which go quiet while the merge
/// runs, when the working spinner in front of the first row is the one thing
/// moving. The same frame every stage, so a merge landing turns the words
/// over in place instead of closing the dialog under the reader.
pub(super) fn draw_merge(f: &mut Frame, app: &App, d: &crate::app::MergeDialog) {
    let theme = &app.theme;
    let key = app.board.ticket(d.ticket).map(|t| t.short_key.clone()).unwrap_or_default();
    let rows = app.merge_dialog_rows();
    if rows.is_empty() {
        return;
    }
    let area = placed(app, f.area(), rows.len() as u16, MAX_W);
    let inner_w = area.width.saturating_sub(2) as usize;
    let inner = frame(
        f,
        app,
        area,
        None,
        &theme.rest,
        Edges {
            title: title(&theme.rest, format!("MERGE ∙ {key}")),
            tail: keys(app, Scope::MergeChord, &theme.rest, inner_w.saturating_sub(4)),
        },
    );
    notch(f, app, area);
    let lead = if d.running.is_some() {
        format!(" {} ", crate::glyphs::spinner(theme.glyph_tier(), app.spin_frame()))
    } else {
        " ".to_string()
    };
    let lines: Vec<Line<'static>> = rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let (head, style) = if i == 0 {
                (lead.clone(), theme.calm_text())
            } else {
                (" ".to_string(), theme.dim2())
            };
            let body = truncate(row, inner_w.saturating_sub(head.width() + 1));
            Line::from(vec![Span::styled(head, theme.calm_text()), Span::styled(body, style)])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}

pub(super) fn draw_failure(f: &mut Frame, app: &App, d: &crate::app::Failure) {
    use crate::app::FailureState;
    use mesimon_core::text::scrub_cells;
    let theme = &app.theme;
    let (words, hints) = match d.state {
        FailureState::Fixing { words, .. } => (words, ""),
        FailureState::Failed => (
            d.message,
            match d.actions.len() {
                0 => "esc close",
                1 => "enter select   esc close",
                _ => "tab switch   enter select   esc close",
            },
        ),
    };
    let area = centred(f.area(), 5, MAX_W);
    let inner = frame(
        f,
        app,
        area,
        None,
        &theme.rest,
        Edges {
            title: vec![],
            tail: if hints.is_empty() { vec![] } else { vec![Span::styled(hints, theme.dim1())] },
        },
    );
    let w = inner.width.saturating_sub(2) as usize;
    let line = |s: &str| format!("  {}", truncate(&scrub_cells(s, false), w));
    let mut rows = vec![Line::styled(line(words), theme.base().add_modifier(Modifier::BOLD))];
    if matches!(d.state, FailureState::Failed) {
        rows.extend(d.details.iter().take(2).map(|s| Line::styled(line(s), theme.dim2())));
        let mut x = inner.x + 2;
        for (i, (label, _)) in d.actions.iter().enumerate() {
            let text = format!(" {} ", truncate(label, (w / 2).saturating_sub(3)));
            let rect = Rect::new(x, inner.bottom().saturating_sub(1), text.width() as u16, 1);
            let style = if i == d.selected {
                theme.selected_row().fg(theme.sel.base)
            } else {
                theme.base()
            };
            f.render_widget(Paragraph::new(text).style(style), rect);
            app.hits.borrow_mut().record(rect, crate::mouse::Target::Row(i));
            x = rect.right() + 1;
        }
    }
    let offset = if rows.len() == 1 && (d.actions.is_empty() || hints.is_empty()) { 2 } else { 1 };
    f.render_widget(Paragraph::new(rows), Rect { y: inner.y + offset, height: 3, ..inner });
}

pub(super) fn draw_sleep_confirm(f: &mut Frame, app: &App, messages: usize, agents: usize) {
    let theme = &app.theme;
    let area = centred(f.area(), 2, 54);
    let inner = frame(
        f,
        app,
        area,
        None,
        &theme.rest,
        Edges {
            title: title(&theme.rest, if agents > 1 { "PARK AGENTS" } else { "PARK AGENT" }),
            tail: keys(
                app,
                Scope::SleepConfirm,
                &theme.rest,
                area.width.saturating_sub(6) as usize,
            ),
        },
    );
    let waiting = match (messages, agents) {
        (1, _) => " A message is waiting for this agent.".into(),
        (_, 1) => format!(" {messages} messages are waiting for this agent."),
        _ => format!(" {messages} messages are waiting for these agents."),
    };
    let consequence = if agents > 1 {
        " They will be discarded if you park the agents."
    } else if messages == 1 {
        " It will be discarded if you park the agent."
    } else {
        " They will be discarded if you park the agent."
    };
    f.render_widget(
        Paragraph::new(vec![Line::from(waiting), Line::from(consequence)]).style(theme.calm_text()),
        inner,
    );
}

pub(super) fn draw_delete_note(f: &mut Frame, app: &App, name: &str) {
    let theme = &app.theme;
    let name = mesimon_core::text::scrub_cells(name, false);
    let lead = format!(" {} \"", keymap::NOTE_DELETE_PROMPT);
    let width = (lead.width() + name.width() + 2).clamp(42, MAX_W as usize);
    let area = centred(f.area(), 1, width as u16);
    let inner = frame(
        f,
        app,
        area,
        None,
        &theme.rest,
        Edges {
            title: title(&theme.rest, "DELETE NOTE"),
            tail: vec![Span::styled(keymap::NOTE_DELETE_CANCEL, theme.dim1())],
        },
    );
    let name = truncate(&name, (inner.width as usize).saturating_sub(lead.width() + 2));
    f.render_widget(Paragraph::new(format!("{lead}{name}\"")).style(theme.calm_text()), inner);
}

/// The External drawer (19 §4): discovered foreign sessions, observe/resume.
/// While the daemon walks `~/.claude` (T-437) the title spins over the last
/// answer, and a first walk with nothing to show yet says so in the frame.
pub(super) fn draw_drawer(f: &mut Frame, app: &App, idx: usize) {
    let theme = &app.theme;
    let spinner = crate::glyphs::spinner(theme.glyph_tier(), app.spin_frame());
    if app.external.is_empty() {
        if !app.external_scanning {
            return;
        }
        let area = centred(f.area(), 1, MAX_W);
        let inner_w = area.width.saturating_sub(2) as usize;
        let inner = frame(
            f,
            app,
            area,
            None,
            &theme.rest,
            Edges {
                title: title(&theme.rest, "EXTERNAL"),
                tail: keys(app, Scope::Drawer, &theme.rest, inner_w.saturating_sub(4)),
            },
        );
        let line = Line::from(vec![
            Span::styled(format!(" {spinner} "), theme.calm_text()),
            Span::styled("scanning for sessions started outside mesimon", theme.dim2()),
        ]);
        f.render_widget(Paragraph::new(vec![line]), inner);
        return;
    }
    let name =
        if app.external_scanning { format!("EXTERNAL {spinner}") } else { "EXTERNAL".into() };
    let now = mesimon_core::clock::now_ms();
    let rows: Vec<ListRow> = app
        .external
        .iter()
        .map(|item| {
            let name = item.name.clone().unwrap_or_else(|| item.id.to_string()[..8].to_string());
            let mut badges = format!("  ∙ {}", item.provider.label());
            if item.running_elsewhere {
                badges.push_str("  ∙ running elsewhere");
            }
            ListRow {
                lead: " ".into(),
                lead_ink: None,
                head: format!(
                    "{}  {}{badges}",
                    truncate(&name, 24),
                    crate::text::age_slot(now, item.mtime_ms, false)
                ),
                right: String::new(),
                detail: Some(item.preview.clone().unwrap_or_default()),
                heading: false,
            }
        })
        .collect();
    list(f, app, &name, true, Scope::Drawer, idx, &rows);
}

/// Quiet the finished screen above the footer, including reversed alerts,
/// tag backgrounds and pane ink. Mono loses emphasis without using SGR 2.
pub(super) fn backdrop(buf: &mut ratatui::buffer::Buffer, app: &App) {
    // One pass per draw, even for stacked dialogs, side-by-side previews
    // and an editor still growing from its unframed card.
    if app.backdrop_drawn.replace(true) {
        return;
    }
    let area = buf.area;
    let theme = &app.theme;
    // Only the board has an anchor (T-817, T-1144) or a linked card
    // blinking out of the recess on the MOVE ghost's 400 ms cadence (T-820).
    let anchor = app.dialog_anchor();
    let flash = app
        .link_hovered()
        .and_then(|id| app.spots.borrow().card(id).map(|card| card.rect()))
        .filter(|_| crate::glyphs::lit(app.spin_frame(), 4));
    let mut ground = theme.tip_shadow().or(theme.bg).unwrap_or(Color::Reset);
    let ink = if theme.profile == Profile::TrueColor {
        // A tip's narrow shadow is faint on paper. Deepen it across the
        // screen so the light dialog still reads as the brightest surface.
        if theme.flavor.ground() == Ground::Light {
            ground = mix(theme.rest.base, ground, 0.14);
        }
        mix(theme.rest.base, ground, 0.28)
    } else {
        theme.rest.dim3
    };
    // Both colours of a half block are picture pixels. Keep their shading
    // within the same muted range, including solid blocks with equal colours.
    let pixel = |colour| {
        if colour == Color::Reset || Some(colour) == theme.bg || Some(colour) == theme.selected_bg {
            return ground;
        }
        if let Color::Rgb(r, g, b) = colour {
            let value = (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) / 255.0;
            let weight = if theme.flavor.ground() == Ground::Light { 1.0 - value } else { value };
            return mix(ink, ground, weight);
        }
        ink
    };
    // So are a character and the mascot's cell it is written on (T-2165).
    let mascot = app.mascot.borrow().as_ref().map(|d| d.rect);
    let bare = [Some(Color::Reset), theme.bg, theme.selected_bg];
    for y in area.y..area.bottom().saturating_sub(1) {
        for x in area.x..area.right() {
            let at = (x, y).into();
            if anchor.is_some_and(|r| r.contains(at)) || flash.is_some_and(|r| r.contains(at)) {
                continue;
            }
            let cell = &mut buf[(x, y)];
            cell.modifier &= Modifier::HIDDEN;
            cell.underline_color = Color::Reset;
            let written = mascot.is_some_and(|r| r.contains(at)) && !bare.contains(&Some(cell.bg));
            if matches!(cell.symbol(), "▀" | "▄" | "█") || written {
                cell.fg = pixel(cell.fg);
                cell.bg = pixel(cell.bg);
                continue;
            }
            // Keep concealed terminal text concealed.
            let concealed = cell.fg != Color::Reset && cell.fg == cell.bg;
            cell.fg = if concealed { ground } else { ink };
            cell.bg = ground;
            if concealed && ground == Color::Reset {
                // Default ink and default paper are different colours.
                cell.modifier.insert(Modifier::HIDDEN);
            }
        }
    }
}

/// Both the ticket page and the card keep their saved title behind this field.
pub(super) fn draw_rename(
    f: &mut Frame,
    app: &App,
    id: ulid::Ulid,
    buffer: &crate::text::EditBuffer,
) {
    use mesimon_core::text::scrub_cells;

    let theme = &app.theme;
    let screen = f.area();
    let area = centred(screen, 3, MAX_W);
    // On dark grounds lift the frame and inset the field. On light grounds
    // the page is already the brighter surface. Keep the terminal's own
    // selection treatment where the theme has no pair of painted grounds.
    let (surface, rim, field_style, field_ink) =
        match (theme.flavor.ground(), theme.bg, theme.selected_bg) {
            (Ground::Dark, Some(bg), Some(raised)) => {
                (Some(raised), theme.sel, Style::default().bg(bg), theme.rest)
            }
            _ => (theme.bg, theme.rest, theme.selected_row(), theme.sel),
        };
    let ink = Ramp { base: rim.base, dim1: rim.base, dim2: rim.dim1, dim3: rim.dim1 };
    let name = match app.board.ticket(id) {
        Some(t) => format!("RENAME TICKET ∙ {}", t.short_key),
        None => "RENAME TICKET".into(),
    };
    let inner = frame(
        f,
        app,
        area,
        surface,
        &ink,
        Edges {
            title: title(&ink, name),
            tail: keys(app, Scope::Input, &ink, area.width.saturating_sub(6) as usize),
        },
    );
    let row = Rect { y: inner.y + inner.height / 2, height: 1, ..inner };
    let lead = "  Title  ";
    let field = Rect {
        x: row.x + lead.len() as u16,
        width: row.width.saturating_sub(lead.len() as u16 + 1),
        ..row
    };
    let (shown, cx) = crate::text::edit_window(
        &scrub_cells(buffer.as_str(), false),
        scrub_cells(&buffer.as_str()[..buffer.cursor()], false).width(),
        field.width.saturating_sub(1) as usize,
    );
    let line = Line::from(vec![
        Span::styled(lead, Style::default().fg(field_ink.dim1)),
        Span::styled(shown, Style::default().fg(field_ink.base).add_modifier(Modifier::BOLD)),
    ]);
    f.render_widget(Paragraph::new(line).style(field_style), row);
    let at = (field.x + cx, field.y);
    f.set_cursor_position(at);
    super::field_spot(app, field, at);
}

/// The fourth row stays put across edits, failures and the detached write.
pub(super) fn draw_duplicate(f: &mut Frame, app: &App, d: &crate::app::duplicate::Dialog) {
    use crate::app::duplicate::Row;
    use crate::mouse::Target;
    use mesimon_core::text::scrub_cells;

    let theme = &app.theme;
    let tier = theme.glyph_tier();
    let source = app.board.ticket(d.ticket);
    let key = source.map(|t| t.short_key.as_str()).unwrap_or_default();
    let area = placed(app, f.area(), 4, MAX_W);
    let tail = if d.copying {
        let spin = crate::glyphs::spinner(tier, app.spin_frame());
        vec![Span::styled(format!("{spin} Copying…"), theme.calm_text())]
    } else {
        keys(app, Scope::Duplicate, &theme.rest, area.width.saturating_sub(6) as usize)
    };
    let inner = frame(
        f,
        app,
        area,
        None,
        &theme.rest,
        Edges { title: title(&theme.rest, format!("DUPLICATE ∙ {key}")), tail },
    );
    notch(f, app, area);
    let w = inner.width as usize;
    let error = d.error.as_deref().or(if d.worktree { d.unavailable.as_deref() } else { None });
    let notes = if source.is_some_and(|t| t.notes.is_empty()) {
        "No notes. Include saved attachments."
    } else if w < 56 {
        "Description, notes and attachments"
    } else {
        "Description, other notes and attachments"
    };
    let worktree = match (&d.unavailable, d.worktree) {
        (_, true) if w < 57 => "Copy commits, including unmerged work".into(),
        (_, true) => "Copy commits only, including unmerged work".into(),
        (Some(why), false) => format!("Unavailable ∙ {why}"),
        _ => "Start from the usual base".into(),
    };
    for (i, row) in [Row::Name, Row::Notes, Row::Worktree].into_iter().enumerate() {
        let y = inner.y + i as u16;
        if y >= inner.bottom() {
            return;
        }
        let rect = Rect { y, height: 1, ..inner };
        let disabled = row == Row::Worktree && d.unavailable.is_some() && !d.worktree;
        let focused = row == d.focus;
        let style = if focused {
            theme.selected_row().fg(theme.sel.base).add_modifier(Modifier::BOLD)
        } else if disabled {
            theme.dim2()
        } else {
            theme.calm_text()
        };
        if !d.copying && !disabled {
            app.hits.borrow_mut().record(rect, Target::Row(i));
        }
        let line = if row == Row::Name {
            let prefix = " Name      ";
            let (shown, cx) = crate::text::edit_window(
                &scrub_cells(d.title.as_str(), false),
                d.title.width_before_cursor(),
                w.saturating_sub(prefix.len() + 2),
            );
            if !d.copying && w > prefix.len() + 1 {
                let x = rect.x + prefix.len() as u16;
                let at = (x + cx, y);
                super::field_spot(app, Rect { x, width: rect.right() - x, ..rect }, at);
                if focused {
                    f.set_cursor_position(at);
                }
            }
            Line::raw(format!("{prefix}{shown}"))
        } else {
            let (name, checked, words) = if row == Row::Notes {
                ("Notes", d.notes, notes)
            } else {
                ("Worktree", d.worktree, worktree.as_str())
            };
            let label = format!(" {} {name:9}", super::card::box_mark(tier, Some(checked)));
            let detail = if row == Row::Worktree && checked { error } else { None };
            let ink = if detail.is_some() {
                theme.err_text()
            } else if focused {
                style
            } else {
                theme.dim2()
            };
            let words = scrub_cells(detail.unwrap_or(words), false);
            let budget = w.saturating_sub(label.width() + 1);
            let words = if detail.is_some() || disabled {
                reveal(app, &words, budget)
            } else {
                truncate(&words, budget)
            };
            Line::from(vec![Span::raw(label), Span::styled(words, ink)])
        };
        f.render_widget(Paragraph::new(line).style(style), rect);
    }
    if inner.height >= 4 {
        let (words, ink) = if d.worktree {
            (format!("Uncommitted edits and new files stay on {key}."), theme.dim1())
        } else if let Some(message) = error {
            (scrub_cells(message, false), theme.err_text())
        } else {
            return;
        };
        let words = reveal(app, &words, w.saturating_sub(2));
        f.render_widget(
            Paragraph::new(format!(" {words}")).style(ink),
            Rect { y: inner.y + 3, height: 1, ..inner },
        );
    }
}
