//! The board's backend: crossterm's, minus every byte a frame that changes
//! nothing would write (T-496).
//!
//! The loop draws every tick — 100 ms, the working spinner's pace — and
//! ratatui sends only the cells that changed. But an unchanged frame still
//! wrote about thirty bytes: crossterm's backend ends every `draw` with an
//! SGR reset even when the diff is empty, ratatui hides (or shows and
//! moves) the cursor after every frame, and the loop bracketed each frame
//! in `DECSET 2026`. iTerm2 counts any byte as output: a session that read
//! one in the last two seconds (the `idleTimeSeconds` advanced setting) is
//! "processing", and a BACKGROUND tab with a processing session wears the
//! activity spinner (`PTYTab.isProcessing`, unless Settings › Appearance ›
//! Tabs hides it). So a board with nothing running spun in the tab strip
//! for as long as its tab was not the front one, beside a progress ring
//! (`title.rs`) that was correctly off.
//!
//! `Quiet` holds the tab's own rule — a tick costs the tty no bytes — for
//! the frame too: an empty diff writes nothing, a cursor call that repeats
//! what the terminal was last told writes nothing, and the synchronized
//! update opens on a frame's first real write and closes at its end, so it
//! is spent only on a frame that changes something. Outside `draw` (the
//! ^L clear, the one inside `init_terminal`) nothing opens one: a
//! synchronized update left open across a handover would freeze the pane
//! the terminal is handed to.

use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};
use ratatui::buffer::{Buffer, Cell, CellDiffOption, CellWidth};
use ratatui::crossterm::queue;
use ratatui::crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use ratatui::layout::{Position, Size};

use crate::hyperlink::{Link, Links};

pub(crate) struct Quiet<W: Write> {
    inner: CrosstermBackend<crate::underline::UnderlineColors<W>>,
    /// What the terminal was last told each cell is (T-696). iTerm2 does
    /// not repaint a cell whose only change is its underline colour — a
    /// whole line rewritten shows the new colour, one cell rewritten keeps
    /// the old (measured 2026-10-08, iTerm2 3.6) — and a sweep on the
    /// underline channel is exactly that, cell by cell. Such a cell is
    /// written twice in the frame: first without its underline, then as it
    /// should be, two attribute changes the terminal honours, inside the
    /// same synchronized update so neither is seen on its own.
    shadow: HashMap<(u16, u16), Cell>,
    /// Whether this terminal is told of links (`hyperlink::supported`).
    links: bool,
    /// The frame's links, from the render to the write (T-2194).
    woven: Arc<Mutex<Woven>>,
    /// What the cursor was last told: hidden or shown. `None` until it has
    /// been told anything, so the first frame always says.
    hidden: Option<bool>,
    /// Where the cursor was last put. `None` once a draw or a clear has
    /// moved it, so a frame that wants it somewhere puts it there again.
    at: Option<Position>,
    /// Inside `draw`: the first write opens a synchronized update.
    framing: bool,
    /// A synchronized update is open and `draw` closes it.
    open: bool,
}

/// The links on screen and the ones the frame under way wants (T-2194). The
/// render has the frame and not the backend, and ratatui writes the frame
/// before it hands the backend back, so the two share this. One thread draws
/// at a time; the lock is there because the loader draws on its own.
#[derive(Default)]
struct Woven {
    /// What the terminal was last told each cell links to.
    told: HashMap<(u16, u16), Arc<Link>>,
    /// What this frame's cells link to.
    wanted: HashMap<(u16, u16), Arc<Link>>,
    /// The cells whose link changed, as this frame draws them: ratatui's
    /// diff leaves out the ones whose letters and inks did not.
    changed: Vec<(u16, u16, Cell)>,
}

fn lock(woven: &Mutex<Woven>) -> MutexGuard<'_, Woven> {
    woven.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Woven {
    fn weave(&mut self, links: Links, buf: &Buffer) {
        self.wanted = links.into_cells().map(|(at, l)| ((at.x, at.y), l)).collect();
        let mut at: Vec<(u16, u16)> = self
            .told
            .iter()
            .filter(|(at, was)| self.wanted.get(at) != Some(was))
            .map(|(at, _)| *at)
            .chain(self.wanted.keys().filter(|at| !self.told.contains_key(at)).copied())
            .collect();
        at.sort_unstable_by_key(|&(x, y)| (y, x));
        // A wide glyph's second column is the glyph's: written, it would
        // take the glyph off the screen.
        let covered = |x: u16, y: u16| {
            x > buf.area.x && buf.cell((x - 1, y)).is_some_and(|c| c.cell_width() > 1)
        };
        self.changed = at
            .into_iter()
            .filter(|&(x, y)| !covered(x, y))
            .filter_map(|(x, y)| Some((x, y, buf.cell((x, y))?.clone())))
            .filter(|(_, _, cell)| cell.diff_option != CellDiffOption::Skip)
            .collect();
    }
}

