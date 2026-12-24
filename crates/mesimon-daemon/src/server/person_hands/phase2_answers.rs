//! Typed input at the actual writer. A phase-1 decoder silently loses the ask payload.
use super::*;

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
        // A clarify carries the person's question alone; the daemon quotes the ask.
        let approved = "¿Which run?";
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
    for claim in ["watch", "start", "hold", "unclaimed", "own"] {
        with_hand(|d, t, s| {
            let before = raise(d, s, "First?")["id"].clone();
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
            assert_eq!(r["route"], if claimed { "crown" } else { "person" }, "{claim}: {r}");
            let view = disk(d, t);
            assert_eq!(row(&view, &before)["reason"], "First?");
            assert_eq!(
                view["open_hands"].as_array().unwrap().iter().any(|h| h["reason"] == "Second?"),
                !claimed
            );
            assert_eq!(
                d.crown_wakes
                    .iter()
                    .any(|w| w.worker == SeatKey::primary(t)
                        && w.cause == crownwake::WakeCause::Raised),
                claimed
            );
            let a = send(t, json!([words(&before, 1, "private")]));
            assert_eq!(call(d, Principal::Local, a)["status"], "queued");
            assert_eq!(row(&disk(d, t), &before)["responses"][0]["recipient"]["session"], json!(s));
        });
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

/// T-1606: a note rides a chosen option or a step report, and nothing else.
fn ask(d: &mut Daemon, s: uuid::Uuid, reason: &str, spec: Value) -> Value {
    let r = call(
        d,
        Principal::Agent { session: s },
        json!({"cmd":"agent_hand","operation":uuid::Uuid::new_v4(),"reason":reason,"ask":spec}),
    );
    assert_eq!(r["status"], "opened", "{r}");
    r["id"].clone()
}
fn noted(id: &Value, kind: &str, text: &str, note: &str) -> Value {
    json!({"id":id,"revision":1,"kind":kind,"text":text,"note":note})
}

#[test]
fn answer_note_limit_on_local_decisions_and_steps() {
    for note in ["a".repeat(2048), "ש".repeat(1024)] {
        with_hand(|d, t, s| {
            d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
            d.board.sessions[0].state = SessionState::Running;
            let choice = ask(
                d,
                s,
                "Stock?",
                json!({"kind":"decision","why":"Print.","options":["Matte","Gloss"]}),
            );
            let step = ask(d, s, "Check it.", json!({"kind":"step","why":"Print."}));
            for (id, kind, words) in [(&choice, "answer", "Matte"), (&step, "done", "I’ve done it")]
            {
                let request = |n: &str| send(t, json!([noted(id, kind, words, n)]));
                for bad in [format!("{note}x"), "a\u{2028}b".into(), "a\u{2029}b".into()] {
                    failed(call(d, Principal::Local, request(&bad)), "one readable line");
                }
                let r = call(d, Principal::Local, request(&note));
                assert_eq!(r["status"], "queued", "{r}");
                assert_eq!(row(&disk(d, t), id)["responses"][0]["note"], note);
            }
        });
    }
}

#[test]
fn a_note_is_taken_on_a_chosen_option_or_a_step_report_and_refused_elsewhere() {
    with_hand(|d, t, s| {
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        d.board.sessions[0].state = SessionState::Running;
        let decision = ask(
            d,
            s,
            "Which stock?",
            json!({"kind":"decision","why":"The proof prints Friday.","options":["Matte","Gloss"]}),
        );
        let step =
            ask(d, s, "Rotate the deploy key.", json!({"kind":"step","why":"CI is blocked."}));
        let question = ask(d, s, "How many copies?", json!({"kind":"question","why":"The quote."}));
        let notice = ask(d, s, "The upload is late.", json!({"kind":"notice","why":"Cutoff."}));
        let before = disk(d, t);
        for (refused, contains) in [
            (noted(&question, "answer", "Two", "Stapled."), "note"),
            (noted(&question, "clarify", "Which quote?", "Soon."), "note"),
            (noted(&notice, "acknowledge", "Acknowledge", "Seen."), "note"),
            (noted(&decision, "clarify", "Why Friday?", "Soon."), "note"),
            (noted(&decision, "answer", "Matte", "Two\nlines"), "one readable line"),
            (noted(&decision, "answer", "Matte", &"x".repeat(2049)), "one readable line"),
        ] {
            failed(call(d, Principal::Local, send(t, json!([refused]))), contains);
            assert_eq!(disk(d, t), before, "a refused note writes nothing");
        }
        let chosen = send(t, json!([noted(&decision, "answer", "Matte", "The darker shade.")]));
        assert_eq!(call(d, Principal::Local, chosen)["status"], "queued");
        let done = send(t, json!([noted(&step, "done", "I’ve done it", "Rotated in the vault.")]));
        assert_eq!(call(d, Principal::Local, done)["status"], "queued");
        let saved = disk(d, t);
        let r = &row(&saved, &decision)["responses"][0];
        assert_eq!((&r["text"], &r["note"]), (&json!("Matte"), &json!("The darker shade.")));
        let r = &row(&saved, &step)["responses"][0];
        assert_eq!(
            (&r["text"], &r["note"]),
            (&json!("I’ve done it"), &json!("Rotated in the vault."))
        );
        // A note that begins with `/` is never first on its line: inert.
        let slash = ask(
            d,
            s,
            "Which ink?",
            json!({"kind":"decision","why":"w","options":["Black","Blue"]}),
        );
        let cmd = send(t, json!([noted(&slash, "answer", "Black", "/plan the reprint")]));
        assert_eq!(call(d, Principal::Local, cmd)["status"], "queued");
    });
}

#[test]
fn whitespace_notes_are_saved_as_none_and_a_replay_with_another_note_is_refused() {
    with_hand(|d, t, s| {
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        d.board.sessions[0].state = SessionState::Running;
        let id = ask(
            d,
            s,
            "Which stock?",
            json!({"kind":"decision","why":"w","options":["Matte","Gloss"]}),
        );
        let blank = send(t, json!([noted(&id, "answer", "Matte", "  \t ")]));
        let receipt = call(d, Principal::Local, blank.clone());
        assert_eq!(receipt["status"], "queued");
        let saved = disk(d, t);
        assert!(row(&saved, &id)["responses"][0].get("note").is_none(), "{saved}");
        // The same operation with no note is the same request.
        let mut bare = blank.clone();
        bare["answers"][0].as_object_mut().unwrap().remove("note");
        assert_eq!(call(d, Principal::Local, bare), receipt);
        let mut other = blank;
        other["answers"][0]["note"] = json!("The darker shade.");
        failed(call(d, Principal::Local, other), "operation");
        assert_eq!(disk(d, t), saved);
    });
}

/// A note naming another option's words goes with the chosen one, on an ask
/// whose link is a forge job: the link is only a link (T-1780).
#[test]
fn a_note_naming_another_option_is_queued_with_its_choice() {
    with_hand(|d, t, s| {
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        let release = format!("Release {} to staging in job 73.", "71bc".repeat(10));
        for (text, note) in [(release.as_str(), "Hold staging"), ("Hold staging", &release)] {
            let id = ask(
                d,
                s,
                &format!("May I release the export? ({text})"),
                json!({"kind":"decision","why":"CI passed.","options":[release,"Hold staging"],
                       "url":"https://git.example/shop/export/-/jobs/73"}),
            );
            let op = uuid::Uuid::new_v4();
            let mut sent = send(t, json!([noted(&id, "answer", text, note)]));
            sent["operation"] = json!(op);
            assert_eq!(call(d, Principal::Local, sent)["status"], "queued", "{text}");
            let hands = d.board.ticket(t).unwrap().person_hands();
            let sent = hands.open(id.as_str().unwrap()).unwrap().responses.last().unwrap();
            assert_eq!((sent.text.as_str(), sent.note.as_deref()), (text, Some(note)));
        }
    });
}

/// T-1786: an ask's `why` may span lines. A Windows line end and a tab are
/// laid plain before the call is fingerprinted, so the plain retry of the
/// same operation replays; every other control is refused, never deleted.
#[test]
fn a_why_keeps_its_lines_normalised_before_the_fingerprint_and_refuses_other_controls() {
    with_hand(|d, t, s| {
        let raw = |op: uuid::Uuid, why: &str| {
            json!({"cmd":"agent_hand","operation":op,"reason":"Check the build",
                   "ask":{"kind":"step","why":why}})
        };
        let op = uuid::Uuid::new_v4();
        let first = call(d, Principal::Agent { session: s }, raw(op, "Done:\r\n\t1. A\r\n2. B"));
        assert_eq!(first["status"], "opened", "{first}");
        let id = first["id"].clone();
        let why = |d: &Daemon| {
            let hands = d.board.ticket(t).unwrap().person_hands();
            hands.open(id.as_str().unwrap()).unwrap().ask.as_ref().unwrap().why.clone()
        };
        assert_eq!(why(d), "Done:\n    1. A\n2. B");
        assert_eq!(row(&disk(d, t), &id)["ask"]["why"], "Done:\n    1. A\n2. B", "saved as kept");
        // The same operation, spelled as the board keeps it, is the same call.
        let again = call(d, Principal::Agent { session: s }, raw(op, "Done:\n    1. A\n2. B"));
        assert_eq!(
            (again["id"].clone(), again["status"].clone()),
            (id.clone(), first["status"].clone()),
            "{again}"
        );
        for bad in ["one\rtwo", "esc \u{1b}[31m red", "bidi \u{202e} flip", "nul \u{0} here"] {
            let r = call(d, Principal::Agent { session: s }, raw(uuid::Uuid::new_v4(), bad));
            failed(r, "line breaks, no other controls");
        }
        assert_eq!(why(d), "Done:\n    1. A\n2. B");
    });
}

/// T-1786: the crown's one-line copy of a worker's multi-line ask has a
/// space where each line ended, never two words glued.
#[test]
fn a_crown_claimed_multi_line_ask_reads_as_one_spaced_line() {
    with_hand(|d, t, s| {
        let id = ulid::Ulid(2);
        let mut ticket = worker_ticket(id, "TODO", "b");
        ticket.short_key = "T-2".into();
        d.board.tickets.push(ticket);
        d.board.crown = Some(id);
        d.crown_watched.insert(t);
        let r = call(
            d,
            Principal::Agent { session: s },
            json!({"cmd":"agent_hand","operation":uuid::Uuid::new_v4(),"reason":"Which one?",
                   "ask":{"kind":"question","why":"Two ways:\n1. Ship\n2.  Hold"}}),
        );
        assert_eq!(r["route"], "crown", "{r}");
        let raised = d.board.ticket(t).unwrap().raised.clone().expect("the crown's copy");
        assert_eq!(raised.reason, "Which one? Two ways: 1. Ship 2. Hold");
    });
}

/// The whole crown copy is one spaced line, the options appended after the
/// why included (T-1786 review): `Keep  both` reads `Keep both`.
#[test]
fn a_crown_claimed_decision_reads_its_options_spaced_too() {
    with_hand(|d, t, s| {
        let id = ulid::Ulid(2);
        let mut ticket = worker_ticket(id, "TODO", "b");
        ticket.short_key = "T-2".into();
        d.board.tickets.push(ticket);
        d.board.crown = Some(id);
        d.crown_watched.insert(t);
        let r = call(
            d,
            Principal::Agent { session: s },
            json!({"cmd":"agent_hand","operation":uuid::Uuid::new_v4(),"reason":"Which one?",
                   "ask":{"kind":"decision","why":"Two ways.","options":["Keep  both","Drop one"]}}),
        );
        assert_eq!(r["route"], "crown", "{r}");
        let raised = d.board.ticket(t).unwrap().raised.clone().expect("the crown's copy");
        assert_eq!(raised.reason, "Which one? Two ways. · Keep both · Drop one");
    });
}

#[test]
fn earlier_crown_hand_requires_a_live_local_author_and_never_redirects_workers() {
    with_hand(|d, t, s| {
        let id = raise(d, s, "Where?")["id"].clone();
        let notice = ask(d, s, "Ready.", json!({"kind":"notice","why":"Finished."}));
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        let ack = || {
            send(t, json!([{"id":notice,"revision":1,"kind":"acknowledge","text":"Acknowledge"}]))
        };
        let reply = || send(t, json!([words(&id, 1, "Here")]));
        failed(call(d, Principal::Local, reply()), "asker unavailable");
        failed(call(d, Principal::Local, ack()), "asker unavailable");
        d.board.crown = Some(t);
        assert_eq!(call(d, Principal::Local, ack())["status"], "acknowledged");
        assert!(!d.board.ticket(t).unwrap().open_hands.iter().any(|h| h.status == "queued"));
        let mut seat = d.board.sessions.remove(0);
        failed(call(d, Principal::Local, reply()), "asker unavailable");
        seat.id = uuid::Uuid::new_v4();
        d.board.sessions.push(seat);
        failed(call(d, Principal::Local, reply()), "asker unavailable");
        let h = d.board.ticket(t).unwrap().open_hands.iter().find(|h| h.id == id).unwrap();
        assert!(d.seat_remote_recipient(t, s, &h.conversation).is_none());
        assert!(h.responses.is_empty());
    });
}

#[test]
fn crown_resolution_window_counts_only_the_full_reads_visible_asks() {
    with_hand(|d, t, s| {
        d.board.crown = Some(t);
        let conversation = d.hand_recipient(s).unwrap().conversation;
        for n in [0usize, 3, 4, 16, 20] {
            let hands = &mut d.board.ticket_mut(t).unwrap().closed_hands;
            hands.clear();
            for i in 0..n {
                hands.push(serde_json::from_value(json!({
                    "id":i.to_string(),"by":format!("agent:{s}"),"conversation":conversation,
                    "ask":{"kind":"question"},"reason":"Stock?",
                    "status":if i%2==0 {"withdrawn"} else {"delivered"},
                    "responses":[{"kind":"clarify","text":"Size?"},{"kind":"answer","text":"A4","note":"Matte","pane":"%3"}]
                })).unwrap());
            }
            for extra in [
                json!({"by":format!("agent:{s}")}),
                json!({"by":"agent:other","conversation":conversation,"ask":{"kind":"question"}}),
                json!({"by":format!("agent:{s}"),"conversation":"other","ask":{"kind":"question"}}),
            ] {
                hands.push(serde_json::from_value(extra).unwrap());
            }
            let read = |d: &mut Daemon, full, protocol| {
                let Response::AgentTicket { ticket } =
                    d.handle_agent_for_reader(s, Command::AgentGetTicket { full }, protocol)
                else {
                    panic!()
                };
                ticket
            };
            let brief = read(d, false, 6);
            assert_eq!(brief.resolved_asks.len(), n.min(3));
            assert_eq!(brief.resolved_asks_omitted, (n > 3).then(|| n.min(16) - 3));
            let full = read(d, true, 6);
            assert_eq!(full.resolved_asks.len(), n.min(16));
            assert_eq!(full.resolved_asks_omitted, None);
            let legacy = read(d, false, 5);
            assert_eq!(legacy.resolved_asks.len(), full.resolved_asks.len());
            assert_eq!(legacy.resolved_asks_omitted, None);
            for (i, row) in brief.resolved_asks.iter().enumerate() {
                let index = n - 1 - i;
                assert_eq!(
                    row,
                    &json!({"id":index.to_string(),"reason":"Stock?",
                    "status":if index%2==0 {"withdrawn"} else {"delivered"},
                    "responses":[{"kind":"clarify","text":"Size?"},{"kind":"answer","text":"A4","note":"Matte"}]})
                );
                for rich in [&legacy, &full] {
                    assert_eq!(rich.resolved_asks[i]["responses"][1]["pane"], "%3");
                    assert_eq!(rich.resolved_asks[i]["ask"]["kind"], "question");
                }
            }
        }
    });
}

#[test]
fn earlier_crown_hand_agy_conversation_and_resolved_decision() {
    with_hand(|d, t, s| {
        d.board.crown = Some(t);
        d.board.sessions[0].kind = SessionKind::Agy;
        d.board.sessions[0].agy_conversation_id = Some("A".into());
        let id =
            ask(d, s, "Ship?", json!({"kind":"decision","why":"Ready.","options":["Yes","No"]}));
        d.board.sessions[0].agy_conversation_id = Some("B".into());
        let req = send(t, json!([words(&id, 1, "Yes")]));
        assert_eq!(call(d, Principal::Local, req)["status"], "queued");
        let mut hands = d.board.ticket(t).unwrap().person_hands();
        let h = hands.open_hands.iter_mut().find(|h| h.id == id).unwrap();
        assert_eq!(h.responses[0].recipient, d.hand_recipient(s));
        let mut prior = h.responses[0].clone();
        prior.text = "private earlier answer".into();
        prior.recipient = None;
        h.details.responses.insert(0, prior);
        h.details.status = "delivered".into();
        assert!(hands.close_answered(now_ms()));
        d.save_person_hands(t, hands).unwrap();
        let view = call(
            d,
            Principal::Agent { session: s },
            json!({"cmd":"agent_get_ticket","full":false}),
        );
        let resolved = &view["ticket"]["resolved_asks"][0];
        assert_eq!(resolved["id"], id, "{view}");
        assert_eq!(resolved["origin"], "from a previous conversation");
        let Response::AgentTicket { ticket } =
            d.handle_agent_for_reader(s, Command::AgentGetTicket { full: false }, 6)
        else {
            panic!()
        };
        let compact = &ticket.resolved_asks[0];
        assert_eq!(compact["origin"], resolved["origin"]);
        assert_eq!(compact["responses"], json!([{"kind":"answer","text":"Yes"}]));
    });
}

// T-1867: the cleared crown saw the quoted question, but the board never
// saw a matching delivery receipt. Reopen the saved ticket before the edit.
fn with_unknown_crown_question(f: impl FnOnce(&mut Daemon, ulid::Ulid, uuid::Uuid, Value)) {
    with_hand(|d, t, s| {
        d.board.crown = Some(t);
        d.board.sessions[0].claude_session_id = Some(s);
        let id =
            ask(d, s, "Ship?", json!({"kind":"decision","why":"Ready.","options":["Yes","No"]}));
        let current = uuid::Uuid::new_v4();
        d.board.sessions[0].claude_session_id = Some(current);
        let input = json!({"id":id,"revision":1,"kind":"clarify",
            "text":"let's defer this. make sure the ticket has everything it will need"});
        assert_eq!(call(d, Principal::Local, send(t, json!([input])))["status"], "queued");
        let mut hands = d.board.ticket(t).unwrap().person_hands();
        let h = hands.open_hands.iter_mut().find(|h| h.id == id).unwrap();
        let key = mesimon_core::crownact::words_key(&mesimon_core::person_hand::compose_answer(
            h,
            &h.responses[0],
        ));
        let r = &mut h.details.responses[0];
        r.sent_ms = Some(r.queued_ms + 623);
        r.pane = Some("3230:%227".into());
        r.wire_key = Some(key);
        h.details.status = "delivery_unknown".into();
        d.save_person_hands(t, hands).unwrap();
        d.board.tickets = store::load(&d.paths).unwrap().board.tickets;
        let saved = disk(d, t);
        let h = row(&saved, &id);
        assert_eq!(h["conversation"], json!(s));
        assert_eq!(h["status"], "delivery_unknown");
        assert_eq!(h["revision"], 2);
        let r = &h["responses"][0];
        assert_eq!(r["revision"], 1);
        assert_eq!(r["kind"], "clarify");
        assert!(r["sent_ms"].is_u64());
        assert_eq!(r["recipient"], json!({"session":s,"conversation":current}));
        f(d, t, s, id);
    });
}

#[test]
fn earlier_crown_unknown_clarification_can_be_renewed_by_its_recipient() {
    with_unknown_crown_question(|d, t, s, id| {
        let edit = json!({"cmd":"agent_hand","id":id,"revision":2,"operation":uuid::Uuid::new_v4(),
            "reason":"Ship tomorrow?","ask":{"kind":"decision","why":"Deferred.","options":["Yes","No"]}});
        let receipt = call(d, Principal::Agent { session: s }, edit.clone());
        assert_eq!(receipt["status"], "renewed", "{receipt}");
        assert_eq!(receipt["id"], id);
        assert_eq!(receipt["revision"], 3);
        let saved = disk(d, t);
        let h = row(&saved, &id);
        assert_eq!(h["status"], "open");
        assert_eq!(h["conversation"], d.hand_recipient(s).unwrap().conversation);
        assert_eq!(h["history"][0]["conversation"], json!(s));
        assert_eq!(h["history"][0]["revision"], 1);
        assert_eq!(call(d, Principal::Agent { session: s }, edit), receipt);
        assert_eq!(disk(d, t), saved);
    });
}

#[test]
fn earlier_crown_unknown_clarification_can_be_withdrawn_by_its_recipient() {
    with_unknown_crown_question(|d, t, s, id| {
        let edit = json!({"cmd":"agent_lower_hand","id":id,"revision":2,
            "operation":uuid::Uuid::new_v4(),"reason":"Deferred."});
        let receipt = call(d, Principal::Agent { session: s }, edit);
        assert_eq!(receipt["status"], "withdrawn", "{receipt}");
        assert_eq!(receipt["id"], id);
        assert_eq!(receipt["revision"], 3);
        let saved = disk(d, t);
        assert!(!saved["open_hands"].as_array().unwrap().iter().any(|h| h["id"] == id));
        assert_eq!(saved["closed_hands"][0]["id"], id);
    });
}

#[test]
fn earlier_crown_unknown_edit_requires_the_current_recipient_and_a_dispatched_question() {
    with_unknown_crown_question(|d, t, s, id| {
        let lower = |d: &mut Daemon, revision| {
            call(
                d,
                Principal::Agent { session: s },
                json!({"cmd":"agent_lower_hand","id":id,
                "revision":revision,"operation":uuid::Uuid::new_v4(),"reason":"Deferred."}),
            )
        };
        let saved = disk(d, t);
        failed(lower(d, 1), "revision");
        let current = d.board.sessions[0].claude_session_id;
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        failed(lower(d, 2), "neither raised");
        d.board.sessions[0].claude_session_id = current;
        d.board.crown = None;
        failed(lower(d, 2), "neither raised");
        assert_eq!(disk(d, t), saved);

        d.board.crown = Some(t);
        let original = d.board.ticket(t).unwrap().person_hands();
        for case in ["unsent", "older", "queued", "sending"] {
            let mut hands = original.clone();
            let h = hands.open_hands.iter_mut().find(|h| h.id == id).unwrap();
            match case {
                "unsent" => h.details.responses[0].sent_ms = None,
                "older" => h.details.responses[0].revision = 0,
                _ => h.details.status = case.into(),
            }
            d.save_person_hands(t, hands).unwrap();
            let before = disk(d, t);
            failed(lower(d, 2), "neither raised");
            assert_eq!(disk(d, t), before, "{case}");
        }

        // A final answer sent to this conversation is as good evidence for a
        // withdrawal (T-2074), and none for an ask laid over it.
        let mut hands = original.clone();
        let h = hands.open_hands.iter_mut().find(|h| h.id == id).unwrap();
        h.details.responses[0].kind = "answer".into();
        d.save_person_hands(t, hands).unwrap();
        let edit = json!({"cmd":"agent_hand","id":id,"revision":2,"operation":uuid::Uuid::new_v4(),
            "reason":"Ship tomorrow?","ask":{"kind":"question","why":"Deferred."}});
        failed(call(d, Principal::Agent { session: s }, edit), "neither raised");
        assert_eq!(lower(d, 2)["status"], "withdrawn");
    });
}

// ---- T-2074: a hand stuck at an unknown delivery is let go, nothing resent --

/// One send answering `Stock?` and `Ink?`, dispatched and never confirmed,
/// as an older daemon saved it: the board is read back from disk.
fn with_unknown_answers(f: impl FnOnce(&mut Daemon, ulid::Ulid, uuid::Uuid, [Value; 2], Value)) {
    with_hand(|d, t, s| {
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        d.board.sessions[0].state = SessionState::Running;
        let ids = ["Stock?", "Ink?"].map(|q| raise(d, s, q)["id"].clone());
        let sent = send(t, json!([words(&ids[0], 1, "matte"), words(&ids[1], 1, "black")]));
        assert_eq!(call(d, Principal::Local, sent.clone())["status"], "queued");
        let mut hands = d.board.ticket(t).unwrap().person_hands();
        for h in hands.open_hands.iter_mut().filter(|h| ids.contains(&json!(h.id))) {
            h.details.responses[0].sent_ms = Some(1);
            h.details.status = "sending".into();
        }
        d.save_person_hands(t, hands).unwrap();
        d.board.tickets = store::load(&d.paths).unwrap().board.tickets;
        d.recover_answers();
        for id in &ids {
            assert_eq!(row(&disk(d, t), id)["status"], "delivery_unknown");
        }
        f(d, t, s, ids, sent["operation"].clone());
    });
}

fn person_lowers(d: &mut Daemon, t: ulid::Ulid, id: &Value, revision: u64) -> Value {
    let lower = json!({"cmd":"lower_hand_by_id","ticket":t,"hand":id,"revision":revision});
    call(d, Principal::Local, lower)
}

fn closed<'a>(ticket: &'a Value, id: &Value) -> &'a Value {
    ticket["closed_hands"].as_array().unwrap().iter().find(|h| h["id"] == *id).expect("closed")
}

