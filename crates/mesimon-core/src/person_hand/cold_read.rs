use super::*;
use crate::notify::{Coalescer, Differ, Hush, Sound, Voice, WINDOW_MS};

fn banners(tickets: Vec<crate::board::Ticket>) -> Vec<String> {
    let mut board = crate::board::Board::with_default_columns();
    let mut differ = Differ::default();
    differ.scan(&board, true, Hush::default());
    board.tickets = tickets;
    let mut batch = Coalescer::default();
    for event in differ.scan(&board, true, Hush::default()) {
        batch.offer(event, 0);
    }
    let voice = Voice { board: "board", needs_you: Sound::Glass, done: Sound::Tink, words: true };
    [0, WINDOW_MS, WINDOW_MS * 2]
        .into_iter()
        .filter_map(|now| batch.due(now, &voice, &|_| None).map(|p| p.body))
        .collect()
}

#[test]
fn two_askers_using_the_same_words_each_get_a_banner() {
    let alice = hand("first", "Ready?", 1000);
    let mut bob = hand("second", "Ready?", 1000);
    bob.by = format!("agent:{B}");
    assert_eq!(
        banners(vec![ticket_with(&[alice, bob])]),
        ["needs you ∙ Ready?", "needs you ∙ Ready?"]
    );
}

#[test]
fn two_tickets_opening_hands_in_one_scan_each_keep_their_words() {
    let first = ticket_with(&[hand("a", "When?", 1000)]);
    let mut second = ticket_with(&[hand("b", "Where?", 1000)]);
    second.id = ulid::Ulid(2);
    second.short_key = "T-2".into();
    let mut bodies = banners(vec![first, second]);
    bodies.sort();
    assert_eq!(bodies, ["needs you ∙ When?", "needs you ∙ Where?"]);
}

#[test]
fn tool_catalog_uses_the_plain_apostrophe_on_the_wire() {
    for tool in crate::mcp::tools() {
        assert!(!tool.to_string().contains('’'), "{}", tool["name"]);
    }
}

#[test]
fn changing_only_case_opens_a_second_hand() {
    let mut record = pair();
    assert_eq!(
        change(
            &mut record,
            Change::Raise { asker: A, fresh_id: "h3", reason: "Pick a NAME" },
            3000
        ),
        Ok(Outcome::Added)
    );
    assert_eq!(record.open_hands[2], hand("h3", "Pick a NAME", 3000));
}

#[test]
fn a_replay_before_the_original_clock_has_zero_age() {
    let mut record = pair();
    assert_eq!(
        change(
            &mut record,
            Change::Raise { asker: A, fresh_id: "unused", reason: "Pick a date" },
            1
        ),
        Ok(Outcome::AlreadyOpen { id: "h2".into(), age_secs: 0 })
    );
}

#[test]
fn the_same_hand_can_keep_its_own_words_and_take_a_different_askers_words() {
    let mut record = pair();
    record.open_hands[1].by = format!("agent:{B}");
    for text in ["Pick a name", "Pick a date"] {
        assert_eq!(
            change(&mut record, Change::Replace { asker: A, id: "h1", reason: text }, 3000),
            Ok(Outcome::Replaced)
        );
    }
    assert_eq!(record.open_hands[0], hand("h1", "Pick a date", 1000));
}

#[test]
fn parsing_keeps_the_specific_edit_and_withdrawal_ids() {
    use crate::mcp::{parse_tool_call, ToolCall};
    assert!(matches!(
        parse_tool_call("raise_hand", &json!({"id":"h2", "reason":"Later?"})),
        Ok(ToolCall::ReplaceHand { id, reason }) if id == "h2" && reason == "Later?"
    ));
    assert!(matches!(
        parse_tool_call("lower_hand", &json!({"id":"h2"})),
        Ok(ToolCall::LowerHand { id }) if id == "h2"
    ));
}

#[test]
fn the_notification_words_preference_also_applies_beside_a_finished_turn() {
    use crate::notify::Event;
    let mut batch = Coalescer::default();
    batch.offer(Event::raised(ulid::Ulid(1), "T-1", "Which date?"), 0);
    batch.offer(Event::turn_done(ulid::Ulid(2), "T-2"), 0);
    let voice = Voice { board: "board", needs_you: Sound::Glass, done: Sound::Tink, words: false };
    assert!(!batch.due(0, &voice, &|_| None).unwrap().body.contains("Which date?"));
}

#[test]
#[ignore = "Should a quiet snooze return reannounce the same open hand?"]
fn dispute_a_snooze_return_is_not_a_second_opening_of_the_same_id() {
    let mut b = crate::board::Board::with_default_columns();
    let mut differ = Differ::default();
    differ.scan(&b, true, Hush::default());
    b.tickets.push(ticket_with(&[hand("h1", "Where?", 1000)]));
    assert_eq!(differ.scan(&b, true, Hush::default()).len(), 1);
    b.tickets[0].archived = Some(serde_json::from_value(json!({"at":"@2", "until":"@3"})).unwrap());
    differ.scan(&b, true, Hush::default());
    b.tickets[0].archived = None;
    assert!(differ.scan(&b, true, Hush::default()).is_empty());
}

#[test]
#[ignore = "Should an explicitly null edit id be rejected like other non-string ids?"]
fn dispute_a_null_edit_id_cannot_turn_an_edit_into_an_append() {
    assert!(
        crate::mcp::parse_tool_call("raise_hand", &json!({"id":null,"reason":"Later?"})).is_err()
    );
}
