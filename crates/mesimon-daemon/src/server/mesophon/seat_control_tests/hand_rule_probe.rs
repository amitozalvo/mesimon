//! T-1952: the hand rule's tables, read off the real entry points. Each cell
//! of a fact space is built as a board state; the writers say what they
//! admit and the phone's reads say what its page is offered. Each table in
//! core was written by this probe before anything read the rule for that
//! kind of hand, and it must keep saying what the entry points do.
//!
//! By default one cell of every row is probed, and one cell in `STRIDE`
//! besides. `MESIMON_HAND_RULE=full` probes every cell;
//! `MESIMON_HAND_RULE=write` probes every cell and writes the table.
//! `MESIMON_HAND_RULE_TABLE=asks` or `proposals` runs one of the two, and
//! `MESIMON_HAND_RULE_THREADS` sets how many beds share the cells (eight at
//! most by default), which also changes the order each bed meets them in.
use super::*;
use crate::store::proposals::{Outcome as Ended, ProposalFile};
use mesimon_core::person_hand::rule::table::{self, ask, change, Cell, Outcome, Space};
use mesimon_core::person_hand::rule::{
    Act, Acts, Body, Facts, Hand, Kind, Last, Proposal, Said, Seat, Sent,
};
use mesimon_core::person_hand::{AnswerInput, OpenHand};
use std::collections::HashMap;
use uuid::Uuid;

const STRIDE: usize = 61;
const HAND: &str = "h";
const REVISION: u64 = 5;

thread_local! {
    static CELL: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}
static REFUSALS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// `MESIMON_HAND_RULE_WORDS=<file>` keeps the words of every refusal the
/// desk's Cancel and Resend gave, by cell, in `<file>.<table>`: what a
/// change to those writers is held to, word for word.
fn heard(act: &str, r: Response) -> Response {
    if let (Response::Err { message }, true) = (&r, keeps_words()) {
        let line = CELL.with(|c| format!("{}\t{act}\t{message}", c.borrow()));
        REFUSALS.lock().unwrap().push(line);
    }
    r
}

fn keeps_words() -> bool {
    std::env::var_os("MESIMON_HAND_RULE_WORDS").is_some()
}

fn table_path(name: &str) -> String {
    format!("{}/../mesimon-core/testdata/hand_rule_{name}.tsv", env!("CARGO_MANIFEST_DIR"))
}

struct Probe {
    b: Bed,
    ticket: ulid::Ulid,
    asker: Uuid,
    stranger: Uuid,
    seat: SessionRecord,
    now: String,
    /// Another computer of the seat, certified only while it holds the ticket.
    desk: DeviceKeys,
    operation: Uuid,
    paired: Principal,
    stream: Arc<Mutex<UnixStream>>,
    /// A crown's real proposal, as proposed and as approved (`setup`).
    setup: Option<Setup>,
}

/// One real proposal to rewrite the board's `CROWN.md`: its hand, its body
/// before and after the person's Approve, and the document either way.
struct Setup {
    hand: OpenHand,
    clean: ProposalFile,
    applied: ProposalFile,
    doc: [&'static str; 2],
}

fn reply_text(f: &Facts, kind: &str) -> String {
    match kind {
        "acknowledge" => "Acknowledge".into(),
        "done" => "I’ve done it".into(),
        "answer" if !matches!(f.kind, Kind::DecisionEmpty) => "QA".into(),
        _ => "Which one?".into(),
    }
}

impl Probe {
    fn new() -> Probe {
        crate::store::UNSYNCED.with(|u| u.set(true));
        let desk = DeviceKeys::generate();
        let mut b = bed(&[]);
        let (ticket, asker) = (b.d.board.sessions[0].ticket, b.d.board.sessions[0].id);
        let worker = super::super::super::queued_person_push_tests::worker_ticket;
        b.d.board.tickets.push(worker(ticket, "TODO", "a"));
        let now = b.d.hand_recipient(asker).unwrap().conversation;
        Probe {
            paired: Principal::Paired { device: b.phone.id().to_hex(), grant: b.grant.to_hex() },
            seat: b.d.board.sessions[0].clone(),
            desk,
            stream: Arc::new(Mutex::new(UnixStream::pair().unwrap().0)),
            operation: Uuid::new_v4(),
            stranger: Uuid::new_v4(),
            setup: None,
            b,
            ticket,
            asker,
            now,
        }
    }

    /// The seat, the crown and this computer's part in the shared board.
    /// `keyless` is the ticket's agent with no conversation known here.
    fn lay_board(&mut self, seat: Seat, keyless: bool, crowned: bool, viewer: bool, held: bool) {
        let d = &mut self.b.d;
        let mut record = self.seat.clone();
        match seat {
            Seat::Parked => record.state = SessionState::Sleeping,
            Seat::Idle => {
                record.provenance = mesimon_core::board::Provenance::Adopted;
                record.argv.clear();
            }
            Seat::Away if keyless => record.kind = mesimon_core::board::SessionKind::Codex,
            Seat::Pane | Seat::Away | Seat::Sibling => {}
        }
        d.board.sessions[0] = record;
        d.board.crown = crowned.then_some(self.ticket);
        // A save on a shared seat asks the relay again who may connect; the
        // bed's answer stands for every cell.
        d.control.effective = Some([self.b.phone.id()].into());
        let state = d.team_state_for_test().as_mut().unwrap();
        state.role = if viewer { "viewer" } else { "owner" }.into();
        state.seat_presence.clear();
        let desk = self.desk.id().to_hex();
        state.verified_owners.remove(&desk);
        if !held {
            state.verified_owners.insert(desk.clone(), self.desk.public());
            // A sibling that runs the ticket, or one that may run any.
            let run = mesimon_core::team::SharedSeatRun {
                ticket: self.ticket,
                state: "working".into(),
                since_ms: u64::MAX / 2,
                ..Default::default()
            };
            let presence = mesimon_core::team::SharedSeatPresence {
                host: desk.clone(),
                display_name: "Desk".into(),
                at_ms: crate::team::seat_plane::now_ms(),
                tickets: if seat == Seat::Sibling { vec![run] } else { Vec::new() },
                overflow: seat != Seat::Sibling,
            };
            state.seat_presence.insert(desk, presence);
        }
    }

    /// Where a reply laid on the hand was addressed.
    fn address(&self, sent: Sent, author: Uuid) -> serde_json::Value {
        match sent {
            Sent::Nowhere => serde_json::Value::Null,
            Sent::Current => serde_json::json!({"session": author, "conversation": self.now}),
            Sent::Moved => serde_json::json!({"session": author, "conversation": "left"}),
            Sent::Other => {
                serde_json::json!({"session": Uuid::from_u128(7), "conversation": "theirs"})
            }
        }
    }

