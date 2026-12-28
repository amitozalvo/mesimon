use super::*;
use crate::transcript::{PersonHand, Raise, Transcript};

#[test]
fn a_live_pane_without_a_native_transcript_shows_what_x_will_lower() {
    let mut app = page(board(3, false));
    app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
    select_hand_from_top(&mut app, 1);
    let frame = render(&app, 120, 30).join("\n");
    assert_eq!(app.selected_hand(ulid_n(5)), Some("h2"));
    assert!(frame.contains("enter answer") && !offers_x(&frame), "{frame}");
    assert!(frame.contains("Which width?"), "{frame}");
}

#[test]
fn a_dismissed_codex_ask_keeps_its_author_on_the_claude_rail() {
    let mut b = two_conversations();
    b.sessions.iter_mut().find(|s| s.id == uuid_n(52)).unwrap().state =
        SessionState::Exited { reason: ExitReason::Dismissed };
    let mut app = page(b);
    select_open_hand(&mut app, "h2");
    let rows = wide_preview(&app, 30);
    let words = rows.iter().position(|r| r.contains("Which width?")).unwrap();
    assert!(rows[words - 1].contains("codex raised a hand"), "{}", rows[words - 1]);
}

#[test]
fn selecting_the_ninth_hand_on_a_narrow_page_shows_its_words() {
    let mut b = board(1, false);
    let hands = &mut b.ticket_mut(ulid_n(5)).unwrap().open_hands;
    for i in 2..=9 {
        hands.push(mesimon_core::person_hand::OpenHand {
            details: Default::default(),
            id: format!("h{i}"),
            reason: format!("Question {i}?"),
            at_ms: hands[0].at_ms + i,
            by: hands[0].by.clone(),
        });
    }
    let mut app = page(b);
    select_hand_from_top(&mut app, 8);
    assert_eq!(app.selected_hand(ulid_n(5)), Some("h9"));
    let frame = render(&app, 80, 24).join("\n");
    assert!(frame.contains("Question 9?"), "{frame}");
}

#[test]
fn a_count_that_fits_on_a_second_cursor_line_keeps_the_full_first_line() {
    let mut b = board(3, false);
    let reason = "a".repeat(76);
    b.ticket_mut(ulid_n(5)).unwrap().open_hands[2].reason = reason.clone();
    let mut app = app_graphite(b);
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    let lines = render(&app, 80, 30);
    let row = lines.iter().position(|r| r.starts_with(" ! ")).unwrap();
    assert_eq!(lines[row].trim_end(), format!(" ! {reason}"));
    assert_eq!(lines[row + 1].trim(), "+2");
}

/// T-2142: the card and the cursor's hand row speak for the newest hand, and
/// for the next newest once that one is down. ` +N` counts the rest.
#[test]
fn the_board_shows_the_newest_hand_and_falls_back_as_hands_come_down() {
    let mut b = board(3, false);
    for (shown, older) in [
        ("Ship the change? +2", ["Which width?", "Keep the accent?"]),
        ("Which width? +1", ["Ship the change?", "Keep the accent?"]),
        ("Keep the accent?", ["Ship the change?", "Which width?"]),
    ] {
        let mut app = app_graphite(b.clone());
        app.cursor_col = 2;
        app.cursor_row = Some(0);
        let frame = render(&app, 120, 30).join("\n");
        assert!(frame.contains(&format!(" ! {shown}")), "{frame}");
        for words in older {
            assert!(!frame.contains(words), "{words}: {frame}");
        }
        b.ticket_mut(ulid_n(5)).unwrap().open_hands.pop();
    }
}

const SECOND: u64 = 1730973600000;

fn recorded_call(id: &str, millis: u64, reason: &str) -> serde_json::Value {
    json!({"type":"assistant","uuid":id,"timestamp":format!("2024-11-07T10:00:00.{millis:03}Z"),
           "message":{"role":"assistant","content":[{"type":"tool_use","id":id,
           "name":"mcp__mesimon__raise_hand","input":{"reason":reason}}]}})
}

fn personal(id: &str, millis: u64, reason: &str) -> PersonHand {
    PersonHand {
        waiting: false,
        id: id.into(),
        ms: SECOND + millis,
        reason: reason.into(),
        closed: None,
        typed: false,
        latest: None,
        parts: None,
    }
}

fn transcript(name: &str, records: &[serde_json::Value], hands: Vec<PersonHand>) -> Transcript {
    let mut b = fixture(false);
    let text: String = records.iter().map(|r| format!("{r}\n")).collect();
    let path = write_transcript(name, &text);
    attach_transcript(&mut b, &path);
    let rec = b.sessions.iter().find(|s| s.id == uuid_n(31)).unwrap();
    let doc = Transcript::open_with(rec, None, hands).unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    doc
}

#[test]
fn one_recorded_call_owns_at_most_one_of_two_nearby_hands() {
    let doc = transcript(
        "one-call-two-hands",
        &[recorded_call("a", 100, "Old?")],
        vec![personal("a", 100, "Edited?"), personal("b", 300, "Later?")],
    );
    let rows: Vec<_> = doc.messages().iter().map(|m| (doc.text(m), m.hand)).collect();
    assert_eq!(rows, [("Edited?", Some(Raise::Up)), ("Later?", Some(Raise::Board))]);
}

