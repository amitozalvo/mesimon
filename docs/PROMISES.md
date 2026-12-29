# The three promises

These are commitments, and a way to make mesimon break one is a security bug. The
[security policy](../SECURITY.md) says how to report it.

## 1. A strict write allowlist

On its own, the Mesimon app writes only to `.mesimon/`, `$GIT_DIR/info/exclude`, the git worktrees and
`msmn/*` branches it created (and their git bookkeeping), the local branch it merges those
branches into — your default branch, or the integration branch you name in *Settings ›
Behaviour › Merge into* — advanced by fast-forward only, in the checkout where that branch is
checked out when it is clean, its state dir under
`~/.local/state/mesimon/`, and its runtime dir at `/tmp/mesimon-<uid>/<project key>/` — the
sockets, provider observation snapshots/logs, the daemon lock, and the environment file every
pane is launched with. That last one is a copy of your login shell's environment, secrets and
all, so the runtime dir is 0700 and mesimon refuses it unless it owns it; those permissions are
also the only thing between another user on this machine and the agent tool socket, because
there is deliberately no token.

Two more, each only when you ask for it:

- **Remote-tracking refs and objects**, if you turn on periodic fetching
  (Settings › Behaviour › Fetch from the remote, or `MESIMON_GIT_FETCH=<minutes>`) or press `f`
  in the push / pull view (`v` on the board, then `tab`). That fetch never
  writes `FETCH_HEAD`, never runs `gc`, and never touches your branches.
- **mesimon's own binary**, and the `mesimon-tmux` beside it where one exists, if you take an
  update offer, on the board, from a shell or from your paired phone. The download is checked
  against its published checksum first and refused without one.

Never your shell rc, your git config, your `~/.claude/`, `~/.codex/` or `~/.gemini/`
configuration, or your tmux config. An agy session gets a per-session folder in mesimon's state
dir, passed with `--add-dir`, and a session settings file beside it, passed with `--settings`.
Native agents still own their conversations and native trust decisions.

When you run `install.sh`, the installer saves the binaries in the install directory and adds
that directory to your shell startup files when it is missing from `PATH`.

