//! Only this client's receipt may present setup failure over the current view.
use super::*;
use mesimon_core::command::{ProjectSetup, SetupChoice};
use ulid::Ulid;

const STILL: &str = "Project setup is still running.";

#[derive(Clone)]
pub(super) struct Launch {
    start: Command,
    pub(super) attempt: Ulid,
    since: u64,
    pub(super) view: Option<Screen>,
    generation: u64,
}

impl Launch {
    pub(super) fn linked(&mut self, linked: String) {
        if let Command::PromptSession { text, uploads, .. }
        | Command::PromptSessionBound { text, uploads, .. } = &mut self.start
        {
            *text = linked;
            uploads.clear();
        }
    }
}

impl App {
    pub(super) fn setup_start(&self, command: &Command) -> Option<Launch> {
        command.setup_ticket(&self.board)?;
        Some(Launch {
            start: command.clone(),
            attempt: Ulid::nil(),
            since: self.snapshot_sent,
            view: Some(self.screen.clone()),
            generation: self.input_generation,
        })
    }

    pub(super) fn setup_receipt(&mut self, launch: Option<Launch>, reply: Response) -> Response {
        let Response::SetupPending { ticket, attempt } = reply else { return reply };
        let Some(mut launch) = launch else { return Response::Provisioning };
        launch.attempt = attempt;
        launch.since = self.snapshot_sent;
        if launch.generation != self.input_generation
            && !self.failure.as_ref().is_some_and(|d| d.message == STILL)
        {
            launch.view = None;
        }
        self.setups.insert(ticket, launch);
        self.leave_setup();
        Response::Provisioning
    }

    pub(super) fn leave_setup(&mut self) {
        let subject = self.subject();
        for (ticket, launch) in &mut self.setups {
            if subject != Some(*ticket) || launch.view.as_ref() != Some(&self.screen) {
                launch.view = None;
            }
        }
    }

    pub(super) fn settle_setup(&mut self) {
        self.leave_setup();
        let mut show = None;
        self.setups.retain(|ticket, launch| {
            if self.landing <= launch.since {
                return true;
            }
            let wt = self.worktrees.iter().find(|w| w.ticket == *ticket);
            if wt.is_some_and(WorktreeItem::making) {
                return true;
            }
            let failure =
                wt.and_then(WorktreeItem::setup_failure).filter(|s| s.attempt == launch.attempt);
            if launch.view.take().is_some() {
                if self.failure.as_ref().is_some_and(|d| d.message == STILL) {
                    self.failure = None;
                }
                if let Some(s) = failure {
                    show = Some((*ticket, s.clone(), launch.start.clone()));
                }
            }
            failure.is_some()
        });
        if let Some((ticket, failure, start)) = show {
            if self.pending_spawn_focus.as_ref().is_some_and(|p| p.ticket == ticket) {
                self.pending_spawn_focus = None;
            }
            if matches!(self.mode, Mode::Normal)
                && !self.help
                && self.failure.is_none()
                && self.focus_ask.is_none()
                && self.pending_attach.is_none()
                && !self.copying()
            {
                self.setup_choices(ticket, failure, start);
            }
        }
    }

    /// A deliberate start after Esc or on a different client. Keep the
    /// original prompt on Enter, but a newly submitted prompt supersedes it.
    pub(super) fn offer_setup(&mut self, command: &Command) -> bool {
        let Some(ticket) = command.setup_ticket(&self.board) else { return false };
        let Some(failure) = self.wt_item(ticket).and_then(WorktreeItem::setup_failure).cloned()
        else {
            return false;
        };
        let saved = self.setups.get(&ticket).filter(|l| l.attempt == failure.attempt);
        let start = match (command, saved) {
            (
                Command::SpawnSession { submit_prompt: false, .. } | Command::ResumeSession { .. },
                Some(l),
            ) => l.start.clone(),
            _ => command.clone(),
        };
        self.setup_choices(ticket, failure, start);
        true
    }

    fn setup_choices(&mut self, ticket: Ulid, failure: ProjectSetup, start: Command) {
        let message = if failure.timed_out {
            "Project setup took too long. The agent didn’t start."
        } else {
            "Project setup failed. The agent didn’t start."
        };
        let mut details = failure.output;
        if details.is_empty() {
            details.push("No message was provided.".into());
        }
        let attempt = failure.attempt;
        let action = |label, choice| -> FailureAction {
            let start = start.clone();
            (label, Box::new(move |app| app.choose_setup(ticket, attempt, choice, start)))
        };
        self.status.clear();
        self.show_failure(
            FailureState::Failed,
            message,
            details,
            vec![
                action("Try again", SetupChoice::Retry),
                action("Start anyway", SetupChoice::StartAnyway),
            ],
        );
    }

    fn choose_setup(
        &mut self,
        ticket: Ulid,
        attempt: Ulid,
        choice: SetupChoice,
        start: Command,
    ) -> Result<()> {
        if self.submission.is_some() {
            self.status = "Wait for the previous request to finish.".into();
            return Ok(());
        }
        let launch = self.setup_start(&start);
        if choice == SetupChoice::Retry {
            // The two sentences exceed the frame's 62 cells. Use the next row
            // for the continuation, with no script output or actions.
            self.show_failure(
                FailureState::Fixing {
                    words: "Trying project setup again…",
                    until: Instant::now() + crate::client::FOCUS_WAIT,
                },
                STILL,
                vec!["The agent starts when it finishes.".into()],
                vec![],
            );
        }
        let rx = self.client.request_detached(Command::ResolveSetup {
            ticket,
            attempt,
            choice,
            start: Box::new(start),
        });
        self.submit_reply(rx, move |app, reply| {
            if !matches!(reply, Response::SetupPending { .. })
                && app.failure.as_ref().is_some_and(|d| d.message == STILL)
            {
                app.failure = None;
            }
            if let Response::Err { message } = app.setup_receipt(launch, reply) {
                app.status = message;
            }
            app.refresh_soon()
        })
    }
}
