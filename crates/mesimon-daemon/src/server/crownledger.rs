//! `crown.json` (T-602): the crown's ledger, kept through a restart.
//!
//! The crown's wakes (`crownwake`) are judged against what it was last
//! told of each worker, and a turn's end, a merge or a hold for the train
//! moves that baseline. All of it lived in memory, so a `U` handover forgot
//! it: a merge or a finished turn in the restart's window, a wake owed to a
//! working crown, or a delivery held for the train was never heard (T-600's
//! landing, 2026-10-03). This file is the ledger — the wakes owed, each
//! worker's `Heard`, the turns open and what they were asked for, the
//! lingering stretches told — written when it changes and on the way down,
//! and read back at start for the crown it belongs to. Read back, each
//! worker it names is looked at once (`hear_restored`), and what changed
//! while no daemon was looking is said once, `after a restart`; what the
//! crown already heard stays silent.
//!
//! The file follows the other state files' contract: its own
//! `schema_version`, a newer build's bytes left untouched with writes
//! barred, an unparseable file quarantined rather than clobbered. A barred
//! ledger still works for the run; it only stops being written.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::crownask::KeptAsk;
use super::crownexpect::{self, Engine, Expect, Found};
use super::crownwake::{CrownWake, Entering, Heard, ToldHand, TurnAsk};
use super::*;
use mesimon_core::board::Raised;

/// 2 since T-936 and T-938, one schema for both (no released build carried
/// either): a wake may be `failed`, a turn's ask may be `TurnAsk::Asked`
/// (the crown's ask by its id), and a wake carries the ask it was owed for.
/// A schema-1 build cannot read those, and a same-schema file that fails to
/// parse is quarantined, which would lose the whole ledger; a newer schema
/// is left untouched with its writes barred instead. A schema-1 file reads
/// as it is. T-973's `WakeCause::Overrun` and `expects` ride 2 for the same
/// reason: no released build carried it.
const PRE_EXIT_SCHEMA: u32 = 2;
/// A build reading schema 2 cannot decode an exited wake. Stamp 3 only
/// while one is queued or in delivery, so a downgrade leaves it intact.
const EXIT_SCHEMA: u32 = 3;
/// A build reading schema 3 cannot decode an unconfirmed ask's wake
/// (T-1609). Stamp 4 only while one is queued or in delivery, the same way.
const UNCONFIRMED_SCHEMA: u32 = 4;
/// The newest this build reads (T-2032). A build reading schema 4 keys what
/// it keeps of a worker by its ticket alone and cannot parse a helper's key
/// (`<ticket>/<session>`). Stamp 5 only while the ledger names a helper.
pub const HELPER_SCHEMA: u32 = 5;
/// A build reading schema 5 cannot decode a permission's wake (T-2083).
/// Stamp 6 only while one is queued or in delivery.
pub const PERMISSION_SCHEMA: u32 = 6;
/// The newest this build reads (T-2172). A build reading schema 6 cannot
/// decode a wake that says an assistant's question back (`unanswered`), and
/// would deliver one that carries a reminder beside other news without it.
/// Stamp 7 only while such a wake is queued or in delivery.
pub const CROWN_SCHEMA: u32 = 7;

/// How long after a start the restart's look waits for a worker's agent to
/// settle (`hear_restored`) before letting it go to its turn's end.
pub(super) const RECHECK_MS: u64 = 60_000;

/// The window, shortened by an e2e (`MESIMON_RECHECK_MS`, T-1004); a value
/// outside `1..=RECHECK_MS`, or unreadable, is refused and the default stands.
fn recheck_ms() -> u64 {
    recheck_bound(std::env::var("MESIMON_RECHECK_MS").ok().as_deref())
}

fn recheck_bound(seam: Option<&str>) -> u64 {
    seam.and_then(|v| v.trim().parse().ok())
        .filter(|ms| (1..=RECHECK_MS).contains(ms))
        .unwrap_or(RECHECK_MS)
}

/// The file. Every field defaults, so a ledger from an older build of this
/// schema reads as what it held.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Ledger {
    schema_version: u32,
    /// The crown this ledger was kept for. Another one, or none, at start
    /// is owed nothing of it (T-414: a new crown has heard nothing).
    #[serde(skip_serializing_if = "Option::is_none")]
    crown: Option<ulid::Ulid>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    wakes: Vec<CrownWake>,
    #[serde(skip_serializing_if = "SeatMap::is_empty")]
    heard: SeatMap<Heard>,
    /// `Daemon::turns_open`: a turn running across the restart ends as a
    /// finished one (T-591).
    #[serde(skip_serializing_if = "SeatSet::is_empty")]
    turns_open: SeatSet,
    /// `Daemon::turn_asks`: the turn running on the crown's ask answers it.
    #[serde(skip_serializing_if = "SeatMap::is_empty")]
    asks: SeatMap<TurnAsk>,
    /// `Daemon::lingered`: a stretch told is not told again (T-599).
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    lingered: BTreeSet<uuid::Uuid>,
    /// `Daemon::crown_watched` (T-712): the tickets the crown watches, so a
    /// restart keeps the wait. Same schema: a build that drops the field
    /// ends the watches, and narrows nothing else.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    watched: BTreeSet<ulid::Ulid>,
    /// `Daemon::crown_watch_merged` (T-2054): the watches a merge came to, so
    /// one whose last PR has closed ends after a restart too. Same schema: a
    /// build that drops the field ends such a watch at the next merge.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    watch_merged: BTreeMap<ulid::Ulid, bool>,
    /// `Daemon::crown_watch_queued` (T-2054): the landing a watch's crown is
    /// still to be told of, so a restart before the tick loses none. Same
    /// schema: a build that drops the field says it by the branch alone.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    watch_queued: BTreeMap<ulid::Ulid, crownwake::QueuedLanding>,
    /// `Daemon::crown_followed` (T-1995): the merges an ended watch still
    /// hears of, across a restart. Same schema: a build that drops the field
    /// hears nothing after a watch, as before.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    followed: BTreeMap<ulid::Ulid, crownwake::Followed>,
    /// `Daemon::crown_held` (T-919): the train holds the crown made, so a
    /// restart keeps them the crown's to return. Same schema: a build that
    /// drops the field leaves each flag on its ticket, held as a person's,
    /// which narrows what the crown may do and widens nothing.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    held: BTreeSet<ulid::Ulid>,
    /// `Daemon::crown_hands` (T-922): a hand the crown was told of keeps
    /// its reason readable across a restart. Same schema: a build that
    /// drops the field loses the reasons, and narrows nothing else.
    #[serde(skip_serializing_if = "SeatMap::is_empty")]
    hands: SeatMap<ToldHand>,
    #[serde(default, skip_serializing_if = "SeatMap::is_empty")]
    open_hands: SeatMap<crownwake::HandOccurrence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preparing_hand: Option<(SeatKey, crownwake::HandOccurrence)>,
    /// The prepared raises of `Daemon::deferred_ledger` (T-2032): apart from
    /// `preparing_hand`, which the next raise takes, and owed their wake.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    deferred_preparing: Vec<(SeatKey, crownwake::HandOccurrence)>,
    /// `Daemon::orphan_raises` (T-2032). Each names a helper, so the file is
    /// schema 5 while it holds one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    orphan_raises: Vec<(SeatKey, crownwake::HandOccurrence)>,
    /// `Daemon::crown_wake_entering` (T-918): the wake a Codex crown's box
    /// holds unentered, so the next daemon owns those words and does not
    /// read them as a person's draft. Same schema, no bump: the wakes it
    /// holds were moved out of `wakes`, so a build that drops the field
    /// loses them and what they would tell, reads the words in the box as
    /// a draft and waits on it, and pastes its next wake on top once the
    /// box is cleared. It sends nothing a person wrote, which is the bar.
    #[serde(skip_serializing_if = "Option::is_none")]
    entering: Option<Entering>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    agy_wakes: Vec<crownwake::AgyWake>,
    /// `Daemon::crown_wakes_taken` (T-990): the wakes told at their frame's
    /// take, kept for the frame's refusal or a lost pane, so a restart
    /// neither gives one a second window nor forgets what a refusal owes.
    /// Same schema, no bump: the wakes left `entering` at the take, so a
    /// build that drops the field resends none of them; it loses only the
    /// re-owe on a later refusal or a pane gone.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    taken: Vec<Entering>,
    /// Unsent identities record a restart drop without replay (T-2004).
    /// Dispatched asks (T-974) remain `sent` or
    /// `handed`, each with the seat, pane and frame its receipts are fenced
    /// by, so a restart keeps their word and the turn's end still settles
    /// them. Same schema, no bump: a build that drops the field reads an
    /// ask a turn rode as `unknown`, as before, and refuses no less.
    #[serde(skip_serializing_if = "SeatMap::is_empty")]
    out_asks: SeatMap<Vec<KeptAsk>>,
    /// `Daemon::crown_expects` (T-973): the turns the crown expects a length
    /// of, so a restart neither loses an overrun's wake nor says it twice.
    /// It rides schema 2 with `WakeCause::Overrun`: no released build
    /// carried schema 2, so none reads a wake it cannot parse.
    #[serde(skip_serializing_if = "SeatMap::is_empty")]
    expects: SeatMap<Expect>,
    /// `Daemon::crown_rules` (T-1279): the crown's sessions told its rules,
    /// under the rules text's digest, so a restart that changed neither the
    /// text nor the seat's context sends them no second time. Same schema,
    /// no bump: a build that drops the field tells every crown again at its
    /// start, as before.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    rules: BTreeMap<uuid::Uuid, crownrules::Told>,
}

