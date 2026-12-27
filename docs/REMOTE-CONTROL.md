# Remote Control (browser preview)

Remote Control (Mesophon) lets your own browser **view tickets, read an agent’s
conversation or its screen, send a prompt, answer supported Claude dialogs, file new tickets, move, rename,
tag and archive tickets, start an agent on a ticket and park an idle one, and read and edit a
ticket's notes**. It reads, answers, writes to and wakes a ticket's
[helpers](#helpers) too. It works on desktop and phone.
Open **Esc → Remote Control** and choose **Set up your phone** or **Connect an assistant**.
The first time on this computer it asks you to sign in, and then goes on to what you chose. That
choice is what turns Remote Control on, for this board only. While nothing is connected, `x` on
the first page turns it off again; after that, **Turn off Remote Control** is a row there.

Signing in registers this computer with the relay once; **Account & plan** asks for your display
name and the relay. The address is prefilled with the hosted relay,
`relay.mesimon.dev:443`, which needs no pin; a self-hosted relay replaces it with its own
address, a space and the pin that relay printed when it started. The hosted relay also asks for
a **license key** there; **Get a license key** under the field opens the page that sells
one. A self-hosted relay signs in without one unless it says it wants one. A key lasts as long
as the subscription behind it, and is used at most as many times as it was issued for. Once
signed in, `a` opens the same page: **Enter a new license key** takes a later key, and **Sign
out of this Mac** is there too. When a computer's
access runs out it keeps reading every board it belongs to, and a paired phone keeps its live
view, but edits stay on the computer (the sharing dialog reads `LAPSED`) and a ticket filed from a
phone while the computer is away is refused, until a new key is entered.

**Set up your phone**, then **Show the QR code**: scan it with your phone’s camera, the page
opens with the single-use code filled in, and **Connect** pairs. The page in your terminal
turns to *ready* by itself. For a browser with no camera, **Copy the link** or **Copy the code**
beside the picture. A code works once, within ten minutes, and the page makes a new one when it
runs out. The QR shows from 80 columns by 24 rows; a relay with a long address needs a few rows
more. Once something is connected, the first page lists **Phones** and **Assistants**, and
**Phones › Add a phone or browser** pairs another.

## Connecting an assistant

**Connect an assistant** shows the steps for Claude or ChatGPT (`←` `→`), your relay’s `/mcp`
address and a single-use `ASSIST-…` code, live for ten minutes. When the assistant uses the
code, your terminal asks for the **three words** it shows in your own chat: type them or paste
them, then Enter. The words show that the assistant which used your code is yours, so never type
words that someone sent you. Five wrong tries end it, and the page gives a new code.

An assistant already connected to another board on this computer is offered first: **Turn on** needs
no code and no words. **Connect a different assistant** below it is the code.

Each assistant has its own switches on each board. **Notes, descriptions and latest lines** starts
on for a new connection; the offline copy, starting agents, words to the crown and answers to its
raised hands start off. An assistant connected before keeps the switches it had. **Disconnect**
takes two presses and ends it on this board alone.

## Before you pair

Each board requires explicit enablement and pairing, including private boards.
Enabling Remote Control does not share a board with teammates. The host must stay awake
and its board daemon must be running. This preview does not yet provide editing a
ticket's other details, stopping agents, interactive terminals, or starting stopped
daemons.
For a browser on the same computer, set the relay’s `WEB_ORIGIN=http://localhost:8444`
and publish port 8444 on loopback only. Run `mesimon mesophon setup` to check the
connection and open the browser; there is no certificate or Keychain setup.
`mesimon mesophon setup --check` checks without opening a browser. A phone or
another computer needs a reachable HTTPS relay with a browser-trusted certificate;
`localhost` always means the device running the browser. The relay's deployment
guide ships with the relay.

## On your home screen

The page installs like an app: **Add to Home Screen** in Settings where the browser
offers it (Chrome on Android, Edge), or in Safari the Share sheet’s **Add to Home
Screen**. On iPhone and iPad the Home Screen app keeps its own pairing, separate from
Safari’s, so pair it from the Home Screen app itself.

Once the page has loaded while online, it opens with no signal too: the board as it was
last seen, your Sent list, and new tickets, which wait in the browser with a clock. It
opens no connection while it is offline. When the relay is reachable again, the page
reloads itself (unless the new-ticket sheet is open), and the tickets that waited go out.
While the relay answers, the page is always the relay’s current one.

## Finding your way

**Now** puts what needs you first: a permission request or a single-choice
question can be answered right on its card, and anything else opens the ticket. A
[helper](#helpers) that waits on you is answered the same way.
A Codex agent's cards work the same way: its approval shows the command and the
reason Codex gave, its question the options, and your tap is pressed into Codex's
own dialog on your computer, the card clearing once Codex takes it. A secret question,
a form and an answer typed in words stay the terminal's.
Below it are the agents that are working, then the idle ones; an agent that has
stopped stays on Now for an hour under "Recently idle", and older ones are on Board. A ticket is the same
card in Now and on the Board: its title, its tags and key, how long the agent has been
in its state and, while live, the step it is on (a tool call, in mono) or the first
line of its latest reply. In Now the card also names the ticket’s column. **Board**
shows every ticket by column: one column at a time on a phone, all of them side by
side on a wide screen. The status pill says whether the board is live. When it is not, the
page says which hop is out of reach (this browser, the relay, or your terminal),
keeps showing the board as it last saw it, or as your terminal last left it at the
relay when that is newer, marked as not live, and disables answers until the terminal
is back. A prompt to an awake agent can still be written then (see below).

## While your terminal is away

While it is live, your terminal keeps a copy at the relay for each paired browser:
the board with each agent's state and latest line, the description and notes of every
ticket outside a column that takes finished work (one that needs the work merged or
reclaims its worktree, as DONE does), and the newest page of each conversation Now
lists (an agent that needs you or works, or stopped within the hour). Each copy is
sealed to that one browser: the relay keeps it and cannot read it, and the page reads
only a copy your terminal sealed.

When the page finds your terminal out of reach, it reads that copy: the board, a
ticket's notes and the conversation's newest page, each marked **As of** the time your
terminal wrote it. Earlier parts of the conversation, the agent's screen and answers
wait for your terminal. The copy is read again each time the page opens while
your terminal is away; the notes and the conversation in it are not kept in this
browser.

Your terminal writes what changed at most every 30 seconds, and the board every five
minutes even when nothing changed, so **As of** says when it was last there. A copy
your terminal has not refreshed for 7 days is deleted. **Phones see this board while this Mac
sleeps**, on Remote Control’s first page, turns it off, and the relay deletes every browser's copy;
turning it on writes them again. Revoking a browser deletes its copy, and disabling
Remote Control deletes all of them. Done while the relay is out of reach, each of these
takes effect as soon as your terminal reaches it again. A relay older than this version
keeps no copy.

### Prompts while your terminal is away

A prompt to an agent that was awake when your terminal was last live can still be
sent. The first time, a sheet says where it goes and asks once more; after that it goes
when you press send. It is sealed so only your terminal can read it, and waits above the
composer:

- **A clock**: in this browser, because this browser or the relay is out of reach. It
  goes out by itself when they are back, reloads included.
- **One tick**: at the relay, waiting for your terminal. **Take back** deletes it there
  and puts the words back in the box.

When your terminal is back, the words are queued for the ticket's agent, as **Queue**
queues them: they go when its turn ends, and the queued row shows them meanwhile. They
take the place of words already queued on that ticket, and the message says whose. If
the agent is asleep or gone by then, another agent has taken the ticket, or other words
are still going in, the terminal refuses the message. It stays in the conversation as
[**Not sent**](#sending-a-prompt). If the agent or ticket is gone, open **Sent**
to copy or discard the words. One message can wait per session. A parked agent
cannot be woken this way, and pictures need a live connection.

**Queued** means the message still has to reach the agent. With a terminal that
supports delivery outcomes, the browser keeps the words through a reload and
checks again after reconnecting. After submission it keeps them until it sees
the message in the conversation or finishes checking for a late refusal. If the
terminal cannot confirm delivery, the words stay in **Sent**. Check the conversation
before sending them again. Older terminals only confirm that the message queued.

## Filing a ticket

**New ticket** (the floating button on a phone, the header button on a wider screen, or
**Add to** at the foot of a board column) opens a sheet with a title, optional details
(Markdown, up to 32 KiB, saved as the ticket’s description), a column and the board’s
own tags, one per group. **Sent** lists the tickets this browser filed, and its bar
files a ticket from a title alone.

A ticket goes out whether or not your terminal is reachable, and its ticks say where it is:

- **A clock**: sealed and saved in this browser, because this browser or the relay is
  out of reach. It goes out by itself when they are back, reloads included.
- **One tick**: sealed at the relay, waiting for your terminal. Until the terminal
  collects it you can **Unsend** it (the relay deletes it) or **Edit** it (taken back,
  then sent again as you change it).
- **Two ticks** and the new key: on your board, with **Open** to go to it. Only your
  terminal can seal this answer, so the relay cannot claim a ticket landed.
- **Teal ticks**: picked up. You opened the ticket at your terminal, or an agent started
  on it; Sent says which and when. The browser learns it the next time it is live with
  your terminal.

Now lists the tickets on their way under **Waiting to land**, and Board shows them as
dashed cards in their columns. A ticket from the browser lands quietly: no agent starts
on it. It is filed as yours and lands exactly once, however often it is delivered, and
a ticket you delete is not brought back by a late copy. Written against a column or a
tag the board has since lost, it lands in the default column, without that tag. A
terminal that has never been live with this version keeps no tickets for later, and
the sheet says so.

## Moving, renaming, tagging, crowning, parking and archiving a ticket

On a ticket's page, press its **title** to write over it: **Enter** or **Save** sends the
new title, **Escape** or **Cancel** puts the old one back. Press the **line under the title**
(the ticket's tags and column) to open a sheet with the board's columns and tags. A column
moves the ticket there, to the end of that column. A tag goes on and replaces the ticket's
tag in the same group; pressing a tag the ticket wears takes it off. Each press reaches your
board as you make it, and **Done** closes the sheet. On a desktop's Board you can also drag
a card to another column, or to another place in its own.

**Wear the crown**, at the foot of the same sheet, puts the crown on the ticket as **^o** does
at your terminal. One ticket wears it, so when another does, the sheet names it and the press
moves the crown here. On the ticket that wears it, the press reads **Take the crown off**. The
message that says so has an **Undo** button for a few seconds, which gives the crown back to
the ticket that wore it before. A ticket whose agent the crown started cannot wear it, and the
message says so.

**Park**, under it, parks the ticket's agent as **x** does at your
terminal: its pane closes and its conversation is kept, and starting it again from the
ticket's page wakes it. It is offered only while the agent is not working; a working agent
finishes its turn first. It parks the ticket's own agent alone; [helpers](#helpers) keep
running.

**Archive**, under it, takes the ticket off the board as **a a** does at
your terminal, and the page goes back to the list. The message that says so has a
**Restore** button for a few seconds; after that, restore it from the archive at your
terminal. A ticket whose agent is awake stays on the board until the agent sleeps, and the
sheet says so. An awake helper holds it too: put it to sleep at your terminal.

These edits follow your terminal's rules. A column that needs the work merged refuses an
unmerged ticket, and the sheet says why. Only the board's own tags are offered: new tags are
made at your terminal. The edits need your terminal live; while it is out of reach the title
and the line are plain text. A terminal older than this version offers none of them.

## Starting an agent

A ticket with no agent offers **Start agent**, on its page and on its card on the Board.
It starts what **Shift+Enter** starts at your terminal: the agent the board’s tiers give
that ticket, with the ticket’s title and description as its first prompt, in the
ticket’s workspace. The button needs your terminal live, and is disabled while it is
out of reach. Its receipt uses the same ticks: a clock while your terminal starts it
(and cuts the ticket’s worktree, when it has one), then two ticks once the agent has
taken its first prompt. If the answer is lost, the browser asks what became of it and
never starts it again.

The start sheet lists the board's **agent tiers**, the ones **^r** cycles in your
terminal's ask field, with the ticket's own picked and the picked one's model and effort
under them. Pick another and the ticket keeps it, and the agent starts on it. A
sleeping agent is offered its own provider's tiers only.

Your terminal refuses a start, and the page says why, when the ticket already has an
agent (a sleeping one included, which you wake at your terminal), when one is already
starting or a prompt for it is queued at your terminal, and when the ticket came from
outside the board (an import, or a teammate on a shared board): those start only at your
terminal. An agent you start from the browser is yours like any other, and revoking the
browser leaves it running. A terminal older than this version offers no button.

## Reading an agent

The ticket title appears above the agent's **conversation**. To rename a ticket,
open **Details** on a phone or press the title on a wide screen. On a wide screen
the second row shows the tags, column and, once a worktree is cut, a branch glyph.
`↑3` means three commits to merge, `↓` means main moved, `✓` means merged, and
`!` or `×` means something went wrong. Press that row to move or tag the ticket
and see the branch and its state.

**Chat** shows your prompts, the agent's replies, tool calls and where the
conversation was interrupted, compacted or cleared. Consecutive calls can fold
into one line that names the tools. Press it to see each call. A permission,
question or plan waiting on you is the last row. Scroll up to read earlier
messages a page at a time. Your computer reads the session's transcript, so you can
read a sleeping agent's conversation too. After `/clear` or `/resume` the page
follows the new conversation.

On phones, tablets and computers, a thin bar above the message field shows the shin
and the agent's latest sentence or current tool. It reads **Thinking…** until the turn
has words or a step to show. While the agent works, **Stop** takes the place of **Send**
in an empty field. Type a message to bring **Send** back.

When the agent has raised several hands, that line says which one you are on, as in
**3 of 3**, with the hand's words and arrows to the older and newer ones. Press the line to
show the hand in the conversation. On a phone the Back button counts the other tickets that
need you.

Replies read as they do at your desk: headings, lists and task lists, quotes, code blocks,
tables, bold, emphasis, struck text and links.

Settings has a **Terminal screen switch** row, off by default. On, a small **raw** switch on
the divider shows the agent's terminal screen instead, its last 50 lines, as it looked at
your desk; a sleeping agent has none. The page remembers which one you chose. A subagent's
conversation is not shown.

## Sending a prompt

A prompt targets the session shown when you send it. In the conversation, a prompt you
sent shows faded under the last message, with its ticks, until the conversation holds it.
If it does not get there, it stays in the conversation, pictures included, with one line
under it:

- **Not sent · Try again**: it did not reach the agent. **Try again** sends it as it was.
  Press the message to see why, to **Edit** it in the message box, or to **Discard** it. When
  trying again would mean something else, because the agent sleeps, ended or was replaced,
  the line offers **Edit** instead.
- **Can’t tell if it arrived**: the connection dropped at the wrong moment, or your terminal
  lost track. There is no Try again, so it is not sent twice by accident. Look at what the
  agent does, then **Copy** the words to send them again, or **Discard** them. If the message
  turns up in the conversation, the line goes by itself.

On the Raw screen the line under the composer says **Submitted**: delivery to the agent’s
input, not completion of its work. Waiting Codex prompts retain the
paired device’s authority and are cancelled if access is revoked or the target
changes. Reconnects never resubmit prompts automatically. Prompt text is limited to 32 KiB (32,768 UTF-8 bytes, a note's limit); a
longer prompt is refused with its size, never cut, and oversized responses are rejected.
Words that wait at the relay for an away terminal are limited to 16 KiB, because the sealed
envelope must fit the relay's mailbox; the phone says how much to cut and keeps the draft.

Beside **Queue** and **Steer**, a menu picks the agent's **tier**, as **^r** in your
terminal's ask field does: the agent's own provider's tiers, the ticket's picked. A prompt
sent on another tier changes the ticket's tier, and your terminal restarts the agent on it
when its turn ends, the same conversation resumed, with your words as the first thing it
reads. Steer is off while a switch waits, and the line under the composer says so.

**Queue** waits for the agent's turn to end; **Steer** goes in now. A ticket holds
one set of queued words, from the browser, your terminal or the crowned agent. The
row above the composer says whose they are and what they wait on:

- **queued · after T-3**, **after T-3 +1**, **after its turn**: they go by
  themselves once those agents' turns end. **after T-3's answer** waits on a
  question that you answer, and **sends next** waits on nothing.
- **held · agent asked · you send**: the agent stopped on a question after the
  words were queued, so they wait for you to read them and press **Send now**.
- **T-411's agent · you send**: the crown's held words wait for you to press
  **Send now**.
- **… · you answer first**: the agent is waiting on you; answer it, then send.

While the agent waits on you (a question, a plan, a permission, or any other
stop), a paste would land in the dialog as its answer. **Steer** is then off and
says why under the choice, **Send now** is hidden, and your terminal refuses both:
"the agent is waiting on you ∙ answer it here first" when this page can answer
it, or "… in the pane first" when it cannot. **Queue** still works: the words wait
behind your answer. Queued words never block an answer, so you can answer the
question they wait behind; only a steer still going into the pane does.

A prompt that takes the place of queued words says whose they were: "It replaced
your queued words", "It replaced the words held for the agent's question", or "It
replaced T-411's agent's queued words". The crowned agent reads that its words
were dropped the next time it reads that ticket.

## Helpers

A [helper](USING.md#helpers) is one more agent on a ticket, started on a prompt you wrote.
On a ticket that has one, a row under the tabs picks the agent you read and write to: the
ticket's own agent first, then each helper with its name and tier, a crown on the ones the
crown started. An ended helper is marked `x`. When a board is too large to carry every
helper, the row counts the rest as `+2 on terminal`. A card names a helper that works,
failed or waits for you.

**Reading.** A helper has its own **Chat**. Its terminal screen and keys stay at your
terminal.

**Answering.** A helper's permission request, question or plan is answered on the phone as
the ticket's own agent's is, and in its name. A dialog too large to show is answered at your
terminal. On a helper the crown started, the buttons close once the crown begins to answer.

**Writing.** The message box says who it writes to, as `To reviewer · Astra`, and each
helper keeps its own draft, queued words and pictures. **Queue** and **Steer** work as above.
A helper's queued words wait for every agent working in its folder, the ticket's own
included. **Wake** brings a sleeping helper back, with words or without; it can wait behind
another agent, and then reads **Waiting to wake**. A helper the crown started stays the
crown's while a crown is worn. A helper that was never given its prompt gets it ahead of
your words. Words for a helper that is gone or replaced stay under its name for you to copy,
and are never sent to another agent.

While your terminal is away, a message can be left for a helper that was awake when the
terminal was last live, as for [the ticket's agent](#prompts-while-your-terminal-is-away).
The offline copy lists helpers with their names and states, without their conversations.

**At your terminal only:** starting a new helper, bringing back one that ended or crashed,
changing its tier, parking or ending it, and its folder trust and sign-in. A computer running
an older mesimon shows no helpers, or shows them and takes no words or answers for them.

## Permissions

Claude permission requests can be approved once or denied while their remote
window is open. Claude’s local dialog remains available while the hook waits;
unanswered requests leave its native permission flow unchanged.
The write-protection gate remains deny-only; remote approval never installs rules
or changes the permission mode. A session on the hook set (Claude Code below
2.1.287) needs refreshed hook settings before it offers remote approvals. On the plugin
road (Claude Code 2.1.287 or newer, where mesimon loads its own mod with `--plugin-dir`)
there are no hook settings: the mod runs the approval itself, in the same words.

## Questions and plans

Questions, single-line free-text answers, and plan accept/reject use verified
native dialog selections. Plans are accepted on the dialog's default row, as on
the board.

A question that takes one choice is answered by tapping it, on the ticket or
on its Now card. A question that takes several choices, or a dialog that asks
up to four questions at once, is answered on the ticket: tick the options
(or pick one, for a one-choice question), or type your own words in place of
them, then press one Submit. On the keyed road your
terminal walks the dialog question by question, ticking each option and checking
the mark, and presses the dialog's own Submit only after its review lists exactly
the answers you sent. If your
terminal runs an older mesimon, the ticket says the dialog needs a local
answer. Unrecognized forms require a local answer too. An answer is never
retried automatically, and keys already typed are never undone.

Which road a session is on decides how the answer gets in. On the plugin road
(Claude Code 2.1.287 or newer) the answer goes down to the mod as one frame and
lands straight in Claude's dialog, with no screen read and no keys; the mod's own
report confirms it. On the hook set it is the keyed road above. Declining a
question or rejecting a plan presses Escape on either road, and a plan is accepted
by a press on either.

An answer's receipt says how far it got:

- **A clock, "Sending…"**: your terminal is sending the answer (on the keyed
  road, choosing and typing the keys).
- **Two ticks, "Answered."**: the agent reported that its dialog took the
  answer. Only the agent's own report shows two ticks.
- **One tick, "Keys sent, not confirmed · check the pane."**: the answer or
  its keys went in, and the agent did not report the dialog closing within five seconds.
  If the question is still on screen, the card still offers it. Declining a
  question or rejecting a plan presses Escape, which the agent usually does
  not report, so it usually ends here.
- **"Could not answer: … · try again or answer in the pane."**: no key could
  be chosen, and the reason is named: the option is not on the screen, its
  text does not read as one row, the screen does not show this question, an
  option did not take its tick, the dialog's review lists other answers than
  yours (so its Submit was not pressed), it took too long, the agent moved
  on, or the pane did not take the keys.
  "The selection already moved" means some arrow keys went in first. While
  the question is on screen, its buttons stay live.

"Decision sent" on a permission confirms transport, not tool execution or
completion.

## Trust dialogs

Claude Code asks whether to trust a folder before it works there for the first
time, and Codex asks the same of a worktree. The question comes before the agent
starts, so nothing else can answer it, and the ticket says **asks for trust**.
The ticket page and its Now card show the folder and one button, **Yes, I trust
this folder**: your terminal presses the dialog's own keys, the arrow to its Yes
row and then Enter, reading the screen before each, exactly as you would at the
keyboard. The agent then starts and its brief goes in by itself. Declining is
not offered here: the dialog's No ends the agent, so it stays the terminal's.
The receipt reads as a question's does; two ticks once the agent started. A
terminal running an older mesimon shows the ticket as needing attention with
no card, as before. Nothing is written to Claude Code's or Codex's own trust
settings; the harness keeps its answer as it would from the keyboard.

## Notes

A ticket's notes are the pages beside its transcript: swipe left on the transcript for the
description, then each other note in order, and swipe right to come back. The divider says
where you are: **TRANSCRIPT · 2 notes ›** on the transcript, **‹ DESCRIPTION · 1/2 ›** on a
note, and its two ends are presses that go the same ways. A ticket with no agent opens on
its description; the transcript page then holds the **Start agent** button. A note's page
shows the whole note, who wrote it and when. **Edit** opens it in a sheet; **+ Note** adds
one, which becomes the last page; **Delete** removes a note (never the
description) after a second press. A save names the version of the note it was opened at: if
the note changed at your terminal since, nothing is written, your words stay, and the note
offers **Keep theirs** or **Save mine**. After a save, **Tell claude** (or codex) points an
awake agent at the note with the same sentence the desk's second `^s` sends.

Notes you have opened stay readable in this browser while your terminal is out of reach,
marked with when they were read. An edit made then waits at the relay, sealed, with one tick,
and lands when the terminal is back; until then **Unsend** takes it back. Pictures in a note
are named, not shown.

## Check the page

The page a relay serves is public: `web/mesophon` and `crates/mesimon-web` in this repository.
Each published page has a **fingerprint**, one number for all its files, and the commit it is built
from. To compare a relay with it, clone this repository at a release tag, read
`ci/check-remote-page.py`, and run it:

```sh
python3 -I ci/check-remote-page.py https://remote.mesimon.dev
```

A match prints this, with the commit in place of X:

> This check downloaded the listed phone files from this address at this time. Their bytes match the
> published fingerprint. You can independently rebuild it from commit X.

> The check cannot tell what your phone ran, what it cached, or what other pages on that site serve.

So it finds a changed page when the relay serves that page to the check too. It cannot find one
that the relay serves only to somebody else.

- `--rebuild` builds the page from that commit on your machine and compares it. It needs Docker.
- `--root` holds the relay to a fingerprint you got from someone you trust.
- Your own relay’s address works in place of `https://remote.mesimon.dev`. A relay on an older version
  matches its own published page, and the answer says it is older. Without `--root` that covers the 50
  newest pages, and only versions served with the headers this checker expects. A proxy that adds or
  changes headers fails the check.

It exits 0 for a match, 1 for a mismatch and 2 when the check could not finish. The published
fingerprints are in `remote-page/` of the `mesimon-releases` repository.

## Alerts

Connected-browser alerts carry encrypted phase changes for each ticket and helper.
They never announce completion on prompt submission. A paired browser that is
foregrounded on an agent silences that agent's alerts and the ticket's hands and
reminders; the ticket's other agents still alert. Updates appear in the page with a
link to the ticket, and to the helper when it is one.
Enable optional system notifications through
**Enable connected-browser alerts**. These alerts need an open connection.
Older hosts remain usable through capability negotiation.

### Phone notifications

When you turn on phone notifications with a compatible page, computer and relay,
the computer can send a Web Push alert even with the page closed. The computer
must be running and able to reach the relay. A page without this option can
still use connected-browser alerts.

By default, the phone gets requests for your attention. The board’s name, a ticket
title, a helper’s name and the reason for a raised hand can appear on your lock screen.
Commands, tool inputs and conversation excerpts are excluded. **Hide details** uses a
generic message without the board’s name or any of these. Tapping a helper’s
notification opens that helper.
**Finished turns too** starts off. News for the crown stays with the crown.
A permission prompt still belongs to you.

Only activity on the sending computer’s board quiets the phone. A connected
terminal must be focused and have received input in the last two minutes,
including in an attached agent pane. If the terminal reports no focus changes,
recent input is the signal. The computer waits 20 seconds once you’re away,
combines outstanding needs and drops those already resolved. A need visible
on this phone counts as seen here. Other boards and phones act independently.

A push service can hold a notification for up to a day. A finished turn never
wakes a sleeping phone, so it can come late. **Send a test** goes out exactly as a
request does and says when this phone showed it. Acceptance by the push service
does not guarantee a notification will appear. One can arrive twice or after you answered it. Open the ticket for its
current state. Revoking access stops future sends but cannot recall a message
already sent or remove it from notification history.

The phone gives the relay its push endpoint and each computer the encryption
keys over its sealed connection. The computer encrypts and pads the notification
before sending it. The relay can see which devices and boards are linked,
when messages go out, their size, urgency, expiry, an opaque identifier for
retries and the service response. It could withhold or resend a message.
Apple, Google or Mozilla can see delivery metadata including the destination,
timing and size. The phone’s OS may store notification text in plaintext.
Hiding details changes future alerts. It does not erase earlier ones.

## Revoking access

Under **Remote Control › Phones**, select a paired device and press Enter twice to revoke it.
Turning Remote Control off removes every grant for this board; re-enabling requires new
pairing. **Forget this browser** removes the browser’s local identity and remembered
boards; revoke on the host to remove the corresponding grants too.

To remove one board from the browser, open the board picker under the board’s name, press
the bin beside that board and then **Forget**. The other boards stay paired. Use it for a
board whose host is gone; a board whose host still runs keeps listing the browser until you
revoke it there.

## What is stored where

The daemon stores `mesophon.json` (mode 0600) in its existing per-board state
directory, containing the opaque board identity, the device grants, whether the board
keeps a copy at the relay, and the ids of the
tickets it filed most recently from the relay, with their keys, and of the note edits and
prompts it answered most recently, with their answers. When you turn on phone
notifications, the phone’s grant also holds the subscription id, public key
and authentication secret, a random key for grouping retries, your switches,
pending and covered notification ids, retry state and the last test outcome.
Each computer keeps its own copy. Terminal activity stays in memory.
After Remote Control is disabled, and until
the relay has heard the board has no browsers left, `mesophon-retired.json` (mode 0600)
holds that board's identity and its host's. A ticket filed from the
relay also records that id in its own `ticket.toml`, and, once it is picked up, when and
how (`[picked]`: opened at the desk or an agent started). Pairing
secrets and live command receipts stay in memory. The browser stores device keys,
credentials, remembered grants and, per grant, the last board it saw, the tickets
it sent, the notes it read and the note edits it sent, and messages sent while
the terminal was away, in IndexedDB. The remembered board holds ticket keys, titles, columns (with
their descriptions), tags, the board’s tag names, agent states and when each agent
entered its state. A crown also keeps its last known held-wake reason, drawn from eight fixed phrases.
The browser shows it as of the saved board and measures no wake time offline. The saved board excludes output, an agent’s step or reply line, prompt or queued text,
tool input or dialog content. The Sent list keeps every ticket still on its way (sealed,
while it is only in this browser) and up to 50 settled ones: title, column, tags, key,
status and when it was picked up, and the details only of a ticket that has not landed.
The remembered board may come from your terminal's copy at the relay, with the same
fields and nothing more. For each helper it shows, the remembered board holds its name, tier,
provider, state, session id and whether the crown started it.
The notes kept are those of the 40 tickets whose notes were read most recently: each note's
name, author and time, and the bodies read; a note edit is kept, with its words, until the
terminal answers it.

Away messages stay in IndexedDB until delivery settles, including up to five minutes
of checks after submission. The terminal keeps pending operations and the most recent
128 settled operations per grant in memory. A restart or an older operation can
leave delivery unconfirmed. The browser keeps unconfirmed words until you discard
them, and refused words until they return to their box or you discard them in **Sent**.
Live prompts and attachments stay in the tab's memory.

**Forget this browser** deletes all boards' saved data. Forgetting a board or
losing access deletes that board's data. An older page left open can forget a
board or learn of a revocation without deleting the newer record of kept messages.
The current page removes that record when it opens, returns to the screen or reads
the board's messages. Pairing again gives the board a new grant that cannot read
the old record.

The page’s service worker keeps a
copy of the page’s own files (HTML, scripts, styles, fonts, icons and the Wasm module)
in the browser’s Cache Storage, and nothing of the board. The conversation, the screen and unsent prompts remain in memory. The relay routes encrypted content and stores routing metadata for
Mesophon, plus the tickets, note edits and prompts that wait for an away terminal and the terminal’s answers:
sealed, with the board, device and ticket ids, deleted after 30 days; and each paired
browser's copy of the board, its notes and the newest pages of its conversations, sealed
to that browser and kept by slot, deleted after 7 days without a refresh. Browser assets are served by the relay, so the relay’s web
deployment is part of the browser client’s trust boundary.
