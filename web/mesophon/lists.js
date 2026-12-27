// The work list: Now (agents grouped by the host's state word, a stopped
// one only for an hour, T-560, the crown always, T-2042; then the tickets
// created within the hour, T-668), Board (every ticket, by column) and Sent
// (the tickets this browser filed). A ticket is the same card in Now and on
// the Board (T-533); a card is a button, and the pressed one is selected.
import { Fragment, html, useLayoutEffect, useRef, useState } from "./html.js";
import { Icon, Tick } from "./icons.js";
import { Shin } from "./shin.js";
import { CodeBox, DIALOG_OMITTED, RequestFields, SandboxNote, TEXT_LEFT, TrustAccept, actsOn, answerable, optionButton, requestFields } from "./dialogs.js";
import { startWaiting, wakeWords } from "./starts.js";
import { letterWords, trackingLetter, waitingLetter } from "./letters.js";
import { onPhone } from "./viewport.js";
import { copyText } from "./markdown.js";
import { answerBusy, forCard, cardKey, permissionClosed, receiptTick } from "./sessions.js";
import { RECENT_MS, helperCardState, omittedWords, needsYou } from "./board.js";
import { helperRecipient, sessionAgent } from "./store.js";
import { mixTrackMark, swipeTrack } from "./swipe.js";

