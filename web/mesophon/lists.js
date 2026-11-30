// The work list: Now (agents grouped by the host's state word, a stopped
// one only for an hour, T-560; then the tickets created within the hour,
// T-668), Board (every ticket, by column) and Sent
// (the tickets this browser filed). A ticket is the same card in Now and on
// the Board (T-533); a card is a button, and the pressed one is selected.
import { Fragment, html, useLayoutEffect, useRef, useState } from "./html.js";
import { Icon, Tick } from "./icons.js";
import { Shin } from "./shin.js";
import { CodeBox, DIALOG_OMITTED, RequestFields, TrustAccept, answerable, optionButton, requestFields } from "./dialogs.js";
import { startWaiting } from "./starts.js";
import { copyText } from "./markdown.js";
import { answerBusy, receiptTick } from "./sessions.js";
import { RECENT_MS, omittedWords, digestWords, needsYou } from "./board.js";

const clock = (at) => new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
export const lastSeen = (board) => (board?.receivedAt ? clock(board.receivedAt) : "");
// How long ago `at` was, by the host's clock, in the board's short words. A
// remembered board says none: it is not now.
export function ageWords(board, at) {
  if (board.cached || !Number.isFinite(at)) return "";
  const seconds = Math.max(0, (Date.now() - at) / 1000);
  return seconds < 60
    ? "now"
    : seconds < 3600
      ? `${Math.floor(seconds / 60)}m`
      : seconds < 86400
        ? `${Math.floor(seconds / 3600)}h`
        : `${Math.floor(seconds / 86400)}d`;
}
// The same, as a sentence's tail: "just now", "5m ago", or nothing.
export function agoWords(board, at) {
  const age = ageWords(board, at);
  return age && (age === "now" ? "just now" : `${age} ago`);
}
// How long an agent has been in its state (T-497).
export const stateAge = (board, agent) => ageWords(board, agent?.since);

// What the crown last did to a ticket (T-623), while it is news: the host
// keeps it an hour, and so does a page left open. A remembered board has
// none.
export function crownTouch(board, ticket) {
  const touch = ticket?.crowned;
  if (board.cached || !touch?.action || !(Date.now() - touch.at < RECENT_MS)) return undefined;
  return touch;
}

// The word for what the crown last did to a ticket (T-623), and how long
// ago, where the TUI's card says it.
function CrownWord({ board, ticket }) {
  if (ticket?.crown) return null;
  const touch = crownTouch(board, ticket);
  if (!touch) return null;
  const age = ageWords(board, touch.at);
  const sameAge = age && age === stateAge(board, ticket?.agent);
  return html`<span class="crown-word"><${Icon} name="crown" size=${13} width=${2.2} /><span>${touch.action}</span>${age && !sameAge && html`<span class="crown-word-age"> · ${age}</span>`}</span>`;
}

// The ticket that wears the crown has it before its title, and its title in
// the crown's ink (T-623), as the TUI's card draws its holder.
export function CrownMark({ ticket, size }) {
  if (!ticket?.crown) return null;
  return html`<${Icon} name="crown" size=${size} width=${2.2} cls="crown-mark" /><span class="sr-only">Wears the crown: </span>`;
}

// A worktree's state as the TUI's card marks it (T-642): one character
// beside the branch glyph, and the register it is drawn in. A shared
// checkout has no mark.
const WT_MARK = {
  planned: ["·", "dormant", "worktree, cut when an agent starts"],
  provisioning: ["…", "quiet", "worktree being cut"],
  error: ["×", "err", "worktree failed"],
  evicted: ["–", "quiet", "worktree removed"],
  conflict: ["!", "err", "branch shared with another worktree"],
  merged: ["✓", "quiet", "worktree merged"],
  behind: ["↓", "ready", "main moved, rebase first"],
  ahead: ["↑", "ready", "commits to merge"],
  clean: ["", "quiet", "worktree"],
};
// With `count` (the ticket page's line, T-701) the glyph to merge carries
// how many commits, and the title says what the page's branch row said.
export function WorktreeMark({ ticket, count = false }) {
  const ws = ticket.workspace;
  // A worktree chosen and not cut yet is planned, whether or not the host
  // says so.
  const mark = WT_MARK[ws?.state || (ws?.kind === "worktree" && !ws.branch ? "planned" : "")];
  if (!mark) return null;
  const glyph = count && ws.state === "ahead" && ws.ahead ? `${mark[0]}${ws.ahead}` : mark[0];
  const words = count ? [mark[2], ws.branch, worktreeWords(ws)].filter(Boolean).join(" · ") : mark[2];
  return html`<span class=${`wt-mark wt-${mark[1]}`} title=${words}><${Icon} name="branch" size=${13} width=${2.2} />${glyph && html`<span aria-hidden="true">${glyph}</span>`}<span class="sr-only">${words}</span></span>`;
}

