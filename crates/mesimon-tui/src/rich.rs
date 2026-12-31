//! Rich text for the ticket page's PREVIEW zone (author 2026-08-31).
//!
//! An agent's reply IS markdown — headings, bullets, `code`, **emphasis**,
//! fenced blocks, the odd table — and the zone used to render the source:
//! asterisks and backticks on show, every newline flattened into one grey
//! paragraph by `peek::sanitize`. This module reads that markdown and draws
//! it, inside the board's own laws rather than a web renderer's:
//!
//! * **Value, weight, paint and space — nothing else.** 06 §5.1 bans SGR 2,
//!   3, 5 and 9 outright and reserves SGR 4 for the scope chip, so italic is
//!   NOT slant and strike is NOT a line through the glyphs: emphasis is a
//!   step up the grey ramp (`dim1 → base`), strong adds bold, struck text
//!   falls to `dim3`, and a code span is the elevated surface painted behind
//!   it. `test_no_banned_sgr` renders this zone, so the rule is enforced,
//!   not merely intended.
//! * **No new colour.** Everything rides `Theme::rest`, so the one saturated
//!   colour stays reserved for needs-you (L2 / D19).
//! * **No drawn structure.** `0x2500-0x259F` is banned board-wide, so a
//!   thematic break (`---`) is a BLANK ROW, not a rule, and a code block is a
//!   painted slab with no border.
//! * **Below the paint, the marker survives.** Where the profile has no
//!   elevated surface (chalk-256, mono), an inline code span keeps its
//!   backticks — the same call `pip()` makes for tag tints: abandon the
//!   treatment, never approximate it.
//!
//! Deliberately markdown-LITE, and parsed in one pass with no dependency:
//! this is a preview of one message in a ~15-row zone, not a document
//! viewer. What an agent reply or a ticket's notes actually use is here —
//! tables, task lists, quotes holding blocks, hard breaks; reference links,
//! footnotes, setext headings, indented code and HTML (bar `<br>`) are not.

use std::borrow::Cow;
use std::num::NonZeroU16;
use std::ops::Range;

use mesimon_core::text::{is_cell_hazard, scrub_cells};
use ratatui::buffer::{Buffer, Cell, CellDiffOption};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::glyphs::Tier;
use crate::theme::{Ground, Ramp, Theme};

/// Which surface the text is drawn on. Markdown's whole vocabulary here is
/// value and paint, and both are relative to the ground under them: on the
/// page the ramp is `rest` and code sits on the elevated surface; on the
/// elevated surface (the ticket page's header band, T-158) the ramp is `sel`
/// and code sinks back to the PAGE ground — the other surface is the only
/// other paint there is, and a slab in the band's own colour would vanish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Surface {
    Ground,
    Elevated,
}

/// What one newline inside a paragraph means. CommonMark's answer is a
/// space, and it is the right one for text wrapped by hand at a fixed width
/// — an agent's reply, the changelog. A person typing a note into a field
/// that wraps for them presses Enter to end a line, and reads it back the
/// way a GitHub comment does: as a break.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Newline {
    Space,
    Break,
}

impl Newline {
    /// A note's: `Break` when a person wrote it last — here (`local`), on a
    /// paired phone (`device:`) or as a teammate (`member:`) — and `Space`
    /// for an agent's or anything unknown, which is what it always was.
    pub(crate) fn of_note(meta: &mesimon_core::board::NoteMeta) -> Self {
        let by = meta.edited_by.as_str();
        if by == "local" || by.starts_with("device:") || by.starts_with("member:") {
            Newline::Break
        } else {
            Newline::Space
        }
    }
}

/// The ramp and the code paint for a surface.
struct Paint {
    ink: Ramp,
    code_bg: Option<ratatui::style::Color>,
    /// On paper, the ramp's quiet ink and the one that takes its place on a
    /// code slab, where it is under 4:1 (T-2181).
    code_ink: Option<(ratatui::style::Color, ratatui::style::Color)>,
}

impl Paint {
    fn of(theme: &Theme, surface: Surface) -> Self {
        let (mut ink, code_bg) = match (surface, theme.selected_bg) {
            (Surface::Elevated, Some(_)) => (theme.sel, theme.bg),
            _ => (theme.rest, theme.code_bg()),
        };
        let light = theme.ground() == Ground::Light;
        if light {
            // `Theme::quiet_words`, on either surface.
            ink.dim3 = ink.dim2;
        }
        let code_ink = (light && code_bg.is_some()).then_some((ink.dim2, ink.dim1));
        Paint { ink, code_bg, code_ink }
    }
    /// Inside a quote: the whole ramp one step down, so quoted text is a
    /// value step under its surroundings and a quote in a quote another —
    /// while its own emphasis still steps up from there.
    fn quoted(&self) -> Self {
        let r = self.ink;
        Paint { ink: Ramp { base: r.dim1, dim1: r.dim2, dim2: r.dim3, dim3: r.dim3 }, ..*self }
    }
    fn on_code(&self, fg: ratatui::style::Color) -> ratatui::style::Color {
        self.code_ink.filter(|(quiet, _)| *quiet == fg).map_or(fg, |(_, ink)| ink)
    }
    fn dim2(&self) -> Style {
        Style::default().fg(self.ink.dim2)
    }
    fn dim3(&self) -> Style {
        Style::default().fg(self.ink.dim3)
    }
}

/// Render `src` into at most `max_lines` lines of at most `width` cells, on
/// the page ground. A cut ends in the `~` marker — 07 §4.1's vocabulary,
/// same as `truncate`. The tests' form: every caller names its surface and
/// its newlines (`render_on`, `render_all`).
#[cfg(test)]
pub(crate) fn render(
    src: &str,
    width: usize,
    max_lines: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    render_on(src, width, max_lines, theme, Surface::Ground, Newline::Space)
}

/// `render`, on a chosen surface, reading newlines as `newline` says.
pub(crate) fn render_on(
    src: &str,
    width: usize,
    max_lines: usize,
    theme: &Theme,
    surface: Surface,
    newline: Newline,
) -> Vec<Line<'static>> {
    render_with((src, &[]), width, max_lines, theme, surface, newline, None)
}

fn render_with(
    (src, rows): (&str, &[crate::app::SummaryRow]),
    width: usize,
    max_lines: usize,
    theme: &Theme,
    surface: Surface,
    newline: Newline,
    selected: Option<&mesimon_core::links::Found>,
) -> Vec<Line<'static>> {
    if width == 0 || max_lines == 0 {
        return Vec::new();
    }
    let outer = MARKING.with(std::cell::Cell::get);
    if !outer {
        start_marking();
    }
    let paint = Paint::of(theme, surface);
    let mut out =
        Out { lines: Vec::new(), max: max_lines, width, theme, paint, cut: false, selected };
    out.blocks(blocks(src, newline, selected, rows));
    if !outer {
        stop_marking();
    }
    out.finish()
}

/// A marking pass begins: the occurrences counted afresh, the table empty.
fn start_marking() {
    OCC.with(|c| c.set(0));
    MARKED.with(|m| m.borrow_mut().clear());
    SCOPE_KEY.with(|s| *s.borrow_mut() = None);
    MARKING.with(|m| m.set(true));
}

fn stop_marking() {
    MARKING.with(|m| m.set(false));
    SCOPE_KEY.with(|s| *s.borrow_mut() = None);
}

/// `style` on one occurrence of `found`: picked where it is the selection,
/// else marked with its place in the render's table, where it has one.
fn found_style(
    style: Style,
    found: &mesimon_core::links::Found,
    selected: Option<&mesimon_core::links::Found>,
) -> Style {
    if selected == Some(found) {
        picked_at(style, fresh_occ())
    } else if let Some(n) = mark_link(found) {
        ticket_marked(style, n)
    } else {
        style
    }
}

/// Run a multi-part message layout (`head` + `body` + `cause_row`, or
/// `hand_rows`) under one shared `MARKING` pass, returning its unified
/// `MarkedLink` table.
pub(crate) fn with_marking<R>(f: impl FnOnce() -> R) -> (R, Vec<MarkedLink>) {
    start_marking();
    let out = f();
    stop_marking();
    (out, take_marked())
}

/// Mark only the exact `target_key` token (`CrownAct.ticket`) inside `text`
/// if it survived truncation intact, leaving any keys inside quoted titles
/// or `fit_title`-cut fragments unmarked.
pub(crate) fn style_target_key(
    text: &str,
    target_key: Option<&str>,
    style: Style,
    selected: Option<&mesimon_core::links::Found>,
) -> Vec<Span<'static>> {
    let Some(key) = target_key.filter(|k| !k.is_empty()) else {
        return vec![Span::styled(text.to_string(), style)];
    };
    let mut start = 0;
    for token in text.split_inclusive(char::is_whitespace) {
        let word = token.trim_end();
        if word == key || mesimon_core::links::strip_possessive(word) == Some(key) {
            let end = start + key.len();
            let found = mesimon_core::links::Found::Ticket(key.to_string());
            let marked_style = found_style(style, &found, selected);
            let mut spans = Vec::new();
            if start > 0 {
                spans.push(Span::styled(text[..start].to_string(), style));
            }
            spans.push(Span::styled(text[start..end].to_string(), marked_style));
            if end < text.len() {
                spans.push(Span::styled(text[end..].to_string(), style));
            }
            return spans;
        }
        start += token.len();
    }
    vec![Span::styled(text.to_string(), style)]
}

/// Mark bare links (`T-xxx`, PR shorthand, URLs, paths) on a plain-text line
/// while preserving its exact characters and `style` (`cause_row`).
pub(crate) fn style_plain_links(
    text: &str,
    style: Style,
    selected: Option<&mesimon_core::links::Found>,
) -> Vec<Span<'static>> {
    if text.is_empty() {
        return Vec::new();
    }
    plain_runs(text, selected)
        .into_iter()
        .map(|run| Span::styled(run.text, marked(style, run.emph)))
        .collect()
}

/// Plain text's links, its characters kept: a `[label](target)` is one link
/// as written (T-2194), as `links::extract` reads it, and every other word is
/// read on its own.
fn plain_runs(text: &str, selected: Option<&mesimon_core::links::Found>) -> Vec<Run> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let (mut from, mut i) = (0, 0);
    let prose = |out: &mut Vec<Run>, from: usize, to: usize| {
        let words: String = chars[from..to].iter().collect();
        let prefix: String = chars[from.saturating_sub(128)..from].iter().collect();
        out.extend(target_runs(&words, Emph::default(), selected, &prefix, true));
    };
    while i < chars.len() {
        let found = link_at(&chars, i).and_then(|(_, target, end)| {
            let raw: String = chars[target].iter().collect();
            mesimon_core::links::classify_target(&raw).map(|found| (found, end))
        });
        let Some((found, end)) = found else {
            i += 1;
            continue;
        };
        prose(&mut out, from, i);
        let chosen = Some(&found) == selected;
        let ticket = if chosen { None } else { mark_link(&found) };
        let occ = if chosen || ticket.is_some() { fresh_occ() } else { 0 };
        let emph = Emph { selected: chosen, ticket, occ, ..Emph::default() };
        out.push(Run { text: chars[i..end].iter().collect(), emph });
        (from, i) = (end, end);
    }
    prose(&mut out, from, chars.len());
    out
}

/// `text` wrapped to `width`, its bare links marked, each row with what it is
/// to the row above it. The links are found before the wrap (T-2194): an
/// address broken over three rows is one occurrence of the whole address on
/// all three, not its first row's part and then plain words.
pub(crate) fn wrap_plain_links(
    text: &str,
    width: usize,
    style: Style,
    selected: Option<&mesimon_core::links::Found>,
) -> Vec<Line<'static>> {
    let runs = plain_runs(text, selected);
    // The wrap moves blanks and nothing else, so letters pair up in order.
    let mut inks = runs
        .iter()
        .flat_map(|r| {
            let ink = marked(style, r.emph);
            r.text.chars().filter(|c| !c.is_whitespace()).map(move |_| ink)
        })
        .peekable();
    let mut last = style;
    wrap_met(text, width)
        .into_iter()
        .map(|(row, meets)| {
            let mut spans = Vec::new();
            for c in row.chars() {
                // A blank is a link's only between two letters of it.
                let ink = if c.is_whitespace() {
                    inks.peek().copied().filter(|next| *next == last)
                } else {
                    inks.next().inspect(|ink| last = *ink)
                };
                push_text(&mut spans, c.encode_utf8(&mut [0; 4]), ink.unwrap_or(style));
            }
            met(spans, meets)
        })
        .collect()
}

/// Render structured crown-wake events into concise, aligned rows with
/// walkable/hoverable worker keys, per-worker PR ref scope, and `  › ` hand quotes.
pub(crate) fn render_wake(
    events: &[mesimon_core::crownact::WakeEvent],
    width: usize,
    theme: &Theme,
    selected: Option<&mesimon_core::links::Found>,
    show_title: impl Fn(&str) -> bool,
) -> Vec<Line<'static>> {
    if width == 0 || events.is_empty() {
        return Vec::new();
    }
    let outer = MARKING.with(std::cell::Cell::get);
    if !outer {
        start_marking();
    }
    let paint = Paint::of(theme, Surface::Ground);
    let sep_word = if theme.glyph_tier() == Tier::Ascii { " . " } else { " \u{2219} " };
    let quote_prefix = if theme.glyph_tier() == Tier::Ascii { "  > " } else { "  \u{203A} " };
    let key_col = events
        .iter()
        .filter_map(|e| e.key.as_deref().map(UnicodeWidthStr::width))
        .max()
        .unwrap_or(0)
        .min(8);
    let mut lines = Vec::new();

    for ev in events {
        SCOPE_KEY.with(|s| *s.borrow_mut() = ev.key.clone());
        let (lead, hang) = match &ev.key {
            Some(k) => {
                let key_style = Style::default().fg(paint.ink.base).add_modifier(Modifier::BOLD);
                let found_k = mesimon_core::links::Found::Ticket(k.clone());
                let marked_k = found_style(key_style, &found_k, selected);
                let mut spans = vec![Span::styled(k.clone(), marked_k)];
                if let Some(t) = ev.title.as_deref().filter(|t| !t.is_empty() && show_title(k)) {
                    spans.push(Span::styled(
                        format!(" “{t}”  "),
                        Style::default().fg(paint.ink.dim1),
                    ));
                } else {
                    spans.push(Span::raw(" ".repeat(key_col.saturating_sub(k.width()) + 2)));
                }
                (spans, (key_col + 2).min(10).min(width / 3))
            }
            None => (Vec::new(), 0),
        };

        let mut runs = target_runs(&ev.summary, Emph::default(), selected, "", true);
        for q in &ev.qualifiers {
            runs.push(Run {
                text: sep_word.to_string(),
                emph: Emph { dead: true, ..Emph::default() },
            });
            runs.extend(target_runs(q, Emph { qual: true, ..Emph::default() }, selected, "", true));
        }
        for row in wrap(&runs, lead, hang, Role::Wake, width, &paint) {
            lines.push(row);
        }

        if let Some(quote) = &ev.quote {
            if width > 4 {
                let mut inner = Out {
                    lines: Vec::new(),
                    max: usize::MAX,
                    width: width - 4,
                    theme,
                    paint: Paint::of(theme, Surface::Ground),
                    cut: false,
                    selected,
                };
                inner.blocks(blocks(quote, Newline::Space, selected, &[]));
                while inner.lines.last().is_some_and(is_blank) {
                    inner.lines.pop();
                }
                for qline in inner.lines {
                    let lead_str = if is_blank(&qline) {
                        quote_prefix.trim_end().to_string()
                    } else {
                        quote_prefix.to_string()
                    };
                    let mut spans = vec![Span::styled(lead_str, paint.dim3())];
                    spans.extend(qline.spans);
                    lines.push(Line::from(spans));
                }
            }
        }
    }

    if outer {
        SCOPE_KEY.with(|s| *s.borrow_mut() = None);
    } else {
        stop_marking();
    }
    lines
}

