//! Header, footer and the advisory row. Footer copy follows the author's
//! dogfood direction: suggestions over an exhaustive shortcut dump. Separator
//! is `∙` U+2219 everywhere — `·` U+00B7 is EAW-Ambiguous and banned (06 §4.1).
//!
//! T-158 (2026-09-03): the header opens with a CHIP naming the screen
//! (`BOARD`, `TICKET`, `DIFF`, `NOTE`) and the footer is a painted band whose
//! keys are set apart from their words, with the app-level keys (`esc menu`,
//! `? keys`) in a right-hand cluster of their own. A hint lives in ONE place:
//! a dialog's keys are in its frame, so the footer under an open dialog
//! carries only its mode chip and the right cluster.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use unicode_width::UnicodeWidthStr;

use mesimon_core::keymap::{self, Binding, Ctx, HeaderChip, Scope};

use crate::app::{App, InputPurpose, Mode, Screen};
use crate::text::truncate;
use crate::theme::Ramp;

/// The breadcrumb — one component on every screen (author 2026-08-30):
/// `mesimon › project` with the project bold, and the needs-you `!N` beside
/// the project when anything waits. In `ink`'s ramp, so it reads on the
/// page ground and on a band alike.
fn location(app: &App, ink: &Ramp) -> Vec<Span<'static>> {
    let theme = &app.theme;
    let repo = app.board_name();
    let sep = format!(" {} ", crate::glyphs::crumb(theme.glyph_tier()));
    vec![
        Span::styled("mesimon".to_string(), Style::default().fg(ink.dim2)),
        Span::styled(sep, Style::default().fg(ink.dim3)),
        Span::styled(repo, Style::default().fg(ink.base).add_modifier(Modifier::BOLD)),
    ]
}

pub(super) fn breadcrumb(app: &App, ink: &Ramp) -> Vec<Span<'static>> {
    let mut spans = location(app, ink);
    spans.extend(attention_mark(app));
    spans
}

/// What a ticket page's title keeps before the warnings' chip takes a
/// longer form, and the widest that chip grows there.
const TICKET_TITLE_FLOOR: usize = 28;
const TICKET_WARNING_MAX: usize = 34;
/// Its shortest form with its cell of space, `△12`: kept whatever the
/// title wants, as the needs-you count is.
const TICKET_WARNING_MIN: usize = 4;

/// The standing warnings' chip as a header mark: a cell of space, then the
/// chip in its own ink. Empty with no warning, or no room for its
/// shortest form.
fn warning_mark(app: &App, room: usize) -> Vec<Span<'static>> {
    match app.warning_chip(room.saturating_sub(1)) {
        Some(chip) => vec![Span::raw(" "), Span::styled(chip, app.theme.warn_text())],
        None => Vec::new(),
    }
}

fn attention_mark(app: &App) -> Vec<Span<'static>> {
    let theme = &app.theme;
    let needs_you = app.board.needs_you_count_by(app.needs_here());
    let mut spans = Vec::new();
    if needs_you > 0 {
        // Inverted chip (06 §2.4b treatment): attn ground, attn_ink text.
        // Bare fg text vanished against dark terminal grounds inside tmux.
        spans.push(Span::raw(" ".to_string()));
        spans.push(Span::styled(
            format!(" !{needs_you} "),
            theme.attn_row().add_modifier(Modifier::BOLD),
        ));
    }
    spans
}

/// The word for the screen the frame is drawn on — the header's chip. The
/// ticket page's carries the ticket's KEY (T-233, 2026-09-05): `TICKET
/// (T-12)` — the key is how a ticket is named in a prompt, a note or a
/// commit, and the page's own title row spells only the title.
fn screen_word(app: &App) -> String {
    match (&app.screen, &app.mode) {
        // The note editor covers its screen whole; the composer's editor
        // and the ask room (T-380) are dialogs over the board and the board
        // is still the room.
        (_, Mode::Editor(ed)) if matches!(ed.purpose, crate::app::EditorPurpose::Hand { .. }) => {
            "HAND".into()
        }
        (_, Mode::Editor(ed)) if matches!(ed.purpose, crate::app::EditorPurpose::Helper { .. }) => {
            "HELPER".into()
        }
        (_, Mode::Editor(ed)) if !ed.composing() && !ed.asking() => "NOTE".into(),
        // The open hand on the whole screen (T-1931).
        (Screen::Ticket { .. }, Mode::Normal) if app.hand_full() => "HAND".into(),
        (Screen::Board, _) => "BOARD".into(),
        (Screen::Ticket { ticket, .. }, _) => match app.board.ticket(*ticket) {
            Some(t) => format!("TICKET ({})", t.short_key),
            None => "TICKET".into(),
        },
        (Screen::Diff, _) => "DIFF".into(),
        (Screen::Releases, _) => "RELEASES".into(),
    }
}

/// The chip: one bold word on the elevated surface, ` WORD `. The header's
/// is the only painted cell run on its row, which is what makes it read as
/// a label rather than a band.
fn chip(app: &App, word: &str) -> Span<'static> {
    let theme = &app.theme;
    let mut style = theme.selected_row().add_modifier(Modifier::BOLD);
    if theme.selected_bg.is_some() {
        style = style.fg(theme.sel.base);
    }
    Span::styled(format!(" {word} "), style)
}

