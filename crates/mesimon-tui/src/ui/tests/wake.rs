//! A wake keeps the conversation in sight (T-1611, the author: "better
//! option would be to show the loading above a muted transcript so users
//! won't be alarmed"): while a sleeping agent with a conversation starts
//! again, the launch list stands over the conversation, muted, at its foot
//! over the box; and once the list ends, the conversation stays, muted,
//! until the pane's first capture lands.

use super::*;

/// T-3's page, its agent asleep a moment ago and now starting again, the
/// conversation read in.
fn app_waking(name: &str) -> (App, std::path::PathBuf) {
    let path = write_transcript(name, &live_conversation());
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let s = b.sessions.iter_mut().find(|s| s.id == uuid_n(31)).expect("session 31");
    s.state = SessionState::Spawning;
    s.pending_submit = false;
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    assert!(app.poll_page_transcript(), "the page opens the conversation");
    (app, path)
}

fn has(lines: &[String], s: &str) -> bool {
    lines.iter().any(|l| l.contains(s))
}

/// The zone's cells on the row holding `words`: their inks and grounds.
fn zone_row<'a>(
    buf: &'a ratatui::buffer::Buffer,
    lines: &[String],
    words: &str,
) -> Vec<&'a ratatui::buffer::Cell> {
    let y = lines.iter().position(|l| l.contains(words)).unwrap_or_else(|| {
        panic!("{words:?} on screen: {lines:#?}");
    }) as u16;
    (1..84).map(|x| &buf[(x, y)]).collect()
}

