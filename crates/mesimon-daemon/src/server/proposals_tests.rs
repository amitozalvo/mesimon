//! T-1573 S2 (R6, R7): a crown's proposal at the actual writer. Each test
//! reads the files on disk before and after, so a guard reverted turns one
//! red: nothing but the proposal is written until the person's Apply.
use super::*;
use crate::server::queued_person_push_tests::{daemon, worker_ticket};
use mesimon_core::command::Command;

struct Bed {
    d: Daemon,
    crown: Ulid,
    session: Uuid,
    _dir: tempfile::TempDir,
}

/// A board whose session 0 wears the crown, its tiers file a temp one so no
/// test can reach the machine's own.
fn bed() -> Bed {
    let dir = tempfile::Builder::new().prefix("prop").tempdir_in("/tmp").unwrap();
    let (mut d, _, _rx) = daemon(dir.path());
    d.machine_tiers = super::tiers::MachineTierCache::new(Some(dir.path().join("tiers.toml")));
    let session = d.board.sessions[0].id;
    let crown = d.board.sessions[0].ticket;
    let mut t = worker_ticket(crown, "TODO", "a");
    t.title = "crown".into();
    store::save_ticket(&d.paths, &t).unwrap();
    d.board.tickets.push(t);
    d.board.crown = Some(crown);
    store::save_columns(&d.paths, &d.board).unwrap();
    Bed { d, crown, session, _dir: dir }
}

fn val(r: Response) -> Value {
    serde_json::to_value(r).unwrap()
}

fn err(r: &Value, contains: &str) {
    assert_eq!(r["resp"], "err", "{r}");
    assert!(r["message"].as_str().unwrap().contains(contains), "{r}");
}

fn columns_file(b: &Bed) -> String {
    std::fs::read_to_string(b.d.paths.board_dir.join("board/columns.toml")).unwrap()
}

fn board_doc(b: &Bed) -> Option<String> {
    std::fs::read_to_string(b.d.paths.board_dir.join("CROWN.md")).ok()
}

impl Bed {
    fn propose(&mut self, changes: Value) -> Value {
        let seen = self.d.setup_stamp();
        self.propose_seen(changes, Some(seen), None)
    }

    fn propose_seen(&mut self, changes: Value, seen: Option<String>, id: Option<String>) -> Value {
        val(self.d.handle_agent(
            self.session,
            Command::AgentProposeChange {
                reason: "A QA lane".into(),
                why: "Merged work waits for a check.".into(),
                changes: changes.as_array().unwrap().clone(),
                seen,
                id,
            },
        ))
    }

    fn file(&self, hand: &str) -> ProposalFile {
        files::read(&self.d.paths, hand).unwrap()
    }

    fn hand(&self, id: &str) -> OpenHand {
        let t = self.d.board.ticket(self.crown).unwrap();
        t.open_hands.iter().find(|h| h.id == id).cloned().expect("open")
    }

    /// What a client shows of proposal `id` now: the stamp Approve names.
    fn stamp(&mut self, id: &str) -> Option<String> {
        let crown = self.crown;
        self.d.proposal_sheet_for(&Principal::Local, crown, id).ok().map(|(_, s)| s.review_stamp)
    }

    fn apply(&mut self, id: &str, keep: Option<Vec<String>>) -> Value {
        let f = self.file(id);
        let keep = keep.unwrap_or_else(|| f.proposal.keys());
        let review_stamp = self.stamp(id);
        self.local(Command::ApplyProposal {
            ticket: self.crown,
            hand: id.into(),
            revision: self.hand(id).revision,
            digest: f.proposal.digest(),
            review_stamp,
            keep,
            note: None,
            operation: Uuid::new_v4(),
        })
    }

    fn local(&mut self, command: Command) -> Value {
        self.by(Principal::Local, command)
    }

    fn by(&mut self, principal: Principal, command: Command) -> Value {
        let (stream, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
        let stream = std::sync::Arc::new(std::sync::Mutex::new(stream));
        val(self.d.handle(Envelope { principal, command }, &stream))
    }
}

fn qa() -> Value {
    json!([{ "column": "QA", "add": { "after": "REVIEW" }, "set": { "train": "merge" } }])
}

/// E1: a worker, the board crowned elsewhere or not at all, is refused in
/// the crown's words and nothing is written.
#[test]
fn a_worker_is_refused_and_nothing_is_written_e1() {
    let mut b = bed();
    b.d.board.crown = None;
    let r = b.propose(qa());
    err(&r, "only the crown");
    assert!(!b.d.paths.board_dir.join("board/proposals").exists());
    assert!(b.d.board.ticket(b.crown).unwrap().open_hands.is_empty());
}

/// E2: the person's switch off refuses the proposal, naming the row.
#[test]
fn proposes_setup_off_refuses_naming_the_row_e2() {
    let mut b = bed();
    b.d.board.crown_proposes = false;
    err(&b.propose(qa()), "Settings → Crown → Proposes setup is off");
    assert!(b.d.board.ticket(b.crown).unwrap().open_hands.is_empty());
}

/// E3: a `seen` read before the setup moved is refused; none is refused.
#[test]
fn a_stale_or_missing_setup_stamp_is_refused_e3() {
    let mut b = bed();
    let seen = b.d.setup_stamp();
    b.d.board.add_column("LATER".into(), None).unwrap();
    err(&b.propose_seen(qa(), Some(seen), None), "setup changed since it was read");
    err(&b.propose_seen(qa(), None, None), "seen is required");
    assert!(b.d.board.ticket(b.crown).unwrap().open_hands.is_empty());
}

/// The proposal opens a hand of kind `change` on the crown's own ticket and
/// writes its body; the board's columns file does not move. Apply lays the
/// column and its setting, the hand carries the outcome to the crown, and
/// the same operation replays its receipt (E21).
#[test]
fn a_proposal_writes_nothing_until_the_persons_apply_e21() {
    let mut b = bed();
    let before = columns_file(&b);
    let r = b.propose(qa());
    assert_eq!(r["resp"], "agent_proposed", "{r}");
    assert_eq!(r["status"], "opened");
    let id = r["id"].as_str().unwrap().to_string();
    assert_eq!(columns_file(&b), before, "a proposal writes no setting");
    assert!(b.d.board.column("QA").is_none());
    let h = b.hand(&id);
    assert!(is_change(&h) && h.needs_person(), "{h:?}");
    assert_eq!(h.ask.as_ref().unwrap().kind, proposal::KIND);
    assert_eq!(b.file(&id).proposal.changes.len(), 2, "the column and its setting");
    // The same proposal again returns the open hand.
    let again = b.propose(qa());
    assert_eq!(
        (again["status"].as_str(), again["id"].as_str()),
        (Some("already_open"), Some(&*id))
    );

    let f = b.file(&id);
    let op = Uuid::new_v4();
    let apply = Command::ApplyProposal {
        ticket: b.crown,
        hand: id.clone(),
        revision: 1,
        digest: f.proposal.digest(),
        review_stamp: b.stamp(&id),
        keep: f.proposal.keys(),
        note: Some("thanks".into()),
        operation: op,
    };
    let r = b.local(apply.clone());
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    assert!(b.d.board.column("QA").is_some());
    assert!(columns_file(&b).contains("name = \"QA\""), "written to disk");
    let h = b.hand(&id);
    let last = h.responses.last().unwrap();
    assert_eq!((last.kind.as_str(), h.status.as_str()), ("applied", "queued"));
    assert_eq!(last.text, "Approved: A QA lane. Applied all 2 changes.");
    assert!(!h.needs_person());
    assert_eq!(b.local(apply), r, "the same operation replays its receipt");
    let other = b.apply(&id, Some(f.proposal.keys()));
    err(&other, "already answered");
    let saved = b.file(&id);
    assert_eq!(saved.outcome.as_ref().unwrap().kind, "applied");
    assert_eq!(saved.pre.len(), 2, "pre-images kept for undo");
}

/// E28, R4: Apply and Reject are the person's at this machine alone.
#[test]
fn a_paired_phone_and_an_agent_cannot_apply_e28() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    let f = b.file(&id);
    let cmd = Command::ApplyProposal {
        ticket: b.crown,
        hand: id.clone(),
        revision: 1,
        digest: f.proposal.digest(),
        review_stamp: b.stamp(&id),
        keep: f.proposal.keys(),
        note: None,
        operation: Uuid::new_v4(),
    };
    for p in [
        Principal::Paired { device: "d".into(), grant: "g".into() },
        Principal::Agent { session: b.session },
    ] {
        let r = b.by(p, cmd.clone());
        assert_eq!(r["resp"], "err", "{r}");
    }
    assert!(b.d.board.column("QA").is_none());
}

/// E4: the person edits board `CROWN.md` while a proposal of it is open.
/// The kept change is held and nothing of the plan is written; kept
/// without it, the others apply.
#[test]
fn a_crown_md_edited_since_is_held_and_nothing_written_e4() {
    let mut b = bed();
    let changes = json!([
        { "crown_doc": "board", "text": "Merge after QA.", "base": "absent" },
        { "column": "QA", "add": {} },
    ]);
    let id = b.propose(changes)["id"].as_str().unwrap().to_string();
    std::fs::write(b.d.paths.board_dir.join("CROWN.md"), "Mine.\n").unwrap();
    let r = b.apply(&id, None);
    err(&r, "nothing applied");
    assert_eq!(board_doc(&b).as_deref(), Some("Mine.\n"), "the person's words stand");
    assert!(b.d.board.column("QA").is_none(), "no part of the plan is written");
    // Approved whole (T-1836): leaving the held change out is refused too.
    let f = b.file(&id);
    err(&b.apply(&id, Some(vec![f.proposal.key(1)])), "approved or rejected whole");
    assert!(b.d.board.column("QA").is_none());
    assert_eq!(board_doc(&b).as_deref(), Some("Mine.\n"));
}

/// Review fix 4: a whitespace-only `CROWN.md` has a rev, and a proposal
/// replaces it by that rev instead of failing to create it.
#[test]
fn a_blank_crown_md_is_replaced_by_its_rev() {
    let mut b = bed();
    std::fs::write(b.d.paths.board_dir.join("CROWN.md"), "  \n").unwrap();
    b.d.crown_docs.refresh_all(&b.d.paths);
    let rev = b.d.proposal_doc_views()[1].rev.clone();
    assert_ne!(rev, "absent");
    let changes = json!([{ "crown_doc": "board", "text": "Merge after QA.", "base": rev }]);
    let r = b.propose(changes);
    let id = r["id"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    let r = b.apply(&id, None);
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    assert_eq!(board_doc(&b).as_deref(), Some("Merge after QA.\n"));
}

/// E19: the daemon died after one write; the second Apply finds that change
/// already so and writes the rest.
#[test]
fn a_change_already_landed_counts_and_the_rest_are_written_e19() {
    let mut b = bed();
    let changes = json!([
        { "crown_doc": "board", "text": "Merge after QA.", "base": "absent" },
        { "column": "QA", "add": {} },
    ]);
    let id = b.propose(changes)["id"].as_str().unwrap().to_string();
    std::fs::write(b.d.paths.board_dir.join("CROWN.md"), "Merge after QA.\n").unwrap();
    let r = b.apply(&id, None);
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    assert!(b.d.board.column("QA").is_some());
    let h = b.hand(&id);
    assert_eq!(
        h.responses.last().unwrap().text,
        "Approved: A QA lane. Applied all 2 changes. One was already so."
    );
}

/// E41: a rename carries its tickets, each ticket file saved.
#[test]
fn a_rename_saves_every_ticket_it_carries_e41() {
    let mut b = bed();
    let worker = Ulid::new();
    let mut t = worker_ticket(worker, "REVIEW", "b");
    t.short_key = "T-2".into();
    store::save_ticket(&b.d.paths, &t).unwrap();
    b.d.board.tickets.push(t);
    let id = b.propose(json!([{ "column": "REVIEW", "rename": "VERIFY" }]))["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = b.apply(&id, None);
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    assert_eq!(b.d.board.ticket(worker).unwrap().column, "VERIFY");
    let disk = store::load(&b.d.paths).unwrap().board;
    assert_eq!(disk.ticket(worker).unwrap().column, "VERIFY", "the ticket file followed");
    assert!(disk.column("VERIFY").is_some() && disk.column("REVIEW").is_none());
}

/// E11: a removed board tier sends its tickets back to the default, saved,
/// and no switch is owed.
#[test]
fn a_removed_tier_sends_its_tickets_to_the_default_e11() {
    let mut b = bed();
    let tier = mesimon_core::tier::Tier {
        id: "scout-id".into(),
        name: "scout".into(),
        provider: mesimon_core::board::AgentProvider::ClaudeCode,
        model: String::new(),
        effort: Default::default(),
        description: String::new(),
    };
    b.d.board.tiers.push(tier);
    b.d.board.ticket_mut(b.crown).unwrap().tier = Some("scout-id".into());
    b.d.board.sessions[0].tier_owed = true;
    store::save_columns(&b.d.paths, &b.d.board).unwrap();
    let r = b.propose(json!([{ "tier": "scout-id", "scope": "board", "remove": true }]));
    let id = r["id"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    let r = b.apply(&id, None);
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    assert!(b.d.board.tiers.is_empty());
    assert_eq!(b.d.board.ticket(b.crown).unwrap().tier, None);
    assert_eq!(store::load(&b.d.paths).unwrap().board.ticket(b.crown).unwrap().tier, None);
    assert!(!b.d.board.sessions[0].tier_owed);
}

/// E12: a machine tier change while `tiers.toml` is barred is refused
/// before any write, the board's own changes too.
#[test]
fn a_barred_tiers_file_refuses_before_any_write_e12() {
    let mut b = bed();
    let changes = json!([
        { "tier": { "name": "deep", "provider": "claude_code", "effort": "high" }, "scope": "machine" },
        { "column": "QA", "add": {} },
    ]);
    let r = b.propose(changes);
    let id = r["id"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    // A newer build's file bars every write, read afresh at Apply.
    let tiers = b._dir.path().join("tiers.toml");
    std::fs::write(&tiers, "schema_version = 999\n").unwrap();
    err(&b.apply(&id, None), "is being preserved");
    assert!(b.d.board.column("QA").is_none(), "nothing written");
    assert_eq!(std::fs::read_to_string(&tiers).unwrap(), "schema_version = 999\n");
}

/// E23: a renewal between the draw and the press is refused.
#[test]
fn a_proposal_renewed_since_it_was_shown_is_refused_e23() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    let shown = b.file(&id);
    let seen = b.d.setup_stamp();
    let r = b.propose_seen(
        json!([{ "column": "QA", "add": { "after": "REVIEW" } }]),
        Some(seen),
        Some(id.clone()),
    );
    assert_eq!(r["status"], "renewed", "{r}");
    let stamp = b.stamp(&id);
    let r = b.local(Command::ApplyProposal {
        ticket: b.crown,
        hand: id.clone(),
        revision: 1,
        digest: shown.proposal.digest(),
        review_stamp: stamp.clone(),
        keep: shown.proposal.keys(),
        note: None,
        operation: Uuid::new_v4(),
    });
    err(&r, "changed since it was shown");
    let r = b.local(Command::ApplyProposal {
        ticket: b.crown,
        hand: id.clone(),
        revision: 2,
        digest: shown.proposal.digest(),
        review_stamp: stamp.clone(),
        keep: shown.proposal.keys(),
        note: None,
        operation: Uuid::new_v4(),
    });
    err(&r, "changed since it was shown");
    assert!(b.d.board.column("QA").is_none());
}

/// T-1836: a proposal is approved or rejected whole. A skip, an attached note on a question
/// and an Apply that leaves a change out are refused in words; an
/// older build's stored skips are ignored, and a renewal names what is new.
#[test]
fn a_proposal_is_decided_whole_and_an_older_files_skips_are_ignored_t1836() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    let f = b.file(&id);
    let r = b.local(Command::SetProposalSkips {
        ticket: b.crown,
        hand: id.clone(),
        revision: 1,
        skipped: vec![f.proposal.key(1)],
    });
    err(&r, "approved or rejected whole");
    err(&b.apply(&id, Some(vec![f.proposal.key(0)])), "approved or rejected whole");
    err(&b.apply(&id, Some(Vec::new())), "approved or rejected whole");
    let h = b.hand(&id);
    let clarify = b.local(
        serde_json::from_value(json!({
            "cmd": "send_hand_answers",
            "ticket": b.crown,
            "operation": Uuid::new_v4(),
            "answers": [{ "id": id, "revision": h.revision, "kind": "clarify", "text": "Why merge-only?", "note": "Reject" }],
        }))
        .unwrap(),
    );
    err(&clarify, "a note goes only");
    // A body an older build wrote with the person's skips in it.
    let path = files::path(&b.d.paths, &id).unwrap();
    let mut raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    raw["proposal"]["skipped"] = json!([f.proposal.key(1)]);
    std::fs::write(&path, serde_json::to_string(&raw).unwrap()).unwrap();
    let r = b.apply(&id, None);
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    let h = b.hand(&id);
    assert_eq!(
        h.responses.last().unwrap().text,
        "Approved: A QA lane. Applied all 2 changes.",
        "the stored skip is not read: every change lands"
    );
}

#[test]
fn a_renewal_names_what_is_new() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    let seen = b.d.setup_stamp();
    let r = b.propose_seen(
        json!([{ "column": "QA", "add": { "after": "REVIEW" }, "set": { "train": "merge", "description": "checks" } }]),
        Some(seen),
        Some(id.clone()),
    );
    assert_eq!(r["status"], "renewed", "{r}");
    let renewed = b.file(&id);
    assert_eq!(renewed.revision, 2);
    assert_eq!(renewed.new.len(), 1, "the description is new");
}

/// Review fix 2: `raise_hand` with an ask cannot turn a proposal's hand
/// into another kind, and kind `change` is never a typed ask of its own.
#[test]
fn a_proposal_hand_takes_no_typed_ask_and_change_is_no_ask_kind() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    let ask = |kind: &str| {
        Box::new(mesimon_core::person_hand::HandEdit {
            ask: Some(AskSpec {
                kind: kind.into(),
                why: "w".into(),
                options: vec![],
                url: None,
                context_url: None,
                recommend: None,
                forge_target: None,
            }),
            revision: Some(1),
            operation: Some(Uuid::new_v4()),
            ..Default::default()
        })
    };
    let r = val(b.d.handle_agent(
        b.session,
        Command::AgentHand { reason: "Ship?".into(), id: Some(id.clone()), edit: ask("question") },
    ));
    err(&r, "propose_change");
    assert_eq!(b.hand(&id).ask.as_ref().unwrap().kind, proposal::KIND);
    let mut edit = ask("change");
    edit.revision = None;
    let r = val(b
        .d
        .handle_agent(b.session, Command::AgentHand { reason: "Sneak".into(), id: None, edit }));
    assert_eq!(r["resp"], "err", "{r}");
}

