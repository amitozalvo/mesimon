//! Starting, waking and answering a helper, and the folder one runs in once
//! its ticket's worktree was freed (T-2033).

use super::*;

pub(super) fn start_as(b: &mut Bed, name: &str, tier: Option<&str>, text: &str) -> Response {
    let command = Command::StartHelper {
        ticket: b.worker,
        helper: name.into(),
        tier: tier.map(Into::into),
        text: text.into(),
    };
    let stream = Arc::new(Mutex::new(UnixStream::pair().unwrap().0));
    b.d.handle(Envelope { principal: Principal::Local, command }, &stream)
}

/// The ticket's worktree was freed.
fn freed(b: &mut Bed) {
    provisioning(b);
    b.d.worktrees.get_mut(&b.worker).unwrap().status = BindingStatus::Evicted;
}

fn root(b: &Bed) -> String {
    b.d.paths.repo_root.display().to_string()
}

/// Another ticket's agent at work on the main checkout.
fn occupy_root(b: &mut Bed) {
    let mut rec = b.d.board.sessions[0].clone();
    (rec.id, rec.ticket, rec.role) = (uuid::Uuid::from_u128(0x3), ulid::Ulid(3), None);
    rec.cwd = root(b);
    rec.set_state(SessionState::Running);
    b.d.board.sessions.push(rec);
}

/// The first prompt is the helper's own text, a blank line, then the
/// starter's words; a start naming no tier is on the board's default.
#[test]
fn a_new_helpers_first_prompt_leads_with_its_own_text() {
    for (words, prompt) in [("Only the parser.", "Look.\n\nOnly the parser."), ("  ", "Look.")] {
        let mut b = helper_bed("first");
        provisioning(&mut b);
        let answer = start_as(&mut b, "review", Some("fable"), words);
        assert!(matches!(answer, Response::Provisioning), "{answer:?}");
        let [waiting] = &b.d.pending_spawns[..] else { panic!("one start waits") };
        assert_eq!(waiting.prompt.as_deref(), Some(prompt));
        let slot = waiting.helper.as_ref().unwrap();
        assert_eq!((slot.role.as_str(), slot.tier.as_str()), ("Review", "fable"));
        let again = message(start_as(&mut b, "Review", Some("fable"), "and the lexer"));
        assert!(again.contains("already starting"), "{again}");
    }
    let mut b = helper_bed("default");
    provisioning(&mut b);
    start_as(&mut b, "Review", None, "");
    let tier = b.d.tier_book().default_tier().id;
    assert_eq!(b.d.pending_spawns[0].helper.as_ref().unwrap().tier, tier);
}

/// A helper already on its tier is the one told, never a second one; a
/// deleted definition refuses a new helper alone.
#[test]
fn a_start_reuses_the_helper_that_is_there() {
    let mut b = helper_bed("reuse");
    seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    b.d.board.sessions[0].claude_has_prompted = true;
    b.d.board.helpers.clear();
    let gone = message(start_as(&mut b, "Audit", Some("fable"), "look"));
    assert_eq!(gone, "no helper Audit on this board");
    let other_tier = message(start_as(&mut b, "Review", Some("opus"), "look"));
    assert_eq!(other_tier, "no helper Review on this board");

    let count = b.d.board.sessions.len();
    let answer = start_as(&mut b, "REVIEW", None, "");
    assert!(matches!(answer, Response::Spawned { id: REVIEW, fresh: false }), "{answer:?}");
    // Its pane is still taking a prompt, so the new words queue at its seat.
    b.d.board.sessions[0].set_state(SessionState::Spawning);
    start_as(&mut b, "Review", Some("fable"), "the lexer too");
    assert_eq!((b.d.board.sessions.len(), b.d.pending_spawns.len()), (count, 0));
    let [ask] = &b.d.queued[..] else { panic!("{} asks", b.d.queued.len()) };
    assert_eq!(
        (ask.key(), ask.text.as_str()),
        (SeatKey::helper(b.worker, REVIEW), "the lexer too")
    );

    let mut b = helper_bed("two-tiers");
    seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    seat_helper(&mut b, AUDIT, "Review", SessionState::Running);
    b.d.board.sessions[0].tier = "opus".into();
    let which = message(start_as(&mut b, "Review", None, "look"));
    assert!(which.contains("name the tier"), "{which}");
}