impl Ledger {
    /// Take out what it says of the seats `out` picks. A wake in delivery
    /// stays with its frame, box or paste: only what settles that says whether
    /// it is owed again. A prepared raise joins the deferred ones, so the slot
    /// is the next raise's.
    fn split_off(&mut self, out: impl Fn(&SeatKey) -> bool) -> Ledger {
        fn part<T>(map: &mut SeatMap<T>, out: impl Fn(&SeatKey) -> bool) -> SeatMap<T> {
            let (taken, left): (Vec<_>, Vec<_>) =
                std::mem::take(map).into_iter().partition(|(seat, _)| out(seat));
            *map = left.into_iter().collect();
            taken.into_iter().collect()
        }
        let (wakes, left) =
            std::mem::take(&mut self.wakes).into_iter().partition(|w| out(&w.worker));
        self.wakes = left;
        let turns_open = self.turns_open.iter().filter(|seat| out(seat)).copied().collect();
        self.turns_open.retain(|seat| !out(seat));
        let (mut deferred_preparing, left): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.deferred_preparing).into_iter().partition(|(s, _)| out(s));
        self.deferred_preparing = left;
        deferred_preparing.extend(self.preparing_hand.take_if(|(seat, _)| out(seat)));
        Ledger {
            wakes,
            heard: part(&mut self.heard, &out),
            turns_open,
            asks: part(&mut self.asks, &out),
            hands: part(&mut self.hands, &out),
            open_hands: part(&mut self.open_hands, &out),
            deferred_preparing,
            out_asks: part(&mut self.out_asks, &out),
            expects: part(&mut self.expects, &out),
            ..Ledger::default()
        }
    }

    /// Put back what `split_off` took out.
    fn absorb(&mut self, part: Ledger) {
        fn join<T>(map: &mut SeatMap<T>, part: SeatMap<T>) {
            for (seat, value) in part {
                map.entry(seat).or_insert(value);
            }
        }
        crownwake::restore_wakes(&mut self.wakes, part.wakes);
        join(&mut self.heard, part.heard);
        for seat in part.turns_open {
            self.turns_open.insert(seat);
        }
        self.lingered.extend(part.lingered);
        join(&mut self.asks, part.asks);
        join(&mut self.hands, part.hands);
        join(&mut self.open_hands, part.open_hands);
        join(&mut self.out_asks, part.out_asks);
        join(&mut self.expects, part.expects);
        self.deferred_preparing.extend(part.deferred_preparing);
    }

    /// Its hands and what is owed of them, without the turns.
    fn deliveries(self) -> Ledger {
        Ledger {
            wakes: self.wakes,
            hands: self.hands,
            open_hands: self.open_hands,
            deferred_preparing: self.deferred_preparing,
            ..Ledger::default()
        }
    }

    /// Every raise it has, prepared or finished.
    fn raises(&self) -> impl Iterator<Item = (&SeatKey, &crownwake::HandOccurrence)> {
        let prepared = self.preparing_hand.iter().chain(&self.deferred_preparing);
        prepared.map(|(worker, hand)| (worker, hand)).chain(&self.open_hands)
    }

    /// The wakes on their way to a Claude or Codex crown, or taken by it.
    fn pasted(&self) -> impl Iterator<Item = &Entering> {
        self.entering.iter().chain(&self.taken)
    }

    fn names_a_helper(&self) -> bool {
        let in_delivery = self.pasted().flat_map(Entering::seats);
        (self.wakes.iter().map(|w| &w.worker))
            .chain(in_delivery)
            .chain(self.agy_wakes.iter().flat_map(crownwake::AgyWake::seats))
            .chain(self.heard.keys())
            .chain(self.turns_open.iter())
            .chain(self.asks.keys())
            .chain(self.hands.keys())
            .chain(self.raises().map(|(w, _)| w))
            .chain(self.orphan_raises.iter().map(|(w, _)| w))
            .chain(self.out_asks.keys())
            .chain(self.expects.keys())
            .any(|seat| !seat.is_primary())
    }

    fn write_schema(&self) -> u32 {
        let in_delivery = self
            .pasted()
            .flat_map(|e| &e.wakes)
            .chain(self.agy_wakes.iter().flat_map(|e| &e.wakes));
        let going: Vec<_> = self.wakes.iter().chain(in_delivery).collect();
        let reminds =
            |w: &&CrownWake| w.cause == crownwake::WakeCause::Unanswered || !w.asks.is_empty();
        let causes: Vec<_> = going.iter().map(|w| w.cause).collect();
        if going.iter().any(reminds) {
            CROWN_SCHEMA
        } else if causes.contains(&crownwake::WakeCause::Permission) {
            PERMISSION_SCHEMA
        } else if self.names_a_helper() {
            HELPER_SCHEMA
        } else if causes.contains(&crownwake::WakeCause::Unconfirmed) {
            UNCONFIRMED_SCHEMA
        } else if causes.contains(&crownwake::WakeCause::Exited) {
            EXIT_SCHEMA
        } else {
            PRE_EXIT_SCHEMA
        }
    }
}

/// Startup loader: the ledger, any notices, and whether writes are barred.
pub(super) fn load_or_recover(paths: &Paths) -> (Ledger, Vec<Notice>, bool) {
    let (ledger, notices, barred) =
        store::load_versioned(&paths.crown_file(), CROWN_SCHEMA, "the crown's ledger", "");
    (ledger.unwrap_or_default(), notices, barred)
}

/// A helper's session is still on the board: one gone takes its part of the
/// ledger with it, but for a raise whose mark is still to come off its ticket
/// (`missing_raises`). The primary's part is its ticket's, not a session's.
fn helper_stands(board: &Board, seat: &SeatKey) -> bool {
    seat.helper.is_none_or(|id| board.session(id).is_some())
}

/// Its ticket is on the board, and its helper where it names one.
fn seat_on_board(board: &Board, seat: &SeatKey) -> bool {
    board.ticket(seat.ticket).is_some() && helper_stands(board, seat)
}

