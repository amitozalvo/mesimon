//! One card (07 §4 owns the anatomy; 06 supplies glyphs and tokens).
//!
//! Frame per line: `[bar B][pad 1][content T][pad 1]`, `T = width - B - 2`.
//! The bar carries the first tag, one cell wide; a second tag ends it and
//! hangs under it (`tags::StripeEnd`).
//! Line 1: `[glyph+sp when stateful][title][fill][age 3]` — a card with no
//! aggregate glyph (quiet-idle only) starts its title at T[0]; spawning left
//! that set when Shift+Enter made the launch window something a user watches. The meta strip (line 2) carries only the session
//! dots in M3.5: the tag and stage zones collapse to zero width (no tags
//! field yet; stages are tags per D33g). The age counts from the latest column arrival
//! or parked-agent wake, so every card carries one, session or
//! not — 07 §4.4's session-less "no age" is superseded. The cursor card
//! expands in place — accordion, never an overlay (07 §4.3).

use mesimon_core::attention::rank;
use mesimon_core::board::{Reason, SessionKind, SessionRecord, SessionState, Ticket};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::glyphs::{self, ahead_mark, behind_mark, branch_mark, merged_mark, Register, Tier};
use crate::text::{
    age_slot, edit_rows, edit_window, marquee_offset, marquee_window, truncate, EditBuffer,
};
use crate::theme::{BarWeight, CrownSweep, LandKind, Landing, Theme};

pub(super) struct CardCtx<'a> {
    pub theme: &'a Theme,
    /// Column width including the accent bar and both pads.
    pub width: u16,
    pub now_ms: u64,
    /// Redraw-clock frame for the working spinner (`App::spin_frame`).
    pub spin: usize,
    /// Does an open card's meta row close with the ticket's short key
    /// (T-410)? True on the board, where nothing else names it; false where
    /// the frame around the card already does (the search preview).
    pub names_key: bool,
    /// The card is a row of the board's table (T-1240): as wide as the
    /// screen, its tags and agent named on the title line, and at most one
    /// line under it, never the accordion.
    pub row: bool,
    /// Hands whose setup proposal is another computer's (T-1573 S3): they
    /// wait on the person there, not here.
    pub elsewhere: &'a std::collections::HashSet<String>,
    pub waits: &'a mesimon_core::board::CrownWaits,
    /// No worktree can be cut here yet (`RepoGit::no_worktree`): a card
    /// that asks for one wears no mark of it, since a start gives none.
    pub no_worktree: bool,
}

/// Whether hand `h` waits on the person on this computer (T-1573 S3).
pub(super) fn here(
    h: &mesimon_core::person_hand::OpenHand,
    elsewhere: &std::collections::HashSet<String>,
) -> bool {
    h.needs_person() && !elsewhere.contains(&h.id)
}

/// A table row's tag names (T-1240): the cells they get on the title line.
const ROW_TAGS: usize = 18;
/// The tier the ticket runs on: `research-codex` is fourteen cells.
const ROW_TIER: usize = 14;
/// The summary's progress bar, its count inside: `12/12` and a margin.
const ROW_BAR: usize = 9;
/// The worktree mark's slot, kept on every row so the fields line up.
const ROW_WT: usize = 3;
/// A row this narrow keeps its tier and its count, not its tags.
const ROW_TAGS_FROM: usize = 90;
/// And this narrow, nothing but the card's own line.
const ROW_FIELDS_FROM: usize = 60;
/// The mark's slot before the tier (T-1589): `↯ `, blank where unlit.
const ROW_MARKS: usize = 2;

/// Does a table row this wide draw its fields, the `↯` slot among them
/// (T-1589)? Where it does not, the row's second line keeps the wake's
/// words, since no mark stands for them.
pub(super) fn row_fields_drawn(width: u16) -> bool {
    (width as usize).saturating_sub(crate::tags::BAR + 2) >= ROW_FIELDS_FROM
}

/// The fields a table row names between its title and its marks (T-1240):
/// its tags, each in its own tint, the tier it runs on, and how many of
/// its summary's boxes are ticked, as a bar and a count — each in a slot of
/// its own width, so the rows read as columns. Before the tier, the mark's
/// slot (T-1589): `↯` while a wake waits for the ticket's agent in `quiet`.
/// Empty below `ROW_FIELDS_FROM`.
#[allow(clippy::too_many_arguments)]
fn row_fields(
    theme: &Theme,
    t_cells: usize,
    tags: &[crate::tags::Painted],
    tier: Option<&str>,
    summary: Option<&crate::app::TicketSummary>,
    quiet: Style,
    wake: bool,
    cursorish: bool,
) -> Vec<Span<'static>> {
    if t_cells < ROW_FIELDS_FROM {
        return Vec::new();
    }
    let mut spans = Vec::new();
    if t_cells >= ROW_TAGS_FROM {
        let mut room = ROW_TAGS;
        for t in tags {
            let name = truncate(&t.name.to_lowercase(), room);
            if name.is_empty() {
                break;
            }
            room -= name.width();
            let style = match t.tint {
                Some(n) if theme.paints_tags() => Style::default().fg(theme.pip(n as usize)),
                _ => quiet,
            };
            spans.push(Span::styled(name, style));
            if room < 2 {
                break;
            }
            spans.push(Span::raw(" "));
            room -= 1;
        }
        let used = super::spans_width(&spans);
        spans.push(Span::raw(" ".repeat(ROW_TAGS + 1 - used.min(ROW_TAGS))));
    }
    let tier_mark = crate::glyphs::bolt(theme.glyph_tier());
    spans.push(Span::styled(if wake { format!("{tier_mark} ") } else { "  ".into() }, quiet));
    debug_assert_eq!(super::spans_width(&spans[spans.len() - 1..]), ROW_MARKS);
    let tier = truncate(tier.unwrap_or(""), ROW_TIER);
    spans.push(Span::styled(format!("{tier:<w$} ", w = ROW_TIER), quiet));
    let count = summary.map(|s| s.count).filter(|c| c.total > 0);
    spans.extend(summary_bar(theme, count, cursorish, quiet));
    spans
}

/// A table row's summary as a progress bar with its `n/N` in it (T-1240,
/// the author: "as part of the n/N, not before it … centered on the
/// progressbar"): `ROW_BAR` cells, the ticked share on the summary
/// underline's calm ground and the rest on its track's, the count centred
/// across both. Each of the count's cells takes the ink that reads on its
/// own ground: the page's ground colour on the calm share, as a tag chip
/// writes on its tint, and the row's plain ink on the track. A ticked box
/// is at least one cell and an open one keeps the last, so the bar never
/// reads empty or full when it is not. On a profile whose underline has no
/// colour the count stands alone, right-aligned in the slot; blank with no
/// summary.
fn summary_bar(
    theme: &Theme,
    count: Option<mesimon_core::summary::Count>,
    cursorish: bool,
    quiet: Style,
) -> Vec<Span<'static>> {
    let Some(c) = count else { return vec![Span::raw(" ".repeat(ROW_BAR))] };
    let words = truncate(&format!("{}/{}", c.done, c.total), ROW_BAR);
    if !matches!(
        theme.summary_under(cursorish, true),
        Some(s) if s.underline_color.is_some()
    ) {
        return vec![Span::styled(format!("{words:>w$}", w = ROW_BAR), quiet)];
    }
    let mut done = (c.done * ROW_BAR + c.total / 2) / c.total;
    if c.done > 0 {
        done = done.max(1);
    }
    if c.done < c.total {
        done = done.min(ROW_BAR - 1);
    }
    let ramp = if cursorish { &theme.sel } else { &theme.rest };
    let on_done = Style::default().bg(theme.calm).fg(theme.tag_ink());
    let on_track = Style::default().bg(ramp.dim3).fg(ramp.base);
    let left = (ROW_BAR - words.width()) / 2;
    let cells: Vec<char> =
        format!("{}{words:<w$}", " ".repeat(left), w = ROW_BAR - left).chars().collect();
    // One span per run of cells on the same ground.
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (ground, range) in [(on_done, 0..done), (on_track, done..ROW_BAR)] {
        if !range.is_empty() {
            spans.push(Span::styled(cells[range].iter().collect::<String>(), ground));
        }
    }
    spans
}

/// Render the new ticket’s title editor as a card line.
/// Returns the line and the cursor x-offset within the column rect.
pub(super) fn render_edit(
    ctx: &CardCtx,
    buffer: &EditBuffer,
    tags: &[crate::tags::Painted],
) -> (Line<'static>, u16) {
    let t_cells = (ctx.width as usize).saturating_sub(crate::tags::BAR + 2);
    // Scroll only as far as keeps the hardware cursor visible.
    let budget = t_cells.saturating_sub(1);
    let (shown, cx) = edit_window(buffer.as_str(), buffer.width_before_cursor(), budget);
    let x_off = crate::tags::BAR as u16 + 1 + cx;
    (draft_title(ctx, shown, tags, true), x_off)
}

pub(super) fn render_pending(
    ctx: &CardCtx,
    title: &str,
    tags: &[crate::tags::Painted],
    selected: bool,
) -> (Line<'static>, Option<crate::tags::StripeEnd>) {
    let budget = usize::from(ctx.width).saturating_sub(crate::tags::BAR + 2);
    let mut line = draft_title(ctx, truncate(title, budget), tags, selected);
    let surface = if selected { ctx.theme.selected_bg.or(ctx.theme.bg) } else { ctx.theme.bg };
    let end = if ctx.row { None } else { crate::tags::StripeEnd::new(ctx.theme, tags, surface) };
    if let Some(end) = &end {
        end.foot(&mut line);
    }
    (line, end)
}

fn draft_title(
    ctx: &CardCtx,
    title: String,
    tags: &[crate::tags::Painted],
    selected: bool,
) -> Line<'static> {
    let theme = ctx.theme;
    let (bar, ink, level, surface) = if selected {
        (
            BarWeight::Cursor,
            Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD),
            crate::theme::TagLevel::Selected,
            theme.selected_row(),
        )
    } else {
        (
            BarWeight::Dormant,
            Style::default().fg(theme.rest.base),
            crate::theme::TagLevel::Rest,
            Style::default(),
        )
    };
    let (bar_ch, bar_style) = theme.bar(bar);
    let mut spans = crate::tags::bar_spans(theme, bar_ch, bar_style, tags, level);
    // A table row (T-1240) wears its tags as the rows do: the main tag's
    // `▋`, the second's `▎` beside it, and an untagged bar in the same shape.
    let stripes = if ctx.row { crate::tags::row_stripes(theme, tags) } else { None };
    if ctx.row {
        spans = match &stripes {
            Some((first, _)) => vec![first.clone()],
            None => spans.into_iter().map(crate::tags::thin_bar).collect(),
        };
    }
    spans.extend([Span::raw(" "), Span::styled(title, ink)]);
    let mut line = Line::from(spans).style(surface);
    if let Some((_, Some(second))) = stripes {
        crate::tags::blank_cell(&mut line, crate::tags::BAR, second);
    }
    line
}

/// The board's prompt row (Shift+Enter): a line hanging under the selected
/// card whose text is bound for that ticket's live agent, not for the board.
///
/// It hangs off the CARD rather than sitting in a command line at the foot of
/// the screen, and that is the whole reason it is legible: a prompt has a
/// destination, and the only thing on this screen that can name the
/// destination is the card. The card is also where the agent's answer comes
/// back — the peek row is two lines up — so the question and the reply share
/// a place. The cost is width: ~26 cells of a sentence are visible and the
/// rest scrolls, which is the trade a board makes for never leaving the board.
///
/// No bar on span 0. `render_workspace_selector` set that shape first: a row
/// hanging under a card belongs to it and must not read as a second card.
///
/// `placeholder` is what an EMPTY field says a blank Enter will do, and the
/// caller picks it because only the caller knows the seat: `enter drops` on a
/// field reopened over a WAITING ask (T-241), `start on the title` on an empty
/// agent seat (T-294) — both gestures the footer does not teach and the
/// delivery row under the field has no room for on a narrow column — and
/// `ask claude` or `ask codex` otherwise, matching the ticket's seated agent.
pub(super) fn render_prompt(
    ctx: &CardCtx,
    buffer: &EditBuffer,
    placeholder: &str,
) -> (Line<'static>, u16) {
    let one = AskRoom { rows: 1, ..AskRoom::UNWRAPPED };
    let (mut rows, x_off, _) = render_prompt_rows(ctx, buffer, placeholder, one);
    (rows.remove(0), x_off)
}

/// The most rows the ask field's words take (T-1191); past them the rows
/// are a window that keeps the cursor's.
pub(super) const ASK_LINES: usize = 6;

/// The cells an ask field's words wrap at and the most rows they take.
#[derive(Clone, Copy)]
pub(super) struct AskRoom {
    pub wrap: usize,
    pub rows: usize,
}

impl AskRoom {
    /// The board's fields: a long line scrolls sideways (T-1212).
    pub(super) const UNWRAPPED: AskRoom = AskRoom { wrap: usize::MAX, rows: ASK_LINES };
}

/// The column a prompt row's words start in: past the bar-width indent, the
/// pad, the caret and its space. The caret is what an empty field has to
/// show; without it the state is an empty row.
pub(super) const PROMPT_LEAD: u16 = crate::tags::BAR as u16 + 3;

/// The cells a prompt row `width` wide has for its words, one kept for the
/// cursor.
pub(super) fn prompt_budget(width: u16) -> usize {
    usize::from(width.saturating_sub(PROMPT_LEAD + 2))
}

