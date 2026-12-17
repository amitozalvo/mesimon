use super::*;
use crate::cost::Dialog;
use mesimon_core::{
    command::Response,
    cost::{CostHour, TicketCost},
    snooze::Weekday,
    usage::utc_of,
};
use ratatui::{buffer::Buffer, layout::Rect};

const CASES: [&str; 10] =
    ["day", "week", "hour", "gap", "peak", "single", "seven", "unpriced", "mixed", "empty"];
const SIZES: [(u16, u16); 2] = [(120, 40), (80, 24)];

pub(super) fn fixture_for(case: usize, flavor: Flavor, profile: Profile) -> App {
    let mut app = App::for_test(fixture(false), Theme::new(flavor, profile));
    let id = [3, 3, 3, 3, 3, 1, 2, 4, 5, 6][case];
    let ticket = ulid_n(id);
    app.screen = Screen::Ticket { ticket, rail_idx: 0 };
    let mut d = Dialog::loading(ticket, 1);
    let mut hours = vec![];
    let mut add =
        |hour, usd, tokens, unpriced| hours.push(CostHour { hour, usd, tokens, unpriced });
    const START: u64 = 499078; // 07 Dec 22:00 in the frozen clock
    match case {
        0..=4 => {
            let data: Vec<(u64, f64)> =
                serde_json::from_str(include_str!("../../../testdata/cost/crown.json")).unwrap();
            for (h, usd) in data {
                add(START + h, usd, if h == 0 { 15_107_155 } else { 15_071_000 }, 0);
            }
        }
        5 => add(START + 11, 1.20, 84000, 0),
        6 => {
            for (i, v) in [1.5, 3., 0., 4.5, 6., 1.5, 1.5].into_iter().enumerate() {
                if v > 0. {
                    add(START + i as u64 * 24, v, if i == 0 { 700000 } else { 500000 }, 0);
                }
            }
        }
        7 => {
            for (i, k) in [60, 150, 90].into_iter().enumerate() {
                add(START + 179 + i as u64, 0., k * 1000, k * 1000);
            }
        }
        8 => {
            for (i, k) in [25, 45, 60, 100, 40, 20, 30, 50, 80, 50, 70, 50].into_iter().enumerate()
            {
                add(
                    START + 202 + i as u64,
                    if i < 10 { 0.21 } else { 0. },
                    k * 1000,
                    if i < 10 { 0 } else { k * 1000 },
                );
            }
        }
        _ => {}
    }
    let total = TicketCost {
        ticket,
        usd: hours.iter().map(|h| h.usd).sum(),
        tokens: hours.iter().map(|h| h.tokens).sum(),
        unpriced: hours.iter().map(|h| h.unpriced).sum(),
        ..Default::default()
    };
    d.receive(
        Response::CostHistory { ticket, total: Some(total), hours },
        None,
        |s| Some(utc_of(s)),
        Weekday::Sunday,
        (START + 231) * 3600,
    );
    if let Some(c) = &mut d.chart {
        if case <= 4 {
            assert_eq!(c.period, 1);
        }
        if case == 1 {
            c.period = 2;
        }
        if (2..=4).contains(&case) {
            c.period = 0;
            assert_eq!(c.current().selected, 60);
            c.series[0].selected = [60, 59, 1][case - 2];
        }
        if case == 8 {
            c.series[0].selected = 10;
        }
    }
    app.mode = Mode::Cost(Box::new(d));
    app
}

fn rect(app: &App) -> Rect {
    *app.frames.borrow().last().unwrap()
}

#[test]
fn cost_goldens() {
    for (case, name) in CASES.iter().enumerate() {
        for (w, h) in SIZES {
            for (profile, kind) in [(Profile::TrueColor, "blocks"), (Profile::Mono, "ladder")] {
                let app = fixture_for(case, Flavor::Graphite, profile);
                let grid = cells(&app, w, h);
                let r = rect(&app);
                assert_eq!(r.width, if w == 120 { 96 } else { 74 });
                assert!(r.y >= 3 && r.bottom() <= h - 3);
                let lines: Vec<_> = (r.y..r.bottom())
                    .map(|y| (r.x..r.right()).map(|x| grid[(x, y)].symbol()).collect())
                    .collect();
                golden(&format!("cost/{name}_{kind}_{w}x{h}"), &lines);
            }
        }
    }
}

