# mesimon — releases

[mesimon.dev](https://mesimon.dev)

Prebuilt binaries for **mesimon**, a kanban board in your terminal that runs Claude Code, Codex
and Antigravity CLI (agy) agents, one per ticket, by default each in its own git worktree. This
repository carries releases only. The source, and the full documentation, are at
[amitozalvo/mesimon](https://github.com/amitozalvo/mesimon).

Each agent is the real Claude Code, Codex or Antigravity CLI (agy), in its own terminal: step
into it and you have the same prompt, the same slash commands and the same permission dialogs.

**Beta.** A new release lands most weeks.

## Install

```sh
curl -fsSL https://mesimon.dev/install.sh | sh -s -- --interactive
```

Press Enter to open Mesimon. The installer adds Mesimon to your shell’s PATH when needed.

Or with Homebrew:

```sh
brew install amitozalvo/tap/mesimon
```

Then:

```sh
mesimon doctor            # checks your setup and prints fixes; it changes nothing
cd <a git repo> && mesimon
```

You need macOS on Apple Silicon or Linux (x86_64 or aarch64, WSL2 included), git, and Claude
Code, Codex or agy, signed in. mesimon brings its own tmux on every platform. [Requirements in detail](https://github.com/amitozalvo/mesimon/blob/main/docs/USING.md#requirements).

Re-running the install line is how you update. With Homebrew, `brew upgrade mesimon`.

Releases tagged `unstable-…` are the unstable channel's builds, before they reach stable:
`curl -fsSL https://mesimon.dev/install.sh | sh -s -- --channel unstable`, or Settings › About in
the board. [Release channels](https://github.com/amitozalvo/mesimon/blob/main/docs/USING.md#release-channels).

**Answer your agents from your phone.** Remote Control pairs a phone or another browser to your
board, so a permission, a question or a plan can be answered from wherever you are.
[More on mesimon.dev](https://mesimon.dev/#remote).

## Three promises

1. **A strict write allowlist.** The Mesimon app writes to a short list of paths, every one named, and
   nowhere else: never your shell rc, your git config, your agent configuration or your tmux
   config.
2. **No config mutation.** `mesimon doctor` prints fixes for you to apply; it never applies one
   itself.
3. **Zero prompt injection.** mesimon adds, removes and reorders no token of your conversation.
   The board tools it gives its agents, and a brief you can switch on, are shown in full.

[The promises in full](https://github.com/amitozalvo/mesimon/blob/main/docs/PROMISES.md), with
every path mesimon writes.

## Stopping everything

Agents keep running after the board closes. Inside the board, `x` sleeps one ticket's sessions
and `X` sleeps the finished agents in DONE. To stop every agent in a repo,
[Stopping everything](https://github.com/amitozalvo/mesimon/blob/main/docs/USING.md#stopping-everything)
gives the two commands.

## Feedback

Issues on this repo are read. `mesimon doctor` output is the single most useful thing to include:
it is ASCII-only and redacts your home directory, so it can be pasted.

## License

Apache-2.0.
