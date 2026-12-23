//! A board laid like another (T-1532): its columns and their rules, its
//! tags, and its board settings, taken from a board open on this machine.
//! Setup's "Like another board" answer and Settings › Behaviour › Import.
//!
//! What a board's structure is, is everything `columns.toml` holds except
//! what belongs to its tickets and its people: the tickets, the counter
//! that keys them, the crown (a ticket), the sessions, Setup's own stamp
//! and anything of the team's never come along. The daemon reads the
//! source's file (`store::read_structure`) and lays it here; this module
//! touches no disk.

use serde::{Deserialize, Serialize};

use crate::board::{
    sanitize_column_description, sanitize_column_name, sanitize_environment, sanitize_tag, Board,
    Column, Tag, MAX_TAGS_PER_GROUP, TAG_COLOR_STEPS,
};
use crate::prompts::sanitize_template;
use crate::text::scrub_cells;
use crate::tier::Tier;

/// The three things an import may bring, each on by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parts {
    #[serde(default = "yes")]
    pub columns: bool,
    #[serde(default = "yes")]
    pub tags: bool,
    #[serde(default = "yes")]
    pub settings: bool,
}

fn yes() -> bool {
    true
}

impl Default for Parts {
    fn default() -> Self {
        Self { columns: true, tags: true, settings: true }
    }
}

impl Parts {
    pub fn any(self) -> bool {
        self.columns || self.tags || self.settings
    }
}

/// Setup's "Like another board" answer: the source board's repository
/// folder, as the walk of open boards found it, and what comes along.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Like {
    pub folder: String,
    #[serde(default)]
    pub parts: Parts,
    /// `digest` of the source as Setup showed it: the daemon refuses a
    /// source that has changed since (round 1, B6).
    #[serde(default)]
    pub digest: String,
}

/// How the tags land: a fresh board (Setup) takes the source's set whole,
/// so the three starter tags it was given do not linger; an existing board
/// (Settings) keeps its own and adds the source's it lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lay {
    Fresh,
    Onto,
}

/// The source of an import as read for the command that lays it: its
/// name (its folder's) and the structure. Filled by the daemon's
/// connection thread, never by a client.
#[derive(Debug, Clone)]
pub struct Source {
    pub name: String,
    pub board: Board,
}

/// What the connection thread read for an import: the source, or why not.
pub type SourceRead = Result<Source, String>;

/// The tail a refusal carries when the source changed after it was shown:
/// the TUI looks again on it.
pub const LOOK_AGAIN: &str = "look again";

/// The refusal for a source that changed between the preview and the
/// press (round 1, B6).
pub fn changed(name: &str) -> String {
    format!("{name} changed since it was shown ∙ {LOOK_AGAIN}")
}

/// A fingerprint of what an import would take from `b` with `parts` on:
/// those parts and nothing else (round 2, B6), so a ticket filed over there
/// between the preview and the press, its counter, its crown, whether its
/// starter tags were ever offered, or a part switched off is no change
/// here, and an edit to a part switched on is.
pub fn digest(b: &Board, parts: Parts) -> String {
    #[derive(Serialize)]
    struct Settings<'a> {
        agent_provider: &'a crate::board::AgentProvider,
        crown_budget: u8,
        merge_into: &'a crate::board::MergeInto,
        switches: [bool; 10],
        default_column: &'a Option<String>,
        follow_up_mode: &'a crate::board::FollowUpMode,
        prompts: &'a crate::prompts::PromptSet,
        workspace: &'a Option<crate::board::WorkspaceStrategy>,
        tiers: &'a [Tier],
        default_tier: &'a Option<String>,
    }
    #[derive(Serialize)]
    struct View<'a> {
        columns: Option<Vec<&'a crate::board::Column>>,
        tags: Option<&'a [crate::board::Tag]>,
        settings: Option<Settings<'a>>,
    }
    let view = View {
        columns: parts.columns.then(|| b.sorted_columns()),
        tags: parts.tags.then_some(b.tags.as_slice()),
        settings: parts.settings.then(|| Settings {
            agent_provider: &b.agent_provider,
            crown_budget: b.crown_budget,
            merge_into: &b.merge_into,
            switches: [
                b.crown_archives,
                b.crown_watches,
                b.crown_context,
                b.crown_cost,
                b.crown_samples,
                b.crown_proposes,
                b.reviewed_prs,
                b.mcp_tools,
                b.system_prompt,
                b.claude_md_ignored,
            ],
            default_column: &b.default_column,
            follow_up_mode: &b.follow_up_mode,
            prompts: &b.prompts,
            workspace: &b.workspace,
            tiers: &b.tiers,
            default_tier: &b.default_tier,
        }),
    };
    let json = serde_json::to_string(&view).unwrap_or_default();
    format!("{:016x}", crate::text::fnv1a(json.bytes()))
}

