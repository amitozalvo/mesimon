use super::*;
use crate::cost::Dialog;
use mesimon_core::{
    command::Response,
    cost::{CostHour, TicketCost},
    snooze::Weekday,
    usage::utc_of,
};
use ratatui::{buffer::Buffer, layout::Rect};

const CASES: [&str; 12] = [
    "busy",
    "single",
    "today",
    "after_k",
    "day",
    "after_enter",
    "week",
    "week_enter",
    "mixed",
    "month",
    "unpriced",
    "empty",
];
const SIZES: [(u16, u16); 3] = [(120, 40), (80, 24), (60, 20)];
const NOW: u64 = 499314 * 3600 + 1800; // Thu 17 Dec 2026, 18:30 UTC

fn key(app: &mut App, k: KeyCode) {
    app.handle_key(k, KeyModifiers::NONE).unwrap();
}
fn series(app: &App) -> &crate::cost::Window {
    let Mode::Cost(d) = &app.mode else { panic!() };
    &d.chart.as_ref().unwrap().window
}

pub(super) fn fixture_for(case: usize, flavor: Flavor, profile: Profile) -> App {
    let mut app = App::for_test(fixture(false), Theme::new(flavor, profile));
    app.clock = |s| Some(utc_of(s));
    app.now = || NOW * 1000;
    let id = [3, 2, 2, 2, 3, 3, 3, 3, 5, 3, 4, 6][case];
    let ticket = ulid_n(id);
    app.screen = Screen::Ticket { ticket, rail_idx: 0 };
    let mut d = Dialog::loading(ticket, 1);
    let mut hours = vec![];
    let mut add =
        |hour, usd, tokens, unpriced| hours.push(CostHour { hour, usd, tokens, unpriced });
    const START: u64 = 499078;
    match id {
        3 => {
            let data: Vec<(u64, f64)> =
                serde_json::from_str(include_str!("../../../testdata/cost/crown.json")).unwrap();
            for (h, usd) in data {
                add(START + h, usd, if h == 0 { 15_107_155 } else { 15_071_000 }, 0);
            }
        }
        2 => {
            for (day, n) in [(0, 1), (1, 2), (3, 3), (4, 4), (5, 1), (6, 1)] {
                add(START + day * 24, 1.5 * n as f64, 500000 * n, 0);
            }
        }
        4 => {
            for (i, k) in [60, 150, 90].into_iter().enumerate() {
                add(START + 179 + i as u64, 0., k * 1000, k * 1000);
            }
        }
        5 => {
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
        app.clock,
        Weekday::Sunday,
        NOW,
    );
    app.mode = Mode::Cost(Box::new(d));
    match case {
        0 | 1 | 3 | 8 | 10 => {
            let steps = match case {
                0 => 7,
                1 => 3,
                _ => 1,
            };
            for _ in 0..steps {
                press(&mut app, 'k');
            }
        }
        4..=7 | 9 => {
            key(&mut app, KeyCode::Tab);
            for _ in 0..8 {
                press(&mut app, 'h');
            }
            if matches!(case, 6 | 7 | 9) {
                key(&mut app, KeyCode::Tab);
            }
            if matches!(case, 5 | 7) {
                key(&mut app, KeyCode::Enter);
            }
            if case == 9 {
                key(&mut app, KeyCode::Tab);
            }
        }
        _ => {}
    }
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
                assert_eq!(r.width, if w == 120 { 96 } else { w - 6 });
                assert!(r.y >= 3 && r.bottom() <= h - 3);
                let lines: Vec<_> = (r.y..r.bottom())
                    .map(|y| (r.x..r.right()).map(|x| grid[(x, y)].symbol()).collect())
                    .collect();
                golden(&format!("cost/{name}_{kind}_{w}x{h}"), &lines);
            }
        }
    }
}