    /// The bed's paired phone, as the origin of words it sent.
    fn phone_origin(&self) -> serde_json::Value {
        let Principal::Paired { device, grant } = self.paired.clone() else { unreachable!() };
        let host = self.b.d.control.stored.as_ref().unwrap().host.to_hex();
        serde_json::json!({"host": host, "device": device, "grant": grant})
    }

    /// The desk's own Cancel and Resend of the words `previous` sent.
    fn desk_recovery(&mut self, ticket: ulid::Ulid, previous: Option<Uuid>) -> Acts {
        let Some(previous) = previous else { return Acts::NONE };
        let mut acts = Acts::NONE;
        if self.tries(|p| {
            let cancel = Command::CancelUndeliveredHandAnswers { ticket, operation: previous };
            matches!(heard("cancel", p.local(cancel)), Response::Ok)
        }) {
            acts = acts.with(Act::Cancel);
        }
        if self.tries(|p| {
            let resend = Command::ResendHandAnswers {
                ticket,
                operation: Uuid::new_v4(),
                previous_operation: previous,
                accept_duplicate: true,
            };
            matches!(heard("resend", p.local(resend)), Response::HandReceipt { .. })
        }) {
            acts = acts.with(Act::Resend);
        }
        acts
    }

    /// The paired phone is one the writers take words from exactly where
    /// this computer holds the ticket and may edit the board: a refusal in
    /// a cell is the cell's, never a bed that drifted.
    fn check_bed(&self, held: bool, viewer: bool) {
        let Principal::Paired { device, grant } = self.paired.clone() else { unreachable!() };
        let host = self.b.d.control.stored.as_ref().unwrap().host.to_hex();
        let origin = mesimon_core::person_hand::PairedHandOrigin { host, device, grant };
        for action in [Action::AnswerHand, Action::ApplySetup] {
            let authority = self.b.d.paired_authority(self.ticket, &origin, &action);
            assert_eq!(authority == decisions::HandAuthority::Allowed, held && !viewer);
        }
    }

    /// The board in the state `f` names, and the hand on it.
    fn lay(&mut self, f: &Facts) -> OpenHand {
        self.lay_board(f.seat, false, f.crown, f.viewer, f.held);
        let known = !matches!(f.seat, Seat::Away | Seat::Sibling);
        let author = if known { self.asker } else { self.stranger };
        let conversation = match (f.conversation, f.same) {
            (false, _) => "",
            (true, true) => self.now.as_str(),
            (true, false) => "an-earlier-conversation",
        };
        let ask = match f.kind {
            Kind::Plain => serde_json::Value::Null,
            Kind::Decision => serde_json::json!({"kind": "decision", "options": ["QA", "Review"]}),
            Kind::DecisionOdd => serde_json::json!({"kind": "decision", "options": ["QA"]}),
            Kind::DecisionEmpty => serde_json::json!({"kind": "decision"}),
            Kind::Question => serde_json::json!({"kind": "question"}),
            Kind::Notice => serde_json::json!({"kind": "notice"}),
            Kind::Step => serde_json::json!({"kind": "step"}),
            Kind::Unknown => serde_json::json!({"kind": "riddle"}),
        };
        let status = f.status.as_str();
        let mut hand = serde_json::json!({
            "id": HAND, "by": format!("agent:{author}"), "at_ms": 1, "reason": "Which lane?",
            "revision": REVISION, "status": status, "conversation": conversation,
        });
        if !ask.is_null() {
            hand["ask"] = ask;
            hand["ask"]["why"] = "A reader is waiting.".into();
        }
        let kind = match f.last {
            Last::None => None,
            Last::Other => Some("nudge"),
            last => Some(last.word()),
        };
        let mut others = Vec::new();
        if let Some(kind) = kind {
            let recipient = self.address(f.sent, author);
            let mut response = serde_json::json!({
                "kind": kind, "text": reply_text(f, kind), "operation": self.operation,
                "revision": REVISION - if f.declined { 2 } else { 1 },
                "recipient": recipient, "queued_ms": 1, "sent_ms": 1,
            });
            if f.phoned {
                response["paired"] = self.phone_origin();
            }
            hand["responses"] = serde_json::json!([response]);
            hand["operations"] = serde_json::json!([{
                "operation": self.operation,
                "request": serde_json::json!(["send", [{"id": HAND}]]).to_string(),
                "receipt": {"status": if f.declined { "not_sent" } else { "queued" }},
            }]);
            if !f.alone {
                // The same send answered a second hand, still open.
                others.push(serde_json::json!({
                    "id": "other", "by": format!("agent:{author}"), "at_ms": 2, "reason": "And?",
                    "revision": REVISION, "status": status, "conversation": conversation,
                    "ask": {"kind": "question", "why": "Also waiting."},
                    "responses": [response],
                }));
            }
        }
        let hand: OpenHand = serde_json::from_value(hand).unwrap();
        let t = self.b.d.board.ticket_mut(self.ticket).unwrap();
        t.open_hands = vec![hand.clone()];
        t.open_hands.extend(others.into_iter().map(|o| serde_json::from_value(o).unwrap()));
        t.closed_hands.clear();
        hand
    }

    /// One attempt on a fresh copy of the laid hands: whether `write` was
    /// admitted.
    fn tries(&mut self, write: impl FnOnce(&mut Probe) -> bool) -> bool {
        let t = self.b.d.board.ticket(self.ticket).unwrap();
        let (open, closed) = (t.open_hands.clone(), t.closed_hands.clone());
        let admitted = write(self);
        // An admitted save on a shared seat asks the relay again who may
        // connect: the bed's answer stands for the next attempt too.
        self.b.d.control.effective = Some([self.b.phone.id()].into());
        let t = self.b.d.board.ticket_mut(self.ticket).unwrap();
        (t.open_hands, t.closed_hands) = (open, closed);
        admitted
    }

    fn input(f: &Facts, kind: &str) -> AnswerInput {
        AnswerInput {
            id: HAND.into(),
            revision: REVISION,
            kind: kind.into(),
            text: reply_text(f, kind),
            note: None,
        }
    }

    fn local(&mut self, command: Command) -> Response {
        let stream = self.stream.clone();
        self.b.d.handle(Envelope { principal: Principal::Local, command }, &stream)
    }

    fn offered(summary: &api::HandSummary) -> Acts {
        let word = |w: &str| match w {
            "answer_decision" => Act::Answer,
            w => *Act::ALL.iter().find(|a| a.word() == w).unwrap_or_else(|| panic!("{w}")),
        };
        let words = summary.actions.iter().map(String::as_str);
        let action = Some(summary.action.as_str()).filter(|a| !a.is_empty());
        let review = summary.review.as_ref().map(|r| r.action.as_str());
        words.chain(action).chain(review).fold(Acts::NONE, |set, w| set.with(word(w)))
    }

