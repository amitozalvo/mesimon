# Changelog

Mesimon is in beta. A release that changes a state-file format says so in its
notes, and the old file is preserved.

These notes describe each version at the time of release. They are available
in the Esc menu under `Release notes` and on GitHub.

A heading whose version ends `unstable.N` is an unstable build's. A stable
release's notes cover every unstable build before it, and a stable build's
`Release notes` list stable releases alone.

## v0.1.0-beta.35 — 2027-01-01

### Upgrade

- **Press `U` on a running board** to give existing sessions the new
  Back to Mesimon button and F12 shortcut. Board files now remember
  whether you’ve seen the shared folder introduction. Saved agy sessions
  can track quota prompts across restarts.

### Getting started

- **Open Mesimon straight from the installer.** It offers to start a
  board in the current terminal and adds the install folder to your
  shell’s PATH if needed. Use `--no-interactive` to skip the prompt or
  `--no-modify-path` to leave PATH alone.
- **Start a board without Git or a first commit.** Agents share the
  folder until Mesimon can create worktrees. Setup asks before turning
  your home folder into a board.
- **The tier switcher skips agents you haven’t installed.** If your
  saved agent is missing, choose `Switch and start` to use another.
- **If project setup fails, the agent stays stopped.** On the local
  board, open the ticket to see the output, retry setup in the same
  folder or start with the folder as it is.

### Board and tickets

- **Open a wrapped link from any line.** Ctrl+click or, in supported
  terminals, Cmd+click opens the whole address. Links to archived pages
  and addresses containing parentheses now open the right page too.
- **Press `r` or `R` to rename a ticket.** A dialog opens in the center
  of the screen. Enter saves and Esc cancels. The screen dims behind
  dialogs.
- **Small windows show tickets full screen.** Below 107 columns or 24
  rows, press `s` to choose a hand, session or note.
- **Read a long raised hand to the end.** You can reach every choice
  and copy a whole line of code even when part of it is out of view.
  Moving between hands is faster, and long conversations stop scrolling
  when you stop the wheel.
- **Press `i` to see standing warnings and how to resolve them.** Where
  available, press `r` to check again. The footer clears the setup
  message when the worktree is ready and shows when the selected agent
  needs you.
- **The opening screen, code previews and footer hints are easier to
  read on light backgrounds.** The installer and Terminal.app draw the
  mascot with solid cells and square eyes.

### Sessions and messages

- **Click `← Back to Mesimon` or press F12 to return to the board.**
  Your first session opens without a practice screen. Ctrl+] and Ctrl+5
  still work in terminals that send those keys.
- **Mesimon checks the agent’s input before pressing Enter.** If you
  take over the pane or edit the message, Mesimon holds back the key.
  Check the pane before retrying an unconfirmed send.
- **Press `x` twice to park an agent with waiting messages.** The first
  press shows what you’d discard. Changing tier or plan mode keeps the
  queue through the restart.
- **Sleep no longer marks a session as asleep if Mesimon can’t send
  the stop signal.** If pane cleanup fails later, Mesimon retries and
  keeps the shared checkout reserved until the pane is gone.
- **Sessions on two tmux servers can share a board.** A dead session
  or a duplicate name no longer blocks other sessions or new tickets.
  At startup Mesimon clears dead duplicates so you can reach the live
  session.
- **Mesimon tries to reconnect if a session loses its tmux socket.**
  If it can’t open the session, a dialog explains why and offers a
  retry. On macOS, boards also recover from connection failures that
  could leave the daemon unreachable.
- **agy recovers its status after a restart** if a turn finished or a
  quota prompt appeared during the update. **Claude keeps the second
  question open** when you answer the first of two asked together.

### Remote Control and assistants

- **Tap a raised hand’s title above the message box to open it.**
  Links in a hand stay put on the first tap. Ticket cards share one
  layout on phones, tablets and desktops, with drag and drop on desktop.
- **Large camera photos upload as smaller JPEGs.** Screenshots stay in
  PNG. Update the paired computer for JPEG support and to free upload
  space promptly if a send fails.
- **A connected assistant can send the crown a notice or a question.**
  Only questions need replies. Unanswered questions no longer block
  new messages. A worker’s hand stays quiet while the crown can take it.
- **Phone and assistant pairing codes can stay open together** without
  disconnecting the board. The self-hosting guide explains how to run
  your own relay.

### Stopping and cleanup

- **Quitting with `q` leaves agents running.** The terminal shows how
  to return. Run `mesimon stop` to stop this board’s daemon or add
  `--park-agents` to park eligible idle agents too.
- **Preview cleanup before removing anything.** Run `mesimon clean` or
  `mesimon uninstall` for one project, or `mesimon uninstall --all` for
  all projects. Each asks first. Add `--dry-run` for a preview only.
  Unfinished work stays. Tickets stay unless you add `--delete-tickets`.
  The usage guide covers cleanup and how to find a board’s daemon and
  project key.

## v0.1.0-beta.34.unstable.3 — 2026-12-31

- **The board stays usable when sessions span two tmux servers.** A dead
  session or a duplicate name no longer blocks other sessions or prevents
  you from starting new tickets. At startup, Mesimon removes dead duplicate
  panes so you can still reach the live session.
- **Sleep** no longer marks a session as asleep if Mesimon can’t send
  the stop signal. If pane cleanup fails later, Mesimon retries it and
  keeps the shared checkout reserved.

## v0.1.0-beta.34.unstable.2 — 2026-12-30

### Upgrade

- **Press `U` on a running board to restart with the new version.**
  Existing sessions get the new return button and keyboard shortcut.
  Board files now remember the shared folder introduction, and saved
  agy sessions can track quota prompts across a restart.

### Getting started

- **The installer offers to open Mesimon in the current terminal.** It
  adds the install folder to your shell’s PATH if needed. Use
  `--no-modify-path` to skip that change or `--no-interactive` to skip
  the prompt.
- **Start a board without Git or a first commit.** Agents share the
  folder until Mesimon can create worktrees. Setup asks before starting
  a board in your home folder.
- **The tier switcher skips agents you haven’t installed.** If a saved
  choice is missing, use `Switch and start` to launch an available agent.
- **A failed project setup stops the launch.** Retry in the same folder
  or choose to use it as it is from the local board.

### Sessions and messages

- **Click `← Back to Mesimon` or press F12 to leave a session.** The
  first session opens directly, without a practice screen. Ctrl+] and
  Ctrl+5 still work in terminals that send those keys.
- **Mesimon tries to reconnect when a running session loses its tmux
  socket.** If it can’t open the session, a dialog explains what happened
  and offers a retry. On macOS, boards also recover from connection
  failures that could leave the daemon unreachable.
- **Mesimon checks the agent’s input before pressing Enter.** If you
  take over the pane or change the message, Mesimon holds back the key.
  Check the pane before retrying an unconfirmed send.
- **Press `x` twice to park an agent with waiting messages.** The first
  press shows what you’d discard. Changing tier or plan mode keeps the
  queue through the relaunch.
- **Quitting the board with `q` leaves agents running.** The terminal
  shows how to return. Use `mesimon stop` to stop this board’s daemon.
  Add `--park-agents` to park eligible idle agents too.
- **agy recovers its status after a restart** when a turn finished or
  a quota prompt appeared during the update.
- **Claude’s second question stays open** when you answer the first
  of two questions asked together.

### Board and tickets

- **Press `r` or `R` to rename a ticket in a centered dialog.** The
  screen dims behind dialogs. Enter saves the title and Esc cancels.
- **Small windows open tickets full screen.** Below 107 columns or 24
  rows, press `s` to choose a hand, session or note.
- **Scroll to the end of a long raised hand.** All choices are reachable,
  and copying a wrapped line of code includes the part out of view.
  Scrolling through long conversations stops when you stop the wheel.
- **Press `i` to see standing warnings and what to do next.** Press
  `r` where available to check again after a fix. The footer clears the
  setup message when the worktree is ready and shows when a selected
  agent needs you.
- **The opening screen, code previews and footer hints are easier to
  read on light backgrounds.** The installer and Terminal.app draw the
  mascot with solid cells and square eyes.

### Remote Control and assistants

- **Ticket cards share one layout on phones, tablets and desktops.**
  Desktop drag and drop still works. Tap the hand’s title above the
  message box to open it. Links inside a hand stay put on the first tap.
- **Camera photos upload as smaller JPEGs.** Screenshots stay in PNG.
  Update the paired computer for JPEG support and to reclaim upload
  space when a send fails.
- **A connected assistant can send a notice or ask a question.** Only
  questions need replies. Unanswered questions no longer block new
  messages. A worker’s hand stays quiet while the crown can take it.
- **Phone and assistant pairing codes can stay open together** without
  disconnecting the board. The self-hosting guide covers running a relay
  of your own.

### Cleanup

- **Preview cleanup with `mesimon clean` or `mesimon uninstall`.**
  Add `--all` to uninstall across projects or `--dry-run` to preview
  only. Unfinished work stays. Tickets stay unless you add
  `--delete-tickets`.

## v0.1.0-beta.34.unstable.1 — 2026-12-28

### Added

- **Preview cleanup before removing anything.** Run `mesimon clean` or
  `mesimon uninstall` for one project, or `mesimon uninstall --all` for
  every project on this computer. Each shows what goes and asks first.
  Use `--dry-run` for the preview alone. Unfinished work stays, and
  tickets stay unless you add `--delete-tickets`. The usage guide now
  covers cleanup and gives the correct command for finding a board’s
  daemon and project key.
- **Start in a folder without Git or a first commit.** Agents share the
  folder until Mesimon can create worktrees. Setup asks before turning
  your home folder into a board.

### Changed

- **Move between raised hands faster on long tickets.** Scrolling views
  now draw queued steps together, so a long transcript stops scrolling
  when you stop moving the wheel.
- **Tap a raised hand in Remote Control chat.** A highlighted button
  above the message box shows the hand’s title and opens the request.
- **Send smaller camera photos and keep screenshots sharp.** Remote
  Control uses JPEG for large photos and keeps screenshots in PNG.
  Update the paired computer to use JPEG and to free upload space
  promptly when a send fails, even after the pictures have arrived.

### Fixed

- Keeping a phone pairing code and an assistant pairing code open at
  the same time no longer disconnects the board from the relay.

## v0.1.0-beta.34 — 2026-12-27

### Upgrade

- **Update each paired computer to use helpers from your phone.** Press
  `U` on the board to restart Mesimon. Existing boards and pairings work
  as they are. Saved sessions can now mark an unsent brief as the crown’s.

### Added

- **Pick a helper on a ticket in Remote Control.** Read its chat, send
  or queue a message, wake it, and answer its questions, plans, permission
  requests and raised hands. Each helper keeps its own drafts and pictures.
  You can leave a message while your computer is away.
- **Tap a helper’s alert to open its conversation.** Reading one agent’s
  chat still lets you hear from the others on the ticket.
- **Review the crown’s setup proposal in chat.** On your phone, see what
  would change, add a note, and approve or reject the proposal there.

### Changed

- **Swipe between Board columns and ticket tabs.** Drag from the left
  edge to close a ticket. Inbox, Board and Find share a card layout.
  Tap the round `+` to create a ticket and look under Find for Sent.
- **Pair while Remote Control loads.** If your phone goes offline, the
  connection indicator says so once.
- **Retry a failed message in place.** Tap `Not sent · Try again` to
  resend it with its pictures. If you see `Can’t tell if it arrived`,
  check the conversation before sending another copy.
- **Cards show the newest hand waiting for you.** On your phone, move
  through open hands beside the mascot. The message box stays clear,
  `Steer` hides while the agent is idle, and an empty ticket offers
  `Start on the title`.

### Fixed

- **Enter skips settled hands with nothing more to show.**
- **Claude Code returns to working** when it continues a turn after a
  network error.
- **agy has more time to start its board tools.** The crown hears when
  an agent misses its first prompt, and `unsent` clears when the agent
  takes a new one.

## v0.1.0-beta.33 — 2026-12-26

### Upgrade

- **Update your computer for phone notifications.** Press `U` on the
  board to restart with the new version. Existing boards and pairings
  still work. Notifications are off until you turn them on.

### Added

- **Get a phone alert when a board needs you**, even with Remote Control
  closed. In `Settings › Notifications`, turn on `Notify this phone` and
  choose your boards. On iPhone or iPad, add the page to your Home Screen
  first and pair from there. Tap a notification to open the ticket.
- **Choose what reaches your lock screen.** Turn on `Finished turns too`
  to hear when an agent finishes, or `Hide details` to keep board names,
  ticket titles and hand reasons private. Your computer encrypts alerts
  before sending them. Use `Send a test` to check delivery. If setup
  fails, the board says where it failed and offers `Try again`.
- **The crown can decline a permission request** from an agent it started
  and tell the agent how to continue. Only you can grant permission.

### Changed

- **Remote Control reconnects faster** when you return to your phone.
  The board stays in place while the connection recovers. Buttons show
  when they’re briefly unavailable after something moves under your tap.
- **The ticket page shows why a message is waiting.** When there’s room,
  the top bar names the ticket ahead of it. If only a helper holds up a
  plan or command, the card says `queued ∙ after helper`.
- **Find related tickets from the board.** In `Ctrl+J`, pointing to a
  summary row highlights the visible card it names. Hover over a ticket
  ID in an open hand to preview it. `Ctrl+K` still opens links without
  the extra `↗` mark on cards.
- **Cost estimates include Opus 5.6 and Sonnet 5.6.** Mesimon no longer
  applies an older model’s price to an unknown Claude version.

### Fixed

- **An idle agent gets your queued message while its helpers work.**
  Plans, commands and changes of model still wait for the checkout.
- **Agents keep using the board tools a running daemon supports** when
  you install a newer version. You decide when to restart the daemon.
- **Phone messages stay with the session you wrote to.** If the agent
  changes, you can review the draft. A reply to a question or permission
  request is checked against the prompt you saw.
- **The controls under the phone’s message box fit on one row**, even
  with the keyboard open. Inbox rows line up with the ones that need you.
- **Typing and moving through a long crown conversation are faster.**
  Running pipelines keep animating even when no agent spinner is moving.
- **Claude Code’s new folder and repository trust questions appear on
  the board.** Press `w` to answer. Your first prompt waits through setup.
  On Team and Enterprise accounts, a raised hand can now show delivery
  as soon as Claude Code queues your answer during a turn.
- **Restarting Mesimon preserves parked and recently woken agy sessions**
  that could previously appear to have crashed.

## v0.1.0-beta.32 — 2026-12-24

### Upgrade

- **No state-file format changes.** Existing boards open as they are.
- **A board whose crown was removed before this update shows the new
  `Add a crown` card.** Press `d` twice on it to delete it.

### Added

- **Add a crown from the board.** Boards that haven’t had a crown show an
  `Add a crown` card. Select it and press `Enter` to create a crowned
  ticket named `Crown`. Press `d` twice to delete the card from every
  board on this computer. It isn’t shown in table view or when space is
  short.
- **Press `Ctrl+O` with no ticket selected to create a crown.** This
  works in an empty column when the board has no crown, including after
  you delete the card.
- **A new crown’s page suggests what to ask.** `START HERE` explains what
  a crown does and offers three example prompts. Choose one with the up
  and down arrows or a click and edit it. Nothing is sent until you press
  `Enter`.
- **A new crown can introduce itself.** Press `Enter` on `+ agent session`
  without writing a prompt. The agent says what it can do and asks what
  you want. This applies while the ticket is still named `Crown` and has
  no notes.

### Changed

- **Starting an agent from the ticket page keeps you on the page.** Press
  `Enter` on `+ agent session` to start it, then `Enter` on its row to
  open the session. Starting an agent from the board still opens it.
- **The ticket page shows when a new agent is waiting for its first
  prompt.** It reads `title typed, unsent` while the title sits in the
  agent’s prompt box, or `nothing sent yet`.
- **Cards distinguish three outcomes for prompts you send.**
  `sent ∙ after its turn` means Claude Code holds the prompt until the
  current turn ends. `prompt unconfirmed` means it was sent but nothing
  confirms the agent took it. `prompt not sent` means it never went in,
  and is the only one marked as needing you. Previously, a prompt that
  had been sent could still read `queued ∙ sending`.

### Fixed

- **Answers to raised hands reach a Claude agent while it’s working.**
  They previously waited for the agent to become idle, which could take
  a long time on a busy crown. Several answers arrive one after another
  in the order you gave them. Codex and agy agents still receive answers
  when their turn ends.
- **The crown’s count of waiting messages includes answers still on
  their way to an agent.** It could previously read zero while answers
  were waiting.
- **Messages to a linked board report what happened when that board is
  slow.** The crown could previously see an unknown result for a message
  that had arrived. If the other board hasn’t taken the message in time,
  it is withdrawn and the crown can send it again. Both boards need this
  version.
- **agy agents in the shared checkout follow your saved “always allow”
  rules.** Previously only agents in worktrees did when they had
  mesimon’s board tools.

### Known limitation

- **On a Claude Team or Enterprise account, an answer given while the
  agent is working can read `delivery unknown` after it arrives.** Check
  the agent’s session before resending. The next answer waits up to 30
  seconds.

## v0.1.0-beta.31 — 2026-12-24

### Upgrade

- **Existing boards open without a manual migration.** Mesimon preserves
  older files. Earlier builds skip files with a newer schema and leave
  them untouched.
- **Helpers use new file formats.** Definitions use `columns.toml` schema
  13, notes and raised hands use `ticket.toml` schema 10 and queued
  requests use `queue.json` schema 9. When tracking helpers,
  `sessions.json`, `crown.json` and `team.json` use schema 5.
- **A ticket with an unconfirmed assistant answer uses `ticket.toml`
  schema 11.** Older builds skip that ticket while the answer is pending.
  New files for assistant connections, assistant activity and merge
  recovery start at schema 1.

### Remote Control and assistants

- **Remote Control guides you through setup one step at a time.** Choose
  **Set up your phone** or **Connect an assistant** to turn it on for
  this board. The phone’s QR code now fits an 80 × 24 terminal.
- **Connect an AI assistant you already chat with.** Add
  `https://remote.mesimon.dev/mcp` as a connector and sign in with the
  board’s code. On the board, type or paste the three five-letter words
  from your chat and press `Enter`.
- **Give the same assistant access to another board on this Mac.** Choose
  it under **Connect an assistant** and press `Enter` once. Each board
  has its own permissions and **Disconnect**.
- **A connected assistant can read cards and file tickets in its name.**
  New connections also let it read notes, descriptions and agents’ latest
  lines by default. You can turn this off. Existing connections keep
  their settings.
- **Four permissions are off by default.** You can let the assistant
  keep an offline copy, start up to three agents at once, exchange
  messages with the crown or answer the crown’s hands on your behalf.
- **Your own answer takes priority over a waiting assistant answer.**
  The crown sees which assistant answered. The assistant can’t see
  pictures on a hand, answer other agents’ hands or approve board setup
  proposals.
- **Assistant connections lack end-to-end encryption.** The Remote
  Control service can read requests and replies while handling them,
  and the assistant’s maker receives them. Your phone’s separate
  connection stays end-to-end encrypted.
- **Approve long agy commands from your phone.** The card handles wrapped,
  shortened and multi-line commands and tells you when a command runs
  outside agy’s sandbox.
- **Chat stays in place while you answer a hand.** Wide screens show
  the hand’s details, and dragging with a mouse selects text in chats
  and notes. Messages waiting to send wrap inside their bubbles.
- **The crown stays in your phone’s Inbox** after an hour of inactivity.
- **Pictures survive a failed note save on your phone.** Tap **Edit**
  to get the pictures and text back.

### Helpers and agents

- **Run helpers alongside a ticket’s agent.** Define a name and prompt
  in **Settings › Agents › Helpers**. On the ticket page, select the
  helper’s `+` row, choose a tier with `Ctrl+R` and press `Enter` to start
  or `Shift+Enter` to add instructions. No helpers come preconfigured.
- **Helpers share the ticket folder and keep separate conversations.**
  Each uses its provider’s file permissions, edits only its own notes
  and can’t move the ticket. Its checklists and pull requests stay off
  the card. The card names helpers working or needing attention.
- **Answer a helper’s questions in your phone’s Inbox.** Send other
  messages to the helper from the computer. The crown can propose
  helpers for your approval, start them and ask them for work. Messages
  from the crown to helpers you started wait for you to send them.
- **Helper replies, retries and notes stay with the right agent.** After
  a restart the crown learns when a Codex helper finished. A helper’s
  open agy menu now explains why its message field is unavailable.
- **Press `x` on the board to put the agent and helpers to sleep.** Waking
  the ticket wakes its own agent alone. Put helpers to sleep before
  archiving or snoozing.
- **See why an agent crashed.** The ticket page shows its exit status or
  signal and how many agents exited with it. The crown hears about idle
  worker crashes and gets one report after a restart, including workers
  that had background tasks running.
- **Resume a crashed agent with `Enter` on its row.** The ticket page no
  longer offers dismissal. Duplicate the ticket to start fresh.
- **agy reviews can resume when you wake an agent.** Mesimon recovers a review
  when it can identify the request. If a review still blocks a session
  the crown started, the crown can use `/clear` when no request is
  available.
- **agy error reports now distinguish server errors, invalid requests
  and missing models.**
- **Start agents on imported tickets yourself.** The crown can no longer
  start or wake them.

### Tickets and checklists

- **Track other tickets in a Summary checklist.** Write a ticket key
  alone after a checkbox, as in `- [ ] T-42`. The board and phone show
  its title and tick the box when it’s archived or in a column with
  **Needs merged branch**. If no column requires a merge, the last
  column counts. Reopening the ticket reopens its box.
- **Open a linked ticket with `Ctrl+J` then `Enter` on its row.** Add
  words after a key to keep that checkbox manual.
- **Move a ticket when its last Summary box is ticked.** Set **Last box
  ticked** in the column settings (`on_ticked`). New kanban boards move
  these tickets from REVIEW to DONE. Existing boards keep their rules.
  The last box must be ticked in that column. Active agents and raised
  hands delay the move. Open pull requests and unmerged branches still
  follow the merge rules.
- **The crowned ticket stays in the column you choose.** Automatic moves
  resume when you remove the crown.
- **Choose what to copy when duplicating a ticket.** Press `y` on a card
  or table row and edit the title. **Notes** copies the description,
  notes and saved attachments by default. Check **Worktree** to copy
  committed work onto independent branches. The agent and uncommitted
  changes stay on the original.
- **Delete, archive or snooze tickets from the board.** On the ticket
  page, press `d` on a note to see its name and `d` again to delete it.
  Changing selection cancels a pending confirmation.
- **Ticket terminals stay private.** Press `x` on the `!` terminal’s row
  after its jobs finish to close it before archiving, snoozing or
  deleting the ticket. `Shift+Enter` copies output into an agent draft.
  Shell sharing with the crown and `MESIMON_TICKET_SHELLS` are gone.
  Opening a board terminal leaves ticket terminals running.

### Reading, writing and raised hands

- **`Tab` switches instantly between the ticket page and full screen,**
  even in long conversations. Use `h` and `l` or the left and right
  arrows to jump between your messages, and up and down to move between
  waiting hands. Open a hand with `Enter` then press `Tab` to expand it.
- **Lower a hand marked `delivery unknown` without resending.** Choose
  **Lower the hand** on the computer. The asking agent can also withdraw
  it. The phone’s recovery options are unchanged.
- **`Ctrl+G` opens your editor on a selected note or in the note reader.**
  It also works for answers, questions back and notes on a raised hand.
  Notes save when you leave the editor. Answers wait for `Enter`.
- **Saving warns you if someone changed the note.** Your draft stays
  open. Press `Ctrl+S` again to overwrite the newer version. A note
  you’re writing on a hand also survives the hand closing.
- **Long prompts wrap to six rows** on the ticket page. Written answers
  and questions back wrap to five. Hands display Markdown tables, links
  and emphasis, and setup proposals show long values in full.
- **Codex plans stay whole up to 32 KB.** Longer plans from Codex or
  Claude Code now say when they’ve been cut.
- **The ticket page shows one cost figure for the selected period.**
  The board title flags a temporary switch to all-time costs.
- **Long lists keep the selection in view.** This includes tiers, boards,
  the ticket terminal and the offer to start an agent.
- **Hebrew text stays inside its card in iTerm2.**
- **A space before a shell command’s `!` no longer hides the red `!`.**
- **Prompts can quote Git conflict markers.** Mesimon preserves quoted
  examples and detects unresolved conflicts inside `columns.toml` prompts.

### Merges and deployments

- **Keep using the board while a branch merges.** Mesimon finishes
  recording interrupted merges on restart. When closing a Claude Code
  session that uses the mod, it waits up to ten seconds for confirmation
  that the merge notice arrived.
- **Set a pull request aside with `Ctrl+H`.** Select it and press `x`
  twice. The ticket can move on once its remaining pull requests merge
  or deploy. Press `x` again to restore it.
- **See why a merged ticket is still waiting.** The ticket page names
  the outstanding pipeline or deployment. Deployment columns skip
  repositories without that environment.
- **The crown watches until the last pull request closes.** It hears
  about each merge once, subsequent deployments and failed pipelines,
  including a retried job that fails again.

## v0.1.0-beta.30.unstable.2 — 2026-12-23

### Upgrade

- **Existing boards open as they are.** No state-file format changed
  its version since `v0.1.0-beta.30.unstable.1`.

### Added

- **Connect an AI assistant you already chat with to your board.** Open
  **Remote Control › Connect an assistant** and make a pairing code. Add
  `https://remote.mesimon.dev/mcp` as a connector in your assistant,
  sign in with the code, then type the three words it shows you on the
  board. It can read cards and file tickets, and each ticket it files
  carries its name. Four switches start off: reading notes, keeping an
  offline copy, starting agents and sending words to the crown.
  **Disconnect** revokes access.
- **An assistant’s connection is not end-to-end encrypted.** The Remote
  Control service can read its requests and replies while it handles
  them, and the assistant’s maker receives them. Your phone’s connection
  is separate and stays end-to-end encrypted.
- **Set a pull request aside when a ticket shouldn’t wait for it.** Press
  `Ctrl+H` on the ticket, select the pull request and press `x` twice.
  The card moves on if the other pull requests have already merged or
  deployed. Press `x` again to take it back.
- **`Ctrl+G` opens your own editor in more places.** Use it on a selected
  note, in the note reader, and while writing an answer, a question back
  or a note on a raised hand. Notes save when you leave the editor.
  Answers wait for `Enter`.
- **See why an agent crashed.** The ticket page shows its exit status or
  signal and how many agents exited with it. The crown now also hears
  when one of its idle workers crashes.
- **See what a merged ticket is waiting for.** If it hasn’t moved to a
  deployment column, the ticket page names the cause, such as a pipeline
  still running or an environment no repository has.

### Changed

- **Merging no longer freezes the board.** You can keep working on other
  tickets while a branch merges. If mesimon is killed partway, it
  finishes recording the merge the next time it starts.
- **Saving a note warns you if it changed while you were editing.** Your
  draft stays open. Press `Ctrl+S` again to save over the newer version.
- **Long prompts wrap on the ticket page.** The message field grows to
  six rows. Written answers and questions back wrap to five.
- **Raised hands show tables, links and emphasis** instead of their
  Markdown marks.
