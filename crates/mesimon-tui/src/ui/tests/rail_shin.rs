//! The shin under a long notes list (T-1605): the rail leaves the shin the
//! rows of its tallest stage and the notes scroll in what is over them,
//! rather than filling the rail and putting the shin off the page. The
//! window holds still as the shin's animation changes, and a page too
//! short for the larger shin and a usable window steps down to the small
//! one, then keeps the notes whole.

use super::*;
use ratatui::crossterm::event::MouseEventKind;

/// T-3 (two sessions, the claude one first) with the description and
/// `count - 1` more notes, `note 1` …, in `profile`, the cursor on the
/// description.
fn app_notes(count: u128, profile: Profile) -> App {
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.notes.push(note_meta(300, "Many notes", "local"));
        for k in 1..count {
            t.notes.push(note_meta(300 + k, &format!("note {k}"), "agent:0000"));
        }
    }
    let mut app = App::for_test(b, Theme::new(Flavor::Graphite, profile));
    app.rich_keys = true;
    let at = notes_start(&app);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: at };
    app
}

/// The rail index of T-3's first note.
fn notes_start(app: &App) -> usize {
    app.rail_rows(ulid_n(3))
        .iter()
        .position(|r| matches!(r, crate::app::RailRow::Note(_)))
        .expect("the notes are on the rail")
}

/// The shin's rect on this frame, drawn at `w`×`h`.
fn shin_at(app: &App, w: u16, h: u16) -> (Vec<String>, Option<ratatui::layout::Rect>) {
    let lines = render(app, w, h);
    let rect = app.mascot.borrow().as_ref().map(|d| d.rect);
    (lines, rect)
}

/// Where `needle` is drawn on the rail of a `w`-column page, not in the
/// zone beside it.
fn rail_spot(lines: &[String], w: u16, needle: &str) -> (u16, u16) {
    let from = (w - super::super::ticket::WIDE_RAIL_W) as usize;
    for (y, line) in lines.iter().enumerate() {
        let rail: String = line.chars().skip(from).collect();
        if let Some(i) = rail.find(needle) {
            return (from as u16 + rail[..i].width() as u16, y as u16);
        }
    }
    panic!("{needle:?} is not on the rail: {lines:#?}");
}

/// Every row the notes draw (a note, a cue, the trailer) stands over the
/// shin, and none of its cells is a note's.
fn assert_clear(lines: &[String], shin: ratatui::layout::Rect) {
    for (y, line) in lines.iter().enumerate() {
        let rail: String = line.chars().skip(shin.x as usize).collect();
        let note_row = rail.contains("note ")
            || rail.contains("description")
            || rail.contains(" below")
            || rail.contains(" above");
        if note_row && !line.contains("n edit note") {
            assert!((y as u16) < shin.y, "a note row at {y} under the shin {shin:?}: {lines:#?}");
        }
    }
}

/// Eighteen notes on the 120-column page and on the wide page: the shin
/// stands under them at its own size, the notes window is cut over it
/// with its `↓` cue, and `j`/`k` and the wheel walk the notes through it
/// with the shin standing still.
#[test]
#[expect(clippy::manual_range_contains, reason = "keep the original regression assertion")]
fn many_notes_scroll_over_the_shin() {
    for (w, h, rows) in [(120u16, 30u16, 6u16), (140, 36, 9)] {
        let mut app = app_notes(18, Profile::TrueColor);
        let (lines, shin) = shin_at(&app, w, h);
        let shin = shin.unwrap_or_else(|| panic!("the shin at {w}x{h}: {lines:#?}"));
        assert_eq!(shin.height, rows, "its own size at {w}x{h}");
        assert_eq!(shin.bottom(), h - 2, "on the rail's foot at {w}x{h}");
        assert_clear(&lines, shin);
        let (window, _) = app.rail_measure.get();
        assert!(window >= 3 && window < 18, "a cut window at {w}x{h}: {window}");
        assert!(lines.iter().any(|l| l.contains("↓ ") && l.contains(" below")), "{lines:#?}");

        // Down through every note: the window follows the cursor, the shin
        // never moves and never goes under a note.
        let start = notes_start(&app);
        for step in 1..18 {
            press(&mut app, 'j');
            let (lines, at) = shin_at(&app, w, h);
            assert_eq!(at, Some(shin), "the shin stands still at step {step}: {lines:#?}");
            assert_eq!(app.rail_measure.get().0, window, "the window keeps its height");
            assert_clear(&lines, shin);
        }
        assert_eq!(app.screen, Screen::Ticket { ticket: ulid_n(3), rail_idx: start + 17 });
        let lines = render(&app, w, h);
        assert!(lines.iter().any(|l| l.contains("note 17 ")), "the last note: {lines:#?}");
        assert!(lines.iter().any(|l| l.contains("↑ ") && l.contains(" above")), "{lines:#?}");
        assert!(lines.iter().any(|l| l.contains("N new note")), "the trailer: {lines:#?}");

        // And back up with `k`, then down again with the wheel.
        for _ in 0..17 {
            press(&mut app, 'k');
            let (lines, at) = shin_at(&app, w, h);
            assert_eq!(at, Some(shin), "{lines:#?}");
            assert_clear(&lines, shin);
        }
        assert_eq!(app.screen, Screen::Ticket { ticket: ulid_n(3), rail_idx: start });
        // Three notches of the wheel over the rail: three notes down.
        for _ in 0..3 {
            let lines = render(&app, w, h);
            mouse(&mut app, MouseEventKind::ScrollDown, rail_spot(&lines, w, "description"));
            let (lines, at) = shin_at(&app, w, h);
            assert_eq!(at, Some(shin), "{lines:#?}");
            assert_clear(&lines, shin);
        }
        assert_eq!(app.screen, Screen::Ticket { ticket: ulid_n(3), rail_idx: start + 3 });
    }
}

