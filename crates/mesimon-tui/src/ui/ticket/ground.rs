//! The ticket page's live terminal surface. All coordinates include the left
//! page margin so the tide meets the conversation's right edge.
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier},
    text::Line,
};

use crate::{
    live::{contrast, fixed_rgb},
    prefs::{AgentScreen, Prefs},
    theme::{Flavor, Ground, Profile, Theme},
};

pub(super) fn has_tide(theme: &Theme, prefs: &Prefs) -> bool {
    prefs.screen.style == AgentScreen::Shoreline
        && matches!(theme.profile, Profile::TrueColor | Profile::Ansi256)
}

/// The even ground at the selected depth, before the edge ramp.
pub(super) fn deep_colour(theme: &Theme, prefs: &Prefs) -> Option<Color> {
    if prefs.screen.style == AgentScreen::None {
        return None;
    }
    let page = theme.bg.unwrap_or(Color::Reset);
    Some(match theme.profile {
        Profile::TrueColor => {
            let black = Color::Rgb(0, 0, 0);
            let target = match theme.flavor.ground() {
                Ground::Light => mix(theme.selected_bg?, black, 0.94),
                Ground::Dark if theme.flavor == Flavor::Void => Color::Rgb(24, 24, 27),
                Ground::Dark => mix(page, black, 0.3),
            };
            mix(target, page, f64::from(prefs.screen.depth) / 100.0)
        }
        Profile::Ansi256 => Color::Indexed(match theme.flavor {
            Flavor::Amber => 16,
            Flavor::Green | Flavor::Rose | Flavor::Ice | Flavor::Void => 232,
            Flavor::Graphite | Flavor::Mocha | Flavor::Tokyo => 233,
            Flavor::Blue | Flavor::Gruvbox => 234,
            Flavor::Nord => 235,
            Flavor::Latte => 254,
            Flavor::Chalk | Flavor::Solarized | Flavor::GruvboxLight => 255,
        }),
        Profile::Ansi16 | Profile::Ansi8 | Profile::Mono => return None,
    })
}

pub(super) struct ScreenGround {
    area: Rect, // includes the seam and, for Shoreline, the right edge
    page: Color,
    deep: Color,
    reach: u8,
    tide: bool,
    fade_rows: u16,
    // Only spans whose ink was already mixed or promoted differently on
    // None need a separate reference. Other cells carry their own page ink.
    page_inks: Vec<Vec<Option<Color>>>,
}

impl ScreenGround {
    pub(super) fn new(
        theme: &Theme,
        prefs: &Prefs,
        deep: Option<Color>,
        area: Rect,
        fade_rows: u16,
    ) -> Option<Self> {
        let page = theme.bg.unwrap_or(Color::Reset);
        let deep = deep?;
        Some(Self {
            area,
            page,
            deep,
            reach: if theme.profile == Profile::TrueColor { prefs.screen.reach } else { 0 },
            tide: has_tide(theme, prefs),
            fade_rows,
            page_inks: Vec::new(),
        })
    }

    fn width(&self) -> u16 {
        self.area.width - u16::from(self.tide)
    }

    // x is measured from the left, row zero is the first row under the seam.
    fn shade(&self, x: u16, row: u16) -> Color {
        if self.reach == 0 {
            return self.deep;
        }
        let ramp = |n, reach| smooth((f64::from(n) / f64::from(reach + 1)).min(1.0));
        let reach = u16::from(self.reach);
        let share = ramp(row + 1, reach) * ramp(self.width() - x, 2 * reach);
        mix(self.deep, self.page, share)
    }

    /// As in the prototype, every run in a fading row has the same ink,
    /// mixed toward the average of the grounds it crosses.
    pub(super) fn fade_ground(&self, row: u16) -> FadeGround {
        let Color::Rgb(r, g, b) = self.deep else {
            return FadeGround::Flat(Some(self.deep));
        };
        if self.reach == 0 {
            return FadeGround::Mean([r, g, b].map(f64::from));
        }
        let mut sum = [0u32; 3];
        for x in 0..self.width() {
            if let Color::Rgb(r, g, b) = self.shade(x, row) {
                for (v, c) in sum.iter_mut().zip([r, g, b]) {
                    *v += u32::from(c);
                }
            }
        }
        FadeGround::Mean(sum.map(|v| f64::from(v) / f64::from(self.width())))
    }