/// THE header, for every screen: the screen chip, the breadcrumb, an
/// optional leaf (the ticket a diff or a note belongs to — context, not the
/// subject), and on the board the ticket count on the left and the standing
/// offer on the right. One row, on the page ground.
pub(super) fn draw_header(f: &mut Frame, area: Rect, app: &App, leaf: Option<&str>) {
    let theme = &app.theme;
    let ink = &theme.rest;
    let word = screen_word(app);
    let mut spans = vec![chip(app, &word), Span::raw("  ".to_string())];
    // A collected ticket's page says so for as long as it is (T-1579): the
    // chip names the ticket either way, and a status is gone at the next key.
    if let Screen::Ticket { ticket, .. } = &app.screen {
        if let Some(clause) = app.collected_clause(*ticket) {
            spans.push(Span::styled(clause, theme.dim2()));
            spans.push(Span::raw("   ".to_string()));
        }
    }
    let repo_at = spans.len() + 2;
    spans.extend(breadcrumb(app, ink));
    // Board contents, not process stats (author 2026-08-30): the count is
    // tickets on the board. Grace-band deletions are already out of
    // `board.tickets`; archived tickets stay in it but are off the board.
    // Only when cards fall back to lifetime costs for a narrower chosen
    // period (pending, rollover, refusal, older daemon), mark it plainly
    // so lifetime figures never read as the chosen period (T-2018 review).
    let count = (word == "BOARD").then(|| {
        let n = app.board.tickets.iter().filter(|t| !t.is_archived()).count();
        let noun = if n == 1 { "ticket" } else { "tickets" };
        format!("   {n} {noun}{}", if app.cost_fallback() { " ∙ all time" } else { "" })
    });
    // Keep room for attention (!N, already in `spans`), the ticket count, and
    // any fallback all-time mark by giving up the repository name's tail on a
    // narrow row (T-2018 review).
    if let Some(count) = &count {
        let over =
            (super::spans_width(&spans) + count.width() + 1).saturating_sub(area.width as usize);
        if let Some(repo) = spans.get_mut(repo_at).filter(|_| over > 0) {
            let keep = repo.content.width().saturating_sub(over).max(4);
            repo.content = truncate(&repo.content, keep).into();
        }
    }
    let mut awake = awake_mark(app);
    // Where the awake chip ends and Remote Control's mark begins.
    let awake_w = super::spans_width(&awake);
    awake.extend(remote_mark(app));
    // Other screens have no ticket counter; retain their breadcrumb marker.
    if word != "BOARD" {
        spans.append(&mut awake);
    }
    if word == "DIFF" && app.diff.as_ref().is_some_and(|d| d.is_checkout() || d.from_list.is_some())
    {
        spans.push(Span::styled(" ∙ your checkout", Style::default().fg(ink.dim2)));
    }
    if let Some(leaf) = leaf {
        let used: usize = super::spans_width(&spans);
        let sep = format!(" {} ", crate::glyphs::crumb(theme.glyph_tier()));
        spans.push(Span::styled(sep, Style::default().fg(ink.dim3)));
        let budget = (area.width as usize).saturating_sub(used + 4);
        spans.push(Span::styled(truncate(leaf, budget), Style::default().fg(ink.base)));
    }
    // The board's own facts and offer — on the board, not on a note editor
    // that happens to have been opened from it.
    if let Some(count) = count {
        // The checkout's own state (T-124) hangs off the breadcrumb — where
        // you are is also which branch — but it is FITTED last, into what the
        // offer leaves: the offer is the next thing to do, the branch is where
        // you already are. `git_at` is where it goes.
        let git_at = spans.len();
        // D33e: session count, RSS aggregate, PTY headroom — all grey. The one
        // saturated colour stays reserved for `needs you`.
        let r = &app.resources;
        spans.push(Span::styled(count, theme.dim2()));
        let awake_at = super::spans_width(&spans);
        let marks_w = super::spans_width(&awake);
        spans.append(&mut awake);
        // The board's merge workflow (T-811), the board's own fact, after
        // the marks every screen carries. Shortened below, whole, on a row
        // that cannot hold it.
        let flow_at = spans.len();
        let flow = workflow_mark(app, false);
        let mut flow_w = super::spans_width(&flow);
        let mut flow_n = flow.len();
        spans.extend(flow);
        // The boards this one reaches (T-733), after the workflow: their
        // count, or what words just did with one of them (T-878).
        // Dropped whole on a row that cannot hold them, before the workflow
        // word shortens, unless the header's cursor stands on them (T-905).
        let links_at = spans.len();
        let (links, link_offsets) = links_mark(app);
        let mut links_w = super::spans_width(&links);
        let links_n = links.len();
        spans.extend(links);
        // Asleep count cut from the header (author 2026-08-30): sleeping is
        // the quiet, correct condition — the card's own state word carries
        // it; the header only speaks when something is spendable (the offer)
        // or scarce. PTY headroom past 80% of the OS cap is a standing
        // warning, and the warnings' chip's since T-2177.
        if r.rss_measured > 0 {
            let gib = r.rss_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            spans.push(Span::styled(format!(" ∙ {gib:.1}GiB"), theme.dim2()));
        }
        // What the board is, on the left. What it offers, on the right.
        let mut used: usize = super::spans_width(&spans);
        if links_n > 0 && used + 1 > area.width as usize && !header_on(app, HeaderChip::Links) {
            spans.splice(links_at..links_at + links_n, []);
            used -= links_w;
            links_w = 0;
        }
        if flow_n > 0 && used + 1 > area.width as usize {
            let short = workflow_mark(app, true);
            let short_w = super::spans_width(&short);
            let short_n = short.len();
            used = used - flow_w + short_w;
            flow_w = short_w;
            spans.splice(flow_at..flow_at + flow_n, short);
            flow_n = short_n;
        }
        // Still over: drop the workflow chip whole rather than clipping it or
        // the ticket count at the right edge (T-2018 review).
        if flow_n > 0 && used + 1 > area.width as usize {
            spans.splice(flow_at..flow_at + flow_n, []);
            used -= flow_w;
            flow_w = 0;
        }
        // One cell of page padding at the right edge (06 §5.5), and never
        // less than a three-cell gap — a chip touching the state text reads
        // as part of it. Whatever is left is the chip's budget.
        let budget = (area.width as usize).saturating_sub(used + 4);
        let offer = suggestion_chip(app, budget);
        let offer_w: usize = super::spans_width(&offer);
        // The offer's cells and its gap are spoken for; the git clause takes
        // the rest, and gives its own parts up in order when that is tight.
        let reserved = if offer_w > 0 { offer_w + 4 } else { 1 };
        // The merge train had NO word here from 2026-09-04 (after one day of
        // ` ∙ train` and an hour of ` ∙ auto-merge`) until T-811: once a board
        // merged into main or through pull requests and never both (T-810),
        // the workflow became the board's, and the author asked to see which
        // one holds and when it acts. It is the marks' `workflow_mark`.
        let room = (area.width as usize).saturating_sub(used + reserved);
        let git = git_clause(app, room, header_on(app, HeaderChip::Git));
        let git_w: usize = super::spans_width(&git);
        let git_x = super::spans_width(&spans[..git_at]);
        spans.splice(git_at..git_at, git);
        // Each chip's cells, for the top row's `h`/`l` to step down onto the
        // column under the last one (T-681). The awake chip's leading space
        // is the gap, not the chip; everything spliced at `git_at` moved the
        // marks right by the clause.
        let marks_at = awake_at + git_w;
        let cells = [
            (HeaderChip::Git, git_x, git_w),
            (HeaderChip::Awake, marks_at + 1, awake_w.saturating_sub(1)),
            (HeaderChip::Remote, marks_at + awake_w, marks_w - awake_w),
            // The mark's ` ∙ ` is the gap, not the chip.
            (HeaderChip::Workflow, marks_at + marks_w + 3, flow_w.saturating_sub(3)),
            (HeaderChip::Links, marks_at + marks_w + flow_w + 3, links_w.saturating_sub(3)),
        ];
        app.spots.borrow_mut().chips.extend(
            cells
                .into_iter()
                .filter(|c| c.2 > 0)
                .map(|(chip, x, w)| (chip, area.x.saturating_add(x as u16), w as u16)),
        );
        // The boards' word, for the bolt to or from any of them (T-733).
        if links_w > 0 {
            let links_x = marks_at + marks_w + flow_w;
            app.spots.borrow_mut().links.extend(
                link_offsets.into_iter().map(|(name, off)| {
                    (name, area.x.saturating_add((links_x + off) as u16), area.y)
                }),
            );
        }
        // And the mouse's (T-716): a click steps onto the chip.
        for (chip, x, w) in cells.into_iter().filter(|c| c.2 > 0) {
            let x = area.x.saturating_add(x as u16);
            app.hits.borrow_mut().record(
                Rect { x, y: area.y, width: w as u16, height: 1 },
                crate::mouse::Target::Chip(chip),
            );
        }
        let used = used + git_w;
        if offer_w > 0 {
            let pad = (area.width as usize).saturating_sub(used + offer_w + 1);
            spans.push(Span::raw(" ".repeat(pad)));
            spans.extend(offer);
        }
    }
    // Needs-you lives in the breadcrumb's `!N` (07 §2.2's separate
    // `needs you N` word form superseded by the shared component).
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// The board header's cursor is on `chip`: the header has it, on the board.
fn header_on(app: &App, chip: HeaderChip) -> bool {
    app.header_focus && app.header_chip == chip && matches!(app.screen, Screen::Board)
}

/// A header chip under the cursor: the selected row's band and bold, its ink
/// kept on the ramp step it had (`lit` is `base`, otherwise `dim3`).
fn selected_chip(theme: &crate::theme::Theme, style: Style, lit: bool) -> Style {
    let style = style.patch(theme.selected_row()).add_modifier(Modifier::BOLD);
    if theme.selected_bg.is_some() {
        style.fg(if lit { theme.sel.base } else { theme.sel.dim3 })
    } else {
        style
    }
}

/// Remote Control's mark (T-641): ` ∙ remote` while this board is open to
/// paired browsers, and ` ∙ remote offline` while it is on but the relay is
/// not reached — a phone cannot see the board then. Off, nothing: the quiet
/// condition says nothing. It rides beside the awake mark on every screen,
/// because a board open to a phone is a fact about the board, not about the
/// page somebody sits on. Grey ramp only: reachable is `base`, unreachable
/// `dim3`, and `attn` stays needs-you's.
fn remote_mark(app: &App) -> Vec<Span<'static>> {
    if !app.control.enabled {
        return Vec::new();
    }
    let theme = &app.theme;
    let (word, mut style) = if app.control.connected {
        ("remote", theme.base())
    } else {
        ("remote offline", theme.dim3())
    };
    // A chip the header's cursor stands on (T-666), as the awake mark is.
    if header_on(app, HeaderChip::Remote) {
        style = selected_chip(theme, style, app.control.connected);
    }
    vec![Span::styled(" ∙ ".to_string(), theme.dim3()), Span::styled(word.to_string(), style)]
}

