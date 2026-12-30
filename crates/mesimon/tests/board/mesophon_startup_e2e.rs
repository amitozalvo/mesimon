//! The phone and an agent stopped on a startup question (T-2085), through the
//! relay: its key bar works while the launch's words wait behind the
//! question, since away from the Mac those keys are how it is answered; and
//! Claude Code's repository trust, which the board's `w` answers, stays the
//! pane's alone from a phone.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::mesophon_multihost_e2e::{enable, Link, Phone};
use super::team_rig::*;
use crate::common::*;
use mesimon_core::board::{Reason, SessionKind, SessionState};
use mesimon_core::command::{Command, Response};
use mesimon_core::mesophon::{self as api, PaneKey, Reply};
use std::time::Duration;

const FOLDER: &str =
    include_str!("../../../mesimon-daemon/src/fixtures/trust-dialog-2.1.358/folder-80.txt");
const REPOSITORY: &str =
    include_str!("../../../mesimon-daemon/src/fixtures/trust-dialog-2.1.358/repository-80.txt");

#[test]
fn the_phone_s_keys_answer_a_startup_question_the_words_wait_behind_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("mesophon-startup");
    let stub = rig.dir().join("claude-trust.py");
    std::fs::write(
        &stub,
        concat!(
            include_str!("../common/fake_claude_trust.py"),
            include_str!("../common/editor.py")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    rig.fixture.set_env("MESIMON_CLAUDE_BIN", &stub);
    std::fs::write(rig.dir().join("mod-submit-aside"), "").unwrap();
    let read = |name: &str| {
        let bytes = std::fs::read(rig.dir().join(name)).unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let repo = repository(&rig.dir().join("studio"), "first");
    let mut mac = rig.mac("Studio", repo);
    enable(&mut mac);
    let mut phone = Phone::new();
    let mut link = phone.pair(&mut mac, rig.relay.http_port);
    let press = |link: &mut Link, ticket: ulid::Ulid, id: uuid::Uuid, key| {
        let (ticket, session) = (ticket.to_string(), id.to_string());
        let keys = api::Request::Keys { ticket, session, key: Some(key), text: None };
        let reply = link.call(&phone.keys, keys);
        assert!(!matches!(reply, Reply::Rejected { .. }), "{key:?}: {reply:?}");
    };

    // A screen nothing here reads, then the repository question by name.
    let odd = FOLDER.replace("Trust this folder?", "A question of a later release");
    for (n, (screen, reason)) in
        [(odd.as_str(), Reason::StartupModal), (REPOSITORY, Reason::Trust)].into_iter().enumerate()
    {
        for left in ["keys.txt", "got.bin", "submitted.txt", "trusted"] {
            let _ = std::fs::remove_file(rig.dir().join(left));
        }
        std::fs::write(rig.dir().join("startup-screen"), screen).unwrap();
        let ticket = mac.client.create_ticket(&format!("question {n}"));
        let words = format!("The words behind question {n}.");
        assert!(matches!(
            mac.client.request(Command::WriteNote {
                ticket,
                note: None,
                text: words.clone(),
                rev: None,
            }),
            Response::NoteWritten { .. }
        ));
        let id = match mac.client.request(Command::SpawnSession {
            ticket,
            kind: SessionKind::Claude,
            submit_prompt: true,
            plan: false,
        }) {
            Response::Spawned { id, .. } => id,
            other => panic!("spawn failed: {other:?}"),
        };
        let asks = SessionState::RequiresAction { reason };
        wait_until(LONG, "the question", || mac.client.record(id).state == asks);
        assert!(mac.client.record(id).pending_submit, "the launch's words are still owed");

        if reason == Reason::Trust {
            // No card for it on the phone, and no answer from one: not by the
            // board's own walk's name, nor while that walk could be asked for.
            let Reply::Board { tickets, .. } = link.call(&phone.keys, api::Request::Snapshot)
            else {
                panic!("a board")
            };
            let card = tickets.iter().find(|t| t.id == ticket.to_string()).unwrap();
            let agent = card.agent.as_ref().expect("its agent");
            assert!(agent.trust.is_none(), "{:?}", agent.trust);
            assert_eq!(
                agent.startup_notice.as_deref(),
                Some("trust repository? ∙ open pane to answer")
            );
            for request in [format!("local-repository-{id}"), format!("trust-{id}"), "".into()] {
                let accept = api::Request::Dialog {
                    ticket: ticket.to_string(),
                    session: id.to_string(),
                    request,
                    response: api::DialogAnswer::Accept,
                    shown: None,
                };
                let reply = link.call(&phone.keys, accept);
                assert!(matches!(reply, Reply::Rejected { .. }), "{reply:?}");
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        assert_eq!(read("keys.txt"), "", "nothing answered it yet");

        press(&mut link, ticket, id, PaneKey::Down);
        press(&mut link, ticket, id, PaneKey::Enter);
        wait_until(LONG, "the phone's Yes", || rig.dir().join("trusted").exists());
        assert_eq!(read("keys.txt"), "Down\nEnter\n");
        // And the words that waited go in by themselves, once.
        let sent = || read("got.bin") + &read("submitted.txt");
        wait_until(LONG, "the launch's words", || sent().contains(&words));
        assert_eq!(sent().matches(&words).count(), 1, "{:?}", sent());
    }
}
