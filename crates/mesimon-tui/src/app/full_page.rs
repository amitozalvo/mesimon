//! The ticket page's preview full screen (T-2029): `tab` takes the rail
//! away and the conversation has the whole width, so a drag marks its words
//! and nothing beside them. The rail's cursor stays the page's one cursor:
//! it is on the session read or on the raised hand lit in it, so every key
//! a hand or a session has works as it does beside the rail.
use super::hand_open::HAND_GROW_MS;
use super::*;
use ulid::Ulid;

#[derive(Default)]
pub(crate) struct FullPage {
    /// The ticket whose preview is full screen: kept over its diff and its
    /// agent's pane, let go on the board and by another page.
    pub on: Option<Ulid>,
    pub slide: Cell<Option<Slide>>,
    /// The layout a frame of the slide draws under the page's own.
    pub under: Cell<Option<bool>>,
    /// The layout the slide is leaving, as its first frame drew it.
    pub shot: std::cell::RefCell<Option<Shot>>,
    /// The window as last drawn, which says whether the rail has room
    /// beside the preview; zero before the first frame.
    pub window: Cell<(u16, u16)>,
    /// The page's rows between its header and its footer, and the first
    /// column that is the rail's where it has one.
    pub body: Cell<ratatui::layout::Rect>,
    pub rail_x: Cell<u16>,
    /// The `raised hand` pills this frame drew: a lit hand's page recedes
    /// around them.
    pub pills: Cell<[Option<ratatui::layout::Rect>; 2]>,
    /// The hands this frame laid out where the session has no conversation
    /// to place them in: the pager key they are drawn under, and each one's
    /// rows. `None` where a conversation holds them (`Composed::heads`).
    pub laid: std::cell::RefCell<Option<LaidHands>>,
    /// The person's message `h` `l` last went to (T-2035).
    pub walked: Cell<Option<super::message_walk::Walked>>,
}

pub(crate) type LaidHands = (u64, Vec<(String, std::ops::Range<usize>)>);

/// A page drawn once for the slide, and the shin that stood on it.
pub(crate) struct Shot {
    pub page: ratatui::buffer::Buffer,
    pub mascot: Option<crate::creature::Drawn>,
    /// The pane of the ticket's terminal as the page showed it. Once the
    /// ticket has another or none, the page is of a shell that is gone.
    pub pane_key: Option<String>,
}

/// The rail sliding off the page or back onto it, on the app's clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Slide {
    pub ticket: Ulid,
    pub opening: bool,
    /// When it began: `None` until its first frame is drawn, so the time
    /// that frame takes to wrap a long conversation is not lost to it.
    pub at_ms: Option<u64>,
    /// How far off the page the rail was when it began, 0 to 1: a press
    /// mid-slide turns it round where it is.
    pub from: f32,
}

impl Slide {
    /// How far off the page the rail is at `now`, eased out; `None` once it
    /// has arrived.
    pub fn off_at(&self, now: u64) -> Option<f32> {
        let since = self.at_ms.map_or(0, |at| now.saturating_sub(at));
        let t = since as f32 / HAND_GROW_MS as f32;
        let to = if self.opening { 1.0 } else { 0.0 };
        (t < 1.0).then_some(self.from + (to - self.from) * (1.0 - (1.0 - t) * (1.0 - t)))
    }
}

/// A raised hand of the conversation the preview shows, and its head's row
/// in it as last laid out.
pub(crate) struct PreviewHand {
    pub id: String,
    pub row: usize,
}

impl App {
    /// Whether the page draws its preview full screen.
    pub(crate) fn page_full(&self) -> bool {
        let page = self.ticket_page();
        let on = || self.full_page.on == page || self.page_forced();
        page.is_some() && self.full_page.under.get().unwrap_or_else(on)
    }

    /// The window has no room for the rail beside the preview (T-2180): a
    /// ticket page is full screen in it, whatever `tab` last said.
    pub(crate) fn page_forced(&self) -> bool {
        let (w, h) = self.full_page.window.get();
        w > 0 && crate::ui::page_is_small(w, h)
    }

