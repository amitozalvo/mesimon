//! Frame composition. The design laws that bind every draw fn here (06 §0):
//! L1 no drawn structure — structure is painted, never drawn (no U+2500–257F
//! anywhere); L2/L3 the one saturated colour appears only for needs-you;
//! SGR policy 06 §5.1 — no dim/italic/reverse outside Mono/Ansi8, bold only
//! in the five sanctioned places.

mod askmenu;
mod board;
mod brief;
pub(crate) mod card;
mod chrome;
pub(crate) mod crown_card;
mod crown_offer;
mod detail_copy;
mod dialog;
pub(crate) mod diff;
mod editor;
mod help;
pub(crate) mod home;
mod menu;
mod pick;
mod prs;
pub(crate) mod releases;
mod remote;
mod search;
mod settings;
mod setup;
mod shared_folder;
mod tagpicker;
#[cfg(test)]
pub(crate) mod tests;
mod themes;
mod ticket;
mod tip;
mod tour;
mod transcript;
/// A message's time as the page spells it, for a closed hand's clause.
pub(crate) use transcript::when as transcript_when;
pub(crate) mod cost;
pub(crate) mod usage;
mod warnings;

pub(crate) use card::{CrownMark, Land};
pub(crate) use ticket::{
    hand_words::Fold, hand_words::LinkPlace, holds_loose, latest_answer, notes_window,
    trust::TrustAsk,
};
pub(crate) use tip::TipArea;

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::widgets::{Block, Clear, Paragraph};
use ratatui::Frame;

use crate::app::{App, Mode, Screen};
use crate::layout::{MIN_H, MIN_W};

/// The cells a run of spans occupies.
pub(crate) fn spans_width(spans: &[ratatui::text::Span<'_>]) -> usize {
    use unicode_width::UnicodeWidthStr;
    spans.iter().map(|s| s.content.width()).sum()
}

/// Paint the visible words on the pipeline clock. Advance by display cells
/// so a wide job name moves at the same pace as the rest of the line.
fn shimmer_words(
    spans: &mut Vec<ratatui::text::Span<'static>>,
    theme: &crate::theme::Theme,
    ramp: &crate::theme::Ramp,
    now: u64,
    words: &str,
) {
    use ratatui::text::Span;
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;

    let cells = words.width();
    let mut at = 0;
    for g in words.graphemes(true) {
        let style = theme.pr_shimmer(now, cells, at, ramp.dim2, ramp.base);
        spans.push(Span::styled(g.to_string(), style));
        at += g.width();
    }
}

/// The queued ask's two keys, `^y` and `^u`, as the scope the keys are read
/// in right now binds them — the cursor card's row under a held ask (T-551)
/// and the ticket page's owed row both spell these and nothing else — or,
/// on a seat whose first prompt never went (T-570), its Shift+Enter resend.
/// Empty where none is live: a field open over the card owns `^u`, and a
/// chord tail owns every key.
pub(super) fn ask_keys(
    app: &App,
    ctx: &mesimon_core::keymap::Ctx,
) -> Vec<&'static mesimon_core::keymap::Binding> {
    use mesimon_core::keymap::{binding_for, Verb};
    // A seat on its folder trust dialog (T-844) has one key: the accept,
    // beside the row's `trust folder?`. A seat whose first prompt never
    // went (T-570) has one too: the resend.
    // The Codex row spells out the entire grant, key included.
    let verbs: &[Verb] = if ctx.codex_trust {
        &[]
    } else if ctx.ticket_trust_ready {
        &[Verb::AcceptTrust]
    } else if ctx.ticket_unsent {
        &[Verb::Prompt]
    } else {
        &[Verb::SendQueuedAsk, Verb::TakeBackAsk]
    };
    verbs.iter().filter_map(|v| binding_for(app.scope(), *v, ctx)).collect()
}

