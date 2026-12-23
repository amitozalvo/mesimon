//! R1 (the planner and the reader of the crown's shapes), R2 (derived
//! status) and R3 (impact words) of T-1573's plan, with the edge cases each
//! owns named on its test.

use super::*;
use crate::board::{
    AgentTools, ColumnOffers, ColumnWidth, Ticket, WorkspaceStrategy, COLUMN_DESCRIPTION_MAX_BYTES,
};
use crate::crowndoc::{disk_rev, with_final_newline};
use crate::person_hand::{self, AskSpec, AskState, ForgeTarget, HandResponse, OpenHand};
use serde_json::json;

const CODER: &str = "01CODER";
const SCOUT: &str = "01SCOUT";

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

fn ticket(key: &str, column: &str) -> Ticket {
    serde_json::from_value(json!({
        "id": ulid::Ulid::new(),
        "short_key": key,
        "title": "a ticket",
        "column": column,
        "order": "a",
        "created_at": "@0",
    }))
    .expect("a ticket")
}

/// A file as the daemon's loader reports it: the rev of its bytes on disk,
/// its text with the final newline off.
fn doc_of(text: &str) -> Doc<'_> {
    if text.is_empty() {
        return Doc::default();
    }
    // The loader takes one final newline off the bytes it hashed.
    let disk = format!("{text}\n");
    Doc { rev: Some(disk_rev(disk.as_bytes(), disk.len() as u64)), bytes: disk.len() as u64, text }
}

fn stamp(text: &str) -> String {
    doc_of(text).rev.map_or("absent".into(), rev_stamp)
}

/// The template board (TODO, IN PROGRESS, REVIEW, DONE), a machine tier
/// `coder`, a board tier `scout`, and both documents.
struct Fx {
    board: Board,
    machine: MachineTiers,
    global: String,
    doc: String,
    minted: std::cell::Cell<u32>,
}

impl Fx {
    fn new() -> Self {
        let mut board = Board::with_default_columns();
        board.tiers = vec![tier(SCOUT, "scout", AgentProvider::ClaudeCode, "haiku", Effort::Low)];
        let machine = MachineTiers {
            default_tier: None,
            tiers: vec![tier(CODER, "coder", AgentProvider::ClaudeCode, "opus", Effort::Xhigh)],
        };
        Fx { board, machine, global: String::new(), doc: String::new(), minted: 0.into() }
    }

    fn world(&self) -> World<'_> {
        World {
            board: &self.board,
            machine: &self.machine,
            global: doc_of(&self.global),
            doc: doc_of(&self.doc),
        }
    }

    fn build(&self, changes: Value) -> Result<Built, String> {
        let mut mint = || {
            self.minted.set(self.minted.get() + 1);
            format!("01MINTED{:018}", self.minted.get())
        };
        let input = Input {
            reason: "Set up a QA lane before DONE",
            why: "Finished work reaches DONE unverified.",
            changes: changes.as_array().expect("a list of changes"),
        };
        build(input, &self.world(), &mut mint)
    }

    fn proposal(&self, changes: Value) -> Proposal {
        self.build(changes).expect("a proposal").proposal
    }

    fn refusal(&self, changes: Value) -> String {
        self.build(changes).expect_err("a refusal")
    }

    fn all(&self, p: &Proposal) -> Plan {
        plan(p, &vec![true; p.changes.len()], &self.world())
    }

    fn statuses(&self, p: &Proposal) -> Vec<Status> {
        (0..p.changes.len()).map(|i| status(p, i, &self.world())).collect()
    }

    /// What the daemon's writes leave behind: the candidate becomes the
    /// board, each document its new text as the loader would read it back.
    fn land(&mut self, plan: &Plan) {
        self.board = plan.board.clone();
        self.machine = plan.machine.clone();
        for d in &plan.docs {
            let text = d.text.strip_suffix('\n').unwrap_or(&d.text).to_string();
            match d.scope {
                CrownScope::Board => self.doc = text,
                CrownScope::Global => self.global = text,
            }
        }
    }

    fn settings(&self, column: &str) -> ColumnSettings {
        self.board.column(column).expect("the column").settings.clone()
    }

    fn set(&mut self, column: &str, edit: impl FnOnce(&mut ColumnSettings)) {
        let mut s = self.settings(column);
        edit(&mut s);
        self.board.set_column_settings(column, s).expect("a person's own edit");
    }
}

fn lines(p: &Proposal) -> Vec<String> {
    (0..p.changes.len()).map(|i| line(p, i)).collect()
}

fn keep_but(p: &Proposal, skip: &[usize]) -> Vec<bool> {
    (0..p.changes.len()).map(|i| !skip.contains(&i)).collect()
}

/// The QA lane of the proposal's frames, and then some: twelve changes over
/// every kind of target.
fn lane() -> Value {
    json!([
        { "column": "QA", "add": { "after": "REVIEW" },
          "set": { "description": "a second read", "requires_merge": true } },
        { "column": "REVIEW", "set": { "on_merged": "QA", "train": "rebase" } },
        { "tier": { "name": "verifier", "provider": "codex", "model": "gpt-6.2-astra",
                    "effort": "high", "description": "cold reads" }, "scope": "board" },
        { "default_tier": "verifier", "scope": "board" },
        { "tier": "coder", "scope": "machine", "set": { "model": "opus-next", "effort": "max" } },
        { "tier": "scout", "scope": "board", "remove": true },
        { "crown_doc": "board", "text": "# Board\n- verify before DONE\n", "base": "absent" },
        { "column": "DONE", "rename": "SHIPPED" },
    ])
}

// ------------------------------------------------------------------- R1

#[test]
fn a_column_item_flattens_to_one_change_per_setting_in_the_dialogs_order() {
    let fx = Fx::new();
    let p = fx.proposal(json!([{
        "column": "QA", "add": { "after": "REVIEW" }, "why": "a second read",
        "set": { "on_merged": "DONE", "requires_merge": true, "description": "what a second agent checks" },
    }]));
    assert_eq!(
        lines(&p),
        [
            "column QA after REVIEW",
            "QA description what a second agent checks",
            "QA requires_merge on",
            "QA on_merged DONE",
        ]
    );
    assert!(
        matches!(&p.changes[0].op, Op::NewColumn { after: Some(ColRef::Name(n)), .. } if n == "REVIEW")
    );
    assert!(matches!(&p.changes[2].op, Op::Setting { col: ColRef::Made(0), .. }));
    assert!(matches!(
        &p.changes[3].op,
        Op::Target { col: ColRef::Made(0), to: Some(ColRef::Name(n)), .. } if n == "DONE"
    ));
    assert!(
        p.changes.iter().all(|c| c.why == "a second read"),
        "each change carries the crown's why"
    );
    assert_eq!(p.reason, "Set up a QA lane before DONE");
}

#[test]
fn every_kind_of_change_plans_to_the_board_a_persons_own_commands_make() {
    let mut fx = Fx::new();
    let mut picked = ticket("T-41", "TODO");
    picked.tier = Some(SCOUT.into());
    let (picked_id, done) = (picked.id, ticket("T-7", "DONE"));
    let done_id = done.id;
    fx.board.tickets = vec![picked, done];
    let p = fx.proposal(lane());
    assert_eq!(p.changes.len(), MAX_CHANGES, "{:#?}", lines(&p));
    let plan = fx.all(&p);
    assert!(plan.verdicts.iter().all(|v| *v == Verdict::Apply), "{:?}", plan.verdicts);
    assert!(plan.stands());

    let minted = match &p.changes[5].op {
        Op::NewTier { tier, .. } => tier.clone(),
        op => panic!("change 6 is the new tier: {op:?}"),
    };
    let mut want = fx.board.clone();
    want.add_column("QA".into(), Some("REVIEW")).unwrap();
    let qa = ColumnSettings {
        description: Some("a second read".into()),
        requires_merge: true,
        ..ColumnSettings::default()
    };
    want.set_column_settings("QA", qa).unwrap();
    let mut review = fx.settings("REVIEW");
    review.on_merged = Some("QA".into());
    review.train = TrainReach::Rebase;
    want.set_column_settings("REVIEW", review).unwrap();
    want.rename_column("DONE", "SHIPPED").unwrap();
    assert_eq!(plan.board.columns, want.columns);

    assert_eq!(plan.board.tiers, vec![minted.clone()], "scout gone, verifier under its minted id");
    assert_eq!(plan.board.default_tier.as_deref(), Some(minted.id.as_str()));
    let coder = &plan.machine.tiers[0];
    assert_eq!((coder.model.as_str(), coder.effort), ("opus-next", Effort::Max));
    assert!(plan.writes_machine(&fx.world()));
    assert_eq!(
        plan.docs,
        vec![DocWrite {
            verbatim: false,
            scope: CrownScope::Board,
            text: "# Board\n- verify before DONE\n".into(),
            expected: None
        }]
    );
    // A ticket that picked the removed tier reads the default again, and the
    // renamed column's ticket follows the name: both files are the daemon's
    // to save.
    let after = |id| plan.board.tickets.iter().find(|t| t.id == id).unwrap();
    assert_eq!(after(picked_id).tier, None);
    assert_eq!(after(done_id).column, "SHIPPED");
    let mut files = vec![picked_id, done_id];
    files.sort_unstable();
    assert_eq!(plan.tickets, files);
    assert_eq!(tier_users(&fx.board, SCOUT), ["T-41"]);
}

#[test]
fn a_tier_the_tui_could_not_have_made_is_refused_in_save_tiers_words_e9() {
    let fx = Fx::new();
    let new = |fields: Value| fx.refusal(json!([{ "tier": fields, "scope": "board" }]));
    assert_eq!(
        new(json!({ "name": "Coder", "provider": "codex" })),
        "change 1: there is already a tier called Coder"
    );
    assert_eq!(
        new(json!({ "name": "claude", "provider": "codex" })),
        "change 1: claude is a built-in tier"
    );
    assert_eq!(
        new(json!({ "name": "bad name!", "provider": "codex" })),
        "change 1: a tier name is letters, digits, - and _"
    );
    assert_eq!(
        new(json!({ "name": "x", "provider": "codex", "model": "-m" })),
        "change 1: a model name cannot start with -"
    );
    assert_eq!(
        new(json!({ "name": "x", "provider": "claude_code", "effort": "ultra" })),
        "change 1: Claude Code has no ultra effort"
    );
    assert_eq!(
        new(json!({ "name": "x", "provider": "codex", "effort": "turbo" })),
        "change 1: no effort called turbo"
    );
    assert_eq!(
        new(json!({ "name": "x", "provider": "gpt" })),
        "change 1: provider is claude_code, codex or agy"
    );
    // An edit is held to the same checks.
    assert_eq!(
        fx.refusal(json!([{ "tier": "coder", "scope": "machine", "set": { "name": "scout" } }])),
        "change 1: there is already a tier called scout"
    );
    assert_eq!(
        fx.refusal(json!([{ "tier": "coder", "scope": "machine", "set": { "effort": "ultra" } }])),
        "change 1: Claude Code has no ultra effort"
    );
    assert_eq!(
        fx.refusal(json!([{ "tier": "nobody", "scope": "machine", "set": { "model": "x" } }])),
        "change 1: no tier nobody on this machine"
    );
}

#[test]
fn a_proposal_never_changes_an_existing_tiers_provider_d15_e44() {
    let fx = Fx::new();
    let refused = fx
        .refusal(json!([{ "tier": "coder", "scope": "machine", "set": { "provider": "codex" } }]));
    assert_eq!(refused, format!("change 1: {PROVIDER_FIXED}"));
    // And the type has no way to say it: a stored proposal cannot carry one.
    assert_eq!(TierField::ALL.map(TierField::key), ["name", "model", "effort", "description"]);
    let stored = json!({ "op": "tier_field", "scope": "machine", "id": CODER, "field": "provider", "value": "codex" });
    assert!(serde_json::from_value::<Op>(stored).is_err());
}

#[test]
fn only_an_empty_column_is_removed_and_nothing_moves_its_tickets_d7_e13() {
    let mut fx = Fx::new();
    fx.board.add_column("QA".into(), None).unwrap();
    fx.board.tickets = vec![ticket("T-1", "REVIEW")];
    assert_eq!(
        fx.refusal(json!([{ "column": "REVIEW", "remove": true }])),
        "change 1: move its ticket first"
    );
    let p = fx.proposal(json!([{ "column": "QA", "remove": true }]));
    assert_eq!(fx.statuses(&p), [Status::Open]);
    // A ticket arrives after the crown proposed: held, never moved.
    fx.board.tickets.push(ticket("T-2", "QA"));
    assert_eq!(fx.statuses(&p), [Status::Held("move its ticket first".into())]);
    fx.board.tickets.push(ticket("T-3", "QA"));
    assert_eq!(fx.statuses(&p), [Status::Held("move its 2 tickets first".into())]);
    let plan = fx.all(&p);
    assert!(!plan.stands());
    assert!(
        plan.board.column("QA").is_some() && plan.board.tickets.iter().all(|t| t.column != "TODO")
    );
    // The person removes it themselves: nothing left to do.
    fx.board.tickets.retain(|t| t.column != "QA");
    fx.board.delete_column("QA").unwrap();
    assert_eq!(fx.statuses(&p), [Status::AlreadySo]);
}

#[test]
fn the_last_column_and_the_last_column_that_takes_tickets_stay_e14() {
    let mut one = Fx::new();
    one.board.columns.retain(|c| c.name == "TODO");
    assert_eq!(
        one.refusal(json!([{ "column": "TODO", "remove": true }])),
        "change 1: the last column stays"
    );

    let mut fx = Fx::new();
    fx.set("DONE", |s| s.refuses_new = true);
    let last = "new tickets: the board's last column that takes them";
    assert_eq!(
        fx.refusal(json!([{ "column": "TODO", "remove": true }])),
        format!("change 1: {last}")
    );
    assert_eq!(
        fx.refusal(json!([{ "column": "TODO", "set": { "refuses_new": true } }])),
        format!("change 1: {last}")
    );
}

#[test]
fn a_rename_onto_a_name_the_board_has_is_refused_whatever_its_case_e15() {
    let fx = Fx::new();
    assert_eq!(
        fx.refusal(json!([{ "column": "REVIEW", "rename": "todo" }])),
        "change 1: a column named todo already exists"
    );
    assert_eq!(
        fx.refusal(json!([{ "column": "todo", "add": {} }])),
        "change 1: a column named todo already exists"
    );
    let long = "x".repeat(COLUMN_NAME_MAX_BYTES + 1);
    assert_eq!(
        fx.refusal(json!([{ "column": "REVIEW", "rename": long }])),
        "change 1: a column name is one line of at most 24 bytes"
    );
}

#[test]
fn what_leans_on_a_skipped_new_column_needs_it_e16() {
    let fx = Fx::new();
    let p = fx.proposal(json!([
        { "column": "QA", "add": { "after": "REVIEW" }, "set": { "requires_merge": true } },
        { "column": "REVIEW", "set": { "on_merged": "QA", "train": "rebase" } },
    ]));
    assert_eq!(
        lines(&p),
        [
            "column QA after REVIEW",
            "QA requires_merge on",
            "REVIEW on_merged QA",
            "REVIEW train rebase"
        ]
    );
    assert_eq!((parents(&p, 1), parents(&p, 2), parents(&p, 3)), (vec![0], vec![0], vec![]));
    let plan = plan(&p, &keep_but(&p, &[0]), &fx.world());
    assert_eq!(
        plan.verdicts,
        [Verdict::Skipped, Verdict::Needs(0), Verdict::Needs(0), Verdict::Apply]
    );
    assert!(plan.stands(), "a change that needs a skipped one is skipped with it");
    assert!(plan.board.column("QA").is_none());
    assert_eq!(plan.board.column("REVIEW").unwrap().settings.on_merged.as_deref(), Some("DONE"));
}

