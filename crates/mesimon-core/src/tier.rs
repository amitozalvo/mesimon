//! Agent tiers (T-443): a name for how a ticket's agent launches — which
//! provider, which model, how hard it thinks.
//!
//! Two layers, the settings shape (T-361): the MACHINE's tiers (`tiers.toml`
//! beside every board's state dir, one list for every repo) and a BOARD's
//! (`[[tiers]]` in `columns.toml`). A board entry with a machine tier's id
//! overrides it in place; a board entry with an id of its own is appended.
//! The default tier resolves board → machine → the `claude` built-in.
//!
//! Three built-ins, `claude`, `codex` and `agy`, are never stored: each is
//! "that provider at the CLI's own defaults" — no `--model`, no `--effort` —
//! which is what every launch was before tiers existed. The cycle offers
//! them all when there are no custom tiers. The editor never lists them.
//!
//! A ticket names its tier by ID, never by name, so renaming a machine tier
//! does not orphan another board's tickets. An id that no longer resolves (a
//! deleted tier, a teammate's tier on a shared board) reads as the default.
//!
//! Pure: every resolver takes the two layers and returns a value. The daemon
//! (at launch) and the TUI (on the card, in the cycle) call the same ones.

use serde::{Deserialize, Serialize};

use crate::board::{AgentProvider, Board, SessionKind, SessionRecord};

/// The built-in tiers' ids — and their names, which are the same word.
pub const CLAUDE: &str = "claude";
pub const CODEX: &str = "codex";
/// agy's built-in tier id.
pub const AGY: &str = "agy";

/// A tier name is a word on a card: short, one token, no spaces.
pub const NAME_MAX: usize = 16;
/// A model rides argv and a Codex `-c` TOML string; this is generous for
/// `claude-opus-5-5[1m]` and bounded for both.
pub const MODEL_MAX: usize = 64;
/// A tier's description (T-584), in bytes: a sentence or two on when to use
/// it, the column description's bound, since the crown's `list_board`
/// carries every tier's.
pub const DESCRIPTION_MAX: usize = 300;

/// How hard the agent thinks. `Default` passes nothing and leaves the CLI's
/// own choice. Each provider accepts its own subset ([`Effort::ring`]):
/// `claude --effort` takes low…max (2.1.280), Codex's
/// `model_reasoning_effort` minimal…ultra (codex-cli 0.155).
///
/// `Unknown` is a word a newer build wrote into the shared machine file;
/// it launches as `Default` rather than failing the whole file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effort {
    #[default]
    Default,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    Ultra,
    #[serde(other)]
    Unknown,
}

impl Effort {
    /// The levels a provider takes, `Default` first. The editor steps over
    /// this ring; a level outside it never reaches argv.
    pub fn ring(provider: AgentProvider) -> &'static [Effort] {
        use Effort::*;
        match provider {
            AgentProvider::ClaudeCode => &[Default, Low, Medium, High, Xhigh, Max],
            AgentProvider::Codex => &[Default, Minimal, Low, Medium, High, Xhigh, Max, Ultra],
            // `agy --effort` (1.5.8): low through max.
            AgentProvider::Agy => &[Default, Low, Medium, High, Xhigh, Max],
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
            Self::Ultra => "ultra",
            Self::Unknown => "unknown",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Default
    }

    /// The next (or previous) level on `ring`, one [`Self::ring_for`] gave,
    /// wrapping. A level the ring lacks steps to the ring's first.
    pub fn step_in(self, ring: &[Effort], forward: bool) -> Effort {
        let Some(i) = ring.iter().position(|e| *e == self) else {
            return ring[0];
        };
        let n = ring.len();
        ring[if forward { (i + 1) % n } else { (i + n - 1) % n }]
    }

    /// The levels a tier on `provider` may name with `listed`, the provider's
    /// list entry for its model, `Default` first. agy offers each model at
    /// its own levels (T-1326: Gemini 4 Neon low…xhigh, Carbon low…high, an
    /// orchestrator none), so a listed agy model takes only those; any other
    /// model, and every Claude Code or Codex model, takes the whole ring.
    pub fn ring_for(provider: AgentProvider, listed: Option<&ModelChoice>) -> Vec<Effort> {
        match (provider, listed) {
            (AgentProvider::Agy, Some(m)) => {
                std::iter::once(Effort::Default).chain(m.levels.iter().copied()).collect()
            }
            _ => Self::ring(provider).to_vec(),
        }
    }

    /// Every level, lowest first: `Default` and `Unknown` are none.
    const LEVELS: [Effort; 7] = {
        use Effort::*;
        [Minimal, Low, Medium, High, Xhigh, Max, Ultra]
    };

    /// The level `word` names, any case (`XHigh`), as a CLI writes one
    /// after a model's name.
    fn level(word: &str) -> Option<Effort> {
        Self::LEVELS.into_iter().find(|e| e.word().eq_ignore_ascii_case(word))
    }
}

/// One tier. `model` empty and `effort` `Default` are "the CLI decides".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tier {
    /// A ULID string for a tier a person made; `claude`/`codex`/`agy` for the
    /// built-ins. The reference a ticket stores.
    pub id: String,
    pub name: String,
    pub provider: AgentProvider,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default, skip_serializing_if = "Effort::is_default")]
    pub effort: Effort,
    /// When to use this tier, in the person's own words (T-584): "docs,
    /// renames, one-file fixes". The crown reads it in `list_board` to pick
    /// a tier for a ticket it files or starts; nothing in mesimon reads it
    /// as a rule. Each layer's entry carries its own, so a board's version
    /// of a machine tier keeps the board's words. An older build drops it,
    /// which widens nothing, so no schema moves.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// The tier settings recorded at launch. A null model or default effort
/// leaves that setting to the provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveTier {
    pub name: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Effort,
}

impl From<&Tier> for ActiveTier {
    fn from(tier: &Tier) -> Self {
        use crate::text::{cap_bytes, scrub_text};
        Self {
            name: cap_bytes(&scrub_text(&tier.name), NAME_MAX).into(),
            model: tier.model_arg().map(str::to_string),
            effort: if tier.effort_arg().is_some() { tier.effort } else { Effort::Default },
        }
    }
}

impl Tier {
    /// The built-in for a provider: its id is its name, and it passes nothing.
    pub fn builtin(provider: AgentProvider) -> Tier {
        let id = builtin_id(provider);
        Tier {
            id: id.into(),
            name: id.into(),
            provider,
            model: String::new(),
            effort: Effort::Default,
            description: String::new(),
        }
    }

    pub fn is_builtin(&self) -> bool {
        is_builtin_id(&self.id)
    }

    /// The model to pass, if any — and only one [`check_model`] accepts, so
    /// a hand-edited file cannot put a flag into argv.
    pub fn model_arg(&self) -> Option<&str> {
        (!self.model.is_empty() && check_model(&self.model).is_ok()).then_some(self.model.as_str())
    }

    /// The effort to pass, if any: a level on this provider's ring, never
    /// `Default` or `Unknown`.
    pub fn effort_arg(&self) -> Option<&'static str> {
        (!matches!(self.effort, Effort::Default | Effort::Unknown)
            && Effort::ring(self.provider).contains(&self.effort))
        .then(|| self.effort.word())
    }

    /// agy's `--model` for this tier (T-1326): the model at the tier's
    /// level is agy's own variant id, `gemini-4-neon` at high
    /// `gemini-4-neon-high`, so the level rides the id and no `--effort`
    /// is passed beside a model (agy 1.5.12 takes `--model claude-opus-5-5
    /// --effort low` and refuses the same at medium, while every listed
    /// variant id resolves). A level already on the saved word (a tier
    /// saved before T-1326) gives way to the tier's effort; at `Default`
    /// the word goes as saved and agy picks the bare model's level.
    pub fn agy_model_arg(&self) -> Option<String> {
        let model = self.model_arg()?;
        Some(match self.effort_arg() {
            Some(level) => {
                format!("{}-{level}", agy_variant(model).map_or(model, |(base, _)| base))
            }
            None => model.to_string(),
        })
    }

    /// `Claude Code ∙ opus ∙ high` — the words a row or a status line
    /// spells a tier's launch in. Defaults are said as such, so a built-in
    /// reads `Claude Code ∙ default`, the Model row's word for no model
    /// (T-951).
    pub fn summary(&self) -> String {
        let mut parts = vec![self.provider.label().to_string()];
        match self.model_arg() {
            Some(m) => parts.push(m.to_string()),
            None if self.effort_arg().is_none() => parts.push("default".into()),
            None => {}
        }
        if let Some(e) = self.effort_arg() {
            parts.push(e.to_string());
        }
        parts.join(" ∙ ")
    }
}