    /// What the phone's reads offer its page: the card's summary and the
    /// hand's own page.
    fn offer(&self, typed: bool) -> Acts {
        let d = &self.b.d;
        let tk = self.ticket.to_string();
        let summary = d.control_hand_summary(self.ticket, HAND, typed, false).unwrap();
        let mut acts = Self::offered(&summary);
        match d.read_hand_detail(&self.paired, &tk, HAND, typed, false, typed) {
            Reply::HandState { summary } => acts = acts.and(Self::offered(&summary)),
            Reply::HandDetail { actions, review, .. } => {
                let words = actions.iter().map(String::as_str);
                let review = review.as_ref().map(|r| r.action.as_str());
                for w in words.chain(review) {
                    acts = acts.with(*Act::ALL.iter().find(|a| a.word() == w).unwrap());
                }
            }
            // A viewer reads nothing of the hand.
            Reply::Revoked | Reply::Rejected { .. } => {}
            other => panic!("{other:?}"),
        }
        acts
    }

    fn probe(&mut self, f: &Facts) -> Outcome {
        let hand = self.lay(f);
        let gathered = self.b.d.hand_rule(self.ticket, &hand);
        assert_eq!(gathered, Hand::Ask(f.clone()), "the board as laid reads as other facts");
        self.check_bed(f.held, f.viewer);
        let tk = self.ticket.to_string();
        let (ticket, paired) = (self.ticket, self.paired.clone());
        let mut out = Outcome::default();
        out[ask::V1_OFFER] = self.offer(false);
        out[ask::PHONE_OFFER] = self.offer(true);
        let previous = hand.responses.last().map(|r| r.operation);
        let last = hand.responses.last().map(|r| r.kind.clone());
        for act in [Act::Answer, Act::Clarify, Act::Acknowledge, Act::Done] {
            let reply = Self::input(f, act.word());
            let (a, tk2) = (reply.clone(), tk.clone());
            if self.tries(|p| {
                let command = Command::SendHandAnswers {
                    ticket,
                    operation: Uuid::new_v4(),
                    answers: vec![a],
                    uploads: Vec::new(),
                };
                matches!(p.local(command), Response::HandReceipt { .. })
            }) {
                out[ask::BOARD] = out[ask::BOARD].with(act);
            }
            let (a, by) = (reply.clone(), paired.clone());
            if self.tries(|p| {
                let r = p.b.d.control_answer_hand(&by, &tk2, Uuid::new_v4(), a, true);
                matches!(r, Reply::HandDecision { .. })
            }) {
                out[ask::PHONE] = out[ask::PHONE].with(act);
            }
            let (a, by, tk2) = (reply, paired.clone(), tk.clone());
            if act == Act::Answer
                && self.tries(|p| {
                    let r = p.b.d.control_answer_hand(&by, &tk2, Uuid::new_v4(), a, false);
                    matches!(r, Reply::HandDecision { .. })
                })
            {
                out[ask::V1] = out[ask::V1].with(act);
            }
        }
        // Lower in both of its forms: by id alone, and with the revision.
        for revision in [None, Some(REVISION)] {
            if self.tries(|p| {
                let command = Command::LowerHandById { ticket, hand: HAND.into(), revision };
                matches!(p.local(command), Response::Ok)
            }) {
                out[ask::BOARD] = out[ask::BOARD].with(Act::Lower);
            }
            let (by, tk2) = (paired.clone(), tk.clone());
            if self.tries(|p| {
                let r = p.b.d.control_browser_lower_hand(&by, &tk2, HAND, revision, None);
                matches!(r, Reply::Edited { .. })
            }) {
                out[ask::PHONE] = out[ask::PHONE].with(Act::Lower);
                out[ask::V1] = out[ask::V1].with(Act::Lower);
            }
        }
        out[ask::BOARD] = out[ask::BOARD].and(self.desk_recovery(ticket, previous));
        let recoveries = [
            (Act::Cancel, "cancel".to_string(), "Cancel".to_string()),
            (Act::Resend, "resend".into(), "Send again".into()),
            (Act::Edit, last.clone().unwrap_or_default(), reply_text(f, &last.unwrap_or_default())),
        ];
        for (act, kind, text) in recoveries {
            let input = AnswerInput { kind, text, ..Self::input(f, "") };
            let (by, tk2) = (paired.clone(), tk.clone());
            if self.tries(|p| {
                let r = p.b.d.start_hand_reply(&by, &tk2, Uuid::new_v4(), previous, input);
                matches!(r, Reply::HandDecision { .. })
            }) {
                out[ask::PHONE] = out[ask::PHONE].with(act);
            }
        }
        out
    }
}

const BEFORE: &str = "# Board rules\n";
const AFTER: &str = "# Board rules\n- verify first\n";

impl Probe {
    /// A crown really proposes one change and the person really approves
    /// it: the hand and both bodies every proposal cell is laid from.
    fn setup(&mut self) -> &Setup {
        if self.setup.is_none() {
            let (ticket, asker) = (self.ticket, self.asker);
            let d = &mut self.b.d;
            let tiers = d.paths.board_dir.join("probe-tiers.toml");
            d.machine_tiers = crate::server::tiers::MachineTierCache::new(Some(tiers));
            d.board.crown = Some(ticket);
            store::save_columns(&d.paths, &d.board).unwrap();
            std::fs::write(d.paths.board_crown_file(), BEFORE).unwrap();
            d.crown_docs.refresh_all(&d.paths);
            let base = crate::server::proposals::stamp_for_test(BEFORE.as_bytes());
            let proposed = d.handle_agent(
                asker,
                Command::AgentProposeChange {
                    reason: "Verify before DONE".into(),
                    why: "Finished work reaches DONE unverified.".into(),
                    changes: vec![
                        serde_json::json!({ "crown_doc": "board", "text": AFTER, "base": base }),
                    ],
                    seen: Some(d.setup_stamp()),
                    id: None,
                },
            );
            let Response::AgentProposed { id, revision, .. } = proposed else {
                panic!("{proposed:?}")
            };
            let hand = d.board.ticket(ticket).unwrap().open_hands[0].clone();
            let clean = crate::store::proposals::read(&d.paths, &id).unwrap();
            let (_, sheet) = d.proposal_sheet_for(&Principal::Local, ticket, &id).unwrap();
            let apply = Command::ApplyProposal {
                ticket,
                hand: id.clone(),
                revision,
                digest: clean.proposal.digest(),
                review_stamp: Some(sheet.review_stamp),
                keep: clean.proposal.keys(),
                note: None,
                operation: Uuid::new_v4(),
            };
            let applied = self.local(apply);
            assert!(matches!(applied, Response::HandReceipt { .. }), "{applied:?}");
            let d = &mut self.b.d;
            let applied = crate::store::proposals::read(&d.paths, &id).unwrap();
            assert_eq!(std::fs::read_to_string(d.paths.board_crown_file()).unwrap(), AFTER);
            self.setup = Some(Setup { hand, clean, applied, doc: [BEFORE, AFTER] });
        }
        self.setup.as_ref().unwrap()
    }