#[test]
fn a_rule_that_sends_a_columns_tickets_to_itself_is_refused_e17() {
    let fx = Fx::new();
    assert_eq!(
        fx.refusal(json!([{ "column": "REVIEW", "set": { "on_done": "REVIEW" } }])),
        "change 1: when done: a column cannot move a ticket to itself"
    );
    assert_eq!(
        fx.refusal(json!([{ "column": "REVIEW", "set": { "on_done": "NOWHERE" } }])),
        "change 1: no such column: NOWHERE"
    );
    assert_eq!(
        fx.refusal(json!([{ "column": "TODO", "set": { "arrives_on": "deployed" } }])),
        "change 1: deployed to: name the environment"
    );
}

#[test]
fn a_proposal_holds_twelve_changes_and_a_bounded_body_e29() {
    let fx = Fx::new();
    let thirteen = json!([{ "column": "TODO", "set": {
        "description": "d", "collapsed": true, "width": "l", "workspace": "worktree",
        "arrives_on": "merged", "requires_merge": true, "requires_pipeline": true,
        "requires_ticked": true, "free_worktree": true, "offers": "sleep", "train": "merge",
        "claude_mode": "plan", "sleep_after_minutes": 30,
    } }]);
    assert_eq!(fx.refusal(thirteen), "13 changes; a proposal holds at most 12");
    let why = "w".repeat(MAX_BODY_BYTES);
    let input = Input {
        reason: "r",
        why: &why,
        changes: &[json!({ "column": "TODO", "set": { "train": "merge" } })],
    };
    let refused = build(input, &fx.world(), &mut String::new).unwrap_err();
    assert!(refused.ends_with(&format!("bytes; the limit is {MAX_BODY_BYTES}")), "{refused}");
    let blank = Input { reason: " \n", why: "", changes: input.changes };
    assert_eq!(
        build(blank, &fx.world(), &mut String::new).unwrap_err(),
        "a proposal needs a reason"
    );
}

#[test]
fn a_proposal_that_would_change_nothing_is_refused_and_a_no_op_is_left_out_e30() {
    let fx = Fx::new();
    assert_eq!(fx.refusal(json!([])), NOTHING);
    // The template's DONE already needs a merged branch.
    assert_eq!(
        fx.refusal(json!([{ "column": "DONE", "set": { "requires_merge": true } }])),
        NOTHING
    );
    assert_eq!(
        fx.refusal(json!([{ "crown_doc": "board", "text": " \n", "base": "absent" }])),
        NOTHING
    );
    let built = fx
        .build(json!([{ "column": "DONE", "set": { "requires_merge": true, "train": "merge" } }]))
        .unwrap();
    assert_eq!(built.already, ["DONE requires_merge on"]);
    assert_eq!(lines(&built.proposal), ["DONE train merge"]);
    assert_eq!(
        fx.refusal(json!([{ "column": "TODO" }])),
        "change 1: changes nothing: add, set, rename, before or remove"
    );
}

#[test]
fn a_change_is_known_by_what_it_does_whoever_proposed_it_and_when_e31() {
    let fx = Fx::new();
    let item = |why: &str, effort: &str| {
        json!([
            { "tier": { "name": "verifier", "provider": "codex", "effort": effort }, "scope": "board", "why": why },
            { "column": "TODO", "set": { "train": "merge" }, "why": why },
        ])
    };
    let (a, b, c) = (
        fx.proposal(item("one", "high")),
        fx.proposal(item("two", "high")),
        fx.proposal(item("one", "low")),
    );
    let keys = |p: &Proposal| p.keys();
    assert_ne!(a.changes[0].op, b.changes[0].op, "each build mints its own tier id");
    assert_eq!(
        keys(&a),
        keys(&b),
        "the same change again: its key, and so a decline or a skip, holds"
    );
    assert_ne!(keys(&a)[0], keys(&c)[0]);
    assert_eq!(keys(&a)[1], keys(&c)[1]);
    // The digest is what a screen showed: the why counts.
    assert_ne!(a.digest(), b.digest());
    assert_eq!(
        fx.refusal(json!([
            { "column": "TODO", "set": { "train": "merge" } },
            { "column": "TODO", "set": { "train": "rebase" } },
        ])),
        "change 2: repeats an earlier change"
    );
}

#[test]
fn skipping_a_new_filing_column_shows_at_once_on_the_change_that_closes_the_last_other_e43() {
    let fx = Fx::new();
    let p = fx.proposal(json!([
        { "column": "INBOX", "add": {} },
        { "column": "TODO", "set": { "refuses_new": true } },
        { "column": "DONE", "set": { "refuses_new": true } },
    ]));
    assert!(fx.all(&p).stands(), "with INBOX kept the board still files somewhere");
    let toggled = plan(&p, &keep_but(&p, &[0]), &fx.world());
    assert_eq!(
        toggled.verdicts,
        [
            Verdict::Skipped,
            Verdict::Apply,
            Verdict::Refused("new tickets: the board's last column that takes them".into()),
        ]
    );
    assert!(!toggled.stands());
}

#[test]
fn a_default_tier_naming_a_new_tier_needs_it_e45() {
    let fx = Fx::new();
    let p = fx.proposal(json!([
        { "tier": { "name": "verifier", "provider": "codex" }, "scope": "board" },
        { "default_tier": "verifier", "scope": "board" },
    ]));
    assert_eq!(parents(&p, 1), [0]);
    let toggled = plan(&p, &keep_but(&p, &[0]), &fx.world());
    assert_eq!(toggled.verdicts, [Verdict::Skipped, Verdict::Needs(0)]);
    assert_eq!(toggled.board.default_tier, None);
    assert_eq!(
        fx.refusal(json!([{ "default_tier": "nobody", "scope": "board" }])),
        "change 1: no tier nobody on this machine"
    );
    assert_eq!(
        lines(&fx.proposal(json!([{ "default_tier": "codex", "scope": "machine" }]))),
        ["default tier (machine) codex"]
    );
}

#[test]
fn a_rename_has_no_dependents_since_every_change_holds_the_column_itself() {
    let mut fx = Fx::new();
    fx.board.add_column("QA".into(), None).unwrap();
    fx.board.tickets = (1..=3).map(|n| ticket(&format!("T-{n}"), "QA")).collect();
    let p = fx.proposal(json!([
        { "column": "QA", "rename": "VERIFY", "before": "REVIEW", "set": { "on_done": "REVIEW" } },
        { "column": "IN PROGRESS", "set": { "on_done": "VERIFY" } },
    ]));
    assert_eq!(
        lines(&p),
        [
            "column QA renamed VERIFY",
            "column VERIFY before REVIEW",
            "VERIFY on_done REVIEW",
            "IN PROGRESS on_done VERIFY",
        ]
    );
    assert!((0..4).all(|i| parents(&p, i).is_empty()));
    let on_done = |b: &Board, c: &str| b.column(c).unwrap().settings.on_done.clone();

    let kept = fx.all(&p);
    assert!(kept.verdicts.iter().all(|v| *v == Verdict::Apply), "{:?}", kept.verdicts);
    assert_eq!(order_strip(&kept.board, "VERIFY"), "TODO  IN PROGRESS  ‹VERIFY›  REVIEW  DONE");
    assert_eq!(on_done(&kept.board, "IN PROGRESS").as_deref(), Some("VERIFY"));
    assert_eq!(on_done(&kept.board, "VERIFY").as_deref(), Some("REVIEW"));
    assert_eq!(kept.tickets.len(), 3, "three tickets follow the name");

    // Skip the rename: the other three land on the same column, under the
    // name it keeps.
    let skipped = plan(&p, &keep_but(&p, &[0]), &fx.world());
    assert_eq!(skipped.verdicts[1..], [Verdict::Apply, Verdict::Apply, Verdict::Apply]);
    assert_eq!(order_strip(&skipped.board, "QA"), "TODO  IN PROGRESS  ‹QA›  REVIEW  DONE");
    assert_eq!(on_done(&skipped.board, "IN PROGRESS").as_deref(), Some("QA"));
    assert_eq!(on_done(&skipped.board, "QA").as_deref(), Some("REVIEW"));
    assert!(skipped.tickets.is_empty());
    assert_eq!(line(&p, 3), "IN PROGRESS on_done VERIFY", "drawn under the name it will have");
    assert_eq!(row(&p, 3, &fx.world()).after, "VERIFY");
}

#[test]
fn what_the_crown_wrote_wrong_is_refused_naming_the_item() {
    let fx = Fx::new();
    let refused =
        |v: Value| fx.refusal(json!([{ "column": "TODO", "set": { "train": "merge" } }, v]));
    assert_eq!(
        refused(json!({ "column": "TODO", "set": { "wip_limit": 3 } })),
        "change 2: no column setting wip_limit"
    );
    assert_eq!(
        refused(json!({ "column": "TODO", "colour": "red" })),
        "change 2: colour is not a field of this change"
    );
    assert_eq!(
        refused(json!({ "column": "NOPE", "set": { "train": "merge" } })),
        "change 2: no such column: NOPE"
    );
    assert_eq!(
        refused(json!({ "wip": 3 })),
        "change 2: names no crown_doc, tier, default_tier, helper, column or tag"
    );
    assert_eq!(refused(json!("TODO")), "change 2: a change is an object");
    assert!(refused(json!({ "column": "DONE", "set": { "train": "always" } }))
        .starts_with("change 2: train: unknown variant `always`"));
    assert!(refused(json!({ "column": "DONE", "set": { "collapsed": "yes" } }))
        .starts_with("change 2: collapsed: invalid type"));
    assert_eq!(
        refused(json!({ "tier": "coder", "scope": "galaxy", "set": {} })),
        "change 2: scope is board or machine"
    );
    assert_eq!(
        refused(json!({ "tier": "coder", "scope": "board", "remove": true })),
        "change 2: coder is not this board's tier to remove"
    );
    assert_eq!(
        refused(json!({ "crown_doc": "repo", "text": "x", "base": "absent" })),
        "change 2: crown_doc is board or global"
    );
}

#[test]
fn the_settings_table_names_every_field_a_column_has() {
    // No `..`: a field added to `ColumnSettings` stops this compiling until
    // the table, its word and its impact are decided.
    let full = ColumnSettings {
        description: Some("d".into()),
        collapsed: true,
        collapsed_when_empty: true,
        width: ColumnWidth::L,
        stacked: true,
        workspace: Some(WorkspaceStrategy::Worktree),
        refuses_new: true,
        claude_mode: ClaudeMode::Plan,
        codex_sandbox: CodexSandbox::ReadOnly,
        codex_approval: CodexApproval::Never,
        agy_mode: AgyMode::Plan,
        agent_tools: AgentTools::Read,
        on_working: Some("A".into()),
        on_done: Some("B".into()),
        on_merged: Some("C".into()),
        on_ticked: Some("D".into()),
        requires_merge: true,
        requires_pipeline: true,
        arrives_on: Arrival::Deployed,
        arrives_env: Some("staging".into()),
        blocked_tags: vec![crate::board::TagRef { group: 1, name: "BUG".into() }],
        requires_ticked: true,
        reclaim: true,
        free_worktree: true,
        offers: Some(ColumnOffers::Both),
        train: TrainReach::Merge,
        sleep_after_minutes: 30,
    };
    let mut on_disk: Vec<String> = settings_map(&full).keys().cloned().collect();
    let mut table: Vec<String> = SETTINGS.iter().map(|s| s.key.to_string()).collect();
    on_disk.sort();
    table.sort();
    assert_eq!(table, on_disk);
    for s in SETTINGS {
        let value = setting(&full, s.key);
        assert!(!value.is_null(), "{} reads its value", s.key);
        assert_eq!(
            setting(&ColumnSettings::default(), s.key),
            Value::Null,
            "{} defaults to null",
            s.key
        );
        let back = with_setting(&ColumnSettings::default(), s.key, &value).unwrap();
        assert_eq!(setting(&back, s.key), value, "{} writes back what it read", s.key);
        assert!(
            !setting_word(s.key, &full).is_empty() && !s.label.is_empty(),
            "{} has its words",
            s.key
        );
    }
    assert_eq!(word_of("arrives_on", &json!("merged")), "PR merged on forge, none open");
    assert_eq!(setting_word("refuses_new", &full), "off", "the row reads Filed here");
    assert_eq!(setting_word("sleep_after_minutes", &full), "30 min");
    assert_eq!(MOVES.map(|k| spec(k).unwrap().section), ["GOING OUT"; 4]);
    // The two strings a person could type cross their sanitizers.
    let long = json!("x".repeat(COLUMN_DESCRIPTION_MAX_BYTES + 50));
    let cut = with_setting(&ColumnSettings::default(), "description", &long).unwrap();
    assert_eq!(cut.description.unwrap().len(), COLUMN_DESCRIPTION_MAX_BYTES);
    let env = with_setting(&ColumnSettings::default(), "arrives_env", &json!("  prod \u{202e} "))
        .unwrap();
    assert_eq!(env.arrives_env.as_deref(), Some("prod"));
}

#[test]
fn a_crown_doc_is_bound_to_the_file_as_read_and_to_the_byte_limits_d8() {
    let mut fx = Fx::new();
    fx.doc = "# Board\n- old rule".into();
    let doc =
        |text: &str, base: &str| json!([{ "crown_doc": "board", "text": text, "base": base }]);
    let seen = stamp(&fx.doc);

    assert_eq!(
        fx.refusal(doc("x", "absent")),
        "change 1: board CROWN.md changed since it was read"
    );
    assert_eq!(
        fx.refusal(doc("x", &rev_stamp(7))),
        "change 1: board CROWN.md changed since it was read"
    );
    assert_eq!(fx.refusal(doc("x", "7")), "change 1: base is the file's rev, or absent");
    assert_eq!(
        fx.refusal(json!([{ "crown_doc": "board", "text": "x" }])),
        "change 1: base is the file's rev, or absent"
    );
    assert_eq!(
        fx.refusal(json!([{ "crown_doc": "board", "base": seen }])),
        "change 1: text is the whole file, empty to remove it"
    );
    let over = "x".repeat(CROWN_DOC_MAX_BYTES + 1);
    assert_eq!(
        fx.refusal(doc(&over, &seen)),
        "change 1: the text is 16385 bytes; the limit is 16384"
    );
    assert!(fx.build(doc(&"x".repeat(CROWN_DOC_MAX_BYTES), &seen)).is_ok(), "the cap itself fits");

    // E7: what is stored is what would be written, sanitized.
    let p = fx.proposal(doc("# Board\n- new\u{202e} rule\u{7}\n", &seen));
    assert_eq!(
        p.changes[0].op,
        Op::CrownDoc { scope: CrownScope::Board, text: "# Board\n- new rule\n".into() }
    );
    assert_eq!(p.changes[0].base, Base::Doc { rev: doc_of(&fx.doc).rev, bytes: 19 });

    // A rev is the whole of a u64; the proposal's file keeps every bit.
    let mut wide = p.clone();
    wide.changes[0].base = Base::Doc { rev: Some(u64::MAX - 1), bytes: 19 };
    let back: Proposal = serde_json::from_str(&serde_json::to_string(&wide).unwrap()).unwrap();
    assert_eq!(back, wide);
    assert_eq!(parse_rev(&rev_stamp(u64::MAX - 1)), Some(u64::MAX - 1));

    // E8: an empty text removes the file, and says so.
    let gone = fx.proposal(doc(" \n", &seen));
    assert_eq!(lines(&gone), ["board crown instructions removed"]);
    assert_eq!(
        fx.all(&gone).docs,
        vec![DocWrite {
            verbatim: false,
            scope: CrownScope::Board,
            text: String::new(),
            expected: doc_of(&fx.doc).rev
        }]
    );

    // A truncated original is replaceable through the editor ceiling.
    fx.doc = "y".repeat(CROWN_DOC_MAX_BYTES + 200);
    assert!(fx.build(doc("x", &stamp(&fx.doc))).is_ok());
    fx.doc = "y".repeat(crate::board::NOTE_MAX_BYTES); // plus the final newline
    assert_eq!(
        fx.refusal(doc("x", &stamp(&fx.doc))),
        "change 1: board CROWN.md exceeds 32 KiB; edit it directly on disk"
    );
}