// The ticket page's words for its worktree (T-642), the TUI's branch row:
// what it is waiting on or what is wrong, the progress or init detail.
export function worktreeWords(ws) {
  const words = {
    provisioning: "being cut",
    error: "failed · see your terminal",
    evicted: "removed",
    conflict: "branch shared!",
    merged: "merged",
    behind: "main moved",
    ahead: `${ws.ahead || ""} to merge`.trim(),
  }[ws.state];
  return [words, ws.detail].filter(Boolean).join(" · ");
}

// The ticket's tags as the TUI paints them (T-506): the name on a ground of
// its tint, in the page's ground ink.
export function Tags({ ticket }) {
  const tags = ticket.tags || [];
  if (!tags.length) return null;
  return html`<span class="tags">${tags.map((t) => html`<span class=${`tag tint-${t.tint}`} key=${`${t.group}:${t.name}`}>${t.name}</span>`)}</span>`;
}

// What the agent last said and the step it is on (a tool step, mono), a
// line each (T-497).
// Live only: a remembered board never has it.
export function Headline({ agent }) {
  // A Codex agent still stopping (T-1218) says so on its card (T-1219): it
  // is neither idle nor ready for words yet.
  if (agent?.state === "stopping") return html`<span class="headline headline-stopping">Stopping…</span>`;
  if (agent?.startup_notice) return html`<span class="headline">${agent.startup_notice}</span>`;
  // What it said and the step it is on now, both, as the TUI's card reads
  // (T-1476): a working agent's step never hides its words.
  const said = agent?.said && html`<span class="headline" dir="auto">${agent.said}</span>`;
  const step = agent?.doing && html`<span class="headline headline-step">› ${agent.doing}</span>`;
  return said || step ? html`<${Fragment}>${said}${step}</${Fragment}>` : null;
}

// Starting an agent from here (T-498): a clock while the host starts it,
// two ticks once its session runs.
const startTick = { sending: "clock", provisioning: "clock", starting: "clock", started: "two" };
const startWords = (item) =>
  ({
    sending: "Asking your terminal…",
    provisioning: "Setting up the ticket’s worktree…",
    starting: "Starting the agent…",
    started: `Started from this browser · ${clock(item.at)}`,
    rejected: `Not started: ${item.message || "the terminal refused it."}`,
    unknown: "Start unknown. Check the board before you start it again.",
  })[item.status];

// A start as a line in its conversation (T-1245): what it asked while it
// waits, then the agent working, or why not. One line that changes.
const asking = { start: "Starting an agent…", wake: "Waking the agent…", resume: "Resuming the agent…" };
export function startLine(item) {
  const waits = item.status === "sending";
  const text = waits
    ? asking[item.kind] || asking.start
    : item.status === "started"
      ? item.kind === "start" ? "An agent is working" : "The agent is working"
      : startWords(item);
  return { text, tick: startTick[item.status], err: item.status === "rejected", at: item.at };
}

// A start's receipt. Two ticks are news only while its agent is there.
export function StartReceipt({ item, agent }) {
  if (!item || (item.status === "started" && !agent)) return null;
  const tick = startTick[item.status];
  return html`<p class="start-receipt" role="status" data-status=${item.status}>${tick && html`<${Tick} state=${tick} />`}<span>${startWords(item)}</span></p>`;
}

// Enabled while the terminal is live and nothing is starting here already.
// On a parked agent it is the wake (T-510). The ticket page alone holds
// it: a Board card opens the ticket, and the words are asked for there.
export function StartButton({ store, ticket }) {
  const waiting = startWaiting(store.startOf(ticket));
  const asleep = ticket.agent?.state === "sleeping";
  return html`<button type="button" class="btn start-agent" data-start=${ticket.id}
    aria-label=${`${asleep ? "Wake" : "Start"} agent on ${ticket.key}`} disabled=${!store.canStart || waiting}
    onClick=${() => store.openStart(ticket.id)}><${Icon} name="play" size=${16} /><span>${asleep ? "Wake agent" : "Start agent"}</span></button>`;
}

// A ticket this browser sent carries a small phone mark on the board.
function FromHere({ store, ticket }) {
  return store.sentHere().has(ticket.id)
    ? html`<span class="from-here" title="Sent from this browser"><${Icon} name="smartphone" size=${13} /><span class="sr-only">Sent from this browser</span></span>`
    : null;
}

// The ticket's state at its title's start (T-948): the agent's mark. A
// ticket's shells are the terminal's alone (T-1208): the phone draws none.
function StateMark({ ticket, board }) {
  const state = ticket.agent?.state;
  if (state === "needs attention") return html`<span class="title-glyph"><span class="mark mark-attn" aria-hidden="true"></span></span>`;
  if (state === "starting" || state === "working" || state === "stopping") return html`<span class="title-glyph"><${Icon} name="spinner" size=${15} width=${2.4} cls="spin mark-icon" /></span>`;
  if (board.stoppedNow(ticket)) return html`<span class="title-glyph"><span class="mark mark-stopped" aria-hidden="true"></span><span class="sr-only">stopped: </span></span>`;
  if (!ticket.agent) return null;
  return html`<span class="title-glyph"><span class=${`mark ${state === "sleeping" || state === "exited" ? "mark-asleep" : "mark-idle"}`} aria-hidden="true"></span></span>`;
}

