//! Which tickets are WORKING — the one predicate behind "the checkout is
//! quiet" (a queued ask goes out) and "the board is quiet" (the merge train
//! moves). Pure: the daemon wraps it with its in-flight pastes, and it is
//! the daemon's answer that decides a delivery. The TUI reads `is_working`
//! for one HINT — whether a press that would START or WAKE a session stops to
//! ask first (T-294) — never for delivery: it cannot see the in-flight pastes
//! or the grace band, and where the two disagree the cost is a field that
//! opened where a spawn would have gone. The words a waiting card shows are
//! still the snapshot's `waits_on`.
//!
//! Working means a turn is in progress or about to be: `Spawning`,
//! `Running`, `RequiresAction` (a turn waiting on the user is still that
//! turn), `Idle{Background}` (parked on a task, the turn resumes on its own),
//! or an owed Enter (`pending_submit`). Everything else is quiet — a stop on
//! a limit (`SessionState::stopped_on_limit`, T-808: the turn ended and the
//! agent sits at its composer, QUOTA's needs-you notwithstanding), `EndTurn`
//! said its piece, `Interrupted` was the user's own Esc, `Unknown` is a
//! Claude session we lost track of and must not wait for, and a parked or dead
//! record has no turn at all. A SHELL never counts: the daemon pins a Bash
//! session at `Running` for the life of its pane (D15), so there `Running`
//! is liveness, not activity — the same line `glyphs::is_working` draws.
//! Codex additionally holds its checkout while observation is missing, even
//! when its last display state said finished. Unknown Codex state cannot
//! authorize automatic checkout operations; only fresh observation or
//! explicit parking/termination can release the hold.
//!
//! `is_mid_turn` is the one named narrowing: working minus the two clauses
//! that are about a checkout and not about the machine — `RequiresAction`
//! and a record with no pane — for the question "is the machine doing
//! anything" as against "is this turn over" (T-288's keep-awake hold). It is
//! written in terms of `is_working`, so a fifth working state — or another
//! agent kind — joins both answers at once. It adds one state back: an agent
//! idle at `Idle{Monitoring}`, quiet for the checkout, whose last word was
//! a watch or background command still running (T-939).

use std::collections::HashSet;

use crate::board::{Board, Reason, SessionKind, SessionRecord, SessionState, StopReason};

/// An agent whose turn is in progress, owed, or cannot be proved quiet.
pub fn is_working(s: &SessionRecord) -> bool {
    s.kind.is_agent()
        && (s.pending_submit
            || (s.kind == SessionKind::Codex
                && (s.codex_stopping || s.state.has_pane())
                && (s.codex_stopping
                    || s.observation_hold
                    || s.codex_side_work
                    || matches!(s.state, SessionState::Unknown { .. })))
            || (matches!(
                s.state,
                SessionState::Spawning
                    | SessionState::Running
                    | SessionState::RequiresAction { .. }
                    | SessionState::Idle { stop_reason: StopReason::Background }
            ) && !s.state.stopped_on_limit()))
}

/// A session that holds back WORDS meant for it (T-599): `is_working` minus
/// a Claude idle at its composer while background tasks run
/// (`Idle{Background}`). Claude Code takes a prompt there, and the wait may
/// be the work itself or a loop that never ends — the board cannot tell
/// which, so it lets the words through (a person's queued prompt, the
/// crown's ask, the crown's own wake) and the agent decides. Everything
/// else keeps `is_working`: the merge train's seat, the attention set, the
/// keep-awake hold, and another ticket's ask in the same checkout. Written
/// in terms of `is_working`, so the two can only ever disagree about that
/// one state — and about a stop on a limit (T-808), which is no turn in
/// progress but holds the words all the same: pasted, they would meet the
/// limit again, and a person resumes it.
pub fn holds_against_words(s: &SessionRecord) -> bool {
    (is_working(s)
        && !(matches!(s.kind, SessionKind::Claude | SessionKind::Agy)
            && s.state == (SessionState::Idle { stop_reason: StopReason::Background })
            && !s.pending_submit))
        || (s.kind.is_agent() && s.state.stopped_on_limit())
    // A compaction holds no words (T-1297). Claude Code takes them during
    // one and runs them after it, the compaction kept, by the mod's submit,
    // a paste and its Enter, a fill and either key (2.1.326, measured):
    // T-894's hold was built on a refusal that followed a person's Esc out
    // of `/compact`, not on words sent into one still running.
}

/// A seat whose next words go in now: idle at its composer, or `Failed` —
/// a `StopFailure` that was no limit (a server, a bad request, a model not
/// found) ended the turn and left the agent at its composer, which takes a
/// prompt as an idle does (T-899: a person's queued "continue" sat behind
/// a turn the API error had already ended). And nothing in
/// `holds_against_words`. What a queued ask and the crown's wake land on;
/// the daemon adds its bridge wait.
pub fn takes_words(s: &SessionRecord) -> bool {
    matches!(s.state, SessionState::Idle { .. } | SessionState::Failed { .. })
        && !holds_against_words(s)
}