impl<W: Write> Quiet<W> {
    pub(crate) fn new(writer: W) -> Self {
        Self {
            links: crate::hyperlink::supported(),
            ..Self::for_terminal(writer, std::env::var("TERM_PROGRAM").ok().as_deref())
        }
    }

    /// For the terminal named, told of no links.
    pub(crate) fn for_terminal(writer: W, terminal_program: Option<&str>) -> Self {
        Self {
            inner: CrosstermBackend::new(crate::underline::UnderlineColors::new(
                writer,
                terminal_program,
            )),
            shadow: HashMap::new(),
            links: false,
            woven: Arc::default(),
            hidden: None,
            at: None,
            framing: false,
            open: false,
        }
    }

    /// A hidden cursor goes to the bottom-right cell, the same cell every
    /// frame (T-760). It is still where macOS draws the input-source
    /// indicator: iTerm2 reports the caret to the text system hidden or
    /// not, and the indicator stands under it. Left where the last changed
    /// cell put it, the caret sat beside a working card's spinner and moved
    /// with every tick, and the indicator, which fades only once the caret
    /// is still, stayed on the board. Parked, it moves only when the window
    /// does, and it leaves the indicator below the last row, off the board.
    /// A frame that wrote nothing costs nothing: the cursor is already there.
    fn park(&mut self, area: ratatui::layout::Rect) -> io::Result<()> {
        let corner =
            Position { x: area.right().saturating_sub(1), y: area.bottom().saturating_sub(1) };
        if self.at == Some(corner) {
            return Ok(());
        }
        self.begin()?;
        self.inner.set_cursor_position(corner)?;
        self.at = Some(corner);
        Ok(())
    }

    /// Called before every write: inside a frame, the first one opens the
    /// synchronized update.
    fn begin(&mut self) -> io::Result<()> {
        if self.framing && !self.open {
            queue!(self.inner, BeginSynchronizedUpdate)?;
            self.open = true;
        }
        Ok(())
    }

    /// For a terminal told of links, whatever this process's is.
    #[cfg(test)]
    pub(crate) fn linking(writer: W) -> Self {
        Self { links: true, ..Self::for_terminal(writer, None) }
    }

    /// The cells, each run of one link's between its OSC 8 and the one that
    /// ends it. A link is never open past its last cell, a failed write
    /// included: what is written next is another cell, the cursor's park or,
    /// after a handover, somebody else's words. Cells with no link go out as
    /// crossterm alone writes them.
    fn write_cells(&mut self, cells: &[(u16, u16, Cell)]) -> io::Result<()> {
        let woven = Arc::clone(&self.woven);
        let told = &lock(&woven).told;
        let link = |c: &(u16, u16, Cell)| told.get(&(c.0, c.1));
        for run in cells.chunk_by(|a, b| link(a) == link(b)) {
            let run_link = link(&run[0]);
            if let Some(l) = run_link {
                self.inner.write_all(l.open().as_bytes())?;
            }
            let drawn = self.inner.draw(run.iter().map(|(x, y, c)| (*x, *y, c)));
            if run_link.is_some() {
                self.inner.write_all(crate::hyperlink::CLOSE.as_bytes())?;
            }
            drawn?;
        }
        Ok(())
    }
}

/// One frame of the board: rendered every time, written only where it
/// differs from the last, and in one synchronized update when it writes
/// anything — a terminal that honours `DECSET 2026` (iTerm2, kitty,
/// ghostty, WezTerm, foot, tmux ≥3.4) shows it whole, and one that does not
/// ignores the two sequences.
pub(crate) fn draw<W: Write>(
    terminal: &mut ratatui::Terminal<Quiet<W>>,
    render: impl FnOnce(&mut ratatui::Frame),
) -> io::Result<()> {
    draw_linked(terminal, |f| {
        render(f);
        Links::default()
    })
}

/// `draw`, of a frame that says which of its cells are links (T-2194). A
/// link the last frame had and this one does not is taken off the screen,
/// its cells written again where nothing else about them changed.
pub(crate) fn draw_linked<W: Write>(
    terminal: &mut ratatui::Terminal<Quiet<W>>,
    render: impl FnOnce(&mut ratatui::Frame) -> Links,
) -> io::Result<()> {
    let backend = terminal.backend_mut();
    backend.framing = true;
    let woven = backend.links.then(|| Arc::clone(&backend.woven));
    let mut area = ratatui::layout::Rect::default();
    let drawn = terminal
        .draw(|f| {
            area = f.area();
            let links = render(f);
            crate::bidi::isolate(f.buffer_mut());
            if let Some(woven) = woven {
                lock(&woven).weave(links, f.buffer_mut());
            }
        })
        .map(drop);
    let backend = terminal.backend_mut();
    if drawn.is_ok() && backend.hidden == Some(true) {
        backend.park(area)?;
    }
    backend.framing = false;
    if std::mem::take(&mut backend.open) {
        queue!(backend.inner, EndSynchronizedUpdate)?;
        Backend::flush(&mut backend.inner)?;
    }
    drawn
}