// Why an agent's process ended (T-1208), in the card's words.
const EXIT_WORDS = {
  crashed: "Crashed",
  killed: "Killed",
  logged_out: "Logged out",
  user_quit: "Quit",
  cleared: "Cleared",
  dismissed: "Dismissed",
  resumed: "Resumed elsewhere",
};
export const exitWords = (agent) => EXIT_WORDS[agent?.exit?.reason] || "Stopped";
// How a stopped agent's line opens: how it ended and how long ago.
export function stoppedWhen(board, agent) {
  const ago = agoWords(board, agent.exit?.at);
  return `${exitWords(agent)}${ago && ` ${ago}`}`;
}
// A logged-out agent resumes only after a login at the terminal (T-1219):
// the phone cannot log in for it, so Resume is not its main way on.
export const loggedOut = (agent) => agent?.exit?.reason === "logged_out";

// The ticket's first tag tints the card's edge, as the TUI's tag bar does.
const tintOf = (ticket) => ticket.tags?.[0]?.tint;

// A ticket, drawn the same wherever it is listed (T-533), in the TUI card's
// order (T-855): the title, led on its first line by the agent's mark and
// an open shell's glyph (T-948: a glyph takes width there alone, so no line
// under it moves from card to card), and at the right its worktree mark and
// the agent's age; the tags, with the key at the right (after
// what the crown last did, and the column, where the list around it is not
// that column); and, live, what it is on. A card with no tags has no line
// for the key alone (T-1219): it rides the title's line, before the age.
// The agent's state is its mark and the card's ink, never words, and the
// crown's word has no line of its own (T-886). Each word keeps to one line:
// a line too narrow sends a whole word to the next. An archived ticket
// (T-665) says so where its column would be.
function Face({ store, ticket, board, column, archived }) {
  const agent = ticket.agent;
  const since = stateAge(board, agent);
  const tagged = ticket.tags?.length > 0;
  const showCrown = !ticket.crown && crownTouch(board, ticket);
  const meta = html`<span class="ticket-meta">${showCrown && html`<${CrownWord} board=${board} ticket=${ticket} /><span aria-hidden="true">·</span>`}${(column || archived) && html`<span class=${archived ? "archived-word" : undefined} data-part="column">${archived ? "Archived" : ticket.column}<span aria-hidden="true">·</span></span>`}<span class="ticket-key">${ticket.key}</span><${FromHere} store=${store} ticket=${ticket} /></span>`;
  return html`<span class=${`face${tagged ? "" : " face-one"}`}>
    <span class=${`ticket-title${ticket.crown ? " crowned" : ""}`} dir="auto"><${StateMark} ticket=${ticket} board=${board} /><${CrownMark} ticket=${ticket} size=${15} />${ticket.title}</span>
    <span class="card-corner">${!tagged && meta}<${WorktreeMark} ticket=${ticket} />${since && html`<span class="card-age">${since}</span>`}</span>
    ${tagged && html`<span class="card-line"><${Tags} ticket=${ticket} />${meta}</span>`}
    ${ticket.hand?.reason && html`<span class="card-hand" dir="auto"><span class="card-hand-text">${ticket.hand.reason}</span>${ticket.hand.more > 0 && html`<span class="card-hand-more"> +${ticket.hand.more}</span>`}</span>`}
    <${Headline} agent=${agent} />
  </span>`;
}

// On a desktop's Board a card drags (T-530): `drag` is its column's drop
// state, absent where nothing drags.
function Card({ store, ticket, board, column, drag }) {
  const needs = needsYou(ticket);
  const cls = `ticket card${needs ? " card-attn" : ""}${drag?.before === ticket.id ? " drop-before" : ""}`;
  return html`<button type="button" class=${cls} data-id=${ticket.id} data-tint=${tintOf(ticket)}
    aria-pressed=${String(ticket.id === board.selected)} onClick=${() => store.select(ticket.id)}
    draggable=${drag ? "true" : undefined}
    onDragStart=${drag && ((e) => {
      dragged = ticket.id;
      e.dataTransfer.effectAllowed = "move";
      e.dataTransfer.setData("text/plain", ticket.key);
    })}
    onDragEnd=${drag && (() => {
      dragged = undefined;
      drag.end();
    })}>
    <${Face} store=${store} ticket=${ticket} board=${board} column=${column} />
  </button>`;
}

// A ticket written here that has not landed yet (T-497), dashed; it opens Sent.
function Ghost({ store, item, column }) {
  return html`<button type="button" class="ticket card ghost" data-id=${item.id} onClick=${() => store.setMode("sent")}>
    <span class="ticket-meta"><span>New</span><${Tick} state=${tickOf[item.status]} /><span>${item.status === "relay" ? "At the relay" : "In this browser"} · ${clock(item.at)}${column ? ` · → ${item.column}` : ""}</span></span>
    <span class="ticket-title" dir="auto">${item.title}</span>
  </button>`;
}

