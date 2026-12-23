//! A proposal as the person reads it (T-1836): one line per change in the
//! Settings dialog's own words, a place's lines under one plain heading
//! where two or more share it, one grey sentence for what the board will do
//! without them, and why Approve is off when it is. The board's sheet and
//! the phone's both draw these, so the two read the same.

use super::{
    diff_counts, impact, layer, prompt_change, row, seen_tier, shown, spec, status, target,
    tier_users, ColRef, HelperField, Impact, Op, Plan, Proposal, Status, Target, Verdict, World,
    MOVES,
};
use crate::board::Board;
use crate::command::CrownScope;
use crate::tier::TierScope;

/// Where one line stands against the board as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LineState {
    #[default]
    Open,
    /// The target already is what the change would make it.
    AlreadySo,
    /// The target moved since the crown asked: what is there now.
    Changed(String),
}

/// One line of the sheet.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Line {
    /// The change this line is; a heading's first change.
    pub change: usize,
    /// A heading over the indented lines of one place.
    pub head: bool,
    /// Under a heading or a new column: drawn indented.
    pub indent: bool,
    pub what: String,
    /// What is there now; empty where nothing is (a new column, a new tag).
    pub before: String,
    pub after: String,
    /// A `CROWN.md` line: its diff follows it.
    pub doc: Option<CrownScope>,
    /// A helper's prompt: its whole text follows it, as a diff does.
    pub prompt: bool,
    pub state: LineState,
}

impl Line {
    /// Whether [`super::doc_diff`]'s rows follow this line.
    pub fn diffs(&self) -> bool {
        self.doc.is_some() || self.prompt
    }
}

/// The words for one change, before they are laid as a line.
struct Parts {
    /// The place a heading names.
    place: String,
    /// The setting's name under that heading.
    label: String,
    before: String,
    after: String,
    /// The whole line's words when it stands alone, where `place · label`
    /// would read wrong (a rename, a removal).
    solo: Option<String>,
    doc: Option<CrownScope>,
}

fn every(scope: TierScope) -> &'static str {
    match scope {
        TierScope::Board => "",
        TierScope::Machine => " on every board",
    }
}

/// A move rule's words: the column it sends a ticket to, or that it stays.
fn moves(v: &str) -> String {
    if v.is_empty() || v == "stays" {
        "stays".into()
    } else {
        format!("moves to {v}")
    }
}

/// The Settings dialog's words for a move rule's row.
fn move_label(key: &str) -> Option<&'static str> {
    Some(match key {
        "on_working" => "When an agent starts",
        "on_done" => "When a turn ends or a plan arrives",
        "on_merged" => "After its branch merges",
        "on_ticked" => "After its last box is ticked",
        _ => return None,
    })
}

/// Where `name` stands among `after`'s columns, in words.
fn placement(after: &Board, name: &str, fallback: String) -> String {
    let names: Vec<&str> = after.sorted_columns().iter().map(|c| c.name.as_str()).collect();
    let Some(k) = names.iter().position(|n| *n == name) else { return fallback };
    match (k.checked_sub(1).map(|j| names[j]), names.get(k + 1)) {
        (Some(a), Some(b)) => format!("between {a} and {b}"),
        (Some(a), None) => format!("last, after {a}"),
        (None, Some(b)) => format!("first, before {b}"),
        (None, None) => "the only column".into(),
    }
}

