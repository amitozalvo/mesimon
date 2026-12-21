//! T-2017. Enable automatic boxes only in these fixtures.
use super::*;
use crate::app::{EditorPurpose, LinkTarget};
use ratatui::crossterm::event::MouseButton;

const STORY: &str = "## Summary\n- [x] T-2\n- [ ] T-7\n- [ ] Approve T-2";

fn story(body: &str) -> App {
    let mut board = fixture_archived();
    board.sessions.clear();
    board.tickets[0].notes.push(note_meta(90, "Launch", "local"));
    board.tickets[1].title = "Prepare launch".into();
    board.tickets[1].notes.push(note_meta(91, "Plan", "local"));
    board.tickets[6].title = "Doctor T-4 **plain** https://example.org/long-path with a long title to wrap on a narrow screen".into();
    let mut app = App::for_test_noted(
        board,
        Theme::new(Flavor::Graphite, Profile::TrueColor),
        &[(ulid_n(90), body), (ulid_n(91), "## Summary\n- [x] ready")],
    );
    app.enable_subtasks();
    app.poll_summaries();
    app.poll_key_resolve();
    app.summary_pulses.clear();
    app.peek = true;
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    app
}

fn page(app: &mut App) {
    let ticket = ulid_n(1);
    let rail_idx = app
        .rail_rows(ticket)
        .iter()
        .position(|r| matches!(r, crate::app::RailRow::Note(_)))
        .unwrap();
    app.screen = Screen::Ticket { ticket, rail_idx };
}

#[test]
fn golden_subtask_frames() {
    for (w, h) in [(80, 24), (120, 30)] {
        let mut app = story(STORY);
        let frame = |name: &str, app: &App| {
            let buf = cells(app, w, h);
            assert!(buf
                .content
                .iter()
                .all(|c| c.fg != app.theme.attn && c.underline_color != crate::rich::GENERATED));
            golden(&format!("subtasks_{name}_{w}x{h}"), &lines_of(&buf));
        };
        frame("board", &app);
        app.board_prefs.set_board_view(crate::prefs::BoardView::Table);
        frame("table", &app);
        app.handle_key(KeyCode::Char('j'), KeyModifiers::CONTROL).unwrap();
        press(&mut app, 'j');
        frame("dialog", &app);
        app.mode = Mode::Normal;
        if w == 80 {
            app.handle_key(KeyCode::Tab, KeyModifiers::NONE).unwrap();
            assert!(matches!(&app.mode, Mode::Editor(ed) if ed.reading));
        } else {
            page(&mut app);
        }
        frame("note", &app);
        let text = render(&app, w, h).join("\n");
        assert!(text.contains("[✓] T-7 Doctor") && text.contains("archived"), "{text}");
    }
}

#[test]
fn note_links_and_selection_ignore_generated_words() {
    for reader in [false, true] {
        let mut app = story(STORY);
        page(&mut app);
        if reader {
            let mut ed = editor_on(
                EditorPurpose::Note { ticket: ulid_n(1), note: Some(ulid_n(90)) },
                "Launch",
                STORY,
            );
            ed.opened_rev = Some(1);
            ed.reading = true;
            ed.reader = Some(crate::app::Reader::default());
            let targets: Vec<_> =
                app.reader_links(&ed).iter().map(|(_, l)| l.target.clone()).collect();
            assert_eq!(targets, [LinkTarget::Ticket(ulid_n(2)), LinkTarget::Ticket(ulid_n(7))]);
            app.mode = Mode::Editor(ed);
        }
        let rows = render(&app, 120, 30);
        let (x, y) = spot_of(&rows, "T-7 Doctor T-4 **plain**");
        let title = (x + 11, y);
        app.pointer.set(Some(title));
        render(&app, 120, 30);
        assert!(app.tip_pointed.borrow().is_none());
        app.selection.set(Some(((x, y), (x + 40, y))));
        render(&app, 120, 30);
        assert_eq!(&*app.selected_text.borrow(), "T-7");
        app.selection.set(None);
        app.pointer.set(Some((x, y)));
        render(&app, 120, 30);
        assert!(
            matches!(app.tip_pointed.borrow().as_ref().map(|p| &p.3.target), Some(LinkTarget::Ticket(t)) if *t == ulid_n(7))
        );
        if let Mode::Editor(ed) = &app.mode {
            assert_eq!(ed.body.as_str(), STORY);
        }
        tip::mouse_press(&mut app, MouseButton::Left, KeyModifiers::CONTROL, (x, y));
        assert_eq!(app.ticket_page(), Some(ulid_n(7)));
    }
}