/// Where the ticket's tools are off no helper starts or is told anything;
/// a `read` column starts one.
#[test]
fn an_off_column_starts_no_helper() {
    let mut b = helper_bed("off");
    provisioning(&mut b);
    let set = |b: &mut Bed, tools| {
        b.d.board.column_mut("TODO").unwrap().settings.agent_tools = tools;
    };
    set(&mut b, AgentTools::Off);
    let words = "agent tools are off in this column, so no helper starts here";
    assert_eq!(message(start_as(&mut b, "Review", Some("fable"), "")), words);
    assert_eq!(message(start(&mut b, Some(slot(REVIEW, "Review", "fable")))), words);
    assert!(b.d.pending_spawns.is_empty());
    set(&mut b, AgentTools::Read);
    let answer = start_as(&mut b, "Review", Some("fable"), "");
    assert!(matches!(answer, Response::Provisioning), "{answer:?}");
    b.d.board.mcp_tools = false;
    assert!(message(start_as(&mut b, "Audit", Some("fable"), "")).contains("off on this board"));
}

/// The launch lists the helper's own tools and tells it the helper's brief;
/// a helper on the crown's ticket is launched as no crown.
#[test]
fn a_helpers_launch_is_a_helpers() {
    let mut b = helper_bed("launch");
    seat_helper(&mut b, REVIEW, "Review", SessionState::Sleeping);
    b.d.board.crown = Some(b.worker);
    let pick = bridge::Pick {
        road: Road::Hooks,
        folder: None,
        hook_set: crate::hook_settings::HookSet::Full,
    };
    let cwd = std::path::Path::new("/r");
    let context = |id| b.d.launch_context(id, b.worker, SessionKind::Claude, cwd, false, &pick);
    let (helper, primary) = (context(REVIEW), context(b.seat));
    assert_eq!((helper.tools, helper.crowned), (ToolSet::Helper, false));
    assert_eq!((primary.tools, primary.crowned), (ToolSet::Tier(AgentTools::Full), true));
}

/// A helper on a freed worktree runs on the main checkout, after the agent
/// that holds it; a crown's start there is refused with who that is.
#[test]
fn a_helper_on_a_freed_worktree_waits_for_the_main_checkout() {
    let mut b = helper_bed("freed");
    freed(&mut b);
    b.d.board.sessions[0].cwd = "/gone".into();
    occupy_root(&mut b);
    start_as(&mut b, "Review", Some("fable"), "what landed?");
    assert!(b.d.pending_spawns.is_empty(), "no tree is cut for it");
    assert_eq!(b.d.worktrees[&b.worker].status, BindingStatus::Evicted);
    let [ask] = &b.d.queued[..] else { panic!("{} asks", b.d.queued.len()) };
    assert_eq!((ask.cwd.clone(), ask.text.as_str()), (root(&b), "Look.\n\nwhat landed?"));
    assert!(matches!(&ask.seat, QueuedSeat::Start(_, Some(s)) if s.role == "Review"));
    assert!(!b.d.ask_holders(ask).is_empty(), "behind the agent at work there");

    let crown = SpawnSource::Crown(b.crown);
    let audit = Some(slot(AUDIT, "Audit", "fable"));
    let words =
        message(b.d.spawn_in_seat(b.worker, audit, SessionKind::Claude, true, None, crown, false));
    assert!(words.contains("T-3") && words.contains("worktree was freed"), "{words}");

    // One parked before the tree went wakes there too, and so do its words.
    seat_helper(&mut b, REVIEW, "Audit", SessionState::Sleeping);
    b.d.board.sessions[0].cwd = "/gone".into();
    let rec = b.d.board.session(REVIEW).unwrap();
    assert_eq!(b.d.wake_cwd(rec), root(&b));
    let mut ask = queued(&b, REVIEW, QueuedSeat::Wake(REVIEW));
    ask.cwd = "/gone".into();
    b.d.queued = vec![ask];
    b.d.follow_freed_worktrees();
    assert_eq!(b.d.queued[0].cwd, root(&b));
    assert_eq!(b.d.wake_cwd(b.d.board.session(b.seat).unwrap()), "/gone", "never a primary");
}

