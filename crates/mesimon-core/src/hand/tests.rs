//! The hand's tests, written before its rules (T-1421, slice 0).
//!
//! | File | What it is | Whose |
//! |---|---|---|
//! | `table.rs` | The expected outcome of every event in every state class | The tester's |
//! | `scripts.rs` | The 34 findings and the reviewers' sequences, by name | The tester's |
//! | `laws.rs` | The invariants over one transition, and the judges | The tester's |
//! | `world.rs` | Screens, clock, transport and disk, each its own event | The tester's |
//! | `explore.rs` | Every order to a depth; fixed-seed walks; the replay | The tester's |
//! | `twin.rs` | The table executed, and seeded with one fault at a time | The tester's |
//! | `frozen.rs` | Main's reader and writer of a hand, at `2caadfb0` | Frozen |
//!
//! The commands (each from the repository's root):
//!
//! ```sh
//! # The fast run: the table against the laws on every script and a shallow
//! # search, and every seed caught. Part of `cargo ut`.
//! cargo test -p mesimon-core --lib hand::
//!
//! # The reducer against both oracles. RED until slice 1 writes the bodies.
//! cargo test -p mesimon-core --lib hand::tests::production -- --ignored
//!
//! # One seed, with the failure it must produce and its shortest replay.
//! cargo test -p mesimon-core --lib hand::tests::seed::stale_rev_accepted -- --nocapture
//!
//! # Exhaustive depth and the long walks.
//! cargo test -p mesimon-core --release --lib hand::tests::hand_deep -- --ignored --nocapture
//!
//! # Unique states, transitions and time by depth.
//! cargo test -p mesimon-core --release --lib hand::tests::measure -- --ignored --nocapture
//! ```

mod explore;
mod frozen;
mod laws;
mod scripts;
mod table;
mod twin;
mod world;

use super::*;
use laws::{Failure, Kind};
use twin::{Seed, Twin};
use world::World;

/// Anything the oracles can judge: the reducer, the table, a seeded twin.
pub trait Machine {
    fn name(&self) -> String;
    fn apply(&self, hands: &Hands, event: &Event, env: &Env) -> Result<Applied, Refusal>;
    fn view(&self, hands: &Hands, env: &Env) -> View;
    /// The daemon's part, save then commit, done wrong (a twin's seed).
    fn commits_failed_save(&self) -> bool {
        false
    }
    /// The daemon's part, save "submitted" then send, done in the other
    /// order (a twin's seed).
    fn sends_before_saving(&self) -> bool {
        false
    }
    /// The daemon's part, asking `may_send` before a dispatch goes on the
    /// road, left out (a twin's seed).
    fn sends_unchecked(&self) -> bool {
        false
    }
}

/// `hand::apply` and `hand::view`: what ships.
struct Production;

impl Machine for Production {
    fn name(&self) -> String {
        "hand::apply".into()
    }

    fn apply(&self, hands: &Hands, event: &Event, env: &Env) -> Result<Applied, Refusal> {
        super::apply(hands, event, env)
    }

    fn view(&self, hands: &Hands, env: &Env) -> View {
        super::view(hands, env)
    }
}

/// How deep the fast run searches every order of the core alphabet. Fixed
/// from `measure` (2026-11-21, this machine, a debug build, 27 events):
/// depth 5 is 13,439 distinct worlds and 2 s; depth 6 is 73,126 and about
/// 13 s.
const FAST_DEPTH: usize = 5;
const NO_BUDGET: u128 = u128::MAX;

/// Every script, then the search. The first failure, if any.
fn hunt<M: Machine + ?Sized>(m: &M, depth: usize) -> Option<(Failure, World)> {
    for script in scripts::all() {
        if let Err(failure) = scripts::run(m, &script) {
            return Some((failure, (script.start)()));
        }
    }
    let start = World::start();
    let (_, failure) = explore::search(m, &start, &explore::core(), depth, NO_BUDGET);
    failure.map(|f| (f, start))
}

fn must_pass<M: Machine + ?Sized>(m: &M, found: Option<(Failure, World)>) {
    if let Some((failure, start)) = found {
        panic!("\n{}", failure.report(m, &start));
    }
}

// ------------------------------------------------------- the fast run -----

