//! Regressions from the independent review of the Phase 1 ticket page.
use super::*;

// Use ticket A's shipped brief as the fetched note body. A title or unread
// note leaves the description band empty and gives the rail extra rows.
pub(super) fn csv_ticket() -> App {
    const SCENARIO: &str =
        include_str!("../../../../../ci/demo/scenarios/hands-that-stay-live.toml");
    let title = "A: CSV export for the accountant";
    let (_, ticket_a) = SCENARIO.split_once(title).unwrap();
    let (_, body) = ticket_a.split_once("description = \"\"\"\n").unwrap();
    let (description, _) = body.split_once("\n\"\"\"").unwrap();
    let mut b = board(3, false);
    let session = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    session.kind = SessionKind::Agy;
    session.transcript_path =
        Some(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/person_hands/csv.jsonl").into());
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    t.title = title.into();
    t.notes.push(note_meta(90, description.lines().next().unwrap(), "local"));
    let recorded: Vec<serde_json::Value> = include_str!("../../../testdata/person_hands/csv.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let reasons: Vec<_> = recorded
        .iter()
        .filter_map(|step| step["tool_calls"][0]["args"]["Arguments"]["reason"].as_str())
        .collect();
    assert_eq!(reasons.len(), t.open_hands.len());
    for (hand, reason) in t.open_hands.iter_mut().zip(reasons) {
        assert!(reason.len() <= mesimon_core::board::RAISE_REASON_MAX_BYTES);
        hand.reason = reason.into();
    }
    let mut app = app_graphite(b);
    app.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize(description)));
    open_ticket(&mut app);
    app
}

#[test]
fn expanded_csv_at_80x24_shows_and_lowers_the_selected_hand() {
    let mut app = csv_ticket();
    let initial = render(&app, 80, 24);
    assert!(
        !initial.join("\n").contains("Three things in this are mine"),
        "{}",
        initial.join("\n")
    );
    select_open_hand(&mut app, "h3");
    let shown = cells(&app, 80, 24);
    let selected = lines_of(&shown);
    assert!(
        selected.iter().any(|line| line.contains("Does anyone still run the old")),
        "{}",
        selected.join("\n")
    );
    let marked = marked_rail_reason(&shown);
    let offered = selected.last().unwrap().contains("enter answer");
    lower_from_sheet(&mut app);
    assert_eq!(
        (
            marked.as_deref().is_some_and(|s| s.starts_with("Does anyone")),
            offered,
            app.open_hand_ids(ulid_n(5))
        ),
        (true, true, vec!["h1", "h2"]),
        "marked row, lower hint, and surviving IDs\n{}",
        selected.join("\n")
    );
}

#[test]
fn a_long_question_can_be_read_to_its_final_words_in_the_askers_session() {
    let mut app = csv_ticket();
    render(&app, 80, 24);
    select_open_hand(&mut app, "h1");
    let shown = cells(&app, 80, 24);
    let mut lines = lines_of(&shown);
    assert!(marked_rail_reason(&shown).is_some_and(|s| s.starts_with("Which columns")));
    // Join wraps only in the preview. The rail repeats the start of the
    // question, and a wrap can split the final choice over two rows.
    let ending = |lines: &[String]| {
        let preview = lines.iter().position(|s| s.trim_start().starts_with("PREVIEW")).unwrap();
        let mut words = String::new();
        for (y, line) in lines.iter().enumerate().take(lines.len() - 1).skip(preview + 1) {
            words.push(' ');
            words.push_str(line.trim());
            if words.contains("corrections into a separate adjustment row?") {
                return Some(y);
            }
        }
        None
    };
    assert!(ending(&lines).is_none(), "the fixture must need a page turn");
    for _ in 0..6 {
        page(&mut app, '}');
        lines = render(&app, 80, 24);
        if ending(&lines).is_some() {
            break;
        }
    }
    let row = ending(&lines).unwrap_or_else(|| {
        panic!("the final choice never reached the preview:\n{}", lines.join("\n"))
    });
    assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
    key(&mut app, KeyCode::Char('X'));
    assert_eq!(app.open_hand_ids(ulid_n(5)), ["h1", "h2", "h3"]);
    assert_eq!(ending(&render(&app, 80, 24)), Some(row));
}

