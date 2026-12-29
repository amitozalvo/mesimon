//! A failed script blocks agent launches, independently of the folder's ownership.
use super::*;
use mesimon_core::command::{ProjectSetup, SetupChoice};
use mesimon_core::text::{scrub_text, tail_bytes};
use ulid::Ulid;

pub(super) fn failure(
    attempt: Option<Ulid>,
    reports: &[worktree::InitReport],
) -> Option<ProjectSetup> {
    let failed = reports.iter().filter(|r| !r.run.ok());
    let first = failed.clone().next()?;
    let mut output: Vec<_> = first
        .output
        .lines()
        .rev()
        .map(scrub_text)
        .filter(|l| !l.trim().is_empty())
        .take(2)
        .map(|l| tail_bytes(&l, 256).to_owned())
        .collect();
    output.reverse();
    // Ulid::default() is nil; an unnumbered failure still needs a fresh attempt id.
    let attempt = match attempt {
        Some(id) => id,
        None => Ulid::new(),
    };
    Some(ProjectSetup {
        attempt,
        failed: failed.map(|r| r.leg.clone()).collect(),
        output,
        timed_out: first.run.timed_out,
    })
}

pub(super) fn setup_words(s: &ProjectSetup, wake: bool) -> String {
    let reason = if s.timed_out { "timed out" } else { "failed" };
    let mut words = format!("Project setup {reason}. A new start retries setup.");
    if let Some(last) = s.output.last() {
        words.push_str(" Script output: ");
        if wake {
            words.push_str(tail_bytes(last, 170));
        } else {
            words.push_str(&s.output.join(" / "));
        }
    }
    words
}

impl Daemon {
    pub(super) fn setup_blocked(&self, ticket: Ulid) -> Option<&ProjectSetup> {
        let b = self.worktrees.get(&ticket)?;
        b.setup.as_ref().filter(|s| b.status == BindingStatus::Attached && !s.failed.is_empty())
    }

    // Only the request itself gets one retry. A later queue drain, replay
    // or automated wake cannot keep running a failing script.
    pub(super) fn explicit_start<R>(
        &mut self,
        ticket: Ulid,
        start: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let prior = self.setup_retry.replace(ticket);
        let answer = start(self);
        self.setup_retry = prior;
        answer
    }

    pub(super) fn handle_launch(
        &mut self,
        env: Envelope,
        protocol: u32,
        stream: &Arc<Mutex<UnixStream>>,
    ) -> Response {
        let ticket = match (&env.principal, &env.command) {
            (Principal::Local, Command::ResolveSetup { ticket, .. }) => Some(*ticket),
            (Principal::Local, cmd) => cmd.setup_ticket(&self.board),
            (
                Principal::Agent { .. },
                Command::AgentStartTicket { key, .. }
                | Command::AgentHelper { key, .. }
                | Command::AgentAskTicket { key, .. },
            ) => self.board.ticket_by_key(key).map(|t| t.id),
            _ => None,
        };
        let Some(ticket) = ticket else { return self.handle_compatible(env, protocol, stream) };
        let local = env.principal == Principal::Local;
        let attempt =
            |d: &Self| d.worktrees.get(&ticket).and_then(|b| b.setup.as_ref()).map(|s| s.attempt);
        let before = if matches!(env.command, Command::ResolveSetup { .. }) {
            // The action must be authorized before looking at the binding.
            None
        } else {
            attempt(self)
        };
        let reply = self.explicit_start(ticket, |d| d.handle_compatible(env, protocol, stream));
        if local && matches!(reply, Response::Provisioning) {
            if let Some(attempt) = attempt(self).filter(|a| Some(*a) != before) {
                return Response::SetupPending { ticket, attempt };
            }
        }
        reply
    }

    pub(super) fn resolve_setup(
        &mut self,
        ticket: Ulid,
        attempt: Ulid,
        choice: SetupChoice,
        start: Command,
        stream: &Arc<Mutex<UnixStream>>,
    ) -> Response {
        if self.worktrees_barred
            || self.setup_blocked(ticket).is_none_or(|s| s.attempt != attempt)
            || start.setup_ticket(&self.board) != Some(ticket)
            || self.open_ticket(ticket).is_err()
            || self.seat_start_refusal(ticket).is_some()
        {
            return Response::Err { message: "This ticket changed. Open it again.".into() };
        }
        if matches!(&start, Command::PromptSession { uploads, .. } | Command::PromptSessionBound { uploads, .. } if !uploads.is_empty())
        {
            return Response::Err {
                message: "Start the agent first, then attach your files.".into(),
            };
        }
        if choice == SetupChoice::StartAnyway {
            // Acceptance is durable even when a merge or pane cleanup parks the start.
            if let Some(b) = self.worktrees.get_mut(&ticket) {
                b.setup = None;
            }
            self.persist_worktrees();
            self.broadcast();
        }
        self.handle(Envelope { principal: Principal::Local, command: start }, stream)
    }
}

#[test]
fn setup_tail_is_scrubbed_and_fits_the_failure_wake() {
    let report = worktree::InitReport {
        leg: String::new(),
        run: mesimon_core::workspace::InitRun { exit: None, timed_out: true, ms: 10 },
        output: format!("older\none\x1b\n{}last\n\n", "界".repeat(150)),
    };
    let setup = failure(None, &[report]).unwrap();
    assert_ne!(setup.attempt, Ulid::nil());
    assert_eq!(setup.output.len(), 2);
    assert!(!setup.output[0].contains('\x1b'));
    assert!(setup.output[1].len() <= 256);
    let wake = setup_words(&setup, true);
    assert!(wake.len() <= 240 && wake.ends_with("last"), "{wake}");
    assert!(setup_words(&setup, false).contains("one"));
}
