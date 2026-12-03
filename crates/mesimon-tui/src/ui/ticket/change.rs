//! A crown's setup proposal unfolded under its hand's bar (T-1573 S3):
//! groups with their ticks, the changes of an open group in the words of
//! the dialog that sets them, a `CROWN.md` change as a diff, then Apply,
//! Reject and the question back. Three voices, never mixed: the crown's
//! reasons quoted and attributed (`claude “…”`), the board's own words for
//! what a setting does (`does`), and mesimon's impact words at a row's
//! right in the needs-you ink (D13). Every row wears the bar, blank ones
//! too, so the lit run is never broken (`lit_rows`).
use super::*;
use crate::app::change_sheet::{ChangeSheet, Item, Tick};
use crate::app::hand_answers::Sheet;
use mesimon_core::proposal::{self, Mark, Op, Status, Target, Verdict};

/// The label column of a change row: wide enough for the dialog's longest
/// label (`Needs passed pipeline`).
const LABEL_W: usize = 22;

/// What one block of the proposal is: its lines, the caret where a field
/// types, and the lines the cursor's item spans (the window keeps them).
pub(super) struct Laid {
    pub lines: Vec<Built>,
    pub caret: Option<(usize, u16)>,
    pub focus: Option<(usize, usize)>,
}

fn tick_mark(app: &App, t: Tick) -> &'static str {
    if app.theme.glyph_tier() == crate::glyphs::Tier::Ascii {
        match t {
            Tick::Held => "[-]",
            Tick::Needs => "[.]",
            other => other.mark(),
        }
    } else {
        t.mark()
    }
}

fn arrow(app: &App) -> &'static str {
    if app.theme.glyph_tier() == crate::glyphs::Tier::Ascii {
        "->"
    } else {
        "→"
    }
}

fn cursor_mark(app: &App) -> &'static str {
    if app.theme.glyph_tier() == crate::glyphs::Tier::Ascii {
        "> "
    } else {
        "❯ "
    }
}

/// A row of `left` spans with `right` at the row's right edge, the cursor's
/// ground behind it where selected.
#[allow(clippy::too_many_arguments)]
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
    // The left side gives up its last cells to the right side's words.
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

/// The words at a row's right: impact words in the needs-you ink (faded
/// once the hand needs no one), state words quiet.
fn right_words(app: &App, lit: bool, impacts: &[&str], states: &[String]) -> Vec<Span<'static>> {
    let theme = &app.theme;
    let ink = if lit { theme.attn_text() } else { theme.attn_faded() };
    let mut out = Vec::new();
    for (k, w) in impacts.iter().enumerate() {
        if k > 0 {
            out.push(Span::styled(" ∙ ", theme.dim2()));
        }
        out.push(Span::styled(w.to_string(), ink));
    }
    for w in states {
        if !out.is_empty() {
            out.push(Span::styled(" ∙ ", theme.dim2()));
        }
        out.push(Span::styled(w.clone(), theme.dim2()));
    }
    out
}