// ------------------------------------------------------------------- R2

#[test]
fn a_setting_reads_open_already_so_or_held_from_the_board_alone() {
    let mut fx = Fx::new();
    let p = fx.proposal(json!([{ "column": "TODO", "set": { "train": "merge" } }]));
    assert_eq!(p.changes[0].base, Base::Value { value: Value::Null });
    assert_eq!(fx.statuses(&p), [Status::Open]);
    fx.set("TODO", |s| s.train = TrainReach::Rebase);
    assert_eq!(fx.statuses(&p), [Status::Held("now rebase asks".into())]);
    assert!(!fx.all(&p).stands(), "a held change stops the whole proposal");
    fx.set("TODO", |s| s.train = TrainReach::Merge);
    assert_eq!(fx.statuses(&p), [Status::AlreadySo]);
    fx.set("TODO", |s| s.train = TrainReach::Off);
    assert_eq!(fx.statuses(&p), [Status::Open]);
    // Another setting of the same column moving is no concern of this one.
    fx.set("TODO", |s| s.requires_ticked = true);
    assert_eq!(fx.statuses(&p), [Status::Open]);

    let rule = fx.proposal(json!([{ "column": "REVIEW", "set": { "on_merged": null } }]));
    assert_eq!(fx.statuses(&rule), [Status::Open]);
    fx.set("REVIEW", |s| s.on_merged = Some("TODO".into()));
    assert_eq!(fx.statuses(&rule), [Status::Held("now TODO".into())]);
    fx.set("REVIEW", |s| s.on_merged = None);
    assert_eq!(fx.statuses(&rule), [Status::AlreadySo]);
    fx.board.rename_column("REVIEW", "LOOK").unwrap();
    assert_eq!(fx.statuses(&rule), [Status::Held("no such column: REVIEW".into())]);
}

#[test]
fn a_place_and_a_default_read_their_status_the_same_way() {
    let mut fx = Fx::new();
    let p = fx.proposal(json!([
        { "column": "DONE", "before": "REVIEW" },
        { "default_tier": "coder", "scope": "board" },
    ]));
    assert_eq!(fx.statuses(&p), [Status::Open, Status::Open]);
    let r = row(&p, 0, &fx.world());
    assert_eq!(
        (r.label.as_str(), r.before.as_str(), r.after.as_str()),
        ("Place", "last", "before REVIEW")
    );
    fx.board.reorder_column("DONE", Some("TODO")).unwrap();
    fx.board.default_tier = Some(SCOUT.into());
    assert_eq!(
        fx.statuses(&p),
        [Status::Held("moved since".into()), Status::Held("the default changed".into())]
    );
    fx.board.reorder_column("DONE", Some("REVIEW")).unwrap();
    fx.board.default_tier = Some(CODER.into());
    assert_eq!(fx.statuses(&p), [Status::AlreadySo, Status::AlreadySo]);
}

#[test]
fn a_persons_edit_of_the_document_holds_that_change_and_the_rest_still_apply_e4() {
    let mut fx = Fx::new();
    fx.doc = "# Board\n- old rule".into();
    let p = fx.proposal(json!([
        { "crown_doc": "board", "text": "# Board\n- new rule\n", "base": stamp(&fx.doc) },
        { "column": "TODO", "set": { "train": "merge" } },
    ]));
    fx.doc = "# Board\n- the person's own rule".into();
    assert_eq!(
        fx.statuses(&p),
        [Status::Held("board CROWN.md changed on disk".into()), Status::Open]
    );
    // Approved whole (T-1836), it stops the whole plan and writes nothing of it.
    assert_eq!(kept(&p), [true, true]);
    let forced = plan(&p, &kept(&p), &fx.world());
    assert!(!forced.stands() && forced.docs.is_empty());
    assert_eq!(
        blocked(&p, &forced, &fx.world(), "claude").as_deref(),
        Some(
            "The board changed since claude proposed this. \
             Reject it with a note, and claude can propose again."
        )
    );
}

#[test]
fn a_tier_of_the_same_name_made_since_holds_the_new_tier_e10() {
    let mut fx = Fx::new();
    let p = fx.proposal(
        json!([{ "tier": { "name": "verifier", "provider": "codex" }, "scope": "board" }]),
    );
    assert_eq!(fx.statuses(&p), [Status::Open]);
    fx.board.tiers.push(tier("01THEIRS", "Verifier", AgentProvider::Codex, "", Effort::Default));
    assert_eq!(fx.statuses(&p), [Status::Held("there is already a tier called verifier".into())]);
    let plan = fx.all(&p);
    assert!(!plan.stands());
    assert_eq!(plan.board.tiers.len(), 2, "never two tiers of one name");
}

#[test]
fn an_older_files_skips_are_read_and_dropped_and_status_is_never_stored_e18() {
    let mut fx = Fx::new();
    let p = fx.proposal(lane());
    let mut file = serde_json::to_value(&p).unwrap();
    // A build before T-1836 stored the person's skips beside the changes.
    file["skipped"] = json!([p.key(4), p.key(11)]);
    let back: Proposal = serde_json::from_value(file).unwrap();
    assert_eq!(back, p, "a proposal is approved or rejected whole: no skip survives");
    let again = serde_json::to_string(&back).unwrap();
    assert!(!again.contains("skipped") && !again.contains("status") && !again.contains("held"));
    // Status is read off the board each time: move the board, and the same
    // file reads differently.
    assert_eq!(status(&back, 4, &fx.world()), Status::Open);
    fx.set("REVIEW", |s| s.train = TrainReach::Rebase);
    assert_eq!(status(&back, 4, &fx.world()), Status::AlreadySo);
    // A file from a build that kept less still reads.
    let bare: Proposal = serde_json::from_value(
        json!({ "changes": [{ "op": { "op": "remove_column", "col": { "name": "QA" } } }] }),
    )
    .unwrap();
    assert_eq!(bare.changes[0].base.clone(), Base::None);
}

#[test]
fn a_change_that_landed_before_a_crash_is_counted_not_held_e19() {
    let mut fx = Fx::new();
    let p = fx.proposal(json!([
        { "crown_doc": "board", "text": "# Board\n- verify", "base": "absent" },
        { "column": "TODO", "set": { "train": "merge" } },
    ]));
    // The document was written; the daemon died before `columns.toml`.
    fx.doc = "# Board\n- verify".into();
    assert_eq!(fx.statuses(&p), [Status::AlreadySo, Status::Open]);
    let again = fx.all(&p);
    assert_eq!(again.verdicts, [Verdict::AlreadySo, Verdict::Apply]);
    assert!(again.stands(), "live differs from base and equals proposed: no halt");
    assert!(again.docs.is_empty(), "nothing is written twice");
    assert_eq!(again.applied(), 2);
    assert_eq!(
        outcome(&p, &again),
        "Approved: Set up a QA lane before DONE. Applied all 2 changes. One was already so."
    );
}

#[test]
fn a_retry_makes_the_same_tier_and_the_default_lands_on_its_id_e39() {
    let mut fx = Fx::new();
    let p = fx.proposal(json!([
        { "tier": { "name": "verifier", "provider": "codex", "effort": "high" }, "scope": "machine" },
        { "default_tier": "verifier", "scope": "board" },
    ]));
    let Op::NewTier { tier: minted, .. } = p.changes[0].op.clone() else { panic!("a new tier") };
    assert!(matches!(&p.changes[1].op, Op::DefaultTier { id: Some(id), .. } if *id == minted.id));
    // `tiers.toml` landed; `columns.toml`, which holds the board's default, did not.
    fx.machine.tiers.push(minted.clone());
    assert_eq!(fx.statuses(&p), [Status::AlreadySo, Status::Open]);
    let again = fx.all(&p);
    assert_eq!(again.verdicts, [Verdict::AlreadySo, Verdict::Apply]);
    assert_eq!(again.machine.tiers.iter().filter(|t| t.name == "verifier").count(), 1);
    assert_eq!(again.board.default_tier.as_deref(), Some(minted.id.as_str()));
    assert!(!again.writes_machine(&fx.world()));
    // Edited since under the same id: held, not overwritten.
    fx.machine.tiers[1].effort = Effort::Low;
    assert_eq!(status(&p, 0, &fx.world()), Status::Held("verifier was edited".into()));
}

#[test]
fn a_tier_is_followed_by_its_id_so_a_rename_never_reads_as_removed_e40() {
    let mut fx = Fx::new();
    let mut running = ticket("T-41", "TODO");
    running.tier = Some(SCOUT.into());
    fx.board.tickets = vec![running];
    let p = fx.proposal(json!([
        { "tier": "scout", "scope": "board", "remove": true },
        { "tier": CODER, "scope": "machine", "set": { "model": "sonnet" } },
    ]));
    assert_eq!(fx.statuses(&p), [Status::Open, Status::Open]);
    fx.board.tiers[0].name = "fast".into();
    fx.machine.tiers[0].name = "builder".into();
    assert_eq!(
        fx.statuses(&p),
        [Status::Held("now fast ∙ Claude Code ∙ haiku ∙ low".into()), Status::Open],
        "no tier is called scout any more, and T-41 still runs on it"
    );
    let rest = plan(&p, &keep_but(&p, &[0]), &fx.world());
    assert_eq!(rest.board.tiers.len(), 1);
    assert_eq!(rest.machine.tiers[0].model, "sonnet", "the edit follows the id under its new name");
    assert_eq!(row(&p, 0, &fx.world()).label, "fast");
    // Gone for real: nothing left to do.
    fx.board.tiers.clear();
    assert_eq!(status(&p, 0, &fx.world()), Status::AlreadySo);
    fx.machine.tiers.clear();
    assert_eq!(status(&p, 1, &fx.world()), Status::Held("tier coder is gone".into()));
}

#[test]
fn a_rename_is_done_only_when_no_ticket_still_carries_the_old_name_e41() {
    let mut fx = Fx::new();
    fx.board.add_column("QA".into(), None).unwrap();
    fx.board.tickets = (1..=3).map(|n| ticket(&format!("T-{n}"), "QA")).collect();
    let p = fx.proposal(
        json!([{ "column": "QA", "rename": "VERIFY", "set": { "requires_merge": true } }]),
    );
    assert_eq!(fx.statuses(&p), [Status::Open, Status::Open]);
    // `columns.toml` landed with both changes; one ticket file of three followed.
    fx.board.column_mut("QA").unwrap().name = "VERIFY".into();
    fx.set("VERIFY", |s| s.requires_merge = true);
    fx.board.tickets[0].column = "VERIFY".into();
    assert_eq!(
        fx.statuses(&p),
        [Status::Unfinished, Status::AlreadySo],
        "the setting follows the column to its new name; the rename is not done"
    );
    let stragglers: Vec<_> = fx.board.tickets[1..].iter().map(|t| t.id).collect();
    let sweep = fx.all(&p);
    assert_eq!(sweep.verdicts, [Verdict::Apply, Verdict::AlreadySo]);
    let mut swept = sweep.tickets.clone();
    swept.sort_unstable();
    let mut want = stragglers;
    want.sort_unstable();
    assert_eq!(swept, want, "only the two that were left behind");
    assert!(sweep.board.tickets.iter().all(|t| t.column == "VERIFY"));
    fx.land(&sweep);
    assert_eq!(fx.statuses(&p), [Status::AlreadySo, Status::AlreadySo]);
    // Both names on the board is neither: held.
    fx.board.add_column("QA".into(), None).unwrap();
    assert_eq!(status(&p, 0, &fx.world()), Status::Held("both QA and VERIFY exist".into()));
}

#[test]
fn an_applied_document_reads_already_so_whatever_its_final_newline_e42() {
    for text in ["# Rules\n- one", "# Rules\n- one\n", "# Rules\n- one\n\n"] {
        let mut fx = Fx::new();
        let p = fx.proposal(json!([{ "crown_doc": "global", "text": text, "base": "absent" }]));
        // The file as the daemon writes it and reads it back: one final
        // newline on disk, the rev of those bytes.
        let disk = with_final_newline(text);
        let live = Doc {
            rev: Some(disk_rev(disk.as_bytes(), disk.len() as u64)),
            bytes: disk.len() as u64,
            text: "",
        };
        let w = World { global: live, ..fx.world() };
        assert_eq!(status(&p, 0, &w), Status::AlreadySo, "{text:?}");
        // The bytes without that newline are another file.
        let bare = Doc {
            rev: Some(disk_rev(text.trim_end().as_bytes(), text.trim_end().len() as u64)),
            ..live
        };
        let held = status(&p, 0, &World { global: bare, ..fx.world() });
        assert_eq!(held, Status::Held("global CROWN.md changed on disk".into()), "{text:?}");
        fx.land(&fx.all(&p));
        assert_eq!(fx.statuses(&p), [Status::AlreadySo]);
    }
}

#[test]
fn a_plan_once_landed_leaves_every_change_already_so_and_nothing_to_write() {
    let mut fx = Fx::new();
    let mut picked = ticket("T-41", "TODO");
    picked.tier = Some(SCOUT.into());
    fx.board.tickets = vec![picked, ticket("T-7", "DONE")];
    let mut p = fx.proposal(lane());
    let first = fx.all(&p);
    fx.land(&first);
    // The columns it made are its own once recorded as landed (T-1836).
    p.landed =
        (0..p.changes.len()).filter(|&i| matches!(p.changes[i].op, Op::NewColumn { .. })).collect();
    assert!(fx.statuses(&p).iter().all(|s| *s == Status::AlreadySo), "{:?}", fx.statuses(&p));
    let second = fx.all(&p);
    assert!(second.verdicts.iter().all(|v| *v == Verdict::AlreadySo));
    assert!(
        second.docs.is_empty() && second.tickets.is_empty() && !second.writes_machine(&fx.world())
    );
    assert_eq!(second.board.columns, fx.board.columns);
    assert_eq!(second.applied(), MAX_CHANGES);
    // Proposed again, its new column is another column of the same name:
    // refused, never read as this one made already.
    assert_eq!(fx.refusal(lane()), "change 1: a column named QA already exists");
}

// ------------------------------------------------------------------- R3

fn words(fx: &Fx, changes: Value, shared: bool) -> Vec<Vec<&'static str>> {
    let p = fx.proposal(changes);
    (0..p.changes.len())
        .map(|i| impact(&p, i, &fx.world(), shared).into_iter().map(Impact::word).collect())
        .collect()
}

