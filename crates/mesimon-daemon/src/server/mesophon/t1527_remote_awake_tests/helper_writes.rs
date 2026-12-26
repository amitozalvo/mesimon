//! Words for a helper from the phone, and its wake (T-2109). Whatever is
//! asked of a helper, the ticket's own agent is as it was.

use super::super::super::{helper_start, ResumeCause};
use super::*;
use mesimon_core::board::{ExecutionPolicy, ExitReason, StopReason};

const HELPER: uuid::Uuid = uuid::Uuid::from_u128(0x2033);
const PRIMARY_WORDS: &str = "keep primary words";

struct Bed {
    d: Daemon,
    peer: String,
    ticket: ulid::Ulid,
    primary: uuid::Uuid,
    next: u64,
    operations: HashMap<u64, uuid::Uuid>,
    _dir: tempfile::TempDir,
}

fn idle() -> SessionState {
    SessionState::Idle { stop_reason: StopReason::EndTurn }
}

/// The helper Review in `state` beside a running primary that has words of
/// the person's queued.
fn bed(state: SessionState) -> Bed {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, _, peer) = paired_daemon(dir.path());
    let ticket = d.board.sessions[0].ticket;
    let worker = super::super::super::queued_person_push_tests::worker_ticket;
    d.board.tickets.push(worker(ticket, "TODO", "a"));
    d.board.tickets.push(worker(ulid::Ulid(9), "TODO", "z"));
    d.board.sessions[0].set_state(SessionState::Running);
    let primary = d.board.sessions[0].id;
    let mut rec = d.board.sessions[0].clone();
    (rec.id, rec.role) = (HELPER, Some("Review".into()));
    rec.claude_session_id = Some(HELPER);
    rec.claude_has_prompted = true;
    rec.set_state(state);
    d.board.sessions.insert(0, rec);
    d.queued.clear();
    let (key, seat) = (SeatKey::primary(ticket), QueuedSeat::Pane(primary));
    let asker = super::super::super::Asker::Person;
    d.park_ask(key, seat, PRIMARY_WORDS.into(), asker, false, false).unwrap();
    Bed { d, peer, ticket, primary, next: 1, operations: HashMap::new(), _dir: dir }
}

impl Bed {
    /// A request about the helper, and the number it went by.
    fn ask(&mut self, mut request: serde_json::Value) -> u64 {
        if request["ticket"].is_null() {
            request["ticket"] = self.ticket.to_string().into();
        }
        request["session"] = HELPER.to_string().into();
        let id = self.next;
        self.next += 1;
        let operation = uuid::Uuid::new_v4();
        self.operations.insert(id, operation);
        let request = serde_json::from_value(request).unwrap();
        let command = api::Command { operation: Some(operation), ..cmd(&self.d, id, request) };
        let peer = self.peer.clone();
        self.d.control_command(&peer, command);
        id
    }

    fn grant(&self) -> Grant {
        self.d.control.stored.as_ref().unwrap().grants[0].clone()
    }

    fn receipt(&self, id: u64) -> Reply {
        self.d.control.receipt(self.grant().id, self.grant().device, id)
    }

    /// The word a page asking after its write reads, and why where it was
    /// refused.
    fn said(&self, id: u64) -> (String, String) {
        let from = (self.grant().device, self.grant().id);
        let reply = match self.operations.get(&id) {
            Some(operation) => self.d.control.delivery_outcome(from, *operation),
            None => self.receipt(id),
        };
        match reply {
            Reply::Delivery { status, reason, .. } => (status, reason.unwrap_or_default()),
            Reply::Rejected { message } => ("rejected".into(), message),
            other => panic!("{other:?}"),
        }
    }

    fn word(&self, id: u64) -> String {
        self.said(id).0
    }

    fn helper(&mut self) -> &mut SessionRecord {
        self.d.board.sessions.iter_mut().find(|s| s.id == HELPER).unwrap()
    }

    fn queued(&self) -> Vec<&QueuedAsk> {
        self.d.queued.iter().filter(|q| q.key() == SeatKey::helper(self.ticket, HELPER)).collect()
    }

