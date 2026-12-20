//! The page's invariant for hands (the crown's ruling on the last read):
//! `X` never lowers a hand the page is not showing as selected. Driven at
//! the key handler across the read's three sequences and their mixes.
use super::*;

fn closed_ids(app: &App, ticket: ulid::Ulid) -> Vec<String> {
    app.board.ticket(ticket).unwrap().closed_hands.iter().map(|c| c.hand.id.clone()).collect()
}

/// Press each key; render where `|` says (a frame the person sees), not
/// between keys a fast hand types in one batch. Every lower `X` sends must
/// be the hand the last drawn frame marked, words and all.
fn drive(mut app: App, size: (u16, u16), script: &str) -> usize {
    let ticket = ulid_n(5);
    let mut frame = cells(&app, size.0, size.1);
    let mut lowered = 0;
    for key in script.chars() {
        if key == '|' {
            frame = cells(&app, size.0, size.1);
            continue;
        }
        let before = closed_ids(&app, ticket);
        press(&mut app, key);
        let after = closed_ids(&app, ticket);
        if after.len() > before.len() {
            assert_eq!(key, 'X', "only X lowers");
            let id = after.last().unwrap();
            let reason =
                app.board.ticket(ticket).unwrap().closed_hands.last().unwrap().hand.reason.clone();
            let shown = marked_rail_reason(&frame);
            assert!(
                shown.as_deref().is_some_and(|w| !w.is_empty() && reason.starts_with(w)),
                "{script:?}: X lowered {id} ({reason:?}) while the frame marked {shown:?}\n{}",
                lines_of(&frame).join("\n")
            );
            assert!(
                lines_of(&frame).last().unwrap().contains("X dismiss hand"),
                "X acted unoffered"
            );
            lowered += 1;
        }
    }
    lowered
}

fn opened(b: Board) -> App {
    let mut app = app_graphite(b);
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    press(&mut app, ' ');
    app
}

fn two_sessions() -> Board {
    let ticket = ulid_n(5);
    let mut b = board(3, false);
    b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().state =
        SessionState::Exited { reason: ExitReason::Killed };
    b.sessions.push(session(52, ticket, SessionKind::Claude, SessionState::Running));
    b.ticket_mut(ticket).unwrap().open_hands[1].by = format!("agent:{}", uuid_n(52));
    b
}

fn closed_rows_no_rail() -> Board {
    let ticket = ulid_n(5);
    let mut b = board(2, false);
    b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().state =
        SessionState::Exited { reason: ExitReason::Dismissed };
    let t = b.ticket_mut(ticket).unwrap();
    let original = t.open_hands[0].clone();
    for n in 1..=5 {
        t.closed_hands.push(mesimon_core::person_hand::ClosedHand {
            hand: mesimon_core::person_hand::OpenHand {
                details: Default::default(),
                id: format!("old-{n}"),
                at_ms: original.at_ms - 600_000 + n * 60_000,
                by: original.by.clone(),
                reason: format!("Keep illustration {n}?"),
            },
            closed_by: "local".into(),
            closed_ms: original.at_ms,
        });
    }
    b
}

fn nine() -> Board {
    let mut b = board(1, false);
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    let first = t.open_hands[0].clone();
    for n in 2..=9 {
        let mut h = first.clone();
        h.id = format!("h{n}");
        h.reason = format!("Question {n}?");
        h.at_ms += n;
        t.open_hands.push(h);
    }
    b
}

const SCRIPTS: [&str; 6] = [
    "|k|k|j|X|",       // cross the first hand from either neighbor
    "|k|k|X|k|X|",     // lower two different rows, with a frame between
    "|k|kX|",          // moved again before the next frame
    "|k|j|X|k|X|k|X|", // back onto a session, then into the hands
    "|kkk|X|j|X|k|X|", // cross askers, revisit a retained row
    "|k|X|X|k|X|k|X|", // repeated X cannot take the next hand
];

#[test]
fn x_only_lowers_the_hand_the_drawn_frame_marks() {
    let mut lowered = 0;
    for script in SCRIPTS {
        // Two conversations, one of them a corpse on the rail.
        lowered += drive(opened(two_sessions()), (120, 30), script);
        // Closed rows on a ticket with no session on its rail, short space.
        lowered += drive(opened(closed_rows_no_rail()), (120, 24), script);
        // Nine hands over a live pane.
        let mut app = opened(nine());
        app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
        lowered += drive(app, (120, 30), script);
        // The narrow page.
        lowered += drive(opened(nine()), (80, 24), script);
    }
    assert!(lowered > 20, "the scripts lowered only {lowered} hands");
}

