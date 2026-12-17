//! One immutable ticket reading. A local-hour anchor survives period changes.
pub(crate) use calendar::{Bucket, Clock, Window};
use calendar::{History, Slot};
use mesimon_core::{
    command::Response,
    cost::{tokens_word, usd_word, CostHour, TicketCost},
    keymap::{
        CostView::{self, *},
        Key,
    },
    snooze::{LocalTime, Weekday},
};
use std::sync::Arc;
use ulid::Ulid;
mod calendar;
pub(crate) mod period;

pub type Zone = fn(u64) -> Option<LocalTime>;
pub(crate) const MONTHS: [&str; 12] =
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
pub(crate) const WEEK: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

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
    history: Arc<History>,
    pub(crate) window: Window,
    anchor: Slot,
    parents: Vec<(CostView, Slot)>,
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
    pub fn navigate(&mut self, key: Key, zone: Zone) {
        if let Some(chart) = &mut self.chart {
            chart.navigate(key, zone);
        }
    }
}
impl Chart {
    fn new(
        total: TicketCost,
        hours: &[CostHour],
        zone: Zone,
        start: Weekday,
        now: u64,
    ) -> Option<Self> {
        let history = Arc::new(History::new(hours, total.unpriced > 0, zone, start, now)?);
        let window = history.open(Hour, history.now, false, zone);
        let anchor = window.picked().key;
        Some(Self { total, history, window, anchor, parents: vec![] })
    }

    pub fn has_parent(&self) -> bool {
        !self.parents.is_empty()
    }

    fn navigate(&mut self, key: Key, zone: Zone) {
        let w = &mut self.window;
        match key {
            Key::Left | Key::Char('h') | Key::Right | Key::Char('l') => {
                let previous = matches!(key, Key::Left | Key::Char('h'));
                let i = if previous {
                    w.selected.saturating_sub(1)
                } else {
                    (w.selected + 1).min(w.rows.len() - 1)
                };
                if w.selected != i {
                    w.selected = i;
                    self.anchor = self.history.anchor(w);
                }
            }
            Key::Up | Key::Char('k') | Key::Down | Key::Char('j') => {
                let previous = matches!(key, Key::Up | Key::Char('k'));
                if let Some(first) = self.history.adjacent(w, previous) {
                    *w = self.history.page(first, zone);
                    self.anchor = self.history.anchor(w);
                }
            }
            Key::Tab => {
                self.parents.clear();
                let next = match w.view {
                    Hour => Day,
                    Day | WeekDays => Week,
                    Week => Month,
                    Month => Hour,
                };
                *w = self.history.open(next, self.anchor, true, zone);
            }
            Key::Enter => {
                let child = match w.view {
                    Hour => return,
                    Day | WeekDays => Hour,
                    Week => WeekDays,
                    Month => Day,
                };
                self.parents.push((w.view, self.anchor));
                *w = self.history.open(child, w.picked().key, false, zone);
                self.anchor = self.history.anchor(w);
            }
            Key::Esc => {
                if let Some((parent, anchor)) = self.parents.pop() {
                    self.anchor = anchor;
                    *w = self.history.open(parent, anchor, true, zone);
                }
            }
            _ => {}
        }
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
    pub fn amount(&self, value: f64) -> String {
        if self.total.unpriced > 0 {
            format!("{} tokens", tokens_word(value as u64))
        } else if value == 0. {
            "$0.00".into()
        } else {
            usd_word(value)
        }
    }

    pub fn jump_hint(&self) -> Option<(char, String)> {
        let w = &self.window;
        let (key, action, next) = if let Some(p) = self.history.adjacent(w, true) {
            ('k', "last", p)
        } else {
            ('j', "next", self.history.adjacent(w, false)?)
        };
        let d = next.first.date();
        let when = match w.view {
            Hour => weekday_date(d),
            Day => month_year(d),
            Week => quarter(d),
            WeekDays => date(d, false),
            Month => (d.year + 1900).to_string(),
        };
        Some((key, format!("{action} usage ∙ {when}")))
    }
}
fn quarter(d: LocalTime) -> String {
    format!("{}-{} {}", MONTHS[d.mon as usize], MONTHS[d.mon as usize + 2], d.year + 1900)
}
fn month_year(d: LocalTime) -> String {
    format!("{} {}", MONTHS[d.mon as usize], d.year + 1900)
}
fn weekday_date(d: LocalTime) -> String {
    format!("{} {}", WEEK[d.wday as usize], date(d, false))
}

impl Bucket {
    fn week_range(&self, with_year: bool) -> String {
        let end = self.key.plus_days(6).date();
        let cross = self.date.year != end.year;
        let first = if self.date.mon == end.mon {
            format!("{:02}", self.date.mday)
        } else {
            date(self.date, cross)
        };
        format!("{first}-{}", date(end, with_year || cross))
    }
}
impl Window {
    pub fn title(&self) -> (&'static str, String) {
        let d = self.key.first.date();
        let (name, mut title) = match self.view {
            Hour => ("Hour", weekday_date(d)),
            Day => ("Day", month_year(d)),
            WeekDays => ("Day", self.rows[0].week_range(true)),
            Week => {
                let start = self.rows[0].date.wday as usize;
                ("Week", format!("{} ∙ {}-{}", quarter(d), WEEK[start], WEEK[(start + 6) % 7]))
            }
            Month => ("Month", (d.year + 1900).to_string()),
        };
        if self.rows.iter().any(|b| b.current) {
            title.push_str(" ∙ * so far");
        }
        (name, title)
    }
    pub fn label(&self) -> String {
        let b = self.picked();
        let d = b.date;
        let mut text = match self.view {
            Hour => format!("{} {:02}:{:02}", date(d, false), d.hour, d.min),
            Day | WeekDays => date(d, false),
            Week => b.week_range(false),
            Month => month_year(d),
        };
        if b.clock == Clock::Twice {
            text.push_str(" ∙ twice");
        }
        if b.current {
            text.push_str(" *");
        }
        text
    }
}
#[cfg(test)]
mod tests;