/// `render_prompt`, the words laid in `room` (T-1191, T-2020): the caret
/// on the first row, the rows under it at the words' column. Returns the
/// rows, the cursor's x offset and its row among them.
pub(super) fn render_prompt_rows(
    ctx: &CardCtx,
    buffer: &EditBuffer,
    placeholder: &str,
    room: AskRoom,
) -> (Vec<Line<'static>>, u16, u16) {
    let theme = ctx.theme;
    let budget = prompt_budget(ctx.width);
    // A shell line (T-1211): its `!` is the caret, red, the words after it.
    let bang = buffer.past_bang();
    let view = bang.as_ref().map_or(buffer, |(rest, _)| rest);
    let placeholder = if bang.is_some() { SHELL_PLACEHOLDER } else { placeholder };
    let (shown, cx, cy) = edit_rows(view, budget, room.wrap, room.rows);
    let words = Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD);
    let rows = shown
        .into_iter()
        .enumerate()
        .map(|(i, shown)| {
            let caret = match (i, &bang) {
                (0, Some(_)) => Span::styled("! ", shell_ink(theme)),
                (0, None) => Span::styled("› ", Style::default().fg(theme.sel.dim2)),
                _ => Span::raw("  "),
            };
            let mut spans = vec![Span::raw(" ".repeat(crate::tags::BAR + 1)), caret];
            if view.as_str().is_empty() {
                // An empty field says what it is for, in the same words the
                // key was hinted with. The hardware cursor sits on the first
                // letter of it, which is how every placeholder has ever worked.
                spans.push(Span::styled(
                    truncate(placeholder, budget),
                    Style::default().fg(theme.sel.dim3),
                ));
            } else {
                spans.push(Span::styled(shown, words));
            }
            Line::from(spans).style(theme.selected_row())
        })
        .collect();
    // A cursor before the `!` stands on it.
    let x =
        if bang.is_some_and(|(_, at_bang)| at_bang) { PROMPT_LEAD - 2 } else { PROMPT_LEAD + cx };
    (rows, x, cy as u16)
}

/// A shell line's caret (T-1211): the `!` that leads it, in the `err` red,
/// bold, the ink of an interrupting send (`interrupt_ink`). Every agent's
/// box marks its shell mode in a colour of its own; the board spends one it
/// already spends, so the one-saturated-colour law is untouched.
pub(super) fn shell_ink(theme: &Theme) -> Style {
    theme.err_text().add_modifier(Modifier::BOLD)
}

/// An ask field holding a lone `!` (T-1211): what goes after it.
pub(super) const SHELL_PLACEHOLDER: &str = "shell command";

/// The delivery row's words for a shell line (T-1211): Enter runs it.
const SHELL: &str = " ∙ shell command";
/// `SHELL` on a card too narrow for it.
const SHELL_SHORT: &str = " ∙ shell";

/// What a blank Enter would do in the seat's own words (see
/// `render_ask_field`), for the empty field's placeholder: the board card's
/// and the ticket page's, over a pane (`ticket::composer_row`, T-1143).
pub(crate) fn ask_placeholder(
    app: &crate::app::App,
    target: &crate::app::AskTarget,
    accept_plan: bool,
    queued: bool,
    tier: Option<&str>,
) -> &'static str {
    // A helper by its name (T-2034): the field says whom it asks.
    let helper = app.target_helper(target).map(|n| mesimon_core::keymap::HelperWords::of(&n));
    let Some(seat) = target.seat() else {
        return if helper.is_some() { "start on its prompt" } else { "ask agent" };
    };
    let starts = app.board.seat(seat).is_none();
    let tier_picked = app.field_tier_word(Some(target), tier).is_some();
    if app.sending_plan_back() {
        "tell agy what to change"
    } else if accept_plan {
        "enter accepts the plan"
    } else if app.ticket_queued(seat) && !app.field_agy_plan() && !(starts && !queued) {
        if tier_picked {
            "enter sets tier"
        } else {
            "enter drops"
        }
    } else if let Some(h) = helper {
        if app.ticket_unprompted(seat) {
            "send its prompt"
        } else {
            h.ask()
        }
    } else if starts {
        if tier_picked {
            "enter sets tier"
        } else if !app.open_examples().is_empty() {
            "what should it do?"
        } else {
            "start on the title"
        }
    } else if app.ticket_unprompted(seat) {
        "send the brief"
    } else {
        "ask agent"
    }
}

/// The whole ask field for one ticket's seat — the prompt row and, when the
/// seat has a delivery to name, the row under it — with the cursor's x
/// offset in the prompt row. The board card (under the card) and the ticket
/// page (under the zone's content, T-476) draw the same rows from here, so
/// the two surfaces cannot say different things about one seat. Over a
/// pane the page types on the pane's own composer row instead
/// (`ticket::composer_row`, T-1143), from the same words.
///
/// The placeholder is what a blank Enter would do, in the seat's own words,
/// and by the same rule `commit_input` judges it: drop the entry that is
/// waiting, start the agent on the title where the seat is empty and the
/// toggle says now (T-294), send the brief where the seat never took a
/// prompt (T-603), accept the plan at `accept plan` (T-420), or nothing at
/// all.
#[allow(clippy::too_many_arguments)] // the field's state, spelled out; two call sites
pub(super) fn render_ask_field(
    ctx: &CardCtx,
    app: &crate::app::App,
    target: &crate::app::AskTarget,
    buffer: &EditBuffer,
    (queued, immediately): (bool, bool),
    accept_plan: bool,
    plan: bool,
    tier: Option<&str>,
    room: AskRoom,
) -> (Vec<Line<'static>>, u16, u16) {
    let placeholder = ask_placeholder(app, target, accept_plan, queued, tier);
    let (mut rows, x_off, y_off) = render_prompt_rows(ctx, buffer, placeholder, room);
    // The delivery row, where the ask can wait (2026-09-04): after the
    // field, so the cursor row is unchanged. Plan mode (T-434) shows on the
    // same row, so a seat that cannot wait — a worktree ticket's empty seat
    // — still gets the row while the flag is on.
    let tier_word = app.field_tier_word(Some(target), tier);
    if app.target_queueable(target) || plan || tier_word.is_some() {
        rows.extend(render_ask_mode(
            ctx,
            if app.sending_plan_back() {
                "send plan back"
            } else {
                crate::app::App::ask_mode_word(accept_plan, queued, immediately, plan)
            },
            app.ask_mode_cycles(target),
            tier_word.as_deref(),
            app.ask_interrupts(target, (queued, immediately), accept_plan, plan),
            crate::app::App::shell_line(buffer.as_str()),
        ));
    }
    (rows, x_off, y_off)
}

/// What a tier whose agent this machine lacks says after its name, and the
/// same words where they stand alone.
pub(super) const MISSING_SUFFIX: &str = " ∙ not installed here";
pub(super) const MISSING: &str = "not installed here";

/// The composer's workspace and tier selector rows (M4, T-1535): git glyph +
/// workspace (`shift+tab`), plus plan mode and the selected tier (`^r`) when
/// tiers can cycle — side by side on wide columns, or wrapped onto dim
/// selector line(s) underneath on narrow 29-cell columns so neither
/// `shift+tab`, `plan mode`, nor a 16-char tier name ever clips off-screen.
pub(super) fn render_workspace_selector(
    ctx: &CardCtx,
    workspace: Option<mesimon_core::board::WorkspaceStrategy>,
    plan: bool,
    tier_word: Option<&str>,
    tier_key: Option<&str>,
) -> Vec<Line<'static>> {
    let theme = ctx.theme;
    let dim1 = Style::default().fg(theme.sel.dim1);
    let dim2 = Style::default().fg(theme.sel.dim2);
    let word = match workspace {
        Some(mesimon_core::board::WorkspaceStrategy::Worktree) => "worktree",
        Some(mesimon_core::board::WorkspaceStrategy::AdoptExisting) => "adopt",
        Some(mesimon_core::board::WorkspaceStrategy::SharedCheckout) | None => "shared",
    };
    let lead = crate::tags::BAR + 1;
    let w = ctx.width as usize;
    let budget = w.saturating_sub(lead);
    // No `(default)` tail when the pick is the column's own (T-766): the
    // word is the workspace the ticket gets, wherever it came from.
    let mut row1 = vec![Span::raw(" ".repeat(lead)), Span::styled(format!("⎇ {word}"), dim1)];
    let hint = "  shift+tab";
    if super::spans_width(&row1) + hint.width() < w {
        row1.push(Span::styled(hint, dim2));
    }

    // A missing provider can add more cells than the whole selector.
    // Preserve both the tier key and the complete mark on narrow cards.
    let mut mark_under = false;
    let tier_spans = tier_word.map(|tier| {
        let tier = if tier.width() + tier_key.map_or(0, |k| k.width() + 2) > budget {
            tier.strip_suffix(MISSING_SUFFIX).inspect(|_| mark_under = true).unwrap_or(tier)
        } else {
            tier
        };
        let shown = crate::text::truncate(tier, budget.max(1));
        let mut s = vec![Span::styled(shown, dim1)];
        if let Some(key) = tier_key {
            let kh = format!("  {key}");
            if lead + super::spans_width(&s) + kh.width() <= w {
                s.push(Span::styled(kh, dim2));
            }
        }
        s
    });

    let mut rows = match (plan, tier_spans) {
        (false, None) => vec![Line::from(row1).style(theme.selected_row())],
        (true, None) => {
            let clause = " ∙ plan mode";
            if super::spans_width(&row1) + clause.width() < w {
                row1.push(Span::styled(clause, dim1));
                vec![Line::from(row1).style(theme.selected_row())]
            } else {
                vec![
                    Line::from(row1).style(theme.selected_row()),
                    Line::from(vec![Span::raw(" ".repeat(lead)), Span::styled("plan mode", dim1)])
                        .style(theme.selected_row()),
                ]
            }
        }
        (false, Some(ts)) => {
            if super::spans_width(&row1) + " ∙ ".width() + super::spans_width(&ts) < w {
                row1.push(Span::styled(" ∙ ", dim2));
                row1.extend(ts);
                vec![Line::from(row1).style(theme.selected_row())]
            } else {
                let mut row2 = vec![Span::raw(" ".repeat(lead))];
                row2.extend(ts);
                vec![
                    Line::from(row1).style(theme.selected_row()),
                    Line::from(row2).style(theme.selected_row()),
                ]
            }
        }
        (true, Some(ts)) => {
            let both_w = "plan mode".width() + " ∙ ".width() + super::spans_width(&ts);
            if super::spans_width(&row1) + " ∙ ".width() + both_w < w {
                row1.push(Span::styled(" ∙ plan mode", dim1));
                row1.push(Span::styled(" ∙ ", dim2));
                row1.extend(ts);
                vec![Line::from(row1).style(theme.selected_row())]
            } else if lead + both_w <= w {
                let mut row2 = vec![
                    Span::raw(" ".repeat(lead)),
                    Span::styled("plan mode", dim1),
                    Span::styled(" ∙ ", dim2),
                ];
                row2.extend(ts);
                vec![
                    Line::from(row1).style(theme.selected_row()),
                    Line::from(row2).style(theme.selected_row()),
                ]
            } else {
                let row2 = vec![Span::raw(" ".repeat(lead)), Span::styled("plan mode", dim1)];
                let mut row3 = vec![Span::raw(" ".repeat(lead))];
                row3.extend(ts);
                vec![
                    Line::from(row1).style(theme.selected_row()),
                    Line::from(row2).style(theme.selected_row()),
                    Line::from(row3).style(theme.selected_row()),
                ]
            }
        }
    };
    if mark_under {
        rows.push(
            Line::from(vec![Span::raw(" ".repeat(lead)), Span::styled(MISSING, dim2)])
                .style(theme.selected_row()),
        );
    }
    rows
}

/// The ask field's delivery row (2026-09-04): `now` or `queued`, Shift+Tab
/// cycles — the composer's workspace row, for the field under a card. It
/// said ` ∙ blank enter drops` on a reopened ask until T-241 (2026-09-05):
/// 39 cells, cut to `dr` on a narrow column. The emptied field's
/// placeholder carries that word now (`render_prompt`).
/// `cycles` is whether Shift+Tab is live on the row (T-420: not on a plan
/// dialog, where the one stop is `accept plan`); the hint goes with it.
/// `interrupts` (T-1188, `App::ask_interrupts`): the row adds
/// `INTERRUPTS` and flashes as the armed delete does (`interrupt_lit`).
/// `shell` (T-1211): the words are a shell line, and the row says so.
pub(super) fn render_ask_mode(
    ctx: &CardCtx,
    word: &'static str,
    cycles: bool,
    tier_word: Option<&str>,
    interrupts: bool,
    shell: bool,
) -> Vec<Line<'static>> {
    let theme = ctx.theme;
    let lit = interrupts && theme.delete_lit(ctx.spin);
    let ink = if lit { interrupt_ink(theme) } else { Style::default().fg(theme.sel.dim1) };
    let lead = crate::tags::BAR + 1;
    let said = ask_said(word, shell, interrupts, Some((ctx.width as usize).saturating_sub(lead)));
    let mut spans = vec![Span::raw(" ".repeat(lead)), Span::styled(said, ink)];
    // Keep selector words whole, including the delivery toggle. With
    // a long tier or plan mode the mark may need a third row.
    let hint = "  shift+tab";
    let width = ctx.width as usize;
    let dim = Style::default().fg(theme.sel.dim2);
    let row_style = if lit { theme.delete_row() } else { theme.selected_row() };
    if let Some(name) = tier_word.and_then(|t| t.strip_suffix(MISSING_SUFFIX)) {
        let mut rows = Vec::new();
        let mut add = |separator: &str, word: &str, style| {
            if super::spans_width(&spans) + separator.width() + word.width() <= width {
                spans.push(Span::styled(format!("{separator}{word}"), style));
            } else {
                rows.push(Line::from(std::mem::take(&mut spans)).style(row_style));
                spans.push(Span::raw(" ".repeat(lead)));
                spans.push(Span::styled(word.to_owned(), style));
            }
        };
        add(" ∙ ", name, Style::default().fg(theme.sel.dim1));
        if cycles {
            add("  ", "shift+tab", dim);
        }
        add(" ∙ ", MISSING, dim);
        rows.push(Line::from(spans).style(row_style));
        return rows;
    }
    // `^r` (T-443): the tier the words switch the agent to.
    if let Some(tier) = tier_word {
        spans.push(Span::styled(format!(" ∙ {tier}"), Style::default().fg(theme.sel.dim1)));
    }
    // The warning and a shell line's words (T-1211) keep their words whole;
    // the key goes where it would not fit.
    let whole = !(interrupts || shell);
    if cycles && (whole || super::spans_width(&spans) + hint.width() < width) {
        spans.push(Span::styled(hint, dim));
    }
    vec![Line::from(spans).style(row_style)]
}