/// A fingerprint of everything on `b` a proposal may change: what `digest`
/// covers, and the helpers (T-2036), which no import carries. `list_board`'s
/// `setup`, and whether a plan moves the board's file at all.
pub fn setup_digest(b: &Board) -> String {
    let helpers = serde_json::to_string(&b.helpers).unwrap_or_default();
    let bytes = digest(b, Parts::default()).into_bytes().into_iter().chain([0u8]);
    format!("{:016x}", crate::text::fnv1a(bytes.chain(helpers.into_bytes())))
}

/// A ticket that would lose its column: the reason the columns stay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stranded {
    pub key: String,
    pub column: String,
}

impl Stranded {
    /// The sentence a person reads, `from` the source board's name.
    pub fn words(&self, from: &str) -> String {
        format!("{} is in {}, which {from} has no column for", self.key, self.column)
    }
}

/// What an import changed, for the status line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Laid {
    pub columns: bool,
    pub tags_added: usize,
    pub settings: bool,
}

/// The first ticket on `board`, archived ones included (a restore needs its
/// column), whose column `src` does not have.
pub fn stranded(board: &Board, src: &Board) -> Option<Stranded> {
    board
        .tickets
        .iter()
        .find(|t| src.column(&t.column).is_none())
        .map(|t| Stranded { key: t.short_key.clone(), column: t.column.clone() })
}

/// The source's tags as this board would take them: each name through the
/// tag sanitizer, a group the board has (1–10), a colour it can show, and
/// no name twice in a group. Any other is left out.
fn clean_tags(src: &Board) -> Vec<Tag> {
    let mut out: Vec<Tag> = Vec::new();
    for t in &src.tags {
        let Some(name) = sanitize_tag(&t.name) else { continue };
        if !(1..=10).contains(&t.group) || out.iter().any(|o| o.group == t.group && o.name == name)
        {
            continue;
        }
        out.push(Tag {
            name,
            group: t.group,
            color: t.color.filter(|c| *c < TAG_COLOR_STEPS),
            proposal: None,
        });
    }
    out
}

/// How many of `src`'s tags `board` would gain: the names (by group) it
/// lacks, while the group has room.
pub fn tags_added(board: &Board, src: &Board) -> usize {
    let mut probe = Board { tags: board.tags.clone(), ..Default::default() };
    add_tags(&mut probe, &clean_tags(src))
}

fn add_tags(board: &mut Board, tags: &[Tag]) -> usize {
    let mut added = 0;
    for t in tags {
        if board.tag_def(t.group, &t.name).is_some()
            || board.group_entries(t.group).len() >= MAX_TAGS_PER_GROUP
        {
            continue;
        }
        board.tags.push(t.clone());
        added += 1;
    }
    added
}