fn parts(p: &Proposal, i: usize, w: &World<'_>, after: &Board, who: &str, shared: bool) -> Parts {
    let c = &p.changes[i];
    let r = row(p, i, w);
    let blank = || Parts {
        place: String::new(),
        label: String::new(),
        before: String::new(),
        after: String::new(),
        solo: None,
        doc: None,
    };
    let (b, m) = (w.board, w.machine);
    let tier_name = |scope: TierScope, id: &str, was: &str| {
        seen_tier(b, m, scope, id).map(|t| t.name).unwrap_or_else(|| was.to_string())
    };
    match &c.op {
        Op::CrownDoc { scope, text } => {
            let place = match scope {
                CrownScope::Board => format!("{who}'s rules for this board"),
                CrownScope::Global => format!("{who}'s rules for every board"),
            };
            let after = if text.trim().is_empty() {
                "CROWN.md ∙ removed".to_string()
            } else {
                let (add, gone) = diff_counts(w.doc(*scope).text, text);
                let n = |k: usize| if k == 1 { "line" } else { "lines" };
                match (add, gone) {
                    (a, 0) => format!("CROWN.md ∙ {a} {} added", n(a)),
                    (0, g) => format!("CROWN.md ∙ {g} {} removed", n(g)),
                    (a, g) => format!("CROWN.md ∙ {a} {} added, {g} removed", n(a)),
                }
            };
            Parts { place, after, doc: Some(*scope), ..blank() }
        }
        Op::NewTier { scope, tier } => Parts {
            place: format!("New tier {}{}", tier.name, every(*scope)),
            after: tier.summary(),
            ..blank()
        },
        Op::TierField { scope, id, name, .. } => Parts {
            place: format!("Tier {}{}", tier_name(*scope, id, name), every(*scope)),
            label: r.label,
            before: r.before,
            after: r.after,
            ..blank()
        },
        Op::RemoveTier { scope, id, name } => {
            let now = layer(b, m, *scope).iter().find(|t| t.id == *id).map(|t| t.name.clone());
            let name = now.unwrap_or_else(|| name.clone());
            Parts {
                place: format!("Tier {name}{}", every(*scope)),
                after: "removed".into(),
                solo: Some(format!("Remove tier {name}{}", every(*scope))),
                ..blank()
            }
        }
        Op::DefaultTier { scope, .. } => Parts {
            place: format!("Default tier{}", every(*scope)),
            before: r.before,
            after: r.after,
            ..blank()
        },
        Op::NewHelper { .. } | Op::HelperField { field: HelperField::Text, .. } => {
            let place = match &c.op {
                Op::HelperField { id, name, .. } => {
                    let name = b.helper_def(id).map_or(name, |h| &h.name);
                    format!("Helper {name} ∙ Prompt")
                }
                Op::NewHelper { helper, .. } => format!("New helper {}", helper.name),
                _ => String::new(),
            };
            let (was, now) = prompt_change(&c.op, b).unwrap_or_default();
            let n = |k: usize| if k == 1 { "line" } else { "lines" };
            let after = match diff_counts(was, now) {
                (_, _) if was.is_empty() => {
                    let k = now.lines().count();
                    format!("starts on this prompt ∙ {k} {}", n(k))
                }
                (a, 0) => format!("{a} {} added", n(a)),
                (0, g) => format!("{g} {} removed", n(g)),
                (a, g) => format!("{a} {} added, {g} removed", n(a)),
            };
            Parts { place, after, ..blank() }
        }
        Op::HelperField { id, name, .. } => Parts {
            place: format!("Helper {}", b.helper_def(id).map_or(name, |h| &h.name)),
            label: r.label,
            before: r.before,
            after: r.after,
            ..blank()
        },
        Op::RemoveHelper { name, .. } => Parts {
            place: format!("Helper {name}"),
            after: "removed".into(),
            solo: Some(format!("Remove helper {name}")),
            ..blank()
        },
        Op::NewTag { name, group } => {
            let with = if shared && impact(p, i, w, true).contains(&Impact::Shared) {
                ", shared with your team"
            } else {
                ""
            };
            Parts {
                place: format!("New tag {name}"),
                after: format!("in group {group}{with}"),
                ..blank()
            }
        }
        Op::UndoTag { name, .. } => {
            Parts { place: format!("Tag {name}"), after: "removed".into(), ..blank() }
        }
        Op::NewColumn { name, after: at } => {
            let fallback = match at {
                Some(r) => format!("after {}", shown(p, r)),
                None => "last".into(),
            };
            Parts {
                place: format!("New column {name}"),
                after: placement(after, name, fallback),
                ..blank()
            }
        }
        Op::RenameColumn { .. } => Parts {
            place: shown(p, &target_col(p, i)),
            label: "Name".into(),
            before: r.before.clone(),
            after: r.after.clone(),
            solo: Some("Rename column".into()),
            ..blank()
        },
        Op::PlaceColumn { col, .. } => {
            let name = shown(p, col);
            Parts {
                place: name.clone(),
                label: "Place".into(),
                after: placement(after, &name, r.after),
                solo: Some(format!("Move column {name}")),
                ..blank()
            }
        }
        Op::RemoveColumn { col } => {
            let name = shown(p, col);
            Parts {
                place: name.clone(),
                label: "Column".into(),
                after: "removed".into(),
                solo: Some(format!("Remove column {name}")),
                ..blank()
            }
        }
        Op::Setting { col, key, .. } | Op::Target { col, key, .. } => {
            let (before, after) = if MOVES.contains(&key.as_str()) {
                (moves(&r.before), moves(&r.after))
            } else {
                (r.before, r.after)
            };
            Parts {
                place: shown(p, col),
                label: move_label(key).map_or(r.label, str::to_string),
                before,
                after,
                ..blank()
            }
        }
    }
}

fn target_col(p: &Proposal, i: usize) -> ColRef {
    match target(p, i) {
        Some(Target::Column(r)) => r,
        _ => ColRef::Made(i),
    }
}

