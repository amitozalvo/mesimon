//! Ring. Only the cells written by Brush may carry chart ink or lower blocks.
use super::{bold, Marks};
use crate::{
    app::App,
    cost::{Chart, Window, MONTHS, WEEK},
    glyphs::Register,
    theme::{mix, BarWeight, Flavor, Ground, Profile, Theme},
};
use mesimon_core::keymap::CostView::*;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
};

pub(crate) struct Paint {
    pub stops: Vec<Color>,
    pub wash: Color,
    hair: Color,
    ladder: bool,
}
impl Paint {
    pub(crate) fn new(t: &Theme) -> Self {
        let g = t.bg.unwrap_or_default();
        let ink = &t.rest;
        let rgb = t.profile == Profile::TrueColor;
        let stops = if t.paints_tags() {
            let (black, white) = (Color::Rgb(0, 0, 0), Color::Rgb(255, 255, 255));
            let (base, tip) =
                if t.flavor.ground() == Ground::Dark { (black, white) } else { (white, black) };
            // Smallest whole-percent increase needed on lower contrast
            // papers, measured on both surfaces in the palette sweep.
            let foot = match t.flavor {
                Flavor::Nord => 0.48,
                Flavor::Gruvbox => 0.44,
                Flavor::Blue | Flavor::Mocha => 0.40,
                Flavor::Tokyo => 0.39,
                Flavor::GruvboxLight => 0.38,
                Flavor::Rose | Flavor::Ice | Flavor::Latte => 0.37,
                _ => 0.36,
            };
            vec![
                mix(t.pip(6), base, foot),
                mix(t.pip(6), base, 0.56),
                mix(t.pip(7), base, 0.78),
                mix(t.pip(7), base, 0.95),
                mix(t.pip(8), tip, 0.95),
                mix(t.pip(9), tip, 0.84),
                mix(t.pip(0), tip, 0.61),
                mix(t.pip(0), tip, 0.28),
            ]
        } else {
            Self::tone(t)
        };
        let wash = if rgb { mix(stops[2], g, 0.095) } else { g };
        Self {
            stops,
            wash,
            hair: if rgb { mix(ink.dim1, g, 0.27) } else { ink.dim3 },
            ladder: matches!(t.profile, Profile::Mono | Profile::Ansi8),
        }
    }
    fn tone(t: &Theme) -> Vec<Color> {
        let ink = &t.rest;
        let mut steps = vec![ink.dim3, ink.dim2, ink.dim1, ink.base];
        if let (Profile::TrueColor, Some(bg)) = (t.profile, t.bg) {
            steps.insert(0, mix(ink.dim3, bg, 0.68));
        } else {
            steps.retain(|&x| x != Color::Reset && Some(x) != t.bg);
            steps.dedup();
            if steps.is_empty() {
                steps.push(Color::Reset);
            }
        }
        steps
    }
    pub(crate) fn sample(&self, t: f64) -> Color {
        let f = t.clamp(0., 1.) * (self.stops.len() - 1) as f64;
        let i = f as usize;
        mix(self.stops[(i + 1).min(self.stops.len() - 1)], self.stops[i], (f - i as f64) as f32)
    }
}

