use super::*;

#[test]
fn a_refused_paired_lower_leaves_the_snapshot_feed_and_board_version_alone() {
    let (_dir, mut d, _rx, t, s) = bed(true);
    seed(&mut d, t, json!([{"id":"h1","by":format!("agent:{s}"),"at_ms":1000,"reason":"When?"}]));
    let mut phone = Phone::connect(&mut d);
    let before = phone.send(&mut d, json!({"op":"snapshot"}));
    let path = store::ticket_path(&d.paths, "T-1");
    let bytes = std::fs::read(&path).unwrap();
    let version = d.board_version;
    let hands = d.board.ticket(t).unwrap().person_hands();
    let count = d.board.needs_you_count(now_ms());
    let mut differ = mesimon_core::notify::Differ::default();
    differ.scan(&d.board, true, Default::default());
    d.feed.flush().unwrap();
    let activity = std::fs::read(d.paths.activity_log()).unwrap();
    std::fs::create_dir(path.with_extension("tmp")).unwrap();

    let reply = phone.send(&mut d, select(t, "h1"));
    assert_eq!(reply["result"], "rejected");
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    assert_eq!(d.board.ticket(t).unwrap().person_hands(), hands);
    assert_eq!(d.board_version, version);
    assert_eq!(d.board.needs_you_count(now_ms()), count);
    assert!(differ.scan(&d.board, true, Default::default()).is_empty());
    let after = phone.send(&mut d, json!({"op":"snapshot"}));
    assert_eq!(after["tickets"][0]["agent"]["hands"], before["tickets"][0]["agent"]["hands"]);
    d.feed.flush().unwrap();
    assert_eq!(std::fs::read(d.paths.activity_log()).unwrap(), activity);
}

