//! The daemon's half of the standing warnings (T-2177): the forge's
//! troubles as one notice a target, a person's re-check of one, and the
//! clock on a message that waits behind text in an agent's box. What each
//! warning says and offers is `core/src/warning.rs`; this raises them.

use super::*;
use mesimon_core::command::{
    Recheck, RECHECK_CHECKING, RECHECK_CLEARED, RECHECK_FAILING, RECHECK_UNREAD,
};
use mesimon_core::warning;

/// How long a settled re-check stays on the snapshot, and how long one
/// that never heard from its read does: past what any client shows it for.
const RECHECK_KEPT: Duration = Duration::from_secs(120);

/// One re-check a person asked for.
#[derive(Debug, Clone)]
pub(super) struct RecheckRun {
    id: String,
    attempt: u64,
    state: &'static str,
    /// For an `unread` one, why its target was not read.
    why: String,
    /// The forge pass begun for it: its answer alone settles it. `None`
    /// while a pass begun before the ask is still out.
    gen: Option<u64>,
    /// When that pass was begun: a host's probe taken since is its answer.
    begun: Option<Instant>,
    at: Instant,
}

impl RecheckRun {
    /// Asked, and no pass begun for it yet.
    fn waits(&self) -> bool {
        self.gen.is_none() && self.state == RECHECK_CHECKING
    }

    fn settle(&mut self, state: &'static str, why: String) {
        self.state = state;
        self.why = why;
        self.at = Instant::now();
    }
}

/// One message held behind a box, for its clock: the seat and which of its
/// messages (a queued ask's order; `WAKE` for the crown's owed wakes).
pub(super) type DraftKey = (uuid::Uuid, u64);
const WAKE: u64 = u64::MAX;

impl Daemon {
    /// The forge's troubles, a notice each (T-2177): every host no CLI
    /// reads and every repository whose last call failed, so a lost
    /// sign-in on one host never hides a rate limit on another. Only a
    /// board that merges through pull requests reads a forge.
    pub(super) fn forge_notices(&self) -> Vec<Notice> {
        if !self.through_prs() {
            return Vec::new();
        }
        self.forge
            .troubles()
            .into_iter()
            .map(|t| {
                Notice::new(
                    warning::FORGE_UNREACHABLE,
                    format!("pull requests not read — {}", t.line),
                )
                .with_id(t.id)
                .with_reason(t.reason)
                .with_target(t.target)
                .with_command(t.command)
                .with_detail(t.why)
            })
            .collect()
    }

    /// `Command::RecheckWarning`: look the warning up again, refuse one
    /// that is gone or whose row is not a check, and ask for a fresh read
    /// of its target alone past its backoff. The read is queued behind one
    /// already out, whose answer was asked before the person's fix.
    pub(super) fn recheck_warning(&mut self, id: String, attempt: u64) -> Response {
        let Some(notice) = self.forge_notices().into_iter().find(|n| n.key() == id) else {
            return Response::Err { message: "that warning is no longer standing".into() };
        };
        if !warning::rechecks(&notice) {
            return Response::Err {
                message: format!(
                    "{}: mesimon reads it again by itself",
                    (warning::row(&notice).short)(&notice)
                ),
            };
        }
        // One run a warning: a second press joins the first, under its own
        // number, so the client that pressed reads its own answer.
        self.rechecks.retain(|r| r.id != id);
        self.rechecks.push(RecheckRun {
            id,
            attempt,
            state: RECHECK_CHECKING,
            why: String::new(),
            gen: None,
            begun: None,
            at: Instant::now(),
        });
        self.launch_rechecks();
        self.broadcast();
        Response::Ok
    }