pub fn builtin_id(provider: AgentProvider) -> &'static str {
    match provider {
        AgentProvider::ClaudeCode => CLAUDE,
        AgentProvider::Codex => CODEX,
        AgentProvider::Agy => AGY,
    }
}

/// The providers with a built-in, in the provider ring's order.
const BUILTIN_PROVIDERS: [AgentProvider; 3] =
    [AgentProvider::ClaudeCode, AgentProvider::Codex, AgentProvider::Agy];

/// The provider whose built-in `id` names, if it names one.
fn builtin_provider(id: &str) -> Option<AgentProvider> {
    BUILTIN_PROVIDERS.into_iter().find(|p| builtin_id(*p) == id)
}

pub fn is_builtin_id(id: &str) -> bool {
    builtin_provider(id).is_some()
}

/// The machine layer: `tiers.toml` in the state root, every board's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineTiers {
    /// A scalar, so it sits before `[[tiers]]` on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_tier: Option<String>,
    #[serde(default)]
    pub tiers: Vec<Tier>,
}

/// Which layer a settings scope writes. Also what a resolved tier says it
/// came from, beside [`Source`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TierScope {
    Machine,
    Board,
}

/// Where a resolved tier came from — the provenance word a board-scope row
/// wears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Builtin,
    Machine,
    /// This board's own tier.
    Board,
    /// This board's entry for a machine tier's id.
    Override,
}

impl Source {
    pub fn word(self) -> &'static str {
        match self {
            Self::Builtin => "built in",
            Self::Machine => "machine",
            Self::Board => "this board",
            Self::Override => "this board ∙ overrides machine",
        }
    }
}

/// The two layers, read together. Borrowed for one question; cheap to make.
#[derive(Clone, Copy)]
pub struct Book<'a> {
    pub machine: &'a MachineTiers,
    pub board: &'a Board,
}

impl<'a> Book<'a> {
    pub fn new(machine: &'a MachineTiers, board: &'a Board) -> Self {
        Self { machine, board }
    }

    /// The built-ins in the provider ring's order.
    pub fn builtins(&self) -> Vec<Tier> {
        BUILTIN_PROVIDERS.into_iter().map(Tier::builtin).collect()
    }

    /// The tiers a person made, resolved: machine tiers in their order (a
    /// board override in its place), then the board's own. No built-ins.
    pub fn custom(&self) -> Vec<(Tier, Source)> {
        let mut out: Vec<(Tier, Source)> = self
            .machine
            .tiers
            .iter()
            .filter(|t| !t.is_builtin())
            .map(|t| match self.board.tiers.iter().find(|b| b.id == t.id) {
                Some(over) => (over.clone(), Source::Override),
                None => (t.clone(), Source::Machine),
            })
            .collect();
        for t in &self.board.tiers {
            if !t.is_builtin() && !out.iter().any(|(o, _)| o.id == t.id) {
                out.push((t.clone(), Source::Board));
            }
        }
        out
    }

    /// Every tier a ticket may name: [`Self::builtins`], then [`Self::custom`].
    pub fn all(&self) -> Vec<Tier> {
        let mut out = self.builtins();
        out.extend(self.custom().into_iter().map(|(t, _)| t));
        out
    }

    pub fn get(&self, id: &str) -> Option<Tier> {
        if let Some(provider) = builtin_provider(id) {
            return Some(Tier::builtin(provider));
        }
        self.custom().into_iter().map(|(t, _)| t).find(|t| t.id == id)
    }

    pub fn source(&self, id: &str) -> Option<Source> {
        if is_builtin_id(id) {
            return Some(Source::Builtin);
        }
        self.custom().into_iter().find(|(t, _)| t.id == id).map(|(_, s)| s)
    }

    /// The machine's own default, ignoring the board.
    pub fn machine_default(&self) -> Tier {
        self.machine
            .default_tier
            .as_deref()
            .and_then(|id| self.get(id))
            .unwrap_or_else(|| Tier::builtin(AgentProvider::ClaudeCode))
    }

    /// The board's own default choice, if it made one. A board from before
    /// tiers that chose Codex as its provider made that choice
    /// (`Board::agent_provider`), and it still stands.
    pub fn board_default(&self) -> Option<Tier> {
        match self.board.default_tier.as_deref() {
            Some(id) => self.get(id),
            None => match self.board.agent_provider {
                AgentProvider::ClaudeCode => None,
                provider => Some(Tier::builtin(provider)),
            },
        }
    }

    /// What a ticket that picked nothing starts on: board, then machine,
    /// then `claude`. A default naming a tier that is gone falls through.
    pub fn default_tier(&self) -> Tier {
        self.board_default().unwrap_or_else(|| self.machine_default())
    }

    /// Only a fresh human draft can fall back from the implicit default.
    /// Existing tickets, the crown offer and the configured defaults stay put.
    pub fn new_ticket_tier(&self, installed: Option<&[AgentProvider]>) -> Tier {
        let default = self.default_tier();
        let Some(agents) = installed else { return default };
        if self.board_default().is_some()
            || self.machine.default_tier.as_deref().and_then(|id| self.get(id)).is_some()
            || agents.contains(&default.provider)
        {
            return default;
        }
        [AgentProvider::ClaudeCode, AgentProvider::Codex, AgentProvider::Agy]
            .into_iter()
            .find(|a| agents.contains(a))
            .map(Tier::builtin)
            .unwrap_or(default)
    }

    /// The tier a ticket wants: its own pick when that still resolves,
    /// otherwise the default.
    pub fn of_ticket(&self, ticket: ulid::Ulid) -> Tier {
        self.board
            .ticket(ticket)
            .and_then(|t| t.tier.as_deref())
            .and_then(|id| self.get(id))
            .unwrap_or_else(|| self.default_tier())
    }

    /// Whether a ticket's stored pick is one this machine cannot resolve —
    /// a deleted tier, or a teammate's. The card must not name it as if it
    /// did.
    pub fn dangles(&self, ticket: ulid::Ulid) -> bool {
        self.board
            .ticket(ticket)
            .and_then(|t| t.tier.as_deref())
            .is_some_and(|id| self.get(id).is_none())
    }

    /// The tier a launch of a `kind` session on this ticket runs on. A
    /// session's provider is fixed at its birth, so a ticket whose pick is
    /// another provider's (a tier edited since) launches on its own
    /// provider's built-in rather than on a model that CLI has never heard of.
    pub fn launch(&self, ticket: ulid::Ulid, kind: SessionKind) -> Tier {
        let want = self.of_ticket(ticket);
        match kind.provider() {
            Some(p) if p != want.provider => Tier::builtin(p),
            _ => want,
        }
    }

    /// The tier `rec`'s next launch runs on. The primary's is its ticket's
    /// ([`Self::launch`]). A helper's is its own record's, never the
    /// ticket's pick (T-2032): where that tier is gone, or was edited to
    /// another provider, the settings it last launched with stand in under
    /// the same id, which is half of the helper's slot.
    pub fn launch_record(&self, rec: &SessionRecord) -> Tier {
        let Some(provider) = rec.kind.provider().filter(|_| rec.role.is_some()) else {
            return self.launch(rec.ticket, rec.kind);
        };
        let id = rec.tier_id();
        if let Some(tier) = self.get(id).filter(|t| t.provider == provider) {
            return tier;
        }
        let mut last = Tier { id: id.into(), ..Tier::builtin(provider) };
        if let Some(active) = &rec.active_tier {
            last.name = active.name.clone();
            last.model = active.model.clone().unwrap_or_default();
            last.effort = active.effort;
        }
        last
    }

