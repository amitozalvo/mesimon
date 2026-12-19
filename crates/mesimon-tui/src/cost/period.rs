//! The period a cost corner and the ticket page count: today, this week
//! or this month, on the cost chart's own calendar. The ledger keeps tokens by
//! UTC hour, so a period is a run of whole UTC hours: each hour's start,
//! and the running hour's, projected through the local clock and grouped
//! by civil date and the configured week start. In a half-hour zone the
//! day therefore turns at 00:30, as the chart's does; exact midnight would
//! need finer buckets than the ledger keeps.
use super::{calendar::Slot, Zone};
use crate::prefs::CostPeriod;
use mesimon_core::{
    command::Response,
    cost::{HourSpan, WindowCost, WINDOW_REACH_HOURS},
    keymap::CostView,
    snooze::Weekday,
};
use std::collections::{HashMap, HashSet};
use ulid::Ulid;

/// How long a refused read waits before it is asked again (T-1894 review):
/// a refusal is not an empty answer, and never the last word either.
pub const RETRY_MS: u64 = 30_000;

/// The UTC hours (unix hours) of the period the running hour belongs to,
/// from its first to just past its last, or `None` for all time or a clock
/// that cannot say. Both ends follow the chart's calendar, so the span
/// stays the same until the day, week or month actually changes.
pub fn span(zone: Zone, now_secs: u64, start: Weekday, period: CostPeriod) -> Option<HourSpan> {
    let view = match period {
        CostPeriod::All => return None,
        CostPeriod::Today => CostView::Day,
        CostPeriod::Week => CostView::Week,
        CostPeriod::Month => CostView::Month,
    };
    let of = |h: u64| Some(Slot::local(zone(h.checked_mul(3600)?)?).bucket(view, start));
    let now = now_secs / 3600;
    let here = of(now)?;
    let mut from = now;
    for h in (now.saturating_sub(WINDOW_REACH_HOURS - 1)..now).rev() {
        if of(h)? != here {
            break;
        }
        from = h;
    }
    let mut to = now + 1;
    for h in now + 1..from + WINDOW_REACH_HOURS {
        if of(h)? != here {
            break;
        }
        to = h + 1;
    }
    Some(HourSpan { from, to })
}

/// The first hour of `span`, for the calendar's tests.
#[cfg(test)]
pub fn first_hour(zone: Zone, now_secs: u64, start: Weekday, period: CostPeriod) -> Option<u64> {
    span(zone, now_secs, start, period).map(|s| s.from)
}

/// One read the board wants: the period, its hours, the tickets it draws,
/// and what makes an answer worth asking again (the snapshot's costs, the
/// connection).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Want {
    pub period: CostPeriod,
    pub span: HourSpan,
    pub tickets: Vec<Ulid>,
    pub epoch: u64,
}

#[derive(Debug, Clone, PartialEq)]
struct Shown {
    period: CostPeriod,
    span: HourSpan,
    tickets: HashSet<Ulid>,
    costs: HashMap<Ulid, WindowCost>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Asked {
    Answered,
    /// Refused at this clock (ms): asked again after `RETRY_MS`.
    Refused(u64),
}

/// What became of an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Received {
    Drawn,
    /// For other hours than were asked: dropped.
    Stale,
    /// A daemon from before T-1894: it counts all time only.
    OldDaemon,
    Refused,
}

/// What the board knows of the chosen period. Corners, the page and the
/// title row's label all read one answer, and only while that answer is
/// for the hours and the tickets the board wants now: after midnight, a
/// new ticket or a refusal, the board shows all time, labelled so, until
/// the answer for now is in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Periods {
    bound: Option<(u64, CostPeriod, Weekday, Option<HourSpan>)>,
    current: Option<Want>,
    asked: Option<(Want, Asked)>,
    shown: Option<Shown>,
    unsupported: bool,
}

impl Periods {
    /// `span`, worked out once per clock hour, period and week start.
    pub fn bound(
        &mut self,
        zone: Zone,
        now_secs: u64,
        start: Weekday,
        period: CostPeriod,
    ) -> Option<HourSpan> {
        let hour = now_secs / 3600;
        if let Some((h, p, s, b)) = self.bound {
            if (h, p, s) == (hour, period, start) {
                return b;
            }
        }
        let b = span(zone, now_secs, start, period);
        self.bound = Some((hour, period, start, b));
        b
    }

