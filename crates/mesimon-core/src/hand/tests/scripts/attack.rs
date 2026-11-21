//! Independent observations of the table, including outcomes that satisfy the
//! structural invariants even when a person or a recipient sees the wrong thing.
use super::*;

pub(super) fn cases() -> Vec<Script> {
    use Ak::{None as Plain, Pick, YesNo};
    use Wd::A;

    vec![
        script(
            "attack_crown_without_a_conversation_cannot_own_a_new_hand",
            join(vec![
                d(&[W::Raise(A, Plain), W::CrownReads, W::CrownSessionUnknown, W::Lower]),
                vec![see("the delayed lower cannot spend the retained assignment", |w| {
                    w.with_crown() && w.hand().is_some_and(|h| h.unable_since.is_some())
                })],
                d(&[W::Raise(Wd::B, YesNo)]),
                vec![see("the fresh need has a reachable owner immediately", up_with_person)],
            ]),
        ),
        script(
            "attack_new_watch_does_not_revive_spent_pass",
            join(vec![
                passed(YesNo),
                d(&[W::CrownUnwatches, W::Crash, W::CrownWatches, W::HandBack(0)]),
                vec![see("only a fresh pass permits a return", |w| {
                    w.with_person() && !w.view().hand.unwrap().back
                })],
            ]),
        ),
        script(
            "attack_crown_change_spends_pass_during_undo",
            join(vec![
                passed(YesNo),
                d(&[W::Answer(0), W::CrownMoves, W::CrownMoves]),
                vec![see("the old pass is spent", |w| {
                    w.hand().is_some_and(|h| h.passed_by.is_none())
                })],
                d(&[W::ToBoundary, W::Commit]),
                vec![see("pass retired without invalidating the pending answer", |w| {
                    w.hand().is_none() && debt(w).is_some_and(|d| d.words == "yes")
                })],
            ]),
        ),
        script(
            "attack_unwatched_crown_cannot_read_or_ack_answer",
            join(vec![
                passed(YesNo),
                answered(),
                d(&[W::Compose, W::CrownUnwatches]),
                vec![see("no answer is offered without a claim", |w| {
                    w.view().news.done.is_empty()
                })],
                d(&[W::CrownReceipt, W::Crash, W::CrownWatches]),
                vec![see("the answer is still owed to a crown with a claim", |w| {
                    done(w).is_some_and(|d| d.owe_crown && w.view().news.done == [d.id.clone()])
                })],
            ]),
        ),
        script(
            "attack_no_hand_disclosed_during_unwatch_grace",
            join(vec![
                d(&[W::Raise(A, Plain), W::CrownUnwatches]),
                vec![see("the assignment survives grace without sending its words", |w| {
                    w.with_crown() && w.view().news.hand.is_none()
                })],
                d(&[W::CrownWatches]),
                vec![see("wake due again on regaining the claim", wake_owed)],
            ]),
        ),
        script(
            "attack_partial_sentence_keeps_omitted_hand_due",
            join(vec![
                passed(YesNo),
                answered(),
                d(&[
                    W::Raise(Wd::B, Plain),
                    W::Question,
                    W::ComposeFirstOutcome,
                    W::CrownReceipt,
                    W::Crash,
                ]),
                vec![see("only A's crown notice was taken; B is still owed", |w| {
                    done(w)
                        .is_some_and(|d| d.reason == "a" && !d.owe_crown && d.owe_worker.is_some())
                        && words(w) == "b"
                        && wake_owed(w)
                })],
            ]),
        ),
        script(
            "attack_parked_and_archived_debt_waits_for_wake",
            join(vec![
                crown_answered(),
                d(&[W::PrepareSubmit, W::WorkerParks, W::SubmitPrepared]),
                vec![see("no worker submission or due entry while asleep", |w| {
                    debt(w).is_some_and(|d| d.state == DebtState::Saved) && w.view().due.is_empty()
                })],
                d(&[W::CrownArchive, W::WorkerWakes, W::Submit, W::Crash]),
                vec![see("a saved answer is still unsent in archive", |w| {
                    w.archived
                        && w.view().due.is_empty()
                        && debt(w).is_some_and(|d| d.state == DebtState::Saved)
                })],
                d(&[W::Restore, W::Submit, W::Enqueue, W::WorkerReceipt]),
                vec![see("restored and delivered", |w| debt(w).is_none())],
            ]),
        ),
        script(
            "attack_commit_save_failure_rearms_same_attempt",
            join(vec![
                passed(YesNo),
                d(&[W::AnswerNo(0), W::ToBoundary, W::SaveFails, W::Commit]),
                vec![see("nothing was sent; the same durable attempt can still commit", |w| {
                    w.hand().is_some_and(|h| h.pending.is_some())
                        && debt(w).is_none()
                        && w.timers.len() == 1
                })],
                d(&[W::Commit]),
                vec![see("committed no exactly once", |w| {
                    w.hands.hand_done.len() == 1 && debt(w).is_some_and(|d| d.words == "no")
                })],
            ]),
        ),
        script(
            "attack_archive_confirmation_after_its_last_item_changed",
            join(vec![
                d(&[W::ItemPerson, W::Archive(0), W::PersonTicks, W::Archive(0)]),
                vec![see("the stale override did not archive the ticket", |w| !w.archived)],
                d(&[W::Archive(0)]),
                vec![see("the current confirmation archives", |w| w.archived)],
            ]),
        ),
        script(
            "attack_stale_drop_cannot_clear_the_next_debt",
            join(vec![
                crown_answered(),
                d(&[W::Submit, W::ToBoundary, W::Sees(0), W::Sees(1)]),
                d(&[W::Arrived(1)]),
                crown_answered(),
                d(&[W::Submit, W::ToBoundary, W::Drop(0)]),
                vec![see("the later debt still needs its own key", |w| {
                    debt(w).is_some_and(|d| {
                        d.state == DebtState::Unconfirmed
                            && Some(&d.done) != w.screens[0].debt.as_ref().map(|r| &r.done)
                    })
                })],
            ]),
        ),
        script(
            "attack_new_workers_answer_can_pass_a_departed_recipient",
            join(vec![
                crown_answered(),
                d(&[W::WorkerNew]),
                crown_answered(),
                d(&[W::Submit, W::Enqueue, W::WorkerReceipt]),
                vec![see("only the departed conversation's answer remains", |w| {
                    w.hands.hand_done.len() == 1 && debt(w).is_some_and(|d| d.gone)
                })],
            ]),
        ),
        script(
            "attack_pane_enter_and_leave_use_displayed_hand_and_kind",
            join(vec![
                passed(Plain),
                d(&[W::PaneEntered(0), W::Crash]),
                vec![see("the crown is owed a take-up without quoted words", |w| {
                    done(w).is_some_and(|d| {
                        d.ended == Ended::TakenUp
                            && d.road == Some(Road::PaneEntered)
                            && d.words.is_empty()
                            && d.owe_crown
                    })
                })],
                d(&[W::Raise(A, Plain), W::CrownReads, W::Pass, W::PaneLeft(0)]),
                vec![see(
                    "leaving with the old token leaves the new plain hand up",
                    up_with_person,
                )],
                d(&[W::Sees(0), W::PaneLeft(0)]),
                vec![see("leaving with its own token takes it up", |w| {
                    w.hand().is_none()
                        && w.hands.hand_done.last().is_some_and(|d| d.road == Some(Road::PaneLeft))
                })],
                passed(YesNo),
                d(&[W::PaneEntered(0), W::PaneLeft(0)]),
                vec![see("neither pane gesture answers a typed ask", up_with_person)],
            ]),
        ),
        script(
            "attack_second_pick_keeps_its_label_after_restart",
            join(vec![
                passed(Pick),
                d(&[W::PickSecond(0), W::ToBoundary, W::Commit, W::Crash]),
                vec![see("worker and crown get the second label from the original ask", |w| {
                    done(w).is_some_and(|d| {
                        d.reason == "a" && d.words == "two" && d.owe_crown && d.owe_worker.is_some()
                    })
                })],
                d(&[W::Submit, W::Enqueue]),
                vec![see("the dispatched value is the selected label", |w| {
                    w.deliveries.first().is_some_and(|d| d.words == "two")
                })],
            ]),
        ),
        resend_dispute(),
        undo_dispute(),
    ]
}

