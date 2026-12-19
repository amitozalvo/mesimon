//! T-1952: the board's own offer in the hand rule's table, read off the
//! board's client. Each cell of the ask space is laid as the board and the
//! team state a client is sent; the page's hints, the rows of the hand it
//! opens and the reply its answer field sends say what the person is
//! offered there. The daemon's probe writes the table's other columns
//! (what the writers admit, what the phone is offered) and this one writes
//! `board.offer` beside them.
//!
//! By default one cell of every row is probed, and one cell in `STRIDE`
//! besides. `MESIMON_HAND_RULE=full` probes every cell;
//! `MESIMON_HAND_RULE=write` probes every cell and writes the column.
use super::phase2_answers::{snapshot, Page};
use super::*;
use crate::app::hand_answers::{Act as Row, Step};
use mesimon_core::person_hand::rule::table::{self, ask, Cell, Outcome};
use mesimon_core::person_hand::rule::{Act, Acts, Facts, Hand, Kind, Last, Seat, Sent};
use serde_json::{json, Value};
use std::collections::HashMap;

const STRIDE: usize = 61;
const HAND: &str = "h";
const REVISION: u64 = 5;
/// The asker's conversation, as `snapshot` seats it.
const NOW: &str = "cat-51";

fn table_path() -> String {
    format!("{}/../mesimon-core/testdata/hand_rule_asks.tsv", env!("CARGO_MANIFEST_DIR"))
}