/// Every line of `src` at `width`, unmarked: the caller owns the window and
/// says where the cut is (`mark_cut`). The ticket page's preview scrolls
/// through this; `render` stays the one-shot form for a zone that only ever
/// shows the top.
pub(crate) fn render_all(
    src: &str,
    width: usize,
    theme: &Theme,
    newline: Newline,
) -> Vec<Line<'static>> {
    render_on(src, width, usize::MAX, theme, Surface::Ground, newline)
}

/// The transcript's selected target is marked before wrapping, so its
/// label and address keep their identity across spans and rows.
pub(crate) fn render_all_with_link(
    src: &str,
    width: usize,
    theme: &Theme,
    newline: Newline,
    selected: &mesimon_core::links::Found,
) -> Vec<Line<'static>> {
    render_with((src, &[]), width, usize::MAX, theme, Surface::Ground, newline, Some(selected))
}

/// `render_all` or `render_all_with_link` on a chosen surface: the note
/// reader's dialog stands on the card's elevated surface (T-1152).
pub(crate) fn render_note(
    src: &str,
    rows: &[crate::app::SummaryRow],
    width: usize,
    theme: &Theme,
    surface: Surface,
    newline: Newline,
    selected: Option<&mesimon_core::links::Found>,
) -> Vec<Line<'static>> {
    render_with((src, rows), width, usize::MAX, theme, surface, newline, selected)
}

/// End `lines` in the `~` cut marker — the same mark `render` leaves when it
/// runs out of rows, for a window that stops short of the last one. Clips
/// the last row to make the cell if it has to.
pub(crate) fn mark_cut(lines: &mut [Line<'static>], width: usize, theme: &Theme) {
    let Some(last) = lines.last_mut() else { return };
    let w: usize = crate::ui::spans_width(&last.spans);
    if w >= width {
        clip(&mut last.spans, width.saturating_sub(1));
    }
    last.spans.push(Span::styled("~", theme.dim2()));
}

/// `src`'s words with the markdown taken off, for a surface that draws
/// plain text — the card's reply rows (T-893). The parse is this module's,
/// so a fence, a heading's `#`, emphasis, a code span's backticks and a
/// bullet go exactly where the page's rendering takes them; a fenced
/// block's lines stay, as words. A link keeps its label and drops its
/// target, which a card has no room to show. A quote keeps its `> `: on a
/// card it is the board's mark for the person's own words (`> {prompt}`).
/// One line per block, so `peek::wrap` reads each as a word break.
pub(crate) fn plain(src: &str) -> String {
    plain_of(&blocks(src, Newline::Space, None, &[]))
}

/// One line's words with its inline markdown taken off — `plain` for a
/// text that is not a document: a Summary box's label (T-893), whose
/// `# ` or `- ` is the person's words, not a heading or a bullet.
pub(crate) fn plain_inline(line: &str) -> String {
    let mut out = String::new();
    push_plain(&mut out, &inline(line, None));
    out
}

fn plain_of(bs: &[Block]) -> String {
    let mut out = String::new();
    plain_blocks(bs, &mut out);
    out
}

/// `runs`' text, a link's target left out.
fn push_plain(out: &mut String, runs: &[Run]) {
    for r in runs.iter().filter(|r| !r.emph.url) {
        debug_assert!(!r.text.contains('\x0b'));
        out.push_str(&r.text);
    }
}

fn plain_blocks(bs: &[Block], out: &mut String) {
    for b in bs {
        if !out.is_empty() && !matches!(b, Block::Blank) {
            out.push('\n');
        }
        match b {
            Block::Blank => {}
            Block::Head { runs: rs, .. } | Block::Para { runs: rs } => push_plain(out, rs),
            Block::Quote { blocks } => {
                out.push_str("> ");
                out.push_str(&plain_of(blocks));
            }
            Block::Item { marker, runs: rs, .. } => {
                if let Some(m) = marker {
                    out.push_str(m);
                    out.push(' ');
                }
                push_plain(out, rs);
            }
            Block::Code { rows, .. } => out.push_str(&rows.join("\n")),
            Block::Table { head, rows, .. } => {
                for row in std::iter::once(head).chain(rows) {
                    for cell in row {
                        push_plain(out, cell);
                        out.push(' ');
                    }
                    out.push('\n');
                }
            }
            Block::Raw { text } => out.push_str(text),
        }
    }
}

// ---------------------------------------------------------------------------
// parse
// ---------------------------------------------------------------------------

/// Which typographic role a run of text plays. Deliberately NOT a `Style`:
/// how a role reaches cells depends on the profile (a code span that cannot
/// be painted keeps its backticks instead), so the parse stays pure and the
/// theme decides last.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Emph {
    generated: bool,
    strong: bool,
    em: bool,
    code: bool,
    /// Original inline-code boundaries survive selection-style splits.
    code_start: bool,
    code_end: bool,
    /// A standalone lower block whose terminal advance can be one or two cells.
    block_ref: bool,
    /// `~~struck~~` — dead text, said with value (dim3), never SGR 9.
    dead: bool,
    /// Supporting wake qualifier (`dim2` under `Role::Wake`).
    qual: bool,
    /// The target half of a link: kept, because the page cannot follow one
    /// (`^k` lists the ticket's links and opens them, T-256 — this zone
    /// only reads).
    url: bool,
    /// Only the transcript's explicitly selected target.
    selected: bool,
    /// The ticket key this run is a link to (T-1576): its place in the
    /// render's own table of marked keys (`take_marked`), which holds the
    /// link finder's exact spelling. Resolved before wrapping, so a ticket
    /// key's tip under the pointer reads the link, never the letters
    /// (`[T-1](T-2)` is T-2's; `界T-1` is no key; `T-01` is `T-01`). One
    /// place per occurrence: two occurrences never share one.
    ticket: Option<u32>,
    /// Which occurrence of a marked target this run is part of (T-1576),
    /// counted within one render: the words of one link share it, so the
    /// blank between them is the link's; two occurrences side by side do
    /// not, so theirs is no one's and touching ones stay two runs.
    occ: u32,
}

