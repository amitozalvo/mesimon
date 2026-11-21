//! Scenarios read from Plan v3 independently of the expected-outcome table.
use super::super::{twin::Twin, Production};
use super::*;
use Ak::{None as Plain, YesNo};
use Wd::{A, B};

fn check_script(case: Script) {
    let machines: [&dyn Machine; 2] = [&Production, &Twin(None)];
    let mut failures = Vec::new();
    for machine in machines {
        if let Err(failure) = run(machine, &case) {
            failures.push(failure.report(machine, &(case.start)()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// A few observations (a refusal or a retry receipt) leave no trace in World.
// Read the same command result from both machines before comparing it to the plan.
fn both<T: std::fmt::Debug + PartialEq>(observe: impl Fn(&dyn Machine) -> T) -> T {
    let actual = observe(&Production);
    assert_eq!(actual, observe(&Twin(None)), "production and the table disagree");
    actual
}

fn play(machine: &dyn Machine, events: &[W]) -> World {
    let mut world = World::start();
    for &event in events {
        assert!(world.enabled(event), "{event:?} cannot happen here");
        world = advance(machine, &world, event).unwrap();
    }
    world
}

fn receipt(machine: &dyn Machine, w: &World, event: W) -> Receipt {
    let step = w.step(machine, event);
    let effects = &step.calls[0].result.as_ref().unwrap().effects;
    let [Effect::Receipt(r)] = effects.as_slice() else { panic!("expected one raise receipt") };
    r.clone()
}

// Plan v3 §1: “The person can hand a passed hand back once.”
#[test]
#[ignore = "crown ruling: once per hand or once per pass"]
fn dispute_a_second_pass_does_not_renew_handback() {
    check_script(script(
        "second pass on the same hand",
        join(vec![
            passed(YesNo),
            d(&[W::HandBack(0), W::CrownReads, W::Pass, W::Crash, W::Sees(1)]),
            vec![see("the second pass has spent the offer", |w| !w.view().hand.unwrap().back)],
            d(&[W::HandBack(1)]),
            vec![see("the same ask still waits for the person", up_with_person)],
        ]),
    ));
}

// Plan v3 §1 D3: “A hand with an ask ends only by its answer, a dismiss key, or a newer hand.”
#[test]
#[ignore = "crown ruling: does the crown's Lower count as the dismiss key?"]
fn dispute_crown_lower_on_an_unanswered_ask() {
    check_script(script(
        "lower an unanswered ask",
        join(vec![
            d(&[W::Raise(A, YesNo), W::CrownReads, W::Lower]),
            vec![see("an ask still has an owner", up_with_crown)],
        ]),
    ));
}

// Plan v3 §3.13: “After D and one Settle a hand is the person's.”
#[test]
#[ignore = "crown ruling: does switching crown tickets renew the fifteen minutes?"]
fn dispute_changing_crowns_extends_the_idle_deadline() {
    check_script(script(
        "one hand continuously held by crowns",
        join(vec![
            d(&[W::Raise(A, Plain), W::CrownMoves, W::ToBoundary]),
            vec![see("after one minute the second crown owns it", |w| {
                w.hand().is_some_and(|h| h.crown == Some(crown_ticket(1)))
            })],
            d(&[W::BeforeBoundary]),
            vec![see("the original deadline has passed and the person owns it", |w| {
                w.now - super::super::world::START >= CROWN_IDLE_MS && up_with_person(w)
            })],
        ]),
    ));
}

// Plan v3 §2: “Key, id and outcome of the last 16 closed hands”.
#[test]
#[ignore = "crown ruling: do protocol-1 closures age out an old keyed call?"]
fn dispute_keyless_closures_age_out_an_old_key() {
    let mut steps = d(&[W::Raise(A, Plain), W::CrownReads, W::Lower]);
    for _ in 0..CLOSED_KEYS {
        steps.extend(d(&[W::KeylessRaise(B), W::CrownReads, W::Lower]));
    }
    steps.extend(d(&[W::RetryFirst]));
    steps.push(see("the retry is older than sixteen closures and raises a fresh A", |w| {
        up_with_crown(w) && words(w) == "a"
    }));
    check_script(script("keyed retry behind sixteen keyless closures", steps));
}

// Plan v3 §2: “unconfirmed” is “a `submitted_at` older than 30 s”.
#[test]
#[ignore = "crown ruling: what does a future submission timestamp mean?"]
fn dispute_rolling_back_the_clock_immediately_offers_resend() {
    check_script(script(
        "wall clock corrected just after submission",
        join(vec![
            crown_answered(),
            d(&[W::Submit, W::ClockBack]),
            vec![see("the fresh submission is still inside its receipt window", |w| {
                debt(w).is_some_and(|d| d.state == DebtState::Sent) && !needs_person(w)
            })],
        ]),
    ));
}

// Plan v3 §2: “Resend, Arrived, Drop(done id)” — “unconfirmed, or the named session is gone”.
#[test]
#[ignore = "crown ruling: which personal choices remain for an unsent answer to a gone session?"]
fn dispute_arrived_for_a_saved_answer_whose_worker_is_gone() {
    check_script(script(
        "it arrived after the original worker left",
        join(vec![
            crown_answered(),
            d(&[W::WorkerGone, W::Sees(0), W::Arrived(0)]),
            vec![see("the person's explicit acknowledgment clears the gone need", |w| {
                debt(w).is_none() && !needs_person(w)
            })],
        ]),
    ));
}

// Archive ruling 2, Plan v3 §3.12: “its confirmation is bound to what was shown
// (debts as well as items).”
#[test]
#[ignore = "crown ruling: does a changed recipient need a fresh archive confirmation?"]
fn dispute_archive_confirmation_after_resend_to_another_worker() {
    check_script(script(
        "archive armed for the original recipient",
        join(vec![
            crown_answered(),
            d(&[W::Submit, W::Enqueue, W::Archive(0)]),
            vec![see("archive was armed for the submitted debt", |w| {
                w.screens[0].shown.as_ref().is_some_and(|s| s.debts.len() == 1)
            })],
            d(&[W::WorkerNew, W::Sees(1), W::Resend(1), W::Submit, W::Enqueue, W::Archive(0)]),
            vec![see("fresh submission to the replacement still awaits confirmation", |w| {
                !w.archived && debt(w).is_some_and(|d| d.state == DebtState::Sent)
            })],
        ]),
    ));
}

// Plan v3 §1 D12: “The person's own archive of a ticket with unfinished business
// is allowed after it names what is dropped”.
#[test]
#[ignore = "crown ruling: does hiding an unresolved need that survives restore need confirmation?"]
fn dispute_archive_hides_a_gone_workers_need_on_the_first_press() {
    check_script(script(
        "archive over a lit, unsent answer",
        join(vec![
            crown_answered(),
            d(&[W::WorkerGone]),
            vec![see("the answer is unfinished and needs the person", |w| {
                w.view().unfinished && needs_person(w)
            })],
            d(&[W::Archive(0)]),
            vec![see("the lost-recipient need stays visible until confirmation", |w| {
                !w.archived && needs_person(w) && w.screens[0].shown.is_some()
            })],
        ]),
    ));
}

// Plan v3 §1 step 3: “Short items hold archive”; §6: “no surface recomputes.”
#[test]
#[ignore = "crown ruling: must the shared view expose the item-only archive hold?"]
fn dispute_an_open_item_holds_archive_in_the_view() {
    check_script(script(
        "read the archive hold of an item-only ticket",
        join(vec![
            d(&[W::ItemPerson, W::CrownArchive]),
            vec![see("the shared archive hold agrees with the actual refusal", |w| {
                !w.archived && w.view().unfinished
            })],
        ]),
    ));
}

// Plan v3 §3.17: “Before the first command, every hand that exists only in main's
// ledger is on its ticket as the person's”.
#[test]
#[ignore = "crown ruling: does a ledger entry on an archived ticket survive until restore?"]
fn dispute_import_keeps_the_archived_tickets_ledger_hand_for_restore() {
    check_script(script(
        "upgrade before restoring a ticket",
        join(vec![
            d(&[W::BulkArchive, W::CrashWithLedger, W::Restore]),
            vec![see("the restored ticket shows the pre-upgrade hand", |w| {
                up_with_person(w) && words(w) == "from main"
            })],
        ]),
    ));
}

// Plan v3 §2 defines since as “when this owner got it”; §6 includes age in the shared view.
#[test]
#[ignore = "crown ruling: which age should a hand in main's ticket format display?"]
fn dispute_loading_a_main_format_hand_does_not_date_it_to_the_epoch() {
    check_script(from(
        "main's just-saved person-owned hand",
        World::no_crown,
        join(vec![
            d(&[W::Raise(A, Plain), W::Downgrade]),
            vec![see("the hand was raised in this instant and still has age zero", |w| {
                w.view().hand.is_some_and(|h| h.since == w.now)
            })],
        ]),
    ));
}

// Plan v3 §1 step 3: “the refusal names the open item”.
#[test]
#[ignore = "crown ruling: should apply carry the blocker or must the caller look it up?"]
fn dispute_archive_refusal_names_which_item_is_open() {
    let observed = both(|machine| {
        let env = World::start().env();
        let blocked_by = |id: &str, text: &str| {
            let add = Event::ItemAdd { id: id.into(), text: text.into(), by: ItemBy::Person };
            let added = machine.apply(&Hands::default(), &add, &env).unwrap();
            let archive = Event::Archive { by: Archiver::Crown, shown: None };
            machine.apply(&added.hands, &archive, &env).unwrap_err()
        };
        (blocked_by("i1", "Check the tour"), blocked_by("i2", "Review the receipt"))
    });
    assert_ne!(observed.0, observed.1, "two different blockers produced the same refusal");
}

// Plan v3 §2 Raise: “nothing changes, same receipt”; the retained record includes key,
// id and outcome. An ended receipt can report the outcome while still identifying the hand.
#[test]
#[ignore = "crown ruling: should a closed-key receipt identify the original hand?"]
fn dispute_retries_of_two_closed_hands_identify_which_hand_ended() {
    let observed = both(|machine| {
        let w = play(
            machine,
            &[
                W::Raise(A, Plain),
                W::CrownReads,
                W::Lower,
                W::Raise(B, Plain),
                W::CrownReads,
                W::Lower,
            ],
        );
        (receipt(machine, &w, W::RetryFirst), receipt(machine, &w, W::RetryRaise))
    });
    assert_ne!(observed.0, observed.1);
}

// Plan v3 §2: “Submitted(done id) | board, before sending”; §4: “submitted_at” is
// saved before the send. A resend to another worker makes the debt unsent again.
#[test]
#[ignore = "store/transport ruling: can an old enqueue dispatch a retargeted unsent debt?"]
fn dispute_old_enqueue_sends_to_the_replacement_before_submission() {
    check_script(script(
        "retarget between submission and enqueue",
        join(vec![
            crown_answered(),
            d(&[W::Submit, W::WorkerNew, W::Sees(0), W::Resend(0), W::Enqueue]),
            vec![see("the replacement receives nothing before its own submission is saved", |w| {
                debt(w).is_some_and(|d| d.state == DebtState::Saved)
                    && !w.deliveries.iter().any(|d| d.session == worker_session(1))
            })],
        ]),
    ));
}

// Plan v3 §3.4: “An act changes only the record its token names.” Archive ruling 2
// binds the displayed debts; this asks whether a worker-debt control has the same scope.
#[test]
#[ignore = "crown ruling: does the same hand id authorize Drop after its recipient changes?"]
fn dispute_old_drop_after_the_answer_is_resent_to_a_new_worker() {
    check_script(script(
        "two screens resolve the same hand for different workers",
        join(vec![
            crown_answered(),
            d(&[W::Submit, W::Enqueue, W::ToBoundary, W::Sees(0)]),
            d(&[W::WorkerNew, W::Sees(1), W::Resend(1), W::Submit, W::Enqueue]),
            d(&[W::ToBoundary, W::Drop(0)]),
            vec![see("the replacement worker's unconfirmed answer is still visible", |w| {
                debt(w).is_some_and(|d| d.state == DebtState::Unconfirmed) && needs_person(w)
            })],
        ]),
    ));
}

#[test]
fn removing_the_crown_retires_its_news_but_keeps_the_workers_answer() {
    check_script(script(
        "uncrown with a worker and a crown both owed the answer",
        join(vec![
            passed(YesNo),
            answered(),
            d(&[W::Uncrown, W::Crash, W::CrownMoves]),
            vec![see("the next crown has no old notice; the worker is still owed yes", |w| {
                w.view().news.done.is_empty() && debt(w).is_some_and(|d| d.words == "yes")
            })],
        ]),
    ));
}

// The Resend ruling on §2: “Resend goes only to the recipient the screen showed,
// else it is refused as stale.”
#[test]
#[ignore = "crown ruling: stale recipient or no worker when the displayed worker disappears?"]
fn dispute_resend_after_the_displayed_worker_disappears_is_stale() {
    let observed = both(|machine| {
        let w = play(
            machine,
            &[
                W::Raise(A, Plain),
                W::CrownReads,
                W::CrownAnswer,
                W::WorkerNew,
                W::Sees(0),
                W::WorkerGone,
            ],
        );
        let sent = w.step(machine, W::Resend(0));
        assert_eq!(sent.world.hands, w.hands);
        sent.calls.into_iter().next().unwrap().result
    });
    assert_eq!(observed, Err(Refusal::Stale));
}

// Plan v3 §2: “The same function admits the crown's hand calls.” Its session must be live.
// Replay the actual CrownLine from before replacement, while the crown ticket is unchanged.
#[test]
#[ignore = "crown ruling: is the current author session checked by apply or only by its caller?"]
fn dispute_a_replaced_crown_session_cannot_put_up_a_line() {
    let observed = both(|machine| {
        let before = World::start();
        let call = before.step(machine, W::CrownLine(YesNo)).calls.remove(0);
        let after = advance(machine, &before, W::CrownSessionNew).unwrap();
        machine.apply(&after.hands, &call.event, &after.env())
    });
    assert!(observed.is_err(), "the retired conversation put up a line");
}

// Plan v3 §1 D5: “On a pane road the crown is told "took it up in the pane", no quoted words”.
// The typed event can carry words on any road even though the normal pane shortcut sends None.
#[test]
#[ignore = "crown ruling: must the reducer enforce which road can carry words?"]
fn dispute_pane_take_up_cannot_supply_quoted_board_words() {
    let observed = both(|machine| {
        let w = play(machine, &[W::Raise(A, Plain), W::CrownReads, W::Pass, W::Sees(0)]);
        let mut call = w.step(machine, W::SendWords(0)).calls.remove(0);
        let Event::TakeUp { road, .. } = &mut call.event else { unreachable!() };
        *road = Road::PaneEntered;
        machine.apply(&w.hands, &call.event, &w.env())
    });
    if let Ok(applied) = observed {
        assert!(applied.hands.hand_done.iter().all(|d| d.words.is_empty()));
    }
}

// Plan v3 §2 Raise: “nothing changes, same receipt.” Ignore the separate fresh/retry
// indicator here and compare only the owner and token that the caller receives.
#[test]
#[ignore = "crown ruling: should a retry replay its assignment or report its current one?"]
fn dispute_retry_after_a_pass_returns_a_different_assignment() {
    let observed = both(|machine| {
        let fresh = receipt(machine, &World::start(), W::Raise(A, Plain));
        let w = play(machine, &[W::Raise(A, Plain), W::CrownReads, W::Pass]);
        let retry = receipt(machine, &w, W::RetryRaise);
        ((fresh.token, fresh.with), (retry.token, retry.with))
    });
    assert_eq!(observed.0, observed.1);
}

#[test]
fn a_line_queued_before_the_crown_moved_is_refused() {
    let observed = both(|machine| {
        let before = World::start();
        let queued = before.step(machine, W::CrownLine(YesNo)).calls.remove(0);
        let after = advance(machine, &before, W::CrownMoves).unwrap();
        machine.apply(&after.hands, &queued.event, &after.env())
    });
    assert_eq!(observed, Err(Refusal::CrownCannotAct));
}

#[test]
fn retargeting_twice_keeps_the_repeat_warning() {
    check_script(script(
        "the second replacement receives a repeat of the original answer",
        join(vec![
            crown_answered(),
            d(&[W::Submit, W::Enqueue, W::WorkerNew, W::Sees(0), W::Resend(0)]),
            d(&[W::WorkerNew, W::Sees(1), W::Resend(1), W::Submit, W::Enqueue]),
            vec![see("the original and only repeat went to the two intended workers", |w| {
                w.sent.len() == 2
                    && w.sent[0] == (w.sent[1].0.clone(), false)
                    && w.sent[1].1
                    && w.deliveries[0].session == worker_session(0)
                    && w.deliveries[1].session == worker_session(2)
            })],
        ]),
    ));
}

#[test]
fn two_answers_are_both_due_reported_and_named_at_archive() {
    check_script(script(
        "two answered hands awaiting both conversations",
        join(vec![
            passed(YesNo),
            answered(),
            passed(YesNo),
            d(&[W::AnswerNo(0), W::ToBoundary, W::Commit, W::Crash]),
            vec![see("both answer IDs are due to the worker and in the crown's sentence", |w| {
                let v = w.view();
                v.debts.len() == 2
                    && v.debts[0].words == "yes"
                    && v.debts[1].words == "no"
                    && v.debts
                        .iter()
                        .all(|d| v.due.contains(&d.done) && v.news.done.contains(&d.done))
            })],
            d(&[W::Submit, W::Submit, W::Archive(0)]),
            vec![see("the archive prompt names both submitted answers", |w| {
                w.screens[0].shown.as_ref().is_some_and(|s| {
                    s.debts.len() == 2 && w.view().debts.iter().all(|d| s.debts.contains(&d.done))
                })
            })],
        ]),
    ));
}
