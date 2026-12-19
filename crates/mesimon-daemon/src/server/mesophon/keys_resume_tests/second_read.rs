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
    d.machine_tiers =
        crate::server::tiers::MachineTierCache::new(Some(dir.path().join("tiers.toml")));
    d.board.crown = Some(t);
    store::save_columns(&d.paths, &d.board).unwrap();

    let mut phone = Phone::connect(&mut d);
    assert!(
        phone.features.as_array().unwrap().iter().any(|f| f == "proposal_decisions_v1"),
        "Ready must advertise proposal_decisions_v1: {}",
        phone.features
    );

    // Crown proposes a 5-change setup proposal where REVIEW -> QA depends on new column QA.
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
                json!({ "column": "REVIEW", "set": { "on_merged": "QA" } }),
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

    // Read real sheet first so socket and agent negative controls carry a valid digest & keep set!
    let read_reply = phone.send(&mut d, json!({"op": "proposal", "ticket": t, "hand": hand_id}));
    assert_eq!(read_reply["result"], "proposal", "{read_reply}");
    let digest = read_reply["sheet"]["digest"].as_str().unwrap().to_string();
    let initial_keep: Vec<String> = read_reply["sheet"]["keep"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(initial_keep.len(), 5, "{read_reply}");

    // Negative control 1: nonlocal socket envelope with Principal::Paired and valid digest/keep
    // is refused specifically by the socket nonlocal-principal guard!
    let (stream, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
    let stream = std::sync::Arc::new(std::sync::Mutex::new(stream));
    let socket_refused = d.handle(
        crate::server::Envelope {
            principal: Principal::Paired { device: "d".into(), grant: "g".into() },
            command: mesimon_core::command::Command::ApplyProposal {
                ticket: t,
                hand: hand_id.clone(),
                revision,
                digest: digest.clone(),
                review_stamp: None,
                keep: initial_keep.clone(),
                note: None,
                operation: uuid::Uuid::new_v4(),
            },
        },
        &stream,
    );
    match socket_refused {
        Response::Err { message } => {
            assert!(
                message.contains("remote identities cannot be claimed by a local client"),
                "{message}"
            );
        }
        other => panic!("expected nonlocal refusal, got {other:?}"),
    }
    assert!(d.board.column("QA").is_none());

    // Negative control 2: crown Agent with valid digest/keep is refused by `authorize`!
    let agent_refused = d.handle(
        crate::server::Envelope {
            principal: Principal::Agent { session: s },
            command: mesimon_core::command::Command::ApplyProposal {
                ticket: t,
                hand: hand_id.clone(),
                revision,
                digest: digest.clone(),
                review_stamp: None,
                keep: initial_keep.clone(),
                note: None,
                operation: uuid::Uuid::new_v4(),
            },
        },
        &stream,
    );
    match agent_refused {
        Response::Err { message } => {
            assert!(message.contains("not available to an agent session"), "{message}");
        }
        other => panic!("expected agent denial, got {other:?}"),
    }
    assert!(d.board.column("QA").is_none());

    // T-1836 on the real phone road: a proposal is approved or rejected
    // whole, so a skip is refused in words and the sheet keeps every change.
    let toggled = phone.send(
        &mut d,
        json!({
            "op": "proposal_skips",
            "ticket": t,
            "hand": hand_id,
            "revision": revision,
            "digest": digest,
            "expected_skipped": [],
            "target": { "kind": "group", "group": 1 },
            "skip": true,
        }),
    );
    assert_eq!(toggled["result"], "rejected", "{toggled}");
    assert!(toggled["message"].as_str().unwrap().contains("approved or rejected whole"));
    let review_stamp = read_reply["sheet"]["review_stamp"].as_str().unwrap().to_string();
    let skipped_now: Vec<String> = Vec::new();
    let keep = initial_keep.clone();

    // Notes endpoint marks `crown:board` proposed and `crown:global` not proposed.
    let notes = phone.send(&mut d, json!({"op": "notes", "ticket": t}));
    let board_note =
        notes["crown_docs"].as_array().unwrap().iter().find(|n| n["id"] == "crown:board").unwrap();
    assert_eq!(board_note["proposed"], true, "{notes}");

    // Negative control 3: viewer role on a shared board refuses Skips, Clarify, and Apply!
    let viewer = crate::team::state::TeamState::new(
        mesimon_team::crypto::BoardId::random(),
        mesimon_team::wire::Role::Viewer,
        true,
        "Amit".into(),
    );
    *d.team_state_for_test() = Some(viewer);
    let viewer_sheet = phone.send(&mut d, json!({"op": "proposal", "ticket": t, "hand": hand_id}));
    assert!(!viewer_sheet["sheet"]["can_decide"].as_bool().unwrap_or(false), "{viewer_sheet}");
    assert!(!viewer_sheet["sheet"]["can_clarify"].as_bool().unwrap_or(false), "{viewer_sheet}");
    let viewer_skips = phone.send(
        &mut d,
        json!({
            "op": "proposal_skips",
            "ticket": t,
            "hand": hand_id,
            "revision": revision,
            "digest": digest,
            "expected_skipped": skipped_now,
            "target": { "kind": "group", "group": 0 },
            "skip": true,
        }),
    );
    assert_eq!(viewer_skips["result"], "rejected", "{viewer_skips}");
    let viewer_clarify = phone.send(
        &mut d,
        json!({
            "op": "answer_hand",
            "ticket": t,
            "operation": uuid::Uuid::new_v4(),
            "input": { "id": hand_id, "revision": revision, "kind": "clarify", "text": "Why QA?" },
        }),
    );
    assert_eq!(viewer_clarify["result"], "rejected", "{viewer_clarify}");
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

    // Negative control 3b: non-holder host (sibling computer `Desk` holds `t` on the seat plane)
    // and contributor shared-column board refuse on the phone road!
    let desk = DeviceKeys::generate();
    let control_board = d.control.stored.as_ref().unwrap().board;
    let host_id = d.control.stored.as_ref().unwrap().host;
    let phone_id = d.control.stored.as_ref().unwrap().grants[0].device;
    let host_pub = d.control.keys.as_ref().unwrap().public();
    let team_board = mesimon_team::crypto::BoardId::random();
    let credential = mesimon_team::wire::Credential::generate();
    let relay = mesimon_team::relay::RelayEndpoint::parse("relay.example:9000").unwrap();
    let prev_device = d.team.device().cloned();
    let prev_identity = d.control.identity.clone();
    d.team.set_device(Some(crate::team::device::DeviceFile {
        seed: mesimon_team::hex::encode(d.control.keys.as_ref().unwrap().seed()),
        credential: Some(credential.clone()),
        ..crate::team::device::DeviceFile::fresh("Studio".into(), relay)
    }));
    d.control.identity = Some(mesimon_team::hex::encode(&credential.hash()));
    let mut seat_state = crate::team::state::TeamState::new(
        team_board,
        mesimon_team::wire::Role::Owner,
        false,
        "Amit".into(),
    );
    seat_state.verified_owner = Some(host_id.to_hex());
    seat_state.verified_owners.insert(host_id.to_hex(), host_pub);
    seat_state.verified_owners.insert(desk.id().to_hex(), desk.public());
    seat_state.seat_presence.insert(
        desk.id().to_hex(),
        mesimon_core::team::SharedSeatPresence {
            host: desk.id().to_hex(),
            display_name: "Desk".into(),
            at_ms: crate::team::seat_plane::now_ms(),
            tickets: vec![mesimon_core::team::SharedSeatRun {
                ticket: t,
                state: "working".into(),
                since_ms: u64::MAX / 2,
                ..Default::default()
            }],
            overflow: false,
        },
    );
    *d.team_state_for_test() = Some(seat_state);
    assert!(!d.holds_hand_ticket(t), "sibling Desk owns ticket t");

    // While the seat publish is held (`!d.control_live()`), proposal mutations refuse as held/revoked.
    let held_seat_apply = phone.send(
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
    assert_eq!(held_seat_apply["result"], "revoked", "{held_seat_apply}");

    // Once the host is live on the seat (`control_live()`), non-holder gate refuses with `ELSEWHERE`.
    d.control.seat.author_revs.insert(desk.id().to_hex(), 1);
    d.control.bound = Some((control_board, team_board));
    d.control.advertised = Some((control_board, team_board));
    d.control.effective = Some([phone_id].into());
    assert!(d.control_live());
    let non_holder_sheet =
        phone.send(&mut d, json!({"op": "proposal", "ticket": t, "hand": hand_id}));
    assert!(
        !non_holder_sheet["sheet"]["can_decide"].as_bool().unwrap_or(false),
        "{non_holder_sheet}"
    );
    assert!(
        !non_holder_sheet["sheet"]["can_clarify"].as_bool().unwrap_or(false),
        "{non_holder_sheet}"
    );
    let non_holder_skips = phone.send(
        &mut d,
        json!({
            "op": "proposal_skips",
            "ticket": t,
            "hand": hand_id,
            "revision": revision,
            "digest": digest,
            "expected_skipped": skipped_now,
            "target": { "kind": "group", "group": 0 },
            "skip": true,
        }),
    );
    assert_eq!(non_holder_skips["result"], "rejected", "{non_holder_skips}");
    assert!(
        non_holder_skips["message"].as_str().unwrap().contains("another computer"),
        "{non_holder_skips}"
    );
    let non_holder_apply = phone.send(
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
    assert_eq!(non_holder_apply["result"], "rejected", "{non_holder_apply}");
    assert!(
        non_holder_apply["message"].as_str().unwrap().contains("another computer"),
        "{non_holder_apply}"
    );
    d.control.seat.author_revs.clear();
    d.control.bound = None;
    d.control.advertised = None;
    d.control.effective = None;
    d.control.identity = prev_identity;
    d.team.set_device(prev_device);

    let contrib = crate::team::state::TeamState::new(
        mesimon_team::crypto::BoardId::random(),
        mesimon_team::wire::Role::Contributor,
        false,
        "Owner".into(),
    );
    *d.team_state_for_test() = Some(contrib);
    let contrib_sheet = phone.send(&mut d, json!({"op": "proposal", "ticket": t, "hand": hand_id}));
    assert!(
        !contrib_sheet["sheet"]["can_decide"].as_bool().unwrap_or(false),
        "shared tags/columns refused: {contrib_sheet}"
    );
    assert_eq!(contrib_sheet["sheet"]["read_only_reason"], "this board's tags are Owner's");
    assert_eq!(contrib_sheet["sheet"]["can_clarify"], true);
    let contrib_apply = phone.send(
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
    assert_eq!(contrib_apply["result"], "rejected", "{contrib_apply}");
    assert!(contrib_apply["message"].as_str().unwrap().contains("this board's"), "{contrib_apply}");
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
    assert!(d.board.tag_def(2, "QA").is_none());
    d.board.crown = Some(t);

    // Even a real paired question cannot carry the decision's note.
    let clarified = phone.send(
        &mut d,
        json!({
            "op": "answer_hand",
            "ticket": t,
            "operation": uuid::Uuid::new_v4(),
            "input": { "id": hand_id, "revision": revision, "kind": "clarify", "text": "Keep QA manual?", "note":"Reject" },
        }),
    );
    assert_eq!(clarified["result"], "rejected", "{clarified}");
    let reopened_sheet =
        phone.send(&mut d, json!({"op": "proposal", "ticket": t, "hand": hand_id}));
    assert_eq!(reopened_sheet["result"], "proposal", "{reopened_sheet}");
    assert_eq!(reopened_sheet["revision"], revision);
    assert_eq!(reopened_sheet["sheet"]["review_stamp"], review_stamp.as_str());

    let asked = phone.send(
        &mut d,
        json!({"op":"answer_hand","ticket":t,"operation":uuid::Uuid::new_v4(),
        "input":{"id":hand_id,"revision":revision,"kind":"clarify","text":"Keep QA manual?"}}),
    );
    assert_eq!(asked["result"], "hand_decision", "{asked}");
    let mut hands = d.board.ticket(t).unwrap().person_hands();
    hands.open_hands[0].details.status = "asker_unavailable".into();
    d.save_person_hands(t, hands).unwrap();
    let previous = d.board.ticket(t).unwrap().open_hands[0].responses.last().unwrap().operation;
    let cancelled=phone.send(&mut d,json!({"op":"reply_hand","ticket":t,"operation":uuid::Uuid::new_v4(),
        "previous":previous,"input":{"id":hand_id,"revision":revision+1,"kind":"cancel","text":"Cancel"}}));
    assert_eq!(cancelled["result"], "hand_decision", "{cancelled}");
    let read = phone.send(&mut d, json!({"op":"proposal","ticket":t,"hand":hand_id}));
    let revision = revision + 2;
    assert_eq!(read["revision"], revision, "{read}");
    assert_eq!(read["sheet"]["digest"], digest);
    let review_stamp = read["sheet"]["review_stamp"].as_str().unwrap().to_string();

    // Positive paired Apply over encrypted channel: every change lands.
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
            "note": "Start with QA tag today",
            "operation": apply_op,
        }),
    );
    assert_eq!(applied["result"], "hand_decision", "{applied}");
    assert_eq!(applied["summary"]["can_undo_proposal"], true);
    assert!(d.board.tag_def(2, "QA").is_some(), "tag QA applied");
    assert!(d.board.column("QA").is_some(), "column QA made");
    assert_eq!(d.board.column("REVIEW").unwrap().settings.on_merged.as_deref(), Some("QA"));
    let crown_words = applied["summary"]["option"].as_str().unwrap();
    assert!(
        crown_words.contains("Approved: Set up a QA lane before DONE. Applied all 5 changes."),
        "{crown_words}"
    );
    assert_eq!(
        std::fs::read_to_string(d.paths.board_crown_file()).unwrap(),
        "# Board QA\n- verify first\n"
    );

    // Check pre-v1, v1, and v2 projections at `queued` and `delivered`!
    let pre_queued = phone.send(&mut d, json!({"op": "snapshot"}));
    let pre_q_hand = &pre_queued["tickets"][0]["agent"]["hands"][0];
    assert_eq!(pre_q_hand["setup"], true);
    assert!(pre_q_hand["closed_by"].is_null());
    assert!(
        pre_q_hand["reason"].as_str().unwrap().contains("Applied all 5 changes."),
        "{pre_q_hand}"
    );

    let v2_queued = phone
        .send(&mut d, json!({"op": "snapshot", "hand_decision_v1": true, "hand_answers_v2": true}));
    let v2_q_hand = &v2_queued["tickets"][0]["person_hands"][0];
    assert_eq!(v2_q_hand["waits"], false, "older v2 client must not draw undecided setup lines");
    assert!(v2_q_hand["option"].as_str().unwrap().contains("Applied all 5 changes."));
    assert_eq!(v2_q_hand["note"], "Start with QA tag today");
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
    assert!(dismissed["summary"]["option"].as_str().unwrap().contains("Applied all 5 changes."));

    let pre_dismissed = phone.send(&mut d, json!({"op": "snapshot"}));
    let pre_closed = &pre_dismissed["tickets"][0]["agent"]["hands"][0];
    assert_eq!(pre_closed["closed_by"], "dismissed", "must never map dismissed to 'person'");

    // Second proposal: test encrypted `undo_proposal` and revoked grant refusal (`Revoked`)!
    let seen2 = d.setup_stamp();
    let proposed2 = d.handle_agent(
        s,
        mesimon_core::command::Command::AgentProposeChange {
            reason: "Route TODO merges".into(),
            why: "Move merged TODO cards to REVIEW.".into(),
            changes: vec![json!({ "column": "TODO", "set": { "on_merged": "REVIEW" } })],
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
    let keep2: Vec<String> = sheet2["sheet"]["keep"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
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
            "keep": keep2,
            "operation": uuid::Uuid::new_v4(),
        }),
    );
    assert_eq!(applied2["result"], "hand_decision", "{applied2}");
    assert_eq!(d.board.column("TODO").unwrap().settings.on_merged.as_deref(), Some("REVIEW"));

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
    assert!(d.board.column("TODO").unwrap().settings.on_merged.is_none());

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

#[test]
fn paired_phone_and_propose_never_adopt_disk_columns_toml_and_preflight_refuses_column_writes() {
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
    d.machine_tiers =
        crate::server::tiers::MachineTierCache::new(Some(dir.path().join("tiers.toml")));
    d.board.crown = Some(t);
    store::save_columns(&d.paths, &d.board).unwrap();
    assert!(d.columns_written.is_empty(), "boot baseline starts with empty columns_written");
    let orig_budget = d.board.crown_budget;

    let mut phone = Phone::connect(&mut d);
    let seen = d.setup_stamp();
    let proposed = d.handle_agent(
        s,
        mesimon_core::command::Command::AgentProposeChange {
            reason: "Add QA column".into(),
            why: "Verify before DONE.".into(),
            changes: vec![
                json!({ "column": "QA", "add": { "after": "REVIEW" } }),
                json!({ "crown_doc": "board", "text": "# Playbook\n", "base": "absent" }),
            ],
            seen: Some(seen),
            id: None,
        },
    );
    let Response::AgentProposed { id: hand_id, revision, .. } = proposed else {
        panic!("{proposed:?}")
    };

    // External writer (or agent) plants `crown_budget = 9` in
    // `.mesimon/board/columns.toml` while `columns_written` is still empty.
    let mut planted = d.board.clone();
    planted.crown_budget = 9;
    store::save_columns(&d.paths, &planted).unwrap();
    let planted_disk =
        std::fs::read_to_string(d.paths.board_dir.join("board/columns.toml")).unwrap();

    // 1. Crown calling `propose_change` never adopts `columns.toml` into `d.board`!
    let _ = d.handle_agent(
        s,
        mesimon_core::command::Command::AgentProposeChange {
            reason: "Probe".into(),
            why: "Probe.".into(),
            changes: vec![json!({ "tag": { "name": "PROBE", "group": 2 } })],
            seen: Some("wrong-seen".into()),
            id: None,
        },
    );
    assert_eq!(d.board.crown_budget, orig_budget);

    // 2. Paired phone reading the sheet and diff page never adopts `columns.toml`!
    let read_reply = phone.send(&mut d, json!({"op": "proposal", "ticket": t, "hand": hand_id}));
    assert_eq!(read_reply["result"], "proposal", "{read_reply}");
    let digest = read_reply["sheet"]["digest"].as_str().unwrap().to_string();
    let review_stamp = read_reply["sheet"]["review_stamp"].as_str().unwrap().to_string();
    // The `CROWN.md` line carries its key and rev for the diff pages (T-1836).
    let doc_line = read_reply["sheet"]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["doc_rev"].is_string())
        .expect("a CROWN.md line")
        .clone();
    let doc_rev = doc_line["doc_rev"].as_str().unwrap().to_string();
    let doc_key = doc_line["key"].as_str().unwrap().to_string();
    let keep: Vec<String> = read_reply["sheet"]["keep"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    let diff_reply = phone.send(
        &mut d,
        json!({
            "op": "proposal_diff",
            "ticket": t,
            "hand": hand_id,
            "revision": revision,
            "digest": digest,
            "doc_rev": doc_rev,
            "key": doc_key,
            "offset": 0,
        }),
    );
    assert_eq!(diff_reply["result"], "proposal_diff", "{diff_reply}");
    assert_eq!(d.board.crown_budget, orig_budget);

    // 3. Paired phone `apply_proposal` refuses in `preflight` until restart, writing nothing!
    let refused = send(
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
            "operation": uuid::Uuid::new_v4(),
        }),
    );
    assert_eq!(refused["result"], "rejected", "{refused}");
    assert!(
        refused["message"].as_str().unwrap().contains("columns.toml changed on disk"),
        "{refused}"
    );
    assert_eq!(d.board.crown_budget, orig_budget);
    assert!(d.board.column("QA").is_none(), "no column created");
    assert!(!d.paths.board_crown_file().exists(), "CROWN.md not written when preflight refuses");
    assert_eq!(
        std::fs::read_to_string(d.paths.board_dir.join("board/columns.toml")).unwrap(),
        planted_disk,
        "on-disk columns.toml preserved without overwrite"
    );
}

