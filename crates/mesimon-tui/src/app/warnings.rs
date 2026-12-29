//! The standing warnings (T-2177): what the chip beside the quota counts,
//! the dialog's rows, and what its keys do. What each warning says and
//! offers is `mesimon_core::warning`; this is the list, the cursor and the
//! one press.

use super::*;
use mesimon_core::command::{Notice, Recheck, RECHECK_CLEARED, RECHECK_FAILING, RECHECK_UNREAD};
use mesimon_core::warning::{self, Act};
use unicode_width::UnicodeWidthStr;

/// How a re-check a person asked for from this window came out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Checked {
    /// The condition still stands, by a read made after the press.
    Failing,
    /// The read made for the press left this one out, in the daemon's
    /// words where it has any: nothing was learned either way.
    Unread(String),
    /// Nothing came inside `warning::CHECK_SHOWN_MS`. The read is not
    /// stopped: its answer is still taken when it lands.
    NoAnswer,
    /// The daemon would not check it, in its words.
    Refused(String),
}

#[derive(Debug, Clone)]
struct Check {
    id: String,
    /// The warning's short name at the press, for the line that says it
    /// cleared: by then it is gone, and another may stand in its place.
    name: String,
    /// This window's number for the press; `None` for a check that goes by
    /// a verb of its own (the shell environment's reload).
    attempt: Option<u64>,
    at: Instant,
    out: Option<Checked>,
}

/// How long a numbered check is waited for with no answer at all: as long
/// as the daemon keeps one (`RECHECK_KEPT`), after which none can come.
const CHECK_KEPT: Duration = Duration::from_secs(120);

/// One row's check, as the dialog words it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CheckWord {
    Checking,
    Done(Checked),
}

#[derive(Debug, Default)]
pub(crate) struct State {
    /// The warnings a person put out of the count, each with the words it
    /// had: one that changes, or goes and comes back, is shown again.
    hidden: Vec<(String, String)>,
    attempts: u64,
    checks: Vec<Check>,
    /// The daemon's account of the re-checks it was asked for.
    rechecks: Vec<Recheck>,
    /// The last thing that got better, for the dialog's first line: a
    /// warning that clears leaves the list, and the person who pressed
    /// should read that it worked.
    pub(crate) cleared: Option<String>,
    /// The warning the shared `Fixing` box is waiting out.
    fixing: Option<String>,
}

impl App {
    /// Every standing warning in the count, the ones with something to
    /// press first: the daemon's notices, this window's own (a transport
    /// advisory is already among them), and the terminal slots when they
    /// run low. The crown's upgrade offer is an offer and draws as one.
    pub(crate) fn warnings(&self) -> Vec<Notice> {
        self.warnings_in(&self.ctx())
    }

    /// `warnings`, for a caller that holds the keymap's facts already (and
    /// for `ctx` itself, which counts them).
    pub(crate) fn warnings_in(&self, ctx: &Ctx) -> Vec<Notice> {
        let mut all: Vec<Notice> = self
            .notices
            .iter()
            .filter(|n| n.kind != mesimon_core::command::CROWN_UPGRADE)
            .cloned()
            .chain(self.ptys_low())
            .filter(|n| !self.warnings.hidden.iter().any(|(k, t)| k == n.key() && *t == n.text))
            .collect();
        // What holds something back and has no key still outranks what is
        // only being told.
        all.sort_by_key(|n| match warning::act(n, ctx) {
            Act::Fix { .. } => 0,
            Act::Check | Act::CheckBy(_) => 1,
            Act::Open => 2,
            Act::None if !warning::row(n).hides => 3,
            Act::None => 4,
        });
        all
    }

    /// The machine's terminal slots four fifths spent: the header said so
    /// until T-2177, as a clause nobody could act on.
    fn ptys_low(&self) -> Option<Notice> {
        let r = &self.resources;
        (r.pty_total > 0 && r.pty_used * 5 >= r.pty_total * 4).then(|| {
            Notice::new(
                warning::PTYS_LOW,
                format!("ptys {}/{} ∙ close to the limit", r.pty_used, r.pty_total),
            )
            .with_target(format!("{} of {}", r.pty_used, r.pty_total))
        })
    }

