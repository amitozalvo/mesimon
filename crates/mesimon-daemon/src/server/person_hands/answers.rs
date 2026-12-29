//! Typed asks and the person's durable outbox share the ticket's atomic write.
use super::*;
use crate::server::mesophon::decisions::paired_principal;
use crate::server::Msg;
use mesimon_core::board::SessionKind;
use mesimon_core::person_hand::rule::{self, Act, Why};
use mesimon_core::person_hand::*;
use serde_json::json;
use std::time::Duration;
use ulid::Ulid;
use uuid::Uuid;

pub(in crate::server) enum AnswerSource<'a> {
    Local,
    Decision(PairedHandOrigin),
    Ordinary(PairedHandOrigin),
    Reviewed(PairedHandOrigin, &'a str),
}

pub(in crate::server) fn error(message: impl Into<String>) -> Response {
    Response::Err { message: message.into() }
}

/// The hand at `idx` at its next revision: renewed when it waited on its
/// agent after the person's question back (T-1633: the latest raise, its
/// earlier occurrence kept), otherwise revised in place. Its new index.
pub(in crate::server) fn revise(hands: &mut PersonHands, idx: usize, now: u64) -> usize {
    if hands.open_hands[idx].waiting() {
        hands.renew(idx, now)
    } else {
        hands.open_hands[idx].details.revision += 1;
        idx
    }
}

