//! A crown's proposed setup changes (T-1573, slice S1): the pure half.
//!
//! The crown may show the person changes to `CROWN.md` (global or board),
//! agent tiers, columns and their settings, and new tags; only the person's Apply
//! writes them. This module holds what a proposal *is* and everything that
//! can be decided without touching disk: reading the crown's shapes into
//! atomic changes ([`build`]), the status of each change against the board
//! as it is now ([`status`], derived and never stored), the candidate board
//! a person's kept changes would make ([`plan`]), the words that flag a
//! change with weight ([`impact`]), the rows a screen draws ([`row`],
//! [`diff_rows`]) and what the crown is told ([`quote`], [`outcome`]).
//!
//! The daemon owns the rest (S2): the tool, the proposal's file, the three
//! person commands and every write. It calls [`plan`] at Apply and writes
//! what the plan holds; the TUI calls the same function on every toggle.
//!
//! Two rules shape the types. A change names its target by a handle fixed
//! when the crown proposed ([`ColRef`], a tier's id), never by text looked
//! up later: a column has no id, so a rename inside the proposal would
//! otherwise move every later change onto a name that is not there. And a
//! change's status is recomputed from live state each time, so a restart, a
//! second Apply after a failed write and the person making the edit by hand
//! all come out right with no state machine.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::board::{
    sanitize_column_description, sanitize_column_name, sanitize_environment, sanitize_note,
    AgentProvider, AgyMode, Arrival, Board, ClaudeMode, CodexApproval, CodexSandbox,
    ColumnSettings, TrainReach, COLUMN_NAME_MAX_BYTES,
};
use crate::command::CrownScope;
use crate::crowndoc::written_rev;
use crate::mcp::CROWN_DOC_MAX_BYTES;
use crate::text::{fnv1a, nonblank, scrub_text};
use crate::tier::{self, Book, Effort, MachineTiers, Tier, TierScope};

/// `AskSpec.kind` of the hand a proposal rides on. The hand carries nothing
/// else of the proposal: `AskSpec` is `deny_unknown_fields` and syncs to the
/// person's other computers, so the body is a file keyed by the hand's id.
pub const KIND: &str = "change";

/// The most atomic changes one proposal holds, after flattening.
pub const MAX_CHANGES: usize = 12;

/// The most a proposal's body may weigh, serialized.
pub const MAX_BODY_BYTES: usize = 128 * 1024;

/// The refusal for a proposal that would change nothing.
pub const NOTHING: &str = "nothing to change";

/// D15: a ticket with a live agent refuses a tier of another provider, so a
/// proposal never moves a tier's provider under it.
pub const PROVIDER_FIXED: &str =
    "a proposal cannot change a tier's provider; a different provider is a new tier";

/// The refusal for a column placed before itself.
pub const SELF_PLACED: &str = "a column cannot be placed before itself";

/// A column, held by handle: the name it had when the crown proposed, or the
/// change in this proposal that makes it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColRef {
    Name(String),
    Made(usize),
}

/// The fields of an existing tier a proposal may change. `provider` is not
/// one of them ([`PROVIDER_FIXED`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TierField {
    Name,
    Model,
    Effort,
    Description,
}

impl TierField {
    pub const ALL: [TierField; 4] =
        [TierField::Name, TierField::Model, TierField::Effort, TierField::Description];

    pub fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Model => "model",
            Self::Effort => "effort",
            Self::Description => "description",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Model => "Model",
            Self::Effort => "Effort",
            Self::Description => "Description",
        }
    }

    fn of(self, t: &Tier) -> String {
        match self {
            Self::Name => t.name.clone(),
            Self::Model => t.model.clone(),
            Self::Effort => t.effort.word().to_string(),
            Self::Description => t.description.clone(),
        }
    }

    fn set(self, t: &mut Tier, value: &str) -> Result<(), String> {
        match self {
            Self::Name => t.name = value.to_string(),
            Self::Model => t.model = value.to_string(),
            Self::Effort => t.effort = effort_of(value)?,
            Self::Description => t.description = value.to_string(),
        }
        Ok(())
    }
}

/// One atomic delta. `name` on the tier variants is the tier's name when the
/// crown proposed, for the words alone: the id is the handle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// The whole file; empty removes it.
    CrownDoc {
        scope: CrownScope,
        #[serde(default)]
        text: String,
    },
    /// `tier.id` is minted when the crown proposes, so a retried Apply makes
    /// the same tier and a default naming it resolves.
    NewTier {
        scope: TierScope,
        tier: Tier,
    },
    TierField {
        scope: TierScope,
        id: String,
        #[serde(default)]
        name: String,
        field: TierField,
        #[serde(default)]
        value: String,
    },
    RemoveTier {
        scope: TierScope,
        id: String,
        #[serde(default)]
        name: String,
    },
    DefaultTier {
        scope: TierScope,
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        name: String,
    },
    NewTag {
        #[serde(default)]
        name: String,
        #[serde(default)]
        group: u8,
    },
    /// Built in memory by the person's Undo, never accepted from a proposal file.
    #[serde(skip_deserializing)]
    UndoTag {
        name: String,
        group: u8,
        hand: ulid::Ulid,
    },
    NewColumn {
        name: String,
        #[serde(default)]
        after: Option<ColRef>,
    },
    RenameColumn {
        col: ColRef,
        to: String,
    },
    /// Before `before` in board order, else last.
    PlaceColumn {
        col: ColRef,
        #[serde(default)]
        before: Option<ColRef>,
    },
    /// One setting of [`SETTINGS`], its value as the column file spells it
    /// and `null` for the default.
    Setting {
        col: ColRef,
        key: String,
        #[serde(default)]
        value: Value,
    },
    /// `on_working`, `on_done` or `on_merged`: the column a ticket moves to,
    /// held by handle, `None` for "stays".
    Target {
        col: ColRef,
        key: String,
        #[serde(default)]
        to: Option<ColRef>,
    },
    RemoveColumn {
        col: ColRef,
    },
}

/// What the target was when the crown proposed: the value a change may
/// replace. Anything else on disk at Apply holds the change.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Base {
    #[default]
    None,
    Doc {
        #[serde(default)]
        rev: Option<u64>,
        #[serde(default)]
        bytes: u64,
    },
    /// An in-memory Undo of a present file. Even empty text creates a file.
    #[serde(skip)]
    RestoreDoc {
        rev: Option<u64>,
    },
    Value {
        #[serde(default)]
        value: Value,
    },
    Tier {
        tier: Tier,
    },
}

impl Base {
    fn value(&self) -> Option<&Value> {
        match self {
            Base::Value { value } => Some(value),
            _ => None,
        }
    }

    /// The base when it is a string: a column's name, a tier's id or field.
    fn text(&self) -> Option<&str> {
        self.value().and_then(Value::as_str)
    }

    /// Whether a column setting reading `now` is still what the crown saw.
    fn holds(&self, now: &Value) -> bool {
        self.value() == Some(now) || (*self == Base::None && now.is_null())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub op: Op,
    #[serde(default)]
    pub base: Base,
    /// The crown's own reason for this change, one line.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

impl Change {
    /// The op alone, the ids this proposal minted aside (`minted`): a new
    /// tier's own, and a default's that names it, which is then known by
    /// the tier's name.
    fn key_among(&self, minted: &[&str]) -> String {
        let mut op = self.op.clone();
        match &mut op {
            Op::NewTier { tier, .. } => tier.id.clear(),
            Op::DefaultTier { id, .. } if id.as_deref().is_some_and(|i| minted.contains(&i)) => {
                *id = Some(String::new());
            }
            _ => {}
        }
        format!("{:016x}", fnv1a(serde_json::to_string(&op).unwrap_or_default().bytes()))
    }
}

/// A proposal's body: what the daemon keeps in the proposal's file.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Proposal {
    #[serde(default)]
    pub reason: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    #[serde(default)]
    pub changes: Vec<Change>,
    /// The [`Proposal::key`]s the person skipped, stored so they outlive a
    /// closed screen, a question back, a renewal and a restart.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
}

impl Proposal {
    /// What change `i` is, whoever proposed it and whenever: its op, with
    /// no id minted for this proposal in it. A skip and a "declined before"
    /// mark are kept under it, so both survive the crown's renewal.
    pub fn key(&self, i: usize) -> String {
        let minted: Vec<&str> = self
            .changes
            .iter()
            .filter_map(|c| match &c.op {
                Op::NewTier { tier, .. } => Some(tier.id.as_str()),
                _ => None,
            })
            .collect();
        self.changes.get(i).map(|c| c.key_among(&minted)).unwrap_or_default()
    }

    pub fn keys(&self) -> Vec<String> {
        (0..self.changes.len()).map(|i| self.key(i)).collect()
    }

    pub fn is_skipped(&self, i: usize) -> bool {
        i < self.changes.len() && self.skipped.contains(&self.key(i))
    }

    /// Skip or keep change `i`.
    pub fn set_skipped(&mut self, i: usize, skip: bool) {
        if i >= self.changes.len() {
            return;
        }
        let key = self.key(i);
        self.skipped.retain(|k| *k != key);
        if skip {
            self.skipped.push(key);
        }
    }

    /// What a screen showed: the reason, the why and the changes, the
    /// person's skips aside. An Apply names it, and a proposal that moved
    /// between the draw and the press is refused.
    pub fn digest(&self) -> String {
        let shown = (&self.reason, &self.why, &self.changes);
        format!("{:016x}", fnv1a(serde_json::to_string(&shown).unwrap_or_default().bytes()))
    }
}

/// One `CROWN.md` as the daemon last read it: `rev` is `None` where the
/// file is absent. The writer supplies the complete reviewable disk text
/// for undo, and a preview client may supply its editor readback.
#[derive(Debug, Clone, Copy, Default)]
pub struct Doc<'a> {
    pub rev: Option<u64>,
    pub bytes: u64,
    pub text: &'a str,
}

/// Everything a proposal is read against.
#[derive(Debug, Clone, Copy)]
pub struct World<'a> {
    pub board: &'a Board,
    pub machine: &'a MachineTiers,
    pub global: Doc<'a>,
    pub doc: Doc<'a>,
}

impl<'a> World<'a> {
    pub fn doc(&self, scope: CrownScope) -> &Doc<'a> {
        match scope {
            CrownScope::Global => &self.global,
            CrownScope::Board => &self.doc,
        }
    }
}

/// A `CROWN.md` rev as the crown reads and returns it.
pub fn rev_stamp(rev: u64) -> String {
    format!("{rev:016x}")
}

pub fn parse_rev(stamp: &str) -> Option<u64> {
    (stamp.len() == 16).then(|| u64::from_str_radix(stamp, 16).ok()).flatten()
}

// ------------------------------------------------------- column settings

/// One column setting a proposal may change: the key the column file
/// spells, and the COLUMN dialog's own label and section for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub section: &'static str,
}

const fn spec_of(key: &'static str, label: &'static str, section: &'static str) -> SettingSpec {
    SettingSpec { key, label, section }
}

/// Every field of `ColumnSettings`, in the dialog's order. A test fails
/// when the struct gains a field this table lacks.
pub const SETTINGS: &[SettingSpec] = &[
    spec_of("description", "Description", ""),
    spec_of("collapsed", "Collapsed", "LOOK"),
    spec_of("collapsed_when_empty", "Collapsed when empty", "LOOK"),
    spec_of("width", "Width", "LOOK"),
    spec_of("stacked", "Stack", "LOOK"),
    spec_of("refuses_new", "Filed here", "NEW TICKETS"),
    spec_of("workspace", "Workspace", "NEW TICKETS"),
    spec_of("arrives_on", "Moves in when", "COMING IN"),
    spec_of("arrives_env", "Deployed to", "COMING IN"),
    spec_of("requires_merge", "Needs merged branch", "COMING IN"),
    spec_of("requires_pipeline", "Needs passed pipeline", "COMING IN"),
    spec_of("blocked_tags", "Block entry with tags", "COMING IN"),
    spec_of("requires_ticked", "Needs boxes ticked", "COMING IN"),
    spec_of("on_working", "Agent starts working", "GOING OUT"),
    spec_of("on_done", "Turn end or plan", "GOING OUT"),
    spec_of("on_merged", "Branch merged", "GOING OUT"),
    spec_of("free_worktree", "Free worktree", "FINISHED TICKETS"),
    spec_of("reclaim", "Offer", "FINISHED TICKETS"),
    spec_of("offers", "Offer", "FINISHED TICKETS"),
    spec_of("train", "Auto merge", "FINISHED TICKETS"),
    spec_of("claude_mode", "Mode", "AGENT BEHAVIOUR"),
    spec_of("codex_sandbox", "Codex sandbox", "AGENT BEHAVIOUR"),
    spec_of("codex_approval", "Codex approvals", "AGENT BEHAVIOUR"),
    spec_of("agy_mode", "agy mode", "AGENT BEHAVIOUR"),
    spec_of("agent_tools", "Tools", "AGENT BEHAVIOUR"),
    spec_of("sleep_after_minutes", "Sleep after", "AGENT BEHAVIOUR"),
];

