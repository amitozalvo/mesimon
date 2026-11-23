use super::*;

fn page(b: Board) -> App {
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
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
    let frame = render(&page(b), 120, 30).join("\n");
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
    press(&mut app, ';');
    assert!(matches!(app.screen, Screen::Ticket { rail_idx: 1, .. }));
    assert!(render(&app, 120, 30).join("\n").contains("Which width?"));
}

#[test]
fn lowering_the_selected_hand_shows_the_next_askers_conversation() {
    let mut app = page(two_conversations());
    press(&mut app, 'X');
    assert_eq!(app.selected_hand(ulid_n(5)), Some("h2"));
    assert!(render(&app, 120, 30).join("\n").contains("Which width?"));
}

#[test]
fn the_delete_chord_footer_offers_only_keys_that_work_in_the_chord() {
    let mut app = page(board(2, false));
    press(&mut app, 'd');
    assert_eq!(app.scope(), mesimon_core::keymap::Scope::DeleteChord);
    let lines = render(&app, 120, 30);
    let footer = lines.last().unwrap();
    assert!(!footer.contains("X lower hand") && !footer.contains("; next hand"), "{footer}");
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
    press(&mut app, ';');
    let selected = app.selected_hand(ulid_n(5));
    assert!(
        !footer.contains("; next hand") || selected == Some("h2"),
        "the footer offered a key that left {selected:?} selected: {footer}"
    );
}

fn conversation_with_hand(
    name: &str,
    rows: &[serde_json::Value],
    at_ms: u64,
    reason: &str,
) -> String {
    let mut b = fixture(false);
    b.ticket_mut(ulid_n(3)).unwrap().open_hands = vec![mesimon_core::person_hand::OpenHand {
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
    app.poll_page_transcript();
    let frame = render(&app, 120, 40).join("\n");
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
    let frame = render(&page(b), 120, 30).join("\n");
    assert!(frame.contains("X lower hand"));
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
    press(&mut app, ';');
    assert_eq!(app.selected_hand(ulid_n(5)), Some("h2"));
    let frame = render(&app, 120, 30).join("\n");
    assert!(frame.contains("Which width?"), "{frame}");
}

#[test]
fn narrow_frame_keeps_the_existing_rename_and_delete_keys() {
    let mut app = page(board(3, false));
    press(&mut app, ';');
    let rows = render(&app, 80, 24);
    let original = include_str!("../../../testdata/golden/person_hands/ticket_three_80x24.txt");
    assert_eq!(rows[..23].join("\n"), original.lines().take(23).collect::<Vec<_>>().join("\n"));
    let footer = rows[23].split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(footer, "; next hand ∙ X lower hand ∙ enter focus ∙ r rename ∙ d delete ? keys");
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
