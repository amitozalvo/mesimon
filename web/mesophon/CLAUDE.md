# web/mesophon

Loaded when a session works under this directory; the root `CLAUDE.md` still applies.

**Mesophon (`web/mesophon`) has no build step.** The relay serves it as it is, under a CSP with
no inline style or script: styling is classes in `style.css`, and Preact/htm are vendored plain
modules with no bare imports (`vendor/README.md`). Its view subscribes to `store.js` in a layout
effect, never after paint, or a fast boot's emit is lost and the page freezes at "Starting…".
A paired phone's writes are `Action::FileTicket` into a column, `Action::StartAgent` on a ticket
(T-498, under `authorize_execution`), the card edits `MoveTicket`/`RenameTicket`/`TagTicket`/
`ChooseWorkspace`/`ArchiveTicket` (T-530, T-642, T-737; each is `Mutate` for every other principal, so `place_ticket`
asks `MoveTicket` of every mover), `Annotate` on a ticket's notes (T-532), `ParkAgent` on the
session its card shows (T-1090, the desk's `x` behind the daemon's sleep gate), `CrownTicket` on a
ticket (T-1182, the desk's `^o`; the owner's alone, denied to every other principal), `ApplySetup` on a
crowned ticket for deciding or undoing a setup proposal on the computer that holds it (T-1755; checked
against fresh disk state, shared-column ownership and the write allowlist), `PressKeys` on the
agent session a card names (T-1208, the Terminal tab's keys and Stop; the daemon's `control_target` refuses a
shell, a terminal or a dead pane; T-1218, the person's decision: at a dialog the phone answers on a card the
keys are refused, and at every other stop, `Unknown` and an expired card included, they go in and answer the
agent's own dialog, any option it offers; never beside input the daemon owes the pane, nor within 500 ms of
an Escape) and a stopped agent's `resume` under `StartAgent` (T-1208), which also wakes a sleeping helper on its own
session (T-2109, `helper_writes_v1`; a helper is never started from here, and its prompt, queue and mail name
its session, never the ticket's agent): never widen `Paired` to `Mutate`, which also
reaches `PromptColumn`, merges and deletes, and a filed ticket starts nothing by itself. Every
side of the control socket drops a peer on a frame it cannot parse, so mail frames go only where
they were asked for: a host sends `Collect` after `ControlMail` answered, and the relay sends
`Mail` only then.

## Browser checks

From this directory run `node --test state.test.js assets.test.js` for state and
packaging. Iterate on the affected browser flow in one engine and viewport:

```sh
MESOPHON_UX_FLOW=notes MESOPHON_UX_ENGINE=chromium MESOPHON_UX_SIZES=phone node ux.test.js
```

| Source area | Flow names for the inner loop |
| --- | --- |
| Board, lists, shell, awareness, drafts, settings and theme contrast | `navigation` |
| Filing, delivery and Sent | `ticket`, `mail-prompt` |
| Coming back: silent sockets, a held Send, what a drop cut off | `resume`, `mail-prompt` |
| An outage’s words: the chip says it once (phone) | `offline`, `shelf` |
| Starting, model/tier choice, terminal keys and resume | `start`, `tier`, `terminal` |
| Ticket edits and drag, workspace, archive and crown | `edit`, `workspace`, `archive`, `crown` |
| Helpers: the row of names and reading them; their words, queue, letter and wake | `helpers`, `helper-writes` |
| A message that did not go, or may not have, and the waiting line: one line under its bubble, on any seat | `not-sent`, `send-once`, `sent-bubbles` |
| Pictures going up: a photo’s JPEG, a screenshot’s PNG, eight at once, what a failed send lets go, an older host | `pictures` |
| Questions, notes and pictures, conversation, offline shelf | `batch`, `notes`, `chat`, `shelf` |
| The conversation's scroll: anchors, a held tail, the keyboard, a tab away | `scroll`, `chat`, `hands`, `hand-keys` |
| Walking hands, following links, and the count on a phone’s Back | `hand-walk`, `hands`, `hand-keys`, `hand-links` |
| New words arriving: the thinking block, line-by-line rows, words crossing over (motion on) | `arrive`, `scroll`, `chat` |
| The live step and the running call's own row (one call, one row) | `one-call`, `arrive` |
| Ticket tabs (tablet and phone) | `tabs` |
| Phone motion: ticket slide, drag-back, finger-following tabs & columns, and reduced motion | `slide`, `back` |
| A crown’s setup proposal: its sheet, and answered in its card (phone) | `proposal`, `proposal-card` |
| The message box’s row and the Inbox rows’ shared edges (phone) | `composer-row`, `inbox-align` |
| Pairing, history, keyboard, service worker, a release reaching a kept page, rejected credentials, oversized board, forgetting a board (phone) | `pair-link`, `back`, `keyboard`, `kept`, `release`, `refused`, `big-board`, `forget` |

Filters accept comma-separated names. After a web change, run the full
`node ux.test.js` matrix once. A docs-only rebase needs no browser rerun.
Both direct and npm invocations use `ci/test-run.py` for the disk reserve,
deadline and child cleanup. Every selected engine/viewport gets its own server
and `test-results/run-*/<engine>/<size>/`. Set `MESOPHON_UX_JOBS=1` for serial timing.
A control acts only once it has sat still for 500 ms (`guardPresses`, T-1970), so
in the suite a locator's `click`, `tap` and `check` wait as a person does: until
the control can be pressed, then until it has dropped `data-wait`. A press by
coordinates (`touchscreen.tap`, `mouse.click`) and `locator.clickNow()` do not
wait: use them to show a refusal, and give a deliberate raw press its own 510 ms.
The waiting about doubled the suite: the full matrix takes 18 to 20 minutes, so a
direct `node ux.test.js` is bounded at 40; under your own `ci/test-run.py` pass
`--timeout 2400`.
`MESOPHON_UX_CHECK=<regex>` runs only the matching checks of navigation's tap walk.
The first selected navigation case sweeps all fifteen themes. Every navigation
case does so when `style.css` or `themes.js` differs from the branch point with
main, or when explicitly requested with `MESOPHON_UX_THEMES=all`.