/// The board's merge workflow (T-811): ` ∙ train` while the merge train is
/// armed on a board that merges into main, ` ∙ pull requests` on one that
/// merges through them, and ` ∙ pull requests offline` while its forge is
/// not read — the advisory row keeps the sentence and the fix. A main board
/// with the train off says nothing, as Remote Control off says nothing.
/// `short` is the tight row's `PRs`.
///
/// For a beat after the workflow acts (`App::workflow_lit`) the word steps
/// up the grey ramp to `base`, then settles to `dim2`, or `dim3` offline:
/// `attn` stays needs-you's.
fn workflow_mark(app: &App, short: bool) -> Vec<Span<'static>> {
    use crate::app::WorkflowMark;
    let Some(mark) = app.workflow_mark() else {
        return Vec::new();
    };
    let theme = &app.theme;
    let word = match (mark, short) {
        (WorkflowMark::Train, _) => "merge train",
        (WorkflowMark::PullRequests, false) => "pull requests",
        (WorkflowMark::PullRequests, true) => "PRs",
        (WorkflowMark::Offline, false) => "pull requests offline",
        (WorkflowMark::Offline, true) => "PRs offline",
    };
    let lit = app.workflow_lit();
    let mut style = if lit {
        theme.base()
    } else if mark == WorkflowMark::Offline {
        theme.dim3()
    } else {
        theme.dim2()
    };
    if header_on(app, HeaderChip::Workflow) {
        style = selected_chip(theme, style, lit);
    }
    vec![Span::styled(" ∙ ".to_string(), theme.dim3()), Span::styled(word.to_string(), style)]
}

fn awake_mark(app: &App) -> Vec<Span<'static>> {
    let theme = &app.theme;
    let mut awake = Vec::new();
    // The preference reserves a fixed-width label; activity changes its text
    // and brightness. Focus preserves both geometry and the idle dimming.
    if app.awake_chip_present() {
        let lit = app.awake_chip_lit();
        let label = crate::glyphs::awake_label(theme.glyph_tier(), lit);
        let mut style = if lit { theme.base() } else { theme.dim3() };
        if header_on(app, HeaderChip::Awake) {
            style = selected_chip(theme, style, lit);
        }
        awake.push(Span::raw(" "));
        awake.push(Span::styled(label, style));
    }
    awake
}

/// Keep the status marks together after the breadcrumb, as on the original
/// ticket header. Only the crown's activity label is anchored to the right.
pub(super) fn ticket_header(
    f: &mut Frame,
    app: &App,
    area: Rect,
    ticket: &mesimon_core::board::Ticket,
    lead: usize,
) -> Rect {
    use crate::mouse::Target;
    let theme = &app.theme;
    f.buffer_mut()
        .set_style(area, Style::default().bg(theme.bg.unwrap_or(ratatui::style::Color::Reset)));
    let prefix = Line::from(vec![
        chip(app, &screen_word(app)),
        Span::styled("-", theme.selected_row().patch(theme.dim3())),
    ]);
    let start = area.x + (prefix.width() as u16).min(area.width);
    f.render_widget(Paragraph::new(prefix), area);
    let available = usize::from(area.right() - start).saturating_sub(1);
    let fixed = [
        (attention_mark(app), Target::NeedsYou),
        (awake_mark(app), Target::Chip(HeaderChip::Awake)),
        (remote_mark(app), Target::Chip(HeaderChip::Remote)),
    ];
    // The standing warnings' chip (T-2177): this page has no quota row, so
    // it sits with the marks, counted with them before the title and the
    // breadcrumb are fitted, in what the other three and a title's floor
    // leave: named on a wide page, the mark and a count on a narrow one.
    let fixed_w: usize = fixed.iter().map(|(spans, _)| super::spans_width(spans)).sum();
    let warn_room = available
        .saturating_sub(fixed_w + TICKET_TITLE_FLOOR + 1)
        .max(TICKET_WARNING_MIN.min(available.saturating_sub(fixed_w)));
    let [attention, awake, remote] = fixed;
    let marks = [
        attention,
        (warning_mark(app, warn_room.min(TICKET_WARNING_MAX)), Target::Warnings),
        awake,
        remote,
    ];
    let marks_w = marks.iter().map(|(spans, _)| super::spans_width(spans)).sum();
    let mut room = available.saturating_sub(marks_w);
    if let Some(label) = crate::strike::page_label(app, ticket.id, (app.now)()) {
        let budget = room.saturating_sub(2);
        if budget >= 2 {
            let label = label.fit(budget, lead + ticket.title.width() + 1);
            let at = crate::strike::page_label_at(area, &label);
            app.page_label_at.set(Some(at));
            let (x, _) = at;
            f.render_widget(
                Span::styled(&label, theme.crown_text()),
                Rect { x, width: label.width() as u16, ..area },
            );
            room -= label.width() + 2;
        }
    }
    let title_w = (lead + ticket.title.width() + 1).min(room);
    let mut middle = Vec::new();
    if let Some(clause) = app.collected_clause(ticket.id) {
        let clause = Span::styled(clause, theme.dim2());
        if title_w + clause.width() <= room {
            middle.push(clause);
        }
    }
    let crumb = location(app, &theme.rest);
    let gap = if middle.is_empty() { "" } else { "   " };
    if title_w + super::spans_width(&middle) + gap.len() + super::spans_width(&crumb) <= room {
        middle.push(Span::raw(gap));
        middle.extend(crumb);
    }
    // Keep the breadcrumb visible when it fits flush on a narrow header.
    if !middle.is_empty() && title_w + super::spans_width(&middle) < room {
        middle.insert(0, Span::raw(" "));
    }
    let middle_x = start + title_w as u16;
    let mut x = middle_x + super::spans_width(&middle) as u16;
    for (spans, target) in marks {
        x = x.saturating_add(super::spans_width(&spans) as u16);
        // The last span is the label; any leading span is its separator.
        if let Some(label) = spans.last() {
            let width = label.width() as u16;
            app.hits
                .borrow_mut()
                .record(Rect::new(x - width, area.y, width, 1).intersection(area), target);
        }
        middle.extend(spans);
    }
    f.render_widget(
        Paragraph::new(Line::from(middle)),
        Rect { x: middle_x, width: area.right() - middle_x, ..area },
    );
    Rect { x: start, width: title_w as u16, ..area }
}