    /// Begin the read the waiting re-checks asked for, unless a pass is
    /// out: `settle_rechecks` calls again when it lands. Each one's target
    /// is asked whatever its last answer's age, and the pass is tagged so
    /// only its own answer settles them.
    ///
    /// Whether a warning may be asked by hand is read again here, not only
    /// at the press: the pass a press waited behind can come back rate
    /// limited, and lifting that backoff would extend the limit. Such a
    /// press is answered `unread` and nothing is asked. True where one was.
    pub(super) fn launch_rechecks(&mut self) -> bool {
        if self.forge.inflight || !self.rechecks.iter().any(RecheckRun::waits) {
            return false;
        }
        let standing = self.forge_notices();
        let mut refused = false;
        for run in self.rechecks.iter_mut().filter(|r| r.waits()) {
            // One that has gone since the press is still read: only a
            // fresh answer says it cleared.
            if standing.iter().any(|n| n.key() == run.id && !warning::rechecks(n)) {
                run.settle(RECHECK_UNREAD, "the forge is limiting how often it can be read".into());
                refused = true;
            }
        }
        if !self.rechecks.iter().any(RecheckRun::waits) {
            return refused;
        }
        for run in self.rechecks.iter().filter(|r| r.waits()) {
            self.forge.ask_again(&run.id);
        }
        self.forge.last = None;
        let begun = Instant::now();
        self.queue_forge_sample();
        if !self.forge.inflight {
            // Nothing to read (the worktrees are still resolving, or no
            // ticket names a repository): the next pass that is begun.
            return refused;
        }
        let gen = self.forge.gen;
        for run in self.rechecks.iter_mut().filter(|r| r.waits()) {
            run.gen = Some(gen);
            run.begun = Some(begun);
        }
        refused
    }

    /// A minute's pass landed: the re-checks it was begun for are answered
    /// by what it read, and those asked while it was out begin theirs.
    ///
    /// An answer needs evidence for its own target: a repository's report
    /// in this pass (`read`, the keys it has one for), a host's probe taken
    /// since the pass was begun. A target the pass left out (a repository
    /// behind a host that is still lost is never listed) learned nothing:
    /// its old error is not "checked just now", and it is said `unread`.
    pub(super) fn settle_rechecks(&mut self, gen: u64, read: &[String]) {
        if self.rechecks.is_empty() {
            return;
        }
        let standing: Vec<String> =
            self.forge_notices().iter().map(|n| n.key().to_string()).collect();
        let forge = &self.forge;
        let mut settled = false;
        for run in self.rechecks.iter_mut().filter(|r| r.gen == Some(gen)) {
            if run.state != RECHECK_CHECKING {
                continue;
            }
            let fresh = match run.id.strip_prefix("forge:host:") {
                Some(host) => forge
                    .probes
                    .get(host)
                    .is_some_and(|p| run.begun.is_some_and(|begun| p.at >= begun)),
                None => {
                    run.id.strip_prefix("forge:repo:").is_some_and(|k| read.iter().any(|r| r == k))
                }
            };
            if !fresh {
                // Why, where it is a host that is itself a warning.
                let behind = run.id.strip_prefix("forge:repo:").and_then(|key| {
                    forge.probes.iter().find_map(|(host, p)| {
                        let lost = p.reader().is_none();
                        (lost
                            && key.strip_prefix(host.as_str()).is_some_and(|r| r.starts_with('/')))
                        .then(|| {
                            format!("{} can't be read yet", mesimon_core::text::scrub_text(host))
                        })
                    })
                });
                run.settle(RECHECK_UNREAD, behind.unwrap_or_default());
            } else if standing.contains(&run.id) {
                run.settle(RECHECK_FAILING, String::new());
            } else {
                run.settle(RECHECK_CLEARED, String::new());
            }
            settled = true;
        }
        if self.launch_rechecks() || settled {
            self.broadcast();
        }
    }

    pub(super) fn rechecks_snapshot(&self) -> Vec<Recheck> {
        self.rechecks
            .iter()
            .map(|r| Recheck {
                id: r.id.clone(),
                attempt: r.attempt,
                state: r.state.into(),
                why: r.why.clone(),
            })
            .collect()
    }

