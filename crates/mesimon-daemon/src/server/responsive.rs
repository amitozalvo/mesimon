//! Slow tmux lifecycle work must not occupy the board's writer (T-1314).
//! Reservations stay on the writer until each worker's completion lands.
use super::*;

#[derive(Default)]
pub(super) struct Jobs {
    pub attempt: Option<(Instant, Sender<ClientReply>)>,
    pub park_checks: std::collections::HashSet<uuid::Uuid>,
    pub reaping: HashMap<String, Instant>,
    /// Prior state while an inactivity worker attempts the initial TERM.
    pub parking: HashMap<String, (uuid::Uuid, SessionState)>,
    pub resumes: std::collections::HashSet<uuid::Uuid>,
    pub shell_wakes: std::collections::HashSet<uuid::Uuid>,
    pub focusing: Option<Focusing>,
    pub opening: Option<Opening>,
    /// The terminals a worker is closing (T-2030), each with its caller's reply.
    pub closing: HashMap<ulid::Ulid, Option<Sender<ClientReply>>>,
    /// Whose worker answers the request in hand, not the writer's turn.
    pub parked: Option<Parked>,
    pub status_writing: bool,
}

pub(super) enum Reap {
    Gone,
    Retry,
    StopFailed(String),
}

/// An error looking up or signalling a pane is harmless only if a complete
/// inspection establishes that there is no live process left under its name.
pub(super) fn stop_session(
    backend: &TmuxBackend,
    sid: &str,
    key: Option<&str>,
) -> Result<(), String> {
    if let Err(error) = backend.signal_checked(sid, key) {
        if !absence_proven(&backend.panes(), backend, |panes| {
            !panes.iter().any(|p| p.session_name == sid && !p.pane_dead)
        }) {
            return Err(format!("could not stop session: {error}"));
        }
    }
    Ok(())
}

pub(super) enum Parked {
    Focusing,
    Opening,
    Closing(ulid::Ulid),
}

pub(super) struct Opening {
    pub ticket: Option<ulid::Ulid>,
    pub by: Weak<Mutex<UnixStream>>,
    pub reply: Option<Sender<ClientReply>>,
}

pub(super) struct Focusing {
    session: uuid::Uuid,
    key: Option<String>,
    by: Weak<Mutex<UnixStream>>,
    reply: Option<Sender<ClientReply>>,
}

pub(super) type CheckedFocus = Result<(UnixStream, Vec<String>, String), FocusUnavailableReason>;

pub(super) enum Opened {
    Focus(CheckedFocus),
    Terminal(Result<(UnixStream, Option<String>), String>, Vec<(&'static str, Duration)>),
}

pub(super) fn retry() -> ClientReply {
    ClientReply {
        response: Response::FocusUnavailable { reason: FocusUnavailableReason::TryAgain },
        delivered: None,
        told: None,
    }
}

impl Daemon {
    fn open_worker(&mut self, work: impl FnOnce() -> Opened + Send + 'static) {
        let attempt = self.responsive.attempt.take();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let until = attempt
                .as_ref()
                .map(|a| a.0)
                .unwrap_or_else(|| Instant::now() + Duration::from_millis(2750));
            // Leave the writer time to process completion before the independent
            // connection deadline. Expired work can never grant focus.
            let finish = until - Duration::from_millis(100);
            let notify = move || {
                let Some((_, reply)) = attempt else { return };
                let _ = reply.send(ClientReply {
                    response: Response::FocusRepairing,
                    delivered: None,
                    told: None,
                });
            };
            let result = mesimon_backend_tmux::during_open(finish, notify, work);
            let _ = tx.send(Msg::OpenFinished(finish, result));
        });
    }

    pub(super) fn open_finished(&mut self, result: Opened, expired: bool) {
        match result {
            Opened::Focus(r) => {
                self.focus_checked(if expired { Err(FocusUnavailableReason::TryAgain) } else { r })
            }
            Opened::Terminal(r, t) if !expired => self.terminal_opened(r, t),
            Opened::Terminal(_, _) => {
                if let Some(opening) = self.responsive.opening.take() {
                    if self.focus.as_ref().is_some_and(|f| {
                        f.by.ptr_eq(&opening.by)
                            && f.what == Focus::Terminal { ticket: opening.ticket }
                    }) {
                        self.focus = None;
                    }
                    if let Some(reply) = opening.reply {
                        let _ = reply.send(retry());
                    }
                }
            }
        }
    }