// Each span of day1.py has its own explicit RGB foreground and background.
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
fn cost_matches_day1() {
    // Frozen day1.py --all; the one departure is the header's word, `ticket`
    // become `all time` (T-1894). No other visible departure.
    // Compare the entire dialog including its frame and hints. The live
    // ticket outside it varies. A space has background but no visible ink.
    let mut frames = include_str!("../../../testdata/cost/day1.ansi").trim_end().split("\n\n");
    for (case, name) in CASES[..10].iter().enumerate() {
        for (w, h) in SIZES {
            let mut rows = frames.next().unwrap().lines();
            let banner = rows.next().unwrap();
            assert!(
                banner.ends_with(&format!("{}-{w}x{h}.ansi", name.replace('_', "-"))),
                "{banner}"
            );
            assert_eq!(rows.clone().count(), h as usize);
            let app = fixture_for(case, Flavor::Graphite, Profile::TrueColor);
            let grid = cells(&app, w, h);
            let r = rect(&app);
            assert_eq!(
                r,
                Rect::new(
                    if w == 120 { 12 } else { 3 },
                    if w == 120 { 6 } else { 3 },
                    if w == 120 { 96 } else { w - 6 },
                    if w == 120 { 28 } else { h - 6 }
                )
            );
            for y in r.y..r.bottom() {
                let row = parse(rows.clone().nth(y as usize).unwrap());
                assert_eq!(row.len(), w as usize);
                for x in r.x..r.right() {
                    let got = &grid[(x, y)];
                    let (ch, fg, bg, bold) = row[x as usize];
                    assert!(
                        got.symbol().chars().eq([ch])
                            && got.bg == bg
                            && (ch == ' '
                                || (got.fg == fg && got.modifier.contains(Modifier::BOLD) == bold)),
                        "{banner} {x},{y}: expected {:?}, got {got:?}",
                        row[x as usize]
                    );
                }
            }
        }
    }
    assert!(frames.next().is_none());
}
// Independently bound the exception to the marker, bars and both label rows.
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

// Compare the plot with the page as it stands behind every dialog. A
// chart colour outside the plot must still fail the cell-by-cell check.
fn page_behind_cost(app: &mut App) -> Buffer {
    let mode = std::mem::replace(&mut app.mode, Mode::Normal);
    let mut page = cells(app, 80, 24);
    super::super::dialog::backdrop(&mut page, app);
    app.mode = mode;
    page
}