/// The timing row's words, on the card, the ticket page and the ask room:
/// `word`, then that Enter runs them as a shell line (T-1211), then what
/// Enter does to a running turn (T-1188). `room` is a card's cells for them,
/// a column's width: the short form goes where the whole one would be cut.
pub(super) fn ask_said(word: &str, shell: bool, interrupts: bool, room: Option<usize>) -> String {
    let mut said = word.to_string();
    for (on, whole, short) in
        [(shell, SHELL, SHELL_SHORT), (interrupts, INTERRUPTS, INTERRUPTS_SHORT)]
    {
        if on {
            let fits = room.is_none_or(|room| said.width() + whole.width() < room);
            said.push_str(if fits { whole } else { short });
        }
    }
    said
}

/// The timing row's words over a running turn (T-1188): `immediately`
/// says what Enter does to the agent.
const INTERRUPTS: &str = " ∙ interrupts the agent";
/// `INTERRUPTS` on a card too narrow for it.
const INTERRUPTS_SHORT: &str = " ∙ interrupts";

/// The lit phase's ink on an interrupting timing row (T-1188): the armed
/// delete's title, `err` bold, on its `delete_row` ground. Colours the diff
/// already spends, so the one-saturated-colour law is untouched.
pub(super) fn interrupt_ink(theme: &Theme) -> Style {
    theme.err_text().add_modifier(Modifier::BOLD)
}

/// The card's state glyph (T-1834: and a ticket key's tip, which names the
/// same mark): the needs-you producers over the sessions' own glyph, the
/// done mark's decay once seen and the owed mark over a still slot.
/// `crown_wake` is a crowned ticket's undelivered wake notice; `unseen` is
/// false for the cursor card and the move ghost, whose ticket is being
/// acked as it is drawn.
#[allow(clippy::too_many_arguments)]
pub(super) fn state_glyph(
    ticket: &Ticket,
    sessions: &[&SessionRecord],
    terminal_busy: bool,
    wt: Option<&mesimon_core::command::WorktreeItem>,
    crown_wake: bool,
    elsewhere: &std::collections::HashSet<String>,
    unseen: bool,
    owed: bool,
    waits: &mesimon_core::board::CrownWaits,
    show_wait: bool,
    tier: glyphs::Tier,
    spin: usize,
) -> Option<(char, Register)> {
    // A ticket back from a snooze that asked to be lit (T-74), or one whose
    // agent raised its hand (T-107), wears the needs-you mark with no
    // session state behind it — the two ticket-level producers of the
    // saturated colour. It outranks the sessions' glyph the way a waiting
    // session outranks a working one: someone asked to be told. A raised
    // hand therefore covers the spinner while its agent works on, which is
    // right — the question is owed whatever the pane is doing, and the
    // ticket page still says what the session is at.
    // Words a launch never delivered (T-570) are the third: the agent sits
    // at an empty prompt and the person is the only way forward.
    let glyph = if crown_wake
        || ticket.is_woke()
        || ticket.attention_hand_by(waits, |h| here(h, elsewhere)).is_some()
        || is_unsent(sessions)
        || sessions.iter().any(|s| s.tasks_need_you && s.state.on_tasks())
    {
        Some(('!', Register::Attn))
    } else {
        glyphs::card_glyph(sessions, terminal_busy, tier, spin).or_else(|| {
            let launching = wt.is_some_and(mesimon_core::command::WorktreeItem::making);
            launching.then(|| (glyphs::launching(tier, spin), Register::Grey))
        })
    };
    // The done mark decays once seen (T-173, the D19 decay 06 §3.6 parked
    // for M6): while the reply it stands for is one the cursor has not been
    // on the card for it is the HEAVY check in the calm register, and the
    // moment it has it is the thin check on the grey ramp — shape and
    // loudness both step down (author 2026-09-04: "play with the glyph
    // itself"). `Calm` was always defined as "done-UNSEEN"; this is the half
    // that makes the word true. No cell is spent: a `◊` beside the title
    // shipped for an hour and was cut ("too big, and with the worktree mark
    // it takes too much space"). The caller passes `unseen` false for the
    // cursor card and the move ghost, whose ticket is being acked as it is
    // drawn.
    let glyph = match glyph {
        Some((_, Register::Calm)) if unseen => Some((glyphs::done_unread(tier), Register::Calm)),
        Some((g, Register::Calm)) => Some((g, Register::Grey)),
        other => other,
    };
    // Mesimon owes this ticket an action — a queued ask, a train merge or
    // rebase ask (2026-09-04) — and the card says so on every card, not only
    // the cursor's: the slow owed mark over a still or empty glyph slot,
    // never over a moving or a loud one (`glyphs::queued_over`).
    if owed {
        glyphs::queued_over(glyph, tier, spin)
    } else if show_wait
        && glyph.is_none_or(|(g, reg)| {
            !matches!(reg, Register::Attn | Register::Err) && glyphs::is_still_mark(g, tier)
        })
        && ticket.marks().any(|r| waits.quiet(ticket.id, r))
    {
        Some((glyphs::bolt(tier).chars().next().expect("one cell"), Register::Grey))
    } else {
        glyph
    }
}

pub(super) fn register_style(theme: &Theme, reg: Register) -> Style {
    match reg {
        Register::Attn => theme.attn_text(),
        Register::Err => theme.err_text(),
        Register::Calm => theme.calm_text(),
        Register::Grey => theme.dim2(),
        Register::Dormant => theme.dim3(),
    }
}

/// The card's pull-request brief (T-739) as drawn on line 2: one glyph and
/// number per PR, newest first, in at most half of `t_cells`; past that the
/// oldest fold into a count. Empty with no PRs. `board.rs` matches these
/// spans on the drawn line to give the brief its click (T-759).
pub(super) fn brief_spans(
    theme: &Theme,
    prs: &[(String, Register)],
    t_cells: usize,
) -> Vec<Span<'static>> {
    if prs.is_empty() {
        return Vec::new();
    }
    let budget = t_cells / 2;
    let mut keep = prs.len();
    let width_of = |n: usize| -> usize {
        let items: usize = prs[..n].iter().map(|(s, _)| s.width()).sum();
        let more = if n < prs.len() { format!(" +{}", prs.len() - n).width() } else { 0 };
        items + n.saturating_sub(1) + more
    };
    while keep > 1 && width_of(keep) > budget {
        keep -= 1;
    }
    let mut spans = Vec::new();
    for (i, (text, reg)) in prs[..keep].iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw(" "));
        }
        let mut graphemes = text.chars();
        let mark = graphemes.next().map(|c| c.to_string()).unwrap_or_default();
        let label: String = graphemes.collect();
        spans.push(Span::styled(mark, register_style(theme, *reg)));
        spans.push(Span::styled(label, theme.dim2()));
    }
    if keep < prs.len() {
        spans.push(Span::styled(format!(" +{}", prs.len() - keep), theme.dim2()));
    }
    spans
}

/// What the card's pull-request line says in the room left of its marks
/// (T-794), about the newest open PR, else the newest — the leftmost mark:
/// the page's clauses (`ticket::pr_clauses`) in fewer words, since the mark
/// beside them says it is a pipeline, and `draft` last, the one state no
/// mark spells. A running pipeline is its job's name alone, or `running`,
/// and the flag says so: the line shimmers for it. `passed` is said only
/// while `passed_news` holds (T-803): a few seconds after it turned, then
/// the mark says it alone. Only the furthest stage is named: the review,
/// `merged`, or the last environment reached. A card whose PRs are all closed
/// (`App::card_prs`, T-797) says `closed`. `None` with nothing to say.
pub(super) fn pr_words(
    prs: &[&mesimon_core::command::PrItem],
    passed_news: impl Fn(&mesimon_core::command::PrItem) -> bool,
) -> Option<(String, bool)> {
    use mesimon_core::text::scrub_cells;
    let p = prs.iter().find(|p| matches!(p.state.as_str(), "open" | "draft")).or(prs.first())?;
    if p.state == "closed" {
        return Some(("closed".into(), false));
    }
    let mut words = Vec::new();
    let job = p.job.as_deref().map(|j| scrub_cells(j, false)).filter(|j| !j.is_empty());
    match (p.pipeline.as_str(), job) {
        ("running", Some(job)) => words.push(job),
        ("running", None) => words.push("running".into()),
        (word @ ("failed" | "waiting" | "cancelled"), Some(job)) => {
            words.push(format!("{word}: {job}"))
        }
        (word @ ("failed" | "waiting" | "cancelled"), _) => words.push(word.into()),
        ("passed", _) if passed_news(p) => words.push("passed".into()),
        _ => {}
    }
    words.extend(super::ticket::pr_state_clauses(p, true));
    if p.state == "draft" {
        words.push(p.state.clone());
    }
    if words.is_empty() {
        return None;
    }
    Some((crate::text::one_line(&words.join(" ∙ ")), p.pipeline == "running"))
}

/// The fewest cells the PR line's words are drawn in (T-794); in less, the
/// marks stand alone.
const PR_WORDS_MIN: usize = 6;

/// Render one card. `selected` is the cursor card (accordion), `held` is the
/// MOVE ghost — the held card carries `bar.cursor` in the target column
/// (06 §10.13). `marquee_ms` is ms since the cursor landed on this card
/// (cursor card only) — it drives the truncated-title reveal. `peek` is the
/// sanitized latest assistant reply (cursor card, peek toggle on): wrapped
/// under the session rows, a deliberate sentence in the accordion — 07 §4.3's
/// "never sentences" is amended for this opt-in toggle (STALE-MAP).
/// The card's right-side worktree mark (M4): branch glyph + one state char.
enum WtTone {
    Quiet,
    /// Conflict/error — something is wrong.
    Err,
    /// Commits waiting — merge available (a suggestion, calm register).
    Ready,
    /// Asked for, nothing cut yet — a step under quiet (T-309).
    Dormant,
}

fn worktree_mark(
    ticket: &Ticket,
    wt: Option<&mesimon_core::command::WorktreeItem>,
    ascii: bool,
) -> Option<(String, WtTone)> {
    let tier = if ascii { Tier::Ascii } else { Tier::Unicode };
    // The glyph and the arrows are the header's too (T-124): one home.
    let g = branch_mark(tier);
    let (up, down) = (ahead_mark(tier), behind_mark(tier));
    let dots = if ascii { '.' } else { '…' };
    let check = merged_mark(tier);
    let Some(w) = wt else {
        // Asked for, not cut yet (T-309). The workspace is a choice the
        // ticket carries from the moment it is minted and the worktree is
        // only cut at the first spawn, so between the two the card said
        // NOTHING — and shift+tab on the board, which is what put that
        // choice on this screen, had no answer to show for itself. One dot
        // against `queued`'s three, in the dormant register: less than
        // being provisioned, which is what it is.
        let planned =
            ticket.workspace_strategy() == mesimon_core::board::WorkspaceStrategy::Worktree;
        let dot = if ascii { '.' } else { '·' };
        return planned.then(|| (format!("{g}{dot}"), WtTone::Dormant));
    };
    Some(match w.status.as_str() {
        "queued" | "provisioning" => (format!("{g}{dots}"), WtTone::Quiet),
        _ if w.setup_failure().is_some() => (format!("{g}x"), WtTone::Err),
        "error" => (format!("{g}x"), WtTone::Err),
        // A copied branch can have commits waiting before its first checkout.
        "evicted" if w.ahead == 0 || w.merged => (format!("{g}-"), WtTone::Quiet),
        _ if w.conflict => (format!("{g}!"), WtTone::Err),
        _ if w.merged => (format!("{g}{check}"), WtTone::Quiet),
        // Main moved past this branch. Keep the direction visible, but only
        // color commits that are waiting to merge; the moved base is not work.
        _ if w.needs_rebase => {
            (format!("{g}{down}"), if w.ahead > 0 { WtTone::Ready } else { WtTone::Quiet })
        }
        _ if w.ahead > 0 => (format!("{g}{up}"), WtTone::Ready),
        // Nothing to report — and the trailing space is load-bearing: the
        // mark is right-aligned against the fixed age slot, so a one-cell
        // form would put THIS card's glyph a column right of every other
        // card's and hand the freed cell back to the title. The glyph's
        // column is the anchor; the state char sits in a slot beside it,
        // empty here.
        _ => (format!("{g} "), WtTone::Quiet),
    })
}