    /// The primary's pane, queue and draft are as `bed` left them.
    fn primary_untouched(&self, case: &str) {
        let rec = self.d.board.live_agent(self.ticket).unwrap();
        assert_eq!((rec.id, &rec.state), (self.primary, &SessionState::Running), "{case}");
        let key = SeatKey::primary(self.ticket);
        let words: Vec<_> =
            self.d.queued.iter().filter(|q| q.key() == key).map(|q| q.text.as_str()).collect();
        assert_eq!(words, [PRIMARY_WORDS], "{case}");
        assert!(!self.d.owed.contains_key(&self.primary), "{case}");
        assert!(!self.d.control.pending.contains_key(&self.primary), "{case}");
        assert!(self.d.control.starts.is_empty(), "{case}");
    }

    /// The ticket's worktree was freed, and another ticket's agent works on
    /// the main checkout a helper of this one runs in.
    fn root_busy(&mut self) {
        self.d.board.ticket_mut(self.ticket).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
        let blank = String::new;
        let status = BindingStatus::Evicted;
        let path = std::path::PathBuf::new();
        let binding =
            super::super::super::worktree::Binding::new(path, blank(), blank(), blank(), status);
        self.d.worktrees.insert(self.ticket, binding);
        let mut rec = self.d.board.session(self.primary).unwrap().clone();
        (rec.id, rec.ticket) = (uuid::Uuid::from_u128(9), ulid::Ulid(9));
        self.d.board.sessions.push(rec);
        for s in self.d.board.sessions.iter_mut().filter(|s| s.id == self.primary) {
            s.cwd = "/tree".into();
        }
        for q in &mut self.d.queued {
            q.cwd = "/tree".into();
        }
    }

    /// That agent went, and the queue takes its turn: the launch it makes
    /// waits behind one already on its way, so no pane is started here.
    fn root_free(&mut self) {
        self.d.board.sessions.retain(|s| s.ticket != ulid::Ulid(9));
        self.d.pending_resumes.push(super::super::super::PendingResume {
            cause: super::super::super::ResumeCause::ParkedWake,
            by: None,
            ticket: self.ticket,
            session: HELPER,
            confirm: false,
            prompt: None,
            prompt_receipt: None,
            brief: false,
            plan: false,
            ack: Ack::PROMPT,
            ask: None,
            assistant: None,
            phone: None,
        });
        self.tick();
    }

    /// The pane the helper left is still being taken down, so a wake that is
    /// handed over waits for it and starts none here.
    fn hold_launch(&mut self) {
        let sid = self.d.board.session(HELPER).unwrap().sid16();
        self.d.responsive.reaping.insert(sid, Instant::now());
    }

    /// The ticket's worktree is still being cut, and a wake waits for it.
    fn provisioning(&mut self) {
        self.d.board.ticket_mut(self.ticket).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
        let blank = String::new;
        self.helper().cwd = "/tree".into();
        let status = BindingStatus::Provisioning;
        let path = std::path::PathBuf::from("/tree");
        let binding =
            super::super::super::worktree::Binding::new(path, blank(), blank(), blank(), status);
        self.d.worktrees.insert(self.ticket, binding);
    }

    /// What a wake waited for is done, and whatever still waits is made.
    fn replay(&mut self) {
        self.d.responsive.reaping.clear();
        self.d.replay_worktree_waiters(self.ticket);
        self.tick();
    }

    fn wake(&mut self, words: Option<&str>) -> u64 {
        let mut request = serde_json::json!({"op":"resume"});
        if let Some(words) = words {
            request["prompt"] = words.into();
        }
        self.ask(request)
    }

    /// A tick's drain and receipts.
    fn tick(&mut self) {
        self.d.drain_queue();
        self.d.control_tick();
    }
}

