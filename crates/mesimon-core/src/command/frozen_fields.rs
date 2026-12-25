//! What today's shim can send, held against what each daemon already out in
//! the world reads (T-1889). A daemon from beta.24 to beta.32 drops a field it
//! does not know and runs the rest, so a new field on a command it has is a
//! silent loss there. A later daemon refuses one itself (`mcpcompat::dropped`
//! in the daemon), so the list is closed at beta.32.

use super::*;
use crate::person_hand::{AskSpec, HandEdit};
use std::collections::{BTreeMap, BTreeSet};

/// `(command, field, newest release that drops it, why that is accepted)`.
/// Every other new argument gets a command of its own, which an older daemon
/// refuses by name.
const LOSSY: &[(&str, &str, u32, &str)] = &[
    ("agent_hand", "ask", 24, "a typed ask lands as a bare hand, its reason kept"),
    ("agent_hand", "revision", 24, "that release's hands have no revision to guard"),
    ("agent_hand", "operation", 24, "that release's hands have no replay to match"),
    ("agent_lower_hand", "revision", 24, "that release's hands have no revision to guard"),
    ("agent_lower_hand", "operation", 24, "that release's hands have no replay to match"),
    ("agent_lower_hand", "reason", 24, "the hand comes down without the reason"),
];

/// `command -> field -> first beta that reads it`, `-` the command itself.
fn frozen() -> BTreeMap<&'static str, BTreeMap<&'static str, u32>> {
    let mut out = BTreeMap::<_, BTreeMap<_, _>>::new();
    for line in include_str!("../../testdata/agent_fields.tsv").lines() {
        if line.starts_with('#') {
            continue;
        }
        let mut cells = line.split('\t');
        let (command, field) = (cells.next().unwrap(), cells.next().unwrap());
        out.entry(command).or_default().insert(field, cells.next().unwrap().parse().unwrap());
    }
    out
}

/// Every command those releases read from an agent, every field given. The
/// literals name each field and spread nothing, so a new one stops compiling
/// here first.
fn sent() -> Vec<Command> {
    let s = || "x".to_string();
    let o = || Some("x".to_string());
    let id = ulid::Ulid::nil;
    let edit = |detail: Option<String>| {
        Box::new(HandEdit {
            ask: Some(AskSpec {
                kind: s(),
                why: s(),
                options: vec![s()],
                url: o(),
                context_url: o(),
                recommend: o(),
                forge_target: Some(serde_json::from_str("{}").unwrap()),
            }),
            revision: Some(1),
            operation: Some(uuid::Uuid::nil()),
            detail: detail.clone(),
            command: detail,
        })
    };
    vec![
        Command::AgentGetTicket { full: true },
        Command::AgentReadShell { shell: uuid::Uuid::nil(), key: o() },
        Command::AgentRequestCloseShell { shell: uuid::Uuid::nil(), key: s() },
        Command::AgentReadTicket { key: s(), full: true, plan: true },
        Command::AgentListBoard,
        Command::AgentMoveTicket {
            to_column: s(),
            idempotency_key: o(),
            key: o(),
            before: o(),
            seen: o(),
        },
        Command::AgentReadAttachment {
            offset: Some(1),
            limit: Some(1),
            attachment: id(),
            key: o(),
        },
        Command::AgentReadNote { note: id(), key: o() },
        Command::AgentWriteNote { note: Some(id()), text: s(), key: o() },
        Command::AgentWriteNoteGuarded { note: id(), rev: s(), text: s(), key: o() },
        Command::AgentEditNote { note: id(), rev: s(), old_text: s(), new_text: s(), key: o() },
        Command::AgentRenameTicket { key: s(), title: s(), seen: o() },
        Command::AgentSetWorkspace { key: s(), workspace: s(), seen: o() },
        Command::AgentArchiveTicket { key: s(), restore: true, seen: o() },
        Command::AgentStartTicket {
            key: s(),
            seen: o(),
            plan: true,
            tier: o(),
            workspace: o(),
            expect_secs: Some(1),
        },
        Command::AgentSleepTicket { key: s(), seen: o() },
        Command::AgentHelper {
            key: s(),
            helper: s(),
            tier: o(),
            seen: o(),
            act: HelperAct::Start { text: s(), expect_secs: Some(1) },
        },
        Command::AgentWatchTicket { key: s(), unwatch: true, seen: o() },
        Command::AgentSampleTicket { key: s() },
        Command::AgentHoldTicket { key: s(), hold: true, seen: o() },
        Command::AgentProposeChange {
            reason: s(),
            why: s(),
            changes: vec![serde_json::Value::Null],
            seen: o(),
            id: o(),
        },
        Command::AgentMergeTicket { key: s(), seen: o() },
        Command::AgentAskTicket {
            key: s(),
            text: s(),
            seen: o(),
            plan: true,
            deliver: Deliver::Now,
            expect_secs: Some(1),
        },
        Command::AgentAskBoard { board: s(), text: s() },
        Command::AgentAnswerAssistant { reply: s(), text: s() },
        Command::AgentAnswerTicket {
            key: s(),
            seen: o(),
            request: s(),
            index: Some(1),
            text: o(),
            answers: Some(Vec::new()),
        },
        Command::AgentAcceptPlan { key: s(), seen: o(), request: s() },
        Command::AgentRevisePlan { key: s(), seen: o(), request: s(), text: s() },
        Command::AgentCreateTicket {
            title: s(),
            column: o(),
            description: o(),
            tags: vec![s()],
            idempotency_key: o(),
            tier: o(),
            workspace: o(),
        },
        Command::AgentTagTicket { name: s(), group: Some(1), remove: true, key: o() },
        Command::AgentRaiseHand { reason: s() },
        // The shim sends a detail as `AgentHandDetail` alone.
        Command::AgentHand { edit: edit(None), reason: s(), id: o() },
        Command::AgentHandDetail { edit: edit(o()), reason: s(), id: o() },
        Command::AgentLowerHand {
            revision: Some(1),
            operation: Some(uuid::Uuid::nil()),
            reason: o(),
            id: s(),
        },
    ]
}