/// A start that waited on a tree since freed goes to the main checkout when
/// only helpers wait, and has the tree cut again when the primary does.
#[test]
fn a_freed_tree_is_cut_again_for_its_primary_alone() {
    for primary in [false, true] {
        let mut b = helper_bed("tree-gone");
        provisioning(&mut b);
        b.d.board.sessions.clear();
        b.d.board.sessions.push(helper_bed("spare").d.board.sessions[0].clone());
        occupy_root(&mut b);
        b.d.board.sessions.remove(0);
        start_as(&mut b, "Review", Some("fable"), "");
        if primary {
            start(&mut b, None);
        }
        assert_eq!(b.d.pending_spawns.len(), 1 + usize::from(primary));
        b.d.worktrees.get_mut(&b.worker).unwrap().status = BindingStatus::Evicted;
        b.d.after_tree_gone(b.worker);
        if primary {
            assert_eq!(b.d.pending_spawns.len(), 2, "both wait for the tree");
            assert!(b.d.queued.is_empty());
        } else {
            assert!(b.d.pending_spawns.is_empty());
            assert_eq!(b.d.queued[0].cwd, root(&b));
        }
    }
}

/// A merge on a ticket whose helpers alone hold panes tells nobody.
#[test]
fn a_merge_is_never_told_to_a_helper() {
    let mut b = helper_bed("merged");
    freed(&mut b);
    seat_helper(&mut b, REVIEW, "Review", end_turn());
    let seat = b.seat;
    b.d.board.sessions.retain(|s| s.id != seat);
    let by = Principal::Automation { rule: "test".into() };
    let told = b.d.notice_after_merge(b.worker, &by, true);
    assert!(matches!(told, "no_pane" | "off"), "{told}");
    assert!(b.d.owed.is_empty() && b.d.queued.is_empty());
}

/// Raise a typed hand as the helper and answer it as the person.
fn answered(b: &mut Bed) -> uuid::Uuid {
    let rec = b.d.board.sessions.iter_mut().find(|s| s.id == REVIEW).unwrap();
    rec.claude_session_id = Some(REVIEW);
    let raise: Command = serde_json::from_value(serde_json::json!({"cmd":"agent_hand",
        "operation":uuid::Uuid::new_v4(),"reason":"Which key?",
        "ask":{"kind":"question","why":"Two are listed."}}))
    .unwrap();
    let raised = serde_json::to_value(b.d.handle_agent(REVIEW, raise)).unwrap();
    assert!(raised["id"].is_string(), "{raised}");
    let operation = uuid::Uuid::new_v4();
    let answer: Command = serde_json::from_value(serde_json::json!({"cmd":"send_hand_answers",
        "ticket":b.worker,"operation":operation,
        "answers":[{"id":raised["id"],"revision":1,"kind":"answer","text":"The first."}]}))
    .unwrap();
    let state = b.d.board.session(REVIEW).unwrap().state.clone();
    set(b, SessionState::Sleeping);
    let stream = Arc::new(Mutex::new(UnixStream::pair().unwrap().0));
    let sent = b.d.handle(Envelope { principal: Principal::Local, command: answer }, &stream);
    assert!(!matches!(sent, Response::Err { .. }), "{sent:?}");
    set(b, state);
    operation
}

fn set(b: &mut Bed, state: SessionState) {
    b.d.board.sessions.iter_mut().find(|s| s.id == REVIEW).unwrap().set_state(state);
}

