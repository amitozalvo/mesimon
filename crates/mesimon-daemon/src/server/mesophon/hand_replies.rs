//! Recovery for one hand, on its holder's writer: an undelivered answer
//! resent, cancelled or edited. An open hand is answered on the ordinary road
//! (`answer_hand`), its link never read (T-1780).
use super::decisions::refused;
use super::*;
use crate::server::person_hands::answers;
use mesimon_core::person_hand::{
    is_change, rule, AnswerInput, HandOperation, HandReceipt, HandStatus, OpenHand,
    PairedHandOrigin,
};
use ulid::Ulid;
use uuid::Uuid;

#[derive(Clone, PartialEq)]
struct Write {
    ticket: Ulid,
    operation: Uuid,
    origin: PairedHandOrigin,
    previous: Option<Uuid>,
    input: AnswerInput,
}

impl Write {
    fn fingerprint(&self) -> String {
        serde_json::json!(["reply_hand", self.origin, self.ticket, self.previous, self.input])
            .to_string()
    }
}

// A phone button addresses one hand. Require proof that every other
// answer was lowered. Missing history alone cannot make a batch safe.
pub(super) fn sole_open_answer(t: &Ticket, h: &OpenHand, mut op: Uuid) -> bool {
    if t.open_hands
        .iter()
        .any(|other| other.id != h.id && other.responses.iter().any(|r| r.operation == op))
    {
        return false;
    }
    // Each attempt has one record on its first hand, now possibly closed.
    for _ in 0..h.responses.len() {
        let lowered = || {
            t.closed_hands.iter().filter(|c| {
                (c.closed_by == "local" || c.closed_by.starts_with("device:"))
                    && matches!(
                        c.hand.status,
                        HandStatus::DeliveryUnknown | HandStatus::AskerUnavailable
                    )
                    && c.hand.responses.iter().any(|r| r.operation == op)
            })
        };
        let Some(record) = h
            .operations
            .iter()
            .chain(lowered().flat_map(|c| &c.hand.operations))
            .find(|r| r.operation == op)
        else {
            return false;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&record.request) else {
            return false;
        };
        match v[0].as_str() {
            Some("send" | "answer_decision") => {
                return v.as_array().and_then(|a| a.last()).and_then(|a| a.as_array()).is_some_and(
                    |a| {
                        a.iter().any(|input| input["id"] == h.id)
                            && a.iter().all(|input| {
                                input["id"] == h.id || lowered().any(|c| input["id"] == c.hand.id)
                            })
                    },
                )
            }
            Some("reply_hand") => return v[4]["id"] == h.id,
            Some("resend") => match v[1].as_str().and_then(|id| id.parse().ok()) {
                Some(prior) => op = prior,
                None => return false,
            },
            _ => return false,
        }
    }
    false
}

impl Daemon {
    pub(in crate::server) fn hand_review(
        &self,
        ticket: Ulid,
        h: &OpenHand,
    ) -> Option<api::HandReview> {
        if let Some(f) = self.hand_facts(ticket, h) {
            let action = f.recovery()?;
            let answered = h.responses.last().filter(|_| action != rule::Act::Inspect);
            return Some(api::HandReview {
                action: action.word().into(),
                previous: answered.map(|r| r.operation),
            });
        }
        // A proposed setup change, which the rule does not read yet.
        if self.team_viewer_refusal().is_some() || !self.holds_hand_ticket(ticket) {
            return None;
        }
        if is_change(h) {
            // Only an open proposal's prior Clarify uses ReplyHand recovery;
            // committed Apply/Reject/Undo outcomes are never cancelled or edited here.
            let clarify_live = crate::server::proposals::live(h)
                && h.responses.last().is_some_and(|r| r.kind == "clarify")
                && crate::store::proposals::read(&self.paths, &h.id).is_ok();
            if !clarify_live {
                return None;
            }
        }
        let original = self.paired_hand_asker(ticket, h);
        let (action, previous) = match h.status {
            HandStatus::Stale => ("inspect", None),
            HandStatus::UnsafeInput
            | HandStatus::DeliveryUnknown
            | HandStatus::AskerUnavailable => {
                let r = h.responses.last()?;
                let t = self.board.ticket(ticket)?;
                if !sole_open_answer(t, h, r.operation) {
                    return None;
                }
                let eligible = original.filter(|s| {
                    self.hand_recipient(s.id) == r.recipient
                        || mesimon_core::person_hand::crown_recipient(&self.board, ticket, h)
                            .is_some()
                });
                let action = match h.status {
                    HandStatus::AskerUnavailable => "cancel",
                    HandStatus::DeliveryUnknown if eligible.is_some_and(|s| s.state.has_pane()) => {
                        "resend"
                    }
                    HandStatus::UnsafeInput if eligible.is_some() => "edit",
                    _ => return None,
                };
                (action, Some(r.operation))
            }
            HandStatus::Unset
            | HandStatus::Open
            | HandStatus::Queued
            | HandStatus::Sending
            | HandStatus::Waiting
            | HandStatus::Delivered
            | HandStatus::NotSent
            | HandStatus::Withdrawn
            | HandStatus::Cancelled
            | HandStatus::Acknowledged
            | HandStatus::Other(_) => return None,
        };
        Some(api::HandReview { action: action.into(), previous })
    }