/// E24, D10: the crown taken off withdraws its open proposals.
#[test]
fn uncrowning_withdraws_the_open_proposals_e24() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    let r = b.local(Command::Uncrown);
    assert_eq!(r["resp"], "ok", "{r}");
    let t = b.d.board.ticket(b.crown).unwrap();
    assert!(t.open_hands.iter().all(|h| h.id != id));
    let closed = t.closed_hands.iter().find(|c| c.hand.id == id).unwrap();
    assert_eq!(closed.hand.status, "withdrawn");
    assert_eq!(closed.hand.withdrawal_reason, "crown taken off");
    assert_eq!(b.file(&id).outcome.unwrap().kind, "withdrawn");
}

/// E34: where the body is on another of the person's computers, the three
/// commands are refused there.
#[test]
fn a_proposal_without_its_body_here_is_refused_e34() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    let f = b.file(&id);
    let stamp = b.stamp(&id);
    std::fs::remove_file(files::path(&b.d.paths, &id).unwrap()).unwrap();
    err(&b.local(Command::ReadProposal { ticket: b.crown, hand: id.clone() }), "another computer");
    err(&b.reject(&id, 1, None), "another computer");
    err(&b.question(&id), "another computer");
    assert!(b.hand(&id).responses.is_empty());
    let r = b.local(Command::ApplyProposal {
        ticket: b.crown,
        hand: id,
        revision: 1,
        digest: f.proposal.digest(),
        review_stamp: stamp,
        keep: f.proposal.keys(),
        note: None,
        operation: Uuid::new_v4(),
    });
    err(&r, "another computer");
}

/// Reject writes nothing and tells the crown.
#[test]
fn answer_note_limit_on_approve_and_reject() {
    for note in ["a".repeat(2048), "ש".repeat(1024)] {
        for approve in [true, false] {
            let mut b = bed();
            let id = b.propose(qa())["id"].as_str().unwrap().to_string();
            let f = b.file(&id);
            let stamp = b.stamp(&id);
            let mut decide = |n: &str| {
                if approve {
                    b.local(Command::ApplyProposal {
                        ticket: b.crown,
                        hand: id.clone(),
                        revision: 1,
                        digest: f.proposal.digest(),
                        review_stamp: stamp.clone(),
                        keep: f.proposal.keys(),
                        note: Some(n.into()),
                        operation: Uuid::new_v4(),
                    })
                } else {
                    b.reject(&id, 1, Some(n))
                }
            };
            err(&decide(&format!("{note}x")), "one readable line");
            err(&decide("a\nb"), "one readable line");
            let r = decide(&note);
            assert_eq!(r["resp"], "hand_receipt", "{r}");
            let h = b.hand(&id);
            let response = h.responses.last().unwrap();
            assert_eq!(response.note.as_ref(), Some(&note));
            assert!(mesimon_core::person_hand::compose_answer(&h, response)
                .ends_with(&format!("\nNote: {note}")));
        }
    }
}

#[test]
fn a_reject_writes_nothing_and_tells_the_crown() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    let before = columns_file(&b);
    let r = b.reject(&id, 1, Some("not now"));
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    assert_eq!(columns_file(&b), before);
    let h = b.hand(&id);
    let last = h.responses.last().unwrap();
    let words = "Rejected: A QA lane. Nothing changed.";
    assert_eq!((last.kind.as_str(), last.text.as_str()), ("rejected", words));
    assert_eq!(
        mesimon_core::person_hand::compose_answer(&h, last),
        format!("setup proposal {id}\n{words}\nNote: not now")
    );
}

/// R7, E5: a board directory swapped for a symlink refuses the doc's write
/// through `DocDir`, and nothing lands outside it.
#[test]
fn a_symlinked_board_directory_refuses_the_docs_write_e5() {
    let mut b = bed();
    let changes = json!([{ "crown_doc": "board", "text": "Merge after QA.", "base": "absent" }]);
    let id = b.propose(changes)["id"].as_str().unwrap().to_string();
    let f = b.file(&id);
    let stamp = b.stamp(&id);
    let board_dir = b.d.paths.board_dir.clone();
    let aside = board_dir.with_extension("aside");
    std::fs::rename(&board_dir, &aside).unwrap();
    let elsewhere = aside.with_extension("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &board_dir).unwrap();
    let r = b.local(Command::ApplyProposal {
        ticket: b.crown,
        hand: id,
        revision: 1,
        digest: f.proposal.digest(),
        review_stamp: stamp,
        keep: f.proposal.keys(),
        note: None,
        operation: Uuid::new_v4(),
    });
    assert_eq!(r["resp"], "err", "{r}");
    assert!(!elsewhere.join("CROWN.md").exists(), "nothing written through the link");
}

impl Bed {
    fn question(&mut self, id: &str) -> Value {
        self.local(serde_json::from_value(json!({
            "cmd":"send_hand_answers", "ticket":self.crown, "operation":Uuid::new_v4(),
            "answers":[{"id":id,"revision":self.hand(id).revision,"kind":"clarify","text":"Why QA?"}]
        })).unwrap())
    }

    fn clarify(&mut self, id: &str) {
        let r = self.question(id);
        assert_eq!(r["resp"], "hand_receipt", "{r}");
    }

    /// The question reached the crown: the hand waits on it, as delivery
    /// leaves it.
    fn delivered(&mut self, id: &str) {
        self.d
            .save_ticket_change(self.crown, |t| {
                let h = &mut t.open_hands.iter_mut().find(|h| h.id == id).unwrap().details;
                h.responses.last_mut().unwrap().sent_ms = Some(1);
                h.status = "waiting".into();
            })
            .unwrap();
    }

    /// The hand `id` saved at `status`.
    fn set_status(&mut self, id: &str, status: &str) {
        let (id, status) = (id.to_string(), status.to_string());
        self.d
            .save_ticket_change(self.crown, |t| {
                t.open_hands.iter_mut().find(|h| h.id == id).unwrap().details.status =
                    status.as_str().into();
            })
            .unwrap();
    }

    /// The person's Reject of `id` at `revision`.
    fn reject(&mut self, id: &str, revision: u64, note: Option<&str>) -> Value {
        self.local(Command::RejectProposal {
            ticket: self.crown,
            hand: id.into(),
            revision,
            note: note.map(Into::into),
            operation: Uuid::new_v4(),
        })
    }
}

/// Only renewal restores decisions, even when the crown repeats the same changes.
#[test]
fn a_question_leaves_the_proposal_readable_but_locked_until_renewal() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    b.clarify(&id);
    let h = b.hand(&id);
    assert_eq!((h.status.as_str(), h.revision), ("queued", 2));
    let read = b.local(Command::ReadProposal { ticket: b.crown, hand: id.clone() });
    assert_eq!(read["resp"], "proposal", "read while queued: {read}");
    err(&b.reject(&id, 2, None), "on its way to the crown");
    err(&b.apply(&id, None), "on its way to the crown");
    b.delivered(&id);
    let read = b.local(Command::ReadProposal { ticket: b.crown, hand: id.clone() });
    assert_eq!(read["resp"], "proposal", "read while waiting: {read}");
    err(&b.apply(&id, None), "waiting");
    err(&b.question(&id), "ask changed");
    let (_, sheet, _) = sheet_of(&mut b, &id);
    assert!(!sheet.can_decide && !sheet.can_clarify);
    let renewed = b.propose(qa());
    assert_eq!(renewed["revision"], 3);
    let stamp = b.stamp(&id);
    let f = b.file(&id);
    let old = b.local(Command::ApplyProposal {
        ticket: b.crown,
        hand: id.clone(),
        revision: 2,
        digest: f.proposal.digest(),
        review_stamp: stamp,
        keep: f.proposal.keys(),
        note: None,
        operation: Uuid::new_v4(),
    });
    err(&old, "changed since");
    let r = b.apply(&id, None);
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    assert!(b.d.board.column("QA").is_some());
    let last = b.hand(&id).responses.last().cloned().unwrap();
    assert_eq!(last.text, "Approved: A QA lane. Applied all 2 changes.");
}

#[test]
fn cancel_only_the_undelivered_question_once() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_owned();
    let before = b.file(&id).proposal;
    b.clarify(&id);
    let op = b.hand(&id).responses[0].operation;
    b.set_status(&id, "asker_unavailable");
    for _ in 0..2 {
        assert!(matches!(b.d.cancel_undelivered_answers(b.crown, op), Response::Ok));
        let h = b.hand(&id);
        assert_eq!((h.status.as_str(), h.revision), ("open", 3));
        assert_eq!(h.operations[0].receipt.status, "cancelled");
        assert_eq!(b.d.question_body(b.crown, &h).unwrap(), before);
    }
    assert_eq!(b.apply(&id, None)["resp"], "hand_receipt");
}