fn state(p: &Proposal, i: usize, w: &World<'_>) -> LineState {
    match status(p, i, w) {
        Status::AlreadySo => LineState::AlreadySo,
        Status::Held(why) => LineState::Changed(why),
        Status::Open | Status::Unfinished => LineState::Open,
    }
}

/// The sheet's lines for `p`: a change each, in the proposal's order, a
/// place's changes gathered under its first. `after` is the board the plan
/// would make, where a new or moved column's neighbours are read; `who` is
/// the crown's provider word; `shared` whether this board's columns reach
/// other people.
pub fn lines(p: &Proposal, w: &World<'_>, after: &Board, who: &str, shared: bool) -> Vec<Line> {
    // A place's changes, in the order it first appears.
    let mut places: Vec<(Option<Target>, Vec<usize>)> = Vec::new();
    for i in 0..p.changes.len() {
        let t = target(p, i);
        match places.iter_mut().find(|(k, _)| t.is_some() && *k == t) {
            Some((_, list)) => list.push(i),
            None => places.push((t, vec![i])),
        }
    }
    let mut out = Vec::new();
    for (_, list) in places {
        let first = list[0];
        let made = matches!(p.changes[first].op, Op::NewColumn { .. });
        if list.len() == 1 && !made {
            let x = parts(p, first, w, after, who, shared);
            let what = match (&x.solo, x.label.is_empty()) {
                (Some(s), _) => s.clone(),
                (None, true) => x.place,
                (None, false) => format!("{} ∙ {}", x.place, x.label),
            };
            out.push(Line {
                change: first,
                what,
                before: x.before,
                after: x.after,
                doc: x.doc,
                prompt: prompt_change(&p.changes[first].op, w.board).is_some(),
                state: state(p, first, w),
                ..Line::default()
            });
            // What a new tier is for goes with it: Approve writes it too.
            if let Op::NewTier { tier, .. } = &p.changes[first].op {
                if !tier.description.trim().is_empty() {
                    out.push(Line {
                        change: first,
                        indent: true,
                        what: "Description".into(),
                        after: tier.description.clone(),
                        ..Line::default()
                    });
                }
            }
            continue;
        }
        let rest = if made {
            let x = parts(p, first, w, after, who, shared);
            out.push(Line {
                change: first,
                head: true,
                what: x.place,
                after: x.after,
                state: state(p, first, w),
                ..Line::default()
            });
            &list[1..]
        } else {
            let x = parts(p, first, w, after, who, shared);
            out.push(Line { change: first, head: true, what: x.place, ..Line::default() });
            &list[..]
        };
        for &i in rest {
            let x = parts(p, i, w, after, who, shared);
            out.push(Line {
                change: i,
                indent: true,
                what: if x.label.is_empty() { x.place } else { x.label },
                // A column this proposal makes has nothing there before.
                before: if made { String::new() } else { x.before },
                after: x.after,
                doc: x.doc,
                state: state(p, i, w),
                ..Line::default()
            });
        }
    }
    out
}

/// What one setting makes its column do without the person.
fn act(key: &str, after: &str) -> Option<String> {
    Some(match key {
        "train" if after == "auto-merge" => "merges branches".into(),
        "train" => "asks agents to rebase".into(),
        key if MOVES.contains(&key) => format!("moves tickets to {after}"),
        "arrives_on" => format!("takes in tickets by itself ({after})"),
        "arrives_env" => format!("takes in tickets deployed to {after}"),
        "free_worktree" => "frees merged worktrees".into(),
        "reclaim" | "offers" => "offers to sleep or archive finished tickets".into(),
        "sleep_after_minutes" => format!("sleeps idle agents after {after}"),
        _ => return None,
    })
}

/// The entry check a setting turned off, as "without …" words.
fn gate(key: &str) -> &'static str {
    match key {
        "requires_merge" => "a merged branch",
        "requires_pipeline" => "a passed pipeline",
        "requires_ticked" => "every box ticked",
        _ => "the tag check",
    }
}