/// The agent's ask laid on hand `idx` at its next revision, open to the
/// person (`revise`): `renewed` or `updated`.
fn lay_ask(
    hands: &mut PersonHands,
    idx: usize,
    now: u64,
    reason: String,
    ask: AskSpec,
) -> Result<(usize, &'static str), &'static str> {
    let renewed = hands.open_hands[idx].waiting();
    if renewed && hands.full() {
        return Err("nine hands are open");
    }
    let index = revise(hands, idx, now);
    let h = &mut hands.open_hands[index];
    h.reason = reason;
    h.details.ask = Some(ask);
    h.details.status = HandStatus::Open;
    Ok((index, if renewed { "renewed" } else { "updated" }))
}

fn valid_words(words: &str, max: usize) -> bool {
    !words.trim().is_empty() && words.len() <= max && mesimon_core::text::scrub_text(words) == words
}

/// An answer's note, on a hand's answer and on a proposal's Approve or
/// Reject alike: one readable line of at most `ANSWER_NOTE_MAX_BYTES`.
/// `scrub_text` already refuses every control, a line feed included; the
/// Unicode line and paragraph separators are refused besides.
pub(in crate::server) fn note_line(n: &str) -> bool {
    valid_words(n, mesimon_core::person_hand::ANSWER_NOTE_MAX_BYTES)
        && !n.contains(['\u{2028}', '\u{2029}'])
}

/// An ask's `why` may span lines (T-1786): Markdown the ticket page draws
/// folded. Every other control still refuses, never deleted in silence.
fn valid_lines(words: &str, max: usize) -> bool {
    !words.trim().is_empty()
        && words.len() <= max
        && mesimon_core::text::scrub_lines(words) == words
}

/// An ask's `why` as the board keeps it (T-1786): a Windows line end is a
/// line end and a tab is four spaces, Markdown's own reading of both. Laid
/// before the call is fingerprinted, so a retry with the same bytes
/// replays; a lone `\r` and every other control stay for `validate` to refuse.
pub(in crate::server) fn normal_why(why: &str) -> String {
    why.replace("\r\n", "\n").replace('\t', "    ")
}

/// A typed ask as one line (T-1786), for the crown's copy of a worker's
/// hand: its lines and runs of blanks are single spaces, so `1. A\n2. B`
/// reads `1. A 2. B`, never `1. A2. B`.
pub(in crate::server) fn one_line(words: &str) -> String {
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A literal path may begin with a slash. Only a standalone command name
/// or the shell-input prefix selects a provider action.
pub(in crate::server) fn command_input(words: &str) -> bool {
    let words = words.trim_start();
    mesimon_core::road::is_shell(words)
        || words.strip_prefix('/').is_some_and(|tail| {
            tail.split_whitespace().next().is_some_and(|name| {
                !name.is_empty()
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_:".contains(&b))
            })
        })
}

/// The most bytes an ask's `why` holds.
pub(in crate::server) const WHY_MAX_BYTES: usize = 1024;

fn validate(reason: &str, ask: &AskSpec) -> Result<(), &'static str> {
    if !valid_words(reason, 512) {
        return Err("the question needs one readable line of at most 512 bytes");
    }
    if !valid_lines(&ask.why, WHY_MAX_BYTES) {
        return Err("the reason (why) needs readable text of at most 1024 bytes: line breaks, no \
                    other controls");
    }
    if !matches!(ask.kind.as_str(), "decision" | "notice" | "question" | "step") {
        return Err("unknown ask kind");
    }
    if ask.kind == "decision" {
        if !(2..=9).contains(&ask.options.len())
            || ask
                .options
                .iter()
                .enumerate()
                .any(|(i, w)| !valid_words(w, 512) || ask.options[..i].contains(w))
        {
            return Err("a decision needs two to nine distinct choices of at most 512 bytes each");
        }
        if ask.recommend.as_ref().is_some_and(|r| !ask.options.contains(r)) {
            return Err("recommendation must name an offered choice");
        }
    } else if !ask.options.is_empty() || ask.recommend.is_some() {
        return Err("only decisions have choices");
    }
    // A link is only a link (T-1780): any HTTP or HTTPS address raises, an
    // older agent's second one too, and none is ever read as a permission.
    for url in ask.url.iter().chain(ask.context_url.iter()) {
        if !valid_words(url, 2048)
            || url.contains(char::is_whitespace)
            || !(url.starts_with("https://") || url.starts_with("http://"))
        {
            return Err("the link needs an HTTP or HTTPS URL");
        }
    }
    Ok(())
}

/// An `ask` operation's request as JSON with an older agent's
/// `forge_target` removed (T-1780): an operation saved before then kept the
/// target in its request, and its retry, through a shim that now drops the
/// target or straight from an older one, is still the same call. Every
/// other word of the request still has to match. `None` for any other
/// request, which never matches through here.
fn without_target(request: &str) -> Option<serde_json::Value> {
    let mut v: serde_json::Value = serde_json::from_str(request).ok()?;
    if v.get(0)?.as_str()? != "ask" {
        return None;
    }
    if let Some(ask) = v.get_mut(4).and_then(|e| e.get_mut("ask")).and_then(|a| a.as_object_mut()) {
        ask.remove("forge_target");
    }
    Some(v)
}

pub(in crate::server) fn replay(
    hands: &PersonHands,
    operation: Uuid,
    request: &str,
) -> Option<Response> {
    hands
        .open_hands
        .iter()
        .chain(hands.closed_hands.iter().map(|h| &h.hand))
        .flat_map(|h| &h.operations)
        .find(|o| o.operation == operation)
        .map(|o| {
            if o.request == request
                || without_target(&o.request).is_some_and(|o| Some(o) == without_target(request))
            {
                Response::HandReceipt { receipt: o.receipt.clone() }
            } else {
                error("operation id already used for different input")
            }
        })
}

impl Daemon {
    pub(in crate::server) fn hand_recipient(&self, session: Uuid) -> Option<Recipient> {
        let rec = self.board.session(session)?;
        Some(Recipient {
            session,
            conversation: crate::agents::adapter(rec.kind)?.conversation_key(rec)?,
        })
    }

    /// Resolve only at the person's send or confirmed resend. A sibling's
    /// current conversation is unknown here, so keep its original address.
    pub(in crate::server) fn answer_recipient(
        &self,
        ticket: Ulid,
        h: &OpenHand,
        remote: bool,
    ) -> Option<Recipient> {
        let sid = h.by.strip_prefix("agent:")?.parse().ok()?;
        if let Some(dest) = self.hand_recipient(sid) {
            return if dest.conversation == h.conversation {
                Some(dest)
            } else {
                // An earlier setup hand's head can be synced without its body.
                if is_change(h) {
                    self.question_body(ticket, h).ok()?;
                }
                crown_recipient(&self.board, ticket, h)
            };
        }
        if remote && !is_change(h) {
            self.seat_remote_recipient(ticket, sid, &h.conversation)
        } else {
            None
        }
    }

    pub(in crate::server) fn received_crown_reply(
        &self,
        ticket: Ulid,
        h: &OpenHand,
        me: &Recipient,
    ) -> bool {
        matches!(h.status, HandStatus::Waiting | HandStatus::Delivered | HandStatus::Withdrawn)
            && h.current_response()
                .is_some_and(|r| h.redirected(r) && r.recipient.as_ref() == Some(me))
            && crown_recipient(&self.board, ticket, h).as_ref() == Some(me)
    }

    pub(in crate::server) fn typed_hand(
        &mut self,
        session: Uuid,
        ticket: Ulid,
        id: Option<String>,
        reason: String,
        edit: HandEdit,
    ) -> Response {
        let by = Principal::Agent { session };
        if authorize(&by, &Action::Mutate, &Resource::Ticket { id: ticket }).denied() {
            return error("ask denied");
        }
        let Some(recipient) = self.hand_recipient(session) else {
            return error("original conversation unavailable");
        };
        let Some(t) = self.board.ticket(ticket).filter(|t| !t.is_archived()) else {
            return error("ticket is unavailable");
        };
        let mut hands = t.person_hands();
        let Some(operation) = edit.operation else {
            return error("typed changes require an operation id");
        };
        // An older agent's forge target is read and not kept (T-1780):
        // nothing checks it, so neither the ask nor the operation's saved
        // request stores or syncs it. `replay` matches an operation saved
        // before this, its target in the request, without it.
        let mut edit = edit;
        if let Some(a) = &mut edit.ask {
            a.forge_target = None;
            a.why = normal_why(&a.why);
        }
        super::detail::normalize(&mut edit);
        // The detail and command by digest (T-1884); an edit without them
        // is the request it always was, so older operations still replay.
        let request =
            json!(["ask", recipient, id, reason, super::detail::for_request(&edit)]).to_string();
        if let Some(r) = replay(&hands, operation, &request) {
            return r;
        }
        if let Some(a) = &edit.ask {
            if let Err(e) = validate(&reason, a) {
                return error(e);
            }
        } else if !valid_words(&reason, 512) {
            return error("withdrawal needs what changed");
        }
        if let Err(e) = super::detail::validate(&edit, edit.ask.as_ref()) {
            return error(e);
        }
        let words = HandEdit {
            detail: edit.detail.clone(),
            command: edit.command.clone(),
            ..Default::default()
        };
        let now = now_ms();
        let by_name = by.note_author();
        let (idx, status) = if let Some(id) = id {
            let Some(idx) = hands.open_hands.iter().position(|h| h.id == id) else {
                return error("ask already closed");
            };
            let h = &mut hands.open_hands[idx];
            // An edit by the quoted ID and revision can be the first evidence
            // the crown saw the question. Treat it as waiting only on this
            // private copy. The recipient, live crown and revision checks below
            // must all pass before the renewal or withdrawal is saved.
            self.recognize_proposal_reply(ticket, h, &recipient);
            // A final answer is such evidence for a withdrawal alone (T-2074):
            // an ask laid over it would bury the person's words.
            let withdraws = edit.ask.is_none();
            if h.status == HandStatus::DeliveryUnknown
                && !is_change(h)
                && h.ask.is_some()
                && h.conversation != recipient.conversation
                && h.responses.last().is_some_and(|r| {
                    (r.kind == "clarify" || withdraws)
                        && r.sent_ms.is_some()
                        && r.revision.checked_add(1) == Some(h.revision)
                })
            {
                h.details.status = HandStatus::Waiting;
            }
            // A hand of words alone waiting on this asker after the person's
            // question back becomes the ask (T-1633); any other is not one.
            let upgrade = h.ask.is_none() && h.waiting() && edit.ask.is_some();
            // A proposal's hand (T-1573) is renewed by `propose_change`
            // alone: an ask laid over it would leave its body behind. Its
            // withdrawal (no ask) stays the asker's.
            if edit.ask.is_some() && is_change(h) {
                return error("a proposal is renewed with propose_change and its id");
            }
            if (h.ask.is_none() && !upgrade)
                || h.by != by_name
                || (h.conversation != recipient.conversation
                    && !(h.waiting() && self.received_crown_reply(ticket, h, &recipient)))
            {
                return error("this conversation neither raised the ask nor received the person’s question on it");
            }
            // Its revision is not the asker's to know: `get_ticket` lists the
            // hand by id and status.
            if Some(h.revision) != edit.revision && !(upgrade && edit.revision.is_none()) {
                return error(format!("ask changed; current revision {}", h.revision));
            }
            // The asker may withdraw a hand whose answer it may already have
            // (T-2074): nothing is sent again. An applied proposal stays, as
            // it does once delivered: the person's Undo is on it.
            let settles = withdraws
                && h.status == HandStatus::DeliveryUnknown
                && rule::Said::of(h) != rule::Said::Applied;
            if !settles
                && !matches!(
                    h.status,
                    HandStatus::Open
                        | HandStatus::Waiting
                        | HandStatus::Stale
                        | HandStatus::UnsafeInput
                )
            {
                return error("this revision already has a response");
            }
            if let Some(a) = edit.ask {
                match lay_ask(&mut hands, idx, now, reason, a) {
                    Ok(laid) => laid,
                    Err(message) => return error(message),
                }
            } else {
                let h = &mut hands.open_hands[idx];
                if let Err(message) = self.check_proposal_release(h) {
                    return error(message);
                }
                h.details.withdrawal_reason = reason;
                h.details.status = HandStatus::Withdrawn;
                h.details.revision += 1;
                (idx, "withdrawn")
            }
        } else {
            let Some(a) = edit.ask else { return error("an ask is required") };
            if edit.revision.is_some() {
                return error("revision requires an existing id");
            }
            if let Some(idx) = hands.open_hands.iter().position(|h| {
                h.by == by_name
                    && h.conversation == recipient.conversation
                    && h.reason == reason
                    && h.ask.as_ref().is_some_and(|saved| {
                        // A hand saved before T-1780 may keep its target.
                        AskSpec { forge_target: None, ..saved.clone() } == a
                    })
                    && super::detail::same(h, &words)
                    && h.needs_person()
            }) {
                (idx, "already_open")
            } else if let Some(idx) = hands.waiting_for(session, &recipient.conversation) {
                // A hand of words alone waiting on this conversation after
                // the person's question back: the ask renews it (T-1633).
                match lay_ask(&mut hands, idx, now, reason, a) {
                    Ok(laid) => laid,
                    Err(message) => return error(message),
                }
            } else if self.hand_is_the_crowns(self.seat_key_of(session, ticket)) {
                // The crown's copy is one spaced line, options and link
                // included (T-1786).
                let mut words = format!("{reason} {}", a.why);
                for option in &a.options {
                    words.push_str(" · ");
                    words.push_str(option);
                }
                if let Some(url) = a.url.as_ref().or(a.context_url.as_ref()) {
                    words.push(' ');
                    words.push_str(url);
                }
                let sent = self.agent_raise_hand(&by, ticket, &one_line(&words));
                if matches!(sent, Response::Err { .. }) {
                    return sent;
                }
                return Response::HandReceipt {
                    receipt: HandReceipt {
                        route: "crown".into(),
                        status: "raised".into(),
                        ..Default::default()
                    },
                };
            } else {
                if hands.full() {
                    return error("nine hands are open");
                }
                let idx = hands.open_hands.len();
                hands.open_hands.push(OpenHand {
                    id: fresh_id(),
                    reason,
                    by: by_name.clone(),
                    at_ms: now,
                    details: AskState {
                        ask: Some(a),
                        revision: 1,
                        conversation: recipient.conversation.clone(),
                        status: HandStatus::Open,
                        ..Default::default()
                    },
                });
                (idx, "opened")
            }
        };
        if matches!(status, "opened" | "updated" | "renewed") {
            super::detail::lay(&mut hands.open_hands[idx], &words);
        }
        let hand = &mut hands.open_hands[idx];
        if status == "renewed" {
            hand.details.conversation = recipient.conversation;
        }
        let receipt = HandReceipt {
            id: hand.id.clone(),
            revision: hand.revision,
            route: "person".into(),
            status: status.into(),
        };
        hand.details.operations.push(HandOperation {
            operation,
            request,
            receipt: receipt.clone(),
        });
        let locate = matches!(status, "opened" | "renewed").then(|| hand.clone());
        if status == "withdrawn" {
            hands.close(idx, by_name, now);
        }
        match self.save_person_hands(ticket, hands) {
            Ok(()) => {
                if let Some(hand) = locate {
                    self.locate_answer(ticket, session, hand);
                }
                Response::HandReceipt { receipt }
            }
            Err(e) => error(e),
        }
    }

    fn locate_answer(&self, ticket: Ulid, session: Uuid, hand: OpenHand) {
        let Some(rec) = self.board.session(session).filter(|s| s.kind == SessionKind::Agy) else {
            return;
        };
        let Some(record) = rec.transcript_path.clone() else { return };
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let path =
                crate::agents::transcript_file(SessionKind::Agy, std::path::Path::new(&record));
            // Some providers append the call just after they receive its receipt.
            for delay in [0, 250, 1250] {
                std::thread::sleep(Duration::from_millis(delay));
                if let Some(location) = crate::agents::agy::locate_ask(&path, &hand) {
                    let _ = tx.send(Msg::AnswerLocated(ticket, hand.id, hand.at_ms, location));
                    break;
                }
            }
        });
    }

    pub(in crate::server) fn record_answer_location(
        &mut self,
        ticket: Ulid,
        id: &str,
        ms: u64,
        location: Occurrence,
    ) {
        let Some(t) = self.board.ticket(ticket) else { return };
        let mut hands = t.person_hands();
        let Some(hand) = hands
            .open_hands
            .iter_mut()
            .chain(hands.closed_hands.iter_mut().map(|closed| &mut closed.hand))
            .find(|h| h.id == id && h.conversation == location.conversation)
        else {
            return;
        };
        let occurrence = if hand.at_ms == ms {
            Some(hand)
        } else {
            hand.details.history.iter_mut().find(|h| h.at_ms == ms)
        };
        if let Some(h) = occurrence {
            h.details.occurrence = Some(location);
            let _ = self.save_person_hands(ticket, hands);
        }
    }

    pub(in crate::server) fn send_pictured_hand_answers(
        &mut self,
        ticket: Ulid,
        operation: Uuid,
        answers: Vec<AnswerInput>,
        owner: &crate::attachments::Owner,
        uploads: &[Ulid],
    ) -> Response {
        if uploads.is_empty() {
            return self.send_hand_answers(ticket, operation, answers);
        }
        let words = answers
            .iter()
            .flat_map(|a| std::iter::once(a.text.as_str()).chain(a.note.as_deref()))
            .collect::<Vec<_>>()
            .join("\n");
        self.accept_hand_answers(ticket, operation, answers, AnswerSource::Local, |d, hands| {
            let (key, records) = d.keep_pictures(owner, ticket, None, uploads, &words)?;
            if let Err(message) = d.save_person_hands(ticket, hands) {
                crate::attachments::discard_files(&d.paths, &key, &records)
                    .map_err(|e| format!("{message}; could not roll back pictures: {e}"))?;
                return Err(message);
            }
            Ok(())
        })
    }

    pub(in crate::server) fn send_hand_answers(
        &mut self,
        ticket: Ulid,
        operation: Uuid,
        answers: Vec<AnswerInput>,
    ) -> Response {
        self.queue_hand_answers(ticket, operation, answers, None, false)
    }

    pub(in crate::server) fn queue_hand_answers(
        &mut self,
        ticket: Ulid,
        operation: Uuid,
        answers: Vec<AnswerInput>,
        paired: Option<PairedHandOrigin>,
        v2: bool,
    ) -> Response {
        let source = match paired {
            Some(origin) if v2 => AnswerSource::Ordinary(origin),
            Some(origin) => AnswerSource::Decision(origin),
            None => AnswerSource::Local,
        };
        self.accept_hand_answers(ticket, operation, answers, source, |d, hands| {
            d.save_person_hands(ticket, hands)
        })
    }

    pub(in crate::server) fn accept_hand_answers(
        &mut self,
        ticket: Ulid,
        operation: Uuid,
        mut answers: Vec<AnswerInput>,
        source: AnswerSource,
        save: impl FnOnce(&mut Self, PersonHands) -> Result<(), String>,
    ) -> Response {
        normalise_notes(&mut answers);
        let Some(t) = self.board.ticket(ticket).filter(|t| !t.is_archived()) else {
            return error("ticket unavailable");
        };
        let mut hands = t.person_hands();
        let (paired, request) = match &source {
            AnswerSource::Local => (None, json!(["send", answers]).to_string()),
            // The original fingerprint survives a page or host upgrade.
            AnswerSource::Decision(by) | AnswerSource::Ordinary(by) => {
                (Some(by), json!(["answer_decision", by, answers]).to_string())
            }
            AnswerSource::Reviewed(by, key) => (Some(by), (*key).to_owned()),
        };
        if let Some(r) = replay(&hands, operation, &request) {
            return r;
        }
        let road = match &source {
            AnswerSource::Local => rule::Road::Board,
            AnswerSource::Decision(_) => rule::Road::PhoneDecision,
            AnswerSource::Ordinary(_) => rule::Road::PhoneAnswer,
            AnswerSource::Reviewed(..) => rule::Road::PhoneReply,
        };
        if paired.is_some()
            && (answers.len() != 1
                || !hands.open(&answers[0].id).is_some_and(|h| {
                    match source {
                        AnswerSource::Decision(_) => self.paired_decision_eligible(ticket, h),
                        AnswerSource::Ordinary(_) => {
                            self.paired_hand_actions(ticket, h).contains(&answers[0].kind.as_str())
                        }
                        // The holder checked this exact input and previous operation on the writer.
                        AnswerSource::Reviewed(..) => true,
                        AnswerSource::Local => unreachable!(),
                    }
                }))
        {
            return error("Answer on the board");
        }
        if answers.is_empty() || answers.len() > MAX_OPEN {
            return error("select up to nine answers");
        }
        // A hand an assistant's answer of unknown delivery came off
        // (T-2066): the crown may hold that answer, and the person is told
        // so once before their own is taken.
        let caution = self.assistant_hand_caution(ticket, operation, paired.is_some(), &answers);
        if let Some(caution) = caution {
            return error(caution);
        }
        let mut recipient = None;
        let now = now_ms();
        let mut ack = None;
        for (i, a) in answers.iter().enumerate() {
            let Some(index) = hands.open_hands.iter().position(|h| h.id == a.id) else {
                return error("ask no longer open");
            };
            let h = &mut hands.open_hands[index];
            // The hand rule's first reason to refuse this reply, each read
            // below where the writer always said its words.
            let why = self.hand_rule(ticket, h).reply_refusal(road, Act::reply(&a.kind));
            let refused = |reason: Why| why == Some(reason);
            // A hand of words alone takes the person's question back alone
            // (T-1633), to the conversation that raised it, or Lower.
            if h.ask.is_none() {
                if refused(Why::TakesLower) || answers.len() != 1 {
                    return error("ordinary hand takes Lower");
                }
                if a.note.is_some() {
                    return error("a note goes only with a chosen option or a step report");
                }
                if refused(Why::NoConversation) {
                    return error("conversation unknown");
                }
            }
            let (asks, options) =
                h.ask.as_ref().map_or(("", &[][..]), |ask| (ask.kind.as_str(), &ask.options[..]));
            if h.revision != a.revision || refused(Why::Changed) {
                return error(format!("ask changed; current revision {}", h.revision));
            }
            // An asker on another of the person's computers (T-1612 D2): the
            // answer waits in the hands, and that computer delivers it.
            let dest = self.answer_recipient(ticket, h, paired.is_none());
            let Some(dest) = dest.filter(|_| !refused(Why::NoAsker)) else {
                return error("asker unavailable");
            };
            if recipient.as_ref().is_some_and(|r| r != &dest) {
                return error("different recipient in batch");
            }
            recipient = Some(dest.clone());
            if a.text.trim().is_empty()
                || a.text.len() > 8192
                || mesimon_core::text::scrub_lines(&a.text) != a.text
            {
                return error("answer needs readable words");
            }
            // Which reply a hand takes is the rule's: a proposal takes a
            // question back alone. What is left here is the reply's words.
            match a.kind.as_str() {
                _ if why.is_some() => return error("response does not match the ask"),
                "acknowledge" if a.text == "Acknowledge" && answers.len() == 1 => ack = Some(index),
                "clarify" if answers.len() == 1 => {
                    if is_change(h) {
                        if let Err(reason) = self.check_proposal_question(ticket, h) {
                            return error(reason);
                        }
                    }
                }
                "answer" if asks != "decision" || options.contains(&a.text) => {}
                "done" if a.text == "I’ve done it" => {}
                _ => return error("response does not match the ask"),
            }
            match (&a.note, a.kind.as_str(), asks) {
                (None, ..) | (Some(_), "answer", "decision") | (Some(_), "done", "step") => {}
                _ => return error("a note goes only with a chosen option or a step report"),
            }
            if a.note.as_deref().is_some_and(|n| !note_line(n)) {
                return error("a note is one readable line");
            }
            if command_input(&a.text) {
                return error(
                    "These words would run a provider command. Edit the answer before sending.",
                );
            }
            // The person's own answer leaves nothing unconfirmed of an
            // assistant's under it (T-2066).
            h.drop_unconfirmed_assistant();
            h.details.responses.push(HandResponse {
                paired: paired.cloned(),
                assistant: None,
                kind: a.kind.clone(),
                text: a.text.clone(),
                operation,
                revision: a.revision,
                recipient: Some(dest),
                position: i,
                queued_ms: now,
                frame: None,
                pane: None,
                note: a.note.clone(),
                wire_key: None,
                sent_ms: None,
            });
            h.details.revision += 1;
            h.details.status =
                if ack.is_some() { HandStatus::Acknowledged } else { HandStatus::Queued };
        }
        let receipt = HandReceipt {
            status: if ack.is_some() { "acknowledged" } else { "queued" }.into(),
            route: "person".into(),
            ..Default::default()
        };
        hands
            .open_hands
            .iter_mut()
            .find(|h| h.id == answers[0].id)
            .expect("first answer names a validated open hand")
            .details
            .operations
            .push(HandOperation { operation, request, receipt: receipt.clone() });
        if let Some(i) = ack {
            let by = paired.map_or(Principal::Local, paired_principal);
            hands.close(i, by.note_author(), now);
        }
        match save(self, hands) {
            Ok(()) => Response::HandReceipt { receipt },
            Err(e) => error(e),
        }
    }
}
