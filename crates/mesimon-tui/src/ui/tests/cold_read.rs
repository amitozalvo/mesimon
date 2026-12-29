use super::*;

fn page(b: Board) -> App {
    let mut app = app_graphite(b);
    hand_rail::open_ticket(&mut app);
    app
}

#[test]
fn cursor_reason_reserves_the_additional_count_when_wrapping() {
    let mut b = board(3, false);
    b.ticket_mut(ulid_n(5)).unwrap().open_hands[0].reason = vec!["w".repeat(40); 9].join(" ");
    let mut app = app_graphite(b);
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    let lines = render(&app, 80, 30);
    let cursor = lines.iter().position(|l| l.starts_with(" ! ")).expect("cursor reason");
    let title = lines.iter().position(|l| l.contains("T-5 Grapheme")).expect("cursor title");
    assert!(lines[cursor..title].join("\n").contains(" +2"), "{lines:?}");
}

#[test]
fn closing_the_first_of_two_simultaneous_hands_keeps_its_row_first() {
    let mut b = board(2, false);
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    let older = t.open_hands.remove(0);
    t.open_hands[0].at_ms = older.at_ms;
    t.closed_hands.push(mesimon_core::person_hand::ClosedHand {
        hand: older,
        closed_by: "local".into(),
        closed_ms: 1730973780000,
    });
    let frame = wide_preview(&page(b), 30).join("\n");
    let first = frame.find("Keep the accent?").unwrap();
    let second = frame.find("Which width?").unwrap();
    assert!(first < second, "{frame}");
}

fn two_conversations() -> Board {
    let mut b = board(2, false);
    let ticket = ulid_n(5);
    b.sessions.push(session(
        52,
        ticket,
        SessionKind::Codex,
        SessionState::Exited { reason: ExitReason::Crashed },
    ));
    b.ticket_mut(ticket).unwrap().open_hands[1].by = format!("agent:{}", uuid_n(52));
    b
}

#[test]
fn cycling_to_a_different_asker_shows_their_conversation() {
    let mut app = page(two_conversations());
    select_open_hand(&mut app, "h2");
    assert!(wide_preview(&app, 30).join("\n").contains("Which width?"));
}

#[test]
fn lowering_the_selected_hand_keeps_its_askers_conversation() {
    let mut app = page(two_conversations());
    select_open_hand(&mut app, "h1");
    render(&app, 120, 30);
    lower_from_sheet(&mut app);
    assert_eq!(app.open_hand_ids(ulid_n(5)), ["h2"]);
    let preview = wide_preview(&app, 30).join("\n");
    assert!(
        preview.contains("lowered by you") && preview.contains("Keep the accent?"),
        "{preview}"
    );
    assert!(!preview.contains("Which width?"), "{preview}");
}

#[test]
fn the_delete_chord_footer_offers_only_keys_that_work_in_the_chord() {
    let mut b = board(2, false);
    b.ticket_mut(ulid_n(5)).unwrap().notes.push(note_meta(99, "Proof", "local"));
    let mut app = page(b);
    let rail_idx = app.rail_rows(ulid_n(5)).len() - 1;
    app.screen = Screen::Ticket { ticket: ulid_n(5), rail_idx };
    press(&mut app, 'd');
    assert_eq!(app.scope(), mesimon_core::keymap::Scope::DeleteChord);
    let lines = render(&app, 120, 30);
    let footer = lines.last().unwrap();
    assert!(!offers_x(footer) && !footer.contains("; next hand"), "{footer}");
}

#[test]
fn the_merge_dialog_footer_only_offers_hand_keys_that_work() {
    let mut app = page(board(2, false));
    app.worktrees
        .push(mesimon_core::command::WorktreeItem { ticket: ulid_n(5), ..tagged_worktree() });
    press(&mut app, 'm');
    assert_eq!(app.scope(), mesimon_core::keymap::Scope::MergeChord);
    let rows = render(&app, 120, 30);
    let footer = rows.last().unwrap();
    assert!(!footer.contains("next hand") && !footer.contains("dismiss hand"), "{footer}");
}

fn conversation_with_hand(
    name: &str,
    rows: &[serde_json::Value],
    at_ms: u64,
    reason: &str,
) -> String {
    let mut b = fixture(false);
    b.ticket_mut(ulid_n(3)).unwrap().open_hands = vec![mesimon_core::person_hand::OpenHand {
        details: Default::default(),
        id: "h1".into(),
        by: format!("agent:{}", uuid_n(31)),
        at_ms,
        reason: reason.into(),
    }];
    let text = rows.iter().map(|r| format!("{r}\n")).collect::<String>();
    let path = write_transcript(name, &text);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    select_first_session(&mut app);
    let frame = wide_preview(&app, 40).join("\n");
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    frame
}