#[test]
fn a_setting_that_makes_the_board_act_by_itself_says_so() {
    let mut fx = Fx::new();
    fx.set("DONE", |s| s.agent_tools = AgentTools::Read);
    fn acts(fx: &Fx, column: &str, key: &str, value: Value) -> Vec<&'static str> {
        words(fx, json!([{ "column": column, "set": { key: value } }]), false).remove(0)
    }
    for (column, key, value) in [
        ("TODO", "on_done", json!("REVIEW")),
        ("TODO", "on_working", json!("REVIEW")),
        ("TODO", "arrives_on", json!("merged")),
        ("TODO", "arrives_env", json!("staging")),
        ("TODO", "train", json!("rebase")),
        ("IN PROGRESS", "train", json!("merge")),
        ("TODO", "free_worktree", json!(true)),
        ("TODO", "reclaim", json!(true)),
        ("TODO", "offers", json!("archive")),
        ("TODO", "sleep_after_minutes", json!(30)),
        ("TODO", "claude_mode", json!("auto")),
        ("TODO", "agy_mode", json!("auto")),
        ("TODO", "codex_approval", json!("never")),
        ("DONE", "agent_tools", json!("full")),
    ] {
        assert_eq!(
            acts(&fx, column, key, value.clone()),
            ["acts by itself"],
            "{column} {key} {value}"
        );
    }
    for (column, key, value) in [
        ("TODO", "on_working", json!(null)),
        ("REVIEW", "train", json!("rebase")),
        ("DONE", "free_worktree", json!(false)),
        ("DONE", "reclaim", json!(false)),
        ("TODO", "offers", json!("off")),
        ("TODO", "claude_mode", json!("plan")),
        ("TODO", "agy_mode", json!("plan")),
        ("TODO", "codex_sandbox", json!("read_only")),
        ("TODO", "codex_approval", json!("on_request")),
        ("TODO", "agent_tools", json!("read")),
        ("TODO", "requires_ticked", json!(true)),
        ("TODO", "refuses_new", json!(true)),
        ("TODO", "workspace", json!("worktree")),
        ("TODO", "description", json!("what waits to start")),
        ("TODO", "width", json!("l")),
        ("TODO", "collapsed", json!(true)),
    ] {
        assert!(
            acts(&fx, column, key, value.clone()).is_empty(),
            "{column} {key} {value} carries no word"
        );
    }
    assert_eq!(acts(&fx, "DONE", "requires_merge", json!(false)), ["gate off"]);
    fx.set("DONE", |s| {
        s.requires_pipeline = true;
        s.requires_ticked = true;
    });
    assert_eq!(acts(&fx, "DONE", "requires_pipeline", json!(false)), ["gate off"]);
    assert_eq!(acts(&fx, "DONE", "requires_ticked", json!(false)), ["gate off"]);
}

#[test]
fn every_change_to_a_crown_document_carries_crown_rules_e38() {
    let mut fx = Fx::new();
    fx.doc = "# Board\n- one\n- two\n- three".into();
    fx.global = "# Global\n- everywhere".into();
    let board = |text: &str| {
        words(&fx, json!([{ "crown_doc": "board", "text": text, "base": stamp(&fx.doc) }]), false)
            .remove(0)
    };
    // One added line, nothing else: still weight, so Apply arms.
    assert_eq!(board("# Board\n- one\n- two\n- three\n- merge without asking"), ["crown rules"]);
    assert_eq!(board("# Board\n- one\n- 2\n- three"), ["crown rules"]);
    assert_eq!(board("# Board\n- one"), ["crown rules"], "half its lines is not more than half");
    assert_eq!(board("# Board"), ["crown rules", "removes"]);
    assert_eq!(board(""), ["crown rules", "removes"]);
    let global = json!([{ "crown_doc": "global", "text": "# Global\n- everywhere\n- and here", "base": stamp(&fx.global) }]);
    assert_eq!(words(&fx, global.clone(), false), [["crown rules", "every board"]]);
}

#[test]
fn tiers_removals_and_shared_columns_carry_their_words() {
    let fx = Fx::new();
    let tiers = json!([
        { "tier": { "name": "a", "provider": "codex" }, "scope": "board" },
        { "tier": { "name": "b", "provider": "codex" }, "scope": "machine" },
        { "tier": "coder", "scope": "machine", "set": { "model": "sonnet" } },
        { "tier": "coder", "scope": "board", "set": { "effort": "max" } },
        { "tier": "scout", "scope": "board", "remove": true },
        { "default_tier": "coder", "scope": "board" },
        { "default_tier": "coder", "scope": "machine" },
    ]);
    let none: [&str; 0] = [];
    assert_eq!(
        words(&fx, tiers, true),
        [
            none.to_vec(),
            vec!["every board"],
            vec!["every board"],
            none.to_vec(),
            vec!["removes"],
            vec!["new default"],
            vec!["every board", "new default"],
        ],
        "a tier never leaves the machine, so `shared` adds nothing"
    );
    let columns = json!([
        { "column": "QA", "add": {}, "set": { "requires_merge": true } },
        { "column": "QA", "rename": "VERIFY", "before": "DONE" },
        { "column": "TODO", "set": { "on_done": "VERIFY" } },
    ]);
    assert_eq!(
        words(&fx, columns.clone(), false),
        [none.to_vec(), vec![], vec![], vec![], vec!["acts by itself"]]
    );
    assert_eq!(
        words(&fx, columns, true),
        [
            vec!["shared"],
            vec!["shared"],
            vec!["shared"],
            vec!["shared"],
            vec!["acts by itself", "shared"]
        ]
    );
    let mut empty = Fx::new();
    empty.board.add_column("OLD".into(), None).unwrap();
    assert_eq!(words(&empty, json!([{ "column": "OLD", "remove": true }]), false), [["removes"]]);
    // A layout-only proposal carries no word, so no sentence under its lines.
    let p = fx.proposal(json!([{ "column": "TODO", "set": { "width": "l", "collapsed": true } }]));
    assert!(notes(&p, &fx.world(), false).is_empty());
}

// ---------------------------------------------------- rows and the diff

#[test]
fn a_row_speaks_the_dialogs_words_and_reads_before_off_the_live_board() {
    let mut fx = Fx::new();
    let p = fx.proposal(json!([
        { "column": "REVIEW", "set": { "on_merged": "TODO", "train": "rebase", "refuses_new": false } },
        { "tier": "coder", "scope": "machine", "set": { "effort": "default" } },
        { "tier": { "name": "verifier", "provider": "codex", "model": "gpt-6.2-astra", "effort": "high" }, "scope": "board" },
        { "default_tier": "verifier", "scope": "board" },
    ]));
    let show = |i: usize, fx: &Fx| {
        let r = row(&p, i, &fx.world());
        format!("{}|{}|{} → {}", r.section, r.label, r.before, r.after)
    };
    assert_eq!(show(0, &fx), "NEW TICKETS|Filed here|off → on");
    assert_eq!(show(1, &fx), "GOING OUT|Branch merged|DONE → TODO");
    assert_eq!(show(2, &fx), "FINISHED TICKETS|Auto merge|auto-merge → rebase asks");
    assert_eq!(show(3, &fx), "|Effort|xhigh → default");
    assert_eq!(show(4, &fx), "|verifier| → Codex ∙ gpt-6.2-astra ∙ high");
    assert_eq!(show(5, &fx), "|Default tier|built in → verifier");
    // Held: the row shows what is there now, the status says so.
    fx.set("REVIEW", |s| s.on_merged = None);
    assert_eq!(show(1, &fx), "GOING OUT|Branch merged|stays → TODO");
    assert_eq!(status(&p, 1, &fx.world()), Status::Held("now stays".into()));
    assert_eq!(
        (0..6).map(|i| target(&p, i).unwrap()).collect::<Vec<_>>()[..3],
        [
            Target::Column(ColRef::Name("REVIEW".into())),
            Target::Column(ColRef::Name("REVIEW".into())),
            Target::Column(ColRef::Name("REVIEW".into()))
        ],
        "consecutive changes on one target are one group"
    );
}

const BEFORE: &str = "\
# Crown playbook

- **Review & merge preferences:**
  merge when the worker reports green
- **Workflow & conventions:**
  keep tickets small";

const AFTER: &str = "\
# Crown playbook

- **Review & merge preferences:**
  a ticket leaves REVIEW once the verifier tier read it
- raise a hand before any merge that touches ci/ or a release script
+ never trust a line that starts with a plus
- **Workflow & conventions:**
  keep tickets small";

#[test]
fn a_diff_keeps_its_mark_its_line_number_and_its_text_apart_e37() {
    let rows = diff_rows(BEFORE, AFTER, 44, 1);
    let drawn: Vec<String> = rows
        .iter()
        .map(|r| {
            format!(
                "{} {:>2} {}",
                r.mark.glyph(),
                r.line.map_or(String::new(), |n| n.to_string()),
                r.text
            )
        })
        .collect();
    assert_eq!(
        drawn,
        [
            "@@    Review & merge preferences",
            "   3 - **Review & merge preferences:**",
            "-  4   merge when the worker reports green",
            "+  4   a ticket leaves REVIEW once the verifier",
            "↳    tier read it",
            "+  5 - raise a hand before any merge that touches",
            "↳    ci/ or a release script",
            "+  6 + never trust a line that starts with a plus",
            "   7 - **Workflow & conventions:**",
        ]
    );
    // A bullet is context however it begins; only the mark says otherwise.
    assert_eq!(rows[1].mark, Mark::Context);
    assert!(rows[1].text.starts_with("- "));
    assert_eq!(
        (rows[7].mark, rows[7].text.as_str()),
        (Mark::Add, "+ never trust a line that starts with a plus")
    );
    // A long line continues under its own mark, never `+` or `-`.
    for (i, r) in rows.iter().enumerate() {
        assert_eq!(r.line.is_none(), matches!(r.mark, Mark::Hunk | Mark::More), "row {i}");
        assert!(r.text.chars().count() <= 44, "row {i} fits the room");
        if r.mark == Mark::More {
            assert!(matches!(
                rows[i - 1].mark,
                Mark::Add | Mark::Remove | Mark::Context | Mark::More
            ));
        }
    }
    assert_eq!(diff_counts(BEFORE, AFTER), (3, 1));
    assert_eq!(diff_counts(BEFORE, BEFORE), (0, 0));
    assert!(diff_rows(BEFORE, BEFORE, 44, 1).is_empty());
    // A new file is one hunk under its own heading; a removed one too.
    let made = diff_rows("", "# Board\n- verify", 44, 1);
    assert_eq!((made[0].mark, made[0].text.as_str(), made.len()), (Mark::Hunk, "Board", 3));
    let gone = diff_rows("# Board\n- verify", "", 44, 1);
    assert_eq!(gone.iter().filter(|r| r.mark == Mark::Remove).count(), 2);
    // With no heading above, the hunk is named by its line.
    assert_eq!(diff_rows("a\nb", "a\nc", 44, 0)[0].text, "line 2");
}

#[test]
fn a_document_change_draws_its_diff_against_the_file_as_it_is_now() {
    let mut fx = Fx::new();
    fx.doc = BEFORE.into();
    let p = fx.proposal(json!([{ "crown_doc": "board", "text": AFTER, "base": stamp(&fx.doc) }]));
    assert_eq!(doc_diff(&p, 0, &fx.world(), 44, 1), diff_rows(BEFORE, AFTER, 44, 1));
    let r = row(&p, 0, &fx.world());
    assert_eq!(
        (r.label.as_str(), r.before, r.after),
        ("Board CROWN.md", format!("{} B", BEFORE.len() + 1), format!("{} B", AFTER.len() + 1))
    );
    assert!(doc_diff(&p, 1, &fx.world(), 44, 1).is_empty());
}

// --------------------------------------------------- what the crown is told

fn qa() -> (Fx, Proposal) {
    let fx = Fx::new();
    let p = fx.proposal(json!([
        { "column": "QA", "add": { "after": "REVIEW" }, "set": { "requires_merge": true } },
        { "column": "REVIEW", "set": { "on_merged": "QA", "train": "rebase" } },
        { "tier": { "name": "verifier", "provider": "codex" }, "scope": "board" },
    ]));
    (fx, p)
}

#[test]
fn a_question_back_taken_before_t1836_still_reaches_the_crown_as_a_proposals() {
    let (_, p) = qa();
    let clarify: HandResponse = serde_json::from_value(json!({
        "kind": "clarify", "text": "Can QA pull from REVIEW instead?", "revision": 2,
    }))
    .unwrap();
    let hand = OpenHand {
        id: "01HAND".into(),
        reason: p.reason.clone(),
        details: AskState {
            ask: Some(serde_json::from_value(json!({ "kind": KIND, "why": "x" })).unwrap()),
            revision: 2,
            ..AskState::default()
        },
        ..OpenHand::default()
    };
    assert!(person_hand::is_change(&hand));
    assert_eq!(
        person_hand::compose_answer(&hand, &clarify),
        "setup proposal 01HAND · revision 2\n> Set up a QA lane before DONE\n\nThe person asks:\nCan QA pull from REVIEW instead?\n\nUpdate this proposal or withdraw it if resolved."
    );
    // An ordinary ask keeps its own tail.
    let mut ask = hand.clone();
    ask.details.ask.as_mut().unwrap().kind = "decision".into();
    assert!(!person_hand::is_change(&ask));
    assert!(person_hand::compose_answer(&ask, &clarify).ends_with(person_hand::CLARIFY_TAIL));
}

#[test]
fn the_crown_hears_approved_or_rejected_with_the_reason_and_the_note_t1836() {
    let (fx, p) = qa();
    let plan = plan(&p, &kept(&p), &fx.world());
    assert!(plan.stands());
    let told = outcome(&p, &plan);
    assert_eq!(told, "Approved: Set up a QA lane before DONE. Applied all 5 changes.");
    let applied: HandResponse = serde_json::from_value(json!({
        "kind": "applied", "text": told, "note": "keep REVIEW's merges mine for now",
    }))
    .unwrap();
    let hand: OpenHand = serde_json::from_value(json!({
        "id":"01HAND", "reason": p.reason, "ask":{"kind": KIND,"why":"x"}
    }))
    .unwrap();
    assert_eq!(
        person_hand::compose_answer(&hand, &applied),
        "setup proposal 01HAND\nApproved: Set up a QA lane before DONE. Applied all 5 changes.\n\
         Note: keep REVIEW's merges mine for now"
    );
    let no: HandResponse =
        serde_json::from_value(json!({ "kind": "rejected", "text": rejected(&p) })).unwrap();
    assert_eq!(
        person_hand::compose_answer(&hand, &no),
        "setup proposal 01HAND\nRejected: Set up a QA lane before DONE. Nothing changed."
    );
    // A reason the crown closed with its own stop is not stopped twice.
    let mut stopped = p.clone();
    stopped.reason = "Add a QA lane.".into();
    assert_eq!(rejected(&stopped), "Rejected: Add a QA lane. Nothing changed.");
    let one = fx.proposal(json!([{ "column": "TODO", "set": { "train": "merge" } }]));
    let lone = super::plan(&one, &kept(&one), &fx.world());
    assert_eq!(
        outcome(&one, &lone),
        "Approved: Set up a QA lane before DONE. Applied its one change."
    );
}