    /// The chip's words in `room` cells, or nothing with no warning: one
    /// warning by name, several by count, and at the narrowest the mark and
    /// the count alone. The key is spelled while there is room for it.
    pub(crate) fn warning_chip(&self, room: usize) -> Option<String> {
        let all = self.warnings_in(&self.frame_ctx());
        let first = all.first()?;
        let named = match all.len() {
            1 => (warning::row(first).short)(first),
            n => format!("{n} warnings"),
        };
        let named = mesimon_core::text::scrub_cells(&named, false);
        let mark = crate::glyphs::warn_mark(self.theme.glyph_tier());
        let forms = [
            format!("{mark} {named} (i)"),
            format!("{mark} {named}"),
            format!("{mark} {} warnings (i)", all.len()),
            format!("{mark} {} (i)", all.len()),
            format!("{mark}{}", all.len()),
        ];
        forms.into_iter().find(|f| f.width() <= room)
    }

    pub(crate) fn open_warnings(&mut self) {
        if self.warnings().is_empty() {
            return;
        }
        self.warnings.cleared = None;
        self.mode = Mode::Warnings { idx: 0, scroll: 0 };
    }

    /// The paging keys move the selected warning's words, inside what the
    /// last draw found past the dialog's foot.
    pub(crate) fn warning_page(&mut self, down: bool) {
        let over = self.warning_overflow.get();
        if let Mode::Warnings { scroll, .. } = &mut self.mode {
            *scroll = if down { (*scroll + 4).min(over) } else { scroll.saturating_sub(4) };
        }
    }

    /// A click on the chip is its key.
    pub(crate) fn point_warnings(&mut self) -> Result<bool> {
        self.press(&[Key::Char('i')])
    }

    /// The dialog's selected warning.
    pub(crate) fn warning_at(&self, idx: usize, ctx: &Ctx) -> Option<Notice> {
        let mut all = self.warnings_in(ctx);
        let idx = idx.min(all.len().checked_sub(1)?);
        Some(all.swap_remove(idx))
    }

    fn warning_selected(&self) -> Option<Notice> {
        let Mode::Warnings { idx, .. } = self.mode else { return None };
        self.warning_at(idx, &self.ctx())
    }

    /// How the selected row's check stands, for its line and its key.
    pub(crate) fn warning_check(&self, n: &Notice) -> Option<CheckWord> {
        let check = self.warnings.checks.iter().rev().find(|c| c.id == n.key())?;
        Some(match &check.out {
            Some(out) => CheckWord::Done(out.clone()),
            None => CheckWord::Checking,
        })
    }

    /// The facts the Warnings scope's keys are gated on.
    pub(crate) fn warning_ctx(&self, ctx: &mut Ctx) {
        ctx.warnings = self.warnings_in(ctx).len();
        let Mode::Warnings { idx, .. } = self.mode else { return };
        let Some(n) = self.warning_at(idx, ctx) else { return };
        let act = warning::act(&n, ctx);
        ctx.warning_fixes = matches!(act, Act::Fix { .. });
        ctx.warning_opens = act == Act::Open;
        ctx.warning_checks = matches!(act, Act::Check | Act::CheckBy(_));
        ctx.warning_checking = self.warning_check(&n) == Some(CheckWord::Checking);
        ctx.warning_copies = n.command.is_some() || n.path.is_some();
        ctx.warning_hides = warning::row(&n).hides;
        ctx.warning_more = self.warning_overflow.get() > 0;
    }

