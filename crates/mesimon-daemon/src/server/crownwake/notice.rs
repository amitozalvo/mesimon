//! The person-facing age of owed news. Delivery and its receipts own the
//! queue. This projection only observes it and asks the existing pane sampler.
use super::*;
use mesimon_core::board::CrownWakeNotice as Notice;

const HOLD_MS: u64 = 600_000;

fn threshold() -> Duration {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    Duration::from_millis(*MS.get_or_init(|| {
        std::env::var("MESIMON_TEST_WAKE_HOLD_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .filter(|ms| (1..=HOLD_MS).contains(ms))
            .unwrap_or(HOLD_MS)
    }))
}

#[derive(Default)]
pub(in crate::server) struct WakeWatch {
    pane: Option<(String, Option<String>)>,
    reading: Option<(u64, Instant)>,
    unknown_since: Option<Instant>,
    last_read: Option<Instant>,
}

impl WakeWatch {
    pub(in crate::server) fn sampling(&mut self, q: &crate::panes::Query, gen: u64, now: Instant) {
        self.reading = self
            .pane
            .as_ref()
            .filter(|(sid, _)| q.facts && q.screens.contains(sid))
            .map(|_| (gen, now));
    }

    pub(in crate::server) fn completed(&mut self, s: &crate::panes::Sample) -> Option<Instant> {
        let (gen, started) = self.reading.take()?;
        let (sid, _) = self.pane.as_ref()?;
        if gen == s.gen
            && s.screens.contains_key(sid)
            && s.facts
                .as_ref()
                .is_some_and(|facts| facts.iter().any(|f| f.session_name == *sid && !f.pane_dead))
        {
            Some(started)
        } else {
            self.unknown_since = None;
            self.last_read = None;
            None
        }
    }
}

impl Daemon {
    pub(in crate::server) fn refresh_wake_notice(
        &mut self,
        now: Instant,
        read: Option<Instant>,
    ) -> bool {
        let overdue = self.overdue_wake(now, read, threshold());
        let notice = overdue.map(|(reason, _)| reason);
        let changed = self.board.crown_wake_notice != notice;
        self.board.crown_wake_notice = notice;
        self.refresh_hand_waits(now, now_ms(), overdue.and_then(|(_, id)| id)) || changed
    }

    /// The mark is durable, its route is live. Follow the exact raise through
    /// the save broadcast, queued news and the provider's receipt window.
    /// A lost route is visible even if a different crown now owns the seat.
    pub(in crate::server) fn refresh_hand_waits(
        &mut self,
        now: Instant,
        wall: u64,
        notice: Option<ulid::Ulid>,
    ) -> bool {
        use mesimon_core::board::{stamp_secs, CrownWait, CrownWaits};
        use mesimon_core::hand::{CROWN_IDLE_MS, CROWN_UNABLE_MS};
        let mut next = CrownWaits::default();
        let previous = &self.board.crown_waits;
        let mut unable = std::collections::HashMap::new();
        let crown = self.board.crown_holder();
        let available = self.crown_wake_failed_on.is_none()
            && crown.and_then(|t| self.board.live_agent(t.id)).is_some_and(|s| {
                matches!(s.state, SessionState::Running | SessionState::Idle { .. })
            });
        let queued = self
            .crown_wakes
            .iter()
            .chain(self.crown_wake_entering.iter().flat_map(|e| &e.wakes))
            .chain(self.crown_wakes_taken.iter().flat_map(|e| &e.wakes))
            .chain(
                self.crown_agy_wakes
                    .iter()
                    .filter(|e| e.expires_ms.is_some())
                    .flat_map(|e| &e.wakes),
            )
            .filter(|w| w.cause == WakeCause::Raised)
            .filter_map(|w| Some((w.worker, w.hand_id?)));
        // Last wins: a replacement can be preparing over the same preview.
        let preparing = self.preparing_hand.as_ref();
        let routes = queued.chain(preparing.map(|(key, h)| (*key, h.id)));
        for (seat, id) in routes {
            let Some(t) = self.board.ticket(seat.ticket).filter(|t| !t.is_archived()) else {
                continue;
            };
            let Some(mark) = t.mark_of(seat).filter(|r| r.for_crown) else { continue };
            let occurrence = preparing
                .filter(|(key, h)| *key == seat && h.id == id)
                .map(|(_, h)| h)
                .or_else(|| self.open_crown_hands.get(seat));
            if crown.is_none() || !occurrence.is_some_and(|h| h.id == id && h.matches(Some(mark))) {
                continue;
            }
            let before = previous.hands.get(&seat).filter(|w| w.id == id);
            let in_time = stamp_secs(&mark.at)
                .and_then(|s| s.checked_mul(1000))
                .and_then(|at| wall.checked_sub(at))
                .is_some_and(|age| age < CROWN_IDLE_MS);
            let quiet = in_time
                && before.is_none_or(|w| w.quiet)
                && (available || {
                    let since = self.unable_since.get(&id).copied().unwrap_or(now);
                    unable.insert(id, since);
                    now.saturating_duration_since(since) < Duration::from_millis(CROWN_UNABLE_MS)
                });
            let by_notice = before.is_some_and(|w| w.by_notice)
                || (notice == Some(id) && before.is_none_or(|w| w.quiet));
            if notice == Some(id) {
                next.notice = notice;
            }
            next.hands.insert(seat, CrownWait { id, by: mark.by.clone(), quiet, by_notice });
        }
        // Uncrowning drops the private occurrence but leaves the mark.
        // Keep its announcement identity until the mark itself comes down.
        for (seat, old) in &previous.hands {
            if !next.hands.contains_key(seat)
                && self
                    .board
                    .ticket(seat.ticket)
                    .and_then(|t| t.mark_of(*seat))
                    .is_some_and(|r| r.for_crown && r.by == old.by)
            {
                next.hands.insert(*seat, CrownWait { quiet: false, ..old.clone() });
            }
        }
        self.unable_since = unable;
        if next == *previous {
            return false;
        }
        self.board.crown_waits = next;
        true
    }

    fn overdue_wake(
        &mut self,
        now: Instant,
        mut read: Option<Instant>,
        bound: Duration,
    ) -> Option<(Notice, Option<ulid::Ulid>)> {
        let active_agy = self.crown_agy_wakes.iter().any(|w| w.expires_ms.is_some());
        if self.crown_wakes.is_empty() && self.crown_wake_entering.is_none() && !active_agy {
            self.wake_watch = WakeWatch::default();
            return None;
        }
        let crown = self.board.crown_holder()?.id;
        let seat = self.seat_of(crown);
        let pane = match seat {
            QueuedSeat::Pane(id) => self.board.session(id).map(|s| (s.sid16(), s.pane_key.clone())),
            _ => None,
        };
        if self.wake_watch.pane != pane {
            self.wake_watch = WakeWatch { pane: pane.clone(), ..Default::default() };
            read = None;
        }
        read = read.filter(|start| {
            now.saturating_duration_since(*start) <= Duration::from_millis(PERSON_READ_MS * 2)
        });
        let mut recent = false;
        if let Some((sid, _)) = &pane {
            self.want_person(sid);
            let client = self.active_clients.get(sid);
            recent = client == Some(&ClientHold::Recent);
            if client != Some(&ClientHold::Unknown) {
                self.wake_watch.unknown_since = None;
            }
            if let Some(start) = read {
                if self.wake_watch.last_read.is_none_or(|last| {
                    start.saturating_duration_since(last)
                        > Duration::from_millis(PERSON_READ_MS * 2)
                }) {
                    self.wake_watch.unknown_since = None;
                }
                if client == Some(&ClientHold::Unknown) {
                    self.wake_watch.unknown_since.get_or_insert(start);
                }
                self.wake_watch.last_read = Some(start);
            }
        }

        // A returned, folded or partially consumed batch retains only its
        // surviving wakes' ages. Expired agy pastes and taken submits are out.
        let entering = self.crown_wake_entering.as_ref();
        let mut oldest = None;
        let mut observe = |wake: &CrownWake, road| {
            if recent {
                wake.clear_hold_age();
                return;
            }
            let since = wake.held_since.get().unwrap_or(now);
            wake.held_since.set(Some(since));
            if oldest.is_none_or(|(at, _, _)| since < at) {
                oldest = Some((since, road, wake.hand_id));
            }
        };
        for w in self.crown_wakes.iter() {
            observe(w, None);
        }
        if let Some(e) = entering {
            let reason = if e.frame.is_none()
                && !e.parked
                && self.crown_wake_owed(e.session)
                && self.session_kind(e.session) == SessionKind::Codex
            {
                Notice::Draft
            } else {
                Notice::Unavailable
            };
            for w in &e.wakes {
                observe(w, Some(reason));
            }
        }
        for a in self.crown_agy_wakes.iter().filter(|a| a.expires_ms.is_some()) {
            for w in &a.wakes {
                observe(w, Some(Notice::Unavailable));
            }
        }
        let (since, road, hand) = oldest?;
        if now.saturating_duration_since(since) < bound {
            return None;
        }
        let reason = match road {
            Some(reason) => reason,
            None => self.queued_wake_notice(crown, seat, bound, now)?,
        };
        if pane.is_some() {
            // First lighting needs a fresh read. While lit, a change of reason
            // can use the same pane's last read if it qualifies for this wake.
            let sampled = if self.board.crown_wake_notice.is_some() {
                self.wake_watch.last_read
            } else {
                read
            };
            if sampled.is_none_or(|start| start.saturating_duration_since(since) < bound) {
                return None;
            }
        }
        Some((reason, hand))
    }

    fn queued_wake_notice(
        &self,
        crown: ulid::Ulid,
        seat: QueuedSeat,
        bound: Duration,
        now: Instant,
    ) -> Option<Notice> {
        if self.crown_wake_failed_on.is_some()
            || self.crown_wake_entering.as_ref().is_some_and(|e| e.frame.is_some())
        {
            return Some(Notice::Unavailable);
        }
        Some(match self.crown_wake_blocked(crown) {
            Some(WakeHold::PersonAsk) => Notice::PersonAsk,
            Some(WakeHold::NoSeat) => Notice::NoAgent,
            Some(WakeHold::Ack) => Notice::Unavailable,
            Some(WakeHold::Person(PersonHold::Client(ClientHold::Recent))) => return None,
            Some(WakeHold::Person(PersonHold::Client(ClientHold::Unknown))) => {
                if now.saturating_duration_since(self.wake_watch.unknown_since?) < bound {
                    return None;
                }
                Notice::Prompt
            }
            Some(WakeHold::Person(PersonHold::Draft)) => Notice::Draft,
            Some(WakeHold::Busy) => {
                let QueuedSeat::Pane(id) = seat else { return None };
                let s = self.board.session(id)?;
                match &s.state {
                    SessionState::RequiresAction { reason: Reason::Plan } => Notice::Plan,
                    state if state.stopped_on_limit() => Notice::Limit,
                    SessionState::RequiresAction { .. } => Notice::Prompt,
                    SessionState::Running => Notice::Turn,
                    _ if (s.kind == SessionKind::Codex && s.codex_side_work)
                        || (s.state.on_tasks() && mesimon_core::quiet::holds_against_words(s)) =>
                    {
                        Notice::Turn
                    }
                    _ => Notice::Unavailable,
                }
            }
            None => {
                if let QueuedSeat::Pane(id) = seat {
                    let kind = self.session_kind(id);
                    if !self.crown_wake_by_submit(id) && crate::agents::pastes(kind) {
                        let s = self.board.session(id)?;
                        if self.screens.get(&s.sid16()).is_some_and(|(_, screen)| {
                            if kind == SessionKind::Agy {
                                !agy_wake_composer_ready(screen)
                            } else {
                                crate::agents::read_box(kind, screen)
                                    != crate::agents::claude::composer::Composer::Empty
                            }
                        }) {
                            return Some(Notice::Prompt);
                        }
                    }
                }
                Notice::Unavailable
            }
        })
    }
}