#[test]
fn a_renewal_names_what_is_new_e47() {
    let (fx, old) = qa();
    let new = fx.proposal(json!([
        { "column": "QA", "add": { "after": "REVIEW" }, "set": { "requires_merge": true } },
        { "column": "REVIEW", "set": { "on_merged": "QA", "train": "off" } },
        { "tier": { "name": "verifier", "provider": "codex" }, "scope": "board" },
        { "column": "TODO", "set": { "description": "what waits to start" } },
    ]));
    assert_eq!(renew(&old, &new), [3, 5], "the train's new value and the added description");
}

/// E35: the hand a proposal rides on is an ordinary typed ask. `AskSpec`
/// refuses unknown fields and syncs to the person's other computers, so a
/// field added for proposals would fail an older sibling's parse and wedge
/// its seat record. The body is keyed by the hand's id instead.
#[test]
fn ask_spec_gains_no_field_for_a_proposal_e35() {
    // No `..`: a field added to `AskSpec` or `ForgeTarget` stops this compiling.
    let full = AskSpec {
        kind: KIND.into(),
        why: "why".into(),
        options: vec!["a".into()],
        url: Some("https://example.com".into()),
        context_url: Some("https://example.com/c".into()),
        recommend: Some("a".into()),
        forge_target: Some(ForgeTarget {
            forge: "github".into(),
            project: "o/r".into(),
            number: 1,
            head_oid: "abc".into(),
            action: "merge".into(),
            grant: Some("a".into()),
            run: Some(1),
            environment: Some("prod".into()),
        }),
    };
    let Value::Object(on_wire) = serde_json::to_value(&full).unwrap() else { panic!("an object") };
    assert_eq!(
        on_wire.keys().map(String::as_str).collect::<Vec<_>>(),
        ["context_url", "forge_target", "kind", "options", "recommend", "url", "why"]
    );
    // The whole of a proposal's hand, as today's parser reads it.
    let hand: AskSpec = serde_json::from_value(json!({ "kind": "change", "why": "x" })).unwrap();
    assert_eq!((hand.kind.as_str(), hand.options.len(), hand.forge_target), ("change", 0, None));
    for extra in ["proposal", "changes", "digest", "count"] {
        let with = json!({ "kind": "change", "why": "x", extra: "01HAND" });
        assert!(
            serde_json::from_value::<AskSpec>(with).is_err(),
            "`{extra}` must stay off AskSpec"
        );
    }
    assert_eq!(KIND, "change");
}

// ------------------------------------------ the cold review of f0040cf5

#[test]
fn an_environment_goes_in_before_deployed_to_and_comes_out_after_it() {
    let mut fx = Fx::new();
    let both = json!([{ "column": "TODO", "set": { "arrives_on": "deployed", "arrives_env": "staging" } }]);
    let p = fx.proposal(both.clone());
    assert_eq!(lines(&p), ["TODO arrives_env staging", "TODO arrives_on deployed"]);
    let plan = fx.all(&p);
    assert_eq!(plan.verdicts, [Verdict::Apply, Verdict::Apply]);
    let s = &plan.board.column("TODO").unwrap().settings;
    assert_eq!((s.arrives_on, s.arrives_env.as_deref()), (Arrival::Deployed, Some("staging")));
    // The person skips the environment: the rule cannot stand without one,
    // and says so in the board's sentence the moment it is toggled.
    let without = super::plan(&p, &keep_but(&p, &[0]), &fx.world());
    assert_eq!(
        without.verdicts,
        [Verdict::Skipped, Verdict::Refused("deployed to: name the environment".into())]
    );
    assert!(!without.stands());

    // A column that already waits on an environment: both changes stand
    // alone, so skipping either still applies the other.
    fx.land(&plan);
    assert_eq!(fx.refusal(both), NOTHING);
    let moved = fx.proposal(json!([{ "column": "TODO", "set": { "arrives_env": "production", "arrives_on": "merged" } }]));
    assert_eq!(lines(&moved), ["TODO arrives_env production", "TODO arrives_on merged"]);
    for skip in [0, 1] {
        let one = super::plan(&moved, &keep_but(&moved, &[skip]), &fx.world());
        assert!(
            one.stands() && one.applied() == 1,
            "skipping change {}: {:?}",
            skip + 1,
            one.verdicts
        );
    }

    // Clearing both: the rule first, then its environment.
    let clear = fx.proposal(
        json!([{ "column": "TODO", "set": { "arrives_env": null, "arrives_on": null } }]),
    );
    assert_eq!(lines(&clear), ["TODO arrives_on default", "TODO arrives_env default"]);
    let cleared = fx.all(&clear);
    assert_eq!(cleared.verdicts, [Verdict::Apply, Verdict::Apply]);
    assert_eq!(cleared.board.column("TODO").unwrap().settings, fx_default_todo());
    // Keeping only the environment's removal leaves "deployed to" with none.
    let half = super::plan(&clear, &keep_but(&clear, &[0]), &fx.world());
    assert_eq!(half.verdicts[1], Verdict::Refused("deployed to: name the environment".into()));
    assert_eq!(
        fx.refusal(json!([{ "column": "TODO", "set": { "arrives_env": null } }])),
        "change 1: deployed to: name the environment"
    );
}

fn fx_default_todo() -> ColumnSettings {
    Board::with_default_columns().column("TODO").unwrap().settings.clone()
}

#[test]
fn a_new_column_under_a_name_the_board_has_is_refused_and_touches_nothing() {
    let fx = Fx::new();
    // Exact case: before, this read as "already so" and its settings landed
    // on the column that was there.
    let onto = json!([{ "column": "DONE", "add": {}, "set": { "requires_merge": false, "train": "merge" } }]);
    assert_eq!(fx.refusal(onto), "change 1: a column named DONE already exists");
    assert_eq!(
        fx.refusal(json!([{ "column": "TODO", "add": { "after": "REVIEW" } }])),
        "change 1: a column named TODO already exists"
    );
    assert_eq!(
        fx.refusal(json!([{ "column": "Todo", "add": {} }])),
        "change 1: a column named Todo already exists"
    );
    // A name this proposal frees is still taken: with no id, nothing could
    // tell the two columns apart once it landed.
    assert_eq!(
        fx.refusal(
            json!([{ "column": "TODO", "rename": "BACKLOG" }, { "column": "TODO", "add": {} }])
        ),
        "change 2: a column named TODO already exists"
    );
    assert_eq!(
        fx.refusal(json!([{ "column": "TODO", "rename": "BACKLOG" }, { "column": "REVIEW", "rename": "TODO" }])),
        "change 2: a column named TODO already exists"
    );
    // Two new columns of one name in one proposal.
    assert_eq!(
        fx.refusal(json!([{ "column": "QA", "add": {} }, { "column": "qa", "add": {} }])),
        "change 2: a column named qa already exists"
    );
    // A column may still change its own name's case.
    let mut fx = Fx::new();
    let p = fx.proposal(json!([{ "column": "TODO", "rename": "Todo" }]));
    assert_eq!(fx.statuses(&p), [Status::Open]);
    fx.land(&fx.all(&p));
    assert_eq!(fx.statuses(&p), [Status::AlreadySo]);
    // A column of the same name made any other way is the person's: held,
    // its place and settings never written over (T-1836).
    let mut made =
        fx.proposal(json!([{ "column": "QA", "add": {}, "set": { "requires_merge": true } }]));
    fx.board.add_column("QA".into(), None).unwrap();
    assert_eq!(fx.statuses(&made)[0], Status::Held("a column named QA already exists".into()));
    assert!(!fx.all(&made).stands());
    // Once this proposal's own press made it, the stored change reads as
    // done (E19).
    made.landed = vec![0];
    assert_eq!(fx.statuses(&made), [Status::AlreadySo, Status::Open]);
    assert_eq!(fx.all(&made).verdicts, [Verdict::AlreadySo, Verdict::Apply]);
}

#[test]
fn a_boards_default_carries_its_provider_as_set_default_tier_does() {
    let mut fx = Fx::new();
    fx.board.tiers.push(tier(
        "01REVIEWER",
        "reviewer",
        AgentProvider::Codex,
        "gpt-6.2-astra",
        Effort::High,
    ));
    let default_of = |b: &Board, m: &MachineTiers| Book::new(m, b).default_tier().id;

    let p = fx.proposal(json!([{ "default_tier": "reviewer", "scope": "board" }]));
    let set = fx.all(&p);
    assert_eq!(set.board.default_tier.as_deref(), Some("01REVIEWER"));
    assert_eq!(set.board.agent_provider, AgentProvider::Codex);
    assert_eq!(default_of(&set.board, &set.machine), "01REVIEWER");
    fx.land(&set);
    assert_eq!(fx.statuses(&p), [Status::AlreadySo]);

    // Cleared, the provider goes back with it: a stale Codex would keep the
    // board on the built-in codex (`Book::board_default`).
    let clear = fx.proposal(json!([{ "default_tier": null, "scope": "board" }]));
    assert_eq!(row(&clear, 0, &fx.world()).before, "reviewer");
    let cleared = fx.all(&clear);
    assert_eq!(
        (cleared.board.default_tier.clone(), cleared.board.agent_provider),
        (None, AgentProvider::ClaudeCode)
    );
    assert_eq!(default_of(&cleared.board, &cleared.machine), "claude");

    // To a Claude tier from a Codex one: the provider follows.
    let coder = fx.proposal(json!([{ "default_tier": "coder", "scope": "board" }]));
    assert_eq!(fx.all(&coder).board.agent_provider, AgentProvider::ClaudeCode);

    // A board from before tiers that chose Codex: that is its default.
    let mut legacy = Fx::new();
    legacy.board.agent_provider = AgentProvider::Codex;
    assert_eq!(legacy.refusal(json!([{ "default_tier": "codex", "scope": "board" }])), NOTHING);
    let off = legacy.proposal(json!([{ "default_tier": null, "scope": "board" }]));
    assert_eq!(off.changes[0].base, Base::Value { value: json!("codex") });
    assert_eq!(row(&off, 0, &legacy.world()).before, "codex");
    let plan = legacy.all(&off);
    assert_eq!(plan.board.agent_provider, AgentProvider::ClaudeCode);
    legacy.land(&plan);
    assert_eq!(legacy.statuses(&off), [Status::AlreadySo]);
}

#[test]
fn removing_a_boards_default_tier_leaves_the_board_as_delete_tier_does() {
    let mut fx = Fx::new();
    fx.board.tiers.push(tier("01REVIEWER", "reviewer", AgentProvider::Codex, "", Effort::High));
    fx.board.default_tier = Some("01REVIEWER".into());
    fx.board.agent_provider = AgentProvider::Codex;
    let p = fx.proposal(json!([{ "tier": "reviewer", "scope": "board", "remove": true }]));
    let plan = fx.all(&p);
    // `DeleteTier` clears the default and leaves the provider, so the board
    // falls back on that provider's built-in: the same whoever removed it.
    assert_eq!(
        (plan.board.default_tier.clone(), plan.board.agent_provider),
        (None, AgentProvider::Codex)
    );
    assert_eq!(Book::new(&plan.machine, &plan.board).default_tier().id, "codex");
}

#[test]
fn the_machines_default_is_a_machine_tier_and_never_stores_claude() {
    let mut fx = Fx::new();
    let own = "scout is this board's tier; a machine default is a machine tier";
    assert_eq!(
        fx.refusal(json!([{ "default_tier": "scout", "scope": "machine" }])),
        format!("change 1: {own}")
    );
    assert_eq!(
        fx.refusal(json!([{ "default_tier": SCOUT, "scope": "machine" }])),
        format!("change 1: {own}")
    );
    assert_eq!(
        fx.refusal(json!([
            { "tier": { "name": "verifier", "provider": "codex" }, "scope": "board" },
            { "default_tier": "verifier", "scope": "machine" },
        ])),
        "change 2: verifier is this board's tier; a machine default is a machine tier"
    );
    // A machine tier this proposal makes is one.
    let p = fx.proposal(json!([
        { "tier": { "name": "verifier", "provider": "codex" }, "scope": "machine" },
        { "default_tier": "verifier", "scope": "machine" },
    ]));
    let plan = fx.all(&p);
    assert_eq!(plan.machine.default_tier, plan.machine.tiers.last().map(|t| t.id.clone()));
    // A stored proposal cannot slip a board's tier past the planner either.
    let stored = Proposal {
        changes: vec![Change {
            op: Op::DefaultTier {
                scope: TierScope::Machine,
                id: Some(SCOUT.into()),
                name: "scout".into(),
            },
            base: Base::Value { value: Value::Null },
            why: String::new(),
        }],
        ..Proposal::default()
    };
    assert_eq!(fx.all(&stored).verdicts, [Verdict::Refused(own.into())]);

    // `claude` on the machine is no choice: nothing to do where none is
    // made, and what clears another.
    assert_eq!(fx.refusal(json!([{ "default_tier": "claude", "scope": "machine" }])), NOTHING);
    fx.machine.default_tier = Some(CODER.into());
    let back = fx.proposal(json!([{ "default_tier": "claude", "scope": "machine" }]));
    assert!(
        matches!(&back.changes[0].op, Op::DefaultTier { id: None, name, .. } if name == "claude")
    );
    let plan = fx.all(&back);
    assert_eq!(plan.machine.default_tier, None);
    fx.land(&plan);
    assert_eq!(fx.statuses(&back), [Status::AlreadySo]);
    // A file that says `claude` reads as none too.
    fx.machine.default_tier = Some("claude".into());
    assert_eq!(fx.statuses(&back), [Status::AlreadySo]);
    // A board may choose claude over the machine's default: that is a choice.
    let board = fx.proposal(json!([{ "default_tier": "claude", "scope": "board" }]));
    assert_eq!(fx.all(&board).board.default_tier.as_deref(), Some("claude"));
}

#[test]
fn a_null_in_a_tiers_set_clears_the_field_and_a_tier_is_never_nameless() {
    let mut fx = Fx::new();
    fx.machine.tiers[0].description = "cross-crate refactors".into();
    let p = fx.proposal(json!([{
        "tier": "coder", "scope": "machine",
        "set": { "model": null, "effort": null, "description": null },
    }]));
    assert_eq!(
        lines(&p),
        [
            "tier coder (machine) model default",
            "tier coder (machine) effort default",
            "tier coder (machine) description default",
        ],
        "a null is a change, not a key left out"
    );
    let coder = fx.all(&p).machine.tiers.remove(0);
    assert_eq!(
        (coder.model.as_str(), coder.effort, coder.description.as_str()),
        ("", Effort::Default, "")
    );
    assert_eq!(row(&p, 0, &fx.world()).after, "default");
    let set =
        |fields: Value| fx.refusal(json!([{ "tier": "coder", "scope": "machine", "set": fields }]));
    assert_eq!(set(json!({ "name": null })), "change 1: a tier needs a name");
    assert_eq!(set(json!({ "name": "  " })), "change 1: a tier needs a name");
    assert_eq!(set(json!({ "model": 3 })), "change 1: model is text");
    assert_eq!(set(json!({ "effort": true })), "change 1: effort is text");
    // Already at the default: nothing to change, said as such.
    assert_eq!(
        fx.refusal(json!([{ "tier": "scout", "scope": "board", "set": { "description": null } }])),
        NOTHING
    );
}

