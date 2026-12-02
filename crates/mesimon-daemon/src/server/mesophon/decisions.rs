//! Readable hand state and the paired writer's single local decision.
use super::*;
use mesimon_core::person_hand::{is_change, AnswerInput, OpenHand, PairedHandOrigin, ANSWERED};
use mesimon_core::text::scrub_text;
use ulid::Ulid;
use uuid::Uuid;

#[derive(PartialEq, Eq)]
pub(in crate::server) enum HandAuthority {
    Allowed,
    Held,
    Revoked,
    Elsewhere,
}

impl Daemon {
    /// A cached page carries its visit across reconnects. Once it might have seen
    /// the id as open, dropping a pending hand from that visit would invent a
    /// closure. A newly paired browser has no visit from before its pairing.
    pub(super) fn legacy_hand_refresh(&self, grant: BoardId) -> bool {
        let Some(g) =
            self.control.stored.as_ref().and_then(|s| s.grants.iter().find(|g| g.id == grant))
        else {
            return true;
        };
        self.board.tickets.iter().filter(|t| !t.is_archived()).flat_map(|t| &t.open_hands).any(
            |h| {
                let old_visit = g.paired_ms <= self.control.hand_boot_ms
                    && h.at_ms <= self.control.hand_boot_ms;
                let was_plain_stop = self
                    .control
                    .legacy_hand_visits
                    .get(&grant)
                    .is_some_and(|stops| stops.contains(&h.id));
                let plain_was_visible = h.ask.is_none() || !h.history.is_empty();
                !is_change(h)
                    && ((old_visit && h.ask.is_some())
                        || (h.ask.is_some() && was_plain_stop)
                        || (plain_was_visible
                            && !matches!(h.status.as_str(), "" | "open")
                            && h.responses.last().is_some_and(|r| g.paired_ms <= r.queued_ms)))
            },
        )
    }
    fn holds_hand_ticket(&self, ticket: Ulid) -> bool {
        self.seat_overflowing().is_none()
            && self.seat_remote_owner(ticket).is_none()
            && (self.control_seat_board().is_none()
                || self
                    .seat_holder(ticket)
                    .is_some_and(|(host, _)| self.control_is_this_host(&host)))
    }

    pub(in crate::server) fn paired_hand_authority(
        &self,
        ticket: Ulid,
        origin: &PairedHandOrigin,
    ) -> HandAuthority {
        use HandAuthority::*;
        if self.control.stored.is_none()
            && DeviceId::parse(&origin.host).is_some_and(|host| {
                self.control.retired.is_some_and(|r| r.host == host)
                    || self
                        .team
                        .device
                        .as_ref()
                        .and_then(|d| d.keys())
                        .is_some_and(|k| k.id() == host)
            })
        {
            return Revoked;
        }
        if !self.control_is_this_host(&origin.host) {
            return Elsewhere;
        }
        let (Some(grant), Some(device)) =
            (BoardId::parse(&origin.grant), DeviceId::parse(&origin.device))
        else {
            return Revoked;
        };
        let by = Principal::Paired { device: origin.device.clone(), grant: origin.grant.clone() };
        // The grant is durable. On startup its serving epoch is established later.
        if self.control.identity.is_none()
            && self
                .control
                .stored
                .as_ref()
                .is_some_and(|s| s.grants.iter().any(|g| g.id == grant && g.device == device))
            && !self.control.withheld.contains(&device)
        {
            return Held;
        }
        if !self.control_delivery_grant(grant, device)
            || self.control_gate(&by, &ticket.to_string(), &Action::AnswerHand).is_err()
            || !self.holds_hand_ticket(ticket)
        {
            return Revoked;
        }
        if self.control_live() && self.control_admits(grant, device) {
            Allowed
        } else {
            Held
        }
    }