/// The raises of helpers gone from the board, prepared or finished, a clear
/// under way included: each may have a mark on its ticket nobody is left to
/// lower. So may one whose ticket is not on the board, where no crown is owed
/// it (`Daemon::deferred_ledger` has it otherwise). Where the crown they were
/// kept for has left (`crown_left`), every helper's clear under way is one too,
/// the helper and its ticket there or not: no other crown finishes it.
fn missing_raises<'a>(
    board: &Board,
    raises: impl Iterator<Item = (&'a SeatKey, &'a crownwake::HandOccurrence)>,
    crown_left: bool,
) -> Vec<(SeatKey, crownwake::HandOccurrence)> {
    raises
        .filter(|(worker, hand)| {
            let off_board = board.ticket(worker.ticket).is_none();
            let left_clearing = crown_left && hand.clearing;
            !worker.is_primary() && (off_board || left_clearing || !helper_stands(board, worker))
        })
        .map(|(worker, hand)| (*worker, hand.clone()))
        .collect()
}

/// Let go of a clear in `orphans` whose seat has a raise nobody was told of on
/// the ticket, among them or in `raises`: two raises in one second can share a
/// mark, and it is the untold one's. A raise that never reached the ticket
/// spares no clear. With the ticket off the board nothing can be told apart yet.
fn drop_replaced_clears<'a>(
    board: &Board,
    orphans: &mut Vec<(SeatKey, crownwake::HandOccurrence)>,
    raises: impl Iterator<Item = (&'a SeatKey, &'a crownwake::HandOccurrence)>,
) {
    let up = |(seat, hand): (&SeatKey, &crownwake::HandOccurrence)| {
        let mark = board.ticket(seat.ticket).and_then(|t| t.mark_of(*seat));
        (!hand.clearing && hand.matches(mark)).then_some(*seat)
    };
    let kept = orphans.iter().filter_map(|(seat, hand)| up((seat, hand)));
    let untold: Vec<SeatKey> = kept.chain(raises.filter_map(up)).collect();
    orphans.retain(|(seat, hand)| !hand.clearing || !untold.contains(seat));
}

// One mapping from saved fields to their tracked source and conversion.
// Keep the crowned Ledger literal exhaustive: a new saved field must name
// its tracked source here, so it joins both dirty checking and cleaning.
macro_rules! ledger_fields {
    ($this:ident; $($saved:ident: $tracked:ident => $value:expr),+ $(,)?) => {
        /// Empty while no crown is worn: nothing past the first empty file,
        /// but the marks still to come off their tickets, which are owed
        /// whoever wears it (T-2032).
        pub(super) fn ledger(&$this) -> Ledger {
            let mut ledger = if $this.board.crown.is_none() {
                Ledger { orphan_raises: $this.orphan_raises.to_vec(), ..Ledger::default() }
            } else {
                Ledger {
                    schema_version: PRE_EXIT_SCHEMA,
                    crown: $this.board.crown,
                    $($saved: $value,)+
                }
            };
            if let Some(deferred) = &*$this.deferred_ledger {
                ledger.absorb((**deferred).clone());
            }
            ledger.schema_version = ledger.write_schema();
            ledger
        }

        /// A tracked source was reached for writing, or the crown changed hands.
        fn ledger_dirty(&$this) -> bool {
            $this.board.crown != $this.crown_written_for
                $(|| $this.$tracked.is_dirty())+
        }

        fn mark_ledger_clean(&mut $this) {
            $this.crown_written_for = $this.board.crown;
            $($this.$tracked.mark_clean();)+
        }
    };
}

impl Daemon {
    ledger_fields! {
        self;
        wakes: crown_wakes => self.crown_wakes.to_vec(),
        heard: crown_heard => (*self.crown_heard).clone(),
        turns_open: turns_open => (*self.turns_open).clone(),
        asks: turn_asks => (*self.turn_asks).clone(),
        lingered: lingered => self.lingered.iter().copied().collect(),
        watched: crown_watched => self.crown_watched.iter().copied().collect(),
        watch_merged: crown_watch_merged => self.crown_watch_merged.iter().filter(|(w, _)| self.crown_watched.contains(w)).map(|(w, told)| (*w, *told)).collect(),
        watch_queued: crown_watch_queued => self.crown_watch_queued.iter().filter(|(w, _)| self.crown_watched.contains(w)).map(|(w, q)| (*w, q.clone())).collect(),
        followed: crown_followed => (*self.crown_followed).clone(),
        held: crown_held => self.crown_held.iter().copied().collect(),
        hands: crown_hands => self.crown_hands.iter().filter(|(w, _)| helper_stands(&self.board, w)).map(|(w, h)| (*w, h.clone())).collect(),
        open_hands: open_crown_hands => (*self.open_crown_hands).clone(),
        preparing_hand: preparing_hand => (*self.preparing_hand).clone(),
        // `ledger` puts all of the deferred part back in, these too.
        deferred_preparing: deferred_ledger => Vec::new(),
        orphan_raises: orphan_raises => self.orphan_raises.to_vec(),
        entering: crown_wake_entering => (*self.crown_wake_entering).clone(),
        taken: crown_wakes_taken => self.crown_wakes_taken.to_vec(),
        agy_wakes: crown_agy_wakes => self.crown_agy_wakes.to_vec(),
        out_asks: crown_asks => self.kept_crown_asks(),
        expects: crown_expects => (*self.crown_expects).clone(),
        rules: crown_rules => self.crown_rules.kept(self.crown_docs.view_digest()),
    }

    /// The single write path for `crown.json`: on the tick and on the way
    /// down, written only when it changed, so a quiet board writes nothing
    /// and, since T-839, builds nothing either: the 1 s bucket built and
    /// serialised the whole ledger to learn that.
    pub(super) fn crown_saved(&self) -> bool {
        !self.crown_barred && !self.ledger_dirty()
    }

    pub(super) fn persist_crown(&mut self) {
        if self.crown_barred || !self.ledger_dirty() {
            return;
        }
        let Ok(text) = serde_json::to_string_pretty(&self.ledger()) else { return };
        if store::write_if_changed(
            &self.paths.crown_file(),
            text,
            store::PRIVATE,
            &mut self.crown_written,
        )
        .is_ok()
        {
            self.mark_ledger_clean();
        }
    }

    /// The crown is leaving with its hands: a missing helper's are kept for
    /// the next start to take off their tickets, and so are those of a ticket
    /// off the board and every helper's clear under way.
    pub(super) fn set_aside_missing_raises(&mut self) {
        let preparing = self.preparing_hand.iter().map(|(worker, hand)| (worker, hand));
        let raises = preparing.chain(&*self.open_crown_hands);
        let mut missing = missing_raises(&self.board, raises, true);
        if let Some(deferred) = self.deferred_ledger.take() {
            missing.extend(missing_raises(&self.board, deferred.raises(), true));
        }
        if !missing.is_empty() {
            self.orphan_raises.extend(missing);
        }
    }

    /// The helper's record could not be read, so it is not known to be gone.
    fn helper_unread(&self, seat: &SeatKey) -> bool {
        self.sessions_unread && !helper_stands(&self.board, seat)
    }

    /// The helper is on the board and its ticket is not, but may yet be.
    fn helper_ticket_aside(&self, seat: &SeatKey) -> bool {
        !seat.is_primary()
            && helper_stands(&self.board, seat)
            && self.board.ticket(seat.ticket).is_none()
            && self.ticket_may_return(seat.ticket)
    }

    /// Nothing to compare the helper's raises with yet: what the ledger says of
    /// it is in `deferred_ledger`, and its wakes in delivery stay there.
    fn set_aside(&self, seat: &SeatKey) -> bool {
        self.helper_unread(seat) || self.helper_ticket_aside(seat)
    }