fn hand(b: &Bed) -> mesimon_core::person_hand::OpenHand {
    b.d.board.ticket(b.worker).unwrap().open_hands[0].clone()
}

/// An answer is addressed to the helper that asked, beside a live primary,
/// and a parked one is woken for it: the queue holds the words meanwhile.
#[test]
fn an_answer_goes_to_the_helper_that_asked_and_wakes_it() {
    use mesimon_core::person_hand::HandStatus;
    let mut b = helper_bed("answer");
    b.d.board.sessions[0].started_by = None;
    seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    b.d.board.sessions[0].started_by = None;
    b.d.board.sessions[0].cwd = "/tree".into();
    answered(&mut b);
    let to = hand(&b).responses[0].recipient.clone().unwrap();
    assert_eq!((to.session, hand(&b).status.clone()), (REVIEW, HandStatus::Queued));

    // Parked where the worktree is still being cut: the wake waits for it,
    // asked once, and the answer stays queued.
    set(&mut b, SessionState::Sleeping);
    provisioning(&mut b);
    for _ in 0..2 {
        b.d.drain_hand_answers();
        let woken: Vec<_> = b.d.pending_resumes.iter().map(|r| r.session).collect();
        assert_eq!(woken, [REVIEW]);
        assert_eq!(hand(&b).status, HandStatus::Queued);
    }

    // Parked with the main checkout busy: it waits for its turn there.
    b.d.pending_resumes.clear();
    b.d.worktrees.get_mut(&b.worker).unwrap().status = BindingStatus::Evicted;
    occupy_root(&mut b);
    b.d.drain_hand_answers();
    assert!(b.d.pending_resumes.is_empty());
    assert_eq!(hand(&b).status, HandStatus::Queued);
}

/// Review at rest or parked on the main checkout, its ticket's worktree freed,
/// and another ticket's agent at work there.
pub(super) fn beside_root(name: &str, kind: SessionKind, state: SessionState) -> Bed {
    let mut b = helper_bed(name);
    freed(&mut b);
    b.d.board.sessions[0].cwd = "/gone".into();
    let cwd = root(&b);
    seat_helper(&mut b, REVIEW, "Review", state);
    let rec = &mut b.d.board.sessions[0];
    (rec.kind, rec.cwd) = (kind, cwd);
    (rec.claude_has_prompted, rec.codex_has_run_turn) = (true, true);
    occupy_root(&mut b);
    b
}

/// Its one queued ask, waiting behind T-3 on the main checkout.
fn waits_behind(b: &Bed, text: &str) {
    let [ask] = &b.d.queued[..] else { panic!("{} asks", b.d.queued.len()) };
    assert_eq!((ask.key(), ask.text.as_str()), (SeatKey::helper(b.worker, REVIEW), text));
    assert_eq!(ask.cwd, root(b));
    assert!(b.d.ask_holders(ask).contains(&ulid::Ulid(3)));
}

/// Words for a helper whose pane is open on the main checkout wait for the
/// agent at work there, as a start does: nothing is typed and nothing is owed.
#[test]
fn an_idle_helpers_follow_up_waits_for_the_main_checkout() {
    for kind in [SessionKind::Codex, SessionKind::Claude, SessionKind::Agy] {
        let mut b = beside_root("follow-up", kind, end_turn());
        let answer = start_as(&mut b, "Review", Some("fable"), "the lexer too");
        assert!(matches!(answer, Response::Queued { .. }), "{kind:?}: {answer:?}");
        assert!(b.d.owed.is_empty(), "{kind:?}");
        waits_behind(&b, "the lexer too");
        let ask = b.d.queued[0].clone();
        assert!(matches!(ask.seat, QueuedSeat::Pane(REVIEW)));
        // Its turn comes when that agent rests, and not while it cannot be read.
        let busy = b.d.board.sessions.iter().position(|s| s.ticket == ulid::Ulid(3)).unwrap();
        b.d.board.sessions[busy]
            .set_state(SessionState::Unknown { reason: UnknownReason::DaemonRestarted });
        assert!(b.d.waits_for_root(REVIEW));
        b.d.board.sessions[busy].set_state(end_turn());
        assert!(!b.d.waits_for_root(REVIEW) && b.d.ask_holders(&ask).is_empty());
    }
    // A pane still in the worktree, or a ticket set to the shared checkout,
    // waits for nobody there.
    let mut b = beside_root("elsewhere", SessionKind::Codex, end_turn());
    b.d.board.sessions[0].cwd = "/gone".into();
    assert!(!b.d.waits_for_root(REVIEW));
    b.d.board.sessions[0].cwd = root(&b);
    assert!(b.d.waits_for_root(REVIEW));
    b.d.board.ticket_mut(b.worker).unwrap().workspace = Some(WorkspaceStrategy::SharedCheckout);
    b.d.worktrees.remove(&b.worker);
    assert!(!b.d.waits_for_root(REVIEW));
}

