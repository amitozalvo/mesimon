//! The ticket page's live terminal surface and the edge around its cells.
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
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
fn deep_colour(theme: &Theme, prefs: &Prefs) -> Option<Color> {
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
    pub(super) pane: Rect,
    pub(super) foreground: Color,
    pub(super) background: Color,
    page: Color,
    deep: Option<Color>,
    reach: u16,
    tide: bool,
}

impl ScreenGround {
    pub(super) fn new(
        theme: &Theme,
        prefs: &Prefs,
        pane: Rect,
        foreground: Color,
        background: Color,
    ) -> Self {
        let (foreground, background) = if theme.has_colour() {
            (foreground, background)
        } else {
            (Color::Reset, Color::Reset)
        };
        Self {
            pane,
            foreground,
            background,
            page: theme.bg.unwrap_or(Color::Reset),
            deep: deep_colour(theme, prefs),
            reach: if theme.profile == Profile::TrueColor {
                u16::from(prefs.screen.reach)
            } else {
                0
            },
            tide: has_tide(theme, prefs),
        }
    }

    /// Paint before drawing the cells, so an application background can
    /// override the pane default and unoccupied columns still inherit it.
    pub(super) fn fill(&self, buf: &mut Buffer) {
        buf.set_style(self.pane, Style::default().bg(self.background));
    }

    // x is measured from the left margin, row zero is the first row under the seam.
    fn shade(&self, deep: Color, x: u16, row: u16) -> Color {
        if self.reach == 0 {
            return deep;
        }
        let ramp = |n, reach| smooth((f64::from(n) / f64::from(reach + 1)).min(1.0));
        let share = ramp(row + 1, self.reach) * ramp(self.pane.width + 1 - x, 2 * self.reach);
        mix(deep, self.page, share)
    }

    pub(super) fn paint_edge(&self, buf: &mut Buffer, grow: u16) {
        let Some(deep) = self.deep else { return };
        let gap = self.pane.y - 1;
        let left = self.pane.x - 1;
        let width = self.pane.width + 1;
        let tide_ink = |x, row| {
            if self.background == Color::Reset { self.shade(deep, x, row) } else { self.background }
        };
        for x in 0..width + u16::from(self.tide) {
            let cell = &mut buf[(left + x, gap)];
            cell.set_bg(self.page);
            if self.tide {
                let level = 0.6 * coast(f64::from(x)) + 0.6 * noise(x.into(), gap.into());
                let h = ((level - 0.25).clamp(0.0, 1.0) * 4.0).round() as usize;
                if h > 0 {
                    cell.set_char(['▁', '▂', '▃', '▄'][h - 1])
                        .set_fg(tide_ink(x.min(width - 1), 0));
                }
            }
        }
        for y in self.pane.y..self.pane.bottom() + grow {
            let row = y - self.pane.y;
            buf[(left, y)].set_bg(self.shade(deep, 0, row));
            if self.tide {
                // The full cell before the projecting glyph belongs to the
                // pane ground. The projection itself sits on the frame.
                buf[(self.pane.right(), y)].set_bg(self.background);
                let level =
                    0.6 * coast(f64::from(y) * 2.3 + 50.0) + 0.6 * noise(width.into(), y.into());
                let w = ((level - 0.15).clamp(0.0, 1.0) * 8.0).round().max(1.0) as usize;
                buf[(self.pane.right() + 1, y)]
                    .set_char(['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'][w - 1])
                    .set_fg(tide_ink(width - 1, row));
            }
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
        let pane = Rect::new(1, 52, 151, 2);
        let background = Color::Rgb(39, 56, 73);
        let ground = ScreenGround::new(&theme, &prefs, pane, Color::Reset, background);
        let mut buf = Buffer::empty(Rect::new(0, 0, 189, 60));
        ground.paint_edge(&mut buf, 0);
        let last = pane.right();
        assert_eq!(buf[(last, pane.y - 1)].symbol(), "▁");
        assert_eq!(buf[(last, pane.y - 1)].fg, background);
        assert_eq!(buf[(last, pane.y)].bg, background);
        assert_eq!(buf[(last + 1, pane.y - 1)].symbol(), " ");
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
                let deep = deep_colour(&theme, &prefs).unwrap();
                assert_eq!(deep, Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8));
                for reach in 0..=10 {
                    prefs.screen.reach = reach;
                    let ground = ScreenGround::new(
                        &theme,
                        &prefs,
                        Rect::new(1, 11, 87, 19),
                        Color::Reset,
                        Color::Reset,
                    );
                    let (x, y) = (87 - 2 * u16::from(reach), u16::from(reach));
                    assert_eq!(ground.shade(deep, x, y), deep, "{flavor:?} {reach}");
                    if reach > 0 && prefs.screen.depth == 100 {
                        assert_ne!(ground.shade(deep, 87, 0), deep);
                    }
                }
            }
        }
    }
}