- **Deployment columns skip repositories without that environment.** A
  ticket with pull requests in several repositories no longer gets stuck
  because one of them never deploys there.
- **The crown keeps watching until a ticket’s last pull request closes.**
  It hears about each merge, then about later deployments and failed
  pipelines, including a retried job that fails again.
- **The crown can’t start or wake agents on imported tickets.** Start
  the agent yourself.

### Fixed

- **Approve long agy commands from your phone.** Wrapped, shortened and
  multi-line commands no longer need the terminal. The card says when a
  command runs outside agy’s sandbox.
- **Hebrew text stays on its own card in iTerm2.** It could swap places
  with text on the next card.
- **Select text with a mouse in Remote Control.** Dragging over the
  conversation or a note no longer switches panes. On wide screens, an
  open hand now shows its details too.
- **Your phone’s chat stays still while you answer a raised hand.** New
  messages no longer scroll the choices away.
- **The crown stays in your phone’s Inbox** after an hour without activity.
- **Pictures survive a note that didn’t save on your phone.** Tap **Edit**
  to get them back with the text.
- **Messages waiting to be sent wrap inside their bubble** in Remote Control.
- **Long Codex plans are kept whole up to 32 KB.** A longer plan from
  Codex or Claude Code now says it was cut.
- **Board setup proposals show long values in full** before you approve them.
- **The ticket page scrolls to the selected row** when it’s the terminal
  or the offer to start an agent.
- **A shell command typed with a space before `!` shows the red `!`.**

## v0.1.0-beta.30.unstable.1 — 2026-12-22

### Upgrade

- **Existing boards open in this release.** Mesimon preserves older
  files and uses the new formats only where needed. Earlier builds
  leave files with newer schemas untouched.
- **Helpers use new state-file formats.** Definitions use `columns.toml`
  schema 13, notes and raised hands use `ticket.toml` schema 10 and
  queued requests use `queue.json` schema 9. The files `sessions.json`,
  `crown.json` and `team.json` use schema 5 when they need to track
  helpers or their raised hands.

### Added

- **Run helpers alongside a ticket’s agent.** Give each helper a name
  and a prompt in **Settings › Agents › Helpers**. On the ticket page,
  select its `+` row, choose a tier with `Ctrl+R` and press `Enter` to
  start or `Shift+Enter` to add instructions. No helpers come preconfigured.
- **Each helper has its own conversation, notes and questions.** Helpers
  work in the ticket’s folder with their provider’s file permissions.
  They can edit only their own notes and can’t move the ticket. Their
  checklists and pull requests stay off the card. The card names busy
  helpers and those needing attention. Answer questions in your phone’s
  Inbox or message the helper from the computer.
- **The crown can propose helpers, start them and ask them for work.**
  You approve changes to helper definitions. If you started a helper,
  the crown’s messages to it wait for you to send them.
- **A Summary checklist can track other tickets.** Put another ticket’s
  key by itself after a checkbox. The board and phone show its title and
  tick the box while the ticket is archived or in a column with
  **Needs merged branch**. If no column requires a merge, the last column
  counts. The box reopens with the ticket. Add words after the key to
  keep the box manual. Press `Ctrl+J` and then `Enter` on a linked row
  to open the ticket.
- **Press `Tab` on a ticket page to read the conversation full screen.**
  Use `h` and `l` or the left and right arrows to jump between your
  messages. The up and down arrows move between waiting hands. To see
  one hand full screen, open it with `Enter` first, then press `Tab`.
- **Choose what to copy when duplicating a ticket.** Press `y` on a card
  or table row, edit the title and press `Enter`. **Notes** copies the
  description, notes and saved attachments by default. Check **Worktree** to
  keep local commits on independent branches. Uncommitted changes and
  the agent stay on the original.

### Changed

- **A crashed agent stays available to resume.** Press `Enter` on its
  row to resume, or duplicate the ticket to start fresh. You can no
  longer dismiss the agent from the ticket page.
- **On the board, `x` puts the ticket’s agent and helpers to sleep.**
  Waking the ticket wakes its own agent alone. Put helpers to sleep
  before archiving or snoozing the ticket.
- **The ticket’s `!` terminal stays private.** Press `x` on its row to
  close it once its jobs finish. Close it before archiving, snoozing or
  deleting the ticket. Press `Shift+Enter` to put its output in a draft
  for the agent. Shell sharing with the crown and the
  `MESIMON_TICKET_SHELLS` setting are gone.
- **Delete, archive or snooze a ticket from the board.** On the ticket
  page, select a note and press `d` to see its name. Press `d` again to
  delete that note. Any other key cancels.
- **The crowned ticket stays in the column you choose.** Automatic
  moves resume when you remove the crown.
- **The ticket page shows one cost figure for the selected period.**
  The board title drops the period label unless it needs to flag a
  temporary switch to all-time costs.
- **Long lists of tiers and boards now scroll** to keep the selected
  entry and its details in view.

### Fixed

- **The crown learns which workers exited between turns.** After a
  restart it gets one report, including who had background tasks running.
- **Opening a terminal on the board leaves ticket terminals running.**
- **Changing your selection cancels a pending confirmation.** A second
  keypress can no longer confirm an action on a different item.
- **Prompts can quote Git conflict markers.** Mesimon preserves quoted
  examples when saving a prompt and detects unresolved conflicts inside
  prompts in `columns.toml`.

## v0.1.0-beta.30 — 2026-12-21

### Added

- **Update mesimon from your phone.** In Remote Control, open
  **Settings › About** to restart the board on a newer version already
  on your computer or install an available update and restart. If you
  installed with Homebrew, update through Homebrew.
- **Review Codex trust requests from the board.** When you see
  **trust folder and hooks**, press `w` to trust the folder and **all**
  listed hooks, including those from other sources. Open the agent’s
  terminal to inspect the list before deciding.
- **`mesimon doctor` ends with a summary of failures and warnings.**
  It also tells you when it found an agent but hasn’t checked sign-in.

### Changed

- **A card shows how far a pull request has made it.** Once it merges,
  **merged** replaces **approved**. After deployment you see the
  environment, such as **in production**. The ticket page still shows
  the review and all environments.
- **On your phone, each raised hand has its own card.** Answer it and
  it folds into a single row. Tap **Clarify…** to start typing right away.
  Tags now show their colours wherever the text stays readable.
- **Remote Control shows one thin activity bar on phones and wide screens.**
  You can read the agent’s own words as it works. When the message field
  clears, **Send** becomes **Stop**, even while a picture is uploading.
- **On the ticket page, a renewed hand moves to the bottom of NEEDS YOU.**
  Press `X` to dismiss a decided proposal. For other hands, open the hand
  to see your options.
- **The board shows the start keys on first use.** If Claude Code is
  missing and you haven’t picked a default, new tickets start with an
  installed agent when one is available.
- **The opening animation plays in English** unless your Mac’s clock
  is set to Israel’s time zone, when it plays in Hebrew.
- **The README and mesimon.dev now lead with highlights** and new clips
  of the board in use.

### Fixed

- **Shift+Enter recovers without a restart** if the terminal answers
  mesimon’s startup check late, for example after a reboot or an update.
- **Remote Control stays connected** when the board takes a while to
  reply. The connection could previously drop every minute. Pictures
  you picked also survive a brief disconnect.
- **Inbox guards against accidental taps** when a new card appears or
  a button moves under your finger.
- **A Claude Code crown stays in one conversation.** The board turns
  off Claude Code’s background sessions for its agents.
- **The crown hears when a worker finishes** after raising a hand and
  continuing to work. If a restart drops an unsent request, the crown
  learns which one was lost.
- **Cards only show an auto-merge hold where the merge train can act.**
  You no longer see **auto-merge off** when the train itself is off.

## v0.1.0-beta.29 — 2026-12-19

### Added

- **Press `$` on a ticket page to see its cost over time.** The chart opens
  on today’s hours. Use `Tab` to cycle through hours, days, weeks and months,
  the arrow keys to move and `Enter` to look inside a period.
- **Choose the cost period shown on cards and ticket pages.** Open
  **Settings › Appearance › Cost covers** and choose today, this week,
  this month or all time. This month is the default unless you’ve already
  saved a choice.
- **You can ask the crown about a setup proposal before deciding.** Press
  `Shift+Enter` on the open proposal or tap **Clarify…** on your phone.
  You can still read it while you wait for the crown to respond.
- **Mesophon shows the version you’re using** in **Settings › About**.
  When an update is available, tap **Load the new version** when you’re
  ready to reload.

### Changed

- **Settings › Crown › Mode is gone.** If you reserved crown actions for
  yourself, your crown stays on and may already be acting when you see the
  upgrade notice. It can send messages, receive messages from linked boards,
  answer its workers’ questions, accept plans and merge eligible branches.
  Press `Ctrl+O` on its ticket to take the crown off.
- **On a raised hand, `Enter` opens it in place and `Tab` fills the screen.**
  You can read the details and copy a command without the rest of the page.
  Press `Tab` again to return with your draft intact.
- **Notes on answers now fit 2,048 bytes.** Press `n` on a choice to add a
  note. Your phone shows a count as you approach the limit.
- **The ticket page’s ask field stays yours.** Messages waiting to go from
  the crown or a linked board appear as a count in the corner.
- **The crown’s card and ticket page no longer list merge requests.**
  Press `Ctrl+H` to see them.
- **On your phone, raised hands scroll with the conversation.** Tap
  **Jump to latest** to return to the newest message. **Stop** sits beside
  the current step and elapsed time, even when you have a draft.
- **Tap the board name on your phone to switch boards** or the connection
  status to open Settings. Tap a ticket’s title to reach **Details**.

### Fixed

- `]` on a raised hand, open or not, jumps to the bottom of the transcript.
- **You can answer an earlier hand after the crown clears its conversation.**
  If the agent is gone, press `X` on the folded hand or tap **Lower** on
  your phone to close it.
- **A note on Approve stays with Approve** if you switch to Reject, and
  vice versa. A partially applied proposal stays available for review
  even if you take the crown off.
- **Phone Chat keeps your place while you read.** New messages leave an
  open answer where it is. When you type, the answer stays above the keyboard.
- **A phone tap no longer triggers a different button that moves under
  your finger.** Chat also guards against double taps on **Send** and **Stop**.
- **Send clears the phone’s message field immediately.** You can start
  typing the next message while a picture uploads.
- **Pairing on a phone keeps Connect above the keyboard** and shows
  connection progress.

## v0.1.0-beta.28 — 2026-12-12

### Added

- **You can approve or reject a crown’s setup proposal from your phone.**
  Open the proposal in Mesophon and add an optional note with either answer.
  While the hand is open, **Undo settings** restores settings you haven’t
  edited since approval. Merges and ticket moves stand.
- **The ticket page’s ask field suggests commands and tickets.** Start with
  `/` for the agent’s commands or type `T-` for active tickets. While the
  ticket list is open, `Enter` inserts the selected key without sending.
- **Worktree cards show a count after three rounds of changes or two
  reopens.** You can see the count on the board and in Mesophon.
- **You can turn off the agent screen background.** Choose **None** in
  Settings › Appearance › Agent screen to use the page’s background.
- **You can replay the opening animation.** Run `MESIMON_ANIMATE=1 mesimon`
  to play it on that launch.

### Changed

- **Setup proposals now get one decision for all changes.** The board and
  phone show one line per change and explain what the board will do on its
  own. If a setting has changed since review, approval stops.
- **Raised hands open with a shorter, formatted preview.** On the ticket
  page, press `Tab` to read the full explanation.
- **A crown can wake a parked agent you started.** The agent keeps its
  tier and reports to the crown once it launches. If you wake it or send
  it a message while that launch is pending, it stays yours.
- **Workers can see elapsed time and the crown’s estimate for a turn.**
  Their ticket brief shows the five newest notes by default. Older notes
  remain available on request.
- **The starter crown instructions explain when to split work and when to
  wait for review.** Your existing `CROWN.md` stays unchanged.

### Fixed

- **Closed hands from earlier conversations no longer cover the chat on
  your phone.** Only hands still waiting for you appear above the chat.
- **Long paths and chosen answers stay inside the card on your phone.**
- **Selecting a raised hand shows its preview immediately** instead of
  leaving the ticket page blank for several seconds.
- **The board and Mesophon tell you when Claude Code needs repository
  trust.** Answer in the agent’s pane to continue with the ticket brief.
- **Claude Code’s background Git watcher no longer delays a finished turn**
  or keeps the next merge waiting.
- **Codex keeps the column’s permissions when you resume or fork a
  conversation.**
- **Sending a slash command to a busy Codex agent leaves your draft intact.**
- **agy permission requests stay visible** through long pauses and board
  restarts.
- **Linking a computer to a quiet shared board can finish** without
  waiting for someone to make another change.

## v0.1.0-beta.27 — 2026-12-07

- You can answer a raised hand even when its forge link points to a list or
  its target has changed. This removes beta.26’s target check. Links open
  for reference, and hands raised before the upgrade still accept replies.
- When an agent asks you to take a step, choose **Reply…** on the board or
  in Mesophon to send a written answer. Choose **I’ve done it** to confirm
  completion or **Clarify…** to ask the agent to revise the request.
- On the board, `}` jumps to the last card in the column, then to the first
  card in the column below. `{` walks the same stops in reverse. Open the
  ticket page to read the conversation. The board transcript popup is gone.
- Clean, untouched ticket worktrees now follow their configured base while
  idle. Mesimon records the update so it can recover after a restart.
- Reviewing a worker’s pull request keeps it on the worker’s card. Its
  forge status no longer moves the crown or holds up the crown’s gates.
- Sandboxed agy sessions in managed worktrees can read Git status, history
  and diffs. Teams and Remote Control reuse this computer’s device ID.

## v0.1.0-beta.26 — 2026-12-06

- When an agent raises a decision or step with a forge permission link,
  Mesimon now requires the exact target up front. Agents can put supporting
  links in `context_url`. For an older hand missing its target, the board
  and Mesophon explain why the grant is held and point to **Clarify…**.
- On a workspace board, you can approve a forge action for a repository
  directly inside the workspace. Mesimon checks the target in the matching
  repository and excludes submodules, linked child directories and enclosing
  repositories.

## v0.1.0-beta.25 — 2026-12-04

### Upgrade

- Existing boards open in this release. Typed asks use ticket schema 9.
  Pending wakes for unconfirmed asks can use crown ledger schema 4, and
  queued review wakes use ask queue schema 8. A column that blocks entry
  by tag uses columns schema 12. Earlier builds leave newer files untouched.
  `dialogs.json` remembers an open Claude plan or question during handover.
  An optional session field remembers an agy plan review across park and wake.
- Teams uses `team.json` schema 4. Update each computer you plan to link.
  Sharing and computer linking are opt-in on Stable. Start the daemon with
  `MESIMON_TEAMS=1` to enable them. Remote Control works independently.

### Board and tickets

- Press `C` to collect tickets and copy their keys in selection order.
  While collecting, `c` or `C` toggles the current ticket. Collapsed columns
  open to show collected tickets. Esc clears the collection.
- In a column’s **Coming in › Block entry with tags** setting, choose tags
  that should hold a ticket in place. Manual and automatic moves name the
  blocking tag. Column settings also distinguish a local branch merge from
  a pull request merged on the forge. Press `t` on a merged ticket to hold
  its next commits for review.
- **Settings › Appearance › Board view** selects this board’s layout.
  **Agent screen** selects Horizon (the default) or Shoreline on this
  computer. The live preview follows the pane’s background, with readable
  dim text and reverse-video controls. The ticket title and inline rename
  now share the title bar.
- Point at a ticket key or walk to it with Ctrl+N or Ctrl+P to see its
  title, column and age. Archived and possessive keys work too. Ctrl+click
  or Alt+click opens the ticket. Pull request links show state and pipeline
  on demand. Hovering over a note, hand or session keeps the current selection.
- Conversations reveal new lines as they arrive, keep one thinking block
  per turn and preserve your place as older history loads. `{` and `}`
  scroll a quarter page. Press `]` or End, or click **Jump to bottom**, to
  follow new words. Copied links and commands retain their source text.
- Ticket age restarts when you wake a parked agent. Internal model switches
  preserve it. Codex context compaction appears on the card and ticket page.
  Stacked card moves follow the gutter, two-tag stripes stay readable and
  notification banners display plain text. The testing mascot watches the
  progress bar, and the hit animation ends on its puff of smoke.

### Raised hands and the crown

- Press Enter on a hand to choose an option or write an answer, `n` to add
  a note to a choice, or Shift+Enter to ask for clarification. Paste a
  picture into a written answer, clarification or ordinary choice or step
  note. Draft pictures survive review of a revised ask. The hand stays in
  view while you edit, while its reply travels and as the transcript grows.
- Review proposed playbook, tier, default, column and tag changes from the
  crown. Keep or skip each item and apply on the proposing computer. The
  playbook editor takes 32 KiB and review shows text a trimmed preview
  omitted. An applied proposal offers Undo until you dismiss its receipt.
  The crowned ticket’s Notes also lets you create a missing playbook.
- A waiting crown wake shows `↯`. After ten minutes the card explains what
  is holding it. Work and review cards show the ask count, elapsed time and
  estimated cost after three crown asks and 90 minutes without a landing.
  Wake rows link to the tickets they name. The crown receives a worker’s
  full hand explanation even when the card preview is shorter.
- An open plan follows the source column’s end-of-turn rule and stays
  answerable at its destination. Claude plans and questions survive daemon
  handover. agy plan review survives a park and wake, and an agy startup
  preserves other attached sessions. A failed turn or lost ask wakes the crown.
- Board input follows the selected Codex thread, including after a failed
  turn or empty resume. A refused prompt stays available to resend until
  its own delivery is confirmed. A retry counts once. Hand delivery can
  hold a merge while the answer is on its way to the original session.
- `mesimon daemon stop --repo <path>` stops one board’s daemon. Multi-repo
  pull request checks read the repositories the ticket worked in. Builds
  from a ticket worktree show the version of its current commit. The agent
  write gate protects Mesimon’s local state across supported transports.

### Linked computers and Remote Control

- With `MESIMON_TEAMS=1`: link up to three of your computers from
  **Sharing › Link my computer** or with `mesimon link`. Compare the six
  characters on both screens before confirming. Linked boards share column settings, tags, attachments,
  playbooks, hands and session holders. A provisional offline ticket key
  still finds its ticket after the board assigns its number.
- A paired phone shows a linked board once and routes a ticket to the
  computer that holds it. It remembers the holder across reloads, can keep
  a send for a sleeping computer and drops removed computers. The terminal
  opens a read-only session preview for remote-held tickets. Moves and
  later edits survive concurrent changes, rejected updates and restarts.
- In Remote Control Chat, select a hand above the composer to answer a
  question, choose an option, clarify, acknowledge a notice or report a
  step done. Supported pull request replies verify the current forge
  revision. Review an uncertain delivery and explicitly resend one hand.
  Setup proposals are applied on the proposing computer.
- The hand bar steps through open requests and folds beside Send when the
  keyboard opens. The header and Inbox surface tickets that need you.
  Find reaches Sent, where refused sends can be copied or dismissed.
  Accepting a Claude plan uses the dialog’s default row and checks whether
  another agent holds the checkout.
- Chat keeps your reading position, sent words and delivery ticks across
  navigation. A confirmed dropped prompt is returned once, preserving a
  newer draft and its pictures. Connection status stays in one strip.
  New agent activity refreshes the board without a banner over your reading.

## v0.1.0-beta.24.unstable.3 — 2026-12-03

### Added

- **Answer a raised hand in Remote Control.** In Chat, choose a decision’s
  option, type an answer to a question, or use **Clarify…** to ask the agent
  a question back. **Got it** closes a notice. **I’ve done it** reports a
  completed step and lets you add a note. Hands about a pull request or
  a proposed setup change still say **Answer on the board**.
- **Choose how the live agent screen looks.** In **Settings › Appearance**,
  set **Agent screen** to **Horizon**, **Shoreline** or **None**. Horizon
  leaves a blank line above the agent’s screen. Shoreline draws a tide line.
  **Fade reach** and **Depth** adjust the effect on this computer.
- **Review a new board tag proposed by the crown.** The proposal shows the
  tag’s name and group. Press Space to keep or skip it, then choose
  **Apply** on the proposing computer. An applied tag appears in the
  ticket’s tag picker.
- **See why the crown is waiting.** When worker news has waited ten minutes,
  the crown card shows the reason, such as **Wake held · turn in progress**.
  Remote Control keeps the last known reason visible on an offline board.
- **Spot a ticket that keeps coming back for review.** After three crown
  asks and 90 minutes without a landing, the work or review card shows the
  ask count, time since the first ask and estimated ticket cost. The terminal
  and Remote Control show the same count.

### Changed

- The ticket transcript has more room for the conversation. The “asks above”
  and “asks below” overlays are gone. Select a hand under **NEEDS YOU**, or
  use **Jump to bottom** or End to return to the latest words.
- Hovering over a ticket’s hand or session highlights the row and keeps
  your current preview and Enter action in place. Click or use the
  navigation keys to select another row.
- Opening a ticket held on another computer selects its read-only session
  preview. Local start hints appear only where you can start the agent.
  On a joined board without a checkout, Enter still opens the first note.
- The age on a terminal ticket restarts when you wake its parked agent. The
  card, ticket page, search preview and ticket-link tip agree. An automatic
  restart during a model switch preserves the age.
- The testing mascot watches the progress bar fill, turn green and start
  again with the same expression.

### Fixed

- The ticket transcript keeps your place when saved crown actions arrive.
- Remote Control Chat keeps your sent words and delivery ticks until the
  matching transcript entry arrives, even if you leave Chat and return.
  If Claude later confirms it dropped the prompt, the page returns your
  words once and preserves a newer draft and its pictures.
- A refused prompt stays available to resend when you use **Send now** or
  Ctrl+Y on a queued crown ask. A confirmed multiline resend clears the
  offer. If a Codex turn ends before a crown ask reaches it, the board can
  deliver the original ask once when the agent is idle. Claude and Codex
  retries count as one ask on the card.
- The crown receives the longer explanation behind a worker’s raised hand,
  even when the card preview ends mid-message. On crowned agy tickets, a
  command-line survey can clear so a waiting hand answer and wake reach
  the agent separately.
- Dim agent output and shortcut labels are easier to read on the ticket
  page, including on the Chalk theme. Error and addition colours keep
  their hue.
- Ticket keys followed by an apostrophe and “s” now open from notes and
  transcripts with the mouse or keyboard.
- The version line in a build from a ticket worktree follows the checked-out
  commit when the branch advances.

## v0.1.0-beta.24.unstable.2 — 2026-12-02

### Upgrade

- Existing boards open in this build. A ticket with a typed ask uses ticket
  schema 9. The crown ledger uses schema 4 while a wake for an unconfirmed
  ask is pending, and the ask queue uses schema 8 for a queued review wake.
  Earlier builds leave files with a newer schema untouched. A new
  `dialogs.json` remembers the Claude plan or question open at handover.
- Teams upgrades `team.json` to schema 4. Update the computers you plan to
  link to this build so they can read the shared board's new records.

### Added

- **Use one board on up to three of your own computers.** Teams is on by
  default in Unstable. In Sharing, choose **Link my computer**, or run
  `mesimon link`. Enter the link code in a clone on the other computer
  and compare the six characters on both screens before confirming.
  Set `MESIMON_TEAMS=0` to turn sharing and linking off.
- **Shared boards carry column settings, tags and note attachments.**
  Tickets created offline can start with a provisional key that still
  finds the ticket after it receives its board number. Your linked
  computers also share the board's `CROWN.md`, raised hands and which
  computer holds each session or worktree. You can answer a hand on one
  computer and have it reach the agent on another.
- **Remote Control shows a linked board once.** An already paired phone
  can reach the other linked computers. Opening a ticket or sending words
  follows the computer that holds it. If that computer is asleep, the
  phone can keep the send for it. The terminal names the holder when a
  session there prevents a second start.
- **Answer a raised hand in place.** Press Enter on the hand to see its
  choices or write an answer. Use `n` to add a note to a choice, or
  Shift+Enter to ask for clarification. Reply fields support word motion
  and deletion. The gutter connects the hand to your reply, which stays
  visible on narrow screens. An answered ask closes when its agent
  receives the answer.
- **Review setup changes proposed by the crown.** The crown can propose
  changes to instructions, tiers, defaults and columns. Keep or skip each
  change and apply it on the proposing computer. You can edit proposed
  instructions yourself or undo an applied change while the hand is open.
  Remote Control can show the proposal. Settings › Crown › Proposes setup
  turns proposals on or off.

### Changed

- **Conversations are easier to follow during a turn.** New rows appear
  line by line, with one thinking block for the current turn. A waking
  agent's previous conversation stays visible under the launch status.
  Long notes lists scroll above the shin, and `{` and `}` scroll a
  quarter page. Ticket and pull request tips still work with Ask open.
- **Remote Control shows your own words for a hand reply.** The selected
  hand sits above the message field, one chip shows connection status on
  every page, and conversation tables keep words whole in narrow cells.
  Joined boards show their shared title and respect the viewer's access.

### Fixed

- Ticket moves between computers survive concurrent edits, late notes and
  a restart. Owner renames keep their identity on the board, and a rejected
  update no longer prevents later edits from syncing.
- Remote Control remembers which computer holds a ticket across reloads
  and drops removed computers. Pairing shows when a seat is on hold.
  Delayed sends keep their receipt so the phone can clear a delivered
  draft or return the words from a refused send.
- A Claude plan or question survives a daemon handover with `U`. A seat
  first launched for a plan can wake in its requested mode. Codex takes a
  crown's `/new` command and can accept a new ask after a failed turn.
- agy takes idle input when its composer is ready. A lost ask or turn
  error wakes the crown, and an artifact that requests no review leaves
  the seat idle. The crown can park a failed turn. Answers also reach
  agents idle on background tasks.
- The write gate protects Mesimon's local state directory on every
  supported agent transport.

## v0.1.0-beta.24.unstable.1 — 2026-11-30

### Upgrade

- **Existing boards remain readable.** `sessions.json` gains an optional
  `agy_parked_review` field, which keeps a single agy plan review across a
  park and wake. Older builds ignore it and read the file as before.

### Added

- **Press `C` to collect tickets.** `C` on a card or a ticket page adds the
  ticket to a collection or takes it off, and copies the collected keys to
  the clipboard in the order you picked them. The rest of the board is
  muted, a collapsed column holding a collected ticket opens while it does,
  and Esc clears the collection.
- **A ticket key shows the ticket's title in a tip.** Walk to a key with
  `^n`/`^p`, or point at it, in the ticket page's conversation, the
  transcript or the note reader. The tip names its column and age, or says
  `archived`; archived tickets' keys link too. Ctrl+click or Alt+click on
  the key under the pointer opens it.
- **Pull request links open at once and show their details on demand.**
  Walking to a link or hovering on it reads the request's state and
  pipeline into a tip; opening and copying never wait for it.
- **`mesimon daemon stop` stops one board's daemon.** `--repo <path>` picks
  the board. It returns once the daemon has gone.
- **Press `t` on a merged ticket to hold its next commits off the merge
  train**, so a follow-up waits for review. A crown can hold one too.
