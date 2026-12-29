//! One ticket visit, driven by the same keys as the terminal client.
use super::*;
use crate::app::RailRow;
use mesimon_core::command::Command;

const SIZES: [(u16, u16); 2] = [(80, 24), (120, 30)];
/// Where the rail stands beside the conversation, from the smallest window
/// with room for both (T-2180).
const RAIL_SIZES: [(u16, u16); 2] =
    [(crate::ui::ticket::SPLIT_MIN_W, crate::ui::ticket::SPLIT_MIN_H), (120, 30)];
const REASONS: [&str; 3] = ["Keep the accent?", "Which width?", "Ship the change?"];

fn proofs(n: usize) -> Board {
    let ticket = ulid_n(5);
    let mut b = board(n, false);
    let live = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    live.kind = SessionKind::Agy;
    let files = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/person_hands");
    live.transcript_path = Some(format!("{files}/proof.jsonl"));
    let mut other =
        session(52, ticket, SessionKind::Agy, SessionState::Exited { reason: ExitReason::Killed });
    other.transcript_path = Some(format!("{files}/measure.jsonl"));
    b.sessions.push(other);
    let t = b.ticket_mut(ticket).unwrap();
    if n >= 2 {
        t.open_hands[1].by = format!("agent:{}", uuid_n(52));
    }
    t.notes.push(
        serde_json::from_value(json!({
            "id":ulid_n(90), "name":"Print proofs", "created_at":"@1"
        }))
        .unwrap(),
    );
    b
}

fn key(app: &mut App, code: KeyCode) {
    app.handle_key(code, KeyModifiers::NONE).unwrap();
    app.poll_page_transcript();
}

pub(super) fn open_ticket(app: &mut App) {
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    key(app, KeyCode::Char(' '));
    assert!(matches!(app.screen, Screen::Ticket { ticket, .. } if ticket == ulid_n(5)));
}

// Only cells in the NEEDS YOU rail, never a duplicate in the conversation.
fn rail_entries(buf: &ratatui::buffer::Buffer) -> Vec<(String, u16, u16)> {
    let lines = lines_of(buf);
    let Some((y, heading)) = lines.iter().enumerate().find(|(_, s)| s.contains("NEEDS YOU")) else {
        return Vec::new();
    };
    let left = heading[..heading.find("NEEDS YOU").unwrap()].width().saturating_sub(2) as u16;
    let mut entries = Vec::new();
    for row in y as u16 + 1..buf.area().height - 1 {
        let text: String = (left..buf.area().width).map(|x| buf[(x, row)].symbol()).collect();
        if text.contains("SESSIONS")
            || text.contains("NOTES")
            || text.contains("raised a hand")
            || text.contains("PREVIEW")
        {
            break;
        }
        for reason in REASONS {
            if let Some(i) = text.find(reason) {
                entries.push((reason.to_owned(), left + text[..i].width() as u16, row));
            }
        }
    }
    entries
}

fn expect_rail(app: &App, size: (u16, u16), reasons: &[&str], picked: Option<&str>) {
    let buf = cells(app, size.0, size.1);
    let entries = rail_entries(&buf);
    let screen = lines_of(&buf).join("\n");
    assert_eq!(entries.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), reasons, "{screen}");
    for (words, x, y) in entries {
        assert_eq!(
            Some(buf[(x, y)].bg) == app.theme.bg,
            Some(words.as_str()) == picked,
            "rail cursor at {words}\n{screen}"
        );
    }
}

fn transcript_head(lines: &[String], reason: &str) -> usize {
    lines
        .windows(2)
        .position(|p| {
            p[0].contains("agy raised a hand")
                && p[1].trim_start_matches([' ', '▎']).starts_with(reason)
        })
        .unwrap_or_else(|| panic!("raise and body for {reason}\n{}", lines.join("\n")))
}

#[test]
fn ticket_footer_keeps_the_way_back_beside_the_live_session_keys() {
    let mut app = app_graphite(proofs(1));
    open_ticket(&mut app);
    for (w, h) in SIZES {
        let lines = render(&app, w, h);
        let footer = lines.last().unwrap().split_whitespace().collect::<Vec<_>>().join(" ");
        let keys = if w == 80 {
            "s notes, sessions ∙ n describe ∙ enter focus ∙ jk scroll"
        } else {
            "jk select row ∙ enter focus ∙ alt+enter ask agent ∙ r rename ∙ n describe"
        };
        assert_eq!(footer, format!("{keys} esc board ∙ ? keys"));
    }
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.screen, Screen::Board);
}