#[test]
fn only_the_crown_receiving_a_proposal_question_can_renew_or_withdraw_it() {
    for cleared in [false, true] {
        for unknown in [false, true] {
            for withdraw in [false, true] {
                let mut b = bed();
                let id = b.propose(json!([
                    {"column":"QA","add":{"after":"REVIEW"}},
                    {"crown_doc":"board","text":"Check first.","base":"absent"}
                ]))["id"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                b.d.save_ticket_change(b.crown, |t| t.open_hands[0].at_ms = 0).unwrap();
                if cleared {
                    b.d.board.sessions[0].claude_session_id = Some(Uuid::new_v4());
                }
                b.clarify(&id);
                let h = b.hand(&id);
                let batch = b.d.batch(b.crown, h.responses[0].operation).unwrap();
                let header = if cleared {
                    format!("From a previous conversation · setup proposal {id} · revision 2\nRaised 1970-01-01 00:00:00 UTC\n> A QA lane\n> Why: Merged work waits for a check.")
                } else {
                    format!("setup proposal {id} · revision 2\n> A QA lane")
                };
                assert_eq!(batch.words,format!("{header}\n> 1. column QA after REVIEW\n> 2. board crown instructions\n\nThe person asks:\nWhy QA?\n\nUpdate this proposal or withdraw it if resolved."));
                b.set_status(&id, if unknown { "delivery_unknown" } else { "waiting" });
                let seen = b.d.setup_stamp();
                if unknown {
                    assert_eq!(
                        b.propose_seen(qa(), Some(seen.clone()), Some(id.clone()))["resp"],
                        "err"
                    );
                    b.d.save_ticket_change(b.crown, |t| {
                        t.open_hands[0].details.responses[0].sent_ms = Some(1)
                    })
                    .unwrap();
                }
                if withdraw {
                    let r = val(b.d.handle_agent(
                        b.session,
                        Command::AgentHand {
                            reason: "Resolved".into(),
                            id: Some(id.clone()),
                            edit: Box::new(person_hand::HandEdit {
                                ask: None,
                                revision: Some(2),
                                operation: Some(Uuid::new_v4()),
                                ..Default::default()
                            }),
                        },
                    ));
                    assert_eq!(r["status"], "withdrawn", "{r}");
                    assert!(b.d.board.ticket(b.crown).unwrap().open_hands.is_empty());
                } else {
                    let r = b.propose_seen(qa(), Some(seen), Some(id.clone()));
                    assert_eq!(r["status"], "renewed", "{r}");
                    assert_eq!(
                        b.hand(&id).conversation,
                        b.d.hand_recipient(b.session).unwrap().conversation
                    );
                    assert_eq!(b.hand(&id).history[0].conversation, h.conversation);
                    assert_eq!(b.apply(&id, None)["resp"], "hand_receipt");
                }
            }
        }
    }
}

impl Bed {
    fn lower(&mut self, id: &str, revision: u64) -> Value {
        self.local(Command::LowerHandById {
            ticket: self.crown,
            hand: id.into(),
            revision: Some(revision),
        })
    }

    fn reload_hands(&mut self) {
        let sessions = std::mem::take(&mut self.d.board.sessions);
        let crown = self.d.board.crown;
        self.d.board = store::load(&self.d.paths).unwrap().board;
        self.d.board.sessions = sessions;
        self.d.board.crown = crown;
        self.d.columns_written.clear();
        self.d.recover_answers();
    }

    fn locked(&mut self, id: &str) {
        let rev = self.hand(id).revision;
        assert_eq!(self.apply(id, None)["resp"], "err");
        assert_eq!(self.reject(id, rev, None)["resp"], "err");
        assert!(!sheet_of(self, id).1.can_decide);
        assert!(self.d.board.column("QA").is_none());
    }
}

#[test]
fn a_proposal_question_always_has_an_exit_without_unlocking_a_decision() {
    for state in ["waiting", "sending", "queued", "cancelled"] {
        for loss in ["clear", "second clear", "closed", "replaced", "uncrowned"] {
            let mut b = bed();
            let id = b.propose(qa())["id"].as_str().unwrap().to_owned();
            b.clarify(&id);
            let op = b.hand(&id).responses[0].operation;
            if matches!(state, "waiting" | "sending") {
                b.d.save_ticket_change(b.crown, |t| {
                    let h = &mut t.open_hands[0].details;
                    h.status = state.into();
                    h.responses[0].sent_ms = Some(1);
                })
                .unwrap();
            }
            if state == "cancelled" {
                b.set_status(&id, "asker_unavailable");
                assert!(matches!(b.d.cancel_undelivered_answers(b.crown, op), Response::Ok));
            }
            match loss {
                "clear" | "second clear" => {
                    b.d.board.sessions[0].claude_session_id = Some(Uuid::new_v4());
                    if loss == "second clear" {
                        b.reload_hands();
                        b.d.board.sessions[0].claude_session_id = Some(Uuid::new_v4());
                    }
                }
                "closed" => b.d.board.sessions.clear(),
                "replaced" => b.d.board.sessions[0].id = Uuid::new_v4(),
                _ => {
                    // Normal uncrowning withdraws open proposals before
                    // releasing the seat. Also exercise a surviving hold
                    // (e.g. withdrawal failed to save before restart).
                    if matches!(state, "queued" | "cancelled") {
                        b.d.withdraw_crown_proposals();
                        b.d.board.crown = None;
                        b.reload_hands();
                        assert!(b.d.board.ticket(b.crown).unwrap().open_hands.is_empty());
                        assert!(b.d.board.column("QA").is_none());
                        continue;
                    }
                    b.d.board.crown = None;
                }
            }
            b.reload_hands();
            if state == "cancelled" {
                // No question was delivered. The first Cancel restored review.
                assert_eq!(b.hand(&id).revision, 3);
                assert_eq!(b.reject(&id, 3, None)["resp"], "hand_receipt");
                continue;
            }
            b.locked(&id);
            if state == "queued" {
                b.d.drain_hand_answers();
                assert_eq!(b.hand(&id).status, "asker_unavailable", "{loss}");
                assert!(matches!(b.d.cancel_undelivered_answers(b.crown, op), Response::Ok));
                assert_eq!(b.hand(&id).status, "open");
                continue;
            }
            assert_eq!(
                b.hand(&id).status,
                if state == "sending" { "delivery_unknown" } else { "waiting" }
            );
            let seen = b.d.setup_stamp();
            assert_eq!(b.propose_seen(qa(), Some(seen), Some(id.clone()))["resp"], "err");
            if matches!(loss, "clear" | "second clear") {
                if state == "waiting" {
                    // The crown has the question. One of unknown delivery is
                    // the person's to let go (T-2074), or to send again.
                    assert_eq!(b.lower(&id, 2)["resp"], "err");
                    assert!(sheet_of(&mut b, &id).1.can_clarify);
                    b.clarify(&id);
                } else {
                    assert!(matches!(
                        b.d.resend_answers(b.crown, op, Uuid::new_v4(), true),
                        Response::HandReceipt { .. }
                    ));
                }
                let h = b.hand(&id);
                let last = h.responses.last().unwrap();
                assert_eq!(last.recipient, b.d.hand_recipient(b.session));
                assert!(b
                    .d
                    .batch(b.crown, last.operation)
                    .unwrap()
                    .words
                    .starts_with("From a previous conversation · setup proposal "));
                b.delivered(&id);
                b.locked(&id);
                assert_eq!(b.question(&id)["resp"], "err");
                let seen = b.d.setup_stamp();
                let renewed = b.propose_seen(qa(), Some(seen), Some(id.clone()));
                assert_eq!(renewed["status"], "renewed", "{renewed}");
                let result = b.apply(&id, None);
                assert_eq!(result["resp"], "hand_receipt", "{state} {loss} {result}");
            } else {
                assert_eq!(b.question(&id)["resp"], "err");
                assert_eq!(b.lower(&id, 1)["resp"], "err");
                assert_eq!(b.lower(&id, 2)["resp"], "ok", "{loss} {state}");
                assert!(b.d.board.ticket(b.crown).unwrap().open_hands.is_empty());
                assert!(b.d.board.column("QA").is_none());
            }
        }
    }
}

#[test]
fn cancelling_a_followup_or_resend_preserves_the_outstanding_question() {
    for unknown in [false, true] {
        let mut b = bed();
        let id = b.propose(qa())["id"].as_str().unwrap().to_owned();
        b.clarify(&id);
        b.delivered(&id);
        let original = b.hand(&id).responses[0].clone();
        b.d.board.sessions[0].claude_session_id = Some(Uuid::new_v4());
        if unknown {
            b.set_status(&id, "delivery_unknown");
            assert!(matches!(
                b.d.resend_answers(b.crown, original.operation, Uuid::new_v4(), true),
                Response::HandReceipt { .. }
            ));
        } else {
            b.clarify(&id);
        }
        let op = b.hand(&id).responses.last().unwrap().operation;
        b.d.board.sessions[0].claude_session_id = Some(Uuid::new_v4());
        b.d.drain_hand_answers();
        for _ in 0..2 {
            assert!(matches!(b.d.cancel_undelivered_answers(b.crown, op), Response::Ok));
        }
        b.reload_hands();
        b.locked(&id);
        assert_eq!(b.hand(&id).current_response(), Some(&original));
        if unknown {
            assert_eq!(b.hand(&id).status, "delivery_unknown");
            assert!(matches!(
                b.d.resend_answers(b.crown, original.operation, Uuid::new_v4(), true),
                Response::HandReceipt { .. }
            ));
        } else {
            b.clarify(&id);
            assert_eq!(b.hand(&id).revision, 5);
        }
    }
}

#[test]
fn a_clear_does_not_redirect_approval_or_rejection() {
    for approve in [true, false] {
        let mut b = bed();
        let id = b.propose(qa())["id"].as_str().unwrap().to_owned();
        b.d.board.sessions[0].claude_session_id = Some(Uuid::new_v4());
        let r = if approve { b.apply(&id, None) } else { b.reject(&id, 1, None) };
        assert_eq!(r["resp"], "hand_receipt", "{r}");
        let h = b.hand(&id);
        assert!(h.responses.last().unwrap().recipient.is_none());
        assert_eq!(h.status, "asker_unavailable");
    }
}

/// Reject also needs a renewed proposal.
#[test]
fn a_proposal_asked_about_can_still_be_rejected() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    b.clarify(&id);
    b.delivered(&id);
    err(&b.reject(&id, 2, None), "waiting");
    assert_eq!(b.propose(qa())["revision"], 3);
    let r = b.reject(&id, 3, None);
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    assert_eq!(b.hand(&id).responses.last().unwrap().kind, "rejected");
}

/// Review defect 2: the same proposal sent again after the person's question
/// back hands it back to the person, by id or without; a renewal while the
/// question is still on its way is refused and leaves the body as it was.
#[test]
fn the_same_proposal_after_a_question_back_returns_to_the_person() {
    for by_id in [false, true] {
        let mut b = bed();
        let id = b.propose(qa())["id"].as_str().unwrap().to_string();
        b.clarify(&id);
        let seen = b.d.setup_stamp();
        let r = b.propose_seen(qa(), Some(seen.clone()), Some(id.clone()));
        err(&r, "already has a response");
        assert_eq!(b.file(&id).revision, 1, "the body stands");
        b.delivered(&id);
        assert!(!b.hand(&id).needs_person());
        let r = b.propose_seen(qa(), Some(seen), by_id.then(|| id.clone()));
        assert_eq!((r["status"].as_str(), r["id"].as_str()), (Some("renewed"), Some(&*id)), "{r}");
        let h = b.hand(&id);
        assert!(h.needs_person() && h.status == "open", "{h:?}");
        assert_eq!(b.file(&id).revision, h.revision, "the body follows the hand");
        let r = b.apply(&id, None);
        assert_eq!(r["resp"], "hand_receipt", "applies after the renewal: {r}");
    }
}

/// Review defect 3 (E31): a proposal with a new tier, sent twice, is one
/// proposal: its minted id is not what it says.
#[test]
fn the_same_new_tier_proposed_twice_is_one_proposal_e31() {
    let mut b = bed();
    let tier = json!([{ "tier": { "name": "deep", "provider": "claude_code", "effort": "high" }, "scope": "board" }]);
    let first = b.propose(tier.clone());
    let id = first["id"].as_str().unwrap_or_else(|| panic!("{first}")).to_string();
    let minted = b.file(&id).proposal.clone();
    let again = b.propose(tier.clone());
    assert_eq!(
        (again["status"].as_str(), again["id"].as_str()),
        (Some("already_open"), Some(&*id))
    );
    let seen = b.d.setup_stamp();
    let by_id = b.propose_seen(tier, Some(seen), Some(id.clone()));
    assert_eq!(by_id["status"], "already_open", "{by_id}");
    assert_eq!(b.hand(&id).revision, 1, "no revision for the same words");
    assert_eq!(b.file(&id).proposal, minted, "the minted id stays");
    let open =
        b.d.board.ticket(b.crown).unwrap().open_hands.iter().filter(|h| is_change(h)).count();
    assert_eq!(open, 1);
}

/// Round-2 review: a resent question back (`ResendHandAnswers` copies the
/// clarify at its own revision, the hand's unmoved) is one question, and the
/// proposal still reads and applies.
#[test]
fn a_resent_question_back_counts_once() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    b.clarify(&id);
    let hid = id.clone();
    b.d.save_ticket_change(b.crown, |t| {
        let h = t.open_hands.iter_mut().find(|h| h.id == hid).unwrap();
        let mut again = h.details.responses.last().unwrap().clone();
        again.operation = Uuid::new_v4();
        h.details.responses.push(again);
        h.details.status = "waiting".into();
    })
    .unwrap();
    let h = b.hand(&id);
    assert_eq!((h.responses.len(), h.revision), (2, 2), "two copies, one question");
    let read = b.local(Command::ReadProposal { ticket: b.crown, hand: id.clone() });
    assert_eq!(read["resp"], "proposal", "{read}");
    err(&b.apply(&id, None), "waiting");
    assert_eq!(b.propose(qa())["revision"], 3);
    let r = b.apply(&id, None);
    assert_eq!(r["resp"], "hand_receipt", "{r}");
}

// ------------------------------------------------- the phone (T-1573 S4)

fn paired() -> Principal {
    Principal::Paired { device: "d".into(), grant: "g".into() }
}

fn sheet_of(
    b: &mut Bed,
    hand: &str,
) -> (u64, mesimon_core::mesophon::ProposalSheet, Option<usize>) {
    use mesimon_core::mesophon::Reply;
    let crown = b.crown.to_string();
    match b.d.control_proposal(&paired(), &crown, hand) {
        (Reply::Proposal { revision, sheet, .. }, bytes) => (revision, *sheet, bytes),
        (other, _) => panic!("{other:?}"),
    }
}

/// R12's host half (E28), T-1836: a paired phone reads a line per change in
/// the Settings dialog's words, the `CROWN.md` diff under its line, and the
/// one sentence that applies; nothing to skip, read or confirm; text leaves
/// scrubbed. A page from before T-1836 reads the same lines as groups.
#[test]
fn a_phone_reads_the_proposal_as_plain_lines_t1836() {
    let mut b = bed();
    let changes = json!([
        { "column": "QA", "add": { "after": "REVIEW" }, "set": { "train": "merge" }, "why": "QA\u{202e} lands it" },
        { "crown_doc": "board", "text": "- Merge after QA\u{202e}.", "base": "absent" },
    ]);
    let id = b.propose(changes)["id"].as_str().unwrap().to_string();
    let f = b.file(&id);
    let (revision, sheet, bytes) = sheet_of(&mut b, &id);
    assert_eq!(revision, b.hand(&id).revision);
    assert!(bytes.is_some());
    assert_eq!(sheet.reason, "A QA lane");
    assert_eq!(sheet.count, f.proposal.changes.len());
    let lines: Vec<_> = sheet
        .lines
        .iter()
        .map(|l| (l.what.as_str(), l.before.as_str(), l.after.as_str(), l.indent))
        .collect();
    assert_eq!(
        lines,
        [
            ("New column QA", "", "between REVIEW and DONE", false),
            ("Auto merge", "", "auto-merge", true),
            ("claude's rules for this board", "", "CROWN.md ∙ 1 line added", false),
        ]
    );
    assert_eq!(sheet.notes, ["After approving, QA merges branches without asking you."]);
    assert_eq!(sheet.blocked, None);
    assert!(sheet.can_decide);
    assert_eq!(sheet.keep, f.proposal.keys());
    // Nothing to skip, read through, confirm twice.
    assert!(!sheet.arms && sheet.can_clarify && sheet.impacts.is_empty());
    assert!(sheet.groups.iter().all(|g| !g.unread_diff && g.toggle.is_empty()));
    assert!(sheet
        .groups
        .iter()
        .flat_map(|g| &g.rows)
        .all(|r| r.toggle.is_empty() && r.why.is_empty()));
    let diff = &sheet.lines[2].diff;
    assert_eq!(diff.len(), 1);
    assert_eq!((diff[0].mark.as_str(), diff[0].line), ("+", None));
    assert!(!diff[0].text.contains('\u{202e}'), "{diff:?}");
    assert!(!sheet.diff_truncated);
    // The page before T-1836: the same lines as groups, the indented ones rows.
    let heads: Vec<_> = sheet.groups.iter().map(|g| g.head.as_str()).collect();
    assert_eq!(
        heads,
        [
            "New column QA  between REVIEW and DONE",
            "claude's rules for this board  CROWN.md ∙ 1 line added"
        ]
    );
    assert_eq!(sheet.groups[0].rows.len(), 2);
    // Nothing moved: reading is not applying.
    assert!(b.d.board.column("QA").is_none());
    assert!(board_doc(&b).is_none());
}

