//! Independent witnesses for mutations that the first 153 scripts let through.
use super::super::{Production, Twin};
use super::*;

fn verify(case: Script) {
    for machine in [&Twin(None) as &dyn Machine, &Production] {
        if let Err(failure) = run(machine, &case) {
            panic!("{}", failure.report(machine, &(case.start)()));
        }
    }
}

#[test]
fn retired_crown_receipt_leaves_the_answer_for_its_successor() {
    verify(script(
        "retired_crown_receipt_leaves_the_answer_for_its_successor",
        join(vec![
            passed(Ak::YesNo),
            answered(),
            d(&[W::Compose, W::CrownSessionNew, W::CrownReceipt]),
            vec![see("the successor is still owed the outcome", |w| {
                done(w).is_some_and(|d| w.view().news.done == [d.id.clone()])
            })],
            d(&[W::Compose, W::CrownReceipt]),
            vec![see("the successor's receipt clears only its notice", |w| {
                w.view().news.done.is_empty() && debt(w).is_some_and(|d| d.words == "yes")
            })],
        ]),
    ));
}

#[test]
fn same_worker_resend_retires_its_old_screen_and_dispatch() {
    verify(script(
        "same_worker_resend_retires_its_old_screen_and_dispatch",
        join(vec![
            crown_answered(),
            d(&[W::Submit, W::ToBoundary, W::Sees(0), W::Sees(1), W::Resend(1), W::Submit]),
            // Both dispatches name the same answer and worker. Only the revision differs.
            d(&[W::Enqueue]),
            vec![see("the retired dispatch did not send", |w| w.sent.is_empty())],
            d(&[W::Enqueue, W::ToBoundary, W::Drop(0)]),
            vec![see("the new dispatch sent once and the old screen did not clear it", |w| {
                w.sent.len() == 1
                    && debt(w).is_some_and(|d| d.rev == 1 && d.state == DebtState::Unconfirmed)
            })],
            d(&[W::Sees(0), W::Drop(0)]),
            vec![see("the redrawn screen can drop it", |w| debt(w).is_none())],
        ]),
    ));
}

#[test]
fn the_debt_ref_recipient_is_checked_even_when_its_revision_matches() {
    for machine in [&Twin(None) as &dyn Machine, &Production] {
        let mut w = World::start();
        for event in
            [W::Raise(Wd::A, Ak::None), W::CrownReads, W::CrownAnswer, W::Submit, W::ToBoundary]
        {
            w = advance(machine, &w, event).unwrap();
        }
        let saved = w.outbox.first().expect("submitted dispatch");
        let wrong = DebtRef { to: worker_session(1), ..saved.clone() };
        assert!(!may_send(&w.hands, &wrong));
        assert!(may_send(&w.hands, saved));
        let drop = |debt| machine.apply(&w.hands, &Event::Drop { debt }, &w.env());
        assert_eq!(drop(wrong), Err(Refusal::Stale));
        assert!(drop(saved.clone()).unwrap().hands.hand_done.is_empty());
    }
}

#[test]
fn a_return_starts_a_new_clock_and_stays_spent_through_crown_succession() {
    verify(script(
        "a_return_starts_a_new_clock_and_stays_spent_through_crown_succession",
        join(vec![
            passed(Ak::YesNo),
            d(&[W::Answer(0), W::ElapseUndoWindow, W::Undo(0), W::HandBack(0)]),
            vec![see("the crown clock starts when the person chooses to return the ask", |w| {
                w.with_crown() && w.hand().is_some_and(|h| h.since == w.now)
            })],
            d(&[W::CrownMoves, W::ToBoundary, W::CrownReads, W::Pass, W::Sees(1), W::HandBack(1)]),
            vec![see("the successor's pass gives the same ask to the person permanently", |w| {
                w.with_person() && w.view().hand.is_some_and(|h| !h.back)
            })],
        ]),
    ));
}

#[test]
fn rolling_the_clock_back_restarts_both_submission_windows() {
    verify(script(
        "rolling_the_clock_back_restarts_both_submission_windows",
        join(vec![
            crown_answered(),
            crown_answered(),
            d(&[W::Submit, W::Submit, W::ClockBack, W::Crash, W::BeforeBoundary]),
            vec![see("both saved submissions are still inside their windows", |w| {
                let debts = w.view().debts;
                debts.len() == 2 && debts.iter().all(|d| d.state == DebtState::Sent)
            })],
            d(&[W::ToBoundary]),
            vec![see("both answers need confirmation at the corrected deadline", |w| {
                let debts = w.view().debts;
                debts.len() == 2 && debts.iter().all(|d| d.state == DebtState::Unconfirmed)
            })],
        ]),
    ));
}

