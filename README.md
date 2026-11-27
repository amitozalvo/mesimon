<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo-light.svg" alt="משימון, its ש the shin" width="415">
  </picture>
</p>

# mesimon

[mesimon.dev](https://mesimon.dev)

**mesimon** (Hebrew משימון, "the task instrument" — pronounced me-si-**MON**) is a terminal kanban
board that runs your coding agents. Like Kubernetes is to containers, mesimon is to Claude Code,
Codex and Google’s Antigravity CLI (agy): a kanban for orchestrating coding agents, several at once, one per ticket, each on
its own branch.

Your agent is the real Claude Code, Codex or agy, in its own terminal: step into it and you have the
same prompt, the same slash commands and the same permission dialogs, and mesimon never sits
between you and it.

**The crown.** `ctrl-o` on a card lets its agent file, move, tag and start the other tickets.

![Filing a ticket with its brief, crowning it with ctrl-o and starting it: its agent files two tickets, tags one and starts an agent on another](assets/demo/crown.gif)

<sub>The crowned agent runs the board, and you keep the crown: `ctrl-o` on its card takes it
back. [More on the crown](docs/USING.md#the-crown-one-agent-runs-the-board).</sub>

![Starting an agent from the board, answering it on its card, and its card moving to REVIEW when it is done](assets/demo.gif)

<sub>Start an agent with Shift+Enter on the board. When its card lights, answer it with
Shift+Enter on the card, and its card moves to REVIEW when it is done. Recorded with a scripted stand-in agent so the take is reproducible;
[`assets/demo/`](assets/demo) re-records it.</sub>

**Beta.** It is used every day, and it still changes under you. Each version's changes are
in the [CHANGELOG](CHANGELOG.md).

## What it does

- **Start an agent on a ticket with one key.** Your ticket's title and description are its
  first prompt. Choose Claude Code, Codex or agy.
- **Each agent can work in its own worktree**, on its own branch, so several agents can change
  the same repo at once without touching each other's files.
- **The card lights when the agent needs you.** The board stays quiet while agents work, and a
  card moves to REVIEW on its own when its agent is done. It turns the one bright colour on the
  screen only when its agent asks you a question or waits on a permission.
- **Review and merge with one key.** `v` shows the branch's diff and `m` merges it,
  fast-forward only.
- **Agents keep running when you close the board.** A background process holds every session,
  and the next time you open the board everything is where you left it. Idle agents can sleep
  and wake into the same conversation.
- **Answer your agents from your phone.** Remote Control pairs a phone or another browser to
  your board, so a permission, a question or a plan can be answered from wherever you are.
  [More on mesimon.dev](https://mesimon.dev/#remote).

## Install

```sh
curl -fsSL https://mesimon.dev/install.sh | sh
```

Or with Homebrew:

```sh
brew install amitozalvo/tap/mesimon
```

Then run `mesimon doctor`. It checks your setup and prints fixes, and changes nothing.

You need macOS on Apple Silicon or Linux (x86_64 or aarch64, WSL2 included), git, and Claude
Code, Codex or agy, signed in. mesimon brings its own tmux on every platform. [Requirements in detail](docs/USING.md#requirements) covers the rest, and
[Updating](docs/USING.md#updating) says how new versions arrive.

## First run

1. `cd` into a git repository and run `mesimon`.
2. Press `o` and type a task as the title, for example *Add a --version flag*.
3. Press `shift+tab` so the line under the title reads `⎇ worktree`. The agent gets its own
   branch.
4. Press `shift+enter`. The ticket is saved, an agent starts on it, and its card spins while it
   works.
5. When the agent is done, its card moves to REVIEW. Press `space` on it to read what the agent
   said, then `m` twice to merge its branch.

If a card lights before then, its agent is asking you something. Press `shift+enter` on the
card to answer it, or press `enter` to open the ticket page, then `enter` again on the agent
to step into its terminal. `ctrl-]` brings you back.

`shift+enter` needs a terminal that reports it, such as iTerm2, Ghostty, kitty or WezTerm. If
`?` does not list it, press `enter` in step 4 to save the ticket. Press `space` to open its
page, then `enter` on `+ agent session` to start the agent and type the task into it.

`?` lists every key on the screen you are on. Closing the board does not stop your agents:
[Stopping everything](docs/USING.md#stopping-everything) says how to.

## Tour

**Your agent, your way.** By default `enter` on a board card opens its ticket page. Choose
**agent** in **Settings › Behaviour › Enter on a card** to go directly to Claude Code, Codex or
agy, waking a parked agent or starting one when the seat is empty. `space` always opens the page.

![From the board into the agent's own terminal, a message typed to it, and back to the board](assets/demo/agent.gif)

<sub>With Enter on a card set to agent, `enter` steps into the agent's terminal and `ctrl-]`
returns to the board while it keeps working.</sub>

**Search.** `/` finds any ticket by a word of its title, key, column or tag, or a line in one of its notes.

![Typing csv into the search picker narrows fifteen tickets to one, and enter puts the cursor on its card](assets/demo/search.gif)

<sub>Three letters narrow fifteen tickets to one, and `enter` scrolls the board to its card.</sub>

**Remote Control.** Pair your phone from `esc` › Remote Control and answer your agents from
wherever you are.

<img src="assets/demo/remote.png" width="330" alt="Remote Control on a phone: the Inbox, a permission request on a card with Deny and Approve once under it, and two working agents below">

<sub>The card lights on your phone when an agent needs you. Tap to approve, deny, pick an
answer or accept a plan, and file a ticket from the **+** button; it lands when your computer
is back. Remote Control is a subscription: [what it does and how to set it
up](https://mesimon.dev/relay/) is on mesimon.dev. Sharing a board with teammates is next.</sub>

## Three promises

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
- [What is useful to report](TESTING.md), and how to report a [security issue](SECURITY.md).
- [All the docs](docs/README.md), including the design record and the architecture.

## License

Apache-2.0. See [LICENSE](LICENSE), [NOTICE](NOTICE) and [TRADEMARK.md](TRADEMARK.md).
