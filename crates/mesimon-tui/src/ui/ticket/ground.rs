//! The ticket page's live terminal surface. All coordinates include the left
//! page margin so the tide meets the conversation's right edge.
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier},
};

use crate::{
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
        if self.tide {
            for x in 0..width {
                let level = 0.6 * coast(f64::from(x)) + 0.6 * noise(x.into(), gap.into());
                let h = ((level - 0.25).clamp(0.0, 1.0) * 4.0).round() as usize;
                if h > 0 {
                    buf[(self.area.x + x, gap)]
                        .set_char(['▁', '▂', '▃', '▄'][h - 1])
                        .set_fg(self.shade(x, 0));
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
                if row >= self.fade_rows
                    && cell.symbol() != " "
                    && !cell.modifier.contains(Modifier::REVERSED)
                {
                    // A long run on an even ground needs just one contrast check.
                    let key = (cell.fg, bg);
                    let ink = match last {
                        Some((pair, ink)) if key == pair => ink,
                        _ => {
                            let ink = super::readable_ink(theme, cell.fg, Some(bg));
                            last = Some((key, ink));
                            ink
                        }
                    };
                    cell.set_fg(ink);
                }
            }
            if self.tide {
                let level =
                    0.6 * coast(f64::from(y) * 2.3 + 50.0) + 0.6 * noise(width.into(), y.into());
                let w = ((level - 0.15).clamp(0.0, 1.0) * 8.0).round().max(1.0) as usize;
                buf[(self.area.x + width, y)]
                    .set_bg(self.page)
                    .set_char(['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'][w - 1])
                    .set_fg(self.shade(width - 1, row));
            }
        }
    }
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