/// Pinned item 6, row `resend.unsent_again`, as the crown ruled on it
/// (2026-11-21): a resend names the recipient the screen showed, and is
/// refused once the ticket's worker is no longer that one. The debt stays
/// lit and keeps the conversation it was meant for.
fn resend_dispute() -> Script {
    script(
        "dispute_resend_after_the_displayed_recipient_has_changed",
        join(vec![
            crown_answered(),
            d(&[W::WorkerNew, W::Sees(0), W::WorkerNew, W::Resend(0)]),
            vec![see("resend to the replacement I saw cannot address a third conversation", |w| {
                done(w)
                    .and_then(|d| d.owe_worker.as_ref())
                    .is_some_and(|d| d.session == worker_session(0))
                    && needs_person(w)
            })],
            d(&[W::Sees(0), W::Resend(0), W::Submit, W::Enqueue, W::WorkerReceipt]),
            vec![see("redrawn, the resend goes to the worker now shown", |w| debt(w).is_none())],
        ]),
    )
}

/// Pinned item 3, row `commit.inside_the_undo_window`, as the crown ruled on
/// it (2026-11-21): the hold is the daemon's own elapsed time, so a wall
/// clock set back never lengthens it.
fn undo_dispute() -> Script {
    script(
        "dispute_undo_window_when_wall_time_moves_back",
        join(vec![
            passed(Ak::YesNo),
            d(&[W::Answer(0), W::ClockBack, W::ElapseUndoWindow, W::Commit]),
            vec![see(
                "after 2.5 elapsed seconds the answer commits despite a wall-clock correction",
                |w| w.hand().is_none() && debt(w).is_some(),
            )],
        ]),
    )
}

fn passes_on_the_table(case: Script) {
    let table = super::super::twin::Twin(None);
    if let Err(failure) = run(&table, &case) {
        panic!("{}", failure.report(&table, &(case.start)()));
    }
}

#[test]
fn dispute_resend_after_the_displayed_recipient_has_changed() {
    passes_on_the_table(resend_dispute());
}

#[test]
fn search_key_preserves_the_retry_eviction_distance() {
    use super::super::{explore, twin::Twin};
    let after_replacements = |count| {
        let mut world = World::no_crown();
        for ev in std::iter::once(W::Raise(Wd::A, Ak::None))
            .chain(std::iter::repeat_n(W::Raise(Wd::B, Ak::None), count))
        {
            world = advance(&Twin(None), &world, ev).unwrap();
        }
        world
    };
    let young = after_replacements(3);
    let old = after_replacements(CLOSED_KEYS);
    let next_retry_words = |mut w: World| {
        for ev in [W::Raise(Wd::B, Ak::None), W::RetryFirst] {
            w = advance(&Twin(None), &w, ev).unwrap();
        }
        words(&w).to_owned()
    };
    assert_ne!(explore::key(&young), explore::key(&old));
    assert_eq!(next_retry_words(young), "b");
    assert_eq!(next_retry_words(old), "a");
}

#[test]
fn dispute_undo_window_when_wall_time_moves_back() {
    passes_on_the_table(undo_dispute());
}