// ticket_cost.py b0cf33dc… --all, Ring only. Drop the rejected mixed-USD
// alternative. The prototype emits just one SGR form per run, plus reset.
fn parse(line: &str) -> Vec<(char, Color, Color, bool)> {
    let mut out = vec![];
    for run in line.split("\x1b[").skip(1) {
        let (sgr, text) = run.split_once('m').unwrap();
        if sgr == "0" {
            continue;
        }
        let c: Vec<u8> = sgr.split(';').map(|n| n.parse().unwrap()).collect();
        for ch in text.chars() {
            out.push((ch, Color::Rgb(c[3], c[4], c[5]), Color::Rgb(c[8], c[9], c[10]), c[0] == 1));
        }
    }
    out
}

#[test]
fn cost_matches_ring() {
    // Allowed departures, both widths:
    // * Compare the entire interior. The ticket behind it and standard
    //   dialog perimeter (chrome, title and key styling) are live.
    // * Hour latest/gap/peak 25 -> 24, mixed 100k -> 150k. axis.ansi
    //   is the same renderer with those top/step pairs (24/8, 150/50)
    //   and the strip divisor 24. Only use it in the axis/plot rows.
    // * Peak Hour 120×40 and 80×24: the study overwrote the subtitle.
    //   Restore its space or leading zero at r.y + 2 and move only ⠶
    //   to the reserved marker row at r.y + 3 in the same column.
    // * Mixed Hour 120×40 and 80×24: remove "unpriced" from the period
    //   total. Only the header identifies the unpriced portion.
    // * Foreground and bold of blanks carry no ink. All visible RGB
    //   channels, including the background of a blank wash, match exactly.
    let mut changed = include_str!("../../../testdata/cost/axis.ansi").trim_end().split("\n\n");
    let preview = include_str!("../../../testdata/cost/ring.ansi").trim_end().split("\n\n");
    let mut count = 0;
    for (i, frame) in preview.enumerate() {
        let case = i / 2;
        let (w, h) = SIZES[i % 2];
        let app = fixture_for(case, Flavor::Graphite, Profile::TrueColor);
        let grid = cells(&app, w, h);
        let r = rect(&app);
        let mut rows = frame.lines();
        assert!(rows.next().unwrap().contains("   Ring   "));
        assert_eq!(rows.clone().count(), h as usize);
        let adjusted =
            matches!(case, 2..=4 | 8).then(|| changed.next().unwrap().lines().collect::<Vec<_>>());
        let mut peak_marker = None;
        for (y, line) in rows.enumerate() {
            let y = y as u16;
            if y <= r.y || y >= r.bottom() - 1 {
                continue;
            }
            let mut row = parse(line);
            assert_eq!(row.len(), w as usize);
            if let Some(alt) = &adjusted {
                if (r.y + 3..=r.bottom() - 4).contains(&y) {
                    row = parse(alt[y as usize]);
                }
            }
            if case == 4 {
                let x = if w == 120 { 33 } else { 13 };
                if y == r.y + 2 {
                    assert_eq!(row[x].0, '⠶');
                    peak_marker = Some(row[x]);
                    row[x] = row[x + 1];
                    row[x].0 = if w == 120 { ' ' } else { '0' };
                } else if y == r.y + 3 {
                    assert_eq!(row[x].0, ' ');
                    row[x] = peak_marker.take().unwrap();
                }
            }
            if case == 8 && y == r.bottom() - 2 {
                let x = if w == 120 { 84 } else { 53 };
                let word = &mut row[x..x + 8];
                assert!(word.iter().map(|c| c.0).eq("unpriced".chars()));
                for cell in word {
                    cell.0 = ' ';
                }
            }
            for x in r.x + 1..r.right() - 1 {
                let got = &grid[(x, y)];
                let (ch, fg, bg, bold) = row[x as usize];
                assert!(
                    got.symbol().chars().eq([ch])
                        && got.bg == bg
                        && (ch == ' '
                            || (got.fg == fg && got.modifier.contains(Modifier::BOLD) == bold)),
                    "{} {w} {x},{y}: expected {:?}, got {got:?}",
                    CASES[case],
                    row[x as usize]
                );
            }
        }
        count += 1;
    }
    assert_eq!(count, 20);
    assert!(changed.next().is_none());
}