/// Clear our fullscreen viewport and invalidate ratatui's previous frame.
/// `Terminal::clear` preserves the cursor by querying it (CSI 6n); a slow
/// or non-answering terminal stalls there for up to two seconds. Our next
/// frame places the cursor itself. Resize clears without that round trip;
/// size is a local ioctl. Also used by the intro's no-reply pty test.
pub(crate) fn clear<B: Backend>(terminal: &mut ratatui::Terminal<B>) -> Result<(), B::Error> {
    let size = terminal.size()?;
    terminal.resize(ratatui::layout::Rect::new(0, 0, size.width, size.height))
}

/// A wide glyph's covered columns, written before the glyph (T-540).
///
/// ratatui follows a VS16 emoji (the header's `☕️`) with its covered column
/// whenever that column's symbol changed, and crossterm's backend writes a
/// cell at the column after the last one without moving the cursor. A
/// terminal that drew the emoji two columns wide is already past that
/// column, so the blank and every changed cell after it land one column
/// right — and stay there, mixed with later writes that do move the cursor:
/// the memory chip read `0190GiB` for `0.9GiB`. Written first, every covered
/// column is reached by a cursor move; the glyph then covers it in a terminal
/// that draws it wide and leaves it cleared in one that draws it narrow,
/// which is what ratatui wrote it for.
fn covered_first<'a>(
    cells: impl Iterator<Item = (u16, u16, &'a Cell)>,
) -> Vec<(u16, u16, &'a Cell)> {
    let mut out: Vec<(u16, u16, &Cell)> = Vec::new();
    // Where in `out` the last wide glyph sits, while its columns may follow.
    let mut wide: Option<usize> = None;
    for (x, y, cell) in cells {
        if let Some(at) = wide {
            let (wx, wy, glyph) = out[at];
            if y == wy && x < wx.saturating_add(glyph.cell_width()) {
                out.insert(at, (x, y, cell));
                wide = Some(at + 1);
                continue;
            }
        }
        wide = (cell.cell_width() > 1).then_some(out.len());
        out.push((x, y, cell));
    }
    out
}

/// The same glyph, inks and attributes, and a different underline colour:
/// the one change iTerm2 does not draw.
fn only_underline_colour_differs(was: &Cell, now: &Cell) -> bool {
    was.underline_color != now.underline_color
        && was.symbol() == now.symbol()
        && was.fg == now.fg
        && was.bg == now.bg
        && was.modifier == now.modifier
}