- **A crowned ticket's Notes list a missing global or board `CROWN.md`** as
  a quiet `none yet` row that says what the file is for. Enter adds the
  starter, and `n` opens it in the editor first.
- **Remote Control shows raised hands in a hand bar** above the composer,
  starting on the newest, with arrows to step to older ones. With the
  keyboard up it folds into a chip beside Send. The header counts other
  tickets that need you and opens them from a sheet, and a ticket with an
  open hand stays under Needs you in the Inbox.
- **Remote Control's Find reaches Sent.** The Inbox keeps a refused send,
  with Copy text and Dismiss, until you dismiss it.
- **Codex context compaction shows on the card and ticket page** while it
  runs.

### Changed

- **Remote Control accepts a Claude plan on the dialog's default row**, as
  the board and the crown do, under one **Accept plan** button. Because
  that row can start edits without asking, the phone refuses the accept
  while another agent holds the same checkout.
- **A card marks a crown wake waiting for its agent with `↯`.** The ticket
  page's rail names each session's provider and tier, and its header no
  longer repeats the wake, the tier or the repository list.
- **Crown wakes read as short rows in the transcript**, and the ticket keys
  in them can be walked and pointed at. Crown actions on the board name a
  ticket by its key alone.
- **Remote Control's offline screens say it once.** The connection strip is
  one short line, a sleeping seat says only that it needs your terminal,
  and the Inbox shows a small away note instead of the full message.
- **Pull request checks on multi-repository workspaces** read only the
  repositories a ticket has worked in.
- **A card moving to the column stacked under or over its own** glides
  straight down or up the gutter.
- **The shin's hit animation ends on its puff of smoke**, and its testing
  animation drops the long smile at the end.

### Fixed

- **Remote Control's conversation keeps your place while you read back.**
  Returning from another app, rows folding above you, a burst of replies,
  and the Details tab no longer move you; new words wait behind Jump to
  latest.
- **Remote Control on a phone:** a card's hand clamps to two lines, the
  ticket header fits narrow screens, a pending tier switch stays selected
  in the composer, and small buttons are easier to tap.
- **An agy crown confirms a wake the person typed a line under**, and a
  slow start has 30 seconds before the wake reads as unconfirmed.
- **A crown can decide an agy plan when agy shows its feedback survey in
  place of the composer**, and after the seat was parked and woken.
- **Starting an agy session no longer detaches a terminal attached to
  another session.**
- **A resumed Codex seat that selected an empty thread wakes into a fresh
  conversation** with its ticket brief. Board input reaches Codex's main
  thread when a side chat is open.
- **`^n` on a selected hand walks that hand's own links first.**
- **Resting the pointer on Notes no longer takes the ticket page's focus**
  from the conversation.
- **Notification banners show plain text** without markdown marks.
- **A card with two tags draws a whole bar** when the second tag's hang is
  off screen.
- **The larger thought cloud's last dot no longer touches its edge.**

## v0.1.0-beta.24 — 2026-11-28

### Upgrade

- **Existing boards remain readable.** Tickets with open or recently closed
  hands use ticket schema 8. An existing raise for you becomes an open hand.
  Staged agy startups use session schema 4, and staged and in-flight prompts
  use queue schemas up to 7. Older builds leave newer-schema files intact.
- Board and session records also store workspace defaults, tier details,
  crown ask counts, Codex side-chat activity and artifact revisions. Stacked
  columns and mascot detail use optional settings.

### Added

- **Start a board like another one you have open.** Choose **Like another
  board** in Setup, or **Settings › Behaviour › Import** on an existing board.
  Choose which columns, tags and settings to copy. Mesimon tells you if a
  column change would leave an existing ticket without a column.
- **Two columns can share one space on the board.** In column settings,
  choose **Stack** to put a column under its left neighbour. The pair shares
  its width and folds together.
- **Each question raised for you has its own place under Needs You.** Select
  a hand to read it beside the conversation that raised it. Press `X` to
  lower that hand, or choose **Lower** in paired Remote Control. It stays
  open across turns until you lower it, its agent withdraws it, or the ticket
  is archived.
- **Ticket Notes collect published Claude pages and agy artifacts meant for
  you.** Press Enter on a note to open the page or local file. In Remote
  Control, **Open page** opens a published page in the browser. Later
  revisions preserve your edits to a note.
- **Crowns can use a global and a board-specific `CROWN.md`.** Edit either
  from the crowned ticket's Notes. When both are absent, crowning offers an
  editable starter. Open it again under **Settings › Crown › Playbook**.
- **A crown can approve a single agy artifact plan or send it back** when
  supervising a worker it started. Multiple artifacts stay in agy for review.
  The ticket preview shows agy's task checklist and live thought summaries.
  Working cards also show the current thought.
- **Press `Ctrl+R` to choose a tier before launch**, including while creating
  a ticket. The board and ticket composer show the selection.
- **Remote Control can keep a plugged-in host awake** for 15 minutes after
  interactive use. Enable **Awake on Remote Control** in Behaviour settings.

### Changed

- **Enter on a card opens its ticket page by default.** Choose **Agent**
  under **Settings › Behaviour › Enter on a card** to open the agent directly.
  Space always opens the ticket page.
- **Crown lightning marks delivery.** A ticket page shows a count of crown
  messages waiting for its agent. The crown's page also counts news waiting
  to wake it. The bolt strikes when the message reaches its destination.
- **The ticket mascot throws and receives lightning.** On wide pages it
  grows large enough to show its props for reading, checking and delegating.
  During compaction it shrinks and grows back. **Settings › Appearance ›
  Mascot** selects high or low detail. Small pages use the small mascot.
- **Crowns show launch tiers and the number of asks sent to each worker.**
  An unstarted ticket that inherited a worktree default uses the checkout
  when crowned. An explicit workspace choice is kept.
- **Remote Control loads cards first on large boards.** Opening a ticket
  loads its worktree details and live words. Column headings stay visible as
  you scroll, and relay sign-in carries across open boards.
- **Cost estimates include newer Claude, GPT and Gemini models.** Codex
  totals follow rollout continuations. agy cost includes nested subagents,
  while context usage follows the lead session.

### Fixed

- **Codex side chats keep the ticket's main conversation, preview, cost
  history and resume target intact.** Active side chats hold the checkout
  while they work. Waking a seat that needs hook review shows a trust
  prompt on the card. Mesimon board tools use the ticket's tool tier
  without a second per-tool Codex prompt.
- **Claude child-agent events keep their own identity.** A child's prompt,
  compaction or task stop preserves the lead conversation and pending
  permission dialogs. Account, credential and rate-limit failures appear
  with the corresponding action on the card.
- **Queued asks survive background wakes and daemon handovers.** Linked-board
  asks arrive in send order, and an unconfirmed delivery stays visible.
  Workers monitoring a task or finishing a requested Codex `/compact` keep
  their work from being reported as complete prematurely.
- **Fresh agy sessions wait for the composer and board tools before the
  first prompt.** Quota stops appear as usage limits. A single artifact
  plan stays available for review across a handover.
- **Creating a ticket keeps the card selected while it saves.** A failed
  save restores the draft. Editing an ask or receiving a queued prompt
  keeps the ticket preview fitted.
- **The transcript command picker keeps shell variables with the commands
  that use them.** Copying the selection includes the assignment.

## v0.1.0-beta.23.unstable.1 — 2026-11-28

### Upgrade

- **Existing state files remain readable.** Tickets with open or recently
  closed hands use ticket schema 8. An existing raise for you becomes an
  open hand. `sessions.json` uses schema 4 while it records an agy startup
  in progress, and `queue.json` uses schemas up to 7 when it records a
  staged launch, its recipient, or delivery in progress. Older builds leave
  files with newer schema versions intact.
- Ticket records add workspace-default tracking and a crown ask count.
  Session records add launch-tier details and Codex turn tracking. Codex
  runtime records, the cost ledger, and the crown's delivery ledger gain
  fields for tracking work across restarts. Preferences add
  `keep_awake_remote` and `crown_offer`.

### Added

- **A ticket keeps separate hands raised for you across turns.** The
  ticket page's Needs You section shows each open hand and recent closures
  alongside the conversation. Select a hand and press `X` to lower it, or
  use Lower in paired Remote Control. Each hand stays open until you lower
  it or the agent that raised it withdraws it. Archiving closes the ticket's
  hands.
- **Crowns can read a global and a board-specific `CROWN.md`.** Edit them
  from the crowned ticket's Notes. When neither file exists, crowning
  offers a starter playbook you can review, edit, or skip. Settings › Crown
  › Playbook opens the starter again.
- **A crown can approve or send back a single agy artifact plan** for a
  worker it started when crown supervision allows it. Review stays in agy
  when several artifacts need attention.
- **`Ctrl+R` cycles the tier on an unstarted ticket or while creating one.**
  The selected tier appears on the board and in the ticket composer
  before launch.
- **agy's live thought summaries appear on working cards and in the ticket
  preview.** The ticket page also shows agy's current task checklist when
  available. Ticket cost includes agy's subagents and their nested
  subagents, and context usage follows the lead session.
- **Remote Control can keep a plugged-in host awake for 15 minutes after
  interactive use.** Enable Awake on Remote Control under Settings ›
  Behaviour.
- **The ticket page's mascot shows the current kind of work.** Its
  animations distinguish steps such as reading, searching, running tests,
  and delegating.

### Changed

- **Enter on a board card opens the ticket page by default.** Choose Agent
  under Settings › Behaviour › Enter on a card to go straight to the agent.
  Space always opens the ticket page.
- **An unstarted ticket that inherited a worktree default uses the checkout
  when crowned.** Explicit workspace choices are kept. Crowns can see
  launch tiers and how many asks they've sent to each worker.
- **Remote Control prioritizes cards in large board snapshots.** Ticket
  details, including worktree information, load when you open the ticket
  and are reused while current.
- **Linked-board asks arrive in the order they were sent.** Mesimon shows
  when delivery could not be confirmed.
- **Cost estimates cover newer Claude, GPT, and Gemini models.** Codex
  ticket cost and context continue across files for the same conversation.

### Fixed

- **A daemon handover keeps pending crown deliveries and background
  monitoring intact.** A worker still monitoring tasks no longer produces
  a false finish notice, and an unconfirmed agy wake stays visible.
- **Fresh agy sessions wait for the composer and board tools before
  accepting the first prompt.** agy quota stops appear as usage limits,
  and a single artifact plan can stay available for review across a
  daemon handover.
- **Queued prompts stay tied to the agent session they were sent to.**
  Background wakes and native command receipts keep pending agy prompts
  attributable to their sender.
- **A Codex worker can finish an asked-for `/compact` without reporting that
  the ticket's work is finished.**
- **Creating a ticket keeps the card under the cursor while it saves.**
  A failed save restores the submitted draft.
- **Relay sign-in is shared across open boards.** Signing in on one
  board updates the others.

## v0.1.0-beta.23 — 2026-11-21

Everything from the unstable build since beta.22: agy, Google's Antigravity
CLI, joins Claude Code and Codex on every board, and ticket prompts can carry
files. Session files and attached-file records gain optional fields, and the
crown's wake record gains a version number. Existing files remain readable.

### Added

- **agy, Google's Antigravity CLI, is offered on every board beside Claude
  Code and Codex.** Choose it under Settings › Agents › Default tier.
  Trusting the board's checkout once in agy covers every ticket worktree. An
  agy agent can use the board's ticket tools from its second turn on.
- **agy's approvals and questions can be answered away from its terminal.**
  Approve once or Deny on the card answers one command, file or tool call,
  on the board or in Remote Control; a crown can answer its questions. A
  multi-line command or a sandbox bypass is answered in agy's terminal, and
  the card says why.
- **agy's plans are reviewed from the board and Remote Control.** In the
  ticket's ask field, Enter on an empty line accepts the plan, and words plus
  Enter send it back with those words. When several reviews wait at once,
  decide them in agy's terminal.
- **agy's sign-in screen reads as your step** on the card, the ticket page
  and Remote Control. A first prompt waits until you have signed in.
- **`r` on an agy tier page reads agy's model list again**, so a model your
  account has just gained can be chosen.
- **`Ctrl+O` attaches a file to a ticket prompt.** It works in the prompt
  field and in its expanded editor. The file is stored with the ticket, up to
  10 MiB, and the agent can open it from your prompt.
- **Remote Control can send a file with a prompt.** Use + › Choose file. A
  picture chosen this way is sent as the original file.
- **A worker whose committed branch is waiting on its own background tasks is
  told so once.** The message names the running tasks. Edit it or switch it
  off under Settings › Agent prompts › Background task notice. After 30
  minutes the card shows needs-you, or the crown is woken on a crowned board.
- **A crown is woken when one of its workers exits in the middle of a turn.**

### Changed

- **The write allowlist adds one folder per agy session** in mesimon's state
  directory. mesimon never writes to `~/.gemini/`, and agy's file-writing
  tools are refused in `.mesimon/` and the state directory, as Claude Code's
  and Codex's are.
- **`mesimon doctor` reports agy beside Claude Code and Codex.** A missing
  agent CLI is a warning, and a failure only when it is the default for new
  sessions.
- **Archive in Remote Control's Actions and Details asks for confirmation.**
  Tap Archive ticket to confirm, or Cancel.
- **A crown's rename of a ticket shows the old and new titles** in the ticket
  conversation, on the board and in Remote Control.
- **A crown hears that a merge has landed when it lands**, instead of after
  the merged agent's reply to the merge notice.
- A crown can tell when an agy worker has taken its message.
- On a pull-request board, a repository with no remote reads as needing your
  local merge instead of the forge's.
- A Claude agent whose Stop hook exits quietly reads as finished sooner.

### Fixed

- **A subagent's report no longer appears as your prompt.** The ticket page
  and Remote Control show one line naming the subagent instead.
- **A Claude subagent's question marks the card needs-you while its
  permission request waits.**
- **Waking a Codex ticket that stopped before its first turn starts a new
  conversation with the ticket's brief.** Before, every Enter retried a
  conversation that could not be resumed.
- **Idle Codex workers stay quiet after the Mac sleeps.** Before, a crown
  could hear that they had finished again.
- **A photo taken with Remote Control's camera button reaches the draft.**
  Before, coming back from the camera dropped it.
- **A Claude permission request stays marked needs-you when a background
  task reports back.**
- **A Codex agent keeps its turn when macOS denies a check on one of its
  processes.** Before, the agent's turn was lost.
- **A file attached without an extension, such as a PDF, opens as its own
  type** for the agent.
- **`X` puts to sleep every agent its offer counts.** Before, it could answer
  that nothing had finished.
- A ticket stacked on another stays unmerged when the one below lands on the
  forge by squash or rebase.
- `Shift+Enter` on an empty ask field in the ticket page starts the agent, as
  `Enter` does.
- A merge refused for lack of disk space is retried once space is free.
- A ticket you move back to TODO and start again moves to IN PROGRESS when
  its agent starts working.
- A ticket move the board could not save no longer shows on the card.

## v0.1.0-beta.22.unstable.1 — 2026-11-20

An unstable build that adds files to ticket prompts, on the board and from
Remote Control. The crown's wake record gains a version number and crown acts
gain an optional earlier title. Older builds leave both files intact, and
existing files remain readable.

### Added

- **`Ctrl+O` attaches a file to a ticket prompt.** It works in the prompt
  field and in its expanded editor. The file is stored with the ticket, up to
  10 MiB, and the agent can open it from your prompt.
- **Remote Control can send a file with a prompt.** Use + › Choose file. A
  picture chosen this way is sent as the original file.
- **A worker whose committed branch is waiting on its own background tasks is
  told so once.** The message names the running tasks. Edit it or switch it
  off under Settings › Agent prompts › Background task notice. After 30
  minutes the card shows needs-you, or the crown is woken on a crowned board.
- **A crown is woken when one of its workers exits in the middle of a turn.**

### Changed

- **Archive in Remote Control's Actions and Details asks for confirmation.**
  Tap Archive ticket to confirm, or Cancel.
- **A crown's rename of a ticket shows the old and new titles** in the ticket
  conversation, on the board and in Remote Control.
- **A crown hears that a merge has landed when it lands**, instead of after
  the merged agent's reply to the merge notice.
- **agy's trust question for a ticket worktree names the board's checkout.**
  Trusting that checkout once in agy covers every ticket worktree on the board.
- On a pull-request board, a repository with no remote reads as needing your
  local merge instead of the forge's.
- A Claude agent whose Stop hook exits quietly reads as finished sooner.

### Fixed

- **A subagent's report no longer appears as your prompt.** The ticket page
  and Remote Control show one line naming the subagent instead.
- **A photo taken with Remote Control's camera button reaches the draft.**
  Before, coming back from the camera dropped it.
- **A Claude permission request stays marked needs-you when a background
  task reports back.**
- **A Codex agent keeps its turn when macOS denies a check on one of its
  processes.** Before, the agent's turn was lost.
- A merge refused for lack of disk space is retried once space is free.
- A ticket you move back to TODO and start again moves to IN PROGRESS when
  its agent starts working.
- A ticket move the board could not save no longer shows on the card.
- An agy agent no longer reads as interrupted when it resumes after a brief
  pause, and its ticket's conversation follows the main agent, not a
  subagent.
- A crown's move of a ticket no longer reads as a tag change in its activity.

## v0.1.0-beta.22 — 2026-11-20

Everything from the three unstable builds since beta.21: a board that stays
responsive under load and uses almost no CPU while idle, and a Remote Control
composer that opens at Steer. Session files gain an optional record of how a
background task was parked. Existing session files remain readable.

### Added

- **`Tab` folds the ticket page's description to its first row**, and the
  choice holds for every ticket.
- **Remote Control's conversation shows a raised hand** as the ticket page
  does, in the needs-you colour while the hand is up.
- **Remote Control can press Enter from the terminal preview.** With the
  preview focused, Enter goes to the agent and the line you were typing stays
  in the field.

### Changed

- **An idle board uses almost no CPU.** The terminal board redraws when you
  type, when the board changes or when a clock on screen ticks, instead of
  about ten times a second.
- **The board is ready sooner after the daemon starts, and a merge returns
  sooner.** Worktree status for the rest of the board is read in the
  background afterwards.
- **Remote Control's composer opens at Steer**, with Queue one pick away.
- **Search stays responsive on large boards.** Results stay visible until the
  next ranking arrives, and loading many notes no longer delays other board
  actions.
- A reply from a linked board reaches a crown in the middle of its turn
  instead of waiting for the turn to end.
- The activity log says why a crown wake is waiting and when that hold clears.
- Remote Control's Notes tab opens a ticket's only note directly, and a
  picture being uploaded wears a ring instead of a line under the field.
- Pull request and merge request checks make far fewer calls to the forge and
  re-read only worktrees that changed.
- Saving sessions and usage no longer pauses the board.
- Putting an agent to sleep no longer saves a separate copy of its
  conversation. Waking resumes from the agent's own history, as before.

### Fixed

- **Typing and navigation stay responsive** while a terminal opens, a session
  is cleaned up, a preview is cleared or a ticket acknowledgement is pending.
- **A slow Remote Control or terminal client no longer stalls the board for
  everyone else.**
- **Enter on the board respects the direct-to-agent setting again**, instead
  of opening the ticket page and cancelling the attachment.
- The ticket page keeps its picture while Enter attaches to the agent, and the
  agent's screen appears sooner.
- A shell command sent to a Codex agent is submitted instead of waiting in its
  input box.
- Creating a ticket and submitting a text prompt no longer blocks input while
  the daemon answers. A delayed result leaves a newer draft intact.
- A prompt queued from the phone stays sent instead of coming back to the
  field.
- Words from a crown or a linked board no longer show on the phone as yours.
- Remote Control keeps a run of folded steps in its place in the
  conversation, instead of showing newer rows above it.
- A crown waiting for another board no longer blocks its own board or prevents
  that board from receiving a crown request in return.
- Restarting the daemon no longer marks an agent's turn finished while its
  background task is still running.
- A task stopped from Claude Code's tasks panel leaves the card.
- A background tool started by a Codex agent is stopped with the agent even
  when the command that launched it has already exited.
- A prompt typed while a steer to a Codex agent is still pending no longer
  leaves that steer unresolved.
- A worker that moved its untouched branch onto the upstream no longer reads
  as merged, and a ticket stacked on another ticket's unmerged commit no
  longer reads as delivered when that commit lands.
- A ticket with no commits, or whose pull request was closed without merging,
  can move to DONE.
- Dismissing the picture picker leaves the New ticket sheet open.

## v0.1.0-beta.21.unstable.3 — 2026-11-20

An unstable build focused on board responsiveness and idle resource use.
Nothing changes a state file's format.

### Changed

- **An idle board uses almost no CPU.** The terminal board redraws when you
  type, when the board changes or when a clock on screen ticks, instead of
  about ten times a second.
- **The board is ready sooner after the daemon starts, and a merge returns
  sooner.** Worktree status for the rest of the board is read in the
  background afterwards.
- **Search stays responsive on large boards.** Results stay visible until the
  next ranking arrives, and loading many notes no longer delays other board
  actions.
- Saving sessions and usage no longer pauses the board.
- Pull request and merge request checks re-read only worktrees that changed.
- Putting an agent to sleep no longer saves a separate copy of its
  conversation. Waking resumes from the agent's own history, as before.

### Fixed

- A slow Remote Control or terminal client no longer stalls the board for
  everyone else.
- A background tool started by a Codex agent is stopped with the agent even
  when the command that launched it has already exited.
- A prompt typed while a steer to a Codex agent is still pending no longer
  leaves that steer unresolved.

## v0.1.0-beta.21.unstable.2 — 2026-11-19

An unstable build focused on board responsiveness.

Session files gain an optional record of how a background task was parked.
Existing session files remain readable.

### Changed

- The activity log says why a crown wake is waiting and when that hold clears.

### Fixed

- **Typing and navigation stay responsive while preview cleanup and ticket
  acknowledgements are pending.** Leaving a ticket cancels its obsolete tmux
  capture before opening another preview or entering a pane.
- **Enter on the board respects the direct-to-agent setting again**, instead
  of opening the ticket page and cancelling the attachment.
- Creating a ticket and submitting a text prompt no longer blocks input while
  the daemon answers. A delayed result leaves a newer draft intact.
- A crown waiting for another board no longer blocks its own board or prevents
  that board from receiving a crown request in return.
- Restarting the daemon no longer marks an agent's turn finished while its
  background task is still running.
- A ticket stacked on another ticket's unmerged commit no longer reads as
  delivered merely because that underlying commit later lands.

## v0.1.0-beta.21.unstable.1 — 2026-11-19

An unstable build. Nothing changes a state file's format.

### Added

- **`Tab` folds the ticket page's description to its first row**, and the
  choice holds for every ticket.
- **Remote Control's conversation shows a raised hand** as the ticket page
  does, in the needs-you colour while the hand is up.

### Changed

- **Remote Control's composer opens at Steer**, with Queue one pick away.
- A reply from a linked board reaches a crown in the middle of its turn
  instead of waiting for the turn to end.
- Remote Control's Notes tab opens a ticket's only note directly, and a
  picture being uploaded wears a ring instead of a line under the field.
- Pull request and merge request checks make far fewer calls to the forge.

### Fixed

- **The board no longer stalls while a terminal opens or a session is
  cleaned up.**
- A prompt queued from the phone stays sent instead of coming back to the
  field.
- Words from a crown or a linked board no longer show on the phone as yours.
- A task stopped from Claude Code's tasks panel leaves the card.
- A worker that moved its untouched branch onto the upstream no longer reads
  as merged.
- A ticket with no commits, or whose pull request was closed without merging,
  can move to DONE.
- Dismissing the picture picker leaves the New ticket sheet open.

## v0.1.0-beta.21 — 2026-11-17

Search answers on the first letter, words typed during a compaction go in, and
a crown keeps its footing across restarts and background tasks. Nothing
changes a state file's format.

### Added

- **Remote Control marks a shell command before you send it.** Words that start
  with `!` get a red line over the field saying they run as typed, as the
  ticket page's ask field does.

### Changed

- **Search ranks on the first letter you type.** Matches in notes join the
  list as soon as they are read, instead of the first keystroke waiting for
  them.
- **Words you send while an agent compacts go in at once** and run after the
  compaction, instead of being held until it ends.

### Fixed

- **A card no longer reads compacting for good** after its agent was killed,
  parked, woken or relaunched mid-compaction.
- A merge or deployment no longer moves a card on while its agent is still
  working, or while its branch has commits no pull request carries yet.
- A merged ticket is no longer refused DONE over a repository its work never
  touched.
- A crown can steer a working agent right after a restart, and a finished
  background task no longer lowers a raised hand or cancels a crown's queued
  ask.
- A background watch whose command spans several lines no longer keeps a card
  on working after its turn ended.

## v0.1.0-beta.20 — 2026-11-15

An ask you leave half-written on the ticket page is kept, and Remote Control
types like a chat on a computer. Nothing changes a state file's format.

### Added

- **`^]` leaves the ticket page mid-ask and keeps your words.** The closed box
  says `draft ∙ not sent`, and the next Shift+Enter puts the draft back. The
  ask field's hints offer it.
- **A refused Shift+Enter shakes its key.** When someone else's words are held
  in the agent's box, the press no longer does nothing silently.
- **In Remote Control, a tap copies inline code** and a step's argument.

### Changed

- **`^r` picks a tier only while you type**: in the new-ticket field, the ask
  field and the editor. A blank ask with a pick switches the tier alone. On the
  board and the ticket page `^r` no longer switches a tier by accident.
- **Remote Control's Enter sends on a computer**, and Shift+Enter breaks the
  line. A phone's Return still starts a new line.
- Remote Control's Turn completed banner goes by itself after 5 seconds.
  Approval, input and failure banners stay until you handle them.
- Remote Control shows the crown's acts on a ticket in its conversation, at
  their time, instead of a banner over it.
- A crown hears why a hand went up, in the reason's own words.

### Fixed

- **A background command no longer keeps an agent's card on working** for ten
  minutes after its turn ended, when the command had a quote in it or a watch
  ran over several lines.
- Settings opened from the ticket page is drawn over the page, not hidden under
  it while it takes your keys.
- The wheel scrolls the ticket page's conversation while the ask field is open.
- A crown's start names the agent's tier and the ticket's title, never an id,
  and a long title no longer pushes the column and time off its row.

## v0.1.0-beta.19 — 2026-11-14

A table view of the board, and Remote Control built out to its approved
design. Nothing changes a state file's format.

### Added

- **`b` turns the board into a table.** Each column becomes a group of
  full-width rows: the whole title, both tags, the ticket's tier and its
  checklist as a progress bar. `j k` carry on over a column's edge and `J K`
  move a ticket across it. The choice is kept for each board, and Settings ›
  Appearance › Board view sets it too.
- **`^R` steps a ticket's tier back**, the other way round the ring from `^r`.
- **The ticket page before its agent shows an egg.** It rocks while the
  worktree and init script are made ready, and hatches the mascot as the agent
  starts.
- **Remote Control's Find tab** searches every ticket and holds Sent, New
  ticket and Theme. On a wider screen the search field stays over the lists.
- **Remote Control's ticket page has Notes and Details tabs.** Notes lists the
  Summary's boxes, which you can tick, then a row for each note. Details shows
  the agent, its tier and when the ticket was filed, with the column, tags,
  workspace, crown, park and archive choices.