/// The boards this one reaches (T-733), counted: ` ∙ 2 boards` in the quiet
/// ink (T-878, the author: "N boards" over the list of names). While words
/// have just gone to or come from one, the count gives its place to what
/// happened, in the crown's tint, for `LINK_LIT_MS`: `↯ sent ask to relay`,
/// `↯ relay asks`, `↯ relay replied`, `↯ replied to relay`; a refusal's why
/// in the plain ink. Returns the spans and, for every linked board, the cell
/// offset where a bolt to or from it leaves or lands: the one word's.
fn links_mark(app: &App) -> (Vec<Span<'static>>, Vec<(String, usize)>) {
    let theme = &app.theme;
    let n = app.links.len();
    if n == 0 {
        return (Vec::new(), Vec::new());
    }
    let lit = app.link_lit().filter(|x| app.links.iter().any(|l| l.name == x.board));
    let (word, style, bright) = match lit {
        Some(x) => {
            let word = format!("{} {}", crate::glyphs::bolt(theme.glyph_tier()), x.words);
            let style = if x.refused { theme.base() } else { theme.crown_text() };
            (word, style, true)
        }
        None => {
            let noun = if n == 1 { "board" } else { "boards" };
            (format!("{n} {noun}"), theme.dim2(), false)
        }
    };
    // A chip the header's cursor stands on (T-905), as the workflow's is.
    let style =
        if header_on(app, HeaderChip::Links) { selected_chip(theme, style, bright) } else { style };
    let word = Span::styled(word, style);
    let offsets = app.links.iter().map(|l| (l.name.clone(), 3)).collect();
    (vec![Span::styled(" ∙ ".to_string(), theme.dim3()), word], offsets)
}

/// What the branch name keeps of itself while the row is tight: `main` whole,
/// or a key's worth of a slug (`msmn/T-12…`). The ticket page's `⎇` clause
/// keeps a floor for the same reason (`ticket.rs::WT_BRANCH_FLOOR`).
const GIT_BRANCH_FLOOR: usize = 10;

/// ` ↑2 ↓1` — what is ahead and behind, each only when it is not zero. One
/// spelling for the header and the diff screen's identity row.
pub(crate) fn arrows(tier: crate::glyphs::Tier, ahead: u32, behind: u32) -> String {
    let mut out = String::new();
    if ahead > 0 {
        out.push_str(&format!(" {}{ahead}", crate::glyphs::ahead_mark(tier)));
    }
    if behind > 0 {
        out.push_str(&format!(" {}{behind}", crate::glyphs::behind_mark(tier)));
    }
    out
}

/// The board's own checkout, as a clause after the breadcrumb (T-124):
/// ` ⎇ main ↑2 ↓1 ∙ 3 changed`. The glyph and the name are quiet identity
/// (`dim3`/`dim2` — the same weight as `mesimon` in the crumb), the arrows
/// are the calm register the card's `⎇↑` already uses for "there is
/// something to do here", and the change count is a fact in words, not a
/// star on the name. Nothing is drawn until a sample has landed.
///
/// It carried the key that reads the count — ` v diff`, beside the `∙ 3
/// changed` it opens — from T-221 until T-305 made the clause a place the
/// cursor can STAND: `k` off a column header lands on it, and a focused
/// section says what Enter does in the footer, which is one home for the
/// hint instead of two. The board's `v` still works and `?` still lists it.
///
/// `focused` is that cursor: the clause is painted on the elevated surface
/// the way a selected row is, leaving the surrounding gaps on the page
/// ground, and its greys step onto the `sel` ramp. The arrows keep the calm
/// register — being under the cursor does not change what they mean.
///
/// `room` is what the row can spare. The name gives first — truncating down
/// to `GIT_BRANCH_FLOOR` — and only once it is at that floor does the count
/// drop to buy it back; the arrows are never cut, and below the floor the
/// clause stands aside whole rather than lie.
fn git_clause(app: &App, room: usize, focused: bool) -> Vec<Span<'static>> {
    let g = &app.git;
    // The sampled branch and its arrows lead: the root's where the root is a
    // repository, the one nested repo's where a folder holds exactly one
    // (T-225). A workspace of SEVERAL adds its count as a clause, and a
    // folder of several — no branch of its own — is named by the count
    // alone. The change count is the board's: files across every repo.
    if !g.sampled || (g.branch.is_empty() && g.repos.is_empty()) {
        return Vec::new();
    }
    let name = if g.branch.is_empty() {
        mesimon_core::workspace::repos_word(g.repos.len())
    } else {
        g.branch.clone()
    };
    let theme = &app.theme;
    let tier = theme.glyph_tier();
    // The workspace's repos carry their own arrows (T-455), summed, after
    // the count that names them: on the name where a folder is named by its
    // count, on the `N repos` clause where the root's branch leads.
    let (na, nb) = g.nested_ahead_behind();
    let nested = arrows(tier, na, nb);
    let mut state = arrows(tier, g.ahead, g.behind);
    if g.branch.is_empty() {
        state.push_str(&nested);
    }
    let ink = if focused { &theme.sel } else { &theme.rest };
    // The clauses that give way first, whole, on a tight row.
    let mut tail: Vec<Span<'static>> = Vec::new();
    if g.repos.len() > 1 && !g.branch.is_empty() {
        let word = mesimon_core::workspace::repos_word(g.repos.len());
        tail.push(Span::styled(format!(" ∙ {word}"), Style::default().fg(ink.dim2)));
        if !nested.is_empty() {
            tail.push(Span::styled(nested, theme.calm_text()));
        }
    }
    if g.changed > 0 {
        let count = format!(" ∙ {} changed", g.changed);
        tail.push(Span::styled(count, Style::default().fg(ink.dim2)));
    }
    // The terminal's `!` (T-273) is NOT here: it drew ` ! terminal` after
    // ` v diff` for a day and was cut (T-277, user: "keep only on ? help
    // menu") — a standing key on every board is what `?` is for, and the
    // clause's job is the checkout's state.
    //
    // The gap belongs to the page, not the highlight. Focus changes only
    // style, so neither the branch nor the following count moves.
    let fixed = 3 + state.width();
    let floor = name.width().min(GIT_BRANCH_FLOOR);
    let mut name_room = room.saturating_sub(fixed + super::spans_width(&tail));
    if name_room < floor {
        tail.clear();
        name_room = room.saturating_sub(fixed);
    }
    if name_room < floor {
        return Vec::new();
    }
    let mut out = vec![
        Span::styled(
            format!("{} ", crate::glyphs::branch_mark(tier)),
            Style::default().fg(ink.dim3),
        ),
        Span::styled(truncate(&name, name_room), Style::default().fg(ink.dim2)),
    ];
    if !state.is_empty() {
        out.push(Span::styled(state, theme.calm_text()));
    }
    out.extend(tail);
    if focused {
        // Where the profile can paint no surface and may not reverse
        // (light-256, a phosphor at 16) the cursor would be invisible on a
        // row that has no bar cell to weight, so the clause takes the other
        // half of the header chip's treatment instead — bold.
        let mut surface = theme.selected_row();
        if surface == Style::default() {
            surface = surface.add_modifier(Modifier::BOLD);
        }
        for span in &mut out {
            span.style = span.style.patch(surface);
        }
    }
    out.insert(0, Span::raw(" "));
    out
}

/// The standing offer, right-aligned: the highest-priority one, in full words,
/// with the key that takes it. One at a time, and no count of the ones behind
/// it — a header that says how much is queued is a dashboard, and the point of
/// a suggestion is that it is the next thing. The rest are one Esc away, marked
/// with the same `◦` and in the same order, which is where they are read.
///
/// Grey: an offer is never an alarm, and attn stays needs-you-only (L3).
fn suggestion_chip(app: &App, budget: usize) -> Vec<Span<'static>> {
    let theme = &app.theme;
    let ctx = app.frame_ctx();
    let offers = keymap::suggestions(&ctx);
    let Some(top) = offers.first() else {
        return Vec::new();
    };
    let mut text = (top.headline)(&ctx);
    // Every offer is taken from the menu, so every chip names `esc`. One that
    // also has a key of its own names that first — a key that works right now
    // should not need a menu to be found.
    // While a collection exists the first Esc clears it (T-1579), so the
    // menu is two away.
    let esc = if app.collected() > 0 { "esc esc" } else { "esc" };
    if top.key.is_empty() {
        text.push_str(&format!(" ({esc})"));
    } else {
        text.push_str(&format!(" ({} ∙ {esc})", top.key));
    }
    let mark = crate::glyphs::suggest_mark(theme.glyph_tier());
    if text.width() + 2 > budget {
        return Vec::new();
    }
    vec![Span::styled(format!("{mark} "), theme.dim3()), Span::styled(text, theme.dim2())]
}

