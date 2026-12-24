//! The road a Claude session's events and mesimon's commands travel (T-574).
//!
//! Claude Code reports to mesimon through the generated hook set (`hooks`,
//! a settings file of commands that exec `mesimon hook`) and, from 2.1.287,
//! can also through a mod laid by the daemon and loaded with `--plugin-dir`
//! (`mod`, T-573's measurements). Phase 1 runs the mod in SHADOW: it relays
//! every hook-set event as a frame marked `road: mod`, the daemon pairs it
//! with the hook set's frame and says when they disagree, and only the hook
//! set's frame is ingested. The road is `auto` (T-588): the mod wherever the
//! Claude Code is new enough and the laid mod validates, the hook set
//! otherwise. Codex has no mods and ignores all of it.
//!
//! Down the other way, the daemon addresses [`ModFrame`]s to one session's
//! mod; `mesimon mod-bridge`, spawned by the mod, long-polls them off
//! `orch.sock` and prints each as one NDJSON line the mod reads. Since T-575
//! a prompt for a mod session goes down as a `submit`, and since T-576 a
//! question's answer as an `answer`: the turn roads, which no longer read a
//! screen or type into one.

use serde::{Deserialize, Serialize};

/// What a launch got: the road its session reports on. Recorded on the
/// session (`SessionRecord::road`): on the mod a launch since T-577 passes
/// no hook set, and its frames are the mod's alone
/// (`SessionRecord::frames_by_mod`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Road {
    #[default]
    Hooks,
    Mod,
}

impl Road {
    pub fn is_hooks(&self) -> bool {
        *self == Road::Hooks
    }

    pub fn word(self) -> &'static str {
        match self {
            Road::Hooks => "hooks",
            Road::Mod => "mod",
        }
    }

    /// A frame header's `road`: absent or `hooks` is the hook set, `mod` the
    /// mod. Any other word is a frame from a build that knows a road this one
    /// does not; `None`, and the frame is dropped rather than ingested twice.
    pub fn from_header(word: Option<&str>) -> Option<Road> {
        match word {
            None | Some("hooks") => Some(Road::Hooks),
            Some("mod") => Some(Road::Mod),
            Some(_) => None,
        }
    }
}

/// Which road a Claude launch asks for. Every launch asks `Auto` (T-588):
/// the mod when the Claude Code on PATH is new enough and `claude plugin
/// validate` passes on the laid mod, the hook set otherwise. The seam
/// `MESIMON_CLAUDE_ROAD` names one of the three words, for the tests alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RoadPref {
    Hooks,
    #[default]
    Auto,
    Mod,
}

impl RoadPref {
    pub const ALL: [RoadPref; 3] = [RoadPref::Hooks, RoadPref::Auto, RoadPref::Mod];

    pub fn word(self) -> &'static str {
        match self {
            RoadPref::Hooks => "hooks",
            RoadPref::Auto => "auto",
            RoadPref::Mod => "mod",
        }
    }

    pub fn from_word(word: &str) -> Option<RoadPref> {
        RoadPref::ALL.into_iter().find(|p| p.word() == word)
    }
}

/// The oldest Claude Code that loads mods (T-573: "mods require Claude Code
/// v2.1.287 or later").
pub const MOD_FLOOR: (u32, u32, u32) = (2, 1, 287);

/// `claude --version`'s answer as numbers: its first `x.y.z` token, as in
/// `2.1.287 (Claude Code)`.
pub fn parse_claude_version(out: &str) -> Option<(u32, u32, u32)> {
    let token = out.split_whitespace().next()?;
    let mut parts = token.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((major, minor, patch))
}

/// Whether that version loads mods.
pub fn has_mods(version: (u32, u32, u32)) -> bool {
    version >= MOD_FLOOR
}