#[test]
fn the_table_passes_every_script() {
    let table = Twin(None);
    let mut failures = Vec::new();
    for script in scripts::all() {
        if let Err(failure) = scripts::run(&table, &script) {
            failures.push(failure.report(&table, &(script.start)()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Receipts and refusals, which leave no trace in the world a script can
/// look at: the cold read's rulings 4, 5, 9, 14, 17 and 18.
#[test]
fn the_table_gives_the_receipts_and_refusals_the_rulings_name() {
    scripts::observations(&Twin(None));
}

#[test]
fn the_table_holds_the_laws_on_every_order_to_the_fast_depth() {
    let table = Twin(None);
    let start = World::start();
    let (_, failure) = explore::search(&table, &start, &explore::core(), FAST_DEPTH, NO_BUDGET);
    must_pass(&table, failure.map(|f| (f, start)));
}

#[test]
fn the_table_holds_the_laws_with_no_crown() {
    let table = Twin(None);
    let start = World::no_crown();
    let (_, failure) = explore::search(&table, &start, &explore::core(), FAST_DEPTH, NO_BUDGET);
    must_pass(&table, failure.map(|f| (f, start)));
}

#[test]
fn script_names_are_unique_and_every_finding_has_one() {
    let names: Vec<&str> = scripts::all().iter().map(|s| s.name).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), names.len(), "two scripts share a name");
    let findings = (1..=12)
        .map(|n| format!("f1_{n:02}"))
        .chain((1..=8).map(|n| format!("f2_{n:02}")))
        .chain((1..=14).map(|n| format!("f3_{n:02}")))
        .chain((1..=6).map(|n| format!("a{n}_")));
    for prefix in findings {
        assert!(names.iter().any(|n| n.starts_with(&prefix)), "no script for {prefix}");
    }
}

#[test]
fn every_row_is_reached_by_a_named_script() {
    // A row nothing reaches is a row nothing tests.
    struct Reached<'a>(&'a std::cell::RefCell<std::collections::BTreeSet<&'static str>>);
    impl Machine for Reached<'_> {
        fn name(&self) -> String {
            "the table".into()
        }
        fn apply(&self, hands: &Hands, event: &Event, env: &Env) -> Result<Applied, Refusal> {
            match table::expected(hands, event, env) {
                Ok(v) => {
                    self.0.borrow_mut().extend(v.rows.iter().copied());
                    v.outcome
                }
                Err(_) => Err(Refusal::NotBuilt),
            }
        }
        fn view(&self, hands: &Hands, env: &Env) -> View {
            table::view_of(hands, env)
        }
    }
    let seen = std::cell::RefCell::new(std::collections::BTreeSet::new());
    let m = Reached(&seen);
    for script in scripts::all() {
        if let Err(failure) = scripts::run(&m, &script) {
            panic!("\n{}", failure.report(&m, &(script.start)()));
        }
    }
    let missed: Vec<&str> =
        table::ROWS.iter().map(|r| r.name).filter(|n| !seen.borrow().contains(n)).collect();
    assert!(missed.is_empty(), "rows no script reaches: {missed:?}");
}

#[test]
fn row_names_are_unique() {
    let mut names: Vec<&str> = table::ROWS.iter().map(|r| r.name).collect();
    let all = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), all);
}

/// Invariant 2, on every combination of the crown's facts: a hand goes to
/// the crown exactly where the crown's call on it is admitted.
#[test]
fn one_predicate_routes_a_hand_and_admits_the_crowns_call() {
    let table = Twin(None);
    let crown = world::crown_ticket(0);
    for bits in 0u8..128 {
        let on = |n: u8| bits & (1 << n) != 0;
        let terms = CrownTerms {
            started: on(0),
            watches: on(1),
            autonomous: on(2),
            tools: on(3),
            spawned: on(4),
            contract: on(5),
            live: on(6),
        };
        let env = Env {
            now: world::START,
            on_board: true,
            worker: Some(world::worker_session(0)),
            worker_parked: false,
            crown: Some(Crown { ticket: crown, session: Some(world::crown_session(0, 0)), terms }),
        };
        let routed = route(None, &env).0 == HandTo::Crown;
        assert_eq!(routed, env.crown.as_ref().is_some_and(crown_can_act), "{terms:?}");
        let line = Event::CrownLine {
            id: "h1".into(),
            key: None,
            by: crown,
            session: world::crown_session(0, 0),
            words: "line".into(),
            ask: None,
        };
        let admitted = table.apply(&Hands::default(), &line, &env).is_ok();
        assert_eq!(admitted, routed, "{terms:?}");
    }
}