thread_local! {
    /// The occurrences counted in the render under way (T-1576): reset at
    /// each render's start, so a handle lives no longer than its words.
    static OCC: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// The keys marked in the render under way (T-1576), by place: the
    /// render's own table, taken with its rows (`take_marked`) and kept, or
    /// dropped, with them. Nothing outlives the layout that marked it.
    static MARKED: std::cell::RefCell<Vec<MarkedLink>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Whether a render is under way: the plain-text walks (`plain`, a
    /// card's summary) mark nothing and keep no table.
    static MARKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Optional worker ticket short key (`T-803`) scoping bare PR/MR refs
    /// inside a crown wake row to that worker's PR set rather than the crown's.
    static SCOPE_KEY: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The most places one layout's table holds: what a mark's colour can say.
const MARK_PLACES: u32 = 1 << 17;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum MarkedLink {
    Subtask(String, ulid::Ulid),
    Ticket(String),
    Forge {
        reference: mesimon_core::links::ForgeRef,
        scope_key: Option<String>,
    },
    /// A pull request's address: its tip names it.
    PrUrl(String),
    /// Any other address (T-2194): lit and opened, with no tip.
    Url(String),
}

impl MarkedLink {
    fn from_found(found: &mesimon_core::links::Found) -> Option<Self> {
        use mesimon_core::links::Found;
        match found {
            Found::Ticket(key) => Some(Self::Ticket(key.clone())),
            Found::Forge(reference) => Some(Self::Forge {
                reference: reference.clone(),
                scope_key: SCOPE_KEY.with(|s| s.borrow().clone()),
            }),
            Found::Url(url) if mesimon_core::forge::PrIdentity::from_url(url).is_some() => {
                Some(Self::PrUrl(url.clone()))
            }
            Found::Url(url) => Some(Self::Url(url.clone())),
            _ => None,
        }
    }
}

/// A place in the render's table for one occurrence.
fn mark_link(found: &mesimon_core::links::Found) -> Option<u32> {
    if !MARKING.with(std::cell::Cell::get) {
        return None;
    }
    mark_target(MarkedLink::from_found(found)?)
}

fn mark_target(link: MarkedLink) -> Option<u32> {
    MARKED.with(|m| {
        let mut m = m.borrow_mut();
        let n = m.len() as u32;
        (n < MARK_PLACES).then(|| {
            m.push(link);
            n
        })
    })
}

/// The table of links the last render marked, taken with its rows.
pub(crate) fn take_marked() -> Vec<MarkedLink> {
    MARKED.with(|m| std::mem::take(&mut *m.borrow_mut()))
}

/// Gathers the ticket marks of the rows a window shows into one table the
/// size of what is on screen (T-1576), however long the document: each row
/// names places in its own layout's table, and `remap` makes them name
/// places in this one. One occurrence keeps one place across its spans and
/// rows; a mark whose layout's table lacks its place, or one past what a
/// mark can say, loses its mark and never borrows another key.
#[derive(Default)]
pub(crate) struct Gathered {
    pub keys: Vec<MarkedLink>,
    seen: std::collections::HashMap<(usize, u32), u32>,
}

impl Gathered {
    /// `line`'s marks, read in `table` (layout `id`'s), made to name places
    /// in `self.keys`.
    pub(crate) fn remap(&mut self, line: &mut Line<'static>, id: usize, table: &[MarkedLink]) {
        for span in &mut line.spans {
            let Some(n) = span.style.underline_color.and_then(ticket_mark_of) else { continue };
            let place = match self.seen.get(&(id, n)) {
                Some(p) => Some(*p),
                None => match (table.get(n as usize), u32::try_from(self.keys.len()).ok()) {
                    (Some(key), Some(p)) if p < MARK_PLACES => {
                        self.keys.push(key.clone());
                        self.seen.insert((id, n), p);
                        Some(p)
                    }
                    _ => None,
                },
            };
            span.style = match place {
                Some(p) => ticket_marked(span.style, p),
                None => {
                    let mut st = span.style.remove_modifier(Modifier::UNDERLINED);
                    st.underline_color = None;
                    st
                }
            };
        }
    }
}

/// A fresh occurrence for a marked target's runs, in this render.
fn fresh_occ() -> u32 {
    OCC.with(|c| {
        let n = c.get().wrapping_add(1).max(1);
        c.set(n);
        n
    })
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Run {
    text: String,
    emph: Emph,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    Body,
    Head(u8),
    Wake,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Block {
    Blank,
    Head {
        level: u8,
        runs: Vec<Run>,
    },
    Para {
        runs: Vec<Run>,
    },
    /// Everything a `>` holds — paragraphs, a list, a fence, another quote
    /// — parsed as a document of its own and drawn behind the mark.
    Quote {
        blocks: Vec<Block>,
    },
    /// `marker: None` is a bullet — which glyph that is belongs to the
    /// tier, not to the parse. `task` is a GFM task item's box: ticked or
    /// not.
    Item {
        marker: Option<String>,
        indent: usize,
        task: Option<bool>,
        runs: Vec<Run>,
    },
    /// A fenced block. The info string is not drawn: naming the language
    /// costs a whole row of a 15-row zone and the slab already says "this
    /// is code". Its first word is kept for a shell fence's commands
    /// (T-1141), which the transcript and the reader select.
    Code {
        info: String,
        rows: Vec<String>,
    },
    /// A pipe table: a header row, the delimiter row under it (dropped — with
    /// rules banned, the header is marked by weight instead) and its body.
    /// Every cell is parsed inline and every row holds exactly the header's
    /// column count, padded or cut the way GFM does.
    Table {
        head: Vec<Vec<Run>>,
        align: Vec<Align>,
        rows: Vec<Vec<Vec<Run>>>,
    },
    /// A pipe line with no delimiter row under it: not a table, but its
    /// columns may be spaced by hand, so it is kept verbatim, not reflowed.
    Raw {
        text: String,
    },
}

/// A table column's alignment, as its delimiter cell spells it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Align {
    Left,
    Center,
    Right,
}

/// What is still being accumulated when the next line arrives. A quote
/// keeps its lines as written (one `>` off, trailing spaces kept — they may
/// be a hard break) for the parse it gets of its own.
enum Pending<'a> {
    None,
    Para(Vec<String>),
    Quote(Vec<String>),
    Item {
        marker: Option<String>,
        indent: usize,
        task: Option<bool>,
        lines: Vec<String>,
        child: Option<&'a crate::app::SummaryChild>,
    },
}

fn blocks(
    src: &str,
    newline: Newline,
    selected: Option<&mesimon_core::links::Found>,
    summary: &[crate::app::SummaryRow],
) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut pending = Pending::None;
    let mut fence: Option<(char, usize, String, Vec<String>)> = None;

    // Indexed, because a table is only a table if the line under its header
    // is a delimiter row.
    let lines: Vec<&str> = src.lines().collect();
    let mut at = 0;
    while at < lines.len() {
        let raw = lines[at];
        at += 1;
        // Inside a fence every line is verbatim until the closing marker.
        if let Some((ch, len, _, rows)) = fence.as_mut() {
            if mesimon_core::links::fence_closes(raw, *ch, *len) {
                let (_, _, info, rows) = fence.take().expect("fence open");
                out.push(Block::Code { info, rows });
            } else {
                rows.push(raw.to_string());
            }
            continue;
        }
        if let Some((ch, len, info)) = mesimon_core::links::fence_open(raw) {
            flush(&mut pending, &mut out, newline, selected);
            fence = Some((ch, len, info.to_string(), Vec::new()));
            continue;
        }
        let trimmed = raw.trim_end();
        let body = trimmed.trim_start();
        let indent = trimmed.len() - body.len();

        if body.chars().all(|c| c.is_whitespace() || is_cell_hazard(c)) {
            flush(&mut pending, &mut out, newline, selected);
            out.push(Block::Blank);
            continue;
        }
        // A thematic break is a blank row: rules are drawn structure (L1).
        if is_break(body) {
            flush(&mut pending, &mut out, newline, selected);
            out.push(Block::Blank);
            continue;
        }
        if let Some((level, text)) = heading(body) {
            flush(&mut pending, &mut out, newline, selected);
            out.push(Block::Head { level, runs: inline(text, selected) });
            continue;
        }
        if let Some(align) = table_head(body, lines.get(at).copied()) {
            flush(&mut pending, &mut out, newline, selected);
            at += 1; // the delimiter row
            let n = align.len();
            let row = |line: &str| -> Vec<Vec<Run>> {
                let mut cs: Vec<Vec<Run>> =
                    cells(line).iter().map(|c| inline(c, selected)).collect();
                cs.resize(n, Vec::new());
                cs
            };
            let head = row(body);
            let end = at + table_rows(&lines[at..]);
            let rows = lines[at..end].iter().map(|l| row(l.trim())).collect();
            at = end;
            out.push(Block::Table { head, align, rows });
            continue;
        }
        if body.starts_with('|') {
            flush(&mut pending, &mut out, newline, selected);
            out.push(Block::Raw { text: body.to_string() });
            continue;
        }
        let row = summary
            .binary_search_by_key(&(at - 1), |r| r.line)
            .ok()
            .map(|i| &summary[i])
            .filter(|r| r.child.is_some());
        if let Some((marker, text)) = list_marker(body, row.is_some()) {
            flush(&mut pending, &mut out, newline, selected);
            // Two source spaces per level, capped: a deep tree would spend
            // the whole column on indent.
            let depth = (indent / 2).min(3);
            let (task, text) = task_box(text);
            pending = Pending::Item {
                marker,
                indent: depth * 2,
                task: row.map(|r| r.done).or(task),
                child: row.and_then(|r| r.child.as_ref()),
                lines: vec![line_text(raw, text)],
            };
            continue;
        }
        if let Some(text) = quote_line(raw.trim_start()) {
            match &mut pending {
                Pending::Quote(lines) => lines.push(text.to_string()),
                _ => {
                    flush(&mut pending, &mut out, newline, selected);
                    pending = Pending::Quote(vec![text.to_string()]);
                }
            }
            continue;
        }
        // Plain text: markdown's lazy continuation — it belongs to whatever
        // paragraph is open (a list item's second line, a quote's), else it
        // starts one. A quote whose last line was blank has no paragraph
        // open, so the text starts a paragraph after it.
        match &mut pending {
            Pending::Quote(lines) if lines.last().is_some_and(|l| !l.trim().is_empty()) => {
                lines.push(raw.trim_start().to_string())
            }
            Pending::Para(lines) | Pending::Item { lines, .. } => lines.push(line_text(raw, body)),
            _ => {
                flush(&mut pending, &mut out, newline, selected);
                pending = Pending::Para(vec![line_text(raw, body)]);
            }
        }
    }
    if let Some((_, _, info, rows)) = fence.take() {
        out.push(Block::Code { info, rows }); // unterminated fence: show it anyway
    }
    flush(&mut pending, &mut out, newline, selected);
    out
}

fn flush(
    pending: &mut Pending<'_>,
    out: &mut Vec<Block>,
    newline: Newline,
    selected: Option<&mesimon_core::links::Found>,
) {
    match std::mem::replace(pending, Pending::None) {
        Pending::None => {}
        Pending::Para(lines) => {
            out.push(Block::Para { runs: inline(&joined(&lines, newline), selected) })
        }
        Pending::Quote(mut lines) => {
            // A GitHub alert (`> [!NOTE]`) names itself on its own first
            // line: the name in weight, on a line of its own. No colour —
            // the accent is needs-you's, and a warning in a note is not.
            if let Some(kind) = lines.first().and_then(|l| alert(l)) {
                lines[0] = format!("**{kind}**\\");
            }
            out.push(Block::Quote { blocks: blocks(&lines.join("\n"), newline, selected, &[]) })
        }
        Pending::Item { marker, indent, task, lines, child } => {
            let mut runs = if let Some(child) = child {
                // The key alone is a target. The title is a literal run, never Markdown.
                let key = lines[0].trim();
                let target = mesimon_core::links::Found::Ticket(key.into());
                let mut emph = Emph::default();
                if let crate::app::SummaryChild::Linked { id, .. } = child {
                    emph.occ = fresh_occ();
                    emph.selected = selected == Some(&target);
                    if !emph.selected {
                        emph.ticket = mark_target(MarkedLink::Subtask(key.into(), *id));
                    }
                }
                let mut runs = vec![
                    Run { text: key.into(), emph },
                    Run {
                        text: format!(" {}", child.caption(usize::MAX)),
                        emph: Emph { generated: true, ..Default::default() },
                    },
                ];
                let rest = joined(&lines, newline);
                runs.extend(inline(&rest[lines[0].trim_end().len()..], selected));
                runs
            } else {
                inline(&joined(&lines, newline), selected)
            };
            if task == Some(true) {
                // A ticked item is read last: the de-emphasis token, like
                // struck text, so what is left to do is what stands out.
                for r in &mut runs {
                    r.emph.dead = true;
                }
            }
            out.push(Block::Item { marker, indent, task, runs })
        }
    }
}

/// A paragraph's source lines as one string for `inline`: joined by a space
/// or, where `newline` says so, by a break — and a line that ends in its own
/// hard break (`line_text`) is never joined by a second one.
fn joined(lines: &[String], newline: Newline) -> String {
    let mut s = String::new();
    for l in lines {
        if !s.is_empty() && !s.ends_with('\n') {
            s.push(if newline == Newline::Break { '\n' } else { '\x0b' });
        }
        s.push_str(l);
    }
    s
}

/// One line of a paragraph's text, with CommonMark's hard break — two
/// trailing spaces, or a trailing backslash (dropped) — spelt `\n`, which
/// is what `words` breaks a line on. `body` is the line trimmed; `raw` still
/// has the spaces.
fn line_text(raw: &str, body: &str) -> String {
    if let Some(rest) = body.strip_suffix('\\') {
        if !rest.ends_with('\\') {
            return format!("{rest}\n");
        }
    }
    if raw.ends_with("  ") {
        return format!("{body}\n");
    }
    body.to_string()
}

/// `[ ] rest` / `[x] rest` at the head of a list item → (ticked?, rest).
fn task_box(text: &str) -> (Option<bool>, &str) {
    for (mark, done) in [("[ ] ", false), ("[x] ", true), ("[X] ", true)] {
        if let Some(rest) = text.strip_prefix(mark) {
            return (Some(done), rest);
        }
    }
    (None, text)
}

/// A quote's first line naming a GitHub alert → the alert's name.
fn alert(line: &str) -> Option<&'static str> {
    let kind = line.trim().strip_prefix("[!")?.strip_suffix(']')?;
    ["Note", "Tip", "Important", "Warning", "Caution"]
        .into_iter()
        .find(|k| k.eq_ignore_ascii_case(kind))
}

pub(crate) fn is_break(body: &str) -> bool {
    for ch in ['-', '*', '_'] {
        let n = body.chars().filter(|c| *c == ch).count();
        if n >= 3 && body.chars().all(|c| c == ch || c == ' ') {
            return true;
        }
    }
    false
}

/// Is `body` a table's header row — is `next` a delimiter row with as many
/// cells as it has? Both must carry a pipe, or `text` over `---` (a setext
/// heading, drawn here as text and a break) would read as a one-column table.
fn table_head(body: &str, next: Option<&str>) -> Option<Vec<Align>> {
    let next = next?.trim();
    if !body.contains('|') || !next.contains('|') {
        return None;
    }
    let align = cells(next)
        .iter()
        .map(|c| {
            let dashes = c.trim_start_matches(':').trim_end_matches(':');
            if dashes.is_empty() || !dashes.chars().all(|ch| ch == '-') {
                return None;
            }
            Some(match (c.starts_with(':'), c.ends_with(':')) {
                (true, true) => Align::Center,
                (false, true) => Align::Right,
                _ => Align::Left,
            })
        })
        .collect::<Option<Vec<Align>>>()?;
    (cells(body).len() == align.len()).then_some(align)
}

/// How many of `lines`, those under a table's delimiter row, are its rows:
/// it runs to the first line that cannot be one.
fn table_rows(lines: &[&str]) -> usize {
    lines
        .iter()
        .take_while(|l| {
            let l = l.trim();
            l.contains('|') && mesimon_core::links::fence_open(l).is_none()
        })
        .count()
}

/// The table `lines` begin with, set in `width`, and how many of them it is;
/// `None` where they begin with none. For a hand's detail, which lays its
/// other lines itself (T-2037).
pub(crate) fn leading_table(
    lines: &[&str],
    width: usize,
    theme: &Theme,
    selected: Option<&mesimon_core::links::Found>,
) -> Option<(Vec<Line<'static>>, usize)> {
    table_head(lines.first()?.trim(), lines.get(1).copied())?;
    let n = 2 + table_rows(&lines[2..]);
    let src = lines[..n].join("\n");
    let paint = Paint::of(theme, Surface::Ground);
    let mut out =
        Out { lines: Vec::new(), max: usize::MAX, width, theme, paint, cut: false, selected };
    // Share the hand's marking pass with the prose around the table.
    out.blocks(blocks(&src, Newline::Break, selected, &[]));
    Some((out.finish(), n))
}

/// One line's inline markdown as styled letters, its link marks kept and its
/// runs of spaces kept, for a hand's detail (T-2037): bold and code in the
/// strong ink, emphasis and a link's label a step up, a struck word and a
/// link's address a step down.
pub(crate) fn letters(text: &str, ink: Style, theme: &Theme) -> Vec<(char, Style)> {
    let mut out = Vec::new();
    for r in inline(text, None) {
        let e = r.emph;
        let style = if e.dead || e.url {
            ink.patch(theme.quiet_words())
        } else if e.strong || e.code {
            ink.patch(theme.base()).add_modifier(Modifier::BOLD)
        } else if e.em {
            ink.patch(theme.base())
        } else {
            ink
        };
        let style = marked(style, e);
        out.extend(r.text.chars().map(|c| (if c == '\n' { ' ' } else { c }, style)));
    }
    out
}

/// A table row's cells, trimmed: split on every pipe but an escaped one
/// (`\|` stays in the cell for `inline` to unescape), the outer pipes
/// optional.
fn cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = match t.strip_suffix('|') {
        Some(rest) if !rest.ends_with('\\') => rest,
        _ => t,
    };
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut escaped = false;
    for c in t.chars() {
        if c == '|' && !escaped {
            out.push(std::mem::take(&mut cur).trim().to_string());
        } else {
            cur.push(c);
        }
        escaped = c == '\\' && !escaped;
    }
    out.push(cur.trim().to_string());
    out
}

pub(crate) fn heading(body: &str) -> Option<(u8, &str)> {
    let n = body.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&n) {
        let rest = body[n..].strip_prefix(' ')?;
        return Some((n as u8, rest.trim_end_matches(['#', ' '])));
    }
    None
}

fn quote_line(body: &str) -> Option<&str> {
    let rest = body.strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

/// `- x`, `* x`, `+ x`, `1. x`, `2) x` → (marker as rendered, the text).
fn list_marker(body: &str, child: bool) -> Option<(Option<String>, &str)> {
    for m in ['-', '*', '+'] {
        if let Some(rest) = body.strip_prefix(m) {
            if let Some(text) = rest.strip_prefix(' ') {
                return Some((None, text));
            }
        }
    }
    let digits = body.chars().take_while(char::is_ascii_digit).count();
    if (1..=if child { 9 } else { 3 }).contains(&digits) {
        let rest = &body[digits..];
        for sep in ['.', ')'] {
            if let Some(text) = rest.strip_prefix(sep).and_then(|r| r.strip_prefix(' ')) {
                return Some((Some(format!("{}{sep}", &body[..digits])), text));
            }
        }
    }
    None
}

// -- inline -----------------------------------------------------------------

/// Split bare targets before wrapping. Classification is the Links parser's;
/// punctuation and neighboring prose retain their original styling.
fn target_runs(
    text: &str,
    emph: Emph,
    selected: Option<&mesimon_core::links::Found>,
    prefix: &str,
    shorthand: bool,
) -> Vec<Run> {
    use mesimon_core::links::classify_word;
    let mut out = Vec::new();
    let mut from = 0;
    let mut offset = 0;
    let mut line = prefix.to_owned();
    let words = |text: &str| text.replace('\x0b', " ");
    for token in text.split_inclusive(char::is_whitespace) {
        let mark = classify_word(token.trim_end(), &line, shorthand).and_then(|found| {
            let style = if Some(&found) == selected {
                Emph { selected: true, occ: fresh_occ(), ..emph }
            } else {
                let place = mark_link(&found)?;
                Emph { ticket: Some(place), occ: fresh_occ(), ..emph }
            };
            let needle = found.spelling();
            let start = offset + token.find(&needle)?;
            Some((start, start + needle.len(), style))
        });
        if let Some((start, end, marked)) = mark {
            if start > from {
                out.push(Run { text: words(&text[from..start]), emph });
            }
            out.push(Run { text: text[start..end].into(), emph: marked });
            from = end;
        }
        offset += token.len();
        if token.ends_with(line_break) {
            line.clear();
        } else {
            line.push_str(token);
            if line.len() > 256 {
                let mut cut = line.len() - 128;
                while !line.is_char_boundary(cut) {
                    cut += 1;
                }
                line.drain(..cut);
            }
        }
    }
    if from < text.len() {
        out.push(Run { text: words(&text[from..]), emph });
    }
    out
}

fn command_runs(
    text: &str,
    command: &str,
    emph: Emph,
    selected: Option<&mesimon_core::links::Found>,
) -> Vec<Run> {
    let chosen = matches!(selected, Some(mesimon_core::links::Found::Command(c)) if c == command);
    let lead = text.len() - command.len();
    if !chosen {
        return vec![Run { text: text.into(), emph }];
    }
    let mut out = Vec::new();
    if lead > 0 {
        out.push(Run { text: text[..lead].into(), emph });
    }
    out.push(Run { text: text[lead..].into(), emph: Emph { selected: true, ..emph } });
    out
}

fn mark_literal(
    spans: Vec<Span<'static>>,
    selected: Option<&mesimon_core::links::Found>,
) -> Vec<Span<'static>> {
    spans
        .into_iter()
        .flat_map(|span| {
            target_runs(&span.content, Emph::default(), selected, "", false)
                .into_iter()
                .map(move |run| Span::styled(run.text, marked(span.style, run.emph)))
        })
        .collect()
}

