//! `mesimon gate` — the static deny-only deciding hook (D10, T-84, T-1238).
//!
//! Registered as a `PreToolUse` hook on `Edit`/`Write`/`NotebookEdit` for
//! Claude, `apply_patch` for Codex, or agy's file-write tools (`--provider
//! agy`), it refuses a structured write into a path mesimon owns and says
//! nothing about anything else. It is a separate subcommand from `mesimon hook`
//! on purpose:
//! the observer's invariant is that it NEVER writes stdout (stdout on several
//! hook events is injected straight into the agent's context), and teaching it
//! to sometimes emit a decision would put that invariant one refactor away
//! from being untrue.
//!
//! Three properties, in the order they matter:
//!
//! 1. **Deny or nothing.** `Verdict` has no `Allow` variant. mesimon can
//!    tighten what the user already permitted; it can never widen it. `"ask"`
//!    is never emitted either — it collapses to a deny in headless, which
//!    would turn "no opinion" into a silent refusal in exactly the background
//!    session path; on agy, `{}` or `{"decision":""}` also denies the call.
//! 2. **The decision is local and static.** The guarded roots arrive in argv
//!    (`<repo>/.mesimon`, the board's state dir, and since T-1644 the state
//!    root `~/.local/state/mesimon` that holds the machine's files);
//!    no daemon round trip is involved, so the gate is sub-millisecond on the
//!    agent's critical path and, more importantly, a dead daemon cannot make
//!    it fail open. Reporting the denial to the feed happens afterwards and is
//!    allowed to fail.
//! 3. **`Bash` / `run_command` is not hooked, and that is written down.** A
//!    structured file path is a real argument, so this check is exact. A
//!    command string is not, and any shape-matching pre-filter is an evasion
//!    hole (`D=.mesimon; sed -i ... $D/...`). The honest scope is: the tiers
//!    govern mesimon's tools and its structured writes, not the agent's shell.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use mesimon_core::verdict::{RuleId, Verdict};

/// Same hard self-abort as the observer: a hook wedged on a slow filesystem
/// must never be what stalls the agent.
const ABORT_MS: u64 = 500;
const WRITE_TIMEOUT_MS: u64 = 250;

pub fn run(args: &[String]) -> ! {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(ABORT_MS));
        std::process::exit(0);
    });
    let mut resolved = args.to_vec();
    if args.iter().any(|a| a == "--from-env") {
        for (key, variable) in [
            ("--session", "MESIMON_SESSION"),
            ("--sock", "MESIMON_HOOK_SOCK"),
            ("--deny-board", "MESIMON_GATE_BOARD"),
            ("--deny-state", "MESIMON_GATE_STATE"),
            ("--deny-root", "MESIMON_GATE_ROOT"),
            ("--allow", "MESIMON_GATE_ALLOW"),
        ] {
            if let Ok(value) = std::env::var(variable) {
                resolved.extend([key.into(), value]);
            }
        }
    }
    decide(&resolved);
    std::process::exit(0);
}