#[test]
fn short_ticket_help_keeps_edit_keys_on_a_focused_hand() {
    let mut app = app_graphite(proofs(3));
    app.rich_keys = true;
    let mut wt = tagged_worktree();
    wt.ticket = ulid_n(5);
    app.worktrees.push(wt);
    open_ticket(&mut app);
    key(&mut app, KeyCode::Up);
    assert!(app.ctx().hand_focused && app.ctx().has_worktree);
    key(&mut app, KeyCode::Char('?'));
    let rows = render(&app, 80, 24);
    for (key, word) in [("r", "rename"), ("n", "describe")] {
        assert!(
            rows.iter().any(|line| line.contains('│')
                && line.contains(&format!(" {key} "))
                && line.contains(word)),
            "{rows:#?}"
        );
    }
    assert!(rows.join("\n").contains("esc close"));
    assert!(!rows.join("\n").contains("delete"));
}

#[test]
fn up_from_the_first_session_walks_newest_to_oldest_and_down_retraces_the_rail() {
    for (w, h) in RAIL_SIZES {
        let mut app = app_graphite(proofs(3));
        open_ticket(&mut app);
        assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
        let entry = render(&app, w, h);
        let sessions = spot_of(&entry, "SESSIONS").1;
        assert!(spot_of(&entry, "NEEDS YOU").1 < sessions && sessions < spot_of(&entry, "NOTES").1);
        for (id, reason) in ["h3", "h2", "h1"].into_iter().zip(REASONS.into_iter().rev()) {
            key(&mut app, KeyCode::Up);
            assert_eq!(app.selected_hand(ulid_n(5)), Some(id));
            expect_rail(&app, (w, h), &REASONS, Some(reason));
            transcript_head(&viewport::preview(&cells(&app, w, h)), reason);
        }
        for reason in &REASONS[1..] {
            key(&mut app, KeyCode::Down);
            expect_rail(&app, (w, h), &REASONS, Some(reason));
            let frame = cells(&app, w, h);
            transcript_head(&viewport::preview(&frame), reason);
            for (_, x, y) in rail_entries(&frame) {
                let mark = &frame[(x - 2, y)];
                assert_eq!(mark.symbol(), "!");
                assert_eq!(Some(mark.fg), app.theme.attn_text().fg);
                assert_eq!(frame[(x - 5, y)].bg, frame[(x, y)].bg);
            }
        }
        for sid in [51, 52] {
            key(&mut app, KeyCode::Down);
            assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(sid)));
        }
        key(&mut app, KeyCode::Down);
        assert!(matches!(app.rail_row(), Some(RailRow::Note(n)) if n.id == ulid_n(90)));
    }
}

#[test]
fn a_new_hand_section_keeps_the_session_under_the_cursor() {
    for (w, h) in RAIL_SIZES {
        let mut app = app_graphite(proofs(3));
        app.board_mut().ticket_mut(ulid_n(5)).unwrap().open_hands.clear();
        open_ticket(&mut app);
        key(&mut app, KeyCode::Down);
        let before = cells(&app, w, h);
        assert!(!lines_of(&before).join("\n").contains("NEEDS YOU"));
        assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(52)));
        app.refresh().unwrap();
        let after = cells(&app, w, h);
        assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(52)));
        let session_row = |frame: &ratatui::buffer::Buffer| {
            let lines = lines_of(frame);
            let (x, head) = spot_of(&lines, "SESSIONS");
            let y = (head + 1..h)
                .filter(|&y| {
                    lines[y as usize].chars().skip(x as usize).collect::<String>().contains("agy")
                })
                .nth(1)
                .expect("second session");
            assert_eq!(Some(frame[(x, y)].bg), app.theme.bg);
            y
        };
        assert!(
            session_row(&after) > session_row(&before),
            "hands appeared above the focused session"
        );
    }
}