    /// Enter on a row: its fix, or its ticket.
    pub(crate) fn warning_act(&mut self) -> Result<()> {
        let Some(n) = self.warning_selected() else { return Ok(()) };
        match warning::act(&n, &self.ctx()) {
            Act::Fix { verb, wait, failed } => self.warning_fix(&n, verb, wait, failed),
            Act::Open => {
                let key = &n.tickets[0];
                if let Some(id) = self.board.tickets.iter().find(|t| &t.short_key == key) {
                    let id = id.id;
                    self.mode = Mode::Normal;
                    self.open_page(id);
                }
                Ok(())
            }
            Act::Check | Act::CheckBy(_) | Act::None => Ok(()),
        }
    }

    /// A fix is its Esc-menu row's verb. One with a screen of its own (a
    /// reload, an install) is pressed and left to it. One that is waited
    /// for goes through the shared failure box: `Fixing` until the warning
    /// is gone, and `Failed` with the daemon's own refusal or at the bound.
    fn warning_fix(
        &mut self,
        n: &Notice,
        verb: Verb,
        wait: Option<&'static str>,
        failed: &'static str,
    ) -> Result<()> {
        let Some(words) = wait else {
            self.mode = Mode::Normal;
            let ctx = self.ctx();
            return self.dispatch(verb, Key::Enter, Scope::Menu, &ctx);
        };
        // The retry is this warning's and this fix's, by id: the list may
        // have another fixable row first by then.
        let id = n.key().to_string();
        let again: FailureAction =
            ("Try again", Box::new(move |app: &mut App| app.warning_retry(&id, verb)));
        let command = match verb {
            Verb::RestartServer => Command::RestartServer,
            _ => return Ok(()),
        };
        // The shared box stands alone, as it does from the Esc menu: the
        // list closes under it, and `Try again` opens it again.
        self.mode = Mode::Normal;
        match self.req(command) {
            Response::Err { message } => {
                self.show_failure(FailureState::Failed, failed, vec![message], vec![again]);
            }
            _ => {
                self.warnings.fixing = Some(n.key().to_string());
                let until = Instant::now() + Duration::from_millis(warning::CHECK_SHOWN_MS);
                self.show_failure(
                    FailureState::Fixing { words, until },
                    failed,
                    // One line of the shared box, which clips a longer one.
                    vec!["It did not finish in time and may still be working.".into()],
                    vec![again],
                );
            }
        }
        self.refresh_soon()
    }

    /// `Try again` on a failed fix: the same warning's same fix, looked up
    /// again, and nothing else. A warning that has gone since needs none,
    /// and one whose fix is not offered now says so; neither falls through
    /// to whatever row is first.
    fn warning_retry(&mut self, id: &str, verb: Verb) -> Result<()> {
        let ctx = self.ctx();
        let Some(n) = self.warnings_in(&ctx).into_iter().find(|n| n.key() == id) else {
            self.status = "that warning is gone ∙ nothing left to fix".into();
            return Ok(());
        };
        match warning::act(&n, &ctx) {
            Act::Fix { verb: now, wait, failed } if now == verb => {
                self.warning_fix(&n, verb, wait, failed)
            }
            _ => {
                let failed = match warning::row(&n).act {
                    Act::Fix { failed, .. } => failed,
                    _ => "Couldn’t fix it.",
                };
                // One line of the shared box, and no retry to offer.
                let why = "This fix isn’t offered right now.".to_string();
                self.show_failure(FailureState::Failed, failed, vec![why], Vec::new());
                Ok(())
            }
        }
    }