#[test]
fn a_migrated_hand_precedes_a_native_hand_opened_in_the_same_millisecond() {
    let (_dir, mut d, _rx, t, s) = bed(true);
    let ticket = d.board.ticket_mut(t).unwrap();
    ticket.raised = Some(mesimon_core::board::Raised {
        for_crown: false,
        by: format!("agent:{s}"),
        at: "@1".into(),
        reason: "First?".into(),
    });
    assert!(ticket.adopt_legacy_hand());
    let newer = d.raise_person_hand(&Principal::Agent { session: s }, s, t, "Second?", 1000);
    let Response::AgentHandReceipt { id, .. } = newer else { panic!("{newer:?}") };
    let mut phone = Phone::connect(&mut d);
    assert_eq!(phone.send(&mut d, select(t, "legacy"))["result"], "edited");
    let snap = phone.send(&mut d, json!({"op":"snapshot"}));
    let ids: Vec<_> = snap["tickets"][0]["agent"]["hands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["legacy", &id]);
}

#[test]
fn paired_phone_decides_undos_and_dismisses_proposals_with_negative_controls_and_legacy_projection()
{
    let (dir, mut d, rx, t, s) = bed(true);
    let send = |phone: &mut Phone, d: &mut Daemon, req: Value| -> Value {
        let id = phone.submit(d, req.clone());
        while !d.session_saves.idle() {
            if let Ok(Msg::SessionsSaved(result)) = rx.recv_timeout(Duration::from_secs(5)) {
                d.sessions_saved(result);
            }
        }
        phone.receive(id, &req)
    };
    d.machine_tiers = crate::server::tiers::MachineTierCache::new(Some(dir.path().join("tiers.toml")));
    d.board.crown = Some(t);
    store::save_columns(&d.paths, &d.board).unwrap();

    let mut phone = Phone::connect(&mut d);
    assert!(
        phone.features.as_array().unwrap().iter().any(|f| f == "proposal_decisions_v1"),
        "Ready must advertise proposal_decisions_v1: {}",
        phone.features
    );

    // Crown proposes a 4-change setup proposal including Board CROWN.md.
    let starter_doc = "# Starter\n";
    std::fs::write(d.paths.board_crown_file(), starter_doc).unwrap();
    d.crown_docs.refresh_all(&d.paths);
    let starter_rev = crate::server::proposals::stamp_for_test(starter_doc.as_bytes());
    let seen = d.setup_stamp();
    let proposed = d.handle_agent(
        s,
        mesimon_core::command::Command::AgentProposeChange {
            reason: "Set up a QA lane before DONE".into(),
            why: "Finished work reaches DONE unverified.".into(),
            changes: vec![
                json!({ "tag": { "name": "QA", "group": 2 } }),
                json!({ "column": "QA", "add": { "after": "REVIEW" }, "set": { "train": "merge" } }),
                json!({ "crown_doc": "board", "text": "# Board QA\n- verify first\n", "base": starter_rev }),
            ],
            seen: Some(seen),
            id: None,
        },
    );
    let Response::AgentProposed { id: hand_id, revision, .. } = proposed else {
        panic!("{proposed:?}")
    };

    // Pre-v1 snapshot while open records the setup visit.
    let pre_open = phone.send(&mut d, json!({"op": "snapshot"}));
    let pre_hands = pre_open["tickets"][0]["agent"]["hands"].as_array().unwrap();
    assert_eq!(pre_hands.len(), 1);
    assert_eq!(pre_hands[0]["setup"], true);

    // Negative control 1: nonlocal socket envelope with Principal::Paired is refused at server.rs!
    let (stream, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
    let stream = std::sync::Arc::new(std::sync::Mutex::new(stream));
    let socket_refused = d.handle(
        crate::server::Envelope {
            principal: Principal::Paired { device: "d".into(), grant: "g".into() },
            command: mesimon_core::command::Command::ApplyProposal {
                ticket: t,
                hand: hand_id.clone(),
                revision,
                digest: "x".into(),
                keep: vec!["tag:2:QA".into()],
                note: None,
                operation: uuid::Uuid::new_v4(),
            },
        },
        &stream,
    );
    assert!(matches!(socket_refused, Response::Err { .. }), "{socket_refused:?}");

    // Negative control 2: crown Agent cannot call ApplySetup.
    let agent_refused = d.handle(
        crate::server::Envelope {
            principal: Principal::Agent { session: s },
            command: mesimon_core::command::Command::ApplyProposal {
                ticket: t,
                hand: hand_id.clone(),
                revision,
                digest: "x".into(),
                keep: vec!["tag:2:QA".into()],
                note: None,
                operation: uuid::Uuid::new_v4(),
            },
        },
        &stream,
    );
    assert!(matches!(agent_refused, Response::Err { .. }), "{agent_refused:?}");

    // Positive read + skip toggle on group 0 (tag QA).
    let read_reply = phone.send(&mut d, json!({"op": "proposal", "ticket": t, "hand": hand_id}));
    assert_eq!(read_reply["result"], "proposal", "{read_reply}");
    let digest = read_reply["sheet"]["digest"].as_str().unwrap().to_string();

    let toggled = phone.send(
        &mut d,
        json!({
            "op": "proposal_skips",
            "ticket": t,
            "hand": hand_id,
            "revision": revision,
            "digest": digest,
            "expected_skipped": [],
            "target": { "kind": "group", "group": 0 },
            "skip": true,
        }),
    );
    assert_eq!(toggled["result"], "proposal", "{toggled}");
    assert_eq!(toggled["sheet"]["counts"]["applied"], 3);
    assert_eq!(toggled["sheet"]["counts"]["skipped"], 1);
    let review_stamp = toggled["sheet"]["review_stamp"].as_str().unwrap().to_string();
    let keep: Vec<String> = toggled["sheet"]["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["rows"].as_array().unwrap())
        .filter(|r| r["tick"] == "kept")
        .map(|r| r["key"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(keep.len(), 3);

    // Notes endpoint marks `crown:board` proposed and `crown:global` not proposed.
    let notes = phone.send(&mut d, json!({"op": "notes", "ticket": t}));
    let board_note = notes["crown_docs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "crown:board")
        .unwrap();
    assert_eq!(board_note["proposed"], true, "{notes}");

    // Negative control 3: viewer role on a shared board refuses Apply, Skips and Clarify.
    let viewer = crate::team::state::TeamState::new(
        mesimon_team::crypto::BoardId::random(),
        mesimon_team::wire::Role::Viewer,
        true,
        "Amit".into(),
    );
    *d.team_state_for_test() = Some(viewer);
    let viewer_refused = phone.send(
        &mut d,
        json!({
            "op": "apply_proposal",
            "ticket": t,
            "hand": hand_id,
            "revision": revision,
            "digest": digest,
            "review_stamp": review_stamp,
            "keep": keep,
            "operation": uuid::Uuid::new_v4(),
        }),
    );
    assert_eq!(viewer_refused["result"], "rejected", "{viewer_refused}");
    *d.team_state_for_test() = None;

    // Negative control 4: uncrowned ticket refuses Apply with zero setup writes.
    d.board.crown = None;
    let uncrowned = phone.send(
        &mut d,
        json!({
            "op": "apply_proposal",
            "ticket": t,
            "hand": hand_id,
            "revision": revision,
            "digest": digest,
            "review_stamp": review_stamp,
            "keep": keep,
            "operation": uuid::Uuid::new_v4(),
        }),
    );
    assert_eq!(uncrowned["result"], "rejected", "{uncrowned}");
    assert!(d.board.column("QA").is_none());
    d.board.crown = Some(t);

    // Positive paired Apply over encrypted channel!
    let apply_op = uuid::Uuid::new_v4();
    let applied = send(
        &mut phone,
        &mut d,
        json!({
            "op": "apply_proposal",
            "ticket": t,
            "hand": hand_id,
            "revision": revision,
            "digest": digest,
            "review_stamp": review_stamp,
            "keep": keep,
            "note": "Start with QA today",
            "operation": apply_op,
        }),
    );
    assert_eq!(applied["result"], "hand_decision", "{applied}");
    assert_eq!(applied["summary"]["can_undo_proposal"], true);
    assert!(d.board.column("QA").is_some());
    assert!(d.board.tag_def(2, "QA").is_none(), "skipped tag was not created");
    assert_eq!(
        std::fs::read_to_string(d.paths.board_crown_file()).unwrap(),
        "# Board QA\n- verify first\n"
    );

    // Check pre-v1, v1, and v2 projections at `queued` and `delivered`!
    let pre_queued = phone.send(&mut d, json!({"op": "snapshot"}));
    let pre_q_hand = &pre_queued["tickets"][0]["agent"]["hands"][0];
    assert_eq!(pre_q_hand["setup"], true);
    assert!(pre_q_hand["closed_by"].is_null());
    assert!(pre_q_hand["reason"].as_str().unwrap().contains("Applied 3 of 4."), "{pre_q_hand}");

    let v2_queued =
        phone.send(&mut d, json!({"op": "snapshot", "hand_decision_v1": true, "hand_answers_v2": true}));
    let v2_q_hand = &v2_queued["tickets"][0]["person_hands"][0];
    assert_eq!(v2_q_hand["waits"], false, "older v2 client must not draw undecided setup lines");
    assert!(v2_q_hand["option"].as_str().unwrap().contains("Applied 3 of 4."));
    assert_eq!(v2_q_hand["note"], "Start with QA today");
    assert!(v2_q_hand.get("can_undo_proposal").is_none(), "omitted without proposal_decisions_v1");

    // Transition to `delivered`, check pre-v1 + Dismiss -> pre-v1 sees `dismissed` (never `person`).
    let mut hands = d.board.ticket(t).unwrap().person_hands();
    hands.open_hands[0].details.status = "delivered".into();
    let delivered_rev = hands.open_hands[0].revision;
    d.save_person_hands(t, hands).unwrap();

    let pre_delivered = phone.send(&mut d, json!({"op": "snapshot"}));
    let pre_d_hand = &pre_delivered["tickets"][0]["agent"]["hands"][0];
    assert_eq!(pre_d_hand["setup"], true);
    assert!(pre_d_hand["reason"].as_str().unwrap().contains("(delivered)"), "{pre_d_hand}");

    let dismissed = phone.send(
        &mut d,
        json!({
            "op": "dismiss_proposal",
            "ticket": t,
            "hand": hand_id,
            "revision": delivered_rev,
        }),
    );
    assert_eq!(dismissed["result"], "hand_state", "{dismissed}");
    assert_eq!(dismissed["summary"]["closed_by"], "dismissed");
    assert!(dismissed["summary"]["option"].as_str().unwrap().contains("Applied 3 of 4."));

    let pre_dismissed = phone.send(&mut d, json!({"op": "snapshot"}));
    let pre_closed = &pre_dismissed["tickets"][0]["agent"]["hands"][0];
    assert_eq!(pre_closed["closed_by"], "dismissed", "must never map dismissed to 'person'");

    // Second proposal: test encrypted `undo_proposal` and revoked grant refusal (`Revoked`)!
    let seen2 = d.setup_stamp();
    let proposed2 = d.handle_agent(
        s,
        mesimon_core::command::Command::AgentProposeChange {
            reason: "Add REVIEW target".into(),
            why: "Route merged cards to QA.".into(),
            changes: vec![json!({ "column": "REVIEW", "set": { "on_merged": "QA" } })],
            seen: Some(seen2),
            id: None,
        },
    );
    let Response::AgentProposed { id: hand2, revision: rev2, .. } = proposed2 else {
        panic!("{proposed2:?}")
    };
    let sheet2 = phone.send(&mut d, json!({"op": "proposal", "ticket": t, "hand": hand2}));
    let digest2 = sheet2["sheet"]["digest"].as_str().unwrap().to_string();
    let stamp2 = sheet2["sheet"]["review_stamp"].as_str().unwrap().to_string();
    let key2 = sheet2["sheet"]["groups"][0]["rows"][0]["key"].as_str().unwrap().to_string();
    let applied2 = send(
        &mut phone,
        &mut d,
        json!({
            "op": "apply_proposal",
            "ticket": t,
            "hand": hand2,
            "revision": rev2,
            "digest": digest2,
            "review_stamp": stamp2,
            "keep": [key2],
            "operation": uuid::Uuid::new_v4(),
        }),
    );
    assert_eq!(applied2["result"], "hand_decision", "{applied2}");
    assert_eq!(
        d.board.column("REVIEW").unwrap().settings.on_merged.as_deref(),
        Some("QA")
    );

    let undone2 = send(
        &mut phone,
        &mut d,
        json!({
            "op": "undo_proposal",
            "ticket": t,
            "hand": hand2,
            "operation": uuid::Uuid::new_v4(),
        }),
    );
    assert_eq!(undone2["result"], "hand_decision", "{undone2}");
    assert_eq!(d.board.column("REVIEW").unwrap().settings.on_merged.as_deref(), Some("DONE"));

    // Revoking the grant closes the active peer channel and refuses subsequent packets.
    let grant_hex = d.control.stored.as_ref().unwrap().grants[0].id.to_hex();
    let _ = d.control_local(api::LocalAction::Revoke { grant: grant_hex });
    assert!(phone.replies.try_iter().any(|f| matches!(f, Wire::Close { .. })));
    let _ = phone.submit(&mut d, json!({"op": "undo_proposal", "ticket": t, "hand": hand2, "operation": uuid::Uuid::new_v4()}));
    assert!(
        !phone.replies.try_iter().any(|f| matches!(f, Wire::Packet { .. })),
        "revoked peer never receives an answered packet"
    );
}