/// Invariant 10: a full record reads back equal through the ticket file's
/// own format, and every number in it fits that format (finding 3.1).
#[test]
fn a_full_record_reads_back_equal() {
    let hands = Hands {
        items_rev: 3,
        raised: Some(Raised {
            at: "@1795291738".into(),
            by: format!("agent:{}", world::worker_session(0)),
            reason: "which one?".into(),
            id: "01M7ZX7T58PWPV36YPG4S776EW".into(),
            key: "k1".into(),
            worker: Some(world::worker_session(0)),
            to: HandTo::Crown,
            crown: Some(world::crown_ticket(0)),
            rev: 4,
            since: world::START,
            told: Some(world::crown_session(0, 1)),
            unable_since: Some(world::START + 1),
            passed_by: None,
            returned: true,
            back_spent: true,
            crown_line: false,
            line_of: None,
            legacy: true,
            attempts: 2,
            replaced: Some("the one before".into()),
            ask: world::ask(world::Ak::Pick),
            pending: Some(Pending { attempt: 1, words: "one".into(), at: world::START }),
        }),
        closed_keys: vec![ClosedKey { key: "k0".into(), id: "h0".into(), ended: Ended::Lowered }],
        hand_done: vec![Done {
            id: "h9".into(),
            reason: "earlier".into(),
            ended: Ended::Answered,
            by: Closer::Person,
            road: None,
            line_of: Some(world::crown_ticket(1)),
            words: "yes".into(),
            owe_crown: true,
            owe_worker: Some(Debt {
                session: world::worker_session(1),
                rev: 2,
                submitted_at: Some(world::START),
                repeat: true,
            }),
        }],
        items: vec![Item {
            id: "i1".into(),
            text: "post the notes".into(),
            by: ItemBy::Person,
            done_at: Some(world::START),
        }],
    };
    let text = world::to_file(&hands).expect("serializes");
    assert_eq!(world::from_file(&text).expect("reads"), hands, "{text}");
    assert!(text.contains("schema_version = 8"), "{text}");
    // An empty record is an empty table, and reads back.
    let empty = world::to_file(&Hands::default()).expect("serializes");
    assert_eq!(world::from_file(&empty).expect("reads"), Hands::default(), "{empty}");
}

/// Invariant 10, the other direction: main's own file, as it stands on a
/// board today, reads as a person's hand with no id, which a load names.
#[test]
fn mains_own_hand_reads_as_the_persons() {
    let main = "schema_version = 7\n\n[ticket.raised]\nat = \"@1795291738\"\n\
                by = \"agent:00000000-0000-0000-0000-000000005700\"\nreason = \"which one?\"\n";
    let hands = world::from_file(main).expect("reads");
    let h = hands.raised.expect("a hand");
    assert_eq!((h.to, h.reason.as_str(), h.id.as_str()), (HandTo::Person, "which one?", ""));
    let (first_read, saved) = frozen::through_main(main, false).expect("main reads its own");
    assert_eq!(first_read.as_deref(), Some("which one?"));
    assert_eq!(
        world::from_file(&saved).expect("reads").raised.map(|h| h.reason),
        Some("which one?".into())
    );
}

#[test]
fn check_names_the_invariant_a_bad_record_breaks() {
    let env = World::start().env();
    let crown = world::crown_ticket(0);
    let good = Raised {
        reason: "a".into(),
        id: "h1".into(),
        to: HandTo::Crown,
        crown: Some(crown),
        since: env.now,
        ..Raised::default()
    };
    let broken = |h: Raised, env: &Env| -> Vec<u8> {
        let hands = Hands { raised: Some(h), ..Hands::default() };
        check(&hands, env, Some(&Named::new())).into_iter().map(|v| v.inv).collect()
    };
    assert!(broken(good.clone(), &env).is_empty());
    // 1: with a crown that cannot act, and no minute counted.
    let mut parked = env.clone();
    if let Some(c) = parked.crown.as_mut() {
        c.terms.live = false;
    }
    assert_eq!(broken(good.clone(), &parked), [1]);
    // 13: past fifteen minutes.
    let late = Env { now: env.now + CROWN_IDLE_MS, ..env.clone() };
    assert_eq!(broken(good.clone(), &late), [13]);
    // 3: told, and no sentence named it.
    let told = Raised { told: Some(world::crown_session(0, 0)), ..good.clone() };
    assert_eq!(broken(told, &env), [3]);
    // 8: a tick with a crown.
    let tick = Raised { ask: world::ask(world::Ak::Tick), ..good.clone() };
    assert!(broken(tick, &env).contains(&8));
    // 0: a person's hand carrying a crown's marks.
    let muddled =
        Raised { to: HandTo::Person, crown: None, returned: true, back_spent: true, ..good };
    assert_eq!(broken(muddled, &env), [0]);
}

