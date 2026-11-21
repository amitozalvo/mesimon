//! The named scripts: each of the 34 findings on the attempt at `b1fdedc2`,
//! the six sequences of the attack on plan v1, the items of the reads of v2
//! and v3, the boundaries, and the limits that were accepted and disclosed.
//!
//! A script is a list of world events. Every call it causes is judged by
//! the laws and the table, as in the explorer; a `see` adds what the
//! finding was about, in the person's or the crown's terms.
//!
//! **This file is the tester's.** A reviewer's finding arrives as a script
//! here or a row in `table.rs`. The model that writes the reducer does not
//! edit either.
//!
//! Names: `f<round>_<finding>` is a finding on the attempt; `a<n>` a
//! sequence of the attack on plan v1; `v2_<n>` and `v3_<n>` items of the
//! reads of those plans; `given_up_*` and `accepted_*` are outcomes the plan
//! disclosed and does not prevent, pinned so a change to them is seen.

use super::super::*;
use super::laws::{advance, Failure, Kind};
use super::world::{crown_session, crown_ticket, worker_session, Ak, Wd, World, W};
use super::Machine;

mod attack;
mod cold;
mod cold2;

pub enum S {
    Do(W),
    See(&'static str, fn(&World) -> bool),
}

pub struct Script {
    pub name: &'static str,
    pub start: fn() -> World,
    pub steps: Vec<S>,
}

/// Run one script. The failure's path is the events up to where it broke.
pub fn run<M: Machine + ?Sized>(m: &M, script: &Script) -> Result<(), Failure> {
    let mut world = (script.start)();
    let mut path = Vec::new();
    for step in &script.steps {
        match step {
            S::Do(ev) => {
                path.push(*ev);
                if !world.enabled(*ev) {
                    let detail = format!("`{}`: {ev:?} cannot happen here", script.name);
                    return Err(Failure { kind: Kind::Stuck, detail, path });
                }
                match advance(m, &world, *ev) {
                    Ok(after) => world = after,
                    Err((kind, detail)) => {
                        let detail = format!("`{}`: {detail}", script.name);
                        return Err(Failure { kind, detail, path });
                    }
                }
            }
            S::See(what, holds) => {
                if !holds(&world) {
                    let detail = format!("`{}`: expected {what}", script.name);
                    return Err(Failure { kind: Kind::See(what), detail, path });
                }
            }
        }
    }
    Ok(())
}

fn script(name: &'static str, steps: Vec<S>) -> Script {
    Script { name, start: World::start, steps }
}

fn from(name: &'static str, start: fn() -> World, steps: Vec<S>) -> Script {
    Script { name, start, steps }
}

fn see(what: &'static str, holds: fn(&World) -> bool) -> S {
    S::See(what, holds)
}

// What a script may look at.

fn told(w: &World) -> bool {
    let now = w.env().crown.and_then(|c| c.session);
    w.hand().is_some_and(|h| h.told.is_some() && h.told == now)
}

fn wake_owed(w: &World) -> bool {
    w.view().news.hand.is_some()
}

fn needs_person(w: &World) -> bool {
    w.view().needs_person
}

fn words(w: &World) -> &str {
    w.hand().map(|h| h.reason.as_str()).unwrap_or("")
}

fn done(w: &World) -> Option<&Done> {
    w.hands.hand_done.first()
}

/// The id of the first closed hand ever sent, for a look at `sent`.
fn done_id(w: &World) -> String {
    w.sent.first().map(|(id, _)| id.clone()).unwrap_or_default()
}

fn debt(w: &World) -> Option<DebtView> {
    w.view().debts.into_iter().next()
}

fn crown_now(w: &World) -> Option<Ulid> {
    w.crown.map(crown_ticket)
}

fn up_with_crown(w: &World) -> bool {
    w.with_crown() && !needs_person(w)
}

fn up_with_person(w: &World) -> bool {
    w.with_person() && needs_person(w)
}

/// A worker's hand the crown passed, on screen 0: the common opening.
fn passed(ak: Ak) -> Vec<S> {
    vec![
        S::Do(W::Raise(Wd::A, ak)),
        S::Do(W::CrownReads),
        S::Do(W::Pass),
        S::Do(W::Sees(0)),
        see("the passed hand is the person's", up_with_person),
    ]
}

/// The person's answer on screen 0, through its undo window.
fn answered() -> Vec<S> {
    vec![S::Do(W::Answer(0)), S::Do(W::ToBoundary), S::Do(W::Commit)]
}

/// The crown answers a plain hand; the words are owed to the worker.
fn crown_answered() -> Vec<S> {
    vec![
        S::Do(W::Raise(Wd::A, Ak::None)),
        S::Do(W::CrownReads),
        S::Do(W::CrownAnswer),
        see("the answer is owed to the worker", |w| {
            w.hand().is_none() && debt(w).is_some_and(|d| d.state == DebtState::Saved)
        }),
    ]
}

fn join(parts: Vec<Vec<S>>) -> Vec<S> {
    parts.into_iter().flatten().collect()
}

fn d(evs: &[W]) -> Vec<S> {
    evs.iter().map(|ev| S::Do(*ev)).collect()
}

pub fn all() -> Vec<Script> {
    use Ak::{None as Plain, Tick, YesNo};
    use Wd::{A, B};
    let mut scripts = vec![
        // ------------------------------------------------ round 1 -----
        script(
            "f1_01_a_crown_replaced_before_its_wake_does_not_keep_the_hand",
            join(vec![
                d(&[W::Raise(A, Plain), W::CrownMoves]),
                vec![see("it waits out the old crown's minute", |w| {
                    w.hand().is_some_and(|h| h.unable_since.is_some())
                })],
                d(&[W::ToBoundary]),
                vec![see("the new crown has it, untold, its wake owed", |w| {
                    w.hand().is_some_and(|h| h.crown == crown_now(w)) && !told(w) && wake_owed(w)
                })],
            ]),
        ),
        script(
            "f1_01_an_uncrowned_board_gives_the_hand_to_the_person",
            join(vec![
                d(&[W::Raise(A, Plain), W::Uncrown, W::ToBoundary]),
                vec![see("the person's, lit", up_with_person)],
            ]),
        ),
        script(
            "f1_02_a_crash_after_the_raise_still_owes_the_crown_its_wake",
            join(vec![
                d(&[W::Raise(A, Plain), W::Crash]),
                vec![see("with the crown and its wake owed", |w| up_with_crown(w) && wake_owed(w))],
            ]),
        ),
        script(
            "f1_03_news_of_a_keeps_as_words_when_b_goes_up",
            join(vec![
                passed(YesNo),
                answered(),
                d(&[W::Raise(B, YesNo)]),
                vec![see("the answer is still a's, in the person's words", |w| {
                    done(w).is_some_and(|x| x.reason == "a" && x.words == "yes" && x.owe_crown)
                        && words(w) == "b"
                })],
                d(&[W::Compose, W::CrownReceipt]),
                vec![see("the crown has read both, each as itself", |w| {
                    told(w) && w.hands.hand_done.iter().all(|x| !x.owe_crown)
                })],
            ]),
        ),
        script(
            "f1_04_crown_decides_is_accepted_wherever_it_is_offered",
            join(vec![
                passed(YesNo),
                vec![see("crown decides is offered", |w| w.view().hand.is_some_and(|h| h.back))],
                d(&[W::HandBack(0)]),
                vec![see("back with the crown, to be told it was returned", |w| {
                    up_with_crown(w) && !told(w) && w.view().news.returned
                })],
            ]),
        ),
        script(
            "f1_05_a_crown_whose_column_grants_no_tools_takes_no_hand",
            join(vec![
                d(&[W::CrownLosesTools, W::Raise(A, Plain)]),
                vec![see("the person's at once", up_with_person)],
                d(&[W::CrownLine(Plain)]),
                vec![see("its own line was refused", |w| words(w) == "a")],
            ]),
        ),
        script(
            "f1_06_given_up_an_answer_typed_in_a_pane_leaves_the_hand_up",
            join(vec![
                d(&[W::Raise(A, Plain), W::Compose, W::CrownReceipt, W::PaneWords, W::Crash]),
                vec![see("still up, with the crown that was told", |w| {
                    up_with_crown(w) && told(w)
                })],
                d(&[W::ToBoundary]),
                vec![see("and the person's after the crown's fifteen minutes", up_with_person)],
            ]),
        ),
        script(
            "f1_07_the_crown_is_told_the_persons_words_and_a_lost_sentence_goes_again",
            join(vec![
                passed(Plain),
                d(&[W::SendWords(0)]),
                vec![see("taken up, the words kept for the crown", |w| {
                    w.hand().is_none()
                        && done(w)
                            .is_some_and(|x| x.owe_crown && x.words == "typed through the board")
                })],
                d(&[W::Compose, W::SentenceLost, W::Compose, W::CrownReceipt]),
                vec![see("told once it was received", |w| w.hands.hand_done.is_empty())],
            ]),
        ),
        script(
            "f1_07_leaving_the_page_tells_the_crown_too",
            join(vec![
                passed(Plain),
                d(&[W::TurnEdge, W::TakeUp(0)]),
                vec![see("the crown is owed the news", |w| done(w).is_some_and(|x| x.owe_crown))],
            ]),
        ),
        script(
            "f1_08_a_protocol_1_raise_is_a_workers_plain_hand_every_call",
            join(vec![
                d(&[W::KeylessRaise(A), W::KeylessRaise(A)]),
                vec![see("the second call is a second hand, never a crown's line", |w| {
                    w.hand().is_some_and(|h| !h.crown_line && h.replaced.as_deref() == Some("a"))
                })],
            ]),
        ),
        script(
            "f1_09_every_surface_reads_one_owner",
            join(vec![
                d(&[W::Raise(A, Plain)]),
                vec![see("with the crown: nobody's count", |w| !needs_person(w))],
                d(&[W::CrownReads, W::Pass]),
                vec![see("passed: the person's count", needs_person)],
            ]),
        ),
        script(
            "f1_10_a_sentence_says_who_has_it_when_it_is_read",
            join(vec![
                d(&[W::Raise(A, Plain), W::Compose, W::CrownParks, W::ToBoundary]),
                vec![see("the person's now, and no sentence would name it", |w| {
                    up_with_person(w) && !wake_owed(w)
                })],
                d(&[W::CrownWakes, W::CrownReceipt]),
                vec![see("the old sentence marks nothing", |w| !told(w) && up_with_person(w))],
            ]),
        ),
        script(
            "f1_11_a_banner_held_for_a_hand_is_stale_once_it_is_handed_back",
            join(vec![
                passed(YesNo),
                d(&[W::HandBack(0)]),
                vec![see("another token, and not the person's", |w| {
                    w.hand().map(Raised::token) != w.screens[0].token && !needs_person(w)
                })],
            ]),
        ),
        script(
            "f1_12_a_ticket_with_no_agent_shows_its_hand",
            join(vec![
                d(&[W::WorkerGone, W::CrownLine(YesNo)]),
                vec![see("the crown's line, lit, on an agentless ticket", |w| {
                    w.view().hand.is_some_and(|h| h.from_crown) && needs_person(w)
                })],
            ]),
        ),
        // ------------------------------------------------ round 2 -----
        script(
            "f2_01_a_restart_erases_no_unanswered_question",
            join(vec![
                d(&[W::Raise(A, Plain), W::Compose, W::CrownReceipt, W::CrownAnswer]),
                d(&[W::Raise(B, Plain), W::Crash]),
                vec![see("b is up, untold, its wake owed", |w| {
                    words(w) == "b" && !told(w) && wake_owed(w)
                })],
            ]),
        ),
        script(
            "f2_01_a_board_notice_is_no_answer_at_a_restart_either",
            join(vec![
                d(&[W::Raise(A, Plain), W::Compose, W::CrownReceipt, W::Notice, W::Crash]),
                vec![see("still up, still told", |w| up_with_crown(w) && told(w))],
            ]),
        ),
        script(
            "f2_02_telling_of_a_is_not_telling_of_b",
            join(vec![
                d(&[W::Raise(A, Plain), W::Compose, W::CrownReceipt]),
                d(&[W::Raise(B, Plain), W::Crash, W::Crash]),
                vec![see("b is untold after two starts", |w| !told(w) && wake_owed(w))],
            ]),
        ),
        script(
            "f2_02_a_hand_handed_back_is_untold_after_a_crash",
            join(vec![
                d(&[W::Raise(A, YesNo), W::Compose, W::CrownReceipt, W::Pass, W::Sees(0)]),
                d(&[W::HandBack(0), W::Crash]),
                vec![see("with the crown, to be told it was returned", |w| {
                    up_with_crown(w) && !told(w) && w.view().news.returned
                })],
            ]),
        ),
        script(
            "f2_03_an_adopted_crown_takes_no_hand",
            join(vec![
                d(&[W::CrownAdopted, W::Raise(A, Plain)]),
                vec![see("the person's at once", up_with_person)],
            ]),
        ),
        script(
            "f2_04_a_return_of_a_does_not_return_b",
            join(vec![
                passed(YesNo),
                d(&[W::Raise(B, YesNo), W::CrownReads, W::Pass, W::HandBack(0)]),
                vec![see("b is still the person's", |w| words(w) == "b" && up_with_person(w))],
            ]),
        ),
        script(
            "f2_05_a_sentence_carrying_old_news_and_b_tells_b",
            join(vec![
                passed(Plain),
                d(&[W::TakeUp(0), W::Raise(B, Plain), W::Compose, W::CrownReceipt]),
                vec![see("b is told and stays the crown's", |w| {
                    told(w) && up_with_crown(w) && w.hands.hand_done.is_empty()
                })],
            ]),
        ),
        script(
            "f2_05_a_sentence_composed_for_a_does_not_tell_b",
            join(vec![
                d(&[W::Raise(A, Plain), W::Compose, W::Raise(B, Plain), W::CrownReceipt]),
                vec![see("b is untold and owed", |w| !told(w) && wake_owed(w))],
            ]),
        ),
        script(
            "f2_06_given_up_words_typed_while_the_daemon_was_down_end_nothing",
            join(vec![
                d(&[W::Raise(A, Plain), W::Crash, W::PaneWords]),
                vec![see("up, and the crown's wake still owed", |w| {
                    up_with_crown(w) && wake_owed(w)
                })],
            ]),
        ),
        script(
            "f2_07_the_crown_is_told_whoever_began_the_running_turn",
            join(vec![
                passed(Plain),
                d(&[W::TurnEdge, W::SendWords(0)]),
                vec![see("owed to the crown, with the words", |w| {
                    done(w).is_some_and(|x| x.owe_crown && !x.words.is_empty())
                })],
            ]),
        ),
        script(
            "f2_08_crown_decides_does_not_outlive_its_pass",
            join(vec![
                passed(YesNo),
                d(&[W::HandBack(0), W::CrownParks, W::ToBoundary, W::CrownWakes, W::Sees(0)]),
                vec![see("fallen to the person, and not offered again", |w| {
                    up_with_person(w) && w.view().hand.is_some_and(|h| !h.back)
                })],
                d(&[W::HandBack(0)]),
                vec![see("still the person's", up_with_person)],
            ]),
        ),
        script(
            "f2_08_a_crown_that_stops_watching_loses_the_offer",
            join(vec![
                passed(YesNo),
                d(&[W::CrownUnwatches]),
                vec![see("not offered", |w| w.view().hand.is_some_and(|h| !h.back))],
                d(&[W::HandBack(0)]),
                vec![see("still the person's", up_with_person)],
            ]),
        ),
        // ------------------------------------------------ round 3 -----
        script(
            "f3_01_every_field_survives_the_file",
            join(vec![
                d(&[W::ItemPerson, W::Raise(A, Ak::Pick), W::CrownReads, W::Pass, W::Sees(0)]),
                d(&[W::Answer(0), W::Crash]),
                vec![see("the pending answer is gone, the hand is not", |w| {
                    up_with_person(w) && w.hand().is_some_and(|h| h.pending.is_none())
                })],
                d(&[W::Sees(0), W::Answer(0), W::ToBoundary, W::Commit, W::Submit, W::Crash]),
                vec![see("the submitted answer is still owed", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Sent && x.words == "one")
                })],
            ]),
        ),
        script(
            "f3_02_a_delayed_notice_lowers_nothing_and_keeps_the_wake",
            join(vec![
                d(&[W::Raise(A, Plain), W::Notice, W::TurnEdge, W::Crash]),
                vec![see("up, and the crown's wake owed", |w| up_with_crown(w) && wake_owed(w))],
            ]),
        ),
        script(
            "f3_03_the_crown_cannot_lower_a_replacement_it_never_read",
            join(vec![
                d(&[W::Raise(A, Plain), W::Compose, W::CrownReceipt]),
                d(&[W::Raise(B, Plain), W::Raise(A, Plain), W::Lower]),
                vec![see("the third hand is up and untold", |w| {
                    words(w) == "a" && !told(w) && wake_owed(w)
                })],
            ]),
        ),
        script(
            "f3_03_the_same_words_raised_again_are_a_new_hand",
            join(vec![
                d(&[W::Raise(A, Plain), W::Compose, W::CrownReceipt, W::Raise(A, Plain)]),
                vec![see("untold, and it replaced the first", |w| {
                    !told(w) && w.hand().is_some_and(|h| h.replaced.as_deref() == Some("a"))
                })],
            ]),
        ),
        script(
            "f3_04_a_sentence_that_names_no_hand_tells_of_none",
            join(vec![
                d(&[W::Raise(A, Plain), W::Question, W::OtherNews]),
                vec![see("untold and owed", |w| !told(w) && wake_owed(w))],
            ]),
        ),
        script(
            "f3_05_given_up_a_hand_answered_only_in_a_pane_stays_up_until_one_act",
            join(vec![
                d(&[W::Raise(A, Plain), W::Compose, W::CrownReceipt, W::PaneWords, W::TurnEdge]),
                d(&[W::Crash]),
                vec![see("still up", up_with_crown)],
                d(&[W::Lower]),
                vec![see("down by the crown's one call", |w| w.hand().is_none())],
            ]),
        ),
        script(
            "f3_06_a_delayed_tap_cannot_act_on_the_next_question",
            join(vec![
                passed(YesNo),
                d(&[W::Raise(B, YesNo), W::CrownReads, W::Pass]),
                d(&[W::HandBack(0), W::Dismiss(0), W::Answer(0)]),
                vec![see("b is untouched", |w| {
                    words(w) == "b"
                        && up_with_person(w)
                        && w.hand().is_some_and(|h| h.pending.is_none())
                })],
            ]),
        ),
        script(
            "f3_07_the_crown_hears_the_answer_to_a_and_the_return_of_b_apart",
            join(vec![
                passed(YesNo),
                answered(),
                d(&[W::Raise(B, YesNo), W::CrownReads, W::Pass, W::Sees(0), W::HandBack(0)]),
                vec![see("a answered yes; b returned", |w| {
                    done(w).is_some_and(|x| x.reason == "a" && x.words == "yes")
                        && words(w) == "b"
                        && w.view().news.returned
                })],
            ]),
        ),
        script(
            "f3_08_a_crash_keeps_the_news_that_the_person_answered",
            join(vec![
                passed(YesNo),
                answered(),
                d(&[W::Crash]),
                vec![see("owed to the crown and to the worker", |w| {
                    done(w)
                        .is_some_and(|x| x.owe_crown && x.owe_worker.is_some() && x.words == "yes")
                })],
            ]),
        ),
        script(
            "f3_09_a_crown_launched_without_this_tool_contract_takes_no_hand",
            join(vec![
                d(&[W::CrownOldContract, W::Raise(A, Plain)]),
                vec![see("the person's at once", up_with_person)],
            ]),
        ),
        script(
            "f3_10_main_shows_a_crowns_hand_as_the_persons_and_it_returns_so",
            join(vec![
                d(&[W::Raise(A, Plain), W::Downgrade]),
                vec![see("the person's, lit, marked from before", |w| {
                    up_with_person(w) && w.hand().is_some_and(|h| h.legacy && h.reason == "a")
                })],
            ]),
        ),
        script(
            "f3_10_a_hand_main_kept_in_its_ledger_is_imported_once",
            join(vec![
                d(&[W::CrashWithLedger]),
                vec![see("the person's, lit, marked from before, by nobody named", |w| {
                    up_with_person(w) && w.hand().is_some_and(|h| h.legacy && h.by.is_empty())
                })],
                d(&[W::CrashWithLedger, W::Crash, W::Crash]),
                vec![see("one hand, after two more starts", |w| {
                    up_with_person(w) && words(w) == "from main"
                })],
            ]),
        ),
        script(
            "f3_11_an_old_shims_raise_is_never_a_crowns_line",
            join(vec![
                d(&[W::KeylessRaise(B)]),
                vec![see("a worker's hand", |w| w.hand().is_some_and(|h| !h.crown_line))],
            ]),
        ),
        from(
            "f3_12_a_banner_for_a_is_stale_once_the_crowns_line_replaces_it",
            World::no_crown,
            join(vec![
                d(&[W::Raise(A, Plain), W::Sees(0), W::CrownMoves, W::CrownLine(Plain)]),
                vec![see("another token, the crown's words, a remembered", |w| {
                    w.hand().map(Raised::token) != w.screens[0].token
                        && w.hand()
                            .is_some_and(|h| h.crown_line && h.replaced.as_deref() == Some("a"))
                })],
            ]),
        ),
        script(
            "f3_13_a_crowns_line_on_a_parked_worker_is_lit",
            join(vec![
                d(&[W::WorkerParks, W::CrownLine(YesNo)]),
                vec![see("the person's", up_with_person)],
            ]),
        ),
        script(
            "f3_13_crown_decides_stays_offered_while_a_dialog_is_open",
            join(vec![
                passed(YesNo),
                d(&[W::Question]),
                vec![see("offered", |w| w.view().hand.is_some_and(|h| h.back))],
            ]),
        ),
        script(
            "f3_14_a_hand_raised_under_a_parked_crown_is_the_persons",
            join(vec![
                d(&[W::CrownParks, W::Raise(A, Plain)]),
                vec![see("the person's at once", up_with_person)],
            ]),
        ),
        // ------------------------------- the attack on plan v1 -----
        script(
            "a1_the_same_words_with_another_ask_are_another_hand",
            join(vec![
                d(&[W::Raise(A, YesNo), W::Compose, W::CrownReceipt, W::Raise(A, Tick)]),
                vec![see("a tick, the person's", |w| {
                    up_with_person(w) && w.hand().is_some_and(Raised::is_tick)
                })],
                d(&[W::CrownAnswer]),
                vec![see("the crown's stale answer did not complete it", up_with_person)],
            ]),
        ),
        script(
            "a1_a_retry_after_its_hand_ended_makes_no_hand",
            join(vec![
                d(&[W::Raise(A, Plain), W::CrownReads, W::Lower, W::RetryRaise]),
                vec![see("no hand", |w| w.hand().is_none())],
            ]),
        ),
        script(
            "a1_a_retry_of_the_open_hand_changes_nothing",
            join(vec![
                d(&[W::Raise(A, Plain), W::Compose, W::CrownReceipt, W::RetryRaise]),
                vec![see("the same hand, still told", told)],
            ]),
        ),
        script(
            "a2_a_supervised_crown_takes_no_hand_and_sends_no_words",
            join(vec![
                d(&[W::Raise(A, Plain), W::CrownReads, W::CrownSupervised, W::CrownAnswer]),
                d(&[W::Pass, W::Lower]),
                vec![see("every call refused: the hand untouched, nothing owed", |w| {
                    w.hands.hand_done.is_empty() && w.hand().is_some_and(|h| h.rev == 0)
                })],
                d(&[W::Raise(B, Plain)]),
                vec![see("the new hand is the person's at once", up_with_person)],
            ]),
        ),
        script(
            "a2_a_hold_alone_makes_no_claim",
            join(vec![
                d(&[W::CrownUnwatches, W::Raise(A, Plain)]),
                vec![see("the person's at once", up_with_person)],
            ]),
        ),
        script(
            "a3_no_archive_but_the_persons_own_takes_a_ticket_with_a_hand",
            join(vec![
                d(&[W::CrownLine(YesNo), W::WorkerParks, W::BulkArchive, W::CrownArchive]),
                vec![see("still on the board, lit", |w| !w.archived && up_with_person(w))],
            ]),
        ),
        script(
            "a3_archive_anyway_covers_only_what_was_shown",
            join(vec![
                d(&[W::ItemPerson, W::Archive(0), W::ItemPerson, W::Archive(0)]),
                vec![see("asked again: the items changed", |w| !w.archived)],
                d(&[W::Archive(0)]),
                vec![see("archived", |w| w.archived)],
            ]),
        ),
        script(
            "a3_an_agent_cannot_tick_or_remove_the_persons_item",
            join(vec![
                d(&[W::ItemPerson, W::AgentRemoves, W::AgentTicks]),
                vec![see("one item, open", |w| {
                    w.hands.items.len() == 1 && w.hands.items[0].done_at.is_none()
                })],
            ]),
        ),
        script(
            "a4_yesterdays_tap_cannot_spend_todays_pass",
            join(vec![
                passed(YesNo),
                d(&[W::Sees(1), W::HandBack(1), W::CrownReads, W::Pass, W::HandBack(0)]),
                vec![see("still the person's", up_with_person)],
            ]),
        ),
        script(
            "a4_a_receipt_from_before_the_return_tells_nothing",
            join(vec![
                d(&[W::Raise(A, YesNo), W::Compose, W::CrownReads, W::Pass, W::Sees(0)]),
                d(&[W::HandBack(0), W::CrownReceipt]),
                vec![see("untold, the return still to be said", |w| {
                    !told(w) && w.view().news.returned
                })],
            ]),
        ),
        script(
            "a5_what_is_owed_names_its_conversation",
            join(vec![
                crown_answered(),
                d(&[W::Submit, W::Enqueue, W::DeliveryLost, W::TurnEdge, W::WorkerNew]),
                vec![see("still owed, and the person's to decide", |w| {
                    debt(w).is_some_and(|x| x.gone) && needs_person(w)
                })],
            ]),
        ),
        script(
            "a5_a_receipt_from_another_conversation_clears_nothing",
            join(vec![
                crown_answered(),
                d(&[W::Submit, W::Enqueue, W::WrongReceipt]),
                vec![see("still owed", |w| debt(w).is_some())],
                d(&[W::WorkerReceipt]),
                vec![see("cleared by its own", |w| debt(w).is_none())],
            ]),
        ),
        script(
            "a6_given_up_on_a_downgraded_board_a_tick_can_disappear",
            join(vec![
                d(&[W::Raise(A, Tick), W::DowngradeLowered]),
                vec![see("nothing is left of it, as disclosed", |w| w.hand().is_none())],
            ]),
        ),
        // ---------------------------------------- the read of v2 -----
        script(
            "v2_1_a_turn_edge_is_no_receipt",
            join(vec![
                crown_answered(),
                d(&[W::Submit, W::Enqueue, W::DeliveryLost, W::TurnEdge]),
                vec![see("sent, not confirmed", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Sent) && !needs_person(w)
                })],
                d(&[W::ToBoundary]),
                vec![see("unconfirmed: the person's key", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Unconfirmed) && needs_person(w)
                })],
            ]),
        ),
        script(
            "v2_2_a_retry_two_hands_late_makes_no_hand",
            join(vec![
                d(&[W::Raise(A, Plain), W::CrownReads, W::Lower]),
                d(&[W::Raise(B, Plain), W::CrownReads, W::Lower, W::RetryOlder]),
                vec![see("no hand", |w| w.hand().is_none())],
            ]),
        ),
        script(
            "v2_4_the_answer_to_a_crowns_line_goes_to_the_worker_and_the_crown",
            join(vec![
                d(&[W::CrownLine(YesNo), W::WorkerParks, W::Sees(0)]),
                answered(),
                vec![see("saved for the parked worker; the crown to be told", |w| {
                    done(w).is_some_and(|x| {
                        x.owe_crown
                            && x.owe_worker.as_ref().map(|o| o.session) == Some(worker_session(0))
                    }) && debt(w).is_some_and(|x| x.state == DebtState::Saved)
                        && !needs_person(w)
                })],
            ]),
        ),
        script(
            "v2_4_on_a_workerless_ticket_the_answer_goes_to_the_crown_only",
            join(vec![
                d(&[W::WorkerGone, W::CrownLine(YesNo), W::Sees(0)]),
                answered(),
                vec![see("the crown only", |w| {
                    done(w).is_some_and(|x| x.owe_crown && x.owe_worker.is_none())
                })],
            ]),
        ),
        script(
            "v2_5_a_submitted_answer_holds_bulk_and_crown_archive_at_once",
            join(vec![
                crown_answered(),
                d(&[
                    W::Submit,
                    W::Enqueue,
                    W::DeliveryLost,
                    W::WorkerParks,
                    W::BulkArchive,
                    W::CrownArchive,
                ]),
                vec![see("on the board, before it even reads unconfirmed", |w| {
                    !w.archived && debt(w).is_some_and(|x| x.state == DebtState::Sent)
                })],
            ]),
        ),
        from(
            "v2_7_an_undo_of_the_first_attempt_leaves_the_second",
            World::no_crown,
            join(vec![
                d(&[W::Raise(A, YesNo), W::Sees(0), W::Sees(1), W::Answer(0), W::Undo(0)]),
                d(&[W::Sees(1), W::Answer(1), W::Undo(0)]),
                vec![see("the second answer is still pending", |w| {
                    w.hand().and_then(|h| h.pending.as_ref()).is_some_and(|p| p.attempt == 1)
                })],
                d(&[W::Commit]),
                vec![see("and the first timer does not commit it", |w| w.hand().is_some())],
            ]),
        ),
        script(
            "v2_8_the_crowns_minute_does_not_start_again_at_a_restart",
            join(vec![
                d(&[W::Raise(A, Plain), W::CrownParks, W::BeforeBoundary, W::Crash, W::Crash]),
                vec![see("at 59.999 s, still the crown's", up_with_crown)],
                d(&[W::ToBoundary]),
                vec![see("at 60 s, the person's", up_with_person)],
            ]),
        ),
        script(
            "v2_8_a_park_and_wake_inside_the_minute_moves_nothing",
            join(vec![
                d(&[W::Raise(A, Plain), W::Compose, W::CrownReceipt, W::CrownParks]),
                d(&[W::BeforeBoundary, W::CrownWakes]),
                vec![see("still the crown's, still told, its minute forgotten", |w| {
                    up_with_crown(w)
                        && told(w)
                        && w.hand().is_some_and(|h| h.unable_since.is_none())
                })],
            ]),
        ),
        script(
            "v2_8_a_new_conversation_on_the_crown_ticket_has_been_told_nothing",
            join(vec![
                d(&[W::Raise(A, Plain), W::Compose, W::CrownReceipt, W::CrownSessionNew]),
                vec![see("its wake is owed", |w| !told(w) && wake_owed(w))],
                d(&[W::Compose, W::CrownReceipt]),
                vec![see("told", |w| w.hand().and_then(|h| h.told) == Some(crown_session(0, 1)))],
            ]),
        ),
        from(
            "v2_10_the_persons_archive_waits_for_a_pending_answer",
            World::no_crown,
            join(vec![
                d(&[W::Raise(A, YesNo), W::Sees(0), W::Answer(0), W::Archive(0)]),
                vec![see("on the board, the answer still pending", |w| {
                    !w.archived && w.hand().is_some_and(|h| h.pending.is_some())
                })],
            ]),
        ),
        // ---------------------------------------- the read of v3 -----
        script(
            "v3_1_accepted_on_codex_a_keystroke_between_read_back_and_enter_is_not_seen",
            join(vec![
                crown_answered(),
                d(&[W::Submit, W::Enqueue, W::ComposerSwap, W::WorkerReceipt]),
                vec![see("cleared, though the worker took other words: the named limit", |w| {
                    debt(w).is_none() && w.wrong_words
                })],
            ]),
        ),
        script(
            "v3_2_the_persons_archive_names_the_debts_it_drops",
            join(vec![
                crown_answered(),
                d(&[W::Submit, W::Enqueue, W::DeliveryLost, W::Archive(0)]),
                vec![see("first press: told what would be dropped", |w| {
                    !w.archived && w.screens[0].shown.as_ref().is_some_and(|s| s.debts.len() == 1)
                })],
                d(&[W::Raise(B, Plain), W::Archive(0)]),
                vec![see("a hand went up since: asked again", |w| !w.archived)],
                d(&[W::Archive(0)]),
                vec![see("archived; the hand ended, the sent answer dropped", |w| {
                    w.archived && w.hand().is_none() && debt(w).is_none()
                })],
            ]),
        ),
        script("v3_3_accepted_a_retry_older_than_sixteen_closed_hands_is_a_new_hand", {
            let mut steps = d(&[W::Raise(A, Plain), W::CrownReads, W::Lower]);
            for _ in 0..CLOSED_KEYS {
                steps.extend(d(&[W::Raise(B, Plain), W::CrownReads, W::Lower]));
            }
            steps.push(see("sixteen keys kept, the first is not one", |w| {
                w.hands.closed_keys.len() == CLOSED_KEYS && w.hand().is_none()
            }));
            steps.extend(d(&[W::RetryFirst]));
            steps.push(see("a new hand, visible to whoever it routes to", up_with_crown));
            steps
        }),
        from(
            "v3_4_an_answer_replayed_after_another_screens_undo_starts_nothing",
            World::no_crown,
            join(vec![
                d(&[W::Raise(A, YesNo), W::Sees(0), W::Answer(0), W::Sees(1), W::Undo(1)]),
                d(&[W::ReplayAnswer(0)]),
                vec![see("nothing pending", |w| w.hand().is_some_and(|h| h.pending.is_none()))],
            ]),
        ),
        script(
            "v3_5_a_ticket_with_an_item_is_schema_8_and_main_leaves_it",
            join(vec![
                d(&[W::ItemPerson, W::Raise(A, Plain)]),
                vec![see("schema 8: no older build reads it", |w| {
                    needs_schema_8(&w.disk) && !w.enabled(W::Downgrade)
                })],
            ]),
        ),
        script(
            "v3_6_a_pending_answer_wins_over_crown_decides",
            join(vec![
                passed(YesNo),
                d(&[W::Sees(1), W::Answer(0), W::HandBack(1)]),
                vec![see("still the person's, the answer pending", |w| {
                    up_with_person(w) && w.hand().is_some_and(|h| h.pending.is_some())
                })],
                d(&[W::ToBoundary, W::Commit]),
                vec![see("answered", |w| done(w).is_some_and(|x| x.ended == Ended::Answered))],
            ]),
        ),
        script(
            "v3_6_crown_decides_first_makes_the_answer_and_its_timer_stale",
            join(vec![
                passed(YesNo),
                d(&[W::Sees(1), W::HandBack(1), W::Answer(0)]),
                vec![see("with the crown, nothing pending", |w| {
                    up_with_crown(w) && w.hand().is_some_and(|h| h.pending.is_none())
                })],
            ]),
        ),
        // ------------------------------------------- boundaries -----
        from(
            "undo_window_2499_2500_2501",
            World::no_crown,
            join(vec![
                d(&[W::Raise(A, YesNo), W::Sees(0), W::Answer(0), W::BeforeBoundary, W::Commit]),
                vec![see("at 2,499 ms: pending", |w| {
                    w.hand().is_some_and(|h| h.pending.is_some())
                })],
                d(&[W::ToBoundary, W::Commit]),
                vec![see("at 2,500 ms: sent", |w| w.hand().is_none())],
                d(&[W::Raise(A, YesNo), W::Sees(0), W::Answer(0), W::ToBoundary, W::PastBoundary]),
                d(&[W::Commit]),
                vec![see("at 2,501 ms: sent", |w| w.hand().is_none())],
            ]),
        ),
        from(
            "undo_from_the_other_screen_sends_nothing",
            World::no_crown,
            join(vec![
                d(&[W::Raise(A, YesNo), W::Sees(0), W::Answer(0), W::ScreenGone(0)]),
                vec![see("a screen leaving cancels nothing", |w| {
                    w.hand().is_some_and(|h| h.pending.is_some())
                })],
                d(&[W::Sees(1), W::Undo(1), W::Commit]),
                vec![see("lit, nothing owed", |w| {
                    up_with_person(w) && w.hands.hand_done.is_empty()
                })],
            ]),
        ),
        script(
            "unconfirmed_at_30_seconds_not_before",
            join(vec![
                crown_answered(),
                d(&[W::Submit, W::Enqueue, W::ReceiptLost, W::BeforeBoundary]),
                vec![see("at 29.999 s: sent", |w| !needs_person(w))],
                d(&[W::ToBoundary]),
                vec![see("at 30 s: unconfirmed", needs_person)],
                d(&[W::Sees(0), W::Arrived(0)]),
                vec![see("the person says it arrived", |w| debt(w).is_none())],
            ]),
        ),
        script(
            "an_idle_crown_keeps_a_hand_fifteen_minutes",
            join(vec![
                d(&[W::Raise(A, Plain), W::Compose, W::CrownReceipt, W::BeforeBoundary]),
                vec![see("one millisecond short: the crown's", up_with_crown)],
                d(&[W::ToBoundary]),
                vec![see("at fifteen minutes: the person's", up_with_person)],
            ]),
        ),
        script(
            "a_clock_moved_back_gives_the_hand_to_the_person",
            join(vec![
                d(&[W::Raise(A, Plain), W::ClockBack]),
                vec![see("the person's", up_with_person)],
            ]),
        ),
        script(
            "the_board_sends_again_only_on_the_persons_key_and_marks_it",
            join(vec![
                crown_answered(),
                d(&[
                    W::Submit,
                    W::Enqueue,
                    W::DeliveryLost,
                    W::ToBoundary,
                    W::Sees(0),
                    W::Resend(0),
                ]),
                vec![see("unsent again, a repeat", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Saved && x.repeat)
                })],
                d(&[W::Submit, W::Enqueue, W::WorkerReceipt]),
                vec![see("received", |w| debt(w).is_none())],
            ]),
        ),
        script(
            "the_board_does_not_send_submitted_words_again_by_itself",
            join(vec![
                crown_answered(),
                d(&[W::Submit, W::Crash, W::Resubmit]),
                vec![see("sent once, and no repeat", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Sent && !x.repeat)
                })],
            ]),
        ),
        script(
            "a_received_sentence_acknowledges_only_the_news_it_named",
            join(vec![
                passed(Plain),
                d(&[W::TakeUp(0), W::Compose]),
                d(&[W::Raise(B, Plain), W::CrownReads, W::Pass, W::Sees(0), W::TakeUp(0)]),
                vec![see("two pieces of news owed", |w| {
                    w.hands.hand_done.iter().filter(|x| x.owe_crown).count() == 2
                })],
                d(&[W::CrownReceipt]),
                vec![see("the one it named is told, the other still owed", |w| {
                    w.hands.hand_done.len() == 1 && done(w).is_some_and(|x| x.reason == "b")
                })],
            ]),
        ),
        script(
            "a_crown_cannot_act_on_a_hand_that_is_with_another_crown",
            join(vec![
                d(&[W::Raise(A, Plain), W::CrownMoves, W::CrownReads]),
                d(&[W::Pass, W::Lower, W::CrownAnswer]),
                vec![see("still with the first crown, inside its minute", |w| {
                    w.hand().is_some_and(|h| h.crown == Some(crown_ticket(0)) && h.rev == 0)
                })],
            ]),
        ),
        script(
            "a_crowns_answer_must_fit_the_ask",
            join(vec![
                d(&[W::Raise(A, YesNo), W::CrownReads, W::CrownAnswerBad]),
                vec![see("refused: still up", up_with_crown)],
                d(&[W::CrownAnswer]),
                vec![see("answered yes", |w| done(w).is_some_and(|x| x.words == "yes"))],
            ]),
        ),
        from(
            "one_answer_is_pending_at_a_time",
            World::no_crown,
            join(vec![
                d(&[W::Raise(A, YesNo), W::Sees(0), W::Answer(0), W::Sees(1), W::Answer(1)]),
                vec![see("the first is the one pending", |w| {
                    w.hand().and_then(|h| h.pending.as_ref()).is_some_and(|p| p.attempt == 0)
                })],
            ]),
        ),
        from(
            "a_timer_for_a_replaced_hand_commits_nothing",
            World::no_crown,
            join(vec![
                d(&[W::Raise(A, YesNo), W::Sees(0), W::Answer(0), W::Raise(B, YesNo)]),
                d(&[W::Commit]),
                vec![see("b is up, nothing was sent", |w| {
                    words(w) == "b" && w.hands.hand_done.is_empty()
                })],
            ]),
        ),
        script(
            "a_sentence_read_by_a_conversation_that_is_gone_tells_nobody",
            join(vec![
                d(&[W::Raise(A, Plain), W::Compose, W::CrownSessionNew, W::CrownReceipt]),
                vec![see("untold, owed to the new conversation", |w| !told(w) && wake_owed(w))],
            ]),
        ),
        script(
            "words_are_not_sent_to_a_conversation_they_were_not_meant_for",
            join(vec![
                crown_answered(),
                d(&[W::WorkerNew, W::Submit]),
                vec![see("unsent, and the person's to decide", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Saved && x.gone)
                        && needs_person(w)
                })],
                d(&[W::Sees(0), W::Resend(0), W::Submit, W::Enqueue, W::WorkerReceipt]),
                vec![see("sent to the new one on the person's key", |w| debt(w).is_none())],
            ]),
        ),
        script(
            "with_no_worker_the_person_can_only_drop_saved_words",
            join(vec![
                crown_answered(),
                d(&[W::WorkerGone, W::Sees(0), W::Resend(0)]),
                vec![see("nobody to send to", |w| debt(w).is_some())],
                d(&[W::Sees(0), W::Drop(0)]),
                vec![see("dropped", |w| debt(w).is_none())],
            ]),
        ),
        script(
            "the_persons_keys_on_a_debt_wait_until_it_is_unconfirmed",
            join(vec![
                crown_answered(),
                d(&[W::Sees(0), W::Resend(0), W::Arrived(0), W::Drop(0)]),
                vec![see("saved words need no key", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Saved && !x.repeat)
                })],
                d(&[W::Submit, W::Enqueue, W::Sees(0), W::Resend(0), W::Arrived(0), W::Drop(0)]),
                vec![see("nor words just sent", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Sent)
                })],
                d(&[W::DeliveryLost, W::ToBoundary, W::Sees(0), W::Drop(0)]),
                vec![see("unconfirmed: dropped on the person's key", |w| debt(w).is_none())],
            ]),
        ),
        script(
            "a_receipt_that_comes_late_clears_nothing_it_does_not_name",
            join(vec![
                crown_answered(),
                d(&[W::Submit, W::Enqueue, W::ToBoundary, W::Sees(0), W::Resend(0)]),
                d(&[W::WorkerReceipt]),
                vec![see("unsent again on the person's key; the old receipt is refused", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Saved && x.repeat)
                })],
                d(&[W::Submit, W::Enqueue, W::ToBoundary, W::Sees(0), W::Arrived(0)]),
                d(&[W::WorkerReceipt]),
                vec![see("and a receipt after the person said it arrived finds nothing", |w| {
                    debt(w).is_none()
                })],
            ]),
        ),
        script(
            "naming_what_is_not_there_changes_nothing",
            join(vec![
                crown_answered(),
                d(&[W::ItemPerson, W::Ghost]),
                vec![see("the debt and the item are as they were", |w| {
                    debt(w).is_some() && w.hands.items.len() == 1
                })],
            ]),
        ),
        script(
            "the_person_unticks_either_item_an_agent_only_its_own",
            join(vec![
                d(&[W::ItemPerson, W::PersonUnticks, W::PersonTicks, W::PersonTicks]),
                d(&[W::AgentUnticks]),
                vec![see("the person's item is still ticked", |w| {
                    w.hands.items[0].done_at.is_some()
                })],
                d(&[W::PersonUnticks]),
                vec![see("open again", |w| w.hands.items[0].done_at.is_none())],
            ]),
        ),
        script(
            "an_archived_ticket_takes_no_raise_and_no_second_archive",
            join(vec![
                d(&[W::CrownArchive, W::BulkArchive, W::Archive(0), W::Raise(A, Plain)]),
                d(&[W::CrownLine(Plain), W::CrashWithLedger]),
                vec![see("archived, no hand: no raise, no line, no import", |w| {
                    w.archived && w.hand().is_none()
                })],
            ]),
        ),
        script(
            "a_retried_line_whose_hand_ended_makes_no_hand",
            join(vec![
                d(&[W::CrownLine(Plain), W::Sees(0), W::Dismiss(0), W::RetryLine]),
                vec![see("no hand", |w| w.hand().is_none())],
            ]),
        ),
        script(
            "the_person_cannot_act_on_a_hand_that_is_with_the_crown",
            join(vec![
                d(&[W::Raise(A, YesNo), W::Sees(0), W::Answer(0), W::TakeUp(0), W::Dismiss(0)]),
                vec![see("untouched, the crown's", |w| {
                    up_with_crown(w) && w.hand().is_some_and(|h| h.attempts == 0)
                })],
            ]),
        ),
        script(
            "a_plain_hand_takes_no_typed_answer_and_an_ask_no_other_kind",
            join(vec![
                passed(Plain),
                d(&[W::Answer(0)]),
                vec![see("nothing pending on a plain hand", |w| {
                    w.hand().is_some_and(|h| h.pending.is_none() && h.attempts == 0)
                })],
                d(&[W::Raise(B, YesNo), W::CrownReads, W::Pass, W::Sees(0), W::AnswerBad(0)]),
                vec![see("nor on an ask the answer does not fit", |w| {
                    w.hand().is_some_and(|h| h.pending.is_none() && h.attempts == 0)
                })],
            ]),
        ),
        script(
            "while_an_answer_is_pending_the_hand_ends_no_other_way",
            join(vec![
                passed(YesNo),
                d(&[W::Answer(0), W::TakeUp(0), W::Dismiss(0)]),
                vec![see("still pending", |w| w.hand().is_some_and(|h| h.pending.is_some()))],
                d(&[W::Undo(0), W::Undo(0)]),
                vec![see("undone once; the second undo finds nothing", up_with_person)],
            ]),
        ),
        script(
            "stale_acts_on_a_replaced_hand_change_nothing",
            join(vec![
                passed(YesNo),
                d(&[W::Answer(0), W::Raise(B, Plain), W::Undo(0), W::TakeUp(0), W::Pass]),
                vec![see("b is up, untouched, with the crown", |w| {
                    words(w) == "b" && up_with_crown(w) && w.hand().is_some_and(|h| h.rev == 0)
                })],
            ]),
        ),
        script(
            "a_ticket_with_nothing_unfinished_archives_at_the_first_press",
            join(vec![
                d(&[W::ItemAgent, W::AgentRemoves, W::Archive(0)]),
                vec![see("archived", |w| w.archived && w.hands.items.is_empty())],
            ]),
        ),
        from(
            "an_answer_to_a_parked_agent_is_saved_until_it_wakes",
            World::no_crown,
            join(vec![
                d(&[W::Raise(A, YesNo), W::WorkerParks, W::Sees(0)]),
                answered(),
                vec![see("saved, not lit, not sent", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Saved)
                        && !needs_person(w)
                        && !w.enabled(W::Submit)
                })],
                d(&[W::WorkerWakes, W::Submit, W::Enqueue, W::WorkerReceipt]),
                vec![see("delivered", |w| w.hands.hand_done.is_empty())],
            ]),
        ),
        script(
            "a_failed_save_changes_nothing",
            join(vec![
                d(&[W::SaveFails, W::Raise(A, Plain)]),
                vec![see("no hand", |w| w.hand().is_none())],
                d(&[W::RetryRaise]),
                vec![see("the retry lands it", up_with_crown)],
            ]),
        ),
        script(
            "what_is_not_an_event_changes_nothing",
            join(vec![
                d(&[W::Raise(A, Plain), W::Compose, W::CrownReceipt]),
                d(&[W::TurnEdge, W::Notice, W::Question, W::PaneWords, W::ScreenGone(0)]),
                vec![see("up, told", |w| up_with_crown(w) && told(w))],
            ]),
        ),
        script(
            "a_tick_is_the_persons_at_once_and_no_crown_answers_it",
            join(vec![
                d(&[W::Raise(A, Tick), W::CrownReads, W::CrownAnswer, W::Lower, W::Pass]),
                vec![see("the person's, untouched", |w| {
                    up_with_person(w) && w.hand().is_some_and(|h| h.rev == 0)
                })],
            ]),
        ),
        script(
            "an_ask_stays_lit_until_answered_or_dismissed",
            join(vec![
                passed(YesNo),
                d(&[W::TakeUp(0), W::SendWords(0)]),
                vec![see("still lit", up_with_person)],
                d(&[W::Dismiss(0)]),
                vec![see("dismissed", |w| w.hand().is_none())],
            ]),
        ),
        script(
            "a_crowns_line_is_one_hand_however_often_its_call_is_retried",
            join(vec![
                d(&[W::CrownLine(Plain), W::RetryLine, W::RetryLine]),
                vec![see("one hand, never replaced", |w| {
                    w.hand().is_some_and(|h| h.crown_line && h.replaced.is_none())
                })],
            ]),
        ),
        script(
            "items_hold_every_archive_but_the_persons_confirmed_one",
            join(vec![
                d(&[W::ItemAgent, W::CrownArchive, W::BulkArchive]),
                vec![see("held", |w| !w.archived)],
                d(&[W::AgentTicks, W::CrownArchive]),
                vec![see("its item done, archived", |w| w.archived)],
            ]),
        ),
        script(
            "a_saved_answer_goes_with_the_ticket_and_comes_back_with_it",
            join(vec![
                d(&[W::Raise(A, Plain), W::CrownReads, W::WorkerParks, W::CrownAnswer]),
                d(&[W::CrownArchive]),
                vec![see("archived with its unsent answer", |w| {
                    w.archived && debt(w).is_some_and(|x| x.state == DebtState::Saved)
                })],
                d(&[W::Restore, W::WorkerWakes, W::Submit, W::Enqueue, W::WorkerReceipt]),
                vec![see("delivered after the restore", |w| debt(w).is_none())],
            ]),
        ),
        // ------- the ruling on a crown's own line (2026-11-22) -----
        // Disputed in the fold, ruled for the script: the answer to a
        // crown's own line reaches that crown with or without a claim on the
        // ticket. Everything else waits for a claim, as the attack has it.
        script(
            "dispute_the_answer_to_a_crowns_own_line_reaches_it_after_it_stops_watching",
            join(vec![
                d(&[W::CrownLine(YesNo), W::Sees(0), W::CrownUnwatches]),
                answered(),
                vec![
                    see("the answer is owed to the crown that asked", |w| {
                        done(w).is_some_and(|x| {
                            x.owe_crown && x.words == "yes" && x.line_of == Some(crown_ticket(0))
                        })
                    }),
                    see("and a sentence to it would name that answer", |w| {
                        w.view().news.done.len() == 1
                    }),
                ],
                d(&[W::Compose, W::CrownReceipt, W::Crash]),
                vec![see("told once received: nothing more is owed to it", |w| {
                    w.hands.hand_done.iter().all(|x| !x.owe_crown)
                })],
            ]),
        ),
        script(
            "a_crown_without_a_claim_learns_its_own_lines_answer_and_no_other_outcome",
            join(vec![
                passed(Plain),
                d(&[W::SendWords(0)]),
                vec![see("a worker's hand, taken up: news owed to the crown", |w| {
                    done(w).is_some_and(|x| x.owe_crown && x.line_of.is_none())
                })],
                d(&[W::CrownLine(YesNo), W::Sees(0), W::CrownUnwatches]),
                answered(),
                vec![see("two outcomes owed; a sentence would name only its own line's", |w| {
                    let owed: Vec<&Done> =
                        w.hands.hand_done.iter().filter(|x| x.owe_crown).collect();
                    let named = w.view().news.done;
                    owed.len() == 2
                        && named.len() == 1
                        && owed.iter().any(|x| x.line_of.is_some() && x.id == named[0])
                        && w.view().news.hand.is_none()
                })],
                d(&[W::Compose, W::CrownReceipt, W::Crash]),
                vec![see("the other outcome is still owed and still not offered", |w| {
                    w.hands.hand_done.iter().filter(|x| x.owe_crown).count() == 1
                        && w.hands.hand_done.iter().all(|x| !x.owe_crown || x.line_of.is_none())
                        && w.view().news.done.is_empty()
                })],
                d(&[W::CrownWatches]),
                vec![see("with the claim back, it is offered", |w| w.view().news.done.len() == 1)],
            ]),
        ),
        script(
            "a_sentence_naming_another_outcome_acknowledges_nothing_without_a_claim",
            join(vec![
                passed(Plain),
                d(&[W::SendWords(0), W::Compose, W::CrownUnwatches, W::CrownReceipt]),
                vec![see("still owed: the receipt came from a crown with no claim", |w| {
                    done(w).is_some_and(|x| x.owe_crown)
                })],
            ]),
        ),
        script(
            "a_replaced_crown_is_owed_a_lines_answer_only_by_its_claim",
            join(vec![
                d(&[W::CrownLine(YesNo), W::Sees(0), W::CrownMoves]),
                answered(),
                vec![see("the new crown watches: told as of any outcome", |w| {
                    done(w).is_some_and(|x| x.owe_crown && x.line_of == Some(crown_ticket(0)))
                        && w.view().news.done.len() == 1
                })],
                d(&[W::CrownMoves, W::CrownLine(YesNo), W::Sees(0), W::CrownUnwatches]),
                d(&[W::CrownMoves]),
                answered(),
                vec![see("a new crown with no claim is owed nothing of another's line", |w| {
                    w.hands.hand_done.iter().filter(|x| x.owe_crown).count() == 1
                })],
            ]),
        ),
        // ------------------ what slice 1's tests let through -----
        script(
            "an_item_added_under_an_id_the_ticket_has_is_refused",
            join(vec![
                d(&[W::ItemPerson, W::ItemAgain]),
                vec![see("one item, the person's, as it was", |w| {
                    w.hands.items.len() == 1
                        && w.hands.items[0].by == ItemBy::Person
                        && w.hands.items_rev == 1
                })],
            ]),
        ),
        script(
            "provisional_items_off_the_board_take_a_tick_and_no_add",
            join(vec![
                d(&[W::ItemAgent, W::Archive(0), W::Archive(0)]),
                vec![see("archived by the person, its item open", |w| {
                    w.archived && w.hands.items.len() == 1
                })],
                d(&[W::ItemPerson, W::ItemAgent]),
                vec![see("no item is added off the board", |w| w.hands.items.len() == 1)],
                d(&[W::AgentTicks, W::PersonUnticks, W::PersonTicks]),
                vec![see("a tick is taken, and lights nothing", |w| {
                    w.hands.items[0].done_at.is_some() && !needs_person(w)
                })],
                d(&[W::AgentRemoves]),
                vec![see("and a remove", |w| w.hands.items.is_empty())],
            ]),
        ),
        script(
            "a_key_that_is_the_empty_string_is_no_key",
            join(vec![
                d(&[W::EmptyKeyRaise(A), W::EmptyKeyRaise(A)]),
                vec![see("each call is a hand; none is kept as a key", |w| {
                    w.hand().is_some_and(|h| h.key.is_empty() && h.replaced.as_deref() == Some("a"))
                        && w.hands.closed_keys.is_empty()
                })],
            ]),
        ),
        // ------------- the adapter's steps as separate events -----
        script(
            "a_crash_between_saving_submitted_and_sending_sends_nothing_by_itself",
            join(vec![
                crown_answered(),
                d(&[W::Submit, W::Crash]),
                vec![see("saved as submitted; nothing went on the road, nothing will", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Sent)
                        && w.sent.is_empty()
                        && !w.enabled(W::Enqueue)
                        && !w.enabled(W::Submit)
                })],
                d(&[W::ToBoundary]),
                vec![see("unconfirmed: the person's key", needs_person)],
                d(&[W::Sees(0), W::Resend(0), W::Submit, W::Enqueue, W::WorkerReceipt]),
                vec![see("sent once, on the person's key, marked a repeat", |w| {
                    debt(w).is_none() && w.sent == [(done_id(w), true)]
                })],
            ]),
        ),
        script(
            "an_act_that_lands_before_an_owed_settle_meets_the_record_as_it_stands",
            join(vec![
                d(&[W::Raise(A, Plain), W::CrownReads, W::CrownParks, W::BeforeBoundary]),
                d(&[W::SaveFails, W::ToBoundary]),
                vec![see("the minute is up; the move could not be saved and is owed", |w| {
                    w.with_crown() && w.settle_owed
                })],
                d(&[W::Pass]),
                vec![see(
                    "the parked crown's call is refused; the same tick moves the hand",
                    |w| {
                        up_with_person(w)
                            && !w.settle_owed
                            && w.hand().is_some_and(|h| h.passed_by.is_none())
                    },
                )],
            ]),
        ),
        script(
            "a_settle_whose_save_failed_is_made_at_a_later_tick",
            join(vec![
                d(&[W::Raise(A, Plain), W::CrownParks, W::BeforeBoundary]),
                d(&[W::SaveFails, W::ToBoundary]),
                vec![see("owed", |w| w.with_crown() && w.settle_owed)],
                d(&[W::CrownWakes]),
                vec![see("the crown woke before the tick: the hand never left it", |w| {
                    up_with_crown(w) && !w.settle_owed
                })],
                d(&[W::CrownParks, W::ToBoundary, W::SaveFails, W::Tick]),
                vec![see("moved in time; a tick with nothing to save is no failure", |w| {
                    up_with_person(w) && !w.settle_owed
                })],
            ]),
        ),
    ];
    scripts.extend(attack::cases());
    scripts.extend(cold::cases());
    scripts
}

/// The cold read's checks of what leaves no trace in the world, on one
/// machine.
pub fn observations(machine: &dyn Machine) {
    cold::observations(machine);
}
