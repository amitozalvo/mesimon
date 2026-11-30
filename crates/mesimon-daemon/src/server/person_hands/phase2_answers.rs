//! Typed input at the actual writer. A phase-1 decoder silently loses the ask payload.
use super::*;

fn call(d: &mut Daemon, principal: Principal, wire: Value) -> Value {
    let (stream, _peer) = UnixStream::pair().unwrap();
    let command = serde_json::from_value(wire.clone()).unwrap_or_else(|e| panic!("{wire}: {e}"));
    serde_json::to_value(d.handle(Envelope { principal, command }, &Arc::new(Mutex::new(stream))))
        .unwrap()
}

fn raise(d: &mut Daemon, s: uuid::Uuid, reason: &str) -> Value {
    call(
        d,
        Principal::Agent { session: s },
        json!({"cmd":"agent_hand","operation":uuid::Uuid::new_v4(),
        "reason":reason,"ask":{"kind":"question","why":"The printer needs the value."}}),
    )
}

fn words(id: &Value, revision: u64, text: &str) -> Value {
    json!({"id":id,"revision":revision,"kind":"answer","text":text})
}

fn send(t: ulid::Ulid, answers: Value) -> Value {
    json!({"cmd":"send_hand_answers","ticket":t,"operation":uuid::Uuid::new_v4(),"answers":answers})
}
fn disk(d: &Daemon, t: ulid::Ulid) -> Value {
    serde_json::to_value(store::load(&d.paths).unwrap().board.ticket(t).unwrap()).unwrap()
}
fn failed(actual: Value, contains: &str) {
    assert_eq!(actual["resp"], "err", "{actual}");
    assert!(actual["message"].as_str().unwrap().to_lowercase().contains(contains), "{actual}");
}
fn row<'a>(ticket: &'a Value, id: &Value) -> &'a Value {
    ticket["open_hands"].as_array().unwrap().iter().find(|h| h["id"] == *id).expect("retained ask")
}

#[test]
fn one_serialized_winner_per_revision_and_one_saved_copy_even_on_operation_replay() {
    with_hand(|d, t, s| {
        let native = uuid::Uuid::new_v4();
        d.board.sessions[0].claude_session_id = Some(native);
        d.board.sessions[0].state = SessionState::Running;
        let id = raise(d, s, "Which stock?")["id"].clone();
        let answer = send(t, json!([words(&id, 1, "/hold; proof first")]));
        let winner = call(d, Principal::Local, answer.clone());
        assert_eq!(winner["status"], "queued", "{winner}");
        let saved = disk(d, t);
        let response = &row(&saved, &id)["responses"][0];
        assert_eq!(response["operation"], answer["operation"]);
        assert_eq!(response["text"], "/hold; proof first");
        assert_eq!(response["recipient"], json!({"session":s,"conversation":native}));
        assert_eq!(row(&saved, &id)["responses"].as_array().unwrap().len(), 1);
        let version = d.board_version;
        let mut conflict = answer.clone();
        conflict["answers"][0]["text"] = json!("Gloss");
        failed(call(d, Principal::Local, conflict.clone()), "operation");
        conflict["operation"] = json!(uuid::Uuid::new_v4());
        failed(call(d, Principal::Local, conflict), "revision");
        assert_eq!(call(d, Principal::Local, answer), winner);
        assert_eq!(disk(d, t), saved);
        assert_eq!(d.board_version, version);
    });
}

#[test]
fn edited_follow_up_words_are_saved_only_for_the_bound_revision_and_native_conversation() {
    with_hand(|d, t, s| {
        let original = uuid::Uuid::new_v4();
        d.board.sessions[0].claude_session_id = Some(original);
        let id = raise(d, s, "May I merge MR !42 at 71bc?")["id"].clone();
        let approved = "¿Which run?\n> Which release channel?\nUpdate this ask or withdraw it if resolved today.";
        let input = json!({"id":id,"revision":1,"kind":"clarify","text":approved});
        let before = disk(d, t);
        let mut stale = input.clone();
        stale["revision"] = json!(0);
        failed(call(d, Principal::Local, send(t, json!([stale]))), "revision");
        assert_eq!(disk(d, t), before);
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        failed(call(d, Principal::Local, send(t, json!([input]))), "unavailable");
        assert_eq!(disk(d, t), before);

        d.board.sessions[0].claude_session_id = Some(original);
        assert_eq!(call(d, Principal::Local, send(t, json!([input])))["status"], "queued");
        let saved = disk(d, t);
        let response = &row(&saved, &id)["responses"][0];
        assert_eq!(response["kind"], "clarify");
        assert_eq!(response["revision"], 1);
        assert_eq!(response["text"], approved);
        assert_eq!(response["recipient"], json!({"session":s,"conversation":original}));
    });
}