/// The three settings whose value is another column.
pub const MOVES: [&str; 3] = ["on_working", "on_done", "on_merged"];

pub fn spec(key: &str) -> Option<&'static SettingSpec> {
    SETTINGS.iter().find(|s| s.key == key)
}

fn settings_map(s: &ColumnSettings) -> Map<String, Value> {
    match serde_json::to_value(s) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

/// A setting's value as the column file spells it, `null` at its default
/// (every default is skipped on disk).
pub fn setting(s: &ColumnSettings, key: &str) -> Value {
    settings_map(s).remove(key).unwrap_or(Value::Null)
}

/// `s` with one setting replaced, read through the column file's own
/// parser, so a word it would not take is refused in its words. The two
/// strings a person could type cross their sanitizers.
pub fn with_setting(
    s: &ColumnSettings,
    key: &str,
    value: &Value,
) -> Result<ColumnSettings, String> {
    if spec(key).is_none() {
        return Err(format!("no column setting {key}"));
    }
    let mut m = settings_map(s);
    if value.is_null() {
        m.remove(key);
    } else {
        m.insert(key.to_string(), value.clone());
    }
    let mut next: ColumnSettings =
        serde_json::from_value(Value::Object(m)).map_err(|e| format!("{key}: {e}"))?;
    match key {
        "description" => {
            next.description = next.description.as_deref().and_then(sanitize_column_description);
        }
        "arrives_env" => {
            next.arrives_env = next.arrives_env.as_deref().and_then(sanitize_environment);
        }
        _ => {}
    }
    Ok(next)
}

fn normal(key: &str, value: &Value) -> Result<Value, String> {
    Ok(setting(&with_setting(&ColumnSettings::default(), key, value)?, key))
}

/// The dialog's word for a setting's value.
pub fn setting_word(key: &str, s: &ColumnSettings) -> String {
    let on = |b: bool| if b { "on" } else { "off" }.to_string();
    let stays = |t: &Option<String>| t.clone().unwrap_or_else(|| "stays".into());
    match key {
        "description" => s.description.clone().unwrap_or_else(|| "none".into()),
        "collapsed" => on(s.collapsed),
        "collapsed_when_empty" => on(s.collapsed_when_empty),
        "width" => s.width.word().into(),
        "stacked" => on(s.stacked),
        // The row reads "Filed here": on where the column takes new tickets.
        "refuses_new" => on(!s.refuses_new),
        "workspace" => s.workspace.map_or("the board's".into(), |w| w.word().into()),
        "arrives_on" => s.arrives_on.word().into(),
        "arrives_env" => s.arrives_env.clone().unwrap_or_else(|| "none".into()),
        "requires_merge" => on(s.requires_merge),
        "requires_pipeline" => on(s.requires_pipeline),
        "blocked_tags" => s.blocked_tags_word(),
        "requires_ticked" => on(s.requires_ticked),
        "on_working" => stays(&s.on_working),
        "on_done" => stays(&s.on_done),
        "on_merged" => stays(&s.on_merged),
        "free_worktree" => on(s.free_worktree),
        "reclaim" => on(s.reclaim),
        "offers" => s.offers.unwrap_or_default().word().into(),
        "train" => s.train.word().into(),
        "claude_mode" => s.claude_mode.word().into(),
        "codex_sandbox" => s.codex_sandbox.word().into(),
        "codex_approval" => s.codex_approval.word().into(),
        "agy_mode" => s.agy_mode.word().into(),
        "agent_tools" => s.agent_tools.word().into(),
        "sleep_after_minutes" => match s.sleep_after_minutes {
            0 => "off".into(),
            n => format!("{n} min"),
        },
        _ => String::new(),
    }
}

fn word_of(key: &str, value: &Value) -> String {
    with_setting(&ColumnSettings::default(), key, value)
        .map(|s| setting_word(key, &s))
        .unwrap_or_default()
}

// ------------------------------------------------------------- handles

fn made_name(p: &Proposal, r: &ColRef) -> Option<String> {
    match r {
        ColRef::Name(n) => Some(n.clone()),
        ColRef::Made(k) => match p.changes.get(*k).map(|c| &c.op) {
            Some(Op::NewColumn { name, .. }) => Some(name.clone()),
            _ => None,
        },
    }
}

/// The name the column behind `r` has before change `upto`, on a board
/// where some of this proposal's own renames may already have landed: a
/// rename counts as landed when its new name is there and the old is not.
fn chain(p: &Proposal, upto: usize, r: &ColRef, b: &Board) -> Option<String> {
    let mut name = made_name(p, r)?;
    for c in p.changes.iter().take(upto) {
        if let Op::RenameColumn { col, to } = &c.op {
            if col == r && b.column(to).is_some() && b.column(&name).is_none() {
                name = to.clone();
            }
        }
    }
    Some(name)
}

/// The column behind `r` on `b` now, under whatever name it has.
fn live(p: &Proposal, r: &ColRef, b: &Board) -> Option<String> {
    chain(p, usize::MAX, r, b).filter(|n| b.column(n).is_some())
}

/// The name a handle is spoken by: the proposal's own latest name for it.
pub fn shown(p: &Proposal, r: &ColRef) -> String {
    let mut name = made_name(p, r).unwrap_or_default();
    for (i, c) in p.changes.iter().enumerate() {
        if let Op::RenameColumn { col, to } = &c.op {
            if col == r && !p.is_skipped(i) {
                name = to.clone();
            }
        }
    }
    name
}

fn col_of(op: &Op) -> Option<&ColRef> {
    match op {
        Op::RenameColumn { col, .. }
        | Op::PlaceColumn { col, .. }
        | Op::Setting { col, .. }
        | Op::Target { col, .. }
        | Op::RemoveColumn { col } => Some(col),
        _ => None,
    }
}

fn refs(op: &Op) -> Vec<&ColRef> {
    let mut out: Vec<&ColRef> = col_of(op).into_iter().collect();
    match op {
        Op::NewColumn { after: Some(r), .. }
        | Op::PlaceColumn { before: Some(r), .. }
        | Op::Target { to: Some(r), .. } => out.push(r),
        _ => {}
    }
    out
}

/// The changes `i` cannot stand without: the one that makes a column it
/// names, or the tier its default names. A rename has no dependents, since
/// every other change holds the column itself.
pub fn parents(p: &Proposal, i: usize) -> Vec<usize> {
    let Some(c) = p.changes.get(i) else { return Vec::new() };
    let mut out: Vec<usize> = refs(&c.op)
        .into_iter()
        .filter_map(|r| match r {
            ColRef::Made(k) if *k != i => Some(*k),
            _ => None,
        })
        .collect();
    if let Op::DefaultTier { id: Some(id), .. } = &c.op {
        out.extend(p.changes.iter().enumerate().filter_map(|(k, c)| match &c.op {
            Op::NewTier { tier, .. } if tier.id == *id => Some(k),
            _ => None,
        }));
    }
    out.sort_unstable();
    out.dedup();
    out
}

// --------------------------------------------------------------- tiers

fn effort_of(word: &str) -> Result<Effort, String> {
    let word = word.trim();
    if word.is_empty() {
        return Ok(Effort::Default);
    }
    match serde_json::from_value::<Effort>(Value::String(word.to_ascii_lowercase())) {
        Ok(e) if e != Effort::Unknown => Ok(e),
        _ => Err(format!("no effort called {word}")),
    }
}

fn scope_word(scope: TierScope) -> &'static str {
    match scope {
        TierScope::Machine => "machine",
        TierScope::Board => "board",
    }
}

fn layer<'a>(b: &'a Board, m: &'a MachineTiers, scope: TierScope) -> &'a [Tier] {
    match scope {
        TierScope::Machine => &m.tiers,
        TierScope::Board => &b.tiers,
    }
}

/// A layer's default, as a tier's id. The machine's `claude` is no choice
/// (`SetDefaultTier` stores none for it), and a board from before tiers
/// that chose its provider chose that built-in (`Book::board_default`).
fn default_id(b: &Board, m: &MachineTiers, scope: TierScope) -> Option<String> {
    match scope {
        TierScope::Machine => m.default_tier.clone().filter(|id| id != tier::CLAUDE),
        TierScope::Board => b.default_tier.clone().or(match b.agent_provider {
            AgentProvider::ClaudeCode => None,
            provider => Some(tier::builtin_id(provider).to_string()),
        }),
    }
}

/// The tier a default in `scope` may name: any the board resolves for the
/// board's, and for the machine's a built-in or a machine tier, since a
/// board's own tier is no tier on the machine's other boards.
fn default_tier_of(b: &Board, m: &MachineTiers, scope: TierScope, id: &str) -> Option<Tier> {
    let book = Book::new(m, b);
    match scope {
        TierScope::Board => book.get(id),
        TierScope::Machine if tier::is_builtin_id(id) => book.get(id),
        TierScope::Machine => m.tiers.iter().find(|t| t.id == id).cloned(),
    }
}

fn boards_own(name: &str) -> String {
    format!("{name} is this board's tier; a machine default is a machine tier")
}

/// The tier an edit in `scope` starts from: that layer's entry, and for a
/// board the machine's where the board has none (an edit there makes the
/// board's own version).
fn seen_tier(b: &Board, m: &MachineTiers, scope: TierScope, id: &str) -> Option<Tier> {
    let own = layer(b, m, scope).iter().find(|t| t.id == id);
    match scope {
        TierScope::Machine => own.cloned(),
        TierScope::Board => own.or_else(|| m.tiers.iter().find(|t| t.id == id)).cloned(),
    }
}

/// `SaveTier`'s checks, in its words.
fn check_tier(t: &Tier, scope: TierScope, b: &Board, m: &MachineTiers) -> Result<(), String> {
    if t.id.is_empty() || t.is_builtin() {
        return Err("the built-in tiers cannot be edited".into());
    }
    let taken: Vec<Tier> = match scope {
        TierScope::Machine => m.tiers.iter().chain(b.tiers.iter()).cloned().collect(),
        TierScope::Board => Book::new(m, b).all(),
    };
    tier::check_name(&t.name, &taken, Some(&t.id))?;
    tier::check_model(&t.model)?;
    if !Effort::ring(t.provider).contains(&t.effort) {
        return Err(format!("{} has no {} effort", t.provider.label(), t.effort.word()));
    }
    Ok(())
}

fn put_tier(t: Tier, scope: TierScope, b: &mut Board, m: &mut MachineTiers) {
    let list = match scope {
        TierScope::Machine => &mut m.tiers,
        TierScope::Board => &mut b.tiers,
    };
    match list.iter_mut().find(|x| x.id == t.id) {
        Some(slot) => *slot = t,
        None => list.push(t),
    }
}

/// The column after `name` in the board's order.
fn next_column(b: &Board, name: &str) -> Option<String> {
    let sorted = b.sorted_columns();
    let at = sorted.iter().position(|c| c.name == name)?;
    sorted.get(at + 1).map(|c| c.name.clone())
}

/// The keys of this board's tickets that picked tier `id`.
pub fn tier_users(b: &Board, id: &str) -> Vec<String> {
    b.tickets
        .iter()
        .filter(|t| !t.is_archived() && t.tier.as_deref() == Some(id))
        .map(|t| t.short_key.clone())
        .collect()
}

// -------------------------------------------------------------- status

/// Where a change stands against the board as it is now. Derived on every
/// read; nothing of it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// The target is as it was when the crown proposed.
    Open,
    /// The target already is what the change would make it, whoever made it so.
    AlreadySo,
    /// The target moved to something else: the change is never applied, and
    /// the words say what is there now.
    Held(String),
    /// A rename whose columns file landed while tickets still carry the old
    /// name: Apply brings them along.
    Unfinished,
}

fn held_now(key: &str, value: &Value) -> Status {
    Status::Held(format!("now {}", word_of(key, value)))
}

