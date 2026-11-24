//! Compare the question a reader sees with the existing Ctrl+N surface.
use super::*;
use std::cell::Cell;
use std::time::{Duration, Instant};

thread_local! { static MS: Cell<u64> = const { Cell::new(0) }; }

fn clock(app: &mut App, ms: u64) {
    MS.with(|v| v.set(ms));
    app.now = || 1_800_000_000_000 + MS.with(Cell::get);
    // Keep the spinner's independent tick in phase too. No sleeps or input.
    app.spin_epoch.set(Some(Instant::now() - Duration::from_millis(ms)));
}

fn marked_width() -> App {
    let mut app = app_graphite(proofs(3));
    open_ticket(&mut app);
    select_open_hand(&mut app, "h2");
    app
}

fn word_cells(buf: &Buffer, words: &str) -> Vec<(u16, u16)> {
    let (x, y) = spot_of(&preview(buf), words);
    (x..x + words.width() as u16).map(|x| (x, y)).collect()
}

fn matches_pick(buf: &Buffer, points: &[(u16, u16)], app: &App, ms: u64) {
    for (i, &at) in points.iter().enumerate() {
        let cell = &buf[at];
        let pick = app.theme.link_pick(ms, points.len(), i);
        if let Some(bg) = pick.bg {
            assert_eq!(cell.bg, bg, "question ground at {at:?}, {ms} ms");
        }
        if let Some(fg) = pick.fg {
            assert_eq!(cell.fg, fg, "question letters at {at:?}, {ms} ms");
        }
        assert!(cell.modifier.contains(pick.add_modifier), "selection at {at:?}, {ms} ms");
        assert!(!cell
            .modifier
            .intersects(Modifier::DIM | Modifier::SLOW_BLINK | Modifier::RAPID_BLINK));
    }
}

#[test]
fn the_wrapped_question_has_one_ctrl_n_surface_across_its_lines() {
    let mut app = review::csv_ticket();
    select_open_hand(&mut app, "h1");
    let first = cells(&app, 120, 55);
    let rows = preview(&first);
    let (_, start) = spot_of(&rows, "Which columns");
    let (_, end) = spot_of(&rows, "adjustment row?");
    assert!(end > start);
    // Same order as the painted cells of a wrapped Ctrl+N link. The gutter
    // and the space dropped at a word wrap aren't cells in that selection.
    let mut points = Vec::new();
    for y in start..=end {
        let line = &rows[y as usize];
        let words = line.trim();
        let x = line[..line.find(words).unwrap()].width() as u16;
        points.extend((x..x + words.width() as u16).map(|x| (x, y)));
    }
    for ms in [0, 350, 700, 1050, 1399, 1400, 1700, 1999, 2000, 2350, 2700, 3050] {
        clock(&mut app, ms);
        let frame = cells(&app, 120, 55);
        matches_pick(&frame, &points, &app, ms);
    }
}

#[test]
fn only_the_open_question_moves() {
    let mut app = review::csv_ticket();
    select_open_hand(&mut app, "h2");
    let words = "Does the import expect integer cents or decimal amounts with two places?";
    clock(&mut app, 1700);
    let rest = cells(&app, 120, 55);
    let points = word_cells(&rest, words);
    let rows = preview(&rest);
    let mark = spot_of(&rows, "› ! agy raised a hand");
    assert_eq!(rest[(mark.0 + 2, mark.1)].fg, app.theme.attn);
    assert!(rows[mark.1 as usize].contains("X lower"));
    let other = word_cells(&rest, "Which columns")[0];
    assert!(rest[other].modifier.contains(Modifier::DIM));
    for ms in [350, 700, 1050, 1700] {
        clock(&mut app, ms);
        let frame = cells(&app, 120, 55);
        for (y, line) in rows.iter().enumerate() {
            for x in 0..line.width() as u16 {
                let at = (x, y as u16);
                if !points.contains(&at) {
                    assert_eq!(frame[at], rest[at], "outside question at {at:?}, {ms} ms");
                }
            }
        }
        let rail_y = spot_of(&lines_of(&rest), "NEEDS YOU").1;
        for y in rail_y + 2..rail_y + 5 {
            for x in 91..118 {
                assert_eq!(frame[(x, y)], rest[(x, y)], "rail at {x},{y}");
            }
        }
    }
}