/// E34 on the phone, and an unknown hand: refused in the board's words.
#[test]
fn a_phone_is_refused_an_unknown_hand_and_a_body_kept_elsewhere() {
    use mesimon_core::mesophon::Reply;
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    let crown = b.crown.to_string();
    let words = |r: Reply| match r {
        Reply::Rejected { message } => message,
        other => panic!("{other:?}"),
    };
    assert!(words(b.d.control_proposal(&paired(), &crown, "nope").0).contains("no open proposal"));
    std::fs::remove_file(files::path(&b.d.paths, &id).unwrap()).unwrap();
    assert!(words(b.d.control_proposal(&paired(), &crown, &id).0).contains("another computer"));
    let gone = Ulid::new().to_string();
    assert_eq!(words(b.d.control_proposal(&paired(), &gone, &id).0), "ticket unavailable");
}

/// Two whole-file rewrites of short lines make a diff far over the
/// answer's cap: the diff is cut, the rows never are, and it says so.
#[test]
fn a_long_crown_md_diff_is_cut_to_fit_the_answer() {
    let mut b = bed();
    std::fs::write(b.d.paths.board_dir.join("CROWN.md"), "a\n".repeat(2000)).unwrap();
    b.d.crown_docs.refresh_all(&b.d.paths);
    let rev = b.d.proposal_doc_views()[1].rev.clone();
    let changes = json!([
        { "crown_doc": "board", "text": "b\n".repeat(2000), "base": rev },
        { "column": "QA", "add": {} },
    ]);
    let r = b.propose(changes);
    let id = r["id"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    let (_, sheet, bytes) = sheet_of(&mut b, &id);
    assert!(bytes.is_some_and(|n| n <= 48 * 1024), "{bytes:?}");
    assert!(sheet.diff_truncated);
    assert!(!sheet.lines[0].diff.is_empty(), "the diff's head stays");
    assert!(sheet.lines[0].diff.len() < 4000);
    assert_eq!(sheet.lines.len(), 2, "every line stays");
}

/// E28's host half: a phone's Lower on a proposal is refused before any
/// edit, in the words that say where it is answered; the hand stays open.
#[test]
fn a_phone_cannot_lower_a_proposal() {
    use mesimon_core::mesophon::Reply;
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    let crown = b.crown.to_string();
    match b.d.control_lower_hand(&paired(), &crown, &id) {
        Reply::Rejected { message } => {
            assert_eq!(message, crate::server::mesophon::PROPOSAL_ON_THE_BOARD)
        }
        other => panic!("{other:?}"),
    }
    assert!(person_hand::is_change(&b.hand(&id)));
    assert!(b.file(&id).outcome.is_none());
}

/// The board answer marks a proposal's hand and carries its revision, so a
/// renewal reads afresh; a plain hand is not marked.
#[test]
fn the_phone_hand_row_marks_a_proposal_and_its_revision() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    let t = b.d.board.ticket(b.crown).unwrap().clone();
    let s = b.d.board.sessions[0].clone();
    let rows = crate::server::mesophon::phone_hands(&t, &s);
    let row = rows.iter().find(|r| r.id == id).expect("the proposal's row");
    assert!(row.setup);
    assert_eq!(row.revision, b.hand(&id).revision);
}

/// Review of T-1646: a principal that may not read the ticket is told its
/// access is gone, with no word of the proposal.
#[test]
fn a_principal_denied_the_ticket_reads_no_proposal() {
    use mesimon_core::mesophon::Reply;
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    let crown = b.crown.to_string();
    let peer = Principal::Peer { board: "b".into() };
    let (reply, bytes) = b.d.control_proposal(&peer, &crown, &id);
    assert!(matches!(reply, Reply::Revoked), "{reply:?}");
    assert!(bytes.is_none());
}

// ------------------------------------------------------- undo (T-1573 S5)

impl Bed {
    fn undo(&mut self, id: &str) -> Value {
        self.local(Command::UndoProposal {
            ticket: self.crown,
            hand: id.into(),
            operation: Uuid::new_v4(),
        })
    }

    /// The Apply's answer reached the crown.
    fn answer_delivered(&mut self, id: &str) {
        self.set_status(id, "delivered");
    }

    /// Proposed and applied whole; its answer delivered.
    fn applied(&mut self, changes: Value) -> String {
        let r = self.propose(changes);
        let id = r["id"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
        let r = self.apply(&id, None);
        assert_eq!(r["resp"], "hand_receipt", "{r}");
        self.answer_delivered(&id);
        id
    }
}

fn lane_and_doc() -> Value {
    json!([
        { "column": "QA", "add": { "after": "REVIEW" }, "set": { "train": "merge" } },
        { "column": "REVIEW", "set": { "on_merged": "QA", "requires_merge": true } },
        { "crown_doc": "board", "text": "Merge after QA.", "base": "absent" },
    ])
}

/// D9: an undo puts every file back as it was before the Apply, the crown
/// is told on the hand's own road, and it happens once.
#[test]
fn an_undo_puts_the_files_back_and_tells_the_crown_once() {
    let mut b = bed();
    let (columns, doc) = (columns_file(&b), board_doc(&b));
    let id = b.applied(lane_and_doc());
    assert!(b.d.board.column("QA").is_some() && board_doc(&b).is_some());

    let op = Uuid::new_v4();
    let undo = Command::UndoProposal { ticket: b.crown, hand: id.clone(), operation: op };
    let r = b.local(undo.clone());
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    assert_eq!(columns_file(&b), columns, "columns.toml as before the Apply");
    assert_eq!(board_doc(&b), doc, "the CROWN.md Apply made is gone");
    assert!(b.d.board.column("QA").is_none());
    let h = b.hand(&id);
    let last = h.responses.last().unwrap();
    assert_eq!((last.kind.as_str(), h.status.as_str()), ("undone", "queued"));
    // QA's own setting goes with QA: four changes to undo.
    assert!(last.text.starts_with("Undone 4 of 4."), "{}", last.text);
    assert!(b.file(&id).undone.is_some());
    assert_eq!(b.local(undo), r, "the same operation replays its receipt");
    b.answer_delivered(&id);
    err(&b.undo(&id), "already undone");
}

/// T-1661: the sweep that closes an answered ask leaves an applied
/// proposal open, so its undo stays the person's.
#[test]
fn a_delivered_apply_stays_open_for_its_undo() {
    let mut b = bed();
    let id = b.applied(lane_and_doc());
    b.d.recover_answers();
    assert_eq!(b.hand(&id).status, "delivered");
    assert!(b.d.board.ticket(b.crown).unwrap().closed_hands.is_empty());
    assert_eq!(b.undo(&id)["resp"], "hand_receipt");
}

#[test]
fn completed_receipts_close_only_after_delivery_or_explicit_terminal_dismissal() {
    for outcome in ["applied", "undone", "rejected"] {
        for status in ["delivered", "asker_unavailable", "stale"] {
            let mut b = bed();
            let id = b.propose(qa())["id"].as_str().unwrap().to_owned();
            if outcome == "rejected" {
                let result = b.reject(&id, 1, Some("Keep the existing setup"));
                assert_eq!(result["resp"], "hand_receipt");
            } else {
                assert_eq!(b.apply(&id, None)["resp"], "hand_receipt");
                if outcome == "undone" {
                    b.answer_delivered(&id);
                    assert_eq!(b.undo(&id)["resp"], "hand_receipt");
                }
            }
            let revision = b.hand(&id).revision;
            let dismiss = Command::DismissProposal { ticket: b.crown, hand: id.clone(), revision };
            let set_status = |b: &mut Bed, status: &str| {
                b.d.save_ticket_change(b.crown, |t| {
                    t.open_hands.iter_mut().find(|h| h.id == id).unwrap().details.status =
                        status.into();
                })
                .unwrap();
            };
            for pending in ["queued", "sending", "delivery_unknown", "unsafe_input"] {
                set_status(&mut b, pending);
                err(&b.local(dismiss.clone()), "cannot be dismissed");
                assert_eq!(b.hand(&id).status, pending);
            }
            set_status(&mut b, status);
            let before = b.hand(&id);
            let file = b.file(&id);
            b.d.recover_answers();
            let auto_closed = status == "delivered" && outcome != "applied";
            if !auto_closed {
                err(
                    &b.local(Command::DismissProposal {
                        ticket: b.crown,
                        hand: id.clone(),
                        revision: revision - 1,
                    }),
                    "changed",
                );
                assert_eq!(b.local(dismiss.clone())["resp"], "ok");
                err(&b.local(dismiss), "no open proposal");
            }
            let ticket = b.d.board.ticket(b.crown).unwrap();
            let closed = ticket.closed_hands.iter().find(|c| c.hand.id == id).unwrap();
            assert_eq!(closed.hand, before);
            assert_eq!(
                closed.closed_by,
                if auto_closed { person_hand::ANSWERED } else { person_hand::DISMISSED }
            );
            assert_eq!(b.file(&id), file);
            assert_eq!(b.d.board.column("QA").is_some(), outcome == "applied");
            err(&b.undo(&id), "no open proposal");
        }
    }
}

/// T-2074: the crown lets go of an outcome it may have, but never of an
/// applied one, whose Undo is the person's; they may let go of either, and
/// what was applied stays.
#[test]
fn an_outcome_of_unknown_delivery_is_let_go_and_only_the_person_ends_undo() {
    for approve in [true, false] {
        let mut b = bed();
        let id = b.propose(qa())["id"].as_str().unwrap().to_owned();
        let said = if approve { b.apply(&id, None) } else { b.reject(&id, 1, None) };
        assert_eq!(said["resp"], "hand_receipt", "{said}");
        b.set_status(&id, "delivery_unknown");
        let revision = b.hand(&id).revision;
        let withdrawn = b.d.typed_hand(
            b.session,
            b.crown,
            Some(id.clone()),
            "The crown has it.".into(),
            person_hand::HandEdit {
                revision: Some(revision),
                operation: Some(Uuid::new_v4()),
                ..Default::default()
            },
        );
        if approve {
            assert!(matches!(&withdrawn, Response::Err { message }
                if message == "this revision already has a response"));
            assert_eq!(b.lower(&id, revision)["resp"], "ok");
        } else {
            assert!(matches!(withdrawn, Response::HandReceipt { .. }), "{withdrawn:?}");
        }
        assert!(b.d.board.ticket(b.crown).unwrap().open_hands.is_empty());
        assert_eq!(b.d.board.column("QA").is_some(), approve);
    }
}

/// The Apply's answer mid-dispatch: an undo waits. Not yet handed over
/// (queued, the crown busy): the undo goes, and its answer carries the
/// Apply's words first, since delivery sends a hand's last response alone.
#[test]
fn an_undo_waits_on_a_dispatch_and_carries_an_answer_not_yet_sent() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    assert_eq!(b.apply(&id, None)["resp"], "hand_receipt");
    let set = |b: &mut Bed, status: &str| b.set_status(&id, status);
    set(&mut b, "sending");
    err(&b.undo(&id), "on its way");
    assert!(b.d.board.column("QA").is_some(), "nothing undone");
    set(&mut b, "queued");
    assert_eq!(b.undo(&id)["resp"], "hand_receipt");
    let text = b.hand(&id).responses.last().unwrap().text.clone();
    assert!(
        text.starts_with("Approved: A QA lane.") && text.contains("\nUndone 1 of 1."),
        "{text}"
    );
}

/// A setting the person changed after the Apply is left and named; the
/// rest is undone.
#[test]
fn an_edit_since_the_apply_is_left_and_named() {
    let mut b = bed();
    let id = b.applied(lane_and_doc());
    let mut s = b.d.board.column("REVIEW").unwrap().settings.clone();
    s.on_merged = Some("TODO".into());
    b.d.board.set_column_settings("REVIEW", s).unwrap();
    store::save_columns(&b.d.paths, &b.d.board).unwrap();
    let r = b.undo(&id);
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    let review = &b.d.board.column("REVIEW").unwrap().settings;
    assert_eq!(review.on_merged.as_deref(), Some("TODO"), "the person's own edit stands");
    assert!(!review.requires_merge, "the setting the person left alone is undone");
    let text = b.hand(&id).responses.last().unwrap().text.clone();
    assert!(text.starts_with("Undone 3 of 4."), "{text}");
    assert!(text.contains("left as it is: REVIEW on_merged"), "{text}");
}

/// The undo of a new column the board needs is refused whole, in the
/// board's words, and writes nothing; so is one inside the undo band.
#[test]
fn an_undo_the_board_refuses_writes_nothing() {
    let mut b = bed();
    let id = b.applied(json!([{ "column": "QA", "add": {} }]));
    let names: Vec<String> = b.d.board.columns.iter().map(|c| c.name.clone()).collect();
    for n in names.iter().filter(|n| *n != "QA") {
        let mut s = b.d.board.column(n).unwrap().settings.clone();
        s.refuses_new = true;
        b.d.board.set_column_settings(n, s).unwrap();
    }
    store::save_columns(&b.d.paths, &b.d.board).unwrap();
    let before = columns_file(&b);
    err(&b.undo(&id), "the board's last column that takes them");
    assert_eq!(columns_file(&b), before);

    let mut b = bed();
    let id = b.applied(json!([{ "column": "QA", "add": {} }]));
    let gone = worker_ticket(Ulid::new(), "QA", "z");
    b.d.grace.insert(
        gone.id,
        GraceEntry {
            ticket: gone,
            sessions: Vec::new(),
            expires: Instant::now() + Duration::from_secs(60),
            discard_worktree: false,
            notes: Vec::new(),
            attachments: Vec::new(),
        },
    );
    err(&b.undo(&id), "undo band");
    assert!(b.d.board.column("QA").is_some());
}

/// D14: an undo is the person's at the computer holding the body; a phone
/// and an agent are refused.
#[test]
fn an_undo_is_the_persons_at_the_computer_holding_the_body() {
    let mut b = bed();
    let id = b.applied(qa());
    for p in [
        Principal::Paired { device: "d".into(), grant: "g".into() },
        Principal::Agent { session: b.session },
    ] {
        let r = b.by(
            p,
            Command::UndoProposal { ticket: b.crown, hand: id.clone(), operation: Uuid::new_v4() },
        );
        assert_eq!(r["resp"], "err", "{r}");
    }
    assert!(b.d.board.column("QA").is_some());
    std::fs::remove_file(files::path(&b.d.paths, &id).unwrap()).unwrap();
    err(&b.undo(&id), "on another computer: undo it there");
}