    /// Of wakes that came back undelivered, keep those of a helper set aside
    /// with its raises; the rest are owed now.
    pub(super) fn defer_returned(&mut self, wakes: &mut Vec<CrownWake>) {
        let (aside, now): (Vec<_>, Vec<_>) =
            std::mem::take(wakes).into_iter().partition(|w| self.set_aside(&w.worker));
        *wakes = now;
        if !aside.is_empty() {
            let deferred = self.deferred_ledger.get_or_insert_default();
            crownwake::restore_wakes(&mut deferred.wakes, aside);
        }
    }

    /// The crown has the words of the raise `id` of a helper set aside. Its
    /// mark cannot be compared yet, so the clear is kept for when it can be.
    /// False for a helper that is not set aside.
    pub(super) fn told_aside(&mut self, worker: SeatKey, id: Option<ulid::Ulid>, now: u64) -> bool {
        if !self.set_aside(&worker) {
            return false;
        }
        if let Some(deferred) = self.deferred_ledger.as_mut() {
            let hand = deferred.open_hands.get_mut(worker);
            if let Some(hand) = hand.filter(|h| Some(h.id) == id && !h.clearing) {
                hand.clearing = true;
                let told = ToldHand { id, reason: hand.reason.clone(), told_ms: now };
                deferred.hands.insert(worker, told);
            }
        }
        true
    }

    /// A ticket not on the board: deleted and still to be undone, or on disk.
    pub(super) fn ticket_may_return(&self, ticket: ulid::Ulid) -> bool {
        self.grace.contains_key(&ticket) || store::ticket_on_disk(&self.paths, ticket)
    }

    /// Set aside what the worn crown's ledger says of helpers there is nothing
    /// to compare with yet: all of one whose record could not be read, and the
    /// hands and wakes of one whose ticket is off the board. That one's turns
    /// went on unheard, so what they were is let go.
    fn defer_uncheckable(&mut self, ledger: &mut Ledger) {
        *self.deferred_ledger = None;
        if self.board.crown.is_none() || ledger.crown != self.board.crown {
            return;
        }
        let mut deferred = ledger.split_off(|seat| self.helper_unread(seat));
        if self.sessions_unread {
            let missing = |id: &&uuid::Uuid| self.board.session(**id).is_none();
            deferred.lingered = ledger.lingered.iter().filter(missing).copied().collect();
        }
        deferred.absorb(ledger.split_off(|seat| self.helper_ticket_aside(seat)).deliveries());
        *self.deferred_ledger = Some(Box::new(deferred));
    }

    /// A raise whose helper is gone since, prepared or finished, is told to
    /// nobody, and the mark it had saved comes off the ticket
    /// (`retire_orphan_raises`). `crown_left`: the ledger is of a crown the
    /// board no longer has.
    fn drop_orphan_raises(&mut self, ledger: &mut Ledger, crown_left: bool) {
        let mut orphans = std::mem::take(&mut *self.orphan_raises);
        orphans.append(&mut ledger.orphan_raises);
        orphans.extend(missing_raises(&self.board, ledger.raises(), crown_left));
        drop_replaced_clears(&self.board, &mut orphans, ledger.raises());
        let stands = |worker: &SeatKey| helper_stands(&self.board, worker);
        ledger.preparing_hand.take_if(|(worker, _)| !stands(worker));
        ledger.deferred_preparing.retain(|(worker, _)| stands(worker));
        ledger.open_hands.retain(|worker, _| stands(worker));
        *self.orphan_raises = orphans;
        self.retire_orphan_raises();
    }

    /// A ticket came back on the board: its helpers' hands and wakes set aside
    /// are the crown's again, but for a helper gone since, whose mark comes
    /// down.
    pub(super) fn restore_landed_raises(&mut self) {
        if let Some(mut deferred) = self.deferred_ledger.take() {
            let mut landed = deferred.split_off(|seat| !self.set_aside(seat));
            *self.deferred_ledger = Some(deferred);
            self.drop_orphan_raises(&mut landed, false);
            self.restore_deliveries(landed.hands, landed.open_hands, landed.wakes);
            self.drop_stale_overruns();
            self.finish_restored_raises(landed.deferred_preparing);
        } else {
            self.retire_orphan_raises();
        }
        self.retire_unowned_marks();
    }

    /// Take the marks of `orphan_raises` off their tickets: no agent is left to
    /// lower them, and each would light the card and hold the train for good.
    /// A helper still there lowers its own, but for a clear under way: the crown
    /// that was told is gone, and no other finishes it. Only the very mark kept
    /// goes. One that cannot be saved off waits for the next start, out of the
    /// way of the raises before it, and so does one whose helper is not known to
    /// be gone. One whose ticket is not on the board waits for it to land there.
    /// The seat's next raise can be among them, untold when its crown left.
    pub(super) fn retire_orphan_raises(&mut self) {
        if self.orphan_raises.is_empty() {
            return;
        }
        let mut orphans = std::mem::take(&mut *self.orphan_raises);
        drop_replaced_clears(&self.board, &mut orphans, std::iter::empty());
        orphans.retain(|(worker, hand)| {
            let Some(ticket) = self.board.ticket(worker.ticket) else {
                return self.ticket_may_return(worker.ticket);
            };
            let its_own = helper_stands(&self.board, worker) && !hand.clearing;
            if its_own || !hand.matches(ticket.mark_of(*worker)) {
                return false;
            }
            self.sessions_unread
                || self
                    .save_ticket_change(worker.ticket, |t| {
                        t.set_mark(*worker, None);
                    })
                    .is_err()
        });
        *self.orphan_raises = orphans;
    }

    /// Take down every helper's mark nobody is left to lower, whatever the
    /// ledger says of it: its session is not on this board or was dismissed
    /// (`SessionRecord::stands`), and no other computer of the seat states it. Asked of the state at the start, as a
    /// ticket lands and on the tick, so how the owner went does not matter, and
    /// a ticket that refuses the write is tried again. Nothing comes down while
    /// whose it is cannot be read.
    pub(super) fn retire_unowned_marks(&mut self) {
        if self.sessions_unread {
            return;
        }
        let unowned = |t: &Ticket| -> Vec<Raised> {
            let owned = |r: &Raised| {
                self.board.sessions.iter().any(|s| s.stands() && r.is_by(s.id))
                    || self.seat_sibling_states(t.id, r)
            };
            t.helper_hands.iter().filter(|r| !owned(r)).cloned().collect()
        };
        let due: Vec<_> = (self.board.tickets.iter())
            .map(|t| (t.id, unowned(t)))
            .filter(|(_, marks)| !marks.is_empty())
            .collect();
        if due.is_empty() || self.seat_state_unread() {
            return;
        }
        let mut retired = false;
        for (id, marks) in due {
            let left = |t: &mut Ticket| t.helper_hands.retain(|r| !marks.contains(r));
            if self.save_ticket_change(id, left).is_err() {
                continue;
            }
            retired = true;
            let by = |r: &Raised| r.by.strip_prefix("agent:")?.parse().ok();
            for session in marks.iter().filter_map(by) {
                self.retire_open_hand(SeatKey { ticket: id, helper: Some(session) });
            }
        }
        if retired {
            // What the ledger kept to take these down has nothing left to do.
            self.retire_orphan_raises();
        }
    }

