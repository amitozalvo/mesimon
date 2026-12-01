//! The hand rail lists asks oldest first. Its transcript is still read forwards.
use super::*;
use ratatui::buffer::Buffer;

// Keep screen coordinates, but exclude duplicate words in the rail or footer.
pub(super) fn preview(buf: &Buffer) -> Vec<String> {
    let mut lines = lines_of(buf);
    let rail = if buf.area.width >= 120 { rail_heading_x(&lines) } else { 0 };
    let (_, head) = spot_of(&lines, "PREVIEW");
    for (y, line) in lines.iter_mut().enumerate() {
        if y < head as usize || y + 1 == buf.area.height as usize {
            line.clear();
        } else if buf.area.width >= 120 {
            *line = line
                .chars()
                .take(rail.saturating_sub(1) as usize)
                .collect::<String>()
                .trim_end()
                .to_owned();
        }
    }
    lines
}

#[test]
fn new_raise_appends_without_moving_the_reader() {
    for (w, h) in SIZES {
        // The fake daemon already has the new raise. First display the prior
        // snapshot, then let a normal refresh deliver the complete board.
        let mut board = proofs(3);
        if w == 80 {
            // Put h2 well inside the clipped rail, with hands on both sides.
            let hands = &mut board.ticket_mut(ulid_n(5)).unwrap().open_hands;
            for i in 1..32 {
                let mut hand = hands[0].clone();
                hand.id = format!("sample-{i}");
                hand.reason = format!("Approve print sample {i}?");
                hand.at_ms += i * 3_600;
                hands.push(hand);
            }
            hands.sort_by_key(|h| h.at_ms);
        }
        let mut app = app_graphite(board);
        app.board_mut().ticket_mut(ulid_n(5)).unwrap().open_hands.pop();
        open_ticket(&mut app);
        select_open_hand(&mut app, "h2");
        render(&app, w, h);
        let samples = |buf: &Buffer| {
            preview(buf)
                .into_iter()
                .enumerate()
                .filter(|(_, l)| l.contains(REASONS[1]) || l.contains("width proof"))
                .collect::<Vec<_>>()
        };
        let reading = cells(&app, w, h);
        let before = samples(&reading);
        assert!(!before.is_empty(), "{:?}", preview(&reading));
        let offset = app.preview.view.get().offset;
        app.refresh().unwrap();
        app.poll_page_transcript();
        let after = cells(&app, w, h);
        assert_eq!(app.selected_hand(ulid_n(5)), Some("h2"));
        assert_eq!(app.preview.view.get().offset, offset);
        assert_eq!(samples(&after), before);
        if w == 80 {
            let rail = |buf: &Buffer| {
                lines_of(buf)
                    .into_iter()
                    .enumerate()
                    .filter(|(_, l)| l.contains("print sample") || l.contains(REASONS[1]))
                    .collect::<Vec<_>>()
            };
            let window = rail(&reading);
            assert!(window.len() > 1 && window.len() < 31);
            assert_eq!(rail(&after), window, "the scrolled rail stays put");
            select_first_session(&mut app);
            key(&mut app, KeyCode::Up);
            assert_eq!(marked_rail_reason(&cells(&app, w, h)).as_deref(), Some(REASONS[2]));
        } else {
            expect_rail(&app, (w, h), &REASONS, Some(REASONS[1]));
        }
    }
}

// Check the actual Graphite glyph ink. Both a lower-contrast ink and the
// terminal's DIM attribute can express muting. The quietest readable text
// in this palette gives the floor; the active ink gives the ceiling.
fn muted(cell: &ratatui::buffer::Cell, normal: &ratatui::buffer::Cell, theme: &Theme) {
    let light = |c: Color| match c {
        Color::Rgb(r, g, b) => 2126 * r as i32 + 7152 * g as i32 + 722 * b as i32,
        _ => panic!("expected Graphite RGB ink, got {c:?}"),
    };
    assert!(light(cell.fg) >= light(theme.rest.dim3), "illegible {cell:?}");
    assert!(
        light(cell.fg) < light(normal.fg)
            || (cell.fg == normal.fg
                && cell.modifier.contains(Modifier::DIM)
                && !normal.modifier.contains(Modifier::DIM)),
        "unmuted {cell:?}, normal {normal:?}"
    );
}

