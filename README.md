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

![The mesimon board: an agent is started on a ticket from its card and the card moves to IN PROGRESS, the card lights with the agent's question and the answer is typed on the card, the agent finishes, and the card is moved to DONE](assets/demo.gif)

```sh
curl -fsSL https://mesimon.dev/install.sh | sh
```

You need:

- macOS on Apple Silicon, or Linux (x86_64 or aarch64). On Windows, use WSL2.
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
  prompt, and the agent is Claude Code, Codex or agy.
- **By default, starting a ticket's agent creates a separate worktree and branch**, so several
  agents change the same repo at once without touching each other's files.
- **The card lights when an agent needs you.** There is one bright colour on the screen, and it
  means a session is waiting on you.
- **Cost per ticket, on its card.** `$` switches every card from its age to what its agents
  cost: an estimate at API prices, for today, this week, this month or all time. mesimon shows
  the number and does not cap it.
- **Pull requests and MRs on GitHub and GitLab.** Set a board to merge through them and each
  card shows its pull requests, or its MRs on GitLab, with their pipeline state, and the forge
  does the merge. mesimon reads the forge through the `gh` or `glab` you are signed in to.
  Otherwise `m` fast-forwards a finished branch into your default branch, and auto merge can do
  it for you.
- **Several repositories in one ticket.** Run mesimon in a folder that holds several git
  repositories and a ticket gets a worktree in each of them, all on the ticket's branch. `m`
  merges each one.
- **One agent can run the board.** `ctrl-o` on a ticket crowns it: its agent can file, tag and
  start the other tickets, and answer the agents it started. A permission prompt always waits
  for you, and `ctrl-o` takes the crown back.
- **Tiers set the model and effort for each ticket.** A tier names an agent, a model and an
  effort, with your own words on when to use it. `ctrl-r` picks a ticket's tier before its agent
  starts, and the crown can pick one for each ticket it files or starts, by what you wrote.
- **Boards talk to each other.** Link two boards on the same computer and the crown of one can
  ask the crown of the other. No board is linked until you link it.
- **Agents keep running when you close the board.** A background process holds every session,
  and idle agents can sleep and wake into the same conversation.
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

**The ticket page.** `enter` on a card opens its page: the agent's conversation and live screen,
what it needs from you, its sessions and its notes. `shift+enter` writes to the agent from
there. A question an agent left you waits under **NEEDS YOU**, and you answer it there. On the
crown's page, a bolt lands each time an agent it started reports back and wakes it.

![The crown's ticket page: its conversation, a question under NEEDS YOU, its session and its notes. Two agents it started finish in turn; each time a bolt runs from the page's corner to the mascot and the crown says what it heard. Then the question is answered by picking a choice under NEEDS YOU](assets/demo/crown-page.gif)

**The agent's own terminal.** `enter` on an agent's session row steps into its terminal, the real
Claude Code, Codex or agy at full screen, and `ctrl-]` steps back out while it keeps working. With
**Settings › Behaviour › Enter on a card** set to **agent**, `enter` on a card goes there
directly.

![From a card on the board into Claude Code's own terminal, a message typed to it there, and back to the board](assets/demo/agent.gif)

**Merging.** `m` merges a finished branch by fast-forward. With auto merge on, the board's top
row reads `∙ merge train` and finished branches are merged for you. In pull request mode it
reads `∙ pull requests`, and each card shows its pull requests with their pipeline state.
[More on pull requests](docs/USING.md#pull-requests).

**Remote Control.** Pair your phone from `esc` › Remote Control:
[what it does and how to set it up](https://mesimon.dev/relay/).

<img src="assets/demo/remote.png" width="330" alt="Remote Control on a phone: the Inbox, a permission request on a card with Deny and Approve once under it, and two working agents below">

## Three promises

These are commitments about what mesimon itself does to your machine and to your conversation.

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

## Learn more

- [Using mesimon](docs/USING.md): the board, settings, keyboard layouts, pictures in notes, what
  your agents can see, updating and stopping everything.
- [Remote Control](https://mesimon.dev/relay/): your agents on your phone, on mesimon.dev.
- [Reporting a bug](TESTING.md): what helps, and how to report a [security issue](SECURITY.md).
- [All the docs](docs/README.md), including the design record and the architecture.

## License

Apache-2.0. See [LICENSE](LICENSE), [NOTICE](NOTICE) and [TRADEMARK.md](TRADEMARK.md).