fn decide(args: &[String]) {
    // Read stdin to EOF before anything else — a short read EPIPEs the agent
    // on a large payload, and the payload carries the file list.
    let mut body = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut body);

    let payload: serde_json::Value =
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
    let cwd = payload.get("cwd").and_then(|c| c.as_str()).unwrap_or_default();
    if args.iter().any(|a| a == "--from-env")
        && payload["tool_name"] == "apply_patch"
        && !guard_context_complete(args)
    {
        // A stable trusted definition gets its roots from this invocation.
        // Losing that context cannot turn a protected write into no opinion.
        let out = serde_json::json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": "Mesimon write guard context is unavailable",
        }});
        let _ = std::io::stdout().write_all(out.to_string().as_bytes());
        return;
    }

    let mut roots = Vec::new();
    if let Some(p) = val(args, "--deny-board") {
        roots.push((RuleId::BoardDir, PathBuf::from(p)));
    }
    if let Some(p) = val(args, "--deny-state") {
        roots.push((RuleId::StateDir, PathBuf::from(p)));
    }
    // Last: the board's own state dir sits under it and names its own rule.
    if let Some(p) = val(args, "--deny-root") {
        roots.push((RuleId::StateRoot, PathBuf::from(p)));
    }
    let allow: Vec<PathBuf> = vals(args, "--allow").map(PathBuf::from).collect();

    let Some((rule, file_path)) = first_denied_path(&payload, args, cwd, &roots, &allow) else {
        return; // No opinion: ordinary writes and unrelated tools stay silent.
    };
    let verdict = Verdict::deny(rule);
    // `NoOpinion` writes NOTHING. Not `{}`, not `"ask"`, not a newline.
    let out = match val(args, "--provider") {
        Some("agy") => verdict.to_agy_hook_output(),
        _ => verdict.to_hook_output(),
    };
    let Some(out) = out else { return };
    if let Ok(s) = serde_json::to_string(&out) {
        let mut stdout = std::io::stdout();
        let _ = stdout.write_all(s.as_bytes());
        let _ = stdout.flush();
    }
    if let Verdict::Deny { rule, .. } = &verdict {
        report(args, *rule, file_path);
    }
}

/// The three roots every Codex launch has carried since T-1238, present and
/// absolute. `--deny-root` (T-1644) must be absolute when it is there; a seat
/// started before the binary that reads it has no `MESIMON_GATE_ROOT` and keeps
/// its two rules until its next launch or wake, as the hook set and agy do,
/// rather than losing every edit at an update.
fn guard_context_complete(args: &[String]) -> bool {
    ["--deny-board", "--deny-state", "--allow"]
        .iter()
        .all(|key| val(args, key).is_some_and(|root| Path::new(root).is_absolute()))
        && val(args, "--deny-root").is_none_or(|root| Path::new(root).is_absolute())
}

/// Normalize provider-specific structured writes before applying shared path
/// rules. Provider selection is explicit; legacy invocations remain Claude.
fn first_denied_path<'a>(
    payload: &'a serde_json::Value,
    args: &[String],
    cwd: &str,
    roots: &[(RuleId, PathBuf)],
    allow: &[PathBuf],
) -> Option<(RuleId, &'a str)> {
    structured_paths(payload, val(args, "--provider"))
        .into_iter()
        .find_map(|path| guarded_by(path, cwd, roots, allow).map(|rule| (rule, path)))
}

