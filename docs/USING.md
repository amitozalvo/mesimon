# Using mesimon

The [README](../README.md) gets you to a first agent. This page is the rest.

- [Requirements](#requirements)
- [Installing](#installing)
- [Updating](#updating)
- [The first run, step by step](#the-first-run-step-by-step)
- [On the board](#on-the-board)
- [Descriptions, notes and links](#descriptions-notes-and-links)
- [Keyboard layouts and terminals](#keyboard-layouts-and-terminals)
- [Agents and follow-ups](#agents-and-follow-ups)
- [Helpers](#helpers)
- [Sleeping idle agents](#sleeping-idle-agents)
- [Keeping the machine awake](#keeping-the-machine-awake)
- [Pictures in notes](#pictures-in-notes)
- [What your agents can see](#what-your-agents-can-see)
- [Stopping everything](#stopping-everything)
- [Uninstalling](#uninstalling)
- [Investigating agent state](#investigating-agent-state)

## Requirements

- **macOS on Apple Silicon, or Linux on x86_64 / aarch64 — WSL2 included.** The published
  builds are `aarch64-apple-darwin` and a static-musl pair for Linux, so one binary runs on any
  distro. The code is Unix-only by design (unix sockets, tmux): on Windows, WSL2 is the way in,
  and keep the repo in the Linux filesystem, not under `/mnt/c` (`mesimon doctor` says so too).
- **git**. tmux is *not* required — mesimon ships its own, tmux 3.6a built statically, installed
  as `mesimon-tmux` beside the binary so it never shadows yours. `MESIMON_TMUX_BIN` runs the
  board on a tmux of your choosing instead (3.3 or newer; `mesimon doctor` names the floor). A
  Linux install from before the bundle keeps the distro's tmux through `U` updates; re-running
  the install line plants the bundled one.
- **On macOS, one permission prompt.** The first agent you start asks whether `mesimon-tmux`
  may access the folder your repository is in, when that is Documents, Desktop or Downloads.
  Allow it: the private tmux server then keeps that access after the terminal that opened the
  board has quit. If it is ever refused, `mesimon doctor` says so on its `private server`
  line, and the board's Esc menu offers to restart the server.
- **Claude Code, Codex or Google’s Antigravity CLI (`agy`)** on your `PATH`, authenticated through its native CLI.
  Codex runtime integration is tested against `codex-cli 0.153.4`, and its question and
  approval dialogs, which Remote Control and the crown answer, were measured on `0.163.0`;
  `mesimon doctor` reports installed versions and the measured compatibility boundary.

## Installing

```sh
curl -fsSL https://mesimon.dev/install.sh | sh
```

Press Enter to open Mesimon in the current folder. The installer adds its directory to PATH
in the startup files for `$SHELL` (zsh, Bash, fish, or a login shell that uses `~/.profile`).
If your current shell was missing that directory, quitting Mesimon opens a fresh prompt in
the same window with the updated PATH. Run `mesimon doctor`
there to check your setup. Type `exit` to return to the original shell. If you return to that
shell, run the PATH command shown when you skip the launch, or open a new terminal. The original
shell keeps the environment it had when it started the installer.

To skip the prompt in a terminal, press Ctrl+D at the prompt or pass `--no-interactive`.
For unattended scripts, set `MESIMON_NONINTERACTIVE=1` on the installer process.

```sh
curl -fsSL https://mesimon.dev/install.sh | MESIMON_NONINTERACTIVE=1 sh
```

The prompt also stays off without a terminal or when `CI` is nonempty. To manage your shell
startup files yourself, pass `--no-modify-path` via `sh -s -- --no-modify-path`.
If the installer cannot update a startup file, it prints the line to add.

Or with Homebrew, on macOS (Apple Silicon) or Linux:

```sh
brew install amitozalvo/tap/mesimon
```

The formula installs the same published binaries and the same bundled tmux as `mesimon-tmux`.
Homebrew updates it: `brew upgrade mesimon`.

Binaries are published from
[amitozalvo/mesimon-releases](https://github.com/amitozalvo/mesimon-releases), a public repo that
carries releases and nothing else — so installing needs no GitHub account and no login.
`install.sh` verifies the checksum, runs the binary once before installing it, and tells you
exactly what to fix if anything is missing.

Working on mesimon itself? `cargo install --git https://github.com/amitozalvo/mesimon --locked
mesimon` builds it from source (Rust 1.88+).

## Updating

**A board tells you.** Every half hour it asks the releases repo whether a newer version is out,
and when there is one the header says so: `◦ v0.1.0-beta.29 available (esc)`. Esc opens the menu,
`Install v0.1.0-beta.29` downloads it and checks it against the published checksum, and then the
offer becomes the one below — nothing restarts until you press `U`. Until then your agents keep
their board tools; only one the running version does not have yet is refused, and says so.

Nothing about that is automatic except the question. mesimon never installs a version you did not
ask for, and never restarts a board you did not tell it to.

**And it tells you what changed.** Esc → `Release notes` opens every version's notes, newest
first, with `this build` on the one you are running. They are the binary's own (`CHANGELOG.md`,
compiled in), so the page reads offline. Opening it also asks, right then, whether a newer version
is out; if one is, the header chip above appears.

**Or ask from a shell.** `mesimon update` checks now and, when a newer version is out, downloads
it, checks it against the published checksum and puts it in place of the binary you ran. It
restarts nothing: an open board offers `U`. `mesimon update --check` only asks.

- `MESIMON_NO_UPDATE_CHECK=1` turns the board's check off. `mesimon update` still works when you
  run it yourself. `mesimon doctor` prints whether the check is on, when it last answered and what
  it heard.
- Development builds never check. Only the binary `ci/release.sh` cuts is stamped to, so a
  `cargo build` board makes no request and can never have its binary replaced by a download.

**Or from your phone.** Remote Control's Settings shows *Your terminal* under About, beside the
page's own version. When a newer binary is on the computer (a rebuild, an install, a brew
upgrade), its row offers *Restart*; when the board heard of a newer release, a second row offers
*Install*, which downloads it and checks it as the menu's row does. Each asks once more before it
sends. Either restarts the board as `U` does: your agents keep running, and a board open on the
computer reloads by itself, unless you are typing in it or have a dialog open: then it keeps your
words, finds the new daemon, and offers `U`. mesimon first checks that the new binary starts
(`mesimon --version`), and restarts nothing if it does not. A binary that starts but cannot serve
the board leaves no daemon running, so the phone cannot reach it until a board opened on the
computer starts one. A daemon you started by hand with `mesimon daemon` restarts only there.

**Installed with Homebrew?** Then `brew upgrade mesimon` updates it, and mesimon never replaces a
binary Homebrew installed. The board still says when a newer version is out; its menu row reads
`Upgrade to v0.1.0-beta.29 with brew` and copies `brew upgrade mesimon` for you to run.
`mesimon update` prints the same command instead of downloading. After the upgrade an open board
offers `U`, as below.

**Or re-run the install line**, which is still the whole procedure and the only one on a machine
where the check is off.

- If a board is open, it notices the new binary and shows `◦ update ready (U ∙ esc)`. `U`
  restarts it in place.
- If no board is open, the next one you start notices that the background daemon is running older
  code and restarts it for you, before drawing anything. Your sessions survive: they live on the
  tmux server, which the daemon does not own.
- An agent started moments before a restart, whose brief had not reached it yet, is sent the
  brief again once the board is back. If it had already been given a prompt, its card says
  `brief not sent` instead, and its Shift+Enter sends it. A Codex agent's words still waiting
  for it are sent when it is next idle at its prompt.
- A card says what became of words you sent: `sent ∙ after its turn` while the agent holds them
  behind its running turn, `prompt unconfirmed` when they were sent and nothing says the agent
  took them, and `prompt not sent` when they never went in. Only the last needs you.

An agent's Mesimon tools can keep running across an update. The daemon keeps
compatible replies for older tools where possible. If a call requires newer tools,
it refuses the call before applying it and explains that sleeping and waking the
agent from its card reloads them. The agent can still use `raise_hand` to bring
that request to you. Updating the board does not restart the agent for you.

## Release channels

mesimon has two release channels. **Stable** is what the install line and Homebrew give you.
**Unstable** gets each build before it reaches stable. Pick one in Settings › About ›
`Release channel`; the update check follows it from then on. `mesimon doctor`'s `update checks`
line names the channel that built your binary and the one it follows.

To install from the unstable channel:

```sh
curl -fsSL https://mesimon.dev/install.sh | sh -s -- --channel unstable
```

- **Unstable** takes the newer of both channels, so the stable release that ends a run of unstable
  builds reaches you too, and you stay on unstable after it.
- **Switching back to stable never installs an older build.** Your build stays until a stable
  release newer than it is published, and that release reads everything it wrote.
  `install.sh --channel stable` waits in the same way.
- **To go back at once,** pin a version: `sh install.sh --version v0.1.0-beta.13`. That bypasses
  the rule that never installs an older build, and nothing promises that a board the newer
  build used still works in the older one.
- **Homebrew installs follow stable.** To follow unstable, run `brew uninstall mesimon` and then
  the unstable line above.
- A machine on beta.12 or beta.13, from before release channels, never sees an unstable release.
  Between two stable releases its board may offer nothing until the next stable one is out.
- A board looks at the newest 30 releases and `install.sh` at the newest 100. If more unstable
  releases than that follow the last stable one, stable is found through the one-line stable
  marker the releases repository keeps.
- A copy of `install.sh` saved before 2026-10-22 picks the newest release by listing order and
  would install an unstable build. The script served at mesimon.dev does not.

## The first run, step by step

1. `cd` into your project and run `mesimon`. The steps below are for a git repository with at
   least one commit. Any other folder works too, without the worktree, the diff and the merge:
   see [A folder without git](#a-folder-without-git).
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
its terminal and answer it. To come back, click `← Back to Mesimon` in the session's bar or press
`F12` (`fn+F12` on a Mac).

In some terminals `shift+enter` arrives as plain `enter`. Step 4 then saves the ticket without
starting an agent. Press `space` to open its page and `enter` on `+ agent session`. The agent
starts with the title waiting in its input box, unsent: step into it and send it.
[Keyboard layouts and terminals](#keyboard-layouts-and-terminals) says how to fix
the key.

`?` lists every key on the screen you are on. Closing the board does not stop your agents:
[Stopping everything](#stopping-everything) says how to.

### A folder without git

A worktree is cut from a commit. In a folder with no git repository, or in a repository with no
commits yet, tickets run on the shared checkout: agents work right in the folder, side by side,
with no worktrees, diffs or merging. mesimon says so once, before your first ticket: `enter` goes
on to the ticket, `esc` makes none. It never runs `git init` and never commits for you. In Setup,
*With pull requests* waits for a repository with a commit.

There is nothing to switch on later. Once the folder has a git repository with a commit, each
agent you start gets a worktree, also on a ticket you filed before. An agent that already started
in the folder stays there. A folder that is not a repository itself but holds some gets worktrees
from the start.

Run in your home folder, mesimon asks first, because a board there takes in everything you have.
Leaving is the answer under the cursor, and it makes nothing.

## On the board

```sh
cd <your project>
mesimon
```

The first time mesimon opens a folder, **Setup** asks one thing, with a practice board under
the question showing what the answer does: how you work (on your own, where finished work is
merged into main, with pull requests on GitHub or GitLab, or not sure yet, which starts on your
own). The rest is set to the recommended choice. On your own, auto merge starts off: you merge a
finished branch yourself with `m`, and the header offers auto merge once a finished branch is
waiting. With pull requests, auto merge stays on, where it only asks an agent to bring a pull
request that fell behind main up to date; the forge does the merge, and the pull request board
runs to merged. Either way each ticket gets its own worktree, except in
[a folder without git](#a-folder-without-git) or commits. `s` leaves the question on its default,
on your own. `q` or `esc` leaves Setup with nothing applied, on the board as it starts, and Setup
asks again the next time mesimon opens the folder; `ctrl-c` quits. Each of these is a setting afterwards: each column's
*Workspace*, and *Behaviour › Merge into* and *Auto merge*. Agents get every board tool and the [agent brief](../README.md#three-promises); each
column's *Tools* and *Agents › Agent brief* change that. *Settings › About* opens mesimon's
project page.

On the board, `o` adds a ticket, `enter` opens its page by default, and `space` always opens
it. `HJKL` or shift+arrows move the card (`>` or `<` twice does too). `p` shows each agent's
latest reply under its card, `,` opens Settings, and `q` quits.

Press `y` on a card or a Table View row to duplicate the ticket. Edit the name, then use
`tab`, `shift+tab` or the up and down arrows to move between fields. Press `space` on a
checkbox to change it. **Notes** starts checked and includes the description, all notes
and every saved attachment, even on a ticket with no notes. Uncheck it to leave all three out.

**Worktree** starts unchecked. Check it to keep the local commits on the ticket's managed
branch, including work that hasn't merged. Each repository gets an independent branch at
the commit captured when you confirm. Staged changes, other uncommitted edits and new
files stay on the original. The copy gets its own checkout when you start it.

Press `enter` to put the copy just below the original with no agent, or `esc` to cancel.
If the connection drops while copying, check the board before trying again.

The opening animation plays once per machine, before the first board this machine opens; any
key skips it. It spells משימון when the computer's clock is set to Israel, and *mesimon*
everywhere else; it needs a terminal 88 columns wide in Hebrew, 107 in English, and 22 rows,
and waits for one that size. `MESIMON_ANIMATE=1 mesimon` plays it again on that launch, whether
or not this machine has seen it, then opens the board as usual; `MESIMON_ANIMATE=en` or `=he`
plays that word instead of the clock's.

To start a board like one you already have, answer **Like another board**. It lists the boards
open in mesimon right now (open the one you want in another terminal if it is not listed), then
three switches for what comes along: its columns and what each one does, its tags, and its board
settings (where finished work merges, worktrees, the sentences mesimon types to agents, model
tiers, the crown's switches). Its tickets, its ticket numbers, its crown and Remote Control stay
with it; the new board starts at T-1. For a board that already exists, **Settings › Behaviour ›
Import** does the same: tags this board lacks are added and its own keep their colours, and the
columns are replaced only when every ticket here keeps its column, otherwise the row names the
ticket that would not. Either way the other board's files are read, never written.

To hold tickets for manual verification, open the **DONE** column’s settings and choose
**Coming in › Block entry with tags**. Press Enter on each registered tag that should block
entry. For example, a ticket tagged **Manual verification** stays in its current column when
someone tries to move it to DONE. Remove that tag or replace it with **Verified** in the same
group, then retry the move. An automatic move checks the same rule on its destination.

`/` searches. Type any part of a ticket's title, its key, its column or a tag it wears and the
list narrows as you go; `ctrl-n` / `ctrl-p` walk it, `enter` puts the cursor on that card, `esc`
leaves the board where it was. Archived tickets are in the list, ranked under every live one and
marked; `tab` takes them out again. Case never matters. Each word you type must appear whole
somewhere on the row, or together on one line of one of the ticket's notes: a ticket found by a
note shows that line under its row, with the words lit, and its preview marks the note. `'word`
matches the letters scattered instead, `!word` leaves a ticket out, and `^word` and `word$`
anchor at the row's ends.

![Typing csv into the search picker narrows fifteen tickets to one, and enter puts the cursor on its card](../assets/demo/search.gif)

<sub>Three letters narrow fifteen tickets to one, and `enter` scrolls the board to its card.</sub>

**Settings › Behaviour › Enter on a card** defaults to **ticket page**. Switch to **agent** to
focus a live agent, wake a parked one, resume an exited agent, or start an agent on an empty
seat. On a column heading, `enter` opens the column's settings. On a joined board without a
checkout, `enter` opens the ticket page.

A new ticket works in its own worktree, unless Setup said otherwise or its column's *Workspace*
row chose for it. To change the default for new tickets, put the cursor on a column's heading,
press `enter` for its settings, and set *New tickets › Workspace* to `worktree` or `shared
checkout`, in each column you file tickets into; tickets already filed keep theirs. In the
new-ticket composer, `shift-tab` cycles one ticket between the shared checkout and a dedicated
worktree; that choice locks once a session exists. On the board or a ticket page, `c` copies the
ticket's id; press it again for the title, and a third time for the id and title together. On a
ticket page: `enter` on `+ agent session` starts an agent session and on a sleeping one wakes it,
`!` opens a terminal in the ticket's worktree or checkout, and `enter` steps into a live session:
its own terminal takes over your whole screen. The terminal has a row under the sessions, `$ terminal`,
while it is open: `enter` steps back into it, `shift+enter` puts its output in a message to the
ticket's agent for you to send, and `x` closes it, unless a job is still running in it. A ticket
cannot be archived, snoozed or deleted while its terminal is open. `!` on the board opens the
checkout's own terminal, which holds no ticket. To step back out to where you were, click `← Back
to Mesimon` at the left end of the session's bar or press `F12` (`fn+F12` on a Mac). `ctrl-]` and
`ctrl-5` do the same. The agent keeps working. Before you step in, the page already shows the
session's screen: at the foot of the preview, as its terminal draws it, in the agent's own
colours, the input box, a question, a permission prompt or a plan, and above that the screen's
rows going out into the page, with the whole conversation as mesimon reads it over them, newest
at the foot: `{` and `}` page back through it, and `ctrl-n` / `ctrl-p` walk the links on the rows
you can see (past either end they let go, and a link you page away from is let go). A picked link
shimmers and the rest of the page steps back, so you can tell you are on one: `enter` opens it,
`c` copies it, and `esc` lets it go without leaving the page. On a command, `enter` opens the ask
field with `!` and the command in it, ready to send to the agent. The transcript and the note
reader pick links with the same keys. A question, a permission prompt, a plan to approve or a
trust prompt shows whole, the plan's text included; a dialog makes the window taller and the
turn's end makes it shorter. The shin stands on the rail's foot level with the input box,
wherever the cursor is, whenever the rail leaves it the room. The pane's input box shows no
blinking cursor: the page is a picture until `shift+enter` opens the ask field on that box's own
row, after its mark, and the cursor appears there, so what you type reads as it will to the
agent; the delivery word (`now`, `queued`) and the `shift+tab` that cycles it are the row under
it. In the page's ask field `shift+enter` starts a new line, as it does in the agent's own box,
and `enter` sends every line as one message; `↑` and `↓` move between the lines before they step
through earlier asks, and a pasted text keeps its lines. A card's ask field on the board is one
line: there `shift+enter` sends a blank field as `enter` does, and opens the full composer on
typed words with a new line already under them, as `tab` opens it without one. The box grows by a
row per line, up to six, and the conversation moves up to make room. While the page shows a pane,
the pane is sized to the page (never while a terminal is attached to it), and it takes your
terminal's size again when you step in. The pointer resting on a row of the rail moves the cursor
there, as it does on a card. `v` shows the diff once there is a worktree, and `m` on the branch
line merges it: fast-forward only, so mesimon never mints a merge commit. A second `m` tells the
agent its branch was merged; for an agent the crown started, the board tells it in the same step
(where **Auto merge tells the agent after a merge** is on), the line reads `merged ∙ its agent
was told`, and there is no second press. `m` on a card on the board opens the same dialog for
that ticket, and its answers appear in the status line.

A worktree starts cold: a fresh checkout with no build cache and no installed dependencies, so
the first thing its agent does is wait for a build. To start it warm, put a script named
`.mesimon-worktree-init.sh` at the repository root. mesimon runs it once in each new worktree,
before the ticket's agent starts, in your login shell's environment, with `MESIMON_CHECKOUT`
naming your checkout and `MESIMON_WORKTREE` the new worktree, which is also its working
directory. Executable, it runs as it is, so any language with a shebang works; otherwise it runs
under `sh`. It is read from your checkout, so you can try it before you commit it; committed, it
reaches every clone. mesimon never creates it and never changes it. If setup fails, the agent
stays stopped. Open the ticket and press Enter to read the last lines of output. **Try again**
runs setup again in the same folder, only where it failed. **Start anyway** accepts the folder
as it is. Esc leaves the ticket marked **Setup failed**. A crown hears why its start failed
and can retry. Only you can skip setup at your terminal. The activity feed keeps the exit
code and time, and the daemon journal keeps the output. Ten
minutes is the limit. The script is yours and runs as you, the same trust as a build script or a
package's install hook; on a workspace of several repositories it runs in each one that has a
script. An agent reads whether the repository has one and how the last run went on its own
ticket, so an agent asked to make tickets start faster knows where to look. The script is
whatever your stack needs:

```sh
# Rust on macOS: clone the warm build directory. APFS copies on write, so
# this takes seconds and no space until a file changes.
cp -c -R "$MESIMON_CHECKOUT/target" target

# Node: install, or share the checkout's modules.
npm ci
ln -s "$MESIMON_CHECKOUT/node_modules" node_modules

# Python
uv sync

# Anything
make dev
```

Claude Code asks whether to trust a folder before it works there for the first time, before
any hook fires. The ticket's card then reads `TRUST`, and the brief waits. The ticket page shows
the question, the folder it names and both answers: `w` trusts it from the board, `Enter` opens
the session to answer it yourself. The card's row asks `trust folder?` with `w confirm` beside
it, and Remote Control has **Yes, I trust this folder** on the ticket. On your press mesimon
presses the dialog's own keys in the pane, reading the screen before each, exactly as you would
at the keyboard, and the brief goes in once Claude Code starts. `No, exit` stays the pane's: it
ends the agent. mesimon never answers the dialog by itself and never writes `~/.claude.json`.

In a worktree of a checkout you have not trusted, Claude Code asks to trust the whole
repository instead. `w` answers that on the board too; Remote Control does not, and says to
answer it in the pane. A startup question mesimon does not know reads `SETUP`: answer it in the
pane, or with Remote Control's key bar, and the brief goes in after it.

On a folder workspace (a root that is not a repository, holding nested repos), Claude Code asks
to trust every ticket's worktree, each time: it keeps its answer per folder and carries it only
to git worktrees of a trusted checkout, and the root is not one. To be asked once, run
`git init` in the root, commit a README and a `.gitignore` naming the nested repos, then run
`claude` there once and accept. Each ticket's worktree is then a git worktree of the trusted
root. `mesimon doctor` says the same on its `workspace` line.

For Codex, Mesimon creates an empty `.codex/` directory in its managed Git worktrees before
starting or waking a session. This lets Codex reuse the main checkout's saved trust on its
local app-server connection, including in older ticket worktrees. Existing `.codex` content
is left alone; no configuration file is added, and the empty directory keeps Git clean.
Trust the main checkout once by running `codex` there and accepting its folder dialog;
if it is already trusted, no action is needed there. Explicit worktree trust settings still
take precedence. Plain folder workspaces with nested repos have no main Git checkout to
inherit from and may still ask for each ticket's folder.
Codex remembers the exact hook definitions you trust. New or changed hooks need review
again. When either trust dialog blocks startup, the card reads `TRUST`. Press `Tab` to
reach sessions needing you. On a recognized Codex dialog, `w trust folder and hooks`
answers the folder question and **trusts all the hooks Codex lists**, including hooks from
other sources. They can run outside the sandbox. To review them individually, open the
pane with Enter. If the hook screen appears more than eight seconds after you press `w`,
press `w` again to accept it. Remote Control accepts folder trust only. The ticket's
prompt waits for the composer. Codex records trust in its own settings.

What you step into is the agent itself: Claude Code, Codex or agy exactly as you run it without
mesimon, with the same prompt, the same slash commands and the same permission dialogs. Type to
it, answer its questions, interrupt it.

![From a card to its ticket page, then into the agent's own terminal at full screen. A line is typed to it there and it answers. Then back to the ticket page, the agent still working](../assets/demo/agent.gif)

<sub>With Enter on a card set to agent, `enter` steps into the agent's terminal. A click on
`← Back to Mesimon` or `F12` (`fn+F12` on a Mac) returns to the board while it keeps working.</sub>

The board is deliberately quiet — exactly one saturated colour exists, and it means *this
session is waiting on you*.

`x` sleeps a ticket's sessions, its helpers included, and wakes the ticket's agent again. When
finished agents sit idle in DONE, `X` sleeps them all. The Esc menu archives finished tickets and lists the archive. A column's
settings can hold back a ticket whose `Summary` still has an unticked box (**Coming in › Needs
boxes ticked**, off by default): it cannot enter that column, is never offered from it and
cannot be archived from it until the box is ticked or taken out. When a rule like that refuses
the move the board makes on its own at a turn's start or end, the card stays where it is and the
ticket page says why in grey under the branch, in the rule's words (`held: pipeline running —
before REVIEW ∙ 2m ago`), until the ticket moves or the rule passes; the ticket's agent reads the
same line when it asks for its ticket. The line also says why a merged ticket has not arrived in a
column that waits for a deployment, once one of its pull requests is there and another is not
(`held: app-v2 !45 pipeline running — before STAGING`), or when no repository has that environment.
A ticket simply not deployed there yet says nothing. **Closing the board
does not stop your agents** — that is the point of the daemon.

The footer names the main keys for whatever you are looking at; `?` opens the complete key
reference for the current screen.

## A snake while you are away

With **Settings › Behaviour › Snake while idle** turned on, after an hour with no
key, paste or click, a snake comes out in the board's empty cells and plays
itself. It is off unless you turn it on. Agents working is not you at the keys, so their progress
never holds it off. It never comes out while a ticket needs you, while the board
is disconnected, over a dialog, or while the terminal is unfocused or too small,
and a ticket raising its hand sends it away at once. `esc` stops it; a click on a
card or a scroll does too.

`^g` hands the snake to you: the arrow keys or `hjkl` steer, `space` pauses or
starts another round, `^g` again hands it back, and `?` shows the keys. The snake
eats `*` snacks, grows and gradually speeds up; avoid its tail, the cards and the
screen edges. Scores and bests last while it is out.

The snake occupies empty space around the cards. Tickets, agent states and the
header keep updating. Moving cards leave the round running; only covered pieces
move to nearby empty space, preserving the snake's length. If cards leave too
little room, it waits with its progress intact and continues when space returns.

Snake while idle is the machine's setting, not a board's; turning it off also
stops a snake that is out.

## Descriptions, notes and links

![Writing a ticket's description with tab, opening its page, and opening a link from its agent's note with ctrl-k](../assets/demo/ticket-page.gif)

<sub>`tab` adds two lines to the brief, `enter` opens the page with the note its agent left, and
`ctrl-k` opens one of that note's links.</sub>

`tab` on a card shows its description, the brief its agent starts from, drawn as markdown under
the card: `j` and `k` scroll, `{` and `}` walk to the ticket's other notes, `tab` walks the
note's links and on into the next note (`shift-tab` back), `enter` opens the selected link (`c`
copies it), and `w` turns the wrap off so `h` and `l`
scroll a long line sideways. With no link selected, `enter` edits the note on screen; `ctrl-s`
saves it and `esc` leaves the editor, both back to the note, and `ctrl-g`, there or on the note
itself, opens the text in your own editor instead. A card with no description opens the editor straight away. In the new-ticket
composer, `tab` opens the same editor for the new ticket's description, and `ctrl-s` files the
ticket. On the ticket page, the description is the first note under NOTES. Select it with
`j` and `k` to read it beside the rail. In a window under 107 columns or 24 rows the page is the
conversation alone: `s` lists its raised hands, sessions, helpers and notes, `enter` there shows
one, and `esc` on a note goes back to the conversation. `ctrl-g` on a selected
note opens it in your own editor, and leaving that saves it. Notes you write
with `N` and notes the agent writes follow it. Notes are markdown.

To delete a note, select it under NOTES and press `d`. Check its name in the popup.
Press `d` again to delete it and return to the conversation. Any other key cancels.
To delete, archive or snooze the ticket itself, press Esc to return to the board first.

An agent can change one passage with `edit_note`. The text has to match exactly once,
including spaces and line breaks. The note must still fit in 32 KiB and cannot be left blank.
With `with_rev: true`, `read_note` returns the text and its revision together. If you change
even a different line before the agent saves, the board refuses the passage edit and tells the
agent which note changed. Each save returns the new revision.

A whole-note replacement or deletion through `write_note` gets the same protection when it
includes `rev`. Without it, the write is unconditional. Only a crown can change another
ticket's notes.

`ctrl-k`, on the board or on a ticket page, lists every link in the ticket's notes and in its
agent's latest reply: web addresses, files in the ticket's worktree or checkout (with a line
number when one is written), other tickets, pasted pictures, and commands: every line of a shell
code block (` ```bash `, `sh`, `zsh`, `shell` or `console`; the `$ ` prompt left off), a line of
an untagged code block that starts with a prompt (`$ `, `! `) or a program's name (`cat`, `git`,
`cargo`…), and inline code that does the same, such as `` `cat ~/notes.txt` ``.
`enter` opens one: a web address in your browser, a text file in your editor, another ticket by
moving to it. `c` copies it instead. A command is only copied, never run, and `enter` does
nothing on one. The ticket page, the transcript and the note reader walk the same commands with
`ctrl-n` / `ctrl-p`; there `c` copies the picked one and `enter` puts it in the ask field after
`!`.

A section headed `Summary` in the description or a note adds boxes to the ticket's checklist.
A helper's checklist stays in its own note.

```markdown
## Summary
- [ ] T-12
- [ ] T-13
- [ ] Approve the screenshots for T-12
```

**Story checklists.** Put just the key of another ticket on this board after a box
to make it a sub-task. The board shows its current title and ticks the box while the
ticket is archived or in a column with **Needs merged branch**. If no column requires
a merge, the last column counts. A snooze keeps the column's result. A missing key or
the story's own key stays open.

The tick clears when the sub-task reopens. The board ignores the saved mark and leaves
the note unchanged. Add words, as in the screenshot approval above, to keep the box manual.

The card's underline shows progress. With replies shown (`p`), the selected card lists open
boxes under the reply. The agent reads the same progress in `get_ticket`. On the board or
a ticket page, `ctrl-j` lists every row. `space` ticks or unticks a manual box. If the note
has changed, open the dialog again. `enter` opens the linked ticket or a link in the line
(a web address first). Without a link it opens the note at that line.
`a` (or `shift+enter`) opens the ask field with the line quoted, and `c` copies it.
A tick that finishes the list sweeps across the card's underline twice.
Settings › Appearance › `Summary on cards` chooses how much the cards show. `full` shows
the underline and the rows, `hover` shows rows under the selected card only, and `none`
hides the checklist on cards (`ctrl-j` still lists it).

Terminal.app uses a plain underline for the completed portion; the unfinished portion is
bare. Text and background colors stay in RGB. The color sweep requires independently
colored underlines, so Terminal.app updates the completed length directly instead.
Its ticket description bar is one cell wide so it stays continuous when the font leaves
space between rows.

## Filing a ticket from a script

`mesimon ticket create` puts a card on a board from the shell, the way the composer does, and
prints its key:

```sh
mesimon ticket create --repo ~/code/app --column TODO --title "Flaky login test" \
  --note "https://example.slack.com/archives/C024BE91L/p1700000000000100"
```

`--repo` is the repository the board belongs to (default: the current directory), `--column`
one of its columns, `--note` the description (`-` reads it from stdin) and `--tag` a tag the
board already has, repeated for more than one. The board's daemon is started when none is
running, so the ticket lands with the board closed, and a refusal (a column or tag the board
lacks) files nothing. mesimon ends there: a Slack command, a launcher or a git hook that calls
it is yours. Two things are worth knowing when you wire one up. If the crown runs your board, a
ticket it finds waiting may get an agent, so land the ticket in a column the crown leaves alone
when you want it to wait for you. And put a link in the note rather than a message's text: an
agent reads the description as its brief, and anyone who can write in that channel would be
writing it.

## Keyboard layouts and terminals

Every way back to mesimon from an open session:

- Click `← Back to Mesimon` at the left end of the session's bar. It works on every keyboard
  layout, and while you are scrolled up.
- Press `F12`. On a Mac laptop that is `fn+F12`, or plain `F12` if you set the top row to
  standard function keys.
- Press `ctrl-]` or `ctrl-5`.

On Hebrew and other layouts that mirror the bracket keys, `ctrl-]` arrives as Esc, which
interrupts the agent instead of coming back. Terminal.app may beep without sending anything for
`ctrl-5`. Use the button or `F12` there. In iTerm2 you can also fix the keystroke itself,
leaving Escape alone: Keys → Key Bindings → `ctrl-]` → Send Hex Code → `0x1d`.

Every key is an English letter, so on a layout whose letters are not Latin (Hebrew, Russian,
Greek, Arabic) a letter pressed on the board is no key at all. mesimon pauses instead of
guessing: the footer names the layout, and every character key is ignored until you switch to
English and press a letter, which then acts. `esc` dismisses the pause. Arrows, `enter`, digits
and the `ctrl` keys keep working, and text fields take any language.

Terminal.app's `shift-enter` sends Escape followed by Return. Mesimon recognizes that
sequence on the board and forwards it as modified Enter inside an agent's pane, keeping
plain Return separate. The same Escape+Return sequence from an Alt/Option+Enter mapping
is accepted too. This does not require enabling other extended keyboard features.

If `shift-enter` arrives as plain Return, Mesimon cannot distinguish the two keys. On
other terminals it detects distinct Shift+Enter through the kitty keyboard protocol.
On iTerm2 a possible cause is a key binding on Shift+Enter — Claude Code's
`/terminal-setup` installs one that sends a plain newline. Delete the `⇧↩` row under Keys → Key
Bindings and Profiles → Keys, then start mesimon again, in an iTerm2 tab rather than inside your
own tmux.

For a similar appearance across terminals, use the same Mesimon theme, font, font size,
and character spacing. Compare at the same number of columns and rows; window sizes in
pixels can differ. An opaque terminal background makes the comparison easier. These are
terminal-profile choices; Mesimon does not change them. `mesimon doctor` reports the board's
color profile and why it was selected. If an agent pane looks different from the board,
check it separately: that pane also passes through tmux.

## The mouse

The board reads the mouse. A click on a menu or list row is that row's `enter`: it opens,
toggles or chooses at once (a row that asks for `enter` twice still does; the External drawer
only moves to the row). A click puts the cursor on a card, a column's header, a rail row, a tag
or a file, and a click on the one the cursor is already on acts on it, so a double-click opens a
card's page or focuses a session. A key hint is a
button: `? keys` in the footer opens the key list, `enter` on a dialog's edge presses Enter. A
click outside a dialog closes it, the way `esc` does: the note editor asks first when it holds
unsaved text, and a field being typed into (a column's name, a tag's) keeps the dialog open. The wheel walks the column or list under the pointer, and scrolls the
ticket page's preview, the diff and the release notes. Whatever the pointer is over lights up.

In a title, a note or any field being typed in, a click puts the text cursor where you
clicked. Drag to select text: the selection is copied when you let go, and the footer says so. A
click acts when the button comes up, so the press that starts a drag presses nothing. The
terminal's own selection still works with a modifier held: `⌥` (Option) in iTerm2, `shift` in
most others. Settings › Behaviour › `Mouse` turns the mouse off and gives the terminal its
selection back.

Rest the pointer on a card for a moment and it opens with its latest reply, the way `p` opens
the selected card; the cards below move down. It stays open until the pointer rests on
something else, and any key closes it.

## Agents and follow-ups

Choose the provider for new sessions with **Settings › Agents › Default tier**: `claude` runs
Claude Code, `codex` runs Codex and `agy` runs Antigravity CLI. Claude Code is the initial default. Settings opens on the
machine's settings and `b` switches it to this board's; either way a row shows what this board
runs, and where the board sets its own value the row's description names the machine's beside
it. Switching providers
leaves existing sessions, including sleeping ones, with their original provider. Accepted queued
starts keep their choice.
A ticket has one agent of its own at a time; [helpers](#helpers) work beside it.
Where Claude Code is 2.1.287 or newer, mesimon loads its own mod into each Claude session it
starts, in place of the hooks and the MCP server it generates for an older one; `mesimon doctor`
says which of the two a session got. The mod reports the session's events to the board, refuses
its writes to the board's files and serves its board tools. On a Team or Enterprise account,
Claude Code keeps its hook events from a person's plugins, so the mod there reports the session
from Claude Code's own events instead, and one hook beside it reports permission requests;
`mesimon doctor` says so. Claude Code 2.1.299 to 2.1.312 keep compaction from a person's
plugins there too, and a release past those is not known. A `/compact` you type, or one the
board sends, is still seen; an automatic compaction is not. While Claude Code compacts on its
own, the card keeps its state, words for that session (a queued prompt, or the crown's ask or
wake) are not held back until it ends, auto-park may put the session to sleep in the middle of
it, and a crown is not given the board's rules again afterwards. `mesimon doctor` warns where
this applies, or where it cannot tell; no setting in mesimon changes it.
Through the mod, a session gets its brief and every prompt you send it as your own words, whole,
without anything typed into its pane, and a question it asks is answered straight in its dialog
when you answer from Remote Control or the crown does. A session without the mod has its prompts
typed and its dialogs keyed, as on an older Claude Code. A plan is still accepted by a press on
its dialog either way.

Follow-ups are sent `now` by default. A `queued` one waits for the current turn to end, including
approval stops, and for any other ticket's agent at work in the same checkout. It does not wait for
the ticket's own [helpers](#helpers): the agent may answer you, and edit or commit, while one works
beside it. What is more than a message still waits for them: a prompt in plan mode, a plan's
accept, a start or a wake, and a line that begins with `!` or `/`. A question holds a queued prompt
instead: words queued before or while the agent asks one
wait for your answer and then your Ctrl+Y (`agent asked ∙ you send`), and an ask behind another
ticket's question says so (`queued ∙ after T-3's answer`). Cycle a composer with
Shift+Tab to send otherwise: `now`, `queued`, and on a Claude agent `immediately`. Sent `now`, your words go at
once (on the mod road a working agent reads them after its turn ends). Sent `immediately`,
mesimon puts them in Claude Code's prompt box and presses its send-now (Ctrl+X Ctrl+S), so a
working agent reads them before its running command ends. That command keeps running in the
background, and the turn goes on. On the mod road a draft you are typing in the agent's own
prompt box is never replaced: the words are then sent `now` instead. A queued prompt appears on
the ticket page; Ctrl+Y sends it now and Ctrl+U takes it back for editing. Remote Control
sends `now` by default too, and offers the same two actions on a queued prompt.
The queue holds one prompt per agent. A daemon restart drops a follow-up waiting for an agent that is
already running; words that start or wake an agent are kept.
Words that begin with `!` are a shell command for Claude Code's prompt box, as when you type
`!` in its pane: from the ask field or from Remote Control they are typed into the box, which
runs them in its bash mode and shows the agent the output — the road for a step auto mode
refuses the agent, such as a deploy. The ask field draws them as a shell prompt: the `!` in red
where its caret was, `shell command` under the words, and `SHELL` and `enter run` in the
footer. Codex runs them in its own shell mode too. The box takes a `!` line only while it is empty, so one is
refused while a draft sits in the agent's own prompt box, and the card spins on the command
while it runs. Only you send one: a `!` line in the crown's `ask_agent`, or in a linked board's
ask, is refused, as is a ticket title an agent sets that begins with `!`, since a start types the
title into the box. For the same reason a Claude agent is not started on any ticket whose title
begins with `!`; rename it first.

## Helpers

A helper is one more agent on a ticket, beside the ticket's own, started on a prompt you wrote. A
reviewer reads the branch while the agent goes on, a tester runs what it built.

**Settings › Agents › Helpers** lists this board's helpers. `+ new helper` asks for a name of up to
16 characters, no other helper's, and then opens its prompt in the editor, where `ctrl-s` saves it.
`enter` on a helper opens its page: its name, its prompt and **Delete helper**, which takes two
presses. A changed prompt is for helpers started after it. A deleted helper is offered on no
ticket, and the ones already on a ticket stay, with the name they started with, and can still be
asked. mesimon ships no helpers and no prompts for them. They are kept in the board's
`columns.toml`, and an import from another board does not bring them.

**Starting one.** A ticket's page has a row for each helper the ticket has none of yet,
`+ reviewer   on claude`, on the board's default tier. `ctrl-r` steps the tier, `ctrl-shift-r`
steps it back, and `enter` starts the helper. `shift+enter` starts it with words of yours after its
prompt. Files cannot go with those first words: start it, then send them. A helper works in its
ticket's folder. Where the ticket's worktree was cleaned up it works in the main checkout, and
waits there behind the agent at work. In a column whose agent tools are off no helper starts.

**On the ticket page** a helper is a row under the ticket's agent, with its name and tier.
`enter` steps into its pane, wakes it or resumes a crashed one, `shift+enter` asks it, and `ctrl-r`
moves it to another tier of its provider. The crown can start the same helper on a second tier;
a ticket never has it twice on one. Each helper keeps its own conversation and its own queued
prompt.

**On the board** a card names a helper only while it works, failed or waits for someone, such as
`> reviewer ⠋`, those that wait first and `+2` for what does not fit. A helper that needs you
lights the card as the ticket's agent does. A helper never moves its ticket. `x` sleeps the
ticket's agent and every helper on it, and wakes the agent alone. A ticket with an awake helper is
not archived or snoozed until the helper sleeps.

**Waiting for the crown.** When an agent or helper raises a hand for the crown, its
spinner keeps turning while it works. At rest a grey `↯` (`~` in ASCII) shows the wait.
A helper wears it beside its name when the card shows helpers. A bolt beside the ticket key
or tier still means words are queued for that ticket. Incoming work keeps its usual marks.
Open the ticket to read the question under `waiting for crown`. The hand still holds the
merge train.

Only hands that need you light the card, count in `!N` and appear in Remote Control.
**Settings › Notifications › Crown's agents** can still announce a raise on your computer.
If the crown goes away, the worker's unanswered question lights up. A sleeping or failed
crown gets one minute to recover. After 15 minutes from the raise, the worker's card lights
even if the crown is still busy. An earlier warning on the crown for that same wake counts
as the alert.

**What it leaves** is notes under its name. They are never the ticket's description, and a
checklist or a pull request in one does not count for the ticket. A helper edits only its own
notes. When it needs an answer it raises a hand under its name, and your answer wakes it if it
sleeps.

**From your phone**, a ticket's page picks between its agent and each helper. You can read a
helper's chat, answer its permissions, questions, plans and hands, send it words and wake it
while it sleeps, and its alerts name it. Starting a helper, parking it, changing its tier,
bringing back an ended one and its terminal screen stay at your terminal. See
[Remote Control](REMOTE-CONTROL.md#helpers).

**The crown** can start a helper with words of its own after the prompt, ask it, sample it and put
it to sleep, and can propose new ones ([Proposes setup](#the-crown-one-agent-runs-the-board)).
A helper answers to whoever started it: the crown's words for one you started wait on the card for
your send. A helper the crown started counts among the agents it may have awake, and when it
finishes the crown is told which notes it wrote.

## The crown: one agent runs the board

Press `ctrl-o` on a ticket to crown it. Its agent can then work on every other ticket through its
board tools: move, retitle and tag them, write their notes, set their workspace, start an agent on
one, and leave words for another ticket's agent, which wait on that card until you send them. It
archives a ticket only where you let it (**Crown archives tickets**, below); otherwise it moves a
finished ticket to DONE and you archive it. It watches a ticket you started only where you let it
(**Crown watches tickets**, below). Each edit is checked against the ticket as the agent last read it, and the card it lands on
lights with what was done (`♛ moved`, `♛ tagged`, `♛ started`). One ticket wears the crown at a
time. Only you can give it, and `ctrl-o` on the crowned card takes it back.

Mesimon's built-in crown rules state only what the board does and what stays yours, never how the
crown should coordinate. Your own coordination habits live in `~/.local/state/mesimon/CROWN.md`
(every board on this machine) and `.mesimon/CROWN.md` (this board, layered after the global file).
When you crown a ticket with neither file present yet, Mesimon opens a compact `♛ CROWN` choice
dialog (`Add default CROWN.md (recommended)`, `View or edit playbook…` to inspect or edit in
`♛ CROWN PLAYBOOK` first, `Skip for now`, or `Don't ask again`; `b` switches between all boards
and this board). Present `CROWN.md` files appear as `♛` rows at the top of the crowned ticket's
notes (`enter` or `n` edits; saving blank twice deletes), and **Settings › Crown › Playbook**
opens or creates either file at any time. The editor holds 32 KiB. The crown sees up to
16 KiB per file inline, with the full path above and below a truncated playbook. A missing one stands there as a quiet `none yet` row
that says what the file is for: `n` opens its starter in the editor (`ctrl-s` saves it, `esc`
leaves nothing behind), and `enter` adds it as shown where the page has room to show it
(elsewhere, `enter` opens the editor too).

![A ticket in a CROWN column of its own, under TODO, is crowned with ctrl-o and started. Its agent starts agents on two other tickets, a bolt running to each card, and its own card lights with a question, still in its column](../assets/demo/crown.gif)

<sub>A ticket filed with its brief is crowned with `ctrl-o` and started. Its agent files two
tickets, tags one and starts an agent on another; the filed, tagged and started cards light as
they change.</sub>

You can watch the crown work without opening its session. Each action strikes: a bolt of
lightning runs from the crowned card's `♛` to the card it acted on, and the word for what was
done arrives with it. The title lights from where the bolt lands. A card the crown moved stays
as a faint ghost in the place it left while the bolt runs through it, so you see the column it
came from as well as the one it went to. An agent the crown put to
sleep dims its title for a moment, a ticket the crown filed writes its title in, and a ticket
it archived burns away before its column closes up. When an agent it started reports back, a
bolt runs the other way, from that card to the crown. **Settings › Appearance › Crown's
actions** turns the lightning off for this machine; the card still says what was done.

On the first start after the upgrade, a question or plan already waiting on a worker the
crown started wakes the crown. You no longer see a banner for that worker's questions
or plans unless you turn on **Settings › Notifications › Crown's agents**.

The crown can send words to an agent it started without your `^y`, answer that agent's
questions and accept its plans. Its words reach that agent by the queue once the agent is idle. The card
lights `♛ sent`, and the activity feed records the send as the agent's. Words that would wake a sleeping
agent need a free seat in the crown's budget and hold it while they wait. The crown can also send
its words `now` or `immediately`, as your Shift+Enter does with the send set to either: they reach
a working agent at once instead of waiting for it to go idle. It cannot send them that way while
the agent is at a dialog. A question from such an agent wakes the crown, which reads it on the
agent's ticket and may pick one of its options, tick several where the question takes several, or
type a one-line answer in their place, through the same screen-checked road as Remote Control's
question card. A dialog that asks several questions at once is answered whole, one answer per
question, because Claude Code submits them together. A Codex agent's question is the crown's
too: the crown picks one of its options and the board presses it in Codex's own dialog; words
typed in its place and several questions at once stay yours. The card lights `♛ answered` and reads
`answered by T-411: Okta` while the agent works on the answer (several answers are joined by `;`),
and the activity feed records the answer as the agent's. A question or plan from a seat you own
waits for you. Words from the crown wait for you unless a watch admits them.
A secret or a form waits for you. mesimon does not read the question to decide.
The crown is told that a question about
secrets or credentials, spend or quota, something destructive or irreversible (deleting,
force-pushing, publishing, sending to people), a preference its brief leaves open, or anything
beyond the brief is yours, and that one such question in a batch makes the whole batch yours.
If you answer first, the crown's answer is refused.
Taking the crown back holds unsent words on their card. Where its words are held for you,
`^y` sends them at the level the crown chose and `^u` drops them. The ticket page's ask field
is yours alone and never opens on them. Words you type there are sent as yours even when
they match the crown's. Words the board sends by itself,
the crown's to an agent or a linked board's to the crown, show only as the count in the ticket
page's corner (`♛ T-411 +1`, `↯ relay +1`) until they reach the agent; no key sends or drops them,
and words you queue go ahead of a linked board's without replacing them. When another ticket
holds them and the row has room, the corner names it: `↯ relay +2 ∙ after T-12`.

A permission prompt an agent the crown started stops on wakes the crown as well, and only you can
allow it. The crown reads what the prompt asks on that agent's ticket and may refuse it with words
the agent goes on with, such as another command to run. The board has no way for it to allow one.
The card still needs you and your banner still comes; answer in the agent's pane or from Remote
Control, and if you answer first, or have the pane open, the crown's refusal is not sent. A
Claude agent gets the words as the reason for the refusal. For an agy or Codex agent the board
refuses the prompt in the pane, only while the screen shows a permission prompt it knows, and
then sends the words. The card lights `♛ denied permission` and reads `permission denied by T-411:
Run the dry run instead`, and the activity feed records it as the agent's. An agent you started
asks you alone.

A plan an agent the crown started stops on wakes the crown too, a Codex agent's as a Claude
agent's. The crown reads the plan on that agent's ticket and may accept it the way the board's
own accept does: one Enter on the plan dialog's first row, only once the screen shows the dialog
with the cursor there, and only while no other agent is working in the same checkout. The card lights `♛ accepted plan` and reads `plan
accepted by T-411` while the agent works on the plan, and the activity feed records the accept as
the agent's. The crown may instead send a Claude agent's plan back with words, as you would on the
dialog's `Tell Claude what to change` row: the board moves to that row, pastes the crown's words
into its empty field and presses Enter, reading the screen before every key. It stops, with nothing
more typed, when you are attached to that agent's pane, when the field already holds words, when
the cursor moves, or when the plan changes. The card lights `♛ sent plan back` and reads `plan sent
back by T-411: <words>`. The crown is told that a plan reaching past its brief is yours: you answer
the dialog. If you answer first, the crown presses nothing.

When the crown starts an agent in a worktree and the worktree cannot be made (the repository has
no commits yet, or the ticket's branch already exists), the crown is told why, in the words the
card shows, and no agent starts. A fix outside the ticket's brief is yours, the crown is told so,
and a start once you have made it tries again.

The crown is told that raising its hand on its own card is its way to reach you, because you read
the board and its attention count, not its pane: a step left to you only in its session's words is
missed. What to raise, and how to word it, is the crown's, or yours to tell it. One hand stands on its card at a time, the latest reason showing, and it comes down when you open
its ticket or send it a prompt.

Answer a hand on the ticket page from **NEEDS YOU** or the hand itself, or in **Chat** on
your phone. Shift+Enter on a board card sends an ordinary prompt. It does not pick a hand.

Even when several hands offer the same choice, the agent receives the hand’s kind and full ID,
the quoted reason and your words. Here is an example of a decision.

    decision hand 01MA1XM2BXDJVNX3446P3HF2SN
    > Send to Maya?

    The person chose:
    Send it as written

A written answer says “The person answers:”, a step says “The person reports:” and a question
back says “The person asks:”. A note follows the choice or completed step on a “Note:” line.
A note on a choice, a completed step or a proposal decision fits **2,048 UTF-8 bytes** on
one line. On the board, press `n` on the choice to write a note. `ctrl-g` in a note, a written
answer or a question back opens it in your own editor. Leaving the editor brings the words back
to the field, and `enter` attaches or sends them. Long notes wrap under
the choice and show up to five rows around the cursor. Enter attaches the note. A paste
that exceeds the limit is trimmed with a warning. Picture links count toward the limit.
Your phone shows the byte count as you approach the limit and keeps the draft
if you go over. When connected to an older computer it uses that computer’s 512-byte limit.
A written answer or question back still fits 8,192 bytes.

Only a question back on a typed hand includes the revision the agent can now edit. Acknowledging
a notice stays on the board. A setup outcome starts with “setup proposal” and its ID, followed
by the result and any note. Your conversation on the ticket and phone shows your words and note.

After a crown clears its conversation, your reply to an earlier hand goes to the same crown
session. The header starts with “From a previous conversation” and the quote includes the raise
time, explanation, choices, recommendation and links when present.

**Settings › Crown › Archives tickets** (off by default) lets the crown archive a ticket and
restore an archived one. While it is off, the crown is refused in words that name this row, and it
moves a finished ticket to DONE instead; you decide when the card leaves the board and when its
merged worktree is reclaimed. Turned off, it holds from the crown's next call.

**Settings › Crown › Watches tickets** (on by default) lets the crown watch a ticket you
started yourself. The board then wakes the crown for that ticket as it does for the agents the
crown started: when it delivers, finishes a turn, raises its hand or is merged, one sentence
saying so is sent into the crown's session (a raised hand's with the agent's reason in quotes),
and the watch ends when, after a merge under it, no pull request on the ticket is still open,
one you set aside not counted. So
on a ticket with several pull requests, each merge wakes the crown, and so does closing the last
open one once another has merged. One the agent reviewed or named under `Summary` counts too. A
merge from before the watch does not. While it watches,
words the crown leaves for that ticket's agent go to it as they go to an agent the crown
started instead of waiting for your `^y`; when the watch ends, words
still waiting go back to you. The agent otherwise stays yours: its questions and plans wait for
you. The watch also lets the crown park the agent once it is eligible to sleep. The crown is told
that a loop that polls a ticket keeps its session busy, which holds the merge train and the
watch's own wake. While the row is off, the crown is refused in words that name it, and says
so to you. Turned off, every watch ends.

**Settings › Crown › Reads context** (on by default) puts each agent's context fill on the
crown's `get_ticket` of its ticket: the input of the agent's last request against its
model's context window, read off the session's transcript every 30 seconds and at each turn's
end, so it trails a request in flight. After a compaction it says `compacted` until the next
reply measures the conversation again. A worker can read its own context fill with either setting.
Its own ticket also shows elapsed seconds during a turn and the crown’s estimate when the crown
gave one for that work. **Settings › Crown › Reads cost** (off by default) puts
the ticket's cost there, its all-time figure: an estimate at the models' API list
prices, not a bill. A crown's `ask_agent` text that begins with `/` is typed into the agent's
box and entered as a command, so `/compact` sent that way compacts a Claude Code or a Codex
agent's conversation.

**Settings › Crown › Samples agents** (on by default) lets the crown read an agent it started,
at the moment it asks: how long its turn has run, the tool it is running and for how long (the
call its transcript shows with no result yet), its last five tools, the last text it wrote, its
background tasks and the last 40 rows of its pane. Each is bounded and scrubbed, nothing is
sent to the agent. A seat you own stays outside the crown’s sample, even on a watched ticket.
While the row is off, the crown is refused in words that name it.

**Settings › Crown › Proposes setup** (on by default) lets the crown propose changes to crown
instructions (the board's and the machine's `CROWN.md`), agent tiers, columns and their settings,
and [helpers](#helpers): a new one, a new name or prompt, or removing one. A new helper's prompt and
a changed one are shown whole.
It can also propose adding a tag by name and group. A proposal opens a hand on the crown's own ticket
and writes nothing. You approve or reject it whole, with an optional note, at the computer that
holds it; only approval changes the board, and the crown is told which you chose. A target that
changed since the crown proposed it is never written over yours: the proposal cannot be approved,
and the crown can propose again. Taking the crown off its ticket withdraws its open proposals.
While the row is off, the crown is refused in words that name it.

On the crown's ticket page, Enter on the proposal's NEEDS YOU row unfolds it in place: one line
per change in the words of the dialog that sets it (a new column's settings indented under it,
a setting as `before → after`), a `CROWN.md` change as its diff under its line (a diff longer
than eight lines opens on Enter), then one sentence for what the board will do without asking
you once approved (merging, moving tickets), then Approve and Reject. The cursor opens on the
first change, where Enter does nothing, so Approve is always pressed on purpose. On Approve or
Reject, `n` attaches a note to that answer. On a phone, the card in the crown's chat lists
the same changes with Approve, Reject and Add a note; Show opens a long `CROWN.md` change. To discuss the proposal, press Shift+Enter
(Alt+Enter where shown) on the open sheet or tap Clarify… in Mesophon. The crown receives
your question with the proposal quoted. You can still read it. Approve and Reject wait until
the crown proposes the same changes again or revises them. The crown can also withdraw the
proposal. If the crown clears its conversation, you can ask again on the same sheet. The
new conversation gets the earlier proposal with your question. If that crown session is
gone, open the hand and press Enter on its Lower the hand row, or tap Lower in Mesophon, to
close it without applying anything. When a target has changed, its line shows what is there now and Approve says
why it is off. A proposal whose body is on another of your computers is drawn faded,
counts in no needs-you there, and says to answer it where it was proposed.

Once approved, the hand says `u undo settings`: the first `u` asks, the second puts back each
setting from what it replaced and tells the crown. It cannot undo what the board did since (a
merge, a move). A change you edited since is left as it is and named. The undo is one step, while
the hand is open. It cannot bring back a ticket's pick of a removed tier, or another column's rule that
pointed at a removed column. While a proposal is open, the `CROWN.md` it changes reads `proposed`
on the rail, and the TIERS and HELPERS lists and the COLUMN dialog say `change proposed` on what
it would change.

**Settings › Crown › Reaches boards** links this board with another mesimon board on the same
machine, so the two crowns can talk. The list shows the boards whose daemon is up right now, by
name and folder, with who wears the crown there; Enter on one links it, and a board that is not
open is linked by typing its folder. A link works both ways and shows on both boards, so one
pick is the whole setup; Enter twice on a linked board unlinks it for both. From then on the
header names each linked board after the merge word, quietly. The crown here can send words to
the crown there with `ask_board`, naming the board. While the words wait, the corner of the
receiving crown's ticket page counts them (`↯ relay +1`). They reach the crown at idle or
mid-turn, wrapped in the **Board ask** template (Settings › Agents › Agent prompts), which
names the asking board and its crown's ticket. The reply goes back through the same tool
with the **Board reply** template. While words go, a bolt runs from the crown's card up
to the board's name in the header, which lights in the crown's colour for a few seconds with
what happened: `sent ask to relay`, `relay asks`, `relay replied`, `replied to relay`. A board
that is not open, has no crown, or is not linked refuses in words, the header says why, and opening or
crowning it is yours. Nothing travels except on your say-so:
no board is linked by itself, and a link reaches boards on this machine alone.

The crown may name an agent tier for each ticket it files or starts; a ticket it names none for
runs on the ticket's own tier, else the default. Give each tier a description in **Settings ›
Agents › Tiers**: when to use it, in your own words (`docs, renames, one-file fixes`, `cross-crate
refactors and anything touching the daemon`). The crown reads every description as your words on
when to use that tier; how it chooses is its own, or yours to tell it in a prompt. A seat you own
keeps your tier on the wake that transfers it to the crown. Other agents can read the descriptions
but cannot choose a tier for a ticket they file;
that choice stays with you when you pick the ticket up. mesimon does not judge how hard a ticket
is. The crown makes the choice, against what you wrote.

At most three agents the crown started may be awake at once; **Settings › Crown › Starts
agents** changes the number or turns starting off. A ticket the crown started can never be crowned itself. The crown
may put an agent it started to sleep once that agent is idle, the same park as `x` on its card:
the conversation is kept, `c` wakes it, and while it sleeps its seat is free for another start.
The crown chooses each ticket's workspace when it files or starts it, a worktree of its own or the
shared checkout. It is refused the shared checkout while another ticket's agent is awake or still
stopping there. A safely sleeping agent releases it without archiving its ticket. The crown
can wake a parked agent in its existing workspace. A crown’s explicit `start_agent` takes
ownership when the agent launches. If you wake the agent or send it words while that launch
is pending, you keep the seat. After a crash or machine restart, the crown can resume a
conversation it owned. To resume a crashed agent you own, press `enter` on its row. To start
fresh, press `y` on the board, choose what to keep and press `enter`. Start an agent on the copy.
The crashed agent stays resumable on the original ticket. An ordinary wake resumes the
conversation idle.
The receipt reports any queued or held words. Missing history can require a fresh conversation
in the same seat, and a Codex seat parked before its first turn can receive its ticket brief.
Who merges a finished worker's branch depends on the board. The merge train lands it where the
train is on and the ticket's column reaches a merge. Where the train will not — it is off, you
took the ticket off it with `t`, or its column's train setting stops short of a merge — the crown
merges it with `merge_ticket`, the same fast-forward `m` makes, and tells the worker where **Auto
merge tells the agent after a merge** is on; the card reads `♛ merged`. Tickets whose words came from outside
are yours to merge. The crown reads who merges on every worker's ticket
(`merge: by train, crown or person`, with the reason), and the sentence that wakes it on a
delivery carries the word. A branch behind its base is never merged by the crown: it asks the
worker to rebase first.
Where a merged ticket goes is its column's **Branch merged** setting: a merge by the train, the
crown or `m` moves the card to the column it names. A new board's REVIEW names DONE; on a board
made before this setting, REVIEW names nothing and a merged card stays there until it is moved.
The crown can also take one ticket off the train for its own review, the same flag as `t`, while
the train stays on for every other ticket. Held, the train neither merges that branch nor asks its
agent to rebase. The worker's delivery wakes the crown, and the crown's words still reach the
worker. When the review passes, the crown hands the ticket back. Handing it back merges nothing
at once: the train lands it on its usual terms. You can hand it back yourself with `t` on its
page, as for a ticket you took off the train. The crown never hands back a
ticket you took off the train yourself. A hold cannot undo a merge already made. A rebase
the train asked for before the hold still runs, but nothing is merged after it.
Once that agent's branch is merged, the crown moves its ticket to DONE, so a finished worker is
closed without asking you. Where **Crown archives tickets** is on, it may also archive the ticket,
which reclaims the merged worktree. A column’s **Free worktree** setting can instead remove
a merged, clean worktree after its panes close while keeping the card, branch and binding.
It is on for DONE on new kanban boards; existing boards opt in through the column dialog.
Uncommitted changes and untracked files keep the tree, with the reason on its card. Waking
the agent rebuilds the directory on the retained branch before resuming it.
Crowning types nothing into the agent's conversation. The first successful structured
board tool reply carries the crown rules and playbooks. The board sends them again when
the rules change or it detects a new conversation or completed compaction. A restart alone
keeps the delivery receipt. Later replies point to `get_ticket` with `full: true` on the
crown's own ticket.

An ordinary read of that ticket includes all open hands visible to the crown, the three
most recent resolved asks and the full note index. The first note is the description.
The crown can read any note with `read_note`. A full read includes the description,
up to sixteen resolved asks with their details, the tag and column lists and the rules.

Your words in the crown's session are its brief, even on a ticket with no description.
It can file a ticket for work you ask for and start an agent there to do that work.
The board's own work (reading it, answering you, moving, tagging, merging and closing
tickets) is the crown's.
Which requests become tickets is the crown's judgement. When an agent it started delivers, answers what it asked, or raises its
hand, one sentence saying so is sent into the crown's session, and so is a question, where the
crown may answer it; the sentence never carries the question's words. So is the merge of that agent's
worktree branch, whether `m`, the merge train or your own `git merge` made it. So is a turn that
agent finishes with nothing new to merge, such as research written into notes, a review or an
answer in words, once nothing is left pending on its ticket: no words queued for it, no raised
hand, and no merge the merge train is about to make (the crown hears that one at the merge).
Every `start_agent` and `ask_agent` receipt points back to these wake rules. The crown has
nothing to poll. A background monitor it runs makes its session read as busy, and the wake waits
until the monitor ends. When an agent stops on a question, the crown reads the question and its
options on that agent's ticket, and its words for that agent are refused until the question is
answered: by you, in the pane or from Remote Control, or by the crown where the setting above lets
it. A worker the crown started that sits idle with background tasks still takes words, yours and
the crown's, and its card reads `idle ∙ 3 tasks ∙ 2h`. After 30 minutes the crown is told once
(`has been idle with 3 background tasks for 30 min`) and `get_ticket` on that ticket carries the
count. Nothing is merged, parked or ended by time, because the wait may be the work (a long
suite) and the board cannot tell.

The crown may say how long it expects a turn to take when it starts an agent or sends it words
(`expect_secs`). When the turn those words begin runs past that, the agent still working, the
crown is told once (`has run its turn 25 min, past the 20 min it expected`), and `get_ticket`
on that ticket carries `overrun` until the turn ends. Nothing is stopped, parked or moved by the
timer; the crown's next words set the next expectation. A restart of the board keeps an
expectation whose turn has begun only where it finds that same turn still running, by Claude's
prompt id or Codex's turn id, and a wake owed after it says `after a restart`. One it cannot
find goes. On Claude under a Team or Enterprise account or managed settings, a turn's prompt id
reaches the board only with a permission prompt, so turns without a permission prompt are not
found again. With no turn id on that road, a late report that the crown's words went in
(`entered`) can begin their expectation during the next turn. The crown is told once, except
that an abrupt stop of the board between a wake's delivery and its save can repeat that wake
after the restart.

## Integration branches

In **Settings › Behaviour**, set **Merge into** to `main`, `pull requests`, or an existing local
branch such as `staging`. Use **Integration branch** to enter its name; the branch must already
exist in every repository the board uses. New worktrees, the merge train, rebase decisions, and
the card's merged state all use that branch as their target. Shared-checkout tickets keep their
existing behavior. A linked checkout of the integration branch receives merges in place and must
be clean first.

When the batch is ready, choose **Promote to main** in Settings. Mesimon checks every repository
leg first: the target and each repository's default branch must exist, main must be an ancestor of
the integration branch, and every checkout of main must be clean. It then fast-forwards each
repository locally. A refusal explains the dirty or diverged destination. Git has no transaction
across repositories, so an unexpected failure after preflight can leave earlier legs promoted;
the result names those legs. Promotion never pushes to a remote or changes branch protection.
A protected remote main still needs the repository's allowed path for updating it.

Promotion is a local person action; agents and crowns have no promotion tool. Success records the
branch and promoted commits in the activity feed and queues that news for the crown. A refusal
records its reason and queues no promotion wake. Board files are normally excluded from Git; if
you track `.mesimon/board/columns.toml`, selecting a target changes that file too. Commit or stash
tracked settings changes, and include any committed changes to main in the integration branch,
before promotion.

## Pull requests

A board merges its worktree branches one way. **Settings › Behaviour › Merge into** is `main` on
every board by default: the merge train and `m` fast-forward a finished branch into your local
main, and the board never calls a forge. Set it to `pull requests` if your team merges through
them: a branch then lands through its pull request, merged on the forge, and the board reads the forge through
the `gh` or `glab` you are signed in to: `gh` for a github.com remote, `glab` for a GitLab host.
A new worktree starts at your fetched `origin/main` when your local main is behind it, and counts
its commits against it. Tickets on the shared checkout are the same under either setting: their
commits are on main as they are made.

The board's top row names the workflow: `∙ merge train` while the merge train is on (a main board with
the train off says nothing), `∙ pull requests` (`∙ PRs` on a narrow terminal), or `∙ pull requests
offline` while the forge cannot be read, with the reason and the fix on the advisory row. It
brightens for a few seconds whenever its workflow acts: the train merges, asks for a rebase or
holds a merge it was refused, or a read of the forge finds something new on a pull request. `k`
off a column header reaches the top row, `l` steps to the mark (or click it), and Enter opens this
setting.

With the CLI on your PATH and signed in, each ticket's pull requests show on its page under the
branch row and on its card's second line, one glyph and the forge's own number per PR, newest
first. `◯` is open with no pipeline, `◴` (turning once a second) open with its pipeline running,
`◎` open with a manual job waiting for someone to start it, `◉` open and green (your turn: a
review, the merge button), `✗` a failed pipeline, `●` merged, `◆` merged and deployed, `⊘` closed
without merging. A card shows a closed PR only when every PR of its ticket is closed. A merged
PR whose merge commit's pipeline is still running turns `◴`, and one waiting on a manual job
shows `◎`, until the pipeline settles, deployed or not: a PR deployed to staging and waiting on
the production job shows `◎`, and `◆` once that pipeline passes. The forge is read once a
minute, and every 15 seconds while a pipeline runs or waits and for three minutes after news
on a pull request (it opened, its head moved, a review, a conflict, a merge), so its first
pipeline run, a quick review and a quick merge show within seconds. A pull request an agent
opens with `gh pr create` or `glab mr create`, or names on a plain line under a note's
`Summary`, is read within seconds of the command or the write, not on the minute. **Settings ›
Appearance › Pull requests on cards** shows the line always, only as news until you rest on the
card, or never. `ctrl-k` on the ticket opens the PR. `ctrl-h` on a card or a ticket page (or a
click on its PR glyphs) lists every pull request with its pipeline, job, review and deployments,
where the page stops at three; Enter opens the one under the cursor. A terminal that sends
`ctrl-h` for Backspace opens the list on Backspace there.

`x` twice in that list sets the pull request under the cursor aside: one you will merge later, or
never, that the ticket should not wait for. The ticket stops waiting for it at once, so a card the
others had already merged or deployed moves on then, to the right only and never past work its
agent is still doing. A gate, the merge and the crown's news leave it out too. It stays on the
list and the page, marked `set aside`, and if it merges its work counts as landed. DONE still asks
for work of its that has not landed. `x` once takes it back; that moves nothing. Only you can set
one aside, at the keyboard; no agent can, the crown included.

A ticket's pull requests are the ones its work made: a PR whose commits were made in the ticket's
worktree, whose branch is the ticket's own, or that a `gh pr create` run by the ticket's agent
opened, in this repository or another on the same forge, on a worktree or on the checkout. A PR
an agent only mentions is not the ticket's, and neither is one whose head is a commit
the worktree started from or pulled in, such as another ticket's PR merged fast-forward just before
this ticket's worktree was cut. When a board switches to pull requests, the conversations its
tickets held before are read once in the background for PRs their agents opened, and those PRs
appear without news, wakes or moves. Several PRs on one ticket is normal: a
follow-up fix after a merge reads as a new open PR until it lands.

A pull request someone else opened is a ticket's too when its agent reviewed it: a `gh pr
review`, `gh pr comment` or `gh pr checkout` (`glab mr approve`, `note`, `checkout`) run by the
ticket's agent that went through names it, by its address or its number, and so does its
address on a plain line under a `Summary` heading in one of the ticket's notes, which is also
how an agent names a PR it opened on another repository or outside the CLI. A number alone is
read on the ticket's own repository, so an agent reviewing a PR of another repository names it
with `-R` or its address, and a number after a `cd` in the same command names nothing. Such a PR
shows on the card, the page and `ctrl-h` with the words `reviewed here`, its merge, pipeline
and deployments move the ticket where a column waits for them and reach the crown, and it
never holds the ticket's merge, DONE or a pipeline gate: those judge the ticket's own PRs.
**Settings › Behaviour › Reviewed pull requests** (on by default) turns this off, and a ticket's
PRs are then the ones your account opened. A review that only reads the PR, or a commit pushed
to its branch with git alone, names nothing.

A PR merged on the forge reads merged here without a pull, squashed, rebased or not, and the
ticket page says `merged into main (PR #42) as 1a2b3c4`. A commit a reviewer added on the forge
before the merge changes nothing, as long as the PR carried the branch's last commit here; a
commit made here after the merge is work not landed yet. `m` and the merge train never merge a
worktree branch on such a board, PR or not yet: `m` says to open one, or names the PR to merge on
the forge, and the train asks the agent to rebase only when the forge reports a conflict on its
PR, an ask that ends with the push. A PR closed without
merging is your team's decision about that work: to merge it, reopen it on the forge. An open PR
holds DONE the same way: a column with **Needs merged branch** refuses the ticket until
the forge merges it, whoever moves it, and a ticket already there reads unmerged again. A column
can wait for the forge: in a column's settings, **Moves in when** moves a ticket there on its
own when a PR opens, its pipeline passes, every PR is merged, or the merge reached an environment
you name (`deployed to staging`), and **Needs passed pipeline** refuses a ticket whose
pipeline failed, still runs or was never read; a ticket with no pull request passes, as a ticket
with no branch passes the merge rule, unless its agent opened one the forge has not read yet. A
closed pull request has no pipeline to pass. With several environment columns, a deployment
moves the ticket to the right-most column its merge reached and never back: a column left of
the ticket's own never takes it on a deploy, so a later environment's column keeps the ticket
when an earlier one reads deployed afterwards. These column settings and **Settings › Appearance ›
Pull requests on cards** do nothing on a board that merges into main, and their rows say so.
Without `gh` or `glab`, **Settings › Behaviour › Fetch from the remote** alone makes a merged PR
read merged once fetched. A crown hears what the forge says of the
tickets it started or watches, and of a ticket with no agent that carries a pull request (one
the crown opened itself and named under the ticket's Summary), while **Watches tickets** is on:
it is woken when a pipeline fails or passes, a job waits on a
person, the merge reaches an environment, a conflict comes or clears, or a review approves or
asks for changes, and when a later pull request merges on a ticket whose branch already
landed. A pull request first seen already passed, failed, waiting, in conflict or reviewed says
so, and a merge read with its deployment is said first, in the same line. A worker's turn that
pushed or opened a pull request reaches the crown after the board has read the forge for it, up
to 15 seconds later, and its line names the PR it opened. What the crown does then is up to its
brief. The crown is told the board reads the forge and wakes it, in `get_ticket` beside a
ticket's pull requests and in its receipts, so it ends its turn to wait for a pipeline rather
than watching it: a `gh pr checks --watch` or a sleep loop keeps the crown busy, which holds the
merge train and the very wake it waits for.

mesimon reads the forge and never writes to it: no PR is opened, merged or commented on from the
board, and no token is stored; the CLI's own sign-in is the only credential. The activity feed
says when a PR binds, merges or its pipeline fails; `mesimon doctor` names the CLI that reads the
repository and the board's Merge into setting. A repository the CLI cannot read shows on the
board's advisory row, and so does a host with no `gh` or `glab` on your PATH or none signed in,
with the command that fixes it (`gh auth login --hostname github.com`).

## Sleeping idle agents

A column can opt its own tickets in: **Agent behaviour › Sleep after** in the column's
settings sleeps a Claude Code, Codex or agy agent on a ticket in that column after 1, 5, 15 or 60 minutes idle.
It is off by default and works even with the TUI closed; the daemon checks every ten seconds.
Any agent idle at its prompt counts, including one you woke or interrupted that has not
finished a turn since; anything running, waiting on you or with background work stays awake.
A ticket you move into the column whose agent went idle long ago sleeps within seconds. Wake
resumes the same conversation.
If you are attached to the agent's pane and have typed in it within the timer, it stays
awake until you leave or go quiet for that long. On disk this is the column's
`sleep_after_minutes`, any whole number; `0` disables it.

## Your plan's quota

When a quota window for Claude Code, Codex or agy nears its limit, the board says so on the
right of the row above the keys: `claude 5h 86% resets 17:50`. The numbers are the provider's
own. Claude Code shows its numbers in `/usage` and Codex in `/status`. The line stays grey;
it is silent while every window is calm. **Settings › Usage** opens on every window each
provider reports, how old the reading is, and why a provider has none (signed out, an API key
with no plan limits, a CLI too old to say); `r` reads again now. Its **Details** row adds each
window's reset time and a pace row, mesimon's own straight-line guess at where the week ends up,
labelled experimental.

The rest of **Settings › Usage** decides what the line shows: near a limit (the default), every window,
each provider's headline, or nothing. It also picks which windows it may use (the 5-hour
window, the week, per-model weeks such as Fable or Codex-Spark), when it names a reset time,
and whether Claude and Codex are read at all. The agy row shows quota reported by its running sessions.

The board reads only while it is open. For Claude it runs `claude -p` once, asks for the
`/usage` numbers over Claude Code's own SDK protocol, and closes it: no prompt, no tokens, no
saved session, none of your hooks or MCP servers. Claude Code still records the launch in its
own `~/.claude.json`, as it does for every session. A Codex session the board started reports
its quota after every turn; otherwise a short-lived `codex app-server` answers. A Claude
session on Claude Code 2.1.287 or newer reports the 5-hour window and the week at the end of
every turn as well, through mesimon's mod; the per-model weeks still come from the read. A turn ending,
a rate-limit stop and a window resetting each prompt a fresh read, at most once a minute;
with nothing happening, every 15 minutes. One reading serves every board on the machine.
`mesimon doctor`'s `usage` line shows the last one without starting anything.

Each ticket also says what its agents have cost, as mesimon's estimate: the tokens in every
transcript its sessions held (subagents included), at each model's published API price. A plan
subscriber pays none of that; it is what the same work would cost on the API. `$` on the board
switches every card's corner from its age to its cost and back; while the cards show their cost,
the ticket page's facts line shows it too (`∙ $4.20`). **Settings › Appearance › Cost covers**
cycles through all time, today, this week and **this month**. This month is the default
when the machine has no saved period. Only choosing a period saves it. Older versions
could save all time when you changed another setting. That choice stays in effect until
you change it.

This month covers the full local calendar month, ending when the next month begins.
As in the cost chart, each UTC hour counts toward the local date when it began. The day
turns at local midnight (00:30 in a half-hour zone) and the week starts on the day set in
Settings › Week starts on. A card with no costs in that period has a blank corner, and
the ticket page shows that period's figure (`∙ this month $6.00`).
A corner of `$11+` is at least $11 plus usage with no known price; `?` is usage with no known
price and under $1 priced. **Settings › Usage** shows the board's
last 24 hours, 7 days and 30 days, and its **Details** row the costliest tickets (Enter opens one). A Codex ticket is
priced the same way, at OpenAI's standard API rates; a model with no known rate shows `?` on its card and its tokens on
the ticket page. Counting starts with this version: an
older ticket counts what its current sessions' transcripts hold. On Claude Code 2.1.287 or newer,
a session's turns are counted from Claude Code's own report of each turn, and its transcript is
read beside it as a check; `mesimon doctor`'s `costs` line says where the two disagree.

### Cost on a ticket

Press `$` on a ticket to see today's hours. The first line gives the whole ticket's
estimate at API prices. The bottom line gives the selected bar's time and amount.
If any model lacks a price, the bars count **all tokens**. The header tells you how
many were unpriced. A cache read and an output token each count as one token.

Use `h` / `l` or Left / Right to select a slot, including an empty one. Use `k` / `j`
or Up / Down to reach the previous / next window with usage. If today is empty,
press `k` for the last active day. The largest bar is selected when you open an
active window. The scale stays the same as you step between windows.

| Tab cycles through | Each window shows | Enter opens |
|---|---|---|
| Hour | One local day, 00 to 23 | — |
| Day | Every day in a month | The selected day's hours |
| Week | Weeks starting in a quarter | That week's seven days |
| Month | January to December | The selected month's days |

Weeks follow **Week starts on** in Settings. In a week's days, `k` and `j` step
between active weeks and Enter opens a day. Esc returns to the selection you
opened with Enter. Tab cycles around the selected date and clears that return
path. Otherwise Esc closes the chart. `q` and `$` always close it.

The chart holds one reading, including the clock. `*` marks work so far.
Close and reopen to refresh. A skipped clock hour stays blank. A repeated hour
combines both occurrences and the readout says “twice”.

## Light and dark themes

The board has two theme slots, one for a dark terminal and one for a light one.
**Settings › Theme** lists every theme beside a small board drawn in the one under the cursor;
Enter keeps it and the board repaints. It opens saving one theme for both states; Tab switches
the pick to the state you are in, then to the other, so the two slots can hold different themes.
Settings opens on the machine's settings, which every board without its own pick wears; `b`
switches the dialog to this board's, so a theme picked then is this board's alone.

While the two slots hold different themes, the board switches between them as macOS or your
Linux desktop switches between light and dark, while the board is open. It asks the OS,
never the terminal, so if your terminal stays on one profile, pick one theme for both. With
one theme for both, the OS is not asked. `MESIMON_THEME=<name>` pins a theme for a launch
until a pick in the menu lifts the pin. `mesimon doctor`'s `theme` line says which slot the
OS would choose now.

## Keeping the machine awake

**Settings › Behaviour › Keep this machine awake** prevents sleep while an agent works,
including while you are attached to its pane (off by default; waiting on user action or closing
the board releases it). **Settings › Behaviour › Awake on Remote Control** is a separate, global
switch (off by default) held by each paired board's daemon on **AC power** (or a battery-less
desktop) for **15 minutes after interactive Remote Control use** — extended while work runs so
you keep 15 minutes after it finishes, surviving a closed board until expiry, unplugging, or
stopping the daemon. Passive tab refreshes do not extend the window.

While either switch applies to this board, a fixed-width indicator beside the ticket count shows
`☕️` when preventing sleep and dimmed `☾` when enabled but idle (`@` / `z` in ASCII). Reach it
from a column header with Up / `k` then Right / `l`; Enter opens its setting. On macOS the
display and a closed lid without an external display still sleep. Linux uses `systemd-inhibit`
(`idle:sleep`, which may also block explicit suspend depending on desktop policy).
`mesimon doctor` names the available backend and current power source. WSL remains opt-in and
unverified (4-hour cap, no AC check).

`MESIMON_CAFFEINATE=off` disables both switches. `MESIMON_CAFFEINATE=caffeinate` uses a guarded
macOS subprocess; any custom holder must release on stdin EOF (including children).

## Notifications

**Settings › Notifications** chooses which events post a banner and whether a sound plays: banner on or off, whether a finished turn counts as well as a
blocked agent, whether the agent's words are quoted, the two sounds, whether a focused board or
the agent's own pane still speaks, and iTerm2's dock bounce. The master switch is on by default;
the rows under it keep their own defaults.

A finished turn on a ticket the merge train will take is announced once, when the train is done
with it: after the merge and the agent's reply to the merged notice, or when the train cannot take
it (a refused merge, a rebase that did not catch up). On an agent the crown started, a finished
turn, a question or plan the crown answers, and a raised hand go to the crown and not to you;
**Crown's agents** in the same section turns them back on. A permission prompt always
reaches you.

**Settings › Terminal** names and marks the terminal's own tab: the title is `mesimon ∙ <project>`
by default, without the needs-you count; iTerm2 also takes the theme colour, the whole-tab colour
while a ticket needs you, a subtitle and the shin icon. The progress ring is off by default,
because `OSC 9;4` reads as a notification in terminals that do not draw it. A terminal that cannot
do a row ignores it. A `prefs.json` that already holds a value keeps it.

On macOS the banner wears the mesimon mascot. mesimon never installs anything into your
Notifications settings by hand. Where `terminal-notifier` is installed it posts through a signed
private copy under `~/.local/state/mesimon/notifications/`; where it is not, through a small
"Mesimon" applet it builds there once with the system's `osacompile`. A Mac that later
gains terminal-notifier shows a second "Mesimon" under System Settings › Notifications, and the
first banners from a new identity may not show until macOS has asked you to allow them. On Linux
the notifier is `notify-send`, where present.

The **Delivered by** row under the switch chooses who posts the banner. `mesimon` (the default) is
the road above: the mascot, and on a managed Mac each launch of that helper may be audited.
`your terminal` has iTerm2, kitty, WezTerm or Ghostty post it with an escape sequence, signed as
the terminal itself and without the mascot; nothing of mesimon's is launched. In any other
terminal, or inside your own tmux, `your terminal` shows no banner at all rather than falling back
to the helper. Sounds play the same on both, and a banner written by the terminal is not posted
while the board's terminal is handed to an agent pane or an editor.

## Pictures in notes

Pictures can be pasted into a ticket note or new-ticket description with **Ctrl+V**
(**Alt+V** also works, including the Windows Claude Code convention)
while the body is focused. Each appears as `[Image #N]`; save keeps the PNG with the
ticket, and the ticket's links menu (**Ctrl+K** on the board or the ticket page) opens it in
your desktop image viewer.
The ticket's agent can read pictures through `read_attachment`. Clipboard text still
pastes as text. Local macOS, X11, and Wayland desktops are supported (Wayland needs
clipboard data-control support). WSL2 reads pictures from the Windows host clipboard through
`powershell.exe` interop; Windows interop must be enabled. WSL clipboard text also pastes as
text. SSH image paste is not supported.
Pictures are limited to 10 MiB and 25 megapixels each, with 80 MiB of pending
pictures per draft. Discarding a draft discards its new pictures. Shared boards
currently synchronize the note text only: a picture absent on another machine is
reported as unavailable there.

Remote Control takes pictures too: **Picture** in a note's edit sheet, or under a new
ticket's details, picks a photo or a screenshot (a desktop browser also takes a pasted one),
and it appears as `[Image #N]` with a thumbnail. Its long edge is cut to at most 2048 pixels
and the photo's location and other metadata are left out. A screenshot, or anything with clear
parts, goes as a PNG, so small text stays sharp; a camera's photo goes as a JPEG, about a
quarter of the size, and is kept as one. (An older mesimon on the computer is sent PNGs alone.) One
message, note or ticket holds eight pictures. A note or a new ticket with pictures is sent only while your
terminal is online; one without them still waits at the relay as before. The page names a
saved picture and does not show it.

A picture can go with the words you send an agent, too. In the board's ask field
(Shift+Enter on a ticket) **Ctrl+V** reads the clipboard: the field grows into its room and
the picture appears as `[Image #N]` in the words; `Ctrl+S` sends them. On Remote Control the
composer's picture button (or a pasted image) does the same, and the picture is sent before
the words. Either way the picture is kept with the ticket like a note's, and the words reach
the agent naming it as `[Image #N](mesimon-attachment:<id>)`, which the agent reads with
`read_attachment`. A column's ask takes no picture: a picture belongs to one ticket.

## What your agents can see

An agent session mesimon starts gets the scoped board tools shown by `mesimon doctor --mcp`, so it
knows which ticket it is on, can read the ticket's description and notes, write notes of its own,
move its own card, put one of your tags on it, and file a new ticket for work it found outside its
scope (the new card has no session; you decide what happens to it). The tags are yours: an agent
picks from the ones you made in the picker and cannot add, rename, recolour or delete one.
They arrive on the command line, or with mesimon's mod where Claude Code loads one, and are
installed nowhere: no `.mcp.json`, no `~/.claude.json`, no `settings.local.json`, no plugin in
your Claude Code configuration. A session you start yourself never sees them, and your own MCP
servers still load alongside. Through the mod, Claude Code asks no permission before a board tool
runs, in any mode, plan mode included: the board checks the tier and the ticket at every call,
and that check is the whole gate. When mesimon starts or resumes Codex, it preapproves the
tools served by its own MCP server. The board checks the ticket's permissions on each call,
including calls from the crown. A crowned ticket's agent also sees your global and board
`CROWN.md` playbooks in its crown rules; worker agents never see them.

A [helper](#helpers) gets eight of the tools, on every provider: `get_ticket`, `read_note`,
`read_attachment`, `list_board`, `write_note` and `edit_note` for notes of its own, `raise_hand` and
`lower_hand`. It cannot move, tag, retitle or file a ticket. mesimon takes no file or shell tool from
it: what it may do to your files is its provider's permissions, as for any agent.

One tool is about mesimon rather than the board: `help` searches this build's docs and its key,
Settings, column settings and Esc menu tables, so an agent can answer "how do I make new tickets
use a worktree?" from the board as it is. Its answer is sent only when the tool is called; it
reads no ticket and changes nothing. On Claude Code an agent finds it by name, so the sure way is
to say so: "ask mesimon's help tool how to …".

There is no tool, at any tier, to kill a session, delete a ticket, merge a branch, or read a
session, a transcript or a cost. Those commands are refused by the daemon, not merely absent from
the tool list. Starting an agent, choosing the tier a ticket it files or starts runs on, renaming
another ticket and, where you turn it on, archiving one, belong to the ticket wearing
[the crown](#the-crown-one-agent-runs-the-board) alone;
[promise 3](PROMISES.md#3-zero-prompt-injection) says how the crown works.

Claude's `Edit`/`Write`/`NotebookEdit`, Codex's structured `apply_patch`, and agy's structured
file-write tools into `.mesimon/` and mesimon's state directory are refused too — which is why a
note, a markdown file under `.mesimon/`, reaches an agent through a tool and not through `Write`;
the tool stamps who wrote it. Its shell is not: `sed -i` into those paths still works, because
mesimon does not hook shell commands.

`mesimon doctor --mcp` prints all of it — the exact flag, every tool description, the token cost,
and what mesimon deliberately does not send.

## Stopping everything

Closing the board with `q` leaves its agents running. To stop the board's background service, run:

```sh
mesimon stop
```

If agents are running on this board, Mesimon tells you how many are working and asks whether
to park the idle ones. Press Enter to keep the agents running, or type `y` or `yes` to park
eligible agents. Working agents keep running. Parked agents can resume their conversations
when you open Mesimon again.

Scripts keep agents running by default. Use `mesimon stop --park-agents` to request parking
without a prompt. Add `--repo <path>` to select a board from another directory.
`mesimon daemon stop` is an alias. If the background service is already stopped, the command
prints its status and exits successfully.

Inside the board, `x` sleeps one ticket's sessions and `X` sleeps the finished agents in DONE.

## Uninstalling

```sh
mesimon clean             # take mesimon off this project
mesimon uninstall --all   # take mesimon off this computer
```

Both show what goes and what stays, then ask. `--dry-run` shows it and stops there. Run them
from a terminal outside the board, with the board closed.

- **Unfinished work always stays**: a worktree with uncommitted changes, or a branch with commits
  that are not merged. Each is listed with the reason. A branch your forge squash-merged counts
  as unmerged, because its own commits are nowhere else.
- **What mesimon did not make stays too**: an `msmn/` branch of your own, or a file or folder you
  put in one of mesimon's.
- **Your tickets stay**, in the project's `.mesimon/`, and `mesimon` opens the board again. Add
  `--delete-tickets` to delete them too and start from scratch.
- **The program itself is yours to remove.** `mesimon uninstall --all` ends with the one command
  that does it, for Homebrew or the install script.

`mesimon uninstall` without `--all` does what `mesimon clean` does. Both take `--repo <path>` for
a project in another directory.

If Remote Control is on, turn it off on the board first to delete the relay's sealed copy at
once. Otherwise the relay deletes it within 7 days.

## Investigating agent state

`mesimon state explain [session-prefix] --repo <repo>` shows the current state,
confidence, recent inference decisions and board-movement decisions. The
compatibility manifests it ran against are `docs/claude-compatibility.json`,
`docs/codex-compatibility.json` and `docs/agy-compatibility.json`.
