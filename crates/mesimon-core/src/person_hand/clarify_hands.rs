//! T-1633: a hand of words alone the person asked its agent about. The
//! question back gives the hand to its agent (`waiting`, needing no one);
//! the agent's next raise in that conversation renews it under its id.
use super::*;

const A: Uuid = Uuid::from_u128(1);
const AUTHOR: &str = "agent:00000000-0000-0000-0000-000000000001";

fn hand(id: &str, reason: &str, at_ms: u64, status: &str) -> OpenHand {
    OpenHand {
        id: id.into(),
        by: AUTHOR.into(),
        at_ms,
        reason: reason.into(),
        details: AskState {
            conversation: "c1".into(),
            status: status.into(),
            revision: if status.is_empty() { 0 } else { 1 },
            responses: if status == "waiting" {
                vec![HandResponse {
                    paired: None,
                    assistant: None,
                    kind: "clarify".into(),
                    text: "Which warehouse?".into(),
                    revision: 0,
                    operation: Uuid::nil(),
                    recipient: None,
                    position: 0,
                    queued_ms: at_ms + 5,
                    frame: None,
                    pane: None,
                    note: None,
                    wire_key: None,
                    sent_ms: None,
                }]
            } else {
                Vec::new()
            },
            ..Default::default()
        },
    }
}

fn hands(list: Vec<OpenHand>) -> PersonHands {
    PersonHands { open_hands: list, closed_hands: vec![] }
}

fn raise<'a>(conversation: &'a str, reason: &'a str) -> Change<'a> {
    Change::Raise { asker: A, conversation, fresh_id: "fresh", reason }
}

#[test]
fn a_hand_asked_about_needs_no_one_until_it_is_raised_again() {
    for (status, needs) in [
        ("", true),
        ("open", true),
        ("queued", false),
        ("sending", false),
        ("waiting", false),
        ("delivery_unknown", false),
        ("asker_unavailable", true),
    ] {
        assert_eq!(hand("h", "Ship?", 1, status).needs_person(), needs, "{status:?}");
    }
}

#[test]
fn the_same_words_raised_again_renew_the_waiting_hand_as_the_latest() {
    let mut record =
        hands(vec![hand("h1", "Ship?", 1000, "waiting"), hand("h2", "Other?", 2000, "")]);
    assert_eq!(
        change(&mut record, raise("c1", "Ship?"), 9000),
        Ok(Outcome::Renewed { id: "h1".into() })
    );
    let last = record.open_hands.last().unwrap();
    assert_eq!((last.id.as_str(), last.status.as_str(), last.revision), ("h1", "", 2));
    assert_eq!(last.at_ms, 9000, "the latest raise");
    assert_eq!(last.history.len(), 1, "what the person saw is an earlier occurrence");
    assert_eq!(last.history[0].revision, 0, "the revision the question back answered");
    assert!(last.needs_person());
}

#[test]
fn new_words_in_the_same_conversation_renew_it_and_elsewhere_open_a_new_hand() {
    let mut record = hands(vec![hand("h1", "Ship?", 1000, "waiting")]);
    assert_eq!(
        change(&mut record, raise("c1", "Ship to the north warehouse?"), 9000),
        Ok(Outcome::Renewed { id: "h1".into() })
    );
    assert_eq!(record.open_hands[0].reason, "Ship to the north warehouse?");
    // Another conversation, or one unknown, never takes it.
    let mut record = hands(vec![hand("h1", "Ship?", 1000, "waiting")]);
    assert_eq!(change(&mut record, raise("c2", "Other?"), 9000), Ok(Outcome::Added));
    assert_eq!(change(&mut record, raise("", "Third?"), 9000), Ok(Outcome::Added));
    assert!(record.open_hands[0].waiting());
}

#[test]
fn an_open_hand_with_the_same_words_is_that_hand_not_a_renewal() {
    let mut record =
        hands(vec![hand("h1", "Ship?", 1000, ""), hand("h2", "Other?", 2000, "waiting")]);
    assert_eq!(
        change(&mut record, raise("c1", "Ship?"), 9000),
        Ok(Outcome::AlreadyOpen { id: "h1".into(), age_secs: 8 })
    );
    assert!(record.open_hands[1].waiting(), "the waiting one is untouched");
}

#[test]
fn of_two_waiting_the_one_asked_about_last_renews() {
    let mut late = hand("h2", "Two?", 1000, "waiting");
    late.details.responses[0].queued_ms = 8000;
    let mut record = hands(vec![hand("h1", "One?", 2000, "waiting"), late]);
    assert_eq!(
        change(&mut record, raise("c1", "New?"), 9000),
        Ok(Outcome::Renewed { id: "h2".into() })
    );
}

#[test]
fn raising_by_id_renews_a_waiting_hand_and_replaces_an_open_one() {
    let mut record =
        hands(vec![hand("h1", "Ship?", 1000, "waiting"), hand("h2", "Other?", 2000, "")]);
    let by_id = Change::Replace { asker: A, id: "h1", reason: "Ship north?" };
    assert_eq!(change(&mut record, by_id, 9000), Ok(Outcome::Renewed { id: "h1".into() }));
    assert_eq!(record.open_hands.last().unwrap().id, "h1");
    let by_id = Change::Replace { asker: A, id: "h2", reason: "Other, again?" };
    assert_eq!(change(&mut record, by_id, 9000), Ok(Outcome::Replaced));
}

#[test]
fn a_renewal_past_nine_waiting_on_the_person_is_refused() {
    let mut list: Vec<OpenHand> =
        (0..MAX_OPEN).map(|i| hand(&format!("o{i}"), &format!("Q{i}?"), i as u64, "")).collect();
    list.push(hand("w", "Ship?", 100, "waiting"));
    let mut record = hands(list);
    let before = record.clone();
    assert!(matches!(change(&mut record, raise("c1", "Ship?"), 9000), Err(Refusal::Full { .. })));
    assert_eq!(record, before, "a refusal leaves the record");
}

#[test]
fn the_askers_own_read_says_a_hand_waits_on_it() {
    let record = hands(vec![hand("h1", "Ship?", 1000, "waiting"), hand("h2", "Other?", 2000, "")]);
    let read = for_asker(&record, A, 5000);
    assert_eq!(read[0]["status"], "waiting");
    assert!(read[1].get("status").is_none(), "an ordinary open hand reads as before: {}", read[1]);
}