#[test]
fn failed_save_keeps_both_items_open_then_retry_saves_the_whole_fifo_batch() {
    with_hand(|d, t, s| {
        d.board.sessions[0].state = SessionState::Running;
        let a = raise(d, s, "Stock?")["id"].clone();
        let b = raise(d, s, "Ink?")["id"].clone();
        let before = disk(d, t);
        let answer = send(t, json!([words(&b, 1, "black"), words(&a, 1, "matte")]));
        let blocked = store::ticket_path(&d.paths, "T-1").with_extension("tmp");
        std::fs::create_dir(&blocked).unwrap();
        assert_eq!(call(d, Principal::Local, answer.clone())["resp"], "err");
        assert_eq!(serde_json::to_value(d.board.ticket(t).unwrap()).unwrap(), before);
        assert_eq!(disk(d, t), before);
        std::fs::remove_dir(&blocked).unwrap();
        let accepted = call(d, Principal::Local, answer.clone());
        assert_eq!(accepted["status"], "queued");
        let saved = disk(d, t);
        for (id, text) in [(a, "matte"), (b, "black")] {
            let responses = row(&saved, &id)["responses"].as_array().unwrap();
            assert_eq!(responses.len(), 1);
            assert_eq!(responses[0]["operation"], answer["operation"]);
            assert_eq!(responses[0]["text"], text);
        }
    });
}

#[test]
fn batch_rechecks_every_revision_and_original_recipient_before_writing_anything() {
    with_hand(|d, t, s| {
        let mut rec = d.board.sessions[0].clone();
        rec.id = uuid::Uuid::new_v4();
        rec.claude_session_id = Some(uuid::Uuid::new_v4());
        let other = rec.id;
        d.board.sessions.push(rec);
        let a = raise(d, s, "Stock?")["id"].clone();
        let b = raise(d, s, "Ink?")["id"].clone();
        let c = raise(d, other, "When?")["id"].clone();
        let before = disk(d, t);
        for (second, err) in
            [(words(&b, 9, "red"), "revision"), (words(&c, 1, "Friday"), "recipient")]
        {
            let batch = send(t, json!([words(&a, 1, "matte"), second]));
            failed(call(d, Principal::Local, batch), err);
            assert_eq!(disk(d, t), before);
        }
        let local = send(t, json!([words(&a, 1, "matte")]));
        assert_eq!(call(d, Principal::Agent { session: s }, local.clone())["resp"], "err");
        let wrong = call(
            d,
            Principal::Agent { session: other },
            json!({"cmd":"agent_hand","id":a,
            "reason":"New stock?","revision":1,"operation":uuid::Uuid::new_v4(),
            "ask":{"kind":"question","why":"Paper changed."}}),
        );
        assert_eq!(wrong["resp"], "err");
        assert_eq!(disk(d, t), before);
        // Same session UUID and pane, but a different native conversation.
        d.board.sessions.iter_mut().find(|rec| rec.id == s).unwrap().claude_session_id =
            Some(uuid::Uuid::new_v4());
        failed(call(d, Principal::Local, local), "unavailable");
        assert_eq!(disk(d, t), before);
    });
}

