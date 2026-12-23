//! T-1287: a background task's `<task-notification>` fires Claude Code's
//! `UserPromptSubmit` (T-135), inside a running turn or waking an idle seat.
//! It is the harness's words, never a person's: the readers that stand for a
//! person take nothing from it. Each case below sends the notification, then
//! a person's prompt, so that it fails when a reader counts the first.

use super::*;
use crate::server::crownwake::ToldHand;
use crate::server::queued_person_push_tests::{daemon, prompt_frame, worker_ticket};
use mesimon_core::board::Raised;

const NOTIFICATION: &str = "<task-notification>\n<task-id>bqvffdb91</task-id>\n\
    <status>completed</status>\n<summary>Background command \"cargo ut\" completed \
    (exit code 0)</summary>\n</task-notification>";

fn raised() -> Raised {
    Raised {
        for_crown: false,
        at: "@0".into(),
        by: "agent:x".into(),
        reason: "Ship is yours".into(),
    }
}

/// The fixture's daemon (one Claude pane, an ask queued at it) with its
/// ticket on the board, a hand up, and the seat at `state`.
fn with_seat(tag: &str, state: SessionState, f: impl FnOnce(&mut Daemon, ulid::Ulid, uuid::Uuid)) {
    let dir = std::env::temp_dir()
        .join(format!("msmn-t1287-{tag}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    let (mut d, _, _rx) = daemon(&dir);
    let sid = d.board.sessions[0].id;
    let ticket = d.board.sessions[0].ticket;
    let mut t = worker_ticket(ticket, "IN PROGRESS", "a");
    t.raised = Some(raised());
    d.board.tickets.push(t);
    d.board.sessions[0].state = state.clone();
    d.board.sessions[0].pane_key = Some("1:%0".into());
    d.machines.insert(sid, Machine::new(state, 1_000));
    f(&mut d, ticket, sid);
    drop(d);
    let _ = std::fs::remove_dir_all(dir);
}

fn hand_up(d: &Daemon, ticket: ulid::Ulid) -> bool {
    d.board.ticket(ticket).is_some_and(|t| t.raised.is_some())
}

/// The T-1196 and T-1208 shapes: the worker's own `cargo` run ends inside
/// its turn. The queued ask, the hand, the crown's told hand, the merged
/// notice's mark and the dialog count all stand; a person's prompt then
/// takes each as before.
#[test]
fn a_notification_inside_a_turn_is_nobody_s_prompt() {
    with_seat("mid", SessionState::Running, |d, ticket, sid| {
        d.crown_hands.insert(
            SeatKey::primary(ticket),
            ToldHand { id: None, reason: "Ship is yours".into(), told_ms: 1 },
        );
        d.notice_turns.insert(sid);
        d.on_hook(prompt_frame(sid, Road::Hooks, NOTIFICATION));
        assert_eq!(d.board.session(sid).unwrap().state, SessionState::Running);
        assert_eq!(d.queued.len(), 1, "the queued ask waits for the turn's end");
        assert!(hand_up(d, ticket), "the hand stays up");
        assert!(
            d.crown_hands.contains_key(SeatKey::primary(ticket)),
            "the crown's told hand stands"
        );
        assert!(d.notice_turns.contains(&sid), "the notice turn is still the notice's");
        assert_eq!(mesophon::prompts_now(&d.prompts_heard, sid), 0, "no dialog spoken past");
        d.on_hook(prompt_frame(sid, Road::Hooks, "a person's words"));
        assert!(d.queued.is_empty(), "a person talking ahead of the ask drops it");
        assert!(hand_up(d, ticket), "a person's prompt keeps the hand for the person");
        assert!(!d.crown_hands.contains_key(SeatKey::primary(ticket)));
        assert!(!d.notice_turns.contains(&sid), "a person's prompt begins a turn of its own");
        assert_eq!(mesophon::prompts_now(&d.prompts_heard, sid), 1);
    });
}

/// The T-1204 shape: a subagent's report wakes the idle seat. The turn
/// begins (the machine still takes the edge), and it is nobody's answer:
/// T-311's turn-start edge leaves the hand up, and the ask stays queued.
#[test]
fn a_notification_waking_an_idle_seat_begins_a_turn_nobody_asked_for() {
    let idle = SessionState::Idle { stop_reason: StopReason::EndTurn };
    with_seat("idle", idle.clone(), |d, ticket, sid| {
        d.on_hook(prompt_frame(sid, Road::Hooks, NOTIFICATION));
        assert_eq!(d.board.session(sid).unwrap().state, SessionState::Running, "a turn began");
        assert!(hand_up(d, ticket), "a turn the agent's own work began answers no hand");
        assert_eq!(d.queued.len(), 1, "the ask waits for this turn's end");
    });
    with_seat("idle-person", idle, |d, ticket, sid| {
        d.on_hook(prompt_frame(sid, Road::Hooks, "a person's words"));
        assert!(hand_up(d, ticket), "a person's prompt on an idle seat keeps it");
    });
}

/// A person's last move keeps its no-undo guard through a notification:
/// automation may not reverse it until the person asks the agent to work.
#[test]
fn a_notification_keeps_the_person_s_move_guarded() {
    with_seat("move", SessionState::Running, |d, ticket, sid| {
        let now = Instant::now();
        d.moves.record(ticket, "IN PROGRESS", "BACKLOG", &Principal::Local, None, now);
        let auto = Principal::Automation { rule: "automove".into() };
        d.on_hook(prompt_frame(sid, Road::Hooks, NOTIFICATION));
        let held = d.moves.check(ticket, "BACKLOG", "IN PROGRESS", &auto, now);
        assert!(held.is_err(), "the person's drag is still theirs");
        d.on_hook(prompt_frame(sid, Road::Hooks, "a person's words"));
        let freed = d.moves.check(ticket, "BACKLOG", "IN PROGRESS", &auto, now);
        assert!(freed.is_ok(), "their ask supersedes their drag (T-186): {freed:?}");
    });
}

/// The crown's journal (`crown_prompted`): inside a turn a notification
/// leaves the turn's cause; on an idle crown seat it begins a turn with no
/// cause, never a person's (2026-11-13: three acts read `person`).
#[test]
fn a_notification_on_the_crown_s_seat_is_no_cause() {
    let wake = mesimon_core::crownact::Cause::Wake { news: "T-9 delivered".into() };
    with_seat("crown-mid", SessionState::Running, |d, ticket, sid| {
        d.board.crown = Some(ticket);
        d.crown_cause = Some(wake.clone());
        d.on_hook(prompt_frame(sid, Road::Hooks, NOTIFICATION));
        assert_eq!(d.crown_cause, Some(wake.clone()), "the wake's turn keeps its cause");
        d.on_hook(prompt_frame(sid, Road::Hooks, "a person's words"));
        assert_eq!(d.crown_cause, Some(mesimon_core::crownact::Cause::Person));
    });
    let idle = SessionState::Idle { stop_reason: StopReason::EndTurn };
    with_seat("crown-idle", idle, |d, ticket, sid| {
        d.board.crown = Some(ticket);
        d.crown_cause = Some(wake.clone());
        d.on_hook(prompt_frame(sid, Road::Hooks, NOTIFICATION));
        assert_eq!(d.crown_cause, None, "a turn nobody started has no cause");
    });
}

/// The T-1270 shape, kept: the person answers the hand with a `!` line
/// from the board. Its receipt is the box reading empty, no prompt hook,
/// and it lowers the hand as their prompt would; the line's own
/// notification no longer has to.
#[test]
fn a_person_s_shell_line_from_the_board_answers_the_hand() {
    let idle = SessionState::Idle { stop_reason: StopReason::EndTurn };
    with_seat("shell", idle, |d, ticket, sid| {
        d.crown_hands.insert(
            SeatKey::primary(ticket),
            ToldHand { id: None, reason: "Ship is yours".into(), told_ms: 1 },
        );
        let sid16 = d.board.sessions[0].sid16();
        let t0 = now_ms();
        let mut owed = Owed::pasted(SeatKey::primary(ticket), Ack::PROMPT, t0);
        owed.screen_acked = true;
        d.owed.insert(sid, owed);
        let empty = mesimon_backend_tmux::InputScreen {
            lines: vec!["─".repeat(20), "❯ ".into(), "─".repeat(20)],
            cursor: None,
        };
        d.screens.insert(sid16, (t0 + SHELL_RENDER_MS + 1, empty));
        d.settle_owed(t0 + SHELL_RENDER_MS + 2);
        assert!(!d.owed.contains_key(&sid), "the box read empty: the line went in");
        assert!(hand_up(d, ticket), "acknowledging the person's line keeps the ask");
        assert!(!d.crown_hands.contains_key(SeatKey::primary(ticket)));
    });
}

/// Exercise the template senders with the same custom text. The receipt belongs
/// to one board delivery, even when the person subsequently types identical words.
#[test]
fn each_template_follows_its_authors_hand_rule() {
    use mesimon_core::command::MergeRequest;
    use mesimon_core::prompts::AgentPrompt;

    let text = "please review";
    for kind in AgentPrompt::ALL {
        let idle = SessionState::Idle { stop_reason: StopReason::EndTurn };
        with_seat("template", idle, |d, ticket, sid| {
            d.board.sessions[0].road = Road::Mod;
            d.modroad.seat_bridge(sid, &["submit"]);
            d.board.prompts.set(kind, Some(text.into()));
            let response = match kind {
                AgentPrompt::Rebase | AgentPrompt::Merged => {
                    d.worktrees.insert(
                        ticket,
                        Binding::new(
                            d.paths.repo_root.join("wt"),
                            "msmn/worker".into(),
                            "cut".into(),
                            "cut".into(),
                            BindingStatus::Attached,
                        ),
                    );
                    let request = if kind == AgentPrompt::Rebase {
                        MergeRequest::Rebase
                    } else {
                        MergeRequest::MergedNotice
                    };
                    d.merge_to_agent(ticket, request, &Principal::Local, Ack::PROMPT)
                }
                AgentPrompt::NoteUpdated => {
                    let Response::NoteWritten { note: Some(note) } =
                        d.write_note(ticket, None, "a note".into(), None, &Principal::Local)
                    else {
                        panic!("write note")
                    };
                    d.note_to_agent(ticket, note)
                }
                // An assistant's words ride the queue as a linked board's
                // do (T-2062); what binds them is `tocrown`'s own tests'.
                AgentPrompt::BoardAsk | AgentPrompt::BoardReply | AgentPrompt::AssistantAsk => {
                    d.board.crown = Some(ticket);
                    d.queued[0].from_board = Some(peer::FromBoard {
                        name: "peer".into(),
                        path: "/peer".into(),
                        words: text.into(),
                        reply: kind == AgentPrompt::BoardReply,
                        assistant: None,
                    });
                    d.queued[0].text = text.into();
                    d.send_queued_ask(SeatKey::primary(ticket))
                }
                AgentPrompt::CrownWake => {
                    d.board.crown = Some(ticket);
                    d.deliver(
                        SeatKey::primary(ticket),
                        QueuedSeat::Pane(sid),
                        text.into(),
                        Ack::CROWN_WAKE,
                        false,
                        false,
                    )
                }
                AgentPrompt::BackgroundTaskNotice => {
                    d.paste_template(ticket, text, Ack::BACKGROUND_TASK).unwrap();
                    Response::Ok
                }
            };
            assert!(matches!(response, Response::Ok), "{kind:?}: {response:?}");
            assert_eq!(d.owed[&sid].sent.as_ref().unwrap().text, text);
            d.drop_owed(sid); // the engine can queue a taken submit beyond the ack window
            d.on_hook(prompt_frame(sid, Road::Mod, text));
            assert_eq!(d.board.sessions[0].state, SessionState::Running);
            assert!(hand_up(d, ticket), "{kind:?}: no author class lowers a person's hand");
            d.on_hook(prompt_frame(sid, Road::Mod, text));
            assert!(hand_up(d, ticket), "{kind:?}: the person's prompt keeps it too");
        });
    }
}

#[test]
fn long_paste_confirms_the_owed_notice_and_its_board_receipt() {
    with_seat("paste", SessionState::Running, |d, ticket, sid| {
        let words = "  The change was merged.\n".repeat(100);
        let sent = Parked { text: words.clone(), brief: false, title: false };
        d.paste_entered(sid, ticket, &words, Ack::BACKGROUND_TASK, Some(sent), true);
        d.owed.get_mut(&sid).unwrap().notice = true;
        let prompt =
            format!("\n\n<pasted_content id=\"19e3\">\n{words}\n</pasted_content id=\"19e3\">\n");
        d.on_hook(prompt_frame(sid, Road::Hooks, &prompt));
        assert!(!d.owed.contains_key(&sid));
        assert!(d.notice_turns.contains(&sid));
        assert!(d.board.session(sid).unwrap().board_prompts.is_empty());
        assert_eq!(mesophon::prompts_now(&d.prompts_heard, sid), 0);
    });
}

#[test]
fn a_person_can_answer_before_the_board_prompt_is_heard() {
    with_seat("ahead", SessionState::Running, |d, ticket, sid| {
        d.paste_entered(sid, ticket, "board news", Ack::CROWN_WAKE, None, true);
        d.on_hook(prompt_frame(sid, Road::Hooks, "my answer"));
        assert!(hand_up(d, ticket), "a real prompt before the board receipt keeps the hand");
        d.board.ticket_mut(ticket).unwrap().raised = Some(raised());
        d.on_hook(prompt_frame(
            sid,
            Road::Hooks,
            "<pasted_content id=x>\nboard news\n</pasted_content>",
        ));
        assert!(hand_up(d, ticket), "the delayed board prompt cannot answer a later hand");
    });
}

#[test]
fn a_dialog_leave_started_by_board_news_keeps_its_origin_while_it_settles() {
    let dialog = SessionState::RequiresAction { reason: Reason::Question };
    with_seat("dialog", dialog, |d, ticket, sid| {
        d.paste_entered(sid, ticket, "board news", Ack::CROWN_WAKE, None, true);
        d.on_hook(prompt_frame(sid, Road::Hooks, "board news"));
        let change = d.machines.get_mut(&sid).unwrap().flush(now_ms()).expect("dialog leave");
        d.apply_change(sid, &change, None, None);
        assert!(hand_up(d, ticket));
        d.on_hook(prompt_frame(sid, Road::Hooks, "my answer"));
        assert!(hand_up(d, ticket), "the person's later settled edge keeps the ask");
    });
}

#[test]
fn late_board_hook_keeps_the_persons_queued_and_parked_words() {
    with_seat("queue", SessionState::Running, |d, ticket, sid| {
        d.board.sessions[0].road = Road::Mod;
        d.modroad.seat_bridge(sid, &["submit"]);
        d.paste_template(ticket, "board news", Ack::BACKGROUND_TASK).unwrap();
        let frame = d.owed[&sid].frame.clone().unwrap();
        // Handed to the bridge and acked by it: taken (T-1679).
        let speaks = vec!["submit".to_string()];
        let _ = d.mod_next(sid, None, None, speaks.clone());
        let _ = d.mod_next(sid, Some(frame.clone()), None, speaks.clone());
        d.drop_owed(sid);
        d.on_hook(prompt_frame(sid, Road::Mod, "board news"));
        assert!(hand_up(d, ticket));
        assert_eq!(d.queued.first().map(|q| q.text.as_str()), Some("mesimon-probe-966 words"));

        d.paste_template(ticket, "more board news", Ack::BACKGROUND_TASK).unwrap();
        let words = Parked { text: "my own answer".into(), brief: false, title: false };
        d.park(sid, ticket, words, Ack::PROMPT);
        // Its bridge had the frame before its prompt came.
        let _ = d.mod_next(sid, None, None, speaks);
        d.on_hook(prompt_frame(sid, Road::Mod, "more board news"));
        assert_eq!(d.owed[&sid].parked.as_ref().unwrap().text, "my own answer");
    });
}

#[test]
fn a_crowns_released_ask_answers_the_workers_hand() {
    with_seat("ask", SessionState::Running, |d, ticket, sid| {
        d.board.sessions[0].road = Road::Mod;
        d.modroad.seat_bridge(sid, &["submit"]);
        d.queued[0].by = Some(ulid::Ulid::new());
        let text = d.queued[0].text.clone();
        assert!(matches!(d.send_queued_ask(SeatKey::primary(ticket)), Response::Ok));
        d.on_hook(prompt_frame(sid, Road::Mod, &text));
        assert!(hand_up(d, ticket), "words alone cannot close the person's hand");
    });
}

#[test]
fn board_work_before_the_prompt_or_without_a_prompt_keeps_the_hand() {
    for words in ["board news", "!pwd"] {
        let idle = SessionState::Idle { stop_reason: StopReason::EndTurn };
        with_seat("order", idle, |d, ticket, sid| {
            d.paste_entered(sid, ticket, words, Ack::BACKGROUND_TASK, None, true);
            let mut tool = prompt_frame(sid, Road::Hooks, "");
            tool.event = "PostToolUse".into();
            tool.payload = serde_json::json!({"tool_name":"Read","tool_response":{}});
            d.on_hook(tool);
            assert_eq!(d.board.sessions[0].state, SessionState::Running);
            assert!(hand_up(d, ticket), "{words}");
            if words == "board news" {
                d.on_hook(prompt_frame(sid, Road::Hooks, words));
                assert!(hand_up(d, ticket));
            }
            d.on_hook(prompt_frame(sid, Road::Hooks, "my answer"));
            assert!(hand_up(d, ticket), "the person's prompt keeps it too");
        });
    }
}

#[test]
fn a_persons_whitespace_and_a_missing_hook_cannot_spend_another_receipt() {
    with_seat("exact", SessionState::Running, |d, ticket, sid| {
        d.paste_entered(sid, ticket, "Please continue.", Ack::BACKGROUND_TASK, None, true);
        d.on_hook(prompt_frame(sid, Road::Hooks, "Please   continue."));
        assert!(hand_up(d, ticket), "the person's words keep the hand");
        d.board.ticket_mut(ticket).unwrap().raised = Some(raised());
        d.on_hook(prompt_frame(sid, Road::Hooks, "Please continue."));
        assert!(hand_up(d, ticket));
        for words in ["one", "two", "three"] {
            d.paste_entered(sid, ticket, words, Ack::BACKGROUND_TASK, None, true);
        }
        let saved = serde_json::to_value(&d.board.sessions[0]).unwrap();
        d.board.sessions[0] = serde_json::from_value(saved).unwrap();
        d.owed.clear();
        d.on_hook(prompt_frame(sid, Road::Hooks, "one"));
        assert!(hand_up(d, ticket), "a missing hook from the previous daemon keeps it");
    });
}

#[test]
fn an_old_panes_prompt_cannot_answer_a_replacements_hand() {
    with_seat("pane", SessionState::Running, |d, ticket, sid| {
        let mut frame = prompt_frame(sid, Road::Hooks, "late answer");
        frame.pane = Some("1:%9".into());
        d.on_hook(frame);
        assert!(hand_up(d, ticket));
        assert_eq!(d.queued.len(), 1);
    });
}

/// A wake whose kill took the tmux server's last session down: the new pane
/// is on a new server, and the old one is remembered as left (T-1418).
#[test]
fn a_left_pane_on_a_restarted_server_cannot_answer_a_replacements_hand() {
    with_seat("restarted", SessionState::Running, |d, ticket, sid| {
        d.reseat_pane(sid, "2:%0".into());
        let mut frame = prompt_frame(sid, Road::Hooks, "late answer");
        frame.pane = Some("1:%0".into());
        d.on_hook(frame);
        assert!(hand_up(d, ticket));
    });
}

/// A pane the seat never had (T-1418): the hook ran inside another tmux, a
/// test runner's pane or a nested one, and the frame is the seat's.
#[test]
fn a_prompt_from_a_pane_the_seat_never_had_answers_its_hand() {
    with_seat("never", SessionState::Running, |d, ticket, sid| {
        let mut frame = prompt_frame(sid, Road::Hooks, "my answer");
        frame.pane = Some("4194303:%77".into());
        d.on_hook(frame);
        assert!(hand_up(d, ticket), "that prompt has no lowering authority");
    });
}

#[test]
fn a_codex_board_enter_cannot_claim_the_second_turn_in_a_gap() {
    with_seat("gap", SessionState::Running, |d, ticket, sid| {
        let rec = &mut d.board.sessions[0];
        rec.kind = SessionKind::Codex;
        rec.codex_generation = Some(1);
        rec.codex_turn_id = Some("before".into());
        let snap = |seq, turn, ordinal| {
            serde_json::from_value(serde_json::json!({
                "session":sid, "generation":1, "sequence":seq, "heartbeat_ms":now_ms(),
                "thread_id":"thread", "turn_id":turn, "turn_number":ordinal,
                "state":{"state":"idle","stop_reason":"end_turn"}, "observation_hold":false
            }))
            .unwrap()
        };
        d.on_codex_snapshots(vec![(sid, Some(snap(1, "before", 1)))]);
        let rec = &mut d.board.sessions[0];
        rec.codex_submit_sent = true;
        rec.codex_board_submit = true;
        d.board.ticket_mut(ticket).unwrap().raised = Some(raised());
        d.on_codex_snapshots(vec![(sid, Some(snap(8, "persons-next-turn", 3)))]);
        assert!(hand_up(d, ticket), "the person's second turn keeps the ask");
    });
}

#[test]
fn receipts_expire_and_an_untaken_frame_or_a_midturn_steer_leaves_none() {
    with_seat("expiry", SessionState::Running, |d, ticket, sid| {
        for index in 0..12 {
            d.paste_entered(sid, ticket, &index.to_string(), Ack::BACKGROUND_TASK, None, true);
        }
        assert_eq!(d.board.sessions[0].board_prompts.len(), 8);
        assert!(d.take_board_prompt(sid, Some("0")).is_none());
        d.board.sessions[0].board_prompts.last_mut().unwrap().expires = now_ms();
        assert!(d.take_board_prompt(sid, Some("11")).is_none());
        d.paste_entered(sid, ticket, "midturn", Ack::BACKGROUND_TASK, None, false);
        assert!(d.take_board_prompt(sid, Some("midturn")).is_none());

        d.board.sessions[0].road = Road::Mod;
        d.modroad.seat_bridge(sid, &["submit"]);
        d.paste_template(ticket, "never taken", Ack::BACKGROUND_TASK).unwrap();
        d.settle_owed(now_ms() + INFLIGHT_MS + 1);
        d.on_hook(prompt_frame(sid, Road::Mod, "never taken"));
        assert!(hand_up(d, ticket), "the person's hand stays open");
    });
}
