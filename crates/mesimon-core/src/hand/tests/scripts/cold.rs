//! The cold read of slice 1 (T-1427, `3229b0f8`): scenarios read from Plan
//! v3 independently of the expected-outcome table, the four mutations of the
//! reducer that first survived, and the nineteen sequences it put to the
//! crown.
//!
//! The crown ruled on all nineteen (2026-11-22). Fifteen changed the
//! contract: each is a script here that passes on the table as it now
//! stands. Four stand: each is rewritten to pin what happens, under a name
//! that says so. `c<n>` in a name is the ruling's number.
//!
//! [`cases`] are scripts, run by every machine with the rest. An outcome
//! that leaves no trace in the world (a refusal, a receipt) is checked in
//! [`observations`], once on the table in the fast run and once on the
//! reducer behind its gate.
use super::*;
use Ak::{None as Plain, YesNo};
use Wd::{A, B};

pub(super) fn cases() -> Vec<Script> {
    vec![
        // 1. Changes: once per hand, not per pass.
        script(
            "c01_crown_decides_is_once_per_hand_not_once_per_pass",
            join(vec![
                passed(YesNo),
                d(&[W::HandBack(0), W::CrownReads, W::Pass, W::Crash, W::Sees(1)]),
                vec![see("the second pass offers no second hand-back", |w| {
                    w.view().hand.is_some_and(|h| !h.back)
                })],
                d(&[W::HandBack(1)]),
                vec![see(
                    "the same ask still waits for the person, who answers it",
                    up_with_person,
                )],
                d(&[W::Answer(1), W::ToBoundary, W::Commit]),
                vec![see("answered", |w| done(w).is_some_and(|x| x.words == "yes"))],
            ]),
        ),
        // 2. Changes: a crown cannot lower an ask.
        script(
            "c02_a_crown_cannot_lower_an_ask_only_answer_or_pass_it",
            join(vec![
                d(&[W::Raise(A, YesNo), W::CrownReads, W::Lower]),
                vec![see("the ask still has its owner", up_with_crown)],
                d(&[W::Raise(B, Plain), W::CrownReads, W::Lower]),
                vec![see("a plain hand is lowered as before", |w| w.hand().is_none())],
            ]),
        ),
        // 3. Changes: the fifteen minutes run from when the hand first came
        // to any crown.
        script(
            "c03_changing_crowns_does_not_restart_the_fifteen_minutes",
            join(vec![
                d(&[W::Raise(A, Plain), W::CrownMoves, W::ToBoundary]),
                vec![see("after its minute the second crown has it, dated as it was", |w| {
                    w.hand().is_some_and(|h| {
                        h.crown == Some(crown_ticket(1)) && h.since == super::super::world::START
                    })
                })],
                d(&[W::BeforeBoundary]),
                vec![see(
                    "one millisecond short of fifteen minutes from the raise: a crown's",
                    |w| w.now - super::super::world::START == CROWN_IDLE_MS - 1 && up_with_crown(w),
                )],
                d(&[W::ToBoundary]),
                vec![see("at fifteen minutes from the raise: the person's", |w| {
                    w.now - super::super::world::START == CROWN_IDLE_MS && up_with_person(w)
                })],
            ]),
        ),
        script(
            "c03_a_hand_back_starts_the_fifteen_minutes_again",
            join(vec![
                passed(YesNo),
                d(&[W::Raise(B, YesNo), W::BeforeBoundary, W::CrownReads, W::Pass, W::Sees(0)]),
                d(&[W::HandBack(0)]),
                vec![see("back with the crown, dated now: the person chose that", |w| {
                    up_with_crown(w) && w.hand().is_some_and(|h| h.since == w.now)
                })],
            ]),
        ),
        // 6. Stands: the window is the last sixteen keyed closed hands.
        script("c06_keyless_closed_hands_do_not_age_out_a_kept_key", {
            let mut steps = d(&[W::Raise(A, Plain), W::CrownReads, W::Lower]);
            for _ in 0..CLOSED_KEYS {
                steps.extend(d(&[W::KeylessRaise(B), W::CrownReads, W::Lower]));
            }
            steps.extend(d(&[W::RetryFirst]));
            steps.push(see(
                "sixteen keyless hands later, the old call's retry makes no hand",
                |w| w.hand().is_none() && w.hands.closed_keys.len() == 1,
            ));
            steps
        }),
        // 7. Changes: a submission stamped later than now is not unconfirmed.
        script(
            "c07_a_clock_set_back_after_a_submission_does_not_light_it",
            join(vec![
                crown_answered(),
                d(&[W::Submit, W::ClockBack]),
                vec![see("still inside its receipt window, re-stamped to now", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Sent)
                        && !needs_person(w)
                        && done(w)
                            .and_then(|x| x.owe_worker.as_ref()?.submitted_at)
                            .is_some_and(|t| t == w.now)
                })],
                d(&[W::BeforeBoundary]),
                vec![see("29.999 s from the clock's correction: sent", |w| !needs_person(w))],
                d(&[W::ToBoundary]),
                vec![see("30 s from it: unconfirmed", needs_person)],
            ]),
        ),
        // 8. Stands: "it arrived" is for a submitted debt only.
        script(
            "c08_it_arrived_is_for_a_submitted_answer_only",
            join(vec![
                crown_answered(),
                d(&[W::WorkerGone, W::Sees(0), W::Arrived(0)]),
                vec![see("refused: an answer never sent cannot have arrived; still lit", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Saved && x.gone)
                        && needs_person(w)
                })],
                d(&[W::Drop(0)]),
                vec![see("the person drops it", |w| debt(w).is_none() && !needs_person(w))],
            ]),
        ),
        // 10. Changes: the confirmation is bound to each debt's recipient
        // and revision as well as its id.
        script(
            "c10_an_archive_armed_for_one_recipient_does_not_drop_the_answer_to_another",
            join(vec![
                crown_answered(),
                d(&[W::Submit, W::Enqueue, W::Archive(0)]),
                vec![see("archive was armed for the submitted debt", |w| {
                    w.screens[0].shown.as_ref().is_some_and(|s| s.debts.len() == 1)
                })],
                d(&[W::WorkerNew, W::Sees(1), W::Resend(1), W::Submit, W::Enqueue, W::Archive(0)]),
                vec![see(
                    "the fresh submission to the replacement still awaits confirmation",
                    |w| !w.archived && debt(w).is_some_and(|x| x.state == DebtState::Sent),
                )],
                d(&[W::Archive(0)]),
                vec![see("confirmed as it stands now: archived, that answer dropped", |w| {
                    w.archived && debt(w).is_none()
                })],
            ]),
        ),
        // 11. Changes: Drop, Arrived and Resend name the debt's revision.
        script(
            "c11_a_drop_drawn_for_one_worker_does_not_clear_the_answer_resent_to_another",
            join(vec![
                crown_answered(),
                d(&[W::Submit, W::Enqueue, W::ToBoundary, W::Sees(0)]),
                d(&[W::WorkerNew, W::Sees(1), W::Resend(1), W::Submit, W::Enqueue]),
                d(&[W::ToBoundary, W::Drop(0), W::Arrived(0), W::Resend(0)]),
                vec![see("the replacement's unconfirmed answer is untouched and lit", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Unconfirmed && x.rev == 1)
                        && needs_person(w)
                })],
                d(&[W::Sees(0), W::Drop(0)]),
                vec![see("redrawn, the drop clears it", |w| debt(w).is_none())],
            ]),
        ),
        // 12. Changes: what holds a bulk archive is named at the person's
        // own; an unsent answer to a gone conversation is named as kept.
        script(
            "c12_the_persons_archive_names_an_unsent_answer_it_keeps",
            join(vec![
                crown_answered(),
                d(&[W::WorkerGone]),
                vec![see("the answer is unfinished and needs the person", |w| {
                    w.view().unfinished && needs_person(w)
                })],
                d(&[W::Archive(0)]),
                vec![see("first press: named as kept, nothing archived", |w| {
                    !w.archived
                        && needs_person(w)
                        && w.screens[0]
                            .shown
                            .as_ref()
                            .is_some_and(|s| s.kept.len() == 1 && s.debts.is_empty())
                })],
                d(&[W::Archive(0)]),
                vec![see("confirmed: archived, the answer kept", |w| {
                    w.archived && debt(w).is_some()
                })],
                d(&[W::Restore]),
                vec![see("it returns with the ticket, lit", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Saved) && needs_person(w)
                })],
            ]),
        ),
        // 13. Changes: one predicate for "holds an archive".
        script(
            "c13_the_view_holds_an_archive_exactly_when_one_would_be_refused",
            join(vec![
                vec![see("a clean ticket holds none", |w| !w.view().unfinished)],
                d(&[W::ItemPerson, W::CrownArchive, W::BulkArchive]),
                vec![see("an open item alone holds it, in the view as in the refusal", |w| {
                    !w.archived && w.view().unfinished
                })],
                d(&[W::PersonTicks]),
                vec![see("ticked: the view lets go", |w| !w.view().unfinished)],
                d(&[W::CrownArchive]),
                vec![see("and so does the archive", |w| w.archived)],
            ]),
        ),
        // 15. Stands: import is for hands on board tickets.
        script(
            "c15_a_ledger_hand_on_an_archived_ticket_is_not_imported",
            join(vec![
                d(&[W::BulkArchive, W::CrashWithLedger, W::Restore]),
                vec![see("the restored ticket has no hand: an archive drops an open hand", |w| {
                    !w.archived && w.hand().is_none()
                })],
            ]),
        ),
        // 16. Changes: a hand loaded from main's format takes its
        // owner-since from main's own stamp.
        script(
            "c16_a_hand_loaded_from_mains_format_is_dated_by_mains_stamp",
            join(vec![
                d(&[W::Raise(A, Plain), W::BeforeBoundary, W::Downgrade]),
                vec![see("dated when it went up: not the epoch, not the load", |w| {
                    w.view().hand.is_some_and(|h| {
                        h.since == super::super::world::START && h.since != w.now && h.legacy
                    })
                })],
            ]),
        ),
        // 17. Changes: a crown call names the conversation that sent it.
        script(
            "c17_a_line_composed_by_a_conversation_since_replaced_is_refused",
            join(vec![
                d(&[W::QueueLine, W::CrownSessionNew, W::QueuedLineArrives]),
                vec![see("no line went up", |w| w.hand().is_none())],
                d(&[W::QueueLine, W::QueuedLineArrives]),
                vec![see("the live conversation's line does", |w| {
                    w.hand().is_some_and(|h| h.crown_line)
                })],
            ]),
        ),
        script(
            "c17_a_call_on_a_hand_by_a_conversation_since_replaced_is_refused",
            join(vec![
                d(&[W::Raise(A, Plain), W::CrownReads, W::CrownSessionNew]),
                d(&[W::Pass, W::Lower, W::CrownAnswer]),
                vec![see("untouched, with the crown, owed to its new conversation", |w| {
                    up_with_crown(w) && w.hand().is_some_and(|h| h.rev == 0) && wake_owed(w)
                })],
                d(&[W::CrownReads, W::Lower]),
                vec![see("the live conversation lowers it", |w| w.hand().is_none())],
            ]),
        ),
        // 18. Changes: by the type. Only the board road carries words.
        script(
            "c18_a_pane_take_up_tells_the_crown_no_words",
            join(vec![
                passed(Plain),
                d(&[W::PaneWords, W::PaneEntered(0)]),
                vec![see("taken up in the pane; nothing quoted, whatever was typed there", |w| {
                    done(w).is_some_and(|x| {
                        x.road == Some(Road::PaneEntered) && x.words.is_empty() && x.owe_crown
                    })
                })],
            ]),
        ),
        // 19. Changes: a dispatch is sent only if the record still says the
        // same; otherwise it is discarded.
        script(
            "c19_a_dispatch_saved_for_one_recipient_is_discarded_once_the_debt_moved",
            join(vec![
                crown_answered(),
                d(&[W::Submit, W::WorkerNew, W::Sees(0), W::Resend(0), W::Enqueue]),
                vec![see(
                    "nothing went on the road: not to the old recipient, not to the new",
                    |w| {
                        debt(w).is_some_and(|x| x.state == DebtState::Saved)
                            && w.deliveries.is_empty()
                            && w.sent.is_empty()
                    },
                )],
                d(&[W::Submit, W::Enqueue, W::WorkerReceipt]),
                vec![see("its own submission, then its own send", |w| {
                    debt(w).is_none() && w.sent.len() == 1
                })],
            ]),
        ),
        script(
            "c19_a_submission_selected_before_the_debt_moved_is_stale",
            join(vec![
                crown_answered(),
                d(&[W::PrepareSubmit, W::WorkerNew, W::Sees(0), W::Resend(0), W::SubmitPrepared]),
                vec![see("not saved as submitted: the board selected another revision", |w| {
                    debt(w).is_some_and(|x| x.state == DebtState::Saved && x.rev == 1)
                        && !w.enabled(W::Enqueue)
                })],
            ]),
        ),
        // The mutations that first survived, each killed by one of these.
        script(
            "removing_the_crown_retires_its_news_but_keeps_the_workers_answer",
            join(vec![
                passed(YesNo),
                answered(),
                d(&[W::Uncrown, W::Crash, W::CrownMoves]),
                vec![see("the next crown has no old notice; the worker is still owed yes", |w| {
                    w.view().news.done.is_empty() && debt(w).is_some_and(|x| x.words == "yes")
                })],
            ]),
        ),
        script(
            "retargeting_twice_keeps_the_repeat_warning",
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
        ),
        script(
            "two_answers_are_both_due_reported_and_named_at_archive",
            join(vec![
                passed(YesNo),
                answered(),
                passed(YesNo),
                d(&[W::AnswerNo(0), W::ToBoundary, W::Commit, W::Crash]),
                vec![see("both answers are due to the worker and in the crown's sentence", |w| {
                    let v = w.view();
                    v.debts.len() == 2
                        && v.debts[0].words == "yes"
                        && v.debts[1].words == "no"
                        && v.debts.iter().all(|x| {
                            v.due.iter().any(|r| r.done == x.done) && v.news.done.contains(&x.done)
                        })
                })],
                d(&[W::Submit, W::Submit, W::Archive(0)]),
                vec![see("the archive prompt names both submitted answers", |w| {
                    w.screens[0].shown.as_ref().is_some_and(|s| {
                        s.debts.len() == 2
                            && w.view()
                                .debts
                                .iter()
                                .all(|x| s.debts.iter().any(|r| r.done == x.done))
                    })
                })],
            ]),
        ),
    ]
}

