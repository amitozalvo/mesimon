use super::*;
use serde_json::json;

const A: Uuid = Uuid::from_u128(1);
const B: Uuid = Uuid::from_u128(2);
const AUTHOR: &str = "agent:00000000-0000-0000-0000-000000000001";

fn hand(id: &str, reason: &str, at_ms: u64) -> OpenHand {
    OpenHand {
        id: id.into(),
        by: AUTHOR.into(),
        at_ms,
        reason: reason.into(),
        ..Default::default()
    }
}

fn pair() -> PersonHands {
    PersonHands {
        open_hands: vec![hand("h1", "Pick a name", 1000), hand("h2", "Pick a date", 2000)],
        closed_hands: vec![],
    }
}

#[test]
#[ignore = "phase 1 contract"]
fn event_by_open_state() {
    use Change::*;
    // Columns are empty, one open and two open. A row is independent of the
    // preceding row. Both the outcome and the surviving ids are literals.
    let rows = [
        (
            0,
            Raise { asker: A, conversation: "", fresh_id: "h3", reason: "Ship?" },
            Ok(Outcome::Added),
            "h3",
        ),
        (
            1,
            Raise { asker: A, conversation: "", fresh_id: "h3", reason: "Ship?" },
            Ok(Outcome::Added),
            "h1 h3",
        ),
        (
            2,
            Raise { asker: A, conversation: "", fresh_id: "h3", reason: "Ship?" },
            Ok(Outcome::Added),
            "h1 h2 h3",
        ),
        (0, Lower { id: "h1", person: "local" }, Err(Refusal::UnknownHand), ""),
        (1, Lower { id: "h1", person: "local" }, Ok(Outcome::Closed), ""),
        (2, Lower { id: "h1", person: "local" }, Ok(Outcome::Closed), "h2"),
        (0, Withdraw { asker: A, id: "h1" }, Err(Refusal::UnknownHand), ""),
        (1, Withdraw { asker: A, id: "h1" }, Ok(Outcome::Closed), ""),
        (2, Withdraw { asker: A, id: "h1" }, Ok(Outcome::Closed), "h2"),
        (0, Replace { asker: A, id: "h1", reason: "Ship?" }, Err(Refusal::UnknownHand), ""),
        (1, Replace { asker: A, id: "h1", reason: "Ship?" }, Ok(Outcome::Replaced), "h1"),
        (2, Replace { asker: A, id: "h1", reason: "Ship?" }, Ok(Outcome::Replaced), "h1 h2"),
        (0, Archive { by: "local" }, Ok(Outcome::Archived), ""),
        (1, Archive { by: "local" }, Ok(Outcome::Archived), ""),
        (2, Archive { by: "local" }, Ok(Outcome::Archived), ""),
    ];
    for (size, event, want, ids) in rows {
        let mut record = pair();
        record.open_hands.truncate(size);
        assert_eq!(change(&mut record, event, 10_250), want);
        assert_eq!(
            record.open_hands.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
            ids.split_whitespace().collect::<Vec<_>>()
        );
    }
}

#[test]
#[ignore = "phase 1 contract"]
fn same_scrubbed_words_replay_the_first_hand_and_its_age() {
    let mut record = pair();
    assert_eq!(
        change(
            &mut record,
            Change::Raise {
                asker: A,
                conversation: "",
                fresh_id: "unused",
                reason: "  Pick a\u{7} name  "
            },
            10_750
        ),
        Ok(Outcome::AlreadyOpen { id: "h1".into(), age_secs: 9 })
    );
    assert_eq!(record, pair());
}

#[test]
#[ignore = "phase 1 contract"]
fn identical_words_from_a_different_asker_get_their_own_id() {
    let mut record = pair();
    assert_eq!(
        change(
            &mut record,
            Change::Raise { asker: B, conversation: "", fresh_id: "h3", reason: "Pick a name" },
            3000
        ),
        Ok(Outcome::Added)
    );
    assert_eq!(
        record.open_hands[2],
        OpenHand { by: format!("agent:{B}"), ..hand("h3", "Pick a name", 3000) }
    );
    assert_eq!(
        for_asker(&record, B, 5020),
        [json!({"id":"h3","reason":"Pick a name","age_secs":2})]
    );
    assert_eq!(
        for_asker(&record, A, 5020),
        [
            json!({"id":"h1","reason":"Pick a name","age_secs":4}),
            json!({"id":"h2","reason":"Pick a date","age_secs":3})
        ]
    );
}

