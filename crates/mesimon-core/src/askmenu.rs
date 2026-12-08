//! The ask field's command menu (T-1761): each agent's built-in slash
//! commands as data, the order a typed name lists them in, and the Hebrew
//! layout read as the keys it sits on.
//!
//! The tables are mesimon's own, read off each provider's installed build
//! without starting it: Claude Code 2.1.337's command list (names, aliases,
//! hints and its words), Codex 0.173's built-in descriptions and dialogs,
//! agy 1.5.25's command list and the overlays measured on 1.5.17 (T-1502).
//! A command that is not here is still sent as it was typed: the menu
//! finds, it never refuses. Nothing here starts a provider or reads a file.

use crate::board::AgentProvider;

/// What a command takes after its name, where the menu can list it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choices {
    /// Nothing to list: its hint, if any, says what to write.
    None,
    /// The values the provider's own hint spells out (Claude's output
    /// styles: the ones its own list names).
    Fixed(&'static [&'static str]),
    /// The models the provider's own picker lists (`tier::ModelLists`).
    Models,
}

/// One built-in command of an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Builtin {
    pub name: &'static str,
    /// Other names the agent takes for it.
    pub aliases: &'static [&'static str],
    /// The agent's own hint for what follows the name, as it draws it.
    pub hint: &'static str,
    pub about: &'static str,
    /// It opens a screen of the agent's own, which the ticket page can
    /// neither draw whole nor answer: it is used in the agent's pane, which
    /// the person opens themselves.
    pub screen: bool,
    pub choices: Choices,
}

const fn cmd(name: &'static str, hint: &'static str, about: &'static str) -> Builtin {
    Builtin { name, aliases: &[], hint, about, screen: false, choices: Choices::None }
}

const fn also(b: Builtin, aliases: &'static [&'static str]) -> Builtin {
    Builtin { aliases, ..b }
}

const fn screen(b: Builtin) -> Builtin {
    Builtin { screen: true, ..b }
}

const fn choices(b: Builtin, choices: &'static [&'static str]) -> Builtin {
    Builtin { choices: Choices::Fixed(choices), ..b }
}

const ON_OFF: &[&str] = &["on", "off"];