/// What the crown (T-411) has to say on a card. `Holder` is the one card
/// wearing it, `sweep` the ms since the crowning while its title still
/// sweeps (T-442); `Touched` is a card the crown just edited, lit with the
/// word for what was done — and `land`, while the board's lightning is on
/// (T-544), where the bolt's landing is on its title;
/// `Residue` is the quiet mark that light leaves until the cursor rests on
/// the card, the unread done mark's rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CrownMark<'a> {
    None,
    Holder { sweep: Option<u64>, wake: Option<mesimon_core::board::CrownWakeNotice> },
    Touched { action: &'a str, land: Option<Land> },
    Residue,
}

/// The bolt's landing on a touched card (T-544): what it does to the
/// title, and how long ago it landed — negative while the bolt is still on
/// its way, when the card looks as it did before the touch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Land {
    pub kind: LandKind,
    pub ms: i64,
}

/// A title under the bolt's landing (T-544), one span a grapheme: a letter
/// the landing has not written, or has burnt away, is a blank of its width
/// on the row's own ground.
fn landed_spans(theme: &Theme, run: &Landing, text: &str) -> Vec<Span<'static>> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut at = 0;
    text.graphemes(true)
        .map(|g| {
            let cell = at;
            at += g.width();
            match theme.crown_land(run, cell) {
                Some(style) => Span::styled(g.to_string(), style),
                None => Span::raw(" ".repeat(g.width())),
            }
        })
        .collect()
}

/// Text under the crowning's sweep (T-442), one span a grapheme. `first` is
/// the column of the text's first cell in the swept run, so a run drawn in
/// pieces sweeps as one.
pub(super) fn swept_spans(
    theme: &Theme,
    run: &CrownSweep,
    text: &str,
    first: usize,
) -> Vec<Span<'static>> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut at = first;
    text.graphemes(true)
        .map(|g| {
            let style = theme.crown_sweep(run, at);
            at += g.width();
            Span::styled(g.to_string(), style)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)] // two call sites; a params struct would just rename the args