/// Every write × every state a helper can be in. Each refusal is in its own
/// words, none names a computer, and none reaches the ticket's own agent.
#[test]
fn every_write_in_every_state_leaves_the_primary_alone() {
    let ended = || SessionState::Exited { reason: ExitReason::Crashed };
    let states = [
        ("awake", SessionState::Running),
        ("asleep", SessionState::Sleeping),
        ("ended", ended()),
        ("replaced", ended()),
        ("other ticket", SessionState::Running),
    ];
    let writes = [
        ("prompt", serde_json::json!({"op":"prompt","text":"hi","queued":true})),
        ("send now", serde_json::json!({"op":"send_now","entry":77})),
        ("take back", serde_json::json!({"op":"take_back","entry":77})),
        ("wake", serde_json::json!({"op":"resume"})),
        ("wake with words", serde_json::json!({"op":"resume","prompt":"hi"})),
        ("tier", serde_json::json!({"op":"prompt","text":"hi","queued":true,"tier":"opus"})),
        ("mail", serde_json::Value::Null),
    ];
    for (state, value) in states {
        for (write, request) in &writes {
            let case = format!("{write} × {state}");
            let mut b = bed(value.clone());
            b.hold_launch();
            if state == "replaced" {
                let mut next = b.d.board.session(HELPER).unwrap().clone();
                next.id = uuid::Uuid::from_u128(0x2034);
                next.set_state(SessionState::Running);
                b.d.board.sessions.push(next);
            }
            if state == "other ticket" {
                b.helper().ticket = ulid::Ulid(9);
            }
            let (word, why) = if request.is_null() {
                let grant = b.grant();
                let (ticket, session) = (b.ticket.to_string(), HELPER.to_string());
                let from = (grant.id, grant.device, 90);
                let to = (ticket.as_str(), Some(session.as_str()));
                match b.d.control_mail_prompt(&Principal::Local, from, to, "hi".into()) {
                    Reply::Delivery { status, .. } => (status, String::new()),
                    Reply::Rejected { message } => ("rejected".into(), message),
                    other => panic!("{case}: {other:?}"),
                }
            } else {
                let id = b.ask(request.clone());
                b.said(id)
            };
            b.primary_untouched(&case);
            assert!(!why.contains("Mac"), "{case}: {why}");
            let taken = match (*write, state) {
                ("prompt" | "mail", "awake") => "queued",
                ("wake" | "wake with words", "asleep") => "starting",
                _ => "rejected",
            };
            assert_eq!(word, taken, "{case}: {why}");
            let says = match (*write, state) {
                _ if taken != "rejected" => "",
                (_, "other ticket") => "session is no longer available",
                ("tier", _) => "change its tier at your terminal",
                (_, "replaced") => "another has its place",
                ("take back" | "send now", "awake") | ("take back", _) => "",
                (_, "asleep") => "is asleep",
                (_, "ended") => "bring it back at your terminal",
                (_, "awake") => "is awake",
                _ => unreachable!(),
            };
            assert!(why.contains(says), "{case}: {why}");
            if taken == "rejected" {
                assert!(b.queued().is_empty() && b.d.pending_resumes.is_empty(), "{case}");
                assert!(b.d.control.pending.is_empty(), "{case}");
            }
        }
    }
}

/// Words for an awake helper queue at its own seat, read back there, and are
/// taken back or sent by the entry they were drawn on, never by a stale one.
#[test]
fn a_helpers_queue_is_its_own_to_take_back() {
    let mut b = bed(SessionState::Running);
    let sent = b.ask(serde_json::json!({"op":"prompt","text":"the lexer too","queued":true}));
    assert_eq!(b.word(sent), "queued");
    b.primary_untouched("queued");
    let (board, _) =
        b.d.control_browser_board(&Principal::Local, true, false, false, false, HelperView::Read);
    let board = serde_json::to_value(&board).unwrap();
    let rows = board["tickets"].as_array().unwrap();
    let row = rows.iter().find(|t| t["id"] == b.ticket.to_string()).unwrap();
    let helper = &row["helpers"][0];
    assert_eq!((&helper["queued"], &helper["promptable"]), (&"the lexer too".into(), &true.into()));
    assert_eq!(row["queued"], PRIMARY_WORDS);
    let (entry, primary) = (helper["queue"]["entry"].clone(), row["queue"]["entry"].clone());
    assert!(entry.is_u64() && entry != primary);

    // With no entry, or the primary's, nothing is taken.
    for stale in [serde_json::Value::Null, primary] {
        for op in ["take_back", "send_now"] {
            let mut request = serde_json::json!({ "op": op });
            if !stale.is_null() {
                request["entry"] = stale.clone();
            }
            let refused = b.ask(request);
            assert_eq!(b.word(refused), "rejected", "{op} {stale}");
            assert_eq!((b.queued().len(), b.word(sent).as_str()), (1, "queued"));
            b.primary_untouched("stale entry");
        }
    }
    let back = b.ask(serde_json::json!({"op":"take_back","entry":entry}));
    let Reply::TakenBack { text } = b.receipt(back) else { panic!("{:?}", b.receipt(back)) };
    assert_eq!(text, "the lexer too");
    assert!(b.queued().is_empty());
    assert_eq!(b.word(sent), "rejected");
    b.primary_untouched("taken back");
}

