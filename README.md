<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/intro-en-dark.svg">
    <img src="assets/intro-en-light.svg" alt="mesimon: its m turns over into the shin, the ש of משימון" width="520">
  </picture>
</p>

# mesimon

**Kanban for coding agents, in your terminal.**

By default, each ticket gets its own agent and git worktree. Works with Claude Code, Codex and
Antigravity CLI (agy).

![The mesimon board, four columns. An agent is started on a ticket from its card. The card lights with a question, and its ticket page opens: the question waits under NEEDS YOU and a choice is picked there. The agent finishes, and its card moves to REVIEW with a tick](assets/demo.gif)

```sh
curl -fsSL https://mesimon.dev/install.sh | sh
```

Press Enter to open Mesimon. The installer adds Mesimon to your shell’s PATH when needed.

<p align="center"><sub>macOS on Apple Silicon · Linux (x86_64 or aarch64) · Windows through WSL2 · needs Git and one of the three agents, signed in · free, Apache-2.0 · beta</sub></p>

<p align="center"><a href="#quick-start">Quick start</a> · <a href="docs/USING.md">Docs</a> · <a href="https://mesimon.dev/relay/">Remote Control</a> · <a href="CHANGELOG.md">Changelog</a></p>

## What needs you, in one place

There is one bright colour on the board, and it means an agent is waiting on you. `enter` opens
its ticket. Each hand the agent raised waits under **NEEDS YOU**, and you answer it there. A
permission prompt or a question is the agent's own dialog, in its session on the same page.

![A card lights on the board with two things for you. Its ticket page opens with both under NEEDS YOU: a choice is picked for the first and an answer is typed for the second, and the agent works on](assets/demo/needs-you.gif)

## Run the board yourself

`shift+enter` starts an agent on a card, and several work at once. When one asks you something,
you answer it on its ticket. When one is done, `m` twice merges its branch.

![A board with four tickets waiting. An agent is started on each of two with shift+enter. One card lights with a question, which is answered on its ticket page by picking a choice. The other ticket is done: m merges it and it moves to DONE, while the first agent works on](assets/demo/hands-on.gif)

## Or let one ticket run the board

`ctrl-o` crowns a ticket. Its agent files tickets, starts agents on them, answers questions from
the agents it started and is woken each time one finishes. When one of them asks for a permission,
the crown can refuse it and say what to do instead. Only you can allow one. Out-of-scope decisions
wait for you too, and what the crown asks you waits under **NEEDS YOU** on its ticket.

![A ticket in a CROWN column of its own, under TODO, is crowned with ctrl-o and started. Its agent starts agents on two other tickets, a bolt running to each card, and its own card lights with a question, still in its column](assets/demo/crown.gif)

![The crown's ticket page. A bolt runs down from the page's corner as an agent it started finishes, and another runs out as the crown asks that agent for a test. Its question is answered under NEEDS YOU by picking a choice](assets/demo/crown-page.gif)

## Cost per ticket

`$` shows what each ticket's agents cost, on its card. `$` on a ticket's page charts it by hour,
day, week or month. It is an estimate at API prices.

![Every card's corner turns from its age to its cost, and the top row reads "costs this month". On one ticket's page, its cost is charted by hour, then by day, then by week](assets/demo/cost.gif)

## Pull requests and merge requests

`m` merges a finished branch by fast-forward, and auto merge does it for you. Or set the board
to pull requests: each card shows its PRs, or its MRs on GitLab, with their pipelines, and a
column can take a card when its pipeline passes or its merge is deployed.