/// A body saved before undo: no `written`, no neighbours in the pre-image.
/// The undo reads `applied` and the column's place.
#[test]
fn a_file_saved_before_undo_still_undoes() {
    let mut b = bed();
    let columns = columns_file(&b);
    let id = b.applied(json!([{ "column": "REVIEW", "remove": true }]));
    let mut f = b.file(&id);
    f.outcome.as_mut().unwrap().written = None;
    for p in &mut f.pre {
        let m = p.before.as_object_mut().unwrap();
        m.remove("after");
        m.remove("before");
    }
    files::write(&b.d.paths, &f).unwrap();
    let r = b.undo(&id);
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    let names: Vec<String> = b.d.board.sorted_columns().iter().map(|c| c.name.clone()).collect();
    let before = store::load(&b.d.paths).unwrap().board;
    assert_eq!(names, before.sorted_columns().iter().map(|c| c.name.clone()).collect::<Vec<_>>());
    assert!(columns.contains("REVIEW") && names.contains(&"REVIEW".to_string()));
    let at = |n: &[String]| n.iter().position(|c| c == "REVIEW");
    let template: Vec<String> =
        Board::with_default_columns().sorted_columns().iter().map(|c| c.name.clone()).collect();
    assert_eq!(at(&names), at(&template), "back in its place");
}

/// Everything already put back by hand: no undo is recorded, and the crown
/// hears nothing.
#[test]
fn an_undo_with_nothing_left_to_put_back_is_refused() {
    let mut b = bed();
    let was = b.d.board.column("REVIEW").unwrap().settings.train;
    let id = b.applied(json!([{ "column": "REVIEW", "set": { "train": "rebase" } }]));
    let mut s = b.d.board.column("REVIEW").unwrap().settings.clone();
    s.train = was;
    b.d.board.set_column_settings("REVIEW", s).unwrap();
    store::save_columns(&b.d.paths, &b.d.board).unwrap();
    let responses = b.hand(&id).responses.len();
    err(&b.undo(&id), "nothing to undo");
    assert_eq!(b.hand(&id).responses.len(), responses);
    assert!(b.file(&id).undone.is_none());
}

#[test]
fn tag_proposal_stamp_sheet_and_grace_wearer() {
    let mut b = bed();
    let seen = b.d.setup_stamp();
    b.d.board.register_tag(2, "FIRST").unwrap();
    store::save_columns(&b.d.paths, &b.d.board).unwrap();
    let changes = json!([{"tag":{"name":"QA","group":2}}]);
    err(&b.propose_seen(changes.clone(), Some(seen), None), "setup changed");
    let id = b.propose(changes)["id"].as_str().unwrap().to_string();
    let (_, sheet, _) = sheet_of(&mut b, &id);
    assert_eq!(sheet.groups[0].head, "New tag QA  in group 2");
    let line = &sheet.lines[0];
    assert_eq!(
        (line.what.as_str(), line.before.as_str(), line.after.as_str()),
        ("New tag QA", "", "in group 2")
    );
    assert_eq!(b.apply(&id, None)["resp"], "hand_receipt");
    let mut gone = worker_ticket(Ulid::new(), "TODO", "z");
    gone.set_tag(2, Some("QA".into()));
    b.d.grace.insert(
        gone.id,
        GraceEntry {
            ticket: gone,
            sessions: vec![],
            expires: Instant::now() + Duration::from_secs(60),
            discard_worktree: false,
            notes: vec![],
            attachments: vec![],
        },
    );
    err(&b.undo(&id), "undo band");
    assert!(b.d.board.tag_def(2, "QA").is_some());
}

#[test]
fn retried_apply_can_undo_only_the_tag_its_earlier_write_created() {
    let mut b = bed();
    let id = b
        .propose(json!([{"tag":{"name":"OWN","group":2}}, {"tag":{"name":"OTHER","group":2}}]))
        ["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // The registry write landed before the hand's receipt. The person made
    // the other entry in the meantime; only OWN bears this hand's marker.
    b.d.board.register_tag(2, "OWN").unwrap();
    b.d.board.tags.last_mut().unwrap().proposal = Some(id.parse().unwrap());
    b.d.board.register_tag(2, "OTHER").unwrap();
    store::save_columns(&b.d.paths, &b.d.board).unwrap();
    assert_eq!(b.apply(&id, None)["resp"], "hand_receipt");
    assert_eq!(b.file(&id).outcome.unwrap().written, Some(vec![0]));
    b.answer_delivered(&id);
    assert_eq!(b.undo(&id)["resp"], "hand_receipt");
    assert!(b.d.board.tag_def(2, "OWN").is_none());
    assert!(b.d.board.tag_def(2, "OTHER").is_some());
}

#[test]
fn both_escape_heavy_playbooks_round_trip_and_each_record_is_checked_before_writes() {
    let mut b = bed();
    let paths = [b.d.paths.global_crown_file().unwrap(), b.d.paths.board_crown_file()];
    let originals = ["\"".repeat(32767) + "\n", "\\".repeat(32767) + "\n"];
    let replacements = ["\\".repeat(16383) + "\n", "\"".repeat(16383) + "\n"];
    let changes: Vec<_> = ["global", "board"]
        .iter()
        .enumerate()
        .map(|(i, scope)| {
            std::fs::write(&paths[i], &originals[i]).unwrap();
            let rev = mesimon_core::crowndoc::disk_rev(
                originals[i].as_bytes(),
                originals[i].len() as u64,
            );
            json!({"crown_doc":scope, "text":replacements[i], "base":proposal::rev_stamp(rev)})
        })
        .collect();
    let proposed = b.propose(json!(changes));
    let id = proposed["id"].as_str().expect("both documents fit the tool");
    let read = || paths.each_ref().map(|path| std::fs::read_to_string(path).unwrap());

    for undo in [false, true] {
        let saved = b.file(id);
        let mut padded = saved.clone();
        let size = files::encode(&saved).unwrap().len();
        let cap = files::MAX_FILE_BYTES as usize;
        padded.proposal.why.push_str(&"x".repeat(cap - size));
        let attempt = |b: &mut Bed| if undo { b.undo(id) } else { b.apply(id, None) };
        files::write(&b.d.paths, &padded).unwrap();
        let refused = attempt(&mut b);
        err(&refused, "the proposal's file would be");
        let bytes: usize = refused["message"]
            .as_str()
            .unwrap()
            .split_whitespace()
            .nth(5)
            .unwrap()
            .parse()
            .unwrap();
        // Leave just one byte too little room for the complete outcome.
        padded.proposal.why.truncate(padded.proposal.why.len() - (bytes - cap - 1));
        files::write(&b.d.paths, &padded).unwrap();
        err(&attempt(&mut b), &format!("would be {} bytes", cap + 1));
        assert_eq!(&read(), if undo { &replacements } else { &originals });
        assert_eq!(b.file(id), padded);
        files::write(&b.d.paths, &saved).unwrap();
        let receipt = attempt(&mut b);
        assert_eq!(receipt["resp"], "hand_receipt", "{receipt}");
    }
    assert_eq!(read(), originals);
    assert!(b.file(id).undone.is_some());
}

#[test]
fn a_tail_revision_and_a_lossy_pre_image_are_refused_before_any_write() {
    let mut b = bed();
    let path = b.d.paths.board_crown_file();
    let first = "a".repeat(17000) + "x\n";
    let second = "a".repeat(17000) + "y\n";
    let rev = |bytes: &[u8]| {
        proposal::rev_stamp(mesimon_core::crowndoc::disk_rev(bytes, bytes.len() as u64))
    };
    let change = |base| json!([{"crown_doc":"board","text":"short","base":base}]);
    std::fs::write(&path, &first).unwrap();
    let proposed = b.propose(change(rev(first.as_bytes())));
    let id = proposed["id"].as_str().unwrap();
    std::fs::write(&path, &second).unwrap();
    err(&b.propose(change(rev(first.as_bytes()))), "changed since it was read");
    err(&b.apply(id, None), "changed on disk");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), second);

    let invalid = vec![0xff; 16000];
    std::fs::write(&path, &invalid).unwrap();
    err(&b.propose(change(rev(&invalid))), "cannot be fully reviewed");
    assert_eq!(std::fs::read(&path).unwrap(), invalid);
}

#[test]
fn legacy_doc_undo_uses_the_saved_revision_to_recover_a_missing_final_newline() {
    for (original, old_read, recoverable) in [("rule\n\n", "rule\n", true), ("   \n", "", false)] {
        let mut b = bed();
        std::fs::write(b.d.paths.board_crown_file(), original).unwrap();
        let rev = mesimon_core::crowndoc::disk_rev(original.as_bytes(), original.len() as u64);
        let id =
            b.applied(json!([{"crown_doc":"board","base":proposal::rev_stamp(rev),"text":"new"}]));
        let mut f = b.file(&id);
        f.pre[0].before["text"] = json!(old_read);
        files::write(&b.d.paths, &f).unwrap();
        let result = b.undo(&id);
        if recoverable {
            assert_eq!(result["resp"], "hand_receipt", "{result}");
            assert_eq!(board_doc(&b).as_deref(), Some(original));
        } else {
            err(&result, "original bytes unavailable");
            assert_eq!(board_doc(&b).as_deref(), Some("new\n"));
            assert!(b.file(&id).undone.is_none());
        }
    }
}

// -------------------------------------------- Remote Control decisions (T-1755)

fn paired_origin() -> PairedHandOrigin {
    PairedHandOrigin { host: "11".repeat(16), device: "22".repeat(16), grant: "33".repeat(16) }
}

fn paired_principal() -> Principal {
    Principal::Paired { device: "22".repeat(16), grant: "33".repeat(16) }
}