    fn body_path(&self) -> std::path::PathBuf {
        let hand = &self.setup.as_ref().unwrap().hand.id;
        self.b.d.paths.board_dir.join(format!("board/proposals/{hand}.json"))
    }

    /// The board in the state `p` names, with the proposal's hand and body.
    fn lay_proposal(&mut self, p: &Proposal) -> OpenHand {
        self.setup();
        self.lay_board(p.seat, p.agent, p.crowned, p.viewer, p.held);
        let setup = self.setup.as_ref().unwrap();
        let unknown = p.seat == Seat::Sibling || p.seat == Seat::Away && !p.agent;
        let author = if unknown { self.stranger } else { self.asker };
        let conversation = match (p.conversation, p.same) {
            (false, _) => "",
            (true, true) => self.now.as_str(),
            (true, false) => "an-earlier-conversation",
        };
        let mut hand = serde_json::to_value(&setup.hand).unwrap();
        hand["by"] = format!("agent:{author}").into();
        hand["revision"] = REVISION.into();
        hand["status"] = p.status.as_str().into();
        hand["conversation"] = conversation.into();
        let kind = match p.said {
            Said::None => None,
            Said::Other => Some("nudge"),
            said => Some(said.word()),
        };
        let mut others = Vec::new();
        if let Some(kind) = kind {
            let mut response = serde_json::json!({
                "kind": kind, "text": "Why this?", "operation": self.operation,
                "revision": REVISION - 1, "recipient": self.address(p.sent, author),
                "queued_ms": 1, "sent_ms": 1,
            });
            if p.phoned {
                response["paired"] = self.phone_origin();
            }
            hand["responses"] = serde_json::json!([response]);
            hand["operations"] = serde_json::json!([{
                "operation": self.operation,
                "request": serde_json::json!(["send", [{"id": setup.hand.id}]]).to_string(),
                "receipt": {"status": "queued"},
            }]);
            if !p.alone {
                others.push(serde_json::json!({
                    "id": "other", "by": format!("agent:{author}"), "at_ms": 2, "reason": "And?",
                    "revision": REVISION, "status": p.status.as_str(),
                    "conversation": conversation,
                    "ask": {"kind": "question", "why": "Also waiting."},
                    "responses": [response],
                }));
            }
        }
        let hand: OpenHand = serde_json::from_value(hand).unwrap();

        // The body, and the document as the body says it stands.
        let asked = u64::from(p.said == Said::Clarify);
        let wrote = |mut file: ProposalFile| {
            file.proposal.landed = vec![0];
            file.pre = setup.applied.pre.clone();
            file
        };
        let ended = |kind: &str, revision: u64| {
            Some(Ended { kind: kind.into(), revision, ..setup.applied.outcome.clone().unwrap() })
        };
        let mut clean = setup.clean.clone();
        clean.revision = REVISION - asked;
        let mut stale = clean.clone();
        stale.revision = REVISION + 7;
        let mut applied = setup.applied.clone();
        let file = match p.body {
            Body::Missing | Body::Unreadable => None,
            Body::Foreign => {
                Some(ProposalFile { ticket: Some(ulid::Ulid::from_parts(9, 9)), ..clean })
            }
            Body::ForeignPartial => {
                Some(wrote(ProposalFile { ticket: Some(ulid::Ulid::from_parts(9, 9)), ..clean }))
            }
            Body::Stale => Some(stale),
            Body::StalePartial => Some(wrote(stale)),
            Body::Clean => Some(clean),
            Body::Partial => Some(wrote(clean)),
            Body::Decided => {
                match p.said {
                    Said::Rejected => {
                        applied.outcome = ended("rejected", REVISION - 1);
                        applied.pre.clear();
                    }
                    Said::Undone => applied.undone = ended("undone", REVISION - 1),
                    _ => applied.outcome = ended("applied", REVISION - 1),
                }
                Some(applied)
            }
            Body::Applied => {
                applied.outcome = ended("applied", REVISION - 3);
                Some(applied)
            }
        };
        let written = match p.body {
            Body::ForeignPartial | Body::StalePartial | Body::Partial | Body::Applied => true,
            Body::Decided => p.said == Said::Applied,
            _ => false,
        };
        let doc = setup.doc[usize::from(written)];
        let path = self.body_path();
        match (&file, p.body) {
            (Some(file), _) => std::fs::write(&path, serde_json::to_vec(file).unwrap()).unwrap(),
            (None, Body::Unreadable) => std::fs::write(&path, "{").unwrap(),
            (None, _) => drop(std::fs::remove_file(&path)),
        }
        let d = &mut self.b.d;
        std::fs::write(d.paths.board_crown_file(), doc).unwrap();
        let t = d.board.ticket_mut(self.ticket).unwrap();
        t.open_hands = vec![hand.clone()];
        t.open_hands.extend(others.into_iter().map(|o| serde_json::from_value(o).unwrap()));
        t.closed_hands.clear();
        hand
    }

    /// One attempt on a proposal: the hands, the body and the document are
    /// put back after it, admitted or not.
    fn tries_proposal(
        &mut self,
        laid: &(Option<Vec<u8>>, Vec<u8>),
        write: impl FnOnce(&mut Probe) -> bool,
    ) -> bool {
        let admitted = self.tries(write);
        let (path, doc) = (self.body_path(), self.b.d.paths.board_crown_file());
        if std::fs::read(&path).ok() != laid.0 {
            match &laid.0 {
                Some(bytes) => std::fs::write(&path, bytes).unwrap(),
                None => drop(std::fs::remove_file(&path)),
            }
        }
        if std::fs::read(&doc).unwrap() != laid.1 {
            std::fs::write(&doc, &laid.1).unwrap();
        }
        admitted
    }

    fn offered_proposal(summary: &api::HandSummary) -> Acts {
        let mut acts = Self::offered(summary);
        if summary.can_undo_proposal {
            acts = acts.with(Act::Undo);
        }
        if summary.can_dismiss_proposal {
            acts = acts.with(Act::Dismiss);
        }
        acts
    }