![A board set to pull requests, with STAGING and PRODUCTION columns and the crown in a column of its own under TODO. Each card shows its pull request and pipeline. One pipeline fails and its card says so; another card is merged and moves to STAGING, then PRODUCTION. A list shows that card's pull request, pipeline, review and deployments](assets/demo/pull-requests.gif)

## The real Claude Code, Codex and agy

`enter` on a card opens its ticket, and `enter` on its session steps into the agent's own
terminal, with the same prompt, slash commands and permission dialogs. To come back while it
keeps working, click `← Back to Mesimon` in the session's bar or press `F12` (`fn+F12` on a Mac).
`ctrl-]` and `ctrl-5` work too.

![From a card to its ticket page, then into the agent's own terminal at full screen. A line is typed to it there and it answers. Then back to the ticket page, the agent still working](assets/demo/agent.gif)

## Your agents, on your phone

Approve a permission, answer a raised hand or send a prompt from a paired phone, end-to-end
encrypted. [Remote Control](https://mesimon.dev/relay/) is optional. While your Mac is away, the
phone reads a copy that the relay keeps for up to 7 days and cannot open.

Prefer your own server? [Host it yourself](docs/SELF-HOSTING.md), free and with no license key.

<p align="center">
<img src="assets/demo/remote.png" width="300" alt="Remote Control on a phone: the Inbox, a permission request on a card with Deny and Approve once under it, and two working agents below">
&nbsp;&nbsp;&nbsp;
<img src="assets/demo/remote-conversation.png" width="300" alt="A ticket's chat on the phone: the agent's conversation, and the hand it raised with two choices to pick from">
</p>

## Your board, from the Claude app

Ask Claude what needs you, have it file a ticket, or let it talk to your crown. It's part of
Remote Control, and you choose what it may do. To connect, open *Remote Control › Connect an
assistant*.

Claude can read your cards and notes and file tickets from the start. Talking to the crown,
answering its raised hands, starting agents and keeping an offline copy are off until you turn
them on. Each board has its own switches and its own *Disconnect*.

Unlike your phone's, this connection is not end-to-end encrypted. The Remote Control service can
read the assistant's requests and the replies while it handles them, and the assistant's maker
receives them. The service stores them only in a form it cannot read.

## Columns and rules you set

Add, rename and reorder columns from their headings. `enter` on a heading opens the column's
settings: where a card goes when its agent starts, ends a turn or is merged, what brings a card
in on its own (a pull request opened, merged or deployed), what a card needs before it may
enter, how far auto merge goes, and what agents started there may do. Tags are yours too, and a
new board can copy another board's setup.

![A board whose last column is REVIEW. A PRODUCTION column is added from REVIEW's heading, and its settings open. "Moves in when" is set to deployed to production. A card in REVIEW that reads "merged" then moves to PRODUCTION and reads "in production"](assets/demo/columns.gif)

## A tier for each ticket

A tier is an agent, a model and an effort, with your words on when to use it. `ctrl-r` picks one
before a ticket starts, and the crown picks by what you wrote.

![The tiers list in Settings: three tiers, each with its agent, model, effort and a line on when to use it](assets/demo/tiers.png)

## Helpers beside the agent

A helper is one more agent on the same ticket, started on a prompt you wrote: a reviewer, a
tester, one that writes the docs. You define them in *Settings › Agents › Helpers* and start one
from the ticket page, on the tier you pick. Each works in the ticket's folder, keeps its own
conversation and leaves its findings as notes. mesimon ships no helpers.
[More on helpers](docs/USING.md#helpers).

## Quick start

```sh
cd your-project
mesimon
```

1. The first time, Setup asks how you work. `enter` twice picks working on your own and opens
   the board.
2. `o` writes a ticket. `shift+enter` starts an agent on it.
3. A card lights when its agent needs you. `enter` opens it.
4. When the agent is done, its card moves to REVIEW. `m` twice merges its branch.

Any folder works. In a git repository with at least one commit, or a folder that holds several
repositories, each ticket gets its own worktree and branch. Anywhere else agents share the folder
and there is nothing to merge. `?` lists every key, and `mesimon doctor` checks your setup and
changes nothing.
[The first run, step by step](docs/USING.md#the-first-run-step-by-step) ·
[Installing with Homebrew](docs/USING.md#installing)

Agents keep running when you close the board with `q`. Use `mesimon stop` to stop the
background service and choose whether to park idle agents. Parked agents can wake into the
same conversation. [Stopping everything](docs/USING.md#stopping-everything)

Also in [the docs](docs/USING.md): one ticket across several repositories, boards
that ask each other, search, links, checklists on cards, your plan's quota, themes,
notifications and the mouse.

## Three promises

1. **A strict write allowlist.** The Mesimon app writes to a short list of paths, every one named, and
   nowhere else: never your shell rc, your git config, your `~/.claude/`, `~/.codex/` or
   `~/.gemini/` configuration, or your tmux config. An agy session gets a per-session folder in
   mesimon's state dir. The one branch of yours it touches is the one it merges into, fast-forward
   only.
2. **No config mutation.** `mesimon doctor` prints fixes for you to apply; it never applies one
   itself.
3. **Zero prompt injection.** mesimon adds, removes and reorders no token of your conversation.
   The board tools it gives its agents, and the two briefs below, are shown in full. The prompt a
   helper starts on is the one you wrote or approved: mesimon ships none.

The agent brief is the one paragraph mesimon adds to the system prompt of the agents it starts,
word for word (*Settings › Agents › Agent brief* turns it off, for helpers too):

```text
This session was started by mesimon on a ticket. FIRST,
before reading code or planning, call the get_ticket
tool and read the ticket's description and notes: they
are the brief, and the prompt is often only the ticket's
title. Do not start work without them. Work stays on
this ticket; a ticket filed from here is worked by a
session of its own, never this one.
```

A [helper](docs/USING.md#helpers) gets this one in its place:

```text
This session was started by mesimon as a helper on a
ticket, beside the ticket's own agent. The first prompt
is the helper's text and the words of whoever started
it. get_ticket reads the ticket, list_board the board,
read_note a note and read_attachment a picture or file
on one. write_note adds a note of this helper's own, and
only its own notes are its to edit. raise_hand asks
whoever started it, and lower_hand takes that back. The
ticket's column, tags, title and description belong to
its own agent and the person.
```

[The promises in full](docs/PROMISES.md), with every path mesimon writes. If you find mesimon
breaking one, [report it](SECURITY.md).

## License

Apache-2.0. See [LICENSE](LICENSE), [NOTICE](NOTICE) and [TRADEMARK.md](TRADEMARK.md).