#[test]
fn a_wake_lists_its_launch_over_the_conversation_muted() {
    let (app, path) = app_waking("twake-list");
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    assert!(has(&lines, "waking the agent"), "a wake says so: {lines:#?}");
    assert!(!has(&lines, "starting the agent"), "{lines:#?}");
    assert!(has(&lines, "starting claude"), "its step: {lines:#?}");
    assert!(!has(&lines, "title typed, unsent"), "a wake types no title: {lines:#?}");
    assert!(has(&lines, "Research is mostly done"), "the conversation stays: {lines:#?}");
    assert!(has(&lines, "Go on; measure"), "the person's turn too: {lines:#?}");
    // The list first, then the conversation, then the box at the foot.
    let list = lines.iter().position(|l| l.contains("starting claude")).unwrap();
    let said = lines.iter().position(|l| l.contains("Research is mostly done")).unwrap();
    assert!(list < said, "the list over the conversation: {lines:#?}");
    let theme = &app.theme;
    for words in ["Research is mostly done", "Go on; measure"] {
        for cell in zone_row(&buf, &lines, words) {
            if !cell.symbol().trim().is_empty() {
                assert_eq!(cell.fg, theme.rest.dim3, "{words:?} muted: {cell:?}");
            }
            assert!(!cell.modifier.contains(Modifier::BOLD), "{cell:?}");
            assert!(!cell.modifier.contains(Modifier::UNDERLINED), "no link reads: {cell:?}");
            if let Some(bg) = theme.selected_bg {
                assert_ne!(cell.bg, bg, "the person's ground is muted too: {cell:?}");
            }
        }
    }
    // A picture: no link is walked, and none hangs a tip.
    assert!(app.page_doc.borrow().is_none(), "no ^n target");
    assert!(app.page_visible(true, |on| on.count()).is_none(), "no link on screen");
    golden("ticket_waking_120x30", &lines);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A wake with words to deliver says so; a fresh start's list is as it was.
#[test]
fn a_wake_owing_words_says_so_and_a_fresh_start_is_unchanged() {
    let (mut app, path) = app_waking("twake-words");
    for s in app.board_mut().sessions.iter_mut().filter(|s| s.id == uuid_n(31)) {
        s.state = SessionState::Idle { stop_reason: StopReason::Unknown };
        s.pending_submit = true;
    }
    let lines = render(&app, 120, 30);
    assert!(has(&lines, "waking the agent"), "{lines:#?}");
    assert!(has(&lines, "your words go when it is ready"), "{lines:#?}");
    assert!(has(&lines, "Research is mostly done"), "{lines:#?}");

    // No conversation to resume: today's list, nothing under it.
    for s in app.board_mut().sessions.iter_mut().filter(|s| s.id == uuid_n(31)) {
        s.state = SessionState::Spawning;
        s.pending_submit = false;
        s.transcript_path = None;
    }
    let lines = render(&app, 120, 30);
    assert!(has(&lines, "starting the agent"), "{lines:#?}");
    assert!(has(&lines, "title typed, unsent"), "{lines:#?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The first frame, before the page has read the conversation in: the
/// list already says it is a wake, and owes no title.
#[test]
fn a_wake_reads_as_one_before_its_conversation_is_read() {
    let path = write_transcript("twake-first", &live_conversation());
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let s = b.sessions.iter_mut().find(|s| s.id == uuid_n(31)).expect("session 31");
    s.state = SessionState::Spawning;
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(has(&lines, "waking the agent"), "{lines:#?}");
    assert!(!has(&lines, "title typed, unsent"), "{lines:#?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A queued ask's box is three to five rows: the conversation gives it
/// its rows, and the box is drawn whole.
#[test]
fn a_wake_keeps_a_queued_asks_box_whole() {
    let (mut app, path) = app_waking("twake-queued");
    let words = "commit it, then rebase onto main and run cargo ut and the hook e2e; \
                 if any of them fails, say which and stop there, and do not push anything \
                 until I have read the failure and said what to do next with the branch";
    app.pending = vec![queued_words(3, &["T-3"], &format!("{words} {words}"))];
    let lines = render(&app, 120, 30);
    let y = lines
        .iter()
        .position(|l| l.contains("› commit it, then"))
        .unwrap_or_else(|| panic!("the ask in the box: {lines:#?}"));
    assert!(
        lines[y - 1].trim_start().starts_with("-- alt+enter  edit the queued ask --"),
        "the box's top rule: {lines:#?}"
    );
    assert!(lines[y + 3].trim_start().starts_with("-- queued ∙"), "and its foot: {lines:#?}");
    assert!(has(&lines, "Research is mostly done"), "{lines:#?}");
    let said = lines.iter().position(|l| l.contains("Research is mostly done")).unwrap();
    assert!(said < y - 1, "over the box: {lines:#?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// However short the page, the list and the box keep their rows: the
/// conversation has only what they leave.
#[test]
fn a_short_page_keeps_the_list_and_the_box() {
    let (app, path) = app_waking("twake-short");
    for h in 8..=30u16 {
        let full = {
            let (mut fresh, p) = app_waking(&format!("twake-short-{h}"));
            for s in fresh.board_mut().sessions.iter_mut().filter(|s| s.id == uuid_n(31)) {
                s.transcript_path = None;
            }
            let lines = render(&fresh, 120, h);
            let _ = std::fs::remove_dir_all(p.parent().expect("dir"));
            lines
        };
        let lines = render(&app, 120, h);
        let rule = |ls: &[String]| ls.iter().position(|l| l.starts_with(" --"));
        assert_eq!(rule(&lines), rule(&full), "the box where a start's is, at {h}: {lines:#?}");
        let list = |ls: &[String]| ls.iter().position(|l| l.contains("starting claude"));
        assert_eq!(list(&lines), list(&full), "the list's rows, at {h}: {lines:#?}");
    }
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The list gives way to the agent's box while the pane's first capture is
/// on its way: the conversation the list stood over stays, muted, rather
/// than an empty zone. A page opened on an agent already up still holds
/// (`the_zone_holds_for_the_panes_first_capture`).
#[test]
fn a_wake_keeps_the_conversation_until_the_panes_first_capture() {
    let (mut app, path) = app_waking("twake-capture");
    let lines = render(&app, 120, 30);
    assert!(has(&lines, "waking the agent"), "{lines:#?}");
    for s in app.board_mut().sessions.iter_mut().filter(|s| s.id == uuid_n(31)) {
        s.state = SessionState::Idle { stop_reason: StopReason::Unknown };
    }
    app.live = Some(crate::live::Live::waiting(uuid_n(31), std::time::Instant::now()));
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    assert!(!has(&lines, "waking the agent"), "the list ended: {lines:#?}");
    assert!(has(&lines, "Research is mostly done"), "the conversation stays: {lines:#?}");
    for cell in zone_row(&buf, &lines, "Research is mostly done") {
        if !cell.symbol().trim().is_empty() {
            assert_eq!(cell.fg, app.theme.rest.dim3, "muted: {cell:?}");
        }
    }
    // The capture lands: the live window, in its own inks.
    app.live = Some(crate::live::Live::fixed(uuid_n(31), live_shot(false)));
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    assert!(app.live_rect.get().is_some(), "the window: {lines:#?}");
    let row = zone_row(&buf, &lines, "Research is mostly done");
    assert!(
        row.iter().any(|c| !c.symbol().trim().is_empty() && c.fg != app.theme.rest.dim3),
        "no longer muted: {lines:#?}"
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The mute is the frame's that draws it (T-1611 cold read): a narrow page
/// draws no zone, and a wide wake's mute must not keep the pointer off the
/// latest-ask rows there (`answers::latest_hits`).
#[test]
fn a_wide_wakes_mute_ends_with_its_frame() {
    let (app, path) = app_waking("twake-narrow");
    let _ = render(&app, 120, 30);
    assert!(app.preview_muted.get(), "the wide wake draws it muted");
    let narrow = super::super::ticket::TWO_ZONE_MIN_W - 1;
    let lines = render(&app, narrow, 30);
    assert!(!app.preview_muted.get(), "the narrow frame draws nothing muted: {lines:#?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}
