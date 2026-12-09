//! T-1573 S2 (R8): a crown's proposed setup change through the real MCP
//! executable, the local socket and a restart. A worker is refused; the
//! crown's proposal writes nothing but itself; the person's Apply on the
//! socket writes the kept changes, and its operation replays.
use crate::common::*;
use mesimon_core::command::{Command, Response};
use serde_json::{json, Value};

fn shim(h: &Harness, sid: uuid::Uuid) -> Shim {
    Shim::ready(&h.paths.orch_sock(), sid)
}

fn read(c: &mut TestClient, ticket: ulid::Ulid, hand: &str) -> mesimon_core::proposal::Proposal {
    match c.request(Command::ReadProposal { ticket, hand: hand.into() }) {
        Response::Proposal { proposal, .. } => proposal,
        other => panic!("read: {other:?}"),
    }
}

/// What the board shows of `p` at `revision`, read as the board client
/// reads it (a snapshot, each `CROWN.md` by `ReadCrownDoc`): the stamp an
/// Approve names (T-1836).
fn shown(c: &mut TestClient, p: &mesimon_core::proposal::Proposal, revision: u64) -> String {
    use mesimon_core::command::CrownScope;
    use mesimon_core::proposal::{self, Doc, World};
    let (board, machine) = match c.request(Command::Snapshot) {
        Response::Board { board, machine_tiers, .. } => (board, machine_tiers),
        other => panic!("snapshot: {other:?}"),
    };
    let mut docs = Vec::new();
    for scope in [CrownScope::Global, CrownScope::Board] {
        docs.push(match c.request(Command::ReadCrownDoc { scope }) {
            Response::CrownDoc { meta, text, disk } => (
                Some(meta.rev),
                disk.unwrap_or_else(|| mesimon_core::crowndoc::with_final_newline(&text)),
            ),
            _ => (None, String::new()),
        });
    }
    fn doc(d: &(Option<u64>, String)) -> Doc<'_> {
        Doc { rev: d.0, bytes: d.1.len() as u64, text: &d.1 }
    }
    let w = World { board: &board, machine: &machine, global: doc(&docs[0]), doc: doc(&docs[1]) };
    let plan = proposal::plan(p, &proposal::kept(p), &w);
    proposal::shown_stamp(revision, p, &plan, &w, false)
}