// ---------------------------------------------- the twin's seeds -----

/// One test per seed: the fault must be caught, and by the oracle named.
/// `Law(n)` and `Inv(n)` are the plan's invariant n; `Row` is the table
/// alone, where no invariant is broken and the outcome is still wrong.
mod seed {
    use super::*;

    fn caught(seed: Seed, by: Kind) {
        let twin = Twin(Some(seed));
        let Some((failure, start)) = hunt(&twin, FAST_DEPTH) else {
            panic!("{seed:?} was not caught: a hole in the oracles");
        };
        let report = failure.report(&twin, &start);
        println!("{report}");
        assert_eq!(failure.kind, by, "{seed:?} was caught, by another oracle:\n{report}");
    }

    #[test]
    fn words_as_identity() {
        caught(Seed::WordsAsIdentity, Kind::Law(4));
    }

    #[test]
    fn told_by_any_delivery() {
        caught(Seed::ToldByAnyDelivery, Kind::Law(3));
    }

    #[test]
    fn turn_edge_ends_hand() {
        caught(Seed::TurnEdgeEndsHand, Kind::Law(6));
    }

    #[test]
    fn turn_edge_clears_debt() {
        caught(Seed::TurnEdgeClearsDebt, Kind::Law(7));
    }

    #[test]
    fn unguarded_lower() {
        caught(Seed::UnguardedLower, Kind::Law(4));
    }

    #[test]
    fn blanket_ack() {
        caught(Seed::BlanketAck, Kind::Law(7));
    }

    #[test]
    fn commit_on_failed_save() {
        caught(Seed::CommitOnFailedSave, Kind::Save);
    }

    #[test]
    /// Since "crown decides" is once per hand, the first script this seed
    /// meets refuses the stale tap anyway, for another reason: the table's
    /// row sees the wrong refusal before any law sees a change.
    fn stale_rev_accepted() {
        caught(Seed::StaleRevAccepted, Kind::Row("hand_back.stale"));
    }

    #[test]
    fn undo_by_token_alone() {
        caught(Seed::UndoByTokenAlone, Kind::Law(14));
    }

    #[test]
    fn grace_restarts_at_load() {
        caught(Seed::GraceRestartsAtLoad, Kind::Law(13));
    }

    #[test]
    fn submitted_twice() {
        caught(Seed::SubmittedTwice, Kind::Law(16));
    }

    #[test]
    fn pass_forgets_its_crown() {
        caught(Seed::PassForgetsItsCrown, Kind::Row("pass.to_person"));
    }

    #[test]
    fn late_retry_resurrects() {
        caught(Seed::LateRetryResurrects, Kind::Law(15));
    }

    #[test]
    fn supervised_crown_acts() {
        caught(Seed::SupervisedCrownActs, Kind::Law(2));
    }

    #[test]
    fn archive_ignores_debt() {
        caught(Seed::ArchiveIgnoresDebt, Kind::Law(12));
    }

    #[test]
    fn crown_line_owes_author() {
        caught(Seed::CrownLineOwesAuthor, Kind::Law(7));
    }

    #[test]
    fn pick_always_first() {
        caught(Seed::PickAlwaysFirst, Kind::Row("answer.pending"));
    }

    #[test]
    fn hold_by_wall_clock() {
        caught(Seed::HoldByWallClock, Kind::Row("commit.ends_and_owes"));
    }

    #[test]
    fn resend_to_unseen() {
        caught(Seed::ResendToUnseen, Kind::Law(7));
    }

    /// The adapter's fault, not the reducer's: the scripts are written for
    /// the right order of its two steps, so this seed is hunted by the
    /// search alone, over the six events that matter.
    #[test]
    fn sends_before_saving() {
        use world::{Ak, Wd, W};
        let twin = Twin(Some(Seed::SendsBeforeSaving));
        let alphabet = [
            W::Raise(Wd::A, Ak::None),
            W::CrownReads,
            W::CrownAnswer,
            W::Submit,
            W::Enqueue,
            W::Crash,
        ];
        let start = World::start();
        let (_, failure) = explore::search(&twin, &start, &alphabet, 6, NO_BUDGET);
        let failure = failure.expect("sending before saving was not caught");
        let report = failure.report(&twin, &start);
        println!("{report}");
        assert_eq!(failure.kind, Kind::Law(16), "{report}");
        // And with the right order the same search finds nothing.
        let (_, failure) = explore::search(&Twin(None), &start, &alphabet, 6, NO_BUDGET);
        must_pass(&Twin(None), failure.map(|f| (f, start)));
    }