#[test]
fn leaving_and_lowering_restore_still_transcript_cells() {
    let mut app = review::csv_ticket();
    let words = "Does the import expect integer cents or decimal amounts with two places?";
    let ordinary = cells(&app, 120, 55);
    let plain = word_cells(&ordinary, words);
    for close in [false, true] {
        select_open_hand(&mut app, "h2");
        let selected = cells(&app, 120, 55);
        let points = word_cells(&selected, words);
        if close {
            key(&mut app, KeyCode::Char('X'));
        } else {
            while app.rail_hand().is_some() {
                key(&mut app, KeyCode::Up);
            }
        }
        let first = cells(&app, 120, 55);
        let inactive = word_cells(&first, words);
        assert!(!preview(&first).join("\n").contains("X lower"));
        if close {
            assert_eq!(inactive, points, "lowering moved the words");
        }
        for (&at, &normal) in inactive.iter().zip(&plain) {
            if close {
                assert_eq!(Some(first[at].fg), app.theme.attn_faded().fg);
                assert_eq!(first[at].bg, ordinary[normal].bg);
            } else {
                assert_eq!(first[at].style(), ordinary[normal].style());
            }
        }
        let rows = preview(&first);
        for ms in [350, 700, 1050, 1700, 2350] {
            clock(&mut app, ms);
            let frame = cells(&app, 120, 55);
            for (y, line) in rows.iter().enumerate() {
                for x in 0..line.width() as u16 {
                    let at = (x, y as u16);
                    assert_eq!(frame[at], first[at], "inactive transcript at {at:?}, {ms} ms");
                }
            }
        }
    }
}

#[test]
fn turning_motion_off_keeps_the_resting_selected_surface() {
    static_surface(Profile::TrueColor, false);
}

#[test]
fn terminals_with_limited_color_use_the_static_link_selection() {
    for profile in [Profile::Ansi256, Profile::Ansi16, Profile::Ansi8, Profile::Mono] {
        static_surface(profile, true);
    }
}

fn static_surface(profile: Profile, motion: bool) {
    let mut app = marked_width();
    app.theme = Theme::new(Flavor::Graphite, profile);
    app.seed_pref(|p| p.crown_lightning = motion);
    let mut last = None;
    for ms in [350, 1050, 1700] {
        clock(&mut app, ms);
        let frame = cells(&app, 120, 30);
        let points = word_cells(&frame, REASONS[1]);
        matches_pick(&frame, &points, &app, 1700);
        let styles: Vec<_> = points.iter().map(|&at| frame[at].style()).collect();
        if let Some(old) = last {
            assert_eq!(styles, old, "{profile:?}");
        }
        last = Some(styles);
    }
}

#[test]
fn the_rest_deadline_redraws_a_moving_question_without_another_key() {
    let mut app = marked_width();
    let mut ms = 1700;
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    // One terminal across the whole sequence. After the first paint, advance
    // only to deadlines requested by the draw, just as the idle loop does.
    let mut resting = None;
    while ms <= 2700 {
        clock(&mut app, ms);
        let (_, next) = crate::frame_clock::collect(|| {
            if app.fast_frames() {
                crate::frame_clock::after_ms(16);
            }
            terminal.draw(|f| crate::ui::draw(f, &app)).unwrap();
        });
        let frame = terminal.backend().buffer();
        let grounds: Vec<_> =
            word_cells(frame, REASONS[1]).iter().map(|&at| frame[at].bg).collect();
        let first = resting.get_or_insert_with(|| grounds.clone());
        if ms >= 2000 && grounds != *first {
            return;
        }
        assert_eq!(grounds, *first, "the 600 ms rest ended early");
        let delay = next.expect("nothing scheduled to wake the selected question from rest");
        ms += u64::try_from(delay.as_millis()).unwrap().max(1);
    }
    panic!("no background band was redrawn by the middle of the next sweep");
}

#[test]
fn selected_question_frames() {
    use std::fmt::Write;
    let mut app = marked_width();
    let mut frames = String::new();
    let resting = app.theme.link_pick(1700, REASONS[1].len(), 0).bg.unwrap();
    for ms in [350, 700, 1050, 1400, 1999, 2350] {
        clock(&mut app, ms);
        let frame = cells(&app, 120, 30);
        let rows = preview(&frame);
        let (_, y) = spot_of(&rows, "› ! agy raised a hand");
        let points = word_cells(&frame, REASONS[1]);
        let mask = |bg| {
            if bg == resting {
                '='
            } else if Some(bg) == app.theme.bg {
                '.'
            } else {
                '^'
            }
        };
        let drawn: String = points.iter().map(|&at| mask(frame[at].bg)).collect();
        writeln!(
            frames,
            "{ms} ms\n{}\n{}\n   {drawn}\n",
            rows[y as usize], rows[points[0].1 as usize]
        )
        .unwrap();
    }
    let (_, expected) = include_str!("../../../testdata/golden/person_hands/question_shimmer.txt")
        .split_once("\n\n")
        .unwrap();
    assert_eq!(frames.trim_end(), expected.trim_end(), "selected ticket question");
}