/// Whether a native launch (T-658) hears a compaction, by the
/// Claude Code it runs (T-1069): whether that release's security default,
/// where it is seated, hands `session.compact` past a person's plugins. Read
/// off the binary (its registration table), not off a managed machine, in
/// the darwin-arm64 build of every release npm has from the mod floor to
/// [`COMPACT_READ_THROUGH`]; 2.1.297 and 2.1.298 were never published, and a
/// release past the last one read is not known. Where it is passed over, no
/// compaction is heard, a typed `/compact` included (T-1297).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeCompaction {
    /// 2.1.287 to 2.1.296: `session.compact` reaches the mod.
    Heard,
    /// 2.1.299 to 2.1.312: it does not, beside every `classic.*` event.
    PassedOver,
    /// Not read: whether it does is unknown.
    Unread,
}

/// The newest release read whose security default lets `session.compact`
/// through to a person's mod.
pub const COMPACT_HEARD_THROUGH: (u32, u32, u32) = (2, 1, 296);
/// The oldest release read whose security default passes it over.
pub const COMPACT_PASSED_OVER_FROM: (u32, u32, u32) = (2, 1, 299);
/// The newest release read at all.
pub const COMPACT_READ_THROUGH: (u32, u32, u32) = (2, 1, 312);

/// What a native launch on that version hears of a compaction.
pub fn native_compaction(version: (u32, u32, u32)) -> NativeCompaction {
    if (MOD_FLOOR..=COMPACT_HEARD_THROUGH).contains(&version) {
        NativeCompaction::Heard
    } else if (COMPACT_PASSED_OVER_FROM..=COMPACT_READ_THROUGH).contains(&version) {
        NativeCompaction::PassedOver
    } else {
        NativeCompaction::Unread
    }
}

/// The hook-set events the mod relays, by the names `mesimon hook` sends for
/// a Claude session: on the mod road (T-577) the frames ingest reads, in
/// place of the hook set's. Never `PaneDied` (tmux's, the one exit signal
/// on both roads), `GateDenied` (the gate's report), `RemotePermission`
/// (`mesimon approve`'s, which the mod runs as the hook set did) or the
/// mod's own reports. The daemon's unit test holds this list to the hook
/// set's and to the mod's `register.ts`.
pub const RELAYED_EVENTS: [&str; 18] = [
    "SessionStart",
    "SessionEnd",
    "StopFailure",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "UserPromptSubmit",
    "Stop",
    "SubagentStart",
    "SubagentStop",
    "TeammateIdle",
    "PermissionRequest",
    "PermissionDenied",
    "Notification",
    "Elicitation",
    "ElicitationResult",
    "PreCompact",
    "PostCompact",
];

/// The subset of [`RELAYED_EVENTS`] the mod builds from Claude Code's native
/// events under `MESIMON_MOD_NATIVE=1` (T-657), for a Team or Enterprise
/// account whose security default keeps every classic event from a person's
/// mod (T-650, T-651). Same names, same shapes, so ingest reads them
/// unchanged; `SessionStart` carries `session_id` and `cwd` and no
/// `transcript_path` (the daemon finds the file by id), and a `StopFailure`
/// comes with `error: "unknown"` and `native: true` (the class is the
/// transcript's). Not here, by design: `PermissionRequest` (a one-entry hook
/// set rides beside the mod on that road, two-sided where a `tool.check`
/// held for the phone would hold the dialog undrawn), `PermissionDenied`,
/// `Notification`, `Elicitation` and `ElicitationResult` (nothing native
/// stands for them). The daemon's unit test holds this list to `register.ts`.
pub const NATIVE_EVENTS: [&str; 13] = [
    "SessionStart",
    "SessionEnd",
    "StopFailure",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "UserPromptSubmit",
    "Stop",
    "SubagentStart",
    "SubagentStop",
    "TeammateIdle",
    "PreCompact",
    "PostCompact",
];

/// The event the mod answers a [`ModCommand::Ping`] with, relayed through
/// `mesimon hook --road mod` with the ping's id as its reason: the round trip
/// daemon → bridge → mod → hook.sock, whole.
pub const MOD_PONG: &str = "ModPong";

