# GitHub settings for the launch

Text to apply by hand in the repository's settings. Nothing here is applied by a script, and no
build reads this file. It also lists the pictures the launch copy still needs.

## Description

```text
A kanban board in your terminal that runs Claude Code, Codex and Antigravity CLI agents, one per ticket. By default each agent gets its own git worktree. A card lights when one needs you.
```

It names all three agents and says "by default", because a ticket can also run in a shared
checkout. It is 187 characters; GitHub allows 350.

## Topics

Seventeen. Add `antigravity`, `tmux` and `ai-agents`. Drop `claude-code-orchestration`. Keep the
other fourteen.

```text
claude-code codex antigravity coding-agents ai-agents ai-coding-agents agent-orchestration
multi-agent kanban terminal tui tmux git-worktree rust ratatui developer-tools openai-codex
```

## Social preview

The repository has no preview picture, so a link to it shows GitHub's generic card. Upload one
picture, 1280×640, under Settings › General › Social preview:

- Left two thirds: a real board in the dark theme, five or six cards, one of them lit and one
  wearing the crown.
- Right third: the wordmark, then two lines large enough to read at 600 px wide: "A kanban board
  in your terminal" and "that runs your coding agents". Under them, small: "Claude Code · Codex ·
  Antigravity CLI".

The same picture can replace `site/og.png`. Both site pages declare the current picture's size,
1132×590, in two `og:image` lines each (`site/index.html`, `site/relay/index.html`). Change
those four lines to 1280 and 640 in the commit that replaces the file, and rewrite the
`og:image:alt` text on both pages to describe the new picture.

## Sidebar

- Releases: binaries are published in the separate releases repository, so this repository's
  sidebar reads "No releases published". Either hide the Releases block (the gear beside About)
  or publish release notes here.
- Issues stay on. Private vulnerability reporting stays on: `SECURITY.md` points at it.
- Discussions are off. `CONTRIBUTING.md` asks for issues, so that can stay.

## Pictures the copy still needs

The launch copy was written against the pictures the repository has today, and every current
picture path still works. These are the pictures to record. Until each exists, the copy uses the
one named in the last column. No picture has a caption: each has to read on its own, and its alt
text says only what is on screen.

The hero clip, `assets/demo.gif`, was recorded again on 2026-12-20 on a board with no REVIEW
column: an agent is started from a card, its card lights with a question that is answered on
the card, and the finished card is moved to DONE by hand. It shows no diff and no merge, and
both agents on it are the same kind.

The ticket page clip, `assets/demo/crown-page.gif`, was recorded on 2026-12-20 too: the crown's
own page, with a question under NEEDS YOU, two agents the crown started waking it in turn (the
corner's count, the bolt to the mascot, the crown's short turn), and the question answered by
picking a choice. The crown works in the repository's own checkout, with no branch of its own,
and its workers in worktrees. The README's tour shows it under **The ticket page**, and
`assets/demo/agent.gif` moved to its own item, **The agent's own terminal**.

| # | Picture | Used in | What it must show | In its place today |
|---|---|---|---|---|
| 1 | Preview picture, still, 1280×640 | GitHub social preview, `site/og.png` | See Social preview above. | `site/og.png` at 1132×590 on the site; nothing on GitHub. |
| 2 | Crown clip, about 15 s | README tour, site crown section, `docs/USING.md` | `ctrl-o` on a ticket. Its agent files two tickets, tags one and starts an agent on another, with the lightning from the crowned card to each card it touches. | `assets/demo/crown.gif`. |
| 3 | Agent's own terminal clip, about 12 s, re-shoot `assets/demo/agent.gif` | README tour, `docs/USING.md` | `enter` on a card opens its page, `enter` on the agent's session row steps into its terminal, a line typed and sent, `ctrl-]` steps out. A real agent, and one take with Codex or agy. | The current `agent.gif`: real Claude Code, entered from a card with **Enter on a card** set to **agent**. The paragraph above it names that setting. A new take needs a key file (`assets/demo/README.md`). |
| 4 | Merging still, new file `assets/demo/merge.png` | README tour, under **Merging** | A board in pull request mode: the top row reading `∙ pull requests`, and cards with one open pull request and its running pipeline, one green, one merged. | No picture. The paragraph stands alone. |
| 5 | Cost still, optional | Site, What it does | Cards showing cost in their corners after `$`. | No picture. |
| 6 | Phone, Inbox: re-shoot `assets/demo/remote.png` | README tour, site, Remote Control page | The Inbox with a permission on a card, Deny and Approve once under it, and two working agents below, one of them Codex or agy. | The current `remote.png`, which shows this with Claude Code tickets only. |
| 7 | Phone, conversation: re-shoot `assets/demo/remote-conversation.png` | Remote Control page | A ticket's chat with a raised hand above the composer. | The current `remote-conversation.png`, which predates hands on the phone. |

A new site picture also needs a line in `ci/site.sh`, which copies each picture into the build
and fails on a page that names a file the build does not have.
