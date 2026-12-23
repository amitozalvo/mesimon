use super::*;

#[test]
fn a_merge_refusal_reaches_the_feed_and_ticket_only_while_current() {
    let dir = std::env::temp_dir().join(format!("msmn-t1049-{}", std::process::id()));
    let (mut d, _, _rx) = queued_person_push_tests::daemon(&dir);
    let id = d.board.sessions[0].ticket;
    d.board.sessions[0].confidence = Confidence::High;
    d.board.merge_into = MergeInto::Main;
    d.board.tickets.push(queued_person_push_tests::worker_ticket(id, "REVIEW", "0"));
    d.worktrees.insert(
        id,
        Binding::new(
            dir.join("worker"),
            "msmn/worker".into(),
            "base".into(),
            "tip".into(),
            BindingStatus::Attached,
        ),
    );
    d.wt_agg.insert(
        id,
        worktree::Aggregate {
            ahead: 1,
            tip: "tip".into(),
            base_tip: "base".into(),
            ..Default::default()
        },
    );
    let (socket, _peer) = UnixStream::pair().unwrap();
    let client = Arc::new(Mutex::new(socket));
    d.train.arm(&client, false);
    let raw = format!(
        "git merge failed:\n\terror: untracked café.txt\u{1b}\u{202e}\n{}",
        "é".repeat(3000)
    );
    d.record_train_refusal(id, "tip".into(), &raw, None);
    d.feed.flush().unwrap();
    let line: serde_json::Value = std::fs::read_to_string(d.paths.activity_log())
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|line| line["cmd"] == "merge_train_refused:merge")
        .unwrap();
    assert_eq!(line["actor"], "automation");
    assert_eq!(line["ticket"], id.to_string());
    let detail = line["outcome"].as_str().unwrap();
    assert!(detail.starts_with("git merge failed: error: untracked café.txt "));
    assert!(detail.len() <= 2048 && detail.ends_with('…'));
    assert_eq!(mesimon_core::text::scrub_text(detail), detail);
    assert_eq!(d.merge_by(id).by, "train");
    assert_eq!(d.merge_by(id).why, detail);

    // Either tip moving invalidates the reason without needing another attempt.
    for base in [false, true] {
        let a = d.wt_agg.get_mut(&id).unwrap();
        if base {
            a.base_tip = "new base".into();
        } else {
            a.tip = "new tip".into();
        }
        assert_ne!(d.merge_by(id).why, detail);
        let a = d.wt_agg.get_mut(&id).unwrap();
        a.tip = "tip".into();
        a.base_tip = "base".into();
    }
    d.board.ticket_mut(id).unwrap().manual_merge = true;
    assert_eq!(d.merge_by(id).by, "crown");
    assert_ne!(d.merge_by(id).why, detail);
    d.board.ticket_mut(id).unwrap().manual_merge = false;
    d.board.sessions[0].state = SessionState::Running;
    assert_eq!(d.merge_by(id).by, "train");
    assert_ne!(d.merge_by(id).why, detail);
    d.board.sessions[0].state = SessionState::Idle { stop_reason: StopReason::EndTurn };
    d.train.disarm();
    assert_eq!(d.merge_by(id).by, "crown");
    assert_ne!(d.merge_by(id).why, detail);
    d.train.arm(&client, false);
    d.wt_agg.get_mut(&id).unwrap().merged = true;
    assert_eq!(d.merge_by(id).by, "nobody");
    assert_ne!(d.merge_by(id).why, detail);
    d.wt_agg.get_mut(&id).unwrap().merged = false;
    assert_eq!(d.merge_by(id).why, detail);
    d.train.forget_refusals();
    assert_ne!(d.merge_by(id).why, detail, "a changed checkout clears its reason");
    drop(d);
    std::fs::remove_dir_all(dir).unwrap();
}

