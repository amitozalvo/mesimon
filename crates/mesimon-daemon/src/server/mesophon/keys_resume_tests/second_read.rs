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
