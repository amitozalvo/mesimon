//! Ring. Only the cells written by Brush may carry chart ink or lower blocks.
use super::{bold, Marks};
use crate::{
    app::App,
    cost::{date, Bucket, Chart, Series, MONTHS},
    glyphs::Register,
    theme::{mix, BarWeight, Flavor, Ground, Profile, Theme},
};
use mesimon_core::usage::utc_of;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
};

pub(crate) struct Paint {
    pub stops: Vec<Color>,
    pub wash: Color,
    hair: Color,
    shade: Color,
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
            shade: if rgb { mix(ink.dim1, g, 0.68) } else { ink.dim2 },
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
                (char::from_u32(0x2580 + u32::from(cap)).unwrap(), ink, bg)
            };
            for xx in x..x + width {
                self.put(xx, y, ch, fg, bg);
            }
        }
    }
    // One dot column per half cell, linear in elapsed hours even across folds.
    fn strip(&mut self, plot: Rect, s: &Series) {
        let Some(dots) = s.overview.get((plot.width - 32) as usize) else { return };
        let mark =
            ((s.rows[s.selected].key - s.rows[0].key) * u64::from(plot.width) / s.span) as usize;
        for (j, pair) in dots.chunks_exact(2).enumerate() {
            let bits = [64, 4, 2, 1][..pair[0] as usize].iter().sum::<u32>()
                + [128, 32, 16, 8][..pair[1] as usize].iter().sum::<u32>();
            if bits == 0 && j != mark {
                continue;
            }
            let ch = if self.palette.ladder {
                if j == mark {
                    '#'
                } else {
                    '.'
                }
            } else if bits == 0 {
                '⠤'
            } else {
                char::from_u32(0x2800 + bits).unwrap()
            };
            let ink = if j == mark { self.palette.sample(1.) } else { self.palette.shade };
            self.mark(plot.x + j as u16, plot.bottom() + 1, ch, ink);
        }
    }
}

