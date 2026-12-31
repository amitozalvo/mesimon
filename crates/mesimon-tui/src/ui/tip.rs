//! A ticket key's tip (T-1576, the author: "hover using mouse or walk with
//! ^n ^p should reveal it like a tooltip"; then "the tooltip needs to be
//! very distinctive"). Walked to with `^n ^p`, or under the pointer, a key
//! that names another ticket on the board hangs a small box with that
//! ticket's title and its column, the state glyph its card wears before
//! the title in the card's own ink (T-1834), and the tier it runs on.
//!
//! It is drawn last over the finished frame, so no hint is scraped from it,
//! no spot is recorded on it and no selection copies it. Its look:
//!
//! - the board's dialog frame, small, in `dim1`, with T-817's notch in the
//!   edge toward the key, over the key's middle cell;
//! - the raised ground (`Theme::tip_ground`), the words under it covered;
//! - a shadow, one column right and one row below (`Theme::tip_shadow`),
//!   never on the key's own row;
//! - the key lit while the pointer rests on it (a walked key keeps the
//!   pick's own look);
//! - `enter open` in the bottom edge while walked, `^click open` under the
//!   pointer (T-1594: a plain click still selects);
//! - a rise from the receded ink in `TIP_RISE_MS`, with motion on.
//!
//! A link that wraps is one link (T-2194): the pointer on any of its rows
//! lights them all, and the box hangs clear of them, below the last or above
//! the first. An address that is no pull request's is lit and has no box:
//! there is nothing to say of it that it does not.
//!
//! The box lives inside the surface's words (`App::tip_area`): below the
//! key, else above it, else shrunk to fit, else not at all.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use crate::app::{App, LinkTarget, PrAnchor, PrTip};
use crate::rich::MarkedLink;
use crate::theme::Theme;
use mesimon_core::forge::PrIdentity;

/// Where a surface drew the words a tip may hang in, the ticket they
/// belong to (its own key gets no tip, as Enter's link resolution skips
/// it), and the table of keys its layout marked, by place
/// (`rich::take_marked`): what a ticket mark in those cells names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TipArea {
    pub rect: Rect,
    pub ticket: Option<ulid::Ulid>,
    pub keys: std::rc::Rc<Vec<crate::rich::MarkedLink>>,
}

impl TipArea {
    pub(super) fn summary(
        rect: Rect,
        ticket: ulid::Ulid,
        summary: &crate::app::TicketSummary,
    ) -> Option<Self> {
        let keys: Vec<_> =
            summary.linked_keys().map(|(k, id)| MarkedLink::Subtask(k.into(), id)).collect();
        (!keys.is_empty()).then(|| Self::of(rect, Some(ticket), keys.into()))
    }

    pub(crate) fn of(
        rect: Rect,
        ticket: Option<ulid::Ulid>,
        keys: std::rc::Rc<Vec<crate::rich::MarkedLink>>,
    ) -> Self {
        TipArea { rect, ticket, keys }
    }
}

/// The widest a tip is drawn: a tooltip's size, never a dialog's.
const MAX_W: u16 = 52;
/// The narrowest worth drawing: a frame, its pads and a few letters.
const MIN_W: u16 = 12;
/// What Enter does on a walked key, in the bottom edge.
const KEYS: &str = "enter open";
/// What a ctrl+click does on the key under the pointer (T-1594).
const CLICK_KEYS: &str = "^click open";

/// One row of a key: the row and the key's first and last cells on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Run {
    y: u16,
    x0: u16,
    x1: u16,
}

/// The key a tip hangs from: its first row, which a box above it points at,
/// and its last, which one below does (the same one, unless the key wraps);
/// and whether it was walked to (the keys go in the edge) or is under the
/// pointer (the key is lit here).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Anchor {
    top: Run,
    end: Run,
    walked: bool,
}

/// Whether nothing is over the surface whose words the marks are: no help,
/// tag chord, merge dialog or selection, and no other mode than the
/// surface's own or the page's ask field.
fn uncovered(app: &App) -> bool {
    !app.help
        && app.tag_armed.is_none()
        && app.merge_dialog.is_none()
        && app.selection.get().is_none()
        && app.tip_surface()
}

/// The web links of the finished frame (T-2194), for the terminal's own
/// click: every marked address in the surface's words, and the picked link's
/// where it is one. None while anything is over the surface, and none under
/// `tip`, the box this frame drew. The mouse setting is the board's and says
/// nothing of the terminal's.
pub(super) fn hyperlinks(
    app: &App,
    marks: &super::pick::Marks,
    tip: Option<Rect>,
) -> crate::hyperlink::Links {
    let mut links = crate::hyperlink::Links::default();
    let area = app.tip_area.borrow();
    let Some(area) = area.as_ref().filter(|_| uncovered(app)) else { return links };
    let seen = |at: &Position| area.rect.contains(*at) && !tip.is_some_and(|t| t.contains(*at));
    // By occurrence, in the order each is first met.
    let mut places: Vec<(&str, Vec<Position>)> = Vec::new();
    let mut slot = std::collections::HashMap::new();
    for (at, place) in marks.keys.iter().filter(|(at, _)| seen(at)) {
        let Some(MarkedLink::Url(url) | MarkedLink::PrUrl(url)) = area.keys.get(*place as usize)
        else {
            continue;
        };
        let i = *slot.entry(place).or_insert_with(|| {
            places.push((url, Vec::new()));
            places.len() - 1
        });
        places[i].1.push(*at);
    }
    for (url, cells) in places {
        links.add(url, cells);
    }
    if !marks.picked.is_empty() {
        if let Some(LinkTarget::Url(url)) = app.picked_link().map(|l| l.target) {
            let cells: Vec<_> = marks.picked.iter().zip(&marks.picked_next).collect();
            for run in cells.chunk_by(|a, b| a.1 == b.1) {
                links.add(&url, run.iter().map(|(at, _)| **at).filter(|at| seen(at)));
            }
        }
    }
    links
}