#[test]
#[ignore = "phase 1 contract"]
fn replacement_keeps_age_and_position_and_refuses_a_collision() {
    let mut record = pair();
    let replace = |reason| Change::Replace { asker: A, id: "h1", reason };
    assert_eq!(
        change(&mut record, replace("Pick a date"), 5000),
        Err(Refusal::AlreadyHasWords { id: "h2".into() })
    );
    assert_eq!(record, pair());
    assert_eq!(change(&mut record, replace(" Name or initials? "), 5000), Ok(Outcome::Replaced));
    assert_eq!(
        record.open_hands,
        [hand("h1", "Name or initials?", 1000), hand("h2", "Pick a date", 2000)]
    );
    assert!(record.closed_hands.is_empty());
}

#[test]
#[ignore = "phase 1 contract"]
fn withdrawing_or_rewording_another_askers_id_changes_nothing() {
    for event in [
        Change::Withdraw { asker: B, id: "h1" },
        Change::Replace { asker: B, id: "h1", reason: "Changed" },
    ] {
        let mut record = pair();
        assert_eq!(change(&mut record, event, 9000), Err(Refusal::NotAsker));
        assert_eq!(record, pair());
    }
}

#[test]
#[ignore = "phase 1 contract"]
fn person_lower_then_asker_withdraw_records_actor_time_and_original_row() {
    for person in ["local", "device:phone"] {
        let mut record = pair();
        assert_eq!(
            change(&mut record, Change::Lower { id: "h2", person }, 7000),
            Ok(Outcome::Closed)
        );
        assert_eq!(
            change(&mut record, Change::Withdraw { id: "h1", asker: A }, 8000),
            Ok(Outcome::Closed)
        );
        assert_eq!(
            record,
            PersonHands {
                open_hands: vec![],
                closed_hands: vec![
                    ClosedHand {
                        hand: hand("h2", "Pick a date", 2000),
                        closed_by: person.into(),
                        closed_ms: 7000
                    },
                    ClosedHand {
                        hand: hand("h1", "Pick a name", 1000),
                        closed_by: AUTHOR.into(),
                        closed_ms: 8000
                    }
                ]
            }
        );
        assert_eq!(
            change(
                &mut record,
                Change::Raise { asker: A, conversation: "", fresh_id: "h3", reason: "Pick a name" },
                9000
            ),
            Ok(Outcome::Added)
        );
        assert_eq!(record.open_hands, [hand("h3", "Pick a name", 9000)]);
    }
}

#[test]
#[ignore = "phase 1 contract"]
fn tenth_refused_but_replay_replace_and_withdraw_still_work_at_nine() {
    let mut record = PersonHands::default();
    for n in 1..=9 {
        record.open_hands.push(hand(&format!("h{n}"), &format!("Ask {n}"), 1000));
    }
    let nine = record.clone();
    let raise = |reason| Change::Raise { asker: B, conversation: "", fresh_id: "h10", reason };
    assert_eq!(
        change(&mut record, raise("Different owner"), 9000),
        Err(Refusal::Full { oldest: "h1".into() })
    );
    assert_eq!(record, nine);
    assert_eq!(
        change(
            &mut record,
            Change::Raise { asker: A, conversation: "", fresh_id: "unused", reason: "Ask 5" },
            9000
        ),
        Ok(Outcome::AlreadyOpen { id: "h5".into(), age_secs: 8 })
    );
    assert_eq!(
        change(&mut record, Change::Replace { asker: A, id: "h2", reason: "Revised" }, 9000),
        Ok(Outcome::Replaced)
    );
    assert_eq!(
        change(&mut record, Change::Withdraw { asker: A, id: "h9" }, 9000),
        Ok(Outcome::Closed)
    );
    assert_eq!(change(&mut record, raise("Different owner"), 9000), Ok(Outcome::Added));
    assert_eq!(record.open_hands.last().unwrap().id, "h10");
}

#[test]
#[ignore = "phase 1 contract"]
fn sixteen_most_recent_closures_survive_across_askers() {
    let mut record = pair();
    for n in 1..=17 {
        let id = format!("closed-{n}");
        let asker = if n % 2 == 0 { A } else { B };
        record
            .open_hands
            .push(OpenHand { by: format!("agent:{asker}"), ..hand(&id, "Ready?", 500) });
        change(&mut record, Change::Withdraw { asker, id: &id }, n * 1000).unwrap();
    }
    assert_eq!(
        record.closed_hands.iter().map(|h| h.hand.id.as_str()).collect::<Vec<_>>(),
        [
            "closed-2",
            "closed-3",
            "closed-4",
            "closed-5",
            "closed-6",
            "closed-7",
            "closed-8",
            "closed-9",
            "closed-10",
            "closed-11",
            "closed-12",
            "closed-13",
            "closed-14",
            "closed-15",
            "closed-16",
            "closed-17"
        ]
    );
    assert_eq!(record.open_hands, pair().open_hands);
}