#[test]
fn focused_marker_and_every_wrapped_word_stand_out_until_leaving_or_lowering() {
    let mut app = review::csv_ticket();
    let question = app.board.ticket(ulid_n(5)).unwrap().open_hands[0].reason.clone();
    // Enough height to see all three calls, the entire wrapped first question
    // and ordinary model text in the same native conversation.
    let normal = cells(&app, 120, 55);
    let plain = preview(&normal);
    select_open_hand(&mut app, "h1");
    let active = cells(&app, 120, 55);
    let lines = preview(&active);
    let (x, first) = spot_of(&lines, "Which columns");
    let (_, last) = spot_of(&lines, "adjustment row?");
    let (_, next) = spot_of(&lines, "Does the import");
    assert!(first < last && last < next && next < spot_of(&lines, "Does anyone").1);
    let marker = spot_of(&lines[..first as usize], "! agy raised a hand");
    assert_eq!(active[marker].fg, app.theme.attn);
    assert!(!active[marker].modifier.contains(Modifier::DIM));
    let mut wrapped = Vec::new();
    for y in first..=last {
        let row = lines[y as usize].trim();
        wrapped.push(row);
        for dx in 0..row.width() as u16 {
            let cell = &active[(x + dx, y)];
            if !cell.symbol().trim().is_empty() {
                assert_question_ink(cell, &app.theme);
                assert!(!cell.modifier.contains(Modifier::DIM));
            }
        }
    }
    assert_eq!(wrapped.join(" "), question);
    let other = spot_of(&lines, "Does the import");
    let normal_other = spot_of(&plain, "Does the import");
    let other_mark = (marker.0, other.1 - 1);
    let normal_mark =
        spot_of(&plain[normal_other.1 as usize - 1..normal_other.1 as usize], "! agy").0;
    assert_eq!(active[other_mark].symbol(), "!");
    // Leave the rail for the session. Its open asks and ordinary prose
    // recover their ordinary inks. Repeat the check after X in place.
    select_first_session(&mut app);
    let restored = cells(&app, 120, 55);
    let restored_lines = preview(&restored);
    select_open_hand(&mut app, "h1");
    render(&app, 120, 55);
    key(&mut app, KeyCode::Char('X'));
    let closed = cells(&app, 120, 55);
    let closed_lines = preview(&closed);
    for words in ["Does the import", "The invoice-line reader"] {
        for (buf, rows) in [(&restored, &restored_lines), (&closed, &closed_lines)] {
            assert_eq!(buf[spot_of(rows, words)].style(), normal[spot_of(&plain, words)].style());
        }
    }
    assert_eq!(spot_of(&closed_lines, "Which columns"), (x, first));
    assert_eq!(closed[(x, first)].fg, app.theme.attn_faded().fg.unwrap());
    assert!(closed_lines[first as usize - 1].contains("lowered by you"));
    muted(&active[other_mark], &normal[(normal_mark, normal_other.1 - 1)], &app.theme);
    for words in ["Does the import", "The invoice-line reader"] {
        muted(&active[spot_of(&lines, words)], &normal[spot_of(&plain, words)], &app.theme);
    }
}

// Two native asks around 30 accent samples. Add a board-recorded ask at
// either end, a closed one at the foot, and keep the second session's h2.
fn proof_reader(id: &str) -> App {
    let mut b = proofs(3);
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    let ask = |id: &str, reason: &str, at_ms| mesimon_core::person_hand::OpenHand {
        details: Default::default(),
        id: id.into(),
        reason: reason.into(),
        by: format!("agent:{}", uuid_n(51)),
        at_ms,
    };
    let start = t.open_hands[0].at_ms;
    t.open_hands.insert(0, ask("pre", "Use the printer proof?", start - 60_000));
    t.open_hands.push(ask("post", "Archive the signed proof?", start + 240_000));
    t.closed_hands.push(mesimon_core::person_hand::ClosedHand {
        hand: ask("done", "Keep the crop marks?", start + 300_000),
        closed_by: "local".into(),
        closed_ms: start + 301_000,
    });
    let mut app = app_graphite(b);
    open_ticket(&mut app);
    select_open_hand(&mut app, id);
    app
}

fn hint(buf: &Buffer, words: &str, app: &App) -> (u16, u16) {
    let lines = preview(buf);
    let (x, y) = spot_of(&lines, words);
    for dx in 0..words.width() as u16 {
        if !buf[(x + dx, y)].symbol().trim().is_empty() {
            assert_eq!(buf[(x + dx, y)].fg, app.theme.attn, "{words}");
        }
    }
    (x, y)
}

fn middle(app: &mut App, w: u16, h: u16) -> Buffer {
    // Read into the accent samples until neither bordering raise is visible.
    for _ in 0..30 {
        let buf = cells(app, w, h);
        let lines = preview(&buf).join("\n");
        if lines.contains("Accent sample")
            && !lines.contains("raised a hand")
            && !lines.contains(REASONS[0])
            && !lines.contains(REASONS[2])
        {
            return buf;
        }
        page(app, '}');
    }
    panic!("never reached the gap between the two asks");
}