/// Draws the tip, if one hangs, and says where its box is.
pub(super) fn paint(f: &mut Frame, app: &App, marks: &super::pick::Marks) -> Option<Rect> {
    want_keys(app);
    app.tip_pointed.replace(None);
    let Some((link, scope_ticket, anchor, area)) = anchor(app, marks) else {
        app.set_pr_anchor(None);
        app.tip_rise.set(None);
        return None;
    };
    let target = link.target;
    let edge = if anchor.walked { KEYS } else { CLICK_KEYS };
    let identity = match &target {
        LinkTarget::Url(url) => PrIdentity::from_url(url),
        _ => None,
    };
    app.set_pr_anchor(identity.as_ref().map(|id| PrAnchor {
        identity: id.clone(),
        ticket: scope_ticket,
        window: area.rect,
        row: anchor.top.y,
        first: anchor.top.x0,
        last: anchor.end.x1,
        walked: anchor.walked,
    }));
    let chosen = match target {
        LinkTarget::Ticket(ticket) => app.ticket_tip(ticket).and_then(|(title, meta)| {
            let glyph = super::board::ticket_glyph(app, ticket)
                .map(|(g, reg)| (g, super::card::register_style(&app.theme, reg)));
            let room = if matches!(app.mode, crate::app::Mode::Summary { .. }) {
                f.area()
            } else {
                area.rect
            };
            place(room, anchor, &title, &meta, glyph, Some(edge))
        }),
        LinkTarget::UnresolvedPr { ref spelling, reason } => {
            place_pr(area.rect, anchor, None, "", spelling, reason.words(), "")
        }
        _ if identity.is_some() => {
            let id = identity.as_ref().expect("recognized PR");
            let mut tip = None;
            app.pr_tip(id, |preview| {
                let reference = format!("{}{}", id.path, id.forge.label(id.number));
                tip = match preview {
                    PrTip::Details(pr) => {
                        let state = scrub(&pr.state);
                        let label = if state.is_empty() {
                            reference
                        } else {
                            format!("{reference} ∙ {state}")
                        };
                        place_pr(
                            area.rect,
                            anchor,
                            Some(edge),
                            &scrub(&pr.title),
                            &label,
                            "",
                            &summary(pr),
                        )
                    }
                    PrTip::Waiting => {
                        place_pr(area.rect, anchor, Some(edge), "", &reference, "loading…", "")
                    }
                    PrTip::Status(status) => {
                        place_pr(area.rect, anchor, Some(edge), "", &reference, status, "")
                    }
                };
            });
            tip
        }
        _ => None,
    };
    // An address is lit with a box or without one; a key with its tip.
    if chosen.is_some() || matches!(target, LinkTarget::Url(_)) {
        if let Some(pointed) = app.tip_pointed.borrow().as_ref() {
            light_key(f.buffer_mut(), &app.theme, &pointed.cells);
        }
    }
    let Some(tip) = chosen else {
        app.tip_rise.set(None);
        return None;
    };
    let now = (app.now)();
    let key = match &target {
        LinkTarget::Ticket(ticket) => crate::text::hash64(ticket),
        LinkTarget::Url(url) => crate::text::hash64(url),
        LinkTarget::UnresolvedPr { spelling, reason } => crate::text::hash64((spelling, reason)),
        _ => return None,
    };
    let began = match app.tip_rise.get() {
        Some((id, at)) if id == key => at,
        _ => {
            app.tip_rise.set(Some((key, now)));
            now
        }
    };
    let rise = if app.motion() {
        1.0 - (now.saturating_sub(began) as f32 / crate::theme::TIP_RISE_MS as f32).min(1.0)
    } else {
        0.0
    };
    let keys = (!matches!(target, LinkTarget::UnresolvedPr { .. })).then_some(edge);
    draw(f.buffer_mut(), app, &tip, keys, rise);
    Some(tip.rect)
}

fn scrub(word: &str) -> String {
    crate::text::one_line(&mesimon_core::text::scrub_cells(word, false))
}

fn summary(pr: &mesimon_core::command::PrItem) -> String {
    let mut parts = Vec::new();
    if !matches!(pr.pipeline.as_str(), "" | "unknown" | "none") {
        parts.push(format!("CI {}", scrub(&pr.pipeline)));
    }
    match pr.review.as_str() {
        "approved" => parts.push("approved".into()),
        "required" => parts.push("review required".into()),
        "changes_requested" => parts.push("changes requested".into()),
        _ => {}
    }
    if !pr.deployed.is_empty() {
        parts.push(format!("deployed {}", scrub(&pr.deployed.join(", "))));
    }
    parts.join(" ∙ ")
}

