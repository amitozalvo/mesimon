// Drafts, receipts and reading positions never cross board/ticket/session keys.
import { promptMarkers } from "./pictures.js";
import { replacedWords } from "./queue.js";
import { unconfirmed } from "./letters.js";

export const LATE_STATUS_MS = 10_000;
export const LATE_STATUS_LIMIT = 30;

// A dialog's or a permission's answer keeps its own receipt beside the
// prompt's (T-568): a prompt queued for the turn's end is not input on its
// way, and the answer buttons wait only on an answer, or on a prompt that
// is going into the pane.
const answerOps = ["dialog", "permission"];
const slotOf = (op) => (answerOps.includes(op) ? "answer" : "receipt");
export const answerBusy = (entry) =>
  !!entry?.answer?.waiting ||
  (!!entry?.receipt?.waiting && entry.receipt.status === "awaiting_delivery");

// The card a press or a receipt belongs to (T-2106): the host's own digest of
// what it shows, or the request alone from a host that sends none. A Codex
// server counts its requests from the start, so two seats, and one seat after
// a wake, stand at the same `9`. An entry is one session's already.
export const cardKey = (card) => card?.shown ?? card?.request;
// What an answer names its card by.
export const forCard = (card) => ({ request: card.request, ...(card.shown && { shown: card.shown }) });

// An omitted detail or a cached board says nothing about a replacement.
// Trust uses the dialog wire. Permissions close independently, for both choices.
function observeRequests(entry, agent) {
  if (!entry) return;
  const dialog = cardKey(agent?.dialog ?? agent?.trust);
  const permission = cardKey(agent?.permission);
  if (dialog && entry.dialogAnswers && entry.dialogAnswers.card !== dialog) entry.dialogAnswers = undefined;
  if (permission && entry.permissionAnswers && entry.permissionAnswers.card !== permission) entry.permissionAnswers = undefined;
}

export const permissionClosed = (entry, card) =>
  !!card && entry?.permissionAnswers?.card === card && entry.permissionAnswers.confirmed.size > 0;

// Compare the same normalized response that will go on the wire. Remember
// each choice, so a different answer never reopens a confirmed one.
export function nextAnswer(entry, body) {
  const { op, decision, response } = body;
  const card = cardKey(body);
  if (!card) return;
  const slot = op === "permission" ? "permissionAnswers" : "dialogAnswers";
  const choice = decision ?? JSON.stringify(response);
  const answers = entry[slot]?.card === card ? entry[slot] :
    { card, confirmed: new Set(), recent: new Map() };
  if (op === "permission" && permissionClosed(entry, card)) return;
  const now = Date.now();
  for (const [key, stamp] of answers.recent)
    if (stamp.until <= now) answers.recent.delete(key);
  if (answers.confirmed.has(choice) || answers.recent.has(choice)) return;
  return receipt => {
    entry[slot] = answers;
    answers.recent.set(choice, { incarnation: receipt.incarnation, until: now + 500 });
    receipt.answers = answers;
    receipt.choice = choice;
  };
}

// A receipt's ticks: a clock while it is on its way, one when it went in and
// nothing confirmed it, two when the far side said it arrived. A dialog's
// keys are `input_sent` until the agent's own hook says `answered` (T-567).
export const receiptTick = (status) =>
  status === "awaiting_delivery"
    ? "clock"
    : ["queued", "input_sent"].includes(status)
      ? "one"
      : ["submitted", "decision_sent", "answered"].includes(status)
        ? "two"
        : null;

// Why the host could not answer a dialog, in words (T-567). A word this page
// does not know is shown as it came.
const reasonWords = {
  label_not_found: "the option is not on the screen",
  label_wrapped: "the option does not read as one row on the screen",
  shape_unrecognised: "the screen does not show this question",
  deadline: "it took too long",
  state_changed: "the agent moved on",
  pane_unreachable: "the agent's terminal did not take it",
  // A batch or a several-choice question (T-571).
  tick_not_taken: "an option did not take its tick",
  answer_differs: "the terminal's answers differ from yours, so it was not submitted",
  "cursor moved": "the selection already moved",
};
export const reasonText = (reason) =>
  String(reason)
    .split("; ")
    .map((word) => reasonWords[word] || word.replaceAll("_", " "))
    .join("; ");