/// An agent BETWEEN TURNS whose pane may be ended and its conversation kept
/// (T-808): idle at its prompt (not parked on background tasks), or stopped
/// on a limit, and working by none of `is_working`'s signs. What a tier
/// switch waits for — the daemon's `session_at_rest` and the TUI's `^n`
/// line both ask it. A plan relaunch keeps the strict idle: it pastes the
/// words on the same tier, where a limit would meet them again.
pub fn at_rest(s: &SessionRecord) -> bool {
    (matches!(s.state, SessionState::Idle { stop_reason } if stop_reason != StopReason::Background)
        || s.state.stopped_on_limit())
        && !is_working(s)
}

/// A session that holds its checkout AGAINST A PLAN ACCEPT (T-429):
/// `is_working` minus a session parked on its own plan dialog. A dialog
/// writes nothing, and three agents each waiting on theirs would otherwise
/// hold the checkout against each other forever — the board's "accept all"
/// would press none of them. Written in terms of `is_working` so the two
/// can only ever disagree about the dialog, never about what a turn is. A
/// press already in flight is the daemon's to add: the record stays at
/// `Plan` until the harness confirms it, and it is a writer from the Enter.
pub fn holds_against_accept(s: &SessionRecord) -> bool {
    is_working(s)
        && (s.state != (SessionState::RequiresAction { reason: Reason::Plan })
            // A Codex side chat writes in the same checkout while the seat's
            // own plan dialog waits (T-1571): that dialog writes nothing, the
            // side chat may.
            || (s.kind == SessionKind::Codex && s.codex_side_work && s.state.has_pane()))
}

/// A turn actually IN PROGRESS: `is_working` minus the two clauses that
/// own a CHECKOUT without keeping the MACHINE busy. A permission prompt is
/// stopped on the user, not on the machine, so nothing is lost by letting
/// the machine idle underneath it — which is the difference that matters to
/// T-288's keep-awake hold, and to nothing else so far. And a record with no
/// pane has no turn: a Codex record that is `Sleeping` or `Exited` with
/// `codex_stopping` still owns its checkout until its server confirms
/// cleanup (that is `is_working`'s answer, and the seat's), but a runtime
/// that crashed without ever confirming would hold a laptop awake forever
/// (T-357: a dismissed record on a deleted ticket did exactly that). Written
/// in terms of `is_working` on purpose: the two can then never disagree about
/// what a turn is, only about whether this one is waiting for you or has no
/// process left to wait for. (`glyphs::is_working` is narrower again —
/// `Running` alone — because a spinner may only turn for something moving.)
///
/// It inherits the Codex observation hold above, and should: a session with
/// a pane that cannot be proved quiet errs AWAKE here, which is the direction
/// a keep-awake hold exists to protect.
///
/// And it adds an agent at `Idle{Monitoring}` (T-939): the turn is over, so
/// the checkout is quiet, but the last observation listed a shell or watch
/// the agent started as running — the latest word, not proof it runs now; a
/// task's end is a turn whose Stop says so.
/// A background command lands there too once its park goes ten minutes with
/// no frame (`attention::PARK_STALE_MS`, T-483) — a rig run let the machine
/// sleep for ten hours that way. Ambient `monitor` rows never make the state
/// (T-408), and the pane bound still holds: a record with no process holds
/// nothing awake.
///
/// And an agent with a foreground (T-1100): a `!` command a person runs in
/// Claude's composer, which leaves the record idle (T-707). Only a snapshot's
/// record carries one; the daemon's own board never does.
pub fn is_mid_turn(s: &SessionRecord) -> bool {
    ((is_working(s) && !matches!(s.state, SessionState::RequiresAction { .. }))
        || (s.kind.is_agent()
            && (s.foreground.is_some()
                || s.state == (SessionState::Idle { stop_reason: StopReason::Monitoring }))))
        && s.state.has_pane()
}

/// The pure half of the daemon's sleep gate — kind × state, nothing the
/// board cannot see. `Err` is the refusal's clause, and the daemon's
/// `sleep_eligible` starts here before it adds what only it knows (the bulk
/// sweep's age floor, the Codex observation hold, a shell's live children).
/// A stop on a limit (T-808) or a plan can also be parked deliberately,
/// keeping the conversation for a wake on this tier or another. So can a
/// failed turn (T-1625): T-899's reading, a turn over with the agent at its
/// composer. Only deliberately: a failure is the person's to see, so the
/// bulk sweep, the inactivity park and a column's timer leave it, as they
/// leave a plan.
pub fn sleep_eligible(kind: SessionKind, state: &SessionState) -> Result<(), &'static str> {
    if kind.is_agent() {
        if matches!(
            state,
            SessionState::RequiresAction { reason: Reason::Plan } | SessionState::Failed { .. }
        ) {
            return Ok(());
        }
        return bulk_sleep_eligible(kind, state);
    }
    // Bash has no hook surface: Running IS its only live state, so the
    // manual path accepts it — the daemon then checks for live children.
    match state {
        SessionState::Running => Ok(()),
        _ => Err("no live shell to sleep"),
    }
}

/// Ticket and server lifecycle actions leave plan dialogs and shells open.
/// The TUI's snooze chord uses the same gate as the daemon.
pub fn bulk_sleep_eligible(kind: SessionKind, state: &SessionState) -> Result<(), &'static str> {
    if kind == SessionKind::Bash {
        Err("close the shell first (x)")
    } else if matches!(state, SessionState::Idle { .. }) || state.stopped_on_limit() {
        Ok(())
    } else {
        Err("only idle sessions sleep")
    }
}