fn play(machine: &dyn Machine, events: &[W]) -> World {
    let mut world = World::start();
    for &event in events {
        assert!(world.enabled(event), "{event:?} cannot happen here");
        world = match advance(machine, &world, event) {
            Ok(after) => after,
            Err((kind, detail)) => panic!("{} at {event:?}: {kind:?}: {detail}", machine.name()),
        };
    }
    world
}

fn receipt(machine: &dyn Machine, w: &World, event: W) -> Receipt {
    let step = w.step(machine, event);
    match step.calls[0].result.as_ref().map(|a| a.effects.as_slice()) {
        Ok([Effect::Receipt(r)]) => r.clone(),
        other => panic!("{}: expected one raise receipt, got {other:?}", machine.name()),
    }
}

/// What leaves no trace in the world: a receipt, a refusal. One machine at a
/// time; the table in the fast run, the reducer behind its gate.
pub fn observations(machine: &dyn Machine) {
    let m = machine.name();
    // 4. Stands: a retry's receipt is the same hand, read as it stands now.
    {
        let fresh = receipt(machine, &World::start(), W::Raise(A, Plain));
        let w = play(machine, &[W::Raise(A, Plain), W::CrownReads, W::Pass]);
        let retry = receipt(machine, &w, W::RetryRaise);
        assert_eq!(retry.id, fresh.id, "{m}: a retry names the same hand");
        assert_eq!(
            (retry.token.as_ref().map(|t| t.rev), retry.with, retry.fresh),
            (Some(1), HandTo::Person, false),
            "{m}: its owner and revision are read as they are now, after the pass"
        );
        assert_eq!((fresh.token.map(|t| t.rev), fresh.with), (Some(0), HandTo::Crown), "{m}");
    }
    // 5. Changes: a retry of a closed, kept key returns that hand's id with
    // its outcome.
    {
        let lower = [W::CrownReads, W::Lower];
        let mut events = vec![W::Raise(A, Plain)];
        events.extend(lower);
        events.push(W::Raise(B, Plain));
        events.extend(lower);
        let first_id = receipt(machine, &World::start(), W::Raise(A, Plain)).id;
        let w = play(machine, &events);
        let (first, second) =
            (receipt(machine, &w, W::RetryFirst), receipt(machine, &w, W::RetryRaise));
        assert_eq!(first.id, first_id, "{m}: the closed retry names its own hand");
        assert_ne!(first.id, second.id, "{m}: two closed hands, two ids");
        assert_eq!(
            (first.token, first.ended, second.ended),
            (None, Some(Ended::Lowered), Some(Ended::Lowered)),
            "{m}: each with how it ended"
        );
    }
    // 9. Changes: stale whenever the recipient shown is not the ticket's
    // worker now, none included. `NoWorker` only when the screen showed none.
    {
        let answered = [W::Raise(A, Plain), W::CrownReads, W::CrownAnswer];
        let resend = |events: &[W]| {
            let w = play(machine, &[&answered[..], events].concat());
            let sent = w.step(machine, W::Resend(0));
            assert_eq!(sent.world.hands, w.hands, "{m}: a refused resend changes nothing");
            sent.calls.into_iter().next().map(|c| c.result.map(|_| ()))
        };
        assert_eq!(
            resend(&[W::WorkerNew, W::Sees(0), W::WorkerGone]),
            Some(Err(Refusal::Stale)),
            "{m}: the worker the screen showed is gone"
        );
        assert_eq!(
            resend(&[W::WorkerGone, W::Sees(0)]),
            Some(Err(Refusal::NoWorker)),
            "{m}: the screen itself showed none"
        );
        assert_eq!(
            resend(&[W::WorkerGone, W::Sees(0), W::WorkerNew]),
            Some(Err(Refusal::Stale)),
            "{m}: the screen showed none and a worker has come since"
        );
    }
    // 14. Changes: the refusal carries the open items' ids.
    {
        let env = World::start().env();
        let blocked_by = |ids: &[&str]| {
            let mut hands = Hands::default();
            for id in ids {
                let add =
                    Event::ItemAdd { id: (*id).into(), text: "an item".into(), by: ItemBy::Person };
                hands = machine.apply(&hands, &add, &env).expect("an add on a board ticket").hands;
            }
            let archive = Event::Archive { by: Archiver::Crown, shown: None };
            machine.apply(&hands, &archive, &env).map(|_| ())
        };
        assert_eq!(blocked_by(&["i1"]), Err(Refusal::OpenItems(vec!["i1".into()])), "{m}");
        assert_eq!(
            blocked_by(&["i2", "i3"]),
            Err(Refusal::OpenItems(vec!["i2".into(), "i3".into()])),
            "{m}"
        );
    }
    // 17. Changes: a line from a retired conversation is refused; so is one
    // queued before the crown moved to another ticket.
    {
        let before = World::start();
        let queued = before.step(machine, W::CrownLine(YesNo)).calls.remove(0);
        for change in [W::CrownSessionNew, W::CrownMoves] {
            let after = play(machine, &[change]);
            assert_eq!(
                machine.apply(&after.hands, &queued.event, &after.env()).map(|_| ()),
                Err(Refusal::CrownCannotAct),
                "{m}: a line queued before {change:?}"
            );
        }
    }
    // 18. Changes: by the type. A pane road has no words to carry.
    assert_eq!(Taken::PaneEntered.words(), None);
    assert_eq!(Taken::PaneLeft.words(), None);
    assert_eq!(Taken::PageLeft.words(), None);
    assert_eq!(Taken::BoardWords("typed".into()).words(), Some("typed"));
}
