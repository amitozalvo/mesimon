use super::*;
use mesimon_core::usage::{days_from_civil, utc_of};
fn utc(t: u64) -> Option<LocalTime> {
    Some(utc_of(t))
}
fn chart(data: &[(u64, f64)], now: u64) -> Chart {
    let hours: Vec<_> =
        data.iter().map(|&(hour, usd)| CostHour { hour, usd, tokens: 7, unpriced: 0 }).collect();
    let total = TicketCost {
        ticket: Ulid(7),
        tokens: hours.len() as u64 * 7,
        usd: data.iter().map(|a| a.1).sum(),
        ..Default::default()
    };
    Chart::new(total, &hours, utc, Weekday::Sunday, now * 3600).unwrap()
}

#[test]
fn every_window_includes_empty_slots_and_stops_at_both_edges() {
    let hour = |year, month, day| days_from_civil(year, month, day) as u64 * 24;
    let first = hour(2024, 2, 7);
    let last = hour(2026, 12, 17);
    for (view, n) in [(Hour, 24), (Day, 29), (Week, 13), (WeekDays, 7), (Month, 12)] {
        let mut c = chart(&[(first + 3, 1.), (first + 4, 1.), (last + 12, 6.)], last + 14);
        assert_eq!(c.window.selected, 12);
        c.window = c.history.open(view, c.history.now, false, utc);
        let latest = c.window.clone();
        c.navigate(Key::Up, utc);
        assert_eq!(c.window.rows.len(), n, "{view:?}");
        let oldest = c.window.clone();
        assert!(oldest.key < latest.key);
        assert_eq!(oldest.step, latest.step);
        if view == Hour {
            assert_eq!(c.window.selected, 3);
        }
        c.navigate(Key::Char('k'), utc);
        assert_eq!(c.window, oldest);
        for _ in 0..n {
            c.navigate(Key::Left, utc);
        }
        assert_eq!(c.window.selected, 0);
        for i in 0..n {
            assert_eq!(c.window.selected, i);
            c.navigate(Key::Char('l'), utc);
        }
        assert_eq!(c.window.selected, n - 1);
        c.navigate(Key::Down, utc);
        assert_eq!(c.window, latest);
        c.navigate(Key::Char('j'), utc);
        assert_eq!(c.window, latest);
    }
}

#[test]
fn tab_preserves_empty_hours_even_across_years_and_nested_returns_restore_the_parent() {
    let dec = days_from_civil(2026, 12, 31) as u64 * 24;
    let mut c = chart(&[(dec + 9, 4.), (dec + 27, 1.)], dec + 40);
    assert_eq!(c.window.selected, 3);
    c.navigate(Key::Right, utc);
    let a = c.window.clone();
    for view in [Day, Week, Month, Hour] {
        c.navigate(Key::Tab, utc);
        assert_eq!(c.window.view, view);
        if view == Week {
            assert_eq!(c.window.picked().date.mon, 11);
        }
        if view == Month {
            assert_eq!(c.window.picked().date.mon, 0);
        }
    }
    assert_eq!(c.window, a);
    for parent in [Week, Month] {
        while c.window.view != parent {
            c.navigate(Key::Tab, utc);
        }
        let saved = c.window.clone();
        c.navigate(Key::Enter, utc);
        assert_eq!(c.window.view, if parent == Month { Day } else { WeekDays });
        c.navigate(Key::Right, utc);
        let days = c.window.clone();
        c.navigate(Key::Enter, utc);
        c.navigate(Key::Up, utc);
        c.navigate(Key::Esc, utc);
        assert_eq!(c.window, days);
        c.navigate(Key::Esc, utc);
        assert_eq!(c.window, saved);
        assert!(!c.has_parent());
    }
    c.navigate(Key::Enter, utc);
    c.navigate(Key::Tab, utc);
    assert_eq!(c.window.view, Week);
    assert!(!c.has_parent());
}
#[test]
fn missing_account_and_remote_owner() {
    let mut d = Dialog::loading(Ulid(7), 0);
    for (host, msg) in
        [(None, "nothing counted yet"), (Some("office".to_string()), "cost history on office")]
    {
        d.receive(
            Response::CostHistory { ticket: d.ticket, total: None, hours: vec![] },
            host,
            utc,
            Weekday::Sunday,
            123,
        );
        assert_eq!(d.message, msg);
    }
}

#[test]
fn quarters_are_paged_by_week_start_and_drill_into_the_whole_week() {
    let h = |y, m, d| days_from_civil(y, m, d) as u64 * 24;
    let jan = h(2027, 1, 1);
    for start in Weekday::ALL {
        let data = [h(2026, 8, 1), jan - 1, jan, h(2027, 3, 25)];
        let hours: Vec<_> = data
            .into_iter()
            .map(|hour| CostHour { hour, tokens: 1, usd: 1., unpriced: 0 })
            .collect();
        let total = TicketCost { ticket: Ulid(7), tokens: 4, usd: 4., ..Default::default() };
        let mut c = Chart::new(total, &hours, utc, start, jan * 3600).unwrap();
        c.navigate(Key::Tab, utc);
        c.navigate(Key::Tab, utc);
        let q4 = c.window.clone();
        assert_eq!(q4.picked().value, 2.);
        let range = match start {
            Weekday::Saturday => "26 Dec 2026-01 Jan 2027",
            Weekday::Sunday => "27 Dec 2026-02 Jan 2027",
            Weekday::Monday => "28 Dec 2026-03 Jan 2027",
        };
        assert_eq!(q4.label(), format!("{range} *"));
        for (k, title) in [
            ('k', "Jul-Sep 2026"),
            ('j', "Oct-Dec 2026"),
            ('j', "Jan-Mar 2027"),
            ('k', "Oct-Dec 2026"),
        ] {
            c.navigate(Key::Char(k), utc);
            assert!(c.window.title().1.starts_with(title));
        }
        assert_eq!(c.window, q4);
        c.navigate(Key::Enter, utc);
        assert_eq!(c.window.title(), ("Day", format!("{range} ∙ * so far")));
        assert_eq!(c.window.rows.iter().map(|b| b.value).sum::<f64>(), 2.);
        assert_eq!(c.window.label(), "31 Dec");
        c.navigate(Key::Char('l'), utc);
        assert_eq!(c.window.label(), "01 Jan *");
        c.navigate(Key::Esc, utc);
        assert_eq!(c.window, q4);
    }
}
