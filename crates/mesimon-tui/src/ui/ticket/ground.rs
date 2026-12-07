//! The ticket page's live terminal surface and the edge around its cells.
use ratatui::{
    buffer::{Buffer, Cell},
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Line,
};

use crate::{
    live::{contrast, fixed_rgb, indexed_rgb, Background},
    prefs::{AgentScreen, Prefs},
    theme::{Profile, Theme},
};

pub(super) fn has_tide(theme: &Theme, prefs: &Prefs) -> bool {
    prefs.agent_screen == AgentScreen::Shoreline
        && matches!(theme.profile, Profile::TrueColor | Profile::Ansi256)
}

const LOWER: [char; 5] = [' ', '▁', '▂', '▃', '▄'];

pub(super) struct ScreenGround {
    pub(super) pane: Rect,
    foreground: Color,
    page: Color,
    edge: Background,
    terminal_background: Option<Color>,
    tide: bool,
    /// None on a painted page: the ground is the theme's, not the terminal's.
    page_ground: bool,
}

impl ScreenGround {
    pub(super) fn new(
        theme: &Theme,
        prefs: &Prefs,
        pane: Rect,
        foreground: Color,
        edge: Background,
        terminal_background: Option<Color>,
    ) -> Self {
        let page = theme.bg.unwrap_or(Color::Reset);
        // None draws no scene (T-1782): the pane's unpainted cells, margin
        // and seam take the page's ground and unstyled text its ink, as the
        // conversation over it does. Horizon's layout stays, seam row included.
        let plain = prefs.agent_screen == AgentScreen::None;
        let foreground = if theme.has_colour() && !plain { foreground } else { Color::Reset };
        let edge = if !theme.has_colour() {
            Background::Colour(Color::Reset)
        } else if plain {
            Background::Colour(page)
        } else {
            edge
        };
        Self {
            pane,
            foreground,
            page,
            edge,
            terminal_background,
            tide: has_tide(theme, prefs),
            page_ground: plain && theme.has_colour() && page != Color::Reset,
        }
    }

    /// Fill the body before drawing runs, including the unoccupied cells.
    pub(super) fn fill(&self, buf: &mut Buffer) {
        buf.set_style(self.pane, self.body_style(Style::default()));
    }

    pub(super) fn body_style(&self, style: Style) -> Style {
        match self.edge {
            Background::Colour(colour) => style.bg(colour),
            Background::TerminalForeground => style
                .bg(style.fg.unwrap_or(Color::Reset))
                .fg(Color::Reset)
                .add_modifier(Modifier::REVERSED),
        }
    }