fn structured_paths<'a>(payload: &'a serde_json::Value, provider: Option<&str>) -> Vec<&'a str> {
    let input = &payload["tool_input"];
    match provider {
        Some("codex") if payload["tool_name"] == "apply_patch" => {
            input["command"].as_str().map(codex_patch_paths).unwrap_or_default()
        }
        Some("agy") => agy_structured_paths(payload),
        // `NotebookEdit` names its file `notebook_path` (T-577 found the
        // gate never judged one).
        None | Some("claude") => ["file_path", "notebook_path"]
            .into_iter()
            .filter_map(|key| input[key].as_str())
            .filter(|path| !path.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// agy's `PreToolUse` sends `toolCall: {name, args}` (protojson camelCase,
/// measured on 1.5.8–1.5.13). Cascade models name the destination `TargetFile`
/// (`write_to_file`, `replace_file_content`, `multi_replace_file_content`),
/// direct-tool models name it `Path` (`write_file`, `edit_file`, `delete_file`),
/// `sed_file` names it `target_file`, and notebook tools use `NotebookPath`,
/// `notebook_path` or `AbsolutePathUri` (`file://…`). Shell and read tools
/// never match the registered `PreToolUse` regex and are ignored here as well.
fn agy_structured_paths(payload: &serde_json::Value) -> Vec<&str> {
    const IGNORED_TOOLS: &[&str] = &[
        "run_command",
        "read_file",
        "view_file",
        "view_file_outline",
        "read_notebook",
        "list_dir",
        "list_directory",
        "grep_search",
        "code_search",
        "find_by_name",
    ];
    if payload["toolCall"]["name"].as_str().is_some_and(|name| IGNORED_TOOLS.contains(&name)) {
        return Vec::new();
    }
    let Some(args) =
        payload.get("toolCall").and_then(|call| call.get("args")).or_else(|| payload.get("args"))
    else {
        return Vec::new();
    };
    const KEYS: &[&str] = &[
        "Path",
        "TargetFile",
        "target_file",
        "NotebookPath",
        "notebook_path",
        "AbsolutePath",
        "AbsolutePathUri",
        "file_path",
        "path",
    ];
    let mut out = Vec::new();
    for key in KEYS {
        if let Some(raw) = args[key].as_str().filter(|s| !s.is_empty()) {
            out.push(raw);
            if let Some(stripped) = raw.strip_prefix("file://").filter(|s| !s.is_empty()) {
                out.push(stripped);
            }
        }
    }
    out
}

/// Codex 0.153.4's apply_patch grammar names paths in these four headers.
/// A rename writes its destination AND deletes its source. Patch content is
/// prefixed with '+', '-', or a space, so headers embedded in file contents
/// cannot become destinations. We do not parse shell commands or apply hunks;
/// Codex owns patch validity. Even an invalid patch may receive a denial when
/// it names a protected path. No early return may skip a later file header.
fn codex_patch_paths(patch: &str) -> Vec<&str> {
    const HEADERS: [&str; 4] =
        ["*** Add File: ", "*** Delete File: ", "*** Update File: ", "*** Move to: "];
    patch
        .lines()
        .filter_map(|line| HEADERS.iter().find_map(|header| line.strip_prefix(header)))
        // Codex trims path headers. Also inspect the literal spelling so a
        // future parser preserving surrounding spaces cannot evade the gate.
        .flat_map(|path| [path, path.trim()])
        .filter(|path| !path.is_empty())
        .collect()
}

/// Which rule a write lands under, if any.
///
/// Both sides are resolved before comparing, because on macOS `/tmp` is a
/// symlink to `/private/tmp` and a lexical comparison would miss every path
/// that reached the guarded tree by a different name. `..` is folded
/// lexically first, so `<repo>/src/../.mesimon/x` is caught even though no
/// component of it exists yet.
///
/// `allow` is checked first: a subtree inside a guarded root that is the
/// agent's own to write. Ticket worktrees live under the state dir, so
/// without it every edit in a worktree session was refused.
pub fn guarded_by(
    file_path: &str,
    cwd: &str,
    roots: &[(RuleId, PathBuf)],
    allow: &[PathBuf],
) -> Option<RuleId> {
    let mut p = PathBuf::from(file_path);
    if p.is_relative() && !cwd.is_empty() {
        p = PathBuf::from(cwd).join(p);
    }
    let target = resolve(&p);
    if allow.iter().any(|a| target.starts_with(resolve(a))) {
        return None;
    }
    roots.iter().find(|(_, root)| target.starts_with(resolve(root))).map(|(rule, _)| *rule)
}

/// Fold `.`/`..` lexically, then canonicalize the deepest ancestor that
/// exists and re-attach the rest. A file about to be created has no
/// canonical path of its own; its parent usually does.
fn resolve(p: &Path) -> PathBuf {
    let mut folded = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                folded.pop();
            }
            other => folded.push(other.as_os_str()),
        }
    }
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut probe = folded.clone();
    loop {
        if let Ok(real) = probe.canonicalize() {
            let mut out = real;
            for part in tail.iter().rev() {
                out.push(part);
            }
            return out;
        }
        let Some(name) = probe.file_name().map(|n| n.to_os_string()) else { return folded };
        tail.push(name);
        if !probe.pop() {
            return folded;
        }
    }
}