/// What laying a structure will make of `board`, judged whole before any
/// of it is kept (round 1, B4): `next` is the board as it would be, and the
/// caller writes it before it adopts it (B5). Refused, in words, when a
/// ticket would lose its column, when no column would take new tickets,
/// when a column's name is not one this board takes, when a rule is one a
/// person could not set, when an agent sentence is past its bound, or when
/// a tier's name is another tier's here (`machine` is the machine's own
/// tiers, which names share). `from` is the source's name, for the words.
/// `merge_into` is left as the board has it: the caller chooses, and its
/// road checks it.
pub fn plan(
    board: &Board,
    from: &str,
    src: &Board,
    parts: Parts,
    how: Lay,
    machine: &[Tier],
) -> Result<(Board, Laid), String> {
    let from = scrub_cells(from, false);
    let mut next = board.clone();
    let mut laid = Laid::default();
    // Column entry rules may name tags brought in by this same import.
    if parts.tags {
        let tags = clean_tags(src);
        if how == Lay::Fresh {
            let mut fresh = Board::default();
            laid.tags_added = add_tags(&mut fresh, &tags);
            next.tags = fresh.tags;
        } else {
            laid.tags_added = add_tags(&mut next, &tags);
        }
        next.tags_seeded = true;
    }
    if parts.columns {
        if src.columns.is_empty() {
            return Err(format!("{from} has no columns"));
        }
        if let Some(s) = stranded(board, src) {
            return Err(s.words(&from));
        }
        let mut columns: Vec<Column> = Vec::new();
        for c in &src.columns {
            let shown = scrub_cells(&c.name, false);
            let name = sanitize_column_name(&c.name)
                .filter(|n| *n == c.name)
                .ok_or_else(|| format!("{from}'s column {shown} has a name no board takes"))?;
            if columns.iter().any(|o| o.name == name) {
                return Err(format!("{from} has two columns called {shown}"));
            }
            let mut settings = c.settings.clone();
            settings.description =
                settings.description.as_deref().and_then(sanitize_column_description);
            settings.arrives_env = settings.arrives_env.as_deref().and_then(sanitize_environment);
            columns.push(Column { name, order: c.order.clone(), settings });
        }
        next.columns = columns;
        // A rule naming a column the source itself lacks names nothing
        // here either; every other rule is judged as a person's would be.
        next.prune_dangling_refs();
        if next.columns.iter().all(|c| c.settings.refuses_new) {
            return Err(format!("no column of {from}'s takes new tickets"));
        }
        for c in next.columns.clone() {
            next.set_column_settings(&c.name, c.settings)
                .map_err(|e| format!("{from}'s {}: {e}", c.name))?;
        }
        laid.columns = true;
    }
    if parts.settings {
        copy_settings(&mut next, src, &from, machine)?;
        laid.settings = true;
    }
    next.prune_dangling_refs();
    Ok((next, laid))
}

/// `plan`, kept: what the TUI's practice board lays, where nothing is
/// written and no machine tier is known.
pub fn lay(board: &mut Board, src: &Board, parts: Parts, how: Lay) -> Result<Laid, String> {
    let (next, laid) = plan(board, "it", src, parts, how, &[])?;
    *board = next;
    Ok(laid)
}

/// What changing `old` into `new` asks of what already stands (round 1,
/// B2): what each row's own switch does when a person turns it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Effects {
    /// The crown no longer watches: every watch ends.
    pub watches_off: bool,
    /// A column now frees the trees that stand in it.
    pub starts_freeing: bool,
    /// What a column offers to reclaim changed.
    pub offers_changed: bool,
}

pub fn effects(old: &Board, new: &Board) -> Effects {
    let was = |name: &str| old.column(name).map(|c| &c.settings);
    Effects {
        watches_off: old.crown_watches && !new.crown_watches,
        starts_freeing: new
            .columns
            .iter()
            .any(|c| c.settings.free_worktree && !was(&c.name).is_some_and(|s| s.free_worktree)),
        offers_changed: old.columns.len() != new.columns.len()
            || new
                .columns
                .iter()
                .any(|c| was(&c.name).is_none_or(|s| s.offers() != c.settings.offers())),
    }
}

/// The parts of `next` a laid structure changes, moved onto `board`: what
/// the daemon adopts once `next` is written, leaving its tickets and
/// sessions, which nothing here touched, as they stand.
pub fn adopt(board: &mut Board, next: Board) {
    board.columns = next.columns;
    board.tags = next.tags;
    board.tags_seeded = next.tags_seeded;
    board.agent_provider = next.agent_provider;
    board.crown_budget = next.crown_budget;
    board.merge_into = next.merge_into;
    board.crown_archives = next.crown_archives;
    board.crown_watches = next.crown_watches;
    board.crown_context = next.crown_context;
    board.crown_cost = next.crown_cost;
    board.crown_samples = next.crown_samples;
    board.crown_proposes = next.crown_proposes;
    board.reviewed_prs = next.reviewed_prs;
    board.mcp_tools = next.mcp_tools;
    board.claude_md_ignored = next.claude_md_ignored;
    board.system_prompt = next.system_prompt;
    board.default_column = next.default_column;
    board.follow_up_mode = next.follow_up_mode;
    board.prompts = next.prompts;
    board.tiers = next.tiers;
    board.default_tier = next.default_tier;
    board.helpers = next.helpers;
    board.setup_pending = next.setup_pending;
    board.workspace = next.workspace;
}

