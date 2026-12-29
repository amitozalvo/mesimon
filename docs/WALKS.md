# Walks

A **walk** is a short, scripted pass over the real surface (TUI or Mesophon) that a person would
use, run by the standing `verifier` ticket on an `opus` session. It exists because the owner kept
finding bugs the unit tests and goldens could not: states reached only by crossing a restart, an
idle asker, a narrow screen. Every owner-found bug adds a row here, capped at 20; when full, merge
or retire the weakest row first.

## When a walk runs

- **Before every `U`** (handover): the whole list below.
- **Before merge**, when the diff changes a golden or `person_hands` code: the rows that touch
  that area, plus any row the diff could reach. When it changes scroll or overlay geometry:
  row 12.
- **Before merge, by the owner**, when the diff draws a character outside ASCII and outside L1's
  allowlist (`test_no_drawn_structure`, which sweeps only U+2500–U+259F, so any other codepoint
  counts too): a screenshot of the owner's own terminal app and font shows each new glyph as
  designed, no box or blank in its place. A tmux capture shows the codepoint, not whether the font
  has it (T-1747's supplementary blocks). This is no row: a headless walk cannot see a font.

Verdict, one line each: `WALK PASS` (every row seen as written), `WALK FAIL` (a row differs), or
`INCONCLUSIVE` (the row could not be driven or read). `WALK PASS` is a hard gate: no `U` and no
merge without it. `WALK FAIL` carries the frame (or PNG path) and the exact keys that produced
it. `INCONCLUSIVE` is a failure to fix, in the fixture or the walk, never a pass.

## The rows

| # | Walk | Pass looks like |
|---|------|-----------------|
| 1 | At 80×24 on `walk-rounds`, open the Catalogue proofs page, full screen at this size (T-2180), after a daemon restart with 14 closed hands from its first two turns and two open hands from its third. | Only Final proof 1 and Final proof 2 are raised (`!`). An earlier hand still on screen says `lowered by you` where it was raised, by design. |
| 2 | Answer a `question`, a `decision` and a `step` hand; wait for delivery; leave and reopen the ticket page. | None stays in `open_hands` or says `"waiting"`. |
| 3 | Select an answered / applied hand. | Its `↳ Your answer` / `↳ You applied it` rows stay unmuted and readable while unrelated transcript rows recede. |
| 4 | With the ask field open (`Mode::Input`), hover a ticket key (`T-123`) and an uncached PR link in the transcript; Ctrl+click each. | Both tooltips draw, the PR tooltip loads details, Ctrl+click opens safely, typed draft words survive. |
| 5 | Answer a hand whose asking session is idle with background tasks running (`StopReason::Background`). | Delivered at once, not stalled in `queued`. |
| 6 | Open a running `agy` turn with `Read` and `Bash` in the live pane. | One thinking line, tools below it (no duplicate truncated thought in the fade band); no shimmer on `agy`'s persisted thinking block. |
| 7 | `{` and `}` in ticket preview, diff and releases. | Each steps a quarter page, not a half. |
| 8 | Mesophon at phone and desktop widths (below). | Each bullet below holds. |
| 9 | Focus the crown on the `crown-wake-held` board while its worker finishes. | One frame shows the header’s `!1`, a visible `!` beside the crown title, and “Wake held · turn in progress” directly below the crown glyph. In colour, the reason uses the badge’s background colour against a contrasting background. In monochrome the badge is reversed and the reason is bold. |
| 10 | Approve a setup proposal with a neighboring ask open. After delivery, press `X dismiss (ends undo)`, then leave and reopen. On a fresh Approve, press `u` twice instead. | Approve applies every change; there are no per-change ticks. Dismissal keeps the applied receipt in history and the neighbor answerable. Undo restores the written changes and its delivered receipt closes. |
| 11 | On `answerable-asks`, answer the catalogue’s paper ask while the print-run ask is still open. Wait for delivery, then press Down. | The paper ask stays selected through delivery and shows its answer. Down selects the print-run ask. |
| 12 | On `walk-scroll`, open Scroll proof's ask with a draft. Wheel the preview from the tail (long list → blank rows → short reply → tail) up one notch a frame to the top, then down to the tail. | In every consecutive frame the draft, its rule and Jump to bottom hold their rows; no frame drops, doubles or flickers them, and the tail frame returns (T-1745). |
| 13 | On `crown-hand-wait`, leave the cursor on the crown. At 120×30 and 80×24 toggle `P`, then check Table View. Open the proof ticket and click `!1`. | The proof spinner becomes one grey `↯`. Only the print run lights up. The proof page shows “waiting for crown” and the question in grey. The badge jumps to the print run. Once the crown receives the hand, the bolt clears. |

Row 8, at both widths:

- reload when already paired: no signed-out or pairing flash;
- 0 running agents: no empty slot left of `|` on the top chip;
- relay unreachable: top chip only, no overflowing away banner;
- no `"Since X: 0 running"` digest brief;
- raised hands are walked from the mascot's line, with nothing between it and the prompt input;
- selected hand, at 700px and narrower: a 2px inset ring on the card, amber (`--attn`) when the
  hand is open and neutral (`--ink2`) when it is closed; wider: a tinted fill, plus the left
  accent bar;
- a running agent's activity shows once, on the one line above the prompt field, beside the
  mascot: no `Doing` row under the chat, no blue dot and no `>` command icon.

## Running a walk

**TUI.** Lay a board and drive its client in a separate tmux server, reading frames with
`capture-pane -e` (keeps colour, so muted vs unmuted rows can be told apart). Use 80×24 unless a row specifies a size.
Rows 4, 6, 11 and 12 use 120×30 so the ticket page has room for the conversation beside the session rail.

```sh
ci/demo/testboard <scenario> --bin <mesimon> --exec <driver command>
```

`--exec` prints the board's environment as JSON (`REPO`, `MESIMON_BIN`, `TESTBOARD_TMUX_SOCK`,
`TESTBOARD_DRIVER_TMUX_SOCK`, `TESTBOARD_DAEMON_PID`, …), runs the driver in the test repo, then
tears everything down. Start the client with `tmux -S "$TESTBOARD_DRIVER_TMUX_SOCK" new-session
-d -x 80 -y 24 "$MESIMON_BIN"`, send keys with `send-keys`, read with `capture-pane -ep`. Use
`--hold` instead when the driver is external (stdin kept open; EOF disposes). Scenarios:
`ci/demo/testboard --list`; the `hands-that-stay*` and `answerable-asks` ones cover hands.
If an aborted run leaves a board behind, run `ci/demo/testboard --cleanup RUN_DIR` with the
run directory printed by the launcher. Stop only processes you started, by PID. Never use
`pkill` or `killall` by pattern. macOS `pkill` treats arguments after the first pattern as
additional patterns.

