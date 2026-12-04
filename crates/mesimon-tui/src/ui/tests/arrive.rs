//! New words on the ticket page's conversation (T-1601): rows arriving
//! line by line under a follower, the one thinking block, words crossing
//! over in place, and what all of it costs the terminal.
use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use ratatui::crossterm::event::{Event as TermEvent, KeyEvent};
use ratatui::layout::Rect;
use ratatui::{TerminalOptions, Viewport};

use crate::arrive::{HOLD_MS, LINE_MS, MAX_STEPS, WIPE_MS};

thread_local! { static MS: Cell<u64> = const { Cell::new(0) }; }

const EPOCH: u64 = 1_800_000_000_000;

fn clock(app: &mut App, ms: u64) {
    MS.with(|v| v.set(ms));
    app.now = || EPOCH + MS.with(Cell::get);
}

fn claude(kind: &str, text: &str) -> String {
    let v = match kind {
        "user" => serde_json::json!({
            "type": "user", "uuid": format!("u-{text}"),
            "message": { "role": "user", "content": text },
        }),
        _ => serde_json::json!({
            "type": "assistant", "uuid": format!("a-{text}"),
            "message": { "role": "assistant", "content": [{ "type": "text", "text": text }] },
        }),
    };
    format!("{v}\n")
}

fn append(path: &std::path::Path, line: &str) {
    let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    std::io::Write::write_all(&mut f, line.as_bytes()).unwrap();
}

/// The ticket page on session 31's conversation, read from `jsonl`, at the
/// clock's zero; with the live pane at its foot when `pane`.
fn page_on(name: &str, jsonl: &str, kind: SessionKind, pane: bool) -> (App, std::path::PathBuf) {
    let path = write_transcript(name, jsonl);
    let mut board = fixture(false);
    attach_transcript(&mut board, &path);
    board.sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap().kind = kind;
    let mut app = app_graphite(board);
    clock(&mut app, 0);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    assert!(app.poll_page_transcript(), "the conversation opens");
    if pane {
        let rule = "─".repeat(78);
        let screen = format!("{rule}\n>\n{rule}\nauto · Sonnet");
        app.live = Some(crate::live::Live::fixed(
            uuid_n(31),
            crate::live::Shot {
                rows: crate::live::parse(&screen),
                cols: 78,
                cursor: Some((1, 1)),
                ..Default::default()
            },
        ));
    }
    (app, path)
}

/// What the file holds now, read as the page reads it.
fn reread(app: &mut App) {
    let rec = app.board.sessions.iter().find(|s| s.id == uuid_n(31)).unwrap().clone();
    app.page_transcripts
        .insert(uuid_n(31), crate::transcript::Transcript::open(&rec, None).unwrap());
    if let Some(c) = app.page_composed.borrow_mut().get_mut(&uuid_n(31)) {
        c.stamp = 0;
    }
}

/// A frame at `ms`, and the soonest frame it booked.
fn frame_at(app: &mut App, ms: u64) -> (Vec<String>, Option<std::time::Duration>) {
    clock(app, ms);
    let (buf, next) = crate::frame_clock::collect(|| cells(app, 120, 30));
    (lines_of(&buf), next)
}

fn row_of(lines: &[String], words: &str) -> Option<usize> {
    lines.iter().position(|l| l.contains(words))
}

fn many(n: usize) -> String {
    (1..=n).map(|i| format!("Line {i} of the answer.")).collect::<Vec<_>>().join("\n\n")
}

fn dated(kind: &str, words: &str, at: &str) -> String {
    let mut row: serde_json::Value = serde_json::from_str(&claude(kind, words)).unwrap();
    row["timestamp"] = at.into();
    format!("{row}\n")
}

fn parked_page(name: &str) -> (App, std::path::PathBuf) {
    let jsonl = dated("user", "Check the build.", T0) + &dated("assistant", &many(40), T2);
    let path = write_transcript(name, &jsonl);
    let mut board = fixture(false);
    board.sessions.retain(|s| s.id == uuid_n(31));
    board.sessions[0].set_state(SessionState::Sleeping);
    attach_transcript(&mut board, &path);
    let mut app = app_graphite(board);
    app.open_page(ulid_n(3));
    (app, path)
}

fn crown_move(time: &str) -> mesimon_core::crownact::CrownAct {
    mesimon_core::crownact::CrownAct {
        at_ms: mesimon_core::adopt::iso_ms(time).unwrap(),
        crown: ulid_n(1),
        ticket: ulid_n(3),
        act: "moved".into(),
        detail: "REVIEW".into(),
        previous_title: None,
        words: None,
        cause: None,
    }
}