#[test]
fn terminal_pairs_the_reopened_id_with_its_exact_call_after_a_replay_and_edit() {
    let rows = [
        recorded_call("a", 100, "Name?"),
        recorded_call("replay", 600, "Name?"),
        recorded_call("b", 700, "Name?"),
    ];
    let mut first = personal("a", 100, "Name?");
    first.closed = Some("withdrawn by claude".into());
    let doc =
        transcript("reopen-after-replay", &rows, vec![first, personal("b", 700, "Revised name?")]);
    let actual: Vec<_> = doc
        .messages()
        .iter()
        .map(|m| (doc.person_hand(m).map(|h| h.id.as_str()), doc.text(m), m.hand))
        .collect();
    assert_eq!(
        actual,
        [
            (Some("a"), "Name?", Some(Raise::Down)),
            (None, "Name?", Some(Raise::Down)),
            (Some("b"), "Revised name?", Some(Raise::Up)),
        ]
    );
}

#[test]
fn two_hands_before_the_first_native_record_both_precede_its_message() {
    let prompt = json!({"type":"user","uuid":"first","timestamp":"2024-11-07T10:00:00.900Z",
        "message":{"role":"user","content":"Next"}});
    let doc = transcript(
        "first-record-zero",
        &[prompt],
        vec![personal("a", 100, "One?"), personal("b", 200, "Two?")],
    );
    let rows: Vec<_> = doc.messages().iter().map(|m| doc.text(m)).collect();
    assert_eq!(rows, ["One?", "Two?", "Next"]);
}

#[test]
fn an_unattributed_legacy_hand_above_an_empty_seat_has_no_invented_asker() {
    let mut b = board(1, false);
    let t = ulid_n(5);
    b.sessions.retain(|s| s.ticket != t);
    let h = &mut b.ticket_mut(t).unwrap().open_hands[0];
    h.by.clear();
    h.id = "legacy".into();
    let frame = wide_preview(&page(b), 30);
    let words = frame.iter().position(|r| r.contains("Keep the accent?")).unwrap();
    let header = &frame[words - 1];
    assert!(!["claude", "codex", "agy"].iter().any(|name| header.contains(name)), "{header}");
}

#[test]
fn a_legacy_hand_keeps_its_equal_time_position_on_the_terminal() {
    let mut b = board(2, false);
    let t = ulid_n(5);
    let hands = &mut b.ticket_mut(t).unwrap().open_hands;
    hands[0].id = "legacy".into();
    hands[1].id = "01ARZ3NDEKTSV4RRFFQ69G5FAV".into();
    hands[1].at_ms = hands[0].at_ms;
    let frame = wide_preview(&page(b), 30);
    let old = frame.iter().position(|r| r.contains("Keep the accent?")).unwrap();
    let new = frame.iter().position(|r| r.contains("Which width?")).unwrap();
    assert!(old < new, "legacy row {old}, newer native row {new}");
}

#[test]
fn an_off_rail_ask_cannot_take_a_different_askers_native_call() {
    let mut b = fixture(false);
    let t = ulid_n(3);
    let dismissed = uuid_n(77);
    b.sessions.push(session(
        77,
        t,
        SessionKind::Codex,
        SessionState::Exited { reason: ExitReason::Dismissed },
    ));
    b.ticket_mut(t).unwrap().open_hands = vec![mesimon_core::person_hand::OpenHand {
        details: Default::default(),
        id: "off".into(),
        by: format!("agent:{dismissed}"),
        at_ms: SECOND + 100,
        reason: "Codex question?".into(),
    }];
    let recorded = recorded_call("on-rail", 100, "Earlier Claude question?");
    let path = write_transcript("off-rail-call", &format!("{recorded}\n"));
    attach_transcript(&mut b, &path);
    let rec = b.sessions.iter().find(|s| s.id == uuid_n(31)).unwrap();
    let doc = Transcript::open_with(rec, None, crate::transcript::hands_for(&b, rec)).unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    let rows: Vec<_> = doc.messages().iter().map(|m| (doc.text(m), m.hand)).collect();
    assert_eq!(
        rows,
        [("Earlier Claude question?", Some(Raise::Down)), ("Codex question?", Some(Raise::Board))]
    );
}

#[test]
fn a_constant_recording_clock_offset_keeps_withdraw_then_reraise_in_order() {
    // Both native records precede the corresponding writer stamps by 140 ms.
    // The first hand is withdrawn between raises. Only the second is open.
    let records = [recorded_call("a", 100, "Name?"), recorded_call("b", 250, "Name?")];
    let mut old = personal("a", 240, "Name?");
    old.closed = Some("withdrawn by claude".into());
    let doc =
        transcript("two-calls-clock-offset", &records, vec![old, personal("b", 390, "Name?")]);
    let rows: Vec<_> = doc
        .messages()
        .iter()
        .map(|m| (doc.person_hand(m).map(|h| h.id.as_str()), m.hand))
        .collect();
    assert_eq!(rows, [(Some("a"), Some(Raise::Down)), (Some("b"), Some(Raise::Up))]);
}

#[path = "third_read.rs"]
mod third_read;
