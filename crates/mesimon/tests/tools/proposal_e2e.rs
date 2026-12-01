//! T-1573 S2 (R8): a crown's proposed setup change through the real MCP
//! executable, the local socket and a restart. A worker is refused; the
//! crown's proposal writes nothing but itself; the person's Apply on the
//! socket writes the kept changes, and its operation replays.
use crate::common::*;
use mesimon_core::command::{Command, Response};
use serde_json::{json, Value};

fn shim(h: &Harness, sid: uuid::Uuid) -> Shim {
    let mut s = Shim::start(&h.paths.orch_sock(), sid);
    s.rpc("initialize", json!({"protocolVersion":"2025-11-25"}));
    s.notify("notifications/initialized");
    s
}

fn read(c: &mut TestClient, ticket: ulid::Ulid, hand: &str) -> mesimon_core::proposal::Proposal {
    match c.request(Command::ReadProposal { ticket, hand: hand.into() }) {
        Response::Proposal { proposal, .. } => proposal,
        other => panic!("read: {other:?}"),
    }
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

    // A restart reloads the hand and its body; the person's skip holds.
    drop(c);
    h.restart();
    let mut c = h.client("proposal_2");
    let p = read(&mut c, crown, &id);
    let skip = p.key(1);
    assert!(matches!(
        c.request(Command::SetProposalSkips {
            ticket: crown,
            hand: id.clone(),
            revision: 1,
            skipped: vec![skip.clone()],
        }),
        Response::Ok
    ));
    let p = read(&mut c, crown, &id);
    assert!(p.is_skipped(1));
    let keep: Vec<String> = p.keys().into_iter().filter(|k| *k != skip).collect();
    let op = uuid::Uuid::new_v4();
    let apply = Command::ApplyProposal {
        ticket: crown,
        hand: id.clone(),
        revision: 1,
        digest: p.digest(),
        keep,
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
    assert_eq!(
        mesimon_core::proposal::setting(&qa, "train"),
        mesimon_core::proposal::setting(&Default::default(), "train"),
        "the skipped setting is not written"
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
    assert!(last["text"].as_str().unwrap().starts_with("Applied 2 of 3."), "{last}");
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
    let hand = c.board().ticket(crown).unwrap().open_hands.iter().find(|x| x.id == id).cloned();
    let last = hand.and_then(|h| h.responses.last().cloned()).expect("a response");
    assert_eq!(last.kind, "undone");
    assert!(last.text.contains("Undone 2 of 2."), "{}", last.text);
    if !heard {
        assert!(last.text.starts_with("Applied 2 of 3."), "{}", last.text);
    }
}