/// A command's name and its fields on the wire, a hand's `ask` opened.
fn fields(command: &Command) -> (String, BTreeSet<String>) {
    let serde_json::Value::Object(wire) = serde_json::to_value(command).unwrap() else {
        panic!("a command is an object")
    };
    let mut out = BTreeSet::new();
    for (key, value) in &wire {
        if let ("ask", Some(ask)) = (key.as_str(), value.as_object()) {
            out.extend(ask.keys().map(|k| format!("ask.{k}")));
        }
        if key != "cmd" {
            out.insert(key.clone());
        }
    }
    (wire["cmd"].as_str().unwrap().into(), out)
}

#[test]
fn a_field_an_older_daemon_would_drop_is_listed_with_its_reason() {
    let frozen = frozen();
    let sent: BTreeMap<_, _> = sent().iter().map(fields).collect();
    assert_eq!(
        sent.keys().map(String::as_str).collect::<Vec<_>>(),
        frozen.keys().copied().collect::<Vec<_>>(),
        "every command those releases have is sampled, and no other",
    );
    let mut lost = Vec::new();
    for (command, fields) in &sent {
        let known = &frozen[command.as_str()];
        for field in fields {
            // A parent the release drops takes its inner fields with it.
            let parent = field.split_once('.').map(|(parent, _)| parent);
            let since = known.get(field.as_str()).copied().unwrap_or(u32::MAX);
            if parent.is_some_and(|p| known.get(p) == Some(&since)) {
                continue;
            }
            if since > known["-"] {
                lost.push((command.as_str(), field.as_str(), since.saturating_sub(1).min(32)));
            }
        }
    }
    let mut listed: Vec<_> = LOSSY.iter().map(|(c, f, n, _)| (*c, *f, *n)).collect();
    lost.sort_unstable();
    listed.sort_unstable();
    assert_eq!(
        lost, listed,
        "beta.24 to beta.32 run a command without a field they do not know: give the argument a \
         command of its own, or list the loss with its reason"
    );
    assert!(LOSSY.iter().all(|(.., why)| !why.is_empty()));
}

/// The other skew: a shim that outlived the daemon's restart still sends what
/// its release knew, so nothing leaves a command.
#[test]
fn every_field_an_older_shim_sends_is_still_read() {
    let sent: BTreeMap<_, _> = sent().iter().map(fields).collect();
    for (command, known) in frozen() {
        for field in known.keys().filter(|f| **f != "-") {
            let by_the_detail_command =
                command == "agent_hand" && ["detail", "command"].contains(field);
            assert!(
                sent[command].contains(*field) || by_the_detail_command,
                "{command} no longer reads {field}"
            );
        }
    }
}
