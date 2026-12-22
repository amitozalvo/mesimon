//! T-2017. Change the board or the delivery order, keeping the source note fixed.
use super::*;
use crate::app::summary::SummaryChild;
use mesimon_core::summary::Subtasks;
use ulid::Ulid;

fn story(text: &str) -> App {
    let (mut app, _) = app_with_notes_state(None, &[(90, text)]);
    assert!(app.poll_summaries());
    app
}

fn change(app: &mut App, command: Command) {
    assert!(matches!(app.client.request(command).unwrap(), Response::Ok));
    app.refresh().unwrap();
}

fn first(app: &App) -> SummaryRow {
    app.ticket_summary(Ulid(1)).unwrap().rows.remove(0)
}

#[test]
fn only_whole_keys_follow_the_live_board_and_the_source_stays_literal() {
    let text = "## Summary\n- [x] T-2\n- [ ] T-3\n- [x] T-3: title\n- [x] T-1";
    let (mut off, _) = app_with_notes_state(None, &[(90, text)]);
    off.subtasks = Subtasks::Off;
    off.poll_summaries();
    let raw = off.ticket_summary(Ulid(1)).unwrap();
    assert_eq!(raw.count.done, 3);
    assert!(raw.rows.iter().all(|row| row.child.is_none()));

    let mut app = story(text);
    let resolved = app.ticket_summary(Ulid(1)).unwrap();
    assert_eq!(resolved.count.done, 2);
    assert_eq!(resolved.rows[0].text, "T-2");
    assert!(!resolved.rows[0].done);
    assert!(resolved.rows[1].done);
    assert!(resolved.rows[2].child.is_none());
    assert_eq!(resolved.rows[3].child, Some(SummaryChild::ThisTicket));
    change(&mut app, Command::MoveTicket { id: Ulid(2), column: "done".into(), before: None });
    assert!(first(&app).done);
    let mut board = (*app.board).clone();
    board.column_mut("doing").unwrap().settings.requires_merge = true;
    board.ticket_mut(Ulid(2)).unwrap().title = "new title".into();
    app.absorb(Snapshot {
        board,
        archive_generation: app.archive_generation,
        ..Default::default()
    });
    assert!(!first(&app).done, "a merge gate disables the last-column fallback");
    assert!(
        matches!(first(&app).child, Some(SummaryChild::Linked { title, .. }) if &*title == "new title")
    );
    assert!(app.summary_wanted.is_empty());
}

#[test]
fn helper_boxes_never_supply_a_nested_count_or_request_an_archived_child() {
    let mut board = board_three_columns();
    board.tickets[0].notes.push(note_meta(90, 1, "local"));
    board.tickets[1].notes.push(note_meta(91, 1, "local"));
    let mut helper = note_meta(92, 1, "agent");
    helper.helper = Some("Review".into());
    board.tickets[1].notes.push(helper);
    let mut app = App::for_test_noted(
        board,
        theme(),
        &[
            (Ulid(90), "# Summary\n- [ ] T-2"),
            (Ulid(91), "# Summary\n- [x] ready"),
            (Ulid(92), "# Summary\n- [ ] T-99"),
        ],
    );
    app.poll_summaries();
    assert!(matches!(first(&app).child, Some(SummaryChild::Linked { nested: Some((1, 1)), .. })));
    assert!(app.summary_wanted.is_empty());
    assert!(app.note_subtasks(Ulid(92), 1).1.is_empty());
}

#[test]
fn archive_delete_undo_and_snooze_recompute_without_a_note_edit() {
    let id = Ulid(2);
    let mut app = story("## Summary\n- [ ] T-2");
    change(&mut app, Command::ArchiveTicket { id });
    assert_eq!(first(&app).child, Some(SummaryChild::Pending));
    assert!(app.poll_key_resolve());
    assert!(first(&app).done);
    assert!(matches!(
        first(&app).child,
        Some(SummaryChild::Linked { archived: true, snoozed: false, .. })
    ));
    change(&mut app, Command::DeleteTicket { id, discard_worktree: false });
    assert!(!first(&app).done, "no stale tick during lookup");
    assert!(app.poll_key_resolve(), "a miss settles the row too");
    assert_eq!(first(&app).child, Some(SummaryChild::Unavailable));
    change(&mut app, Command::RestoreTicket { id });
    assert!(!app.key_cache.contains_key("T-2"));
    assert!(matches!(first(&app).child, Some(SummaryChild::Linked { archived: false, .. })));
    change(&mut app, Command::SnoozeTicket { id, until: 2000, needs_you: false });
    assert!(app.poll_key_resolve());
    assert!(!first(&app).done);
    assert!(matches!(
        first(&app).child,
        Some(SummaryChild::Linked { archived: false, snoozed: true, .. })
    ));
    let mut settings = app.board.column("todo").unwrap().settings.clone();
    settings.requires_merge = true;
    change(&mut app, Command::SetColumnSettings { name: "todo".into(), settings });
    assert!(first(&app).done, "a snooze keeps the column's result");
    assert!(!app.poll_key_resolve());
}

