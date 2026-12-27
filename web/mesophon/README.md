# Remote Control browser

This plain ES-module client uses the M1 Wasm crypto and pairing/snapshot/preview/
prompt/receipt protocol, including main’s queued follow-ups. Build generated assets with `ci/build-mesophon.sh`.
There is no build step for the page itself: Preact and htm are vendored as plain
modules (`vendor/README.md`), fonts are self-hosted (`fonts/`), and every style
is in `style.css`, because the relay's CSP allows no inline style or script.
The relay's image clones this repository from GitHub; to try unpushed changes,
`ci/sandbox.sh` runs a local relay that serves this directory as it is (a
reload shows an edit) beside a host board built from this checkout.

- `connection.js`: authentication, request correlation, deadlines and reconnect.
  A page back on screen asks its socket for a board; with none in 400 ms (at
  once after 30 s away) it dials a second one beside it and keeps whichever
  answers first (T-2087). Chromium opens one WebSocket to a host at a time, so
  the board's is always dialled before the mailbox's.
- `identity.js`: atomic IndexedDB device identity, remembered board selection,
  and per grant the last board it saw (titles, columns, tags and agent states
  only) and the tickets this browser sent it.
- `board.js`: bounded board projection, Now's groups, filters and list position.
- `sessions.js`: drafts, delivery receipts and reading position keyed by board,
  ticket and session. Drafts exist only in this tab and are lost on reload. A
  prompt and a dialog's answer keep separate receipts, so a queued prompt never
  locks the answer buttons.
- `queue.js`: a ticket's queued words as the page says them (whose, held or not,
  what they wait on), and what a send meets: Steer and Send now wait while the
  agent waits on you.
- `starts.js`: the agents this tab started, per board and ticket: a clock while
  the host starts one, two ticks once its session runs, or why not.
- `edits.js`: the card edits this tab sent (rename, move, tag, workspace, archive, park) until the host
  answers, worn on the board meanwhile so an earlier snapshot cannot undo them.
- `sent.js`: the Sent list, per board: a filed ticket's status (a clock while
  sealed in this browser, one tick at the relay, two once landed; unsent,
  unknown or refused), its key once landed, and what survives a reload.
- `mailbox.js`: the browser's own relay socket for the mailbox, apart from the
  host channel, open whether or not the host is reachable.
- `letters.js`: prompts sealed for an away terminal (T-881), one per ticket: a
  clock in this browser, one tick at the relay, gone once the terminal queued
  them, and their words back in the box on a refusal.
- `shelf.js`: the shelf (T-698): what the terminal left at the relay for this
  browser, read on the mailbox socket while the terminal is away, and the one
  peek each away spell makes.