/// The surface's keys neither the board nor the key cache knows, queued
/// for `ResolveTicketKeys` (T-1584) once per table and board (a screen's
/// keys, hashed each frame): an archived
/// key in a note preview tips once its ticket is found.
fn want_keys(app: &App) {
    let Some(area) = app.tip_area.borrow().clone() else { return };
    let seen = (crate::text::hash64(&*area.keys), app.live_keys);
    if app.tip_wanted.get() == Some(seen) {
        return;
    }
    app.tip_wanted.set(Some(seen));
    for mark in area.keys.iter() {
        match mark {
            MarkedLink::Ticket(key) | MarkedLink::Forge { scope_key: Some(key), .. } => {
                app.want_key(key);
            }
            _ => {}
        }
    }
}

/// Who owns a tip this frame, and from which key it hangs. Nothing over
/// the surface (`uncovered`); then a live walk's ticket key, and only it; an
/// act's flash hangs none; with no pick, the key under the pointer, whose
/// cells it notes for a click (`App::tip_pointed`).
fn anchor(
    app: &App,
    marks: &super::pick::Marks,
) -> Option<(crate::app::TicketLink, Option<ulid::Ulid>, Anchor, TipArea)> {
    let area = app.tip_area.borrow().clone()?;
    if !uncovered(app) {
        return None;
    }
    match app.pick_drawn() {
        Some(None) => {
            let picked = app.picked_link()?;
            let scope_ticket = app.picked_link_scope().or(area.ticket);
            // The renderer marks every place the picked target is written;
            // the tip hangs from the first, one contiguous run of it.
            let cells = marks.picked.iter().copied().zip(marks.picked_next.iter().copied());
            let (y, x0, x1) = first_run(cells)?;
            if !area.rect.contains(Position { x: x0, y }) {
                return None;
            }
            let run = Run { y, x0, x1 };
            Some((picked, scope_ticket, Anchor { top: run, end: run, walked: true }, area))
        }
        Some(Some(_)) => None,
        None => {
            if !app.prefs.mouse {
                return None;
            }
            let (px, py) = app.pointer.get()?;
            if !area.rect.contains(Position { x: px, y: py }) {
                return None;
            }
            let (cells, place) = pointed(&marks.keys, area.rect, (px, py))?;
            // The mark's place in the layout's table is the finder's exact
            // spelling, read against the board as it is now: a key no ticket
            // wears (`T-01`) hangs none, and one whose ticket arrived since
            // the words were laid out (an archive loaded) hangs its own.
            let mut scope_ticket = area.ticket;
            let target = match area.keys.get(place as usize)? {
                MarkedLink::Subtask(_, id) => LinkTarget::Ticket(*id),
                MarkedLink::Ticket(key) => {
                    let ticket = app.key_ticket(key)?;
                    if Some(ticket) == area.ticket {
                        return None;
                    }
                    LinkTarget::Ticket(ticket)
                }
                MarkedLink::PrUrl(url) | MarkedLink::Url(url) => LinkTarget::Url(url.clone()),
                MarkedLink::Forge { reference, scope_key } => {
                    scope_ticket =
                        scope_key.as_deref().and_then(|k| app.key_ticket(k)).or(area.ticket);
                    app.resolve_pr_ref(scope_ticket, reference)?
                }
            };
            // What a ctrl+click's status names it by: the key, the address
            // or the reference as written.
            let text = match (&target, area.keys.get(place as usize)) {
                (_, Some(MarkedLink::Ticket(key) | MarkedLink::Subtask(key, _))) => key.clone(),
                (LinkTarget::Url(url), _) => url.clone(),
                (LinkTarget::UnresolvedPr { spelling, .. }, _) => spelling.clone(),
                _ => String::new(),
            };
            let link = crate::app::TicketLink { label: None, text, target };
            let pointed = crate::app::Pointed { cells, link: link.clone() };
            let rows = pointed.rows();
            let run = |&(y, x0, x1): &(u16, u16, u16)| Run { y, x0, x1 };
            let anchor = Anchor { top: run(rows.first()?), end: run(rows.last()?), walked: false };
            app.tip_pointed.replace(Some(pointed));
            Some((link, scope_ticket, anchor, area))
        }
    }
}

/// The first contiguous run of `cells` (in reading order) of one
/// occurrence, the parity beside each cell telling two that touch apart:
/// its row and its first and last cell.
fn first_run(mut cells: impl Iterator<Item = (Position, bool)>) -> Option<(u16, u16, u16)> {
    let (first, odd) = cells.next()?;
    let mut x1 = first.x;
    for (p, o) in cells {
        if p.y != first.y || p.x != x1 + 1 || o != odd {
            break;
        }
        x1 = p.x;
    }
    Some((first.y, first.x, x1))
}