#[test]
fn an_old_local_lower_can_still_lower_ordinary_hands_and_never_acknowledges_typed_ids() {
    with_hand(|d, t, s| {
        let id = raise(d, s, "Stock?")["id"].clone();
        let path = store::ticket_path(&d.paths, "T-1");
        let before = std::fs::read(&path).unwrap();
        let departure = json!({"cmd":"lower_hand","id":t});
        call(d, Principal::Local, departure);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let lower = |id: Value| json!({"cmd":"lower_hand_by_id","ticket":t,"hand":id});
        assert_eq!(call(d, Principal::Local, lower(id.clone()))["resp"], "err");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(call(d, Principal::Local, lower(json!("legacy")))["resp"], "ok");
        let ticket: toml::Value = toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert!(
            ticket["schema_version"].as_integer().unwrap() > 8,
            "phase-1 writer would drop answers"
        );
        assert_eq!(disk(d, t)["open_hands"][0]["id"], id);
    });
}

#[test]
fn a_claim_routes_only_new_typed_questions_the_existing_person_decision_stays_with_its_asker() {
    for mode in [CrownMode::Autonomous, CrownMode::Supervised] {
        for claim in ["watch", "start", "hold", "unclaimed", "own"] {
            with_hand(|d, t, s| {
                let before = raise(d, s, "First?")["id"].clone();
                d.board.crown_mode = mode;
                let holder = if claim == "own" {
                    t
                } else {
                    let id = ulid::Ulid(2);
                    let mut ticket = worker_ticket(id, "TODO", "b");
                    ticket.short_key = "T-2".into();
                    d.board.tickets.push(ticket);
                    id
                };
                d.board.crown = Some(holder);
                match claim {
                    "watch" => {
                        d.crown_watched.insert(t);
                    }
                    "start" => d.board.sessions[0].started_by = Some(holder),
                    "hold" => {
                        d.crown_held.insert(t);
                    }
                    _ => {}
                }
                let r = raise(d, s, "Second?");
                let claimed = matches!(claim, "watch" | "start" | "hold");
                assert_eq!(
                    r["route"],
                    if claimed { "crown" } else { "person" },
                    "{mode:?}/{claim}: {r}"
                );
                let view = disk(d, t);
                assert_eq!(row(&view, &before)["reason"], "First?");
                assert_eq!(
                    view["open_hands"].as_array().unwrap().iter().any(|h| h["reason"] == "Second?"),
                    !claimed
                );
                assert_eq!(
                    d.crown_wakes
                        .iter()
                        .any(|w| w.worker == t && w.cause == crownwake::WakeCause::Raised),
                    claimed
                );
                let a = send(t, json!([words(&before, 1, "private")]));
                assert_eq!(call(d, Principal::Local, a)["status"], "queued");
                assert_eq!(
                    row(&disk(d, t), &before)["responses"][0]["recipient"]["session"],
                    json!(s)
                );
            });
        }
    }
}

#[test]
fn verified_dispatch_identity_outlives_enqueue_and_an_unrelated_native_turn_cannot_ack_it() {
    with_hand(|d, t, s| {
        let original = uuid::Uuid::new_v4();
        d.board.sessions[0].claude_session_id = Some(original);
        d.board.sessions[0].state = SessionState::Running;
        let id = raise(d, s, "What paper?")["id"].clone();
        let answer = send(t, json!([words(&id, 1, "recycled")]));
        assert_eq!(call(d, Principal::Local, answer)["status"], "queued");
        let mut other = d.board.sessions[0].clone();
        other.id = uuid::Uuid::new_v4();
        let id2 = other.id;
        d.board.sessions.push(other);
        d.on_hook(prompt_frame(id2, Road::Hooks, "recycled"));
        assert_eq!(row(&disk(d, t), &id)["status"], "queued");
        // The original seat returns with a different conversation. The other
        // seat still has the original conversation string: neither may receive it.
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        d.board.sessions[0].state = idle();
        d.drain_queue();
        d.on_tick();
        let saved = disk(d, t);
        let hand = row(&saved, &id);
        assert_eq!(hand["status"], "asker_unavailable");
        assert_eq!(hand["responses"][0]["text"], "recycled");
        assert_eq!(hand["responses"][0]["recipient"], json!({"session":s,"conversation":original}));
        assert_eq!(d.board.sessions.len(), 2);
        let read = call(
            d,
            Principal::Agent { session: s },
            json!({"cmd":"agent_get_ticket","full":false}),
        );
        assert!(
            !read.to_string().contains("recycled"),
            "a replacement conversation inherited the reply"
        );
    });
}