    /// Read the ledger back at start. What the last daemon was told of each
    /// worker comes back for the crown it was kept for, and every worker it
    /// names — a baseline, a turn open, an ask in flight — is owed one look
    /// (`hear_restored`). The wakes owed and the holds say `after a
    /// restart`. A ticket gone from the board takes its part with it.
    pub(super) fn restore_crown(&mut self, mut ledger: Ledger) {
        // No file reads as the empty ledger, which is then not written.
        ledger.schema_version = ledger.write_schema();
        self.crown_written = serde_json::to_string_pretty(&ledger).unwrap_or_default();
        self.defer_uncheckable(&mut ledger);
        self.orphan_raises.clear();
        // The crown can leave between the board's write and the ledger's.
        let crown_left = ledger.crown != self.board.crown;
        self.drop_orphan_raises(&mut ledger, crown_left);
        let Some(crown) = self.board.crown.filter(|c| ledger.crown == Some(*c)) else {
            return;
        };
        let on_board = |w: &SeatKey| seat_on_board(&self.board, w);
        self.lingered =
            ledger.lingered.into_iter().filter(|id| self.board.session(*id).is_some()).collect();
        self.turns_open = ledger.turns_open.into_iter().filter(on_board).collect();
        // Watches the board's switch now refuses come back as none (T-1532,
        // round 2): the switch is on disk with the board, the ledger only at
        // the tick after it.
        let watching = self.board.crown_watches;
        let watchable = |w: &ulid::Ulid| {
            watching
                && *w != crown
                && self.board.ticket(*w).is_some()
                && !self.board.agent_or_corpse(*w).is_some_and(|s| s.started_by.is_some())
        };
        let watched = ledger.watched.into_iter().filter(&watchable).collect();
        let followed = ledger.followed.into_iter().filter(|(w, _)| watchable(w)).collect();
        self.crown_watched = watched;
        self.crown_followed = followed;
        self.crown_watch_merged = ledger
            .watch_merged
            .into_iter()
            .filter(|(w, _)| self.crown_watched.contains(w))
            .collect();
        self.crown_watch_queued = ledger
            .watch_queued
            .into_iter()
            .filter(|(w, _)| self.crown_watched.contains(w))
            .collect();
        // A hold the flag no longer stands behind is no hold to return.
        let flagged = |w: &ulid::Ulid| self.board.ticket(*w).is_some_and(|t| t.manual_merge);
        self.crown_held = ledger.held.into_iter().filter(|w| *w != crown && flagged(w)).collect();
        self.turn_asks = ledger.asks.into_iter().filter(|(w, _)| on_board(w)).collect();
        // A begun expectation comes back only where the engine's own id of
        // its turn finds that turn still open (T-983): Claude's prompt id in
        // its seat's transcript, read here; a Codex turn id, named again by
        // the runtime's first observation. One still waiting on its submit's
        // `entered` comes back as before.
        let found = |e: &Expect| {
            let seat = e.session.and_then(|id| self.board.session(id));
            match (e.turn.as_ref().map(|k| k.by), seat) {
                (Some(Engine::Codex), Some(s)) if s.kind == SessionKind::Codex => Found::Unverified,
                (Some(Engine::Prompt), Some(s)) if s.kind == SessionKind::Claude => {
                    let id = e.turn.as_ref().map(|k| k.id.as_str()).unwrap_or_default();
                    let open = s.transcript_path.as_deref().and_then(|p| {
                        crate::agents::claude::tail::prompt_still_open(std::path::Path::new(p), id)
                    });
                    if open == Some(true) {
                        Found::Open
                    } else {
                        Found::Gone
                    }
                }
                _ => Found::Gone,
            }
        };
        self.crown_expects = crownexpect::restore(ledger.expects, crown, on_board, found).into();
        // One set aside keeps its part of a wake in delivery: what settles the
        // wake settles all of it.
        let kept = |w: &SeatKey| on_board(w) || self.set_aside(w);
        // A helper that never started has no session, and its wake says so.
        let unstarted =
            |w: &CrownWake| w.names_unstarted() && self.board.ticket(w.worker.ticket).is_some();
        let entering: Option<Entering> =
            ledger.entering.filter(|e| e.crown == crown).map(|mut e| {
                e.retain(kept, unstarted);
                e
            });
        let agy_wakes: Vec<_> = ledger
            .agy_wakes
            .into_iter()
            .filter_map(|mut wake| {
                wake.retain(kept, unstarted);
                // The in-memory ack slot is gone. Keep the failure visible and
                // still accept a matching late invocation from the same pane,
                // and read the box on its next sample (T-1588).
                wake.expires_ms = None;
                wake.look = true;
                (!wake.wakes.is_empty()).then_some(wake)
            })
            .collect();
        // A taken wake (T-990) stays told; one owed again from here says
        // `after a restart`, as the owed do.
        let taken: Vec<_> = ledger
            .taken
            .into_iter()
            .filter(|e| e.crown == crown)
            .map(|mut e| {
                e.retain(kept, unstarted);
                e.wakes.iter_mut().for_each(|w| w.late = true);
                e
            })
            .collect();
        *self.crown_wake_entering = entering;
        *self.crown_agy_wakes = agy_wakes;
        *self.crown_wakes_taken = taken;
        for (worker, mut heard) in ledger.heard {
            if worker == SeatKey::primary(crown) || !on_board(&worker) {
                continue;
            }
            heard.restored = true;
            heard.restored_step();
            let owed = heard.unjudged.unwrap_or_default();
            self.crown_recheck.insert(worker, owed);
            self.crown_heard.insert(worker, heard);
        }
        let out_asks: SeatMap<Vec<KeptAsk>> = ledger
            .out_asks
            .into_iter()
            .filter(|(w, _)| *w != SeatKey::primary(crown) && on_board(w))
            .collect();
        let open: Vec<SeatKey> = self
            .turns_open
            .iter()
            .chain(self.turn_asks.keys())
            // A queued or dropped identity alone has no turn to probe.
            .chain(out_asks.iter().filter_map(|(worker, asks)| {
                asks.iter().any(|a| a.unsent().is_none()).then_some(worker)
            }))
            .copied()
            .collect();
        for worker in open.into_iter().filter(|w| *w != SeatKey::primary(crown)) {
            self.crown_recheck.entry(worker).or_default();
            self.crown_heard.entry(worker).or_default().restored = true;
        }
        // D24 can leave the seat behind the observed lead. Keep the
        // observation while its baseline stands. If the seat caught up,
        // its own transcript is authoritative again. A third identity
        // means sessions.json advanced past this receipt.
        ledger.rules.retain(|id, told| {
            let Some(seat) = self.board.session(*id).filter(|s| s.ticket == crown) else {
                return false;
            };
            let context = &mut told.context;
            if let Some(baseline) = context.claude_seat {
                if seat.kind != SessionKind::Claude {
                    return false;
                }
                if baseline == seat.claude_session_id.unwrap_or(*id) {
                    return true;
                }
                // The seat advanced while down. Without an observed UUID
                // we cannot prove that it caught up to the same lead.
                if context.conversation.is_none() {
                    return false;
                }
            } else if seat.kind == SessionKind::Claude && context.conversation.is_none() {
                // Pre-conversation ledgers referred to the seat. A modern
                // unnamed Claude start always carries a baseline above.
                context.conversation = seat.kind.conversation_key(seat);
            }
            if context
                .conversation
                .as_ref()
                .is_some_and(|key| seat.kind.conversation_key(seat).as_ref() != Some(key))
            {
                return false;
            }
            context.claude_seat = None;
            context.observed_transcript = None;
            seat.kind.is_agent()
        });
        let still = |id: &uuid::Uuid, told: &crownrules::Told| {
            let Some(seat) = self.board.session(*id) else { return false };
            if seat.kind != SessionKind::Claude {
                // Codex compares the selected thread and item on its next snapshot.
                return true;
            }
            let context = &told.context;
            let path = if context.claude_seat.is_some() {
                // Never scan the old seat's transcript for the new lead.
                context
                    .observed_transcript
                    .as_ref()
                    .map(std::path::PathBuf::from)
                    .filter(|p| p.is_file())
                    .or_else(|| {
                        crate::agents::claude::locate_transcript(
                            context.conversation.as_ref()?.parse().ok()?,
                        )
                    })
            } else {
                seat.transcript_path.as_ref().map(std::path::PathBuf::from)
            };
            path.is_none_or(|p| {
                crate::agents::claude::tail::compacted_since(&p, told.told_ms) != Some(true)
            })
        };
        self.crown_rules.restore(ledger.rules, self.crown_docs.view_digest(), still);
        self.crown_recheck_until = now_ms() + recheck_ms();
        self.crown_hands.clear();
        self.open_crown_hands.clear();
        self.crown_wakes.clear();
        self.restore_deliveries(ledger.hands, ledger.open_hands, ledger.wakes);
        // The crown's asks still out come back at their word (T-974); one a
        // turn rode that no kept record names comes back `unknown` (T-938).
        self.restore_crown_asks(out_asks);
        // An overrun owed before the restart whose turn did not come back
        // with its expectation is over (T-1639).
        self.drop_stale_overruns();
        ledger.deferred_preparing.extend(ledger.preparing_hand);
        self.finish_restored_raises(ledger.deferred_preparing);
    }