/// The widest the warnings' chip grows on the advisory row: one long name
/// never takes the row from the quota and the card under the cursor.
const WARNING_CHIP_MAX: usize = 44;

/// The one-line advisory row: on the left a grace's countdown, else the
/// card under the cursor (`hover_line`); on the right the standing
/// warnings' chip (T-2177) and the quota line.
///
/// The warnings sit here rather than in the header because the header
/// already carries up to five optional `∙` clauses and a sixth pushes the
/// update chip off a 100-column terminal. They are one chip, in their own
/// quiet yellow (`Theme::warn_text`), and the words are their dialog's.
pub(super) fn draw_advisory(f: &mut Frame, area: Rect, app: &App) {
    // `u` and what it undoes (T-1132), off the footer and onto the row
    // that names the card, at its right end: the board's footer gave its
    // cell up. A grace already spells its own `u to undo`, so not there.
    let undo = if app.grace.is_empty() { undo_spans(app) } else { Vec::new() };
    let uw = super::spans_width(&undo);
    let width = (area.width as usize).saturating_sub(if uw > 0 { uw + 2 } else { 0 });
    let draw = |f: &mut Frame, line: Line<'static>| {
        let mut spans = line.spans;
        if uw > 0 {
            let used: usize = super::spans_width(&spans);
            spans.push(Span::raw(" ".repeat((area.width as usize).saturating_sub(used + uw + 1))));
            spans.extend(undo.clone());
        }
        f.render_widget(Paragraph::new(Line::from(spans)), area);
    };
    // The row's right side, one cell in from the edge like the footer's
    // own cluster: the standing warnings' chip (T-2177), then the
    // subscription quota (T-327). After a grace in what it leaves, before
    // the hover row, which gives way to both.
    let compose = |left: Option<Line<'static>>, right: Vec<Span<'static>>| {
        let mut spans: Vec<Span<'static>> = left.map(|l| l.spans).unwrap_or_default();
        let used: usize = super::spans_width(&spans);
        let rw: usize = super::spans_width(&right);
        if rw > 0 {
            spans.push(Span::raw(" ".repeat(width.saturating_sub(used + rw + 1))));
            spans.extend(right);
        }
        Line::from(spans)
    };
    // The chip is fitted first: what is wrong outranks what is spent. Then
    // the quota in what the chip leaves, three cells apart. The chip's
    // cells are the mouse's (T-716).
    let right_of = |room: usize| -> Vec<Span<'static>> {
        let chip = app.warning_chip(room.min(WARNING_CHIP_MAX));
        let cw = chip.as_ref().map_or(0, |c| c.width());
        let quota = super::usage::line(app, room.saturating_sub(if cw > 0 { cw + 3 } else { 0 }));
        let qw: usize = super::spans_width(&quota);
        let mut spans = Vec::new();
        if let Some(chip) = chip {
            let total = cw + if qw > 0 { 3 + qw } else { 0 };
            let x = area.x + (width.saturating_sub(total + 1)) as u16;
            app.hits.borrow_mut().record(
                Rect { x, y: area.y, width: cw as u16, height: 1 }.intersection(area),
                crate::mouse::Target::Warnings,
            );
            spans.push(Span::styled(chip, app.theme.warn_text()));
            if qw > 0 {
                spans.push(Span::raw("   "));
            }
        }
        spans.extend(quota);
        spans
    };
    let Some(g) = app.grace.last() else {
        // The hover row is fitted second: the chip and the quota line are
        // the scarcer news, so they are fitted against what the row needs
        // to name a card at all, and the card's title takes what is left.
        // A warning no longer takes the row from the card under the cursor
        // (T-2177): it is the chip, and its words are the dialog's.
        let hover = hover_line(app, width);
        let reserve = if hover.is_some() { HOVER_ROW_FLOOR + 3 } else { 1 };
        let right = right_of(width.saturating_sub(reserve + 1));
        let rw: usize = super::spans_width(&right);
        let hover = if rw > 0 && hover.is_some() {
            hover_line(app, width.saturating_sub(rw + 3))
        } else {
            hover
        };
        if hover.is_some() || rw > 0 || uw > 0 {
            draw(f, compose(hover, right));
        }
        return;
    };
    let sessions = if g.live_sessions > 0 {
        format!(" ∙ {} session(s) detached, still running", g.live_sessions)
    } else {
        String::new()
    };
    let line = Line::from(Span::styled(
        format!(
            " deleted \"{}\"{} ∙ u to undo ({}s)",
            truncate(&g.title, 30),
            sessions,
            g.expires_in_secs
        ),
        app.theme.dim1(),
    ));
    let used: usize = super::spans_width(&line.spans);
    let right = right_of(width.saturating_sub(used + 3 + 1));
    draw(f, compose(Some(line), right));
}

/// `u undo archive` as the footer would have spelled it, for the advisory
/// row's right end (T-1132) — empty while nothing can be undone, and off
/// the board's own scope, whose footers keep `u` (`keymap::board_drops`).
fn undo_spans(app: &App) -> Vec<Span<'static>> {
    if app.scope() != Scope::Board {
        return Vec::new();
    }
    let ctx = app.frame_ctx();
    keymap::binding_for(Scope::Board, keymap::Verb::Undo, &ctx)
        .map(|b| hint_spans(&[b], &ctx, &app.theme.rest, usize::MAX))
        .unwrap_or_default()
}

/// The fewest cells the hover row keeps beside the quota line: a key and a
/// title's floor.
const HOVER_ROW_FLOOR: usize = 8 + HOVER_TITLE_FLOOR;

/// What the hover row's title keeps before the created clause gives way.
const HOVER_TITLE_FLOOR: usize = 16;

/// The card under the cursor, named in full (T-471): `T-12 Title ∙ created
/// 2d ago by T-9`. A card cuts its title to its column and shows
/// its key only when opened (T-410); this row has the frame's width, so a
/// key a session quotes and a title the card cut both read without leaving
/// the board. The clause is the ticket page's own (`ticket::created_clause`).
///
/// The quietest thing the row says: a grace or a notice outranks it, since
/// those report something that happened and this repeats what the cursor
/// already points at. Only while the card is drawn as the cursor card — a
/// mode, a dialog or a header under the cursor leaves the row blank.
pub(super) fn hover_line(app: &App, width: usize) -> Option<Line<'static>> {
    let at_rest = matches!(app.screen, Screen::Board) && matches!(app.mode, Mode::Normal);
    if !at_rest || app.header_focus || app.tag_armed.is_some() {
        return None;
    }
    if let Some(line) = collect_line(app, width) {
        return Some(line);
    }
    if app.on_crown_card() {
        let words = truncate(super::crown_card::DETAIL, width.saturating_sub(2));
        return Some(Line::from(Span::styled(format!(" {words}"), app.theme.dim2())));
    }
    let ticket = app.selected_ticket()?;
    let theme = &app.theme;
    let key = format!(" {} ", ticket.short_key);
    let mut stats = super::ticket::created_clause(ticket, app, mesimon_core::clock::now_ms())
        .map(|c| format!(" ∙ {c}"))
        .unwrap_or_default();
    // One cell of page padding at the right edge. The title gives way
    // first; at its floor the clause goes whole, and the name keeps the row.
    let room = width.saturating_sub(key.width() + 1);
    if room.saturating_sub(stats.width()) < HOVER_TITLE_FLOOR.min(ticket.title.width()) {
        stats.clear();
    }
    let title = truncate(&ticket.title, room.saturating_sub(stats.width()));
    Some(Line::from(vec![
        Span::styled(key, theme.dim2()),
        Span::styled(title, theme.dim1()),
        Span::styled(stats, theme.dim2()),
    ]))
}