pub fn status(p: &Proposal, i: usize, w: &World<'_>) -> Status {
    let Some(c) = p.changes.get(i) else { return Status::Held("no such change".into()) };
    let (b, m) = (w.board, w.machine);
    // A column this proposal makes is not there to compare with yet.
    let absent = |r: &ColRef| match r {
        ColRef::Made(_) => Status::Open,
        ColRef::Name(n) => Status::Held(format!("no such column: {n}")),
    };
    match &c.op {
        Op::CrownDoc { scope, text } => {
            let now = w.doc(*scope).rev;
            let proposed = if matches!(c.base, Base::RestoreDoc { .. }) {
                Some(crate::crowndoc::disk_rev(text.as_bytes(), text.len() as u64))
            } else {
                (!text.trim().is_empty()).then(|| written_rev(text))
            };
            let base = match &c.base {
                Base::Doc { rev, .. } | Base::RestoreDoc { rev } => *rev,
                _ => None,
            };
            if now == proposed {
                Status::AlreadySo
            } else if now == base {
                Status::Open
            } else {
                Status::Held(format!("{} changed on disk", scope.rail_label()))
            }
        }
        Op::NewTier { scope, tier } => match layer(b, m, *scope).iter().find(|t| t.id == tier.id) {
            Some(t) if t == tier => Status::AlreadySo,
            Some(t) => Status::Held(format!("{} was edited", t.name)),
            None => match check_tier(tier, *scope, b, m) {
                Ok(()) => Status::Open,
                Err(e) => Status::Held(e),
            },
        },
        Op::TierField { scope, id, name, field, value } => {
            let Some(t) = seen_tier(b, m, *scope, id) else {
                return Status::Held(format!("tier {name} is gone"));
            };
            let now = field.of(&t);
            if now == *value {
                Status::AlreadySo
            } else if c.base.text() == Some(now.as_str()) {
                Status::Open
            } else {
                Status::Held(format!("now {}", if now.is_empty() { "default" } else { &now }))
            }
        }
        Op::RemoveTier { scope, id, .. } => {
            match layer(b, m, *scope).iter().find(|t| t.id == *id) {
                None => Status::AlreadySo,
                Some(t) if matches!(&c.base, Base::Tier { tier } if tier == t) => Status::Open,
                // A rename keeps the id, so the change follows the tier and is
                // held: never "already so" while tickets still run on it.
                Some(t) => Status::Held(format!("now {} ∙ {}", t.name, t.summary())),
            }
        }
        Op::DefaultTier { scope, id, .. } => {
            let now = default_id(b, m, *scope);
            if now == *id {
                Status::AlreadySo
            } else if now.as_deref() == c.base.text() {
                Status::Open
            } else {
                Status::Held("the default changed".into())
            }
        }
        Op::NewTag { name, group } => {
            if !(1..=10).contains(group) || crate::board::sanitize_tag(name).as_ref() != Some(name)
            {
                Status::Held("invalid tag name or group".into())
            } else if b.tag_def(*group, name).is_some() {
                Status::AlreadySo
            } else if b.group_entries(*group).len() >= crate::board::MAX_TAGS_PER_GROUP {
                Status::Held(format!("group {group} is full"))
            } else {
                Status::Open
            }
        }
        Op::UndoTag { name, group, hand } => match b.tag_def(*group, name) {
            None => Status::AlreadySo,
            Some(_) if b.tickets.iter().any(|t| t.wears(*group, name)) => {
                Status::Held(format!("a ticket wears {name}"))
            }
            Some(_)
                if b.columns.iter().any(|c| {
                    c.settings.blocked_tags.iter().any(|t| t.group == *group && t.name == *name)
                }) =>
            {
                Status::Held(format!("a column blocks entry with {name}"))
            }
            Some(tag) if tag.proposal != Some(*hand) || tag.color.is_some() => {
                Status::Held(format!("{name} was edited"))
            }
            Some(_) => Status::Open,
        },
        Op::NewColumn { name, .. } => {
            if live(p, &ColRef::Made(i), b).is_some() {
                Status::AlreadySo
            } else if b.columns.iter().any(|c| c.name.eq_ignore_ascii_case(name)) {
                Status::Held(format!("a column named {name} already exists"))
            } else {
                Status::Open
            }
        }
        Op::RenameColumn { col, to } => {
            let Some(from) = chain(p, i, col, b) else { return absent(col) };
            match (b.column(&from).is_some(), b.column(to).is_some()) {
                (true, false) => Status::Open,
                (false, true) if b.tickets.iter().any(|t| t.column == from) => Status::Unfinished,
                (false, true) => Status::AlreadySo,
                (true, true) => Status::Held(format!("both {from} and {to} exist")),
                (false, false) => absent(col),
            }
        }
        Op::PlaceColumn { col, before } => {
            let Some(name) = live(p, col, b) else { return absent(col) };
            let next = next_column(b, &name);
            // `None`: the column it goes before is yet to be made, so there
            // is nowhere to be already; where this one stood still counts.
            let want = match before {
                None => Some(None),
                Some(r) => match live(p, r, b) {
                    Some(n) => Some(Some(n)),
                    None if matches!(r, ColRef::Made(_)) => None,
                    None => return absent(r),
                },
            };
            if want.as_ref() == Some(&next) {
                Status::AlreadySo
            } else if next.as_deref() == c.base.text() {
                Status::Open
            } else {
                Status::Held("moved since".into())
            }
        }
        Op::Setting { col, key, value } => {
            let Some(name) = live(p, col, b) else { return absent(col) };
            let now = b.column(&name).map(|c| setting(&c.settings, key)).unwrap_or(Value::Null);
            if now == *value {
                Status::AlreadySo
            } else if c.base.holds(&now) {
                Status::Open
            } else {
                held_now(key, &now)
            }
        }
        Op::Target { col, key, to } => {
            let Some(name) = live(p, col, b) else { return absent(col) };
            let now = b.column(&name).map(|c| setting(&c.settings, key)).unwrap_or(Value::Null);
            let want = match to {
                None => Value::Null,
                Some(r) => match (live(p, r, b), r) {
                    (Some(n), _) => Value::String(n),
                    // A column this proposal has yet to make: by the name it will get.
                    (None, ColRef::Made(_)) => match made_name(p, r) {
                        Some(n) => Value::String(n),
                        None => return absent(r),
                    },
                    // A column the board no longer has is no target.
                    (None, ColRef::Name(n)) => return Status::Held(format!("no such column: {n}")),
                },
            };
            if now == want {
                Status::AlreadySo
            } else if c.base.holds(&now) {
                Status::Open
            } else {
                Status::Held(format!("now {}", now.as_str().unwrap_or("stays")))
            }
        }
        Op::RemoveColumn { col } => {
            let Some(name) = live(p, col, b) else {
                return match col {
                    ColRef::Name(_) => Status::AlreadySo,
                    ColRef::Made(_) => Status::Open,
                };
            };
            match b.column_tickets(&name).len() {
                0 => Status::Open,
                1 => Status::Held("move its ticket first".into()),
                n => Status::Held(format!("move its {n} tickets first")),
            }
        }
    }
}

/// What Apply would keep by default: everything the person did not skip
/// and the board does not hold.
pub fn kept(p: &Proposal, w: &World<'_>) -> Vec<bool> {
    (0..p.changes.len())
        .map(|i| !p.is_skipped(i) && !matches!(status(p, i, w), Status::Held(_)))
        .collect()
}

// ---------------------------------------------------------------- plan

/// What a plan makes of one change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Not among the kept.
    Skipped,
    /// Kept, but the change it leans on (0-based) is not being applied.
    Needs(usize),
    /// Kept and already in place: counted, nothing to write.
    AlreadySo,
    /// Kept, and its target moved since: nothing of the plan is written.
    Held(String),
    /// Kept, and the board refuses it, in the board's own sentence.
    Refused(String),
    /// Kept and applied to the candidate.
    Apply,
}

/// One revision-checked playbook write. A verbatim Undo restores a present
/// file, including its exact final newline or a zero-byte body. An ordinary
/// empty replacement removes the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocWrite {
    pub verbatim: bool,
    pub scope: CrownScope,
    pub text: String,
    pub expected: Option<u64>,
}

/// The kept changes laid on a clone of the board and the machine's tiers,
/// by the functions a person's own commands call.
#[derive(Debug, Clone)]
pub struct Plan {
    pub verdicts: Vec<Verdict>,
    pub board: Board,
    pub machine: MachineTiers,
    pub docs: Vec<DocWrite>,
    /// Tickets whose file changes with the plan: those a rename carries and
    /// those a removed tier sends back to the default.
    pub tickets: Vec<ulid::Ulid>,
}

impl Plan {
    /// Whether the kept changes may be written: none held, none refused.
    pub fn stands(&self) -> bool {
        !self.verdicts.iter().any(|v| matches!(v, Verdict::Held(_) | Verdict::Refused(_)))
    }

    /// How many kept changes count as applied, those already in place too.
    pub fn applied(&self) -> usize {
        self.verdicts.iter().filter(|v| matches!(v, Verdict::Apply | Verdict::AlreadySo)).count()
    }

    /// Mark only the entries this Apply is about to create. A replaced tag can
    /// have the same name, group, position and tint as the entry it replaced.
    pub fn mark_new_tags(&mut self, p: &Proposal, hand: ulid::Ulid) {
        for (change, verdict) in p.changes.iter().zip(&self.verdicts) {
            if let (Op::NewTag { group, name }, Verdict::Apply) = (&change.op, verdict) {
                if let Some(tag) =
                    self.board.tags.iter_mut().find(|t| t.group == *group && t.name == *name)
                {
                    tag.proposal = Some(hand);
                }
            }
        }
    }

    pub fn writes_machine(&self, w: &World<'_>) -> bool {
        self.machine != *w.machine
    }
}

fn now_name(
    p: &Proposal,
    w: &World<'_>,
    cur: &HashMap<ColRef, String>,
    board: &Board,
    r: &ColRef,
) -> Result<String, String> {
    cur.get(r)
        .cloned()
        .or_else(|| live(p, r, w.board))
        .filter(|n| board.column(n).is_some())
        .ok_or_else(|| format!("no such column: {}", shown(p, r)))
}

pub fn plan(p: &Proposal, keep: &[bool], w: &World<'_>) -> Plan {
    plan_steps(p, Some(keep), w)
}

/// Undo keeps each inverse that still stands as it reaches it.
pub fn plan_undo(u: &Undo, w: &World<'_>) -> Plan {
    plan_steps(&u.proposal, None, w)
}

// A tag removal depends on the references left by the preceding inverse changes.
// Other operations compare their base with the board before the plan.
fn step_status(p: &Proposal, i: usize, w: &World<'_>, candidate: &Board) -> Status {
    if matches!(p.changes[i].op, Op::UndoTag { .. }) {
        status(p, i, &World { board: candidate, ..*w })
    } else {
        status(p, i, w)
    }
}

fn put_setting(board: &mut Board, name: &str, key: &str, value: &Value) -> Result<(), String> {
    let was = board.column(name).map(|c| c.settings.clone()).unwrap_or_default();
    board.set_column_settings(name, with_setting(&was, key, value)?)
}

fn plan_steps(p: &Proposal, keep: Option<&[bool]>, w: &World<'_>) -> Plan {
    let mut out = Plan {
        verdicts: Vec::with_capacity(p.changes.len()),
        board: w.board.clone(),
        machine: w.machine.clone(),
        docs: Vec::new(),
        tickets: Vec::new(),
    };
    // The name each handle has on the candidate, once the plan moved it.
    let mut cur: HashMap<ColRef, String> = HashMap::new();
    for i in 0..p.changes.len() {
        if keep.is_some_and(|k| !k.get(i).copied().unwrap_or(false)) {
            out.verdicts.push(Verdict::Skipped);
            continue;
        }
        let stands =
            |k: &usize| matches!(out.verdicts.get(*k), Some(Verdict::Apply | Verdict::AlreadySo));
        if let Some(k) = parents(p, i).into_iter().find(|k| !stands(k)) {
            out.verdicts.push(Verdict::Needs(k));
            continue;
        }
        let verdict = match step_status(p, i, w, &out.board) {
            Status::Held(_) if keep.is_none() => Verdict::Skipped,
            Status::AlreadySo => Verdict::AlreadySo,
            Status::Held(why) => Verdict::Held(why),
            Status::Open | Status::Unfinished => match lay(p, i, w, &mut out, &mut cur) {
                Ok(()) => Verdict::Apply,
                Err(why) => Verdict::Refused(why),
            },
        };
        out.verdicts.push(verdict);
    }
    out.tickets.sort_unstable();
    out.tickets.dedup();
    out
}

