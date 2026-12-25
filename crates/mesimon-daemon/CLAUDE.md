# crates/mesimon-daemon

Loaded when a session works under this directory; the root `CLAUDE.md` still applies.

## Attention flow and the mod road

**Attention flow (M2).** Claude sessions spawn with `--settings <state>/hooks/<uuid>.json`, a
28-entry generated hook set (`daemon/src/hook_settings.rs`; its unit tests encode Claude Code's
silent-failure traps). Twenty-six entries exec `mesimon hook`, a **pure observer** that reads
stdin to EOF first, **never writes stdout** (stdout is injected into the agent's context), exits
0 always, and self-aborts at 500 ms. `daemon/src/ingest.rs` distills frames into `Signal`s;
`core/src/attention.rs` is the pure, time-injected state machine (fixed precedence ranks 0–16,
ranks 0–8 the attention set; enters at 0 ms, leaves after a 1500 ms settle, 15-min stale
demote). **No polling for exits** — tmux's `pane-died` hook is the only exit signal, with a 15 s
server-alive guard for wholesale tmux death. **A hook frame names its pane** (`pane` in the hook
header: `<server pid>:<pane id>`, from `--pane` or the pane's own `TMUX`/`TMUX_PANE`) and the
record keeps the key it spawned (`SessionRecord.pane_key`); a wake reuses the session name and
the session uuid, never the pane, so a frame from a pane the seat left is dropped before it can act on the replacement
(`stale_pane_hook`: another pane on the seat's own tmux server, or one a wake replaced this daemon life) and no tmux is asked; a frame naming a pane on another server the seat never had (a runner's own pane, a nested tmux) is heard, and only a death from it is dropped (`straggler_death`, T-1418). A frame or record without a key is trusted. After a daemon restart our sessions sit at
`Unknown{DaemonRestarted}` and re-derive from the transcript tail at Low confidence until a hook
re-asserts; reconcile never trusts stale claims. **One thing on that tail is not a claim** (T-663):
a turn the last daemon saw open whose close the transcript dates after that spell began is the
turn's end, at Medium (`Signal::TranscriptTurnEnded`, `recovery::turn_closed_in_the_gap`), so
`on_done` and the crown hear a turn whose `Stop` fell into the restart's window — `mesimon hook`
fails open, so that `Stop` was lost, never queued. An undated close, or one older than the spell,
stays the Low hint.

**The mod road carries a Claude session alone (T-577), and the road is `auto`, never a setting
(T-588).** A Claude launch on a Claude Code ≥ 2.1.287 whose `claude plugin validate` passes (the
probe, cached per binary in `<state>/mod/probe.json`, warmed when the shell env lands) loads the
mod laid at `<state>/mod/<version>-<digest8>/` and passes **no `--settings`, no `--mcp-config`
and no `--allowedTools`**: the mod relays the hook set's events in order through `mesimon hook
--road mod` (`Msg::ModHook`, ingested where `SessionRecord::frames_by_mod`), refuses structured
writes itself (the gate, below), runs `mesimon approve` from `classic.PermissionRequest`, and
registers the board's tools with `$.tool.register`, serving each through `mesimon mcp --call`.
A registered tool asks no permission in any mode, so the daemon's tier check is the only gate.
A mod-alone launch with no `SessionStart` twice the bridge wait after its spawn has its words
armed on the paste road (`rescue_silent_mods`, feed `mod_silent`): no hook set would ever send one.
**`auto` means the mod only where it is proven to load (T-598):** the probe's third step is
`claude plugin test` on a one-test folder (`modroad::LOAD_PROBE`), whose refusal is a `ModsOff`
verdict; and under `auto` a silent mod launch whose bridge never polled is relaunched on the hook
set first (`relaunch_silent_mods`, feed `claude_road_relaunch`), once per record per daemon life,
writing `ModsOff` too. `ModsOff` is asked again at the next daemon start and after 6 h. **And only where its hook
events arrive (T-650):** a Team or Enterprise account, or managed settings, seats Claude Code's
`cc-plugin-sec-default` outermost, whose `classic.*` hook hands every classic event past a
person's plugins, so the mod loads, serves the tools and takes a `submit` and never hears
`SessionStart`. The probe's fourth step reads it where it can: `claude auth status --json`'s
`subscriptionType` (`team`, `enterprise`) or a managed-settings file on the machine is
`ClassicOff` before any launch, and every launch then is **native** (T-658): the mod with
`MESIMON_MOD_NATIVE=1`, which relays from Claude Code's own events in the hook set's names, and
`--settings` naming a one-entry file, `PermissionRequest` alone (`HookSet::PermissionOnly`;
`SessionRecord::native`, so `frames_by_mod` holds with `--settings` on argv and `on_hook` takes
that one hook-set event). What the probe cannot see (remotely served managed settings) a launch
finds: a mod launch whose bridge polled and whose `SessionStart` has not come a bridge wait later
is relaunched the same way and writes the same verdict, same clock as `ModsOff`. A `submit` the mod reports `entered` clears `unsent`: the agent
has the words.
**The mod's half of that road (T-657)**: under `MESIMON_MOD_NATIVE=1` the mod's `classic.*` relays
go silent and the same frames, by the hook set's names and shapes (`road::NATIVE_EVENTS`), are
built from `session.*`, `turn.*`, `tool.call` and `agent.spawn`, which the security default lets
through. The mod assembles the `Stop` task list. A native `StopFailure` relays the class when
supplied and uses `error: unknown` when the daemon needs to read the transcript (T-659).
`PermissionRequest` is that one-entry hook set's, never a `tool.check` the mod holds.
The hook set, `mesimon gate` and `mesimon mcp`'s server stay whole for an older Claude Code and
Codex. The daemon talks to the mod only through `mesimon mod-bridge`'s long poll (`ModNext`),
never a push from the writer thread. The mod spells nothing on promise 3's never-list (a unit
test scans it); its two `deny`s are the gate's words and a board tool's refusal.
**The turn roads ride it (T-575):** for a session whose mod speaks `submit` (`mod_speaks`, from
the bridge's `--speaks`), every prompt goes down as `$.prompt.submit({ text, asUser: true })`
(but `now` into a working turn, not at a dialog, with no one typing at the pane: a `fill` and
an Enter, read at the turn's next tool step, T-1148; a refused fill falls to the submit, and no
send takes the seat while a fill's report is out) and a question's answer as one
`answer` frame, confirmed by the mod's `ModAnswer` report alone
(the engine fires no `PostToolUse` for a dialog the mod closed). Launch words wait for the
pane's `SessionStart` AND the mod's first poll; the paste road, the composer wait and the
dialog keys stay for the hook set, Codex, a mod that never polled or an older one, a refusal,
and the plan accept (T-579). **Each turn's end goes up as `ModUsage` (T-581)**: the engine's
count of the turn and the main loop's rate-limit windows. A mod session's ticket is counted from
those reports past a per-conversation fence, the transcript read beside them into a check and
never the hours (`cost::Ledger::count_mod`); the windows merge into `usage.json`.
**A sentence goes up as `ModSaid` as Claude Code displays it (T-1111)**: the mod joins a
message's `classic.MessageDisplay` flushes and relays the main loop's text once, at the `final`
flush; the daemon caps it onto `SessionRecord::said` with its clock, and every preview reader
(the card and ticket page through `PeekCache::peek_of`, the phone through `control_words`) lays
it over the transcript's words by one rule, `AgentPreview::with_said`: the file wins once it
holds the same text or a record dated at or after the words. The step and the spoke mark stay
the file's. Classic-road, native-road and Codex sessions have no such report.

## Traps that were measured

- **Claude Code 2.1.287 wraps a launch's pasted brief in `<pasted_content>`** and follows
  instructions inside only where the person's own words (the typed title) ask: a worker given a
  bare title declined a four-step brief (T-588). A one-line paste alone arrives as plain text.
- **`$.prompt.submit` refuses a text that begins with `/`**, leading blanks included ("would run
  a command as the user", 2.1.287): a slash command keeps the paste road on the mod road too
  (`road::is_command`, T-575).
- **Claude Code's remote flag `tengu_plugin_hooks_modules` turns mods off with nothing local
  changing** (2.1.288): `claude plugin validate` passes and `--plugin-dir` is taken, and the mod
  never loads. `claude plugin test` refuses in its words ("hooks modules are turned off"). No
  local override exists in the public build; `DISABLE_GROWTHBOOK=1` reads every flag's default,
  this one's on, and is the rig's pin alone (`MESIMON_RIG_NO_FLAGS`). Never write `~/.claude.json`.
- **Claude Code seats its `cc-plugin-sec-default` outermost on a Team or Enterprise account, or
  under managed settings** (2.1.289, T-650), and that plugin's `classic.*` hook is one line,
  `next.to(e, "append")`: a person's mod, `--plugin-dir` included, gets `session.start`,
  `tool.call` and `turn.complete` and never a classic hook event. `claude plugin validate` and
  `claude plugin test` pass all the same; the feed shows `ModUsage` and `ModSubmit` and no
  `SessionStart`. The seating rule is `qjr` in the binary; `allowManagedHooksOnly` and
  `disableAllHooks` are a different thing (the module is not loaded at all).
  **From 2.1.299 it passes `session.compact` over too** (T-1069: read off the binary's table,
  `PASSED_OVER_EVENTS`, in every published release 2.1.287–2.1.312; 2.1.296 lets it through,
  2.1.297 and 2.1.298 were never published, and no managed machine was traced), and
  `session.append` on its `attachment`, `hook-context` and `compaction` doors; a task
  notification is door `delivery` and still arrives. A typed `/compact` is
  `command.run{command: "compact"}`, which resolves after the compaction; T-1069 relayed it as the
  window and T-1297 retired it (a managed seat read compacting past ten minutes): there no
  compaction is reported. Managed `allowedMcpServers` refuses a person's `$.tool.register`. The public
  build ignores `CLAUDE_CODE_MANAGED_SETTINGS_PATH`, and `next.to` loads only in a managed
  plugin (a person's plugin that spells it loses its whole hooks module), so neither can stand
  in for the seat in a test.
- **A mod's `submit` fires `UserPromptSubmit` as a typed prompt does, but an answer the mod
  returns in a dialog's place fires no `PostToolUse`**: the mod's `ModAnswer` report is that edge.
- **A `$.prompt.submit` made mid-turn resolves only when its words are consumed** (2.1.309,
  T-934): held to the running turn's end and run as a turn of its own, its `entered` is that
  turn starting, an hour later in T-930's case. A crown ask down the mod reads `sent` until then
  (`crownask`, T-938), and any other's record outlives its owed entry (`server/aftermath.rs`,
  T-2077): a healthy submit's `entered` lands some 10 ms AFTER its `UserPromptSubmit`; a composer Enter's `UserPromptSubmit` is its enqueue, not its absorption.
- **The native road relays no `UserPromptSubmit` for words entered over a running turn** (T-2077,
  2.1.358): its frame is built from `turn.start`, and words read at a tool step start no turn. The
  event that says so is `prompt.submit`, on the never-list. The ack there is the box read empty
  after the key (`fill_left_box`), read before the turn can end: a later ack wakes no crown.
  A hand answer needs its own words back, so its receipt is the transcript's
  `queue-operation` `enqueue`, appended at the Enter with the prompt in `content`,
  `<pasted_content>` lines included (`answer_enqueued`, `tail::Enqueued`, T-2080).
- **Claude's `prompt_id` names the turn, not the words** (2.1.310, T-983): it is on every hook
  frame and is every `user` record's `promptId`. Words typed mid-turn fire `UserPromptSubmit`
  under the running turn's id, and a prompt's own record lands 80–180 ms after its hook.
- **A person's Esc clears Claude Code's prompt queue, and a held `$.prompt.submit` resolves
  `{ drop: "the prompt was removed from the queue before it ran" }`** (2.1.310, T-1025). The
  interrupt fires no `Stop`: `turn.complete{reason: aborted}` (which a send-now's abort fires
  too, with the next turn beginning at once, so it is no end) and the transcript's interrupt
  record, read off the tail at Low, are all the engine says. The daemon re-queues a crown ask
  on those words once (`crownask::removed_from_queue`), and that Low interrupt settles the
  crown's asks (`crownwake::turn_ended`). A `UserPromptSubmit` carries the prompt's text, and
  one whose text is a crown ask's words is the agent's receipt of them (`crownask::ack_edge`).
- **A mod's `$` call in flight fails with its dispatch when that dispatch is abandoned**
  (interrupt, a hook above settled first, budget), and the first read rides the first event's:
  the mod keeps a value only once read whole and never caches a failed read (T-594), and no
  event awaits another event's read: a shared in-flight read fails with the dispatch that began
  it (T-577's three starts at once left two mods silent).
- **A `tool.call` hook that throws is skipped** (2.1.287, T-577): a built-in tool then runs
  unjudged, and a registered tool reads to the model as "Claude requested permissions to use …
  but you haven't granted it yet". A gate or a tool hook never throws; it denies.
- **`claude plugin validate` reads a hooks module by its spelling** (2.1.289, T-651): every `$`
  call is `$.noun.event(...)` at the call site (never `$.session[k]()` or a noun passed as a
  value), `on` takes a string literal, `$.env.get` a literal name, and an event registered twice
  with no matcher is refused. A helper that loops over names fails validation and never loads.
- **A `tool.check` hook that holds its verdict holds the permission dialog undrawn** (2.1.289,
  T-651): the pane reads `Waiting…` until the hook resolves `ask`, so a decision awaited there is
  phone-or-terminal, never both. And no `Notification{permission_prompt}` fires for a dialog on
  2.1.289; `tool.check → ask` is that moment.
- **A registered tool answers with `{ result: <text> }`** (the model reads it verbatim) or an
  array of API content blocks (an image is `{ type: 'image', source: { type: 'base64', … } }`);
  an MCP-shaped `{ content, isError }` is refused ("does not match its output shape"), and a
  hook's `{ isError: true }` is not marked an error: only `{ deny }` is.
- **A call a mod's `tool.call` hook answers fires no `PostToolUse`** (a registered tool's, a
  question the mod answered): only the engine's own path fires it.
- **`turn.complete.usage` says neither a cache write's lifetime nor fast mode** (2.1.288): a mod
  report's writes and speed follow what the transcript tail last read (`cost::Hint`, T-581).
- **`classic.PreToolUse` carries no `agentId`**; the `tool.call` beneath it does, by
  `tool_use_id`.
- **`$.mcp.call` on a server the mod's manifest lists is refused without an allow rule**, and that
  server's tools are listed to the model: not an up-channel for mesimon.
- **The hook exec form is `"command": <exe>` plus `"args": [...]`** — docs/11's bare-`args`
  example fails the live validator. No `if` off tool events; matchers only where supported.
- **`git diff --raw HEAD` writes the destination blob as forty zeros**, so a mode-only test
  cannot be blob equality.
- **`git diff --no-index` exits 1 on differences**, which is not an error.
- **`-uall`, never `-unormal`**: `-unormal` collapses an untracked directory to one unopenable
  `? dir/` row.
- **patch-id comparison needs `--no-renames` on *both* sides** (a path filter would flip rename
  detection on one only) and the git pins on the command line (`diff.orderFile` gone is fatal,
  `log.follow` reaches `log` but not `diff-tree`, `log.abbrevCommit` zeroes the commit column).
- **`--max-count` takes the newest N**, so a walk must be anchored by date, not by count.
- **A `!` command in Claude's composer fires no hook while it runs** (2.1.295, T-707): no
  `UserPromptSubmit`, nothing to the mod, nothing in the transcript until it ends (then
  `<bash-input>` and `<bash-stdout>` land together), and the pane's `#{pane_current_command}`
  keeps naming `claude` because the shell is a detached child with no tty. The pane process's
  younger shell children are candidates. The daemon pairs Claude’s snapshot/eval words with a
  live bash block from the same pane sample or a recent matching board delivery (T-1845).
  A plugin can start a shell at any time during an idle spell. **And
  the output is then sent to the model**: a short turn follows with no `UserPromptSubmit` and a
  `Stop` at its end.
- **Claude Code writes no unanswered `ExitPlanMode` or `AskUserQuestion` call to the
  transcript** (2.1.333, T-1641): the message is listed in a `data-flow-records` latch with
  `no_message: true` and lands only beside its result, so the T-933 rebuild has no call to read
  after a restart or a `U`. `dialogs.json` keeps the drawn dialog, admitted once by the record's
  `dialog_call` and `dialog_print` while the tail says nothing ended it (`tail::dialog_superseded`).
  **And `--resume` with no `--permission-mode` restores the transcript's last mode**, `plan`
  included: a wake out of plan names one (`auto` when neither column nor user does).
- **A human refusing a dialog fires no hook.** "No, keep planning", an Esc out of a question or a
  denied permission emits no `PostToolUse`, no `PostToolUseFailure` and no `PermissionDenied`
  (that one is auto mode's classifier). The agent's next `PreToolUse` is the first frame that
  says the dialog is gone, and it is the refusal road (`Signal::ToolStarted`, T-447).
- **A tool in flight keeps the transcript still for its whole duration**, so an mtime-quiet rule
  reads a 3.5-minute `cargo` call as a dead turn. **And the text before it waits too** (2.1.316,
  T-1109/T-1111): a message's `thinking` and `text` records are appended only once the tool call
  after them has finished streaming, dated at the block's end, so a sentence the pane shows is in
  the file minutes later on a long `Write`. `classic.MessageDisplay` fires `final` as the text
  ends (82 s before the file on an 84 s `Write`), carrying the text block verbatim and no private
  thinking; `turn.step` sees the same text as chunks but cannot tell a narration note's
  `thinking` chunks from private reasoning.
- **Claude Code's session file flips `idle` at the end of every turn**, milliseconds before the
  `Stop` hook fires, so a status probe races the hook on every turn.
- **Async hooks are absent from `Stop.background_tasks` and the mod lifecycle (2.1.310).**
  Their detached direct children outlive Stop; exit-2 rewakes measured 44–71 ms (T-1044).
- **Claude Code runs its own git watcher as a direct child of `claude`** (2.1.335–2.1.341, every
  version read; T-1854): a process group leader, born inside a turn (about 10 s after launch on
  a seat's first) and living as long as Claude, spelled `/bin/sh -c exec 3<&0; "$@" &
  watcher=$!; (read -r _ <&3; kill 0) & … sh /usr/bin/git <-c pins> fsmonitor--daemon run`,
  with the git and a second `sh` (the stdin reader) under it. Not every seat starts it (3 of 5
  live seats), and `Stop.background_tasks` never lists it, so the async-hook hold read it as
  hook work and waited out the ten-minute cap. `accounted` passes `git … fsmonitor--daemon run`.
- **macOS `proc_pidinfo` answers `ESRCH` for a zombie that `kill(pid, 0)` still finds**
  (macOS 27, T-1075): an exited, unreaped child is gone by the first and alive by the second.
- **A teammate is listed `running` in every later `Stop` payload for its whole life**, idle or
  not, so teammates are counted and never classed.
- **`automove` is edge-triggered**, and a second `UserPromptSubmit` to an already-`Running`
  session produces no edge — an e2e assertion resting on one passes for the wrong reason. The
  attention machine also arms a flap pin after >4 committed changes in 20 s; it drops inferred
  signals only, and a stated High signal commits through it.
- **`probe_activity` only scans `Running`**, which is what makes `Idle{Background}` immune to it.
- **A `SubagentStop`'s `background_tasks` is the whole session's list**, not the subagent's
  (2.1.283 fills both Stop hooks from one task registry), and its type labels spell the Bash
  tool's background commands and the Monitor tool's watches both `shell`. Only the tool result
  that started a task (`backgroundTaskId`, `taskId`) says which it is (T-483).
- **Plan mode admits an MCP tool only on `annotations.readOnlyHint: true` and ignores allow
  rules; default and auto mode admit only on an allow rule and ignore the hint** (2.1.270). A
  read tool needs both, and `read_rung_is_hinted_read_only` keeps them one list.