/// While a collection exists (T-1579) the hover row is its standing hint,
/// in place of the cursor card's name: what is collected, in press order,
/// and the key that clears it — `✓ 2 collected: T-1, T-3 ∙ esc clears`. The
/// keys give way first, from the end, to `… +N`.
fn collect_line(app: &App, width: usize) -> Option<Line<'static>> {
    let keys = app.collected_keys();
    if keys.is_empty() {
        return None;
    }
    let theme = &app.theme;
    let mark = if theme.glyph_tier() == crate::glyphs::Tier::Ascii { 'v' } else { '✓' };
    let head = format!(" {mark} {} collected", keys.len());
    let tail_w = " ∙ esc clears".width() + 1;
    let room = width.saturating_sub(head.width() + 2 + tail_w);
    let mut list = String::new();
    for (i, k) in keys.iter().enumerate() {
        let sep = if i == 0 { "" } else { ", " };
        let more = format!(", … +{}", keys.len() - i);
        let fits_all = list.width() + sep.width() + k.width() <= room;
        let fits_more =
            i + 1 == keys.len() || list.width() + sep.width() + k.width() + more.width() <= room;
        if !(fits_all && fits_more) {
            if i == 0 {
                list = format!("… +{}", keys.len());
            } else {
                list.push_str(&more);
            }
            break;
        }
        list.push_str(sep);
        list.push_str(k);
    }
    let bold = Style::default().fg(theme.rest.base).add_modifier(Modifier::BOLD);
    // Spelled as a hint, so a click on it presses Esc (T-716).
    crate::mouse::note_hint("esc", "clears", keymap::Key::Esc);
    Some(Line::from(vec![
        Span::styled(head, bold),
        Span::styled(": ".to_string(), theme.dim2()),
        Span::styled(list, theme.dim1()),
        Span::styled(" ∙ ".to_string(), theme.dim3()),
        Span::styled("esc".to_string(), bold),
        Span::styled(" clears".to_string(), theme.dim2()),
    ]))
}

/// The most rows the hand row takes. A reason is held to
/// `RAISE_REASON_MAX_BYTES` (400), so six rows hold it whole on an
/// 80-column board.
const HAND_ROWS_MAX: usize = 6;

/// The cursor card's raised hand, in full (T-888), on the rows above
/// `hover_line`: a card cuts the agent's sentence to its column, and the
/// pane holds it inside a tool call, so neither reads it. `!` and the words
/// in the needs-you colour while the hand is up; once it comes down, the
/// same words behind `¡` in that colour faded for `LOWERED_HAND_MS`, and then
/// nothing. Wrapped to the frame and empty when there is nothing to say,
/// so the board gives up rows only to a hand. At rest only, as the row it
/// stands on.
pub(super) fn hand_lines(app: &App, width: usize) -> Vec<Line<'static>> {
    let at_rest = matches!(app.screen, Screen::Board) && matches!(app.mode, Mode::Normal);
    if !at_rest || app.header_focus || app.tag_armed.is_some() {
        return Vec::new();
    }
    let Some(ticket) = app.selected_ticket() else { return Vec::new() };
    let Some((reason, up)) = app.hand_words(ticket) else { return Vec::new() };
    let theme = &app.theme;
    let (mark, style) = if up {
        ('!', theme.attn_text())
    } else {
        (crate::glyphs::lowered_mark(theme.glyph_tier()), theme.attn_faded())
    };
    // The newest open hand, and ` +N` for the earlier ones (T-2142). ` ! `
    // before the words, one cell of page padding after them; a reason too
    // long for the rows gives up the cells the count needs on the last.
    let more = ticket.hand_more_by(app.needs_here());
    let room = width.saturating_sub(4);
    let suffix = if up && more > 0 { format!(" +{more}") } else { String::new() };
    let text = format!("{reason}{suffix}");
    let mut wrapped = crate::peek::wrap(&text, room, HAND_ROWS_MAX);
    // Whole when the rows say every word: the count may stand on a row of
    // its own, and the reason keeps its first line.
    let whole = wrapped.iter().flat_map(|l| l.split_whitespace()).eq(text.split_whitespace());
    if !suffix.is_empty() && !whole {
        wrapped = crate::peek::wrap(reason, room, HAND_ROWS_MAX);
        if let Some(last) = wrapped.last_mut() {
            let fit = crate::text::truncate(last, room.saturating_sub(suffix.width()));
            *last = format!("{fit}{suffix}");
        }
    }
    wrapped
        .into_iter()
        .enumerate()
        .map(|(i, row)| {
            let lead = if i == 0 { format!(" {mark} ") } else { "   ".to_string() };
            Line::from(vec![Span::styled(lead, style), Span::styled(row, style)])
        })
        .collect()
}

/// The footer's left cluster (T-1132): `hint_spans`' look, filled in
/// priority order up to the first key that does not fit — a shorter one
/// after it never takes the gap, so what shows is always the top of the
/// list (author: "it's all over the place"). Every hint wears the one look,
/// the cursor card's own dialogs (`keymap::ticket_fact`) included (author:
/// "the hint line needs uniform styling").
fn footer_spans(items: &[&Binding], ctx: &Ctx, ink: &Ramp, budget: usize) -> Vec<Span<'static>> {
    spell(items, ink, budget, true, ctx, |b| (b.hint)(ctx).into())
}

/// Bindings as hint spans — `key` in `ink.base` + bold (06 §5.1 clause 3:
/// bold is sanctioned on the footer's key names), its word in `ink.dim2`,
/// `∙` between in `ink.dim3` — filled greedily to `budget` cells in the
/// order given: an item that does not fit is skipped, never cut, and a
/// shorter one after it may still land. The footer, a dialog's bottom edge
/// and the rail's trailer rows all spell their keys through this.
pub(super) fn hint_spans(
    items: &[&Binding],
    ctx: &Ctx,
    ink: &Ramp,
    budget: usize,
) -> Vec<Span<'static>> {
    spell(items, ink, budget, false, ctx, |b| word_with_count(b, ctx))
}

/// One binding's key beside `word`, where the place says more than its hint.
pub(super) fn worded_hint(
    b: &Binding,
    ctx: &Ctx,
    ink: &Ramp,
    word: &'static str,
    budget: usize,
) -> Vec<Span<'static>> {
    spell(&[b], ink, budget, false, ctx, |_| word.into())
}

/// Keep the drill key visible at the board floor. Shorten the words
/// beside Tab and then Esc, leaving the full keymap intact for help.
pub(super) fn cost_hints(ctx: &Ctx, ink: &Ramp, budget: usize) -> Vec<Span<'static>> {
    let (items, _) = keymap::footer_split(Scope::Cost, ctx);
    let mut width = items.iter().map(|b| b.show.width() + 1 + (b.hint)(ctx).width()).sum::<usize>()
        + items.len().saturating_sub(1) * 3;
    spell(&items, ink, budget, false, ctx, |b| {
        let word = (b.hint)(ctx);
        if width > budget && matches!(b.verb, keymap::Verb::CostPeriod | keymap::Verb::Back) {
            width -= word.width() + 1;
            "".into()
        } else {
            word.into()
        }
    })
}

/// A hint's word, with the one count a `&'static` hint cannot carry: the
/// board's Esc while a collection exists says how many it clears (T-1579).
fn word_with_count(b: &Binding, ctx: &Ctx) -> std::borrow::Cow<'static, str> {
    let word = (b.hint)(ctx);
    if b.verb == keymap::Verb::Menu && ctx.collected > 0 {
        format!("{word} {}", ctx.collected).into()
    } else {
        word.into()
    }
}

