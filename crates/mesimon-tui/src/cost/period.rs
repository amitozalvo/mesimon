//! The period a cost corner and the ticket page count (T-1894): today or
//! this week, on the cost chart's own calendar. The ledger keeps tokens by
//! UTC hour, so a period is a run of whole UTC hours: each hour's start,
//! and the running hour's, projected through the local clock and grouped
//! by civil date and the configured week start. In a half-hour zone the
//! day therefore turns at 00:30, as the chart's does; exact midnight would
//! need finer buckets than the ledger keeps.
use super::{calendar::Slot, Zone};
use crate::prefs::CostPeriod;
use mesimon_core::{command::Response, cost::WindowCost, keymap::CostView, snooze::Weekday};
use std::collections::HashMap;
use ulid::Ulid;

/// A week is at most seven days, plus an hour either side of a clock change.
const REACH_HOURS: u64 = 24 * 8;

/// The first UTC hour (unix hours) of the period the running hour belongs
/// to, or `None` for all time or a clock that cannot say.
pub fn first_hour(zone: Zone, now_secs: u64, start: Weekday, period: CostPeriod) -> Option<u64> {
    let view = match period {
        CostPeriod::All => return None,
        CostPeriod::Today => CostView::Day,
        CostPeriod::Week => CostView::Week,
    };
    let of = |h: u64| Some(Slot::local(zone(h.checked_mul(3600)?)?).bucket(view, start));
    let now = now_secs / 3600;
    let here = of(now)?;
    let mut first = now;
    for h in (now.saturating_sub(REACH_HOURS)..now).rev() {
        if of(h)? != here {
            break;
        }
        first = h;
    }
    Some(first)
}

/// One read the board wants: the period, its first hour, the tickets it
/// draws, and what makes an answer stale (the snapshot's costs, the
/// connection).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Want {
    pub period: CostPeriod,
    pub from_hour: u64,
    pub tickets: Vec<Ulid>,
    pub epoch: u64,
}

#[derive(Debug, Clone, PartialEq)]
struct Shown {
    period: CostPeriod,
    from_hour: u64,
    costs: HashMap<Ulid, WindowCost>,
}

/// What the board knows of the chosen period. Corners, the page and the
/// title row's label all read one answer, so they change in one frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Periods {
    bound: Option<(u64, CostPeriod, Weekday, Option<u64>)>,
    answered: Option<Want>,
    shown: Option<Shown>,
    unsupported: bool,
}

impl Periods {
    /// `first_hour`, worked out once per clock hour, period and week start.
    pub fn bound(
        &mut self,
        zone: Zone,
        now_secs: u64,
        start: Weekday,
        period: CostPeriod,
    ) -> Option<u64> {
        let hour = now_secs / 3600;
        if let Some((h, p, s, b)) = self.bound {
            if (h, p, s) == (hour, period, start) {
                return b;
            }
        }
        let b = first_hour(zone, now_secs, start, period);
        self.bound = Some((hour, period, start, b));
        b
    }

    /// True once `want` has had its answer: nothing to ask again.
    pub fn settled(&self, want: &Want) -> bool {
        self.answered.as_ref() == Some(want)
    }

    /// Take a daemon's answer to `want`. An answer for other bounds is
    /// stale and dropped; a daemon that does not know the command (one from
    /// before T-1894) leaves the board on all time, labelled; any other
    /// refusal keeps what is drawn.
    pub fn receive(&mut self, want: Want, answer: Response) {
        match answer {
            Response::CostWindows { from_hours, rows } => {
                if from_hours != [want.from_hour] {
                    return;
                }
                let costs = rows
                    .into_iter()
                    .filter_map(|r| Some((r.ticket, *r.windows.first()?)))
                    .collect();
                self.shown = Some(Shown { period: want.period, from_hour: want.from_hour, costs });
                self.unsupported = false;
            }
            Response::Err { message } if old_daemon(&message) => {
                self.shown = None;
                self.unsupported = true;
            }
            _ => {}
        }
        self.answered = Some(want);
    }

