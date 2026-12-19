<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo-light.svg" alt="משימון, its ש the shin" width="415">
  </picture>
</p>

# mesimon

**A kanban board in your terminal that runs Claude Code, Codex and Antigravity CLI (agy) agents,
one per ticket.**

Write a ticket and press one key. An agent starts on it and, by default, gets its own git
worktree and branch. The board stays quiet while agents work. A card lights when its agent needs
you, and moves to REVIEW when the agent is done.

![Starting an agent from the board, replying to it on its lit card, and the card ticked in REVIEW when the agent is done](assets/demo.gif)

<sub>Shift+Enter on a card starts an agent on it. Here the agent stops to ask something, and
Shift+Enter on its lit card sends it a reply. Its card is ticked in REVIEW when it is done.
Recorded with a scripted stand-in agent so the take is reproducible; [`assets/demo/`](assets/demo) re-records it.</sub>

```sh
curl -fsSL https://mesimon.dev/install.sh | sh
```

You need:

- macOS on Apple Silicon, or Linux (x86_64 or aarch64, WSL2 included).
- Git.
- Claude Code, Codex or agy, installed and signed in. One is enough. What your agents use is
  charged by their makers, as it is without mesimon.

mesimon is free and Apache-2.0. Remote Control, the phone page, is optional and costs $5 a month
per computer. After installing, run `mesimon doctor`: it checks your setup and prints fixes, and
changes nothing.

**Beta.** A new release lands most weeks. [Recent changes](CHANGELOG.md).