    /// Which agent a NEW seat on this ticket is — the ticket's tier's
    /// provider. The one question every "start an agent" road asks.
    pub fn start_provider(&self, ticket: ulid::Ulid) -> AgentProvider {
        self.of_ticket(ticket).provider
    }

    /// Which agent the ticket's NEXT turn runs on (T-685): the seat's own
    /// provider where it holds one — live, parked or still stopping, since a
    /// conversation cannot move between CLIs — else the one a start would
    /// be, [`Self::start_provider`]. The plan flag's two readers (the TUI's
    /// field and the daemon's refusal) and `c`'s kind ask this one question.
    pub fn seat_provider(&self, ticket: ulid::Ulid) -> AgentProvider {
        match self.board.live_agent(ticket).and_then(|s| s.kind.provider()) {
            Some(p) => p,
            None => self.start_provider(ticket),
        }
    }

    /// The tiers the ticket may cycle to. A ticket holding a seat (live,
    /// parked or still stopping) keeps its provider — a conversation cannot
    /// move between CLIs — so only that provider's tiers are offered; an
    /// empty seat offers every tier [`Self::cycle`] holds.
    pub fn ring(&self, ticket: ulid::Ulid) -> Vec<Tier> {
        self.cycle(self.board.live_agent(ticket).and_then(|s| s.kind.provider()))
    }

    /// What `^r` steps through, for a seat of `seat`'s provider or none: the
    /// tiers a person made, in the tiers list's order. The built-ins ride
    /// only where they must (T-562, user: "skip built-ins in ^n") — the
    /// default when it is one, so a pick can always come back to it, and
    /// all while nobody has made a tier.
    pub fn cycle(&self, seat: Option<AgentProvider>) -> Vec<Tier> {
        let custom: Vec<Tier> = self.custom().into_iter().map(|(t, _)| t).collect();
        let tiers = if custom.is_empty() {
            self.all()
        } else {
            let default = self.default_tier();
            let mut out = Vec::new();
            if default.is_builtin() {
                out.push(default);
            }
            out.extend(custom);
            out
        };
        tiers.into_iter().filter(|t| seat.is_none_or(|p| t.provider == p)).collect()
    }

    /// The tiers an agent may name for a ticket it files or starts (T-584),
    /// as `list_board` lists them: `^r`'s ring for an empty seat
    /// ([`Self::cycle`]) — the tiers a person made, in the tiers list's
    /// order, with the default first when it is a built-in. While nobody
    /// made a tier the ring holds all built-ins, and only the default is
    /// offered: a built-in carries no words to pick it by, and the others
    /// may name CLIs this person does not run.
    pub fn offered(&self) -> Vec<Tier> {
        let mut tiers = self.cycle(None);
        if self.custom().is_empty() {
            let default = self.default_tier().id;
            tiers.retain(|t| t.id == default);
        }
        tiers
    }