fn scope_words(scope: mesimon_core::tier::TierScope) -> &'static str {
    match scope {
        mesimon_core::tier::TierScope::Board => "this board",
        mesimon_core::tier::TierScope::Machine => "machine",
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// The group's head words: what it changes, in a line.
fn summary(app: &App, c: &ChangeSheet, g: usize, open: bool, short: bool) -> String {
    let p = &c.proposal;
    let w = app.proposal_world();
    let group = &c.groups[g];
    let first = group.changes[0];
    let n = group.changes.len();
    // `2 settings`, `1 of 2 settings`, `1 of 2 settings held`, over the
    // changes `of` counts.
    let count = |of: &[usize], one: &str, many: &str| -> String {
        let total = of.len();
        let held = of.iter().filter(|i| matches!(c.status(**i, &w), Status::Held(_))).count();
        let kept = of.iter().filter(|i| !p.is_skipped(**i)).count();
        if held > 0 {
            format!("{held} of {} held", plural(total, one, many))
        } else if kept < total && kept > 0 {
            format!("{kept} of {}", plural(total, one, many))
        } else {
            plural(total, one, many)
        }
    };
    match (&p.changes[first].op, &group.target) {
        (Op::CrownDoc { scope, text }, _) => {
            let label = proposal::row(p, first, &w).label;
            if !app.proposal_docs_loaded(p, first) {
                return format!("{label} ∙ reading it…");
            }
            if open {
                let r = proposal::row(p, first, &w);
                let place = match scope {
                    mesimon_core::command::CrownScope::Board => " ∙ this board",
                    mesimon_core::command::CrownScope::Global => "",
                };
                let max = mesimon_core::mcp::CROWN_DOC_MAX_BYTES;
                let before = r.before.trim_end_matches(" B");
                let after = r.after.trim_end_matches(" B");
                if short {
                    format!("{label} ∙ {before} {} {after} B", arrow(app))
                } else {
                    format!("{label}{place} ∙ {before} {} {after} of {max} B", arrow(app))
                }
            } else {
                let before = w.doc(*scope).text;
                let (add, gone) = proposal::diff_counts(before, text);
                format!("{label} ∙ +{add} −{gone} lines")
            }
        }
        (Op::NewTag { name, group }, _) => format!("New tag {name} ∙ group {group}"),
        (Op::NewColumn { name, after }, _) => {
            let place = match after {
                Some(r) => format!("after {}", proposal::shown(p, r)),
                None => "last".into(),
            };
            let mut s = format!("New column {name} ∙ {place}");
            if n > 1 {
                s.push_str(&format!(" ∙ {}", count(&group.changes[1..], "setting", "settings")));
            }
            s
        }
        (Op::RemoveColumn { col }, _) if n == 1 => {
            format!("Remove column {}", proposal::shown(p, col))
        }
        (_, Some(Target::Column(col))) => {
            let mut parts: Vec<String> = Vec::new();
            let mut settings: Vec<usize> = Vec::new();
            for i in &group.changes {
                match &p.changes[*i].op {
                    Op::RenameColumn { .. } => parts.push("renamed".into()),
                    Op::PlaceColumn { .. } => parts.push("moved".into()),
                    Op::RemoveColumn { .. } => parts.push("removed".into()),
                    _ => settings.push(*i),
                }
            }
            if !settings.is_empty() {
                parts.push(count(&settings, "setting", "settings"));
            }
            format!("{} ∙ {}", proposal::shown(p, col), parts.join(", "))
        }
        (Op::NewTier { scope, tier }, _) => {
            format!("New tier {} ∙ {}", tier.name, scope_words(*scope))
        }
        (Op::RemoveTier { scope, id, name }, _) => {
            let now = mesimon_core::tier::Book::new(&app.machine_tiers, &app.board)
                .get(id)
                .map_or(name.clone(), |t| t.name);
            format!("Remove tier {now} ∙ {}", scope_words(*scope))
        }
        (Op::TierField { scope, name, .. }, _) => {
            format!(
                "Tier {name} ∙ {} ∙ {}",
                scope_words(*scope),
                count(&group.changes, "field", "fields")
            )
        }
        (Op::DefaultTier { scope, .. }, _) => format!("Default tier ∙ {}", scope_words(*scope)),
        _ => proposal::line(p, first),
    }
}

/// The 1-based group number change `k` stands in.
fn group_no(c: &ChangeSheet, k: usize) -> usize {
    c.groups.iter().position(|g| g.changes.contains(&k)).map_or(k + 1, |g| g + 1)
}

/// A change's words at its right: what holds it, what it leans on, what the
/// board refuses, or its impact.
fn change_right(
    app: &App,
    lit: bool,
    c: &ChangeSheet,
    i: usize,
    status: &Status,
    single: bool,
) -> Vec<Span<'static>> {
    let p = &c.proposal;
    let w = app.proposal_world();
    let mut states: Vec<String> = Vec::new();
    let mut impacts: Vec<&str> = Vec::new();
    match (status, c.verdict(i)) {
        // A file not read yet says so on its group's head.
        _ if c.pending.get(i).copied().unwrap_or(false) => {}
        (Status::Held(why), _) | (_, Some(Verdict::Held(why))) => {
            states.push(mesimon_core::text::scrub_cells(why, false))
        }
        (_, Some(Verdict::Needs(k))) => states.push(format!("needs change {}", group_no(c, *k))),
        (_, Some(Verdict::Refused(why))) => {
            states.push(mesimon_core::text::scrub_cells(why, false))
        }
        _ if p.is_skipped(i) => {}
        _ => {
            if let Op::RenameColumn { col, .. } = &p.changes[i].op {
                let from = proposal::shown(p, col);
                let n = app
                    .board
                    .tickets
                    .iter()
                    .filter(|t| {
                        !t.is_archived() && proposal::shown(p, col) == from && {
                            // The column the handle names now.
                            let name = match col {
                                proposal::ColRef::Name(n) => n.clone(),
                                proposal::ColRef::Made(_) => String::new(),
                            };
                            t.column == name
                        }
                    })
                    .count();
                match n {
                    0 => {}
                    1 => states.push("1 ticket follows".into()),
                    n => states.push(format!("{n} tickets follow")),
                }
            }
            // A group of one says its words on its head.
            impacts = proposal::impact(p, i, &w, app.proposal_shared())
                .into_iter()
                .filter(|_| !single)
                .filter(|m| {
                    // A group's own words are on its head.
                    !matches!(p.changes[i].op, Op::CrownDoc { .. })
                        || *m != proposal::Impact::CrownRules
                })
                .map(|m| m.word())
                .collect();
        }
    }
    if c.new.contains(&i) {
        states.push("new".into());
    }
    right_words(app, lit, &impacts, &states)
}

