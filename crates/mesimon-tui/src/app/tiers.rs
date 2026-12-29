//! Agent tiers in the TUI (T-443): `^r` on a ticket and in a field, the
//! words the board says a tier in, and the Settings row and the two dialogs
//! that edit the machine's tiers and a board's.
//!
//! Every answer about which tier a ticket runs on comes from
//! `mesimon_core::tier::Book` over the snapshot's two layers — the same
//! resolver the daemon launches with — so the card never names a tier the
//! launch would not use.

use super::*;
use mesimon_core::board::{AgentProvider, SessionRecord};
use mesimon_core::text::scrub_cells;
use mesimon_core::tier::{self, Book, Effort, ModelLists, ModelStopKind, Source, Tier, TierScope};
use std::io::Read;
use std::path::PathBuf;

/// One row of the tiers list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TierRow {
    Tier(Tier, Source),
    New,
}

/// One row of a tier's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TierField {
    Name,
    Provider,
    Model,
    Effort,
    /// When to use it, in the person's words (T-584): what the crown reads
    /// to pick a tier for a ticket it files or starts.
    Description,
    /// Delete the tier — or, for this board's own version of a machine
    /// tier, drop the version and inherit the machine's again.
    Remove,
}

/// Where Claude Code and Codex keep the model lists their pickers show
/// (T-951): Claude Code's home (`census::claude_home`) and Codex's
/// (`codex_home`), and the file the daemon keeps `agy models` in
/// (`agents::agy::models_file`, T-1234). Read when a tier page opens, never
/// in `App::new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelHomes {
    pub claude: PathBuf,
    pub codex: PathBuf,
    pub agy: PathBuf,
}

/// Codex's cache is ~400 KB; a file past this is not a list we read.
const MODEL_FILE_MAX: u64 = 2 * 1024 * 1024;
/// Claude Code keeps one catalog per account it signed in as.
const CATALOGS_MAX: usize = 16;

fn read_capped(path: &std::path::Path) -> Option<String> {
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(MODEL_FILE_MAX).read_to_string(&mut text).ok()?;
    Some(text)
}

impl ModelHomes {
    /// The lists as the providers left them: Claude Code's account
    /// catalogs (`cache/model-catalog/*-cc.json`, 2.1.310), Codex's
    /// `models_cache.json`, and agy's as the daemon last read it. A missing
    /// or unreadable file is no list.
    pub fn read(&self) -> ModelLists {
        let dir = self.claude.join("cache").join("model-catalog");
        let catalogs: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with("-cc.json"))
            .take(CATALOGS_MAX)
            .filter_map(|e| read_capped(&e.path()))
            .collect();
        let catalogs: Vec<&str> = catalogs.iter().map(String::as_str).collect();
        ModelLists {
            claude: tier::claude_models(&catalogs),
            codex: read_capped(&self.codex.join("models_cache.json"))
                .and_then(|t| tier::codex_models(&t)),
            agy: read_capped(&self.agy).and_then(|t| tier::agy_models(&t)),
        }
    }
}

/// The tier id a record launched on; a record from before tiers ran its
/// provider's built-in.
fn launched(rec: &SessionRecord) -> String {
    match (rec.tier.is_empty(), rec.kind.provider()) {
        (true, Some(p)) => tier::builtin_id(p).to_string(),
        _ => rec.tier.clone(),
    }
}

/// Between turns, the way the daemon's `session_at_rest` reads it: a stop
/// on a limit switches at once too (T-808).
fn between_turns(rec: &SessionRecord) -> bool {
    mesimon_core::quiet::at_rest(rec)
}

