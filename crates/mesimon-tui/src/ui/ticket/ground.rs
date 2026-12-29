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
    theme::{Ground, Profile, Theme},
};

pub(super) fn has_tide(theme: &Theme, prefs: &Prefs) -> bool {
    prefs.agent_screen == AgentScreen::Shoreline
        && matches!(theme.profile, Profile::TrueColor | Profile::Ansi256)
}

/// Black's contrast from which a ground is paper: a mid grey is neither.
const PAPER: f32 = 12.0;
/// T-1198 keeps intentionally faint pane ink. Any replacement ink needs to
/// read on the sampled surface.
const FAINT: f32 = 1.5;
const READABLE: f32 = 4.5;
/// The least a fading row keeps on paper.
const FADED: f32 = 3.0;

const LOWER: [char; 5] = [' ', '▁', '▂', '▃', '▄'];

pub(super) struct ScreenGround {
    pub(super) pane: Rect,
    foreground: Color,
    page: Color,
    edge: Background,
    terminal_background: Option<Color>,
    /// The terminal is light by the OS's word, its colour never asked.
    light_terminal: bool,
    profile: Profile,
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
            light_terminal: false,
            profile: theme.profile,
            tide: has_tide(theme, prefs),
            page_ground: plain && theme.has_colour() && page != Color::Reset,
        }
    }

    pub(super) fn on_terminal(mut self, ground: Ground) -> Self {
        self.light_terminal = ground == Ground::Light;
        self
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
                // The page's own ink, on the pane's ground. A rule's
                // strokes are not words and keep their faintness.
                let words = span.content.contains(char::is_alphanumeric);
                let ink = style.fg.map(|fg| self.on_paper(fg).filter(|_| words).unwrap_or(fg));
                let style = Style { fg: ink, ..style };
                self.body_style(style.remove_modifier(Modifier::REVERSED))
            };
        }
        line
    }

    /// The terminal's own ground shows through.
    fn inherited(&self) -> bool {
        self.edge == Background::Colour(Color::Reset)
    }

    pub(super) fn body_rgb(&self) -> Option<(u8, u8, u8)> {
        match self.edge {
            Background::Colour(Color::Reset) => self.terminal_background.and_then(fixed_rgb),
            Background::Colour(colour) => fixed_rgb(colour),
            Background::TerminalForeground => None,
        }
    }

    pub(super) fn body_ink(&self, theme: &Theme, authored: Option<Color>) -> Color {
        let (ink, minimum) = match authored.unwrap_or(self.foreground) {
            // The matching ANSI black selectors collide regardless of the terminal palette.
            Color::Black if self.edge == Background::Colour(Color::Black) => return Color::White,
            Color::Reset if matches!(self.edge, Background::Colour(bg) if bg != Color::Reset) => {
                (theme.rest.base, READABLE)
            }
            ink => (ink, FAINT),
        };
        let ground = if self.page_ground { self.measured(self.page) } else { self.body_rgb() };
        if authored.is_some_and(|c| c != Color::Reset) {
            if let Some(ink) = self.on_paper(ink) {
                return ink;
            }
        }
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

    /// The ground's colour where it is paper.
    fn paper(&self) -> Option<(u8, u8, u8)> {
        let ground = if self.page_ground { self.measured(self.page) } else { self.body_rgb() };
        let assumed = self.inherited() && self.light_terminal;
        let bg = ground.or(assumed.then_some((255, 255, 255)))?;
        (contrast((0, 0, 0), bg) >= PAPER).then_some(bg)
    }

    /// `ink` as a row fading out at the pane's top keeps it on paper: the
    /// fade stops while the words still read. On a dark ground pale ink has
    /// the contrast to spend; on paper it took code to 1.2:1 (T-2181).
    pub(super) fn faded_on_paper(&self, ink: Color, keep: f64) -> Option<Color> {
        let bg = self.paper()?;
        let Some((r, g, b)) = fixed_rgb(ink).filter(|_| self.profile == Profile::TrueColor) else {
            return Some(ink);
        };
        let faded = mix(Color::Rgb(r, g, b), Color::Rgb(bg.0, bg.1, bg.2), keep);
        let rgb = fixed_rgb(faded)?;
        if contrast(rgb, bg) >= FADED {
            return Some(faded);
        }
        darkened(rgb, bg, FADED, self.profile)
    }

    /// `ink` where the ground is paper, darker if it needs it; `None` on any
    /// other ground (T-2181). Pale ink picked for a dark screen fades out on
    /// paper long before T-1198's floor. A board that follows the OS never
    /// asks the terminal its colour, so a light one is taken for white.
    fn on_paper(&self, ink: Color) -> Option<Color> {
        let bg = self.paper()?;
        let fg = xterm_rgb(ink)?;
        // The real palette is unknown (T-1782), so on a scene its inks
        // change only where xterm's would vanish.
        let ours = self.page_ground || fixed_rgb(ink).is_some();
        if contrast(fg, bg) >= if ours { READABLE } else { FAINT } {
            return Some(ink);
        }
        // Sixteen colours: the terminal's own ink on its own ground, black
        // on a paper the agent painted.
        let plain = if self.inherited() { Color::Reset } else { Color::Black };
        Some(darkened(fg, bg, READABLE, self.profile).unwrap_or(plain))
    }

    /// A colour's RGB for the contrast check. The terminal's sixteen palette
    /// colours are unknown, and on its own ground (a scene) they are left as
    /// authored. On the page's ground (None, T-1782) a palette ink chosen for
    /// the terminal can vanish, so it is measured as xterm draws it, as the
    /// fades measure an index (`indexed_rgb`), and so is a palette page.
    fn measured(&self, colour: Color) -> Option<(u8, u8, u8)> {
        fixed_rgb(colour).or_else(|| xterm_rgb(colour).filter(|_| self.page_ground))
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

/// A colour's RGB, a palette ink's as xterm draws it. `None` is the
/// terminal's own default, which reads on the terminal's own ground.
fn xterm_rgb(colour: Color) -> Option<(u8, u8, u8)> {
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
    fixed_rgb(indexed_rgb(index))
}

/// `ink` on the paper `bg`, taken toward black in its own hue until it
/// reads. It stops there: on white that is a mid tone, which still reads if
/// the terminal turns out to be dark. `None` below the cube, which has no
/// such step.
fn darkened(ink: (u8, u8, u8), bg: (u8, u8, u8), floor: f32, profile: Profile) -> Option<Color> {
    const STEPS: u16 = 24;
    // The cube's level at or under a channel, so the step never lightens.
    let cube = |v: u8| if v < 95 { 0 } else { (v - 55) / 40 };
    for k in (0..STEPS).rev() {
        let ch = |v: u8| (u16::from(v) * k / STEPS) as u8;
        let (r, g, b) = (ch(ink.0), ch(ink.1), ch(ink.2));
        let colour = match profile {
            Profile::TrueColor => Color::Rgb(r, g, b),
            Profile::Ansi256 if r == g && g == b => {
                Color::Indexed(if r < 8 { 16 } else { 232 + ((r - 8) / 10).min(23) })
            }
            Profile::Ansi256 => Color::Indexed(16 + 36 * cube(r) + 6 * cube(g) + cube(b)),
            _ => return None,
        };
        if fixed_rgb(colour).is_some_and(|rgb| contrast(rgb, bg) >= floor) {
            return Some(colour);
        }
    }
    None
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

    /// The rows fading out over the pane on a white terminal (T-2181), in
    /// the steps `fade_keep` takes; a dark one has no floor of ours.
    #[test]
    fn a_fading_row_still_reads_on_paper() {
        for (flavor, profile) in [
            (Flavor::Chalk, Profile::TrueColor),
            (Flavor::Graphite, Profile::TrueColor),
            (Flavor::Chalk, Profile::Ansi256),
        ] {
            let theme = Theme::new(flavor, profile);
            let at = |terminal| {
                let (pane, edge) = (Rect::new(1, 1, 80, 8), Background::Colour(Color::Reset));
                ScreenGround::new(&theme, &Prefs::default(), pane, Color::Reset, edge, terminal)
            };
            let white = at(Some(Color::Rgb(255, 255, 255)));
            for authored in [Color::Rgb(249, 226, 175), Color::Rgb(0, 0, 0), Color::Indexed(247)] {
                let ink = white.body_ink(&theme, Some(authored));
                for r in 0..4 {
                    let faded = white.faded_on_paper(ink, crate::live::fade_keep(r, 4)).unwrap();
                    let ratio = contrast(fixed_rgb(faded).unwrap(), (255, 255, 255));
                    assert!(ratio >= 3.0, "{flavor:?} {profile:?} {authored:?} {r}: {ratio:.2}:1");
                }
            }
            assert_eq!(at(Some(Color::Rgb(0, 0, 0))).faded_on_paper(Color::White, 0.2), None);
            assert_eq!(at(None).faded_on_paper(Color::White, 0.2), None);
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