/// The group's words at its right: skipped, changed since, its impact
/// words, and whether its diff is still unread.
fn group_right(app: &App, s: &Sheet, lit: bool, c: &ChangeSheet, g: usize) -> Vec<Span<'static>> {
    let p = &c.proposal;
    let w = app.proposal_world();
    let group = &c.groups[g];
    let mut states: Vec<String> = Vec::new();
    let mut impacts: Vec<&str> = Vec::new();
    let all_skipped = group.changes.iter().all(|i| p.is_skipped(*i));
    let held = group.changes.iter().any(|i| matches!(c.status(*i, &w), Status::Held(_)));
    if group.doc() && !app.proposal_docs_loaded(p, group.changes[0]) {
        return Vec::new();
    }
    if all_skipped {
        states.push("skipped".into());
    } else if held && group.changes.len() == 1 {
        states.push("changed since".into());
    } else {
        let mut words: Vec<proposal::Impact> = Vec::new();
        for i in group.changes.iter().filter(|i| !p.is_skipped(**i)) {
            // The words of what lands, as Apply's arm names them; a file not
            // read yet speaks for itself.
            let pending = c.pending.get(*i).copied().unwrap_or(false);
            if matches!(c.status(*i, &w), Status::Held(_)) || (!pending && !c.lands(*i)) {
                continue;
            }
            for m in proposal::impact(p, *i, &w, app.proposal_shared()) {
                if !words.contains(&m) {
                    words.push(m);
                }
            }
        }
        words.sort();
        impacts = words.into_iter().map(|m| m.word()).collect();
        if held {
            states.push("changed since".into());
        }
        let unread = |i: &usize| {
            c.keep[*i]
                && !matches!(c.verdict(*i), Some(Verdict::AlreadySo))
                && !app.change_read(s, *i)
        };
        if group.doc() && group.changes.iter().any(unread) {
            states.push("unread".into());
        }
    }
    if group.changes.iter().any(|i| c.new.contains(i)) {
        states.push("new".into());
    }
    right_words(app, lit, &impacts, &states)
}

/// The group's tick: all kept, none, some, held, or leaning on a skip.
fn group_tick(app: &App, c: &ChangeSheet, g: usize) -> Tick {
    let w = app.proposal_world();
    let ticks: Vec<Tick> =
        c.groups[g].changes.iter().map(|i| c.tick(*i, &c.status(*i, &w))).collect();
    if ticks.iter().all(|t| *t == Tick::Kept) {
        Tick::Kept
    } else if ticks.iter().all(|t| *t == Tick::Skipped) {
        Tick::Skipped
    } else if ticks.len() == 1 {
        ticks[0]
    } else if ticks.contains(&Tick::Kept) {
        Tick::Partly
    } else if ticks.contains(&Tick::Held) {
        Tick::Held
    } else if ticks.contains(&Tick::Needs) {
        Tick::Needs
    } else {
        Tick::Partly
    }
}

/// The settings a column change leaves on its column, and the column's
/// left neighbour, for the dialog's own words (`keymap::column_ctx`).
fn column_after(
    app: &App,
    c: &ChangeSheet,
    i: usize,
) -> Option<(String, String, mesimon_core::board::ColumnSettings)> {
    let p = &c.proposal;
    let (col, key, value) = match &p.changes[i].op {
        Op::Setting { col, key, value } => (col, key.clone(), value.clone()),
        Op::Target { col, key, to } => (
            col,
            key.clone(),
            to.as_ref().map_or(serde_json::Value::Null, |r| {
                serde_json::Value::String(proposal::shown(p, r))
            }),
        ),
        _ => return None,
    };
    let name = proposal::shown(p, col);
    let board = if c.lands(i) { &c.plan.board } else { &*app.board };
    let sorted = board.sorted_columns();
    let at = sorted.iter().position(|k| k.name == name);
    let left =
        at.and_then(|a| a.checked_sub(1)).map(|a| sorted[a].name.clone()).unwrap_or_default();
    let now = at.map(|a| sorted[a].settings.clone()).unwrap_or_default();
    let cs = proposal::with_setting(&now, &key, &value).unwrap_or(now);
    Some((name, left, cs))
}