#[test]
fn promoted_aliases_land_by_requested_spelling_and_leave_on_restore() {
    let id = Ulid(2);
    let alias = mesimon_core::team::provisional_key_wide(id, 12).to_ascii_uppercase();
    let mut app = story(&format!("## Summary\n- [ ] {alias}"));
    change(&mut app, Command::ArchiveTicket { id });
    assert!(app.poll_key_resolve());
    assert_eq!(app.key_ticket(&alias), Some(id));
    assert!(!app.key_cache.contains_key("T-2"));
    assert!(first(&app).done);
    let other = alias.to_ascii_lowercase();
    app.key_cache.insert(other.clone(), CachedKey::default());
    change(&mut app, Command::UnarchiveTicket { id });
    assert!(!app.key_cache.contains_key(&alias) && !app.key_cache.contains_key(&other));
    assert_eq!(app.key_ticket(&alias), Some(id));
    assert!(!first(&app).done);
}

#[test]
fn idle_snapshots_frames_and_prose_never_ask_for_keys_or_bodies() {
    let text = "## Summary\n- [ ] T-2\n- [x] T-404\n- [ ] T-55: title\n- [ ] see T-77";
    let (mut app, sent) = app_with_notes_state(None, &[(90, text)]);
    app.poll_summaries();
    app.want_key("T-99"); // An ordinary reader previously asked for this mention.
    assert!(app.poll_key_resolve());
    assert!(app.key_cache.contains_key("T-99"));
    app.refresh().unwrap(); // The initial landing publishes desktop settings once.
    sent.borrow_mut().clear();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
    for _ in 0..4 {
        app.refresh().unwrap();
        for _ in 0..20 {
            terminal.draw(|frame| crate::ui::draw(frame, &app)).unwrap();
            assert_eq!(app.ticket_summary(Ulid(1)).unwrap().count.done, 0);
            assert!(!app.poll_summaries());
            assert!(!app.poll_key_resolve());
        }
    }
    assert!(sent.borrow().iter().all(|s| s == "Snapshot"), "{:?}", sent.borrow());
    change(&mut app, Command::ArchiveTicket { id: Ulid(2) });
    assert!(app.poll_key_resolve());
    let sent = sent.borrow();
    let reads: Vec<_> = sent.iter().filter(|s| s.contains("ResolveTicketKeys")).collect();
    assert_eq!(reads.len(), 1);
    assert!(reads[0].contains("T-2") && reads[0].contains("T-404"));
    assert!(!["T-55", "T-77", "T-99"].iter().any(|k| reads[0].contains(k)));
    assert!(!sent.iter().any(|s| s.contains("ReadNote") || s.contains("ArchivedTickets")));
}

#[test]
fn duplicate_references_share_one_lookup_and_batches_stay_bounded() {
    use mesimon_core::command::RESOLVE_KEYS_MAX;
    let mut text = String::from("## Summary\n- [ ] T-99\n");
    for n in 99..=99 + RESOLVE_KEYS_MAX {
        text.push_str(&format!("- [x] T-{n}\n"));
    }
    let mut app = story(&text);
    assert_eq!(app.summary_wanted.len(), RESOLVE_KEYS_MAX + 1);
    assert!(app.poll_key_resolve());
    assert_eq!(app.key_cache.len(), RESOLVE_KEYS_MAX);
    assert_eq!(app.summary_wanted.len(), 1);
    assert!(app.poll_key_resolve());
    assert!(!app.poll_key_resolve());
    let rows = app.ticket_summary(Ulid(1)).unwrap().rows;
    assert_eq!(rows.len(), RESOLVE_KEYS_MAX + 2);
    assert!(rows.iter().all(|r| !r.done && r.child == Some(SummaryChild::Unavailable)));
}