// Inspect the last frame's actual click map, including cells where the
// old jump pill could still intercept a click after its label disappears.
fn jump_control(app: &App, buf: &Buffer) -> (Option<String>, Option<(u16, u16)>) {
    use crate::mouse::{Hit, Target};
    let label = preview(buf)
        .into_iter()
        .find(|l| l.contains("Jump to bottom") || l.contains("new message"));
    let hits = app.hits.borrow();
    let end = buf.area.positions().find(|p| {
        matches!(hits.at(p.x, p.y),
            Hit::Spot(s) if s.target == Target::Key(mesimon_core::keymap::Key::End)
        )
    });
    (label, end.map(|p| (p.x, p.y)))
}

fn click_direction(w: u16, h: u16, above: bool) {
    let mut app = proof_reader("h1");
    let buf = middle(&mut app, w, h);
    let lines = preview(&buf);
    let (ax, ay) = hint(&buf, "↑ 2 asks above", &app);
    let (bx, by) = hint(&buf, "2 asks below ↓", &app);
    let samples: Vec<_> = lines
        .iter()
        .enumerate()
        .filter(|(_, s)| s.contains("Accent sample"))
        .map(|(y, _)| y as u16)
        .collect();
    // The expected screens show both controls alongside the text they page.
    // Check the vertical edge here. The pill tests measure horizontal centering
    // and exercise the padding and hover surface.
    let expected = if w == 80 {
        include_str!("../../../testdata/golden/person_hands/viewport_80x24.txt")
    } else {
        include_str!("../../../testdata/golden/person_hands/viewport_120x30.txt")
    };
    let frame: Vec<_> = expected.lines().map(String::from).collect();
    // The cursor is on the session: no hand row wears the highlight (the
    // expected frame's text cannot carry it; the chevron that did is gone).
    assert_eq!(marked_rail_reason(&buf), None);
    assert!(matches!(app.rail_row(), Some(RailRow::Session(s)) if s.id == uuid_n(51)));
    let foot = spot_of(&frame, "2 asks below ↓").1;
    assert!(by.abs_diff(foot) <= 1, "bottom edge: {lines:#?}");
    let (_, heading) = spot_of(&lines, "PREVIEW");
    assert!((heading..=heading + 2).contains(&ay), "top edge: {lines:#?}");
    assert!(ay <= samples[0] && by >= *samples.last().unwrap() && ay < by, "{lines:#?}");
    assert!(by < h - 1, "inside preview: {lines:#?}");
    let (at, id, words) = if above {
        ((ax, ay), "h1", REASONS[0])
    } else {
        ((bx + "2 asks below ".width() as u16, by), "h3", REASONS[2])
    };
    click(&mut app, at);
    app.poll_page_transcript();
    let new = cells(&app, w, h);
    assert_eq!(marked_rail_reason(&new).as_deref(), Some(words));
    assert_eq!(app.selected_hand(ulid_n(5)), Some(id));
    transcript_head(&preview(&new), words);
}

#[test]
fn opposite_edge_hints_click_the_nearest_ask_in_each_direction_wide() {
    for above in [false, true] {
        click_direction(120, 30, above);
    }
}

#[test]
fn opposite_edge_hints_click_the_nearest_ask_in_each_direction_narrow() {
    for above in [false, true] {
        click_direction(80, 24, above);
    }
}

#[test]
fn a_closed_ask_and_a_foreign_ask_do_not_count_and_keyboard_end_still_works() {
    let mut app = proof_reader("h3");
    let landed = cells(&app, 120, 30);
    transcript_head(&preview(&landed), REASONS[2]);
    key(&mut app, KeyCode::Char('X'));
    let closed = cells(&app, 120, 30);
    assert_eq!(marked_rail_reason(&closed).as_deref(), Some(REASONS[2]));
    let buf = closed;
    let lines = preview(&buf);
    assert!(lines.iter().any(|l| l.contains("lowered by you")));
    hint(&buf, "↑ 2 asks above", &app);
    hint(&buf, "1 ask below ↓", &app);
    key(&mut app, KeyCode::End);
    settle_preview(&mut app);
    let foot = cells(&app, 120, 30);
    let visible = preview(&foot).join("\n");
    assert!(
        visible.contains("Archive the signed proof?") && visible.contains("Keep the crop marks?"),
        "{visible}"
    );
    assert!(
        !visible.contains("ask below")
            && !visible.contains("asks below")
            && !visible.contains("Jump to bottom")
    );
    assert_eq!(marked_rail_reason(&foot).as_deref(), Some(REASONS[2]));
    assert_eq!(jump_control(&app, &foot), (None, None));
    let up = hint(&foot, "↑ 2 asks above", &app);
    click(&mut app, up);
    app.poll_page_transcript();
    let back = cells(&app, 120, 30);
    transcript_head(&preview(&back), REASONS[0]); // skip the closed release ask
    assert_eq!(app.selected_hand(ulid_n(5)), Some("h1"));
}