/// What change `i` does, in the board's words: the `does` row.
fn does(app: &App, c: &ChangeSheet, i: usize) -> String {
    let p = &c.proposal;
    match &p.changes[i].op {
        Op::Setting { key, .. } | Op::Target { key, .. } => {
            let Some((name, left, cs)) = column_after(app, c, i) else { return String::new() };
            let ctx = mesimon_core::keymap::column_ctx(&app.frame_ctx(), &name, &left, &cs);
            mesimon_core::keymap::column_setting_detail(key, &ctx)
        }
        Op::NewTag { .. } => "offered where a ticket picks its tags".into(),
        Op::UndoTag { .. } => "the unused tag leaves the board".into(),
        Op::NewColumn { .. } => "a new column, empty until a ticket moves in".into(),
        Op::RenameColumn { col, .. } => {
            let from = match col {
                proposal::ColRef::Name(n) => n.clone(),
                proposal::ColRef::Made(_) => proposal::shown(p, col),
            };
            format!("its tickets, and every rule that names {from}, follow the new name")
        }
        Op::PlaceColumn { .. } => "where it stands on the board".into(),
        Op::RemoveColumn { .. } => "an empty column leaves the board".into(),
        Op::NewTier { scope, .. } => match scope {
            mesimon_core::tier::TierScope::Board => {
                "this board alone ∙ offered where a ticket picks its tier".into()
            }
            mesimon_core::tier::TierScope::Machine => {
                "every board on this machine ∙ offered where a ticket picks its tier".into()
            }
        },
        Op::TierField { name, .. } => {
            format!("the next launch on {name} uses it ∙ a running agent keeps its own")
        }
        Op::RemoveTier { id, name, .. } => {
            let users = proposal::tier_users(&app.board, id);
            match users.len() {
                0 => format!("no ticket picked {name}"),
                1 => format!("{} picked {name} and goes back to the default", users[0]),
                _ => {
                    let (last, rest) = users.split_last().expect("two or more");
                    format!(
                        "{} and {last} picked {name} and go back to the default",
                        rest.join(", ")
                    )
                }
            }
        }
        Op::DefaultTier { .. } => "what a ticket starts on unless it picks its own".into(),
        Op::CrownDoc { scope, .. } => match scope {
            mesimon_core::command::CrownScope::Board => {
                "this board's crown reads it, from its next turn".into()
            }
            mesimon_core::command::CrownScope::Global => {
                "every crown on this machine reads it, on every board, from its next turn".into()
            }
        },
    }
}

/// A labelled line under a group: `does`, `claude`, a path: the label in
/// its own column, the words wrapped under it.
fn labelled(
    app: &App,
    lit: bool,
    label: &str,
    words: &str,
    style: Style,
    width: usize,
) -> Vec<Built> {
    let theme = &app.theme;
    let lead = "      ";
    let label_w = 8;
    let room = width.saturating_sub(lead.width() + label_w + 1).max(8);
    let clean = mesimon_core::text::scrub_cells(words, true);
    let mut out = Vec::new();
    for (k, w) in crate::peek::wrap(&clean, room, usize::MAX).into_iter().enumerate() {
        let head = if k == 0 { format!("{label:<label_w$}") } else { " ".repeat(label_w) };
        out.push(Built::of(bar_row(
            theme,
            lit,
            vec![Span::raw(lead), Span::styled(head, theme.dim2()), Span::styled(w, style)],
            width,
            Style::default(),
        )));
    }
    out
}

/// A plain sentence under a group, in `dim1`.
fn sentence(app: &App, lit: bool, words: &str, width: usize) -> Vec<Built> {
    words_lines(&app.theme, lit, words, width, app.theme.dim1(), "      ")
}

