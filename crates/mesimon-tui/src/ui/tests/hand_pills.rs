//! The three-step demo's hand heading and transcript-edge controls.
use super::*;
use ratatui::crossterm::event::MouseEventKind;

/// Padded clickable interval, end exclusive. The first and last cells are
/// owned by the pill, including on hover.
fn bounds(buf: &Buffer, label: &str) -> (u16, u16, u16) {
    let (x, y) = spot_of(&preview(buf), label);
    (x - 1, x + label.width() as u16 + 1, y)
}

fn painted(buf: &Buffer, label: &str, app: &App, hovered: bool) {
    let (left, end, y) = bounds(buf, label);
    let style = app.theme.pill(hovered);
    for x in left..end {
        let cell = &buf[(x, y)];
        assert_eq!(Some(cell.bg), style.bg, "{label} ground at {x},{y}");
        if x == left || x + 1 == end {
            assert_eq!(cell.symbol(), " ", "{label} padding");
        } else if cell.symbol() != " " {
            assert_eq!(cell.fg, app.theme.attn, "{label} ink at {x},{y}");
        }
    }
}

fn centered(left: u16, end: u16, pane_end: u16) {
    // The transcript begins one column inside the terminal at both sizes.
    assert!(
        (left + end).abs_diff(1 + pane_end) <= 1,
        "pill spans [{left},{end}), transcript spans [1,{pane_end})"
    );
}

#[test]
fn centered_edge_pills_share_the_jump_surface_and_hover_only_under_the_pointer() {
    for (w, h) in SIZES {
        let mut app = proof_reader("h1");
        let buf = middle(&mut app, w, h);
        let pane_end = if w == 80 { w - 1 } else { spot_of(&lines_of(&buf), "SESSIONS").0 - 3 };
        let up = "↑ 2 asks above";
        let down = "2 asks below ↓";
        let (x, end, y) = bounds(&buf, up);
        centered(x, end, pane_end);
        painted(&buf, up, &app, false);
        painted(&buf, down, &app, false);
        let (left, right, _) = bounds(&buf, down);
        centered(left, right, pane_end);
        mouse(&mut app, MouseEventKind::Moved, (x, y));
        let over = cells(&app, w, h);
        painted(&over, up, &app, true);
        painted(&over, down, &app, false);
        click(&mut app, (x, y));
        app.poll_page_transcript();
        transcript_head(&preview(&cells(&app, w, h)), REASONS[0]);
    }
}

fn assert_ask_controls(lowered: bool) {
    for (w, h) in SIZES {
        let mut app = proof_reader("h1");
        let mut frame = middle(&mut app, w, h);
        if lowered {
            key(&mut app, KeyCode::Char('X'));
            frame = cells(&app, w, h);
        }
        assert_eq!(marked_rail_reason(&lines_of(&frame)).as_deref(), Some(REASONS[0]));
        assert_eq!(app.open_hand_ids(ulid_n(5)).contains(&"h1"), !lowered);
        let seen = jump_control(&app, &frame);

        // Repaint with unread native replies as well. Use the document key
        // of the measured preview; ask rows need not maintain an unread mark.
        let doc = app.preview.view.get().key.unwrap();
        let first = app.page_transcripts[&uuid_n(51)].messages()[0].key;
        app.page_unseen.set(Some((doc, first)));
        let unseen = cells(&app, w, h);
        let unread = jump_control(&app, &unseen);
        let above = if lowered { "↑ 1 ask above" } else { "↑ 2 asks above" };
        hint(&unseen, above, &app);
        let down = "2 asks below ↓";
        let (x, end, y) = bounds(&unseen, down);
        let pane_end = if w == 80 { w - 1 } else { spot_of(&lines_of(&unseen), "SESSIONS").0 - 3 };
        let pad = (end - 1, y);
        mouse(&mut app, MouseEventKind::Moved, pad);
        let over = cells(&app, w, h);
        painted(&over, down, &app, true);
        click(&mut app, pad);
        app.poll_page_transcript();
        let landed = cells(&app, w, h);
        assert_eq!(app.selected_hand(ulid_n(5)), Some("h3"));
        transcript_head(&preview(&landed), REASONS[2]);
        assert_eq!([seen, unread], [(None, None), (None, None)], "jump label and End target");
        centered(x, end, pane_end);
    }
}

#[test]
fn an_open_ask_offers_a_centered_direction_without_a_jump_target() {
    assert_ask_controls(false);
}

#[test]
fn a_retained_lowered_ask_offers_a_centered_direction_without_a_jump_target() {
    assert_ask_controls(true);
}

#[test]
fn the_inline_lower_hint_tracks_the_actionable_heading_at_both_sizes() {
    for (w, h) in SIZES {
        let mut app = review::csv_ticket();
        app.seed_pref(|p| p.mouse = false);
        if w == 80 {
            key(&mut app, KeyCode::Tab);
        }
        select_open_hand(&mut app, "h2");
        let lines = preview(&cells(&app, w, h));
        let (hx, hy) = spot_of(&lines, "› ! agy raised a hand");
        let (x, y) = spot_of(&lines, "X lower");
        assert!(y == hy && x > hx || y == hy + 1, "hint at its heading: {lines:#?}");
        assert_eq!(lines.join("\n").matches("X lower").count(), 1);
        assert!(!lines.join("\n").contains("(click)"));
        key(&mut app, KeyCode::Char('X'));
        let closed = preview(&cells(&app, w, h)).join("\n");
        assert!(!closed.contains("X lower") && closed.contains("lowered by you"), "{closed}");
        assert_eq!(app.open_hand_ids(ulid_n(5)), ["h1", "h3"]);
        while app.rail_hand().is_some() {
            key(&mut app, KeyCode::Up);
        }
        let ordinary = render(&app, w, h).join("\n");
        assert!(!ordinary.contains("X lower"), "{ordinary}");
    }
}