    pub(super) fn check_focus(
        &mut self,
        session: uuid::Uuid,
        name: String,
        key: Option<String>,
        by: &Arc<Mutex<UnixStream>>,
    ) -> Response {
        use FocusUnavailableReason::*;
        if self.responsive.focusing.is_some() || self.responsive.opening.is_some() {
            return Response::FocusUnavailable { reason: TryAgain };
        }
        self.responsive.focusing =
            Some(Focusing { session, key: key.clone(), by: Arc::downgrade(by), reply: None });
        self.responsive.parked = Some(Parked::Focusing);
        let (backend, by) = (self.backend.clone(), by.clone());
        self.open_worker(move || {
            let result = (|| {
                let peer = by
                    .try_lock()
                    .ok()
                    .and_then(|s| mesimon_backend_tmux::try_clone_clofork(&s).ok())
                    .ok_or(TryAgain)?;
                let panes = backend.panes_for_open(&name).map_err(|e| {
                    if e.downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
                    {
                        TryAgain
                    } else {
                        CannotOpen
                    }
                })?;
                let pane = match panes.as_slice() {
                    [] => return Err(Ended),
                    [pane] => pane,
                    [a, b] if a.server_pid != b.server_pid => panes
                        .iter()
                        .find(|p| key.as_ref() == Some(&p.pane_key()))
                        .ok_or(CannotOpen)?,
                    _ => return Err(CannotOpen),
                };
                if key.as_ref().is_some_and(|k| *k != pane.pane_key()) {
                    return Err(CannotOpen);
                }
                if pane.pane_dead {
                    return Err(Ended);
                }
                let argv = backend.attach_argv(&pane.pane_key());
                if argv.is_empty() {
                    return Err(TryAgain);
                }
                Ok((peer, argv, pane.title.clone()))
            })();
            Opened::Focus(result)
        });
        Response::Ok
    }

    pub(super) fn focus_checked(&mut self, result: CheckedFocus) {
        let Some(job) = self.responsive.focusing.take() else { return };
        let response = match result {
            Ok((peer, argv, title))
                if !mesophon::permission_peer_closed(&peer)
                    && self.board.session(job.session).is_some_and(|s| {
                        s.pane_key == job.key
                            && s.state.has_pane()
                            && !s.observe_only()
                            && !s.agy_starting()
                    })
                    && self.focus_held().is_none_or(|f| f == Focus::Session(job.session)) =>
            {
                self.grant_focus(job.session, job.by, argv, title)
            }
            Ok(_) => Response::FocusUnavailable { reason: FocusUnavailableReason::TryAgain },
            Err(reason) => Response::FocusUnavailable { reason },
        };
        if let Some(reply) = job.reply {
            let _ = reply.send(ClientReply { response, delivered: None, told: None });
        }
    }

    pub(super) fn sweep_reaping(&mut self) {
        if !self.responsive.reaping.is_empty() {
            return;
        }
        let now = Instant::now();
        let due: HashMap<String, Instant> = self
            .reaping
            .iter()
            .filter(|(sid, at)| {
                **at <= now
                    && !self.board.sessions.iter().any(|s| s.sid16() == **sid && s.codex_stopping)
            })
            .map(|(sid, at)| (sid.clone(), *at))
            .collect();
        if due.is_empty() {
            return;
        }
        self.responsive.reaping = due.clone();
        let targets: HashMap<_, _> = self
            .board
            .sessions
            .iter()
            .filter_map(|r| Some((r.sid16(), r.pane_key.clone()?)))
            .filter(|(name, _)| due.contains_key(name))
            .collect();
        let backend = self.backend.clone();
        self.off_writer(move || {
            let began = Instant::now();
            let mut panes = None;
            let done = due
                .into_iter()
                .map(|(sid, generation)| {
                    let target = targets.get(&sid).unwrap_or(&sid);
                    // Keep the checkout reserved until removal is confirmed,
                    // including when tmux cannot list the panes.
                    let result = if backend.kill_session(target).is_ok()
                        || absence_proven(
                            panes.get_or_insert_with(|| backend.panes()),
                            &backend,
                            |ps| !ps.iter().any(|p| p.session_name == sid),
                        ) {
                        Reap::Gone
                    } else {
                        Reap::Retry
                    };
                    (sid, generation, result)
                })
                .collect();
            Msg::Reaped(done, began.elapsed())
        });
    }