const clock = (at) => new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
export const lastSeen = (board) => (board?.receivedAt ? clock(board.receivedAt) : "");
const COUNT_WORDS = ["Nothing", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten", "Eleven", "Twelve"];
export function needsSentence(count, board) {
  if (!count) {
    if (board?.cached || board?.omitted > 0 || board?.search?.trim() || (board?.filter && board.filter !== "all")) return "";
    return "Nothing needs you";
  }
  return count === 1 ? "One thing needs you" : `${COUNT_WORDS[count] || count} things need you`;
}
const HAND_WORDS = { decision: "Decision", question: "Question", step: "Step", notice: "Notice", proposal: "Setup change", plain: "Hand" };
export function inboxHandKind(ticket) {
  const open = ticket?.person_hands?.filter((h) => h.waits);
  const count = open?.length || (ticket?.hand ? 1 + (ticket.hand.more || 0) : 0);
  if (count > 1) return { text: `${count} hands`, many: true };
  if (!count) return null;
  const first = open?.[0];
  return { text: first?.row?.setup || first?.setup ? "Setup change" : HAND_WORDS[first?.kind] || "Hand", many: false };
}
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
  return html`<${Icon} name="crown" size=${size} width=${2.2} cls="crown-mark" /><span class="sr-only" dir="ltr">Wears the crown: </span>`;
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

// The ticket's tags, each carrying its tint (T-506): the stylesheet paints
// it per surface, the name in its tint in a list (T-1987).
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
const startTick = { sending: "clock", queued: "clock", provisioning: "clock", starting: "clock", started: "two" };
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
  if (item.session) return { text: wakeWords(item), tick: startTick[item.status], err: item.status === "rejected", at: item.at };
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
// On a parked agent it is the wake (T-510), whose words a sheet asks for.
// Over an empty seat it starts at once on the title (T-2137): the message
// box under it is where other words go. The ticket page alone holds it.
export function StartButton({ store, ticket }) {
  const waiting = startWaiting(store.startOf(ticket));
  const asleep = ticket.agent?.state === "sleeping";
  return html`<button type="button" class=${asleep ? "btn start-agent" : "btn btn-pri start-agent"} data-start=${ticket.id}
    aria-label=${asleep ? `Wake agent on ${ticket.key}` : `Start on the title of ${ticket.key}`} disabled=${!store.canStart || waiting}
    onClick=${() => (asleep ? store.openStart(ticket.id) : store.startOnTitle(ticket.id))}><${Icon} name="play" size=${16} /><span>${asleep ? "Wake agent" : "Start on the title"}</span></button>`;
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
  const helpers = ticket.helpers || [];
  const state = ticket.agent?.state;
  const helperNeeds = helpers.some((h) => h.state === "needs attention");
  const helperWorks = helpers.some((h) => ["starting", "working", "stopping"].includes(h.state));
  const helperFailed = helpers.some((h) => helperCardState(h, ticket, board.columns, board.now) === "failed");
  if (state === "needs attention" || helperNeeds) return html`<span class="title-glyph"><span class="mark mark-attn" aria-hidden="true"></span></span>`;
  if (state === "starting" || state === "working" || state === "stopping" || helperWorks)
    return html`<span class="title-glyph"><${Icon} name="spinner" size=${15} width=${2.4} cls="spin mark-icon" /></span>`;
  if (board.stoppedNow(ticket) || (!ticket.agent && helperFailed))
    return html`<span class="title-glyph"><span class="mark mark-stopped" aria-hidden="true"></span><span class="sr-only" dir="ltr">stopped: </span></span>`;
  if (!ticket.agent && !helpers.length) return null;
  const asleep = ticket.agent
    ? state === "sleeping" || state === "exited"
    : helpers.every((h) => h.state === "sleeping" || h.state === "exited");
  return html`<span class="title-glyph"><span class=${`mark ${asleep ? "mark-asleep" : "mark-idle"}`} aria-hidden="true"></span></span>`;
}

function InboxMark({ ticket, board }) {
  const agent = ticket.agent;
  const helpers = ticket.helpers || [];
  const state = agent?.state;
  if (board.stoppedNow(ticket))
    return html`<span class="inbox-mark mark-stopped"><svg class="icon" width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M9 6v12M15 6v12" /></svg><span class="sr-only" dir="ltr">stopped: </span></span>`;
  const working = state === "starting" || state === "working" || state === "stopping" ||
    helpers.some((h) => ["starting", "working", "stopping"].includes(h.state));
  const helperPermission = helpers.some((h) => h.permission || h.trust || h.permission_omitted || h.permission_refusal);
  const helperNeeds = helpers.some((h) => h.state === "needs attention");
  const wake = ticket.crown_wake_notice;
  const [tone, name, size = 16] = ticket.hand
    ? [" mark-attn", "hand"]
    : agent?.permission || agent?.trust || agent?.permission_omitted || agent?.permission_refusal || helperPermission
      ? [" mark-attn", "shield"]
      : state === "needs attention" || helperNeeds || (wake && !working)
        ? [" mark-attn", wake && state !== "needs attention" && !helperNeeds ? "crown" : "hand"]
        : working
          ? [" mark-work", "spinner", 15]
          : !agent && !helpers.length
            ? ["", "file"]
            : (agent ? state === "sleeping" || state === "exited" : helpers.every((h) => h.state === "sleeping" || h.state === "exited"))
              ? [" mark-asleep", "moon", 15]
              : [" mark-idle", "check"];
  return html`<span class=${`inbox-mark${tone}`} aria-hidden="true"><${Icon} name=${name} size=${size}
    width=${name === "spinner" ? 2.2 : 1.8} cls=${name === "spinner" ? "spin" : ""} /></span>`;
}

// Why an agent's process ended (T-1208), in the card's words.
const EXIT_WORDS = {
  crashed: "Crashed",
  killed: "Ended",
  logged_out: "Logged out",
  user_quit: "Ended",
  cleared: "Cleared",
  dismissed: "Dismissed",
  resumed: "Resumed elsewhere",
};
export const exitWords = (agent) => EXIT_WORDS[agent?.exit?.reason] || "Ended";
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
function InboxMeta({ store, ticket, board, column, archived, cls = "" }) {
  const tags = ticket.tags || [];
  const showCrown = !ticket.crown && crownTouch(board, ticket);
  return html`<span class=${`ticket-meta${cls ? ` ${cls}` : ""}`}><span class="ticket-key">${ticket.key}</span><${FromHere} store=${store} ticket=${ticket} />${(column || archived) && html`<span aria-hidden="true">·</span><span class=${archived ? "archived-word" : undefined} data-part="column">${archived ? "Archived" : ticket.column}</span>`}${showCrown && html`<span aria-hidden="true">·</span><${CrownWord} board=${board} ticket=${ticket} />`}${tags.map((t) => html`<span aria-hidden="true">·</span><span class=${`tag tint-${t.tint}`} key=${`${t.group}:${t.name}`}>${t.name}</span>`)}</span>`;
}

function helperCardName(helper, helpers) {
  const sameRole = helpers.filter((h) => h.name === helper.name).length > 1;
  return sameRole && helper.tier ? `${helper.name} ${helper.tier}` : helper.name;
}

// Quiet extra card line (T-2108): only working (`*`), failed/crashed (`x`), or
// waiting (`!`) helpers appear. Idle, sleeping and cleanly ended helpers add nothing.
function CardHelpers({ ticket, board, omitWaiting = false }) {
  const helpers = ticket.helpers || [];
  if (!helpers.length) return null;
  const notable = helpers
    .map((h) => ({ h, kind: helperCardState(h, ticket, board.columns, board.now) }))
    .filter(({ kind }) => kind && !(omitWaiting && kind === "waiting"));
  if (!notable.length) return null;
  return html`<span class="card-helpers">${notable.map(({ h, kind }, idx) => html`${idx > 0 ? " " : ""}<span key=${h.session}
    class=${`card-helper${kind === "waiting" ? " card-helper-attn" : ""}`} dir="auto">
    <span class="card-helper-mark" aria-hidden="true">${kind === "waiting" ? "!" : kind === "working" ? "*" : "x"}</span>${" "}<span>${helperCardName(h, helpers)}</span>
    ${h.crown_started && html`<${Icon} name="crown" size=${11} width=${2.2} cls="card-helper-crown" />`}
  </span>`)}</span>`;
}

function helperNeedReason(helper) {
  if (helper.permission) return `wants to use ${helper.permission.tool}`;
  if (helper.permission_omitted || helper.permission_refusal) return "needs permission";
  if (helper.trust) return "asks to trust this folder";
  if (helper.dialog?.kind === "plan") return "has a plan";
  if (helper.dialog?.kind === "questions") return "asks a question";
  return "needs attention";
}

// What an agent's dialog asks, in the one line a card with no buttons has for
// it: the words the Inbox's card draws in its body.
function askLine(agent) {
  if (agent.permission) return `Permission · wants to use ${agent.permission.tool}`;
  const question = agent.dialog?.kind === "questions" && agent.dialog.questions?.[0]?.question;
  if (question) return question;
  if (!(agent.permission_omitted || agent.permission_refusal || agent.trust || agent.dialog || agent.dialog_omitted)) return "";
  const words = helperNeedReason(agent);
  return words[0].toUpperCase() + words.slice(1);
}

// `sub` is a card whose body says these things under the face; `foot` is what
// a card adds under its bottom line.
function Face({ store, ticket, board, column, archived, inbox = false, showMeta = true, sub = false, foot }) {
  const agent = ticket.agent;
  const helpers = ticket.helpers || [];
  const primaryOrFirst = agent || helpers[0];
  const since = stateAge(board, primaryOrFirst);
  if (inbox) {
    const kind = inboxHandKind(ticket);
    const state = agent?.state;
    // A dialog or a stop outranks what the agent last said.
    const news = sub || !agent ? "" : askLine(agent) || (board.stoppedNow(ticket) ? stoppedWhen(board, agent) : "");
    const hasHeadline = !!(state === "stopping" || agent?.startup_notice || agent?.said || agent?.doing);
    const hasNotableHelpers = helpers.some((h) => helperCardState(h, ticket, board.columns, board.now));
    const quietSub = !agent
      ? helpers.length
        ? "No main agent"
        : "No agent yet"
      : !hasHeadline && !needsYou(ticket) && !hasNotableHelpers
        ? state === "sleeping"
          ? "Asleep"
          : state === "idle"
            ? "Idle"
            : state === "exited"
              ? exitWords(agent)
              : ""
        : "";
    return html`<span class="face">
      <span class=${`ticket-title${ticket.crown ? " crowned" : ""}`} dir="auto"><${CrownMark} ticket=${ticket} size=${15} />${ticket.title}</span>
      <span class="card-corner">${kind
        ? html`<span class=${`card-kind${kind.many ? " card-hand-more" : ""}`}>${kind.text}</span>`
        : html`<${WorktreeMark} ticket=${ticket} />${!sub && since && html`<span class="card-age">${since}</span>`}`}</span>
      ${ticket.hand?.reason && html`<span class="card-hand" dir="auto"><span class="card-hand-text">${ticket.hand.reason}</span></span>`}
      ${!ticket.hand && ticket.crown_wake_notice && html`<span class="card-hand"><span class="card-hand-text">${ticket.crown_wake_notice}</span></span>`}
      ${!ticket.hand && !ticket.crown_wake_notice && (!sub || (!agent && helpers.length)) && (news
        ? html`<span class="inbox-sub" dir="auto">${news}</span>`
        : hasHeadline ? html`<${Headline} agent=${agent} />` : quietSub && html`<span class="inbox-sub">${quietSub}</span>`)}
      <${CardHelpers} ticket=${ticket} board=${board} omitWaiting=${sub} />
      ${showMeta && html`<${InboxMeta} store=${store} ticket=${ticket} board=${board} column=${column} archived=${archived} />`}
      ${foot}
    </span>`;
  }
  const tagged = ticket.tags?.length > 0;
  const showCrown = !ticket.crown && crownTouch(board, ticket);
  const meta = html`<span class="ticket-meta">${showCrown && html`<${CrownWord} board=${board} ticket=${ticket} /><span aria-hidden="true">·</span>`}${(column || archived) && html`<span class=${archived ? "archived-word" : undefined} data-part="column">${archived ? "Archived" : ticket.column}<span aria-hidden="true">·</span></span>`}<span class="ticket-key">${ticket.key}</span><${FromHere} store=${store} ticket=${ticket} /></span>`;
  return html`<span class=${`face${tagged ? "" : " face-one"}`}>
    <span class=${`ticket-title${ticket.crown ? " crowned" : ""}`} dir="auto"><${StateMark} ticket=${ticket} board=${board} /><${CrownMark} ticket=${ticket} size=${15} />${ticket.title}</span>
    <span class="card-corner">${!tagged && meta}<${WorktreeMark} ticket=${ticket} />${since && html`<span class="card-age">${since}</span>`}</span>
    ${tagged && html`<span class="card-line"><${Tags} ticket=${ticket} />${meta}</span>`}
    ${ticket.hand?.reason && html`<span class="card-hand" dir="auto"><span class="card-hand-text">${ticket.hand.reason}</span>${ticket.hand.more > 0 && html`<span class="card-hand-more"> +${ticket.hand.more}</span>`}</span>`}
    ${!ticket.hand && ticket.crown_wake_notice && html`<span class="card-hand"><span class="card-hand-text">${ticket.crown_wake_notice}</span></span>`}
    ${!agent && helpers.length > 0 && html`<span class="headline headline-quiet">No main agent</span>`}
    <${Headline} agent=${agent} />
    <${CardHelpers} ticket=${ticket} board=${board} />
  </span>`;
}

// On a desktop's Board a card drags (T-530): `drag` is its column's drop
// state, absent where nothing drags.
function Card({ store, ticket, board, column, drag, onBoard, inbox = false }) {
  const needs = needsYou(ticket);
  const cls = `ticket card${needs ? " card-attn" : ""}${drag?.before === ticket.id ? " drop-before" : ""}`;
  const live = onBoard && store.steady && !board.cached;
  const notice = live && (ticket.work_notice
    ? html`<span class="work-notice">${ticket.work_notice}</span>`
    : ticket.repeated_asks && html`
      <span class="repeated-asks">${ticket.repeated_asks.count} asks<span class="ask-span"> · ${Math.floor(ticket.repeated_asks.minutes / 60)}h</span>${ticket.repeated_asks.cost && html`<span class="ask-cost"> · ~${ticket.repeated_asks.cost}</span>`}</span>`);
  return html`<button data-acts-on=${JSON.stringify(["ticket", ticket.id])} data-press="open" type="button" class=${cls} data-id=${ticket.id} data-tint=${tintOf(ticket)}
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
    ${inbox && html`<${InboxMark} ticket=${ticket} board=${board} />`}
    <${Face} store=${store} ticket=${ticket} board=${board} column=${column} inbox=${inbox} foot=${inbox && notice} />
    ${!inbox && notice}
  </button>`;
}

// A ticket written here that has not landed yet (T-497), dashed; it opens Sent.
function Ghost({ store, item, column }) {
  return html`<button data-press="sent" type="button" class="ticket card ghost" data-id=${item.id} data-acts-on=${JSON.stringify(["sent", item.id])} onClick=${() => store.setMode("sent", item.id)}>
    <span class="ticket-meta"><span>New</span><${Tick} state=${tickOf[item.status]} /><span>${item.status === "relay" ? "At the relay" : "In this browser"} · ${clock(item.at)}${column ? ` · → ${item.column}` : ""}</span></span>
    <span class="ticket-title" dir="auto">${item.title}</span>
  </button>`;
}

// A helper opens on its own tab. Only a fully visible permission can
// also be decided here, under the same rule as the primary's.
function HelperNeed({ store, ticket, h, live }) {
  const p = h.permission;
  const asked = p && requestFields(p);
  const whole = asked && asked.command !== undefined && asked.fields.every(f => f.name === "description");
  const inline = whole && !store.helperAnswerBlock(ticket, h);
  const entry = p && store.entryFor(ticket, h.session);
  const off = !live || answerBusy(entry) || (p && (Date.now() >= p.expires_at || permissionClosed(entry, cardKey(p))));
  const decide = decision => store.sendInteraction({
    op: "permission", ticket: ticket.id, session: h.session, ...forCard(p), decision,
  }, entry);
  return html`<div class="need-body" data-acts-on=${actsOn("helper-need", ticket, p || h.dialog, h)}>
    <div class="need-body need-helper">
      <p class="need-helper-text" dir="auto">
        <span class="need-helper-who"><b>${helperRecipient(h)}</b>${h.crown_started && html`<${Icon} name="crown" size=${12} width=${2.2} cls="card-helper-crown" />`}</span>
        <span> ${helperNeedReason(h)}</span>
      </p>
      <button data-press=${"open-helper:" + h.session} type="button" class="btn need-helper-open"
        onClick=${() => store.select(ticket.id, { session: h.session })}>Open</button>
    </div>
    ${inline && html`<${RequestFields} permission=${p} cls="need-code" />
      <div class="need-actions">
        <button data-press="deny" type="button" class="btn" disabled=${off} onClick=${() => decide("deny")}>Deny</button>
        <button data-press="allow" type="button" class="btn btn-attn" disabled=${off} onClick=${() => decide("allow")}>Approve once</button>
      </div>`}
    ${h.answer_blocked && html`<p class="need-note">${h.answer_blocked}</p>`}
    ${entry?.delivery && html`<p class="need-delivery" role="status">${entry.delivery}</p>`}
  </div>`;
}

// A needs-you card is a card that answers what it can in place; the rest
// opens the ticket.
function NeedCard({ store, ticket, board, live, inbox = false }) {
  const pressed = ticket.id === board.selected;
  // A ticket can need you for its hand alone (T-1598), with no agent at all.
  const agent = ticket.agent || {};
  const { permission, dialog, trust, session } = agent;
  const entry = (permission || dialog || trust) ? store.entryFor(ticket, session) : undefined;
  const off = !live || answerBusy(entry);
  // While the connection is remade the card stands as it was, its buttons
  // off (T-2087); it says the terminal is gone once that is known.
  // A phone draws them off at an outage the chip has said, and leaves the words to it.
  const drawn = live || store.steady || (onPhone() && store.outSaid);
  const waitingHelpers = (ticket.helpers || []).filter((h) => h.state === "needs attention");
  const wakeOnly = ticket.crown_wake_notice && !ticket.hand && agent.state !== "needs attention" && !waitingHelpers.length;
  const send = (body) => store.sendInteraction({ ...body, ticket: ticket.id, session }, entry);
  const held = !!(dialog && agent.text_left);
  const question = answerable(dialog) && !held ? dialog.questions[0] : undefined;
  const closed = permission && (Date.now() >= permission.expires_at || permissionClosed(entry, cardKey(permission)));
  const tick = receiptTick(entry?.latest?.status);
  // A permission is approved on its card only when the card shows all of it
  // (T-1219): the command and at most its description. One with more fields
  // names how many and is answered on its ticket page, where each is drawn.
  const asked = permission ? requestFields(permission) : undefined;
  const whole = !!asked && asked.command !== undefined && asked.fields.every((f) => f.name === "description");
  const more = asked && !whole ? asked.fields.length : 0;
  const hasBody = !!(permission || trust || question || agent.permission_refusal || agent.pane_review || agent.dialog_omitted || held || waitingHelpers.length);
  const hasActions = !drawn
    ? !wakeOnly
    : !!(permission || trust || dialog?.kind === "plan" || (dialog && !question) || agent.dialog_omitted || agent.permission_omitted);
  const rich = inbox && (hasBody || hasActions || !!entry?.delivery);
  return html`<article class=${`need${rich ? " need-rich" : ""}`} data-acts-on=${JSON.stringify(["ticket", ticket.id])} data-tint=${tintOf(ticket)}>
    <button data-press="open" type="button" class="ticket need-open" data-id=${ticket.id} aria-pressed=${String(pressed)}
      onClick=${() => store.select(ticket.id)}>
      ${inbox && html`<${InboxMark} ticket=${ticket} board=${board} />`}
      <${Face} store=${store} ticket=${ticket} board=${board} column=${true} inbox=${inbox} showMeta=${!rich} sub=${inbox && hasBody} />
    </button>
    ${permission && html`<div class="need-body" data-acts-on=${actsOn("permission", ticket, permission)}>
      <p class="need-line">${!inbox && html`<${Icon} name="shield" size=${15} cls="attn-ink" />`}<span>${inbox ? `Permission · wants to use ${permission.tool}` : `Wants to use ${permission.tool}`}</span></p>
      ${whole
        ? html`<${RequestFields} permission=${permission} cls="need-code" />`
        : html`${asked.command !== undefined && html`<${CodeBox} key=${`${cardKey(permission)}:command`} cls="need-code" text=${asked.command} what="command" />`}
          <button data-press="more" type="button" class="need-more" onClick=${() => store.select(ticket.id)}><${Icon} name="file" size=${14} />
            <span>${asked.command !== undefined ? `${more} more ${more === 1 ? "field" : "fields"}` : `${more} ${more === 1 ? "field" : "fields"}`} · open the ticket to read ${more === 1 ? "it" : "them"}</span></button>`}
      <${SandboxNote} permission=${permission} cls="need-note" />
    </div>`}
    ${trust && html`<div class="need-body" data-acts-on=${actsOn("trust", ticket, trust)}>
      <p class="need-line">${!inbox && html`<${Icon} name="shield" size=${15} cls="attn-ink" />`}<span>Asks to trust this folder before it starts</span></p>
      ${trust.folder && html`<${CodeBox} key=${cardKey(trust)} cls="need-code" text=${trust.folder} what="folder" />`}
    </div>`}
    ${question && html`<div class="need-body" data-acts-on=${actsOn("dialog", ticket, dialog)}>
      <p class="need-question" dir="auto">${question.question}</p>
      <div class="options">${question.options.map((option, index) =>
        optionButton(entry, dialog, option, index, "need", off,
          () => send({ op: "dialog", ...forCard(dialog), response: { answer: "choice", index } })))}</div>
    </div>`}
    ${agent.permission_refusal && html`<p class="need-note">${store.canLoadTicketDetail && agent.permission_omitted
      ? "Open the ticket to review this request." : agent.permission_refusal}</p>`}
    ${held && html`<div class="need-body">
      ${dialog.kind === "questions" && html`<p class="need-question" dir="auto">${dialog.questions[0]?.question}</p>`}
      <p class="need-note">${TEXT_LEFT}</p>
    </div>`}
    ${agent.pane_review && html`<p class="need-note">Review in agy's pane.</p>`}
    ${agent.dialog_omitted && html`<div class="need-body"><p class="need-note">${store.canLoadTicketDetail
      ? "Open the ticket to review this dialog." : DIALOG_OMITTED}</p></div>`}
    ${waitingHelpers.map((h) => html`<${HelperNeed} key=${h.session} store=${store} ticket=${ticket} h=${h} live=${live} />`)}
    ${!drawn
      ? !wakeOnly && html`<p class="need-note"><${Icon} name="moon" size=${14} /><span>Answer this ${store.whenBack}.</span></p>`
      : permission
        ? html`<div class="need-actions" data-acts-on=${actsOn("permission", ticket, permission)}>
            <button data-press="deny" type="button" class="btn" disabled=${off || closed}
              onClick=${() => send({ op: "permission", ...forCard(permission), decision: "deny" })}>Deny</button>
            ${whole
              ? html`<button data-press="allow" type="button" class="btn btn-attn" disabled=${off || closed}
                  onClick=${() => send({ op: "permission", ...forCard(permission), decision: "allow" })}>Approve once</button>`
              : html`<button data-press="review" type="button" class="btn btn-attn need-review" onClick=${() => store.select(ticket.id)}>Review to approve</button>`}
          </div>`
        : trust
          ? html`<div class="need-actions" data-acts-on=${actsOn("trust", ticket, trust)}><${TrustAccept} trust=${trust} off=${off} send=${send} /></div>`
        : dialog?.kind === "plan" || (dialog && !question) || agent.dialog_omitted || agent.permission_omitted
          ? html`<div class="need-actions"><button data-press="review" type="button" class="btn btn-attn" onClick=${() => store.select(ticket.id)}>${held ? "Open ticket" : dialog?.kind === "plan" ? "Review plan" : dialog ? "Answer in the ticket" : "Open ticket"}</button></div>`
          : null}
    ${entry?.delivery && html`<p class="need-delivery" role="status">${tick && html`<${Tick} state=${tick} />`}<span>${entry.delivery}</span></p>`}
    ${rich && html`<${InboxMeta} store=${store} ticket=${ticket} board=${board} column=${true} cls="need-meta" />`}
  </article>`;
}

// An agent whose process ended unasked (T-1208): its conversation is kept,
// and Resume takes it up again from here. Start fresh begins a new one.
function StoppedCard({ store, ticket, board, live, inbox = false }) {
  const waiting = startWaiting(store.startOf(ticket));
  const out = loggedOut(ticket.agent);
  const status = store.toast?.inline === ticket.id ? store.toast.text : "";
  const session = ticket.agent?.session;
  return html`<article class=${`need stopped${inbox ? " need-rich" : ""}`} data-acts-on=${JSON.stringify(["stopped", ticket.id, session])} data-tint=${tintOf(ticket)}>
    <button data-press="open" type="button" class="ticket need-open" data-id=${ticket.id} aria-pressed=${String(ticket.id === board.selected)}
      onClick=${() => store.select(ticket.id)}>
      ${inbox && html`<${InboxMark} ticket=${ticket} board=${board} />`}
      <${Face} store=${store} ticket=${ticket} board=${board} column=${true} inbox=${inbox} showMeta=${!inbox} sub=${inbox} />
    </button>
    <div class="need-body"><p class="need-line stopped-message">
      <span aria-hidden=${!!status}>${stoppedWhen(board, ticket.agent)} · ${out ? "log in at your terminal first, then Resume" : "its conversation is kept"}</span>
      <span role="status" title=${status}>${status}</span>
    </p></div>
    <div class="need-actions">
      <button data-press="resume" type="button" class=${`btn${inbox || out ? "" : " btn-pri"} resume-agent`} disabled=${!live || !store.canResume || waiting}
        onClick=${() => store.resumeAgent(ticket.id, "", "", [], undefined, session)}><${Icon} name="play" size=${inbox ? 16 : 14} /><span>Resume</span></button>
      ${!inbox && html`<button data-press="fresh" type="button" class="btn fresh-agent" disabled=${!live || !store.canStart || waiting}
        onClick=${() => store.openStart(ticket.id)}>Start fresh</button>`}
    </div>
    ${inbox && html`<${InboxMeta} store=${store} ticket=${ticket} board=${board} column=${true} cls="need-meta" />`}
  </article>`;
}

function Group({ label, count, attn, children }) {
  return html`<section class="group">
    <h3 class="group-label">${attn && html`<span class="mark mark-attn pulse" aria-hidden="true"></span>`}<span>${label}</span><span class="group-count">${count}</span></h3>
    ${children}
  </section>`;
}

// A ticket the terminal refused, or whose delivery is unknown (T-1600): it
// stays in Waiting until dismissed, its words one press from being copied.
function Stuck({ store, item }) {
  const words = [item.title, item.description].filter(Boolean).join("\n\n");
  return html`<article class="ticket card stuck" data-id=${item.id} data-acts-on=${JSON.stringify(["sent", item.id])} data-status=${item.status}>
    <span class="ticket-meta"><span>${item.status === "unknown" ? "Unknown" : "Not created"}</span><span>${clock(item.at)} · → ${item.column}</span></span>
    <span class="ticket-title" dir="auto">${item.title}</span>
    <span class="field-note">${item.status === "unknown"
      ? "The terminal may have created it: check the board before you send it again."
      : item.message || "The terminal refused it."}</span>
    <span class="sent-actions">
      <button data-press="copy" type="button" class="btn btn-quiet stuck-copy" onClick=${async () => {
        store.say((await copyText(words)) ? "Copied" : "Could not copy");
        store.emit();
      }}>Copy text</button>
      <button data-press="dismiss" type="button" class="btn btn-quiet stuck-dismiss" onClick=${() => store.discardSent(item.id)}>Dismiss</button>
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

export function NowList({ store, board, live, phone }) {
  const { needs, stopped, working, idle, created } = board.sections();
  const empty = !needs.length && !stopped.length && !working.length && !idle.length && !created.length;
  const sentence = phone && needsSentence(needs.length, board);
  const card = (t) => html`<${Card} key=${t.id} store=${store} ticket=${t} board=${board} column=${true} inbox=${phone} />`;
  const need = (t) => html`<${NeedCard} key=${t.id} store=${store} ticket=${t} board=${board} live=${live} inbox=${phone} />`;
  const stop = (t) => html`<${StoppedCard} key=${t.id} store=${store} ticket=${t} board=${board} live=${live} inbox=${phone} />`;
  const group = (label, tickets, draw, cls = "cards", attn = undefined) => tickets.length > 0 &&
    html`<${Group} label=${label} count=${tickets.length} attn=${attn}><div class=${cls}>${tickets.map(draw)}</div></${Group}>`;
  const ended = group("Stopped", stopped, stop, "needs");
  const busy = group("Working", working, card);
  return html`
    ${sentence && html`<h2 class="inbox-sentence">${sentence}</h2>`}
    ${phone && needs.length > 0 && html`<div class="needs inbox-brief">${needs.map(need)}</div>`}
    <${Waiting} store=${store} />
    ${!phone && group("Needs you", needs, need, "needs", true)}
    ${phone ? [busy, ended] : [ended, busy]}
    ${group("Idle", idle, card)}
    ${group("Recently created", created, card)}
    ${empty && !(phone && board.omitted) && (!board.search && !board.tickets.length
      ? html`<${NoTickets} store=${store} />`
      : html`<p class="empty">${board.search ? "No tickets match your search." : "Nothing in the last hour. Open Board to see every ticket."}</p>`)}
    ${phone && board.omitted > 0 && html`<p class="empty" id="omitted">${omittedWords(board.omitted)}</p>`}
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

// Phone: one column at a time, in a finger-following horizontal track (T-2139).
// Tablet: columns stacked. Desktop: side by side, and there a card drags to
// another column or to another place in its own (T-530). Everywhere, the line
// on the ticket's page moves it.
export function BoardList({ store, board, bp, motion }) {
  const [drop, setDrop] = useState(null);
  const drags = bp === "desktop" && store.canEdit("move");
  // A phone's Board card is its Inbox card, column and all (T-2130).
  const phone = bp === "phone";
  const tickets = board.visible();
  const columns = board.columns;
  const activeIdx = Math.max(0, columns.indexOf(board.column));
  if (!tickets.length && board.search) return html`<p class="empty">No tickets match your search.</p>`;
  if (!board.tickets.length && !store.sent.waiting(store.active?.pin.board).length)
    return html`<${NoTickets} store=${store} />`;
  const list = columns.map((column, idx) => {
    const active = !phone || idx === activeIdx;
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
    return html`<section class=${`column${here ? " drop-target" : ""}`} key=${column} aria-label=${column}
      aria-hidden=${phone ? String(!active) : undefined} inert=${(phone && !active) || undefined} ...${over}>
      <h3 class="column-label" title=${about || undefined}><span>${column}</span><span class="group-count">${group.length}</span></h3>
      ${bp === "phone" && about && html`<p class="column-note" dir="auto">${about}</p>`}
      <div class=${`cards${here && here.before === null ? " drop-end" : ""}`}>
        ${ghosts.map((item) => html`<${Ghost} key=${item.id} store=${store} item=${item} />`)}
        ${group.map((t) => html`<${Card} key=${t.id} store=${store} ticket=${t} board=${board} drag=${drag} onBoard=${true} column=${phone} inbox=${phone} />`)}
      </div>
      ${store.filesHere && !board.closedColumns.includes(column) && html`<button data-press=${"add:" + column} type="button" class="add-to-column" data-column=${column}
        onClick=${() => store.openComposer(column)}><${Icon} name="plus" size=${16} /><span>${bp === "phone" ? `New ticket in ${column}` : `Add to ${column}`}</span></button>`}
    </section>`;
  });
  return html`${phone
    ? html`<div class="column-viewport"><div class="stack single column-track" ref=${motion?.trackRef} style=${{ "--col": activeIdx }}>${list}</div></div>`
    : html`<div class=${bp === "desktop" ? "kanban" : "stack"}>${list}</div>`}${board.omitted > 0 && html`<p class="empty" id="omitted">${omittedWords(board.omitted)}</p>`}`;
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

function SentItem({ store, board, item, phone }) {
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
  return html`<article class="sent-item" data-status=${item.status} data-picked=${item.picked?.by} data-id=${item.id} data-acts-on=${JSON.stringify(["sent", item.id])}
    data-where=${landed ? (where.archived ? "archived" : where.ticket ? "board" : "gone") : undefined}
    aria-label=${`${item.title}, ${item.picked ? "picked up" : said}`}>
    ${where.archived
      ? html`<div class="ticket card card-archived" data-id=${where.ticket.id}>${phone && html`<${InboxMark} ticket=${where.ticket} board=${board} />`}<${Face} store=${store} ticket=${where.ticket} board=${board} archived=${true} inbox=${phone} /></div>`
      : where.ticket
        ? html`<${Card} store=${store} ticket=${where.ticket} board=${board} column=${true} inbox=${phone} />`
        : html`<div class="sent-bubble">${bubble}</div>`}
    ${waiting && html`<div class="sent-waiting" role="group" aria-label=${said}>
      <p>${item.status === "local"
        ? store.link === "nonet"
          ? "In this browser. It goes out when you’re back online."
          : "In this browser. It goes out when the relay answers."
        : store.noSignal ? "Sealed at the relay." : "Sealed at the relay. It lands when your terminal is back."}</p>
      <div class="sent-actions">
        <button data-press="unsend" type="button" class="btn btn-quiet" onClick=${() => store.unsendSent(item.id)}>Unsend</button>
        <button data-press="edit" type="button" class="btn btn-quiet" onClick=${() => store.editSent(item.id)}>Edit</button>
      </div>
    </div>`}
    ${landed && sys(`Landed as ${item.key} in ${item.column} · ${clock(item.at)}${where.ticket ? "" : " · no longer on the board"}`)}
    ${item.picked && html`<p class="sent-sys sent-picked"><${Tick} state="picked" /><span>${pickedLine(item)}</span></p>`}
    ${(item.status === "unknown" || item.status === "rejected") && html`<div class="sent-problem" role="group" aria-label=${said}>
      <p>${item.status === "unknown"
        ? "Delivery unknown. The terminal may have created it: check the board before you send it again."
        : `Not created: ${item.message || "the terminal refused it."}`}</p>
      <div class="sent-actions">
        <button data-press="discard" type="button" class="btn btn-quiet" onClick=${() => store.discardSent(item.id)}>Discard</button>
        <button data-press="edit" type="button" class="btn" onClick=${() => store.editSent(item.id)}>Edit and send again</button>
      </div>
    </div>`}
  </article>`;
}

// Find (T-1208, T-2120): the tickets the words match, or the last few touched
// while there are none. On a phone, "Sent from this phone" lives right under
// it with Unsend and Edit; tablets keep Sent's own entry button.
export function FindList({ store, board, phone = false }) {
  const query = board.search.trim();
  const hits = board.found();
  if (!phone) {
    const unsettled = store.unsettledCount ?? (store.sent?.unsettled?.(store.active?.pin.board) || 0);
    return html`
      ${hits.length > 0 && html`<${Group} label=${query ? "Tickets" : "Recent"} count=${hits.length}>
        <div class="cards">${hits.map((t) => html`<${Card} key=${t.id} store=${store} ticket=${t} board=${board} column=${true} />`)}</div>
      </${Group}>`}
      ${query && !hits.length && html`<p class="empty">No tickets match your search.</p>`}
      <button id="find-sent" type="button" class="btn btn-quiet find-sent" onClick=${() => store.setMode("sent")}>
        <${Icon} name="send" size=${16} /><span>Sent</span>${unsettled > 0 && html`<span class="badge badge-quiet" aria-label=${`${unsettled} not landed yet`}>${unsettled}</span>`}</button>
    `;
  }
  const sentCount = store.sentCount ?? (store.sent?.forBoard?.(store.active?.pin.board)?.length || 0);
  return html`
    ${hits.length > 0 && html`<${Group} label=${query ? "Tickets" : "Recent"} count=${hits.length}>
      <div class="cards">${hits.map((t) => html`<${Card} key=${t.id} store=${store} ticket=${t} board=${board} column=${true} inbox=${true} />`)}</div>
    </${Group}>`}
    ${query && !hits.length && html`<p class="empty">No tickets match your search.</p>`}
    <section id="find-sent" class="group find-sent-section" aria-labelledby="find-sent-heading">
      <h3 id="find-sent-heading" class="group-label"><span>Sent from this phone</span>${sentCount > 0 && html`<span class="group-count">${sentCount}</span>`}</h3>
      <${SentList} store=${store} board=${board} phone=${true} />
    </section>
  `;
}

// A session may have ended and its ticket may no longer be on the board.
function SentLetter({ store, item }) {
  const ticket = store.board?.tickets.find(t => t.id === item.ticket);
  const gone = !sessionAgent(ticket, item.session);
  return html`<section class="bubble-row" data-acts-on=${JSON.stringify(["sent-letter", item.id, item.status])}>
    <div class="bubble">
      <p class="bubble-meta">${item.key || item.ticket} · ${item.helper || item.provider || "Agent"}${gone ? " (gone)" : ""}</p>
      <pre dir="auto">${item.text}</pre>
      <p class="bubble-meta">${letterWords(item)}</p>
    </div>
    <div class="bubble-actions">
      <button type="button" class="btn btn-quiet" onClick=${async () => {
        store.say((await copyText(item.text)) ? "Copied" : "Could not copy");
        store.emit();
      }}>Copy words</button>
      ${!trackingLetter(item) && html`<button type="button" class="btn btn-quiet" onClick=${() => store.retractPrompt(item.id)}>
        ${waitingLetter(item) ? "Take back" : "Discard"}</button>`}
    </div>
  </section>`;
}

// Oldest first, the newest by the bar on wide screens; newest first under
// Find on phones (T-2120).
export function SentList({ store, board, phone = false }) {
  const letters = store.promptMail?.forBoard?.(store.active?.pin.board) || [];
  const items = [...store.sent.forBoard(store.active?.pin.board), ...letters].sort((a, b) => a.at - b.at);
  if (phone) items.reverse();
  if (!items.length)
    return phone
      ? html`<p class="sent-empty-phone">Nothing sent yet. Tickets you file here land on your board quietly.</p>`
      : html`<div class="sent-empty">
          <${Shin} size="medium" scale=${4} />
          <h3>Nothing sent yet</h3>
          <p>Tickets you write here land on your board, quietly: no agent starts until you start one at your terminal.</p>
        </div>`;
  let day;
  return html`<div class="sent-feed">
    ${items.map((item) => {
      const label = dayOf(item.at);
      const heading = !phone && label !== day && html`<h3 class="sent-day" key=${`day-${label}`}>${label}</h3>`;
      day = label;
      if (store.promptMail.get(item.id) === item) return [heading, html`<${SentLetter} key=${item.id} store=${store} item=${item} />`];
      return [heading, html`<${SentItem} key=${item.id} store=${store} board=${board} item=${item} phone=${phone} />`];
    })}
  </div>`;
}

function syncColumnFade(node) {
  if (!node) return;
  const left = node.scrollLeft > 2;
  const right = node.scrollWidth - node.clientWidth - node.scrollLeft > 2;
  const next = left && right ? "both" : left ? "left" : right ? "right" : "";
  if (next) node.dataset.fade = next;
  else delete node.dataset.fade;
}

function measureColumnTabs(strip) {
  if (!strip) return [];
  return [...strip.querySelectorAll(".column-tab")].map((el) => ({
    x: el.offsetLeft,
    y: el.offsetTop,
    w: el.offsetWidth,
    h: el.offsetHeight,
    el,
  }));
}

function applyColumnMarker(strip, rects, p, scrollMode = "none") {
  if (!strip || !rects.length) return;
  const m = mixTrackMark(rects, p);
  if (!m) return;
  strip.style.setProperty("--mark-x", `${m.x.toFixed(2)}px`);
  strip.style.setProperty("--mark-y", `${m.y.toFixed(2)}px`);
  strip.style.setProperty("--mark-w", `${m.w.toFixed(2)}px`);
  strip.style.setProperty("--mark-h", `${m.h.toFixed(2)}px`);
  rects.forEach((r, i) => {
    if (i === m.lit) r.el.dataset.lit = "true";
    else delete r.el.dataset.lit;
  });
  if (scrollMode !== "none") {
    const pad = 16;
    const maxScroll = Math.max(0, strip.scrollWidth - strip.clientWidth);
    let want = strip.scrollLeft;
    if (m.x - pad < want) want = Math.max(0, m.x - pad);
    else if (m.x + m.w + pad > want + strip.clientWidth) want = Math.min(maxScroll, m.x + m.w + pad - strip.clientWidth);
    if (Math.abs(want - strip.scrollLeft) > 0.5) {
      if (scrollMode === "smooth" && typeof strip.scrollTo === "function") strip.scrollTo({ left: want, behavior: "smooth" });
      else strip.scrollLeft = want;
    }
    syncColumnFade(strip);
  }
}

const COL_SLIDE_MS = 340;

export function useBoardColumnMotion(store, board, active, listRef) {
  const stripRef = useRef(null);
  const trackRef = useRef(null);
  const stateRef = useRef({
    timer: 0,
    wasActive: false,
    wasBoardId: undefined,
    wasCol: undefined,
    wasIdx: 0,
    lastScroll: 0,
    pendingDrag: null,
  });

  const reset = () => {
    const st = stateRef.current;
    clearTimeout(st.timer);
    st.timer = 0;
    const track = trackRef.current;
    if (track) {
      delete track.dataset.sliding;
      track.style.removeProperty("--col-drag");
      track.style.removeProperty("--col-scroll");
      track.style.removeProperty("--leave-scroll");
      for (const col of track.children) {
        delete col.dataset.origin;
        delete col.dataset.leaving;
      }
    }
    const strip = stripRef.current;
    if (strip) {
      delete strip.dataset.sliding;
      for (const btn of strip.querySelectorAll(".column-tab[data-lit]")) delete btn.dataset.lit;
    }
  };

  useLayoutEffect(() => {
    const host = listRef.current;
    if (!active || !host || !board) {
      reset();
      return;
    }
    const settleAfter = (ms = COL_SLIDE_MS) => {
      const st = stateRef.current;
      clearTimeout(st.timer);
      st.timer = setTimeout(() => {
        st.timer = 0;
        reset();
      }, ms);
    };
    const onEnd = (event) => {
      const track = trackRef.current;
      const strip = stripRef.current;
      const mark = strip?.querySelector(".column-mark");
      if (event.propertyName !== "transform") return;
      if (event.target !== track && event.target !== mark) return;
      if (track?.dataset.sliding === "drag" || strip?.dataset.sliding === "drag") return;
      reset();
    };
    host.addEventListener("transitionend", onEnd);
    const cleanup = swipeTrack(host, {
      getIndex: () => Math.max(0, board.columns.indexOf(board.column)),
      getCount: () => board.columns.length,
      exclude: ".column-tabs",
      onDragStart: (idx) => {
        const st = stateRef.current;
        clearTimeout(st.timer);
        st.timer = 0;
        st.pendingDrag = null;
        const scroll = host.scrollTop || 0;
        const track = trackRef.current;
        if (track) {
          for (const col of track.children) {
            delete col.dataset.origin;
            delete col.dataset.leaving;
          }
          if (track.children[idx]) track.children[idx].dataset.origin = "true";
          track.dataset.sliding = "drag";
          track.style.setProperty("--col", String(idx));
          track.style.setProperty("--col-drag", "0px");
          track.style.setProperty("--col-scroll", `${scroll}px`);
          track.style.removeProperty("--leave-scroll");
        }
        const strip = stripRef.current;
        if (strip) {
          strip.dataset.sliding = "drag";
          applyColumnMarker(strip, measureColumnTabs(strip), idx, "none");
        }
      },
      onDrag: ({ offset, p }) => {
        trackRef.current?.style.setProperty("--col-drag", `${offset.toFixed(2)}px`);
        const strip = stripRef.current;
        if (strip) applyColumnMarker(strip, measureColumnTabs(strip), p, "instant");
      },
      onCommit: ({ from, to, offset, width }) => {
        stateRef.current.pendingDrag = { from, to, offset, width, scroll: host.scrollTop || 0 };
      },
      onSnap: (atOrigin, { index }) => {
        if (atOrigin) {
          reset();
          return;
        }
        const track = trackRef.current;
        if (track) {
          track.dataset.sliding = "snap";
          track.style.setProperty("--col-drag", "0px");
        }
        const strip = stripRef.current;
        if (strip) {
          strip.dataset.sliding = "move";
          applyColumnMarker(strip, measureColumnTabs(strip), index, "smooth");
        }
        settleAfter(COL_SLIDE_MS);
      },
      onCancel: reset,
      onStep: (_step, nextIdx) => {
        const before = board.column;
        const nextCol = board.columns[nextIdx];
        if (nextCol !== undefined) store.setColumn(nextCol);
        if (board.column === before) {
          stateRef.current.pendingDrag = null;
          reset();
        }
      },
    });
    return () => {
      host.removeEventListener("transitionend", onEnd);
      cleanup();
      reset();
    };
  }, [store, board, active, listRef]);

  const activeBoardId = store.active?.pin.board;
  const colsKey = board ? board.columns.join("\n") : "";
  useLayoutEffect(() => {
    const st = stateRef.current;
    const strip = stripRef.current;
    const track = trackRef.current;
    const host = listRef.current;
    if (!active || !board) {
      st.wasActive = false;
      st.wasBoardId = activeBoardId;
      st.wasCol = board?.column;
      st.wasIdx = board ? Math.max(0, board.columns.indexOf(board.column)) : 0;
      st.pendingDrag = null;
      reset();
      return;
    }
    const idx = Math.max(0, board.columns.indexOf(board.column));
    const reduced = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
    const freshMount = !st.wasActive || st.wasBoardId !== activeBoardId;
    const prevCol = st.wasCol;
    const prevIdx = st.wasIdx;
    const dragCommit = st.pendingDrag;
    st.pendingDrag = null;
    st.wasActive = true;
    st.wasBoardId = activeBoardId;
    st.wasCol = board.column;
    st.wasIdx = idx;

    const snapStripIntoView = () => {
      const tab = strip?.querySelector('[aria-pressed="true"]');
      if (strip && tab) {
        const left = tab.getBoundingClientRect().left - strip.getBoundingClientRect().left + strip.scrollLeft;
        const pad = 16;
        if (left - pad < strip.scrollLeft) strip.scrollLeft = Math.max(0, left - pad);
        else if (left + tab.offsetWidth + pad > strip.scrollLeft + strip.clientWidth)
          strip.scrollLeft = left + tab.offsetWidth + pad - strip.clientWidth;
      }
      syncColumnFade(strip);
    };

    if (freshMount || reduced || prevCol === board.column) {
      if (freshMount || reduced) {
        st.lastScroll = host?.scrollTop || 0;
        reset();
      }
      track?.style.setProperty("--col", String(idx));
      snapStripIntoView();
      return;
    }

    const fromIdx = prevIdx >= 0 && prevIdx < board.columns.length ? prevIdx : idx;
    const leaveScroll = dragCommit ? dragCommit.scroll : st.lastScroll;
    st.lastScroll = 0;
    if (host) host.scrollTop = 0;
    const width = dragCommit?.width || host?.getBoundingClientRect?.().width || host?.clientWidth || 0;
    const rects = measureColumnTabs(strip);

    clearTimeout(st.timer);
    if (track && width > 0) {
      for (const col of track.children) {
        delete col.dataset.origin;
        delete col.dataset.leaving;
      }
      if (fromIdx !== idx && track.children[fromIdx]) {
        track.children[fromIdx].dataset.leaving = "true";
        track.style.setProperty("--leave-scroll", `${leaveScroll}px`);
      } else {
        track.style.removeProperty("--leave-scroll");
      }
      track.style.removeProperty("--col-scroll");
      const startDrag = dragCommit ? (idx - fromIdx) * width + dragCommit.offset : (idx - fromIdx) * width;
      track.dataset.sliding = "drag";
      track.style.setProperty("--col", String(idx));
      track.style.setProperty("--col-drag", `${startDrag.toFixed(2)}px`);
    } else if (track) {
      track.style.setProperty("--col", String(idx));
    }

    if (strip && rects.length) {
      const p0 = dragCommit && width > 0 ? Math.max(0, Math.min(rects.length - 1, fromIdx - dragCommit.offset / width)) : fromIdx;
      strip.dataset.sliding = "drag";
      applyColumnMarker(strip, rects, p0, "none");
    }

    void track?.offsetWidth;
    void strip?.offsetWidth;

    if (track && width > 0) {
      track.dataset.sliding = "move";
      track.style.setProperty("--col-drag", "0px");
    }
    if (strip && rects.length) {
      strip.dataset.sliding = "move";
      applyColumnMarker(strip, rects, idx, "smooth");
    } else {
      snapStripIntoView();
    }

    st.timer = setTimeout(() => {
      st.timer = 0;
      reset();
    }, COL_SLIDE_MS);
  }, [active, activeBoardId, board?.column, colsKey]);

  return {
    stripRef,
    trackRef,
    onListScroll: (scrollTop) => {
      if (active && trackRef.current?.dataset.sliding !== "move") stateRef.current.lastScroll = scrollTop;
    },
  };
}

export function ColumnTabs({ store, board, motion }) {
  // A swipe can bring a column whose tab is out of sight: keep it in view.
  const ownStrip = useRef();
  const strip = motion?.stripRef || ownStrip;
  useLayoutEffect(() => {
    const node = strip.current;
    if (!motion) {
      const tab = node?.querySelector('[aria-pressed="true"]');
      if (tab) {
        const left = tab.getBoundingClientRect().left - node.getBoundingClientRect().left + node.scrollLeft;
        const pad = 16;
        if (left - pad < node.scrollLeft) node.scrollLeft = left - pad;
        else if (left + tab.offsetWidth + pad > node.scrollLeft + node.clientWidth)
          node.scrollLeft = left + tab.offsetWidth + pad - node.clientWidth;
      }
    }
    syncColumnFade(node);
    if (!node || typeof ResizeObserver !== "function") return;
    const watch = new ResizeObserver(() => syncColumnFade(node));
    watch.observe(node);
    return () => watch.disconnect();
  }, [board.column, board.columns.join("\n"), !!motion]);
  const shown = board.visible();
  return html`<div class="column-tabs" role="group" aria-label="Column" ref=${strip} onScroll=${(e) => syncColumnFade(e.currentTarget)}>
    <span class="column-mark" aria-hidden="true"></span>
    ${board.columns.map((column) => {
      const count = shown.filter((t) => t.column === column).length;
      return html`<button data-press=${"column:" + column} type="button" class="column-tab" data-column=${column} aria-pressed=${String(column === board.column)}
        title=${board.columnDescriptions[column] || undefined}
        onClick=${() => store.setColumn(column)}><span>${column}</span><span class="group-count">${count}</span></button>`;
    })}</div>`;
}
