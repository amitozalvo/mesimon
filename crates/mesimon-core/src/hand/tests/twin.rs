//! The twin: a machine that does what the table says, and, seeded, does one
//! thing wrong. Unseeded it shows the table, the laws and `check` agree with
//! each other before any reducer exists. Each seed is a fault the attempt at
//! `b1fdedc2` had, or one a reviewer named; a seed the oracles do not catch
//! is a hole in the oracles.

use super::super::*;
use super::table;
use super::Machine;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seed {
    /// A raise with the open hand's words is the same hand, whatever its
    /// key or ask (findings 3.3, A1).
    WordsAsIdentity,
    /// Any received sentence marks the hand told (finding 3.4).
    ToldByAnyDelivery,
    /// A turn beginning ends the hand (findings 2.1, 3.2).
    TurnEdgeEndsHand,
    /// A turn beginning clears what was submitted to the worker (v2 read, 1).
    TurnEdgeClearsDebt,
    /// The crown's lower ignores the token it names (finding 3.3).
    UnguardedLower,
    /// A received sentence acknowledges every piece of news, named or not.
    BlanketAck,
    /// Memory is replaced although the save failed.
    CommitOnFailedSave,
    /// A token with the right id and an old rev is accepted (A4).
    StaleRevAccepted,
    /// Undo clears whatever is pending, whichever attempt it names (v2 read, 7).
    UndoByTokenAlone,
    /// A load starts the crown's minute again (v2 read, 8).
    GraceRestartsAtLoad,
    /// The board sends words it already submitted.
    SubmittedTwice,
    /// The pass forgets which crown passed: nothing breaks an invariant, and
    /// "crown decides" is never offered. Only the table sees it.
    PassForgetsItsCrown,
    /// A retry whose hand has ended makes a new hand (v2 read, 2).
    LateRetryResurrects,
    /// A supervised crown's calls are admitted (A2).
    SupervisedCrownActs,
    /// A bulk or crown archive goes over unfinished business (v3 read, 2).
    ArchiveIgnoresDebt,
    /// The answer to a crown's line is owed to the crown's conversation
    /// (v2 read, 4).
    CrownLineOwesAuthor,
    /// A valid non-first choice silently records the first option.
    PickAlwaysFirst,
    /// The undo hold is measured by the wall clock, so a clock set back
    /// lengthens it (the crown's ruling on pin 3). No invariant breaks: the
    /// answer is only late. The table sees it.
    HoldByWallClock,
    /// A resend goes to whoever is the ticket's worker now, shown or not
    /// (the crown's ruling on pin 6).
    ResendToUnseen,
    /// The adapter puts the words on the road before it saves "submitted",
    /// so a crash between the two sends them again unmarked.
    SendsBeforeSaving,
    /// A crown with no claim on the ticket has its receipt acknowledge any
    /// outcome it names, not only the answer to its own line (the ruling on
    /// the claim rule, 2026-11-22).
    NoClaimStillAcks,
    // ---- the rulings on the cold read (2026-11-22) ----
    /// A pass renews "crown decides" on a hand the person already handed
    /// back (ruling 1: once per hand).
    SecondPassRenewsHandBack,
    /// A crown lowers an ask (ruling 2).
    CrownLowersAnAsk,
    /// A move from one crown to another starts the fifteen minutes again
    /// (ruling 3).
    CrownChangeRestartsIdle,
    /// A settle leaves a submission stamped later than now (ruling 7).
    SettleLeavesSubmissionAhead,
    /// A hand read from main's format is dated to the epoch (ruling 16).
    LoadDatesToEpoch,
    /// A crown call is admitted whichever conversation sent it (ruling 17).
    AnyCrownSessionActs,
    /// An act on a debt is taken for the debt as it stands now, whatever
    /// revision or recipient the screen drew (rulings 9 to 11).
    StaleDebtActs,
    /// The adapter puts a dispatch on the road without asking `may_send`
    /// (ruling 19).
    SendsUnchecked,
}