fn positions(n: u16, span: u16) -> (u16, u16, u16) {
    let pitch = (span / n).min(if n <= 3 { 20 } else { 13 });
    let width = (pitch - (pitch * 24 + 50).div_euclid(100).max(1)).clamp(1, 10);
    ((span - ((n - 1) * pitch + width)) / 2, pitch, width)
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
fn caption(period: usize, b: &Bucket, n: usize) -> String {
    match period {
        0 if n < 5 => format!("{:02}:{:02}", b.date.hour, b.date.min),
        0 => format!("{:02}", b.date.hour),
        1 => format!("{:02}", b.date.mday),
        _ => {
            let end = utc_of((b.key + 6) * 86400);
            if b.date.mon == end.mon {
                format!("{:02}-{}", b.date.mday, date(end, false))
            } else {
                format!("{}-{}", date(b.date, false), date(end, false))
            }
        }
    }
}
pub(super) fn draw(buf: &mut Buffer, app: &App, c: &Chart, bounds: Rect) {
    let s = c.current();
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
    let y1 = plot.bottom() - 1;
    let above_bar = |eighths: u16| y1 - eighths.div_ceil(8);
    let axis = plot.x - 2;
    for j in 0..=3 {
        let sub = ((4 * plot.height * j + 1) / 3).min(4 * plot.height - 1);
        let y = y1 - sub / 4;
        let text = if j == 0 { "0".to_owned() } else { tick(s.step * f64::from(j)) };
        brush.buf.set_string(axis - text.len() as u16, y, text, ink.dim2);
        if j > 0 {
            let dot = if ascii { '.' } else { ['⡀', '⠄', '⠂', '⠁'][(sub % 4) as usize] };
            for x in (plot.x..plot.right()).step_by(2) {
                brush.mark(x, y, dot, brush.palette.hair);
            }
        }
    }
    let n = s.rows.len();
    let count = n.min(plot.width as usize);
    let start = s.selected.saturating_sub(count / 2).min(n - count);
    let visible = &s.rows[start..start + count];
    let dense = n > 12;
    let (margin, pitch, bw) = positions(count as u16, plot.width);
    let left = |i: usize| plot.x + margin + (i as u16) * pitch;
    let height = |b: &Bucket| {
        if b.value > 0. {
            ((b.value / (3. * s.step) * f64::from(8 * plot.height)).round_ties_even() as u16)
                .clamp(1, 8 * plot.height)
        } else {
            0
        }
    };
    let mut prev_day = None;
    let mut next_label = plot.x;
    for (i, b) in visible.iter().enumerate() {
        let x = left(i);
        let mid = x + bw / 2;
        let picked = i + start == s.selected;
        let h = height(b);
        if picked && n > 1 && theme.profile == Profile::TrueColor {
            for y in plot.y..plot.bottom() {
                for xx in x..x + bw {
                    let cell = &brush.buf[(xx, y)];
                    brush.put(
                        xx,
                        y,
                        cell.symbol().chars().next().unwrap(),
                        cell.fg,
                        brush.palette.wash,
                    );
                }
            }
        }
        if h > 0 {
            brush.bar(plot, x, bw, h, picked && n > 1);
        } else {
            let ch = match (ascii, b.gap > 1, dense) {
                (true, true, _) | (_, true, false) => '?',
                (true, false, _) => '-',
                (_, true, true) => '⠆',
                _ => '⠤',
            };
            brush.mark(mid, y1, ch, if picked && b.gap > 1 { ink.base } else { ink.dim2 });
        }
        if dense {
            if picked {
                // Keep a gap where possible. At the ceiling the marker uses
                // the same reserved row as a full-height bar's value.
                let y = above_bar(h).saturating_sub(1).max(bounds.y);
                brush.mark(mid, y, if ascii { '^' } else { '⠶' }, focus);
            }
            // Label the first visible active hour of each date, with room
            // reserved for the last. Day/week series use sparse short dates.
            let day = (b.date.year, b.date.mon, b.date.mday);
            if b.gap == 0 && prev_day != Some(day) {
                prev_day = Some(day);
                let at = x.min(plot.right() - 2);
                if at >= next_label && (i + 1 == count || at <= plot.right() - 6) {
                    brush.buf.set_string(at, y1 + 1, format!("{:02}", b.date.mday), ink.dim2);
                    next_label = at + 4;
                }
            }
        } else {
            let mut label = caption(c.period, b, n);
            if label.len() > pitch as usize && c.period == 2 {
                label = format!("{:02}", b.date.mday);
            }
            if s.running && i + 1 == n {
                label.push('*');
            }
            let at = mid - label.len() as u16 / 2;
            if at >= next_label || picked {
                brush.buf.set_string(
                    at,
                    y1 + 1,
                    &label,
                    if picked { bold(ink.base) } else { Style::default().fg(ink.dim2) },
                );
                next_label = at + label.len() as u16;
            }
            if picked {
                let w = bw.min(4);
                for xx in mid - w / 2..mid - w / 2 + w {
                    brush.mark(xx, y1 + 2, if ascii { '^' } else { '⠉' }, focus);
                }
            }
        }
    }
    if dense {
        let month = MONTHS[s.rows[s.selected].date.mon as usize];
        brush.buf.set_string(axis - 3, y1 + 1, month, ink.dim3);
        if c.period == 0 {
            let span = format!("{}h", tick(s.span as f64));
            brush.buf.set_string(axis - span.len() as u16, y1 + 2, span, ink.dim2);
            brush.strip(plot, s);
        }
    } else {
        // Fit a value only above clear space. Never cover a neighbouring
        // bar, even on the smallest surface or with billion-token labels.
        let mut next = plot.x;
        for (i, b) in visible.iter().enumerate() {
            let picked = i == s.selected;
            if b.value == 0. || (n > 3 && !picked) {
                continue;
            }
            let mut value = c.amount(b);
            if n > 3 {
                value = value.trim_end_matches(" tokens").into();
            }
            let w = value.len() as u16;
            if w > plot.width {
                continue;
            }
            let y = above_bar(height(b));
            let x = (left(i) + bw / 2).saturating_sub(w / 2).clamp(plot.x, plot.right() - w);
            if x < next
                || visible.iter().enumerate().any(|(j, other)| {
                    left(j) < x + w && left(j) + bw > x && y + height(other).div_ceil(8) > y1
                })
            {
                continue;
            }
            let style = if picked { bold(ink.base) } else { Style::default().fg(ink.dim1) };
            for xx in x..x + w {
                brush.marks.remove(&(xx, y));
            }
            brush.buf.set_string(x, y, value, style.bg(theme.bg.unwrap_or_default()));
            next = x + w + 1;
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
