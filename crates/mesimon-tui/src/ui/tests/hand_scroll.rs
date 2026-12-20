//! Manual reading begins on the first input that moves the asker's transcript.
use super::*;
use crate::mouse::{Hit, Target};
use ratatui::crossterm::event::MouseEventKind::{ScrollDown, ScrollUp};

fn no_lower(app: &App, buf: &Buffer) {
    assert!(!lines_of(buf).join("\n").contains("X dismiss"));
    let hits = app.hits.borrow();
    assert!(!buf.area.positions().any(|p| matches!(hits.at(p.x, p.y),
        Hit::Spot(s) if s.target == Target::Key(mesimon_core::keymap::Key::Char('X')))));
}

#[test]
fn wheel_reads_the_working_askers_history_by_one_wheel_step() {
    for (w, h) in SIZES {
        let mut board = proofs(3);
        board.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().state =
            SessionState::Running;
        let (mut app, sent) =
            App::for_test_logged(board, Theme::new(Flavor::Green, Profile::TrueColor), false);
        open_ticket(&mut app);
        select_open_hand(&mut app, "h3");
        app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
        let ask = cells(&app, w, h);
        let at = spot_of(&preview(&ask), REASONS[2]);
        let first = app.preview.view.get();
        assert!(first.offset >= 3);
        let count = sent.borrow().len();
        mouse(&mut app, ScrollUp, at);
        let agent = cells(&app, w, h);
        assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
        assert_eq!(app.preview.view.get().offset, first.offset - 3);
        let words = preview(&agent).join("\n");
        assert!(words.contains("Accent sample") || words.contains(REASONS[2]), "{words}");
        no_lower(&app, &agent);
        if w == 120 {
            let question = spot_of(&preview(&agent), REASONS[2]);
            let (_, before_head) = spot_of(&preview(&ask), "PREVIEW");
            let (_, after_head) = spot_of(&preview(&agent), "PREVIEW");
            assert_eq!(question.1 - after_head, at.1 - before_head + 3);
            let ink = |buf: &Buffer| {
                (0..REASONS[2].width() as u16)
                    .map(|i| buf[(question.0 + i, question.1)].style())
                    .collect::<Vec<_>>()
            };
            for ms in [0, 600, 1200, 1800] {
                shimmer::clock(&mut app, ms);
                assert_eq!(ink(&cells(&app, w, h)), ink(&agent));
            }
            assert!(jump_control(&app, &agent).0.is_some());
        }
        key(&mut app, KeyCode::Char('X'));
        assert_eq!(app.open_hand_ids(ulid_n(5)), ["h1", "h2", "h3"]);
        for command in &sent.borrow()[count..] {
            assert!(
                !["LowerHand", "Prompt", "KillSession", "FocusStart"]
                    .iter()
                    .any(|action| command.starts_with(action)),
                "{command}"
            );
        }
    }
}

#[test]
fn both_braces_move_half_the_measured_page_from_the_selected_question() {
    for (w, h) in SIZES {
        for down in [false, true] {
            let mut app = proof_reader("h3");
            let ask = cells(&app, w, h);
            transcript_head(&preview(&ask), REASONS[2]);
            let v = app.preview.view.get();
            let step = (v.page / 4).max(1);
            let expected =
                if down { (v.offset + step).min(v.max) } else { v.offset.saturating_sub(step) };
            assert_ne!(expected, v.offset);
            page(&mut app, if down { '}' } else { '{' });
            let reading = cells(&app, w, h);
            assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
            assert_eq!(app.preview.view.get().offset, expected);
            let words = preview(&reading).join("\n");
            assert!(
                words.contains(if down { "Release" } else { "Accent" })
                    || words.contains(REASONS[2]),
                "{words}"
            );
            no_lower(&app, &reading);
        }
    }
}

#[test]
fn scrolling_across_another_native_raise_keeps_the_agent_until_an_explicit_pick() {
    let mut app = proof_reader("h1");
    let mut frame = cells(&app, 120, 30);
    for _ in 0..20 {
        let rows = preview(&frame);
        if rows.iter().any(|l| l.contains(REASONS[2])) {
            assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
            no_lower(&app, &frame);
            let (_, x, y) =
                rail_entries(&frame).into_iter().find(|(s, _, _)| s == REASONS[0]).unwrap();
            click(&mut app, (x, y));
            let picked = cells(&app, 120, 30);
            assert_eq!(app.selected_hand(ulid_n(5)), Some("h1"));
            transcript_head(&preview(&picked), REASONS[0]);
            return;
        }
        let at = spot_of(&rows, "PREVIEW");
        mouse(&mut app, ScrollDown, (at.0, at.1 + 2));
        frame = cells(&app, 120, 30);
    }
    panic!("scrolling the conversation never passed its second native raise");
}

#[test]
fn wheel_over_a_hand_row_walks_the_rail() {
    let mut app = proof_reader("h2");
    let ask = cells(&app, 120, 30);
    let (_, x, y) = rail_entries(&ask).into_iter().find(|(s, _, _)| s == REASONS[1]).unwrap();
    mouse(&mut app, ScrollUp, (x, y));
    app.poll_page_transcript();
    let next = cells(&app, 120, 30);
    assert_eq!(app.selected_hand(ulid_n(5)), Some("h1"));
    transcript_head(&preview(&next), REASONS[0]);
}

#[test]
fn scrolling_a_retained_row_reads_its_asker_and_keeps_the_closure() {
    let mut app = proof_reader("h3");
    let size = (120, 30);
    cells(&app, size.0, size.1);
    // Lowered elsewhere, its row kept (`X` takes it away, T-1962).
    app.lower_elsewhere(ulid_n(5), "h3");
    let closed = cells(&app, size.0, size.1);
    let rows = preview(&closed);
    assert!(rows.join("\n").contains("lowered by you"));
    let v = app.preview.view.get();
    mouse(&mut app, ScrollDown, spot_of(&rows, REASONS[2]));
    let reading = cells(&app, size.0, size.1);
    assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
    assert_eq!(app.preview.view.get().offset, v.offset + 3);
    assert!(preview(&reading).join("\n").contains("Release"));
    assert!(rail_entries(&reading).iter().any(|(words, _, _)| words == REASONS[2]));
    assert_eq!(app.open_hand_ids(ulid_n(5)), ["pre", "h1", "h2", "post"]);
}