/// T-1859: a proposal the crown renewed (`propose_change` with `id`) is
/// decided from the phone at its new revision. An Approve still carrying
/// what revision 1 showed is refused and writes nothing; Reject with a note
/// on revision 2 is queued to the proposing crown's session and
/// conversation with the note; a fresh proposal's
/// Approve writes its `CROWN.md`.
#[test]
fn a_renewed_proposal_is_decided_from_the_phone_at_its_new_revision() {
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
    d.machine_tiers =
        crate::server::tiers::MachineTierCache::new(Some(dir.path().join("tiers.toml")));
    d.board.crown = Some(t);
    store::save_columns(&d.paths, &d.board).unwrap();
    let mut phone = Phone::connect(&mut d);
    let doc = "# Playbook\n- review every diff\n";
    std::fs::write(d.paths.board_crown_file(), doc).unwrap();
    d.crown_docs.refresh_all(&d.paths);
    let base = crate::server::proposals::stamp_for_test(doc.as_bytes());
    let propose = |d: &mut Daemon, text: &str, id: Option<String>| {
        let seen = d.setup_stamp();
        let r = d.handle_agent(
            s,
            mesimon_core::command::Command::AgentProposeChange {
                reason: "CROWN.md: review cuts".into(),
                why: "Shorter review rules.".into(),
                changes: vec![json!({ "crown_doc": "board", "text": text, "base": base })],
                seen: Some(seen),
                id,
            },
        );
        let Response::AgentProposed { id, revision, .. } = r else { panic!("{r:?}") };
        (id, revision)
    };
    let read = |phone: &mut Phone, d: &mut Daemon, hand: &str| {
        let r = phone.send(d, json!({"op": "proposal", "ticket": t, "hand": hand}));
        assert_eq!(r["result"], "proposal", "{r}");
        assert_eq!(r["sheet"]["can_decide"], true, "{r}");
        r
    };
    let apply = |sheet: &Value, hand: &str| {
        json!({
            "op": "apply_proposal", "ticket": t, "hand": hand, "revision": sheet["revision"],
            "digest": sheet["sheet"]["digest"], "review_stamp": sheet["sheet"]["review_stamp"],
            "keep": sheet["sheet"]["keep"], "operation": uuid::Uuid::new_v4(),
        })
    };

    let (hand, first) = propose(&mut d, "# Playbook\n- review most diffs\n", None);
    let shown = read(&mut phone, &mut d, &hand);
    let (renewed, second) =
        propose(&mut d, "# Playbook\n- review risky diffs\n", Some(hand.clone()));
    assert_eq!((renewed.as_str(), first, second), (hand.as_str(), 1, 2));

    // What revision 1 showed approves nothing.
    let stale = send(&mut phone, &mut d, apply(&shown, &hand));
    assert_eq!(stale["result"], "rejected", "{stale}");
    assert!(stale["message"].as_str().unwrap().contains("changed since"), "{stale}");
    assert_eq!(std::fs::read_to_string(d.paths.board_crown_file()).unwrap(), doc);

    // Revision 2, read again, is rejected with a note the crown hears.
    let now = read(&mut phone, &mut d, &hand);
    assert_eq!(now["revision"], 2);
    assert_ne!(now["sheet"]["review_stamp"], shown["sheet"]["review_stamp"]);
    let rejected = send(
        &mut phone,
        &mut d,
        json!({
            "op": "reject_proposal", "ticket": t, "hand": hand, "revision": now["revision"],
            "digest": now["sheet"]["digest"], "note": "Keep the full review rule",
            "operation": uuid::Uuid::new_v4(),
        }),
    );
    assert_eq!(rejected["result"], "hand_decision", "{rejected}");
    assert!(rejected["summary"]["option"].as_str().unwrap().starts_with("Rejected:"), "{rejected}");
    assert_eq!(rejected["summary"]["note"], "Keep the full review rule");
    assert_eq!(rejected["summary"]["status"], "queued", "{rejected}");
    // Queued to the proposing crown's own session and conversation, never
    // `asker_unavailable` with the note kept and no one to hear it.
    let crown = d.hand_recipient(s).expect("the crown's conversation");
    let tk = d.board.ticket(t).unwrap();
    let h = tk
        .open_hands
        .iter()
        .chain(tk.closed_hands.iter().map(|c| &c.hand))
        .find(|h| h.id == hand)
        .expect("the proposal's hand");
    let answer = h.responses.last().expect("the answer");
    assert_eq!(h.status, "queued");
    assert_eq!(
        answer.recipient.as_ref().map(|r| (r.session, r.conversation.as_str())),
        Some((s, crown.conversation.as_str()))
    );
    assert_eq!((answer.kind.as_str(), answer.revision), ("rejected", 2));
    assert!(answer.text.starts_with("Rejected: CROWN.md: review cuts."), "{}", answer.text);
    assert_eq!(answer.note.as_deref(), Some("Keep the full review rule"));
    assert_eq!(std::fs::read_to_string(d.paths.board_crown_file()).unwrap(), doc);

    // A fresh proposal is approved from the phone and written.
    let (fresh, _) = propose(&mut d, "# Playbook\n- review risky diffs\n", None);
    let sheet = read(&mut phone, &mut d, &fresh);
    let approved = send(&mut phone, &mut d, apply(&sheet, &fresh));
    assert_eq!(approved["result"], "hand_decision", "{approved}");
    assert_eq!(
        std::fs::read_to_string(d.paths.board_crown_file()).unwrap(),
        "# Playbook\n- review risky diffs\n"
    );
}