    /// The frame about to be drawn is `area`'s. Where that takes the page's
    /// rail away or gives it back, the places kept by the other layout's
    /// rows, and a press held on it, are let go, as `tab` does.
    pub(crate) fn fit_page(&self, area: ratatui::layout::Rect) {
        let was = self.page_full();
        self.full_page.window.set((area.width, area.height));
        if self.page_forced() {
            self.full_page.slide.take();
            self.full_page.shot.take();
        }
        if self.page_full() != was {
            self.let_go_press();
            self.visit_reads.borrow_mut().clear();
            if let Some(p) = self.hand_pin.borrow_mut().as_mut() {
                p.placement = None;
            }
            self.ctx_dirty();
        }
    }

    /// `tab`, and `esc` on the way back.
    pub(crate) fn toggle_full_page(&mut self) {
        let Some(ticket) = self.ticket_page().filter(|_| !self.page_forced()) else { return };
        let opening = !self.page_full();
        let from = self.full_slide().map_or(if opening { 0.0 } else { 1.0 }, |(off, _)| off);
        self.full_page.on = opening.then_some(ticket);
        let slide = Slide { ticket, opening, at_ms: None, from };
        self.full_page.slide.set(self.page_motion().then_some(slide));
        self.preview.glide.set(None);
        self.full_page.walked.set(None);
        self.let_go_press();
        // Rows of the layout left behind mean nothing in this one.
        self.visit_reads.borrow_mut().clear();
        // The lit hand keeps its row on the screen: the window starts one
        // row lower full screen, under the pill's.
        if let Some(p) = self.hand_pin.borrow_mut().as_mut().and_then(|p| p.placement.as_mut()) {
            let moved = |row: usize| if opening { row.saturating_sub(1) } else { row + 1 };
            (p.row, p.preferred_row) = (moved(p.row), moved(p.preferred_row));
        }
        // With no conversation the hands are a document of their own full
        // screen: the lit one is brought into it.
        let unread = self
            .preview_session()
            .is_some_and(|s| !self.page_composed.borrow().contains_key(&s.id));
        if opening && unread && self.rail_hand().is_some() {
            self.reveal_hand();
        }
        self.ctx_dirty();
    }

    /// A press, or a drag begun, on a layout that is gone: its release is
    /// nobody's, whatever now stands under the pointer.
    pub(crate) fn let_go_press(&self) {
        self.press_at.set(None);
        self.selection.set(None);
        self.select_word.set(false);
        self.last_click.set(None);
        self.selected_text.borrow_mut().clear();
    }

    /// How far off the page the rail is while it slides, and whether it is
    /// leaving; `None` when it stands.
    pub(crate) fn full_slide(&self) -> Option<(f32, bool)> {
        let s = self.full_page.slide.get()?;
        if self.ticket_page() != Some(s.ticket) || (self.full_page.on.is_some()) != s.opening {
            return None;
        }
        s.off_at((self.now)()).map(|off| (off, s.opening))
    }

    /// Whether the slide has no frame drawn yet.
    pub(crate) fn slide_starts(&self) -> bool {
        self.full_page.slide.get().is_some_and(|s| s.at_ms.is_none())
    }

    /// The slide's first frame is on screen: its clock starts.
    pub(crate) fn slide_drawn(&self) {
        if let Some(s) = self.full_page.slide.get().filter(|s| s.at_ms.is_none()) {
            self.full_page.slide.set(Some(Slide { at_ms: Some((self.now)()), ..s }));
        }
    }

    /// Ends the slide whose kept page shows a terminal the ticket no longer
    /// has: a board that landed since put another there, or none, and `x`
    /// acts on that one. The draw asks, not the board's landing, so the
    /// mouse waits for the frame that shows the page as it is.
    pub(crate) fn drop_stale_slide(&self, ticket: Ulid) {
        let stale = self
            .full_page
            .shot
            .borrow()
            .as_ref()
            .is_some_and(|s| s.pane_key != self.pane_of(ticket));
        if stale {
            self.full_page.slide.take();
            self.full_page.shot.take();
            self.ctx_dirty();
        }
    }

