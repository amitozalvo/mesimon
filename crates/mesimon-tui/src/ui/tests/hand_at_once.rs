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
    asked_board_with(name, 12, ASK)
}

/// As `asked_board`, `earlier` records before the raise of `reason`.
fn asked_board_with(name: &str, earlier: usize, reason: &str) -> (Board, PathBuf) {
    let mut b = board(1, false);
    b.ticket_mut(ulid_n(5)).unwrap().open_hands[0].reason = reason.into();
    let mut rows: Vec<_> = (0..earlier)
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
            "input": {"reason": reason}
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

/// Fix B and the review's second finding: the crown's acts' first read
/// holds a session row's conversation back, never a hand row's. The hand
/// is pinned where it reads, so acts landing around it move nothing.
#[test]
fn a_hand_row_does_not_wait_for_the_crowns_acts() {
    let (b, path) = asked_board("t1837-acts-pending");
    let mut app = with_socket(b);
    let acts = app.crown_acts.pending_read();
    hand_rail::open_ticket(&mut app);
    select_open_hand(&mut app, "h1");
    app.poll_page_transcript();
    assert!(app.page_transcripts.contains_key(&uuid_n(51)), "the hand row reads at once");
    let shown = zone(&app);
    assert!(shown.contains(ASK) && shown.contains("Earlier step 11."), "{shown}");
    let before = head_row(&app).expect("a head");
    acts.send(((1, 1), Vec::new())).unwrap();
    app.poll_page_transcript();
    let after = zone(&app);
    assert_eq!(head_row(&app), Some(before), "the hand keeps its row:\n{after}");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// The board of `asked_board_with`, its raise by a second session (52,
/// exited) whose file the page has not read: Up onto the hand opens it
/// cold. The read is held between the disk and the page while the gate is
/// written, so what is drawn in flight is not the scheduler's to say.
fn cold_open(
    name: &str,
    earlier: usize,
    reason: &str,
) -> (App, PathBuf, std::sync::Arc<std::sync::RwLock<()>>) {
    let (mut b, path) = asked_board_with(name, earlier, reason);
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
    let gate = std::sync::Arc::new(std::sync::RwLock::new(()));
    app.page_open_gate = Some(gate.clone());
    hand_rail::open_ticket(&mut app);
    // Up onto the hand, as the person steps, with no poll after it.
    while !matches!(app.rail_row(), Some(RailRow::Hand(0))) {
        app.handle_key(KeyCode::Up, KeyModifiers::NONE).unwrap();
    }
    (app, path, gate)
}

/// Poll until session 52's opening has landed or been dropped.
fn land(app: &mut App) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        app.poll_page_transcript();
        if !app.page_transcript_opening(uuid_n(52)) {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "the opening never landed");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Poll until session 52's conversation is held.
fn land_held(app: &mut App) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !app.page_transcripts.contains_key(&uuid_n(52)) {
        assert!(std::time::Instant::now() < deadline, "the conversation never landed");
        land(app);
    }
}

/// Fix B: a cold transcript is read off the UI thread. Until the read
/// lands the hand stands alone, on the row the conversation then keeps it
/// on.
#[test]
fn a_cold_transcript_opens_off_the_ui_thread_around_its_hand() {
    let (mut app, path, gate) = cold_open("t1837-cold-open", 12, ASK);
    assert!(!app.page_transcript_opening(uuid_n(52)), "nothing asked of it yet");
    // The frame before any poll: never asked, the hand draws.
    let shown = zone(&app);
    assert!(shown.contains(ASK), "the hand draws before its file is read:\n{shown}");
    let before = head_row(&app).expect("a head");
    let held = gate.write().unwrap();
    app.poll_page_transcript();
    assert!(app.page_transcript_opening(uuid_n(52)), "read on a thread of its own");
    assert!(!app.page_transcripts.contains_key(&uuid_n(52)));
    let shown = zone(&app);
    assert!(shown.contains(ASK), "the hand draws while its file is read:\n{shown}");
    assert_eq!(head_row(&app), Some(before));
    drop(held);
    land_held(&mut app);
    let after = zone(&app);
    assert!(after.contains("Earlier step 11."), "the conversation fills in:\n{after}");
    assert_eq!(head_row(&app), Some(before), "the hand keeps its row:\n{after}");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// The row the head of the hand is drawn on in a `width` x `height` frame.
fn head_at(app: &App, width: u16, height: u16) -> Option<usize> {
    render(app, width, height).iter().position(|l| l.contains("raised a hand"))
}

/// Review finding 2: with little or nothing said before the raise, the
/// hand stays on the row it stood on alone when the conversation lands.
#[test]
fn a_hand_keeps_its_row_with_little_history_before_it() {
    for (width, height) in [(120, 30), (120, 20), (80, 24)] {
        for earlier in [0, 1, 2, 3, 4, 5, 12] {
            let name = format!("t1837-short-{width}-{height}-{earlier}");
            let (mut app, path, gate) = cold_open(&name, earlier, ASK);
            let held = gate.write().unwrap();
            app.poll_page_transcript();
            let before = head_at(&app, width, height).expect("a head");
            drop(held);
            land_held(&mut app);
            let frame = render(&app, width, height).join("\n");
            assert!(frame.contains("Review proof 0."), "landed:\n{frame}");
            assert_eq!(
                head_at(&app, width, height),
                Some(before),
                "{width}x{height}, {earlier} before the raise:\n{frame}"
            );
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }
    }
}

/// Review finding 1: a read that lands after the seat's file changed is
/// not installed: a `/clear` or a wake naming another file, the pathless
/// moment after Claude's `/clear`, or the same name over another file.
#[test]
fn a_late_read_of_a_replaced_conversation_is_not_installed() {
    let fresh = json!({
        "uuid": "fresh", "type": "user", "timestamp": "2024-11-07T11:00:00Z",
        "message": {"role": "user", "content": "A fresh start."}
    });
    let other = write_transcript("t1837-cleared-to", &format!("{fresh}\n"));
    let set_path = |app: &mut App, path: Option<String>| {
        let board = std::sync::Arc::make_mut(&mut app.board);
        board.sessions.iter_mut().find(|s| s.id == uuid_n(52)).unwrap().transcript_path = path;
    };
    // Another file.
    let (mut app, path, gate) = cold_open("t1837-late-moved", 12, ASK);
    let held = gate.write().unwrap();
    app.poll_page_transcript();
    set_path(&mut app, Some(other.to_string_lossy().into_owned()));
    drop(held);
    land_held(&mut app);
    let shown = zone(&app);
    assert!(!shown.contains("Earlier step"), "the old conversation stays out:\n{shown}");
    assert!(shown.contains("A fresh start."), "the seat's own is read:\n{shown}");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    // No file yet.
    let (mut app, path, gate) = cold_open("t1837-late-pathless", 12, ASK);
    let held = gate.write().unwrap();
    app.poll_page_transcript();
    set_path(&mut app, None);
    drop(held);
    land(&mut app);
    assert!(!app.page_transcripts.contains_key(&uuid_n(52)), "nothing to install");
    let shown = zone(&app);
    assert!(!shown.contains("Earlier step") && shown.contains(ASK), "{shown}");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    // The same name over another file.
    let (mut app, path, gate) = cold_open("t1837-late-replaced", 12, ASK);
    let held = gate.write().unwrap();
    app.poll_page_transcript();
    let swap = path.with_extension("swap");
    std::fs::copy(&other, &swap).unwrap();
    std::fs::rename(&swap, &path).unwrap();
    drop(held);
    land_held(&mut app);
    let shown = zone(&app);
    assert!(!shown.contains("Earlier step"), "the replaced file stays out:\n{shown}");
    assert!(shown.contains("A fresh start."), "{shown}");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    let _ = std::fs::remove_dir_all(other.parent().unwrap());
}

/// Review finding 3, settled by the delta review: a pick on the lone hand
/// waits for its conversation, whose links they are. The hand draws at
/// once; `^n` then picks among the conversation's own links.
#[test]
fn a_link_is_picked_only_once_the_conversation_is_read() {
    let reason = "Approve the cutover? It follows T-1 and T-2.";
    let (mut app, path, gate) = cold_open("t1837-link-pick", 12, reason);
    let held = gate.write().unwrap();
    app.poll_page_transcript();
    let shown = zone(&app);
    assert!(shown.contains("It follows T-1 and T-2."), "the hand draws:\n{shown}");
    app.handle_key(KeyCode::Char('n'), KeyModifiers::CONTROL).unwrap();
    assert_eq!(app.page_cursor_link(), None, "no pick on the lone hand");
    drop(held);
    land_held(&mut app);
    let after = zone(&app);
    assert!(after.contains("Earlier step 11."), "landed:\n{after}");
    assert_eq!(app.page_cursor_link(), None, "nothing carried");
    app.handle_key(KeyCode::Char('n'), KeyModifiers::CONTROL).unwrap();
    let _ = zone(&app);
    assert!(app.page_cursor_link().is_some(), "the conversation's links are picked:\n{after}");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// The delta review's P2: a pick never lands on another item. Two inline
/// commands share a target kind; the second, picked while the read is held,
/// is never the first once the conversation lands.
#[test]
fn a_pick_made_while_the_conversation_is_read_is_no_other_command() {
    let reason = "Run `git status` then `git diff` and approve?";
    let (mut app, path, gate) = cold_open("t1837-two-commands", 12, reason);
    let held = gate.write().unwrap();
    app.poll_page_transcript();
    let _ = zone(&app);
    for _ in 0..2 {
        app.handle_key(KeyCode::Char('n'), KeyModifiers::CONTROL).unwrap();
        let _ = zone(&app);
    }
    drop(held);
    land_held(&mut app);
    let after = zone(&app);
    assert!(after.contains("Earlier step 11."), "landed:\n{after}");
    let picked = app.page_cursor_link();
    assert!(
        picked.as_ref().is_none_or(|l| l.text.contains("git diff")),
        "the same command or none: {picked:?}\n{after}"
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// An asker's conversation: twelve earlier steps, `extra` user records
/// after them, the raise of `ASK`, and `said` after it.
fn conversation_file(name: &str, extra: &[&str], said: &str) -> PathBuf {
    let mut rows: Vec<_> = (0..12)
        .map(|n| {
            json!({
                "uuid": format!("before-{n}"), "type": "user",
                "timestamp": format!("2024-11-07T09:50:{n:02}Z"),
                "message": {"role": "user", "content": format!("Earlier step {n}.")}
            })
        })
        .collect();
    for (n, words) in extra.iter().enumerate() {
        rows.push(json!({
            "uuid": format!("extra-{n}"), "type": "user",
            "timestamp": format!("2024-11-07T09:55:{n:02}Z"),
            "message": {"role": "user", "content": words}
        }));
    }
    rows.push(json!({
        "uuid": "one", "type": "assistant", "timestamp": "2024-11-07T10:00:00Z",
        "message": {"role": "assistant", "content": [{
            "type": "tool_use", "id": "one", "name": "mcp__mesimon__raise_hand",
            "input": {"reason": ASK}
        }]}
    }));
    rows.push(json!({
        "uuid": "said", "type": "user", "timestamp": "2024-11-07T10:01:00Z",
        "message": {"role": "user", "content": said}
    }));
    let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
    write_transcript(name, &text)
}

/// The run loop's turn, as `lib.rs` takes it: a tick, then a frame, until
/// the queued input is read.
fn run_queued(app: &mut App, key: KeyCode, mods: KeyModifiers) {
    use ratatui::crossterm::event::{Event, KeyEvent};
    app.queued_event = Some(Event::Key(KeyEvent::new(key, mods)));
    for _ in 0..4 {
        app.tick_until(Some(std::time::Instant::now())).unwrap();
        let _ = zone(app);
        if app.queued_event.is_none() {
            return;
        }
    }
    panic!("the queued key was never read");
}

/// The third review's finding 3: the first `^n` read after the
/// conversation lands, before any frame shows it, picks among its links;
/// the lone hand's empty table no longer governs it.
#[test]
fn the_first_ctrl_n_after_the_conversation_lands_picks_its_link() {
    let reason = "Approve the cutover? It follows T-1 and T-2.";
    let (mut app, path, gate) = cold_open("t1837-first-ctrl-n", 12, reason);
    let held = gate.write().unwrap();
    app.poll_page_transcript();
    let shown = zone(&app);
    assert!(shown.contains("It follows T-1 and T-2."), "the lone hand:\n{shown}");
    drop(held);
    // Landed in a tick's poll, no frame since: the lone hand is drawn.
    land_held(&mut app);
    run_queued(&mut app, KeyCode::Char('n'), KeyModifiers::CONTROL);
    let picked = app.page_cursor_link().map(|l| l.text);
    assert!(picked.is_some(), "the first press picks:\n{}", zone(&app));
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// The fourth review: input waits only for a frame that draws something
/// new. A hand whose session names a missing file: the first read finding
/// nothing releases the zone to the hand (a new frame); a retry finding
/// nothing again changes nothing, so a key queued as it runs is read in
/// the same tick, however far apart the frames are.
#[test]
fn a_missing_transcript_asked_again_keeps_no_key_waiting() {
    let (mut board, first) = asked_board("t1837-missing");
    let gone = first.parent().unwrap().join("gone.jsonl");
    board.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().transcript_path =
        Some(gone.to_string_lossy().into_owned());
    let mut app = with_socket(board);
    hand_rail::open_ticket(&mut app);
    select_open_hand(&mut app, "h1");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        app.poll_page_transcript();
        if app.page_transcript_tried.is_some() {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "the read never came back");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(app.page_doc_stale.get(), "the zone leaves the read for the hand");
    let shown = zone(&app);
    assert!(shown.contains(ASK), "the hand alone:\n{shown}");
    // A frame every 1.05 s: each tick finds the retry due.
    for _ in 0..3 {
        let paced = std::time::Duration::from_millis(1050);
        app.page_transcript_tried = app.page_transcript_tried.map(|(id, at)| (id, at - paced));
        app.poll_page_transcript();
        let _ = zone(&app);
    }
    let paced = std::time::Duration::from_millis(1050);
    app.page_transcript_tried = app.page_transcript_tried.map(|(id, at)| (id, at - paced));
    use ratatui::crossterm::event::{Event, KeyEvent};
    app.queued_event = Some(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
    app.tick_until(Some(std::time::Instant::now())).unwrap();
    assert!(app.queued_event.is_none(), "Esc read on the first tick");
    assert_eq!(app.ticket_page(), None, "Esc left the page");
    let _ = std::fs::remove_dir_all(first.parent().unwrap());
}

/// The third review's finding 1: input queued as the board names another
/// conversation acts on the one the next frame draws, never on the links
/// the last frame drew. B's link sits elsewhere than A's, so a pick made
/// on A's document is not B's first stop.
#[test]
fn a_key_queued_as_the_conversation_changes_acts_on_the_new_one() {
    let a = conversation_file("t1837-queued-a", &[], "See old T-2 now.");
    let b = conversation_file("t1837-queued-b", &["Before it, T-4."], "See new T-3 now.");
    let set_path = |app: &mut App, path: &std::path::Path| {
        let board = std::sync::Arc::make_mut(&mut app.board);
        board.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().transcript_path =
            Some(path.to_string_lossy().into_owned());
    };
    let settle = |app: &mut App, want: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !zone(app).contains(want) {
            assert!(std::time::Instant::now() < deadline, "never drew {want}");
            app.poll_page_transcript();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let opened = |name: &str| {
        let (mut board, first) = asked_board(name);
        board.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().transcript_path =
            Some(a.to_string_lossy().into_owned());
        let mut app = with_socket(board);
        let _ = std::fs::remove_dir_all(first.parent().unwrap());
        hand_rail::open_ticket(&mut app);
        select_open_hand(&mut app, "h1");
        settle(&mut app, "See old T-2 now.");
        app
    };
    // The control: B drawn, then `^n`.
    let mut drawn = opened("t1837-queued-control");
    set_path(&mut drawn, &b);
    settle(&mut drawn, "See new T-3 now.");
    drawn.handle_key(KeyCode::Char('n'), KeyModifiers::CONTROL).unwrap();
    let _ = zone(&drawn);
    let first_stop = drawn.page_cursor_link().map(|l| l.text);
    assert!(first_stop.is_some(), "B has a stop");
    // B held in a tick's poll, no frame since; the same `^n` queued.
    let mut app = opened("t1837-queued");
    set_path(&mut app, &b);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let holds_b = |app: &App| {
        let rec = app.board.sessions.iter().find(|s| s.id == uuid_n(51)).unwrap();
        app.page_transcripts.get(&rec.id).is_some_and(|t| t.reads(rec) && t.messages().len() > 14)
    };
    while !holds_b(&app) {
        assert!(std::time::Instant::now() < deadline, "B never held");
        app.poll_page_transcript();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    run_queued(&mut app, KeyCode::Char('n'), KeyModifiers::CONTROL);
    let shown = zone(&app);
    assert!(shown.contains("See new T-3 now."), "B:\n{shown}");
    assert_eq!(app.page_cursor_link().map(|l| l.text), first_stop, "B's first stop:\n{shown}");
    let _ = std::fs::remove_dir_all(a.parent().unwrap());
    let _ = std::fs::remove_dir_all(b.parent().unwrap());
}

/// The delta review's P1: once the board names another conversation for
/// the asker, nothing drawn or picked is the last one's. A and B differ at
/// the same offset by the same length, so a cache keyed by place and size
/// cannot tell them apart; A's link, picked first, is never Enter's after.
#[test]
fn nothing_of_the_last_conversation_is_drawn_or_picked_after_it_changes() {
    let file = |name: &str, said: &str| conversation_file(name, &[], said);
    let a = file("t1837-source-a", "See old T-2 now.");
    let b = file("t1837-source-b", "See new T-3 now.");
    assert_eq!(std::fs::metadata(&a).unwrap().len(), std::fs::metadata(&b).unwrap().len());
    let set_path = |app: &mut App, path: Option<&std::path::Path>| {
        let board = std::sync::Arc::make_mut(&mut app.board);
        board.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().transcript_path =
            path.map(|p| p.to_string_lossy().into_owned());
    };
    // The page waits until the zone says `want`, or long enough that it
    // never will.
    let settle = |app: &mut App, want: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !zone(app).contains(want) && std::time::Instant::now() < deadline {
            app.poll_page_transcript();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        zone(app)
    };
    for pick in [false, true] {
        let (mut board, first) = asked_board(&format!("t1837-source-{pick}"));
        board.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().transcript_path =
            Some(a.to_string_lossy().into_owned());
        let mut app = with_socket(board);
        // The crown's acts held: the hand row reads at once all the same.
        let _acts = app.crown_acts.pending_read();
        hand_rail::open_ticket(&mut app);
        select_open_hand(&mut app, "h1");
        let shown = settle(&mut app, "See old T-2 now.");
        assert!(shown.contains("See old T-2 now."), "A is read:\n{shown}");
        if pick {
            app.handle_key(KeyCode::Char('n'), KeyModifiers::CONTROL).unwrap();
            let _ = zone(&app);
            let picked = app.page_cursor_link().map(|l| l.text);
            assert_eq!(picked.as_deref(), Some("T-2"), "A's link picked");
        }
        set_path(&mut app, Some(&b));
        let shown = settle(&mut app, "See new T-3 now.");
        assert!(shown.contains("See new T-3 now."), "B is drawn:\n{shown}");
        assert!(!shown.contains("See old T-2"), "nothing of A is drawn:\n{shown}");
        let picked = app.page_cursor_link().map(|l| l.text);
        assert_ne!(picked.as_deref(), Some("T-2"), "Enter is never A's link");
        // No file for a while (Claude's `/clear`): still nothing of A.
        set_path(&mut app, Some(&a));
        let _ = settle(&mut app, "See old T-2 now.");
        set_path(&mut app, None);
        for _ in 0..5 {
            app.poll_page_transcript();
        }
        let shown = zone(&app);
        assert!(!shown.contains("See old T-2") && shown.contains(ASK), "pathless:\n{shown}");
        assert_eq!(app.page_cursor_link(), None);
        let _ = std::fs::remove_dir_all(first.parent().unwrap());
    }
    let _ = std::fs::remove_dir_all(a.parent().unwrap());
    let _ = std::fs::remove_dir_all(b.parent().unwrap());
}

/// The words of session 52's document row `at`, as the page laid it out.
fn row_words(app: &App, at: usize) -> String {
    let composed = app.page_composed.borrow();
    let rows = &composed.get(&uuid_n(52)).expect("laid out").rows;
    rows[at].spans.iter().map(|s| s.content.as_ref()).collect::<String>().trim().to_string()
}

/// The row the zone reads from once a page turn's glide has come to rest.
fn resting_offset(app: &App) -> usize {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let _ = zone(app);
        if app.preview.glide.get().is_none() {
            return app.preview.view.get().offset;
        }
        assert!(std::time::Instant::now() < deadline, "the glide never ended");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Review finding 4: a page turned on the hand while its conversation is
/// read hands the reader to the asker's row at that place (T-1633), and
/// the place is kept once the conversation lands.
#[test]
fn a_page_turned_while_the_conversation_is_read_is_kept() {
    let reason: String = (0..160).map(|n| format!("Sentence {n} of the ask. ")).collect();
    let (mut app, path, gate) = cold_open("t1837-page-turn", 12, reason.trim_end());
    let held = gate.write().unwrap();
    app.poll_page_transcript();
    let _ = zone(&app);
    app.handle_key(KeyCode::PageDown, KeyModifiers::NONE).unwrap();
    assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(52)));
    // The row turned to, counted from the hand's head: the hand alone
    // starts on it.
    let (_, at) = app.preview.request.get().expect("a page turned");
    assert!(at > 0, "the page moved");
    drop(held);
    land_held(&mut app);
    let after = zone(&app);
    let head = {
        let composed = app.page_composed.borrow();
        let heads = &composed.get(&uuid_n(52)).expect("laid out").heads;
        heads.iter().find(|(id, _)| id == "h1").expect("the hand's rows").1.start
    };
    let words = row_words(&app, head + at);
    assert!(words.contains("Sentence "), "a row of the hand: {words:?}");
    assert_eq!(row_words(&app, resting_offset(&app)), words, "the place is kept:\n{after}");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// Review finding 6: what a hand drawn alone shows crosses the cell scrub,
/// as the conversation's rows do: box drawing, which terminals measure
/// apart from `unicode-width`, and a bidi override.
#[test]
fn a_lone_hand_draws_scrubbed_words() {
    let reason = "Approve the \u{2500}\u{2502}schema\u{202E} cutover?";
    let hazards = ['\u{2500}', '\u{2502}', '\u{202E}'];
    let (mut app, path, gate) = cold_open("t1837-scrub", 12, reason);
    let held = gate.write().unwrap();
    app.poll_page_transcript();
    let shown = zone(&app);
    assert!(shown.contains("Approve the schema cutover?"), "scrubbed while read:\n{shown}");
    assert!(!shown.contains(hazards), "scrubbed while read:\n{shown:?}");
    drop(held);
    // The hand with no conversation of its asker's at all.
    let board = std::sync::Arc::make_mut(&mut app.board);
    board.sessions.retain(|s| s.id != uuid_n(52));
    let shown = zone(&app);
    assert!(shown.contains("Approve the schema cutover?"), "scrubbed alone:\n{shown}");
    assert!(!shown.contains(hazards), "scrubbed alone:\n{shown:?}");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}
