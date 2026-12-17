<!-- Plain copy of the findings Artifact for ticket T-1890 (phase 1), 2026-12-17.
     Artifact: https://claude.ai/artifact/HFWNpbJX3kLgribXaFyFTM . Screenshots live there and in target/phone-walk/ on the machine that ran the walk. -->

# On a slow phone, Remote Control shows your words twice and can send them twice

I walked Remote Control as a phone user: Android Chrome and iPhone Safari screens, touch, a real relay and daemon, over a shaped network (none, good 4G, poor 3G, a 10 s dropout, 30 s in the background). Your report reproduces on every send. Worse: two roads send the same words twice, typing right after Send glues your new words onto the old ones, and once in three tries coming back from the background threw the phone out to “Pair again”.

Phase 1 of this ticket: evidence only, nothing changed in the page or daemon. Agents were the sandbox’s scripted stand-in (no token here), so anything that depends on a real agent is marked. 29 findings below; misses and what was not walked are at the end.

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

## Buggy

| # | What I did | Expected | Seen | How often | How bad | Network | Check |
|---|---|---|---|---|---|---|---|
| B1 | Tapped Send, typed the next message at once | Empty box, then my new words | Sent words stay in the box with the new ones joined on; never cleared | 6 of 6 | High | All | `send` “new draft at once”: `draftKept` false |
| B2 | Connection dropped as the message left; tapped Send again | One message | Delivered once plus a queued second copy | 2 of 2 | High | 4G + 10 s cut | `cut` “forward, Send again”: row 1 + queued 1 |
| B3 | 30 s in the background, no signal, then back | Catch up and carry on | “Connection did not verify. Pair again from the host.” and the pairing screen | 1 of 3 Chromium, 0 of 2 WebKit | High | 4G + stall | `stall` then `terminal`; shaper log: both sockets closed, none reopened |
| B4 | Phone offline, tapped Send | “You are offline; it goes when you’re back” | Sheet “Your terminal is out of reach”, still open after reconnecting | 2 of 2 | Medium | 4G + 25 s cut | `offline`: `awaySheet.openAfterReconnect` true |
| B5 | Connection dropped before the message arrived | Told it was not sent, near the box | Bubble vanishes after 12.6 s; words silently back in the box; one red line in the chat | 5 of 5 | Medium | 4G + 10 s cut | `cut` “drop” |
| B6 | Stopped the turn, then sent a message | One bubble with my words | The row reads “[200~Carry on…” and its faded twin never clears (ghost and row both stay) | 2 of 2 | Medium | 4G | `stop`; stand-in agent: the “[200~” may be the stand-in’s, the stuck twin is the page’s exact-text match |
| B7 | Left a dropped connection | Old sockets closed | Four control sockets open from one tab after a stall (two stale until the tab closed) | 1 of 1 looked at | Medium | 4G + stall | shaper `/state` sockets after `stall` |
| B8 | Tapped Stop on a working agent | Turn stops, Stop goes | “Stopping the turn…” stays, Stop stays | 2 of 2 | Unknown | 4G | Stand-in ignores Escape: needs a real agent |

## Laggy

| # | What I did | Expected | Seen | How often | How bad | Network | Check |
|---|---|---|---|---|---|---|---|
| L1 | Sent a message | Words move from the box to the chat in one step | Both at once for 0.02–0.12 s (none), 0.07–0.26 s (4G), 0.52–0.67 s (3G), 12.6–13.1 s (cut) | Every send measured | High | All | `send`: `twice.ms` |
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
| I5 | A question hand | “Include expired links?” offers only “Lower” and “Clarify…”, and the same question repeats as a chip above the box | Medium | `hand` “the hand arrives” |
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

A message that reached the computer before a dropout landed exactly once (5 of 5), unless Send was tapped again.

A double tap on Send sent one message (6 of 6).

Scrolled back while the agent worked: the row being read did not move (0 px, every run).

Jump to latest landed at the very end every time.

Take back of a queued message: 0.13–0.6 s.

After 30 s in the background, new rows arrived within 0.1–3.4 s of coming back (5 runs).

Terminal tab drew within 0.07 s on every network.

A 32 KiB note saved in 0.2 s on 3G.

## Not walked, and why

Real agents. No Claude token for the sandbox here, and I did not make one. The worker streaming, tool runs, a real Stop and resume, a tier switch on a queued turn, provider dialogs and a crown proposing and undoing a tag all wait for the live pass.

The real phone. The keyboard (U1), a real suspend and a cell handover need your phone for five minutes over USB.

Replay breadth, partly. Permission and question cards were drawn; plans, clarify, stale and retry, hand piles, photo and file upload, offline drafts across a reload and a warm upgrade were not.

Misses. B3 did not recur in two later Chromium tries; WebKit cannot be frozen like Chromium, so its background was a visibility change only. WebKit scroll is driven by the page, not a finger. Screenshots lag the frame counts by up to 0.2 s; the numbers come from the frames.

Unscripted thumb pass. Not done; it belongs on the real phone.

Board state carried over between runs (one demo board), so later shots show earlier test messages.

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