    /// What one of the phone's pages is offered of the proposal: the card's
    /// summary, the hand's page, and for the page that decides, the sheet.
    fn offer_proposal(&mut self, hand: &str, typed: bool, decides: bool) -> Acts {
        let tk = self.ticket.to_string();
        let d = &mut self.b.d;
        let summary = d.control_hand_summary(self.ticket, hand, typed, decides).unwrap();
        let mut acts = Self::offered_proposal(&summary);
        for extended in [false, decides] {
            match d.read_hand_detail(&self.paired, &tk, hand, typed, decides, extended) {
                Reply::HandState { summary } => acts = acts.and(Self::offered_proposal(&summary)),
                Reply::HandDetail { actions, review, .. } => {
                    let words = actions.iter().map(String::as_str);
                    let review = review.as_ref().map(|r| r.action.as_str());
                    for w in words.chain(review) {
                        acts = acts.with(*Act::ALL.iter().find(|a| a.word() == w).unwrap());
                    }
                }
                Reply::Revoked | Reply::Rejected { .. } => {}
                other => panic!("{other:?}"),
            }
        }
        if decides {
            if let (Reply::Proposal { sheet, .. }, _) = d.control_proposal(&self.paired, &tk, hand)
            {
                if sheet.can_clarify {
                    acts = acts.with(Act::Clarify);
                }
                if sheet.can_decide {
                    acts = acts.with(Act::Reject);
                    if sheet.blocked.is_none() {
                        acts = acts.with(Act::Approve);
                    }
                }
            }
        }
        acts
    }