/// One change's row: its tick, its label in the dialog's words, before →
/// after, its right words.
#[allow(clippy::too_many_arguments)]
fn change_row(
    app: &App,
    s: &Sheet,
    lit: bool,
    c: &ChangeSheet,
    i: usize,
    selected: bool,
    item: Option<usize>,
    width: usize,
) -> Vec<Built> {
    let theme = &app.theme;
    let p = &c.proposal;
    let w = app.proposal_world();
    let status = c.status(i, &w);
    let r = proposal::row(p, i, &w);
    let lead = if selected { cursor_mark(app) } else { "  " };
    let label_style = if selected {
        Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD)
    } else {
        theme.base()
    };
    let value = match &p.changes[i].op {
        Op::NewColumn { name, .. } => {
            if c.lands(i) {
                proposal::order_strip(&c.plan.board, name)
            } else {
                r.after.clone()
            }
        }
        Op::PlaceColumn { col, .. } => {
            let name = proposal::shown(p, col);
            if c.lands(i) {
                proposal::order_strip(&c.plan.board, &name)
            } else {
                format!("{} {} {}", r.before, arrow(app), r.after)
            }
        }
        _ if r.before.is_empty() => r.after.clone(),
        _ => format!("{} {} {}", r.before, arrow(app), r.after),
    };
    let label = mesimon_core::text::scrub_cells(&r.label, false);
    let tick = tick_mark(app, c.tick(i, &status));
    let left = vec![
        Span::styled(format!("{lead}    "), label_style),
        Span::styled(format!("{tick} "), theme.base()),
        Span::styled(format!("{:<LABEL_W$}", truncate(&label, LABEL_W)), label_style),
        Span::raw("  "),
        Span::styled(mesimon_core::text::scrub_cells(&value, false), theme.base()),
    ];
    let single = c.groups.iter().any(|g| g.changes == [i]);
    let right = change_right(app, lit, c, i, &status, single);
    let mut out = vec![Built {
        line: line(app, lit, selected, left, right, width),
        row: item,
        clarify: None,
        read: None,
    }];
    // Where a column was, under the strip that shows where it goes (W5).
    if let Op::PlaceColumn { .. } = &p.changes[i].op {
        if c.lands(i) {
            let pad = " ".repeat(2 + 4 + 4 + LABEL_W + 2);
            out.push(Built::of(bar_row(
                theme,
                lit,
                vec![
                    Span::raw(pad),
                    Span::styled(
                        mesimon_core::text::scrub_cells(&format!("was {}", r.before), false),
                        theme.dim2(),
                    ),
                ],
                width,
                Style::default(),
            )));
        }
    }
    let _ = s;
    out
}

/// A new tier's fields, as the TIER page names them (N5).
fn tier_fields(app: &App, lit: bool, tier: &mesimon_core::tier::Tier, width: usize) -> Vec<Built> {
    let theme = &app.theme;
    let mut out = Vec::new();
    let fields = [
        ("Provider", tier.provider.label().to_string()),
        ("Model", if tier.model.is_empty() { "default".into() } else { tier.model.clone() }),
        ("Effort", tier.effort.word().to_string()),
        ("Description", tier.description.clone()),
    ];
    for (label, value) in fields {
        if value.is_empty() {
            continue;
        }
        out.push(Built::of(line(
            app,
            lit,
            false,
            vec![
                Span::raw("          "),
                Span::styled(format!("{label:<LABEL_W$}"), theme.dim1()),
                Span::raw("  "),
                Span::styled(mesimon_core::text::scrub_cells(&value, false), theme.base()),
            ],
            Vec::new(),
            width,
        )));
    }
    out
}

