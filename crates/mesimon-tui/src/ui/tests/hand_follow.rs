//! A small agy conversation in the shape of the three-step CSV demo.
//! Only files created by this fixture are ever appended to.
use super::*;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const HISTORY: &str = include_str!("../../../testdata/person_hands/three_steps.jsonl");
const STEP_TWO: &str = "Step 2: Confirm integer cents or two-place decimals?";
const STEP_THREE: &str = "Step 3: Confirm removal of the old --xls export?";

struct History(PathBuf);

impl Drop for History {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}

// The fake daemon holds the completed board. Its earlier two-hand snapshot
// stays on screen until refresh. Native output arrives independently.
fn csv(name: &str, records: usize, hands: usize) -> (App, History) {
    let initial = HISTORY.split_inclusive('\n').take(records).collect::<String>();
    let history = History(write_transcript(name, &initial));
    let mut b = board(3, false);
    let session = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    session.kind = SessionKind::Agy;
    session.transcript_path = Some(history.0.to_str().unwrap().into());
    let ticket = b.ticket_mut(ulid_n(5)).unwrap();
    ticket.title = "CSV export for the accountant".into();
    let open = &mut ticket.open_hands;
    for (h, reason) in
        open.iter_mut().zip(["Step 1: Confirm the CSV headers?", STEP_TWO, STEP_THREE])
    {
        h.reason = reason.into();
    }
    let mut app = app_graphite(b);
    app.board_mut().ticket_mut(ulid_n(5)).unwrap().open_hands.truncate(hands);
    open_ticket(&mut app);
    (app, history)
}