    fn probe_proposal(&mut self, p: &Proposal) -> Outcome {
        let hand = self.lay_proposal(p);
        let gathered = self.b.d.hand_rule(self.ticket, &hand);
        assert_eq!(gathered, Hand::Change(p.clone()), "the board as laid reads as other facts");
        self.check_bed(p.held, p.viewer);
        let (ticket, paired, tk) = (self.ticket, self.paired.clone(), self.ticket.to_string());
        let id = hand.id.clone();
        let mut out = Outcome::default();
        out[change::V1_OFFER] = self.offer_proposal(&id, false, false);
        out[change::TYPED_OFFER] = self.offer_proposal(&id, true, false);
        out[change::PHONE_OFFER] = self.offer_proposal(&id, true, true);

        // What an Approve names: the body as this computer reads it, and
        // the screen's stamp where there is a screen.
        let body = crate::store::proposals::read(&self.b.d.paths, &id).ok();
        let digest = body.as_ref().map(|f| f.proposal.digest()).unwrap_or_default();
        let keep = body.as_ref().map(|f| f.proposal.keys()).unwrap_or_default();
        let sheet = self.b.d.proposal_sheet_for(&Principal::Local, ticket, &id);
        let stamp = sheet.map(|(_, s)| s.review_stamp).unwrap_or_else(|_| "none".into());
        let fresh = Uuid::new_v4;
        let laid = (
            std::fs::read(self.body_path()).ok(),
            std::fs::read(self.b.d.paths.board_crown_file()).unwrap(),
        );
        let mut admit =
            |p: &mut Probe, slots: &[usize], act: Act, write: &dyn Fn(&mut Probe) -> bool| {
                if p.tries_proposal(&laid, |p| write(p)) {
                    for &slot in slots {
                        out[slot] = out[slot].with(act);
                    }
                }
            };
        let (board, phone) = ([change::BOARD], [change::PHONE]);
        let receipt = |r: Response| matches!(r, Response::HandReceipt { .. });
        let decided = |r: Reply| matches!(r, Reply::HandDecision { .. });

        admit(self, &board, Act::Approve, &|p| {
            receipt(p.local(Command::ApplyProposal {
                ticket,
                hand: id.clone(),
                revision: REVISION,
                digest: digest.clone(),
                review_stamp: Some(stamp.clone()),
                keep: keep.clone(),
                note: None,
                operation: fresh(),
            }))
        });
        admit(self, &phone, Act::Approve, &|p| {
            decided(p.b.d.control_apply_proposal(
                &paired,
                &tk,
                &id,
                REVISION,
                &digest,
                &stamp,
                keep.clone(),
                None,
                fresh(),
            ))
        });
        admit(self, &board, Act::Reject, &|p| {
            receipt(p.local(Command::RejectProposal {
                ticket,
                hand: id.clone(),
                revision: REVISION,
                note: None,
                operation: fresh(),
            }))
        });
        admit(self, &phone, Act::Reject, &|p| {
            decided(p.b.d.control_reject_proposal(
                &paired,
                &tk,
                &id,
                REVISION,
                &digest,
                None,
                fresh(),
            ))
        });
        admit(self, &board, Act::Undo, &|p| {
            receipt(p.local(Command::UndoProposal { ticket, hand: id.clone(), operation: fresh() }))
        });
        admit(self, &phone, Act::Undo, &|p| {
            decided(p.b.d.control_undo_proposal(&paired, &tk, &id, fresh()))
        });
        admit(self, &board, Act::Dismiss, &|p| {
            let dismiss = Command::DismissProposal { ticket, hand: id.clone(), revision: REVISION };
            matches!(p.local(dismiss), Response::Ok)
        });
        admit(self, &phone, Act::Dismiss, &|p| {
            let r = p.b.d.control_dismiss_proposal(&paired, &tk, &id, REVISION);
            matches!(r, Reply::HandState { .. })
        });

        // The person's question back, by each road that carries one.
        let ask = |kind: &str, text: &str| AnswerInput {
            id: id.clone(),
            revision: REVISION,
            kind: kind.into(),
            text: text.into(),
            note: None,
        };
        admit(self, &board, Act::Clarify, &|p| {
            receipt(p.local(Command::SendHandAnswers {
                ticket,
                operation: fresh(),
                answers: vec![ask("clarify", "Which rule?")],
                uploads: Vec::new(),
            }))
        });
        admit(self, &phone, Act::Clarify, &|p| {
            decided(p.b.d.control_answer_hand(
                &paired,
                &tk,
                fresh(),
                ask("clarify", "Which rule?"),
                true,
            ))
        });
        admit(self, &[change::V1], Act::Clarify, &|p| {
            decided(p.b.d.control_answer_hand(
                &paired,
                &tk,
                fresh(),
                ask("clarify", "Which rule?"),
                false,
            ))
        });
        for revision in [None, Some(REVISION)] {
            admit(self, &board, Act::Lower, &|p| {
                let lower = Command::LowerHandById { ticket, hand: id.clone(), revision };
                matches!(p.local(lower), Response::Ok)
            });
            admit(self, &[change::PHONE, change::V1], Act::Lower, &|p| {
                let r = p.b.d.control_browser_lower_hand(&paired, &tk, &id, revision, None);
                matches!(r, Reply::Edited { .. })
            });
        }
        let previous = hand.responses.last().map(|r| r.operation);
        for (act, kind) in [(Act::Cancel, "cancel"), (Act::Resend, "resend")] {
            let Some(previous) = previous else { break };
            admit(self, &board, act, &|p| {
                let command = if kind == "cancel" {
                    Command::CancelUndeliveredHandAnswers { ticket, operation: previous }
                } else {
                    Command::ResendHandAnswers {
                        ticket,
                        operation: fresh(),
                        previous_operation: previous,
                        accept_duplicate: true,
                    }
                };
                matches!(heard(kind, p.local(command)), Response::Ok | Response::HandReceipt { .. })
            });
        }
        let last = hand.responses.last().map(|r| r.kind.clone()).unwrap_or_default();
        let recoveries = [
            (Act::Cancel, "cancel", "Cancel"),
            (Act::Resend, "resend", "Send again"),
            (Act::Edit, last.as_str(), "Which rule, then?"),
        ];
        for (act, kind, text) in recoveries {
            admit(self, &phone, act, &|p| {
                decided(p.b.d.start_hand_reply(&paired, &tk, fresh(), previous, ask(kind, text)))
            });
        }
        out
    }
}

/// Probe `space` with `probe`, then write its table or hold the entry points
/// to it. `somewhere` is the acts each outcome column must admit or offer in
/// some cell: the bed really is a desk and a paired phone.
fn run(
    space: &Space,
    name: &str,
    somewhere: &[(usize, &[Act])],
    probe: impl Fn(&mut Probe, &Cell) -> Outcome + Sync,
) {
    let mode = std::env::var("MESIMON_HAND_RULE").unwrap_or_default();
    let only = std::env::var("MESIMON_HAND_RULE_TABLE").unwrap_or_default();
    if !only.is_empty() && only != name {
        return;
    }
    let path = table_path(name);
    let stride = if mode.is_empty() { STRIDE } else { 1 };
    let mut cells: Vec<Cell> = space.cells().into_iter().step_by(stride).collect();
    if mode.is_empty() {
        let rows = space.parse(&std::fs::read_to_string(&path).unwrap());
        cells.extend(rows.iter().map(|(row, _)| space.first(row).expect("a row with no cell")));
    }
    // Each thread lays its share of the cells on a bed of its own.
    let threads = std::env::var("MESIMON_HAND_RULE_THREADS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(2, |n| n.get().min(8)));
    let started = std::time::Instant::now();
    let probed: HashMap<Cell, Outcome> = std::thread::scope(|scope| {
        let shares: Vec<_> = (0..threads)
            .map(|share| {
                let (cells, probe) = (&cells, &probe);
                scope.spawn(move || {
                    let mut p = Probe::new();
                    let mine = cells.iter().skip(share).step_by(threads);
                    let each = mine.map(|c| {
                        if keeps_words() {
                            CELL.with(|w| *w.borrow_mut() = space.words(c));
                        }
                        (*c, probe(&mut p, c))
                    });
                    each.collect::<Vec<_>>()
                })
            })
            .collect();
        shares.into_iter().flat_map(|share| share.join().unwrap()).collect()
    });
    eprintln!("{name}: {} cells probed in {:.1?}", probed.len(), started.elapsed());
    if let Ok(file) = std::env::var("MESIMON_HAND_RULE_WORDS") {
        let mut lines = std::mem::take(&mut *REFUSALS.lock().unwrap());
        lines.sort();
        std::fs::write(format!("{file}.{name}"), lines.join("\n")).unwrap();
    }
    for (slot, acts) in somewhere {
        let all = probed.values().fold(Acts::NONE, |all, o| all.and(o[*slot]));
        assert_eq!(all, Acts::of(acts), "{}", space.outcomes[*slot]);
    }
    // The daemon's own columns: the board client's probe holds the rest.
    let slots: Vec<usize> = somewhere.iter().map(|(slot, _)| *slot).collect();
    let text = std::fs::read_to_string(&path).unwrap();
    if mode == "write" {
        let rows = space.compress(&space.merged(&text, &slots, &probed));
        std::fs::write(&path, space.file(&rows)).unwrap();
        eprintln!("{name}: {} cells in {} rows", probed.len(), rows.len());
        return;
    }
    let mut wrong = space.strays(&text, &slots, &probed);
    let total = wrong.len();
    wrong.truncate(40);
    assert!(wrong.is_empty(), "{total} of {} cells:\n{}", probed.len(), wrong.join("\n"));
}

const REPLIES: [Act; 5] = [Act::Answer, Act::Clarify, Act::Acknowledge, Act::Done, Act::Lower];

#[test]
fn the_entry_points_do_what_the_hand_rule_table_says() {
    let typed = [REPLIES.as_slice(), &[Act::Resend, Act::Cancel, Act::Edit]].concat();
    let shown = [typed.as_slice(), &[Act::Inspect]].concat();
    let somewhere: [(usize, &[Act]); 5] = [
        (ask::BOARD, &[REPLIES.as_slice(), &[Act::Resend, Act::Cancel]].concat()),
        (ask::V1, &[Act::Answer, Act::Lower]),
        (ask::V1_OFFER, &[Act::Answer, Act::Lower]),
        (ask::PHONE, &typed),
        (ask::PHONE_OFFER, &shown),
    ];
    run(&table::asks(), "asks", &somewhere, |p, c| p.probe(&table::facts(c)));
}

#[test]
fn the_entry_points_do_what_the_proposal_rule_table_says() {
    let decides = [Act::Clarify, Act::Lower, Act::Approve, Act::Reject, Act::Undo, Act::Dismiss];
    let phone = [decides.as_slice(), &[Act::Resend, Act::Cancel, Act::Edit]].concat();
    let shown = [phone.as_slice(), &[Act::Inspect]].concat();
    let somewhere: [(usize, &[Act]); 6] = [
        (change::BOARD, &[decides.as_slice(), &[Act::Resend, Act::Cancel]].concat()),
        (change::V1, &[Act::Lower]),
        (change::PHONE, &phone),
        (change::V1_OFFER, &[]),
        (change::TYPED_OFFER, &[Act::Clarify, Act::Lower]),
        (change::PHONE_OFFER, &shown),
    ];
    run(&table::proposals(), "proposals", &somewhere, |p, c| p.probe_proposal(&table::proposal(c)));
}

// ---- The person's decisions on the phone's rows (T-1952, 2026-12-20) ------
//
// Each is asked of the real entry points on the decided cell and on one
// neighbour that keeps what it had. The neighbour is asserted first, so a
// failure on the second line is the decision undone.

fn an_ask(kind: Kind, status: &str) -> Facts {
    Facts {
        kind,
        status: status.into(),
        last: Last::None,
        sent: Sent::Nowhere,
        conversation: true,
        declined: false,
        alone: true,
        viewer: false,
        held: true,
        seat: Seat::Pane,
        same: true,
        crown: false,
        phoned: false,
    }
}

/// Those of `acts` that are among `of`.
fn among(acts: Acts, of: &[Act]) -> Acts {
    of.iter().filter(|a| acts.has(**a)).fold(Acts::NONE, |all, a| all.with(*a))
}

fn a_proposal(status: &str, said: Said, body: Body) -> Proposal {
    Proposal {
        status: status.into(),
        said,
        sent: if said == Said::Clarify { Sent::Current } else { Sent::Nowhere },
        body,
        conversation: true,
        alone: true,
        viewer: false,
        held: true,
        crowned: true,
        seat: Seat::Pane,
        agent: true,
        same: true,
        phoned: false,
    }
}

#[test]
fn the_phone_offers_no_reply_on_a_typed_ask_with_no_status() {
    let mut p = Probe::new();
    let open = p.probe(&an_ask(Kind::Question, "open"));
    assert!(open[ask::PHONE_OFFER].has(Act::Answer) && open[ask::PHONE].has(Act::Answer));
    let unset = p.probe(&an_ask(Kind::Question, ""));
    assert_eq!(among(unset[ask::PHONE], &REPLIES[..4]), Acts::NONE, "the writers' own");
    assert_eq!(among(unset[ask::PHONE_OFFER], &REPLIES[..4]), Acts::NONE);
}

#[test]
fn the_phone_offers_resend_only_of_words_that_reached_the_asker() {
    let mut p = Probe::new();
    let unknown = |sent| Facts {
        last: Last::Answer,
        sent,
        crown: true,
        ..an_ask(Kind::Question, "delivery_unknown")
    };
    let sent = p.probe(&unknown(Sent::Current));
    assert!(sent[ask::PHONE_OFFER].has(Act::Resend) && sent[ask::PHONE].has(Act::Resend));
    let astray = p.probe(&unknown(Sent::Other));
    assert!(!astray[ask::PHONE_OFFER].has(Act::Resend), "{:?}", astray[ask::PHONE_OFFER]);
    assert!(!astray[ask::PHONE].has(Act::Resend));
}

#[test]
fn the_phone_offers_edit_only_of_a_reply_the_ask_takes() {
    let mut p = Probe::new();
    let held = |last| Facts { last, sent: Sent::Current, ..an_ask(Kind::Question, "unsafe_input") };
    let fits = p.probe(&held(Last::Answer));
    assert!(fits[ask::PHONE_OFFER].has(Act::Edit) && fits[ask::PHONE].has(Act::Edit));
    let odd = p.probe(&held(Last::Done));
    assert!(!odd[ask::PHONE_OFFER].has(Act::Edit), "{:?}", odd[ask::PHONE_OFFER]);
    assert!(!odd[ask::PHONE].has(Act::Edit));
}

#[test]
fn a_phone_lowers_a_hand_of_words_only_through_the_computer_that_holds_the_ticket() {
    let mut p = Probe::new();
    let here = p.probe(&an_ask(Kind::Plain, "open"));
    assert!(here[ask::PHONE].has(Act::Lower) && here[ask::V1].has(Act::Lower));
    let away = p.probe(&Facts { held: false, ..an_ask(Kind::Plain, "open") });
    assert!(away[ask::BOARD].has(Act::Lower), "the person at this computer still lowers it");
    assert!(!away[ask::PHONE].has(Act::Lower), "{:?}", away[ask::PHONE]);
    assert!(!away[ask::V1].has(Act::Lower), "{:?}", away[ask::V1]);
}

#[test]
fn the_phone_offers_no_lower_of_a_question_whose_proposal_is_partly_written() {
    let mut p = Probe::new();
    let stranded = |body| Proposal { crowned: false, ..a_proposal("waiting", Said::Clarify, body) };
    let clean = p.probe_proposal(&stranded(Body::Clean));
    assert!(clean[change::PHONE_OFFER].has(Act::Lower) && clean[change::PHONE].has(Act::Lower));
    let partial = p.probe_proposal(&stranded(Body::Partial));
    assert!(!partial[change::PHONE].has(Act::Lower), "the release check holds it");
    assert!(!partial[change::PHONE_OFFER].has(Act::Lower), "{:?}", partial[change::PHONE_OFFER]);
    assert!(!partial[change::TYPED_OFFER].has(Act::Lower), "{:?}", partial[change::TYPED_OFFER]);
}

#[test]
fn the_phone_offers_dismiss_only_where_the_body_says_what_the_hand_says() {
    let mut p = Probe::new();
    let done = |body| a_proposal("delivered", Said::Applied, body);
    let matching = p.probe_proposal(&done(Body::Decided));
    assert!(matching[change::PHONE_OFFER].has(Act::Dismiss));
    assert!(matching[change::PHONE].has(Act::Dismiss));
    let other = p.probe_proposal(&done(Body::Stale));
    assert!(!other[change::PHONE].has(Act::Dismiss));
    assert!(!other[change::PHONE_OFFER].has(Act::Dismiss), "{:?}", other[change::PHONE_OFFER]);
}

#[test]
fn the_phone_offers_resend_of_a_question_only_on_a_body_it_can_quote() {
    let mut p = Probe::new();
    let unknown = |body| a_proposal("delivery_unknown", Said::Clarify, body);
    let quoted = p.probe_proposal(&unknown(Body::Clean));
    assert!(quoted[change::PHONE_OFFER].has(Act::Resend) && quoted[change::PHONE].has(Act::Resend));
    let stale = p.probe_proposal(&unknown(Body::Stale));
    assert!(!stale[change::PHONE].has(Act::Resend));
    assert!(!stale[change::PHONE_OFFER].has(Act::Resend), "{:?}", stale[change::PHONE_OFFER]);
}

#[test]
fn the_phone_offers_edit_of_a_question_only_where_it_may_be_asked() {
    let mut p = Probe::new();
    let held = |body| a_proposal("unsafe_input", Said::Clarify, body);
    let asked = p.probe_proposal(&held(Body::Clean));
    assert!(asked[change::PHONE_OFFER].has(Act::Edit) && asked[change::PHONE].has(Act::Edit));
    let stale = p.probe_proposal(&held(Body::Stale));
    assert!(!stale[change::PHONE].has(Act::Edit));
    assert!(!stale[change::PHONE_OFFER].has(Act::Edit), "{:?}", stale[change::PHONE_OFFER]);
}

#[test]
fn an_uncrowned_proposal_with_nothing_written_offers_reject_alone() {
    let mut p = Probe::new();
    let open = |crowned| Proposal { crowned, ..a_proposal("open", Said::None, Body::Clean) };
    let decide = [Act::Approve, Act::Reject];
    let crowned = p.probe_proposal(&open(true));
    assert_eq!(among(crowned[change::PHONE_OFFER], &decide), Acts::of(&decide));
    let bare = p.probe_proposal(&open(false));
    assert_eq!(among(bare[change::PHONE], &decide), Acts::of(&[Act::Reject]), "the writers' own");
    assert_eq!(among(bare[change::PHONE_OFFER], &decide), Acts::of(&[Act::Reject]));
}

// The person's decision of T-2074: at the board, words whose delivery is
// unknown are always theirs to let go. The phone keeps its Resend.
#[test]
fn the_board_alone_lowers_an_unknown_delivery_of_a_seated_asker() {
    let mut p = Probe::new();
    let sent = |status| Facts {
        last: Last::Answer,
        sent: Sent::Current,
        crown: true,
        ..an_ask(Kind::Question, status)
    };
    let waiting = p.probe(&sent("waiting"));
    assert!(!waiting[ask::BOARD].has(Act::Lower), "the asker has these words");
    let unknown = p.probe(&sent("delivery_unknown"));
    assert!(!unknown[ask::PHONE].has(Act::Lower) && !unknown[ask::PHONE_OFFER].has(Act::Lower));
    assert!(unknown[ask::PHONE_OFFER].has(Act::Resend));
    assert!(unknown[ask::BOARD].has(Act::Lower) && unknown[ask::BOARD].has(Act::Resend));
}

// The same of a setup proposal: the crown's question and an outcome alike.
// One partly written is still the release check's to hold.
#[test]
fn the_board_alone_lowers_a_proposal_whose_words_have_unknown_delivery() {
    let mut p = Probe::new();
    let question = |body| a_proposal("delivery_unknown", Said::Clarify, body);
    let partial = p.probe_proposal(&question(Body::Partial));
    assert!(!partial[change::BOARD].has(Act::Lower));
    let clean = p.probe_proposal(&question(Body::Clean));
    assert!(clean[change::BOARD].has(Act::Lower) && !clean[change::PHONE].has(Act::Lower));
    let applied = a_proposal("delivery_unknown", Said::Applied, Body::Decided);
    let applied = p.probe_proposal(&applied);
    assert!(applied[change::BOARD].has(Act::Lower) && !applied[change::PHONE].has(Act::Lower));
}

/// The board's client is told which hand tickets this computer does not
/// hold, a sibling that lists more tickets than it names included: it
/// offers Lower by the same fact the writer admits it by.
#[test]
fn the_client_is_told_a_hand_ticket_this_computer_does_not_hold() {
    let mut p = Probe::new();
    let told = |p: &Probe| p.b.d.team_info().board.unwrap();
    p.lay(&an_ask(Kind::Question, "open"));
    assert_eq!(told(&p).hands_elsewhere, Vec::<String>::new());
    // `lay` gives a ticket not held, with no sibling seat, to a sibling
    // whose listing overflows and names no run.
    p.lay(&Facts { held: false, ..an_ask(Kind::Question, "open") });
    assert!(told(&p).remote_runs.is_empty(), "no run names the ticket");
    assert_eq!(told(&p).hands_elsewhere, vec![p.ticket.to_string()]);
}

/// The desk's confirmed Resend of the words `previous` sent, and the hand after it.
fn resent(p: &mut Probe, previous: Uuid) -> (Response, OpenHand) {
    let resend = Command::ResendHandAnswers {
        ticket: p.ticket,
        operation: Uuid::new_v4(),
        previous_operation: previous,
        accept_duplicate: true,
    };
    let said = p.local(resend);
    (said, p.b.d.board.ticket(p.ticket).unwrap().open_hands[0].clone())
}

fn refused(r: &Response, words: &str) -> bool {
    matches!(r, Response::Err { message } if message == words)
}

// T-1952, the cold review of the desk's Resend on the rule: an Apply's own
// answer to the crown, its delivery cut mid-send, goes again to the address
// it was saved with, and the setup change is not made twice.
#[test]
fn the_desk_resends_a_finished_proposals_outcome_to_its_saved_destination() {
    let mut p = Probe::new();
    p.setup();
    let ticket = p.ticket;
    let applied = p.b.d.board.ticket(ticket).unwrap().open_hands[0].clone();
    let sent = applied.responses.last().unwrap().clone();
    assert_eq!((applied.status.as_str(), sent.kind.as_str()), ("queued", "applied"));
    assert!(sent.recipient.is_some());
    let mut cut = serde_json::to_value(&applied).unwrap();
    cut["status"] = "sending".into();
    p.b.d.board.ticket_mut(ticket).unwrap().open_hands[0] = serde_json::from_value(cut).unwrap();
    p.b.d.recover_answers();
    let laid = (std::fs::read(p.body_path()).unwrap(), p.b.d.paths.board_crown_file());
    let doc = std::fs::read(&laid.1).unwrap();

    // The neighbour: the crown parked, there is no pane to send it to.
    p.b.d.board.sessions[0].state = SessionState::Sleeping;
    let (said, hand) = resent(&mut p, sent.operation);
    assert!(
        refused(&said, "resend requires duplicate confirmation and the original asker"),
        "{said:?}"
    );
    assert_eq!(hand.status.as_str(), "delivery_unknown");

    p.b.d.board.sessions[0] = p.seat.clone();
    let (said, hand) = resent(&mut p, sent.operation);
    assert!(matches!(said, Response::HandReceipt { .. }), "{said:?}");
    let again = hand.responses.last().unwrap();
    assert_eq!((hand.status.as_str(), again.kind.as_str()), ("queued", "applied"));
    assert_eq!(again.recipient, sent.recipient);
    assert_ne!(again.operation, sent.operation);
    assert_eq!(std::fs::read(p.body_path()).unwrap(), laid.0, "the body was written again");
    assert_eq!(std::fs::read(&laid.1).unwrap(), doc, "the setup change was made again");
}

// The same review: a question to a crown another of the person's computers
// runs waits in the hands for that computer, as its first send did. One a
// phone sent goes back through the computer that took it.
#[test]
fn the_desk_resends_a_question_for_the_sibling_computer_that_holds_the_ticket() {
    let mut p = Probe::new();
    let there = Proposal {
        sent: Sent::Other,
        held: false,
        seat: Seat::Sibling,
        agent: false,
        same: false,
        ..a_proposal("delivery_unknown", Said::Clarify, Body::Clean)
    };
    let previous = p.operation;

    let laid = p.lay_proposal(&Proposal { phoned: true, ..there.clone() });
    let (said, hand) = resent(&mut p, previous);
    assert!(
        refused(&said, "resend requires duplicate confirmation and the original asker"),
        "{said:?}"
    );
    assert_eq!((hand.status.as_str(), hand.responses.len()), ("delivery_unknown", 1));
    assert!(laid.responses[0].paired.is_some());

    let laid = p.lay_proposal(&there);
    let (said, hand) = resent(&mut p, previous);
    assert!(matches!(said, Response::HandReceipt { .. }), "{said:?}");
    let again = hand.responses.last().unwrap();
    assert_eq!((hand.status.as_str(), again.kind.as_str()), ("queued", "clarify"));
    assert_eq!(again.recipient, laid.responses[0].recipient);
    assert!(again.recipient.is_some() && again.paired.is_none());
}