/// The board's own switches and words, every one `columns.toml` holds that
/// is about how the board works rather than what is on it, through the
/// bounds a person's own edit of each meets.
fn copy_settings(
    board: &mut Board,
    src: &Board,
    from: &str,
    machine: &[Tier],
) -> Result<(), String> {
    let p = &src.prompts;
    let clean = |t: &Option<String>| -> Result<Option<String>, String> {
        match t.as_deref() {
            None => Ok(None),
            Some(t) => sanitize_template(t).map_err(|e| format!("{from}'s agent sentence: {e}")),
        }
    };
    let prompts = crate::prompts::PromptSet {
        rebase: clean(&p.rebase)?,
        merged: clean(&p.merged)?,
        background_task_notice: clean(&p.background_task_notice)?,
        background_task_notice_off: p.background_task_notice_off,
        note_updated: clean(&p.note_updated)?,
        crown_wake: clean(&p.crown_wake)?,
        board_ask: clean(&p.board_ask)?,
        board_reply: clean(&p.board_reply)?,
        assistant_ask: clean(&p.assistant_ask)?,
    };
    // Tiers by id: the source's replace this board's of the same id and
    // the rest are added, so no ticket here loses the tier it names. The
    // whole set is assembled first and then judged as the catalogue it
    // makes (round 2, B4): the machine's tiers with this board's overrides
    // in their place, then the board's own, every imported tier's name
    // unique in it, as Save would have it, whatever order the source lists
    // them in.
    // One entry per id in the source, or the second would overwrite the
    // first unseen, name and all (round 3, B4).
    for (i, t) in src.tiers.iter().enumerate() {
        if src.tiers[..i].iter().any(|o| o.id == t.id) {
            return Err(format!("{from} has two tiers with one id"));
        }
    }
    let mut tiers = board.tiers.clone();
    let mut imported: Vec<String> = Vec::new();
    for t in &src.tiers {
        let mut t = t.clone();
        t.name = t.name.trim().to_string();
        t.model = t.model.trim().to_string();
        t.description = crate::tier::sanitize_description(&t.description);
        let shown = scrub_cells(&t.name, false);
        if t.id.is_empty() || t.is_builtin() {
            return Err(format!("{from}'s tier {shown} edits a built-in tier"));
        }
        crate::tier::check_model(&t.model).map_err(|e| format!("{from}'s tier {shown}: {e}"))?;
        if !crate::tier::Effort::ring(t.provider).contains(&t.effort) {
            return Err(format!("{from}'s tier {shown} has an effort its provider lacks"));
        }
        imported.push(t.id.clone());
        match tiers.iter_mut().find(|m| m.id == t.id) {
            Some(mine) => *mine = t,
            None => tiers.push(t),
        }
    }
    let catalogue: Vec<Tier> = machine
        .iter()
        .map(|m| tiers.iter().find(|b| b.id == m.id).unwrap_or(m).clone())
        .chain(tiers.iter().filter(|b| !machine.iter().any(|m| m.id == b.id)).cloned())
        .collect();
    for t in catalogue.iter().filter(|t| imported.contains(&t.id)) {
        crate::tier::check_name(&t.name, &catalogue, Some(&t.id))
            .map_err(|e| format!("{from}'s tier {}: {e}", scrub_cells(&t.name, false)))?;
    }
    let resolves = |id: &String| {
        crate::tier::is_builtin_id(id) || tiers.iter().chain(machine).any(|t| &t.id == id)
    };
    board.default_tier = src.default_tier.clone().filter(resolves);
    board.tiers = tiers;
    board.prompts = prompts;
    board.agent_provider = src.agent_provider;
    board.crown_budget = src.crown_budget;
    board.crown_archives = src.crown_archives;
    board.crown_watches = src.crown_watches;
    board.crown_context = src.crown_context;
    board.crown_cost = src.crown_cost;
    board.crown_samples = src.crown_samples;
    board.crown_proposes = src.crown_proposes;
    board.reviewed_prs = src.reviewed_prs;
    board.mcp_tools = src.mcp_tools;
    board.system_prompt = src.system_prompt;
    board.claude_md_ignored = src.claude_md_ignored;
    board.default_column = src.default_column.clone();
    board.follow_up_mode = src.follow_up_mode;
    board.workspace = src.workspace;
    Ok(())
}