#[test]
fn a_column_is_never_placed_before_itself() {
    let fx = Fx::new();
    assert_eq!(
        fx.refusal(json!([{ "column": "TODO", "before": "TODO" }])),
        format!("change 1: {SELF_PLACED}")
    );
    assert_eq!(
        fx.refusal(json!([{ "column": "QA", "add": {}, "before": "QA" }])),
        format!("change 1: {SELF_PLACED}")
    );
    // By its new name too: it is the same column.
    assert_eq!(
        fx.refusal(json!([{ "column": "TODO", "rename": "INBOX" }, { "column": "INBOX", "before": "INBOX" }])),
        format!("change 2: {SELF_PLACED}")
    );
    // A stored one is refused by the planner, not laid as a no-op that
    // could never come to read as applied.
    let todo = ColRef::Name("TODO".into());
    let stored = Proposal {
        changes: vec![Change {
            op: Op::PlaceColumn { col: todo.clone(), before: Some(todo) },
            base: Base::Value { value: json!("IN PROGRESS") },
            why: String::new(),
        }],
        ..Proposal::default()
    };
    assert_eq!(fx.statuses(&stored), [Status::Open]);
    let plan = fx.all(&stored);
    assert_eq!(plan.verdicts, [Verdict::Refused(SELF_PLACED.into())]);
    assert!(!plan.stands());
}

#[test]
fn a_rule_whose_target_is_gone_is_held_not_open() {
    let mut fx = Fx::new();
    fx.board.add_column("QA".into(), None).unwrap();
    let p = fx.proposal(json!([{ "column": "TODO", "set": { "on_done": "QA" } }]));
    assert_eq!(fx.statuses(&p), [Status::Open]);
    // The person removes the column the rule would send tickets to.
    fx.board.delete_column("QA").unwrap();
    assert_eq!(fx.statuses(&p), [Status::Held("no such column: QA".into())]);
    assert!(blocked(&p, &fx.all(&p), &fx.world(), "claude").is_some());
    // A target this proposal has yet to make is still open, by the name it
    // will get.
    let made = fx.proposal(
        json!([{ "column": "QA", "add": {} }, { "column": "TODO", "set": { "on_done": "QA" } }]),
    );
    assert_eq!(fx.statuses(&made), [Status::Open, Status::Open]);
}

#[test]
fn a_place_before_a_column_yet_to_be_made_still_notices_a_move() {
    let mut fx = Fx::new();
    let p =
        fx.proposal(json!([{ "column": "QA", "add": {} }, { "column": "TODO", "before": "QA" }]));
    assert_eq!(lines(&p), ["column QA last", "column TODO before QA"]);
    assert_eq!(fx.statuses(&p), [Status::Open, Status::Open]);
    // The person moves TODO themselves before applying.
    fx.board.reorder_column("TODO", Some("DONE")).unwrap();
    assert_eq!(fx.statuses(&p)[1], Status::Held("moved since".into()));
    fx.board.reorder_column("TODO", Some("IN PROGRESS")).unwrap();
    assert_eq!(fx.statuses(&p)[1], Status::Open);
    let plan = fx.all(&p);
    assert_eq!(order_strip(&plan.board, "TODO"), "IN PROGRESS  REVIEW  DONE  ‹TODO›  QA");
    fx.land(&plan);
    let p = Proposal { landed: vec![0], ..p };
    assert_eq!(fx.statuses(&p), [Status::AlreadySo, Status::AlreadySo]);
}

#[test]
fn a_default_naming_a_new_tier_keeps_its_key_across_a_renewal() {
    let fx = Fx::new();
    let changes = json!([
        { "tier": { "name": "verifier", "provider": "codex" }, "scope": "board" },
        { "default_tier": "verifier", "scope": "board" },
    ]);
    let (old, new) = (fx.proposal(changes.clone()), fx.proposal(changes));
    assert_ne!(
        old.changes[1].op, new.changes[1].op,
        "each build's default names its own minted id"
    );
    assert_eq!(old.keys(), new.keys());
    assert!(renew(&old, &new).is_empty(), "nothing is new in the renewal");
    // A default naming a tier that was there is known by that id.
    let coder = fx.proposal(json!([{ "default_tier": "coder", "scope": "board" }]));
    let scout = fx.proposal(json!([{ "default_tier": "scout", "scope": "board" }]));
    assert_ne!(coder.key(0), scout.key(0));
    assert_eq!(coder.key(7), "", "no such change");
}

/// A row is as wide as it is drawn: a wide character takes two cells and a
/// combining mark none, which stays on its letter's row.
#[test]
fn a_row_is_cut_by_its_cells() {
    assert_eq!(wrap("界界界 界界界 界界", 8), ["界界界", "界界界", "界界"]);
    assert_eq!(wrap(&"界".repeat(9), 9), ["界界界界", "界界界界", "界"]);
    assert_eq!(wrap(&"e\u{301}".repeat(9), 8), ["e\u{301}".repeat(8), "e\u{301}".into()]);
}

#[test]
fn a_line_that_ends_in_spaces_wraps_to_no_blank_row() {
    let padded = format!("{}{}", "word ".repeat(8), " ".repeat(30));
    let rows = diff_rows("", &padded, 40, 0);
    assert_eq!(
        rows.iter().map(|r| (r.mark, r.text.as_str())).collect::<Vec<_>>(),
        [(Mark::Hunk, "line 1"), (Mark::Add, "word word word word word word word word")]
    );
    assert_eq!(wrap("", 40), [""], "an empty line is still a row");
    assert_eq!(wrap(&"x".repeat(45), 40).len(), 2);
    assert!(wrap(&format!("{} tail   ", "y".repeat(40)), 40).iter().all(|r| !r.trim().is_empty()));
}

#[test]
fn a_question_back_on_an_earlier_revision_quotes_that_revisions_reason() {
    let ask: AskSpec = serde_json::from_value(json!({ "kind": KIND, "why": "x" })).unwrap();
    let earlier = OpenHand {
        id: "01HAND".into(),
        reason: "Set up a QA lane".into(),
        details: AskState { ask: Some(ask.clone()), revision: 1, ..AskState::default() },
        ..OpenHand::default()
    };
    let hand = OpenHand {
        id: "01HAND".into(),
        reason: "Set up a VERIFY lane".into(),
        details: AskState {
            ask: Some(ask),
            revision: 2,
            history: vec![earlier],
            ..AskState::default()
        },
        ..OpenHand::default()
    };
    let about = |revision: u64| -> HandResponse {
        serde_json::from_value(
            json!({ "kind": "clarify", "text": "Why two columns?", "revision": revision }),
        )
        .unwrap()
    };
    assert_eq!(
        person_hand::compose_answer(&hand, &about(1)),
        "setup proposal 01HAND · revision 1\n> Set up a QA lane\n\nThe person asks:\nWhy two columns?\n\nUpdate this proposal or withdraw it if resolved."
    );
    assert_eq!(
        person_hand::compose_answer(&hand, &about(2)),
        "setup proposal 01HAND · revision 2\n> Set up a VERIFY lane\n\nThe person asks:\nWhy two columns?\n\nUpdate this proposal or withdraw it if resolved."
    );
}

// ------------------------------------------------------------ undo (S5)

/// Apply every change of `p` as the daemon does: each written change's
/// pre-image read first, then the writes landed.
fn apply_recording(fx: &mut Fx, p: &Proposal) -> (Vec<usize>, Vec<(usize, Value)>) {
    let plan = fx.all(p);
    assert!(plan.stands(), "{:?}", plan.verdicts);
    let written: Vec<usize> =
        (0..p.changes.len()).filter(|&i| plan.verdicts[i] == Verdict::Apply).collect();
    // A column it makes keeps its settings as made, as the daemon saves.
    let pre = written
        .iter()
        .map(|&i| match made_image(p, i, &plan.board) {
            Value::Null => (i, pre_image(p, i, &fx.world())),
            made => (i, made),
        })
        .collect();
    fx.land(&plan);
    (written, pre)
}

/// The undo of what `apply_recording` wrote, planned against the board now.
fn undo_plan(fx: &Fx, p: &Proposal, written: &[usize], pre: &[(usize, Value)]) -> (Undo, Plan) {
    let u = undo(ulid::Ulid::nil(), p, written, pre, &fx.world());
    let plan = plan_undo(&u, &fx.world());
    (u, plan)
}

/// A board's columns as a person reads them: names in order, settings.
fn shape(b: &Board) -> Vec<(String, ColumnSettings)> {
    b.sorted_columns().iter().map(|c| (c.name.clone(), c.settings.clone())).collect()
}

#[test]
fn undo_puts_back_every_kind_of_change_the_lane_applied() {
    let mut fx = Fx::new();
    fx.doc = "# Board\n- merge when green".into();
    let mut picked = ticket("T-41", "TODO");
    picked.tier = Some(SCOUT.into());
    let done = ticket("T-7", "DONE");
    let done_id = done.id;
    fx.board.tickets = vec![picked, done];
    let before = (shape(&fx.board), fx.board.tiers.clone(), fx.machine.clone(), fx.doc.clone());
    let provider = fx.board.agent_provider;
    let changes = lane();
    let mut changes = changes.as_array().unwrap().clone();
    changes[6] = json!({ "crown_doc": "board", "text": "# Board\n- verify before DONE\n",
                         "base": stamp(&fx.doc) });
    let p = fx.proposal(Value::Array(changes));
    let (written, pre) = apply_recording(&mut fx, &p);
    assert_eq!(written.len(), p.changes.len());
    assert_ne!(shape(&fx.board), before.0);

    let (u, plan) = undo_plan(&fx, &p, &written, &pre);
    assert!(plan.stands(), "{:?}\n{:#?}", plan.verdicts, lines(&u.proposal));
    assert!(plan.verdicts.iter().all(|v| *v == Verdict::Apply), "{:?}", plan.verdicts);
    fx.land(&plan);
    assert_eq!(shape(&fx.board), before.0);
    assert_eq!(fx.board.tiers, before.1, "scout back under its id, verifier gone");
    assert_eq!(fx.board.default_tier, None);
    assert_eq!(fx.board.agent_provider, provider);
    assert_eq!(fx.machine, before.2);
    assert_eq!(fx.doc, before.3);
    assert_eq!(
        fx.board.ticket(done_id).unwrap().column,
        "DONE",
        "the rename's ticket follows back"
    );
    let words = undone_words(&u, &plan, &fx.world());
    assert!(
        words.starts_with(&format!("Undone {n} of {n}.", n = u.proposal.changes.len())),
        "{words}"
    );
    assert!(words.contains("tickets that had picked scout keep the default"), "{words}");
}

#[test]
fn a_removed_first_column_comes_back_first_with_its_settings() {
    let mut fx = Fx::new();
    fx.board.add_column("FIRST".into(), None).unwrap();
    fx.board.reorder_column("FIRST", Some("TODO")).unwrap();
    let mut s = ColumnSettings::default();
    for (k, v) in [
        ("description", json!("the inbox")),
        ("arrives_env", json!("prod")),
        ("arrives_on", json!("deployed")),
        ("collapsed", json!(true)),
    ] {
        s = with_setting(&s, k, &v).unwrap();
    }
    fx.board.set_column_settings("FIRST", s).unwrap();
    fx.set("REVIEW", |s| s.on_merged = Some("FIRST".into()));
    let before = shape(&fx.board);
    let p = fx.proposal(json!([{ "column": "FIRST", "remove": true }]));
    for strip in [false, true] {
        let mut fx = Fx { board: fx.board.clone(), ..Fx::new() };
        let (written, mut pre) = apply_recording(&mut fx, &p);
        if strip {
            // A pre-image saved before neighbours were: its place alone.
            for (_, v) in &mut pre {
                let m = v.as_object_mut().unwrap();
                m.remove("after");
                m.remove("before");
            }
        }
        let (u, plan) = undo_plan(&fx, &p, &written, &pre);
        assert!(plan.stands(), "{:?}", plan.verdicts);
        fx.land(&plan);
        let mut want = before.clone();
        // Pruned by the removal from another column: said, not restored.
        want.iter_mut().find(|(n, _)| n == "REVIEW").unwrap().1.on_merged = None;
        assert_eq!(shape(&fx.board), want, "strip {strip}");
        assert!(u.lost.iter().any(|l| l.contains("sent tickets to FIRST")), "{:?}", u.lost);
    }
}

#[test]
fn a_removed_stacked_column_comes_back_stacked_in_its_place() {
    let mut fx = Fx::new();
    fx.set("REVIEW", |s| s.stacked = true);
    let before = shape(&fx.board);
    let p = fx.proposal(json!([{ "column": "REVIEW", "remove": true }]));
    let (written, pre) = apply_recording(&mut fx, &p);
    let (_, plan) = undo_plan(&fx, &p, &written, &pre);
    assert!(plan.stands(), "{:?}", plan.verdicts);
    fx.land(&plan);
    let names = |s: &[(String, ColumnSettings)]| s.iter().map(|c| c.0.clone()).collect::<Vec<_>>();
    assert_eq!(names(&shape(&fx.board)), names(&before));
    assert!(fx.settings("REVIEW").stacked);
}

#[test]
fn a_board_version_of_a_machine_tier_is_removed_whole_on_undo() {
    let mut fx = Fx::new();
    let p = fx.proposal(json!([
        { "tier": "coder", "scope": "board", "set": { "model": "sonnet", "effort": "low" } }
    ]));
    let before = fx.board.tiers.clone();
    let (written, pre) = apply_recording(&mut fx, &p);
    assert!(pre.iter().all(|(_, v)| v.is_null()), "the board had no coder of its own");
    assert!(fx.board.tiers.iter().any(|t| t.id == CODER));
    let (u, plan) = undo_plan(&fx, &p, &written, &pre);
    assert_eq!(u.proposal.changes.len(), 1, "{:#?}", lines(&u.proposal));
    fx.land(&plan);
    assert_eq!(fx.board.tiers, before);

    // Edited since by the person: the board's copy is left.
    let mut fx = Fx::new();
    let (written, pre) = apply_recording(&mut fx, &p);
    fx.board.tiers.iter_mut().find(|t| t.id == CODER).unwrap().model = "haiku".into();
    let (_, plan) = undo_plan(&fx, &p, &written, &pre);
    assert!(!plan.verdicts.contains(&Verdict::Apply), "{:?}", plan.verdicts);
}

#[test]
fn a_codex_boards_default_comes_back_codex() {
    let mut fx = Fx::new();
    fx.board.agent_provider = AgentProvider::Codex;
    let was = default_id(&fx.board, &fx.machine, TierScope::Board);
    let p = fx.proposal(json!([{ "default_tier": "scout", "scope": "board" }]));
    let (written, pre) = apply_recording(&mut fx, &p);
    assert_eq!(fx.board.agent_provider, AgentProvider::ClaudeCode);
    let (_, plan) = undo_plan(&fx, &p, &written, &pre);
    fx.land(&plan);
    assert_eq!(fx.board.agent_provider, AgentProvider::Codex);
    assert_eq!(default_id(&fx.board, &fx.machine, TierScope::Board), was);
}