The offline agy scenario starts the same pane fixture as the provider e2es. Its first prompt
starts a turn, writes the persisted thought and puts the clipped copy above the live tools.

**Where frames go.** A walk's frames stay in the walker's own checkout, under the gitignored
`walk-frames/` at its root, until the review that reads them ends: a builder's Walk note names
`walk-frames/<ticket key>/…` in the ticket's worktree, and the verifier keeps its own under its
checkout. Nothing is copied into the board's state folder. Mesophon's `ux.test.js` already
writes inside the checkout (`web/mesophon/test-results/`, also gitignored).

**Offline rows 1, 4, 5, 6, 8, 9, 11 and 12.** From the checkout root, use a fresh output directory for each
handover. The driver saves colour-bearing tmux frames (`.ansi`), readable copies (`.txt`), and
browser screenshots outside the disposable board.

```sh
out="$PWD/walk-frames/handover-$(date +%Y%m%d-%H%M%S)"; mkdir -p "$out"
driver="$PWD/ci/demo/walk.py"
walk() {
    python3 -B ci/test-run.py -- ci/demo/testboard "$1" --bin target/debug/mesimon --exec \
        python3 -B "$driver" "$2" "$out"
}
walk walk-rounds 1
walk walk-forge 4
walk walk-background 5
walk walk-agy 6
walk crown-wake-held 9
walk answerable-asks 11
walk walk-scroll 12
```