    /// Forget every answer: the corner or the choice went back to all time.
    pub fn clear(&mut self) {
        *self = Self { bound: self.bound, ..Self::default() };
    }

    /// The period the board draws for `chosen`: the chosen one once its
    /// answer is in, all time before it or on a daemon that cannot count it.
    pub fn counted(&self, chosen: CostPeriod) -> CostPeriod {
        match &self.shown {
            Some(s) if s.period == chosen && !self.unsupported => chosen,
            _ => CostPeriod::All,
        }
    }

    /// The ticket's cost in the drawn period: nothing counted when the
    /// answer has no row for it.
    pub fn cost(&self, ticket: Ulid) -> WindowCost {
        self.shown.as_ref().and_then(|s| s.costs.get(&ticket).copied()).unwrap_or_default()
    }

    /// The first hour of the drawn period, for the Settings row's word.
    pub fn from_hour(&self) -> Option<u64> {
        self.shown.as_ref().map(|s| s.from_hour)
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

    fn answer(from: u64, ticket: Ulid, usd: f64) -> Response {
        Response::CostWindows {
            from_hours: vec![from],
            rows: vec![TicketWindows {
                ticket,
                windows: vec![WindowCost { usd, tokens: 10, unpriced: 0 }],
            }],
        }
    }

    fn want(from: u64) -> Want {
        Want { period: DAY, from_hour: from, tickets: vec![Ulid(1)], epoch: 0 }
    }

    #[test]
    fn an_answer_is_drawn_whole_and_a_stale_one_is_dropped() {
        let mut p = Periods::default();
        assert_eq!(p.counted(DAY), CostPeriod::All, "all time until the answer");
        p.receive(want(10), answer(10, Ulid(1), 3.2));
        assert_eq!(p.counted(DAY), DAY);
        assert_eq!(p.cost(Ulid(1)).usd, 3.2);
        assert_eq!(p.cost(Ulid(2)), WindowCost::default(), "no row: nothing counted");
        assert!(p.settled(&want(10)));
        // Yesterday's bounds answering after the rollover asked today's.
        p.receive(want(34), answer(10, Ulid(1), 9.0));
        assert_eq!(p.cost(Ulid(1)).usd, 3.2, "the stale answer changes nothing");
        assert_eq!(p.counted(CostPeriod::Week), CostPeriod::All, "another period is not drawn");
        p.clear();
        assert_eq!(p.counted(DAY), CostPeriod::All);
    }

    #[test]
    fn an_old_daemon_leaves_all_time_and_a_passing_refusal_keeps_the_period() {
        let mut p = Periods::default();
        p.receive(want(10), answer(10, Ulid(1), 3.2));
        p.receive(want(11), Response::Err { message: "daemon restarting".into() });
        assert_eq!(p.counted(DAY), DAY);
        let refused = "bad envelope: unknown variant `ticket_cost_windows`, expected one of …";
        p.receive(want(12), Response::Err { message: refused.into() });
        assert!(p.unsupported());
        assert_eq!(p.counted(DAY), CostPeriod::All);
        assert!(p.settled(&want(12)), "not asked again until something changes");
    }

    #[test]
    fn a_wall_clock_jump_moves_the_bound() {
        let utc: Zone = |s| Some(utc_of(s));
        let mut p = Periods::default();
        let mon = at(2026, 12, 14, 9, 0);
        assert_eq!(p.bound(utc, mon, MON, DAY), Some(hour(2026, 12, 14, 0)));
        // Asleep over two nights: the next poll's hour is a new bound.
        let wed = at(2026, 12, 16, 9, 30);
        assert_eq!(p.bound(utc, wed, MON, DAY), Some(hour(2026, 12, 16, 0)));
        // Week starts on changed while open.
        let week = CostPeriod::Week;
        assert_eq!(p.bound(utc, wed, MON, week), Some(hour(2026, 12, 14, 0)));
        assert_eq!(p.bound(utc, wed, Weekday::Sunday, week), Some(hour(2026, 12, 13, 0)));
    }
}