/// The event the mod reports a [`ModCommand::Submit`]'s end with (T-575),
/// relayed with the frame's id as its reason: `{ "outcome": "entered" }`
/// when the prompt entered the session. A submit made mid-turn is held to
/// the running turn's end and runs as a turn of its own, and its promise
/// resolves only then, as that turn starts (2.1.309, T-934: +9,555 ms after
/// the first turn's `Stop`), so `entered` is that start, never the queueing
/// (T-938). `"dropped"` with the engine's `reason` when a
/// hook beneath refused it, `"rejected"` with the `error` when the call
/// threw. The ack is still `UserPromptSubmit`, which a mod's submit fires as
/// a typed prompt does (T-573 row 2), and reaches the daemon some 10 ms
/// before this report (T-2077).
pub const MOD_SUBMIT: &str = "ModSubmit";

/// The event the mod reports a [`ModCommand::Fill`]'s end with (T-601),
/// relayed with the frame's id as its reason: `{ "outcome": "filled" }` when
/// the words stand in the session's empty composer, for the daemon's
/// send-now keys; `"refused"` with the `reason` when they do not: `draft`,
/// the person's own words were in the box, which a fill would replace;
/// `dialog` or `no_composer`, the engine's refusals; or the `error` the call
/// threw. The ack is still `UserPromptSubmit`; the native road relays none for
/// words read inside a running turn, and there the box read empty after the
/// key is the ack (T-2077).
pub const MOD_FILL: &str = "ModFill";

/// The event the mod reports a held question's end with (T-576), its
/// outcome as the reason and a `PostToolUse`-shaped body (`tool_name`,
/// `tool_use_id`, `tool_input`, and for `answered` the `tool_response`
/// the mod returned): `answered` when the daemon's [`ModCommand::Answer`]
/// closed the dialog (no `PostToolUse` fires then: the engine's own path
/// was aborted, T-573 row 3), `declined` when the person refused the native
/// dialog (the tool's error result: no hook fires for it either), and
/// `nothing_held` when an answer came for a question the person had already
/// answered or refused.
pub const MOD_ANSWER: &str = "ModAnswer";

/// The event the mod reports reads of its pane variables that failed with
/// (T-594), relayed by the first read that succeeds after them, `recovered`
/// as the reason and `{ "reads", "error", "at" }` as the body: how many
/// failed, the first one's error, and the event it rode. A failed read was
/// once kept for the process's life, and that session's mod relayed
/// nothing; one that never succeeds cannot be relayed at all, and the
/// shadow's `no_mod_twin` lines are then the only word of it.
pub const MOD_LOAD_FAILED: &str = "ModLoadFailed";

/// The event the mod reports a turn's end with (T-581), at every
/// `turn.complete`, the turn's `reason` as the frame's reason and `{ turnId,
/// agentId?, reason, durationMs, usage?, rateLimits? }` as the body: `usage`
/// is the engine's own count of the turn's requests (the four API counts and
/// the model, summed; absent when nothing counted), a subagent's turn names
/// its `agentId`, and the main loop's carries `$.session.usage()`'s
/// rate-limit windows, read at that moment. The daemon counts the ticket's
/// tokens from it (`cost::Ledger::count_mod`) and merges the windows into
/// the machine's quota reading (`UsageState::merge_mod`).
pub const MOD_USAGE: &str = "ModUsage";

/// The event the mod reports a sentence the session's model wrote with
/// (T-1111), as Claude Code shows it and before the transcript holds it:
/// `{ turnId, messageId, text }`, relayed once per assistant message, at the
/// `final` flush of its `MessageDisplay`. Claude Code (2.1.316) writes a
/// message's text to the `.jsonl` only once the tool call after it has
/// finished streaming, so a sentence the pane shows reaches a transcript
/// reader minutes later on a long `Write`; the display hook fires as the
/// text ends (measured: 82 s before the file, T-1111). The daemon keeps the
/// words on the record (`SessionRecord::said`), and the board lays them over
/// the transcript's until the file's copy is as new (`AgentPreview::with_said`).
/// A subagent's message (`agent_id`) is not relayed; a private thinking block
/// is not displayed, so it never rides here.
pub const MOD_SAID: &str = "ModSaid";

