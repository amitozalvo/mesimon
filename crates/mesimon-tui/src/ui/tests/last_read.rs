use super::*;

#[test]
fn after_switching_sessions_x_lowers_a_visibly_selected_hand() {
    let ticket = ulid_n(5);
    let mut b = board(2, false);
    // The first conversation is still on the rail after its agent exited.
    b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().state =
        SessionState::Exited { reason: ExitReason::Killed };
    b.sessions.push(session(52, ticket, SessionKind::Claude, SessionState::Running));
    b.ticket_mut(ticket).unwrap().open_hands[1].by = format!("agent:{}", uuid_n(52));
    let mut app = app_graphite(b);
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    press(&mut app, ' ');
    select_open_hand(&mut app, "h2");
    assert_eq!(marked_rail_reason(&cells(&app, 120, 30)).as_deref(), Some("Which width?"));
    press(&mut app, 'k');
    let before_x = cells(&app, 120, 30);
    assert!(lines_of(&before_x).last().unwrap().contains("enter answer"));
    lower_from_sheet(&mut app);
    let closed = &app.board.ticket(ticket).unwrap().closed_hands;
    assert_eq!(closed.len(), 1);
    assert_eq!(marked_rail_reason(&before_x).as_deref(), Some("Keep the accent?"));
    assert_eq!(closed[0].hand.id, "h1");
}

#[test]
fn cycling_hands_in_a_long_conversation_shows_the_selected_question() {
    let mut b = board(2, false);
    let mut rows = Vec::new();
    for (id, minute, reason) in [("one", "00", "Keep the accent?"), ("two", "01", "Which width?")] {
        rows.push(json!({
            "uuid": id, "type": "assistant", "timestamp": format!("2024-11-07T10:{minute}:00Z"),
            "message": {"role": "assistant", "content": [{
                "type": "tool_use", "id": id, "name": "mcp__mesimon__raise_hand",
                "input": {"reason": reason}
            }]}
        }));
    }
    for n in 0..12 {
        rows.push(json!({
            "uuid": format!("prompt-{n}"), "type": "user",
            "timestamp": format!("2024-11-07T10:02:{n:02}Z"),
            "message": {"role": "user", "content": format!("Review proof {n}.")}
        }));
    }
    let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
    let path = write_transcript("last-read-conversation", &text);
    b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().transcript_path =
        Some(path.to_string_lossy().into_owned());
    let mut app = app_graphite(b);
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    press(&mut app, ' ');
    app.poll_page_transcript();
    app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
    render(&app, 120, 30);
    select_open_hand(&mut app, "h2");
    let shown = cells(&app, 120, 30);
    let frame = lines_of(&shown);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    assert_eq!(app.selected_hand(ulid_n(5)), Some("h2"));
    assert!(wide_preview(&app, 30)
        .windows(2)
        .any(|p| p[0].contains("raised a hand") && p[1].contains("Which width?")));
    assert_eq!(marked_rail_reason(&shown).as_deref(), Some("Which width?"), "{}", frame.join("\n"));
}

#[test]
fn an_empty_session_rail_shows_the_open_hand_after_earlier_closures() {
    let ticket = ulid_n(5);
    let mut b = board(1, false);
    b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().state =
        SessionState::Exited { reason: ExitReason::Dismissed };
    let t = b.ticket_mut(ticket).unwrap();
    let original = t.open_hands[0].clone();
    for n in 1..=5 {
        let at_ms = original.at_ms + n * 60_000;
        t.closed_hands.push(mesimon_core::person_hand::ClosedHand {
            hand: mesimon_core::person_hand::OpenHand {
                details: Default::default(),
                id: format!("proof-{n}"),
                at_ms,
                by: original.by.clone(),
                reason: format!("Keep illustration {n}?"),
            },
            closed_by: "local".into(),
            closed_ms: at_ms + 10_000,
        });
    }
    t.open_hands[0].at_ms = original.at_ms + 6 * 60_000;
    t.open_hands[0].reason = "Release the remaining illustration?".into();
    let mut app = app_graphite(b);
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    press(&mut app, ' ');
    select_hand_from_top(&mut app, 0);
    let shown = cells(&app, 120, 24);
    assert!(lines_of(&shown).last().unwrap().contains("enter answer"));
    assert!(wide_preview(&app, 24).join("\n").contains("Release the remaining illustration?"));
    assert!(marked_rail_reason(&shown).unwrap().starts_with("Release the remaining"));
}