    pub(super) fn remember_page_inks(&mut self, drawn: &[Line], plain: &[Line]) {
        let width = self.width() as usize;
        for (line, reference) in drawn.iter().zip(plain) {
            let mut inks = Vec::new();
            let mut x = 1; // the pane starts one cell after the surface's margin
            for (span, page) in line.spans.iter().zip(&reference.spans) {
                let end = (x + span.width()).min(width);
                if span.style.fg != page.style.fg {
                    inks.resize(x, None);
                    inks.resize(end, page.style.fg);
                }
                x = end;
                if x == width {
                    break;
                }
            }
            self.page_inks.push(inks);
        }
    }

    pub(super) fn insert_rows(&mut self, y: u16, count: u16) {
        let at = usize::from(y.saturating_sub(self.area.y + 1)).min(self.page_inks.len());
        self.page_inks.splice(at..at, (0..count).map(|_| Vec::new()));
    }

    // Editor spans paint ordinary theme inks over the pane.
    pub(super) fn clear_page_inks(&mut self, rect: Rect) {
        let start = usize::from(rect.x.saturating_sub(self.area.x));
        let end = usize::from(rect.right().saturating_sub(self.area.x));
        for y in rect.y.max(self.area.y + 1)..rect.bottom() {
            if let Some(row) = self.page_inks.get_mut(usize::from(y - self.area.y - 1)) {
                let end = end.min(row.len());
                if start < end {
                    row[start..end].fill(None);
                }
            }
        }
    }

    /// Leave unpainted cells transparent until the local composer has placed
    /// its extra rows. An explicit tmux background, even the page colour,
    /// then survives the final pass.
    pub(super) fn clear(&self, buf: &mut Buffer) {
        for y in self.area.y + 1..self.area.bottom() {
            for x in self.area.x..self.area.right() {
                buf[(x, y)].set_bg(Color::Reset);
            }
        }
    }

    pub(super) fn paint(&self, buf: &mut Buffer, grow: u16, theme: &Theme) {
        let gap = self.area.y;
        let width = self.width();
        for x in self.area.x..self.area.right() {
            buf[(x, gap)].set_bg(self.page);
        }
        if self.tide {
            for x in 0..=width {
                let level = 0.6 * coast(f64::from(x)) + 0.6 * noise(x.into(), gap.into());
                let h = ((level - 0.25).clamp(0.0, 1.0) * 4.0).round() as usize;
                if h > 0 {
                    buf[(self.area.x + x, gap)]
                        .set_char(['▁', '▂', '▃', '▄'][h - 1])
                        .set_fg(self.shade(x.min(width - 1), 0));
                }
            }
        }
        let mut last = None;
        for y in gap + 1..self.area.bottom() + grow {
            let row = y - gap - 1;
            for x in 0..width {
                let cell = &mut buf[(self.area.x + x, y)];
                if x != 0 && cell.bg != Color::Reset {
                    continue;
                }
                let bg = self.shade(x, row);
                cell.set_bg(bg);
                if cell.symbol() != " " && !cell.modifier.contains(Modifier::REVERSED) {
                    // A long run on an even ground needs just one contrast check.
                    let reference = self
                        .page_inks
                        .get(usize::from(row))
                        .and_then(|r| r.get(usize::from(x)))
                        .copied()
                        .flatten()
                        .unwrap_or(cell.fg);
                    let live = row >= self.fade_rows;
                    let key = (cell.fg, reference, bg, live);
                    let ink = match last {
                        Some((pair, ink)) if key == pair => ink,
                        _ => {
                            let current = if live {
                                super::readable_ink(theme, cell.fg, Some(bg))
                            } else {
                                cell.fg
                            };
                            let ink = match_page_contrast(theme, current, bg, reference, self.page);
                            last = Some((key, ink));
                            ink
                        }
                    };
                    cell.set_fg(ink);
                }
            }
            if self.tide {
                // Shoreline alone carries its last fill under the projecting tide.
                let edge = self.shade(width - 1, row);
                buf[(self.area.x + width, y)].set_bg(edge);
                let level =
                    0.6 * coast(f64::from(y) * 2.3 + 50.0) + 0.6 * noise(width.into(), y.into());
                let w = ((level - 0.15).clamp(0.0, 1.0) * 8.0).round().max(1.0) as usize;
                buf[(self.area.x + width + 1, y)]
                    .set_char(['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'][w - 1])
                    .set_fg(edge);
            }
        }
    }
}