    /// The tier an agent's `word` names among [`Self::offered`]: its id, or
    /// its name in any case (names are unique, and a ULID is no name). The
    /// refusal lists what it could have named.
    pub fn resolve_offered(&self, word: &str) -> Result<Tier, String> {
        let offered = self.offered();
        let found = offered
            .iter()
            .find(|t| t.id == word)
            .or_else(|| offered.iter().find(|t| t.name.eq_ignore_ascii_case(word)));
        match found {
            Some(t) => Ok(t.clone()),
            None => Err(format!(
                "no tier {word} on this board; list_board's tiers are {}",
                offered
                    .iter()
                    .map(|t| if t.id == t.name {
                        t.id.clone()
                    } else {
                        format!("{} ({})", t.id, t.name)
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// The tier after `from` on the ticket's ring, or before it where `back`
    /// (`^R`, T-1242), wrapping; `None` when the ring has nothing else to
    /// offer. A `from` off the ring steps onto its first tier, or its last.
    pub fn step_from(&self, ticket: ulid::Ulid, from: &str, back: bool) -> Option<Tier> {
        let ring = self.ring(ticket);
        let n = ring.len();
        if n < 2 {
            return None;
        }
        let i = match (ring.iter().position(|t| t.id == from), back) {
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
            (None, false) => 0,
            (None, true) => n - 1,
        };
        let next = ring[i].clone();
        (next.id != from).then_some(next)
    }

    /// What a ticket STORES for a pick: `None` for the default (so it
    /// follows a later change of default), the id otherwise.
    pub fn stored_pick(&self, id: &str) -> Option<String> {
        (id != self.default_tier().id).then(|| id.to_string())
    }

    /// The ids `scope`'s layer orders (T-562), in its order: every tier the
    /// machine made, or a board's own. A board's version of a machine tier
    /// stands where the machine puts it, so the board has no say there.
    pub fn ordered(&self, scope: TierScope) -> Vec<String> {
        match scope {
            TierScope::Machine => self
                .machine
                .tiers
                .iter()
                .filter(|t| !t.is_builtin())
                .map(|t| t.id.clone())
                .collect(),
            TierScope::Board => self
                .custom()
                .into_iter()
                .filter(|(_, s)| *s == Source::Board)
                .map(|(t, _)| t.id)
                .collect(),
        }
    }
}

/// Move `id` to slot `to` among the entries of `list` that [`Book::ordered`]
/// names — one layer's tiers — clamped to the last slot. Every other entry
/// keeps its place. `None` when `id` is not one of them; otherwise whether
/// anything moved.
pub fn move_tier(list: &mut [Tier], ordered: &[String], id: &str, to: usize) -> Option<bool> {
    let slots: Vec<usize> = (0..list.len()).filter(|&i| ordered.contains(&list[i].id)).collect();
    let from = slots.iter().position(|&i| list[i].id == id)?;
    let to = to.min(slots.len() - 1);
    if from == to {
        return Some(false);
    }
    let mut owned: Vec<Tier> = slots.iter().map(|&i| list[i].clone()).collect();
    let t = owned.remove(from);
    owned.insert(to, t);
    for (i, t) in slots.into_iter().zip(owned) {
        list[i] = t;
    }
    Some(true)
}

/// A tier name a person typed: 1–16 characters of `[A-Za-z0-9_-]`, not a
/// built-in's, and not another resolved tier's (ignoring case). `except` is
/// the id being renamed, which may keep its own name.
pub fn check_name(name: &str, taken: &[Tier], except: Option<&str>) -> Result<(), String> {
    if name.is_empty() {
        return Err("a tier needs a name".into());
    }
    if name.chars().count() > NAME_MAX {
        return Err(format!("a tier name is at most {NAME_MAX} characters"));
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("a tier name is letters, digits, - and _".into());
    }
    if is_builtin_id(&name.to_ascii_lowercase()) {
        return Err(format!("{name} is a built-in tier"));
    }
    if taken.iter().any(|t| Some(t.id.as_str()) != except && t.name.eq_ignore_ascii_case(name)) {
        return Err(format!("there is already a tier called {name}"));
    }
    Ok(())
}

/// The daemon-side boundary for a tier's description (T-584): drawn in the
/// tiers list and read by the crown, so `scrub_cells` on one line (which
/// also removes everything `scrub_text` does), capped at
/// [`DESCRIPTION_MAX`]. Empty when blank once scrubbed.
pub fn sanitize_description(raw: &str) -> String {
    use crate::text::{cap_bytes, nonblank, scrub_cells};
    nonblank(cap_bytes(&scrub_cells(raw, false), DESCRIPTION_MAX)).unwrap_or_default()
}

/// A model a person typed. It reaches argv (`--model <m>`) and a Codex TOML
/// string (`-c model="<m>"`), so it is a narrow whitelist rather than a
/// sanitizer: `[A-Za-z0-9._:/@[]-]`, at most 64 bytes, never a leading `-`.
/// Empty is allowed and means the CLI's own model.
pub fn check_model(model: &str) -> Result<(), String> {
    if model.len() > MODEL_MAX {
        return Err(format!("a model name is at most {MODEL_MAX} characters"));
    }
    if model.starts_with('-') {
        return Err("a model name cannot start with -".into());
    }
    if !model.chars().all(|c| {
        c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '@' | '[' | ']' | '-')
    }) {
        return Err("a model name is letters, digits and . _ : / @ [ ] -".into());
    }
    Ok(())
}

// ------------------------------------------------------------ the model ring

/// One model a provider lists for this machine's account (T-951): the word a
/// tier saves (`opus`, `gpt-6-astra`), the provider's name for it, and its
/// one-line description, empty where the list gives none. Both words are
/// scrubbed at the parse, since they come from another program's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    pub model: String,
    pub name: String,
    pub about: String,
    /// The levels the provider offers this model at, in [`Effort::ring`]'s
    /// order: agy's alone ([`agy_models`]); empty where the list says none,
    /// which [`Effort::ring_for`] reads per provider.
    pub levels: Vec<Effort>,
}

/// The providers' lists as the tier page read them when it opened; `None`
/// where the provider left none to read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelLists {
    pub claude: Option<Vec<ModelChoice>>,
    pub codex: Option<Vec<ModelChoice>>,
    /// `agy models` as the daemon last read it (T-1234), from its cache.
    pub agy: Option<Vec<ModelChoice>>,
}

impl ModelLists {
    pub fn of(&self, provider: AgentProvider) -> Option<&[ModelChoice]> {
        match provider {
            AgentProvider::ClaudeCode => self.claude.as_deref(),
            AgentProvider::Codex => self.codex.as_deref(),
            AgentProvider::Agy => self.agy.as_deref(),
        }
    }
}

/// A list's words are drawn on the tier page: one line, bounded.
const MODEL_WORDS_MAX: usize = 120;

fn model_words(raw: &str) -> String {
    use crate::text::{cap_bytes, scrub_cells};
    let line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    cap_bytes(&scrub_cells(&line, false), MODEL_WORDS_MAX).to_string()
}

/// Claude Code's own picker catalog, `<claude home>/cache/model-catalog/
/// <org>-<scope>-cc.json` (2.1.310): one file per account it signed in as,
/// so of several the newest `fetchedAt` is the one it is polling. Its
/// `main` section in the picker's order, each model saved by the alias whose
/// default it is (`opus`), else by its id; the `overflow` (older models) is
/// left to a typed name (person: "don't suggest older model"). `None` when
/// no text parses or the section is empty.
pub fn claude_models(catalogs: &[&str]) -> Option<Vec<ModelChoice>> {
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct File {
        fetched_at: u64,
        catalog: Catalog,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Catalog {
        config: Config,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Config {
        models: Vec<Model>,
        provider_alias_targets: std::collections::BTreeMap<String, Alias>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Alias {
        default: String,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Model {
        id: String,
        name: String,
        description: String,
        section: String,
    }
    let file = catalogs
        .iter()
        .filter_map(|t| serde_json::from_str::<File>(t).ok())
        .max_by_key(|f| f.fetched_at)?;
    let config = file.catalog.config;
    let alias = |id: &str| {
        config.provider_alias_targets.iter().find(|(_, a)| a.default == id).map(|(k, _)| k.clone())
    };
    let list: Vec<ModelChoice> = config
        .models
        .iter()
        .filter(|m| m.section == "main")
        .filter_map(|m| {
            let model = alias(&m.id).unwrap_or_else(|| m.id.clone());
            (!model.is_empty() && check_model(&model).is_ok()).then(|| ModelChoice {
                model,
                name: model_words(&m.name),
                about: model_words(&m.description),
                levels: Vec::new(),
            })
        })
        .collect();
    (!list.is_empty()).then_some(list)
}

/// Codex's `models_cache.json` (codex-cli 0.164): the account's models as
/// its server sent them, in its order; the picker shows those whose
/// `visibility` is `list`, and so does the ring. `None` when the text does
/// not parse or lists nothing.
pub fn codex_models(cache: &str) -> Option<Vec<ModelChoice>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct File {
        models: Vec<Model>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Model {
        slug: String,
        display_name: String,
        description: String,
        visibility: String,
    }
    let file = serde_json::from_str::<File>(cache).ok()?;
    let list: Vec<ModelChoice> = file
        .models
        .into_iter()
        .filter(|m| m.visibility == "list" && !m.slug.is_empty() && check_model(&m.slug).is_ok())
        .map(|m| ModelChoice {
            name: model_words(&m.display_name),
            about: model_words(&m.description),
            model: m.slug,
            levels: Vec::new(),
        })
        .collect();
    (!list.is_empty()).then_some(list)
}

/// `agy models` (1.5.9): one `id<TAB>label` line per model the account
/// may pick, in agy's order, after a `Fetching available models...` line on
/// the same output. A line without a tab is not a model; an id
/// [`check_model`] refuses is left out, so the list can only hold words
/// `--model` may carry. `None` when no line is a model. Each line is one
/// variant, as agy lists it (`gemini-4-neon-high`); [`agy_models`] groups
/// them.
pub fn agy_variants(text: &str) -> Option<Vec<ModelChoice>> {
    let list: Vec<ModelChoice> = text
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(id, label)| (id.trim(), label))
        .filter(|(id, _)| !id.is_empty() && check_model(id).is_ok())
        .map(|(id, label)| ModelChoice {
            model: id.to_string(),
            name: model_words(label),
            about: String::new(),
            levels: Vec::new(),
        })
        .collect();
    (!list.is_empty()).then_some(list)
}

/// The model and level an agy variant id names (`gemini-4-neon-high` →
/// `gemini-4-neon`, high): a level word after the last `-`. agy 1.5.12
/// resolves `--model <base> --effort <level>` to this id.
fn agy_variant(id: &str) -> Option<(&str, Effort)> {
    let (base, word) = id.rsplit_once('-')?;
    (!base.is_empty()).then_some(())?;
    Effort::level(word).map(|level| (base, level))
}

/// The tier page's agy list (T-1326): one entry per model, at the first
/// place agy lists any of its variants, carrying the levels those variants
/// name, so the Model and Effort rows choose apart as for the other
/// providers. The name loses its level (`Gemini 4 Neon (High)` → `Gemini 4
/// Neon`). An id with no level word (`gemini-pro-orchestrator`) is a model
/// with no levels: agy refuses `--effort` on it.
pub fn agy_models(text: &str) -> Option<Vec<ModelChoice>> {
    let mut list: Vec<ModelChoice> = Vec::new();
    for v in agy_variants(text)? {
        let (base, level) = match agy_variant(&v.model) {
            Some((base, level)) => (base.to_string(), Some(level)),
            None => (v.model.clone(), None),
        };
        let i = match list.iter().position(|m| m.model == base) {
            Some(i) => i,
            None => {
                let name = match (level, v.name.rsplit_once(" (")) {
                    (Some(l), Some((name, tail)))
                        if tail.strip_suffix(')').and_then(Effort::level) == Some(l) =>
                    {
                        name.to_string()
                    }
                    _ => v.name.clone(),
                };
                list.push(ModelChoice { model: base, name, about: String::new(), levels: vec![] });
                list.len() - 1
            }
        };
        if let Some(level) = level.filter(|l| !list[i].levels.contains(l)) {
            list[i].levels.push(level);
        }
    }
    for m in &mut list {
        m.levels.sort_by_key(|e| Effort::LEVELS.iter().position(|r| r == e));
    }
    Some(list)
}

/// What one stop of a tier's model ring is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelStopKind {
    /// No model set, so no `--model`: the CLI picks its own. The page
    /// calls it `default`, as it calls the effort's.
    Default,
    Listed(ModelChoice),
    /// The tier's saved word, on no list the provider gave: kept, never
    /// replaced behind the person's back.
    Saved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelStop {
    pub model: String,
    pub kind: ModelStopKind,
}

/// The tier page's model ring: `default` first, the tier's saved word
/// next where no listed model is exactly it, then the list. An alias and
/// the id it names today are different words — the alias follows the
/// latest — so only an exact match is the listed stop.
pub fn model_ring(list: Option<&[ModelChoice]>, saved: &str) -> Vec<ModelStop> {
    let list = list.unwrap_or_default();
    let mut ring = vec![ModelStop { model: String::new(), kind: ModelStopKind::Default }];
    if !saved.is_empty() && !list.iter().any(|m| m.model == saved) {
        ring.push(ModelStop { model: saved.to_string(), kind: ModelStopKind::Saved });
    }
    ring.extend(
        list.iter()
            .map(|m| ModelStop { model: m.model.clone(), kind: ModelStopKind::Listed(m.clone()) }),
    );
    ring
}

/// The word after (or before) `current` on its ring, wrapping, as
/// [`Effort::step_in`] steps a level.
pub fn step_model(ring: &[ModelStop], current: &str, forward: bool) -> String {
    let n = ring.len();
    match ring.iter().position(|s| s.model == current) {
        Some(i) => ring[if forward { (i + 1) % n } else { (i + n - 1) % n }].model.clone(),
        None => ring.first().map(|s| s.model.clone()).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{SessionState, Ticket};

    fn tier(id: &str, name: &str, provider: AgentProvider, model: &str, effort: Effort) -> Tier {
        Tier {
            id: id.into(),
            name: name.into(),
            provider,
            model: model.into(),
            effort,
            description: String::new(),
        }
    }

    fn ticket(board: &mut Board, tier: Option<&str>) -> ulid::Ulid {
        let id = ulid::Ulid::new();
        board.tickets.push(Ticket {
            id,
            short_key: "T-1".into(),
            title: "t".into(),
            column: "TODO".into(),
            order: "a".into(),
            created_at: "@0".into(),
            created_by: String::new(),
            created_from: None,
            entered_at: None,
            previous_column: None,
            picked: None,
            last_agent_wake_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: Default::default(),
            workspace_defaulted: false,
            asks_sent: 0,
            ask_baseline: 0,
            first_ask_ms: None,
            ask_landing_id: Some(String::new()),
            prs_aside: Vec::new(),
            work_counts: Default::default(),
            tier: tier.map(str::to_string),
            import_origin: None,
            assistant: Default::default(),
            envelope: None,
            raised: None,
            helper_hands: Vec::new(),
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            workspace: None,
            tags: Vec::new(),
            notes: Vec::new(),
            archived: None,
        });
        id
    }

    fn claude_code() -> AgentProvider {
        AgentProvider::ClaudeCode
    }

    #[test]
    fn installed_agent_only_fills_an_implicit_new_ticket_pick() {
        use AgentProvider::{Agy, ClaudeCode, Codex};
        let mut board = Board::default();
        let old = ticket(&mut board, None);
        let mut machine = MachineTiers::default();
        let book = Book::new(&machine, &board);
        for (known, want) in [
            (None, ClaudeCode),
            (Some(vec![]), ClaudeCode),
            (Some(vec![Codex]), Codex),
            (Some(vec![Agy, Codex]), Codex),
            (Some(vec![Agy]), Agy),
            (Some(vec![ClaudeCode, Codex]), ClaudeCode),
        ] {
            assert_eq!(book.new_ticket_tier(known.as_deref()).provider, want);
        }
        assert_eq!(book.of_ticket(old).provider, ClaudeCode);
        machine.default_tier = Some(CLAUDE.into());
        assert_eq!(
            Book::new(&machine, &board).new_ticket_tier(Some(&[Codex])).provider,
            ClaudeCode
        );
        board.default_tier = Some(AGY.into());
        assert_eq!(Book::new(&machine, &board).new_ticket_tier(Some(&[Codex])).provider, Agy);
        board.default_tier = None;
        board.agent_provider = Agy;
        assert_eq!(Book::new(&machine, &board).new_ticket_tier(Some(&[Codex])).provider, Agy);
        board.tiers.push(tier("custom", "custom", ClaudeCode, "sonnet", Effort::High));
        board.default_tier = Some("custom".into());
        assert_eq!(Book::new(&machine, &board).new_ticket_tier(Some(&[Codex])).id, "custom");
    }

    /// T-562: each layer orders its own. The machine moves among its tiers;
    /// a board moves only its own, and its version of a machine tier is not
    /// one of them — it stands where the machine puts it.
    #[test]
    fn a_layer_reorders_only_the_tiers_it_owns() {
        let mut machine = MachineTiers {
            default_tier: None,
            tiers: vec![
                tier("A", "quick", claude_code(), "", Effort::Default),
                tier("B", "coder", claude_code(), "", Effort::Default),
                tier("C", "deep", claude_code(), "", Effort::Default),
            ],
        };
        let mut board = Board {
            tiers: vec![
                tier("D", "mine", claude_code(), "", Effort::Default),
                tier("B", "coder", claude_code(), "opus", Effort::Max),
                tier("E", "also", AgentProvider::Codex, "", Effort::Default),
            ],
            ..Board::default()
        };
        let names = |m: &MachineTiers, b: &Board| -> Vec<String> {
            Book::new(m, b).custom().into_iter().map(|(t, _)| t.name).collect()
        };
        assert_eq!(Book::new(&machine, &board).ordered(TierScope::Machine), ["A", "B", "C"]);
        assert_eq!(Book::new(&machine, &board).ordered(TierScope::Board), ["D", "E"]);

        // The machine's: the last to the top, clamped past the end, a move
        // to where it stands is no move.
        let ordered = Book::new(&machine, &board).ordered(TierScope::Machine);
        assert_eq!(move_tier(&mut machine.tiers, &ordered, "C", 0), Some(true));
        assert_eq!(names(&machine, &board), ["deep", "quick", "coder", "mine", "also"]);
        let ordered = Book::new(&machine, &board).ordered(TierScope::Machine);
        assert_eq!(move_tier(&mut machine.tiers, &ordered, "C", 9), Some(true));
        assert_eq!(names(&machine, &board), ["quick", "coder", "deep", "mine", "also"]);
        let ordered = Book::new(&machine, &board).ordered(TierScope::Machine);
        assert_eq!(move_tier(&mut machine.tiers, &ordered, "C", 2), Some(false));
        assert_eq!(move_tier(&mut machine.tiers, &ordered, "D", 0), None, "the board's own");

        // The board's: its own two swap, the override between them keeps its
        // entry, and the override is not the board's to move.
        let ordered = Book::new(&machine, &board).ordered(TierScope::Board);
        assert_eq!(move_tier(&mut board.tiers, &ordered, "E", 0), Some(true));
        assert_eq!(names(&machine, &board), ["quick", "coder", "deep", "also", "mine"]);
        assert_eq!(board.tiers[1].id, "B");
        let ordered = Book::new(&machine, &board).ordered(TierScope::Board);
        assert_eq!(move_tier(&mut board.tiers, &ordered, "B", 0), None, "the machine orders it");
    }

    /// T-584: a tier carries the person's words on when to use it. Each
    /// layer's entry carries its own, so a board's version of a machine
    /// tier keeps the board's words, and the resolver hands them on.
    #[test]
    fn a_description_rides_each_layer_and_a_board_version_keeps_its_own() {
        let words = |t: Tier, d: &str| Tier { description: d.into(), ..t };
        let machine = MachineTiers {
            default_tier: None,
            tiers: vec![
                words(tier("A", "quick", claude_code(), "sonnet", Effort::Low), "docs, renames"),
                words(tier("B", "deep", claude_code(), "opus", Effort::High), "refactors"),
            ],
        };
        let board = Board {
            tiers: vec![
                words(tier("B", "deep", claude_code(), "opus", Effort::Max), "the daemon's writer"),
                tier("C", "plain", claude_code(), "", Effort::Default),
            ],
            ..Board::default()
        };
        let book = Book::new(&machine, &board);
        assert_eq!(book.get("A").unwrap().description, "docs, renames");
        assert_eq!(book.get("B").unwrap().description, "the daemon's writer", "the board's own");
        assert_eq!(book.get("C").unwrap().description, "");
        assert_eq!(book.get(CLAUDE).unwrap().description, "", "a built-in has no words");

        // Empty is not written, and a file from before the field parses.
        let json = serde_json::to_string(&board.tiers[1]).unwrap();
        assert!(!json.contains("description"), "{json}");
        let old: Tier =
            serde_json::from_str(r#"{"id":"A","name":"x","provider":"claude_code"}"#).unwrap();
        assert_eq!(old.description, "");
        let back: MachineTiers =
            serde_json::from_str(&serde_json::to_string(&machine).unwrap()).unwrap();
        assert_eq!(back, machine);
    }

    /// T-584: what an agent may name — `^r`'s ring for an empty seat, and
    /// only the default while nobody made a tier — by id or by name, and
    /// the refusal lists every id it could have named.
    #[test]
    fn an_agent_names_an_offered_tier_by_id_or_name() {
        let none = MachineTiers::default();
        let ids = |m: &MachineTiers, b: &Board| -> Vec<String> {
            Book::new(m, b).offered().into_iter().map(|t| t.id).collect()
        };
        assert_eq!(ids(&none, &Board::default()), [CLAUDE], "no tiers: the default alone");
        let codex = Board { default_tier: Some(CODEX.into()), ..Board::default() };
        assert_eq!(ids(&none, &codex), [CODEX]);
        let machine = MachineTiers {
            default_tier: None,
            tiers: vec![
                tier("01QUICK", "quick", claude_code(), "sonnet", Effort::Low),
                tier("01DEEP", "deep", claude_code(), "opus", Effort::Max),
            ],
        };
        let board = Board::default();
        assert_eq!(ids(&machine, &board), [CLAUDE, "01QUICK", "01DEEP"]);
        let ours = MachineTiers { default_tier: Some("01DEEP".into()), ..machine.clone() };
        assert_eq!(ids(&ours, &board), ["01QUICK", "01DEEP"], "a default of one's own");

        let book = Book::new(&machine, &board);
        assert_eq!(book.resolve_offered("01DEEP").unwrap().name, "deep");
        assert_eq!(book.resolve_offered("Quick").unwrap().id, "01QUICK", "a name, any case");
        let refused = book.resolve_offered("codex").unwrap_err();
        assert_eq!(
            refused,
            "no tier codex on this board; list_board's tiers are claude, 01QUICK (quick), \
             01DEEP (deep)"
        );
    }

    #[test]
    fn a_description_is_one_scrubbed_line_under_the_cap() {
        assert_eq!(sanitize_description("  docs\tand\u{7} renames \n"), "docs and renames");
        assert_eq!(sanitize_description(" \u{1b} \n"), "", "blank once scrubbed");
        let long = sanitize_description(&"é".repeat(DESCRIPTION_MAX));
        assert!(long.len() <= DESCRIPTION_MAX && long.chars().all(|c| c == 'é'));
    }

    #[test]
    fn a_board_entry_overrides_in_place_and_board_tiers_append() {
        let machine = MachineTiers {
            default_tier: None,
            tiers: vec![
                tier("A", "quick", claude_code(), "sonnet", Effort::High),
                tier("B", "coder", claude_code(), "opus", Effort::Xhigh),
            ],
        };
        let board = Board {
            tiers: vec![
                tier("B", "coder", claude_code(), "opus", Effort::Max),
                tier("C", "reviewer", AgentProvider::Codex, "gpt-6-astra", Effort::High),
            ],
            ..Board::default()
        };
        let book = Book::new(&machine, &board);
        let custom = book.custom();
        let names: Vec<_> = custom.iter().map(|(t, s)| (t.name.as_str(), *s)).collect();
        assert_eq!(
            names,
            [("quick", Source::Machine), ("coder", Source::Override), ("reviewer", Source::Board)]
        );
        assert_eq!(custom[1].0.effort, Effort::Max, "the board's copy wins");
        let all: Vec<_> = book.all().into_iter().map(|t| t.id).collect();
        assert_eq!(all, ["claude", "codex", "agy", "A", "B", "C"]);
    }

    #[test]
    fn the_default_resolves_board_then_machine_then_claude() {
        let machine = MachineTiers {
            default_tier: Some("A".into()),
            tiers: vec![tier("A", "quick", claude_code(), "sonnet", Effort::High)],
        };
        let mut board = Board::default();
        assert_eq!(Book::new(&MachineTiers::default(), &board).default_tier().id, CLAUDE);
        assert_eq!(Book::new(&machine, &board).default_tier().id, "A");
        board.default_tier = Some(CODEX.into());
        assert_eq!(Book::new(&machine, &board).default_tier().id, CODEX);
        // A default naming a tier that is gone falls through, never errors.
        board.default_tier = Some("gone".into());
        assert_eq!(Book::new(&machine, &board).default_tier().id, "A");
        // A board from before tiers that chose Codex keeps Codex.
        let legacy = Board { agent_provider: AgentProvider::Codex, ..Board::default() };
        assert_eq!(Book::new(&machine, &legacy).default_tier().id, CODEX);
    }

    #[test]
    fn a_ticket_pick_resolves_and_a_dangling_one_reads_as_the_default() {
        let machine = MachineTiers {
            default_tier: None,
            tiers: vec![tier("A", "quick", claude_code(), "sonnet", Effort::High)],
        };
        let mut board = Board::default();
        let picked = ticket(&mut board, Some("A"));
        let plain = ticket(&mut board, None);
        let gone = ticket(&mut board, Some("gone"));
        let book = Book::new(&machine, &board);
        assert_eq!(book.of_ticket(picked).id, "A");
        assert_eq!(book.of_ticket(plain).id, CLAUDE);
        assert_eq!(book.of_ticket(gone).id, CLAUDE);
        assert!(book.dangles(gone));
        assert!(!book.dangles(picked) && !book.dangles(plain));
        assert_eq!(book.stored_pick(CLAUDE), None, "the default is stored as inherit");
        assert_eq!(book.stored_pick("A").as_deref(), Some("A"));
    }

    #[test]
    fn a_seat_keeps_its_provider_in_the_ring_and_at_launch() {
        let machine = MachineTiers {
            default_tier: None,
            tiers: vec![
                tier("A", "quick", claude_code(), "sonnet", Effort::High),
                tier("C", "reviewer", AgentProvider::Codex, "gpt-6-astra", Effort::High),
            ],
        };
        let mut board = Board::default();
        let t = ticket(&mut board, None);
        let ring = |b: &Board| -> Vec<String> {
            Book::new(&machine, b).ring(t).into_iter().map(|t| t.id).collect()
        };
        // The built-ins are not in the cycle once a person made tiers — but
        // the default is, while it is one, so a pick can come back to it.
        assert_eq!(ring(&board), ["claude", "A", "C"], "an empty seat offers every provider");
        let book = Book::new(&machine, &board);
        assert_eq!(book.step_from(t, CLAUDE, true).unwrap().id, "C", "back wraps");
        assert_eq!(book.step_from(t, "C", true).unwrap().id, "A", "back steps back");
        assert_eq!(book.step_from(t, "gone", true).unwrap().id, "C", "off the ring: the last");
        board.sessions.push(SessionRecord::new(
            uuid::Uuid::new_v4(),
            SessionKind::Claude,
            t,
            vec![],
            "/".into(),
            SessionState::Sleeping,
        ));
        assert_eq!(ring(&board), ["claude", "A"], "a parked claude keeps claude's tiers");
        let book = Book::new(&machine, &board);
        assert_eq!(book.step_from(t, CLAUDE, false).unwrap().id, "A");
        assert_eq!(book.step_from(t, "A", false).unwrap().id, CLAUDE, "wraps");
        // A default of one's own leaves the built-ins out altogether, and the
        // cycle is the tiers list's order.
        let mut ours = machine.clone();
        ours.default_tier = Some("A".into());
        ours.tiers.insert(0, tier("B", "deep", claude_code(), "opus", Effort::Max));
        let ids = |b: &Board| -> Vec<String> {
            Book::new(&ours, b).ring(t).into_iter().map(|t| t.id).collect()
        };
        assert_eq!(ids(&board), ["B", "A"], "a parked claude: its provider's, in order");
        assert_eq!(ids(&Board { sessions: Default::default(), ..board.clone() }), ["B", "A", "C"]);
        // Nobody made a tier: the built-ins are the whole cycle.
        let none = MachineTiers::default();
        assert_eq!(
            Book::new(&none, &Board::default())
                .cycle(None)
                .into_iter()
                .map(|t| t.id)
                .collect::<Vec<_>>(),
            [CLAUDE, CODEX, AGY]
        );
        // A pick of another provider's tier (edited since) launches on the
        // seat's own built-in, never on a model that CLI does not know.
        board.tickets[0].tier = Some("C".into());
        let book = Book::new(&machine, &board);
        assert_eq!(book.launch(t, SessionKind::Claude).id, CLAUDE);
        assert_eq!(book.launch(t, SessionKind::Codex).id, "C");
        assert_eq!(book.start_provider(t), AgentProvider::Codex);
        // The seat's provider (T-685): the parked claude's while it holds the
        // seat, the tier's once the seat is empty.
        assert_eq!(book.seat_provider(t), AgentProvider::ClaudeCode);
        let empty = Board { sessions: Default::default(), ..board.clone() };
        assert_eq!(Book::new(&machine, &empty).seat_provider(t), AgentProvider::Codex);
    }

    #[test]
    fn only_a_level_on_the_providers_ring_reaches_argv() {
        let t = tier("A", "quick", claude_code(), "sonnet", Effort::High);
        assert_eq!((t.model_arg(), t.effort_arg()), (Some("sonnet"), Some("high")));
        let ultra = tier("A", "x", claude_code(), "", Effort::Ultra);
        assert_eq!(ultra.effort_arg(), None, "claude has no ultra");
        let codex = tier("A", "x", AgentProvider::Codex, "", Effort::Ultra);
        assert_eq!(codex.effort_arg(), Some("ultra"));
        let bad = tier("A", "x", claude_code(), "--dangerously-skip-permissions", Effort::Default);
        assert_eq!(bad.model_arg(), None, "a hand-edited flag never reaches argv");
        assert_eq!(Tier::builtin(claude_code()).summary(), "Claude Code ∙ default");
        assert_eq!(t.summary(), "Claude Code ∙ sonnet ∙ high");
    }

    #[test]
    fn effort_steps_wrap_over_the_providers_ring() {
        assert_eq!(Effort::Max.step_in(Effort::ring(claude_code()), true), Effort::Default);
        assert_eq!(Effort::Default.step_in(Effort::ring(claude_code()), false), Effort::Max);
        assert_eq!(
            Effort::Ultra.step_in(Effort::ring(claude_code()), true),
            Effort::Default,
            "off-ring → first"
        );
        assert_eq!(Effort::Xhigh.step_in(Effort::ring(AgentProvider::Codex), true), Effort::Max);
    }

    #[test]
    fn an_unknown_effort_word_parses_and_launches_as_the_default() {
        let t: Tier = serde_json::from_str(
            r#"{"id":"A","name":"x","provider":"claude_code","effort":"galaxy"}"#,
        )
        .unwrap();
        assert_eq!(t.effort, Effort::Unknown);
        assert_eq!(t.effort_arg(), None);
    }

    #[test]
    fn names_and_models_are_checked() {
        let taken = vec![tier("A", "quick", claude_code(), "", Effort::Default)];
        assert!(check_name("coder", &taken, None).is_ok());
        assert!(check_name("Quick", &taken, None).is_err(), "case-insensitive");
        assert!(check_name("quick", &taken, Some("A")).is_ok(), "a rename keeps its own");
        assert!(check_name("Claude", &taken, None).is_err());
        assert!(check_name("two words", &taken, None).is_err());
        assert!(check_name("", &taken, None).is_err());
        assert!(check_name(&"x".repeat(NAME_MAX + 1), &taken, None).is_err());
        assert!(check_model("").is_ok());
        assert!(check_model("claude-opus-5-5[1m]").is_ok());
        assert!(check_model("gpt-6-astra").is_ok());
        assert!(check_model("-x").is_err());
        assert!(check_model("a\"b").is_err());
        assert!(check_model("a b").is_err());
    }

    /// T-951: Claude Code's picker catalog, in the shape 2.1.310 keeps it.
    const CLAUDE_CATALOG: &str = r#"{"version":2,"fetchedAt":200,"staleAt":300,"catalog":{
        "surface":"cc","config":{"id":"cc","models":[
          {"id":"claude-opus-5-5","name":"Opus 5.5","short_name":"Opus","description":"For complex work","section":"main","runtime":{"effort_levels":["low"]}},
          {"id":"claude-opus-4-8","name":"Opus 4.8","section":"overflow"},
          {"id":"claude-fable-5-1","name":"Fable 5.1","description":"For your toughest\nchallenges","section":"main"},
          {"id":"bad model","name":"Bad","section":"main"}],
        "provider_alias_targets":{"opus":{"default":"claude-opus-5-5","per_provider":{"vertex":"x"}},
          "fable":{"default":"claude-fable-5-1"}},
        "settings_vocabulary":{}},"state":{"model":"claude-fable-5-1"}}}"#;

    const CODEX_CACHE: &str = r#"{"fetched_at":"2026-10-25T11:00:11Z","etag":"W/x","client_version":"0.164.0",
        "identity":"3e12","models":[
          {"slug":"gpt-6.1-sol","display_name":"GPT-6.1-Sol","description":"Latest workhorse.","visibility":"list","priority":1},
          {"slug":"gpt-reserve","display_name":"GPT-Reserve","visibility":"hide"},
          {"slug":"gpt-6-astra","display_name":"GPT-6-Astra","description":"Frontier.","visibility":"list","supported_reasoning_levels":[{"effort":"low"}]}]}"#;

    fn words(list: &[ModelChoice]) -> Vec<&str> {
        list.iter().map(|m| m.model.as_str()).collect()
    }

    #[test]
    fn claudes_list_is_its_pickers_main_section_by_alias() {
        let list = claude_models(&[CLAUDE_CATALOG]).unwrap();
        // The overflow's older model is not offered; a refused word is dropped.
        assert_eq!(words(&list), ["opus", "fable"]);
        assert_eq!(list[0].name, "Opus 5.5");
        assert_eq!(list[1].about, "For your toughest challenges", "one line");
        let unaliased =
            r#"{"catalog":{"config":{"models":[{"id":"claude-new-6","section":"main"}]}}}"#;
        let list = claude_models(&[unaliased]).unwrap();
        assert_eq!((list[0].model.as_str(), list[0].about.as_str()), ("claude-new-6", ""));
        // Of two accounts' catalogs, the newest fetched is the one in use.
        let older = r#"{"fetchedAt":100,"catalog":{"config":{"models":[
            {"id":"claude-old","section":"main"}]}}}"#;
        let list = claude_models(&[older, CLAUDE_CATALOG]).unwrap();
        assert_eq!(list[0].model, "opus");
        assert_eq!(claude_models(&[]), None);
        assert_eq!(claude_models(&["not json"]), None);
        assert_eq!(claude_models(&[r#"{"catalog":{"config":{"models":[]}}}"#]), None);
    }

    #[test]
    fn codexs_list_is_its_listed_slugs_in_order() {
        let list = codex_models(CODEX_CACHE).unwrap();
        assert_eq!(words(&list), ["gpt-6.1-sol", "gpt-6-astra"], "a hidden slug is not offered");
        assert_eq!(list[1].name, "GPT-6-Astra");
        assert_eq!(list[1].about, "Frontier.");
        assert_eq!(codex_models(""), None);
        assert_eq!(codex_models(r#"{"models":[]}"#), None);
    }

    /// T-1234: `agy models` as 1.5.9 prints it, its progress line included.
    #[test]
    fn agys_list_is_its_tab_separated_lines_in_order() {
        let text = "Fetching available models...\n\
                    gemini-3.8-flash-high\tGemini 3.8 Flash (High)\n\
                    gemini-3.8-flash-low\tGemini 3.8 Flash (Low)\n\
                    --model\tA flag\n\
                    claude-sonnet-4-6\tClaude Sonnet 4.6 (Thinking)\n";
        let list = agy_variants(text).unwrap();
        assert_eq!(
            words(&list),
            ["gemini-3.8-flash-high", "gemini-3.8-flash-low", "claude-sonnet-4-6"],
            "a word --model could not carry is left out"
        );
        assert_eq!(list[0].name, "Gemini 3.8 Flash (High)");
        assert_eq!(list[0].about, "");
        assert_eq!(agy_variants("Fetching available models...\n"), None);
        assert_eq!(agy_models(""), None);
        let lists = ModelLists { agy: agy_models(text), ..ModelLists::default() };
        assert_eq!(lists.of(AgentProvider::Agy).map(<[_]>::len), Some(2));
    }

    /// T-1326: agy lists a model once per level (`agy models`, 1.5.12, as
    /// this machine's account printed it); the page lists the model once,
    /// with the levels its variants name, lowest first, where agy first
    /// lists it. An id with no level word is a model with none.
    #[test]
    fn agys_variants_group_into_models_with_their_levels() {
        let text = "Fetching available models...\n\
                    gemini-4-neon-high\tGemini 4 Neon (High)\n\
                    gemini-4-neon-xhigh\tGemini 4 Neon (XHigh)\n\
                    gemini-4-neon-medium\tGemini 4 Neon (Medium)\n\
                    gemini-4-neon-low\tGemini 4 Neon (Low)\n\
                    gemini-4-carbon-medium\tGemini 4 Carbon (Medium)\n\
                    gemini-4-carbon-high\tGemini 4 Carbon (High)\n\
                    gemini-4-carbon-low\tGemini 4 Carbon (Low)\n\
                    gemini-pro-orchestrator\tOrchestrator (Carbon)\n\
                    claude-opus-4-6-thinking\tClaude Opus 4.6 (Thinking)\n\
                    gpt-oss-120b-medium\tGPT-OSS 120B (Medium)\n";
        let list = agy_models(text).unwrap();
        assert_eq!(
            words(&list),
            [
                "gemini-4-neon",
                "gemini-4-carbon",
                "gemini-pro-orchestrator",
                "claude-opus-4-6-thinking",
                "gpt-oss-120b"
            ]
        );
        use Effort::*;
        let levels: Vec<_> = list.iter().map(|m| (m.name.as_str(), m.levels.clone())).collect();
        assert_eq!(
            levels,
            [
                ("Gemini 4 Neon", vec![Low, Medium, High, Xhigh]),
                ("Gemini 4 Carbon", vec![Low, Medium, High]),
                ("Orchestrator (Carbon)", vec![]),
                ("Claude Opus 4.6 (Thinking)", vec![]),
                ("GPT-OSS 120B", vec![Medium]),
            ]
        );
        let agy = AgentProvider::Agy;
        assert_eq!(Effort::ring_for(agy, Some(&list[1])), [Default, Low, Medium, High]);
        assert_eq!(Effort::ring_for(agy, Some(&list[2])), [Default], "no level to name");
        assert_eq!(Effort::ring_for(agy, None), Effort::ring(agy), "a typed model: every level");
        let claude = ModelChoice { levels: vec![], ..list[0].clone() };
        assert_eq!(
            Effort::ring_for(AgentProvider::ClaudeCode, Some(&claude)),
            Effort::ring(AgentProvider::ClaudeCode)
        );
    }

    /// T-1326: an agy tier's level rides its model's id, as agy names the
    /// variant; at `Default` the word goes as saved, and a level on a word
    /// saved before the split gives way to the tier's.
    #[test]
    fn an_agy_tiers_model_carries_its_level() {
        let at = |model: &str, effort| tier("A", "x", AgentProvider::Agy, model, effort);
        assert_eq!(
            at("gemini-4-neon", Effort::High).agy_model_arg().unwrap(),
            "gemini-4-neon-high"
        );
        assert_eq!(at("gemini-4-neon", Effort::Default).agy_model_arg().unwrap(), "gemini-4-neon");
        assert_eq!(
            at("gemini-3.8-flash-low", Effort::High).agy_model_arg().unwrap(),
            "gemini-3.8-flash-high"
        );
        assert_eq!(
            at("gemini-3.8-flash-low", Effort::Default).agy_model_arg().unwrap(),
            "gemini-3.8-flash-low"
        );
        assert_eq!(at("", Effort::High).agy_model_arg(), None);
        assert_eq!(at("--yolo", Effort::High).agy_model_arg(), None, "never a flag");
    }

    #[test]
    fn agys_built_in_is_listed_and_resolves_by_id() {
        let (machine, board) = (MachineTiers::default(), Board::default());
        let book = Book::new(&machine, &board);
        assert_eq!(book.get(AGY).map(|t| t.provider), Some(AgentProvider::Agy));
        let ids: Vec<_> = book.all().into_iter().map(|t| t.id).collect();
        assert_eq!(ids, [CLAUDE, CODEX, AGY]);
        assert_eq!(book.offered().len(), 1, "and only the default is offered to an agent");
    }

    #[test]
    fn the_model_ring_keeps_a_saved_word_off_the_list() {
        let list = codex_models(CODEX_CACHE).unwrap();
        let ring = |saved: &str| model_ring(Some(&list), saved);
        let stops = |r: &[ModelStop]| r.iter().map(|s| s.model.clone()).collect::<Vec<_>>();
        assert_eq!(stops(&ring("")), ["", "gpt-6.1-sol", "gpt-6-astra"]);
        assert_eq!(stops(&ring("gpt-6-astra")), ["", "gpt-6.1-sol", "gpt-6-astra"]);
        // A hidden slug, or a typed name: its own stop after `default`,
        // kept until another is picked.
        let r = ring("gpt-reserve");
        assert_eq!(stops(&r), ["", "gpt-reserve", "gpt-6.1-sol", "gpt-6-astra"]);
        assert_eq!(r[1].kind, ModelStopKind::Saved);
        assert_eq!(step_model(&r, "", true), "gpt-reserve");
        assert_eq!(step_model(&r, "gpt-reserve", true), "gpt-6.1-sol");
        assert_eq!(step_model(&r, "gpt-6-astra", true), "", "wraps");
        assert_eq!(step_model(&r, "", false), "gpt-6-astra", "back wraps too");
        // An alias and the id it names today are different words.
        let claude = claude_models(&[CLAUDE_CATALOG]).unwrap();
        let r = model_ring(Some(&claude), "claude-opus-5-5");
        assert_eq!(r[1], ModelStop { model: "claude-opus-5-5".into(), kind: ModelStopKind::Saved });
        // No list: `default`, and the saved word.
        assert_eq!(stops(&model_ring(None, "")), [""]);
        assert_eq!(stops(&model_ring(None, "opus")), ["", "opus"]);
        assert_eq!(step_model(&model_ring(None, ""), "", true), "");
    }
}

/// T-2032: a helper's launches read its own record.
#[cfg(test)]
mod helper_tests {
    use super::*;
    use crate::board::SessionState;

    #[test]
    fn a_helper_launches_on_its_own_tier_whatever_the_tickets_is() {
        let tier = |id: &str, model: &str| Tier {
            id: id.into(),
            name: id.into(),
            model: model.into(),
            ..Tier::builtin(AgentProvider::ClaudeCode)
        };
        let mut machine = MachineTiers {
            default_tier: None,
            tiers: vec![tier("opus", "opus"), tier("fable", "fable")],
        };
        let mut board = Board::with_default_columns();
        let ticket = ulid::Ulid::new();
        board.tickets.push(
            serde_json::from_value(serde_json::json!({
                "id": ticket, "short_key": "T-1", "title": "Work", "column": "TODO",
                "order": "a0", "created_at": "", "created_by": "", "tier": "opus",
            }))
            .unwrap(),
        );
        let mut rec = SessionRecord::new(
            uuid::Uuid::new_v4(),
            SessionKind::Claude,
            ticket,
            Vec::new(),
            "/r".into(),
            SessionState::Sleeping,
        );
        rec.tier = "fable".into();
        rec.active_tier = Some((&machine.tiers[1]).into());
        assert_eq!(Book::new(&machine, &board).launch_record(&rec).id, "opus", "a primary");
        rec.role = Some("Review".into());
        assert_eq!(Book::new(&machine, &board).launch_record(&rec).model, "fable");

        // Edited to another provider, or gone: what it last ran, same id.
        machine.tiers[1].provider = AgentProvider::Codex;
        assert_eq!(
            Book::new(&machine, &board).launch_record(&rec).provider,
            AgentProvider::ClaudeCode
        );
        machine.tiers.truncate(1);
        let last = Book::new(&machine, &board).launch_record(&rec);
        assert_eq!((last.id.as_str(), last.model.as_str()), ("fable", "fable"));
    }
}