fn cold_page_with_history(scrolled: bool) {
    let (mut app, path) = parked_page(&format!("cold-history-{scrolled}"));
    assert!(app.poll_page_transcript());
    frame_at(&mut app, 0);
    if scrolled {
        app.preview.scroll(-8);
    }
    let words = |frame: Vec<String>| {
        frame
            .into_iter()
            .enumerate()
            .filter_map(|(y, line)| {
                let (words, _) = line.split_once(" of the answer.")?;
                Some((y, words.trim().to_owned()))
            })
            .collect::<Vec<_>>()
    };
    let before = words(frame_at(&mut app, 1).0);
    assert!(!before.is_empty());
    assert_eq!(before.last().unwrap().1 == "Line 40", !scrolled);
    let view = app.preview.view.get();
    let distance = view.max - view.offset;
    // The first asynchronous read of crown-acts.jsonl lands after the transcript opened.
    app.crown_acts.set(vec![crown_move(T1)]);
    assert!(app.poll_page_transcript());
    for ms in [1_000, 1_000 + LINE_MS, 1_000 + LINE_MS * MAX_STEPS as u64] {
        let after = words(frame_at(&mut app, ms).0);
        assert_eq!(after, before, "visible reply rows at {ms} ms");
        let view = app.preview.view.get();
        assert_eq!(view.max - view.offset, distance);
    }
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn cold_page_keeps_the_end_when_board_history_lands() {
    cold_page_with_history(false);
}

#[test]
fn cold_page_keeps_the_scrolled_row_when_board_history_lands() {
    cold_page_with_history(true);
}

#[test]
fn saved_move_preserves_a_reply_mid_reveal() {
    let jsonl = dated("user", "Check the build.", T0) + &dated("assistant", &many(30), T1);
    let (mut app, path) = page_on("history-mid-reveal", &jsonl, SessionKind::Claude, true);
    frame_at(&mut app, 0);
    append(&path, &dated("assistant", &many(40).replace("Line", "Next"), T2));
    reread(&mut app);
    let visible = |frame: Vec<String>| {
        frame
            .into_iter()
            .enumerate()
            .filter_map(|(y, line)| {
                let (_, rest) = line.split_once("Next ")?;
                let (n, _) = rest.split_once(" of the answer.")?;
                Some((y, n.parse::<usize>().unwrap()))
            })
            .collect::<Vec<_>>()
    };
    let before = visible(frame_at(&mut app, 1_000).0);
    let last = before.last().unwrap().1;
    assert!(last < 40);
    app.crown_acts.set(vec![crown_move(T1)]);
    assert!(app.poll_page_transcript());
    assert_eq!(visible(frame_at(&mut app, 1_001).0), before);
    let next = visible(frame_at(&mut app, 1_000 + LINE_MS).0);
    assert!((last + 1..40).contains(&next.last().unwrap().1));
    let end = visible(frame_at(&mut app, 1_000 + LINE_MS * MAX_STEPS as u64).0);
    assert_eq!(end.last().unwrap().1, 40);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn saved_move_preserves_a_row_inside_the_first_prompt_at_byte_zero() {
    let prompt = (1..=40).map(|n| format!("Prompt line {n}.")).collect::<Vec<_>>().join("\n");
    let jsonl = dated("user", &prompt, T1) + &dated("assistant", "Seen.", T2);
    let (mut app, path) = page_on("history-zero", &jsonl, SessionKind::Claude, false);
    frame_at(&mut app, 0);
    app.preview.jump(5);
    let (before, _) = frame_at(&mut app, 1);
    let y = row_of(&before, "Prompt line 5.").expect("reading the first prompt");
    assert!(row_of(&before, "Prompt line 1.").is_none());
    app.crown_acts.set(vec![crown_move(T0)]);
    assert!(app.poll_page_transcript());
    let (after, _) = frame_at(&mut app, 2);
    assert_eq!(row_of(&after, "Prompt line 5."), Some(y), "{after:#?}");
    let transcript = &app.page_transcripts[&uuid_n(31)];
    assert!(transcript.messages().windows(2).all(|m| m[0].key < m[1].key));
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn cold_page_opens_at_the_saved_crown_action_after_the_last_reply() {
    let (mut app, path) = parked_page("cold-history-foot");
    let tx = app.crown_acts.pending_read();
    assert!(!app.poll_page_transcript());
    let (waiting, _) = frame_at(&mut app, 0);
    assert!(!waiting.iter().any(|line| line.contains("of the answer.")));
    tx.send(((100, 1), vec![crown_move("2026-11-30T10:01:00Z")])).unwrap();
    assert!(app.poll_page_transcript());
    let (first, _) = frame_at(&mut app, 100);
    let action = "crown moved this ticket to REVIEW";
    let end = row_of(&first, action).expect("the first transcript frame includes the last act");
    assert!(row_of(&first, "Line 40 ").unwrap() < end);
    let (later, _) = frame_at(&mut app, 1_000);
    assert_eq!(row_of(&later, action), Some(end));
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn reopening_a_page_shows_the_whole_reply_that_arrived_while_away() {
    let (mut app, path) = parked_page("history-reopen");
    assert!(app.poll_page_transcript());
    frame_at(&mut app, 0);
    app.screen = Screen::Board;
    frame_at(&mut app, 100);
    append(&path, &claude("assistant", &many(8).replace("Line", "New line")));
    app.open_page(ulid_n(3));
    reread(&mut app);
    let (first, _) = frame_at(&mut app, 1_000);
    assert!(row_of(&first, "New line 8 of the answer.").is_some());
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn a_short_conversation_takes_new_lines_downward_and_nothing_above_moves() {
    let jsonl = claude("user", "fix it") + &claude("assistant", "Looking.");
    let (mut app, path) = page_on("arrive-short", &jsonl, SessionKind::Claude, false);
    let (before, _) = frame_at(&mut app, 0);
    let looking = row_of(&before, "Looking.").expect("the first reply");
    append(&path, &claude("assistant", &many(3)));
    reread(&mut app);
    let (first, next) = frame_at(&mut app, 1_000);
    assert!(next.is_some_and(|d| d <= std::time::Duration::from_millis(LINE_MS)), "{next:?}");
    assert!(!first.iter().any(|l| l.contains("Line 3 of the answer.")), "{first:#?}");
    // Every row above the new ones, byte for byte where it was.
    assert_eq!(first[..=looking], before[..=looking]);
    let mut seen = vec![first];
    let mut now = 1_000;
    while !seen.last().unwrap().iter().any(|l| l.contains("Line 3 of the answer.")) {
        now += LINE_MS;
        assert!(now < 1_000 + LINE_MS * MAX_STEPS as u64, "landed within the ceiling");
        let (lines, _) = frame_at(&mut app, now);
        assert_eq!(lines[..=looking], before[..=looking], "nothing above moves");
        seen.push(lines);
    }
    // One row a step: each frame holds one more row of words than the last.
    let filled = |l: &[String]| l.iter().filter(|l| l.contains("Line ")).count();
    for pair in seen.windows(2) {
        assert!(filled(&pair[1]) >= filled(&pair[0]), "rows only come in");
    }
    assert!(seen.len() >= 3, "it took several frames: {}", seen.len());
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn over_the_pane_rows_step_up_from_the_seam_to_the_true_end_however_tall() {
    let jsonl = claude("user", "fix it") + &claude("assistant", &many(30));
    let (mut app, path) = page_on("arrive-pane", &jsonl, SessionKind::Claude, true);
    let (before, _) = frame_at(&mut app, 0);
    let last = row_of(&before, "Line 30 of the answer.").expect("at the foot");
    // An answer taller than the window: the page follows it to its end.
    append(&path, &claude("assistant", &many(40).replace("Line", "Next")));
    reread(&mut app);
    let mut now = 1_000;
    let mut steps = 0;
    let mut was = last;
    loop {
        let (lines, next) = frame_at(&mut app, now);
        steps += 1;
        assert!(!lines.iter().any(|l| l.contains("Jump to bottom")), "a follower stays one");
        assert!(app.preview.request.get().is_none(), "the reader is never left behind");
        if let Some(y) = row_of(&lines, "Line 30 of the answer.") {
            assert!(y <= was, "the old rows only step up");
            was = y;
        }
        if lines.iter().any(|l| l.contains("Next 40 of the answer.")) {
            break;
        }
        assert!(steps <= MAX_STEPS, "never more than {MAX_STEPS} steps");
        now += next.expect("the next step is booked").as_millis() as u64;
    }
    assert!(now - 1_000 < LINE_MS * MAX_STEPS as u64, "{} ms", now - 1_000);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn a_press_or_a_reader_elsewhere_has_every_row_there_at_once() {
    let jsonl = claude("user", "fix it") + &claude("assistant", "Looking.");
    for case in ["press", "paged up", "unfocused", "motion off", "first draw"] {
        let (mut app, path) = page_on(&format!("arrive-{case}"), &jsonl, SessionKind::Claude, true);
        if case != "first draw" {
            frame_at(&mut app, 0);
        }
        append(&path, &claude("assistant", &many(6)));
        reread(&mut app);
        match case {
            "paged up" => {
                let key = app.page_doc.borrow().as_ref().map(|d| d.key).unwrap();
                app.preview.request.set(Some((key, 0)));
            }
            "unfocused" => app.focused = false,
            "motion off" => app.seed_pref(|p| p.card_moves = false),
            _ => {}
        }
        if case == "press" {
            frame_at(&mut app, 1_000);
            let esc = KeyEvent::new(KeyCode::Null, KeyModifiers::NONE);
            app.on_event(TermEvent::Key(esc)).unwrap();
        }
        let (lines, _) = frame_at(&mut app, 1_001);
        if case == "paged up" {
            app.preview.request.set(None);
            let (lines, _) = frame_at(&mut app, 1_002);
            assert!(lines.iter().any(|l| l.contains("Line 6 of")), "{case}: {lines:#?}");
        } else {
            assert!(lines.iter().any(|l| l.contains("Line 6 of")), "{case}: {lines:#?}");
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}

// The foot of the transcript window is the row immediately above tmux's
// decorative edge. The button's centre is also the mouse target.
fn live_pill(app: &App, frame: &[String], label: &str) -> (usize, usize) {
    use crate::mouse::{Hit, Target};
    let (x, y) = spot_of(frame, label);
    assert!(matches!(
        app.hits.borrow().at(x, y),
        Hit::Spot(spot) if spot.target == Target::PreviewEnd
    ));
    let pane = app.live_rect.get().expect("tmux pane");
    (usize::from(y), usize::from(pane.y - 1))
}

#[test]
fn live_jump_pill_stays_at_the_foot_over_long_blank_and_short_rows() {
    let words = (0..20)
        .map(|i| {
            format!(
                "T-1 Long row {i}: review the sample at T-2 and replay the window.\n\nShort {i}"
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let jsonl = claude("user", &words);
    let (mut app, path) = page_on("live-pill-scroll", &jsonl, SessionKind::Claude, true);
    app.seed_pref(|prefs| prefs.mouse = true);
    frame_at(&mut app, 0);
    app.preview.jump(0);
    let mut positions = Vec::new();
    let mut content = Vec::new();
    for step in 0..6 {
        let frame = frame_at(&mut app, step).0;
        let (row, foot) = live_pill(&app, &frame, "Jump to bottom");
        positions.push((row + 1, foot + 1));
        content.push(frame[foot - 1].chars().take(20).collect::<String>().trim().to_owned());
        app.preview.scroll(1);
    }
    assert!(content.iter().any(|s| s.starts_with("T-1 Long")));
    assert!(content.iter().any(|s| s.starts_with("Short")));
    assert!(content.iter().any(String::is_empty));
    assert_eq!(positions, vec![(26, 26); 6]);

    ask_field(&mut app, "hold this draft", false);
    app.preview.jump(0);
    let frame = frame_at(&mut app, 10).0;
    let (row, foot) = live_pill(&app, &frame, "Jump to bottom");
    assert_eq!(row, foot);
    let draft = spot_of(&frame, "hold this draft");
    assert!(usize::from(draft.1) > foot);
    click(&mut app, spot_of(&frame, "Jump to bottom"));
    let frame = frame_at(&mut app, 11).0;
    assert!(row_of(&frame, "Jump to bottom").is_none());
    assert!(row_of(&frame, "Short 19").is_some());
    assert_eq!(spot_of(&frame, "hold this draft"), draft);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn live_jump_pill_stays_at_the_foot_while_new_rows_arrive() {
    let jsonl = claude("assistant", &many(40));
    let (mut app, path) = page_on("live-pill-arrive", &jsonl, SessionKind::Claude, true);
    app.seed_pref(|prefs| {
        prefs.card_moves = true;
        prefs.mouse = true;
    });
    frame_at(&mut app, 0);
    let max = app.preview.view.get().max;
    app.preview.jump(max - 4);
    let before = frame_at(&mut app, 1).0;
    let (row, foot) = live_pill(&app, &before, "Jump to bottom");
    assert_eq!(row, foot);

    // Page toward the tail, holding the glide's first frame so the reader
    // is still above it when the new reply begins to reveal.
    app.preview.page(1, false);
    let glide = app.preview.glide.get().unwrap();
    app.preview.glide.set(Some(crate::app::Glide {
        at: std::time::Instant::now() + crate::app::GLIDE,
        ..glide
    }));
    assert!(app.preview.request.get().is_none());
    append(&path, &claude("assistant", &many(40).replace("Line", "New line")));
    reread(&mut app);
    for ms in [1_000, 1_000 + LINE_MS] {
        let (frame, next) = frame_at(&mut app, ms);
        assert!(next.is_some(), "the new rows are still revealing");
        let (after, pane_foot) = live_pill(&app, &frame, "1 new message");
        assert_eq!((after, pane_foot), (row, foot));
    }
    let (frame, _) = frame_at(&mut app, 1_000 + LINE_MS);
    click(&mut app, spot_of(&frame, "1 new message"));
    let frame = frame_at(&mut app, 1_000 + LINE_MS * MAX_STEPS as u64).0;
    assert!(row_of(&frame, "New line 40").is_some());
    assert!(row_of(&frame, "1 new message").is_none());
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

fn tail_frames(name: &str, rows: std::ops::RangeInclusive<usize>, frames: [&[String]; 3]) {
    let mut excerpt = Vec::new();
    for (heading, frame) in ["Tail", "One row up", "Back at tail"].into_iter().zip(frames) {
        if !excerpt.is_empty() {
            excerpt.push(String::new());
        }
        excerpt.push(heading.to_owned());
        excerpt.extend(
            rows.clone().map(|row| format!("{row:02} {}", frame[row - 1]).trim_end().to_owned()),
        );
    }
    golden(name, &excerpt);
}

#[test]
fn live_tail_reclaims_the_jump_row_and_its_link_targets() {
    use crate::mouse::{Hit, Target};
    use ratatui::crossterm::event::MouseEventKind;

    let words = (1..=40)
        .map(|n| match n {
            38 => String::new(),
            39 => "Proof row 39: exposed link T-1.".to_owned(),
            40 => "Proof row 40: the reclaimed row links to T-2.".to_owned(),
            _ => format!("Proof row {n}."),
        })
        .collect::<Vec<_>>()
        .join("\n");
    let (mut app, path) =
        page_on("live-tail-row", &claude("user", &words), SessionKind::Claude, true);
    app.seed_pref(|prefs| prefs.mouse = true);
    let tail = frame_at(&mut app, 0).0;
    let pane = app.live_rect.get().unwrap();
    let v = app.preview.view.get();
    let drawn = |app: &App| app.preview.drawn_rows(v.key.unwrap()).unwrap();
    let at_tail = drawn(&app);
    let link = spot_of(&tail, "T-2.");
    assert_eq!(link.1 + 1, 26);
    let preceding = spot_of(&tail, "Proof row 39").1;
    assert_eq!(preceding + 1, link.1);
    assert!(tail[usize::from(preceding - 1)].chars().take(70).all(char::is_whitespace));
    assert!(tail[usize::from(preceding - 2)].contains("Proof row 37"));

    let check_link = |app: &mut App, ms| {
        app.pointer.set(Some(link));
        frame_at(app, ms);
        let (y, x0, x1, target) =
            app.tip_pointed.borrow().clone().expect("the tail link is pointed");
        assert_eq!((y, x0, x1, target.text.as_str()), (link.1, link.0, link.0 + 2, "T-2"));
        assert!(
            !matches!(app.hits.borrow().at(link.0, link.1), Hit::Spot(hit) if hit.target == Target::PreviewEnd)
        );
        next_link(app);
        assert_eq!(app.page_cursor_link().unwrap().text, "T-2");
        app.let_go_link();
    };
    check_link(&mut app, 1);
    app.preview.scroll(-1);
    app.pointer.set(None);
    let up = frame_at(&mut app, 2).0;
    assert_eq!(live_pill(&app, &up, "Jump to bottom"), (25, 25));
    assert_eq!(drawn(&app), at_tail.start..at_tail.end - 1);
    assert_eq!(app.preview.view.get().max, v.max);
    assert_eq!(app.live_rect.get(), Some(pane));
    assert_eq!(&tail[..25], &up[..25]);
    app.pointer.set(Some(link));
    frame_at(&mut app, 3);
    assert!(app.tip_pointed.borrow().is_none());
    assert!(
        matches!(app.hits.borrow().at(link.0, link.1), Hit::Spot(hit) if hit.target == Target::PreviewEnd)
    );
    next_link(&mut app);
    assert_eq!(app.page_cursor_link().unwrap().text, "T-1");
    app.let_go_link();
    app.pointer.set(None);

    app.preview.scroll(1);
    let back = frame_at(&mut app, 4).0;
    assert_eq!(tail, back);
    assert_eq!(drawn(&app), at_tail);
    assert_eq!(app.live_rect.get(), Some(pane));
    check_link(&mut app, 5);
    tail_frames("ticket_transcript_tail_row", 23..=27, [&tail, &up, &back]);

    mouse(&mut app, MouseEventKind::ScrollUp, link);
    assert!(row_of(&frame_at(&mut app, 6).0, "Jump to bottom").is_some());
    mouse(&mut app, MouseEventKind::ScrollDown, link);
    app.pointer.set(None);
    assert_eq!(frame_at(&mut app, 7).0, tail);
    mouse(&mut app, MouseEventKind::ScrollUp, link);
    frame_at(&mut app, 8);
    app.handle_key(KeyCode::Char(']'), KeyModifiers::NONE).expect("jump to bottom");
    app.pointer.set(None);
    assert_eq!(frame_at(&mut app, 9).0, tail);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn live_jump_pill_has_its_own_row_above_a_dialog_draft_without_agent_screen() {
    use crate::{
        mouse::{Hit, Target},
        prefs::AgentScreen,
    };

    let words = (1..=40)
        .map(|n| format!("Proof row {n}: this line is wide enough to cross the middle of PREVIEW."))
        .collect::<Vec<_>>()
        .join("\n");
    let (mut app, path) =
        page_on("live-pill-bare-draft", &claude("user", &words), SessionKind::Claude, true);
    let mut shot = live_shot(true);
    let dialog = shot.rows.iter().position(|row| row.text.starts_with('╭')).unwrap();
    shot.rows.drain(..dialog);
    assert!(shot.prompt_row().is_none());
    app.live = Some(crate::live::Live::fixed(uuid_n(31), shot));
    app.seed_pref(|prefs| {
        prefs.mouse = true;
        prefs.agent_screen = AgentScreen::None;
    });
    ask_field(&mut app, "hold this draft", false);
    let tail = frame_at(&mut app, 0).0;
    let pane = app.live_rect.get().unwrap();
    assert_eq!(row_of(&tail, "Proof row 40"), Some(16));
    app.preview.scroll(-1);
    let up = frame_at(&mut app, 1).0;
    let aim = spot_of(&up, "Jump to bottom");
    assert_eq!(aim.1, 16);
    assert!(row_of(&up, "Proof row 40").is_none());
    assert_eq!(app.live_rect.get(), Some(pane));
    assert_eq!(spot_of(&up, "hold this draft"), spot_of(&tail, "hold this draft"));
    assert_eq!(spot_of(&up, "now  shift+tab"), spot_of(&tail, "now  shift+tab"));
    assert!(
        matches!(app.hits.borrow().at(aim.0, aim.1), Hit::Spot(hit) if hit.target == Target::PreviewEnd)
    );
    click(&mut app, aim);
    app.pointer.set(None);
    let back = frame_at(&mut app, 2).0;
    assert_eq!(tail, back);
    assert_eq!(app.live_rect.get(), Some(pane));
    tail_frames("ticket_transcript_tail_row_dialog_draft", 15..=21, [&tail, &up, &back]);

    app.preview.jump(0);
    let frame = frame_at(&mut app, 3).0;
    let draft = spot_of(&frame, "hold this draft");
    let delivery = spot_of(&frame, "now  shift+tab");
    let delivery_hit = app.hits.borrow().at(44, delivery.1);
    assert!(
        !matches!(delivery_hit, Hit::Spot(hit) if hit.target == Target::PreviewEnd),
        "row {} on the delivery control has an invisible jump target: {frame:#?}",
        delivery.1 + 1
    );
    let button = spot_of(&frame, "Jump to bottom");
    assert_eq!((button.1 + 1, draft.1 + 1, delivery.1 + 1), (17, 18, 19));
    assert!(
        matches!(app.hits.borrow().at(44, button.1), Hit::Spot(hit) if hit.target == Target::PreviewEnd)
    );
    click(&mut app, (44, delivery.1));
    assert_eq!(app.preview.view.get().offset, 0);
    for ms in 4..=8 {
        app.preview.scroll(1);
        let frame = frame_at(&mut app, ms).0;
        assert_eq!(spot_of(&frame, "Jump to bottom"), button);
        assert_eq!(spot_of(&frame, "hold this draft"), draft);
        assert_eq!(spot_of(&frame, "now  shift+tab"), delivery);
        assert!(
            matches!(app.hits.borrow().at(44, button.1), Hit::Spot(hit) if hit.target == Target::PreviewEnd)
        );
    }
    click(&mut app, (44, button.1));
    let frame = frame_at(&mut app, 9).0;
    assert_eq!(row_of(&frame, "Proof row 40"), Some(16));
    assert!(row_of(&frame, "Jump to bottom").is_none());
    assert!(
        !matches!(app.hits.borrow().at(44, button.1), Hit::Spot(hit) if hit.target == Target::PreviewEnd)
    );
    assert_eq!(spot_of(&frame, "hold this draft"), draft);
    assert_eq!(spot_of(&frame, "now  shift+tab"), delivery);
    assert!(
        matches!(&app.mode, Mode::Input { buffer, .. } if buffer.as_str() == "hold this draft")
    );
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn live_jump_pill_never_leaves_an_invisible_link_in_the_keyboard_walk() {
    let words = (1..=40)
        .map(|n| match n {
            18 => "Review the exposed T-1.".to_owned(),
            19 => "T-1 Long row 6: review the sample at T-2 and replay the window.".to_owned(),
            _ => format!("Review row {n}."),
        })
        .collect::<Vec<_>>()
        .join("\n");
    let (mut app, path) =
        page_on("live-pill-hidden-link", &claude("user", &words), SessionKind::Claude, true);
    frame_at(&mut app, 0);
    app.preview.jump(0);
    let top = frame_at(&mut app, 1).0;
    assert!(row_of(&top, "Review the exposed T-1.").is_some());
    assert!(row_of(&top, "T-2 and replay").is_none());
    next_link(&mut app);
    assert_eq!(app.page_cursor_link().unwrap().text, "T-1");

    app.let_go_link();
    app.preview.scroll(1);
    let scrolled = frame_at(&mut app, 2).0;
    assert!(row_of(&scrolled, "T-2 and replay").is_some());
    next_link(&mut app);
    assert_eq!(app.page_cursor_link().unwrap().text, "T-2");
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_tip_is_not_hung_from_rows_still_coming_in() {
    let jsonl = claude("user", "fix it") + &claude("assistant", "Looking at T-3.");
    let (mut app, path) = page_on("arrive-tip", &jsonl, SessionKind::Claude, true);
    frame_at(&mut app, 0);
    let words = |app: &App| app.tip_area.borrow().as_ref().map(|a| a.rect);
    let rest = words(&app).expect("the conversation hangs tips at rest");
    append(&path, &claude("assistant", &many(8)));
    reread(&mut app);
    frame_at(&mut app, 1_000);
    assert_ne!(words(&app), Some(rest), "not from the conversation while rows come in");
    frame_at(&mut app, 1_000 + LINE_MS * MAX_STEPS as u64);
    let drawn = words(&app).expect("the frame after has them");
    assert_eq!(drawn.y + 1, rest.y, "overflow uses the space under PREVIEW");
    assert_eq!(drawn.bottom(), rest.bottom(), "the transcript reaches the reclaimed row");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

// ---- the thinking block ---------------------------------------------------

fn agy_step(index: u64, at: &str, thinking: Option<&str>, content: Option<&str>) -> String {
    let mut v = serde_json::json!({
        "step_index": index, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": at, "tool_calls": [{"name": "read_file", "args": {"Path": "/repo/a.rs"}}],
    });
    if let Some(t) = thinking {
        v["thinking"] = t.into();
    }
    if let Some(c) = content {
        v["content"] = c.into();
        v["tool_calls"] = serde_json::json!([]);
    }
    format!("{v}\n")
}

fn agy_prompt(at: &str) -> String {
    let v = serde_json::json!({
        "step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT",
        "created_at": at, "content": "<USER_REQUEST>\nfix the tip row\n</USER_REQUEST>",
    });
    format!("{v}\n")
}

fn turn_began(app: &mut App, at: &str) {
    let ms = mesimon_core::adopt::iso_ms(at).unwrap();
    app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap().state_changed_at =
        Some(ms);
}

fn seat_of(app: &mut App) -> &mut SessionRecord {
    app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap()
}

const T0: &str = "2026-11-30T10:00:00Z";
const T1: &str = "2026-11-30T10:00:05Z";
const T2: &str = "2026-11-30T10:00:09Z";

#[test]
fn the_block_s_words_change_in_place_and_the_document_never_shrinks() {
    let jsonl = agy_prompt(T0) + &agy_step(1, T1, Some("Checking the schema."), None);
    let (mut app, path) = page_on("arrive-block", &jsonl, SessionKind::Agy, true);
    turn_began(&mut app, T0);
    let (lines, _) = frame_at(&mut app, 0);
    let head = row_of(&lines, "agy · thinking").expect("the block");
    assert!(lines[head + 1].contains("Checking the schema."), "{lines:#?}");
    let total = app.page_composed.borrow()[&uuid_n(31)].rows.len() + 3;
    append(&path, &agy_step(2, T2, Some("Patching strip_hints."), None));
    reread(&mut app);
    // The new words come in over the old ones, left to right, never a
    // blank row between them; the block stays on the same rows.
    let (start, next) = frame_at(&mut app, 1_000);
    assert_eq!(row_of(&start, "agy · thinking"), Some(head), "{start:#?}");
    assert!(start[head + 1].contains("Checking the schema."), "{start:#?}");
    assert!(next.is_some_and(|d| d <= std::time::Duration::from_millis(40)), "{next:?}");
    let (mid, _) = frame_at(&mut app, 1_000 + WIPE_MS / 2);
    assert!(mid[head + 1].trim().len() >= "Patching".len(), "{:?}", mid[head + 1]);
    assert!(mid[head + 1].contains("Patch"), "{:?}", mid[head + 1]);
    let (end, _) = frame_at(&mut app, 1_000 + WIPE_MS);
    assert!(
        end[head + 1].trim_start().starts_with("Patching strip_hints.  "),
        "{:?}",
        end[head + 1]
    );
    assert!(!end[head + 1].contains("schema"), "{:?}", end[head + 1]);
    assert_eq!(app.page_doc.borrow().as_ref().unwrap().row_table.len(), total, "same rows");
    assert_eq!(app.page_transcripts[&uuid_n(31)].messages().len(), 1, "a thought is no message");
    assert!(!app.animating(), "no 16 ms frames for any of it");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn the_block_shimmers_grey_on_grey_and_holds_still_without_motion() {
    let jsonl = agy_prompt(T0) + &agy_step(1, T1, Some("Checking the schema."), None);
    // Each frame's words, and the frame the words alone booked: the running
    // seat's spinner books its own steps on every frame of the page.
    let words_fg = |app: &mut App, ms: u64| {
        clock(app, ms);
        let buf = cells(app, 120, 30);
        let lines = lines_of(&buf);
        let y = row_of(&lines, "Checking the schema.").unwrap() as u16;
        let x = lines[y as usize].find("Checking").unwrap() as u16;
        let (key, total) =
            app.page_arrive.borrow().drawn_block.as_ref().map(|b| (b.0, b.1)).unwrap();
        let mut line = ratatui::text::Line::default();
        let ((), next) = crate::frame_clock::collect(|| {
            crate::ui::ticket::block_words(app, uuid_n(31), key, total, &mut line)
        });
        ((x..x + 20).map(|x| buf[(x, y)].fg).collect::<Vec<_>>(), next)
    };
    // Only agy writes thoughts today; the same thought read as Claude's
    // stands for any provider whose block is its live thinking.
    let as_claude = |app: &mut App| {
        app.page_transcripts.get_mut(&uuid_n(31)).unwrap().kind = SessionKind::Claude;
        seat_of(app).kind = SessionKind::Claude;
    };
    let (mut app, path) = page_on("arrive-shimmer", &jsonl, SessionKind::Agy, true);
    as_claude(&mut app);
    turn_began(&mut app, T0);
    let (attn, dim2) = (app.theme.attn_text().fg, app.theme.rest.dim2);
    let mut lifted = false;
    for ms in (0..crate::theme::PR_SHIMMER_MS).step_by(200) {
        let (fg, next) = words_fg(&mut app, ms);
        assert!(fg.iter().all(|c| Some(*c) != attn), "never the needs-you ink");
        assert!(next.is_some(), "the crest books its next frame");
        lifted |= fg.iter().any(|c| *c != dim2);
    }
    assert!(lifted, "a crest crosses the words");
    assert!(!app.animating());
    // agy's pane shows its live thinking and the file lags it (T-1658):
    // its words hold still in dim ink and book no frame of their own.
    for still in ["agy", "unfocused", "motion off"] {
        let (mut app, _) =
            page_on(&format!("arrive-still-{still}"), &jsonl, SessionKind::Agy, true);
        if still != "agy" {
            as_claude(&mut app);
        }
        turn_began(&mut app, T0);
        if still == "unfocused" {
            app.focused = false;
        } else if still == "motion off" {
            app.seed_pref(|p| p.card_moves = false);
        }
        for ms in (0..crate::theme::PR_SHIMMER_MS).step_by(300) {
            let (fg, next) = words_fg(&mut app, ms);
            assert!(fg.iter().all(|c| *c == dim2), "{still}");
            assert_eq!(next, None, "{still}");
        }
    }
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn only_the_running_turn_s_thought_shows_and_it_holds_across_the_turn_s_end() {
    let jsonl = agy_prompt(T0) + &agy_step(1, T1, Some("Checking the schema."), None);
    // A thought from before the turn began is an earlier turn's.
    let (mut app, path) = page_on("arrive-stale", &jsonl, SessionKind::Agy, true);
    turn_began(&mut app, T2);
    assert!(!frame_at(&mut app, 0).0.iter().any(|l| l.contains("agy · thinking")));
    // Dated in the same second the turn began, before it: this turn's.
    let ms = mesimon_core::adopt::iso_ms(T1).unwrap();
    app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap().state_changed_at =
        Some(ms + 600);
    // The block comes in line by line, as any rows do.
    frame_at(&mut app, 10);
    assert!(frame_at(&mut app, 10 + 3 * LINE_MS).0.iter().any(|l| l.contains("agy · thinking")));
    // The turn ends: the block stays, still, while the reply is on its way.
    app.board_mut()
        .sessions
        .iter_mut()
        .find(|s| s.id == uuid_n(31))
        .unwrap()
        .set_state(SessionState::Idle { stop_reason: StopReason::EndTurn });
    let (held, next) = frame_at(&mut app, 200);
    assert!(held.iter().any(|l| l.contains("Checking the schema.")), "{held:#?}");
    assert!(next.is_some_and(|d| d.as_millis() as u64 <= HOLD_MS), "its end is booked");
    assert!(!frame_at(&mut app, 200 + HOLD_MS).0.iter().any(|l| l.contains("agy · thinking")));
    // The reply ends a hold at once, in the block's place.
    let (mut app, path2) = page_on("arrive-reply", &jsonl, SessionKind::Agy, true);
    turn_began(&mut app, T0);
    let (before, _) = frame_at(&mut app, 0);
    let head = row_of(&before, "agy · thinking").unwrap();
    append(&path2, &agy_step(2, T2, None, Some("Fixed.")));
    reread(&mut app);
    app.board_mut()
        .sessions
        .iter_mut()
        .find(|s| s.id == uuid_n(31))
        .unwrap()
        .set_state(SessionState::Idle { stop_reason: StopReason::EndTurn });
    let (after, _) = frame_at(&mut app, 50);
    assert!(!after.iter().any(|l| l.contains("agy · thinking")), "{after:#?}");
    assert_eq!(
        row_of(&after, "  agy  "),
        Some(head),
        "the reply's head on the block's: {after:#?}"
    );
    assert!(after[head + 1].contains("Fixed."), "{after:#?}");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    let _ = std::fs::remove_dir_all(path2.parent().unwrap());
}

#[test]
fn a_later_turn_and_a_page_come_back_to_never_cross_over_from_old_words() {
    let jsonl = agy_prompt(T0) + &agy_step(1, T1, Some("Checking the schema."), None);
    let (mut app, path) = page_on("arrive-turns", &jsonl, SessionKind::Agy, true);
    turn_began(&mut app, T0);
    let (lines, _) = frame_at(&mut app, 0);
    assert!(lines.iter().any(|l| l.contains("Checking the schema.")), "{lines:#?}");
    frame_at(&mut app, 100);
    // Turn 1 ends with its reply; minutes later Turn 2 thinks.
    append(&path, &agy_step(2, T2, None, Some("Fixed.")));
    reread(&mut app);
    seat_of(&mut app).set_state(SessionState::Idle { stop_reason: StopReason::EndTurn });
    frame_at(&mut app, 200);
    frame_at(&mut app, 200 + HOLD_MS);
    const T3: &str = "2026-11-30T10:05:00Z";
    const T4: &str = "2026-11-30T10:05:02Z";
    append(&path, &agy_prompt(T3).replace("\"step_index\":0", "\"step_index\":3"));
    append(&path, &agy_step(4, T4, Some("Patching strip_hints."), None));
    reread(&mut app);
    seat_of(&mut app).set_state(SessionState::Running);
    turn_began(&mut app, T3);
    let mut saw = false;
    for ms in (300_000..300_000 + 2 * WIPE_MS + LINE_MS * MAX_STEPS as u64).step_by(20) {
        let (lines, _) = frame_at(&mut app, ms);
        assert!(!lines.iter().any(|l| l.contains("schema")), "{ms}: turn one's words: {lines:#?}");
        saw |= lines.iter().any(|l| l.contains("Patching strip_hints."));
    }
    assert!(saw, "turn two's thought, alone");
    // Away to the board and back, a newer thought is simply there.
    app.screen = Screen::Board;
    frame_at(&mut app, 400_000);
    append(&path, &agy_step(5, T4, Some("Measuring at eighty columns."), None));
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    reread(&mut app);
    for ms in (400_100..400_100 + 2 * WIPE_MS + LINE_MS * MAX_STEPS as u64).step_by(20) {
        let (lines, _) = frame_at(&mut app, ms);
        assert!(
            !lines.iter().any(|l| l.contains("strip_hints")),
            "{ms}: the page's old words: {lines:#?}"
        );
    }
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn a_page_of_thoughts_alone_draws_the_block_and_the_dialog_never_opens_on_it() {
    let jsonl = agy_step(1, T1, Some("Reading the ticket."), None);
    let (mut app, path) = page_on("arrive-only", &jsonl, SessionKind::Agy, false);
    turn_began(&mut app, T0);
    let (lines, _) = frame_at(&mut app, 0);
    let head = row_of(&lines, "agy · thinking").expect("the block alone");
    assert!(lines[head + 1].contains("Reading the ticket."), "{lines:#?}");
    assert_eq!(
        lines.iter().filter(|l| l.contains("Reading the ticket.")).count(),
        1,
        "never twice"
    );
    assert!(app.page_transcripts[&uuid_n(31)].is_empty());
    app.screen = Screen::Board;
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app.open_transcript();
    assert!(!matches!(app.mode, Mode::Transcript { .. }), "no `0 of 0` dialog");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

// ---- what it costs ----------------------------------------------------------

#[derive(Clone, Default)]
struct Tty(Rc<RefCell<Vec<u8>>>);

impl std::io::Write for Tty {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Bytes the terminal is sent while an arrival of `added` reply rows comes
/// in over the pane at 120×30, by frame, with nothing else moving (`(app.now)`
/// is frozen between steps, the spinner's own clock aside).
fn arrival_bytes(added: usize, motion: bool) -> Vec<usize> {
    let jsonl = claude("user", "fix it") + &claude("assistant", &many(30));
    let (mut app, path) =
        page_on(&format!("arrive-bytes-{added}-{motion}"), &jsonl, SessionKind::Claude, true);
    app.seed_pref(|p| p.card_moves = motion);
    // The rail's working spinner keeps its own clock: stopped, so the count
    // is the conversation's alone.
    app.spin_epoch.set(Some(std::time::Instant::now() + std::time::Duration::from_secs(3600)));
    let tty = Tty::default();
    let options = TerminalOptions { viewport: Viewport::Fixed(Rect::new(0, 0, 120, 30)) };
    let mut term = ratatui::Terminal::with_options(
        crate::quiet::Quiet::for_terminal(tty.clone(), None),
        options,
    )
    .unwrap();
    let mut draw = |app: &mut App, ms: u64| -> (usize, Option<std::time::Duration>) {
        clock(app, ms);
        let ((), next) = crate::frame_clock::collect(|| {
            crate::quiet::draw(&mut term, |f| crate::ui::draw(f, app)).unwrap();
        });
        (std::mem::take(&mut *tty.0.borrow_mut()).len(), next)
    };
    draw(&mut app, 0);
    draw(&mut app, 1);
    append(&path, &claude("assistant", &many(added).replace("Line", "Next")));
    reread(&mut app);
    let mut out = Vec::new();
    let mut now = 1_000;
    loop {
        let (bytes, next) = draw(&mut app, now);
        out.push(bytes);
        match next.map(|d| d.as_millis() as u64).filter(|&d| d <= LINE_MS) {
            Some(d) => now += d,
            None => break,
        }
        assert!(out.len() <= MAX_STEPS + 1, "{added}: no more than {MAX_STEPS} steps");
    }
    let (idle, _) = draw(&mut app, now + 1);
    assert_eq!(idle, 0, "a frame that changes nothing writes nothing");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    out
}

#[test]
fn an_arrival_costs_at_most_twelve_frames_and_nothing_once_it_lands() {
    for added in [2, 6, 40] {
        let lined = arrival_bytes(added, true);
        let whole = arrival_bytes(added, false);
        assert_eq!(whole.len(), 1, "{added}: without motion, one frame");
        assert!(lined.len() <= MAX_STEPS, "{added}: {} frames", lined.len());
        assert!(lined.iter().all(|&b| b > 0), "{added}: every step writes: {lined:?}");
        let sum: usize = lined.iter().sum();
        eprintln!(
            "T-1601 R6: {added} reply paragraphs over the pane at 120x30: {} frames, {sum} bytes \
             (largest {}), against one frame of {} bytes without motion",
            lined.len(),
            lined.iter().max().unwrap(),
            whole[0],
        );
    }
}