    pub(in crate::server) fn paired_decision_eligible(&self, ticket: Ulid, h: &OpenHand) -> bool {
        if h.status != "open" || is_change(h) || !self.holds_hand_ticket(ticket) {
            return false;
        }
        let Some(ask) = &h.ask else { return false };
        let Some(s) = self.board.live_agent(ticket) else { return false };
        ask.kind == "decision"
            && (2..=9).contains(&ask.options.len())
            && ask.forge_target.is_none()
            && ask.url.as_deref().is_none_or(|url| {
                matches!(
                    mesimon_core::forge::permission_resource(url),
                    Err(mesimon_core::forge::ResourceError::OrdinaryLink)
                )
            })
            && s.state.has_pane()
            && h.by == mesimon_core::person_hand::author(s.id)
            && !s.observe_only()
            && self.hand_recipient(s.id).is_some_and(|dest| dest.conversation == h.conversation)
    }

    fn hand_summary(
        &self,
        ticket: Ulid,
        h: &OpenHand,
        closed: Option<(&str, u64)>,
    ) -> api::HandSummary {
        let session = h.by.strip_prefix("agent:").unwrap_or("");
        let rec = session.parse().ok().and_then(|id| self.board.session(id));
        let earlier_conversation = !h.conversation.is_empty()
            && rec.is_some_and(|s| {
                self.hand_recipient(s.id).is_none_or(|dest| dest.conversation != h.conversation)
            });
        let setup = is_change(h);
        let response = h.responses.last();
        let declined = response.is_some_and(|r| {
            h.revision == r.revision.saturating_add(2)
                && h.operations
                    .iter()
                    .any(|o| o.operation == r.operation && o.receipt.status == "not_sent")
        });
        let status = if closed.is_none() && h.status == "open" && declined {
            "not_sent"
        } else if closed.is_some()
            && !matches!(
                h.status.as_str(),
                "delivered" | "cancelled" | "withdrawn" | "acknowledged"
            )
        {
            "closed"
        } else if h.status.is_empty() {
            "open"
        } else {
            &h.status
        };
        let action = if closed.is_some() || self.team_viewer_refusal().is_some() {
            ""
        } else if self.paired_decision_eligible(ticket, h) {
            "answer_decision"
        } else if !setup
            && h.ask.is_none()
            && matches!(status, "open" | "waiting")
            && self.holds_hand_ticket(ticket)
            && !earlier_conversation
            && self
                .board
                .live_agent(ticket)
                .is_some_and(|s| s.state.has_pane() && s.id.to_string() == session)
        {
            "lower"
        } else {
            ""
        };
        let closed_by = closed.map(|(by, _)| {
            if by == ANSWERED {
                "answered"
            } else if by == h.by {
                "agent"
            } else {
                "person"
            }
            .into()
        });
        let response = response.filter(|r| {
            r.kind == "answer"
                && h.ask.as_ref().is_some_and(|ask| ask.kind == "decision")
                && !matches!(status, "open" | "withdrawn" | "closed")
        });
        api::HandSummary {
            receipt_omitted: false,
            row: api::HandRow {
                id: h.id.clone(),
                ms: h.at_ms,
                reason: scrub_text(&h.reason),
                closed_by,
                closed_ms: closed.map(|(_, ms)| ms),
                setup,
                revision: h.revision,
            },
            session: session.into(),
            earlier_conversation,
            asker: rec.map_or_else(
                || {
                    if session.is_empty() {
                        "Agent".into()
                    } else {
                        format!("Agent {}", session.chars().take(8).collect::<String>())
                    }
                },
                |s| s.kind.word().into(),
            ),
            kind: h
                .ask
                .as_ref()
                .map_or(if setup { "proposal" } else { "plain" }, |a| &a.kind)
                .into(),
            status: status.into(),
            waits: closed.is_none() && h.needs_person(),
            action: action.into(),
            option: response.map(|r| mesimon_core::text::scrub_lines(&r.text)),
            note: response.and_then(|r| r.note.as_deref().map(scrub_text)),
        }
    }