/// `hint_spans`' body, and the footer's: each binding's key and `word`, to
/// `budget` cells. `top_only` stops at the first that does not fit rather
/// than skipping it.
fn spell(
    items: &[&Binding],
    ink: &Ramp,
    budget: usize,
    top_only: bool,
    ctx: &Ctx,
    mut word_of: impl FnMut(&Binding) -> std::borrow::Cow<'static, str>,
) -> Vec<Span<'static>> {
    let key = Style::default().fg(ink.base).add_modifier(Modifier::BOLD);
    let word = Style::default().fg(ink.dim2);
    let sep = Style::default().fg(ink.dim3);
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for b in items {
        let hint = word_of(b);
        // Where the terminal sends a plain Enter for Shift+Enter, its key is
        // spelled Alt+Enter, whose Escape + Return arrives as the same atom
        // (T-1633): a hint never names a press that would act as Enter.
        let show = ctx.spell(b.show);
        let w = show.width() + usize::from(!hint.is_empty()) + hint.width();
        let add = if out.is_empty() { w } else { w + 3 };
        if used + add > budget {
            if top_only {
                break;
            }
            continue;
        }
        if !out.is_empty() {
            out.push(Span::styled(" ∙ ".to_string(), sep));
        }
        // A binding with no key is a statement the keys after it act on
        // (the answers kept on a ticket page, T-1607).
        if show.is_empty() {
            out.push(Span::styled(hint.to_string(), word));
            used += add - 1;
            continue;
        }
        out.push(Span::styled(show.to_string(), key));
        if !hint.is_empty() {
            out.push(Span::styled(format!(" {hint}"), word));
        }
        used += add;
        // Spelled, so clickable wherever it lands whole (T-716).
        if let Some(k) = keymap::click_key(b) {
            if hint.is_empty() {
                crate::mouse::note_key(show, k);
            } else {
                crate::mouse::note_hint(show, &hint, k);
            }
        }
    }
    out
}

/// A binding's key alone, after a bullet and in `style`, the ink of the
/// words before it, which already say what it does (the summary fold's
/// `N more ∙ ^j`, T-819): the first available of `items` that fits
/// `budget`, clickable as a spelled hint is.
pub(super) fn key_spans(items: &[&Binding], style: Style, budget: usize) -> Vec<Span<'static>> {
    let Some(b) = items.iter().find(|b| 3 + b.show.width() <= budget) else { return Vec::new() };
    if let Some(k) = keymap::click_key(b) {
        crate::mouse::note_key(b.show, k);
    }
    vec![Span::styled(format!(" ∙ {}", b.show), style)]
}

/// Is a framed dialog open? Its keys are in its frame; the footer under it
/// then carries only the mode chip and the right cluster.
fn dialog_open(app: &App) -> bool {
    app.tag_armed.is_some()
        || matches!(
            app.mode,
            Mode::Menu { .. }
                | Mode::Settings { .. }
                | Mode::Sections
                | Mode::Cost(_)
                | Mode::Duplicate(_)
                | Mode::Usage { .. }
                | Mode::Theme { .. }
                | Mode::Archived { .. }
                | Mode::PageList { .. }
                | Mode::External { .. }
                | Mode::Brief { .. }
                | Mode::SharedFolder { .. }
                | Mode::CrownOffer { .. }
                | Mode::CrownPlaybook { .. }
                | Mode::ColumnSettings { .. }
                | Mode::Search(_)
                | Mode::Input {
                    purpose: InputPurpose::SetMergeBranch | InputPurpose::Rename { .. },
                    ..
                }
        )
        || (matches!(app.screen, Screen::Board)
            && matches!(&app.mode, Mode::Editor(ed) if ed.composing()))
}

/// The footer's mode chip, or `None` while the screen is at rest — the
/// header already names the screen, and BOARD twice on one frame said
/// nothing the second time. A mode that has taken the keys over (a chord
/// tail, a text field, a move, a dialog) is named here, where the hints
/// it changed are.
fn mode_word(app: &App) -> Option<&'static str> {
    // A pick holds the keys it names (T-1192), on whichever surface, the
    // open hand's included (T-1884).
    if app.pick_live() || app.sheet_picked() {
        return Some(Scope::Link.word());
    }
    let scope = app.scope();
    // A text field says which field it is; "INPUT" would be true and useless.
    let word = match &app.mode {
        // The tag tail outranks the composer: while it is open it owns the
        // keys, so the word must name the scope the hints came from.
        _ if app.tag_armed.is_some() => Scope::TagChord.word(),
        Mode::Input { purpose: InputPurpose::Create { .. }, .. } => "NEW",
        Mode::Input { purpose: InputPurpose::SetMergeBranch, .. } => "INTEGRATION BRANCH",
        Mode::Input {
            purpose: InputPurpose::Rename { .. } | InputPurpose::RenameColumn { .. },
            ..
        } => "RENAME",
        // Not "PROMPT": the mode word is what the text will DO, and every
        // other field here saves something to the board. This one leaves
        // mesimon entirely.
        // A shell line (T-1211) runs in the agent's box: not an ask.
        Mode::Input { purpose: InputPurpose::Prompt { .. }, .. } if app.field_shell() => "SHELL",
        Mode::Input { purpose: InputPurpose::Prompt { .. }, .. } => "ASK",
        // The editor is the composer in a bigger room, or a note — and the
        // note's editor is a screen of its own, named by the header.
        Mode::Editor(e) if e.composing() => "NEW",
        // The ask field in its bigger room is still the ask field (T-380).
        Mode::Editor(e) if e.asking() && app.field_shell() => "SHELL",
        Mode::Editor(e) if e.asking() => "ASK",
        Mode::Editor(_) => return None,
        // The column dialog's name field (T-117).
        Mode::ColumnSettings { naming: Some(_), .. } => "NAME",
        Mode::ColumnSettings { describing: Some(_), .. } => "DESCRIPTION",
        Mode::ColumnSettings { env_naming: Some(_), .. } => "ENVIRONMENT",
        Mode::Sharing { .. } if app.key_dialog => "LICENSE KEY",
        // A written answer is the answer sheet's, not a question back.
        _ if scope == Scope::Clarify && app.frame_ctx().answer_writing => Scope::Answer.word(),
        _ => scope.word(),
    };
    let resting = matches!(
        (&app.screen, scope),
        (Screen::Board, Scope::Board)
            | (Screen::Ticket { .. }, Scope::Ticket)
            | (Screen::Diff, Scope::Diff)
            | (Screen::Releases, Scope::Releases)
    );
    (!resting).then_some(word)
}

/// A status may need more than the ticket page's usual single footer row.
pub(super) fn ticket_status(app: &App, area: Rect) -> Vec<Line<'static>> {
    if app.status.is_empty() || app.keys_paused().is_some() {
        return Vec::new();
    }
    let width = usize::from(area.width.saturating_sub(1));
    let message = crate::text::one_line(&app.status);
    if message.width() <= width {
        return Vec::new();
    }
    crate::peek::wrap(&message, width, usize::from(area.height / 3))
        .into_iter()
        .map(|row| status_line(app, &row, usize::from(area.width)))
        .collect()
}