/// The one-line field being typed in: its cells across `row` on the line
/// its cursor stands at `at`, for a click to place that cursor (T-716).
/// Every field that puts the hardware cursor records one.
pub(super) fn field_spot(app: &App, row: ratatui::layout::Rect, at: (u16, u16)) {
    let rect = ratatui::layout::Rect { y: at.1, height: 1, ..row };
    app.hits.borrow_mut().record(rect, crate::mouse::Target::Field { cursor_x: at.0 });
}

/// One rendered markdown document, kept across frames (`ticket::rendered`).
pub(crate) struct RichCache {
    pub selected: Option<mesimon_core::links::Found>,
    pub key: u64,
    pub width: usize,
    pub flavor: crate::theme::Flavor,
    pub rows: std::rc::Rc<Vec<Line<'static>>>,
    /// The keys the rows' ticket marks name, by place (T-1576).
    pub keys: std::rc::Rc<Vec<crate::rich::MarkedLink>>,
}

pub fn draw(f: &mut Frame, app: &App) {
    crate::frame_clock::set_step_ms(app.tick_ms());
    app.peek_cache.begin_frame();
    app.hits.borrow_mut().clear(f.area());
    crate::mouse::forget_hints();
    app.drawn_terminal.replace(None);
    // The live window is a fact of the frame that draws it (T-1143).
    app.live_rect.set(None);
    app.page_label_at.set(None);
    // So is a muted conversation (T-1611).
    app.preview_muted.set(false);
    app.tip_area.replace(None);
    app.hyperlinks.take();
    // The open hand's detail rows are this frame's to record (T-1884), and
    // whether its sheet's rows are put on screen.
    app.answers.open.rows.borrow_mut().clear();
    // Only a frame of the page itself, nothing drawn over it, says so.
    let page = matches!(app.mode, crate::app::Mode::Normal) && !app.help;
    *app.answers.framed.borrow_mut() =
        app.answers.sheet.as_ref().filter(|_| page).map(|s| (s.id.clone(), s.opened_ms));
    app.answers.shown.set(false);
    app.page_arrive.borrow_mut().next_frame();
    draw_screen(f, app);
    app.page_doc_stale.set(false);
    if let Some(d) = app.failure.as_ref().filter(|_| !app.too_small.get()) {
        // The words behind it are no surface's: their marks are not drawn.
        pick::take(f.buffer_mut());
        dialog::draw_failure(f, app, d);
        crate::rich::finish_block_refs(f.buffer_mut());
        return;
    }
    // A picked link's look (T-1192), over whichever surface drew it.
    let marks = pick::paint(f, app);
    if !marks.keys.is_empty()
        && app.prefs.mouse
        && matches!(app.mode, Mode::Normal)
        && matches!(app.screen, Screen::Board)
    {
        if let Some(t) = app.selected_ticket() {
            app.tip_area.replace(
                app.ticket_summary(t.id).and_then(|s| TipArea::summary(f.area(), t.id, &s)),
            );
        }
    }
    // The mouse's half (T-716): the hints the frame left whole are what a
    // click presses, and the hover lights what the pointer is over.
    let mut hits = app.hits.borrow_mut();
    // Only where a pointer can press one (T-838).
    if app.prefs.mouse {
        crate::mouse::scrape_hints(f.buffer_mut(), &mut hits);
        if app.tip_surface()
            && !matches!(app.mode, Mode::Input { .. })
            && !app.help
            && app.merge_dialog.is_none()
            && app.tag_armed.is_none()
        {
            if let Some(area) = app.tip_area.borrow().as_ref() {
                for &(pos, place) in &marks.keys {
                    if !area.rect.contains(pos) {
                        continue;
                    }
                    if let Some(crate::rich::MarkedLink::Subtask(_, id)) =
                        area.keys.get(place as usize)
                    {
                        hits.record(
                            Rect::new(pos.x, pos.y, 1, 1),
                            crate::mouse::Target::Subtask(*id),
                        );
                    }
                }
            }
        }
    }
    match (app.prefs.mouse, app.selection.get(), app.pointer.get()) {
        // A drag is selecting text: what it covers is what the release
        // copies, read off the frame it was made on.
        (true, Some((a, b)), _) => {
            // A drag begun in an open hand's detail stays there (T-1884).
            let detail = if app.select_word.get() {
                None
            } else {
                let rows = app.answers.open.rows.borrow();
                detail_copy::paint(f.buffer_mut(), &rows, a, b, &app.theme)
            };
            // A double-click's selection is the words drawn under it (T-1209).
            let ends = if detail.is_some() {
                None
            } else if app.select_word.get() {
                crate::mouse::word_span(f.buffer_mut(), a, b)
            } else {
                Some((a, b))
            };
            *app.selected_text.borrow_mut() = detail.unwrap_or_else(|| {
                ends.map(|(a, b)| crate::mouse::paint_selection(f.buffer_mut(), a, b, &app.theme))
                    .unwrap_or_default()
            });
        }
        (true, None, Some(at)) => {
            let ticket =
                matches!(app.screen, Screen::Ticket { .. }) && !matches!(app.mode, Mode::Editor(_));
            crate::mouse::paint_hover(f.buffer_mut(), &hits, at, &app.theme, ticket);
        }
        _ => {}
    }
    drop(hits);
    // A ticket key's tip (T-1576), last: no hint is scraped from it, no
    // spot is recorded on it, and no selection copies it.
    let tip = tip::paint(f, app, &marks);
    app.hyperlinks.replace(tip::hyperlinks(app, &marks, tip));
    crate::rich::finish_block_refs(f.buffer_mut());
}