fn lay(
    p: &Proposal,
    i: usize,
    w: &World<'_>,
    out: &mut Plan,
    cur: &mut HashMap<ColRef, String>,
) -> Result<(), String> {
    let c = &p.changes[i];
    match &c.op {
        Op::CrownDoc { scope, text } => {
            out.docs.push(DocWrite {
                verbatim: matches!(c.base, Base::RestoreDoc { .. }),
                scope: *scope,
                text: text.clone(),
                expected: w.doc(*scope).rev,
            });
        }
        Op::NewTier { scope, tier } => {
            check_tier(tier, *scope, &out.board, &out.machine)?;
            put_tier(tier.clone(), *scope, &mut out.board, &mut out.machine);
        }
        Op::TierField { scope, id, name, field, value } => {
            let mut t = seen_tier(&out.board, &out.machine, *scope, id)
                .ok_or_else(|| format!("tier {name} is gone"))?;
            field.set(&mut t, value)?;
            check_tier(&t, *scope, &out.board, &out.machine)?;
            put_tier(t, *scope, &mut out.board, &mut out.machine);
        }
        Op::RemoveTier { scope, id, .. } => {
            match scope {
                TierScope::Machine => {
                    out.machine.tiers.retain(|t| t.id != *id);
                    if out.machine.default_tier.as_deref() == Some(id.as_str()) {
                        out.machine.default_tier = None;
                    }
                }
                TierScope::Board => out.board.tiers.retain(|t| t.id != *id),
            }
            // `DeleteTier`'s rule: what no longer resolves reads as the
            // default. As there, the board's provider stays as it was, so a
            // board whose default tier is removed falls back on that
            // provider's built-in, the same whoever removed it.
            if Book::new(&out.machine, &out.board).get(id).is_none() {
                if out.board.default_tier.as_deref() == Some(id.as_str()) {
                    out.board.default_tier = None;
                }
                for t in
                    out.board.tickets.iter_mut().filter(|t| t.tier.as_deref() == Some(id.as_str()))
                {
                    t.tier = None;
                    out.tickets.push(t.id);
                }
            }
        }
        Op::DefaultTier { scope, id, name } => {
            let named = match id {
                None => None,
                Some(id) => match default_tier_of(&out.board, &out.machine, *scope, id) {
                    Some(t) => Some(t),
                    None if Book::new(&out.machine, &out.board).get(id).is_some() => {
                        return Err(boards_own(name));
                    }
                    None => return Err(format!("no tier {name} on this machine")),
                },
            };
            // `SetDefaultTier`'s two halves: the machine keeps no `claude`,
            // and a board's default carries its provider, which is what a
            // board with no default of its own falls back on.
            match scope {
                TierScope::Machine => {
                    out.machine.default_tier = id.clone().filter(|i| i != tier::CLAUDE);
                }
                TierScope::Board => {
                    out.board.default_tier = id.clone();
                    out.board.agent_provider =
                        named.map_or(AgentProvider::ClaudeCode, |t| t.provider);
                }
            }
        }
        Op::NewTag { name, group } => out.board.register_tag(*group, name)?,
        Op::UndoTag { name, group, .. } => {
            out.board.forget_tag(*group, name);
        }
        Op::NewColumn { name, after } => {
            let after = match after {
                Some(r) => Some(now_name(p, w, cur, &out.board, r)?),
                None => None,
            };
            out.board.add_column(name.clone(), after.as_deref())?;
            cur.insert(ColRef::Made(i), name.clone());
        }
        Op::RenameColumn { col, to } => {
            let from = cur
                .get(col)
                .cloned()
                .or_else(|| chain(p, i, col, w.board))
                .ok_or_else(|| format!("no such column: {}", shown(p, col)))?;
            if out.board.column(&from).is_some() {
                out.tickets.extend(out.board.rename_column(&from, to)?);
            } else if out.board.column(to).is_some() {
                // The columns file landed in an earlier Apply: bring along
                // the tickets it left on the old name.
                for t in out.board.tickets.iter_mut().filter(|t| t.column == from) {
                    t.column = to.clone();
                    out.tickets.push(t.id);
                }
            } else {
                return Err(format!("no such column: {from}"));
            }
            cur.insert(col.clone(), to.clone());
        }
        Op::PlaceColumn { col, before } => {
            // `reorder_column` takes this as done and moves nothing, so the
            // change could never come to read as applied.
            if before.as_ref() == Some(col) {
                return Err(SELF_PLACED.into());
            }
            let name = now_name(p, w, cur, &out.board, col)?;
            let before = match before {
                Some(r) => Some(now_name(p, w, cur, &out.board, r)?),
                None => None,
            };
            out.board.reorder_column(&name, before.as_deref())?;
        }
        Op::Setting { col, key, value } => {
            let name = now_name(p, w, cur, &out.board, col)?;
            put_setting(&mut out.board, &name, key, value)?;
        }
        Op::Target { col, key, to } => {
            let name = now_name(p, w, cur, &out.board, col)?;
            let to = match to {
                Some(r) => Value::String(now_name(p, w, cur, &out.board, r)?),
                None => Value::Null,
            };
            put_setting(&mut out.board, &name, key, &to)?;
        }
        Op::RemoveColumn { col } => {
            let name = now_name(p, w, cur, &out.board, col)?;
            // One column always takes new tickets (T-764); `delete_column`
            // alone does not ask.
            let rest = out.board.columns.iter().filter(|c| c.name != name);
            if out.board.columns.len() > 1 && rest.clone().all(|c| c.settings.refuses_new) {
                return Err("new tickets: the board's last column that takes them".into());
            }
            out.board.delete_column(&name)?;
            cur.remove(col);
        }
    }
    Ok(())
}

// --------------------------------------------------------------- build

/// What the crown sent: its reason, its why and its changes in the shapes
/// `get_ticket full` and `help` list.
#[derive(Debug, Clone, Copy)]
pub struct Input<'a> {
    pub reason: &'a str,
    pub why: &'a str,
    pub changes: &'a [Value],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Built {
    pub proposal: Proposal,
    /// Changes the crown named that are already in place, as [`line`] words:
    /// left out of the proposal and said in the receipt.
    pub already: Vec<String>,
}

/// Read the crown's changes into a proposal against the board as it is:
/// every item flattened to atomic changes, every name resolved to a handle,
/// every base recorded, every refusal the board would make at Apply made
/// now. `mint` gives a new tier its id. A refusal names the item, counted
/// from one as the crown wrote them.
pub fn build(
    input: Input<'_>,
    w: &World<'_>,
    mint: &mut dyn FnMut() -> String,
) -> Result<Built, String> {
    let reason = nonblank(&scrub_text(input.reason)).ok_or("a proposal needs a reason")?;
    if input.changes.is_empty() {
        return Err(NOTHING.into());
    }
    let alias = w.board.columns.iter().map(|c| (c.name.clone(), ColRef::Name(c.name.clone())));
    let mut b = Builder {
        w,
        p: Proposal {
            reason,
            why: scrub_text(input.why).trim().to_string(),
            ..Proposal::default()
        },
        alias: alias.collect(),
        minted: Vec::new(),
        already: Vec::new(),
        mint,
    };
    for (n, item) in input.changes.iter().enumerate() {
        b.item(item).map_err(|e| format!("change {}: {e}", n + 1))?;
    }
    let n = b.p.changes.len();
    if n == 0 {
        return Err(NOTHING.into());
    }
    if n > MAX_CHANGES {
        return Err(format!("{n} changes; a proposal holds at most {MAX_CHANGES}"));
    }
    let bytes = serde_json::to_vec(&b.p).map(|v| v.len()).unwrap_or(usize::MAX);
    if bytes > MAX_BODY_BYTES {
        return Err(format!("the proposal is {bytes} bytes; the limit is {MAX_BODY_BYTES}"));
    }
    Ok(Built { proposal: b.p, already: b.already })
}

struct Builder<'a, 'w> {
    w: &'a World<'w>,
    p: Proposal,
    /// Each column's name as the crown may now write it, to its handle.
    alias: HashMap<String, ColRef>,
    /// New tiers of this proposal: name, minted id and layer.
    minted: Vec<(String, String, TierScope)>,
    already: Vec<String>,
    mint: &'a mut dyn FnMut() -> String,
}

fn fields(m: &Map<String, Value>, allowed: &[&str]) -> Result<(), String> {
    match m.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(format!("{k} is not a field of this change")),
        None => Ok(()),
    }
}

fn text_of<'v>(m: &'v Map<String, Value>, key: &str) -> Result<Option<&'v str>, String> {
    match m.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("{key} is text")),
    }
}

fn flag(m: &Map<String, Value>, key: &str) -> Result<bool, String> {
    match m.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("{key} is true or false")),
    }
}

fn tier_scope(m: &Map<String, Value>) -> Result<TierScope, String> {
    match text_of(m, "scope")? {
        Some("board") => Ok(TierScope::Board),
        Some("machine") => Ok(TierScope::Machine),
        _ => Err("scope is board or machine".into()),
    }
}

fn column_name(raw: &str) -> Result<String, String> {
    sanitize_column_name(raw).filter(|n| n == raw.trim()).ok_or_else(|| {
        format!("a column name is one line of at most {COLUMN_NAME_MAX_BYTES} bytes")
    })
}

/// Two changes that would write the same thing.
fn same_slot(a: &Op, b: &Op) -> bool {
    match (a, b) {
        (Op::NewTag { .. }, Op::NewTag { .. }) => a == b,
        (Op::CrownDoc { scope: x, .. }, Op::CrownDoc { scope: y, .. }) => x == y,
        (Op::DefaultTier { scope: x, .. }, Op::DefaultTier { scope: y, .. }) => x == y,
        (
            Op::TierField { scope: s, id: i, field: f, .. },
            Op::TierField { scope: t, id: j, field: g, .. },
        ) => s == t && i == j && f == g,
        (Op::RemoveTier { scope: s, id: i, .. }, Op::RemoveTier { scope: t, id: j, .. }) => {
            s == t && i == j
        }
        (Op::RenameColumn { col: x, .. }, Op::RenameColumn { col: y, .. })
        | (Op::PlaceColumn { col: x, .. }, Op::PlaceColumn { col: y, .. })
        | (Op::RemoveColumn { col: x }, Op::RemoveColumn { col: y }) => x == y,
        (
            Op::Setting { col: x, key: k, .. } | Op::Target { col: x, key: k, .. },
            Op::Setting { col: y, key: l, .. } | Op::Target { col: y, key: l, .. },
        ) => x == y && k == l,
        _ => false,
    }
}

impl Builder<'_, '_> {
    fn col(&self, name: &str) -> Result<ColRef, String> {
        self.alias.get(name).cloned().ok_or_else(|| format!("no such column: {name}"))
    }

    /// A name the board has now is taken for the whole proposal, even one
    /// an earlier change renames or removes: a column has no id, so once
    /// the proposal landed nothing could tell the column that left the name
    /// from the one that took it. `own` is the column that may keep it.
    fn free(&self, name: &str, own: Option<&ColRef>) -> Result<(), String> {
        let own = own.and_then(|r| live(&self.p, r, self.w.board));
        let taken = |c: &&crate::board::Column| {
            c.name.eq_ignore_ascii_case(name) && Some(&c.name) != own.as_ref()
        };
        match self.w.board.columns.iter().find(taken) {
            Some(_) => Err(format!("a column named {name} already exists")),
            None => Ok(()),
        }
    }

    fn base(&self, op: &Op) -> Base {
        let (b, m) = (self.w.board, self.w.machine);
        let of_col = |col: &ColRef, key: &str| {
            live(&self.p, col, b)
                .and_then(|n| b.column(&n).map(|c| setting(&c.settings, key)))
                .map_or(Base::None, |value| Base::Value { value })
        };
        match op {
            Op::CrownDoc { scope, .. } => {
                let d = self.w.doc(*scope);
                Base::Doc { rev: d.rev, bytes: d.bytes }
            }
            Op::TierField { scope, id, field, .. } => seen_tier(b, m, *scope, id)
                .map_or(Base::None, |t| Base::Value { value: Value::String(field.of(&t)) }),
            Op::RemoveTier { scope, id, .. } => layer(b, m, *scope)
                .iter()
                .find(|t| t.id == *id)
                .map_or(Base::None, |t| Base::Tier { tier: t.clone() }),
            Op::DefaultTier { scope, .. } => {
                Base::Value { value: default_id(b, m, *scope).map_or(Value::Null, Value::String) }
            }
            Op::Setting { col, key, .. } | Op::Target { col, key, .. } => of_col(col, key),
            Op::PlaceColumn { col, .. } => {
                let Some(name) = live(&self.p, col, b) else { return Base::None };
                let next = next_column(b, &name);
                Base::Value { value: next.map_or(Value::Null, Value::String) }
            }
            Op::NewTag { .. }
            | Op::UndoTag { .. }
            | Op::NewTier { .. }
            | Op::NewColumn { .. }
            | Op::RenameColumn { .. }
            | Op::RemoveColumn { .. } => Base::None,
        }
    }

