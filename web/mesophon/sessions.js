// Drafts, receipts and reading positions never cross board/ticket/session keys.
import { replacedWords } from "./queue.js";

// A dialog's or a permission's answer keeps its own receipt beside the
// prompt's (T-568): a prompt queued for the turn's end is not input on its
// way, and the answer buttons wait only on an answer, or on a prompt that
// is going into the pane.
const answerOps = ["dialog", "permission"];
const slotOf = (op) => (answerOps.includes(op) ? "answer" : "receipt");
export const answerBusy = (entry) =>
  !!entry?.answer?.waiting ||
  (!!entry?.receipt?.waiting && entry.receipt.status === "awaiting_delivery");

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
// drawn as a ghost under the last row until a row the person wrote lands
// past where the conversation ended when it was sent. Queued words are the
// queued row's; a refused or lost prompt is the delivery line's.
const GHOSTLY = ["awaiting_delivery", "submitted", "input_sent"];
export const ghostly = (r) => !!r && ["prompt", "send_now"].includes(r.op) && GHOSTLY.includes(r.status);
export const sentPrompt = (entry) => {
  const r = entry?.receipt;
  return ghostly(r) ? r : undefined;
};
export const ghostOf = (entry) => {
  const r = sentPrompt(entry);
  return r && !r.landed ? r : undefined;
};
// Every prompt this page sent that the conversation does not hold yet,
// oldest first (T-1476): one sent while an earlier one still waits keeps
// that one's ghost, so two quick sends read as two.
export const ghostsOf = (entry) => [...(entry?.ghosts || []), entry?.receipt].filter((r) => ghostly(r) && !r.landed);
// The conversation's rows the page holds, with a tail held beside them
// (T-1599): a prompt sent there has landed too.
const heldRows = (entry) => [...entry.chat.rows, ...(entry.chatPendingTail?.rows || [])];
// Lands the ghosts the conversation took in, oldest first: as many as it
// holds rows the person wrote past where the oldest was sent.
export function land(entry) {
  const waiting = ghostsOf(entry);
  if (!waiting.length || !entry.chat) return;
  const from = waiting[0].from;
  const taken = heldRows(entry).filter((row) => row.at >= from && ["prompt", "notice"].includes(row.kind)).length;
  for (const r of waiting.slice(0, taken)) r.landed = true;
  entry.ghosts = (entry.ghosts || []).filter((r) => ghostly(r) && !r.landed);
}
// Has the conversation taken the ghost in? A prompt or a notice (a slash
// command) at or past `from`.
export const landed = (entry) => {
  const r = ghostOf(entry);
  return !!r && !!entry.chat && heldRows(entry).some((row) => row.at >= r.from && ["prompt", "notice"].includes(row.kind));
};

// The pictures an entry held go with the words that named them (T-853):
// once those are taken, or dropped, the thumbnails are let go.
export function dropPictures(entry) {
  for (const p of entry?.pictures || []) p.thumb?.close?.();
  if (entry) entry.pictures = [];
}

export class Sessions {
  constructor() {
    this.entries = new Map();
    this.targets = new Map();
  }
  get(board, ticket) {
    if (!ticket) return undefined;
    const target = JSON.stringify([board, ticket.id]);
    const key = JSON.stringify([
      board,
      ticket.id,
      ticket.agent?.session || null,
    ]);
    if (!this.entries.has(key)) {
      const previous = this.entries.get(this.targets.get(target));
      this.entries.set(key, {
        key,
        board,
        ticket: ticket.id,
        session: ticket.agent?.session,
        draft: previous?.draft || "",
        review: !!previous?.draft,
        delivery: "",
        mode: "steer",
        returned: undefined,
        // Pictures picked for the words (T-853), named `[Image #N]` in the
        // draft as a note's are; `reading` while one is decoded, `sending`
        // the words of the piece going up, `error` a picture refused.
        pictures: previous?.draft ? [...previous.pictures] : [],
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
    this.targets.set(target, key);
    return this.entries.get(key);
  }
  // Every receipt on its way, or with `incarnation` only those sent to that
  // connection (T-1618: one of a board's computers went away).
  lost(incarnation) {
    for (const entry of this.entries.values())
      for (const receipt of [entry.answer, entry.receipt])
        if (receipt?.waiting && (!incarnation || receipt.incarnation === incarnation)) {
          receipt.waiting = false;
          this.retain(entry, receipt.text);
          receipt.restored = true;
          entry.latest = receipt;
          entry.delivery =
            "Delivery unknown. Check the agent before sending again.";
        }
  }
  retain(entry, text, session = entry.session) {
    if (!text) return;
    if (!entry.draft || entry.draft === text) {
      entry.draft = text;
      if (session !== entry.session) entry.review = true;
    } else entry.returned = { text, session };
  }
  sent(entry, id, incarnation, op = "prompt", text = entry.draft) {
    const receipt = {
      id,
      incarnation,
      text,
      op,
      status: "awaiting_delivery",
      waiting: true,
      unresolved: true,
      // Where the conversation ended when this was sent (T-626): a tail
      // held beside a reader scrolled up included (T-1599).
      from: (entry.chatPendingTail || entry.chat)?.end ?? 0,
    };
    // An earlier prompt still on its way keeps its ghost (T-1476).
    const before = entry[slotOf(op)];
    if (slotOf(op) === "receipt" && ghostly(before) && !before.landed) (entry.ghosts ||= []).push(before);
    entry[slotOf(op)] = entry.latest = receipt;
    entry.delivery = "Sending…";
  }
  // The host's answer for the command `id`, the latest sent by default. A
  // receipt that is not the latest changes quietly: the line keeps saying
  // what was sent last.
  reply(entry, reply, id = entry?.latest?.id) {
    const receipt = [entry?.receipt, entry?.answer, ...(entry?.ghosts || [])].find((r) => r && r.id === id);
    if (!receipt) return;
    const said = receipt === entry.latest;
    if (reply.result === "taken_back") {
      receipt.waiting = receipt.unresolved = false;
      receipt.taken = true;
      if (said) entry.delivery = "Taken back. Edit or discard the prompt.";
      const target = JSON.stringify([entry.board, entry.ticket]);
      const current = this.entries.get(this.targets.get(target)) || entry;
      this.retain(current, reply.text, entry.session);
      return;
    }
    const status = reply.result === "rejected" ? "rejected" : reply.status;
    receipt.status = status;
    receipt.waiting = ["queued", "awaiting_delivery"].includes(status);
    receipt.unresolved = receipt.waiting;
    if (reply.replaced) receipt.replaced = reply.replaced;
    if (said) entry.delivery = deliveryWords(status, reply, receipt);
    if (
      ["queued", "submitted"].includes(status) &&
      (receipt.op === "prompt" || receipt.restored) &&
      entry.draft === receipt.text
    ) {
      entry.draft = "";
      dropPictures(entry);
    }
    if (["unknown", "rejected"].includes(status))
      this.retain(entry, receipt.text);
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
      awaiting_delivery: "Sending… Awaiting delivery.",
      decision_sent: `${receipt.said || "Your answer"} · sent to the agent.`,
      answered: receipt.said ? `${receipt.said}.` : "Answered.",
      input_sent: `${receipt.said || "Answered"} · the agent has not confirmed it yet.`,
      submitted:
        "Submitted to the agent. Input delivered, not completion.",
      rejected: reply.message
        ? `Rejected: ${reply.message}`
        : "Prompt rejected. Check the agent before trying again.",
      unknown: "Delivery unknown. Check the agent before sending again.",
    }[status] || "Delivery unknown. Check the agent before sending again.";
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
