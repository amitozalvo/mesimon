//! `mesimon doctor`, `mesimon doctor --mcp` and `mesimon state compatibility agy`
//! (T-1238): the real binary over a scratch HOME and checkout, proving agy's
//! installation/version rows (`MESIMON_AGY_BIN`), the launch-file disclosure
//! (`<state>/agy/<session>/.agents/hooks.json`, `<state>/agy/<session>.json`),
//! the compatibility manifest lookup, and Promise 2 (doctor changes nothing).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::common::init_repo;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("msmn-doctor-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn tree_entries(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path.clone());
            }
            out.push(path);
        }
    }
    out.sort();
    out
}

fn run_mesimon(cwd: &Path, home: &Path, env: &[(&str, &Path)], args: &[&str]) -> (i32, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mesimon"));
    cmd.current_dir(cwd)
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("SHELL", "/bin/sh")
        .env("TERM", "xterm-256color");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run mesimon");
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    (out.status.code().unwrap_or(-1), text)
}

#[test]
fn doctor_reports_the_agent_screen_from_older_preferences() {
    let root = scratch("agent-screen");
    let home = root.join("home");
    let repo = root.join("repo");
    init_repo(&repo, "README.md", "doctor fixture\n");
    let prefs = home.join(".local/state/mesimon/prefs.json");
    std::fs::create_dir_all(prefs.parent().unwrap()).unwrap();
    // "none" is a choice again (T-1782) after T-1762 read it as horizon.
    for word in ["shoreline", "none"] {
        let saved = format!(
            r#"{{"schema_version":1,"theme":"graphite","agent_screen":"{word}","fade_reach":10,"screen_depth":40}}"#
        );
        std::fs::write(&prefs, &saved).unwrap();

        let (code, out) = run_mesimon(&repo, &home, &[], &["doctor", "environment", "--verbose"]);
        assert_eq!(code, 0, "{out}");
        let line = format!(" ∙ agent screen {word}");
        assert!(out.lines().any(|l| l.ends_with(&line)), "{out}");
        assert_eq!(std::fs::read_to_string(&prefs).unwrap(), saved);
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn doctor_recaps_only_selected_findings_and_uses_saved_sign_out_without_probing() {
    let root = scratch("sign-in");
    let home = root.join("home");
    let repo = root.join("repo");
    init_repo(&repo, "README.md", "doctor fixture\n");
    let usage = home.join(".local/state/mesimon/usage.json");
    std::fs::create_dir_all(usage.parent().unwrap()).unwrap();
    let claude = home.join("claude");
    let codex = home.join("codex");
    let calls = root.join("calls");
    for bin in [&claude, &codex] {
        std::fs::write(
            bin,
            r#"#!/bin/sh
echo "${0##*/} $*" >> "$HOME/../calls"
[ "$#" = 1 ] && [ "$1" = --version ] || exit 1
cat "$0.version"
"#,
        )
        .unwrap();
        std::fs::set_permissions(bin, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::write(claude.with_extension("version"), "2.1.353 (Claude Code)").unwrap();
    let version = codex.with_extension("version");
    std::fs::write(&version, "codex-cli 0.177.3 (build 4)").unwrap();
    let env = [("MESIMON_CLAUDE_BIN", claude.as_path()), ("MESIMON_CODEX_BIN", codex.as_path())];
    let run = |args: &[&str]| {
        let before = (tree_entries(&home), tree_entries(&repo), std::fs::read(&usage).ok());
        std::fs::write(&calls, "").unwrap();
        let result = run_mesimon(&repo, &home, &env, args);
        let called = std::fs::read_to_string(&calls).unwrap();
        if args.contains(&"agents") || !called.is_empty() {
            assert_eq!(called, "claude --version\ncodex --version\n");
        }
        assert_eq!(before, (tree_entries(&home), tree_entries(&repo), std::fs::read(&usage).ok()));
        result
    };
    let (code, out) = run(&["doctor", "agents"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("~/claude ∙ sign-in not checked"), "{out}");
    assert!(out.contains("~/codex ∙ sign-in not checked"));
    assert!(out.contains("run claude, then /login"));
    assert!(out.contains("run codex login"));
    assert!(out.contains("mesimon state compatibility codex 0.153.4"));
    let recap = "0 failures, 2 warnings:\n  WARN  codex evidence   measured on 0.153.4; 0.177.3 not yet measured\n  WARN  agy";
    assert!(out.contains(recap), "{out}");
    assert!(!out.contains(home.to_str().unwrap()));

    let mut snapshot = serde_json::json!({
        "schema_version": 1,
        "claude": {"problem": {"kind": "signed_out"}, "tried_at_ms": 10},
        "codex": {"reading": {"read_at_ms": 20}, "tried_at_ms": 20}
    });
    std::fs::write(&usage, snapshot.to_string()).unwrap();
    std::fs::write(&version, "  \n").unwrap();
    let (code, out) = run(&["doctor", "agents", "--verbose"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out.matches("sign-in not checked").count(), 1, "{out}");
    assert!(out.contains("codex ∙ sign-in not checked"));
    assert_eq!(out.matches("run claude, then /login").count(), 1);
    assert_eq!(
        out.matches("WARN  claude sign-in   last usage check reported signed out").count(),
        2
    );
    assert_eq!(
        out.matches("WARN  codex version    executable did not report a version").count(),
        2
    );
    assert_eq!(out.matches("installed version untested").count(), 2);
    assert!(out.ends_with("  advice for each is in its section above\n"));

    std::fs::write(&version, "codex-cli").unwrap();
    let (_, out) = run(&["doctor", "agents"]);
    assert_eq!(out.matches("installed version untested").count(), 2);
    assert!(!out.contains("codex-cli not yet measured"));
    let (code, out) = run(&["doctor", "environment"]);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("claude sign-in"));
    assert_eq!(run(&["doctor", "unknown-section"]).0, 2);

    let (code, only_codex) = run_mesimon(
        &repo,
        &home,
        &[("MESIMON_CODEX_BIN", &home.join("codex"))],
        &["doctor", "agents"],
    );
    assert_eq!(code, 0, "{only_codex}");
    assert!(
        only_codex.contains("default tier     codex")
            && only_codex.contains("the one agent installed"),
        "{only_codex}"
    );

    // The cache outlives an uninstall. Only the missing executable is actionable.
    let missing = home.join("missing");
    let (code, out) =
        run_mesimon(&repo, &home, &[("MESIMON_CLAUDE_BIN", &missing)], &["doctor", "agents"]);
    assert_eq!(code, 1, "{out}");
    assert_eq!(out.matches("FAIL  claude           ~/missing not found").count(), 2, "{out}");
    assert!(!out.contains(home.to_str().unwrap()));
    assert!(!out.contains("claude sign-in"));
    assert!(!out.contains("run claude, then /login"));

    snapshot["claude"] = serde_json::json!({"reading": {"read_at_ms": 30}, "tried_at_ms": 30});
    snapshot["codex"] = serde_json::json!({"problem": {"kind": "signed_out"}, "tried_at_ms": 40});
    std::fs::write(&usage, snapshot.to_string()).unwrap();
    let (_, out) = run(&["doctor", "agents"]);
    assert!(out.contains("~/claude ∙ sign-in not checked"));
    assert!(!out.contains("claude sign-in"));
    assert!(!out.contains("~/codex ∙ sign-in not checked"));
    assert_eq!(out.matches("WARN  codex sign-in").count(), 2);
    assert_eq!(out.matches("run codex login").count(), 1);

    snapshot["schema_version"] = serde_json::json!(999);
    for unusable in [snapshot.to_string(), "{".to_string()] {
        std::fs::write(&usage, unusable).unwrap();
        let (_, out) = run(&["doctor", "agents"]);
        assert_eq!(out.matches("sign-in not checked").count(), 2);
        assert!(!out.contains("reported signed out"));
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn doctor_reports_agy_binary_version_and_launch_files_without_mutating_anything() {
    let root = scratch("agy");
    let home = root.join("home");
    let repo = root.join("repo");
    std::fs::create_dir_all(&home).unwrap();
    init_repo(&repo, "README.md", "doctor fixture\n");

    let bin_dir = root.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let fake_agy = bin_dir.join("fake-agy");
    std::fs::write(&fake_agy, "#!/bin/sh\nprintf '1.5.13\\n'\n").unwrap();
    std::fs::set_permissions(&fake_agy, std::fs::Permissions::from_mode(0o700)).unwrap();

    let agy_home = home.join(".gemini/antigravity-cli");
    let before_home = tree_entries(&home);
    let before_repo = tree_entries(&repo);

    let (_, absent) = run_mesimon(&repo, &home, &[], &["doctor", "agents"]);
    for provider in ["agy", "codex"] {
        assert!(
            absent.lines().any(|line| line.split_whitespace().take(2).eq(["WARN", provider])
                && line.contains("optional provider unavailable")),
            "{absent}"
        );
    }

    // An installed agy has path and version rows.
    let (code, shown) = run_mesimon(
        &repo,
        &home,
        &[("MESIMON_AGY_BIN", &fake_agy), ("MESIMON_AGY_HOME", &agy_home)],
        &["doctor", "agents", "--verbose"],
    );
    // The only installed provider is the new-ticket pick.
    assert_eq!(code, 0, "{shown}");
    assert!(
        shown.contains("default tier     agy") && shown.contains("the one agent installed"),
        "{shown}"
    );
    assert!(shown.contains(&format!("ok    agy              {}", fake_agy.display())), "{shown}");
    assert!(shown.contains("ok    agy version      1.5.13"), "{shown}");

    // When the board selects agy and MESIMON_AGY_BIN is missing, doctor fails on agy.
    let board_paths = mesimon_daemon::Paths::for_repo(&repo).unwrap();
    std::fs::create_dir_all(board_paths.board_dir.join("board")).unwrap();
    let mut board = mesimon_core::board::Board::with_default_columns();
    board.agent_provider = mesimon_core::board::AgentProvider::Agy;
    mesimon_daemon::store::save_columns(&board_paths, &board).unwrap();

    let missing = bin_dir.join("no-such-agy");
    let (code, failed) = run_mesimon(
        &repo,
        &home,
        &[("MESIMON_AGY_BIN", &missing)],
        &["doctor", "agents", "--verbose"],
    );
    assert_eq!(code, 1, "{failed}");
    assert!(failed.contains("FAIL  agy"), "{failed}");
    assert!(failed.contains("selected for new sessions"), "{failed}");
    assert!(failed.contains("agy uses its native AGENTS.md and GEMINI.md loading"), "{failed}");

    // With a working MESIMON_AGY_BIN on an agy-selected board, `doctor agents` exits 0!
    let (code, green) =
        run_mesimon(&repo, &home, &[("MESIMON_AGY_BIN", &fake_agy)], &["doctor", "agents"]);
    assert_eq!(code, 0, "{green}");
    assert!(green.contains("ok    agy"), "{green}");
    assert!(green.contains("ok    agy version      1.5.13"), "{green}");

    // `doctor --mcp` names `<state>/agy/<session>/.agents/hooks.json`,
    // `<state>/agy/<session>.json`, `~/.gemini/`, and the agy write gate.
    let before_mcp_home = tree_entries(&home);
    let before_mcp_repo = tree_entries(&repo);
    let (code, mcp) = run_mesimon(&repo, &home, &[], &["doctor", "--mcp"]);
    assert_eq!(code, 0, "{mcp}");
    assert!(mcp.is_ascii(), "{mcp}");
    assert!(mcp.contains("Pressing w on the board answers Codex's hook screen and trusts all the hooks Codex lists."), "{mcp}");
    for needle in [
        "default_tools_approval_mode=\"approve\"",
        "/agy/<session>/.agents/hooks.json",
        "/agy/<session>.json",
        "/agy/<session>/.agents/mcp_config.json",
        "~/.gemini/",
        "write_to_file, write_file",
        // T-1644: the state root the gate guards, and the one exception.
        "/.local/state/mesimon   (global CROWN.md, tiers, links, team/device.toml)",
        "except this board's worktrees, the agent's own:",
        "/worktrees",
    ] {
        assert!(mcp.contains(needle), "doctor --mcp missing {needle:?}:\n{mcp}");
    }
    assert_eq!(tree_entries(&home), before_mcp_home, "doctor --mcp wrote under HOME");
    assert_eq!(tree_entries(&repo), before_mcp_repo, "doctor --mcp wrote under repo");
    assert!(!agy_home.exists(), "doctor touched ~/.gemini");
    assert_eq!(tree_entries(&home), before_home, "doctor wrote under HOME");
    let _ = before_repo;

    // `mesimon state compatibility agy <version>` reads the compiled manifest offline.
    let (code, compat) =
        run_mesimon(&repo, &home, &[], &["state", "compatibility", "agy", "1.5.13"]);
    assert_eq!(code, 0, "{compat}");
    let parsed: serde_json::Value = serde_json::from_str(&compat).unwrap();
    assert_eq!(parsed["provider"], "agy");
    assert_eq!(parsed["status"], "partially_observed");
    assert_eq!(parsed["auto_updates_at_launch"], true);

    let (code, unknown) =
        run_mesimon(&repo, &home, &[], &["state", "compatibility", "agy", "9.9.9"]);
    assert_eq!(code, 0, "{unknown}");
    let parsed: serde_json::Value = serde_json::from_str(&unknown).unwrap();
    assert_eq!(parsed["status"], "untested");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn doctor_reports_an_ignored_legacy_setting_without_retiring_it() {
    let root = scratch("legacy-crown");
    let home = root.join("home");
    let repo = root.join("repo");
    init_repo(&repo, "README.md", "doctor fixture\n");
    let path = repo.join(".mesimon/board/columns.toml");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let saved =
        "next_key = 1\ncrown_mode = \"supervised\"\n[[columns]]\nname = \"TODO\"\norder = \"a0\"\n";
    std::fs::write(&path, saved).unwrap();
    let (_, out) = run_mesimon(&repo, &home, &[], &["doctor", "agents", "--verbose"]);
    assert!(out.contains("columns.toml names a crown mode this build ignores"), "{out}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
    std::fs::remove_dir_all(root).unwrap();
}
