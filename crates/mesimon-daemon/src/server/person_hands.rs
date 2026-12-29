//! Writer entry for explicit changes to a ticket's hands for the person.
//! The session's UUID comes from its authenticated envelope. Crown-directed
//! raises continue through the existing wake and told-hand acknowledgement.
use super::{authorize, now_ms, store, Action, Daemon, Decision, Principal, Resource, Response};
use mesimon_core::person_hand::rule::{self, Why};
use mesimon_core::person_hand::{self, change, Change, HandStatus, Outcome, PersonHands, Refusal};
use mesimon_core::seat::SeatKey;

pub(super) enum Edit<'a> {
    Raise { reason: &'a str, id: Option<&'a str> },
    Withdraw { id: &'a str },
    Lower { id: &'a str, revision: Option<u64> },
}

/// A fresh hand id, later than every id this daemon minted before, so two
/// hands raised in one millisecond keep their raise order by id.
pub(super) fn fresh_id() -> String {
    static GENERATOR: std::sync::Mutex<ulid::Generator> =
        std::sync::Mutex::new(ulid::Generator::new());
    let mut generator = GENERATOR.lock().unwrap_or_else(|e| e.into_inner());
    generator.generate().unwrap_or_else(|_| ulid::Ulid::new()).to_string()
}

/// A phone's Lower of a hand of words on a ticket another computer holds.
const LOWER_ELSEWHERE: &str = "this ticket is on another computer: lower the hand there";
/// Lower of an ask its agent is still there for.
const LOWER_ANSWERABLE: &str = "only an answer or its agent closes this ask";
/// What every receipt says a hand for the person does.
pub(super) const STAYS: &str = "This hand stays until the person lowers it or you withdraw it.";

fn refused(r: Refusal, hands: &PersonHands) -> Response {
    let message = match r {
        Refusal::EmptyReason => "reason is empty once sanitized".to_string(),
        Refusal::LongReason { bytes } => format!(
            "reason is {bytes} UTF-8 bytes; the line on the board holds {}. Nothing was raised or \
             changed. An ask's why holds {} and its detail {}.",
            mesimon_core::board::RAISE_REASON_MAX_BYTES,
            answers::WHY_MAX_BYTES,
            person_hand::DETAIL_MAX_BYTES,
        ),
        Refusal::UnknownHand => "hand is not open on this ticket".to_string(),
        Refusal::NotAsker => "that hand is not this session's to change".to_string(),
        Refusal::AlreadyHasWords { id } => {
            format!("this session's open hand {id} already has those words")
        }
        Refusal::Full { oldest } => {
            let words = hands.open(&oldest).map(|h| h.reason.as_str()).unwrap_or_default();
            // A question already ends its sentence: no "?." after it.
            let stop = if words.ends_with(['?', '!', '.']) { "" } else { "." };
            format!(
                "Nine hands are open. Oldest: {oldest} — {words}{stop} You can replace the words of \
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
        let target = match &edit {
            Edit::Raise { id, .. } => *id,
            Edit::Lower { id, .. } | Edit::Withdraw { id } => Some(*id),
        };
        if let Some(h) = target.and_then(|id| t.open_hands.iter().find(|h| h.id == id)) {
            if matches!(edit, Edit::Withdraw { .. } | Edit::Lower { .. }) {
                if let Err(reason) = self.check_proposal_release(h) {
                    return answers::error(reason);
                }
            }
            let caller = match by {
                Principal::Paired { .. } => rule::Caller::Phone,
                _ => rule::Caller::Board,
            };
            let refusal = self.hand_rule(ticket, h).lower_refusal(caller);
            // Only the person can lower an ask, stranded or with its answer's
            // delivery unknown. Recheck both the revision and the seat here,
            // even if the page offered Lower.
            if let Edit::Lower { revision: Some(seen), .. } = edit {
                if h.ask.is_none() || seen != h.revision {
                    return answers::error(format!("ask changed; current revision {}", h.revision));
                }
                // The hand rule says when an ask may be lowered.
                if refusal == Some(Why::NeedsTyped) {
                    return answers::error(LOWER_ANSWERABLE);
                }
            } else if h.ask.is_some() {
                return answers::error("this ask needs its typed action and revision");
            } else if refusal == Some(Why::Elsewhere) {
                // A phone lowers a hand of words through the computer that
                // holds its ticket (the person's decision, T-1952).
                return answers::error(LOWER_ELSEWHERE);
            }
        }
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
                let conversation =
                    self.hand_recipient(asker).map(|d| d.conversation).unwrap_or_default();
                let fresh =
                    Change::Raise { asker, conversation: &conversation, fresh_id: "", reason };
                // A renewal of a hand waiting on this asker is that hand too
                // (T-1633): a crown claiming the ticket since never takes it.
                let replays = matches!(
                    change(&mut replay, fresh, now),
                    Ok(Outcome::AlreadyOpen { .. } | Outcome::Renewed { .. })
                );
                // A worker the crown claims keeps main's single, transient
                // mark and the crown's wake (ruling 7).
                if !replays && self.hand_is_the_crowns(self.seat_key_of(asker, ticket)) {
                    return self.agent_raise_hand(by, ticket, reason);
                }
                self.raise_person_hand(by, asker, ticket, reason, now)
            }
            (Edit::Raise { reason, id: Some(id) }, Some(asker)) => {
                let mut hands = t.person_hands();
                match change(&mut hands, Change::Replace { asker, id, reason }, now) {
                    Ok(outcome) => {
                        let renewed = matches!(outcome, Outcome::Renewed { .. });
                        if renewed {
                            if let Some(h) = hands.open_hands.iter_mut().find(|h| h.id == id) {
                                if let Some(dest) =
                                    person_hand::crown_recipient(&self.board, ticket, h)
                                {
                                    h.details.conversation = dest.conversation;
                                }
                            }
                        }
                        let hand = hands.open(id).cloned().unwrap_or_default();
                        let open_count = hands.count_for(asker) as u64;
                        if t.open_hands != hands.open_hands {
                            if let Err(message) = self.save_person_hands(ticket, hands) {
                                return Response::Err { message };
                            }
                            self.feed.board(by.actor(), "raise_hand", Some(ticket));
                        }
                        Response::AgentHandReceipt {
                            id: hand.id,
                            reason: hand.reason,
                            status: if renewed { "renewed" } else { "replaced" }.into(),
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
            (Edit::Lower { id, .. }, None) => {
                // The person's question back is on its way to the asker
                // (T-1633): the hand is lowered once it has arrived.
                let on_the_way = |h: &person_hand::OpenHand| {
                    self.hand_rule(ticket, h).lower_refusal(rule::Caller::Board)
                        == Some(Why::OnTheWay)
                };
                if t.open_hands.iter().any(|h| h.id == id && on_the_way(h)) {
                    return answers::error("its words are on the way");
                }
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
        let dest = self.hand_recipient(asker);
        let conversation = dest.as_ref().map(|d| d.conversation.clone()).unwrap_or_default();
        let raise = Change::Raise { asker, conversation: &conversation, fresh_id: &fresh, reason };
        let outcome = change(&mut hands, raise, now);
        let (id, status, age_secs) = match outcome {
            Ok(Outcome::Added) => (fresh, "opened", 0),
            Ok(Outcome::Renewed { id }) => (id, "renewed", 0),
            Ok(Outcome::AlreadyOpen { id, age_secs }) => (id, "already_open", age_secs),
            Ok(_) => unreachable!("a raise adds or replays"),
            Err(r) => return refused(r, &hands),
        };
        let reason = hands.open(&id).map(|h| h.reason.clone()).unwrap_or_default();
        let open_count = hands.count_for(asker) as u64;
        if matches!(status, "opened" | "renewed") {
            if let (Some(dest), Some(hand)) =
                (dest, hands.open_hands.iter_mut().find(|h| h.id == id))
            {
                hand.details.conversation = dest.conversation;
            }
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
    pub(super) fn hand_is_the_crowns(&self, seat: impl Into<SeatKey>) -> bool {
        let seat = seat.into();
        self.board
            .crown_holder()
            .is_some_and(|c| self.crown_claims(seat, c.id, super::crownwake::WakeCause::Raised))
    }

    /// Write the ticket's hands, save and broadcast once. A save that fails
    /// leaves memory as it was and says why: no receipt promises a hand the
    /// next restart would not find.
    pub(super) fn save_person_hands(
        &mut self,
        ticket: ulid::Ulid,
        hands: PersonHands,
    ) -> Result<(), String> {
        self.save_ticket_change(ticket, |t| {
            t.open_hands = hands.open_hands;
            t.closed_hands = hands.closed_hands;
        })?;
        // An assistant's answer that came off one of these hands keeps its
        // words only while the hand stands as it was given back (T-2066).
        self.assistant_hand_words_settle(ticket);
        Ok(())
    }

    /// A v7 `[raised]` left on a ticket the crown does not claim becomes one
    /// `legacy` hand for the person, saved once (ruling 12). A claimed mark
    /// keeps main's crown delivery.
    pub(super) fn adopt_unclaimed_hands(&mut self) {
        // Decided once, here: an unflagged v7 `[raised]` the crown claims at
        // load is a mark for the crown from now on; any other is the
        // person's `legacy` hand. A flagged mark is the crown's already.
        let unflagged: Vec<_> = self
            .board
            .tickets
            .iter()
            .filter(|t| t.raised.as_ref().is_some_and(|r| !r.for_crown))
            .map(|t| (t.id, self.hand_is_the_crowns(SeatKey::primary(t.id))))
            .collect();
        for (id, claimed) in unflagged {
            if let Some(t) = self.board.ticket_mut(id) {
                match (claimed, t.raised.as_mut()) {
                    (true, Some(mark)) => mark.for_crown = true,
                    _ => {
                        t.adopt_legacy_hand();
                    }
                }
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

#[cfg(test)]
mod refusal_words {
    use super::*;

    #[test]
    fn a_full_ticket_names_a_question_without_a_second_stop() {
        let hands = PersonHands {
            open_hands: vec![person_hand::OpenHand {
                id: "h1".into(),
                by: String::new(),
                at_ms: 0,
                reason: "Which date?".into(),
                ..Default::default()
            }],
            closed_hands: Vec::new(),
        };
        let Response::Err { message } = refused(Refusal::Full { oldest: "h1".into() }, &hands)
        else {
            panic!()
        };
        assert!(message.contains("Oldest: h1 — Which date? You can"), "{message}");
    }
}

pub(super) mod answers;
pub(super) mod delivery;
pub(super) mod detail;