// A prompt this page sent that the conversation does not hold yet (T-626):
// drawn as a ghost under the last row until its own transcript row lands.
// Queued words are the queued row's; a refused or lost prompt is the delivery line's.
const GHOSTLY = ["awaiting_delivery", "submitted", "input_sent"];
// A Send now of this page's own queued words is a second receipt for one
// delivery (T-2143): until the host takes it, the first alone is drawn.
const seconds = (r) => !!r?.original && !r.accepted;
export const ghostly = (r) => !!r && !r.taken && !r.dropped && !seconds(r) && ["prompt", "send_now"].includes(r.op) && GHOSTLY.includes(r.status);
export const sentPrompt = (entry) => {
  const r = entry?.receipt;
  return ghostly(r) ? r : undefined;
};
export const ghostOf = (entry) => {
  const r = sentPrompt(entry);
  return r && !r.landed ? r : undefined;
};
// A message, not an answer or a take back: it has a bubble of its own.
const isMessage = (r) => r.op === "prompt" || r.op === "send_now";
// Sent when the connection dropped, and not yet asked after (T-2143): nobody
// can say whether it arrived, so its bubble says that until the host does.
export const isLost = (r) => !!r?.lost && !!r.unresolved && !r.landed;
// The messages whose line says they did not go, or may not have.
export const strandedOf = (entry) => [
  ...(entry?.failed || []),
  ...[...(entry?.ghosts || []), entry?.receipt].filter(r => r && isLost(r) && ghostly(r)),
];
// The bubble says it, so no other line does.
export const saidByBubble = (r) => !!r && (!!r.failed || isLost(r));
// Every prompt this page sent that the conversation does not hold yet,
// oldest first (T-1476): one sent while an earlier one still waits keeps
// that one's ghost, so two quick sends read as two.
export const awaitingRows = (entry) => [...(entry?.ghosts || []), entry?.receipt].filter(
  r => r && !r.landed && (ghostly(r) || (r.status === "queued" && r.op === "prompt" && !r.taken)),
);
// Queued words have their own row until submitted.
export const ghostsOf = (entry) => awaitingRows(entry).filter(r => r.status !== "queued");

// Receipt comparison only (T-1965). Before the agent sees a prompt, core's
// sanitize_prompt omits controls except LF and the format characters in
// text::is_format_hazard, then trims. Spaces and internal breaks still count.
const absentFromPrompt = /(?!\n)\p{Cc}|[\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufe00-\ufe0f\ufeff\u20e3]/gu;

export const asPrompt = (text) => text.replace(absentFromPrompt, "").trim();

// A live composer send still owns the backing draft until its first edit.
// Loss restores it immediately. A route change or a landed row alone doesn't.
export function maskedBy(entry) {
  const r = entry?.inheritedFrom || entry?.receipt;
  if (entry?.uploadingPrompt) return entry.uploadingPrompt;
  if (entry?.held && !entry.held.edited) return entry.held;
  if (r?.composer && !r.accepted && r.waiting && r.status === "awaiting_delivery" && !r.restored &&
      (entry.inheritedFrom || !r.edited)) return r;
}

export function editPrompt(entry) {
  const masked = maskedBy(entry);
  if (entry.inheritedFrom) {
    if (masked) {
      entry.pictures = [];
      entry.review = false;
    }
    entry.inheritedFrom = undefined;
  } else if (entry.receipt?.composer && entry.receipt.unresolved) {
    entry.receipt.edited = true;
    entry.receipt.restored = false;
  }
  if (masked) entry.draft = "";
  // Another draft begun behind a Send that waits for the board (T-2087).
  if (entry.held) entry.held.edited = true;
  return !!masked;
}