/// The ticket key under the pointer at `at`: the link the renderer marked
/// there (`rich::ticket_marked`), resolved by the link finder before the
/// words were wrapped, so the cells say which ticket whatever their letters
/// are (`[T-1](T-2)` is T-2's, `界T-1` no key). Returns the key's number and
/// every cell in `area` wearing it: a number is one occurrence's, so they are
/// that occurrence's rows, all of them (T-2194).
fn pointed(
    keys: &[(Position, u32)],
    area: Rect,
    (x, y): (u16, u16),
) -> Option<(Vec<Position>, u32)> {
    let i = keys.binary_search_by(|(p, _)| (p.y, p.x).cmp(&(y, x))).ok()?;
    let n = keys[i].1;
    let cells = keys.iter().filter(|(p, k)| *k == n && area.contains(*p)).map(|(p, _)| *p);
    Some((cells.collect(), n))
}

/// The key under the pointer, lit as T-716's hover lights what it is over:
/// its ink a step up, underlined, on the hover ground where there is one,
/// on every row it has.
fn light_key(buf: &mut Buffer, theme: &Theme, cells: &[Position]) {
    for at in cells {
        let cell = &mut buf[*at];
        if let Some(fg) = theme.lift(cell.fg) {
            cell.fg = fg;
        }
        if let Some(bg) = theme.hover_bg() {
            cell.bg = bg;
        }
        cell.modifier.insert(Modifier::UNDERLINED);
        cell.underline_color = Color::Reset;
    }
}

/// A tip laid out: its box, which edge its notch is in and where, its
/// rows of words in their inks, and whether it hangs below the key.
#[derive(Debug, Clone, PartialEq)]
struct Tip {
    rect: Rect,
    below: bool,
    notch: u16,
    rows: Vec<(String, Row)>,
    /// The state glyph's ink (T-1834): the first row's first cell is the
    /// glyph, as the card's title row begins with it.
    mark: Option<Style>,
    /// The surface's words: the shadow is cut to them.
    area: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Title,
    Meta,
    Mixed(usize),
}

/// The box for `title` and `meta` hung from the key: the fullest that
/// fits, below the key first, then above it. Fullest is the title on up to
/// two rows over the column row; then the title on one; then one row,
/// `title ∙ COLUMN`. A surface with no room for even that, or too narrow
/// for a frame and a few letters, hangs none. `glyph` (T-1834) leads the
/// title in its own ink, as the card's does, and the rows under it stand
/// in by the glyph's two cells, as the card's do: `⠋ Fix the notch` over
/// `  IN PROGRESS 4m ∙ opus`.
fn place(
    area: Rect,
    a: Anchor,
    title: &str,
    meta: &str,
    glyph: Option<(char, Style)>,
    keys: Option<&str>,
) -> Option<Tip> {
    let max_w = MAX_W.min(area.width);
    if max_w < MIN_W {
        return None;
    }
    let text_w = (max_w - 4) as usize;
    // The glyph's cells, and what each row says before its words: the
    // glyph on the first, its blank under it on the rest.
    let lead = if glyph.is_some() { 2 } else { 0 };
    let words_w = text_w.saturating_sub(lead).max(1);
    let first = glyph.map(|(g, _)| format!("{g} ")).unwrap_or_default();
    let under = " ".repeat(lead);
    let meta = crate::text::truncate(meta, words_w);
    let titled = |rows: Vec<String>| -> Vec<(String, Row)> {
        rows.into_iter()
            .enumerate()
            .map(|(i, t)| (format!("{}{t}", if i == 0 { &first } else { &under }), Row::Title))
            .collect()
    };
    let column = (format!("{under}{meta}"), Row::Meta);
    let shapes: [Vec<(String, Row)>; 3] = [
        titled(wrap(title, words_w, 2)).into_iter().chain([column.clone()]).collect(),
        titled(vec![crate::text::truncate(title, words_w)]).into_iter().chain([column]).collect(),
        // One row: the title as far as it fits beside ` ∙ ` and the
        // column, and where even a letter of it does not, the column alone
        // (T-1834 review: a cut title's `~` pushed the tier past the edge).
        if meta.width() + 4 <= words_w {
            let head = crate::text::truncate(title, words_w - meta.width() - 3);
            titled(vec![format!("{head} ∙ {meta}")])
        } else {
            vec![(format!("{first}{meta}"), Row::Meta)]
        },
    ];
    let mut tip = place_rows(area, a, keys, max_w, shapes)?;
    tip.mark = glyph.map(|(_, style)| style);
    Some(tip)
}

fn place_pr(
    area: Rect,
    a: Anchor,
    keys: Option<&str>,
    title: &str,
    meta: &str,
    status: &str,
    summary: &str,
) -> Option<Tip> {
    let max_w = MAX_W.min(area.width);
    if max_w < MIN_W {
        return None;
    }
    let width = (max_w - 4) as usize;
    let meta = crate::text::truncate(meta, width);
    let status = crate::text::truncate(status, width);
    let two_lines: Vec<_> = if title.is_empty() {
        std::iter::once((meta.clone(), Row::Meta))
            .chain((!status.is_empty()).then_some((status.clone(), Row::Meta)))
            .collect()
    } else {
        wrap(title, width, 2)
            .into_iter()
            .map(|text| (text, Row::Title))
            .chain([(meta.clone(), Row::Meta)])
            .collect()
    };
    let full = two_lines
        .iter()
        .cloned()
        .chain((!summary.is_empty()).then(|| (crate::text::truncate(summary, width), Row::Meta)))
        .collect();
    let short = if title.is_empty() {
        two_lines.clone()
    } else {
        vec![(crate::text::truncate(title, width), Row::Title), (meta.clone(), Row::Meta)]
    };
    let one_line = if title.is_empty() {
        let combined = if status.is_empty() { meta } else { format!("{meta} ∙ {status}") };
        (crate::text::truncate(&combined, width), Row::Meta)
    } else if meta.width() + 4 < width {
        let head = crate::text::truncate(title, width - meta.width() - 3);
        (format!("{head} ∙ {meta}"), Row::Mixed(head.width()))
    } else {
        (meta, Row::Meta)
    };
    place_rows(area, a, keys, max_w, [full, two_lines, short, vec![one_line]])
}

