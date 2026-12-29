---
name: adding-things
description: The recipes for adding to mesimon — the complete set of places a change touches for a wire command, a key binding, a column setting, a launch flag, a theme, a machine pref (a prefs.json key), something the mouse can pick, a card or ticket-page visual, the shin mascot, or an e2e test. Load before adding any of these.
---

# Adding things: the recipes

From `AGENTS.md`, whose rules still apply.

Each list is the complete set of places a change touches. The compiler finds most of them (the
exhaustive matches are the mechanism); this is the rest. **If a step is missing here, add it
here.**

**A wire command** (something the TUI or an agent asks the daemon to do):
1. `core/src/command.rs`: the `Command` variant — its serde `snake_case` name is its wire name
   and its activity-feed name — then `Command::meta()`: read or mutate, logged or not, which
   ticket. Exhaustive; a new variant does not compile until classified.
2. `core/src/mcp.rs::agent_allows`: may an agent send it? Exhaustive, no `_` arm. Almost always no.
3. `daemon/src/server.rs::handle`: the dispatch arm, calling a `Daemon` method. Only
   `place_ticket` moves a ticket.
4. The sender: a `Verb` in the TUI (next recipe) or a tool in `mesimon/src/mcp.rs`.
5. An e2e if it touches a pane or the disk.

**An agent command's field, or a field of its answer** (T-1889): an install replaces the binary
under a running daemon, so a shim meets a daemon older and newer than itself. The rule is on
`MCP_PROTOCOL` (`core/src/command.rs`), the floor `v0.1.0-beta.24`.
1. A request field whose loss would change what the request does goes in a **command of its own**
   (`AgentRevisePlan`, `AgentHandDetail`): beta.24 to beta.32 drop a field they do not know and run
   the rest. `core/src/command/frozen_fields.rs` turns red on a field added to a command they have:
   list it in `LOSSY` with its reason only if the loss is harmless. No field ever leaves a command.
2. A later daemon refuses an unknown field by name (`daemon/src/server/mcpcompat.rs::dropped`). A
   field that is left out when it is `false` or `[]` joins `LEFT_OUT_AT_DEFAULT` there.
3. An answer gains only fields with `#[serde(default)]`, and loses or retypes none. A new answer
   variant or a shortened answer raises `MCP_PROTOCOL`, keeps the old shape for a lower number
   (`mcpcompat::wire_reply`, `handle_agent_for_reader`), and adds
   `crates/mesimon/testdata/mcp_replies/<n>.jsonl`, captured from a daemon.

**An MCP tool** (T-1573 named the places): the `tools()` entry (lint-clean, inside
`MAX_TOOL_BYTES`), a `ToolCall` variant and its `parse_tool_call` arm, `agent_allows`,
`tier_needed_by` and `tier_needed_by_tool`, and the registry tests (`tool_catalog_names_and_order`'s
count and names, the tier table's `calls`, `every_tool_has_an_allowed_command`) in
`core/src/mcp.rs`; `mesimon/src/mcp.rs`'s `ToolCall` → `Command` map and its rendering of the
daemon's `Response`; `handle_agent`'s arm and the agent-command list beside `handle` in
`daemon/src/server.rs`; agy's eager list or its lazy-tools comment (`daemon/src/agents/agy.rs`);
`tests/tools/mcp_e2e.rs`'s `tools/list`; and a rig case (AGENTS.md).

**A key binding:**
1. `core/src/keymap.rs`: a `Binding` in that scope's list (keys, `avail` over `Ctx`, `hint`,
   `mutates`) and a `Verb`. A fact `Ctx` lacks is a field on it — `Ctx` derives `Default`, so
   that is the struct plus `App::ctx()` in `tui/src/app.rs`, nothing else. A new `Scope` also
   goes in `Scope::ALL`, in `parent()`, `word()`, `bindings()` and in `scope_list_is_complete`'s
   `index()`, or it is validated by nothing; a BARRIER scope (parent `None`, every key its own)
   joins the exemption list in `q_pops_and_help_is_everywhere` — `?` is text in a text field.
2. `App::dispatch` in `tui/src/app.rs`: the arm. The match is exhaustive, so the compiler
   points at it.
3. `cargo ut` runs the keymap validators. A hint that shows on the board changes the board
   goldens — remint, then review the diff by eye.