#[test]
fn cost_ink_and_structure_are_cell_local() {
    for flavor in Flavor::ALL {
        for profile in
            [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8, Profile::Mono]
        {
            for (case, gaps) in
                [(0, false), (1, false), (2, false), (4, false), (6, false), (8, true), (9, false)]
            {
                let mut app = fixture_for(case, flavor, profile);
                app.theme.block_gaps = gaps;
                let closed = page_behind_cost(&mut app);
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
    let closed = page_behind_cost(&mut app);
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
    for tabs in 0..4 {
        let mut app = fixture_for(1, Flavor::Graphite, Profile::TrueColor);
        let Mode::Cost(d) = &mut app.mode else { panic!() };
        let ticket = d.ticket;
        let hours = vec![CostHour { hour: 499314, usd: 24., tokens: 1, unpriced: 0 }];
        let total = Some(TicketCost { ticket, tokens: 1, usd: 24., ..Default::default() });
        d.receive(
            Response::CostHistory { ticket, total, hours },
            None,
            app.clock,
            Weekday::Sunday,
            NOW,
        );
        for _ in 0..tabs {
            key(&mut app, KeyCode::Tab);
        }
        assert_eq!(series(&app).picked().value, series(&app).step * 3.);
        for (w, h) in SIZES {
            let grid = cells(&app, w, h);
            let plot = plot_bounds(rect(&app));
            let marks = app.cost_plot.borrow();
            for (&xy, &ch) in marks.iter() {
                assert!(plot.contains(xy.into()), "{tabs} {w}x{h} {ch} at {xy:?} outside {plot:?}");
            }
            assert!(marks.iter().any(|(&(_, y), &ch)| y == plot.y + 1 && ch == '▄'));
            let top: String = (plot.x..plot.right()).map(|x| grid[(x, plot.y)].symbol()).collect();
            assert!(top.contains("$24.00"), "{top}");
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
    for amount in ["100k tokens", "620k tokens", "620k tokens", "620k tokens"] {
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
        499280 * 3600,
    );
    check(&app, "123k tokens unpriced", "174k tokens");
}

#[test]
fn cost_narrow_fallback_and_window() {
    for (w, h) in [(60, 20), (51, 19), (50, 19), (60, 18), (34, 14)] {
        let app = fixture_for(2, Flavor::Graphite, Profile::TrueColor);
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
        509999 * 3600,
    );
    app.mode = Mode::Cost(Box::new(d));
    for day in [509999 / 24, 509999 / 24 - 1] {
        let lines = render(&app, 60, 20).join("\n");
        assert_eq!(series(&app).rows.len(), 24);
        assert_eq!(series(&app).picked().date.mday, utc_of(day * 86400).mday);
        assert!(lines.contains("1200.0M tokens"), "{lines}");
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

fn reading(zone: crate::cost::Zone, now_hour: u64, data: &[(u64, f64)]) -> App {
    reading_at(zone, now_hour * 3600, data)
}

fn reading_at(zone: crate::cost::Zone, now: u64, data: &[(u64, f64)]) -> App {
    let mut app = fixture_for(2, Flavor::Graphite, Profile::TrueColor);
    app.clock = zone;
    let Mode::Cost(d) = &mut app.mode else { panic!() };
    let ticket = d.ticket;
    let total = Some(TicketCost {
        ticket,
        tokens: data.len() as u64 * 100,
        usd: data.iter().map(|a| a.1).sum(),
        ..Default::default()
    });
    let hours =
        data.iter().map(|&(hour, usd)| CostHour { hour, usd, tokens: 100, unpriced: 0 }).collect();
    d.receive(Response::CostHistory { ticket, total, hours }, None, zone, Weekday::Sunday, now);
    app
}

fn edge_case(name: &str) -> App {
    const FALL: u64 = 498023; // 25 Oct 2026 01:00 occurs twice
    const SPRING: u64 = 492935; // 27 Mar 2026 02:00 skipped
    let utc: crate::cost::Zone = |t| Some(utc_of(t));
    let fall: crate::cost::Zone = |t| Some(utc_of(t + if t / 3600 < FALL { 10800 } else { 7200 }));
    let spring: crate::cost::Zone =
        |t| Some(utc_of(t + if t / 3600 <= SPRING { 7200 } else { 10800 }));
    match name {
        "twice" => reading(fall, FALL, &[(FALL - 1, 3.), (FALL, 4.)]),
        "twice-empty" => reading(fall, FALL, &[(FALL - 24, 4.)]),
        "skipped" => {
            let mut app = reading(spring, SPRING, &[(SPRING, 3.)]);
            press(&mut app, 'l');
            app
        }
        "future" => {
            let mut app = fixture_for(2, Flavor::Graphite, Profile::TrueColor);
            press(&mut app, 'l');
            app
        }
        "empty-quarter" | "year-week" | "year-days" => {
            let mut app = if name == "empty-quarter" {
                reading(utc, 499314, &[(496157, 4.)])
            } else {
                reading(utc, 499656, &[(499655, 1.), (499656, 3.)])
            };
            key(&mut app, KeyCode::Tab);
            key(&mut app, KeyCode::Tab);
            if name == "year-days" {
                key(&mut app, KeyCode::Enter);
            }
            app
        }
        "subcent" => reading(utc, 499314, &[(499310, 0.0005)]),
        _ => panic!("{name}"),
    }
}

#[test]
fn cost_clock_dates_and_small_amounts() {
    for (case, a, b) in [
        ("twice", "25 Oct 01:00 ∙ twice *", "$7.00"),
        ("twice-empty", "25 Oct 01:00 ∙ twice *", "no recorded usage"),
        ("skipped", "27 Mar 02:00", "skipped by clock"),
        ("future", "17 Dec 19:00", "not yet"),
        ("empty-quarter", "Week ∙ Oct-Dec 2026", "k  last usage ∙ Jul-Sep 2026"),
        ("year-week", "Week ∙ Oct-Dec 2026", "27 Dec 2026-02 Jan 2027 *"),
        ("year-days", "Day ∙ 27 Dec 2026-02 Jan 2027", "01 Jan *"),
        ("subcent", "│<$0.01  ⠁", "$0  "),
    ] {
        let app = edge_case(case);
        for (w, h) in SIZES {
            let lines = render(&app, w, h);
            let r = rect(&app);
            let screen = lines[r.y as usize..r.bottom() as usize].join("\n");
            assert!(screen.contains(a) && screen.contains(b), "{case} {screen}");
        }
    }
    let app = reading(|t| Some(utc_of(t + 19800)), 499314, &[(499290, 1.)]);
    assert_eq!(series(&app).label(), "17 Dec 23:30 *");
    let app = fixture_for(10, Flavor::Graphite, Profile::TrueColor);
    let lines = render(&app, 80, 24);
    let header = &lines[rect(&app).y as usize + 1];
    assert!(header.contains("unpriced   300k tokens") && !header.contains("estimate"));
}

#[test]
fn cost_fractional_offset_opens_on_the_live_bucket_across_midnight() {
    // At 00:15 on the 18th, the 17th's 23:30 bucket is still running.
    let mut app = reading_at(|s| Some(utc_of(s + 19_800)), 499_314 * 3600 + 2700, &[(499_314, 1.)]);
    let window = series(&app);
    assert_eq!(window.title().1, "Thu 17 Dec ∙ * so far");
    assert_eq!(window.label(), "17 Dec 23:30 *");
    assert_eq!(window.picked().value, 1.);
    assert!(window.picked().current);

    // Open the following day through Day, including its first empty slot.
    key(&mut app, KeyCode::Tab);
    press(&mut app, 'l');
    key(&mut app, KeyCode::Enter);
    assert_eq!(series(&app).label(), "18 Dec 00:30");
    assert!(series(&app).picked().future);
    assert!(render(&app, 80, 24).join("\n").contains("not yet"));
}

#[test]
fn cost_fractional_offset_marks_the_running_hour_in_nepal() {
    // UTC+05:45 at 10:05 local, twenty minutes into the 09:45 bucket.
    let mut app = reading_at(|s| Some(utc_of(s + 20_700)), 499_300 * 3600 + 1200, &[(499_300, 1.)]);
    assert_eq!(series(&app).label(), "17 Dec 09:45 *");
    press(&mut app, 'l');
    assert_eq!(series(&app).label(), "17 Dec 10:45");
    assert!(series(&app).picked().future);
    assert!(render(&app, 80, 24).join("\n").contains("not yet"));
}

#[test]
fn cost_opening_hour_survives_midnight_and_both_adjacent_markers_fit() {
    let mut app = fixture_for(2, Flavor::Graphite, Profile::TrueColor);
    app.now = || (NOW + 86400) * 1000;
    press(&mut app, 'h');
    for _ in 0..4 {
        key(&mut app, KeyCode::Tab);
    }
    let lines = render(&app, 60, 20);
    assert_eq!(series(&app).label(), "17 Dec 17:00");
    let b = plot_bounds(rect(&app));
    assert!(lines[b.bottom() as usize - 1].contains("⠉*"));
    press(&mut app, 'l');
    assert_eq!(series(&app).label(), "17 Dec 18:00 *");
    press(&mut app, 'l');
    assert!(series(&app).picked().future);
    assert!(render(&app, 60, 20).join("\n").contains("not yet"));
}

#[test]
fn cost_help_tracks_the_view_and_the_return_path() {
    for (case, action, window, drill, esc) in [
        (1, "hour", "day", "", "close"),
        (4, "day", "month", "hours", "close"),
        (6, "week", "quarter", "days", "close"),
        (7, "day", "week", "hours", "back"),
        (9, "month", "year", "days", "close"),
    ] {
        let mut app = fixture_for(case, Flavor::Graphite, Profile::TrueColor);
        press(&mut app, '?');
        assert!(app.help);
        let lines = render(&app, 120, 40);
        let words = lines.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
        for pair in
            [("hl", action), ("jk", window), ("tab", "period"), ("esc", esc), ("q $", "close")]
        {
            assert!(words.contains(&format!("{} {}", pair.0, pair.1)), "{words}");
        }
        if !drill.is_empty() {
            assert!(words.contains(&format!("enter {drill}")));
        }
    }
}

#[test]
fn cost_blocked_labels_use_the_marker_even_at_the_ceiling() {
    for (profile, marker) in
        [(Profile::TrueColor, '⠶'), (Profile::Ansi8, '^'), (Profile::Mono, '^')]
    {
        let app = fixture_for(4, Flavor::Graphite, profile);
        let grid = cells(&app, 80, 24);
        let b = plot_bounds(rect(&app));
        // 09 Dec's label would overlap the taller 08 Dec.
        assert!(app.cost_plot.borrow().iter().any(|(&(x, y), &ch)| y < b.bottom() - 2
            && ch == marker
            && grid[(x, y)].symbol().chars().eq([marker])));
        // A ceiling label has no taller neighbour. Force the other
        // collision path by giving a 24-slot plot only 24 cells.
        let mut app = reading(|t| Some(utc_of(t)), 499314, &[(499314, 3e19)]);
        app.theme = Theme::new(Flavor::Graphite, profile);
        let Mode::Cost(d) = &app.mode else { panic!() };
        let c = d.chart.as_ref().unwrap();
        let b = Rect::new(10, 3, 24, 8);
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 20));
        super::super::cost::plot::draw(&mut buf, &app, c, b);
        let marks = app.cost_plot.borrow();
        assert_eq!(marks.get(&(b.x + 18, b.y)), Some(&marker));
        assert!(marks.keys().all(|&xy| b.contains(xy.into())));
    }
}

#[test]
fn cost_long_mixed_totals_take_precedence_over_estimate_and_prefix() {
    let mut app = fixture_for(8, Flavor::Graphite, Profile::TrueColor);
    let Mode::Cost(d) = &mut app.mode else { panic!() };
    let c = d.chart.as_mut().unwrap();
    c.total.usd = 273.66;
    c.total.unpriced = 723_400_000;
    c.total.tokens = 800_000_000;
    for (w, h) in [(60, 20), (51, 19)] {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        let Mode::Cost(d) = &app.mode else { panic!() };
        terminal.draw(|f| super::super::cost::draw(f, &app, d)).unwrap();
        let lines = lines_of(terminal.backend().buffer());
        let header = lines.iter().find(|l| l.contains("tokens unpriced")).unwrap();
        assert!(header.contains("$273.66 + 723.4M tokens unpriced"), "{header}");
        assert_eq!(header.contains("all time  "), w == 60);
        assert!(!header.contains("estimate"));
    }
}