    /// Page controls use the body ground except where the page paints a
    /// chip or its own row. The reverse bit on the cell belongs to the pane.
    pub(super) fn control_line(&self, mut line: Line<'static>) -> Line<'static> {
        let base = std::mem::take(&mut line.style);
        for span in &mut line.spans {
            let style = base.patch(span.style);
            span.style = if style.add_modifier.contains(Modifier::REVERSED) {
                style
            } else if style.bg.is_some() {
                style.remove_modifier(Modifier::REVERSED)
            } else {
                self.body_style(style.remove_modifier(Modifier::REVERSED))
            };
        }
        line
    }

    pub(super) fn body_rgb(&self) -> Option<(u8, u8, u8)> {
        match self.edge {
            Background::Colour(Color::Reset) => self.terminal_background.and_then(fixed_rgb),
            Background::Colour(colour) => fixed_rgb(colour),
            Background::TerminalForeground => None,
        }
    }

    pub(super) fn body_ink(&self, theme: &Theme, authored: Option<Color>) -> Color {
        // T-1198 keeps intentionally faint pane ink. Any replacement ink
        // needs to read on the sampled surface.
        const READABLE: f32 = 4.5;
        let (ink, minimum) = match authored.unwrap_or(self.foreground) {
            // The matching ANSI black selectors collide regardless of the terminal palette.
            Color::Black if self.edge == Background::Colour(Color::Black) => return Color::White,
            Color::Reset if matches!(self.edge, Background::Colour(bg) if bg != Color::Reset) => {
                (theme.rest.base, READABLE)
            }
            ink => (ink, 1.5),
        };
        let ground = if self.page_ground { self.measured(self.page) } else { self.body_rgb() };
        let Some((fg, bg)) = self.measured(ink).zip(ground) else { return ink };
        if contrast(fg, bg) >= minimum {
            return ink;
        }
        let base = theme.rest.base;
        if fixed_rgb(base).is_none_or(|rgb| contrast(rgb, bg) >= READABLE) {
            return base;
        }
        // The sampled ground can be from the opposite theme family.
        let [black, white] = if theme.profile == Profile::Ansi256 {
            [Color::Indexed(16), Color::Indexed(231)]
        } else {
            [Color::Rgb(0, 0, 0), Color::Rgb(255, 255, 255)]
        };
        if contrast((0, 0, 0), bg) > contrast((255, 255, 255), bg) {
            black
        } else {
            white
        }
    }

    /// A colour's RGB for the contrast check. The terminal's sixteen palette
    /// colours are unknown, and on its own ground (a scene) they are left as
    /// authored. On the page's ground (None, T-1782) a palette ink chosen for
    /// the terminal can vanish, so it is measured as xterm draws it, as the
    /// fades measure an index (`indexed_rgb`), and so is a palette page.
    fn measured(&self, colour: Color) -> Option<(u8, u8, u8)> {
        let index = match colour {
            Color::Black => 0,
            Color::Red => 1,
            Color::Green => 2,
            Color::Yellow => 3,
            Color::Blue => 4,
            Color::Magenta => 5,
            Color::Cyan => 6,
            Color::Gray => 7,
            Color::DarkGray => 8,
            Color::LightRed => 9,
            Color::LightGreen => 10,
            Color::LightYellow => 11,
            Color::LightBlue => 12,
            Color::LightMagenta => 13,
            Color::LightCyan => 14,
            Color::White => 15,
            Color::Indexed(n) if n < 16 => n,
            other => return fixed_rgb(other),
        };
        if self.page_ground {
            fixed_rgb(indexed_rgb(index))
        } else {
            None
        }
    }

    pub(super) fn paint_edge(&self, buf: &mut Buffer, grow: u16) {
        self.paint_seam(buf, None);
        for y in self.pane.y..self.pane.bottom() + grow {
            self.paint_sides(buf, y, self.edge);
        }
    }

    pub(super) fn recede_edge(&self, buf: &mut Buffer, theme: &Theme, y: u16, bottom: u16) {
        if self.tide && y + 1 == self.pane.y {
            self.paint_seam(buf, Some(theme));
        } else if (self.pane.y..bottom).contains(&y) {
            self.paint_sides(buf, y, recede(self.edge, theme));
        }
    }

    fn paint_seam(&self, buf: &mut Buffer, receded: Option<&Theme>) {
        let gap = self.pane.y - 1;
        let left = self.pane.x - 1;
        let width = self.pane.width + 1;
        let edge = receded.map_or(self.edge, |theme| recede(self.edge, theme));
        for x in 0..width + u16::from(self.tide) {
            let cell = &mut buf[(left + x, gap)];
            cell.set_bg(self.page);
            if self.tide {
                let level = 0.6 * coast(f64::from(x)) + 0.6 * noise(x.into(), gap.into());
                let h = ((level - 0.25).clamp(0.0, 1.0) * 4.0).round() as usize;
                if h != 0 {
                    paint_tide(cell, edge, self.page, LOWER[h]);
                }
            }
        }
    }

    fn paint_sides(&self, buf: &mut Buffer, y: u16, edge: Background) {
        paint_margin(&mut buf[(self.pane.x - 1, y)], edge);
        if self.tide {
            paint_margin(&mut buf[(self.pane.right(), y)], edge);
        }
    }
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
    fn the_original_seam_survives_sampled_and_inherited_colours() {
        // The edge rows from the pre-T-1747 120x30 colour golden. The
        // spaces between crests are part of the geometry.
        let original_top =
            "    ▁    ▂▁▁▃▂▂▃▁▁▁▁▂▂▁▃▂▃▂▃▃▁▂▂  ▁▂▁▂▂▁▂▃  ▁  ▁▁▁▁▁▃▂▂▃▃▂▃▃▂▃▁ ▂▁▂ ▁▂▂▂▃▂▂▂▁▁▁    ▁▁▂▂▂ ";
        let theme = Theme::new(Flavor::Blue, Profile::TrueColor);
        let mut prefs = Prefs::default();
        for (style, width) in [(AgentScreen::Horizon, 87), (AgentScreen::Shoreline, 86)] {
            prefs.agent_screen = style;
            let pane = Rect::new(1, 21, width, 8);
            for sample in [Color::Reset, Color::Rgb(39, 56, 73)] {
                let ground = ScreenGround::new(
                    &theme,
                    &prefs,
                    pane,
                    Color::Reset,
                    Background::Colour(sample),
                    None,
                );
                let mut buf = Buffer::empty(Rect::new(0, 20, 90, 9));
                ground.paint_edge(&mut buf, 0);
                let top: String = (0..89).map(|x| buf[(x, 20)].symbol()).collect();
                match style {
                    AgentScreen::Horizon => assert!(top.chars().all(|c| c == ' ')),
                    AgentScreen::Shoreline => {
                        assert_eq!(top, original_top);
                        for y in 21..29 {
                            assert_eq!(buf[(pane.right(), y)].symbol(), " ");
                            assert_eq!(buf[(pane.right(), y)].bg, sample);
                            assert_eq!(buf[(pane.right() + 1, y)], Cell::default());
                        }
                    }
                    AgentScreen::None => unreachable!(),
                }
                assert!((21..29).all(|y| buf[(0, y)].symbol() == " "));
            }
        }
    }

    #[test]
    fn shoreline_seam_reaches_the_last_fill_cell() {
        let theme = Theme::new(Flavor::Blue, Profile::TrueColor);
        let mut prefs = Prefs::default();
        prefs.agent_screen = AgentScreen::Shoreline;
        let pane = Rect::new(1, 52, 151, 2);
        let background = Color::Rgb(39, 56, 73);
        let ground = ScreenGround::new(
            &theme,
            &prefs,
            pane,
            Color::Reset,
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
    fn none_takes_the_page_ground_and_ink_over_any_sample() {
        let theme = Theme::new(Flavor::Blue, Profile::TrueColor);
        let page = theme.bg.expect("Blue paints its page");
        let mut prefs = Prefs::default();
        prefs.agent_screen = AgentScreen::None;
        let pane = Rect::new(1, 21, 86, 8);
        for sample in [Color::Reset, Color::Rgb(72, 39, 24)] {
            let ground = ScreenGround::new(
                &theme,
                &prefs,
                pane,
                Color::Rgb(238, 238, 238),
                Background::Colour(sample),
                None,
            );
            let mut buf = Buffer::empty(Rect::new(0, 20, 90, 9));
            ground.fill(&mut buf);
            ground.paint_edge(&mut buf, 0);
            for y in 20..29 {
                for x in 0..pane.right() {
                    assert_eq!(buf[(x, y)].bg, page, "{sample:?} {x},{y}");
                    assert_eq!(buf[(x, y)].symbol(), " ");
                }
            }
            assert_eq!(ground.body_ink(&theme, None), theme.rest.base);
        }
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