#[test]
fn answer_note_limit_on_paired_apply_and_reject() {
    for note in ["a".repeat(2048), "ש".repeat(1024)] {
        for op in ["apply_proposal", "reject_proposal"] {
            let (dir, mut d, rx, t, s) = bed(true);
            d.machine_tiers =
                crate::server::tiers::MachineTierCache::new(Some(dir.path().join("tiers.toml")));
            d.board.crown = Some(t);
            store::save_columns(&d.paths, &d.board).unwrap();
            let mut phone = Phone::connect(&mut d);
            let seen = d.setup_stamp();
            let r = d.handle_agent(
                s,
                mesimon_core::command::Command::AgentProposeChange {
                    reason: "A QA lane".into(),
                    why: "Verify releases.".into(),
                    changes: vec![json!({"column":"QA","add":{"after":"REVIEW"}})],
                    seen: Some(seen),
                    id: None,
                },
            );
            let Response::AgentProposed { id, revision, .. } = r else { panic!("{r:?}") };
            let read = phone.send(&mut d, json!({"op":"proposal","ticket":t,"hand":id}));
            let sheet = &read["sheet"];
            let mut send = |n: &str| {
                let mut body = json!({"op":op,"ticket":t,"hand":id,"revision":revision,
                    "digest":sheet["digest"],"note":n,"operation":uuid::Uuid::new_v4()});
                if op == "apply_proposal" {
                    body["review_stamp"] = sheet["review_stamp"].clone();
                    body["keep"] = sheet["keep"].clone();
                }
                let seq = phone.submit(&mut d, body.clone());
                while !d.session_saves.idle() {
                    if let Ok(Msg::SessionsSaved(result)) = rx.recv_timeout(Duration::from_secs(5))
                    {
                        d.sessions_saved(result);
                    }
                }
                phone.receive(seq, &body)
            };
            let refused = send(&format!("{note}x"));
            assert_eq!(refused["result"], "rejected", "{refused}");
            assert!(refused["message"].as_str().unwrap().contains("one readable line"));
            let receipt = send(&note);
            assert_eq!(receipt["summary"]["note"], note, "{receipt}");
            assert_eq!(d.board.column("QA").is_some(), op == "apply_proposal");
        }
    }
}