/// A literal row keeps its geometry. Mark on the full source first, then
/// clip the styled spans; the existing cut marker also marks a selected
/// target that extends past the cut, including one wholly beyond it.
fn literal(
    text: &str,
    width: usize,
    style: Style,
    selected: Option<&mesimon_core::links::Found>,
) -> Vec<Span<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let spans = mark_literal(vec![Span::styled(text.to_string(), style)], selected);
    fit(spans, width, style)
}

/// A row of the selected command (T-1141): its indent and prompt as
/// written (`! ` one only in an untagged fence, `bang`), the rest marked,
/// then clipped as every literal row is.
fn command_row(text: &str, width: usize, style: Style, bang: bool) -> Vec<Span<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let body = text.trim_start();
    let prompts: &[&str] = if bang { &["$ ", "% ", "> ", "! "] } else { &["$ ", "% ", "> "] };
    let lead = text.len() - body.len()
        + prompts.iter().find(|p| body.starts_with(**p)).map_or(0, |p| p.len());
    let (lead, rest) = text.split_at(lead);
    let spans =
        vec![Span::styled(lead.to_string(), style), Span::styled(rest.to_string(), picked(style))];
    fit(spans, width, style)
}

/// Keep link and command matching on the source. Only the text that will
/// occupy cells loses box and block characters under the existing width rule.
fn cell_text(text: &str) -> Cow<'_, str> {
    if text.chars().any(is_cell_hazard) {
        Cow::Owned(scrub_cells(text, true))
    } else {
        Cow::Borrowed(text)
    }
}

/// `text`'s styled spans in `width`: whole when they fit, else clipped with
/// the `~` cut, which is itself marked when a marked span runs past it.
fn fit(mut spans: Vec<Span<'static>>, width: usize, style: Style) -> Vec<Span<'static>> {
    for span in &mut spans {
        if let Cow::Owned(clean) = cell_text(&span.content) {
            span.content = clean.into();
        }
    }
    if crate::ui::spans_width(&spans) > width {
        let budget = width - 1;
        let mut end = 0;
        let hidden_selection = spans.iter().any(|span| {
            end += span.content.width();
            end > budget && is_picked(span.style)
        });
        clip(&mut spans, budget);
        let mark = if hidden_selection { picked(style) } else { style };
        spans.push(Span::styled("~", mark));
    }
    spans
}

fn push_run(
    out: &mut Vec<Run>,
    cur: &mut String,
    emph: Emph,
    selected: Option<&mesimon_core::links::Found>,
    preceding: &[char],
) {
    if !cur.is_empty() {
        let start = preceding.len().saturating_sub(cur.chars().count());
        let prefix: String = preceding[start.saturating_sub(128)..start].iter().collect();
        out.extend(target_runs(&std::mem::take(cur), emph, selected, &prefix, true));
    }
}

fn delim_len(chars: &[char], i: usize) -> usize {
    let c = chars[i];
    let n = chars[i..].iter().take_while(|x| **x == c).count();
    match c {
        '~' if n >= 2 => 2,
        '~' => 0,
        _ if n >= 2 => 2,
        _ => 1,
    }
}

/// A delimiter opens only when it hugs the text to its right — and `_` also
/// refuses to open inside a word, or `snake_case_names` would come out
/// emphasised, which is exactly what agent replies are full of.
fn opens(chars: &[char], i: usize, len: usize) -> bool {
    let after = chars.get(i + len);
    let ok = after.is_some_and(|c| !c.is_whitespace());
    if chars[i] == '_' {
        return ok
            && !i.checked_sub(1).and_then(|p| chars.get(p)).is_some_and(|c| c.is_alphanumeric());
    }
    ok
}

fn closes(chars: &[char], i: usize, len: usize) -> bool {
    let before = i.checked_sub(1).and_then(|p| chars.get(p));
    let ok = before.is_some_and(|c| !c.is_whitespace());
    if chars[i] == '_' {
        return ok && !chars.get(i + len).is_some_and(|c| c.is_alphanumeric());
    }
    ok
}

/// How many `ch` run from `i`.
fn run_len(chars: &[char], i: usize) -> usize {
    chars[i..].iter().take_while(|x| **x == chars[i]).count()
}

/// Does a valid closer for this delimiter exist ahead? An opener with none is
/// literal text (`5 * 3` must not eat the rest of the line). A longer run
/// closes a shorter opener: `***` ends `*` and `**` both.
fn has_closer(chars: &[char], from: usize, ch: char, len: usize) -> bool {
    let mut i = from;
    while i < chars.len() {
        if chars[i] == ch && run_len(chars, i) >= len && closes(chars, i, len) {
            return true;
        }
        i += 1;
    }
    false
}

fn flag(emph: &mut Emph, ch: char, len: usize) -> &mut bool {
    match (ch, len) {
        ('~', _) => &mut emph.dead,
        (_, 2) => &mut emph.strong,
        _ => &mut emph.em,
    }
}

fn flag_set(emph: Emph, ch: char, len: usize) -> bool {
    match (ch, len) {
        ('~', _) => emph.dead,
        (_, 2) => emph.strong,
        _ => emph.em,
    }
}

fn inline(s: &str, selected: Option<&mesimon_core::links::Found>) -> Vec<Run> {
    let chars: Vec<char> = s.chars().collect();
    let mut out: Vec<Run> = Vec::new();
    let mut cur = String::new();
    let mut emph = Emph::default();
    let mut open: Vec<(char, usize)> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // Escapes first, so `\*` is a star and not an opener.
        if c == '\\' && chars.get(i + 1).is_some_and(|n| n.is_ascii_punctuation()) {
            cur.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c == '`' {
            let ticks = run_len(&chars, i);
            if let Some(close) = find_ticks(&chars, i + ticks, ticks) {
                let text: String = chars[i + ticks..close].iter().collect();
                let text = text.trim().to_string();
                if !text.is_empty() {
                    push_run(&mut out, &mut cur, emph, selected, &chars[..i]);
                    let mut e = emph;
                    e.code = true;
                    let glyph = text
                        .chars()
                        .next()
                        .filter(|&c| is_cell_hazard(c) && text.len() == c.len_utf8());
                    // A code span naming one glyph keeps a readable label.
                    // Commands and links are matched against the source.
                    let mut runs = if let Some(glyph @ ('▁' | '▂')) = glyph {
                        vec![Run { text: glyph.to_string(), emph: Emph { block_ref: true, ..e } }]
                    } else if let Some(glyph) = glyph {
                        vec![Run { text: format!("U+{:04X}", u32::from(glyph)), emph: e }]
                    } else if let Some(command) = mesimon_core::links::inline_command(&text) {
                        command_runs(&text, &command, e, selected)
                    } else {
                        target_runs(&text, e, selected, "", false)
                    };
                    if let Some(first) = runs.first_mut() {
                        first.emph.code_start = true;
                    }
                    if let Some(last) = runs.last_mut() {
                        last.emph.code_end = true;
                    }
                    out.extend(runs);
                    i = close + ticks;
                    continue;
                }
                cur.extend(&chars[i..close + ticks]);
                i = close + ticks;
            } else {
                // A run with no partner is literal as a whole. Its suffix
                // cannot open code and borrow the next span's opener.
                cur.extend(&chars[i..i + ticks]);
                i += ticks;
            }
            continue;
        }
        // `<br>` is the one tag worth reading: GFM's way to break a line
        // inside a table cell, spelt the way `words` breaks one.
        if c == '<' {
            if let Some(n) = br_tag(&chars, i) {
                cur.push('\n');
                i += n;
                continue;
            }
        }
        if c == '[' || (c == '!' && chars.get(i + 1) == Some(&'[')) {
            if let Some((runs, next)) = link(&chars, i, emph, selected) {
                push_run(&mut out, &mut cur, emph, selected, &chars[..i]);
                out.extend(runs);
                i = next;
                continue;
            }
        }
        if matches!(c, '*' | '_' | '~') {
            let len = delim_len(&chars, i);
            if len > 0 {
                // The innermost open delimiter closes first, on a run at
                // least its length: `***both***` opens `**` then `*`, and
                // its closing `***` ends `*` here and `**` on the next pass.
                if let Some(&(oc, olen)) = open.last() {
                    if oc == c && run_len(&chars, i) >= olen && closes(&chars, i, olen) {
                        push_run(&mut out, &mut cur, emph, selected, &chars[..i]);
                        open.pop();
                        *flag(&mut emph, c, olen) = false;
                        i += olen;
                        continue;
                    }
                }
                if !flag_set(emph, c, len)
                    && opens(&chars, i, len)
                    && has_closer(&chars, i + len, c, len)
                {
                    push_run(&mut out, &mut cur, emph, selected, &chars[..i]);
                    open.push((c, len));
                    *flag(&mut emph, c, len) = true;
                    i += len;
                    continue;
                }
            }
        }
        cur.push(c);
        i += 1;
    }
    push_run(&mut out, &mut cur, emph, selected, &chars[..i]);
    out
}

/// `<br>`, `<br/>` or `<br />`, any case, at `i` → its length.
fn br_tag(chars: &[char], i: usize) -> Option<usize> {
    let ahead: String = chars[i..].iter().take(6).collect::<String>().to_ascii_lowercase();
    ["<br>", "<br/>", "<br />"].into_iter().find(|t| ahead.starts_with(t)).map(str::len)
}

fn find_ticks(chars: &[char], from: usize, len: usize) -> Option<usize> {
    let mut i = from;
    while i < chars.len() && !line_break(chars[i]) {
        if chars[i] == '`' {
            let ticks = run_len(chars, i);
            if ticks == len {
                return Some(i);
            }
            i += ticks;
        } else {
            i += 1;
        }
    }
    None
}

/// Both source line breaks close the search for inline markup. The
/// soft break keeps prose context until it is painted as a space.
fn line_break(ch: char) -> bool {
    matches!(ch, '\n' | '\x0b')
}

fn inline_end(chars: &[char], from: usize, closing: char) -> Option<usize> {
    let end = (from..chars.len()).find(|&i| chars[i] == closing || line_break(chars[i]))?;
    (chars[end] == closing).then_some(end)
}

/// `[label](target)` or `![alt](target)` at `i`: the label, the target and
/// the place past the `)`.
fn link_at(chars: &[char], i: usize) -> Option<(Range<usize>, Range<usize>, usize)> {
    let open = if chars[i] == '!' { i + 1 } else { i };
    if chars.get(open) != Some(&'[') {
        return None;
    }
    let close = inline_end(chars, open + 1, ']')?;
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let end = mesimon_core::links::target_end(chars, close + 2)?;
    Some((open + 1..close, close + 2..end, end + 1))
}

/// `[label](url)` / `![alt](url)` → the label, then the target in `dim3`.
/// The url is kept because this zone cannot follow a link: dropping it would
/// delete the half the reader can act on — by hand, or through `^k`, whose
/// recogniser is `core/src/links.rs` (the same `[label](target)` rule,
/// parsed again there because this walk returns painted spans).
fn link(
    chars: &[char],
    i: usize,
    emph: Emph,
    selected: Option<&mesimon_core::links::Found>,
) -> Option<(Vec<Run>, usize)> {
    let (label, target, next) = link_at(chars, i)?;
    let label: String = chars[label].iter().collect();
    let url: String = chars[target].iter().collect();
    let url = url.trim().to_string();
    let marked = selected
        .is_some_and(|target| mesimon_core::links::classify_target(&url).as_ref() == Some(target));
    if mesimon_core::attachment::parse_target(&url).is_some() {
        return Some((
            vec![Run {
                text: format!("[{label}]"),
                emph: Emph { em: true, selected: marked, ..emph },
            }],
            next,
        ));
    }
    if label.trim().is_empty() && url.is_empty() {
        return None;
    }
    // The label is the link to the url's target (T-1576): a ticket there
    // marks the label as that ticket's, whatever the label says.
    // The label's own words are this link's, whatever they would mark on
    // their own: what counting and marking them took is given back, so the
    // next link is the next occurrence, and two that touch differ.
    let counted = OCC.with(std::cell::Cell::get);
    let places = MARKED.with(|m| m.borrow().len());
    let label_runs = inline(&label, None);
    OCC.with(|c| c.set(counted));
    MARKED.with(|m| m.borrow_mut().truncate(places));
    let ticket = if marked {
        None
    } else {
        mesimon_core::links::classify_target(&url).as_ref().and_then(mark_link)
    };
    let occ = if marked || ticket.is_some() { fresh_occ() } else { 0 };
    let mut runs: Vec<Run> = label_runs
        .into_iter()
        .map(|r| Run {
            text: r.text,
            emph: Emph { em: true, selected: marked, ticket, occ, ..r.emph },
        })
        .collect();
    if !url.is_empty() && url != label.trim() {
        let mut e = emph;
        e.url = true;
        e.selected = marked;
        e.ticket = ticket;
        e.occ = occ;
        runs.push(Run { text: format!(" {url}"), emph: e });
    }
    Some((runs, next))
}

// ---------------------------------------------------------------------------
// paint
// ---------------------------------------------------------------------------

fn style_of(e: Emph, role: Role, paint: &Paint) -> Style {
    let t = paint.ink;
    let (fg, bold) = match role {
        // Two heading levels, both by value; the top two also take weight.
        Role::Head(1..=2) => (t.base, true),
        Role::Head(_) => (t.base, false),
        Role::Wake if e.qual => (t.dim2, false),
        Role::Wake => (t.base, false),
        Role::Body if e.strong => (t.base, true),
        // No slant available (SGR 3 is banned), so emphasis is one step up
        // the ramp — the same move de-emphasis makes, in the other direction.
        Role::Body if e.em => (t.base, false),
        Role::Body => (t.dim1, false),
    };
    // Struck and url text are both "read this last": one role, one token.
    let fg = if e.dead || e.url { t.dim3 } else { fg };
    let mut s = Style::default().fg(fg);
    if bold && !e.dead {
        s = s.add_modifier(Modifier::BOLD);
    }
    if e.code {
        if let Some(bg) = paint.code_bg {
            s = s.bg(bg).fg(paint.on_code(fg));
        }
    }
    marked(s, e)
}

/// The blank laid between two words on a row (T-1576): the words' own
/// style where it is one; else the code span's ground where both words are
/// inside one code span, and the link's mark where both are one
/// occurrence of one link (a label's words in two weights are still one
/// link), and nothing else. So `[fix **this**](T-2)`'s blank is T-2's, a
/// split code span keeps its ground, and `T-1 T-1`'s blank is no one's.
fn separator(a: Emph, b: Emph) -> Emph {
    if a == b {
        return a;
    }
    let mut e = Emph {
        code: a.code && b.code && !a.code_end && !b.code_start,
        qual: a.qual && b.qual,
        ..Emph::default()
    };
    if a.occ != 0 && a.occ == b.occ {
        e.selected = a.selected && b.selected;
        e.ticket = a.ticket.filter(|_| a.ticket == b.ticket);
        e.occ = a.occ;
    }
    e
}

/// The ink a picked link's cells carry out of every renderer (T-1192): an
/// underline in a colour no theme holds. `ui::pick` reads it off the
/// finished frame, wherever the surface drew it, and paints the pick's
/// shimmer in its place — so the page, the transcript and the reader share
/// one look, and a frame that never reaches that pass shows the old
/// underline rather than nothing.
pub(crate) const PICK_MARK: ratatui::style::Color = ratatui::style::Color::Rgb(1, 2, 3);

/// `style` with a run's link mark: the pick's, else its ticket place's.
fn marked(style: Style, e: Emph) -> Style {
    if e.generated {
        style.underline_color(GENERATED)
    } else if e.selected {
        picked_at(style, e.occ)
    } else if let Some(n) = e.ticket {
        ticket_marked(style, n)
    } else {
        style
    }
}

/// The picked link's mark on every other occurrence of it (T-1576): two
/// occurrences of the picked target that touch stay two runs, so the tip
/// hangs from the first alone.
pub(crate) const PICK_MARK_NEXT: ratatui::style::Color = ratatui::style::Color::Rgb(1, 2, 5);

/// `style` marked as a picked link's (`PICK_MARK`).
pub(crate) fn picked(style: Style) -> Style {
    style.add_modifier(Modifier::UNDERLINED).underline_color(PICK_MARK)
}

/// `style` marked as the picked link's occurrence `occ`: `PICK_MARK` or
/// `PICK_MARK_NEXT` by its parity.
fn picked_at(style: Style, occ: u32) -> Style {
    let mark = if occ.is_multiple_of(2) { PICK_MARK } else { PICK_MARK_NEXT };
    style.add_modifier(Modifier::UNDERLINED).underline_color(mark)
}

/// Is `color` a picked link's mark, either occurrence's?
pub(crate) fn is_pick_mark(color: ratatui::style::Color) -> bool {
    color == PICK_MARK || color == PICK_MARK_NEXT
}

/// Is `style` a picked link's? Not any underline: a ticket key wears its
/// own mark (`ticket_marked`), and the pane's words their own underlines.
pub(crate) fn is_picked(style: Style) -> bool {
    style.add_modifier.contains(Modifier::UNDERLINED)
        && style.underline_color.is_some_and(is_pick_mark)
}

/// The mark every ticket key's cells carry out of the renderer (T-1576),
/// read off the finished frame by `ui::pick` like `PICK_MARK` and stripped
/// there: an underline whose colour, in a band no theme holds (red 2 or
/// 3), is the occurrence's place in its layout's table of keys. The surface
/// that draws the layout hands the table to the tip with the words' rect
/// (`ui::TipArea`), so the key is the finder's exact spelling: no hash to
/// collide, nothing held past the layout.
pub(crate) fn ticket_marked(style: Style, place: u32) -> Style {
    let red = 2 + (place >> 16) as u8;
    let (hi, lo) = ((place >> 8) as u8, place as u8);
    style
        .add_modifier(Modifier::UNDERLINED)
        .underline_color(ratatui::style::Color::Rgb(red, hi, lo))
}

/// The place `color` names in its layout's table, if it is a ticket mark.
pub(crate) fn ticket_mark_of(color: ratatui::style::Color) -> Option<u32> {
    match color {
        ratatui::style::Color::Rgb(red @ (2 | 3), hi, lo) => {
            Some(u32::from(red - 2) << 16 | u32::from(hi) << 8 | u32::from(lo))
        }
        _ => None,
    }
}

/// The mark on the selected open ask's heading words (T-1479: who raised it
/// and "raised a hand"), read off the finished frame by `ui::pick` like
/// `PICK_MARK`, which paints the crest on their letters there: an underline
/// in another colour no theme holds.
pub(crate) const QUESTION_MARK: ratatui::style::Color = ratatui::style::Color::Rgb(1, 2, 4);

/// `style` marked as the selected question's (`QUESTION_MARK`).
pub(crate) fn questioned(style: Style) -> Style {
    style.add_modifier(Modifier::UNDERLINED).underline_color(QUESTION_MARK)
}

/// One display word: the parts are the styled runs it is made of, kept
/// together so `**bold**text` breaks as one word and not as two. `brk` is
/// no word at all but a hard break: the line ends there.
struct Word {
    parts: Vec<(String, Emph)>,
    width: usize,
    brk: bool,
}

impl Word {
    fn brk() -> Self {
        Word { parts: Vec::new(), width: 0, brk: true }
    }
}

/// The width `ws` wants on one line — its widest, between hard breaks.
fn natural(ws: &[Word]) -> usize {
    ws.split(|w| w.brk)
        .map(|seg| seg.iter().map(|w| w.width).sum::<usize>() + seg.len().saturating_sub(1))
        .max()
        .unwrap_or(0)
}

// Each internal marker is a single two-cell grapheme so wrapping, clipping
// and overlays use the same reservation. Source scrubbing removes variation
// selectors, so these markers can only come from an inline block reference.
const EIGHTH_BLOCK_SLOT: &str = "一\u{fe00}";
const QUARTER_BLOCK_SLOT: &str = "二\u{fe00}";
const BLOCK_WIDTH: NonZeroU16 = NonZeroU16::new(2).unwrap();

/// Display-only cells. Removed after mouse selection and before the terminal diff.
pub(crate) const GENERATED: ratatui::style::Color = ratatui::style::Color::Rgb(1, 2, 6);

/// The literal symbol in a reserved slot, scoping the exception to layout.
pub(crate) fn block_symbol(slot: &str) -> Option<&'static str> {
    match slot {
        EIGHTH_BLOCK_SLOT => Some("▁"),
        QUARTER_BLOCK_SLOT => Some("▂"),
        _ => None,
    }
}

