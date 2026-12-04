//! The ticket page's live terminal surface and the edge around its cells.
use ratatui::{
    buffer::{Buffer, Cell},
    layout::Rect,
    style::{Color, Modifier, Style},
};

use crate::{
    live::{fixed_rgb, Background},
    prefs::{AgentScreen, Prefs},
    theme::{Flavor, Ground, Profile, Theme},
};

pub(super) fn has_tide(theme: &Theme, prefs: &Prefs) -> bool {
    prefs.screen.style == AgentScreen::Shoreline
        && matches!(theme.profile, Profile::TrueColor | Profile::Ansi256)
}

const LOWER: [char; 5] = [' ', '▁', '▂', '▃', '▄'];
const LEFT: [char; 9] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];

pub(super) struct ScreenGround {
    pub(super) pane: Rect,
    pub(super) foreground: Color,
    pub(super) background: Color,
    page: Color,
    edge: Background,
    terminal_background: Option<Color>,
    fallback_depth: Option<Color>,
    depth: f64,
    reach: u16,
    seam: bool,
    tide: bool,
}

impl ScreenGround {
    pub(super) fn new(
        theme: &Theme,
        prefs: &Prefs,
        pane: Rect,
        foreground: Color,
        background: Color,
        edge: Background,
        terminal_background: Option<Color>,
    ) -> Self {
        let (foreground, background) = if theme.has_colour() {
            (foreground, background)
        } else {
            (Color::Reset, Color::Reset)
        };
        let seam = prefs.screen.style != AgentScreen::None;
        let shade_edges = seam && theme.profile == Profile::TrueColor;
        let (depth, reach) = if shade_edges {
            (f64::from(prefs.screen.depth) / 100.0, u16::from(prefs.screen.reach))
        } else {
            (1.0, 0)
        };
        let page = theme.bg.unwrap_or(Color::Reset);
        let fallback_depth = if shade_edges
            && edge == Background::Colour(Color::Reset)
            && terminal_background.is_none()
        {
            fallback_tint(theme, page).map(|tint| mix(tint, page, depth))
        } else {
            None
        };
        Self {
            pane,
            foreground,
            background,
            page,
            edge: if theme.has_colour() { edge } else { Background::Colour(Color::Reset) },
            terminal_background,
            fallback_depth,
            depth,
            reach,
            seam,
            tide: has_tide(theme, prefs),
        }
    }

    /// Paint before drawing the cells, so an application background can
    /// override the pane default and unoccupied columns still inherit it.
    pub(super) fn fill(&self, buf: &mut Buffer) {
        buf.set_style(self.pane, Style::default().bg(self.background));
    }

    // x starts in the left margin and row zero is the first row under the seam.
    fn shade(&self, x: u16, row: u16) -> Background {
        let Background::Colour(sample) = self.edge else { return self.edge };
        let (down, across) = if self.reach == 0 {
            (1.0, 1.0)
        } else {
            let ramp = |n, reach| smooth((f64::from(n) / f64::from(reach + 1)).min(1.0));
            (ramp(row + 1, self.reach), ramp(self.pane.width + 1 - x, 2 * self.reach))
        };
        // Full strength keeps the original selector, including SGR 49.
        let weight = self.depth * down * across;
        if weight == 1.0 {
            return self.edge;
        }
        if let Some(deep) = self.fallback_depth {
            return Background::Colour(mix(deep, self.page, down * across));
        }
        let sample = if sample == Color::Reset {
            let Some(background) = self.terminal_background else {
                return self.edge;
            };
            if background == self.page {
                return self.edge;
            }
            background
        } else {
            sample
        };
        match (fixed_rgb(sample), self.page) {
            (Some((r, g, b)), page @ Color::Rgb(..)) => {
                Background::Colour(mix(Color::Rgb(r, g, b), page, weight))
            }
            _ => self.edge,
        }
    }

    pub(super) fn paint_edge(&self, buf: &mut Buffer, grow: u16) {
        if self.seam {
            self.paint_seam(buf, None);
        }
        for y in self.pane.y..self.pane.bottom() + grow {
            self.paint_sides(buf, y);
        }
    }

