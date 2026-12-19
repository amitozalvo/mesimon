//! Readable hand state and the paired writer’s replies to the original local asker.
use super::*;
use mesimon_core::person_hand::{
    is_change, rule, AnswerInput, HandStatus, OpenHand, PairedHandOrigin,
};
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

pub(super) const LEGACY_HAND_NOTICE: &str =
    "Check this hand on your terminal; update Remote Control for its current state.";

impl Daemon {
    pub(super) fn control_grant(&self, id: BoardId) -> Option<&Grant> {
        self.control.stored.as_ref()?.grants.iter().find(|g| g.id == id)
    }

    /// The released page remembers a stop across reconnects and calls a missing id closed.
    pub(super) fn legacy_hand_marked(&self, g: &Grant, ticket: Ulid, h: &OpenHand) -> bool {
        let boot = self.control.hand_boot_ms;
        let old_visit = g.paired_ms <= boot && h.at_ms <= boot;
        let seen = self
            .control
            .legacy_hand_visits
            .get(&g.id)
            .and_then(|tickets| tickets.get(&ticket))
            .is_some_and(|ids| ids.contains(&h.id));
        if is_change(h) {
            return !matches!(h.status, HandStatus::Unset | HandStatus::Open)
                && (old_visit
                    || seen
                    || h.responses.last().is_some_and(|r| g.paired_ms <= r.queued_ms));
        }
        if h.ask.is_none()
            && h.responses.last().is_some_and(|r| r.kind == "clarify")
            && matches!(
                h.status,
                HandStatus::Queued
                    | HandStatus::Sending
                    | HandStatus::Waiting
                    | HandStatus::DeliveryUnknown
                    | HandStatus::AskerUnavailable
            )
        {
            return true;
        }
        (h.ask.is_some() && (old_visit || seen))
            || ((h.ask.is_none() || !h.history.is_empty())
                && !matches!(h.status, HandStatus::Unset | HandStatus::Open)
                && h.responses.last().is_some_and(|r| g.paired_ms <= r.queued_ms))
    }

    pub(super) fn remember_legacy_hands(&mut self, grant: BoardId, reply: &Reply) {
        let cards = match reply {
            Reply::Board { tickets, .. } => tickets.as_slice(),
            Reply::TicketDetail { ticket } => std::slice::from_ref(ticket.as_ref()),
            _ => return,
        };
        let visits = self.control.legacy_hand_visits.entry(grant).or_default();
        visits.retain(|ticket, seen| {
            let Some(t) = self.board.ticket(*ticket) else { return false };
            seen.retain(|id| t.open_hands.iter().any(|h| h.id == *id));
            !seen.is_empty()
        });
        for card in cards {
            let Ok(id) = card.id.parse() else { continue };
            for hand in card.agent.iter().chain(&card.stopped).flat_map(|a| &a.hands) {
                if hand.closed_by.is_none() {
                    visits.entry(id).or_default().insert(hand.id.clone());
                }
            }
        }
    }

    /// Keep a marked ID in the released conversation's list. When its asker
    /// has gone the hand belongs on the card, never to a replacement agent.
    pub(super) fn mark_legacy_hands(&self, g: &Grant, t: &Ticket, row: &mut api::Ticket) {
        let mut reasons = Vec::new();
        let mut extra = 0;
        let first_waiting = t.open_hands.iter().find(|h| h.needs_person());
        let mut replaces_first = false;
        row.person_hands.retain_mut(|summary| {
            if summary.row.closed_by.is_some() {
                return false;
            }
            let Some(hand) = t.open_hands.iter().find(|h| h.id == summary.row.id) else {
                return false;
            };
            if !self.legacy_hand_marked(g, t.id, hand) {
                return false;
            }
            summary.action.clear();
            summary.option = None;
            summary.note = None;
            let outcome_head = is_change(hand)
                .then(|| hand.responses.last())
                .flatten()
                .filter(|r| matches!(r.kind.as_str(), "applied" | "rejected" | "undone"))
                .and_then(|r| r.text.lines().next())
                .map(scrub_text)
                .filter(|s| !s.is_empty());
            summary.row.reason = match outcome_head {
                Some(head) => {
                    format!("{head} · {} ({})", LEGACY_HAND_NOTICE, scrub_text(&summary.status))
                }
                None => format!("{} ({})", LEGACY_HAND_NOTICE, scrub_text(&summary.status)),
            };
            reasons.push(format!("{} · {}", scrub_text(&hand.id), summary.row.reason));
            extra += u32::from(!hand.needs_person());
            replaces_first |= first_waiting.is_some_and(|first| first.id == hand.id);
            for agent in row.agent.iter_mut().chain(&mut row.stopped) {
                if agent.session == summary.session {
                    agent.hands.push(summary.row.clone());
                }
            }
            true
        });
        if reasons.is_empty() {
            return;
        }
        let count = row.hand.as_ref().map_or(0, |card| 1 + card.more).saturating_add(extra);
        if let Some(card) = row.hand.take().filter(|_| !replaces_first) {
            reasons.insert(0, card.reason);
        }
        row.hand =
            Some(api::CardHand { reason: reasons.join(" · "), more: count.saturating_sub(1) });
        for agent in card_agents(row) {
            agent.hands.sort_by(|a, b| {
                let order = mesimon_core::person_hand::raise_order;
                order(a.ms, &a.id).cmp(&order(b.ms, &b.id))
            });
        }
    }