#[test]
fn x_in_a_long_conversation_lowers_only_a_marked_hand() {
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
    for n in 0..16 {
        rows.push(json!({
            "uuid": format!("prompt-{n}"), "type": "user",
            "timestamp": format!("2024-11-07T10:02:{n:02}Z"),
            "message": {"role": "user", "content": format!("Review proof {n}.")}
        }));
    }
    let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
    let path = write_transcript("hand-invariant-long", &text);
    b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().transcript_path =
        Some(path.to_string_lossy().into_owned());
    let mut lowered = 0;
    for script in SCRIPTS {
        let mut app = opened(b.clone());
        app.poll_page_transcript();
        app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
        lowered += drive(app, (120, 30), script);
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    assert!(lowered >= 6, "the scripts lowered only {lowered} hands");
}

#[test]
fn the_key_sheet_lists_the_hand_keys_the_footer_offers() {
    let mut app = opened(board(2, false));
    select_hand_from_top(&mut app, 0);
    let page = render(&app, 120, 30);
    let footer = page.last().unwrap().clone();
    assert!(!footer.contains("next hand") && footer.contains("X dismiss hand"), "{footer}");
    let cursor = app.screen.clone();
    let selected = app.selected_hand(ulid_n(5)).unwrap().to_owned();
    press(&mut app, ';');
    assert_eq!(app.screen, cursor);
    assert_eq!(app.selected_hand(ulid_n(5)), Some(selected.as_str()));
    press(&mut app, '?');
    let sheet = render(&app, 120, 30);
    let body = sheet[..sheet.len() - 1].join("\n");
    assert!(!body.contains("next hand") && body.contains("dismiss hand"), "{body}");
}

#[test]
fn semicolon_leaves_the_cursor_and_arrows_select_the_other_ask() {
    let ticket = ulid_n(5);
    let mut b = board(2, false);
    b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().state =
        SessionState::Exited { reason: ExitReason::Killed };
    b.sessions.push(session(52, ticket, SessionKind::Claude, SessionState::Running));
    let t = b.ticket_mut(ticket).unwrap();
    t.open_hands[1].by = format!("agent:{}", uuid_n(52));
    // The first conversation's hand is closed: it has none open.
    let first = t.open_hands.remove(0);
    t.closed_hands.push(mesimon_core::person_hand::ClosedHand {
        hand: first,
        closed_by: "local".into(),
        closed_ms: 1730973780000,
    });
    let mut app = opened(b);
    // Onto the first conversation by hand: the selection follows, to none.
    for _ in 0..2 {
        if matches!(app.rail_row(), Some(crate::app::RailRow::Session(rec)) if rec.id == uuid_n(51))
        {
            break;
        }
        press(&mut app, 'k');
    }
    assert!(
        matches!(app.rail_row(), Some(crate::app::RailRow::Session(rec)) if rec.id == uuid_n(51))
    );
    let footer = render(&app, 120, 30).last().unwrap().clone();
    assert_eq!(app.selected_hand(ticket), None);
    assert!(!footer.contains("X dismiss hand"), "{footer}");
    press(&mut app, 'X');
    assert_eq!(app.board.ticket(ticket).unwrap().open_hands.len(), 1, "X with none lowers nothing");
    assert!(!footer.contains("next hand"), "{footer}");
    let session_row = app.screen.clone();
    press(&mut app, ';');
    assert_eq!(app.screen, session_row);
    assert_eq!(app.selected_hand(ticket), None);
    select_hand_from_top(&mut app, 0);
    assert_eq!(app.selected_hand(ticket), Some("h2"));
    let frame = render(&app, 120, 30);
    assert!(frame.last().unwrap().contains("X dismiss hand"));
}

/// T-1650: a long-lived session's hands of days ago, each closed long before
/// the open one went up, and no conversation held to place them in.
fn long_lived() -> Board {
    let mut b = board(1, false);
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    let open = t.open_hands[0].clone();
    let day = 86_400_000;
    for i in 0..14u64 {
        let at_ms = open.at_ms - 2 * day + i * 3_600_000;
        t.closed_hands.push(mesimon_core::person_hand::ClosedHand {
            hand: mesimon_core::person_hand::OpenHand {
                details: Default::default(),
                id: format!("old-{i}"),
                reason: format!("Old proof ask {i}?"),
                by: open.by.clone(),
                at_ms,
            },
            closed_by: "local".into(),
            closed_ms: at_ms + 60_000,
        });
    }
    b
}

// T-1650: with no conversation to place them in, the page's hands are an
// earlier round's closed hands only where they still stand with the open one:
// the days-old ones do not pile up to fill PREVIEW, neither over no pane
// (120×50, where they all fit) nor over a live one (120×30, which kept them
// all). A hand lowered on this visit stays, faded, beside the open one.
#[test]
fn an_earlier_rounds_closed_hands_do_not_fill_the_preview() {
    let ticket = ulid_n(5);
    let check = |app: &App, w: u16, h: u16, want: &[&str]| {
        assert!(app.page_transcripts.get(&uuid_n(51)).is_none_or(|t| t.is_empty()));
        let lines = render(app, w, h);
        let at = lines.iter().position(|l| l.contains("PREVIEW")).expect("PREVIEW");
        let shown = lines[at..].join("\n");
        assert!(!shown.contains("Old proof ask"), "{w}×{h}:\n{}", lines.join("\n"));
        for w in want {
            assert!(shown.contains(w), "{w}:\n{}", lines.join("\n"));
        }
    };
    let mut app = opened(long_lived());
    let rec = app.board.sessions.iter().find(|s| s.id == uuid_n(51)).unwrap();
    assert!(app.peek_cache.peek_of(rec).is_none(), "no reply read");
    check(&app, 120, 50, &["Keep the accent?"]);
    let mut live = opened(long_lived());
    live.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
    check(&live, 120, 30, &["Keep the accent?"]);
    // A second round: the first ask is lowered on this visit and another
    // goes up; both stand on the page, the days-old ones still do not.
    let mut b = long_lived();
    let t = b.ticket_mut(ticket).unwrap();
    let mut second = t.open_hands[0].clone();
    second.id = "h2".into();
    second.reason = "Which width?".into();
    second.at_ms += 60_000;
    t.open_hands.push(second);
    app = opened(b);
    select_hand_from_top(&mut app, 0);
    assert_eq!(app.selected_hand(ticket), Some("h1"));
    press(&mut app, 'X');
    assert!(closed_ids(&app, ticket).contains(&"h1".to_string()));
    check(&app, 120, 50, &["Keep the accent?", "Which width?"]);
}