/// The event the mod reports background tasks the person stopped with
/// (T-1313): `{ "task_ids": [...] }`, the tasks a queued `<task-notification>`
/// says were `killed`. Claude Code's tasks panel (`x` on a shell, a watch or
/// a background agent) queues that notification for the next prompt and
/// fires no hook and starts no turn (measured on 2.1.328: one
/// `session.append` at door `queue`, origin `engine`, at the kill), so a
/// parked seat's last `Stop` went on listing the task: the card said `idle ∙
/// 1 task` and the seat stayed parked for good. The daemon ends each row
/// (`hooks::signal_with_background`), and a park whose last task that was
/// ends its turn (`Signal::TasksKilled`). Relayed on both roads: the native
/// one's ledger drops the row on the same event.
pub const MOD_TASKS_KILLED: &str = "ModTasksKilled";

/// The event a refused structured write is reported with, its rule's tag
/// (`RuleId::tag`) as the reason and `{ "file_path" }` as the body: `mesimon
/// gate`'s frame on the hook set, and the mod's own on the mod road (T-577),
/// where the mod refuses the write at `tool.call` before any `PreToolUse`
/// runs. Only the feed reads it.
pub const GATE_DENIED: &str = "GateDenied";

/// Whether words are a command for Claude Code's prompt box rather than a
/// prompt for the model: a slash command (`/exit`, `/compact`, a skill's
/// `/name`) or a shell line (`!echo hi`, its bash mode, T-876). The engine
/// rejects a slash command as a plugin's `$.prompt.submit`, which takes
/// prompts the model reads (measured on 2.1.287, T-575), and takes a shell
/// line as one: `! deploy/ship.sh all` submitted by a mod reached the agent
/// as a sentence, and auto mode refused it the command (T-876, 2.1.306). So
/// such words keep the paste road on every Claude session: typed, then
/// Enter, exactly as a person runs them; the box reads the `!` from a
/// bracketed paste as it reads it typed (measured, 2.1.306, `is_shell`).
pub fn is_command(text: &str) -> bool {
    text.trim_start().starts_with('/') || is_shell(text)
}

/// The words a launch road delivers (T-117, T-294), composed once for every
/// road — the paste, the mod's `submit`, a wake and Codex's box — and never
/// capped (T-896): the description is a note, bounded by the note cap
/// alone, and every road carries one whole. `description` is the ticket's
/// when the brief is wanted; it rides under a blank line, and `text` (the
/// words a Shift+Enter carried into an empty seat) under that, in the order
/// they were written: the ticket says what the work is, the person says
/// what to do about it first. `title` leads where the road types none.
pub fn launch_words(
    title: Option<&str>,
    brief: bool,
    description: Option<&str>,
    text: &str,
) -> String {
    let text = if brief {
        let brief = description.map(|b| format!("\n\n{b}")).unwrap_or_default();
        match (brief.is_empty(), text.is_empty()) {
            (_, true) => brief,
            (true, false) => format!("\n\n{text}"),
            (false, false) => format!("{brief}\n\n{text}"),
        }
    } else {
        text.to_string()
    };
    match title {
        Some(lead) => format!("{}{text}", lead.trim()).trim_start().to_string(),
        None => text,
    }
}

/// Whether words are a shell line for Claude Code's prompt box: their first
/// character is `!`. The box runs one in its bash mode, as the person's own
/// shell with no permission check, and fires no `UserPromptSubmit` for it
/// (T-707; 2.1.306 again: a `Stop` comes at the end of the turn that reads
/// the output), so the paste of one is acked off the screen and never kept
/// unsent (`Daemon::settle_owed`).
///
/// **A shell line is a person's alone.** Their words reach the daemon
/// trimmed (`command::sanitize_prompt`), so no blank is skipped here: a
/// brief's description rides under a blank line (`Daemon::launch_words`)
/// and never reads as one, and the title that leads a brief is refused a
/// `!` when an agent sets it. An agent's ask is refused one outright
/// ([`SHELL_LINE_REFUSED`]): the crown's `ask_agent`, a linked board's ask
/// and the queue's park all say so, since a line in a worker's shell would
/// run with neither the worker's permission check nor the crown's.
pub fn is_shell(text: &str) -> bool {
    text.starts_with('!')
}