- **The Inbox says what changed while you were away**, for example "Since
  13:40: 2 finished, 1 new question, 3 still working".
- **New ticket can start the agent once the ticket lands**, behind a switch
  that is off until you turn it on.
- **A phone's Board says what each column is for** and ends in a row that
  files a ticket into it.
- **The plus in the message box opens an attach menu**: a photo, a picture
  from the library, one of this ticket's notes or another ticket.
- **A permission request counts its time down** and offers "Deny and say why",
  which denies and puts the cursor in the message box.

### Changed

- **`^n` walks links from the bottom up and `^p` from the top down**, on the
  ticket page and in the transcript, so the first `^n` lands beside the newest
  words. The reader keeps its order.
- **Remote Control's chat folds two or more tool steps into one line** that
  says what they did, such as "Read 2 files, searched once". Press it to open
  the steps.
- **News about the ticket you are reading in Remote Control is a line in its
  conversation**, with its time, instead of a banner over it.
- Remote Control's Settings is a list of rows, with Theme on its own page and a
  switch for haptics, and ends with a link to the release notes.
- Remote Control's Inbox is a list of rows, and the message box is one field
  over a bar of small buttons.
- On a new board, an agent started on a ticket in DONE moves it to IN PROGRESS.
  An existing board keeps its own column settings.

### Fixed

- **GitLab merge requests no longer time out under a rate limit**, and two or
  more repositories on one GitLab host are read in one request.
- A ticket whose branch had just been rebased is no longer asked to rebase
  again after another branch merges ahead of it.
- The turn an agent takes after its merge notice no longer moves its card out
  of DONE.
- On a phone, the Notes list and Details tab fit the screen, and a Summary box
  that wraps no longer covers the next one.
- `mesimon doctor` names `^r` for the default tier.

## v0.1.0-beta.18 — 2026-11-13

Everything from the two unstable builds since beta.17, a redesigned Remote
Control, and an ask field that holds lines and pictures. Nothing changes a
state file's format.

### Added

- **Remote Control is redesigned.** Five tabs (Inbox, Board, New ticket, Sent
  and Settings) with compact one-line rows, and a ticket page with Chat,
  Terminal and Notes. Terminal has the agent's keys and a line you type
  straight into its pane; Stop ends a working turn. All fifteen themes are
  there, following your terminal's by default.
- **Resume a crashed agent from your phone.** A crashed, killed or logged-out
  agent is listed under Stopped, with Resume for the same conversation and
  Start fresh.
- **Remote Control can put the crown on a ticket or take it off.**
- **The ticket page shows the agent's own screen.** The bottom of the page is
  the agent's live terminal, fading up into the whole conversation above it;
  `{ }` page through the conversation and `^n ^p` walk its links.
  `Shift+Enter` opens the ask box on the agent's own input row.
- **The ticket page before its agent says what each key does.** `enter` starts
  the agent with the title waiting in its box; `shift+enter` starts it and sends
  your words as the first prompt. While it starts, the page lists each step:
  the worktree, the init script, the agent.
- **`Tab` on a card reads its description as formatted markdown**, and `Enter`
  edits it. In the reader, `{ }` walk the notes and `^n ^p` walk the links.
- **Commands in a note or transcript are links.** `^n ^p` reach them, `c`
  copies one, and `Enter` puts it in the ask field as a `!` command, sent only
  when you press `Enter` again.
- **Double-click selects a word and copies it.** Hold the second click and drag
  to select by whole words.
- **A `!` line in the ask field shows as a shell command**, its `!` in red, as
  the agent's own box draws it.
- **`Enter` on a working card can open its ticket page.** Choose it in
  Settings › Behaviour › Enter on a working card.
- **A tag can have no colour.** `Tab` in the tag picker steps past the last
  tint; a colourless tag shows as a grey chip and leaves the card's bar alone.
- **The ticket page's conversation has a jump pill** above its foot, as
  Claude Code's does, and the input box shows a queued ask's words. `^u` drops
  a queued ask at once.
- **The ask field flashes red** when sending immediately would interrupt a
  working agent.
- **A raised hand shows in the agent's conversation**, in the needs-you colour,
  and stays there after the hand comes down.

### Changed

- **The ask field on the ticket page holds lines and pictures.** `Shift+Enter`
  breaks a line, as in Claude Code and Codex, and `Enter` sends them all; a
  picture pasted with `^v` stays in the field and goes with the words. On a
  card the field stays one line, and `Shift+Enter` on typed words opens the
  full composer.
- **The tier key moved from `^n` to `^r`**, on the board, the ticket page and
  in the editors.
- **Links are walked with `^n ^p`** on the ticket page, in the transcript and
  in the reader; `Tab` no longer walks them. The picked link shimmers while the
  rest of the screen recedes, and `Esc` lets it go without leaving the page.
- **A `now` message reaches a working Claude agent at its next step**, instead
  of waiting for its turn to end.
- **The editor stands beside the card it came from**, and the rest of the board
  dims behind it, as under the transcript.
- **Dialogs are plainer.** Their left edge is a plain bar, and a card's second
  tag hangs as a short block under the first.
- **A folded column opens only from its title**, not from anywhere on its strip.
- A follow-up opens at now by default, as Claude Code's composer sends.
- A dialog on the ticket page drops the agent's key row and lights no tab.
- A closed agent box is its top rule alone, with no state or facts on it.
- The crowned ticket's mascot wears crown blue, and a click on the mascot on
  the ticket page makes it blink.

### Fixed

- **A card no longer shows the agent's reply twice** after the daemon restarts.
- **A board opened while the daemon is still starting waits for it** instead of
  failing.
- **Moving a ticket into a column that frees its workspace frees it**, also for
  worktrees held from before a restart.
- **A question answered from your phone stays on its card until the answer
  lands.** When a board is too large to send every dialog, the ticket says so
  and points to its Terminal tab.
- **Remote Control answers a Codex approval only when the request on its card
  is the one on the agent's screen.** Any other is answered from the Terminal
  tab.
- **Codex starts past its current folder trust dialog.**
- A restart no longer repeats notices already sent about a checkout's new
  commits.
- A shell reload uses the board's current shell, and is offered whenever it
  differs from the daemon's.
- `mesimon daemon --help` prints help, and `^C` stops a daemon run in the
  foreground.
- A Claude Code session started with a name is read correctly on the ticket
  page.
- A prompt sent to a freshly cleared agent opens its turn, so the card moves
  as it should.
- A background task finishing mid-turn no longer shows as a message from you.
- The crown resumes an agent it started when that agent crashes, and hears,
  with the reason, when one fails to launch.
- In Remote Control, a prompt waits for a picture still being read, and a line
  typed on one ticket's Terminal tab stays with that ticket.

## v0.1.0-beta.17.unstable.2 — 2026-11-11

An unstable build. Nothing changes a state file's format.

### Added

- **Remote Control can put the crown on a ticket or take it off.**
- **`Enter` on a working card can open its ticket page.** Choose it in
  Settings › Behaviour › Enter on a working card.
- **A tag can have no colour.** `Tab` in the tag picker steps past the last
  tint; a colourless tag shows as a grey chip and leaves the card's bar alone.
- **The ticket page's conversation has a jump pill** above its foot, as
  Claude Code's does, and the input box shows a queued ask's words. `^u` drops
  a queued ask at once.
- **The ask field flashes red** when sending immediately would interrupt a
  working agent.

### Changed

- A follow-up opens at now by default, as Claude Code's composer sends.
- A dialog on the ticket page drops the agent's key row and lights no tab.
- A closed agent box is its top rule alone, with no state or facts on it.
- The crowned ticket's mascot wears crown blue, and a click on the mascot on
  the ticket page makes it blink.

### Fixed

- A shell reload uses the board's current shell, and is offered whenever it
  differs from the daemon's.
- `mesimon daemon --help` prints help, and `^C` stops a daemon run in the
  foreground.
- A Claude Code session started with a name is read correctly on the ticket
  page.
- A prompt sent to a freshly cleared agent opens its turn, so the card moves
  as it should.
- A background task finishing mid-turn no longer shows as a message from you.
- The crown resumes an agent it started when that agent crashes.

## v0.1.0-beta.17.unstable.1 — 2026-11-07

An unstable build. Nothing changes a state file's format.

### Added

- **The ticket page shows the agent's own screen.** The bottom of the page is
  the agent's live terminal, fading up into the whole conversation above it;
  `{ }` page through the conversation and `Tab` walks its links. `Shift+Enter`
  opens the ask box on the agent's own input row.
- **The ticket page before its agent says what each key does.** `enter` starts
  the agent with the title waiting in its box; `shift+enter` starts it and sends
  your words as the first prompt. While it starts, the page lists each step:
  the worktree, the init script, the agent.
- **`Tab` on a card reads its description as formatted markdown**, and `Enter`
  edits it. In the reader, `{ }` walk the notes and `Tab` walks the links.
- **Commands in a note or transcript are links you can copy.** A shell block's
  commands show in `^k`, `Tab` reaches them, and `c` copies one.
- **A raised hand shows in the agent's conversation**, in the needs-you colour,
  and stays there after the hand comes down.

### Changed

- **A `now` message reaches a working Claude agent at its next step**, instead
  of waiting for its turn to end.
- **The editor stands beside the card it came from**, and the rest of the board
  dims behind it, as under the transcript.
- **Dialogs are plainer.** Their left edge is a plain bar, and a card's second
  tag hangs as a short block under the first.
- **A folded column opens only from its title**, not from anywhere on its strip.

### Fixed

- **A card no longer shows the agent's reply twice** after the daemon restarts.
- **A board opened while the daemon is still starting waits for it** instead of
  failing.
- **Moving a ticket into a column that frees its workspace frees it**, also for
  worktrees held from before a restart.
- **A restart no longer repeats notices already sent** about a checkout's new
  commits.
- **Codex starts past its current folder trust dialog.**

## v0.1.0-beta.17 — 2026-11-05

Wider columns when you want them, a footer that names what the card holds, and
`ctrl-s` files a new ticket. Nothing changes a state file's format.

### Added

- **Columns can have their own width.** Turn on `Settings › Appearance ›
  Column widths`, then give a column a `Width` of S, M, L or XL in its dialog;
  a wider column takes more of the spare room, and no column narrows below its
  usual floor. `Settings › Appearance › Cursor column` widens whichever column
  the cursor is in. Both are off by default, and off, every column is drawn as
  before.
- **`ctrl-s` in the new-ticket composer files the ticket.** A blank title files
  nothing: the composer stays open and says why.
- **A card shows `↗` when its notes hold a link.** The board's footer names the
  cursor card's own dialogs while it has something for them: `^k` links, `^h`
  pull requests, `^j` summary.

### Changed

- **The board's footer is shorter and follows the card.** It reads `enter`
  agent, `space` ticket and `tab` description, drops `o`, `r` and `t` on a card,
  and stops at the first key that does not fit; `?` lists the rest. `m` names
  what it will do for the branch in front of it: merge, ask the agent to
  rebase, or tell the agent it merged.
- **The agent's latest words show on cards by default.** `p` no longer toggles
  them: use `Settings › Appearance › Replies on cards`. `P` still widens them.

### Fixed

- **A merged GitLab merge request shows its own pipeline.** When a downstream
  pipeline was triggered at the same commit, the card could show that
  pipeline's job in place of the merge's.
- **Moving a ticket into a collapsed column opens that column while the move is
  pending**, so you can see where the ticket will land. It folds again on the
  drop or the cancel.
- **`ctrl-n` shows the tier it landed on right away**, no longer flashing the
  tier it left for a moment.

## v0.1.0-beta.16 — 2026-11-03

A shorter Setup, and auto merge offered when finished work is waiting. Nothing
changes a state file's format.

### Added

- **The board offers auto merge when a finished ticket is ready to land.**
  While auto merge is off on a board that merges into main, the header reads
  `auto merge 1 ticket` and the Esc menu offers `Auto merge 1 finished ticket`
  as soon as a branch in REVIEW could be merged. Taking it turns auto merge on;
  `Settings › Behaviour › Auto merge` turns it off again, and the offer stays
  down until the next ticket finishes.

### Changed

- **Setup asks one question: how you work.** Everything else takes its
  recommended answer: each ticket gets its own worktree, an agent brings a pull
  request that fell behind up to date, and the pull request board runs to
  merged. Each is still a setting afterwards.
- **On your own, auto merge starts off.** Setup's last page says you merge
  finished work into main with `m`, and the board offers auto merge when a
  ticket is ready. Boards set up before this release keep their setting.

### Fixed

- **Signing in to GitHub or GitLab takes effect within a minute.** After a
  failed sign-in, the board waited up to five minutes before asking again, so a
  fresh `gh auth login` or `glab auth login` seemed to do nothing until then.

## v0.1.0-beta.15 — 2026-11-03

Everything from the three unstable builds since beta.14, and four changes of
its own. Nothing changes a state file's format.

### Added

- **Merge into a branch of your choosing.** `Settings › Behaviour › Merge into`
  takes an existing local branch (`staging`, say) beside `main` and
  `pull requests`; type its name in the `Integration branch` row. New worktrees
  cut from it, the merge train and `m` land on it, and a card reads merged
  against it. When the batch is ready, `Promote to main` in the same section
  fast-forwards your default branch to it, after checking that every repository
  of the board can, and never pushes. A refusal names the dirty or diverged
  checkout.
- **A column can free a merged ticket's worktree on arrival.** The column
  dialog's `Free worktree` row (under `Finished tickets`) removes a clean,
  merged worktree once its panes close and keeps the card, the branch and the
  binding; waking the agent rebuilds the directory on its branch. Uncommitted or
  untracked work keeps the tree, with the reason on the card. On for DONE on
  new boards; existing boards opt in.
- **Linux and WSL installs carry mesimon's own tmux 3.6a**, as macOS does, so
  the board no longer depends on the distribution's tmux. Links in an agent's
  pane now reach Windows Terminal on Ubuntu 22.04, whose tmux is too old to pass
  them. An existing Linux install keeps its distribution's tmux until you run
  the install line again: `curl -fsSL https://mesimon.dev/install.sh | sh`.
- **Park an idle agent from your phone.** In Remote Control, a card's sheet
  offers `Park claude` (or `codex`) above `Archive` while its agent is idle or
  stopped on a limit.
- **Agents can answer questions about mesimon.** Ask an agent how a key,
  setting or column works and it reads mesimon's own docs and the key and
  Settings tables of the build you run.
- **Two sounds of mesimon's own.** `Chime` (needs you) and `Tick` (turn
  finished) lead the sound choices in `Settings › Notifications` and are the
  new defaults. A sound you picked before is kept.
- **Notification sounds play on Windows and WSL.** Each choice plays its own
  Windows sound to the end, and the rows show Windows' names for them.
- **Links in a transcript can be opened.** In the conversation dialog (`{`
  `}`), `Tab` and `Shift+Tab` step through the message's links and ticket keys,
  Enter opens the selected one, and `{` `}` clear the selection.
- **Search finds pull requests.** The board's search lists a ticket's pull
  requests and their labels beside its cards.
- **The merge train says why it refused a merge.** Git's own words, the
  colliding paths included, appear in the activity feed line and on the ticket
  page, and clear once the merge lands.
- **`Alt+V` pastes a picture into a note**, beside `Ctrl+V`, including under
  the Windows Claude Code convention. On WSL2, pictures are read from the
  Windows clipboard through `powershell.exe`; Windows interop must be on. SSH
  picture paste is still not supported.
- **`Shift` and an arrow move the card**, as `HJKL` does.
- **`Settings › Crown` has a `Learn more…` row** that opens the guided tour.

### Changed

- **The wait for the daemon is a small dialog over the board.** While the board
  connects, or after `U`, it ticks off each step of the wait. After `U` the
  board you pressed it on stays behind it, dimmed.
- **An agent's newest sentence reaches its card as the pane shows it.** Before,
  it could arrive minutes later, once the agent's next tool call finished.
- **A `!` command in a Claude session counts as work.** The card moves as a
  typed prompt would, the machine stays awake while it runs, and the card shows
  the command as you typed it (`! sleep 30`).
- **A sleeping agent no longer holds the shared checkout.** The crown may start
  the next ticket on the checkout once the previous agent is parked; an agent
  that is awake, or still stopping, holds it as before.
- **`Shift+Tab` in the note editor goes to the previous note**, as `Tab` goes
  to the next.
- **Terminal history and board columns scroll three rows per wheel notch**,
  instead of five in the terminal.
- **A card's worktree glyph stays grey until the branch has work of its own**,
  and keeps the unmerged colour when a rebase is needed.

### Fixed

- **`Shift+Enter` on a card whose agent crashed resumes that conversation.**
  Before, it started a second agent on the ticket, and the crashed one was
  reachable only from the ticket page. The footer says `resume + ask agent`.
- **Links in an agent's pane open in Windows Terminal, kitty, WezTerm and
  Ghostty.** A ctrl/cmd+click on a link Claude Code prints now reaches the
  terminal; before, the link arrived as plain text.
- **Opening a link works on a fresh WSL install.** It opens in Windows' default
  browser, where before it said `no opener found`.
- **A ticket you wake while no crown is worn stays yours.** The next crown no
  longer takes it as its own worker or is woken by its finish.
- The crown was woken twice for one merge, or once for a merge it had already
  read on the ticket. It hears each merge and each finished turn once.
- The weekly quota warning showed its reset time twice.
- Paste did not reach the search box.

## v0.1.0-beta.14.unstable.3 — 2026-11-02

An unstable build. Nothing changes a state file's format.

### Added

- **Linux and WSL installs carry mesimon's own tmux 3.6a**, as macOS does, so
  the board no longer depends on the distribution's tmux. Links in an agent's
  pane now reach Windows Terminal on Ubuntu 22.04, whose tmux is too old to pass
  them. An existing Linux install keeps its distribution's tmux until you run
  the install line again: `curl -fsSL https://mesimon.dev/install.sh | sh`.
- **Park an idle agent from your phone.** In Remote Control, a card's sheet
  offers `Park claude` (or `codex`) above `Archive` while its agent is idle or stopped on a limit.
- **Agents can answer questions about mesimon.** Ask an agent how a key,
  setting or column works and it reads mesimon's own docs and the key and
  Settings tables of the build you run.
- **The wait for the daemon is a small scene.** While the board connects, or
  after `U`, the mascot carries a board past one station per step and says what
  is happening, in your theme.

### Changed

- **A `!` command in a Claude session counts as work.** The card moves as a
  typed prompt would, the machine stays awake while it runs, and the card shows
  the command as you typed it (`! sleep 30`).
- **`Tab` and `Shift+Tab` step through a transcript's links**, in place of
  `l` `n` and `h` `N`.
- **`Shift+Tab` in the note editor goes to the previous note**, as `Tab` goes
  to the next.

### Fixed

- **`Chime` and `Tick` play on WSL.** Before, both played the plain Windows
  sound.

## v0.1.0-beta.14.unstable.2 — 2026-11-01

An unstable build. Nothing changes a state file's format.

### Added

- **Two sounds of mesimon's own.** `Chime` (needs you) and `Tick` (turn
  finished) lead the sound choices in `Settings › Notifications` and are the
  new defaults. A sound you picked before is kept.

### Changed

- **Windows plays six distinct notification sounds.** Each choice plays its
  own Windows sound to the end, and the rows show Windows' names for them.
  Before, the six fell onto three system sounds that most schemes play alike.

### Fixed

- **Links in an agent's pane open in Windows Terminal, kitty, WezTerm and
  Ghostty.** A ctrl/cmd+click on a link Claude Code prints now reaches the
  terminal; before, the link arrived as plain text.
- **Opening a link works on a fresh WSL install.** It opens in Windows' default
  browser, where before it said `no opener found`.
- **A ticket you wake while no crown is worn stays yours.** The next crown no
  longer takes it as its own worker or is woken by its finish.

## v0.1.0-beta.14.unstable.1 — 2026-10-31

An unstable build: the first on the unstable channel. It carries sixteen tickets
delivered by Codex agents on a mesimon board and reviewed before landing. Nothing
changes a state file's format.

### Added

- **Merge into a branch of your choosing.** `Settings › Behaviour › Merge into`
  takes an existing local branch (`staging`, say) beside `main` and
  `pull requests`; type its name in the `Integration branch` row. New worktrees
  cut from it, the merge train and `m` land on it, and a card reads merged
  against it. When the batch is ready, `Promote to main` in the same section
  fast-forwards your default branch to it, after checking that every repository
  of the board can, and never pushes. A refusal names the dirty or diverged
  checkout. With a branch set, the board's `columns.toml` records it.
- **A column can free a merged ticket's worktree on arrival.** The column
  dialog's `Free worktree` row (under `Finished tickets`) removes a clean,
  merged worktree once its panes close and keeps the card, the branch and the
  binding; waking the agent rebuilds the directory on its branch. Uncommitted or
  untracked work keeps the tree, with the reason on the card. On for DONE on
  new boards; existing boards opt in.
- **Search finds pull requests.** The board's search lists a ticket's pull
  requests and their labels beside its cards.
- **Links in a transcript can be opened.** In the conversation dialog (`{`
  `}`), `l` and `n` step forward through the message's links and ticket keys,
  `h` and `N` back, Enter opens the selected one, and `{` `}` clear the
  selection.
- **The merge train says why it refused a merge.** Git's own words, the
  colliding paths included, appear in the activity feed line and on the ticket
  page, and clear once the merge lands.
- **`Alt+V` pastes a picture into a note**, beside `Ctrl+V`, including under
  the Windows Claude Code convention. On WSL2, pictures are read from the
  Windows clipboard through `powershell.exe`; Windows interop must be on. SSH
  picture paste is still not supported.
- **Notification sounds on Windows and WSL** play through PowerShell, with the
  previous silent fallback where PowerShell is unavailable.
- **`Settings › Crown` has a `Learn more…` row** that opens the guided tour.

Neither Windows change was validated on a real Windows host; please report what
you see.

### Changed

- **A sleeping agent no longer holds the shared checkout.** The crown may start
  the next ticket on the checkout once the previous agent is parked; an agent
  that is awake, or still stopping, holds it as before.
- **Terminal history and board columns scroll three rows per wheel notch**,
  instead of five in the terminal.
- **A card's worktree glyph stays grey until the branch has work of its own**,
  and keeps the unmerged colour when a rebase is needed.

### Fixed

- The crown was woken twice for one merge, or once for a merge it had already
  read on the ticket. It hears each merge and each finished turn once.
- The weekly quota warning showed its reset time twice.
- Paste did not reach the search box.

## v0.1.0-beta.14 — 2026-10-27

### Added

- **Pick a release channel in `Settings › About › Release channel`.**
  `Stable` is what the install line and Homebrew give you. `Unstable` gets
  each build before it reaches stable. Switching back to stable never
  installs an older build: yours stays until a newer stable release is out.
  To install from unstable, run
  `curl -fsSL https://mesimon.dev/install.sh | sh -s -- --channel unstable`.
  Homebrew installs follow stable.
- **Press `{` or `}` on a card to read its agent's conversation.** The
  transcript opens under the card on the newest message. `{` and `}` step
  through the messages, `j`, `k` and the mouse wheel scroll the one on show,
  `c` copies it and Esc closes it. Messages that arrive while it is open are
  counted as new.
- **A column can move a merged ticket on.** The column dialog's
  `Branch merged` row names the column a ticket goes to when its branch is
  merged by the merge train, the crown or `m`. On a new board, REVIEW sends
  merged tickets to DONE. On an existing board nothing moves until you set
  the row.
- **The crown can send a Claude agent's plan back with words.** It types
  into the plan dialog's `Tell Claude what to change` row, as you would, and
  the card shows `♛ sent plan back`. It stops without typing more when you
  are attached to that agent's pane, the field already holds words, or the
  plan changes. A plan beyond the ticket's brief is still yours to answer.
- **The crown can hold a ticket out of the merge train to review it.** The
  train neither merges that ticket nor asks it to rebase until the crown
  hands it back. Press `t` on the ticket's page to hand it back yourself. The
  crown never hands back a ticket you held, and under `Crown mode`
  `supervised` the hand-back is yours.
- **The crown can read how full an agent's context is and what the agent is
  doing.** `Settings › Crown › Reads context` (on by default) gives it each
  agent's context fill. `Settings › Crown › Reads cost` (off by default)
  gives it the ticket's estimated cost. `Settings › Crown › Samples agents`
  (on by default) lets it read an agent it started: how long its turn has
  run, its current and recent tools, its last text and the last rows of its
  pane. An agent you started is never read.
- **The crown can say how long it expects an agent's turn to take, and is
  told once when the turn runs past it.** Nothing is stopped or moved.
- **Remote Control shows a ticket's open terminal on its card.** The mark
  spins while a command runs in it.

### Changed

- **A tier's model is picked from a list.** In `Settings › Agents › Tiers`,
  the Model row steps through `default` and the models your Claude Code or
  Codex install lists, with `h`, `l` or Enter, and saves at once. Press `i`
  to type a name the list lacks.
- **Where new tickets work is set per column.** The column dialog's
  `Workspace` row shows only while `Filed here` is on. The `Worktrees`
  switch in `Settings › Behaviour` is gone. Columns keep their current
  choice, and existing tickets keep their workspace.
- **`Settings › Behaviour › Reviewed pull requests` shows only while
  `Merge into` is `pull requests`.** Your choice is kept while the row is
  hidden.
- **The board does not type into an agent's pane while you have it open.**
  The crown's words, a queued prompt and the crown's answers to a dialog
  wait until you leave the pane. A queued prompt and the crown's wake also go
  once you have been idle in the pane for ten minutes.
- **Words the board sends at launch are never sent together with a draft you
  typed.** They wait until the agent's box is empty, and a prompt you send
  first replaces them. A prompt sent before a new agent's box is drawn waits
  for the box instead of being left unsent.
- **A turn that ends with one of your Claude Code hooks still running shows
  as background work** until the hook finishes, for up to ten minutes. The
  ticket does not move and the crown is not told the turn ended until then.
- **Remote Control's tab bar marks the open tab** with a filled pill and a
  heavier label.

### Fixed

- **Remote Control no longer stays on `Loading board…` on a large board.**
  Long plans are shortened, and if cards still have to be left out, the page
  says how many.
- **Refusing a plan or a question in the agent's pane clears needs-you at
  once.** Before, the card stayed at needs-you until the turn ended.
- **An agent stopped on a plan or a question keeps its dialog after the
  board restarts**, so the crown can still read and answer it.
- **Agents keep their mesimon tools after you update the board.** A call
  that needs the newer tools is refused before it does anything, with words
  saying to sleep and wake the agent from its card.
- **A `U` reload no longer types a terminal colour reply into the board.**
  Before, it could open a rename on a card and fill it with that text.
- **The ticket page's notes list scrolls.** The sessions and the NOTES
  heading stay in place, and `↑ N above` and `↓ N below` say what is out of
  view.
- **A failed attach no longer blocks every later Enter with
  `another session is focused`.** Codex agents also start without Codex's
  own update prompt, which stopped them from connecting.
- **The Mac stays awake while an agent's background tasks run.** Before,
  keep-awake let go after ten minutes of a background command.
- **A column's sleep timer parks an idle Codex agent.** Before, Codex's own
  process was taken for another owner of the conversation, and the agent
  stayed awake.
