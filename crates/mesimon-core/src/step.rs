//! What kind of step an agent's tool call is (T-1467), for the ticket page's
//! shin to act out: reading, searching, running a command, running tests, or
//! handing work to a helper. Each provider names its calls its own way, so
//! each adapter maps its own names here; a command's text is read the same
//! way for all three. A call this cannot place has no kind, and the shin
//! types at its laptop as it always did.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Read,
    Search,
    Run,
    Test,
    Delegate,
}

/// A shell command line's kind: tests where any command in it runs a test
/// runner, else what its first real command does (a search, a read), else
/// a plain run. A `cd`, an `export` or a variable set before the command is
/// passed over, as are `time`, `timeout N`, `env` and `sudo` in front of it.
pub fn of_command(line: &str) -> StepKind {
    let parts: Vec<Vec<&str>> = line
        .split(|c| matches!(c, ';' | '|' | '&' | '\n'))
        .map(|part| program(part.split_whitespace().collect()))
        .filter(|words| !words.is_empty())
        .collect();
    if parts.iter().any(|w| runs_tests(w)) {
        return StepKind::Test;
    }
    let Some(first) = parts.iter().find(|w| !matches!(w[0], "cd" | "export" | "pushd" | "set"))
    else {
        return StepKind::Run;
    };
    match base(first[0]) {
        "rg" | "grep" | "egrep" | "fgrep" | "ag" | "ack" | "fd" | "find" | "locate" => {
            StepKind::Search
        }
        "cat" | "head" | "tail" | "less" | "more" | "bat" | "nl" | "wc" => StepKind::Read,
        "sed" if first.iter().any(|w| *w == "-n") && !first.iter().any(|w| w.starts_with("-i")) => {
            StepKind::Read
        }
        "ls" | "tree" => StepKind::Search,
        _ => StepKind::Run,
    }
}

/// The words of one command from its program on: leading `VAR=value`
/// settings and the wrappers that only run what follows are dropped.
fn program(mut words: Vec<&str>) -> Vec<&str> {
    loop {
        match words.first().copied() {
            Some(w) if is_assignment(w) => {
                words.remove(0);
            }
            Some("time" | "env" | "sudo" | "nice" | "exec" | "command") => {
                words.remove(0);
            }
            Some("timeout") => {
                words.remove(0);
                while words.first().is_some_and(|w| w.starts_with('-')) {
                    words.remove(0);
                }
                if !words.is_empty() {
                    words.remove(0);
                }
            }
            _ => return words,
        }
    }
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
    })
}

/// A path's last component: `/usr/bin/rg` is `rg`.
fn base(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// Whether these words run a test suite: a runner named for it, a build
/// tool's `test` verb, or this repository's own test wrapper.
fn runs_tests(words: &[&str]) -> bool {
    let prog = base(words[0]);
    let verb = |at: usize| words.get(at).copied().unwrap_or_default();
    // `python3 -B ci/test-run.py`, `python -m pytest`: the first word past
    // the flags.
    let after_flags = |from: usize| words.iter().skip(from).find(|w| !w.starts_with('-')).copied();
    match prog {
        "pytest" | "jest" | "vitest" | "mocha" | "rspec" | "phpunit" | "ctest" | "tox" | "nox" => {
            true
        }
        "cargo" => matches!(verb(1), "test" | "t" | "nextest" | "ut"),
        "go" | "deno" | "bun" | "mix" | "dotnet" | "swift" | "zig" => verb(1) == "test",
        "npm" | "pnpm" | "yarn" => {
            verb(1) == "test" || verb(1) == "t" || (verb(1) == "run" && verb(2).starts_with("test"))
        }
        "make" | "just" => verb(1).starts_with("test") || verb(1) == "check",
        "npx" | "bunx" => matches!(verb(1), "jest" | "vitest" | "mocha" | "playwright"),
        "python" | "python3" => after_flags(1).is_some_and(|w| base(w).contains("test")),
        _ => base(prog).starts_with("test") && prog.ends_with(".sh"),
    }
}

/// Claude Code's `tool_use` block: its tool's name, and for `Bash` its
/// command.
pub fn of_claude_tool(name: &str, input: Option<&Value>) -> Option<StepKind> {
    match name {
        "Read" | "NotebookRead" | "WebFetch" => Some(StepKind::Read),
        "Grep" | "Glob" | "LS" | "WebSearch" => Some(StepKind::Search),
        "Task" | "Agent" => Some(StepKind::Delegate),
        "Bash" => input
            .and_then(|i| i.get("command"))
            .and_then(Value::as_str)
            .map(of_command)
            .or(Some(StepKind::Run)),
        _ => None,
    }
}

/// A Codex app-server thread item (protocol v2, read from Codex 0.169's
/// generated schema): a command by the actions Codex itself parsed out of
/// it (`commandActions`: read, listFiles, search, unknown) and by its text
/// where it parsed none; a web search; a sub-agent spawned or at work.
pub fn of_codex_item(item: &Value) -> Option<StepKind> {
    match item.get("type").and_then(Value::as_str)? {
        "commandExecution" => {
            let actions: Vec<&str> = item
                .get("commandActions")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|x| x.get("type").and_then(Value::as_str)).collect())
                .unwrap_or_default();
            let text = item.get("command").and_then(Value::as_str).unwrap_or_default();
            let by_text = of_command(strip_shell(text));
            if by_text == StepKind::Test || actions.is_empty() || actions.contains(&"unknown") {
                return Some(by_text);
            }
            if actions.iter().all(|a| *a == "read") {
                Some(StepKind::Read)
            } else {
                Some(StepKind::Search)
            }
        }
        "webSearch" => Some(StepKind::Search),
        "imageView" => Some(StepKind::Read),
        "collabAgentToolCall" | "subAgentActivity" => Some(StepKind::Delegate),
        _ => None,
    }
}