    /// Add one atomic change: refused where the board would refuse it at
    /// Apply, left out where it is already so.
    fn push(&mut self, op: Op, why: &str) -> Result<(), String> {
        if self.p.changes.iter().any(|c| same_slot(&c.op, &op)) {
            return Err("repeats an earlier change".into());
        }
        let base = self.base(&op);
        self.p.changes.push(Change { op, base, why: scrub_text(why).trim().to_string() });
        let i = self.p.changes.len() - 1;
        if status(&self.p, i, self.w) == Status::AlreadySo {
            let said = line(&self.p, i);
            // A column of that name is another column, never this one made
            // already: left in, its settings would land on the one there.
            if let Some(Change { op: Op::NewColumn { name, .. }, .. }) = self.p.changes.pop() {
                return Err(format!("a column named {name} already exists"));
            }
            self.already.push(said);
            return Ok(());
        }
        let keep = vec![true; i + 1];
        let refused = match plan(&self.p, &keep, self.w).verdicts.pop() {
            Some(Verdict::Apply | Verdict::AlreadySo) => None,
            Some(Verdict::Held(why) | Verdict::Refused(why)) => Some(why),
            Some(Verdict::Needs(k)) => Some(format!("needs change {}", k + 1)),
            Some(Verdict::Skipped) | None => Some("could not be read".into()),
        };
        if let Some(why) = refused {
            self.p.changes.pop();
            return Err(why);
        }
        match &self.p.changes[i].op {
            Op::NewColumn { name, .. } => {
                self.alias.insert(name.clone(), ColRef::Made(i));
            }
            Op::RenameColumn { col, to } => {
                let (col, to) = (col.clone(), to.clone());
                self.alias.retain(|_, r| *r != col);
                self.alias.insert(to, col);
            }
            Op::RemoveColumn { col } => {
                let col = col.clone();
                self.alias.retain(|_, r| *r != col);
            }
            _ => {}
        }
        Ok(())
    }

    fn item(&mut self, v: &Value) -> Result<(), String> {
        let m = v.as_object().ok_or("a change is an object")?;
        let why = text_of(m, "why")?.unwrap_or("").to_string();
        if m.contains_key("crown_doc") {
            fields(m, &["crown_doc", "text", "base", "why"])?;
            return self.doc(m, &why);
        }
        if m.contains_key("default_tier") {
            fields(m, &["default_tier", "scope", "why"])?;
            return self.default_tier(m, &why);
        }
        if m.contains_key("tier") {
            fields(m, &["tier", "scope", "set", "remove", "why"])?;
            return self.tier(m, &why);
        }
        if let Some(tag) = m.get("tag") {
            fields(m, &["tag", "why"])?;
            let tag = tag.as_object().ok_or("tag needs a name and group")?;
            fields(tag, &["name", "group"])?;
            let raw = text_of(tag, "name")?.unwrap_or("").trim_matches(' ');
            let name = crate::board::sanitize_tag(raw)
                .filter(|n| n == raw)
                .ok_or("a tag name is one line of at most 24 bytes")?;
            let group = tag
                .get("group")
                .and_then(Value::as_u64)
                .filter(|g| (1..=10).contains(g))
                .ok_or("tag group must be 1-10")? as u8;
            return self.push(Op::NewTag { name, group }, &why);
        }
        if m.contains_key("column") {
            fields(m, &["column", "add", "set", "rename", "before", "remove", "why"])?;
            return self.column(m, &why);
        }
        Err("names no crown_doc, tier, default_tier, column or tag".into())
    }

    fn doc(&mut self, m: &Map<String, Value>, why: &str) -> Result<(), String> {
        let scope = match text_of(m, "crown_doc")? {
            Some("board") => CrownScope::Board,
            Some("global") => CrownScope::Global,
            _ => return Err("crown_doc is board or global".into()),
        };
        let Some(Value::String(raw)) = m.get("text") else {
            return Err("text is the whole file, empty to remove it".into());
        };
        let seen = match text_of(m, "base")? {
            Some("absent") => None,
            Some(stamp) => Some(parse_rev(stamp).ok_or("base is the file's rev, or absent")?),
            None => return Err("base is the file's rev, or absent".into()),
        };
        let now = *self.w.doc(scope);
        let label = scope.rail_label();
        if seen != now.rev {
            return Err(format!("{label} changed since it was read"));
        }
        if now.bytes > crate::board::NOTE_MAX_BYTES as u64
            || now.text.len() > crate::board::NOTE_MAX_BYTES
        {
            return Err(format!("{label} exceeds 32 KiB; edit it directly on disk"));
        }
        if raw.len() > CROWN_DOC_MAX_BYTES {
            return Err(format!(
                "the text is {} bytes; the limit is {CROWN_DOC_MAX_BYTES}",
                raw.len()
            ));
        }
        let clean = sanitize_note(raw);
        let text = if clean.trim().is_empty() { String::new() } else { clean };
        self.push(Op::CrownDoc { scope, text }, why)
    }

    /// A tier by its id, else by its name.
    fn tier_named(&self, scope: TierScope, word: &str) -> Option<Tier> {
        let (b, m) = (self.w.board, self.w.machine);
        seen_tier(b, m, scope, word).or_else(|| {
            let all = Book::new(m, b).all();
            let hit =
                all.into_iter().find(|t| !t.is_builtin() && t.name.eq_ignore_ascii_case(word))?;
            seen_tier(b, m, scope, &hit.id)
        })
    }

    fn tier(&mut self, m: &Map<String, Value>, why: &str) -> Result<(), String> {
        let scope = tier_scope(m)?;
        let remove = flag(m, "remove")?;
        match m.get("tier") {
            Some(Value::Object(t)) => {
                fields(t, &["name", "provider", "model", "effort", "description"])?;
                if remove || m.contains_key("set") {
                    return Err("a new tier takes no set or remove".into());
                }
                let provider: AgentProvider =
                    serde_json::from_value(t.get("provider").cloned().unwrap_or(Value::Null))
                        .map_err(|_| "provider is claude_code, codex or agy")?;
                let tier = Tier {
                    id: (self.mint)(),
                    name: text_of(t, "name")?.unwrap_or("").trim().to_string(),
                    provider,
                    model: text_of(t, "model")?.unwrap_or("").trim().to_string(),
                    effort: effort_of(text_of(t, "effort")?.unwrap_or(""))?,
                    description: tier::sanitize_description(
                        text_of(t, "description")?.unwrap_or(""),
                    ),
                };
                self.minted.push((tier.name.clone(), tier.id.clone(), scope));
                self.push(Op::NewTier { scope, tier }, why)
            }
            Some(Value::String(word)) => {
                let seen = self
                    .tier_named(scope, word)
                    .ok_or_else(|| format!("no tier {word} on this {}", scope_word(scope)))?;
                let (id, name) = (seen.id.clone(), seen.name.clone());
                if remove {
                    if m.contains_key("set") {
                        return Err("remove takes no set".into());
                    }
                    let own = layer(self.w.board, self.w.machine, scope).iter().any(|t| t.id == id);
                    if !own {
                        return Err(format!("{name} is not this board's tier to remove"));
                    }
                    return self.push(Op::RemoveTier { scope, id, name }, why);
                }
                let set =
                    m.get("set").and_then(Value::as_object).ok_or("set is the fields to change")?;
                if set.contains_key("provider") {
                    return Err(PROVIDER_FIXED.into());
                }
                fields(set, &["name", "model", "effort", "description"])?;
                if set.is_empty() {
                    return Err("set is the fields to change".into());
                }
                for field in TierField::ALL {
                    let raw = match set.get(field.key()) {
                        None => continue,
                        Some(Value::String(s)) => s.as_str(),
                        // `null` leaves the field to the CLI; a tier is never nameless.
                        Some(Value::Null) if field != TierField::Name => "",
                        Some(Value::Null) => return Err("a tier needs a name".into()),
                        Some(_) => return Err(format!("{} is text", field.key())),
                    };
                    let value = match field {
                        TierField::Effort => effort_of(raw)?.word().to_string(),
                        TierField::Description => tier::sanitize_description(raw),
                        TierField::Name | TierField::Model => raw.trim().to_string(),
                    };
                    self.push(
                        Op::TierField { scope, id: id.clone(), name: name.clone(), field, value },
                        why,
                    )?;
                }
                Ok(())
            }
            _ => Err("tier is an id, or a new tier's fields".into()),
        }
    }

    fn default_tier(&mut self, m: &Map<String, Value>, why: &str) -> Result<(), String> {
        let scope = tier_scope(m)?;
        let (id, name) = match m.get("default_tier") {
            Some(Value::Null) => (None, "the built-in".to_string()),
            Some(Value::String(word)) => {
                let (b, m) = (self.w.board, self.w.machine);
                let book = Book::new(m, b);
                let known = book
                    .get(word)
                    .or_else(|| book.all().into_iter().find(|t| t.name.eq_ignore_ascii_case(word)));
                let minted = self.minted.iter().find(|(n, id, _)| n == word || id == word).cloned();
                let (id, name, machine) = match (known, minted) {
                    (Some(t), _) => {
                        let machine = default_tier_of(b, m, TierScope::Machine, &t.id).is_some();
                        (t.id, t.name, machine)
                    }
                    (None, Some((name, id, layer))) => (id, name, layer == TierScope::Machine),
                    (None, None) => return Err(format!("no tier {word} on this machine")),
                };
                if scope == TierScope::Machine && !machine {
                    return Err(boards_own(&name));
                }
                // The machine keeps no `claude`: it is what no choice means.
                let id = Some(id).filter(|i| !(scope == TierScope::Machine && i == tier::CLAUDE));
                (id, name)
            }
            _ => return Err("default_tier is a tier's id or name, or null".into()),
        };
        self.push(Op::DefaultTier { scope, id, name }, why)
    }

    fn column(&mut self, m: &Map<String, Value>, why: &str) -> Result<(), String> {
        let raw = text_of(m, "column")?.ok_or("column is a name")?;
        let before_len = self.p.changes.len() + self.already.len();
        let col = match m.get("add") {
            Some(add) => {
                let add = add.as_object().ok_or("add is an object")?;
                fields(add, &["after"])?;
                let name = column_name(raw)?;
                self.free(&name, None)?;
                let after = match text_of(add, "after")? {
                    Some(n) => Some(self.col(n)?),
                    None => None,
                };
                self.push(Op::NewColumn { name: name.clone(), after }, why)?;
                self.col(&name)?
            }
            None => self.col(raw)?,
        };
        if let Some(to) = text_of(m, "rename")? {
            let to = column_name(to)?;
            self.free(&to, Some(&col))?;
            self.push(Op::RenameColumn { col: col.clone(), to }, why)?;
        }
        if m.contains_key("before") {
            let before = match text_of(m, "before")? {
                Some(n) => Some(self.col(n)?),
                None => None,
            };
            if before.as_ref() == Some(&col) {
                return Err(SELF_PLACED.into());
            }
            self.push(Op::PlaceColumn { col: col.clone(), before }, why)?;
        }
        if let Some(set) = m.get("set") {
            let set = set.as_object().ok_or("set is the settings to change")?;
            if let Some(k) = set.keys().find(|k| spec(k).is_none()) {
                return Err(format!("no column setting {k}"));
            }
            // `set_column_settings` refuses "deployed to" with no environment
            // at every step, so the environment goes in before the rule that
            // needs it and comes out after it.
            let mut order: Vec<&SettingSpec> =
                SETTINGS.iter().filter(|s| set.contains_key(s.key)).collect();
            let at = |order: &[&SettingSpec], key: &str| order.iter().position(|s| s.key == key);
            if set.get("arrives_env").is_some_and(|v| !v.is_null()) {
                if let (Some(on), Some(env)) = (at(&order, "arrives_on"), at(&order, "arrives_env"))
                {
                    order.swap(on, env);
                }
            }
            for s in order {
                let Some(v) = set.get(s.key) else { continue };
                if MOVES.contains(&s.key) {
                    let to = match v {
                        Value::Null => None,
                        Value::String(n) => Some(self.col(n)?),
                        _ => return Err(format!("{} is a column's name, or null", s.key)),
                    };
                    self.push(Op::Target { col: col.clone(), key: s.key.into(), to }, why)?;
                } else {
                    let value = normal(s.key, v)?;
                    // A new column starts at every default already.
                    if value.is_null() && matches!(col, ColRef::Made(_)) {
                        continue;
                    }
                    self.push(Op::Setting { col: col.clone(), key: s.key.into(), value }, why)?;
                }
            }
        }
        if flag(m, "remove")? {
            self.push(Op::RemoveColumn { col }, why)?;
        }
        if self.p.changes.len() + self.already.len() == before_len {
            return Err("changes nothing: add, set, rename, before or remove".into());
        }
        Ok(())
    }
}