#[test]
fn paired_phone_can_reask_a_cleared_proposal_and_lower_a_stranded_one() {
    let (dir, mut d, _rx, t, s) = bed(true);
    d.machine_tiers =
        crate::server::tiers::MachineTierCache::new(Some(dir.path().join("tiers.toml")));
    d.board.crown = Some(t);
    store::save_columns(&d.paths, &d.board).unwrap();
    let mut phone = Phone::connect(&mut d);
    let seen = d.setup_stamp();
    let Response::AgentProposed { id, .. } = d.handle_agent(
        s,
        mesimon_core::command::Command::AgentProposeChange {
            reason: "Check QA".into(),
            why: "Second read".into(),
            changes: vec![json!({"column":"QA","add":{"after":"REVIEW"}})],
            seen: Some(seen),
            id: None,
        },
    ) else {
        panic!("proposal refused")
    };
    let ask = |revision| {
        json!({"op":"answer_hand","ticket":t,"operation":uuid::Uuid::new_v4(),
        "input":{"id":id,"revision":revision,"kind":"clarify","text":"Why QA?"}})
    };
    let lower =
        |revision| json!({"op":"lower_hand_by_id","ticket":t,"hand":id,"revision":revision});
    let read = json!({"op":"proposal","ticket":t,"hand":id});
    for revision in [1, 2] {
        let r = phone.send(&mut d, ask(revision));
        assert_eq!(r["result"], "hand_decision", "{r}");
        let mut hands = d.board.ticket(t).unwrap().person_hands();
        let h = &mut hands.open_hands[0];
        assert_eq!(h.responses.last().unwrap().recipient, d.hand_recipient(s));
        h.details.status = "waiting".into();
        h.details.responses.last_mut().unwrap().sent_ms = Some(1);
        d.save_person_hands(t, hands).unwrap();
        assert_eq!(phone.send(&mut d, ask(revision + 1))["result"], "rejected");
        assert_eq!(phone.send(&mut d, lower(revision + 1))["result"], "rejected");
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        let r = phone.send(&mut d, read.clone());
        assert_eq!(r["sheet"]["can_clarify"], true, "{r}");
        assert!(!r["sheet"]["can_decide"].as_bool().unwrap_or(false));
    }
    d.board.sessions.clear();
    let snap = phone
        .send(&mut d, json!({"op":"snapshot","hand_answers_v2":true,"proposal_decisions_v1":true}));
    assert_eq!(snap["tickets"][0]["person_hands"][0]["action"], "lower", "{snap}");
    assert_eq!(phone.send(&mut d, lower(2))["result"], "rejected");
    let r = phone.send(&mut d, lower(3));
    assert_eq!(r["result"], "edited", "{r}");
    assert!(d.board.ticket(t).unwrap().open_hands.is_empty());
    assert!(d.board.column("QA").is_none());
}