#[test]
fn held_archive_rows_only_supply_facts_from_the_current_generation() {
    let mut app = story("## Summary\n- [ ] T-2");
    let id = Ulid(2);
    change(&mut app, Command::ArchiveTicket { id });
    app.mode = Mode::Archived { idx: 0 };
    assert!(app.poll_archive());
    assert!(first(&app).done);
    app.refresh().unwrap();
    assert!(first(&app).done, "same archive while the page refreshes");
    app.client.request(Command::UnarchiveTicket { id }).unwrap();
    change(&mut app, Command::SnoozeTicket { id, until: 2000, needs_you: false });
    assert_eq!(first(&app).child, Some(SummaryChild::Pending));
    assert!(!first(&app).done);
    assert!(app.poll_archive());
    assert!(matches!(first(&app).child, Some(SummaryChild::Linked { snoozed: true, .. })));
    assert!(!first(&app).done);
    assert!(!app.poll_key_resolve());
}

#[test]
fn leaving_the_archive_after_a_restore_resolves_the_remaining_child() {
    let mut app = story("## Summary\n- [ ] T-2\n- [ ] T-3");
    change(&mut app, Command::ArchiveTicket { id: Ulid(2) });
    change(&mut app, Command::ArchiveTicket { id: Ulid(3) });
    app.mode = Mode::Archived { idx: 0 };
    assert!(app.poll_archive());
    assert_eq!(app.ticket_summary(Ulid(1)).unwrap().count.done, 2);

    let hold = hold_background(&mut app);
    change(&mut app, Command::UnarchiveTicket { id: Ulid(3) });
    assert_ne!(app.archive.as_ref().unwrap().generation, app.archive_generation);
    assert!(!app.poll_archive());
    assert_eq!(first(&app).child, Some(SummaryChild::Pending));
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    assert!(matches!(app.mode, Mode::Normal));
    settle_after_exit(&mut app, &hold);
    assert!(!app.board.ticket(Ulid(3)).unwrap().is_archived(), "keep the restored ticket");
}

#[test]
fn leaving_a_newly_archived_page_resolves_the_retained_child() {
    let mut app = story("## Summary\n- [ ] T-2");
    let id = Ulid(2);
    app.screen = Screen::Ticket { ticket: id, rail_idx: 0 };
    let hold = hold_background(&mut app);
    change(&mut app, Command::ArchiveTicket { id });
    let held = app.archive.as_ref().unwrap();
    assert!(held.stale && held.generation.is_none() && held.inserted.contains(&id));
    assert_eq!(first(&app).child, Some(SummaryChild::Pending));
    press(&mut app, 'q');
    assert!(matches!(app.screen, Screen::Board));
    settle_after_exit(&mut app, &hold);
}

fn settle_after_exit(app: &mut App, hold: &std::rc::Rc<std::cell::RefCell<Hold>>) {
    release(hold); // The full archive arrived after closing the view.
    for _ in 0..3 {
        app.poll_archive();
        app.poll_key_resolve();
        if !hold.borrow().replies.is_empty() {
            release(hold);
        }
    }
    let row = first(app);
    assert!(
        row.done && matches!(row.child, Some(SummaryChild::Linked { archived: true, .. })),
        "idle board left T-2 at {row:?}"
    );
    assert!(app.board.ticket(Ulid(2)).is_none());
    assert!(app.key_cache.contains_key("T-2"));
    assert_eq!(hold.borrow().asks, 2, "one full archive and one key lookup");
}

#[test]
fn leaving_a_fresh_archive_keeps_the_tick_and_pr_link_without_a_lookup() {
    let mut app = story("## Summary\n- [ ] T-2");
    let id = Ulid(2);
    change(&mut app, Command::ArchiveTicket { id });
    app.mode = Mode::Archived { idx: 0 };
    assert!(app.poll_archive());
    let url = "https://github.com/org/repo/pull/42";
    app.archive.as_mut().unwrap().prs.push(mesimon_core::command::PrItem {
        ticket: id,
        url: url.into(),
        ..Default::default()
    });
    app.refresh_pr_links();
    let hold = hold_background(&mut app);
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    for _ in 0..3 {
        assert!(!app.poll_archive());
        assert!(!app.poll_key_resolve());
        assert!(first(&app).done);
        assert_eq!(app.page_links(id, "see #42")[0].1.target, LinkTarget::Url(url.into()));
    }
    assert_eq!(hold.borrow().asks, 0);
}