fn place_rows(
    area: Rect,
    a: Anchor,
    keys: Option<&str>,
    max_w: u16,
    shapes: impl IntoIterator<Item = Vec<(String, Row)>>,
) -> Option<Tip> {
    let below_room = area.bottom().saturating_sub(a.end.y + 1);
    let above_room = a.top.y.saturating_sub(area.top());
    for rows in shapes {
        let h = rows.len() as u16 + 2;
        let words = rows.iter().map(|(t, _)| t.width()).max().unwrap_or(0) as u16;
        // Room for the keys (` enter open `) in the bottom edge on every
        // box, a rule cell clear of each corner (`keys_at`), whichever way
        // it hangs.
        let edge = keys.unwrap_or(KEYS).width() as u16;
        let w = (words + 4).max(edge + 7).min(max_w);
        let below = if h <= below_room {
            true
        } else if h <= above_room {
            false
        } else {
            continue;
        };
        let key = if below { a.end } else { a.top };
        let mid = key.x0 + (key.x1 - key.x0) / 2;
        let (x, w) = if keys.is_some() && !below {
            room_for_keys(area, key.x0, mid, w, max_w, edge)
        } else {
            (fit_x(area, key.x0, w), w)
        };
        let y = if below { key.y + 1 } else { key.y - h };
        let notch = mid.clamp(x + 1, x + w - 2);
        let rect = Rect { x, y, width: w, height: h };
        return Some(Tip { rect, below, notch, rows, mark: None, area });
    }
    None
}

/// The box's left edge: two cells left of the key, moved left to stay
/// inside the surface's words.
fn fit_x(area: Rect, x0: u16, w: u16) -> u16 {
    let x = x0.saturating_sub(2).max(area.left());
    if x + w > area.right() {
        area.right().saturating_sub(w).max(area.left())
    } else {
        x
    }
}

/// Where `enter open` stands in the bottom edge of a box at `x`, `w` wide,
/// with the notch at `notch` in that edge (`None`: it is in the top edge):
/// the first cell of ` enter open `, kept a rule cell clear of the corners
/// and of the notch. Right-aligned as a dialog's keys are; left of the notch
/// where that is the only room; `None` where neither side has it.
fn keys_at(x: u16, w: u16, notch: Option<u16>, edge: u16) -> Option<u16> {
    let seg = edge + 2;
    let right = (x + w).checked_sub(seg + 3).filter(|s| *s >= x + 2);
    let clear = |s: u16| notch.is_none_or(|n| n + 2 <= s || s + seg < n);
    right
        .filter(|s| clear(*s))
        .or_else(|| Some(x + 2).filter(|s| s + seg + 3 <= x + w && clear(*s)))
}

/// A walked box hung above its key has the notch in the edge its keys are
/// in: the box is widened, then moved, until ` enter open ` stands clear of
/// the notch (T-1576 review: a short title dropped them). Where the surface
/// is too narrow for both, the keys give way, never the notch.
fn room_for_keys(area: Rect, x0: u16, mid: u16, w: u16, max_w: u16, edge: u16) -> (u16, u16) {
    let seg = edge + 2;
    let mut w = w;
    loop {
        let x = fit_x(area, x0, w);
        let notch = mid.clamp(x + 1, x + w - 2);
        if keys_at(x, w, Some(notch), edge).is_some() {
            return (x, w);
        }
        // Room right of the notch: the box reaches past it by the keys.
        let reach = (notch + 2 + seg + 3).saturating_sub(x);
        let next = reach.max(w + 1).min(max_w);
        if next <= w {
            // As wide as it goes: try the keys left of the notch, by moving
            // the box right so the notch sits past them.
            let x = (notch.saturating_sub(seg + 3)).max(area.left());
            if x + w <= area.right()
                && keys_at(x, w, Some(notch), edge).is_some()
                && notch < x + w - 1
            {
                return (x, w);
            }
            return (fit_x(area, x0, w), w);
        }
        w = next;
    }
}

/// `text` wrapped by words into at most `rows` rows of `width` cells, the
/// last cut with `~` where words are left over. A word wider than a row is
/// cut where it stands.
fn wrap(text: &str, width: usize, rows: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut words = text.split_whitespace().peekable();
    while let Some(word) = words.next() {
        let fits = if line.is_empty() {
            word.width() <= width
        } else {
            line.width() + 1 + word.width() <= width
        };
        if fits {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
            continue;
        }
        if line.is_empty() {
            // Wider than a row on its own: cut where it stands, and it is
            // spent (T-1576 review: it was laid again on the next row).
            line = crate::text::truncate(word, width);
            continue;
        }
        if out.len() + 1 == rows {
            let rest: Vec<&str> = std::iter::once(word).chain(words).collect();
            let joined = format!("{line} {}", rest.join(" "));
            out.push(crate::text::truncate(&joined, width));
            return out;
        }
        out.push(std::mem::take(&mut line));
        if word.width() <= width {
            line.push_str(word);
        } else {
            line = crate::text::truncate(word, width);
        }
    }
    if !line.is_empty() || out.is_empty() {
        out.push(line);
    }
    out
}

