//! Immutable ticket history, regrouped once per opening. Calendar arithmetic
//! uses the injected local clock. The hourly key stays UTC even through DST.
use mesimon_core::{
    command::Response,
    cost::{tokens_word, usd_word, CostHour, TicketCost},
    keymap::Key,
    snooze::{LocalTime, Weekday},
    usage::utc_of,
};
use ulid::Ulid;

pub type Zone = fn(u64) -> Option<LocalTime>;
pub(crate) const MONTHS: [&str; 12] =
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEK: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

#[derive(Clone, Debug, PartialEq)]
pub struct Dialog {
    pub ticket: Ulid,
    pub opening: u64,
    pub message: String,
    pub chart: Option<Chart>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    pub total: TicketCost,
    pub period: usize,
    pub series: [Series; 3],
}
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub rows: Vec<Bucket>,
    pub selected: usize,
    pub subtitle: String,
    pub active: usize,
    pub step: f64,
    pub running: bool,
    pub span: u64,
    // Maximum per dot column for each possible plot width.
    pub overview: Vec<Vec<u8>>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Bucket {
    pub key: u64,
    pub date: LocalTime,
    pub gap: u64,
    pub value: f64,
    pub unpriced: u64,
    pub label: String,
}
fn day(seconds: u64, local: LocalTime) -> u64 {
    // Local midnight can put us one calendar day either side of UTC.
    let diff = (local.wday - utc_of(seconds).wday + 3).rem_euclid(7) - 3;
    (seconds / 86400).saturating_add_signed(i64::from(diff))
}
fn keys(sec: u64, local: LocalTime, start: Weekday) -> [u64; 3] {
    let d = day(sec, local);
    [sec / 3600, d, d.saturating_sub((local.wday - start.wday()).rem_euclid(7) as u64)]
}
pub(crate) fn date(d: LocalTime, year: bool) -> String {
    let mut text = format!("{:02} {}", d.mday, MONTHS[d.mon as usize]);
    if year {
        text.push_str(&format!(" {}", d.year + 1900));
    }
    text
}
// Three equal intervals. Choose the first decimal step covering the peak.
fn axis(peak: f64) -> f64 {
    if peak <= 0. {
        return 1.;
    }
    let unit = 10f64.powf((peak / 3.).log10().floor());
    [1., 2., 3., 5., 8., 10.]
        .into_iter()
        .map(|n| n * unit)
        .find(|n| n * 3. >= peak - peak * 1e-12)
        .unwrap_or(10. * unit)
}
impl Dialog {
    pub fn loading(ticket: Ulid, opening: u64) -> Self {
        Self { ticket, opening, message: "loading".into(), chart: None }
    }
    pub fn loading_now(&self) -> bool {
        self.chart.is_none() && self.message == "loading"
    }
    pub fn len(&self) -> usize {
        self.chart.as_ref().map_or(0, |c| c.current().rows.len())
    }
    pub fn receive(
        &mut self,
        answer: Response,
        host: Option<String>,
        zone: Zone,
        start: Weekday,
        now: u64,
    ) {
        self.message = "cost history unavailable".into();
        let Response::CostHistory { ticket, total, hours } = answer else { return };
        if self.ticket != ticket {
            return;
        }
        if total.is_none() {
            if let Some(host) = host {
                self.message =
                    format!("cost history on {}", mesimon_core::text::scrub_cells(&host, false));
                return;
            }
        }
        if hours.is_empty() {
            self.message = "nothing counted yet".into();
            return;
        }
        if let Some(total) = total {
            self.chart = Chart::new(total, &hours, zone, start, now);
        }
    }
    pub fn navigate(&mut self, key: Key) {
        let Some(c) = &mut self.chart else { return };
        if key == Key::Tab {
            c.period = (c.period + 1) % 3;
            return;
        }
        let s = &mut c.series[c.period];
        let back = matches!(key, Key::Char('k') | Key::Up | Key::Left);
        s.selected = if back {
            s.selected.saturating_sub(1)
        } else {
            (s.selected + 1).min(s.rows.len() - 1)
        };
    }
}
impl Chart {
    pub fn current(&self) -> &Series {
        &self.series[self.period]
    }
    pub fn summary(&self) -> String {
        let t = &self.total;
        if t.unpriced == t.tokens {
            format!("unpriced   {} tokens", tokens_word(t.tokens))
        } else if t.unpriced > 0 {
            format!("{} + {} tokens unpriced", usd_word(t.usd), tokens_word(t.unpriced))
        } else {
            format!("{}   {} tokens", usd_word(t.usd), tokens_word(t.tokens))
        }
    }
    pub fn amount(&self, b: &Bucket) -> String {
        if b.value == 0. {
            "no recorded usage".into()
        } else if self.total.unpriced > 0 {
            format!("{} tokens", tokens_word(b.value as u64))
        } else {
            usd_word(b.value)
        }
    }
    pub fn new(
        total: TicketCost,
        hours: &[CostHour],
        zone: Zone,
        start: Weekday,
        now: u64,
    ) -> Option<Self> {
        let mut groups: [Vec<Bucket>; 3] = Default::default();
        let tokens = total.unpriced > 0;
        for h in hours {
            let sec = h.hour.checked_mul(3600)?;
            let local = zone(sec)?;
            for (p, key) in keys(sec, local, start).into_iter().enumerate() {
                let group = &mut groups[p];
                if group.last().is_none_or(|b| b.key != key) {
                    let date = if p == 0 { local } else { utc_of(key * 86400) };
                    group.push(Bucket {
                        key,
                        date,
                        gap: 0,
                        value: 0.,
                        unpriced: 0,
                        label: String::new(),
                    });
                }
                group.last_mut()?.unpriced += h.unpriced;
                group.last_mut()?.value += if tokens { h.tokens as f64 } else { h.usd };
            }
        }
        let current = keys(now, zone(now)?, start);
        let mut series = Vec::new();
        for (p, group) in groups.into_iter().enumerate() {
            let first = group.first()?.date;
            let last = group.last()?.date;
            let stride = if p == 2 { 7 } else { 1 };
            let span = (group.last()?.key - group[0].key) / stride + 1;
            let active = group.len();
            let running = group.last()?.key == current[p];
            let cross = first.year != last.year;
            let mut subtitle = if cross {
                format!("{} - {}", date(first, true), date(last, true))
            } else if first.mon != last.mon {
                format!("{} - {}", date(first, false), date(last, true))
            } else if p == 0 && first.mday == last.mday {
                date(first, true)
            } else if p == 0 {
                format!("{:02}-{}", first.mday, date(last, false))
            } else {
                format!("{} {}", MONTHS[first.mon as usize], first.year + 1900)
            };
            if p == 2 {
                let w = start.wday() as usize;
                subtitle.push_str(&format!(" ∙ {}-{}", WEEK[w], WEEK[(w + 6) % 7]));
            }
            let mut rows = Vec::new();
            let mut next = group[0].key;
            for b in group {
                let mut missing = b.key.checked_sub(next)? / stride;
                while missing > 0 {
                    let gap = if missing >= 3 { missing } else { 1 };
                    let date = if p == 0 { zone(next * 3600)? } else { utc_of(next * 86400) };
                    rows.push(Bucket {
                        key: next,
                        date,
                        gap,
                        value: 0.,
                        unpriced: 0,
                        label: String::new(),
                    });
                    next += gap * stride;
                    missing -= gap;
                }
                next = b.key + stride;
                rows.push(b);
            }
            let mut peak: f64 = 0.;
            for i in 0..rows.len() {
                let b = &rows[i];
                peak = peak.max(b.value);
                let mut label = date(b.date, cross);
                if p == 0 {
                    label.push_str(&format!(" {:02}:{:02}", b.date.hour, b.date.min));
                    if [i.wrapping_sub(1), i + 1]
                        .iter()
                        .any(|&j| rows.get(j).is_some_and(|other| other.date == b.date))
                    {
                        let offset = (day(b.key * 3600, b.date) as i64 * 1440
                            + i64::from(b.date.hour * 60 + b.date.min))
                            - b.key as i64 * 60;
                        label.push_str(&format!(
                            " {:+03}:{:02}",
                            offset / 60,
                            offset.unsigned_abs() % 60
                        ));
                    }
                }
                if p == 2 {
                    label = format!("Week of {label}");
                }
                if b.gap > 1 {
                    label.push_str(&format!(
                        "  + {} quiet {}",
                        b.gap,
                        ["hours", "days", "weeks"][p]
                    ));
                }
                rows[i].label = label;
            }
            let step = axis(peak);
            let selected = if rows.len() > 12 || p == 2 || (tokens && total.unpriced < total.tokens)
            {
                rows.len() - 1
            } else {
                rows.iter().position(|b| b.value == peak)?
            };
            let overview = if p == 0 && rows.len() > 12 {
                (32..=83)
                    .map(|w| {
                        let mut dots = vec![0; w * 2];
                        for b in rows.iter().filter(|b| b.value > 0.) {
                            let j = ((b.key - rows[0].key) * (w * 2) as u64 / span) as usize;
                            dots[j] =
                                dots[j].max((b.value / (3. * step) * 4.).round().max(1.) as u8);
                        }
                        dots
                    })
                    .collect()
            } else {
                Vec::new()
            };
            series.push(Series { rows, span, active, step, running, subtitle, selected, overview });
        }
        let mut period = if series[0].span <= 12 {
            0
        } else if series[1].span <= 12 {
            1
        } else {
            2
        };
        if period < 2
            && (series[period].active as u64) * 3 < series[period].span
            && series[period + 1].active >= 2
        {
            period += 1;
        }
        Some(Self { total, period, series: series.try_into().ok()? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn history(hours: impl IntoIterator<Item = u64>, zone: Zone, start: Weekday) -> Chart {
        let hours: Vec<_> = hours
            .into_iter()
            .map(|hour| CostHour { hour, usd: 1., tokens: 7, unpriced: 0 })
            .collect();
        let total = TicketCost {
            tokens: hours.len() as u64 * 7,
            usd: hours.len() as f64,
            ..Default::default()
        };
        let c = Chart::new(total, &hours, zone, start, hours.last().unwrap().hour * 3600).unwrap();
        for s in &c.series {
            assert_eq!(s.rows.iter().map(|b| b.value).sum::<f64>(), c.total.usd);
            assert!(s.running);
        }
        c
    }
    fn utc(s: u64) -> Option<LocalTime> {
        Some(utc_of(s))
    }
    #[test]
    fn default_period_gaps_and_calendar_edges() {
        use Weekday::*;
        let day = 24 * 20000;
        for (n, p) in [(12, 0), (13, 1), (12 * 24, 1), (12 * 24 + 1, 2)] {
            assert_eq!(history(day..day + n, utc, Sunday).period, p);
        }
        let c = history([day + 22, day + 31], utc, Monday);
        assert_eq!(c.period, 1);
        assert_eq!(c.series[0].rows[1].gap, 8);
        assert_eq!(history([day, day + 9], utc, Saturday).period, 0);
        let c = history([day, day + 3, day + 7, day + 500000], utc, Saturday);
        assert_eq!(c.series[0].rows.len(), 8);
        assert!(c.series[1].subtitle.contains("2024 - "));
        for start in Weekday::ALL {
            let c = history(day..day + 10000, utc, start);
            assert!(c.series[2].rows.iter().all(|b| b.date.wday == start.wday()));
            assert_eq!(c.series[0].overview[51].len(), 166);
        }
    }
    #[test]
    fn repeated_and_skipped_local_hours_and_fractional_zones() {
        // Jerusalem 2026: UTC+3 to UTC+2 at 23 UTC, and the reverse at midnight.
        const FALL: u64 = 498023;
        let c = history(
            [FALL - 1, FALL],
            |s| Some(utc_of(s + if s / 3600 < FALL { 10800 } else { 7200 })),
            Weekday::Sunday,
        );
        assert!(c.series[0].rows[0].label.ends_with("01:00 +03:00"));
        assert!(c.series[0].rows[1].label.ends_with("01:00 +02:00"));
        let c = history(
            [FALL, FALL + 1],
            |s| Some(utc_of(s + if s / 3600 <= FALL { 7200 } else { 10800 })),
            Weekday::Sunday,
        );
        assert_eq!(c.series[0].rows[1].date.hour, 3);
        let c = history([FALL], |s| Some(utc_of(s + 19800)), Weekday::Sunday);
        assert!(c.current().rows[0].label.ends_with("04:30"));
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
}