    /// `r` on a row whose cause is outside mesimon. The press is numbered,
    /// so only the read made for it answers it; the row says `checking`
    /// for at most `CHECK_SHOWN_MS`, and Esc leaves it running.
    pub(crate) fn warning_recheck(&mut self) -> Result<()> {
        let Some(n) = self.warning_selected() else { return Ok(()) };
        let id = n.key().to_string();
        self.warnings.cleared = None;
        self.warnings.checks.retain(|c| c.id != id);
        let name = mesimon_core::text::scrub_cells(&(warning::row(&n).short)(&n), false);
        let mut check =
            Check { id: id.clone(), name, attempt: None, at: Instant::now(), out: None };
        match warning::act(&n, &self.ctx()) {
            Act::Check => {
                self.warnings.attempts += 1;
                let attempt = self.warnings.attempts;
                check.attempt = Some(attempt);
                if let Response::Err { message } = self.req(Command::RecheckWarning { id, attempt })
                {
                    check.out = Some(Checked::Refused(message));
                }
            }
            // The shell environment's own reload reads it again and says
            // how that stands on the snapshot (`ShellEnvStatus`).
            Act::CheckBy(Verb::ReloadShellEnv) => {
                if let Response::Err { message } =
                    self.req(Command::ReloadShellEnv { shell: self.shell.clone() })
                {
                    check.out = Some(Checked::Refused(message));
                }
            }
            _ => return Ok(()),
        }
        self.warnings.checks.push(check);
        self.refresh_soon()
    }

    pub(crate) fn warning_copy(&mut self) {
        let Some(n) = self.warning_selected() else { return };
        self.status = match (&n.command, &n.path) {
            (Some(command), _) => self.copy("command", command),
            (None, Some(path)) => self.copy("path", path),
            (None, None) => return,
        };
    }

    /// `x`: out of the count until its words change. Only a row that needs
    /// nothing from anyone has the key (`Row::hides`).
    pub(crate) fn warning_hide(&mut self) {
        let Some(n) = self.warning_selected() else { return };
        if !warning::row(&n).hides {
            return;
        }
        self.warnings.hidden.push((n.key().to_string(), n.text.clone()));
        self.warning_settle();
    }

    /// Keep the cursor on the list, and leave a list with nothing on it
    /// unless a line there says what just got better.
    fn warning_settle(&mut self) {
        let Mode::Warnings { idx, .. } = self.mode else { return };
        let n = self.warnings().len();
        if n == 0 && self.warnings.cleared.is_none() && self.warning_checks_out().is_empty() {
            self.mode = Mode::Normal;
        } else if idx >= n {
            self.mode = Mode::Warnings { idx: n.saturating_sub(1), scroll: 0 };
        }
    }

    /// The numbered checks still owed an answer whose warning is no longer
    /// listed (an older read cleared it while this one's was out), by name
    /// and whether the bound passed. The dialog keeps a line for each: the
    /// read asked for can still fail, so nothing is said cleared yet.
    pub(crate) fn warning_checks_out(&self) -> Vec<(String, bool)> {
        let standing = self.warnings();
        self.warnings
            .checks
            .iter()
            .filter(|c| c.attempt.is_some() && !standing.iter().any(|n| n.key() == c.id))
            .filter(|c| matches!(c.out, None | Some(Checked::NoAnswer)))
            .map(|c| (c.name.clone(), c.out.is_some()))
            .collect()
    }

    /// A snapshot landed: take its account of the re-checks, and tidy what
    /// it made untrue (a hidden warning that changed, a cursor past the end).
    pub(crate) fn absorb_warnings(&mut self, rechecks: Vec<Recheck>) {
        self.warnings.rechecks = rechecks;
        let standing: Vec<(String, String)> =
            self.notices.iter().map(|n| (n.key().to_string(), n.text.clone())).collect();
        let ptys = self.ptys_low().map(|n| (n.key().to_string(), n.text));
        self.warnings.hidden.retain(|h| standing.contains(h) || ptys.as_ref() == Some(h));
        self.poll_warnings();
        self.warning_settle();
    }