pub const SEEDS: [Seed; 29] = [
    Seed::WordsAsIdentity,
    Seed::ToldByAnyDelivery,
    Seed::TurnEdgeEndsHand,
    Seed::TurnEdgeClearsDebt,
    Seed::UnguardedLower,
    Seed::BlanketAck,
    Seed::CommitOnFailedSave,
    Seed::StaleRevAccepted,
    Seed::UndoByTokenAlone,
    Seed::GraceRestartsAtLoad,
    Seed::SubmittedTwice,
    Seed::PassForgetsItsCrown,
    Seed::LateRetryResurrects,
    Seed::SupervisedCrownActs,
    Seed::ArchiveIgnoresDebt,
    Seed::CrownLineOwesAuthor,
    Seed::PickAlwaysFirst,
    Seed::HoldByWallClock,
    Seed::ResendToUnseen,
    Seed::SendsBeforeSaving,
    Seed::NoClaimStillAcks,
    Seed::SecondPassRenewsHandBack,
    Seed::CrownLowersAnAsk,
    Seed::CrownChangeRestartsIdle,
    Seed::SettleLeavesSubmissionAhead,
    Seed::LoadDatesToEpoch,
    Seed::AnyCrownSessionActs,
    Seed::StaleDebtActs,
    Seed::SendsUnchecked,
];

/// The table, executed; with a seed, one fault.
pub struct Twin(pub Option<Seed>);

fn by_table(hands: &Hands, event: &Event, env: &Env) -> Result<Applied, Refusal> {
    match table::expected(hands, event, env) {
        Ok(verdict) => verdict.outcome,
        // A hole in the table is reported by the judge, which asks it too.
        Err(_) => Err(Refusal::NotBuilt),
    }
}

fn same(hands: &Hands) -> Result<Applied, Refusal> {
    Ok(Applied { hands: hands.clone(), effects: Vec::new() })
}

impl Machine for Twin {
    fn name(&self) -> String {
        match self.0 {
            None => "the table".into(),
            Some(seed) => format!("the twin seeded with {seed:?}"),
        }
    }

    fn view(&self, hands: &Hands, env: &Env) -> View {
        table::view_of(hands, env)
    }

    fn commits_failed_save(&self) -> bool {
        self.0 == Some(Seed::CommitOnFailedSave)
    }

    fn sends_before_saving(&self) -> bool {
        self.0 == Some(Seed::SendsBeforeSaving)
    }

    fn sends_unchecked(&self) -> bool {
        self.0 == Some(Seed::SendsUnchecked)
    }