/// A renewal takes the place of `old`: the person's skips carry over to
/// every change the crown left as it was. Returns the changes that are new
/// in this revision, for the screen to mark.
pub fn renew(old: &Proposal, new: &mut Proposal) -> Vec<usize> {
    let (before, keys) = (old.keys(), new.keys());
    new.skipped = old.skipped.iter().filter(|k| keys.contains(k)).cloned().collect();
    keys.iter().enumerate().filter(|(_, k)| !before.contains(k)).map(|(i, _)| i).collect()
}

// -------------------------------------------------------------- impact

/// A word that flags a change with weight, computed from the delta alone:
/// the crown cannot caption its own change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Impact {
    CrownRules,
    ActsByItself,
    GateOff,
    Removes,
    EveryBoard,
    NewDefault,
    Shared,
}

impl Impact {
    pub fn word(self) -> &'static str {
        match self {
            Self::CrownRules => "crown rules",
            Self::ActsByItself => "acts by itself",
            Self::GateOff => "gate off",
            Self::Removes => "removes",
            Self::EveryBoard => "every board",
            Self::NewDefault => "new default",
            Self::Shared => "shared",
        }
    }
}

fn claude_rank(m: ClaudeMode) -> u8 {
    match m {
        ClaudeMode::Plan => 0,
        ClaudeMode::Manual => 1,
        ClaudeMode::Inherit => 2,
        ClaudeMode::Auto => 3,
    }
}

fn agy_rank(m: AgyMode) -> u8 {
    match m {
        AgyMode::Plan => 0,
        AgyMode::Default => 1,
        AgyMode::AcceptEdits => 2,
        AgyMode::Inherit => 3,
        AgyMode::Auto => 4,
    }
}

fn sandbox_rank(s: CodexSandbox) -> u8 {
    match s {
        CodexSandbox::ReadOnly => 0,
        CodexSandbox::WorkspaceWrite => 1,
        CodexSandbox::Inherit => 2,
    }
}

fn approval_rank(a: CodexApproval) -> u8 {
    match a {
        CodexApproval::OnRequest => 0,
        CodexApproval::Inherit => 1,
        CodexApproval::Never => 2,
    }
}

fn train_rank(t: TrainReach) -> u8 {
    match t {
        TrainReach::Off => 0,
        TrainReach::Rebase => 1,
        TrainReach::Merge => 2,
    }
}

/// What one setting's move from `was` to `now` means, each read on a
/// column of defaults holding that one value.
fn setting_impact(key: &str, was: &ColumnSettings, now: &ColumnSettings) -> Option<Impact> {
    let offered = |s: &ColumnSettings| s.offers.is_some_and(|o| o.sleep() || o.archive());
    let acts = match key {
        "arrives_on" => now.arrives_on != Arrival::Nothing && now.arrives_on != was.arrives_on,
        "arrives_env" => now.arrives_env.is_some() && now.arrives_env != was.arrives_env,
        "train" => train_rank(now.train) > train_rank(was.train),
        "free_worktree" => now.free_worktree && !was.free_worktree,
        "reclaim" => now.reclaim && !was.reclaim,
        "offers" => offered(now) && now.offers != was.offers,
        "sleep_after_minutes" => {
            now.sleep_after_minutes > 0 && now.sleep_after_minutes != was.sleep_after_minutes
        }
        "claude_mode" => claude_rank(now.claude_mode) > claude_rank(was.claude_mode),
        "agy_mode" => agy_rank(now.agy_mode) > agy_rank(was.agy_mode),
        "codex_sandbox" => sandbox_rank(now.codex_sandbox) > sandbox_rank(was.codex_sandbox),
        "codex_approval" => approval_rank(now.codex_approval) > approval_rank(was.codex_approval),
        "agent_tools" => now.agent_tools > was.agent_tools,
        _ => false,
    };
    let gate = match key {
        "requires_merge" => was.requires_merge && !now.requires_merge,
        "requires_pipeline" => was.requires_pipeline && !now.requires_pipeline,
        "blocked_tags" => was.blocked_tags.iter().any(|t| !now.blocked_tags.contains(t)),
        "requires_ticked" => was.requires_ticked && !now.requires_ticked,
        _ => false,
    };
    if acts {
        Some(Impact::ActsByItself)
    } else if gate {
        Some(Impact::GateOff)
    } else {
        None
    }
}

/// The impact words of change `i`. `shared` is whether this board's columns
/// reach other people (the daemon knows; core does not).
pub fn impact(p: &Proposal, i: usize, w: &World<'_>, shared: bool) -> Vec<Impact> {
    let Some(c) = p.changes.get(i) else { return Vec::new() };
    let mut out = Vec::new();
    let every = |scope: &TierScope| (*scope == TierScope::Machine).then_some(Impact::EveryBoard);
    match &c.op {
        Op::CrownDoc { scope, text } => {
            // Every change to the crown's own instructions carries weight.
            out.push(Impact::CrownRules);
            if *scope == CrownScope::Global {
                out.push(Impact::EveryBoard);
            }
            let before = w.doc(*scope).text;
            let (_, gone) = diff_counts(before, text);
            if text.trim().is_empty() || gone * 2 > before.lines().count() {
                out.push(Impact::Removes);
            }
        }
        Op::NewTier { scope, .. } | Op::TierField { scope, .. } => out.extend(every(scope)),
        Op::RemoveTier { scope, .. } => {
            out.push(Impact::Removes);
            out.extend(every(scope));
        }
        Op::DefaultTier { scope, .. } => {
            out.push(Impact::NewDefault);
            out.extend(every(scope));
        }
        Op::NewTag { name, group } if shared && *group <= crate::team::MAX_SHARED_TAG_GROUP => {
            // An owner's board may hold more tags than its shared record carries.
            // Count only earlier additions that still need a slot and are kept.
            let tags = &w.board.tags;
            let slot = tags
                .iter()
                .position(|t| t.group == *group && t.name == *name)
                .unwrap_or_else(|| {
                    tags.len()
                        + (0..i)
                            .filter(|&k| {
                                matches!(p.changes[k].op, Op::NewTag { .. })
                                    && !p.is_skipped(k)
                                    && status(p, k, w) == Status::Open
                            })
                            .count()
                });
            if slot < crate::team::MAX_BOARD_TAGS {
                out.push(Impact::Shared);
            }
        }
        Op::NewTag { .. } | Op::UndoTag { .. } => {}
        Op::RemoveColumn { .. } => out.push(Impact::Removes),
        Op::Setting { key, value, .. } => {
            let base = c.base.value().unwrap_or(&Value::Null);
            let d = ColumnSettings::default();
            if let (Ok(was), Ok(now)) = (with_setting(&d, key, base), with_setting(&d, key, value))
            {
                out.extend(setting_impact(key, &was, &now));
            }
        }
        Op::Target { to, .. } => {
            // A rule gains a target, or a different one.
            if to.as_ref().is_some_and(|r| made_name(p, r).as_deref() != c.base.text()) {
                out.push(Impact::ActsByItself);
            }
        }
        Op::NewColumn { .. } | Op::RenameColumn { .. } | Op::PlaceColumn { .. } => {}
    }
    let column = matches!(
        c.op,
        Op::NewColumn { .. }
            | Op::RenameColumn { .. }
            | Op::PlaceColumn { .. }
            | Op::Setting { .. }
            | Op::Target { .. }
            | Op::RemoveColumn { .. }
    );
    if shared && column {
        out.push(Impact::Shared);
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Whether Apply asks twice: any kept change carries a word.
pub fn arms(p: &Proposal, keep: &[bool], w: &World<'_>, shared: bool) -> bool {
    (0..p.changes.len())
        .any(|i| keep.get(i).copied().unwrap_or(false) && !impact(p, i, w, shared).is_empty())
}

// ---------------------------------------------------------------- rows

/// What a screen groups changes by: consecutive changes on one target are
/// one group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Doc(CrownScope),
    Tier(TierScope, String),
    DefaultTier(TierScope),
    Column(ColRef),
    Tag(u8, String),
}

/// One group: consecutive changes on one target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub changes: Vec<usize>,
    pub target: Option<Target>,
}

impl Group {
    /// A `CROWN.md` group: its one change is a diff to be read.
    pub fn doc(&self) -> bool {
        matches!(self.target, Some(Target::Doc(_)))
    }
}

/// The groups of `p`, in its order.
pub fn groups(p: &Proposal) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for i in 0..p.changes.len() {
        let t = target(p, i);
        match out.last_mut() {
            Some(g) if g.target == t && t.is_some() => g.changes.push(i),
            _ => out.push(Group { changes: vec![i], target: t }),
        }
    }
    out
}

/// What a change's or group's tick says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    Kept,
    Skipped,
    /// Some of the group kept.
    Partly,
    /// Its target moved since: never applied.
    Held,
    /// It leans on a change that is not applied.
    Needs,
}

impl Tick {
    pub fn mark(self) -> &'static str {
        match self {
            Tick::Kept => "[x]",
            Tick::Skipped => "[ ]",
            Tick::Partly => "[~]",
            Tick::Held => "[–]",
            Tick::Needs => "[·]",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Tick::Kept => "kept",
            Tick::Skipped => "skipped",
            Tick::Partly => "partly",
            Tick::Held => "held",
            Tick::Needs => "needs",
        }
    }
}

/// Which changes Apply would keep: not skipped, and either awaiting their file
/// or not held by the board as it stands now.
pub fn keep_flags(p: &Proposal, w: &World<'_>, pending: &[bool]) -> Vec<bool> {
    (0..p.changes.len())
        .map(|i| {
            !p.is_skipped(i)
                && (pending.get(i).copied().unwrap_or(false)
                    || !matches!(status(p, i, w), Status::Held(_)))
        })
        .collect()
}

pub fn verdict_lands(plan: &Plan, i: usize) -> bool {
    matches!(plan.verdicts.get(i), Some(Verdict::Apply | Verdict::AlreadySo))
}

pub fn change_tick(p: &Proposal, plan: &Plan, i: usize, st: &Status, waits: bool) -> Tick {
    if matches!(st, Status::Held(_)) {
        return Tick::Held;
    }
    if waits {
        return if p.is_skipped(i) { Tick::Skipped } else { Tick::Kept };
    }
    match plan.verdicts.get(i) {
        Some(Verdict::Needs(_)) => Tick::Needs,
        Some(Verdict::Held(_)) => Tick::Held,
        _ if p.is_skipped(i) => Tick::Skipped,
        _ => Tick::Kept,
    }
}