pub(super) fn render(
    ctx: &CardCtx,
    ticket: &Ticket,
    sessions: &[&SessionRecord],
    terminal_busy: bool,
    wt: Option<&mesimon_core::command::WorktreeItem>,
    selected: bool,
    held: bool,
    trail: bool,
    marquee_ms: Option<u64>,
    open: bool,
    peek: Option<&crate::peek::Peek>,
    tags: &[crate::tags::Painted],
    doomed: bool,
    archiving: bool,
    unseen: bool,
    snooze: Option<&str>,
    owed: bool,
    owed_row: Option<&str>,
    ship_row: Option<&str>,
    owed_keys: Option<(&[&'static mesimon_core::keymap::Binding], &mesimon_core::keymap::Ctx)>,
    editor: Option<&str>,
    crown: CrownMark<'_>,
    tier_word: Option<&str>,
    corner: Option<String>,
    summary: Option<&crate::app::TicketSummary>,
    summary_keys: Option<&[&'static mesimon_core::keymap::Binding]>,
    summary_pulse: Option<(u64, Option<mesimon_core::summary::Count>)>,
    summary_underline: bool,
    fresh: Option<(&str, u64, bool)>,
    prs: &[(String, Register)],
    pr_words: Option<(&str, Option<u64>)>,
    wake: bool,
    moved: bool,
    ghost: bool,
    collect: Option<bool>,
    remote: Option<&str>,
    repeated: Option<&mesimon_core::board::RepeatedAsks>,
) -> (Vec<Line<'static>>, Option<crate::tags::StripeEnd>) {
    let theme = ctx.theme;
    let t_cells = (ctx.width as usize).saturating_sub(crate::tags::BAR + 2);
    let tier = theme.glyph_tier();
    // The `z` chord is armed on this card: it opens and names the preset on
    // a row of its own, the way a quick tag opens the card it tagged.
    let open = open || snooze.is_some();
    // A table row opens one line, never the accordion (T-1240): `open` is
    // what it asks for, and the card is drawn closed under it.
    let (open, row_open) = if ctx.row { (false, open) } else { (open, open) };
    // The `d` chord is armed on this card: it flashes as a deletion — the
    // diff's del tint under an `err` title — until the second `d` or the
    // cancel, on the MOVE ghost's cadence (`Theme::delete_lit`).
    let doomed = doomed && theme.delete_lit(ctx.spin);
    // The `a` chord is armed on this card (T-545): it fades to the move
    // trail's semi-transparent look and back (`Theme::archive_faded`). The
    // faded phase IS a trail, and it gives up the cursor surface — but not
    // the accordion, which `selected` keeps open so the column never jumps.
    let fading = archiving && theme.archive_faded(ctx.spin);
    let trail = trail || fading;
    // The launch window starts at the keypress, not at the session record.
    // A worktree ticket's first spawn is PARKED while the worktree is cut
    // (~2 s of git, sometimes more), and provisioning is lazy — a queued or
    // in-flight binding IS a parked spawn, and nothing else queues one. So
    // the card carries the same slow arc it will carry a moment later, and
    // Shift+Enter is answered on the frame after the press either way.
    let wake_notice = match crown {
        CrownMark::Holder { wake, .. } => wake,
        _ => None,
    };
    // Incoming words keep the key/tier bolt. A helper's own row
    // carries its wait unless this layout has only a title glyph.
    let incoming = wake && if ctx.row { row_fields_drawn(ctx.width) } else { open };
    let helper_row = !ctx.row
        && !held
        // A selected card with sessions lists helpers even with peek off.
        && (selected || !(trail || doomed))
        && sessions.iter().any(|s| {
            s.role.is_some()
                && ticket
                    .helper_hands
                    .iter()
                    .any(|r| r.is_by(s.id) && ctx.waits.quiet(ticket.id, r))
        });
    let primary_wait = ticket.raised.as_ref().is_some_and(|r| ctx.waits.quiet(ticket.id, r));
    let glyph = state_glyph(
        ticket,
        sessions,
        terminal_busy,
        wt,
        wake_notice.is_some(),
        ctx.elsewhere,
        unseen,
        owed,
        ctx.waits,
        !incoming && (!helper_row || primary_wait),
        tier,
        ctx.spin,
    );
    // A pending move's trail is semi-transparent everything — even an attn
    // card demotes while its ghost is in hand (the ghost carries the weight).
    let attn_card = !trail && matches!(glyph, Some((_, Register::Attn)));
    // Past its mark, which a helper's needs-you raises, the card reads the
    // ticket's own agent (T-2034): a helper has a row of its own.
    let all = sessions;
    let own: Vec<&SessionRecord> = all.iter().copied().filter(|s| s.role.is_none()).collect();
    let sessions = &own[..];
    // A moving card's ghost (T-817) keeps the accordion `selected` gave it
    // under the cursor, which rode the card away: the rows, not the cursor.
    let cursorish = (selected || held) && !fading && !ghost;

    // Only working agents tick the seconds band. A settled card counts in minutes.
    let age = match corner {
        // `$` (T-327): the ticket's estimated cost holds the slot instead —
        // blank where nothing priced was counted.
        Some(word) => (!word.is_empty()).then_some(word),
        None => crate::text::ticket_age_since(ticket)
            .map(|ms| age_slot(ctx.now_ms, ms, sessions.iter().any(|s| glyphs::is_working(s)))),
    };

    // Accent bar weight (06 §2.4a). An alarm card never demotes to
    // dormant/ghost — it holds its state hue in every de-emphasis context
    // (except as a move trail, which is the one whole-card demotion).
    let bar = if trail {
        BarWeight::Ghost
    } else if cursorish {
        BarWeight::Cursor
    } else {
        match glyph {
            Some((_, Register::Attn)) => BarWeight::Live(Register::Attn),
            Some((_, Register::Err)) => BarWeight::Live(Register::Err),
            Some((_, Register::Calm)) => BarWeight::Live(Register::Calm),
            Some((_, Register::Dormant)) => BarWeight::Dormant,
            _ if all.iter().any(|s| s.state.has_pane()) => BarWeight::Live(Register::Grey),
            _ => BarWeight::Dormant,
        }
    };
    // The bar is the TAG channel, and nothing else (author 2026-09-01): state
    // is the glyph's job, and needs-you also has the inverted title row, so a
    // second colour ladder on the bar was saying it twice. Untagged means
    // neutral. The ASCII tiers keep their `: | #` ladder, which is a shape
    // and not a colour, and a move trail still goes ghost with the card.
    let (ladder_ch, state_style) = theme.bar(bar);
    // Selection only changes the neutral bar; tag identity stays full strength.
    let level =
        if cursorish { crate::theme::TagLevel::Selected } else { crate::theme::TagLevel::Rest };
    let bar_base = theme.bar(BarWeight::Dormant).1;
    // Keep the tag gutter on a contrast-checked surface even when the title
    // wears an attention/delete band; a yellow tag must not vanish into gold.
    let bar_surface = if cursorish { theme.selected_bg.or(theme.bg) } else { theme.bg };
    // A second tag ends the stripe (T-1159); a trail's ghost bar wears none.
    // A table row has no row under it for the stripe's end (T-1240): its
    // tags are thin stripes side by side instead (`tags::row_stripes`).
    let stripes = if ctx.row && !trail { crate::tags::row_stripes(theme, tags) } else { None };
    let mut end = (!trail && stripes.is_none())
        .then(|| crate::tags::StripeEnd::new(theme, tags, bar_surface))
        .flatten();
    let bar_spans = || {
        if trail {
            vec![Span::styled(ladder_ch.to_string().repeat(crate::tags::BAR), state_style)]
        } else if let Some((first, _)) = &stripes {
            vec![first.clone()]
        } else if ctx.row {
            // An untagged row's bar is the main tag's shape in its own grey
            // (T-1240), never the full cell.
            crate::tags::bar_spans(theme, ladder_ch, bar_base, tags, level)
                .into_iter()
                .map(crate::tags::thin_bar)
                .collect()
        } else {
            crate::tags::bar_spans(theme, ladder_ch, bar_base, tags, level)
        }
    };

    // ---- line 1: [glyph sp?][crown sp?][title][fill][residue][wt][crown word | age]
    let wt_mark = worktree_mark(ticket, wt, tier == crate::glyphs::Tier::Ascii)
        .filter(|_| wt.is_some() || !ctx.no_worktree);
    let glyph_cells = if glyph.is_some() { 2 } else { 0 };
    // The crown (T-411). Its holder wears the mark before the title — the
    // one card on the board that does, which is what makes it obvious. A
    // card the crown just touched says what was done to it where the age
    // goes, for a beat, and keeps a quiet mark there until the cursor has
    // rested on it. Never the saturated colour: the crown is status, and
    // needs-you is the one demand.
    let crown_glyph = glyphs::crown(tier);
    // While the bolt is on its way the card is as it was (T-544): the word
    // arrives with it.
    let land = match crown {
        CrownMark::Touched { land, .. } => land,
        _ => None,
    };
    let landed = land.is_none_or(|l| l.ms >= 0);
    let crown_word = match crown {
        CrownMark::Touched { action, .. } if landed => Some(format!("{crown_glyph} {action}")),
        _ => None,
    };
    let holder_cells = match crown {
        CrownMark::Holder { .. } => crown_glyph.width() + 1,
        _ => 0,
    };
    let residue_cells = match crown {
        CrownMark::Residue => crown_glyph.width() + 1,
        _ => 0,
    };
    let age_cells = match (&crown_word, &age) {
        (Some(w), _) => w.width() + 1,
        // sp + the 3-cell slot, wider for a cost (`$1.2k`).
        (None, Some(a)) => a.width().max(3) + 1,
        (None, None) => 0,
    };
    let wt_cells = wt_mark.as_ref().map(|(m, _)| m.width() + 1).unwrap_or(0);
    // A teammate's initials (T-335): who made the card's last change, in the
    // quiet register beside the worktree mark's slot. Off the moment this
    // machine changes the ticket again.
    let editor_cells = editor.map(|e| e.width() + 1).unwrap_or(0);
    // The fixed bar budget is independent of how many tags the ticket wears.
    // A table row's fields, and its worktree slot kept whether or not it
    // has a mark, so every row's fields stand in the same cells.
    let row_quiet = if cursorish { Style::default().fg(theme.sel.dim2) } else { theme.dim2() };
    let fields = if ctx.row {
        row_fields(theme, t_cells, tags, tier_word, summary, row_quiet, wake, cursorish)
    } else {
        Vec::new()
    };
    let fields_cells = if fields.is_empty() { 0 } else { super::spans_width(&fields) + 1 };
    let wt_pad =
        if ctx.row && !fields.is_empty() { (ROW_WT + 1).saturating_sub(wt_cells) } else { 0 };
    let title_budget = t_cells.saturating_sub(
        glyph_cells
            + holder_cells
            + residue_cells
            + age_cells
            + wt_cells
            + editor_cells
            + fields_cells
            + wt_pad,
    );
    // A truncated title on the cursor card reveals itself marquee-style.
    let overflow = ticket.title.width().saturating_sub(title_budget);
    let scroll = match (marquee_ms, overflow) {
        (Some(ms), o) if o > 0 => marquee_offset(ms, o),
        _ => 0,
    };
    let title = if wt.is_some_and(|w| w.setup_failure().is_some()) {
        truncate(&format!("Setup failed ∙ {}", ticket.title), title_budget)
    } else if wt.and_then(|w| w.detail.as_deref()) == Some(crate::app::launch::INIT_RUNNING) {
        truncate(&format!("Setup running ∙ {}", ticket.title), title_budget)
    } else if scroll > 0 {
        marquee_window(&ticket.title, title_budget, scroll)
    } else {
        truncate(&ticket.title, title_budget)
    };
    let fill = title_budget.saturating_sub(title.width());

    // Row surface: the inverted needs-you title row beats the cursor surface
    // (06 §2.4b — one row only, `err` never gets a band).
    let row_style = if doomed {
        theme.delete_row()
    } else if attn_card {
        theme.attn_row()
    } else if cursorish {
        theme.selected_row()
    } else {
        Style::default()
    };

    let title_style = if doomed {
        theme.err_text().add_modifier(Modifier::BOLD)
    } else if trail {
        // The original spot of a pending move: semi-transparent.
        theme.dim3()
    } else if attn_card {
        Style::default() // inherits attn_ink from the row
    } else if held || snooze.is_some() {
        // The MOVE ghost blinks in place until dropped or cancelled — the
        // grabbed card must read as "in hand" (STALE-MAP 2026-08-30). The
        // armed SNOOZE borrows it (2026-09-04, "flash while in snooze not
        // confirmed yet"): until Enter or the cancel the card is in hand the
        // same way, about to leave, and the delete's red is a deletion's.
        theme.move_blink(ctx.spin)
    } else if matches!(crown, CrownMark::Holder { .. }) && (!cursorish || theme.paints_tags()) {
        // The holder's title keeps the crown's tint under the cursor too
        // (T-442, "it should stay blue as if not hovered"); the cursor adds
        // only its weight. Below TrueColor the tint is the quiet grey, and
        // the cursor's own ink reads better there.
        let tint = theme.crown_text();
        if cursorish {
            tint.add_modifier(Modifier::BOLD)
        } else {
            tint
        }
    } else if cursorish {
        Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD)
    } else if matches!(crown, CrownMark::Touched { .. }) && landed {
        theme.crown_text()
    } else if moved && glyph.is_none() {
        // A moved card the cursor has not rested on (T-817), with no glyph
        // to carry the mark: its title does.
        Style::default().fg(theme.rest.base).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.rest.base)
    };
    let quiet_style = if trail {
        theme.dim3()
    } else if attn_card {
        Style::default()
    } else if cursorish {
        Style::default().fg(theme.sel.dim2)
    } else {
        theme.dim2()
    };

    let mut spans = bar_spans();
    spans.push(Span::styled(" ".to_string(), Style::default()));
    if let Some((g, reg)) = glyph {
        let gs = if trail {
            theme.dim3()
        } else if attn_card {
            Style::default()
        } else {
            register_style(theme, reg)
        };
        // A moved card the cursor has not rested on (T-817): its glyph is
        // bold until it does. Still, so it never reads as working.
        let gs = if moved && !trail { gs.add_modifier(Modifier::BOLD) } else { gs };
        spans.push(Span::styled(format!("{g} "), gs));
    }
    // The crowning (T-442): a wavefront flows out of the mark and across
    // the title, letter by letter, on the row's own ground — under the
    // cursor too, which is where `^o` leaves it — turning each letter from
    // the title's plain ink to the holder's tint as it passes. One run, mark
    // and title, so the glow crosses the gap between them.
    let sweep = match crown {
        CrownMark::Holder { sweep: Some(elapsed), .. }
            if !(doomed || trail || attn_card || held || snooze.is_some()) =>
        {
            Some(CrownSweep {
                elapsed,
                cells: holder_cells + title.width(),
                before: if cursorish {
                    Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.rest.base)
                },
                after: title_style,
                surface: if cursorish { theme.selected_bg } else { theme.bg },
            })
        }
        _ => None,
    };
    if let CrownMark::Holder { .. } = crown {
        // The mark keeps the tint under the cursor too — the cursor
        // surface recolours the title, and the crown is the one thing on
        // the card that must still read as itself there.
        let cs = if trail || attn_card { quiet_style } else { theme.crown_text() };
        let mark = format!("{crown_glyph} ");
        match &sweep {
            Some(run) => {
                let run = CrownSweep { before: cs, after: cs, ..*run };
                spans.extend(swept_spans(theme, &run, &mark, 0));
            }
            None => spans.push(Span::styled(mark, cs)),
        }
    }
    // The bolt's landing (T-544): a front runs out of the title's first
    // letter, where the bolt struck, on the row's own ground — under the
    // cursor too — and leaves the title lit, dimmed, written in or burnt
    // away by what the crown did. The cursor's ink stays the cursor's.
    let landing = match land {
        Some(l) if !(doomed || trail || attn_card || held || snooze.is_some()) => {
            let plain = if cursorish {
                Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.rest.base)
            };
            let held = match l.kind {
                LandKind::Dim if cursorish => Style::default().fg(theme.sel.dim2),
                LandKind::Dim => theme.dim2(),
                _ if cursorish => plain,
                _ => theme.crown_text(),
            };
            Some(Landing {
                kind: l.kind,
                ms: l.ms,
                cells: title.width(),
                plain,
                held,
                surface: if cursorish { theme.selected_bg } else { theme.bg },
            })
        }
        _ => None,
    };
    // The summary (T-696). Open with the peek on, the cursor card lists
    // its rows under the reply; at rest, and under `P` on every other open
    // card, the row wears the boxes as an underline — from the cell after
    // the bar's pad to the age, the done share as the run and the rest as a
    // fainter track (author: "start from 1 cell after the tag cell and
    // also include the age cell"). Applied to the finished row below. Never
    // on a row that is already saying something louder: the inverted
    // needs-you band, a trail, the delete flash, the move ghost.
    let rows_shown = selected && open && summary.is_some_and(|s| !s.rows.is_empty());
    // A change plays on the underline even while the rows show (the tick
    // from the dialog lands on the cursor card, which is usually open):
    // the wave crosses, and the row is bare again when it is done.
    // Every box ticked with no agent at work — parked, or gone — the job
    // is told and the row is bare (T-860, "too verbose on the board"),
    // once the last tick's wave has crossed. A shell keeps no job.
    let finished = |s: &&crate::app::TicketSummary| {
        s.count.done == s.count.total
            && !all.iter().any(|r| r.kind.is_agent() && r.state.has_pane())
    };
    let under = summary
        // A table row's bar says it (T-1240).
        .filter(|s| summary_underline && s.count.total > 0 && !ctx.row)
        .filter(|s| !finished(s) || summary_pulse.is_some())
        .filter(|_| !rows_shown || summary_pulse.is_some())
        .filter(|_| !(doomed || trail || attn_card || held || snooze.is_some()))
        .map(|s| s.count);
    match (&sweep, &landing) {
        (Some(run), _) => spans.extend(swept_spans(theme, run, &title, holder_cells)),
        (None, Some(run)) => spans.extend(landed_spans(theme, run, &title)),
        (None, None) => spans.push(Span::styled(title, title_style)),
    }
    spans.push(Span::raw(" ".repeat(fill)));
    // The residue sits before the worktree mark (T-807), so the marks and
    // the age keep the columns every other card's do.
    if matches!(crown, CrownMark::Residue) {
        spans.push(Span::styled(format!(" {crown_glyph}"), quiet_style));
    }
    if !fields.is_empty() {
        let fields = if attn_card || trail {
            fields.into_iter().map(|s| Span::styled(s.content, quiet_style)).collect()
        } else {
            fields
        };
        spans.push(Span::raw(" "));
        spans.extend(fields);
        spans.push(Span::raw(" ".repeat(wt_pad)));
    }
    if let Some((m, tone)) = &wt_mark {
        // Trail/attn contexts demote the mark to the quiet tone with the row.
        let style = match tone {
            _ if attn_card || trail => quiet_style,
            WtTone::Err => theme.err_text(),
            WtTone::Ready => register_style(theme, Register::Calm),
            WtTone::Quiet => quiet_style,
            // One step under the quiet register — and under the cursor it is
            // the selected ramp's, like every other quiet thing on the card.
            WtTone::Dormant => {
                if cursorish {
                    Style::default().fg(theme.sel.dim3)
                } else {
                    theme.dim3()
                }
            }
        };
        spans.push(Span::styled(format!(" {m}"), style));
    }
    if let Some(e) = editor {
        spans.push(Span::styled(format!(" {e}"), quiet_style));
    }
    if let Some(w) = &crown_word {
        // The touched card's beat (T-411): the word for what the crown did
        // stands where the age does, in the crown's tint.
        let ws = if trail || attn_card { quiet_style } else { theme.crown_text() };
        spans.push(Span::styled(format!(" {w}"), ws));
    } else if let Some(a) = &age {
        spans.push(Span::styled(format!(" {a:>3}"), quiet_style));
    }
    if let Some(count) = under {
        let from = crate::tags::BAR + 1;
        let to = super::spans_width(&spans);
        spans = underline_row(theme, spans, from, to, cursorish, count, summary_pulse);
    }
    spans.push(Span::raw(" ".to_string()));
    let mut lines = vec![Line::from(spans).style(row_style)];
    // The rows under the title wear the card's surface (T-788): the cursor
    // card's band, never the needs-you row's — that is one row only.
    let acc_style = if doomed {
        theme.delete_row()
    } else if cursorish {
        theme.selected_row()
    } else {
        Style::default()
    };

    // A resting card's new reply (T-720): what its agent said that the
    // person has not been on the card for, one line under the title in the
    // quiet ink, fading in from the ground left to right as it arrives
    // (`Theme::reply_reveal`). Closed cards only — an open one shows the
    // reply whole — and never on the cursor, the move ghost, a trail or the
    // delete flash: the first two are being looked at, the others are
    // saying something else.
    // The ticket's pull requests (T-739): one glyph and number per PR,
    // newest first, right-aligned under the age slot the way the worktree
    // mark is on line 1. At most half the content width; past that the
    // oldest fold into a count. It shares line 2 with a new reply: the
    // reply keeps the left and is cut against the brief, never a third
    // line. Not on a trail or the delete flash, which say something else.
    let brief: Vec<Span<'static>> =
        if trail || doomed { Vec::new() } else { brief_spans(theme, prs, t_cells) };
    let brief_w = super::spans_width(&brief);
    let brief_room = if brief_w > 0 { brief_w + 1 } else { 0 };
    // An open card draws the brief on its own row instead (T-789), under
    // the reply, the boxes and the running step and over the tags (T-829):
    // the card reads title, then what the agent said, then where the work
    // went.
    let brief_last = open && !held && brief_w > 0;
    // Where no reply holds the line (T-794), the room left of the marks
    // says what the newest PR is at — the running job, the failing one, a
    // conflict, a review — in the marks' quiet ink, a running pipeline's
    // words under a shimmer. Cut against the marks like a reply.
    // `lead` is what the merge train owes the card (T-829), said first and
    // a step brighter: it is the next thing to happen to the branch.
    let words_row = |row: &mut Vec<Span<'static>>, lead: Option<&str>| {
        if lead.is_none() && pr_words.is_none() {
            return;
        }
        let gap = if brief_room > 0 { brief_room + 1 } else { 0 };
        let mut room = t_cells.saturating_sub(glyph_cells + gap);
        if room < PR_WORDS_MIN {
            return;
        }
        row.push(Span::raw(" ".repeat(glyph_cells)));
        let ramp = if cursorish { &theme.sel } else { &theme.rest };
        if let Some(lead) = lead {
            let lead = truncate(lead, room);
            room = room.saturating_sub(lead.width());
            row.push(Span::styled(lead, Style::default().fg(ramp.dim1)));
            if pr_words.is_none() || room < 3 + PR_WORDS_MIN {
                return;
            }
            row.push(Span::styled(" ∙ ", Style::default().fg(ramp.dim2)));
            room -= 3;
        }
        let Some((words, shimmer)) = pr_words else { return };
        let words = truncate(words, room);
        if let Some(now) = shimmer {
            super::shimmer_words(row, theme, ramp, now, &words);
        } else {
            row.push(Span::styled(words, Style::default().fg(ramp.dim2)));
        }
    };
    let brief_row = |brief: Vec<Span<'static>>| {
        let mut row = bar_spans();
        row.push(Span::raw(" "));
        words_row(&mut row, None);
        let used = super::spans_width(&row);
        row.push(Span::raw(" ".repeat((ctx.width as usize).saturating_sub(used + brief_w + 1))));
        row.extend(brief);
        row.push(Span::raw(" "));
        Line::from(row).style(acc_style)
    };
    let mut drew_line2 = brief_last;
    // Why the mark is up (T-107), in the agent's own words, under the title
    // of every card that wears it (T-865, the author: "right now user has to
    // go inside the agent to find out what's the matter"): pinned until the
    // hand comes down, never faded, and in the needs-you colour, the one
    // demand on the board speaking for itself. It holds line 2 over a new
    // reply, which is the transcript's and waits; the PR marks keep their
    // place beside it. Not on a trail, the delete flash or the move ghost,
    // which say something else.
    let raised = ticket
        .attention_hand_by(ctx.waits, |h| here(h, ctx.elsewhere))
        .map(|a| a.0)
        .filter(|_| !(trail || doomed || held));
    // The newest open hand stays in view (T-2142); ` +N` counts the earlier
    // ones, and the words give up the cells it needs.
    let more = match ticket.hand_more_by(|h| here(h, ctx.elsewhere)) {
        0 => String::new(),
        n => format!(" +{n}"),
    };
    let failure =
        sessions.iter().find_map(|s| s.resume_failure()).filter(|_| !(trail || doomed || held));
    let quota = sessions
        .iter()
        .find(|s| {
            s.kind == SessionKind::Agy
                && s.state == SessionState::RequiresAction { reason: Reason::QuotaResume }
        })
        .filter(|_| !(trail || doomed || held))
        .map(|s| {
            let detail = mesimon_core::text::scrub_cells(s.detail.as_deref().unwrap_or(""), false);
            if let Some(at) = detail.find("Resets in ").or_else(|| detail.find("Resets at ")) {
                let reset = detail[at..].split('.').next().unwrap_or_default();
                format!("quota ∙ {reset}")
            } else {
                "quota".into()
            }
        });
    let notice = raised
        .map(|r| (r, theme.attn_text()))
        .or_else(|| failure.map(|why| (why, register_style(theme, Register::Err))))
        .or_else(|| {
            (sessions.iter().any(|s| s.on_agy_sign_in()) && !(trail || doomed || held))
                .then(|| (mesimon_core::board::AGY_SIGN_IN, theme.attn_text()))
        })
        .or_else(|| quota.as_deref().map(|line| (line, theme.attn_text())))
        .or_else(|| {
            wake_notice
                .filter(|_| !(trail || doomed || held))
                .map(|n| (n.words(), theme.attn_text()))
        });
    if let Some((message, style)) = notice {
        let room = if brief_last { 0 } else { brief_room };
        let suffix = if raised.is_some() { more.as_str() } else { "" };
        let words = truncate(message, t_cells.saturating_sub(glyph_cells + room + suffix.width()));
        let mut row = bar_spans();
        row.push(Span::raw(" ".repeat(1 + glyph_cells)));
        row.push(Span::styled(format!("{words}{suffix}"), style));
        let shown = if brief_last { Vec::new() } else { brief.clone() };
        let used = super::spans_width(&row) + super::spans_width(&shown);
        row.push(Span::raw(" ".repeat((ctx.width as usize).saturating_sub(used + 1))));
        row.extend(shown);
        row.push(Span::raw(" "));
        lines.push(Line::from(row).style(acc_style));
        drew_line2 = true;
    }
    if let Some((words, ago, crown)) =
        fresh.filter(|_| !(open || cursorish || trail || doomed || notice.is_some()))
    {
        use unicode_segmentation::UnicodeSegmentation;
        // The crown's words (T-783) settle in its tint, a reply in the
        // quiet ink.
        let reveal = if crown { Theme::crown_reveal } else { Theme::reply_reveal };
        let words = truncate(words, t_cells.saturating_sub(glyph_cells + brief_room));
        let cells = words.width();
        let mut row = bar_spans();
        row.push(Span::raw(" ".repeat(1 + glyph_cells)));
        let mut at = 0;
        for g in words.graphemes(true) {
            let w = g.width();
            row.push(match reveal(theme, ago, cells, at) {
                Some(style) => Span::styled(g.to_string(), style),
                None => Span::raw(" ".repeat(w)),
            });
            at += w;
        }
        let used = super::spans_width(&row);
        row.push(Span::raw(" ".repeat((ctx.width as usize).saturating_sub(used + brief_w + 1))));
        row.extend(brief.iter().cloned());
        row.push(Span::raw(" "));
        lines.push(Line::from(row).style(acc_style));
        drew_line2 = true;
    }
    // Another of the person's computers holds the ticket (T-1612 D2): its
    // name and whether it is awake, `Studio · running` or `Studio ·
    // asleep`, in the quiet ink — status, never the saturated colour. It
    // takes line 2 where nothing else does, beside the PR marks, and a row
    // of its own under what does. Not on a table row, a trail or the
    // delete flash.
    if let Some(remote) = remote.filter(|_| !(ctx.row || trail || doomed)) {
        let beside = !drew_line2;
        let room = if beside { brief_room } else { 0 };
        let words = truncate(remote, t_cells.saturating_sub(glyph_cells + room));
        let ink = if cursorish { Style::default().fg(theme.sel.dim2) } else { theme.dim2() };
        let mut row = bar_spans();
        row.push(Span::raw(" ".repeat(1 + glyph_cells)));
        row.push(Span::styled(words, ink));
        let shown = if beside { brief.clone() } else { Vec::new() };
        let used = super::spans_width(&row) + super::spans_width(&shown);
        row.push(Span::raw(" ".repeat((ctx.width as usize).saturating_sub(used + 1))));
        row.extend(shown);
        row.push(Span::raw(" "));
        lines.push(Line::from(row).style(acc_style));
        drew_line2 = true;
    }
    if !drew_line2 && !ctx.row && !trail && !held && !doomed && !ghost {
        let room = t_cells.saturating_sub(glyph_cells + brief_room);
        let words = match ticket.work_notice() {
            Some(reason) => (reason.len() <= room).then_some(reason),
            None => repeated.and_then(|asks| asks.line(room)),
        };
        if let Some(words) = words {
            let mut row = bar_spans();
            row.push(Span::raw(" ".repeat(1 + glyph_cells)));
            let ink = if cursorish { theme.sel.dim2 } else { theme.rest.dim2 };
            row.push(Span::styled(words, Style::default().fg(ink)));
            let used = super::spans_width(&row) + brief_w + 1;
            row.push(Span::raw(" ".repeat((ctx.width as usize).saturating_sub(used))));
            row.extend(brief.iter().cloned());
            row.push(Span::raw(" "));
            lines.push(Line::from(row).style(acc_style));
            drew_line2 = true;
        }
    }
    if !drew_line2 && brief_w > 0 {
        lines.push(brief_row(brief.clone()));
    }
    // The helpers at work, in trouble or waiting on someone (T-2034), under
    // whatever the card says of itself; the cursor's card has them on its
    // sessions row instead. A quiet helper is the ticket page's.
    let marked: Vec<_> = all
        .iter()
        .filter(|s| s.role.is_some())
        .filter_map(|s| {
            let waiting =
                ticket.helper_hands.iter().any(|r| r.is_by(s.id) && ctx.waits.quiet(ticket.id, r));
            let asks = asks_person(ticket, s, ctx.elsewhere)
                || (!waiting && ticket.helper_hands.iter().any(|r| r.is_by(s.id)));
            glyphs::helper_mark(s, asks, tier, ctx.spin)
                .or_else(|| {
                    (waiting && !incoming).then(|| {
                        (glyphs::bolt(tier).chars().next().expect("one cell"), Register::Grey)
                    })
                })
                .map(|mark| (*s, mark))
        })
        .collect();
    let shown_by =
        ticket.attention_hand_by(ctx.waits, |h| here(h, ctx.elsewhere)).map(|(_, by)| by);
    let helpers = helpers_first(marked, shown_by);
    if !(selected || trail || held || doomed || ctx.row || helpers.is_empty()) {
        let mut row = bar_spans();
        row.push(Span::raw(" ".repeat(1 + glyph_cells)));
        let ink = Style::default().fg(if cursorish { theme.sel.dim2 } else { theme.rest.dim2 });
        let room = t_cells.saturating_sub(glyph_cells);
        row.extend(session_spans(theme, &helpers, room, ink, ink, None));
        let used = super::spans_width(&row);
        row.push(Span::raw(" ".repeat((ctx.width as usize).saturating_sub(used))));
        lines.push(Line::from(row).style(acc_style));
    }

    // A table row (T-1240) asked open takes one line under its title, never
    // the accordion: what the next key does to it (the armed snooze), what
    // mesimon owes it, else what its agent said last, else its worktree's
    // news — with its pull requests beside, where a closed card has them.
    // A raised hand's line already says the most, and stays.
    let trust_hint = sessions
        .iter()
        .find_map(|s| s.agy_worktree_trust_hint())
        .map(|hint| mesimon_core::text::scrub_cells(hint, false));
    // How a card wears the collection (T-1579), on every road out of here:
    // `collected_row` adds its row, `recede` fades a card left out. The
    // table splices its second stripe between the two, so the row carries
    // it and the fade reaches it.
    let collected_row = |lines: &mut Vec<Line<'static>>| {
        // A collected card (T-1579, the author's design): a row under its title
        // that says so, flashing on the one-second beat the board already keeps
        // (`glyphs::pulse_lit`) — fg on the grey ramp, never SGR blink, and it
        // dims rather than vanishes, so the row keeps its place. A table row
        // has one line under it at most (T-1240): this one, while collected.
        if collect == Some(true) && !trail {
            let ramp = if cursorish { &theme.sel } else { &theme.rest };
            // Mono has no luminance to step: steady, and no beat asked for.
            let ink = if !theme.has_colour() || glyphs::pulse_lit(ctx.spin) {
                ramp.base
            } else {
                ramp.dim3
            };
            let mark = if tier == crate::glyphs::Tier::Ascii { 'v' } else { '✓' };
            let mut all = bar_spans();
            all.push(Span::raw(" ".repeat(1 + glyph_cells)));
            all.push(Span::styled(
                truncate(&format!("{mark} collected"), t_cells.saturating_sub(glyph_cells)),
                Style::default().fg(ink).add_modifier(Modifier::BOLD),
            ));
            let used: usize = super::spans_width(&all);
            all.push(Span::raw(" ".repeat((ctx.width as usize).saturating_sub(used))));
            let row = Line::from(all).style(acc_style);
            if ctx.row {
                lines.truncate(1);
            }
            lines.insert(1.min(lines.len()), row);
        }
    };
    let recede = |lines: &mut Vec<Line<'static>>, end: &mut Option<crate::tags::StripeEnd>| {
        // Every card the collection left out recedes while it exists (T-1579),
        // all of it at once (`Theme::muted`), so the rows keep their geometry.
        // Never the needs-you card: the one saturated colour holds in every
        // de-emphasis context but a move trail. Never the cursor's card, which
        // is about to be read, nor a card mid-gesture, which has its own flash.
        // The bar and the pad beside it are the tag channel: their tints fade
        // into the ground (`Theme::muted_tag`) rather than turn grey, so a
        // receded card still says which tags it wears.
        if collect == Some(false)
            && !(attn_card || cursorish || doomed || archiving || held || ghost)
        {
            for line in lines.iter_mut() {
                line.style = theme.muted(line.style);
                let mut x = 0;
                for span in &mut line.spans {
                    span.style = if x <= crate::tags::BAR {
                        theme.muted_tag(span.style)
                    } else {
                        theme.muted(span.style)
                    };
                    x += span.content.width();
                }
            }
            *end = end.take().map(|e| e.muted(theme));
        }
    };

    if ctx.row {
        if row_open && !held && notice.is_none() {
            let ramp = if cursorish { &theme.sel } else { &theme.rest };
            let (dim, quiet, faint) = (
                Style::default().fg(ramp.dim1),
                Style::default().fg(ramp.dim2),
                Style::default().fg(ramp.dim3),
            );
            let flat = |w: &str| w.split_whitespace().collect::<Vec<_>>().join(" ");
            let words = snooze
                .filter(|_| selected)
                .map(|w| (flat(w), faint))
                .or_else(|| {
                    trust_hint.as_deref().filter(|_| selected).map(|w| (w.to_owned(), faint))
                })
                .or_else(|| owed_row.filter(|_| selected).map(|w| (flat(w), faint)))
                .or_else(|| {
                    peek.and_then(|pk| {
                        pk.card.as_deref().map(|w| (flat(w), if pk.thought { quiet } else { dim }))
                    })
                })
                .or_else(|| wt.and_then(|w| w.detail.as_deref()).map(|w| (flat(w), dim)));
            let room = t_cells.saturating_sub(glyph_cells + brief_room);
            let detail =
                words.map(|(w, ink)| vec![Span::styled(truncate(&w, room), ink)]).or_else(|| {
                    let s = summary.filter(|_| selected)?;
                    let r = s.rows.iter().filter(|r| r.child.is_some()).min_by_key(|r| r.done)?;
                    child_row(s, r, tier, room, if r.done { faint } else { dim })
                });
            if let Some(detail) = detail {
                let mut row = bar_spans();
                row.push(Span::raw(" ".repeat(1 + glyph_cells)));
                row.extend(detail);
                let used = super::spans_width(&row);
                row.push(Span::raw(
                    " ".repeat((ctx.width as usize).saturating_sub(used + brief_w + 1)),
                ));
                row.extend(brief.iter().cloned());
                row.push(Span::raw(" "));
                lines.truncate(1);
                lines.push(Line::from(row).style(acc_style));
            }
        }
        collected_row(&mut lines);
        // The second tag's stripe beside the first, down every row.
        if let Some((_, Some(second))) = &stripes {
            for line in &mut lines {
                crate::tags::blank_cell(line, crate::tags::BAR, second.clone());
            }
        }
        recede(&mut lines, &mut end);
        return (lines, end);
    }

    if held {
        collected_row(&mut lines);
        recede(&mut lines, &mut end);
        return (lines, end);
    }

    // ---- accordion (07 §4.3) ---------------------------------------------
    //
    // The meta row is the TICKET's own metadata — its short key, and the
    // tags it wears — so an open card earns it whether or not there is a
    // transcript to peek: a backlog ticket has no session at all, and that
    // is exactly the card a quick-tag digit lands on. Before this the row
    // was gated on `peek.is_some()`, which is a claim about the AGENT, and
    // the commonest tagged card could never show it. The key rides the same
    // row (T-410): a session says "T-410" and a resting card never did, so
    // the id was one focus away on every card; with `p` on, the cursor card
    // names its own, and `P` names every card's.
    // The ticket's agent tier (T-443) is one of its own facts, and rides
    // the same row where it is not the default, or for a moment after `^r`
    // (`App::card_tier_word`).
    // Its mark opens it too (T-1589): a search preview names no key, and an
    // untagged card on the default tier there would say nothing of it.
    let meta_row = open && (ctx.names_key || !tags.is_empty() || tier_word.is_some() || wake);
    // The cursor card's accordion, or — under `P` (T-237) — a resting card
    // open on its own ground: the tag row and the reply, on the resting ramp,
    // no surface. The session list, the armed snooze and the owed row stay
    // the cursor card's: they are about the selection, not the ticket.
    // The crown answered this card's question (T-569): `answered by T-411:
    // Okta`, the claude's `detail` past its stop, which the daemon keeps
    // until the next state edge. A claude reaches `Running` or `Idle` only
    // through a commit that clears every other detail; a stop's own words
    // are the question, said by the needs-you mark, and a restart's
    // `Unknown` may still hold them.
    let answered_row = sessions
        .iter()
        .filter(|s| s.kind == SessionKind::Claude)
        .filter(|s| matches!(s.state, SessionState::Running | SessionState::Idle { .. }))
        .find_map(|s| s.detail.as_deref());
    // What the merge train owes the card (T-829): the cursor card's, like
    // the owed row, and said on the pull requests' row.
    let ship_words = ship_row.filter(|_| selected);
    let accordion = selected
        && (wt.is_some_and(|w| w.detail.is_some())
            || !all.is_empty()
            || meta_row
            || snooze.is_some()
            || owed_row.is_some()
            || ship_words.is_some()
            || answered_row.is_some()
            || rows_shown);
    let opened = !selected && meta_row;
    let mut ship_drawn = false;
    if accordion || opened {
        let ramp = if cursorish { &theme.sel } else { &theme.rest };
        // A trail is semi-transparent everything, its open rows included.
        let (dim, quiet, faint) = if trail {
            (theme.dim3(), theme.dim3(), theme.dim3())
        } else {
            (
                Style::default().fg(ramp.dim1),
                Style::default().fg(ramp.dim2),
                Style::default().fg(ramp.dim3),
            )
        };
        let mut push = |spans: Vec<Span<'static>>| {
            let mut all = bar_spans();
            all.push(Span::raw(" "));
            all.extend(spans);
            // Pad the interior so the surface paints the full card width.
            let used: usize = super::spans_width(&all);
            all.push(Span::raw(" ".repeat((ctx.width as usize).saturating_sub(used))));
            lines.push(Line::from(all).style(acc_style));
        };

        // The rows read in the order a person asks of a card (T-829, the
        // author: "make sure everything is in the RIGHT place"): what it
        // needs from you, what the agent said, how far along it is, what it
        // is doing now, where the work goes, and last what the ticket is.
        // Each kind has one place, so a card that grows a row grows it where
        // that kind always stands.

        if let Some(detail) = wt.and_then(|w| w.detail.as_deref()) {
            push(vec![Span::styled(
                format!("  {}", truncate(detail, t_cells.saturating_sub(2))),
                dim,
            )]);
        }

        // The armed snooze names its preset first: it is what the next key
        // does to this card, before what the card is.
        if let Some(words) = snooze.filter(|_| selected) {
            let words = truncate(words, t_cells.saturating_sub(glyph_cells));
            push(vec![Span::raw(" ".repeat(glyph_cells)), Span::styled(words, faint)]);
        }
        // What the crown chose for this card's question (T-569), in the
        // board's quiet voice: a decision the person reads, not the agent's
        // own sentence.
        if let Some(words) = answered_row.filter(|_| selected) {
            // An option label is an agent's words: scrubbed before it is drawn.
            let words = mesimon_core::text::scrub_cells(words, false);
            let words = truncate(&words, t_cells.saturating_sub(glyph_cells));
            push(vec![Span::raw(" ".repeat(glyph_cells)), Span::styled(words, quiet)]);
        }
        // What mesimon will do to this card next, and what it waits on —
        // the same slot, the same voice: `queued ∙ after T-12`.
        // A crown's wake held for a client in its pane (T-945) comes as its
        // subject and its reason (`App::card_owed`): one row where the whole
        // fits, else `crown wakes` over the reason, so the release and the
        // bound are never the cells a cut takes.
        let held_for_client = owed_row.filter(|_| selected).and_then(|w| w.split_once('\n'));
        if let Some((lead, reason)) = held_for_client {
            let inner = t_cells.saturating_sub(glyph_cells);
            let whole = format!("{lead} ∙ {reason}");
            let rows =
                if whole.width() <= inner { vec![whole] } else { vec![lead.into(), reason.into()] };
            for words in rows {
                let words = truncate(&words, inner);
                push(vec![Span::raw(" ".repeat(glyph_cells)), Span::styled(words, faint)]);
            }
        } else if let Some(words) = owed_row.filter(|_| selected) {
            let inner = t_cells.saturating_sub(glyph_cells);
            // A held ask's keys ride the same row, right-aligned under the
            // age (T-551, user: "it's not obvious that user needs to press
            // ^y … should be next to the queued message"; T-829: one row):
            // the keymap's words through the footer's own span builder, so a
            // key drawn here is a key that works, and a key that does not
            // fit is dropped whole rather than cut. One too wide for the
            // words' row (`shift+enter resend`) takes the row under them.
            let keys_in = |budget: usize| match owed_keys {
                Some((keys, kctx)) => {
                    let mut spans = super::chrome::hint_spans(keys, kctx, ramp, budget);
                    if trail {
                        for s in &mut spans {
                            s.style = faint;
                        }
                    }
                    spans
                }
                None => Vec::new(),
            };
            let keys = keys_in(inner.saturating_sub(words.width().min(OWED_WORDS_MIN) + 1));
            let under = if keys.is_empty() { keys_in(inner) } else { Vec::new() };
            let keys_w = super::spans_width(&keys);
            // `^y send` beside the words says whose the send is, so their
            // own `∙ you send` would say it twice in the cells the key needs.
            let words = if keys_w > 0 {
                words.strip_suffix(" ∙ you send").unwrap_or(words)
            } else {
                words
            };
            let words =
                truncate(words, inner.saturating_sub(if keys_w > 0 { keys_w + 1 } else { 0 }));
            let fill = inner.saturating_sub(words.width() + keys_w);
            let mut row = vec![Span::raw(" ".repeat(glyph_cells)), Span::styled(words, faint)];
            if keys_w > 0 {
                row.push(Span::raw(" ".repeat(fill)));
                row.extend(keys);
            }
            push(row);
            if !under.is_empty() {
                let mut row = vec![Span::raw(" ".repeat(glyph_cells))];
                row.extend(under);
                push(row);
            }
        }

        if let Some(hint) = trust_hint.as_deref().filter(|_| selected) {
            for row in crate::peek::wrap(hint, t_cells.saturating_sub(glyph_cells), usize::MAX) {
                push(vec![Span::raw(" ".repeat(glyph_cells)), Span::styled(row, faint)]);
            }
        }

        // Peek rows: the latest assistant reply (or intermediate thought
        // summary, in the quiet register, T-1536), wrapped inside the card's
        // interior. Two rows (T-829): the gist, with the transcript one
        // focus away.
        if let Some((words, thought)) =
            peek.and_then(|pk| pk.card.as_deref().map(|w| (w, pk.thought)))
        {
            let style = if thought { quiet } else { dim };
            for row in crate::peek::wrap(words, t_cells.saturating_sub(2), PEEK_ROWS) {
                push(vec![Span::styled(format!("  {row}"), style)]);
            }
        }
        // The summary rows (T-696), under the reply: the open boxes in
        // their order (ticked ones after, when few are open), then a fold
        // row counting the rest with their state — every box ticked, none,
        // or some — and, right after the count, the key that lists them all
        // (T-819: `∙ ^j` in the count's ink, its word the count's), through
        // the keymap so a key drawn here is a key that works. Boxes alone
        // (T-829): a plain line is the note's. The rows start on the glyph
        // column, two cells before the reply's words (author: "to indicate
        // it's not the transcript").
        if let Some(s) = summary.filter(|_| rows_shown) {
            let (shown, fold) = s.card_rows(SUMMARY_ROWS);
            for r in shown {
                if let Some(row) = child_row(s, r, tier, t_cells, if r.done { faint } else { dim })
                {
                    push(row);
                    continue;
                }
                let words =
                    mesimon_core::text::scrub_cells(&crate::rich::plain_inline(&r.text), false);
                let row = format!("{} {words}", box_mark(tier, Some(r.done)));
                push(vec![Span::styled(truncate(&row, t_cells), if r.done { faint } else { dim })]);
            }
            if let Some((n, state)) = fold {
                let words = format!("{} {n} more", box_mark(tier, state));
                let mut row = vec![Span::styled(words.clone(), faint)];
                if let Some(keys) = summary_keys {
                    let budget = t_cells.saturating_sub(words.width());
                    row.extend(super::chrome::key_spans(keys, faint, budget));
                }
                push(row);
            }
        }
        // The step running now, under the boxes (author: "put the
        // checklists above the command line") — the spinner marks it as
        // now, and quiet keeps the reply the loudest thing in the accordion.
        // A compaction in flight (T-894) is the step running now, and the
        // peek's last call is history until it ends; the row says so in
        // the step's own place, pulse and all.
        // A `!` command at an idle prompt (T-1106) is the step running now
        // too: the transcript holds nothing of it until it ends, so the row
        // reads the command off the pane's process, `! sleep 30`, the way
        // the reply above will read it once it lands (T-1103).
        let compacting = sessions.iter().any(|s| glyphs::is_compacting(s));
        let bang = sessions.iter().find_map(|s| glyphs::bash_mode_command(s)).map(|cmd| {
            let line = cmd.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
            format!("! {}", mesimon_core::text::scrub_cells(line.trim(), false))
        });
        let act = peek.and_then(|pk| pk.activity.as_ref());
        if compacting || bang.is_some() || act.is_some() {
            let word = match (&bang, act) {
                _ if compacting => glyphs::COMPACTING_WORDS,
                (Some(bang), _) => bang.as_str(),
                (None, Some(crate::peek::Doing::Tool(t))) => t.as_str(),
                (None, Some(crate::peek::Doing::Thinking) | None) => "thinking",
            };
            let row = crate::text::truncate(word, t_cells.saturating_sub(4));
            let mark = if glyphs::pulse_lit(ctx.spin) { quiet } else { faint };
            push(vec![
                Span::styled(format!("  {} ", glyphs::pulse(tier)), mark),
                Span::styled(row, quiet),
            ]);
        }
        // The ticket's sessions, beside what is running (T-829: one row). A
        // single session duplicates line 1 — the aggregate glyph IS that
        // session — so only a card with more lists them: each its mark, its
        // name (the OSC-0 title, else the kind word) and its glyph, in rank
        // order, and what does not fit counted. Their ages are the page's.
        // The ticket's own agent leads the helpers a closed card would name
        // (T-2034), one alone too: line 1 is never about a helper. Where they
        // do not all fit it is the helpers' row alone, as on a closed card:
        // line 1 has the agent, and nothing else names them.
        let mut ranked = sessions.to_vec();
        ranked.sort_by_key(|s| (rank(&s.state), s.id));
        let mut listed: Vec<Marked> =
            ranked.iter().map(|s| (*s, glyphs::session_glyph(s, tier, ctx.spin))).collect();
        if selected && (listed.len() > 1 || !helpers.is_empty()) {
            let room = t_cells.saturating_sub(2);
            listed.extend(&helpers);
            if !helpers.is_empty() && sessions_width(&listed, tier) > room {
                listed = helpers;
            }
            let mut row = vec![Span::raw("  ")];
            row.extend(session_spans(theme, &listed, room, dim, quiet, trail.then_some(faint)));
            push(row);
        }
        // Where the work goes (T-829): the pull requests' marks under the
        // age and their words, after what the merge train owes the branch.
        // On the closed card the marks hold line 2 instead.
        if brief_last || ship_words.is_some() {
            let brief = if brief_last { brief.clone() } else { Vec::new() };
            let mut row = Vec::new();
            words_row(&mut row, ship_words);
            let used = crate::tags::BAR + 1 + super::spans_width(&row);
            let bw = super::spans_width(&brief);
            row.push(Span::raw(" ".repeat((ctx.width as usize).saturating_sub(used + bw + 1))));
            row.extend(brief);
            push(row);
            ship_drawn = true;
        }

        // The meta row, last (T-829): the bar already wears the tags'
        // colours, and what the ticket is reads after what is happening to
        // it. The chips sit under the title's FIRST CHARACTER: two cells in
        // where a glyph precedes the title, flush where none does. The
        // short key closes the row, right-aligned under the age slot, so
        // under `P` every card's key lands in ONE column, the way the ages
        // do. The key is never cut; the chips get what it leaves and drop
        // from the tail as they always did.
        if meta_row {
            let inner = t_cells.saturating_sub(glyph_cells);
            let key = if ctx.names_key { ticket.short_key.clone() } else { String::new() };
            // The tier word before the key (T-443), the quiet ink the key
            // wears: `coder ∙ T-443`.
            let key = match tier_word {
                Some(t) if key.is_empty() => t.to_string(),
                Some(t) => format!("{t} ∙ {key}"),
                None => key,
            };
            // `↯` before the key while words or news wait to land in the
            // ticket's session (T-1589, `App::wake_mark`): the owed mark's
            // grey, never the crown's tint.
            let mut marks: Vec<Span<'static>> = Vec::new();
            if wake {
                marks.push(Span::styled(glyphs::bolt(tier).to_string(), quiet));
                if !key.is_empty() {
                    marks.push(Span::raw("  "));
                }
            }
            let marks_w = super::spans_width(&marks);
            let key = truncate(&key, inner.saturating_sub(marks_w));
            let key_cells = marks_w + key.width();
            let mut row = vec![Span::raw(" ".repeat(glyph_cells))];
            let mut chips = if tags.is_empty() {
                Vec::new()
            } else {
                let gap = if key_cells > 0 { 1 } else { 0 };
                crate::tags::chips(theme, tags, inner.saturating_sub(key_cells + gap))
            };
            if trail {
                // The names stay; their tints go with the bar's.
                for c in &mut chips {
                    c.style = faint;
                }
            }
            let used = super::spans_width(&chips);
            row.extend(chips);
            row.push(Span::raw(" ".repeat(inner.saturating_sub(used + key_cells))));
            row.extend(marks);
            row.push(Span::styled(key, dim));
            push(row);
        }
    }
    if brief_last && !ship_drawn {
        lines.push(brief_row(brief));
    }

    collected_row(&mut lines);
    recede(&mut lines, &mut end);

    // No meta strip at rest (author 2026-08-30): the session dots repeated
    // the aggregate glyph — a resting card is one line, plus its stripe.
    // Per-session detail lives in the accordion and the ticket rail.
    (lines, end)
}