- `store.js`: application state and every action on it; the view renders from it.
- `shell.js`, `lists.js`, `detail.js`, `dialogs.js`, `compose.js`: the view
  (pairing, sidebar, Now, Board and Sent, the ticket, permission/question/plan/trust
  cards, the New ticket sheet and Sent's bar). Host text is always a text node.
- `shin.js`, `icons.js`: the mascot from `assets/mascot/shin.txt` and inline icons.
- `themes.js`: the terminal's fifteen themes (T-1208) as the picker shows them, and
  which one the page wears; `style.css` holds each theme's tokens.
- `app.js`: boot and window-level events, the service worker's registration and
  the browser's install prompt.
- `sw.js`: the service worker. It keeps a whole copy of the page's files and
  opens it only when a page load gets no answer in six seconds. Online, every
  load is the relay's own page. Its `PAGE` list is exactly what `index.html`
  reaches, as `assets.test.js` checks.
- `manifest.webmanifest`, `icons/`: the home-screen app. The icons are goldens
  of the shin engine (`MESIMON_UPDATE_GOLDEN=1 cargo test -p mesimon-tui creature`).

`npm ci && npm test` runs state regressions and Chromium/WebKit UX tests using
controlled M1/M2 replies. The latter start a loopback HTTP fixture and write ignored
screenshots to `test-results/`. Playwright's Chromium and WebKit must be installed.
The fixture deliberately replaces crypto; it does not validate the relay or Wasm.

`browser.test.js` runs only inside the supervised Rust acceptance fixture, which
lives with the relay in its own repository (`mesimon-relay`, checked out beside
this one). Build Mesimon and Wasm assets first. Set `PLAYWRIGHT_BROWSERS_PATH` to
your installed browser cache because the supervised fixture uses a private home
directory. Then, from the relay repository, use the bounded runner and disposable
database:

```sh
python3 -B ../mesimon/ci/test-run.py -- python3 -B relay/tests/run_postgres.py -- \
  cargo test -p mesimon-relay --test mesophon -- --ignored --test-threads=1
```

This exercises real pairing, encrypted preview, exactly-once prompt delivery,
automatic restoration and revocation over local HTTP and fixture HTTPS. The
PostgreSQL wrapper also accepts `--postgres-bin /path/to/bin` before `--` for a
private native cluster.

The UI does not infer activity timestamps or permission details. Now groups
agents by the host's own state word: needs you, working, idle. Each agent
carries `since` (when it entered that state, the host's clock), and while live
`doing` (the step a working turn is on) and `said` (its latest reply's first
line), read by the host from the transcript as the TUI's card reads it. The
remembered board keeps `since` and each ticket's `tags`, never `doing` or
`said`. A needs-you card
answers a permission, a single-choice question or a folder trust dialog (`agent.trust`,
T-844: its own field, so an older browser draws nothing for it) in place; anything else opens
the ticket. Output draws a periodic, bounded 50-line window as the pane's own
screen: the lines box is the pane's width in cells (`cols` on the preview
reply; the longest line stands in for an older host), the type is sized so that
width fills the panel down to a floor, past which the screen pans sideways, and
the browser never re-wraps a line the pane laid out. Scrolling up freezes that
window locally; Jump to latest resumes following. Reconnect queries receipts but never replays input. While a turn
runs the composer defaults to Steer, with an explicit Queue choice; at rest it draws neither and the words go in
now (`picksDelivery`, T-2137). Queued prompts offer Send now
and Take back. Returned text stays bound to its original session and cannot
overwrite a newer draft silently. Explicit authenticated revocation clears
protected state, including the remembered board; the relay's generic error
cannot distinguish a sleeping host from a removed grant.

While the host is out of reach the page says which hop failed (this browser,
the relay, or the terminal) and keeps showing the last board, marked as not
live, with actions disabled. A cold start shows the board remembered from the
last live snapshot. The header's chip says the outage once: Offline (this
phone has no network), Computer away or Relay unreachable, and on a phone
"as of" when the board was last heard; Catching up on the way back. A phone
draws no note, sheet or line about it beside the chip: a card's buttons stand
off, and a message sent meanwhile says Waiting to send, with Take back. No
words blame the computer while the phone is the one offline (T-1906).

Physical-phone acceptance still requires a reachable relay with browser-trusted
HTTPS. Check pairing, software keyboard open, rotation, background/resume, reading
position, and send-once behavior on an actual iPhone/Android browser. Desktop
browser viewport tests are useful coverage but do not complete that acceptance.

M2 adds permission/question/plan cards and `awareness.js` for connected-browser
alerts. Payloads come from the daemon and render as text, never HTML. Only
single-choice/single-text questions and the measured plan menu have remote key
mappings; other shapes require a local answer. The daemon checks each selection
before sending the next key. The handshake advertises M2 features so new browsers
can continue using older M1 hosts without sending unknown operations.

Awareness travels through the existing authenticated encrypted channel. Ordinary
alerts are suppressed while any paired browser foregrounds the ticket; presence
expires after 15 seconds without renewal. Updates appear on the board and
requests for attention appear in Needs You. Optional system notifications link
to their originating tickets. The alerts button requests browser notification
permission. Closed-browser Web Push is not implemented.

