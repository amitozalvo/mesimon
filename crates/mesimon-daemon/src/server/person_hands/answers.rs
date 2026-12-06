//! Typed asks and the person's durable outbox share the ticket's atomic write.
use super::*;
use crate::server::Msg;
use mesimon_core::board::SessionKind;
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
    h.details.status = "open".into();
    Ok((index, if renewed { "renewed" } else { "updated" }))
}

fn valid_words(words: &str, max: usize) -> bool {
    !words.trim().is_empty() && words.len() <= max && mesimon_core::text::scrub_text(words) == words
}

/// A literal path may begin with a slash. Only a standalone command name
/// or the shell-input prefix selects a provider action.
pub(super) fn command_input(words: &str) -> bool {
    let words = words.trim_start();
    mesimon_core::road::is_shell(words)
        || words.strip_prefix('/').is_some_and(|tail| {
            tail.split_whitespace().next().is_some_and(|name| {
                !name.is_empty()
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_:".contains(&b))
            })
        })
}

fn validate(reason: &str, ask: &AskSpec) -> Result<(), &'static str> {
    if !valid_words(reason, 512) || !valid_words(&ask.why, 1024) {
        return Err("the question and its reason each need one readable line");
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
            return Err("a decision needs two to nine distinct choices");
        }
        if ask.recommend.as_ref().is_some_and(|r| !ask.options.contains(r)) {
            return Err("recommendation must name an offered choice");
        }
    } else if !ask.options.is_empty() || ask.recommend.is_some() {
        return Err("only decisions have choices");
    }
    if ask.context_url.is_some() && (ask.url.is_some() || ask.forge_target.is_some()) {
        return Err("a supporting link and a permission resource are separate");
    }
    if let Some(url) = ask.url.as_ref().or(ask.context_url.as_ref()) {
        if !valid_words(url, 2048)
            || url.contains(char::is_whitespace)
            || !(url.starts_with("https://") || url.starts_with("http://"))
        {
            return Err("the resource needs an HTTP or HTTPS URL");
        }
    }
    // The answer gate reads such a `url` as a permission and holds every
    // grant of it without a target (`delivery::forge_check`): an ask no one
    // could answer is refused here instead (T-1775).
    if ask.unbound_permission() {
        return Err("a forge review, merge request, job or run in url needs forge_target; \
                    context_url takes any other link, which grants nothing");
    }
    if let Some(f) = &ask.forge_target {
        let resource =
            ask.url.as_deref().and_then(|url| mesimon_core::forge::permission_resource(url).ok());
        let Some(resource) = resource else {
            return Err("a permission needs its forge resource URL");
        };
        if resource.forge.word() != f.forge || resource.run != (f.action == "release") {
            return Err("the forge resource must match the requested operation");
        }
        if f.grant.as_ref().is_some_and(|g| {
            ask.kind != "decision" || !ask.options.contains(g) || !super::delivery::names_head(g, f)
        }) {
            return Err("the grant must name an offered choice and its full commit");
        }
        if !matches!(ask.kind.as_str(), "step" | "decision")
            || !matches!(f.action.as_str(), "review" | "merge" | "release")
            || !matches!(f.forge.as_str(), "github" | "gitlab")
            || !valid_words(&f.project, 256)
            || f.number == 0
            || !matches!(f.head_oid.len(), 40 | 64)
            || !f.head_oid.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("a forge action needs its project, number and full commit");
        }
        // Older agents have no grant field. Their single head-bearing choice
        // and literal refusals identify the selection without rewriting the
        // exact target recorded on their ask.
        if ask.kind == "decision" && f.grant.is_none() {
            let mut grants = ask.options.iter().filter(|o| !super::delivery::denial(ask, o));
            if !grants.next().is_some_and(|o| super::delivery::names_head(o, f))
                || grants.next().is_some()
            {
                return Err("the grant choice must name its full commit");
            }
        }
        if f.action == "release" {
            if !f.run.is_some_and(|r| r > 0)
                || !f.environment.as_deref().is_some_and(|e| valid_words(e, 128))
                || resource.project != f.project
                || Some(resource.number) != f.run
            {
                return Err("a release needs the exact run URL and environment");
            }
        } else if resource.project != f.project || resource.number != f.number {
            return Err("the review URL must match its project and number");
        }
    }
    Ok(())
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
            if o.request == request {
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
        let request = json!(["ask", recipient, id, reason, edit]).to_string();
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
        let now = now_ms();
        let by_name = by.note_author();
        let (idx, status) = if let Some(id) = id {
            let Some(idx) = hands.open_hands.iter().position(|h| h.id == id) else {
                return error("ask already closed");
            };
            let h = &hands.open_hands[idx];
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
                || h.conversation != recipient.conversation
            {
                return error("not this conversation’s ask");
            }
            // Its revision is not the asker's to know: `get_ticket` lists the
            // hand by id and status.
            if Some(h.revision) != edit.revision && !(upgrade && edit.revision.is_none()) {
                return error(format!("ask changed; current revision {}", h.revision));
            }
            if !matches!(h.status.as_str(), "open" | "waiting" | "stale" | "unsafe_input") {
                return error("this revision already has a response");
            }
            if let Some(a) = edit.ask {
                match lay_ask(&mut hands, idx, now, reason, a) {
                    Ok(laid) => laid,
                    Err(message) => return error(message),
                }
            } else {
                let h = &mut hands.open_hands[idx];
                h.details.withdrawal_reason = reason;
                h.details.status = "withdrawn".into();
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
                    && h.ask.as_ref() == Some(&a)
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
            } else if self.hand_is_the_crowns(ticket) {
                let mut words = format!("{reason} {}", a.why);
                for option in &a.options {
                    words.push_str(" · ");
                    words.push_str(option);
                }
                if let Some(url) = a.url.as_ref().or(a.context_url.as_ref()) {
                    words.push(' ');
                    words.push_str(url);
                }
                let sent = self.agent_raise_hand(&by, ticket, &words);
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
                        conversation: recipient.conversation,
                        status: "open".into(),
                        ..Default::default()
                    },
                });
                (idx, "opened")
            }
        };
        let hand = &mut hands.open_hands[idx];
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
        if paired.is_some()
            && (answers.len() != 1
                || !hands.open(&answers[0].id).is_some_and(|h| {
                    match source {
                        AnswerSource::Decision(_) => self.paired_decision_eligible(ticket, h),
                        AnswerSource::Ordinary(_) => {
                            self.paired_hand_actions(ticket, h).contains(&answers[0].kind.as_str())
                        }
                        // The holder checked this exact input, previous operation and target on the writer.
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
        if self.answer_targets(ticket, operation, &answers) != self.verified_answers {
            return error("forge target must be freshly verified");
        }
        let mut recipient = None;
        let now = now_ms();
        let mut ack = None;
        for (i, a) in answers.iter().enumerate() {
            let Some(index) = hands.open_hands.iter().position(|h| h.id == a.id) else {
                return error("ask no longer open");
            };
            let h = &mut hands.open_hands[index];
            // A hand of words alone takes the person's question back alone
            // (T-1633), to the conversation that raised it, or Lower.
            let ordinary = h.ask.is_none();
            if ordinary {
                if a.kind != "clarify" || answers.len() != 1 {
                    return error("ordinary hand takes Lower");
                }
                if a.note.is_some() {
                    return error("a note goes only with a chosen option or a step report");
                }
                if h.conversation.is_empty() {
                    return error("conversation unknown");
                }
            }
            let spec = h.ask.clone().unwrap_or(AskSpec {
                kind: String::new(),
                why: String::new(),
                options: Vec::new(),
                url: None,
                context_url: None,
                recommend: None,
                forge_target: None,
            });
            let open = if ordinary {
                h.status.is_empty()
                    || h.status == "open"
                    || (matches!(source, AnswerSource::Reviewed(..)) && h.status == "unsafe_input")
            } else {
                matches!(h.status.as_str(), "open" | "unsafe_input")
            };
            if h.revision != a.revision || !open {
                return error(format!("ask changed; current revision {}", h.revision));
            }
            // An asker on another of the person's computers (T-1612 D2): the
            // answer waits in the hands, and that computer delivers it.
            let dest = h.by.strip_prefix("agent:").and_then(|s| s.parse().ok()).and_then(|sid| {
                self.hand_recipient(sid).or_else(|| {
                    paired
                        .is_none()
                        .then(|| self.seat_remote_recipient(ticket, sid, &h.conversation))
                        .flatten()
                })
            });
            let Some(dest) = dest.filter(|d| d.conversation == h.conversation) else {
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
            match (a.kind.as_str(), spec.kind.as_str()) {
                ("acknowledge", "notice") if a.text == "Acknowledge" && answers.len() == 1 => {
                    ack = Some(index)
                }
                ("clarify", _) if answers.len() == 1 => {}
                ("answer", "question") => {}
                ("answer", "decision") if spec.options.contains(&a.text) => {}
                ("done", "step") if a.text == "I’ve done it" => {}
                _ => return error("response does not match the ask"),
            }
            match (&a.note, a.kind.as_str(), spec.kind.as_str()) {
                (None, ..) | (Some(_), "answer", "decision") | (Some(_), "done", "step") => {}
                _ => return error("a note goes only with a chosen option or a step report"),
            }
            if a.note.as_deref().is_some_and(|n| !valid_words(n, 512) || n.contains('\n')) {
                return error("a note is one readable line");
            }
            if command_input(&a.text) {
                return error(
                    "These words would run a provider command. Edit the answer before sending.",
                );
            }
            if super::delivery::forge_check(&spec, &a.kind, &a.text).is_some()
                && !super::delivery::permitted_choice(&spec, &a.text)
                && a.kind == "answer"
            {
                return error("the selected grant needs a forge target and its full commit");
            }
            h.details.responses.push(HandResponse {
                paired: paired.cloned(),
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
            h.details.status = if ack.is_some() { "acknowledged" } else { "queued" }.into();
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
            let by = paired.as_ref().map_or(Principal::Local, |o| Principal::Paired {
                device: o.device.clone(),
                grant: o.grant.clone(),
            });
            hands.close(i, by.note_author(), now);
        }
        match save(self, hands) {
            Ok(()) => Response::HandReceipt { receipt },
            Err(e) => error(e),
        }
    }
}