/// How many rows the open card gives the summary's boxes, the fold row
/// included (T-696, T-829).
const SUMMARY_ROWS: usize = 3;

/// Only the original key can be copied or pointed at. Reserve the archive
/// label before clipping a long title on a card, in the table or in Ctrl-J.
pub(super) fn child_row(
    summary: &crate::app::TicketSummary,
    row: &crate::app::SummaryRow,
    tier: Tier,
    width: usize,
    ink: Style,
) -> Option<Vec<Span<'static>>> {
    let child = row.child.as_ref()?;
    let mark = format!("{} ", box_mark(tier, Some(row.done)));
    let reserve = if matches!(child, crate::app::SummaryChild::Linked { archived: true, .. }) {
        " archived".len()
    } else {
        0
    };
    let key = truncate(&row.text, width.saturating_sub(mark.width() + reserve));
    let room = width.saturating_sub(mark.width() + key.width());
    let key_ink = summary
        .linked_keys()
        .position(|(k, _)| k == key)
        .map_or(ink, |i| crate::rich::ticket_marked(ink, i as u32));
    let mut spans = vec![Span::styled(mark, ink), Span::styled(key, key_ink)];
    let gap = if room < 10 { 1 } else { 2 };
    if room > gap {
        let caption = truncate(&child.caption(room - gap), room - gap);
        spans.push(Span::styled(
            format!("{}{caption}", " ".repeat(gap)),
            ink.underline_color(crate::rich::GENERATED),
        ));
    }
    Some(spans)
}