fn draw_screen(f: &mut Frame, app: &App) {
    // Paint the page ground first (a transparent ground would ride the
    // terminal's own theme under a mismatched palette).
    if let Some(bg) = app.theme.bg {
        f.render_widget(Block::default().style(Style::default().bg(bg)), f.area());
    }
    // This frame's dialog frames, recorded as they are drawn (`dialog::frame`).
    app.frames.borrow_mut().clear();
    app.backdrop_drawn.set(false);
    app.cost_plot.borrow_mut().clear();
    *app.spots.borrow_mut() = Default::default();
    *app.mascot.borrow_mut() = None;
    *app.qr.borrow_mut() = None;
    // And this frame's `Ctx` (`App::frame_ctx`): built on first read.
    app.ctx_dirty();

    // Live-resize floor (07 §2.4): a notice, never a broken layout.
    let area = f.area();
    app.fit_page(area);
    let too_small = !app.is_practice() && (area.width < MIN_W || area.height < MIN_H);
    app.too_small.set(too_small);
    if too_small {
        app.crown_card.cramped.set(true);
        if let Some(game) = app.arcade.borrow_mut().as_mut() {
            game.pause("terminal too small");
        }
        let msg = format!(
            "mesimon needs {MIN_W}x{MIN_H}; this terminal is {}x{}",
            area.width, area.height
        );
        let y = area.height / 2;
        let rect = ratatui::layout::Rect { x: 0, y, width: area.width, height: 1 };
        f.render_widget(Paragraph::new(Line::from(msg)).style(app.theme.dim1()).centered(), rect);
        return;
    }

    // The editor's surface is the screen's: over the board it is a dialog,
    // drawn with the board below (the composer's, and since T-163 the
    // description's too — `Tab` on a card); from the ticket page it takes
    // the screen. The picker reaches it either way.
    if let (Mode::Editor(ed), false) = (&app.mode, matches!(app.screen, Screen::Board)) {
        editor::draw(f, app, ed);
        draw_tag_picker(f, app, last_row(f.area()));
        if app.help {
            help::draw(f, app);
        }
        return;
    }
    let shifting = app.view_shifting();
    if let (Screen::Ticket { ticket, rail_idx }, false) = (&app.screen, shifting) {
        ticket::draw(f, app, *ticket, *rail_idx);
        // A dialog over the page has the pointer: a drag on it reads the
        // screen, never the page's rows it covers (T-2029).
        let page_frames = app.frames.borrow().len();
        let covered = || {
            if app.help || app.frames.borrow().len() > page_frames {
                app.answers.open.rows.borrow_mut().clear();
            }
        };
        if let Some(name) = app.deleting_note() {
            dialog::draw_delete_note(f, app, name);
            covered();
            return;
        }
        // `^t` is bound on this screen too, so the panel has to reach it.
        // `,` opens Settings here as on the board (T-717), so its dialogs
        // are drawn here too: a mode open and not drawn takes keys unseen
        // (T-1265).
        draw_app_dialogs(f, app);
        draw_tag_picker(f, app, last_row(f.area()));
        if app.help {
            help::draw(f, app);
        }
        covered();
        return;
    }
    // The layout preview can temporarily show the board from a ticket page.
    // Otherwise the visit is over, and the next visit lists only open hands.
    if !shifting {
        app.end_visit();
    }
    if matches!(app.screen, Screen::Diff) {
        diff::draw(f, app);
        if app.help {
            help::draw(f, app);
        }
        return;
    }
    if let Screen::Releases = &app.screen {
        releases::draw(f, app);
        if app.help {
            help::draw(f, app);
        }
        return;
    }

    // The cursor card's hand (T-888): rows only while there is one.
    let hand = chrome::hand_lines(app, f.area().width as usize);
    let hand_rows = hand.len() as u16;
    // The upgrade explains a change in authority. Keep the way to revoke it
    // visible even where a one-line advisory would cut it off.
    let upgrade = app
        .notices
        .iter()
        .find(|n| n.kind == mesimon_core::command::CROWN_UPGRADE)
        .map(|n| crate::peek::wrap(&n.text, usize::from(f.area().width.saturating_sub(2)), 6));
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),         // header
            Constraint::Length(1),         // breathing row (06 §5.5 — chrome never touches content)
            Constraint::Min(3),            // columns
            Constraint::Length(hand_rows), // hand
            Constraint::Length(upgrade.as_ref().map_or(0, |lines| lines.len() as u16)),
            Constraint::Length(1), // grace / ghost row
            Constraint::Length(1), // status / footer
        ])
        .split(f.area());

    chrome::draw_header(f, outer[0], app, None);
    if shifting {
        draw_view_shift(f, app, outer[2]);
        chrome::draw_footer(f, outer[6], app);
        // The preview has no mouse targets. The settings row keeps focus.
        app.hits.borrow_mut().clear(f.area());
        crate::mouse::forget_hints();
        return;
    }
    draw_board_view(f, app, outer[2], app.table_view());
    crate::arcade::draw(f, app, outer[2], outer[1]);
    // The crown's bolts (T-544), over the cards and under every dialog.
    crate::strike::draw(f, app, outer[0], outer[2]);
    // A card another mover took plays its move (T-817), on the columns: the
    // table has no gutters for its trail.
    if !app.table_view() {
        crate::glide::draw(f, app, outer[2]);
    }
    if !hand.is_empty() {
        f.render_widget(Paragraph::new(hand), outer[3]);
    }
    if let Some(lines) = upgrade {
        let rows: Vec<_> =
            lines.into_iter().map(|s| ratatui::text::Line::from(format!(" {s}"))).collect();
        f.render_widget(Paragraph::new(rows).style(app.theme.base()), outer[4]);
    }
    chrome::draw_advisory(f, outer[5], app);
    chrome::draw_footer(f, outer[6], app);
    // The composer, grown: a dialog over the cards. The column headers stay
    // above it, a margin of board around it and the footer under it, so the
    // board is still the room.
    if let Mode::Editor(ed) = &app.mode {
        editor::draw_dialog(f, app, ed, outer[2]);
    }
    // Over the board, above the footer: the picker is a panel because the
    // vocabulary is the user's own and a one-line hint cannot show it.
    if let Mode::External { idx } = &app.mode {
        dialog::draw_drawer(f, app, *idx);
    }
    if let Mode::Archived { idx } = &app.mode {
        dialog::draw_archived(f, app, *idx);
    }
    draw_app_dialogs(f, app);
    draw_tag_picker(f, app, outer[6]);
    // The search picker, over the board it is a view of (T-349). Last of the
    // dialogs and before the overlay: it is the biggest surface here, and
    // nothing else may be open at the same time.
    if let Mode::Search(s) = &app.mode {
        if let Some((x, y)) = search::draw(f, app, s) {
            f.set_cursor_position((x.min(f.area().width.saturating_sub(1)), y));
        }
    }
    // The overlay is the last thing drawn on every screen: it answers a
    // question about whatever is underneath it.
    if app.help {
        help::draw(f, app);
    }
}