    /// The status line's write landed (`refresh_status_line`).
    pub(super) fn status_written(&mut self, line: String, ok: bool) {
        self.responsive.status_writing = false;
        if ok {
            self.last_status_left = Some(line);
            self.refresh_status_line();
        }
    }

    pub(super) fn reaped(&mut self, done: Vec<(String, Instant, Reap)>, took: Duration) {
        if took >= crate::journal::SLOW_TURN {
            self.journal.line(&format!(
                "slow reaper: {} sessions took {} ms, off the writer thread",
                done.len(),
                took.as_millis()
            ));
        }
        for (sid, generation, result) in done {
            self.responsive.reaping.remove(&sid);
            if self.reaping.get(&sid) != Some(&generation) {
                continue;
            }
            match result {
                Reap::Gone => {
                    self.reaping.remove(&sid);
                }
                Reap::StopFailed(why) => self.restore_failed_park(&sid, &why),
                Reap::Retry => {
                    // The inactivity worker accepted TERM. Later cleanup
                    // failures can only extend the reservation.
                    self.responsive.parking.remove(&sid);
                    self.reaping.insert(sid, Instant::now() + REAP_GRACE);
                }
            }
        }
        // Only wakes parked behind this worker replay here. A worktree still
        // provisioning has its own completion and must keep its own waiters.
        let ids = std::mem::take(&mut self.responsive.resumes);
        let (resumes, rest) =
            self.pending_resumes.drain(..).partition(|r| ids.contains(&r.session));
        self.pending_resumes = rest;
        self.replay_resumes(resumes);
        let wakes = std::mem::take(&mut self.responsive.shell_wakes);
        for id in wakes {
            self.wake_session(id);
        }
    }

    // Only inactivity parks before the initial stop has been confirmed.
    // If that stop failed, cancel its reservation before exposing the seat.
    fn restore_failed_park(&mut self, sid: &str, why: &str) {
        let Some((id, state)) = self.responsive.parking.remove(sid) else { return };
        self.reaping.remove(sid);
        let Some(rec) = self
            .board
            .sessions
            .iter_mut()
            .find(|s| s.id == id && s.state == SessionState::Sleeping)
        else {
            return;
        };
        let now = now_ms();
        // Undo the latch without counting a second completed turn.
        rec.state = state.clone();
        rec.state_changed_at = Some(now);
        rec.codex_stopping = false;
        let ticket = rec.ticket;
        self.machines.insert(id, Machine::new(state, now));
        self.relaunching.remove(&id);
        self.server_restart = None;
        self.journal.line(&format!("could not park session {id}: {why}"));
        self.feed.board_outcome("daemon", "sleep_session", Some(ticket), "failed");
        self.persist_and_notify();
    }

    /// The turn's reply, kept for the terminal worker it just started.
    pub(super) fn park_reply(
        &mut self,
        reply: Option<Sender<ClientReply>>,
    ) -> Option<Sender<ClientReply>> {
        let slot = match self.responsive.parked.take() {
            None => return reply,
            Some(Parked::Focusing) => self.responsive.focusing.as_mut().map(|o| &mut o.reply),
            Some(Parked::Opening) => self.responsive.opening.as_mut().map(|o| &mut o.reply),
            Some(Parked::Closing(ticket)) => self.responsive.closing.get_mut(&ticket),
        };
        if let Some(slot) = slot {
            *slot = reply;
        }
        None
    }

    pub(super) fn terminal_opening(&self, ticket: ulid::Ulid) -> bool {
        self.responsive.opening.as_ref().is_some_and(|o| o.ticket == Some(ticket))
    }