#[test]
fn a_queued_helper_wake_takes_ownership_between_crowns_only() {
    for worn in [false, true] {
        for text in ["the lexer too", ""] {
            let mut b = beside_root("queued-owner", SessionKind::Claude, SessionState::Sleeping);
            b.d.board.crown = worn.then_some(b.crown);
            let reply = start_as(&mut b, "Review", Some("fable"), text);
            assert!(matches!(reply, Response::Queued { .. }), "{reply:?}");
            waits_behind(&b, text);
            assert!(matches!(b.d.queued[0].seat, QueuedSeat::Wake(REVIEW)));
            b.d.board.crown = Some(b.crown);
            assert_eq!(b.d.started_by_crown(SeatKey::helper(b.worker, REVIEW), b.crown), worn);
            assert!(b.d.board.started_by_crown(b.worker));
        }
    }
}

/// A wake with no words waits there too, on every road that asks for one, and
/// never takes the place of words already queued.
#[test]
fn a_bare_wake_waits_for_the_main_checkout() {
    let handled = |b: &mut Bed, command| {
        let stream = Arc::new(Mutex::new(UnixStream::pair().unwrap().0));
        b.d.handle(Envelope { principal: Principal::Local, command }, &stream)
    };
    for road in 0..3 {
        let mut b = beside_root("bare", SessionKind::Claude, SessionState::Sleeping);
        let wake = |b: &mut Bed| match road {
            0 => start_as(b, "Review", Some("fable"), " "),
            1 => handled(b, Command::ResumeSession { id: REVIEW, confirm: false }),
            _ => handled(b, Command::WakeSession { id: REVIEW }),
        };
        for _ in 0..2 {
            let answer = wake(&mut b);
            assert!(matches!(answer, Response::Queued { .. }), "road {road}: {answer:?}");
            waits_behind(&b, "");
        }
        assert!(matches!(b.d.board.session(REVIEW).unwrap().state, SessionState::Sleeping));
        start_as(&mut b, "Review", Some("fable"), "the lexer too");
        waits_behind(&b, "the lexer too");
        assert!(matches!(wake(&mut b), Response::Queued { .. }));
        waits_behind(&b, "the lexer too");
    }
}