    /// The pane of the ticket's terminal, once it is read.
    pub(crate) fn pane_of(&self, ticket: Ulid) -> Option<String> {
        self.terminal_of(ticket)?.pane_key.clone()
    }

    /// The slide over at once, as its last frame leaves it: whether one was
    /// on.
    pub(crate) fn end_full_slide(&mut self) -> bool {
        let on = self.full_page.slide.take().is_some();
        if on {
            self.full_page.shot.take();
            self.ctx_dirty();
        }
        on
    }

    /// The session whose conversation the preview shows: the cursor's, or
    /// its hand's asker.
    pub(crate) fn preview_session(&self) -> Option<&mesimon_core::board::SessionRecord> {
        match self.rail_row()? {
            RailRow::Session(s) => Some(s),
            RailRow::Hand(_) => self.hand_asker(self.ticket_page()?, &self.rail_hand()?.0),
            _ => None,
        }
    }

    /// That session's hands that still wait on the person, top to bottom in
    /// its conversation. No other session's: a hand is read where it was
    /// raised.
    pub(crate) fn preview_hands(&self) -> Vec<PreviewHand> {
        let (Some(ticket), Some(session)) = (self.ticket_page(), self.preview_session()) else {
            return Vec::new();
        };
        let Some(t) = self.board.ticket(ticket) else { return Vec::new() };
        let waits = |id: &str| t.open_hands.iter().any(|h| h.id == id && self.hand_needs_you(h));
        let mut hands: Vec<PreviewHand> = self
            .visit_hands(ticket)
            .into_iter()
            .filter(|h| waits(&h.id))
            .filter(|h| self.hand_asker(ticket, h).is_some_and(|s| s.id == session.id))
            .map(|h| {
                let row = self.hand_head(session.id, &h.id).map_or(0, |(_, row)| row);
                PreviewHand { id: h.id, row }
            })
            .collect();
        hands.sort_by_key(|h| h.row);
        hands
    }

    /// The document hand `id`'s head is laid out in, and its row there: in
    /// `session`'s conversation, or among the hands drawn in place of one.
    fn hand_head(&self, session: uuid::Uuid, id: &str) -> Option<(u64, usize)> {
        let of = |key: u64, heads: &[(String, std::ops::Range<usize>)]| {
            let row = heads.iter().find(|(h, _)| h == id)?.1.start;
            Some((key, self.spliced_row(key, row)))
        };
        if let Some((key, heads)) = self.full_page.laid.borrow().as_ref() {
            return of(*key, heads);
        }
        let composed = self.page_composed.borrow();
        composed.get(&session).and_then(|c| of(c.doc.key, &c.heads))
    }

    /// Where `row` of the document under pager `key` is drawn: past the open
    /// hand, its own rows push the rest down.
    pub(super) fn spliced_row(&self, key: u64, row: usize) -> usize {
        let sp = self.answers.spliced.get().filter(|sp| sp.key == key && row > sp.at);
        sp.map_or(row, |sp| row + sp.inserted - sp.removed)
    }

    /// Whether the page just drawn full screen has the selected hand's head
    /// on it: what `X` acts on is in front of the person.
    pub(crate) fn hand_on_screen(&self, ticket: Ulid) -> bool {
        let Some(id) = self.selected_hand(ticket) else { return false };
        let asker = self.preview_session().map_or(uuid::Uuid::nil(), |s| s.id);
        self.preview.fresh.get()
            && self.hand_head(asker, id).is_some_and(|(key, row)| {
                self.preview.drawn_rows(key).is_some_and(|seen| seen.contains(&row))
            })
    }

    /// The rows the window is going to: those on screen, once a glide has
    /// landed.
    pub(super) fn preview_rows_at_rest(&self) -> Option<std::ops::Range<usize>> {
        let seen = self.preview_rows()?;
        let gliding = self.preview.glide.get().is_some_and(|g| g.progress().is_some());
        let first = if gliding { self.preview.view.get().offset } else { seen.start };
        Some(first..first + seen.len())
    }