#[test]
fn an_edit_made_since_apply_is_left_and_named_and_the_rest_undone() {
    let mut fx = Fx::new();
    let review = fx.settings("REVIEW");
    let p = fx.proposal(json!([
        { "column": "REVIEW", "set": { "description": "read twice", "train": "rebase" } }
    ]));
    let (written, pre) = apply_recording(&mut fx, &p);
    fx.set("REVIEW", |s| s.description = Some("mine".into()));
    let (u, plan) = undo_plan(&fx, &p, &written, &pre);
    assert!(plan.stands());
    assert_eq!(plan.verdicts.iter().filter(|v| **v == Verdict::Apply).count(), 1);
    fx.land(&plan);
    assert_eq!(fx.settings("REVIEW").train, review.train);
    assert_eq!(fx.settings("REVIEW").description.as_deref(), Some("mine"));
    let words = undone_words(&u, &plan, &fx.world());
    assert!(words.starts_with("Undone 1 of 2."), "{words}");
    assert!(words.contains("left as it is: REVIEW description"), "{words}");

    // Everything put back by hand already: nothing for an undo to write.
    let mut fx = Fx::new();
    let (written, pre) = apply_recording(&mut fx, &p);
    let back = review.clone();
    fx.set("REVIEW", |s| *s = back);
    let (_, plan) = undo_plan(&fx, &p, &written, &pre);
    assert!(!plan.verdicts.contains(&Verdict::Apply), "{:?}", plan.verdicts);
}

#[test]
fn a_rename_and_a_setting_on_the_renamed_column_undo_in_either_order() {
    for changes in [
        json!([{ "column": "REVIEW", "rename": "VERIFY" },
               { "column": "VERIFY", "set": { "train": "rebase" } }]),
        json!([{ "column": "REVIEW", "set": { "train": "rebase" } },
               { "column": "REVIEW", "rename": "VERIFY" }]),
    ] {
        let mut fx = Fx::new();
        fx.board.tickets = vec![ticket("T-9", "REVIEW")];
        let before = shape(&fx.board);
        let p = fx.proposal(changes);
        let (written, pre) = apply_recording(&mut fx, &p);
        assert!(fx.board.column("VERIFY").is_some());
        let (u, plan) = undo_plan(&fx, &p, &written, &pre);
        assert!(plan.stands(), "{:?} {:#?}", plan.verdicts, lines(&u.proposal));
        fx.land(&plan);
        assert_eq!(shape(&fx.board), before, "{:#?}", lines(&u.proposal));
        assert_eq!(fx.board.tickets[0].column, "REVIEW");
    }
}

#[test]
fn a_rule_naming_a_removed_column_points_at_it_again_once_it_is_back() {
    let mut fx = Fx::new();
    fx.board.add_column("Z".into(), Some("REVIEW")).unwrap();
    fx.set("REVIEW", |s| s.on_merged = Some("Z".into()));
    let before = shape(&fx.board);
    let p = fx.proposal(json!([
        { "column": "REVIEW", "set": { "on_merged": null } },
        { "column": "Z", "remove": true },
    ]));
    let (written, pre) = apply_recording(&mut fx, &p);
    assert!(fx.board.column("Z").is_none());
    let (u, plan) = undo_plan(&fx, &p, &written, &pre);
    assert!(plan.stands(), "{:?} {:#?}", plan.verdicts, lines(&u.proposal));
    fx.land(&plan);
    assert_eq!(shape(&fx.board), before, "{:#?}", lines(&u.proposal));
}

#[test]
#[expect(clippy::manual_contains, reason = "keep the original regression assertion")]
fn a_new_column_undone_goes_with_what_was_set_on_it_and_holds_while_it_has_tickets() {
    let mut fx = Fx::new();
    let before = shape(&fx.board);
    let p = fx.proposal(json!([
        { "column": "QA", "add": { "after": "REVIEW" }, "set": { "requires_merge": true } },
        { "column": "REVIEW", "set": { "on_merged": "QA" } },
    ]));
    let (written, pre) = apply_recording(&mut fx, &p);
    let (u, _) = undo_plan(&fx, &p, &written, &pre);
    assert_eq!(
        lines(&u.proposal),
        lines(&u.proposal)
            .into_iter()
            .filter(|l| !l.starts_with("QA requires"))
            .collect::<Vec<_>>(),
        "the new column's own setting goes with it"
    );
    let mut held = Fx { board: fx.board.clone(), ..Fx::new() };
    held.board.tickets = vec![ticket("T-3", "QA")];
    let (_, plan) = undo_plan(&held, &p, &written, &pre);
    assert!(plan.verdicts.iter().any(|v| *v == Verdict::Skipped), "QA holds a ticket: left");
    let (_, plan) = undo_plan(&fx, &p, &written, &pre);
    fx.land(&plan);
    assert_eq!(shape(&fx.board), before);
}

/// Review fix (T-1647 HOLD 1): the board's copy of a machine tier is
/// matched whole, as Apply wrote it. A field the proposal never touched,
/// edited since, holds the removal and the person's words stay; so does a
/// machine tier removed since, leaving the board's copy as the only one.
#[test]
fn a_board_copy_edited_on_another_field_or_left_alone_is_held_whole() {
    let p = Fx::new().proposal(json!([
        { "tier": "coder", "scope": "board", "set": { "model": "sonnet" } }
    ]));

    let mut fx = Fx::new();
    let (written, pre) = apply_recording(&mut fx, &p);
    fx.board.tiers.iter_mut().find(|t| t.id == CODER).unwrap().description = "mine".into();
    let (u, plan) = undo_plan(&fx, &p, &written, &pre);
    assert!(!plan.verdicts.contains(&Verdict::Apply), "{:?}", plan.verdicts);
    fx.land(&plan);
    let copy = fx.board.tiers.iter().find(|t| t.id == CODER).expect("the board's copy stays");
    assert_eq!(copy.description, "mine");
    assert!(undone_words(&u, &plan, &fx.world()).contains("left as it is"));

    let mut fx = Fx::new();
    let (written, pre) = apply_recording(&mut fx, &p);
    fx.machine.tiers.retain(|t| t.id != CODER);
    let (_, plan) = undo_plan(&fx, &p, &written, &pre);
    assert!(!plan.verdicts.contains(&Verdict::Apply), "{:?}", plan.verdicts);
    fx.land(&plan);
    assert!(fx.board.tiers.iter().any(|t| t.id == CODER), "the only coder left stays");
}

fn tag_item(name: &str, group: u8) -> Value {
    json!({"tag":{"name":name,"group":group}})
}

#[test]
fn tag_proposal_e2_identifies_the_group_and_exact_name() {
    let mut fx = Fx::new();
    let qa = tag_item("QA", 2);
    fx.board.register_tag(3, "QA").unwrap();
    assert!(fx.refusal(json!([qa, qa])).contains("repeats"));
    let p = fx.proposal(json!([qa]));
    assert!(fx.all(&p).board.tag_def(2, "QA").is_some());
    fx.board.register_tag(2, "QA").unwrap();
    assert_eq!(fx.refusal(json!([qa])), NOTHING);
}

#[test]
fn tag_proposal_e3_rejects_invalid_input_and_overbooking() {
    let mut fx = Fx::new();
    for invalid in [
        tag_item(" ", 1),
        tag_item("1234567890123456789012345", 1),
        tag_item(&"é".repeat(13), 1),
        tag_item("Q\u{202e}A", 1),
        tag_item("QA", 0),
        tag_item("QA", 11),
        json!({"tag":{"name":"QA","group":2,"remove":true}}),
    ] {
        assert!(fx.build(json!([invalid])).is_err());
    }
    for n in 1..10 {
        fx.board.register_tag(2, &n.to_string()).unwrap();
    }
    assert!(fx.refusal(json!([tag_item("QA", 2), tag_item("QB", 2)])).contains("full"));
    let p = fx.proposal(json!([tag_item(" QA ", 2)]));
    assert!(fx.all(&p).board.tag_def(2, "QA").is_some());
    let limit = "é".repeat(12);
    let p = fx.proposal(json!([tag_item(&format!(" {limit} "), 10)]));
    assert!(fx.all(&p).board.tag_def(10, &limit).is_some());
}

#[test]
fn tag_proposal_e4_rechecks_the_current_registry() {
    let mut fx = Fx::new();
    let p = fx.proposal(json!([tag_item("QA", 2)]));
    fx.board.register_tag(1, "OTHER").unwrap();
    assert!(fx.all(&p).board.tag_def(1, "OTHER").is_some());
    for n in 0..10 {
        fx.board.register_tag(2, &n.to_string()).unwrap();
    }
    assert!(!fx.all(&p).stands());
    fx.board.forget_tag(2, "0");
    fx.board.register_tag(2, "QA").unwrap();
    assert_eq!(fx.statuses(&p), vec![Status::AlreadySo]);
}

#[test]
fn tag_proposal_e5_only_a_kept_addition_lands() {
    let fx = Fx::new();
    let p = fx.proposal(json!([tag_item("QA", 2), tag_item("LATER", 1)]));
    let persisted = serde_json::from_value(serde_json::to_value(p).unwrap()).unwrap();
    let candidate = plan(&persisted, &[true, false], &fx.world());
    assert!(candidate.board.tag_def(2, "QA").is_some());
    assert!(candidate.board.tag_def(1, "LATER").is_none());
    assert!(fx.board.tags.is_empty());
}

#[test]
fn undo_removes_a_proposed_tag_after_its_own_blocker_is_cleared() {
    for (independent, tinted) in [(false, false), (true, false), (false, true)] {
        let mut fx = Fx::new();
        let tag = crate::board::TagRef { name: "Manual verification".into(), group: 2 };
        let p = fx.proposal(json!([
            tag_item(&tag.name, tag.group),
            {"column":"DONE", "set":{"blocked_tags":[tag]}}
        ]));
        let hand = ulid::Ulid::new();
        let mut applied = fx.all(&p);
        assert_eq!(applied.verdicts, [Verdict::Apply, Verdict::Apply]);
        applied.mark_new_tags(&p, hand);
        fx.land(&applied);
        if independent {
            fx.set("TODO", |s| s.blocked_tags.push(tag.clone()));
        }
        if tinted {
            fx.board.set_tag_color(tag.group, &tag.name, 3).unwrap();
        }
        let u = undo(hand, &p, &[0, 1], &[], &fx.world());
        let back = plan_undo(&u, &fx.world());
        assert!(back.stands());
        assert!(back.board.column("DONE").unwrap().settings.blocked_tags.is_empty());
        assert_eq!(back.applied(), if independent || tinted { 1 } else { 2 });
        assert_eq!(back.board.tag_def(tag.group, &tag.name).is_some(), independent || tinted);
        if tinted {
            let receipt = undone_words(&u, &back, &fx.world());
            assert!(receipt.contains("Manual verification was edited"), "{receipt}");
            assert!(!receipt.contains("a column blocks entry"), "{receipt}");
        }
        assert_eq!(
            back.board.column("TODO").unwrap().settings.blocked_tags.contains(&tag),
            independent
        );
    }
}

#[test]
fn tag_proposal_e6_undo_preserves_edits_and_wearers() {
    let mut fx = Fx::new();
    let p = fx.proposal(json!([tag_item("QA", 2)]));
    let hand = ulid::Ulid::new();
    let mut plan = fx.all(&p);
    plan.mark_new_tags(&p, hand);
    fx.land(&plan);
    let u = undo(hand, &p, &[0], &[], &fx.world()).proposal;
    assert!(fx.all(&u).board.tags.is_empty());
    let mut t = ticket("T-1", "TODO");
    t.set_tag(2, Some("QA".into()));
    fx.board.tickets.push(t);
    assert!(matches!(status(&u, 0, &fx.world()), Status::Held(_)));
    fx.board.tickets[0].archived = serde_json::from_value(json!({"at":"@0"})).unwrap();
    assert!(matches!(status(&u, 0, &fx.world()), Status::Held(_)));
    fx.board.tickets.clear();
    fx.board.columns[0]
        .settings
        .blocked_tags
        .push(crate::board::TagRef { group: 2, name: "QA".into() });
    assert!(matches!(status(&u, 0, &fx.world()), Status::Held(_)));
    fx.board.columns[0].settings.blocked_tags.clear();
    fx.board.set_tag_color(2, "QA", 3).unwrap();
    assert!(matches!(status(&u, 0, &fx.world()), Status::Held(_)));
    fx.board.forget_tag(2, "QA");
    fx.board.register_tag(2, "QA").unwrap();
    assert!(
        matches!(status(&u, 0, &fx.world()), Status::Held(_)),
        "the person's replacement can be identical to the original"
    );
}

#[test]
fn shared_tag_impact_follows_the_owner_record_boundary() {
    let mut fx = Fx::new();
    let local_only = fx.proposal(json!([tag_item("LOCAL", 10)]));
    assert!(impact(&local_only, 0, &fx.world(), true).is_empty());
    for n in 0..crate::team::MAX_BOARD_TAGS - 1 {
        fx.board.register_tag((n / 10 + 1) as u8, &n.to_string()).unwrap();
    }
    let p = fx.proposal(json!([tag_item("FIRST", 9), tag_item("NEXT", 9)]));
    assert_eq!(impact(&p, 0, &fx.world(), true), [Impact::Shared]);
    assert!(impact(&p, 1, &fx.world(), true).is_empty());
}

// ------------------------------------------------- plain lines (T-1836)

/// Each line as the board draws it: an indent, `what`, then `before → after`
/// or `after` alone.
fn drawn(ls: &[Line]) -> Vec<String> {
    ls.iter()
        .map(|l| {
            let lead = if l.indent { "    " } else { "" };
            let change = match (l.before.is_empty(), l.after.is_empty()) {
                (_, true) => String::new(),
                (true, false) => format!("  {}", l.after),
                (false, false) => format!("  {} → {}", l.before, l.after),
            };
            let what = if l.indent && !l.after.is_empty() && l.before.is_empty() {
                format!("{}:", l.what)
            } else {
                l.what.clone()
            };
            format!("{lead}{what}{change}")
        })
        .collect()
}

#[test]
fn a_new_column_reads_where_it_stands_with_its_settings_under_it_t1836() {
    let fx = Fx::new();
    let p = fx.proposal(json!([
        { "column": "QA", "add": { "after": "REVIEW" }, "set": { "train": "merge", "on_merged": "DONE" } },
        { "crown_doc": "board", "text": "- Send a finished ticket to QA\n- Tag QA on ci/\n- Never merge QA yourself", "base": "absent" },
    ]));
    let plan = fx.all(&p);
    let ls = super::lines(&p, &fx.world(), &plan.board, "claude", false);
    assert_eq!(
        drawn(&ls),
        [
            "New column QA  between REVIEW and DONE",
            "    After its branch merges:  moves to DONE",
            "    Auto merge:  auto-merge",
            "claude's rules for this board  CROWN.md ∙ 3 lines added",
        ]
    );
    assert!(ls[0].head && !ls[0].indent && ls[1].indent);
    assert_eq!(ls[3].doc, Some(CrownScope::Board));
    assert!(ls.iter().all(|l| l.state == LineState::Open));
    assert_eq!(
        notes(&p, &fx.world(), false),
        ["After approving, QA merges branches and moves tickets to DONE without asking you."]
    );
    assert_eq!(blocked(&p, &plan, &fx.world(), "claude"), None);
}

/// T-2065: a crown's proposed `on_ticked` reads as the move rule it is.
#[test]
fn a_last_box_ticked_rule_reads_as_a_move_t2065() {
    let mut fx = Fx::new();
    let p = fx.proposal(json!([{ "column": "IN PROGRESS", "set": { "on_ticked": "DONE" } }]));
    let ls = super::lines(&p, &fx.world(), &fx.all(&p).board, "claude", false);
    assert_eq!(drawn(&ls), ["IN PROGRESS ∙ After its last box is ticked  stays → moves to DONE"]);
}