**An agent prompt** (a message the board types into an agent's composer):
1. Add the kind, default, fields, and settings order to `core/src/prompts.rs`. Carry the
   optional template through the columns reader, writer, and doctor scalar reader in
   `daemon/src/store.rs`. Render the person's words with `board.prompts.render` at delivery.
2. Add its editor row to `keymap::PROMPT_ITEMS`, `prompt_of`, and the prompt editor in
   `tui/src/app.rs`. Clearing the field restores the default. If delivery has a switch,
   test that turning it off keeps the edited template and suppresses delivery.
3. Review both Agent prompts goldens, the round trip in `tools/brief_offer_e2e.rs`, and the
   rig case at the receiving agent's real tier.

**A column setting:**
1. The field on `core/src/board.rs::ColumnSettings` — `#[serde(default)]`,
   `skip_serializing_if` its default. It reaches disk inside the column's `[[columns]]` table
   and the TUI on the snapshot for free. If its default is today's behaviour, no schema bump;
   if an older build *dropping* it would widen what a spawn or an agent gets, bump
   `COLUMNS_SCHEMA` (`daemon/src/store.rs`; the doctrine is on the constant).
2. `board::template_settings` if the four template columns should carry it — the one place a
   column name is read as a literal.
3. The reader (`automove`, `train::plan`, `place_ticket`'s gate, `agents/claude.rs::flags`,
   `agent_tools_for`, `reclaim_columns`) reads the ticket's column through `Board::column`,
   never a name. `Board::set_column_settings` validates cross-column references.
4. `ColumnSettings::summary` (doctor's `columns` line, the dialog's details) and a `MenuItem` in
   `keymap::COLUMN_ITEMS` with its `Ctx::col_*` word, filled in `App::ctx()`.
5. `core/src/proposal.rs` (T-1573), so a crown's proposed change to it reads right: its row in
   `SETTINGS` (the key, the dialog's label and section), its word in `setting_word`, and in
   `setting_impact` whether turning it on makes the board act by itself or turning it off opens
   a gate. `the_settings_table_names_every_field_a_column_has` does not compile until the field
   is listed there.

**A launch flag** (a column's, a tier's — anything a spawn and a wake must both carry): a
`LaunchContext` field filled in `Daemon::launch_context`, then `agents/claude.rs::flags` AND
its `resume` owned-pair list (a wake replays the stored argv), and `agents/codex/mod.rs::prepare`.
A tier is `core/src/tier.rs`; which one a ticket launches on is `tier::Book`, never a field read.

**An agent provider** (T-1225 added agy this way; Codex and Claude are the other two):
1. `core/src/board.rs`: the `AgentProvider` and `SessionKind` variants (their serde words are on
   disk), every method on both, and a `SessionRecord` field for the provider's own conversation
   id, `#[serde(default)]`. `core/src/tier.rs`: a built-in id, `Effort::ring`, `Book::get`.
   **A build before the variant cannot decode its word, and sets a file it cannot decode
   aside**: `daemon/src/store.rs::provider_is_agy` and `kind_is_agy` are exhaustive on purpose,
   and every file that can hold the word (`tiers.toml`, `columns.toml`, `sessions.json`,
   `queue.json`) is stamped past the older build when it does (`COLUMNS_SCHEMA_AGY`).
2. `daemon/src/agents/<name>.rs` implementing `AgentAdapter`, and its arm in `agents::adapter`.
   Launch files go under the state dir and ride argv (promise 1); a provider with hooks runs
   `mesimon hook --event <Its own names>` and maps frames to the neutral signals (`Ready`,
   `TurnStarted`, `TurnEnded`, `Attention`) in `parse_hook`, never to Claude's.
3. The compiler finds the exhaustive matches. It does not find the comparisons: grep
   `== SessionKind::` and `!= SessionKind::` in `daemon/src/server.rs`, `server/mesophon.rs`,
   `server/crownwake.rs` and `core/src/quiet.rs`, and every `if … { "codex" } else { "claude" }`
   (daemon, TUI, `web/mesophon/*.js`), where a new kind silently takes the other arm.
4. Words into its pane: `spawn_session`'s prefill, `paste_at`, `wake_with` and
   `send_launch_words` each branch on the kind; a provider with no road yet refuses there.
5. A stand-in binary under `tests/common/`, its seams in `DAEMON_SEAMS` and `tests/CLAUDE.md`,
   and an e2e in `tests/agents/`. The stand-in proves the wire; what the real CLI does is
   measured on it and written in STALE-MAP.

**A theme:** a `static` `Palette` in `tui/src/theme.rs` (every profile, hand-authored — never
nearest-matched), a `Flavor` variant and its arms in `palette`/`name`/`blurb` (the compiler
finds them), a `Kind` for the law or a fourth clause argued in `test_chroma_law`. `cargo ut`
runs the laws over `Flavor::ALL`; a tag ring must skip the accent's hue band and the ground's.
The picker, the prefs file and the goldens need nothing — rows come from `Flavor::ALL` and
goldens are colourless.

**A machine pref** (a `prefs.json` key; T-361 lets a board override most of them):
1. `core/src/prefs.rs::PrefKey`: the variant, its `name()` (the JSON key), `label()`, and
   whether `board_overridable` — machine-only is for a key about the terminal or the person (and
   the machine-only list in `key_names_are_unique_and_the_terminal_keys_are_machine_only`); a
   named value joins `is_bool`'s exclusions.
2. `tui/src/prefs.rs`: the `Prefs` field, `load`, `body` (a named value gets the foreign-value
   clause), `word`, and `overlay` if a board may set it, else `BoardPrefs::is_set`'s `false`
   arm; a round-trip test.
3. The `Ctx` field and `App::ctx()`; the `MenuItem` in `SETTINGS_ITEMS`/`NOTIFY_ITEMS` (its
   `label` is the name alone), its place in `settings_items` and `SettingsSection::for_verb`,
   and its `keymap::value` arm — what the Settings page draws beside the name; the `Verb` and
   its arm through `set_pref`. `keymap::pref_key` names the row's key, and board scope then
   cycles it with no further code.
4. The push, if anything outside the TUI consumes it: a `push_*`/`reconcile_*` pair for the
   daemon, `From<&Prefs>` in `notifier.rs` for the notifier, `drive_caffeine` for power. A value
   that must hold with no board open (a kill switch) is read by the daemon from both files
   instead, at the moment it decides (`modroad::read_setting`, T-574).
5. A `doctor` line via `load_home()`.
**`App::prefs` is the resolved view** (machine under this board's overrides): a test seeds it
with `seed_pref`, never by assignment, and `save_prefs` writes `machine_prefs`.
**A row's `detail` says one fact the label lacks** (what the value means, what it costs, or why
the row is inert), never what Enter does and never the label again; empty is fine. Three
spellings name Enter: `∙ enter again confirms`, `{error} ∙ enter tries again`, `∙ enter copies
it` (`keymap::HINT_ENTER_WORDS`; `a_hint_never_explains_enter` reads the source, T-677).

**A standing warning** (T-2177; the warnings spot beside the quota and its dialog, `i`):
1. The daemon says it as a `Notice` on the snapshot (`Notice::new(kind, text)` plus what the
   dialog needs: `with_id` when one kind can stand more than once, `with_reason`,
   `with_target`, `with_tickets`, `with_command`, `with_detail`, `since`). The writer forks
   nothing to learn it.
2. Its row in `core/src/warning.rs::ROWS`: plain-words title, body and steps, and its `Act`.
   `Fix` names a `Verb` the Esc menu already offers and rides `App::show_failure`; `Check`
   means the daemon can look again now, which is `Daemon::recheck_warning`'s to do and to
   answer by attempt number; `Open` needs `tickets`; `hides` only where there is nothing to do.
   A kind with no row still shows, under `OTHER`.
3. A warning the TUI alone knows (the ptys count) is added in `App::warnings_in`.
4. Review the `warnings_*` goldens at 80×24: the title fits 64 cells beside its action word.

**Something the mouse can pick** (T-716): record a `mouse::Target` over its rect with
`app.hits.borrow_mut().record` as it is drawn, and a `point_*` arm in `App::click` that presses
the key a keyboard would (`App::press`), never a second road. A key hint needs nothing: every
hint `chrome::hint_spans` spells is clickable wherever it is left whole on the frame. The one
exception is `Target::Shin` (T-1177): its blink is play, with no key to press.

**A card or ticket-page visual:** `tui/src/ui/card.rs` / `ticket.rs` / `tags.rs`, plus a golden
in `tui/src/ui/tests.rs`. The L1 law tests (`test_no_banned_sgr`, `test_no_drawn_structure`) and
the colour laws in `theme.rs` run in `cargo ut` and say what is wrong.

**The shin (the mascot):** pixels in `assets/mascot/shin.txt`, the engine in `tui/src/creature.rs`,
inks from `Theme::creature_ink`. A new `SessionState` does not compile until `Anim::of` gives it
an animation. The notification PNGs and the installer's welcome are the engine's goldens:
`MESIMON_UPDATE_GOLDEN=1 cargo test -p mesimon-tui creature`.

**An e2e test** (`crates/mesimon/tests/<area>/<name>_e2e.rs`, in one of the six area directories,
plus `mod <name>_e2e;` in that area's `main.rs`: a file without the line is never compiled, and
`guard::every_test_file_is_a_module` fails on it): `use crate::common::*;`, then
`let Some(h) = Harness::boot("name", Some(STUB)) else { return };` — the daemon, the private
tmux, the seams and the teardown are the harness's; a shell stub paints Claude's composer
first (`claude_stub`; `Harness::boot_bare` keeps it as written); `h.client("name")` speaks the
wire, `hook_send` runs the real hook binary, `wait_until` polls. Any other `MESIMON_*` seam
rides `Harness::boot_with_env`. `agents/prompt_e2e.rs` is the exemplar; run it with
`cargo test -p mesimon --test agents prompt_e2e::`.