#[test]
fn held_at_review_applies_open_doc_while_columns_toml_drift_refuses_in_preflight_without_adoption()
{
    // (a) Held-at-review: column setting moved before review; the sheet says
    // Approve is off, and an Apply anyway writes nothing, CROWN.md included.
    let mut b = bed();
    let id = b.propose(json!([
        { "column": "TODO", "set": { "on_merged": "DONE" } },
        { "crown_doc": "board", "text": "# Playbook\n- verify\n", "base": "absent" },
    ]))["id"]
        .as_str()
        .unwrap()
        .to_string();
    b.d.board.column_mut("TODO").unwrap().settings.on_merged = Some("REVIEW".into());
    store::save_columns(&b.d.paths, &b.d.board).unwrap();

    let (rev, sheet, _) = sheet_of(&mut b, &id);
    let counts = sheet.counts.clone().unwrap();
    assert_eq!((counts.applied, counts.skipped, counts.held, counts.refused), (1, 0, 1, 0));
    let f = b.file(&id);
    assert_eq!(sheet.keep, f.proposal.keys(), "approved whole (T-1836)");
    assert_eq!(
        sheet.blocked.as_deref(),
        Some("The board changed since claude proposed this. Reject it with a note, and claude can propose again.")
    );
    assert!(sheet.lines[0].changed);

    let applied = val(b.d.apply_proposal_as(
        &paired_principal(),
        Some(paired_origin()),
        b.crown,
        &id,
        rev,
        &sheet.digest,
        Some(&sheet.review_stamp),
        sheet.keep.clone(),
        Some("Doc only".into()),
        Uuid::new_v4(),
    ));
    // Approved whole (T-1836): the held setting stops the open document too.
    err(&applied, "nothing applied");
    assert!(board_doc(&b).is_none());
    assert_eq!(b.d.board.column("TODO").unwrap().settings.on_merged.as_deref(), Some("REVIEW"));

    // (b) Became held AFTER review via daemon/TUI column change: whole Apply refuses
    // preserving both CROWN.md and columns.toml.
    let mut b2 = bed();
    let id2 = b2.propose(json!([
        { "column": "TODO", "set": { "on_merged": "DONE" } },
        { "crown_doc": "board", "text": "# Playbook\n", "base": "absent" },
    ]))["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (rev2, sheet2, _) = sheet_of(&mut b2, &id2);
    b2.d.board.column_mut("TODO").unwrap().settings.on_merged = Some("REVIEW".into());
    store::save_columns(&b2.d.paths, &b2.d.board).unwrap();
    let cols_before = columns_file(&b2);

    let refused = val(b2.d.apply_proposal_as(
        &paired_principal(),
        Some(paired_origin()),
        b2.crown,
        &id2,
        rev2,
        &sheet2.digest,
        Some(&sheet2.review_stamp),
        sheet2.keep.clone(),
        None,
        Uuid::new_v4(),
    ));
    err(&refused, "changed since it was shown");
    // Drawn as the board is now: the held setting still stops it whole.
    let local_stamp = b2.stamp(&id2);
    let local_refused = val(b2.d.apply_proposal_as(
        &Principal::Local,
        None,
        b2.crown,
        &id2,
        rev2,
        &sheet2.digest,
        local_stamp.as_deref(),
        sheet2.keep.clone(),
        None,
        Uuid::new_v4(),
    ));
    err(&local_refused, "nothing applied");
    assert!(board_doc(&b2).is_none());
    assert_eq!(columns_file(&b2), cols_before);

    // (c) Direct edit to `columns.toml` on disk (`crown_budget = 7`, `description`) — even
    // when `columns_written` is still empty since boot — is NEVER adopted into `d.board` and
    // refuses column writes in `preflight` until a restart, before writing CROWN.md!
    let mut b3 = bed();
    assert!(b3.d.columns_written.is_empty(), "boot baseline starts with empty columns_written");
    let orig_budget3 = b3.d.board.crown_budget;
    let id3 = b3.propose(json!([
        { "column": "TODO", "set": { "on_merged": "DONE" } },
        { "crown_doc": "board", "text": "# Never written on drift\n", "base": "absent" },
    ]))["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (rev3, sheet3, _) = sheet_of(&mut b3, &id3);
    assert!(
        b3.d.columns_written.is_empty(),
        "reading a sheet must not seed or mutate columns_written"
    );

    let mut external3 = b3.d.board.clone();
    external3.crown_budget = 7;
    external3.column_mut("TODO").unwrap().settings.description = Some("Direct disk note".into());
    store::save_columns(&b3.d.paths, &external3).unwrap();
    let drifted_cols = columns_file(&b3);

    // Malformed `columns.toml` refuses whole before writing CROWN.md.
    let cols_path = b3.d.paths.board_dir.join("board/columns.toml");
    std::fs::write(&cols_path, "not valid = [[[ toml").unwrap();
    let bad_cols = val(b3.d.apply_proposal_as(
        &paired_principal(),
        Some(paired_origin()),
        b3.crown,
        &id3,
        rev3,
        &sheet3.digest,
        Some(&sheet3.review_stamp),
        sheet3.keep.clone(),
        None,
        Uuid::new_v4(),
    ));
    err(&bad_cols, "columns.toml could not be read and is being preserved");
    assert!(board_doc(&b3).is_none(), "CROWN.md must not be written when columns.toml is corrupt");

    // Valid externally edited `columns.toml` (`crown_budget = 7`) ALSO refuses in `preflight`
    // and leaves `d.board`, `CROWN.md`, and `columns.toml` untouched!
    std::fs::write(&cols_path, &drifted_cols).unwrap();
    let drift_refused = val(b3.d.apply_proposal_as(
        &paired_principal(),
        Some(paired_origin()),
        b3.crown,
        &id3,
        rev3,
        &sheet3.digest,
        Some(&sheet3.review_stamp),
        sheet3.keep.clone(),
        None,
        Uuid::new_v4(),
    ));
    err(&drift_refused, "columns.toml changed on disk since this daemon started");
    let local_stamp = b3.stamp(&id3);
    let local_drift_refused = val(b3.d.apply_proposal_as(
        &Principal::Local,
        None,
        b3.crown,
        &id3,
        rev3,
        &sheet3.digest,
        local_stamp.as_deref(),
        sheet3.keep,
        None,
        Uuid::new_v4(),
    ));
    err(&local_drift_refused, "columns.toml changed on disk since this daemon started");
    assert_eq!(
        b3.d.board.crown_budget, orig_budget3,
        "crown_budget must never be adopted from disk"
    );
    assert!(b3.d.board.column("TODO").unwrap().settings.description.is_none());
    assert!(b3.d.board.column("TODO").unwrap().settings.on_merged.is_none());
    assert!(board_doc(&b3).is_none(), "CROWN.md must not be written when preflight refuses drift");
    assert_eq!(columns_file(&b3), drifted_cols, "on-disk columns.toml must be preserved untouched");

    // (d) Crown writes `.mesimon/board/columns.toml` (`crown_budget = 7`),
    // then calls `propose_change`: neither `propose_change` nor sheet/diff reads ever adopt it!
    let mut b4 = bed();
    let orig_budget4 = b4.d.board.crown_budget;
    let mut planted = b4.d.board.clone();
    planted.crown_budget = 7;
    store::save_columns(&b4.d.paths, &planted).unwrap();

    let stale_propose = b4.propose_seen(
        json!([{ "column": "TODO", "set": { "on_merged": "DONE" } }]),
        Some("stale-seen".into()),
        None,
    );
    err(&stale_propose, "setup changed since it was read");
    assert_eq!(b4.d.board.crown_budget, orig_budget4);

    let id4 = b4.propose(json!([
        { "column": "TODO", "set": { "on_merged": "DONE" } },
        { "crown_doc": "board", "text": "# Crown rules\n", "base": "absent" },
    ]))["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(b4.d.board.crown_budget, orig_budget4);
    let (rev4, sheet4, _) = sheet_of(&mut b4, &id4);
    let _ =
        b4.d.proposal_diff_page(
            b4.crown,
            &id4,
            rev4,
            &sheet4.digest,
            sheet4.lines[1].doc_rev.as_deref().unwrap(),
            &sheet4.lines[1].key,
            0,
        )
        .unwrap();
    assert_eq!(b4.d.board.crown_budget, orig_budget4);

    let apply4 = val(b4.d.apply_proposal_as(
        &paired_principal(),
        Some(paired_origin()),
        b4.crown,
        &id4,
        rev4,
        &sheet4.digest,
        Some(&sheet4.review_stamp),
        sheet4.keep,
        None,
        Uuid::new_v4(),
    ));
    err(&apply4, "columns.toml changed on disk since this daemon started");
    assert_eq!(b4.d.board.crown_budget, orig_budget4);
    assert!(board_doc(&b4).is_none());
}

#[test]
fn review_stamp_catches_already_so_restored_to_base() {
    let mut b = bed();
    let doc_path = b.d.paths.board_crown_file();
    let base_text = "# Old rules\n";
    let want_text = "# New rules\n";
    std::fs::write(&doc_path, base_text).unwrap();
    let base_rev = proposal::rev_stamp(mesimon_core::crowndoc::disk_rev(
        base_text.as_bytes(),
        base_text.len() as u64,
    ));
    let id = b.propose(json!([
        { "crown_doc": "board", "text": want_text, "base": base_rev },
        { "column": "TODO", "set": { "on_merged": "DONE" } },
    ]))["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Put want_text on disk before review: the document reads already so.
    std::fs::write(&doc_path, want_text).unwrap();
    let (rev, sheet, _) = sheet_of(&mut b, &id);
    assert_eq!(sheet.lines[0].state, "already so");
    assert!(sheet.lines[0].diff.is_empty(), "nothing to read where nothing changes");

    // Now restore the document to `base_text` before Approve: revision and
    // digest are identical, yet the person never saw a diff.
    std::fs::write(&doc_path, base_text).unwrap();
    let refused = val(b.d.apply_proposal_as(
        &paired_principal(),
        Some(paired_origin()),
        b.crown,
        &id,
        rev,
        &sheet.digest,
        Some(&sheet.review_stamp),
        sheet.keep.clone(),
        None,
        Uuid::new_v4(),
    ));
    err(&refused, "changed since it was shown");
    assert_eq!(std::fs::read_to_string(&doc_path).unwrap(), base_text);

    // A fresh read shows the diff and a new stamp.
    let (_, fresh, _) = sheet_of(&mut b, &id);
    assert!(!fresh.lines[0].diff.is_empty());
    assert_ne!(fresh.review_stamp, sheet.review_stamp);
    // Approved whole: a page's keep that leaves a change out is refused.
    let part = val(b.d.apply_proposal_as(
        &paired_principal(),
        Some(paired_origin()),
        b.crown,
        &id,
        rev,
        &fresh.digest,
        Some(&fresh.review_stamp),
        vec![fresh.keep[1].clone()],
        None,
        Uuid::new_v4(),
    ));
    err(&part, "approved or rejected whole");
}

#[test]
fn proposal_diff_pages_contiguously_within_cap_and_refuses_stale_doc_rev() {
    use mesimon_core::mesophon::Reply;
    let mut b = bed();
    let doc_path = b.d.paths.board_crown_file();
    let old_text = "a\n".repeat(2000);
    let new_text = "b\n".repeat(2000);
    std::fs::write(&doc_path, &old_text).unwrap();
    let base_rev = proposal::rev_stamp(mesimon_core::crowndoc::disk_rev(
        old_text.as_bytes(),
        old_text.len() as u64,
    ));
    let id = b.propose(json!([{ "crown_doc": "board", "text": new_text, "base": base_rev }]))["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (rev, truncated_sheet, bytes) = sheet_of(&mut b, &id);
    assert!(bytes.unwrap() <= 48 * 1024);
    assert!(truncated_sheet.diff_truncated);
    let g = &truncated_sheet.lines[0];
    let key = g.key.clone();
    let doc_rev = g.doc_rev.clone().unwrap();
    assert!(g.diff.len() < g.diff_total);

    let mut collected = Vec::new();
    let mut offset = 0usize;
    let mut pages = 0usize;
    while offset < g.diff_total {
        let reply = b
            .d
            .proposal_diff_page(b.crown, &id, rev, &truncated_sheet.digest, &doc_rev, &key, offset)
            .unwrap();
        let size = serde_json::to_vec(&reply).unwrap().len();
        assert!(size <= 48 * 1024, "page size {size}");
        let Reply::ProposalDiff { total, rows, offset: got_off, .. } = reply else {
            panic!("{reply:?}")
        };
        assert_eq!(got_off, offset);
        assert_eq!(total, g.diff_total);
        assert!(!rows.is_empty());
        offset += rows.len();
        collected.extend(rows);
        pages += 1;
    }
    assert!(pages >= 2, "expected multiple pages, got {pages}");
    assert_eq!(collected.len(), g.diff_total);
    assert_eq!(
        collected[..g.diff.len()],
        g.diff[..],
        "the pages go on where the sheet's rows stop"
    );

    // Modifying CROWN.md on disk invalidates `doc_rev` on the next page request.
    std::fs::write(&doc_path, "# Changed mid-read\n").unwrap();
    let err_msg =
        b.d.proposal_diff_page(b.crown, &id, rev, &truncated_sheet.digest, &doc_rev, &key, 0)
            .unwrap_err();
    assert!(err_msg.contains("changed since it was shown"), "{err_msg}");
}

#[test]
fn paired_partial_undo_across_restart_replay_binding_revocation_and_two_proposal_notes_union() {
    let mut b = bed();
    // Seed a board tier picked by a worker ticket so removing it produces a "not restored" line,
    // and an original CROWN.md so Undo restores exact bytes.
    b.d.board.tiers.push(mesimon_core::tier::Tier {
        id: "01FAST".into(),
        name: "fast".into(),
        provider: mesimon_core::board::AgentProvider::ClaudeCode,
        model: "sonnet".into(),
        effort: mesimon_core::tier::Effort::Medium,
        description: String::new(),
    });
    let worker_id = Ulid::new();
    let mut worker = worker_ticket(worker_id, "TODO", "b");
    worker.short_key = "T-2".into();
    worker.tier = Some("01FAST".into());
    store::save_ticket(&b.d.paths, &worker).unwrap();
    b.d.board.tickets.push(worker);
    store::save_columns(&b.d.paths, &b.d.board).unwrap();

    let doc_path = b.d.paths.board_crown_file();
    let original_doc = "# Original playbook\n- rule one\n";
    std::fs::write(&doc_path, original_doc).unwrap();
    let base_rev = proposal::rev_stamp(mesimon_core::crowndoc::disk_rev(
        original_doc.as_bytes(),
        original_doc.len() as u64,
    ));

    let id = b.propose(json!([
        { "tag": { "name": "ALREADY", "group": 2 } },
        { "tag": { "name": "SKIPME", "group": 3 } },
        { "column": "TODO", "set": { "on_merged": "DONE" } },
        { "tier": "01FAST", "scope": "board", "remove": true },
        { "crown_doc": "board", "text": "# Updated playbook\n- rule two\n", "base": base_rev },
    ]))["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Two-proposal Notes `proposed` union (E7): open a second live proposal targeting board CROWN.md.
    let id2 = b.propose(json!([
        { "crown_doc": "board", "text": "# Second proposal\n", "base": base_rev },
    ]))["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(b.d.crown_doc_proposed(b.crown, CrownScope::Board));
    assert!(!b.d.crown_doc_proposed(b.crown, CrownScope::Global));
    // Skipping board CROWN.md on id2 leaves id's marker active!
    let f2 = b.file(&id2);
    b.local(Command::SetProposalSkips {
        ticket: b.crown,
        hand: id2.clone(),
        revision: 1,
        skipped: vec![f2.proposal.key(0)],
    });
    assert!(b.d.crown_doc_proposed(b.crown, CrownScope::Board));
    // Rejecting id2 still leaves id's marker active.
    b.d.reject_proposal_as(
        &paired_principal(),
        Some(paired_origin()),
        b.crown,
        &id2,
        1,
        Some(&f2.proposal.digest()),
        None,
        Uuid::new_v4(),
    );
    assert!(b.d.crown_doc_proposed(b.crown, CrownScope::Board));

    // Make tag ALREADY independently AlreadySo on the board before Apply, and skip SKIPME.
    b.d.board.register_tag(2, "ALREADY").unwrap();
    store::save_columns(&b.d.paths, &b.d.board).unwrap();
    let f = b.file(&id);
    b.local(Command::SetProposalSkips {
        ticket: b.crown,
        hand: id.clone(),
        revision: 1,
        skipped: vec![f.proposal.key(1)],
    });
    let (rev, sheet, _) = sheet_of(&mut b, &id);
    let keep: Vec<String> = sheet
        .groups
        .iter()
        .flat_map(|g| &g.rows)
        .filter(|r| r.tick == "kept")
        .map(|r| r.key.clone())
        .collect();

    let op = Uuid::new_v4();
    let applied = val(b.d.apply_proposal_as(
        &paired_principal(),
        Some(paired_origin()),
        b.crown,
        &id,
        rev,
        &sheet.digest,
        Some(&sheet.review_stamp),
        keep.clone(),
        Some("Ship QA".into()),
        op,
    ));
    assert_eq!(applied["resp"], "hand_receipt", "{applied}");
    assert!(!b.d.crown_doc_proposed(b.crown, CrownScope::Board));

    // Exact replay returns the same receipt (1 decision); mutated note/selection/origin refuses!
    let exact_replay = val(b.d.apply_proposal_as(
        &paired_principal(),
        Some(paired_origin()),
        b.crown,
        &id,
        rev,
        &sheet.digest,
        Some(&sheet.review_stamp),
        keep.clone(),
        Some("Ship QA".into()),
        op,
    ));
    assert_eq!(exact_replay, applied);
    assert_eq!(b.hand(&id).responses.len(), 1);
    let mutated_note = val(b.d.apply_proposal_as(
        &paired_principal(),
        Some(paired_origin()),
        b.crown,
        &id,
        rev,
        &sheet.digest,
        Some(&sheet.review_stamp),
        keep.clone(),
        Some("Different note".into()),
        op,
    ));
    err(&mutated_note, "operation id already used for different input");
    let other_origin = PairedHandOrigin { device: "99".repeat(16), ..paired_origin() };
    let mutated_origin = val(b.d.apply_proposal_as(
        &Principal::Paired { device: "99".repeat(16), grant: "33".repeat(16) },
        Some(other_origin),
        b.crown,
        &id,
        rev,
        &sheet.digest,
        Some(&sheet.review_stamp),
        keep,
        Some("Ship QA".into()),
        op,
    ));
    err(&mutated_origin, "operation id already used for different input");

    // Feed attribution names `"paired"`, never `"local"`, and response `by` names `device:<hex>`.
    b.d.feed.flush().unwrap();
    let feed = std::fs::read_to_string(b.d.paths.activity_log()).unwrap();
    assert!(feed.contains("\"actor\":\"paired\""), "{feed}");
    assert!(!feed.contains("\"actor\":\"local\""), "{feed}");
    assert!(feed.contains("apply_proposal"), "{feed}");
    assert_eq!(
        b.hand(&id).responses.last().unwrap().paired.as_ref().unwrap().device,
        "22".repeat(16)
    );

    // ReplyHand recovery never offers cancel/edit/resend on committed outcomes.
    assert!(b.d.hand_review(b.crown, &b.hand(&id)).is_none());

    // Edit TODO's on_merged setting on desktop, reconstruct board from disk, then Undo!
    b.d.board.column_mut("TODO").unwrap().settings.on_merged = Some("REVIEW".into());
    store::save_columns(&b.d.paths, &b.d.board).unwrap();
    let loaded = store::load(&b.d.paths).unwrap();
    b.d.board = loaded.board;
    b.d.columns_written.clear();

    let undo_op = Uuid::new_v4();
    let undone = val(b.d.undo_proposal_as(
        &paired_principal(),
        Some(paired_origin()),
        b.crown,
        &id,
        undo_op,
    ));
    assert_eq!(undone["resp"], "hand_receipt", "{undone}");
    // Original CROWN.md restored byte-for-byte; edited TODO setting and ALREADY tag survive;
    // SKIPME stays absent; "not restored" names T-2's removed tier pick!
    assert_eq!(std::fs::read_to_string(&doc_path).unwrap(), original_doc);
    assert_eq!(b.d.board.column("TODO").unwrap().settings.on_merged.as_deref(), Some("REVIEW"));
    assert!(b.d.board.tag_def(2, "ALREADY").is_some(), "AlreadySo tag not owned by Undo");
    assert!(b.d.board.tag_def(3, "SKIPME").is_none(), "Skipped tag untouched by Undo");
    assert!(b.d.board.tiers.iter().any(|t| t.name == "fast"), "removed tier restored");
    let undo_words = b.hand(&id).responses.last().unwrap().text.clone();
    assert!(undo_words.contains("left as it is: TODO"), "{undo_words}");
    assert!(undo_words.contains("not restored: tickets that had picked fast"), "{undo_words}");
}

#[test]
fn grant_revocation_preserves_outcome_but_reopens_a_question() {
    let enable_without_grant = |d: &mut Daemon| -> PairedHandOrigin {
        let relay = mesimon_team::relay::RelayEndpoint::parse("relay.example:9000").unwrap();
        let dev = crate::team::device::DeviceFile::fresh("host".into(), relay);
        let host = dev.keys().unwrap().id().to_hex();
        d.team.set_device(Some(dev));
        PairedHandOrigin { host, ..paired_origin() }
    };

    // 1. Queued paired Apply whose grant is absent/revoked before dispatch -> "not_sent" (dismissible), NEVER "open".
    let mut b = bed();
    let origin1 = enable_without_grant(&mut b.d);
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    let (rev, sheet, _) = sheet_of(&mut b, &id);
    let keep: Vec<String> =
        sheet.groups.iter().flat_map(|g| &g.rows).map(|r| r.key.clone()).collect();
    let applied = val(b.d.apply_proposal_as(
        &paired_principal(),
        Some(origin1),
        b.crown,
        &id,
        rev,
        &sheet.digest,
        Some(&sheet.review_stamp),
        keep,
        None,
        Uuid::new_v4(),
    ));
    assert_eq!(applied["resp"], "hand_receipt");
    assert_eq!(b.hand(&id).status, "queued");
    b.d.drain_hand_answers();
    let h = b.hand(&id);
    assert_eq!(h.status, "not_sent", "revoked queued Apply must become not_sent, never open");
    assert!(h.dismissible_proposal());
    assert!(b.d.board.column("QA").is_some(), "committed column write stands");
    let dismissed = val(b.d.dismiss_proposal_as(&Principal::Local, b.crown, &id, h.revision));
    assert_eq!(dismissed["resp"], "ok", "{dismissed}");

    // 2. Post-permit "sending" paired Reject whose grant is revoked -> "delivery_unknown", NEVER "open".
    let mut b2 = bed();
    let origin2 = enable_without_grant(&mut b2.d);
    let id2 = b2.propose(qa())["id"].as_str().unwrap().to_string();
    let (rev2, sheet2, _) = sheet_of(&mut b2, &id2);
    let op2 = Uuid::new_v4();
    b2.d.reject_proposal_as(
        &paired_principal(),
        Some(origin2),
        b2.crown,
        &id2,
        rev2,
        Some(&sheet2.digest),
        None,
        op2,
    );
    let mut hands2 = b2.d.board.ticket(b2.crown).unwrap().person_hands();
    hands2.open_hands[0].details.status = "sending".into();
    b2.d.save_person_hands(b2.crown, hands2).unwrap();
    b2.d.answer_attempts.insert(op2, std::time::Instant::now());
    b2.d.drain_hand_answers();
    assert_eq!(b2.hand(&id2).status, "delivery_unknown");

    // Revoking a queued question returns the intact proposal to the person.
    let mut b3 = bed();
    let origin3 = enable_without_grant(&mut b3.d);
    let id3 = b3.propose(qa())["id"].as_str().unwrap().to_string();
    let queued = val(b3.d.accept_hand_answers(
        b3.crown,
        Uuid::new_v4(),
        vec![person_hand::AnswerInput {
            id: id3.clone(),
            revision: 1,
            kind: "clarify".into(),
            text: "Why after REVIEW?".into(),
            note: None,
        }],
        person_hands::answers::AnswerSource::Reviewed(origin3, "[\"clarify\"]"),
        |d, hands| d.save_person_hands(b3.crown, hands),
    ));
    assert_eq!(queued["resp"], "hand_receipt", "{queued}");
    b3.d.drain_hand_answers();
    assert_eq!((b3.hand(&id3).status.as_str(), b3.hand(&id3).revision), ("open", 3));
    let (rev3, sheet3, _) = sheet_of(&mut b3, &id3);
    assert_eq!(rev3, 3);
    assert_eq!(sheet3.count, 2);
}

// ------------------------------------------------------- T-1836 review

impl Bed {
    /// Approve as a client that drew the sheet with `stamp`.
    fn apply_shown(&mut self, id: &str, review_stamp: Option<String>) -> Value {
        let f = self.file(id);
        self.local(Command::ApplyProposal {
            ticket: self.crown,
            hand: id.into(),
            revision: self.hand(id).revision,
            digest: f.proposal.digest(),
            review_stamp,
            keep: f.proposal.keys(),
            note: None,
            operation: Uuid::new_v4(),
        })
    }
}

/// Review P1·1: a local Approve writes only what its screen showed. The
/// rules were on disk when the sheet was drawn ("already so", no diff) and
/// gone by the press: the Approve is refused and no file is made. One that
/// names no screen (a client from before) is told to open it again.
#[test]
fn a_local_approve_writes_only_what_its_screen_showed() {
    let mut b = bed();
    let changes = json!([{ "crown_doc": "board", "text": "QA rules", "base": "absent" }]);
    let id = b.propose(changes)["id"].as_str().unwrap().to_string();
    std::fs::write(b.d.paths.board_dir.join("CROWN.md"), "QA rules\n").unwrap();
    let drawn = b.stamp(&id);
    std::fs::remove_file(b.d.paths.board_dir.join("CROWN.md")).unwrap();
    err(&b.apply_shown(&id, drawn), "changed since it was shown");
    assert_eq!(board_doc(&b), None, "no file the person never saw");
    err(&b.apply_shown(&id, None), "open it again");
    assert_eq!(board_doc(&b), None);
    // Drawn again, as the file is now, it goes.
    let now = b.stamp(&id);
    assert_eq!(b.apply_shown(&id, now)["resp"], "hand_receipt");
    assert_eq!(board_doc(&b).as_deref(), Some("QA rules\n"));
}

/// Review P1·2: the column approved is the column shown. A column added
/// beside it after the sheet was drawn moves its place and stops the old
/// screen's Approve; a column of the same name the person made is theirs,
/// so the proposal cannot be approved and their column is left alone.
#[test]
fn the_column_approved_is_the_column_shown() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    let drawn = b.stamp(&id);
    b.d.board.add_column("HOTFIX".into(), Some("REVIEW")).unwrap();
    store::save_columns(&b.d.paths, &b.d.board).unwrap();
    err(&b.apply_shown(&id, drawn), "changed since it was shown");
    assert!(b.d.board.column("QA").is_none());

    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_string();
    b.d.board.add_column("QA".into(), Some("TODO")).unwrap();
    store::save_columns(&b.d.paths, &b.d.board).unwrap();
    let before = b.d.board.column("QA").unwrap().settings.clone();
    let (_, sheet) = b.d.proposal_sheet_for(&Principal::Local, b.crown, &id).unwrap();
    assert!(sheet.blocked.is_some(), "{sheet:?}");
    assert!(sheet.lines[0].changed, "{:?}", sheet.lines[0]);
    let now = b.stamp(&id);
    assert_eq!(b.apply_shown(&id, now)["resp"], "err");
    assert_eq!(b.d.board.column("QA").unwrap().settings, before, "the person's QA untouched");
}

/// A board whose `board/` folder takes no new file: the column write stops
/// after the `CROWN.md` landed.
fn columns_unwritable(b: &Bed, on: bool) {
    use std::os::unix::fs::PermissionsExt;
    let dir = b.d.paths.board_dir.join("board");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(if on { 0o555 } else { 0o755 }))
        .unwrap();
}

fn doc_and_qa() -> Value {
    json!([
        { "crown_doc": "board", "text": "Merge after QA.", "base": "absent" },
        { "column": "QA", "add": { "after": "REVIEW" } },
    ])
}

/// Review P1·3: an Approve that stops partway records what landed. Reject
/// then puts it back and tells the crown so; it never says "Nothing changed"
/// over a file on disk.
#[test]
fn a_partial_write_is_recorded_and_reject_puts_it_back() {
    let mut b = bed();
    let id = b.propose(doc_and_qa())["id"].as_str().unwrap().to_string();
    columns_unwritable(&b, true);
    let r = b.apply(&id, None);
    columns_unwritable(&b, false);
    err(&r, "board CROWN.md written");
    assert_eq!(board_doc(&b).as_deref(), Some("Merge after QA.\n"));
    assert!(b.d.board.column("QA").is_none());
    assert_eq!(b.file(&id).proposal.landed, vec![0], "the press's own record");
    assert!(b.file(&id).outcome.is_none());
    let r = b.reject(&id, 1, None);
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    assert_eq!(board_doc(&b), None, "what landed is put back");
    let last = b.hand(&id).responses.last().cloned().unwrap();
    assert_eq!(last.kind, "rejected");
    assert!(!last.text.contains("Nothing changed"), "{}", last.text);
    assert!(last.text.contains("what it wrote is put back"), "{}", last.text);
}

/// Review P1·3, the other road: the press again finishes it, and Undo puts
/// back what both presses wrote, the first one's `CROWN.md` included.
#[test]
fn a_retry_after_a_partial_write_undoes_whole() {
    let mut b = bed();
    let id = b.propose(doc_and_qa())["id"].as_str().unwrap().to_string();
    columns_unwritable(&b, true);
    err(&b.apply(&id, None), "Approve again finishes what is left");
    columns_unwritable(&b, false);
    let r = b.apply(&id, None);
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    assert!(b.d.board.column("QA").is_some());
    b.answer_delivered(&id);
    let r = b.undo(&id);
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    assert!(b.d.board.column("QA").is_none());
    assert_eq!(board_doc(&b), None, "the first press's file goes back too");
}

fn proposals_unwritable(b: &Bed, on: bool) {
    use std::os::unix::fs::PermissionsExt;
    let dir = b.d.paths.board_dir.join("board/proposals");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(if on { 0o555 } else { 0o755 }))
        .unwrap();
}

/// Round 2 (c): with only `board/proposals/` unwritable at Approve, the
/// retry finishes once it is writable again, and every answer on the way
/// tells the truth about what is on disk: an Approve that cannot record
/// itself writes nothing, so a Reject's "Nothing changed" holds.
#[test]
fn an_approve_that_cannot_record_itself_leaves_a_retry_and_a_true_reject() {
    for then_reject in [false, true] {
        let mut b = bed();
        let id = b.propose(doc_and_qa())["id"].as_str().unwrap().to_string();
        proposals_unwritable(&b, true);
        let r = b.apply(&id, None);
        proposals_unwritable(&b, false);
        assert_eq!(r["resp"], "err", "{r}");
        let on_disk = b.d.board.column("QA").is_some() || board_doc(&b).is_some();
        if then_reject {
            let r = b.reject(&id, 1, None);
            assert_eq!(r["resp"], "hand_receipt", "{r}");
            let said = b.hand(&id).responses.last().cloned().unwrap().text;
            assert!(
                !said.contains("Nothing changed")
                    || (b.d.board.column("QA").is_none() && board_doc(&b).is_none()),
                "{said}"
            );
            assert!(!on_disk || !said.contains("Nothing changed"), "{said}");
        } else {
            let r = b.apply(&id, None);
            assert_eq!(r["resp"], "hand_receipt", "the retry finishes: {r}");
            assert!(b.d.board.column("QA").is_some());
            assert!(board_doc(&b).is_some());
        }
    }
}

/// Round 2 (d): a local Apply's operation is saved in the form builds before
/// T-1836 saved it, so the same operation retried, by this build or by a
/// client from before with no stamp, replays its receipt.
#[test]
fn a_committed_local_apply_replays_across_the_upgrade() {
    let mut b = bed();
    let id = b.propose(doc_and_qa())["id"].as_str().unwrap().to_string();
    let f = b.file(&id);
    let (digest, keep) = (f.proposal.digest(), f.proposal.keys());
    let operation = Uuid::new_v4();
    let stamp = b.stamp(&id);
    let send = |b: &mut Bed, review_stamp: Option<String>| {
        b.local(Command::ApplyProposal {
            ticket: b.crown,
            hand: id.clone(),
            revision: 1,
            digest: digest.clone(),
            review_stamp,
            keep: keep.clone(),
            note: None,
            operation,
        })
    };
    let first = send(&mut b, stamp.clone());
    assert_eq!(first["resp"], "hand_receipt", "{first}");
    let saved = b.hand(&id).operations.iter().find(|o| o.operation == operation).cloned().unwrap();
    assert_eq!(
        saved.request,
        json!(["apply", id, 1, digest, keep, null]).to_string(),
        "the request as an earlier build wrote it"
    );
    for retry in [stamp, None] {
        let again = send(&mut b, retry);
        assert_eq!(again, first, "the saved receipt, not a second write");
    }
}

/// Review P1·4: Undo never takes away a column the person edited after
/// approving: it stays, with their edit, and the crown is told which.
#[test]
fn undo_leaves_a_column_edited_since_and_says_so() {
    let mut b = bed();
    let id = b.applied(lane_and_doc());
    let mut s = b.d.board.column("QA").unwrap().settings.clone();
    s.description = Some("a second read".into());
    b.d.board.set_column_settings("QA", s).unwrap();
    store::save_columns(&b.d.paths, &b.d.board).unwrap();
    let r = b.undo(&id);
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    let qa = b.d.board.column("QA").expect("the person's column stays");
    assert_eq!(qa.settings.description.as_deref(), Some("a second read"));
    assert_eq!(board_doc(&b), None, "the rest is undone");
    let last = b.hand(&id).responses.last().cloned().unwrap();
    assert!(last.text.contains("QA was edited since you approved"), "{}", last.text);
}

/// Review P2·6: a page from before T-1836 reads the `CROWN.md` diff and
/// what pages it in its groups, so it never approves from a line count.
#[test]
fn an_older_pages_groups_carry_the_diff_and_its_pages() {
    let mut b = bed();
    let changes = json!([{ "crown_doc": "board", "text": "one\ntwo\nthree", "base": "absent" }]);
    let id = b.propose(changes)["id"].as_str().unwrap().to_string();
    let (_, sheet) = b.d.proposal_sheet_for(&Principal::Local, b.crown, &id).unwrap();
    let g = &sheet.groups[0];
    assert_eq!(g.diff.len(), 3, "{g:?}");
    assert_eq!(g.diff_total, 3);
    assert_eq!(g.doc.as_deref(), Some("crown:board"));
    assert!(g.doc_rev.is_some() && !g.rows[0].key.is_empty());
}

// An Approve stopped after the document. Its hand still owns that write.
impl Bed {
    fn partial(&mut self) -> String {
        let id = self.propose(doc_and_qa())["id"].as_str().unwrap().to_owned();
        columns_unwritable(self, true);
        let r = self.apply(&id, None);
        columns_unwritable(self, false);
        err(&r, "board CROWN.md written");
        assert_eq!(self.file(&id).proposal.landed, vec![0]);
        assert_eq!(board_doc(self).as_deref(), Some("Merge after QA.\n"));
        id
    }

    fn proposal_state(&mut self, id: &str) -> impl PartialEq + std::fmt::Debug {
        self.d.feed.flush().unwrap();
        let paths = &self.d.paths;
        let t = self.d.board.ticket(self.crown).unwrap();
        (
            t.open_hands.clone(),
            std::fs::read(store::ticket_path(paths, &t.short_key)).unwrap(),
            std::fs::read(files::path(paths, id).unwrap()).unwrap(),
            self.d.board_version,
            std::fs::read(paths.activity_log()).unwrap(),
            std::fs::read(paths.crown_acts_file()).ok(),
        )
    }
}

#[test]
fn a_partial_approve_refuses_replacement_and_still_owns_the_write() {
    for reject in [true, false] {
        let mut b = bed();
        let id = b.partial();
        let before = b.proposal_state(&id);
        let seen = b.d.setup_stamp();
        for changes in [qa(), doc_and_qa()] {
            let r = b.propose_seen(changes, Some(seen.clone()), Some(id.clone()));
            err(&r, "already applied");
            assert_eq!(b.proposal_state(&id), before);
        }
        err(&b.propose(qa()), "already applied");
        assert_eq!(b.proposal_state(&id), before);
        if reject {
            assert_eq!(b.reject(&id, 1, None)["resp"], "hand_receipt");
            assert!(!b.hand(&id).responses.last().unwrap().text.contains("Nothing changed"));
        } else {
            assert_eq!(b.apply(&id, None)["resp"], "hand_receipt");
            b.answer_delivered(&id);
            assert_eq!(b.undo(&id)["resp"], "hand_receipt");
        }
        assert_eq!(board_doc(&b), None);
        assert!(b.d.board.column("QA").is_none());
        assert_eq!(b.propose(qa())["status"], "opened");
    }
}

#[test]
fn a_partial_write_cannot_become_a_sibling_renewals_base() {
    let mut b = bed();
    let verify = json!([{ "column": "VERIFY", "add": { "after": "REVIEW" } }]);
    let other = b.propose(verify.clone())["id"].as_str().unwrap().to_owned();
    let id = b.partial();
    let before = b.proposal_state(&id);
    let sibling = b.proposal_state(&other);
    let seen = b.d.setup_stamp();
    let changed = json!([{
        "crown_doc": "board", "text": "Second rule.", "base": stamp_for_test(b"Merge after QA.\n")
    }]);
    err(&b.propose_seen(changed, Some(seen.clone()), Some(other.clone())), PARTIAL);
    assert_eq!(b.proposal_state(&other), sibling);
    assert_eq!(b.proposal_state(&id), before);

    // A matching body takes no new base, with or without the sibling's id.
    for target in [Some(other.clone()), None] {
        let r = b.propose_seen(verify.clone(), Some(seen.clone()), target);
        assert_eq!(r["status"], "already_open", "{r}");
        assert_eq!(r["id"], other);
    }
    b.clarify(&other);
    b.delivered(&other);
    let r = b.propose_seen(verify, Some(seen), Some(other.clone()));
    assert_eq!(r["status"], "renewed", "{r}");
    assert_eq!(r["id"], other);
    assert_eq!(b.reject(&id, 1, None)["resp"], "hand_receipt");
    assert_eq!(board_doc(&b), None);
}

#[test]
fn a_partial_write_takes_precedence_over_a_stale_base_even_without_an_id() {
    let mut b = bed();
    let other = b.propose(qa())["id"].as_str().unwrap().to_owned();
    let id = b.partial();
    let before = b.proposal_state(&id);
    let sibling = b.proposal_state(&other);
    let seen = b.d.setup_stamp();
    for target in [None, Some(other.clone())] {
        err(&b.propose_seen(doc_and_qa(), Some(seen.clone()), target), PARTIAL);
        assert_eq!(b.proposal_state(&other), sibling);
        assert_eq!(b.proposal_state(&id), before);
    }
}

#[test]
fn partial_refusal_is_board_text() {
    mesimon_core::mcp::lint_tool_text(PARTIAL).unwrap();
    assert_eq!(mesimon_core::text::scrub_text(PARTIAL), PARTIAL);
}

#[test]
fn a_partial_approve_refuses_withdrawal_and_questions_before_saving_anything() {
    let mut b = bed();
    let id = b.partial();
    let before = b.proposal_state(&id);
    for typed in [true, false] {
        let r = val(b.d.handle_agent(
            b.session,
            Command::AgentLowerHand {
                id: id.clone(),
                revision: typed.then_some(1),
                operation: typed.then(Uuid::new_v4),
                reason: typed.then(|| "Resolved".into()),
            },
        ));
        err(&r, PARTIAL);
        assert_eq!(b.proposal_state(&id), before);
    }
    err(&b.lower(&id, 1), PARTIAL);
    assert_eq!(b.proposal_state(&id), before);
    err(&b.question(&id), "already applied");
    assert_eq!(b.proposal_state(&id), before);
    assert!(!sheet_of(&mut b, &id).1.can_clarify);
    assert_eq!(b.reject(&id, 1, None)["resp"], "hand_receipt");
    assert_eq!(board_doc(&b), None);
}

#[test]
fn uncrowning_keeps_a_partial_write_for_phone_reject_even_with_a_new_crown() {
    for transfer in [false, true] {
        let mut b = bed();
        let other = b.propose(qa())["id"].as_str().unwrap().to_owned();
        let id = b.partial();
        let hand = b.hand(&id);
        let file = b.file(&id);
        if transfer {
            let next = Ulid::new();
            let mut t = worker_ticket(next, "TODO", "b");
            t.short_key = "T-2".into();
            store::save_ticket(&b.d.paths, &t).unwrap();
            b.d.board.tickets.push(t);
            let mut session = b.d.board.sessions[0].clone();
            session.id = Uuid::new_v4();
            session.ticket = next;
            b.session = session.id;
            b.d.board.sessions.push(session);
            assert_eq!(b.local(Command::CrownTicket { id: next })["resp"], "ok");
            let before = b.proposal_state(&id);
            err(&b.propose(qa()), PARTIAL);
            assert_eq!(b.proposal_state(&id), before);
            assert!(b.d.board.ticket(next).unwrap().open_hands.is_empty());
        } else {
            assert_eq!(b.local(Command::Uncrown)["resp"], "ok");
        }
        assert_eq!(b.file(&other).outcome.unwrap().kind, "withdrawn");
        assert_eq!(b.hand(&id), hand);
        assert_eq!(b.file(&id), file);
        let (rev, sheet, _) = sheet_of(&mut b, &id);
        assert!(sheet.can_decide && sheet.read_only_reason.is_none());
        assert_eq!(sheet.blocked.as_deref(), Some(UNCROWNED_PARTIAL));
        err(&b.apply(&id, None), UNCROWNED_PARTIAL);
        let r = val(b.d.reject_proposal_as(
            &paired_principal(),
            Some(paired_origin()),
            b.crown,
            &id,
            rev,
            Some(&sheet.digest),
            None,
            Uuid::new_v4(),
        ));
        assert_eq!(r["resp"], "hand_receipt", "{r}");
        assert_eq!(board_doc(&b), None);
    }
}

#[test]
fn an_unreadable_proposal_is_not_assumed_safe_to_withdraw_or_replace() {
    let mut b = bed();
    let id = b.propose(qa())["id"].as_str().unwrap().to_owned();
    let other = b.propose(doc_and_qa())["id"].as_str().unwrap().to_owned();
    let hand = b.hand(&id);
    std::fs::write(files::path(&b.d.paths, &id).unwrap(), "{").unwrap();
    let changed = json!([{ "column": "VERIFY", "add": {} }]);
    err(&b.propose(changed.clone()), "could not be read");
    let seen = b.d.setup_stamp();
    err(&b.propose_seen(changed, Some(seen), Some(other)), "could not be read");
    assert_eq!(b.local(Command::Uncrown)["resp"], "ok");
    assert_eq!(b.hand(&id), hand);
}

/// Simulate a writer predating the question guard. Leave the real question
/// history in place and restore the original partial approval before reload.
fn old_question(b: &mut Bed, id: &str) {
    let file = b.file(id);
    let mut unlocked = file.clone();
    unlocked.proposal.landed.clear();
    files::write(&b.d.paths, &unlocked).unwrap();
    b.clarify(id);
    files::write(&b.d.paths, &file).unwrap();
}

#[test]
fn restart_returns_each_partial_question_to_review_without_rewriting_its_history() {
    for status in
        ["waiting", "queued", "sending", "delivery_unknown", "asker_unavailable", "unsafe_input"]
    {
        let mut b = bed();
        let id = b.partial();
        old_question(&mut b, &id);
        b.set_status(&id, status);
        let mut expected = b.hand(&id);
        expected.details.status = "open".into();
        b.reload_hands();
        assert_eq!(b.hand(&id), expected, "{status}");
        let disk = store::load(&b.d.paths).unwrap().board;
        assert_eq!(disk.ticket(b.crown).unwrap().open_hands, [expected]);
        let (rev, sheet, _) = sheet_of(&mut b, &id);
        assert!(sheet.can_decide);
        if status == "waiting" {
            assert_eq!(b.apply(&id, None)["resp"], "hand_receipt");
            b.answer_delivered(&id);
            assert_eq!(b.undo(&id)["resp"], "hand_receipt");
        } else {
            assert_eq!(b.reject(&id, rev, None)["resp"], "hand_receipt");
        }
        assert_eq!(board_doc(&b), None);
    }
}

#[test]
fn matching_a_saved_ahead_body_keeps_the_pre_images_with_or_without_id() {
    for by_id in [true, false] {
        let mut b = bed();
        let id = b.partial();
        let saved = b.file(&id);
        // Restore the target to its original state, as if the ahead save
        // survived but its write never ran. The built body now matches.
        std::fs::remove_file(b.d.paths.board_crown_file()).unwrap();
        b.d.refresh_setup();
        let seen = b.d.setup_stamp();
        let r = b.propose_seen(doc_and_qa(), Some(seen.clone()), by_id.then(|| id.clone()));
        assert_eq!(r["status"], "already_open", "{r}");
        assert_eq!(b.file(&id), saved);
        old_question(&mut b, &id);
        b.delivered(&id);
        let r = b.propose_seen(doc_and_qa(), Some(seen), by_id.then(|| id.clone()));
        assert_eq!(r["status"], "renewed", "{r}");
        assert_eq!(b.file(&id).pre, saved.pre);
        assert_eq!(b.file(&id).proposal, saved.proposal);
        assert_eq!(b.file(&id).revision, b.hand(&id).revision);
    }
}

/// T-2036: a helper added, changed and removed by Apply is what the board
/// runs on, what `columns.toml` says and what the next daemon reads, and Undo
/// is the same the other way.
#[test]
fn helpers_applied_and_undone_are_what_the_disk_and_the_board_have() {
    use mesimon_core::command::HelperAct;
    use mesimon_core::helper::HelperDef;
    let mut b = bed();
    // A load writes the first tags into a file that never had them.
    b.d.board.tags_seeded = true;
    let def =
        |id: &str, text: &str| HelperDef { id: id.into(), name: id.into(), text: text.into() };
    b.d.board.helpers =
        vec![def("docs", "Write."), def("lint", "Lint."), def("review", "Read the diff.")];
    b.d.persist_columns();
    let (file, setup, before) = (columns_file(&b), b.d.setup_stamp(), b.d.board.helpers.clone());
    // The file is what the next daemon starts from.
    let as_loaded = |b: &mut Bed| {
        let live = (b.d.board.helpers.clone(), b.d.setup_stamp());
        b.d.persist_columns();
        let loaded = store::load(&b.d.paths).unwrap().board.helpers;
        assert_eq!(loaded, live.0, "the disk and the board");
        let running = std::mem::replace(&mut b.d.board.helpers, loaded);
        assert_eq!(b.d.setup_stamp(), live.1);
        b.d.board.helpers = running;
        live
    };
    let start = |b: &mut Bed, name: &str| {
        let act = HelperAct::Start { text: String::new(), expect_secs: None };
        let key = b.d.board.ticket(b.crown).unwrap().short_key.clone();
        let start = Command::AgentHelper { key, helper: name.into(), tier: None, seen: None, act };
        val(b.d.handle_agent(b.session, start))
    };

    // A prompt that quotes a merge is applied, read by the next daemon, and
    // no bar to the next proposal.
    let quoted = "Look for\n<<<<<<< HEAD\nours\n=======\n>>>>>>> main\nin the diff.";
    let id = b.applied(json!([{ "helper": { "name": "merger", "text": quoted } }]));
    assert_eq!(as_loaded(&mut b).0.last().unwrap().text, quoted);
    assert_eq!(b.undo(&id)["resp"], "hand_receipt");
    assert_eq!(as_loaded(&mut b).0, before);

    let id = b.applied(json!([
        { "helper": "docs", "remove": true },
        { "helper": { "name": "tester", "text": "Run it." } },
        { "helper": "lint", "remove": true },
        { "helper": "review", "set": { "text": "Read it twice." } },
    ]));
    let (now, applied) = as_loaded(&mut b);
    let words: Vec<_> = now.iter().map(|h| (h.name.as_str(), h.text.as_str())).collect();
    assert_eq!(words, [("review", "Read it twice."), ("tester", "Run it.")]);
    assert_ne!(applied, setup);
    let saved = columns_file(&b);
    assert!(saved.contains("Read it twice.") && saved.contains("Run it."), "{saved}");
    assert!(!saved.contains("Write.") && !saved.contains("Lint."), "{saved}");
    err(&start(&mut b, "docs"), "no helper named docs");

    let r = b.undo(&id);
    assert_eq!(r["resp"], "hand_receipt", "{r}");
    let (back, undone) = as_loaded(&mut b);
    assert_eq!((back, undone), (before, setup));
    assert_eq!(columns_file(&b), file, "columns.toml as before the Apply");
    err(&start(&mut b, "tester"), "no helper named tester");
}