#[test]
fn late_hits_and_misses_are_discarded_and_only_current_rows_retry() {
    let mut app = story("## Summary\n- [ ] T-2\n- [ ] T-404");
    let id = Ulid(2);
    change(&mut app, Command::ArchiveTicket { id });
    let hold = hold_background(&mut app);
    assert!(!app.poll_key_resolve());
    change(&mut app, Command::DeleteTicket { id, discard_worktree: false });
    release(&hold);
    assert!(!app.poll_key_resolve());
    assert!(app.key_cache.is_empty(), "discard the whole stale batch");
    assert_eq!(first(&app).child, Some(SummaryChild::Pending));
    assert!(!app.poll_key_resolve());
    assert_eq!(hold.borrow().asks, 1, "wait for the snapshot before retrying");
    app.poll_snapshot().unwrap();
    assert!(!app.poll_key_resolve());
    release(&hold);
    assert!(app.poll_key_resolve());
    assert_eq!(first(&app).child, Some(SummaryChild::Unavailable));

    change(&mut app, Command::RestoreTicket { id });
    change(&mut app, Command::ArchiveTicket { id });
    assert!(!app.poll_key_resolve());
    // A miss from a momentary restore can arrive between identical snapshots.
    hold.borrow_mut().replies.front_mut().unwrap().0 = Ok(Response::TicketKeys {
        found: Vec::new(),
        archive_generation: app.archive_generation.map(|g| g ^ 1),
    });
    release(&hold);
    assert!(!app.poll_key_resolve());
    assert!(!app.key_cache.contains_key("T-2"));
    app.poll_snapshot().unwrap();
    app.remember_summary(Ulid(90), 1, Some("## Summary\n- [ ] T-2: prose"));
    assert!(!app.poll_key_resolve());
    assert_eq!(hold.borrow().asks, 3, "withdraw both keys on edit");
}

#[test]
fn reconnect_drops_inflight_answers_even_if_both_daemons_have_the_same_token() {
    let mut app = story("## Summary\n- [ ] T-2");
    change(&mut app, Command::ArchiveTicket { id: Ulid(2) });
    let generation = app.archive_generation;
    let hold = hold_background(&mut app);
    assert!(!app.poll_key_resolve());
    app.daemon_down = true;
    app.refresh().unwrap();
    assert_eq!(app.archive_generation, generation);
    assert!(app.key_asking.is_none());
    release(&hold);
    assert!(!app.poll_key_resolve(), "drop the prior connection's reply");
    assert_eq!(hold.borrow().asks, 2);
    assert!(!first(&app).done);
    release(&hold);
    assert!(app.poll_key_resolve());
    assert!(first(&app).done);
    app.forget_key_cache();
    assert!(app.archive_generation.is_none());
    assert!(app.key_cache.is_empty());
    assert_eq!(first(&app).child, Some(SummaryChild::Pending));
}

#[test]
fn manual_tick_in_a_mixed_story_keeps_the_child_and_pulses_before_the_snapshot() {
    let (mut app, sent) =
        app_with_notes_state(None, &[(90, "## Summary\n- [ ] T-3\n- [ ] Approve T-3")]);
    app.poll_summaries();
    app.open_summary();
    app.summary_pulses.clear();
    sent.borrow_mut().clear();
    press(&mut app, ' ');
    app.summary_tick().unwrap();
    assert!(sent.borrow().is_empty(), "automatic tick must not even read the note");
    press(&mut app, 'j');
    let hold = slow(&mut app);
    press(&mut app, ' ');
    let writes: Vec<_> =
        sent.borrow().iter().filter(|s| s.contains("WriteNote")).cloned().collect();
    assert_eq!(writes.len(), 1);
    assert!(writes[0].contains("- [ ] T-3\\n- [x] Approve T-3"), "{writes:?}");
    assert_eq!(app.ticket_summary(Ulid(1)).unwrap().count.done, 2);
    assert!(!app.poll_summaries());
    assert_eq!(app.summary_pulses[&Ulid(1)].from.unwrap().done, 1);
    release(&hold);
    app.poll_snapshot().unwrap();
    assert_eq!(app.ticket_summary(Ulid(1)).unwrap().count.done, 2);
}

#[test]
fn a_manual_row_rewritten_as_a_child_before_space_cannot_be_ticked() {
    let (mut app, sent) = app_with_notes_state(None, &[(90, "## Summary\n- [ ] T-2")]);
    app.remember_note(Ulid(90), 1, Some("## Summary\n- [ ] check T-2".into()));
    app.open_summary();
    assert!(app.ctx().summary_on_task);
    press(&mut app, ' ');
    assert!(sent.borrow().iter().any(|s| s.contains("ReadNote")));
    assert!(!sent.borrow().iter().any(|s| s.contains("WriteNote")));
}

#[test]
fn asking_about_a_child_quotes_only_its_key() {
    let (mut app, _) =
        app_with_notes_state(Some(SessionState::Running), &[(90, "## Summary\n- [ ] T-2")]);
    app.poll_summaries();
    app.open_summary();
    press(&mut app, 'a');
    assert!(
        matches!(&app.mode, Mode::Input { buffer, .. } if buffer.as_str() == "about \"T-2\": ")
    );
}