    fn hand_write_result(&self, w: &Write, response: Response) -> Reply {
        match response {
            Response::HandReceipt { receipt } => {
                let is_setup = self
                    .board
                    .ticket(w.ticket)
                    .and_then(|t| {
                        t.open_hands
                            .iter()
                            .chain(t.closed_hands.iter().map(|c| &c.hand))
                            .find(|h| h.id == w.input.id)
                    })
                    .is_some_and(is_change);
                match self.control_hand_summary(w.ticket, &w.input.id, true, is_setup) {
                    Some(summary) => Reply::HandDecision {
                        hand: w.input.id.clone(),
                        operation: w.operation,
                        receipt,
                        summary: Box::new(summary),
                    },
                    None => refused("Hand unavailable"),
                }
            }
            Response::Err { message } => refused(message),
            _ => refused("Could not save the hand"),
        }
    }

    // The write's admission, replay included.
    fn check_hand_write(&self, w: &Write) -> Result<(), Box<Reply>> {
        if self.paired_hand_authority(w.ticket, &w.origin) != decisions::HandAuthority::Allowed {
            return Err(Box::new(refused("Answer on the board")));
        }
        let ticket = self.board.ticket(w.ticket).ok_or_else(|| refused("Ticket unavailable"))?;
        let hands = ticket.person_hands();
        if let Some(r) = answers::replay(&hands, w.operation, &w.fingerprint()) {
            return Err(Box::new(self.hand_write_result(w, r)));
        }
        let a = &w.input;
        let changed = || refused("The hand changed. Open it again.");
        let h = hands.open(&a.id).filter(|h| h.revision == a.revision).ok_or_else(changed)?;
        let review = self
            .hand_review(w.ticket, h)
            .filter(|review| review.previous == w.previous)
            .ok_or_else(changed)?;
        if let Some(refusal) = decisions::note_refusal(a) {
            return Err(Box::new(refusal));
        }
        let (kind, text) = match (review.action.as_str(), a.kind.as_str()) {
            ("cancel", "cancel") if a.text == "Cancel" && a.note.is_none() => return Ok(()),
            ("resend", "resend") if a.text == "Send again" && a.note.is_none() => {
                let r = h.responses.last().ok_or_else(changed)?;
                (r.kind.as_str(), r.text.as_str())
            }
            ("edit", kind) if h.responses.last().is_some_and(|r| r.kind == kind) => {
                (kind, a.text.as_str())
            }
            _ => return Err(Box::new(refused("Answer on the board"))),
        };
        if is_change(h) && !matches!(kind, "clarify" | "cancel" | "resend") {
            return Err(Box::new(refused("Answer on the board")));
        }
        if h.ask.as_ref().is_some_and(|ask| {
            kind == "answer" && ask.kind == "decision" && !ask.options.iter().any(|s| s == text)
                || kind == "done" && text != "I’ve done it"
        }) {
            return Err(Box::new(refused("Choose an offered reply")));
        }
        Ok(())
    }

    fn save_hand_write(&mut self, w: &Write) -> Reply {
        let key = w.fingerprint();
        let response = match w.input.kind.as_str() {
            "resend" => self.resend_hand_operation(
                w.ticket,
                w.previous.expect("checked resend"),
                w.operation,
                true,
                key,
                Some(w.origin.clone()),
            ),
            "cancel" => {
                let mut hands = self.board.ticket(w.ticket).expect("checked ticket").person_hands();
                let Some(i) = hands.open_hands.iter().position(|h| h.id == w.input.id) else {
                    return refused("Hand unavailable");
                };
                // Cancel only the last question, preserving any earlier hold.
                let live_proposal = is_change(&hands.open_hands[i])
                    && crate::server::proposals::live(&hands.open_hands[i]);
                let rev_now = hands.open_hands[i].revision;
                let next_rev = if live_proposal { rev_now.saturating_add(1) } else { rev_now };
                let receipt = HandReceipt {
                    status: "cancelled".into(),
                    route: "person".into(),
                    revision: next_rev,
                    ..Default::default()
                };
                hands.open_hands[i].details.operations.push(HandOperation {
                    operation: w.operation,
                    receipt: receipt.clone(),
                    request: key,
                });
                if live_proposal {
                    hands.open_hands[i].details.revision = next_rev;
                    crate::server::proposals::cancel_question(&mut hands.open_hands[i]);
                } else {
                    hands.open_hands[i].details.status = HandStatus::Cancelled;
                    let by = Principal::Paired {
                        device: w.origin.device.clone(),
                        grant: w.origin.grant.clone(),
                    };
                    hands.close(i, by.note_author(), now_ms());
                }
                match self.save_person_hands(w.ticket, hands) {
                    Ok(()) => Response::HandReceipt { receipt },
                    Err(message) => Response::Err { message },
                }
            }
            _ => self.accept_hand_answers(
                w.ticket,
                w.operation,
                vec![w.input.clone()],
                answers::AnswerSource::Reviewed(w.origin.clone(), &key),
                |d, hands| d.save_person_hands(w.ticket, hands),
            ),
        };
        self.hand_write_result(w, response)
    }

    pub(super) fn start_hand_reply(
        &mut self,
        by: &Principal,
        ticket: &str,
        operation: Uuid,
        previous: Option<Uuid>,
        input: AnswerInput,
    ) -> Reply {
        let Some(host) = self.control.stored.as_ref().map(|s| s.host.to_hex()) else {
            return Reply::Revoked;
        };
        let Principal::Paired { grant, device } = by else { return Reply::Revoked };
        let ticket = match self.control_gate(by, ticket, &Action::AnswerHand) {
            Ok(t) => t,
            Err(e) => return refused(e),
        };
        let origin = PairedHandOrigin { host, device: device.clone(), grant: grant.clone() };
        let w = Write { ticket, operation, previous, origin, input };
        if let Err(reply) = self.check_hand_write(&w) {
            return *reply;
        }
        self.save_hand_write(&w)
    }
}