// A needs-you card is a card that answers what it can in place; the rest
// opens the ticket.
function NeedCard({ store, ticket, board, live }) {
  const pressed = ticket.id === board.selected;
  // A ticket can need you for its hand alone (T-1598), with no agent at all.
  const agent = ticket.agent || {};
  const { permission, dialog, trust, session } = agent;
  const entry = (permission || dialog || trust) ? store.entryFor(ticket) : undefined;
  const off = !live || answerBusy(entry);
  const send = (body) => store.sendInteraction({ ...body, ticket: ticket.id, session }, entry);
  const question = answerable(dialog) ? dialog.questions[0] : undefined;
  const expired = permission && Date.now() >= permission.expires_at;
  const tick = receiptTick(entry?.latest?.status);
  // A permission is approved on its card only when the card shows all of it
  // (T-1219): the command and at most its description. One with more fields
  // names how many and is answered on its ticket page, where each is drawn.
  const asked = permission ? requestFields(permission) : undefined;
  const whole = !!asked && asked.command !== undefined && asked.fields.every((f) => f.name === "description");
  const more = asked && !whole ? asked.fields.length : 0;
  return html`<article class="need" data-tint=${tintOf(ticket)}>
    <button type="button" class="ticket need-open" data-id=${ticket.id} aria-pressed=${String(pressed)}
      onClick=${() => store.select(ticket.id)}>
      <${Face} store=${store} ticket=${ticket} board=${board} column=${true} />
    </button>
    ${permission && html`<div class="need-body">
      <p class="need-line"><${Icon} name="shield" size=${15} cls="attn-ink" /><span>Wants to use ${permission.tool}</span></p>
      ${whole
        ? html`<${RequestFields} permission=${permission} cls="need-code" />`
        : html`${asked.command !== undefined && html`<${CodeBox} key=${`${permission.request}:command`} cls="need-code" text=${asked.command} what="command" />`}
          <button type="button" class="need-more" onClick=${() => store.select(ticket.id)}><${Icon} name="file" size=${14} />
            <span>${asked.command !== undefined ? `${more} more ${more === 1 ? "field" : "fields"}` : `${more} ${more === 1 ? "field" : "fields"}`} · open the ticket to read ${more === 1 ? "it" : "them"}</span></button>`}
    </div>`}
    ${trust && html`<div class="need-body">
      <p class="need-line"><${Icon} name="shield" size=${15} cls="attn-ink" /><span>Asks to trust this folder before it starts</span></p>
      ${trust.folder && html`<${CodeBox} key=${trust.request} cls="need-code" text=${trust.folder} what="folder" />`}
    </div>`}
    ${question && html`<div class="need-body">
      <p class="need-question" dir="auto">${question.question}</p>
      <div class="options">${question.options.map((option, index) =>
        optionButton(entry, dialog, option, index, "need", off,
          () => send({ op: "dialog", request: dialog.request, response: { answer: "choice", index } })))}</div>
    </div>`}
    ${agent.permission_refusal && html`<p class="need-note">${store.canLoadTicketDetail && agent.permission_omitted
      ? "Open the ticket to review this request." : agent.permission_refusal}</p>`}
    ${agent.pane_review && html`<p class="need-note">Review in agy's pane.</p>`}
    ${agent.dialog_omitted && html`<div class="need-body"><p class="need-note">${store.canLoadTicketDetail
      ? "Open the ticket to review this dialog." : DIALOG_OMITTED}</p></div>`}
    ${!live
      ? html`<p class="need-note"><${Icon} name="moon" size=${14} /><span>Answer this when your terminal is back.</span></p>`
      : permission
        ? html`<div class="need-actions">
            <button type="button" class="btn" disabled=${off || expired}
              onClick=${() => send({ op: "permission", request: permission.request, decision: "deny" })}>Deny</button>
            ${whole
              ? html`<button type="button" class="btn btn-attn" disabled=${off || expired}
                  onClick=${() => send({ op: "permission", request: permission.request, decision: "allow" })}>Approve once</button>`
              : html`<button type="button" class="btn btn-attn need-review" onClick=${() => store.select(ticket.id)}>Review to approve</button>`}
          </div>`
        : trust
          ? html`<div class="need-actions"><${TrustAccept} trust=${trust} off=${off} send=${send} /></div>`
        : dialog?.kind === "plan" || (dialog && !question) || agent.dialog_omitted || agent.permission_omitted
          ? html`<div class="need-actions"><button type="button" class="btn btn-attn" onClick=${() => store.select(ticket.id)}>${dialog?.kind === "plan" ? "Review plan" : dialog ? "Answer in the ticket" : "Open ticket"}</button></div>`
          : null}
    ${entry?.delivery && html`<p class="need-delivery" role="status">${tick && html`<${Tick} state=${tick} />`}<span>${entry.delivery}</span></p>`}
  </article>`;
}

// An agent whose process ended unasked (T-1208): its conversation is kept,
// and Resume takes it up again from here. Start fresh begins a new one.
function StoppedCard({ store, ticket, board, live }) {
  const waiting = startWaiting(store.startOf(ticket));
  const out = loggedOut(ticket.agent);
  return html`<article class="need stopped" data-tint=${tintOf(ticket)}>
    <button type="button" class="ticket need-open" data-id=${ticket.id} aria-pressed=${String(ticket.id === board.selected)}
      onClick=${() => store.select(ticket.id)}>
      <${Face} store=${store} ticket=${ticket} board=${board} column=${true} />
    </button>
    <div class="need-body"><p class="need-line">${stoppedWhen(board, ticket.agent)} · ${out ? "log in at your terminal first, then Resume" : "its conversation is kept"}</p></div>
    <div class="need-actions">
      <button type="button" class=${`btn${out ? "" : " btn-pri"} resume-agent`} disabled=${!live || !store.canResume || waiting}
        onClick=${() => store.resumeAgent(ticket.id)}><${Icon} name="play" size=${14} /><span>Resume</span></button>
      <button type="button" class="btn fresh-agent" disabled=${!live || !store.canStart || waiting}
        onClick=${() => store.openStart(ticket.id)}>Start fresh</button>
    </div>
  </article>`;
}

function Group({ label, count, attn, children }) {
  return html`<section class="group">
    <h3 class="group-label">${attn && html`<span class="mark mark-attn pulse" aria-hidden="true"></span>`}<span>${label}</span><span class="group-count">${count}</span></h3>
    ${children}
  </section>`;
}

// Shown while this view is not live: what is known, and since when.
function Asleep({ store }) {
  const link = store.link;
  if (link === "live" || link === "connecting") return null;
  const nonet = link === "nonet" || link === "relay";
  const seen = lastSeen(store.board);
  const title = link === "nonet" ? "You’re offline" : link === "relay" ? "The relay is out of reach" : "Your terminal is out of reach";
  // A board with tickets keeps its room: one line that opens the
  // Connection page, where the whole explanation is (T-1600).
  if (store.board?.tickets.length)
    return html`<button id="away-note" type="button" class="away-note" aria-label=${`${title}. Open connection details`}
      onClick=${() => store.openSettings(true)}>
      <${Icon} name=${nonet ? "wifiOff" : "moon"} size=${16} />
      <span>${title}<small>${seen ? `Last seen ${seen}` : "Not seen yet"} · tap for details</small></span></button>`;
  return html`<section class="hero" aria-label="Connection">
    <div class="hero-top">
      <${Shin} size="medium" scale=${3} mood=${nonet ? "surprised" : "asleep"} light="dim" />
      <div>
        <h3>${title}</h3>
        <p class="hero-sub">${seen ? `Last seen ${seen}` : "Not seen yet"}</p>
      </div>
    </div>
    <p class="hero-body">${link === "asleep"
      ? `Your machine may be asleep, or mesimon isn’t running. This is the board as it was then. ${store.collects
        ? store.active?.mailPrompts
          ? "Tickets and messages to awake agents wait for it; answering and starting agents need it back."
          : "Tickets wait for it; answering and prompting need it back."
        : "Answering, prompting and sending tickets need your terminal back."}`
      : "This browser can’t reach the relay right now. This is the board as it was when it last could."}</p>
  </section>`;
}

// A ticket the terminal refused, or whose delivery is unknown (T-1600): it
// stays in Waiting until dismissed, its words one press from being copied.
function Stuck({ store, item }) {
  const words = [item.title, item.description].filter(Boolean).join("\n\n");
  return html`<article class="ticket card stuck" data-id=${item.id} data-status=${item.status}>
    <span class="ticket-meta"><span>${item.status === "unknown" ? "Unknown" : "Not created"}</span><span>${clock(item.at)} · → ${item.column}</span></span>
    <span class="ticket-title" dir="auto">${item.title}</span>
    <span class="field-note">${item.status === "unknown"
      ? "The terminal may have created it: check the board before you send it again."
      : item.message || "The terminal refused it."}</span>
    <span class="sent-actions">
      <button type="button" class="btn btn-quiet stuck-copy" onClick=${async () => {
        store.say((await copyText(words)) ? "Copied" : "Could not copy");
        store.emit();
      }}>Copy text</button>
      <button type="button" class="btn btn-quiet stuck-dismiss" onClick=${() => store.discardSent(item.id)}>Dismiss</button>
    </span>
  </article>`;
}

// Tickets written here that have not landed yet (T-497): what waits in this
// browser or at the relay, as the Board's ghosts. One opens Sent.
function Waiting({ store }) {
  const waiting = store.sent.waiting(store.active?.pin.board);
  const stuck = store.sent.stuck(store.active?.pin.board);
  if (!waiting.length && !stuck.length) return null;
  return html`<${Group} label="Waiting to land" count=${waiting.length + stuck.length}>
    <div class="cards">${waiting.map((item) => html`<${Ghost} key=${item.id} store=${store} item=${item} column=${true} />`)}
      ${stuck.map((item) => html`<${Stuck} key=${item.id} store=${store} item=${item} />`)}</div>
  </${Group}>`;
}

// An empty board says so, and offers the first ticket (T-1219).
function NoTickets({ store }) {
  return html`<div class="empty empty-board">
    <p>This board has no tickets yet.</p>
    <button id="empty-new" type="button" class="btn btn-pri" disabled=${!store.board || !store.filesHere}
      onClick=${() => store.openComposer()}><${Icon} name="plus" size=${16} width=${2.4} /><span>New ticket</span></button>
  </div>`;
}

export function NowList({ store, board, live }) {
  const { needs, stopped, working, idle, created } = board.sections();
  const empty = !needs.length && !stopped.length && !working.length && !idle.length && !created.length;
  return html`
    <${Asleep} store=${store} />
    ${board.digest && html`<div id="digest" class="digest" role="status">
      <${Icon} name="hourglass" size=${15} />
      <span>Since ${clock(board.digest.since)}: ${digestWords(board.digest)}.</span>
      <button id="digest-x" type="button" class="icon-btn" aria-label="Dismiss" onClick=${() => store.dismissDigest()}><${Icon} name="x" size=${15} /></button>
    </div>`}
    <${Waiting} store=${store} />
    ${needs.length > 0 && html`<${Group} label="Needs you" count=${needs.length} attn=${true}>
      <div class="needs">${needs.map((t) => html`<${NeedCard} key=${t.id} store=${store} ticket=${t} board=${board} live=${live} />`)}</div>
    </${Group}>`}
    ${stopped.length > 0 && html`<${Group} label="Stopped" count=${stopped.length}>
      <div class="needs">${stopped.map((t) => html`<${StoppedCard} key=${t.id} store=${store} ticket=${t} board=${board} live=${live} />`)}</div>
    </${Group}>`}
    ${working.length > 0 && html`<${Group} label="Working" count=${working.length}>
      <div class="cards">${working.map((t) => html`<${Card} key=${t.id} store=${store} ticket=${t} board=${board} column=${true} />`)}</div>
    </${Group}>`}
    ${idle.length > 0 && html`<${Group} label="Idle" count=${idle.length}>
      <div class="cards">${idle.map((t) => html`<${Card} key=${t.id} store=${store} ticket=${t} board=${board} column=${true} />`)}</div>
    </${Group}>`}
    ${created.length > 0 && html`<${Group} label="Recently created" count=${created.length}>
      <div class="cards">${created.map((t) => html`<${Card} key=${t.id} store=${store} ticket=${t} board=${board} column=${true} />`)}</div>
    </${Group}>`}
    ${empty && (!board.search && !board.tickets.length
      ? html`<${NoTickets} store=${store} />`
      : html`<p class="empty">${board.search ? "No tickets match your search." : "Nothing in the last hour. Open Board to see every ticket."}</p>`)}
  `;
}

// The card a drag holds (T-530); one at a time.
let dragged;
// Where a drop over a column lands: before the first card whose middle is
// below the pointer, or at the column's end.
const dropBefore = (column, y) => {
  for (const node of column.querySelectorAll(".ticket.card[data-id]:not(.ghost)")) {
    if (node.dataset.id === dragged) continue;
    const rect = node.getBoundingClientRect();
    if (y < rect.top + rect.height / 2) return node.dataset.id;
  }
  return null;
};

// Phone: one column at a time. Tablet: columns stacked. Desktop: side by
// side, and there a card drags to another column or to another place in its
// own (T-530). Everywhere, the line on the ticket's page moves it.
export function BoardList({ store, board, bp }) {
  const [drop, setDrop] = useState(null);
  const drags = bp === "desktop" && store.canEdit("move");
  const tickets = board.visible();
  const columns = bp === "phone" ? board.columns.filter((c) => c === board.column) : board.columns;
  if (!tickets.length && board.search) return html`<p class="empty">No tickets match your search.</p>`;
  if (!board.tickets.length && !store.sent.waiting(store.active?.pin.board).length)
    return html`<${NoTickets} store=${store} />`;
  return html`<div class=${bp === "desktop" ? "kanban" : bp === "phone" ? "stack single" : "stack"}>${columns.map((column) => {
    const group = tickets.filter((t) => t.column === column);
    const ghosts = store.sent.waiting(store.active?.pin.board).filter((i) => i.column === column);
    // What the column is for shows on the title's hover (T-506), so every
    // column's first card starts at the same height.
    const about = board.columnDescriptions[column];
    const here = drop?.column === column ? drop : undefined;
    const drag = drags ? { before: here?.before, end: () => setDrop(null) } : undefined;
    const over = drags
      ? {
          onDragOver: (e) => {
            if (!dragged) return;
            e.preventDefault();
            e.dataTransfer.dropEffect = "move";
            const before = dropBefore(e.currentTarget, e.clientY);
            if (here?.before !== before || !here) setDrop({ column, before });
          },
          onDragLeave: (e) => {
            if (here && !e.currentTarget.contains(e.relatedTarget)) setDrop(null);
          },
          onDrop: (e) => {
            if (!dragged) return;
            e.preventDefault();
            const id = dragged;
            const before = dropBefore(e.currentTarget, e.clientY);
            dragged = undefined;
            setDrop(null);
            store.moveTicket(id, column, before);
          },
        }
      : {};
    return html`<section class=${`column${here ? " drop-target" : ""}`} key=${column} aria-label=${column} ...${over}>
      <h3 class="column-label" title=${about || undefined}><span>${column}</span><span class="group-count">${group.length}</span></h3>
      ${bp === "phone" && about && html`<p class="column-note" dir="auto">${about}</p>`}
      <div class=${`cards${here && here.before === null ? " drop-end" : ""}`}>
        ${ghosts.map((item) => html`<${Ghost} key=${item.id} store=${store} item=${item} />`)}
        ${group.map((t) => html`<${Card} key=${t.id} store=${store} ticket=${t} board=${board} drag=${drag} />`)}
      </div>
      ${store.filesHere && !board.closedColumns.includes(column) && html`<button type="button" class="add-to-column" data-column=${column}
        onClick=${() => store.openComposer(column)}><${Icon} name="plus" size=${16} /><span>${bp === "phone" ? `New ticket in ${column}` : `Add to ${column}`}</span></button>`}
    </section>`;
  })}</div>${board.omitted > 0 && html`<p class="empty" id="omitted">${omittedWords(board.omitted)}</p>`}`;
}

const dayOf = (at) => {
  const day = new Date(at);
  day.setHours(0, 0, 0, 0);
  const today = new Date();
  today.setHours(0, 0, 0, 0);
  const days = Math.round((today - day) / 86400000);
  return days === 0
    ? "Today"
    : days === 1
      ? "Yesterday"
      : day.toLocaleDateString([], { weekday: "short", day: "numeric", month: "short" });
};

const tickOf = { sending: "clock", local: "clock", relay: "one", landed: "two" };
// Picked up at the desk (T-497): the two ticks turn teal.
const tickFor = (item) => (item.status === "landed" && item.picked ? "picked" : tickOf[item.status]);
const pickedLine = (item) =>
  `${item.picked.by === "agent" ? "An agent started on it" : "Opened at your desk"} · ${clock(item.picked.at)}`;
const saidOf = {
  sending: "Sending",
  local: "In this browser",
  relay: "At the relay",
  landed: "On your board",
  unknown: "Delivery unknown",
  rejected: "Not created",
  withdrawn: "Unsent",
};

function SentItem({ store, board, item }) {
  const said = saidOf[item.status];
  if (item.status === "withdrawn")
    return html`<p class="sent-gone" data-id=${item.id}>You unsent “<span dir="auto">${item.title}</span>”</p>`;
  // A landed ticket is the board's own card while the host has it (T-665):
  // its column, tags and agent as they are now, and on the board it opens
  // the ticket. One no longer on the board keeps the words it was sent with.
  const landed = item.status === "landed" && !!item.ticket;
  const where = landed ? board.whereIs(item.ticket) : {};
  const tick = tickFor(item);
  // Still on its way: it can be edited or taken back until the host has it.
  const waiting = item.status === "local" || item.status === "relay";
  const bubble = html`
    <span class="sent-title" dir="auto">${item.title}</span>
    ${item.description && html`<span class="sent-desc" dir="auto">${item.description}</span>`}
    <span class="sent-meta">
      <span>→ ${item.column}</span>
      ${item.tags.map((t) => html`<span class=${`tag tint-${t.tint}`} key=${`${t.group}:${t.name}`}>${t.name}</span>`)}
      <span>${clock(item.at)}</span>
      ${tick && !landed && html`<span class="sent-tick" title=${item.picked ? "Picked up" : said}><${Tick} state=${tick} /><span class="sr-only">${item.picked ? "Picked up" : said}</span></span>`}
    </span>`;
  const sys = (words) => html`<p class="sent-sys"><span class="sent-tick" title=${item.picked ? "Picked up" : said}><${Tick} state=${tick} /><span class="sr-only">${item.picked ? "Picked up" : said}</span></span><span>${words}</span></p>`;
  return html`<article class="sent-item" data-status=${item.status} data-picked=${item.picked?.by} data-id=${item.id}
    data-where=${landed ? (where.archived ? "archived" : where.ticket ? "board" : "gone") : undefined}
    aria-label=${`${item.title}, ${item.picked ? "picked up" : said}`}>
    ${where.archived
      ? html`<div class="ticket card card-archived" data-id=${where.ticket.id}><${Face} store=${store} ticket=${where.ticket} board=${board} archived=${true} /></div>`
      : where.ticket
        ? html`<${Card} store=${store} ticket=${where.ticket} board=${board} column=${true} />`
        : html`<div class="sent-bubble">${bubble}</div>`}
    ${waiting && html`<div class="sent-waiting" role="group" aria-label=${said}>
      <p>${item.status === "local"
        ? store.link === "nonet"
          ? "In this browser. It goes out when you’re back online."
          : "In this browser. It goes out when the relay answers."
        : "Sealed at the relay. It lands when your terminal is back."}</p>
      <div class="sent-actions">
        <button type="button" class="btn btn-quiet" onClick=${() => store.unsendSent(item.id)}>Unsend</button>
        <button type="button" class="btn btn-quiet" onClick=${() => store.editSent(item.id)}>Edit</button>
      </div>
    </div>`}
    ${landed && sys(`Landed as ${item.key} in ${item.column} · ${clock(item.at)}${where.ticket ? "" : " · no longer on the board"}`)}
    ${item.picked && html`<p class="sent-sys sent-picked"><${Tick} state="picked" /><span>${pickedLine(item)}</span></p>`}
    ${(item.status === "unknown" || item.status === "rejected") && html`<div class="sent-problem" role="group" aria-label=${said}>
      <p>${item.status === "unknown"
        ? "Delivery unknown. The terminal may have created it: check the board before you send it again."
        : `Not created: ${item.message || "the terminal refused it."}`}</p>
      <div class="sent-actions">
        <button type="button" class="btn btn-quiet" onClick=${() => store.discardSent(item.id)}>Discard</button>
        <button type="button" class="btn" onClick=${() => store.editSent(item.id)}>Edit and send again</button>
      </div>
    </div>`}
  </article>`;
}

// Find (T-1208), a narrow screen's fourth tab: the tickets the words match,
// or the last few touched while there are none. It lists tickets and
// Sent's way in (T-1600): the things to do it once held were taken out by
// the person's decision, and Sent's entry is back, since a narrow screen has
// no other way to it but a ticket still waiting to land.
export function FindList({ store, board }) {
  const query = board.search.trim();
  const hits = board.found();
  const unsettled = store.sent.unsettled(store.active?.pin.board);
  return html`
    ${hits.length > 0 && html`<${Group} label=${query ? "Tickets" : "Recent"} count=${hits.length}>
      <div class="cards">${hits.map((t) => html`<${Card} key=${t.id} store=${store} ticket=${t} board=${board} column=${true} />`)}</div>
    </${Group}>`}
    ${query && !hits.length && html`<p class="empty">No tickets match your search.</p>`}
    <button id="find-sent" type="button" class="btn btn-quiet find-sent" onClick=${() => store.setMode("sent")}>
      <${Icon} name="send" size=${16} /><span>Sent</span>${unsettled > 0 && html`<span class="badge badge-quiet" aria-label=${`${unsettled} not landed yet`}>${unsettled}</span>`}</button>
  `;
}

// Oldest first, the newest by the bar, the way a conversation reads.
export function SentList({ store, board }) {
  const items = store.sent.forBoard(store.active?.pin.board);
  if (!items.length)
    return html`<div class="sent-empty">
      <${Shin} size="medium" scale=${4} />
      <h3>Nothing sent yet</h3>
      <p>Tickets you write here land on your board, quietly: no agent starts until you start one at your terminal.</p>
    </div>`;
  let day;
  return html`<div class="sent-feed">
    ${items.map((item) => {
      const label = dayOf(item.at);
      const heading = label !== day && html`<h3 class="sent-day" key=${`day-${label}`}>${label}</h3>`;
      day = label;
      return [heading, html`<${SentItem} key=${item.id} store=${store} board=${board} item=${item} />`];
    })}
  </div>`;
}

export function ColumnTabs({ store, board }) {
  // A swipe can bring a column whose tab is out of sight: keep it in view.
  const strip = useRef();
  const syncFade = (node) => {
    if (!node) return;
    const left = node.scrollLeft > 2;
    const right = node.scrollWidth - node.clientWidth - node.scrollLeft > 2;
    const next = left && right ? "both" : left ? "left" : right ? "right" : "";
    if (next) node.dataset.fade = next;
    else delete node.dataset.fade;
  };
  useLayoutEffect(() => {
    const node = strip.current;
    const tab = node?.querySelector('[aria-pressed="true"]');
    if (tab) {
      const left = tab.getBoundingClientRect().left - node.getBoundingClientRect().left + node.scrollLeft;
      const pad = 16;
      if (left - pad < node.scrollLeft) node.scrollLeft = left - pad;
      else if (left + tab.offsetWidth + pad > node.scrollLeft + node.clientWidth)
        node.scrollLeft = left + tab.offsetWidth + pad - node.clientWidth;
    }
    syncFade(node);
    if (!node || typeof ResizeObserver !== "function") return;
    const watch = new ResizeObserver(() => syncFade(node));
    watch.observe(node);
    return () => watch.disconnect();
  }, [board.column, board.columns.join("\n")]);
  return html`<div class="column-tabs" role="group" aria-label="Column" ref=${strip} onScroll=${(e) => syncFade(e.currentTarget)}>${board.columns.map((column) => {
    const count = board.visible().filter((t) => t.column === column).length;
    return html`<button type="button" class="column-tab" data-column=${column} aria-pressed=${String(column === board.column)}
      title=${board.columnDescriptions[column] || undefined}
      onClick=${() => store.setColumn(column)}><span>${column}</span><span class="group-count">${count}</span></button>`;
  })}</div>`;
}