/// Keep the rendered ink if it already reads as well as on the page. The
/// theme's body ink is the ceiling for a correction, including on Void,
/// where a lighter ground can make the page contrast unattainable.
fn match_page_contrast(
    theme: &Theme,
    ink: Color,
    bg: Color,
    page_ink: Color,
    page: Color,
) -> Color {
    let body = theme.rest.base;
    if ink == body {
        return ink;
    }
    let (Some(fg), Some(bg), Some(reference), Some(page), Some(base)) =
        (fixed_rgb(ink), fixed_rgb(bg), fixed_rgb(page_ink), fixed_rgb(page), fixed_rgb(body))
    else {
        // Terminal-defined colours have no measurable RGB value.
        return ink;
    };
    let cap = contrast(base, bg);
    let target = contrast(reference, page).min(cap);
    if contrast(fg, bg) >= target {
        return ink;
    }
    let endpoint = match theme.flavor.ground() {
        Ground::Light => 0,
        Ground::Dark => 255,
    };
    if theme.profile == Profile::Ansi256 {
        return indexed_ink(ink, fg, bg, endpoint, target, cap);
    }
    let shade = |step: u16| {
        mix(
            Color::Rgb(endpoint, endpoint, endpoint),
            Color::Rgb(fg.0, fg.1, fg.2),
            f64::from(step) / 255.0,
        )
    };
    let chromatic = fg.0 != fg.1 || fg.1 != fg.2;
    let loses_hue = |(r, g, b)| chromatic && r == g && g == b;
    let mut low = 0;
    let mut high = 255;
    while high - low > 1 {
        let mid = (low + high) / 2;
        let rgb = fixed_rgb(shade(mid)).expect("mixing RGB shades produces RGB");
        if contrast(rgb, bg) < target && !loses_hue(rgb) {
            low = mid;
        } else {
            high = mid;
        }
    }
    // The cap can fall between two representable shades. Use the closest
    // shade below it instead of substituting the theme's body colour.
    let candidate = shade(high);
    let rgb = fixed_rgb(candidate).expect("mixing RGB shades produces RGB");
    let best = if !loses_hue(rgb) && contrast(rgb, bg) <= cap { candidate } else { shade(low) };
    if contrast(fixed_rgb(best).expect("mixing RGB shades produces RGB"), bg) > contrast(fg, bg) {
        best
    } else {
        ink
    }
}

fn indexed_ink(
    ink: Color,
    fg: (u8, u8, u8),
    bg: (u8, u8, u8),
    endpoint: u8,
    target: f32,
    cap: f32,
) -> Color {
    // On the xterm cube a lightness step scales all three distances from
    // black (or white) by the same fraction. A missing rung keeps the ink.
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let source = [fg.0, fg.1, fg.2].map(|v| u16::from(v.abs_diff(endpoint)));
    let peak = source[0].max(source[1]).max(source[2]);
    let mut best = ink;
    let mut best_ratio = contrast(fg, bg);
    let mut consider = |index| {
        let step = Color::Indexed(index);
        let ratio = contrast(fixed_rgb(step).expect("xterm cube and grey indices have fixed RGB"), bg);
        let closer = if best_ratio < target {
            ratio > best_ratio
        } else {
            ratio >= target && ratio < best_ratio
        };
        if closer && ratio <= cap {
            best = step;
            best_ratio = ratio;
        }
    };
    let neutral = fg.0 == fg.1 && fg.1 == fg.2;
    if neutral {
        for index in 232..=255 {
            let grey: u8 = 8 + (index - 232) * 10;
            if u16::from(grey.abs_diff(endpoint)) < peak {
                consider(index);
            }
        }
    }
    for level in LEVELS {
        let height = u16::from(level.abs_diff(endpoint));
        if height >= peak || (height == 0 && !neutral) {
            continue;
        }
        let components = source.map(|channel| {
            let scaled = channel * height;
            if scaled % peak != 0 {
                return None;
            }
            let value = endpoint.abs_diff((scaled / peak) as u8);
            LEVELS.iter().position(|&v| v == value).map(|i| i as u8)
        });
        if let [Some(r), Some(g), Some(b)] = components {
            consider(16 + 36 * r + 6 * g + b);
        }
    }
    best
}

/// Keep fractional channel averages until the ink is mixed. Rounding the
/// mean first shifts a faint letter by one RGB step at intermediate reach.
pub(super) enum FadeGround {
    Flat(Option<Color>),
    Mean([f64; 3]),
}

impl FadeGround {
    pub(super) fn colour(&self) -> Option<Color> {
        match self {
            Self::Flat(c) => *c,
            Self::Mean(mean) => {
                let [r, g, b] = mean.map(|v| v.round() as u8);
                Some(Color::Rgb(r, g, b))
            }
        }
    }

