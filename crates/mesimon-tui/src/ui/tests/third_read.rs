use super::*;

fn nine_hands() -> Board {
    let mut b = board(1, false);
    let ticket = b.ticket_mut(ulid_n(5)).unwrap();
    let first = ticket.open_hands[0].clone();
    for n in 2..=9 {
        let mut hand = first.clone();
        hand.id = format!("h{n}");
        hand.reason = format!("Question {n}?");
        hand.at_ms += n;
        ticket.open_hands.push(hand);
    }
    b
}

#[test]
fn cycling_to_an_early_hand_over_a_live_pane_shows_its_words() {
    let mut app = page(nine_hands());
    app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
    select_open_hand(&mut app, "h2");
    assert_eq!(app.selected_hand(ulid_n(5)), Some("h2"));
    let frame = render(&app, 120, 30).join("\n");
    assert!(frame.contains("enter answer") && !frame.contains("X dismiss"), "{frame}");
    assert!(frame.contains("Question 2?"), "{frame}");
}

#[test]
fn a_full_narrow_note_rail_leaves_room_for_the_selected_ninth_hand() {
    let mut b = nine_hands();
    let ticket = ulid_n(5);
    // Notes share this rail with the selected session.
    for n in 1..=12 {
        b.ticket_mut(ticket).unwrap().notes.push(
            serde_json::from_value(json!({
                "id": ulid_n(n), "name": format!("Review note {n}"), "created_at": "@1"
            }))
            .unwrap(),
        );
    }
    let mut app = page(b);
    select_hand_from_top(&mut app, 8);
    app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
    assert_eq!(app.selected_hand(ticket), Some("h9"));
    let frame = render(&app, 80, 24).join("\n");
    assert!(frame.contains("enter answer") && !frame.contains("X dismiss"), "{frame}");
    assert!(frame.contains("Question 9?"), "{frame}");
}

#[test]
fn a_v7_crown_mark_with_no_recorded_asker_does_not_name_the_new_seat() {
    let mut b = board(1, false);
    b.crown = Some(ulid_n(3));
    b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().started_by = b.crown;
    b.ticket_mut(ulid_n(5)).unwrap().raised = Some(mesimon_core::board::Raised {
        for_crown: false,
        at: "@1730974000".into(),
        by: String::new(),
        reason: "Pending review?".into(),
    });
    let frame = render(&page(b), 80, 30);
    let row = frame.iter().position(|s| s.contains("Pending review?")).expect("mark words");
    assert!(frame[row - 1].contains("an agent raised a hand"), "{}", frame.join("\n"));
}

#[test]
// main's behaviour under a failed save; not phase 1's.
#[ignore = "main's behaviour under a failed save (T-1473)"]
fn a_refused_archive_undo_can_be_retried_with_the_same_key() {
    use crate::client::Transport;
    use mesimon_core::command::{Command, Response};
    use std::{cell::Cell, rc::Rc};

    struct RefuseUndo {
        snapshot: Response,
        attempts: Rc<Cell<usize>>,
    }
    impl Transport for RefuseUndo {
        fn request(&mut self, cmd: Command) -> anyhow::Result<Response> {
            Ok(match cmd {
                Command::Snapshot => self.snapshot.clone(),
                Command::UnarchiveTicket { id } => {
                    assert_eq!(id, ulid_n(5));
                    self.attempts.set(self.attempts.get() + 1);
                    Response::Err { message: "the ticket could not be saved".into() }
                }
                _ => Response::Ok,
            })
        }
        fn poll_event(&mut self) -> bool {
            false
        }
    }
    let mut b = board(1, false);
    // As on a snapshot with an archived ticket, the card is absent.
    b.tickets.retain(|t| t.id != ulid_n(5));
    b.sessions.retain(|s| s.ticket != ulid_n(5));
    let attempts = Rc::new(Cell::new(0));
    let transport = RefuseUndo {
        snapshot: serde_json::from_value(
            json!({"resp":"board","board":b,"grace":[], "archived":1}),
        )
        .unwrap(),
        attempts: Rc::clone(&attempts),
    };
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let mut app = App::new(Box::new(transport), "/repo".into(), theme).unwrap();
    app.seed_archive_undo(ulid_n(5));
    press(&mut app, 'u');
    assert_eq!(attempts.get(), 1);
    press(&mut app, 'u');
    assert_eq!(attempts.get(), 2, "the daemon still offers the archive undo");
}

#[test]
fn terminal_and_phone_share_the_recorded_call_examples() {
    let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../web/mesophon/third-read-pairs.test.json"
    )))
    .unwrap();
    for (i, case) in cases.into_iter().enumerate() {
        let calls: Vec<(u64, String)> = serde_json::from_value(case["calls"].clone()).unwrap();
        let records = calls
            .iter()
            .enumerate()
            .map(|(n, (ms, reason))| recorded_call(&format!("call-{n}"), *ms, reason))
            .collect::<Vec<_>>();
        let hands: Vec<(String, u64, String, bool)> =
            serde_json::from_value(case["hands"].clone()).unwrap();
        let hands = hands
            .into_iter()
            .map(|(id, ms, reason, closed)| {
                let mut h = personal(&id, ms, &reason);
                h.closed = closed.then(|| "withdrawn by claude".into());
                h
            })
            .collect();
        let doc = transcript(&format!("third-read-pairs-{i}"), &records, hands);
        let shown: Vec<_> = doc
            .messages()
            .iter()
            .filter_map(|m| {
                let state = m.hand?;
                Some((
                    doc.person_hand(m).map(|h| h.id.clone()),
                    doc.text(m).to_string(),
                    state.up(),
                ))
            })
            .collect();
        assert_eq!(json!(shown), case["shown"], "{}", case["name"]);
    }
}

#[test]
fn a_paired_reworded_row_shows_its_board_raise_time_on_the_terminal() {
    let mut call = recorded_call("call", 950, "Original?");
    call["timestamp"] = json!("2024-11-07T10:00:59.950Z");
    let doc = transcript("paired-row-clock", &[call], vec![personal("a", 60_100, "Reworded?")]);
    let row = &doc.messages()[0];
    assert_eq!(doc.text(row), "Reworded?");
    assert_eq!(row.ms, Some(SECOND + 60_100));
}