- **A merged ticket's page no longer shows `auto-merge ∙ off`**, and `t`
  does nothing there.
- **`u` no longer undoes an archive from inside a settings dialog**, and the
  tier page keeps its `i` hint.
- **On Linux with a tmux older than 3.6, an agent that exits right after it
  starts is seen as exited.** Before, the board could keep it as alive.

## v0.1.0-beta.13 — 2026-10-23

### Added

- **A card shows when its agent is compacting its conversation.** The card's
  mark turns to a slow pulse and its activity row reads `compacting context`.
  A compaction no longer moves the ticket or wakes the crown as if a turn had
  ended.
- **The header's linked-boards count can be selected.** Step onto it with
  `h` and `l`, or click it, and press Enter to open Reaches boards. Esc
  returns to the header.
- **`mesimon doctor` says which color range the board uses, and why.**

### Changed

- **Prompts and asks up to 32 KiB arrive whole.** Before, words past 4 KiB
  were cut without notice. A longer prompt is refused with its size. From
  Remote Control while the terminal is away, the limit is 16 KiB, and the
  phone says how much to cut and keeps the draft.
- **Pull request news shows on the card within seconds.** A pull request an
  agent opens, or one named under a ticket's Summary, is read right away
  instead of within the minute. For three minutes after news on a pull
  request, it is read every 15 seconds.
- **A deployment never moves a ticket back to an earlier environment's
  column.** With several environment columns, the ticket goes to the
  right-most column its merge reached.
- **The board no longer freezes while the daemon is slow.** A moved card, a
  tag or a tier change is drawn at once. A key that changes a setting waits
  up to 10 seconds for the board, and then reads
  `daemon slow ∙ the board is behind ∙ nothing sent`.
- **Ghostty, kitty, WezTerm, cmux and newer Terminal.app windows get full
  color** without setting `COLORTERM`. Before, they could fall back to 256
  or 16 colors, which flattened the theme.

### Fixed

- **Installing on macOS no longer hangs in Terminal.app or cmux.** The
  installer prints its picture and next steps, and the intro plays on your
  first board, where Ctrl+C ends it. If you saw the intro before, it plays
  once more.
- **Terminal.app:** `Shift+Enter` works on the board and in agent panes, a
  card's title keeps its colors after the cursor leaves it, the ticket
  description bar and the mascot draw without gaps, and the status line
  hints `Ctrl+]` to detach, since `Ctrl+5` sends nothing there. Progress
  underlines are plain in Terminal.app.
- **A `/compact` sent from the board is no longer shown as unsent**, and
  pressing Esc out of a compaction ends it on the card. Prompts sent during a
  compaction wait for it to finish.
- **A queued prompt is sent after a turn that ended in an API error.**
  Before, the card read `after its turn` and the prompt never went. A turn
  that ended on a usage limit still holds it.
- **Send now into a working Codex agent no longer reports
  `the agent is waiting on you` when nothing waits,** and its Enter is no
  longer lost when the board is busy.
- **A card's reply rows and Summary boxes show words, not markdown
  symbols,** and a launch brief no longer shows Claude Code's pasted-text
  wrapper.
- **Remote Control shows why a message was refused while Sent is open.**

## v0.1.0-beta.12 — 2026-10-22

### Added

- **Words that begin with `!` run as a shell command in the agent's Claude
  Code pane.** Send them from the ask field or from Remote Control, as you
  would type `!` in the pane: the command runs in Claude Code's bash mode and
  the agent sees the output. Use it for a step auto mode refuses the agent,
  such as a deploy. It is refused while a draft sits in the agent's own
  prompt box.
- **A raised hand shows in full above the selected card's name.** The whole
  reason is drawn in the needs-you colour and wraps to the screen. After the
  hand is lowered, it stays in a quieter colour for five minutes.

### Changed

- **The idle snake is off by default.** Turn it on with
  `Settings › Behaviour › Snake while idle`. Your earlier setting is not
  carried over, so turn it on again if you had it on.
- **Only you can send a `!` command.** The crown, a linked board and an agent
  cannot send one, and an agent cannot give a ticket a title that begins with
  `!`. A Claude agent is not started on a ticket whose title begins with `!`;
  rename the ticket first.
- **Remote Control cards no longer show `claude · working` and similar
  words.** The card's mark already shows the agent's state. The crown's note
  now sits on the same line as the ticket key.

### Fixed

- **The update check and the installer offer the newest release.** Before,
  a release could be skipped when it was tagged on the same commit as the
  one before it.
- **A raised hand's reason is no longer cut short.** Reasons up to 400
  characters are kept whole.
- **A Codex agent's folder trust question can be accepted from the board
  and from Remote Control.**
- **The crown is told when a pull request on a ticket without an agent is
  merged or its pipeline finishes.** This covers a pull request the crown
  opened itself and named under the ticket's Summary, while
  `Settings › Crown › Watches tickets` is on.

## v0.1.0-beta.11 — 2026-10-21

### Added

- **Remote Control in a browser can send a prompt while the terminal is
  away.** The prompt waits, with `Take back`, until the terminal is reachable
  again, and then joins the agent's queue as a queued prompt from the phone
  would. A sleeping agent, or one replaced since you wrote, refuses it and
  the words come back to the box.

### Changed

- **`/` search matches the words you type, in any case, and searches notes.**
  A word matches as written instead of as scattered letters (`'word` keeps
  the loose match). A ticket also matches when one line of its notes holds
  the whole query; that line shows under the row with the match lit.
- **The board header counts linked boards**, and names one only while the
  crowns are exchanging a message with it.

### Fixed

- **A message to an agent that is just starting no longer gets pasted into
  its box.** Queued prompts and the crown's messages now wait until
  the agent can take them.
- **The crown no longer tries to start an agent its message already woke.**

## v0.1.0-beta.10 — 2026-10-19

### Added

- **Two boards on one machine can have their crowns talk to each other.**
  `Settings › Crown › Reaches boards` links this board with another open
  board, or one you name by folder; a link works both ways. The board
  header names each linked board and lights it when the crowns exchange a
  message.
- **Pull requests a ticket mentions show on its card, including ones its
  agent reviewed.** An address under a note's `Summary` heading, or one the
  agent opened, reviewed or commented on with `gh` or `glab`, is shown on the
  card and the ticket page and marked as reviewed. A reviewed pull request
  never holds a merge or a move to DONE. Turn it off with
  `Settings › Behaviour › Reviewed pull requests`.
- **`Settings › Behaviour › Editor` picks the editor `Ctrl+G` opens.** `auto`
  now also finds git's configured editor and VS Code, Cursor, Zed or Sublime,
  and the board says where the note went while a window editor has it open.
- **A short welcome animation plays once per machine**, after the installer
  finishes or before the first board opens. Any key skips it.

### Changed

- **Ticket Snake is now a screensaver, and the games menu is gone.** After an
  hour with no key or click on a board where no ticket needs you, the snake
  plays itself; `Esc` stops it and `Ctrl+G` lets you take over. Board Breaker
  is removed. Turn it off with `Settings › Behaviour › Snake while idle`.
- **A raised hand's reason shows under the card's title**, in the needs-you
  colour, on every card with a raised hand.
- **A raised hand comes down when someone deals with the agent**: when you
  enter or leave its pane, or when you or the crown put it to sleep. A
  sleep the board does on its own keeps the hand up.
- **The crown raises its hand for anything only you can do**, instead of
  writing it in its pane where the board does not show it.
- **Remote Control cards follow the board's card layout**, and a narrow card
  moves a whole word to the next line instead of splitting it.

### Fixed

- **Picking a theme for `dark and light terminals` no longer erases your
  separate dark and light picks**, and a later pick for one ground is the
  one worn. The theme picker opens on the theme in use.
- **A parked card with a finished checklist no longer draws an underline.**

## v0.1.0-beta.9 — 2026-10-18

### Added

- **`mesimon doctor` lists the daemon's slow turns.** The daemon section shows
  up to three recent slow turns from the last day, newest first, each with
  what the daemon was doing and how long it took. A board that read
  `daemon slow` waited on one of them.

### Changed

- **The board keeps working while the daemon is slow.** When the daemon takes
  more than 10 seconds to answer, the status row reads `daemon slow` with what
  the daemon was last doing, the board keeps drawing, and it reconnects in the
  background. It used to read `daemon unreachable` and freeze for 30 seconds
  or more.
- **A busy machine no longer stalls the daemon.** Everything the daemon reads
  from tmux and the process table each tick now runs beside its main thread
  instead of in its way, so a video call or a build on the same machine no
  longer holds up the board, Remote Control or the agents' progress. In the
  test that reproduces it, a tmux that answers 2 seconds late leaves board
  requests under half a second where they timed out before.

## v0.1.0-beta.8 — 2026-10-18

### Added

- **Pictures can go with the words you send an agent.** In the ask field
  (`Shift+Enter` on a ticket), `Ctrl+V` pastes a picture from the clipboard
  as `[Image #N]`; on Remote Control, the composer's picture button or a
  pasted image does the same. The picture is kept with the ticket like a
  note's. A column's ask takes no picture.
- **Claude Code's "trust this folder?" question can be answered from the
  board and from Remote Control.** The card reads `trust folder? ∙ w
  confirm`, and the ticket's first prompt waits until the folder is
  trusted instead of being dropped.
- **Codex questions and approvals show on Remote Control**, where you can
  answer them. The crown can answer a Codex question or accept its plan;
  a permission stays yours.
- **Plan mode works on a Codex start.** `Ctrl+P` starts or wakes a Codex
  agent in plan mode, and your words are sent once Codex is planning.
- **A column can collapse only while it is empty.** The column dialog's
  **Collapsed** row cycles `off`, `always` and `when empty`.
- **Settings › About** shows the version and opens the project page.

### Changed

- **Setup is shorter.** Each page shows a still preview of one card instead
  of a moving board, and recommended answers are marked `(recommended)`.
  "How you work" adds **I'm not sure**, which merges straight into main.
  The board page appears only for pull requests, and the Agents and Brief
  pages are gone: every new board gives its agents every board tool, and
  the README shows the agent brief word for word. `q` or `Esc` leaves Setup
  on any page with nothing applied (it asks again the next time), `s` skips
  a page, and `Ctrl+C` quits.
- **The board loads faster on boards with many archived tickets.** Archived
  tickets are fetched only when the Archived tickets list, the picker or an
  archived ticket's page needs them.
- **Words sent to a running Codex agent go into its current turn**, as
  Codex's own steer does, instead of waiting for the turn to end.
- **Sleep after works on Codex columns**, and words not yet pasted into a
  Codex agent survive a mesimon restart.

### Fixed

- **Pairing no longer hangs on "Pairing…" in a browser that was paired
  before.** When Remote Control no longer knows the browser's saved
  pairing, the page drops it and pairs with the new code. A browser whose
  board is only offline keeps its pairing.
- **A Codex agent no longer stays "working" after its turn ended.** A card
  that spun and read "replying" for an hour now goes idle, and a phone
  prompt waiting for it is sent.
- **A Codex sub-agent keeps its ticket's agent busy until it is idle.**
- **Moving the mouse across the board no longer redraws it once per cell.**

## v0.1.0-beta.7 — 2026-10-17

### Added

- **Setup asks a new board how you work.** The first time mesimon opens a
  folder, a few pages ask whether you merge into main or use pull requests,
  which columns the board starts with, whether each ticket gets a worktree
  and what an agent may do on its card; a practice board shows each answer.
  `s` keeps a page's default, `Esc` keeps the defaults for the rest, and
  every answer is a setting afterwards.
- **Cards moved by an agent or a rule play their move.** The card fades out,
  a grey trail runs to its new place, and its glyph stays bold until the
  cursor rests on it. Your own moves do not play. **Settings › Appearance ›
  Card moves** turns it off.
- **Games while agents work.** `Ctrl+G` on the board, or **Games** in the Esc
  menu, opens Board Breaker (`1`) or Ticket Snake (`2`) in the empty space
  around the cards. The board keeps updating underneath, and `Esc` returns
  to it.
- **A card says what the merge train does after the agent's turn.** While
  the agent is still working, the card reads `rebase ask ∙ after its turn`
  or `auto-merge ∙ after its turn`.

### Changed

- **The agent brief is on by default.** Boards that never chose now send it
  too; turning it off in **Settings › Agents › Agent brief** keeps it off.
  The header chip that offered it is gone.
- **An open card reads top to bottom in one order:** what waits on you, the
  agent's reply, the checklist, the current step, other sessions, then the
  merge train or pull request, then tags and key. The merge train's request
  no longer sits on the top row, where a queued message could hide it.
- **A Summary note reaches the card as its checkboxes only.** Plain lines
  under a `Summary` heading stay in the note.
- **The links list (`Ctrl+K`) shows the newest first**, the agent's latest
  words at the top, with each linked ticket's key in its own column; picking
  one flashes its card.
- **The board says "merge train" wherever it said "train".**
- **The tag bar is one cell wide** unless some ticket on the board has two
  tags.
- **A card whose cost cannot be priced shows `?`** instead of `unpriced`.

### Fixed

- **A Codex session that stops at a trust dialog now says so.** Its card
  reads `TRUST` and asks you to open the pane. Ticket worktrees now reuse
  the trust you gave the main checkout, so most never ask; mesimon neither
  answers the dialog nor edits your Codex settings.
- **Codex tickets show cost estimates**, and columns that put idle agents to
  sleep now include Codex sessions.
- **Remote Control keeps following a Codex conversation** after it is
  continued.
- **A Codex agent working through an update (`U`) stays marked as working**
  instead of turning grey until its next change.

## v0.1.0-beta.6 — 2026-10-15

### Compatibility

- **`columns.toml` moves to schema 8.** An older build leaves the file
  untouched and does not write to it until the newer build is back.

### Added

- **A board can merge through pull requests.** Set **Settings › Behaviour ›
  Merge into** to `pull requests` and the board reads GitHub or GitLab
  through the `gh` or `glab` you are signed in to; it never opens, merges or
  comments on a pull request. The default stays `main`, where nothing changes.
- **Cards and ticket pages show each pull request and its pipeline.** One
  glyph per pull request says open, running, waiting on a manual job, passed,
  failed, merged, deployed or closed. `Ctrl+H` lists them with reviews and
  deployments, `Ctrl+K` opens one, and **Settings › Appearance › Pull
  requests on cards** sets when the card line shows.
- **Columns can follow the forge.** In a column's settings, **Moves in when**
  moves a ticket in when its pull request opens, passes, merges or is
  deployed to an environment you name, and **Needs passed pipeline** holds
  out a ticket whose pipeline failed or still runs.
- **The top row names the board's workflow** (`∙ train`, `∙ pull requests`
  or `∙ pull requests offline`) and brightens when it acts. Select it and
  press Enter to change **Merge into**.
- **A guided tour.** **Guided tour** in the Esc menu plays each move on a
  practice board, where you can try the keys yourself.
- **A column can refuse new tickets.** **Filed here** in a column's
  settings turns it off; `o` there opens the composer in the nearest column
  that takes them. IN PROGRESS and REVIEW start this way on new boards.
- **Fetch from the remote** in **Settings › Behaviour** fetches every 1, 5
  or 15 minutes, per board or for the machine.
- **When the board does not move a card, the ticket page says why** in grey
  under the branch, for example `held: pipeline running — before REVIEW`.
- **Remote Control can archive a ticket** from the card sheet, with Restore
  on the toast that follows.

### Changed

- **A usage limit now needs you.** An agent stopped on its plan's limit turns
  the card to needs-you and notifies you, and it no longer holds its seat:
  you can sleep it, and the merge train passes it.
- **What the crown and an agent said to each other shows under the card's
  title**, in the crown's colour, until you rest on the card.
- **The column settings dialog is laid out like the Settings page**, with
  rows under NEW TICKETS, COMING IN and GOING OUT. `Entry needs every summary
  box ticked` is now **Needs boxes ticked**, and `Sleep idle agents` is
  **Sleep after**.
- **Settings shows this board's values in either scope**, and `b` on the
  Theme page switches between the machine's theme and this board's.
- **Remote Control opens on the Now list**, and Back on a ticket returns to
  the list instead of closing the app.

### Fixed

- **A branch rebased before its first commit no longer reads as merged.**
- **A worktree that cannot be made says why** on the card, for example `no
  commits on main yet`, and a crown that asked for it is told.
- **A board stopped while making a worktree** no longer refuses every later
  start on that ticket.
- **A card's preview keeps the agent's last words** through a long tool run,
  instead of falling back to the prompt.
- **On macOS, the input-source indicator no longer follows the board's
  spinner.**
- **A long row in a list dialog reads in full** above the footer while the
  cursor is on it.

## v0.1.0-beta.5 — 2026-10-12

### Compatibility

- **`columns.toml` moves to schema 7.** An older build leaves the file
  untouched and does not write to it until the newer build is back.

### Added

- **A column can refuse tickets whose `Summary` has an unticked box.** In a
  column's settings, `Entry needs every summary box ticked` holds such a
  ticket at the column's door and keeps it from being archived from there.
  It is off on every column, DONE included.

### Changed

- **An unticked `Summary` box no longer blocks archiving** unless the
  ticket's column has `Entry needs every summary box ticked` turned on.
- **The crown watches tickets by default.** Settings › Crown › `Watches
  tickets` is now on, including on boards that never changed it; a board
  where you turned it off keeps it off.
- **Words the crown leaves for a ticket it watches are sent to that ticket's
  agent** as they are for an agent the crown started under autonomous mode,
  instead of waiting for your `^y`. Words still waiting when the watch ends
  come back to you. Questions, plans and parking stay yours.
- **Agents' `Summary` checklists name stages of the work and tick them as
  they land.** A finished ticket no longer keeps a box for the merge or
  another step the board does by itself.

### Fixed

- **A card no longer reads `interrupted` while the model thinks for more than
  a minute after a tool call.**
- **A lead agent waiting on long-running subagents stays working** instead of
  being parked after ten minutes and moved to REVIEW.
- **After a daemon restart, the crown is no longer told an agent finished its
  turn while the agent is still thinking.**
- **Claude Code's automatic compaction of an idle session is no longer read
  as a turn.** The ticket stays in its column and the card keeps the last
  reply.
- **The archive offer's disk figure counts only space the removal frees.** On
  macOS a worktree whose build output was cloned from the checkout was
  counted at the full clone size, tens of GB too high.
- **A card's new reply no longer flashes before its fade-in starts.**

## v0.1.0-beta.4 — 2026-10-10

### Added

- **The board works with the mouse.** Click a card, a column header, a list
  row or a key hint to select or press it; clicking the selected item again
  opens it, so a double-click opens a card's page. The wheel scrolls the
  column or list under the pointer, a click outside a dialog closes it, and
  dragging over text copies it when you let go. Rest the pointer on a card to
  open it with its latest reply. Settings › Behaviour › `Mouse` turns this off
  and gives the terminal its own text selection back.
- **A card shows its agent's new reply on a line under the title** until you
  move the cursor onto the card. Settings › Appearance › `New replies` turns
  it off.
- **Settings › Agents › `Crown watches tickets` lets the crown wait on a
  ticket you started.** Off by default. When on, the crown hears when that
  ticket's agent finishes a turn, raises its hand or is merged; the agent is
  sent nothing, and its questions and plans stay yours.
- **In Remote Control, the composer on a ticket with no agent, or a parked
  one, starts or wakes the agent with what you typed.**
- **In Remote Control, plain web addresses in a conversation are links, and
  each code block has a Copy button.**
- **In Remote Control, a new ticket can carry pictures while the terminal is
  away.** The ticket waits on the page and is sent when the terminal is back.

### Changed

- **Settings is one dialog.** The sections (Theme, Appearance, Notifications,
  Behaviour, Agents, Crown, Terminal, Usage) are listed on the left and the
  selected section's page is on the right; `enter` or `l` steps into a page,
  `esc` or `h` steps out, and `,` opens Settings from the board or a ticket
  page. Theme shows a preview of the board in the highlighted theme. Usage
  has moved from the menu to Settings › Usage, where `r` reads it again. The
  Follow-ups and Default column rows are gone from Settings; a value a board
  already holds keeps applying.
- **A ticket whose `Summary` has an unticked box cannot be archived** and is
  left out of the archive offer. Tick the box or remove it to archive the
  ticket.

### Fixed

- **A ticket's brief is no longer lost when the daemon restarts just after
  its agent launches.** The brief is kept and sent again once the agent is
  at its prompt; if it cannot be sent, the card shows `brief not sent` with
  the resend. The crown is not told such a worker has finished.
- **The crown's lightning now strikes a card when the crown watches it or
  puts its agent to sleep.** Before, the bolt was skipped unless something
  else on the board changed at the same moment.
- **A card shows its agent as working while a `!` shell command runs in
  Claude Code,** and the session is not put to sleep under it.
- **In Remote Control, swiping sideways on a conversation reaches the notes,**
  and the conversation no longer scrolls sideways on a phone.
- **In Remote Control, the connection status reads `connecting` during a
  retry** and reports the terminal or relay as unreachable only after two
  failed attempts.
- **On iOS, no empty band shows above the Remote Control keyboard.**

## v0.1.0-beta.3 — 2026-10-08

### Added

- **A note section headed `Summary` is the ticket's checklist on the board.**
  The card wears its task boxes as an underline, as far along as they are
  ticked, and `ctrl-j` lists every row: `space` ticks a box, `enter` opens
  the link in the line or the note at that line, `a` asks the agent about
  it, `c` copies it. Settings › Appearance › `Summary on cards` chooses
  `full`, `hover` (the selected card only) or `none`.
- **`mesimon ticket create` files a ticket from the shell.** It takes the
  column, the title, a description (or `-` for stdin) and tags, starts the
  board's daemon when none is running, and prints the new key;
  `docs/USING.md` has the command and two cautions.
- **Remote Control shows your boards while the terminal is away.** The
  phone reads the board, the notes and the latest conversations as they were
  last sent, marked `As of` that time; turning Remote Control off for a board
  empties that copy.
- **`m` on a board card opens the merge dialog** the ticket page has, with
  the same stages and refusals.

### Changed

- **Remote Control's ticket page is built for a phone.** The conversation
  takes the screen, with three or more tool steps in a row folded to one
  line, and a permission, question or plan waiting on you is its last row.
  Swipe left for the description and each note; the composer is one line
  until you type, and Settings › **Terminal screen switch** puts the **Raw**
  switch back.

### Fixed

- **On iOS Safari, opening the keyboard in Remote Control no longer pushes
  the page out of view.**
- **Remote Control's drawer lists the paired boards as soon as it opens.**
- **An agent started before an update can still file tickets after it.**
- **In a list dialog, the selected row's cut-off text scrolls into view,** as
  a card title does.

## v0.1.0-beta.2 — 2026-10-07

### Added

- **The Esc menu offers `Restart the private tmux server`** when macOS has
  cut the board's sessions off from the folder the repository is in. The
  advisory row says so, `mesimon doctor` prints a `private server` line with
  the same repair, and the restart parks every session and wakes it back.
- **Settings › Notifications has an `Agents the crown started` row.** By
  default a finished turn, a question, a plan or a raised hand from an agent
  the crown started goes to the crown and is marked on the card without a
  banner; switch the row to hear them too. A permission prompt always
  reaches you.
- **The Esc menu's `Archive N finished tickets` row says how much disk it
  frees.** Only the worktrees the archive removes are counted.

### Changed

- **On macOS the private tmux server now answers to macOS for itself.** The
  first agent you start after this update may ask once whether `mesimon-tmux`
  may access your Documents, Desktop or Downloads folder; allow it.
- **A finished turn the merge train will take is announced once, when the
  train is done with it.** You no longer get a `turn finished` banner and then
  a merged one for the same turn.
- **The git screen opens on push / pull when the checkout has no changes.**
  Tab still goes to the files view.
- **On the board's top row, `h` and `l` past the last mark step down onto the
  column under it** instead of stopping.
- **An open board asks the daemon for one snapshot per change, not three.**
  Notifications and keep-awake read the board the screen already has.

### Fixed

- **Agents no longer die at launch with `Operation not permitted`** days
  after the terminal that first opened the board has quit, and agents in
  worktrees can commit again.
- **On Team and Enterprise accounts, a card no longer keeps spinning** after
  a background command or watch ended in the middle of a turn.
- **`Ctrl+X` in the tag picker's name field no longer types an `x`.**
- **A note you just edited reads `edited by you just now`,** not `now ago`.

## v0.1.0-beta.1 — 2026-10-06

### Added

- **mesimon is in beta.**
- **Remote Control is in every build.** Press Esc and open `Remote Control`;
  it no longer needs `MESIMON_MESOPHON=1` at startup.
- **The board header's `remote` mark opens Remote Control.** `k` above the
  top row reaches the header, `h` and `l` select the mark, and Enter opens the
  dialog. Esc from it goes back to the mark.
- **Remote Control can forget one board on a phone.** Open the board picker
  under the board's name, press the bin beside a board, then `Forget`. The
  other boards stay paired. A board whose computer still runs keeps listing
  the phone until you revoke it there.
- **Settings › Notifications has a `Delivered by` row.** `mesimon` posts the
  banner with the mascot; `your terminal` lets iTerm2, kitty, WezTerm or
  Ghostty post it instead, so a managed Mac has no app of mesimon's to ask
  about. In other terminals `your terminal` shows no banner; sounds play
  either way.

### Changed

- **`c` copies the ticket's id; press it again for its title, and a third
  time for both.** It works on the board and on a ticket page, and no longer
  starts an agent: Enter on a ticket you just created starts one, and on a
  ticket page Enter on `+ agent session` starts one and Enter on a sleeping
  session wakes it.
- **The Esc menu's `Sharing` row is `Remote Control`,** and it opens Remote
  Control's dialog directly: `Sign in`, `Enable`, `Pair a browser` and your
  paired devices are its rows, with `Signed in as …` above them. The footer
  reads `REMOTE CONTROL` there, and `mesimon mesophon setup` names the same
  path.

## v0.1.0-alpha.40 — 2026-10-05

### Added

- **Remote Control's New ticket sheet takes pictures in Details.** Paste a
  picture or use the picture bar, as in a note. The pictures are kept with the
  ticket once it is created.
- **Remote Control's Now page lists tickets created in the last hour under
  `Recently created`**, newest first, while no agent works on them.

### Changed

- **In Remote Control's Sent, a ticket that landed shows as its board card,**
  with its current column, tags and agent. An archived ticket reads
  `Archived`; one no longer on the board keeps the words it was sent with.

### Fixed

- **On a Claude Team or Enterprise account, the ticket page shows the agent's
  conversation again.** It read "it left no transcript", and the ticket's
  token usage was not counted.
- **A ticket moves on when its agent finishes a turn while mesimon restarts
  or updates.** It could stay in IN PROGRESS after the turn had ended.
- **On the phone, Back closes a ticket that opened by itself** (at launch,
  after a board switch or from a notification) instead of leaving Remote
  Control.

## v0.1.0-alpha.39 — 2026-10-05

### Added

- **Remote Control picks the agent tier when it starts an agent or sends a
  prompt.** The start sheet lists the board's tiers with the ticket's own
  selected, and the composer offers them beside Queue and Steer. A running
  agent switches tier when it next goes idle, and the prompt waits until then.
