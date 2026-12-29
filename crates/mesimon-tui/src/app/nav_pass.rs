//! Ready navigation shares a frame (T-2153). A flick of the wheel or a held
//! arrow queues reports faster than a long page draws, and a frame for each
//! left the page moving for seconds after the hand had stopped. So a tick
//! that reads one step takes the steps already waiting behind it, each
//! applied in full and in order: an edge clamps, a turn turns back and a
//! list skips its headings exactly where they would have a frame at a time.
//!
//! Only steps that need nothing from a frame not yet drawn share one.
//! Everything else ends the pass and is the next tick's own event, so a row
//! is on screen before a key or a click acts on it.
use super::*;

/// The most reports one pass takes.
const PASS_EVENTS: usize = 256;
/// How long a pass takes them for, at the least (`App::pass_for`).
pub(super) const PASS_FOR: Duration = Duration::from_millis(4);
/// While input keeps arriving, frames are this far apart.
const FRAME_EVERY: Duration = Duration::from_millis(16);

/// What the wheel moves where the pointer is, as the last frame drew it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum WheelOn {
    /// A dialog's list, or the cost history's pages.
    List,
    /// A board column's cards.
    Column(usize),
    /// The page's conversation, under a field that has the keys.
    Preview,
    /// An open hand's words, longer than their room.
    Detail,
    Rail,
    Commits,
    /// The screen's reading zone.
    Pager,
}

/// How a step was asked for. The letters and the arrows are two things on a
/// full-screen page and over an open hand, so they never share a pass.
#[derive(Clone, Copy, PartialEq, Debug)]
enum By {
    Arrows,
    Letters,
    Pages,
    Wheel(WheelOn),
}

/// What a pass moves. The next step joins only where all of it still holds.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct NavRun {
    by: By,
    scope: Scope,
    mode: std::mem::Discriminant<Mode>,
    screen: std::mem::Discriminant<Screen>,
    ticket: Option<ulid::Ulid>,
    /// The rail's row, for a step that does not walk the rail: reading on
    /// from a raised hand moves the cursor to its session, another page.
    row: Option<usize>,
    /// Whether the cursor stands on a raised hand.
    on_hand: bool,
    /// The board's column under the cursor, and whether it is on a card
    /// there: the frame that draws it in another column, or on a header,
    /// begins that column's scroll. Then whether that is `Add a crown`,
    /// which no column scrolls to.
    column: Option<(usize, bool, bool)>,
    /// Which way a list is walked. Its window moves no more than its cursor
    /// needs, so the row a walk turns back on is drawn, or the window would
    /// not have reached it. A reading zone's place is a number, and the
    /// rail's window moves with each step (`App::rail_top`): both turn
    /// within a pass.
    down: Option<bool>,
}

/// One ready report, as a pass sees it.
enum Report {
    /// Moves nothing a step reads: the pointer, a key coming up, and the
    /// sideways wheel a trackpad sends along with the other.
    Aside,
    Step(NavRun),
    Other,
}

/// The surfaces whose up, down and page keys only move, by what the app
/// already knows. Left out, and so still a frame for each step: fields; an
/// open proposal, whose lines scroll by what the last frame measured; setup
/// and the tour, where a step starts something; and Remote Control, where
/// `up` can copy.
pub(crate) fn only_moves(scope: Scope) -> bool {
    matches!(
        scope,
        Scope::Board
            | Scope::Ticket
            | Scope::Diff
            | Scope::Releases
            | Scope::Reader
            | Scope::Answer
            | Scope::Menu
            | Scope::Drawer
            | Scope::Archived
            | Scope::Theme
            | Scope::Settings
            | Scope::Sections
            | Scope::Prompts
            | Scope::Links
            | Scope::PageList
            | Scope::Summary
            | Scope::PullRequests
            | Scope::ColumnSettings
            | Scope::Sharing
            | Scope::Tiers
            | Scope::TierEdit
            | Scope::Helpers
            | Scope::HelperEdit
            | Scope::Boards
            | Scope::Import
            | Scope::Usage
            | Scope::CrownOffer
            | Scope::CrownPlaybook
            | Scope::Cost
    )
}