fn append(app: &mut App, history: &History, from: usize, to: usize, arrived: &str) {
    let mut file = std::fs::OpenOptions::new().append(true).open(&history.0).unwrap();
    for line in HISTORY.lines().take(to).skip(from) {
        writeln!(file, "{line}").unwrap();
    }
    let until = Instant::now() + Duration::from_secs(4);
    loop {
        app.poll_page_transcript();
        let doc = &app.page_transcripts[&uuid_n(51)];
        if doc.messages().iter().any(|m| doc.text(m).contains(arrived)) {
            break;
        }
        assert!(Instant::now() < until, "native transcript never delivered {arrived}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

// Check the preview alone: the rail and the agent's prose also name the task.
fn at_two(app: &App, w: u16) {
    let buf = cells(app, w, 30);
    assert_eq!(app.selected_hand(ulid_n(5)), Some("h2"));
    lit_two(&buf);
}

/// Step 2 wears the selection: by `›` on its head, and on its rail row
/// where the rail stands.
fn lit_two(buf: &Buffer) {
    let lines = preview(buf);
    let head = transcript_head(&lines, STEP_TWO);
    if buf.area.width >= 120 {
        assert!(marked_rail_reason(buf).unwrap().starts_with("Step 2:"));
    }
    assert!(lines[head].contains("› !"), "wrong raised-hand marker\n{}", lines.join("\n"));
}

#[test]
fn arrows_land_on_the_middle_native_raise_at_both_widths() {
    for w in [120, 80] {
        let (mut app, _history) = csv("csv-arrow", usize::MAX, 3);
        key(&mut app, KeyCode::Up);
        transcript_head(&preview(&cells(&app, w, 30)), STEP_THREE);
        key(&mut app, KeyCode::Up);
        // Full screen the walk glides there.
        settle_preview(&mut app);
        at_two(&app, w);
    }
}

#[test]
fn reselecting_a_paged_open_ask_reveals_its_raise_again() {
    let (mut app, _history) = csv("csv-reselect", usize::MAX, 3);
    select_open_hand(&mut app, "h2");
    at_two(&app, 120);
    golden("person_hands/step_two_120x30", &lines_of(&cells(&app, 120, 30)));
    key(&mut app, KeyCode::End);
    settle_preview(&mut app);
    let away = preview(&cells(&app, 120, 30));
    transcript_head(&away, STEP_THREE);
    assert!(!away.join("\n").contains(STEP_TWO));
    key(&mut app, KeyCode::Down);
    transcript_head(&preview(&cells(&app, 120, 30)), STEP_THREE);
    key(&mut app, KeyCode::Up);
    at_two(&app, 120);
}

#[test]
fn fresh_output_and_a_third_raise_keep_the_followed_second_raise_in_view() {
    let (mut app, history) = csv("csv-append", 6, 2);
    select_open_hand(&mut app, "h2");
    at_two(&app, 120);
    let doc = &app.page_transcripts[&uuid_n(51)];
    assert!(doc.messages().iter().any(|m| m.hand == Some(crate::transcript::Raise::Up)
        && doc.person_hand(m).is_some_and(|h| h.id == "h2")));
    assert_eq!(app.preview.view.get().offset, app.preview.view.get().max);
    // A 19-line reply from Step 2 lands, then Step 3's prompt and raise.
    append(&mut app, &history, 6, 7, "Invoice 1018");
    let after_reply = preview(&cells(&app, 120, 30));
    append(&mut app, &history, 7, 10, "Review the old workbook export.");
    app.refresh().unwrap();
    app.poll_page_transcript();
    let after_third_raise = preview(&cells(&app, 120, 30));
    assert_eq!(app.open_hand_ids(ulid_n(5)), ["h1", "h2", "h3"]);
    // The rail now has all three IDs when the final 24-line reply arrives.
    append(&mut app, &history, 10, 11, "Workbook review complete.");
    at_two(&app, 120);
    transcript_head(&after_reply, STEP_TWO);
    transcript_head(&after_third_raise, STEP_TWO);
}

#[test]
fn a_reply_keeps_the_focused_raise_on_the_same_screen_row_without_a_live_pane() {
    for (w, h) in SIZES {
        let (mut app, history) = csv("csv-append-position", 6, 2);
        select_open_hand(&mut app, "h2");
        let before = transcript_head(&preview(&cells(&app, w, h)), STEP_TWO);
        append(&mut app, &history, 6, 7, "Invoice 1018");
        let after = transcript_head(&preview(&cells(&app, w, h)), STEP_TWO);
        assert_eq!(after, before, "{w}×{h}");
    }
}

#[test]
fn a_wheel_at_the_foot_keeps_the_ask_pinned_through_arrivals() {
    use ratatui::crossterm::event::MouseEventKind::ScrollDown;
    let (mut app, history) = csv("csv-wheel-edge", 6, 2);
    select_open_hand(&mut app, "h2");
    let landed = cells(&app, 120, 30);
    let view = app.preview.view.get();
    assert_eq!(view.offset, view.max);
    mouse(&mut app, ScrollDown, spot_of(&preview(&landed), STEP_TWO));
    at_two(&app, 120);
    assert_eq!(app.preview.view.get().offset, view.offset);
    append(&mut app, &history, 6, 11, "Workbook review complete.");
    at_two(&app, 120);
}

#[test]
fn a_closing_brace_at_the_foot_releases_the_ask_and_follows_arrivals() {
    let (mut app, history) = csv("csv-brace-edge", 6, 2);
    select_open_hand(&mut app, "h2");
    at_two(&app, 120);
    let view = app.preview.view.get();
    assert_eq!(view.offset, view.max);

    page(&mut app, '}');
    assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
    assert_eq!(app.preview.view.get().offset, view.offset);

    append(&mut app, &history, 6, 11, "Workbook review complete.");
    cells(&app, 120, 30);
    app.land_arrivals();
    let foot = preview(&cells(&app, 120, 30)).join("\n");
    assert!(foot.contains("Workbook review complete."), "{foot}");
}

#[test]
fn late_native_history_keeps_the_already_selected_board_ask_in_view() {
    let (mut app, history) = csv("csv-late", 3, 2);
    select_open_hand(&mut app, "h2");
    at_two(&app, 120);
    // Native rows arrive on both sides of the formerly board-only raise.
    append(&mut app, &history, 3, 7, "Invoice 1018");
    let doc = &app.page_transcripts[&uuid_n(51)];
    assert!(doc.messages().iter().any(|m| m.hand == Some(crate::transcript::Raise::Up)
        && doc.person_hand(m).is_some_and(|h| h.id == "h2")));
    at_two(&app, 120);
}

#[test]
fn new_output_does_not_undo_a_manual_page_turn() {
    let (mut app, history) = csv("csv-manual", 7, 2);
    select_open_hand(&mut app, "h2");
    at_two(&app, 120);
    for _ in 0..4 {
        page(&mut app, '{');
        if !preview(&cells(&app, 120, 30)).join("\n").contains(STEP_TWO) {
            break;
        }
    }
    let samples = |buf: &Buffer| {
        preview(buf)
            .into_iter()
            .enumerate()
            .filter_map(|(y, l)| Some((y, l.split_once("Header sample ")?.1.get(..2)?.to_owned())))
            .collect::<Vec<_>>()
    };
    let before = samples(&cells(&app, 120, 30));
    assert!(before.len() >= 3);
    assert!(!preview(&cells(&app, 120, 30)).join("\n").contains(STEP_TWO));
    append(&mut app, &history, 7, 11, "Workbook review complete.");
    assert_eq!(samples(&cells(&app, 120, 30)), before);
    assert!(app.on_event(ratatui::crossterm::event::Event::Resize(80, 24)).unwrap());
    let narrow = cells(&app, 80, 24);
    assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
    assert_eq!(samples(&narrow).first().map(|(_, n)| n), Some(&before[0].1));
    assert!(!preview(&narrow).join("\n").contains(STEP_TWO));
}

#[test]
fn explicit_end_and_jump_continue_following_fresh_output() {
    for (jump, records) in [(false, 6), (false, 7), (true, 7)] {
        let (mut app, history) = csv("csv-end", records, 2);
        select_open_hand(&mut app, "h2");
        at_two(&app, 120);
        if jump {
            select_first_session(&mut app);
            assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
            cells(&app, 120, 30);
        }
        // End even at the clamped foot explicitly opts into following it.
        if jump {
            page(&mut app, '{');
        }
        let lines = preview(&cells(&app, 120, 30));
        if jump {
            click(&mut app, spot_of(&lines, "Jump to bottom"));
        } else {
            key(&mut app, KeyCode::End);
        }
        settle_preview(&mut app);
        cells(&app, 120, 30);
        assert_eq!(app.preview.view.get().offset, app.preview.view.get().max);
        append(&mut app, &history, records, 11, "Workbook review complete.");
        // The new rows come in line by line under a follower (T-1601),
        // and a press has them all there.
        cells(&app, 120, 30);
        app.land_arrivals();
        let foot = preview(&cells(&app, 120, 30)).join("\n");
        assert!(
            foot.contains("Workbook review complete.") && !foot.contains("Jump to bottom"),
            "{foot}"
        );
        if jump {
            assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
        } else {
            assert_eq!(app.selected_hand(ulid_n(5)), Some("h2"));
        }
    }
}

#[test]
fn switching_from_an_ask_to_the_agent_counts_new_replies_and_back_hides_jump() {
    let (mut app, history) = csv("csv-agent-jump", 6, 2);
    select_open_hand(&mut app, "h2");
    at_two(&app, 120);
    select_first_session(&mut app);
    assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
    cells(&app, 120, 30);
    page(&mut app, '{');
    let agent = cells(&app, 120, 30);
    spot_of(&preview(&agent), "Jump to bottom · ] ↓");
    // A reply, then another after the person's next prompt. Count replies,
    // independent of the number of wrapped lines, tool calls or rail hands.
    append(&mut app, &history, 6, 7, "Invoice 1018");
    let one = cells(&app, 120, 30);
    spot_of(&preview(&one), "1 new message · ] ↓");
    append(&mut app, &history, 7, 11, "Workbook review complete.");
    let two = cells(&app, 120, 30);
    let at = spot_of(&preview(&two), "2 new messages · ] ↓");
    click(&mut app, at);
    settle_preview(&mut app);
    let foot = preview(&cells(&app, 120, 30)).join("\n");
    assert!(foot.contains("Workbook review complete.") && !foot.contains("new messages"), "{foot}");
    select_open_hand(&mut app, "h2");
    at_two(&app, 120);
    let ask = cells(&app, 120, 30);
    assert!(app.preview.view.get().offset < app.preview.view.get().max);
    assert_eq!(jump_control(&app, &ask), (None, None), "jump returned on the ask row");
}

#[test]
fn a_followed_open_raise_stays_visible_when_the_preview_narrows() {
    let (mut app, _history) = csv("csv-resize", usize::MAX, 3);
    select_open_hand(&mut app, "h2");
    at_two(&app, 120);
    at_two(&app, 80);
}

#[test]
fn shrinking_from_120x30_to_80x24_keeps_the_followed_raise_in_the_first_frame() {
    let (mut app, _history) = csv("csv-shrink", usize::MAX, 3);
    let mut term = Terminal::new(TestBackend::new(120, 30)).unwrap();
    select_open_hand(&mut app, "h2");
    let wide = term.draw(|f| crate::ui::draw(f, &app)).unwrap();
    transcript_head(&preview(wide.buffer), STEP_TWO);

    term.backend_mut().resize(80, 24);
    assert!(app.on_event(ratatui::crossterm::event::Event::Resize(80, 24)).unwrap());
    let narrow = term.draw(|f| crate::ui::draw(f, &app)).unwrap();
    assert_eq!(app.selected_hand(ulid_n(5)), Some("h2"));
    lit_two(narrow.buffer);
}

#[test]
fn selecting_before_the_first_native_history_opens_lands_on_the_raise() {
    let (initial, _history) = csv("csv-first-load", usize::MAX, 3);
    let mut app = app_graphite((*initial.board).clone());
    app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().transcript_path =
        None;
    open_ticket(&mut app);
    select_open_hand(&mut app, "h2");
    // No native history has been composed yet when the arrow lands.
    assert!(!app.page_transcripts.contains_key(&uuid_n(51)));
    app.refresh().unwrap();
    assert!(app.poll_page_transcript());
    at_two(&app, 120);
}

/// The step's `why` given as a typed ask, on the conversation's own raise.
fn typed_two(app: &mut App, why: &str) {
    let t = app.board_mut().ticket_mut(ulid_n(5)).unwrap();
    let mut two = serde_json::to_value(&t.open_hands[1]).unwrap();
    two["ask"] = serde_json::json!({"kind":"step","why":why});
    two["revision"] = serde_json::json!(1);
    two["status"] = serde_json::json!("open");
    t.open_hands[1] = serde_json::from_value(two).unwrap();
}

/// T-1786 R4 on the conversation's own raise: the reason in the needs-you
/// ink and the `why` folded in the page's, at the smallest split page and a
/// wide one; and the drawn
/// message follows the selection (E15): folded to its reason while another
/// hand is selected, open again when it is, never a stale drawing.
#[test]
fn a_typed_raise_in_its_conversation_folds_with_the_selection() {
    use super::hand_detail::{ink_of, UPLOADED_WHY};
    for (w, h) in RAIL_SIZES {
        let (mut app, _history) = csv("csv-typed", usize::MAX, 3);
        typed_two(&mut app, UPLOADED_WHY);
        select_open_hand(&mut app, "h2");
        let buf = cells(&app, w, h);
        let text = lines_of(&buf).join("\n");
        assert!(text.contains("store accepted") && text.contains("more rows ∙ tab more"), "{text}");
        assert!(!text.contains("Not verified"), "{text}");
        let attn = app.theme.attn_text().fg;
        // The rail cuts its copy of the reason before these words.
        assert_eq!(ink_of(&buf, "two-place decimals?").fg, attn);
        assert_ne!(ink_of(&buf, "store accepted").fg, attn, "the why is no alarm");
    }
    let (mut app, _history) = csv("csv-refold", usize::MAX, 3);
    typed_two(&mut app, UPLOADED_WHY);
    let tall = |app: &App| lines_of(&cells(app, 120, 160)).join("\n");
    select_open_hand(&mut app, "h1");
    let text = tall(&app);
    assert!(text.contains(STEP_TWO) && !text.contains("store accepted"), "{text}");
    select_open_hand(&mut app, "h2");
    assert!(tall(&app).contains("store accepted"), "opened again: {}", tall(&app));
    select_open_hand(&mut app, "h1");
    assert!(!tall(&app).contains("store accepted"), "folded again: {}", tall(&app));
}

/// T-1786 R6 on the conversation's own raise: a link and a command folded
/// away are never what `^n` picks on the page.
#[test]
fn a_folded_link_in_a_conversation_is_never_walked() {
    let (mut app, _history) = csv("csv-tail", usize::MAX, 3);
    typed_two(&mut app, super::hand_detail::TAIL_WHY);
    select_open_hand(&mut app, "h2");
    let text = lines_of(&cells(&app, 120, 30)).join("\n");
    assert!(text.contains("tab more") && !text.contains("example.com/hidden"), "{text}");
    for _ in 0..6 {
        app.handle_key(KeyCode::Char('n'), KeyModifiers::CONTROL).unwrap();
        cells(&app, 120, 30);
        let picked = app.picked_link().map(|l| l.text);
        assert!(
            !picked.as_deref().is_some_and(|t| t.contains("hidden") || t.contains("xtask")),
            "{picked:?}"
        );
    }
}

#[test]
fn a_revised_why_ticket_in_the_conversation_keeps_hover_and_ctrl_click() {
    let (mut app, _history) = csv("csv-revised-ticket", 6, 2);
    typed_two(&mut app, "No address.");
    let form = "https://q.example/form";
    let h = &mut app.board_mut().ticket_mut(ulid_n(5)).unwrap().open_hands[1];
    h.details.ask.as_mut().unwrap().url = Some(form.into());
    select_open_hand(&mut app, "h2");
    cells(&app, 120, 30);
    next_link(&mut app);
    assert_eq!(app.picked_link().unwrap().text, form);

    let h = &mut app.board_mut().ticket_mut(ulid_n(5)).unwrap().open_hands[1];
    h.details.revision += 1;
    h.details.ask.as_mut().unwrap().why = "Depends on T-1".into();
    app.poll_page_transcript();
    super::hand_detail::assert_revised_why_ticket_opens(&mut app);
}

/// Blocker 3 of the cold review (T-1786): the last line of a folded `why`
/// moved into the hand's link field joins to the same words, and the page
/// still draws the link row at once: the drawing is stamped by each field.
#[test]
fn a_why_line_moved_to_the_link_field_draws_the_link_row() {
    let (mut app, _history) = csv("csv-moved", usize::MAX, 3);
    typed_two(&mut app, "One.\n\nTwo.\n\nThree.\nhttps://example.com/moved");
    select_open_hand(&mut app, "h2");
    let text = lines_of(&cells(&app, 120, 30)).join("\n");
    assert!(text.contains("tab more") && !text.contains("example.com/moved"), "{text}");
    let t = app.board_mut().ticket_mut(ulid_n(5)).unwrap();
    let mut two = serde_json::to_value(&t.open_hands[1]).unwrap();
    two["ask"] = serde_json::json!({"kind":"step","why":"One.\n\nTwo.\n\nThree.",
                                    "url":"https://example.com/moved"});
    t.open_hands[1] = serde_json::from_value(two).unwrap();
    app.poll_page_transcript();
    let text = lines_of(&cells(&app, 120, 30)).join("\n");
    assert!(text.contains("example.com/moved"), "the link row: {text}");
}