    pub(super) fn ink(&self, theme: &Theme, ink: Color, keep: f64) -> Color {
        match (self, ink) {
            (Self::Mean(mean), Color::Rgb(r, g, b)) => blend([r, g, b], *mean, keep),
            _ => theme.toward_ground(ink, keep as f32),
        }
    }
}

// The reference uses double precision, including at half-channel boundaries
// in the corner. Only the finished cell is rounded to terminal RGB.
pub(super) fn mix(ink: Color, bg: Color, keep: f64) -> Color {
    match (ink, bg) {
        (Color::Rgb(r, g, b), Color::Rgb(br, bg, bb)) => {
            blend([r, g, b], [br, bg, bb].map(f64::from), keep)
        }
        _ => crate::theme::mix(ink, bg, keep as f32),
    }
}

fn blend(ink: [u8; 3], ground: [f64; 3], keep: f64) -> Color {
    let [r, g, b] = std::array::from_fn(|i| {
        (f64::from(ink[i]) * keep + ground[i] * (1.0 - keep)).round() as u8
    });
    Color::Rgb(r, g, b)
}

fn smooth(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

// Version 11's stationary tide: adjacent cells share a coarse wave and have
// their own ripple. It has no animation clock.
fn noise(x: f64, y: f64) -> f64 {
    let s = (x * 12.9898 + y * 78.233).sin() * 43758.5453;
    s - s.floor()
}
fn coast(x: f64) -> f64 {
    let i = (x / 6.5).floor();
    let u = smooth(x / 6.5 - i);
    noise(i, 7.0) * (1.0 - u) + noise(i + 1.0, 7.0) * u
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shoreline_seam_reaches_the_last_fill_cell() {
        let theme = Theme::new(Flavor::Blue, Profile::TrueColor);
        let mut prefs = Prefs::default();
        prefs.screen.style = AgentScreen::Shoreline;
        prefs.screen.reach = 5;
        let area = Rect::new(0, 51, 153, 3);
        let ground =
            ScreenGround::new(&theme, &prefs, deep_colour(&theme, &prefs), area, 0).unwrap();
        let mut buf = Buffer::empty(Rect::new(0, 0, 189, 60));
        ground.paint(&mut buf, 0, &theme);
        let last = area.right() - 1;
        assert_eq!(buf[(last, area.y)].symbol(), "▁");
        assert_eq!(buf[(last, area.y)].fg, buf[(last, area.y + 1)].bg);
        assert_eq!(buf[(last + 1, area.y)].symbol(), " ");
    }

    #[test]
    fn all_depths_follow_the_prototypes_dark_light_and_true_black_targets() {
        for (flavor, expected) in [
            (
                Flavor::Graphite,
                [
                    0x121315, 0x101114, 0x0f1012, 0x0e0e11, 0x0d0d0f, 0x0b0c0d, 0x0a0a0c, 0x09090a,
                    0x070709, 0x060607,
                ],
            ),
            (
                Flavor::Chalk,
                [
                    0xf7f5f0, 0xf3f1ec, 0xf0eee8, 0xedeae4, 0xeae7e1, 0xe6e3dd, 0xe3e0d9, 0xe0dcd5,
                    0xdcd9d1, 0xd9d5cd,
                ],
            ),
            (
                Flavor::Void,
                [
                    0x020203, 0x050505, 0x070708, 0x0a0a0b, 0x0c0c0e, 0x0e0e10, 0x111113, 0x131316,
                    0x161618, 0x18181b,
                ],
            ),
        ] {
            let theme = Theme::new(flavor, Profile::TrueColor);
            let mut prefs = Prefs::default();
            for (i, rgb) in expected.into_iter().enumerate() {
                prefs.screen.depth = 10 * (i as u8 + 1);
                let deep = deep_colour(&theme, &prefs);
                assert_eq!(deep, Some(Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)));
                for reach in 0..=10 {
                    prefs.screen.reach = reach;
                    let ground =
                        ScreenGround::new(&theme, &prefs, deep, Rect::new(0, 10, 88, 20), 4)
                            .unwrap();
                    let (x, y) = (87 - 2 * u16::from(reach), u16::from(reach));
                    assert_eq!(Some(ground.shade(x, y)), deep, "{flavor:?} {reach}");
                    if reach > 0 && prefs.screen.depth == 100 {
                        assert_ne!(Some(ground.shade(87, 0)), deep);
                    }
                }
            }
        }
    }
}