/// How many rows of the agent's reply an open card shows (T-829: two, the
/// author's pick).
const PEEK_ROWS: usize = 2;

/// The fewest cells a held ask's words keep beside its keys (T-829).
const OWED_WORDS_MIN: usize = 10;

/// The most cells a session's name takes on the card's sessions row.
const SESSION_WORD: usize = 10;

/// A session's name on a card: its provider's word, a helper's own name.
fn session_word(s: &SessionRecord) -> String {
    match s.role.as_deref() {
        Some(role) => truncate(&mesimon_core::text::scrub_cells(role, false), SESSION_WORD),
        None => truncate(s.kind.word(), SESSION_WORD),
    }
}

/// A session and the mark it wears on the card's sessions row.
type Marked<'a> = (&'a SessionRecord, (char, Register));

/// Helpers in the order a card names them (T-2034): `asker`, whose hand's
/// words the card shows (T-2039), those that need someone, then those in
/// trouble, so what does not fit and is counted (`+N`) is never the one the
/// card's `!` is about.
fn helpers_first<'a>(mut marked: Vec<Marked<'a>>, asker: Option<&str>) -> Vec<Marked<'a>> {
    marked.sort_by_key(|(s, (_, reg))| {
        let asks = asker.is_some_and(|by| mesimon_core::person_hand::is_author(by, s.id));
        (!asks, *reg != Register::Attn, *reg != Register::Err, s.id)
    });
    marked
}