/// T-1246: the train's hold for a rebase turn lasts until the look at what
/// that turn left has landed. The ask settles at the turn's end, and the
/// flags on hand are from before it; a pass on them would take the next
/// branch over the one that had just rebased. Here the flags read ready,
/// so only the hold stands between the pass and a merge it would try.
#[test]
fn the_pass_waits_for_the_look_at_a_branch_just_off_its_rebase_turn() {
    let dir = std::env::temp_dir().join(format!("msmn-t1246-{}", std::process::id()));
    let (mut d, _, _rx) = queued_person_push_tests::daemon(&dir);
    let id = d.board.sessions[0].ticket;
    d.board.sessions[0].confidence = Confidence::High;
    d.board.merge_into = MergeInto::Main;
    d.board.tickets.push(queued_person_push_tests::worker_ticket(id, "REVIEW", "0"));
    d.base_branch = Some("main".into());
    d.worktrees.insert(
        id,
        Binding::new(
            dir.join("worker"),
            "msmn/worker".into(),
            "base".into(),
            "tip".into(),
            BindingStatus::Attached,
        ),
    );
    d.wt_agg.insert(
        id,
        worktree::Aggregate {
            ahead: 1,
            tip: "tip".into(),
            base_tip: "base".into(),
            ..Default::default()
        },
    );
    let (socket, _peer) = UnixStream::pair().unwrap();
    let client = Arc::new(Mutex::new(socket));
    d.train.arm(&client, false);
    assert_eq!(d.train_plan().merge, vec![id], "ready, by the flags on hand");

    // Asked at this base tip, and the turn the ask began has ended.
    d.train.record_ask(id, "base".into(), false, 1, false, Instant::now());
    d.train.settle(id);
    assert!(!d.rebase_look_out(), "no look is out");
    let need = d.wt_seq.wrapping_add(1);
    d.look_after_turn(id);
    assert!(d.rebase_look_out(), "the turn's look is out");
    assert!(!d.train_pass(), "the pass waits for it");
    assert!(d.train.refusal(id, "tip", "base").is_none(), "and tried nothing");

    // An ask at a base that has moved since is no rebase turn to wait on.
    d.wt_agg.get_mut(&id).unwrap().base_tip = "moved".into();
    assert!(!d.rebase_look_out());
    d.wt_agg.get_mut(&id).unwrap().base_tip = "base".into();

    // The look lands: the pass goes on, to a merge this checkout refuses.
    d.wt_fresh.insert(id, need);
    assert!(!d.rebase_look_out());
    assert!(d.train_pass(), "the pass acts once the look is in");
    drop(d);
    let _ = std::fs::remove_dir_all(dir);
}

/// Exercise the public writer commands against one disposable Git target. A held
/// receipt is released explicitly, independently of the other sender's reply.
mod merge_delivery {
    use super::*;
    use mesimon_core::command::MergeRequest;
    use mesimon_core::prompts::AgentPrompt;
    use queued_person_push_tests::{daemon, worker_ticket};

    #[derive(Debug, Copy, Clone, PartialEq)]
    enum Input {
        Hooks,
        Agy,
        Mod,
        Codex,
    }
    use Input::*;

    struct Fixture {
        d: Daemon,
        _dir: tempfile::TempDir,
        _arm: Option<Arc<Mutex<UnixStream>>>,
        id: ulid::Ulid,
        worker: uuid::Uuid,
        crown: uuid::Uuid,
        input: Input,
        frames: Vec<String>,
        base: String,
        tip: String,
    }