/// Tell the daemon a rule fired, so the denial reaches the activity feed.
/// Best-effort by design: this runs after the decision is already on stdout.
fn report(args: &[String], rule: RuleId, file_path: &str) {
    let (Some(sock), Some(session)) = (val(args, "--sock"), val(args, "--session")) else {
        return;
    };
    let Ok(mut stream) = UnixStream::connect(sock) else { return };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(WRITE_TIMEOUT_MS)));
    let header = serde_json::json!({
        "v": 1u32,
        "session": session,
        "event": "GateDenied",
        "reason": rule.tag(),
    });
    let Ok(mut buf) = serde_json::to_vec(&header) else { return };
    buf.push(b'\n');
    // The path, and nothing else. D11's rule is about prompt text; a refused
    // file path is the one fact the audit line exists to carry.
    if let Ok(p) = serde_json::to_vec(&serde_json::json!({ "file_path": file_path })) {
        buf.extend_from_slice(&p);
    }
    let _ = stream.write_all(&buf);
}

fn val<'a>(args: &'a [String], key: &'a str) -> Option<&'a str> {
    vals(args, key).next()
}

/// Every value of a repeatable flag, in argv order.
fn vals<'a>(args: &'a [String], key: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    args.windows(2).filter(move |w| w[0] == key).map(|w| w[1].as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codex_denial(patch: &str, dir: &Path) -> Option<(RuleId, String)> {
        let payload = serde_json::json!({
            "tool_name": "apply_patch",
            "tool_input": { "command": patch },
        });
        first_denied_path(
            &payload,
            &["--provider".into(), "codex".into()],
            &dir.join("repo").display().to_string(),
            &roots(dir),
            &[dir.join("state-root/abcd/worktrees")],
        )
        .map(|(rule, path)| (rule, path.to_owned()))
    }

    #[test]
    fn trusted_environment_hook_needs_all_absolute_guard_roots() {
        let args = [
            "--deny-board",
            "/repo/.mesimon",
            "--deny-state",
            "/state",
            "--allow",
            "/state/worktrees",
        ]
        .map(str::to_string);
        assert!(guard_context_complete(&args));
        assert!(!guard_context_complete(&args[..4]));
        let mut relative = args.clone();
        relative[1] = ".mesimon".into();
        assert!(!guard_context_complete(&relative));
        assert!(!guard_context_complete(&[]));

        // T-1644: the state root, absolute when present. A seat launched
        // before it existed (no `MESIMON_GATE_ROOT`) keeps its two rules; one
        // empty or relative is a malformed context, and refuses.
        let with_root = |root: &str| {
            let mut v = args.to_vec();
            v.extend(["--deny-root".to_string(), root.to_string()]);
            v
        };
        assert!(guard_context_complete(&with_root("/")));
        assert!(guard_context_complete(&with_root("/home/u/.local/state/mesimon")));
        assert!(!guard_context_complete(&with_root("")));
        assert!(!guard_context_complete(&with_root(".local/state/mesimon")));
        // A root alone is no context: the three roots are still required.
        assert!(!guard_context_complete(&["--deny-root".into(), "/state".into()]));
    }

    /// T-1644 (T-1573 S0, R14): the machine's files beside every board's
    /// state dir are refused on every provider's structured write, while this
    /// board's worktrees (nested-repository legs included, T-368) stay the
    /// agent's own and the board's own state dir keeps its own rule.
    #[test]
    fn the_state_root_is_guarded_on_every_provider() {
        let d = tmp();
        for dir in [
            "state-root/team",
            "state-root/abcd/worktrees/T-1/api/src",
            "state-root/ef01/worktrees/T-2",
        ] {
            std::fs::create_dir_all(d.join(dir)).unwrap();
        }
        let allow = [d.join("state-root/abcd/worktrees")];
        let cwd = d.join("repo").display().to_string();
        let judge = |provider: &str, path: &str| {
            let payload = match provider {
                "codex" => serde_json::json!({
                    "tool_name": "apply_patch",
                    "tool_input": {"command": format!("*** Begin Patch\n*** Add File: {path}\n+x\n*** End Patch")},
                }),
                "agy" => serde_json::json!({
                    "toolCall": {"name": "write_file", "args": {"Path": path}},
                }),
                _ => serde_json::json!({"tool_name": "Write", "tool_input": {"file_path": path}}),
            };
            first_denied_path(
                &payload,
                &["--provider".into(), provider.into()],
                &cwd,
                &roots(&d),
                &allow,
            )
            .map(|(rule, _)| rule)
        };
        let at = |p: &str| d.join(p).display().to_string();
        for provider in ["claude", "codex", "agy"] {
            for machine in
                ["CROWN.md", "tiers.toml", "links.toml", "prefs.json", "team/device.toml"]
            {
                assert_eq!(
                    judge(provider, &at(&format!("state-root/{machine}"))),
                    Some(RuleId::StateRoot),
                    "{provider} {machine}"
                );
            }
            // Another board's state, its worktrees included: only this
            // board's worktrees are exempt.
            assert_eq!(
                judge(provider, &at("state-root/ef01/worktrees/T-2/x.rs")),
                Some(RuleId::StateRoot),
                "{provider} other board"
            );
            // This board's own state keeps its own, more specific rule.
            assert_eq!(
                judge(provider, &at("state-root/abcd/sessions.json")),
                Some(RuleId::StateDir),
                "{provider} state dir"
            );
            for own in [
                "state-root/abcd/worktrees/T-1/src/x.rs",
                "state-root/abcd/worktrees/T-1/api/src/x.rs",
            ] {
                assert_eq!(judge(provider, &at(own)), None, "{provider} {own}");
            }
            assert_eq!(judge(provider, &at("repo/src/main.rs")), None, "{provider} source");
            assert_eq!(
                judge(provider, &at("state-root/abcd/../CROWN.md")),
                Some(RuleId::StateRoot),
                "{provider} dot-dot"
            );
        }
        let v = Verdict::deny(RuleId::StateRoot);
        assert_eq!(
            v.to_agy_hook_output().unwrap(),
            serde_json::json!({"decision": "deny", "reason": RuleId::StateRoot.reason()})
        );
        assert_eq!(
            v.to_hook_output().unwrap()["hookSpecificOutput"]["permissionDecisionReason"],
            RuleId::StateRoot.reason()
        );
    }

    #[test]
    fn codex_checks_later_files_after_an_ordinary_edit() {
        let d = tmp();
        let patch = "*** Begin Patch\n*** Add File: src/new.rs\n+ordinary\n\
            *** Update File: .mesimon/board/columns.toml\n@@\n-old\n+new\n*** End Patch";
        let (rule, path) = codex_denial(patch, &d).unwrap();
        assert_eq!(rule, RuleId::BoardDir);
        assert_eq!(path, ".mesimon/board/columns.toml");
        assert_eq!(
            Verdict::deny(rule).to_hook_output().unwrap(),
            serde_json::json!({"hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": rule.reason(),
            }})
        );
    }

    #[test]
    fn codex_checks_deletions_and_both_rename_paths() {
        let d = tmp();
        for operation in [
            "*** Delete File: .mesimon/board/columns.toml",
            "*** Update File: src/main.rs\n*** Move to: .mesimon/board/columns.toml\n@@\n-a\n+b",
            "*** Update File: .mesimon/board/columns.toml\n*** Move to: src/main.rs\n@@\n-a\n+b",
            "*** Add File: src/../.mesimon/board/columns.toml\n+x",
            "*** Add File:  .mesimon/board/columns.toml  \n+x",
        ] {
            let patch = format!("*** Begin Patch\n{operation}\n*** End Patch");
            assert_eq!(codex_denial(&patch, &d).unwrap().0, RuleId::BoardDir, "{operation}");
        }
    }

    #[test]
    fn codex_preserves_worktree_allowlist_and_checks_state_beside_it() {
        let d = tmp();
        let allowed = d.join("state-root/abcd/worktrees/T-1/src/new.rs");
        let patch =
            format!("*** Begin Patch\n*** Add File: {}\n+x\n*** End Patch", allowed.display());
        assert!(codex_denial(&patch, &d).is_none());
        let patch = format!(
            "*** Begin Patch\n*** Add File: {}\n+x\n*** Delete File: {}\n*** End Patch",
            allowed.display(),
            d.join("state-root/abcd/sessions.json").display(),
        );
        assert_eq!(codex_denial(&patch, &d).unwrap().0, RuleId::StateDir);
    }

    #[test]
    fn codex_checks_symlink_destinations() {
        let d = tmp();
        let link = d.join("repo/src").join(format!("guard-link-{}", uuid::Uuid::new_v4()));
        std::os::unix::fs::symlink(d.join("repo/.mesimon"), &link).unwrap();
        let patch = format!(
            "*** Begin Patch\n*** Add File: {}/new.toml\n+x\n*** End Patch",
            link.display(),
        );
        let denial = codex_denial(&patch, &d);
        std::fs::remove_file(link).unwrap();
        assert_eq!(denial.unwrap().0, RuleId::BoardDir);
    }

    #[test]
    fn codex_patch_content_cannot_masquerade_as_a_path_header() {
        let d = tmp();
        let patch = concat!(
            "*** Begin Patch\r\n*** Update File: src/main.rs\r\n@@\r\n",
            "+*** Add File: .mesimon/board/columns.toml\r\n",
            "-*** Delete File: .mesimon/board/columns.toml\r\n",
            " *** Move to: .mesimon/board/columns.toml\r\n*** End Patch\r\n",
        );
        assert!(codex_denial(patch, &d).is_none());
        assert!(codex_denial("*** Begin Patch\n*** Add File: \n+x\n*** End Patch", &d).is_none());
    }

    #[test]
    fn provider_is_explicit_and_codex_never_parses_shell_input() {
        let payload = serde_json::json!({
            "tool_name": "apply_patch",
            "tool_input": {"command": "*** Begin Patch\n*** Delete File: .mesimon/a\n*** End Patch"},
        });
        assert!(structured_paths(&payload, None).is_empty());
        assert!(structured_paths(&payload, Some("claude")).is_empty());
        assert!(!structured_paths(&payload, Some("codex")).is_empty());
        let mut shell = payload;
        shell["tool_name"] = serde_json::json!("Bash");
        assert!(structured_paths(&shell, Some("codex")).is_empty());
        let notebook = serde_json::json!({"tool_name": "NotebookEdit",
            "tool_input": {"notebook_path": ".mesimon/a.ipynb", "new_source": "x"}});
        assert_eq!(structured_paths(&notebook, None), vec![".mesimon/a.ipynb"]);
        let legacy = serde_json::json!({"tool_input": {"file_path": ".mesimon/a"}});
        assert_eq!(structured_paths(&legacy, None), vec![".mesimon/a"]);
        assert_eq!(structured_paths(&legacy, Some("claude")), vec![".mesimon/a"]);
        assert!(structured_paths(&legacy, Some("codex")).is_empty());
        assert!(structured_paths(&legacy, Some("agy")).is_empty());
    }

    #[test]
    fn agy_judges_every_write_tool_denies_session_folder_and_allows_worktree() {
        let d = tmp();
        std::fs::create_dir_all(d.join("state-root/abcd/agy/s1/.agents")).unwrap();
        std::fs::create_dir_all(d.join("state-root/abcd/worktrees/T-1/src")).unwrap();
        let allow = [d.join("state-root/abcd/worktrees")];
        let cwd = d.join("repo").display().to_string();
        let judge = |tool: &str, args: serde_json::Value| {
            let payload = serde_json::json!({
                "hookEventName": "PreToolUse",
                "cwd": cwd,
                "toolCall": { "id": "call_1", "name": tool, "args": args },
            });
            first_denied_path(
                &payload,
                &["--provider".into(), "agy".into()],
                &cwd,
                &roots(&d),
                &allow,
            )
            .map(|(rule, path)| (rule, path.to_owned()))
        };

        for (tool, key) in [
            ("write_file", "Path"),
            ("edit_file", "Path"),
            ("delete_file", "Path"),
            ("write_to_file", "TargetFile"),
            ("replace_file_content", "TargetFile"),
            ("multi_replace_file_content", "TargetFile"),
            ("sed_file", "target_file"),
            ("notebook_edit", "NotebookPath"),
            ("notebook_edit", "notebook_path"),
        ] {
            let board = serde_json::json!({ key: ".mesimon/board/columns.toml" });
            let (rule, _) = judge(tool, board).unwrap_or_else(|| panic!("{tool} {key}"));
            assert_eq!(rule, RuleId::BoardDir, "{tool} {key}");
            assert_eq!(
                Verdict::deny(rule).to_agy_hook_output().unwrap(),
                serde_json::json!({"decision": "deny", "reason": rule.reason()})
            );

            // `--add-dir` puts the session folder in agy's workspace, but `--allow`
            // exempts `state/worktrees` alone: structured edits to the session's
            // own hooks or settings file hit `StateDir`.
            let own_hooks =
                d.join("state-root/abcd/agy/s1/.agents/hooks.json").display().to_string();
            assert_eq!(
                judge(tool, serde_json::json!({ key: own_hooks })).unwrap().0,
                RuleId::StateDir
            );
            let own_settings = d.join("state-root/abcd/agy/s1.json").display().to_string();
            assert_eq!(
                judge(tool, serde_json::json!({ key: own_settings })).unwrap().0,
                RuleId::StateDir
            );

            // Ordinary source and managed worktrees produce `None` (0 bytes on stdout).
            assert!(judge(tool, serde_json::json!({ key: "src/main.rs" })).is_none());
            let wt = d.join("state-root/abcd/worktrees/T-1/src/lib.rs").display().to_string();
            assert!(judge(tool, serde_json::json!({ key: wt })).is_none());
        }

        // `edit_notebook` passes `AbsolutePathUri` (`file://...`).
        let uri = format!("file://{}", d.join("repo/.mesimon/board/x.ipynb").display());
        assert_eq!(
            judge("edit_notebook", serde_json::json!({"AbsolutePathUri": uri})).unwrap().0,
            RuleId::BoardDir
        );

        // Shell and read tools are never parsed as writes, and agy payloads stay
        // inert unless `--provider agy` is selected.
        assert!(
            judge("run_command", serde_json::json!({"CommandLine": "rm -rf .mesimon"})).is_none()
        );
        assert!(judge("read_file", serde_json::json!({"Path": ".mesimon/board/columns.toml"}))
            .is_none());
        let agy_payload = serde_json::json!({
            "toolCall": { "name": "write_file", "args": { "Path": ".mesimon/board/columns.toml" } }
        });
        assert!(structured_paths(&agy_payload, None).is_empty());
        assert!(structured_paths(&agy_payload, Some("claude")).is_empty());
        assert!(structured_paths(&agy_payload, Some("codex")).is_empty());
    }

    /// The three roots as the daemon passes them: the board, this board's
    /// state dir, and the state root above it, in their own subtree so the
    /// root never covers the repo.
    fn roots(dir: &Path) -> Vec<(RuleId, PathBuf)> {
        vec![
            (RuleId::BoardDir, dir.join("repo/.mesimon")),
            (RuleId::StateDir, dir.join("state-root/abcd")),
            (RuleId::StateRoot, dir.join("state-root")),
        ]
    }

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("msmn-gate-{}", std::process::id()));
        std::fs::create_dir_all(d.join("repo/.mesimon/board/tickets")).unwrap();
        std::fs::create_dir_all(d.join("repo/src")).unwrap();
        std::fs::create_dir_all(d.join("state-root/abcd/hooks")).unwrap();
        d
    }

    #[test]
    fn a_board_write_is_denied() {
        let d = tmp();
        let p = d.join("repo/.mesimon/board/tickets/T-1/ticket.toml");
        assert_eq!(
            guarded_by(&p.display().to_string(), "", &roots(&d), &[]),
            Some(RuleId::BoardDir)
        );
    }

    #[test]
    fn a_state_write_is_denied() {
        let d = tmp();
        let p = d.join("state-root/abcd/sessions.json");
        assert_eq!(
            guarded_by(&p.display().to_string(), "", &roots(&d), &[]),
            Some(RuleId::StateDir)
        );
    }

    /// The common case, and the one that must stay fast and quiet: ordinary
    /// source edits get no opinion at all.
    #[test]
    fn ordinary_source_is_untouched() {
        let d = tmp();
        let p = d.join("repo/src/main.rs");
        assert_eq!(guarded_by(&p.display().to_string(), "", &roots(&d), &[]), None);
    }

    /// `<repo>/src/../.mesimon/x` names a guarded file by a path in which no
    /// component of the guarded part exists yet.
    #[test]
    fn dot_dot_cannot_walk_in_sideways() {
        let d = tmp();
        let p = d.join("repo/src/../.mesimon/board/columns.toml");
        assert_eq!(
            guarded_by(&p.display().to_string(), "", &roots(&d), &[]),
            Some(RuleId::BoardDir)
        );
    }

    /// A relative `file_path` is resolved against the payload's `cwd`, which
    /// is what a session running inside its own worktree actually sends.
    #[test]
    fn a_relative_path_resolves_against_cwd() {
        let d = tmp();
        let cwd = d.join("repo");
        assert_eq!(
            guarded_by(".mesimon/board/columns.toml", &cwd.display().to_string(), &roots(&d), &[]),
            Some(RuleId::BoardDir)
        );
        assert_eq!(guarded_by("src/main.rs", &cwd.display().to_string(), &roots(&d), &[]), None);
    }

    /// A file that does not exist yet still resolves: Write creates files, and
    /// a gate that only caught edits to existing files would catch nothing on
    /// the first attempt.
    #[test]
    fn a_file_that_does_not_exist_yet_is_still_judged() {
        let d = tmp();
        let p = d.join("repo/.mesimon/board/tickets/T-9/ticket.toml");
        assert!(!p.exists());
        assert_eq!(
            guarded_by(&p.display().to_string(), "", &roots(&d), &[]),
            Some(RuleId::BoardDir)
        );
    }

    /// A directory whose name merely starts with a guarded root's name is not
    /// under it. `starts_with` on `Path` is component-wise, and this is the
    /// test that says so on purpose.
    #[test]
    fn a_sibling_with_a_shared_prefix_is_not_guarded() {
        let d = tmp();
        std::fs::create_dir_all(d.join("repo/.mesimon-notes")).unwrap();
        let p = d.join("repo/.mesimon-notes/x.md");
        assert_eq!(guarded_by(&p.display().to_string(), "", &roots(&d), &[]), None);
    }

    #[test]
    fn no_roots_means_no_opinion() {
        assert_eq!(guarded_by("/anything/at/all", "", &[], &[]), None);
    }

    /// Ticket worktrees are provisioned UNDER the state dir. The gate must
    /// let the agent edit its own checkout, or a worktree session cannot
    /// write a single file.
    #[test]
    fn a_worktree_under_the_state_dir_is_the_agents_own() {
        let d = tmp();
        std::fs::create_dir_all(d.join("state-root/abcd/worktrees/T-1-x/src")).unwrap();
        let allow = vec![d.join("state-root/abcd/worktrees")];
        let p = d.join("state-root/abcd/worktrees/T-1-x/src/main.rs");
        assert_eq!(guarded_by(&p.display().to_string(), "", &roots(&d), &allow), None);
        // The exemption is the worktrees subtree and nothing beside it.
        let s = d.join("state-root/abcd/sessions.json");
        assert_eq!(
            guarded_by(&s.display().to_string(), "", &roots(&d), &allow),
            Some(RuleId::StateDir)
        );
    }
}