    pub(super) fn recede_edge(&self, buf: &mut Buffer, theme: &Theme, y: u16, bottom: u16) {
        if self.tide && y + 1 == self.pane.y {
            self.paint_seam(buf, Some(theme));
        } else if (self.pane.y..bottom).contains(&y) {
            let row = y - self.pane.y;
            paint_margin(&mut buf[(self.pane.x - 1, y)], recede(self.shade(0, row), theme));
            if self.tide {
                let right = self.pane.right();
                let edge = recede(self.shade(self.pane.width, row), theme);
                paint_margin(&mut buf[(right, y)], edge);
                if let Background::Colour(colour) = edge {
                    if colour != Color::Reset {
                        buf[(right + 1, y)].set_fg(colour);
                    }
                }
            }
        }
    }

    fn paint_seam(&self, buf: &mut Buffer, receded: Option<&Theme>) {
        let gap = self.pane.y - 1;
        let left = self.pane.x - 1;
        let width = self.pane.width + 1;
        for x in 0..width + u16::from(self.tide) {
            let cell = &mut buf[(left + x, gap)];
            cell.set_bg(self.page);
            if self.tide {
                let level = 0.6 * coast(f64::from(x)) + 0.6 * noise(x.into(), gap.into());
                let h = ((level - 0.25).clamp(0.0, 1.0) * 4.0).round() as usize;
                if h != 0 {
                    let edge = self.shade(x.min(self.pane.width), 0);
                    let edge = receded.map_or(edge, |theme| recede(edge, theme));
                    paint_tide(cell, edge, self.page, LOWER[h]);
                }
            }
        }
    }

    fn paint_sides(&self, buf: &mut Buffer, y: u16) {
        let row = y - self.pane.y;
        paint_margin(&mut buf[(self.pane.x - 1, y)], self.shade(0, row));
        if self.tide {
            // The full cell and the pane-facing fraction share one shade.
            let right = self.pane.right();
            let edge = self.shade(self.pane.width, row);
            paint_margin(&mut buf[(right, y)], edge);
            let width = self.pane.width + 1;
            let level =
                0.6 * coast(f64::from(y) * 2.3 + 50.0) + 0.6 * noise(width.into(), y.into());
            let w = ((level - 0.15).clamp(0.0, 1.0) * 8.0).round().max(1.0) as usize;
            let cell = &mut buf[(right + 1, y)];
            paint_tide(cell, edge, cell.bg, LEFT[w]);
        }
    }
}

/// The original truecolour edge tint, used when the terminal owns the
/// sample and supplied no palette RGB. Only decorative cells use it.
fn fallback_tint(theme: &Theme, page: Color) -> Option<Color> {
    let black = Color::Rgb(0, 0, 0);
    Some(match theme.flavor.ground() {
        Ground::Light => mix(theme.selected_bg?, black, 0.94),
        Ground::Dark if theme.flavor == Flavor::Void => Color::Rgb(24, 24, 27),
        Ground::Dark => mix(page, black, 0.3),
    })
}

fn recede(edge: Background, theme: &Theme) -> Background {
    match edge {
        Background::Colour(colour) => Background::Colour(theme.recede_ground(colour)),
        Background::TerminalForeground => edge,
    }
}

fn paint_margin(cell: &mut Cell, edge: Background) {
    match edge {
        Background::Colour(colour) => {
            cell.set_bg(colour);
        }
        Background::TerminalForeground => {
            cell.set_style(
                Style::default().fg(Color::Reset).bg(Color::Reset).add_modifier(Modifier::REVERSED),
            );
        }
    }
}