#[test]
fn personal_archive_names_both_unsent_answers_it_keeps() {
    verify(script(
        "personal_archive_names_both_unsent_answers_it_keeps",
        join(vec![
            crown_answered(),
            crown_answered(),
            d(&[W::WorkerGone, W::Archive(0)]),
            vec![see(
                "confirmation keeps both distinct answers for their original conversation",
                |w| {
                    let Some(shown) = &w.screens[0].shown else { return false };
                    let debts = w.view().debts;
                    !w.archived
                        && shown.debts.is_empty()
                        && shown.kept.len() == 2
                        && debts.len() == 2
                        && debts.iter().all(|d| {
                            shown
                                .kept
                                .iter()
                                .any(|r| r.done == d.done && r.rev == d.rev && r.to == d.to)
                        })
                },
            )],
            d(&[W::Archive(0), W::Restore]),
            vec![see("both answers return still owed", |w| {
                needs_person(w) && w.view().debts.len() == 2
            })],
        ]),
    ));
}

#[test]
fn a_ticked_second_item_keeps_its_id() {
    for machine in [&Twin(None) as &dyn Machine, &Production] {
        let mut w = World::start();
        for event in [W::ItemPerson, W::ItemAgent] {
            w = advance(machine, &w, event).unwrap();
        }
        let id = w.hands.items[1].id.clone();
        let env = w.env();
        let tick = Event::ItemTick { id: id.clone(), by: ItemBy::Agent };
        let ticked = machine.apply(&w.hands, &tick, &env).unwrap().hands;
        let add = Event::ItemAdd { id, text: "another item".into(), by: ItemBy::Person };
        assert_eq!(machine.apply(&ticked, &add, &env), Err(Refusal::Duplicate));
    }
}

#[test]
fn a_crown_can_answer_a_text_ask_on_a_ticket_it_started_without_a_watch() {
    verify(from(
        "a_crown_can_answer_a_text_ask_on_a_ticket_it_started_without_a_watch",
        || {
            let mut w = World::start();
            w.terms.started = true;
            w.terms.watches = false;
            w
        },
        join(vec![
            d(&[W::Raise(Wd::A, Ak::Text)]),
            vec![see("the starter owns the ask and is owed its wake", |w| {
                up_with_crown(w) && wake_owed(w)
            })],
            d(&[W::CrownReads, W::CrownAnswer]),
            vec![see("the starter's answer is saved for the worker", |w| {
                w.hand().is_none() && debt(w).is_some_and(|d| d.words == "in words")
            })],
        ]),
    ));
}

#[test]
fn main_reads_the_retry_key_alone_but_skips_worker_debts_and_completed_items() {
    fn main_reads(world: &World) -> bool {
        let saved = super::super::world::to_file(&world.disk).unwrap();
        super::super::frozen::through_main(&saved, false).is_ok()
    }
    verify(script(
        "main_reads_the_retry_key_alone_but_skips_worker_debts_and_completed_items",
        join(vec![
            crown_answered(),
            vec![see("main skips the worker's saved answer", |w| !main_reads(w))],
            d(&[W::Submit, W::Enqueue, W::WorkerReceipt]),
            vec![see("with only the retry key left, main can open the ticket", |w| {
                w.hands.closed_keys.len() == 1 && main_reads(w)
            })],
            d(&[W::ItemPerson, W::PersonTicks, W::Crash]),
            vec![see("main still skips a completed item", |w| !main_reads(w))],
        ]),
    ));
}

#[test]
fn each_of_two_dispatches_needs_its_own_saved_submission() {
    verify(script(
        "each_of_two_dispatches_needs_its_own_saved_submission",
        join(vec![
            crown_answered(),
            crown_answered(),
            d(&[W::Submit]),
            vec![see(
                "the first dispatch can send while the second still awaits submission",
                |w| match (w.outbox.as_slice(), w.view().due.as_slice()) {
                    ([submitted], [waiting]) => {
                        submitted.done != waiting.done
                            && may_send(&w.disk, submitted)
                            && !may_send(&w.disk, waiting)
                    }
                    _ => false,
                },
            )],
            d(&[W::Submit, W::Enqueue, W::Enqueue]),
            vec![see("both separately submitted answers went on the road", |w| {
                w.deliveries.len() == 2 && w.deliveries[0].done != w.deliveries[1].done
            })],
        ]),
    ));
}