/// Resolve the two-cell layout slots after overlays and before the diff.
pub(crate) fn finish_block_refs(buf: &mut Buffer) {
    let width = usize::from(buf.area.width);
    if width == 0 {
        return;
    }
    for row in buf.content.chunks_exact_mut(width) {
        for x in 0..row.len() {
            if row[x].underline_color == GENERATED {
                row[x].underline_color = ratatui::style::Color::Reset;
            }
            let Some(symbol) = block_symbol(row[x].symbol()) else { continue };
            if row.get(x + 1).is_some_and(|next| next.symbol() == " ") {
                row[x].set_symbol(symbol).set_diff_option(CellDiffOption::ForcedWidth(BLOCK_WIDTH));
                row[x + 1].set_diff_option(CellDiffOption::Skip);
            } else {
                // A late overlay or a clipped viewport took the second column.
                row[x].set_symbol("~");
            }
        }
    }
}

pub(crate) fn is_block_ref(cell: &Cell) -> bool {
    cell.diff_option == CellDiffOption::ForcedWidth(BLOCK_WIDTH)
        && matches!(cell.symbol(), "▁" | "▂")
}

fn words(runs: &[Run], paint: &Paint) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    let mut open = false; // is the last word still being extended?
    for r in runs {
        let text = if r.emph.block_ref {
            Cow::Borrowed(if r.text == "▁" { EIGHTH_BLOCK_SLOT } else { QUARTER_BLOCK_SLOT })
        } else {
            cell_text(&r.text)
        };
        if text.is_empty() {
            continue;
        }
        // Where the profile cannot paint, the marker survives instead.
        let text = if r.emph.code && paint.code_bg.is_none() {
            Cow::Owned(format!(
                "{}{}{}",
                if r.emph.code_start { "`" } else { "" },
                text,
                if r.emph.code_end { "`" } else { "" }
            ))
        } else {
            text
        };
        // Delimiters affect text, not paint: adjacent pieces of the same
        // code span still share the separator's background.
        let emph = Emph { code_start: false, code_end: false, ..r.emph };
        let mut rest = text.as_ref();
        while !rest.is_empty() {
            let ws = rest.starts_with(char::is_whitespace);
            let cut = rest
                .char_indices()
                .find(|(_, c)| c.is_whitespace() != ws)
                .map(|(k, _)| k)
                .unwrap_or(rest.len());
            let (chunk, tail) = rest.split_at(cut);
            rest = tail;
            if ws {
                // A `\n` that survived the parse is a hard break.
                out.extend(chunk.matches('\n').map(|_| Word::brk()));
                open = false;
                continue;
            }
            if open {
                if let Some(w) = out.last_mut() {
                    w.width += chunk.width();
                    w.parts.push((chunk.to_string(), emph));
                    continue;
                }
            }
            out.push(Word {
                width: chunk.width(),
                parts: vec![(chunk.to_string(), emph)],
                brk: false,
            });
            open = true;
        }
        // A run that ended mid-word keeps the next run attached.
        open = open && !text.ends_with(char::is_whitespace);
    }
    out
}

/// Greedy word wrap of one block into `width` cells. `lead` opens the first
/// line (a bullet, a quote mark, an indent) and `hang` is the inset every
/// later line of the same block keeps.
fn wrap(
    runs: &[Run],
    lead: Vec<Span<'static>>,
    hang: usize,
    role: Role,
    width: usize,
    paint: &Paint,
) -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = Vec::new();
    // How the row being filled meets the one above (`RowMeets`).
    let mut meets = None;
    let ws = words(runs, paint);
    if ws.is_empty() {
        return out;
    }
    let mut cur: Vec<Span<'static>> = lead;
    cur.retain(|s| !s.content.is_empty());
    let mut w: usize = crate::ui::spans_width(&cur);
    let start = w;
    let mut first = true;
    // The space BETWEEN two words of one code span must be painted too, or
    // the slab comes out with a hole in it — so a separator inherits the run
    // it sits inside, and only falls back to the block's own style at a
    // boundary between two different runs.
    let mut prev: Option<Emph> = None;
    for word in ws {
        if word.brk {
            out.push(met(std::mem::replace(&mut cur, indent_spans(hang)), meets));
            meets = None;
            first = false;
            w = hang;
            prev = None;
            continue;
        }
        let sep = usize::from(w > if first { start } else { hang });
        if w + sep + word.width > width {
            // Flush unless the line is still empty — an over-wide word on a
            // fresh line hard-splits below instead of looping.
            if w > if first { start } else { hang } {
                out.push(met(std::mem::take(&mut cur), meets));
                meets = Some(RowMeets::Wrapped);
                first = false;
                cur = indent_spans(hang);
                w = hang;
            }
            if word.width > width.saturating_sub(hang) {
                for (text, emph) in &word.parts {
                    for g in text.graphemes(true) {
                        if w + g.width() > width {
                            out.push(met(std::mem::take(&mut cur), meets));
                            meets = Some(RowMeets::Broken);
                            first = false;
                            cur = indent_spans(hang);
                            w = hang;
                        }
                        w += g.width();
                        push_text(&mut cur, g, style_of(*emph, role, paint));
                    }
                }
                prev = word.parts.last().map(|(_, e)| *e);
                continue;
            }
        }
        if w > if first { start } else { hang } {
            let next = word.parts.first().map(|(_, e)| *e);
            let joined = match (prev, next) {
                (Some(a), Some(b)) => separator(a, b),
                _ => Emph::default(),
            };
            push_text(&mut cur, " ", style_of(joined, role, paint));
            w += 1;
        }
        for (text, emph) in &word.parts {
            w += text.width();
            push_text(&mut cur, text, style_of(*emph, role, paint));
        }
        prev = word.parts.last().map(|(_, e)| *e);
    }
    if cur.iter().any(|s| !s.content.trim().is_empty()) {
        out.push(met(cur, meets));
    }
    out
}

/// What a drawn row is to the row above it, where they are not two lines
/// of the source: what copying the full-screen conversation reads (T-2029).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowMeets {
    /// The same line, wrapped at a space.
    Wrapped,
    /// The same word, broken where the row ended.
    Broken,
    /// A message's head: who and when, and at its right what the page adds.
    Head,
    /// The page's own words among the conversation's: a key, a label.
    Chrome,
    /// A line of its own the page sets in: its words are from its first.
    Inset,
}

impl RowMeets {
    /// Carried on the line itself, so it goes wherever the row does: an
    /// attribute the row's style takes away, which no row here ever has.
    fn mark(self) -> Modifier {
        match self {
            RowMeets::Wrapped => Modifier::SLOW_BLINK,
            RowMeets::Broken => Modifier::RAPID_BLINK,
            RowMeets::Head => Modifier::HIDDEN,
            RowMeets::Chrome => Modifier::HIDDEN.union(Modifier::SLOW_BLINK),
            RowMeets::Inset => Modifier::HIDDEN.union(Modifier::RAPID_BLINK),
        }
    }

    pub(crate) fn of(line: &Line<'static>) -> Option<Self> {
        // The two that have the marks of two others first.
        [RowMeets::Chrome, RowMeets::Inset, RowMeets::Wrapped, RowMeets::Broken, RowMeets::Head]
            .into_iter()
            .find(|m| line.style.sub_modifier.contains(m.mark()))
    }

    pub(crate) fn on(self, line: &mut Line<'static>) {
        line.style = line.style.remove_modifier(self.mark());
    }
}

