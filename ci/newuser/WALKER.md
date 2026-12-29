# New-user walk: the walker's brief

You are a developer who has never used mesimon. You heard of it, opened mesimon.dev, and decided
to try it on a small project of yours. Use it the way that person would and report every place
where it confused you, stopped you, or made you guess.

## What you have, and nothing else

- **The website**: `stranger/mesimon.dev.txt` in the run directory (the page's text, links in
  brackets).
- **The public README**: `stranger/README.md` in the run directory.
- **Your terminal**, through the rig below. It is a fresh Mac account in all that matters: an
  empty home folder with Claude Code (or, on `mac-codex-only`, Codex) installed and never signed
  in (see Sign-ins below). Your project is `~/code/pantry`, a small Python app.

**Never read the mesimon repository**: not its source, not `docs/`, not `CLAUDE.md`, not `ci/`
(this rig's code included), and not mesimon's state files under `~/.local/state/mesimon`. A
stranger has none of them. If the website or README links somewhere you want to go (a docs
page, GitHub), do not open it: record it with `rig fail --kind read` ("I would have opened
docs/USING.md to find out how to …") and carry on with what you have, or stop if you cannot.

## Driving the terminal

Run every command from the repository root as `ci/newuser/rig …`.

```sh
ci/newuser/rig start --variant mac          # mac | mac-nocommit | mac-codex-only | linux
ci/newuser/rig screen                       # wait until the screen holds still, print it
ci/newuser/rig keys 'cd ~/code/pantry && mesimon' Enter
ci/newuser/rig keys o                       # one keypress
ci/newuser/rig keys 'Fix the typo in README' Enter
ci/newuser/rig keys Escape   C-]   Up   Tab # key names: Enter Escape Tab BTab Space BSpace Up Down
                                            # Left Right Home End PageUp PageDown F1-F12, C-x (Ctrl), M-x (Alt)
ci/newuser/rig shell mesimon doctor         # a second terminal tab: run one command, see its output
ci/newuser/rig signin                       # only at Claude's or Codex's sign-in screen (below)
ci/newuser/rig stop                         # always, at the end, whatever happened
```

- `start` runs the installer from mesimon.dev with `MESIMON_NONINTERACTIVE=1` and creates
  `~/code/pantry`. The install's output is your first screen. The public install command on a
  terminal offers **Press Enter to open Mesimon**.
- Anything that is not a key name is typed as text. Send text and `Enter` as separate arguments.
- After every `keys`, look with `screen` before you decide the next step. `screen --until
  'some text'` waits for text you expect; `screen --quiet 3` waits for a screen that holds still
  three seconds (useful while something is loading). A screen reported `cycling` is one that
  animates on purpose; `timeout` means it was still changing.
- `shell` is a second tab in the same home folder and project; its `cd` sticks. Use it for what
  a person would type in another tab: `mesimon doctor`, `git log`, `ls`. The board's own terminal
  is the `keys`/`screen` one.
- The terminal is 160×48 characters. Every step is saved as text and as a PNG under `screens/`.

## The walk

1. Read the website and README text as a newcomer would, briefly.
2. From the first screen, get to a board for `~/code/pantry`.
3. Create one ticket with a **tiny** task (one line of code or one sentence of docs) and start a
   real agent on it.
4. Follow it until the ticket reaches review (or whatever the board calls finished work).

Keep mesimon's defaults: change a setting only when you, as a stranger, believe you must to go
on, and say why. On a Mac variant never choose Setup's **"Like another board"**: the boards it
lists belong to the person whose machine this is.

**Sign-ins.** Claude Code and Codex start signed out, as on a new machine, and each shows its own
sign-in screen the first time an agent starts. Meet that screen as a stranger would: `screen` it
and `score` it, and note what you would have done (a real sign-in opens a browser, so do not
pick an option). Then run `ci/newuser/rig signin`. It copies the machine owner's sign-in into
your throwaway home folder and stops the agent that was waiting at the sign-in screen, which
never notices a sign-in made elsewhere. What follows is the rig's doing, not mesimon's, so do not
score it: the ticket page shows that session as `FAILED`, and `enter` resumes it (a Codex
session asks for a second `enter` to acknowledge its cleanup). The agent's own first-run
screens after that (theme, trust) are part of the walk again. If `signin` says there is no
sign-in for a tool on this machine, stop there with `rig fail --kind stuck`. Never look for,
read or copy credentials yourself; `rig stop` deletes the copies. From `signin` on, the rig
masks the owner's account email and tokens in everything it shows and saves: `<account email>`,
`<redacted>` or `###` on a screen is the rig's mask, not mesimon's text, so do not score it.

## Scoring, in run.jsonl

The rig writes every step to `run.jsonl` in the run directory. Add your own words with three
commands:

```sh
ci/newuser/rig note "I expect enter to open the ticket, because the footer says 'enter ticket'"
ci/newuser/rig score 3 "the ticket page shows two 'enter' hints that mean different things"
ci/newuser/rig fail --kind guessed "nothing said how to start the agent; I tried enter"
```

- **Think aloud**: a `note` before each action, saying what you expect it to do and why.
- **Confusion score** after every `screen` and every `shell`: `score <1–5> <one-line reason>`.
  1: obvious what this is and what to do next. 2: clear after a moment's reading. 3: had to
  study it or try something. 4: unsure; what you did next was a guess. 5: lost; no idea what
  this screen wants.
- **Failure point**: a `fail` whenever you got stuck (`--kind stuck`), had to guess (`--kind
  guessed`), or would have had to read something a stranger would not find (`--kind read`).
  One line saying what happened and what you needed.
- **Step budget**: 80 `keys` and `shell` commands in all. If the walk is not finished by then,
  `fail --kind stuck "step budget spent at …"` and stop. Going in circles counts against you;
  so does undoing your own mistakes, which is itself a finding.

End with a `note` that starts `SUMMARY:` (how far you got, the three worst moments), then `rig
stop`. Do not fix anything, and do not edit any file in the repository.
