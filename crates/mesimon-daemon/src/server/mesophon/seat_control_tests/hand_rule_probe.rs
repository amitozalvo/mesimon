//! T-1952: the hand rule's table, read off the real entry points. Each cell
//! of the rule's fact space is built as a board state; the writers say what
//! they admit and the phone's reads say what its page is offered. The table
//! in core was written by this probe before anything read the rule, and it
//! must keep saying what the entry points do.
//!
//! By default one cell of every row is probed, and one cell in `STRIDE`
//! besides. `MESIMON_HAND_RULE=full` probes every cell;
//! `MESIMON_HAND_RULE=write` probes every cell and writes the table.
use super::*;
use mesimon_core::person_hand::rule::table::{self, Cell, Outcome};
use mesimon_core::person_hand::rule::{Act, Acts, Facts, Kind, Last, Seat, Sent};
use mesimon_core::person_hand::{AnswerInput, OpenHand};
use std::collections::HashMap;
use uuid::Uuid;

const STRIDE: usize = 61;
const TABLE: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../mesimon-core/testdata/hand_rule_asks.tsv");
const HAND: &str = "h";
const REVISION: u64 = 5;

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
            b,
            ticket,
            asker,
            now,
        }
    }

    /// The board in the state `f` names, and the hand on it.
    fn lay(&mut self, f: &Facts) -> OpenHand {
        let d = &mut self.b.d;
        let known = !matches!(f.seat, Seat::Away | Seat::Sibling);
        let author = if known { self.asker } else { self.stranger };
        let mut seat = self.seat.clone();
        match f.seat {
            Seat::Parked => seat.state = SessionState::Sleeping,
            Seat::Idle => {
                seat.provenance = mesimon_core::board::Provenance::Adopted;
                seat.argv.clear();
            }
            Seat::Pane | Seat::Away | Seat::Sibling => {}
        }
        d.board.sessions[0] = seat;
        d.board.crown = f.crown.then_some(self.ticket);
        // A save on a shared seat asks the relay again who may connect; the
        // bed's answer stands for every cell.
        d.control.effective = Some([self.b.phone.id()].into());
        let state = d.team_state_for_test().as_mut().unwrap();
        state.role = if f.viewer { "viewer" } else { "owner" }.into();
        state.seat_presence.clear();
        let desk = self.desk.id().to_hex();
        state.verified_owners.remove(&desk);
        if !f.held {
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
                tickets: if f.seat == Seat::Sibling { vec![run] } else { Vec::new() },
                overflow: f.seat != Seat::Sibling,
            };
            state.seat_presence.insert(desk, presence);
        }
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
        let status = match table::columns()[1].1[table::cell(f)[1] as usize] {
            "unset" => "",
            word => word,
        };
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
            let recipient = match f.sent {
                Sent::Nowhere => serde_json::Value::Null,
                Sent::Current => serde_json::json!({"session": author, "conversation": self.now}),
                Sent::Moved => serde_json::json!({"session": author, "conversation": "left"}),
                Sent::Other => {
                    serde_json::json!({"session": Uuid::from_u128(7), "conversation": "theirs"})
                }
            };
            let response = serde_json::json!({
                "kind": kind, "text": reply_text(f, kind), "operation": self.operation,
                "revision": REVISION - if f.declined { 2 } else { 1 },
                "recipient": recipient, "queued_ms": 1, "sent_ms": 1,
            });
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
        let t = d.board.ticket_mut(self.ticket).unwrap();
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
        let gathered = self.b.d.hand_facts(self.ticket, &hand).expect("an ask");
        assert_eq!(&gathered, f, "the board as laid reads as other facts");
        // The bed still is a paired phone the writer takes words from: a
        // refusal below is the cell's, never a bed that drifted.
        let Principal::Paired { device, grant } = self.paired.clone() else { unreachable!() };
        let host = self.b.d.control.stored.as_ref().unwrap().host.to_hex();
        let origin = mesimon_core::person_hand::PairedHandOrigin { host, device, grant };
        let authority = self.b.d.paired_hand_authority(self.ticket, &origin);
        assert_eq!(authority == decisions::HandAuthority::Allowed, f.held && !f.viewer, "{f:?}");
        let tk = self.ticket.to_string();
        let (ticket, paired) = (self.ticket, self.paired.clone());
        let mut out = Outcome {
            v1_offer: self.offer(false),
            phone_offer: self.offer(true),
            ..Default::default()
        };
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
                out.board_admit = out.board_admit.with(act);
            }
            let (a, by) = (reply.clone(), paired.clone());
            if self.tries(|p| {
                let r = p.b.d.control_answer_hand(&by, &tk2, Uuid::new_v4(), a, true);
                matches!(r, Reply::HandDecision { .. })
            }) {
                out.phone_admit = out.phone_admit.with(act);
            }
            let (a, by, tk2) = (reply, paired.clone(), tk.clone());
            if act == Act::Answer
                && self.tries(|p| {
                    let r = p.b.d.control_answer_hand(&by, &tk2, Uuid::new_v4(), a, false);
                    matches!(r, Reply::HandDecision { .. })
                })
            {
                out.v1_admit = out.v1_admit.with(act);
            }
        }
        // Lower in both of its forms: by id alone, and with the revision.
        for revision in [None, Some(REVISION)] {
            if self.tries(|p| {
                let command = Command::LowerHandById { ticket, hand: HAND.into(), revision };
                matches!(p.local(command), Response::Ok)
            }) {
                out.board_admit = out.board_admit.with(Act::Lower);
            }
            let (by, tk2) = (paired.clone(), tk.clone());
            if self.tries(|p| {
                let r = p.b.d.control_browser_lower_hand(&by, &tk2, HAND, revision, None);
                matches!(r, Reply::Edited { .. })
            }) {
                out.phone_admit = out.phone_admit.with(Act::Lower);
                out.v1_admit = out.v1_admit.with(Act::Lower);
            }
        }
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
                out.phone_admit = out.phone_admit.with(act);
            }
        }
        out
    }
}