/// The window's height is a fact of the page, not of what the shin acts
/// out: the same rows whatever the agent's state and wherever its
/// animation is, on both sizes.
#[test]
fn the_notes_window_holds_still_as_the_shin_animates() {
    let states = [
        SessionState::Running,
        SessionState::Idle { stop_reason: StopReason::EndTurn },
        SessionState::Failed { reason: FailReason::Server },
        SessionState::Sleeping,
    ];
    for (w, h) in [(120u16, 30u16), (140, 36)] {
        let mut app = app_notes(18, Profile::TrueColor);
        let (_, first) = shin_at(&app, w, h);
        let first = first.expect("the shin");
        let window = app.rail_measure.get();
        let mut heights = std::collections::BTreeSet::new();
        for state in &states {
            if let Some(s) = app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(31)) {
                s.state = state.clone();
            }
            for ms in [0u64, 400, 1_300, 2_900, 6_100] {
                let _ = render(&app, w, h);
                if let Some((key, _)) = app.creature_clock.get() {
                    let at = std::time::Instant::now() - std::time::Duration::from_millis(ms);
                    app.creature_clock.set(Some((key, at)));
                }
                let (lines, shin) = shin_at(&app, w, h);
                let shin = shin.unwrap_or_else(|| panic!("{state:?} at {ms}: {lines:#?}"));
                assert_eq!(app.rail_measure.get(), window, "{state:?} at {ms} on {w}x{h}");
                assert_eq!(shin.bottom(), first.bottom(), "its feet stay at {state:?}");
                assert_clear(&lines, shin);
                heights.insert(shin.height);
            }
        }
        assert!(heights.iter().all(|&r| r <= first.height), "{heights:?}");
    }
}

/// The wide page from tall to short: the larger shin while the notes keep a
/// usable window over it, then the small one, then none, never a window
/// shorter than the one the page would give with no shin at all.
#[test]
fn a_short_page_steps_the_shin_down_before_the_notes() {
    let mut seen = Vec::new();
    for h in (12u16..=40).rev() {
        let app = app_notes(18, Profile::TrueColor);
        let (lines, shin) = shin_at(&app, 140, h);
        let window = app.rail_measure.get().0;
        let bare = app_notes(18, Profile::Mono);
        let _ = render(&bare, 140, h);
        let whole = bare.rail_measure.get().0;
        match shin {
            Some(shin) => {
                assert!(window >= 3, "a usable window over the shin at {h}: {window}");
                assert_clear(&lines, shin);
            }
            None => assert_eq!(window, whole, "no shin, no rows kept for it at {h}"),
        }
        seen.push(shin.map(|r| r.height));
    }
    // Tall to short: the larger, then the small, then none, never back.
    let rank = |s: &Option<u16>| match s {
        Some(9) => 0,
        Some(6) => 1,
        None => 2,
        other => panic!("an unknown size {other:?}"),
    };
    assert!(seen.windows(2).all(|p| rank(&p[0]) <= rank(&p[1])), "{seen:?}");
    for want in [Some(9), Some(6), None] {
        assert!(seen.contains(&want), "{want:?} at some height: {seen:?}");
    }
}

/// A short list keeps its shin and every note: nothing is cut for a shin
/// that already has the room under the notes.
#[test]
fn a_short_list_is_not_cut_for_the_shin() {
    let app = app_notes(3, Profile::TrueColor);
    let (lines, shin) = shin_at(&app, 120, 30);
    let shin = shin.expect("the shin");
    assert_clear(&lines, shin);
    assert!(lines.iter().any(|l| l.contains("note 2 ")), "{lines:#?}");
    assert!(lines.iter().any(|l| l.contains("N new note")), "{lines:#?}");
    assert!(!lines.iter().any(|l| l.contains(" below")), "{lines:#?}");
}