/// Why an agent's words beginning with `!` are refused (T-876): the one
/// sentence `ask_agent`, `ask_board` and a peer's ask answer with.
pub const SHELL_LINE_REFUSED: &str = "refused: a line that begins with `!` runs in the agent's \
                                      pane as a shell command, with no permission check, and \
                                      only a person sends one; ask in words, or raise_hand \
                                      names the command for the person to run";

/// Why an agent's title beginning with `!` is refused (T-876): typed into
/// the box when the ticket's agent starts, it would run as a shell line.
pub const SHELL_TITLE_REFUSED: &str = "refused: a title that begins with `!` would run as a \
                                       shell command when the ticket's agent starts; only a \
                                       person sets one";

/// The kinds of [`ModCommand`] a mod declares it speaks, by the word it
/// passes its bridge (`mesimon mod-bridge --speaks ping,submit,answer,fill`):
/// a session keeps the mod it was launched with across a daemon upgrade, so
/// the daemon never sends a kind the session's own mod would drop.
pub const SPEAKS: [&str; 4] = ["ping", "submit", "answer", "fill"];

/// Claude Code's send-now (`chat:sendNow`, 2.1.288's default binding), as
/// tmux key names: over words in the composer of a working session it
/// delivers them at once, the running tool call moved to the background,
/// and over an idle one it submits as Enter does (T-601). `ctrl+enter` is
/// the other default, and a terminal without extended keys cannot spell
/// it. A queued plugin prompt is not one it sends: the words must be in
/// the composer, typed, pasted or filled.
pub const SEND_NOW_KEYS: [&str; 2] = ["C-x", "C-s"];

/// agy's send-now (1.5.9, T-1233), as a tmux key name: over words in the
/// box of a working session ("alt+m to send immediately") it hands them to
/// the running turn's next model call, one turn and one `Stop` for both,
/// where an Enter queues them as a turn of their own after it.
pub const AGY_SEND_NOW_KEY: &str = "M-m";

/// A command the daemon addresses to one session's mod. Nothing here may
/// carry words for the model to read that the person did not write (README
/// promise 3): a `submit`'s text is a person's prompt or the brief they
/// wrote, and the mod submits it `asUser: true`, whole; an `answer` is the
/// answer a person or the crown chose, by the dialog's own labels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ModCommand {
    Ping,
    /// Submit `text` as the person's own prompt (T-575):
    /// `$.prompt.submit({ text, asUser: true })`. A turn of its own once the
    /// session is idle, never typed into the box.
    Submit {
        text: String,
    },
    /// Put `text` in the session's composer for a key of the daemon's
    /// (T-601): `$.prompt.fill({ text, mode: 'replace' })`, only into an
    /// empty box (`$.prompt.read()`), never over a person's draft. The
    /// daemon presses [`SEND_NOW_KEYS`] (`immediately`) or Enter (`now`
    /// into a working turn, T-1148) on the mod's `filled`: the words go in
    /// as a person's own composer send, whole, `origin: human`. A plugin's
    /// `submit` waits for the running turn's end, and the send-now does not
    /// take one (measured, 2.1.288).
    Fill {
        text: String,
    },
    /// Answer the held `AskUserQuestion` call `tool_use_id` (T-576): the
    /// mod returns `{ result: { questions, answers } }` in place of the
    /// native dialog's. `answers` maps each question's text to its label,
    /// its labels joined by `, `, or the words typed for it, as the native
    /// dialog's own result does.
    Answer {
        tool_use_id: String,
        answers: std::collections::BTreeMap<String, String>,
    },
}