/// A `CROWN.md` change as a diff (N4): mark, line number and text in
/// columns of their own, a long line going on under `↳`. The last row
/// carries the change, for the read-first rule.
fn diff(app: &App, lit: bool, c: &ChangeSheet, i: usize, width: usize) -> Vec<Built> {
    let theme = &app.theme;
    let w = app.proposal_world();
    let p = &c.proposal;
    let mut out = Vec::new();
    if let Op::CrownDoc { scope: mesimon_core::command::CrownScope::Global, .. } = &p.changes[i].op
    {
        out.push(Built::of(bar_row(
            theme,
            lit,
            vec![
                Span::raw("      "),
                Span::styled(crate::app::proposals::GLOBAL_PATH.to_string(), theme.dim2()),
            ],
            width,
            Style::default(),
        )));
    }
    if let Op::CrownDoc { scope, .. } = p.changes[i].op {
        if mesimon_core::mcp::crown_doc_truncated(w.doc(scope).text) {
            out.extend(sentence(app, lit, "Crown’s inline view ended at 16 KiB", width));
        }
    }
    // lead 6, mark 2, number 4, gap 2
    let text_w = width.saturating_sub(6 + 2 + 4 + 2 + 1).max(8);
    let ascii = theme.glyph_tier() == crate::glyphs::Tier::Ascii;
    let mut last_style = theme.dim1();
    for row in proposal::doc_diff(p, i, &w, text_w, 1) {
        let (style, mark) = match row.mark {
            Mark::Hunk => (theme.dim2(), "@@"),
            Mark::Context => (theme.dim1(), " "),
            Mark::Add => (theme.base().add_modifier(Modifier::BOLD), "+"),
            Mark::Remove => (theme.dim2(), "-"),
            Mark::More => (last_style, if ascii { ">" } else { "↳" }),
        };
        if row.mark != Mark::More {
            last_style = style;
        }
        let text = truncate(&mesimon_core::text::scrub_cells(&row.text, false), text_w);
        let spans = if row.mark == Mark::Hunk {
            vec![Span::raw("      "), Span::styled(format!("@@ {text}"), style)]
        } else {
            let num = row.line.map_or(String::new(), |n| n.to_string());
            vec![
                Span::raw("      "),
                Span::styled(format!("{mark:<2}"), style),
                Span::styled(format!("{num:>4}"), theme.dim2()),
                Span::raw("  "),
                Span::styled(text, style),
            ]
        };
        out.push(Built::of(bar_row(theme, lit, spans, width, Style::default())));
    }
    // A file already as proposed has no line to show: one quiet row says
    // so, and it is the row that reads it.
    if out.len() == usize::from(global_path(p, i)) {
        out.push(Built::of(bar_row(
            theme,
            lit,
            vec![Span::raw("      "), Span::styled("already matches the file", theme.dim2())],
            width,
            Style::default(),
        )));
    }
    if let Some(b) = out.last_mut() {
        b.read = Some(i);
    }
    out
}

/// Whether change `i` is the global file's, whose diff opens on its path.
fn global_path(p: &proposal::Proposal, i: usize) -> bool {
    matches!(
        p.changes.get(i).map(|c| &c.op),
        Some(Op::CrownDoc { scope: mesimon_core::command::CrownScope::Global, .. })
    )
}

/// The open group's rows under its head.
#[allow(clippy::too_many_arguments)]
fn group_body(
    app: &App,
    s: &Sheet,
    h: &OpenHand,
    lit: bool,
    c: &ChangeSheet,
    g: usize,
    items: &[Item],
    cursor: Option<Item>,
    width: usize,
) -> Vec<Built> {
    let theme = &app.theme;
    let p = &c.proposal;
    let w = app.proposal_world();
    let who = app.asker_word(h);
    let group = &c.groups[g];
    let single = group.changes.len() == 1;
    let column = matches!(group.target, Some(Target::Column(_)));
    let mut out: Vec<Built> = Vec::new();
    let mut section = "";
    for &i in &group.changes {
        let r = proposal::row(p, i, &w);
        match &p.changes[i].op {
            Op::CrownDoc { .. } => {
                if app.proposal_docs_loaded(p, i) {
                    out.extend(diff(app, lit, c, i, width));
                } else {
                    let scope = match &p.changes[i].op {
                        Op::CrownDoc { scope, .. } => *scope,
                        _ => mesimon_core::command::CrownScope::Board,
                    };
                    let words = match app.proposal_doc_error(scope) {
                        Some(e) => e.to_string(),
                        None => "reading CROWN.md…".into(),
                    };
                    out.extend(sentence(app, lit, &words, width));
                }
            }
            Op::NewTier { tier, .. } => out.extend(tier_fields(app, lit, tier, width)),
            _ => {
                if column && !r.section.is_empty() && r.section != section {
                    section = r.section;
                    out.push(Built::of(bar_row(
                        theme,
                        lit,
                        vec![
                            Span::raw("      "),
                            Span::styled(
                                section.to_string(),
                                theme.dim1().add_modifier(Modifier::BOLD),
                            ),
                        ],
                        width,
                        Style::default(),
                    )));
                }
                let at = items.iter().position(|it| *it == Item::Change(i));
                let selected = s.note_edit.is_none() && cursor == Some(Item::Change(i));
                let mut rows = change_row(app, s, lit, c, i, selected, at, width);
                if s.note_edit.is_some() {
                    for b in &mut rows {
                        b.row = None;
                    }
                }
                out.extend(rows);
            }
        }
        // A column's settings speak under the one the cursor is on (or the
        // group's one change); the crown's words come last.
        if column && (single || cursor == Some(Item::Change(i))) {
            let d = does(app, c, i);
            if !d.is_empty() {
                out.extend(labelled(app, lit, "does", &d, theme.dim1(), width));
            }
            if !p.changes[i].why.trim().is_empty() {
                let quote = format!("“{}”", p.changes[i].why.trim());
                out.extend(labelled(app, lit, who, &quote, theme.base(), width));
            }
        }
    }
    // A tier, a default or a file says what it does once, for the group,
    // then the crown's words for each of its changes.
    if !column {
        let d = does(app, c, group.changes[0]);
        if !d.is_empty() {
            out.extend(labelled(app, lit, "does", &d, theme.dim1(), width));
        }
        let mut said: Vec<&str> = Vec::new();
        for &i in &group.changes {
            let why = p.changes[i].why.trim();
            if !why.is_empty() && !said.contains(&why) {
                said.push(why);
                out.extend(labelled(app, lit, who, &format!("“{why}”"), theme.base(), width));
            }
        }
    }
    // What holds a change, and what one leans on (W4, W6).
    for &i in &group.changes {
        let r = proposal::row(p, i, &w);
        match (c.status(i, &w), c.verdict(i)) {
            (Status::Held(_), _) => {
                out.extend(sentence(
                    app,
                    lit,
                    &format!(
                        "{} changed since {who} proposed this: it is {} now.",
                        r.label, r.before
                    ),
                    width,
                ));
                out.extend(sentence(
                    app,
                    lit,
                    "A held change is never applied; the others still can be.",
                    width,
                ));
                break;
            }
            (_, Some(Verdict::Needs(k))) => {
                let k = group_no(c, *k);
                out.extend(sentence(
                    app,
                    lit,
                    &format!("{} leans on change {k}, which is not kept.", r.label),
                    width,
                ));
                out.extend(sentence(
                    app,
                    lit,
                    &format!("Keep change {k} to keep this one."),
                    width,
                ));
                break;
            }
            _ => {}
        }
    }
    out
}

