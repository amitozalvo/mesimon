//! Local civil coordinates, not elapsed time. Never add 86400 seconds to
//! a UTC instant to find the next local day.
use super::{axis, Zone};
use mesimon_core::{
    cost::CostHour,
    keymap::{CostView, CostView::*},
    snooze::{LocalTime, Weekday},
    usage::{civil_from_days, days_from_civil},
};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound::{Excluded, Unbounded};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Slot {
    day: i64,
    hour: i32,
}

/// A window start is not a selected slot. In particular, projecting
/// October 1 onto its week can send a Q4 page back to Q3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct WindowKey {
    view: CostView,
    pub first: Slot,
}

impl Slot {
    pub fn local(t: LocalTime) -> Self {
        let day = days_from_civil(i64::from(t.year) + 1900, (t.mon + 1) as u32, t.mday as u32);
        Self { day, hour: t.hour }
    }
    pub fn date(self) -> LocalTime {
        LocalTime { hour: self.hour, ..civil_from_days(self.day) }
    }
    pub fn plus_days(self, n: i64) -> Self {
        Self { day: self.day + n, hour: 0 }
    }
    fn first_of_month(self, stride: i32) -> Self {
        let t = self.date();
        let month = t.mon - t.mon % stride;
        Self::local(LocalTime { mon: month, mday: 1, hour: 0, ..t })
    }
    fn week(self, start: Weekday) -> Self {
        self.plus_days(-i64::from((self.date().wday - start.wday()).rem_euclid(7)))
    }
    pub fn bucket(self, view: CostView, start: Weekday) -> Self {
        match view {
            Hour => self,
            Day | WeekDays => self.plus_days(0),
            Week => self.week(start),
            Month => self.first_of_month(1),
        }
    }
    pub fn window(self, view: CostView, start: Weekday) -> WindowKey {
        let first = match view {
            Hour => self.plus_days(0),
            Day => self.first_of_month(1),
            WeekDays => self.week(start),
            // Each whole week belongs to the quarter of its start date.
            Week => self.week(start).first_of_month(3),
            Month => self.first_of_month(12),
        };
        WindowKey { view, first }
    }
    fn slots(self, view: CostView, start: Weekday) -> Vec<Self> {
        let t = self.date();
        match view {
            Hour => (0..24).map(|hour| Self { hour, ..self }).collect(),
            Day => {
                (0..31).map(|d| self.plus_days(d)).take_while(|s| s.date().mon == t.mon).collect()
            }
            WeekDays => (0..7).map(|d| self.plus_days(d)).collect(),
            Week => {
                let first = self.plus_days(i64::from((start.wday() - t.wday).rem_euclid(7)));
                (0..14)
                    .map(|w| first.plus_days(w * 7))
                    .take_while(|s| s.first_of_month(3) == self)
                    .collect()
            }
            Month => (0..12).map(|mon| Self::local(LocalTime { mon, ..t })).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
struct Totals {
    amounts: BTreeMap<Slot, f64>,
    step: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct History {
    start: Weekday,
    totals: BTreeMap<CostView, Totals>,
    windows: BTreeMap<CostView, BTreeSet<WindowKey>>,
    pub now: Slot,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Bucket {
    pub date: LocalTime,
    pub value: f64,
    pub current: bool,
    pub future: bool,
    pub clock: Clock,
    pub(super) key: Slot,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Clock {
    #[default]
    Ordinary,
    Skipped,
    Twice,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Window {
    pub view: CostView,
    pub rows: Vec<Bucket>,
    pub step: f64,
    pub selected: usize,
    pub(super) key: WindowKey,
}
impl Window {
    pub fn picked(&self) -> &Bucket {
        &self.rows[self.selected]
    }
}

impl History {
    pub fn new(
        hours: &[CostHour],
        tokens: bool,
        zone: Zone,
        start: Weekday,
        now: u64,
    ) -> Option<Self> {
        let mut totals = BTreeMap::<CostView, Totals>::new();
        let mut windows = BTreeMap::<CostView, BTreeSet<WindowKey>>::new();
        for h in hours {
            let key = Slot::local(zone(h.hour.checked_mul(3600)?)?);
            let value = if tokens { h.tokens as f64 } else { h.usd };
            for view in [Hour, Day, Week, Month] {
                let bucket = key.bucket(view, start);
                let data = totals.entry(view).or_default();
                *data.amounts.entry(bucket).or_default() += value;
            }
        }
        // The seven-day drill shares both amounts and scale with Day.
        for (&view, data) in &mut totals {
            data.step = axis(data.amounts.values().copied().fold(0., f64::max));
            let active = windows.entry(view).or_default();
            active.extend(data.amounts.keys().map(|k| k.window(view, start)));
        }
        let weeks = totals
            .get(&Week)?
            .amounts
            .keys()
            .map(|&first| WindowKey { view: WeekDays, first })
            .collect();
        windows.insert(WeekDays, weeks);
        // Match the UTC hour start used by CostHour. With a fractional
        // offset, local midnight can fall inside the running bucket.
        let now = Slot::local(zone(now - now % 3600)?);
        Some(Self { start, totals, windows, now })
    }
    pub fn adjacent(&self, w: &Window, previous: bool) -> Option<WindowKey> {
        let keys = &self.windows[&w.view];
        if previous {
            keys.range(..w.key).next_back().copied()
        } else {
            keys.range((Excluded(w.key), Unbounded)).next().copied()
        }
    }
    fn totals(&self, view: CostView) -> &Totals {
        &self.totals[&if view == WeekDays { Day } else { view }]
    }
    fn peak(&self, view: CostView, first: Slot) -> Slot {
        let data = &self.totals(view).amounts;
        let mut best = first;
        let mut peak = 0.;
        for slot in first.slots(view, self.start) {
            if let Some(&value) = data.get(&slot) {
                if value > peak {
                    best = slot;
                    peak = value;
                }
            }
        }
        best
    }
    // Moving horizontally sets a new hour anchor. Tab only projects it.
    pub fn anchor(&self, w: &Window) -> Slot {
        let key = w.picked().key;
        let day = match w.view {
            Hour => return key,
            Week => self.peak(WeekDays, key),
            Month => self.peak(Day, key),
            Day | WeekDays => key,
        };
        self.peak(Hour, day)
    }
    pub fn open(&self, view: CostView, around: Slot, keep: bool, zone: Zone) -> Window {
        self.at(around.window(view, self.start), Some(around), keep, zone)
    }
    // Page keys already name a window. In particular, the first of a
    // quarter may itself belong to the preceding quarter's final week.
    pub fn page(&self, key: WindowKey, zone: Zone) -> Window {
        self.at(key, None, false, zone)
    }
    fn at(&self, key: WindowKey, around: Option<Slot>, keep: bool, zone: Zone) -> Window {
        let WindowKey { view, first } = key;
        let data = self.totals(view);
        let current = self.now.bucket(view, self.start);
        let mut rows: Vec<_> = first
            .slots(view, self.start)
            .into_iter()
            .map(|key| Bucket {
                key,
                date: key.date(),
                value: data.amounts.get(&key).copied().unwrap_or_default(),
                current: key == current,
                future: key > current,
                clock: Clock::Ordinary,
            })
            .collect();
        if view == Hour {
            wall_hours(first, &mut rows, zone);
        }
        let mut selected = 0;
        for i in 1..rows.len() {
            if rows[i].value > rows[selected].value {
                selected = i;
            }
        }
        if keep || rows[selected].value == 0. {
            if let Some(slot) = around {
                let wanted = slot.bucket(view, self.start);
                selected = rows.iter().position(|b| b.key == wanted).unwrap_or(0);
            }
        }
        Window { view, key, rows, step: data.step, selected }
    }
}

// Project all possible UTC ledger boundaries for just this date. Counts
// describe the clock, independently of whether one or both folds had work.
// Non-integral UTC offsets retain the actual minute of the ledger boundary.
fn wall_hours(first: Slot, rows: &mut [Bucket], zone: Zone) {
    let mut hits = [0; 24];
    for h in -15..=38 {
        let Ok(hour) = u64::try_from(first.day * 24 + h) else { continue };
        let Some(local) = zone(hour * 3600) else { continue };
        if Slot::local(local).day != first.day {
            continue;
        }
        let i = local.hour as usize;
        hits[i] += 1;
        rows[i].date.min = local.min;
    }
    for (b, count) in rows.iter_mut().zip(hits) {
        b.clock = match count {
            0 => Clock::Skipped,
            1 => Clock::Ordinary,
            _ => Clock::Twice,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesimon_core::usage::utc_of;
    fn utc(s: u64) -> Option<LocalTime> {
        Some(utc_of(s))
    }
    fn stamp(y: i64, m: u32, d: u32) -> Slot {
        Slot { day: days_from_civil(y, m, d), hour: 0 }
    }
    fn history(hours: impl Iterator<Item = u64>, zone: Zone, start: Weekday) -> History {
        let data: Vec<_> =
            hours.map(|hour| CostHour { hour, usd: 1., tokens: 10, unpriced: 0 }).collect();
        History::new(&data, false, zone, start, data[0].hour * 3600).unwrap()
    }
    #[test]
    fn calendar_edges_and_whole_weeks() {
        for year in [1900, 1969, 1970, 2000, 2024, 2025] {
            let feb = stamp(year, 2, 1);
            let days = feb.slots(Day, Weekday::Sunday);
            assert_eq!(days.len(), if matches!(year, 2000 | 2024) { 29 } else { 28 });
            assert_eq!(days.last().unwrap().plus_days(1), stamp(year, 3, 1));
            assert_eq!(feb.date().year as i64 + 1900, year);
        }
        for start in Weekday::ALL {
            let h = history(499078..509078, utc, start);
            for (&view, windows) in &h.windows {
                let mut sum = 0.;
                let mut previous = None;
                for &first in windows {
                    if let Some(prev) = previous {
                        assert_eq!(h.adjacent(&prev, false), Some(first));
                    }
                    let w = h.page(first, utc);
                    assert_eq!(
                        w.rows.len(),
                        match view {
                            Hour => 24,
                            WeekDays => 7,
                            Month => 12,
                            Day => {
                                assert!((28..=31).contains(&w.rows.len()));
                                w.rows.len()
                            }
                            Week => {
                                assert!((12..=14).contains(&w.rows.len()));
                                w.rows.len()
                            }
                        }
                    );
                    for b in &w.rows {
                        if view == Week {
                            assert_eq!(b.date.wday, start.wday());
                        }
                        assert_eq!(b.key.window(view, start), first);
                        sum += b.value;
                    }
                    previous = Some(w);
                }
                assert_eq!(sum, 10000.);
            }
        }
        let sun = Weekday::Sunday;
        assert_eq!(stamp(2027, 1, 1).window(Week, sun).first, stamp(2026, 10, 1));
        let h = history([499078, 999078].into_iter(), utc, sun);
        let first = h.open(Hour, h.now, false, utc);
        assert_eq!(h.windows[&Hour].len(), 2);
        assert_eq!(h.anchor(&first), h.now);
        assert_eq!(h.adjacent(&first, true), None);
        assert_eq!(
            h.adjacent(&first, false),
            Some(Slot::local(utc_of(999078 * 3600)).window(Hour, sun))
        );
    }

    #[test]
    fn repeated_and_skipped_local_hours_and_fractional_zones() {
        const FALL: u64 = 498023;
        let fall: Zone = |s| Some(utc_of(s + if s / 3600 < FALL { 10800 } else { 7200 }));
        for end in [FALL - 1, FALL] {
            let h = history(FALL - 1..=end, fall, Weekday::Sunday);
            let w = h.open(Hour, h.now, false, fall);
            assert_eq!(w.rows.len(), 24);
            assert_eq!(w.rows[1].clock, Clock::Twice);
            assert_eq!(w.rows[1].value, (end + 2 - FALL) as f64);
            assert_eq!(w.step, if end == FALL { 0.8 } else { 0.5 });
        }
        let spring: Zone = |s| Some(utc_of(s + if s / 3600 <= FALL { 7200 } else { 10800 }));
        let h = history(FALL..=FALL + 1, spring, Weekday::Monday);
        let w = h.open(Hour, h.now, false, spring);
        assert_eq!(w.rows[2].clock, Clock::Skipped);
        assert_eq!(w.rows[2].value, 0.);
        assert_eq!(w.rows[3].value, 1.);
        let half: Zone = |s| Some(utc_of(s + 19800));
        let h = history(std::iter::once(FALL), half, Weekday::Monday);
        let w = h.open(Hour, h.now, false, half);
        assert_eq!(w.selected, 4);
        assert_eq!(w.picked().date.min, 30);
    }
}