/// A first prompt the helper was never given goes in ahead of the person's
/// words; only their own words are shown, and given back.
#[test]
fn a_first_prompt_owed_goes_ahead_and_is_never_given_back() {
    let mut b = bed(SessionState::Spawning);
    b.d.board.helpers = vec![mesimon_core::helper::HelperDef {
        id: "Review".into(),
        name: "Review".into(),
        text: "Look.".into(),
    }];
    b.helper().claude_has_prompted = false;
    if b.d.helper_first_prompt(HELPER).is_none() {
        panic!("the bed owes the first prompt");
    }
    let sent = b.ask(serde_json::json!({"op":"prompt","text":"the lexer","queued":false}));
    assert_eq!(b.word(sent), "queued", "it is still starting");
    assert_eq!(b.queued()[0].text, "Look.\n\nthe lexer");
    let own = b.d.queued_own_words(b.queued()[0]);
    assert_eq!(own, "the lexer");
    let def = b.d.helper_first_prompt(HELPER);
    assert_eq!(
        helper_start::behind_prompt(def.as_ref(), Some(own)).unwrap().as_deref(),
        Some("Look.\n\nthe lexer")
    );
    b.primary_untouched("owed");
}

/// The wake's receipt from the queue to its words, through ticks and a
/// connection made again.
#[test]
fn a_wake_with_words_waits_starts_and_is_submitted() {
    let mut b = bed(SessionState::Sleeping);
    b.root_busy();
    let sent = b.wake(Some("what landed?"));
    assert_eq!(b.word(sent), "queued");
    for _ in 0..3 {
        b.tick();
    }
    assert_eq!(b.word(sent), "queued", "ticks leave it");
    b.d.control.peers.clear();
    b.tick();
    assert_eq!((b.word(sent).as_str(), b.queued()[0].text.as_str()), ("queued", "what landed?"));
    assert!(matches!(b.queued()[0].seat, QueuedSeat::Wake(HELPER)));
    b.primary_untouched("queued wake");

    b.root_free();
    assert!(b.queued().is_empty(), "its turn");
    assert_eq!(b.d.pending_resumes.len(), 1);
    for _ in 0..3 {
        b.tick();
    }
    assert_eq!(b.word(sent), "starting");
    // The pane comes up with the words owed, then takes them.
    b.d.pending_resumes.clear();
    b.helper().set_state(SessionState::Spawning);
    b.d.control_submitted(HELPER);
    assert_eq!(b.word(sent), "submitted");
    b.tick();
    assert_eq!(b.word(sent), "submitted");
    b.primary_untouched("submitted");
}

/// A wake with no words ends `started` when the pane is up, never while the
/// helper is still asleep; one that never came up says so.
#[test]
fn a_bare_wake_is_started_only_once_its_pane_is_up() {
    for busy in [false, true] {
        for up in [true, false] {
            let mut b = bed(SessionState::Sleeping);
            if busy {
                b.root_busy();
            } else {
                b.hold_launch();
            }
            let sent = b.wake(None);
            assert_eq!(b.word(sent), if busy { "queued" } else { "starting" });
            b.tick();
            assert_eq!(b.word(sent), if busy { "queued" } else { "starting" });
            if busy {
                b.root_free();
            }
            b.tick();
            assert_eq!(b.word(sent), "starting", "asleep is not started");
            b.d.pending_resumes.clear();
            if up {
                b.helper().set_state(idle());
            }
            b.tick();
            let (word, why) = b.said(sent);
            assert_eq!(word, if up { "started" } else { "rejected" }, "{why}");
            assert!(b.d.control.pending.is_empty());
            b.primary_untouched("bare wake");
        }
    }
}