    #[test]
    fn no_claim_still_acks() {
        caught(Seed::NoClaimStillAcks, Kind::Law(7));
    }

    #[test]
    fn second_pass_renews_hand_back() {
        caught(Seed::SecondPassRenewsHandBack, Kind::Row("pass.to_person"));
    }

    #[test]
    fn crown_lowers_an_ask() {
        caught(Seed::CrownLowersAnAsk, Kind::Law(8));
    }

    #[test]
    fn crown_change_restarts_idle() {
        caught(Seed::CrownChangeRestartsIdle, Kind::Law(13));
    }

    #[test]
    fn settle_leaves_submission_ahead() {
        caught(
            Seed::SettleLeavesSubmissionAhead,
            Kind::Row("settle.restamps_a_submission_the_clock_fell_behind"),
        );
    }

    #[test]
    fn load_dates_to_epoch() {
        caught(Seed::LoadDatesToEpoch, Kind::Law(13));
    }

    #[test]
    fn any_crown_session_acts() {
        caught(Seed::AnyCrownSessionActs, Kind::Law(2));
    }

    #[test]
    fn stale_debt_acts() {
        caught(Seed::StaleDebtActs, Kind::Law(5));
    }

    #[test]
    fn sends_unchecked() {
        caught(Seed::SendsUnchecked, Kind::Law(16));
    }

    #[test]
    fn every_seed_has_its_test() {
        assert_eq!(twin::SEEDS.len(), 29);
    }
}

// ------------------------------------------------- the reducer -----

/// The reducer against both oracles. Ignored, and red, until slice 1
/// writes `hand::apply` and `hand::view`:
/// `cargo test -p mesimon-core --lib hand::tests::production -- --ignored`
mod production {
    use super::*;

    #[test]
    #[ignore = "slice 1: hand::apply and hand::view have no bodies yet"]
    fn passes_every_script() {
        let all = scripts::all();
        let mut red = Vec::new();
        for script in &all {
            if let Err(failure) = scripts::run(&Production, script) {
                // Each script's own reason, on its line: before slice 1 it
                // is the same for all, `refused: NotBuilt`.
                let why: Vec<&str> = failure.detail.lines().map(str::trim).collect();
                println!("RED   {}", why.join(" | "));
                red.push((failure, (script.start)()));
            } else {
                println!("green {}", script.name);
            }
        }
        if let Some((failure, start)) = red.first() {
            panic!(
                "\n{} of {} scripts are red. The first:\n{}",
                red.len(),
                all.len(),
                failure.report(&Production, start)
            );
        }
    }

    #[test]
    #[ignore = "slice 1: the reducer follows the contract's last round behind this gate"]
    fn gives_the_receipts_and_refusals_the_rulings_name() {
        scripts::observations(&Production);
    }

    #[test]
    #[ignore = "slice 1: hand::apply and hand::view have no bodies yet"]
    fn holds_on_every_order_to_the_fast_depth() {
        for start in [World::start(), World::no_crown()] {
            let (_, failure) =
                explore::search(&Production, &start, &explore::core(), FAST_DEPTH, NO_BUDGET);
            must_pass(&Production, failure.map(|f| (f, start)));
        }
    }

    #[test]
    #[ignore = "slice 1: hand::apply and hand::view have no bodies yet"]
    fn routes_and_admits_by_one_predicate() {
        let crown = world::crown_ticket(0);
        for bits in 0u8..128 {
            let on = |n: u8| bits & (1 << n) != 0;
            let terms = CrownTerms {
                started: on(0),
                watches: on(1),
                autonomous: on(2),
                tools: on(3),
                spawned: on(4),
                contract: on(5),
                live: on(6),
            };
            let session = world::crown_session(0, 0);
            let env = Env {
                now: world::START,
                on_board: true,
                worker: Some(world::worker_session(0)),
                worker_parked: false,
                crown: Some(Crown { ticket: crown, session: Some(session), terms }),
            };
            let line = Event::CrownLine {
                id: "h1".into(),
                key: None,
                by: crown,
                session,
                words: "line".into(),
                ask: None,
            };
            let admitted = super::super::apply(&Hands::default(), &line, &env).is_ok();
            assert_eq!(admitted, env.crown.as_ref().is_some_and(crown_can_act), "{terms:?}");
        }
    }
}