struct Brush<'a> {
    buf: &'a mut Buffer,
    bounds: Rect,
    marks: &'a mut Marks,
    palette: Paint,
    theme: &'a Theme,
}
impl Brush<'_> {
    fn put(&mut self, x: u16, y: u16, ch: char, fg: Color, bg: Color) {
        debug_assert!(self.bounds.contains((x, y).into()));
        self.buf[(x, y)].set_char(ch).set_fg(fg).set_bg(bg);
        self.marks.insert((x, y), ch);
    }
    fn mark(&mut self, x: u16, y: u16, ch: char, fg: Color) {
        self.put(x, y, ch, fg, self.buf[(x, y)].bg);
    }
    fn bar(&mut self, plot: Rect, x: u16, width: u16, height: u16, picked: bool) {
        let level = |z: u16| {
            0.74 * (z as f64 / (8 * plot.height) as f64).powf(0.76)
                + 0.26 * z as f64 / height as f64
        };
        let ground = self.theme.bg.unwrap_or_default();
        for r in 0..height.div_ceil(8) {
            let y = plot.bottom() - 1 - r;
            let cap = (height - 8 * r).min(8);
            let z = 8 * r + cap;
            let ink = self.palette.sample(level(z));
            let (ch, fg, bg) = if self.palette.ladder {
                let weight = if picked {
                    BarWeight::Cursor
                } else if level(z) < 0.33 {
                    BarWeight::Ghost
                } else if level(z) < 0.66 {
                    BarWeight::Dormant
                } else {
                    BarWeight::Live(Register::Grey)
                };
                (self.theme.bar(weight).0, ink, ground)
            } else if cap == 8 && self.theme.block_gaps {
                (' ', ground, ink)
            } else if cap == 8 && self.theme.profile == Profile::TrueColor {
                ('▄', self.palette.sample(level(z - 7)), self.palette.sample(level(z - 1)))
            } else {
                let bg = if picked { self.palette.wash } else { ground };
                (
                    char::from_u32(0x2580 + u32::from(cap))
                        .expect("a block element, U+2581 to U+2588"),
                    ink,
                    bg,
                )
            };
            for xx in x..x + width {
                self.put(xx, y, ch, fg, bg);
            }
        }
    }
    // Neutral text replaces any guide or wash beneath it, including its
    // entry in the cell-level exception map.
    fn text(&mut self, x: u16, y: u16, text: &str, style: Style) {
        for xx in x..x + text.chars().count() as u16 {
            self.marks.remove(&(xx, y));
        }
        self.buf.set_string(x, y, text, style.bg(self.theme.bg.unwrap_or_default()));
    }
}

fn positions(n: u16, span: u16) -> (u16, u16, u16) {
    let pitch = (span + 1) / n;
    let width = (pitch - ((pitch * 24 + 50) / 100).max(1)).max(1);
    let margin = (span - ((n - 1) * pitch + width)) / 2;
    (margin, pitch, width)
}
fn tick(v: f64) -> String {
    for (power, suffix) in [(1e9, "B"), (1e6, "M"), (1e3, "k"), (1., "")] {
        if v >= power && v < 1000. * power {
            return format!("{}{suffix}", (v / power * 100.).round() / 100.);
        }
    }
    let text = format!("{}", (v * 1e6).round() / 1e6);
    if text.len() <= 6 && text != "0" {
        text
    } else {
        format!("{v:.0e}")
    }
}

fn axis_tick(value: f64, tokens: bool) -> String {
    if value == 0. {
        return if tokens { "0" } else { "$0" }.into();
    }
    if tokens {
        return tick(value);
    }
    // usd_word's six-cell upper bound fits even when e.g. $0.0005 does not.
    if value < 0.005 {
        return mesimon_core::cost::usd_word(value);
    }
    let text = format!("${}", tick(value));
    if text.len() <= 6 {
        text
    } else {
        format!("${value:.0e}")
    }
}