/// The grey sentences under the lines, only those that apply: what a
/// column will do by itself once approved, agents that will ask less,
/// checks that turn off, and how far the change reaches.
pub fn notes(p: &Proposal, w: &World<'_>, shared: bool) -> Vec<String> {
    let mut acts: Vec<(String, Vec<String>)> = Vec::new();
    let mut freer: Vec<String> = Vec::new();
    let mut gates: Vec<String> = Vec::new();
    let (mut machine, mut team) = (false, false);
    for i in 0..p.changes.len() {
        let words = impact(p, i, w, shared);
        machine |= words.contains(&Impact::EveryBoard);
        team |= words.contains(&Impact::Shared);
        let (col, key) = match &p.changes[i].op {
            Op::Setting { col, key, .. } | Op::Target { col, key, .. } => (shown(p, col), key),
            _ => continue,
        };
        let r = row(p, i, w);
        if words.contains(&Impact::ActsByItself) {
            if let Some(a) = act(key, &r.after) {
                match acts.iter_mut().find(|(c, _)| *c == col) {
                    Some((_, list)) if !list.contains(&a) => list.push(a),
                    Some(_) => {}
                    None => acts.push((col.clone(), vec![a])),
                }
            } else {
                let label = spec(key).map_or(key.as_str(), |s| s.label);
                let s = format!("Agents in {col} ask you less: {label} {}.", r.after);
                if !freer.contains(&s) {
                    freer.push(s);
                }
            }
        }
        if words.contains(&Impact::GateOff) {
            gates.push(format!("Tickets enter {col} without {}.", gate(key)));
        }
    }
    let mut out = Vec::new();
    if !acts.is_empty() {
        let said: Vec<String> = acts
            .into_iter()
            .map(|(col, mut list)| {
                // Merging leads: it is the one the person most needs to see.
                list.sort_by_key(|a| !a.starts_with("merges"));
                format!("{col} {}", list.join(" and "))
            })
            .collect();
        out.push(format!("After approving, {} without asking you.", said.join("; ")));
    }
    out.extend(freer);
    out.extend(gates);
    // A removed tier's tickets lose their pick, and Undo cannot give it back.
    for c in &p.changes {
        let Op::RemoveTier { id, name, .. } = &c.op else { continue };
        let users = tier_users(w.board, id);
        let who = match users.as_slice() {
            [] => continue,
            [one] => format!("{one} picked {name} and goes"),
            [rest @ .., last] => format!("{} and {last} picked {name} and go", rest.join(", ")),
        };
        out.push(format!("{who} back to the default tier; Undo does not pick it again."));
    }
    if machine {
        out.push("This changes every board on this machine.".into());
    }
    if team {
        out.push("The people this board is shared with see these changes.".into());
    }
    out
}

/// Why Approve is off, if it is: a target moved since the crown asked, or
/// the board would refuse a change. `None` while the whole proposal stands.
pub fn blocked(p: &Proposal, plan: &Plan, w: &World<'_>, who: &str) -> Option<String> {
    let again = format!("Reject it with a note, and {who} can propose again.");
    let held = (0..p.changes.len()).any(|i| matches!(status(p, i, w), Status::Held(_)));
    if held || plan.verdicts.iter().any(|v| matches!(v, Verdict::Held(_))) {
        return Some(format!("The board changed since {who} proposed this. {again}"));
    }
    if let Some(why) = plan.verdicts.iter().find_map(|v| match v {
        Verdict::Refused(why) => Some(why),
        _ => None,
    }) {
        return Some(format!("The board would refuse this: {why}. {again}"));
    }
    if !plan.stands()
        || plan.verdicts.iter().any(|v| !matches!(v, Verdict::Apply | Verdict::AlreadySo))
    {
        return Some(format!("The board changed since {who} proposed this. {again}"));
    }
    None
}

/// A fingerprint of what a sheet shows for `p` at `revision`: each change's
/// state and verdict, each line's words (a new column's place among them),
/// the grey sentences and each `CROWN.md`'s revision. The board's sheet and
/// the phone's both send it with Approve, and the daemon approves only while
/// its own reading gives the same, so nothing is written that the person
/// was not shown (T-1836). `shared` is whether the sheet said the board's
/// people see these changes, so a board shared since it was drawn is not
/// approved from it. The crown's provider word, which the two clients may
/// word differently, is left out.
pub fn shown_stamp(
    revision: u64,
    p: &Proposal,
    plan: &Plan,
    w: &World<'_>,
    shared: bool,
) -> String {
    let mut buf = Vec::new();
    let push = |buf: &mut Vec<u8>, s: &str| {
        buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    };
    buf.extend_from_slice(&revision.to_le_bytes());
    push(&mut buf, &p.digest());
    for i in 0..p.changes.len() {
        push(&mut buf, &format!("{:?}", status(p, i, w)));
        push(&mut buf, &format!("{:?}", plan.verdicts.get(i)));
        if let Op::CrownDoc { scope, .. } = p.changes[i].op {
            push(&mut buf, &format!("{:?}", w.doc(scope).rev));
        }
    }
    for l in lines(p, w, &plan.board, "", shared) {
        push(&mut buf, &format!("{}|{}|{}|{}|{:?}", l.indent, l.what, l.before, l.after, l.state));
    }
    for n in notes(p, w, shared) {
        push(&mut buf, &n);
    }
    format!("{:016x}", crate::text::fnv1a(buf))
}
