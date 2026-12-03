//! Forge replies and recovery for one hand, on its holder's writer.
use super::*;
use crate::server::person_hands::{answers, delivery};
use mesimon_core::person_hand::{
    is_change, AnswerInput, HandOperation, HandReceipt, OpenHand, PairedHandOrigin,
};
use ulid::Ulid;
use uuid::Uuid;

pub(super) struct Pending {
    write: Write,
    recipient: mesimon_core::person_hand::Recipient,
    checks: Vec<delivery::ForgeCheck>,
    waiters: Vec<(String, u64)>,
}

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

fn refused(words: impl Into<String>) -> Reply {
    Reply::Rejected { message: words.into() }
}

// A recovery button addresses one hand. Even after a sibling has closed or
// fallen out of history, the original send record proves the size of its batch.
fn single_operation(h: &OpenHand, mut op: Uuid) -> bool {
    for _ in 0..h.operations.len() {
        let Some(record) = h.operations.iter().find(|r| r.operation == op) else { return false };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&record.request) else {
            return false;
        };
        match v[0].as_str() {
            Some("send" | "answer_decision") => {
                return v
                    .as_array()
                    .and_then(|a| a.last())
                    .and_then(|a| a.as_array())
                    .is_some_and(|a| a.len() == 1 && a[0]["id"] == h.id)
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
    pub(super) fn hand_review(&self, ticket: Ulid, h: &OpenHand) -> Option<api::HandReview> {
        if is_change(h) || self.team_viewer_refusal().is_some() || !self.holds_hand_ticket(ticket) {
            return None;
        }
        let original = self.paired_hand_asker(ticket, h);
        let (action, previous) = match h.status.as_str() {
            "stale" => ("inspect", None),
            "unsafe_input" | "delivery_unknown" | "asker_unavailable" => {
                let r = h.responses.last()?;
                let t = self.board.ticket(ticket)?;
                let other_member =
                    t.open_hands.iter().chain(t.closed_hands.iter().map(|c| &c.hand)).any(
                        |other| {
                            other.id != h.id
                                && other.responses.iter().any(|s| s.operation == r.operation)
                        },
                    );
                if other_member || !single_operation(h, r.operation) {
                    return None;
                }
                let action = match h.status.as_str() {
                    "asker_unavailable" => "cancel",
                    "delivery_unknown"
                        if original.is_some_and(|s| {
                            s.state.has_pane() && self.hand_recipient(s.id) == r.recipient
                        }) =>
                    {
                        "resend"
                    }
                    "unsafe_input"
                        if original.is_some_and(|s| self.hand_recipient(s.id) == r.recipient) =>
                    {
                        "edit"
                    }
                    _ => return None,
                };
                (action, Some(r.operation))
            }
            "open" if original.is_some() => {
                let ask = h.ask.as_ref()?;
                // An unbound permission URL has no commit a person can grant.
                ask.forge_target.as_ref()?;
                match ask.kind.as_str() {
                    "decision" if (2..=9).contains(&ask.options.len()) => ("answer", None),
                    "step" => ("done", None),
                    _ => return None,
                }
            }
            _ => return None,
        };
        Some(api::HandReview { action: action.into(), previous })
    }

    fn hand_write_result(&self, w: &Write, response: Response) -> Reply {
        match response {
            Response::HandReceipt { receipt } => {
                let summary = self.board.ticket(w.ticket).and_then(|t| {
                    self.control_hand_summaries(t, true)
                        .into_iter()
                        .find(|h| h.row.id == w.input.id)
                });
                match summary {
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

    // Both ends of an off-writer read use this same admission, including replay.
    fn check_hand_write(&self, w: &Write) -> Result<Vec<delivery::ForgeCheck>, Box<Reply>> {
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
        if a.note.as_ref().is_some_and(|n| {
            n.len() > 512 || n.chars().any(char::is_control) || n.contains(['\u{2028}', '\u{2029}'])
        }) {
            return Err(Box::new(refused("A note is one readable line of at most 512 bytes")));
        }
        let (kind, text) = match (review.action.as_str(), a.kind.as_str()) {
            ("cancel", "cancel") if a.text == "Cancel" && a.note.is_none() => return Ok(vec![]),
            ("resend", "resend") if a.text == "Send again" && a.note.is_none() => {
                let r = h.responses.last().ok_or_else(changed)?;
                (r.kind.as_str(), r.text.as_str())
            }
            ("edit", kind) if h.responses.last().is_some_and(|r| r.kind == kind) => {
                (kind, a.text.as_str())
            }
            ("answer", "answer" | "clarify") | ("done", "done" | "clarify") => {
                (a.kind.as_str(), a.text.as_str())
            }
            _ => return Err(Box::new(refused("Answer on the board"))),
        };
        let mut checks = Vec::new();
        if let Some(ask) = &h.ask {
            if kind == "answer" && ask.kind == "decision" && !ask.options.iter().any(|s| s == text)
                || kind == "done" && text != "I’ve done it"
            {
                return Err(Box::new(refused("Choose an offered reply")));
            }
            if let Some(check) = delivery::forge_check(ask, kind, text) {
                if !check.bound() {
                    return Err(Box::new(refused("The forge target could not be verified.")));
                }
                checks.push(check);
            }
        }
        Ok(checks)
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
                let receipt = HandReceipt {
                    status: "cancelled".into(),
                    route: "person".into(),
                    ..Default::default()
                };
                hands.open_hands[i].details.operations.push(HandOperation {
                    operation: w.operation,
                    receipt: receipt.clone(),
                    request: key,
                });
                hands.open_hands[i].details.status = "cancelled".into();
                let by = Principal::Paired {
                    device: w.origin.device.clone(),
                    grant: w.origin.grant.clone(),
                };
                hands.close(i, by.note_author(), now_ms());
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

    pub(super) fn pending_hand_command(
        &self,
        peer: &str,
        grant: BoardId,
        device: DeviceId,
        command: &api::Command,
    ) -> Option<bool> {
        let pending = self.control.forge_hand_reads.values().find(|p| {
            p.write.origin.grant == grant.to_hex()
                && p.write.origin.device == device.to_hex()
                && p.waiters.iter().any(|(at, id)| at == peer && *id == command.id)
        })?;
        Some(matches!(&command.request, api::Request::ReplyHand {ticket,operation,previous,input}
            if ticket == &pending.write.ticket.to_string() && operation == &pending.write.operation &&
                previous == &pending.write.previous && input == &pending.write.input))
    }

    pub(super) fn start_hand_reply(
        &mut self,
        by: &Principal,
        (peer, command): (&str, u64),
        ticket: &str,
        operation: Uuid,
        previous: Option<Uuid>,
        input: AnswerInput,
    ) -> Option<Reply> {
        let Some(host) = self.control.stored.as_ref().map(|s| s.host.to_hex()) else {
            return Some(Reply::Revoked);
        };
        let Principal::Paired { grant, device } = by else { return Some(Reply::Revoked) };
        let ticket = match self.control_gate(by, ticket, &Action::AnswerHand) {
            Ok(t) => t,
            Err(e) => return Some(refused(e)),
        };
        let origin = PairedHandOrigin { host, device: device.clone(), grant: grant.clone() };
        let w = Write { ticket, operation, previous, origin, input };
        let checks = match self.check_hand_write(&w) {
            Ok(c) => c,
            Err(reply) => return Some(*reply),
        };
        let key = (ticket, operation);
        if let Some(p) = self.control.forge_hand_reads.get_mut(&key) {
            if p.write != w || p.checks != checks {
                return Some(refused("Operation already checking different input"));
            }
            if p.waiters.len() >= 64 {
                return Some(refused("Too many pending requests"));
            }
            p.waiters.push((peer.into(), command));
            return None;
        }
        if checks.is_empty() {
            return Some(self.save_hand_write(&w));
        }
        if self.control.forge_hand_reads.len() >= 32 {
            return Some(refused("Too many pending forge checks"));
        }
        let Some(recipient) = self.board.live_agent(ticket).and_then(|s| self.hand_recipient(s.id))
        else {
            return Some(refused("Asker unavailable"));
        };
        self.control.forge_hand_reads.insert(
            key,
            Pending {
                write: w,
                recipient,
                checks: checks.clone(),
                waiters: vec![(peer.into(), command)],
            },
        );
        let repo = self.paths.repo_root.clone();
        let path = self.shell_env.path.clone();
        delivery::answer_worker(
            self.tx.clone(),
            Msg::PairedForgeChecked(ticket, operation, false),
            move || {
                Msg::PairedForgeChecked(
                    ticket,
                    operation,
                    delivery::check_targets(&repo, path.as_deref(), &checks),
                )
            },
        );
        None
    }

    pub(in crate::server) fn finish_hand_reply(&mut self, ticket: Ulid, op: Uuid, ok: bool) {
        let Some(p) = self.control.forge_hand_reads.remove(&(ticket, op)) else { return };
        let reply = match self.check_hand_write(&p.write) {
            Err(reply) => *reply,
            Ok(checks)
                if ok
                    && p.checks == checks
                    && self.hand_recipient(p.recipient.session).as_ref() == Some(&p.recipient) =>
            {
                self.verified_answers = checks;
                let reply = self.save_hand_write(&p.write);
                self.verified_answers.clear();
                reply
            }
            _ => refused(
                "The forge target could not be verified. Check the current target before sending.",
            ),
        };
        let grant = BoardId::parse(&p.write.origin.grant).expect("paired grant");
        let device = DeviceId::parse(&p.write.origin.device).expect("paired device");
        let admitted = self.control_admits(grant, device);
        let reply = if admitted { reply } else { Reply::Revoked };
        for (peer, id) in p.waiters {
            if admitted {
                self.control.remember(grant, id, reply.clone());
            }
            if self.control.peers.get(&peer).is_some_and(|p| {
                p.device == device && p.grant == grant && (p.floor..=p.ceiling).contains(&id)
            }) {
                self.control.answer(&peer, id, reply.clone());
            }
        }
    }
}