- **Remote Control shows whether a ticket has its own worktree, and can set
  its workspace.** The ticket page shows the branch; the card sheet's
  Workspace choice sets Shared checkout or Own worktree while the ticket can
  still change it, and says why once it cannot.
- **The board's header reads `remote` while Remote Control is on, and
  `remote offline` while the board cannot reach the relay.** Paired phones
  cannot see the board while it reads `remote offline`.

### Changed

- **Remote Control signs in with a license key.** `Sign in` (Esc → Sharing →
  Remote Control) opens a `LICENSE KEY` dialog with `Get a license key` under
  the field; once signed in, `Signed in as …` opens it again with `New license
  key` and `Sign out`. The `Access code` and `Enter a code` rows are gone.
- **Remote Control shows one `Reconnecting` line with a spinner while the
  board is out of reach**, in place of a banner that switched between
  connecting and disconnected every few seconds.
- **On the phone, a press on a ticket's title renames it;** the pencil is
  gone. In Sent, a landed ticket opens from its bubble, and the Open link is
  gone.

### Fixed

- **On a Claude Team or Enterprise account, cards follow the agent from its
  first prompt.** Claude Code there keeps its hook events from a person's
  plugins, so cards read `starting up` and `brief not sent` while the agent
  worked, and Shift+Enter sent the brief a second time. The plugin now reports
  those sessions from Claude Code's own events and still carries prompts,
  answers and the board's tools, one hook reports permission requests so the
  phone and the terminal can both answer them, a brief the agent already has
  is never sent again, and `mesimon doctor` says when this applies.
- **Remote Control reconnects by itself after the Mac sleeps.** The board
  could stay out of reach of every paired phone until mesimon restarted.
- **A restart while the merge train waits for a rebase keeps it waiting.** It
  had asked the next REVIEW ticket to rebase onto the same tip.
- **A card no longer stays on a question for fifteen minutes after the agent
  finished its turn.** This happened when the question never appeared in the
  agent's conversation.

## v0.1.0-alpha.38 — 2026-10-03

### Added

- **A `.mesimon-worktree-init.sh` at your repository's root runs in each new
  worktree before its agent starts**, so a worktree can begin with its build
  cache seeded or its dependencies installed. The agent starts anyway; the
  ticket page reads `init script running`, then `init failed ∙ exit 2` or
  `init timed out` (after ten minutes) beside the branch if it went wrong.
- **Remote Control reads the agent's conversation** on the ticket page: your
  prompts, the agent's replies and progress notes, and one line per tool
  call, formatted as the desk formats them. Scroll up for older pages; Raw in
  the panel's corner shows the screen as before.
- **Remote Control can add pictures to a note**, picked or pasted, and keeps
  them with the ticket as the desk does.
- **Remote Control marks the ticket that wears the crown** with `♛` before
  its title, and a ticket the crown changed in the last hour says what it did
  (`♛ moved · 2m`).
- **On the phone, a swipe across the Board steps to the next or previous
  column**, and a swipe dismisses a banner or a toast.

### Changed

- **Appearance opens on this board's settings**, and its Theme row picks one
  theme for dark and light terminals by default (Tab still picks each
  separately). The `follow the OS appearance` row is gone: two different themes
  are what makes the board follow the OS. Notifications is now its own row in
  Settings.
- **Remote Control's ticket page lists only the latest note past two;** All
  opens every note in a sheet. The description has no heading, and a press
  opens it whole.

### Fixed

- **A permission request stays answerable from the phone until it is
  answered**, including after the page slept and reconnected. It had lost its
  buttons after about a minute while the ticket still read needs-you.
- **A phone adding pictures can no longer make the desk's own picture saves
  fail.**

## v0.1.0-alpha.37 — 2026-10-03

### Added

- **The crown answers a worker's question and accepts its plan.** A question
  or a plan from an agent the crown started wakes the crown, which answers it,
  including a dialog of up to four questions and questions with several
  choices; the card reads `♛ answered` or `♛ accepted plan`. Questions about
  secrets, permissions, sign-in, anything destructive or beyond the ticket's
  brief are left to you, and so is every question from an agent you started.
  `Settings › Agents › Crown mode` set to `supervised` keeps every question
  and plan for you.
- **The crown merges a worker's branch where auto merge will not.** When auto
  merge is off, the ticket was taken off it with `t`, or its column does not
  merge, the crown merges the branch itself (the same fast-forward `m` makes)
  and the worker is told; the card reads `♛ merged`. The crown is told who
  merges each branch: auto merge, itself, or you. Under `supervised` it raises
  its hand and leaves the merge to you.
- **The crown's words can reach a working agent at once**, the way your own
  `now` and `immediately` sends do, instead of waiting for the agent's turn to
  end. Not while the agent is at a dialog.
- **Send a prompt `immediately` to a working Claude agent.** Shift+Tab on the
  ticket page's composer cycles `now`, `queued` and `immediately`.
  `immediately` uses Claude Code's own send-now: the agent reads your words
  before its running command ends, and the command keeps running in the
  background. Codex has no such send.
- **Remote Control answers a dialog of several questions, or a several-choice
  question, from the ticket's card.** Every question is drawn, and one Submit
  sends them all. A question that mixes ticks with typed words is still
  answered in the pane.
- **Tiers take a description** (`Settings › Agents › Tiers`, up to 300
  bytes): when to use the tier, in your words. The crown reads them to pick a
  tier for each ticket it files or starts and says which it chose in the
  brief. A ticket you started keeps your tier.
- **The crown can read a picture on another ticket.**

### Changed

- **On Claude Code 2.1.287 or newer, mesimon talks to Claude through a plugin
  instead of typing into its pane.** Prompts, briefs and answers from the
  phone or the crown reach Claude whole, as your own words, the moment they
  are sent; a prompt sent during a turn waits and runs as its own turn; a
  question's answer lands straight in the dialog. Nothing is installed in
  your Claude Code configuration: mesimon keeps the plugin in its own state
  directory and passes it to each session it starts. Older Claude Code and
  Codex work as before, and if Claude Code refuses the plugin, sessions start
  the old way on their own; `mesimon doctor` says which way sessions start.
  Still typed: slash commands, a plan's accept (Enter on its first row) and a
  question refused from the phone (Escape). Sessions started by an earlier
  build switch at their next sleep and wake.
- **A ticket's cost on the plugin comes from Claude Code's own count of each
  turn**, subagents included, and the quota line's 5-hour and weekly windows
  refresh at the end of every turn.
- **One `Crown mode` row replaces `Crown sends its asks` and `Crown answers
  questions`.** `Settings › Agents › Crown mode` is `autonomous` by default,
  on new and existing boards: the crown's asks reach the agents it started
  without your `^y`, and it answers their questions and accepts their plans.
  `supervised` keeps all of that for you. The crown's rows now sit under a
  `Crown` heading.
- **The crown archives tickets only if you allow it.** `Settings › Agents ›
  Crown archives tickets` is off by default; while off, the crown moves a
  finished ticket to DONE and its merged worktree stays until you archive it.
- **The crown chooses each ticket's workspace on purpose**, a worktree or the
  shared checkout, and is refused the shared checkout while another ticket's
  agent holds it. It can also wake an agent it parked (`♛ woken`).
- **The crown is woken more precisely:** when a worker finishes a turn with
  nothing to merge; after a merge, only once the worker has read the merged
  notice; and after a daemon restart, for what happened while the daemon was
  down (the line says `after a restart`).
- **A worker idle with background tasks is left to its work.** Your words and
  the crown's still reach it, the card reads `idle ∙ 3 tasks ∙ 2h`, and after
  30 minutes the crown is told once. Nothing merges, parks or ends that
  worker by time.
- **Pressing `m` on a ticket whose agent the crown started tells the agent in
  the same step**, where `Auto merge tells the agent after a merge` is on:
  the dialog closes with `merged ∙ its agent was told` and offers no second
  press. A ticket whose agent you started keeps the two presses.
- **New machine defaults: the terminal tab, notifications and following the
  OS appearance are on.** The tab title reads `mesimon ∙ <project>`; iTerm2
  also colours the whole tab while a ticket needs you and shows the theme
  colour, the subtitle and the mascot icon. The progress ring stays off. A
  machine that already saved its settings keeps them; each row is in
  `Settings › Terminal`, `Notifications` and `Appearance`.
- **Auto merge is on by default** on a new install. `Settings › Behaviour ›
  Auto merge` turns it off; a machine that already saved it off keeps it off.
- **The board-wide `Sleep idle agents` row is removed.** A column's own `Agent
  behaviour › Sleep idle agents` is now the only idle timer.
- **The ticket page carries `♛` before its title** when it wears the crown,
  and no longer explains the crown in its rows or its footer.
- **The ticket page shows its cost only while the cards show cost** (`$`).
- **Remote Control's Now page lists a stopped agent for an hour**, under
  "Recently idle".

### Fixed

- **A new agent's brief is sent only once Claude's input box is on screen.**
  Several agents started at once could get a garbled or unsent brief. If the
  box does not appear within 30 s, the card reads `brief not sent`;
  Shift+Enter on the ticket sends it again.
- **A blank Enter on a ticket whose agent never took a prompt sends the
  brief.** The ask field reads `send the brief`. A blank Enter anywhere else
  says `nothing to send` instead of staying silent.
- **Words queued for an agent stopped on a question are held**, and the card
  says what holds them. `^y` no longer sends them into the question.
- **A phone's question answer reads "Answered." only once Claude confirms
  it**; otherwise it says the keys were sent but not confirmed, and keeps its
  buttons for a retry. Wrapped option labels are read correctly.
- **A queued phone prompt no longer blocks answering that agent's question.**
  Steer and Send now are refused while the agent waits on a dialog, and the
  queued row says who queued it and what holds it.
- **A question asked alongside other tool calls stays answerable** until its
  own call ends.
- **The transcript preview shows the agent's newest words**, including the
  progress notes a Claude 5 model writes between tool calls; it ran one reply
  behind the pane. Private thinking is never shown.
- **A raised hand comes down when the question behind it is answered in the
  pane.** A hand raised with no dialog behind it still stays until you open
  the ticket or send the next prompt.
- **macOS banners wear the mascot on a Mac without terminal-notifier.** A Mac
  that later installs terminal-notifier lists a second "Mesimon" under
  Notifications settings.
- **The write guard also refuses `NotebookEdit`** under `.mesimon` and the
  state directory.
- **Settings' "this board" scope (`b`) no longer carries into Terminal and
  Usage.**

## v0.1.0-alpha.36 — 2026-10-01

### Added

- **The board shows your plan's quota when a window nears its limit.** The
  row above the keys reads, for example, `claude 5h 86% resets 17:50`, using
  the numbers Claude Code's `/usage` and Codex's `/status` report; it stays
  grey and is silent while every window is calm. `Esc › Usage` shows every
  window, its reset time, the reading's age and why a provider has none; `r`
  reads again. `Settings › Usage` chooses near a limit (default), every
  window, each provider's headline, or nothing, plus which windows, when to
  name a reset and which providers to read. For Claude the board runs a
  short `claude -p` that sends no prompt, spends no tokens and saves no
  session. Readings happen only while a board is open, at most once a minute
  after a turn ends or a limit is hit, otherwise every 15 minutes, and are
  shared by every board in `~/.local/state/mesimon/usage.json`.
  `mesimon doctor` prints the last reading.
- **Each ticket shows an estimate of what its agents cost at API prices.**
  The ticket page's facts line reads `∙ $4.20 at API prices`; subagents
  count toward their ticket. A plan subscriber does not pay this amount; it
  is what the same tokens would cost on the API. `$` on the board switches
  every card's corner between its age and its cost (also `Settings › Usage`).
  `Esc › Usage` lists the board's last 24 hours, 7 days and 30 days and its
  costliest tickets; Enter opens one. Codex tickets show tokens instead of a
  price. Counting starts with this version: an older ticket counts only what
  its current sessions' transcripts hold.
- **Tiers can be reordered in Settings.** In the tiers list, `J`/`K` (or
  `Alt+Up`/`Alt+Down`) move the tier under the cursor. A board's own tiers
  are saved in the board; your machine's tiers in `tiers.toml`.

### Changed

- **`Ctrl+N` cycles only the tiers you made, in list order.** Once you have
  tiers, the built-in `claude` and `codex` no longer appear between them; the
  default stays in the ring when it is a built-in, so you can return to it.
  With no tiers of your own, the ring is still `claude` and `codex`. The
  open card names the default tier for a second after `Ctrl+N` lands on it;
  any other tier is named whenever the card is open.

### Fixed

- **Archiving many tickets no longer freezes the board.** Removing their
  worktrees took 4 to 13 seconds and could time out the board's requests; it
  now runs in the background.

## v0.1.0-alpha.35 — 2026-10-01

### Added

- **A column can put its idle agents to sleep.** In a column's settings,
  `Agent behaviour › Sleep idle agents` cycles off, 1, 5, 15 and 60 minutes
  (off by default). A Claude agent on a ticket in that column is put to sleep
  once it has sat idle at its prompt for that long, a woken agent that was
  never prompted included; its conversation is kept and `c` wakes it. An agent
  doing background work or watching a monitor is left alone, and so is one
  whose pane you are typing in. The board-wide timer in `Settings › Agents`
  still applies; whichever timer is due first wins. The check runs every ten
  seconds.
- **The crown can sleep the agents it started, and a sleeping agent frees its
  seat.** A new `sleep_agent` tool, for the crown only, parks an idle agent
  the crown started (conversation kept, `c` wakes it). An agent a person
  started is refused. The crown's start budget now counts only the agents it
  started that are awake, so a parked worker makes room for another start
  without an archive. The crown is also told, on its receipts and on its own
  ticket, that the board wakes it when a worker delivers, merges, answers or
  raises its hand, so it has no reason to poll.
- **The crown can deliver its own asks, if you let it.** `Settings › Agents ›
  Crown sends its asks` (off by default, per board) lets the words the crown
  sends with `ask_agent` reach an agent the crown started as soon as that
  agent is idle, without your `Ctrl+Y`. An ask to an agent a person started
  still waits for `Ctrl+Y`. Words for a sleeping agent wake it and need a free
  seat in the budget. Turning the setting off, or uncrowning, holds whatever
  has not been sent. The card reads `♛ sent` at delivery and the feed logs
  `ask_agent_sent`. With this on, one agent's words reach another agent's
  turn with no person between them.
- **The crown's actions play as lightning.** When the crown moves, starts,
  parks, archives, files or asks on a ticket, a bolt runs from the crown's
  card to that ticket and the title lights for two seconds with the word for
  what was done. A moved card leaves a faded copy where it was while the bolt
  plays, and a worker's delivery or merge strikes the crown's card in return.
  `Settings › Appearance › Crown's actions: lightning / still` turns the
  motion off, per machine. The mono theme draws no bolt.
- **A held ask says it waits on you.** On the cursor card, an ask that waits
  for you reads `T-544 asks ∙ you send` or `agent asked ∙ you send`, with
  `^y send ∙ ^u take back` on the row under it. The ticket page's row reads
  the same.
- **Remote Control renames, moves and tags a ticket.** On the ticket page,
  press the title to rename it (Enter saves, Escape puts it back) and press
  the line under it to pick a column and tags. On a desktop's Board a card
  drags to another column or to another slot in its own. A move obeys the
  DONE gate, and a tag must be one the board already has. Needs a relay
  updated to this release; the hosted relay is.
- **Remote Control reads and edits a ticket's notes.** The ticket page shows
  the description under the title and the other notes as rows. A note opens
  in place, with Previous and Next; Edit opens a sheet, and a phone can add,
  edit and delete notes, never the description. A saved note offers
  `Tell claude` while the agent is awake. A note changed at the terminal
  since you opened it is not overwritten: the page offers `Keep theirs` or
  `Save mine`. Notes you opened stay readable while your terminal is away,
  and an edit made then waits at the relay and lands once. Needs a relay
  updated to this release.

### Changed

- **The `?` overlay lays its key groups side by side.** Each column is as
  wide as its widest line, so a 120-column board shows the overlay in 14 rows
  where it took 20. The `> <` row now reads `move card, stay on original
  column`.
- **A pending archive fades the card.** After the first `a`, the card
  alternates between faded and normal until the second `a` or a cancelling
  key; the ticket page's title row fades the same way. The mono theme holds
  still.
- **A woken agent that has not run yet wears the idle ring** (`◦`) on its
  card, where before it looked like a ticket with no agent.
- **Remote Control's Now and Board draw the same card.** Now's cards carry
  tags and the agent's line as the Board's do, and a needs-you card says
  `needs approval`, `has a plan`, `has a question` or `needs you` on both.
- **Remote Control's settings open in a dialog** from a gear at the sidebar's
  foot; the connection hops are inside it, and the connection pill opens it
  on a phone. The Sent page's tick legend is gone (each tick keeps its word
  as a title), and `Started from this browser` sits on the ticket page's tag
  line.

### Fixed