    /// The conversation's rows on screen.
    pub(crate) fn preview_rows(&self) -> Option<std::ops::Range<usize>> {
        self.preview.drawn_rows(self.preview.view.get().key?)
    }

    /// `↑` `↓` full screen: from the lit hand to its neighbour, else to the
    /// nearest one up from the window's foot or down from its top, as they
    /// are where the reader has left the lit hand out of sight (End, a page
    /// turn): the hand a pill counts first, the lit one itself included.
    /// Past the last one the hand is let go at the conversation's foot: one
    /// whose asker has no row of its own keeps the cursor and is not lit
    /// (`hand_left`), so the walk does not stand on it.
    pub(crate) fn walk_hands(&mut self, up: bool) {
        let hands = self.preview_hands();
        let left = self.hand_left.borrow().clone();
        let lit = self.rail_hand().map(|(row, _)| row.id).filter(|id| left.as_ref() != Some(id));
        let seen = self.preview_rows_at_rest().unwrap_or(0..usize::MAX);
        // One landed on and not drawn yet is where the next press starts.
        let landing = self.hand_reveal.get();
        let at = hands.iter().position(|h| Some(&h.id) == lit.as_ref());
        let to = match at.filter(|i| landing || seen.contains(&hands[*i].row)) {
            Some(i) if up => i.checked_sub(1),
            Some(i) => Some(i + 1).filter(|i| *i < hands.len()),
            None => {
                if up {
                    hands.iter().rposition(|h| h.row < seen.end)
                } else {
                    hands.iter().position(|h| h.row >= seen.start)
                }
            }
        };
        match to {
            Some(i) => self.go_to_hand(&hands[i].id),
            None if up => {}
            None => {
                self.glide_to(usize::MAX);
            }
        }
    }

    /// A click on a `raised hand` pill: the nearest hand past the window's
    /// top or foot, which is what the pill counts.
    pub(crate) fn point_hand_pill(&mut self, up: bool) -> Result<bool> {
        if self.scope() != Scope::Ticket {
            return Ok(false);
        }
        let (above, below) = self.hidden_hands();
        let Some(id) = (if up { above.last() } else { below.first() }).cloned() else {
            return Ok(false);
        };
        let before = self.rail_before();
        let done = self.person(|app| {
            app.go_to_hand(&id);
            Ok(())
        });
        self.rail_after(before);
        done
    }

    /// The conversation's waiting hands over the window and under it.
    pub(crate) fn hidden_hands(&self) -> (Vec<String>, Vec<String>) {
        let Some(seen) = self.preview_rows() else { return Default::default() };
        let hands = self.preview_hands();
        let ids = |keep: &dyn Fn(usize) -> bool| {
            hands.iter().filter(|h| keep(h.row)).map(|h| h.id.clone()).collect()
        };
        (ids(&|row| row < seen.start), ids(&|row| row >= seen.end))
    }

