//! The three-step demo's hand heading and transcript-edge controls.
use super::*;
use ratatui::crossterm::event::MouseEventKind;
use std::time::{Duration, Instant};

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

#[test]
fn a_local_sweep_crosses_the_selected_title_then_rests() {
    let mut app = review::csv_ticket();
    select_open_hand(&mut app, "h2");
    let first = cells(&app, 120, 55);
    let lines = preview(&first);
    let title = "agy raised a hand";
    let (marker, y) = spot_of(&lines, "› ! agy raised a hand");
    let x = marker + "› ! ".width() as u16;
    let width = title.width() as u16;
    let sample = |app: &App, ms| {
        app.spin_epoch.set(Some(Instant::now() - Duration::from_millis(ms)));
        cells(app, 120, 55)
    };
    let title_ink = |buf: &Buffer| (x..x + width).map(|i| buf[(i, y)].style()).collect::<Vec<_>>();
    let mut frames = Vec::new();
    for tick in 0..100 {
        let frame = sample(&app, tick * 100);
        // The rail, other raised headings, every question and native
        // context stay still. The unrelated mascot has its own clock.
        for (row, line) in lines.iter().enumerate() {
            for col in 0..line.width() as u16 {
                if row == y as usize && (marker..x + width).contains(&col) {
                    continue;
                }
                assert_eq!(
                    frame[(col, row as u16)],
                    first[(col, row as u16)],
                    "outside selected title at {col},{row}"
                );
            }
        }
        let rail = spot_of(&lines_of(&frame), "NEEDS YOU").1;
        for row in rail + 2..rail + 5 {
            for col in 91..118 {
                assert_eq!(frame[(col, row)], first[(col, row)], "rail at {col},{row}");
            }
        }
        let letters: String = (x..x + width).map(|i| frame[(i, y)].symbol()).collect();
        assert_eq!(letters, title);
        frames.push(title_ink(&frame));
    }
    let rest = frames.iter().max_by_key(|ink| frames.iter().filter(|s| s == ink).count()).unwrap();
    let mut starts = Vec::new();
    let mut idle = 0;
    let mut longest_idle = 0;
    let mut moving = 0;
    let mut longest_sweep = 0;
    let mut passes = 0;
    for ink in &frames {
        if let Some(start) = ink.iter().zip(rest).position(|(a, b)| a != b) {
            assert!(ink.iter().zip(rest).any(|(a, b)| a == b), "whole title flashed");
            // The sweep is gentler than the palette step from an open to a
            // lowered hand. It keeps the letters and the surrounding ground legible.
            let distance = |a: Color, b: Color| match (a, b) {
                (Color::Rgb(r, g, b), Color::Rgb(rr, gg, bb)) => {
                    r.abs_diff(rr).max(g.abs_diff(gg)).max(b.abs_diff(bb))
                }
                _ => panic!("Graphite uses RGB"),
            };
            let limit = distance(app.theme.attn, app.theme.attn_faded().fg.unwrap());
            for (cell, base) in ink.iter().zip(rest) {
                assert!(distance(cell.fg.unwrap(), base.fg.unwrap()) < limit);
                assert!(distance(cell.bg.unwrap(), base.bg.unwrap()) < limit);
            }
            starts.push(start);
            idle = 0;
            passes += usize::from(moving == 0);
            moving += 1;
            longest_sweep = longest_sweep.max(moving);
        } else {
            moving = 0;
            idle += 1;
            longest_idle = longest_idle.max(idle);
        }
    }
    assert!(starts.windows(2).any(|s| s[0] != s[1]), "no sweep along the selected title");
    assert!(passes >= 2, "the title sweeps again after resting");
    assert!(longest_idle > longest_sweep, "the sweep needs a longer idle rest");
    for leave in [true, false] {
        if leave {
            while app.rail_hand().is_some() {
                key(&mut app, KeyCode::Up);
            }
        }
        if !leave {
            select_open_hand(&mut app, "h2");
            cells(&app, 120, 55);
            key(&mut app, KeyCode::Char('X'));
            assert!(app.selected_hand(ulid_n(5)).is_none());
        }
        let still = sample(&app, 0);
        let area = preview(&still);
        for tick in 1..80 {
            let frame = sample(&app, tick * 100);
            for (row, line) in area.iter().enumerate() {
                for col in 0..line.width() as u16 {
                    assert_eq!(
                        frame[(col, row as u16)],
                        still[(col, row as u16)],
                        "inactive transcript at {col},{row}"
                    );
                }
            }
        }
    }
}