#[test]
fn the_person_lowers_an_unknown_delivery_whatever_the_seat_and_nothing_goes_again() {
    for seat in ["working", "asleep", "crown", "cleared crown", "cleared worker"] {
        with_unknown_answers(|d, t, _, [stock, ink], op| {
            if seat == "asleep" {
                d.board.sessions[0].state = SessionState::Sleeping;
            }
            if seat.contains("crown") {
                d.board.crown = Some(t);
            }
            if seat.starts_with("cleared") {
                d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
            }
            failed(person_lowers(d, t, &stock, 1), "current revision 2");
            assert_eq!(person_lowers(d, t, &stock, 2)["resp"], "ok", "{seat}");
            let saved = disk(d, t);
            let gone = closed(&saved, &stock);
            assert_eq!(gone["closed_by"], "local", "{seat}");
            assert_eq!(gone["status"], "delivery_unknown", "the record claims no delivery");
            assert_eq!(gone["responses"][0]["text"], "matte");
            // The other answer of that send is as it was, and still alone
            // the person's to send again or let go.
            assert_eq!(row(&saved, &ink)["status"], "delivery_unknown");
            assert_eq!(person_lowers(d, t, &ink, 2)["resp"], "ok", "{seat}");

            // Nothing is left to go: not on the drain, not after a restart,
            // not by a Resend pressed on an older page.
            d.board.tickets = store::load(&d.paths).unwrap().board.tickets;
            d.recover_answers();
            d.drain_hand_answers();
            let saved = disk(d, t);
            let resend = json!({"cmd":"resend_hand_answers","ticket":t,"previous_operation":op,
                "operation":uuid::Uuid::new_v4(),"accept_duplicate":true});
            failed(call(d, Principal::Local, resend), "previous operation unavailable");
            assert!(d.hand_workers.is_empty() && d.answer_attempts.is_empty(), "{seat}");
            assert_eq!(disk(d, t), saved, "{seat}");
        });
    }
}