#[test]
fn arrows_and_clicks_resolve_visible_ids_in_a_scrolled_hand_list() {
    for (w, h) in RAIL_SIZES {
        let ticket = ulid_n(5);
        let mut app = app_graphite(proofs(3));
        open_ticket(&mut app);
        // Five batches of six printer proofs arrive in this visit. Each
        // earlier batch has closed by the next snapshot, leaving its dim
        // rows. Only the three native asks and one batch are open at once.
        for batch in 0..5 {
            let hands = &mut app.board_mut().ticket_mut(ticket).unwrap().open_hands;
            hands.truncate(3);
            let latest = hands[2].clone();
            for i in (6 * batch + 1)..=(6 * batch + 6) {
                let mut hand = latest.clone();
                hand.id = format!("print-{i}");
                hand.reason = format!("Approve proof {i}?");
                hand.at_ms += i;
                hands.push(hand);
            }
            app.visit_hands(ticket);
        }
        select_first_session(&mut app);
        key(&mut app, KeyCode::Up);
        let bottom = cells(&app, w, h);
        assert_eq!(app.selected_hand(ticket), Some("print-30"));
        assert_eq!(marked_rail_reason(&bottom).as_deref(), Some("Approve proof 30?"));
        transcript_head(&viewport::preview(&bottom), "Approve proof 30?");
        let lines = lines_of(&bottom);
        let (x, header) = spot_of(&lines, "NEEDS YOU");
        let rail: Vec<_> = lines[header as usize..]
            .iter()
            .map(|line| line.chars().skip(x as usize).collect::<String>())
            .take_while(|line| !line.contains("SESSIONS") && !line.contains("PREVIEW"))
            .collect();
        assert!(!rail.iter().any(|line| line.contains(REASONS[0])));
        let (_, row) = spot_of(&rail, "Approve proof 29?");
        click(&mut app, (x, header + row));
        app.poll_page_transcript();
        let previous = cells(&app, w, h);
        assert_eq!(app.selected_hand(ticket), Some("print-29"));
        transcript_head(&viewport::preview(&previous), "Approve proof 29?");
        for _ in 0..31 {
            key(&mut app, KeyCode::Up);
        }
        let top = cells(&app, w, h);
        assert_eq!(app.selected_hand(ticket), Some("h1"));
        assert_eq!(marked_rail_reason(&top).as_deref(), Some(REASONS[0]));
        transcript_head(&viewport::preview(&top), REASONS[0]);
        let (_, x, y) = rail_entries(&top).into_iter().find(|r| r.0 == REASONS[1]).unwrap();
        click(&mut app, (x, y));
        app.poll_page_transcript();
        let clicked = cells(&app, w, h);
        assert_eq!(app.selected_hand(ulid_n(5)), Some("h2"));
        assert_eq!(marked_rail_reason(&clicked).as_deref(), Some(REASONS[1]));
        transcript_head(&viewport::preview(&clicked), REASONS[1]);
    }
}

#[test]
fn clicking_either_asker_and_the_session_uses_the_drawn_rail_rows() {
    for (w, h) in RAIL_SIZES {
        let mut app = app_graphite(proofs(3));
        open_ticket(&mut app);
        for (id, reason) in [("h2", REASONS[1]), ("h3", REASONS[2])] {
            let frame = cells(&app, w, h);
            let (_, x, y) = rail_entries(&frame).into_iter().find(|r| r.0 == reason).unwrap();
            click(&mut app, (x, y));
            app.poll_page_transcript();
            let selected = cells(&app, w, h);
            assert_eq!(app.selected_hand(ulid_n(5)), Some(id));
            assert_eq!(marked_rail_reason(&selected).as_deref(), Some(reason));
            transcript_head(&viewport::preview(&selected), reason);
        }
        let frame = render(&app, w, h);
        let (x, header) = spot_of(&frame, "SESSIONS");
        let y = (header + 1..h)
            .find(|&y| {
                frame[y as usize].chars().skip(x as usize).collect::<String>().contains("agy")
            })
            .unwrap();
        click(&mut app, (x, y));
        app.poll_page_transcript();
        assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
        let agent = render(&app, w, h);
        let foot = agent.last().unwrap();
        assert!(!offers_x(foot), "{foot}");
    }
}