    /// The hands told and open, and the wakes owed, of the seats on the board.
    /// A wake says `after a restart`.
    fn restore_deliveries(
        &mut self,
        hands: SeatMap<ToldHand>,
        open_hands: SeatMap<crownwake::HandOccurrence>,
        mut wakes: Vec<CrownWake>,
    ) {
        let on_board = |w: &SeatKey| seat_on_board(&self.board, w);
        // An archived worker's hand was forgotten as it went (T-922); one
        // still on file came from a ledger written before that.
        let showing = |w: &SeatKey| {
            on_board(w) && self.board.ticket(w.ticket).is_some_and(|t| !t.is_archived())
        };
        // A turn begun while no daemon listened answered it too: its
        // `UserPromptSubmit` is lost, never queued, and the recovered turn
        // comes back at Low, which takes no hand down. The worker's
        // transcript dates its prompt; a prompt it does not show (none
        // written, or past the window) keeps the reason, and so does a
        // Codex worker, whose rollout is not that format.
        let answered = |w: &SeatKey, hand: &ToldHand| {
            let seat = self.board.seat(*w).filter(|s| s.kind == SessionKind::Claude);
            seat.and_then(|s| s.transcript_path.as_deref()).is_some_and(|path| {
                crate::agents::claude::tail::prompted_since(
                    std::path::Path::new(path),
                    hand.told_ms,
                )
            })
        };
        for (worker, hand) in hands {
            if showing(&worker) && !answered(&worker, &hand) {
                self.crown_hands.insert(worker, hand);
            }
        }
        for (worker, hand) in open_hands {
            let mark = self.board.ticket(worker.ticket).and_then(|t| t.mark_of(worker));
            if showing(&worker) && hand.matches(mark) {
                self.open_crown_hands.insert(worker, hand);
            } else if mark.is_some()
                && self.crown_hands.get(worker).is_some_and(|told| told.id == Some(hand.id))
            {
                // Raised again since: the told one goes, as at the raise.
                self.crown_hands.remove(worker);
            }
        }
        wakes.retain(|w| {
            on_board(&w.worker)
                || w.names_unstarted() && self.board.ticket(w.worker.ticket).is_some()
        });
        wakes.iter_mut().for_each(|w| w.late = true);
        crownwake::restore_wakes(&mut self.crown_wakes, wakes);
    }

    /// A checked ticket write commits a prepared raise. Until then the ledger
    /// still contains the previous hand and wake. Identical projections already
    /// satisfy the new intent, including two replacements in the same second.
    /// Then the clears under way are finished.
    fn finish_restored_raises(&mut self, prepared: Vec<(SeatKey, crownwake::HandOccurrence)>) {
        let owed = !prepared.is_empty();
        for (worker, hand) in prepared {
            let ticket = self.board.ticket(worker.ticket).filter(|t| !t.is_archived());
            if ticket.is_some_and(|t| hand.matches(t.mark_of(worker))) {
                self.commit_prepared_hand(worker, hand);
            }
        }
        let clearing = self.open_crown_hands.values().any(|hand| hand.clearing);
        if owed || clearing {
            self.persist_crown();
        }
        if clearing {
            self.finish_hand_clears();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Captured before T-1059: every saved field populated, in its original order.
    const SAVED_LEDGER: &str = include_str!("fixtures/crown-ledger.json");

    #[test]
    fn every_source_is_tracked_and_persistence_keeps_its_write_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = crate::server::queued_person_push_tests::daemon(dir.path());
        let saved = parse(SAVED_LEDGER).unwrap();
        d.board.crown = saved.crown;
        d.crown_wakes = saved.wakes.into();
        d.crown_heard = saved.heard.into_iter().collect();
        d.turns_open = saved.turns_open.into_iter().collect();
        d.turn_asks = saved.asks.into_iter().collect();
        d.lingered = saved.lingered.into_iter().collect();
        d.crown_watched = saved.watched.into_iter().collect();
        d.crown_held = saved.held.into_iter().collect();
        d.crown_hands = saved.hands.into_iter().collect();
        d.crown_wake_entering = saved.entering.into();
        d.crown_wakes_taken = saved.taken.into();
        d.restore_crown_asks(saved.out_asks);
        d.crown_expects = saved.expects.into_iter().collect();
        assert!(d.ledger_dirty());
        d.persist_crown();
        let file = d.paths.crown_file();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), SAVED_LEDGER);
        assert!(!d.ledger_dirty());

        // Give the file a distinct time: even a same-byte rewrite is observable.
        let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(old).unwrap();
        let modified = || std::fs::metadata(&file).unwrap().modified().unwrap();
        d.persist_crown();
        assert_eq!(modified(), old, "a clean tick writes nothing");

        // Independent of the production mapping: each source alone must dirty
        // the ledger, and a successful same-byte save must clear its mark.
        macro_rules! touch_each {
            ($($field:ident),+ $(,)?) => {$(
                std::ops::DerefMut::deref_mut(&mut d.$field);
                assert!(d.ledger_dirty(), stringify!($field));
                d.persist_crown();
                assert!(!d.$field.is_dirty(), stringify!($field));
                assert!(!d.ledger_dirty(), stringify!($field));
                assert_eq!(modified(), old, "a no-op mutation writes nothing");
            )+};
        }
        touch_each!(
            crown_wakes,
            crown_heard,
            turns_open,
            turn_asks,
            lingered,
            crown_watched,
            crown_watch_merged,
            crown_watch_queued,
            crown_followed,
            crown_held,
            crown_hands,
            open_crown_hands,
            preparing_hand,
            deferred_ledger,
            orphan_raises,
            crown_wake_entering,
            crown_wakes_taken,
            crown_agy_wakes,
            crown_asks,
            crown_expects,
        );

        d.crown_watched.clear();
        d.crown_barred = true;
        d.persist_crown();
        assert!(d.ledger_dirty(), "barred writes keep the marks");
        assert_eq!(modified(), old);
        d.crown_barred = false;
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        d.persist_crown();
        assert!(d.ledger_dirty(), "a failed write keeps the marks for the next tick");
        std::fs::remove_dir(&file).unwrap();
        d.persist_crown();
        assert!(!d.ledger_dirty());
        assert!(parse(&std::fs::read_to_string(&file).unwrap()).unwrap().watched.is_empty());