- **The crown is not woken for a delivery the merge train will land.** It
  hears once, at the merge. If the train gives the ticket up (a rebase that
  left it behind, a refused merge, a disarmed train, the ticket moved off the
  train's columns), the held delivery wakes the crown then. A worker on the
  shared checkout wakes the crown as before.
- **The header's memory chip no longer lands one column to the right** in
  iTerm2, where it could read `0190GiB` for 0.9 GiB after the `☕️` glyph.

## v0.1.0-alpha.34 — 2026-10-01

### Added

- **Nine more themes.** The theme picker adds void, nord, mocha (Catppuccin
  Mocha), tokyo (Tokyo Night), rose (Rosé Pine), gruvbox, ice (dark) and
  latte (Catppuccin Latte), gruvbox-light (light), for fifteen in all. The
  existing six are unchanged.
- **iTerm2's tab can take the theme's colour.** Turn it on in Settings ›
  Terminal › `Tab colour from the theme` (off by default, per machine). The
  tab is painted in the colour of the board's hint line and repainted when
  the theme changes. `Tab colour when needs you` still takes the tab while a
  ticket needs you, then hands it back.
- **The crown is woken when a worker it started is merged.** Merging that
  worker's worktree branch with `m`, the merge train or your own
  `git merge` pastes one line into the crown's session. A merge the crown
  was already told of is not repeated. Workers on the shared checkout have
  no branch and send no merge wake.

## v0.1.0-alpha.33 — 2026-09-30

### Added

- **Teams reaches the hosted relay on port 443.** The relay field is
  prefilled with `relay.mesimon.dev:443`, the port office networks let
  out, and the browser and the wire share it. A Mac that signed in before
  this release keeps using port 8443, which stays open until October 2027;
  sign out and in again to move to 443. A self-hosted relay keeps its own
  port and pin.
- **Access is renewed before the phone is refused.** Inside the last day of
  a hosted-relay grant, mesimon redeems its kept code by itself, so a Mac
  that only uses Remote Control is not refused once a billing period. If
  the relay refuses the phone's mail for a lapsed grant, mesimon renews
  once on that refusal too. A cancelled subscription is not retried after
  the relay says no. Needs a relay updated to this release; an older relay
  keeps the previous behaviour.

### Fixed

- **An archived ticket's sleeping agent no longer holds a crown seat.** The
  crown's `start_agent` refused with "3 of 3 crown-started agents are live"
  after all three tickets had been archived. A seat frees when its agent
  exits or its ticket is archived; restoring the ticket counts it again.

## v0.1.0-alpha.32 — 2026-09-30

### Added

- **The hosted relay needs an access code to sign in.** The sharing dialog
  (Esc → Sharing) has an `Access code` row beside the relay and the display
  name. Enter the code you were given, then `Sign in`. A relay that gates
  registration refuses a sign-in without one and says so under `Sign in`;
  a self-hosted relay ignores an empty field. A Mac that signed in before
  this release keeps its access and needs no code.
- **`Enter a code` under your name takes a later code**, for a renewal or a
  code given to a Mac that signed in earlier. When a Mac's access runs out
  the dialog's title reads `LAPSED`: every board it belongs to still reads
  and syncs in, edits stay on this Mac until a code is entered, a paired
  phone keeps its live view, and a ticket filed from the phone while the
  Mac is away is refused.
- **Remote Control's Start button asks for the first prompt.** Blank starts
  the agent on the ticket's title and description; on a sleeping agent the
  button reads `Wake agent` and wakes it, with the words if any. The
  button is on the ticket page only, no longer on Board cards.
- **The sidebar's board name is a board picker**: press it to switch between
  paired boards or pair another. The `Paired boards` section is gone.

### Changed

- **The relay field is prefilled with `relay.mesimon.dev`**, the hosted
  relay, which needs no pin. A self-hosted relay replaces it with its own
  address, a space and the pin it printed; `Ctrl+U` clears the field.
- **Signing out asks first.** Enter on `Signed in as …` shows `Sign out?`;
  a second Enter signs out, and any other key cancels.
- **The sharing dialog is shorter.** Signed in, the identity is one row; the
  relay and name fields show only while signed out. `Notes: included / kept
  here` is gone and notes always sync (a board already shared without notes
  keeps syncing that way). `Browser access` moved into the Remote Control
  dialog's title (`CONNECTED`, `DISCONNECTED` or `OFF`), and the open board
  no longer repeats under `OTHER BOARDS`. Remote Control is the first row
  under `THIS BOARD`, shown only while signed in.
- **Remote Control's ticket page is shorter**: the agent card under the title
  is gone (the shin beside the title carries the state), and the tags,
  column and key share one line. `+ Add to <column>` shows on hover or
  focus. On a desktop the ticket opens over the board and a press outside
  closes it.
- **Signing in to a relay from an older release**: a relay updated to this
  release answers three new refusals (code required, code invalid, access
  lapsed) that mesimon before alpha.32 reads as `invalid request`. Update
  to see the actual reason.

## v0.1.0-alpha.31 — 2026-09-29

### Added

- **Remote Control (Mesophon) can file a ticket from a paired browser.**
  `New ticket` takes a title, optional details, a column and the board's own
  tags. A filed ticket starts nothing by itself. Each ticket shows a clock
  while it is sealed in the browser, one tick once the relay holds it, and
  two ticks with its key once your terminal has filed it.
- **A ticket filed while your terminal is away waits at the relay** and is
  filed once, when the terminal is back. Until then the browser can unsend
  or edit it. The ticks turn teal when you open the ticket in mesimon or an
  agent starts on it.
- **A paired browser can start an agent on a ticket that has none**, with
  `Start agent` on the ticket page or a Board card. It starts what
  `Shift+Enter` starts, with the ticket's title and description as the
  first prompt. It is refused when the ticket already has an agent, a
  start is already on its way, or the ticket came from an import or a
  teammate.
- **Remote Control's dialog shows the pairing code as a QR code**, and
  scanning it fills the code in on the phone. The page can be added to the
  home screen and opens from a kept copy, with the remembered board, when
  the network is out.
- **Mesophon's Board shows each ticket's tags and each agent's current step
  and latest reply line.**

### Changed

- **Mesophon's output pane is drawn at the terminal pane's width**, and
  tags use the same coloured chips as the TUI. The sidebar folds to a rail
  on wide screens.
- **Remote Control's hosted address is `remote.mesimon.dev`** and the
  install line is `https://mesimon.dev/install.sh`.
- **The column auto-run setting is removed.**

### Fixed

- **An idle board no longer writes to the terminal**, so a background
  iTerm2 tab stops showing activity.

## v0.1.0-alpha.30 — 2026-09-29

### Added

- **A new Settings › Terminal section lets the terminal tab show the
  board's state.** Every row is off by default and set per machine.
  mesimon puts the terminal's own title and tab settings back when you quit,
  suspend with `Ctrl+Z` or reload with `U`.
  - `Tab title`: the project name, or `mesimon ∙ <project name>`. Two
    follow-up rows add a needs-you count (`2 need you ∙ <board>`) and show
    the open ticket's key and title while you are in its session.
  - `Tab progress ring`: spins while an agent works and turns red while
    one needs you, in terminals that support OSC 9;4.
  - `Tab colour when needs you` (iTerm2): colours the whole tab, or only
    the tab's dot, in the theme's attention colour.
  - `Tab subtitle` (iTerm2): counts the tickets that need you and the
    agents that are working.
  - `Tab icon` (iTerm2): shows the mesimon mascot, with an amber badge
    while any ticket needs you. Only the running session's copy of the
    profile changes; the saved iTerm2 profile does not.
- **The tab dot, subtitle and icon need the iTerm2 3.7 beta.** On older
  iTerm2 versions those rows say so and do nothing; the whole-tab colour
  works on iTerm2 3.6. The iTerm2 rows do nothing in other terminals or
  inside another tmux.
- **Notifications › Dock bounce when an agent needs you** (iTerm2) bounces
  the Dock icon once. Off by default; a board can override it.
- **On kitty, notifications use kitty's own notification escape** when
  `terminal-notifier` is not installed, and clicking one brings the kitty
  window forward. Not inside another tmux.
- **`mesimon doctor --verbose` has a `terminal` line** naming the
  terminal, its version and the tab settings in effect.

### Changed

- **Each board frame is drawn as one synchronized update**, so terminals
  that support it no longer show a half-drawn frame.

## v0.1.0-alpha.29 — 2026-09-28

### Added

- **The board can follow the OS light/dark appearance.** Turn it on in
  Settings › Appearance › `Follow the OS appearance` (off by default, per
  machine or per board). mesimon asks the OS, not the terminal, so no reply
  can be typed into the board. `mesimon doctor` says what the OS would pick.
- **One theme picker sets the dark theme, the light theme, or both.** It
  opens on the state the board is in; Tab moves to the other state, then to
  both, and Enter saves for the state shown.
- **Markdown tables are laid out in columns** in descriptions, notes,
  replies and the release notes, with the header in bold and each cell's
  markdown rendered. A table too wide for the page wraps its widest
  columns; a very narrow page shows each row as `header: value` lines.
- **More markdown renders:** task lists show `[ ]` and `[✓]`, quotes can
  hold lists, code and nested quotes, `***text***` is bold italic, and two
  trailing spaces, a trailing `\` or `<br>` end a line. A note last edited
  by a person keeps its line breaks.

### Fixed

- **A command the agent runs in the background keeps the card working.**
  Previously a subagent finishing could drop the card to idle while the
  command was still running.
- **nvim's snacks picker no longer receives stray text inside a mesimon
  pane under iTerm2.** Shift+Enter still reaches Claude Code and Codex.
- **The status line of a terminal opened with `!` from the board no longer
  shows an empty ticket segment.**

## v0.1.0-alpha.28 — 2026-09-28

### Added

- **mesimon is open source.** The code is public at
  https://github.com/amitozalvo/mesimon under Apache-2.0, with a `SECURITY.md`
  for private vulnerability reports. Binaries still install from
  `mesimon-releases`; nothing changes for an existing install.
- **Install with Homebrew: `brew install amitozalvo/tap/mesimon`.** It installs
  the same published binaries as the curl installer; on macOS the bundled
  `mesimon-tmux` is installed beside it, on Linux the distro's tmux is used.
  A Homebrew-installed mesimon does not replace its own binary on an update
  offer: the Esc menu row reads `Upgrade to <tag> with brew` and copies
  `brew upgrade mesimon`, and `mesimon doctor` says `installed by Homebrew`.
- **A column can carry a one-line description, and agents read it.** Set it
  in the column's settings dialog (the first row, up to 300 bytes).
  `list_board` and `get_ticket` return the descriptions, so an agent filing a
  ticket can tell BACKLOG from TODO by your words instead of guessing.
- **Shift+Enter on the ticket page asks the ticket's agent.** The same ask
  field the board opens on a card appears under the page's content, and
  Enter sends it without leaving the page.
- **The row above the footer names the card under the cursor** —
  `T-12 Title ∙ created 2d ago by T-9` — whenever no undo or notice is
  showing. A ticket an agent filed reads `by T-9`, the ticket that agent was
  working on, instead of `by agent on T-9`.
- **The README has a recorded demo and a tour.** One take of starting an
  agent, answering it and merging its branch, plus clips of search, the
  crown and the ticket page. The README is rewritten for a newcomer; the
  reference material moved to `docs/USING.md`, `docs/PROMISES.md` and
  `docs/REMOTE-CONTROL.md`.

### Changed

- **Archiving DONE in bulk (the header's X offer) now removes merged
  tickets' worktrees**, as archiving a single ticket already did. Earlier
  bulk archives left every worktree, and its build output of several GB, on
  disk; a sweep removes those too. Unmerged work keeps its worktree.
- **The crown is woken by what happened to a ticket, not by every turn its
  agents end:** a delivery (something new to merge), the answer to its own
  `ask_agent`, and a raised hand. Each wake line names the change.
- **The automatic-move fuse no longer trips on one agent's own turn
  cadence.** A blown fuse lapses on its own after two quiet minutes, and its
  notice names the ticket to move by hand to clear it sooner.
- **The crown's `start_agent` answers `status: "started"` or
  `"waiting_for_worktree"`** instead of `session_started: true/false`. A
  start parked while the worktree is being cut is not a refusal; refusals
  are errors.
- **ratatui 0.30; building from source needs Rust 1.88.** This closes the
  `lru` advisory (GHSA-rhfx-m35p-ff5j). Nothing visible changes.

### Fixed

- **The advisory row starts at the footer's left edge.** A long notice no
  longer pushes its `+N more` count off the row.

## v0.1.0-alpha.27 — 2026-09-26

### Added

- **The diff viewer marks the changed words of an edited line.** A removed
  line and the added line most like it are paired, and the words that
  differ are bold on a slightly stronger tint; the rest of the pair drops to
  regular weight. Lines with no partner, pairs more than 60% rewritten and
  lines over 2 KiB keep the whole-line colour.
- **The push / pull lists open a commit's diff.** On the checkout diff's
  push / pull view, `j`/`k` move through TO PUSH and TO PULL and `Enter`
  opens that commit's diff against its first parent; `q` returns to the
  list on the same row.
- **A board over several repositories lists push / pull per repository.**
  Each repository gets one row with its name, branch, state and when it was
  last fetched. Repositories with commits to push or pull come first, their
  commits underneath (`↑` to push, `↓` to pull); then those in sync (`✓`);
  then those with no upstream or a detached HEAD. A repository with no
  upstream is compared against the one remote branch with its name; no git
  config is written. The header sums every repository's arrows.
- **`f` on the push / pull view fetches every repository.** It fetches the
  board's branch and, on a multi-repository board, each repository compared
  with a remote, four at a time. Each row shows `fetching…`, then its fetch
  age or `fetch failed: <git's message>`. The periodic `MESIMON_GIT_FETCH`
  still fetches the root repository only.
- **A non-Latin keyboard layout pauses the board's keys.** Typing a Hebrew
  (or other non-Latin) letter on the board no longer does nothing, or the
  wrong thing through punctuation such as `/` and `.`. The footer names the
  layout and flashes on each dropped key; an English letter ends the pause
  and acts, and `Esc` dismisses it. Arrows, `Enter`, `Tab`, digits and
  `Ctrl` chords keep working. A Hebrew letter typed in a text field arms the
  pause before you return to the board. Known gap: if the layout changed
  outside mesimon, the first key can still arrive as `.` and repeat the last
  move.

### Changed

- **The mascot is an animated ש with one animation per agent state.** On
  the ticket page it stands over the empty seat and over a session with
  nothing to show, acting out waking, thinking, working, needs you, done,
  sleeping, failed and the other states; working types at a laptop and
  thinking fills a thought cloud. A small copy stands beside an agent's
  reply when the preview is at least 72 columns wide. Notification images
  and the installer's welcome use the new drawing.
- **The agents' `write_note` tool says an approved plan is already a
  note.** Agents were saving their plan a second time after mesimon had
  recorded it from the plan approval.

### Fixed

- **A refused `H`/`L` move leaves the cursor on the card.** When the DONE
  gate refused a nudge, the card stayed but the cursor moved to the next
  column. The card now shakes, the cursor stays on it, and `.` does not
  repeat the refused move.

## v0.1.0-alpha.26 — 2026-09-24

### Compatibility

- **`columns.toml` moves to schema 6 and ticket files to schema 7.** An
  older build leaves `columns.toml` untouched and does not write to it, and
  skips, with a notice, any ticket this version has saved until the newer
  build is back.

### Added

- **Agent tiers name how a ticket's agent launches: provider, model and
  effort.** Settings → Agents → `Tiers` lists them for this machine, or with
  `b` for this board only, and `Default tier` replaces the Provider row. The
  built-in `claude` and `codex` tiers pass no flags. `Ctrl+N` on the board or
  the ticket page moves a ticket to its next tier: an empty seat starts on
  it, a parked agent wakes on it, and a running agent is relaunched on the
  same conversation at its next idle, never mid-turn and never while you are
  in its pane. In the composer and the ask field, `Ctrl+N` picks the tier the
  words launch on. The ticket page's state row names the tier (`on coder ∙
  ^n next`), and a card waiting to switch says `switches to coder`. A seat
  cannot switch between Claude and Codex, and a model name the CLI does not
  accept fails at launch.
- **`mesimon update` installs the newest release from a shell.** It asks
  for the latest release and, when a newer one is out, downloads, verifies
  and installs it the way the Esc menu's Install row does, restarting
  nothing; an open board then offers `U`. `mesimon update --check` only
  asks. `MESIMON_NO_UPDATE_CHECK` does not silence the command.
- **Opening Release notes checks for a newer release at once** instead of
  waiting for the half-hour check. A newer release raises the header chip as
  before, and an answer less than 60 seconds old is reused.
- **`Tab` in the note editor opens the ticket's next note.** On a ticket
  with more than one note, `Tab` walks them in the rail's order and wraps to
  the description; the heading shows the position, for example `NOTE 2/3`.
  A note with unsaved changes stays open and the status line reads `unsaved
  ∙ ^s saves ∙ esc discards`. `Tab` never discards.

### Changed

- **The first attach shows an animated guide to the way back.** Before your
  first session opens, the practice pane shows a SESSION → BOARD diagram
  whose keycaps step through holding Ctrl and tapping 5, with `Ctrl+]` named
  as the alternative. Pressing the shortcut opens the session, as before;
  other keys are ignored on this screen.
- **Every refused card action shakes the card**, not only a refused
  archive. A move stopped by the DONE gate, `d d` over an unmerged branch,
  `z` on a ticket whose Claude agent is working, a workspace switch with an
  agent running, `c` on a taken seat, and a refused wake, resume, crown,
  manual merge, tag cycle or queued ask now shake the card as well as
  showing the reason in the status line. Refusals shown inside a dialog or
  a text field do not shake.
- **Crowning a ticket sweeps its title into the crown's colour.** After
  `Ctrl+O`, a wave crosses the title on the card and on the ticket page in
  1.3 s and leaves it in the crown's tint. The crowned card's title keeps
  that tint under the cursor. Below 24-bit colour a single highlighted cell
  walks the title; monochrome terminals show no motion.

### Fixed

- **A refused plan or question clears from the card.** After you answer an
  agent's plan with "No, keep planning", dismiss its question or deny a
  permission, the card kept reading `plan` or `question` until the agent's
  next dialog. It now clears on the agent's next tool call; a subagent's
  tool call does not clear it.
- **The External drawer no longer lists sessions mesimon started.** A
  conversation from a deleted ticket, one left behind by `/clear` or a fresh
  resume, and an exited session used to reappear there. mesimon now records
  every conversation it starts in a new state file, `started.json`, seeded
  on the first start from its existing launch records. Agent SDK runs, such
  as a plugin's review hook, are no longer listed. A conversation cleared
  with `/clear` before this version can still appear.
- **Scrolling the release notes and large diffs keeps up with the keys.**
  Both screens laid out their whole document on every frame while `j` was
  held or `{ }` paged; they now lay it out once per width and file.

## v0.1.0-alpha.25 — 2026-09-23

### Added

- **A worktree ticket on a multi-repository board gets one worktree per
  repository.** When the board's root is a folder that holds several git
  repositories, a ticket with the worktree workspace now gets a container
  under the state directory with one worktree per repository, all on the
  ticket's `msmn/` branch. `m` merges each repository in turn, fast-forward
  only; a refusal partway leaves the landed ones landed, and the next `m`
  continues. The ticket page names each repository with something to say,
  for example `api +3 ∙ web ✓`, and `get_ticket` carries one merge row per
  repository. The old refusal for a worktree ticket on such a board is gone.
  `worktrees.json` moves to schema 2; an older build leaves the file
  untouched and does not write to it.
- **Shift+Enter accepts an agent's plan from the board.** On a card whose
  agent is on its plan dialog, Shift+Enter opens the ask field at
  `accept plan`. A blank Enter presses the dialog's own default row
  (Claude Code's `Yes, and use auto mode`, Codex's `Yes, implement this
  plan`); words plus Enter accept the plan and paste the words into the
  turn as soon as the agent confirms it left the plan. An ask queued while
  the agent is still planning carries the same flag. A column's Shift+Enter
  field opens at `accept plan` when any of its seats can accept one, and
  accepts every one of them, one per shared checkout at a time. A queued
  ask that meets a question on the dialog is held for your `Ctrl+Y` rather
  than dropped, and `Ctrl+Y` into a dialog is refused.
- **Ctrl+P starts the agent in plan mode from the composer or the ask
  field.** The hint reads `plan mode` and toggles; the row says `∙ plan
  mode` while it is armed. The flag applies to the one launch the words end
  in: a fresh Claude session, a parked one being woken, or an idle live pane,
  which is parked and relaunched in plan mode (the feed records
  `plan_relaunch`). A working pane refuses the send-now form, and a queued
  ask waits for idle. Codex has no plan mode and is refused. The crown's
  `start_agent` and `ask_agent` tools take the same `plan` flag. `queue.json`
  moves to schema 2 to carry the flag.
- **Pressing `m` on the ticket page opens a merge dialog.** The dialog names
  what the merge will do and why to stay on the page, with its keys along the
  bottom edge. While git runs, a spinner turns in the dialog and keys are
  held; a merge that lands turns the dialog into the "tell the agent"
  question instead of closing it.
- **The crown is told when an agent it started finishes.** When a
  crown-started agent ends its turn or raises its hand and the crown is
  idle, one sentence is pasted into the crown's session. Finishes under a
  working crown are collected into one sentence, a person's queued ask on
  the crown goes first, and the hand's reason is not included. Uncrowning
  drops what was owed. The feed records `crown_wake`.
- **A refused archive shakes the card.** Pressing `a` on a ticket whose
  sessions are awake shakes the card on the board, or the title row on the
  ticket page, three times in colour-neutral motion, in addition to the
  status-line refusal.

### Changed

- **The tmux status line names the ticket by key.** The focused pane's
  breadcrumb reads `T-428 title` with the key in bold, matching the ticket
  page's chip; the title is still cut at 48 characters.
- **Every paste mesimon sends now waits for the agent's acknowledgement.**
  A `p` prompt, a manual merge request, a note's nudge and a queued ask sent
  by hand now expect the `UserPromptSubmit` hook (or Codex's new turn) like a
  ticket's first prompt, and the feed records the acknowledgement. A Claude
  record left with a pending prompt across a daemon restart is cleared at
  boot instead of holding its checkout.
- **Creating a ticket from the composer is one command.** Title, tags and
  description arrive together, so an auto-run agent starts on a card that
  already has its brief and tags. A failed create leaves no ticket behind.
  A board viewer can no longer create a ticket through the composer.

### Fixed

- **Three tickets behind one merge are asked to rebase once each, not six
  times.** The merge train held a ticket only until its git step cleared
  `needs rebase`, so while the agent's tests still ran it was asked again
  for the same base. The hold now lasts until the agent's turn ends.
- **A woken session no longer inherits its predecessor's death.** A wake
  reuses the session name and uuid, so the old process's `SessionEnd` and
  `pane-died` frames could land on the new record. Every hook frame now
  names its pane, and a death frame from another pane is dropped without
  asking tmux.
- **A transcript keeps being read after Claude Code moves it.** When a
  session changes its working directory through Claude Code's own worktree
  tool, the transcript file moves to another project directory; the card
  read "nothing to read in its transcript". The daemon now follows the
  file. A `cd` in Bash does not move it.
- **Adopting external sessions reads the whole transcript head.** A fixed
  8 KiB window cut the first real record mid-line on 230 of 550 transcripts
  measured (a pasted prompt or image can make it large), so those sessions
  had no working directory. The head is now read line by line under a 4 MiB
  cap. A resumed session's stale pid file also no longer hides the live one.
- **Provisioning a worktree on a multi-repository board no longer stalls
  the daemon.** The flag refresh ran on the daemon's main thread, one git
  round per repository (1.5 s on a 12-repository board); it now runs on the
  worker. A single-repository worktree's flags also refresh after a fetch
  without waiting for a page open.
- **The rebase ask on the card reads `waiting for rebase`**, and its note
  says the agent rebases first and `m` merges after.
- **Ask-field wording under a plan dialog.** The field's one stop is
  `accept plan`: Shift+Tab no longer cycles it to `queued`, and the grown
  field reads `accept the plan ∙ words go right after` instead of
  `ask agent`.
- **A squash-merged branch reads merged even when the base changed nearby.**
  The merged-by-patch check compared both sides with three lines of context,
  so a commit on the base within three lines of the branch's edit, landed
  before the squash, left the ticket reading unmerged and blocked DONE and
  delete. Only the changed lines are compared now.
- **`External sessions` in the Esc menu opens at once.** The scan of
  `~/.claude` transcripts ran on the daemon's main thread (1.2 s over 2,000
  files), holding every client and hook while the board waited. It runs on a
  worker now: the drawer opens on the last answer, shows that it is
  scanning, and refreshes when the scan lands. Long lists scroll, with the
  position shown in the title.
- **A quiet pane with a tool call in flight no longer reads `interrupted`.**
  A long test run inside a tool wrote nothing to the pane for a minute, and
  the silence probe marked the turn interrupted. The probe now checks the
  transcript first and holds while a tool call has no result yet. A session
  with no transcript path is still judged on silence alone.

## v0.1.0-alpha.24 — 2026-09-22

### Added

- **A crowned agent can start agents on other tickets.** The new `start_agent`
  tool (crown only) starts the board's agent on another ticket the way
  Shift+Enter does: the title and description become its first prompt, and a
  worktree ticket gets its worktree. A crowned agent may have at most 3 such
  agents running or sleeping at once; `Settings › Agents` cycles the number for
  the current board, `crown_budget` in `columns.toml` holds it, and `0` turns
  the tool off. A ticket started this way cannot itself be crowned. The card
  shows `♛ started`, and the feed records `start_agent`.
- **A crowned agent can queue words for another ticket's agent.** The new
  `ask_agent` tool (crown only) parks the text on that ticket's card, marked
  `queued by T-N's agent`; nothing reaches the other agent until you press
  `Ctrl+Y` on the ticket page to send it, and `Ctrl+U` takes it back. One ask
  per ticket, and a daemon restart discards it. The feed records the ask but
  never the words.
- **`get_ticket` now tells an agent what the board's automatic moves will
  do.** The reply carries the current column's on-working and on-done rules
  under `automove`, and the `move_ticket` text says the board itself moves a
  ticket when a turn starts or ends. This is guidance in the tool text, not
  enforcement.

### Changed

- **The `create_ticket` tool text and the agent brief say a filed ticket is
  worked by its own session.** An agent that files a sibling ticket is told
  not to build it in the current session. A brief you already accepted is not
  offered again.
- **A headless daemon no longer runs `git status` every 10 seconds.** The
  sample runs only while a board is open or a merge is waiting to retry, and
  the first board to open after a quiet stretch gets one fresh sample.
- **Drawing the board and the ticket page does less work per frame.** The
  frame now builds its key-availability context once instead of three to six
  times, and a card's peek statistics are reused for a quarter second. The
  checkout list reads at most 16 MiB of file content per listing for its
  line-count badges; a larger checkout shows no badge on the rows past the
  budget.

### Fixed

- **Queued agent starts and wakes now survive a daemon restart.** Starting a
  column with Shift+Enter parks the tickets that share a checkout; when the
  daemon restarted, every parked start after the first was lost with no line
  in the feed. The queue is now saved to `queue.json` under the state
  directory and restored at boot, and the feed records each
  `queued_start_restored`. A queued follow-up prompt is still memory-only.
- **`write_note` refuses a note over 32 KiB instead of silently cutting it.**
  The existing note keeps its text, a new note is not created, and the error
  names the submitted size and the limit in bytes. Plan notes captured from
  hooks are still cut at the limit.
- **A page into the diff, the preview or the release notes no longer
  carries into the next document you open.** Each reading position is kept
  per document, and the release notes now glide like the other two.

## v0.1.0-alpha.23 — 2026-09-21

### Added

- **Remote Control opens a board in your own browser, on desktop or phone
  (preview).** View tickets, preview an agent's output, send a prompt, approve
  or deny Claude permission requests, and answer supported Claude dialogs.
  Debug builds include it; release builds need `MESIMON_MESOPHON=1` at startup.
  Open `Esc › Sharing › Remote Control`, sign in to your relay, enable the
  board, then `Pair a browser` and enter the single-use code within ten
  minutes. Each board is enabled and paired separately, and enabling it shares
  nothing with teammates. The host must stay awake with its daemon running.
  `mesimon mesophon setup` checks the connection and opens the browser for a
  browser on the same Mac, with no certificate to install; a phone or another
  computer needs a reachable HTTPS relay. Existing agent sessions need
  refreshed hook settings before they offer remote approvals. The preview has
  no board editing, no agent start or stop, no interactive terminal, and
  cannot start a stopped daemon; alerts require the browser to stay connected.
  Select a paired device and press Enter twice to revoke it; disabling Remote
  Control removes every grant for that board.
- **Pictures paste into a ticket note or a new ticket's description with
  `Ctrl+V`.** Each appears in the text as `[Image #N]`; saving keeps the PNG
  with the ticket, and the note's `Ctrl+K` links menu opens it in your image
  viewer. The ticket's agent can read them through the new `read_attachment`
  tool. Local macOS, X11 and Wayland desktops are supported; SSH and WSL are
  not. Limits are 10 MiB and 25 megapixels per picture and 50 MiB of pending
  pictures per draft. Discarding a draft discards its new pictures, and shared
  boards synchronize the note text only.
- **One ticket per board can wear the crown (`^o` on its card), letting its
  agent edit the other tickets.** A crowned agent may move, retitle, tag,
  annotate, archive and set the workspace of any ticket; each edit is checked
  against the ticket as that agent last read it, lights the touched card, and
  leaves a mark until you see it. Only you can crown a ticket — an agent that
  asks for the crown is told to ask you. Archiving or snoozing the crowned
  ticket by hand drops the crown.
- **`Settings › Agents › Sleep idle agents` sleeps finished agent sessions
  after 15, 30, 60 or 120 idle minutes.** It is off by default, applies to the
  current board, and keeps working with the TUI closed. Running turns,
  background work and sessions needing attention stay awake; waking resumes the
  same conversation. The board's `park_after_minutes` setting takes any whole
  number of minutes, and `0` disables it.
- **Follow-up prompts now wait for the agent's current turn to end.** `Queue`
  is the default and holds the prompt through approval and question stops; a
  queued prompt shows on the ticket page, where `Ctrl+Y` sends it now and
  `Ctrl+U` takes it back for editing. `Settings › Behaviour › Follow-ups`
  switches the default to `Steer`, and Shift+Tab flips a single composer. The
  queue holds one prompt per ticket in memory, and a daemon restart discards it.
- **An open card names its ticket's key.** `p` on the card under the cursor and
  `P` on every card now close the meta row with the short key, right-aligned
  under the age, with or without tags.

### Changed

- **Key hints and statuses say `agent` instead of `claude`.** `c` reads `start
  agent` and `wake agent`, Shift+Enter reads `ask agent`, the ask room's frame
  reads `ASK AGENT`, and `Settings › Agents` reads `Sleep idle agents`. Labels
  that identify one session — card and rail rows, the tmux breadcrumb, doctor's
  installation rows, the `Provider:` row — still name Claude or Codex.
- **Shift+Enter on a column header now starts an agent on the tickets with no
  session.** It previously skipped them. A blank Enter starts each empty seat on
  its own title and says nothing to the agents already seated; the receipt now
  reads, for example, `asked 2 ∙ started 3`. A column of pending tickets sharing
  the checkout opens at `queued` and drains one agent at a time.
- **The `create_ticket` tool text now asks agents to extend an existing
  ticket rather than file a near-duplicate.** It describes a ticket as a unit of
  work to pick up, points at `list_board` as the duplicate check, and says the
  older ticket wins. This is guidance in the tool description, not enforcement.
- **The README explains why `shift-enter` may do nothing in iTerm2.** Claude
  Code's `/terminal-setup` installs a `⇧↩` binding that sends a plain newline
  and defeats the key; delete that row under Keys → Key Bindings and restart
  mesimon.

### Fixed

- **A session that published an artifact no longer counts as working forever.**
  Claude Code lists an ambient artifact watch as a running monitor in every
  `Stop`, so a finished session read as monitoring and never reached REVIEW.
  Only a monitor whose task the session actually started counts now.
- **A session whose background work goes silent no longer reads as working for
  hours.** A background wait that gets no further signal for ten minutes now
  settles to idle, which is what the automatic column move needs.
- **Codex sessions that never reported `stopped` no longer hold the shared
  checkout.** Records left mid-stop counted as working, so queued asks on that
  board waited forever on cards showing nothing running. Such a record now keeps
  its place on the rail and releases the checkout and the agent seat after 60
  seconds. The check also survives a cleared `/tmp`.
- **Interrupting a Codex compaction no longer leaves the card running.** An
  interrupted turn now retires that turn's pending compactions and settles to
  interrupted, instead of waiting for a completion that never arrives.

## v0.1.0-alpha.22 — 2026-09-15

### Added

- **Shift+Enter on a column header asks every seated agent in that column
  the same prompt.** The ask field opens under the header; Enter pastes the
  words into every agent's pane, wakes parked agents with the words held,
  and skips tickets with no agent. The receipt reads
  `asked 3 ∙ queued 2 ∙ 1 without claude`. The batch never starts a session.
  The field opens at `queued` when any of those agents shares the checkout;
  Shift+Tab flips it to `now`, and tickets on their own worktree are always
  sent now.
- **`Tab` in the ask field grows it into the full composer.** Enter breaks a
  line, `Ctrl+S` sends (or queues, when the delivery row says `queued`),
  Shift+Tab flips now/queued where the field offers it, and Esc folds the
  text back into the one-line field. The frame names the destination
  (`ASK CLAUDE`, `ASK EVERY CODEX`).
- **A prompt can now contain line breaks.** A multi-line prompt keeps its
  lines in Claude's and Codex's input box and still submits as one turn.
  Prompt history keeps the lines. Prompt templates remain one line.

### Changed

- **Shift+Enter over a ticket with no agent opens the ask field instead of
  starting the agent on the ticket title.** Typed words become the agent's
  first prompt; a blank Enter still sends the title. Nothing spawns until
  Enter. The delivery row opens at `now` on a quiet shared checkout and at
  `queued` while another agent works in that checkout, with Shift+Tab
  flipping either; a worktree ticket opens at `now` with no toggle. The hint
  reads `start + ask claude`.

### Fixed

- **Sleeping a session and waking it immediately no longer asks for a
  confirm or leaves the woken session marked crashed.** Pressing `x` and
  then `x` on a ticket page while the agent was still running its exit hooks
  answered `running elsewhere (pid N)`; confirming killed that process under
  the freshly spawned pane, and its late exit marked the new session's record
  crashed. A session genuinely running elsewhere, and a genuine crash, are
  still reported.
- **Holding `k` on the first ticket of a column stops there** on terminals
  that speak the kitty keyboard protocol. The held key previously carried the
  cursor onto the column header and the board's top row; holding `↑` already
  stopped. A fresh `k` after a pause still steps onto the header.
- **Handing over to a session's pane no longer types stray characters such as
  `49;2:3u` at its first prompt** on terminals that speak the kitty keyboard
  protocol. Mesimon now waits for the terminal to confirm the protocol is off
  before attaching.

## v0.1.0-alpha.21 — 2026-09-13

### Added

- **A ticket's terminal (`!`) is adoptable and supports several shells.**
  Pressing `!` opens the ticket's own terminal (worktree or checkout); the
  ticket page shows it as a row under the sessions, and Enter arms it, then
  Enter again adopts it into a real shell session. After adoption, `!` opens
  a fresh terminal beside it, so a ticket can hold as many shells as it
  needs. A shell running a command spins its row and the card. `x` on a
  shell row closes that shell's pane outright; bulk sleep gestures still
  only park agents and leave shells alone.
- **One board can override selected machine preferences.** Press `b` in
  Settings to switch to THIS BOARD scope, where Enter cycles
  inherit/on/off per preference and the picker gains an inherit row.
  Status line side and week start remain machine-only. `doctor -v` prints
  a board-prefs line.
- **The reply row's peek setting (`p`/`P`) is remembered across launches**,
  stored as a machine preference (`peek`: off / cursor / all). The next
  board you open keeps the rung this one was left on; `doctor -v` gained a
  `replies` line.
- **The search picker (`/`) opens on recently viewed tickets** when nothing
  is typed yet, newest first under a "viewed recently" subtitle. Typing
  still searches the whole board as before.

### Changed

- **A collapsed column's count caps at 9**, with a superscript `+` on the
  row beneath it for ten or more. Previously a two-digit count pushed the
  column name down a row.
- **Claude Code's three read-only MCP tools (`get_ticket`, `list_board`,
  `read_note`) no longer prompt for approval in plan mode**, and are
  pre-approved by default so plan-mode sessions stop asking on every turn.
  Write tools still prompt as before.

### Fixed

- **A plan or question an agent is still waiting on no longer loses its
  needs-you mark after 15 minutes** if the transcript still shows it open.
  The wait now restates itself once a minute from the transcript tail; a
  wait nobody restates (a lost answer frame) still demotes at 15 minutes as
  before.
- **A Codex session that crashed before confirming cleanup no longer holds
  a deleted ticket's machine-awake lock forever.** The daemon now releases
  such orphaned records once ownership checks pass, retrying every 15
  seconds.

## v0.1.0-alpha.20 — 2026-09-11

### Added