/// The ticket page has no room for its rail beside its preview in a window
/// this size (T-2180).
pub(crate) fn page_is_small(width: u16, height: u16) -> bool {
    width < ticket::SPLIT_MIN_W || height < ticket::SPLIT_MIN_H
}

fn draw_board_view(f: &mut Frame, app: &App, area: Rect, table: bool) {
    if table {
        board::draw_table(f, area, app);
    } else {
        board::draw_columns(f, area, app);
    }
}

fn draw_view_shift(f: &mut Frame, app: &App, area: Rect) {
    use crate::prefs::BoardView;

    let source = app.view_shift.borrow_mut().as_mut().and_then(|shift| shift.source_view.take());
    if let Some(view) = source {
        // A ticket page supplies no board positions. Lay out the source
        // first, then reuse the same area for the animated destination.
        draw_board_view(f, app, area, view == BoardView::Table);
        *app.view_shift.borrow_mut() =
            Some(crate::viewshift::ViewShift::from_spots(&app.spots.take(), (app.now)()));
        app.scroll_row.set(0);
        f.render_widget(Clear, area);
        if let Some(bg) = app.theme.bg {
            f.buffer_mut().set_style(area, Style::default().bg(bg));
        }
    }
    draw_board_view(f, app, area, app.table_view());
    crate::viewshift::draw(f, app, area);
}

