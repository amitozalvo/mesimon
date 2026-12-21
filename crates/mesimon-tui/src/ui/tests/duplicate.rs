use super::*;
use crate::app::duplicate::Row;
use crate::mouse::{Hit, Target};
use mesimon_core::board::WorkspaceStrategy;

fn open(theme: Theme, notes: bool, branch: bool) -> App {
    let mut board = Board::default();
    board.columns.push(Column::new("review", "a"));
    board.columns.push(Column::new("done", "b"));
    let mut source = ticket(41, "T-41", "Fix export timeout", "review", "a");
    if notes {
        source.notes.push(note_meta(90, "Reproduction", "local"));
    }
    if branch {
        source.workspace = Some(WorkspaceStrategy::Worktree);
    }
    board.tickets.push(source);
    board.tickets.push(ticket(42, "T-42", "Check CSV headers", "review", "b"));
    board.tickets.push(ticket(43, "T-43", "Update help", "done", "a"));
    board.sessions.push(session(
        1,
        ulid_n(41),
        SessionKind::Claude,
        SessionState::Exited { reason: ExitReason::Crashed },
    ));
    let mut app = App::for_test(board, theme);
    app.prefs.mouse = true;
    if branch {
        app.worktrees.push(
            serde_json::from_value(serde_json::json!({
                "ticket": ulid_n(41), "branch": "msmn/T-41-fix-export", "status": "attached",
                "merged": false, "conflict": false, "ahead": 1
            }))
            .unwrap(),
        );
    }
    press(&mut app, 'y');
    assert!(matches!(app.mode, Mode::Duplicate(_)));
    app
}

pub(super) fn checked(theme: Theme) -> App {
    let mut app = open(theme, true, true);
    app.handle_key(KeyCode::BackTab, KeyModifiers::SHIFT).unwrap();
    press(&mut app, ' ');
    app
}

fn graphite() -> Theme {
    Theme::new(Flavor::Graphite, Profile::TrueColor)
}

#[test]
fn golden_duplicate_frames() {
    let mut app = open(graphite(), true, true);
    golden("duplicate_name_80x24", &render(&app, 80, 24));
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE).unwrap();
    press(&mut app, ' ');
    golden("duplicate_notes_off_60x20", &render(&app, 60, 20));
    let mut app = checked(graphite());
    golden("duplicate_worktree_120x30", &render(&app, 120, 30));
    let Mode::Duplicate(d) = &mut app.mode else { unreachable!() };
    d.error = Some("Branch missing. Clear Worktree or cancel.".into());
    golden("duplicate_refused_80x24", &render(&app, 80, 24));
    let mut app = open(graphite(), true, true);
    app.on_paste(" — retry importing archived reports when the export times out").unwrap();
    golden("duplicate_long_80x24", &render(&app, 80, 24));
    golden("duplicate_no_notes_80x24", &render(&open(graphite(), false, true), 80, 24));
    golden("duplicate_unavailable_80x24", &render(&open(graphite(), true, false), 80, 24));

    app.handle_key(KeyCode::Char('u'), KeyModifiers::CONTROL).unwrap();
    app.on_paste("Retry export").unwrap();
    let source = app.worktrees[0].clone();
    app.handle_key(KeyCode::BackTab, KeyModifiers::SHIFT).unwrap();
    press(&mut app, ' ');
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    let copy = app.selected_ticket().unwrap();
    assert_eq!(copy.title, "Retry export");
    // The fake mints the ticket. Supply the Git worker's first flags sample.
    let branch = mesimon_core::command::WorktreeItem {
        ticket: copy.id,
        status: "evicted".into(),
        branch: "msmn/T-999-retry-export".into(),
        ..source.clone()
    };
    app.worktrees = vec![source, branch];
    golden("duplicate_created_80x24", &render(&app, 80, 24));
    let mark =
        |app: &App| render(app, 80, 24).into_iter().find(|r| r.contains("Retry export")).unwrap();
    assert!(mark(&app).contains("⎇↑"));
    app.worktrees[1].ahead = 0;
    assert!(mark(&app).contains("⎇-"));
}

#[test]
fn duplicate_fixed_frame_click_targets_cursor_and_in_flight_chrome() {
    let mut app = open(graphite(), true, true);
    let mut terminal = Terminal::new(TestBackend::new(60, 20)).unwrap();
    terminal.draw(|f| super::super::draw(f, &app)).unwrap();
    let pos = terminal.backend().cursor_position();
    assert!(
        matches!(app.hits.borrow().at(pos.x, pos.y), Hit::Spot(s) if s.target == Target::Field {cursor_x:pos.x})
    );
    let rect = app.frames.borrow()[0];
    let anchor = app.dialog_anchor().unwrap();
    assert_eq!(rect.y, anchor.bottom() + 1);
    for row in [1, 2] {
        let at = (rect.x + 3, rect.y + 1 + row);
        assert!(
            matches!(app.hits.borrow().at(at.0, at.1), Hit::Spot(s) if s.target==Target::Row(row as usize))
        );
        click(&mut app, at);
        let buf = cells(&app, 60, 20);
        assert_eq!(app.frames.borrow()[0], rect);
        assert_eq!(buf[at].bg, app.theme.selected_bg.unwrap());
    }
    let Mode::Duplicate(d) = &mut app.mode else { unreachable!() };
    assert!(!d.notes && d.worktree && d.focus == Row::Worktree);
    d.unavailable = Some("branch missing".into());
    let buf = cells(&app, 60, 20);
    assert_eq!(buf[(rect.x + 15, rect.y + 3)].fg, app.theme.err);
    assert!(lines_of(&buf).join("\n").contains("Uncommitted edits"));
    click(&mut app, (pos.x - 1, pos.y));
    assert!(app.text_field());
    let Mode::Duplicate(d) = &mut app.mode else { unreachable!() };
    d.unavailable = None;
    d.copying = true;
    let held = render(&app, 60, 20).join("\n");
    assert!(held.contains("Copying…") && !held.contains("enter duplicate"), "{held}");
    assert_eq!(app.frames.borrow()[0], rect);
    assert!(!matches!(app.hits.borrow().at(pos.x, pos.y), Hit::Spot(_)));
    app.board_prefs.set_board_view(crate::prefs::BoardView::Table);
    render(&app, 60, 20);
    assert_eq!(app.frames.borrow()[0].y, 7);
}