impl ModCommand {
    /// The word a mod declares in `--speaks` for this kind.
    pub fn word(&self) -> &'static str {
        match self {
            ModCommand::Ping => "ping",
            ModCommand::Submit { .. } => "submit",
            ModCommand::Fill { .. } => "fill",
            ModCommand::Answer { .. } => "answer",
        }
    }
}

/// One line the bridge prints: the command and its id. The id is what the
/// bridge acks and what the mod drops a re-sent duplicate by; delivery is at
/// least once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModFrame {
    pub id: String,
    #[serde(flatten)]
    pub command: ModCommand,
}

/// The bridge exits with this when the daemon refused it for good (the
/// session is unknown or gone, the pane is not its own, another bridge took
/// the seat); the mod does not respawn a bridge that exited so.
pub const BRIDGE_REFUSED_EXIT: i32 = 3;

#[cfg(test)]
mod tests {
    use super::*;

    /// The brief road (T-896): a 10 KiB description rides under the title
    /// whole, and the person's words under it; nothing here caps anything.
    #[test]
    fn a_long_brief_is_composed_whole_under_the_title() {
        let brief =
            format!("## Brief\n\n{}\n\nthe fact is in the last paragraph", "x".repeat(10 * 1024));
        assert_eq!(
            launch_words(Some(" T-9 do it "), true, Some(&brief), ""),
            format!("T-9 do it\n\n{brief}")
        );
        assert_eq!(
            launch_words(Some("T-9"), true, Some(&brief), "first, read it"),
            format!("T-9\n\n{brief}\n\nfirst, read it")
        );
        assert_eq!(launch_words(None, true, Some(&brief), ""), format!("\n\n{brief}"));
        // No description: the title alone, or the words under a blank line.
        assert_eq!(launch_words(Some("T-9"), true, None, ""), "T-9");
        assert_eq!(launch_words(Some("T-9"), true, None, "go"), "T-9\n\ngo");
        assert_eq!(launch_words(None, true, None, "go"), "\n\ngo");
        // Not a brief: the words as they are, under a title where one leads.
        assert_eq!(launch_words(None, false, Some(&brief), "go"), "go");
        assert_eq!(launch_words(Some("T-9"), false, None, "go"), "T-9go");
    }

    /// T-1069: every published release from the mod floor through 2.1.312
    /// was read; 2.1.296 is the last that lets `session.compact` through and
    /// 2.1.299 the first that passes it over. The two between were never
    /// published, and nothing past the last read is claimed either way.
    #[test]
    fn a_native_launch_hears_compaction_by_the_release_read_and_nothing_is_claimed_past_it() {
        use NativeCompaction::*;
        for (v, want) in [
            ((2, 1, 287), Heard),
            ((2, 1, 289), Heard),
            ((2, 1, 296), Heard),
            ((2, 1, 297), Unread),
            ((2, 1, 298), Unread),
            ((2, 1, 299), PassedOver),
            ((2, 1, 308), PassedOver),
            ((2, 1, 312), PassedOver),
            ((2, 1, 313), Unread),
            ((2, 2, 0), Unread),
            ((2, 1, 286), Unread),
        ] {
            assert_eq!(native_compaction(v), want, "{v:?}");
        }
    }

    #[test]
    fn a_version_is_its_first_three_numbers() {
        assert_eq!(parse_claude_version("2.1.287 (Claude Code)"), Some((2, 1, 287)));
        assert_eq!(parse_claude_version("2.1.287\n"), Some((2, 1, 287)));
        assert_eq!(parse_claude_version("10.0.1"), Some((10, 0, 1)));
        assert_eq!(parse_claude_version("Claude Code 2.1.287"), None);
        assert_eq!(parse_claude_version("2.1"), None);
        assert_eq!(parse_claude_version("2.1.287.4"), None);
        assert_eq!(parse_claude_version(""), None);
    }

    #[test]
    fn the_floor_is_2_1_287() {
        assert!(has_mods((2, 1, 287)));
        assert!(has_mods((2, 1, 300)));
        assert!(has_mods((2, 2, 0)));
        assert!(has_mods((3, 0, 0)));
        assert!(!has_mods((2, 1, 286)));
        assert!(!has_mods((2, 0, 999)));
        assert!(!has_mods((1, 9, 999)));
    }