/// What ends a wake while it waits: each rejects it, and the entry goes.
#[test]
fn a_waiting_wake_is_read_again_before_it_goes() {
    for (end, says) in [
        // Its grant is gone, and what it asked with it.
        ("revoked", ""),
        ("policy", "board policy changed"),
        ("tools off", "board policy changed"),
        ("viewer", "changed"),
        ("launch refused", "directory is gone"),
        ("ended", "ended"),
        ("archived", "ended"),
        ("replaced", "replaced by a newer message"),
    ] {
        for words in [None, Some("what landed?")] {
            if (end, words) == ("replaced", None) {
                continue;
            }
            let mut b = bed(SessionState::Sleeping);
            b.root_busy();
            let sent = b.wake(words);
            assert_eq!(b.word(sent), "queued", "{end}");
            let mut left = 0;
            match end {
                "revoked" => {
                    let grant = b.grant().id;
                    b.d.control_revoke(grant);
                }
                "policy" => {
                    b.d.board.ticket_mut(b.ticket).unwrap().execution_policy =
                        ExecutionPolicy::OwnerOnly
                }
                "tools off" => b.d.board.mcp_tools = false,
                "viewer" => {
                    let state = crate::team::state::TeamState::new(
                        BoardId::random(),
                        mesimon_team::wire::Role::Viewer,
                        true,
                        "Owner".into(),
                    );
                    *b.d.team_state_for_test() = Some(state);
                }
                "launch refused" => {
                    b.d.board.ticket_mut(b.ticket).unwrap().workspace =
                        Some(WorkspaceStrategy::SharedCheckout);
                    b.d.worktrees.clear();
                    b.helper().cwd = "/gone".into();
                }
                "ended" => {
                    b.helper().set_state(SessionState::Exited { reason: ExitReason::UserQuit })
                }
                "archived" => {
                    let at = serde_json::from_value(serde_json::json!({"at": "@1"})).unwrap();
                    b.d.board.ticket_mut(b.ticket).unwrap().archived = Some(at)
                }
                _ => {
                    let next = b.wake(Some("instead"));
                    assert_eq!(b.word(next), "queued");
                    left = 1;
                }
            }
            b.tick();
            let (word, why) = b.said(sent);
            assert_eq!(word, if end == "revoked" { "unknown" } else { "rejected" }, "{end}: {why}");
            assert!(why.contains(says), "{end}: {why}");
            assert_eq!(b.queued().len(), left, "{end}");
            assert!(b.d.pending_resumes.is_empty(), "{end}");
        }
    }
}

/// Two helpers' wakes at once have two receipts, and one ended leaves the
/// other as it was.
#[test]
fn two_wakes_have_two_receipts() {
    let mut b = bed(SessionState::Sleeping);
    b.root_busy();
    let first = b.wake(Some("one"));
    let other = uuid::Uuid::from_u128(0x2035);
    let mut rec = b.d.board.session(HELPER).unwrap().clone();
    (rec.id, rec.role) = (other, Some("Audit".into()));
    b.d.board.sessions.push(rec);
    let request = serde_json::from_value(serde_json::json!({"op":"resume",
        "ticket":b.ticket.to_string(),"session":other.to_string(),"prompt":"two"}));
    let command = cmd(&b.d, 70, request.unwrap());
    let peer = b.peer.clone();
    b.d.control_command(&peer, command);
    assert_eq!((b.word(first).as_str(), b.word(70).as_str()), ("queued", "queued"));
    b.helper().set_state(SessionState::Exited { reason: ExitReason::UserQuit });
    b.tick();
    assert_eq!((b.word(first).as_str(), b.word(70).as_str()), ("rejected", "queued"));
    b.primary_untouched("two wakes");
}

/// A wake asked twice is one wake; words after a waiting bare one replace it.
#[test]
fn a_second_bare_wake_is_refused_and_words_replace_it() {
    let mut b = bed(SessionState::Sleeping);
    b.root_busy();
    let bare = b.wake(None);
    let again = b.wake(None);
    assert!(b.said(again).1.contains("already waits"), "{:?}", b.said(again));
    assert_eq!(b.word(bare), "queued");
    let words = b.wake(Some("what landed?"));
    assert_eq!((b.word(bare).as_str(), b.word(words).as_str()), ("rejected", "queued"));
    assert_eq!(b.queued().len(), 1);
    // Taken back, by its own entry.
    let entry = b.queued()[0].queued_order;
    let back = b.ask(serde_json::json!({"op":"take_back","entry":entry}));
    assert!(matches!(b.receipt(back), Reply::TakenBack { .. }), "{:?}", b.receipt(back));
    assert!(b.queued().is_empty());
    assert_eq!(b.word(words), "rejected");
    b.primary_untouched("taken back");
}