impl<W: Write> Backend for Quiet<W> {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let mut content = covered_first(content);
        let changed = {
            let mut woven = lock(&self.woven);
            woven.told = std::mem::take(&mut woven.wanted);
            std::mem::take(&mut woven.changed)
        };
        if !changed.is_empty() {
            let drawn: std::collections::HashSet<_> =
                content.iter().map(|(x, y, _)| (*x, *y)).collect();
            content.extend(
                changed
                    .iter()
                    .filter(|(x, y, _)| !drawn.contains(&(*x, *y)))
                    .map(|(x, y, c)| (*x, *y, c)),
            );
        }
        if content.is_empty() {
            return Ok(());
        }
        self.begin()?;
        self.at = None;
        let mut cells: Vec<(u16, u16, Cell)> = Vec::new();
        for (x, y, cell) in content {
            if crate::rich::is_block_ref(cell) {
                // Paint the spare column first. It stays blank if the literal
                // advances one column, and the glyph covers it if it advances
                // two. The next diff coordinate is at least two columns from
                // the glyph, so Crossterm repositions before painting there.
                let mut spare = cell.clone();
                spare.set_symbol(" ").set_diff_option(ratatui::buffer::CellDiffOption::None);
                cells.push((x + 1, y, spare));
            }
            if self.shadow.get(&(x, y)).is_some_and(|was| only_underline_colour_differs(was, cell))
            {
                let mut bare = cell.clone();
                bare.modifier.remove(ratatui::style::Modifier::UNDERLINED);
                cells.push((x, y, bare));
            }
            cells.push((x, y, cell.clone()));
            self.shadow.insert((x, y), cell.clone());
        }
        self.write_cells(&cells)
    }

    fn append_lines(&mut self, n: u16) -> io::Result<()> {
        self.begin()?;
        self.at = None;
        self.inner.append_lines(n)
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        if self.hidden == Some(true) {
            return Ok(());
        }
        self.begin()?;
        self.inner.hide_cursor()?;
        self.hidden = Some(true);
        Ok(())
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        if self.hidden == Some(false) {
            return Ok(());
        }
        self.begin()?;
        self.inner.show_cursor()?;
        self.hidden = Some(false);
        Ok(())
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        let position = position.into();
        if self.at == Some(position) {
            return Ok(());
        }
        self.begin()?;
        self.inner.set_cursor_position(position)?;
        self.at = Some(position);
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        self.clear_region(ClearType::All)
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        self.begin()?;
        self.at = None;
        self.shadow.clear();
        // No link is open here (`write_cells`), and none is left on screen.
        lock(&self.woven).told.clear();
        self.inner.clear_region(clear_type)
    }

    fn size(&self) -> io::Result<Size> {
        self.inner.size()
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        self.inner.window_size()
    }

    fn flush(&mut self) -> io::Result<()> {
        Backend::flush(&mut self.inner)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use ratatui::layout::Rect;
    use ratatui::{Terminal, TerminalOptions, Viewport};

    use super::*;

    /// The tty: every byte the backend wrote since the last `take`.
    #[derive(Clone, Default)]
    struct Tty(Rc<RefCell<Vec<u8>>>);

    impl Write for Tty {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Tty {
        fn take(&self) -> String {
            String::from_utf8(std::mem::take(&mut *self.0.borrow_mut())).unwrap()
        }
    }

    const BEGIN: &str = "\x1b[?2026h";
    const END: &str = "\x1b[?2026l";

    /// A fixed viewport: no size query, so no tty is needed.
    fn term() -> (Terminal<Quiet<Tty>>, Tty) {
        let tty = Tty::default();
        let options = TerminalOptions { viewport: Viewport::Fixed(Rect::new(0, 0, 12, 2)) };
        (Terminal::with_options(Quiet::for_terminal(tty.clone(), None), options).unwrap(), tty)
    }

    fn frame(t: &mut Terminal<Quiet<Tty>>, text: &str, cursor: Option<(u16, u16)>) {
        draw(t, |f| {
            f.render_widget(text, f.area());
            if let Some(at) = cursor {
                f.set_cursor_position(at);
            }
        })
        .unwrap();
    }

    #[test]
    fn a_frame_that_changes_nothing_writes_nothing() {
        let (mut t, tty) = term();
        frame(&mut t, "board", None);
        let first = tty.take();
        assert!(first.starts_with(BEGIN) && first.ends_with(END), "{first:?}");
        assert!(first.contains("board") && first.contains("\x1b[?25l"), "{first:?}");
        // The idle board, a hundred ticks: the tab never hears from it.
        for _ in 0..100 {
            frame(&mut t, "board", None);
        }
        assert_eq!(tty.take(), "");
        frame(&mut t, "boarD", None);
        let changed = tty.take();
        assert!(changed.starts_with(BEGIN) && changed.ends_with(END), "{changed:?}");
        assert!(changed.contains('D') && !changed.contains("board"), "only the cell: {changed:?}");
        assert!(!changed.contains("\x1b[?25l"), "still hidden: {changed:?}");
    }

    /// The barrier reaches the terminal, and a row that holds one is as
    /// silent as any other while nothing changes (T-2058).
    #[test]
    fn a_right_to_left_field_is_ended_once_and_then_costs_nothing() {
        let (mut t, tty) = term();
        frame(&mut t, " שלום    12m", None);
        let first = tty.take();
        assert!(first.contains("שלום\u{2800}"), "{first:?}");
        frame(&mut t, " שלום    12m", None);
        assert_eq!(tty.take(), "");
    }

    #[test]
    fn fullscreen_clear_repaints_an_unchanged_frame_after_external_damage() {
        use ratatui::backend::TestBackend;
        let mut terminal = Terminal::new(TestBackend::new(12, 2)).unwrap();
        let paint = |f: &mut ratatui::Frame| f.render_widget("board", f.area());
        terminal.draw(paint).unwrap();
        let expected = terminal.backend().buffer().clone();
        // An escaped write or a handover has invalidated what ratatui
        // remembers. Clearing only the backend would leave this blank.
        terminal.backend_mut().clear().unwrap();
        clear(&mut terminal).unwrap();
        terminal.draw(paint).unwrap();
        assert_eq!(terminal.backend().buffer(), &expected);
    }

    /// A cell whose only change is its underline colour is written twice
    /// (T-696): bare first, then underlined in the new colour — iTerm2
    /// repaints on the attribute and not on the colour alone. A cell that
    /// changes anything else is written once, as ever.
    #[test]
    fn an_underline_colour_change_is_written_as_two_attribute_changes() {
        // This fixture tests colour bytes. Agent shells often set NO_COLOR;
        // crossterm otherwise suppresses the very output asserted below.
        // All byte-colour fixtures use the same override; no env mutation.
        ratatui::crossterm::style::force_color_output(true);
        use ratatui::style::{Color, Modifier, Style};
        use ratatui::text::{Line, Span};
        let (mut t, tty) = term();
        let under =
            |c: Color| Style::default().add_modifier(Modifier::UNDERLINED).underline_color(c);
        let red = Color::Rgb(255, 60, 60);
        let blue = Color::Rgb(60, 60, 255);
        draw(&mut t, |f| f.render_widget(Line::from(Span::styled("ab cd", under(red))), f.area()))
            .unwrap();
        let first = tty.take();
        assert_eq!(first.matches("\x1b[4m").count(), 1, "{first:?}");
        draw(&mut t, |f| f.render_widget(Line::from(Span::styled("ab cd", under(blue))), f.area()))
            .unwrap();
        let recoloured = tty.take();
        // Five cells, each bare then underlined: the underline is taken per
        // cell and dropped before the next (the first bare write starts
        // from nothing, so four drops), and the blue colour rides along.
        assert_eq!(recoloured.matches("\x1b[24m").count(), 4, "{recoloured:?}");
        assert_eq!(recoloured.matches("\x1b[4m").count(), 5, "{recoloured:?}");
        assert!(recoloured.contains("58:2::60:60:255"), "{recoloured:?}");
        assert!(!recoloured.contains("58;"), "ungrouped color components: {recoloured:?}");
        assert!(recoloured.starts_with(BEGIN) && recoloured.ends_with(END), "{recoloured:?}");
        // Unchanged: nothing. A glyph change: once.
        draw(&mut t, |f| f.render_widget(Line::from(Span::styled("ab cd", under(blue))), f.area()))
            .unwrap();
        assert_eq!(tty.take(), "");
        draw(&mut t, |f| f.render_widget(Line::from(Span::styled("ab cD", under(blue))), f.area()))
            .unwrap();
        let glyph = tty.take();
        assert!(glyph.contains('D') && !glyph.contains("\x1b[24m"), "{glyph:?}");
    }

    #[test]
    fn leaving_a_card_on_apple_terminal_keeps_its_text_style_and_plain_underline() {
        ratatui::crossterm::style::force_color_output(true);
        use ratatui::style::{Color, Modifier, Style};
        use ratatui::text::{Line, Span};
        let actual = Tty::default();
        let reference = Tty::default();
        let options = || TerminalOptions { viewport: Viewport::Fixed(Rect::new(0, 0, 24, 2)) };
        let mut apple = Terminal::with_options(
            Quiet::for_terminal(actual.clone(), Some("Apple_Terminal")),
            options(),
        )
        .unwrap();
        let mut plain =
            Terminal::with_options(Quiet::for_terminal(reference.clone(), None), options())
                .unwrap();
        for (frame, focused) in [true, false, false].into_iter().enumerate() {
            let style = Style::default()
                .fg(Color::Rgb(80, 200, 230))
                .bg(if focused { Color::Rgb(65, 40, 75) } else { Color::Rgb(30, 30, 40) })
                .add_modifier(Modifier::UNDERLINED)
                .add_modifier(if focused { Modifier::BOLD } else { Modifier::empty() });
            for (terminal, custom) in [(&mut apple, true), (&mut plain, false)] {
                draw(terminal, |f| {
                    let color = |rgb| if custom { style.underline_color(rgb) } else { style };
                    f.render_widget(
                        Line::from(vec![
                            Span::styled("prepare pro", color(Color::Rgb(41, 46, 107))),
                            Span::styled("duction", color(Color::Rgb(46, 41, 107))),
                        ]),
                        f.area(),
                    );
                })
                .unwrap();
            }
            let bytes = actual.take();
            // Exactly the stream produced without custom underline colors:
            // RGB ink, surface, bold removal, ordinary underline, and cursor.
            assert_eq!(bytes, reference.take(), "frame {frame}");
            assert!(!bytes.contains("\x1b[58"), "{bytes:?}");
            if frame == 2 {
                assert!(bytes.is_empty(), "the settled card stays silent");
            } else {
                assert!(bytes.contains("\x1b[4m"), "ordinary underline remains: {bytes:?}");
                assert!(bytes.contains("38;2;80;200;230"), "RGB ink remains: {bytes:?}");
            }
        }
    }

    #[test]
    fn the_cursor_is_told_only_what_it_was_not_told_last() {
        let (mut t, tty) = term();
        frame(&mut t, "title", Some((2, 1)));
        let first = tty.take();
        assert!(first.contains("\x1b[?25h") && first.ends_with(&format!("\x1b[2;3H{END}")));
        frame(&mut t, "title", Some((2, 1)));
        assert_eq!(tty.take(), "", "same cells, same cursor");
        // A cursor step with no cell changed: the move alone.
        frame(&mut t, "title", Some((3, 1)));
        assert_eq!(tty.take(), format!("{BEGIN}\x1b[2;4H{END}"));
        // A cell drawn moves the terminal's cursor, so it is put back even
        // though the frame asks for the same place.
        frame(&mut t, "titlE", Some((3, 1)));
        let typed = tty.take();
        assert!(typed.contains('E') && typed.ends_with(&format!("\x1b[2;4H{END}")), "{typed:?}");
        // Hidden, it is parked in the corner (T-760).
        frame(&mut t, "titlE", None);
        assert_eq!(tty.take(), format!("{BEGIN}\x1b[?25l\x1b[2;12H{END}"));
        frame(&mut t, "titlE", None);
        assert_eq!(tty.take(), "");
    }

    /// T-760: a hidden cursor rests in the same cell after every frame, so
    /// a spinner's tick never moves the caret macOS hangs its input-source
    /// indicator from.
    #[test]
    fn a_hidden_cursor_rests_in_the_corner_whatever_the_frame_wrote() {
        let (mut t, tty) = term();
        let mut seen = String::new();
        for text in ["⠋ working", "⠙ working", "⠹ working"] {
            frame(&mut t, text, None);
            let bytes = tty.take();
            assert!(bytes.ends_with(&format!("\x1b[2;12H{END}")), "{bytes:?}");
            seen += &bytes;
        }
        assert_eq!(play(&seen, (12, 2))[0], "⠹ working   ");
        // Nothing changed: not a byte, the cursor is already parked.
        frame(&mut t, "⠹ working", None);
        assert_eq!(tty.take(), "");
    }

    /// The tty's bytes played onto a grid as a terminal plays them: `CUP`
    /// places the cursor, any other CSI is ignored, a glyph fills as many
    /// columns as it is wide and moves the cursor past all of them, and a
    /// write into either half of a wide glyph erases the whole of it.
    fn play(bytes: &str, size: (usize, usize)) -> Vec<String> {
        play_with_block_width(bytes, size, 1)
    }

    fn play_with_block_width(
        bytes: &str,
        (width, height): (usize, usize),
        block_width: usize,
    ) -> Vec<String> {
        use unicode_segmentation::UnicodeSegmentation;
        // A covered column is "": the row's concatenation is what shows.
        let mut grid = vec![vec![" ".to_string(); width]; height];
        let (mut x, mut y) = (0, 0);
        let mut rest = bytes;
        while !rest.is_empty() {
            if let Some(csi) = rest.strip_prefix("\x1b[") {
                let end = csi.find(|c: char| ('@'..='~').contains(&c)).unwrap();
                if csi[end..].starts_with('H') {
                    let mut at = csi[..end].split(';').map(|n| n.parse::<usize>().unwrap_or(1));
                    y = at.next().unwrap_or(1) - 1;
                    x = at.next().unwrap_or(1) - 1;
                }
                rest = &csi[end + 1..];
                continue;
            }
            let run = rest.find('\x1b').unwrap_or(rest.len());
            for g in rest[..run].graphemes(true) {
                let w = if matches!(g, "▁" | "▂") {
                    block_width
                } else {
                    unicode_width::UnicodeWidthStr::width(g).max(1)
                };
                let row = &mut grid[y];
                if row[x].is_empty() {
                    row[x - 1] = " ".into();
                }
                if row.get(x + w).is_some_and(String::is_empty) {
                    row[x + w] = " ".into();
                }
                row[x] = g.into();
                for covered in &mut row[x + 1..x + w] {
                    covered.clear();
                }
                x += w;
            }
            rest = &rest[run..];
        }
        grid.into_iter().map(|row| row.concat()).collect()
    }

    /// T-540: the header's `☕️` moved onto a column that held text and the
    /// chip after it read `0190GiB`. ratatui follows a VS16 emoji with its
    /// covered column whenever that column changed, and crossterm writes a
    /// cell one past the last without moving the cursor — so the blank and
    /// every changed cell after it landed one column right.
    #[test]
    fn a_cell_after_an_emoji_lands_in_its_own_column() {
        let (mut t, tty) = term();
        frame(&mut t, "abcdefghij", None);
        let mut seen = tty.take();
        frame(&mut t, "☕️bcdefghi", None);
        seen += &tty.take();
        assert_eq!(play(&seen, (12, 2))[0], "☕️bcdefghi  ");
        // And back: the text that replaces it writes over both columns.
        frame(&mut t, "xyzdefghi", None);
        seen += &tty.take();
        assert_eq!(play(&seen, (12, 2))[0], "xyzdefghi   ");
    }

    #[test]
    fn a_transcript_block_at_the_right_edge_repaints_without_moving_its_neighbour() {
        use ratatui::widgets::Paragraph;

        let (mut terminal, tty) = term();
        let theme = crate::theme::Theme::new(
            crate::theme::Flavor::Graphite,
            crate::theme::Profile::TrueColor,
        );
        let mut seen = String::new();
        for (source, narrow, wide) in [
            ("previous edgeword XY", "edgeword XY|", "edgeword XY|"),
            ("previous edgeword `▂`", "edgeword ▂ |", "edgeword ▂|"),
            ("previous edgeword `▁`", "edgeword ▁ |", "edgeword ▁|"),
            ("previous edgeword", "edgeword   |", "edgeword   |"),
            ("previous edge `▂`, a", "edge ▂ , a |", "edge ▂, a |"),
            ("previous edge `▁`, b", "edge ▁ , b |", "edge ▁, b |"),
        ] {
            let rows = crate::rich::render_all(source, 11, &theme, crate::rich::Newline::Space);
            draw(&mut terminal, |f| {
                f.render_widget(Paragraph::new(rows), Rect::new(0, 0, 11, 2));
                f.render_widget("|", Rect::new(11, 0, 1, 1));
                f.render_widget("|", Rect::new(11, 1, 1, 1));
                crate::rich::finish_block_refs(f.buffer_mut());
            })
            .unwrap();
            seen += &tty.take();
            assert_eq!(play(&seen, (12, 2)), ["previous   |", narrow]);
            assert_eq!(play_with_block_width(&seen, (12, 2), 2), ["previous   |", wide]);
        }
    }

    #[test]
    fn a_clear_outside_a_frame_opens_no_synchronized_update() {
        let (mut t, tty) = term();
        frame(&mut t, "board", Some((1, 0)));
        tty.take();
        t.backend_mut().clear_region(ClearType::All).unwrap();
        let cleared = tty.take();
        assert!(!cleared.contains(BEGIN) && !cleared.contains(END), "{cleared:?}");
        // The clear may have moved the cursor: the next frame places it.
        frame(&mut t, "board", Some((1, 0)));
        assert_eq!(tty.take(), format!("{BEGIN}\x1b[1;2H{END}"));
    }

    /// A backend told of links, on 12x3.
    fn linking() -> (Terminal<Quiet<Tty>>, Tty) {
        let tty = Tty::default();
        let options = TerminalOptions { viewport: Viewport::Fixed(Rect::new(0, 0, 12, 3)) };
        (Terminal::with_options(Quiet::linking(tty.clone()), options).unwrap(), tty)
    }

    /// `rows`, with each `(url, cells)` a link.
    fn linked(t: &mut Terminal<Quiet<Tty>>, rows: &[&str], links: &[(&str, &[(u16, u16)])]) {
        draw_linked(t, |f| {
            for (y, row) in rows.iter().enumerate() {
                f.render_widget(*row, Rect::new(0, y as u16, 12, 1));
            }
            let mut out = Links::default();
            for (url, cells) in links {
                out.add(url, cells.iter().map(|&at| Position::from(at)));
            }
            out
        })
        .unwrap();
    }

    fn span(y: u16, xs: std::ops::Range<u16>) -> Vec<(u16, u16)> {
        xs.map(|x| (x, y)).collect()
    }

    /// The terminal's side of OSC 8: which address each cell written was
    /// written under, by where the cursor stood. No link may be open where
    /// the bytes end, nor where the cursor is shown, hidden or parked.
    fn replay(bytes: &str, on: &mut HashMap<(u16, u16), String>) {
        use unicode_segmentation::UnicodeSegmentation;
        let (mut x, mut y, mut open) = (0u16, 0u16, None::<String>);
        let mut rest = bytes;
        while !rest.is_empty() {
            if let Some(osc) = rest.strip_prefix("\x1b]8;") {
                let (body, tail) = osc.split_once("\x1b\\").expect("ended");
                let (params, url) = body.split_once(';').unwrap();
                assert!(url.is_empty() || (open.is_none() && params.starts_with("id=")));
                open = (!url.is_empty()).then(|| format!("{params} {url}"));
                rest = tail;
            } else if let Some(csi) = rest.strip_prefix("\x1b[") {
                let end = csi.find(|c: char| ('@'..='~').contains(&c)).unwrap();
                match &csi[end..=end] {
                    "H" => {
                        let (row, col) = csi[..end].split_once(';').unwrap();
                        (y, x) = (row.parse::<u16>().unwrap() - 1, col.parse::<u16>().unwrap() - 1);
                    }
                    "J" => on.clear(),
                    "h" | "l" => assert_eq!(open, None, "a mode set inside a link"),
                    _ => {}
                }
                rest = &csi[end + 1..];
            } else {
                let g = rest.graphemes(true).next().unwrap();
                match &open {
                    Some(l) => on.insert((x, y), l.clone()),
                    None => on.remove(&(x, y)),
                };
                x += unicode_width::UnicodeWidthStr::width(g).max(1) as u16;
                rest = &rest[g.len()..];
            }
        }
        assert_eq!(open, None, "left open");
    }

    const URL: &str = "https://a.test/long/way";

    #[test]
    fn a_link_on_two_rows_is_one_id_and_closed_before_the_next_cell() {
        let (mut t, tty) = linking();
        let rows = ["see https:/|", "/a.test x  |", "end"];
        let cells: Vec<_> = span(0, 4..11).into_iter().chain(span(1, 0..7)).collect();
        linked(&mut t, &rows, &[(URL, &cells)]);
        let bytes = tty.take();
        let mut on = HashMap::new();
        replay(&bytes, &mut on);
        let mut told: Vec<_> = on.keys().copied().collect();
        told.sort_by_key(|&(x, y)| (y, x));
        assert_eq!(told, cells, "{bytes:?}");
        let ids: std::collections::HashSet<_> = on.values().collect();
        assert_eq!(ids.len(), 1, "{ids:?}");
        assert!(ids.iter().all(|l| l.ends_with(&format!(" {URL}"))));
        assert!(bytes.starts_with(BEGIN) && bytes.ends_with(END), "{bytes:?}");
        // T-496: the same frame, the same links, no bytes.
        for _ in 0..100 {
            linked(&mut t, &rows, &[(URL, &cells)]);
        }
        assert_eq!(tty.take(), "");
    }

    #[test]
    fn a_link_that_changes_under_the_same_words_is_written_again() {
        let (mut t, tty) = linking();
        let mut on = HashMap::new();
        let rows = ["ab https c"];
        let cells = span(0, 3..8);
        let mut step = |links: &[(&str, &[(u16, u16)])]| {
            linked(&mut t, &rows, links);
            let bytes = tty.take();
            replay(&bytes, &mut on);
            (bytes, on.clone())
        };
        assert_eq!(step(&[(URL, &cells)]).1.len(), 5);
        // To another address.
        let (bytes, now) = step(&[("https://b.test", &cells)]);
        assert!(bytes.contains("https") && !bytes.contains("ab"), "only its cells: {bytes:?}");
        assert!(now.len() == 5 && now.values().all(|l| l.ends_with(" https://b.test")));
        // Shorter: the cells it left are written bare.
        assert_eq!(step(&[("https://b.test", &cells[..2])]).1.len(), 2);
        // Gone.
        let (bytes, now) = step(&[]);
        assert!(now.is_empty() && !bytes.contains("\x1b]8;id="), "{bytes:?}");
        assert_eq!(step(&[]).0, "");
        // And back over words that never changed.
        assert_eq!(step(&[(URL, &cells)]).1.len(), 5);
    }

    /// A dialog over part of a link: the covered cells carry none, and when
    /// it closes they do again.
    #[test]
    fn a_covered_link_comes_back_when_the_cover_goes() {
        let (mut t, tty) = linking();
        let mut on = HashMap::new();
        let cells = span(0, 0..10);
        linked(&mut t, &["https://ab"], &[(URL, &cells)]);
        linked(&mut t, &["http[box]b"], &[(URL, &[(0, 0), (1, 0), (2, 0), (3, 0), (9, 0)])]);
        replay(&tty.take(), &mut on);
        assert!((4..9).all(|x| !on.contains_key(&(x, 0))) && on.len() == 5, "{on:?}");
        linked(&mut t, &["https://ab"], &[(URL, &cells)]);
        replay(&tty.take(), &mut on);
        assert_eq!(on.len(), 10);
    }

    /// A wide glyph's second column is never written on its own: it would
    /// take the glyph with it.
    #[test]
    fn a_wide_glyphs_link_leaves_the_glyph() {
        let (mut t, tty) = linking();
        let cells = span(0, 0..5);
        linked(&mut t, &["界x界"], &[]);
        let mut seen = tty.take();
        linked(&mut t, &["界x界"], &[(URL, &cells)]);
        let bytes = tty.take();
        assert!(bytes.contains("\x1b]8;id="), "{bytes:?}");
        // `play` reads no OSC, and the letters are what it is asked.
        let bare: String = bytes
            .split("\x1b]8;")
            .enumerate()
            .map(|(i, part)| if i == 0 { part } else { part.split_once("\x1b\\").unwrap().1 })
            .collect();
        seen += &bare;
        assert_eq!(play(&seen, (12, 3))[0], "界x界       ");
    }

    #[test]
    fn a_terminal_not_told_of_links_gets_the_bytes_it_always_did() {
        let (mut plain, plain_tty) = term();
        let (mut t, tty) = term();
        frame(&mut plain, "see https", None);
        draw_linked(&mut t, |f| {
            f.render_widget("see https", f.area());
            let mut links = Links::default();
            links.add(URL, span(0, 4..9).into_iter().map(Position::from));
            links
        })
        .unwrap();
        let bytes = tty.take();
        assert_eq!(bytes, plain_tty.take());
        assert!(!bytes.contains("\x1b]"), "{bytes:?}");
    }

    #[test]
    fn an_address_with_a_control_in_it_is_never_written() {
        let (mut t, tty) = linking();
        for url in [
            "https://a.test/\x1b\\\x1b]0;x",
            "https://a.test/\x07",
            "https://a.test/\r\n",
            "ftp://a",
        ] {
            linked(&mut t, &["https"], &[(url, &span(0, 0..5))]);
        }
        let bytes = tty.take();
        assert!(!bytes.contains("\x1b]") && !bytes.contains('\x07'), "{bytes:?}");
    }

    /// A clear takes the links off the screen, so the next frame says them
    /// again; the clear itself opens and closes none.
    #[test]
    fn a_clear_forgets_the_links() {
        let (mut t, tty) = linking();
        let cells = span(0, 0..5);
        linked(&mut t, &["https"], &[(URL, &cells)]);
        tty.take();
        t.resize(Rect::new(0, 0, 12, 3)).unwrap();
        assert!(!tty.take().contains("\x1b]8;"));
        linked(&mut t, &["https"], &[(URL, &cells)]);
        let mut on = HashMap::new();
        replay(&tty.take(), &mut on);
        assert_eq!(on.len(), 5);
    }
}