#[test]
fn the_crown_proposes_and_only_the_persons_apply_writes() {
    let Some(h) = Harness::boot_with_env(
        "proposal",
        Some(SILENT_STUB),
        &[("MESIMON_NOTIFY", "off"), ("MESIMON_SOUND", "off"), ("MESIMON_NO_TAG_SEED", "1")],
    ) else {
        return;
    };
    let mut c = h.client("proposal");
    c.open_to_new("TODO");
    let crown = c.create_ticket("coordinate");
    let worker = c.create_ticket("work");
    let sc = c.spawn_claude(crown);
    let sw = c.spawn_claude(worker);
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let columns = h.repo.join(".mesimon/board/columns.toml");
    let doc = h.repo.join(".mesimon/CROWN.md");
    let before = std::fs::read_to_string(&columns).unwrap();
    let changes = json!([
        { "column": "QA", "add": { "after": "REVIEW" }, "set": { "train": "merge" } },
        { "crown_doc": "board", "text": "Merge after QA.", "base": "absent" },
    ]);

    // A worker reads no setup stamp and is refused in the crown's words.
    let mut w = shim(&h, sw);
    let board = w.call_ok("list_board", json!({}));
    assert!(board.get("setup").is_none(), "{board}");
    let refused = w.call_err(
        "propose_change",
        json!({ "reason": "A QA lane", "changes": changes, "seen": "0" }),
    );
    assert!(refused.contains("only the crown"), "{refused}");
    drop(w);

    // The crown reads its stamp and the shapes, then proposes.
    let mut s = shim(&h, sc);
    let board = s.call_ok("list_board", json!({}));
    let seen = board["setup"].as_str().expect("the crown's setup stamp").to_string();
    let full = s.call_ok("get_ticket", json!({ "full": true }));
    assert!(full["crown"].as_str().unwrap().contains("propose_change's changes"), "{full}");
    assert_eq!(full["crown_docs"][1]["rev"], "absent", "{full}");
    let stale = s.call_err(
        "propose_change",
        json!({ "reason": "A QA lane", "changes": changes, "seen": "0000000000000000" }),
    );
    assert!(stale.contains("setup changed since it was read"), "{stale}");
    let r = s.call_ok(
        "propose_change",
        json!({ "reason": "A QA lane", "why": "Merged work waits.", "changes": changes, "seen": seen }),
    );
    assert_eq!(r["status"], "opened", "{r}");
    let id = r["id"].as_str().unwrap().to_string();
    assert_eq!(r["changes"].as_array().unwrap().len(), 3, "{r}");
    drop(s);
    assert_eq!(std::fs::read_to_string(&columns).unwrap(), before, "a proposal writes no setting");
    assert!(!doc.exists(), "nor any crown instructions");
    assert!(h.repo.join(format!(".mesimon/board/proposals/{id}.json")).exists());

    // A restart reloads the hand and its body. A proposal is decided whole
    // (T-1836): a skip, or an Apply that leaves a change out, is refused.
    drop(c);
    h.restart();
    let mut c = h.client("proposal_2");
    let p = read(&mut c, crown, &id);
    let whole = "approved or rejected whole";
    match c.request(Command::SetProposalSkips {
        ticket: crown,
        hand: id.clone(),
        revision: 1,
        skipped: vec![p.key(1)],
    }) {
        Response::Err { message } => assert!(message.contains(whole), "{message}"),
        other => panic!("skip: {other:?}"),
    }
    let stamp = shown(&mut c, &p, 1);
    let part = Command::ApplyProposal {
        ticket: crown,
        hand: id.clone(),
        revision: 1,
        digest: p.digest(),
        review_stamp: Some(stamp.clone()),
        keep: vec![p.key(0), p.key(2)],
        note: None,
        operation: uuid::Uuid::new_v4(),
    };
    match c.request(part) {
        Response::Err { message } => assert!(message.contains(whole), "{message}"),
        other => panic!("part: {other:?}"),
    }
    assert_eq!(std::fs::read_to_string(&columns).unwrap(), before, "a refusal writes nothing");
    // An Approve that names no screen is a client from before T-1836.
    match c.request(Command::ApplyProposal {
        ticket: crown,
        hand: id.clone(),
        revision: 1,
        digest: p.digest(),
        review_stamp: None,
        keep: p.keys(),
        note: None,
        operation: uuid::Uuid::new_v4(),
    }) {
        Response::Err { message } => assert!(message.contains("open it again"), "{message}"),
        other => panic!("stampless: {other:?}"),
    }
    let op = uuid::Uuid::new_v4();
    let apply = Command::ApplyProposal {
        ticket: crown,
        hand: id.clone(),
        revision: 1,
        digest: p.digest(),
        review_stamp: Some(stamp.clone()),
        keep: p.keys(),
        note: None,
        operation: op,
    };
    let receipt = match c.request(apply.clone()) {
        Response::HandReceipt { receipt } => receipt,
        other => panic!("apply: {other:?}"),
    };
    let after = std::fs::read_to_string(&columns).unwrap();
    assert!(after.contains("name = \"QA\""), "{after}");
    let qa = c.board().column("QA").unwrap().settings.clone();
    assert_ne!(
        mesimon_core::proposal::setting(&qa, "train"),
        mesimon_core::proposal::setting(&Default::default(), "train"),
        "every change is written"
    );
    assert_eq!(std::fs::read_to_string(&doc).unwrap(), "Merge after QA.\n");
    match c.request(apply) {
        Response::HandReceipt { receipt: again } => assert_eq!(again, receipt, "replayed"),
        other => panic!("replay: {other:?}"),
    }
    let mut other = |op| {
        c.request(Command::ApplyProposal {
            ticket: crown,
            hand: id.clone(),
            revision: receipt.revision,
            digest: p.digest(),
            review_stamp: Some(stamp.clone()),
            keep: p.keys(),
            note: None,
            operation: op,
        })
    };
    match other(uuid::Uuid::new_v4()) {
        Response::Err { message } => assert!(message.contains("already answered"), "{message}"),
        other => panic!("second apply: {other:?}"),
    }
    let hand: Value = serde_json::to_value(
        c.board().ticket(crown).unwrap().open_hands.iter().find(|x| x.id == id).unwrap(),
    )
    .unwrap();
    let last = hand["responses"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["kind"], "applied", "{hand}");
    assert_eq!(last["text"], "Approved: A QA lane. Applied all 3 changes.", "{last}");
    let feed =
        std::fs::read_to_string(h.paths.state_dir.join("activity.jsonl")).unwrap_or_default();
    assert!(feed.contains("\"cmd\":\"propose_change\""), "the crown's feed line");

    // T-1573 S5: the person's undo puts both files back. The silent crown
    // has not taken the Apply's answer yet (queued), so the undo's answer
    // carries the Apply's words first: delivery sends the last response.
    let status = |c: &mut TestClient| {
        c.board()
            .ticket(crown)
            .and_then(|t| t.open_hands.iter().find(|x| x.id == id).map(|x| x.status.clone()))
            .unwrap_or_default()
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while status(&mut c) == "sending" {
        assert!(std::time::Instant::now() < deadline, "a dispatch that never ended");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let heard = status(&mut c) == "delivered";
    let undo =
        Command::UndoProposal { ticket: crown, hand: id.clone(), operation: uuid::Uuid::new_v4() };
    match c.request(undo) {
        Response::HandReceipt { .. } => {}
        other => panic!("undo: {other:?}"),
    }
    assert_eq!(std::fs::read_to_string(&columns).unwrap(), before, "columns.toml as before");
    assert!(!doc.exists(), "the CROWN.md Apply made is gone");
    let board = c.board();
    let ticket = board.ticket(crown).unwrap();
    let hand = ticket
        .open_hands
        .iter()
        .chain(ticket.closed_hands.iter().map(|c| &c.hand))
        .find(|h| h.id == id)
        .unwrap();
    let last = hand.responses.last().expect("a response");
    assert_eq!(last.kind, "undone");
    assert!(last.text.contains("Undone 2 of 2."), "{}", last.text);
    if !heard {
        assert!(last.text.starts_with("Approved: A QA lane."), "{}", last.text);
    }
}

#[test]
fn a_tag_only_apply_survives_restart_and_opens_the_existing_tag_tool() {
    let Some(h) = Harness::boot_with_env(
        "proposal_tag",
        Some(SILENT_STUB),
        &[("MESIMON_NO_TAG_SEED", "1"), ("MESIMON_NOTIFY", "off")],
    ) else {
        return;
    };
    let mut c = h.client("proposal_tag");
    c.open_to_new("TODO");
    let crown = c.create_ticket("coordinate");
    let sid = c.spawn_claude(crown);
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let mut s = shim(&h, sid);
    let tag = json!({"name":"QA","group":2});
    let registry =
        |s: &mut Shim| s.call_ok("get_ticket", json!({"full":true}))["allowed_tags"].clone();
    let setup = s.call_ok("list_board", json!({}))["setup"].clone();
    let proposal = json!({"reason":"Add a QA tag","seen":setup,"changes":[{"tag":tag}]});
    let id = s.call_ok("propose_change", proposal.clone())["id"].as_str().unwrap().to_owned();
    assert!(!registry(&mut s).as_array().unwrap().contains(&tag));
    assert!(s.call_err("tag_ticket", tag.clone()).contains("board has no tags yet"));
    assert!(matches!(
        c.request(Command::RejectProposal {
            ticket: crown,
            hand: id,
            revision: 1,
            note: None,
            operation: uuid::Uuid::new_v4()
        }),
        Response::HandReceipt { .. }
    ));
    assert!(c.board().tags.is_empty());
    let id = s.call_ok("propose_change", proposal)["id"].as_str().unwrap().to_owned();
    let p = read(&mut c, crown, &id);
    let apply = Command::ApplyProposal {
        ticket: crown,
        hand: id.clone(),
        revision: 1,
        digest: p.digest(),
        review_stamp: Some(shown(&mut c, &p, 1)),
        keep: p.keys(),
        note: None,
        operation: uuid::Uuid::new_v4(),
    };
    assert!(matches!(c.request(apply.clone()), Response::HandReceipt { .. }));
    assert!(matches!(c.request(apply), Response::HandReceipt { .. }));
    assert_eq!(c.board().tags.len(), 1);
    drop(s);
    drop(c);
    h.restart();
    let mut c = h.client("after_tag");
    assert_eq!(c.board().tag_def(2, "QA").unwrap().proposal, Some(id.parse().unwrap()));
    let mut s = shim(&h, sid);
    assert!(registry(&mut s).as_array().unwrap().contains(&tag));
    s.call_ok("tag_ticket", tag);
    let key = c.board().ticket(crown).unwrap().short_key.clone();
    drop(s);
    drop(c);
    // An older daemon left both delivered receipts open. Seed its saved
    // ticket while it is stopped, then use only the socket across restarts.
    h.restart_after(|| {
        let mut ticket = mesimon_daemon::store::load_ticket_by_key(&h.paths, &key).unwrap();
        for hand in &mut ticket.open_hands {
            hand.details.status = "delivered".into();
        }
        mesimon_daemon::store::save_ticket(&h.paths, &ticket).unwrap();
    });
    let mut c = h.client("dismiss_tag");
    let board = c.board();
    let ticket = board.ticket(crown).unwrap();
    assert!(ticket.closed_hands.iter().any(|c| c
        .hand
        .responses
        .last()
        .is_some_and(|r| r.kind == "rejected")));
    let applied = ticket.open_hands.iter().find(|h| h.id == id).unwrap();
    assert!(matches!(
        c.request(Command::DismissProposal {
            ticket: crown,
            hand: id.clone(),
            revision: applied.revision
        }),
        Response::Ok
    ));
    drop(c);
    h.restart();
    let board = h.client("dismissed_tag").board();
    let ticket = board.ticket(crown).unwrap();
    let closed = ticket.closed_hands.iter().find(|c| c.hand.id == id).unwrap();
    assert_eq!(closed.closed_by, mesimon_core::person_hand::DISMISSED);
    assert_eq!(&closed.hand, applied);
    assert!(ticket.wears(2, "QA"));
}

#[test]
fn undo_restores_the_original_playbook_bytes_and_file_presence() {
    use mesimon_core::board::NOTE_MAX_BYTES;
    use mesimon_core::command::CrownScope;
    let Some(h) = Harness::boot_with_env(
        "proposal-doc-bytes",
        Some(SILENT_STUB),
        &[("MESIMON_NOTIFY", "off")],
    ) else {
        return;
    };
    let mut c = h.client("proposal-doc-bytes");
    c.open_to_new("TODO");
    let crown = c.create_ticket("coordinate");
    let sid = c.spawn_claude(crown);
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let mut s = shim(&h, sid);
    let seen = s.call_ok("list_board", json!({}))["setup"].clone();
    let path = h.paths.board_crown_file();
    let scope = CrownScope::Board;
    let cases = [
        ("small blank line", "rule\n".repeat(1900) + "\n", true, "short\n"),
        ("long blank line", "rule\n".repeat(3600) + "\n", true, ""),
        ("no final newline", "rule ".repeat(3600) + "end", false, "short\n"),
        ("blank file", "   \n".into(), false, ""),
        ("empty file", String::new(), false, "short\n"),
        ("exact ceiling", "x".repeat(NOTE_MAX_BYTES), true, "short\n"),
    ];
    for (label, original, editor_save, proposed) in cases {
        if editor_save {
            let saved = c.request(Command::WriteCrownDoc {
                scope,
                text: original.clone(),
                expected_rev: None,
                ticket: Some(crown),
            });
            assert!(matches!(saved, Response::CrownDocWritten { .. }), "{label}: {saved:?}");
        } else {
            std::fs::write(&path, &original).unwrap();
        }
        assert_eq!(std::fs::read(&path).unwrap(), original.as_bytes(), "{label} save");
        let Response::CrownDoc { meta, text, .. } = c.request(Command::ReadCrownDoc { scope })
        else {
            panic!("{label} read")
        };
        assert!(!meta.read_clipped);
        if original.len() == NOTE_MAX_BYTES {
            assert_eq!(text, original);
            let saved = c.request(Command::WriteCrownDoc {
                scope,
                text,
                expected_rev: Some(meta.rev),
                ticket: Some(crown),
            });
            assert!(matches!(saved, Response::CrownDocWritten { .. }), "reopened save: {saved:?}");
        }
        let base = mesimon_core::proposal::rev_stamp(meta.rev);
        let hand = s.call_ok(
            "propose_change",
            json!({"reason":label, "seen":seen,
            "changes":[{"crown_doc":"board","base":base,"text":proposed}]}),
        );
        let id = hand["id"].as_str().unwrap().to_owned();
        let p = read(&mut c, crown, &id);
        let stamp = shown(&mut c, &p, 1);
        let applied = c.request(Command::ApplyProposal {
            ticket: crown,
            hand: id.clone(),
            revision: 1,
            digest: p.digest(),
            review_stamp: Some(stamp),
            keep: p.keys(),
            note: None,
            operation: uuid::Uuid::new_v4(),
        });
        assert!(matches!(applied, Response::HandReceipt { .. }), "{label}: {applied:?}");
        if proposed.is_empty() {
            assert!(!path.exists(), "{label} removed");
        } else {
            assert_eq!(std::fs::read(&path).unwrap(), proposed.as_bytes());
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while c
            .board()
            .ticket(crown)
            .unwrap()
            .open_hands
            .iter()
            .any(|h| h.id == id && h.status == "sending")
        {
            assert!(std::time::Instant::now() < deadline, "dispatch timed out");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let undone = c.request(Command::UndoProposal {
            ticket: crown,
            hand: id,
            operation: uuid::Uuid::new_v4(),
        });
        assert!(matches!(undone, Response::HandReceipt { .. }), "{label}: {undone:?}");
        assert_eq!(std::fs::read(&path).unwrap(), original.as_bytes(), "{label} undo");
    }
    std::fs::write(&path, "x".repeat(40 * 1024)).unwrap();
    let Response::CrownDoc { meta, text, .. } = c.request(Command::ReadCrownDoc { scope }) else {
        panic!("bounded preview")
    };
    assert!(meta.read_clipped);
    assert_eq!(text.len(), NOTE_MAX_BYTES);
}
