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
        let shown = cells(&app, w, h);
        let lines = lines_of(&shown);
        let page = lines.join("\n");
        assert_eq!(marked_rail_reason(&shown).as_deref(), Some("Which width?"), "{page}");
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
    select_first_session(&mut app);
    render(&app, 80, 24);
    select_open_hand(&mut app, "h2");
    let shown = cells(&app, 80, 24);
    let narrow = lines_of(&shown);
    assert_eq!(marked_rail_reason(&shown).as_deref(), Some(REASONS[1]));
    transcript_head(&narrow, REASONS[1]);
}

/// A raise appended to NEEDS YOU while the cursor reads a note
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
    expect_rail(&app, (120, 30), &REASONS, None);
}

/// Motion off keeps a resting ticket from scheduling animation redraws.
#[test]
fn the_selected_question_books_no_animation_wake_with_motion_off() {
    let mut app = app_graphite(proofs(3));
    open_ticket(&mut app);
    select_open_hand(&mut app, "h2");
    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let mut draw = |app: &App| {
        crate::frame_clock::collect(|| {
            terminal.draw(|f| crate::ui::draw(f, app)).unwrap();
        })
        .1
    };
    app.seed_pref(|p| p.crown_lightning = false);
    let next = draw(&app);
    assert!(next.is_none_or(|d| d.as_millis() >= 1_000), "a still surface woke: {next:?}");
}

/// The rail's selected hand row (the person, accepting phase 1): marked by
/// the row's highlight alone, as a session's or a note's is. It keeps its
/// own `!` while open and `¡` once lowered, never a `›`, and `X` lowers the
/// id the highlighted row names.
#[test]
fn the_selected_hand_row_wears_the_highlight_and_its_own_mark_only() {
    for (w, h) in SIZES {
        let mut app = app_graphite(proofs(3));
        open_ticket(&mut app);
        select_open_hand(&mut app, "h2");
        for (state, mark) in [("open", '!'), ("lowered", '¡')] {
            let frame = cells(&app, w, h);
            assert_eq!(marked_rail_reason(&frame).as_deref(), Some(REASONS[1]), "{state}");
            let (_, x, y) = rail_entries(&frame).into_iter().find(|e| e.0 == REASONS[1]).unwrap();
            let row: String = (x - 2..x).map(|c| frame[(c, y)].symbol()).collect();
            assert_eq!(row, format!("{mark} "), "{state} row at {w}x{h}");
            let rail =
                lines_of(&frame)[y as usize].chars().skip(x as usize - 4).collect::<String>();
            assert!(!rail.contains('›'), "{state}: {rail}");
            assert_eq!(Some(frame[(x - 2, y)].bg), app.theme.selected_bg, "{state} highlight");
            if state == "open" {
                key(&mut app, KeyCode::Char('X'));
                assert_eq!(app.open_hand_ids(ulid_n(5)), ["h1", "h3"]);
            }
        }
    }
}