fn paint_tide(cell: &mut Cell, edge: Background, outside: Color, glyph: char) {
    let style = Style::default().bg(outside).remove_modifier(Modifier::REVERSED | Modifier::HIDDEN);
    let style = match edge {
        // Both parts are the default background. Conceal the unchanged glyph.
        Background::Colour(Color::Reset) if outside == Color::Reset => {
            style.fg(Color::Reset).add_modifier(Modifier::HIDDEN)
        }
        // Reverse SGR 49 into the ink role, keeping the original block.
        Background::Colour(Color::Reset) => {
            style.fg(outside).bg(Color::Reset).add_modifier(Modifier::REVERSED)
        }
        Background::Colour(colour) => style.fg(colour),
        Background::TerminalForeground => style.fg(Color::Reset),
    };
    cell.set_char(glyph).set_style(style);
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
    use crate::theme::Flavor;

    #[test]
    fn every_weight_keeps_the_original_edge_symbols() {
        // The edge rows from the pre-T-1747 120x30 colour golden. The
        // spaces between crests are part of the geometry.
        let original_top =
            "    ▁    ▂▁▁▃▂▂▃▁▁▁▁▂▂▁▃▂▃▂▃▃▁▂▂  ▁▂▁▂▂▁▂▃  ▁  ▁▁▁▁▁▃▂▂▃▃▂▃▃▂▃▁ ▂▁▂ ▁▂▂▂▃▂▂▂▁▁▁    ▁▁▂▂▂ ";
        let original_side = "▍▊▍▋▉▍▍▍";
        let theme = Theme::new(Flavor::Blue, Profile::TrueColor);
        let mut prefs = Prefs::default();
        for (style, width) in [(AgentScreen::Horizon, 87), (AgentScreen::Shoreline, 86)] {
            prefs.screen.style = style;
            let pane = Rect::new(1, 21, width, 8);
            for (sample, terminal) in [
                (Color::Reset, None),
                (Color::Reset, Some(Color::Rgb(0, 0, 0))),
                (Color::Rgb(39, 56, 73), None),
            ] {
                for depth in (10..=100).step_by(10) {
                    prefs.screen.depth = depth;
                    for reach in 0..=10 {
                        prefs.screen.reach = reach;
                        let ground = ScreenGround::new(
                            &theme,
                            &prefs,
                            pane,
                            Color::Reset,
                            sample,
                            Background::Colour(sample),
                            terminal,
                        );
                        let mut buf = Buffer::empty(Rect::new(0, 20, 90, 9));
                        ground.paint_edge(&mut buf, 0);
                        let top: String = (0..89).map(|x| buf[(x, 20)].symbol()).collect();
                        match style {
                            AgentScreen::Horizon => assert!(top.chars().all(|c| c == ' ')),
                            AgentScreen::Shoreline => {
                                assert_eq!(top, original_top);
                                let side: String = (21..29)
                                    .map(|y| {
                                        assert_eq!(buf[(pane.right(), y)].symbol(), " ");
                                        buf[(pane.right() + 1, y)].symbol()
                                    })
                                    .collect();
                                assert_eq!(side, original_side);
                            }
                            AgentScreen::None => unreachable!(),
                        }
                        assert!((21..29).all(|y| buf[(0, y)].symbol() == " "));
                    }
                }
            }
        }
    }

    #[test]
    fn shoreline_seam_reaches_the_last_fill_cell() {
        let theme = Theme::new(Flavor::Blue, Profile::TrueColor);
        let mut prefs = Prefs::default();
        prefs.screen.style = AgentScreen::Shoreline;
        let pane = Rect::new(1, 52, 151, 2);
        let background = Color::Rgb(39, 56, 73);
        let ground = ScreenGround::new(
            &theme,
            &prefs,
            pane,
            Color::Reset,
            background,
            Background::Colour(background),
            None,
        );
        let mut buf = Buffer::empty(Rect::new(0, 0, 189, 60));
        ground.paint_edge(&mut buf, 0);
        let last = pane.right();
        assert_eq!(buf[(last, pane.y - 1)].symbol(), "▁");
        assert_eq!(buf[(last, pane.y - 1)].fg, background);
        assert_eq!(buf[(last, pane.y)].bg, background);
        assert_eq!(buf[(last + 1, pane.y - 1)].symbol(), " ");
    }

    #[test]
    fn two_default_backgrounds_conceal_the_original_glyph() {
        let mut cell = Cell::default();
        paint_tide(&mut cell, Background::Colour(Color::Reset), Color::Reset, '▄');
        assert_eq!(cell.symbol(), "▄");
        assert_eq!(cell.bg, Color::Reset);
        assert_eq!(cell.modifier, Modifier::HIDDEN);
    }
}