/// Claude Code 2.1.337's built-ins, in the order its own list gives them
/// (`initialize`'s `commands`, `builtin: true`; its shorter menu words
/// where it has them). Left out: its internal entries (`__remote-workflow`,
/// `workflow-launch-exec`), removed and renamed ones (`agents`,
/// `extra-usage`), `heapdump`, the Design consent pair and `usage-credits`.
/// Its terminal-only commands (`resume`, `permissions`, `status` and the
/// rest) are not in that list, and what each opens could not be read
/// without starting one: they are left out until it is measured.
const CLAUDE: &[Builtin] = &[
    cmd("compact", "<optional custom summarization instructions>", "Free up context by summarizing the conversation so far"),
    also(cmd("clear", "[name]", "Start a new session with empty context; loops carry over, and the old one stays in /resume"), &["reset", "new"]),
    Builtin { choices: Choices::Models, ..cmd("model", "<model>", "Set the AI model for Claude Code") },
    choices(cmd("effort", "<low|medium|high|xhigh|max|auto>", "Set the model's effort level"), &["low", "medium", "high", "xhigh", "max", "auto"]),
    cmd("context", "", "Show current context usage"),
    also(cmd("usage", "", "Show session cost, plan usage, and what's contributing to your limits"), &["cost", "stats"]),
    also(cmd("config", "key=value", "Set a setting by key"), &["settings"]),
    choices(cmd("output-style", "[style]", "List output styles or switch to one"), &["default", "Proactive", "Concise", "Explanatory", "Learning"]),
    choices(cmd("fast", "[on|off]", "Toggle fast mode (Opus 5.5)"), ON_OFF),
    choices(cmd("focus", "[on|off]", "Toggle focus view: just your prompt, summary, and response"), ON_OFF),
    choices(cmd("advisor", "[fable|opus|sonnet|off]", "Let Claude consult a stronger model at key moments"), &["fable", "opus", "sonnet", "off"]),
    choices(cmd("autocompact", "[auto|<tokens>]", "Set how full the context gets before auto-summarizing"), &["auto"]),
    choices(cmd("color", "[red|blue|green|yellow|purple|orange|pink|cyan|default]", "Set the prompt bar color for this session"), &["red", "blue", "green", "yellow", "purple", "orange", "pink", "cyan", "default"]),
    choices(also(cmd("code-review", "[low|medium|high|xhigh|max|ultra] [--fix] [--comment] [<pr#>|<branch>|<path>]", "Review the current diff or a PR for bugs"), &["review"]), &["low", "medium", "high", "xhigh", "max", "ultra"]),
    cmd("simplify", "[<target>]", "Clean up the changed code without changing behavior"),
    cmd("security-review", "", "Complete a security review of the pending changes on the current branch"),
    cmd("ultrareview", "", "Start a cloud agent that finds and verifies bugs in your branch"),
    cmd("verify", "", "Try your change and report if it works"),
    cmd("debug", "[issue description]", "Turn on debug logging and investigate problems"),
    also(cmd("loop", "[interval] [prompt]", "Repeat a prompt or command on an interval (e.g. /loop 5m /foo)"), &["proactive"]),
    also(cmd("schedule", "", "Create and manage scheduled tasks that run in the cloud"), &["routines"]),
    cmd("batch", "<instruction>", "Plan a large change; background agents each open a PR"),
    cmd("goal", "", "Set a goal — keep working until the condition is met"),
    cmd("recap", "", "Generate a one-line session recap now"),
    also(cmd("rename", "[name]", "Rename the current conversation"), &["name"]),
    cmd("init", "", "Initialize a new CLAUDE.md file with codebase documentation"),
    choices(cmd("mcp", "[reconnect|enable|disable [<server>|all]]", "Manage MCP servers"), &["reconnect", "enable", "disable"]),
    cmd("reload-skills", "", "Pick up skills added or changed on disk during this session"),
    cmd("reload-plugins", "[--force]", "Activate pending plugin changes in the current session"),
    also(cmd("doctor", "[prompt-audit [<path>]]", "Health-check your setup and fix issues"), &["checkup"]),
    cmd("skill-doctor", "", "Show which loaded skills are unused and costing context"),
    cmd("insights", "", "Generate a report analyzing your Claude Code sessions"),
    also(cmd("list-agents", "", "List subagents, teammates, and other Claude sessions you can message"), &["peers"]),
    cmd("deep-research", "", "Deep research harness: fan-out web searches, verify claims, write a cited report"),
    cmd("update-config", "", "Change settings: hooks, permissions, environment variables"),
    cmd("fewer-permission-prompts", "", "Pre-approve safe read-only commands based on your usage"),
    cmd("auto-mode-setup", "", "Teach auto mode about your environment, plus optional rule tweaks"),
    cmd("claude-approvals", "[what to change or explain]", "Edit, explain, or tune a Claude Approvals policy file or classifier"),
    cmd("claude-api", "", "Build and debug apps that use the Claude API"),
    cmd("dataviz", "", "Chart and dashboard design guidance"),
    cmd("design-sync", "[<project hint>]", "Sync your design system to Claude Design"),
    cmd("run", "", "Launch this project's app to see your change working"),
    cmd("run-skill-generator", "", "Create a skill that knows how to run this project's app"),
    cmd("plugin-authoring", "", "Write a mod: a live pane, view or behaviour change in Claude Code"),
    cmd("workflow-authoring", "", "Load the reference for writing Workflow tool scripts"),
    cmd("import", "", "Import config from another AI coding agent"),
    cmd("team-onboarding", "", "Help teammates ramp on Claude Code with a guide from your usage"),
];

/// Codex 0.173's built-ins, each with the words its own menu draws (read
/// off the binary). Its dialogs mark the screens: `Select Model`, `Select
/// a review preset`, `Rename thread`, `Resume a previous session`, and
/// `/new`'s "Where should the new conversation run?" (T-1623). A skill is
/// `$name` in Codex, never `/name`: none is listed here.
const CODEX: &[Builtin] = &[
    screen(cmd("model", "", "choose what model and reasoning effort to use")),
    screen(cmd("new", "", "start a new chat during a conversation")),
    screen(cmd("resume", "", "resume a saved chat")),
    cmd("fork", "", "fork the current chat"),
    cmd("compact", "", "summarize conversation to prevent hitting the context limit"),
    cmd("plan", "", "switch to Plan mode"),
    screen(cmd("review", "", "review my current changes and find issues")),
    screen(cmd("rename", "", "rename the current thread")),
    cmd("init", "", "create an AGENTS.md file with instructions for Codex"),
    cmd("diff", "", "show git diff (including untracked files)"),
    cmd("mention", "", "mention a file"),
    cmd("status", "", "show current session configuration and token usage"),
];