#[test]
#[ignore = "phase 1 contract"]
fn tool_catalog_and_both_annotate_schemas() {
    use crate::{board::AgentTools, mcp};
    let catalog = mcp::tools();
    let names: Vec<_> = catalog.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "get_ticket",
            "list_board",
            "move_ticket",
            "read_note",
            "read_attachment",
            "write_note",
            "edit_note",
            "create_ticket",
            "tag_ticket",
            "raise_hand",
            "lower_hand",
            "rename_ticket",
            "set_workspace",
            "archive_ticket",
            "start_agent",
            "sleep_agent",
            "ask_agent",
            "ask_board",
            "answer_agent",
            "accept_plan",
            "deny_permission",
            "merge_ticket",
            "watch_ticket",
            "hold_ticket",
            "sample_agent",
            "help"
        ]
    );
    for (tier, allowed) in [
        (AgentTools::Off, false),
        (AgentTools::Read, false),
        (AgentTools::Annotate, true),
        (AgentTools::Full, true),
    ] {
        for name in ["raise_hand", "lower_hand"] {
            assert_eq!(mcp::tools_for(tier).iter().any(|t| t["name"] == name), allowed);
        }
    }
    let tool = |name| catalog.iter().find(|t| t["name"] == name).unwrap();
    assert_eq!(tool("raise_hand")["inputSchema"]["required"], json!(["reason"]));
    assert_eq!(tool("raise_hand")["inputSchema"]["properties"]["id"]["type"], "string");
    assert_eq!(tool("lower_hand")["inputSchema"]["required"], json!(["id"]));
    assert_eq!(tool("lower_hand")["inputSchema"]["additionalProperties"], false);
    assert!(mcp::parse_tool_call("lower_hand", &json!({"id":"h1"})).is_ok());
    assert!(mcp::parse_tool_call("lower_hand", &json!({})).is_err());
    assert!(mcp::parse_tool_call("raise_hand", &json!({"reason":"Ask","id":7})).is_err());
}

#[test]
#[ignore = "phase 1 contract"]
fn tool_words_describe_ownership_persistence_and_the_crown_exception() {
    let catalog = crate::mcp::tools();
    let words = |name| {
        catalog
            .iter()
            .find(|t| t["name"] == name)
            .and_then(|t| t["description"].as_str())
            .unwrap_or("")
    };
    assert_eq!(
        words("raise_hand"),
        "Adds a hand to this session's ticket (up to nine open at once, one per item left to the \
         person). A hand for the person stops no turn and stays across turns until the person \
         lowers it or this session withdraws it. Same open words return that hand and age; \
         receipt has id and count. A worker's hand on a ticket the crown started, watches or \
         holds wakes the crown and comes down once told. Pane text is not on the board: any \
         step, edit, cleanup or choice left only there (even non-blocking or in an active \
         exchange) reads as done; an ordinary finished turn already does."
    );
    let raise = catalog.iter().find(|t| t["name"] == "raise_hand").unwrap();
    assert_eq!(
        raise["inputSchema"]["properties"]["id"]["description"].as_str(),
        Some("Optional. This session's open hand id to reword in place.")
    );
    assert_eq!(
        words("lower_hand"),
        "Withdraws one of this session's open hands for the person by id."
    );
    assert!(
        words("get_ticket").contains("This session's own open hands include id, reason and age.")
    );
}

fn ticket_with(hands: &[OpenHand]) -> crate::board::Ticket {
    serde_json::from_value(json!({"id":"00000000000000000000000001","short_key":"T-1",
        "title":"Labels","column":"REVIEW","order":"a","created_at":"@1","open_hands":hands}))
    .unwrap()
}