/// Whose a crown's helper is after the phone wakes it: the crown's while one
/// is worn, the person's between crowns; settled when asked. Words to an
/// awake one change nothing.
#[test]
fn a_wake_keeps_the_crowns_helper_only_while_a_crown_is_worn() {
    let crown = ulid::Ulid(9);
    for worn in [true, false] {
        for busy in [true, false] {
            let mut b = bed(SessionState::Sleeping);
            if busy {
                b.root_busy();
            } else {
                b.hold_launch();
            }
            b.helper().started_by = Some(crown);
            b.d.board.crown = worn.then_some(crown);
            b.wake(Some("what landed?"));
            // A crown put on while it waits claims nothing.
            b.d.board.crown = Some(crown);
            b.tick();
            assert_eq!(b.helper().started_by.is_some(), worn, "worn {worn}, busy {busy}");
        }
        let mut b = bed(SessionState::Running);
        b.helper().started_by = Some(crown);
        b.d.board.crown = worn.then_some(crown);
        b.ask(serde_json::json!({"op":"prompt","text":"hi","queued":true}));
        assert_eq!(b.helper().started_by, Some(crown), "awake");
    }
}

/// A phone's wake on disk waits for review after a restart, and its receipt
/// is not known by then.
#[test]
fn a_waiting_wake_is_held_for_review_after_a_restart() {
    let mut b = bed(SessionState::Sleeping);
    b.root_busy();
    b.wake(Some("what landed?"));
    let (saved, _, _) = crate::askqueue::load_or_recover(&b.d.paths);
    let entry = saved
        .into_iter()
        .find(|e| matches!(e.seat, crate::askqueue::PersistedSeat::Wake { .. }))
        .unwrap();
    let crate::askqueue::PersistedSeat::Wake { session, review } = &entry.seat else { panic!() };
    assert_eq!((session, review), (&HELPER, &Some(true)));
    let root = b.d.paths.repo_root.clone();
    let back = QueuedAsk::restore(entry, &b.d.board, &root).unwrap();
    assert_eq!(back.held, Some(super::super::super::REVIEW_WAKE));
}

/// The worktree a wake waited for was freed while an agent works on the main
/// checkout: the wake waits there, the phone's still.
#[test]
fn a_wake_requeued_at_its_replay_is_still_the_phones() {
    for words in [None, Some("what landed?")] {
        let mut b = bed(SessionState::Sleeping);
        b.hold_launch();
        let sent = b.wake(words);
        assert_eq!(b.word(sent), "starting");
        b.root_busy();
        let waiting = std::mem::take(&mut b.d.pending_resumes);
        b.d.replay_resumes(waiting);
        b.tick();
        assert_eq!(b.said(sent), ("queued".into(), String::new()), "{words:?}");
        assert_eq!(b.queued().len(), 1);
        let grant = b.grant().id;
        b.d.control_revoke(grant);
        assert!(b.queued().is_empty(), "revoked with its phone");
    }
}

/// A wake past the queue waits for a teardown or a folder with no pane yet.
/// Refused there, by the tick or by its own replay, nothing of it is left to
/// launch, and none of it becomes the person's.
#[test]
fn a_refused_wake_never_launches_once_what_it_waits_for_is_done() {
    for wait in ["teardown", "provisioning", "main checkout busy after"] {
        for end in ["revoked", "owner only", "tools off"] {
            for (words, ticked) in
                [(None, true), (None, false), (Some("hi"), true), (Some("hi"), false)]
            {
                let case = format!("{end} at {wait}, {words:?}, ticked {ticked}");
                let mut b = bed(SessionState::Sleeping);
                if wait == "provisioning" {
                    b.provisioning();
                } else {
                    b.hold_launch();
                }
                let sent = b.wake(words);
                assert_eq!(b.word(sent), "starting", "{case}: {:?}", b.said(sent));
                assert_eq!(b.d.pending_resumes.len(), 1, "{case}");
                assert!(b.d.pending_resumes[0].phone.is_some(), "{case}");
                b.tick();
                assert_eq!(b.word(sent), "starting", "{case}: it stands until refused");
                match end {
                    "revoked" => {
                        let grant = b.grant().id;
                        b.d.control_revoke(grant);
                        assert!(b.d.pending_resumes.is_empty(), "{case}: gone at once");
                    }
                    "owner only" => {
                        b.d.board.ticket_mut(b.ticket).unwrap().execution_policy =
                            ExecutionPolicy::OwnerOnly
                    }
                    _ => b.d.board.mcp_tools = false,
                }
                if ticked {
                    b.tick();
                    assert!(b.d.pending_resumes.is_empty(), "{case}");
                }
                if wait == "main checkout busy after" {
                    b.root_busy();
                }
                b.replay();
                let word = if end == "revoked" { "unknown" } else { "rejected" };
                assert_eq!(b.word(sent), word, "{case}");
                assert!(b.d.pending_resumes.is_empty() && b.queued().is_empty(), "{case}");
                assert_eq!(b.helper().state, SessionState::Sleeping, "{case}");
                assert!(!b.d.owed.contains_key(&HELPER), "{case}");
                b.primary_untouched(&case);
            }
        }
    }
}

