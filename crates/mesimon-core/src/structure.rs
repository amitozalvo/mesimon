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

use crate::board::{Board, MAX_TAGS_PER_GROUP};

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
}

/// How the tags land: a fresh board (Setup) takes the source's set whole,
/// so the three starter tags it was given do not linger; an existing board
/// (Settings) keeps its own and adds the source's it lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lay {
    Fresh,
    Onto,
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

/// How many of `src`'s tags `board` would gain: the names (by group) it
/// lacks, while the group has room.
pub fn tags_added(board: &Board, src: &Board) -> usize {
    let mut probe = Board { tags: board.tags.clone(), ..Default::default() };
    add_tags(&mut probe, src)
}

fn add_tags(board: &mut Board, src: &Board) -> usize {
    let mut added = 0;
    for t in &src.tags {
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

/// Lay `src`'s structure on `board`. Columns are refused while a ticket
/// would lose its column, and nothing changes then. `merge_into` is left to
/// the caller, whose road keeps the forge's state in step with it; every
/// other setting is copied here. A move, a default column or a filing rule
/// that names a column the board no longer has is cleared afterwards.
pub fn lay(board: &mut Board, src: &Board, parts: Parts, how: Lay) -> Result<Laid, Stranded> {
    if parts.columns {
        if let Some(s) = stranded(board, src) {
            return Err(s);
        }
    }
    let mut laid = Laid::default();
    if parts.columns && !src.columns.is_empty() {
        board.columns = src.columns.clone();
        laid.columns = true;
    }
    if parts.tags {
        if how == Lay::Fresh {
            laid.tags_added = src.tags.len();
            board.tags = src.tags.clone();
        } else {
            laid.tags_added = add_tags(board, src);
        }
        board.tags_seeded = true;
    }
    if parts.settings {
        copy_settings(board, src);
        laid.settings = true;
    }
    board.prune_dangling_refs();
    Ok(laid)
}

/// The board's own switches and words, every one `columns.toml` holds that
/// is about how the board works rather than what is on it.
fn copy_settings(board: &mut Board, src: &Board) {
    board.agent_provider = src.agent_provider;
    board.crown_budget = src.crown_budget;
    board.crown_mode = src.crown_mode;
    board.crown_archives = src.crown_archives;
    board.crown_watches = src.crown_watches;
    board.crown_context = src.crown_context;
    board.crown_cost = src.crown_cost;
    board.crown_samples = src.crown_samples;
    board.reviewed_prs = src.reviewed_prs;
    board.mcp_tools = src.mcp_tools;
    board.system_prompt = src.system_prompt;
    board.claude_md_ignored = src.claude_md_ignored;
    board.default_column = src.default_column.clone();
    board.follow_up_mode = src.follow_up_mode;
    board.prompts = src.prompts.clone();
    board.workspace = src.workspace;
    // Tiers by id: the source's replace this board's of the same id and
    // the rest are added, so no ticket here loses the tier it names.
    for t in &src.tiers {
        match board.tiers.iter_mut().find(|m| m.id == t.id) {
            Some(mine) => *mine = t.clone(),
            None => board.tiers.push(t.clone()),
        }
    }
    board.default_tier = src.default_tier.clone();
}

/// One line on what a board holds, for a picker row: `7 columns ∙ 12 tags`.
pub fn summary(src: &Board) -> String {
    let n = |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
    format!("{} ∙ {}", n(src.columns.len(), "column", "columns"), n(src.tags.len(), "tag", "tags"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Column, CrownMode, Tag, Template, Ticket, WorkspaceStrategy};

    fn tag(name: &str, group: u8, color: u8) -> Tag {
        Tag { name: name.into(), group, color: Some(color) }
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
        b.crown_mode = CrownMode::Supervised;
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
        assert_eq!(b.crown_mode, CrownMode::Supervised);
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
        let err = lay(&mut b, &src, Parts::default(), Lay::Onto).unwrap_err();
        assert_eq!(err.words("mesimon"), "T-2 is in PR OPEN, which mesimon has no column for");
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
        let mut b = Board::default();
        b.tags = (0..MAX_TAGS_PER_GROUP).map(|i| tag(&format!("T{i}"), 1, 0)).collect();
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
        assert_eq!(b.crown_mode, CrownMode::Supervised);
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

    #[test]
    fn the_summary_counts_columns_and_tags() {
        assert_eq!(summary(&source()), "6 columns ∙ 5 tags");
        let mut one = Board::default();
        one.columns.push(Column::new("A", "a"));
        one.tags.push(tag("X", 1, 0));
        assert_eq!(summary(&one), "1 column ∙ 1 tag");
    }
}