/// The box onto the frame: its ground over every cell it covers, the
/// frame, the notch, the words, the keys (`enter open` walked, `^click
/// open` pointed), then the shadow; `rise` of the way back toward the
/// receded ink while it comes up.
fn draw(buf: &mut Buffer, app: &App, tip: &Tip, keys: Option<&str>, rise: f32) {
    let theme = &app.theme;
    let g = crate::glyphs::frame_set(theme.glyph_tier());
    let ground = theme.tip_ground();
    let Rect { x, y, width: w, height: h } = tip.rect;
    let rise_ink = |c: Option<Color>| c.map(|c| theme.recede_by(c, rise));
    let rise_ground = |c: Option<Color>| c.map(|c| theme.recede_ground_k(c, rise));
    let put = |buf: &mut Buffer, cx: u16, cy: u16, ch: &str, style: Style| {
        let cell = &mut buf[(cx, cy)];
        cell.reset();
        cell.set_symbol(ch);
        let style = Style {
            fg: rise_ink(style.fg),
            bg: rise_ground(ground).or(Some(Color::Reset)),
            ..style
        };
        cell.set_style(style);
    };
    // A wide letter whose second cell the box's left edge covers would be
    // left half drawn: it goes blank.
    if x > tip.area.left() {
        for cy in y..y + h {
            if buf[(x - 1, cy)].symbol().width() > 1 {
                buf[(x - 1, cy)].set_symbol(" ");
            }
        }
    }
    let frame = theme.tip_frame();
    // The edges and the inside, blank, on the ground.
    for cy in y..y + h {
        for cx in x..x + w {
            let top = cy == y;
            let bottom = cy == y + h - 1;
            let (left, right) = (cx == x, cx == x + w - 1);
            let ch = match (top, bottom, left, right) {
                (true, _, true, _) => g.tl,
                (true, _, _, true) => g.tr,
                (_, true, true, _) => g.bl,
                (_, true, _, true) => g.br,
                (true, _, _, _) | (_, true, _, _) => g.h,
                (_, _, true, _) | (_, _, _, true) => g.v,
                _ => ' ',
            };
            put(buf, cx, cy, ch.encode_utf8(&mut [0; 4]), frame);
        }
    }
    // The notch, turned toward the key: T-817's tee.
    let (ny, nch) = if tip.below { (y, g.up) } else { (y + h - 1, g.down) };
    put(buf, tip.notch, ny, nch.encode_utf8(&mut [0; 4]), frame);
    // The words, one cell in from the frame.
    for (i, (text, row)) in tip.rows.iter().enumerate() {
        let cy = y + 1 + i as u16;
        let mut cx = x + 2;
        for grapheme in unicode_segmentation::UnicodeSegmentation::graphemes(text.as_str(), true) {
            let gw = grapheme.width() as u16;
            if gw == 0 || cx + gw > x + w - 2 {
                break;
            }
            let at = (cx - x - 2) as usize;
            let style = match row {
                _ if i == 0 && at == 0 && tip.mark.is_some() => tip.mark.expect("checked"),
                Row::Title => theme.tip_title(),
                Row::Mixed(n) if at < *n => theme.tip_title(),
                Row::Meta | Row::Mixed(_) => theme.tip_meta(),
            };
            put(buf, cx, cy, grapheme, style);
            for tail in 1..gw {
                put(buf, cx + tail, cy, " ", style);
            }
            cx += gw;
        }
    }
    // The keys in the bottom edge, as a dialog's are: two cells of rule
    // before the corner. Not over the notch.
    let notch_below = (!tip.below).then_some(tip.notch);
    if let Some(keys) = keys {
        if let Some(s) = keys_at(x, w, notch_below, keys.width() as u16) {
            let kx = s + 1;
            put(buf, s, y + h - 1, " ", frame);
            for (i, ch) in keys.chars().enumerate() {
                let at = kx + i as u16;
                put(buf, at, y + h - 1, ch.encode_utf8(&mut [0; 4]), theme.tip_keys());
            }
            put(buf, kx + keys.width() as u16, y + h - 1, " ", frame);
        }
    }
    shadow(buf, theme, tip, rise);
}