    pub(in crate::server) fn holds_hand_ticket(&self, ticket: Ulid) -> bool {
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
        self.paired_authority(ticket, origin, &Action::AnswerHand)
    }

    /// Whether the paired write `origin` made on `ticket` may go on here
    /// under `action`: a hand's answer, or a setup proposal's decision.
    pub(super) fn paired_authority(
        &self,
        ticket: Ulid,
        origin: &PairedHandOrigin,
        action: &Action,
    ) -> HandAuthority {
        use HandAuthority::*;
        if self.control.stored.is_none()
            && DeviceId::parse(&origin.host).is_some_and(|host| {
                self.control.retired.is_some_and(|r| r.host == host) || self.seat_me() == Some(host)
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
            || self.control_gate(&by, &ticket.to_string(), action).is_err()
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

    /// What the hand rule reads of `h` on `ticket` (T-1952): the one place
    /// the board's state becomes its facts, an ask's or a proposal's.
    pub(in crate::server) fn hand_rule(&self, ticket: Ulid, h: &OpenHand) -> rule::Hand {
        use mesimon_core::person_hand::HandResponse;
        use rule::{Seat, Sent};
        let kind = rule::Kind::of(h);
        let author: Option<Uuid> = h.by.strip_prefix("agent:").and_then(|id| id.parse().ok());
        let here = author.and_then(|id| self.hand_recipient(id));
        let seated = self.board.live_agent(ticket).filter(|s| {
            s.state.is_live()
                && !s.observe_only()
                && h.by == mesimon_core::person_hand::author(s.id)
        });
        let seat = match (&here, seated) {
            (None, _) => {
                // A proposal's answer is typed where its body is: no sibling.
                let sibling = |id| self.seat_remote_recipient(ticket, id, &h.conversation);
                if kind.is_some() && author.and_then(sibling).is_some() {
                    Seat::Sibling
                } else {
                    Seat::Away
                }
            }
            (Some(_), None) => Seat::Idle,
            (Some(_), Some(s)) if s.state.has_pane() => Seat::Pane,
            (Some(_), Some(_)) => Seat::Parked,
        };
        let sent = |r: Option<&HandResponse>| match (r.and_then(|r| r.recipient.as_ref()), &here) {
            (None, _) => Sent::Nowhere,
            (Some(to), Some(now)) if to == now => Sent::Current,
            (Some(to), Some(now)) if to.session == now.session => Sent::Moved,
            (Some(_), _) => Sent::Other,
        };
        let undelivered = matches!(
            h.status,
            HandStatus::UnsafeInput | HandStatus::DeliveryUnknown | HandStatus::AskerUnavailable
        );
        // Whether an undelivered reply covers this hand alone; true with none.
        let alone = |r: Option<&HandResponse>| {
            r.filter(|_| undelivered).is_none_or(|r| {
                self.board
                    .ticket(ticket)
                    .is_some_and(|t| hand_replies::sole_open_answer(t, h, r.operation))
            })
        };
        let last = h.responses.last();
        let conversation = !h.conversation.is_empty();
        let viewer = self.team_viewer_refusal().is_some();
        let held = self.holds_hand_ticket(ticket);
        let same = here.as_ref().is_some_and(|now| now.conversation == h.conversation);
        let Some(kind) = kind else {
            let said = rule::Said::of(h);
            // A question's address is read where a question is the last
            // word: the one the crown has while the hand waits, else the last.
            let asked = h.current_response().filter(|_| said == rule::Said::Clarify);
            return rule::Hand::Change(rule::Proposal {
                status: h.status.clone(),
                said,
                sent: sent(asked),
                body: self.proposal_body(ticket, h).0,
                conversation,
                alone: alone(last.filter(|_| said == rule::Said::Clarify)),
                viewer,
                held,
                crowned: self.board.is_crowned(ticket),
                seat,
                agent: seated.is_some(),
                same,
            });
        };
        let not_sent = |r: &HandResponse| {
            h.revision == r.revision.saturating_add(2)
                && h.operations
                    .iter()
                    .any(|o| o.operation == r.operation && o.receipt.status == "not_sent")
        };
        rule::Hand::Ask(rule::Facts {
            kind,
            status: h.status.clone(),
            last: rule::Last::of(h),
            sent: sent(last),
            conversation,
            declined: h.status == HandStatus::Open && last.is_some_and(not_sent),
            alone: alone(last),
            viewer,
            held,
            seat,
            same,
            crown: mesimon_core::person_hand::crown_recipient(&self.board, ticket, h).is_some(),
        })
    }

    /// An ask's facts; `None` for a proposed setup change.
    pub(in crate::server) fn hand_facts(&self, ticket: Ulid, h: &OpenHand) -> Option<rule::Facts> {
        match self.hand_rule(ticket, h) {
            rule::Hand::Ask(f) => Some(f),
            rule::Hand::Change(_) => None,
        }
    }

    pub(in crate::server) fn paired_decision_eligible(&self, ticket: Ulid, h: &OpenHand) -> bool {
        self.hand_facts(ticket, h).is_some_and(|f| f.phone_decision())
    }

    pub(in crate::server) fn paired_hand_asker(
        &self,
        ticket: Ulid,
        h: &OpenHand,
    ) -> Option<&SessionRecord> {
        self.board.live_agent(ticket).filter(|s| {
            s.state.is_live()
                && !s.observe_only()
                && h.by == mesimon_core::person_hand::author(s.id)
                && self.answer_recipient(ticket, h, false).is_some()
        })
    }

    // This is also the write allowlist, and the hand rule's to say
    // (`Facts::phone_replies`). A displayable receipt or link confers no
    // right to type in a different seat; a link is never a permission
    // (T-1780), so an ask with one is answered as any other.
    pub(in crate::server) fn paired_hand_actions(
        &self,
        ticket: Ulid,
        h: &OpenHand,
    ) -> Vec<&'static str> {
        let Some(f) = self.hand_facts(ticket, h) else {
            // A proposed setup change, which the rule does not read yet.
            let asks = h.status != HandStatus::UnsafeInput
                && self.check_proposal_question(ticket, h).is_ok();
            return if asks { vec!["clarify"] } else { Vec::new() };
        };
        f.phone_replies().reply_words()
    }

    fn hand_summary(
        &self,
        ticket: Ulid,
        h: &OpenHand,
        closed: Option<(&str, u64)>,
        v2: bool,
        proposal_v1: bool,
    ) -> api::HandSummary {
        let session = h.by.strip_prefix("agent:").unwrap_or("");
        let rec = session.parse().ok().and_then(|id| self.board.session(id));
        let earlier_conversation = !h.conversation.is_empty()
            && rec.is_some_and(|s| {
                self.hand_recipient(s.id).is_none_or(|dest| dest.conversation != h.conversation)
            });
        let setup = is_change(h);
        let setup_decided = setup && !crate::server::proposals::live(h);
        let response = h.current_response();
        let declined = response.is_some_and(|r| {
            h.revision == r.revision.saturating_add(2)
                && h.operations
                    .iter()
                    .any(|o| o.operation == r.operation && o.receipt.status == "not_sent")
        });
        // The summary's word: the phone's own vocabulary, the stored word
        // plus `closed`, with no word read as `open`.
        let status = if closed.is_none() && h.status == HandStatus::Open && declined {
            "not_sent"
        } else if closed.is_some()
            && !matches!(
                h.status,
                HandStatus::Delivered
                    | HandStatus::Cancelled
                    | HandStatus::Withdrawn
                    | HandStatus::Acknowledged
            )
            && !(setup_decided
                && matches!(
                    h.status,
                    HandStatus::AskerUnavailable | HandStatus::Stale | HandStatus::NotSent
                ))
        {
            "closed"
        } else if h.status == HandStatus::Unset {
            "open"
        } else {
            h.status.as_str()
        };
        let review = if v2 && closed.is_none() && (!setup || proposal_v1) {
            self.hand_review(ticket, h)
        } else {
            None
        };
        // Keep a single answer's recovery action. Where Cancel would
        // affect a whole batch, Lower can retire just this hand.
        let action = if closed.is_some() || self.team_viewer_refusal().is_some() {
            ""
        } else if let Some(f) = self.hand_facts(ticket, h) {
            if f.phone_decision() {
                "answer_decision"
            } else if f.phone_lower(v2) {
                "lower"
            } else {
                ""
            }
        } else if self.holds_hand_ticket(ticket)
            && v2
            && review.is_none()
            && h.lower_without_asker(&self.board, ticket)
        {
            // A proposed setup change, which the rule does not read yet.
            "lower"
        } else {
            ""
        };
        let closed_by = closed.map(|(by, _)| closed_by_word(by, &h.by).into());
        let response = response.filter(|r| {
            if setup {
                setup_decided
                    || ((v2 || proposal_v1)
                        && r.kind == "clarify"
                        && !matches!(status, "open" | "withdrawn" | "closed"))
            } else {
                (v2 && matches!(r.kind.as_str(), "answer" | "clarify" | "done")
                    || r.kind == "answer"
                        && h.ask.as_ref().is_some_and(|ask| ask.kind == "decision"))
                    && !matches!(status, "open" | "withdrawn" | "closed")
            }
        });
        let (can_undo_proposal, undo_busy, can_dismiss_proposal) =
            if proposal_v1 && closed.is_none() && setup {
                self.paired_proposal_flags(ticket, h)
            } else {
                (false, false, false)
            };
        api::HandSummary {
            has_detail: h.has_detail(),
            review,
            receipt_omitted: false,
            actions: if closed.is_none() && v2 {
                self.paired_hand_actions(ticket, h).into_iter().map(str::to_owned).collect()
            } else {
                Vec::new()
            },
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
            waits: closed.is_none() && (!setup || !setup_decided) && h.needs_person(),
            action: action.into(),
            option: response.map(|r| mesimon_core::text::scrub_lines(&r.text)),
            note: response.and_then(|r| r.note.as_deref().map(scrub_text)),
            can_undo_proposal,
            undo_busy,
            can_dismiss_proposal,
        }
    }

    pub(super) fn control_hand_summaries_with(
        &self,
        t: &Ticket,
        v2: bool,
        proposal_v1: bool,
    ) -> Vec<api::HandSummary> {
        let mut rows: Vec<_> = t
            .open_hands
            .iter()
            .map(|h| self.hand_summary(t.id, h, None, v2, proposal_v1))
            .chain(t.closed_hands.iter().map(|c| {
                self.hand_summary(t.id, &c.hand, Some((&c.closed_by, c.closed_ms)), v2, proposal_v1)
            }))
            .collect();
        rows.sort_by(|a, b| {
            mesimon_core::person_hand::raise_order(a.row.ms, &a.row.id)
                .cmp(&mesimon_core::person_hand::raise_order(b.row.ms, &b.row.id))
        });
        rows
    }

    /// `hand`'s summary on `ticket`, as `control_hand_summaries_with` lists it.
    pub(super) fn control_hand_summary(
        &self,
        ticket: Ulid,
        hand: &str,
        v2: bool,
        proposal_v1: bool,
    ) -> Option<api::HandSummary> {
        let t = self.board.ticket(ticket)?;
        self.control_hand_summaries_with(t, v2, proposal_v1).into_iter().find(|s| s.row.id == hand)
    }
    /// `hand_text` (T-1884): a hand's words for the paired phone, read-only,
    /// under the same Ticket Read the hand's summary needs; `Daemon::hand_text`
    /// scrubs them.
    pub(super) fn read_paired_hand_text(
        &self,
        by: &Principal,
        ticket: &str,
        hand: &str,
        revision: u64,
    ) -> Reply {
        let Some(id) = self.control_ticket(ticket).filter(|id| self.board.ticket(*id).is_some())
        else {
            return refused("Ticket unavailable");
        };
        if authorize(by, &Action::Read, &Resource::Ticket { id }).denied() {
            return Reply::Revoked;
        }
        match self.hand_text(by, id, hand, revision) {
            Ok(t) => Reply::HandText {
                hand: hand.into(),
                revision: t.revision,
                why: t.why,
                detail: t.detail,
                command: t.command,
                detail_bytes: t.detail_bytes,
                kept: t.kept,
            },
            Err("hand changed") => refused("Hand changed"),
            Err(_) => refused("Hand unavailable"),
        }
    }

    pub(super) fn read_hand_detail(
        &self,
        by: &Principal,
        ticket: &str,
        hand: &str,
        v2: bool,
        proposal_v1: bool,
        extended: bool,
    ) -> Reply {
        let Some(t) = self.control_ticket(ticket).and_then(|id| self.board.ticket(id)) else {
            return refused("Ticket unavailable");
        };
        if authorize(by, &Action::Read, &Resource::Ticket { id: t.id }).denied() {
            return Reply::Revoked;
        };
        let Some(h) = t.open_hands.iter().find(|h| h.id == hand) else {
            if let Some(closed) = t.closed_hands.iter().find(|c| c.hand.id == hand) {
                let summary = self.hand_summary(
                    t.id,
                    &closed.hand,
                    Some((&closed.closed_by, closed.closed_ms)),
                    v2,
                    proposal_v1,
                );
                return Reply::HandState { summary: Box::new(summary) };
            }
            return refused("Hand unavailable");
        };
        let actions = self.paired_hand_actions(t.id, h);
        let eligible =
            if v2 { !actions.is_empty() } else { self.paired_decision_eligible(t.id, h) };
        let review = extended.then(|| self.hand_review(t.id, h)).flatten();
        if !eligible && review.is_none() {
            return Reply::HandState {
                summary: Box::new(self.hand_summary(t.id, h, None, v2, proposal_v1)),
            };
        }
        let ask = h.ask.as_ref();
        let prior = review.as_ref().and_then(|r| r.previous).and_then(|_| h.responses.last());
        Reply::HandDetail {
            original: prior.map(|r| AnswerInput {
                id: h.id.clone(),
                revision: h.revision,
                kind: r.kind.clone(),
                text: mesimon_core::text::scrub_lines(&r.text),
                note: r.note.as_deref().map(scrub_text),
            }),
            review,
            actions: if v2 { actions.iter().map(|&a| a.into()).collect() } else { Vec::new() },
            resource_url: ask
                .filter(|a| v2 && a.context_url.is_some())
                .and_then(|a| a.url.as_deref())
                .map(scrub_text),
            hand: hand.into(),
            revision: h.revision,
            // The phone's why is one line (T-1786): a line break reads as a space.
            why: ask.map_or_else(String::new, |a| scrub_text(&a.why.replace('\n', " "))),
            options: ask.into_iter().flat_map(|a| &a.options).map(|w| scrub_text(w)).collect(),
            recommend: ask.and_then(|a| a.recommend.as_deref()).map(scrub_text),
            context_url: ask
                .and_then(|a| a.context_url.as_ref().or(a.url.as_ref()))
                .map(|w| scrub_text(w)),
        }
    }
    pub(super) fn control_answer_hand(
        &mut self,
        by: &Principal,
        ticket: &str,
        operation: Uuid,
        input: AnswerInput,
        v2: bool,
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
        if let Some(refusal) = note_refusal(&input) {
            return refusal;
        }
        let hand = input.id.clone();
        let is_setup = self
            .board
            .ticket(id)
            .and_then(|t| t.open_hands.iter().find(|h| h.id == hand))
            .is_some_and(is_change);
        match self.queue_hand_answers(id, operation, vec![input], Some(origin), v2) {
            Response::HandReceipt { receipt } => {
                let Some(summary) = self.control_hand_summary(id, &hand, v2, is_setup) else {
                    return refused("Hand unavailable");
                };
                Reply::HandDecision { hand, operation, receipt, summary: Box::new(summary) }
            }
            Response::Err { message } => refused(&message),
            _ => refused("Could not queue the answer"),
        }
    }
}

pub(super) fn refused(message: impl Into<String>) -> Reply {
    Reply::Rejected { message: message.into() }
}

/// A paired answer's note is one readable line of at most 2,048 bytes.
pub(super) fn note_refusal(input: &AnswerInput) -> Option<Reply> {
    input
        .note
        .as_ref()
        .filter(|n| {
            n.len() > mesimon_core::person_hand::ANSWER_NOTE_MAX_BYTES
                || n.chars().any(char::is_control)
                || n.contains(['\u{2028}', '\u{2029}'])
        })
        .map(|_| refused("A note is one readable line of at most 2,048 bytes"))
}
