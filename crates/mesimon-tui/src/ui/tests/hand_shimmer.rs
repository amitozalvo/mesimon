//! Only the selected open transcript heading carries the moving highlight.
use super::*;
use std::cell::Cell;
use std::time::{Duration, Instant};

thread_local! { static MS: Cell<u64> = const { Cell::new(0) }; }

pub(super) fn clock(app: &mut App, ms: u64) {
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

// Other asks from the same provider have identical headings.
fn heading_cells(buf: &Buffer, actor: &str) -> Vec<(u16, u16)> {
    let label = format!("{actor} raised a hand");
    let (x, y) = spot_of(&preview(buf), &format!("› ! {label}"));
    let start = x + "› ! ".width() as u16;
    (start..start + label.width() as u16).map(|x| (x, y)).collect()
}

#[test]
fn a_bright_foreground_crest_crosses_the_selected_agy_heading_at_reading_speed() {
    let app = marked_width();
    check_heading_sweep(app, "agy");
}

#[test]
fn the_fallback_actor_and_raise_words_share_the_heading_sweep() {
    let mut b = board(1, false);
    b.ticket_mut(ulid_n(5)).unwrap().open_hands[0].by.clear();
    b.sessions.retain(|s| s.ticket != ulid_n(5));
    let mut app = app_graphite(b);
    open_ticket(&mut app);
    select_open_hand(&mut app, "h1");
    check_heading_sweep(app, "an agent");
}

fn check_heading_sweep(mut app: App, actor: &str) {
    use crate::live::{contrast, fixed_rgb};
    app.theme = Theme::new(Flavor::Green, Profile::TrueColor);
    let first = cells(&app, 120, 30);
    let points = heading_cells(&first, actor);
    let ground = fixed_rgb(app.theme.bg.unwrap()).unwrap();
    let base = contrast(fixed_rgb(app.theme.attn).unwrap(), ground);
    // Half the perceptual lift from needs-you green to this palette's bright
    // text. The former 1.15x heading glint falls below this threshold.
    let bright = (base + contrast(fixed_rgb(app.theme.sel.base).unwrap(), ground)) / 2.0;
    let mut early = None;
    let mut crossings = Vec::new();
    let mut middle_seen = false;
    let mut widest = 0;
    let letters = points.iter().filter(|&&at| first[at].symbol() != " ").count();
    let mut reached = vec![false; points.len()];
    let mut rest_seen = false;
    for ms in (0..=8000).step_by(100) {
        clock(&mut app, ms);
        let frame = cells(&app, 120, 30);
        let mut lit = Vec::new();
        let mut base_letters = 0;
        let mut adjacent = 0;
        for (i, &at) in points.iter().enumerate() {
            let cell = &frame[at];
            let mut expected = first[at].clone();
            expected.fg = cell.fg;
            assert_eq!(*cell, expected, "only foreground may vary at {at:?}");
            assert_question_ink(cell, &app.theme);
            if cell.symbol() == " " {
                continue;
            }
            let ink = contrast(fixed_rgb(cell.fg).expect("truecolor letter"), ground);
            assert!(ink >= 4.5, "low contrast at {at:?}, {ms} ms");
            base_letters += usize::from(cell.fg == app.theme.attn);
            if ink >= bright {
                lit.push(i);
                reached[i] = true;
                adjacent += 1;
                widest = widest.max(adjacent);
            } else {
                adjacent = 0;
            }
        }
        rest_seen |= base_letters == letters;
        assert!(base_letters > 0, "the whole heading flashed at {ms} ms");
        if lit.is_empty() {
            continue;
        }
        let center = lit[lit.len() / 2];
        if center <= points.len() / 8 {
            early.get_or_insert(ms);
            middle_seen = false;
        } else if (points.len() / 3..2 * points.len() / 3).contains(&center) {
            middle_seen = true;
        } else if center >= 7 * points.len() / 8 && middle_seen {
            if let Some(began) = early.take() {
                crossings.push((began, ms));
            }
        }
    }
    assert!(rest_seen, "the heading never rested in the base ink");
    assert!(
        points.iter().enumerate().all(|(i, &at)| first[at].symbol() == " " || reached[i])
            && widest >= 4,
        "the crest must reach both the actor and the whole phrase"
    );
    assert!(crossings.len() >= 2, "incomplete crossings: {crossings:?}");
    for pair in crossings.windows(2) {
        let (start, near_end) = pair[0];
        let period = pair[1].0 - start;
        assert!((1800..=3500).contains(&period), "crossing and brief turnaround: {pair:?}");
        assert!(near_end - start >= 1000, "fast crossing followed by a long rest: {pair:?}");
    }
}

#[test]
fn only_the_selected_heading_letters_may_change() {
    let mut app = review::csv_ticket();
    select_open_hand(&mut app, "h2");
    clock(&mut app, 1700);
    let rest = cells(&app, 120, 55);
    let footer = lines_of(&rest).pop().unwrap();
    assert!(
        footer.contains("X dismiss hand")
            && !footer.contains("enter open")
            && !footer.contains("c copy")
    );
    assert!(!app.ctx().link_picked);
    let points = heading_cells(&rest, "agy");
    let rows = preview(&rest);
    let mark = spot_of(&rows, "› ! agy raised a hand");
    assert_eq!(rest[(mark.0 + 2, mark.1)].fg, app.theme.attn);
    assert!(rows[mark.1 as usize].contains("X dismiss"));
    let other = word_cells(&rest, "Which columns")[0];
    assert!(rest[other].modifier.contains(Modifier::DIM));
    for ms in (0..=3200).step_by(100) {
        clock(&mut app, ms);
        let frame = cells(&app, 120, 55);
        for (y, line) in rows.iter().enumerate() {
            for x in 0..line.width() as u16 {
                let at = (x, y as u16);
                if !points.contains(&at) {
                    assert_eq!(frame[at], rest[at], "outside heading at {at:?}, {ms} ms");
                }
            }
        }
        let (rail_x, rail_y) = spot_of(&lines_of(&rest), "NEEDS YOU");
        for y in rail_y..rail_y + 5 {
            for x in rail_x.saturating_sub(2)..rest.area.width {
                assert_eq!(frame[(x, y)], rest[(x, y)], "rail at {x},{y}");
            }
        }
    }
}

#[test]
fn the_entire_wrapped_question_keeps_steady_selected_ink_at_80x24() {
    check_wrapped_question(80, 24);
}

#[test]
fn the_entire_wrapped_question_keeps_steady_selected_ink_at_120x30() {
    check_wrapped_question(120, 30);
}

fn check_wrapped_question(w: u16, h: u16) {
    // A realistic two-line question fits even the 80×24 preview. Check every
    // word, including the end of the wrap, through a complete sweep and rest.
    let reason = "For a corrected invoice, should the CSV put the original amount and credit in adjacent columns or use a separate adjustment row?";
    let mut b = board(1, false);
    b.ticket_mut(ulid_n(5)).unwrap().open_hands[0].reason = reason.into();
    let mut app = app_graphite(b);
    app.theme = Theme::new(Flavor::Green, Profile::TrueColor);
    open_ticket(&mut app);
    select_open_hand(&mut app, "h1");
    clock(&mut app, 0);
    let initial = cells(&app, w, h);
    let rows = preview(&initial);
    let first = spot_of(&rows, "For a corrected invoice").1;
    let last = spot_of(&rows, "adjustment row?").1;
    assert!(first < last);
    let wrapped = &rows[first as usize..=last as usize];
    assert_eq!(wrapped.iter().map(|l| l.trim()).collect::<Vec<_>>().join(" "), reason);
    for ms in (0..=3500).step_by(100) {
        clock(&mut app, ms);
        let frame = cells(&app, w, h);
        for (dy, line) in wrapped.iter().enumerate() {
            for (x, c) in line.chars().enumerate().filter(|(_, c)| !c.is_whitespace()) {
                let at = (x as u16, first + dy as u16);
                assert_eq!(frame[at], initial[at], "{c} at {at:?} in {w}×{h}, {ms} ms");
                assert_question_ink(&frame[at], &app.theme);
                assert_eq!(frame[at].fg, app.theme.attn, "{c} in the selected reason");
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
        // Lowered elsewhere, its row kept (`X` takes it away, T-1962).
        if close {
            app.lower_elsewhere(ulid_n(5), "h2");
        } else {
            select_first_session(&mut app);
        }
        let first = cells(&app, 120, 55);
        let inactive = word_cells(&first, words);
        assert!(!preview(&first).join("\n").contains("X dismiss"));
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
fn motion_off_keeps_steady_needs_you_ink_on_the_transcript_ground() {
    static_question(Profile::TrueColor);
}

#[test]
fn limited_color_keeps_a_readable_question_without_link_inversion() {
    for profile in [Profile::Ansi256, Profile::Ansi16, Profile::Ansi8, Profile::Mono] {
        static_question(profile);
    }
}

fn static_question(profile: Profile) {
    let mut app = marked_width();
    app.theme = Theme::new(Flavor::Green, profile);
    app.seed_pref(|p| p.crown_lightning = profile != Profile::TrueColor);
    let mut previous = None;
    for ms in [0, 350, 900, 1700, 2700] {
        clock(&mut app, ms);
        let frame = cells(&app, 120, 30);
        let mut points = heading_cells(&frame, "agy");
        points.extend(word_cells(&frame, REASONS[1]));
        let mut styles = Vec::new();
        for at in points {
            let cell = &frame[at];
            assert_question_ink(cell, &app.theme);
            let base = app.theme.attn_text();
            if let Some(fg) = base.fg {
                assert_eq!(cell.fg, fg, "{profile:?}");
            }
            assert!(cell.modifier.contains(base.add_modifier), "{profile:?}");
            styles.push(cell.style());
        }
        if let Some(old) = previous {
            assert_eq!(styles, old, "{profile:?}");
        }
        previous = Some(styles);
    }
}

#[test]
fn idle_redraws_keep_the_heading_letters_moving_without_a_long_flat_wait() {
    let mut app = marked_width();
    app.theme = Theme::new(Flavor::Green, Profile::TrueColor);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let mut previous = Vec::new();
    let mut last_change = 0;
    let mut ms = 0;
    while ms <= 6500 {
        clock(&mut app, ms);
        let (_, next) = crate::frame_clock::collect(|| {
            if app.fast_frames() {
                crate::frame_clock::after_ms(16);
            }
            terminal.draw(|f| crate::ui::draw(f, &app)).unwrap();
        });
        let frame = terminal.backend().buffer();
        let letters: Vec<_> = heading_cells(frame, "agy")
            .into_iter()
            .filter(|&at| frame[at].symbol() != " ")
            .map(|at| frame[at].fg)
            .collect();
        assert!(ms - last_change < 1000, "heading letters stayed still for a second at {ms} ms");
        if letters != previous {
            previous = letters;
            last_change = ms;
        }
        let delay = next.expect("no idle redraw scheduled for the open heading");
        ms += u64::try_from(delay.as_millis()).unwrap().max(1);
        assert!(ms - last_change < 1000, "next idle redraw misses the sweep");
    }
}