/// The proposal's rows under the hand's words (T-1573 S3).
pub(super) fn block(app: &App, s: &Sheet, h: &OpenHand, c: &ChangeSheet, width: usize) -> Laid {
    let theme = &app.theme;
    let lit = needs(app, h);
    let items = c.items();
    let cursor = crate::app::App::change_item(s);
    let cursor_at = s.cursor.min(items.len().saturating_sub(1));
    let mut out: Vec<Built> = vec![blank(theme, lit)];
    let mut focus: Option<(usize, usize)> = None;
    let mut caret = None;
    let typing = s.note_edit.is_some();
    app.answers.diff_head.set(None);
    for (g, _) in c.groups.iter().enumerate() {
        let at = items.iter().position(|it| *it == Item::Group(g));
        let selected = !typing && cursor == Some(Item::Group(g));
        let open = c.is_open(g);
        let lead = if selected { cursor_mark(app) } else { "  " };
        let label_style = if selected {
            Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD)
        } else {
            theme.base()
        };
        let tick = tick_mark(app, group_tick(app, c, g));
        let right = group_right(app, s, lit, c, g);
        // The long form where it fits beside its right words.
        let lead_w = lead.width() + tick.width() + 1 + format!("{}  ", g + 1).width();
        let room = width.saturating_sub(lead_w + super::super::super::spans_width(&right) + 4);
        let long = summary(app, c, g, open, false);
        let words = if long.width() <= room { long } else { summary(app, c, g, open, true) };
        let words = mesimon_core::text::scrub_cells(&words, false);
        let left = vec![
            Span::styled(lead.to_string(), label_style),
            Span::styled(format!("{tick} "), theme.base()),
            Span::styled(format!("{}  ", g + 1), if selected { label_style } else { theme.dim2() }),
            Span::styled(words, label_style),
        ];
        let head_line = out.len();
        out.push(Built {
            line: line(app, lit, selected, left, right, width),
            row: if typing { None } else { at },
            clarify: None,
            read: None,
        });
        if open {
            out.extend(group_body(app, s, h, lit, c, g, &items, cursor, width));
        }
        if selected {
            // A group's diff is read down from its head (`diff_scroll`).
            let top = (head_line + c.diff_scroll).min(out.len() - 1);
            focus = Some((top, out.len() - 1));
            app.answers.diff_head.set(Some(head_line));
        }
        if let Some(Item::Change(i)) = cursor {
            if c.groups[g].changes.contains(&i) {
                // The change's row and what it says under it.
                let first = out
                    .iter()
                    .position(|b| b.row == items.iter().position(|it| *it == Item::Change(i)));
                if let Some(first) = first {
                    let end = out[first + 1..]
                        .iter()
                        .position(|b| b.row.is_some())
                        .map_or(out.len() - 1, |k| first + k);
                    focus = Some((first, end));
                }
            }
        }
    }
    out.push(blank(theme, lit));
    // A refusal stands under what it refused, above the rows that act.
    if !app.answers.error.is_empty() {
        out.extend(words_lines(theme, lit, &app.answers.error, width, theme.err_text(), "  "));
        out.push(blank(theme, lit));
    }
    // Apply, Reject and the question back: the rows that act.
    let (applied, skipped, held, refused) = c.counts();
    let mut label = format!("Apply {}", crate::app::proposals::changes_word(applied));
    if skipped > 0 {
        label.push_str(&format!(" ∙ {skipped} skipped"));
    }
    if held > 0 {
        label.push_str(&format!(" ∙ {held} held"));
    }
    let apply_key = if app.change_unread(s).is_some() {
        "opens CROWN.md first".to_string()
    } else if refused > 0 {
        format!("{} cannot stand", crate::app::proposals::changes_word(refused))
    } else if s.armed {
        "enter again applies".into()
    } else {
        String::new()
    };
    let acts = [
        (Item::Apply, label, apply_key, "apply"),
        (Item::Reject, "Reject".to_string(), String::new(), "reject"),
    ];
    for (item, label, key, on) in acts {
        let idx = items.iter().position(|it| *it == item).unwrap_or(0);
        let selected = idx == cursor_at;
        let row = Row {
            label: format!("  {label}"),
            detail: String::new(),
            key,
            act: Act::Close,
            digit: None,
        };
        let noted = s.note_on.as_deref() == Some(on) && !s.note.is_empty();
        let extra = match &s.note_edit {
            Some(buf) if selected => Extra::Field(buf),
            _ if noted => Extra::Note(&s.note),
            None if selected && !s.armed => Extra::Hint("n note"),
            _ => Extra::None,
        };
        let from = out.len();
        let (mut lines, at) = row_lines(app, lit, &row, idx, selected, width, extra);
        if typing {
            for b in &mut lines {
                b.row = None;
            }
        }
        if let Some((y, x)) = at {
            caret = Some((out.len() + y, x));
        }
        out.extend(lines);
        // The armed Apply names every impact among the kept changes (N6).
        if item == Item::Apply && s.armed {
            let ink = if lit { theme.attn_text() } else { theme.attn_faded() };
            let impacts = app.change_impacts(s);
            let word_w = impacts.iter().map(|(w, _)| w.width()).max().unwrap_or(0);
            for (word, words) in impacts {
                let pad = " ".repeat(word_w - word.width() + 2);
                let room = width.saturating_sub(8 + word_w + 2).max(8);
                for (k, w) in crate::peek::wrap(&words, room, usize::MAX).into_iter().enumerate() {
                    let head = if k == 0 {
                        vec![
                            Span::raw("        "),
                            Span::styled(word.to_string(), ink),
                            Span::raw(pad.clone()),
                        ]
                    } else {
                        vec![Span::raw(" ".repeat(8 + word_w + 2))]
                    };
                    let mut spans = head;
                    spans.push(Span::styled(w, theme.dim1()));
                    out.push(Built::of(bar_row(theme, lit, spans, width, Style::default())));
                }
            }
        }
        if selected {
            focus = Some((from, out.len() - 1));
        }
    }
    // The question back, apart (T-1633).
    let who = app.asker_word(h);
    let key = if app.shift_enter_native() { "shift+enter" } else { "alt+enter" };
    let row = Row {
        label: "Clarify…".into(),
        detail: format!("ask {who} a question first"),
        key: if s.armed { String::new() } else { key.into() },
        act: Act::Clarify,
        digit: None,
    };
    let idx = items.iter().position(|it| *it == Item::Clarify).unwrap_or(0);
    let selected = idx == cursor_at && !typing;
    out.push(blank(theme, lit));
    let from = out.len();
    let (mut lines, _) = row_lines(app, lit, &row, idx, selected, width, Extra::None);
    // A click reaches it as a row (`point_answer`), never while a note is
    // written.
    for b in &mut lines {
        if typing {
            b.row = None;
        }
    }
    out.extend(lines);
    if selected {
        focus = Some((from, out.len() - 1));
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