#[test]
fn after_the_hands_down_visits_shell_terminal_offer_and_note() {
    let mut b = proofs(1);
    b.sessions.retain(|s| s.id != uuid_n(52));
    b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().kind = SessionKind::Bash;
    let mut app = app_graphite(b);
    let ticket = ulid_n(5);
    app.terminals.push(mesimon_core::command::TerminalItem {
        ticket: Some(ticket),
        foreground: None,
        pane_key: None,
    });
    open_ticket(&mut app);
    select_first_session(&mut app);
    key(&mut app, KeyCode::Up);
    assert_eq!(app.selected_hand(ticket), Some("h1"));
    key(&mut app, KeyCode::Down);
    assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
    key(&mut app, KeyCode::Down);
    assert!(matches!(app.rail_row(), Some(RailRow::Terminal(t)) if t.ticket == Some(ticket)));
    key(&mut app, KeyCode::Down);
    assert!(matches!(app.rail_row(), Some(RailRow::NewAgent)));
    key(&mut app, KeyCode::Down);
    assert!(matches!(app.rail_row(), Some(RailRow::Note(n)) if n.id == ulid_n(90)));
}

#[test]
fn narrow_selection_reveals_the_matching_agy_raise() {
    check_reveal((80, 24));
}

#[test]
fn wide_selection_reveals_the_matching_agy_raise() {
    check_reveal((120, 30));
}

fn check_reveal(size: (u16, u16)) {
    let mut app = app_graphite(proofs(3));
    open_ticket(&mut app);
    let asks = ["h1", "h2", "h3"].into_iter().zip(REASONS).zip(["accent", "width", "release"]);
    for ((id, reason), topic) in asks.rev() {
        // `s` lists the other session's hand on a small page (T-2180).
        render(&app, size.0, size.1);
        select_open_hand(&mut app, id);
        let lines = render(&app, size.0, size.1);
        let head = transcript_head(&lines, reason);
        // Either side of the native call is context. The long sample after
        // each proof keeps a reader sitting at the tail from passing.
        let before = format!("Read the {topic} proof.");
        let after = format!("{topic} proof complete.");
        assert!(
            lines[..head].iter().any(|s| s.contains(&before))
                || lines[head + 2..].iter().any(|s| s.to_lowercase().contains(&after)),
            "{}",
            lines.join("\n")
        );
    }
}

/// The person lowers the selected hand by its id, from its sheet (T-1962:
/// the page's `X` is a decided proposal's alone). The cursor, the rows and
/// the reading position stay; the row is faded until the person leaves.
#[test]
fn lower_by_id_keeps_cursor_rows_and_reading_position() {
    for size in RAIL_SIZES {
        let (mut app, sent) = App::for_test_logged(
            proofs(3),
            Theme::new(Flavor::Graphite, Profile::TrueColor),
            false,
        );
        open_ticket(&mut app);
        select_hand_from_top(&mut app, 1);
        let before = cells(&app, size.0, size.1);
        let entries = rail_entries(&before);
        let old_screen = app.screen.clone();
        let before_lines = lines_of(&before);
        // The page's own `X` lowers nothing.
        press(&mut app, 'X');
        assert_eq!(app.open_hand_ids(ulid_n(5)), ["h1", "h2", "h3"]);
        lower_from_sheet(&mut app);
        assert_eq!(
            app.open_hand_ids(ulid_n(5)),
            ["h1", "h3"],
            "only the middle id closes immediately"
        );
        let command =
            Command::LowerHandById { ticket: ulid_n(5), hand: "h2".into(), revision: None };
        let log = sent.borrow();
        assert_eq!(
            log.iter().filter(|s| s.starts_with("LowerHand")).collect::<Vec<_>>(),
            [&format!("{command:?}")]
        );
        drop(log);
        app.poll_page_transcript();
        assert_eq!(app.screen, old_screen);
        expect_rail(&app, size, &REASONS, Some(REASONS[1]));
        let after = cells(&app, size.0, size.1);
        let after_entries = rail_entries(&after);
        assert_eq!(
            entries.iter().map(|e| e.2).collect::<Vec<_>>(),
            after_entries.iter().map(|e| e.2).collect::<Vec<_>>()
        );
        let (_, x, y) = after_entries[1];
        assert_eq!(Some(after[(x, y)].fg), app.theme.attn_faded().fg);
        let after_lines = lines_of(&after);
        let head = transcript_head(&before_lines, REASONS[1]);
        assert_eq!(transcript_head(&after_lines, REASONS[1]), head);
        let (actor_x, _) = spot_of(&after_lines[head..=head], "lowered by you");
        assert_eq!(Some(after[(actor_x, head as u16)].fg), app.theme.dim2().fg);
        let (x, _) = spot_of(&after_lines[head + 1..head + 2], REASONS[1]);
        assert_eq!(Some(after[(x, head as u16 + 1)].fg), app.theme.attn_faded().fg);
        for context in ["Read the width proof.", "Width proof complete.", "Width sample 01"] {
            let row = |lines: &[String]| lines.iter().position(|l| l.contains(context));
            assert_eq!(row(&before_lines), row(&after_lines), "reading position of {context}");
        }
        assert!(!after_lines.last().unwrap().contains("enter answer"));
        // The faded row holds no detail, so Enter opens nothing (T-2131),
        // and `X` lowers nothing.
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
        assert!(app.answers.sheet.is_none());
        assert!(matches!(app.mode, crate::app::Mode::Normal));
        press(&mut app, 'X');
        assert_eq!(app.open_hand_ids(ulid_n(5)), ["h1", "h3"]);
    }
}