/// The shadow: the column right of the box and, hung below, the row under
/// it, their ground taken darker and their ink receded, inside the
/// surface's words only. Hung above, the row under the box is the key's,
/// which keeps its look: the right column alone.
fn shadow(buf: &mut Buffer, theme: &Theme, tip: &Tip, rise: f32) {
    let Some(dark) = theme.tip_shadow() else { return };
    let dark = match theme.bg {
        Some(bg) => crate::theme::mix(bg, dark, rise),
        None => dark,
    };
    let Rect { x, y, width: w, height: h } = tip.rect;
    let mut cells: Vec<(u16, u16)> = (y + 1..y + h).map(|cy| (x + w, cy)).collect();
    if tip.below {
        cells.push((x + w, y + h));
        cells.extend((x + 1..x + w).map(|cx| (cx, y + h)));
    }
    for (cx, cy) in cells {
        if !tip.area.contains(Position { x: cx, y: cy }) {
            continue;
        }
        let cell = &mut buf[(cx, cy)];
        cell.bg = dark;
        cell.fg = theme.recede_by(cell.fg, 0.7);
        cell.modifier.remove(Modifier::BOLD);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_wraps_to_two_rows_and_is_cut_after() {
        assert_eq!(wrap("one two three", 20, 2), vec!["one two three"]);
        assert_eq!(wrap("one two three four", 9, 2), vec!["one two", "three fo~"]);
        assert_eq!(wrap("aaaaaaaaaaaaaa", 6, 2), vec!["aaaaa~"]);
        assert_eq!(wrap("", 6, 2), vec![""]);
        // A first word wider than a row is spent once: the next word is
        // the next row's, not the long word again (T-1576 review).
        let long = "x".repeat(50);
        assert_eq!(
            wrap(&format!("{long} fix"), 48, 2),
            vec![format!("{}~", "x".repeat(47)), "fix".into()]
        );
    }

    fn place_w(area: Rect, a: Anchor, title: &str, meta: &str) -> Option<Tip> {
        place(area, a, title, meta, None, None)
    }

    fn anchor_at(x0: u16, x1: u16, y: u16) -> Anchor {
        let run = Run { y, x0, x1 };
        Anchor { top: run, end: run, walked: true }
    }

    #[test]
    fn a_tip_hangs_below_then_above_then_shrinks_then_none() {
        let area = Rect { x: 0, y: 0, width: 80, height: 20 };
        let tip = place_w(area, anchor_at(10, 15, 2), "A title", "DONE for 2d").unwrap();
        assert!(tip.below);
        assert_eq!(tip.rect.y, 3);
        assert!((tip.rect.x..tip.rect.right()).contains(&tip.notch));
        assert_eq!(tip.notch, 12, "over the key's middle");
        // The key on the last row: above.
        let tip = place_w(area, anchor_at(10, 15, 19), "A title", "DONE for 2d").unwrap();
        assert!(!tip.below);
        assert_eq!(tip.rect.bottom(), 19);
        // Three rows free either side: one row, `title ∙ column`.
        let short = Rect { x: 0, y: 0, width: 80, height: 7 };
        let tip = place_w(short, anchor_at(10, 15, 3), "A title", "DONE for 2d").unwrap();
        assert_eq!(tip.rows, vec![("A title ∙ DONE for 2d".to_string(), Row::Title)]);
        // Two rows either side: none.
        let tiny = Rect { x: 0, y: 0, width: 80, height: 5 };
        assert_eq!(place_w(tiny, anchor_at(10, 15, 2), "A title", "DONE"), None);
        // Too narrow for a frame and its words.
        let thin = Rect { x: 0, y: 0, width: 10, height: 20 };
        assert_eq!(place_w(thin, anchor_at(1, 5, 2), "A title", "DONE"), None);
    }

    /// The state glyph (T-1834) leads the title in its own ink, as on the
    /// card, and every row under it stands in by the glyph's two cells;
    /// on a one-row tip it leads that row.
    #[test]
    fn the_glyph_leads_the_title_on_every_shape() {
        let ink = Style::default().fg(Color::Red);
        let a = anchor_at(10, 15, 2);
        let roomy = Rect { x: 0, y: 0, width: 80, height: 20 };
        let tip = place(roomy, a, "A title", "DONE ∙ opus", Some(('!', ink)), None).unwrap();
        let rows: Vec<&str> = tip.rows.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(rows, ["! A title", "  DONE ∙ opus"]);
        assert_eq!(tip.mark, Some(ink));
        // A title wrapped to two rows: the second stands under the first's words.
        let narrow = Rect { x: 0, y: 0, width: 16, height: 20 };
        let tip = place(narrow, a, "one two three four five", "DONE", Some(('!', ink)), None);
        let rows: Vec<String> = tip.unwrap().rows.into_iter().map(|(t, _)| t).collect();
        assert_eq!(rows, ["! one two", "  three fou~", "  DONE"]);
        let short = Rect { x: 0, y: 0, width: 80, height: 7 };
        let tip = place(short, anchor_at(10, 15, 3), "A title", "DONE", Some(('!', ink)), None);
        assert_eq!(tip.unwrap().rows, vec![("! A title ∙ DONE".to_string(), Row::Title)]);
        // No glyph, no mark, and the rows as they were.
        let tip = place(roomy, a, "A title", "TODO", None, None).unwrap();
        let rows: Vec<&str> = tip.rows.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!((rows, tip.mark), (vec!["A title", "TODO"], None));
    }

    /// The one-row tip never runs past its box (T-1834 review): a column
    /// with its tier that leaves no room for a letter of the title beside
    /// it stands alone after the glyph, whole; with room, the title is cut
    /// to fit and the row is exactly as wide as the words inside.
    #[test]
    fn a_one_row_tip_keeps_its_column_whole_inside_the_box() {
        let ink = Style::default().fg(Color::Red);
        let one_row = Rect { x: 0, y: 0, width: 80, height: 7 };
        let a = anchor_at(10, 15, 3);
        let title = "Long title that needs truncation";
        let text_w = (MAX_W - 4) as usize;
        for glyph in [Some(('⠋', ink)), None] {
            let lead = if glyph.is_some() { 2 } else { 0 };
            // 45 to 46 cells of column: no room for ` ∙ ` and a letter.
            for meta in [
                "WAITING FOR REVIEW for 15d ∙ claude-opus-high",
                "WAITING FOR REVIEWS for 15d ∙ claude-opus-high",
            ] {
                let tip = place(one_row, a, title, meta, glyph, None).unwrap();
                assert_eq!(tip.rows.len(), 1);
                let (row, _) = &tip.rows[0];
                assert!(row.width() <= text_w, "{row:?} is {} cells", row.width());
                assert!(row.ends_with(&crate::text::truncate(meta, text_w - lead)), "{row:?}");
            }
            // Room for the title's head: cut with `~`, the column whole.
            let tip =
                place(one_row, a, title, "IN PROGRESS for 15d ∙ carbon", glyph, None).unwrap();
            let (row, _) = &tip.rows[0];
            assert!(
                row.width() <= text_w && row.ends_with(" ∙ IN PROGRESS for 15d ∙ carbon"),
                "{row:?}"
            );
        }
        // A narrow surface: the column alone, cut with its own `~`.
        let narrow = Rect { x: 0, y: 0, width: 24, height: 7 };
        let tip = place(narrow, a, title, "IN PROGRESS for 15d ∙ opus", Some(('⠋', ink)), None);
        let (row, _) = &tip.unwrap().rows[0];
        assert_eq!(row.as_str(), "⠋ IN PROGRESS for 1~");
        assert!(row.width() <= 20);
    }

    /// Walked and hung above, the notch is in the keys' edge: a short
    /// title's box is widened until ` enter open ` stands clear of it.
    #[test]
    fn a_walked_tip_above_keeps_its_keys_clear_of_the_notch() {
        let area = Rect { x: 0, y: 0, width: 120, height: 20 };
        let a = anchor_at(30, 32, 19);
        for keys in [KEYS, CLICK_KEYS] {
            let tip = place(area, a, "T", "TODO for 2d", None, Some(keys)).unwrap();
            assert!(!tip.below);
            let edge = keys.width() as u16;
            let at = keys_at(tip.rect.x, tip.rect.width, Some(tip.notch), edge);
            let s = at.expect("the keys fit");
            let seg = edge + 2;
            assert!(tip.notch + 2 <= s || s + seg < tip.notch, "{tip:?} keys at {s}");
            assert_eq!(tip.notch, 31, "over the key");
            // With no keys the box keeps its own width.
            let plain = place(area, a, "T", "TODO for 2d", None, None).unwrap();
            assert!(plain.rect.width <= tip.rect.width);
        }
    }

    /// Below its key the notch is in the top edge; a short title's box
    /// still has the room for its keys (round 2).
    #[test]
    fn a_walked_tip_below_has_room_for_its_keys() {
        let area = Rect { x: 0, y: 0, width: 120, height: 20 };
        for keys in [KEYS, CLICK_KEYS] {
            let tip =
                place(area, anchor_at(30, 32, 2), "T", "TODO for 2d", None, Some(keys)).unwrap();
            assert!(tip.below);
            let edge = keys.width() as u16;
            assert!(keys_at(tip.rect.x, tip.rect.width, None, edge).is_some(), "{tip:?}");
        }
    }

    #[test]
    fn a_tip_near_the_right_edge_moves_left_and_keeps_its_notch_over_the_key() {
        let area = Rect { x: 0, y: 0, width: 60, height: 20 };
        let title = "a long title that runs past the width of any tip and on and on and on and on and on and on and on and on";
        let tip = place_w(area, anchor_at(52, 57, 2), title, "DONE for 2d").unwrap();
        assert_eq!(tip.rows.len(), 3);
        assert!(tip.rect.right() <= area.right());
        assert_eq!(tip.rect.width, MAX_W);
        assert_eq!(tip.notch, 54);
        assert!(tip.rows[1].0.ends_with('~'));
    }
}

#[cfg(test)]
mod pr_layout_tests {
    use super::*;

    #[test]
    fn pr_tip_discards_summary_then_fits_both_identity_and_title_on_one_row() {
        let run = Run { y: 0, x0: 3, x1: 8 };
        let anchor = Anchor { top: run, end: run, walked: true };
        let draw = |height| {
            place_pr(
                Rect::new(0, 0, 76, height),
                anchor,
                Some(KEYS),
                "Fix retry ordering",
                "group/api!66 ∙ draft",
                "",
                "CI passed ∙ approved ∙ deployed staging",
            )
        };
        let full = draw(6).unwrap();
        assert_eq!(full.rows.len(), 3);
        let shrunk = draw(5).unwrap();
        assert_eq!(shrunk.rows.len(), 2);
        assert_eq!(shrunk.rows[1].0, "group/api!66 ∙ draft");
        let one = draw(4).unwrap();
        assert_eq!(
            one.rows,
            vec![("Fix retry ordering ∙ group/api!66 ∙ draft".into(), Row::Mixed(18))]
        );
        assert!(draw(3).is_none());
    }
}