// Independently bound the exception to the marker, bars, dates and strip.
// Neither header, the spacer nor the readout may grant itself a plot mark.
fn plot_bounds(r: Rect) -> Rect {
    Rect::new(r.x + 9, r.y + 3, r.width - 13, r.height - 6)
}

fn colors_allowed(app: &App, closed: &Buffer, open: &Buffer) -> bool {
    let r = rect(app);
    let theme = &app.theme;
    let marks = app.cost_plot.borrow();
    let bounds = plot_bounds(r);
    if marks.keys().any(|&xy| !bounds.contains(xy.into())) {
        return false;
    }
    let ink = &theme.rest;
    let neutral = [
        Color::Reset,
        ink.base,
        ink.dim1,
        ink.dim2,
        ink.dim3,
        theme.ticket_keycap().fg.unwrap_or_default(),
        theme.ticket_keycap().bg.unwrap_or_default(),
        theme.sel.base,
        theme.sel.dim1,
        theme.sel.dim2,
        theme.sel.dim3,
        theme.selected_bg.unwrap_or_default(),
        theme.bg.unwrap_or_default(),
    ];
    for y in 0..open.area.height {
        for x in 0..open.area.width {
            let cell = &open[(x, y)];
            let old = &closed[(x, y)];
            let colors = [cell.fg, cell.bg, cell.underline_color];
            if r.contains((x, y).into()) {
                if theme.profile == Profile::Mono {
                    if colors != [Color::Reset; 3]
                        || cell.modifier.intersects(Modifier::REVERSED | Modifier::UNDERLINED)
                    {
                        return false;
                    }
                } else if colors.contains(&theme.attn) {
                    return false;
                }
            }
            if marks.get(&(x, y)).is_some_and(|ch| cell.symbol().chars().eq([*ch])) {
                // Reset/Reset denotes distinct terminal defaults on mono.
                if cell.symbol() != " " && cell.fg == cell.bg && cell.fg != Color::Reset {
                    return false;
                }
            } else if colors
                .iter()
                .zip([old.fg, old.bg, old.underline_color])
                .any(|(new, prior)| *new != prior && !neutral.contains(new))
            {
                return false;
            }
        }
    }
    true
}