    /// What `s` lists (T-2180), in the hint's words: another session's
    /// raised hand, which nothing in this conversation shows, first. No
    /// longer than the smallest window's footer has beside a hand's Enter.
    pub(crate) fn page_list_word(&self) -> &'static str {
        let Some(ticket) = self.ticket_page().filter(|_| self.page_full()) else { return "" };
        let waiting = self
            .board
            .ticket(ticket)
            .map_or(0, |t| t.open_hands.iter().filter(|h| self.hand_needs_you(h)).count());
        if waiting > self.preview_hands().len() {
            return "hands, notes";
        }
        let helper = |r: &RailRow| match r {
            RailRow::Session(s) => s.role.is_some(),
            RailRow::HelperOffer(_) => true,
            _ => false,
        };
        if self.rail_rows(ticket).iter().any(helper) {
            "notes, helpers"
        } else {
            "notes, sessions"
        }
    }

    /// `s` (T-2180): the rail over the page, its cursor where the page's is.
    pub(super) fn open_page_list(&mut self) {
        if let Screen::Ticket { ticket, rail_idx } = self.screen {
            let last = self.rail_rows(ticket).len().saturating_sub(1);
            self.mode = Mode::PageList { ticket, idx: rail_idx.min(last) };
        }
    }

    /// Enter there: the page shows that row.
    pub(super) fn show_listed(&mut self) {
        let Mode::PageList { ticket, idx } = self.mode else { return };
        self.mode = Mode::Normal;
        if self.ticket_page() == Some(ticket) {
            self.set_screen(Screen::Ticket { ticket, rail_idx: idx });
        }
    }

    /// Esc on a note shown where the rail has no room goes back to where the
    /// page opened, its conversation (T-2180): the note came over it.
    pub(crate) fn note_back(&self) -> Option<usize> {
        let Screen::Ticket { ticket, .. } = self.screen else { return None };
        let doc = |r: &RailRow| {
            matches!(r, RailRow::Note(_) | RailRow::CrownDoc(_) | RailRow::CrownGhost(_))
        };
        let home = self.forced_home(ticket);
        let rows = self.rail_rows(ticket);
        (self.page_forced()
            && self.rail_row().as_ref().is_some_and(doc)
            && rows.get(home).is_some_and(|r| !doc(r)))
        .then_some(home)
    }

    /// Where a page with no room for its rail opens (T-2180): on the latest
    /// hand that waits on the person, the one no `NEEDS YOU` list is there
    /// to show, the home session's before another's; else on the home row.
    pub(crate) fn forced_home(&self, ticket: Ulid) -> usize {
        let home = self.rail_home(ticket);
        let Some(t) = self.board.ticket(ticket) else { return home };
        let rows = self.rail_rows(ticket);
        let seated = match rows.get(home) {
            Some(RailRow::Session(s)) => Some(s.id),
            _ => None,
        };
        let hands = self.visit_hands(ticket);
        let waits = |id: &str| t.open_hands.iter().any(|h| h.id == id && self.hand_needs_you(h));
        let latest = (hands.iter().enumerate())
            .filter(|(_, h)| waits(&h.id))
            .max_by_key(|(i, h)| (self.hand_asker(ticket, h).map(|s| s.id) == seated, *i))
            .map(|(i, _)| i);
        latest
            .and_then(|i| rows.iter().position(|r| matches!(r, RailRow::Hand(j) if *j == i)))
            .unwrap_or(home)
    }

    fn go_to_hand(&mut self, id: &str) {
        let Some(ticket) = self.ticket_page() else { return };
        self.full_page.walked.set(None);
        let Some(i) = self.visit_hands(ticket).iter().position(|h| h.id == id) else { return };
        let row = |r: &RailRow| matches!(r, RailRow::Hand(j) if *j == i);
        if let Some(rail_idx) = self.rail_rows(ticket).iter().position(row) {
            self.glide_from_here();
            self.set_screen(Screen::Ticket { ticket, rail_idx });
            // Let go on this very row, it is the person's again.
            self.hand_left.borrow_mut().take();
            // On its row already, but out of sight: shown again, as Enter
            // shows it. A row landed on is `rail_after`'s to reveal.
            self.reveal_hand();
            self.ctx_dirty();
        }
    }

    /// The page read at `row`, the ask let go of, the window gliding there.
    pub(super) fn glide_to(&mut self, row: usize) {
        self.glide_from_here();
        let glide = self.preview.glide.get();
        self.leave_ask_for_reading();
        self.preview.jump(row);
        self.preview.glide.set(glide);
    }

    /// The next frame's window glides from the rows on screen now, as a
    /// page turn does.
    pub(super) fn glide_from_here(&self) {
        if let (Some(key), Some(rows), true) =
            (self.preview.view.get().key, self.preview_rows(), self.page_motion())
        {
            let glide = Glide { key, from: rows.start, at: Instant::now() };
            self.preview.glide.set(Some(glide));
        }
    }
}