fn check_dismissed_ask(native: bool) {
    let mut b = proofs(3);
    let stopped = uuid_n(52);
    if !native {
        b.sessions.iter_mut().find(|s| s.id == stopped).unwrap().transcript_path = None;
    }
    let (mut app, sent) =
        App::for_test_logged(b, Theme::new(Flavor::Graphite, Profile::TrueColor), false);
    open_ticket(&mut app);
    key(&mut app, KeyCode::Down);
    assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == stopped));
    // Dismissing a corpse takes two presses (T-2015).
    key(&mut app, KeyCode::Char('x'));
    key(&mut app, KeyCode::Char('x'));
    assert!(sent.borrow().contains(&format!("{:?}", Command::KillSession { id: stopped })));
    // The fake logs the dismissal; supply the daemon's resulting session record.
    app.board_mut().sessions.iter_mut().find(|s| s.id == stopped).unwrap().state =
        SessionState::Exited { reason: ExitReason::Dismissed };
    key(&mut app, KeyCode::Up);
    assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
    select_hand_from_top(&mut app, 1);
    assert_eq!(app.selected_hand(ulid_n(5)), Some("h2"));
    let preview = wide_preview(&app, 30).join("\n");
    assert!(preview.contains("Which width?"), "{preview}");
    if native {
        assert!(
            preview.contains("Read the width proof.") || preview.contains("Width proof complete."),
            "{preview}"
        );
    }
    let text = preview.to_lowercase();
    assert!(!text.contains("accent") && !text.contains("release"), "{preview}");
}

#[test]
fn dismissed_asker_reveals_its_original_native_conversation() {
    check_dismissed_ask(true);
}

#[test]
fn scrolling_a_dismissed_askers_history_never_targets_the_neighbor() {
    let mut b = proofs(3);
    b.sessions.iter_mut().find(|s| s.id == uuid_n(52)).unwrap().state =
        SessionState::Exited { reason: ExitReason::Dismissed };
    let (mut app, sent) =
        App::for_test_logged(b, Theme::new(Flavor::Graphite, Profile::TrueColor), false);
    open_ticket(&mut app);
    select_open_hand(&mut app, "h2");
    let landed = wide_preview(&app, 30);
    transcript_head(&landed, REASONS[1]);
    let before = app.preview.view.get();
    let count = sent.borrow().len();
    page(&mut app, '}');
    let reading = wide_preview(&app, 30).join("\n");
    assert!(reading.contains("Width sample") && !reading.contains("Accent sample"), "{reading}");
    assert_eq!(app.preview.view.get().offset, before.offset + before.page / 4);
    assert!(!matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id != uuid_n(52)));
    assert!(!offers_x(&render(&app, 120, 30).join("\n")));
    key(&mut app, KeyCode::Char('X'));
    key(&mut app, KeyCode::Char('x'));
    assert_eq!(app.open_hand_ids(ulid_n(5)), ["h1", "h2", "h3"]);
    assert!(!sent.borrow()[count..]
        .iter()
        .any(|c| c.starts_with("KillSession") || c.starts_with("LowerHand")));
}

#[test]
fn dismissed_asker_without_a_transcript_never_borrows_the_neighbors_history() {
    check_dismissed_ask(false);
}

#[test]
fn revisiting_the_dim_hand_restores_its_paged_location_and_cannot_close_it_twice() {
    let (mut app, sent) =
        App::for_test_logged(proofs(3), Theme::new(Flavor::Graphite, Profile::TrueColor), false);
    open_ticket(&mut app);
    select_hand_from_top(&mut app, 1);
    let landed = wide_preview(&app, 30);
    transcript_head(&landed, REASONS[1]);
    key(&mut app, KeyCode::End);
    settle_preview(&mut app);
    // These labeled transcript lines identify both the document and the
    // screen coordinates independently of the raised/lowered head's ink.
    let samples = |lines: &[String]| {
        lines
            .iter()
            .enumerate()
            .filter_map(|(y, s)| {
                let (_, number) = s.split_once("Width sample ")?;
                Some((y, number[..2].parse::<u8>().unwrap()))
            })
            .collect::<Vec<_>>()
    };
    let reading = samples(&wide_preview(&app, 30));
    assert!(!reading.is_empty() && reading != samples(&landed));
    // Lowered elsewhere, the row stays dim for the visit (`X` here would
    // take it away, T-1962).
    app.lower_elsewhere(ulid_n(5), "h2");
    assert_eq!(samples(&wide_preview(&app, 30)), reading);
    key(&mut app, KeyCode::Char('X'));
    key(&mut app, KeyCode::Up);
    let neighbor = wide_preview(&app, 30);
    transcript_head(&neighbor, REASONS[0]);
    key(&mut app, KeyCode::Down);
    let returned = wide_preview(&app, 30);
    expect_rail(&app, (120, 30), &REASONS, Some(REASONS[1]));
    key(&mut app, KeyCode::Char('X'));
    assert_eq!(app.open_hand_ids(ulid_n(5)), ["h1", "h3"]);
    let log = sent.borrow();
    assert_eq!(
        log.iter().filter(|s| s.starts_with("LowerHand")).collect::<Vec<_>>(),
        [&format!(
            "{:?}",
            Command::LowerHandById { ticket: ulid_n(5), hand: "h2".into(), revision: None }
        )]
    );
    assert_eq!(samples(&returned), reading);
}