fn differences(cell: &Cell, table: &Outcome, real: &Outcome) -> Option<String> {
    let mut lines = Vec::new();
    for ((name, was), is) in Outcome::NAMES.iter().zip(table.sets()).zip(real.sets()) {
        if !is.beyond(was).is_empty() {
            lines.push(format!("{name} WIDENED by {:?}", is.beyond(was)));
        }
        if !was.beyond(is).is_empty() {
            lines.push(format!("{name} narrowed by {:?}", was.beyond(is)));
        }
    }
    (!lines.is_empty()).then(|| format!("{:?}: {}", table::facts(cell), lines.join("; ")))
}

#[test]
fn the_entry_points_do_what_the_hand_rule_table_says() {
    let mode = std::env::var("MESIMON_HAND_RULE").unwrap_or_default();
    let stride = if mode.is_empty() { STRIDE } else { 1 };
    let mut p = Probe::new();
    let mut cells: Vec<Cell> = table::cells().into_iter().step_by(stride).collect();
    if mode.is_empty() {
        let rows = table::parse(&std::fs::read_to_string(TABLE).unwrap());
        cells.extend(rows.iter().map(|(row, _)| table::first(row).expect("a row with no cell")));
    }
    let probed: HashMap<Cell, Outcome> =
        cells.iter().map(|c| (*c, p.probe(&table::facts(c)))).collect();
    // The bed really is a paired phone and a desk: every act is admitted
    // and offered somewhere, so a refusal in a cell is that cell's.
    let all = probed.values().fold(Outcome::default(), |all, o| Outcome {
        board_admit: all.board_admit.and(o.board_admit),
        v1_admit: all.v1_admit.and(o.v1_admit),
        v1_offer: all.v1_offer.and(o.v1_offer),
        phone_admit: all.phone_admit.and(o.phone_admit),
        phone_offer: all.phone_offer.and(o.phone_offer),
    });
    let replies = [Act::Answer, Act::Clarify, Act::Acknowledge, Act::Done, Act::Lower];
    let recovery = [Act::Resend, Act::Cancel, Act::Edit];
    let decision = Acts::of(&[Act::Answer, Act::Lower]);
    assert_eq!(all.board_admit, Acts::of(&replies));
    assert_eq!((all.v1_admit, all.v1_offer), (decision, decision));
    assert_eq!(all.phone_admit, Acts::of(&replies).and(Acts::of(&recovery)));
    assert_eq!(all.phone_offer, all.phone_admit.with(Act::Inspect));
    if mode == "write" {
        let rows = table::compress(&probed);
        let head = "# What the person may do with an open hand, by cell (T-1952). Written by\n\
                    # the daemon's probe of the real entry points (`MESIMON_HAND_RULE=write`);\n\
                    # never by hand. `*` is any value, `a|b` either. A change here is a change\n\
                    # to what the writers admit or the phone is offered: the person's\n\
                    # decision.\n";
        std::fs::write(TABLE, format!("{head}{}", table::render(&rows))).unwrap();
        eprintln!("{} cells in {} rows", probed.len(), rows.len());
        return;
    }
    let rows = table::expand(&table::parse(&std::fs::read_to_string(TABLE).unwrap()));
    let wrong: Vec<String> = probed
        .iter()
        .filter_map(|(c, real)| match rows.get(c) {
            Some(row) => differences(c, row, real),
            None => Some(format!("{:?}: no row", table::facts(c))),
        })
        .collect();
    assert!(wrong.is_empty(), "{} of {} cells:\n{}", wrong.len(), probed.len(), {
        let mut some = wrong.clone();
        some.sort();
        some.truncate(40);
        some.join("\n")
    });
}
