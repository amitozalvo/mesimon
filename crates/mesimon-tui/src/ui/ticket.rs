//! Ticket title and facts, with a selection rail beside the preview on wide terminals.

pub(crate) mod answers;
mod detail_rows;
mod full;
mod ground;
pub(crate) mod hand_words;
pub(crate) mod trust;
use ground::ScreenGround;
use mesimon_core::board::{NoteMeta, Reason, SessionKind, SessionState, StopReason};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::rc::Rc;

use super::RichCache;
use crate::doc_rows::{DocRows, Rows};
use crate::rich::{Newline, RowMeets};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use mesimon_core::keymap;
use mesimon_core::person_hand::{HandResponse, HandStatus, OpenHand};

use crate::app::launch::{self, Launch, Step};
use crate::app::{
    App, HandPin, HandPlacement, InputPurpose, Mode, RailRow, TailKey, TranscriptRoom, View,
};
use crate::creature::{self, Anim, Size};
use crate::glyphs;
use crate::live;
use crate::text::{
    age_created, age_in_column, age_slot, created_at_epoch_ms, edit_window, marquee_offset,
    marquee_window, truncate,
};
use crate::theme::CrownSweep;

use super::card::CardCtx;
use super::chrome;

/// Below this width the rail IS the screen (06 §6.5 band model, simplified:
/// M3.5 has no PTY pane on this screen yet, so the left zone is what yields).
pub(super) const TWO_ZONE_MIN_W: u16 = 107;
/// The starter rows a ghost `CROWN.md` preview must have on screen before
/// `enter` adds it as shown (T-1557): its title and first item.
const GHOST_STARTER_MIN_ROWS: usize = 3;
/// The notes window the rail keeps when it leaves the shin its rows
/// (T-1605): two notes and the `↓` cue under them, or every row of a list
/// that short. A page with less steps the shin down a size, then off.
const NOTES_MIN_ROWS: usize = 3;
pub(super) const RAIL_W: u16 = 30;
/// From this width the rail widens to `WIDE_RAIL_W` and its shin is the
/// larger one (T-1575): the zone, and the agent's own screen in it, keep 84
/// columns at the least, wider than the 80 most tools lay out for. The
/// larger shin is 24 columns and its props sit tight against it, 32 at the
/// widest (42 and 150 first, the author: "too much empty space when it's
/// only the mascot"). 121, not 120, by the author's choice: the suite draws
/// its pages at 120.
pub(super) const WIDE_PAGE_MIN_W: u16 = 121;
pub(super) const WIDE_RAIL_W: u16 = 34;

/// The rail's width on a page `width` wide. A fact of the terminal, never of
/// what the rail holds, so the rail and its shin keep still as rows come
/// and go under the cursor.
/// `detail`: the person's Mascot setting (T-1575), off for the small one
/// everywhere.
pub(super) fn rail_w(width: u16, detail: bool) -> u16 {
    if detail && width >= WIDE_PAGE_MIN_W {
        WIDE_RAIL_W
    } else {
        RAIL_W
    }
}
/// The workspace row's branch name keeps at least this many cells against
/// the merge state beside it: enough for ` ⎇ msmn/T-163~`, so a narrow
/// terminal still names where the ticket's code lives.
const WT_BRANCH_FLOOR: usize = 16;

/// Documents use their role as the heading. A note's name already appears
/// as the first line of its body.
enum DocView<'a> {
    Note {
        meta: &'a NoteMeta,
        text: Option<&'a str>,
        description: bool,
    },
    Crown {
        meta: &'a mesimon_core::command::CrownDocMeta,
        text: Option<&'a str>,
    },
    /// A missing `CROWN.md` (T-1557): what the file is for, then the
    /// starter its ghost row's `enter` adds.
    CrownGhost {
        scope: mesimon_core::command::CrownScope,
    },
}

/// Who a note's author string names, in the page's own words: a person at
/// this board is `you`, and a retained agent record names its provider.
pub(super) fn author_word(by: &str, app: &App) -> String {
    if by.starts_with("agent:") {
        keymap::AGENT_WORD.to_string()
    } else if let Some(id) = by.strip_prefix("assistant:") {
        // An assistant, by the name it paired under, kept after it is
        // unpaired; one this board never knew is `assistant`. Never the
        // person's `you` (T-2047).
        app.control
            .assistant_names
            .get(id)
            .map_or(mesimon_core::assistant::UNNAMED, String::as_str)
            .to_string()
    } else if let Some(name) = by.strip_prefix("member:") {
        // A teammate, by the name they signed in with (T-335).
        name.to_string()
    } else if by.starts_with("device:") {
        // The owner's paired browser (T-532).
        "phone".to_string()
    } else {
        "you".to_string()
    }
}

/// Who last wrote note `n`: a helper by the name it wrote under (T-2034),
/// else `author_word` of its last editor, or of who made it where no edit
/// is recorded (as the phone's page reads it, `control_author`): a note an
/// assistant made and nobody edited is the assistant's, never `you`.
pub(super) fn note_author(n: &NoteMeta, app: &App) -> String {
    match n.helper.as_deref() {
        Some(helper) => mesimon_core::text::scrub_cells(helper, false),
        None if n.edited_by.is_empty() => author_word(&n.created_by, app),
        None => author_word(&n.edited_by, app),
    }
}

/// `created 2d ago by T-241`: the ticket's age, and since T-253 its author
/// only when that was NOT the person reading — named by the ticket the
/// agent was working on while that ticket is still on the board (T-475),
/// and as `agent` once it is gone. `None` when the stamp does not parse.
/// The ticket page's state line and the board's hover row (T-471) say it in
/// these same words.
pub(super) fn created_clause(
    ticket: &mesimon_core::board::Ticket,
    app: &App,
    now: u64,
) -> Option<String> {
    let by = if ticket.agent_created() {
        let who = ticket
            .created_from
            .and_then(|from| app.board.ticket(from))
            .map(|parent| parent.short_key.clone())
            .unwrap_or_else(|| author_word(&ticket.created_by, app));
        format!(" by {who}")
    } else if !ticket.assistant.filed_by.is_empty() {
        // A ticket an assistant filed (T-2050) is never read as the
        // person's: the name it had at the filing, which the ticket keeps
        // after the assistant is unpaired and its name forgotten.
        let who = match ticket.assistant.filed_name.as_str() {
            "" => author_word(&ticket.created_by, app),
            name => mesimon_core::text::scrub_cells(name, false),
        };
        format!(" by {who}")
    } else {
        String::new()
    };
    created_at_epoch_ms(&ticket.created_at).map(|ms| format!("{}{by}", age_created(now, ms)))
}

/// How many pull requests the header lists before folding the rest into a
/// count: the newest matter, and the header is not a list.
const PR_ROWS: usize = 3;

/// One pull request's words after its number and state (T-739): the
/// pipeline and the job it is about, conflicts, the review, and every
/// environment the merge reached, `in staging, production` (T-803) — what
/// the page's rows say. The forge's words — a job's name, an
/// environment's — are untrusted text and cross `scrub_cells` here. A PR
/// closed unmerged says nothing past `closed` (T-797). One the person set
/// aside (T-2055) says so first, whatever its state.
pub(super) fn pr_clauses(p: &mesimon_core::command::PrItem) -> Vec<String> {
    use mesimon_core::text::scrub_cells;
    let aside = p.set_aside.then(|| "set aside".to_string());
    if p.state == "closed" {
        return aside.into_iter().collect();
    }
    let pipeline = match (p.pipeline.as_str(), p.job.as_deref()) {
        (w @ ("failed" | "waiting" | "running" | "cancelled"), Some(job)) => {
            Some(format!("pipeline {w}: {}", scrub_cells(job, false)))
        }
        (w @ ("failed" | "waiting" | "running" | "cancelled" | "passed"), _) => {
            Some(format!("pipeline {w}"))
        }
        _ => None,
    };
    aside.into_iter().chain(pipeline).chain(pr_state_clauses(p, false)).collect()
}

/// Past the pipeline, the page keeps the review and every environment.
/// On the card a merge replaces the review verdict, and the last deployment
/// replaces the merge (`deployed` is in the order it happened).
pub(super) fn pr_state_clauses(p: &mesimon_core::command::PrItem, card: bool) -> Vec<String> {
    use mesimon_core::text::scrub_cells;
    let mut words = Vec::new();
    if p.state == "closed" {
        return words;
    }
    if card && p.state == "merged" {
        if p.deployed.is_empty() {
            words.push("merged".into());
        }
    } else {
        if p.conflict {
            words.push("conflicts".into());
        }
        match p.review.as_str() {
            "approved" => words.push("approved".into()),
            "changes_requested" => words.push("changes requested".into()),
            _ => {}
        }
    }
    // Someone else's PR the agent reviewed (T-859): it holds no merge, so
    // the page says whose it is.
    if p.reviewed {
        words.push("reviewed here".into());
    }
    let reached =
        if card { p.deployed.last().map(std::slice::from_ref) } else { Some(&p.deployed[..]) };
    if let Some(envs) = reached.filter(|e| !e.is_empty()) {
        let names: Vec<String> = envs.iter().map(|d| scrub_cells(d, false)).collect();
        words.push(format!("in {}", names.join(", ")));
    }
    words
}

/// The ticket's pull requests as header rows (T-739): `✗ PR #42 open ∙
/// pipeline failed: test-linux ∙ changes requested`, newest first. A
/// repository's path is the forge's word and crosses `scrub_cells` here;
/// the rest is `pr_clauses`. Past `PR_ROWS` the rest fold into a count,
/// which `^h` unfolds (T-759).
pub(super) fn pr_rows(
    app: &App,
    ticket: ulid::Ulid,
    ink: &crate::theme::Ramp,
    room: usize,
) -> Vec<Line<'static>> {
    use mesimon_core::text::scrub_cells;
    let theme = &app.theme;
    let d2 = Style::default().fg(ink.dim2);
    let prs = app.inline_prs(ticket);
    let own_repo = prs.first().map(|p| p.repo.clone()).unwrap_or_default();
    let mut rows = Vec::new();
    for (i, p) in prs.iter().enumerate() {
        if i == PR_ROWS {
            rows.push(Line::from(Span::styled(format!("    ∙ +{} more", prs.len() - PR_ROWS), d2)));
            break;
        }
        let (mark, reg) = app.pr_mark(p);
        let mark_style = match reg {
            glyphs::Register::Err => theme.err_text(),
            glyphs::Register::Calm => theme.calm_text(),
            _ => d2,
        };
        let mut text = format!("{} {} {}", p.forge_kind().noun(), p.label(), p.state);
        if p.repo != own_repo {
            text.push_str(" ∙ ");
            text.push_str(&scrub_cells(&p.repo, false));
        }
        // Only "set aside" can precede the pipeline in pr_clauses. Keep
        // its byte range as we join: a job or repo can itself contain " ∙ ".
        let mut running = None;
        for (index, clause) in pr_clauses(p).into_iter().enumerate() {
            text.push_str(" ∙ ");
            let start = text.len();
            text.push_str(&clause);
            if index == usize::from(p.set_aside) && p.pipeline == "running" && app.page_motion() {
                running = Some(start..text.len());
            }
        }
        let visible = truncate(&text, room.saturating_sub(4));
        // The truncation marker stays dim even when the job is cut.
        let end = visible.len().saturating_sub(usize::from(visible != text));
        let mut spans = vec![Span::styled(format!("   {mark}"), mark_style)];
        if let Some(range) = running.filter(|r| r.start < end) {
            let end = range.end.min(end);
            spans.push(Span::styled(format!(" {}", &visible[..range.start]), d2));
            super::shimmer_words(&mut spans, theme, ink, (app.now)(), &visible[range.start..end]);
            spans.push(Span::styled(visible[end..].to_owned(), d2));
        } else {
            spans.push(Span::styled(format!(" {visible}"), d2));
        }
        rows.push(Line::from(spans));
    }
    rows
}

/// The last automatic move the board was refused for this ticket (T-749),
/// in the refusal's own words: `held: pipeline running — before REVIEW ∙
/// 2m ago`. Grey: nothing here needs the person, it says why the card sat
/// still. The words can carry a forge's job name, so they cross
/// `scrub_cells`. With no move refused, why the next forge arrival waits
/// (T-2053): `held: app-v2 !45 pipeline running — before STAGING`, which
/// stands now, so it has no age.
fn held_row(
    app: &App,
    ticket: ulid::Ulid,
    ink: &crate::theme::Ramp,
    room: usize,
    now: u64,
) -> Option<Line<'static>> {
    let refused = app.automation.held.iter().find(|h| h.ticket == ticket);
    let words = refused.map(|h| h.words.as_str()).or_else(|| app.arrival_words(ticket))?;
    let words = mesimon_core::text::scrub_cells(&crate::text::one_line(words), false);
    let age = refused.map(|h| format!(" ∙ {}", crate::text::age_ago(now, h.at_ms)));
    let text = format!("held: {words}{}", age.unwrap_or_default());
    let text = truncate(&text, room.saturating_sub(3));
    Some(Line::from(Span::styled(format!("   {text}"), Style::default().fg(ink.dim2))))
}

/// Where the branch's work landed, in words (T-267). A plain fast-forward
/// into the checkout's own default branch stays the bare `merged` it has
/// always been — that is the ref the whole page is already about. Anything
/// else names the ref, because the user did not do it here: a PR squashed
/// into `origin/main` shows up after a fetch, and the commit carrying it is
/// named so it can be looked at (`git show 1a2b3c4`).
fn merged_word(w: &mesimon_core::command::WorktreeItem) -> String {
    if w.merged_in.is_empty() {
        return "merged".to_string();
    }
    let short = &w.merged_oid[..w.merged_oid.len().min(7)];
    if short.is_empty() {
        format!("merged into {}", w.merged_in)
    } else {
        format!("merged into {} as {short}", w.merged_in)
    }
}

/// The ticket page, or the open hand on the whole screen (T-1931), and the
/// 180 ms rise between them: the page recedes, at half ink and then gone,
/// as the hand rises from its row to the top. With Card moves off or the
/// terminal unfocused, one frame. The way back is the page as it now
/// stands, the hand folding on it where it stood (Plan frame e).
pub(super) fn draw(f: &mut Frame, app: &App, ticket_id: ulid::Ulid, rail_idx: usize) {
    let open = &app.answers.open;
    app.mark_full_motion();
    if !app.hand_full() {
        return full::draw(f, app, ticket_id, rail_idx);
    }
    let e = app.full_fraction();
    // The page as it stands, drawn under the motion in: nothing of it takes
    // the pointer, a drag or the tip.
    let under = e.map(|_| {
        open.underlay.set(true);
        let mark = app.hits.borrow().mark();
        draw_page(f, app, ticket_id, rail_idx);
        app.hits.borrow_mut().rewind(mark);
        open.underlay.set(false);
        open.rows.borrow_mut().clear();
        app.tip_area.replace(None);
        let page = f.buffer_mut().clone();
        f.buffer_mut().reset();
        page
    });
    draw_page(f, app, ticket_id, rail_idx);
    if let (Some(e), Some(page)) = (e, under) {
        let shot = std::mem::replace(f.buffer_mut(), page);
        rise(f, app, &shot, e);
    }
}

/// One frame of the whole screen's motion (T-1931) over the page drawn in
/// `f`: the page at half ink for the first half and gone after, the
/// hand's rows from `shot` standing `round(shift·(1−e))` below their own,
/// lifted from the page's lit head, as the narrow page's open hand rises
/// (T-1884). The header is the hand's from half way; the footer the keys
/// of where it is going.
fn rise(f: &mut Frame, app: &App, shot: &ratatui::buffer::Buffer, e: f32) {
    let area = f.area();
    if shot.area != area || area.height < 4 {
        return;
    }
    let theme = &app.theme;
    let foot = area.bottom() - 1;
    let top = area.y + 2;
    let from = app.answers.open.lit_at.get().unwrap_or(top).max(top);
    let dy = ((from - top) as f32 * (1.0 - e)).round() as u16;
    let ground = Style::default().bg(theme.bg.unwrap_or(Color::Reset));
    let buf = f.buffer_mut();
    for y in area.y..foot {
        for x in area.x..area.right() {
            let cell = &mut buf[(x, y)];
            if e < 0.5 {
                cell.fg = theme.recede(cell.fg);
            } else {
                cell.reset();
                cell.set_style(ground);
            }
        }
    }
    // Whole rows: nothing of the page shows beside the hand's words.
    let copy_row = |buf: &mut ratatui::buffer::Buffer, from_y: u16, to_y: u16| {
        for x in area.x..area.right() {
            buf[(x, to_y)] = shot[(x, from_y)].clone();
        }
    };
    if e >= 0.5 {
        copy_row(buf, area.y, area.y);
    }
    let last =
        (top..foot).rev().find(|&y| (area.x..area.right()).any(|x| shot[(x, y)].symbol() != " "));
    for y in top..=last.unwrap_or(top) {
        if y + dy < foot {
            copy_row(buf, y, y + dy);
        }
    }
    copy_row(buf, foot, foot);
}

fn draw_page(f: &mut Frame, app: &App, ticket_id: ulid::Ulid, rail_idx: usize) {
    let theme = &app.theme;
    let mut area = f.area();
    if let Some(bg) = theme.selected_bg {
        f.buffer_mut().set_style(area, Style::default().bg(bg));
    }
    let remote = app.remote_host(ticket_id);
    let status = if remote.is_some() && matches!(app.mode, Mode::Normal) {
        chrome::ticket_status(app, area)
    } else {
        Vec::new()
    };
    let footer_height = status.len().max(1) as u16;
    area.height -= footer_height - 1;
    let Some(ticket) = app.board.ticket(ticket_id) else {
        return;
    };
    let now = mesimon_core::clock::now_ms();
    // Nothing of a hand is shown until the rail draws its row (phase 1).
    app.hand_shown.set(crate::app::HandShown::Drawn(None));
    app.full_page.laid.take();
    app.preview.fresh.set(false);
    // The open hand's rows are spliced afresh each frame (T-1633).
    app.answers.spliced.set(None);
    app.answers.spliced_id.borrow_mut().take();
    app.answers.tail.take();
    app.answers.drawn.borrow_mut().take();
    app.page_width.set(area.width);
    // The open hand on the whole screen (T-1931): nothing of the page.
    if app.hand_full() {
        return draw_full_hand(f, app, ticket, area);
    }
    // The conversation's zone, where the page's bolt lands (T-1162).
    let mut page_zone: Option<Rect> = None;
    // Where PREVIEW draws, for the lit ask's recede and its sheet (T-1607).
    let mut preview_area: Option<Rect> = None;
    let mut surface = None;
    let ink = &theme.rest;
    let d1 = Style::default().fg(ink.dim1);
    let d2 = Style::default().fg(ink.dim2);
    let editing = match &app.mode {
        Mode::Input { purpose: InputPurpose::Rename { id }, buffer } if *id == ticket_id => {
            Some(buffer)
        }
        _ => None,
    };
    let title_style = Style::default().fg(ink.base).add_modifier(Modifier::BOLD);
    let pad = (1 + i32::from(app.shake_dx(ticket_id))).clamp(0, 2) as usize;

    // ---- row 3: the STATE line — the ticket's TAGS, then its column, the
    // card's displayed age and
    // the created age (short keys are hidden from the UI for now, author
    // 2026-08-30; "created by you" went with T-158 — single-user v0.1 says
    // nothing by it — and since T-253 the clause names the author only when
    // it was NOT the person reading: `created 2d ago by claude on T-241` on a
    // ticket an agent filed through `create_ticket` — `Ticket::created_by`,
    // and `created_from` resolved to the parent's key while that ticket is
    // still on the board).
    //
    // ---- row 4: WHERE THE CODE LIVES — the workspace strategy word until a
    // binding exists, then the branch, its merge state and what mesimon owes
    // the ticket. A line of its own since T-346: on one row the branch was
    // the clause that gave way, so a tagged ticket read its name cut to the
    // floor, and the two rows answer different questions anyway — what the
    // ticket IS against what its code is doing. Drawn only when there is
    // something to say, so a shared-checkout ticket keeps the four-row band.
    let here = crate::text::ticket_age_since(ticket)
        .map(|ms| format!(" {}", age_in_column(now, ms)))
        .unwrap_or_default();
    let created = created_clause(ticket, app, now).map(|c| format!(" ∙ {c}")).unwrap_or_default();
    let previous = ticket
        .previous_column
        .as_ref()
        .filter(|stay| stay.seconds > 60)
        .map(|stay| {
            format!(
                " ∙ previously {} for {}",
                crate::text::one_line(&stay.column).to_uppercase(),
                crate::text::column_duration(stay.seconds)
            )
        })
        .unwrap_or_default();
    let mut ident_spans = vec![
        Span::styled(format!(" {}", ticket.column.to_uppercase()), d2),
        Span::styled(here, d2),
        Span::styled(previous, d2),
        Span::styled(created, d2),
    ];
    // What the ticket's agents have cost (T-327): mesimon's estimate, shown
    // only while the cards wear their cost instead of their age (T-572) — the
    // person who chose `$` is the one who reads it. A model with no published
    // price here is counted in tokens instead.
    // A single clause matching the chosen period (T-2018), dropped whole
    // rather than cut where the row runs out (`fit_clause`).
    let mut cost_clause: Option<std::ops::Range<usize>> = None;
    let lifetime =
        app.cost_of(ticket.id).filter(|_| app.prefs.card_corner == crate::prefs::CardCorner::Cost);
    if let Some(total) = lifetime {
        use mesimon_core::cost::{page_words, WindowCost};
        let counted = app.cost_counted();
        let all = counted == crate::prefs::CostPeriod::All;
        let shown = if all { WindowCost::of(total) } else { app.period_cost(ticket.id) };
        let (amount, tail) = page_words(&shown);
        let start = ident_spans.len();
        ident_spans.push(Span::styled(" ∙ ".to_string(), app.theme.dim3()));
        // When a period is chosen, name what the figure counts (including
        // `all time` while waiting for the period's answer or against an
        // older daemon).
        if !all || app.prefs.cost_period != crate::prefs::CostPeriod::All {
            ident_spans.push(Span::styled(format!("{} ", counted.name()), app.theme.dim3()));
        }
        ident_spans.push(Span::styled(amount, d2));
        if let Some(t) = tail {
            ident_spans.push(Span::styled(t, app.theme.dim3()));
        }
        cost_clause = Some(start..ident_spans.len());
    }
    // The agent tier (T-443) is the SESSIONS rail's since T-1589: each
    // session row names the tier it runs on and any switch owed, and the
    // empty seat's offer the tier a start would take, `^r` under it.
    // The m flow's live reply (armed prompt, outcome, refusal) replaces the
    // resting branch-state hint for a beat — same spot, so the conversation
    // with the merge key happens in one place, never in the footer.
    let note = (!app.merge_note.is_empty()).then(|| crate::text::one_line(&app.merge_note));
    if ticket.is_archived() {
        // Grey ramp only — archived is the quiet condition, not an alarm.
        // A snooze says when it ends; restoring it by hand ends it early.
        let wakes = ticket
            .snooze_until_secs()
            .map(|until| format!(" ∙ wakes {}", crate::text::until_word(now, until * 1000)))
            .unwrap_or_default();
        ident_spans.push(Span::styled(format!(" ∙ archived{wakes}"), d1));
    } else if ticket.is_woke() {
        // Back from a snooze and not yet looked at: the page IS the look, so
        // the keypress that opened it is clearing the mark as this draws.
        ident_spans.push(Span::styled(" ∙ back from snooze".to_string(), d1));
    } else if ticket.description().is_some()
        && app.board.live_agent(ticket.id).is_some_and(|s| s.state.has_prompted() && !s.ticket_read)
    {
        // The ticket has a brief and its claude has taken a turn without
        // reading it — neither `get_ticket` nor the composed spawn's paste
        // (`SessionRecord::ticket_read`, T-224). The skip was invisible until
        // the work came back wrong; here it sits next to the description it
        // is about, in the value step: a nudge to Shift+Enter "read the
        // ticket", not an alarm.
        ident_spans.push(Span::styled(" ∙ description unread".to_string(), d1));
    }
    // `^k` is not named on this row (T-312, user request), the way `!` came
    // off the header and the footers before it (T-277): the binding stays,
    // and `?` is where it is taught, like every other overlay-only key of
    // this screen.
    // The worktree clause, built aside because it is drawn a row lower
    // (T-346): what a ticket IS reads before where its code lives (author
    // 2026-09-01), and now with a row between them. Its first span opens
    // with the row's left pad instead of the bullet a clause carries when it
    // is joining a line already in progress.
    let mut wt_spans = Vec::new();
    if let Some(w) = app.wt_item(ticket.id) {
        // Quiet-tickets rule: a mid-turn agent blocks the merge, so the hint
        // withholds the key (the count still shows what's waiting).
        let busy = app.ticket_busy(ticket.id);
        // What `m` would do next, in the keymap's own words — or nothing at
        // all when `m` is inert here, so the line never names a dead key.
        let ctx = app.frame_ctx();
        // The ask the agent already has takes the offer's place: "main moved
        // ∙ rebase requested" until it lands or the cooldown passes
        // (`App::merge_outstanding`), never the same ask offered twice.
        let offer = keymap::hint_for(keymap::Scope::Ticket, keymap::Verb::Merge, &ctx)
            .map(|(show, word)| {
                let mut hint = format!(" ∙ {show} {word}");
                if w.merged
                    && w.detail.as_ref().is_some_and(|detail| {
                        WT_BRANCH_FLOOR + format!(" ∙ {}{hint} ∙ {detail}", merged_word(w)).width()
                            >= area.width as usize
                    })
                {
                    hint = format!(" ∙ {show} {}", keymap::SHORT_NOTICE);
                }
                hint
            })
            .or_else(|| app.merge_outstanding(ticket.id).map(|w| format!(" ∙ {w}")))
            .unwrap_or_default();
        let state = if let Some(n) = &note {
            format!(" ∙ {n}")
        } else if w.conflict {
            " ∙ branch shared!".to_string()
        } else if w.merged {
            format!(" ∙ {}{offer}", merged_word(w))
        } else if w.status != "attached" {
            format!(" ∙ {}", w.status)
        } else if w.needs_rebase {
            // The ref the counts are against, where it is not the local base
            // (T-786): on a forge board, the upstream the forge merges into.
            let moved = if w.counted.is_empty() { "main" } else { w.counted.as_str() };
            format!(" ∙ {moved} moved{offer}")
        } else if w.ahead > 0 && !w.counted.is_empty() {
            format!(" ∙ {} ahead of {}{}", w.ahead, w.counted, if busy { "" } else { &offer })
        } else if w.ahead > 0 && busy {
            format!(" ∙ {} to merge", w.ahead)
        } else if w.ahead > 0 {
            format!(" ∙ {} to merge{offer}", w.ahead)
        } else {
            String::new()
        };
        // A workspace binding's legs (T-368) are not listed here (T-1589:
        // eleven repositories were noise): the state word is their
        // aggregate, a conflict in any leg included, and `v` names each.
        wt_spans.push(Span::styled(format!(" ⎇ {}", w.branch), d1));
        if !state.is_empty() {
            let actionable = !w.merged
                && w.status == "attached"
                && (w.needs_rebase || (w.ahead > 0 && !busy))
                && app.merge_outstanding(ticket.id).is_none();
            let style = if note.is_some() {
                theme.calm_text()
            } else if w.conflict {
                Style::default().fg(ink.base).add_modifier(ratatui::style::Modifier::BOLD)
            } else if actionable {
                theme.calm_text()
            } else {
                d2
            };
            wt_spans.push(Span::styled(state, style));
        }
        if note.is_none() {
            if let Some(d) = &w.detail {
                wt_spans.push(Span::styled(format!(" ∙ {d}"), d2));
            }
        }
    } else if let Some(n) = &note {
        // A merge reply with no binding ("no worktree on this ticket").
        wt_spans.push(Span::styled(format!(" {n}"), theme.calm_text()));
    } else if ticket.workspace_strategy() == mesimon_core::board::WorkspaceStrategy::Worktree
        && !app.git.no_worktree
    {
        wt_spans.push(Span::styled(" ⎇ worktree", d2));
    }
    // Another of the person's computers holds the ticket (T-1612 D2): where
    // its session or worktree lives, on the row that says where the code
    // does, in the quiet step — `Studio · running`, `Studio · asleep`.
    if let Some(remote) = remote {
        let lead = if wt_spans.is_empty() { " " } else { " ∙ " };
        wt_spans.push(Span::styled(format!("{lead}{}", truncate(&remote, 48)), d2));
    }
    // What mesimon owes this ticket, in the card's own words (2026-09-04):
    // `queued ∙ after T-12`, `train ∙ merges when quiet`. The value step,
    // never calm — calm is the `m` offer's register on this row. A queued
    // ask the zone's closed box shows says it there, beside its words
    // (T-1189), and not here as well.
    let row = app.rail_rows(ticket_id).get(rail_idx).copied();
    if let Some(RailRow::Terminal(t)) = row {
        app.drawn_terminal.replace(t.ticket.map(|id| (id, t.pane_key.clone())));
    }
    // The preview full screen takes the rail's place whatever the width
    // (T-2029).
    let full = app.page_full();
    let narrow = area.width < TWO_ZONE_MIN_W;
    let two_zone = !narrow || full;
    // Whose words the page shows and sends (T-2034): the session the open
    // field is bound to, else the selected row's helper, else the ticket's
    // own agent.
    let ask_target = app.ask_target(ticket_id);
    let page_seat =
        ask_target.seat().unwrap_or_else(|| mesimon_core::seat::SeatKey::primary(ticket_id));
    let placement = queued_ask_placement(app, page_seat, two_zone, row);
    let ask_boxed = match &placement {
        QueuedAskPlacement::Box(ask) => Some(ask),
        _ => None,
    };
    // A wake the top-right corner already counts is not said again here
    // (T-1589, `App::page_owed_row`).
    fit_clause(&mut ident_spans, &mut cost_clause, usize::from(area.width).saturating_sub(1));
    // The zone's own trust question says it whole (T-2085).
    let asks_trust =
        two_zone && matches!(row, Some(RailRow::Session(s)) if app.trust_ask(s).is_some());
    let owed = app.page_owed_row(page_seat).filter(|_| ask_boxed.is_none() && !asks_trust);
    if let Some((row, keys)) = owed {
        // A partial pane redraw can lose the composer for one capture. With no
        // workspace row, use the subtitle so the pane keeps its dimensions.
        let in_subtitle = wt_spans.is_empty() && matches!(placement, QueuedAskPlacement::Subtitle);
        let lead = if wt_spans.is_empty() && !in_subtitle { " " } else { " ∙ " };
        let mut spans = vec![Span::styled(format!("{lead}{row}"), d2)];
        // The send and the take-back beside the words, in the keymap's own
        // — `^y send` for a held ask (T-551), `send now` for one the queue
        // would deliver anyway — and only while the keys are live here and
        // the row is the ask they act on.
        let ctx = app.frame_ctx();
        for b in super::ask_keys(app, &ctx).into_iter().filter(|_| keys) {
            spans.push(Span::styled(format!(" ∙ {} {}", ctx.spell(b.show), (b.hint)(&ctx)), d2));
        }
        if in_subtitle {
            let room = usize::from(area.width).saturating_sub(super::spans_width(&spans));
            fit_clause(&mut ident_spans, &mut cost_clause, room);
            clip_plain_spans(&mut ident_spans, room);
            ident_spans.extend(spans);
        } else {
            wt_spans.extend(spans);
        }
    }
    // Tags, spelled out and in FRONT (T-346): the ticket page is where you
    // came to read, so there is no reason to make you decode a pip here, and
    // what a ticket IS is the first thing the eye wants off this row. They
    // are still budgeted against the width — the ages and the column are what
    // the chips give way to, since a row whose tags ate its column says less
    // than one whose tenth tag was dropped — and the ` ∙` separator belongs
    // to the chips, never pushed before one is known to fit (it was, and
    // T-163's page read `created 19m ago ∙ ∙ ⎇ msmn/…`, dogfood 2026-09-03).
    if !ticket.tags.is_empty() {
        let used: usize = super::spans_width(&ident_spans);
        let mut budget = (area.width as usize).saturating_sub(used + 4);
        // Each tag as a short painted chip carrying its name — the same paint
        // the card band uses, so the two surfaces agree at a glance. The
        // leading space of the first chip is the row's own left pad.
        let mut chips = Vec::new();
        for t in &ticket.tags {
            let text = format!(" {} ", t.name);
            if text.width() + 1 > budget {
                break;
            }
            budget -= text.width() + 1;
            chips.push(Span::raw(" "));
            let style = crate::tags::chip_style(theme, app.board.tint_of(t)).unwrap_or(d1);
            chips.push(Span::styled(text, style));
        }
        if !chips.is_empty() {
            chips.push(Span::styled(" ∙", d2));
            let rest = std::mem::replace(&mut ident_spans, chips);
            ident_spans.extend(rest);
        }
    }
    let ident = Line::from(ident_spans);

    let room = (area.width as usize).saturating_sub(1);
    // The branch name fits the room the rest of ITS OWN row leaves, cut with
    // the `~` marker (never below its floor) rather than the line running off
    // the right edge — `truncate` never marks what fits. What the clause
    // holds besides its first span — the merge state and detail — is never
    // cut: only the name gives.
    let wt_width: usize = super::spans_width(&wt_spans);
    let wt_rest = wt_width.saturating_sub(wt_spans.first().map_or(0, |s| s.content.width()));
    if wt_width > room {
        if let Some(first) = wt_spans.first_mut() {
            let cut = truncate(&first.content, room.saturating_sub(wt_rest).max(WT_BRANCH_FLOOR));
            *first = Span::styled(cut, first.style);
        }
    }
    let workspace = (!wt_spans.is_empty()).then(|| Line::from(wt_spans));
    // The ticket's pull requests (T-739), one row each under the branch
    // row, newest first, in the card's glyphs: what the forge said of
    // each, with the repository named only when it is not this one.
    let pr_rows = pr_rows(app, ticket.id, ink, room);
    // Under them, why the board's last move of the card did not happen
    // (T-749), while it still holds.
    let held = held_row(app, ticket.id, ink, room, now);
    let wt_row = u16::from(workspace.is_some()) + pr_rows.len() as u16 + u16::from(held.is_some());
    // Those rows are `^h`'s to a click (T-759): under the pad, the title
    // and the state line, and the branch row when there is one.
    if !pr_rows.is_empty() {
        let y = area.y + 3 + u16::from(workspace.is_some());
        let rect = Rect { x: area.x, y, width: area.width, height: pr_rows.len() as u16 };
        app.hits.borrow_mut().record(rect.intersection(area), crate::mouse::Target::Prs(ticket_id));
    }

    let zone_was = app.page_zone.replace(two_zone);
    let narrow_was = app.full_page.narrow.replace(narrow);
    if (zone_was, narrow_was) != (two_zone, narrow) {
        app.ctx_dirty();
    }
    app.set_ghost_drawn(None);
    let header = Rect { height: 1, ..area };
    let crowned = app.board.is_crowned(ticket_id);
    let mark = if crowned {
        format!("{} ", crate::glyphs::crown(theme.glyph_tier()))
    } else {
        String::new()
    };
    let lead = pad + mark.width();
    let title_area = chrome::ticket_header(f, app, header, ticket, editing.is_some(), lead);
    // The final cell is the resting title's padding or the edit cursor's room.
    let title_budget = usize::from(title_area.width).saturating_sub(lead + 1);
    let mut title_row = match editing {
        Some(buf) => {
            let (shown, cx) = edit_window(buf.as_str(), buf.width_before_cursor(), title_budget);
            let x = title_area.x + (lead as u16).min(title_area.width);
            let field = Rect { x, width: title_area.right() - x, ..title_area };
            if field.width > 0 {
                let at = (field.x + cx.min(field.width - 1), field.y);
                f.set_cursor_position(at);
                super::field_spot(app, field, at);
            }
            Line::from(vec![
                Span::raw(" ".repeat(pad)),
                Span::styled(mark, theme.crown_text()),
                Span::styled(shown, title_style),
            ])
        }
        None => {
            let title = truncate(&ticket.title, title_budget);
            let trailing_pad = usize::from(title_area.width).saturating_sub(lead + title.width());
            let mut spans = vec![Span::raw(" ".repeat(pad))];
            // The holder's title rests in the crown's tint, as its card's does
            // (T-442), and `^o` here sweeps it there from the plain ink on the
            // band's ground. Below TrueColor the tint is the quiet grey, so
            // the title keeps its ink and only the head walks it.
            let rest = if crowned && theme.paints_tags() {
                theme.crown_text().add_modifier(Modifier::BOLD)
            } else {
                title_style
            };
            let cs = theme.crown_text();
            match app.crowning_ms(ticket_id) {
                // One run, mark and title, so the glow crosses the gap.
                Some(elapsed) if crowned => {
                    let run = CrownSweep {
                        elapsed,
                        cells: mark.width() + title.width(),
                        before: title_style,
                        after: rest,
                        surface: theme.selected_bg.or(theme.bg),
                    };
                    let mark_run = CrownSweep { before: cs, after: cs, ..run };
                    spans.extend(super::card::swept_spans(theme, &mark_run, &mark, 0));
                    spans.extend(super::card::swept_spans(theme, &run, &title, mark.width()));
                }
                _ => {
                    if crowned {
                        spans.push(Span::styled(mark, cs));
                    }
                    spans.push(Span::styled(title, rest));
                }
            }
            spans.push(Span::raw(" ".repeat(trailing_pad)));
            Line::from(spans)
        }
    };
    for span in &mut title_row.spans {
        span.style = theme.selected_row().patch(span.style);
    }
    f.render_widget(Paragraph::new(title_row), title_area);
    let mut rows = vec![Line::default(), ident];
    rows.extend(workspace);
    rows.extend(pr_rows);
    rows.extend(held);
    f.render_widget(
        Paragraph::new(rows),
        Rect { y: area.y + 1, height: (2 + wt_row).min(area.height.saturating_sub(1)), ..area },
    );
    // One row between the last subtitle and the body, then the footer.
    let body_y = area.y + 4 + wt_row;
    let body_h = area.height.saturating_sub(5 + wt_row);
    let rail_y = body_y;
    let mut rail_h = body_h;
    // The ask field (T-476): the board card's Shift+Enter field, on the page
    // that shows the same ticket. The card's hangs UNDER the card because the
    // card is what names where the words go; here the whole page names it,
    // so the field hangs under what the zone is reading — the transcript or
    // the note — and when that content overflows the zone it stays at the
    // zone's foot, the content giving the rows up, the way a card's field
    // takes rows from the column and never from the card. Same rows, same
    // renderer as the board's (`card::render_ask_field`), so the two
    // surfaces cannot say different things about one seat.
    let ask = match &app.mode {
        Mode::Input {
            purpose:
                InputPurpose::Prompt { target, queued, immediately, accept_plan, plan, tier, .. },
            buffer,
        } if target.ticket() == Some(ticket_id) => {
            Some((buffer, *queued, *immediately, *accept_plan, *plan, tier.as_deref()))
        }
        _ => None,
    };
    // The field's rows at the width they will be drawn at: the zone's in the
    // two-zone layout (1 pad, 2-cell divider gap), the page's where the rail
    // is the screen or the preview is (1 pad each side).
    let field_w = if two_zone && !full {
        area.width - rail_w(area.width, app.prefs.shin_detail) - 3
    } else {
        area.width.saturating_sub(2)
    };
    app.full_page.body.set(Rect { y: body_y, height: body_h, ..area });
    if !full {
        app.full_page.rail_x.set(if two_zone { area.x + 1 + field_w } else { area.x });
    }
    // A short page keeps rows for what the ask is about; left with one, the
    // field scrolls sideways, as the board's.
    let rows = usize::from(body_h.saturating_sub(ASK_KEEPS)).clamp(1, super::card::ASK_LINES);
    let wrap = match ask {
        _ if rows == 1 => usize::MAX,
        Some(_) if two_zone => ask_width(app, ticket_id, row, field_w),
        _ => super::card::prompt_budget(field_w),
    };
    let room = super::card::AskRoom { wrap, rows };
    let field = ask.map(|(buf, queued, immediately, accept_plan, plan, tier)| {
        app.ask_wrap.set(crate::text::Wrap { width: wrap, bang: true });
        let ctx = CardCtx {
            theme,
            width: field_w,
            now_ms: now,
            spin: app.spin_frame(),
            names_key: false,
            row: false,
            elsewhere: &app.proposals.elsewhere,
            waits: &app.board.crown_waits,
            no_worktree: app.git.no_worktree,
        };
        super::card::render_ask_field(
            &ctx,
            app,
            &ask_target,
            buf,
            (queued, immediately),
            accept_plan,
            plan,
            tier,
            room,
        )
    });
    // The rows its words take, the delivery rows aside.
    let ask_rows = ask.map_or(1, |(buf, ..)| {
        let view = buf.past_bang().map_or_else(|| buf.clone(), |(rest, _)| rest);
        crate::text::edit_rows(&view, wrap, wrap, rows).0.len() as u16
    });
    // A field the body has no room for is not drawn; the mode word in the
    // footer still says ASK, and the keys still work.
    let field_rows = field.as_ref().map_or(0, |(rows, ..)| rows.len() as u16);
    let field = field.filter(|_| body_h > field_rows && rail_h > field_rows);
    let field_rows = if field.is_some() { field_rows } else { 0 };
    // Where the command list (T-1761) hangs: drawn last, over every ground
    // the page paints, the live pane's seam and sides included.
    // The zone's right edge, where a box narrower than the zone cuts the
    // rows beside it.
    let menu_at: std::cell::Cell<Option<(u16, u16, u16)>> = std::cell::Cell::new(None);
    let menu_clear: std::cell::Cell<u16> = std::cell::Cell::new(0);
    let draw_menu = |f: &mut Frame| {
        if let (Some((x, right, bottom)), Some(menu)) = (menu_at.get(), app.ask_menu()) {
            let clear = menu_clear.get();
            super::askmenu::draw(f.buffer_mut(), app, &menu, x, right, bottom, body_y, clear);
        }
    };
    let draw_field = |f: &mut Frame, x: u16, y: u16| {
        if let (Some((rows, x_off, y_off)), Some((buf, ..))) = (field.as_ref(), ask) {
            f.render_widget(
                Paragraph::new(rows.clone()),
                Rect { x, y, width: field_w, height: field_rows },
            );
            // The hardware cursor in the prompt row (06 §5.7), as on the card;
            // on its line's row in a field of lines (T-1191).
            let top_row = y;
            let y = y + *y_off;
            let at = (x + (*x_off).min(field_w.saturating_sub(1)), y);
            f.set_cursor_position(at);
            let words = Rect { x, y: top_row, width: field_w, height: ask_rows };
            ask_spot(app, buf, words, x + super::card::PROMPT_LEAD, at);
            // The command list over the field (T-1761), and a command's
            // own hint after the cursor.
            super::askmenu::draw_hint(f.buffer_mut(), app, at, x + field_w);
            menu_at.set(Some((x, x + field_w, top_row)));
        }
    };
    if two_zone {
        // Transcript preview: the selected rail session's latest assistant
        // reply, read through the same draw cache as the board's `p` peek
        // and the spoke scan (one entry per path since T-173). Bash sessions
        // have no transcript and preview nothing.
        // A hand row (phase 1) shows its asker's conversation beside it.
        let asked = match row {
            Some(RailRow::Hand(i)) => app.visit_hands(ticket_id).into_iter().nth(i),
            _ => None,
        };
        let asker = asked.as_ref().and_then(|h| app.hand_asker(ticket_id, h));
        let sel = match row {
            Some(RailRow::Session(s)) => Some(s),
            Some(RailRow::Hand(_)) => asker,
            _ => None,
        };
        let doc_view = match row {
            Some(RailRow::Note(n)) => Some(DocView::Note {
                meta: n,
                text: app.note_text(n),
                description: ticket.description().is_some_and(|d| d.id == n.id),
            }),
            Some(RailRow::CrownDoc(c)) => {
                Some(DocView::Crown { meta: c, text: app.crown_doc_text(c) })
            }
            Some(RailRow::CrownGhost(scope)) => Some(DocView::CrownGhost { scope }),
            _ => None,
        };
        let peek = sel.and_then(|s| app.peek_cache.displayed(s));
        // A mid-turn agent keeps composing past whatever the preview shows,
        // so the zone says so (bash panes work too, but have no transcript
        // for the line to qualify — Claude only).
        let working = sel.is_some_and(|s| {
            s.kind.is_agent() && (s.state == SessionState::Running || glyphs::is_compacting(s))
        });
        // A shell keeps no transcript — tmux is its only record — so the zone
        // shows the pane itself, under its own heading. Only ever what the
        // poll already fetched for THIS session: a stale capture under a
        // freshly selected row would be another session's screen.
        let tail_for = |key: TailKey| {
            app.shell_tail.as_ref().filter(|t| t.key == key).map(|t| t.lines.as_slice())
        };
        let shell = match row {
            Some(RailRow::Session(s)) => tail_for(TailKey::Session(s.id))
                .map(|lines| ShellView { key: doc_key(s.id, None), lines: Some(lines) }),
            // The ticket's terminal (T-366): the same pane story. A zone with
            // no capture yet says so rather than standing empty for the one
            // poll it takes.
            Some(RailRow::Terminal(t)) => TailKey::terminal(t)
                .map(|key| ShellView { key: terminal_key(key), lines: tail_for(key) }),
            _ => None,
        };
        // Before the notes, preview the local start or where to open the remote seat.
        let seat =
            matches!(row, Some(RailRow::NewAgent | RailRow::RemoteSeat | RailRow::HelperOffer(_)))
                .then_some(ticket_id);
        // A hand the board keeps no record of its asker for (phase 1): that
        // hand alone, never another session's words.
        let alone = asked.as_ref().filter(|_| asker.is_none());
        // The launch (T-1156): this frame's view of it, drawn by the zone and
        // acted out by the rail's shin. Asked every frame, so each step is
        // stamped the frame it is first seen.
        // It is the ticket's own agent's: a helper's page has none (T-2034).
        let launch = app.launch(ticket_id).filter(|_| {
            sel.is_none_or(|s| s.role.is_none()) && !matches!(row, Some(RailRow::HelperOffer(_)))
        });
        // The seat and a launch keep a closed box at the zone's foot
        // (T-1156), which the ask field opens in place, as the live window's.
        let boxed = seat.is_some() || sel.is_some_and(|s| launch.is_some() && launch::booting(s));
        let has_live_shot = sel.is_some_and(|s| app.live_shot(s.id).is_some());
        let hybrid = boxed || has_live_shot;
        // The ask's rows past its first (T-1191): on a box the field is
        // typed in, the box grows by them as the agent's own does, the
        // zone's content laid out that many rows shorter, so it moves up
        // rather than going under the field.
        let grow = match ask {
            Some(_) if hybrid && field.is_some() => ask_rows - 1,
            _ => 0,
        };
        // The content keeps the rows over the field: a zone that overflows
        // is cut at the field, not under it.
        // With the live window at the zone's foot (T-1143) the field hangs
        // under the reply, above the pane's rows: the zone keeps its whole
        // height and leaves the field's rows between the two.
        let content_h = if hybrid { body_h - grow } else { body_h - field_rows };
        // Fit the pane under the two heading rows and the seam, even before
        // its first capture. The local ask's extra lines only shorten the drawn zone.
        if !boxed && (has_live_shot || sel.is_some_and(|s| s.kind.is_agent() && s.state.has_pane()))
        {
            let edge = u16::from(ground::has_tide(theme, &app.prefs));
            // The layout a slide is leaving asks nothing of the pane.
            if app.full_page.under.get().is_none() {
                app.live_wish(field_w - edge, body_h.saturating_sub(3));
            }
        }
        let rail = Rect {
            x: area.x + field_w + 3,
            y: rail_y,
            width: rail_w(area.width, app.prefs.shin_detail).saturating_sub(1),
            height: rail_h,
        };
        // The page's one shin (T-1143), on the rail's foot whatever row the
        // cursor is on, so it never moves as the cursor walks the sessions
        // and the notes: the selected agent's state, else the ticket's
        // seated agent's, else its newest agent's. Its feet one row over the
        // zone's foot, which centres it on Claude Code's input row. While it
        // stands there the zone draws no shin of its own.
        let shin_rec = sel
            .filter(|s| s.kind.is_agent())
            .or_else(|| app.board.live_agent(ticket_id))
            .or_else(|| app.rail_sessions(ticket_id).into_iter().find(|s| s.kind.is_agent()));
        let shin_peek = shin_rec.and_then(|s| app.peek_cache.displayed(s));
        // What it acts out (T-1156, T-1252): an egg on a ticket with no
        // agent, still until the press and rocking while the worktree is
        // made; hatching the shin as a fresh agent starts, and a hop once it
        // is at its box; the agent's own state after that.
        let shin_act = match shin_rec {
            Some(rec) if !rec.kind.is_agent() => None,
            Some(rec) => Some(match &launch {
                Some(l) if l.fresh => (Anim::Waking, crate::text::hash64(rec.id)),
                _ if app.launch_ready_ms(ticket_id).is_some() => {
                    (Anim::Ready, crate::text::hash64(rec.id))
                }
                _ => (agent_anim(rec, shin_peek.as_deref(), now), crate::text::hash64(rec.id)),
            }),
            None if launch.is_some() => Some((Anim::Rocking, crate::text::hash64(ticket_id))),
            // Only where a start is offered: an archived ticket has no seat.
            None if app.new_agent_row(ticket_id) => {
                Some((Anim::Egg, crate::text::hash64(ticket_id)))
            }
            None => None,
        }
        .filter(|_| !full);
        // The larger shin on a wide rail (T-1575), the small one where the
        // rail's rows leave the larger no room or the rail is narrow.
        let sizes: &[Size] = if rail.width + 1 >= WIDE_RAIL_W {
            &[Size::Medium, Size::Small]
        } else {
            &[Size::Small]
        };
        let floor = (body_y + body_h).saturating_sub(1);
        // The rail keeps every row it needs and the shin stands under its
        // last row or not at all, never over a note. One row of slack
        // covers the badge row a selected session adds, so the walk from a
        // session to a note cannot make it come and go. The notes scroll
        // in what the shin leaves (T-1605): the rail's rows over each
        // size's tallest stage, largest first, so the window holds still
        // as the shin's animation changes, and a page too short for that
        // and a usable window steps down a size, then keeps the rail whole.
        let keep: Vec<u16> = if shin_act.is_some() && app.theme.creature_ink(false).is_some() {
            sizes.iter().filter_map(|&size| shin_cap(rail, floor, size)).collect()
        } else {
            Vec::new()
        };
        let rail_used = if full {
            // The lit hand is in the conversation: its head, drawn, has the
            // `X`, and the frame keeps it only once that is so (below).
            let lit = app.selected_hand(ticket_id).map(|id| (ticket_id, id.to_string()));
            app.hand_shown.set(crate::app::HandShown::Drawn(lit));
            app.needs_you_bottom.set(None);
            0
        } else {
            draw_rail(f, rail, &keep, app, ticket_id, rail_idx, now) as u16
        };
        let shin = shin_act.and_then(|(anim, key)| {
            let crown = app.shin_crown(ticket_id);
            sizes.iter().find_map(|&size| {
                rail_shin(app, rail, floor, size, anim, key, crown)
                    .filter(|(_, _, y)| rail.y + rail_used + 2 <= *y)
            })
        });
        let zone = Rect { x: area.x + 1, y: body_y, width: field_w, height: content_h };
        menu_clear.set(zone.right());
        page_zone = Some(zone);
        preview_area = Some(zone);
        // Full screen the ground reaches the page's own edge.
        let ground = Rect { width: zone.width + u16::from(full), ..zone };
        preview_ground(f, ground, theme);
        let mut companion = None;
        // How a crashed agent went (T-1975), on rows of its own under what
        // the zone has to read; full screen is the conversation's.
        let spoke = doc_view.is_some() || peek.as_deref().is_some_and(|p| p.text.is_some());
        let exit = sel.filter(|_| !full).map_or_else(Vec::new, |s| exit_block(app, s, spoke, zone));
        let words = Rect { height: zone.height - exit.len() as u16, ..zone };
        let (used, composer) = draw_preview(
            f,
            words,
            app,
            sel,
            peek.as_deref(),
            working,
            shell,
            doc_view,
            seat,
            alone,
            launch.as_ref(),
            shin.is_some() || full,
            ask_boxed,
            field_rows.saturating_sub(grow),
            &mut surface,
            &mut companion,
        );
        let used = if exit.is_empty() {
            used
        } else {
            let height = exit.len() as u16;
            let at = Rect { y: zone.y + (used as u16).min(words.height), height, ..zone };
            f.render_widget(Paragraph::new(exit), at);
            used + usize::from(height)
        };
        if full && !app.hand_on_screen(ticket_id) {
            app.hand_shown.set(crate::app::HandShown::Drawn(None));
            app.ctx_dirty();
        }
        // Under the content where it ends, at the zone's foot where it does
        // not: `used` is the whole zone exactly when the content overflowed.
        // With the live window (T-1143) `used` names the composer's own
        // prompt row, and the field is typed over it.
        let field_y = body_y + (used as u16).min(body_h - field_rows);
        match (composer, ask) {
            // Typed on the pane's composer row (T-1143), where the agent
            // reads it, in one row: no field of the page's own over the
            // pane's rules.
            (Some(c), Some((buf, queued, immediately, accept_plan, plan, tier)))
                if field.is_some() =>
            {
                // The card's own rule (`render_ask_field`): a delivery row
                // when the field it built has one.
                let delivery = field_rows > 1 + grow;
                // Over a dialog the rows go above the box, which stays
                // whole with its question: the words, then the delivery
                // row, over the pane's rows the seam left there.
                let field_y = if c.bare {
                    (body_y + used as u16).saturating_sub(1 + u16::from(delivery)).max(body_y)
                } else {
                    field_y
                };
                // The rows under the words' first — the box's bottom rule,
                // the status line, a dialog under the field — move down by
                // the lines past the first (T-1191), into the rows the zone
                // was laid out short of, and the lines take theirs.
                if grow > 0 {
                    let cols = zone.x - 1..zone.right();
                    let buf = f.buffer_mut();
                    for y in (field_y + 1..zone.y + zone.height).rev() {
                        for x in cols.clone() {
                            buf[(x, y + grow)] = buf[(x, y)].clone();
                        }
                    }
                    // The inserted rows inherit the ground at their column.
                    for y in field_y + 1..=field_y + grow {
                        for x in cols.clone() {
                            let cell = &mut buf[(x, y)];
                            cell.reset();
                            let style = surface
                                .as_ref()
                                .filter(|screen| {
                                    y >= screen.pane.y
                                        && (screen.pane.x..screen.pane.right()).contains(&x)
                                })
                                .map_or(
                                    Style::default().bg(theme.bg.unwrap_or(Color::Reset)),
                                    |screen| screen.body_style(Style::default()),
                                );
                            cell.set_style(style);
                        }
                    }
                    if let Some(r) = app.live_rect.get() {
                        app.live_rect.set(Some(Rect { height: r.height + grow, ..r }));
                    }
                }
                let placeholder =
                    super::card::ask_placeholder(app, &ask_target, accept_plan, queued, tier);
                let draft_style = |row| {
                    surface
                        .as_ref()
                        .filter(|screen| field_y + row >= screen.pane.y)
                        .map_or(Style::default().fg(theme.rest.base), |screen| {
                            Style::default().fg(screen.body_ink(theme, None))
                        })
                };
                let (rows, cx, cy) = composer_row(theme, c, buf, placeholder, room, draft_style);
                // The pane's own mark stays as the pane drew it: the row
                // begins at its words' column; over a dialog, or with a
                // shell line's `!` over the mark (T-1211), at the mark's.
                let shell = App::shell_line(buf.as_str());
                let x = if c.bare || shell { c.x } else { c.words_x };
                let n = rows.len() as u16;
                let rect = Rect { x, y: field_y, width: c.right - x, height: n };
                let rows: Vec<_> = rows
                    .into_iter()
                    .zip(field_y..)
                    .map(|(line, y)| match &surface {
                        Some(screen) if y >= screen.pane.y => screen.control_line(line),
                        _ => line,
                    })
                    .collect();
                f.render_widget(Paragraph::new(rows), rect);
                let at = (x + cx.min(rect.width.saturating_sub(1)), field_y + cy);
                f.set_cursor_position(at);
                ask_spot(app, buf, rect, c.words_x + 1, at);
                super::askmenu::draw_hint(f.buffer_mut(), app, at, rect.right());
                // The delivery row under the words, the card's, across the
                // pane's width on the selected ground: where the eye goes
                // after the words, with the key that cycles it.
                let under = field_y + n;
                if delivery && under < body_y + body_h {
                    let word = if app.sending_plan_back() {
                        "send plan back"
                    } else {
                        App::ask_mode_word(accept_plan, queued, immediately, plan)
                    };
                    let tier_word = app.field_tier_word(Some(&ask_target), tier);
                    let cycles = app.ask_mode_cycles(&ask_target);
                    let interrupts =
                        app.ask_interrupts(&ask_target, (queued, immediately), accept_plan, plan);
                    // T-1188: the armed delete's flash, on its phase.
                    let lit = interrupts.then(|| theme.delete_lit(app.spin_frame()));
                    let line =
                        delivery_row(theme, c, word, tier_word.as_deref(), cycles, lit, shell);
                    let line = match &surface {
                        Some(screen) if under >= screen.pane.y => screen.control_line(line),
                        _ => line,
                    };
                    let rect = Rect { x: c.x, y: under, width: c.right - c.x, height: 1 };
                    f.render_widget(Paragraph::new(line), rect);
                }
                // The command list (T-1761), on the pane's rows over the
                // box's top rule, which stays: the words keep their frame.
                let bottom = if c.bare { field_y } else { field_y.saturating_sub(1) };
                menu_at.set(Some((c.x, c.right, bottom)));
            }
            _ => draw_field(f, area.x + 1, field_y),
        }
        // The figure stays beside the original box while whole rows
        // below it move down with the queue or a growing editor.
        if let Some((rect, art)) = companion {
            f.render_widget(art, rect);
        }
        if let Some(surface) = &surface {
            surface.paint_edge(f.buffer_mut(), grow);
        }
        if let Some((stage, x, y)) = shin {
            stage.paint(f.buffer_mut(), x, y, rail);
            let drawn = stage.drawn(x, y);
            app.hits.borrow_mut().record(drawn.rect, crate::mouse::Target::Shin);
            *app.mascot.borrow_mut() = Some(drawn);
        }
        // Over the shin too: nothing the page paints covers the list.
        draw_menu(f);
    } else {
        // No zone, nothing to page: the footer must not offer `{ }`.
        app.preview.view.set(View::default());
        app.preview_measured();
        // With the rail as the screen there is no content to hang under, so
        // the field takes the page's last rows over the footer — the one
        // place a field can sit here without moving the row under the cursor.
        rail_h -= field_rows;
        // The selected hand's raise under the rail (phase 1): there is no
        // zone here, so a hand row gives the rail's last rows to a preview
        // of its asker's conversation around it. Any other row keeps the
        // rail whole, as it was.
        let asked = match app.rail_row() {
            Some(RailRow::Hand(i)) => app.visit_hands(ticket_id).into_iter().nth(i),
            _ => None,
        };
        // A session reached by scrolling an ask's conversation keeps that
        // reading under the rail, where the window was left.
        let reading = match app.rail_row() {
            Some(RailRow::Session(s)) if app.page_reading.get() == Some(s.id) => Some(s),
            _ => None,
        };
        // Off a hand row: the selected conversation's hands under the rail,
        // as before; the rail's notes give them up.
        let width = (area.width as usize).saturating_sub(4);
        let hand_layout = match (&asked, app.rail_row()) {
            _ if reading.is_some() => None,
            (Some(_), _) => None,
            (None, Some(RailRow::Session(rec))) => {
                Some((hands_key(rec.id), hand_blocks_picked(app, rec, width, rail_h as usize, 0)))
            }
            (None, _) => Some((
                crate::text::hash64((10u8, ticket_id)),
                unheld_blocks_picked(app, ticket_id, width, rail_h as usize),
            )),
        };
        let need = hand_layout
            .as_ref()
            .and_then(|(_, l)| l.span.as_ref())
            .map_or(0, |s| s.len() as u16 + 1);
        let open_here =
            asked.as_ref().is_some_and(|h| app.sheet_hand().is_some_and(|(s, _)| s.id == h.id));
        // A hand opening or folding with its detail (T-1884): SESSIONS steps
        // aside as far as it has opened.
        let moving = asked.as_ref().and_then(|h| app.hand_open_fraction(&h.id));
        app.answers.hands_only.set(open_here && moving.is_none());
        let open_here = open_here || moving.is_some();
        // A hand open under the rail (T-1633): SESSIONS steps aside, its
        // heading and rows with it, and NEEDS YOU keeps its own. A hand open
        // with its detail (T-1884) keeps NEEDS YOU to its own row too, the
        // rail scrolled to it, so its detail is in view however many ask.
        let step_aside = {
            let detailed = asked.as_ref().is_some_and(|h| {
                app.sheet_hand()
                    .is_some_and(|(s, o)| s.id == h.id && crate::app::hand_texts::has_detail(o))
            });
            let rows = if detailed { 1 } else { app.visit_hands(ticket_id).len() as u16 };
            rail_h.saturating_sub(2 + rows).max(NARROW_PREVIEW_ROWS.min(rail_h))
        };
        // The rail keeps the rows its cursor's hand needs first (it scrolls
        // around that row in what it has), the preview the rest.
        let reserve = if reading.is_some() {
            // Reading the conversation: half the page is the preview's (the
            // rail scrolls to keep the cursor's row).
            (rail_h / 2).max(NARROW_PREVIEW_ROWS).min(rail_h.saturating_sub(RAIL_HAND_MIN))
        } else if open_here {
            // Moving, the rail is drawn as it stood closed and the hand
            // rises over SESSIONS' rows as it opens (below).
            match moving {
                // Cached at another size, it is clamped as every reserve is.
                Some(_) => app.answers.open.closed_reserve.get().unwrap_or(step_aside).min(rail_h),
                None => step_aside,
            }
        } else if asked.is_some() {
            NARROW_PREVIEW_ROWS.min(rail_h / 2).min(rail_h.saturating_sub(RAIL_HAND_MIN))
        } else {
            rail_h.saturating_sub(rail_h.saturating_sub(need).max(rail_h.min(3)))
        };
        if !open_here {
            app.answers.open.closed_reserve.set(Some(reserve));
            app.answers.open.room_gain.set(0);
        }
        let rail = |reserve: u16| Rect {
            x: area.x + 1,
            y: rail_y,
            width: area.width.saturating_sub(2),
            height: rail_h.saturating_sub(reserve),
        };
        // A hand carrying the person's answer (T-1666) is measured against
        // what the rail leaves it: the rail drawn as it would be first.
        let answered =
            asked.as_ref().filter(|h| !open_here && answered_hand(app, ticket_id, &h.id).is_some());
        let before = answered.map(|_| (f.buffer_mut().clone(), app.hits.borrow().mark()));
        // Opening or folding (T-1884): the hand's head stands as far between
        // its closed and open rows as it has opened, over SESSIONS' rows,
        // from the bottom up, as the approved motion steps them aside.
        let open_used = moving.filter(|_| open_here && reserve < step_aside).map(|_| {
            let buf = f.buffer_mut().clone();
            let mark = app.hits.borrow().mark();
            let used = draw_rail(f, rail(step_aside), &[], app, ticket_id, rail_idx, now) as u16;
            *f.buffer_mut() = buf;
            app.hits.borrow_mut().rewind(mark);
            used
        });
        let mut rail_used = draw_rail(f, rail(reserve), &[], app, ticket_id, rail_idx, now) as u16;
        if let (Some(open), Some(k)) = (open_used, moving) {
            let gap = (rail_used.saturating_sub(open) as f32 * (1.0 - k)).round() as u16;
            app.answers.open.room_gain.set(gap as usize);
            rail_used = open + gap;
        }
        if let (Some(hand), Some((buf, mark))) = (answered, before) {
            // SESSIONS gives the hand more room when its head, words and reply
            // would overflow PREVIEW, as it does for an open hand.
            let room = rail_h.saturating_sub(rail_used + 1) as usize;
            let budget = room.saturating_sub(if room >= 6 { 2 } else { 1 });
            let asker = app.hand_asker(ticket_id, hand);
            if alone_layout(app, ticket_id, hand, asker, width).rows.len() > budget {
                *f.buffer_mut() = buf;
                app.hits.borrow_mut().rewind(mark);
                rail_used =
                    draw_rail(f, rail(step_aside), &[], app, ticket_id, rail_idx, now) as u16;
            }
        }
        let top = rail_y + rail_used + 1;
        let room = (rail_y + rail_h).saturating_sub(top) as usize;
        if let (true, true, Some((key, layout))) = (asked.is_none(), reading.is_none(), hand_layout)
        {
            // The selected hand stays on screen: what `X` lowers is shown.
            let rows = bind_hand_view(app, key, layout, room, false);
            if !rows.is_empty() && room > 0 {
                let rect = Rect {
                    x: area.x + 1,
                    y: top,
                    width: area.width.saturating_sub(2),
                    height: room as u16,
                };
                preview_ground(f, rect, theme);
                f.render_widget(Paragraph::new(rows), rect);
                preview_area = Some(rect);
                app.tip_area.replace(Some(crate::ui::TipArea::of(
                    rect,
                    Some(ticket_id),
                    page_keys(app),
                )));
            }
        }
        if asked.is_some() || reading.is_some() {
            let (rows, heading_rows) = match (&asked, reading) {
                (Some(hand), _) => narrow_hand_preview(app, ticket_id, hand, width, room),
                (None, Some(rec)) => narrow_reading_preview(app, rec, width, room),
                (None, None) => (Vec::new(), 0),
            };
            if !rows.is_empty() {
                let rect = Rect {
                    x: area.x + 1,
                    y: top,
                    width: area.width.saturating_sub(2),
                    height: room as u16,
                };
                // Rising over the rail drawn closed (T-1884), the hand's rows
                // hide what it drew there.
                if open_used.is_some() {
                    f.render_widget(ratatui::widgets::Clear, rect);
                }
                preview_ground(f, rect, theme);
                f.render_widget(Paragraph::new(rows), rect);
                preview_area = Some(rect);
                // Key tips hang over the transcript, below the preview heading.
                let first = top + heading_rows as u16;
                let words = Rect { y: first, height: rect.bottom().saturating_sub(first), ..rect };
                app.tip_area.replace(Some(crate::ui::TipArea::of(
                    words,
                    Some(ticket_id),
                    page_keys(app),
                )));
            }
        }
        draw_field(f, area.x + 1, area.y + area.height - 1 - field_rows);
        draw_menu(f);
    }

    // What this frame shows of the selected hand (phase 1) is the rail's
    // to say (`draw_rail` marks the open hand whose row it drew under the
    // cursor), before the footer asks: `X` is offered, and acts, only then.

    // ---- footer -----------------------------------------------------------
    // Rendered from the keymap like every other screen (`m` stays out of it
    // by carrying prio 0 — the merge conversation happens on the identity
    // line, next to the branch state it acts on).
    let footer =
        if status.is_empty() { vec![chrome::ticket_footer(app, area.width)] } else { status };
    f.render_widget(
        Paragraph::new(footer),
        Rect { x: area.x, y: area.y + area.height - 1, width: area.width, height: footer_height },
    );
    answers::overlay(f, app, preview_area, surface.as_ref());
    if let Some(zone) = page_zone {
        crate::strike::draw_page(f, app, ticket_id, zone);
    }
}

/// The open hand on the whole screen (T-1931, `tab`): the header, the hand
/// alone as the page draws it open, its answer rows under it, the footer.
/// No rail, shin or page text shares a row with it, so a drag in the
/// terminal copies only the hand's words.
fn draw_full_hand(f: &mut Frame, app: &App, ticket: &mesimon_core::board::Ticket, area: Rect) {
    let Some((s, _)) = app.sheet_hand() else { return };
    let id = s.id.clone();
    let hand = crate::app::VisitHand {
        id: id.clone(),
        by: s.seen.by.clone(),
        reason: s.seen.reason.clone(),
        at_ms: s.seen.at_ms,
    };
    super::chrome::draw_header(f, Rect { height: 1, ..area }, app, Some(&ticket.title));
    let body = Rect {
        x: area.x + 1,
        y: area.y + 2,
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(3),
    };
    app.answers.room.set(body.height as usize);
    let asker = app.hand_asker(ticket.id, &hand);
    let width = (body.width as usize).saturating_sub(GUTTER.len());
    let mut layout = alone_layout(app, ticket.id, &hand, asker, width);
    layout.rows.truncate(body.height as usize);
    // During the rise the receding page still has marks from another layout.
    if app.full_fraction().is_none() {
        app.tip_area.replace(Some(crate::ui::TipArea::of(
            body,
            Some(ticket.id),
            Rc::new(layout.keys),
        )));
    }
    preview_ground(f, body, &app.theme);
    f.render_widget(Paragraph::new(layout.rows), body);
    answers::overlay_full(f, app, body);
    app.hand_shown.set(crate::app::HandShown::Drawn(Some((ticket.id, id))));
    let footer = Rect { y: area.bottom().saturating_sub(1), height: 1, ..area };
    f.render_widget(Paragraph::new(vec![chrome::ticket_footer(app, area.width)]), footer);
}

/// Paint through the left page margin while keeping text in its inset.
fn preview_ground(f: &mut Frame, area: Rect, theme: &crate::theme::Theme) {
    let left = area.x.saturating_sub(1);
    let rect = Rect::new(left, area.y, area.right() - left, area.height);
    f.buffer_mut().set_style(rect, Style::default().bg(theme.bg.unwrap_or(Color::Reset)));
}

/// Draws the zone and returns the rows it wrote, capped at the zone's height.
/// The page rows the ask field's words leave: its delivery rows, and the
/// zone's heading with a row or two under it.
const ASK_KEEPS: u16 = 6;

/// The cells the page's ask field wraps at (T-2020): one number for a field
/// under the content and for one typed on the box at the zone's foot, whose
/// columns are the live pane's, so the rows laid out are the rows drawn.
fn ask_width(app: &App, ticket: ulid::Ulid, row: Option<RailRow<'_>>, zone_w: u16) -> usize {
    let own = super::card::prompt_budget(zone_w);
    let sel = match row {
        Some(RailRow::Session(s)) => Some(s),
        Some(RailRow::Hand(i)) => {
            app.visit_hands(ticket).into_iter().nth(i).and_then(|h| app.hand_asker(ticket, &h))
        }
        _ => None,
    };
    // Over a trust question the field is the page's own, under the words.
    let on_hand = matches!(row, Some(RailRow::Hand(_)));
    let sel = sel.filter(|s| on_hand || app.trust_ask(s).is_none());
    let Some((rec, shot)) = sel.and_then(|s| Some((s, app.live_shot(s.id)?))) else { return own };
    let page = PanePage::of(app, rec, shot, zone_w);
    own.min(composer_budget(page.words_col(page.shot.prompt_row()), page.box_cols())).max(1)
}

/// The ask field's rows, for a click to place its cursor (T-716, T-2020):
/// its words start in column `words_x`. A cursor before a shell line's `!`
/// stands on that mark, left of the words, whose first cell it counts as.
fn ask_spot(
    app: &App,
    buf: &crate::text::EditBuffer,
    rows: Rect,
    words_x: u16,
    cursor: (u16, u16),
) {
    let cell = buf.cursor_cell(app.ask_wrap.get());
    let at = (cursor.0.max(words_x), cursor.1);
    app.hits.borrow_mut().record(rows, crate::mouse::Target::Ask { at, cell });
}

/// The pane's screen as the page draws it, and the columns its box takes:
/// read before the zone is laid out as well, as the ask field typed on that
/// box wraps at them and the zone gives up the rows it takes (T-2020).
struct PanePage {
    shot: Rc<live::Shot>,
    trust_keys: Option<usize>,
    trust_anchor: Option<usize>,
    edge: live::Background,
    /// The pane's columns on the page.
    width: u16,
}

impl PanePage {
    fn of(
        app: &App,
        rec: &mesimon_core::board::SessionRecord,
        shot: Rc<live::Shot>,
        zone_w: u16,
    ) -> Self {
        let open = asking_here(app, rec.ticket);
        let shot = if open && rec.kind == SessionKind::Agy && !rec.on_trust_dialog() {
            app.live
                .as_ref()
                .filter(|live| live.session == rec.id)
                .and_then(live::Live::redrawing_from)
                .unwrap_or(shot)
        } else {
            shot
        };
        // The screen as the page shows it (T-1156): nothing under the box,
        // whose place a row of the page's own facts takes, and the agent's
        // key hints out of its status rows.
        // On the folder trust dialog (T-1167) the page's keys answer it, not
        // the dialog's: its pointer goes and its key row is the page's.
        // The seam is found by the pointer, so a trust dialog's is read off
        // the pane's own screen: `for_trust` only adds rows at the end.
        let (page, trust_keys, edge) = app.live_page(&shot, rec.on_trust_dialog());
        // So is any dialog's (T-1198): the page draws it without its pointer.
        let trust_anchor =
            (trust_keys.is_some() || shot.box_rows().is_none()).then(|| shot.anchor());
        let width = zone_w - u16::from(ground::has_tide(&app.theme, &app.prefs));
        // Decide fit before removing footer hints. If the figure is
        // outside the zone, close the box by its rules and let the
        // ordinary footer treatment move all the words, name included.
        let shot = match page.beside_box() {
            Some(cols) if page.art_edge() > usize::from(width) => {
                Rc::new(shot.without_art(cols).for_page())
            }
            _ => page,
        };
        Self { shot, trust_keys, trust_anchor, edge, width }
    }

    /// The box's columns, its rule at the rows' drawn width: a capture from
    /// before a resize is wider or narrower than the zone until the next.
    fn box_cols(&self) -> usize {
        let cols = self.shot.beside_box().unwrap_or(usize::from(self.shot.cols));
        cols.min(usize::from(self.width))
    }

    /// The column the ask field's words start in: the pane's own on its
    /// `prompt` row, the page's mark's over a dialog.
    fn words_col(&self, prompt: Option<usize>) -> usize {
        prompt.map_or(2, |p| live::words_col(&self.shot.rows[p].text))
    }
}

#[allow(clippy::too_many_arguments)] // one call site; a params struct would just rename the args
fn draw_preview(
    f: &mut Frame,
    area: Rect,
    app: &App,
    record: Option<&mesimon_core::board::SessionRecord>,
    peek: Option<&crate::peek::Peek>,
    working: bool,
    shell: Option<ShellView<'_>>,
    doc_view: Option<DocView<'_>>,
    seat: Option<ulid::Ulid>,
    alone: Option<&crate::app::VisitHand>,
    launch: Option<&Launch>,
    shin_on_rail: bool,
    ask_boxed: Option<&(&str, String)>,
    editor_rows: u16,
    surface: &mut Option<ScreenGround>,
    companion: &mut Option<(Rect, Paragraph<'static>)>,
) -> (usize, Option<Composer>) {
    let theme = &app.theme;
    let session = record.map(|s| s.id);
    let mut lines: Vec<Line<'static>> = Vec::new();
    // The heading carries the paging keys on its right while the zone
    // overflows (T-158: the hint beside the thing it pages, off the footer)
    // — drawn last, from THIS frame's measurement (T-1143: read from the
    // last frame's, `{ }` came a frame late each time the zone changed
    // shape, and the page took a second to settle). A branch pushes a
    // blank row and names its word; `head` puts the heading in its place
    // once the rows below are measured.
    let mut word: Option<&'static str> = None;
    let mut sub: Option<&'static str> = None;
    // The ticket whose closed box stands at the zone's foot (T-1156): the
    // seat's, and a launch's, where the agent's box will be.
    let mut foot: Option<ulid::Ulid> = None;
    // The row the conversation's pills stand on and its jump pill (T-1174),
    // drawn over the zone's rows once they are.
    let mut pill: Option<(u16, Option<Line<'static>>)> = None;
    // What a drag copies from, full screen (T-2029): the words' first
    // column, and whether a branch has said its rows already.
    let mut gutter = GUTTER.len();
    let mut copied = false;
    let full = app.page_full();
    let heading = |word: &str, sub: Option<&str>| -> Line<'static> {
        let ctx = app.frame_ctx();
        // `hl` and `tab` first (T-2035, T-2029), while the page has the
        // keys: a field or an open hand has its own.
        let tab = matches!(app.mode, Mode::Normal) && app.scope() == keymap::Scope::Ticket;
        let verbs = [keymap::Verb::PromptPrev, keymap::Verb::FullPage, keymap::Verb::PageDown];
        let keys: Vec<&keymap::Binding> = verbs
            .iter()
            .filter(|v| tab || **v == keymap::Verb::PageDown)
            .filter_map(|v| keymap::binding_for(keymap::Scope::Ticket, *v, &ctx))
            .collect();
        // Full screen the rail is not there to say whose words these are.
        let mut spans = match record.filter(|_| full && word == "PREVIEW") {
            Some(rec) => full::heading(app, rec),
            None => {
                vec![Span::styled(format!(" {word}"), theme.dim1().add_modifier(Modifier::BOLD))]
            }
        };
        let mut used = super::spans_width(&spans);
        // Full screen the session's name is short and the keys are more.
        let half = area.width as usize / 2;
        let room =
            if full { half.max((area.width as usize).saturating_sub(used + 4)) } else { half };
        let keys = chrome::hint_spans(&keys, &ctx, &theme.rest, room);
        let keys_w: usize = super::spans_width(&keys);
        if let Some(sub) = sub {
            let room =
                (area.width as usize).saturating_sub(used + keys_w + usize::from(keys_w > 0) + 4);
            if room >= 4 {
                let sub = format!(" ∙ {}", truncate(sub, room));
                used += sub.width();
                spans.push(Span::styled(sub, theme.dim2()));
            }
        }
        if keys_w > 0 {
            spans.push(Span::raw(
                " ".repeat((area.width as usize).saturating_sub(used + keys_w + 1)),
            ));
            spans.extend(keys);
        }
        Line::from(spans)
    };
    // Until something below measures a document, there is nothing to page.
    app.preview.view.set(View::default());
    app.preview_measured();
    // The selected session's latest assistant reply, wrapped into whatever
    // height the zone has left. Absent transcript (bash, fresh spawn) means
    // no section at all — a heading over nothing is noise — UNLESS the agent
    // is mid-turn: then the section closes with the rail's own spinner and
    // state word, so a stale reply (or no reply yet) reads as in-progress.
    // A thought is never a reply (T-1601): the conversation's thinking
    // block has it, clipped, while the turn runs.
    // A conversation still being read (the crown's acts' first read, or
    // the transcript's own off the UI thread, T-1837) holds the zone rather
    // than flash the last reply alone where the conversation will stand.
    let history_pending = record.is_some_and(|r| {
        r.kind.is_agent()
            && r.transcript_path.is_some()
            && !app.page_transcripts.contains_key(&r.id)
            && (app.crown_acts.first_read_pending() || app.page_transcript_opening(r.id))
    });
    // A hand row whose asker's conversation is on its way (T-1837): the
    // hand draws now, from the board, where the conversation will put it.
    let rail_hand = app.rail_hand().map(|(hand, _)| hand);
    let on_hand = rail_hand.is_some();
    let due_hand = rail_hand.zip(record.filter(|r| app.page_conversation_due(r)));
    let reply = peek.filter(|p| !p.thought && !history_pending).and_then(|p| p.text.as_deref());
    // A turn whose page holds thoughts and steps and nothing said yet: its
    // conversation is the thinking block alone.
    let thinking_only = record.is_some_and(|r| {
        r.state == SessionState::Running
            && app
                .page_transcripts
                .get(&r.id)
                .is_some_and(|t| t.is_empty() && t.thinking().is_some())
    });
    // A conversation the page already holds is drawn whether or not the
    // latest reply has been read for it (T-1650): right after a handover
    // the peek lands later, and a thought is never a reply, so without
    // this the zone fell to the hands alone and lost the conversation.
    let held =
        record.is_some_and(|r| app.page_transcripts.get(&r.id).is_some_and(|t| !t.is_empty()));
    // A shell keeps no transcript, so the zone shows its pane instead. One
    // heading covers both, and PREVIEW is the honest word for either: neither
    // side is the record, both are the last of it, and the rail row beside it
    // already says which session the cursor is on (author 2026-09-01).
    if let Some(ShellView { key, lines: tail }) = shell {
        word = Some("PREVIEW");
        lines.push(Line::default());
        lines.push(Line::default());
        let Some(tail) = tail else {
            lines.push(Line::from(Span::styled("   reading its pane", theme.dim3())));
            let used = lines.len();
            if let Some(w) = word {
                lines[0] = heading(w, sub);
            }
            f.render_widget(Paragraph::new(lines), area);
            return (used, None);
        };
        if tail.is_empty() {
            lines.push(Line::from(Span::styled("   nothing on screen yet", theme.dim3())));
        }
        let budget = (area.height as usize).saturating_sub(lines.len());
        let width = (area.width as usize).saturating_sub(4);
        let rows: Vec<Line<'static>> = tail
            .iter()
            .map(|row| {
                // Output is column-aligned — wrapping would mangle the
                // alignment it was printed with, so an over-wide line is cut
                // instead. It goes through the peek's sweep first: a pane
                // holds whatever a command decided to print, box-drawing and
                // all.
                let row = crate::text::truncate(&crate::peek::sanitize(row), width);
                Line::from(Span::styled(row, theme.dim1()))
            })
            .collect();
        // Newest at the bottom, exactly as the pane holds it: the latest
        // command and what it printed are what the rows are for, so a tail
        // too long for the zone loses its top, never its end — until `{`
        // asks for the top, and then the window is the reader's.
        let shown = window(app, Some(key), &rows, budget, width, true);
        gutter = 3;
        for row in shown {
            let mut spans = vec![Span::raw("   ")];
            spans.extend(row.spans);
            lines.push(Line::from(spans));
        }
    } else if let Some(DocView::Note { meta, text, description }) = doc_view {
        // A note, whole: the same rich text as a reply, paged the same way,
        // keyed to the note and its revision so an agent's rewrite starts
        // the page at the top.
        word = Some(if description { "DESCRIPTION" } else { "NOTE" });
        lines.push(Line::default());
        lines.push(Line::default());
        match text {
            None => lines.push(Line::from(Span::styled("   fetching", theme.dim3()))),
            Some(text) => {
                let budget = (area.height as usize).saturating_sub(lines.len());
                // Two columns in from the zone's edge (`margin`), as the
                // conversation is: the pane's marks stand out to its left.
                let width = (area.width as usize).saturating_sub(3);
                let key = note_key(meta);
                let (layout, children) = app.note_subtasks(meta.id, meta.rev);
                let render = |src: &str| {
                    crate::rich::render_note(
                        src,
                        children,
                        width,
                        &app.theme,
                        crate::rich::Surface::Ground,
                        Newline::of_note(meta),
                        None,
                    )
                };
                let rows = rendered_custom(app, key ^ layout, width, None, |_| render(text));
                // Enter in the summary dialog (T-696) asked for one of this
                // note's lines: the rows above it are what the text before
                // the line renders to at this width, so that is the window's
                // top. Asked once; the pager keeps it until the keys move.
                if let Some((note, line)) = app.summary_jump.get() {
                    if note == meta.id {
                        let at = text.split_inclusive('\n').take(line).map(str::len).sum::<usize>();
                        let above = render(&text[..at]).len();
                        app.preview.request.set(Some((key, above)));
                        app.summary_jump.set(None);
                    }
                }
                let shown = window(app, Some(key), &rows, budget, width, false);
                doc_tip_area(app, area, lines.len(), budget, rendered_keys(app));
                lines.extend(margin(shown));
            }
        }
    } else if let Some(DocView::Crown { meta, text }) = doc_view {
        word = Some(meta.scope.heading());
        sub = Some(meta.scope.display_path());
        lines.push(Line::default());
        lines.push(Line::default());
        match text {
            None => lines.push(Line::from(Span::styled("   fetching", theme.dim3()))),
            Some(text) => {
                let budget = (area.height as usize).saturating_sub(lines.len());
                let width = (area.width as usize).saturating_sub(3);
                let key = crown_doc_key(meta);
                let rows = rendered(app, key, width, || text, Newline::Break);
                let shown = window(app, Some(key), &rows, budget, width, false);
                doc_tip_area(app, area, lines.len(), budget, rendered_keys(app));
                lines.extend(margin(shown));
            }
        }
    } else if let Some(DocView::CrownGhost { scope }) = doc_view {
        use mesimon_core::command::CrownScope;
        use mesimon_core::crowndoc;
        word = Some(scope.heading());
        sub = Some(scope.display_path());
        lines.push(Line::default());
        lines.push(Line::default());
        let width = (area.width as usize).saturating_sub(GUTTER.len() + 1);
        let (intro, mut about) = match scope {
            CrownScope::Global => ("No global playbook yet.", crowndoc::GLOBAL_ABOUT.to_string()),
            CrownScope::Board => ("No board playbook yet.", crowndoc::BOARD_ABOUT.to_string()),
        };
        if scope == CrownScope::Board && !app.crown_doc_exists(CrownScope::Global) {
            about.push(' ');
            about.push_str(crowndoc::BOARD_NO_GLOBAL);
        }
        lines.push(Line::from(Span::styled(format!("{GUTTER}{intro}"), theme.base())));
        lines.push(Line::default());
        for row in crate::peek::wrap(&about, width, usize::MAX) {
            lines.push(Line::from(Span::styled(format!("{GUTTER}{row}"), theme.dim1())));
        }
        lines.push(Line::default());
        let drawn = match app.crown_doc_disk_probe.get(&scope) {
            Some(crate::app::CrownDiskProbe::Empty) => {
                lines.push(Line::from(Span::styled(
                    format!(
                        "{GUTTER}An empty {} is on disk ∙ n fills it with the starter",
                        scope.rail_label()
                    ),
                    theme.dim2(),
                )));
                crate::app::GhostDrawn::Bare(scope)
            }
            Some(
                crate::app::CrownDiskProbe::Blocked(why) | crate::app::CrownDiskProbe::Unread(why),
            ) => {
                lines.push(Line::from(Span::styled(
                    format!("{GUTTER}{why} ∙ enter retries"),
                    theme.dim2(),
                )));
                crate::app::GhostDrawn::Refused(scope)
            }
            None => {
                let text = app.starter_text_for(scope);
                let label =
                    if text == crowndoc::BOARD_STUB_TEXT { "BOARD STUB" } else { "STARTER" };
                lines.push(Line::from(Span::styled(
                    format!("{GUTTER}{label}"),
                    theme.dim2().add_modifier(Modifier::BOLD),
                )));
                lines.push(Line::default());
                let budget = (area.height as usize).saturating_sub(lines.len());
                let key = crate::text::hash64((4u8, scope, text.len()));
                let rows = rendered(app, key, width, || text, Newline::Break);
                let shown = window(app, Some(key), &rows, budget, width, false);
                // `enter` adds what is on screen (PROMISES: created only if
                // you accept one): with no room for the starter's first
                // rows, it opens the editor instead.
                let room = shown.len() >= rows.len().min(GHOST_STARTER_MIN_ROWS);
                lines.extend(margin(shown));
                if room {
                    crate::app::GhostDrawn::Starter(scope, text)
                } else {
                    crate::app::GhostDrawn::Bare(scope)
                }
            }
        };
        app.set_ghost_drawn(Some(drawn));
    } else if let Some((rec, ask)) =
        record.filter(|_| !on_hand).and_then(|r| Some((r, app.trust_ask(r)?)))
    {
        // The trust question (T-2085): what is asked and how to answer it, in
        // place of the pane's dialog. The ask field hangs under it, and a
        // conversation there is stays in sight, as a wake's does.
        word = Some("PREVIEW");
        lines.push(Line::default());
        lines.extend(trust::rows(app, rec, &ask, area.width as usize));
        let height = (area.height as usize).saturating_sub(usize::from(editor_rows));
        let room = height.saturating_sub(lines.len() + 1);
        push_muted_conversation(app, rec, area, room, &mut lines);
        lines.truncate(height.max(1));
    } else if let Some(l) = launch.filter(|_| record.map_or(seat.is_some(), launch::booting)) {
        // The launch (T-1156): from the press to the agent's box, what the
        // board is doing, step by step, with its seconds — in place of the
        // seat's invitation (its press is spent) and of a pane still drawing
        // its first screen.
        word = Some("PREVIEW");
        lines.push(Line::default());
        foot = record.map(|r| r.ticket).or(seat);
        if let Some(ticket) = foot {
            lines.extend(launch_rows(app, ticket, record, l, area));
            // A wake (T-1611): the conversation stays in sight under the
            // list, muted, at its foot over the box, so the page never reads
            // as though it were gone. Only in the rows the box leaves.
            if let Some(rec) = record.filter(|_| area.width >= 12) {
                let foot_n = foot_rows(app, ticket, area, ask_boxed).len();
                // A blank row parts it from the list, and one from the box.
                let room = (area.height as usize).saturating_sub(foot_n + lines.len() + 2);
                push_muted_conversation(app, rec, area, room, &mut lines);
            }
        }
    } else if let Some((rec, shot)) = record.and_then(|r| app.live_shot(r.id).map(|s| (r, s))) {
        // The live window (T-1143): the pane as tmux holds it at the zone's
        // foot — the composer, a question, a prompt, in the agent's own
        // inks — under up to `FADE_ROWS` of the pane's rows going out toward
        // the page ground, under the conversation as mesimon reads it. The
        // seam is where the pane's composer or dialog begins
        // (`Shot::anchor`); a dialog taller than the box moves it up, and
        // the turn's end moves it back. The screen edge takes one row
        // between the conversation and the first pane row.
        word = Some("PREVIEW");
        lines.push(Line::default());
        lines.push(Line::default());
        let closed = !asking_here(app, rec.ticket);
        let page = PanePage::of(app, rec, shot, area.width);
        let PanePage { trust_keys, trust_anchor, edge, width: pane_width, .. } = page;
        let shot = &*page.shot;
        let zone_h = (area.height as usize).saturating_sub(lines.len() + 1);
        // The screen as the page draws it (`Shot::view`): to its last row
        // with words or paint, an unpainted blank run as one row. The live
        // rows start at the seam and go down, the zone's height at
        // most, keeping the bottom: a dialog taller than the zone loses its
        // top, never its options.
        let anchor = trust_anchor.unwrap_or_else(|| shot.anchor());
        // Two columns in from the pane's own left edge (`margin`), the
        // pane's `⏺` and `❯` marks out to their left.
        let width = (area.width as usize).saturating_sub(3);
        // Where the selected hand sits among the hand rows, when they are
        // the conversation here.
        let mut picked = None;
        // A hand open full screen (T-2029) has the pane's rows too, until it
        // folds: laid for rows the pane then covered, the choice Enter sends
        // or the words being typed would be under it.
        let answering = full && closed && app.sheet_hand().is_some();
        // The rows an open hand may take (T-1633): the zone, at most, less
        // the pills' row full screen; the pane's rows under a closed one are
        // laid out from the document, after.
        app.answers.room.set(zone_h.saturating_sub(usize::from(answering)));
        let conversation = conversation(app, rec, width);
        let has_conversation = conversation.is_some();
        let doc = match conversation {
            Some((key, rows)) => Some((key, rows, true)),
            None => {
                let hands = standalone_hands(app, rec).hands;
                if hands.is_empty() {
                    reply.map(|text| {
                        let key = doc_key(rec.id, Some(text));
                        let rows = rendered(app, key, width, || text, Newline::Space);
                        (key, Rc::new(Rows::from(rows)), false)
                    })
                } else {
                    // No conversation to place them in (phase 1): the
                    // session's hands for the person are its rows over the
                    // pane, so the page shows what `X` lowers. Full screen
                    // they are paged as a conversation is (T-2029), under
                    // the key a session with no pane has for them.
                    let (key, splice_key) = if full {
                        (hands_key(rec.id), hands_key(rec.id))
                    } else {
                        (crate::text::hash64((rec.id, "hands", &hands)), 0)
                    };
                    let layout = hand_blocks_picked(app, rec, width, usize::MAX, splice_key);
                    picked = layout.span.clone().filter(|_| !full);
                    Some((key, Rc::new(Rows::from(bind_layout(app, key, layout))), true))
                }
            }
        };
        // What the pager and the pills go through: the conversation, or full
        // screen the hands in its place.
        let paged = has_conversation || (full && matches!(doc, Some((_, _, true))));
        // The box, closed (T-1156), is its top rule alone: the rows under
        // it to its bottom rule are not drawn, and the zone has their room.
        // Open, the pane's rows are all drawn, the status line under the
        // field as the pane has it (the author: "don't hide the lines
        // below it"); the rows over the box move up by the two the field
        // takes.
        let boxed = shot.page_box();
        let (view, at) = shot.page_view(anchor, boxed);
        // Beside the companion the closed box keeps its rows, the art drawn
        // past its columns as the pane has it, and the box is those columns.
        let beside = shot.beside_box();
        let box_w = page.box_cols();
        let rule_ink = page_rule_ink(theme);
        // The conversation's rows carry their gutter; a bare reply's get it
        // here. `tail` says which, as only the conversation follows its foot.
        // The fade is the pane's rows the conversation does not hold yet:
        // walked up from the seam, it stops at the first row whose words
        // the conversation's newest rows already say (`live::Said`), so an
        // idle agent's last sentence is read once, and what the file has
        // not caught up with — a sentence still streaming, a running tool,
        // the turn's spinner line — still goes out into the page. The
        // thinking block's thought is said whole (T-1651): agy's row of it,
        // clipped wider than the block's, is still the thought.
        let thread = crate::text::hash64((8u8, rec.id));
        let said = doc.as_ref().map(|(_, rows, _)| {
            let tail: Vec<String> = rows
                .lines(rows.len().saturating_sub(SAID_ROWS)..rows.len())
                .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
                .collect();
            let arrive = app.page_arrive.borrow();
            let thought =
                arrive.drawn_block.as_ref().filter(|b| b.0 == thread).map(|b| b.4.as_str());
            live::Said::of(tail.iter().map(String::as_str).chain(thought))
        });
        // The zone's rows for the screen's rows `view`: the live window
        // from the seam down, the fade over it, the conversation's room.
        let prompt_row = shot.prompt_row();
        let lay = |view: &[usize]| {
            if answering {
                let end = view.len();
                let (queued, drawn_n, fade_n) = (None, 0, 0);
                return Lay { queued, live_from: end, drawn_n, above: end, fade_n, top_n: zone_h };
            }
            // A queued ask (T-1189): the closed box is its rule, the ask's
            // words and the row that says when they go, in the open field's
            // rows, so one row of words opens without a row moving. Only
            // while the box's top rule is among the rows drawn.
            let fit = |box_rows: usize| {
                let collapse = match boxed {
                    Some((top, _, bottom)) if closed => {
                        let held = if beside.is_some() { bottom + 1 - top } else { 0 };
                        (bottom + 1 - top) as isize - box_rows.max(held) as isize
                    }
                    _ => 0,
                };
                let live_n = ((view.len() - at) as isize).min(zone_h as isize + collapse).max(0);
                (collapse, live_n as usize)
            };
            let queued = boxed.zip(ask_boxed).filter(|_| closed && trust_keys.is_none()).and_then(
                |((top, ..), ask)| {
                    // The pane's own prompt mark, which the open field keeps.
                    let mark = prompt_row.and_then(|p| shot.rows[p].text.trim().chars().next());
                    let rows = queued_box(app, ask, 0, box_w, LIVE_WORDS, mark, rule_ink)?;
                    let (_, live_n) = fit(rows.len());
                    view[view.len() - live_n..].contains(&top).then_some(rows)
                },
            );
            let (collapse, live_n) = fit(queued.as_ref().map_or(1, Vec::len));
            // Without a visible prompt the open ask sits above the dialog.
            // Keep its words and delivery row below the transcript, even
            // without preceding fade rows.
            let (live_n, bare_rows) = if !closed
                && !prompt_row.is_some_and(|p| view[view.len() - live_n..].contains(&p))
            {
                let rows = usize::from(editor_rows).min(zone_h);
                (live_n.min(zone_h - rows), rows)
            } else {
                (live_n, 0)
            };
            let live_from = view.len() - live_n;
            let drawn_n = (live_n as isize - collapse).max(0) as usize;
            // The fade is the screen's last rows over the seam, past the
            // blank between them: Claude Code keeps its composer at the foot
            // of an empty screen, and four blank rows going out are a gap.
            let mut above = live_from;
            if above > 0 && shot.rows[view[above - 1]].unpainted_blank() {
                above -= 1;
            }
            let room = live::FADE_ROWS.min(zone_h - drawn_n);
            let mut from = above;
            while from > 0 && above - from < room {
                if said.as_ref().is_some_and(|s| s.holds(&shot.rows[view[from - 1]].text)) {
                    break;
                }
                from -= 1;
            }
            // A blank row the walk took stays: it parts the conversation
            // from the pane's fresh rows the way the pane parts its messages.
            let fade_n = above - from;
            let top_n = zone_h - drawn_n - fade_n.max(bare_rows);
            Lay { queued, live_from, drawn_n, above, fade_n, top_n }
        };
        // The thinking block over the seam says what agy's spinner under it
        // says (T-1638): the spinner keeps its frame and its clock, its rows
        // one, and the words are read once. Only while the block is drawn:
        // the conversation has its two rows or more.
        let block = doc.is_some().then(|| app.page_arrive.borrow().drawn_block.clone()).flatten();
        let spinner = block
            .filter(|b| b.0 == thread && rec.kind == SessionKind::Agy && trust_keys.is_none())
            .and_then(|b| shot.agy_spinner_saying(&b.2))
            .filter(|(rows, _)| view.get(at) == Some(&rows.start));
        let trimmed = spinner.as_ref().map(|(rows, _)| {
            let mut view = view.clone();
            view.retain(|i| !(rows.start + 1..rows.end).contains(i));
            let laid = lay(&view);
            (view, laid)
        });
        let (spinner, view, layout) = match trimmed {
            Some((trimmed, laid)) if laid.top_n >= 2 => (spinner, trimmed, laid),
            _ => {
                let laid = lay(&view);
                (None, view, laid)
            }
        };
        let Lay { live_from, drawn_n, fade_n, top_n, .. } = layout;
        // The conversation keeps the rows over the window, resting on the
        // fade — at its foot until `{` asks for earlier, so a short one
        // reads into the pane rather than hanging under the heading; two
        // rows or fewer is a heading over nothing.
        if top_n >= 2 {
            // An overflowing transcript shares its last row with the jump
            // button, above the fixed live pane and editor.
            let reading = !on_hand;
            let pill_row = paged
                && (full || reading)
                && doc.as_ref().is_some_and(|(_, rows, _)| rows.len() > top_n);
            let transcript_room = top_n - usize::from(pill_row);
            let mut transcript_end = lines.len() + transcript_room;
            let hand_window = if let Some((key, rows, true)) = &doc {
                let span = picked.clone();
                let viewport = span.is_none().then_some(HandViewport {
                    total: rows.len(),
                    height: zone_h,
                    bottom_aligned: true,
                    heading_gap: has_conversation && !full,
                });
                reveal_hand(app, rec.ticket, *key, transcript_room, false, viewport, |id| {
                    hand_run(app, rec.id, id).or(span)
                })
            } else {
                None
            };
            let mut revealing = false;
            let mut reclaimed = false;
            let (shown, gutter) = match &doc {
                Some((key, rows, true)) if picked.is_some() => {
                    let rows = in_view(rows.part(0..rows.len()), picked.clone(), top_n, true);
                    if let Some(d) = app.page_doc.borrow_mut().as_mut().filter(|d| d.key == *key) {
                        let len = rows.len();
                        if d.row_table.len() > len {
                            Rc::make_mut(&mut d.row_table).truncate(len);
                            Rc::make_mut(&mut d.links).retain(|l| l.row < len);
                        }
                    }
                    (window(app, Some(*key), &rows, top_n, width + GUTTER.len(), true), true)
                }
                Some((key, rows, true)) => {
                    // New rows come in line by line, up from the seam
                    // (T-1601).
                    let vis = arriving(app, *key, rows.len(), width + GUTTER.len());
                    revealing = vis < rows.len();
                    let budget = hand_window.map_or(transcript_room, |w| w.budget);
                    let (mut shown, at) = if paged {
                        // Full screen the row under the heading is the
                        // pill's, so no word takes it.
                        let tail_row = pill_row && reading;
                        let room = TranscriptRoom { budget, heading_gap: !full, tail_row };
                        transcript_window(app, rec, *key, &upto(rows, vis), room, &mut lines)
                    } else {
                        window_at(
                            app,
                            Some(*key),
                            &upto(rows, vis),
                            budget,
                            width + GUTTER.len(),
                            true,
                        )
                    };
                    reclaimed = has_conversation && !full && at > 0;
                    let at_tail = at + shown.len() == vis;
                    if !revealing && at_tail {
                        if let Some(last) = shown.last_mut() {
                            block_words(app, rec.id, *key, rows.len(), last);
                        }
                    }
                    let y = area.y + transcript_end as u16;
                    let jump = foot_pill(app, rec.id, *key, vis, area.width as usize)
                        .filter(|_| pill_row && reading);
                    pill = pill_row.then_some((y, jump));
                    if pill_row && at_tail {
                        transcript_end += 1;
                    }
                    (shown, true)
                }
                Some((key, rows, false)) => {
                    (window(app, Some(*key), rows, top_n, width, false), false)
                }
                None => (Vec::new(), true),
            };
            let pad = hand_window.map_or_else(
                || if reclaimed { 0 } else { transcript_end - lines.len() - shown.len() },
                |w| w.pad,
            );
            // The conversation's rows are where a ticket key's tip hangs
            // (T-1576): the window, over the pane's rows, under the heading.
            // Not while rows are still coming in: the frame after has them.
            if revealing {
                // No tip hangs from rows still coming in.
            } else if gutter && doc.is_some() {
                let y = area.y + lines.len() as u16;
                let height = (transcript_end - lines.len()) as u16;
                let rect = Rect { x: area.x, y, width: area.width, height };
                app.tip_area.replace(Some(crate::ui::TipArea::of(
                    rect,
                    Some(rec.ticket),
                    page_keys(app),
                )));
            } else if doc.is_some() {
                // A lone reply over the pane (T-1584): `rendered`'s table,
                // the same room.
                doc_tip_area(app, area, lines.len(), top_n, rendered_keys(app));
            }
            lines.resize(lines.len() + pad, Line::default());
            if gutter {
                lines.extend(shown);
            } else {
                lines.extend(margin(shown));
            }
            lines.resize(transcript_end, Line::default());
            // Nothing said and nothing sent (T-2079): where the launch's
            // list stood, what waits in the box and where it is sent from.
            // The open field's own Enter sends, so the second half goes.
            if let Some(words) = app.unsent_start(rec).filter(|_| doc.is_none()) {
                let row =
                    if closed { format!("{words} ∙ {}", launch::OPENS) } else { words.into() };
                let row = truncate(&row, (area.width as usize).saturating_sub(4));
                lines[2] = Line::from(Span::styled(format!("   {row}"), theme.dim1()));
            }
        }
        if let Some(w) = word {
            lines[0] = heading(w, sub);
        }
        full::copy_rows(app, area, &lines, lines.len(), GUTTER.len());
        f.render_widget(Paragraph::new(lines), area);
        if let Some((y, jump)) = pill.take() {
            draw_foot_pills(f, app, area, y, jump);
        }
        let foot_y = area.bottom() - drawn_n as u16;
        let window_rows = zone_h - top_n;
        let fade_pad = window_rows - drawn_n - fade_n;
        if window_rows > 0 {
            let pane = Rect {
                x: area.x,
                y: area.bottom() - window_rows as u16,
                width: pane_width,
                height: window_rows as u16,
            };
            let ground =
                ScreenGround::new(theme, &app.prefs, pane, shot.fg, edge, app.terminal_background);
            ground.fill(f.buffer_mut());

            let mut raw = Vec::with_capacity(window_rows);
            raw.resize(fade_pad, Line::default());
            for r in 0..fade_n {
                let row = &shot.rows[view[layout.above - fade_n + r]];
                raw.push(pane_line(theme, &ground, shot, row, live::fade_keep(r, fade_n)));
            }
            // Separate the figure from the top rule through the name.
            // Each row contributes its own cells once, before the queue
            // replaces the box or the editor moves the rows below it.
            let figure =
                boxed.filter(|(top, ..)| beside.is_some() && view[live_from..].contains(top));
            let mut art = Vec::new();
            let mut art_y = pane.y;
            for &i in &view[live_from..] {
                let head;
                let row = if let Some((top, _, _)) =
                    figure.filter(|(top, _, bottom)| (*top..=*bottom + 2).contains(&i))
                {
                    if i == top {
                        art_y = pane.y + raw.len() as u16;
                    }
                    let part;
                    (head, part) = live::split_row(&shot.rows[i], box_w);
                    art.push(pane_line(theme, &ground, shot, &part, 1.0));
                    &head
                } else {
                    &shot.rows[i]
                };
                if trust_keys == Some(i) {
                    raw.push(ground.control_line(trust_rule(app, box_w, rule_ink)));
                } else if let Some((_, row)) = spinner.as_ref().filter(|(rows, _)| rows.start == i)
                {
                    raw.push(pane_line(theme, &ground, shot, row, 1.0));
                } else if let Some((top, _, bottom)) = boxed.filter(|(top, ..)| closed && i == *top)
                {
                    let start = raw.len();
                    if let Some(queued) = &layout.queued {
                        raw.extend(queued.iter().cloned().map(|line| ground.control_line(line)));
                    } else {
                        raw.push(ground.control_line(closed_rule(app, 0, box_w, rule_ink)));
                    }
                    if figure.is_some() {
                        raw.resize_with(raw.len().max(start + bottom + 1 - top), Line::default);
                    }
                } else if !closed
                    || boxed.is_none_or(|(top, _, bottom)| !(top..=bottom).contains(&i))
                {
                    raw.push(pane_line(theme, &ground, shot, row, 1.0));
                }
            }
            f.render_widget(Paragraph::new(raw), pane);
            if !art.is_empty() {
                let x = pane.x + box_w as u16;
                let rect = Rect::new(x, art_y, pane.right() - x, art.len() as u16);
                *companion = Some((rect, Paragraph::new(art)));
            }
            *surface = Some(ground);
            // The decorative edge includes the seam and the filled margins.
            let right_margin = u16::from(ground::has_tide(theme, &app.prefs));
            app.live_rect.set(Some(Rect::new(
                pane.x - 1,
                pane.y - 1,
                pane.width + 1 + right_margin,
                pane.height + 1,
            )));
            // No cursor in the pane's picture: the terminal's cursor blinks,
            // and a blinking cursor says "type here", which is true only
            // once the ask field is open. The pane's cursor is read for the
            // seam (`Shot::cursor_prompt`), never shown.
        }
        // The ask field's row (T-1143): over the composer's own prompt row,
        // between the pane's rules, so the words are typed where the agent
        // reads them; over a dialog, which has the box's place, the seam
        // itself.
        let prompt =
            prompt_row.and_then(|p| view[live_from..].iter().position(|&i| i == p).map(|r| (p, r)));
        // Closed, the prompt row is drawn as the rule over it.
        let field_y = prompt.map_or(foot_y, |(p, r)| {
            let up = boxed.filter(|_| closed).map_or(0, |(top, ..)| p.saturating_sub(top));
            foot_y + r.saturating_sub(up) as u16
        });
        let right = area.x + box_w as u16;
        let composer = match prompt {
            Some((p, _)) => {
                let words_x = area.x + page.words_col(Some(p)) as u16;
                // The box's bottom rule, as the pane draws it, is the row
                // under the field: the delivery row is set into it.
                let rule = boxed
                    .and_then(|(_, _, bottom)| shot.rows.get(bottom))
                    .and_then(|r| r.text.trim_start().chars().next())
                    .filter(|c| *c == '-' || *c == '─');
                Composer { x: area.x, words_x: words_x.min(right - 1), right, bare: false, rule }
            }
            None => Composer {
                x: area.x,
                words_x: (area.x + page.words_col(None) as u16).min(right - 1),
                right,
                bare: true,
                rule: None,
            },
        };
        return ((field_y - area.y) as usize, Some(composer));
    } else if let Some((hand, rec)) = due_hand {
        // Laid out as the conversation lays its window, under the same
        // pager key, so the pin the reveal makes now holds the hand on
        // this row when the conversation fills in around it. At the top of
        // the window: how much was said before it is the file's to say, and
        // the conversation can always keep a hand on its window's first
        // row, history or none.
        word = Some("PREVIEW");
        lines.push(Line::default());
        lines.push(Line::default());
        let reserve = if working { 2 } else { 1 };
        let control_row = (area.height as usize).saturating_sub(reserve);
        let budget = control_row.saturating_sub(lines.len());
        let width = (area.width as usize).saturating_sub(3);
        app.answers.room.set(budget);
        let key = conversation_key(rec.id);
        let rows = due_hand_rows(app, rec.ticket, &hand, rec, width, key);
        let heading_gap = budget > 0 && !full;
        let viewport = HandViewport {
            total: rows.len(),
            height: area.height as usize,
            bottom_aligned: false,
            heading_gap,
        };
        let run = 0..rows.len();
        let hand_window =
            reveal_hand(app, rec.ticket, key, budget, false, Some(viewport), |_| Some(run));
        let budget = hand_window.map_or(budget, |w| w.budget);
        lines.resize(lines.len() + hand_window.map_or(0, |w| w.pad), Line::default());
        let room = TranscriptRoom { budget, heading_gap, tail_row: false };
        let (shown, _) = transcript_window(app, rec, key, &rows, room, &mut lines);
        doc_tip_area(app, area, lines.len(), budget, page_keys(app));
        lines.extend(shown);
        if working {
            lines.push(Line::default());
            let compacting = glyphs::is_compacting(rec);
            let slot = crate::text::hash64((session, "working"));
            lines.push(working_row(app, peek, compacting, area.width as usize, slot));
        }
    } else if history_pending || record.is_some_and(|r| app.live_pending(r)) {
        // The pane's first capture is on its way (T-1156): the zone holds
        // under its heading rather than draw the conversation where the
        // pane will move it a frame later.
        word = Some("PREVIEW");
        lines.push(Line::default());
        // Unless a wake has just given way to it (T-1611): the conversation
        // the list stood over stays, muted, rather than an empty zone for
        // the capture's moment. The foot keeps a blank row, as a parked
        // conversation's does.
        if let Some(rec) = record.filter(|r| app.just_woke(r.ticket)) {
            let room = (area.height as usize).saturating_sub(lines.len() + 2);
            push_muted_conversation(app, rec, area, room, &mut lines);
        }
    } else if reply.is_some() || thinking_only || held {
        word = Some("PREVIEW");
        lines.push(Line::default());
        lines.push(Line::default());
        // The shin is the rail's now (T-1143), so the words take the zone's
        // width, from its left column.
        if let Some(text) = reply.or(Some("")) {
            // Hold the working indicator below the row shared by the
            // transcript tail and the jump button.
            let reserve = if working { 2 } else { 1 };
            let control_row = (area.height as usize).saturating_sub(reserve);
            let budget = control_row.saturating_sub(lines.len());
            let mut filled_control_row = false;
            // Rich text, not the source: an agent reply is markdown, and the
            // ticket page is the surface with room to read it as such
            // (rich.rs — value, weight, paint and space only).
            let width = (area.width as usize).saturating_sub(3);
            // The whole conversation where the page holds one (T-1143), at
            // its foot; else the reply alone, keyed to the reply as well
            // as the session: a page into this reply must not open the
            // next one halfway down.
            let mut reply_keys: Rc<Vec<crate::rich::MarkedLink>> = Rc::default();
            app.answers.room.set(budget);
            let (key, rows, tail) = match record.and_then(|rec| conversation(app, rec, width)) {
                // The conversation brings its gutter (`tail` marks it).
                Some((key, rows)) => (Some(key), rows, true),
                None => {
                    let key = session.map(|s| doc_key(s, Some(text)));
                    let rows = match key {
                        Some(key) => rendered(app, key, width, || text, Newline::Space),
                        None => {
                            let rows = crate::rich::render_all(text, width, theme, Newline::Space);
                            // Its ticket marks' table, taken with its rows
                            // (T-1584): no cache slot holds it.
                            reply_keys = Rc::new(crate::rich::take_marked());
                            Rc::new(rows)
                        }
                    };
                    (key, Rc::new(Rows::from(rows)), false)
                }
            };
            if let (true, Some(key), Some(rec)) = (tail, key, record) {
                let viewport = HandViewport {
                    total: rows.len(),
                    height: area.height as usize,
                    bottom_aligned: false,
                    heading_gap: budget > 0 && !full,
                };
                let hand_window =
                    reveal_hand(app, rec.ticket, key, budget, false, Some(viewport), |id| {
                        hand_run(app, rec.id, id)
                    });
                let heading_gap = budget > 0 && !full;
                let tail_row = budget > 0 && !on_hand && rows.len() > budget;
                let budget = hand_window.map_or(budget, |w| w.budget);
                // Over a hand held where it stood alone (T-1837).
                lines.resize(lines.len() + hand_window.map_or(0, |w| w.pad), Line::default());
                // New rows come in line by line under the ones above
                // (T-1601).
                let vis = arriving(app, key, rows.len(), width + GUTTER.len());
                let revealing = vis < rows.len();
                let room = TranscriptRoom { budget, heading_gap, tail_row };
                let (mut shown, at) =
                    transcript_window(app, rec, key, &upto(&rows, vis), room, &mut lines);
                let first_y = area.y + lines.len() as u16;
                if !revealing && at + shown.len() == rows.len() {
                    if let Some(last) = shown.last_mut() {
                        block_words(app, rec.id, key, rows.len(), last);
                    }
                }
                let drawn = !shown.is_empty();
                if drawn && !revealing {
                    let height = shown.len() as u16;
                    let rect = Rect { x: area.x, y: first_y, width: area.width, height };
                    app.tip_area.replace(Some(crate::ui::TipArea::of(
                        rect,
                        Some(rec.ticket),
                        page_keys(app),
                    )));
                }
                lines.extend(shown);
                filled_control_row = tail_row && lines.len() > control_row;
                if drawn {
                    let y = area.y + control_row as u16;
                    // Kept while an ask is selected, so the count is ready
                    // when the reader returns; only the agent's row offers it.
                    let jump =
                        foot_pill(app, rec.id, key, vis, area.width as usize).filter(|_| !on_hand);
                    pill = Some((y, jump));
                }
                // Anchor the draft below the shared row.
                if !working && editor_rows > 0 && drawn && vis > budget {
                    lines.resize(area.height as usize, Line::default());
                }
            } else {
                let shown = window(app, key, &rows, budget, width, false);
                let keys = match key {
                    Some(_) => rendered_keys(app),
                    None => Rc::clone(&reply_keys),
                };
                doc_tip_area(app, area, lines.len(), budget, keys);
                lines.extend(margin(shown));
            }
            full::copy_rows(app, area, &lines, area.height as usize, GUTTER.len());
            copied = true;
            if working && !filled_control_row {
                lines.push(Line::default());
            }
        }
        if working {
            let compacting = record.is_some_and(glyphs::is_compacting);
            let width = area.width as usize;
            let slot = crate::text::hash64((session, "working"));
            lines.push(working_row(app, peek, compacting, width, slot));
        }
    } else if let Some(rec) = record.filter(|r| !standalone_hands(app, r).hands.is_empty()) {
        // A conversation with no transcript to read whose agent raised
        // hands for the person (phase 1): they are its rows.
        word = Some("PREVIEW");
        lines.push(Line::default());
        lines.push(Line::default());
        let width = (area.width as usize).saturating_sub(3);
        let room = (area.height as usize).saturating_sub(lines.len());
        let key = hands_key(rec.id);
        if full {
            // Paged as a conversation is, the last row the pills' (T-2029).
            let foot_row = (area.height as usize).saturating_sub(1);
            let budget = foot_row.saturating_sub(lines.len());
            app.answers.room.set(budget);
            let layout = hand_blocks_picked(app, rec, width, usize::MAX, key);
            let rows = bind_layout(app, key, layout);
            let viewport = HandViewport {
                total: rows.len(),
                height: area.height as usize,
                bottom_aligned: false,
                heading_gap: false,
            };
            let hand_window =
                reveal_hand(app, rec.ticket, key, budget, false, Some(viewport), |id| {
                    hand_run(app, rec.id, id)
                });
            let tail_row = budget > 0 && !on_hand && rows.len() > budget;
            let budget = hand_window.map_or(budget, |w| w.budget);
            lines.resize(lines.len() + hand_window.map_or(0, |w| w.pad), Line::default());
            let room = TranscriptRoom { budget, heading_gap: false, tail_row };
            let (shown, _) = transcript_window(app, rec, key, &rows, room, &mut lines);
            doc_tip_area(app, area, lines.len(), shown.len(), page_keys(app));
            lines.extend(shown);
            pill = Some((area.y + foot_row as u16, None));
        } else {
            app.answers.room.set(room);
            let layout = hand_blocks_picked(app, rec, width, room, 0);
            let shown = bind_hand_view(app, key, layout, room, false);
            doc_tip_area(app, area, lines.len(), room, page_keys(app));
            lines.extend(shown);
        }
    } else if let Some(rec) = record {
        // A session with nothing to read (T-308): the young one whose first
        // words have not landed, the corpse that never spoke, the shell whose
        // pane has not been captured yet. The zone stood blank for all of
        // them — the same blank the empty seat had, one press later.
        word = Some("PREVIEW");
        lines.push(Line::default());
        lines.extend(quiet_session(app, rec, peek, area, shin_on_rail));
    } else if let Some((hand, ticket)) = alone.zip(app.ticket_page()) {
        word = Some("PREVIEW");
        lines.push(Line::default());
        let width = (area.width as usize).saturating_sub(3);
        let key = crate::text::hash64((ticket, "hand", &hand.id));
        let budget = (area.height as usize).saturating_sub(lines.len());
        app.answers.room.set(budget);
        let rows = alone_rows(app, ticket, hand, None, width, key);
        reveal_hand(app, ticket, key, budget, false, None, |_| Some(0..rows.len()));
        let shown = window(app, Some(key), &rows, budget, width + GUTTER.len(), false);
        doc_tip_area(app, area, lines.len(), budget, page_keys(app));
        lines.extend(shown);
    } else if let Some(ticket) = seat.and_then(|id| app.board.ticket(id)) {
        let new_crown =
            matches!(app.rail_row(), Some(RailRow::NewAgent) | None) && app.start_here(ticket.id);
        word = Some(if new_crown { "START HERE" } else { "PREVIEW" });
        lines.push(Line::default());
        // Hands no conversation here holds (phase 1) above the empty seat:
        // the page shows what its lower key acts on.
        let mut examples = Vec::new();
        let seat_rows = match app.rail_row() {
            Some(RailRow::HelperOffer(h)) => helper_seat(app, ticket, h, area),
            _ if new_crown => {
                let (rows, spots) = start_here(app, ticket.id, area);
                examples = spots;
                rows
            }
            _ => empty_seat(app, ticket, area),
        };
        let room = (area.height as usize).saturating_sub(lines.len() + seat_rows.len() + 2);
        let held = unheld_blocks(app, ticket.id, (area.width as usize).saturating_sub(3), room);
        if !held.is_empty() {
            lines.push(Line::default());
            doc_tip_area(app, area, lines.len(), held.len(), page_keys(app));
            lines.extend(held);
            lines.push(Line::default());
        }
        if new_crown {
            example_spots(app, area, lines.len(), &examples);
        }
        lines.extend(seat_rows);
        foot = Some(ticket.id);
    }
    // The box at the zone's foot (T-1156), on the rows the agent's own box
    // will take. Closed, it is its top rule alone, as the live window's
    // closed box is (T-1176: the title under it read as an open field),
    // over the two rows the open box takes, where an agent's status line
    // stands: the press that opens it moves nothing, and the field is
    // typed on its middle row. Only where the words above leave it room;
    // else the field hangs under them, as it did.
    let h = area.height as usize;
    if let Some(ticket) = foot.and_then(|id| app.board.ticket(id)) {
        let rows = foot_rows(app, ticket.id, area, ask_boxed);
        if lines.len() + rows.len() <= h && area.width >= 12 {
            if let Some(w) = word {
                lines[0] = heading(w, sub);
            }
            f.render_widget(Paragraph::new(lines), area);
            let foot =
                Rect { y: area.bottom() - rows.len() as u16, height: rows.len() as u16, ..area };
            f.render_widget(Paragraph::new(rows), foot);
            let right = area.x + area.width;
            let words_x = (area.x + FOOT_WORDS - 1).min(right - 1);
            let composer = Composer { x: area.x, words_x, right, bare: false, rule: Some('-') };
            return (h - 2, Some(composer));
        }
    }
    // A seat or a launch too short for its box (T-1156): the zone was
    // given the field's rows as well (`hybrid`), so the words give the
    // field's two back, as a zone that is not hybrid never had them.
    if foot.is_some() && lines.len() + 2 > h {
        lines.truncate(h.saturating_sub(2).max(1));
    }
    // How many rows the zone wrote, for the ask field to hang under (T-476)
    // — never more than the zone has, which is what pins the field at the
    // foot when the content overflows.
    let used = lines.len().min(area.height as usize);
    lines.truncate(used);
    if !copied {
        full::copy_rows(app, area, &lines, area.height as usize, gutter);
    }
    if let Some(w) = word {
        lines[0] = heading(w, sub);
    }
    f.render_widget(Paragraph::new(lines), area);
    if let Some((y, jump)) = pill {
        draw_foot_pills(f, app, area, y, jump);
    }
    (used, None)
}

/// The pane's composer, where the ask field is typed (T-1143): the row's
/// first column and its words' column, past the pane's own mark, and one
/// past the pane's last column. Over a dialog, which has no composer, the
/// rows over the box with a mark of the page's own (`bare`).
#[derive(Clone, Copy, Debug)]
pub(super) struct Composer {
    pub x: u16,
    pub words_x: u16,
    pub right: u16,
    pub bare: bool,
    /// The glyph of the box's bottom rule under the field, which the
    /// delivery row is set into (T-1156): the pane's `─`, the page's `-`;
    /// none over a dialog.
    pub rule: Option<char>,
}

/// The cells the typed words have on a composer whose words start `words`
/// columns into it and which ends at `right`: one before them, as the pane
/// has after its mark, and one past them for the cursor to rest on.
fn composer_budget(words: usize, right: usize) -> usize {
    right.saturating_sub(words + 2)
}

/// The ask field on the pane's composer (T-1143), its words wrapped in
/// `room` (T-1191, T-2020). The typed words use a matched colour pair and start one cell
/// past the pane's words' column. A dim placeholder fills an empty field,
/// with spaces covering the rest of the pane's own placeholder through
/// the edge. The rows start at the words' column, after the pane's own
/// mark, or at the mark's where the page draws one (`bare`). Returns the
/// rows, the cursor's column offset from their first column and its row.
fn composer_row(
    theme: &crate::theme::Theme,
    c: Composer,
    buffer: &crate::text::EditBuffer,
    placeholder: &str,
    room: super::card::AskRoom,
    draft_style: impl Fn(u16) -> Style,
) -> (Vec<Line<'static>>, u16, u16) {
    // A shell line (T-1211): its `!` over the mark, red, the words after it,
    // as the agent's own box draws its shell mode.
    let bang = buffer.past_bang();
    let view = bang.as_ref().map_or(buffer, |(rest, _)| rest);
    let placeholder = if bang.is_some() { super::card::SHELL_PLACEHOLDER } else { placeholder };
    let marked = c.bare || bang.is_some();
    let lead = if marked { (c.words_x - c.x) as usize } else { 0 } + 1;
    let width = (c.right - c.words_x) as usize + lead - 1;
    let budget = composer_budget(c.words_x as usize, c.right as usize);
    // Every row at the first one's column.
    let (shown, cx, cy) = crate::text::edit_rows(view, budget, room.wrap, room.rows);
    let rows = shown
        .into_iter()
        .enumerate()
        .map(|(i, shown)| {
            let mut spans = Vec::new();
            if bang.is_some() && i == 0 {
                spans.push(Span::styled("!", super::card::shell_ink(theme)));
                spans.push(Span::raw(" ".repeat(lead - 1)));
            } else if marked && i == 0 {
                spans.push(Span::styled(format!("{:<lead$}", "❯"), theme.dim2()));
            } else {
                spans.push(Span::raw(" ".repeat(lead)));
            }
            let words = if view.as_str().is_empty() {
                Span::styled(truncate(placeholder, budget), theme.dim3())
            } else {
                Span::styled(shown, draft_style(i as u16))
            };
            let used = lead + words.width();
            spans.push(words);
            spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
            // Clear the captured placeholder's modifiers so its dim and
            // reverse video stay out of the draft (T-1491).
            Line::from(spans).style(Style::default().remove_modifier(Modifier::all()))
        })
        .collect();
    // A cursor before the `!` stands on it.
    let x = if bang.is_some_and(|(_, at_bang)| at_bang) { 0 } else { (lead as u16) + cx };
    (rows, x, cy as u16)
}

/// The delivery row under the composer row (T-1143): the card's mode row
/// (`now`, `queued`, `accept plan`, `queued ∙ plan mode`, the tier) and the
/// key that cycles it, its words level with the typed ones. On a box it is
/// the box's bottom rule with the words set into it (T-1156, the author:
/// "the line below should be solid line, not background. the text
/// explaining should be integrated to that line"): the rule's glyph in the
/// reading ink around them. Over a dialog, which has no rule, the card's
/// inks on the selected ground across the pane's width.
fn delivery_row(
    theme: &crate::theme::Theme,
    c: Composer,
    word: &str,
    tier_word: Option<&str>,
    cycles: bool,
    interrupts: Option<bool>,
    shell: bool,
) -> Line<'static> {
    let width = (c.right - c.x) as usize;
    let lead = (c.words_x - c.x) as usize + 1;
    let (word_ink, key_ink) = match c.rule {
        Some(_) => (theme.dim1(), theme.dim2()),
        None => (Style::default().fg(theme.sel.dim1), Style::default().fg(theme.sel.dim2)),
    };
    // `Some(lit)` over a running turn (T-1188): the words say what Enter
    // does, and in the lit phase the row takes the armed delete's red.
    let lit = interrupts == Some(true);
    let said = super::card::ask_said(word, shell, interrupts.is_some(), None);
    let said_ink = if lit { super::card::interrupt_ink(theme) } else { word_ink };
    let mut words = vec![Span::styled(said, said_ink)];
    if let Some(t) = tier_word {
        words.push(Span::styled(format!(" ∙ {t}"), word_ink));
    }
    if cycles {
        words.push(Span::styled("  shift+tab".to_string(), key_ink));
    }
    let said: usize = words.iter().map(|s| s.width()).sum();
    let Some(rule) = c.rule else {
        let mut spans = vec![Span::raw(" ".repeat(lead))];
        spans.extend(words);
        spans.push(Span::raw(" ".repeat(width.saturating_sub(lead + said))));
        return Line::from(spans).style(if lit {
            theme.delete_row()
        } else {
            theme.selected_row()
        });
    };
    // The rule to the words' column less one, a space, the words, a space,
    // the rule to the edge.
    let glyph = rule.to_string();
    let before = lead.saturating_sub(1);
    let after = width.saturating_sub(before + said + 2);
    let mut spans = vec![Span::styled(glyph.repeat(before), theme.dim2()), Span::raw(" ")];
    spans.extend(words);
    spans.push(Span::raw(" "));
    spans.push(Span::styled(glyph.repeat(after), theme.dim2()));
    if lit {
        return Line::from(spans).style(theme.delete_row());
    }
    Line::from(spans)
}

/// The reading rows' gutter: the pane's marks' two columns.
pub(super) const GUTTER: &str = "  ";

/// A row of a person's words as Claude Code draws them (the author, 2026-11-06:
/// "use same theme like claude code does (the background color + >)"): the
/// prompt mark in the gutter on the message's `first` row, the raised surface
/// out to `total` cells (T-1152).
pub(super) fn persons_row(
    theme: &crate::theme::Theme,
    line: Line<'static>,
    first: bool,
    total: usize,
) -> Line<'static> {
    let mark = if theme.glyph_tier() == glyphs::Tier::Ascii { "> " } else { "❯ " };
    let raised = theme.selected_bg.map_or(Style::default(), |bg| Style::default().bg(bg));
    let mut spans = vec![Span::styled(if first { mark } else { GUTTER }, theme.dim2())];
    spans.extend(line.spans);
    let used = super::spans_width(&spans);
    spans.push(Span::raw(" ".repeat(total.saturating_sub(used))));
    // `line`'s own style says how its row meets the one above.
    Line { style: line.style.patch(raised), spans, ..line }
}

/// How many of the conversation's last rows the fade is checked against:
/// more than a pane's screen of one reply.
const SAID_ROWS: usize = 120;

/// The zone's reading rows two columns in (T-1143: the author asked for
/// flush with the pane, then one column, then one more).
fn margin(rows: Vec<Line<'static>>) -> impl Iterator<Item = Line<'static>> {
    rows.into_iter().map(guttered)
}

/// `line`'s spans behind the two-column gutter the pane's own marks stand
/// in, so the words line up with the pane's.
fn guttered(line: Line<'static>) -> Line<'static> {
    let mut spans = vec![Span::raw(GUTTER)];
    spans.extend(line.spans);
    Line { spans, ..line }
}

/// The working indicator: what the agent is DOING, not just that it is —
/// the newest tool call's own title after the state word, so the vocabulary
/// stays the rail's (07 §11.3). `thinking` REPLACES the state word: "working
/// ∙ thinking" says one thing twice. It closes a reply that is still being
/// written, and it IS the headline for a turn that has not said anything
/// yet (T-308).
/// `slot` names the row for its words' crossover (T-1601): a step that
/// changes comes in over the one before it, in place.
fn working_row(
    app: &App,
    peek: Option<&crate::peek::Peek>,
    compacting: bool,
    width: usize,
    slot: u64,
) -> Line<'static> {
    let theme = &app.theme;
    let working_word = glyphs::state_word(&SessionState::Running);
    // A compaction in flight (T-894) takes the row whole, the card's words:
    // the peek's last step is history until it ends.
    let row = match peek.and_then(|p| p.activity.as_ref()) {
        _ if compacting => glyphs::COMPACTING_WORDS.to_string(),
        Some(crate::peek::Doing::Tool(t)) => format!("{working_word} ∙ {t}"),
        Some(crate::peek::Doing::Thinking) => "thinking".to_string(),
        None => working_word.to_string(),
    };
    let row = truncate(&row, width.saturating_sub(6));
    let mark = if glyphs::pulse_lit(app.spin_frame()) { theme.dim2() } else { theme.dim3() };
    let mut spans =
        vec![Span::styled(format!("   {} ", glyphs::pulse(app.theme.glyph_tier())), mark)];
    let now = (app.now)();
    match app.page_arrive.borrow_mut().wipe(slot, &row, now, app.page_motion()) {
        Some((old, ms)) => {
            spans.extend(crate::arrive::wipe_spans(theme, &old, &row, ms, theme.rest.dim2));
            crate::frame_clock::after_ms(crate::arrive::WIPE_STEP_MS);
        }
        None => spans.push(Span::styled(row, theme.dim2())),
    }
    Line::from(spans)
}

/// How a crashed agent went (T-1975), under its words or its quiet zone:
/// the status or signal, how many went with it, and its pane's last rows, in
/// at most half of `zone`. Empty where the board kept none of it.
fn exit_block(
    app: &App,
    rec: &mesimon_core::board::SessionRecord,
    spoke: bool,
    zone: Rect,
) -> Vec<Line<'static>> {
    let theme = &app.theme;
    let Some(end) = rec.exit.as_ref().filter(|_| rec.resume_failure().is_none()) else {
        return Vec::new();
    };
    let mut how = end.facts();
    // A box's rules are nothing once their hazard cells go.
    let rows: Vec<String> = (end.rows.iter())
        .map(|r| mesimon_core::text::scrub_cells(r, false).trim_end().to_string())
        .filter(|r| !r.trim().is_empty())
        .collect();
    if how.is_empty() && rows.is_empty() {
        return Vec::new();
    }
    let mut lines = Vec::new();
    if spoke {
        // Nothing above says it: the quiet zone's headline does.
        lines.push(Line::default());
        how.insert(0, "crashed".into());
    }
    let row = |indent: &'static str, text: &str, style| {
        let room = usize::from(zone.width).saturating_sub(indent.len() + 1);
        Line::from(vec![Span::raw(indent), Span::styled(truncate(text, room), style)])
    };
    if !how.is_empty() {
        lines.push(row("   ", &how.join(" ∙ "), theme.dim1()));
    }
    let most = usize::from(zone.height / 2);
    let room = most.saturating_sub(lines.len() + 1);
    if room > 0 && !rows.is_empty() {
        lines.push(row("   ", "last on its screen", theme.dim2()));
        let last = &rows[rows.len().saturating_sub(room)..];
        lines.extend(last.iter().map(|r| row("     ", r, theme.dim2())));
    }
    lines.truncate(most);
    lines
}

/// A selected session with nothing to read (T-308). The zone drew NOTHING
/// for every one of these — a claude still coming up, one waiting for the
/// first prompt, a turn in flight before its first words land, a corpse that
/// never spoke, a shell whose pane has not been captured yet — which is the
/// same blank the empty seat had, one press later.
///
/// It is a REPORT where `empty_seat` is an invitation, and that is why it
/// carries no press row: the offer's row has no hint of its own, so the mark
/// has to say what Enter does, while a session row is already spelled twice
/// (its own `enter resumes` badge, and the footer). What this owes the reader
/// instead is WHY there is nothing, which nothing else on the page says.
fn quiet_session(
    app: &App,
    rec: &mesimon_core::board::SessionRecord,
    peek: Option<&crate::peek::Peek>,
    area: Rect,
    shin_on_rail: bool,
) -> Vec<Line<'static>> {
    let theme = &app.theme;
    let w = area.width as usize;
    let (headline, clauses) = quiet_words(rec);
    let mut text: Vec<Line<'static>> = Vec::new();
    let compacting = glyphs::is_compacting(rec);
    if *glyphs::display_state(rec) == SessionState::Running || compacting {
        // The pulse is the headline here: a turn in flight has a live thing
        // to say about itself, and `quiet_words` leaves the row to it. So
        // does a compaction (T-894), whatever state it began in.
        text.push(working_row(app, peek, compacting, w, crate::text::hash64((rec.id, "working"))));
    } else if !headline.is_empty() {
        // A needs-you session's headline is its own question, in the
        // attention register the rail row beside it is already wearing: the
        // one place in this zone a saturated colour is earned, and the law
        // that reserves it is about what the colour MEANS, not how many
        // cells spend it. The rail cuts that question to its 26; here it has
        // the zone's width and wraps — the card-versus-page split again, the
        // index truncates and the reading surface reads.
        let attn = matches!(rec.state, SessionState::RequiresAction { .. });
        let style = if attn { theme.attn_text() } else { theme.dim1() };
        for row in crate::peek::wrap(&headline, w.saturating_sub(4), 3) {
            text.push(Line::from(vec![Span::raw("   "), Span::styled(row, style)]));
        }
    }
    for c in clauses {
        for row in crate::peek::wrap(&c, w.saturating_sub(4), 2) {
            text.push(Line::from(vec![Span::raw("   "), Span::styled(row, theme.dim2())]));
        }
    }
    let block_w = text.iter().map(|l| super::spans_width(&l.spans)).max().unwrap_or(0).min(w);
    // The shin acts out every state an agent can be in (T-451). T-308 cut a
    // static mark from over a turn in flight the hour it was built, because
    // a still picture beside a row saying something was happening read as
    // "nothing here"; a creature that is visibly working says the same thing
    // the row does. A shell has no agent to be.
    // The rail's shin, where it stands (T-1143), is that creature: the zone
    // draws no second one.
    let mut lines = if rec.kind.is_agent() && !shin_on_rail {
        let anim = agent_anim(rec, peek, mesimon_core::clock::now_ms());
        wordmark_rows(app, area, block_w, text.len(), anim)
    } else {
        vec![Line::default()]
    };
    lines.extend(text);
    lines
}

/// How long a turn stays done before the shin dozes off over it (T-1467).
pub(crate) const DOZE_AFTER_MS: u64 = 20 * 60 * 1000;

/// What the shin acts out for an agent session: its state, told apart where
/// the record or the peek says more (T-1467). A wait on the person comes
/// first; then a compaction, words that never went, checks running at the
/// turn's end, and a `!` command the person runs; a working agent by its
/// step's kind (thinking where no tool is in flight); a long done dozes.
fn agent_anim(
    rec: &mesimon_core::board::SessionRecord,
    peek: Option<&crate::peek::Peek>,
    now: u64,
) -> Anim {
    let state = glyphs::display_state(rec);
    if matches!(rec.state, SessionState::RequiresAction { .. }) {
        return Anim::of(&rec.state, false);
    }
    // A compaction (T-894) takes the place of the seat's ordinary animation.
    if glyphs::is_compacting(rec) {
        return Anim::Compacting;
    }
    if rec.unsent_words().is_some() {
        return Anim::Unsent;
    }
    if rec.hook_wait.is_some() && rec.state.has_pane() {
        return Anim::Checks;
    }
    let paned = rec.state.has_pane();
    if paned && rec.foreground.is_some() && rec.state != SessionState::Running {
        return Anim::Command;
    }
    let activity = peek.and_then(|p| p.activity.as_ref());
    let thinking = matches!(activity, Some(crate::peek::Doing::Thinking));
    match Anim::of(state, thinking) {
        Anim::Working => Anim::of_step(peek.and_then(|p| p.step)),
        Anim::Done
            if rec.state_changed_at.is_some_and(|at| now.saturating_sub(at) >= DOZE_AFTER_MS) =>
        {
            Anim::Dozing
        }
        anim => anim,
    }
}

/// Why there is nothing to read, and what the session is doing instead. Pure
/// over the record, so the words can be read in a test without a frame. The
/// state word is the rail's own (`glyphs::state_word`) wherever nothing
/// better is true — this zone may not invent a second vocabulary for states
/// the card and the rail already name.
pub(super) fn quiet_words(rec: &mesimon_core::board::SessionRecord) -> (String, Vec<String>) {
    let word = glyphs::record_word(rec).to_string();
    // A shell keeps no transcript at all, so "nothing to read" is never news
    // about a shell — what it means is that the pane has not been captured
    // yet, which lasts one poll (`App::poll_shell_tail`, a 1 s clock).
    if rec.kind == SessionKind::Bash {
        return if rec.state.has_pane() {
            (
                "reading its pane".into(),
                vec!["a shell keeps no transcript ∙ the pane is the whole record".into()],
            )
        } else {
            (word, vec!["its pane is gone, and the pane was the record".into()])
        };
    }
    match glyphs::display_state(rec) {
        // The turn is in flight; `quiet_session` gives the row to the pulse.
        SessionState::Running => (
            String::new(),
            vec!["nothing said yet ∙ the first words land when the turn does".into()],
        ),
        // The question, whole. It is the reason the session is stopped and
        // the only thing worth the zone.
        // The folder trust dialog (T-844) comes before the session and the
        // board can press its Yes: the clause says so, and the key beside
        // the rail says how.
        SessionState::RequiresAction { reason: Reason::Trust } => {
            let what = if rec.on_repository_trust() { "repository" } else { "folder" };
            (
                rec.detail.clone().unwrap_or_else(|| word.to_lowercase()),
                vec![format!(
                    "it cannot start until the {what} is trusted ∙ accept it here or in its pane"
                )],
            )
        }
        SessionState::RequiresAction { .. } => (
            // The rail's own fallback for a question nothing recorded, not a
            // Debug-printed enum: one vocabulary, and this is not its home.
            rec.detail.clone().unwrap_or_else(|| word.to_lowercase()),
            vec!["it cannot go on until you answer ∙ its pane is where you do".into()],
        ),
        // Before the first turn: mesimon typed the ticket title into the box
        // on the way up and whether the Enter is ours or yours is the one
        // thing worth saying about it (`spawn_session`, `pending_submit`).
        SessionState::Spawning => ("starting up".into(), vec![box_clause(rec)]),
        // `Idle{Unknown}` is a session that has never been prompted — the
        // one Idle `SessionState::has_prompted` refuses, which is the same
        // predicate the `description unread` clause reads. An `EndTurn` with
        // no readable words is a finished turn, not a fresh box, and falls
        // through to the state word below.
        SessionState::Idle { stop_reason: StopReason::Unknown } => (
            if rec.pending_submit { "starting up".into() } else { "waiting for you".into() },
            vec![box_clause(rec)],
        ),
        // A conversation that was never written down: waking one resumes
        // nothing, so `resume_session` mints a fresh one under a new uuid —
        // which the reader should know BEFORE pressing, not after.
        SessionState::Sleeping if rec.kind == SessionKind::Codex => {
            (word, vec!["wake resumes this Codex conversation".into()])
        }
        // agy resumes by its conversation id, which a hook may name before
        // the transcript's path (T-1237).
        SessionState::Sleeping
            if if rec.kind == SessionKind::Agy {
                rec.agy_conversation_id.is_none()
            } else {
                rec.transcript_path.is_none()
            } =>
        {
            (word, vec!["no conversation to resume ∙ waking it starts a fresh one".into()])
        }
        SessionState::Unknown { .. } => {
            (word, vec!["mesimon lost track of its state ∙ the next thing it does will say".into()])
        }
        _ => {
            let why = if rec.kind == SessionKind::Codex {
                "no reply preview available"
            } else if rec.transcript_path.is_none() {
                "it left no transcript"
            } else {
                "nothing to read in its transcript"
            };
            // How it went is more than what it left (T-1975, `exit_block`).
            let went = rec.exit.as_ref().is_some_and(|e| !e.facts().is_empty());
            let mut clauses = Vec::from_iter((!went).then(|| why.to_string()));
            if let Some(d) = rec.detail.clone() {
                clauses.push(d);
            }
            (word, clauses)
        }
    }
}

/// What is in a not-yet-prompted claude's input box, and whose Enter it is
/// waiting on. `pending_submit` is mesimon's own owed keypress (T-224's
/// retry clock); without it the first turn is the user's to start, which is
/// README promise 3 seen from the inside.
fn box_clause(rec: &mesimon_core::board::SessionRecord) -> String {
    if rec.pending_submit {
        "the ticket title is in its box ∙ mesimon presses enter when it is ready".into()
    } else if rec.title_opened {
        "nothing sent yet".into()
    } else {
        "the ticket title is in its box, unsent".into()
    }
}

/// What the `+ agent session` row would do, previewed (T-308): since
/// T-1156 in words alone — the creature is the rail's egg — `no agent yet`,
/// then each press beside what becomes of the box's words, in the keymap's
/// own keys, then what the session about to exist will BE. Every fact is
/// one the page already holds; nothing is asked of the daemon to draw it.
fn empty_seat(app: &App, ticket: &mesimon_core::board::Ticket, area: Rect) -> Vec<Line<'static>> {
    let theme = &app.theme;
    let w = area.width as usize;
    if let Some(host) = app.remote_host(ticket.id) {
        return vec![
            Line::default(),
            Line::from(Span::styled(format!("   {host}"), theme.dim1())),
            Line::default(),
            Line::from(Span::styled("   Open it there or via Remote Control.", theme.dim2())),
        ];
    }
    let mut lines = vec![
        Line::default(),
        Line::from(Span::styled("   no agent yet", theme.dim1())),
        Line::default(),
    ];
    lines.extend(press_rows(app, w, START_PRESSES));
    lines.push(Line::default());
    lines.extend(seat_lines(app, ticket, w));
    lines
}

/// What each press does with the words of a ticket no agent has run.
const START_PRESSES: [(keymap::Verb, &str); 2] = [
    (keymap::Verb::Act, "the title waits in its box, unsent"),
    (keymap::Verb::Prompt, "your words go as its first prompt"),
];

fn seat_lines(app: &App, ticket: &mesimon_core::board::Ticket, w: usize) -> Vec<Line<'static>> {
    let line = |row: String| {
        let words = Span::styled(truncate(&row, w.saturating_sub(4)), app.theme.dim2());
        Line::from(vec![Span::raw("   "), words])
    };
    seat_rows(app, ticket).into_iter().map(line).collect()
}

/// `START HERE`'s lines, and the rows of each example among them.
type StartHere = (Vec<Line<'static>>, Vec<std::ops::Range<usize>>);

/// A new crown's page before its first words (T-2079): what the agent does
/// for the board, and what might be written to it. The one in the box is
/// marked, whether the arrows or a click put it there. Each example's rows
/// come beside the lines; the blank over each goes where the zone, less its
/// heading and the closed box under a blank, is too short for them.
fn start_here(app: &App, ticket: ulid::Ulid, area: Rect) -> StartHere {
    let airy = start_here_rows(app, ticket, area, true, true);
    if airy.0.len() + 5 <= area.height as usize {
        return airy;
    }
    let tight = start_here_rows(app, ticket, area, false, true);
    if tight.0.len() < area.height as usize {
        return tight;
    }
    start_here_rows(app, ticket, area, false, false)
}

/// `presses`: what each start does, left to the footer on a page too short
/// for them and the examples both.
fn start_here_rows(
    app: &App,
    ticket: ulid::Ulid,
    area: Rect,
    airy: bool,
    presses: bool,
) -> StartHere {
    let theme = &app.theme;
    let w = (area.width as usize).saturating_sub(5);
    let mut lines = vec![Line::default()];
    let mut say = |words: &str, ink: Style| {
        for row in crate::peek::wrap(words, w, 3) {
            lines.push(Line::from(Span::styled(format!("   {row}"), ink)));
        }
    };
    say("This agent runs the board for you. Tell it what you want.", theme.base());
    let changes = if app.board.crown_proposes { " proposes changes to the board," } else { "" };
    say(
        &format!("It files tickets, starts agents,{changes} and asks you to decide."),
        theme.dim2(),
    );
    if presses {
        // The board's own first words go only to a crown nobody has written on.
        let hello = if app.greets_on_start(ticket) {
            "it says hello and asks what you want"
        } else {
            START_PRESSES[0].1
        };
        lines.push(Line::default());
        lines.extend(press_rows(
            app,
            area.width as usize,
            [(keymap::Verb::Act, hello), (keymap::Verb::Prompt, "your own first words instead")],
        ));
    }
    lines.push(Line::default());
    lines.push(Line::from(Span::styled("   For example:", theme.dim2())));
    let typed = match &app.mode {
        Mode::Input { purpose: InputPurpose::Prompt { .. }, buffer } => Some(buffer.as_str()),
        _ => None,
    };
    let mark = glyphs::prompt_mark(theme.glyph_tier());
    let mut spots = Vec::new();
    for example in app.crown_examples(ticket) {
        if airy {
            lines.push(Line::default());
        }
        let on = typed == Some(example.as_str());
        let words =
            if example == crate::app::crown_card::GOAL { format!("{example}…") } else { example };
        let at = lines.len();
        for (i, row) in crate::peek::wrap(&words, w.saturating_sub(2), 2).into_iter().enumerate() {
            let lead = match i {
                0 if on => format!("   {mark} "),
                0 => "     ".to_string(),
                _ => "       ".to_string(),
            };
            lines.push(if on {
                let ink = Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD);
                Line::from(vec![Span::styled(lead, ink), Span::styled(row, ink)])
                    .style(theme.selected_row())
            } else {
                Line::from(vec![Span::raw(lead), Span::styled(row, theme.dim1())])
            });
        }
        spots.push(at..lines.len());
    }
    (lines, spots)
}

/// Each example's rows are a click's (T-2079), wherever they landed.
fn example_spots(app: &App, area: Rect, above: usize, spots: &[std::ops::Range<usize>]) {
    for (i, rows) in spots.iter().enumerate() {
        for y in rows.clone().map(|r| above + r).filter(|y| *y < area.height as usize) {
            let rect = Rect { y: area.y + y as u16, height: 1, ..area };
            app.hits.borrow_mut().record(rect, crate::mouse::Target::Example(i));
        }
    }
}

/// What a helper's offer would start (T-2034): its name and tier, the
/// prompt the board gives it, what each press sends, and what it may do.
fn helper_seat(
    app: &App,
    ticket: &mesimon_core::board::Ticket,
    helper: &mesimon_core::helper::HelperDef,
    area: Rect,
) -> Vec<Line<'static>> {
    let theme = &app.theme;
    let w = area.width as usize;
    let scrub = |s: &str| mesimon_core::text::scrub_cells(s, false);
    let tier = app.offer_tier(ticket.id, helper);
    let missing = if app.missing_agent(&tier) { super::card::MISSING_SUFFIX } else { "" };
    let head = format!("{} ∙ on {}{missing}", scrub(&helper.name), scrub(&tier.name));
    let row = |words: &str, ink: Style| {
        Line::from(vec![Span::raw("   "), Span::styled(truncate(words, w.saturating_sub(4)), ink)])
    };
    let mut lines = vec![Line::default(), row(&head, theme.dim1())];
    let prompt = crate::peek::sanitize(&helper.text);
    for words in crate::peek::wrap(&prompt, w.saturating_sub(4), HELPER_PROMPT_ROWS) {
        lines.push(row(&words, theme.dim2()));
    }
    lines.push(Line::default());
    lines.extend(press_rows(
        app,
        w,
        [
            (keymap::Verb::Act, "it gets the words above and reads this ticket"),
            (keymap::Verb::Prompt, "your words go with them"),
        ],
    ));
    lines.push(Line::default());
    lines.push(row(
        "reads this ticket ∙ writes notes of its own ∙ can raise its hand",
        theme.dim2(),
    ));
    lines.push(row("cannot move, tag or rename the ticket", theme.dim2()));
    lines
}

/// How much of a helper's prompt its offer shows.
const HELPER_PROMPT_ROWS: usize = 6;

/// Each press, its key and verb in the footer's own spans, then what it
/// does with the box's words; the two clauses line up.
fn press_rows(app: &App, w: usize, presses: [(keymap::Verb, &str); 2]) -> Vec<Line<'static>> {
    let ctx = app.frame_ctx();
    let presses = presses.into_iter().filter_map(|(verb, what)| {
        let b = keymap::binding_for(keymap::Scope::Ticket, verb, &ctx)?;
        let hint = chrome::hint_spans(&[b], &ctx, &app.theme.rest, w.saturating_sub(3));
        Some((hint, what.to_string()))
    });
    aligned_presses(app, w, presses.collect())
}

/// Each press's spelled hint, and what it does in a column of its own.
fn aligned_presses(
    app: &App,
    w: usize,
    presses: Vec<(Vec<Span<'static>>, String)>,
) -> Vec<Line<'static>> {
    let theme = &app.theme;
    let mut lines = Vec::new();
    let col = presses.iter().map(|(spans, _)| super::spans_width(spans)).max().unwrap_or(0) + 2;
    for (spans, what) in presses {
        let used = super::spans_width(&spans);
        let mut row = vec![Span::raw("   ")];
        row.extend(spans);
        row.push(Span::raw(" ".repeat(col - used)));
        row.push(Span::styled(
            truncate(&format!("∙ {what}"), w.saturating_sub(3 + col + 1)),
            theme.dim2(),
        ));
        lines.push(Line::from(row));
    }
    lines
}

/// The box at the zone's foot (T-1156), as drawn: closed or open, or a
/// queued ask's (T-1189) — its words, then the row that says when they go,
/// as the live window's does. Three rows, or up to five with an ask.
fn foot_rows(
    app: &App,
    ticket: ulid::Ulid,
    area: Rect,
    ask_boxed: Option<&(&str, String)>,
) -> Vec<Line<'static>> {
    let open = asking_here(app, ticket);
    ask_boxed
        .filter(|_| !open && area.width >= 12)
        .and_then(|ask| {
            let rule_w = (area.width as usize).saturating_sub(4);
            queued_box(app, ask, 2, rule_w, FOOT_WORDS as usize, None, page_rule_ink(&app.theme))
        })
        .unwrap_or_else(|| foot_box(app, area.width as usize, open))
}

/// The conversation while its agent wakes (T-1611): the last `room` of
/// its rows, as the page lays them out, in one muted ink — a picture until
/// the agent is back, so nothing in it is a link, a tip's key or an ask the
/// pointer takes. `{ }` still page it: the window is the conversation's own.
/// Pushed onto `lines` under a blank, at the foot of `room` rows; nothing
/// where the page holds no conversation for the record yet.
fn push_muted_conversation(
    app: &App,
    rec: &mesimon_core::board::SessionRecord,
    area: Rect,
    room: usize,
    lines: &mut Vec<Line<'static>>,
) {
    if room == 0 {
        return;
    }
    let width = (area.width as usize).saturating_sub(3);
    let Some((key, rows)) = conversation(app, rec, width) else { return };
    let mut shown = window(app, Some(key), &rows, room, width + GUTTER.len(), true);
    // The layout's links and ticket keys are not on screen as such: no
    // `^n` walks them, no Enter opens one, no tip hangs from one.
    *app.page_doc.borrow_mut() = None;
    *app.page_shown_keys.borrow_mut() = None;
    app.preview_muted.set(true);
    let theme = &app.theme;
    for line in &mut shown {
        // The person's own rows wear their ground on the line (`persons_row`).
        line.style = theme.muted(line.style);
        for span in &mut line.spans {
            // No underline: a link's says it opens, and the renderers' marks
            // to the frame's passes (a ticket key, a picked link, a
            // question) ride on one, which those passes would act on.
            span.style = span.style.remove_modifier(Modifier::UNDERLINED);
            span.style.underline_color = None;
            span.style = theme.muted(span.style);
        }
    }
    if !shown.is_empty() {
        lines.push(Line::default());
        lines.extend((shown.len()..room).map(|_| Line::default()));
        lines.extend(shown);
    }
}

/// The launch's rows (T-1156): `starting the agent`, then one row a step —
/// its mark, what it is doing or did, the branch where there is one, its
/// seconds — in the order the board takes them.
fn launch_rows(
    app: &App,
    ticket: ulid::Ulid,
    record: Option<&mesimon_core::board::SessionRecord>,
    l: &Launch,
    area: Rect,
) -> Vec<Line<'static>> {
    let theme = &app.theme;
    let tier = theme.glyph_tier();
    let w = area.width as usize;
    // The seat's own CLI once it has a record, else the one the ticket's
    // tier starts (T-1251: an agy seat read "starting claude").
    let agent =
        record.map_or_else(|| app.tiers().start_provider(ticket).session_kind(), |r| r.kind).word();
    // A wake resumes a conversation (T-1611): the record keeps its
    // transcript across an exact resume, and a fresh start clears it.
    let waking = record.is_some_and(|r| r.transcript_path.is_some());
    let head = if waking { "   waking the agent" } else { "   starting the agent" };
    let mut lines =
        vec![Line::default(), Line::from(Span::styled(head, theme.dim1())), Line::default()];
    let row = |step: &Step, doing: &str, done: &str, what: &str| -> Line<'static> {
        let (mark, label, ink, secs) = match step {
            Step::Doing(n) => (
                glyphs::spinner(tier, app.spin_frame()),
                doing.to_string(),
                theme.base(),
                format!("{n} s"),
            ),
            Step::Done(n) => {
                (glyphs::merged_mark(tier), done.to_string(), theme.dim2(), format!("{n} s"))
            }
            Step::Failed(words) => (
                if tier == glyphs::Tier::Ascii { 'x' } else { '✗' },
                words.clone(),
                theme.base().add_modifier(Modifier::BOLD),
                String::new(),
            ),
            Step::Todo => ('·', done.to_string(), theme.dim3(), String::new()),
        };
        let label = truncate(&label, LAUNCH_LABEL);
        let what_w = w.saturating_sub(5 + LAUNCH_LABEL + 1 + LAUNCH_SECS);
        let what = truncate(what, what_w);
        let mut spans = vec![
            Span::styled(format!("   {mark} "), ink),
            Span::styled(format!("{label:<LAUNCH_LABEL$} "), ink),
        ];
        if what_w > 0 {
            spans.push(Span::styled(format!("{what:<what_w$}"), theme.dim3()));
            spans.push(Span::styled(format!("{secs:>LAUNCH_SECS$}"), theme.dim2()));
        }
        Line::from(spans)
    };
    if let Some((step, branch)) = &l.worktree {
        lines.push(row(step, "making the worktree", "worktree made", branch));
    }
    if let Some(step) = &l.init {
        lines.push(row(step, "running the init script", "init script ran", ""));
        if matches!(step, Step::Failed(_)) {
            lines.push(Line::from(Span::styled("     the agent starts anyway", theme.dim2())));
        }
    }
    let starting = format!("starting {agent}");
    let started = format!("{agent} starts");
    lines.push(row(&l.agent, &starting, &started, ""));
    // A wake types no title: its row is there only for words it owes.
    if l.sends || !waking {
        let words = if l.sends { "your words go when it is ready" } else { "title typed, unsent" };
        lines.push(row(&Step::Todo, words, words, ""));
    }
    lines
}

/// The launch list's columns: a step's words, and its seconds.
const LAUNCH_LABEL: usize = 30;
const LAUNCH_SECS: usize = 5;

/// Where the box's words start (T-1156).
const FOOT_WORDS: u16 = 4;

/// Is the ask field open on this ticket's page?
fn asking_here(app: &App, ticket: ulid::Ulid) -> bool {
    matches!(
        &app.mode,
        Mode::Input { purpose: InputPurpose::Prompt { target, .. }, .. }
            if target.ticket() == Some(ticket)
    )
}

/// The box at the zone's foot (T-1156), its three rows. Closed, its top
/// rule alone over two blank rows, with the key that opens it as a key cap
/// and what it does, in the keymap's own words — the live window's closed
/// box (T-1176). Open, it is the ask field's frame: the rules in the
/// reading ink, the prompt mark; the field types on its middle row. The
/// rules are hyphens: no box-drawing glyph is the page's own outside a
/// dialog's frame (L1); the live window's are the pane's.
fn foot_box(app: &App, width: usize, open: bool) -> Vec<Line<'static>> {
    let theme = &app.theme;
    let rule_w = width.saturating_sub(4);
    if !open {
        return vec![
            closed_rule(app, 2, rule_w, page_rule_ink(theme)),
            Line::default(),
            Line::default(),
        ];
    }
    let rule = Line::from(vec![Span::raw("  "), Span::styled("-".repeat(rule_w), theme.dim2())]);
    let mark = glyphs::prompt_mark(theme.glyph_tier());
    vec![
        rule.clone(),
        Line::from(vec![Span::raw("  "), Span::styled(mark.to_string(), theme.dim2())]),
        rule,
    ]
}

/// A closed box's rule gone out toward the page ground (T-1156), `width`
/// wide.
fn page_rule_ink(theme: &crate::theme::Theme) -> Color {
    theme.toward_ground(theme.rest.dim3, FOOT_FADE)
}

fn tail_rule(ink: Color, width: usize) -> Span<'static> {
    Span::styled("-".repeat(width), Style::default().fg(ink))
}

/// A closed box's top rule (T-1156): `lead` blank columns, then `width`
/// of hyphens gone out toward the page ground, carrying near its left the
/// key that opens the box as a key cap and what it does, in the keymap's
/// own words — where the key is live. Nothing at its right end: the
/// agent's state and what it runs on are its own footer's (T-1175).
fn closed_rule(app: &App, lead: usize, width: usize, ink: Color) -> Line<'static> {
    let mut spans = vec![Span::raw(" ".repeat(lead))];
    let (cap, used) = closed_cap(app, width, ink);
    spans.extend(cap);
    spans.push(tail_rule(ink, width - used));
    Line::from(spans)
}

/// The closed rule's left end (T-1156): two dashes, then the key that
/// opens the box as a key cap and what it does — or, held, why it is not
/// live — and the columns those take of `width`. Nothing where they do
/// not fit.
fn closed_cap(app: &App, width: usize, ink: Color) -> (Vec<Span<'static>>, usize) {
    let theme = &app.theme;
    let ctx = app.frame_ctx();
    // Held (T-1156): words in the box that are not mesimon's. The key is
    // shown out, and why, where it would be.
    let (cap, said, cap_style, said_style) = if ctx.ticket_box_held && ctx.shift_enter() {
        // The seat the field asks (T-2059): the hold is that seat's.
        let why = if app
            .ticket_page()
            .and_then(|t| app.ask_target(t).seat())
            .is_some_and(|seat| app.agy_menu_held(seat))
        {
            launch::HELD_MENU
        } else {
            HELD_WORDS
        };
        (
            format!(" {} ", ctx.spell("shift+enter")),
            format!(" {why} "),
            theme.ticket_keycap(),
            theme.dim2(),
        )
    } else if let Some((key, verb)) =
        keymap::hint_for(keymap::Scope::Ticket, keymap::Verb::Prompt, &ctx)
    {
        let bold = theme.ticket_keycap().add_modifier(Modifier::BOLD);
        (format!(" {key} "), format!(" {verb} "), bold, theme.dim1())
    } else {
        return (Vec::new(), 0);
    };
    let Some((mut spans, used)) = cap_spans(ink, cap, cap_style, said, said_style, width) else {
        return (Vec::new(), 0);
    };
    // A refused press shakes the cap within its rule (T-1258): the lead
    // dashes take the offset and the tail gives it back.
    let dx = if ctx.ticket_box_held { app.box_shake_dx() } else { 0 };
    if dx == 0 {
        return (spans, used);
    }
    let lead = (2 + dx).max(0) as usize;
    spans[0] = tail_rule(ink, lead);
    (spans, used + lead - 2)
}

/// A closed rule's left end: two dashes, a key cap and its words, and the
/// columns they take; `None` where they do not fit in `width` with two
/// columns of rule after them. The cap's box comes right after the two
/// dashes, its own padding the gap: its left edge is the transcript text's
/// column (the author: "push shift+enter hint left one column, to align with
/// transcript text").
fn cap_spans(
    ink: Color,
    cap: String,
    cap_style: Style,
    said: String,
    said_style: Style,
    width: usize,
) -> Option<(Vec<Span<'static>>, usize)> {
    let used = 2 + cap.width() + said.width();
    if used + 2 > width {
        return None;
    }
    Some((
        vec![tail_rule(ink, 2), Span::styled(cap, cap_style), Span::styled(said, said_style)],
        used,
    ))
}

enum QueuedAskPlacement<'a> {
    Box((&'a str, String)),
    Subtitle,
    Workspace,
}

/// Decide before drawing the header so a queued ask appears exactly once.
/// A live pane can temporarily lose its composer while redrawing (T-1484).
fn queued_ask_placement<'a>(
    app: &'a App,
    seat: mesimon_core::seat::SeatKey,
    two_zone: bool,
    row: Option<RailRow<'_>>,
) -> QueuedAskPlacement<'a> {
    use QueuedAskPlacement::*;
    if !two_zone {
        return Workspace;
    }
    let Some(ask) = app.boxed_ask(seat) else { return Workspace };
    match row {
        Some(RailRow::NewAgent) => Box(ask),
        Some(RailRow::Session(s)) if launch::booting(s) => Box(ask),
        Some(RailRow::Session(s))
            if s.kind.is_agent()
                && s.state.has_pane()
                && !s.on_trust_dialog()
                && !app.frame_ctx().ticket_box_held =>
        {
            match app.live_shot(s.id) {
                Some(shot) if app.live_page(&shot, false).0.page_box().is_some() => Box(ask),
                Some(_) => Subtitle,
                None if app.live_pending(s) => Subtitle,
                None => Workspace,
            }
        }
        _ => Workspace,
    }
}

/// The closed box with a queued ask in it (T-1189): the rule with the key
/// that opens it, the prompt mark (`mark`, the pane's own in the live
/// window, else the page's), the ask's words in the quiet ink from
/// `words_col` (where the open field types them), up to `QUEUED_ROWS` rows with the cut marker
/// past them, and a rule carrying when they go and the keys that send or
/// take them back. `lead` blank columns before each; `width` is the rules'.
/// The ask is `App::boxed_ask`'s: its words, and the row that says when they go.
fn queued_box(
    app: &App,
    (words, row): &(&str, String),
    lead: usize,
    width: usize,
    words_col: usize,
    mark: Option<char>,
    ink: Color,
) -> Option<Vec<Line<'static>>> {
    let theme = &app.theme;
    let mark = mark.unwrap_or_else(|| glyphs::prompt_mark(theme.glyph_tier())).to_string();
    let room = (lead + width).saturating_sub(words_col);
    let rows = crate::peek::wrap(&crate::peek::sanitize(words), room, QUEUED_ROWS);
    if rows.is_empty() || words_col < lead + mark.width() + 1 {
        return None;
    }
    let mut out = vec![closed_rule(app, lead, width, ink)];
    for (i, words) in rows.into_iter().enumerate() {
        let head = if i == 0 {
            let gap = " ".repeat(words_col - lead - mark.width());
            vec![
                Span::raw(" ".repeat(lead)),
                Span::styled(mark.clone(), theme.dim2()),
                Span::raw(gap),
            ]
        } else {
            vec![Span::raw(" ".repeat(words_col))]
        };
        let mut spans = head;
        spans.push(Span::styled(words, theme.dim1()));
        out.push(Line::from(spans));
    }
    let ctx = app.frame_ctx();
    let keys: String = super::ask_keys(app, &ctx)
        .iter()
        .map(|b| format!(" ∙ {} {}", ctx.spell(b.show), (b.hint)(&ctx)))
        .collect();
    out.push(said_rule(app, lead, width, &format!("{row}{keys}"), ink));
    Some(out)
}

/// A closed box's lower rule (T-1189): `lead` blank columns, two dashes,
/// `said` in the quiet ink, and the rule on to `width`, gone out toward the
/// page ground as the top rule is. Words that do not fit are cut.
fn said_rule(app: &App, lead: usize, width: usize, said: &str, ink: Color) -> Line<'static> {
    let theme = &app.theme;
    let said = format!(" {} ", truncate(said, width.saturating_sub(6)));
    let used = 2 + said.width();
    if used + 2 > width {
        return Line::from(vec![Span::raw(" ".repeat(lead)), tail_rule(ink, width)]);
    }
    Line::from(vec![
        Span::raw(" ".repeat(lead)),
        tail_rule(ink, 2),
        Span::styled(said, theme.dim1()),
        tail_rule(ink, width - used),
    ])
}

/// The most rows of a queued ask's words the closed box shows (T-1189).
const QUEUED_ROWS: usize = 3;
/// Where a queued ask's words start in the live window's box: the column
/// the open field types them in, a space past the pane's `❯ `.
const LIVE_WORDS: usize = 3;

/// A trust screen's key row on the page (T-1167): Codex's hook review, and a
/// folder dialog `trust::TrustAsk` cannot read (T-2085: one it reads is drawn
/// as the page's own question). In the place of the dialog's own `Enter to
/// confirm · Esc to cancel`: the closed box's rule, carrying the key that
/// trusts the folder as a key cap — the same accept as the card's `trust
/// folder? ∙ w confirm` — and what Enter does here, which is open the pane,
/// where the dialog is answered by hand. Words that do not fit go from the
/// right; the rule alone where even the cap does not.
fn trust_rule(app: &App, width: usize, ink: Color) -> Line<'static> {
    let theme = &app.theme;
    let ctx = app.frame_ctx();
    let mut spans = Vec::new();
    let mut used = 0;
    let focus = keymap::hint_for(keymap::Scope::Ticket, keymap::Verb::Act, &ctx)
        .filter(|(_, verb)| *verb == "focus");
    let bold = theme.ticket_keycap().add_modifier(Modifier::BOLD);
    if let Some((key, _)) = keymap::hint_for(keymap::Scope::Ticket, keymap::Verb::AcceptTrust, &ctx)
    {
        let cap = format!(" {key} ");
        let said = if ctx.codex_trust {
            " trust folder and hooks ".into()
        } else {
            format!(" {TRUST_WORDS} ")
        };
        let enter = focus.map(|(key, _)| format!("∙ {key} {TRUST_ENTER} "));
        if let Some((cap, base)) = cap_spans(ink, cap, bold, said, theme.dim1(), width) {
            spans = cap;
            used = base;
            if let Some(enter) = enter.filter(|e| base + e.width() + 2 <= width) {
                used += enter.width();
                spans.push(Span::styled(enter, theme.dim2()));
            }
        }
    } else if let Some((key, _)) = focus {
        if let Some((cap, base)) = cap_spans(
            ink,
            format!(" {key} "),
            bold,
            " open pane to answer ".into(),
            theme.dim1(),
            width,
        ) {
            spans = cap;
            used = base;
        }
    }
    spans.push(tail_rule(ink, width - used));
    Line::from(spans)
}

/// What the trust row's key does (T-1167): the dialog's own `Yes`, named
/// as the dialog names it, since `confirm` beside a dialog that offers
/// `No, exit` does not say which answer it gives.
const TRUST_WORDS: &str = "trust this folder";
/// What Enter does on the trust dialog's page (T-1167): it opens the pane.
const TRUST_ENTER: &str = "answers it in its pane";

/// Why Shift+Enter is held over a box with someone else's words (T-1156).
const HELD_WORDS: &str = "held ∙ words in its box ∙ enter finishes them in the pane";

/// How far the closed box's rules go toward the page ground.
const FOOT_FADE: f32 = 0.55;

/// The rows from the heading down to the words in mono, which draws no
/// picture: the wordmark stands where the old mark stood (the invitation and
/// a session not yet spoken to), then a breathing row; elsewhere, and on a
/// short or narrow preview, one blank row. The heading, the mark, that row
/// and ALL text are reserved before the mark is admitted. A theme that draws
/// pictures has its one shin on the rail (T-1143): until T-1575 the zone
/// drew a larger one before an agent's first words where the rail was too
/// full for the small one.
fn wordmark_rows(
    app: &App,
    area: Rect,
    block_w: usize,
    text_h: usize,
    anim: Anim,
) -> Vec<Line<'static>> {
    let blank = vec![Line::default()];
    let word = "mesimon";
    if app.theme.creature_ink(false).is_some()
        || !anim.unspoken()
        || (area.height as usize) < 2 + 1 + 1 + text_h
        || (area.width as usize) < word.len() + 6
    {
        return blank;
    }
    let pad = block_w.max(word.len()).saturating_sub(word.len()) / 2;
    vec![
        Line::default(),
        Line::from(vec![Span::raw(" ".repeat(pad)), Span::styled(word, app.theme.dim1())]),
        Line::default(),
    ]
}

/// The rows of `rail` the rail may write over a `size` shin on `floor`
/// (T-1605): its tallest stage's (`creature::stage_rows`) and the two rows
/// `draw_two_zone` asks between the rail's last row and its head. `None`
/// where `rail_shin` would refuse even that stage.
fn shin_cap(rail: Rect, floor: u16, size: Size) -> Option<u16> {
    let y = floor.checked_sub(creature::stage_rows(size))?;
    (y >= rail.y + 4).then(|| y - 2 - rail.y)
}

/// The shin on the rail's foot (T-1143), `size` the rail's (T-1575): at the rail's left, its
/// feet on `floor` — the one spot on the page that never moves, whatever
/// the cursor, the pane or the conversation does. `None` in mono, for a
/// shell, and on a page too short to keep the rail's heading and a row
/// over it. It replaced the companion in the zone's corner (T-451).
/// `crown`: the crowned ticket's shin wears it on its stems (T-1186).
fn rail_shin(
    app: &App,
    rail: Rect,
    floor: u16,
    size: Size,
    anim: Anim,
    key: u64,
    crown: creature::Crown,
) -> Option<(creature::Stage, u16, u16)> {
    let ms = app.creature_ms(crate::text::hash64((key, anim)));
    let stage = creature::stage_for(size, anim, ms, app.shin_blinking(), crown, &app.theme)?;
    let y = floor.checked_sub(stage.rows)?;
    (y >= rail.y + 4 && stage.cols < rail.width).then_some((stage, rail.x + 1, y))
}

/// The whole conversation the zone reads (T-1143): every message the
/// page's transcript holds, oldest first, each under a row saying who and
/// when — a person's words on
/// the raised ground behind the prompt mark, a notice in the quiet ink. Each message's rows
/// and links are rendered once (`App::page_messages`), so a conversation
/// of hundreds lays out again only the message that grew; the document's
/// links by row land on `App::page_doc` for `tab`. Returns the pager's
/// key and the rows, or `None` while the page holds no transcript for
/// `rec`.
///
/// While the turn runs, the newest thought is the document's last rows, in
/// one bounded block (T-1601): its head and one row of words, under a blank
/// when there is a conversation above it. The block is laid onto the laid-out
/// conversation, outside its cache, so its words changing lays out nothing
/// else; its motion is the draw's (`block_words`).
pub(super) fn conversation(
    app: &App,
    rec: &mesimon_core::board::SessionRecord,
    width: usize,
) -> Option<(u64, Rc<Rows>)> {
    // No block drawn this frame unless one is laid out below.
    app.page_arrive.borrow_mut().drawn_block = None;
    let t = app.page_transcripts.get(&rec.id)?;
    if width < 8 {
        return None;
    }
    let body = conversation_body(app, rec, width).map(|(key, rows)| {
        // The open hand's rows, spliced under its words at draw time
        // (T-1633): never laid out into the conversation's cache.
        let heads = app.page_composed.borrow().get(&rec.id).map(|c| Rc::clone(&c.heads));
        let heads = heads.as_deref().map_or(&[][..], |h| &h[..]);
        let (splice, keys) =
            crate::rich::with_marking(|| answers::splice(app, key, &rows, heads, width));
        match splice {
            Some((run, sp)) => {
                shift_doc(app, key, sp, keys);
                let spliced = rows.spliced(sp.cut(), run);
                #[cfg(test)]
                app.answers.spliced_doc.borrow_mut().insert(key, spliced.clone());
                (key, Rc::new(spliced))
            }
            None => (key, rows),
        }
    });
    let now = (app.now)();
    let running = rec.state == SessionState::Running;
    let body_len = body.as_ref().map_or(0, |(_, rows)| rows.len());
    let block = app.page_arrive.borrow_mut().block(
        rec.id,
        running,
        rec.state_changed_at,
        t.thinking(),
        body_len,
        now,
    );
    let Some((text, live)) = block else { return body };
    if let Some(ms) = app.page_arrive.borrow().hold_left(now).filter(|_| !live) {
        crate::frame_clock::after_ms(ms);
    }
    let theme = &app.theme;
    let key = conversation_key(rec.id);
    let base = body.map(|(_, rows)| rows).unwrap_or_default();
    let whole = crate::text::one_line(&text);
    let words = truncate(&whole, width);
    let agent = crate::transcript::agent_word(t.kind);
    let rows = app.page_arrive.borrow_mut().block_doc(&base, &words, width, !live, || {
        let mut out = Vec::with_capacity(3);
        if !base.is_empty() {
            out.push(Line::default());
        }
        out.push(Line::from(vec![
            Span::raw(GUTTER),
            Span::styled(format!("{agent} · thinking"), theme.dim2()),
        ]));
        out.push(Line::from(vec![Span::raw(GUTTER), Span::styled(words.clone(), theme.dim2())]));
        out
    });
    // The document's tables name no keys on the block's rows.
    let mut doc = app.page_doc.borrow_mut();
    match doc.as_mut().filter(|d| d.key == key && !base.is_empty()) {
        Some(d) => Rc::make_mut(&mut d.row_table).resize(rows.len(), NO_TABLE),
        None => {
            *doc = Some(crate::app::PageDoc {
                key,
                links: Rc::default(),
                first: (0, 0),
                tables: Rc::default(),
                row_table: Rc::new(vec![NO_TABLE; rows.len()]),
            });
        }
    }
    app.page_arrive.borrow_mut().drawn_block = Some((key, rows.len(), words, live, whole));
    Some((key, rows))
}

/// The live window's layout over the pane's rows (`draw_preview`): the
/// queued ask's rows, where the live rows start in the view, how many of
/// them are drawn, the fade's rows over them and the conversation's room
/// over those.
struct Lay {
    queued: Option<Vec<Line<'static>>>,
    live_from: usize,
    drawn_n: usize,
    above: usize,
    fade_n: usize,
    top_n: usize,
}

/// The page's document under `key` after a splice (T-1633): its links and
/// row tables move with the rows the open hand inserted, and the links of
/// rows it folded away go.
fn shift_doc(
    app: &App,
    key: u64,
    sp: crate::app::hand_answers::Spliced,
    keys: Vec<crate::rich::MarkedLink>,
) {
    let mut doc = app.page_doc.borrow_mut();
    let Some(d) = doc.as_mut().filter(|d| d.key == key) else { return };
    let cut = sp.at..sp.at + sp.removed;
    let links = Rc::make_mut(&mut d.links);
    links.retain(|l| !cut.contains(&l.row));
    for l in links.iter_mut().filter(|l| l.row >= cut.end) {
        l.row = l.row - sp.removed + sp.inserted;
    }
    let table = Rc::make_mut(&mut d.row_table);
    if sp.at <= table.len() {
        let end = cut.end.min(table.len());
        // A windowed hand can reinsert its why alongside the new detail.
        // Those words still read the original body table, never the head's.
        let body = table.get(sp.head + 1).copied().unwrap_or(NO_TABLE);
        let detail = if keys.is_empty() {
            NO_TABLE
        } else {
            let tables = Rc::make_mut(&mut d.tables);
            tables.push(Rc::new(keys));
            (tables.len() - 1) as u32
        };
        let drawn = app.answers.drawn.borrow();
        let inserted = drawn.as_ref().expect("splice records its inserted rows");
        debug_assert_eq!(inserted.lines.len(), sp.inserted);
        table.splice(sp.at..end, inserted.lines.iter().map(|l| if l.bare { detail } else { body }));
    }
}

/// Lays out a conversation's messages at one width, for `conversation_body`
/// and, ahead of the reader, `lay_ahead`.
struct Laying<'a> {
    app: &'a App,
    rec: &'a mesimon_core::board::SessionRecord,
    t: &'a crate::transcript::Transcript,
    width: usize,
    prompt_width: usize,
    /// The hand the person is on: selected, or lit.
    picked: Option<String>,
    reading: Option<String>,
}

impl<'a> Laying<'a> {
    fn new(
        app: &'a App,
        rec: &'a mesimon_core::board::SessionRecord,
        width: usize,
    ) -> Option<Self> {
        let t = app.page_transcripts.get(&rec.id)?;
        // The side-by-side preview already budgets a spare cell after the text
        // and gutter. Reserve that cell before wrapping prompts under the rail.
        let prompt_width = width - usize::from(!app.page_zone.get());
        // The lit hand (T-1607, T-1633): the cursor's open hand, whatever its
        // shape, or the one closed under the person's words.
        let picked = app.selected_hand(rec.ticket).map(str::to_string);
        let picked = picked.or_else(|| app.lit_hand().map(|h| h.id.clone()));
        let reading = app.reading_hand(rec.ticket);
        Some(Laying { app, rec, t, width, prompt_width, picked, reading })
    }

    fn on(&self, h: &crate::transcript::PersonHand) -> bool {
        [&self.picked, &self.reading].into_iter().any(|id| id.as_deref() == Some(h.id.as_str()))
    }

    /// How much of each typed ask is laid (T-1786): the reason alone, or the
    /// rows the room leaves the one the person is on.
    fn fold(&self, h: &crate::transcript::PersonHand) -> Option<hand_words::Fold> {
        let conv_rows = |s: &str| {
            let clean = crate::peek::reply_source(s);
            crate::rich::render_all(&clean, self.width, &self.app.theme, Newline::Break)
        };
        hand_fold(self.app, h, self.on(h), self.width, &conv_rows)
    }

    fn at(&self, m: &crate::transcript::Message) -> crate::app::LaidAt {
        crate::app::LaidAt {
            width: self.width,
            body_width: if m.by_person() { self.prompt_width } else { self.width },
            fold: self.t.person_hand(m).and_then(|h| self.fold(h)),
        }
    }

    /// `m` held for its words, and whether its rows are this width's. Held
    /// at another width alone it is laid out again only if `now`; else
    /// those rows stand in for it. Its links are read once, for any width.
    fn hold(
        &self,
        cache: &mut crate::app::PageMessages,
        m: &crate::transcript::Message,
        now: bool,
    ) -> bool {
        let text = self.t.text(m);
        // A hand's words change in place when it is raised again, and a
        // prompt's head when the crown's act that carried it lands. A typed
        // ask's fields are stamped apart: a line moved from its `why` to its
        // link joins to the same text and draws differently (T-1786).
        let parts = self.t.person_hand(m).and_then(|h| h.parts.as_ref());
        let size = match (m.hand, &m.crown) {
            (Some(raise), _) => crate::text::hash64((text, parts, raise)) as usize,
            (None, Some(c)) => crate::text::hash64((text, c)) as usize,
            (None, None) => text.len(),
        };
        let stamp = (size, self.app.theme.flavor, self.t.generation());
        let at = self.at(m);
        let id = (self.rec.id, m.key);
        if let Some(e) = cache.get_mut(&id).filter(|e| e.stamp == stamp) {
            if e.turn_to(at) {
                return true;
            }
            if now {
                let laid = self.lay(m, at, &e.links);
                e.hold(laid);
            }
            return now;
        }
        let ((laid, links, link_scopes), names) = self.app.noting_keys(|| {
            let scoped = crate::transcript::message_scoped_links(self.t, m);
            let is_file = std::path::Path::is_file;
            let (links, scopes) = self.app.resolve_scoped_links(self.rec.ticket, &scoped, is_file);
            (self.lay(m, at, &links), links, scopes)
        });
        let places = parts.map_or_else(Vec::new, |parts| {
            let sources = links.iter().map(|(source, _)| source);
            hand_words::link_places(parts, sources, crate::peek::reply_source)
        });
        let (links, laid) = (Rc::new(links), vec![laid]);
        let held = crate::app::PageMessage { stamp, links, link_scopes, places, laid, names };
        cache.insert(id, held);
        true
    }

    fn lay(
        &self,
        m: &crate::transcript::Message,
        at: crate::app::LaidAt,
        links: &crate::app::TranscriptLinks,
    ) -> crate::app::LaidMessage {
        let (rows, keys) = self.rows(m, at, None);
        let head_target = m.crown.as_ref().and_then(|c| c.target_key.as_deref());
        let on_head = |source: &mesimon_core::links::Found| {
            head_target
                .is_some_and(|k| *source == mesimon_core::links::Found::Ticket(k.to_string()))
        };
        let link_rows = links
            .iter()
            .enumerate()
            .map(|(j, (source, _))| {
                (j > 0 || !on_head(source)).then(|| row_of(&rows, &source.spelling()))
            })
            .collect();
        crate::app::LaidMessage { at, rows: Rc::new(rows), link_rows, keys: Rc::new(keys) }
    }

    /// Who a message's head names as a hand's asker.
    fn asker(&self, m: &crate::transcript::Message) -> crate::transcript::Asker {
        match self.t.asker_of(m) {
            // A helper's hand is under its name (T-2034).
            crate::transcript::Asker::Own if self.rec.role.is_some() => {
                crate::transcript::Asker::Other(crate::transcript::session_word(self.rec))
            }
            asker => asker,
        }
    }

    /// Everything `piece` says of a raised hand the person is not on besides
    /// its laid rows and links, so a step makes again only the hands it
    /// changes (T-2153). What `piece` reads of a hand belongs here too. The
    /// times are the words drawn: they turn on their own clock, not on the
    /// minute, and reading them books the frame that turns them.
    fn hand_says(&self, m: &crate::transcript::Message, now: u64) -> Option<u64> {
        let raise = m.hand?;
        let app = self.app;
        let when = |ms| super::transcript::when(ms, now);
        let board = self.t.person_hand(m).map(|h| {
            let answered = (!answers::hides_answer(app, &h.id))
                .then(|| answered_hand(app, self.rec.ticket, &h.id))
                .flatten()
                .map(|(o, responses)| {
                    let said = responses.into_iter().map(|r| {
                        (&r.kind, &r.text, &r.note, when(Some(r.sent_ms.unwrap_or(r.queued_ms))))
                    });
                    (app.asker_word(o), said.collect::<Vec<_>>())
                });
            let trailer = answers::change_trailer(app, &h.id);
            let agents = waits_on_agent(app, &h.id);
            (&h.id, self.fold(h), &h.closed, &h.latest, answered, trailer, agents)
        });
        Some(crate::text::hash64((raise, &m.crown, self.asker(m), when(m.ms), board)))
    }

    /// A message's body rows and cause line as the zone draws them: in the
    /// message's ink, behind the gutter, a person's on the raised surface,
    /// marked together under one `MarkedLink` table.
    fn rows(
        &self,
        m: &crate::transcript::Message,
        at: crate::app::LaidAt,
        selected_found: Option<&mesimon_core::links::Found>,
    ) -> (Vec<Line<'static>>, Vec<crate::rich::MarkedLink>) {
        use mesimon_core::mesophon::RowKind;
        let Laying { app, t, .. } = *self;
        let crate::app::LaidAt { width, body_width, fold } = at;
        let (theme, text) = (&app.theme, t.text(m));
        // A typed ask's question, reason and link are a line each (T-1607).
        let typed = t.person_hand(m).is_some_and(|h| h.typed);
        let newline =
            if m.kind == RowKind::Prompt || typed { Newline::Break } else { Newline::Space };
        crate::rich::with_marking(|| {
            // A typed ask lays its own words and inks (T-1786).
            let gone_parts = t.person_hand(m).and_then(|h| gone_parts(app, h));
            let words = fold.zip(
                gone_parts.as_ref().or_else(|| t.person_hand(m).and_then(|h| h.parts.as_ref())),
            );
            let body = if let Some((fold, parts)) = words {
                // Its reason and link line as any message's words are drawn.
                let main = |s: &str| -> Vec<Line<'static>> {
                    let clean = crate::peek::reply_source(s);
                    let mut rows = if clean.is_empty() {
                        Vec::new()
                    } else if let Some(sel) = selected_found {
                        crate::rich::render_all_with_link(&clean, body_width, theme, newline, sel)
                    } else {
                        crate::rich::render_all(&clean, body_width, theme, newline)
                    };
                    for line in &mut rows {
                        ink_message(theme, m, line);
                    }
                    rows
                };
                hand_words::lay(parts, body_width, theme, fold, selected_found, &main)
            } else if t.is_rename(m) {
                rename_rows(&crate::peek::sanitize(text), width)
            } else if let Some(events) = m.crown.as_ref().and_then(|c| c.wake.as_deref()) {
                crate::rich::render_wake(events, width, theme, selected_found, |k| {
                    app.want_key(k);
                    app.key_ticket(k).is_none()
                })
            } else {
                let clean = crate::peek::reply_source(text);
                if clean.is_empty() {
                    Vec::new()
                } else if let Some(sel) = selected_found {
                    crate::rich::render_all_with_link(&clean, body_width, theme, newline, sel)
                } else {
                    crate::rich::render_all(&clean, body_width, theme, newline)
                }
            };
            let cause = cause_row(theme, m, width, selected_found);
            let prompt = m.by_person();
            body.into_iter()
                .enumerate()
                .map(|(r, mut line)| {
                    if words.is_none() {
                        ink_message(theme, m, &mut line);
                    }
                    if !prompt {
                        return guttered(line);
                    }
                    persons_row(theme, line, r == 0, body_width + GUTTER.len())
                })
                .chain(cause.map(guttered))
                .collect()
        })
    }

    /// Message `m` as the document has it, from its rows and links in
    /// `entry`: its head, its words, what stands under a hand's, and the
    /// blank under it all. With it the words of the lit hand's answer
    /// (`Composed::lit_tail`), where `m` is that hand.
    fn piece(
        &self,
        m: &crate::transcript::Message,
        entry: &crate::app::PageMessage,
        selected: Option<crate::app::LinkAt>,
        lit: Option<&mesimon_core::person_hand::OpenHand>,
        now: u64,
        of: Option<crate::app::PieceOf>,
    ) -> (crate::app::Piece, Option<Rc<Vec<String>>>) {
        let Laying { app, rec, t, width, .. } = *self;
        let theme = &app.theme;
        let laid = &entry.laid[0];
        let hand = t.person_hand(m);
        let fold = hand.and_then(|h| self.fold(h));
        let is_page_stop =
            |j: usize| fold.zip(entry.places.get(j)).is_none_or(|(fold, at)| at.is_page_stop(fold));
        // The selected link's message is laid out again with the mark on
        // it, as the dialog does; the mark never enters the cache.
        let source = selected
            .filter(|(key, _)| *key == m.key)
            .and_then(|(_, j)| entry.links.get(j).filter(|_| is_page_stop(j)))
            .map(|(found, _)| found);
        let (head, head_keys) = crate::rich::with_marking(|| {
            message_head(
                theme,
                t.kind,
                m,
                width,
                now,
                hand.and_then(|h| h.closed.as_deref()),
                self.asker(m),
                source,
            )
        });
        let lit = lit.filter(|l| hand.is_some_and(|h| h.id == l.id && h.ms == l.at_ms));
        let mut rows: Vec<Line<'static>> = Vec::with_capacity(laid.rows.len() + 2);
        if let Some(l) = lit {
            rows.push(answers::lit_head(app, l, width + GUTTER.len()));
        } else if let Some(h) = hand.filter(|h| self.picked.as_deref() == Some(h.id.as_str())) {
            rows.push(picked_row(theme, dismiss_hint(app, rec.ticket, &h.id, head)));
        } else {
            rows.push(guttered(head));
        }
        RowMeets::Head.on(&mut rows[0]);
        // A typed ask's why-only link is the reader's (T-1786); the rest keep
        // main's ordinals.
        let stops = entry.links.iter().enumerate().filter(|(j, _)| is_page_stop(*j));
        let mut links: Vec<crate::app::PageLink> = stops
            .map(|(j, (_, link))| crate::app::PageLink {
                row: laid.link_rows.get(j).copied().flatten().map_or(0, |r| 1 + r),
                at: (m.key, j),
                link: link.clone(),
                scope_ticket: entry.link_scopes.get(j).copied().flatten(),
                muted: false,
            })
            .collect();
        let keys = match source {
            Some(sel) => {
                let (finished, marked) = self.rows(m, laid.at, Some(sel));
                rows.extend(finished);
                Rc::new(marked)
            }
            None => {
                rows.extend(laid.rows.iter().cloned());
                Rc::clone(&laid.keys)
            }
        };
        // A folded setup proposal's closing line (T-1573 S3).
        if let Some(words) = hand.and_then(|h| answers::change_trailer(app, &h.id)) {
            let words = Span::styled(words, theme.dim1());
            rows.push(hand_words::chrome(Line::from(vec![Span::raw(GUTTER), words])));
        }
        if let Some(l) = lit {
            // Its rows wear the bar; an open hand's rows join them at draw
            // time (`answers::splice`).
            answers::lit_body(app, l, &mut rows[1..]);
        } else if hand.is_some_and(|h| waits_on_agent(app, &h.id)) {
            fade_rows(theme, &mut rows);
        }
        // What the person answered, apart from what was asked (T-1633).
        let mut tail = None;
        if let Some(h) = hand.filter(|h| !answers::hides_answer(app, &h.id)) {
            let answered =
                answer_rows(app, rec.ticket, &h.id, width, &mut rows, lit.is_some(), now);
            tail = lit.map(|_| answers::tail_words(&answered));
            rows.extend(answered);
        }
        // An earlier occurrence of a renewed ask leads to the latest one.
        if let Some(id) = hand.and_then(|h| h.latest.as_ref()) {
            let at = (m.key, entry.links.len());
            links.push(crate::app::PageLink {
                row: rows.len(),
                at,
                link: answers::latest_link(id),
                scope_ticket: None,
                muted: false,
            });
            rows.push(answers::latest_row(theme, selected == Some(at)));
        }
        rows.push(Line::default());
        let head_keys = (!head_keys.is_empty()).then(|| Rc::new(head_keys));
        (crate::app::Piece { rows: Rc::new(rows), links, head_keys, keys, of }, tail)
    }

    /// The messages whose rows the next window can show, laid out: around
    /// the reader's place, the hand they are on, the foot (whose words the
    /// live pane's are read against) and whatever the last window wanted.
    fn lay_in_reach(&self, cache: &mut crate::app::PageMessages, key: u64) {
        let messages = self.t.messages();
        let pager = &self.app.preview;
        let mut anchors = self.app.page_wants.take();
        if let Some(c) = self.app.page_composed.borrow().get(&self.rec.id) {
            let head = |id: &Option<String>| {
                let id = id.as_deref()?;
                c.heads.iter().find(|(h, _)| h == id).map(|(_, run)| run.start)
            };
            let window = pager.request.get().filter(|(k, _)| *k == key).map(|(_, at)| at);
            let rows = [window, head(&self.picked), head(&self.reading)];
            anchors.extend(rows.into_iter().flatten().filter_map(|row| Some(c.place(row)?.0)));
        }
        // The window and one more on each side (`want_loose`), wherever in it
        // the anchor stands.
        let window = pager.drawn_rows(key).map_or(0, |rows| rows.len()).max(WINDOW_ROWS);
        let side = 2 * window + 10;
        let mut reach = |among: &mut dyn Iterator<Item = &crate::transcript::Message>, rows| {
            let mut laid = 0;
            for m in among {
                if laid >= rows {
                    break;
                }
                self.hold(cache, m, true);
                laid += cache[&(self.rec.id, m.key)].laid[0].rows.len() + 2;
            }
        };
        reach(&mut messages.iter().rev(), side.max(SAID_ROWS));
        if anchors.is_empty() {
            return;
        }
        for (i, _) in messages.iter().enumerate().filter(|(_, m)| anchors.contains(&m.key)) {
            reach(&mut messages[i..].iter(), side);
            reach(&mut messages[..i].iter().rev(), side);
        }
    }
}

/// The wall clock a conversation's times are read against.
fn wall_ms() -> u64 {
    #[cfg(test)]
    if let Some(ms) = WALL_MS.get() {
        return ms;
    }
    mesimon_core::clock::now_ms()
}

#[cfg(test)]
thread_local! {
    /// The clock a test reads the conversation's times against.
    pub(super) static WALL_MS: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// The least rows a window is taken to have.
const WINDOW_ROWS: usize = 40;

/// The page at rest lays out a slice of the messages that stand in the
/// conversation at another width (T-2073), the newest first, and books the
/// next frame for the rest. Nothing on screen depends on them, so input that
/// is already waiting goes first (T-2153).
pub(super) fn lay_ahead(app: &App) {
    let Some(rec) = app.preview_session().filter(|_| !app.fast_frames()) else { return };
    let next = || {
        let mut composed = app.page_composed.borrow_mut();
        let c = composed.get_mut(&rec.id).filter(|c| c.loose_left > 0)?;
        c.loose_left -= 1;
        if c.loose_left == 0 {
            c.stamp = 0;
        }
        let i = c.loose[c.loose_left];
        Some((i, c.starts[i].0))
    };
    let left = || app.page_composed.borrow().get(&rec.id).map(|c| (c.width, c.loose_left));
    let Some((width, 1..)) = left() else { return };
    if app.input_waiting() {
        return crate::frame_clock::after_ms(1);
    }
    let Some(laying) = Laying::new(app, rec, width) else { return };
    let since = std::time::Instant::now();
    while since.elapsed() < app.page_ahead {
        let Some((i, key)) = next() else { break };
        if let Some(m) = laying.t.messages().get(i).filter(|m| m.key == key) {
            laying.hold(&mut app.page_messages.borrow_mut(), m, true);
        }
    }
    crate::frame_clock::after_ms(1);
}

/// The window drew `visible` rows of the document under `key`: the messages
/// that stand in at another width are wanted (T-2073), there and a window
/// to each side, so a page turn counts the rows it will show.
fn want_loose(app: &App, key: Option<u64>, visible: &std::ops::Range<usize>) {
    let Some(key) = key else { return };
    let mut composed = app.page_composed.borrow_mut();
    let shown = |c: &&mut crate::app::Composed| c.doc.key == key && !c.loose.is_empty();
    let Some(c) = composed.values_mut().find(shown) else { return };
    let wanted: Vec<_> = loose_in(app, c, visible, visible.len()).map(|i| c.starts[i].0).collect();
    if !wanted.is_empty() {
        c.stamp = 0;
        app.page_wants.borrow_mut().extend(wanted);
    }
}

/// Whether any of `rows` of the document under `key`, or of the `beside`
/// to each side of them, stand in at another width.
pub(crate) fn holds_loose(
    app: &App,
    key: u64,
    rows: &std::ops::Range<usize>,
    beside: usize,
) -> bool {
    let composed = app.page_composed.borrow();
    let mut shown = composed.values().filter(|c| c.doc.key == key && !c.loose.is_empty());
    shown.any(|c| loose_in(app, c, rows, beside).next().is_some())
}

/// The messages of `c` that stand in at another width, by their place in
/// it, among `rows` of the document as drawn and the `beside` to each side.
fn loose_in<'a>(
    app: &App,
    c: &'a crate::app::Composed,
    rows: &std::ops::Range<usize>,
    beside: usize,
) -> impl Iterator<Item = usize> + 'a {
    // The open hand's rows push the conversation's down.
    let sp = app.answers.spliced.get().filter(|sp| sp.key == c.doc.key);
    let own = |row: usize| match sp {
        Some(sp) if row >= sp.at + sp.inserted => row - sp.inserted + sp.removed,
        Some(sp) => row.min(sp.at),
        None => row,
    };
    let (from, to) = (own(rows.start).saturating_sub(beside), own(rows.end) + beside);
    let first = c.starts.partition_point(|(_, start)| *start <= from).saturating_sub(1);
    let end = c.starts.partition_point(|(_, start)| *start < to);
    c.loose.iter().copied().filter(move |i| (first..end).contains(i))
}

/// The conversation's messages, laid out: `conversation` without the
/// thinking block. `None` while no message is held.
fn conversation_body(
    app: &App,
    rec: &mesimon_core::board::SessionRecord,
    width: usize,
) -> Option<(u64, Rc<Rows>)> {
    if width < 8 {
        return None;
    }
    let laying = Laying::new(app, rec, width)?;
    let t = laying.t;
    let messages = t.messages();
    let first = messages.first()?;
    let theme = &app.theme;
    let flavor = theme.flavor;
    // The pager's key: the session — steady while messages land at the end
    // and while the transcript's earlier pages land at the top, so a page
    // back into the conversation is neither thrown to its foot nor
    // restarted (T-1143: a long conversation's earlier pages land one by
    // one for seconds after the page opens).
    let key = conversation_key(rec.id);
    let owner = app.page_link_owner();
    let selected = app
        .page_link
        .borrow()
        .as_ref()
        .filter(|(of, _)| Some(*of) == owner && *of == rec.id)
        .map(|(_, at)| *at);
    // The draw cache's key: everything a row depends on, and the minute,
    // for the heads' clocks.
    let now = wall_ms();
    let last = messages.last().map(|m| (m.key, t.text(m).len(), m.steps));
    let picked = laying.picked.clone();
    let lit = app.lit_hand().cloned();
    let folds: Vec<_> = t.person_hands().iter().map(|h| laying.fold(h)).collect();
    let stamp = crate::text::hash64((
        (key, &folds, t.generation()),
        laying.prompt_width,
        messages.len(),
        last,
        t.hand(),
        t.person_hands(),
        &picked,
        answers::lit_stamp(app, picked.as_deref()),
        app.board.ticket(rec.ticket).map(|t| {
            t.open_hands.iter().map(|h| (h.id.as_str(), h.status.as_str())).collect::<Vec<_>>()
        }),
        t.acts_stamp(),
        // A proposal's closing line names where it is applied (T-1573 S3).
        {
            let mut e: Vec<&String> = app.proposals.elsewhere.iter().collect();
            e.sort();
            e
        },
        now / 60_000,
    ));
    // Laid out already for all of that: as it is (the session's own
    // entry, so a note read in between evicts nothing).
    if let Some(c) = app.page_composed.borrow().get(&rec.id) {
        if c.pending.is_none()
            && c.stamp == stamp
            && c.width == width
            && c.flavor == flavor
            && c.selected == selected
        {
            *app.page_doc.borrow_mut() = Some(c.doc.clone());
            if !c.lit_tail.is_empty() {
                app.answers.tail.replace(Rc::clone(&c.lit_tail));
            }
            return Some((key, Rc::clone(&c.rows)));
        }
    }
    // What a message's row of the document depends on besides the message,
    // while nothing about the messages moved: the pieces of the last layout
    // that are kept are right as they stand (T-2092).
    let minute = now / 60_000;
    let epoch = crate::text::hash64((
        (t.generation(), t.revision(), minute),
        (width, laying.prompt_width),
        crate::transcript::session_word(rec),
    ));
    let (last_pieces, last_starts, same) = match app.page_composed.borrow().get(&rec.id) {
        Some(c) if c.width == width && c.flavor == flavor => {
            (Rc::clone(&c.pieces), Rc::clone(&c.starts), c.epoch == Some(epoch))
        }
        _ => (Rc::default(), Rc::default(), false),
    };
    let mut last = last_starts.iter().zip(last_pieces.iter()).peekable();
    let picking = app.page_pr_pick_waits(rec.id);
    let mut rows = Rows::default();
    let mut links: Vec<crate::app::PageLink> = Vec::new();
    let mut tables: Vec<Rc<Vec<crate::rich::MarkedLink>>> = Vec::new();
    let mut row_table: Vec<u32> = Vec::new();
    let mut heads: Vec<(String, std::ops::Range<usize>)> = Vec::new();
    let mut starts: Vec<((u64, usize), usize)> = Vec::with_capacity(messages.len());
    let mut pieces: Vec<Rc<crate::app::Piece>> = Vec::with_capacity(messages.len());
    let mut focus: Option<std::ops::Range<usize>> = None;
    let mut lit_tail = Rc::new(Vec::new());
    let mut cache = app.page_messages.borrow_mut();
    laying.lay_in_reach(&mut cache, key);
    let mut loose = Vec::new();
    let mut selected = selected;
    for (i, m) in messages.iter().enumerate() {
        // Its piece in the last layout: messages keep their order, and what
        // landed since stands among them.
        let had = match last.clone().take(8).position(|((k, _), _)| *k == m.key) {
            Some(n) => last.nth(n).map(|(_, piece)| piece),
            None => None,
        };
        let hand = t.person_hand(m);
        let on_link = |at: Option<crate::app::LinkAt>| at.is_some_and(|(of, _)| of == m.key);
        // The hand the person is on, and the lit one, are drawn from more
        // than `hand_says`: made again each time.
        let on_hand =
            hand.is_some_and(|h| laying.on(h) || lit.as_ref().is_some_and(|l| l.id == h.id));
        let own = !on_hand && !on_link(selected) && picking != Some(m.key);
        let unasked = own && same && m.hand.is_none();
        let kept = had.filter(|piece| unasked && piece.of.as_ref().is_some_and(|of| of.fits));
        let piece = match kept {
            Some(piece) => Rc::clone(piece),
            None => {
                let mut fits = laying.hold(&mut cache, m, hand.is_some_and(|h| laying.on(h)));
                if selected.is_none() && picking == Some(m.key) {
                    let links = Rc::clone(&cache[&(rec.id, m.key)].links);
                    selected = app.restore_page_pr_pick(rec.id, m.key, &links);
                }
                if !fits && on_link(selected) {
                    fits = laying.hold(&mut cache, m, true);
                }
                if !fits {
                    loose.push(i);
                }
                let entry = &cache[&(rec.id, m.key)];
                let of = own.then(|| crate::app::PieceOf {
                    body: crate::app::Same(Rc::clone(&entry.laid[0].rows)),
                    links: crate::app::Same(Rc::clone(&entry.links)),
                    ms: m.ms,
                    steps: m.steps,
                    tools: m.tools.clone(),
                    minute,
                    hand: laying.hand_says(m, now),
                    fits,
                });
                match had.filter(|piece| of.is_some() && piece.of == of) {
                    Some(piece) => Rc::clone(piece),
                    None => {
                        let lit = lit.as_ref();
                        let (piece, tail) = laying.piece(m, entry, selected, lit, now, of);
                        if let Some(tail) = tail {
                            lit_tail = tail;
                        }
                        Rc::new(piece)
                    }
                }
            }
        };
        let start = rows.len();
        starts.push((m.key, start));
        // Past its last row, the blank under it.
        let end = start + piece.rows.len() - 1;
        if let Some(h) = hand {
            heads.push((h.id.clone(), start..end));
            if picked.as_deref() == Some(h.id.as_str()) {
                focus = Some(start..end);
            }
        }
        // Each message's ticket marks name places in its own table, kept
        // as it is: the document notes which table each row reads, and the
        // window gathers the rows it shows into one (T-1576).
        row_table.push(match &piece.head_keys {
            Some(keys) => {
                tables.push(Rc::clone(keys));
                tables.len() as u32 - 1
            }
            None => NO_TABLE,
        });
        row_table.resize(end, tables.len() as u32);
        row_table.push(NO_TABLE);
        tables.push(Rc::clone(&piece.keys));
        links.extend(piece.links.iter().map(|l| {
            let mut l = l.clone();
            l.row += start;
            l
        }));
        rows.push(Rc::clone(&piece.rows));
        pieces.push(piece);
    }
    // The last blank is the document's end, not a row to page to.
    rows.pop();
    row_table.pop();
    // The open hand the person is on (phase 1) stands out: its head and
    // every wrapped word keep the needs-you ink, and the rest of the
    // conversation, other asks included, is muted, still readable, its
    // links too (T-1595).
    if let Some(focus) = focus {
        mute_links(&focus, &mut links);
        if lit.is_none() {
            rows.dim_outside(&focus);
        }
    }
    let rows = Rc::new(rows);
    let doc = crate::app::PageDoc {
        key,
        links: Rc::new(links),
        first: first.key,
        tables: Rc::new(tables),
        row_table: Rc::new(row_table),
    };
    *app.page_doc.borrow_mut() = Some(doc.clone());
    let layout = crate::app::Composed {
        stamp,
        width,
        flavor,
        selected,
        rows: Rc::clone(&rows),
        doc,
        heads: Rc::new(heads),
        starts: Rc::new(starts),
        pieces: Rc::new(pieces),
        epoch: Some(epoch),
        lit_tail: Rc::clone(&lit_tail),
        pending: None,
        loose_left: loose.len(),
        loose,
    };
    let mut composed = app.page_composed.borrow_mut();
    // The hand drawn alone while this conversation was read (T-1837)
    // stands for its message here: the reader's place in it, a page turn
    // included, is kept on that message.
    let stood_in = composed.get(&rec.id).and_then(|old| Some((old, old.pending.as_deref()?))).map(
        |(old, hand)| {
            let mine = layout.heads.iter().find(|(h, _)| h == hand).map(|(_, run)| run.start);
            let message = mine.and_then(|row| layout.place(row)).map(|(m, _)| m);
            crate::app::Composed {
                starts: Rc::new(
                    old.starts
                        .iter()
                        .filter_map(|(k, at)| {
                            let k = if crate::app::is_pending_hand_key(*k) { message? } else { *k };
                            Some((k, *at))
                        })
                        .collect(),
                ),
                stamp: old.stamp,
                width: old.width,
                flavor: old.flavor,
                selected: old.selected,
                rows: Rc::clone(&old.rows),
                pieces: Rc::default(),
                epoch: None,
                doc: old.doc.clone(),
                heads: Rc::clone(&old.heads),
                lit_tail: Rc::clone(&old.lit_tail),
                pending: None,
                loose: Vec::new(),
                loose_left: 0,
            }
        },
    );
    if let Some(old) = stood_in.as_ref().or_else(|| composed.get(&rec.id)) {
        // Earlier pages and board actions can land anywhere among messages
        // already drawn. Only growth at the foot uses the arrival animation.
        if old.width == width && !layout.starts.starts_with(&old.starts) {
            app.page_arrive.borrow_mut().history_changed(
                key,
                layout.doc.first,
                (app.now)(),
                |row| layout.restored_row(old, row),
            );
            layout.restore_window(old, &app.preview);
            // Where the hands read this visit were left moves with it.
            for (of, at, _) in app.visit_reads.borrow_mut().values_mut() {
                if *of == key {
                    *at = layout.restored_row(old, *at).unwrap_or(*at);
                }
            }
        } else if old.width != width {
            // Wrapped again: the words the window began on stay on its top
            // row (T-2029).
            layout.rewrap_window(old, &app.preview);
        }
    }
    composed.insert(rec.id, layout);
    if !lit_tail.is_empty() {
        app.answers.tail.replace(lit_tail);
    }
    Some((key, rows))
}

/// The last response operation for this occurrence of the ask.
fn answered_hand<'a>(
    app: &'a App,
    ticket: ulid::Ulid,
    id: &str,
) -> Option<(&'a OpenHand, Vec<&'a HandResponse>)> {
    let t = app.board.ticket(ticket)?;
    let (base, at) = match id.split_once('@') {
        Some((b, ms)) => (b, ms.parse::<u64>().ok()),
        None => (id, None),
    };
    let (h, closed) = match t.open_hands.iter().find(|h| h.id == base) {
        Some(h) => (h, false),
        None => (&t.closed_hands.iter().rev().find(|c| c.hand.id == base)?.hand, true),
    };
    let revision = match at {
        Some(ms) => Some(h.history.iter().find(|o| o.at_ms == ms)?.revision),
        // Still the person's to answer: nothing of theirs stands under it.
        None if !closed
            && matches!(
                h.status,
                HandStatus::Unset | HandStatus::Open | HandStatus::UnsafeInput
            ) =>
        {
            return None
        }
        None => None,
    };
    let picked = latest_answer(h, revision);
    (!picked.is_empty()).then_some((h, picked))
}

/// The answer a hand draws: what answered `revision`, or with none its
/// latest one, and of that only the last operation's responses. Copying
/// a hand opened to read takes the same (T-1931).
pub(crate) fn latest_answer(h: &OpenHand, revision: Option<u64>) -> Vec<&HandResponse> {
    // The hand itself shows only what answered its latest revision: what
    // answered an earlier one is that occurrence's, drawn under it.
    let mut picked: Vec<_> = h
        .responses
        .iter()
        .filter(|r| match revision {
            Some(v) => r.revision == v,
            None => !h.history.iter().any(|o| o.revision == r.revision),
        })
        .collect();
    if let Some(last) = picked.last().map(|r| r.operation) {
        picked.retain(|r| r.operation == last);
    }
    picked
}

/// Join the ask's gutter to the response header. Body and note keep their
/// existing indentation so wrapped lines align with the label.
fn answer_rows(
    app: &App,
    ticket: ulid::Ulid,
    id: &str,
    width: usize,
    ask: &mut [Line<'static>],
    lit: bool,
    now: u64,
) -> Vec<Line<'static>> {
    let Some((h, responses)) = answered_hand(app, ticket, id) else { return Vec::new() };
    let theme = &app.theme;
    let connector = answers::connector(app, h, ask, lit);
    let who = app.asker_word(h);
    let lead = "  ";
    let inset = |words: Span<'static>, meets: Option<RowMeets>| {
        let spans = vec![Span::raw(GUTTER), Span::raw(lead), words];
        crate::rich::met(spans, meets.or(Some(RowMeets::Inset)))
    };
    let mut out = Vec::new();
    for r in responses {
        let label = match r.kind.as_str() {
            "clarify" => format!("Your question for {who}"),
            "done" => "Your report".to_string(),
            "acknowledge" => "You acknowledged it".to_string(),
            // A setup proposal's Apply and Reject (T-1573 S3): the words are
            // what its crown is told.
            "applied" => "You approved it".to_string(),
            "rejected" => "You rejected it".to_string(),
            "undone" => "You undid it".to_string(),
            _ => "Your answer".to_string(),
        };
        let time = super::transcript::when(Some(r.sent_ms.unwrap_or(r.queued_ms)), now);
        let mut header = connector.to_vec();
        header.push(Span::styled(label, theme.dim1().add_modifier(Modifier::BOLD)));
        header.push(Span::styled(format!("  {time}"), theme.dim2()));
        out.push(hand_words::chrome(Line::from(header)));
        let room = width.saturating_sub(lead.width()).max(8);
        for para in crate::image_paste::unpack(&r.text).0.split('\n') {
            let clean = mesimon_core::text::scrub_cells(para, true);
            for (w, meets) in crate::rich::wrap_met(&clean, room) {
                let words = Span::styled(w, theme.base().add_modifier(Modifier::BOLD));
                out.push(inset(words, meets));
            }
        }
        if let Some(n) = &r.note {
            let clean = mesimon_core::text::scrub_cells(&crate::image_paste::unpack(n).0, true);
            for (w, meets) in crate::rich::wrap_met(&format!("Note: {clean}"), room) {
                let words = Span::styled(w, theme.dim1());
                out.push(inset(words, meets));
            }
        }
    }
    out
}

/// Whether the open hand `id` waits on its agent, not the person (T-1633).
fn waits_on_agent(app: &App, id: &str) -> bool {
    app.open_hand(id).is_some_and(|h| !app.hand_needs_you(h))
}

/// Rows drawn in the needs-you ink, faded (T-1633): a hand that needs no
/// one never wears the one saturated colour.
fn fade_rows(theme: &crate::theme::Theme, rows: &mut [Line<'static>]) {
    let faded = theme.attn_faded().fg;
    for row in rows {
        for span in &mut row.spans {
            if span.style.fg == Some(theme.attn) {
                span.style.fg = faded;
            }
        }
    }
}

/// The key that dismisses the selected hand, as its head says it
/// (T-1962): `X` in the base ink, its word quiet.
pub(super) fn dismiss_key(theme: &crate::theme::Theme) -> [Span<'static>; 2] {
    [
        Span::styled("X", Style::default().fg(theme.rest.base).add_modifier(Modifier::BOLD)),
        Span::styled(" dismiss", theme.dim2()),
    ]
}

/// The selected hand's head with the key that dismisses it, where `X`
/// does (a decided proposal, T-1962), after its time: `X dismiss`, inside
/// the head's own row, ahead of the steps that sit at its right.
fn dismiss_hint(app: &App, ticket: ulid::Ulid, id: &str, head: Line<'static>) -> Line<'static> {
    let theme = &app.theme;
    if !app.ticket_hand(ticket, id).is_some_and(|h| app.x_dismisses(ticket, h)) {
        return head;
    }
    let [key, word] = dismiss_key(theme);
    let hint = [Span::raw("  "), key, word];
    let need = 2 + "X dismiss".width();
    let mut spans = head.spans;
    // The gap before the steps gives its cells up; a head with none grows.
    let at = spans.iter().position(|s| !s.content.is_empty() && s.content.trim().is_empty());
    match at {
        Some(i) if spans[i].content.width() > need => {
            let rest = spans[i].content.width() - need;
            spans[i] = Span::raw(" ".repeat(rest));
            spans.splice(i..i, hint);
        }
        _ => {
            let at = at.unwrap_or(spans.len());
            spans.splice(at..at, hint);
        }
    }
    Line::from(spans)
}

/// A selected hand's head (phase 1): the page's geometric mark in the
/// gutter, `›`, where the person's prompt mark stands on theirs.
fn picked_row(theme: &crate::theme::Theme, head: Line<'static>) -> Line<'static> {
    let mut spans = vec![Span::styled("› ", Style::default().fg(theme.rest.base))];
    // Who raised it and "raised a hand" carry the crest (`ui::pick`, the
    // person: the heading moves, the question stays readable); the hand's
    // mark before them, the time and the key after them stay still.
    for span in head.spans {
        let words = span.content.find("raised a hand").and_then(|_| {
            let (mark, rest) = span.content.split_once(' ')?;
            Some((format!("{mark} "), rest.to_string()))
        });
        match words {
            Some((mark, rest)) => {
                spans.push(Span::styled(mark, span.style));
                spans.push(Span::styled(rest, crate::rich::questioned(span.style)));
            }
            None => spans.push(span),
        }
    }
    Line::from(spans)
}

/// A conversation's hands for the person with no transcript to place them
/// in (phase 1): each its head and its words, raise order, the selected
/// one marked; and the rows the selected one takes among them. Empty when
/// the conversation raised none.
struct HandLayout {
    rows: Vec<Line<'static>>,
    span: Option<std::ops::Range<usize>>,
    links: Vec<crate::app::PageLink>,
    keys: Vec<crate::rich::MarkedLink>,
    /// Each hand's rows, by its id, the open hand's own not in yet.
    heads: Vec<(String, std::ops::Range<usize>)>,
}

/// The pager key of a session's hands drawn with no conversation.
fn hands_key(session: uuid::Uuid) -> u64 {
    crate::text::hash64((9u8, session))
}

fn hand_blocks_picked(
    app: &App,
    rec: &mesimon_core::board::SessionRecord,
    width: usize,
    room: usize,
    splice_key: u64,
) -> HandLayout {
    let own = crate::transcript::session_word(rec);
    let hands = standalone_hands(app, rec);
    let named: Vec<_> =
        hands.hands.into_iter().zip(hands.askers).map(|(h, a)| (h, a.word(own))).collect();
    let named = this_round(app, rec.ticket, named);
    hand_rows(app, rec.ticket, &open_first(named, width, room), width, splice_key)
}

/// With no conversation to place them in, the hands of the round still
/// standing (T-1650): a closed hand that was closed before the oldest open
/// one went up (with none open, before the newest went up) is an earlier
/// round's, and a long-lived ticket's days of them would fill the zone over
/// the ask it is waiting on. Open hands stay, and so does every row of this
/// visit's list (a hand lowered here stays faded until the person leaves).
fn this_round(
    app: &App,
    ticket: ulid::Ulid,
    hands: Vec<(crate::transcript::PersonHand, Option<&'static str>)>,
) -> Vec<(crate::transcript::PersonHand, Option<&'static str>)> {
    let Some(t) = app.board.ticket(ticket) else { return hands };
    let start = hands
        .iter()
        .filter(|(h, _)| h.up())
        .map(|(h, _)| h.ms)
        .min()
        .or_else(|| hands.iter().map(|(h, _)| h.ms).max());
    let Some(start) = start else { return hands };
    let visit: Vec<String> = app.visit_hands(ticket).into_iter().map(|h| h.id).collect();
    // A renewed ask's earlier words go with the ask they were renewed into.
    let ask = |h: &crate::transcript::PersonHand| h.latest.clone().unwrap_or_else(|| h.id.clone());
    let closed_ms =
        |id: &str| t.closed_hands.iter().filter(|c| c.hand.id == id).map(|c| c.closed_ms).max();
    hands
        .into_iter()
        .filter(|(h, _)| {
            let id = ask(h);
            h.up()
                || visit.contains(&id)
                || t.open_hands.iter().any(|o| o.id == id)
                || closed_ms(&id).is_none_or(|ms| ms >= start)
        })
        .collect()
}

/// The ticket's hands no conversation on its rail holds (phase 1), drawn
/// as `hand_blocks` draws a conversation's: the page still shows what its
/// lower key acts on.
fn unheld_blocks(app: &App, ticket: ulid::Ulid, width: usize, room: usize) -> Vec<Line<'static>> {
    let layout = unheld_blocks_picked(app, ticket, width, room);
    if layout.rows.is_empty() {
        return Vec::new();
    }
    let key = crate::text::hash64((10u8, ticket));
    bind_hand_view(app, key, layout, room, false)
}

fn unheld_blocks_picked(app: &App, ticket: ulid::Ulid, width: usize, room: usize) -> HandLayout {
    let hands = crate::transcript::unheld_hands(&app.board, ticket);
    let named: Vec<_> =
        hands.hands.into_iter().zip(hands.askers).map(|(h, a)| (h, a.word(""))).collect();
    let named = this_round(app, ticket, named);
    hand_rows(app, ticket, &open_first(named, width, room), width, 0)
}

/// The rows a narrow page keeps under its rail for the selected hand's
/// preview (phase 1): its heading, and the raise with a line around it.
const NARROW_PREVIEW_ROWS: u16 = 6;

/// A typed hand's parts where this computer cannot show its detail
/// (T-1884): its row says so in place of `+ detail ∙ enter more`.
fn gone_parts(app: &App, h: &crate::transcript::PersonHand) -> Option<crate::transcript::AskParts> {
    let p = h.parts.as_ref().filter(|p| p.detail > 0)?;
    let gone = app.detail_gone(app.ticket_page()?, &h.id)?;
    Some(crate::transcript::AskParts { gone: Some(gone), ..p.clone() })
}

/// The rail rows a hand row needs to be drawn with its section: a blank,
/// the NEEDS YOU heading, a blank and the row.
const RAIL_HAND_MIN: u16 = 4;

/// The narrow page's preview of one hand row (phase 1), in `room` rows: the
/// `PREVIEW` heading, then its asker's conversation around the raise, or
/// that hand alone where no conversation of its asker's survives. Through
/// the page's pager, so `{ }` reads it to its end and `X` moves nothing.
fn narrow_hand_preview(
    app: &App,
    ticket: ulid::Ulid,
    hand: &crate::app::VisitHand,
    width: usize,
    room: usize,
) -> (Vec<Line<'static>>, usize) {
    if room < 3 {
        return (Vec::new(), 0);
    }
    let mut out = narrow_heading(&app.theme, room);
    // Let a growing answer note borrow the heading gap before it pushes
    // the other choices off the short page. Detail and proposals own their windows.
    if out.len() == 2
        && app.sheet_hand().is_some_and(|(s, h)| {
            s.note_edit.is_some()
                && s.change.is_none()
                && !answers::whole_open(s, h)
                && answers::sheet_lines(app, &s.id, width) + 3 > room - out.len()
        })
    {
        out.pop();
    }
    let heading_gap = out.len() == 2;
    let budget = room - out.len();
    app.answers.room.set(budget);
    let asker = app.hand_asker(ticket, hand);
    let shown = match asker.and_then(|rec| conversation(app, rec, width).map(|doc| (rec, doc))) {
        Some((rec, (key, rows))) => {
            let viewport = HandViewport {
                total: rows.len(),
                height: room,
                bottom_aligned: false,
                heading_gap,
            };
            let hand_window = reveal_hand(app, ticket, key, budget, true, Some(viewport), |id| {
                hand_run(app, rec.id, id)
            });
            let budget = hand_window.map_or(budget, |w| w.budget);
            out.resize(out.len() + hand_window.map_or(0, |w| w.pad), Line::default());
            let room = TranscriptRoom { budget, heading_gap, tail_row: false };
            transcript_window(app, rec, key, &rows, room, &mut out).0
        }
        // Its asker's conversation on its way (T-1837): the hand alone
        // under the conversation's key, laid as the conversation is, so
        // the reveal's pin carries over.
        None => match asker.filter(|rec| app.page_conversation_due(rec)) {
            Some(rec) => {
                let key = conversation_key(rec.id);
                let rows = due_hand_rows(app, ticket, hand, rec, width, key);
                let viewport = HandViewport {
                    total: rows.len(),
                    height: room,
                    bottom_aligned: false,
                    heading_gap,
                };
                let hand_window =
                    reveal_hand(app, ticket, key, budget, true, Some(viewport), |_| {
                        Some(0..rows.len())
                    });
                let budget = hand_window.map_or(budget, |w| w.budget);
                out.resize(out.len() + hand_window.map_or(0, |w| w.pad), Line::default());
                let room = TranscriptRoom { budget, heading_gap, tail_row: false };
                transcript_window(app, rec, key, &rows, room, &mut out).0
            }
            None => {
                let key = crate::text::hash64((ticket, "hand", &hand.id));
                let rows = alone_rows(app, ticket, hand, asker, width, key);
                reveal_hand(app, ticket, key, budget, true, None, |_| Some(0..rows.len()));
                window(app, Some(key), &rows, budget, width + GUTTER.len(), false)
            }
        },
    };
    let heading = out.len();
    out.extend(shown);
    (out, heading)
}

/// The narrow preview's `PREVIEW` heading, and the blank under it where
/// `room` has one.
fn narrow_heading(theme: &crate::theme::Theme, room: usize) -> Vec<Line<'static>> {
    let mut out =
        vec![Line::from(Span::styled(" PREVIEW", theme.dim1().add_modifier(Modifier::BOLD)))];
    if room >= 6 {
        out.push(Line::default());
    }
    out
}

/// The narrow page's reading of a session reached by scrolling an ask's
/// conversation (phase 1): `narrow_hand_preview`'s heading and window on
/// the same document, so the move lands where it was asked, with nothing
/// revealed or pinned.
fn narrow_reading_preview(
    app: &App,
    rec: &mesimon_core::board::SessionRecord,
    width: usize,
    room: usize,
) -> (Vec<Line<'static>>, usize) {
    if room < 3 {
        return (Vec::new(), 0);
    }
    let mut out = narrow_heading(&app.theme, room);
    let budget = room - out.len();
    let Some((key, rows)) = conversation(app, rec, width) else {
        return (out, room - budget);
    };
    let room = TranscriptRoom { budget, heading_gap: room >= 6, tail_row: false };
    let (shown, _) = transcript_window(app, rec, key, &rows, room, &mut out);
    let heading = out.len();
    out.extend(shown);
    (out, heading)
}

/// A hand with no conversation of its asker's to place it in (phase 1):
/// its head and words, and, where the board has no record of who asked,
/// a line that says so. Never another session's words.
fn alone_layout(
    app: &App,
    ticket: ulid::Ulid,
    hand: &crate::app::VisitHand,
    asker: Option<&mesimon_core::board::SessionRecord>,
    width: usize,
) -> HandLayout {
    let held = match asker {
        Some(rec) => crate::transcript::hands_for(&app.board, rec),
        None => crate::transcript::unheld_hands(&app.board, ticket),
    };
    let own = asker.map_or("", crate::transcript::session_word);
    let mut one: Vec<_> = held
        .hands
        .into_iter()
        .zip(held.askers)
        .filter(|(h, _)| h.id == hand.id)
        .map(|(h, a)| (h, a.word(own)))
        .collect();
    if one.is_empty() {
        let open =
            app.board.ticket(ticket).and_then(|t| t.open_hands.iter().find(|h| h.id == hand.id));
        one.push((
            match open {
                Some(h) => crate::transcript::PersonHand::of(h, None),
                None => crate::transcript::PersonHand {
                    waiting: false,
                    id: hand.id.clone(),
                    ms: 0,
                    reason: hand.reason.clone(),
                    closed: None,
                    typed: false,
                    latest: None,
                    parts: None,
                },
            },
            None,
        ));
    }
    let mut layout = hand_rows(app, ticket, &one, width, 0);
    if asker.is_none() {
        layout.rows.push(Line::default());
        layout.rows.push(Line::from(vec![
            Span::raw(GUTTER),
            Span::styled(
                "The session that asked this is no longer on this board.",
                app.theme.dim2(),
            ),
        ]));
    }
    layout
}

/// The pager key of `session`'s conversation on the page (`conversation`).
fn conversation_key(session: uuid::Uuid) -> u64 {
    crate::text::hash64((8u8, session))
}

/// A hand whose asker's conversation is still being read (T-1837): its
/// rows as `alone_rows` lays them, bound as the document under the
/// conversation's `key`, and laid down as that conversation's composed
/// layout, one message keyed by the hand (`pending_hand_key`). The
/// conversation that lands takes the reader's place, a page turn included,
/// from it (`conversation_body`). Its links are none: a pick and Enter on a
/// link wait for the conversation, whose links they are.
fn due_hand_rows(
    app: &App,
    ticket: ulid::Ulid,
    hand: &crate::app::VisitHand,
    asker: &mesimon_core::board::SessionRecord,
    width: usize,
    key: u64,
) -> Vec<Line<'static>> {
    let message = crate::app::pending_hand_key(&hand.id);
    let mut layout = alone_layout(app, ticket, hand, Some(asker), width);
    layout.links.clear();
    let rows = bind_layout(app, key, layout);
    let doc = app.page_doc.borrow().clone().expect("bound above");
    app.page_composed.borrow_mut().insert(
        asker.id,
        crate::app::Composed {
            stamp: 0,
            width,
            flavor: app.theme.flavor,
            selected: None,
            rows: Rc::new(rows.clone().into()),
            doc,
            heads: Rc::new(vec![(hand.id.clone(), 0..rows.len())]),
            starts: Rc::new(vec![(message, 0)]),
            pieces: Rc::default(),
            epoch: None,
            lit_tail: Rc::default(),
            pending: Some(hand.id.clone()),
            loose: Vec::new(),
            loose_left: 0,
        },
    );
    rows
}

/// `alone_layout`'s rows as the document drawn under pager `key`.
fn alone_rows(
    app: &App,
    ticket: ulid::Ulid,
    hand: &crate::app::VisitHand,
    asker: Option<&mesimon_core::board::SessionRecord>,
    width: usize,
    key: u64,
) -> Vec<Line<'static>> {
    bind_layout(app, key, alone_layout(app, ticket, hand, asker, width))
}

/// A hand layout's rows as the document drawn under pager `key`: its links,
/// and its keys as the one table every row reads.
fn bind_layout(app: &App, key: u64, layout: HandLayout) -> Vec<Line<'static>> {
    if app.page_full() {
        app.full_page.laid.replace(Some((key, layout.heads)));
    }
    *app.page_doc.borrow_mut() = Some(crate::app::PageDoc {
        key,
        links: Rc::new(layout.links),
        first: (0, 0),
        tables: Rc::new(vec![Rc::new(layout.keys)]),
        row_table: Rc::new(vec![0; layout.rows.len()]),
    });
    layout.rows
}

/// Where `room` rows cannot hold them all (phase 1), open hands come before
/// closed ones: the oldest closures give up their rows first, and a closed
/// row never takes an open hand's place. Raise order is kept.
fn open_first(
    mut hands: Vec<(crate::transcript::PersonHand, Option<&'static str>)>,
    width: usize,
    room: usize,
) -> Vec<(crate::transcript::PersonHand, Option<&'static str>)> {
    // A head, its words, and the blank row between two hands.
    // A typed ask is its reason until the person is on it (T-1786).
    let rows_of = |h: &crate::transcript::PersonHand| {
        let words = h.parts.as_ref().map_or(h.reason.as_str(), |p| p.reason.as_str());
        2 + crate::peek::wrap(words, width.max(8), usize::MAX).len()
    };
    let mut total: usize = hands.iter().map(|(h, _)| rows_of(h)).sum();
    while total > room.saturating_add(1) {
        let Some(at) = hands.iter().position(|(h, _)| !h.up()) else { break };
        total -= rows_of(&hands[at].0);
        hands.remove(at);
    }
    hands
}

/// The words a hand's head names its asker by: its agent's kind, or no
/// agent at all where none is recorded (a legacy hand with no author).
pub(super) fn asker_words(word: Option<&str>) -> &str {
    word.filter(|w| !w.is_empty()).unwrap_or("an agent")
}

/// How much of hand `h`'s words the page lays (T-1786), `None` for a hand
/// of words alone: the reason alone (D3) unless the person is `on` it, the
/// selected or lit hand or the hand row they read; then the `why` rows its
/// room leaves under its head, reason, link, hint and open sheet (D1).
fn hand_fold(
    app: &App,
    h: &crate::transcript::PersonHand,
    on: bool,
    width: usize,
    main: hand_words::Main,
) -> Option<hand_words::Fold> {
    let parts = h.parts.as_ref()?;
    let full = app.page_full();
    if !on || h.id.is_empty() {
        return Some(if full { hand_words::Fold::Words } else { hand_words::Fold::Reason });
    }
    // Open with its detail, or folding back (T-1884): the why whole, its
    // detail scrolling under the head where the room is short. Its sheet's
    // rows are laid at most once for both questions.
    let laid = std::cell::OnceCell::new();
    let below = || *laid.get_or_init(|| answers::sheet_lines(app, &h.id, width));
    if answers::opens_whole(app, &h.id, below)
        || app.hand_folding().is_some_and(|(id, _)| id == h.id)
    {
        return Some(hand_words::Fold::Whole);
    }
    let open = app.sheet_hand().is_some_and(|(s, _)| s.id == h.id);
    // Full screen the hand is read where it stands, whole (T-2029); open
    // there, its words give way only to its own answer rows.
    if full && !open {
        return Some(hand_words::Fold::Open(usize::MAX));
    }
    let most = if full { usize::MAX } else { hand_words::WHY_ROWS };
    let fixed = hand_words::fixed_rows(parts, main);
    let rows = hand_words::fit(app.answers.room.get(), fixed, below(), most);
    Some(if open { hand_words::Fold::Sheet(rows) } else { hand_words::Fold::Open(rows) })
}

/// Hands for the person, each its head (`word` names its asker, `None`
/// for nobody recorded) and its words, in the order given, the selected
/// one marked; and the rows the selected one takes.
fn hand_rows(
    app: &App,
    ticket: ulid::Ulid,
    hands: &[(crate::transcript::PersonHand, Option<&'static str>)],
    width: usize,
    splice_key: u64,
) -> HandLayout {
    let theme = &app.theme;
    // An answered ask under the cursor this visit is lit too (T-1661).
    let picked =
        app.selected_hand(ticket).or_else(|| app.lit_answered().map(|c| c.hand.id.as_str()));
    // The rows the page keeps in view: the hand it is reading, lowered or
    // not; the `›` stays the open hand `X` would lower.
    let reading = app.reading_hand(ticket).or_else(|| picked.map(str::to_string));
    let lit_hand = app.lit_hand();
    let owner = app.page_link_owner();
    let selected_link =
        app.page_link.borrow().as_ref().filter(|(of, _)| Some(*of) == owner).map(|(_, at)| *at);
    let now = mesimon_core::clock::now_ms();
    let mut rows: Vec<Line<'static>> = Vec::new();
    let mut doc_links: Vec<crate::app::PageLink> = Vec::new();
    let mut span = None;
    let mut focus: Option<std::ops::Range<usize>> = None;
    // Each hand's run by its id: the open hand's rows go under its own
    // (T-1884).
    let mut heads: Vec<(String, std::ops::Range<usize>)> = Vec::new();
    let (splice, keys) = crate::rich::with_marking(|| {
        for (idx, (h, word)) in hands.iter().enumerate() {
            if !rows.is_empty() {
                rows.push(Line::default());
            }
            let start = rows.len();
            let raise = if h.waiting {
                crate::transcript::Raise::Waiting
            } else if h.up() {
                crate::transcript::Raise::Board
            } else {
                crate::transcript::Raise::Down
            };
            let mark = if h.up() { '!' } else { crate::glyphs::lowered_mark(theme.glyph_tier()) };
            // A hand waiting on its agent after the person's question back
            // needs no one: faded, as lowered rows are (T-1633).
            let ink = if waits_on_agent(app, &h.id) {
                theme.attn_faded()
            } else {
                hand_ink(theme, raise)
            };
            let mut time = super::transcript::when(Some(h.ms), now);
            if let Some(clause) = &h.closed {
                time = format!("{time} ∙ {clause}");
            }
            let who = if h.waiting {
                format!(
                    "{} {} waiting for crown",
                    crate::glyphs::bolt(theme.glyph_tier()),
                    asker_words(*word)
                )
            } else {
                format!("{mark} {} raised a hand", asker_words(*word))
            };
            let head = Line::from(vec![
                Span::styled(who, ink.add_modifier(Modifier::BOLD)),
                Span::styled(format!("  {time}"), theme.dim2()),
            ]);
            let selected = !h.id.is_empty() && picked == Some(h.id.as_str());
            let on = selected || reading.as_deref() == Some(h.id.as_str());
            let lit =
                lit_hand.filter(|o| o.id == h.id && (selected || answers::folded(app, &o.id)));
            if let Some(l) = lit {
                rows.push(answers::lit_head(app, l, width + GUTTER.len()));
            } else if selected {
                rows.push(picked_row(theme, dismiss_hint(app, ticket, &h.id, head)));
            } else {
                rows.push(guttered(head));
            }
            RowMeets::Head.on(&mut rows[start]);
            let clean = crate::peek::sanitize(&h.reason);
            let found = app.page_links(ticket, &clean);
            // A typed ask's reason and link line as any hand's, its `why`
            // folded between them in the body's ink (T-1786).
            let plain = |line: &str| crate::peek::wrap(line, width.max(8), usize::MAX);
            let fold = hand_fold(app, h, on, width, &|line: &str| {
                plain(line).into_iter().map(Line::from).collect()
            });
            let gone = gone_parts(app, h);
            let typed = fold.zip(gone.as_ref().or(h.parts.as_ref()));
            let places = typed.map_or_else(Vec::new, |(_, parts)| {
                let sources = found.iter().map(|(source, _)| source);
                hand_words::link_places(parts, sources, crate::peek::sanitize)
            });
            let is_page_stop = |j: usize| {
                typed.zip(places.get(j)).is_none_or(|((fold, _), at)| at.is_page_stop(fold))
            };
            let sel_source = selected_link
                .filter(|(k, _)| *k == (0, idx))
                .and_then(|(_, j)| found.get(j).filter(|_| is_page_stop(j)))
                .map(|(f, _)| f);
            let body_at = rows.len();
            // A typed ask's question, reason and link are a line each
            // (T-1607); with its sheet open it folds to the question.
            // Drawn words cross the cell scrub, as the links found in them did.
            let line = |line: &str| -> Vec<Line<'static>> {
                crate::rich::wrap_met(&crate::peek::sanitize(line), width.max(8))
                    .into_iter()
                    .map(|(row, meets)| {
                        crate::rich::met(
                            crate::rich::style_plain_links(&row, ink, sel_source),
                            meets,
                        )
                    })
                    .collect()
            };
            let words = match typed {
                Some((fold, parts)) => {
                    hand_words::lay(parts, width.max(8), theme, fold, sel_source, &line)
                }
                None => {
                    let words = h.reason.clone();
                    words.split(if h.typed { '\n' } else { '\u{0}' }).flat_map(line).collect()
                }
            };
            let mut body_lines: Vec<Line<'static>> = words
                .into_iter()
                .map(|mut l| {
                    l.spans.insert(0, Span::raw(GUTTER));
                    l
                })
                .collect();
            // A folded setup proposal's closing line (T-1573 S3).
            if let Some(words) = answers::change_trailer(app, &h.id) {
                let words = Span::styled(words, theme.dim1());
                body_lines.push(hand_words::chrome(Line::from(vec![Span::raw(GUTTER), words])));
            }
            if let Some(l) = lit {
                answers::lit_body(app, l, &mut body_lines);
            }
            for (j, (source, link)) in found.iter().enumerate() {
                // A typed ask's why-only link is the reader's (T-1786); the
                // rest keep main's ordinals.
                if !is_page_stop(j) {
                    continue;
                }
                let r = row_of(&body_lines, &source.spelling());
                doc_links.push(crate::app::PageLink {
                    row: body_at + r,
                    at: ((0, idx), j),
                    link: link.clone(),
                    scope_ticket: None,
                    muted: false,
                });
            }
            rows.extend(body_lines);
            // What the person answered, apart from what was asked (T-1633).
            if !answers::hides_answer(app, &h.id) {
                let answered =
                    answer_rows(app, ticket, &h.id, width, &mut rows[start..], lit.is_some(), now);
                if lit.is_some() {
                    app.answers.tail.replace(answers::tail_words(&answered));
                }
                rows.extend(answered);
            }
            if let Some(id) = &h.latest {
                let at = ((0, idx), found.len());
                doc_links.push(crate::app::PageLink {
                    row: rows.len(),
                    at,
                    link: answers::latest_link(id),
                    scope_ticket: None,
                    muted: false,
                });
                rows.push(answers::latest_row(theme, selected_link == Some(at)));
            }
            if !h.id.is_empty() && reading.as_deref() == Some(h.id.as_str()) {
                span = Some(start..rows.len());
            }
            if selected {
                focus = Some(start..rows.len());
            }
            heads.push((h.id.clone(), start..rows.len()));
        }
        // Standalone hands (including Tab) share one table for why and detail.
        answers::splice(app, splice_key, &rows, &heads, width)
    });
    // The open hand the person is on stands out; the others are muted,
    // their links too (T-1595).
    let lit = lit_hand.is_some();
    // The open hand's rows, spliced under its words (T-1633).
    if let Some((run, sp)) = splice {
        let delta =
            |r: usize| if r >= sp.at + sp.removed { r - sp.removed + sp.inserted } else { r };
        rows.splice(sp.cut(), run);
        #[cfg(test)]
        app.answers.spliced_doc.borrow_mut().insert(splice_key, rows.clone().into());
        doc_links.retain(|l| !(sp.at..sp.at + sp.removed).contains(&l.row));
        for l in &mut doc_links {
            l.row = delta(l.row);
        }
        let grow = |r: std::ops::Range<usize>| r.start..delta(r.end).max(sp.at + sp.inserted);
        span = span.map(grow);
        focus = focus.map(grow);
    }
    if let Some(focus) = focus {
        mute_outside(&focus, &mut rows, &mut doc_links, lit);
    }
    HandLayout { rows, span, links: doc_links, keys, heads }
}

/// The links outside `focus` muted.
fn mute_links(focus: &std::ops::Range<usize>, links: &mut [crate::app::PageLink]) {
    for l in links {
        l.muted = !focus.contains(&l.row);
    }
}

/// The rows and links outside `focus` muted (T-1595): the links always, the
/// rows dimmed unless a hand is lit, whose page recedes as it is drawn
/// (`answers::overlay`).
fn mute_outside(
    focus: &std::ops::Range<usize>,
    rows: &mut [Line<'static>],
    links: &mut [crate::app::PageLink],
    lit: bool,
) {
    mute_links(focus, links);
    if lit {
        return;
    }
    for (i, row) in rows.iter_mut().enumerate() {
        if !focus.contains(&i) {
            for span in &mut row.spans {
                span.style = span.style.add_modifier(Modifier::DIM);
            }
        }
    }
}

fn bind_hand_view(
    app: &App,
    key: u64,
    mut layout: HandLayout,
    room: usize,
    foot: bool,
) -> Vec<Line<'static>> {
    let top_cut = keep_in_view(&mut layout.rows, layout.span.clone(), room, foot);
    let mut shown = layout.rows;
    let max_len = shown.len().min(room);
    shown.truncate(max_len);
    if app.page_full() {
        let heads = layout.heads.into_iter().filter(|(_, at)| at.start >= top_cut);
        let heads = heads.map(|(id, at)| (id, at.start - top_cut..at.end - top_cut)).collect();
        app.full_page.laid.replace(Some((key, heads)));
    }
    let links: Vec<crate::app::PageLink> = layout
        .links
        .into_iter()
        .filter_map(|mut l| {
            let row = l.row.checked_sub(top_cut)?;
            (row < shown.len()).then(|| {
                l.row = row;
                l
            })
        })
        .collect();
    let row_table = vec![0; shown.len()];
    let mut gathered = crate::rich::Gathered::default();
    for line in &mut shown {
        gathered.remap(line, 0, &layout.keys);
    }
    let _ = app.preview.window(Some(key), shown.len(), shown.len().max(1), false);
    *app.page_doc.borrow_mut() = Some(crate::app::PageDoc {
        key,
        links: Rc::new(links),
        first: (0, 0),
        tables: Rc::new(vec![Rc::new(layout.keys)]),
        row_table: Rc::new(row_table),
    });
    *app.page_shown_keys.borrow_mut() = Some((key, Rc::new(gathered.keys)));
    shown
}

/// A hand's rows in its asker's laid-out conversation (phase 1): its head
/// to the foot of the person's answer under it.
fn hand_run(app: &App, session: uuid::Uuid, id: &str) -> Option<std::ops::Range<usize>> {
    if let Some((_, laid)) = app.full_page.laid.borrow().as_ref() {
        return laid.iter().find(|(h, _)| h == id).map(|(_, at)| at.clone());
    }
    let composed = app.page_composed.borrow();
    composed.get(&session)?.heads.iter().find(|(h, _)| h == id).map(|(_, at)| at.clone())
}

struct HandViewport {
    total: usize,
    /// Room before a live capture takes its share of the preview.
    height: usize,
    bottom_aligned: bool,
    heading_gap: bool,
}

#[derive(Clone, Copy)]
struct HandWindow {
    pad: usize,
    budget: usize,
}

/// The page is reading the cursor's hand (phase 1), open or lowered, in
/// the document drawn under pager `key`: the frame says so (`read_at`, what
/// leaving the row keeps), and a row first landed on moves the window to
/// its head, with what led up to it above (`at`: its head to the foot of
/// the answer under it). Once its head is laid out; until then the landing
/// waits. For the selected hand in a conversation, the window can leave blank
/// rows above or below the text to hold the hand's screen position.
fn reveal_hand(
    app: &App,
    ticket: ulid::Ulid,
    key: u64,
    budget: usize,
    narrow: bool,
    viewport: Option<HandViewport>,
    at: impl FnOnce(&str) -> Option<std::ops::Range<usize>>,
) -> Option<HandWindow> {
    let id = app.reading_hand(ticket)?;
    let run = at(&id);
    let width = app.page_width.get();
    // Where a reveal puts the head in a window of `budget` rows: two rows
    // down on the narrow page (none on a tiny one), a third down on the wide.
    let lead = if narrow {
        if budget >= 4 {
            2
        } else {
            0
        }
    } else {
        budget.saturating_sub(1) / 3
    };
    *app.read_at.borrow_mut() = Some((id.clone(), key, width));
    // The reader's own move lets the pinned raise go, and the place the
    // page would have returned them to (T-1633).
    if app.preview.moved.take() {
        app.hand_pin.borrow_mut().take();
        app.return_to.borrow_mut().take();
        app.return_dropped.set(true);
    }
    // Held in the hands that stood in for the conversation, full screen, and
    // now in it, or the other way (T-2029): held there too.
    let strayed = |p: &HandPin| p.id == id && p.key != key;
    if app.page_full() && app.hand_pin.borrow().as_ref().is_some_and(strayed) {
        app.hand_reveal.set(true);
    }
    if app.hand_reveal.get() {
        // Back on a lowered row read this visit, at the width it was read:
        // where the reader left it.
        if let Some((k, offset, w)) = app.hand_restore.take() {
            if k == key && w == width {
                app.hand_reveal.set(false);
                app.hand_pin.borrow_mut().take();
                app.preview.request.set(Some((key, offset)));
                return None;
            }
        }
        let head = run.as_ref()?.start;
        app.hand_reveal.set(false);
        // The hand standing alone for its conversation (T-1837) has nothing
        // over it yet: its row is the reveal's, whatever lands above.
        let hold =
            app.page_composed.borrow().values().any(|c| c.doc.key == key && c.pending.is_some());
        let lead = if hold { lead } else { lead.min(head) };
        *app.hand_pin.borrow_mut() =
            Some(HandPin { key, id: id.clone(), lead, placement: None, hold });
    }
    let mut pin = app.hand_pin.borrow_mut();
    let pin = pin.as_mut().filter(|pin| pin.key == key && pin.id == id)?;
    let run = run?;
    let head = run.start;
    // Keep the open hand or the answered hand and its reply together.
    // After a resize the reveal lead is limited by the current window.
    let spliced = app.answers.spliced.get().filter(|sp| sp.key == key);
    let end = spliced.map_or(run.end, |sp| run.end.max(sp.head + sp.run));
    let mut start = head.saturating_sub(pin.lead.min(lead));
    if end > start + budget {
        start = end.saturating_sub(budget).min(spliced.map_or(head, |sp| sp.head));
    }
    let Some(viewport) = viewport else {
        pin.placement = None;
        app.preview.request.set(Some((key, start)));
        return None;
    };
    let run = end - head;
    let gap = usize::from(viewport.heading_gap);
    // Express the pin relative to the heading, so taking its gap back
    // can show an extra earlier row without moving the hand.
    let (preferred_row, row) = match &pin.placement {
        Some(p)
            if p.width == width
                && (app.page_full()
                    || p.height == viewport.height
                        && p.bottom_aligned == viewport.bottom_aligned) =>
        {
            // A shorter hand can use the rows it freed to return toward its
            // reveal position. Extra room from the live pane alone leaves the
            // eye where it was, so a transcript flush cannot bounce the hand.
            (p.preferred_row, p.preferred_row.min(p.row + p.run.saturating_sub(run)))
        }
        _ if pin.hold => {
            let row = gap + pin.lead.min(lead);
            (row, row)
        }
        _ => {
            let offset = start.min(viewport.total.saturating_sub(budget));
            let pad =
                if viewport.bottom_aligned { budget.saturating_sub(viewport.total) } else { 0 };
            let row = gap + pad + head.saturating_sub(offset);
            (row, row)
        }
    };
    let row = row.min((budget + gap).saturating_sub(run));
    let start = if gap > 0 && head > 0 && row <= head {
        head.saturating_sub(row).max(1)
    } else {
        head.saturating_sub(row.saturating_sub(gap))
    };
    let reclaimed = usize::from(gap > 0 && start > 0);
    let pad = if pin.hold {
        // Whatever the window starts on and whether it took the heading's
        // gap back, the head lands on the row it was revealed on.
        (row + reclaimed).saturating_sub(gap + head.saturating_sub(start))
    } else if viewport.bottom_aligned {
        row.saturating_sub(head + gap)
    } else {
        0
    };
    let row = gap - reclaimed + pad + head.saturating_sub(start);
    pin.placement = Some(HandPlacement {
        preferred_row,
        row,
        run,
        width,
        height: viewport.height,
        bottom_aligned: viewport.bottom_aligned,
    });
    let mut budget = budget.saturating_sub(pad);
    // If new history arrived above the hand, the anchored window may end
    // with blank rows. Keep those out of the pager's clamp.
    if start > 0 {
        budget = budget.min(viewport.total.saturating_sub(start + reclaimed));
    }
    app.preview.request.set(Some((key, start)));
    Some(HandWindow { pad, budget })
}

/// The page's one rule for the selected hand (phase 1): whatever shares
/// the space, its head and words are inside the visible window, and the
/// window moves with the selection. `rows` are drawn in `room` rows, from
/// the top, or from the foot where `foot` (a zone that rests on its last
/// rows); `span` is where the selected hand sits among them.
fn in_view(
    mut rows: Vec<Line<'static>>,
    span: Option<std::ops::Range<usize>>,
    room: usize,
    foot: bool,
) -> Vec<Line<'static>> {
    keep_in_view(&mut rows, span, room, foot);
    rows
}

/// `in_view` in place: the rows cut from the top.
fn keep_in_view(
    rows: &mut Vec<Line<'static>>,
    span: Option<std::ops::Range<usize>>,
    room: usize,
    foot: bool,
) -> usize {
    let Some(span) = span else { return 0 };
    if foot {
        // The last `room` rows show: end the rows where the hand is in them.
        if rows.len() > room && span.start < rows.len() - room {
            rows.truncate((span.start + room).min(rows.len()).max(span.end));
        }
        0
    } else if span.end > room {
        let cut = (span.end - room).min(span.start);
        rows.drain(..cut);
        cut
    } else {
        0
    }
}

/// A conversation's hands as `hand_blocks` draws them: the person's, and
/// the crown's marks (the worker's, a helper's) where this session raised
/// one, raise order, each with who asked it.
fn standalone_hands(
    app: &App,
    rec: &mesimon_core::board::SessionRecord,
) -> crate::transcript::BoardHands {
    let mut hands = crate::transcript::hands_for(&app.board, rec);
    let marks = app.board.ticket(rec.ticket).into_iter();
    let marks: Vec<_> = marks.flat_map(|t| t.raised.iter().chain(&t.helper_hands)).collect();
    let newest = crate::transcript::orphans_holder(&app.board, rec.ticket);
    let asker_here = |by: &str| {
        app.board
            .sessions
            .iter()
            .any(|s| s.ticket == rec.ticket && mesimon_core::person_hand::is_author(by, s.id))
    };
    for r in marks.into_iter().filter(|r| {
        mesimon_core::person_hand::is_author(&r.by, rec.id)
            || (newest == Some(rec.id) && !asker_here(&r.by))
    }) {
        let mark = crate::transcript::PersonHand {
            waiting: app.board.crown_waits.quiet(rec.ticket, r),
            id: String::new(),
            ms: mesimon_core::board::stamp_secs(&r.at).unwrap_or(0) * 1000,
            reason: r.reason.clone(),
            closed: None,
            typed: false,
            latest: None,
            parts: None,
        };
        let order = crate::transcript::raise_order(&mark);
        let at = hands
            .hands
            .iter()
            .position(|h| crate::transcript::raise_order(h) > order)
            .unwrap_or(hands.hands.len());
        // The mark's asker as recorded: nobody where no author is recorded,
        // another agent on the board by its kind, else this seat.
        let asker = match crate::transcript::asker_of(&app.board, &r.by) {
            _ if r.by.is_empty() => crate::transcript::Asker::Unknown,
            other @ crate::transcript::Asker::Other(_)
                if !mesimon_core::person_hand::is_author(&r.by, rec.id) =>
            {
                other
            }
            _ => crate::transcript::Asker::Own,
        };
        hands.hands.insert(at, mark);
        hands.askers.insert(at, asker);
    }
    hands
}

/// Wrap both labeled titles as literal board text, preserving spaces and punctuation.
pub(super) fn rename_rows(clean: &str, width: usize) -> Vec<Line<'static>> {
    crate::text::AreaLayout::new(clean, width)
        .rows
        .into_iter()
        .map(|row| Line::raw(clean[row].to_owned()))
        .collect()
}

/// Who wrote a message, as its head says: a raised hand (T-1155) says
/// what it is behind the board's hand marks (`!` up, `¡` down), a notice
/// nobody. A crown act's sentence fits `room` cells by its title alone
/// (`fit_title`), so what was done and where stay on the row.
pub(super) fn who_word(
    theme: &crate::theme::Theme,
    m: &crate::transcript::Message,
    kind: SessionKind,
    asker: crate::transcript::Asker,
    room: usize,
) -> String {
    use mesimon_core::mesophon::RowKind;
    let agent = crate::transcript::agent_word(kind);
    if let Some(c) = &m.crown {
        let tier = theme.glyph_tier();
        let mark = if c.road { crate::glyphs::bolt(tier) } else { crate::glyphs::crown(tier) };
        let room = room.saturating_sub(mark.width() + 1);
        return format!("{mark} {}", fit_title(&c.head, &c.title, room));
    }
    match (m.hand, m.kind) {
        (Some(crate::transcript::Raise::Waiting), _) => format!(
            "{} {} waiting for crown",
            crate::glyphs::bolt(theme.glyph_tier()),
            asker_words(asker.word(agent))
        ),
        (Some(raise), _) => {
            let mark =
                if raise.up() { '!' } else { crate::glyphs::lowered_mark(theme.glyph_tier()) };
            // Another asker's hand in this conversation names its own.
            format!("{mark} {} raised a hand", asker_words(asker.word(agent)))
        }
        (_, RowKind::Prompt) => "you".into(),
        (_, RowKind::Thought) => format!("{agent} · thinking"),
        (_, RowKind::Notice) => String::new(),
        _ => agent.into(),
    }
}

/// `head` cut to `room` cells by shortening `title` inside it (T-1263): a
/// long title pushed the act's object (`to DONE`) and its time off the
/// row. The title keeps a few cells; what still does not fit is cut at the
/// end, as any row is.
pub(super) fn fit_title(head: &str, title: &str, room: usize) -> String {
    /// The least of a title a shortened head keeps, its marker included.
    const TITLE_FLOOR: usize = 12;
    let over = head.width().saturating_sub(room);
    let times = if over == 0 || title.is_empty() { 0 } else { head.matches(title).count() };
    if times == 0 {
        return truncate(head, room);
    }
    let keep = title.width().saturating_sub(over.div_ceil(times)).max(TITLE_FLOOR);
    truncate(&head.replace(title, &truncate(title, keep)), room)
}

/// A message head's ink: a hand's, the crown's tint for the crown's
/// (T-1162), the base ink for the person and the agent, a notice quiet.
pub(super) fn head_ink(theme: &crate::theme::Theme, m: &crate::transcript::Message) -> Style {
    use mesimon_core::mesophon::RowKind;
    match (m.hand, &m.crown, m.kind) {
        (Some(raise), _, _) => hand_ink(theme, raise).add_modifier(Modifier::BOLD),
        (None, Some(_), _) => theme.crown_text().add_modifier(Modifier::BOLD),
        (None, None, RowKind::Reply | RowKind::Prompt) => {
            Style::default().fg(theme.rest.base).add_modifier(Modifier::BOLD)
        }
        (None, None, RowKind::Thought) => theme.dim2(),
        (None, None, _) => theme.dim1(),
    }
}

/// The quiet line under a crown row saying what started the crown's turn
/// (T-1162), cut to the width with intact bare links marked.
pub(super) fn cause_row(
    theme: &crate::theme::Theme,
    m: &crate::transcript::Message,
    width: usize,
    selected: Option<&mesimon_core::links::Found>,
) -> Option<Line<'static>> {
    let cause = m.crown.as_ref()?.cause.as_deref()?;
    let clean = crate::peek::sanitize(cause);
    let mut spans = crate::rich::style_plain_links(&clean, theme.dim2(), selected);
    if super::spans_width(&spans) > width {
        clip_plain_spans(&mut spans, width.saturating_sub(1));
        spans.push(Span::styled("~", theme.dim2()));
    }
    Some(Line::from(spans))
}

/// Drop the facts line's cost clause (T-1894, T-2018), the spans in `clause`,
/// whole if the line does not fit `room`.
fn fit_clause(
    spans: &mut Vec<Span<'static>>,
    clause: &mut Option<std::ops::Range<usize>>,
    room: usize,
) {
    if super::spans_width(spans) > room {
        if let Some(range) = clause.take() {
            spans.drain(range);
        }
    }
}

fn clip_plain_spans(spans: &mut Vec<Span<'static>>, max_width: usize) {
    use unicode_segmentation::UnicodeSegmentation;
    let mut used = 0usize;
    let mut keep = 0usize;
    for span in spans.iter_mut() {
        let w = span.content.width();
        if used + w <= max_width {
            used += w;
            keep += 1;
            continue;
        }
        let rem = max_width.saturating_sub(used);
        let mut cut = String::new();
        let mut cw = 0usize;
        for g in span.content.graphemes(true) {
            let gw = g.width();
            if cw + gw > rem {
                break;
            }
            cut.push_str(g);
            cw += gw;
        }
        if span.style.underline_color.is_some() {
            let mut st = span.style.remove_modifier(Modifier::UNDERLINED);
            st.underline_color = None;
            span.style = st;
        }
        span.content = cut.into();
        if !span.content.is_empty() {
            keep += 1;
        }
        break;
    }
    spans.truncate(keep);
}

/// A raised hand's ink (T-1155), as the board's hand row inks one: the
/// needs-you colour while it is up, that colour faded once it is down.
pub(super) fn hand_ink(theme: &crate::theme::Theme, raise: crate::transcript::Raise) -> Style {
    if raise == crate::transcript::Raise::Waiting {
        theme.dim2()
    } else if raise.up() {
        theme.attn_text()
    } else {
        theme.attn_faded()
    }
}

/// A message's row in its own ink: a notice quiet, a raised hand's words
/// in the hand's (T-1155).
pub(super) fn ink_message(
    theme: &crate::theme::Theme,
    m: &crate::transcript::Message,
    line: &mut Line<'static>,
) {
    use mesimon_core::mesophon::RowKind;
    let ink = if let Some(raise) = m.hand {
        hand_ink(theme, raise)
    } else if matches!(m.kind, RowKind::Notice | RowKind::Thought) {
        Style::default().fg(theme.rest.dim2)
    } else {
        return;
    };
    for s in &mut line.spans {
        s.style = s.style.patch(ink);
    }
}

/// A message's first row in the zone's conversation: who, when, and at the
/// right the steps that followed it.
#[allow(clippy::too_many_arguments)]
pub(super) fn message_head(
    theme: &crate::theme::Theme,
    kind: SessionKind,
    m: &crate::transcript::Message,
    width: usize,
    now: u64,
    closed: Option<&str>,
    asker: crate::transcript::Asker,
    selected: Option<&mesimon_core::links::Found>,
) -> Line<'static> {
    let mut time = super::transcript::when(m.ms, now);
    // A closed hand for the person keeps its row (phase 1): who closed it
    // and when, after its own time.
    if let Some(clause) = closed {
        time = format!("{time} ∙ {clause}");
    }
    let who = who_word(theme, m, kind, asker, width.saturating_sub(time.width() + 2));
    let who_style = head_ink(theme, m);
    let steps = super::transcript::steps_word(m.steps, &m.tools);
    let mut head = Vec::new();
    if who.is_empty() {
        head.push(Span::styled(time, theme.dim2()));
    } else {
        let target_key = m.crown.as_ref().and_then(|c| c.target_key.as_deref());
        head.extend(crate::rich::style_target_key(&who, target_key, who_style, selected));
        head.push(Span::styled(format!("  {time}"), theme.dim2()));
    }
    let left = super::spans_width(&head);
    let steps = truncate(&steps, width.saturating_sub(left + 2));
    let gap = width.saturating_sub(left + steps.width());
    head.push(Span::raw(" ".repeat(gap)));
    head.push(Span::styled(steps, theme.dim3()));
    Line::from(head)
}

/// The row of `rows` a link's spelling is on: the first that holds its
/// text, or its first dozen characters where the wrap split it; the first
/// row when neither is found.
fn row_of(rows: &[Line<'static>], text: &str) -> usize {
    let text = mesimon_core::text::scrub_cells(text, true);
    let needle: String = text.chars().take(12).collect();
    let find = |needle: &str| {
        rows.iter().position(|line| {
            let row: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            row.contains(needle)
        })
    };
    find(&text).or_else(|| find(&needle)).unwrap_or(0)
}

/// Use the sampled ground under the pane's ink. Reverse-video selections
/// carry their own pair of colours.
fn pane_line(
    theme: &crate::theme::Theme,
    ground: &ScreenGround,
    shot: &live::Shot,
    row: &live::Row,
    keep: f64,
) -> Line<'static> {
    if live::is_page_rule(row) {
        return Line::from(Span::styled(row.text.clone(), ground.body_style(theme.dim2())));
    }
    let background = ground.body_rgb();
    let spans = row
        .runs
        .iter()
        .map(|(text, style)| {
            let mut style = *style;
            if !theme.has_colour() {
                style.fg = Some(Color::Reset);
                style.bg = Some(Color::Reset);
            } else if style.add_modifier.contains(Modifier::REVERSED) {
                style = style.fg(style.fg.unwrap_or(shot.fg)).bg(style.bg.unwrap_or(shot.bg));
            } else {
                let ink = ground.body_ink(theme, style.fg);
                style = style.fg(ink);
                if keep < 1.0 {
                    style = style.remove_modifier(Modifier::BOLD);
                    if theme.profile == crate::theme::Profile::TrueColor {
                        if let Some(((r, g, b), (br, bg, bb))) =
                            live::fixed_rgb(ink).zip(background)
                        {
                            style = style.fg(ground::mix(
                                Color::Rgb(r, g, b),
                                Color::Rgb(br, bg, bb),
                                keep,
                            ));
                            return Span::styled(text.clone(), ground.body_style(style));
                        }
                    }
                    style = style.add_modifier(Modifier::DIM);
                }
                style = ground.body_style(style);
            }
            Span::styled(text.clone(), style)
        })
        .collect::<Vec<_>>();
    Line::from(spans)
}

/// The sentences under the mark. The first says what the session will be, in
/// the state row's bullet-joined grammar; the second is mesimon's own
/// contract at the moment it is about to be kept — this road spawns with
/// `submit_prompt: false`, so the title is typed and the description stays
/// here, which is the whole difference from the composer's Shift+Enter; the
/// third stands only where the press would put a SECOND writer into a
/// checkout somebody is already working in, the hazard T-294 exists for and
/// the one line here that might change the answer.
fn seat_rows(app: &App, ticket: &mesimon_core::board::Ticket) -> Vec<String> {
    use mesimon_core::board::{AgentTools, ClaudeMode, WorkspaceStrategy};
    let mut clauses = vec![if !app.shared_checkout(ticket.id)
        && (ticket.workspace_strategy() == WorkspaceStrategy::Worktree
            || app.wt_item(ticket.id).is_some())
    {
        // The branch is on the state row already; naming it here would
        // be the only thing this clause could add, said twice.
        "in a worktree of its own".to_string()
    } else {
        "in the checkout".to_string()
    }];
    // What the ticket's column hands the session (T-117), and only where it
    // differs from what a spawn by hand would get: a column that changes
    // nothing has nothing to preview.
    // The tier a start would run (T-443), first: it decides the rest.
    if let Some(on) = app.seat_tier_clause(ticket.id) {
        clauses.insert(0, on);
    }
    let settings = app.board.column(&ticket.column).map(|c| &c.settings);
    let provider = app.tiers().start_provider(ticket.id);
    if provider == mesimon_core::board::AgentProvider::ClaudeCode {
        if let Some(m) = settings.map(|s| s.claude_mode).filter(|m| *m != ClaudeMode::Inherit) {
            clauses.push(format!("{} mode", m.word()));
        }
    } else if provider == mesimon_core::board::AgentProvider::Agy {
        if let Some(m) = settings.map(|s| s.agy_mode).filter(|m| !m.is_inherit()) {
            clauses.push(format!("agy {} mode", m.word()));
        }
    } else if let Some(settings) = settings {
        if !settings.codex_sandbox.is_inherit() {
            clauses.push(format!("{} sandbox", settings.codex_sandbox.word()));
        }
        if !settings.codex_approval.is_inherit() {
            clauses.push(format!("approvals {}", settings.codex_approval.word()));
        }
    }
    let tools = settings.map(|s| s.agent_tools).unwrap_or_default();
    if !app.board.mcp_tools || tools == AgentTools::Off {
        clauses.push("no mesimon tools".to_string());
    } else if tools != AgentTools::Full {
        clauses.push(format!("{} tools", tools.word()));
    }
    let mut rows = vec![format!("starts {}", clauses.join(" ∙ "))];
    if app.checkout_busy(ticket.id) {
        rows.push("another agent is already writing in this checkout".to_string());
    }
    rows
}

/// Which document the preview zone is showing, for the scroll to belong to:
/// the session, and for an agent the reply itself (a shell's pane is one
/// continuous stream, so new output does not make it a new document).
fn doc_key(session: uuid::Uuid, reply: Option<&str>) -> u64 {
    crate::text::hash64((session, reply))
}

/// The `!` terminal's document key (T-366): the ticket and its pane, with a
/// discriminant of its own so it collides with neither a session's nor a
/// note's.
fn terminal_key(pane: TailKey) -> u64 {
    crate::text::hash64((2u8, pane))
}

/// A pane's tail for the preview zone: which document it is (for the
/// scroll to belong to) and the lines, `None` while the first capture is
/// still on its way.
struct ShellView<'a> {
    key: u64,
    lines: Option<&'a [String]>,
}

/// A note's document key: the note and its revision, with a discriminant
/// so it can never collide with a session's.
fn note_key(meta: &NoteMeta) -> u64 {
    crate::text::hash64((1u8, meta.id, meta.rev))
}

/// A `CROWN.md` document key (T-1515): scope and revision, distinct from
/// sessions, terminals, and ticket notes.
fn crown_doc_key(meta: &mesimon_core::command::CrownDocMeta) -> u64 {
    crate::text::hash64((3u8, meta.scope, meta.rev))
}

/// The zone's markdown, rendered once per document, width and theme and
/// kept on `App::rich_cache`: `rich::render_all` parses and wraps the whole
/// reply, and the draw runs at 60 fps through a glide only to keep a
/// window of it. Keyed the way the page scroll is (`doc_key` / `note_key`).
/// `newline` is not in the cache key: it follows from the document (a
/// reply's is `Space`, a note's is its author's), and the key names that.
/// `text` is asked only on a miss.
pub(super) fn rendered<T: AsRef<str>>(
    app: &App,
    key: u64,
    width: usize,
    text: impl FnOnce() -> T,
    newline: Newline,
) -> Rc<Vec<Line<'static>>> {
    rendered_with_link(app, key, width, text, newline, None)
}

pub(super) fn rendered_with_link<T: AsRef<str>>(
    app: &App,
    key: u64,
    width: usize,
    text: impl FnOnce() -> T,
    newline: Newline,
    selected: Option<mesimon_core::links::Found>,
) -> Rc<Vec<Line<'static>>> {
    rendered_custom(app, key, width, selected, |sel| {
        let text = text();
        let src = text.as_ref();
        if src.is_empty() {
            return Vec::new();
        }
        match sel {
            Some(target) => {
                crate::rich::render_all_with_link(src, width, &app.theme, newline, target)
            }
            None => crate::rich::render_all(src, width, &app.theme, newline),
        }
    })
}

pub(super) fn rendered_custom(
    app: &App,
    key: u64,
    width: usize,
    selected: Option<mesimon_core::links::Found>,
    render: impl FnOnce(Option<&mesimon_core::links::Found>) -> Vec<Line<'static>>,
) -> Rc<Vec<Line<'static>>> {
    let flavor = app.theme.flavor;
    let mut slot = app.rich_cache.borrow_mut();
    if let Some(c) = slot.as_ref() {
        if c.key == key && c.width == width && c.flavor == flavor && c.selected == selected {
            return Rc::clone(&c.rows);
        }
    }
    let (rows_vec, marked) = crate::rich::with_marking(|| render(selected.as_ref()));
    let rows = Rc::new(rows_vec);
    let keys = Rc::new(marked);
    *slot = Some(RichCache { key, width, flavor, selected, rows: Rc::clone(&rows), keys });
    rows
}

/// A document's words on the page (T-1584): a note, the description,
/// `CROWN.md`, a lone reply. The tip's room is the zone from the window's
/// first row through its budget (a one-line note still has room for a box
/// under its key), with the page's own ticket hanging none.
fn doc_tip_area(
    app: &App,
    area: Rect,
    above: usize,
    budget: usize,
    keys: Rc<Vec<crate::rich::MarkedLink>>,
) {
    let y = area.y + above as u16;
    let height = (budget as u16).min(area.bottom().saturating_sub(y));
    let rect = Rect { x: area.x, y, width: area.width, height };
    app.tip_area.replace(Some(crate::ui::TipArea::of(rect, app.ticket_page(), keys)));
}

/// The keys the rows `rendered` last returned name by place (T-1576): read
/// right after it, while the one slot still holds them.
pub(super) fn rendered_keys(app: &App) -> Rc<Vec<crate::rich::MarkedLink>> {
    app.rich_cache.borrow().as_ref().map(|c| Rc::clone(&c.keys)).unwrap_or_default()
}

/// The keys the page's window names by place (T-1576), gathered from the
/// rows it shows (`window`), while the window on screen is that
/// document's: else none, so no mark reads another layout's table.
pub(super) fn page_keys(app: &App) -> Rc<Vec<crate::rich::MarkedLink>> {
    let view = app.preview.view.get().key;
    app.page_shown_keys
        .borrow()
        .as_ref()
        .filter(|(key, _)| Some(*key) == view)
        .map(|(_, keys)| Rc::clone(keys))
        .unwrap_or_default()
}

/// A document row no message's table is read for (a head, a blank).
const NO_TABLE: u32 = u32::MAX;

/// The zone's window onto `rows`: the preview pager's draw half
/// (`Pager::window` — the request, the clamp written back, the glide's
/// frame), then the rows from there. A window that stops short of the last
/// row ends in the `~` cut mark.
pub(super) fn window(
    app: &App,
    key: Option<u64>,
    rows: &impl DocRows,
    budget: usize,
    width: usize,
    follows_tail: bool,
) -> Vec<Line<'static>> {
    window_at(app, key, rows, budget, width, follows_tail).0
}

/// `window`, and the first row it drew.
pub(super) fn window_at(
    app: &App,
    key: Option<u64>,
    rows: &impl DocRows,
    budget: usize,
    width: usize,
    follows_tail: bool,
) -> (Vec<Line<'static>>, usize) {
    let total = rows.len();
    let at = app.preview.window(key, total, budget, follows_tail);
    app.preview_measured();
    let mut shown = shown_rows(app, key, rows, at..total.min(at + budget));
    if at + shown.len() < total {
        crate::rich::mark_cut(&mut shown, width, &app.theme);
    }
    (shown, at)
}

fn shown_rows(
    app: &App,
    key: Option<u64>,
    rows: &impl DocRows,
    visible: std::ops::Range<usize>,
) -> Vec<Line<'static>> {
    want_loose(app, key, &visible);
    let at = visible.start;
    let mut shown = rows.part(visible);
    // The page's conversation: the rows shown, and only they, gathered into
    // one table of the keys their ticket marks name (T-1576), held for the
    // tip with the document's key (`page_keys`).
    if let Some(doc) = app
        .page_doc
        .borrow()
        .as_ref()
        .filter(|d| Some(d.key) == key && d.row_table.len() >= rows.len())
    {
        let mut gathered = crate::rich::Gathered::default();
        for (i, line) in shown.iter_mut().enumerate() {
            let table = doc.row_table.get(at + i).copied().unwrap_or(NO_TABLE);
            let keys = doc.tables.get(table as usize).map_or(&[][..], |t| t.as_slice());
            gathered.remap(line, table as usize, keys);
        }
        *app.page_shown_keys.borrow_mut() = Some((doc.key, Rc::new(gathered.keys)));
    }
    shown
}

fn transcript_window(
    app: &App,
    rec: &mesimon_core::board::SessionRecord,
    key: u64,
    rows: &impl DocRows,
    room: TranscriptRoom,
    heading: &mut Vec<Line<'static>>,
) -> (Vec<Line<'static>>, usize) {
    let (first, end) = app.preview.transcript_window(key, rows.len(), room);
    app.preview_measured();
    if room.heading_gap && first > 0 {
        heading.pop();
    }
    let mut shown = shown_rows(app, Some(key), rows, first..end);
    let protected = app
        .reading_hand(rec.ticket)
        .or_else(|| app.lit_hand().map(|h| h.id.clone()))
        .and_then(|id| hand_run(app, rec.id, &id))
        .map(|mut run| {
            if let Some(sp) = app.answers.spliced.get().filter(|sp| sp.key == key) {
                run.end = run.end.max(sp.head + sp.run);
            }
            run
        });
    let walked = app.walk_in_window(key, first..end);
    let can_fade = |row| [&protected, &walked].into_iter().flatten().all(|run| !run.contains(&row));
    if first > 0 && can_fade(first) {
        if let Some(row) = shown.first_mut() {
            fade_transcript_row(&app.theme, row);
        }
    }
    if end < rows.len() && can_fade(end.saturating_sub(1)) && (first == 0 || end > first + 1) {
        if let Some(row) = shown.last_mut() {
            fade_transcript_row(&app.theme, row);
        }
    }
    // `h` `l` went to a message of the person's (T-2035): the rest of the
    // conversation steps back for a moment.
    if let Some((walked, k)) = walked.zip(app.walk_recess()) {
        for (_, line) in (first..).zip(&mut shown).filter(|(row, _)| !walked.contains(row)) {
            recede_transcript_row(&app.theme, line, k);
        }
        if let Some(ms) = app.walk_returns_in() {
            crate::frame_clock::after_ms(ms);
        }
    }
    (shown, first)
}

/// A conversation row `k` of the way back, as a page behind a dialog is.
fn recede_transcript_row(theme: &crate::theme::Theme, row: &mut Line<'static>, k: f32) {
    let ground = |bg: Option<Color>| {
        bg.map(|c| if Some(c) == theme.bg { c } else { theme.recede_ground_k(c, k) })
    };
    let ink = row.style.fg.unwrap_or(theme.rest.base);
    for span in &mut row.spans {
        span.style.fg = Some(theme.recede_by(span.style.fg.unwrap_or(ink), k));
        span.style.bg = ground(span.style.bg);
    }
    row.style.bg = ground(row.style.bg);
}

fn fade_transcript_row(theme: &crate::theme::Theme, row: &mut Line<'static>) {
    let ink = row.style.fg.unwrap_or(theme.rest.base);
    let ground = row.style.bg.or(theme.bg);
    // Keep grounds and underline marks intact so a painted prompt keeps
    // its surface and links keep their exact cells.
    for span in &mut row.spans {
        if span.content.trim().is_empty() {
            continue;
        }
        let fg = span.style.fg.unwrap_or(ink);
        let ground = span.style.bg.or(ground);
        let faded = match (fg, ground) {
            (Color::Rgb(..), Some(bg @ Color::Rgb(..))) => crate::theme::mix(fg, bg, 0.55),
            _ => theme.toward_ground(fg, 0.45),
        };
        // The quietest indexed ink can also be the prompt's ground.
        span.style.fg = Some(if ground == Some(faded) { fg } else { faded });
    }
}

/// The conversation's rows that are in so far (`arriving`).
fn upto(rows: &Rc<Rows>, n: usize) -> Rc<Rows> {
    if n < rows.len() {
        Rc::new(rows.first(n))
    } else {
        Rc::clone(rows)
    }
}

/// How many of the conversation's `total` rows to draw this frame (T-1601):
/// all of them, or, while rows that just landed come in line by line under
/// a reader who follows the foot, the ones in so far. Never while the reader
/// is elsewhere in it, on a hand, a picked link or a tip, or with motion
/// off. Books the next step's frame.
fn arriving(app: &App, key: u64, total: usize, width: usize) -> usize {
    let first = app.page_doc.borrow().as_ref().filter(|d| d.key == key).map_or((0, 0), |d| d.first);
    let follows = app.preview.request.get().is_none_or(|(k, _)| k != key);
    let eligible = follows
        && app.page_motion()
        && app.rail_hand().is_none()
        && app.page_link.borrow().is_none()
        && app.tip_rise.get().is_none();
    let now = (app.now)();
    let mut arrive = app.page_arrive.borrow_mut();
    let shown = arrive.visible(key, first, total, width, now, eligible);
    if let Some(ms) = arrive.next_in(now) {
        crate::frame_clock::after_ms(ms);
    }
    shown
}

/// The thinking block's words, when the window ends on them (T-1601): new
/// words cross over the old in place, then a slow crest crosses them, grey
/// on grey. Held across the turn's end, or with motion off, they are still.
/// agy's words never take the crest (T-1658): its pane already shows its
/// live thinking, and the file's copy lags it, so a crest there would mark
/// old words as live ones.
pub(super) fn block_words(
    app: &App,
    session: uuid::Uuid,
    key: u64,
    total: usize,
    line: &mut Line<'static>,
) {
    let Some((words, live)) = app
        .page_arrive
        .borrow()
        .drawn_block
        .as_ref()
        .filter(|(k, n, ..)| *k == key && *n == total)
        .map(|(_, _, words, live, _)| (words.clone(), *live))
    else {
        return;
    };
    let now = (app.now)();
    let motion = app.page_motion() && live;
    let slot = crate::text::hash64((session, "thinking"));
    let wipe = app.page_arrive.borrow_mut().wipe(slot, &words, now, motion);
    let crest = !app.page_transcripts.get(&session).is_some_and(|t| t.kind == SessionKind::Agy);
    if !motion || (wipe.is_none() && !crest) {
        return;
    }
    let theme = &app.theme;
    let ink = theme.rest.dim2;
    let mut spans = vec![Span::raw(GUTTER)];
    match wipe {
        Some((old, ms)) => {
            spans.extend(crate::arrive::wipe_spans(theme, &old, &words, ms, ink));
            crate::frame_clock::after_ms(crate::arrive::WIPE_STEP_MS);
        }
        None => super::shimmer_words(&mut spans, theme, &theme.rest, now, &words),
    }
    *line = Line::from(spans);
}

/// The jump pill over the conversation's foot (T-1174), Claude Code's own
/// (the author: "use same strategy as claude code does it"): while the
/// window `key` was drawn at stands above the conversation's foot, one
/// row of the person's raised ground, centred on the zone, saying how many
/// messages the agent has written since the reader left the foot (`App::
/// page_unseen`), or `Jump to bottom` while none, with the keyboard shortcut.
/// A narrow zone drops the key, then the arrow. Back at the foot, the mark goes.
fn foot_pill(
    app: &App,
    rec_id: uuid::Uuid,
    key: u64,
    revealed: usize,
    width: usize,
) -> Option<Line<'static>> {
    let messages = app.page_transcripts.get(&rec_id)?.messages();
    if app.preview.drawn_rows(key).is_none_or(|rows| rows.end >= revealed) {
        if app.page_unseen.get().is_some_and(|(k, _)| k == key) {
            app.page_unseen.set(None);
        }
        return None;
    }
    let newest = messages
        .iter()
        .rfind(|m| m.kind != mesimon_core::mesophon::RowKind::Thought)
        .or_else(|| messages.last())?
        .key;
    let mark = match app.page_unseen.get() {
        Some((k, mark)) if k == key => mark,
        _ => {
            app.page_unseen.set(Some((key, newest)));
            newest
        }
    };
    let n = unseen(messages, mark);
    let what = match n {
        0 => "Jump to bottom".to_string(),
        1 => "1 new message".to_string(),
        n => format!("{n} new messages"),
    };
    let arrow = glyphs::behind_mark(app.theme.glyph_tier());
    let (shortcut, _) =
        keymap::hint_for(keymap::Scope::Ticket, keymap::Verb::Foot, &app.frame_ctx())?;
    let words = [format!("{what} · {shortcut} {arrow}"), format!("{what} {arrow}")]
        .into_iter()
        .find(|w| w.width() + 2 <= width)
        .unwrap_or(what);
    Some(Line::from(Span::raw(format!(" {words} "))))
}

/// The agent's messages after `mark`, counted as Claude Code counts its
/// unseen ones: each run of the agent's words is one, and a run ends at
/// anything that is not them — the person's words, a notice, a tool call
/// (a reply with steps after it). The crown's rows are not the agent's.
fn unseen(messages: &[crate::transcript::Message], mark: (u64, usize)) -> usize {
    use mesimon_core::mesophon::RowKind;
    let from = messages.partition_point(|m| m.key <= mark);
    let mut n = 0;
    let mut run = false;
    for m in &messages[from..] {
        let agent = m.kind == RowKind::Reply && m.crown.is_none();
        if agent && !run {
            n += 1;
        }
        run = agent && m.steps == 0;
    }
    n
}

/// Draws the jump pill centred on its own row, full screen with the raised
/// hands' beside it (T-2029).
fn draw_foot_pills(f: &mut Frame, app: &App, area: Rect, y: u16, jump: Option<Line<'static>>) {
    if app.page_full() {
        return full::draw_pills(f, app, area, y, jump);
    }
    let Some(jump) = jump else { return };
    let width = (super::spans_width(&jump.spans) as u16).min(area.width);
    let x = area.x + (area.width - width) / 2;
    let rect = Rect { x, y, width, height: 1 };
    draw_pill(f, app, rect, jump, crate::mouse::Target::PreviewEnd);
}

/// One pill on `rect`, and what a click on it does. Under the pointer its
/// ground lightens, as Claude Code's does (`Theme::pill`).
fn draw_pill(
    f: &mut Frame,
    app: &App,
    rect: Rect,
    pill: Line<'static>,
    target: crate::mouse::Target,
) {
    let hovered = app.prefs.mouse
        && app
            .pointer
            .get()
            .is_some_and(|(x, y)| rect.contains(ratatui::layout::Position { x, y }));
    f.render_widget(Paragraph::new(pill.style(app.theme.pill(hovered))), rect);
    app.hits.borrow_mut().record(rect, target);
}

/// A rail row that starts something (T-300, T-2034): its words, and at the
/// right the tier it starts on.
fn offer_row(
    theme: &crate::theme::Theme,
    label: &str,
    tier_word: Option<String>,
    selected: bool,
    w: usize,
) -> Line<'static> {
    let name = truncate(label, w.saturating_sub(2));
    let style = if selected {
        Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD)
    } else {
        theme.dim2()
    };
    let text = format!(" {name}");
    // The tier a start would take (T-1589, the subtitle's `on <tier>`
    // until then), right-aligned where the sessions' ages stand: the
    // tier is cut to the room the offer leaves, two cells of gap.
    let on = tier_word.and_then(|t| {
        let room = w.saturating_sub(text.width() + 2 + 3 + 1);
        (room >= 3).then(|| format!("on {}", truncate(&t, room)))
    });
    let on_style = if selected { Style::default().fg(theme.sel.dim2) } else { theme.dim2() };
    let on_w = on.as_ref().map_or(0, |o| o.width() + 1);
    let pad = w.saturating_sub(text.width() + on_w);
    let row_style = if selected { theme.ticket_selection() } else { Style::default() };
    let mut spans = vec![Span::styled(text, style), Span::raw(" ".repeat(pad))];
    if let Some(on) = on {
        spans.push(Span::styled(on, on_style));
        spans.push(Span::raw(" "));
    }
    Line::from(spans).style(row_style)
}

/// The cells a helper's name takes of `room` beside its tier (T-2034): the
/// tier tells two of one name apart, so the name is what gives way, down to
/// a third of the row.
fn name_room(room: usize, tier: &str) -> usize {
    room.saturating_sub(tier.width()).max(room / 3)
}

/// The ticket's `!` terminal, alive (T-366): a ghost row under the
/// sessions — the person's own shell, dimmed because the board does not
/// manage it. It wears the shell's mark and the command running in it
/// (the spinner while one runs, which is the same busy the card shows).
fn terminal_row(
    app: &App,
    t: &mesimon_core::command::TerminalItem,
    selected: bool,
    w: usize,
) -> Line<'static> {
    let theme = &app.theme;
    let tier = theme.glyph_tier();
    let busy = t.foreground.is_some();
    let g = if busy {
        glyphs::spinner(tier, app.spin_frame())
    } else if tier == glyphs::Tier::Ascii {
        '.'
    } else {
        '◦'
    };
    let mark = glyphs::kind_mark(SessionKind::Bash, tier);
    let name = t.foreground.as_deref().unwrap_or("terminal");
    let name = format!(" {mark} {}", truncate(name, w.saturating_sub(4)));
    let name_style = if selected {
        Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD)
    } else {
        theme.dim2()
    };
    let row_style = if selected { theme.ticket_selection() } else { Style::default() };
    let pad = w.saturating_sub(1 + name.width());
    Line::from(vec![
        Span::styled(g.to_string(), if busy { theme.dim2() } else { theme.dim3() }),
        Span::styled(name, name_style),
        Span::raw(" ".repeat(pad)),
    ])
    .style(row_style)
}

/// Draws the rail and returns the rows it wrote: what the shin under it
/// (T-1143) measures its room by. `keep`: the heights the notes may end
/// at to leave the shin its rows (T-1605), most room for it first; the
/// first that leaves the notes `NOTES_MIN_ROWS` is taken, else the whole
/// `area`.
fn draw_rail(
    f: &mut Frame,
    area: Rect,
    keep: &[u16],
    app: &App,
    ticket_id: ulid::Ulid,
    rail_idx: usize,
    now: u64,
) -> usize {
    let theme = &app.theme;
    let tier = theme.glyph_tier();
    let (seated, exited) = app.rail_groups(ticket_id);
    // The exited stand under the terminal once the ticket has a helper
    // (T-2034).
    let above = seated.len();
    let rail: Vec<_> = seated.into_iter().chain(exited).collect();
    let crown_rows = app.ticket_crown_rows(ticket_id);
    // A live proposal's `CROWN.md` says so on its row (T-1573 S5).
    let proposed_docs = app.proposed_targets().docs;
    let ticket = app.board.ticket(ticket_id);
    let notes: &[NoteMeta] = ticket.map(|t| t.notes.as_slice()).unwrap_or(&[]);
    // A helper's note is never the description (T-2033).
    let description = ticket.and_then(|t| t.description()).map(|d| d.id);
    let has_notes = !crown_rows.is_empty() || !notes.is_empty();
    let w = area.width as usize;
    // `rail_rows` is the hands (phase 1), the sessions, the terminal, the
    // offer, then the notes, and THAT is what `rail_idx` counts — so every
    // row this function paints has to measure its own index the same way.
    // Getting an offset from `rail.len()` alone once painted the first note
    // and the offer together, and then nothing at all one press down
    // (dogfood, minutes after T-300 shipped).
    let hands = app.visit_hands(ticket_id);
    let sessions_start = hands.len();
    let seat = app.agent_seat_row(ticket_id);
    // The ticket's terminal (T-366) sits between the sessions and the offer.
    let ghost = app.terminal_of(ticket_id);
    let ghost_at = sessions_start + above;
    let offer_at = sessions_start + rail.len() + usize::from(ghost.is_some());
    // The helpers the board defines and this ticket has none of (T-2034).
    let offers = app.helper_offers(ticket_id);
    let helpers_at = offer_at + usize::from(seat.is_some());
    let notes_start = helpers_at + offers.len();

    let mut lines: Vec<Line<'static>> = Vec::new();
    // Each row's lines and its `rail_idx`, for the mouse (T-716).
    let mut owners: Vec<(usize, usize, usize)> = Vec::new();

    // ---- what the ticket asks of the person (phase 1) ----------------------
    // NEEDS YOU, above the sessions: one row per hand, raise order, the
    // latest on the row over SESSIONS, `!` and the words while it is up, `¡`
    // and the faded words once lowered during this visit (the row keeps its
    // place until the person leaves the page), the cursor's row highlighted
    // as a session's or a note's is, with no glyph of its own. Up from
    // the first session is the latest hand. The list scrolls under its
    // heading, so the cursor's row is always drawn: `X` lowers only a row
    // the frame shows marked. With the cursor below it, the list takes at
    // most half the rail, its latest rows, so the sessions stay drawn.
    let mut cursor_line: Option<(usize, Option<String>)> = None;
    let mut hands_cut: Option<usize> = None;
    if !hands.is_empty() {
        let open = app.open_hand_ids(ticket_id);
        let mut head = vec![Span::styled(" NEEDS YOU", theme.dim1().add_modifier(Modifier::BOLD))];
        // The hands that wait on the person (T-1633).
        let right = ticket
            .map_or(0, |t| t.open_hands.iter().filter(|o| app.hand_needs_you(o)).count())
            .to_string();
        let used: usize = 10 + right.width() + 1;
        head.push(Span::raw(" ".repeat(w.saturating_sub(used))));
        head.push(Span::styled(right, theme.dim2()));
        lines.push(Line::from(head));
        lines.push(Line::default());
        let cursor = Some(rail_idx).filter(|c| *c < hands.len());
        let under = (area.height as usize).saturating_sub(lines.len()).max(1);
        let room = if cursor.is_some() { under } else { (under / 2).max(1) };
        let top = match cursor {
            Some(c) if c >= room => c + 1 - room,
            Some(_) => 0,
            None => hands.len().saturating_sub(room),
        };
        let lowered = crate::glyphs::lowered_mark(tier);
        for (j, h) in hands.iter().enumerate().skip(top).take(room) {
            let selected = cursor == Some(j);
            let up = open.contains(&h.id.as_str());
            let at = lines.len();
            owners.push((at, at + 1, j));
            // The needs-you ink only while the hand waits on the person: one
            // answered or asked about keeps its place this visit, faded, its
            // state at its right (T-1633).
            let state = ticket.and_then(|t| t.open_hands.iter().find(|o| o.id == h.id));
            let needs = state.is_some_and(|o| app.hand_needs_you(o));
            let ink = if needs { theme.attn_text() } else { theme.attn_faded() };
            // The hand's own mark, selected or not: the row's highlight says
            // which is selected, as the sessions' and notes' rows do (the
            // person: no `›` on the rail).
            let mark = if up { "! ".to_string() } else { format!("{lowered} ") };
            // A setup proposal says what it holds, what was done with it,
            // or that it is another computer's (T-1573 S3), the hand open
            // or closed this visit.
            // A count gives way to the reason on the wide page's narrow
            // rail; what was done with it does not.
            let change = app
                .change_tail(ticket_id, &h.id)
                .filter(|t| w >= 40 || !t.ends_with("change") && !t.ends_with("changes"))
                .map(|t| match t.split_once(' ') {
                    // `applied`, without its count, where the rail is narrow.
                    Some(("applied", _)) if w < 40 => "applied".to_string(),
                    _ => t,
                });
            let kept = change.or_else(|| {
                state.and_then(|o| match o.status {
                    HandStatus::Queued | HandStatus::Sending | HandStatus::Delivered => {
                        Some("sent".to_string())
                    }
                    HandStatus::Waiting => Some("waiting".to_string()),
                    _ => None,
                })
            });
            let tail = kept.as_ref().map_or(0, |k| k.width() + 1);
            let budget = w.saturating_sub(2 + mark.width() + tail);
            let words = truncate(&h.reason, budget);
            let used = 1 + mark.width() + words.width() + tail;
            let mut spans = vec![
                Span::raw(" "),
                Span::styled(mark, ink),
                Span::styled(words, ink),
                Span::raw(" ".repeat(w.saturating_sub(used))),
            ];
            if let Some(k) = kept {
                spans.push(Span::styled(k, theme.dim2()));
                spans.push(Span::raw(" "));
            }
            let row_style = if selected { theme.ticket_selection() } else { Style::default() };
            lines.push(Line::from(spans).style(row_style));
            if selected {
                cursor_line = Some((at, up.then(|| h.id.clone())));
            }
        }
        hands_cut = Some(lines.len());
        lines.push(Line::default());
    }

    let mut head = vec![Span::styled(" SESSIONS", theme.dim1().add_modifier(Modifier::BOLD))];
    let right = rail.len().to_string();
    let used: usize = 9 + right.width() + 1;
    head.push(Span::raw(" ".repeat(w.saturating_sub(used))));
    head.push(Span::styled(right, theme.dim2()));
    lines.push(Line::from(head));
    lines.push(Line::default());

    // The sessions' keys sit under the sessions (T-158): the empty state
    // names the two spawn verbs (07 §16.2) and a populated rail adds the
    // one that acts on the selected row — in the keymap's words, through
    // the footer's own span builder, so nothing here can drift from the
    // keys. The footer no longer carries them.
    let ctx = app.frame_ctx();
    // Packed into as many rows as the rail's width needs — a key that does
    // not fit is wrapped, never dropped, because these ARE the hints now.
    let trailer = |verbs: &[keymap::Verb]| -> Vec<Line<'static>> {
        let bound: Vec<&keymap::Binding> = verbs
            .iter()
            .filter_map(|v| keymap::binding_for(keymap::Scope::Ticket, *v, &ctx))
            .collect();
        let budget = w.saturating_sub(1);
        let mut rows: Vec<Vec<&keymap::Binding>> = Vec::new();
        let mut used = 0usize;
        for b in bound {
            let need = ctx.spell(b.show).width() + 1 + (b.hint)(&ctx).width();
            let add = if used == 0 { need } else { need + 3 };
            match rows.last_mut() {
                Some(row) if used + add <= budget => {
                    row.push(b);
                    used += add;
                }
                _ => {
                    rows.push(vec![b]);
                    used = need;
                }
            }
        }
        rows.into_iter()
            .map(|row| {
                let mut spans = vec![Span::raw(" ")];
                spans.extend(chrome::hint_spans(&row, &ctx, &theme.rest, budget));
                Line::from(spans)
            })
            .collect()
    };
    for (i, s) in rail.iter().enumerate() {
        if let Some(t) = ghost.filter(|_| i == above) {
            owners.push((lines.len(), lines.len() + 1, ghost_at));
            lines.push(terminal_row(app, t, ghost_at == rail_idx, w));
        }
        let row_at = sessions_start + i + usize::from(ghost.is_some() && i >= above);
        let selected = row_at == rail_idx;
        let at = lines.len();
        let (g, reg) = glyphs::session_glyph(s, tier, app.spin_frame());
        let glyph_style = super::card::register_style(theme, reg);
        // A shell running a command is named by the command (T-366), and so
        // is Claude running a `!` command in its composer (T-707): what the
        // row is about while it runs. Otherwise the provider and the tier
        // the seat launched on (T-1589): `claude ∙ opus`, `codex`, `bash`.
        // Never the title an agent or a shell set for itself: it was the
        // agent's summary of its conversation, and noise here.
        let foreground = s.foreground.as_deref().map(|f| mesimon_core::text::scrub_cells(f, false));
        // A helper is its name and its tier whatever it runs (T-2034): the
        // two together are what tells one from another.
        let (head, tier_word) = match foreground {
            _ if s.role.is_some() => {
                let name = app.helper_name(s).unwrap_or_default();
                let on = app.helper_tier(s);
                (truncate(&name, name_room(w.saturating_sub(12), &on)), Some(on))
            }
            Some(f) => (f, None),
            None => (s.kind.word().to_string(), app.session_tier_word(s)),
        };
        // Row budget: glyph + " {mark} {name}" + ≥1 fill + age. What
        // overflows is cut, and on the selected row revealed marquee-style
        // (the board's card title's clock: reset on landing, one pass): the
        // tier alone beside a provider, which is never cut, or the command.
        let budget = w.saturating_sub(9);
        let (cut_from, fixed) = match &tier_word {
            Some(t) => (t.as_str(), head.width() + 3),
            None => (head.as_str(), 0),
        };
        let room = budget.saturating_sub(fixed);
        let overflow = cut_from.width().saturating_sub(room);
        let scroll = if selected && overflow > 0 {
            let ms = match app.rail_marquee.get() {
                Some((id, epoch)) if id == s.id => epoch.elapsed().as_millis() as u64,
                _ => {
                    app.rail_marquee.set(Some((s.id, std::time::Instant::now())));
                    0
                }
            };
            marquee_offset(ms, overflow)
        } else {
            0
        };
        let cut = if scroll > 0 {
            marquee_window(cut_from, room, scroll)
        } else {
            truncate(cut_from, room)
        };
        let (head, tier_cut) = match tier_word {
            Some(_) if room < 2 => (head, None),
            Some(_) => (head, Some(cut)),
            None => (cut, None),
        };
        let mark = glyphs::kind_mark(s.kind, tier);
        let age = s
            .state_changed_at
            .map(|ms| age_slot(now, ms, glyphs::is_working(s)))
            .unwrap_or_default();
        // A dead row (the rail's one resumable corpse) wears the dim register
        // so the living read first; selection still lifts it to legibility.
        let name_style = if selected {
            Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD)
        } else if !s.state.is_live() {
            theme.dim2()
        } else {
            theme.base()
        };
        // The tier a step under the provider, never bold.
        let tier_style = if selected {
            Style::default().fg(theme.sel.dim1)
        } else if !s.state.is_live() {
            theme.dim2()
        } else {
            theme.dim1()
        };
        let name = format!(" {mark} {head}");
        let tier_part = tier_cut.map(|t| format!(" ∙ {t}")).unwrap_or_default();
        let mut spans =
            vec![Span::styled(g.to_string(), glyph_style), Span::styled(name.clone(), name_style)];
        if !tier_part.is_empty() {
            spans.push(Span::styled(tier_part.clone(), tier_style));
        }
        let used: usize = 1 + name.width() + tier_part.width() + age.width() + 1;
        spans.push(Span::raw(" ".repeat(w.saturating_sub(used))));
        spans.push(Span::styled(age, theme.dim2()));
        let row_style = if selected { theme.ticket_selection() } else { Style::default() };
        lines.push(Line::from(spans).style(row_style));

        // One line per session — the glyph already carries the state. A
        // second line exists only when there is something extra to say (the
        // waiting session's actual question, or badges), and it wears the
        // same row surface so it reads as part of its session, never as an
        // item of its own.
        if matches!(s.state, SessionState::RequiresAction { .. }) {
            let room = w.saturating_sub(4);
            let q = trust::rail_label(app, s).map(str::to_string).unwrap_or_else(|| {
                s.detail.clone().unwrap_or_else(|| glyphs::state_word(&s.state).to_lowercase())
            });
            let text = format!("    {}", truncate(&q, room));
            let pad = w.saturating_sub(text.width());
            lines.push(
                Line::from(vec![Span::styled(text, theme.attn_text()), Span::raw(" ".repeat(pad))])
                    .style(row_style),
            );
        } else {
            let mut badges: Vec<&str> = Vec::new();
            if s.observe_only() {
                badges.push("external");
            }
            if matches!(s.state, SessionState::Exited { .. }) {
                if let Some(why) = s.resume_failure() {
                    badges.push(why);
                }
                badges.push("enter resumes");
            }
            let how = s.exit.as_ref().filter(|_| s.resume_failure().is_none());
            let how = how.and_then(mesimon_core::board::AgentEnd::how);
            // Up, and nothing sent to it (T-2079). With no room to say where
            // it is sent from, the footer's Enter does.
            if let Some(words) = app.unsent_start(s) {
                badges.push(words);
                if words.width() + " ∙ ".width() + launch::OPENS.width() <= w.saturating_sub(4) {
                    badges.push(launch::OPENS);
                }
            }
            // The tier switch the seat owes, or the tier its next launch
            // takes (T-1589), last: an action word is never the one cut.
            let tier_badge = app.session_tier_badge(s);
            if let Some(b) = tier_badge.as_deref() {
                badges.push(b);
            }
            // How it crashed (T-1975), only where it cuts none of the others:
            // the page's zone says it whole.
            if let Some(how) = how.as_deref() {
                let rest = badges.join(" ∙ ").width();
                if how.width() + " ∙ ".width() + rest <= w.saturating_sub(4) {
                    badges.insert(0, how);
                }
            }
            if !badges.is_empty() {
                let text = format!("    {}", truncate(&badges.join(" ∙ "), w.saturating_sub(4)));
                let pad = w.saturating_sub(text.width());
                lines.push(
                    Line::from(vec![Span::styled(text, theme.dim2()), Span::raw(" ".repeat(pad))])
                        .style(row_style),
                );
            }
        }
        owners.push((at, lines.len(), row_at));
    }

    if let Some(t) = ghost.filter(|_| rail.len() == above) {
        owners.push((lines.len(), lines.len() + 1, ghost_at));
        lines.push(terminal_row(app, t, ghost_at == rail_idx, w));
    }

    // The offer to start the ticket's claude (T-300), under the sessions and
    // before the notes — a row, not a hint, so the gesture is the one every
    // other row already teaches: put the cursor on it and press Enter. It
    // replaced the pair of spawn hints an empty rail used to carry (`c start
    // claude ∙ s shell`), which asked a first-time reader to choose between
    // two words before either meant anything.
    if let Some(seat) = seat {
        let selected = offer_at == rail_idx;
        owners.push((lines.len(), lines.len() + 1, offer_at));
        let (label, tier_word) = if matches!(seat, RailRow::RemoteSeat) {
            ("on another computer".to_owned(), None)
        } else {
            (format!("+ {} session", keymap::AGENT_WORD), app.offer_tier_word(ticket_id))
        };
        lines.push(offer_row(theme, &label, tier_word, selected, w));
    }

    // A helper the board defines and the ticket has none of (T-2034), as the
    // agent's own offer: Enter starts it on the tier at the right.
    for (i, h) in offers.iter().enumerate() {
        let selected = helpers_at + i == rail_idx;
        owners.push((lines.len(), lines.len() + 1, helpers_at + i));
        let tier = mesimon_core::text::scrub_cells(&app.offer_tier(ticket_id, h).name, false);
        let label = format!("+ {}", mesimon_core::text::scrub_cells(&h.name, false));
        let label = truncate(&label, name_room(w.saturating_sub(7), &tier));
        lines.push(offer_row(theme, &label, Some(tier), selected, w));
    }

    // What is left of the sessions' own keys: `x`, only on a selected row.
    // It can stand down, and then the rail carries no trailer at all. (`c` woke a parked
    // claude here until T-674; `enter` on its row does that.)
    // Under notes its row is kept when no key stands in it (T-975): `x`
    // shows on a session row alone, and the notes slid up a row under the
    // cursor as it crossed from the sessions into them.
    // `^r` first (T-1589), right under the offer whose tier it steps: live
    // only on an unstarted ticket (T-1535).
    let keys = if matches!(seat, Some(RailRow::RemoteSeat)) {
        trailer(&[keymap::Verb::Sleep])
    } else {
        trailer(&[keymap::Verb::TierNext, keymap::Verb::Sleep])
    };
    // The empty trailer's row keeps what is under it from sliding up as
    // the cursor leaves a session (T-975).
    if keys.is_empty() && has_notes {
        lines.push(Line::default());
    }
    lines.extend(keys);
    // With no zone beside it, the rail says what each start does (T-2085):
    // only where the notes keep their rows, and as blank rows under a cursor
    // that has gone on to them, so nothing slides.
    let unstarted = ticket.filter(|_| {
        matches!(seat, Some(RailRow::NewAgent))
            && !app.page_zone.get()
            && !app.start_here(ticket_id)
            && app.launch(ticket_id).is_none()
    });
    if let Some(ticket) = unstarted {
        let mut rows = vec![Line::default()];
        rows.extend(press_rows(app, w, START_PRESSES));
        rows.extend(seat_lines(app, ticket, w));
        let listed = crown_rows.len() + notes.len() + 1;
        let under = if has_notes { 3 + listed.min(NOTES_MIN_ROWS) } else { 0 };
        if lines.len() + rows.len() + under <= area.height as usize {
            if offer_at == rail_idx {
                lines.extend(rows);
            } else if has_notes {
                lines.extend(rows.iter().map(|_| Line::default()));
            }
        }
    }

    // ---- the notes, under the sessions ------------------------------------
    // Same shape as the sessions: a heading with the regular note count, any
    // user-authored `♛` CROWN.md rows on a crowned ticket at the very top
    // (T-1515), then one row per ticket note — mark, name (the note's first
    // line, or `description` for the ticket's own first), then who last wrote it and when.
    if has_notes {
        lines.push(Line::default());
        let mut head = vec![Span::styled(" NOTES", theme.dim1().add_modifier(Modifier::BOLD))];
        let right = notes.len().to_string();
        let used: usize = 6 + right.width() + 1;
        head.push(Span::raw(" ".repeat(w.saturating_sub(used))));
        head.push(Span::styled(right, theme.dim2()));
        lines.push(Line::from(head));
        // The notes scroll under the pinned sessions and heading (T-975),
        // in a window the rail step moves (`App::rail_window`). The blank
        // under the heading says what is above it once the window has left
        // the top, and the window's last row what is below, as a board
        // column's cues do; the `N` trailer is the list's last line.
        let doc_len = crown_rows.len() + notes.len();
        let tail = trailer(&[keymap::Verb::NoteNew]);
        let total = doc_len + tail.len();
        let window = |h: u16| (h as usize).saturating_sub(lines.len() + 1);
        let least = total.min(NOTES_MIN_ROWS);
        let rows = keep
            .iter()
            .map(|&h| window(h.min(area.height)))
            .find(|&rows| rows >= least)
            .unwrap_or_else(|| window(area.height));
        app.rail_measure.set((rows, tail.len()));
        let top = app.rail_window(ticket_id, rail_idx);
        let cut = rows >= 2 && top + rows < total;
        let end = (top + if cut { rows - 1 } else { rows }).min(total);
        let cue = |count: usize, up: bool| {
            let words = glyphs::overflow_cue(tier, count, up);
            Line::from(Span::styled(format!(" {words}"), theme.dim2()))
        };
        lines.push(if top > 0 { cue(top, true) } else { Line::default() });
        for idx in top..end.min(doc_len) {
            let selected = notes_start + idx == rail_idx;
            owners.push((lines.len(), lines.len() + 1, notes_start + idx));
            let row_style = if selected { theme.ticket_selection() } else { Style::default() };
            if let Some(crate::app::CrownRow::Ghost(scope)) = crown_rows.get(idx) {
                // A missing playbook (T-1557): quiet, never the crown's tint,
                // which says the file exists. Selected, weight is the cue a
                // profile without a painted surface still shows.
                let right = if proposed_docs.contains(scope) { "proposed" } else { "none yet" };
                let budget = w.saturating_sub(4 + right.width() + 1);
                let name = truncate(scope.rail_label(), budget);
                let quiet = theme.dim2();
                let name_style = if selected {
                    Style::default().fg(theme.sel.dim1).add_modifier(Modifier::BOLD)
                } else {
                    quiet
                };
                let mark_part = format!(" {} ", glyphs::crown(tier));
                let used: usize = mark_part.width() + name.width() + right.width() + 1;
                let spans = vec![
                    Span::styled(mark_part, quiet),
                    Span::styled(name, name_style),
                    Span::raw(" ".repeat(w.saturating_sub(used))),
                    Span::styled(right, quiet),
                ];
                lines.push(Line::from(spans).style(row_style));
                continue;
            }
            if let Some(crate::app::CrownRow::Doc(c)) = crown_rows.get(idx) {
                let age = match (c.inline_truncated, proposed_docs.contains(&c.scope)) {
                    (true, true) => "cut · proposed".to_string(),
                    (true, false) => "truncated".to_string(),
                    (false, true) => "proposed".to_string(),
                    (false, false) => {
                        c.modified_ms.map(|ms| age_slot(now, ms, false)).unwrap_or_default()
                    }
                };
                let budget = w.saturating_sub(4 + age.width() + usize::from(!age.is_empty()));
                let name = truncate(c.scope.rail_label(), budget);
                let mark = glyphs::crown(tier);
                let cs = theme.crown_text();
                let mark_style = if selected && theme.paints_tags() {
                    cs.add_modifier(Modifier::BOLD)
                } else {
                    cs
                };
                let name_style = if selected && theme.paints_tags() {
                    cs.add_modifier(Modifier::BOLD)
                } else if selected {
                    Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD)
                } else if theme.paints_tags() {
                    cs
                } else {
                    theme.base()
                };
                let mark_part = format!(" {mark} ");
                let name_part = name;
                let used: usize = mark_part.width() + name_part.width() + age.width() + 1;
                let spans = vec![
                    Span::styled(mark_part, mark_style),
                    Span::styled(name_part, name_style),
                    Span::raw(" ".repeat(w.saturating_sub(used))),
                    Span::styled(age, theme.dim2()),
                ];
                lines.push(Line::from(spans).style(row_style));
                continue;
            }
            let n = &notes[idx - crown_rows.len()];
            let who = note_author(n, app);
            let age = created_at_epoch_ms(&n.edited_at)
                .map(|ms| age_slot(now, ms, false))
                .unwrap_or_default();
            let tail = format!("{who} {age}");
            let budget = w.saturating_sub(4 + tail.width() + 1);
            let label = if description == Some(n.id) { "description" } else { n.name.as_str() };
            let name = truncate(label, budget);
            let name_style = if selected {
                Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD)
            } else {
                theme.base()
            };
            let mark = glyphs::note_mark_of(n, tier);
            let head = format!(" {mark} {name}");
            let used: usize = head.width() + tail.width() + 1;
            let spans = vec![
                Span::styled(head, name_style),
                Span::raw(" ".repeat(w.saturating_sub(used))),
                Span::styled(tail, theme.dim2()),
            ];
            lines.push(Line::from(spans).style(row_style));
        }
        lines.extend(tail.into_iter().take(end.saturating_sub(doc_len)));
        if cut {
            lines.push(cue(doc_len - end.min(doc_len), false));
        }
    }

    // A hand row the rail has no room left for: the rail scrolls until the
    // row is drawn (the window above keeps it under its heading).
    // So it does for the cursor's row of any other kind.
    let height = area.height as usize;
    let cursor_at = owners.iter().find(|(_, _, idx)| *idx == rail_idx).map(|(from, _, _)| *from);
    let skip = match cursor_line.as_ref().map(|(at, _)| *at).or(cursor_at) {
        Some(at) if at >= height => at + 1 - height,
        _ => 0,
    };
    lines.drain(..skip.min(lines.len()));
    // What `X` acts on (phase 1): the open hand whose row this frame draws
    // marked.
    if let Some((at, Some(id))) = cursor_line {
        if at >= skip && at - skip < height {
            app.hand_shown.set(crate::app::HandShown::Drawn(Some((ticket_id, id))));
        }
    }
    // The narrow page's open hand (T-1633): the rail is NEEDS YOU alone,
    // its last blank the preview's.
    if app.answers.hands_only.take() {
        if let Some(end) = hands_cut.filter(|e| *e >= skip) {
            lines.truncate(end - skip);
            owners.retain(|(from, _, _)| *from < end);
        }
    }
    // Where NEEDS YOU's last row is on screen: the narrow page hangs the
    // answer sheet under it (T-1607).
    let hands_end =
        owners.iter().filter(|(_, _, idx)| *idx < hands.len()).map(|(_, to, _)| *to).max();
    app.needs_you_bottom.set(
        hands_end
            .filter(|to| *to > skip)
            .map(|to| area.y.saturating_add((to - skip).min(height) as u16)),
    );
    let used = lines.len().min(area.height as usize);
    if app.page_zone.get() {
        let selected = theme.ticket_selection();
        for (row, line) in lines.iter().take(used).enumerate() {
            if line.style == selected {
                let gap = Rect::new(area.x - 2, area.y + row as u16, 2, 1);
                f.buffer_mut().set_style(gap, selected);
            }
        }
    }
    f.render_widget(Paragraph::new(lines), area);
    let mut hits = app.hits.borrow_mut();
    for (from, to, idx) in owners {
        if to <= skip {
            continue;
        }
        let (from, to) = (from.saturating_sub(skip), to - skip);
        let y = area.y.saturating_add(from as u16);
        let h = (to - from) as u16;
        let rect = Rect { y, height: h, ..area }.intersection(area);
        hits.record(rect, crate::mouse::Target::Rail(idx));
    }
    used
}

/// The rail's first shown note (T-975): `top` while the `cursor` note sits
/// in the window of `rows` rows over `total` (the notes, then the `N`
/// trailer), else the least move that brings it in. While more lies below,
/// the window's last row is the `below` cue and holds no note; the `above`
/// cue costs nothing, it takes the blank under the heading. A list that
/// fits is home.
pub(crate) fn notes_window(top: usize, cursor: Option<usize>, rows: usize, total: usize) -> usize {
    if rows == 0 || total <= rows {
        return 0;
    }
    let last = total - rows;
    let mut top = top.min(last);
    if let Some(c) = cursor {
        let cut = rows >= 2 && top + rows < total;
        let shown = if cut { rows - 1 } else { rows };
        if c < top {
            top = c;
        } else if c >= top + shown {
            // At its new place the window is cut again (the cue under the
            // cursor) unless that reaches the end, which the clamp finds.
            top = if rows >= 2 { c + 2 - rows } else { c };
        }
    }
    top.min(last)
}

#[cfg(test)]
mod rail_tests {
    use super::notes_window;

    #[test]
    fn the_notes_window_moves_only_to_bring_the_cursor_in() {
        // 165 notes and the trailer in ten rows: nine notes and the cue.
        let (rows, total) = (10, 166);
        // In view at the top, the middle and the last note row: it stays.
        assert_eq!(notes_window(72, Some(72), rows, total), 72);
        assert_eq!(notes_window(72, Some(76), rows, total), 72);
        assert_eq!(notes_window(72, Some(80), rows, total), 72);
        // One past either edge: one row. The cue's row is not a note row.
        assert_eq!(notes_window(72, Some(81), rows, total), 73, "below");
        assert_eq!(notes_window(72, Some(71), rows, total), 71, "above");
        // The last note brings the trailer in, and there is no cue.
        assert_eq!(notes_window(150, Some(164), rows, total), 156);
        assert_eq!(notes_window(156, Some(163), rows, total), 156, "at the end, in view");
        // A session cursor leaves the window where it was.
        assert_eq!(notes_window(72, None, rows, total), 72);
        // A list that fits is home, and a window left over from a longer
        // list (or a taller rail) comes back to the end.
        assert_eq!(notes_window(40, Some(3), rows, 9), 0);
        assert_eq!(notes_window(300, None, rows, total), 156);
        // A rail with one row: the cursor alone, no cue.
        assert_eq!(notes_window(0, Some(80), 1, total), 80);
        assert_eq!(notes_window(5, Some(80), 0, total), 0);
    }
}

#[cfg(test)]
mod shin_tests {
    use super::{agent_anim, DOZE_AFTER_MS};
    use crate::creature::Anim;
    use crate::peek::{Doing, Peek};
    use mesimon_core::board::{
        FailReason, HookWait, Reason, SessionKind, SessionRecord, SessionState, StopReason, Unsent,
    };
    use mesimon_core::step::StepKind;

    const NOW: u64 = 10_000_000_000;

    fn rec(state: SessionState) -> SessionRecord {
        let mut r = SessionRecord::new(
            uuid::Uuid::nil(),
            SessionKind::Claude,
            ulid::Ulid::nil(),
            vec!["claude".into()],
            "/repo".into(),
            state,
        );
        r.state_changed_at = Some(NOW);
        r
    }

    fn peek(activity: Doing, step: Option<StepKind>) -> Peek {
        Peek { activity: Some(activity), step, ..Peek::default() }
    }

    /// T-1467: what the ticket page's shin acts out, from the record and
    /// the peek. A wait on the person outranks everything; a working
    /// agent is told apart by its step's kind; a long done dozes.
    #[test]
    fn the_shin_tells_the_agents_moments_apart() {
        let running = rec(SessionState::Running);
        let tool = |step| peek(Doing::Tool("x".into()), step);
        for (step, want) in [
            (Some(StepKind::Read), Anim::Reading),
            (Some(StepKind::Search), Anim::Searching),
            (Some(StepKind::Run), Anim::Command),
            (Some(StepKind::Test), Anim::Testing),
            (Some(StepKind::Delegate), Anim::Delegating),
            (None, Anim::Working),
        ] {
            assert_eq!(agent_anim(&running, Some(&tool(step)), NOW), want, "{step:?}");
        }
        assert_eq!(agent_anim(&running, Some(&peek(Doing::Thinking, None)), NOW), Anim::Thinking);
        assert_eq!(agent_anim(&running, None, NOW), Anim::Working);

        let mut compacting = rec(SessionState::Running);
        compacting.kind = SessionKind::Codex;
        compacting.compacting = true;
        assert_eq!(
            agent_anim(&compacting, Some(&tool(Some(StepKind::Read))), NOW),
            Anim::Compacting
        );

        let done = rec(SessionState::Idle { stop_reason: StopReason::EndTurn });
        assert_eq!(agent_anim(&done, None, NOW + DOZE_AFTER_MS - 1), Anim::Done);
        assert_eq!(agent_anim(&done, None, NOW + DOZE_AFTER_MS), Anim::Dozing);

        let mut command = done.clone();
        command.foreground = Some("cargo test".into());
        assert_eq!(agent_anim(&command, None, NOW), Anim::Command, "the person's ! command");

        let mut checks = rec(SessionState::Running);
        checks.hook_wait = Some(HookWait { count: 1, since_ms: NOW });
        assert_eq!(agent_anim(&checks, None, NOW), Anim::Checks);

        let mut unsent = rec(SessionState::Idle { stop_reason: StopReason::Unknown });
        unsent.unsent = Some(Unsent { brief: true, ..Default::default() });
        assert_eq!(agent_anim(&unsent, None, NOW), Anim::Unsent);

        let helpers = rec(SessionState::Idle { stop_reason: StopReason::Background });
        assert_eq!(agent_anim(&helpers, None, NOW), Anim::Helpers);

        let mut asking = rec(SessionState::RequiresAction { reason: Reason::Question });
        asking.compacting = true;
        asking.unsent = Some(Unsent::default());
        assert_eq!(agent_anim(&asking, None, NOW), Anim::Asking, "the wait on the person first");
        let plan = rec(SessionState::RequiresAction { reason: Reason::Plan });
        assert_eq!(agent_anim(&plan, None, NOW), Anim::Plan);

        compacting.set_state(SessionState::Failed { reason: FailReason::Unknown });
        assert_eq!(agent_anim(&compacting, None, NOW), Anim::of(&compacting.state, false));
    }
}

#[cfg(test)]
mod composer_tests {
    use super::{composer_row, Composer};
    use crate::text::EditBuffer;
    use crate::theme::{Flavor, Profile, Theme};
    use crate::ui::card::AskRoom;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::{Modifier, Style};
    use ratatui::widgets::{Paragraph, Widget};

    /// Typed over the agent's dim placeholder (T-1491), every word cell
    /// is drawn plain: the placeholder's dim used to stay on the cells it
    /// covered, so the first words read grey and the rest white.
    #[test]
    fn typed_words_drop_the_panes_dim_placeholder() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let c = Composer { x: 0, words_x: 2, right: 40, bare: false, rule: Some('─') };
        let area = Rect::new(0, 0, 40, 1);
        let mut buf = Buffer::empty(area);
        buf.set_string(0, 0, "› ", Style::default());
        let dim = Style::default().add_modifier(Modifier::DIM | Modifier::ITALIC);
        buf.set_string(2, 0, "Summarize recent commits", dim);
        let typed = EditBuffer::from_text("a b c d e f g h i j k l m n o p".into(), 256);
        let (rows, _, _) =
            composer_row(&theme, c, &typed, "› ask agent", AskRoom::UNWRAPPED, |_| {
                Style::default().fg(theme.rest.base)
            });
        Paragraph::new(rows).render(Rect { x: 2, width: 38, ..area }, &mut buf);
        let cells: Vec<_> = (2..40).map(|x| &buf[(x, 0)]).collect();
        let row: String = cells.iter().map(|c| c.symbol()).collect();
        assert!(row.starts_with(" a b c d e f g h i j k l m n o p"), "{row:?}");
        let marked: Vec<_> =
            cells.iter().filter(|c| !c.modifier.is_empty()).map(|c| c.symbol()).collect();
        assert!(marked.is_empty(), "cells kept the pane's attributes: {marked:?}");
        let ink = cells[1].fg;
        assert!(cells.iter().filter(|c| c.symbol() != " ").all(|c| c.fg == ink), "{row:?}");
    }
}