// Keep numbers reserved while the prompt is outstanding. Its attachments
// alone neither belong to the next draft nor count against its file limit.
function sentOnly(entry, receipt) {
  const sent = new Set();
  const mark = (text, add) => promptMarkers(text, entry.pictures, (_, p) => {
    if (add) sent.add(p);
    else sent.delete(p);
    return "";
  });
  mark(receipt.text, true);
  if (!maskedBy(entry)) mark(entry.draft, false);
  if (entry.returned) mark(entry.returned.text, false);
  return sent;
}

export function draftPictures(entry) {
  if (!entry?.pictures.length) return [];
  if (maskedBy(entry) && !entry.sending) return [];
  const r = entry.receipt;
  if (!r?.composer || r.accepted || !r.unresolved || entry.sending) return entry.pictures;
  const held = sentOnly(entry, r);
  return entry.pictures.filter(p => !held.has(p));
}

// The pictures an entry held go with the words that named them (T-853):
// once those are taken, or dropped, the thumbnails are let go.
export function dropPictures(entry) {
  for (const p of entry?.pictures || []) p.thumb?.close?.();
  if (entry) entry.pictures = [];
}

const sessionKey = (board, ticketId, session) => JSON.stringify([board, ticketId, session || null]);

export class Sessions {
  constructor() {
    // Told the operation of a delivery that is over, so that sending its
    // words again is a new one.
    this.onRetire = () => {};
    this.order = 0;
    this.entries = new Map();
    this.targets = new Map();
  }
  // A live replacement counts even when its card is off screen. Don't
  // create draft entries for unseen tickets or change the active session.
  observe(board, ticket) {
    if (!ticket) return;
    const agent = ticket.agent;
    if (agent?.dialog || agent?.trust || agent?.permission)
      observeRequests(this.entries.get(sessionKey(board, ticket.id, agent.session)), agent);
    for (const h of ticket.helpers || [])
      if (h?.dialog || h?.trust || h?.permission)
        observeRequests(this.entries.get(sessionKey(board, ticket.id, h.session)), h);
  }
  get(board, ticket, session = ticket?.agent?.session, { helper = false } = {}) {
    if (!ticket) return undefined;
    const target = JSON.stringify([board, ticket.id]);
    const key = sessionKey(board, ticket.id, session);
    const was = helper ? undefined : this.entries.get(this.targets.get(target));
    if (!this.entries.has(key)) {
      // Helper entries never inherit from another UUID, same slot included
      // (T-2108, Rev 3 §4.1); `targets` inheritance is the main agent's alone.
      const last = was;
      const previous = last?.draft && last.draft === last.pinnedDraft ? undefined : last;
      const mask = maskedBy(previous);
      this.entries.set(key, {
        inheritedFrom: mask?.composer ? mask : undefined,
        key,
        board,
        ticket: ticket.id,
        session,
        helper,
        draft: previous?.draft || "",
        review: !!previous?.draft,
        delivery: "",
        mode: "steer",
        returned: undefined,
        // Messages that did not go, or that nobody can account for (T-2143).
        failed: [],
        // Pictures picked for the words (T-853), named `[Image #N]` in the
        // draft as a note's are; `reading` while one is decoded, `sending`
        // the words of the piece going up, `error` a picture refused.
        pictures: previous?.draft ? [...(mask ? previous.pictures : draftPictures(previous))] : [],
        reading: 0,
        sending: "",
        error: "",
        // The prompt's receipt, the answer's, and whichever was sent last:
        // the delivery line and its ticks are that one's.
        receipt: undefined,
        answer: undefined,
        latest: undefined,
        output: "",
        displayed: "",
        cols: undefined,
        receivedAt: undefined,
        scroll: 0,
        following: true,
        unread: false,
        // The conversation (T-626): the pages held, whether the page before
        // is on its way, and the reader's place in it.
        chat: undefined,
        chatOlder: false,
        chatWantsOlder: false,
        chatError: "",
        chatScroll: 0,
        chatFollowing: true,
        chatUnread: false,
        // A tail written past a reader scrolled up, held beside what they
        // read until they go to the end (T-1599).
        chatPendingTail: undefined,
        // The rows the reader had in view, and where (T-1599).
        chatPlace: undefined,
      });
    }
    const entry = this.entries.get(key);
    if (!helper) {
      // The ticket's next agent shows what the last one never got, so it is
      // not lost with the seat; only its own session may be sent it again.
      if (was && was !== entry) entry.failed.push(...was.failed.splice(0));
      this.targets.set(target, key);
    }
    return entry;
  }
  // The entry the ticket's page shows for these words: a main agent's
  // successor holds what its predecessor was sent (T-2143).
  homeOf(entry) {
    return (!entry.helper && this.entries.get(this.targets.get(JSON.stringify([entry.board, entry.ticket])))) || entry;
  }
  // A message that did not go (`rejected`), or that nobody can account for
  // (`unknown`), keeps its bubble where it stood (T-2143).
  fail(entry, message, status, why = "") {
    if (message.dropped) return this.letGo(message.pictures?.splice(0) || []);
    const home = this.homeOf(entry);
    const chat = home.chatPendingTail || home.chat;
    // What was sent before it and is still on its way stays above it.
    Object.assign(message, { failed: true, failedAt: ++this.order, status, why, session: message.session || entry.session, pictures: message.pictures || [],
      behind: ghostsOf(entry).filter(r => r !== message),
      stood: { conversation: chat?.conversation, after: chat?.end } });
    if (!home.failed.includes(message)) home.failed.push(message);
  }
  unfail(message) {
    for (const entry of this.entries.values())
      if (entry.failed.includes(message)) entry.failed = entry.failed.filter(m => m !== message);
    message.failed = false;
  }
  // Thumbnails nobody holds any more. A copy carried to the next agent
  // shares them.
  letGo(pictures) {
    const held = new Set([...this.entries.values()].flatMap(e =>
      [e, e.receipt, ...(e.ghosts || []), ...e.failed].flatMap(h => h?.pictures || [])));
    for (const p of pictures) if (!held.has(p)) p.thumb?.close?.();
  }
  // A sent message leaves the box, pictures and all, for its bubble.
  strand(entry, receipt) {
    if (receipt.stranded || receipt.accepted) return;
    receipt.stranded = true;
    if (!receipt.edited && entry.draft === receipt.text) entry.draft = "";
    if (!entry.pictures.length) return;
    const sent = sentOnly(entry, receipt);
    entry.pictures = entry.pictures.filter(p => !sent.has(p));
    receipt.pictures = [...(receipt.pictures || []), ...sent];
  }
  // Every receipt on its way, or with `incarnation` only those sent to that
  // connection (T-1618: one of a board's computers went away).
  lost(incarnation) {
    for (const entry of this.entries.values()) {
      for (const answers of [entry.dialogAnswers, entry.permissionAnswers])
        for (const [choice, stamp] of answers?.recent || [])
          if (!incarnation || stamp.incarnation === incarnation) answers.recent.delete(choice);
      for (const receipt of [entry.answer, entry.receipt])
        if (receipt?.waiting && (!incarnation || receipt.incarnation === incarnation)) {
          receipt.waiting = false;
          if (receipt.operation && receipt.accepted) {
            entry.delivery = unconfirmed;
            continue;
          }
          // What was queued is asked after on its own receipt, whatever
          // became of the press on it (T-2143).
          if (receipt.original) {
            if (entry.latest === receipt) entry.delivery = "";
            continue;
          }
          if (isMessage(receipt) && receipt.text) {
            this.strand(entry, receipt);
            receipt.lost = true;
            entry.latest = receipt;
            entry.delivery = unconfirmed;
            continue;
          }
          if (receipt.edited && (entry.draft || entry.reading)) {
            entry.returned = { text: receipt.text, session: entry.session };
          } else {
            this.retain(entry, receipt.text);
            receipt.restored = true;
          }
          entry.latest = receipt;
          entry.delivery = "Delivery unknown. Check the agent before sending again.";
        }
    }
  }
  retain(entry, text, session = entry.session) {
    if (!text) return;
    if (!entry.draft || entry.draft === text) {
      entry.draft = text;
      if (session !== entry.session) entry.review = true;
    } else entry.returned = { text, session };
  }
  // This page's own words waiting at the host, by the words it holds.
  queuedOf(entry, words) {
    return [entry.receipt, ...(entry.ghosts || [])].findLast(r => r && r.op === "prompt" && !r.taken && !r.landed &&
      ["queued", "awaiting_delivery"].includes(r.status) && r.wireText === words);
  }
  // Out of every list, its delivery over or another receipt's.
  retireReceipt(entry, receipt) {
    receipt.taken = true;
    receipt.waiting = receipt.unresolved = receipt.lost = false;
    entry.ghosts = entry.ghosts?.filter(r => r !== receipt);
    if (receipt.failed) this.unfail(receipt);
    this.onRetire(receipt.operation);
    return receipt.pictures?.splice(0) || [];
  }
  // Words a take back returned (T-2143): the box has them, pictures and
  // all, so what they were queued as says nothing more. Its own refusal can
  // have come first, as a bubble.
  takeBack(entry, receipt, text) {
    const words = asPrompt(text || "");
    const known = receipt.original?.wireText === words ? receipt.original : this.queuedOf(entry, words);
    const late = this.homeOf(entry).failed.findLast(m => m.failedAt > receipt.order && m.wireText === words);
    // Sent again, or discarded, from that bubble before this answer.
    if (!late && known?.failedAt && !known.failed) return;
    const own = late || known;
    if (own) entry.pictures.push(...this.retireReceipt(entry, own));
    const draft = own ? own.text : text;
    this.retain(entry, draft);
    if (entry.draft === draft) entry.pinnedDraft = draft;
  }
  // A Send now the host took is the delivery from here (T-2143): it has the
  // words, pictures, delivery and tier they were queued with.
  adopt(entry, receipt) {
    const { original } = receipt;
    // A letter keeps its own record, which outlives a reload.
    if (original.op !== "prompt") {
      original.nextCheck = 0;
      receipt.taken = true;
      receipt.waiting = receipt.unresolved = false;
      return;
    }
    // Over already: its row landed, or it was sent again or discarded.
    if (original.landed || (original.failedAt && !original.failed)) {
      this.retireReceipt(entry, receipt);
      return;
    }
    const { text, wireText, mode, tier } = original;
    Object.assign(receipt, { text, wireText, mode, tier, edited: true, stranded: true, pictures: this.retireReceipt(entry, original) });
  }
  // `original` is what a queue action acts on: a receipt of this page's, or
  // the letter that carried the words.
  sent(entry, id, incarnation, op = "prompt", text = entry.draft, wireText = text, pin, original) {
    const chat = entry.chatPendingTail || entry.chat;
    const receipt = {
      id,
      incarnation,
      host: pin?.board,
      grant: pin?.grant,
      text,
      op,
      status: "awaiting_delivery",
      waiting: true,
      unresolved: true,
      // Where the conversation ended when this was sent (T-626): a tail
      // held beside a reader scrolled up included (T-1599).
      conversation: chat?.conversation,
      from: chat?.end ?? 0,
      wireText: asPrompt(wireText),
      order: ++this.order,
    };
    if (op === "take_back" || op === "send_now") receipt.original = this.queuedOf(entry, receipt.wireText) || original;
    const before = entry[slotOf(op)];
    // A retry after loss can beat the original choice's status reply.
    if (before?.answers && before.unresolved) (entry.earlierAnswers ||= []).push(before);
    // Queue actions have their own receipts. Even a refused take-back must
    // leave the original operation (and its pictures) available to poll.
    if (slotOf(op) === "receipt" && !before?.landed &&
        (ghostly(before) || (before?.op === "prompt" && before.status === "queued" && !before.taken)))
      (entry.ghosts ||= []).push(before);
    entry[slotOf(op)] = entry.latest = receipt;
    entry.delivery = "Sending…";
  }
  // The host's answer for the command `id`, the latest sent by default. A
  // receipt that is not the latest changes quietly: the line keeps saying
  // what was sent last.
  reply(entry, reply, id = entry?.latest?.id, incarnation, pin) {
    const receipt = [entry?.receipt, entry?.answer, ...(entry?.earlierAnswers || []), ...(entry?.ghosts || [])].find(
      r => r && r.id === id && (incarnation === undefined || r.incarnation === incarnation) &&
        (!pin || !r.host || (r.host === pin.board && r.grant === pin.grant)),
    );
    if (!receipt || receipt.taken) return false;
    const status = reply.result === "rejected" ? "rejected" : reply.status;
    if (receipt.answers && status === (receipt.op === "permission" ? "decision_sent" : "answered"))
      receipt.answers.confirmed.add(receipt.choice);
    if (receipt.answers && receipt !== entry.answer) {
      if (status !== "awaiting_delivery") entry.earlierAnswers = entry.earlierAnswers.filter(r => r !== receipt);
      return true;
    }
    const prompt = isMessage(receipt);
    // A submitted prompt has just one remaining delivery transition: its
    // own confirmed drop before its row lands. Status can also miss the
    // host's cache or be refused in its own right.
    if (prompt && !receipt.unresolved) {
      if (receipt.status !== "submitted" || receipt.landed ||
        reply.result !== "delivery" || (status !== "rejected" && !(receipt.operation && status === "unknown"))) return false;
      if (receipt.host && (!pin || incarnation !== receipt.incarnation)) return false;
    }
    const said = receipt === entry.latest;
    if (reply.result === "taken_back") {
      receipt.waiting = receipt.unresolved = false;
      receipt.taken = true;
      if (said) entry.delivery = "Taken back. Edit or discard the prompt.";
      this.takeBack(entry, receipt, reply.text);
      return true;
    }
    // A queued prompt already cleared its composer when first accepted.
    // The first confirmation after a disconnect can reclaim restored words.
    const accepted = status === "queued" || status === "submitted";
    const clearDraft = !receipt.accepted || receipt.restored;
    receipt.status = status;
    if (prompt && status === "submitted" && receipt.host && receipt.grant && receipt.incarnation) {
      receipt.nextCheck = Date.now() + LATE_STATUS_MS;
      receipt.checksLeft = LATE_STATUS_LIMIT;
    }
    receipt.waiting = ["queued", "awaiting_delivery", "starting"].includes(status);
    receipt.unresolved = receipt.waiting;
    // A Send now the host refused left its words in the queue, where their
    // own row still shows them.
    const fails = !!receipt.text && !seconds(receipt) &&
      (receipt.op === "prompt" || (receipt.op === "send_now" && (receipt.accepted || status === "unknown")));
    const failed = fails && ["unknown", "rejected"].includes(status);
    receipt.lost = false;
    if (failed) this.strand(entry, receipt);
    if (reply.replaced) receipt.replaced = reply.replaced;
    if (said) entry.delivery = deliveryWords(status, reply, receipt);
    if (receipt.composer && (accepted || !receipt.waiting)) {
      // Remove untouched inherited copies before closing shared bitmaps.
      for (const other of this.entries.values()) {
        if (other.inheritedFrom !== receipt) continue;
        other.inheritedFrom = undefined;
        if (accepted || failed) {
          other.draft = "";
          other.review = false;
          other.pictures = [];
        }
      }
    }
    if (
      accepted && clearDraft && (receipt.op === "prompt" || receipt.restored) &&
      !receipt.stranded && (!receipt.edited || receipt.restored) && entry.draft === receipt.text
    ) {
      entry.draft = "";
      if (!receipt.composer) dropPictures(entry);
    }
    if (accepted && !receipt.accepted && receipt.composer && (entry.pictures.length || receipt.pictures?.length)) {
      const spent = receipt.stranded ? new Set() : !receipt.edited && !entry.draft && !entry.returned
        ? new Set(entry.pictures) : sentOnly(entry, receipt);
      // Those a message took out of the box with it (T-2143).
      for (const p of receipt.pictures || []) spent.add(p);
      receipt.pictures = undefined;
      entry.pictures = entry.pictures.filter(p => !spent.has(p));
      // After loss a reviewed copy may already be in use on another seat.
      for (const other of this.entries.values())
        for (const p of other.pictures) spent.delete(p);
      receipt.pictures = [...spent];
    }
    if (accepted && !(seconds(receipt) && status === "queued")) {
      if (seconds(receipt)) this.adopt(entry, receipt);
      receipt.accepted = true;
      receipt.restored = false;
      // Kept for a late refusal while one can still be heard.
      if (status === "submitted" && !receipt.operation && !receipt.checksLeft) this.letGo(receipt.pictures?.splice(0) || []);
    }
    if (failed) {
      entry.ghosts = entry.ghosts?.filter(r => r !== receipt);
      // Its own row is in the conversation: it arrived, whoever lost count.
      if (status === "unknown" && receipt.landed) this.letGo(receipt.pictures?.splice(0) || []);
      else this.fail(entry, receipt, status, status === "rejected" ? reply.message || reply.reason || "" : "");
    } else if (receipt.original && !receipt.accepted) {
      // Refused, or nobody can tell: the queued words are as they were.
      if (said && status === "unknown") entry.delivery = "";
    } else if (["unknown", "rejected"].includes(status)) {
      if (receipt.pictures?.length) entry.pictures.push(...receipt.pictures.splice(0));
      if (receipt.edited && entry.reading) entry.returned = { text: receipt.text, session: entry.session };
      else this.retain(entry, receipt.text);
    }
    return true;
  }
  purge(board) {
    for (const [key, entry] of this.entries)
      if (entry.board === board) this.entries.delete(key);
    for (const [target, key] of this.targets)
      if (!this.entries.has(key)) this.targets.delete(target);
  }
}