    /// What the board draws now; an answer counts only while it matches.
    pub fn want(&mut self, want: Want) {
        self.current = Some(want);
    }

    /// The hours the board wants now, answered or not.
    pub fn current_span(&self, period: CostPeriod) -> Option<HourSpan> {
        self.current.as_ref().filter(|w| w.period == period).map(|w| w.span)
    }

    /// True once `want` has its answer, or was refused under `RETRY_MS` ago.
    pub fn settled(&self, want: &Want, now_ms: u64) -> bool {
        match &self.asked {
            Some((asked, Asked::Answered)) => asked == want,
            Some((asked, Asked::Refused(at))) => {
                asked == want && now_ms.saturating_sub(*at) < RETRY_MS
            }
            None => false,
        }
    }

    /// Take a daemon's answer to `want`. An answer for other hours is stale
    /// and dropped; a daemon that does not know the command (one from
    /// before T-1894) leaves the board on all time; any other refusal is
    /// asked again later and changes nothing drawn, since what is drawn is
    /// judged against what the board wants.
    pub fn receive(&mut self, want: Want, answer: Response, now_ms: u64) -> Received {
        match answer {
            Response::CostWindows { spans, rows } => {
                if spans != [want.span] {
                    return Received::Stale;
                }
                let costs = rows
                    .into_iter()
                    .filter_map(|r| Some((r.ticket, *r.windows.first()?)))
                    .collect();
                self.shown = Some(Shown {
                    period: want.period,
                    span: want.span,
                    tickets: want.tickets.iter().copied().collect(),
                    costs,
                });
                self.unsupported = false;
                self.asked = Some((want, Asked::Answered));
                Received::Drawn
            }
            Response::Err { message } if old_daemon(&message) => {
                self.shown = None;
                self.unsupported = true;
                self.asked = Some((want, Asked::Answered));
                Received::OldDaemon
            }
            _ => {
                self.asked = Some((want, Asked::Refused(now_ms)));
                Received::Refused
            }
        }
    }

    /// Forget every answer: the corner or the choice went back to all time.
    pub fn clear(&mut self) {
        *self = Self { bound: self.bound, ..Self::default() };
    }

    /// The period the board draws for `chosen`: the chosen one while an
    /// answer for the hours and tickets it wants now is in, else all time.
    pub fn counted(&self, chosen: CostPeriod) -> CostPeriod {
        let (Some(now), Some(s)) = (&self.current, &self.shown) else {
            return CostPeriod::All;
        };
        let fits = !self.unsupported
            && now.period == chosen
            && s.period == chosen
            && s.span == now.span
            && now.tickets.iter().all(|t| s.tickets.contains(t));
        if fits {
            chosen
        } else {
            CostPeriod::All
        }
    }

    /// The ticket's cost in the drawn period: nothing counted when the
    /// answer has no row for it.
    pub fn cost(&self, ticket: Ulid) -> WindowCost {
        self.shown.as_ref().and_then(|s| s.costs.get(&ticket).copied()).unwrap_or_default()
    }

    pub fn unsupported(&self) -> bool {
        self.unsupported
    }
}