fn session_entry(s: &SessionRecord, tier: Tier) -> String {
    format!("{} {} ", glyphs::kind_mark(s.kind, tier), session_word(s))
}

/// The cells `session_spans` takes with room for them all.
fn sessions_width(listed: &[Marked], tier: Tier) -> usize {
    let entries: usize = listed.iter().map(|(s, _)| session_entry(s, tier).width() + 1).sum();
    entries + 2 * listed.len().saturating_sub(1)
}

/// Sessions on one row of `room` cells, `> reviewer ⠋  ✻ verifier ⠋`: each its
/// kind, its name (`ink`) and its mark, and what does not fit counted.
/// `ghost` is every mark's ink on a move's trail.
fn session_spans(
    theme: &Theme,
    listed: &[Marked],
    room: usize,
    ink: Style,
    quiet: Style,
    ghost: Option<Style>,
) -> Vec<Span<'static>> {
    let tier = theme.glyph_tier();
    let count = listed.len();
    let mut row = Vec::new();
    let mut used = 0;
    for (i, &(s, (g, reg))) in listed.iter().enumerate() {
        let entry = session_entry(s, tier);
        let gap = if i == 0 { 0 } else { 2 };
        let w = gap + entry.width() + 1;
        let left = count - i - 1;
        let more = if left > 0 { format!(" +{left}").width() } else { 0 };
        if i > 0 && used + w + more > room {
            row.push(Span::styled(format!(" +{}", count - i), quiet));
            break;
        }
        if gap > 0 {
            row.push(Span::raw(" ".repeat(gap)));
        }
        row.push(Span::styled(entry, ink));
        row.push(Span::styled(g.to_string(), ghost.unwrap_or_else(|| register_style(theme, reg))));
        used += w;
    }
    row
}

/// A box as the card and the dialog draw it: ticked wears the board's own
/// check (the note draws it the same, `rich.rs`), open is empty, and the
/// fold row's "some of them" is a dash. ASCII keeps `[x]`.
pub(super) fn box_mark(tier: Tier, state: Option<bool>) -> &'static str {
    match state {
        Some(true) if tier == Tier::Ascii => "[x]",
        Some(true) => "[\u{2713}]",
        Some(false) => "[ ]",
        None => "[-]",
    }
}

/// The row's cells from `from` to `to` underlined as the summary's progress:
/// the done share of that span as the run, the rest as the track, each in
/// its own ink (`Theme::summary_under_at`), or — while a change plays
/// (`pulse`: how long ago, and the count before) — the wave that reveals
/// it (`Theme::summary_wave`). A span that straddles a boundary is split by
/// grapheme; every other span keeps its words and its style and gains the
/// stroke. Nothing changes where the tier draws no underline.
fn underline_row(
    theme: &Theme,
    spans: Vec<Span<'static>>,
    from: usize,
    to: usize,
    cursorish: bool,
    count: mesimon_core::summary::Count,
    pulse: Option<(u64, Option<mesimon_core::summary::Count>)>,
) -> Vec<Span<'static>> {
    use unicode_segmentation::UnicodeSegmentation;
    if theme.summary_under(cursorish, true).is_none() {
        return spans;
    }
    let width = to.saturating_sub(from);
    let ink_at = |cell: usize| -> Option<Style> {
        if cell < from || cell >= to {
            return None;
        }
        let at = cell - from;
        match pulse {
            Some((elapsed, before)) => {
                theme.summary_wave(elapsed, width, at, cursorish, before, count)
            }
            None => theme.summary_under_at(cursorish, width, at, count),
        }
    };
    let mut out = Vec::with_capacity(spans.len() + 2);
    let mut at = 0usize;
    for span in spans {
        let style = span.style;
        let mut piece = String::new();
        let mut piece_ink: Option<Option<Style>> = None;
        for g in span.content.graphemes(true) {
            let ink = ink_at(at);
            if piece_ink.is_some_and(|p| p != ink) {
                let p = piece_ink.take().flatten();
                out.push(Span::styled(
                    std::mem::take(&mut piece),
                    p.map_or(style, |u| style.patch(u)),
                ));
            }
            piece_ink = Some(ink);
            piece.push_str(g);
            at += g.width();
        }
        if !piece.is_empty() {
            let p = piece_ink.flatten();
            out.push(Span::styled(piece, p.map_or(style, |u| style.patch(u))));
        }
    }
    out
}

/// Whether helper `s` has a hand up (T-2034): one the person answers here,
/// or its mark for the crown. Both keep its seat on the card.
pub(super) fn asks_here(
    ticket: &Ticket,
    s: &SessionRecord,
    elsewhere: &std::collections::HashSet<String>,
) -> bool {
    ticket.helper_hands.iter().any(|r| r.is_by(s.id)) || asks_person(ticket, s, elsewhere)
}

fn asks_person(
    ticket: &Ticket,
    s: &SessionRecord,
    elsewhere: &std::collections::HashSet<String>,
) -> bool {
    ticket
        .open_hands
        .iter()
        .any(|h| here(h, elsewhere) && mesimon_core::person_hand::is_author(&h.by, s.id))
}

/// Does this card need you — a usable-confidence attention session, the
/// ticket itself back from a snooze that asked to be seen (T-74), an
/// agent's raised hand (T-107), or a launch's words its agent never got
/// (T-570)? The one predicate the off-screen `!N` badge and the collapsed
/// spine read, and it agrees with `Board::needs_you_count` term for term.
pub(super) fn needs_you(
    ticket: &Ticket,
    sessions: &[&SessionRecord],
    app: &crate::app::App,
) -> bool {
    (app.board.crown_wake_notice.is_some() && app.board.is_crowned(ticket.id))
        || ticket.is_woke()
        || ticket.attention_hand_by(&app.board.crown_waits, app.needs_here()).is_some()
        || is_waiting(sessions)
        || is_unsent(sessions)
        || sessions.iter().any(|s| s.tasks_need_you && s.state.on_tasks())
}

/// Does a seat of this ticket hold words its launch never delivered
/// (T-570, `Board::unsent_tickets`' term)?
pub(super) fn is_unsent(sessions: &[&SessionRecord]) -> bool {
    sessions.iter().any(|s| s.unsent_words().is_some())
}

/// Does this ticket currently hold a usable-confidence attention session?
pub(super) fn is_waiting(sessions: &[&SessionRecord]) -> bool {
    use mesimon_core::board::Confidence;
    sessions.iter().any(|s| {
        mesimon_core::attention::is_attention(&s.state)
            && matches!(s.confidence, Confidence::High | Confidence::Medium)
            && !matches!(s.state, SessionState::Sleeping)
    })
}

#[cfg(test)]
mod row_tests {
    use super::*;

    #[test]
    fn the_bar_holds_its_count_centred_and_is_never_empty_or_full_when_it_is_not() {
        use mesimon_core::summary::Count;
        let theme = Theme::new(crate::theme::Flavor::Graphite, crate::theme::Profile::TrueColor);
        let bar =
            |done, total| summary_bar(&theme, Some(Count { done, total }), false, theme.dim2());
        let text = |spans: &[Span<'static>]| {
            spans.iter().map(|s| s.content.to_string()).collect::<String>()
        };
        let filled = |done, total| {
            let spans = bar(done, total);
            let calm = spans.iter().filter(|s| s.style.bg == Some(theme.calm));
            calm.map(|s| s.content.chars().count()).sum::<usize>()
        };
        assert_eq!(filled(0, 5), 0);
        assert_eq!(filled(1, 40), 1, "a ticked box shows");
        assert_eq!(filled(39, 40), ROW_BAR - 1, "an open box keeps a cell");
        assert_eq!(filled(5, 5), ROW_BAR);
        assert_eq!(text(&bar(2, 5)), "   2/5   ", "centred");
        assert_eq!(text(&bar(12, 12)), "  12/12  ");
        for s in bar(2, 5) {
            let ink =
                if s.style.bg == Some(theme.calm) { theme.tag_ink() } else { theme.rest.base };
            assert_eq!(s.style.fg, Some(ink), "each ground its own ink: {s:?}");
        }
        let blank = summary_bar(&theme, None, false, theme.dim2());
        assert_eq!(text(&blank).width(), ROW_BAR, "the slot keeps its width");
        let mono = Theme::new(crate::theme::Flavor::Graphite, crate::theme::Profile::Mono);
        let alone = summary_bar(&mono, Some(Count { done: 2, total: 5 }), false, mono.dim2());
        assert_eq!(text(&alone), "      2/5", "no colours: the count alone");
    }
}