/// What an archive, a snooze and a delete say over a ticket's open `!`
/// terminal (T-2030): off the board nothing would list it, and its shell
/// would run on unseen. One place, as [`still_awake`] is.
pub const TERMINAL_OPEN: &str = "its terminal is open — close it on its page first (x)";

/// The sentence a snooze refuses in, over a session `sleep_eligible` (or
/// the daemon's fuller gate) would not sleep: `{who} still awake — {why}`.
/// One place, so the TUI's pre-judgement and the daemon's answer are the
/// same words.
pub fn still_awake(kind: SessionKind, why: &str) -> String {
    let who = if kind.is_agent() { crate::keymap::AGENT_WORD } else { "shell" };
    format!("{who} still awake — {why}")
}

/// What a snooze and an archive say over a helper that is awake (T-2034).
pub fn helper_awake(name: &str) -> String {
    format!("{name} is still awake ∙ sleep it first")
}

/// Tickets with a working claude — deduped, in session order — plus every
/// ticket in `owed` (the daemon's one ledger of pastes it made whose
/// `UserPromptSubmit` has not landed, T-244: the turn is coming, the hook
/// just has not said so). `cwd`
/// narrows it to one checkout by string equality: every shared-checkout
/// session carries the same resolved repo root, and a worktree's sessions
/// carry its own path.
pub fn working_tickets(
    board: &Board,
    owed: &HashSet<ulid::Ulid>,
    cwd: Option<&str>,
) -> Vec<ulid::Ulid> {
    working_tickets_by(board, owed, cwd, &is_working)
}