fn status_line(app: &App, message: &str, width: usize) -> Line<'static> {
    let theme = &app.theme;
    let (band, text) = if app.status_flash_lit() {
        (theme.delete_row(), theme.err_text().add_modifier(Modifier::BOLD))
    } else if let Some(bg) = theme.selected_bg {
        (Style::default().bg(bg), Style::default().fg(theme.sel.base))
    } else {
        (Style::default(), Style::default().fg(theme.rest.base))
    };
    if message.starts_with("ticket saved ∙ ") && app.scope() == Scope::Board {
        if let Some(parts) =
            App::saved_ticket_hint(&app.frame_ctx()).filter(|p| p.concat() == message)
        {
            let [saved, start, then, send, action] = parts;
            let key = text.add_modifier(Modifier::BOLD);
            crate::mouse::note_key(start, keymap::Key::ShiftEnter);
            return Line::from(vec![
                Span::styled(format!(" {saved}"), text),
                Span::styled(start, key),
                Span::styled(then, text),
                Span::styled(send, key),
                Span::styled(action, text),
                Span::raw(" ".repeat(width.saturating_sub(1 + message.width()))),
            ])
            .style(band);
        }
    }
    Line::from(vec![
        Span::styled(format!(" {message}"), text),
        Span::raw(" ".repeat(width.saturating_sub(1 + message.width()))),
    ])
    .style(band)
}

/// THE footer, for every screen. A pending status outranks the hints — it is
/// the answer to the key just pressed — and otherwise the line is rendered
/// from the keymap, filtered to what this screen can actually do right now.
/// There are no hint literals anywhere in `ui/`: a key that is hinted works,
/// and a key that works is hinted, because one table decides both.
pub(super) fn draw_footer(f: &mut Frame, area: Rect, app: &App) {
    f.render_widget(Paragraph::new(footer_line(app, area.width)), area);
}

/// The footer as a painted band: the mode chip (when a mode is on), the
/// screen's own keys filling left, the app keys right-aligned, every cell
/// of the row on the elevated surface where the profile paints one.
pub(super) fn footer_line(app: &App, width: u16) -> Line<'static> {
    let surface = app.theme.selected_bg;
    footer_on(app, width, surface)
}

pub(super) fn ticket_footer(app: &App, width: u16) -> Line<'static> {
    if app.deleting_note().is_some() {
        return Line::default();
    }
    footer_on(app, width, None)
}

fn attention_binding(app: &App, ctx: &Ctx) -> Option<&'static Binding> {
    let ticket = app.selected_ticket()?;
    let sessions = super::board::ticket_sessions(app, ticket);
    if !super::card::agent_needs_you(ticket, &sessions, app) {
        return None;
    }
    // Enter can go straight to the primary pane. The ticket page has the
    // hands and helper sessions as well.
    let enter_reaches_it = ctx.enter_ticket_page
        || ctx.content_only
        || app.board.pane_target(ticket.id).is_some_and(|s| super::card::is_waiting(&[s]));
    let verb = if enter_reaches_it { keymap::Verb::Act } else { keymap::Verb::TicketScreen };
    keymap::binding_for(Scope::Board, verb, ctx)
}

fn footer_on(app: &App, width: u16, surface: Option<ratatui::style::Color>) -> Line<'static> {
    let theme = &app.theme;
    let (band, ink) = match surface {
        Some(bg) => (Style::default().bg(bg), &theme.sel),
        None => (Style::default(), &theme.rest),
    };
    let width = width as usize;
    let pad_to = |spans: &mut Vec<Span<'static>>| {
        let used: usize = super::spans_width(spans);
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
    };
    // The layout pause outranks the status (T-458): it stands until it is
    // answered, and every key it drops would leave the same footer behind.
    // Each no flashes the row in the pending delete's treatment — the diff's
    // del tint under an `err` sentence — then it rests bold. Never the
    // attention hue: the one saturated colour is needs-you.
    if let Some(layout) = app.keys_paused() {
        let (band, text) = if app.layout_flash_lit() {
            (theme.delete_row(), theme.err_text())
        } else {
            (band, Style::default().fg(ink.base))
        };
        let mut spans =
            vec![Span::styled(format!(" {}", layout.warning()), text.add_modifier(Modifier::BOLD))];
        pad_to(&mut spans);
        return Line::from(spans).style(band);
    }
    if !app.status.is_empty() {
        return status_line(app, &crate::text::one_line(&app.status), width);
    }
    // A live pick's keys are the footer's (T-1192): the frame around it
    // has receded, and these are what still read.
    let picked = app.pick_live() || app.sheet_picked();
    let scope = if picked { Scope::Link } else { app.scope() };
    let ctx = app.frame_ctx();
    let (own, right) = keymap::footer_split(scope, &ctx);
    let dialog = dialog_open(app);
    let attention =
        if scope == Scope::Board && !dialog { attention_binding(app, &ctx) } else { None };
    let own: Vec<&Binding> = if dialog {
        Vec::new()
    } else {
        // The page's hand keys lead (phase 1): the open asks are the page's
        // first business. Where the rail has no room, what it holds comes
        // before a hand's second key (T-2180).
        let mut own = own;
        own.retain(|b| attention.is_none_or(|a| a.verb != b.verb));
        let hands = app.hand_hints();
        let rail =
            |b: &&&Binding| matches!(b.verb, keymap::Verb::PageList | keymap::Verb::NoteEdit);
        let at =
            own.iter().rposition(|b| rail(&b)).filter(|_| ctx.page_forced).map_or(0, |i| i + 1);
        let rest = own.split_off(at);
        let (lead, more) = hands.split_at(hands.len().min(1));
        lead.iter().copied().chain(own).chain(more.iter().copied()).chain(rest).collect()
    };

    let mut spans: Vec<Span<'static>> = vec![Span::raw(" ".to_string())];
    if let Some(word) = mode_word(app) {
        spans.push(Span::styled(
            word.to_string(),
            Style::default().fg(ink.base).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::raw("  ".to_string()));
    }
    if let Some(binding) = attention {
        spans.push(Span::styled("the agent needs you ∙ ", Style::default().fg(ink.base)));
        let room = width.saturating_sub(super::spans_width(&spans));
        spans.extend(hint_spans(&[binding], &ctx, ink, room));
        spans.push(Span::raw("  "));
    }
    let lead: usize = super::spans_width(&spans);
    // The right cluster is reserved first: it is how everything else is found.
    let mut right = hint_spans(&right, &ctx, ink, width.saturating_sub(lead + 1));
    // A team board's sync clause (T-335) sits at the right edge, past the
    // app keys: `Synced ∙ 3 members`, `Offline ∙ 2 drafts`, and for a
    // viewer the reason every edit key is missing. Only while the board
    // itself is on the screen — a dialog's frame carries its own word.
    if matches!(app.screen, Screen::Board) && matches!(app.mode, Mode::Normal | Mode::Move { .. }) {
        if let Some(clause) = app.sync_clause() {
            if !right.is_empty() {
                right.push(Span::styled("  ∙  ".to_string(), Style::default().fg(ink.dim3)));
            }
            right.push(Span::styled(clause, Style::default().fg(ink.dim2)));
        }
    }
    let right_w: usize = super::spans_width(&right);
    let reserved = if right_w == 0 { 1 } else { right_w + 4 };
    spans.extend(footer_spans(&own, &ctx, ink, width.saturating_sub(lead + reserved)));
    if right_w > 0 {
        let used: usize = super::spans_width(&spans);
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used + right_w + 1))));
        spans.extend(right);
    }
    if let Some(bg) = theme.selected_bg {
        // The ticket page already painted this band. Its shortcut caps
        // share the closed composer's foreground/background pair.
        for span in &mut spans {
            if surface.is_none() && span.style.add_modifier.contains(Modifier::BOLD) {
                span.style = span.style.patch(theme.ticket_keycap());
            } else if span.style.fg == Some(bg) {
                // Dark 16-colour themes use index 8 for both the band
                // and the quiet hint words. Keep the words visible.
                span.style = span.style.fg(ink.dim1);
            }
        }
    }
    pad_to(&mut spans);
    Line::from(spans).style(band)
}