    impl Fixture {
        fn new(input: Input, train: bool) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, sid, _rx) = daemon(dir.path());
            let repo = d.paths.repo_root.clone();
            crate::testrepo::init(&repo, "a", "initial");
            let base = worktree::branch_tip(&repo, "main");
            crate::testrepo::run(&repo, &["checkout", "-qb", "topic"]);
            crate::testrepo::commit(&repo, "b", "delivered", "deliver");
            let tip = worktree::branch_tip(&repo, "topic");
            crate::testrepo::run(&repo, &["checkout", "-q", "main"]);
            let owner = ulid::Ulid::new();
            let seat = &mut d.board.sessions[0];
            let (id, worker) = (seat.ticket, seat.id);
            seat.confidence = Confidence::High;
            seat.started_by = Some(owner);
            seat.observation_hold = false;
            let mut crown_seat = seat.clone();
            crown_seat.id = uuid::Uuid::new_v4();
            crown_seat.ticket = owner;
            let crown = crown_seat.id;
            match input {
                Hooks => {
                    d.backend
                        .spawn(
                            &sid,
                            &repo,
                            &["/bin/sh".into(), "-c".into(), "exec cat > received".into()],
                        )
                        .unwrap();
                }
                Agy => {
                    seat.kind = SessionKind::Agy;
                    let shell = r#"printf '────────────────────\n> \n────────────────────\n? for shortcuts\033[2;3H'; exec cat > received"#;
                    d.backend
                        .spawn(&sid, &repo, &["/bin/sh".into(), "-c".into(), shell.into()])
                        .unwrap();
                }
                Mod => {
                    seat.road = Road::Mod;
                    seat.pane_key = Some("100:%1".into());
                    d.mod_next(worker, None, Some("100:%1".into()), vec!["submit".into()]);
                }
                Codex => seat.kind = SessionKind::Codex,
            }
            d.board.sessions.push(crown_seat);
            let mut card = worker_ticket(owner, "IN PROGRESS", "b");
            card.short_key = "T-2".into();
            d.board.tickets.extend([card, worker_ticket(id, "REVIEW", "a")]);
            d.board.crown = Some(owner);
            d.board.merge_into = MergeInto::Main;
            d.base_branch = Some("main".into());
            d.board.prompts.set(AgentPrompt::Merged, Some("M receipt".into()));
            d.worktrees.insert(
                id,
                Binding::new(
                    dir.path().join("worker"),
                    "topic".into(),
                    base.clone(),
                    tip.clone(),
                    BindingStatus::Attached,
                ),
            );
            d.wt_agg.insert(
                id,
                worktree::Aggregate {
                    ahead: 1,
                    tip: tip.clone(),
                    base_tip: base.clone(),
                    ..Default::default()
                },
            );
            d.queued.clear();
            let arm = train.then(|| {
                let (socket, _peer) = UnixStream::pair().unwrap();
                let client = Arc::new(Mutex::new(socket));
                d.train.arm(&client, true);
                client
            });
            Self {
                d,
                _dir: dir,
                _arm: arm,
                id,
                worker,
                crown,
                input,
                frames: Vec::new(),
                base,
                tip,
            }
        }

        fn direct(&mut self, ask: bool) -> Response {
            if ask {
                let seen = Some(self.d.seen_token(self.id));
                self.d.handle_agent(
                    self.crown,
                    Command::AgentAskTicket {
                        key: "T-1".into(),
                        text: "A receipt".into(),
                        seen,
                        plan: false,
                        deliver: Deliver::Now,
                        expect_secs: Some(60),
                    },
                )
            } else {
                self.d.prompt_session(
                    SeatKey::primary(self.id),
                    "P receipt".into(),
                    false,
                    false,
                    false,
                    false,
                    None,
                )
            }
        }

        fn merge(&mut self, ask: bool, busy: bool) {
            let waiting = "a prompt is being delivered — the merge can run when input is free";
            if self._arm.is_some() {
                assert_eq!(self.d.train_pass(), !busy, "train action");
                self.d.merge_to_end(Response::Ok);
                assert!(self.d.train.refusal(self.id, &self.tip, &self.base).is_none());
            } else if ask {
                let r = self.d.handle_agent(
                    self.crown,
                    Command::AgentMergeTicket {
                        key: "T-1".into(),
                        seen: Some(self.d.seen_token(self.id)),
                    },
                );
                let r = self.d.merge_to_end(r);
                if busy {
                    assert!(
                        matches!(&r, Response::Err { message } if message == &format!("T-1: {waiting}")),
                        "{r:?}"
                    );
                } else {
                    assert!(
                        matches!(&r, Response::AgentMerged { notice, .. } if notice == "sent"),
                        "{r:?}"
                    );
                }
            } else {
                let r = self.d.hand_merge(self.id);
                let r = self.d.merge_to_end(r);
                if busy {
                    assert!(
                        matches!(&r, Response::Merge { outcome: MergeOutcome::Refused, detail, notified: false } if detail == waiting),
                        "{r:?}"
                    );
                } else {
                    assert!(
                        matches!(
                            r,
                            Response::Merge { outcome: MergeOutcome::Merged, notified: true, .. }
                        ),
                        "{r:?}"
                    );
                }
            }
            assert_eq!(
                worktree::branch_tip(&self.d.paths.repo_root, "main"),
                if busy { &self.base } else { &self.tip }.as_str()
            );
        }

        fn take_frame(&mut self) {
            if self.input == Mod {
                let frame = self.d.owed[&self.worker].frame.clone().unwrap();
                let pane = self.d.board.session(self.worker).unwrap().pane_key.clone();
                let next = self.d.mod_next(
                    self.worker,
                    None,
                    pane.clone(),
                    vec!["submit".into(), "fill".into()],
                );
                let Response::ModFrames { frames } = next else {
                    panic!("expected frame: {next:?}")
                };
                assert_eq!(frames.len(), 1);
                assert_eq!(frames[0]["id"], frame);
                self.frames.push(frames[0]["text"].as_str().unwrap().to_owned());
                self.d.mod_next(
                    self.worker,
                    Some(frame),
                    pane,
                    vec!["submit".into(), "fill".into()],
                );
                assert!(self.d.owed[&self.worker].taken);
            }
        }

        fn receipt(&mut self, words: &str) {
            // Codex has a bound dispatch acknowledgment instead of a text hook.
            if self.input == Codex {
                let o = self.d.owed.get_mut(&self.worker).unwrap();
                assert_eq!(o.parked.take().unwrap().text, words);
                o.sent_at = Some(now_ms());
                self.d.board.sessions[0].observation_hold = false;
            }
            if self.input == Mod {
                let o = &self.d.owed[&self.worker];
                assert_eq!(o.sent.as_ref().unwrap().text, words);
                self.d.on_mod_submit(
                    self.worker,
                    &HookFrame {
                        session: self.worker.to_string(),
                        pane: self.d.board.sessions[0].pane_key.clone(),
                        road: Road::Mod,
                        event: "ModSubmit".into(),
                        reason: o.frame.clone(),
                        payload: serde_json::json!({"outcome": "entered"}),
                    },
                );
            }
            self.d.settle_prompt(
                self.worker,
                (self.input != Codex).then_some(words),
                words == "M receipt",
            );
            assert!(!self.d.owed.contains_key(&self.worker), "{words}");
        }

        fn rows(&mut self, word: &str) -> usize {
            self.d.feed.flush().unwrap();
            std::fs::read_to_string(self.d.paths.activity_log())
                .unwrap()
                .lines()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                .filter(|r| r["cmd"] == word)
                .count()
        }
    }

    fn orders(input: Input, ask: bool, notice_first: bool, train: bool) {
        let mut f = Fixture::new(input, train);
        let words = if ask { "A receipt" } else { "P receipt" };
        let landed = if train { "merge_train_notice_landed" } else { "merge_notice_landed" };
        let direct = if ask { "queued_ask_delivered" } else { "prompt_submitted" };
        if notice_first {
            f.merge(ask, false);
            f.take_frame();
            let delivery = f.d.owed[&f.worker].receipt_id;
            let r = f.direct(ask);
            assert!(matches!(&r, Response::Err { message } if message == PROMPT_WAITING), "{r:?}");
            assert!(f.d.queued.is_empty() && f.d.crown_asks.is_empty());
            assert_eq!(f.rows("ask_agent"), 0);
            assert_eq!(f.rows(landed), 0);
            assert_eq!(f.d.owed[&f.worker].receipt_id, delivery);
            f.receipt("M receipt");
            assert_eq!((f.rows(landed), f.rows(direct)), (1, 0));
            assert!(f.d.notice_turns.contains(&f.worker));
            if input != Codex {
                f.d.board.sessions[0].state = SessionState::Running;
            }
            let r = f.direct(ask);
            assert!(!matches!(r, Response::Err { .. }), "{r:?}");
            f.take_frame();
            f.receipt(words);
        } else {
            let r = f.direct(ask);
            assert!(!matches!(r, Response::Err { .. }), "{r:?}");
            f.take_frame();
            let delivery = f.d.owed[&f.worker].receipt_id;
            f.merge(ask, true);
            assert_eq!(f.d.owed[&f.worker].receipt_id, delivery);
            assert_eq!((f.rows(landed), f.rows(direct)), (0, 0));
            f.receipt(words);
            assert_eq!((f.rows(landed), f.rows(direct)), (0, 1));
            if ask {
                assert_eq!(f.d.crown_asks[SeatKey::primary(f.id)][0].stage.word(), "handed");
            }
            assert!(!f.d.notice_turns.contains(&f.worker));
            f.merge(ask, false);
            f.take_frame();
            f.receipt("M receipt");
        }
        assert_eq!((f.rows(landed), f.rows(direct)), (1, 1));
        assert_eq!(f.rows("crown_wake_unconfirmed"), 0);
        if ask {
            assert_eq!(f.d.crown_asks[SeatKey::primary(f.id)].len(), 1);
            assert_eq!(f.d.crown_asks[SeatKey::primary(f.id)][0].stage.word(), "handed");
            f.d.turn_ended(SeatKey::primary(f.id), true);
            assert_eq!(f.d.crown_asks[SeatKey::primary(f.id)][0].stage.word(), "taken");
        }
        if input == Mod {
            let expected = if notice_first { ["M receipt", words] } else { [words, "M receipt"] };
            assert_eq!(f.frames, expected);
        }
        if input == Hooks {
            let expected = if notice_first {
                format!("M receipt\n{words}\n")
            } else {
                format!("{words}\nM receipt\n")
            };
            let path = f.d.paths.repo_root.join("received");
            assert_eq!(std::fs::read_to_string(path).unwrap(), expected);
        }
    }

    macro_rules! order {
        ($name:ident, $input:ident, $ask:expr, $first:expr, $train:expr) => {
            #[test]
            fn $name() {
                orders($input, $ask, $first, $train);
            }
        };
    }
    order!(am_hooks, Hooks, true, false, false);
    order!(ma_hooks, Hooks, true, true, false);
    order!(pm_hooks, Hooks, false, false, false);
    order!(mp_hooks, Hooks, false, true, false);
    order!(am_mod, Mod, true, false, false);
    order!(ma_mod, Mod, true, true, false);
    order!(pm_mod, Mod, false, false, false);
    order!(mp_mod, Mod, false, true, false);
    order!(am_codex, Codex, true, false, false);
    order!(ma_codex, Codex, true, true, false);
    order!(pm_codex, Codex, false, false, false);
    order!(mp_codex, Codex, false, true, false);
    order!(train_am, Mod, true, false, true);
    order!(train_ma, Mod, true, true, true);
    order!(train_pm, Mod, false, false, true);
    order!(train_mp, Mod, false, true, true);

    /// T-2032: a person's reply on its way to a helper holds the merge as one
    /// to the primary does, from the paste to the end of the turn it starts.
    #[test]
    fn a_reply_in_flight_to_a_helper_holds_the_merge() {
        use mesimon_core::train::Seat;
        // The person's `m`, the crown's merge, the train.
        for (ask, train) in [(false, false), (true, false), (false, true)] {
            let mut f = Fixture::new(Hooks, train);
            let id = uuid::Uuid::from_u128(0x2032);
            let mut rec = f.d.board.session(f.worker).unwrap().clone();
            (rec.id, rec.role) = (id, Some("Review".into()));
            (rec.pane_key, rec.claude_session_id) = (Some("100:%9".into()), Some(id));
            let (helper, to) = (rec.seat_key(), rec.prompt_recipient().unwrap());
            f.d.board.sessions.push(rec);
            assert_eq!(f.d.train_seat(f.id), Seat::Idle, "a helper at rest holds nothing");

            let sent = f.d.prompt_asking_session(f.id, &to, "that one");
            assert!(matches!(sent, Response::Ok), "{sent:?}");
            let receipt = f.d.owed[&id].receipt_id;
            assert!(
                f.d.owed_on(helper) && !f.d.owed_on(SeatKey::primary(f.id)),
                "the helper's words alone"
            );
            assert_eq!(f.d.train_seat(f.id), Seat::Busy);
            f.merge(ask, true);

            // Pasted, and not yet the helper's.
            let job = steer::Attempt::for_test(id, receipt);
            f.d.asker_replied(job, helper, (to, "100:%9".into()), Ok(()));
            assert!(f.d.owed[&id].sent_at.is_some());
            assert_eq!(f.d.train_seat(f.id), Seat::Busy);
            f.merge(ask, true);

            // The helper has the words, and its turn holds the ticket.
            f.d.settle_prompt(id, Some("that one"), false);
            assert!(!f.d.owed.contains_key(&id));
            let state = |f: &mut Fixture, state| {
                f.d.board.sessions.iter_mut().find(|s| s.id == id).unwrap().state = state;
            };
            state(&mut f, SessionState::Running);
            assert_eq!(f.d.train_seat(f.id), Seat::Busy);
            state(&mut f, SessionState::Idle { stop_reason: StopReason::EndTurn });
            assert_eq!(f.d.train_seat(f.id), Seat::Idle);
            f.merge(ask, false);
        }
    }

    /// T-2032: words on their way hold the ticket whoever they are for, and
    /// only its own agent's turn is one whose end moves the card.
    #[test]
    fn a_reply_in_flight_predicts_a_merge_for_the_primary_alone() {
        use mesimon_core::train::{Lane, Plan, Seat};
        for to_helper in [false, true] {
            let mut f = Fixture::new(Hooks, true);
            f.d.board.ticket_mut(f.id).unwrap().column = "IN PROGRESS".into();
            let primary = f.d.board.sessions.iter_mut().find(|s| s.id == f.worker).unwrap();
            (primary.pane_key, primary.claude_session_id) = (Some("100:%1".into()), Some(f.worker));
            let mut rec = primary.clone();
            let id = uuid::Uuid::from_u128(0x2032);
            (rec.id, rec.role) = (id, Some("Review".into()));
            (rec.pane_key, rec.claude_session_id) = (Some("100:%9".into()), Some(id));
            f.d.board.sessions.push(rec);
            assert_eq!(f.d.train_plan(), Plan::default(), "both at rest");

            let asked = if to_helper { id } else { f.worker };
            let to = f.d.board.session(asked).unwrap().prompt_recipient().unwrap();
            let sent = f.d.prompt_asking_session(f.id, &to, "that one");
            assert!(matches!(sent, Response::Ok), "{sent:?}");
            assert_eq!(f.d.train_seat(f.id), Seat::Busy, "helper {to_helper}");
            let after_turn = if to_helper { vec![] } else { vec![(f.id, Lane::Merge)] };
            assert_eq!(f.d.train_plan(), Plan { after_turn, ..Plan::default() });
        }
    }

    #[test]
    fn other_hook_cannot_take_the_notice() {
        let mut f = Fixture::new(Hooks, false);
        f.d.board.prompts.set(AgentPrompt::Merged, Some("line one\nline two".into()));
        f.merge(false, false);
        f.d.settle_owed(now_ms() + INFLIGHT_MS + 1);
        f.d.ack_owed(f.worker, Some("from the pane"));
        assert!(f.d.owed.contains_key(&f.worker));
        assert_eq!(f.rows("merge_notice_landed"), 0);
        f.d.ack_owed(f.worker, Some("<pasted_content>\nline one\nline two\n</pasted_content>"));
        assert_eq!(f.rows("merge_notice_landed"), 1);
    }

    #[test]
    fn agy_queued_notice_waits_for_its_own_first_invocation() {
        let mut f = Fixture::new(Hooks, false);
        f.merge(false, false);
        let r = &mut f.d.board.sessions[0];
        r.kind = SessionKind::Agy;
        r.pane_key = Some("100:%1".into());
        r.agy_conversation_id = Some("original".into());
        f.d.owed.get_mut(&f.worker).unwrap().agy_entered_during_turn(false);
        for (iteration, words, landed) in
            [(1, "M receipt", 0), (0, "personal prompt", 0), (0, "M receipt", 1)]
        {
            f.d.on_hook(HookFrame {
                session: f.worker.to_string(), road: Road::Hooks, event: crate::agents::agy::PRE_INVOCATION.into(),
                pane: Some("100:%1".into()), reason: None,
                payload: serde_json::json!({"conversationId":"original", "invocationNum":iteration, "lastUserInput":words}),
            });
            assert_eq!(f.rows("merge_notice_landed"), landed);
            assert_eq!(f.d.owed.contains_key(&f.worker), landed == 0);
        }
    }

    fn manual_notice_fill(f: &mut Fixture) -> HookFrame {
        let sid = f.d.board.sessions[0].sid16();
        f.d.backend.spawn(&sid, &f.d.paths.repo_root, &["/bin/cat".into()]).unwrap();
        // A manual notice may steer a running worker after the person's merge.
        f.d.board.sessions[0].state = SessionState::Running;
        let pane = f.d.board.sessions[0].pane_key.clone();
        f.d.mod_next(f.worker, None, pane.clone(), vec!["submit".into(), "fill".into()]);
        let r =
            f.d.merge_to_agent(f.id, MergeRequest::MergedNotice, &Principal::Local, Ack::PROMPT);
        assert!(matches!(r, Response::Ok), "{r:?}");
        let frame = f.d.owed[&f.worker].frame.clone().unwrap();
        assert!(f.d.owed[&f.worker].fill == Some(FillKey::Enter));
        f.take_frame();
        HookFrame {
            session: f.worker.to_string(),
            pane,
            road: Road::Mod,
            event: "ModFill".into(),
            reason: Some(frame),
            payload: serde_json::json!({"outcome": "filled"}),
        }
    }

    #[test]
    fn notice_release_when_dialog_withholds_fill_enter() {
        let mut f = Fixture::new(Mod, false);
        f.d.board.sessions[0].started_by = None;
        let report = manual_notice_fill(&mut f);
        f.d.board.sessions[0].state = SessionState::RequiresAction { reason: Reason::Permission };
        f.d.on_mod_fill(f.worker, &report);
        assert_eq!(f.rows("prompt_enter_failed"), 1);
        assert_eq!(f.rows("prompt_sent_by_mod_fill"), 0);
        assert!(!f.d.owed_on(SeatKey::primary(f.id)), "a withheld Enter must release the input");
        f.d.on_mod_fill(f.worker, &report);
        assert_eq!(f.rows("prompt_sent_by_mod_fill"), 0);
        assert!(!f.d.notice_turns.contains(&f.worker));
    }

    #[test]
    fn notice_release_at_absolute_receipt_deadline() {
        let mut f = Fixture::new(Hooks, false);
        f.merge(false, false);
        let sent = f.d.owed[&f.worker].sent_at.unwrap();
        f.d.settle_owed(sent + INFLIGHT_MS + 1);
        let deadline = f.d.board.sessions[0].board_prompts.last().unwrap().expires;
        f.d.settle_owed(deadline);
        assert!(!f.d.owed_on(SeatKey::primary(f.id)));
        assert_eq!(f.rows("merge_notice_landed"), 0);
    }

    fn park_sent_notice(input: Input) {
        let mut f = Fixture::new(input, false);
        f.merge(true, false);
        assert!(f.d.owed[&f.worker].sent_at.is_some());
        f.d.sleep_one(f.worker, false, Park::Deliberate).unwrap();
        assert_eq!(f.d.board.sessions[0].state, SessionState::Sleeping);
        assert!(!f.d.owed_on(SeatKey::primary(f.id)), "the old pane still reserves the ticket");
        assert!(!f.d.board.sessions[0].pending_submit);
        assert_eq!(f.rows("merge_notice_landed"), 0);
    }

    #[test]
    fn notice_release_on_claude_park() {
        park_sent_notice(Hooks);
    }

    #[test]
    fn notice_release_on_agy_park() {
        park_sent_notice(Agy);
    }

    fn drawn(f: &Fixture) -> mesimon_backend_tmux::InputScreen {
        let sid = f.d.board.session(f.worker).unwrap().sid16();
        f.d.backend.capture_input_screen(&sid).unwrap()
    }

    /// The sampler has read the pane as it stands.
    fn sample(f: &mut Fixture) {
        let sid = f.d.board.session(f.worker).unwrap().sid16();
        let (at, screen) = (now_ms(), drawn(f));
        f.d.screens.insert(sid, (at, screen));
        f.d.attached_at = at;
    }

    /// A merged notice parked on a Codex pane with no bound sender, its box
    /// drawn and empty.
    fn parked_codex_notice() -> Fixture {
        let mut f = Fixture::new(Codex, false);
        let repo = f.d.paths.repo_root.clone();
        let sid = f.d.board.session(f.worker).unwrap().sid16();
        let script = r"printf '\033[2J\033[H› '; exec cat > received";
        let pane = f.d.backend.spawn(&sid, &repo, &["/bin/sh".into(), "-c".into(), script.into()]);
        f.d.board.sessions[0].pane_key = Some(pane.unwrap());
        let until = Instant::now() + Duration::from_secs(10);
        while !crate::agents::codex::input_ready(&drawn(&f)) {
            assert!(Instant::now() < until, "{:?}", drawn(&f));
            std::thread::sleep(Duration::from_millis(50));
        }
        f.merge(false, false);
        assert!(f.d.owed[&f.worker].parked.is_some() && f.d.merges.take_notices().is_empty());
        f.d.codex_ready.insert(f.worker);
        sample(&mut f);
        f
    }

    /// The last `/plan` of a planned launch was never seen to take: the
    /// notice parked behind it is its worker's all the same, entered, and
    /// owed until its turn.
    #[test]
    fn a_codex_notice_outlives_a_plan_mode_that_never_came() {
        let mut f = parked_codex_notice();
        f.d.board.sessions[0].codex_plan_owed = true;
        let spent = PlanTyped { enter_at: None, due: 0, tries: PLAN_TRIES };
        f.d.codex_plan_typed.insert(f.worker, spent);
        f.d.drive_codex_inputs(now_ms());
        assert_eq!(f.rows("codex_plan_unconfirmed"), 1);
        std::thread::sleep(Duration::from_millis(200));
        assert!(!crate::agents::codex::composer_holds_text(&drawn(&f)), "no key on this turn");
        assert!(f.d.notice_typing(f.worker) && f.d.owed[&f.worker].parked.is_some());
        assert!(f.d.board.session(f.worker).unwrap().pending_submit);
        f.d.type_notices();
        assert!(!f.d.notice_typing(f.worker));
        assert!(f.d.owed[&f.worker].notice, "owed until its turn");
        assert!(f.d.board.session(f.worker).unwrap().codex_submit_sent);
        std::thread::sleep(Duration::from_millis(200));
        let received = f.d.paths.repo_root.join("received");
        assert_eq!(std::fs::read_to_string(received).unwrap(), "M receipt\n");
        let _ = f.d.backend.kill_server();
    }

    /// A Codex pane with no bound sender: the writer's turn that finds its
    /// box ready asks tmux nothing, and the paste and its Enter are a
    /// worker's, each let go on a reading of the box.
    #[test]
    fn a_codex_notice_is_typed_off_the_writer() {
        let mut f = parked_codex_notice();
        let repo = f.d.paths.repo_root.clone();
        let sid = f.d.board.session(f.worker).unwrap().sid16();

        f.d.drive_codex_inputs(now_ms());
        assert!(f.d.notice_typing(f.worker) && f.d.owed[&f.worker].parked.is_some());
        assert!(!crate::agents::codex::composer_holds_text(&drawn(&f)), "no key on this turn");
        let kill = Envelope {
            principal: Principal::Local,
            command: Command::KillSession { id: f.worker },
        };
        assert!(f.d.waits_for_merge(&kill));
        // Nor on the next, while the worker has it.
        f.d.drive_codex_inputs(now_ms());
        let jobs = f.d.merges.take_notices();
        assert_eq!(jobs.len(), 1);
        // A box that filled since the sample takes nothing, and the words wait.
        f.d.backend.send_text(&sid, "draft").unwrap();
        for job in jobs {
            let (id, receipt) = job.names();
            assert!(job.run(|read| f.d.notice_seen(id, receipt, read)).is_none());
        }
        assert!(f.d.owed[&f.worker].parked.is_some() && !f.d.notice_typing(f.worker));
        f.d.backend.press_key(&sid, "C-u").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        sample(&mut f);
        f.d.drive_codex_inputs(now_ms());
        f.d.type_notices();
        assert!(!f.d.notice_typing(f.worker) && !f.d.waits_for_merge(&kill));
        let rec = f.d.board.session(f.worker).unwrap();
        assert!(rec.codex_submit_sent && rec.observation_hold, "its turn is awaited");
        assert!(!f.d.codex_input_due.contains_key(&f.worker));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(std::fs::read_to_string(repo.join("received")).unwrap(), "M receipt\n");
        let _ = f.d.backend.kill_server();
    }

    #[test]
    fn notice_release_prevents_column_tier_relaunch() {
        let mut f = Fixture::new(Hooks, false);
        f.merge(false, false);
        f.d.board.sessions[0].tier_owed = true;
        assert!(f.d.relaunches(f.worker, false));
        let column = f.d.board.ticket(f.id).unwrap().column.clone();
        let receipt = f.d.owed[&f.worker].receipt_id;
        let r = f.d.prompt_column(&column, "column".into(), false, false, Default::default());
        assert!(matches!(r, Response::Asked { failed: 1, .. }), "{r:?}");
        assert_eq!(f.d.owed[&f.worker].receipt_id, receipt);
        assert!(f.d.board.session(f.worker).unwrap().tier_owed);
    }

    #[test]
    fn notice_release_cancels_an_unwritten_steer_when_the_person_goes_first() {
        let mut f = Fixture::new(Codex, false);
        f.merge(false, false);
        let o = f.d.owed.get_mut(&f.worker).unwrap();
        o.steer = Some(1);
        o.sent = o.parked.take();
        f.d.settle_prompt_attributed(f.worker, None, false, true);
        assert_eq!(f.rows("prompt_not_sent"), 1);
        assert!(!f.d.owed_on(SeatKey::primary(f.id)));
        assert_eq!(f.rows("merge_notice_landed"), 0);
    }

    #[test]
    fn post_fill_held_ask_and_manual_notice_wait() {
        let mut f = Fixture::new(Mod, false);
        let report = manual_notice_fill(&mut f);
        f.d.on_mod_fill(f.worker, &report);
        assert!(f.d.owed[&f.worker].filled);
        assert!(!f.d.mod_words_owed(f.worker));
        let queue = |d: &mut Daemon, deliver| {
            d.handle_agent(
                f.crown,
                Command::AgentAskTicket {
                    key: "T-1".into(),
                    seen: Some(d.seen_token(f.id)),
                    text: "queued first".into(),
                    plan: false,
                    deliver,
                    expect_secs: None,
                },
            )
        };
        assert!(matches!(queue(&mut f.d, Deliver::Idle), Response::AgentAsked { .. }));
        let original = f.d.crown_asks[SeatKey::primary(f.id)][0].id;
        let r = f.d.dispatch_queued_ask(SeatKey::primary(f.id), None);
        assert!(
            matches!(&r, Response::Err { message } if message.ends_with(" ∙ the words stay queued")),
            "{r:?}"
        );
        assert!(matches!(queue(&mut f.d, Deliver::Immediately), Response::Err { .. }));
        assert!(matches!(f.direct(true), Response::Err { .. }));
        assert!(matches!(f.direct(false), Response::Err { .. }));
        assert_eq!(f.d.queued[0].text, "queued first");
        assert_eq!(f.d.crown_asks[SeatKey::primary(f.id)].len(), 1);
        assert_eq!(f.d.crown_asks[SeatKey::primary(f.id)][0].id, original);
        assert!(f.d.crown_expects.is_empty());
        for req in [MergeRequest::MergedNotice, MergeRequest::Rebase] {
            assert!(matches!(
                f.d.merge_to_agent(f.id, req, &Principal::Local, Ack::PROMPT),
                Response::Err { .. }
            ));
        }
    }
}