#[test]
fn the_phone_can_reject_a_partial_write_after_uncrowning() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, mut d, rx, ticket, session) = bed(true);
    d.machine_tiers =
        crate::server::tiers::MachineTierCache::new(Some(dir.path().join("tiers.toml")));
    d.board.crown = Some(ticket);
    store::save_columns(&d.paths, &d.board).unwrap();
    let mut phone = Phone::connect(&mut d);
    let seen = d.setup_stamp();
    let proposed = d.handle_agent(
        session,
        mesimon_core::command::Command::AgentProposeChange {
            reason: "QA lane".into(),
            why: "Check first".into(),
            changes: vec![
                json!({"crown_doc":"board","text":"Wait for QA.","base":"absent"}),
                json!({"column":"QA","add":{}}),
            ],
            seen: Some(seen),
            id: None,
        },
    );
    let Response::AgentProposed { id: hand, revision, .. } = proposed else {
        panic!("{proposed:?}")
    };
    let read = json!({"op":"proposal","ticket":ticket,"hand":hand});
    let shown = phone.send(&mut d, read.clone());
    let board = d.paths.board_dir.join("board");
    let original = board.metadata().unwrap().permissions();
    std::fs::set_permissions(&board, std::fs::Permissions::from_mode(0o555)).unwrap();
    let r = d.apply_proposal(
        ticket,
        &hand,
        revision,
        shown["sheet"]["digest"].as_str().unwrap(),
        shown["sheet"]["review_stamp"].as_str(),
        serde_json::from_value(shown["sheet"]["keep"].clone()).unwrap(),
        None,
        uuid::Uuid::new_v4(),
    );
    std::fs::set_permissions(&board, original).unwrap();
    assert!(matches!(r, Response::Err { .. }), "{r:?}");
    assert!(d.paths.board_crown_file().exists());
    assert!(matches!(d.uncrown(), Response::Ok));
    let now = phone.send(&mut d, read);
    assert_eq!(now["sheet"]["can_decide"], true, "{now}");
    assert!(now["sheet"]["blocked"].is_string());
    let reject = json!({"op":"reject_proposal", "ticket":ticket, "hand":hand,
        "revision":revision, "digest":now["sheet"]["digest"], "operation":uuid::Uuid::new_v4()});
    let id = phone.submit(&mut d, reject.clone());
    while !d.session_saves.idle() {
        if let Ok(Msg::SessionsSaved(result)) = rx.recv_timeout(Duration::from_secs(5)) {
            d.sessions_saved(result);
        }
    }
    let reply = phone.receive(id, &reject);
    assert_eq!(reply["result"], "hand_decision", "{reply}");
    assert!(!d.paths.board_crown_file().exists());
}
