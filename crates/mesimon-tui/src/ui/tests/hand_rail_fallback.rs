//! A hand whose asker the board keeps no record of (T-1479): the page shows
//! that hand alone and says so, at either width, and still lowers it.
use super::*;

fn orphaned() -> App {
    let mut b = proofs(3);
    b.ticket_mut(ulid_n(5)).unwrap().open_hands[1].by = format!("agent:{}", uuid_n(77));
    let mut app = app_graphite(b);
    open_ticket(&mut app);
    select_hand_from_top(&mut app, 1);
    app
}

#[test]
fn a_hand_with_no_record_of_its_asker_shows_alone_and_borrows_no_history() {
    for (w, h) in SIZES {
        let mut app = orphaned();
        let lines = render(&app, w, h);
        let page = lines.join("\n");
        assert_eq!(marked_rail_reason(&lines).as_deref(), Some("Which width?"), "{page}");
        // The narrow page's rail lists the other hands: read its preview.
        let preview = if w >= 120 {
            wide_preview(&app, h).join("\n")
        } else {
            let at = lines.iter().position(|l| l.trim_start().starts_with("PREVIEW")).unwrap();
            lines[at..lines.len() - 1].join("\n")
        };
        assert!(preview.contains("no longer on this board"), "{page}");
        let text = preview.to_lowercase();
        for other in ["accent", "release", "width proof", "width sample"] {
            assert!(!text.contains(other), "{other} in\n{page}");
        }
        key(&mut app, KeyCode::Char('X'));
        assert_eq!(app.open_hand_ids(ulid_n(5)), ["h1", "h3"], "{page}");
    }
}

/// A hand read and paged at one width, left, and returned to at another
/// (T-1479, seen live after a resize): its saved place was rows of the old
/// width, so the page shows the raise again instead of a stranger's rows.
#[test]
fn returning_to_a_hand_at_another_width_shows_its_raise() {
    let mut app = app_graphite(proofs(3));
    open_ticket(&mut app);
    select_hand_from_top(&mut app, 1);
    transcript_head(&render(&app, 120, 30), REASONS[1]);
    page(&mut app, '}');
    render(&app, 120, 30);
    key(&mut app, KeyCode::Down);
    render(&app, 120, 30);
    key(&mut app, KeyCode::Up);
    let narrow = render(&app, 80, 24);
    assert_eq!(marked_rail_reason(&narrow).as_deref(), Some(REASONS[1]));
    transcript_head(&narrow, REASONS[1]);
}

/// A raise arriving on top of NEEDS YOU while the cursor reads a note
/// (T-1479): the rows under it move down a row, the cursor stays on the
/// note it was on.
#[test]
fn a_new_raise_leaves_the_cursor_on_its_note() {
    let mut app = app_graphite(proofs(3));
    app.board_mut().ticket_mut(ulid_n(5)).unwrap().open_hands.pop();
    open_ticket(&mut app);
    while !matches!(app.rail_row(), Some(RailRow::Note(_))) {
        key(&mut app, KeyCode::Down);
    }
    let note = match app.rail_row() {
        Some(RailRow::Note(n)) => n.id,
        _ => unreachable!(),
    };
    render(&app, 120, 30);
    app.refresh().unwrap();
    assert!(matches!(app.rail_row(), Some(RailRow::Note(n)) if n.id == note));
    expect_rail(&app, (120, 30), &RAIL_ORDER, None);
}

/// The selected title's sweep asks for fast frames only while it moves
/// (T-1479): at rest, and off the hand rows, the page keeps its idle pace.
#[test]
fn the_title_sweep_asks_for_frames_only_while_it_moves() {
    use std::time::{Duration, Instant};
    let mut app = app_graphite(proofs(3));
    open_ticket(&mut app);
    select_open_hand(&mut app, "h2");
    render(&app, 120, 30);
    let at = |app: &App, ms: u64| {
        app.spin_epoch.set(Some(Instant::now() - Duration::from_millis(ms)));
        app.animating()
    };
    assert!(at(&app, 400), "mid-sweep");
    assert!(!at(&app, 2_500), "at rest");
    assert!(at(&app, 4_300), "the next sweep");
    while app.rail_hand().is_some() {
        key(&mut app, KeyCode::Up);
    }
    assert!(!at(&app, 400), "no hand selected");
}