/// agy 1.5.25's command list (its `available_commands`, its words, the
/// first sentence where it gives more),
/// `/clear` (T-1546), and the menus and viewers measured on 1.5.17 that own
/// every key while open (T-1502): those words are mesimon's, agy lists none.
const AGY: &[Builtin] = &[
    cmd("goal", "", "Run until the specified goal is completely finished."),
    cmd(
        "compact",
        "",
        "Compact the conversation now (summarize history to free up the context window).",
    ),
    cmd("clear", "", "Start a new conversation."),
    cmd("plan", "", "Plan carefully before executing a task."),
    cmd("schedule", "", "Run an instruction on a recurring schedule or as a one-time timer."),
    cmd("browser", "", "Invoke a browser agent for web tasks."),
    cmd("grill-me", "", "Interview me to align on a plan."),
    cmd("teamwork", "", "Invoke a team of agents to autonomously tackle large projects."),
    cmd(
        "learn",
        "",
        "Reflect on recent successes or corrections to capture reusable skills or rules.",
    ),
    cmd("boost", "", "Invoke the Boost multi-agent orchestrator for complex tasks."),
    cmd(
        "swarm",
        "",
        "(Preview & Quota Heavy) Run a swarm: several agents working in parallel on one task.",
    ),
    screen(cmd("model", "", "agy's model menu")),
    screen(cmd("resume", "", "agy's list of earlier conversations")),
    screen(cmd("config", "", "agy's settings menu")),
    screen(cmd("mcp", "", "agy's MCP servers")),
    screen(cmd("skills", "", "agy's skills menu")),
    screen(cmd("agents", "", "agy's agents menu")),
    screen(cmd("tasks", "", "agy's tasks menu")),
    screen(cmd("hooks", "", "agy's hooks menu")),
    screen(cmd("artifact", "", "agy's artifacts menu")),
];

/// An agent's built-in commands, in the order the menu lists them unfiltered.
pub fn builtins(provider: AgentProvider) -> &'static [Builtin] {
    match provider {
        AgentProvider::ClaudeCode => CLAUDE,
        AgentProvider::Codex => CODEX,
        AgentProvider::Agy => AGY,
    }
}

/// A letter as the key it sits on, lowercased: the Hebrew layout (SI-1452,
/// the person's) read as the Latin key under it, so `/בםצ` typed without
/// switching layout finds `/compact`. `'` sits on W and `/` on Q there.
/// Only for finding: the field still holds what was typed.
pub fn key_letter(c: char) -> char {
    match c {
        '/' => 'q',
        '\'' => 'w',
        'ק' => 'e',
        'ר' => 'r',
        'א' => 't',
        'ט' => 'y',
        'ו' => 'u',
        'ן' => 'i',
        'ם' => 'o',
        'פ' => 'p',
        'ש' => 'a',
        'ד' => 's',
        'ג' => 'd',
        'כ' => 'f',
        'ע' => 'g',
        'י' => 'h',
        'ח' => 'j',
        'ל' => 'k',
        'ך' => 'l',
        'ף' => ';',
        'ז' => 'z',
        'ס' => 'x',
        'ב' => 'c',
        'ה' => 'v',
        'נ' => 'b',
        'מ' => 'n',
        'צ' => 'm',
        'ת' => ',',
        'ץ' => '.',
        c => c.to_ascii_lowercase(),
    }
}

/// What a typed name finds by: each letter as its key.
pub fn as_keys(typed: &str) -> String {
    typed.chars().map(key_letter).collect()
}

/// One name a typed query found: where it sits in the list it came from
/// and which of its characters matched, for the menu to raise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub index: usize,
    pub at: Vec<usize>,
}