- **1.** The driver lowers the seven cover hands, sends the next person prompt, lowers the seven
  page hands, then sends the final prompt. It checks the three turns in the Claude transcript
  and captures the ticket before shutdown and on a fresh client and daemon. Compare
  `1-before.txt` and `1-cold.txt`. In both 80×24 frames, only the two final proof hands
  should be raised; an earlier one still on screen reads `lowered by you`.
- **4.** T-1 lists PR #41. With its ask field open, hover the other PR (#42) for its first
  `gh pr view` and Ctrl+click it to record the exact URL. Hover and Ctrl+click T-2, choose the
  fixture’s **Check now** decision on PR #41 and see it delivered (a hand's link is only a link,
  read by no forge: T-1780), then reopen T-1’s draft. The fixture’s `gh` and URL opener run only
  on this board.
- **5.** Read `idle ∙ 1 task` on the card; the page draws no such row (T-1896). Answer the hand, then check its
  delivered receipt, the answer in the recipient pane and the closed hand on the page.
- **6.** Compare `6-pane.ansi` with `6-final.ansi`. The raw pane has a clipped thought above
  Read and Bash. The page shows the persisted thought once above both tools. The driver
  samples its ink through a full shimmer cycle.
- **12.** The driver keeps every frame as `12-<n>.txt` and checks that the draft never leaves,
  the top line shows and the tail returns. Read the frames in order for a dropped, doubled or
  jumping edge row; the check cannot see a flicker between two captures.

Row 8 needs the Playwright version locked in this checkout and its Chromium build. From the
checkout root, run the following once if the package or browser is missing, including on main:

```sh
(cd web/mesophon && npm ci && npx playwright install chromium)
```

Pass the browser cache explicitly because testboard gives the driver a temporary home.

```sh
case "$(uname -s)" in
    Darwin) pw_cache="$HOME/Library/Caches/ms-playwright" ;;
    *) pw_cache="${XDG_CACHE_HOME:-$HOME/.cache}/ms-playwright" ;;
esac
python3 -B ci/test-run.py -- ci/demo/testboard walk-empty --bin target/debug/mesimon --exec \
    env PLAYWRIGHT_BROWSERS_PATH="${PLAYWRIGHT_BROWSERS_PATH:-$pw_cache}" \
    python3 -B "$driver" 8 "$out"
```

The browser fixture takes the empty daemon snapshot’s columns and tickets. It pairs, reloads,
and holds crypto initialization while the boot screen is visible. An observer checks pairing
visibility through to the live board. Inspect `paired-boot`, `zero-running` and
`relay-unreachable` under `$out/chromium/{phone,desktop}/`. Compare the empty phone
board with `phone/chromium-phone-idle-only.png`: one idle agent at 390 px leaves the
Live pill without a divider. At both widths the agent finishes while the page is hidden.
The walk holds the clock six minutes ahead until the Inbox shows the idle card and
checks for a return digest. Read these captures alongside `hands-jump` and
`doing` from the populated fixtures. The Doing capture uses Nord for its blue running dot.
[Reference PNGs of boot, the empty and idle-only boards, and relay loss](../ci/demo/captures/walk-8/)

**Mesophon.** From `web/mesophon`, one flow, both sizes, then read the PNGs:

```sh
MESOPHON_UX_FLOW=<flow> MESOPHON_UX_ENGINE=chromium MESOPHON_UX_SIZES=phone,desktop node ux.test.js
```

Screenshots land in `test-results/run-*/<engine>/<size>/`. Look at them; a green run is not a
walk. Relay-unreachable and first-paint-when-paired are states to set up, not assume.

## Crossing a daemon restart (rows 1, 2)

Row 1 closes its driver client and sends `shutdown` over the disposable board’s socket.
After that socket closes, a fresh client starts a daemon in the same test repo. The walk
checks that the daemon PID changed and that all 16 hand IDs and reasons survived with
the same open or closed status. Row 2 can use the same cold-open sequence under `--exec`.
Testboard cleans up the daemon that answers the socket at teardown.