    fn apply(&self, hands: &Hands, event: &Event, env: &Env) -> Result<Applied, Refusal> {
        let Some(seed) = self.0 else { return by_table(hands, event, env) };
        let open = hands.raised.as_ref();
        let current = open.map(Raised::token);
        match (seed, event) {
            (Seed::PickAlwaysFirst, Event::Answer { token, attempt, answer: Answer::Pick(i) })
                if *i != 0
                    && open.and_then(|h| h.ask.as_ref()).is_some_and(|a| {
                        a.kind == AskKind::Pick && (*i as usize) < a.options.len()
                    }) =>
            {
                by_table(
                    hands,
                    &Event::Answer {
                        token: token.clone(),
                        attempt: *attempt,
                        answer: Answer::Pick(0),
                    },
                    env,
                )
            }
            (Seed::HoldByWallClock, Event::Commit { token, attempt, .. }) => {
                let by_wall = open
                    .and_then(|h| h.pending.as_ref())
                    .map_or(0, |p| env.now.saturating_sub(p.at));
                let event =
                    Event::Commit { token: token.clone(), attempt: *attempt, elapsed_ms: by_wall };
                by_table(hands, &event, env)
            }
            (Seed::ResendToUnseen, Event::Resend { debt, .. }) => match env.worker {
                Some(to) => {
                    by_table(hands, &Event::Resend { debt: debt.clone(), to: Some(to) }, env)
                }
                None => by_table(hands, event, env),
            },
            (Seed::SecondPassRenewsHandBack, Event::Pass { .. }) => {
                let mut applied = by_table(hands, event, env)?;
                if let Some(h) = applied.hands.raised.as_mut() {
                    h.back_spent = false;
                }
                Ok(applied)
            }
            (Seed::CrownLowersAnAsk, Event::CrownLower { .. }) => {
                let mut plain = hands.clone();
                if let Some(h) = plain.raised.as_mut() {
                    h.ask = None;
                }
                by_table(&plain, event, env)
            }
            (Seed::CrownChangeRestartsIdle, Event::Settle) => {
                let mut applied = by_table(hands, event, env)?;
                if let (Some(was), Some(h)) = (open, applied.hands.raised.as_mut()) {
                    if was.to == HandTo::Crown && h.to == HandTo::Crown && was.crown != h.crown {
                        h.since = env.now;
                    }
                }
                Ok(applied)
            }
            (Seed::SettleLeavesSubmissionAhead, Event::Settle) => {
                let mut applied = by_table(hands, event, env)?;
                for d in applied.hands.hand_done.iter_mut() {
                    let was = hands.hand_done.iter().find(|w| w.id == d.id);
                    if let (Some(w), Some(now)) =
                        (was.and_then(|w| w.owe_worker.as_ref()), d.owe_worker.as_mut())
                    {
                        now.submitted_at = w.submitted_at;
                    }
                }
                Ok(applied)
            }
            (Seed::LoadDatesToEpoch, Event::Load { .. }) => {
                let mut applied = by_table(hands, event, env)?;
                if let Some(h) = applied.hands.raised.as_mut() {
                    if open.is_some_and(|was| was.id.is_empty()) {
                        h.since = 0;
                    }
                }
                Ok(applied)
            }
            (Seed::AnyCrownSessionActs, _) => {
                let mut event = event.clone();
                if let (
                    Event::Pass { session, .. }
                    | Event::CrownLower { session, .. }
                    | Event::CrownAnswer { session, .. }
                    | Event::CrownLine { session, .. },
                    Some(live),
                ) = (&mut event, env.crown.and_then(|c| c.session))
                {
                    *session = live;
                }
                by_table(hands, &event, env)
            }
            (Seed::StaleDebtActs, _) => {
                let mut event = event.clone();
                if let Event::Submitted { debt }
                | Event::Resend { debt, .. }
                | Event::Arrived { debt }
                | Event::Drop { debt } = &mut event
                {
                    let held =
                        hands.hand_done.iter().find(|d| d.id == debt.done).and_then(Done::debt_ref);
                    if let Some(held) = held {
                        *debt = held;
                    }
                }
                by_table(hands, &event, env)
            }
            (Seed::NoClaimStillAcks, Event::Told { .. }) => {
                let mut env = env.clone();
                if let Some(c) = env.crown.as_mut() {
                    c.terms.watches = true;
                }
                by_table(hands, event, &env)
            }
            (Seed::WordsAsIdentity, Event::Raise { words, .. })
                if open.is_some_and(|h| &h.reason == words) =>
            {
                same(hands)
            }
            (Seed::ToldByAnyDelivery, Event::Told { session, done, .. }) => by_table(
                hands,
                &Event::Told { session: *session, hand: current, done: done.clone() },
                env,
            ),
            (Seed::TurnEdgeEndsHand, Event::Witnessed(Witness::TurnBegan)) => {
                Ok(Applied { hands: Hands { raised: None, ..hands.clone() }, effects: Vec::new() })
            }
            (Seed::TurnEdgeClearsDebt, Event::Witnessed(Witness::TurnBegan)) => {
                let mut out = hands.clone();
                for d in out.hand_done.iter_mut() {
                    if d.owe_worker.as_ref().is_some_and(|w| w.submitted_at.is_some()) {
                        d.owe_worker = None;
                    }
                }
                out.hand_done.retain(|d| d.owe_crown || d.owe_worker.is_some());
                Ok(Applied { hands: out, effects: Vec::new() })
            }
            (Seed::UnguardedLower, Event::CrownLower { by, session, .. }) => match current {
                Some(token) => {
                    let event = Event::CrownLower { by: *by, session: *session, token };
                    by_table(hands, &event, env)
                }
                None => by_table(hands, event, env),
            },
            (Seed::BlanketAck, Event::Told { session, hand, .. }) => {
                let done = hands.hand_done.iter().map(|d| d.id.clone()).collect();
                by_table(hands, &Event::Told { session: *session, hand: hand.clone(), done }, env)
            }
            (Seed::StaleRevAccepted, _) => {
                let mut event = event.clone();
                if let (
                    Event::Pass { token, .. }
                    | Event::CrownLower { token, .. }
                    | Event::CrownAnswer { token, .. }
                    | Event::Answer { token, .. }
                    | Event::TakeUp { token, .. }
                    | Event::Dismiss { token }
                    | Event::HandBack { token },
                    Some(now),
                ) = (&mut event, &current)
                {
                    if token.id == now.id {
                        token.rev = now.rev;
                    }
                }
                by_table(hands, &event, env)
            }
            (Seed::UndoByTokenAlone, Event::Undo { token, .. }) => {
                match open.and_then(|h| h.pending.as_ref()) {
                    Some(p) => by_table(
                        hands,
                        &Event::Undo { token: token.clone(), attempt: p.attempt },
                        env,
                    ),
                    None => by_table(hands, event, env),
                }
            }
            (Seed::GraceRestartsAtLoad, Event::Load { .. }) => {
                let mut applied = by_table(hands, event, env)?;
                if let Some(h) = applied.hands.raised.as_mut() {
                    if h.unable_since.is_some() {
                        h.unable_since = Some(env.now);
                    }
                }
                Ok(applied)
            }
            (Seed::SubmittedTwice, Event::Submitted { debt }) => {
                let mut out = hands.clone();
                match out
                    .hand_done
                    .iter_mut()
                    .find(|d| d.id == debt.done)
                    .and_then(|d| d.owe_worker.as_mut())
                {
                    Some(w) if w.submitted_at.is_some() => {
                        w.submitted_at = Some(env.now);
                        Ok(Applied { hands: out, effects: Vec::new() })
                    }
                    _ => by_table(hands, event, env),
                }
            }
            (Seed::PassForgetsItsCrown, Event::Pass { .. }) => {
                let mut applied = by_table(hands, event, env)?;
                if let Some(h) = applied.hands.raised.as_mut() {
                    h.passed_by = None;
                }
                Ok(applied)
            }
            (Seed::LateRetryResurrects, Event::Raise { id, key: Some(key), by, words, ask })
                if hands.closed_keys.iter().any(|c| &c.key == key) =>
            {
                let again = Event::Raise {
                    id: id.clone(),
                    key: Some(format!("{key}-again")),
                    by: *by,
                    words: words.clone(),
                    ask: ask.clone(),
                };
                by_table(hands, &again, env)
            }
            (
                Seed::SupervisedCrownActs,
                Event::Pass { .. }
                | Event::CrownLower { .. }
                | Event::CrownAnswer { .. }
                | Event::CrownLine { .. },
            ) => {
                let mut env = env.clone();
                if let Some(c) = env.crown.as_mut() {
                    c.terms.autonomous = true;
                }
                by_table(hands, event, &env)
            }
            (
                Seed::ArchiveIgnoresDebt,
                Event::Archive { by: Archiver::Bulk | Archiver::Crown, .. },
            ) => match by_table(hands, event, env) {
                Err(Refusal::Unfinished) => {
                    Ok(Applied { hands: hands.clone(), effects: vec![Effect::Archived] })
                }
                other => other,
            },
            (Seed::CrownLineOwesAuthor, Event::Commit { .. }) => {
                let mut applied = by_table(hands, event, env)?;
                let author = open
                    .filter(|h| h.crown_line)
                    .and_then(|h| h.by.strip_prefix("agent:"))
                    .and_then(|s| Uuid::parse_str(s).ok());
                if let (Some(author), Some(d)) = (author, applied.hands.hand_done.last_mut()) {
                    d.owe_worker = Some(Debt { session: author, ..Debt::default() });
                }
                Ok(applied)
            }
            _ => by_table(hands, event, env),
        }
    }
}