/// Codex hands its commands to a shell as `bash -lc '<line>'`: the line.
fn strip_shell(text: &str) -> &str {
    for shell in ["bash -lc ", "/bin/bash -lc ", "zsh -lc ", "/bin/zsh -lc ", "sh -c ", "bash -c "]
    {
        if let Some(rest) = text.strip_prefix(shell) {
            return rest.trim_matches(|c| c == '\'' || c == '"');
        }
    }
    text
}

/// An agy (Antigravity CLI) tool call by its name, as agy 1.5's transcripts
/// write them: `read_file`, `run_command` with its `CommandLine`,
/// `search_web`, and its sub-agents.
pub fn of_agy_call(call: &Value) -> Option<StepKind> {
    match call.get("name").and_then(Value::as_str)? {
        "read_file" | "view_file" | "read_url_content" => Some(StepKind::Read),
        "search_web" | "grep_search" | "find_by_name" | "list_dir" => Some(StepKind::Search),
        "invoke_subagent" | "manage_subagents" => Some(StepKind::Delegate),
        "run_command" => call
            .get("args")
            .and_then(|a| a.get("CommandLine"))
            .and_then(Value::as_str)
            .map(of_command)
            .or(Some(StepKind::Run)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use StepKind::*;

    #[test]
    fn a_command_is_read_by_what_it_runs() {
        let cases = [
            ("cargo test -p mesimon-core --lib attention", Test),
            ("cd crates/x && cargo nextest run --workspace", Test),
            ("python3 -B ci/test-run.py -- cargo test -p mesimon --test agents", Test),
            ("RUST_LOG=debug timeout 600 cargo ut", Test),
            ("npm test", Test),
            ("pnpm run test:unit", Test),
            ("go test ./...", Test),
            ("python -m pytest -q tests/", Test),
            ("npx vitest run", Test),
            ("rg -n 'fn main' crates", Search),
            ("cd web && grep -rn foo .", Search),
            ("ls -la", Search),
            ("cat Cargo.toml", Read),
            ("sed -n 10,40p src/lib.rs", Read),
            ("sed -i 's/a/b/' f", Run),
            ("cargo build --workspace", Run),
            ("git status --short", Run),
            ("echo test", Run),
            ("", Run),
        ];
        for (line, want) in cases {
            assert_eq!(of_command(line), want, "{line:?}");
        }
    }

    #[test]
    fn claude_tools_by_name() {
        assert_eq!(of_claude_tool("Read", None), Some(Read));
        assert_eq!(of_claude_tool("Grep", None), Some(Search));
        assert_eq!(of_claude_tool("WebSearch", None), Some(Search));
        assert_eq!(of_claude_tool("Task", None), Some(Delegate));
        assert_eq!(of_claude_tool("Agent", None), Some(Delegate));
        assert_eq!(of_claude_tool("Bash", Some(&json!({"command": "cargo test"}))), Some(Test));
        assert_eq!(of_claude_tool("Bash", Some(&json!({"command": "make"}))), Some(Run));
        assert_eq!(of_claude_tool("Edit", None), None);
        assert_eq!(of_claude_tool("mcp__mesimon__get_ticket", None), None);
    }

    #[test]
    fn codex_items_by_type_and_parsed_actions() {
        let cmd = |command: &str, actions: Value| json!({"type": "commandExecution", "command": command, "commandActions": actions});
        let read = json!([{"type": "read", "command": "cat a", "name": "a", "path": "a"}]);
        let search = json!([{"type": "search", "command": "rg x", "query": "x", "path": null}]);
        let unknown = json!([{"type": "unknown", "command": "make"}]);
        assert_eq!(of_codex_item(&cmd("bash -lc 'cat a'", read)), Some(Read));
        assert_eq!(of_codex_item(&cmd("bash -lc 'rg x'", search)), Some(Search));
        assert_eq!(of_codex_item(&cmd("bash -lc make", unknown)), Some(Run));
        assert_eq!(of_codex_item(&cmd("bash -lc 'cargo test'", json!([]))), Some(Test));
        assert_eq!(of_codex_item(&json!({"type": "webSearch", "query": "q"})), Some(Search));
        assert_eq!(of_codex_item(&json!({"type": "collabAgentToolCall"})), Some(Delegate));
        assert_eq!(of_codex_item(&json!({"type": "subAgentActivity"})), Some(Delegate));
        assert_eq!(of_codex_item(&json!({"type": "fileChange"})), None);
        assert_eq!(of_codex_item(&json!({"type": "mcpToolCall"})), None);
    }

    #[test]
    fn agy_calls_by_name() {
        let call = |name: &str, args: Value| json!({"name": name, "args": args});
        assert_eq!(of_agy_call(&call("read_file", json!({"Path": "/a"}))), Some(Read));
        assert_eq!(
            of_agy_call(&call("run_command", json!({"CommandLine": "cargo test"}))),
            Some(Test)
        );
        assert_eq!(
            of_agy_call(&call("run_command", json!({"CommandLine": "rg foo"}))),
            Some(Search)
        );
        assert_eq!(of_agy_call(&call("search_web", json!({"query": "q"}))), Some(Search));
        assert_eq!(of_agy_call(&call("invoke_subagent", json!({}))), Some(Delegate));
        assert_eq!(of_agy_call(&call("edit_file", json!({}))), None);
    }
}