- **Search the board with `/`.** Type any part of a title, short key, column
  or tag and the ranked list narrows as you type. `Ctrl+N`/`Ctrl+P` and the
  arrows walk it, Enter puts the board cursor on that card, Esc leaves the
  board where it was. Archived tickets are ranked below every live one and
  marked; `Tab` takes them out. fzf query syntax works (`'literal`,
  `^prefix`, `suffix$`, `!exclude`; words are ANDed).
- **See what a checkout has to push and pull.** On the checkout Git screen
  (`v`), `Tab` switches between uncommitted changes and an upstream
  comparison listing **To push** and **To pull** with short object IDs and
  subjects, newest first. Incoming commits come from already-fetched refs —
  the view never fetches, pushes or pulls. Each direction lists at most 100
  commits and says when it omitted more. Ticket branch diffs are unchanged.
- **Rewrite the sentences mesimon sends your agents.** Settings → Agents →
  Agent prompts holds the three: the rebase ask, the merged notice and the
  note-changed nudge. Each template is one line and may use `{branch}` and
  `{base}` (the two merge prompts) or `{note}` and `{id}` (the nudge); an
  unrecognised `{word}` is left as written. `Ctrl+U` empties a field, which
  restores mesimon's own wording. Templates are per repo, stored in
  `columns.toml`; agents cannot change them.
- **The ticket page remembers the previous column stay**, shown as
  `previously IN PROGRESS for 1h 1m`. Only visits longer than 60 seconds are
  recorded; a later long visit replaces the last one. Existing tickets start
  without history.
- **Description and note editors soft-wrap at the editor's width**, including
  the new-ticket composer. Up/Down and PageUp/PageDown follow visual rows.
  Stored text, explicit newlines and indentation are unchanged.

### Changed

- **Copy actions use the local clipboard.** Copying a board link or the agent
  brief now runs `pbcopy` on macOS, `clip.exe` on WSL, `wl-copy` on Wayland,
  or `xclip`/`xsel` on X11, and only says `link copied` / `brief copied` once
  the helper succeeded. SSH sessions and machines with no helper keep OSC 52
  and say `copy requested from terminal`, which the terminal may still
  refuse.
- **The ticket page's subtitle leads with tags**, and the workspace clause —
  strategy word, branch, merge state — moved to its own row below. A tagged
  ticket's branch name is no longer truncated to make room for chips.
- **The ticket page reads its description in one place.** With a note
  selected, the header band drops its excerpt and the reading zone's heading
  says `DESCRIPTION` on the first note and `NOTE` on the rest.
- **The merge train waits on fewer things.** It no longer holds for agents
  working in unrelated worktrees, and no longer requires five seconds of
  terminal silence — an idle agent whose prompt animates is no longer read as
  busy.
- **The breadcrumb separator is `›`.** The ASCII theme tier keeps `>`.

### Fixed

- **Idle session previews and the `p` peek show the agent's closing reply
  again.** They had been showing the user's own last prompt instead.
- **Branches with no commits are no longer asked to rebase.** The merge train
  spent a whole agent turn on a fresh worktree every time the base moved
  under it.
- **Merging from the ticket page says `merging N commit(s)…` while it runs**,
  instead of leaving the pre-confirmation frame on screen. Keys typed during
  that wait are discarded, so holding `m` no longer sends the merged notice
  to the agent and starts a turn.
- **A blocked merge no longer lets the train ask other tickets to rebase.**
  When a merge candidate cannot land — uncommitted changes in the main
  checkout, for example — the pending row names that ticket instead of
  promising `next`, and the rebases wait for it.
- **Codex sessions with a custom status line receive their first prompt.**
  Input readiness now reads the composer's own text cursor, so any status
  line configuration works, including none.
- **Option+Left and Option+Right move by word in text fields.** Terminal
  profiles that send `ESC b`/`ESC f` for those keys were ignored.
- **Closing a board while attached to a pane no longer strands the focus
  token.** Every later attach answered `another session is focused` until the
  daemon restarted.

## v0.1.0-alpha.19 — 2026-09-10

### Added

- **Run Codex sessions alongside Claude Code.** Choose the provider for new
  sessions in Settings → Agents. Existing and sleeping sessions retain their
  original provider, and each ticket has one live agent seat. Codex uses its
  native CLI authentication and runtime; compatibility was measured against
  codex-cli 0.153.4.
- **Keep your machine awake while an agent works.** Enable the option in
  Settings → Behaviour; it is off by default and also works while attached.
  A coffee indicator beside the ticket count shows an active hold, and a
  dimmed moon shows idle. Select the indicator and press Enter to open its
  setting. Waiting for user action or closing the board releases the hold.
- **Duplicate a board ticket with `yy`.**

### Changed

- **Settings are grouped by purpose.** Application and column settings have
  clearer sections, labels, and contextual hints, with independent sleep and
  archive offers.
- **Jump half a page with `{` and `}`.** Diff navigation also supports
  `Ctrl+]` to return to the previous screen.
- **Board tags are easier to see.** Overflow counts replace faded partial
  cards at the edges of a column.

### Fixed

- **Agent status and recovery follow more native session events.** Claude
  compaction, wakeups, and waiting states have improved detection; Codex
  sessions support recovery with conservative handling of uncertain state.
- **Upgrade older running daemons with explicit handover.** Protocol-1
  daemons can be handed over when you request an upgrade.
- **Navigation keeps focus and movement predictable.** Held-key navigation,
  header focus, cursor styling, and diff paging are corrected. Moving a ticket
  to an adjacent column requires matching double presses and retains focus
  in the source column.

## v0.1.0-alpha.18 — 2026-09-08

### Added

- **Get desktop notifications and sounds when an agent needs you or finishes.**
  Enable them in Esc → Settings → Notifications; they are off by default and
  work while the board is open, including while attached to an agent. Choose
  separate sounds, control notifications while focused, and turn off quoting
  agent replies. Supported macOS notification helpers can bring you back to
  the board when you click a banner.
- **Agents can mark a ticket as needing your decision after a turn ends.**
  The `raise_hand` tool leaves a visible reason on the ticket and pauses its
  automatic merge until you acknowledge it or answer the agent.
- **Start Claude from the ticket's `+ claude session` row.** Select it and
  press Enter. Its preview shows the workspace and starting behavior; sessions
  without readable replies now explain whether they are starting, waiting,
  working, or missing a conversation to resume.
- **Choose a ticket's workspace with `Shift+Tab` on the board or ticket page.**
  Switch between the shared checkout and an individual worktree while no
  worktree or live session locks the choice. Parked sessions no longer prevent
  changing the workspace for the next new session.
- **Sort a column by tags.** Select `by tag` in the column's `Sort now` row.
  The order follows the tag picker, and later card moves remain manual.

### Changed

- **`Ctrl+K` includes links from the agent's latest reply.** The board and
  ticket page list the ticket's notes first, followed by its latest agent
  reply, including replies from parked sessions.
- **The board's top row can receive keyboard focus.** Press `k` from a column
  header to reach it and select its available actions.
- **Ticket shell shortcuts are disabled by default.** Set
  `MESIMON_TICKET_SHELLS=1` to restore them. The persistent terminal opened with
  `!` remains available.
- **The installer, session previews, and supported notifications show the
  Mesimon mascot.** macOS may ask for notification permission for Mesimon's
  separate notification identity.

### Fixed

- **Blocked automatic merges explain why the checkout refused them.** The
  merge train retries when the checkout becomes clean.
- **Answering an agent clears its needs-you marker even without a typed
  prompt.** This includes continuing through an in-pane permission response.
- **Sleeping a session no longer shows the misleading `resume may lose
  context` warning.** A missing conversation is explained in the session preview.
- **Terminal history scrolls one line per mouse-wheel event.** Applications
  that handle their own mouse input keep receiving it.

## v0.1.0-alpha.17 — 2026-09-06

### Added

- **Open a persistent terminal with `!`.** From the board, it opens in the
  project's checkout. From a ticket page or branch diff, it opens in the ticket's
  attached worktree. Use `Ctrl+]` or `Ctrl+5` to return to Mesimon; commands keep
  running while detached, even if the board or daemon closes. `exit` closes the
  shell. This replaces the diff viewer's foreground shell.
- **Choose a default column for agent-created tickets.** Set `Default column`
  in Settings to choose where `create_ticket` puts tickets when no column is
  specified. The choice follows column renames; deleting that column resets it
  to the first column.

### Changed

- **Archiving a merged ticket removes its worktree.** Mesimon also deletes the
  branch if Git permits it; a squash-merged branch may be kept. Unmerged work
  and worktrees with session panes are kept, and snoozing does not remove the
  worktree. Starting or waking an agent after restoring the ticket recreates
  its worktree.

### Fixed

- **Collapsed columns stay collapsed on launch and refresh.** Mesimon places
  the cursor in the nearest expanded column when needed. Moving into a collapsed
  column yourself still expands it.
- **Reloading after a Linux update works.** Pressing `U` after installing a new
  binary no longer fails with `No such file or directory`.

## v0.1.0-alpha.16 — 2026-09-06

### Added

- **Configure automation for each column.** Select its header and press Enter
  to set moves on agent start or finish, merge requirements, merge-train
  participation, and idle-session sleep offers. The same dialog sets the default
  workspace, collapsed state, Claude permission mode, agent tool access
  (`off`, `read`, `annotate`, or `full`), and whether new tickets start Claude.
- **Manage columns from their headers.** Use `r` to rename, `HJKL` to reorder,
  `d d` to delete an empty column, and `O` to add one. Renaming preserves the
  column's tickets. Empty columns remain selectable.
- **Place the tmux status bar at the top.** The setting applies immediately
  and is saved for future sessions.

### Changed

- **Mesimon recognizes branches merged through upstream pull requests.**
  This includes squash merges whose changes are already present upstream.
  When `origin/main` exists, fetch to update the status; fetching remains
  opt-in. Completed branches show as merged, can enter DONE, and are no longer
  offered unnecessary rebases.
- **Queued prompts follow board order.** Prompts waiting for a shared checkout
  run in column order, then from top to bottom. Moving a card changes its place
  in the queue.
- **Detach shortcuts use consistent labels** in the tmux status bar and footer.

### Fixed

- **Agents remain marked as working after a daemon restart during a tool call.**
  A long-running tool previously could leave the card incorrectly marked as idle.

## v0.1.0-alpha.15 — 2026-09-05

### Added

- **Open links from a ticket with `Ctrl+K`.** On the board or ticket page, the
  dialog lists URLs, ticket keys, and existing files referenced in the notes.
  Use `j`/`k` to select, Enter to open, or `c` to copy. `Ctrl+Shift+K` opens the
  first link directly. Text files open in `$VISUAL` or `$EDITOR`, including a
  referenced line number; URLs and other files use the system opener or
  `MESIMON_OPEN`.
- **Show tags and the latest agent reply on every card with `P`.** Press `P`
  again to show them only on the selected card. Pressing `p` to hide the selected
  card's preview hides all previews. The ticket page's previous `P` shortcut for
  keeping a session awake has been removed.
- **Tickets show which agent created them.** The ticket page includes the
  author and source ticket for tickets filed through `create_ticket`.
- **Daemon logs include startup, shutdown, and slow operations.** Read
  `<state>/daemon.log` to investigate a stalled board. `mesimon doctor -v`
  reports the last shutdown reason.

### Fixed

- **Board actions no longer wait for periodic worktree checks.** In the measured
  test with a dozen worktrees, the worst input stall fell from 481 ms to 57 ms.
- **Completed turns no longer appear interrupted while a Stop hook is delayed.**
  Mesimon detects the completed reply and moves the ticket to REVIEW without
  waiting for the hook.
- **Taken-over external sessions can use agent tools.** Imported sessions that
  Mesimon has relaunched can use tools such as `get_ticket` and `move_ticket`,
  subject to their configured access level.
- **Reloading shows progress.** Pressing `U` displays `mesimon: reloading…`,
  followed by a connection message if reconnecting takes more than a second.
- **The ticket page header includes the ticket key**, for example `TICKET (T-12)`.
- **Empty queued prompts show `enter drops` in the input field.** The cancellation
  hint no longer gets cut off in the delivery row on narrow cards.

## v0.1.0-alpha.14 — 2026-09-05

### Changed

- **Agent brief is an opt-in setting for Mesimon-launched Claude sessions.**
  It adds a system-prompt instruction to read the ticket through `get_ticket`,
  replacing alpha.13's offer to edit `CLAUDE.md`. It is off by default. The
  Settings dialog previews the exact text before enabling it, offers copy and
  dismiss options, and writes nothing to repository files. Agent tools must be
  enabled; sleep and wake an existing session to apply a change.
- **Shift+Enter includes the ticket description in the first prompt.** Creating
  and starting a ticket this way submits both the title and description. Plain
  Enter still enters only the title for you to edit. The ticket page shows
  `description unread` if an agent has taken a turn without reading the description.

### Added

- **View changes across a directory of repositories.** The header counts
  repositories and changed files in the root and one directory level below it.
  Press `v` for a combined diff list labeled by repository. A repository root
  keeps its own branch status; a plain folder with one repository shows that
  repository's branch. Per-ticket worktrees are not supported for multi-repository
  workspaces, and the composer no longer offers them there.
- **Open the checkout diff from the board with `v`.** It includes staged,
  unstaged, and untracked files. From a worktree ticket page, `v` still opens
  that ticket's branch diff. Press `q` to return.
- **Exclude a ticket from automatic merging with `t`.** On the board or ticket
  page, this disables the ticket's automatic merge and rebase requests. Manual
  `m` still works; press `t` again to rejoin the merge train. Cards label queued
  automatic merges as `auto-merge` and show their order.
- **Disable agent tools per repository.** Turn off `Agent tools` in Settings
  to launch sessions without Mesimon's MCP tools. It is on by default. Sleep
  and wake existing sessions to apply the change.

### Fixed

- **Agent turns triggered by Claude Code's `!` commands show as working.**
  Mesimon detects the first tool call even when no prompt-submission event occurs.
- **Long Settings descriptions scroll when selected** so their full text can be read.
- **Merge-train status appears in Settings and on affected cards.** The board
  header no longer shows a label that suggests the train applies to every ticket.
- **The detach documentation includes `Ctrl+5`.** Use it on keyboard layouts
  where `Ctrl+]` sends Escape and interrupts the agent.

## v0.1.0-alpha.13 — 2026-09-04

### Changed

- **`X` sleeps agents in DONE; `z` is now snooze.** `x` still sleeps the selected
  sessions. Bulk sleep has moved from `z` to `X`.

### Added

- **Snooze a ticket with `z`.** Press `z` again to cycle through one hour, four
  hours, tomorrow at 09:00, or the next week's start at 09:00. Enter confirms;
  Esc cancels. The ticket is archived until then and returns at the top of its
  column, marked as needing attention unless disabled in Settings. `a` or `u`
  restores it early. Snoozing sleeps an idle agent and is refused while it works.
- **Queue prompts until a shared checkout is idle.** In the board's prompt
  field, Shift+Tab switches between immediate and queued delivery. Queued prompts
  wait until no Claude sharing that checkout is mid-turn. Shift+Enter reopens a
  queued prompt; submitting an empty field cancels it. Sending a prompt directly
  to the agent also cancels the waiting prompt.
- **Enable automatic merging with `Merge train` in Settings.** Off by default,
  it fast-forwards finished REVIEW branches while all Claude sessions are idle.
  It can notify the merged ticket's agent and ask an idle agent on an outdated
  branch to rebase and test. Rebase requests are limited to one per main-branch
  update and six in two hours. The train runs only while the enabling board is open.
- **See Git status in the board header.** It shows the checkout branch, commits
  ahead or behind, and changed-file count. Fetch through `Fetch origin` in the
  Esc menu or set `MESIMON_GIT_FETCH=<minutes>` for periodic fetching.
- **Send a prompt to a sleeping Claude with Shift+Enter.** Mesimon wakes the
  session and delivers the prompt when it is ready.
- **New boards start with `BUG`, `FEATURE`, and `CHANGE` tags.** They are added
  once; existing tags are preserved and deleting the defaults does not recreate them.
- **Move cards with `HJKL`.** These shortcuts provide an alternative to
  `Alt+hjkl` for terminals that do not pass the Alt modifier through.
- **Choose the first day of the week in Settings.** Monday, Sunday, and Saturday
  are supported. The choice determines the next-week snooze date.

### Fixed

- **Reloading waits for the old daemon to shut down.** Slow shutdowns no longer
  leave sessions running without a connected board. If a daemon is unavailable
  at launch, the board displays the reason and connects when one becomes available.
- **Rapid consecutive prompts no longer leave a completed agent marked as working.**
- **A ticket's shell no longer blocks manual merging with `m`.**
- **Theme descriptions no longer repeat the dark/light category.**

## v0.1.0-alpha.12 — 2026-09-04

### Changed

- **`Ctrl+S` saves and closes the note editor in one press.** In the expanded
  ticket composer, it saves the description and returns to the title field.
- **`Ctrl+Shift+S` saves and sends to Claude.** In the composer, it creates the
  ticket and starts Claude on its title. In a note, it notifies a running Claude
  or starts one if absent. Wake a sleeping Claude with `c` first. This shortcut
  requires a terminal that distinguishes `Ctrl+Shift+S` from `Ctrl+S`.

### Added

- **Read release notes inside Mesimon.** Choose `Release notes` from the Esc
  menu. Use `j`/`k` or `{`/`}` to scroll, `n`/`N` to move between releases, and
  `q` to return. Notes are bundled with the binary and available offline.
- **Edit notes and descriptions in your own editor with `Ctrl+G`.** Mesimon uses
  `$VISUAL`, then `$EDITOR`, then `vi`. Returning saves an existing note or updates
  the draft description.
- **Cards distinguish unread and read agent replies.** `✔` marks an unread
  reply; selecting the card or opening the ticket page changes it to `✓`.
  Replies start unread when the board opens.
- **Solarized light is available in the theme picker.** Amber and green themes
  use white body text, and pending deletion is highlighted in red on every theme.
- **Ticket previews scroll smoothly with `{` and `}`.**

### Fixed

- **Interrupted Claude turns are detected in about two seconds.** Cards show
  `⊘ interrupted` even when Escape produces no transcript record.
- **Sending a prompt can move a ticket back to IN PROGRESS after a manual move.**
  Mesimon no longer rejects that move as conflicting with the earlier action.
- **Approved plans are saved as notes with Claude Code 2.1.259.** Mesimon supports
  the changed plan-response format as well as the earlier format.
- **Shift+Tab cycles tag colors backward and wraps.**
- **Editor and session hints are clearer.** The expanded composer places Shift+Tab
  beside the workspace choice; sleeping sessions no longer show a duplicate wake hint.

## v0.1.0-alpha.11 — 2026-09-03

### Changed

- **Shift+Enter inserts a newline in descriptions and notes.** It no longer
  saves and starts Claude from the editor. Use `Ctrl+S` to save; Shift+Enter on
  a board card still sends a prompt. `Ctrl+]` also closes the editor.
- **`Tab` on a card opens its description.** This replaces the shortcut for
  cycling through tickets needing attention. Shift+Tab in the editor changes
  the workspace while that choice is still unlocked.

### Added

- **Approved agent plans are saved as ticket notes.** Replanning updates the same
  note. If the ticket has no description, the plan also becomes its description.
- **Agents can apply existing tags.** `tag_ticket` adds or removes tags on the
  agent's ticket, and `create_ticket` accepts tags for new tickets. Agents cannot
  create tag definitions. Duplicate names require a tag group to identify them.

### Fixed

- **Notes survive deleting and undoing a ticket.**
- **Worktree names use complete words from the ticket title.** Branch and
  directory names no longer end in a word cut in half.
- **The ticket header groups its title, state, description, and tags.** Long
  branch names truncate within the available space, and the session list omits
  a redundant Claude launch hint.
- **Keyboard hints match their context.** The board labels Space as the ticket
  page shortcut; dialogs show their own keys, while the footer keeps menu and
  help shortcuts on the right.

## v0.1.0-alpha.10 — 2026-09-03

- **The expanded ticket composer opens as a dialog.** Press Tab from the title
  field to edit the description. The dialog shows the ticket's tags and target
  column and aligns with column boundaries so adjacent cards stay readable.
  Existing editor shortcuts are unchanged.

## v0.1.0-alpha.9 — 2026-09-03

### Added

- **Tickets support descriptions and notes stored as Markdown files.** The
  description appears on the ticket page and notes appear beside sessions.
  Use `n` to open a selected note, `N` to create one, and `Ctrl+S` to save.
  Pressing `Ctrl+S` again on a saved note notifies the ticket's agent.
- **Expand the ticket composer with Tab to write a description.** The editor
  shows the target column, workspace, and selected tags.
- **Shift+Enter starts Claude on an existing ticket with no agent.** It submits
  the ticket title without leaving the board. Sleeping agents still need to be
  woken with `c`.
- **Agents can create tickets with `create_ticket`.** New tickets go to the
  first column or a specified column, with no session started. The tool is
  available to sessions launched by Mesimon.

## v0.1.0-alpha.8 — 2026-09-02

### Fixed

- **Multiline pastes no longer create a ticket or trigger board shortcuts.**
  Text fields treat a paste as one input and replace newlines with spaces.
  Pasting when no text field is open does nothing.
- **Text fields enforce their size limits before submission.** Titles allow
  up to 2 KB. Oversized pastes are trimmed at a character boundary, with a
  message explaining the limit; typing past the limit has no effect.
- **Sleeping tickets use the same color-bar brightness as other unselected
  tickets.** The sleep symbol continues to identify their state.

## v0.1.0-alpha.7 — 2026-09-02

- **Automatic detection of theme changes is disabled after launch.** Periodic
  terminal color responses could be mistaken for keyboard input and open the
  rename field. Mesimon still detects light or dark mode at startup. After an
  OS appearance change, restart Mesimon or choose a theme from the Esc menu.
  `MESIMON_GROUND_WATCH=1` re-enables periodic detection.

## v0.1.0-alpha.6 — 2026-09-02

### Changed

- **Each ticket has one Claude session and one shell slot.** Pressing `c` on
  a sleeping Claude wakes it. The `C` shortcut for starting a second Claude has
  been removed, preventing competing agents from repeatedly moving the same ticket.

### Added

- **Choose from five themes in the Esc menu.** Blue, amber, and green join
  graphite and chalk. Moving through the picker previews each theme; Enter
  saves and Esc cancels. Mesimon remembers separate choices for light and dark
  terminals. `MESIMON_THEME` can override the choice, and `mesimon doctor` reports it.
- **Page through ticket previews with `{`/`}` or Page Up/Page Down.** Shell
  output follows the bottom until you scroll away, and resumes following when
  you scroll back down.

### Fixed

- **Late responses to the terminal color query are filtered before keyboard
  handling.** This addresses responses arriving after the initial detection timeout.
- **Agent previews show the user's prompt instead of background task notifications.**
- **The sleep symbol dims with the ticket's color bar.**

## v0.1.0-alpha.5 — 2026-09-02

### Added

- **Linux and Windows through WSL2 are supported.** Static Linux builds are
  available for x86_64 and aarch64 through the existing installer and update
  flow. Install tmux from your Linux package manager; 3.3 or newer is recommended.
- **Copying from agent panes works with Linux and WSL clipboards.** Mesimon
  uses `clip.exe` on WSL, `wl-copy` on Wayland, or `xclip` on X11.
- **Recall earlier prompts with Up and Down in the prompt field.** History
  holds the last 50 prompts for the current board run and preserves your draft
  while you browse.
- **`mesimon doctor` reports WSL-specific setup issues.** It warns about
  repositories on Windows-mounted drives under `/mnt` and about missing `curl`,
  which is required for update checks.

### Changed

- **Update checks run every 30 minutes.**

### Fixed

- **Sessions retain the correct status with tmux versions older than 3.6.**
  A parsing incompatibility could make live sessions appear crashed after a
  restart and prevent interrupted turns from appearing idle.
- **Long tool-input transfers are less likely to be mistaken for interruptions.**
  The inactivity threshold increased from eight seconds to one minute.

## v0.1.0-alpha.4 — 2026-09-01

### Added

- **Move a selected card one step with Alt plus `hjkl` or an arrow key.** The
  cursor follows the card. The existing `<` and `>` move controls remain
  available for terminals that do not pass the Alt modifier through.
- **Repeat the last column move with `.`.** The selected card moves to the
  previous destination column while the cursor stays in place for the next card.
  Renaming or deleting the destination disables the repeat action.
- **Cards show a progress indicator while agents or worktrees start.**
- **Each tag group supports ten tags**, increased from five. Wide tag rows
  scroll to keep the selected tag visible on narrow terminals.

## v0.1.0-alpha.3 — 2026-09-01

### Changed

- **New and woken sessions receive your current shell environment.** Mesimon
  reads your login-shell startup files and passes the environment to sessions,
  excluding internal tmux, terminal, and Mesimon variables. When startup files
  change, the board offers a manual refresh. Existing running sessions retain
  their environment; no shell configuration files are modified.
- **Exiting Claude normally puts the session to sleep.** After a clean exit
  with a resumable conversation, press `x` to wake it. The ticket retains its
  worktree. Crashes remain marked as crashes.

### Fixed

- **`/clear` no longer marks a running Claude session as ended.**
- **Sessions without a transcript can start fresh.** Resuming a session that
  ended before its first prompt starts a new conversation in the same session row.
- **`x` dismisses an ended session from the list.** Its conversation is preserved.
- **Cards can be reordered within their own column.** Open the move controls
  with `>`, return to the original column with `h`, and choose the new position.
- **The ticket preview has more space.** An unused documents placeholder has
  been removed, and the header lists tags before the branch name.
- **`Ctrl+T` displays the tag picker on the ticket page.** Repeated digit
  shortcuts also wrap within their tag group instead of stopping at its end.

## v0.1.0-alpha.2 — 2026-09-01

- **The macOS package includes tmux.** Installing tmux separately is no longer
  required. The bundled version, 3.6a, installs as `mesimon-tmux` and leaves your
  existing tmux installation and configuration unchanged. `MESIMON_TMUX_BIN`
  overrides the binary choice; `mesimon doctor` reports the selected binary.

## v0.1.0-alpha.1 — 2026-09-01

First public alpha release.

### Added

- **Diagnose setup problems with `mesimon doctor`.** It checks the environment,
  installation, tmux, Claude, Git, daemon version, and damaged state files.
  It prints suggested fixes without applying changes and redacts the home
  directory so the output can be shared in bug reports.
- **`mesimon --version` includes the commit and build date.**
- **Update by rerunning `install.sh`.** An open board offers `U` to reload
  after installation. Release packages include checksums.

### Fixed

- **Malformed state files no longer prevent startup.** Mesimon preserves them
  as `<name>.quarantine-<ms>` and loads defaults for the affected data. Files from
  a newer Mesimon version are left untouched. The board and `mesimon doctor`
  identify affected files.
- **Mesimon can recover worktree bindings after losing `worktrees.json`.**
  It reconstructs them from Git's worktree list and Mesimon ownership records,
  pausing worktree actions until recovery is verified.
- **Ticket numbering recovers from existing ticket directories.** Losing
  `columns.toml` no longer causes a new ticket to overwrite an existing ticket key.
- **Board-file writes are flushed before replacement** to reduce corruption
  if Mesimon stops during a write.
- **A newer board restarts an older Mesimon-managed daemon on the new binary.**
  Running agent panes are preserved. An older board leaves a newer daemon alone.