/// The names `query` finds, best first: names that begin with it, then
/// commands with an alias that begins with it (nothing raised), then
/// names that hold its letters in order, the earlier first letter first.
/// Ties keep the list's own order. `query` is matched as keys
/// ([`as_keys`]); an empty one finds every name in order.
pub fn find(query: &str, names: &[(&str, &[&str])]) -> Vec<Found> {
    let q: Vec<char> = as_keys(query).chars().collect();
    let mut found: Vec<(u8, usize, Found)> = names
        .iter()
        .enumerate()
        .filter_map(|(index, (name, aliases))| {
            let lower: Vec<char> = name.chars().map(|c| c.to_ascii_lowercase()).collect();
            if lower.starts_with(&q) {
                return Some((0, 0, Found { index, at: (0..q.len()).collect() }));
            }
            let alias = aliases.iter().any(|a| {
                a.chars().map(|c| c.to_ascii_lowercase()).collect::<Vec<_>>().starts_with(&q)
            });
            if alias {
                return Some((1, 0, Found { index, at: Vec::new() }));
            }
            let mut at = Vec::with_capacity(q.len());
            let mut want = q.iter().peekable();
            for (i, c) in lower.iter().enumerate() {
                if want.peek() == Some(&c) {
                    at.push(i);
                    want.next();
                }
            }
            want.peek().is_none().then(|| (2, at[0], Found { index, at }))
        })
        .collect();
    found.sort_by_key(|(tier, first, f)| (*tier, *first, f.index));
    found.into_iter().map(|(_, _, f)| f).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [AgentProvider; 3] =
        [AgentProvider::ClaudeCode, AgentProvider::Codex, AgentProvider::Agy];

    fn names(p: AgentProvider) -> Vec<(&'static str, &'static [&'static str])> {
        builtins(p).iter().map(|b| (b.name, b.aliases)).collect()
    }

    /// R1: a table holds each name once, no alias shadows a name, every name
    /// is what an agent's box takes after `/`, and no internal or retired
    /// entry of a provider's list gets in.
    #[test]
    fn every_table_is_clean() {
        let banned = ["__remote-workflow", "workflow-launch-exec", "agents", "extra-usage"];
        for p in ALL {
            let table = builtins(p);
            assert!(!table.is_empty(), "{p:?}");
            let mut seen = std::collections::BTreeSet::new();
            for b in table {
                for n in std::iter::once(&b.name).chain(b.aliases) {
                    assert!(seen.insert(*n), "{p:?}: {n} listed twice");
                    assert!(
                        !n.is_empty()
                            && n.chars()
                                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                        "{p:?}: {n} is not a command name"
                    );
                }
                assert!(!b.about.is_empty(), "{p:?}: {} has no words", b.name);
                assert!(!b.about.starts_with("(removed)") && !b.about.starts_with("Renamed"));
                if p == AgentProvider::ClaudeCode {
                    assert!(!banned.contains(&b.name), "internal entry {}", b.name);
                }
                if let Choices::Fixed(values) = b.choices {
                    assert!(!values.is_empty() && !b.hint.is_empty(), "{}", b.name);
                    // Claude's styles come from its own list of them, which
                    // its hint (`[style]`) does not spell out.
                    for v in values.iter().filter(|_| b.name != "output-style") {
                        assert!(b.hint.contains(v), "{}: {v} is not in its hint", b.name);
                    }
                }
            }
        }
    }

    /// Codex runs a skill as `$name`, and its `/` menu has no `skills`:
    /// nothing in its table may be one.
    #[test]
    fn codex_lists_no_skill_as_a_slash_command() {
        assert!(builtins(AgentProvider::Codex).iter().all(|b| b.name != "skills"));
    }

    #[test]
    fn a_prefix_comes_first_then_an_alias_then_letters_in_order() {
        let claude = names(AgentProvider::ClaudeCode);
        let first = |q: &str| claude[find(q, &claude)[0].index].0;
        assert_eq!(first("co"), "compact");
        assert_eq!(first("cl"), "clear");
        assert_eq!(first("mod"), "model");
        // Letters in order, not a prefix.
        let found = find("cct", &claude);
        assert_eq!(claude[found[0].index].0, "compact");
        assert_eq!(found[0].at, vec![0, 5, 6]);
        // An alias finds its command, nothing raised.
        let cost = find("cost", &claude);
        assert_eq!(claude[cost[0].index].0, "usage");
        assert!(cost[0].at.is_empty());
        // ...ahead of a name that only holds its letters in order:
        // `li[st]-[a]gen[ts]` (B2 of the review).
        let stats = find("stats", &claude);
        assert_eq!(claude[stats[0].index].0, "usage");
        assert!(stats.iter().any(|f| claude[f.index].0 == "list-agents"), "still listed");
        let sta: Vec<&str> = find("sta", &claude).iter().map(|f| claude[f.index].0).collect();
        let at = |n: &str| sta.iter().position(|x| *x == n).unwrap();
        assert!(at("usage") < at("list-agents"), "an alias prefix over a scattered name: {sta:?}");
        assert!(find("zzz", &claude).is_empty());
        assert_eq!(find("", &claude).len(), claude.len(), "nothing typed lists them all");
    }

    /// R5's core half: the Hebrew layout finds by key, `'` and `/` included.
    #[test]
    fn the_hebrew_layout_finds_by_key() {
        assert_eq!(as_keys("בםצפשבא"), "compact");
        assert_eq!(as_keys("רקהןק'"), "review");
        assert_eq!(as_keys("/"), "q");
        let claude = names(AgentProvider::ClaudeCode);
        assert_eq!(claude[find("בם", &claude)[0].index].0, "compact");
        let codex = names(AgentProvider::Codex);
        assert_eq!(codex[find("רקהןק'", &codex)[0].index].0, "review");
    }
}