/// The board and the team state of a client in the state `f` names, the
/// hand first on its ticket.
fn lay(f: &Facts) -> (Board, mesimon_core::team::TeamInfo) {
    let ticket = ulid_n(5);
    let known = !matches!(f.seat, Seat::Away | Seat::Sibling);
    let author = if known { uuid_n(51) } else { uuid_n(999) };
    let conversation = match (f.conversation, f.same) {
        (false, _) => "",
        (true, true) => NOW,
        (true, false) => "an-earlier-conversation",
    };
    let ask = match f.kind {
        Kind::Plain => Value::Null,
        Kind::Decision => json!({"kind": "decision", "options": ["QA", "Review"]}),
        Kind::DecisionOdd => json!({"kind": "decision", "options": ["QA"]}),
        Kind::DecisionEmpty => json!({"kind": "decision"}),
        Kind::Question => json!({"kind": "question"}),
        Kind::Notice => json!({"kind": "notice"}),
        Kind::Step => json!({"kind": "step"}),
        Kind::Unknown => json!({"kind": "riddle"}),
    };
    let status = f.status.as_str();
    let mut hand = json!({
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
    let mut hands = Vec::new();
    if let Some(kind) = kind {
        let operation = uuid_n(77);
        let recipient = match f.sent {
            Sent::Nowhere => Value::Null,
            Sent::Current => json!({"session": author, "conversation": NOW}),
            Sent::Moved => json!({"session": author, "conversation": "left"}),
            Sent::Other => json!({"session": uuid_n(7), "conversation": "theirs"}),
        };
        let text = if kind == "done" { "I’ve done it" } else { "QA" };
        let mut response = json!({
            "kind": kind, "text": text, "operation": operation,
            "revision": REVISION - if f.declined { 2 } else { 1 },
            "recipient": recipient, "queued_ms": 1, "sent_ms": 1,
        });
        if f.phoned {
            response["paired"] = json!({"host": "aa", "grant": "g", "device": "bb"});
        }
        hand["responses"] = json!([response]);
        hand["operations"] = json!([{
            "operation": operation,
            "request": json!(["send", [{"id": HAND}]]).to_string(),
            "receipt": {"status": if f.declined { "not_sent" } else { "queued" }},
        }]);
        if !f.alone {
            // The same send answered a second hand, still open.
            hands.push(json!({
                "id": "other", "by": format!("agent:{author}"), "at_ms": 2, "reason": "And?",
                "revision": REVISION, "status": status, "conversation": conversation,
                "ask": {"kind": "question", "why": "Also waiting."},
                "responses": [response],
            }));
        }
    }
    hands.insert(0, hand);
    let mut b = snapshot(hands);
    let seat = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    match f.seat {
        Seat::Parked => seat.state = SessionState::Sleeping,
        Seat::Idle => {
            seat.provenance = mesimon_core::board::Provenance::Adopted;
            seat.argv.clear();
        }
        Seat::Pane | Seat::Away | Seat::Sibling => {}
    }
    b.crown = f.crown.then_some(ticket);
    let mut team = crate::app::shared_team_fixture();
    let shared = team.board.as_mut().unwrap();
    if f.viewer {
        shared.role = "viewer".into();
    }
    // What the daemon tells its client of a ticket it does not hold: the
    // run where a sibling names it, and the hand's ticket either way.
    if !f.held {
        shared.hands_elsewhere = vec![ticket.to_string()];
    }
    if f.seat == Seat::Sibling {
        shared.remote_runs = vec![mesimon_core::team::TeamRemoteRun {
            ticket: ticket.to_string(),
            device: "5a".repeat(16),
            host: "Studio".into(),
            awake: true,
        }];
    }
    (b, team)
}

/// What the board's page offers the person on the hand `f` names: its
/// hints, the rows of the hand Enter opens, and the reply its answer field
/// sends.
fn offer(f: &Facts) -> Acts {
    let (board, team) = lay(f);
    let mut p = Page::new(board, (80, 24));
    p.app.team = team;
    p.frame();
    let hand = p.app.board.ticket(ulid_n(5)).unwrap().open_hands[0].clone();
    let gathered = p.app.hand_rule(ulid_n(5), &hand);
    assert_eq!(gathered, Hand::Ask(f.clone()), "the board as laid reads as other facts");
    let mut acts = Acts::NONE;
    for hint in p.app.hand_hints() {
        if std::ptr::eq(hint, &crate::app::LOWER_HAND) {
            acts = acts.with(Act::Lower);
        } else if (hint.hint)(&p.app.ctx()) == "ask agent" {
            acts = acts.with(Act::Clarify);
        }
    }
    p.enter();
    let mut writes = false;
    if let Some((s, h)) = p.app.sheet_hand().filter(|(s, _)| !s.read) {
        for row in p.app.sheet_rows(s, h) {
            acts = match row.act {
                Row::Choose(_) | Row::Reply => acts.with(Act::Answer),
                Row::GotIt => acts.with(Act::Acknowledge),
                Row::Done => acts.with(Act::Done),
                Row::Lower => acts.with(Act::Lower),
                Row::Resend => acts.with(Act::Resend),
                Row::CancelUndelivered => acts.with(Act::Cancel),
                Row::Clarify => acts.with(Act::Clarify),
                Row::Review | Row::Close => acts,
            };
        }
        writes = s.step == Step::Write;
    }
    if writes {
        // The answer field: what Enter sends of its words.
        p.typed("x");
        p.enter();
        for write in p.writes() {
            let kind = write["answers"][0]["kind"].as_str().unwrap_or_else(|| panic!("{write}"));
            let act = Act::ALL.iter().find(|a| a.word() == kind);
            acts = acts.with(*act.unwrap_or_else(|| panic!("{kind}")));
        }
    }
    acts
}

/// The board's client offers what the table's `board.offer` says, in every
/// probed cell; `MESIMON_HAND_RULE=write` writes the column instead.
#[test]
fn the_board_offers_what_the_hand_rule_table_says() {
    let space = table::asks();
    let mode = std::env::var("MESIMON_HAND_RULE").unwrap_or_default();
    let path = table_path();
    let text = std::fs::read_to_string(&path).unwrap();
    let stride = if mode.is_empty() { STRIDE } else { 1 };
    let mut cells: Vec<Cell> = space.cells().into_iter().step_by(stride).collect();
    if mode.is_empty() {
        let rows = space.parse(&text);
        cells.extend(rows.iter().map(|(row, _)| space.first(row).expect("a row with no cell")));
    }
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(8));
    let started = std::time::Instant::now();
    let probed: HashMap<Cell, Outcome> = std::thread::scope(|scope| {
        let shares: Vec<_> = (0..threads)
            .map(|share| {
                let cells = &cells;
                scope.spawn(move || {
                    let mine = cells.iter().skip(share).step_by(threads);
                    let each = mine.map(|c| {
                        let mut out = Outcome::default();
                        out[ask::BOARD_OFFER] = offer(&table::facts(c));
                        (*c, out)
                    });
                    each.collect::<Vec<_>>()
                })
            })
            .collect();
        shares.into_iter().flat_map(|share| share.join().unwrap()).collect()
    });
    eprintln!("asks: {} cells probed in {:.1?}", probed.len(), started.elapsed());
    let slots = [ask::BOARD_OFFER];
    if mode == "write" {
        let rows = space.compress(&space.merged(&text, &slots, &probed));
        std::fs::write(&path, space.file(&rows)).unwrap();
        eprintln!("asks: {} cells in {} rows", probed.len(), rows.len());
        return;
    }
    let mut wrong = space.strays(&text, &slots, &probed);
    let total = wrong.len();
    wrong.truncate(40);
    assert!(wrong.is_empty(), "{total} of {} cells:\n{}", probed.len(), wrong.join("\n"));
}