        d.board.crown = Some(ulid::Ulid::from_parts(1, 2));
        assert!(d.ledger_dirty(), "changing crowns needs no tracked mutation");
        d.persist_crown();
        assert!(!d.ledger_dirty());
        assert_eq!(parse(&std::fs::read_to_string(&file).unwrap()).unwrap().crown, d.board.crown);
        d.board.crown = None;
        assert!(d.ledger_dirty());
        d.persist_crown();
        assert!(!d.ledger_dirty());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\n  \"schema_version\": 2\n}");
    }

    /// A tick that finds nothing new builds no ledger (T-839): with every
    /// kind of record standing, no stage may take a source for writing.
    #[test]
    fn an_idle_tick_leaves_the_ledger_clean() {
        let mut b = crate::server::crownask::ledger_tests::bed("idle-tick");
        let (worker, seat) = (SeatKey::primary(b.worker), b.seat);
        let now = mesimon_core::clock::now_ms();
        let agy = serde_json::json!({
            "delivery": ulid::Ulid::new(), "session": seat, "pane": "100:%1",
            "text": "T-2 finished", "telling": {}, "look": true,
            "wakes": [{"worker": worker, "cause": "finished", "finished": false, "late": false}],
        });
        b.d.crown_agy_wakes.push(serde_json::from_value(agy).unwrap());
        b.d.crown_heard.insert(worker, Heard::default());
        b.d.turns_open.insert(worker);
        b.d.turn_asks.insert(worker, TurnAsk::Crown(b.crown));
        b.d.lingered.insert(seat);
        b.d.crown_watched.insert(b.worker);
        let hand = ToldHand { id: None, reason: "which key?".into(), told_ms: now };
        b.d.crown_hands.insert(worker, hand);
        let expect = serde_json::json!({"expect_secs": 3600, "began_ms": now, "session": seat});
        b.d.crown_expects.insert(worker, serde_json::from_value(expect).unwrap());
        b.d.persist_crown();
        assert!(!b.d.ledger_dirty());
        // A tick's own save clears the marks: with writes barred they stay.
        b.d.crown_barred = true;
        for tick in 1..=8 {
            b.d.on_tick();
            assert!(!b.d.ledger_dirty(), "tick {tick}");
        }
        assert_eq!(b.d.crown_agy_wakes.len(), 1, "the wake was there to be looked at");
        assert!(b.d.crown_heard.contains_key(worker) && b.d.crown_expects.contains_key(worker));
    }

    /// The seam only shortens the window (T-1004): a zero, a value past the
    /// default (which would overflow the clock's sum) or one unreadable is
    /// the default.
    #[test]
    fn the_recheck_seam_only_shortens_the_window() {
        assert_eq!(recheck_bound(Some("8000")), 8000);
        assert_eq!(recheck_bound(Some(" 1 ")), 1);
        assert_eq!(recheck_bound(Some(&RECHECK_MS.to_string())), RECHECK_MS);
        for bad in ["0", "60001", "18446744073709551615", "soon", ""] {
            assert_eq!(recheck_bound(Some(bad)), RECHECK_MS, "{bad:?}");
        }
        assert_eq!(recheck_bound(None), RECHECK_MS);
    }

    fn parse(text: &str) -> std::result::Result<Ledger, (Option<u32>, String)> {
        store::parse_versioned(text, CROWN_SCHEMA)
    }

    /// The ledger round-trips through its own bytes, and a newer build's
    /// file is refused rather than guessed at.
    #[test]
    fn the_ledger_round_trips_and_a_newer_one_is_refused() {
        let w = ulid::Ulid::from_parts(1, 7);
        let mut ledger = Ledger { schema_version: PRE_EXIT_SCHEMA, ..Ledger::default() };
        ledger.crown = Some(ulid::Ulid::from_parts(1, 1));
        ledger.wakes = serde_json::from_str(&format!(
            r#"[{{"worker":"{w}","cause":"answered","finished":false,"late":false}}]"#
        ))
        .unwrap();
        ledger.heard.insert(SeatKey::primary(w), Heard::default());
        ledger.lingered.insert(uuid::Uuid::from_u128(5));
        ledger
            .expects
            .insert(SeatKey::primary(w), serde_json::from_str(r#"{"expect_secs":60}"#).unwrap());
        ledger.turns_open.insert(SeatKey::primary(w));
        ledger.asks.insert(SeatKey::primary(w), TurnAsk::Crown(ulid::Ulid::from_parts(1, 1)));
        ledger.watched.insert(ulid::Ulid::from_parts(1, 9));
        ledger.held.insert(ulid::Ulid::from_parts(1, 11));
        ledger.hands.insert(
            SeatKey::primary(w),
            ToldHand { id: None, reason: "which key?".into(), told_ms: 7 },
        );
        ledger.entering = Some(Entering {
            crown: ulid::Ulid::from_parts(1, 1),
            session: uuid::Uuid::from_u128(5),
            text: "T-7 finished its turn".into(),
            wakes: Vec::new(),
            telling: Default::default(),
            person_came: true,
            frame: Some("01SUBMIT".into()),
            pane: Some("123:%4".into()),
            expires_ms: Some(9),
            parked: false,
        });
        // T-990: a wake told at its frame's take, kept for its refusal.
        ledger.taken = vec![Entering {
            crown: ulid::Ulid::from_parts(1, 1),
            session: uuid::Uuid::from_u128(5),
            text: "T-7 raised its hand".into(),
            wakes: Vec::new(),
            telling: Default::default(),
            person_came: false,
            frame: Some("01TAKEN".into()),
            pane: Some("123:%4".into()),
            expires_ms: Some(9),
            parked: false,
        }];
        ledger.out_asks.insert(
            SeatKey::primary(w),
            vec![KeptAsk {
                queued: None,
                id: ulid::Ulid::from_parts(1, 12),
                crown: ulid::Ulid::from_parts(1, 1),
                session: Some(uuid::Uuid::from_u128(5)),
                pane: Some("123:%4".into()),
                frame: Some("01SUBMIT".into()),
                submit: true,
                own_turn: true,
                agy_queued: false,
                released: false,
                handed: true,
                since_ms: 9,
                text: Some("reply with mango".into()),
                compact_turn: None,
                codex: None,
                again: false,
            }],
        );
        let text = serde_json::to_string_pretty(&ledger).unwrap();
        assert_eq!(text, SAVED_LEDGER, "the saved schema, field order and bytes stay fixed");
        let back = parse(&text).unwrap();
        assert_eq!(serde_json::to_string_pretty(&back).unwrap(), text);
        assert_eq!(back.out_asks, ledger.out_asks, "T-974: the asks out keep their word");
        let taken = back.taken.iter().filter_map(|e| e.frame.as_deref()).collect::<Vec<_>>();
        assert_eq!(taken, ["01TAKEN"], "T-990: a taken wake survives the restart");
        let newer = format!("{{\"schema_version\": {}}}", CROWN_SCHEMA + 1);
        assert!(matches!(parse(&newer), Err((Some(_), _))));
        assert!(matches!(parse("{"), Err((None, _))));
        // An empty file of this schema is an empty ledger.
        assert!(parse("{\"schema_version\": 1}").unwrap().heard.is_empty());
        assert!(parse("{\"schema_version\": 1}").unwrap().watched.is_empty());
        assert!(parse("{\"schema_version\": 1}").unwrap().held.is_empty());
        assert!(parse("{\"schema_version\": 1}").unwrap().hands.is_empty());
        assert!(parse("{\"schema_version\": 1}").unwrap().entering.is_none());
        assert!(parse("{\"schema_version\": 2}").unwrap().out_asks.is_empty());
    }

    /// T-936: a schema-1 ledger reads as it was under schema 2, its wakes
    /// and baselines kept; a schema-2 ledger holds a failed turn's wake
    /// with its reason through its own bytes.
    #[test]
    fn a_schema_1_ledger_reads_and_a_failed_wake_round_trips() {
        let crown = ulid::Ulid::from_parts(1, 1);
        let w = ulid::Ulid::from_parts(1, 7);
        let told = r#"{"tip": "aaa", "merge": "ahead", "ahead": 1, "column": "REVIEW"}"#;
        let v1 = format!(
            r#"{{"schema_version": 1, "crown": "{crown}",
                "wakes": [{{"worker": "{w}", "cause": "delivered", "to": {told}}}],
                "heard": {{"{w}": {{"judged": {told}, "told": {told}}}}}}}"#
        );
        let old = parse(&v1).unwrap();
        assert_eq!((old.wakes.len(), old.heard.len()), (1, 1));
        let v2 = format!(
            r#"{{"schema_version": 2, "crown": "{crown}",
                "wakes": [{{"worker": "{w}", "cause": "failed",
                    "failed": {{"session": "{}", "turn": "turn-a", "reason": "server"}}}}]}}"#,
            uuid::Uuid::nil()
        );
        let ledger = parse(&v2).unwrap();
        let text = serde_json::to_string_pretty(&ledger).unwrap();
        assert!(text.contains(r#""cause": "failed""#) && text.contains(r#""reason": "server""#));
        assert_eq!(serde_json::to_string_pretty(&parse(&text).unwrap()).unwrap(), text);
    }

    /// T-936, T-938: a schema-1 build (its reader asks for schema 1) meets
    /// a schema-2 ledger that holds a failed turn's wake and a crown ask by
    /// its id, neither of which it can read: the file is left byte for byte,
    /// its writes are barred, and nothing is quarantined, so a newer build
    /// gets its ledger back whole.
    #[test]
    fn a_schema_1_reader_leaves_a_schema_2_ledger_alone() {
        let dir = std::env::temp_dir().join(format!("msmn-crown-ledger-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("crown.json");
        let text = format!(
            r#"{{"schema_version": 2, "crown": "{c}", "asks": {{"{w}": {asked}}},
                "wakes": [{{"worker": "{w}", "cause": "failed",
                    "failed": {{"session": "{}", "turn": "turn-a", "reason": "server"}}}}]}}"#,
            uuid::Uuid::nil(),
            c = ulid::Ulid::from_parts(1, 1),
            w = ulid::Ulid::from_parts(1, 7),
            asked = serde_json::to_string(&TurnAsk::Asked {
                crown: ulid::Ulid::from_parts(1, 1),
                ask: ulid::Ulid::from_parts(1, 9),
                said: crownwake::Said::Sent,
            })
            .unwrap(),
        );
        std::fs::write(&file, &text).unwrap();
        let (ledger, notices, barred) =
            store::load_versioned::<Ledger>(&file, 1, "the crown's ledger", "");
        assert!(ledger.is_none(), "nothing read");
        assert!(barred, "its writes are barred: {notices:?}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "the bytes are untouched");
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, ["crown.json"], "no quarantine");
        // This build reads it.
        let (ledger, _, barred) =
            store::load_versioned::<Ledger>(&file, CROWN_SCHEMA, "the crown's ledger", "");
        assert!(ledger.is_some_and(|l| l.wakes.len() == 1 && l.asks.len() == 1) && !barred);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A schema 1 ledger (before T-938) reads at schema 2: its crown turn
    /// is the old variant, its wake has no ask. An ask by id round-trips.
    #[test]
    fn a_schema_one_ledger_reads_and_an_ask_by_id_round_trips() {
        let w = ulid::Ulid::from_parts(1, 7);
        let c = ulid::Ulid::from_parts(1, 1);
        let v1 = format!(
            r#"{{"schema_version": 1, "crown": "{c}", "asks": {{"{w}": {{"crown": "{c}"}}}},
               "wakes": [{{"worker": "{w}", "cause": "answered", "finished": false, "late": false}}]}}"#
        );
        let old = parse(&v1).unwrap();
        assert_eq!(old.asks.get(SeatKey::primary(w)), Some(&TurnAsk::Crown(c)));
        assert_eq!(old.wakes.len(), 1);
        let ask = ulid::Ulid::from_parts(1, 9);
        let mut ledger = Ledger { schema_version: CROWN_SCHEMA, ..Ledger::default() };
        ledger.asks.insert(
            SeatKey::primary(w),
            TurnAsk::Asked { crown: c, ask, said: crownwake::Said::Taken },
        );
        let text = serde_json::to_string(&ledger).unwrap();
        assert!(text.contains(r#""said":"taken""#), "{text}");
        assert_eq!(
            parse(&text).unwrap().asks.get(SeatKey::primary(w)),
            Some(&TurnAsk::Asked { crown: c, ask, said: crownwake::Said::Taken })
        );
    }

    /// T-973: the crown's expectations ride the ledger through its own
    /// bytes, beside the overrun wake owed for one; a schema-1 reader leaves
    /// that ledger alone, as it does T-936's.
    #[test]
    fn an_expectation_and_its_overrun_wake_round_trip() {
        let w = ulid::Ulid::from_parts(1, 7);
        let v2 = format!(
            r#"{{"schema_version": 2, "crown": "{c}",
                "wakes": [{{"worker": "{w}", "cause": "overrun",
                    "overrun": {{"expected_secs": 60, "running_secs": 75}}}}],
                "expects": {{"{w}": {{"ask": "{a}", "expect_secs": 60, "began_ms": 5,
                    "session": "{s}", "told": true}}}}}}"#,
            c = ulid::Ulid::from_parts(1, 1),
            a = ulid::Ulid::from_parts(1, 9),
            s = uuid::Uuid::nil(),
        );
        let ledger = parse(&v2).unwrap();
        assert_eq!(ledger.wakes.len(), 1);
        let e = ledger.expects.get(SeatKey::primary(w)).unwrap();
        assert!(e.told && e.began_ms == Some(5) && e.ask == Some(ulid::Ulid::from_parts(1, 9)));
        let text = serde_json::to_string_pretty(&ledger).unwrap();
        assert!(text.contains(r#""cause": "overrun""#) && text.contains(r#""running_secs": 75"#));
        assert_eq!(serde_json::to_string_pretty(&parse(&text).unwrap()).unwrap(), text);
        assert!(parse("{\"schema_version\": 1}").unwrap().expects.is_empty());
        let old = store::parse_versioned::<Ledger>(&text, 1);
        assert!(matches!(old, Err((Some(2), _))), "a schema-1 reader refuses it whole");
    }

    /// Not an assertion about wall clock (see `search.rs`): the number in
    /// STALE-MAP's T-839 block. `persist_crown` builds `Daemon::ledger` and
    /// its text to compare with the last write; this is that work on a
    /// ledger that heard 650 workers, a `Daemon` being no unit test's.
    #[test]
    #[ignore = "prints a timing; run with --ignored"]
    fn how_long_a_big_crown_ledger_check_takes() {
        let told = r#"{"tip":"0123456789abcdef0123456789abcdef01234567","merge":"ahead","ahead":3,"column":"REVIEW"}"#;
        let heard: Vec<String> = (0..650u128)
            .map(|n| {
                let w = ulid::Ulid::from_parts(1, n + 10);
                format!(r#""{w}": {{"judged": {told}, "told": {told}}}"#)
            })
            .collect();
        let text = format!(
            r#"{{"schema_version": 1, "crown": "{}", "heard": {{{}}}}}"#,
            ulid::Ulid::from_parts(1, 1),
            heard.join(",")
        );
        let ledger = parse(&text).unwrap();
        let mut held: Tracked<SeatMap<Heard>> = ledger.heard.clone().into();
        let build = |held: &SeatMap<Heard>| Ledger {
            schema_version: CROWN_SCHEMA,
            crown: ledger.crown,
            heard: held.iter().map(|(w, h)| (*w, h.clone())).collect(),
            ..Ledger::default()
        };
        let written = serde_json::to_string_pretty(&build(&held)).unwrap();
        let t0 = std::time::Instant::now();
        for _ in 0..20 {
            let now = serde_json::to_string_pretty(&build(&held)).unwrap();
            assert_eq!(now, written);
        }
        println!(
            "unchanged     {:>8.2} ms, {} bytes, built and compared",
            t0.elapsed().as_secs_f64() * 1e3 / 20.0,
            written.len()
        );
        // `persist_crown` since T-839: no field marked, nothing built.
        held.mark_clean();
        let t0 = std::time::Instant::now();
        for _ in 0..20 {
            if held.is_dirty() {
                let _ = serde_json::to_string_pretty(&build(&held)).unwrap();
            }
        }
        println!("unchanged     {:>8.5} ms, unmarked", t0.elapsed().as_secs_f64() * 1e3 / 20.0);
    }
}