pub fn group_tick(ticks: &[Tick]) -> Tick {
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

/// Whether a toggle reaches change `i`: never one the board holds, nor one
/// leaning on a change that is not applied.
pub fn change_tickable(p: &Proposal, plan: &Plan, i: usize, st: &Status, waits: bool) -> bool {
    if waits {
        return true;
    }
    !matches!(st, Status::Held(_))
        && !matches!(plan.verdicts.get(i), Some(Verdict::Needs(_) | Verdict::Held(_)))
        && parents(p, i).iter().all(|k| verdict_lands(plan, *k))
}

/// Counts for the Apply summary: `(applied, skipped, held, refused)`.
pub fn counts(p: &Proposal, plan: &Plan, pending: &[bool]) -> (usize, usize, usize, usize) {
    let mut c = (0, 0, 0, 0);
    for (i, v) in plan.verdicts.iter().enumerate() {
        let waits = pending.get(i).copied().unwrap_or(false);
        match v {
            Verdict::Held(_) if waits => c.0 += 1,
            Verdict::Apply | Verdict::AlreadySo => c.0 += 1,
            Verdict::Skipped if !p.is_skipped(i) => c.2 += 1,
            Verdict::Skipped | Verdict::Needs(_) => c.1 += 1,
            Verdict::Held(_) => c.2 += 1,
            Verdict::Refused(_) => c.3 += 1,
        }
    }
    c
}

/// What a toggle does on `reach`: `"skip"`, `"keep"`, or `""`.
pub fn toggle_word(
    p: &Proposal,
    plan: &Plan,
    w: &World<'_>,
    pending: &[bool],
    reach: &[usize],
) -> &'static str {
    let tickable: Vec<usize> = reach
        .iter()
        .copied()
        .filter(|&i| {
            let waits = pending.get(i).copied().unwrap_or(false);
            let st = if waits { Status::Open } else { status(p, i, w) };
            change_tickable(p, plan, i, &st, waits)
        })
        .collect();
    if tickable.is_empty() {
        ""
    } else if tickable.iter().any(|&i| !p.is_skipped(i)) {
        "skip"
    } else {
        "keep"
    }
}

/// Run the parent-aware toggle over `reach` (one change or one group),
/// returning the updated `skipped` keys when `reach` is toggleable (and
/// matches `want_skip` when specified).
pub fn toggle_skips(
    p: &Proposal,
    plan: &Plan,
    w: &World<'_>,
    pending: &[bool],
    reach: &[usize],
    want_skip: Option<bool>,
) -> Option<Vec<String>> {
    let word = toggle_word(p, plan, w, pending, reach);
    if word.is_empty() {
        return None;
    }
    if let Some(skip) = want_skip {
        if (word == "skip") != skip {
            return None;
        }
    }
    let mut next = p.clone();
    if word == "skip" {
        for &i in reach {
            let waits = pending.get(i).copied().unwrap_or(false);
            let st = if waits { Status::Open } else { status(p, i, w) };
            if change_tickable(p, plan, i, &st, waits) {
                next.set_skipped(i, true);
            }
        }
    } else {
        let mut kept_now = std::collections::BTreeSet::new();
        for &i in reach {
            let waits = pending.get(i).copied().unwrap_or(false);
            let st = if waits { Status::Open } else { status(p, i, w) };
            let free = waits || !matches!(st, Status::Held(_));
            let parents_ok = parents(p, i)
                .into_iter()
                .all(|k| verdict_lands(plan, k) || kept_now.contains(&k));
            if free && parents_ok {
                next.set_skipped(i, false);
                kept_now.insert(i);
            }
        }
    }
    Some(next.skipped)
}

/// What an impact word means for change `i`, one line.
pub fn impact_words(p: &Proposal, i: usize, word: Impact, w: &World<'_>) -> String {
    let Some(c) = p.changes.get(i) else { return String::new() };
    let r = row(p, i, w);
    let col = |cr: &ColRef| shown(p, cr);
    match (&c.op, word) {
        (Op::CrownDoc { scope, .. }, Impact::CrownRules) => match scope {
            CrownScope::Board => "this board's crown reads the new CROWN.md next turn".into(),
            CrownScope::Global => "every crown on this machine reads it from its next turn".into(),
        },
        (Op::CrownDoc { scope, text }, Impact::Removes) => {
            let file = match scope {
                CrownScope::Board => "this board's CROWN.md",
                CrownScope::Global => "the global CROWN.md",
            };
            if text.trim().is_empty() {
                format!("{file} is removed")
            } else {
                format!("{file} loses most of its lines")
            }
        }
        (Op::Target { col: c, key, to }, Impact::ActsByItself) => {
            let when = match key.as_str() {
                "on_working" => "its agent starts working",
                "on_done" => "a turn ends or a plan opens",
                _ => "its branch merges",
            };
            let to = to.as_ref().map_or("stays".to_string(), col);
            format!("{} moves a ticket to {to} when {when}", col(c))
        }
        (Op::Setting { col: c, .. }, Impact::GateOff) => {
            format!("{} {} turns off", col(c), r.label)
        }
        (Op::Setting { col: c, .. }, _) => {
            format!("{} {} {} → {}", col(c), r.label, r.before, r.after)
        }
        (Op::RemoveColumn { col: c }, _) => format!("column {} is removed", col(c)),
        (Op::RemoveTier { name, .. }, Impact::Removes) => format!("tier {name} is removed"),
        (Op::DefaultTier { .. }, Impact::NewDefault) => {
            format!("new tickets start on {}", r.after)
        }
        (Op::NewTier { tier, .. }, Impact::EveryBoard) => {
            format!("tier {} is offered on every board", tier.name)
        }
        (Op::TierField { name, .. }, Impact::EveryBoard)
        | (Op::RemoveTier { name, .. }, Impact::EveryBoard) => {
            format!("tier {name} is this machine's, on every board")
        }
        (_, Impact::EveryBoard) => "the machine's default, on every board".into(),
        (_, Impact::Shared) => "the people this board is shared with see it".into(),
        _ => format!("{} {} → {}", r.label, r.before, r.after),
    }
}

/// Deduplicated `(word, explanation)` pairs among changes where `lands[i]` holds.
pub fn plan_impacts(
    p: &Proposal,
    lands: &[bool],
    w: &World<'_>,
    shared: bool,
) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    for i in 0..p.changes.len() {
        if !lands.get(i).copied().unwrap_or(false) {
            continue;
        }
        for word in impact(p, i, w, shared) {
            // The global file's `every board` is said by `crown rules`.
            if word == Impact::EveryBoard && matches!(p.changes[i].op, Op::CrownDoc { .. }) {
                continue;
            }
            let line = (word.word(), impact_words(p, i, word, w));
            if !out.contains(&line) {
                out.push(line);
            }
        }
    }
    out
}

/// What change `i` does, in the board's words (`does` row).
pub fn change_does(
    p: &Proposal,
    plan: &Plan,
    i: usize,
    board: &Board,
    base_ctx: &crate::keymap::Ctx,
) -> String {
    let Some(c) = p.changes.get(i) else { return String::new() };
    match &c.op {
        Op::Setting { col, key, value } => {
            let name = shown(p, col);
            let b = if verdict_lands(plan, i) { &plan.board } else { board };
            let sorted = b.sorted_columns();
            let at = sorted.iter().position(|k| k.name == name);
            let left = at
                .and_then(|a| a.checked_sub(1))
                .map(|a| sorted[a].name.clone())
                .unwrap_or_default();
            let now = at.map(|a| sorted[a].settings.clone()).unwrap_or_default();
            let cs = with_setting(&now, key, value).unwrap_or(now);
            let ctx = crate::keymap::column_ctx(base_ctx, &name, &left, &cs);
            crate::keymap::column_setting_detail(key, &ctx)
        }
        Op::Target { col, key, to } => {
            let name = shown(p, col);
            let b = if verdict_lands(plan, i) { &plan.board } else { board };
            let sorted = b.sorted_columns();
            let at = sorted.iter().position(|k| k.name == name);
            let left = at
                .and_then(|a| a.checked_sub(1))
                .map(|a| sorted[a].name.clone())
                .unwrap_or_default();
            let now = at.map(|a| sorted[a].settings.clone()).unwrap_or_default();
            let val = to.as_ref().map_or(Value::Null, |r| Value::String(shown(p, r)));
            let cs = with_setting(&now, key, &val).unwrap_or(now);
            let ctx = crate::keymap::column_ctx(base_ctx, &name, &left, &cs);
            crate::keymap::column_setting_detail(key, &ctx)
        }
        Op::NewTag { .. } => "offered where a ticket picks its tags".into(),
        Op::UndoTag { .. } => "the unused tag leaves the board".into(),
        Op::NewColumn { .. } => "a new column, empty until a ticket moves in".into(),
        Op::RenameColumn { col, .. } => {
            let from = match col {
                ColRef::Name(n) => n.clone(),
                ColRef::Made(_) => shown(p, col),
            };
            format!("its tickets, and every rule that names {from}, follow the new name")
        }
        Op::PlaceColumn { .. } => "where it stands on the board".into(),
        Op::RemoveColumn { .. } => "an empty column leaves the board".into(),
        Op::NewTier { scope, .. } => match scope {
            TierScope::Board => "this board alone ∙ offered where a ticket picks its tier".into(),
            TierScope::Machine => {
                "every board on this machine ∙ offered where a ticket picks its tier".into()
            }
        },
        Op::TierField { name, .. } => {
            format!("the next launch on {name} uses it ∙ a running agent keeps its own")
        }
        Op::RemoveTier { id, name, .. } => {
            let users = tier_users(board, id);
            match users.len() {
                0 => format!("no ticket picked {name}"),
                1 => format!("{} picked {name} and goes back to the default", users[0]),
                _ => {
                    let (last, rest) = users.split_last().expect("two or more");
                    format!("{} and {last} picked {name} and go back to the default", rest.join(", "))
                }
            }
        }
        Op::DefaultTier { .. } => "what a ticket starts on unless it picks its own".into(),
        Op::CrownDoc { scope, .. } => match scope {
            CrownScope::Board => "this board's crown reads it, from its next turn".into(),
            CrownScope::Global => {
                "every crown on this machine reads it, on every board, from its next turn".into()
            }
        },
    }
}

pub fn target(p: &Proposal, i: usize) -> Option<Target> {
    Some(match &p.changes.get(i)?.op {
        Op::CrownDoc { scope, .. } => Target::Doc(*scope),
        Op::NewTier { scope, tier } => Target::Tier(*scope, tier.id.clone()),
        Op::TierField { scope, id, .. } | Op::RemoveTier { scope, id, .. } => {
            Target::Tier(*scope, id.clone())
        }
        Op::DefaultTier { scope, .. } => Target::DefaultTier(*scope),
        Op::NewTag { group, name } | Op::UndoTag { group, name, .. } => {
            Target::Tag(*group, name.clone())
        }
        Op::NewColumn { .. } => Target::Column(ColRef::Made(i)),
        op => Target::Column(col_of(op)?.clone()),
    })
}

/// One change as a screen draws it: the dialog's section and label, what is
/// there now and what there would be.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row {
    pub section: &'static str,
    pub label: String,
    pub before: String,
    pub after: String,
}

fn or_default(s: &str) -> String {
    if s.is_empty() {
        "default".into()
    } else {
        s.to_string()
    }
}