Every path, and what mesimon keeps there, is in [What mesimon writes](#what-mesimon-writes).

## 2. No config mutation

`mesimon doctor` diagnoses and prints copy-pasteable fixes. It has no `--fix`.

## 3. Zero prompt injection

mesimon adds, removes and reorders exactly zero tokens of your conversation. It never prepends a
system prompt, never appends a reminder, never rewrites what you typed. When you ask it to start
an agent on a ticket and submit (Shift+Enter, or Start agent in Remote Control), what it submits
is the ticket's title followed by its description, exactly as they stand on the ticket, and
nothing of mesimon's. You usually wrote them; on a ticket an assistant or an agent filed, it did,
and the ticket says so. A crown you make from the board, with *Add a crown* or `^o`, is a ticket
mesimon names `Crown`: until you write on it, starting its agent with no words of yours (Enter on
its page, or an empty Shift+Enter on its card) submits that one word, and its agent greets you. A
new crown's page offers example prompts; picking one writes it in your box, and only your Enter
sends it.

A *helper*, one more agent on a ticket, starts on a prompt you wrote in *Settings › Agents ›
Helpers*. mesimon ships no helper and no helper prompt. What it submits is the helper's prompt,
then a blank line and the words of whoever started it, you or the crown; started without words, the
helper's prompt alone. It adds nothing of its own to either.

It does give the sessions it spawns scoped board tools — read and move its ticket, read and
write its notes, tag it from the tags you already made, and file a new ticket — so an agent
can see which ticket it is on and what it is about. One ticket per board can wear the
*crown* (`^o` on its card): its agent may then move, retitle, tag, annotate, set the
workspace of and start an agent on the other tickets, archive them where you turn on
*Settings › Crown › Archives tickets* (off by default), put an idle agent it
started to sleep, merge a worktree branch where the merge train will not,
and watch a ticket you started where *Settings › Crown › Watches tickets* lets it
(on by default), which sends that ticket's news to the crown and lets the crown's words
reach its agent as they reach one the crown started, and read an agent it started (how long
its turn has run, its tools, its last text and its pane's last rows) where *Settings › Crown ›
Samples agents* lets it (on by default), each edit checked against the ticket
as the agent last read it and lit on the card as it happens. Where *Settings › Crown ›
Proposes setup* lets it (on by default), the crown may also propose changes to the crown
instructions, the agent tiers, the columns and their settings, the helpers, and new tags: a
proposal writes nothing,
and only your Approve on the board or in Remote Control — executed on the computer that holds the crowned
ticket — writes its changes, each checked then against what is on disk. Starts are capped by a per-board budget
(Settings › Crown, three by default), and a helper the crown started counts. A watch lets the
crown park your agent once it is
eligible to sleep.

The crown defines no helper by itself. It can propose one, a change to one or removing one: the
proposal opens a hand on the crown's ticket, and you approve or reject it whole. Where it adds a
helper or changes its prompt, the hand shows that prompt whole; a rename shows both names, and a
removal the name. A prompt you approved is what the helper starts on, and you can edit or delete it
in Settings like one you typed.

The crown may start a helper on a ticket, its own included, with words of its own after the
helper's prompt, and may ask, sample and park a helper it started. A helper you started answers to
you: the crown's words for it wait for your send.

A crown can wake a parked agent with `start_agent`, whoever parked it. If you own the seat,
the wake keeps its tier. When the agent launches, the crown owns the seat and its watch ends.
If you wake it or send it words while that launch is pending, you keep the seat. An agent
that exited while you owned it stays yours to resume.

A seat the crown takes over counts as one it started. A held ask still waits for your send
or the crown’s replacement. The crown receives the worker’s news. Your banners for that news
stop unless you also show crown notifications. Waking the agent yourself while a crown is
worn keeps it crown-owned. A ticket with a crown-owned seat cannot itself wear the crown.

Words the crown leaves for an agent it started reach that agent once it is idle, and the
crown may answer a question that agent stops on, typed into that agent's dialog, or accept
a plan that agent stops on, with one Enter on the plan dialog's first row (`♛ accepted plan`), or, for
a Claude agent, send the plan back with words typed into the dialog's `Tell Claude what to
change` row (`♛ sent plan back`), each shown on its card and in the activity feed. The crown is
told when an agent it started stops on a permission prompt, reads what the prompt asks, and may
refuse it with words that agent goes on with (`♛ denied permission`). It has no way to allow one:
allowing is yours, in the agent's pane or from a paired phone. The prompt still needs you, your
notifications for it still come, and your answer wins over the crown's refusal.
Words for an agent you own wait for you unless the crown watches its ticket.
A plan beyond the brief, a question about secrets, spend, anything destructive or beyond the brief
is raised to you, and every other stop, and every question or plan from an agent you own,
still waits for you. Only you can
crown a ticket; an agent that asks for it is told to ask you.
`mesimon doctor --mcp` prints the current tool registry verbatim.

An assistant reaches a board only after you allow it on that board, at this Mac. It can then read
that board's cards and file tickets there. It also reads descriptions, notes and agents' latest
lines unless you turn that off. The first board takes a code and the three words the assistant
shows in your own chat. After that, *Connect an assistant* on another board of this Mac offers
the same assistant, and Enter allows it there with no new code or words. The Mac hands that board
to the sign-in you already proved and to no other. Nothing is offered from another Mac or another
sign-in. Each board has its own switches, chosen on that board when you turn it on, and
*Disconnect* on one board leaves the others as they are.

Where you turn on *Words to the crown* for a connected assistant, its words reach the crown's
agent through the board's *Assistant ask* text, and the crown's reply goes back to it. An
assistant reaches no other agent.

Where you turn on *Answers to the crown's raised hands* for a connected assistant, it reads what
the crown's own open hands ask, with their choices and detail and without their pictures, and its
answer reaches the crown's agent as yours, naming the assistant. Your own answer always comes
first. It reads and answers no other agent's hand and decides no setup proposal.

And there is one paragraph mesimon adds. The *agent brief* is a seven-line paragraph in the
system prompt of the agent sessions mesimon starts in this repo — only those, never a session
you started yourself — telling the agent to read its ticket before it starts work. It is on
unless you turn it off: the [README](../README.md#three-promises) shows the exact text,
`mesimon doctor` prints it, and *Settings › Agents › Agent brief* turns it off, for good on that
board.

A helper is told what it is on the ticket and what the board lets it do there, in that paragraph's
place. The same switch turns it off. Word for word:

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

Together with the tool registry these are everything mesimon adds to model input.

What the tools can and cannot do is in
[What your agents can see](USING.md#what-your-agents-can-see).

## What mesimon writes

| Path | What |
|---|---|
| `<repo>/.mesimon/` | Your board: columns, tickets, optional user-authored `CROWN.md` instructions (created only if you write or accept one or apply a change your crown proposed, or, on a board shared with sharing on, written there when another of your own linked computers of the board's seat saved one: it syncs among those computers alone, never to a teammate), durable content-import receipts/staging under `board/imports/`, and your crown's proposed setup changes under `board/proposals/`, each with what your approval replaced. Excluded via `$GIT_DIR/info/exclude`, never `.gitignore`. |
| `$GIT_DIR/info/exclude` | One line, so `.mesimon/` does not show up in `git status`. |
| `~/.local/state/mesimon/<project key>/` | Sessions, worktrees, hook settings, provider launch settings (including each agy session's `agy/<session>/` folder and `agy/<session>.json`), normalized previews, logs, Remote Control grants in `mesophon.json` (0600), including each subscribed phone’s push encryption keys, preferences, outstanding notification ids, retry and acceptance state, and last test result, the token counts behind each ticket's estimated cost, the private tmux server's conf, and read-only copies of the agy artifacts you open from a ticket's note (`open/`), each replaced when you open it again. (Its socket is in the runtime dir below.) |
| `~/.local/state/mesimon/CROWN.md` | Optional machine-wide crown instructions, written (`0600`) only when you accept the starter template, save it yourself in Mesimon or apply a change your crown proposed. |
| `~/.local/state/mesimon/tiers.toml` | The agent tiers you made for every board on the machine, and the machine's default tier: written only when you save one in Settings or apply a change your crown proposed. |
| `~/.local/state/mesimon/agy-models.tsv` | The model list `agy models` last printed, cached across boards when agy is enabled. |
| `~/.local/state/mesimon/notifications/` | Notification mascot images and signed Mesimon copies of the installed macOS notification helper. |
| `~/.local/state/mesimon/team/` | Board sharing: this machine's identity on the relay (`device.toml`), and the roots of team boards you joined without a checkout, under `boards/`. Only after you sign in. And, once an assistant is connected, the list of this Mac's boards that hold one (`assistants.json`, with an empty `assistants.lock` beside it), which holds no key. |
| `~/.local/state/mesimon/update-check.json` | When the release check last answered, and what it heard. One per machine, not per repo. |
| `~/.local/state/mesimon/prefs.json` | Your theme picks, one for a dark terminal and one for a light one, and whether the board follows the OS's appearance. One per machine, not per repo. |
| `~/.local/state/mesimon/usage.json` | Your plan's quota as Claude Code, Codex and agy last reported it: each window's percentage and reset time, and the plan's name. Shared by every board on the machine, written only while a board is open. |
| `~/.local/state/mesimon/usage.lock` | An empty lock file, so only one board's daemon reads the quota at a time. |
| `/tmp/mesimon-<uid>/<project key>/` | The daemon, hook and private-tmux sockets, the daemon lock, and the environment file panes are launched with. 0700, because that file holds your shell's environment. Gone on reboot. |
| Worktrees and `msmn/*` branches | Only ones it created, only for tickets you set to worktree mode. An untouched, clean worktree's files move to the base's tip while its agent is idle. Codex starts and wakes create an empty `.codex/` directory in their Git worktree so Codex can resolve the main checkout's existing trust; existing contents are untouched. |
| The branch it merges into | Your default branch, or the integration branch you name in *Settings › Behaviour › Merge into*, moved forward by fast-forward only when a ticket's branch is merged (the merge train, `m`, the crown) and, for an integration branch, when you choose *Promote to main*. Where that branch is checked out — your repository, or a worktree of yours — the checkout's files move with it, and only while it is clean; a dirty checkout refuses the merge and says so. Never a commit, a rebase or a push of mesimon's own. |
| mesimon's own binary | Replaced in place, only if you take an update offer, only after its published checksum verifies. |

Nothing else. If you ever find mesimon writing outside that list, that is a bug worth reporting
above all others.

The relay has its own database and writes none of the files above. It cannot
open encrypted board records or phone notifications. It can read account and
routing metadata, including device and board associations. A connected
assistant’s requests and replies are readable while the service handles them.

When you turn on phone notifications, the relay stores the push endpoint and
sees routing ids, timing, urgency, expiry, an opaque repeat identifier and
service responses. It can withhold or resend an encrypted notification.
Apple, Google or Mozilla can see delivery metadata such as the destination,
timing and message size. The phone’s OS can store the displayed text in
plaintext, including on the lock screen. [Hide details](REMOTE-CONTROL.md#alerts)
keeps ticket information out of that text.