// T-1643: a long-lived ticket's closed asks from days before its held
// conversation (an earlier page, or an earlier conversation after a
// `/clear`) are not piled above it. The open ask older than the file still
// heads the page, and the conversation follows it.
#[test]
fn closed_asks_older_than_the_conversation_do_not_pile_above_it() {
    let mut b = proofs(3);
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    let start = t.open_hands[0].at_ms;
    let by = format!("agent:{}", uuid_n(51));
    t.open_hands.insert(
        0,
        mesimon_core::person_hand::OpenHand {
            details: Default::default(),
            id: "pre".into(),
            reason: "Use the printer proof?".into(),
            by: by.clone(),
            at_ms: start - 60_000,
        },
    );
    let day = 86_400_000;
    for i in 0..14u64 {
        let at_ms = start - 2 * day + i * 3_600_000;
        t.closed_hands.push(mesimon_core::person_hand::ClosedHand {
            hand: mesimon_core::person_hand::OpenHand {
                details: Default::default(),
                id: format!("old-{i}"),
                reason: format!("Old proof ask {i}?"),
                by: by.clone(),
                at_ms,
            },
            closed_by: "local".into(),
            closed_ms: at_ms + 60_000,
        });
    }
    let mut app = app_graphite(b);
    open_ticket(&mut app);
    select_open_hand(&mut app, "pre");
    let held = app.page_transcripts.get(&uuid_n(51)).expect("held");
    let words: Vec<&str> = held.messages().iter().map(|m| held.text(m)).collect();
    assert!(!words.iter().any(|w| w.starts_with("Old proof ask")), "{words:?}");
    assert_eq!(words[0], "Use the printer proof?", "{words:?}");
    for (w, h) in SIZES {
        let visible = preview(&cells(&app, w, h)).join("\n");
        assert!(!visible.contains("Old proof ask"), "{visible}");
        // The ask, then the conversation's first message right under it.
        let ask = visible.find("Use the printer proof?").expect(&visible);
        assert!(visible[ask..].contains(" you "), "{visible}");
    }
}

// T-1650: a conversation the page holds is drawn while no reply has been
// read for it (a handover's first frames, or a trailing thought): the zone
// does not fall back to the session's hands alone.
#[test]
fn a_held_conversation_is_drawn_before_its_reply_is_read() {
    let mut app = app_graphite(proofs(3));
    open_ticket(&mut app);
    select_open_hand(&mut app, "h1");
    assert!(app.page_transcripts.get(&uuid_n(51)).is_some_and(|t| !t.is_empty()));
    // The reply reader has nothing: the page's held conversation alone.
    let board = std::sync::Arc::make_mut(&mut app.board);
    board.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().transcript_path = None;
    let rec = app.board.sessions.iter().find(|s| s.id == uuid_n(51)).unwrap();
    assert!(app.peek_cache.peek_of(rec).is_none());
    for (w, h) in SIZES {
        let visible = preview(&cells(&app, w, h)).join("\n");
        // The conversation's own prompt, which no hand row carries.
        let said = visible.find("Read the accent proof.").expect(&visible);
        assert!(visible[said..].contains(REASONS[0]), "{w}×{h}:\n{visible}");
    }
}

#[test]
fn resizing_recounts_only_asks_outside_the_new_viewport() {
    let mut app = app_graphite(proofs(3));
    open_ticket(&mut app);
    select_open_hand(&mut app, "h1");
    let narrow = middle(&mut app, 80, 24);
    let up = hint(&narrow, "↑ 1 ask above", &app);
    hint(&narrow, "1 ask below ↓", &app);
    click(&mut app, up);
    app.poll_page_transcript();
    let landed = cells(&app, 80, 24);
    let lines = preview(&landed);
    transcript_head(&lines, REASONS[0]);
    assert!(!lines.iter().any(|l| l.contains("ask above") || l.contains("asks above")));
    hint(&landed, "1 ask below ↓", &app);
    assert_eq!(app.selected_hand(ulid_n(5)), Some("h1"));
    // Expanding the same preview brings both markers into view in natural order.
    let all = cells(&app, 120, 150);
    let visible = preview(&all).join("\n");
    assert!(visible.find(REASONS[0]).unwrap() < visible.find(REASONS[2]).unwrap());
    assert!(!visible.contains("ask above") && !visible.contains("asks above"));
    assert!(!visible.contains("ask below") && !visible.contains("asks below"));
    assert!(!visible.contains(REASONS[1]));
}

#[path = "hand_follow.rs"]
mod follow;

#[path = "hand_pills.rs"]
mod pills;

#[path = "hand_shimmer.rs"]
mod shimmer;

#[path = "hand_scroll.rs"]
mod scroll;
