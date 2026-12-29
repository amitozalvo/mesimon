# Development reference

Consult only the section relevant to the change. AGENTS.md is the current working
contract; this reference preserves implementation details and measured traps, not
a requirement to repeat historical workflows. Check claims against current code.

## Adding things

The recipes — a wire command, a key binding, a column setting, a launch flag, a theme, a
machine pref, something the mouse can pick, a card or ticket-page visual, the shin, an e2e
test — are the `adding-things` skill (`.claude/skills/adding-things/SKILL.md`): each lists the
complete set of places a change touches. **If a step is missing there, add it there.**

**Text from a user or an agent** crosses one of two functions in `core/src/text.rs` at the
boundary it crosses: `scrub_cells` before it is drawn, `scrub_text` before it leaves for
another process. The hazard lists live there and nowhere else — **do not write a sanitizer.**

**Text an agent or the crown is told** states what the board does and what is the person's, never
how to work (T-930): how to judge, order, phrase or choose is the person's, in their own prompts.

**Notes are markdown files under the ticket, and `notes[0]` is the description.**
`Ticket.notes: Vec<NoteMeta>` is the metadata; the body is `notes/<ULID>.md`, read by
`Command::ReadNote` (never in the snapshot) and written whole by `WriteNote` (blank on an
existing note deletes). Adding a `NoteMeta` field is `#[serde(default)]` like everything else. **A `Summary` section's
rows (T-696) are derived in the TUI** from the bodies (`core/src/summary.rs`, `App::summaries`),
never on the snapshot, and derived again for the agent on every `get_ticket` (`summary`, with
`mcp::SUMMARY_ABOUT` saying what the heading does, T-710); a `WriteNote` carrying `rev` is
refused when the note moved on.

**Git, in the daemon,** is `crate::git::git(repo)`, never `Command::new("git")`: it scrubs the
`GIT_*` targeting variables a dogfooding daemon inherits.