#[test]
fn cost_ink_and_structure_are_cell_local() {
    for flavor in Flavor::ALL {
        for profile in
            [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8, Profile::Mono]
        {
            for (case, gaps) in [(0, false), (2, false), (4, false), (8, true)] {
                let mut app = fixture_for(case, flavor, profile);
                app.theme.block_gaps = gaps;
                let mode = std::mem::replace(&mut app.mode, Mode::Normal);
                let closed = cells(&app, 80, 24);
                app.mode = mode;
                let open = cells(&app, 80, 24);
                assert!(
                    colors_allowed(&app, &closed, &open),
                    "{flavor:?} {profile:?}, case {case}"
                );
                let marks = app.cost_plot.borrow();
                assert!(marks.len() > 30);
                for (&(x, y), &ch) in marks.iter() {
                    let cell = &open[(x, y)];
                    assert!(cell.symbol().chars().eq([ch]));
                    assert!(!cell.modifier.intersects(
                        Modifier::DIM
                            | Modifier::ITALIC
                            | Modifier::REVERSED
                            | Modifier::SLOW_BLINK
                            | Modifier::CROSSED_OUT
                    ));
                    if matches!(profile, Profile::Mono | Profile::Ansi8) {
                        assert!(ch.is_ascii());
                    }
                    if profile != Profile::TrueColor && ch == '█' {
                        assert_ne!(cell.fg, Color::Reset);
                    }
                }
                if gaps && !matches!(profile, Profile::Mono | Profile::Ansi8) {
                    assert!(marks.iter().any(|(&xy, &ch)| ch == ' '
                        && open[xy].bg != app.theme.bg.unwrap_or_default()
                        && open[xy].bg != Color::Reset));
                }
            }
        }
    }
    let mut app = fixture_for(0, Flavor::Graphite, Profile::TrueColor);
    let mode = std::mem::replace(&mut app.mode, Mode::Normal);
    let closed = cells(&app, 80, 24);
    app.mode = mode;
    let open = cells(&app, 80, 24);
    let r = rect(&app);
    let marks = app.cost_plot.borrow().clone();
    let mut frame =
        (open, app.frames.borrow().clone(), app.mascot.borrow().clone(), *app.qr.borrow(), marks);
    let (&inside, _) = frame.4.iter().find(|&(_, ch)| *ch == '▄').unwrap();
    assert!(structure_allowed(&frame, inside.0, inside.1, '▄'));
    assert!(!structure_allowed(&frame, inside.0, inside.1, '█'));
    let gap = (r.x + 9, r.bottom() - 6);
    let outside = (r.x + 8, r.bottom() - 6);
    for xy in [gap, outside] {
        assert!(!frame.4.contains_key(&xy));
        let original = frame.0[xy].clone();
        for ch in ['▄', '█', '▃'] {
            frame.0[xy].set_char(ch);
            assert!(!structure_allowed(&frame, xy.0, xy.1, ch));
        }
        for i in 0..3 {
            frame.0[xy] = original.clone();
            let cell = &mut frame.0[xy];
            let color = app.theme.pip(7);
            match i {
                0 => cell.fg = color,
                1 => cell.bg = color,
                _ => cell.underline_color = color,
            }
            assert!(!colors_allowed(&app, &closed, &frame.0));
        }
        frame.0[xy] = original;
    }
    // Even an exact match in the renderer's record cannot bless a leak.
    for y in [r.y + 1, r.y + 2, r.bottom() - 2] {
        let xy = (r.x + 10, y);
        let original = frame.0[xy].clone();
        frame.0[xy].set_char('⠶').set_fg(app.theme.pip(7));
        app.cost_plot.borrow_mut().insert(xy, '⠶');
        assert!(!colors_allowed(&app, &closed, &frame.0));
        app.cost_plot.borrow_mut().remove(&xy);
        frame.0[xy] = original;
    }
    frame.0[inside].fg = app.theme.attn;
    assert!(!colors_allowed(&app, &closed, &frame.0));
}

#[test]
fn cost_ceiling_keeps_every_recorded_cell_in_the_plot() {
    for (period, stride) in [1, 24, 168].into_iter().enumerate() {
        // All three periods can have a dense series. Select the second bar
        // at exactly the ceiling, like the rounded peak of the crown's Hour.
        let mut app = fixture_for(4, Flavor::Graphite, Profile::TrueColor);
        let Mode::Cost(d) = &mut app.mode else { panic!() };
        let hours = (0..13)
            .map(|i| CostHour {
                hour: 499078 + i * stride,
                usd: if i == 1 { 24. } else { 1. },
                tokens: 1,
                unpriced: 0,
            })
            .collect();
        let ticket = d.ticket;
        let total = Some(TicketCost { ticket, tokens: 13, usd: 36., ..Default::default() });
        d.receive(
            Response::CostHistory { ticket, total, hours },
            None,
            |s| Some(utc_of(s)),
            Weekday::Sunday,
            0,
        );
        let c = d.chart.as_mut().unwrap();
        c.period = period;
        c.series[period].selected = 1;
        assert_eq!(c.current().rows[1].value, 3. * c.current().step);
        for (w, h) in [(120, 40), (80, 24), (60, 20)] {
            let grid = cells(&app, w, h);
            let plot = plot_bounds(rect(&app));
            let marks = app.cost_plot.borrow();
            for (&xy, &glyph) in marks.iter() {
                assert!(
                    plot.contains(xy.into()),
                    "{period} {w}x{h} {glyph} at {xy:?} outside {plot:?}"
                );
            }
            assert!(marks.iter().any(|(&(x, y), &ch)| ch == '⠶'
                && y == plot.y
                && grid[(x, y + 1)].symbol() == "▄"));
        }
    }
}