impl App {
    fn report(&self, ev: &TermEvent) -> Report {
        let (by, down) = match ev {
            TermEvent::Mouse(m) => match m.kind {
                MouseEventKind::Moved
                | MouseEventKind::ScrollLeft
                | MouseEventKind::ScrollRight => return Report::Aside,
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                    let down = m.kind == MouseEventKind::ScrollDown;
                    match self.wheel_on((m.column, m.row)).filter(|_| self.prefs.mouse) {
                        Some(WheelOn::Column(ci)) if self.nears_table_edge(ci, down) => {
                            return Report::Other
                        }
                        Some(on) => (By::Wheel(on), down),
                        None => return Report::Other,
                    }
                }
                _ => return Report::Other,
            },
            TermEvent::Key(k) if k.kind == KeyEventKind::Release => return Report::Aside,
            TermEvent::Key(k) if k.modifiers.is_empty() => match k.code {
                KeyCode::Up => (By::Arrows, false),
                KeyCode::Down => (By::Arrows, true),
                KeyCode::Char('k') => (By::Letters, false),
                KeyCode::Char('j') => (By::Letters, true),
                KeyCode::PageUp => (By::Pages, false),
                KeyCode::PageDown => (By::Pages, true),
                _ => return Report::Other,
            },
            _ => return Report::Other,
        };
        let scope = self.scope();
        // The wheel over the page's ask field, and over the search's
        // results, moves what no key typed there does.
        let under_field = match by {
            By::Wheel(WheelOn::Preview) => true,
            By::Wheel(WheelOn::List) => scope == Scope::Search,
            _ => false,
        };
        let held = self.help
            || self.copying()
            || self.pending_chord().is_some()
            || self.merge_dialog.is_some()
            || self.tag_armed.is_some()
            || self.undo_armed.is_some()
            || self.layout_pause.is_some()
            || (self.text_field() && !under_field);
        if held || !(only_moves(scope) || under_field) {
            return Report::Other;
        }
        let walks = self.walks_rail(by, scope);
        let reads = matches!(by, By::Wheel(WheelOn::Preview | WheelOn::Detail | WheelOn::Pager));
        let page = match self.screen {
            Screen::Ticket { ticket, rail_idx } => Some((ticket, rail_idx)),
            _ => None,
        };
        Report::Step(NavRun {
            by,
            scope,
            mode: std::mem::discriminant(&self.mode),
            screen: std::mem::discriminant(&self.screen),
            ticket: page.map(|(ticket, _)| ticket),
            row: page.filter(|_| !walks).map(|(_, row)| row),
            on_hand: page.is_some() && self.rail_hand().is_some(),
            column: matches!(self.screen, Screen::Board)
                .then(|| (self.cursor_col, self.cursor_row.is_some(), self.at_crown_card())),
            down: (!reads && !walks).then_some(down),
        })
    }

    /// In the table every column scrolls in one window, so near a column's
    /// end another's rows may come under a pointer that holds still: which
    /// column the wheel is on there is the next frame's to say.
    fn nears_table_edge(&self, ci: usize, down: bool) -> bool {
        if !self.table_view() {
            return false;
        }
        let n = self.columns().get(ci).map_or(0, |name| self.board.column_tickets(name).len());
        let ahead = match self.cursor_row.filter(|_| ci == self.cursor_col) {
            Some(row) if down => n.saturating_sub(row + 1),
            Some(row) => row,
            None => 0,
        };
        ahead <= WHEEL_ROWS as usize
    }

    fn walks_rail(&self, by: By, scope: Scope) -> bool {
        scope == Scope::Ticket
            && match by {
                By::Arrows | By::Wheel(WheelOn::Rail) => true,
                By::Letters => !self.page_full(),
                _ => false,
            }
    }

    /// Whether the step waits for the frame of the ones before it. Walking
    /// into the raised hands keeps the place read on the row being left, and
    /// that row has none until it was drawn. Walking onto `Add a crown`
    /// leaves its column scrolled to the ticket over it, as drawn.
    fn waits_for_its_row(&self, run: &NavRun, ev: &TermEvent) -> bool {
        if run.column.is_some() {
            let reach = if matches!(run.by, By::Wheel(_)) { WHEEL_ROWS as usize } else { 1 };
            let row = self.cursor_row.map_or(0, |row| row + 1);
            let card = self.crown_card_row().filter(|(ci, _)| *ci == self.cursor_col);
            return run.down == Some(true) && card.is_some_and(|(_, at)| row + reach > at);
        }
        if !self.walks_rail(run.by, run.scope) || self.page_full() {
            return false;
        }
        let Screen::Ticket { ticket, rail_idx } = self.screen else { return false };
        let down = match ev {
            TermEvent::Key(k) => matches!(k.code, KeyCode::Down | KeyCode::Char('j')),
            TermEvent::Mouse(m) => m.kind == MouseEventKind::ScrollDown,
            _ => return false,
        };
        let rows = self.rail_rows(ticket);
        let next = rows.get(step(rail_idx, rows.len(), down));
        matches!(next, Some(RailRow::Hand(_))) != run.on_hand
    }

    /// Whether the loop is about to do something other than draw and read:
    /// hand the terminal to a pane, an editor or the shell, or leave. What is
    /// typed behind that is not the board's, so nothing more is read.
    pub(super) fn hands_over(&self) -> bool {
        self.quit
            || self.force_redraw
            || self.pending_reexec
            || self.pending_switch.is_some()
            || self.pending_suspend
            || self.pending_attach.is_some()
            || self.pending_external_edit.is_some()
            || self.pending_open.is_some()
    }

    /// The board has the terminal back: what was typed meanwhile, read ahead
    /// or not, was not typed at it.
    pub(crate) fn drain_input(&mut self) {
        self.queued_event = None;
        // A test has no terminal (`terminal_event`).
        if !cfg!(test) {
            crate::handover::drain_stdin();
        }
    }

    /// Whether the next step may cross rows the conversation still has from
    /// another width (T-2073). How many they are at this one is the next
    /// frame's to say, so the count would end on another line.
    fn nears_loose(&self, run: &NavRun) -> bool {
        let v = self.preview.view.get();
        let Some((key, drawn)) = v.key.and_then(|key| Some((key, self.preview.drawn_rows(key)?)))
        else {
            return false;
        };
        let reach = match run.by {
            By::Pages => v.page,
            By::Wheel(_) => WHEEL_ROWS as usize,
            By::Arrows | By::Letters => 1,
        };
        let window = v.offset..v.offset + drawn.len();
        self.ticket_page().is_some() && crate::ui::holds_loose(self, key, &window, reach)
    }

    /// Whether the step just taken left the app where another may follow it
    /// with no frame between.
    fn still_moving(&self, run: &NavRun, ev: &TermEvent) -> bool {
        // The arrows full screen go on from the hand they landed on. With
        // none, they start from the rows on screen (`walk_hands`).
        let landed = !(self.page_full() && run.by == By::Arrows) || self.hand_reveal.get();
        landed
            && !self.nears_loose(run)
            && !(self.page_doc_stale.get() && self.ticket_page().is_some())
            && matches!(self.report(ev), Report::Step(now) if now == *run)
    }

    /// Handle `first`, and with it the navigation already waiting behind it.
    /// The first report that does not belong is kept for the next tick
    /// (`queued_event`). Returns whether the screen changed.
    pub(super) fn nav_pass(
        &mut self,
        first: TermEvent,
        mut read: impl FnMut(Duration) -> Result<Option<TermEvent>>,
    ) -> Result<bool> {
        let start = Instant::now();
        let slot = self.frame_at.map_or(start, |at| at + FRAME_EVERY);
        let until = slot.max(start + self.pass_for);
        let mut run: Option<NavRun> = None;
        let (mut changed, mut stepped, mut pointed) = (false, false, false);
        let mut report = self.report(&first);
        let mut ev = first;
        let mut taken = 0;
        loop {
            taken += 1;
            let acted = self.on_event(ev.clone())?;
            changed |= acted;
            match report {
                Report::Aside => {
                    pointed |= matches!(ev, TermEvent::Mouse(m) if m.kind == MouseEventKind::Moved)
                }
                Report::Step(now) => {
                    stepped |= acted;
                    // A key takes the hover down.
                    pointed &= matches!(ev, TermEvent::Mouse(_));
                    if !self.still_moving(&now, &ev) {
                        break;
                    }
                    run = Some(now);
                }
                Report::Other => break,
            }
            if self.hands_over() {
                break;
            }
            // A pointer sweep has read one past itself (`next_event`).
            let next = match self.queued_event.take() {
                Some(next) => Some(next),
                None => read(Duration::ZERO)?,
            };
            let Some(next) = next else { break };
            report = self.report(&next);
            let joins = match &report {
                Report::Aside => true,
                Report::Step(now) => {
                    run.is_none_or(|was| was == *now)
                        && !(stepped && self.waits_for_its_row(now, &next))
                }
                Report::Other => false,
            };
            if !joins || taken >= PASS_EVENTS || Instant::now() >= until {
                self.queued_event = Some(next);
                break;
            }
            ev = next;
        }
        self.hover_due |= pointed && stepped;
        Ok(changed)
    }

    /// Input was waiting when this frame was asked for: what nobody sees
    /// waits too (`ui::ticket::lay_ahead`).
    pub(crate) fn input_waiting(&self) -> bool {
        self.queued_event.is_some()
    }

    /// The pointer moved in a pass that also moved the page: what it rests
    /// on is what the pass's frame drew there. Returns whether that is
    /// something else.
    pub(super) fn settle_hover(&mut self) -> bool {
        if !std::mem::take(&mut self.hover_due) || !self.mouse_answers() {
            return false;
        }
        self.pointer.get().is_some_and(|at| self.arcade.borrow().is_none() && self.hover_at(at))
    }
}