/// The same wake asked for at the desk, or by the crown, outlives the
/// phone's: its words go, and theirs is still made.
#[test]
fn a_wake_someone_else_asked_for_too_outlives_the_phones() {
    for other in ["desk", "crown"] {
        for words in [None, Some("the phone's")] {
            let mut b = bed(SessionState::Sleeping);
            b.hold_launch();
            b.wake(words);
            if other == "desk" {
                let _ = b.d.tell_helper(HELPER, None);
            } else {
                b.d.waking_for(ulid::Ulid(9), HELPER, |d| {
                    d.resume_session_for(HELPER, false, false, ResumeCause::ParkedWake)
                });
            }
            let grant = b.grant().id;
            b.d.control_revoke(grant);
            let [left] = &b.d.pending_resumes[..] else { panic!("{other}, {words:?}") };
            assert_eq!((&left.prompt, left.phone), (&None, None), "{other}, {words:?}");
            assert_eq!(left.by.is_some(), other == "crown", "{words:?}");
        }
    }
}

/// What a wake waited for ends while Remote Control is held here: nothing
/// launches until it is live, and then only what still stands.
#[test]
fn a_wake_ready_while_remote_control_is_held_waits_until_it_is_live() {
    for wait in ["teardown", "provisioning"] {
        for (words, end) in [
            (None, "stands"),
            (Some("hi"), "stands"),
            (None, "owner only"),
            (Some("hi"), "tools off"),
            (None, "revoked"),
            (None, "desk asks"),
        ] {
            let case = format!("{wait}, {words:?}, {end}");
            let mut b = bed(SessionState::Sleeping);
            if wait == "provisioning" {
                b.provisioning();
            } else {
                b.hold_launch();
            }
            let sent = b.wake(words);
            b.d.control.retire_unknown = true;
            assert!(b.d.control_delivery_held(HELPER), "{case}");
            // Ready, on the main checkout, where another agent works: a wake
            // that goes on is seen in the queue and starts no pane here.
            b.root_busy();
            b.d.responsive.resumes.insert(HELPER);
            b.replay();
            b.tick();
            assert_eq!(b.d.pending_resumes.len(), 1, "{case}: kept");
            assert!(b.queued().is_empty(), "{case}: goes nowhere");
            assert_eq!(b.word(sent), "starting", "{case}");
            match end {
                "owner only" => {
                    b.d.board.ticket_mut(b.ticket).unwrap().execution_policy =
                        ExecutionPolicy::OwnerOnly
                }
                "tools off" => b.d.board.mcp_tools = false,
                "revoked" => {
                    let grant = b.grant().id;
                    b.d.control_revoke(grant);
                }
                "desk asks" => b.d.cancel_pending_takeover(HELPER),
                _ => {}
            }
            // The desk's own ask waits for nobody's Remote Control.
            if end != "desk asks" {
                b.d.control.retire_unknown = false;
            }
            b.tick();
            assert!(b.d.pending_resumes.is_empty(), "{case}");
            assert!(b.d.control.held_wakes.is_empty(), "{case}");
            let goes = matches!(end, "stands" | "desk asks");
            let queued: Vec<_> = b.queued().iter().map(|q| q.text.clone()).collect();
            let want = goes.then(|| words.unwrap_or_default().to_string());
            assert_eq!(queued, want.into_iter().collect::<Vec<_>>(), "{case}");
            assert_eq!(b.helper().state, SessionState::Sleeping, "{case}");
            if end == "stands" {
                assert_eq!(b.word(sent), "queued", "{case}");
            }
            b.primary_untouched(&case);
        }
    }
}

