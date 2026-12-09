//! T-1837: a raised hand's preview draws on the frame the cursor lands on
//! it. Production always holds the board's tmux socket (`lib.rs`), so these
//! tests set one: without it `live_pending` never waited and the blank
//! frames it held stayed out of every test.
use super::*;
use crate::app::RailRow;
use std::path::PathBuf;

const ASK: &str = "Approve the schema cutover?";

/// Session 51 raised `ASK` on T-5, with a conversation before it and a
/// few things said after it.
fn asked_board(name: &str) -> (Board, PathBuf) {
    let mut b = board(1, false);
    b.ticket_mut(ulid_n(5)).unwrap().open_hands[0].reason = ASK.into();
    let mut rows: Vec<_> = (0..12)
        .map(|n| {
            json!({
                "uuid": format!("before-{n}"), "type": "user",
                "timestamp": format!("2024-11-07T09:50:{n:02}Z"),
                "message": {"role": "user", "content": format!("Earlier step {n}.")}
            })
        })
        .collect();
    rows.push(json!({
        "uuid": "one", "type": "assistant", "timestamp": "2024-11-07T10:00:00Z",
        "message": {"role": "assistant", "content": [{
            "type": "tool_use", "id": "one", "name": "mcp__mesimon__raise_hand",
            "input": {"reason": ASK}
        }]}
    }));
    for n in 0..16 {
        rows.push(json!({
            "uuid": format!("prompt-{n}"), "type": "user",
            "timestamp": format!("2024-11-07T10:02:{n:02}Z"),
            "message": {"role": "user", "content": format!("Review proof {n}.")}
        }));
    }
    let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
    let path = write_transcript(name, &text);
    b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().transcript_path =
        Some(path.to_string_lossy().into_owned());
    (b, path)
}

fn with_socket(b: Board) -> App {
    let mut app = app_graphite(b);
    app.tmux_sock = Some(PathBuf::from("/nonexistent/mesimon-t1837/tmux.sock"));
    app
}

/// The zone's rows, the rail cut off (it names the reason too).
fn zone(app: &App) -> String {
    wide_preview(app, 30).join("\n")
}

/// Cause 1 (fix A): stepping onto a hand parks the live window; the zone
/// must not then wait out `live::GRACE` for a window nobody will start.
#[test]
fn up_onto_a_live_agents_hand_draws_it_on_the_next_frame() {
    let (b, path) = asked_board("t1837-live-hand");
    let mut app = with_socket(b);
    hand_rail::open_ticket(&mut app);
    select_first_session(&mut app);
    app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
    let _ = cells(&app, 120, 30);
    select_open_hand(&mut app, "h1");
    app.pump().unwrap();
    assert!(app.live.is_none(), "the hand row parks the window");
    let shown = zone(&app);
    assert!(
        shown.contains("raised a hand") && shown.contains(ASK),
        "the hand draws without waiting out live::GRACE:\n{shown}"
    );
    // The session row still holds the zone for its own window's first
    // capture (T-1156): that wait is the session's, not the hand's.
    let session = app.board.sessions.iter().find(|s| s.id == uuid_n(51)).unwrap().clone();
    assert!(!app.live_pending(&session), "a hand row waits for no window");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// The row the zone draws the hand's head on.
fn head_row(app: &App) -> Option<usize> {
    wide_preview(app, 30).iter().position(|l| l.contains("raised a hand"))
}

/// Fix B: the crown's acts' first read holds a conversation back on a cold
/// open. The hand row draws its hand from the board meanwhile, never a
/// blank zone, and the conversation fills in around it on the same row.
#[test]
fn a_hand_draws_while_its_conversation_is_held_back() {
    let (b, path) = asked_board("t1837-acts-pending");
    let mut app = with_socket(b);
    let acts = app.crown_acts.pending_read();
    hand_rail::open_ticket(&mut app);
    select_open_hand(&mut app, "h1");
    assert!(app.page_transcripts.is_empty(), "the conversation waits for the acts");
    let shown = zone(&app);
    assert!(
        shown.contains("raised a hand") && shown.contains(ASK),
        "the hand draws before its conversation:\n{shown}"
    );
    let before = head_row(&app).expect("a head");
    acts.send(((1, 1), Vec::new())).unwrap();
    app.poll_page_transcript();
    assert!(app.page_transcripts.contains_key(&uuid_n(51)), "the conversation is held");
    let after = zone(&app);
    assert!(after.contains("Earlier step 11."), "the conversation fills in:\n{after}");
    assert_eq!(head_row(&app), Some(before), "the hand keeps its row:\n{after}");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// Fix B: a cold transcript is read off the UI thread. The hand's asker
/// is a second session, so the page has not read its file before the step;
/// until the read lands the hand stands alone, on the row the conversation
/// then keeps it on.
#[test]
fn a_cold_transcript_opens_off_the_ui_thread_around_its_hand() {
    let (mut b, path) = asked_board("t1837-cold-open");
    let first = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    let file = first.transcript_path.take();
    let mut other = session(
        52,
        ulid_n(5),
        SessionKind::Claude,
        SessionState::Exited { reason: ExitReason::Killed },
    );
    other.transcript_path = file;
    b.sessions.push(other);
    b.ticket_mut(ulid_n(5)).unwrap().open_hands[0].by = format!("agent:{}", uuid_n(52));
    let mut app = with_socket(b);
    // The read never lands inside the poll that starts it.
    app.page_open_wait = std::time::Duration::ZERO;
    hand_rail::open_ticket(&mut app);
    // Up onto the hand, as the person steps, with no poll after it.
    while !matches!(app.rail_row(), Some(RailRow::Hand(0))) {
        app.handle_key(KeyCode::Up, KeyModifiers::NONE).unwrap();
    }
    assert!(!app.page_transcript_opening(uuid_n(52)), "nothing asked of it yet");
    // The frame before any poll: never asked, the hand draws.
    let shown = zone(&app);
    assert!(shown.contains(ASK), "the hand draws before its file is read:\n{shown}");
    let before = head_row(&app).expect("a head");
    app.poll_page_transcript();
    assert!(app.page_transcript_opening(uuid_n(52)), "read on a thread of its own");
    assert!(!app.page_transcripts.contains_key(&uuid_n(52)));
    let shown = zone(&app);
    assert!(shown.contains(ASK), "the hand draws while its file is read:\n{shown}");
    assert_eq!(head_row(&app), Some(before));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !app.page_transcripts.contains_key(&uuid_n(52)) {
        assert!(std::time::Instant::now() < deadline, "the opening never landed");
        std::thread::sleep(std::time::Duration::from_millis(2));
        app.poll_page_transcript();
    }
    let after = zone(&app);
    assert!(after.contains("Earlier step 11."), "the conversation fills in:\n{after}");
    assert_eq!(head_row(&app), Some(before), "the hand keeps its row:\n{after}");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}
