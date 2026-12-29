//! The CLI's return to the shell and both ways to stop one board.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::*;
use std::path::PathBuf;
use std::time::Duration;

use mesimon_core::board::{AgentTools, SessionState, Template, WorkspaceStrategy};
use mesimon_core::command::{Command, Response};

const WAIT: Duration = Duration::from_secs(15);
const STUB: &str = "#!/bin/sh\ntrap '' TERM\nexec sleep 120\n";

struct Screen(PathBuf);

impl Screen {
    fn open(h: &Harness, args: &str) -> Self {
        let screen = Self(h.dir.join("screen.sock"));
        let run = format!("'{}' {args}; echo \"left $?\"; exec sleep 60", mesimon_binary());
        let cli = h.command(&[]);
        let out = tmux(&screen.0)
            .env_clear()
            .envs(cli.get_envs().filter_map(|(key, value)| value.map(|value| (key, value))))
            .args(["-f", "/dev/null", "new-session", "-d", "-s", "screen", "-x", "80", "-y", "24"])
            .arg("-c")
            .arg(&h.repo)
            .args(["/bin/sh", "-c", &run])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        screen
    }

    fn shows(&self, words: &str) -> String {
        let mut text = String::new();
        wait_until(WAIT, words, || {
            let out = tmux(&self.0).args(["capture-pane", "-p"]).output().unwrap();
            text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.contains(words)
        });
        text
    }

    fn press(&self, keys: &[&str]) {
        assert!(tmux(&self.0).arg("send-keys").args(keys).status().unwrap().success());
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        kill_tmux(&self.0);
    }
}

fn has_pane(h: &Harness, id: uuid::Uuid) -> bool {
    let sid = id.simple().to_string();
    list_panes(&h.paths.tmux_sock()).iter().any(|(name, _, dead)| name == &sid[..16] && !dead)
}

#[test]
fn q_prints_shell_guidance_with_and_without_awake_agents() {
    let Some(h) = Harness::boot("quit-copy", Some(STUB)) else { return };
    let mut c = h.client("quit-copy");
    let template = Template::default();
    assert!(matches!(
        c.request(Command::ApplySetup {
            template,
            noun: "PR".into(),
            merge_into: template.merge_into(),
            workspace: WorkspaceStrategy::SharedCheckout,
            agent_tools: AgentTools::Annotate,
        }),
        Response::Ok
    ));
    assert!(matches!(c.request(Command::AckSharedFolder), Response::Ok));
    for running in [false, true] {
        let id = running.then(|| {
            let ticket = c.create_ticket("awake agent");
            let id = c.spawn_claude(ticket);
            h.prompt_turn(&mut c, id);
            (id, c.key_of(ticket))
        });
        let screen = Screen::open(&h, "");
        screen.shows("BOARD");
        if let Some((_, key)) = &id {
            screen.press(&["/"]);
            screen.press(&["-l", key]);
            screen.press(&["Enter", "Enter"]);
            let ticket = format!("TICKET ({key})");
            screen.shows(&ticket);
            screen.press(&["Enter"]);
            screen.shows("Back to Mesimon");
            screen.press(&["F12"]);
            screen.shows(&ticket);
            screen.press(&["q"]);
            screen.shows("BOARD");
        }
        screen.press(&["q"]);
        let text = screen.shows("left 0");
        let expected = if running {
            "Your agents keep running. Type mesimon to come back."
        } else {
            "Type mesimon to come back."
        };
        assert!(text.lines().any(|line| line == expected), "{text}");
        assert!(text.contains("Use mesimon stop to stop the background service."), "{text}");
        assert_eq!(text.contains("Agents can keep running."), running, "{text}");
        assert!(!text.contains("[detached"), "{text}");
        assert!(h.paths.orch_sock().exists());
        if let Some((id, _)) = id {
            assert!(has_pane(&h, id));
        }
    }
}

#[test]
fn stop_keeps_agents_by_default_and_parks_only_idle_agents_on_yes() {
    let Some(h) = Harness::boot("stop-park", Some(STUB)) else { return };
    let empty = Screen::open(&h, "stop");
    assert!(!empty.shows("left 0").contains("[y/N]"));
    drop(empty);
    h.restart();

    let mut c = h.client("stop-agents");
    let ticket = c.create_ticket("idle agent");
    let idle = c.spawn_claude(ticket);
    let projects = h.dir.join("claude-home/projects/msmn");
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::write(
        projects.join(format!("{idle}.jsonl")),
        "{\"type\":\"user\"}\n{\"type\":\"assistant\"}\n",
    )
    .unwrap();
    h.one_turn(&mut c, idle);
    let active_ticket = c.create_ticket("active agent");
    let active = c.spawn_claude(active_ticket);
    // Both agents are idle when the prompt opens. The second starts a turn
    // before the answer, so the daemon must recheck it on explicit yes.
    h.one_turn(&mut c, active);

    let out = h.command(&["stop"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("[y/N]"));
    assert!(has_pane(&h, idle) && has_pane(&h, active));
    h.restart();

    let mut c = h.client("stop-confirm");
    h.prompt_turn(&mut c, active);
    let default = Screen::open(&h, "daemon stop");
    default.shows("2 running agents (1 working)");
    default.shows("[y/N]");
    default.press(&["Enter"]);
    default.shows("left 0");
    assert!(has_pane(&h, idle) && has_pane(&h, active));
    drop(default);
    h.restart();

    let mut c = h.client("stop-yes");
    h.one_turn(&mut c, idle);
    h.one_turn(&mut c, active);
    let yes = Screen::open(&h, "stop");
    yes.shows("2 running agents (0 working)");
    yes.shows("[y/N]");
    h.prompt_turn(&mut c, active);
    yes.press(&["y", "e", "s", "Enter"]);
    assert!(yes.shows("left 0").contains("Parked 1 agent. 1 still running."));
    assert!(!has_pane(&h, idle));
    assert!(has_pane(&h, active));
    h.restart();

    let mut c = h.client("stop-resume");
    assert_eq!(c.board().session(idle).unwrap().state, SessionState::Sleeping);
    let woke = c.request(Command::WakeSession { id: idle });
    assert!(matches!(woke, Response::Spawned { id, fresh: false } if id == idle), "{woke:?}");
    h.one_turn(&mut c, idle);
    h.prompt_turn(&mut c, active);
    let out = h.command(&["daemon", "stop", "--park-agents"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Parked 1 agent. 1 still running."), "{text}");
    assert!(!text.contains("[y/N]"), "{text}");
    assert!(!has_pane(&h, idle));
    assert!(has_pane(&h, active));
}