<sub>משימון is Hebrew for "the task instrument", said me-si-**MON**. More at
[mesimon.dev](https://mesimon.dev).</sub>

## Which agent finished, and which needs you?

With several agents in separate terminal tabs, you find out by checking each one. mesimon gives
each task a ticket and lights the card of the agent that is waiting on you.

Each agent is the real Claude Code, Codex or agy, in its own terminal. `enter` on its session
row opens that terminal, with the same prompt, the same slash commands and the same permission
dialogs.

## What it does

- **One key starts an agent on a ticket.** The ticket's title and description are its first
  prompt. New sessions run Claude Code until you change the default, and a ticket can run Codex
  or agy.
- **By default, starting a ticket's agent creates a separate worktree and branch**, so several
  agents change the same repo at once without touching each other's files. A shared checkout is
  optional.
- **The card lights when an agent needs you.** There is one bright colour on the screen, and it
  means a session is waiting on you. Open the ticket to answer.
- **Finished work lands by fast-forward.** `v` shows a branch's diff and `m` merges it into your
  default branch. Auto merge can do that for you and ask an agent to rebase when its branch
  falls behind. If your team merges through pull requests on GitHub or GitLab, each card shows
  its pull requests' state and the forge does the merge.
- **One agent can run the board.** `ctrl-o` on a ticket crowns it: its agent can file, tag and
  start the other tickets, and answer the agents it started. A permission prompt always waits
  for you, and `ctrl-o` takes the crown back.
- **Agents keep running when you close the board.** A background process holds every session.
  Idle agents can sleep and wake into the same conversation.
- **Every card can show what its agents cost.** `$` switches the cards to an estimate at API
  prices. mesimon shows the number and does not cap it.
- **Answer your agents from your phone.** Remote Control pairs a phone to your board. It is
  optional and costs $5 a month per computer. [What it does](https://mesimon.dev/relay/).

## More on installing

Homebrew installs the same binaries:

```sh
brew install amitozalvo/tap/mesimon
```

mesimon brings its own tmux on every platform. [Requirements in detail](docs/USING.md#requirements)
covers the rest, and [Updating](docs/USING.md#updating) says how new versions arrive.

## First run

1. `cd` into a git repository that has at least one commit, and run `mesimon`.
2. The first time, Setup asks one question: how you work. Press `enter` for working on your
   own, then `enter` again to open the board. On your own, you merge finished work yourself.
3. Press `o` and type a task as the title, for example *Add a --version flag and commit it*.
   The line under the title reads `⎇ worktree`: starting the agent will create a worktree and
   branch for this ticket. The agent is Claude Code unless you changed the default. If you have
   more than one tier, `ctrl-r` steps through them.
4. Press `shift+enter`. The ticket is saved, an agent starts on it, and its card spins while it
   works. The first time Claude Code or Codex works in a folder it asks whether to trust it.
   The card then reads `TRUST`: press `w` on the card to confirm.
5. When the agent is done, its card moves to REVIEW. Press `space` on it to read what the agent
   said and `v` to see its diff. Close the diff, press `m` to open the merge dialog and `m`
   again to merge. The branch is fast-forwarded into your default branch and the card moves to
   DONE.

If a card lights before then, its agent is waiting on you. Press `enter` to open its ticket
page. A request the agent raised to you is under **NEEDS YOU**: answer it there. A permission
prompt, a question or a plan is the agent's own dialog: press `enter` on the agent to step into
its terminal and answer it, and `ctrl-]` to come back.

In some terminals `shift+enter` arrives as plain `enter`. Step 4 then saves the ticket without
starting an agent. Press `space` to open its page and `enter` on `+ agent session`. The agent
starts with the title waiting in its input box, unsent: step into it and send it.
[Keyboard layouts and terminals](docs/USING.md#keyboard-layouts-and-terminals) says how to fix
the key.

`?` lists every key on the screen you are on. Closing the board does not stop your agents:
[Stopping everything](docs/USING.md#stopping-everything) says how to.

## Tour

**The crown.** `ctrl-o` on a ticket lets its agent run the board. It files tickets, tags them,
starts agents on them and answers the agents it started. Each thing it does lights the card it
touched. You keep the crown: `ctrl-o` on its card takes it back.
[More on the crown](docs/USING.md#the-crown-one-agent-runs-the-board).

![Filing a ticket with its brief, crowning it with ctrl-o and starting it: its agent files two tickets, tags one and starts an agent on another](assets/demo/crown.gif)

<sub>A ticket filed with its brief is crowned with `ctrl-o` and started. Its agent files two
tickets, tags one and starts an agent on another.</sub>

**The ticket page.** `enter` on a card opens its page: the agent's live screen, the conversation
above it, and its notes. `shift+enter` writes to the agent from there. `enter` on the agent
steps into its own terminal, and `ctrl-]` steps back out while it keeps working.

![From the board into the agent's own terminal, a message typed to it, and back to the board](assets/demo/agent.gif)

<sub>In this clip **Settings › Behaviour › Enter on a card** is set to **agent**, so `enter`
goes from the card directly into the agent's terminal.</sub>

**Merging.** `m` merges a finished branch by fast-forward. With auto merge on, the board's top
row reads `∙ merge train` and finished branches are merged for you. In pull request mode it
reads `∙ pull requests`, and each card shows its pull requests with their pipeline state.
[More on pull requests](docs/USING.md#pull-requests).

**Remote Control.** Pair your phone from `esc` › Remote Control. A card lights on the phone when
an agent needs you. Tap to approve, deny, pick an answer or accept a plan, and file a ticket
from the **+** button. It is optional and costs $5 a month per computer:
[what it does and how to set it up](https://mesimon.dev/relay/).

<img src="assets/demo/remote.png" width="330" alt="Remote Control on a phone: the Inbox, a permission request on a card with Deny and Approve once under it, and two working agents below">

## Three promises

These are commitments about what mesimon itself does to your machine and to your conversation.
A way to make mesimon break one is a security bug.

1. **A strict write allowlist.** mesimon writes to a short list of paths, every one named, and
   nowhere else: never your shell rc, your git config, your `~/.claude/`, `~/.codex/` or
   `~/.gemini/` configuration, or your tmux config. An agy session gets a per-session folder in
   mesimon's state dir. The one branch of yours it touches is the one it merges into, fast-forward
   only.
2. **No config mutation.** `mesimon doctor` prints fixes for you to apply; it never applies one
   itself.
3. **Zero prompt injection.** mesimon adds, removes and reorders no token of your conversation.
   The board tools it gives its agents, and the agent brief below, are shown in full.

The agent brief is the one paragraph mesimon adds to the system prompt of the agents it starts,
word for word (*Settings › Agents › Agent brief* turns it off):

```text
This session was started by mesimon on a ticket. FIRST,
before reading code or planning, call the get_ticket
tool and read the ticket's description and notes: they
are the brief, and the prompt is often only the ticket's
title. Do not start work without them. Work stays on
this ticket; a ticket filed from here is worked by a
session of its own, never this one.
```

[The promises in full](docs/PROMISES.md), with every path mesimon writes. If you find mesimon
breaking one, [report it](SECURITY.md).

## When you'd want something else

Checked December 2026, against each project's own page.

- **You use an agent mesimon does not run.** mesimon runs three: Claude Code, Codex and agy.
  [Agent Deck](https://github.com/asheshgoplani/agent-deck) lists fifteen agent CLIs, those
  three among them. [claude-squad](https://github.com/smtg-ai/claude-squad) also runs Gemini and
  Aider.
- **You are on an Intel Mac or native Windows.** mesimon ships for Apple Silicon and for Linux.
  On Windows it runs only inside WSL2.
- **You want to host the phone page yourself.** Remote Control is a hosted page, encrypted end
  to end, for $5 a month per computer. Agent Deck and
  [Agent of Empires](https://github.com/njbrake/agent-of-empires) serve a web page with a phone
  layout from your own machine. Agent of Empires can open the tunnel for you, and with Agent
  Deck you expose and secure it yourself.
- **You only use Claude Code.** Claude Code has its own
  [Remote Control](https://code.claude.com/docs/en/remote-control) for its sessions, on Pro,
  Max, Ultra, Team and Enterprise plans. It does not work with API keys, and on Team and
  Enterprise an owner has to switch it on. Its
  [Agent Teams](https://code.claude.com/docs/en/agent-teams) let sessions coordinate inside
  Claude Code, and are experimental and off by default.
- **You want a Mac app, not a terminal.** [Conductor](https://conductor.build) runs Claude Code,
  Codex and Cursor agents in parallel workspaces in a Mac app, with an iOS app beside it.
- **You want a lighter terminal app.** claude-squad manages sessions in separate worktrees,
  shows each one's diff, and commits and pushes its branch.
- **You need a spending cap.** mesimon shows what each ticket's agents cost and does not stop an
  agent at a budget.
- **You need software that will not change under you.** mesimon is a beta and changes most
  weeks. A release that changes a state-file format says so and keeps the old file.

## Learn more

- [Using mesimon](docs/USING.md): the board, settings, keyboard layouts, pictures in notes, what
  your agents can see, updating and stopping everything.
- [Remote Control](https://mesimon.dev/relay/): your agents on your phone, on mesimon.dev.
- [Reporting a bug](TESTING.md): what helps, and how to report a [security issue](SECURITY.md).
- [All the docs](docs/README.md), including the design record and the architecture.

## License

Apache-2.0. See [LICENSE](LICENSE), [NOTICE](NOTICE) and [TRADEMARK.md](TRADEMARK.md).