#[test]
fn lowered_rows_last_the_visit_and_reentry_reclaims_the_space() {
    for size in RAIL_SIZES {
        let mut app = app_graphite(proofs(2));
        open_ticket(&mut app);
        select_open_hand(&mut app, "h1");
        render(&app, size.0, size.1);
        lower_from_sheet(&mut app);
        key(&mut app, KeyCode::Down);
        expect_rail(&app, size, &REASONS[..2], Some(REASONS[1]));
        key(&mut app, KeyCode::Up);
        expect_rail(&app, size, &REASONS[..2], Some(REASONS[0]));
        key(&mut app, KeyCode::Char('q'));
        assert_eq!(app.screen, Screen::Board);
        open_ticket(&mut app);
        expect_rail(&app, size, &REASONS[1..2], None);
        select_hand_from_top(&mut app, 0);
        render(&app, size.0, size.1);
        lower_from_sheet(&mut app);
        assert!(app.open_hand_ids(ulid_n(5)).is_empty());
        expect_rail(&app, size, &REASONS[1..2], Some(REASONS[1]));
        key(&mut app, KeyCode::Down);
        assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
        expect_rail(&app, size, &REASONS[1..2], None);
        key(&mut app, KeyCode::Up);
        expect_rail(&app, size, &REASONS[1..2], Some(REASONS[1]));
        key(&mut app, KeyCode::Char('q'));
        open_ticket(&mut app);
        let lines = render(&app, size.0, size.1);
        assert!(!lines.join("\n").contains("NEEDS YOU"));
        assert_eq!(
            spot_of(&lines, "NOTES").1 - spot_of(&lines, "SESSIONS").1,
            7,
            "sessions and notes keep the original spacing"
        );
        assert_eq!(
            app.board
                .ticket(ulid_n(5))
                .unwrap()
                .closed_hands
                .iter()
                .map(|h| h.hand.id.as_str())
                .collect::<Vec<_>>(),
            ["h1", "h2"]
        );
        key(&mut app, KeyCode::Down);
        for (session, id, reason) in [(51, "h1", REASONS[0]), (52, "h2", REASONS[1])] {
            let doc = &app.page_transcripts[&uuid_n(session)];
            let message = doc
                .messages()
                .iter()
                .find(|m| doc.person_hand(m).is_some_and(|h| h.id == id))
                .expect("original call in the asker's history");
            assert_eq!(doc.text(message), reason);
            assert!(doc
                .person_hand(message)
                .unwrap()
                .closed
                .as_deref()
                .unwrap()
                .starts_with("lowered by you"));
        }
    }
}