/// A wake the desk asked for too goes to wait behind a busy checkout with the
/// phone's words in it: refused there, the words go and the wake stays.
#[test]
fn a_queued_wake_the_desk_asked_for_too_outlives_the_phones_words() {
    for end in ["revoked", "owner only", "tools off"] {
        for joined in [true, false] {
            let case = format!("{end}, joined {joined}");
            let mut b = bed(SessionState::Sleeping);
            b.hold_launch();
            let sent = b.wake(Some("the phone's"));
            if joined {
                let _ = b.d.tell_helper(HELPER, None);
            }
            b.root_busy();
            b.replay();
            assert_eq!(b.word(sent), "queued", "{case}");
            assert_eq!(b.queued()[0].text, "the phone's", "{case}");
            match end {
                "revoked" => {
                    let grant = b.grant().id;
                    b.d.control_revoke(grant);
                }
                "owner only" => {
                    b.d.board.ticket_mut(b.ticket).unwrap().execution_policy =
                        ExecutionPolicy::OwnerOnly
                }
                _ => b.d.board.mcp_tools = false,
            }
            b.tick();
            let left: Vec<_> = b.queued().iter().map(|q| q.text.clone()).collect();
            assert_eq!(left, vec![String::new(); usize::from(joined)], "{case}");
            assert!(!b.d.control.pending.contains_key(&HELPER), "{case}");
            b.primary_untouched(&case);
        }
    }
}

/// The agent takes a wake's words and then drops them: the page that asks by
/// the wake's own operation hears both, in that order.
#[test]
fn a_wakes_words_dropped_after_they_were_taken_read_rejected() {
    let mut b = bed(SessionState::Sleeping);
    b.hold_launch();
    let sent = b.wake(Some("what landed?"));
    let delivery = b.d.control.pending[&HELPER].owed;
    assert!(delivery.is_some(), "the waiting resume carries them");
    b.d.control_submit_taken(HELPER, "frame");
    assert_eq!(b.word(sent), "submitted");
    b.d.control_finish_submit(HELPER, "frame", delivery, true);
    assert_eq!(b.word(sent), "rejected");
}

/// Words that only fit without the first prompt still owed are refused with
/// the wake already waiting left as it was.
#[test]
fn a_replacement_too_long_behind_the_first_prompt_leaves_the_wake_waiting() {
    let mut b = bed(SessionState::Sleeping);
    b.d.board.helpers = vec![mesimon_core::helper::HelperDef {
        id: "Review".into(),
        name: "Review".into(),
        text: "Look.".into(),
    }];
    b.helper().claude_has_prompted = false;
    b.root_busy();
    let first = b.wake(Some("the lexer"));
    assert_eq!(b.word(first), "queued");
    let long = "x".repeat(mesimon_core::command::PROMPT_MAX_BYTES);
    let next = b.wake(Some(&long));
    assert_eq!(b.word(next), "rejected");
    b.tick();
    assert_eq!(b.word(first), "queued");
    assert_eq!(b.queued()[0].text, "Look.\n\nthe lexer");
}

/// Pictures are kept with the ticket only where the helper's own seat took
/// the words: sent, queued or waking. A refusal leaves none behind.
#[test]
fn pictures_are_kept_only_where_the_helper_took_the_words() {
    use base64::Engine as _;
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 2).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let data = base64::engine::general_purpose::STANDARD.encode(png.into_inner());
    let codex = |b: &mut Bed| b.helper().kind = SessionKind::Codex;
    let asleep = SessionState::Sleeping;
    let ended = SessionState::Exited { reason: ExitReason::Crashed };
    let cases = [
        ("steer", SessionState::Running, "prompt", false, "awaiting_delivery"),
        ("queue", SessionState::Running, "prompt", true, "queued"),
        ("wake", asleep.clone(), "resume", false, "starting"),
        ("asleep", asleep, "prompt", false, "rejected"),
        ("ended", ended.clone(), "prompt", true, "rejected"),
        ("ended wake", ended, "resume", false, "rejected"),
    ];
    for (case, state, op, queued, word) in cases {
        let mut b = bed(state);
        b.hold_launch();
        codex(&mut b);
        let owner = crate::attachments::Owner::Grant(b.grant().id.to_hex());
        let id = b.d.uploads.chunk(&owner, None, None, 0, &data, true).unwrap();
        let text = format!("see ![picture](mesimon-attachment:{id})");
        let uploads = [id.to_string()];
        let sent = b.ask(if op == "resume" {
            serde_json::json!({"op":op,"prompt":text,"uploads":uploads})
        } else {
            serde_json::json!({"op":op,"text":text,"queued":queued,"uploads":uploads})
        });
        assert_eq!(b.word(sent), word, "{case}: {:?}", b.said(sent));
        let key = b.d.board.ticket(b.ticket).unwrap().short_key.clone();
        let kept = crate::attachments::read(&b.d.paths, &key, id).is_ok();
        assert_eq!(kept, word != "rejected", "{case}");
        b.primary_untouched(case);
    }
}
