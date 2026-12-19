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
one named in the last column.

| # | Picture | Used in | What it must show | In its place today |
|---|---|---|---|---|
| 1 | Hero clip, about 30 s | README first screen, site hero | A board with five or six tickets. `o`, a title typed, `shift+enter`. The card spins. A second card lights. `enter` opens its ticket page and the waiting request is answered there. Back on the board, the first card moves to REVIEW. `v` shows its diff, then `m` and `m` merge it and the card moves to DONE. Cards on at least two different agents. | `assets/demo.gif`, which stops before the merge. Its caption says what it shows. |
| 2 | Preview picture, still, 1280×640 | GitHub social preview, `site/og.png` | See Social preview above. | `site/og.png` at 1132×590 on the site; nothing on GitHub. |
| 3 | Crown clip, about 15 s | README tour, site crown section, `docs/USING.md` | `ctrl-o` on a ticket. Its agent files two tickets, tags one and starts an agent on another, with the lightning from the crowned card to each card it touches. | `assets/demo/crown.gif`. |
| 4 | Ticket page clip, about 12 s, new file `assets/demo/agent-page.gif` | README tour | `enter` on a card opens the page with the agent's live screen and conversation. `shift+enter`, a line typed and sent. `enter` on the agent steps into its terminal, `ctrl-]` steps out. A real agent. | `assets/demo/agent.gif`, recorded with **Enter on a card** set to **agent**. Its caption says so. When this clip exists, change the README's picture and drop that caption. |
| 5 | Merging still, new file `assets/demo/merge.png` | README tour, under **Merging** | A board in pull request mode: the top row reading `∙ pull requests`, and cards with one open pull request and its running pipeline, one green, one merged. | No picture. The paragraph stands alone. |
| 6 | Cost still, optional | Site, What it does | Cards showing cost in their corners after `$`. | No picture. |
| 7 | Phone, Inbox: re-shoot `assets/demo/remote.png` | README tour, site, Remote Control page | The Inbox with a permission on a card, Deny and Approve once under it, and two working agents below, one of them Codex or agy. | The current `remote.png`, which shows this with Claude Code tickets only. |
| 8 | Phone, conversation: re-shoot `assets/demo/remote-conversation.png` | Remote Control page | A ticket's chat with a raised hand above the composer. | The current `remote-conversation.png`, which predates hands on the phone. |

A new site picture also needs a line in `ci/site.sh`, which copies each picture into the build
and fails on a page that names a file the build does not have.