    pub(super) fn control_hand_summaries(&self, t: &Ticket) -> Vec<api::HandSummary> {
        let mut rows: Vec<_> = t
            .open_hands
            .iter()
            .map(|h| self.hand_summary(t.id, h, None))
            .chain(
                t.closed_hands
                    .iter()
                    .map(|c| self.hand_summary(t.id, &c.hand, Some((&c.closed_by, c.closed_ms)))),
            )
            .collect();
        rows.sort_by(|a, b| {
            mesimon_core::person_hand::raise_order(a.row.ms, &a.row.id)
                .cmp(&mesimon_core::person_hand::raise_order(b.row.ms, &b.row.id))
        });
        rows
    }
    pub(super) fn control_hand_detail(&self, by: &Principal, ticket: &str, hand: &str) -> Reply {
        let Some(t) = self.control_ticket(ticket).and_then(|id| self.board.ticket(id)) else {
            return refused("Ticket unavailable");
        };
        if authorize(by, &Action::Read, &Resource::Ticket { id: t.id }).denied() {
            return Reply::Revoked;
        }
        let Some(h) = t.open_hands.iter().find(|h| h.id == hand) else {
            if let Some(closed) = t.closed_hands.iter().find(|c| c.hand.id == hand) {
                let summary = self.hand_summary(
                    t.id,
                    &closed.hand,
                    Some((&closed.closed_by, closed.closed_ms)),
                );
                return Reply::HandState { summary: Box::new(summary) };
            }
            return refused("Hand unavailable");
        };
        if !self.paired_decision_eligible(t.id, h) {
            return Reply::HandState { summary: Box::new(self.hand_summary(t.id, h, None)) };
        }
        let Some(a) = &h.ask else { return refused("Answer on the board") };
        Reply::HandDetail {
            hand: hand.into(),
            revision: h.revision,
            why: scrub_text(&a.why),
            options: a.options.iter().map(|w| scrub_text(w)).collect(),
            recommend: a.recommend.as_deref().map(scrub_text),
            context_url: a.context_url.as_ref().or(a.url.as_ref()).map(|w| scrub_text(w)),
        }
    }
    pub(super) fn control_answer_decision(
        &mut self,
        by: &Principal,
        ticket: &str,
        operation: Uuid,
        input: AnswerInput,
    ) -> Reply {
        let id = match self.control_gate(by, ticket, &Action::AnswerHand) {
            Ok(id) => id,
            Err(e) => return refused(&e),
        };
        let (Principal::Paired { device, grant }, Some(host)) =
            (by, self.control.stored.as_ref().map(|s| s.host.to_hex()))
        else {
            return Reply::Revoked;
        };
        let origin = PairedHandOrigin { host, device: device.clone(), grant: grant.clone() };
        if self.paired_hand_authority(id, &origin) != HandAuthority::Allowed {
            return refused("Answer on the board");
        }
        if input.note.as_ref().is_some_and(|n| {
            n.len() > 512 || n.chars().any(char::is_control) || n.contains(['\u{2028}', '\u{2029}'])
        }) {
            return refused("A note is one readable line of at most 512 bytes");
        }
        let hand = input.id.clone();
        match self.queue_hand_answers(id, operation, vec![input], Some(origin)) {
            Response::HandReceipt { receipt } => {
                let Some(summary) = self.board.ticket(id).and_then(|t| {
                    self.control_hand_summaries(t).into_iter().find(|s| s.row.id == hand)
                }) else {
                    return refused("Hand unavailable");
                };
                Reply::HandDecision { hand, operation, receipt, summary: Box::new(summary) }
            }
            Response::Err { message } => refused(&message),
            _ => refused("Could not queue the answer"),
        }
    }
}

fn refused(message: &str) -> Reply {
    Reply::Rejected { message: message.into() }
}