**A daemon-side change is not running until the daemon restarts** (use the TUI's U handover or stop only the daemon under test). The
daemon keeps a journal at `<state>/daemon.log` — `started`, `stopping: <why>`, `stopped`, and
`slow turn:` for any writer turn past 1 s. It is the first file to read when a board went
quiet. The feed is what the board did; the journal is what the process did.

## Architecture

Seven crates (including mesimon-team and mesimon-web): `mesimon` (the single binary; subcommand dispatch is a hand-rolled match in
`main.rs` — `hook`, `gate`, `mcp` and `mod-bridge` first because they run inside an agent's turn),
`mesimon-core` (pure logic, no I/O), `mesimon-daemon`, `mesimon-backend-tmux`, `mesimon-tui`.

**Single-writer daemon (D22).** One mpsc channel; the main thread is the only mutator of board
state. Client requests, hook frames and the 250 ms tick all arrive as a `Msg` variant in
`daemon/src/server.rs`. Never mutate state from another thread — add new inputs as new `Msg`
variants fed by listener threads. Every mutation passes `authorize()`
(`core/src/authorize.rs`); construct a real `Principal`/`Action`. **The tick forks nothing on
the writer** (T-857): every tmux or `ps` read a tick stage wants is a `want_*` that adds to
`panes::Query`, rides one worker at a time (`queue_pane_sample`) and lands as `Msg::PaneSampled`,
where the stage's absorb runs under its own name with the *sample's* time and re-reads its
candidates off the board, so a record that moved on drops its answer. A new per-tick probe joins
the query; an action at an edge (a paste, an Enter, a kill) stays a fork on the writer.

**Three principals, kept apart.** `Local` is a person, `Agent { session }` means an agent
asked, `Automation { rule }` is the daemon's own rules. **A fourth is another board's daemon**
(T-733): `Peer { board }` reaches this daemon over `orch.sock` for words for this board's crown
(`PeerAsk`) and, about an ask of its own that got no answer in time, what became of it
(`SettlePeerAsk`, T-2078: answered off the writer, carrying no words); the words are admitted only while the machine's `~/.local/state/mesimon/links.toml`
pairs the two boards (`server/peer.rs`); `authorize` denies it everything else. **`Daemon::place_ticket` is the only
function that moves a ticket** — the DONE gate lives in it, so every mover obeys it.
`daemon/src/movegate.rs` restrains everything that is not a person and never a person: no undo
(an automatic mover may not reverse another principal's move inside 60 s), depth zero (no
automation inside an automation's move), and a fuse (6 automatic moves of one ticket in 120 s
suspends automation for it until a person moves that ticket to another column or 120 s pass
with no automatic attempt; a move on a session's turn edge that follows that same session's
last one is cadence and not counted — `place_ticket`'s `turn_of`). Its state is in memory on
purpose — a debounce, not a security control. A person's prompt reaching the agent supersedes that person's own last move
(`MoveGate::asked_by_hand`).

**Wire protocol.** Newline-delimited JSON over `orch.sock`: `Envelope { principal, command }` →
`Response`, plus one push `Event::BoardChanged` to subscribers. The TUI is
push-then-full-refresh: any event triggers a complete `Snapshot` round-trip. There is no finer
event granularity, and every snapshot field rides one `Snapshot` struct through `App::absorb`.
**That round-trip is the board's only one** (T-686): the notifier and the keep-awake monitor read
`App.board` (an `Arc<Board>`, handed by `App::hand_board` after every absorb) and dial a snapshot
of their own only while the board is handed away. A new observer thread takes the hand-off too.
**And a push never waits on the UI thread** (T-812): a push, and nearly every mutating key, asks
`App::refresh_soon`, which sends `Snapshot` on the client's second connection (the lane,
`Client::snapshot_detached`) and lands the answer in `pump` (`poll_snapshot`); one ask is out at
a time, and whatever wanted the board meanwhile becomes one follow-up. `App::refresh` is the
waited-for fetch, for a key whose next line reads the fresh board (the `select_ticket` of a card
just made); it lands the ask in flight first, so no board lands after a newer one. A new mutating
key calls `refresh_soon` (or `send`) unless the line after it reads the board. **A
read-modify-write key** — one whose write is decided by a read of the board (a toggle, a cycle,
a whole `ColumnSettings`, a move's card and place, `u`'s target, a note's revision) — calls
`App::catch_up` *before* it reads the board to compute anything, or waits for its own board;
and an intent armed before an ask (a parked focus, a cursor kept home) ignores answers asked
before the key (`App::landing`, the asks' count). **Such a key does block** while the daemon is
slow: `catch_up` waits on this thread for one `RESPONSE_WAIT` at most, then sends nothing and
says `daemon slow ∙ the board is behind ∙ nothing sent`; what that landing reconciles (the
train, the status line, a parked focus) runs in the next `pump`, outside the key's wait. Only the
keys that read nothing (navigation, the frame) never wait.

**Background page reads and attachments (T-1314).** `app/background.rs` keeps one read in
flight per category (notes, archive, archived sessions, shell tail), on the client's reusable
read connection. A delayed reply never holds `pump`; note identity/revision and the snapshot
sequence reject obsolete answers. The archive keeps its displayed page while that read is
pending and replaces only rows it supplied. Attachment preparation loans the
board's own connection to a worker: the focus token belongs to that connection, so a disposable
read connection cannot hold it. A grant arriving after navigation is released, not attached.
Snooze/hand acknowledgements have one worker and coalesce repeated keys until their stamped
mark changes. Text-only creation and prompt submissions also await replies off the input
thread, with one submission in flight. Creation follows its card only if no later input moved
the person on; a refused draft cannot replace a newer editor. Attachment uploads still use their
existing synchronous lifetime: do not discard an upload before its consumer has answered.
Pending focus is not a refusal: board Enter stays on the board until its answer. The live
preview's retiring reader is polled, never joined by page navigation; no replacement reader or
attachment overtakes its fit restoration. Obsolete read-only captures are cancelled, killing
only their own client process group. A slow capture on the page still gets to finish. Process
exit/re-exec finishes cleanup before leaving.
The daemon's `server/responsive.rs` keeps reaping and terminal-opening reservations while tmux
runs on workers; wake waits for an in-flight reap, teardown waits for an opening, and a lost
client gets no late focus grant. The status-line write is also off the writer, one at a time.
Cross-board crown calls also park their replies while a worker waits for the peer. Receiving
an ask must remain possible while sending one: synchronous waits on two writers can form a
cycle. Completion records the outcome on the writer and uses the existing parked-reply road
for crown rules; an incoming ask newer than the outgoing call stays outstanding.

**Paths (D33b).** Per repo, keyed by `proj16` = sha256(canonical repo path)[..16]: sockets under
`/tmp/mesimon-<uid>/<proj16>/` (sun_path budget — a new socket must be added to the length test
in `daemon/src/paths.rs`), persisted state under `~/.local/state/mesimon/<proj16>/`, board data
under `<repo>/.mesimon/` (uncommitted, excluded via `$GIT_DIR/info/exclude` — **never
`.gitignore`**, per the README's write allowlist).

**tmux backend.** A private server (own socket, generated conf) — never the user's tmux. Session
name = `sid16`, the first 16 hex of the mesimon-minted session UUID; identity is never
discovered (D24). **A running server never re-reads the conf**, so a conf change affects only
fresh servers and must also be issued as a live command (see `install_pane_died_hook`).
**On macOS the server is started by `TmuxBackend::ensure_server` before the first pane** —
`posix_spawn` with the responsibility disclaimed, running `tmux -D` — so it answers to macOS
for itself (T-690); everywhere else the first `new-session` forks it as before. A `-D` server
lives on between its sessions (`exit-empty` off), so `server_alive` is `list-sessions`, never
`has-session`, which fails on an empty server, and `TmuxBackend::panes` is `None` only when no
server answers — the Codex cleanup probes the tmux socket on that alone, never on an empty
list. `folder_access` (`ls` through `run-shell`, the path in the server's environment and never
in the command, since `run-shell` runs under the person's own shell) is the one probe of what a
pane may read; `doctor`'s `private server` line and the daemon's `server_cut_off` notice both
ask it, and only `Operation not permitted` is the cut-off.

**A pane gets the user's own shell environment, delivered by a launcher, never by argv.** The
daemon captures it by running the user's login shell from a clean base env
(`daemon/src/shellenv.rs`, off the writer thread), filters it with a **denylist**
(`core/src/shellenv.rs`) because what a user may export is not enumerable but what mesimon must
withhold is, writes it to `<rt_dir>/shellenv.env` (0600), and every pane's real command line is
`mesimon exec --env <file> --set MESIMON_TICKET=… -- <argv>`, which applies the file, applies
mesimon's own variables last, and `exec`s. The pid stays the agent's and no shell runs. This
replaced per-variable `new-session -e K=V`, which spelled the user's whole environment — API
keys included — on a command line every user on the machine can read with `ps`. `PATH` also
rides `TmuxBackend::set_path`, because tmux takes a pane's PATH from the spawning client. A
live pane keeps the env it was born with; sleep/wake is how a session picks up a new one.

**The keymap is data (`core/src/keymap.rs`), and this is load-bearing.** Nothing in `ui/`
contains a hint literal and nothing in `app.rs` matches on a raw key. A keypress becomes a
`Verb` only through `keymap::resolve(scope, key, &ctx)`, and `App::dispatch` matches `Verb`
exhaustively — so a binding with no handler will not compile. Every `Binding` carries an
availability predicate over `Ctx`, and **the same predicate gates the key and its hint**: a key
that is hinted works, a key that is not available is inert. `Ctx` is built once per keypress and
per frame by `App::ctx()`. Chord tails (`d`, `a`, `z`, `^t`) are scopes with no parent, so a
stray key inside one resolves to `None` and cancels rather than acting; a prefix's `show` is the
single key. `prio: 0` means overlay-only — **a hint sits where it operates**, so a key about one
section is drawn beside that section and not in the footer. Twenty-four tests enforce the
product rules: no key bound twice in a scope chain, legacy-floor atoms only, no banned atoms,
one verb per key across screens, Shift on one axis, `q` pops, `?` everywhere. **Nothing reads
`avail` directly**: `Binding::live` (and `MenuItem::live`) is the one predicate every reader
asks, and it adds the two board-wide rules a joined team board carries — no session, worktree
or git verb on a content-only board, no ticket edit for a viewer — so a new binding never has
to remember them.

**Two atom families sit off the legacy floor, on two different clauses**, and `OFF_FLOOR` in
the test module is the whole list. `Key::ShiftEnter` is *ambiguous* — a terminal that cannot
report it sends a plain `Enter`, another verb — so every binding on it is gated on
`Ctx::rich_keys` and is unbound *and* unhinted where the terminal cannot spell it;
`Key::Ctrl('S')` took that same clause. The four Alt directions fail the other way: the modifier
is eaten and nothing arrives, so the key is inert rather than wrong. That is affordable exactly
while no capability stands behind the atom — every Alt binding must be a **nudge** and must
carry a legacy-floor spelling of the same move on the same screen, hinted. A third off-floor
atom needs one of these two clauses, argued, not a third one.

**Attention flow** (the hook set, the attention machine, exits, restart recovery) and
**the mod road** (T-577 onward: the probe, `auto`, native launches, the mod's half, the turn
roads, `ModUsage`) are described in `crates/mesimon-daemon/CLAUDE.md`.

**The one deciding hook is `mesimon gate`**, a separate subcommand precisely so `mesimon hook`'s
never-writes-stdout invariant stays literally true. It is the 32nd entry — `PreToolUse` matcher
`"Edit,Write,NotebookEdit"`, synchronous — and it refuses structured writes under
`<repo>/.mesimon`, the state dir and the state root above it (`~/.local/state/mesimon`, the
machine's files, T-1644), this board's `worktrees/` excepted; on the mod road the mod holds the same rules at `tool.call`,
in the same words, from the pane's `MESIMON_MOD_GATE_*` roots. **`core/src/verdict.rs`'s `Verdict` has `Deny` and
`NoOpinion` and no `Allow`, ever**; a repo-wide test asserts no source line puts `"allow"` or
`"ask"` in a `permissionDecision` position. The decision is local and static from argv, so a
dead daemon cannot make it fail open. **Bash is not hooked** and `docs/USING.md` says so:
command-shape matching is an evasion hole.

**The agent tier (T-84): eight tools, three named movers.** Every Claude session mesimon spawns
on the hook set's road (on the mod's, the mod registers the same tools, above)
carries `--mcp-config '<inline JSON>'` naming `mesimon mcp`, a stdio shim forwarding each
`tools/call` to `orch.sock` as `Envelope { principal: Agent { session } }`. **The config is
written to no file**, so a session mesimon did not spawn can never reach the tools and revoking
is "stop passing the flag". There is no bearer token, deliberately: the boundary is the 0700
runtime dir. The shim is untrusted and holds no policy. Tools: `get_ticket`, `list_board`,
`move_ticket`, `read_note`, `write_note`, `create_ticket`, `tag_ticket`, `raise_hand`. **No tool
takes a ticket id** — the ticket comes from the session binding, so there is no ownership check
to get wrong. `to_column` is a plain string validated server-side, never an enum, because column
names are the user's words. `core/src/mcp.rs` holds the definitions, the description lint (no
second person, no imperatives) and the ≤820-byte cap. **A crown receipt's `seen` comes from
`Daemon::receipt_seen`, never `seen_token`** (T-1035, T-1042). Only an identified launch, ask
or merged notice grants its own turn allowance (`crownreceipt`); a foreign prompt or needs-you
stop revokes it. Any receipt outlives its seat's own motion inside the pane and the board's
rules moving the card (T-1277); a refusal of one names what changed or revoked it
(`receipt_news`). A read's stamp stays strict and is distinct from every receipt.

`mcp::agent_allows` is an **exhaustive match over `Command` with no `_` arm**: a new wire command
will not compile until someone decides whether an agent may send it. That is the enforcement for
the never-tier — no spawn, no kill, no delete/archive/rename, no workspace, no merge, no diff,
no tag registry writes, no session read at any tier. The crown's keyed tools are the named
exceptions; its `archive_ticket` is further gated by a board switch a person turns on
(`Board::crown_archives`, T-590, off by default), and its `watch_ticket` by one a person may
turn off (`Board::crown_watches`, T-712, on by default since T-732), which has the board wake
the crown for a person's ticket and lets the crown's `ask_agent` reach its agent as one it
started (T-734); its `sample_agent` (T-973), the one session read, by one it may also turn off
(`Board::crown_samples`, on by default). `authorize()` is real for `Agent`: `Resource::Session`
is denied outright but for `Action::SampleAgent`, and so is `Mutate` on `Resource::Board`.

**Schema evolution.** Every new `SessionRecord` field must be `#[serde(default)]` — the defaults
*are* the migration (back-compat fixture test in `core/src/board.rs`). A parse error
**quarantines** the file (bytes preserved as `<name>.quarantine-<ms>`, board up on a default,
notice in the advisory row) rather than killing the daemon. Each of the ten state files carries
its own `schema_version`; a file from a newer build is left untouched and its writes are
**barred** rather than downgraded. Every save goes through
`persist_columns`/`persist_sessions`/`persist_worktrees`/`persist_queue`/`persist_started`/
`persist_costs`/`persist_crown`/`persist_train`/`persist_forge`, which honour the bars — never call `store::save_*`, `worktree::save_bindings`,
`askqueue::save`, `started::save` or `cost::save` directly. `board.sessions` and the crown
ledger's fields are `Tracked` (T-839): any `&mut` marks them and an unmarked one is not
serialised, so a tick stage reads before it writes. `crown.json` (T-602) is the crown's
wake ledger, so a restart neither loses a wake nor says one twice; `train.json` (T-635) keeps
the merge train's rebase asks whose turn is still open, so a restart mid-rebase keeps the hold; `forge.json` (T-752) keeps each ticket's PRs, so a
restart's first snapshot carries them. `merges/<ticket>.json` (T-2045, `server/merging/record.rs`)
is one merge from before its base moves until its notice is settled (`merging`, `landed`,
`dispatched`), so a killed daemon's successor finishes it once; the git making the merge holds a
lock on it, and without a record that can be written and read back no merge is made. `crown-acts.jsonl` (T-1162, `daemon/src/crownacts.rs`) is
not one of those: an append-only log like the feed, one `core::crownact::CrownAct` per crown act,
written at once from `crown_mark` and rotated to `.1` at 1 MiB, read by the TUI straight from the
file for the ticket page's conversation. It holds board facts and a key of the words an act
carried, never their text (D11). The ask queue's starts and wakes ride `queue.json` (T-418) and come
back after a restart; a queued PANE ask is memory-only on purpose and dies with the daemon.
Per-agent state (turns, asks, hands, receipts, reservations) is keyed by `core::seat::SeatKey`
(T-2032): the ticket for its primary agent, the ticket and session for a named helper
(`SessionRecord.role`). Session-scoped code passes the session's own seat (`rec.seat_key()`), never
its ticket, which always means the primary. The crown's four tools on a helper are one command,
`AgentHelper` (T-2036, `server/crownhelper.rs`), resolved by name and tier to a session at the
call; a dialog reaches the crown as a board-issued handle (`dialog_handle`), so an answer finds
its session before anything is authorized. `sessions.json`, `queue.json`, `crown.json` and
`columns.toml` take a newer stamp only while they hold a helper, `ticket.toml` only while a
helper's mark is up.
`started.json` (T-441) keeps every conversation a spawned session held, out of the External
drawer after the record is gone; `costs.json` (T-327) keeps every transcript a ticket's sessions
held, with how far it is read and its tokens by hour. The machine's quota reading is not a state
file: `~/.local/state/mesimon/usage.json` is a shared cache, merged per provider. `SessionState` is matched
non-exhaustively in places: use `state.is_live()` for working-set membership and
`state.has_pane()` for pane existence. `Sleeping` is live-but-parked. **`Idle{Background}` is
working, except to words** (T-599): a queued ask, the crown's ask and the crown's wake land on it
(`quiet::holds_against_words`); the train, the parks and the working set never decide it by time.
A queued ask of plain words for a ticket's primary also passes that ticket's helpers
(`ask_passes_helpers`, T-2114); plans, wakes, starts, `!` and `/` lines do not.

**Worktrees and merge (M4a).** Workspace is a per-ticket field (`Ticket.workspace`); worktrees
live under the state dir at `worktrees/<KEY>-<slug>/` on branch `msmn/<KEY>-<slug>` (slugger in
`core/src/workspace.rs`; **argv arrays always** — a ticket title is an injection vector).
Provisioning is lazy, off the writer thread, and the parked spawn replays on ready. Bindings
persist in `worktrees.json`, with an ownership marker in the git admin dir and pid-bearing locks
with a crash-safe sweep. **A binding is a list of legs** (`worktree::Binding::legs`, schema 2):
one git repo each, the root's unnamed; on a workspace root every census repo gets a leg on the
same `msmn/` branch inside one container, and flags, merge, locks, diff and teardown iterate
legs — never `paths.repo_root` alone. **Merges are ff-only.** **The board's own merge is off the
writer** (`server/merging.rs`, T-2045): a worker reads the branch, the writer judges the ticket
again, a worker fast-forwards, and what would meet that merge waits for it (`tree_held`,
`waits_for_merge`, and `phone_waits_for_merge`) until its notice is typed, or on the mod road until
the mod says the agent has it (10 s at most, T-2069), or until its agent is
found at work after a restart, and while a landed one waits for the disk; a stop waits for git and
at most 10 s for the keys. Only the tips in the merge's record are ever merged. A branch reads merged by ancestry *or* by
patch-id against one target ref — and that comparison **writes nothing**, because README promise
1 does not allow a loose object in the repo. The DONE gate and the delete gate go through
`ticket_merged`, and **they must answer as the card does**. Teardown waits for the reaper: never
remove a live cwd.

**One claude per ticket; the second seat is a shell.** `spawn_session` refuses a `Claude` spawn
when `Board::live_agent(ticket)` finds one (a parked one holds the seat); resume and wake
re-enter an existing record and are not gated. Everything that picks "the" agent of a ticket —
`pane_target`, `board_enter`, `auto_move`, `card_glyph`, the worktree lock — assumes one.

**The `!` terminal is per ticket and never a session (T-366, T-2030).** A ticket page's `!` opens
`msmn-term-<ticket ulid>` (worktree or checkout), no record; the daemon lists live terminals in
`Response::Board.terminals` with the pane each is (`server/shells.rs::Terminals`). Enter on its row
is `OpenTerminal`; `x` is `CloseTerminal`, the local person's alone, which ends the pane the last
frame drew and only at its prompt, on a worker (`responsive.rs`) with the kill guarded in tmux.
While one is open, opening or closing, `terminal_holds` refuses the ticket's archive, snooze and
delete, and defers a teammate's archive: on a shared checkout no teardown would ever end it. A tmux
listing that failed over an answering socket is an error, never an empty board. `msmn-term` is a prefix of
every ticket's name, so a tmux target for it is spelled `=msmn-term`. `Bash` records saved before
T-2030 keep their own roads until closed; nothing in the TUI starts another. A shell's `foreground` (tmux's
`pane_current_command`) lives in a daemon-side map and rides the snapshot only — never
`sessions.json` — and `glyphs::is_working` is what makes a busy shell spin.

**Leaving a Claude session is the same as sleeping it.** Ctrl+C, `/exit` and Ctrl+D end the
process, never the conversation, so a clean exit parks the record as `Sleeping` and the ticket
keeps its worktree lock. The gate is the same predicate `resume_session` judges it by afterwards
— park exactly when wake would succeed. `/clear` and `/resume` are **not** exits: they end the
conversation inside a living pane, and neither may relabel a real death.

**One hard visual rule: exactly one saturated colour on the board**, reserved for needs-you
(`Theme::attn`; `test_attn_provenance*` enforces it), nothing else ever. The one other hue is
the standing-warning yellow (`Theme::warn_text`, T-2177, the person's decision): quiet by
law (`assert_warn_is_quiet` in `test_chroma_law`: AA on the ground and the selected row, at
least 12 C* weaker than needs-you and ΔE 20 from it), and bold ink where the terminal has no
second yellow (16 colours, mono, the Amber theme). Rendering goldens live
in `mesimon-tui/testdata/golden/`. The L1 laws ban SGR 2/3/5/9, reserve SGR 4, and admit a box
glyph only on a recorded frame perimeter, inside a recorded picture (`App::mascot`, the pairing
QR's `App::qr`), and in a raised hand’s answer gutter (the quiet `│` stem and the
`╰─▸` connector). The two named block codepoints are `▉` and `▎`. `MESIMON_THEME` and `MESIMON_COLOR` force
flavor and profile.

**Anything resolved from the user's environment — the editor, the opener, the notifier, the
sound, the ticket-shell seam — is set in `lib.rs::run`, never `App::new`**, so no test or golden
sees a developer's `$EDITOR`, opens a browser, or makes a noise.

Mesophon's rules (no build step, the CSP, the paired phone's writes) are `web/mesophon/CLAUDE.md`.

## Traps that were measured

Each of these cost a debugging session. They are facts about other people's software, so they
will not show up in our tests until they break something.
The traps about Claude Code's hooks, its mod engine and git are in `crates/mesimon-daemon/CLAUDE.md`;
the terminal's (iTerm2, kitty, tmux's XTVERSION) in `crates/mesimon-tui/CLAUDE.md`; a test stub's shell
(bash 3.2's `read`, dash) in `crates/mesimon/tests/CLAUDE.md`.

- **An Enter sent *with* the text is swallowed by Claude's paste detection.** A prompt is a
  bracketed paste and then a *separate* `send-keys Enter`.
- **A prompt must never ride argv.** Commander dispatches a title that names a subcommand
  ("doctor", "update") to that subcommand, and `--` does not shield it.
- **`SessionStart` fires *during* startup**, so a single Enter on that edge loses a race it lost
  in the first real use. The press repeats every 500 ms until the `UserPromptSubmit` ack, and
  stops outside `Spawning`/`Idle`/`Running` so a startup modal is never answered for the user.
- **…and before Claude asks for raw mode or bracketed paste.** tmux's `paste-buffer -p` brackets
  only for an application that asked, and has no format that says whether it did, so a paste on
  that edge is echoed and cut by the cooked tty (T-570). Launch words go only into a composer
  `agents::claude::composer` reads off the screen. **Exactly one Ctrl+C clears a composer that
  holds text; a second exits Claude** — the resend sends one, only into a box seen holding text.
- **A pty in canonical mode keeps only 1 KiB of a line**, which is why long prompts are pasted
  rather than typed.
- **macOS caps unix datagrams at 2 KB**, which is why the hook transport is SOCK_STREAM one-shot.
- **A `connect()` on a unix socket path can still succeed for a few hundred microseconds after
  its listener's `close()` returned** — XNU routes it into the dying backlog. A liveness probe
  that reads "connected" as live is right to; a test that closes and probes at once must wait
  the kernel out (`native_quit_requires_live_listener_not_a_stale_wrapper_socket`).
- **`tmutil addexclusion` stalls 11 s on TCC** — keep it detached.
- **strip invalidates the linker's ad-hoc arm64 signature**; the macOS binary is deliberately
  not stripped, and the symptom elsewhere is SIGKILL.
- **`/proc/self/exe` reads `…/mesimon (deleted)`** the moment an install renames a new file over
  the running one. Ask for the binary's path through `mesimon_core::exe::current_exe`, which
  caches the first answer and strips the suffix; a core test scans `src/` for a raw
  `std::env::current_exe`. Under Homebrew on Linux it names the versioned keg
  (`Cellar/mesimon/<v>/bin`), which `brew upgrade` deletes; `current_exe` takes it through
  `opt/mesimon`. macOS names brew's `bin/` link, which survives.
- **`pgrep -f <pattern>` matches the shell that runs it**, whose own argv holds the pattern: a
  `while pgrep -f …; do sleep 5; done` never ends (T-599's ten hours). Wait on a pid, a pidfile
  or `pgrep -x`, never on the command's own words.
- **`log` is a zsh builtin** — use `/usr/bin/log`.
- **The libc crate deprecates its `time_t` alias on musl**, so spelling `libc::time_t` warns in
  the Linux builds only. Let a call's signature infer it; `ci/build-linux.sh` clippies each musl
  target with `-D warnings`.
- **A tmux pane id is unique per server, and the server exits with its last session.** A wake
  that kills the only session restarts the server, and the new pane is `%0` like the old one;
  a pane identity must carry the server pid (`#{pid}`) beside `#{pane_id}`.
- **A distro tmux before 3.6 can lose a pane's exit** (T-917; a reason Linux bundles its own
  since T-1097, reachable still under `MESIMON_TMUX_BIN`): with libutempter (Debian, Ubuntu),
  a fast-exiting pane can read `pane_dead=1` with no status, stay a zombie and fire no
  `pane-died`. `nudge_unreaped` raises SIGCHLD at the server; a GitHub runner also has `gh` in
  `/usr/bin`, ahead of a test stub that only the daemon's PATH carries.
- **macOS keys a process's access to Documents, Desktop and Downloads to its *responsible
  process*, inherited at fork** (T-690): a tmux server forked by the first `new-session`
  answered to the terminal app that opened the board, and once that app quit — and the
  kernel's cached allow lapsed, a week later — every pane read `Operation not permitted` on
  the checkout, agents died at launch in 40 ms and worktree workers could not commit, with
  nothing in mesimon changed. `responsibility_spawnattrs_setdisclaim` + `tmux -D` makes the
  server its own responsible process; macOS then prompts once per tmux binary and keeps the
  answer by path **and code hash**, so a rebuilt `vendor/tmux/tmux` asks again, a platform
  binary (`/bin/ls`) is refused with no prompt, and a binary that sits under `~/Documents`
  (the dev tree's vendored tmux, under `MESIMON_TMUX_BIN`) asks on its first start because it
  page-faults its own text. `tmux -S <sock> run-shell 'ls <repo>'` is the diagnosis.
- **A file written from a Claude Code session carries `com.apple.provenance`, and Gatekeeper
  scans such an executable at its first exec** (T-738): the stub an e2e writes is held 0.2–0.7 s
  before its first line on an idle machine and seconds under the suite's load, `ps` already
  naming `/bin/sh claude-stub.sh` at 0 CPU — nothing of mesimon's. `xattr -d` returns 0 and
  removes nothing. A test that signals a stub waits for a fact the stub writes, never a timer.
  The installed `claude` and a released `mesimon` are assessed once and cached: a real launch
  pays nothing (measured, 60–70 ms pane to answer).

## Test infrastructure

E2e tests each own a `/tmp/msmn-e2e-<name>-*` dir and run their daemon as a **subprocess** under
a Python supervisor (`ci/test_guard.py`, spoken to from Rust by `ci/test_support.rs`; Python 3 is
a test dependency only, nothing shipped uses it) that outlives a panicking or killed test and
reaps the daemon, its private tmux server and the registered dirs. The daemon's env is built
**per child** (`TestFixture::set_env` / `Harness::boot_with_env`) and every `MESIMON_*` in the
test process is dropped on the way, so **a seam set with `std::env::set_var` never reaches it** —
`TestFixture::new` panics on one. A failing test echoes its children's `child-N.log` before
teardown. A timeout, a cleanup failure or a skipped test is reported as what it is, **never as a
pass**.

`python3 -B ci/test-run.py [-- cargo test ...]` is the bounded entry point CI and the release
gate use: a 20-minute deadline (40 with `--both-roads`), a lock per build output, and an audit
that every fixture reported `cleaned`. `--jobs N` caps build jobs and test threads; unbounded by
default, so the plain cargo commands stay the inner loop at their usual speed. Checks run once by
default; release verification uses `--both-roads` to add the full mod pass, which runs **beside**
the first pass (T-1101): it waits on cargo's lock while the suite builds, then both roads run
their tests at once, with the mod road's lines prefixed `mod | `. A
single-road stamp does not satisfy the release gate. `ci/release-prepare.sh` wraps the gate for
a release and warms the release builds beside it (the release skill has the order). It uses
Cargo and nextest's default parallelism unless invoked with `--jobs N`.

For a long check, start the runner in the background and keep the path on its first
`Completion record` line. Read it after the background notification, or wait for a bounded
interval with the following command.

```sh
python3 -B ci/test-run.py --wait "$record" --timeout 30
```

The command prints JSON and returns the runner's exit code. Exit 124 with `result: null`
means the check was still running at the end of the interval. A finished record keeps
`started_at`, `exited_at` (Unix seconds), the numeric `result`, and the absolute path to
the runner's log. These survive a late read and a check that emitted no output. The
record and log live together in the user's temporary lock directory.

Starting the same check again in the same working directory supersedes a copy still
waiting for locks or executing tests. The command, roads, environment and job settings
identify the check. The earlier runner cleans up its own children and records a nonzero
result with `superseded_by` pointing to the replacement. Nested runs and exclusive gates
keep their existing lock order. Standalone scripts take the machine lock. Scripts that
use the checkout's Cargo artifacts can declare them with `--cargo-manifest path/to/Cargo.toml`,
as the Codex and agy rigs do.

**Bounded runs in different worktrees overlap** (T-830): a run locks each Cargo target/build
directory it writes (as cargo resolves them, config included), so only runs sharing build output
take turns, and the waiting one prints `== waiting (not testing yet)` with the holder's pid,
checkout and phase (`running tests`, `pruning the build cache`, …). `--exclusive` (the release
gate) waits for every run and holds new ones off. The locks live in `/tmp/msmn-test-locks-<uid>/`.

If a fixture is ever left behind, `tmux -S /tmp/mesimon-501/<proj16>/tmux.sock kill-server`
cleans it and its `owner.json` says what it owned. **Never sweep every mesimon socket or `pkill`
by name** — a dogfooding session's own board is among them.

**Ticket worktrees build under one shared cargo config** (T-1193): `.mesimon-worktree-init.sh`
writes `<state>/worktrees/.cargo/config.toml` each time a worktree is cut, and cargo reads it for
every worktree under that directory. It turns incremental compilation on (`Cargo.toml` keeps it
off for the checkout), sets `jobs = 4`, and points `rustc-wrapper` at a copy of
`ci/rustc-slot.py`, which lets six compilers run at once across all of them
(`MESIMON_RUSTC_SLOTS`; a slot is a file lock the rustc process itself holds, so none can leak).
Each `cargo` capping its own jobs is what took the machine down on 2026-11-10: `cargo ut` was
53 s alone and 600 s beside three other builds. Four worktrees rebuilding the unit tests at once
after a core edit: 98 s each as cargo ships, 18 to 21 s each under this config. The incremental
cache is 4 to 6 GB a worktree; the init script deletes it from a worktree whose branch is in the
checkout's history and that has not built for an hour. The checkout itself, and a worktree kept
outside mesimon's state directory, build as cargo ships.

On macOS, the runner skips the closing prune for a ticket worktree's own Cargo output
when `debug/deps` has at most 50,000 entries. The entry count tracks the directory scan
cost and matches the pruner's existing cleanup threshold. When pruning is needed, the
runner keeps the output lock through the prune.

**The runner's closing prune reads each executable once** (T-1193): `ci/prune-deps.py` first
deletes the test executables newer links have superseded (two newest of a target stay), then
lists the objects of what is left, four `nm` at a time, and keeps each list in
`target/debug/.msmn-prune-objects.json`. Before, it ran `nm` over every executable ever linked
after every run: 138 s in a freshly seeded worktree, behind a 2 s test.

**The e2e files build as six area binaries** (T-1197): each directory under
`crates/mesimon/tests/` with a `main.rs` is one binary and each file beside it a module, so
`--test agents hook_e2e::` runs one file. They were 84 binaries. Measured side by side on
2026-11-11 after a one-line core edit: building all of them 52 s and 136 CPU-seconds as 84,
16 s and 25 as six; nextest's listing of the fresh executables 105 s and 8 s (macOS scans each
new executable at its first exec, about 2.5 s apiece that night); 2.6 GB and 0.5 GB of cache
and executables. An edit to one test file builds as fast as before, because the compiler redoes
the edited module only. A file its area's `main.rs` does not name is never compiled:
`common/guard.rs` fails on one.

The test seams (every `MESIMON_*` a test may set), the e2e pattern and the six areas are `crates/mesimon/tests/CLAUDE.md`.

**Test boards** (T-1463) use `ci/demo/testboard <scenario> [--bin B]` to lay a throwaway board
with its own repository, `HOME`, daemon, and tmux server. The scenario comes from
`ci/demo/scenarios/` or a TOML file. `ci/demo/scripted_agent.py` runs the launch's own hook
commands through `MESIMON_CLAUDE_BIN` and talks to `mesimon mcp` as Claude Code does. By default,
testboard opens the TUI and cleans up on quit. `--check` plays the scenario's `[[check]]` steps
headless and checks the ticket files. The default binary is the checkout's build. See the
docstring of `ci/demo/testboard.py`, `hands-that-stay.toml`, and `ci/demo/testboard_test.py`.

`--hold` prints one JSON environment object on stdout when the board is ready. Keep stdin open
while driving the board, then close it to dispose of the board. An external driver can use the
object as its subprocess environment and `REPO` as its working directory. `--exec` takes a
command and arguments after the testboard options. It prints the same JSON first, runs the
command with that environment in `REPO`, and returns the command's exit status after cleanup.
Launcher diagnostics go to stderr. Use the advertised driver socket for a separate TUI tmux
server so it is disposed of with the board. The supervisor records the daemon, wrapped command,
tmux servers, and their processes in `owner.json` (also available as `TESTBOARD_OWNER`).
It tracks private sessions across reparenting and stops the recorded processes on EOF, command
exit, Ctrl+C, HUP, TERM, or launcher crash before removing the board's runtime and temp directories.
Continued session ownership requires a live recorded member with the same birth time.
An external `--hold` driver owns the processes it starts outside the board's private tmux.

If the supervisor is lost too, run `ci/demo/testboard --cleanup RUN_DIR` with the launcher's
reported run directory. The same command disposes of a board left with `--keep`.
Stop only processes you started, by PID. Never use `pkill` or `killall` by pattern.
macOS `pkill` treats arguments after the first pattern as additional patterns.

```sh
ci/demo/testboard hands-that-stay --bin /absolute/path/to/mesimon --exec /bin/sh -eu -c '
    "$TESTBOARD_TMUX_BIN" -S "$TESTBOARD_DRIVER_TMUX_SOCK" -f /dev/null \
        new-session -d -s verifier -x 120 -y 30 /usr/bin/env "$MESIMON_BIN"
    # Drive or capture the verifier session here.
'
```

**Live test boards** (T-1479): a scenario with a `[live]` table (`hands-that-stay-live.toml`)
runs real agy sessions on the model it names and scripts nothing; its `[files]` lay the
repository. agy alone takes the person's own HOME (its sign-in), through a wrapper named by
`MESIMON_AGY_BIN`; the daemon reads agy through a view folder (`MESIMON_AGY_HOME`) that trusts
only the throwaway repository and links agy's `brain` and `conversations`, as `ci/rig/agy.py`
does. The interactive board opens once its seats are ready (launched on the named model, tools
connected, brief sent), never waiting on a hand or a model call; `--check` alone waits until
each ticket has a hand its own agent's transcript shows as a raise_hand call on the named model.
A failed start stops with its reason and cleans up, and nothing substitutes. Each run leaves one conversation per seat in agy's list. Its
`--check` is a paid live run (`ci/demo/live.py::check`); the scripted scenarios stay the
offline checks.

## Release notes

Use the `release-notes` skill (`/release-notes`). Lead with the concrete user-visible change,
then the controls and limitations needed to use it. Keep release notes free of stories, jokes,
metaphors and debugging history. Edit `CHANGELOG.md` and preserve release headings and dates —
`core/src/relnotes.rs` compiles that file in, and `cargo ut` asserts every heading is dated, the
tags are unique and newest-first, and the top entry is `v{CARGO_PKG_VERSION}`.

**Public text is about mesimon** — the site, the README, `docs/`, release notes: no author
biography, location, origin story or self-praise. A line stays only if a reader needs it to
decide, install or use the tool (T-648 took "writes it in Israel" off the site).

## Boundaries

- Apache-2.0 core. **The paid Teams relay is a separate, private repository (`mesimon-relay`)**
  that builds against this one as a sibling checkout; its clients — `crates/mesimon-team`,
  `crates/mesimon-web`, `web/mesophon` — are Apache and live here. Never bring relay code into
  this repo (CONTRIBUTING.md records the CLA rule). `mt/` is gitignored research scratch.
  Relay work happens in a worktree of its own, never in the author's relay checkout:
  `mesimon-relay/CLAUDE.md` has the recipe.
- **A client contract change that needs a relay half** carries it on a relay branch
  named after the same ticket (`msmn/<KEY>-…` in `mesimon-relay`), built and tested against
  this branch. A client-only change needs no artificial relay commit or branch.
- **The three README promises.** A strict write allowlist: mesimon writes to `<repo>/.mesimon`,
  the state dir, `$GIT_DIR/info/exclude`, the worktrees it cuts and the remote-tracking refs an
  opt-in fetch updates, and nowhere else. No config mutation: `doctor` prints fixes and never
  applies them. **Zero prompt injection**: mesimon adds, removes and reorders no token of the
  conversation — the MCP tool definitions and the agent brief (on by default; the README shows it
  word for word, T-850) are the two named, consented exceptions. Don't write code that violates them, and don't reword promise 1 unasked — its full text in
  `docs/PROMISES.md` or its line in the README.