    /// The tick's stage: begin a re-check its pass was not begun for, drop
    /// the old ones, and move the held-draft clocks. True where a snapshot
    /// would read differently. Memory alone: nothing is forked or asked.
    pub(super) fn tick_warnings(&mut self, now: u64) -> bool {
        let refused = self.launch_rechecks();
        let before = self.rechecks.len();
        self.rechecks.retain(|r| r.at.elapsed() < RECHECK_KEPT);
        let holds = self.draft_holds();
        self.draft_since.retain(|key, _| holds.iter().any(|(k, ..)| k == key));
        for (key, ..) in &holds {
            self.draft_since.entry(*key).or_insert(now);
        }
        // Against what the last tick showed: a clock crosses its minute
        // between two ticks, with nothing else moving.
        let shown = self.box_held_keys(now);
        let moved = shown != self.draft_shown;
        self.draft_shown = shown;
        before != self.rechecks.len() || moved || refused
    }

    /// Every message that waits right now behind text left in its agent's
    /// box, and nothing else: a queued ask the drain would send but for a
    /// draft read in the composer with every client on the pane idle past
    /// the bound, and the crown's owed wakes held the same way. Each with
    /// its ticket and whether the text may be the board's own (`unsent`
    /// words it could not confirm sent).
    ///
    /// Not held here, so their clock starts over: a person typing (a
    /// client heard from inside the bound), a box not read or read as a
    /// dialog, a seat mid-turn or behind a busy checkout, an ask held for
    /// a person's own send, a hand's answer on its way in, and a paste of
    /// the board's still owed its ack.
    fn draft_holds(&self) -> Vec<(DraftKey, ulid::Ulid, bool)> {
        let unsure = |id: uuid::Uuid| self.board.session(id).is_some_and(|s| s.unsent.is_some());
        let mut holds = Vec::new();
        for q in &self.queued {
            let QueuedSeat::Pane(id) = q.seat else { continue };
            if q.held_for_person()
                || self.owed.contains_key(&id)
                || self.hand_input_reserved(id)
                || !self.session_takes_words(id)
                || !self.ask_holders(q).is_empty()
            {
                continue;
            }
            if self.queued_person_hold(id, q) == Some(AskHold::Box(BoxRead::Draft)) {
                holds.push(((id, q.queued_order), q.ticket, unsure(id)));
            }
        }
        if let Some(crown) = self.board.crown_holder().map(|t| t.id) {
            use crownwake::{PersonHold, WakeHold};
            if !self.crown_wakes.is_empty()
                && self.crown_wake_blocked(crown) == Some(WakeHold::Person(PersonHold::Draft))
            {
                if let QueuedSeat::Pane(id) = self.seat_of(crown) {
                    holds.push(((id, WAKE), crown, unsure(id)));
                }
            }
        }
        holds
    }

    /// The held messages whose clock has run `BOX_HELD_AFTER_MS`, a notice
    /// a ticket: since its oldest, and "text" where any may be the board's.
    pub(super) fn box_held_notices(&self, now: u64) -> Vec<Notice> {
        let mut by_ticket: Vec<(ulid::Ulid, u64, bool)> = Vec::new();
        for (key, ticket, unsure) in self.draft_holds() {
            let Some(since) = self.draft_since.get(&key).copied() else { continue };
            if now.saturating_sub(since) < warning::BOX_HELD_AFTER_MS {
                continue;
            }
            match by_ticket.iter_mut().find(|(t, ..)| *t == ticket) {
                Some(row) => *row = (ticket, row.1.min(since), row.2 || unsure),
                None => by_ticket.push((ticket, since, unsure)),
            }
        }
        by_ticket
            .into_iter()
            .filter_map(|(ticket, since, unsure)| {
                let key = self.board.ticket(ticket)?.short_key.clone();
                let text = format!("{key}: a message waits behind unsent text in its agent's box");
                Some(
                    Notice::new(warning::BOX_HELD, text)
                        .with_id(format!("{}:{key}", warning::BOX_HELD))
                        .with_reason(if unsure { "text" } else { "" })
                        .with_tickets(vec![key])
                        .since(since),
                )
            })
            .collect()
    }