/// The `^t` picker over the whole screen, with the footer redrawn on
/// `footer` over it: the footer flips to the chord's hints, and a footer
/// naming keys over a grid that is not drawn is worse than no picker.
fn draw_tag_picker(f: &mut Frame, app: &App, footer: ratatui::layout::Rect) {
    if app.tag_armed.is_some() {
        tagpicker::draw(f, f.area(), app);
        chrome::draw_footer(f, footer, app);
    }
}

/// The screen's last row, where the footer sits.
fn last_row(area: ratatui::layout::Rect) -> ratatui::layout::Rect {
    ratatui::layout::Rect { y: area.y + area.height - 1, height: 1, ..area }
}

/// The dialogs a mode opens over whichever screen it was opened from: a
/// card's links, summary and pull requests, the menu, Settings and
/// everything one level under it (T-1265), then the merge dialog (T-431,
/// T-697) over the card or page whose branch it is about. The board and the
/// ticket page both draw them, so no mode takes keys under a page that
/// hides it.
fn draw_app_dialogs(f: &mut Frame, app: &App) {
    if let Mode::SleepConfirm { seats, .. } = &app.mode {
        let messages = seats.iter().map(|(_, waiting)| waiting.len()).sum();
        let agents = seats.iter().filter(|(_, waiting)| !waiting.is_empty()).count();
        dialog::draw_sleep_confirm(f, app, messages, agents);
    }
    if let Mode::Links { links, idx, ticket } = &app.mode {
        dialog::draw_links(f, app, *ticket, links, *idx);
    }
    if let Mode::PageList { ticket, idx } = &app.mode {
        ticket::draw_list(f, app, *ticket, *idx);
    }
    if let Mode::Summary { ticket, idx } = &app.mode {
        dialog::draw_summary(f, app, *ticket, *idx);
    }
    if let Mode::PullRequests { ticket, idx } = &app.mode {
        prs::draw(f, app, *ticket, *idx);
    }
    if let Mode::Menu { idx } = &app.mode {
        menu::draw(f, app, *idx);
    }
    if matches!(app.mode, Mode::Brief { .. }) {
        brief::draw(f, app);
    }
    if let Mode::SharedFolder { folder } = app.mode {
        shared_folder::draw(f, app, folder);
    }
    if matches!(app.mode, Mode::CrownOffer { .. } | Mode::CrownPlaybook { .. }) {
        crown_offer::draw(f, app);
    }
    if matches!(app.mode, Mode::Sections | Mode::Settings { .. } | Mode::Theme { .. }) {
        settings::draw(f, app);
    }
    if let Mode::Input { purpose: crate::app::InputPurpose::Rename { id, .. }, buffer } = &app.mode
    {
        dialog::draw_rename(f, app, *id, buffer);
    }
    if let Mode::Input { purpose: crate::app::InputPurpose::FilePath(_), buffer } = &app.mode {
        menu::draw_file_path(f, app, buffer);
    }
    if let Mode::Input { purpose: crate::app::InputPurpose::SetMergeBranch, buffer } = &app.mode {
        menu::draw_merge_branch(f, app, buffer);
    }
    if let Mode::Cost(d) = &app.mode {
        cost::draw(f, app, d);
    }
    if let Mode::Usage { idx } = &app.mode {
        usage::draw(f, app, *idx);
    }
    if let Mode::Warnings { idx, scroll } = &app.mode {
        warnings::draw(f, app, *idx, *scroll);
    }
    if matches!(app.mode, Mode::Prompts { .. }) {
        menu::draw_prompts(f, app);
    }
    if matches!(app.mode, Mode::Sharing { .. }) {
        menu::draw_sharing(f, app);
    }
    if matches!(app.mode, Mode::Remote(_)) {
        remote::draw(f, app);
    }
    if matches!(app.mode, Mode::Tiers { .. }) {
        menu::draw_tiers(f, app);
    }
    if matches!(app.mode, Mode::TierEdit { .. }) {
        menu::draw_tier_edit(f, app);
    }
    if matches!(app.mode, Mode::Helpers { .. }) {
        menu::draw_helpers(f, app);
    }
    if matches!(app.mode, Mode::HelperEdit { .. }) {
        menu::draw_helper_edit(f, app);
    }
    if matches!(app.mode, Mode::Import { .. }) {
        menu::draw_import(f, app);
    }
    if matches!(app.mode, Mode::Boards { .. }) {
        menu::draw_boards(f, app);
    }
    if matches!(app.mode, Mode::ColumnSettings { .. }) {
        menu::draw_column(f, app);
    }
    if matches!(app.mode, Mode::Tour) {
        tour::draw(f, app);
    }
    if matches!(app.mode, Mode::Setup) {
        setup::draw(f, app);
    }
    if let Mode::Duplicate(d) = &app.mode {
        dialog::draw_duplicate(f, app, d);
    }
    // The m flow's question, wait and answer: not a mode, so over any open.
    if let Some(d) = &app.merge_dialog {
        dialog::draw_merge(f, app, d);
    }
}

/// The footer as plain text at `width` cells, for tests that read what the
/// board offers without rendering a frame.
#[cfg(test)]
pub(crate) fn footer_text(app: &crate::app::App, width: u16) -> String {
    chrome::footer_line(app, width)
        .spans
        .iter()
        .map(|s| s.content.as_ref())
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// The picker's visible group rows, and how many cells one holds. Both live
/// in the panel module (it owns the layout) and are re-exported here so the
/// key handler steers by exactly what is drawn.
pub(crate) fn tag_rows(app: &crate::app::App) -> Vec<u8> {
    tagpicker::visible_groups(app)
}

pub(crate) fn tag_row_len(app: &crate::app::App, group: u8) -> usize {
    tagpicker::row_len(app, group)
}