#[test]
fn session_focus_returns_to_its_row_and_lower_and_sleep_have_distinct_targets() {
    let (mut app, sent) = App::for_test_logged(
        board(1, false),
        Theme::new(Flavor::Graphite, Profile::TrueColor),
        false,
    );
    open_ticket(&mut app);
    key(&mut app, KeyCode::Enter);
    assert!(app.pending_attach.take().is_some());
    app.after_handover().unwrap();
    assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
    assert!(sent.borrow().contains(&format!("{:?}", Command::FocusEnd { session: uuid_n(51) })));
    let session = render(&app, 120, 30).join("\n");
    assert!(session.contains("x sleep"), "{session}");
    assert!(!offers_x(&session), "{session}");
    press(&mut app, 'X');
    assert_eq!(app.open_hand_ids(ulid_n(5)), ["h1"]);
    key(&mut app, KeyCode::Up);
    let hand = render(&app, 120, 30).join("\n");
    assert!(hand.contains("enter answer") && !hand.contains("x sleep"), "{hand}");
    // Neither `X` (a decided proposal's, T-1962) nor `x` acts on the hand.
    press(&mut app, 'X');
    assert_eq!(app.open_hand_ids(ulid_n(5)), ["h1"]);
    press(&mut app, 'x');
    assert_eq!(app.open_hand_ids(ulid_n(5)), ["h1"]);
    assert!(!sent
        .borrow()
        .iter()
        .any(|s| s.starts_with("SleepSession") || s.starts_with("KillSession")));
    key(&mut app, KeyCode::Down);
    press(&mut app, 'x');
    assert!(sent.borrow().contains(&format!(
        "{:?}",
        Command::SleepSessionChecked { id: uuid_n(51), discard: vec![] }
    )));
}

#[test]
fn agy_fixtures_pair_each_call_in_its_own_session() {
    let b = proofs(3);
    for (sid, ids) in [(51, vec!["h1", "h3"]), (52, vec!["h2"])] {
        let rec = b.sessions.iter().find(|s| s.id == uuid_n(sid)).unwrap();
        let doc = crate::transcript::Transcript::open_with(
            rec,
            None,
            crate::transcript::hands_for(&b, rec),
        )
        .unwrap();
        let raises = doc
            .messages()
            .iter()
            .filter_map(|m| Some((doc.person_hand(m)?.id.as_str(), m.hand?)))
            .collect::<Vec<_>>();
        assert_eq!(
            raises,
            ids.iter().map(|id| (*id, crate::transcript::Raise::Up)).collect::<Vec<_>>()
        );
    }
}

#[test]
fn no_outstanding_hands_keeps_the_original_sessions_to_notes_spacing() {
    for (w, h) in RAIL_SIZES {
        let mut app = app_graphite(proofs(0));
        open_ticket(&mut app);
        let lines = render(&app, w, h);
        assert!(!lines.join("\n").contains("NEEDS YOU"));
        assert_eq!(spot_of(&lines, "SESSIONS").1, 4, "no blank hand section above the rail");
        assert_eq!(
            spot_of(&lines, "NOTES").1 - spot_of(&lines, "SESSIONS").1,
            7,
            "{}",
            lines.join("\n")
        );
    }
}

#[test]
fn paging_into_the_second_askers_transcript_leaves_its_hand_open() {
    let mut app = app_graphite(proofs(3));
    open_ticket(&mut app);
    select_hand_from_top(&mut app, 1);
    let landed = render(&app, 120, 30);
    transcript_head(&landed, REASONS[1]);
    let samples = |frame: &[String]| {
        frame
            .iter()
            .enumerate()
            .filter_map(|(row, line)| {
                let start = line.find("Width sample ")?;
                Some((row, line[start..].split_whitespace().take(3).collect::<Vec<_>>().join(" ")))
            })
            .collect::<Vec<_>>()
    };
    page(&mut app, '}');
    let reading = samples(&render(&app, 120, 30));
    assert!(!reading.is_empty() && reading != samples(&landed));
    assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(52)));
    press(&mut app, 'X');
    assert_eq!(app.open_hand_ids(ulid_n(5)), ["h1", "h2", "h3"]);
    app.poll_page_transcript();
    assert_eq!(samples(&render(&app, 120, 30)), reading);
}

#[path = "hand_rail_review.rs"]
mod review;

#[path = "hand_rail_fallback.rs"]
mod fallback;

#[path = "hand_viewport.rs"]
mod viewport;
