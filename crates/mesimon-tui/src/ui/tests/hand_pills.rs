//! The three-step demo's hand heading and transcript-edge controls.
use super::*;
use ratatui::crossterm::event::MouseEventKind;

/// Padded clickable interval, end exclusive. The first and last cells are
/// owned by the pill, including on hover.
fn bounds(buf: &Buffer, label: &str) -> (u16, u16, u16) {
    let (x, y) = spot_of(&preview(buf), label);
    (x - 1, x + label.width() as u16 + 1, y)
}

fn painted(buf: &Buffer, label: &str, app: &App, ask: bool, hovered: bool) {
    let (left, end, y) = bounds(buf, label);
    let style = app.theme.pill(hovered);
    for x in left..end {
        let cell = &buf[(x, y)];
        assert_eq!(Some(cell.bg), style.bg, "{label} ground at {x},{y}");
        if x == left || x + 1 == end {
            assert_eq!(cell.symbol(), " ", "{label} padding");
        } else if cell.symbol() != " " {
            let fg = if ask { app.theme.attn } else { style.fg.unwrap() };
            assert_eq!(cell.fg, fg, "{label} ink at {x},{y}");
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
        painted(&buf, up, &app, true, false);
        painted(&buf, down, &app, true, false);
        if !preview(&buf).join("\n").contains("Jump to bottom") {
            let (x, end, _) = bounds(&buf, down);
            centered(x, end, pane_end);
        }
        mouse(&mut app, MouseEventKind::Moved, (x, y));
        let over = cells(&app, w, h);
        painted(&over, up, &app, true, true);
        painted(&over, down, &app, true, false);
        click(&mut app, (x, y));
        app.poll_page_transcript();
        transcript_head(&preview(&cells(&app, w, h)), REASONS[0]);
    }
}

#[test]
fn bottom_ask_and_jump_center_as_a_pair_with_independent_click_targets() {
    for unseen in [false, true] {
        for choose_ask in [true, false] {
            let mut app = proof_reader("h1");
            let mut buf = middle(&mut app, 120, 30);
            if unseen {
                let (key, _) = app.page_unseen.get().unwrap();
                app.page_unseen
                    .set(Some((key, app.page_transcripts[&uuid_n(51)].messages()[0].key)));
                buf = cells(&app, 120, 30);
            }
            let lines = preview(&buf);
            let down = "2 asks below ↓";
            // Read the rendered jump label including the actual message count.
            let (x, y) = spot_of(&lines, "(click) ↓");
            let prefix = lines[y as usize].chars().take(x as usize).collect::<String>();
            let word = if unseen {
                let words: Vec<_> = prefix.trim_end().split_whitespace().collect();
                format!("{} new {} (click) ↓", words[words.len() - 3], words.last().unwrap())
            } else {
                "Jump to bottom (click) ↓".to_owned()
            };
            let jump = bounds(&buf, &word);
            let ask = bounds(&buf, down);
            let (a, b) = if ask.0 < jump.0 { (ask, jump) } else { (jump, ask) };
            assert_eq!(a.2, b.2);
            assert!((a.1..=a.1 + 1).contains(&b.0), "two adjacent padded targets: {a:?} {b:?}");
            centered(a.0, b.1, spot_of(&lines_of(&buf), "SESSIONS").0 - 3);
            let hit = if choose_ask { ask } else { jump };
            mouse(&mut app, MouseEventKind::Moved, (hit.1 - 1, hit.2));
            let over = cells(&app, 120, 30);
            painted(&over, &word, &app, false, !choose_ask);
            painted(&over, down, &app, true, choose_ask);
            click(&mut app, (hit.1 - 1, hit.2));
            settle_preview(&mut app);
            app.poll_page_transcript();
            let landed = preview(&cells(&app, 120, 30));
            if choose_ask {
                assert_eq!(app.selected_hand(ulid_n(5)), Some("h3"));
                transcript_head(&landed, REASONS[2]);
            } else {
                assert_eq!(app.selected_hand(ulid_n(5)), Some("h1"));
                assert!(landed.join("\n").contains("Keep the crop marks?"));
                assert!(!landed.iter().any(|l| l.contains("below ↓") || l.contains("(click)")));
            }
        }
    }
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