    fn box_held_keys(&self, now: u64) -> Vec<(String, String)> {
        self.box_held_notices(now).into_iter().map(|n| (n.id, n.reason)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::{Cli, HostProbe};
    use crate::server::arrival_tests::forge_bed;
    use mesimon_core::board::MergeInto;
    use mesimon_core::forge::{sign_in_trouble, Forge};

    fn lost(host: &str) -> HostProbe {
        HostProbe {
            cli: Some(Cli { forge: Forge::GitLab, bin: "glab".into() }),
            at: Instant::now(),
            viewer: None,
            lost: Some(sign_in_trouble(Forge::GitLab, host, "token expired")),
        }
    }

    fn states(d: &Daemon) -> Vec<(String, u64, String)> {
        d.rechecks_snapshot().into_iter().map(|r| (r.id, r.attempt, r.state)).collect()
    }

    /// A pass's answer: the hosts it probed and the repositories it read.
    fn pass(probes: &[(&str, HostProbe)], repos: &[(&str, Option<&str>)]) -> crate::forge::Sample {
        crate::forge::Sample {
            probes: probes.iter().map(|(h, p)| (h.to_string(), p.clone())).collect(),
            repos: repos
                .iter()
                .map(|(key, error)| crate::forge::RepoReport {
                    key: key.to_string(),
                    path: key.to_string(),
                    error: error.map(str::to_string),
                })
                .collect(),
            ..Default::default()
        }
    }

    /// A board that merges through pull requests with one worktree to
    /// read, so a pass has something to ask.
    fn reading(name: &str) -> crate::server::crownask::ledger_tests::Bed {
        use crate::worktree::{Binding, BindingStatus};
        let mut b = forge_bed(name, "tip");
        b.d.board.merge_into = MergeInto::PullRequests;
        let dir = b.d.paths.repo_root.join("worktree");
        let binding = Binding::new(
            dir,
            "msmn/T-2".into(),
            "base".into(),
            "head".into(),
            BindingStatus::Attached,
        );
        b.d.worktrees.insert(b.worker, binding);
        assert!(b.d.forge_query(None).is_some());
        b
    }

    /// Guardrail 1: one warning a failing target, each with its own id,
    /// reason and fix, so a lost sign-in on one host never hides a rate
    /// limit on another; and only a board that merges through pull
    /// requests has any.
    #[test]
    fn every_failing_host_and_repository_is_its_own_warning() {
        let mut b = forge_bed("warn-targets", "tip");
        let d = &mut b.d;
        d.forge.probes.insert("gitlab.com".into(), lost("gitlab.com"));
        d.forge.errors.push(("o/limited".into(), "HTTP 429: secondary rate limit".into()));
        d.forge.errors.push(("o/down".into(), "HTTP 502".into()));
        assert!(d.forge_notices().is_empty(), "a board that merges locally reads no forge");
        d.board.merge_into = MergeInto::PullRequests;
        let notices = d.forge_notices();
        let rows: Vec<(&str, &str, Option<&str>)> =
            notices.iter().map(|n| (n.key(), n.reason.as_str(), n.target.as_deref())).collect();
        assert_eq!(
            rows,
            [
                ("forge:host:gitlab.com", "sign_in", Some("gitlab.com")),
                ("forge:repo:o/limited", "rate_limited", Some("o/limited")),
                ("forge:repo:o/down", "", Some("o/down")),
            ]
        );
        assert_eq!(notices[0].command.as_deref(), Some("glab auth login --hostname gitlab.com"));
        assert_eq!(notices[0].detail.as_deref(), Some("gitlab.com sign-in: token expired"));
        assert!(notices.iter().all(|n| n.kind == warning::FORGE_UNREACHABLE));
        // Every client's one line is still the first of them, as before.
        assert_eq!(
            d.forge.trouble().as_deref(),
            Some("gitlab.com sign-in: token expired (glab auth login --hostname gitlab.com)")
        );
        assert!(warning::rechecks(&notices[0]) && warning::rechecks(&notices[2]));
        assert!(!warning::rechecks(&notices[1]), "a rate limit is never asked again by hand");
    }

    /// Guardrail 1, the re-check: looked up again by id, refused where it
    /// is gone or rate limited, queued behind a pass already out, and
    /// answered only by the pass begun for it.
    #[test]
    fn a_recheck_waits_for_its_own_pass_and_reports_only_its_fresh_answer() {
        let mut b = reading("warn-recheck");
        let d = &mut b.d;
        d.forge.probes.insert("gitlab.com".into(), lost("gitlab.com"));
        d.forge.errors.push(("o/limited".into(), "HTTP 429: secondary rate limit".into()));
        // Gone, and rate limited: refused in words, nothing queued.
        let refused = |r: Response| matches!(r, Response::Err { .. });
        assert!(refused(d.recheck_warning("forge:host:nowhere".into(), 1)));
        assert!(refused(d.recheck_warning("forge:repo:o/limited".into(), 2)));
        assert!(refused(d.recheck_warning("box_held:T-1".into(), 3)), "not a check");
        assert!(d.rechecks.is_empty() && d.forge.forced.is_empty());
        // A pass asked before the person's fix is out: the re-check waits
        // behind it, and that pass's answer is not its answer.
        d.forge.inflight = true;
        d.forge.gen = 7;
        assert!(matches!(d.recheck_warning("forge:host:gitlab.com".into(), 4), Response::Ok));
        assert_eq!(states(d), [("forge:host:gitlab.com".into(), 4, "checking".into())]);
        assert_eq!(d.rechecks[0].gen, None, "no pass is its own yet");
        // The old pass lands with the host healed by coincidence: still
        // not this check's answer, and its own pass is begun now, with the
        // host asked whatever its probe's age.
        d.on_forge_sampled(7, crate::forge::Sample::default());
        assert_eq!(states(d)[0].2, "checking", "an older read answers nothing");
        assert!(d.forge.inflight, "its own pass is out");
        let own = d.forge.gen;
        assert_ne!(own, 7);
        assert_eq!(d.rechecks[0].gen, Some(own));
        assert!(d.forge.forced.contains("gitlab.com"));
        // A second press joins it under its own number.
        assert!(matches!(d.recheck_warning("forge:host:gitlab.com".into(), 5), Response::Ok));
        assert_eq!(states(d).len(), 1);
        assert_eq!(d.rechecks[0].gen, None, "queued behind the pass that is out");
        // That pass lands with the sign-in still lost: the earlier press's
        // pass, so the later press is begun, not answered.
        d.on_forge_sampled(own, crate::forge::Sample::default());
        assert_eq!(states(d)[0].2, "checking");
        let second = d.forge.gen;
        assert_eq!(d.rechecks[0].gen, Some(second));
        d.on_forge_sampled(second, pass(&[("gitlab.com", lost("gitlab.com"))], &[]));
        assert_eq!(states(d)[0], ("forge:host:gitlab.com".into(), 5, "failing".into()));
        // Signed in again: a fresh pass for a fresh press says cleared.
        assert!(matches!(d.recheck_warning("forge:host:gitlab.com".into(), 6), Response::Ok));
        let third = d.forge.gen;
        let signed_in = HostProbe { lost: None, at: Instant::now(), ..lost("gitlab.com") };
        d.on_forge_sampled(third, pass(&[("gitlab.com", signed_in)], &[]));
        assert_eq!(states(d)[0], ("forge:host:gitlab.com".into(), 6, "cleared".into()));
        assert!(d.forge_notices().iter().all(|n| n.key() != "forge:host:gitlab.com"));
    }

    /// A repository's re-check takes it out of its backoff, and only it.
    #[test]
    fn a_repositorys_recheck_lifts_its_own_backoff() {
        let mut b = forge_bed("warn-backoff", "tip");
        let d = &mut b.d;
        d.board.merge_into = MergeInto::PullRequests;
        for key in ["o/down", "o/other"] {
            d.forge.errors.push((key.into(), "HTTP 502".into()));
            d.forge.asked.insert(key.into(), Instant::now());
        }
        assert!(d.forge.backing_off("o/down") && d.forge.backing_off("o/other"));
        d.forge.inflight = true;
        assert!(matches!(d.recheck_warning("forge:repo:o/down".into(), 1), Response::Ok));
        assert!(d.forge.backing_off("o/down"), "not before its own pass is begun");
        d.forge.inflight = false;
        d.forge.ask_again("forge:repo:o/down");
        assert!(!d.forge.backing_off("o/down"));
        assert!(d.forge.backing_off("o/other"), "the one asked about, alone");
    }

    /// Astra's P1 (2026-12-29): a repository behind a host that is still
    /// lost is never listed, so the pass begun for its re-check brings no
    /// report for it. Its old error is not "checked just now": the press
    /// is answered `unread` with the host named. The same press with a
    /// report is `failing` or `cleared` by that report, and a host is
    /// answered only by a probe taken since its pass was begun.
    #[test]
    fn a_recheck_is_answered_only_by_a_read_of_its_own_target() {
        let mut b = reading("warn-evidence");
        let d = &mut b.d;
        let (repo, id) = ("gitlab.com/o/r", "forge:repo:gitlab.com/o/r");
        d.forge.probes.insert("gitlab.com".into(), lost("gitlab.com"));
        d.forge.errors.push((repo.into(), "HTTP 502".into()));
        let land = |d: &mut Daemon, attempt: u64, sample: crate::forge::Sample| {
            assert!(matches!(d.recheck_warning(id.into(), attempt), Response::Ok));
            assert_eq!(d.rechecks[0].gen, Some(d.forge.gen), "its own pass is out");
            d.on_forge_sampled(d.forge.gen, sample);
            d.rechecks_snapshot().remove(0)
        };
        // The host is still lost: the repository was left out of the pass.
        let skipped = land(d, 1, pass(&[("gitlab.com", lost("gitlab.com"))], &[]));
        assert_eq!((skipped.attempt, skipped.state.as_str()), (1, "unread"));
        assert_eq!(skipped.why, "gitlab.com can't be read yet");
        assert!(d.forge_notices().iter().any(|n| n.key() == id), "its warning still stands");
        // Read, and it failed again: that is a check.
        let failing = land(d, 2, pass(&[], &[(repo, Some("HTTP 502"))]));
        assert_eq!((failing.state.as_str(), failing.why.as_str()), ("failing", ""));
        // Read, and it answered.
        let cleared = land(d, 3, pass(&[], &[(repo, None)]));
        assert_eq!(cleared.state, "cleared");
        assert!(d.forge_notices().iter().all(|n| n.key() != id));
        // A host: the probe it had before the press is no answer either.
        let host = "forge:host:gitlab.com";
        assert!(matches!(d.recheck_warning(host.into(), 4), Response::Ok));
        d.on_forge_sampled(d.forge.gen, pass(&[], &[]));
        let unread = d.rechecks_snapshot().into_iter().find(|r| r.id == host).unwrap();
        assert_eq!((unread.state.as_str(), unread.why.as_str()), ("unread", ""));
    }

    /// Astra's P1 (2026-12-29): `r` on a failing repository while a pass
    /// is out waits behind it. That pass comes back 429 and the backoff is
    /// the rate limit's now: the queued press is read again as it is
    /// begun, answered `unread`, and lifts nothing. Beside it, a press
    /// whose wait ends in an ordinary failure is begun and lifts its own.
    #[test]
    fn a_queued_recheck_never_lifts_a_rate_limit_that_landed_while_it_waited() {
        let mut b = reading("warn-queued-429");
        let d = &mut b.d;
        for key in ["o/limited", "o/down"] {
            d.forge.errors.push((key.into(), "HTTP 502".into()));
        }
        d.forge.inflight = true;
        d.forge.gen = 7;
        assert!(matches!(d.recheck_warning("forge:repo:o/limited".into(), 1), Response::Ok));
        assert!(d.rechecks[0].waits(), "queued behind the pass that is out");
        d.on_forge_sampled(
            7,
            pass(&[], &[("o/limited", Some("HTTP 429: secondary rate limit")), ("o/down", None)]),
        );
        let said = d.rechecks_snapshot().remove(0);
        assert_eq!((said.attempt, said.state.as_str()), (1, "unread"));
        assert_eq!(said.why, "the forge is limiting how often it can be read");
        assert!(d.forge.backing_off("o/limited"), "the rate limit's backoff stands");
        assert!(!d.forge.inflight, "and no pass was begun for it");
        assert!(matches!(
            d.recheck_warning("forge:repo:o/limited".into(), 2),
            Response::Err { .. }
        ));
        // The neighbour: an ordinary failure while it waited is still a
        // check, begun now and past its backoff.
        d.forge.errors.push(("o/down".into(), "HTTP 502".into()));
        d.forge.inflight = true;
        let out = d.forge.gen;
        assert!(matches!(d.recheck_warning("forge:repo:o/down".into(), 3), Response::Ok));
        d.on_forge_sampled(out, pass(&[], &[("o/down", Some("HTTP 502"))]));
        assert!(d.forge.backing_off("o/limited"));
        assert!(!d.forge.backing_off("o/down"), "its backoff is lifted for its own pass");
        let run = d.rechecks.iter().find(|r| r.id == "forge:repo:o/down").unwrap();
        assert_eq!((run.state, run.gen), ("checking", Some(d.forge.gen)));
        assert!(d.forge.inflight && d.forge.gen != out);
        // A tick that finds a waiting press rate limited says the snapshot moved.
        d.on_forge_sampled(d.forge.gen, pass(&[], &[("o/down", Some("HTTP 502"))]));
        d.forge.inflight = true;
        assert!(matches!(d.recheck_warning("forge:repo:o/down".into(), 4), Response::Ok));
        d.forge.errors.retain(|(k, _)| k != "o/down");
        d.forge.errors.push(("o/down".into(), "HTTP 429".into()));
        d.forge.inflight = false;
        assert!(d.tick_warnings(now_ms()), "the refusal is pushed");
        assert_eq!(d.rechecks_snapshot().last().unwrap().state, "unread");
    }

    /// Astra's P1 (2026-12-29): GitLab's account lookup can answer 429. A
    /// host lost that way is a rate limit, with no check by hand and no
    /// sign-in to run; the same lookup failing any other way still has `r`.
    #[test]
    fn a_rate_limited_account_lookup_offers_no_check_by_hand() {
        use mesimon_core::forge::account_trouble;
        let mut b = reading("warn-account-429");
        let d = &mut b.d;
        let unknown = |why: &str| HostProbe {
            lost: Some(account_trouble("gitlab.com", why, 1)),
            ..lost("gitlab.com")
        };
        d.forge.probes.insert(
            "gitlab.com".into(),
            unknown("GET https://gitlab.com/api/v4/user: 429 Too Many Requests"),
        );
        let n = d.forge_notices().remove(0);
        assert_eq!((n.key(), n.reason.as_str()), ("forge:host:gitlab.com", "rate_limited"));
        assert!(!warning::rechecks(&n) && n.command.is_none());
        assert!(matches!(
            d.recheck_warning("forge:host:gitlab.com".into(), 1),
            Response::Err { .. }
        ));
        assert!(d.rechecks.is_empty() && d.forge.forced.is_empty());
        // A sign-in the forge answers 429 to is the same: no login is offered.
        d.forge.probes.insert(
            "gitlab.com".into(),
            HostProbe {
                lost: Some(sign_in_trouble(Forge::GitLab, "gitlab.com", "HTTP 429")),
                ..lost("gitlab.com")
            },
        );
        let n = d.forge_notices().remove(0);
        assert_eq!((n.reason.as_str(), n.command.as_deref()), ("rate_limited", None));
        // The neighbour: the network, which a person can fix and ask about.
        d.forge.probes.insert("gitlab.com".into(), unknown("HTTP 502: Bad Gateway"));
        let n = d.forge_notices().remove(0);
        assert_eq!(n.reason, "account");
        assert!(warning::rechecks(&n));
        assert!(matches!(d.recheck_warning("forge:host:gitlab.com".into(), 2), Response::Ok));
    }
}