#[test]
fn automatic_rows_open_the_child_and_only_manual_rows_offer_a_tick() {
    let mut app = story(STORY);
    app.open_summary();
    let rows = render(&app, 120, 30);
    assert!(!rows.join("\n").contains("space tick"));
    assert!(rows.join("\n").contains("enter ticket"));
    press(&mut app, ' ');
    assert!(!app.ticket_summary(ulid_n(1)).unwrap().rows[0].done);
    press(&mut app, 'j');
    press(&mut app, 'j');
    let rows = render(&app, 120, 30);
    click(&mut app, spot_of(&rows, "space tick"));
    assert_eq!(app.ticket_summary(ulid_n(1)).unwrap().count.done, 2);
    let rows = render(&app, 120, 30);
    let (x, y) = spot_of(&rows, "│ [✓] T-7  Doctor");
    click(&mut app, (x + 6, y));
    assert_eq!(app.ticket_page(), Some(ulid_n(7)));
}

#[test]
fn missing_and_self_rows_jump_to_their_source_and_note_layout_tracks_answers() {
    let mut app = story("## Summary\n- [x] T-404\n- [x] T-1\n- [ ] T-2");
    page(&mut app);
    let text = render(&app, 120, 30).join("\n");
    assert!(
        text.contains("[ ] T-404 unavailable") && text.contains("[ ] T-1 this ticket"),
        "{text}"
    );
    app.remember_note(ulid_n(91), 1, Some("## Summary\n- [ ] open".into()));
    assert!(render(&app, 120, 30).join("\n").contains("Prepare launch 0/1"));
    for idx in [0, 1] {
        app.mode = Mode::Summary { ticket: ulid_n(1), idx };
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
        assert_eq!(app.summary_jump.get(), Some((ulid_n(90), idx + 1)));
    }
}

#[test]
fn the_live_key_opens_its_page_on_each_surface() {
    for view in ["card", "table", "dialog", "note", "reader"] {
        let mut app = story(STORY);
        match view {
            "table" => app.board_prefs.set_board_view(crate::prefs::BoardView::Table),
            "dialog" => app.open_summary(),
            "note" => page(&mut app),
            "reader" => {
                app.handle_key(KeyCode::Tab, KeyModifiers::NONE).unwrap();
            }
            _ => {}
        }
        let rows = render(&app, 120, 30);
        let (mut x, y) = spot_of(
            &rows,
            match view {
                "dialog" => "│ [ ] T-2",
                "reader" => "[ ] T-2 Prepare",
                _ => "[ ] T-2",
            },
        );
        x += if view == "dialog" { 6 } else { 4 };
        app.pointer.set(Some((x, y)));
        render(&app, 120, 30);
        assert!(
            matches!(app.tip_pointed.borrow().as_ref().map(|p| &p.3.target), Some(LinkTarget::Ticket(t)) if *t == ulid_n(2)),
            "{view}"
        );
        click(&mut app, (x, y));
        assert_eq!(app.ticket_page(), Some(ulid_n(2)), "{view}");
    }
    let mut app = story(STORY);
    app.open_summary();
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(app.ticket_page(), Some(ulid_n(2)));
}

#[test]
fn pending_archive_reflows_in_place_and_the_editor_has_only_source() {
    let mut app = story(STORY);
    let body = "## Summary\n- [x] T-404\n- [ ] T-2";
    app.remember_note(ulid_n(90), 1, Some(body.into()));
    page(&mut app);
    assert!(render(&app, 120, 30).join("\n").contains("[ ] T-404 pending"));
    assert!(app.poll_key_resolve());
    assert!(render(&app, 120, 30).join("\n").contains("[ ] T-404 unavailable"));
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert!(matches!(&app.mode, Mode::Editor(ed) if !ed.reading && ed.body.as_str() == STORY));
}

#[test]
fn saving_a_mixed_edit_returns_to_the_resolved_reader() {
    let mut app = story(STORY);
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE).unwrap();
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    let Mode::Editor(ed) = &mut app.mode else { panic!("not editing") };
    assert_eq!(ed.body.as_str(), STORY);
    let edited = STORY.replace("T-2\n", "T-2: manual\n");
    ed.body = crate::text::TextArea::from_text(&edited, mesimon_core::board::NOTE_MAX_BYTES);
    app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL).unwrap();
    let text = render(&app, 120, 30).join("\n");
    assert!(text.contains("[✓] T-2: manual") && text.contains("[✓] T-7 Doctor"), "{text}");
    assert!(matches!(&app.mode, Mode::Editor(ed) if ed.reading && ed.body.as_str() == edited));
}
