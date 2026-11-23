//! Writer entry for explicit changes to a ticket's hands for the person.
//! The session's UUID comes from its authenticated envelope. Crown-directed
//! raises continue through the existing wake and told-hand acknowledgement.
use super::{authorize, now_ms, store, Action, Daemon, Decision, Principal, Resource, Response};
use mesimon_core::person_hand::{self, change, Change, Outcome, PersonHands, Refusal};

pub(super) enum Edit<'a> {
    Raise { reason: &'a str, id: Option<&'a str> },
    Withdraw { id: &'a str },
    Lower { id: &'a str },
}

/// A fresh hand id, later than every id this daemon minted before, so two
/// hands raised in one millisecond keep their raise order by id.
fn fresh_id() -> String {
    static GENERATOR: std::sync::Mutex<ulid::Generator> =
        std::sync::Mutex::new(ulid::Generator::new());
    let mut generator = GENERATOR.lock().unwrap_or_else(|e| e.into_inner());
    generator.generate().unwrap_or_else(|_| ulid::Ulid::new()).to_string()
}

/// What every receipt says a hand for the person does.
pub(super) const STAYS: &str = "This hand stays until the person lowers it or you withdraw it.";

fn refused(r: Refusal, hands: &PersonHands) -> Response {
    let message = match r {
        Refusal::EmptyReason => "reason is empty once sanitized".to_string(),
        Refusal::UnknownHand => "hand is not open on this ticket".to_string(),
        Refusal::NotAsker => "that hand is not this session's to change".to_string(),
        Refusal::AlreadyHasWords { id } => {
            format!("this session's open hand {id} already has those words")
        }
        Refusal::Full { oldest } => {
            let words = hands.open(&oldest).map(|h| h.reason.as_str()).unwrap_or_default();
            format!(
                "Nine hands are open. Oldest: {oldest} — {words}. You can replace the words of \
                 one of your own open hands with raise_hand(id, reason), or withdraw it with \
                 lower_hand(id)."
            )
        }
    };
    Response::Err { message }
}

impl Daemon {
    pub(super) fn edit_person_hand(
        &mut self,
        by: &Principal,
        ticket: ulid::Ulid,
        edit: Edit<'_>,
    ) -> Response {
        // Who may make which edit: an asker raises, rewords and withdraws on
        // its own session's ticket; the person lowers one selected id.
        let asker = match (by, &edit) {
            (Principal::Agent { session }, Edit::Raise { .. } | Edit::Withdraw { .. }) => {
                match self.board.session(*session) {
                    Some(rec) if rec.ticket == ticket => Some(*session),
                    Some(_) => {
                        return Response::Err {
                            message: "a hand goes on this session's own ticket".into(),
                        }
                    }
                    None => return Response::Err { message: "unknown session".into() },
                }
            }
            (Principal::Local | Principal::Paired { .. }, Edit::Lower { .. }) => None,
            _ => {
                return Response::Err { message: "not available to this principal".into() };
            }
        };
        let action = if asker.is_some() { Action::Mutate } else { Action::LowerHand };
        if let Decision::Deny { reason } = authorize(by, &action, &Resource::Ticket { id: ticket })
        {
            return Response::Err { message: format!("denied: {reason}") };
        }
        let Some(t) = self.board.ticket(ticket) else {
            return Response::Err { message: "no such ticket".into() };
        };
        let now = now_ms();
        match (edit, asker) {
            (Edit::Raise { reason, id: None }, Some(asker)) => {
                if t.is_archived() {
                    return Response::Err {
                        message: "this ticket is archived — nothing on the board would show the \
                                  mark"
                            .into(),
                    };
                }
                // The same words already open for the person by this asker
                // are that hand, whoever claims the ticket since (the crown's
                // ruling on the cold read): deduplication comes first.
                let mut replay = t.person_hands();
                let fresh = Change::Raise { asker, fresh_id: "", reason };
                let replays =
                    matches!(change(&mut replay, fresh, now), Ok(Outcome::AlreadyOpen { .. }));
                // A worker the crown claims keeps main's single, transient
                // mark and the crown's wake (ruling 7).
                if !replays && self.hand_is_the_crowns(ticket) {
                    return self.agent_raise_hand(by, ticket, reason);
                }
                self.raise_person_hand(by, asker, ticket, reason, now)
            }
            (Edit::Raise { reason, id: Some(id) }, Some(asker)) => {
                let mut hands = t.person_hands();
                match change(&mut hands, Change::Replace { asker, id, reason }, now) {
                    Ok(_) => {
                        let hand = hands.open(id).cloned().unwrap_or_default();
                        let open_count = hands.count_for(asker) as u64;
                        let changed = t.open_hands != hands.open_hands;
                        if changed {
                            if let Err(message) = self.save_person_hands(ticket, hands) {
                                return Response::Err { message };
                            }
                            self.feed.board(by.actor(), "raise_hand", Some(ticket));
                        }
                        Response::AgentHandReceipt {
                            id: hand.id,
                            reason: hand.reason,
                            status: "replaced".into(),
                            age_secs: person_hand::age_secs(hand.at_ms, now),
                            open_count,
                            stays: STAYS.into(),
                            board_version: self.board_version,
                        }
                    }
                    Err(r) => refused(r, &hands),
                }
            }
            (Edit::Withdraw { id }, Some(asker)) => {
                let mut hands = t.person_hands();
                match change(&mut hands, Change::Withdraw { asker, id }, now) {
                    Ok(_) => {
                        let open_count = hands.count_for(asker) as u64;
                        if let Err(message) = self.save_person_hands(ticket, hands) {
                            return Response::Err { message };
                        }
                        self.feed.board(by.actor(), "lower_hand", Some(ticket));
                        Response::AgentHandWithdrawn {
                            id: id.to_string(),
                            status: "withdrawn".into(),
                            open_count,
                        }
                    }
                    Err(r) => refused(r, &hands),
                }
            }
            (Edit::Lower { id }, None) => {
                let mut hands = t.person_hands();
                let person = by.note_author();
                match change(&mut hands, Change::Lower { id, person: &person }, now) {
                    Ok(_) => {
                        if let Err(message) = self.save_person_hands(ticket, hands) {
                            return Response::Err { message };
                        }
                        self.feed.board(by.actor(), "lower_hand", Some(ticket));
                        Response::Ok
                    }
                    Err(r) => refused(r, &hands),
                }
            }
            _ => Response::Err { message: "not available to this principal".into() },
        }
    }

    /// A new hand for the person, or the open one with the same words.
    pub(super) fn raise_person_hand(
        &mut self,
        by: &Principal,
        asker: uuid::Uuid,
        ticket: ulid::Ulid,
        reason: &str,
        now: u64,
    ) -> Response {
        let Some(t) = self.board.ticket(ticket) else {
            return Response::Err { message: "no such ticket".into() };
        };
        let mut hands = t.person_hands();
        let fresh = fresh_id();
        let outcome = change(&mut hands, Change::Raise { asker, fresh_id: &fresh, reason }, now);
        let (id, status, age_secs) = match outcome {
            Ok(Outcome::Added) => (fresh, "opened", 0),
            Ok(Outcome::AlreadyOpen { id, age_secs }) => (id, "already_open", age_secs),
            Ok(_) => unreachable!("a raise adds or replays"),
            Err(r) => return refused(r, &hands),
        };
        let reason = hands.open(&id).map(|h| h.reason.clone()).unwrap_or_default();
        let open_count = hands.count_for(asker) as u64;
        if status == "opened" {
            if let Err(message) = self.save_person_hands(ticket, hands) {
                return Response::Err { message };
            }
            self.feed.board(by.actor(), "raise_hand", Some(ticket));
        }
        Response::AgentHandReceipt {
            id,
            reason,
            status: status.into(),
            age_secs,
            open_count,
            stays: STAYS.into(),
            board_version: self.board_version,
        }
    }

    /// Whether a raise on this ticket now is the crown's worker mark: a
    /// worker the crown started, watches or holds (main's claim).
    pub(super) fn hand_is_the_crowns(&self, ticket: ulid::Ulid) -> bool {
        self.board
            .crown_holder()
            .is_some_and(|c| self.crown_claims(ticket, c.id, super::crownwake::WakeCause::Raised))
    }

    /// Write the ticket's hands, save and broadcast once. A save that fails
    /// leaves memory as it was and says why: no receipt promises a hand the
    /// next restart would not find.
    pub(super) fn save_person_hands(
        &mut self,
        ticket: ulid::Ulid,
        hands: PersonHands,
    ) -> Result<(), String> {
        let Some(t) = self.board.ticket_mut(ticket) else {
            return Err("no such ticket".into());
        };
        let before = t.clone();
        t.open_hands = hands.open_hands;
        t.closed_hands = hands.closed_hands;
        let saved = t.clone();
        if let Err(e) = store::save_ticket(&self.paths, &saved) {
            if let Some(t) = self.board.ticket_mut(ticket) {
                *t = before;
            }
            return Err(format!("the ticket could not be saved: {e}"));
        }
        self.broadcast();
        Ok(())
    }

    /// The tickets whose crown worker mark the crown claims now.
    pub(super) fn claimed_marks(&self) -> Vec<ulid::Ulid> {
        self.board
            .tickets
            .iter()
            .filter(|t| t.raised.is_some() && self.hand_is_the_crowns(t.id))
            .map(|t| t.id)
            .collect()
    }

    /// The crown's worker marks on `claimed` that no crown claims any more
    /// become the person's hands at that moment (ruling 7, the crown's
    /// ruling on the second read): the worker asked, and nobody else will
    /// hear it. A new native id, the mark's asker, words and raise time, in
    /// raise order, saved; the same words already open for that asker add
    /// no row. From then on it is a hand like any other: it notifies once
    /// as newly opened, and only the person or its asker closes it.
    pub(super) fn promote_orphan_marks(&mut self, claimed: Vec<ulid::Ulid>) {
        let mut moved = false;
        for id in claimed {
            if self.hand_is_the_crowns(id) {
                continue;
            }
            let Some(t) = self.board.ticket_mut(id) else { continue };
            let Some(mark) = t.raised.take() else { continue };
            if !t.open_hands.iter().any(|h| h.by == mark.by && h.reason == mark.reason) {
                let at_ms = mesimon_core::board::stamp_secs(&mark.at).unwrap_or(0) * 1000;
                let at = t.open_hands.iter().position(|h| h.at_ms > at_ms);
                let hand = mesimon_core::person_hand::OpenHand {
                    id: fresh_id(),
                    by: mark.by,
                    at_ms,
                    reason: mark.reason,
                };
                t.open_hands.insert(at.unwrap_or(t.open_hands.len()), hand);
            }
            let t = t.clone();
            let _ = store::save_ticket(&self.paths, &t);
            self.forget_told_hand(id);
            moved = true;
        }
        if moved {
            self.broadcast();
        }
    }

    /// A v7 `[raised]` left on a ticket the crown does not claim becomes one
    /// `legacy` hand for the person, saved once (ruling 12). A claimed mark
    /// keeps main's crown delivery.
    pub(super) fn adopt_unclaimed_hands(&mut self) {
        let unclaimed: Vec<_> = self
            .board
            .tickets
            .iter()
            .filter(|t| t.raised.is_some() && !self.hand_is_the_crowns(t.id))
            .map(|t| t.id)
            .collect();
        for id in unclaimed {
            if let Some(t) = self.board.ticket_mut(id) {
                t.adopt_legacy_hand();
                let t = t.clone();
                let _ = store::save_ticket(&self.paths, &t);
            }
        }
    }

    /// Archive and delete close every open hand for the person (ruling 3).
    /// The caller saves. True when one closed.
    pub(super) fn close_person_hands(&mut self, ticket: ulid::Ulid, by: &str) -> bool {
        let Some(t) = self.board.ticket_mut(ticket) else { return false };
        if t.open_hands.is_empty() {
            return false;
        }
        let now = now_ms();
        t.with_person_hands(|h| change(h, Change::Archive { by }, now)).is_ok()
    }
}

#[cfg(test)]
mod phase1_contract;
