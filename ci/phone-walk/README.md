# Phone walk

Remote Control (Mesophon) used the way a phone uses it: a phone-sized Chromium (Android
Chrome, 393×851 at 2.75×) and WebKit (iPhone Safari, 390×844 at 3×), touch and motion on,
service worker allowed, against a real relay and daemon over a shaped network. Every tap
is timed and every animation frame sampled, because the bugs people meet on a phone are
transitions that a settled screenshot never shows.

```sh
ci/phone-walk/run.sh                    # sandbox up, walk, replay (tens of minutes)
ci/phone-walk/run.sh walk --engines chromium --profiles 4g --flows send,cut
ci/phone-walk/run.sh replay             # permission and question cards, no sandbox
ci/phone-walk/run.sh down               # this walk's sandbox and its volumes, nothing else
ci/phone-walk/run.sh live               # real agents on a throwaway board, driven step by step
node --test ci/phone-walk/shaper.test.mjs
```

Needs Docker and `npm ci` in `web/mesophon`. Results go to `target/phone-walk/<time>/`:
`walk.json` (every step, its numbers and screenshots), `frames-*.json` (the sampled frames
around each tap), `shots/` and `video/`. Videos stay on this machine.

## The parts

- `run.sh` starts `ci/sandbox.sh` under its own compose project (`mesimon-phone-walk`), with
  the relay published on `18454` and the page's address `localhost:8454` left to the shaper,
  so the relay's origin check still passes. The agents are the sandbox's: its scripted
  stand-in, unless a Claude token file exists (the walk never makes one).
- `shaper.mjs` is a TCP proxy on the page's address. Each direction is one link shared by
  every socket: the profile's rate, half its round trip, 1.5 round trips before a new
  connection's first byte. Profiles: `unshaped`, `4g` (80 ms, 12/3 Mbit/s), `3g` (450 ms,
  0.75/0.2 Mbit/s). Its control port (`18455`) switches profile, cuts every socket and refuses
  new ones for a while (now, or as the next browser frame on a WebSocket leaves: `forward`
  lets that frame reach the relay, `drop` loses it), and stalls every byte.
  It only delays: within a socket every byte, then the end, leaves in the order it came.
- `probe.js` runs in the page before its own scripts and only reads. Each animation frame it
  records what shows of the words being followed: in the box, as a sent ghost, as a real row,
  queued, held for an away terminal; the send button, the connection words, focus, the
  scroll position and where the row being read sits. A frame is kept when one of these
  changed.
- `walk.mjs` drives the flows: cold pair, Now to a ticket, steer, double tap, a new draft
  right after sending, queue and take back, a note at 32 KiB and one byte over, sending with
  no signal, a cut as the send leaves (both ways), 30 s backgrounded with no signal, scroll
  back while the agent works, Jump to latest, the demo's question, Terminal, Stop and a
  message after it. Per send it reports feedback, field cleared, ghost, real row and settle
  times, and how long the same words showed twice or nowhere.
- `replay.mjs` draws the screens the stand-in never reaches (a permission card, a batch of
  questions) on `web/mesophon/ux.test.js`'s fixture host, files through the shaper and each
  socket message late by half the round trip.

## Real agents

`live.py` makes a throwaway board on this machine with real Claude Code agents, signed in
as this machine already is: its own repository (the demo project), its own `HOME` for the
daemon (so the relay sign-in, tiers and preferences are the run's, never the person's), and
the panes handed the real `HOME`. It reads, copies and writes no credential. The daemon runs
from a copy of `target/debug/mesimon` made at `up`, so a rebuild during the run changes
nothing. Workers get Haiku at low effort, the crown Sonnet at medium.
`live.compose.yaml` publishes the sandbox relay's device port (`18443`) for its sign-in.

Real agents do not follow a script, so `drive.mjs` serves the phone one step at a time
(`POST localhost:18456/do`, ops in its header): look, choose the next step, send it.
`live.py tokens --dir RUN` sums each turn's tokens from the transcripts, and
`live.py down --dir RUN` removes the daemon, its tmux, the transcripts, the relay and the
folder. RUN is the `dir` in the JSON `up` printed, never the results folder beside it: `down`
touches nothing in a folder whose own `run.json` does not name it, and `up` takes only a new
or empty one. Both `run.json` files hold the pairing link and are the owner's alone (0600). Claude Code itself keeps the folder in its trusted-project list once its trust card
is accepted.

The shaper treats a WebSocket upgrade with no `Origin` as the host's (the daemon's control
socket uses the same address as the phone): it is never shaped, cut or stalled.

## What it cannot show

The real keyboard opening and closing, a real phone suspending the tab, real radio
behaviour (loss, jitter, a cell handover).