/// An older daemon refuses a command it cannot decode as a bad envelope.
fn old_daemon(message: &str) -> bool {
    message.starts_with("bad envelope") && message.contains("unknown variant")
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesimon_core::cost::TicketWindows;
    use mesimon_core::usage::{days_from_civil, utc_of};

    fn at(y: i64, m: u32, d: u32, h: u64, min: u64) -> u64 {
        days_from_civil(y, m, d) as u64 * 86_400 + h * 3600 + min * 60
    }
    fn hour(y: i64, m: u32, d: u32, h: u64) -> u64 {
        at(y, m, d, h, 0) / 3600
    }
    const DAY: CostPeriod = CostPeriod::Today;
    const MON: Weekday = Weekday::Monday;

    #[test]
    fn this_month_counts_from_one_local_first_to_the_next() {
        let plus2: Zone = |s| Some(utc_of(s + 7200));
        let month = CostPeriod::from_key("month").expect("this month");
        let dec = hour(2026, 11, 30, 22);
        let jan = hour(2026, 12, 31, 22);
        let before = jan * 3600 - 1;
        let december = span(plus2, before, MON, month).unwrap();
        assert_eq!(december, HourSpan { from: dec, to: jan });
        let january = span(plus2, jan * 3600, MON, month).unwrap();
        let feb = hour(2027, 1, 31, 22);
        // Clock corrected from 01:00 to midnight. Both Jan 1 hours still count.
        let costs = [(dec - 1, 8), (dec, 4), (jan - 1, 2), (jan, 1), (jan + 1, 16), (feb, 32)];
        let sum = |period: HourSpan| {
            costs.iter().filter(|(h, _)| period.contains(*h)).map(|(_, usd)| usd).sum::<u32>()
        };
        assert_eq!(sum(december), 6);
        assert_eq!(sum(span(plus2, jan * 3600, MON, DAY).unwrap()), 17);
        assert_eq!(sum(january), 17);
        assert_eq!(january, HourSpan { from: jan, to: feb });
        // The day and week still end at the next calendar boundary.
        let now = at(2026, 12, 16, 10, 20);
        assert_eq!(span(plus2, now, MON, month), Some(december));
        assert_eq!(span(plus2, now, MON, DAY), Some(day(hour(2026, 12, 15, 22))));
        let from = hour(2026, 12, 13, 22);
        assert_eq!(
            span(plus2, now, MON, CostPeriod::Week),
            Some(HourSpan { from, to: from + 168 })
        );
        assert_eq!(span(plus2, now, MON, CostPeriod::All), None);
    }

    #[test]
    fn this_month_includes_the_repeated_hour_in_a_31_day_month() {
        let fall: Zone =
            |s| Some(utc_of(s + if s < at(2026, 10, 25, 1, 0) { 10_800 } else { 7200 }));
        let october = HourSpan { from: hour(2026, 9, 30, 21), to: hour(2026, 10, 31, 22) };
        assert_eq!(october.to - october.from, 745);
        assert!(october.to - october.from <= WINDOW_REACH_HOURS);
        for now in [october.from * 3600, october.to * 3600 - 1] {
            assert_eq!(span(fall, now, MON, CostPeriod::Month), Some(october));
        }
    }

    #[test]
    fn today_turns_at_local_midnight_in_a_whole_hour_zone() {
        let plus2: Zone = |s| Some(utc_of(s + 7200));
        // 00:05 on the 18th, local: the 18th began at 22:00 UTC.
        let now = at(2026, 12, 17, 22, 5);
        assert_eq!(first_hour(plus2, now, MON, DAY), Some(hour(2026, 12, 17, 22)));
        // 23:55 on the 17th: the 17th began at 22:00 UTC on the 16th.
        let now = at(2026, 12, 17, 21, 55);
        assert_eq!(first_hour(plus2, now, MON, DAY), Some(hour(2026, 12, 16, 22)));
        assert_eq!(first_hour(plus2, now, MON, CostPeriod::All), None);
    }

    #[test]
    fn today_turns_at_half_past_in_a_half_hour_zone() {
        let india: Zone = |s| Some(utc_of(s + 19_800));
        // 00:15 on the 18th: the running bucket began 23:30 on the 17th,
        // so today is still the 17th, which began at its 00:30.
        let now = at(2026, 12, 17, 18, 45);
        assert_eq!(first_hour(india, now, MON, DAY), Some(hour(2026, 12, 16, 19)));
        // 00:45 on the 18th: the 00:30 bucket is the 18th's first.
        let now = at(2026, 12, 17, 19, 15);
        assert_eq!(first_hour(india, now, MON, DAY), Some(hour(2026, 12, 17, 19)));
        // Newfoundland, UTC-03:30: 00:15 on the 18th is still the 17th too.
        let newfoundland: Zone = |s| Some(utc_of(s - 12_600));
        let now = at(2026, 12, 18, 3, 45);
        assert_eq!(first_hour(newfoundland, now, MON, DAY), Some(hour(2026, 12, 17, 4)));
    }

    #[test]
    fn today_turns_at_a_quarter_to_one_in_nepal() {
        let nepal: Zone = |s| Some(utc_of(s + 20_700));
        // 00:40 on the 18th: the 23:45 bucket of the 17th is running.
        let now = at(2026, 12, 17, 18, 55);
        assert_eq!(first_hour(nepal, now, MON, DAY), Some(hour(2026, 12, 16, 19)));
        // 00:50: the 00:45 bucket opened the 18th.
        let now = at(2026, 12, 17, 19, 5);
        assert_eq!(first_hour(nepal, now, MON, DAY), Some(hour(2026, 12, 17, 19)));
    }

    #[test]
    fn the_day_clocks_go_forward_has_23_hours_and_the_day_they_go_back_25() {
        let spring_at = hour(2026, 3, 29, 1);
        let spring: Zone =
            move |s| Some(utc_of(s + if s / 3600 < 492_985 { 7200 } else { 10_800 }));
        assert_eq!(spring_at, 492_985, "the zone's constant is this hour");
        // 23:30 on 29 Mar, local +3: the day began 00:00 local at +2.
        let now = at(2026, 3, 29, 20, 30);
        let first = first_hour(spring, now, MON, DAY).unwrap();
        assert_eq!(first, hour(2026, 3, 28, 22));
        assert_eq!(now / 3600 - first + 1, 23);

        let fall_at = hour(2026, 10, 25, 1);
        let fall: Zone = move |s| Some(utc_of(s + if s / 3600 < 498_025 { 10_800 } else { 7200 }));
        assert_eq!(fall_at, 498_025, "the zone's constant is this hour");
        // 23:30 on 25 Oct, local +2: the day began 00:00 local at +3, and
        // both runs of the repeated hour are in it.
        let now = at(2026, 10, 25, 21, 30);
        let first = first_hour(fall, now, MON, DAY).unwrap();
        assert_eq!(first, hour(2026, 10, 24, 21));
        assert_eq!(now / 3600 - first + 1, 25);
    }

    #[test]
    fn the_week_starts_on_the_configured_day() {
        let utc: Zone = |s| Some(utc_of(s));
        let wed = at(2026, 12, 16, 10, 0);
        let week = CostPeriod::Week;
        assert_eq!(first_hour(utc, wed, Weekday::Monday, week), Some(hour(2026, 12, 14, 0)));
        assert_eq!(first_hour(utc, wed, Weekday::Sunday, week), Some(hour(2026, 12, 13, 0)));
        assert_eq!(first_hour(utc, wed, Weekday::Saturday, week), Some(hour(2026, 12, 12, 0)));
        // Monday 00:15 in India: the Sunday 23:30 bucket still runs, so the
        // week is last week, begun at its Monday's 00:30.
        let india: Zone = |s| Some(utc_of(s + 19_800));
        let now = at(2026, 12, 13, 18, 45);
        assert_eq!(first_hour(india, now, Weekday::Monday, week), Some(hour(2026, 12, 6, 19)));
    }

    #[test]
    fn a_period_ends_where_its_day_or_week_does() {
        let utc: Zone = |s| Some(utc_of(s));
        // The clock set back to Sunday 23:55: today ends at Monday 00:00,
        // and with Monday first so does this week, so Monday's hours are
        // in neither (T-1894 review).
        let sun = at(2026, 12, 13, 23, 55);
        let mon = hour(2026, 12, 14, 0);
        assert_eq!(span(utc, sun, MON, DAY), Some(HourSpan { from: mon - 24, to: mon }));
        let week = CostPeriod::Week;
        assert_eq!(span(utc, sun, MON, week), Some(HourSpan { from: mon - 168, to: mon }));
        // Mid-afternoon: the rest of the day is in the span already.
        let wed = at(2026, 12, 16, 15, 10);
        let day = hour(2026, 12, 16, 0);
        assert_eq!(span(utc, wed, MON, DAY), Some(HourSpan { from: day, to: day + 24 }));
        // India: the 00:30 bucket opens a day, so the day ends with 23:30's.
        let india: Zone = |s| Some(utc_of(s + 19_800));
        let s = span(india, at(2026, 12, 17, 6, 0), MON, DAY).unwrap();
        assert_eq!((s.from, s.to), (hour(2026, 12, 16, 19), hour(2026, 12, 17, 19)));
    }

    fn answer(span: HourSpan, ticket: Ulid, usd: f64) -> Response {
        Response::CostWindows {
            spans: vec![span],
            rows: vec![TicketWindows {
                ticket,
                windows: vec![WindowCost { usd, tokens: 10, unpriced: 0 }],
            }],
        }
    }

    fn day(from: u64) -> HourSpan {
        HourSpan { from, to: from + 24 }
    }

    fn want(from: u64) -> Want {
        Want { period: DAY, span: day(from), tickets: vec![Ulid(1)], epoch: 0 }
    }

    #[test]
    fn an_answer_is_drawn_only_while_it_is_for_now() {
        let mut p = Periods::default();
        p.want(want(10));
        assert_eq!(p.counted(DAY), CostPeriod::All, "all time until the answer");
        assert_eq!(p.receive(want(10), answer(day(10), Ulid(1), 3.2), 0), Received::Drawn);
        assert_eq!(p.counted(DAY), DAY);
        assert_eq!(p.cost(Ulid(1)).usd, 3.2);
        assert_eq!(p.cost(Ulid(2)), WindowCost::default(), "no row: nothing counted");
        assert!(p.settled(&want(10), 0));
        // Midnight: the board wants the new day, and yesterday's $3.20 is
        // not today's, answered or not.
        p.want(want(34));
        assert_eq!(p.counted(DAY), CostPeriod::All);
        // Yesterday's hours answering now are stale and change nothing.
        assert_eq!(p.receive(want(34), answer(day(10), Ulid(1), 9.0), 0), Received::Stale);
        assert_eq!(p.counted(DAY), CostPeriod::All);
        assert!(!p.settled(&want(34), 0));
        assert_eq!(p.receive(want(34), answer(day(34), Ulid(1), 0.4), 0), Received::Drawn);
        assert_eq!((p.counted(DAY), p.cost(Ulid(1)).usd), (DAY, 0.4));
        // A ticket the answer was not asked for (a new card, an archived
        // page opened) is not "nothing counted": all time until asked.
        let more = Want { tickets: vec![Ulid(1), Ulid(2)], ..want(34) };
        p.want(more);
        assert_eq!(p.counted(DAY), CostPeriod::All);
        p.want(want(34));
        assert_eq!(p.counted(CostPeriod::Week), CostPeriod::All, "another period is not drawn");
        p.clear();
        assert_eq!(p.counted(DAY), CostPeriod::All);
    }

    #[test]
    fn a_refusal_is_asked_again_and_an_old_daemon_counts_all_time() {
        let mut p = Periods::default();
        p.want(want(10));
        p.receive(want(10), answer(day(10), Ulid(1), 3.2), 0);
        // Midnight, and the new day's read is refused (too many tickets,
        // a restart): nothing of yesterday's is drawn as today's.
        p.want(want(34));
        let busy = Response::Err { message: "cost windows out of bounds".into() };
        assert_eq!(p.receive(want(34), busy, 1_000), Received::Refused);
        assert_eq!(p.counted(DAY), CostPeriod::All);
        assert!(p.settled(&want(34), 1_000 + RETRY_MS - 1));
        assert!(!p.settled(&want(34), 1_000 + RETRY_MS), "asked again after the wait");
        let refused = "bad envelope: unknown variant `ticket_cost_windows`, expected one of …";
        let old = Response::Err { message: refused.into() };
        assert_eq!(p.receive(want(34), old, 2_000), Received::OldDaemon);
        assert!(p.unsupported());
        assert_eq!(p.counted(DAY), CostPeriod::All);
        assert!(p.settled(&want(34), u64::MAX), "not asked again until something changes");
    }

    #[test]
    fn a_wall_clock_jump_moves_the_bound_either_way() {
        let utc: Zone = |s| Some(utc_of(s));
        let mut p = Periods::default();
        let first =
            |p: &mut Periods, at, start, period| p.bound(utc, at, start, period).unwrap().from;
        let mon = at(2026, 12, 14, 9, 0);
        assert_eq!(first(&mut p, mon, MON, DAY), hour(2026, 12, 14, 0));
        // Asleep over two nights: the next poll's hour is a new bound.
        let wed = at(2026, 12, 16, 9, 30);
        assert_eq!(first(&mut p, wed, MON, DAY), hour(2026, 12, 16, 0));
        // And the clock corrected back to Sunday night.
        let sun = at(2026, 12, 13, 23, 55);
        assert_eq!(p.bound(utc, sun, MON, DAY), Some(day(hour(2026, 12, 13, 0))));
        // Week starts on changed while open.
        let week = CostPeriod::Week;
        assert_eq!(first(&mut p, wed, MON, week), hour(2026, 12, 14, 0));
        assert_eq!(first(&mut p, wed, Weekday::Sunday, week), hour(2026, 12, 13, 0));
    }
}