/// A wake that waited for a tree since freed, and an answer for a helper whose
/// pane is open, take the same turn.
#[test]
fn a_replayed_wake_and_an_answer_wait_for_the_main_checkout() {
    use mesimon_core::person_hand::HandStatus;
    for prompt in [None, Some("the lexer too".to_string())] {
        let mut b = beside_root("replay", SessionKind::Claude, SessionState::Sleeping);
        let resume = |b: &Bed| PendingResume {
            ticket: b.worker,
            session: REVIEW,
            confirm: false,
            brief: false,
            ack: Ack::PROMPT,
            ask: None,
            assistant: None,
            phone: None,
            prompt: prompt.clone(),
            prompt_receipt: None,
            plan: false,
            cause: ResumeCause::ParkedWake,
            by: None,
        };
        let waiting = resume(&b);
        b.d.pending_resumes.push(waiting);
        b.d.after_tree_gone(b.worker);
        assert!(b.d.pending_resumes.is_empty());
        waits_behind(&b, prompt.as_deref().unwrap_or_default());
        assert!(matches!(b.d.board.session(REVIEW).unwrap().state, SessionState::Sleeping));
        // Replayed again over other words, only words of its own replace them.
        b.d.queued[0].text = "queued first".into();
        b.d.replay_resumes(vec![resume(&b)]);
        waits_behind(&b, prompt.as_deref().unwrap_or("queued first"));
    }

    let mut b = beside_root("open-pane", SessionKind::Claude, end_turn());
    b.d.board.sessions[0].started_by = None;
    answered(&mut b);
    b.d.drain_hand_answers();
    assert!(b.d.hand_workers.is_empty(), "nothing goes to the pane yet");
    assert_eq!(hand(&b).status, HandStatus::Queued);
    for s in b.d.board.sessions.iter_mut().filter(|s| s.ticket == ulid::Ulid(3)) {
        s.set_state(end_turn());
    }
    b.d.drain_hand_answers();
    assert_eq!(b.d.hand_workers.len(), 1, "its turn");
}

/// A start runs under the definition it was asked with. One that took the
/// name while the worktree was cut never has the old prompt; a helper already
/// here is woken and told whatever became of its definition.
#[test]
fn a_replaced_definition_never_runs_the_old_prompt() {
    let replace = |b: &mut Bed| {
        let def = b.d.board.helpers.iter_mut().find(|h| h.name == "Review").unwrap();
        (def.id, def.text) = ("another".into(), "Rewrite it all.".into());
    };
    let mut b = helper_bed("swap");
    provisioning(&mut b);
    start_as(&mut b, "Review", Some("fable"), "the parser");
    let waiting = b.d.pending_spawns[0].helper.clone().unwrap();
    assert_eq!(waiting.def.as_deref(), Some("Review"));
    // The queue's file and a sibling's reservation carry it.
    let saved = serde_json::to_string(&waiting).unwrap();
    assert_eq!(serde_json::from_str::<HelperSlot>(&saved).unwrap(), waiting);
    let slot = waiting;
    let gate =
        |b: &Bed, slot: &HelperSlot| b.d.helper_start_gate(b.worker, slot, SessionKind::Claude);
    gate(&b, &slot).unwrap();
    // Edited in place it is the same helper.
    b.d.board.helpers[0].text = "Look twice.".into();
    b.d.board.helpers[0].name = "review".into();
    gate(&b, &slot).unwrap();
    b.d.board.helpers[0].name = "Review".into();

    replace(&mut b);
    let words = gate(&b, &slot).unwrap_err();
    assert!(words.contains("Review was replaced"), "{words}");
    let seated = b.d.board.sessions.len();
    // The tree came up: the replay is refused, on the feed, with no session.
    let binding = b.d.worktrees.get_mut(&b.worker).unwrap();
    binding.status = BindingStatus::Attached;
    b.d.replay_worktree_waiters(b.worker);
    assert!(b.d.pending_spawns.is_empty() && b.d.queued.is_empty());
    assert_eq!(b.d.board.sessions.len(), seated);
    assert!(b.d.board.sessions.iter().all(|s| s.role.is_none()));
    // An earlier build's start names no definition and goes by the name.
    gate(&b, &HelperSlot { def: None, ..slot }).unwrap();

    // One already here: told and woken with the definition replaced or gone.
    for gone in [false, true] {
        let mut b = beside_root("kept", SessionKind::Claude, SessionState::Sleeping);
        if gone {
            b.d.board.helpers.clear();
        } else {
            replace(&mut b);
        }
        assert_eq!(HelperSlot::of(b.d.board.session(REVIEW).unwrap()).unwrap().def, None);
        let answer = start_as(&mut b, "Review", Some("fable"), "the lexer too");
        assert!(matches!(answer, Response::Queued { .. }), "{answer:?}");
        waits_behind(&b, "the lexer too");
    }
}