    /// Settle this window's checks. A numbered one (`r` on a forge row) is
    /// settled by the daemon's answer to that number and by nothing else:
    /// its warning leaving the list is an older read's doing, and the read
    /// asked for can still fail. One that goes by a verb has no number, and
    /// is over when its read is. The bound only changes the words. And let
    /// go of the `Fixing` box once its warning is gone. True where the
    /// frame would read differently.
    pub(crate) fn poll_warnings(&mut self) -> bool {
        let mut dirty = false;
        let standing: Vec<String> = self.warnings().iter().map(|n| n.key().to_string()).collect();
        if let Some(id) = &self.warnings.fixing {
            let fixing =
                matches!(self.failure, Some(Failure { state: FailureState::Fixing { .. }, .. }));
            if !fixing {
                self.warnings.fixing = None;
            } else if !self.notices.iter().any(|n| n.key() == id) {
                self.warnings.fixing = None;
                self.failure = None;
                self.warnings.cleared = Some("Fixed. Your agents are waking back up.".into());
                dirty = true;
            }
        }
        let shell_reading = self.shell_env.reloading;
        let rechecks = &self.warnings.rechecks;
        let mut cleared = None;
        self.warnings.checks.retain_mut(|c| {
            let answer = rechecks.iter().find(|r| r.id == c.id && Some(r.attempt) == c.attempt);
            let waited = c.at.elapsed();
            let gone = !standing.contains(&c.id);
            // A check by a verb has no numbered answer: it is over once the
            // read it began is, a moment after the press at the soonest.
            let numbered = c.attempt.is_some();
            let by_verb_over = !numbered && !shell_reading;
            let by_verb_done = by_verb_over && waited >= Duration::from_millis(1500);
            let works = match answer {
                Some(r) => r.state == RECHECK_CLEARED,
                None => by_verb_over && gone && c.out.is_none(),
            };
            if works {
                cleared = Some(c.name.clone());
                dirty = true;
                return false;
            }
            let out = match answer.map(|r| r.state.as_str()) {
                Some(RECHECK_FAILING) => Some(Checked::Failing),
                Some(RECHECK_UNREAD) => answer.map(|r| Checked::Unread(r.why.clone())),
                _ if by_verb_done => Some(Checked::Failing),
                _ if waited >= Duration::from_millis(warning::CHECK_SHOWN_MS) => {
                    Some(Checked::NoAnswer)
                }
                _ => None,
            };
            // An answer outranks the bound's "no answer", whenever it lands.
            if out.is_some()
                && out != c.out
                && !matches!(c.out, Some(Checked::Refused(_)))
                && !(out == Some(Checked::NoAnswer) && c.out.is_some())
            {
                c.out = out;
                dirty = true;
            }
            // A settled check is kept while its row is, for its line. A
            // numbered one with no answer yet is kept past its row, until
            // the answer or until none can come.
            let owed = numbered && matches!(c.out, None | Some(Checked::NoAnswer));
            let keep = if owed { waited < CHECK_KEPT } else { !(gone && c.out.is_some()) };
            dirty |= !keep;
            keep
        });
        if let Some(name) = cleared {
            // Named: a different warning may be the one selected under it
            // by now (a host signs in again and its repository still fails).
            self.warnings.cleared = Some(format!("Cleared: {name}. It is working again."));
        }
        if dirty {
            self.warning_settle();
        }
        dirty
    }

    /// A test's clock: every check out was begun `by` ago.
    #[cfg(test)]
    pub(crate) fn warning_checks_aged(&mut self, by: Duration) {
        for check in &mut self.warnings.checks {
            check.at = check.at.checked_sub(by).expect("the machine has been up that long");
        }
    }

    /// When the frame must be drawn again by itself: a check's bound.
    pub(crate) fn warning_wait(&self) -> Option<Duration> {
        let bound = Duration::from_millis(warning::CHECK_SHOWN_MS);
        self.warnings
            .checks
            .iter()
            .filter(|c| c.out.is_none())
            .map(|c| bound.saturating_sub(c.at.elapsed()).min(Duration::from_millis(500)))
            // One past the bound with no answer is let go by the clock too.
            .chain(
                self.warnings
                    .checks
                    .iter()
                    .filter(|c| c.attempt.is_some() && c.out == Some(Checked::NoAnswer))
                    .map(|c| {
                        CHECK_KEPT.saturating_sub(c.at.elapsed()).max(Duration::from_millis(500))
                    }),
            )
            .min()
    }
}