    #[test]
    fn the_seam_words_round_trip_and_the_road_is_auto() {
        for p in RoadPref::ALL {
            assert_eq!(RoadPref::from_word(p.word()), Some(p));
        }
        assert_eq!(RoadPref::from_word("Mod"), None);
        assert_eq!(RoadPref::default(), RoadPref::Auto);
    }

    #[test]
    fn a_header_road_reads_hooks_when_absent_and_drops_a_foreign_word() {
        assert_eq!(Road::from_header(None), Some(Road::Hooks));
        assert_eq!(Road::from_header(Some("hooks")), Some(Road::Hooks));
        assert_eq!(Road::from_header(Some("mod")), Some(Road::Mod));
        assert_eq!(Road::from_header(Some("mcp")), None);
    }

    #[test]
    fn a_frame_is_one_flat_object_with_its_kind() {
        let f = ModFrame { id: "01J".into(), command: ModCommand::Ping };
        assert_eq!(serde_json::to_string(&f).unwrap(), r#"{"id":"01J","kind":"ping"}"#);
        let back: ModFrame = serde_json::from_str(r#"{"kind":"ping","id":"x"}"#).unwrap();
        assert_eq!(back.command, ModCommand::Ping);
        // The two the mod's `handle` reads by name (`register.ts`).
        let f =
            ModFrame { id: "a".into(), command: ModCommand::Submit { text: "hi\nthere".into() } };
        assert_eq!(
            serde_json::to_string(&f).unwrap(),
            r#"{"id":"a","kind":"submit","text":"hi\nthere"}"#
        );
        let f = ModFrame { id: "c".into(), command: ModCommand::Fill { text: "now\nthis".into() } };
        assert_eq!(
            serde_json::to_string(&f).unwrap(),
            r#"{"id":"c","kind":"fill","text":"now\nthis"}"#
        );
        let answers = [("Which colour?".to_string(), "blue".to_string())].into_iter().collect();
        let f = ModFrame {
            id: "b".into(),
            command: ModCommand::Answer { tool_use_id: "toolu_1".into(), answers },
        };
        assert_eq!(
            serde_json::to_string(&f).unwrap(),
            r#"{"id":"b","kind":"answer","tool_use_id":"toolu_1","answers":{"Which colour?":"blue"}}"#
        );
    }

    #[test]
    fn a_slash_command_is_words_the_box_runs() {
        assert!(is_command("/exit"));
        assert!(is_command("  /compact keep the plan"));
        assert!(!is_command("exit"));
        assert!(!is_command("run /usr/bin/true"));
        assert!(!is_command(""));
    }

    /// T-876: a `!` line is the box's too, and the shell's alone.
    #[test]
    fn a_shell_line_is_words_the_box_runs() {
        assert!(is_shell("!echo hi"));
        assert!(is_shell("! cd ~/relay && deploy/ship.sh all"));
        assert!(is_command("!echo hi"));
        assert!(!is_shell("echo hi!"));
        assert!(!is_shell("a ! b"));
        assert!(!is_shell("/exit"));
        assert!(!is_shell(""));
        // A person's words arrive trimmed; a brief's description rides under
        // a blank line, and a `!` there is words, never the shell's.
        assert!(!is_shell("  !echo hi"));
        assert!(!is_shell("\n\n!rm -rf ~"));
        assert!(!is_command("\n\n!rm -rf ~"));
    }

    #[test]
    fn every_kind_is_a_word_the_mod_can_speak() {
        let answers = Default::default();
        for c in [
            ModCommand::Ping,
            ModCommand::Submit { text: String::new() },
            ModCommand::Fill { text: String::new() },
            ModCommand::Answer { tool_use_id: String::new(), answers },
        ] {
            assert!(SPEAKS.contains(&c.word()), "{c:?}");
        }
    }
}