/// `peek::wrap`'s rows of `words`, all of them, each with what it is to the
/// row above it.
pub(crate) fn wrap_met(words: &str, width: usize) -> Vec<(String, Option<RowMeets>)> {
    // Where each word ends, in letters from the first.
    let mut letters = 0;
    let ends: Vec<usize> = words
        .split_whitespace()
        .map(|w| {
            letters += w.chars().count();
            letters
        })
        .collect();
    let mut drawn = 0;
    crate::peek::wrap(words, width, usize::MAX)
        .into_iter()
        .map(|row| {
            let meets = match drawn {
                0 => None,
                n if ends.binary_search(&n).is_ok() => Some(RowMeets::Wrapped),
                _ => Some(RowMeets::Broken),
            };
            drawn += row.chars().filter(|c| !c.is_whitespace()).count();
            (row, meets)
        })
        .collect()
}

pub(crate) fn met(spans: Vec<Span<'static>>, meets: Option<RowMeets>) -> Line<'static> {
    let mut line = Line::from(spans);
    if let Some(m) = meets {
        m.on(&mut line);
    }
    line
}

/// The narrowest a squeezed table column may be. Below it a column of prose
/// is a word per row, and the table reads better as records.
const MIN_COL: usize = 10;

/// Widths for columns whose cells want `natural` cells, in `width`, and the
/// gutter between them — `None` when a column would get fewer than
/// `MIN_COL`. A table that fits keeps every column natural, with three
/// cells of air if there is room for them and two if not. One that does not
/// fit is water-filled: a column narrower than an even share keeps its
/// width, and the wide ones split what is left evenly and wrap in it.
fn columns(natural: &[usize], width: usize) -> Option<(Vec<usize>, usize)> {
    let n = natural.len();
    let total: usize = natural.iter().sum();
    for gutter in [3, 2] {
        if total + gutter * n.saturating_sub(1) <= width {
            return Some((natural.to_vec(), gutter));
        }
    }
    let gutter = 2;
    let mut left = width.checked_sub(gutter * n.saturating_sub(1))?;
    let mut widths = natural.to_vec();
    let mut open: Vec<usize> = (0..n).collect();
    while !open.is_empty() {
        let share = left / open.len();
        let (fits, wide): (Vec<usize>, Vec<usize>) =
            open.iter().partition(|&&c| natural[c] <= share);
        if fits.is_empty() {
            if share < MIN_COL {
                return None;
            }
            let extra = left % wide.len();
            for (k, c) in wide.iter().enumerate() {
                widths[*c] = share + usize::from(k < extra);
            }
            break;
        }
        left -= fits.iter().map(|c| natural[*c]).sum::<usize>();
        open = wide;
    }
    Some((widths, gutter))
}

struct Out<'a> {
    lines: Vec<Line<'static>>,
    max: usize,
    width: usize,
    theme: &'a Theme,
    paint: Paint,
    cut: bool,
    selected: Option<&'a mesimon_core::links::Found>,
}

impl Out<'_> {
    fn full(&self) -> bool {
        self.lines.len() >= self.max
    }

    fn line(&mut self, spans: impl Into<Line<'static>>) -> bool {
        if self.full() {
            self.cut = true;
            return false;
        }
        self.lines.push(spans.into());
        true
    }

    /// A breathing row: never at the top, never doubled, never the reason a
    /// preview claims to be cut.
    fn blank(&mut self) {
        if self.full() || self.lines.is_empty() {
            return;
        }
        if self.lines.last().is_some_and(is_blank) {
            return;
        }
        self.lines.push(Line::default());
    }

    /// A document's blocks, in order, until the rows run out.
    fn blocks(&mut self, mut bs: Vec<Block>) {
        while matches!(bs.last(), Some(Block::Blank)) {
            bs.pop();
        }
        let tier = self.theme.glyph_tier();
        for b in bs {
            if self.full() {
                self.cut = true;
                return;
            }
            match b {
                Block::Blank => self.blank(),
                Block::Head { level, runs } => {
                    // A heading earns its air: the row above it is what makes
                    // it read as a heading at all, since it cannot have a rule.
                    self.blank();
                    self.flow(&runs, Vec::new(), 0, Role::Head(level));
                }
                Block::Para { runs } => self.flow(&runs, Vec::new(), 0, Role::Body),
                Block::Quote { blocks } => self.quote(blocks),
                Block::Item { marker, indent, task, runs } => {
                    let bullet = if tier == Tier::Ascii { "-" } else { "\u{2022}" };
                    // A task's box stands in for the bullet, or follows the
                    // number; ticked, it wears the board's own check.
                    let tick = if tier == Tier::Ascii { "[x]" } else { "[\u{2713}]" };
                    let mark = match (marker, task) {
                        (None, None) => bullet.to_string(),
                        (None, Some(done)) => (if done { tick } else { "[ ]" }).to_string(),
                        (Some(m), None) => m,
                        (Some(m), Some(done)) => format!("{m} {}", if done { tick } else { "[ ]" }),
                    };
                    let hang = indent + mark.width() + 1;
                    let lead = vec![
                        Span::raw(" ".repeat(indent)),
                        Span::styled(format!("{mark} "), self.paint.dim2()),
                    ];
                    self.flow(&runs, lead, hang, Role::Body);
                }
                Block::Code { info, rows } => self.slab(&info, &rows),
                Block::Table { head, align, rows } => self.table(&head, &align, &rows),
                Block::Raw { text } => self.raw(&text),
            }
        }
    }

    /// A quote: whatever it holds, drawn a value step down (`Paint::quoted`)
    /// behind 06 §5.1's own prescription for quoted text, the `›` prefix —
    /// on every row, a blank one included, so the quote reads as one piece.
    /// (The peek's `> user's words` fallback arrives here, which is exactly
    /// what it should look like.)
    fn quote(&mut self, blocks: Vec<Block>) {
        let mark = if self.theme.glyph_tier() == Tier::Ascii { ">" } else { "\u{203A}" };
        if self.width < 3 {
            return self.blocks(blocks);
        }
        let mut inner = Out {
            lines: Vec::new(),
            max: self.max.saturating_sub(self.lines.len()),
            width: self.width - 2,
            theme: self.theme,
            paint: self.paint.quoted(),
            cut: false,
            selected: self.selected,
        };
        inner.blocks(blocks);
        while inner.lines.last().is_some_and(is_blank) {
            inner.lines.pop();
        }
        for line in inner.lines {
            let lead = if is_blank(&line) { mark.to_string() } else { format!("{mark} ") };
            let mut spans = vec![Span::styled(lead, self.paint.dim3())];
            spans.extend(line.spans);
            if !self.line(spans) {
                return;
            }
        }
        self.cut |= inner.cut;
    }

    /// One block, word-wrapped to the column (`wrap`).
    fn flow(&mut self, runs: &[Run], lead: Vec<Span<'static>>, hang: usize, role: Role) {
        for line in wrap(runs, lead, hang, role, self.width, &self.paint) {
            if !self.line(line) {
                return;
            }
        }
    }

    /// A fenced block: the elevated surface painted behind it, no border
    /// (L1), no reflow — code that rewraps is code that lies. The slab is
    /// shrink-wrapped to its widest row, so it reads as a block of code and
    /// not as a band across the page.
    ///
    /// A shell fence's lines are its commands (T-1141), not prose, and so
    /// are an untagged fence's command lines: the selected command's rows
    /// are marked, past their prompt, and no other target is looked for in
    /// a command's rows (in a shell fence, in any row).
    fn slab(&mut self, info: &str, rows: &[String]) {
        use mesimon_core::links::{commands, holds_commands, is_shell, Found};
        let ink = Style::default().fg(self.paint.on_code(self.paint.ink.dim1));
        let dim2 = self.paint.dim2();
        let display: Vec<_> = rows.iter().map(|row| cell_text(row)).collect();
        let inner =
            display.iter().map(|r| r.width()).max().unwrap_or(0).min(self.width.saturating_sub(3));
        let loose = info.is_empty();
        let held = if holds_commands(info) {
            let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
            commands(info, &rows)
        } else {
            Vec::new()
        };
        let chosen = |text: &String| matches!(self.selected, Some(Found::Command(c)) if c == text);
        let marked: Vec<_> =
            held.iter().filter(|(text, _)| chosen(text)).map(|(_, at)| at.clone()).collect();
        for (i, r) in rows.iter().enumerate() {
            let command = marked.iter().any(|at| at.contains(&i));
            let held_row = is_shell(info) || held.iter().any(|(_, at)| at.contains(&i));
            let row = |style: Style| {
                if command {
                    command_row(r, inner, style, loose)
                } else if held_row {
                    // A command's row is the command's (T-1141): a key in
                    // its arguments is no link, and wears no mark (T-1576).
                    vec![Span::styled(crate::text::truncate(&display[i], inner), style)]
                } else {
                    literal(r, inner, style, self.selected)
                }
            };
            let spans = match self.paint.code_bg {
                Some(bg) => {
                    let style = ink.bg(bg);
                    let body = row(style);
                    let pad = inner.saturating_sub(crate::ui::spans_width(&body));
                    let mut spans = vec![Span::raw(" "), Span::styled(" ", style)];
                    spans.extend(body);
                    push_text(&mut spans, &" ".repeat(pad + 1), style);
                    spans
                }
                // Nothing to paint with: the inset carries the block.
                None => {
                    let mut spans = vec![Span::styled("   ", dim2)];
                    spans.extend(row(dim2));
                    spans
                }
            };
            if !self.line(spans) {
                return;
            }
        }
    }

    /// A table, set in columns: each as wide as its widest cell, set apart by
    /// space (a rule is drawn structure, L1), aligned as its delimiter cell
    /// asked, the header in weight. Too wide for the page, the widest columns
    /// share what is left and their cells wrap — with a blank row between
    /// rows then, or a wrapped row runs into the next. Too narrow for even
    /// that, the table is read out a row at a time (`records`).
    fn table(&mut self, head: &[Vec<Run>], align: &[Align], rows: &[Vec<Vec<Run>>]) {
        let all = || std::iter::once(head).chain(rows.iter().map(Vec::as_slice));
        let mut want = vec![0usize; align.len()];
        for row in all() {
            for (c, cell) in row.iter().enumerate() {
                want[c] = want[c].max(natural(&words(cell, &self.paint)));
            }
        }
        let Some((widths, gutter)) = columns(&want, self.width) else {
            return self.records(head, rows);
        };
        let laid: Vec<Vec<Vec<Line<'static>>>> = all()
            .enumerate()
            .map(|(k, row)| {
                let role = if k == 0 { Role::Head(1) } else { Role::Body };
                row.iter()
                    .zip(&widths)
                    .map(|(cell, &w)| wrap(cell, Vec::new(), 0, role, w, &self.paint))
                    .collect()
            })
            .collect();
        let airy = laid.iter().flatten().any(|cell| cell.len() > 1);
        for (k, row) in laid.iter().enumerate() {
            if airy && k > 0 {
                self.blank();
            }
            let height = row.iter().map(Vec::len).max().unwrap_or(0).max(1);
            for y in 0..height {
                let mut spans: Vec<Span<'static>> = Vec::new();
                for (c, cell) in row.iter().enumerate() {
                    let text = cell.get(y).cloned().unwrap_or_default().spans;
                    let room = widths[c].saturating_sub(crate::ui::spans_width(&text));
                    let (before, after) = match align[c] {
                        Align::Left => (0, room),
                        Align::Right => (room, 0),
                        Align::Center => (room / 2, room - room / 2),
                    };
                    let last = c + 1 == row.len();
                    let pad = before + if c > 0 { gutter } else { 0 };
                    spans.extend(indent_spans(pad));
                    spans.extend(text);
                    if !last {
                        spans.extend(indent_spans(after));
                    }
                }
                // An empty last cell leaves only padding behind it.
                while spans
                    .last()
                    .is_some_and(|s| s.style == Style::default() && s.content.trim().is_empty())
                {
                    spans.pop();
                }
                if !self.line(spans) {
                    return;
                }
            }
        }
    }

    /// A table too wide to set in columns, read out one body row at a time:
    /// a `header: value` line per cell, a blank row between rows — what the
    /// table says, in the order a reader would say it.
    fn records(&mut self, head: &[Vec<Run>], rows: &[Vec<Vec<Run>>]) {
        let label = |cell: &[Run]| -> Vec<Run> {
            cell.iter()
                .map(|r| Run { text: r.text.clone(), emph: Emph { strong: true, ..r.emph } })
                .collect()
        };
        if rows.is_empty() {
            let runs: Vec<Run> = head
                .iter()
                .flat_map(|c| {
                    let mut l = label(c);
                    l.push(Run { text: " ".into(), emph: Emph::default() });
                    l
                })
                .collect();
            return self.flow(&runs, Vec::new(), 0, Role::Body);
        }
        for row in rows {
            self.blank();
            for (name, cell) in head.iter().zip(row) {
                if cell.is_empty() {
                    continue;
                }
                let mut runs = label(name);
                if !runs.is_empty() {
                    runs.push(Run { text: ": ".into(), emph: Emph::default() });
                }
                runs.extend(cell.iter().cloned());
                self.flow(&runs, Vec::new(), 2, Role::Body);
            }
        }
    }

    /// A pipe line that is not a table, verbatim: its columns may be spaced
    /// by hand, and a reflow would destroy that.
    fn raw(&mut self, text: &str) {
        self.line(literal(
            text,
            self.width,
            Style::default().fg(self.paint.ink.dim1),
            self.selected,
        ));
    }

    fn finish(mut self) -> Vec<Line<'static>> {
        while self.lines.last().is_some_and(is_blank) {
            self.lines.pop();
        }
        if self.cut {
            mark_cut(&mut self.lines, self.width, self.theme);
        }
        self.lines
    }
}

fn indent_spans(hang: usize) -> Vec<Span<'static>> {
    if hang == 0 {
        Vec::new()
    } else {
        vec![Span::raw(" ".repeat(hang))]
    }
}

fn is_blank(l: &Line<'static>) -> bool {
    l.spans.iter().all(|s| s.content.trim().is_empty())
}

fn push_text(spans: &mut Vec<Span<'static>>, text: &str, style: Style) {
    if let Some(last) = spans.last_mut() {
        if last.style == style {
            last.content.to_mut().push_str(text);
            return;
        }
    }
    spans.push(Span::styled(text.to_string(), style));
}