#[test]
fn a_lower_refused_on_a_seated_ask_says_why() {
    with_unknown_answers(|d, t, _, [stock, _], _| {
        for status in ["open", "queued", "sending"] {
            let mut hands = d.board.ticket(t).unwrap().person_hands();
            let h = hands.open_hands.iter_mut().find(|h| json!(h.id) == stock).unwrap();
            h.details.status = status.into();
            d.save_person_hands(t, hands).unwrap();
            let before = disk(d, t);
            failed(person_lowers(d, t, &stock, 2), "only an answer or its agent");
            assert_eq!(disk(d, t), before, "{status}");
        }
    });
}

#[test]
fn an_asker_withdraws_its_own_unknown_delivery_and_never_rewrites_it() {
    for crowned in [false, true] {
        with_unknown_answers(|d, t, s, [stock, ink], _| {
            d.board.crown = crowned.then_some(t);
            let agent = Principal::Agent { session: s };
            let before = disk(d, t);
            let edit = json!({"cmd":"agent_hand","id":stock,"revision":2,
                "operation":uuid::Uuid::new_v4(),"reason":"Which stock, again?",
                "ask":{"kind":"question","why":"The printer needs it."}});
            failed(call(d, agent.clone(), edit), "already has a response");
            assert_eq!(disk(d, t), before, "the person's words stand");

            let lower = |revision: u64| {
                json!({"cmd":"agent_lower_hand","id":stock,"revision":revision,
                    "operation":uuid::Uuid::new_v4(),"reason":"Got the answer: matte."})
            };
            failed(call(d, agent.clone(), lower(1)), "current revision 2");
            let once = lower(2);
            let receipt = call(d, agent.clone(), once.clone());
            assert_eq!(receipt["status"], "withdrawn", "{receipt}");
            let saved = disk(d, t);
            let gone = closed(&saved, &stock);
            assert_eq!(gone["withdrawal_reason"], "Got the answer: matte.");
            assert_eq!(gone["responses"][0]["text"], "matte");
            assert_eq!(row(&saved, &ink)["status"], "delivery_unknown");
            assert_eq!(call(d, agent, once), receipt, "a retry is the same receipt");
            d.drain_hand_answers();
            assert_eq!(disk(d, t), saved);
        });
    }
}