    pub(super) fn begin_terminal_open(
        &mut self,
        ticket: Option<ulid::Ulid>,
        by: &Arc<Mutex<UnixStream>>,
        cwd: std::path::PathBuf,
        vars: Vec<(String, String)>,
    ) -> Response {
        self.focus = Some(FocusHold { what: Focus::Terminal { ticket }, by: Arc::downgrade(by) });
        self.responsive.opening = Some(Opening { ticket, by: Arc::downgrade(by), reply: None });
        self.responsive.parked = Some(Parked::Opening);
        let backend = self.backend.clone();
        let launch = self.launch(std::slice::from_ref(&self.shell), &vars);
        let by = by.clone();
        self.open_worker(move || {
            let name = terminal_name(ticket);
            let mut timings = Vec::new();
            let result = (|| -> Result<(UnixStream, Option<String>), String> {
                // A subscriber may be finishing a partial frame under this lock.
                let peer = by
                    .try_lock()
                    .ok()
                    .and_then(|s| mesimon_backend_tmux::try_clone_clofork(&s).ok())
                    .ok_or("terminal client disconnected")?;
                let began = Instant::now();
                // An inspection failure is not permission to destroy a live shell.
                let facts = backend.panes_for_open(&name).map_err(|e| e.to_string());
                timings.push(("inspect", began.elapsed()));
                let alive = facts?.into_iter().find(|p| !p.pane_dead);
                let key = if let Some(pane) = alive {
                    Some(pane.pane_key())
                } else {
                    let began = Instant::now();
                    let spawned = backend.spawn(&name, &cwd, &launch).map_err(|e| e.to_string());
                    timings.push(("spawn", began.elapsed()));
                    Some(spawned?)
                };
                Ok((peer, key))
            })();
            Opened::Terminal(result, timings)
        });
        Response::Ok // replaced by the parked reply in the writer loop
    }