Tickets from the browser use the `create` op, advertised as the `create`
feature so a browser never sends it to an older host. The daemon files the
ticket through its one writer as `Action::FileTicket`, into a column the board
has and with tags it already has, and never starts an agent on it. The answer
is a `created` receipt with the new key; a lost answer is recovered with
`status` on reconnect, never by sending the ticket again. The snapshot carries
what the sheet offers: `default_column`, `column_descriptions` and
`allowed_tags` (name, group and the TUI's tint index).

While the host is away, tickets go through the relay's mailbox. The Wasm seals
each one for the pinned host (`Browser.mail`: a fresh key wrapped to the host
and the body under it), the page keeps the envelope in IndexedDB until the
relay has it, and the mailbox socket deposits it (`deposit` → `deposited`, the
one tick). Unsend and Edit use `withdraw`, which the relay grants only before
the host has been handed the envelope. The host collects its mail once it is
back, files each envelope at most once, and answers with a receipt sealed to
this browser, which `Browser.receipt` opens with the pinned host key; a
receipt that does not open is ignored, whoever sent it. `sync` asks what
became of the envelopes at the relay after a reload or a reconnect. A host that
advertises `mailbox` takes every ticket this way, live or not.

Starting an agent uses the `start` op (T-498), advertised as the `start` feature and
remembered on the board's entry like `mailbox`, so the button stays in place,
disabled, while the terminal is away, and an older host offers none. The
button is on the ticket page alone. Over an empty seat it reads **Start on the
title** and starts at once, words in the composer left where they are (T-2137);
over a parked agent it reads **Wake agent** and opens a sheet for the words, as
the board's Shift+Enter opens its field (T-510). The composer at the page's bottom is that field too (T-709):
over an empty or a parked seat its press is a start or a wake with the words
typed, said by its placeholder and a play glyph, and with a blank field it
is the blank start on the title or a plain wake, as the button's is; a start
asked there shows the conversation, whichever note the page was on (T-1208).
The request names the ticket and, when there were words, a
`prompt`; the host picks the provider from the board's tiers and, with no
words, submits the ticket's title and description on an empty seat or wakes
the parked agent with nothing to say, through `Action::StartAgent`. The
answer is `provisioning` or `starting`, and the host moves the same receipt to
`started` once the session has taken its first prompt; `starts.js` keeps it
per ticket in this tab and asks `status` on every tick until it settles. A
lost answer is recovered that way, never by starting again.

The card edits (T-530) are the `rename`, `move` and `tag` ops, each advertised
as the feature of that name and offered only while the host is live. A press on
the ticket page's title writes over it; its line opens a sheet whose column and
tag presses go to the host one at a time; a desktop's Board drags a card to a
column or a slot (`before`). The host answers `edited` or `rejected`, through
`MoveTicket` (`place_ticket`, so every gate a desk move meets), `RenameTicket`
and `TagTicket` (a tag the board already has). `edits.js` wears each edit on the
board until its answer, and a dropped connection forgets them: the next board
says what took, and nothing is sent again.

In Actions and Details, **Archive** shows a confirmation naming the ticket.
**Cancel** closes the confirmation. **Archive ticket** sends
the `archive` op under `ArchiveTicket` (T-737), as the desk's `a a` does.
The host refuses while a session is awake. The toast's Restore sends the op with `restore`.
An archive is worn by taking the card off the board; a restore wears nothing
until the host's board brings the card back.

The `park` op (T-1090) parks the ticket's agent from the same sheet, the
desk's `x`, under `ParkAgent` on the session the card names: the host's
`sleep_one`, so a working agent, or one waiting on a question, refuses. The
sheet offers it only while the card reads `idle` or `rate limited`, above
Archive, whose note then says to park first; the card wears the agent asleep
until the answer, and the sheet stays open for the archive. A start wakes it.

A landed ticket turns teal once the host's board says it was picked up
(`picked`: `by` is `desk` when its page was opened in the TUI, `agent` when an
agent started on it, `at` in milliseconds). The Sent list keeps it across a
reload.

A pairing QR in the TUI's Remote Control dialog opens `/#pair=<code>`. The
fragment never reaches the relay. The page fills the code in, drops the
fragment from the address, and waits for Connect.

A page the service worker served from its kept copy has `data-page="kept"` on
`<html>`. It opens no socket (the relay may have moved on since the copy was
made), shows the remembered board and Sent, seals new tickets with a clock, and
asks the network every five seconds, past the worker (`cache: "no-store"`),
whether the relay is back. When it is, the page reloads itself into the relay's
own page, unless the new-ticket sheet is open.

`until` in `ux.test.js` polls with `page.evaluate`, which awaits a predicate's
promise. Playwright's `waitForFunction` does not: a pending Promise is truthy,
so an async predicate passes at once.

The compact page (T-1208). The phone's tab bar is Inbox (the agents by state),
Board, New ticket, Sent and Settings; every control stays at least 44 px tall,
and the compactness is type, spacing and one-line rows: a card with no tags
carries its key (and the Inbox its column, which leaves under 400 px so the
title keeps its room) on the title's line (T-1219). A
card's left edge wears its first tag's tint, as the TUI's tag bar does. The
header's pill counts the agents that need you, stopped, work and idle, a dot
and a number each; on a narrow page the quieter counts give way before the
board's name does. An agent that crashed or was logged out in the last day, on
a ticket outside the board's last column, is listed under Stopped
(`exit.reason`, on a host that says why), with Resume, the `resume` op (feature
`resume`): the same session's conversation taken up again, with the words
typed, their pictures and a picked tier when there are any (the field's Send,
as every send of words with a picture, waits while a picture is still being
read, so none goes without it; the page's Resume button takes that same road when
there are words or pictures in the field, and resumes at once when there are
none); Start fresh is the
`start` op on the free seat, and its sheet says the old conversation is left
behind. The stopped agent rides the board reply's `stopped` (T-1218), where no
agent holds the seat, and the page reads it as the ticket's agent: `agent`
stays the held seat, so a page from before still offers its Start. A Codex
agent still stopping reads `stopping`, with neither offered: its card and
its page say "Stopping…", and the field keeps words until it has stopped. A logged-out
agent says a login at the terminal comes first. A person's own kill, a quit or
a clear, an older stop or one on a finished ticket is only idle, and stays
resumable on its ticket page. A permission's command and each of its other
fields (T-1218: its own name and value), or a trusted folder, too long for its
box says so and shows the whole of it on one press: nothing is approved
unseen. The Inbox card approves only a request that is its command and at
most its description; one with more fields names how many and is answered on
its ticket page, where each is drawn. An answer's line says what was answered
(Approved once, Denied, the option picked, which is ticked). The ticket page
has three tabs: Chat (the conversation), Terminal (the agent's pane,
`preview`) and Notes; a tab that cannot be used (no agent, a parked, stopping
or stopped one, the terminal away) is never the selected one, and the Terminal
pick is remembered as `mesophon-view`. Its header's tags end whole, with "+N"
for the rest; the line opens the card sheet, which shows the whole title and
every tag (on a host that edits nothing, the line opens in place). On a host
that says `keys`, the Terminal tab's foot is a key bar and a typed line, each
press one `keys` op ({ key } or { text }) into the ticket's agent session
alone; the line's ⏎ is Enter when it is empty, so every key is in view at
360 px. With the terminal preview focused, Enter sends the key to the agent
and keeps any draft in the line field. An empty composer over a working turn
is Stop, an Escape the same way.
The typed line belongs to its conversation, kept as the field's draft is:
another ticket's Terminal tab never shows it, so it never goes to that agent.
A typed line (at most 512 bytes) goes first, and its Enter only once the host
answered it `edited`, 150 ms behind; a refused line sends no Enter and stays in
the field. One line at a time: while a line and its Enter are on their way, the
⏎ rests, and the field clears only if it still holds that line. The bar rests
only while the page answers the agent's dialog on a card (a permission not
expired, a plan, a question it answers, the folder trust; the board's
`agent.card_answers` is the host's word on a dialog where it says); at any
other stop the keys go in and answer the agent's own dialog, and the bar says
so (T-1218). The host holds a pane's next key for 500 ms after an Escape, and
takes none while it is still typing input of its own there. Chat and the
screen stay on their newest line when the viewport shrinks (the keyboard
opening). While the page retries and its last attempt got past the relay, the
pill says Computer away and the strip that the relay answers and the terminal
does not. A ticket's shells are the terminal's: the page draws no shell mark
and opens none. Settings picks the page's theme: by default it follows the
terminal's (the board reply's `theme`, which the TUI tells its daemon; the
device remembers the last one, as `mesophon-worn`, and wears it at load), or
one of the fifteen, or the device's appearance; and a density, compact or
comfortable.