impl App {
    /// The two layers, for one question.
    pub(crate) fn tiers(&self) -> Book<'_> {
        Book::new(&self.machine_tiers, &self.board)
    }

    /// The layer the Settings dialogs write: `b` flips it.
    pub(crate) fn tier_scope(&self) -> TierScope {
        if self.settings_board_scope {
            TierScope::Board
        } else {
            TierScope::Machine
        }
    }

    /// Which agent `c` (and every spawn road) means on this ticket: the
    /// seat's own where it holds one, else the one the ticket's tier starts.
    pub(crate) fn agent_kind_for(&self, ticket: ulid::Ulid) -> SessionKind {
        self.tiers().seat_provider(ticket).session_kind()
    }

    pub(crate) fn tier_name(&self, id: &str) -> String {
        let name = self.tiers().get(id).map(|t| t.name).unwrap_or_else(|| id.to_string());
        scrub_cells(&name, false)
    }

    // ------------------------------------------------------------ the cycle

    /// Truly unstarted: live (non-archived) ticket with an empty seat and not
    /// already mid-launch behind a worktree/init script (`launch_parked`).
    pub(crate) fn unstarted(&self, ticket: ulid::Ulid) -> bool {
        self.board.ticket(ticket).is_some_and(|t| !t.is_archived())
            && self.empty_seat(ticket)
            && !self.launch_parked(ticket)
    }

    /// Whether `^r` has somewhere to go right now: the open field's ring, or
    /// an unstarted ticket's ring on the board, ticket page or note editor
    /// (T-1535; seated tickets stay gated off outside the ask field, T-1269).
    pub(crate) fn tier_cycle_ctx(&self) -> bool {
        let book = self.tiers();
        match &self.mode {
            Mode::Input { purpose: InputPurpose::Create { tier, .. }, .. }
            | Mode::Editor(Editor { purpose: EditorPurpose::Compose { tier, .. }, .. }) => {
                let (ring, base) = self.compose_ring();
                self.can_cycle_tier(&ring, tier.as_deref().unwrap_or(&base))
            }
            Mode::Input { purpose: InputPurpose::Prompt { target, tier, .. }, .. }
            | Mode::Editor(Editor { purpose: EditorPurpose::Ask { target, tier, .. }, .. })
                if target.ticket().is_some() =>
            {
                let (ring, base) = self.target_ring(target);
                self.can_cycle_tier(&ring, tier.as_deref().unwrap_or(&base))
            }
            Mode::Editor(Editor {
                purpose: EditorPurpose::Note { ticket, .. },
                reading: false,
                ..
            }) => {
                self.unstarted(*ticket)
                    && self.can_cycle_tier(&book.cycle(None), &book.of_ticket(*ticket).id)
            }
            Mode::Input { .. } | Mode::Editor(_) => false,
            _ => match self.rail_row() {
                Some(RailRow::HelperOffer(helper)) => self.ticket_page().is_some_and(|ticket| {
                    self.can_cycle_tier(&book.cycle(None), &self.offer_tier(ticket, helper).id)
                }),
                Some(RailRow::Session(s)) if s.role.is_some() => {
                    self.can_cycle_tier(&book.cycle(s.kind.provider()), &book.launch_record(s).id)
                }
                // A helper's hand is no row of the ticket's own agent's.
                Some(RailRow::Hand(_))
                    if self.rail_hand().is_some_and(|(h, _)| self.hand_is_helpers(&h)) =>
                {
                    false
                }
                _ => self.subject().is_some_and(|t| {
                    self.unstarted(t)
                        && self.can_cycle_tier(&book.cycle(None), &book.of_ticket(t).id)
                }),
            },
        }
    }

    fn can_cycle_tier(&self, ring: &[Tier], current: &str) -> bool {
        let current_missing = || self.tiers().get(current).is_some_and(|t| self.missing_agent(&t));
        !ring.is_empty()
            && (ring.iter().all(|t| self.missing_agent(t))
                || ((ring.len() > 1 || current_missing())
                    && ring.iter().any(|t| t.id != current && !self.missing_agent(t))))
    }

    fn next_installed_tier(
        &mut self,
        mut ring: Vec<Tier>,
        current: &str,
        back: bool,
    ) -> Option<Tier> {
        if back {
            ring.reverse();
        }
        if let Some(at) = ring.iter().position(|t| t.id == current) {
            ring.rotate_left(at + 1);
        }
        match ring.into_iter().find(|t| !self.missing_agent(t)) {
            Some(tier) => (tier.id != current).then_some(tier),
            None => {
                self.show_failure(
                    FailureState::Failed,
                    "No agents for these tiers are installed here.",
                    vec![],
                    vec![],
                );
                None
            }
        }
    }

    /// `^r` / `^R` on an unstarted ticket (board, ticket page or note editor,
    /// T-1535): steps the empty-seat ring (`Book::cycle(None)`) and saves at
    /// once via `SetTicketTier`, with optimistic `Edit::Tier` and the card's
    /// 1 s reveal. Seated tickets remain a strict no-op (T-1269).
    pub(crate) fn cycle_ticket_tier(&mut self, id: ulid::Ulid, back: bool) -> Result<()> {
        let laid = |e: &Edit| matches!(e, Edit::Tier { ticket, .. } if *ticket == id);
        if !self.catch_up_unless_laid(laid)? {
            return Ok(());
        }
        if !self.unstarted(id) {
            return Ok(());
        }
        let current = self.tiers().of_ticket(id).id;
        let ring = self.tiers().cycle(None);
        let Some(next) = self.next_installed_tier(ring, &current, back) else { return Ok(()) };
        let stored = self.tiers().stored_pick(&next.id);
        let words = self.tier_press_words(id, &next);
        match self.req(Command::SetTicketTier {
            id,
            tier: Some(next.id.clone()),
            only_if_empty: true,
        }) {
            Response::Err { message } => {
                self.laid
                    .retain(|l| !matches!(&l.edit, Edit::Tier { ticket, .. } if *ticket == id));
                if self.tier_flash.is_some_and(|(t, _)| t == id) {
                    self.tier_flash = None;
                }
                let _ = self.refresh();
                self.refuse(id, message);
            }
            _ => {
                self.lay(Edit::Tier { ticket: id, tier: stored });
                self.refresh_soon()?;
                self.status = words;
                self.tier_flash = Some((id, Instant::now()));
            }
        }
        Ok(())
    }

    /// The helper whose own row the page's cursor is on (T-2034).
    pub(crate) fn selected_helper(&self) -> Option<(ulid::Ulid, uuid::Uuid)> {
        match self.rail_row() {
            Some(RailRow::Session(s)) if s.role.is_some() => Some((s.ticket, s.id)),
            _ => None,
        }
    }

    fn hand_is_helpers(&self, hand: &VisitHand) -> bool {
        self.ticket_page().and_then(|t| self.hand_asker(t, hand)).is_some_and(|s| s.role.is_some())
    }

    /// `^r` / `^R` on a helper's row (T-2034): that helper to its provider's
    /// next tier, at once. A tier the ticket already has it on is refused in
    /// words and nothing moves; the next press steps on from there. The daemon
    /// alone knows of a start still on its way to that tier, so its refusal is
    /// stepped past the same way.
    pub(super) fn cycle_helper_tier(
        &mut self,
        ticket: ulid::Ulid,
        id: uuid::Uuid,
        back: bool,
    ) -> Result<()> {
        if !self.catch_up()? {
            return Ok(());
        }
        let Some(seat) = self.board.bound_session(ticket, id).map(SessionRecord::seat_key) else {
            self.refuse(ticket, mesimon_core::command::BOUND_SESSION_GONE);
            return Ok(());
        };
        let target = AskTarget::Session(seat, id, false);
        let base = self.target_ring(&target).1;
        let mut pick = self.tier_refused.take().filter(|(s, _)| *s == id).map(|(_, t)| t);
        self.step_field_tier(Some(&target), &mut pick, back);
        let to = pick.unwrap_or_else(|| base.clone());
        if let Some(taken) = self.tier_taken(&target, &to) {
            self.tier_refused = Some((id, to));
            self.refuse(ticket, format!("{taken} ∙ ^r again for the next"));
            return Ok(());
        }
        if to == base {
            return Ok(());
        }
        if let Some(refused) = self.switch_helper(seat, id, &to)? {
            self.tier_refused = Some((id, to));
            self.refuse(ticket, format!("{refused} ∙ ^r again for the next"));
        }
        Ok(())
    }

    /// Move helper `session` to tier `pick`, its own and never the ticket's:
    /// the daemon's words where it refuses.
    fn switch_helper(
        &mut self,
        seat: SeatKey,
        session: uuid::Uuid,
        pick: &str,
    ) -> Result<Option<String>> {
        let Some(to) = self.tiers().get(pick) else { return Ok(None) };
        let role = self.board.session(session).and_then(|s| self.helper_name(s));
        let name = role.unwrap_or_default();
        let words = self.seat_press_words(&name, &name, self.board.seat(seat), &to);
        let set = Command::SetSessionTier { ticket: seat.ticket, session, tier: to.id };
        if let Response::Err { message } = self.req(set) {
            return Ok(Some(message));
        }
        self.refresh_soon()?;
        self.status = words;
        Ok(None)
    }

    /// A blank send that carries only a field's `^r` pick (T-1269): the
    /// ticket switches to it, as a send with words would, and the status
    /// says what that does to the seat. The board and the page no longer
    /// pick: a press there switched at once, so a stray `^r` moved the
    /// ticket and a walk past a tier relaunched on it.
    ///
    /// The pick is laid on the card at once (T-1131), as a digit's tag is
    /// (T-911), and the card names it for a moment.
    ///
    /// A field bound to one session (T-2034) moves that one alone, and is
    /// refused once another has its seat. A helper's pick is its own, never
    /// the ticket's.
    pub(super) fn apply_field_tier(&mut self, target: &AskTarget, pick: &str) -> Result<()> {
        let Some(id) = target.ticket() else { return Ok(()) };
        let book = self.tiers();
        let Some(to) = book.get(pick) else { return Ok(()) };
        if let AskTarget::Session(seat, session, _) = target {
            if !seat.is_primary() {
                if let Some(refused) = self.switch_helper(*seat, *session, &to.id)? {
                    self.refuse(id, refused);
                }
                return Ok(());
            }
        }
        let stored = book.stored_pick(&to.id);
        let words = self.tier_press_words(id, &to);
        let tier = to.id.clone();
        match self.req(match target {
            AskTarget::Session(_, session, _) => {
                Command::SetSessionTier { ticket: id, session: *session, tier }
            }
            _ => Command::SetTicketTier { id, tier: Some(tier), only_if_empty: false },
        }) {
            Response::Err { message } => self.status = message,
            _ => {
                self.lay(Edit::Tier { ticket: id, tier: stored });
                self.refresh_soon()?;
                self.status = words;
                self.tier_flash = Some((id, Instant::now()));
            }
        }
        Ok(())
    }

    /// What a tier pick does, in the seat's words: where there is no agent yet, it
    /// starts on the tier; a parked one wakes on it; a live one switches at
    /// its idle — or already runs it.
    fn tier_press_words(&self, ticket: ulid::Ulid, to: &Tier) -> String {
        let key = self.board.ticket(ticket).map(|t| t.short_key.clone()).unwrap_or_default();
        self.seat_press_words(&key, keymap::AGENT_WORD, self.board.live_agent(ticket), to)
    }

    fn seat_press_words(
        &self,
        head: &str,
        word: &str,
        seat: Option<&SessionRecord>,
        to: &Tier,
    ) -> String {
        let head = scrub_cells(&format!("{head} ∙ {}", to.name), false);
        let summary = scrub_cells(&to.summary(), false);
        match seat {
            None => format!("{head} ∙ its {word} starts on {summary}"),
            Some(rec) if rec.state == SessionState::Sleeping => {
                format!("{head} ∙ wakes on {summary}")
            }
            Some(rec) if launched(rec) == to.id => format!("{head} ∙ already running on it"),
            Some(rec) if between_turns(rec) => format!("{head} ∙ switches in a moment"),
            Some(_) => format!("{head} ∙ switches when the {word} is idle"),
        }
    }

    pub(crate) fn new_ticket_tier(&self) -> Tier {
        self.tiers().new_ticket_tier(self.shell_env.installed_agents.as_deref())
    }

    /// A helper session's name as drawn (T-2034); None for the ticket's own
    /// agent and a shell.
    pub(crate) fn helper_name(&self, s: &SessionRecord) -> Option<String> {
        s.role.as_deref().map(|r| scrub_cells(r, false))
    }

    /// The tier that tells one helper from another of its name, always said.
    pub(crate) fn helper_tier(&self, s: &SessionRecord) -> String {
        self.tier_name(s.tier_id())
    }

    pub(crate) fn missing_agent(&self, tier: &Tier) -> bool {
        self.shell_env.installed_agents.as_ref().is_some_and(|a| !a.contains(&tier.provider))
    }

    pub(super) fn uninstalled_provider(message: &str) -> Option<AgentProvider> {
        [AgentProvider::ClaudeCode, AgentProvider::Codex, AgentProvider::Agy]
            .into_iter()
            .find(|p| p.not_installed() == message)
    }

    /// Only callers answering a keyboard start reach this dialog. A late
    /// refusal still marks its card, even after the person has moved on.
    pub(super) fn start_refused(
        &mut self,
        ticket: ulid::Ulid,
        message: String,
        retry: impl FnOnce(&mut App) -> Result<()> + 'static,
    ) -> Result<()> {
        let missing = Self::uninstalled_provider(&message);
        let Some(missing) = missing.filter(|_| self.subject() == Some(ticket)) else {
            self.refuse(ticket, message);
            return Ok(());
        };
        self.refresh()?;
        let book = self.tiers();
        let replacement = std::iter::once(book.default_tier())
            .chain(book.cycle(None))
            .chain(book.all())
            .find(|t| t.provider != missing && !self.missing_agent(t));
        let mut actions: Vec<FailureAction> = Vec::new();
        let detail = if let Some(tier) = replacement {
            let detail = format!("Start this ticket on {}.", scrub_cells(&tier.name, false));
            actions.push((
                "Switch and start",
                Box::new(move |app| {
                    let cmd = Command::SetTicketTier {
                        id: ticket,
                        tier: Some(tier.id),
                        only_if_empty: true,
                    };
                    if let Response::Err { message } = app.req(cmd) {
                        app.refuse(ticket, message);
                        return Ok(());
                    }
                    app.refresh()?;
                    retry(app)
                }),
            ));
            detail
        } else {
            "There’s no other installed agent to switch to.".into()
        };
        self.show_failure(FailureState::Failed, missing.not_installed(), vec![detail], actions);
        Ok(())
    }

    pub(super) fn start_prompt_refused(
        &mut self,
        ticket: ulid::Ulid,
        view: Screen,
        message: String,
        draft: Option<Mode>,
    ) -> Result<()> {
        if let Some(draft) = draft {
            if self.screen == view
                && self.subject() == Some(ticket)
                && matches!(self.mode, Mode::Normal)
                && self.failure.is_none()
                && !self.help
            {
                self.status = message.clone();
                self.mode = draft.clone();
                return self.start_refused(ticket, message, move |app| {
                    app.mode = Mode::Normal;
                    match draft {
                        Mode::Input { mut purpose, buffer } => {
                            if let InputPurpose::Prompt { tier, .. } = &mut purpose {
                                *tier = None;
                            }
                            app.send_field(purpose, buffer.into_text())
                        }
                        Mode::Editor(mut ed) => {
                            if let EditorPurpose::Ask { tier, .. } = &mut ed.purpose {
                                *tier = None;
                            }
                            app.editor_send(ed)
                        }
                        _ => Ok(()),
                    }
                });
            }
            // Keep the draft on its ticket when the reply arrives in another view.
            let kept = match draft {
                Mode::Input { purpose: InputPurpose::Prompt { images, .. }, buffer } => {
                    Some((buffer.into_text(), images))
                }
                Mode::Editor(ed) => Some((ed.body.as_str().to_owned(), ed.images)),
                _ => None,
            };
            if let Some((text, images)) =
                kept.filter(|(text, images)| !text.is_empty() || !images.is_empty())
            {
                if !text.is_empty() {
                    self.remember_prompt(&text);
                }
                self.page_drafts.entry(DraftFor::Unstarted(ticket)).or_insert(PageDraft {
                    review: None,
                    text,
                    images,
                });
            }
        }
        self.refuse(ticket, message);
        self.refresh_soon()
    }

    fn compose_ring(&self) -> (Vec<Tier>, String) {
        let base = self.new_ticket_tier();
        let mut ring = self.tiers().cycle(None);
        if !ring.iter().any(|t| t.id == base.id) {
            ring.insert(0, base.clone());
        }
        (ring, base.id)
    }

    /// `^r` in a text field: the pick steps along the field's ring (`^R`
    /// back along it, T-1242), and comes back to `None` on the tier the
    /// launch would run anyway — so a full turn of the ring leaves the draft
    /// as it was.
    pub(super) fn step_field_tier(
        &mut self,
        target: Option<&AskTarget>,
        pick: &mut Option<String>,
        back: bool,
    ) {
        let (ring, base) = target.map_or_else(|| self.compose_ring(), |t| self.target_ring(t));
        if ring.is_empty() {
            return;
        }
        let at = pick.as_deref().unwrap_or(&base);
        let Some(next) = self.next_installed_tier(ring, at, back) else { return };
        *pick = (next.id != base).then(|| next.id.clone());
        self.status = if let Some(taken) = target.and_then(|t| self.tier_taken(t, &next.id)) {
            taken
        } else {
            scrub_cells(&format!("{} ∙ {}", next.name, next.summary()), false)
        };
    }

    /// `^r` in the ask field or room `draft`. On an offer the tier is part of
    /// whom the words start (T-2034), so a clipboard or file read begun for
    /// the tier left is dropped, and the status says so.
    pub(super) fn step_ask_tier(
        &mut self,
        target: &AskTarget,
        draft: ulid::Ulid,
        pick: &mut Option<String>,
        back: bool,
    ) {
        let before = pick.clone();
        self.step_field_tier(Some(target), pick, back);
        if matches!(target, AskTarget::Offer { .. }) && *pick != before && self.drop_read(draft) {
            self.status.push_str(" ∙ paste again");
        }
    }

    /// What an ask field's `^r` steps through and the tier its target is on
    /// without a pick: the ticket's for its own agent, a helper's own for a
    /// helper (T-2034), and every tier for one not started yet.
    fn target_ring(&self, target: &AskTarget) -> (Vec<Tier>, String) {
        let book = self.tiers();
        match target {
            AskTarget::Ticket(t) => (book.ring(*t), book.of_ticket(*t).id),
            AskTarget::Session(seat, ..) if seat.is_primary() => {
                (book.ring(seat.ticket), book.of_ticket(seat.ticket).id)
            }
            AskTarget::Session(_, id, _) => self.board.session(*id).map_or_else(
                || (Vec::new(), String::new()),
                |s| (book.cycle(s.kind.provider()), book.launch_record(s).id),
            ),
            AskTarget::Offer { tier, .. } => (book.cycle(None), tier.clone()),
            AskTarget::Column(..) => (Vec::new(), String::new()),
        }
    }

    /// Why helper `target` cannot move to `tier` (T-2034): the ticket has the
    /// same helper there. The daemon's own refusal, said at the key.
    pub(super) fn tier_taken(&self, target: &AskTarget, tier: &str) -> Option<String> {
        let AskTarget::Session(seat, id, _) = target else { return None };
        let role = self.board.session(*id)?.role.as_deref()?;
        self.board.helper_in_slot(seat.ticket, role, tier).filter(|s| s.id != *id).map(|_| {
            format!(
                "this ticket already has {} ({})",
                scrub_cells(role, false),
                self.tier_name(tier)
            )
        })
    }

    /// The tier a helper's offer starts on (T-2034): where `^r` left it, else
    /// the board's default, as `+ agent session` opens on.
    pub(crate) fn offer_tier(
        &self,
        ticket: ulid::Ulid,
        helper: &mesimon_core::helper::HelperDef,
    ) -> Tier {
        let book = self.tiers();
        self.offer_tiers
            .get(&(ticket, helper.id.clone()))
            .and_then(|id| book.get(id))
            .unwrap_or_else(|| book.default_tier())
    }

    /// `^r` / `^R` on a helper's offer (T-2034): the next tier it would start
    /// on. Nothing is sent: the offer is this client's until Enter.
    pub(super) fn step_offer_tier(&mut self, ticket: ulid::Ulid, id: &str, back: bool) {
        let Some(helper) = self.board.helper_def(id).cloned() else { return };
        let at = self.offer_tier(ticket, &helper).id;
        let target = AskTarget::Offer { ticket, helper: helper.name, tier: at.clone() };
        let mut pick = None;
        self.step_field_tier(Some(&target), &mut pick, back);
        self.offer_tiers.insert((ticket, helper.id), pick.unwrap_or(at));
    }

    /// The word a field's row wears for its pick: the tier's name, where it
    /// is not what the ticket — or a new ticket — runs on anyway.
    pub(crate) fn field_tier_word(
        &self,
        target: Option<&AskTarget>,
        pick: Option<&str>,
    ) -> Option<String> {
        let pick = pick?;
        let base = match target {
            Some(t) => self.target_ring(t).1,
            None => self.new_ticket_tier().id,
        };
        (pick != base).then(|| self.tier_name(pick))
    }

    /// Pending creation (`o` card and `Tab` compose modal, T-1535): whenever
    /// tiers can cycle (`Book::cycle(None).len() > 1`), always name the
    /// active tier (including the default) so the person can see and step it
    /// before creating the ticket.
    pub(crate) fn compose_tier_word(&self, pick: Option<&str>) -> Option<String> {
        let (ring, base) = self.compose_ring();
        let current = pick.unwrap_or(&base);
        self.can_cycle_tier(&ring, current)
            .then(|| self.tiers().get(current))
            .flatten()
            .filter(|tier| !self.missing_agent(tier))
            .map(|tier| scrub_cells(&tier.name, false))
    }

    /// Whether a person made any tier: until they do, the board does not
    /// spell `claude` on every ticket it shows.
    fn tiers_in_use(&self) -> bool {
        !self.tiers().custom().is_empty()
    }

    /// The open card's tier word, beside its key: where the ticket's tier
    /// is not the default, which is what every card without one runs — and
    /// for a moment after `^r`, whatever it landed on, so a stop on the
    /// default is seen without a card at rest spelling it (T-562, user:
    /// "show default for a second after clicking ^n, so it won't be verbose
    /// when not needed").
    pub(crate) fn card_tier_word(&self, ticket: ulid::Ulid) -> Option<String> {
        let book = self.tiers();
        let want = book.of_ticket(ticket);
        (want.id != book.default_tier().id || self.tier_flashing(ticket)).then_some(want.name)
    }

    /// The name of the tier this ticket runs on, default or not: what a
    /// table row says (T-1240).
    pub(crate) fn ticket_tier_name(&self, ticket: ulid::Ulid) -> String {
        self.tiers().of_ticket(ticket).name
    }

    /// Is `^r`'s reveal still up on this ticket's card?
    pub(crate) fn tier_flashing(&self, ticket: ulid::Ulid) -> bool {
        self.tier_flash
            .is_some_and(|(id, at)| id == ticket && crate::frame_clock::during(at, TIER_FLASH))
    }

    /// The card's "what mesimon does next" row while a switch is owed.
    pub(crate) fn tier_owed_row(&self, key: impl Into<SeatKey>) -> Option<String> {
        let key = key.into();
        let rec = self.board.seat(key)?;
        let want = if key.is_primary() {
            self.tiers().of_ticket(key.ticket).name
        } else {
            self.tiers().launch_record(rec).name
        };
        if rec.tier_wake {
            return Some(format!("switching to {want}"));
        }
        if !(rec.tier_owed && rec.state.has_pane()) {
            return None;
        }
        Some(if self.ticket_queued(key) {
            "switches ∙ then asks".to_string()
        } else {
            format!("switches to {want}")
        })
    }

    /// The tier a SESSIONS rail row names after its provider (T-1589):
    /// `claude ∙ opus`. The tier the seat launched on, by its current name
    /// where it still resolves to this provider, else the name it launched
    /// under (`active_tier`, kept when the tier is deleted). Never an id:
    /// `tier_name` would hand back a deleted tier's ULID. None for a
    /// built-in, which the provider's word already says, and for a record
    /// that names none.
    pub(crate) fn session_tier_word(&self, s: &SessionRecord) -> Option<String> {
        let name = self
            .tiers()
            .get(&s.tier)
            .filter(|t| Some(t.provider) == s.kind.provider())
            .map(|t| t.name)
            .or_else(|| s.active_tier.as_ref().map(|a| a.name.clone()))?;
        let name = scrub_cells(&name, false);
        (!name.is_empty() && !tier::is_builtin_id(&s.tier) && name != s.kind.word()).then_some(name)
    }

    /// A session row's tier badge (T-1589), what the subtitle's tier clause
    /// said until then: the switch the seat owes (`at idle → opus`,
    /// `switching to opus`), or the tier its next launch takes when the
    /// ticket's pick moved since it launched (`next launch → opus`) — on
    /// every agent row, parked, exited or from before tiers alike. None for
    /// a pane the board only watches, which it never launches.
    pub(crate) fn session_tier_badge(&self, s: &SessionRecord) -> Option<String> {
        if !s.kind.is_agent() || s.observe_only() {
            return None;
        }
        let next = self.tiers().launch_record(s);
        let name = scrub_cells(&next.name, false);
        if s.tier_wake {
            return Some(format!("switching to {name}"));
        }
        // The tier last, so the rail's cut takes a long name's tail and
        // never the words that say when.
        if s.tier_owed && s.state.has_pane() {
            return Some(format!("at idle → {name}"));
        }
        (launched(s) != next.id).then(|| format!("next launch → {name}"))
    }

    /// The tier the empty seat's offer names (T-1589): where the subtitle
    /// said `on <tier>` — tiers in use, a ticket off the default, or an
    /// unstarted one whose `^r` has somewhere to go.
    pub(crate) fn offer_tier_word(&self, ticket: ulid::Ulid) -> Option<String> {
        let book = self.tiers();
        let want = book.of_ticket(ticket);
        (self.tiers_in_use()
            || want.id != book.default_tier().id
            || (self.unstarted(ticket) && book.cycle(None).len() > 1))
            .then(|| scrub_cells(&want.name, false))
    }

    /// The empty seat's preview clause: which tier a start would run.
    pub(crate) fn seat_tier_clause(&self, ticket: ulid::Ulid) -> Option<String> {
        let book = self.tiers();
        let want = book.of_ticket(ticket);
        (self.tiers_in_use() || want.id != book.default_tier().id)
            .then(|| format!("on {}", want.name))
    }

    // ------------------------------------------------------------ Settings

    /// The Default tier row's ring in the dialog's scope: the machine's is
    /// the built-ins and its own tiers; a board's starts with `inherit`.
    pub(crate) fn default_ring(&self) -> (Vec<Option<Tier>>, Option<String>) {
        let book = self.tiers();
        let builtins = book.builtins();
        if self.settings_board_scope {
            let mut ring: Vec<Option<Tier>> = vec![None];
            ring.extend(builtins.into_iter().map(Some));
            ring.extend(book.custom().into_iter().map(|(t, _)| Some(t)));
            (ring, book.board_default().map(|t| t.id))
        } else {
            let mut ring: Vec<Option<Tier>> = builtins.into_iter().map(Some).collect();
            ring.extend(
                self.machine_tiers.tiers.iter().filter(|t| !t.is_builtin()).cloned().map(Some),
            );
            (ring, Some(book.machine_default().id))
        }
    }

    fn default_next(&self) -> Option<Tier> {
        let (ring, current) = self.default_ring();
        let at = ring.iter().position(|t| t.as_ref().map(|t| &t.id) == current.as_ref());
        let i = at.map_or(0, |i| (i + 1) % ring.len());
        ring[i].clone()
    }

    /// Enter on the Default tier row: the next stop of the scope's ring.
    pub(super) fn cycle_default_tier(&mut self) -> Result<()> {
        let scope = self.tier_scope();
        let next = self.default_next();
        let id = next.as_ref().map(|t| t.id.clone());
        match self.req(Command::SetDefaultTier { scope, id }) {
            Response::Err { message } => self.status = message,
            _ => {
                self.refresh()?;
                // The machine's pick under this board's own (T-751): the
                // row stays on the board's, and the status says why.
                let kept = self
                    .tiers()
                    .board_default()
                    .filter(|_| matches!(scope, TierScope::Machine))
                    .map(|t| t.name);
                self.status = match (next, kept) {
                    (Some(t), Some(kept)) => {
                        format!("machine's default tier ∙ {} ∙ this board keeps {kept}", t.name)
                    }
                    (Some(t), None) => format!(
                        "default tier ∙ {} ∙ a ticket that picked none starts on {}",
                        t.name,
                        t.summary()
                    ),
                    (None, _) => format!(
                        "this board inherits the machine's default ∙ {}",
                        self.tiers().machine_default().name
                    ),
                };
            }
        }
        Ok(())
    }

    /// Everything the tier rows and keys read off `Ctx`.
    pub(super) fn fill_tier_ctx(&self, c: &mut Ctx) {
        let book = self.tiers();
        let default = book.default_tier();
        let customs = book.custom();
        c.agent_provider = default.provider;
        c.claude_unused = default.provider != AgentProvider::ClaudeCode
            && !customs.iter().any(|(t, _)| t.provider == AgentProvider::ClaudeCode);
        c.codex_in_use = default.provider == AgentProvider::Codex
            || customs.iter().any(|(t, _)| t.provider == AgentProvider::Codex);
        c.agy_in_use = default.provider == AgentProvider::Agy
            || customs.iter().any(|(t, _)| t.provider == AgentProvider::Agy);
        c.tier_cycle = self.tier_cycle_ctx();
        // What runs on this board, in either scope (T-751): the scope says
        // what Enter edits, and the detail carries the other layer.
        c.tier_default = default.name.clone();
        c.tier_default_summary = default.summary();
        c.tier_default_here = book.board_default().is_some();
        c.tier_machine_default = book.machine_default().name;
        c.tier_names = self
            .tier_rows()
            .into_iter()
            .filter_map(|r| match r {
                TierRow::Tier(t, _) => Some(t.name),
                TierRow::New => None,
            })
            .collect::<Vec<_>>()
            .join(" ");
        match &self.mode {
            Mode::Tiers { idx, naming: None } => {
                c.tiers_enter_word = match self.tier_rows().get(*idx) {
                    Some(TierRow::Tier(..)) => "edit",
                    Some(TierRow::New) => "new tier",
                    None => "",
                };
                c.tier_can_nudge = self.tier_slot(*idx).is_some();
            }
            Mode::TierEdit { idx, field: None, armed, .. } => {
                let field = self.tier_fields().get(*idx).copied();
                let model_steps = self.model_ring().len() > 1;
                let effort_steps =
                    self.edited_tier().is_some_and(|(t, _)| self.effort_ring(&t).len() > 1);
                c.tier_on_step = match field {
                    Some(TierField::Provider) => true,
                    Some(TierField::Model) => model_steps,
                    Some(TierField::Effort) => effort_steps,
                    _ => false,
                };
                c.tier_on_model = field == Some(TierField::Model);
                c.tier_models_refresh = !self.agy_models.reading
                    && self.edited_tier().is_some_and(|(t, _)| t.provider == AgentProvider::Agy);
                c.tier_edit_enter_word = match field {
                    Some(TierField::Name | TierField::Description) => "edit",
                    Some(TierField::Provider) => "switch",
                    Some(TierField::Model) if model_steps => "next",
                    Some(TierField::Model) => "",
                    Some(TierField::Effort) if effort_steps => "next",
                    Some(TierField::Effort) => "",
                    Some(TierField::Remove) if *armed => "confirm",
                    Some(TierField::Remove) => match self.edited_tier().map(|(_, s)| s) {
                        Some(Source::Override) => "revert",
                        _ => "delete",
                    },
                    None => "",
                };
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------ the list

    /// The tiers list's rows in the dialog's scope, then the row that makes
    /// one: the machine's own tiers, or this board's view of them.
    pub(crate) fn tier_rows(&self) -> Vec<TierRow> {
        let mut rows: Vec<TierRow> = if self.settings_board_scope {
            self.tiers().custom().into_iter().map(|(t, s)| TierRow::Tier(t, s)).collect()
        } else {
            self.machine_tiers
                .tiers
                .iter()
                .filter(|t| !t.is_builtin())
                .map(|t| TierRow::Tier(t.clone(), Source::Machine))
                .collect()
        };
        rows.push(TierRow::New);
        rows
    }

    /// The tier on list row `idx` as its scope orders it (T-562): the tier,
    /// its slot, and how many the scope orders. `None` on a row the scope
    /// does not order — `+ new tier`, a machine tier seen from a board — or
    /// where it orders one alone, which has nowhere to go.
    fn tier_slot(&self, idx: usize) -> Option<(Tier, usize, usize)> {
        let Some(TierRow::Tier(t, _)) = self.tier_rows().get(idx).cloned() else { return None };
        let ordered = self.tiers().ordered(self.tier_scope());
        let at = ordered.iter().position(|id| *id == t.id)?;
        (ordered.len() > 1).then_some((t, at, ordered.len()))
    }

    /// `JK` (and Alt up/down) on the list (T-562): the board's nudge — the
    /// tier under the cursor one step along its scope's order, and the
    /// cursor rides with it. An edge press stays put, as a card's does.
    pub(super) fn nudge_tier(&mut self, key: Key) -> Result<()> {
        let Mode::Tiers { idx, naming: None } = self.mode else { return Ok(()) };
        let Some((t, at, n)) = self.tier_slot(idx) else { return Ok(()) };
        let down = matches!(key, Key::Char('J') | Key::AltDown);
        let to = if down { Some(at + 1).filter(|&to| to < n) } else { at.checked_sub(1) };
        let Some(to) = to else { return Ok(()) };
        let scope = self.tier_scope();
        match self.req(Command::MoveTier { scope, id: t.id.clone(), to_index: to }) {
            Response::Err { message } => self.status = message,
            _ => {
                self.refresh()?;
                let idx = self
                    .tier_rows()
                    .iter()
                    .position(|r| matches!(r, TierRow::Tier(x, _) if x.id == t.id))
                    .unwrap_or(idx);
                self.mode = Mode::Tiers { idx, naming: None };
                self.status = format!("moved {} {}", t.name, if down { "down" } else { "up" });
            }
        }
        Ok(())
    }

    /// A list row's label and detail.
    /// Whether a crown's live proposal would change the tier on `row`
    /// (T-1573 S5): the tier by its id, or the scope's default where a new
    /// default is proposed.
    pub(crate) fn tier_proposed(&self, row: &TierRow, targets: &super::proposals::Targets) -> bool {
        let TierRow::Tier(t, _) = row else { return false };
        let (scope, default_id) = if self.settings_board_scope {
            (tier::TierScope::Board, self.tiers().default_tier().id)
        } else {
            (tier::TierScope::Machine, self.tiers().machine_default().id)
        };
        targets.tiers.contains(&t.id) || (targets.defaults.contains(&scope) && t.id == default_id)
    }

    pub(crate) fn tier_row_words(&self, row: &TierRow) -> (String, String) {
        let board = self.settings_board_scope;
        match row {
            TierRow::Tier(t, source) => {
                let default_id = if board {
                    self.tiers().default_tier().id
                } else {
                    self.tiers().machine_default().id
                };
                let mark = if t.id == default_id { " ∙ default" } else { "" };
                let label = format!("{:<w$}  {}{mark}", t.name, t.summary(), w = tier::NAME_MAX);
                let detail = if board {
                    match source {
                        Source::Machine => {
                            "machine ∙ an edit here makes this board's own version".to_string()
                        }
                        other => other.word().to_string(),
                    }
                } else {
                    "every board".to_string()
                };
                (label, detail)
            }
            TierRow::New => (
                "+ new tier".to_string(),
                if board {
                    "a tier for this board alone".into()
                } else {
                    "a tier for every board".into()
                },
            ),
        }
    }

    /// Enter on the list: a tier opens its page, the last row names a new one.
    pub(super) fn tiers_act(&mut self) -> Result<()> {
        let Mode::Tiers { idx, naming: None } = self.mode else { return Ok(()) };
        match self.tier_rows().get(idx).cloned() {
            Some(TierRow::Tier(t, _)) => self.open_tier_page(t.id, 0),
            Some(TierRow::New) => {
                self.mode = Mode::Tiers { idx, naming: Some(EditBuffer::new(tier::NAME_MAX)) };
                self.status = "a short name ∙ letters, digits, - and _".into();
            }
            None => {}
        }
        Ok(())
    }

    /// A tier's page, on row `idx`. The providers' model lists are read
    /// again here, so a list the CLI refreshed meanwhile is the one the ring
    /// steps, and the tier's model word is the one the page keeps.
    fn open_tier_page(&mut self, id: String, idx: usize) {
        self.reload_tier_models();
        self.mode = Mode::TierEdit { id, idx, field: None, armed: false };
        self.tier_kept_model = self.edited_tier().map(|(t, _)| t.model).unwrap_or_default();
    }

    pub(crate) fn reload_tier_models(&mut self) {
        if let Some(homes) = &self.model_homes {
            self.tier_models = homes.read();
        }
    }

    /// `r` on an agy tier's page (T-1327): ask the daemon to run `agy models`
    /// on a worker now, after a sign-in change, without waiting out the TTL.
    pub(super) fn refresh_tier_models(&mut self) -> Result<()> {
        if self.agy_models.reading
            || !self.edited_tier().is_some_and(|(t, _)| t.provider == AgentProvider::Agy)
        {
            return Ok(());
        }
        match self.req(Command::RefreshAgyModels) {
            Response::Err { message } => {
                self.status =
                    format!("reading agy models needs the new daemon ∙ U reloads ∙ {message}");
            }
            _ => {
                self.agy_models_asked = Some(self.snapshot_sent + 1);
                self.agy_models.reading = true;
                self.agy_models.error = None;
                self.status = "reading agy models".into();
                self.refresh_soon()?;
            }
        }
        Ok(())
    }

    /// Settle a `r` refresh of `agy models` once its worker's snapshot lands.
    pub(crate) fn finish_agy_models_refresh(&mut self) {
        self.reload_tier_models();
        if let Some(err) = &self.agy_models.error {
            self.status = format!("agy models not read ∙ {err}");
            return;
        }
        self.status = match self.tier_models.agy.as_ref().map_or(0, Vec::len) {
            0 => "no model list from agy".into(),
            1 => "agy models ∙ 1 model on its list".into(),
            n => format!("agy models ∙ {n} models on its list"),
        };
    }

    /// The page's Model ring: `default` first, the word no list offers —
    /// the tier's own, else the one the page opened with or was typed —
    /// then the provider's list.
    pub(crate) fn model_ring(&self) -> Vec<tier::ModelStop> {
        let Some((t, _)) = self.edited_tier() else { return Vec::new() };
        let list = self.tier_models.of(t.provider);
        let listed = |w: &str| list.is_some_and(|l| l.iter().any(|m| m.model == w));
        let saved = if t.model.is_empty() || listed(&t.model) {
            self.tier_kept_model.as_str()
        } else {
            t.model.as_str()
        };
        tier::model_ring(list, saved)
    }

    /// The provider's list entry for the tier's model, where it lists it.
    fn listed_model(&self, t: &Tier) -> Option<tier::ModelChoice> {
        self.tier_models.of(t.provider)?.iter().find(|m| m.model == t.model).cloned()
    }

    /// The Effort row's ring: `default`, then the levels the tier's model
    /// takes (T-1326: an agy model's own, any other provider's all).
    pub(crate) fn effort_ring(&self, t: &Tier) -> Vec<Effort> {
        Effort::ring_for(t.provider, self.listed_model(t).as_ref())
    }

    /// `i` on the Model row (T-951): a name typed in place, for a model the
    /// provider's list does not offer. The daemon's `check_model` guards it.
    pub(super) fn type_tier_model(&mut self) {
        let Mode::TierEdit { id, idx, field: None, .. } = self.mode.clone() else { return };
        if self.tier_fields().get(idx) != Some(&TierField::Model) {
            return;
        }
        let Some((t, _)) = self.edited_tier() else { return };
        let buf = EditBuffer::from_text(t.model, tier::MODEL_MAX);
        self.mode = Mode::TierEdit { id, idx, field: Some(buf), armed: false };
    }

    /// A tier name or a model being typed: the raw key edits the buffer,
    /// then Enter saves and Esc drops it, against `Scope::Input`.
    pub(super) fn key_tier_field(&mut self, code: KeyCode, mods: KeyModifiers) -> Result<()> {
        match &mut self.mode {
            Mode::Tiers { naming: Some(buf), .. } | Mode::TierEdit { field: Some(buf), .. } => {
                edit_buffer_key(buf, code, mods);
            }
            _ => return Ok(()),
        }
        let ctx = self.ctx();
        let verb = crate::keys::to_key_text(code, mods)
            .and_then(|k| keymap::resolve(Scope::Input, k, &ctx));
        match verb {
            Some(Verb::Save | Verb::SaveStart) => self.commit_tier_field(),
            Some(Verb::Cancel) => {
                match &mut self.mode {
                    Mode::Tiers { naming, .. } => *naming = None,
                    Mode::TierEdit { field, .. } => *field = None,
                    _ => {}
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn commit_tier_field(&mut self) -> Result<()> {
        match self.mode.clone() {
            Mode::Tiers { idx, naming: Some(buf) } => {
                let name = buf.as_str().trim().to_string();
                if name.is_empty() {
                    self.mode = Mode::Tiers { idx, naming: None };
                    return Ok(());
                }
                // A new tier starts as its scope's default provider at the
                // CLI's own model and effort: the page that opens next is
                // where it becomes something.
                let book = self.tiers();
                let provider = if self.settings_board_scope {
                    book.default_tier().provider
                } else {
                    book.machine_default().provider
                };
                let t = Tier {
                    id: ulid::Ulid::new().to_string(),
                    name,
                    provider,
                    model: String::new(),
                    effort: Effort::Default,
                    description: String::new(),
                };
                let scope = self.tier_scope();
                match self.req(Command::SaveTier { scope, tier: t.clone() }) {
                    Response::Err { message } => self.status = message,
                    _ => {
                        self.refresh()?;
                        self.status =
                            format!("{} made ∙ now its provider, model and effort", t.name);
                        self.open_tier_page(t.id, 1);
                    }
                }
            }
            Mode::TierEdit { id, idx, field: Some(buf), .. } => {
                let Some((mut t, _)) = self.edited_tier() else {
                    self.mode = Mode::TierEdit { id, idx, field: None, armed: false };
                    return Ok(());
                };
                let text = buf.as_str().trim().to_string();
                let field = self.tier_fields().get(idx).copied();
                match field {
                    Some(TierField::Name) => t.name = text.clone(),
                    Some(TierField::Model) => t.model = text.clone(),
                    Some(TierField::Description) => t.description = text.clone(),
                    _ => {}
                }
                // A refused name (`check_model`) leaves the field open with
                // the daemon's words, and never joins the ring.
                if self.save_edited(t)? {
                    if field == Some(TierField::Model) {
                        self.tier_kept_model = text;
                    }
                    self.mode = Mode::TierEdit { id, idx, field: None, armed: false };
                }
            }
            _ => {}
        }
        Ok(())
    }

    // ------------------------------------------------------------ the page

    /// The tier the page is about, as the dialog's scope sees it, and where
    /// it comes from.
    pub(crate) fn edited_tier(&self) -> Option<(Tier, Source)> {
        let Mode::TierEdit { id, .. } = &self.mode else { return None };
        if self.settings_board_scope {
            let book = self.tiers();
            Some((book.get(id)?, book.source(id)?))
        } else {
            self.machine_tiers
                .tiers
                .iter()
                .find(|t| &t.id == id)
                .map(|t| (t.clone(), Source::Machine))
        }
    }

    /// The page's rows: the five settings, and the removal where there is
    /// one to make — a machine tier seen from a board has nothing to drop.
    pub(crate) fn tier_fields(&self) -> Vec<TierField> {
        let mut fields = vec![
            TierField::Name,
            TierField::Provider,
            TierField::Model,
            TierField::Effort,
            TierField::Description,
        ];
        let removable = match self.edited_tier() {
            Some((_, Source::Machine)) => !self.settings_board_scope,
            Some(_) => true,
            None => false,
        };
        if removable {
            fields.push(TierField::Remove);
        }
        fields
    }

    /// A page row's label and detail.
    pub(crate) fn tier_field_words(&self, field: TierField, armed: bool) -> (String, String) {
        let Some((t, source)) = self.edited_tier() else { return (String::new(), String::new()) };
        match field {
            TierField::Name => (
                format!("Name: {}", t.name),
                "tickets keep their tier by id, whatever it is called".into(),
            ),
            TierField::Provider => (
                format!("Provider: {}", t.provider.label()),
                "h l switches ∙ a model is its provider's own, so it is cleared".into(),
            ),
            TierField::Model => self.model_words(&t),
            TierField::Effort => (
                format!("Effort: {}", t.effort.word()),
                match t.provider {
                    AgentProvider::ClaudeCode => {
                        "claude --effort ∙ h l steps ∙ default leaves Claude Code's own".into()
                    }
                    AgentProvider::Codex => {
                        "codex model_reasoning_effort ∙ h l steps ∙ default leaves Codex's own"
                            .into()
                    }
                    AgentProvider::Agy => match self.listed_model(&t) {
                        Some(m) if m.levels.is_empty() => {
                            format!("{} takes no level ∙ agy picks its own", m.name)
                        }
                        Some(m) => format!(
                            "{} takes {} ∙ h l steps ∙ default leaves agy's own",
                            m.name,
                            m.levels.iter().map(|l| l.word()).collect::<Vec<_>>().join(" ")
                        ),
                        None => "agy --effort ∙ h l steps ∙ default leaves agy's own".into(),
                    },
                },
            ),
            TierField::Description => (
                if t.description.is_empty() {
                    "Description: none".into()
                } else {
                    format!("Description: {}", scrub_cells(&t.description, false))
                },
                "when to use it, in your words ∙ the crown picks by it".into(),
            ),
            TierField::Remove => {
                let (label, what) = if source == Source::Override {
                    ("Use the machine's", "drops this board's version ∙ the machine's comes back")
                } else {
                    (
                        "Delete tier",
                        "tickets on it go back to the default ∙ running agents keep theirs",
                    )
                };
                if armed {
                    (format!("{label} ∙ enter again confirms"), what.into())
                } else {
                    (label.into(), what.into())
                }
            }
        }
    }

    /// The Model row's label and detail: the stop the tier is on, and the
    /// one fact its word lacks — the provider's name for it, or where the
    /// list came from.
    fn model_words(&self, t: &Tier) -> (String, String) {
        let label = t.provider.label();
        let list = self.tier_models.of(t.provider);
        let reading = t.provider == AgentProvider::Agy && self.agy_models.reading;
        let no_list = || {
            if reading {
                "reading agy models".into()
            } else {
                format!("no model list from {}", label.to_lowercase())
            }
        };
        // `i`'s field: what the name is handed to.
        let typing = matches!(self.mode, Mode::TierEdit { idx, field: Some(_), .. }
            if self.tier_fields().get(idx) == Some(&TierField::Model));
        if typing {
            let takes = match t.provider {
                AgentProvider::ClaudeCode => "claude --model",
                AgentProvider::Codex => "codex -c model=…",
                AgentProvider::Agy => "agy --model",
            };
            return (String::new(), format!("any model {takes} takes ∙ kept as saved"));
        }
        let stop = self.model_ring().into_iter().find(|s| s.model == t.model);
        match stop.map(|s| s.kind) {
            Some(ModelStopKind::Listed(m)) => {
                let detail = match (m.name.is_empty(), m.about.is_empty()) {
                    (true, _) => m.about,
                    (false, true) => m.name,
                    (false, false) => format!("{} ∙ {}", m.name, m.about),
                };
                (format!("Model: {}", t.model), detail)
            }
            Some(ModelStopKind::Saved) => (
                format!("Model: {} (saved)", scrub_cells(&t.model, false)),
                match list {
                    Some(_) => format!("not on {label}'s list ∙ kept until another is picked"),
                    None => format!("{} ∙ kept until another is picked", no_list()),
                },
            ),
            _ => (
                "Model: default".into(),
                match list {
                    Some(_) if reading => format!("{label} picks its own ∙ reading agy models"),
                    Some(l) if l.len() == 1 => {
                        format!("{label} picks its own ∙ 1 model on its list")
                    }
                    Some(l) => format!("{label} picks its own ∙ {} models on its list", l.len()),
                    None => format!("{} ∙ default", no_list()),
                },
            ),
        }
    }

    /// Enter on the page: a field opens in place, a step steps, the removal
    /// arms and then acts.
    pub(super) fn tier_edit_act(&mut self) -> Result<()> {
        let Mode::TierEdit { id, idx, field: None, armed } = self.mode.clone() else {
            return Ok(());
        };
        let Some((t, source)) = self.edited_tier() else { return Ok(()) };
        match self.tier_fields().get(idx).copied() {
            Some(TierField::Name) => {
                let buf = EditBuffer::from_text(t.name, tier::NAME_MAX);
                self.mode = Mode::TierEdit { id, idx, field: Some(buf), armed: false };
            }
            Some(TierField::Description) => {
                let buf = EditBuffer::from_text(t.description, tier::DESCRIPTION_MAX);
                self.mode = Mode::TierEdit { id, idx, field: Some(buf), armed: false };
            }
            Some(TierField::Provider | TierField::Model | TierField::Effort) => {
                self.tier_edit_step(true)?
            }
            Some(TierField::Remove) if !armed => {
                self.mode = Mode::TierEdit { id, idx, field: None, armed: true };
            }
            Some(TierField::Remove) => {
                let scope = self.tier_scope();
                let name = t.name.clone();
                match self.req(Command::DeleteTier { scope, id: id.clone() }) {
                    Response::Err { message } => self.status = message,
                    _ => {
                        self.refresh()?;
                        self.status = if source == Source::Override {
                            format!("{name} ∙ the machine's again")
                        } else {
                            format!("{name} deleted")
                        };
                        let idx = self
                            .tier_rows()
                            .iter()
                            .position(|r| matches!(r, TierRow::Tier(t, _) if t.id == id))
                            .unwrap_or(0);
                        self.mode = Mode::Tiers { idx, naming: None };
                    }
                }
            }
            None => {}
        }
        Ok(())
    }

    /// `h`/`l` (and Enter) on the provider, the model or the effort.
    pub(super) fn tier_edit_step(&mut self, forward: bool) -> Result<()> {
        let Mode::TierEdit { idx, .. } = self.mode else { return Ok(()) };
        let Some((mut t, _)) = self.edited_tier() else { return Ok(()) };
        match self.tier_fields().get(idx) {
            Some(TierField::Provider) => {
                t.provider = t.provider.step(forward);
                t.model.clear();
                self.tier_kept_model.clear();
                if !Effort::ring(t.provider).contains(&t.effort) {
                    t.effort = Effort::Default;
                }
            }
            Some(TierField::Model) => {
                let ring = self.model_ring();
                if ring.len() < 2 {
                    return Ok(());
                }
                t.model = tier::step_model(&ring, &t.model, forward);
                // A level the new model lacks is not kept (T-1326).
                if !self.effort_ring(&t).contains(&t.effort) {
                    t.effort = Effort::Default;
                }
            }
            Some(TierField::Effort) => {
                let ring = self.effort_ring(&t);
                if ring.len() < 2 {
                    return Ok(());
                }
                t.effort = t.effort.step_in(&ring, forward);
            }
            _ => return Ok(()),
        }
        self.save_edited(t)?;
        Ok(())
    }

    /// Save the page's tier into the dialog's scope. A board-scope save of a
    /// machine tier IS the board's version of it. True when it saved.
    fn save_edited(&mut self, t: Tier) -> Result<bool> {
        let scope = self.tier_scope();
        match self.req(Command::SaveTier { scope, tier: t }) {
            Response::Err { message } => {
                self.status = message;
                Ok(false)
            }
            _ => {
                self.refresh()?;
                Ok(true)
            }
        }
    }
}