/// One line on what a board holds, for a picker row: `7 columns ∙ 12 tags`.
pub fn summary(src: &Board) -> String {
    let n = |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
    format!("{} ∙ {}", n(src.columns.len(), "column", "columns"), n(src.tags.len(), "tag", "tags"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Column, Tag, Template, Ticket, WorkspaceStrategy};

    fn tag(name: &str, group: u8, color: u8) -> Tag {
        Tag { name: name.into(), group, color: Some(color), proposal: None }
    }

    /// mesimon's own board, as near as a test needs it: seven columns with
    /// rules naming each other, three tag groups, settings off the defaults.
    fn source() -> Board {
        let mut b = Board::with_default_columns();
        for (name, order) in [("BACKLOG", "Q"), ("CROWN WORK", "a")] {
            b.columns.push(Column::new(name, order));
        }
        b.tags = vec![
            tag("BUG", 1, 0),
            tag("FEATURE", 1, 4),
            tag("IMPROVEMENT", 1, 6),
            tag("RESEARCH", 2, 1),
            tag("HARNESS", 3, 2),
        ];
        b.crown_cost = true;
        b.workspace = Some(WorkspaceStrategy::Worktree);
        b.default_column = Some("BACKLOG".into());
        b.prompts.merged = Some("merged: carry on".into());
        b.next_key = 1533;
        b.crown = Some(ulid::Ulid::new());
        b
    }

    fn fresh() -> Board {
        let mut b = Board::with_default_columns();
        b.seed_starter_tags();
        b
    }

    fn ticket(key: &str, column: &str) -> Ticket {
        serde_json::from_value(serde_json::json!({
            "id": ulid::Ulid::new(),
            "short_key": key,
            "title": "a ticket",
            "column": column,
            "order": "a",
            "created_at": "@0",
        }))
        .expect("a ticket")
    }

    #[test]
    fn a_fresh_board_takes_the_whole_structure_and_nothing_of_its_tickets() {
        let src = source();
        let mut b = fresh();
        let laid = lay(&mut b, &src, Parts::default(), Lay::Fresh).expect("no tickets here");
        assert_eq!(laid, Laid { columns: true, tags_added: 5, settings: true });
        assert_eq!(b.columns, src.columns);
        assert_eq!(b.tags, src.tags, "the starter tags give way to the source's set");
        assert!(b.crown_cost);
        assert_eq!(b.workspace, Some(WorkspaceStrategy::Worktree));
        assert_eq!(b.default_column.as_deref(), Some("BACKLOG"));
        assert_eq!(b.prompts, src.prompts);
        assert_eq!(b.next_key, 0, "the counter is this board's");
        assert_eq!(b.crown, None, "the crown is a ticket over there");
        assert!(b.tickets.is_empty());
    }

    #[test]
    fn a_ticket_that_would_lose_its_column_keeps_every_column() {
        let src = source();
        let mut b = Template::PullRequests.columns("PR").into_iter().fold(
            Board::default(),
            |mut b, (name, settings)| {
                let order = crate::fracindex::between(
                    b.columns.last().map(|c| c.order.as_str()).unwrap_or(""),
                    "",
                );
                b.columns.push(Column { name, order, settings });
                b
            },
        );
        b.tickets.push(ticket("T-1", "TODO"));
        b.tickets.push(ticket("T-2", "PR OPEN"));
        let before = b.clone();
        let err = plan(&b, "mesimon", &src, Parts::default(), Lay::Onto, &[]).unwrap_err();
        assert_eq!(err, "T-2 is in PR OPEN, which mesimon has no column for");
        assert!(lay(&mut b, &src, Parts::default(), Lay::Onto).is_err());
        assert_eq!(b.columns, before.columns, "nothing changed");
        assert_eq!(b.tags, before.tags);
        // Columns off, the rest comes along.
        let laid = lay(&mut b, &src, Parts { columns: false, ..Parts::default() }, Lay::Onto)
            .expect("tags and settings need no column");
        assert!(!laid.columns && laid.settings);
        assert_eq!(b.columns, before.columns);
    }

    #[test]
    fn tags_onto_a_board_keep_its_own_and_add_what_it_lacks() {
        let src = source();
        let mut b = fresh();
        b.tags.push(tag("P1", 2, 9));
        let bug = b.tag_def(1, "BUG").cloned().unwrap();
        assert_eq!(tags_added(&b, &src), 3, "BUG and FEATURE are here already");
        let laid =
            lay(&mut b, &src, Parts { columns: false, settings: false, tags: true }, Lay::Onto)
                .unwrap();
        assert_eq!(laid.tags_added, 3);
        assert_eq!(b.tag_def(1, "BUG"), Some(&bug), "kept its own colour");
        assert!(b.tag_def(1, "CHANGE").is_some() && b.tag_def(2, "P1").is_some());
        assert!(b.tag_def(2, "RESEARCH").is_some() && b.tag_def(3, "HARNESS").is_some());
    }

    #[test]
    fn a_full_group_takes_no_more() {
        let src = source();
        let mut b = Board {
            tags: (0..MAX_TAGS_PER_GROUP).map(|i| tag(&format!("T{i}"), 1, 0)).collect(),
            ..Board::default()
        };
        let laid =
            lay(&mut b, &src, Parts { columns: false, settings: false, tags: true }, Lay::Onto)
                .unwrap();
        assert_eq!(laid.tags_added, 2, "groups 2 and 3 only");
        assert_eq!(b.group_entries(1).len(), MAX_TAGS_PER_GROUP);
    }

    #[test]
    fn settings_without_columns_clear_a_default_column_this_board_lacks() {
        let src = source();
        let mut b = fresh();
        lay(&mut b, &src, Parts { columns: false, tags: false, settings: true }, Lay::Onto)
            .unwrap();
        assert_eq!(b.default_column, None, "BACKLOG is not a column here");
    }

    #[test]
    fn copied_moves_name_only_columns_that_came_along() {
        let mut src = source();
        // A rule naming a column the source itself lacks (a hand-edited
        // file) is not carried over to name nothing here.
        src.columns[0].settings.on_done = Some("GONE".into());
        let mut b = fresh();
        lay(&mut b, &src, Parts::default(), Lay::Fresh).unwrap();
        assert_eq!(b.columns[0].settings.on_done, None);
        assert!(b.prune_dangling_refs().is_empty());
    }

    #[test]
    fn tiers_merge_by_id() {
        use crate::tier::Tier;
        let mut src = source();
        let mk = |id: &str, name: &str| Tier {
            id: id.into(),
            name: name.into(),
            provider: Default::default(),
            model: String::new(),
            effort: Default::default(),
            description: String::new(),
        };
        src.tiers = vec![mk("a", "fast"), mk("b", "deep")];
        src.default_tier = Some("b".into());
        let mut b = fresh();
        b.tiers = vec![mk("a", "mine"), mk("c", "kept")];
        lay(&mut b, &src, Parts { columns: false, tags: false, settings: true }, Lay::Onto)
            .unwrap();
        let names: Vec<_> = b.tiers.iter().map(|t| (t.id.as_str(), t.name.as_str())).collect();
        assert_eq!(names, [("a", "fast"), ("c", "kept"), ("b", "deep")]);
        assert_eq!(b.default_tier.as_deref(), Some("b"));
    }

    /// B4 (round 1): a source no column of which takes new tickets would
    /// leave `o` nowhere to file one.
    #[test]
    fn a_source_with_no_filing_column_is_refused() {
        let mut src = source();
        for c in &mut src.columns {
            c.settings.refuses_new = true;
        }
        let mut b = fresh();
        assert!(lay(&mut b, &src, Parts::default(), Lay::Fresh).is_err());
    }

    /// B4: the source's words cross the same sanitizers a person's do.
    #[test]
    fn the_sources_words_are_sanitized() {
        let mut src = source();
        src.columns[0].settings.description = Some("do\u{1b}[2J this".into());
        src.tags.push(tag("BAD\u{1b}]52;c;x\u{7}", 2, 0));
        let mut b = fresh();
        let laid = lay(&mut b, &src, Parts::default(), Lay::Fresh)
            .expect("words are cleaned, not refused");
        assert!(laid.columns && laid.settings);
        let first = b.column(&src.columns[0].name).expect("the column came");
        let words = first.settings.description.as_deref().expect("its description survived");
        assert!(!words.contains('\u{1b}') && words.contains("this"), "{words:?}");
        let bad = b
            .tags
            .iter()
            .find(|t| t.group == 2 && t.name.starts_with("BAD"))
            .expect("the tag came");
        assert!(!bad.name.contains('\u{1b}') && !bad.name.contains('\u{7}'), "{:?}", bad.name);
        assert!(b.tag_def(2, "RESEARCH").is_some(), "its neighbours too");
    }

    /// B4: a column's name is its identity, so one the column sanitizer
    /// would change, or one twice, is refused rather than renamed.
    #[test]
    fn a_column_name_no_board_takes_is_refused() {
        let mut src = source();
        src.columns[1].name = "RE\u{1b}[2JVIEW".into();
        let err = plan(&fresh(), "mesimon", &src, Parts::default(), Lay::Fresh, &[]).unwrap_err();
        assert!(err.contains("has a name no board takes") && !err.contains('\u{1b}'), "{err}");
        let mut twice = source();
        twice.columns[1].name = twice.columns[0].name.clone();
        let err = plan(&fresh(), "mesimon", &twice, Parts::default(), Lay::Fresh, &[]).unwrap_err();
        assert!(err.contains("two columns called"), "{err}");
    }

    /// B4: a tier whose name another tier here already has, under another
    /// id, is refused rather than made ambiguous.
    #[test]
    fn a_tier_name_taken_here_is_refused() {
        use crate::tier::Tier;
        let mk = |id: &str, name: &str| Tier {
            id: id.into(),
            name: name.into(),
            provider: Default::default(),
            model: String::new(),
            effort: Default::default(),
            description: String::new(),
        };
        let mut src = source();
        src.tiers = vec![mk("01SRC", "fast")];
        let mut b = fresh();
        b.tiers = vec![mk("01MINE", "fast")];
        let parts = Parts { columns: false, tags: false, settings: true };
        assert!(lay(&mut b, &src, parts, Lay::Onto).is_err());
    }

    /// B6 (round 1): the digest moves with what an import takes and not
    /// with what it leaves: a ticket filed over there, its counter, its
    /// crown.
    #[test]
    fn the_digest_follows_what_an_import_takes() {
        let src = source();
        let d = digest(&src, Parts::default());
        let mut busier = src.clone();
        busier.next_key += 40;
        busier.crown = Some(ulid::Ulid::new());
        busier.tickets.push(ticket("T-9", "TODO"));
        assert_eq!(digest(&busier, Parts::default()), d);
        let mut turned = src.clone();
        turned.crown_budget += 1;
        assert_ne!(digest(&turned, Parts::default()), d);
        let mut renamed = src;
        renamed.tags[0].name = "DEFECT".into();
        assert_ne!(digest(&renamed, Parts::default()), d);
    }

    /// B2 (round 1): what a change asks of what already stands.
    #[test]
    fn effects_name_what_a_change_turns_off_and_on() {
        let old = source();
        assert_eq!(effects(&old, &old), Effects::default());
        let mut new = old.clone();
        new.crown_watches = false;
        assert!(effects(&old, &new).watches_off);
        let done = new.columns.iter().position(|c| c.name == "DONE").unwrap();
        let mut freeing = old.clone();
        freeing.columns[done].settings.free_worktree = false;
        let fx = effects(&freeing, &old);
        assert!(fx.starts_freeing && !effects(&old, &freeing).starts_freeing);
    }

    /// T-2036: the board takes a saved structure's helpers with the rest, or
    /// its next save writes the old ones back over the file.
    #[test]
    fn adopt_takes_the_helpers() {
        let mut b = source();
        let mut next = b.clone();
        next.helpers = vec![crate::helper::HelperDef {
            id: "h1".into(),
            name: "reviewer".into(),
            text: "Read the diff.".into(),
        }];
        let helpers = next.helpers.clone();
        adopt(&mut b, next);
        assert_eq!(b.helpers, helpers);
    }

    /// Round 2, B4: two tiers trading names is a valid board in whichever
    /// order the source lists them; a name a third tier here keeps is not.
    #[test]
    fn tiers_trading_names_import_in_either_order() {
        use crate::tier::Tier;
        let mk = |id: &str, name: &str| Tier {
            id: id.into(),
            name: name.into(),
            provider: Default::default(),
            model: String::new(),
            effort: Default::default(),
            description: String::new(),
        };
        let settings = Parts { columns: false, tags: false, settings: true };
        for order in [[("01A", "deep"), ("01B", "fast")], [("01B", "fast"), ("01A", "deep")]] {
            let mut src = source();
            src.tiers = order.iter().map(|(id, name)| mk(id, name)).collect();
            let mut b = fresh();
            b.tiers = vec![mk("01A", "fast"), mk("01B", "deep")];
            let (next, _) = plan(&b, "mesimon", &src, settings, Lay::Onto, &[]).expect("a swap");
            let names: Vec<_> =
                next.tiers.iter().map(|t| (t.id.as_str(), t.name.as_str())).collect();
            assert_eq!(names, [("01A", "deep"), ("01B", "fast")], "{order:?}");
        }
        // The same swap against the machine's tiers, overridden here.
        let mut src = source();
        src.tiers = vec![mk("01A", "deep"), mk("01B", "fast")];
        let machine = [mk("01A", "fast"), mk("01B", "deep")];
        assert!(plan(&fresh(), "mesimon", &src, settings, Lay::Onto, &machine).is_ok());
        // A genuine collision: a machine tier nobody overrides keeps "fast".
        let machine = [mk("01C", "fast")];
        assert!(plan(&fresh(), "mesimon", &src, settings, Lay::Onto, &machine).is_err());
    }

    /// Round 3, B4: two source tiers under one id are refused, though the
    /// second's name is fine and would have hidden the first's.
    #[test]
    fn a_source_with_two_tiers_under_one_id_is_refused() {
        use crate::tier::Tier;
        let mk = |name: &str| Tier {
            id: "01DUP".into(),
            name: name.into(),
            provider: Default::default(),
            model: String::new(),
            effort: Default::default(),
            description: String::new(),
        };
        let mut src = source();
        src.tiers = vec![mk("not a name!"), mk("fine")];
        let settings = Parts { columns: false, tags: false, settings: true };
        let err = plan(&fresh(), "mesimon", &src, settings, Lay::Onto, &[]).unwrap_err();
        assert!(err.contains("two tiers with one id"), "{err}");
    }

    #[test]
    fn imported_columns_can_block_an_imported_tag() {
        let mut src = source();
        src.register_tag(8, "Verify").unwrap();
        let tag = crate::board::TagRef { group: 8, name: "Verify".into() };
        src.columns[0].settings.blocked_tags.push(tag.clone());
        let parts = Parts { columns: true, tags: true, settings: false };
        let (next, _) = plan(&fresh(), "source", &src, parts, Lay::Fresh, &[]).unwrap();
        assert_eq!(next.columns[0].settings.blocked_tags, [tag]);
        let columns_only = Parts { tags: false, ..parts };
        assert!(plan(&fresh(), "source", &src, columns_only, Lay::Fresh, &[]).is_err());
    }

    /// Round 2, B6: the digest covers the parts switched on and no others.
    #[test]
    fn the_digest_covers_only_the_parts_switched_on() {
        let src = source();
        let tags_only = Parts { columns: false, tags: true, settings: false };
        let mut edited = src.clone();
        edited.crown_budget += 1;
        edited.columns[0].settings.collapsed = !edited.columns[0].settings.collapsed;
        edited.tags_seeded = !edited.tags_seeded;
        assert_eq!(digest(&edited, tags_only), digest(&src, tags_only), "unselected parts");
        assert_ne!(digest(&edited, Parts::default()), digest(&src, Parts::default()));
        edited.tags[0].color = Some(9);
        assert_ne!(digest(&edited, tags_only), digest(&src, tags_only), "a selected part");
    }

    #[test]
    fn the_summary_counts_columns_and_tags() {
        assert_eq!(summary(&source()), "6 columns ∙ 5 tags");
        let mut one = Board::default();
        one.columns.push(Column::new("A", "a"));
        one.tags.push(tag("X", 1, 0));
        assert_eq!(summary(&one), "1 column ∙ 1 tag");
    }
}