/// Trim a rendered line to `cells`, dropping whole graphemes off the tail.
pub(crate) fn clip(spans: &mut Vec<Span<'static>>, cells: usize) {
    let mut used = 0usize;
    let mut keep = 0usize;
    for (i, s) in spans.iter().enumerate() {
        let w = s.content.width();
        if used + w <= cells {
            used += w;
            keep = i + 1;
            continue;
        }
        let style = s.style;
        let mut head = String::new();
        for g in s.content.graphemes(true) {
            if used + g.width() > cells {
                break;
            }
            used += g.width();
            head.push_str(g);
        }
        spans.truncate(i);
        if !head.is_empty() {
            spans.push(Span::styled(head, style));
        }
        return;
    }
    spans.truncate(keep);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Profile;
    use ratatui::style::Color;

    fn dark() -> Theme {
        Theme::new(crate::theme::Flavor::Graphite, Profile::TrueColor)
    }

    #[test]
    fn possessive_ticket_keys_in_crown_headers_mark_only_the_target() {
        let selected = mesimon_core::links::Found::Ticket("T-12".into());
        for word in ["T-12's", "T-12’s"] {
            let head = format!("crown read T-12'suffix then {word} branch");
            let spans = style_target_key(&head, Some("T-12"), Style::default(), Some(&selected));
            let marked = spans.iter().filter(|s| is_picked(s.style)).collect::<Vec<_>>();
            assert_eq!(marked.len(), 1);
            assert_eq!(marked[0].content, "T-12");
            assert_eq!(spans[0].content, "crown read T-12'suffix then ");
        }
    }

    #[test]
    fn possessive_ticket_keys_in_crown_headers_accept_the_supplied_provisional_key() {
        let key = "P-00000001";
        let selected = mesimon_core::links::Found::Ticket(key.into());
        for suffix in ["", "'s", "’s"] {
            let head = format!("♛ crown asked to close {key}{suffix} shell");
            let (hover, targets) =
                with_marking(|| style_target_key(&head, Some(key), Style::default(), None));
            assert_eq!(targets, [MarkedLink::Ticket(key.into())], "{head}");
            let hover_keys: Vec<_> = hover
                .iter()
                .filter_map(|span| {
                    span.style
                        .underline_color
                        .and_then(ticket_mark_of)
                        .map(|mark| (mark, span.content.as_ref()))
                })
                .collect();
            assert_eq!(hover_keys, [(0, key)], "{head}");

            let walk = style_target_key(&head, Some(key), Style::default(), Some(&selected));
            let picked: Vec<_> =
                walk.iter().filter(|s| is_picked(s.style)).map(|s| s.content.as_ref()).collect();
            assert_eq!(picked, [key], "{head}");
        }
    }

    /// The rendered text, one String per row.
    fn plain(lines: &[Line<'static>]) -> Vec<String> {
        lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect()
    }

    /// Every (text, style) pair, flattened — what actually reaches the cells.
    fn styled(lines: &[Line<'static>]) -> Vec<(String, Style)> {
        lines
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| (s.content.to_string(), s.style)))
            .collect()
    }

    fn style_for(lines: &[Line<'static>], needle: &str) -> Style {
        styled(lines)
            .into_iter()
            .find(|(t, _)| t.trim() == needle)
            .unwrap_or_else(|| panic!("{needle:?} not rendered in {:?}", plain(lines)))
            .1
    }

    #[test]
    fn plain_takes_the_markdown_off_and_keeps_the_words() {
        // The card that asked for it (T-893): a fence spent the row.
        let src = "Run this to ship:\n```sh\n! cd ~/code && ship all\n```\nThen **tag** it.";
        assert_eq!(super::plain(src), "Run this to ship:\n! cd ~/code && ship all\nThen tag it.");
        assert_eq!(
            super::plain("## Done\n\n- `cargo ut` green\n1. see [the map](docs/MAP.md)"),
            "Done\ncargo ut green\n1. see the map"
        );
        // A quote keeps its mark: on a card it says the words are the person's.
        assert_eq!(super::plain("> fix it\n\nthe brief"), "> fix it\nthe brief");
    }

    #[test]
    fn soft_line_breaks_leave_unfinished_code_and_links_as_prose() {
        let command = "Run `cargo test\n--workspace` now";
        assert_eq!(super::plain(command), "Run `cargo test --workspace` now");
        assert!(mesimon_core::links::extract(command).is_empty());

        let target = mesimon_core::attachment::target(ulid::Ulid::nil());
        for (source, prose) in [
            (format!("![first\nsecond]({target})"), format!("![first second]({target})")),
            (format!("![first](\n{target})"), format!("![first]( {target})")),
        ] {
            assert_eq!(super::plain(&source), prose);
            let runs = super::inline(&source.replace('\n', "\x0b"), None);
            assert!(runs.iter().all(|run| !run.text.contains('\x0b')));
            assert!(mesimon_core::links::extract(&source).is_empty());
        }
    }

    #[test]
    fn plain_inline_reads_a_box_label() {
        // The card that asked for it (T-893): the backtick spent a cell.
        assert_eq!(
            super::plain_inline("Ship it: `cd ~/code && ship all` **now**"),
            "Ship it: cd ~/code && ship all now"
        );
        // A label's own `# ` is its words: no block parse.
        assert_eq!(super::plain_inline("# of runs: [log](ci/log)"), "# of runs: log");
    }

    /// The whole point: `**x**` must not reach the screen as four asterisks,
    /// and the emphasis it carries is a step up the ramp plus weight — never
    /// SGR 3, which 06 §5.1 bans and `test_no_banned_sgr` enforces.
    #[test]
    fn picture_references_render_as_compact_labels() {
        let body = format!(
            "See [Image #2]({}) here.",
            mesimon_core::attachment::target(ulid::Ulid::nil())
        );
        assert_eq!(plain(&render(&body, 80, 3, &dark())), vec!["See [Image #2] here."]);
    }

    #[test]
    fn emphasis_is_a_value_step_never_a_slant() {
        let t = dark();
        let out = render("plain **strong** and *soft* words", 60, 6, &t);
        assert_eq!(plain(&out), vec!["plain strong and soft words"]);
        let strong = style_for(&out, "strong");
        assert_eq!(strong.fg, Some(t.rest.base));
        assert!(strong.add_modifier.contains(Modifier::BOLD));
        let soft = style_for(&out, "soft");
        assert_eq!(soft.fg, Some(t.rest.base), "emphasis is the ramp step");
        assert!(!soft.add_modifier.contains(Modifier::BOLD));
        assert_eq!(style_for(&out, "plain").fg, Some(t.rest.dim1), "body stays where it was");
    }

    /// Agent replies are full of `snake_case` and `5 * 3`; a delimiter that
    /// does not flank real text, or has no closer at all, is just a character.
    #[test]
    fn stray_delimiters_stay_literal() {
        let t = dark();
        for src in ["call foo_bar_baz now", "5 * 3 = 15", "glob *.rs and *.toml", "a_b_c_d"] {
            let out = render(src, 60, 4, &t);
            assert_eq!(plain(&out), vec![src.to_string()], "{src}");
            let styles: Vec<Style> = styled(&out).into_iter().map(|(_, s)| s).collect();
            assert!(styles.iter().all(|s| s.fg == Some(t.rest.dim1)), "{src} picked up emphasis");
        }
    }

    #[test]
    fn empty_and_unmatched_backtick_runs_cannot_steal_the_next_span() {
        let t = dark();
        for empty in ["``", "` `"] {
            let out = render(&format!("**{empty}**, then *prose* and `SESSIONS`."), 60, 4, &t);
            assert_eq!(plain(&out), [format!("{empty}, then prose and SESSIONS.")]);
            let prose = styled(&out).into_iter().find(|(text, _)| text.contains("then")).unwrap();
            assert_eq!(prose.1.bg, None);
            assert_eq!(style_for(&out, "prose").fg, Some(t.rest.base));
            assert_eq!(style_for(&out, "SESSIONS").bg, t.code_bg());
        }
        let out = render("`name``suffix`", 60, 4, &t);
        assert_eq!(plain(&out), ["name``suffix"]);
        assert_eq!(style_for(&out, "name``suffix").bg, t.code_bg());
    }

    /// A code span rides the one elevated surface; where the profile has none
    /// to paint, the backticks survive instead of the treatment being faked.
    #[test]
    fn code_is_painted_or_keeps_its_backticks() {
        let t = dark();
        let out = render("run `cargo test` twice", 60, 4, &t);
        assert_eq!(plain(&out), vec!["run cargo test twice"]);
        assert_eq!(style_for(&out, "cargo test").bg, t.code_bg());
        assert!(t.code_bg().is_some());

        let mono = Theme::new(crate::theme::Flavor::Graphite, Profile::Mono);
        assert_eq!(mono.code_bg(), None);
        let out = render("run `cargo test` twice", 60, 4, &mono);
        assert_eq!(plain(&out), vec!["run `cargo test` twice"]);
    }

    #[test]
    fn selected_inline_code_keeps_fallback_delimiters_and_geometry() {
        use crate::theme::Flavor;
        let selected = mesimon_core::links::Found::Ticket("T-2".into());
        for (flavor, profile) in
            [(Flavor::Graphite, Profile::Mono), (Flavor::Chalk, Profile::Ansi256)]
        {
            let theme = Theme::new(flavor, profile);
            assert!(theme.code_bg().is_none());
            for source in [
                "`see T-2 here`",
                "`T-2 here` then `other code`",
                "`see T-2`",
                "``see ` T-2 here``",
            ] {
                for width in [9, 60] {
                    let plain_rows = render_all(source, width, &theme, Newline::Space);
                    let marked =
                        render_all_with_link(source, width, &theme, Newline::Space, &selected);
                    assert_eq!(
                        plain(&marked),
                        plain(&plain_rows),
                        "{source} at width {width}, {profile:?}"
                    );
                    assert!(
                        styled(&marked).iter().any(|(text, style)| text.contains("T-2")
                            && style.add_modifier.contains(Modifier::UNDERLINED)),
                        "the target is still marked"
                    );
                }
            }
        }
    }

    /// Every word of a note on paper reads where it is drawn, code and the
    /// quietest text first (T-2181): Chalk and the other light themes, and
    /// any theme that leaves a light sixteen-colour terminal its page.
    #[test]
    fn note_words_and_code_read_on_a_light_ground() {
        use crate::live::{contrast, fixed_rgb, indexed_rgb};
        use crate::theme::Flavor;
        let src = "# Head\n\nplain **strong** `inline code` ~~struck~~ [label](https://x.dev/a)\n\n\
                   ~~`dead code`~~\n\n> quoted `quoted code` ~~old~~\n>\n> ```sh\n> cargo ut\n> ```\n\n\
                   ```rust\nlet x = 1;\n```\n\n- [x] done\n- [ ] open";
        let rgb = |c: Color, unset: (u8, u8, u8)| match c {
            Color::Reset => unset,
            Color::Indexed(n) if n < 16 => fixed_rgb(indexed_rgb(n)).unwrap(),
            c => fixed_rgb(c).unwrap(),
        };
        for flavor in Flavor::ALL {
            for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16] {
                let theme = Theme::new(flavor, profile).on_terminal(None, Ground::Light);
                if theme.ground() == Ground::Dark {
                    assert!(theme.bg.is_some(), "{flavor:?} {profile:?} paints no page");
                    continue;
                }
                // xterm's grey 8 on white is 4.0:1, and there is no other grey.
                let floor = if profile == Profile::Ansi16 { 3.9 } else { 4.0 };
                let page = rgb(theme.bg.unwrap_or(Color::Reset), (255, 255, 255));
                for (text, style) in styled(&render(src, 60, 60, &theme)) {
                    if !text.chars().any(char::is_alphanumeric) {
                        continue;
                    }
                    let bg = style.bg.map_or(page, |c| rgb(c, page));
                    let ratio = contrast(rgb(style.fg.unwrap_or(Color::Reset), (0, 0, 0)), bg);
                    assert!(ratio >= floor, "{flavor:?} {profile:?} {text:?}: {ratio:.2}:1");
                }
            }
        }
    }

    /// A list is a marker plus a hanging indent — the continuation lines up
    /// under the text, not under the bullet.
    #[test]
    fn a_list_hangs_under_its_marker() {
        let t = dark();
        let out = render("- alpha beta gamma delta\n- second\n\n1. numbered", 14, 8, &t);
        assert_eq!(
            plain(&out),
            vec!["\u{2022} alpha beta", "  gamma delta", "\u{2022} second", "", "1. numbered"]
        );
        // ASCII tier gets a hyphen, never a bullet it cannot draw.
        let ascii = Theme::new(crate::theme::Flavor::Graphite, Profile::Mono);
        assert_eq!(plain(&render("- x", 10, 2, &ascii)), vec!["- x"]);
    }

    /// L1: a fence is a painted slab, a thematic break is a BLANK ROW, and
    /// no drawn-structure codepoint appears anywhere.
    #[test]
    fn blocks_are_painted_never_drawn() {
        let t = dark();
        let out = render("before\n\n```rust\nlet x = 1;\n```\n\n---\n\nafter", 20, 10, &t);
        assert_eq!(
            plain(&out),
            vec!["before", "", "  let x = 1; ", "", "after"],
            "the fence markers and the info string are structure, not text"
        );
        let slab = &out[2];
        assert_eq!(slab.spans.last().expect("painted").style.bg, t.code_bg());
        for (text, _) in styled(&out) {
            for c in text.chars() {
                assert!(!(0x2500..=0x259F).contains(&(c as u32)), "drawn glyph {c:?}");
            }
        }
    }

    /// 06 §5.1's own prescription for quoted text — the `›` prefix and a
    /// value step. The peek's `> the user's own words` fallback lands here.
    #[test]
    fn a_quote_is_a_prefix_and_a_value_step() {
        let t = dark();
        let out = render("> fix the peek", 40, 4, &t);
        assert_eq!(plain(&out), vec!["\u{203A} fix the peek"]);
        assert_eq!(style_for(&out, "fix the peek").fg, Some(t.rest.dim2));
    }

    /// A heading takes weight and value, and buys a breathing row above it —
    /// with rules banned, that row is what makes it read as a heading.
    #[test]
    fn a_heading_takes_weight_and_air() {
        let t = dark();
        let out = render("body text\n## What changed\nmore", 40, 8, &t);
        assert_eq!(plain(&out), vec!["body text", "", "What changed", "more"]);
        let h = style_for(&out, "What changed");
        assert_eq!(h.fg, Some(t.rest.base));
        assert!(h.add_modifier.contains(Modifier::BOLD));
        // Never a leading blank: the zone already sits under one.
        assert_eq!(plain(&render("# Title\nbody", 40, 8, &t)), vec!["Title", "body"]);
    }

    /// A table is set in columns: its pipes and delimiter row are markup, so
    /// they go; the columns line up on space; the header is said with
    /// weight; and a cell's own markdown renders like any other text.
    #[test]
    fn a_table_is_set_in_columns() {
        let t = dark();
        let src = "| key | state |\n|---|---|\n| T-1 | **done** |\n| T-22 | `open` |";
        let out = render(src, 40, 6, &t);
        assert_eq!(plain(&out), vec!["key    state", "T-1    done", "T-22   open"]);
        let head = style_for(&out, "key");
        assert_eq!(head.fg, Some(t.rest.base));
        assert!(head.add_modifier.contains(Modifier::BOLD));
        assert_eq!(style_for(&out, "T-1").fg, Some(t.rest.dim1), "the body is body");
        assert!(style_for(&out, "done").add_modifier.contains(Modifier::BOLD));
        assert_eq!(style_for(&out, "open").bg, t.code_bg());
    }

    /// The delimiter row's colons are honoured; the outer pipes are optional
    /// (GFM); `\|` is a pipe inside a cell; a short row is padded and a long
    /// one cut to the header's column count.
    #[test]
    fn a_table_aligns_and_forgives_its_source() {
        let t = dark();
        let src = "name | n | mid\n:--- | --: | :-:\na | 1 | x\nbb | 200 | yyy | extra\nc\\|d | 3";
        assert_eq!(
            plain(&render(src, 40, 8, &t)),
            vec!["name     n   mid", "a        1    x", "bb     200   yyy", "c|d      3"]
        );
    }

    /// Too wide for the page, the narrow column keeps its width and the wide
    /// one wraps in what is left — with a blank row between rows, or the
    /// wrapped row would run into the next one.
    #[test]
    fn a_wide_table_wraps_its_widest_column() {
        let t = dark();
        let src = "| file | why |\n|---|---|\n| a.rs | the parse reads a delimiter row \
                   now |\n| b.rs | short |";
        let out = render(src, 30, 12, &t);
        assert_eq!(
            plain(&out),
            vec![
                "file  why",
                "",
                "a.rs  the parse reads a",
                "      delimiter row now",
                "",
                "b.rs  short",
            ]
        );
        assert!(out.iter().all(|l| crate::ui::spans_width(&l.spans) <= 30));
    }

    /// Too narrow for columns worth reading, the table is read out a row at
    /// a time: `header: value`, the header in weight.
    #[test]
    fn a_table_too_wide_for_columns_reads_as_records() {
        let t = dark();
        let src = "| key | what changed | why it changed |\n|---|---|---|\n\
                   | T-1 | the parser | a table |\n| T-2 | the layout | columns |";
        let out = render(src, 24, 12, &t);
        assert_eq!(
            plain(&out),
            vec![
                "key: T-1",
                "what changed: the parser",
                "why it changed: a table",
                "",
                "key: T-2",
                "what changed: the layout",
                "why it changed: columns",
            ]
        );
        assert!(style_for(&out, "key").add_modifier.contains(Modifier::BOLD));
    }

    /// A pipe line with no delimiter row under it is not a table — it may
    /// be spaced by hand, so it stays verbatim — and a pipe in prose over a
    /// thematic break is a paragraph, not a one-column table.
    #[test]
    fn a_pipe_line_without_a_delimiter_is_not_a_table() {
        let t = dark();
        assert_eq!(
            plain(&render("| a  | b |\n| cc | d |", 40, 4, &t)),
            vec!["| a  | b |", "| cc | d |"]
        );
        assert_eq!(plain(&render("a | b\n---\nc", 40, 4, &t)), vec!["a | b", "", "c"]);
    }

    /// The zone cannot follow a link, so the target is the half worth
    /// keeping — quietly, one step below the body.
    #[test]
    fn a_link_keeps_its_target() {
        let t = dark();
        let out = render("see [the spec](docs/06.md) first", 60, 4, &t);
        assert_eq!(plain(&out), vec!["see the spec docs/06.md first"]);
        assert_eq!(style_for(&out, "docs/06.md").fg, Some(t.rest.dim3));
    }

    /// `***x***` opens `**` then `*`, and its closing run ends both — the
    /// closer used to match only a run of exactly the open length, leaked
    /// `**` and left every later emphasis on the line inverted.
    #[test]
    fn triple_emphasis_closes_both() {
        let t = dark();
        let out = render("a ***b*** c **d** e", 40, 2, &t);
        assert_eq!(plain(&out), vec!["a b c d e"]);
        assert!(style_for(&out, "b").add_modifier.contains(Modifier::BOLD));
        assert!(style_for(&out, "d").add_modifier.contains(Modifier::BOLD));
        assert_eq!(style_for(&out, "c").fg, Some(t.rest.dim1), "nothing leaks past it");
        // A longer run still closes a shorter opener, and a lone star stays.
        assert_eq!(plain(&render("*x** and **y*", 40, 2, &t)), vec!["x* and *y"]);
    }

    /// CommonMark's hard breaks — two trailing spaces, a trailing backslash
    /// (which is markup, so it goes) — and `<br>`, all end the line there.
    #[test]
    fn a_hard_break_ends_the_line() {
        let t = dark();
        let out = render("one  \ntwo\\\nthree four\n\na<br>b<BR />c", 40, 8, &t);
        assert_eq!(plain(&out), vec!["one", "two", "three four", "", "a", "b", "c"]);
        // Inside a list item the broken line hangs under the text.
        assert_eq!(plain(&render("- one  \n  two", 40, 4, &t)), vec!["\u{2022} one", "  two"]);
        // Emphasis spans a break.
        let out = render("**bold  \nstill**", 40, 4, &t);
        assert!(style_for(&out, "still").add_modifier.contains(Modifier::BOLD));
    }

    /// A person's newline is a line break; an agent's is a space, as
    /// CommonMark has it, because an agent wraps by hand.
    #[test]
    fn a_persons_newlines_are_breaks() {
        let t = dark();
        let src = "repro:\nopen the board\npress X\n\n- item\n  more";
        let keep = render_on(src, 40, 8, &t, Surface::Ground, Newline::Break);
        assert_eq!(
            plain(&keep),
            vec!["repro:", "open the board", "press X", "", "\u{2022} item", "  more"]
        );
        let join = render_on(src, 40, 8, &t, Surface::Ground, Newline::Space);
        assert_eq!(plain(&join), vec!["repro: open the board press X", "", "\u{2022} item more"]);

        let meta = |by: &str| mesimon_core::board::NoteMeta {
            id: ulid::Ulid::nil(),
            name: String::new(),
            rev: 1,
            created_at: String::new(),
            created_by: String::new(),
            edited_at: String::new(),
            edited_by: by.into(),
            helper: None,
            artifact: None,
        };
        for by in ["local", "device:phone", "member:dana"] {
            assert_eq!(Newline::of_note(&meta(by)), Newline::Break, "{by}");
        }
        for by in ["agent:0000", "automation:rule", ""] {
            assert_eq!(Newline::of_note(&meta(by)), Newline::Space, "{by}");
        }
    }

    /// A task item's box stands in for the bullet (or follows the number),
    /// ticked with the board's own check, and a ticked item is read last.
    #[test]
    fn a_task_list_wears_boxes() {
        let t = dark();
        let src = "- [ ] write it\n- [x] test it\n* [X] ship it\n1. [ ] numbered";
        let out = render(src, 40, 6, &t);
        assert_eq!(
            plain(&out),
            vec!["[ ] write it", "[\u{2713}] test it", "[\u{2713}] ship it", "1. [ ] numbered"]
        );
        assert_eq!(style_for(&out, "write it").fg, Some(t.rest.dim1), "what is left stands out");
        assert_eq!(style_for(&out, "test it").fg, Some(t.rest.dim3), "what is done is read last");
        let ascii = Theme::new(crate::theme::Flavor::Graphite, Profile::Mono);
        assert_eq!(plain(&render("- [x] done", 20, 2, &ascii)), vec!["[x] done"]);
        // Not a task: no space after the box, or a box mid-line.
        assert_eq!(plain(&render("- [x]", 20, 2, &t)), vec!["\u{2022} [x]"]);
    }

    /// A quote holds blocks — paragraphs, a list, another quote — each
    /// drawn a value step down behind the mark, which runs down blank rows
    /// too; lazy continuation joins its paragraph, but not across a blank.
    #[test]
    fn a_quote_holds_blocks() {
        let t = dark();
        let out = render("> para one\n>\n> - a\n> - b\n> > inner", 40, 8, &t);
        assert_eq!(
            plain(&out),
            vec![
                "\u{203A} para one",
                "\u{203A}",
                "\u{203A} \u{2022} a",
                "\u{203A} \u{2022} b",
                "\u{203A} \u{203A} inner"
            ]
        );
        assert_eq!(style_for(&out, "para one").fg, Some(t.rest.dim2), "one step down");
        assert_eq!(style_for(&out, "inner").fg, Some(t.rest.dim3), "and another");
        assert_eq!(plain(&render("> quoted\nlazy", 40, 4, &t)), vec!["\u{203A} quoted lazy"]);
        assert_eq!(
            plain(&render("> quoted\n>\nafter", 40, 4, &t)),
            vec!["\u{203A} quoted", "after"]
        );
        // Emphasis inside a quote still steps up from the quote's value.
        let out = render("> a **b** c", 40, 2, &t);
        assert_eq!(style_for(&out, "b").fg, Some(t.rest.dim1));
    }

    /// A GitHub alert names itself in weight, on its own line — no colour.
    #[test]
    fn a_github_alert_names_itself() {
        let t = dark();
        let out = render("> [!WARNING]\n> Careful here.", 40, 4, &t);
        assert_eq!(plain(&out), vec!["\u{203A} Warning", "\u{203A} Careful here."]);
        assert!(style_for(&out, "Warning").add_modifier.contains(Modifier::BOLD));
        // An unknown kind is just text.
        assert_eq!(plain(&render("> [!FOO] x", 40, 2, &t)), vec!["\u{203A} [!FOO] x"]);
    }

    /// `<br>` in a cell is GFM's multi-line cell: the column is as wide as
    /// its widest line, and the table takes air between its rows.
    #[test]
    fn a_br_breaks_a_table_cell() {
        let t = dark();
        let src = "| a | b |\n|---|---|\n| one<br>two | x |\n| y | z |";
        assert_eq!(
            plain(&render(src, 40, 8, &t)),
            vec!["a     b", "", "one   x", "two", "", "y     z"]
        );
    }

    /// Overflow ends in the `~` marker (07 §4.1's vocabulary), and nothing
    /// ever escapes the column it was given.
    #[test]
    fn the_cut_is_marked_and_the_column_holds() {
        let t = dark();
        let out = render("one two three four five six seven eight", 12, 2, &t);
        assert_eq!(plain(&out), vec!["one two", "three four~"]);
        // A word wider than the column hard-splits instead of vanishing.
        assert_eq!(plain(&render("abcdefghij", 4, 3, &t)), vec!["abcd", "efgh", "ij"]);
        assert!(render("x", 0, 4, &t).is_empty());
        assert!(render("x", 10, 0, &t).is_empty());
        // A trailing blank line is not a cut.
        assert_eq!(plain(&render("done\n\n", 20, 1, &t)), vec!["done"]);
    }

    /// The law this module lives under: the transcript may spend value,
    /// weight, the elevated surface and space — and nothing else. No banned
    /// SGR, and never one of the three chromatic tokens, which belong to
    /// needs-you (and to err/calm), never to prose.
    #[test]
    fn markdown_never_spends_a_banned_attribute_or_the_accent() {
        let kitchen = "# Title\n\nbody with **strong**, *soft*, `code`, ~~dead~~ and a \
                       [link](http://x.test/y).\n\n- one\n- two with a much longer tail\n\n\
                       ```sh\ncargo test --workspace\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n\
                       | file | what | why it changed, at length |\n|:--|:-:|--:|\n| `a.rs` | \
                       **parse** | a delimiter row makes a table now |\n\n\
                       > quoted\n\n---\n\ntail_with_snake_case and 5 * 3\n\n\
                       - [ ] open task\n- [x] **done** task\n\n> [!WARNING]\n> a *quoted* list:\n\
                       > - one\n> > nested `code`\n\nhard  \nbreak and ***both*** and a<br>b\n\n\
                       | cell | other |\n|---|---|\n| one<br>two | x |";
        for profile in
            [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8, Profile::Mono]
        {
            for t in crate::theme::Flavor::ALL.map(|f| Theme::new(f, profile)) {
                for width in [12usize, 40, 83] {
                    let out = render(kitchen, width, 40, &t);
                    let ramp = [t.rest.base, t.rest.dim1, t.rest.dim2, t.rest.dim3];
                    for line in &out {
                        let w: usize = crate::ui::spans_width(&line.spans);
                        assert!(w <= width, "{profile:?} w={width}: line is {w} cells");
                        for s in &line.spans {
                            let m = s.style.add_modifier;
                            assert!(!m.contains(Modifier::DIM));
                            assert!(!m.contains(Modifier::ITALIC));
                            assert!(!m.contains(Modifier::CROSSED_OUT));
                            assert!(!m.contains(Modifier::REVERSED));
                            assert!(!m.contains(Modifier::SLOW_BLINK));
                            // A link's mark is `ui::pick`'s to take off, never drawn.
                            let mark = s.style.underline_color.and_then(ticket_mark_of);
                            assert!(!m.contains(Modifier::UNDERLINED) || mark.is_some());
                            if let Some(fg) = s.style.fg {
                                assert!(ramp.contains(&fg), "{profile:?}: off-ramp fg {fg:?}");
                            }
                            if let Some(bg) = s.style.bg {
                                assert_eq!(Some(bg), t.code_bg(), "{profile:?}: stray paint");
                            }
                        }
                    }
                }
            }
        }
    }

    /// Struck text is dead text: said with the de-emphasis token, since SGR 9
    /// is banned (and absent from every terminfo entry the corpus checked).
    #[test]
    fn struck_text_falls_to_the_de_emphasis_token() {
        let t = dark();
        let out = render("keep ~~drop~~ keep", 40, 4, &t);
        assert_eq!(plain(&out), vec!["keep drop keep"]);
        assert_eq!(style_for(&out, "drop").fg, Some(t.rest.dim3));
    }

    /// Markdown's lazy continuation: a wrapped source line belongs to the
    /// block above it, so a reply that hard-wraps at 80 does not come out as
    /// a stack of one-line paragraphs.
    #[test]
    fn wrapped_source_lines_rejoin() {
        let t = dark();
        let out = render("one two\nthree four\n\nnext", 40, 6, &t);
        assert_eq!(plain(&out), vec!["one two three four", "", "next"]);
        let out = render("- item that was\n  hard wrapped", 40, 4, &t);
        assert_eq!(plain(&out), vec!["\u{2022} item that was hard wrapped"]);
    }
}