pub(in crate::ui) fn draw(buf: &mut Buffer, app: &App, c: &Chart, bounds: Rect) {
    let s = &c.window;
    let theme = &app.theme;
    let ink = &theme.rest;
    let mut brush = Brush {
        buf,
        bounds,
        marks: &mut app.cost_plot.borrow_mut(),
        theme,
        palette: Paint::new(theme),
    };
    let plot = Rect::new(bounds.x, bounds.y + 1, bounds.width, bounds.height - 3);
    let ascii = brush.palette.ladder;
    let focus = brush.palette.sample(1.);
    let base = plot.bottom() - 1;
    let axis = plot.x - 2;
    let tokens = c.total.unpriced > 0;
    if tokens {
        brush.buf.set_string(axis - 5, bounds.y, "tokens", ink.dim2);
    }
    for j in 0..=3 {
        let sub = ((4 * plot.height * j + 1) / 3).min(4 * plot.height - 1);
        let y = base - sub / 4;
        let value = s.step * f64::from(j);
        let label = axis_tick(value, tokens);
        // Identical sub-cent bounds belong on the highest such guide only.
        if j == 3 || axis_tick(value + s.step, tokens) != label {
            brush.buf.set_string(axis - label.len() as u16, y, label, ink.dim2);
        }
        if j > 0 {
            let dot = if ascii { '.' } else { ['⡀', '⠄', '⠂', '⠁'][(sub % 4) as usize] };
            for x in (plot.x..plot.right()).step_by(2) {
                brush.mark(x, y, dot, brush.palette.hair);
            }
        }
    }
    let (margin, pitch, width) = positions(s.rows.len() as u16, plot.width);
    let left = |i: usize| plot.x + margin + i as u16 * pitch;
    let middle = |i: usize| left(i) + width / 2;
    let height = |v: f64| {
        if v > 0. {
            ((v / (3. * s.step) * f64::from(8 * plot.height)).round_ties_even() as u16)
                .clamp(1, 8 * plot.height)
        } else {
            0
        }
    };
    for (i, b) in s.rows.iter().enumerate() {
        let x = left(i);
        let picked = i == s.selected;
        if picked && theme.profile == Profile::TrueColor {
            for y in plot.y..plot.bottom() {
                for xx in x..x + width {
                    let cell = &brush.buf[(xx, y)];
                    brush.put(
                        xx,
                        y,
                        cell.symbol().chars().next().expect("a drawn cell holds a symbol"),
                        cell.fg,
                        brush.palette.wash,
                    );
                }
            }
        }
        brush.bar(plot, x, width, height(b.value), picked);
    }
    let mid = middle(s.selected);
    let val = s.picked().value;
    if val > 0. {
        let amount = c.amount(val);
        let label = amount.trim_end_matches(" tokens");
        let w = label.len() as u16;
        let y = base - height(val).div_ceil(8);
        let x = mid.saturating_sub(w / 2).clamp(plot.x, plot.right().saturating_sub(w).max(plot.x));
        // Test actual bar geometry, including the solid-background workaround.
        let collision = s.rows.iter().enumerate().any(|(i, b)| {
            left(i) < x + w && left(i) + width > x && y + height(b.value).div_ceil(8) > base
        });
        if collision || w > plot.width {
            brush.mark(mid, y, if ascii { '^' } else { '⠶' }, focus);
        } else {
            for xx in [x - 1, x + w] {
                if plot.contains((xx, y).into())
                    && brush
                        .marks
                        .get(&(xx, y))
                        .is_some_and(|ch| matches!(ch, '⡀' | '⠄' | '⠂' | '⠁' | '.'))
                {
                    brush.text(xx, y, " ", Style::default().fg(ink.dim2));
                }
            }
            brush.text(x, y, label, bold(ink.base));
        }
    } else if s.rows.iter().all(|b| b.value == 0.) {
        let y = plot.y + (plot.height - 2) / 2;
        let cx = plot.x + plot.width / 2;
        let label = if s.view == Hour && s.rows.iter().any(|b| b.current) {
            "no usage today"
        } else {
            "no recorded usage"
        };
        for yy in [y, y + 1] {
            brush.text(cx - 15, yy, &" ".repeat(30), Style::default().fg(ink.dim2));
        }
        brush.text(cx - label.len() as u16 / 2, y, label, bold(ink.base));
        if let Some((key, action)) = c.jump_hint() {
            let x = cx - (action.chars().count() as u16 + 3) / 2;
            brush.text(x, y + 1, &format!("{key}  {action}"), Style::default().fg(ink.dim1));
            brush.text(x, y + 1, &key.to_string(), bold(ink.base));
        }
    }
    labels(&mut brush, s, plot, pitch, width, middle);
}

