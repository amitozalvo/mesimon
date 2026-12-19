<!-- Plain copy of the findings Artifact for ticket T-1890 (phase 1 and its live pass), 2026-12-17.
     Artifact: https://claude.ai/artifact/HFWNpbJX3kLgribXaFyFTM . Screenshots live there and
     under target/phone-walk/ (or the run's --out) on the machine that ran the walk. -->

# On a slow phone, Remote Control shows your words twice and can send them twice

> **Status on 2026-12-20.** This is a record of a walk on v0.1.0-beta.28, kept as evidence. It is
> not a list of today's defects. The text below the line is as written on 2026-12-17; the table
> here says what `docs/STALE-MAP.md` and `CHANGELOG.md` record as changed since. Every fix named
> is in the source at v0.1.0-beta.29 (2026-12-19). No row was walked again for this table.
>
> | Finding | Status | Record |
> |---|---|---|
> | B1 · new words joined onto the sent ones | Fixed | T-1933: Send clears the field from the tap. `CHANGELOG.md`, beta.29: "Send clears the phone's message field immediately." |
> | L1 · words in the box and the chat at once | Fixed | T-1933, the same change. No new timing was measured. |
> | B8 · "Stopping the turn…" never resolves | Fixed | T-1903, which names B8: cleared at 2.57 s on a live walk. |
> | N2 · one tool call drawn twice | Fixed | T-1904, which names N2. Not walked live again. |
> | N3 · raw tool names in tool rows | Fixed | T-1926, which names N3. |
> | I3 · tool summary order and case drift | Fixed | T-1926, which names I3. |
> | L4 · a fixed 3 s pause before each retry | Fixed | T-1902: the first retry is immediate; after a 10 s cut the board was back 0.7 to 0.9 s after the link. |
> | U2 · square blue tap highlight on Android | Fixed | T-1925. |
> | B3 · back from the background at "Pair again" | Partly | T-1902: a frame that fails now reconnects and no longer sends the page to pairing. The frame that caused this walk's case is still unknown. |
> | B7 · stale control sockets after a stall | Partly | T-1902: a retry timer that replaced a live socket without closing it is cancelled. The record does not name this finding, and the socket count was not compared with this walk's. |
> | B6 · "[200~" after a Stop | Not reproduced | The live pass below: it was the stand-in agent's. |
> | B2, B4, B5 | No record of a fix | T-1950 gave every phone write an operation ID that the computer checks, which bears on B2's second copy; no record says B2 is closed. |
> | L2, L3, L5 | No record of a fix | |
> | I1, I2, I4, I5, I6, I7, I8 | No record of a fix | |
> | U1, U3, U4, U5, U6, U7, U8 | No record of a fix | |
> | N1, N4, N5, N6, N7, N8 | No record of a fix | T-1945 words a used or expired pairing code plainly, which is close to N8; it tested a reused code, not a link from before a restart. |
>
> "No record of a fix" means the repository does not say. Later work redrew most of these screens,
> so a row may no longer apply as written.

---

I walked Remote Control as a phone user: Android Chrome and iPhone Safari screens, touch, a real relay and daemon, over a shaped network (none, good 4G, poor 3G, a 10 s dropout, 30 s in the background). Your report reproduces on every send. Worse: two roads send the same words twice, typing right after Send glues your new words onto the old ones, and once in three tries coming back from the background threw the phone out to “Pair again”.

Phase 1 of this ticket: evidence only, nothing changed in the page or daemon. The first walk used the sandbox’s scripted stand-in agents. The live pass (2026-12-17, real Claude Code agents on a throwaway board) re-checked 7 phase-1 rows (4 confirmed, 2 changed, 1 not reproduced) and added 8 new findings. Misses and what was not walked are at the end of each pass.

- **0.67 s** your words in the box and in the chat at once, every send on 3G (12.6 s across a dropout)

- **2** ways to deliver the same message twice

- **21 s** from opening the link on 3G until Connect works (1.8 MB, nothing compressed)

- **1 in 3** returns from 30 s in the background that ended at “Pair again” (Chromium)

## The worst six, frame by frame

Android Chrome emulation, 393×851. Swipe the frames sideways on a phone.

### B1 · Typing right after Send glues the new words onto the sent ones

Steer a working agent, tap Send, start typing at once. The box still holds the sent words until the computer answers, so the new words land after them; the box is never cleared, and the next Send sends the first message again. Every engine, every network.

- (frame: The box holds First thought before Send): **Before** “First thought…” typed.

- (frame: The ghost shows First thought while the box reads First thoughtNex): **During, 0.1 s** Sent bubble above, the box still holds it and the new typing joins it: “qd4y9Nex”.

- (frame: The box keeps First thought and Next thought joined): **After** “First thought …Next thought …” stays in the box for good.

### B2 · During a dropout Send stays live, and a second tap queues a duplicate

The connection drops right as the message leaves (it did reach the computer). For 12.6 s the words sit in the box and as a ghost, Send is live and says it will queue for when the terminal is back. Tapping it again delivers the message and queues a second copy.

- (frame: Message typed before the dropout): **Before** Message typed, network fine.

- (frame: Ghost and box both show Cut forward, composer says Queues when your terminal is back): **During** Words twice, “Queues when your terminal is back”, Send live.

- (frame: Delivered once, a second copy queued after its turn): **After** Delivered once and queued again (“queued · after its turn”), with three status lines in the chat.

### B3 · Back from 30 s in the background with no signal: “Pair again”

Chromium, good 4G: the page was frozen for 30 s with no data, then resumed. It reconnected, worked for a minute, then showed “Connection did not verify. Pair again from the host.” and dropped to the pairing screen. 1 of 3 Chromium tries, 0 of 2 WebKit. The tab was left holding four control sockets after the stall.

- (frame: Ticket open before going to the background): **Before** Ticket open, connected.

- (frame: Back from background: moon icon, As of, Queues when your terminal is back): **Back** “As of 09:13 PM”, moon icon: the page blames the terminal.

- (frame: Pairing screen with Connection did not verify. Pair again from the host.): **A minute later** Thrown out to pairing.

### B4 · Phone offline, Send says the terminal is out of reach, and the sheet outlives the outage

With the phone’s own network gone, tapping Send opens “Your terminal is out of reach”. The terminal was fine; the phone was not. When the network came back and the page said Connected, the sheet was still up, asking to queue the message for later.

- (frame: Phone offline, page reconnecting): **Before** Network gone; the page notices.

- (frame: Sheet titled Your terminal is out of reach): **During** Blames the terminal.

- (frame: Same sheet still open after the network returned): **After reconnect** Still asking “Queue for later”.

### L1 · Your report: the words in the box and in the chat at once

Every send shows a faded bubble at once but clears the box only when the computer answers. On 3G both show the same words for about 0.6 s; on 4G 0.2 s; across a dropout 12.6 s.

- (frame: Message typed): **Before** Typed.

- (frame: Faded bubble with a clock, the same words still in the box): **During, 0.06–0.7 s** Bubble with a clock below, same words in the box.

- (frame: Bubble settled, box empty): **After, 1.75 s** Settled.

### B5 · A message lost in a dropout: the bubble vanishes and only “Delivery unknown” remains

The connection drops before the message reaches the computer. The bubble stays 12.6 s, then disappears; the words are back in the box with no word on the box itself. The only explanation is a red line higher in the chat.

- (frame: Message typed before the dropout): **Before** Typed.

- (frame: Ghost with clock, Queues when your terminal is back): **During** Bubble with a clock, the box still full.

- (frame: Bubble gone, words in the box, red Delivery unknown line above): **After** Bubble gone, words back in the box.

## Live pass: real agents

A throwaway board on this Mac with its own daemon and repository, its own relay sign-in, reached through the same relay and shaper. The agents were real Claude Code sessions using this Mac’s existing login: a Haiku worker at low effort, and a Sonnet crown at medium. No token or credential file was made, copied or read. Android Chrome emulation on good 4G and poor 3G, plus a look at the same conversations on iPhone Safari emulation with no model calls.

- **2.2 s** a steer into a running turn sat in the box and the chat at once (the stand-in showed 0.07–0.26 s)

- **42 s** after the first agent started, the phone was thrown out to “Pair again” with no stall

- **9** live turns: 6 Haiku, 3 Sonnet

- **8 new** findings; of 7 phase-1 rows re-checked live, 4 confirmed, 2 changed, 1 not reproduced

### Phase-1 rows re-checked with real agents

| # | Verdict | Seen live | Check |
|---|---|---|---|
| B3 | Confirmed | “Connection did not verify. Pair again from the host.” 42 s after the first agent started, while the folder-trust card was up. Both phone sockets closed in the same millisecond, the way the page closes them itself. No stall and no network change. It did not recur in 100 s idle on the same card, or in the next 20 minutes. | Strip LA. The probe now logs every control-socket frame and close, so the next one shows which frame did it. |
| L1 | Confirmed, worse | Words in the box and the chat at once: steer into a running turn 2.18 s (4G); plain sends 0.63–0.84 s (4G) and 0.52 s (3G). The real row lands before the box clears. | Strip LB; `drive.mjs send` `twice.ms` |
| L3 | Confirmed | A queued follow-up was on screen nowhere for 0.08 s between its bubble and its queued row (4G). | `send` mode queue: `gone.ms` |
| I1 | Confirmed | Back from 30 s in the background: “Terminal away · waiting for mesimon” for 3.4 s and “Queues when your terminal is back”. The phone was the one away. | Strip LD, during |
| B8 | Changed | A real Stop works: the Stop button went within 2.7 s and an “interrupted” line landed. But “Stopping the turn…” stays above it with its ellipsis for good, in the page that tapped Stop only (a fresh page does not draw it). | Strip LC |
| I5 | Changed | A real decision hand shows “Answer”, which opens Yes / No radios with “Clarify…” and “Close”. The question still repeats as a chip above the box. After a question sent back and answered, the hand still reads “Waiting for claude”. | Strip LE |
| B6 | Not reproduced | The message after a Stop reads exactly as typed and leaves no faded twin. The “[200~” and the stuck ghost were the stand-in’s. | `send` after `tap #stop` |

### New, only with real agents

| # | What I did | Expected | Seen | How often | How bad | Network | Check |
|---|---|---|---|---|---|---|---|
| N1 | Sent a question back from a hand, then 30 s in the background | My question, as I typed it | On return, my question showed as the agent’s machine text: “decision hand 01MA2V6C… · revision 2 > Should stats.py print JSON? The person asks: … Update this ask or withdraw it if resolved.” It became my plain words 3.5 s later, and the conversation reflowed under me. | 1 of 1 | High | 4G + stall | `drive.mjs freeze` right after “Send question” |
| N2 | Watched a turn run one shell command | One row for one call | “Sleep for 25 seconds” drawn twice: once as a finished row, once as the live row | 1 of 1 | Medium | 4G | Strip LB |
| N3 | Read any turn’s tool rows | Plain words | Raw tool names: “1 mcp__mesimon__get_tic…”, “1 mcp__mesimon__raise_hand”, “1 ToolSearch”, and “mcp__mesimon__propose_change” as a row of its own | Every turn (9 of 9) | Medium | All | Strips LB, LE |
| N4 | Watched a 4-sentence reply arrive on 4G | Steps as they happen, words as they come | For 62 s the phone showed one tool row (“Locate server.py in the repo”). Three later tools appeared only folded into the summary at the end, and the reply arrived whole in one frame at 80 s. | 1 of 1 long turn | Medium | 4G | `watch` t1-reply-4g: `chars` 236 → 568 in one sample |
| N5 | Tapped Clarify… on a hand | The question field focused, keyboard up | The field opens with focus left on the page: a second tap before you can type | 1 of 1 | Medium | 4G | `eval` document.activeElement after the tap |
| N6 | Looked at the delivery picker with nothing running | One idle state | “Queue” after a stopped turn and after a hand (Chromium); “Steer” on a fresh page (WebKit) | Every idle look | Low | All | Strips LC, LD |
| N7 | Tapped “Undo settings” on an approved crown proposal | A confirmation where I tapped | “Confirm undo / Cancel” opened inside the hand card higher up, above the crown’s later messages. Undo itself worked (“Undone 1 of 1”). | 1 of 1 | Low | 4G | Strip LE, after |
| N8 | Opened a pairing link minted before the computer’s mesimon restarted | “This code expired, make a new one” | “Pairing did not complete. Check Remote Control on your computer. If it says Waiting, let the linked …” | 1 of 1 | Low | 4G | `live.py restart`, then the old link |

### LA · Thrown out while the first agent waited on the folder-trust card

- (frame: Starting the agent): **Start** Agent started from the phone.

- (frame: Trust this folder card): **36 s** The trust card, waiting for an answer.

- (frame: Pairing screen: Connection did not verify): **42 s** Pairing screen. No stall, no network change.

### LB · A steer into a running turn: 2.2 s in both places, and one call drawn twice

- (frame: Steer typed while the agent sleeps): **Before** Typed while the shell command runs.

- (frame: Faded bubble and the same words in the box, two Sleep rows): **During, ~1 s** Faded bubble with a clock, same words in the box; “Sleep for 25 seconds” twice.

- (frame: Steer settled): **After, 2.2 s** Settled.

### LC · A real Stop: it stops, but “Stopping the turn…” never resolves

- (frame: Turn running): **Before** The turn running.

- (frame: Stopping the turn line): **Tap** “Stopping the turn…”.

- (frame: interrupted under a still pending Stopping line): **After** “interrupted” lands; the ellipsis line stays.

### LD · Back from the background: my question shown as the agent’s machine text

- (frame: Question sent back): **Before** Question sent from the hand.

- (frame: decision hand id, revision 2, Update this ask or withdraw it): **Back, 1 s** Machine text in my bubble, “Queues when your terminal is back”.

- (frame: Plain question and the agent's answer): **3.5 s** Swapped for my words; the answer that came meanwhile is there.

### LE · A real hand, and a crown’s proposal approved from the phone

- (frame: Decision hand opened: Yes, No, Clarify, Close): **Hand** Yes / No, Clarify…, Close; the chip repeats the question.

- (frame: Proposal sheet: New tag QA in group 2, Approve): **Proposal** “mcp__mesimon__propose_change” as a row above it.

- (frame: Approved, Applied its one change, Undo settings): **Approved** Applied; Undo then confirmed inline higher up.

### Tokens, each turn

| # | Turn | Model | Calls | Fresh in | Cache write | Cache read | Out |
|---|---|---|---|---|---|---|---|
| 1 | Explain (my brief named a file the demo lacks) | Haiku | 5 | 10 | 28,908 | 183,752 | 1,296 |
| 2 | Sleep 25, with a steer | Haiku | 2 | 6 | 475 | 96,967 | 205 |
| 3 | Queued follow-up | Haiku | 1 | 2 | 160 | 48,944 | 6 |
| 4 | After Stop, on 3G | Haiku | 1 | 2 | 468 | 49,110 | 4 |
| 5 | Raise a hand | Haiku | 3 | 8 | 1,061 | 149,575 | 323 |
| 6 | Question sent back | Haiku | 1 | 4 | 145 | 50,639 | 128 |
| 7 | Crown: propose | Sonnet | 4 | 8 | 34,480 | 142,730 | 438 |
| 8 | Crown: told approved | Sonnet | 1 | 4 | 73 | 53,802 | 28 |
| 9 | Crown: told undone | Sonnet | 1 | 4 | 89 | 53,875 | 39 |
| All | Total |  | 19 | 48 | 65,859 | 829,394 | 2,467 |

Over the six turns the budget allowed: the crown answers each decision with a turn of its own, and one turn went to a brief of mine that named a missing file. No turn ran away. Every call rereads Claude Code’s own ~50k context from cache, so cache reads dominate.

- **Known, recorded not walked** (Astra’s T-1888 review, present at 1098347d): with a question’s answer field open and the keyboard up, two replies can arrive with no pill and no fade; and the first tap on Jump with the keyboard up misses.

- **Not walked live:** a tier or provider dialog (none came up: no tool asked permission), a tier switch on a queued turn, a long streamed reply on 3G, turns on WebKit (looked only), B1 with a real agent, the real phone.

- **Misses:** the first Chromium page load stalled once on a few file connections through the shaper (one `ERR_INVALID_HTTP_RESPONSE`); a reload was fine. That is the rig’s, not counted. One send’s record failed after the send went out; its numbers come from the probe’s frames.

- **Ran on:** mesimon 0.1.0-beta.28 (1098347d), a private copy pinned for the run; Claude Code 2.1.352; claude-haiku-5-5 and claude-sonnet-5-5. Claude Code added the throwaway folder to its own project list when the trust card was accepted. Everything else the run made is removed.

```
python3 -B ci/phone-walk/live.py up        # after the shaper is up (run.sh)
node ci/phone-walk/drive.mjs --out DIR     # then POST /do steps, see its header
python3 -B ci/phone-walk/live.py tokens --dir RUN
python3 -B ci/phone-walk/live.py down --dir RUN
```

## Buggy

| # | What I did | Expected | Seen | How often | How bad | Network | Check |
|---|---|---|---|---|---|---|---|
| B1 | Tapped Send, typed the next message at once | Empty box, then my new words | Sent words stay in the box with the new ones joined on; never cleared | 6 of 6 | High | All | `send` “new draft at once”: `draftKept` false |
| B2 | Connection dropped as the message left; tapped Send again | One message | Delivered once plus a queued second copy | 2 of 2 | High | 4G + 10 s cut | `cut` “forward, Send again”: row 1 + queued 1 |
| B3 | 30 s in the background, no signal, then back | Catch up and carry on | “Connection did not verify. Pair again from the host.” and the pairing screen | 1 of 3 Chromium, 0 of 2 WebKit; live: 1 more, with no stall | High | 4G + stall | `stall` then `terminal`; shaper log: both sockets closed, none reopened |
| B4 | Phone offline, tapped Send | “You are offline; it goes when you’re back” | Sheet “Your terminal is out of reach”, still open after reconnecting | 2 of 2 | Medium | 4G + 25 s cut | `offline`: `awaySheet.openAfterReconnect` true |
| B5 | Connection dropped before the message arrived | Told it was not sent, near the box | Bubble vanishes after 12.6 s; words silently back in the box; one red line in the chat | 5 of 5 | Medium | 4G + 10 s cut | `cut` “drop” |
| B6 | Stopped the turn, then sent a message | One bubble with my words | The row reads “[200~Carry on…” and its faded twin never clears (ghost and row both stay). Live: not reproduced, the stand-in’s | 2 of 2 stand-in, 0 of 1 live | None live | 4G | `stop`; stand-in agent: the “[200~” may be the stand-in’s, the stuck twin is the page’s exact-text match |
| B7 | Left a dropped connection | Old sockets closed | Four control sockets open from one tab after a stall (two stale until the tab closed) | 1 of 1 looked at | Medium | 4G + stall | shaper `/state` sockets after `stall` |
| B8 | Tapped Stop on a working agent | Turn stops, Stop goes | “Stopping the turn…” stays, Stop stays. Live: changed, Stop works in 2.7 s, the “Stopping…” line never resolves | 2 of 2; live 1 of 1 | Medium | 4G | Stand-in ignores Escape: needs a real agent |

## Laggy

| # | What I did | Expected | Seen | How often | How bad | Network | Check |
|---|---|---|---|---|---|---|---|
| L1 | Sent a message | Words move from the box to the chat in one step | Both at once for 0.02–0.12 s (none), 0.07–0.26 s (4G), 0.52–0.67 s (3G), 12.6–13.1 s (cut). Live: 0.63–0.84 s (4G), 2.18 s for a steer into a running turn | Every send measured | High | All | `send`: `twice.ms` |
| L2 | Opened the pairing link cold | Usable in a few seconds | Connect usable after 0.2 s / 1.9 s / 21.4 s; the 761 KB Wasm alone 8.6 s on 3G; 1.8 MB, no compression | Every cold open on 3G (7) | High | 3G | `pair`: `pairableMs`, `wasmMs` |
| L3 | Queued a follow-up | Bubble becomes the queued row | Words on screen nowhere for 0.1 s (4G) and 0.6 s (3G) between the two | 4 of 4 on 4G and 3G | Medium | 4G, 3G | `queue`: `gone.ms` |
| L4 | Waited out a 10 s dropout | Back within a second of the network | Back after 12.5 s: a fixed 3 s pause before each retry | Every cut | Medium | 4G + cut | `cut`: `rowMs` − 10 000 |
| L5 | Tapped Jump to latest | Snap down | 0.85 s scroll each time | Every time | Low | All | `scroll`: “Jump to latest” `ms` |

## Inconsistent: controls, spacing, type, wording

| # | Where | Seen | How bad | Check |
|---|---|---|---|---|
| I1 | Phone offline | Three different blames, all on the terminal: “Queues when your terminal is back”, “Your terminal is out of reach”, “Terminal away · waiting for mesimon”. The phone was the one offline. | Medium | `offline`, `stall`, `cut` frames: `connection`, `send` |
| I2 | Status lines in the chat | One send across a dropout writes “Delivery unknown…”, “Saved in this browser. It goes out when the relay answers.” and “Queued for claude.”: three styles, three places, one message | Medium | Strip B2, after |
| I3 | Tool summary rows | Order and case change row to row: “Read 1 file, 26 Add, 26 Run” then “22 Tune, read 1 file, 21 Add” | Low | Any ticket screenshot |
| I4 | Ticket key on cards | Inbox puts “TODO · T-1” at the right of line two; an untagged card puts “T-3” beside the title; Board puts it under the branch icon | Low | `pair` shots: Now, Board |
| I5 | A question hand | “Include expired links?” offers only “Lower” and “Clarify…”, and the same question repeats as a chip above the box. Live: changed, a real hand offers Yes / No, Clarify…, Close; the chip still repeats it | Medium | `hand` “the hand arrives” |
| I6 | A batch of questions the card cannot answer | Options drawn like live ones, the reason in small text at the bottom | Low | `replay.mjs` “question batch” |
| I7 | Delivery picker | “Steer” and “Queue” chips differ in width; the Queue chip stretches | Low | `replay.mjs` “batch-open” |
| I8 | Note one byte over | Counter reads “32.0 of 32 KiB” (red) while over; Save stays live at the top, the error appears at the bottom | Low | `note` “one byte over” (T-1887 is on it) |

## Ugly or clunky

| # | Where | Seen | How bad | Check |
|---|---|---|---|---|
| U1 | After Send | Focus leaves the box for the page; on a real phone the keyboard likely drops after every message | Medium | `send` frames: `focus` goes to body; needs the real phone |
| U2 | Tapping any button on Android | A square blue tap highlight over rounded buttons (Approve once, Send) | Medium | Strip B1 during; `replay.mjs` approve |
| U3 | First message of a ticket | Title glued to the body: “Rate limiting At most 20 new links…” | Low | Any ticket’s first bubble |
| U4 | Ticket header | A “!1” badge with no label | Low | Ticket shots |
| U5 | Cards | Branch icon with a trailing dot on every card, unexplained | Low | Now, Board shots |
| U6 | Top of a started ticket | “An agent is working ✓✓ 09:04 PM” reads like a sent message’s receipt | Low | `hand` shots |
| U7 | The live step row | The previous step’s words cross the new one while it changes (“Run the tests” over “Run”) | Low | Strip B1 during, last row |
| U8 | New note sheet | Save pill sits against the sheet’s right edge | Low | `note` shots |

## What held up

- A message that reached the computer before a dropout landed exactly once (5 of 5), unless Send was tapped again.

- A double tap on Send sent one message (6 of 6).

- Scrolled back while the agent worked: the row being read did not move (0 px, every run).

- Jump to latest landed at the very end every time.

- Take back of a queued message: 0.13–0.6 s.

- After 30 s in the background, new rows arrived within 0.1–3.4 s of coming back (5 runs).

- Terminal tab drew within 0.07 s on every network.

- A 32 KiB note saved in 0.2 s on 3G.

## Not walked, and why

- **Real agents.** No Claude token for the sandbox here, and I did not make one. The worker streaming, tool runs, a real Stop and resume, a tier switch on a queued turn, provider dialogs and a crown proposing and undoing a tag all wait for the live pass.

- **The real phone.** The keyboard (U1), a real suspend and a cell handover need your phone for five minutes over USB.

- **Replay breadth, partly.** Permission and question cards were drawn; plans, clarify, stale and retry, hand piles, photo and file upload, offline drafts across a reload and a warm upgrade were not.

- **Misses.** B3 did not recur in two later Chromium tries; WebKit cannot be frozen like Chromium, so its background was a visibility change only. WebKit scroll is driven by the page, not a finger. Screenshots lag the frame counts by up to 0.2 s; the numbers come from the frames.

- **Unscripted thumb pass.** Not done; it belongs on the real phone.

- **Board state carried over** between runs (one demo board), so later shots show earlier test messages.

## The rig, to replay any of this

Committed under `ci/phone-walk/`. A sandbox of its own (relay, PostgreSQL, a mesimon host on the demo board), a TCP shaper on the page’s address so every byte both engines send waits as on a phone, and a probe that records what shows of your words every animation frame.

```
ci/phone-walk/run.sh                         # sandbox, walk, replay
ci/phone-walk/run.sh walk --engines chromium --profiles 4g --flows send,cut
ci/phone-walk/run.sh replay
ci/phone-walk/run.sh down
node --test ci/phone-walk/shaper.test.mjs
```

Core 1098347d (page and daemon unchanged), relay 7ff9e3a, page files fe19499329c46328, Chromium 153.0.8010.12, WebKit 26.6. Profiles: 4G 80 ms, 12/3 Mbit/s; 3G 450 ms, 0.75/0.2 Mbit/s; a 10 s cut as the message leaves; 30 s stalled in the background. Video stays on the machine.