/// `working_tickets` under another reading of "working": the plan accept's
/// (`holds_against_accept`, T-429), and a queued ask's, which lets its own
/// agent's background wait through (`holds_against_words`, T-599). The owed pastes
/// count whatever the predicate says — an Enter of ours is a writer.
pub fn working_tickets_by(
    board: &Board,
    owed: &HashSet<ulid::Ulid>,
    cwd: Option<&str>,
    working: &dyn Fn(&SessionRecord) -> bool,
) -> Vec<ulid::Ulid> {
    let mut out: Vec<ulid::Ulid> = Vec::new();
    let mut push = |t: ulid::Ulid| {
        if !out.contains(&t) {
            out.push(t);
        }
    };
    for s in &board.sessions {
        if cwd.is_some_and(|c| c != s.cwd) {
            continue;
        }
        if working(s) {
            push(s.ticket);
        }
    }
    // A set has no order; the snapshot's `waits_on` must not shuffle.
    let mut flying: Vec<ulid::Ulid> = owed.iter().copied().collect();
    flying.sort();
    for t in flying {
        let same_checkout =
            cwd.is_none_or(|c| board.sessions.iter().any(|s| s.ticket == t && s.cwd == c));
        if same_checkout {
            push(t);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Reason, StopReason};

    /// The kind × state clause the daemon's gate and the TUI's `z` share:
    /// an agent sleeps only idle, a shell only running, and the refusal
    /// sentence names who is awake in the board's own word.
    #[test]
    fn sleep_eligible_is_kind_times_state_and_names_who() {
        let idle = SessionState::Idle { stop_reason: StopReason::EndTurn };
        for kind in [SessionKind::Claude, SessionKind::Codex] {
            assert_eq!(sleep_eligible(kind, &idle), Ok(()));
            assert_eq!(
                sleep_eligible(kind, &SessionState::Running),
                Err("only idle sessions sleep")
            );
            assert_eq!(
                sleep_eligible(kind, &SessionState::Spawning),
                Err("only idle sessions sleep")
            );
        }
        assert_eq!(sleep_eligible(SessionKind::Bash, &SessionState::Running), Ok(()));
        assert_eq!(sleep_eligible(SessionKind::Bash, &idle), Err("no live shell to sleep"));
        assert_eq!(
            still_awake(SessionKind::Claude, "only idle sessions sleep"),
            format!("{} still awake — only idle sessions sleep", crate::keymap::AGENT_WORD)
        );
        assert_eq!(
            still_awake(SessionKind::Bash, "bash has live children (vim)"),
            "shell still awake — bash has live children (vim)"
        );
    }

    /// T-808: a stop on a usage limit ended its turn. It sleeps, takes a
    /// tier switch and holds no checkout, and it still holds the words a
    /// paste would lose to the limit again. The pre-T-802 `Throttled` the
    /// same; a shell has no limit.
    #[test]
    fn a_stop_on_a_limit_is_a_turn_ended_that_holds_its_words() {
        let t = ulid::Ulid::new();
        for st in
            [SessionState::RequiresAction { reason: Reason::QuotaResume }, SessionState::Throttled]
        {
            assert!(st.stopped_on_limit(), "{st:?}");
            for kind in [SessionKind::Claude, SessionKind::Codex] {
                assert_eq!(sleep_eligible(kind, &st), Ok(()), "{kind:?} {st:?}");
            }
            let mut s = session(t, SessionKind::Claude, "/r", st.clone());
            assert!(!is_working(&s), "{st:?}");
            assert!(!is_mid_turn(&s), "{st:?}");
            assert!(at_rest(&s), "{st:?}");
            assert!(holds_against_words(&s), "{st:?}");
            assert!(working_tickets(&board_with(vec![s.clone()]), &HashSet::new(), None).is_empty());
            s.pending_submit = true;
            assert!(is_working(&s) && !at_rest(&s), "an owed Enter is a turn about to start");
        }
        for st in [
            SessionState::RequiresAction { reason: Reason::Permission },
            SessionState::RequiresAction { reason: Reason::Auth },
            SessionState::Idle { stop_reason: StopReason::Background },
            SessionState::Running,
        ] {
            assert!(!st.stopped_on_limit(), "{st:?}");
            assert!(!at_rest(&session(t, SessionKind::Claude, "/r", st.clone())), "{st:?}");
        }
        let done = SessionState::Idle { stop_reason: StopReason::EndTurn };
        let s = session(t, SessionKind::Claude, "/r", done);
        assert!(at_rest(&s) && !holds_against_words(&s));
    }

    /// T-899: a turn a non-limit `StopFailure` ended takes words as an idle
    /// does; a limit, a turn in flight, a background wait's owed Enter and a
    /// dialog do not.
    #[test]
    fn a_failed_turn_takes_words_and_a_limit_does_not() {
        use crate::board::FailReason;
        let t = ulid::Ulid::new();
        for reason in [
            FailReason::Server,
            FailReason::InvalidRequest,
            FailReason::ModelNotFound,
            FailReason::MaxOutputTokens,
            FailReason::Unknown,
        ] {
            let mut s = session(t, SessionKind::Claude, "/r", SessionState::Failed { reason });
            assert!(!is_working(&s) && takes_words(&s), "{reason:?}");
            s.pending_submit = true;
            assert!(!takes_words(&s), "an owed Enter is ours: {reason:?}");
        }
        for kind in [SessionKind::Claude, SessionKind::Agy] {
            for st in [
                SessionState::Idle { stop_reason: StopReason::EndTurn },
                SessionState::Idle { stop_reason: StopReason::Background },
            ] {
                let s = session(t, kind, "/r", st.clone());
                assert!(takes_words(&s), "{kind:?} {st:?}");
                assert_eq!(
                    is_working(&s),
                    st == SessionState::Idle { stop_reason: StopReason::Background }
                );
            }
        }
        for st in [
            SessionState::RequiresAction { reason: Reason::QuotaResume },
            SessionState::Throttled,
            SessionState::Running,
            SessionState::Spawning,
            SessionState::RequiresAction { reason: Reason::Permission },
            SessionState::Sleeping,
        ] {
            assert!(!takes_words(&session(t, SessionKind::Claude, "/r", st.clone())), "{st:?}");
        }
    }

    fn session(
        ticket: ulid::Ulid,
        kind: SessionKind,
        cwd: &str,
        state: SessionState,
    ) -> SessionRecord {
        SessionRecord::new(uuid::Uuid::new_v4(), kind, ticket, vec![], cwd.into(), state)
    }

    fn board_with(sessions: Vec<SessionRecord>) -> Board {
        Board { sessions: sessions.into(), ..Board::default() }
    }

    /// A watch or a stale command park is quiet for the checkout and still
    /// the machine's work (T-939); a record with no pane, or a shell, holds
    /// nothing awake.
    #[test]
    fn monitoring_is_quiet_but_holds_the_machine() {
        let monitoring = SessionState::Idle { stop_reason: StopReason::Monitoring };
        let mut s = session(ulid::Ulid::new(), SessionKind::Claude, "/tmp", monitoring.clone());
        assert!(!is_working(&s));
        assert!(takes_words(&s) && at_rest(&s), "the turn is over");
        assert!(is_mid_turn(&s), "its tasks were last seen running");
        s.state = SessionState::Idle { stop_reason: StopReason::Background };
        assert!(is_working(&s));
        assert!(is_mid_turn(&s));
        for st in [
            SessionState::Sleeping,
            SessionState::Exited { reason: crate::board::ExitReason::Crashed },
        ] {
            s.state = st.clone();
            assert!(!is_mid_turn(&s), "{st:?} has no process to keep awake for");
        }
        let shell = session(ulid::Ulid::new(), SessionKind::Bash, "/tmp", monitoring);
        assert!(!is_mid_turn(&shell), "a shell is liveness, not activity");
    }

    /// A `!` command in an idle agent's composer holds the machine awake
    /// (T-1100) and stays quiet for the checkout, as T-707 left it; a
    /// shell's foreground holds nothing, nor a record with no pane.
    #[test]
    fn a_bash_mode_command_holds_the_machine() {
        let idle = SessionState::Idle { stop_reason: StopReason::EndTurn };
        let mut s = session(ulid::Ulid::new(), SessionKind::Claude, "/tmp", idle.clone());
        assert!(!is_mid_turn(&s), "an idle agent holds nothing");
        s.foreground = Some("cargo".into());
        assert!(is_mid_turn(&s), "its `!` command is running");
        assert!(!is_working(&s) && takes_words(&s), "the checkout reads as T-707 left it");
        s.state = SessionState::Sleeping;
        assert!(!is_mid_turn(&s), "no pane, nothing to keep awake for");
        let mut shell =
            session(ulid::Ulid::new(), SessionKind::Bash, "/tmp", SessionState::Running);
        shell.foreground = Some("cargo".into());
        assert!(!is_mid_turn(&shell), "a shell is liveness, not activity");
    }

    /// T-939's sequence through the attention machine, not a record built
    /// by hand: a Stop that lists a silent background command parks the
    /// lead at `Idle{Background}`; no frame comes for `PARK_STALE_MS`, the
    /// park falls to `Idle{Monitoring}`, and the keep-awake still holds; the
    /// turn the command's completion starts ends with a Stop that lists no
    /// task, and the hold goes. A record with no pane, or one waiting on a
    /// person, releases at every step.
    #[test]
    fn a_stale_command_park_holds_until_its_completion_turn_ends() {
        use crate::attention::{Machine, Signal, PARK_STALE_MS, SETTLE_MS};
        let mut rec = session(ulid::Ulid::new(), SessionKind::Claude, "/r", SessionState::Running);
        let check = |rec: &mut SessionRecord, state: &SessionState, holds: bool| {
            rec.state = state.clone();
            assert_eq!(is_mid_turn(rec), holds, "{state:?}");
            for gone in [
                SessionState::Sleeping,
                SessionState::Exited { reason: crate::board::ExitReason::Crashed },
            ] {
                rec.state = gone;
                assert!(!is_mid_turn(rec), "no pane beside {state:?}");
            }
            rec.state = SessionState::RequiresAction { reason: Reason::Permission };
            assert!(!is_mid_turn(rec), "a person's wait beside {state:?}");
        };
        // What `hooks::signal_with_background` makes of the lead's Stop
        // after a `Bash` result armed `backgroundTaskId`: the registry calls
        // the command work, the payload's `shell` row a watch.
        let parked_on_command = Signal::Stop {
            stop_hook_active: false,
            has_agent_id: false,
            blocking_tasks: true,
            monitoring_tasks: true,
            teammates: 0,
        };
        let mut m = Machine::new(SessionState::Running, 0);
        assert!(m.apply(&parked_on_command, 1_000).is_none(), "a leave settles");
        let parked = 1_000 + SETTLE_MS;
        let c = m.tick(parked).expect("parks");
        assert_eq!(c.to, SessionState::Idle { stop_reason: StopReason::Background });
        check(&mut rec, &c.to, true);
        assert!(m.tick(parked + PARK_STALE_MS - 1).is_none(), "the command says nothing");
        let c = m.tick(parked + PARK_STALE_MS).expect("the park goes stale");
        assert_eq!(c.to, SessionState::Idle { stop_reason: StopReason::Monitoring });
        check(&mut rec, &c.to, true);
        // The command ends: Claude Code's task notification is a turn, and
        // its Stop lists nothing left.
        let done = parked + PARK_STALE_MS + 90_000;
        let c = m.apply(&Signal::UserPromptSubmit, done).expect("the notification's turn");
        assert_eq!(c.to, SessionState::Running);
        check(&mut rec, &c.to, true);
        let finished = Signal::Stop {
            stop_hook_active: false,
            has_agent_id: false,
            blocking_tasks: false,
            monitoring_tasks: false,
            teammates: 0,
        };
        assert!(m.apply(&finished, done + 5_000).is_none(), "a leave settles");
        let c = m.tick(done + 5_000 + SETTLE_MS).expect("the turn ends");
        assert_eq!(c.to, SessionState::Idle { stop_reason: StopReason::EndTurn });
        check(&mut rec, &c.to, false);
    }

    /// Every way an agent's turn can end, against the keep-awake: a park on
    /// tasks of either class holds, the rest release. Exhaustive, so a new
    /// `StopReason` does not compile until it is decided here.
    #[test]
    fn mid_turn_over_every_stop_reason() {
        use StopReason as R;
        for reason in [R::EndTurn, R::Interrupted, R::Background, R::Monitoring, R::Unknown] {
            let holds = match reason {
                R::Background | R::Monitoring => true,
                R::EndTurn | R::Interrupted | R::Unknown => false,
            };
            for kind in [SessionKind::Claude, SessionKind::Codex] {
                let mut s = session(
                    ulid::Ulid::new(),
                    kind,
                    "/r",
                    SessionState::Idle { stop_reason: reason },
                );
                // Codex holds on missing observation; this asks the state alone.
                s.observation_hold = false;
                assert_eq!(is_mid_turn(&s), holds, "{kind:?} {reason:?}");
            }
        }
    }

    /// An agent idle at its composer with background tasks takes words
    /// (T-599) and is still working for everything else; a turn in flight,
    /// an owed Enter or a Codex holds them.
    #[test]
    fn a_background_wait_lets_words_through_and_nothing_else() {
        let mut s = session(
            ulid::Ulid::new(),
            SessionKind::Claude,
            "/tmp",
            SessionState::Idle { stop_reason: StopReason::Background },
        );
        assert!(is_working(&s), "the working set keeps it");
        assert!(!holds_against_words(&s));
        s.pending_submit = true;
        assert!(holds_against_words(&s), "an owed Enter is ours");
        s.pending_submit = false;
        for state in [SessionState::Running, SessionState::Spawning] {
            s.state = state;
            assert!(holds_against_words(&s), "{:?}", s.state);
        }
        s.state = SessionState::Idle { stop_reason: StopReason::EndTurn };
        assert!(!holds_against_words(&s));
        // A compaction in flight holds no words (T-1297: Claude Code takes
        // them and runs them after it) and is no turn.
        s.compacting = true;
        assert!(!holds_against_words(&s), "a compacting seat takes words");
        assert!(takes_words(&s));
        assert!(!is_working(&s));
    }

    #[test]
    fn a_turn_in_progress_or_owed_is_working_and_a_finished_one_is_not() {
        let t = ulid::Ulid::new();
        let working = [
            SessionState::Spawning,
            SessionState::Running,
            SessionState::RequiresAction { reason: Reason::Permission },
            SessionState::Idle { stop_reason: StopReason::Background },
        ];
        for st in working {
            assert!(is_working(&session(t, SessionKind::Claude, "/r", st.clone())), "{st:?}");
        }
        let quiet = [
            SessionState::Idle { stop_reason: StopReason::EndTurn },
            SessionState::Idle { stop_reason: StopReason::Interrupted },
            SessionState::Idle { stop_reason: StopReason::Unknown },
            SessionState::Sleeping,
            SessionState::Throttled,
            SessionState::RequiresAction { reason: Reason::QuotaResume },
            SessionState::unknown(),
        ];
        for st in quiet {
            assert!(!is_working(&session(t, SessionKind::Claude, "/r", st.clone())), "{st:?}");
        }
        let mut owed = session(
            t,
            SessionKind::Claude,
            "/r",
            SessionState::Idle { stop_reason: StopReason::Unknown },
        );
        owed.pending_submit = true;
        assert!(is_working(&owed), "an owed Enter is a turn about to start");
    }

    #[test]
    fn only_the_wait_on_a_person_is_not_mid_turn() {
        let t = ulid::Ulid::new();
        let mid = [
            SessionState::Spawning,
            SessionState::Running,
            SessionState::Idle { stop_reason: StopReason::Background },
        ];
        for st in mid {
            let s = session(t, SessionKind::Claude, "/r", st.clone());
            assert!(is_mid_turn(&s), "{st:?}");
        }
        let waiting = session(
            t,
            SessionKind::Claude,
            "/r",
            SessionState::RequiresAction { reason: Reason::Permission },
        );
        assert!(is_working(&waiting), "it is still that turn");
        assert!(!is_mid_turn(&waiting), "but it is waiting on a person, not on the machine");
        let mut owed = session(
            t,
            SessionKind::Claude,
            "/r",
            SessionState::Idle { stop_reason: StopReason::Unknown },
        );
        owed.pending_submit = true;
        assert!(is_mid_turn(&owed), "an owed Enter is a turn about to start");
        for st in [
            SessionState::Idle { stop_reason: StopReason::EndTurn },
            SessionState::Sleeping,
            SessionState::unknown(),
        ] {
            assert!(!is_mid_turn(&session(t, SessionKind::Claude, "/r", st.clone())), "{st:?}");
        }
        assert!(
            !is_mid_turn(&session(t, SessionKind::Bash, "/r", SessionState::Running)),
            "a shell is liveness, not activity — here as everywhere"
        );
    }

    /// The narrowing is written over `is_working`, so it answers for every
    /// agent kind — including the hold Codex takes when it cannot be
    /// observed, which reads as mid-turn on purpose: unprovable-quiet errs
    /// AWAKE, and awake is the safe direction for a keep-awake hold.
    #[test]
    fn the_narrowing_answers_for_codex_too() {
        let t = ulid::Ulid::new();
        let running = session(t, SessionKind::Codex, "/r", SessionState::Running);
        assert!(is_mid_turn(&running), "an agent mid-turn is one whatever its vendor");
        // A pane and no fresh observation: `is_working`'s Codex clause holds
        // the checkout, and the machine stays up under it.
        let unobserved = session(
            t,
            SessionKind::Codex,
            "/r",
            SessionState::Idle { stop_reason: StopReason::EndTurn },
        );
        assert!(unobserved.observation_hold, "a fresh Codex record starts unobserved");
        assert!(is_working(&unobserved) && is_mid_turn(&unobserved));
        // But a turn stopped on a PERSON is still stopped on a person, hold
        // or no hold: that is the one clause this predicate exists for.
        let waiting = session(
            t,
            SessionKind::Codex,
            "/r",
            SessionState::RequiresAction { reason: Reason::Permission },
        );
        assert!(is_working(&waiting));
        assert!(!is_mid_turn(&waiting));
    }

    #[test]
    fn a_shell_never_works() {
        let t = ulid::Ulid::new();
        assert!(!is_working(&session(t, SessionKind::Bash, "/r", SessionState::Running)));
    }

    #[test]
    fn codex_observation_loss_holds_a_finished_checkout_until_reconciled() {
        let mut rec = session(
            ulid::Ulid::new(),
            SessionKind::Codex,
            "/r",
            SessionState::Idle { stop_reason: StopReason::EndTurn },
        );
        assert!(is_working(&rec), "a stale completion cannot release a checkout");
        rec.observation_hold = false;
        assert!(!is_working(&rec), "fresh completion can release it");
        rec.state = SessionState::Idle { stop_reason: StopReason::Unknown };
        assert!(!is_working(&rec), "a reconciled empty input box has no active turn");
        for state in [
            SessionState::unknown(),
            SessionState::Running,
            SessionState::RequiresAction { reason: Reason::Permission },
        ] {
            rec.state = state;
            assert!(is_working(&rec), "{:?}", rec.state);
        }
        rec.observation_hold = true;
        for state in [
            SessionState::Sleeping,
            SessionState::Exited { reason: crate::board::ExitReason::Killed },
        ] {
            rec.state = state;
            assert!(!is_working(&rec), "confirmed stopped sessions release the hold");
            rec.codex_stopping = true;
            assert!(is_working(&rec), "cleanup still owns the checkout even after parking");
            rec.codex_stopping = false;
        }
    }

    #[test]
    fn cleanup_with_no_pane_owns_the_checkout_but_is_not_mid_turn() {
        // T-357: a Codex runtime that crashed before confirming cleanup keeps
        // `codex_stopping` for good. The checkout stays owned — that is the
        // doctrine — but no pane means no turn, so the keep-awake hold lets go.
        let mut rec = session(
            ulid::Ulid::new(),
            SessionKind::Codex,
            "/r",
            SessionState::Exited { reason: crate::board::ExitReason::Dismissed },
        );
        rec.codex_stopping = true;
        for state in [
            SessionState::Exited { reason: crate::board::ExitReason::Dismissed },
            SessionState::Exited { reason: crate::board::ExitReason::Crashed },
            SessionState::Sleeping,
        ] {
            rec.state = state;
            assert!(is_working(&rec), "{:?} still owns the checkout", rec.state);
            assert!(!is_mid_turn(&rec), "{:?} has no process to keep awake for", rec.state);
        }
        // With a pane the same flag is a runtime winding down: still mid-turn.
        rec.state = SessionState::Running;
        assert!(is_mid_turn(&rec));
    }

    #[test]
    fn the_checkout_filter_is_the_cwd_string_and_owed_rides_along() {
        let a = ulid::Ulid::new();
        let b = ulid::Ulid::new();
        let c = ulid::Ulid::new();
        let board = board_with(vec![
            session(a, SessionKind::Claude, "/repo", SessionState::Running),
            session(b, SessionKind::Claude, "/wt/b", SessionState::Running),
            session(
                c,
                SessionKind::Claude,
                "/repo",
                SessionState::Idle { stop_reason: StopReason::EndTurn },
            ),
            session(a, SessionKind::Bash, "/repo", SessionState::Running),
        ]);
        let none = HashSet::new();
        assert_eq!(working_tickets(&board, &none, None), vec![a, b]);
        assert_eq!(working_tickets(&board, &none, Some("/repo")), vec![a]);
        assert_eq!(working_tickets(&board, &none, Some("/wt/b")), vec![b]);
        assert!(working_tickets(&board, &none, Some("/elsewhere")).is_empty());
        let owed: HashSet<ulid::Ulid> = [c].into_iter().collect();
        assert_eq!(working_tickets(&board, &owed, Some("/repo")), vec![a, c]);
        assert_eq!(
            working_tickets(&board, &owed, Some("/wt/b")),
            vec![b],
            "c's paste is in another checkout"
        );
        assert_eq!(working_tickets(&board, &owed, None), vec![a, b, c]);
    }

    /// T-429: against a plan accept, a session on its own plan dialog holds
    /// nothing — the dialog writes nothing — while every other working
    /// clause holds as it does for a paste, and an owed Enter of ours holds
    /// whatever the state says. So three agents on three dialogs in one
    /// checkout leave it quiet, and one implementing beside them does not.
    #[test]
    fn a_plan_dialog_holds_nothing_against_an_accept() {
        let plan = SessionState::RequiresAction { reason: Reason::Plan };
        let on_dialog = session(ulid::Ulid::new(), SessionKind::Claude, "/repo", plan.clone());
        assert!(is_working(&on_dialog), "a dialog is still the turn, for a paste");
        assert!(!holds_against_accept(&on_dialog));
        for state in [
            SessionState::Spawning,
            SessionState::Running,
            SessionState::RequiresAction { reason: Reason::Permission },
            SessionState::RequiresAction { reason: Reason::Question },
            SessionState::Idle { stop_reason: StopReason::Background },
        ] {
            let s = session(ulid::Ulid::new(), SessionKind::Claude, "/repo", state.clone());
            assert!(holds_against_accept(&s), "{state:?}");
        }
        let idle = session(
            ulid::Ulid::new(),
            SessionKind::Claude,
            "/repo",
            SessionState::Idle { stop_reason: StopReason::EndTurn },
        );
        assert!(!holds_against_accept(&idle));
        let codex = session(ulid::Ulid::new(), SessionKind::Codex, "/repo", plan.clone());
        assert!(!holds_against_accept(&codex), "codex on its dialog: the same dialog");

        let (a, b, c, d) =
            (ulid::Ulid::new(), ulid::Ulid::new(), ulid::Ulid::new(), ulid::Ulid::new());
        let board = board_with(vec![
            session(a, SessionKind::Claude, "/repo", plan.clone()),
            session(b, SessionKind::Claude, "/repo", plan.clone()),
            session(c, SessionKind::Claude, "/repo", plan),
            session(d, SessionKind::Claude, "/wt/d", SessionState::Running),
        ]);
        let none = HashSet::new();
        assert_eq!(working_tickets(&board, &none, Some("/repo")), vec![a, b, c]);
        assert!(
            working_tickets_by(&board, &none, Some("/repo"), &holds_against_accept).is_empty(),
            "three dialogs hold nothing against each other"
        );
        let owed: HashSet<ulid::Ulid> = [b].into_iter().collect();
        assert_eq!(
            working_tickets_by(&board, &owed, Some("/repo"), &holds_against_accept),
            vec![b],
            "an Enter of ours holds"
        );
        assert_eq!(
            working_tickets_by(&board, &none, Some("/wt/d"), &holds_against_accept),
            vec![d]
        );
    }

    /// A Codex side chat's work (T-1571) holds the checkout on its own field:
    /// an idle seat with it is working, its own plan dialog no longer frees
    /// the checkout for another ticket's accept, and it never needs the
    /// seat's state to move.
    #[test]
    fn codex_side_work_holds_the_checkout_through_a_plan_dialog() {
        let plan = SessionState::RequiresAction { reason: Reason::Plan };
        let (s, other) = (ulid::Ulid::new(), ulid::Ulid::new());
        let mut seat = session(s, SessionKind::Codex, "/repo", plan.clone());
        seat.observation_hold = false;
        assert!(!holds_against_accept(&seat), "its dialog alone writes nothing");
        seat.codex_side_work = true;
        assert!(holds_against_accept(&seat), "the side chat may write");
        seat.state = SessionState::Idle { stop_reason: StopReason::EndTurn };
        assert!(is_working(&seat) && !at_rest(&seat));
        seat.state = SessionState::Sleeping;
        assert!(!is_working(&seat), "no pane, no side chat");
        seat.state = plan.clone();
        let board = board_with(vec![
            seat.clone(),
            session(other, SessionKind::Claude, "/repo", plan.clone()),
        ]);
        let none = HashSet::new();
        assert_eq!(
            working_tickets_by(&board, &none, Some("/repo"), &holds_against_accept),
            vec![s],
            "the other plan waits for the side chat"
        );
        seat.codex_side_work = false;
        let board = board_with(vec![seat, session(other, SessionKind::Claude, "/repo", plan)]);
        assert!(working_tickets_by(&board, &none, Some("/repo"), &holds_against_accept).is_empty());
    }
}

#[cfg(test)]
mod shell_bulk_close_tests {
    use super::*;

    #[test]
    fn only_the_individual_close_road_accepts_a_running_shell() {
        assert!(sleep_eligible(SessionKind::Bash, &SessionState::Running).is_ok());
        assert_eq!(
            bulk_sleep_eligible(SessionKind::Bash, &SessionState::Running),
            Err("close the shell first (x)")
        );
        let idle = SessionState::Idle { stop_reason: StopReason::EndTurn };
        assert!(bulk_sleep_eligible(SessionKind::Claude, &idle).is_ok());
        assert!(bulk_sleep_eligible(SessionKind::Claude, &SessionState::Running).is_err());
    }

    #[test]
    fn only_deliberate_sleep_parks_an_agent_on_a_plan() {
        for kind in [SessionKind::Claude, SessionKind::Codex, SessionKind::Agy] {
            let plan = SessionState::RequiresAction { reason: Reason::Plan };
            assert!(sleep_eligible(kind, &plan).is_ok());
            assert!(bulk_sleep_eligible(kind, &plan).is_err());
            for state in [
                SessionState::RequiresAction { reason: Reason::Question },
                SessionState::RequiresAction { reason: Reason::Permission },
                SessionState::Running,
            ] {
                assert!(sleep_eligible(kind, &state).is_err(), "{kind:?} {state:?}");
                assert!(bulk_sleep_eligible(kind, &state).is_err(), "{kind:?} {state:?}");
            }
        }
    }

    /// T-1625: a failed turn ended with the agent at its composer, so the
    /// crown's `sleep_agent` and a person's `z`/`x` park it; the bulk roads
    /// leave it for the person to see.
    #[test]
    fn only_deliberate_sleep_parks_a_failed_turn() {
        use crate::board::FailReason;
        for kind in [SessionKind::Claude, SessionKind::Codex, SessionKind::Agy] {
            for reason in [
                FailReason::Server,
                FailReason::InvalidRequest,
                FailReason::ModelNotFound,
                FailReason::MaxOutputTokens,
                FailReason::Unknown,
            ] {
                let failed = SessionState::Failed { reason };
                assert_eq!(sleep_eligible(kind, &failed), Ok(()), "{kind:?} {reason:?}");
                assert!(bulk_sleep_eligible(kind, &failed).is_err(), "{kind:?} {reason:?}");
            }
        }
        let failed = SessionState::Failed { reason: FailReason::Unknown };
        assert_eq!(sleep_eligible(SessionKind::Bash, &failed), Err("no live shell to sleep"));
    }
}