// A receipt's line. The queued row says what the words wait on (T-568);
// the line says they are queued, and whose words they took the place of.
function deliveryWords(status, reply, receipt) {
  let words =
    {
      queued: "Queued.",
      starting: "Waiting to wake.",
      awaiting_delivery: "Sending… Awaiting delivery.",
      decision_sent: `${receipt.said || "Your answer"} · sent to the agent.`,
      answered: receipt.said ? `${receipt.said}.` : "Answered.",
      input_sent: `${receipt.said || "Answered"} · the agent has not confirmed it yet.`,
      submitted:
        "Submitted to the agent. Input delivered, not completion.",
      rejected: reply.message || (receipt.operation && reply.reason)
        ? `Rejected: ${reply.message || reply.reason}`
        : "Prompt rejected. Check the agent before trying again.",
      unknown: "Delivery unknown. Check the agent before sending again.",
    }[status] || "Delivery unknown. Check the agent before sending again.";
  if (status === "unknown" && (receipt.operation || isMessage(receipt))) return unconfirmed;
  if (status === "unknown" && reply.reason)
    words = `Could not answer: ${reasonText(reply.reason)} · try again, or answer at your terminal.`;
  const replaced = replacedWords(receipt.replaced);
  return replaced && !["rejected", "unknown"].includes(status) ? `${words} ${replaced}` : words;
}

// What an answer said, in a phone's words (T-1219), for its receipt's line:
// a permission approved or denied, the option picked or the words typed.
export function answerWords(agent, body) {
  if (body.op === "permission") return body.decision === "allow" ? "Approved once" : "Denied";
  const response = body.response || {};
  const dialog = agent?.dialog;
  if (response.answer === "choice") {
    const label = dialog?.questions?.[0]?.options?.[response.index]?.label;
    return label ? `Answered “${label}”` : "Answered";
  }
  if (dialog?.kind === "plan" && response.answer === "text") return "Plan sent back with feedback";
  if (response.answer === "text") return `Answered “${response.text}”`;
  if (response.answer === "answers") return dialog?.questions?.length > 1 ? "Answers submitted" : "Answer submitted";
  if (response.answer === "accept") return dialog?.kind === "plan" ? "Plan accepted" : agent?.trust ? "Folder trusted" : "Accepted";
  if (response.answer === "reject") return dialog?.kind === "plan" ? "Plan rejected" : "Question declined";
  return "";
}
