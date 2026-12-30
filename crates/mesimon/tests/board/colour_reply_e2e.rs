//! A terminal's late answer to the startup colour query, through the real
//! binary (T-2181): it begins under the loader and ends under the board, and
//! none of it is a key. `1` and `0` are quick tags there and `r` renames.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::*;
use mesimon_core::command::{Command, Response};

#[test]
fn a_colour_reply_across_the_loader_tags_nothing_and_the_key_after_it_does() {
    let Some(h) = Harness::boot_bare("colour-reply", None, &[]) else { return };
    let mut c = h.client("colour-reply");
    let ticket = c.create_ticket("the first card");
    let template = mesimon_core::board::Template::default();
    let setup = Command::ApplySetup {
        template,
        noun: "PR".into(),
        merge_into: template.merge_into(),
        workspace: mesimon_core::board::WorkspaceStrategy::SharedCheckout,
        agent_tools: mesimon_core::board::AgentTools::Annotate,
    };
    assert!(matches!(c.request(setup), Response::Ok));
    for (group, name) in [(1, "FIRST"), (10, "TENTH")] {
        let tag = Command::RegisterTag { group, name: name.into() };
        assert!(matches!(c.request(tag), Response::Ok));
    }
    let to_todo = Command::MoveTicket { id: ticket, column: "TODO".into(), before: None };
    assert!(matches!(c.request(to_todo), Response::Ok));
    let cli = h.command(&[]);
    let env = cli.get_envs().filter_map(|(key, value)| value.map(|value| (key, value)));
    let result = std::process::Command::new("python3")
        .args(["-B", "-c", include_str!("../common/colour_reply_pty.py")])
        .arg(cli.get_program())
        .arg(&h.repo)
        .env_clear()
        .envs(env)
        // Mono deliberately sends no palette query.
        .env_remove("NO_COLOR")
        .env_remove("MESIMON_COLOR")
        .current_dir(&h.repo)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let board = c.board();
    let card = board.ticket(ticket).unwrap();
    assert_eq!(card.title, "the first card");
    assert!(card.tag_in(1).is_some(), "the real 1 after the reply tags");
    assert_eq!(card.tag_in(10), None, "the reply's 0 tagged");
}