/// The row of change `i`, its "before" read from the board as it is now.
pub fn row(p: &Proposal, i: usize, w: &World<'_>) -> Row {
    let Some(c) = p.changes.get(i) else { return Row::default() };
    let (b, m) = (w.board, w.machine);
    let tier_name = |id: &Option<String>| match id {
        None => "built in".to_string(),
        Some(id) => Book::new(m, b)
            .get(id)
            .map(|t| t.name)
            .or_else(|| {
                p.changes.iter().find_map(|c| match &c.op {
                    Op::NewTier { tier, .. } if tier.id == *id => Some(tier.name.clone()),
                    _ => None,
                })
            })
            .unwrap_or_else(|| id.clone()),
    };
    // A column setting's row: what the column holds now, else the base.
    let setting_row = |col: &ColRef, key: &String, after: String| {
        let s = spec(key);
        let now =
            live(p, col, b).and_then(|n| b.column(&n).map(|c| setting_word(key, &c.settings)));
        Row {
            section: s.map_or("", |s| s.section),
            label: s.map_or(key.clone(), |s| s.label.to_string()),
            before: now.unwrap_or_else(|| word_of(key, c.base.value().unwrap_or(&Value::Null))),
            after,
        }
    };
    match &c.op {
        Op::CrownDoc { scope, text } => {
            let d = w.doc(*scope);
            let size = |n: usize| format!("{n} B");
            Row {
                label: match scope {
                    CrownScope::Board => "Board CROWN.md".into(),
                    CrownScope::Global => "Global CROWN.md".into(),
                },
                before: d.rev.map_or("none".into(), |_| size(d.bytes as usize)),
                after: if text.is_empty() {
                    "removed".into()
                } else {
                    size(crate::crowndoc::with_final_newline(text).len())
                },
                ..Row::default()
            }
        }
        Op::NewTier { tier, .. } => {
            Row { label: tier.name.clone(), after: tier.summary(), ..Row::default() }
        }
        Op::TierField { scope, id, field, value, .. } => Row {
            label: field.label().into(),
            before: or_default(
                &seen_tier(b, m, *scope, id).map(|t| field.of(&t)).unwrap_or_default(),
            ),
            after: or_default(value),
            ..Row::default()
        },
        Op::RemoveTier { scope, id, name } => {
            let now = layer(b, m, *scope).iter().find(|t| t.id == *id);
            Row {
                label: now.map_or(name.clone(), |t| t.name.clone()),
                before: now.map(Tier::summary).unwrap_or_default(),
                after: "gone".into(),
                ..Row::default()
            }
        }
        Op::DefaultTier { scope, id, .. } => Row {
            label: "Default tier".into(),
            before: tier_name(&default_id(b, m, *scope)),
            after: tier_name(id),
            ..Row::default()
        },
        Op::NewTag { name, group } | Op::UndoTag { name, group, .. } => Row {
            label: format!("Group {group}"),
            before: b.tag_def(*group, name).map_or_else(|| "absent".into(), |t| t.name.clone()),
            after: if matches!(c.op, Op::NewTag { .. }) { name.clone() } else { "absent".into() },
            ..Row::default()
        },
        Op::NewColumn { name, after } => Row {
            label: name.clone(),
            after: match after {
                Some(r) => format!("new, after {}", shown(p, r)),
                None => "new, last".into(),
            },
            ..Row::default()
        },
        Op::RenameColumn { col, to } => Row {
            label: "Name".into(),
            before: chain(p, i, col, b).unwrap_or_default(),
            after: to.clone(),
            ..Row::default()
        },
        Op::PlaceColumn { before, .. } => Row {
            label: "Place".into(),
            before: c.base.text().map_or_else(|| "last".into(), |s| format!("before {s}")),
            after: match before {
                Some(r) => format!("before {}", shown(p, r)),
                None => "last".into(),
            },
            ..Row::default()
        },
        Op::Setting { col, key, value } => setting_row(col, key, word_of(key, value)),
        Op::Target { col, key, to } => {
            setting_row(col, key, to.as_ref().map_or("stays".into(), |r| shown(p, r)))
        }
        Op::RemoveColumn { col } => {
            Row { label: shown(p, col), after: "gone".into(), ..Row::default() }
        }
    }
}

/// The board's columns in order, `mark` drawn `‹so›`: where a new or moved
/// column lands.
pub fn order_strip(b: &Board, mark: &str) -> String {
    b.sorted_columns()
        .iter()
        .map(|c| if c.name == mark { format!("‹{}›", c.name) } else { c.name.clone() })
        .collect::<Vec<_>>()
        .join("  ")
}

// ---------------------------------------------------------------- diff

/// What a diff row is. The mark is a column of its own, never part of the
/// text, so a line that begins with `-` (every bullet of a playbook) or `+`
/// cannot pass for a removal or an addition; and a line too long for the
/// room continues under [`Mark::More`], never under `Add` or `Remove`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Hunk,
    Context,
    Add,
    Remove,
    More,
}

impl Mark {
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Hunk => "@@",
            Self::Context => " ",
            Self::Add => "+",
            Self::Remove => "-",
            Self::More => "↳",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRow {
    pub mark: Mark,
    /// The line's number in the file it is from: the new file's for context
    /// and additions, the old one's for removals. `None` on a hunk head and
    /// a continuation.
    pub line: Option<usize>,
    pub text: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Same,
    Old,
    New,
}

fn sides(old: &[&str], new: &[&str]) -> Vec<(Side, usize, usize)> {
    let mut out = Vec::new();
    for op in similar::capture_diff_slices(similar::Algorithm::Myers, old, new) {
        match op {
            similar::DiffOp::Equal { old_index, new_index, len } => {
                out.extend((0..len).map(|k| (Side::Same, old_index + k, new_index + k)));
            }
            similar::DiffOp::Delete { old_index, old_len, new_index } => {
                out.extend((0..old_len).map(|k| (Side::Old, old_index + k, new_index)));
            }
            similar::DiffOp::Insert { old_index, new_index, new_len } => {
                out.extend((0..new_len).map(|k| (Side::New, old_index, new_index + k)));
            }
            similar::DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                out.extend((0..old_len).map(|k| (Side::Old, old_index + k, new_index)));
                out.extend((0..new_len).map(|k| (Side::New, old_index + old_len, new_index + k)));
            }
        }
    }
    out
}

/// Lines added and lines removed between two bodies.
pub fn diff_counts(before: &str, after: &str) -> (usize, usize) {
    let (old, new): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    let all = sides(&old, &new);
    (
        all.iter().filter(|(s, _, _)| *s == Side::New).count(),
        all.iter().filter(|(s, _, _)| *s == Side::Old).count(),
    )
}

/// The heading a hunk sits under: the nearest line at or above `at` that is
/// a markdown heading or a bullet led by bold words.
fn heading(lines: &[&str], at: usize) -> Option<String> {
    lines.iter().take(at + 1).rev().find_map(|l| {
        let t = l.trim_start();
        if t.starts_with('#') {
            return nonblank(t.trim_start_matches('#'));
        }
        let bullet = t.strip_prefix("- ").or_else(|| t.strip_prefix("* "))?;
        let bold = bullet.strip_prefix("**")?;
        nonblank(bold.split("**").next()?.trim_end_matches(':'))
    })
}

/// `text` cut into rows of at most `width` characters, at a space where
/// one is in reach.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let mut out = Vec::new();
    let mut rest: Vec<char> = text.chars().collect();
    while rest.len() > width {
        // A space right after the room's last cell is a place to cut too.
        let cut =
            rest[..=width].iter().rposition(|c| *c == ' ').filter(|i| *i > 0).unwrap_or(width);
        // The spaces a row is cut at are the break, on neither side of it.
        let end = rest[..cut].iter().rposition(|c| *c != ' ').map_or(0, |i| i + 1);
        out.push(rest[..end].iter().collect());
        rest = rest[cut..].iter().skip_while(|c| **c == ' ').copied().collect();
    }
    // What is left after a cut may be only the spaces the line ended on.
    if !rest.is_empty() || out.is_empty() {
        out.push(rest.into_iter().collect());
    }
    out
}

/// A unified diff of two bodies as rows: each hunk under its heading with
/// `context` lines around it, each text at most `width` characters wide.
pub fn diff_rows(before: &str, after: &str, width: usize, context: usize) -> Vec<DiffRow> {
    let (old, new): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    let all = sides(&old, &new);
    let near = |i: usize| {
        let from = i.saturating_sub(context);
        let to = (i + context + 1).min(all.len());
        all[from..to].iter().any(|(s, _, _)| *s != Side::Same)
    };
    let mut out = Vec::new();
    let mut open = false;
    for (i, (side, o, n)) in all.iter().enumerate() {
        if !near(i) {
            open = false;
            continue;
        }
        if !open {
            open = true;
            let first =
                all[i..].iter().find(|(s, _, _)| *s != Side::Same).map_or(*n, |(_, _, n)| *n);
            let under = if new.is_empty() {
                heading(&old, *o)
            } else {
                heading(&new, first.min(new.len() - 1))
            };
            let text = under.unwrap_or_else(|| format!("line {}", n + 1));
            out.push(DiffRow { mark: Mark::Hunk, line: None, text });
        }
        let (mark, line, text) = match side {
            Side::Same => (Mark::Context, n + 1, new[*n]),
            Side::New => (Mark::Add, n + 1, new[*n]),
            Side::Old => (Mark::Remove, o + 1, old[*o]),
        };
        let mut rows = wrap(text, width).into_iter();
        out.push(DiffRow { mark, line: Some(line), text: rows.next().unwrap_or_default() });
        out.extend(rows.map(|text| DiffRow { mark: Mark::More, line: None, text }));
    }
    out
}

/// The diff of a `CROWN.md` change against the file as it is now.
pub fn doc_diff(
    p: &Proposal,
    i: usize,
    w: &World<'_>,
    width: usize,
    context: usize,
) -> Vec<DiffRow> {
    match p.changes.get(i).map(|c| &c.op) {
        Some(Op::CrownDoc { scope, text }) => diff_rows(w.doc(*scope).text, text, width, context),
        _ => Vec::new(),
    }
}

// --------------------------------------------------------- what is said

fn plain(v: &Value) -> String {
    match v {
        Value::Null => "default".into(),
        Value::Bool(true) => "on".into(),
        Value::Bool(false) => "off".into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// One change in the crown's own terms: the keys it wrote, no screen words.
pub fn line(p: &Proposal, i: usize) -> String {
    let Some(c) = p.changes.get(i) else { return String::new() };
    match &c.op {
        Op::CrownDoc { scope, text } => {
            let gone = if text.is_empty() && !matches!(c.base, Base::RestoreDoc { .. }) {
                " removed"
            } else {
                ""
            };
            format!("{} crown instructions{gone}", scope.word())
        }
        Op::NewTier { scope, tier } => format!("tier {} ({})", tier.name, scope_word(*scope)),
        Op::TierField { scope, name, field, value, .. } => {
            format!("tier {name} ({}) {} {}", scope_word(*scope), field.key(), or_default(value))
        }
        Op::RemoveTier { scope, name, .. } => {
            format!("tier {name} ({}) removed", scope_word(*scope))
        }
        Op::DefaultTier { scope, name, .. } => {
            format!("default tier ({}) {name}", scope_word(*scope))
        }
        Op::NewTag { name, group } => format!("tag {name} in group {group}"),
        Op::UndoTag { name, group, .. } => format!("tag {name} in group {group} removed"),
        Op::NewColumn { name, after } => match after {
            Some(r) => format!("column {name} after {}", shown(p, r)),
            None => format!("column {name} last"),
        },
        Op::RenameColumn { col, to } => {
            format!("column {} renamed {to}", made_name(p, col).unwrap_or_default())
        }
        Op::PlaceColumn { col, before } => match before {
            Some(r) => format!("column {} before {}", shown(p, col), shown(p, r)),
            None => format!("column {} last", shown(p, col)),
        },
        Op::Setting { col, key, value } => format!("{} {key} {}", shown(p, col), plain(value)),
        Op::Target { col, key, to } => {
            let to = to.as_ref().map_or("stays".into(), |r| shown(p, r));
            format!("{} {key} {to}", shown(p, col))
        }
        Op::RemoveColumn { col } => format!("column {} removed", shown(p, col)),
    }
}

/// What a question back about a proposal quotes to the crown, a line each:
/// the reason, the proposal by the hand's id and revision, every change,
/// and the ones the person has skipped so far.
pub fn quote(p: &Proposal, id: &str, revision: u64) -> String {
    let n = p.changes.len();
    let mut out = vec![
        p.reason.clone(),
        format!("proposal {id} revision {revision}, {n} change{}:", if n == 1 { "" } else { "s" }),
    ];
    out.extend((0..n).map(|i| format!("{} {}", i + 1, line(p, i))));
    let skipped: Vec<String> =
        (0..n).filter(|i| p.is_skipped(*i)).map(|i| (i + 1).to_string()).collect();
    if !skipped.is_empty() {
        out.push(format!("skipped so far: {}", skipped.join(", ")));
    }
    out.join("\n")
}

/// What the crown is told once the person applied: the count, then what was
/// applied (what was already so too), what the person skipped (what leaned
/// on it too) and what the board held. The person's note rides on the
/// response and is added by `person_hand::compose_answer`.
pub fn outcome(p: &Proposal, plan: &Plan) -> String {
    let n = p.changes.len();
    let (mut applied, mut skipped, mut held) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..n {
        match plan.verdicts.get(i) {
            Some(Verdict::Apply | Verdict::AlreadySo) => applied.push(line(p, i)),
            Some(Verdict::Held(why) | Verdict::Refused(why)) => {
                held.push(format!("{} ({why})", line(p, i)))
            }
            Some(Verdict::Needs(_)) => skipped.push(line(p, i)),
            // Left out of the kept set by the board, not by the person.
            _ if !p.is_skipped(i) => held.push(line(p, i)),
            _ => skipped.push(line(p, i)),
        }
    }
    let mut out = vec![format!("Applied {} of {n}.", applied.len())];
    for (word, list) in [("applied", applied), ("skipped", skipped), ("held", held)] {
        if !list.is_empty() {
            out.push(format!("{word}: {}", list.join("; ")));
        }
    }
    out.join("\n")
}

/// What the crown is told once the person rejected.
pub const REJECTED: &str = "Rejected. Nothing was applied.";

mod undo;
pub use undo::{pre_image, undo, undone_words, Undo};

#[cfg(test)]
mod tests;