#[test]
fn board_hand_between_two_messages_stays_before_the_later_message_in_its_second() {
    let rows = [
        json!({"type":"user","uuid":"1","timestamp":"2024-11-07T10:00:00.100Z","message":{"role":"user","content":"Measure the label."}}),
        json!({"type":"assistant","uuid":"2","timestamp":"2024-11-07T10:00:00.700Z","message":{"role":"assistant","content":[{"type":"text","text":"Measured the label."}]}}),
    ];
    let frame = conversation_with_hand("cold-read-order", &rows, 1730973600300, "Pick the width?");
    let prompt = frame.find("Measure the label.").unwrap();
    let hand = frame.find("Pick the width?").unwrap();
    let reply = frame.find("Measured the label.").unwrap();
    assert!(prompt < hand && hand < reply, "{frame}");
}

#[test]
fn a_ticket_without_a_session_still_shows_the_hand_its_lower_key_targets() {
    let mut b = board(1, false);
    b.sessions.retain(|s| s.ticket != ulid_n(5));
    let mut app = page(b);
    select_hand_from_top(&mut app, 0);
    let frame = render(&app, 120, 30).join("\n");
    assert!(frame.contains("enter answer") && !offers_x(&frame), "{frame}");
    assert!(frame.contains("Keep the accent?"), "{frame}");
}

#[test]
fn an_older_native_call_does_not_claim_the_row_of_a_later_exact_match() {
    let call = |id: &str, at: &str, reason: &str| {
        json!({
            "type":"assistant","uuid":id,"timestamp":at,"message":{"role":"assistant","content":[
                {"type":"tool_use","id":id,"name":"mcp__mesimon__raise_hand","input":{"reason":reason}}
            ]}
        })
    };
    let rows = [
        call("old", "2024-11-07T10:00:00Z", "Earlier request?"),
        json!({"type":"user","uuid":"2","timestamp":"2024-11-07T10:00:30Z","message":{"role":"user","content":"Next item."}}),
        call("new", "2024-11-07T10:01:00Z", "New words?"),
    ];
    let frame = conversation_with_hand("cold-read-match", &rows, 1730973660000, "New words?");
    assert!(frame.contains("Earlier request?"), "{frame}");
    assert_eq!(frame.matches("New words?").count(), 1, "{frame}");
}

#[test]
fn cycling_to_a_dismissed_asker_shows_the_selected_words() {
    let mut b = two_conversations();
    b.sessions.iter_mut().find(|s| s.id == uuid_n(52)).unwrap().state =
        SessionState::Exited { reason: ExitReason::Dismissed };
    let mut app = page(b);
    select_open_hand(&mut app, "h2");
    let frame = render(&app, 120, 30).join("\n");
    assert!(frame.contains("Which width?"), "{frame}");
}

#[test]
fn narrow_hand_frame_keeps_rename_and_omits_delete() {
    let mut app = page(board(3, false));
    select_hand_from_top(&mut app, 1);
    let rows = render(&app, 80, 24);
    let footer = rows.last().unwrap();
    assert!(footer.contains("r rename") && !footer.contains("d delete"), "{footer}");
}

#[test]
fn a_hand_raised_before_the_first_recorded_message_is_still_on_the_page() {
    let rows = [json!({"type":"user","uuid":"1","timestamp":"2024-11-07T10:01:00Z",
                       "message":{"role":"user","content":"Next item."}})];
    let frame = conversation_with_hand("cold-read-first", &rows, 1730973600000, "Which day?");
    let words = frame.find("Next item.").expect("the transcript is displayed");
    assert!(frame[..words].contains("Which day?"), "{frame}");
}

#[path = "second_read.rs"]
mod second_read;

/// A long hand for the crown that came to the person: the ticket's mark keeps
/// its beginning, and the page draws the call's whole words, once (T-2164).
#[test]
fn a_long_crown_hand_reads_to_its_end_on_the_page() {
    let whole = format!("Starts here. {}Ends-here", "word ".repeat(110));
    let mark = mesimon_core::board::mark_reason(&whole);
    assert!(!mark.contains("Ends-here"));
    let rows = [json!({
        "type":"assistant","uuid":"1","timestamp":"2024-11-07T10:00:00Z","message":{
            "role":"assistant","content":[{"type":"tool_use","id":"1",
                "name":"mcp__mesimon__raise_hand","input":{"reason":whole}}]}
    })];
    let mut b = fixture(false);
    b.ticket_mut(ulid_n(3)).unwrap().raised = Some(mesimon_core::board::Raised {
        for_crown: true,
        at: "@1730973600".into(),
        by: format!("agent:{}", uuid_n(31)),
        reason: mark.clone(),
    });
    let path = write_transcript("cold-read-mark", &format!("{}\n", rows[0]));
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    select_first_session(&mut app);
    let marked = wide_preview(&app, 40).join("\n");
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    // The same words as a hand of the person's, where a board kept one so.
    let kept = conversation_with_hand("cold-read-whole", &rows, 1730973600000, &mark);
    for frame in [marked, kept] {
        assert_eq!(frame.matches("Starts here.").count(), 1, "{frame}");
        assert!(frame.contains("Ends-here"), "{frame}");
    }
}