#[test]
#[ignore = "phase 1 contract"]
fn any_open_hand_keeps_the_ticket_on_attention_and_off_both_train_lanes() {
    use crate::{
        board::{Board, TrainReach},
        train::{lane, Lane, Reading, Seat, WtFlags},
    };
    let hands = pair().open_hands;
    for (rows, count, merge, rebase) in [
        (&hands[..], 1, None, None),
        (&hands[1..], 1, None, None),
        (&hands[0..0], 0, Some(Lane::Merge), Some(Lane::Rebase)),
    ] {
        let mut b = Board::with_default_columns();
        b.tickets.push(ticket_with(rows));
        assert_eq!(b.needs_you_count(), count);
        for (needs_rebase, want) in [(false, merge), (true, rebase)] {
            let flags = WtFlags { attached: true, ahead: 1, needs_rebase, ..Default::default() };
            assert_eq!(
                lane(
                    &b.tickets[0],
                    &Reading {
                        merge_into: Default::default(),
                        reach: TrainReach::Merge,
                        flags: &flags,
                        seat: Seat::Idle,
                        base_tip: "abc",
                        asked: None,
                        conflict_asked: false,
                        fused: false
                    }
                ),
                want
            );
        }
    }
}

#[test]
#[ignore = "phase 1 contract"]
fn every_new_id_notifies_with_its_reason_while_replays_edits_and_closes_are_quiet() {
    use crate::notify::{Differ, Hush};
    let mut board = crate::board::Board::with_default_columns();
    let first = hand("h1", "Pick a name", 1000);
    let second = hand("h2", "Pick a date", 2000);
    let edited = hand("h2", "Monday or Friday?", 2000);
    let reopened = hand("h3", "Pick a name", 4000);
    let mut differ = Differ::default();
    for (step, rows, expected) in [
        ("seed", vec![], None),
        ("open first", vec![&first], Some("Pick a name")),
        ("open second", vec![&first, &second], Some("Pick a date")),
        ("replay second", vec![&first, &second], None),
        ("replace second", vec![&first, &edited], None),
        ("close first", vec![&edited], None),
        ("reopen the original words", vec![&edited, &reopened], Some("Pick a name")),
        ("close all", vec![], None),
    ] {
        let rows: Vec<_> = rows.into_iter().cloned().collect();
        board.tickets = vec![ticket_with(&rows)];
        let events = differ.scan(&board, true, Hush::default());
        let observed: Vec<_> = events.iter().map(|e| (e.why.as_str(), e.quoted)).collect();
        assert_eq!(
            observed,
            expected.map(|why| (why, true)).into_iter().collect::<Vec<_>>(),
            "{step}"
        );
    }
}

#[test]
#[ignore = "phase 1 contract"]
fn two_hands_opened_between_scans_each_get_a_banner_and_the_needs_you_sound() {
    use crate::notify::{Coalescer, Differ, Hush, Sound, Voice, WINDOW_MS};
    let mut board = crate::board::Board::with_default_columns();
    let mut differ = Differ::default();
    board.tickets = vec![ticket_with(&[])];
    assert!(differ.scan(&board, true, Hush::default()).is_empty());
    board.tickets = vec![ticket_with(&pair().open_hands)];
    let mut batch = Coalescer::default();
    for event in differ.scan(&board, true, Hush::default()) {
        batch.offer(event, 0);
    }
    let voice = Voice { board: "mesimon", needs_you: Sound::Glass, done: Sound::Tink, words: true };
    let mut posts = Vec::new();
    for now in [0, WINDOW_MS, 2 * WINDOW_MS] {
        if let Some(post) = batch.due(now, &voice, &|_| None) {
            posts.push((post.body, post.sound, post.needs_you));
        }
    }
    assert_eq!(
        posts,
        [
            ("needs you ∙ Pick a name".into(), Sound::Glass, true),
            ("needs you ∙ Pick a date".into(), Sound::Glass, true)
        ]
    );
    assert!(!batch.holding());
}

#[test]
#[ignore = "phase 1 contract"]
fn crowns_own_rules_disclose_several_persistent_hands() {
    let words = crate::mcp::PERSONS_STEPS;
    assert!(
        words.contains("Each hand stays until the person lowers it or this session withdraws it.")
    );
    assert!(words.contains("get_ticket lists this session's open hands."));
    assert!(!words.contains("One hand stands per ticket"));
    assert!(crate::mcp::CROWN_WAKES.ends_with(words));
}

/// Cut, a long reason's end would be lost with nobody told (T-2164).
#[test]
fn a_reason_is_kept_whole_or_refused_with_its_size() {
    let holds = crate::board::RAISE_REASON_MAX_BYTES;
    // The size is the kept words': what the board strips does not count.
    let most = format!("{}é", "a".repeat(holds - 2));
    let mut record = pair();
    let raised = Change::Raise {
        asker: A,
        conversation: "",
        fresh_id: "long",
        reason: &format!("\u{202e}{most} "),
    };
    assert!(change(&mut record, raised, 11000).is_ok());
    assert_eq!(record.open("long").unwrap().reason, most);
    let over = format!("{most}!");
    for event in [
        Change::Raise { asker: A, conversation: "", fresh_id: "unused", reason: &over },
        Change::Replace { asker: A, id: "h1", reason: &over },
    ] {
        let mut record = pair();
        let refused = change(&mut record, event, 11000);
        assert_eq!(refused, Err(Refusal::LongReason { bytes: holds + 1 }));
        assert_eq!(record, pair());
    }
}