fn labels(
    brush: &mut Brush<'_>,
    s: &Window,
    plot: Rect,
    pitch: u16,
    width: u16,
    mid: impl Fn(usize) -> u16,
) {
    let ink = &brush.theme.rest;
    let n = s.rows.len();
    let y = plot.bottom();
    let current = s.rows.iter().position(|b| b.current);
    // Reserve the selection, then the running period, then regular ticks.
    let mut occupied = vec![false; plot.width as usize + 4];
    let mut tick = |i: usize| {
        let b = &s.rows[i];
        let d = b.date;
        let mut label = match s.view {
            Hour => format!("{:02}", d.hour),
            Day | Week => format!("{:02}", d.mday),
            Month => MONTHS[d.mon as usize].to_owned(),
            WeekDays => WEEK[d.wday as usize].to_owned(),
        };
        if b.current && pitch > label.len() as u16 + 1 {
            label.push('*');
        }
        let len = label.len() as u16;
        let x = (mid(i) - len / 2).clamp(plot.x - 1, plot.right() + 1 - len);
        let start = (x + 2 - plot.x) as usize;
        let end = start + len as usize;
        if occupied[start - 1..=end].contains(&true) {
            return;
        }
        occupied[start..end].fill(true);
        let style = if i == s.selected {
            bold(ink.base)
        } else {
            Style::default().fg(if b.future {
                ink.dim3
            } else if b.value > 0. {
                ink.dim1
            } else {
                ink.dim2
            })
        };
        brush.buf.set_string(x, y, label, style);
    };
    tick(s.selected);
    if let Some(i) = current {
        tick(i);
    }
    let stride = match s.view {
        Hour => {
            if pitch >= 3 {
                1
            } else if pitch == 2 {
                3
            } else {
                6
            }
        }
        Day => {
            if pitch >= 2 {
                2
            } else {
                4
            }
        }
        Month if pitch < 4 => 3,
        _ => 1,
    };
    for i in (0..n).step_by(stride) {
        if s.view != Day || pitch >= 2 || i <= 24 {
            tick(i);
        }
    }
    tick(n - 1);
    match s.view {
        Week => {
            let mut i = 0;
            while i < n {
                let m = s.rows[i].date.mon;
                let count = s.rows[i..].iter().take_while(|b| b.date.mon == m).count();
                let x = (mid(i) + mid(i + count - 1)) / 2;
                brush.buf.set_string(x - 1, y + 1, MONTHS[m as usize], ink.dim2);
                i += count;
            }
        }
        WeekDays => {
            for (i, b) in s.rows.iter().enumerate() {
                let style =
                    if i == s.selected { bold(ink.base) } else { Style::default().fg(ink.dim2) };
                brush.buf.set_string(mid(i) - 1, y + 1, format!("{:02}", b.date.mday), style);
            }
        }
        Hour | Day | Month => {
            let cursor = width.min(4);
            let x = mid(s.selected) - cursor / 2;
            for xx in x..x + cursor {
                brush.mark(
                    xx,
                    y + 1,
                    if brush.palette.ladder { '^' } else { '⠉' },
                    brush.palette.sample(1.),
                );
            }
            if let Some(idx) = current {
                if pitch <= if s.view == Month { 4 } else { 3 } {
                    let star = if idx == s.selected { x + cursor } else { mid(idx) };
                    if star <= plot.right() {
                        brush.buf.set_string(star, y + 1, "*", ink.dim1);
                    }
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn equal_pitch_and_centered_at_every_width() {
        for span in 32..=83 {
            for n in 1..=span {
                let (m, p, w) = positions(n, span);
                assert!(p >= w && w > 0);
                assert!(m.abs_diff(span - m - (n - 1) * p - w) <= 1);
            }
        }
        let t = Theme::new(Flavor::Graphite, Profile::TrueColor);
        assert_eq!(Paint::tone(&t)[4], t.rest.base);
    }
}