#[test]
fn notice_acknowledgement_closes_only_that_notice_locally() {
    with_hand(|d, t, s| {
        let h = call(
            d,
            Principal::Agent { session: s },
            json!({"cmd":"agent_hand","operation":uuid::Uuid::new_v4(),
            "reason":"The upload missed the cutoff.","ask":{"kind":"notice","why":"It will go tomorrow."}}),
        );
        let id = &h["id"];
        let ack =
            send(t, json!([{"id":id,"revision":1,"kind":"acknowledge","text":"Acknowledge"}]));
        let r = call(d, Principal::Local, ack);
        assert_eq!(r["status"], "acknowledged");
        let saved = disk(d, t);
        assert_eq!(saved["open_hands"].as_array().unwrap().len(), 1);
        assert_eq!(saved["open_hands"][0]["id"], "legacy");
        assert_eq!(saved["closed_hands"][0]["id"], *id);
        assert!(d.queued.is_empty());
        assert!(d.owed.is_empty());
    });
}

#[test]
fn a_release_permission_needs_the_specific_job_environment_and_full_commit() {
    with_hand(|d, t, s| {
        let target = json!({"forge":"gitlab","project":"shop/export","number":42,
            "head_oid":"71bc".repeat(10),"action":"release","run":73,"environment":"staging"});
        let question = "May I release the export to staging?";
        let permission = format!("Release {} to staging in job 73.", "71bc".repeat(10));
        let issue = |target: &Value| {
            json!({"cmd":"agent_hand","reason":question,"operation":uuid::Uuid::new_v4(),
            "ask":{"kind":"decision","why":"CI passed.","options":[permission,"Hold staging"],
                   "url":"https://git.example/shop/export/-/jobs/73","forge_target":target}})
        };
        for missing in ["project", "number", "head_oid", "run", "environment"] {
            let mut partial = target.clone();
            partial.as_object_mut().unwrap().remove(missing);
            let before = disk(d, t);
            assert_eq!(
                call(d, Principal::Agent { session: s }, issue(&partial))["resp"],
                "err",
                "missing {missing}"
            );
            assert_eq!(disk(d, t), before);
        }
        let opened = call(d, Principal::Agent { session: s }, issue(&target));
        assert_eq!(opened["status"], "opened");
        let saved = disk(d, t);
        assert_eq!(row(&saved, &opened["id"])["ask"]["forge_target"], target);
        let forged = send(t, json!([words(&opened["id"], 1, "Release to production instead.")]));
        assert_eq!(call(d, Principal::Local, forged)["resp"], "err");
        assert_eq!(disk(d, t), saved);
    });
}

#[test]
fn old_edits_and_replayed_withdrawals_cannot_reopen_a_resolved_decision() {
    with_hand(|d, t, s| {
        let id = raise(d, s, "Which stock?")["id"].clone();
        let update = |revision| {
            json!({"cmd":"agent_hand","id":id,"revision":revision,
            "operation":uuid::Uuid::new_v4(),"reason":"Which cover stock?",
            "ask":{"kind":"question","why":"The cover is printed separately."}})
        };
        let edited = call(d, Principal::Agent { session: s }, update(1));
        assert_eq!(edited["id"], id);
        assert_eq!(edited["revision"], 2);
        let saved = disk(d, t);
        failed(call(d, Principal::Agent { session: s }, update(1)), "revision");
        assert_eq!(disk(d, t), saved);
        let withdraw = json!({"cmd":"agent_lower_hand","id":id,"revision":2,"operation":uuid::Uuid::new_v4(),
            "reason":"The cover is now supplied by the printer."});
        let closed = call(d, Principal::Agent { session: s }, withdraw.clone());
        assert_eq!(closed["status"], "withdrawn");
        let saved = disk(d, t);
        assert_eq!(call(d, Principal::Agent { session: s }, withdraw), closed);
        assert_eq!(call(d, Principal::Agent { session: s }, update(2))["resp"], "err");
        assert_eq!(disk(d, t), saved);
    });
}