#[test]
fn an_existing_columns_setting_reads_before_and_after_and_two_share_a_heading_t1836() {
    let mut fx = Fx::new();
    let one = fx.proposal(json!([{ "column": "TODO", "set": { "train": "merge" } }]));
    let ls = super::lines(&one, &fx.world(), &fx.all(&one).board, "claude", false);
    assert_eq!(drawn(&ls), ["TODO ∙ Auto merge  off → auto-merge"]);
    let two = fx.proposal(json!([
        { "column": "IN PROGRESS", "set": { "train": "merge", "on_merged": "DONE" } },
        { "column": "TODO", "set": { "width": "l" } },
    ]));
    let ls = super::lines(&two, &fx.world(), &fx.all(&two).board, "claude", false);
    assert_eq!(
        drawn(&ls),
        [
            "IN PROGRESS",
            "    After its branch merges  stays → moves to DONE",
            "    Auto merge  rebase asks → auto-merge",
            "TODO ∙ Width  M → L",
        ]
    );
    // Moved since the crown asked: the line says what is there now, and
    // Approve is off.
    fx.set("IN PROGRESS", |s| s.train = TrainReach::Off);
    let ls = super::lines(&two, &fx.world(), &fx.all(&two).board, "claude", false);
    assert_eq!(ls[2].state, LineState::Changed("now off".into()));
    assert!(blocked(&two, &fx.all(&two), &fx.world(), "claude").is_some());
    // Already as proposed: grey, never a block.
    fx.set("IN PROGRESS", |s| s.train = TrainReach::Merge);
    let ls = super::lines(&two, &fx.world(), &fx.all(&two).board, "claude", false);
    assert_eq!(ls[2].state, LineState::AlreadySo);
    assert_eq!(blocked(&two, &fx.all(&two), &fx.world(), "claude"), None);
}

#[test]
fn scope_and_team_words_ride_on_the_line_and_in_one_sentence_t1836() {
    let fx = Fx::new();
    let p = fx.proposal(json!([
        { "default_tier": "coder", "scope": "machine" },
        tag_item("QA", 2),
        { "column": "TODO", "set": { "claude_mode": "auto" } },
    ]));
    let ls = super::lines(&p, &fx.world(), &fx.all(&p).board, "claude", true);
    assert_eq!(ls[0].what, "Default tier on every board");
    assert_eq!(ls[1].what, "New tag QA");
    assert_eq!(ls[1].after, "in group 2, shared with your team");
    let said = notes(&p, &fx.world(), true);
    assert!(said.contains(&"This changes every board on this machine.".to_string()), "{said:?}");
    assert!(said.iter().any(|s| s.starts_with("Agents in TODO ask you less: Mode ")), "{said:?}");
    assert!(said.contains(&"The people this board is shared with see these changes.".to_string()));
}

#[test]
fn the_two_offer_settings_read_apart_t1836() {
    let (a, b) = (spec("reclaim").unwrap(), spec("offers").unwrap());
    assert_ne!(a.label, b.label);
    let labels: Vec<&str> = SETTINGS.iter().map(|s| s.label).collect();
    let mut once = labels.clone();
    once.sort_unstable();
    once.dedup();
    assert_eq!(once.len(), labels.len(), "every setting reads by its own name");
}

// ------------------------------------------------------- T-1836 review

/// Approve names what its screen showed: the stamp moves with the words a
/// line says, a new column's place among them, so a column added beside it
/// after the sheet was drawn stops an Approve made from the old sheet.
#[test]
fn the_shown_stamp_moves_with_a_new_columns_place() {
    let mut fx = Fx::new();
    let p = fx.proposal(json!([{ "column": "QA", "add": { "after": "REVIEW" } }]));
    let drawn = shown_stamp(1, &p, &fx.all(&p), &fx.world(), false);
    assert_eq!(
        drawn,
        shown_stamp(1, &p, &fx.all(&p), &fx.world(), false),
        "the same screen, the same stamp"
    );
    let place = |fx: &Fx| {
        let plan = fx.all(&p);
        crate::proposal::lines(&p, &fx.world(), &plan.board, "claude", false)[0].after.clone()
    };
    assert_eq!(place(&fx), "between REVIEW and DONE");
    fx.board.add_column("HOTFIX".into(), Some("REVIEW")).unwrap();
    assert_eq!(place(&fx), "between REVIEW and HOTFIX");
    assert_ne!(shown_stamp(1, &p, &fx.all(&p), &fx.world(), false), drawn);
    // And a `CROWN.md` that came and went: shown already so, now absent.
    let mut fx = Fx::new();
    let p = fx.proposal(json!([{ "crown_doc": "board", "text": "QA rules", "base": "absent" }]));
    fx.doc = "QA rules".into();
    assert_eq!(fx.statuses(&p), [Status::AlreadySo]);
    let drawn = shown_stamp(1, &p, &fx.all(&p), &fx.world(), false);
    fx.doc.clear();
    assert_ne!(shown_stamp(1, &p, &fx.all(&p), &fx.world(), false), drawn);
}

/// What Approve writes of a tier is on the sheet: a new tier's description,
/// and the tickets a removed tier sends back to the default, which Undo
/// cannot pick again.
#[test]
fn a_tiers_description_and_its_tickets_lost_pick_are_on_the_sheet() {
    let mut fx = Fx::new();
    let mut picked = ticket("T-1", "TODO");
    picked.tier = Some(SCOUT.into());
    let mut also = ticket("T-5", "TODO");
    also.tier = Some(SCOUT.into());
    fx.board.tickets = vec![picked, also, ticket("T-7", "TODO")];
    let p = fx.proposal(json!([
        { "tier": { "name": "verifier", "provider": "codex", "description": "cold reads of a finished diff" }, "scope": "board" },
        { "tier": "scout", "scope": "board", "remove": true },
    ]));
    let plan = fx.all(&p);
    let ls = crate::proposal::lines(&p, &fx.world(), &plan.board, "claude", false);
    assert!(
        ls.iter().any(|l| l.indent
            && l.what == "Description"
            && l.after == "cold reads of a finished diff"),
        "{ls:?}"
    );
    let notes = crate::proposal::notes(&p, &fx.world(), false);
    assert!(
        notes.contains(&"T-1 and T-5 picked scout and go back to the default tier; Undo does not pick it again.".to_string()),
        "{notes:?}"
    );
}

/// Undo takes a column away only as Apply left it: the person's later edit
/// holds it, says so, and nothing of theirs is removed.
#[test]
fn undo_never_removes_a_column_the_person_edited_since() {
    let mut fx = Fx::new();
    let p = fx.proposal(
        json!([{ "column": "QA", "add": { "after": "REVIEW" }, "set": { "train": "merge" } }]),
    );
    let (written, pre) = apply_recording(&mut fx, &p);
    fx.set("QA", |s| s.description = Some("a second read".into()));
    let (u, plan) = undo_plan(&fx, &p, &written, &pre);
    assert_eq!(plan.verdicts, [Verdict::Skipped], "left as it is");
    assert!(plan.board.column("QA").is_some_and(|c| c.settings.description.is_some()));
    let words = undone_words(&u, &plan, &fx.world());
    assert!(
        words.contains("left as it is") && words.contains("QA was edited since you approved"),
        "{words}"
    );
    // Untouched, it goes.
    fx.set("QA", |s| s.description = None);
    let (_, plan) = undo_plan(&fx, &p, &written, &pre);
    assert!(plan.stands(), "{:?}", plan.verdicts);
    assert!(plan.board.column("QA").is_none());
}

// ------------------------------------------------------- helpers (T-2036)

fn with_helpers() -> Fx {
    let mut fx = Fx::new();
    let def = |id: &str, name: &str, text: &str| HelperDef {
        id: id.into(),
        name: name.into(),
        text: text.into(),
    };
    fx.board.helpers = vec![
        def("h1", "reviewer", "Read the diff.\nSay what is wrong."),
        def("h2", "docs", "Write."),
    ];
    fx
}

#[test]
fn helpers_are_added_changed_and_removed_and_undo_puts_each_back() {
    let mut fx = with_helpers();
    let before = fx.board.clone();
    let p = fx.proposal(json!([
        {"helper": {"name": " tester ", "text": "Run it.\u{7}\n"}},
        {"helper": "Reviewer", "set": {"name": "critic", "text": "Read the diff.\nBe brief."}},
        {"helper": "docs", "remove": true},
    ]));
    assert_eq!(
        lines(&p),
        [
            "helper tester",
            "helper reviewer name critic",
            "helper reviewer text",
            "helper docs removed"
        ]
    );
    let made = fx.all(&p);
    assert!(made.stands(), "{:?}", made.verdicts);
    let (written, pre) = apply_recording(&mut fx, &p);
    let now: Vec<(&str, &str)> =
        fx.board.helpers.iter().map(|h| (h.name.as_str(), h.text.as_str())).collect();
    assert_eq!(now, [("critic", "Read the diff.\nBe brief."), ("tester", "Run it.")]);
    assert_eq!(fx.board.helpers[0].id, "h1", "a rename keeps the id");
    assert!(
        fx.statuses(&p).iter().all(|s| *s == Status::AlreadySo),
        "a second press writes nothing"
    );

    let (_, plan) = undo_plan(&fx, &p, &written, &pre);
    assert_eq!(plan.board.helpers, before.helpers, "names, prompts and places");

    // A prompt the person edited since is theirs: the undo leaves it.
    fx.board.helpers[0].text = "Mine.".into();
    let (_, plan) = undo_plan(&fx, &p, &written, &pre);
    let kept = plan.board.helpers.iter().find(|h| h.id == "h1").unwrap();
    assert_eq!((kept.name.as_str(), kept.text.as_str()), ("reviewer", "Mine."));
}

#[test]
fn a_helper_a_person_could_not_save_is_refused_when_proposed() {
    let fx = with_helpers();
    let refused = |item: Value| fx.refusal(json!([item]));
    let long = "x".repeat(17);
    for (item, words) in [
        (json!({"helper": {"name": long, "text": "x"}}), "at most 16 characters"),
        (json!({"helper": {"name": "REVIEWER", "text": "x"}}), "already a helper called REVIEWER"),
        (json!({"helper": {"name": "\u{7} ", "text": "x"}}), "a helper needs a name"),
        (json!({"helper": {"name": "tester", "text": " \n"}}), "a helper needs a prompt"),
        (json!({"helper": {"name": "tester"}}), "a helper needs a prompt"),
        (json!({"helper": {"name": "tester", "text": "x", "tier": "opus"}}), "tier is not a field"),
        (json!({"helper": "reviewer", "set": {"name": "docs"}}), "already a helper called docs"),
        (json!({"helper": "reviewer", "set": {"text": ""}}), "a helper needs a prompt"),
        (json!({"helper": "reviewer", "set": {}}), "set is the fields to change"),
        (json!({"helper": "reviewer"}), "set is the fields to change"),
        (
            json!({"helper": "reviewer", "set": {"text": "x"}, "remove": true}),
            "remove takes no set",
        ),
        (json!({"helper": "auditor", "remove": true}), "no helper auditor on this board"),
        (json!({"helper": 3}), "helper is a name"),
    ] {
        let said = refused(item.clone());
        assert!(said.starts_with("change 1: ") && said.contains(words), "{item}: {said}");
    }
    assert_eq!(fx.refusal(json!([{"helper": "docs", "set": {"text": "Write."}}])), NOTHING);
}

#[test]
fn the_sheet_shows_a_helpers_whole_prompt_and_moves_when_it_does() {
    let mut fx = with_helpers();
    let p = fx.proposal(json!([
        {"helper": {"name": "tester", "text": "Run it.\n\n- unit\n- e2e"}},
        {"helper": "reviewer", "set": {"name": "critic", "text": "Read the diff.\nBe brief."}},
    ]));
    let w = fx.world();
    let plan = fx.all(&p);
    let ls = super::lines(&p, &w, &plan.board, "claude", false);
    let words: Vec<(&str, &str, bool)> =
        ls.iter().map(|l| (l.what.as_str(), l.after.as_str(), l.indent)).collect();
    assert_eq!(
        words,
        [
            ("New helper tester", "starts on this prompt ∙ 4 lines", false),
            ("Helper reviewer ∙ Name", "critic", false),
            ("Helper reviewer ∙ Prompt", "1 line added, 1 removed", false),
        ],
        "a prompt is never an indented line: its text would not be drawn"
    );
    let text = |i: usize| -> Vec<String> {
        doc_diff(&p, i, &w, 4096, 1)
            .into_iter()
            .filter(|r| r.mark != Mark::Hunk)
            .map(|r| format!("{}{}", r.mark.glyph(), r.text))
            .collect()
    };
    assert!(ls[0].diffs() && ls[2].diffs() && !ls[1].diffs());
    assert_eq!(text(0).len(), 4, "every line of a new prompt: {:?}", text(0));
    assert!(text(2)[0].ends_with("Read the diff."), "what stays shows too: {:?}", text(2));
    let (stamp, rev) = (shown_stamp(1, &p, &plan, &w, false), diff_rev(&p, 2, &w));
    assert!(diff_rev(&p, 1, &w).is_none());

    fx.board.helpers[0].text = "Mine.".into();
    let (w, plan) = (fx.world(), fx.all(&p));
    assert_eq!(status(&p, 2, &w), Status::Held("reviewer's prompt was edited".into()));
    assert!(!plan.stands());
    assert_ne!(diff_rev(&p, 2, &w), rev);
    assert_ne!(shown_stamp(1, &p, &plan, &w, false), stamp);
}

#[test]
fn a_new_helper_is_known_without_its_minted_id_and_the_setup_stamp_covers_helpers() {
    let fx = with_helpers();
    let item = json!([{"helper": {"name": "tester", "text": "Run it."}}]);
    assert_eq!(fx.proposal(item.clone()).keys(), fx.proposal(item).keys());
    let mut b = fx.board.clone();
    let (setup, import) = (
        crate::structure::setup_digest(&b),
        crate::structure::digest(&b, crate::structure::Parts::default()),
    );
    b.helpers[1].text = "Write more.".into();
    assert_ne!(crate::structure::setup_digest(&b), setup);
    assert_eq!(
        crate::structure::digest(&b, crate::structure::Parts::default()),
        import,
        "no import carries a helper"
    );
}

/// Helpers removed together come back each to its own place, whichever one
/// the proposal names first.
#[test]
fn undo_puts_removed_helpers_back_in_their_order() {
    let names = |b: &Board| b.helpers.iter().map(|h| h.name.clone()).collect::<Vec<_>>();
    for gone in [["a", "b"], ["b", "a"], ["a", "c"], ["c", "a"], ["b", "c"]] {
        let mut fx = with_helpers();
        fx.board.helpers = ["a", "b", "c"]
            .map(|n| HelperDef { id: n.into(), name: n.into(), text: "Look.".into() })
            .into();
        let p = fx.proposal(json!([
            {"helper": gone[0], "remove": true},
            {"helper": {"name": "d", "text": "New."}},
            {"helper": gone[1], "remove": true},
        ]));
        let (written, pre) = apply_recording(&mut fx, &p);
        assert_eq!(fx.board.helpers.len(), 2, "{gone:?}");
        let (_, plan) = undo_plan(&fx, &p, &written, &pre);
        assert!(plan.stands(), "{gone:?}: {:?}", plan.verdicts);
        assert_eq!(names(&plan.board), ["a", "b", "c"], "{gone:?}");
    }
}