#[test]
fn cost_mixed_readout_counts_all_tokens_and_only_the_header_names_unpriced_work() {
    let mut app = fixture_for(8, Flavor::Graphite, Profile::TrueColor);
    let check = |app: &App, unpriced: &str, amount: &str| {
        let lines = render(app, 80, 24);
        let r = rect(app);
        assert!(lines[r.y as usize + 1].contains(unpriced));
        let readout = &lines[r.bottom() as usize - 2];
        assert!(readout.contains(amount) && !readout.contains("unpriced"), "{readout}");
    };
    for amount in ["70k tokens", "620k tokens", "620k tokens"] {
        check(&app, "120k tokens unpriced", amount);
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE).unwrap();
    }

    let Mode::Cost(d) = &mut app.mode else { panic!() };
    let ticket = d.ticket;
    let total = Some(TicketCost {
        ticket,
        tokens: 174456,
        unpriced: 123456,
        usd: 0.05,
        ..Default::default()
    });
    let hours = vec![CostHour { hour: 499280, tokens: 174456, unpriced: 123456, usd: 0.05 }];
    d.receive(
        Response::CostHistory { ticket, total, hours },
        None,
        |s| Some(utc_of(s)),
        Weekday::Sunday,
        0,
    );
    check(&app, "123k tokens unpriced", "174k tokens");
}

#[test]
fn cost_narrow_fallback_and_window() {
    for (w, h) in [(60, 20), (51, 19), (50, 19), (60, 18), (34, 14)] {
        let app = fixture_for(3, Flavor::Graphite, Profile::TrueColor);
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        let Mode::Cost(d) = &app.mode else { panic!() };
        terminal.draw(|f| super::super::cost::draw(f, &app, d)).unwrap();
        let lines = lines_of(terminal.backend().buffer()).join("\n");
        assert_eq!(!app.cost_plot.borrow().is_empty(), w >= 51 && h >= 19);
        if w >= 50 {
            assert!(lines.contains("no recorded usage"));
        } else {
            assert!(lines.contains("resize to see cost"));
        }
    }
    let mut app = fixture_for(2, Flavor::Graphite, Profile::TrueColor);
    let ticket = ulid_n(3);
    let hours = (500000..510000)
        .map(|hour| CostHour { hour, usd: 1., tokens: 1_200_000_000, unpriced: 1_200_000_000 })
        .collect();
    let total = Some(TicketCost {
        ticket,
        tokens: 12_000_000_000_000,
        unpriced: 12_000_000_000_000,
        ..Default::default()
    });
    let mut d = Dialog::loading(ticket, 2);
    d.receive(
        Response::CostHistory { ticket, total, hours },
        None,
        |s| Some(utc_of(s)),
        Weekday::Sunday,
        0,
    );
    d.chart.as_mut().unwrap().period = 0;
    app.mode = Mode::Cost(Box::new(d));
    for key in ["10000/10000", "9999/10000"] {
        let lines = render(&app, 60, 20).join("\n");
        assert!(lines.contains(key) && lines.contains("1200.0M tokens"), "{lines}");
        assert!(app.cost_plot.borrow().len() < 60 * 10);
        press(&mut app, 'k');
    }
}

#[test]
fn cost_releases_a_link_and_respects_fields_and_layout_pause() {
    let (mut app, path) = app_live("cost-link", false);
    render(&app, 120, 30);
    next_link(&mut app);
    assert!(app.pick_live());
    press(&mut app, '$');
    assert!(matches!(app.mode, Mode::Cost(_)));
    assert!(!app.pick_live());
    press(&mut app, '$');
    assert_eq!(app.mode, Mode::Normal);
    assert!(!app.pick_live());
    press(&mut app, 'ש');
    press(&mut app, '$');
    assert_eq!(app.mode, Mode::Normal);
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    app.rich_keys = true;
    app.handle_key(KeyCode::Enter, KeyModifiers::SHIFT).unwrap();
    press(&mut app, '$');
    assert!(matches!(app.mode, Mode::Input { .. }), "{:?} {:?}", app.mode, app.screen);
    assert!(matches!(&app.mode, Mode::Input { buffer,.. } if buffer.as_str()=="$"));
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}