// ------------------------------------------- depth and long walks -----

/// Exhaustive depth and the long walks:
/// `cargo test -p mesimon-core --release --lib hand::tests::hand_deep -- --ignored --nocapture`
mod hand_deep {
    use super::*;

    /// Set from `measure` (2026-11-21, a release build): every order of the
    /// 27 core events to depth 8 is 1,637,410 distinct worlds and 75 s.
    /// Depth 7 is 361,143 and 13 s.
    const DEEP_DEPTH: usize = 8;
    /// And of all 100 events: depth 4 is 179,567 worlds and 5 s; depth 5 is
    /// past 1.5 million and did not finish in its minute.
    const DEEP_FULL_DEPTH: usize = 4;

    #[test]
    #[ignore = "minutes: run by its own filter, once per slice"]
    fn the_table_on_every_order_of_the_core_alphabet() {
        let table = Twin(None);
        for start in [World::start(), World::no_crown()] {
            let (levels, failure) =
                explore::search(&table, &start, &explore::core(), DEEP_DEPTH, NO_BUDGET);
            println!("{levels:?}");
            must_pass(&table, failure.map(|f| (f, start)));
        }
    }

    #[test]
    #[ignore = "minutes: run by its own filter, once per slice"]
    fn the_table_on_every_order_of_everything() {
        let table = Twin(None);
        let start = World::start();
        let (levels, failure) =
            explore::search(&table, &start, &explore::full(), DEEP_FULL_DEPTH, NO_BUDGET);
        println!("{levels:?}");
        must_pass(&table, failure.map(|f| (f, start)));
    }

    #[test]
    #[ignore = "minutes: run by its own filter, once per slice"]
    fn the_table_on_ten_thousand_walks_of_forty() {
        let table = Twin(None);
        for (start, seed) in [(World::start(), 0x5EED), (World::no_crown(), 0xC0FFEE)] {
            let failure = explore::walk(&table, &start, &explore::full(), 10_000, 40, seed);
            must_pass(&table, failure.map(|f| (f, start)));
        }
    }

    #[test]
    #[ignore = "slice 1: hand::apply and hand::view have no bodies yet"]
    fn the_reducer_on_all_three() {
        let start = World::start();
        let (_, failure) =
            explore::search(&Production, &start, &explore::core(), DEEP_DEPTH, NO_BUDGET);
        must_pass(&Production, failure.map(|f| (f, start.clone())));
        let (_, failure) =
            explore::search(&Production, &start, &explore::full(), DEEP_FULL_DEPTH, NO_BUDGET);
        must_pass(&Production, failure.map(|f| (f, start.clone())));
        let failure = explore::walk(&Production, &start, &explore::full(), 10_000, 40, 0x5EED);
        must_pass(&Production, failure.map(|f| (f, start)));
    }
}

/// Unique states, transitions and time by depth, before any budget is fixed:
/// `cargo test -p mesimon-core --release --lib hand::tests::measure -- --ignored --nocapture`
#[test]
#[ignore = "a measurement, not a check"]
fn measure() {
    let table = Twin(None);
    for (name, alphabet) in [("core", explore::core()), ("full", explore::full())] {
        println!("\n{name} alphabet, {} events, from a board with a crown", alphabet.len());
        println!("{:>5} {:>12} {:>14} {:>10}", "depth", "new states", "transitions", "ms");
        let (levels, failure) = explore::search(&table, &World::start(), &alphabet, 12, 60_000);
        assert!(failure.is_none(), "the table fails");
        for l in &levels {
            let cut = if l.cut { "  (cut by the budget: a lower bound)" } else { "" };
            println!("{:>5} {:>12} {:>14} {:>10}{cut}", l.depth, l.states, l.transitions, l.ms);
        }
        let states: usize = levels.iter().map(|l| l.states).sum();
        println!("{} distinct worlds in all", states + 1);
    }
    let began = std::time::Instant::now();
    let failure = explore::walk(&table, &World::start(), &explore::full(), 10_000, 40, 0x5EED);
    assert!(failure.is_none());
    println!("\n10,000 walks of 40 events: {} ms", began.elapsed().as_millis());
}