/// A crown-routed hand's mark says where its words go on, and is known as the
/// whole call's and no other's.
#[test]
fn a_mark_says_where_its_words_go_on() {
    use crate::board::{mark_is_of, mark_reason, RAISE_REASON_MAX_BYTES};
    assert_eq!(mark_reason("Which key?"), "Which key?");
    assert!(mark_is_of("Which  key?", "Which key?"));
    assert!(!mark_is_of("Which…", "Which key?"), "an agent's own ellipsis");
    for whole in ["word ".repeat(200), "é".repeat(300), "a  b  c   ".repeat(60)] {
        let mark = mark_reason(whole.trim());
        assert!(mark.ends_with('…') && mark.len() <= RAISE_REASON_MAX_BYTES, "{mark}");
        assert!(mark_is_of(&mark, &whole));
        assert!(!mark_is_of(&mark, &whole.replacen(['w', 'é', 'a'], "z", 1)));
    }
}

#[test]
#[ignore = "phase 1 contract"]
fn a_blank_raise_and_a_blank_edit_leave_the_entire_record_intact() {
    let mut record = pair();
    for event in [
        Change::Raise { asker: A, conversation: "", fresh_id: "unused", reason: " \u{7} " },
        Change::Replace { asker: A, id: "h1", reason: "\u{7}" },
    ] {
        assert_eq!(change(&mut record, event, 11000), Err(Refusal::EmptyReason));
        assert_eq!(record, pair());
    }
}

#[test]
#[ignore = "phase 1 contract"]
fn selected_hand_command_has_its_own_owner_only_ticket_authorization() {
    use crate::{authorize, command::Command, Action, Decision, Principal, Resource};
    let ticket = ulid::Ulid::from(1u128);
    let wire = json!({"cmd":"lower_hand_by_id","ticket":ticket,"hand":"h2"});
    let command: Command = serde_json::from_value(wire.clone()).expect("selected-hand command");
    assert_eq!(serde_json::to_value(&command).unwrap(), wire);
    let meta = command.meta();
    assert_eq!(meta.subject, Some(ticket));
    assert_eq!(format!("{:?}", meta.action), "LowerHand");
    let paired = Principal::Paired { device: "owner-device".into(), grant: "owner-grant".into() };
    let target = Resource::Ticket { id: ticket };
    for owner in [&Principal::Local, &paired] {
        assert_eq!(authorize(owner, &meta.action, &target), Decision::Allow);
        for other in
            [Resource::Board, Resource::Session { id: A }, Resource::Column { name: "TODO".into() }]
        {
            assert!(authorize(owner, &meta.action, &other).denied());
        }
    }
    for other in [
        Principal::Agent { session: A },
        Principal::Remote { member: "member".into() },
        Principal::Automation { rule: "rule".into() },
        Principal::Peer { board: "peer".into() },
    ] {
        assert!(authorize(&other, &meta.action, &target).denied());
    }
    assert!(authorize(&paired, &Action::Mutate, &target).denied());
}

#[test]
#[ignore = "phase 1 contract"]
fn phone_wire_names_the_selected_hand_and_grants_no_raise_or_edit() {
    use crate::mesophon::Request;
    let wire = json!({"op":"lower_hand_by_id","ticket":"t","hand":"h2"});
    let request: Request = serde_json::from_value(wire.clone()).expect("selected phone hand");
    assert_eq!(serde_json::to_value(request).unwrap(), wire);
    for bad in [
        json!({"op":"raise_hand","ticket":"t","reason":"New?"}),
        json!({"op":"raise_hand","ticket":"t","id":"h2","reason":"Changed?"}),
        json!({"op":"lower_hand_by_id","ticket":"t","hand":"h2","reason":"Changed?"}),
        json!({"op":"lower_hand_by_id","ticket":"t","hand":"h2","by":"local"}),
    ] {
        assert!(serde_json::from_value::<Request>(bad.clone()).is_err(), "{bad}");
    }
}

#[path = "cold_read.rs"]
mod cold_read;