    pub(super) fn terminal_opened(
        &mut self,
        result: Result<(UnixStream, Option<String>), String>,
        timings: Vec<(&'static str, Duration)>,
    ) {
        let Some(opening) = self.responsive.opening.take() else { return };
        self.slow_terminal("open", timings);
        let owns = self.focus.as_ref().is_some_and(|f| {
            f.by.ptr_eq(&opening.by) && f.what == (Focus::Terminal { ticket: opening.ticket })
        });
        let response = match result {
            Ok((peer, key)) => {
                self.terminals.opened(opening.ticket, key, now_ms());
                self.archive_due = true;
                if owns && !mesophon::permission_peer_closed(&peer) {
                    self.focus_label = "terminal".into();
                    self.refresh_status_line();
                    let argv = self.backend.attach_argv(&terminal_name(opening.ticket));
                    if argv.is_empty() {
                        Response::FocusUnavailable { reason: FocusUnavailableReason::TryAgain }
                    } else {
                        Response::Attach { argv }
                    }
                } else {
                    Response::Err { message: "terminal opening cancelled".into() }
                }
            }
            Err(message) => {
                eprintln!("mesimon: terminal open failed: {message}");
                Response::FocusUnavailable { reason: FocusUnavailableReason::CannotOpen }
            }
        };
        if owns && !matches!(response, Response::Attach { .. }) {
            self.focus = None;
        }
        if let Some(reply) = opening.reply {
            let _ = reply.send(ClientReply { response, delivered: None, told: None });
        }
        self.broadcast();
    }

    /// `x` on the terminal's row (T-2030). `seen` is the pane the board drew.
    /// The reads and the kill are a worker's; the reservation holds the
    /// ticket and refuses another open until its answer lands.
    pub(super) fn begin_terminal_close(&mut self, ticket: ulid::Ulid, seen: String) -> Response {
        let refused = if self.terminal_opening(ticket) {
            Some("terminal is still opening ∙ try again")
        } else if self.responsive.closing.contains_key(&ticket) {
            Some("terminal is already closing")
        } else if self.focus_held() == Some(Focus::Terminal { ticket: Some(ticket) }) {
            Some(shells::ATTACHED)
        } else {
            None
        };
        if let Some(message) = refused {
            return Response::Err { message: message.into() };
        }
        self.responsive.closing.insert(ticket, None);
        self.responsive.parked = Some(Parked::Closing(ticket));
        let (backend, shell) = (self.backend.clone(), self.shell.clone());
        self.off_writer(move || {
            let began = Instant::now();
            let result = shells::end_terminal(&backend, &shell, ticket, &seen);
            Msg::TerminalClosed(ticket, result, began.elapsed())
        });
        Response::Ok // replaced by the parked reply in the writer loop
    }

    pub(super) fn terminal_closed(
        &mut self,
        ticket: ulid::Ulid,
        result: Result<(), String>,
        took: Duration,
    ) {
        let Some(reply) = self.responsive.closing.remove(&ticket) else { return };
        self.slow_terminal("close", vec![("inspect and kill", took)]);
        let response = match result {
            Ok(()) => {
                self.journal.line(&format!("terminal closed on ticket {ticket}"));
                self.terminals.closed(ticket, now_ms());
                self.archive_due = true;
                self.broadcast();
                Response::Ok
            }
            Err(message) => {
                // What the worker saw is newer than the row that was closed.
                self.pane_due.facts = true;
                Response::Err { message }
            }
        };
        if let Some(reply) = reply {
            let _ = reply.send(ClientReply { response, delivered: None, told: None });
        }
    }

    fn slow_terminal(&mut self, what: &str, timings: Vec<(&'static str, Duration)>) {
        for (step, took) in timings {
            if took >= crate::journal::SLOW_TURN {
                self.journal.line(&format!(
                    "slow terminal {what}: {step} took {} ms, off the writer thread",
                    took.as_millis()
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_focus_never_takes_the_first_reply() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = queued_person_push_tests::daemon(dir.path());
        let (peer, _client) = UnixStream::pair().unwrap();
        let by = Arc::new(Mutex::new(peer));
        let session = uuid::Uuid::nil();
        d.responsive.focusing =
            Some(Focusing { session, key: None, by: Arc::downgrade(&by), reply: None });
        d.responsive.parked = Some(Parked::Focusing);
        let (send, recv) = channel();
        assert!(d.park_reply(Some(send)).is_none());
        assert!(matches!(
            d.check_focus(session, String::new(), None, &by),
            Response::FocusUnavailable { reason: FocusUnavailableReason::TryAgain }
        ));
        assert!(d.responsive.parked.is_none());
        d.focus_checked(Err(FocusUnavailableReason::Ended));
        assert!(matches!(
            recv.try_recv().unwrap().response,
            Response::FocusUnavailable { reason: FocusUnavailableReason::Ended }
        ));
        assert!(d.responsive.focusing.is_none());
        assert!(d.focus.is_none());
    }

    #[test]
    fn a_pending_terminal_open_holds_teardown_until_completion() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = queued_person_push_tests::daemon(dir.path());
        let ticket = ulid::Ulid(1);
        let (peer, _client) = UnixStream::pair().unwrap();
        let writer = Arc::new(Mutex::new(peer));
        d.responsive.opening =
            Some(Opening { ticket: Some(ticket), by: Arc::downgrade(&writer), reply: None });
        d.pending_teardown.push(Teardown { ticket, why: TeardownWhy::Archived, sids: Vec::new() });
        d.process_teardowns();
        assert_eq!(d.pending_teardown.len(), 1, "opening still owns its cwd");
        d.responsive.opening = None;
        d.process_teardowns();
        assert!(d.pending_teardown.is_empty(), "completion releases the queued teardown");
    }

    /// An archived ticket's landed tree, whose sample comes round again and
    /// again: no reclaim while a shell stands in it (T-2030).
    #[test]
    fn the_periodic_reclaim_waits_for_the_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = queued_person_push_tests::daemon(dir.path());
        let id = d.board.sessions[0].ticket;
        d.board.sessions.clear();
        let mut ticket = queued_person_push_tests::worker_ticket(id, "DONE", "0");
        ticket.archived = Some(serde_json::from_value(serde_json::json!({"at": "@1"})).unwrap());
        d.board.tickets.push(ticket);
        let tree = dir.path().join("worker");
        std::fs::create_dir_all(&tree).unwrap();
        d.worktrees.insert(
            id,
            Binding::new(
                tree,
                "msmn/worker".into(),
                "base".into(),
                "tip".into(),
                BindingStatus::Attached,
            ),
        );
        d.wt_agg.insert(id, worktree::Aggregate { merged: true, ..Default::default() });
        let (peer, _client) = UnixStream::pair().unwrap();
        let writer = Arc::new(Mutex::new(peer));

        d.terminals.opened(Some(id), Some("9:%4".into()), 1);
        d.reclaim_archived();
        assert!(d.pending_teardown.is_empty(), "open");
        d.terminals.closed(id, 2);
        d.responsive.opening =
            Some(Opening { ticket: Some(id), by: Arc::downgrade(&writer), reply: None });
        d.reclaim_archived();
        assert!(d.pending_teardown.is_empty(), "opening");
        d.responsive.opening = None;
        d.responsive.closing.insert(id, None);
        d.reclaim_archived();
        assert!(d.pending_teardown.is_empty(), "closing");
        d.responsive.closing.clear();
        d.reclaim_archived();
        assert_eq!(d.pending_teardown.len(), 1, "no shell: reclaimed");
    }

    #[test]
    fn a_refused_stop_leaves_the_record_and_queued_words_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, sid, _rx) = queued_person_push_tests::daemon(dir.path());
        let before = d.board.sessions[0].clone();
        // An invalid endpoint proves neither a successful stop nor absence.
        std::fs::write(dir.path().join("tmux.sock"), "busy").unwrap();
        for park in [Park::Deliberate, Park::Automatic, Park::Crown, Park::Relaunch] {
            assert!(d.sleep_one(before.id, false, park).is_err());
            assert_eq!(d.board.sessions[0].state, before.state);
            assert_eq!(d.queued.len(), 1);
            assert!(!d.reaping.contains_key(&sid));
            assert!(d.responsive.parking.is_empty());
        }
    }

    #[test]
    fn a_failed_inactivity_stop_restores_only_its_own_park() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, sid, rx) = queued_person_push_tests::daemon(dir.path());
        d.queued.clear();
        std::fs::write(dir.path().join("tmux.sock"), "busy").unwrap();
        let before = d.board.sessions[0].clone();
        d.sleep_one(before.id, false, Park::Inactivity).unwrap();
        let at = d.reaping[&sid];
        d.reaped(
            vec![(sid.clone(), at - REAP_GRACE, Reap::StopFailed("old".into()))],
            Duration::ZERO,
        );
        assert_eq!(d.board.sessions[0].state, SessionState::Sleeping);
        let Msg::Reaped(done, took) = rx.recv_timeout(Duration::from_secs(10)).unwrap() else {
            panic!("inactivity stop completion")
        };
        assert!(matches!(done[0].2, Reap::StopFailed(_)));
        d.reaped(done, took);
        assert_eq!(d.board.sessions[0].state, before.state);
        assert_eq!(d.machines[&before.id].view().state, before.state);
        assert!(!d.reaping.contains_key(&sid));
        assert!(d.responsive.parking.is_empty());
    }

    #[test]
    fn accepted_stops_keep_only_the_reaper_reservation() {
        for park in [Park::Deliberate, Park::Inactivity] {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, sid, rx) = queued_person_push_tests::daemon(dir.path());
            d.queued.clear();
            let id = d.board.sessions[0].id;
            let started = Instant::now();
            d.sleep_one(id, false, park).unwrap();
            if park == Park::Inactivity {
                assert!(d.responsive.parking.contains_key(&sid));
                let Msg::Reaped(done, took) = rx.recv_timeout(Duration::from_secs(10)).unwrap()
                else {
                    panic!("inactivity stop completion")
                };
                assert!(matches!(done[0].2, Reap::Retry));
                d.reaped(done, took);
            }
            assert!(d.responsive.parking.is_empty());
            assert!(d.reaping[&sid] >= started + REAP_GRACE);
            assert_eq!(d.board.sessions[0].state, SessionState::Sleeping);
        }
    }

    #[test]
    fn a_reaper_result_cannot_release_a_newer_reservation() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, sid, _rx) = queued_person_push_tests::daemon(dir.path());
        let old = Instant::now();
        let newer = old + REAP_GRACE;
        d.responsive.reaping.insert(sid.clone(), old);
        d.reaping.insert(sid.clone(), newer);
        d.reaped(vec![(sid.clone(), old, Reap::Gone)], Duration::ZERO);
        assert_eq!(d.reaping.get(&sid), Some(&newer));
        assert!(d.responsive.reaping.is_empty());
    }
}
