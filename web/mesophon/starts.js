import { unconfirmed } from "./letters.js";
import { LATE_STATUS_LIMIT, LATE_STATUS_MS } from "./sessions.js";

// Agents this browser started (T-498), per board and ticket: a clock while
// the host starts one (`sending`, then `provisioning` while a worktree is
// cut, then `starting`), two ticks once its session runs (`started`), or why
// not (`rejected`, `unknown`). Kept in this tab only, as a prompt's receipt
// is: after a reload the board itself says whether the agent is there.
// A sleeping helper's wake (T-2109) is its own session's: two wakes on one
// ticket have two receipts. It can wait its turn behind another agent
// (`queued`), and words it carried went in at `submitted`.
const waitingStatuses = ["sending", "queued", "provisioning", "starting"];
const hostStatuses = { provisioning: "provisioning", starting: "starting", started: "started" };
const wakeStatuses = { ...hostStatuses, queued: "queued", awaiting_delivery: "starting", submitted: "started" };

export const startWaiting = (item) => waitingStatuses.includes(item?.status);
// The words of a wake went in, and the agent may still drop them, as any
// prompt's (T-987): the draft is held, and the outcome asked after, until
// their own row lands or the checks run out.
export const wakeSettling = (item) => item?.status === "started" && item.checksLeft > 0;

// A sleeping helper's wake (T-2109), by the helper's name. Where it is not
// known what became of it, it never says the words were not sent.
export const wakeWords = (item) =>
  ({
    queued: "Waiting to wake",
    started: `${item.who} is awake`,
    rejected: item.woke
      ? `Not sent: ${item.message || "the agent refused the message"}`
      : `Not woken: ${item.message || "the terminal refused it"}`,
    unknown: item.words ? unconfirmed : "We could not confirm it woke.",
  })[item.status] || `Waking ${item.who}…`;

export class Starts {
  constructor() {
    this.items = new Map();
  }
  // `session` names a helper; without one it is the ticket's own seat.
  key(board, ticket, session) {
    return JSON.stringify(session ? [board, ticket, session] : [board, ticket]);
  }
  get(board, ticket, session) {
    return this.items.get(this.key(board, ticket, session));
  }
  // A new press replaces whatever the last one on this ticket came to.
  // `kind` is what the press asked: a start, a wake or a resume (T-1245).
  // `helper` is the one a wake names: its session and its name.
  sent(board, ticket, command, incarnation, key = "", kind = "start", { session, who } = {}) {
    const item = { board, ticket, key, kind, command, incarnation, session, who, status: "sending", message: "", at: Date.now() };
    this.items.set(this.key(board, ticket, session), item);
    return item;
  }
  drop(item) {
    const key = this.key(item.board, item.ticket, item.session);
    if (this.items.get(key) === item) this.items.delete(key);
  }
  // The host's answer, to the start op or a status query. A settled start
  // stays settled: a late `status` cannot take two ticks back, but for the
  // one change a wake's own words can still have (`wakeSettling`).
  reply(item, reply) {
    if (wakeSettling(item)) {
      if (reply.result !== "delivery") return;
      if (reply.status === "submitted") item.checksLeft--;
      if (!["rejected", "unknown"].includes(reply.status)) return;
      item.woke = true;
      item.checksLeft = 0;
    } else if (!startWaiting(item)) return;
    const statuses = item.session ? wakeStatuses : hostStatuses;
    if (reply.result === "rejected" || (reply.result === "delivery" && reply.status === "rejected")) {
      item.status = "rejected";
      item.message = reply.message || reply.reason || "";
    } else if (reply.result === "delivery" && Object.hasOwn(statuses, reply.status)) item.status = statuses[reply.status];
    else item.status = "unknown";
    if (item.status === "started") item.at = Date.now();
    if (item.status === "started" && reply.status === "submitted" && item.operation && item.sentDraft) {
      item.checksLeft = LATE_STATUS_LIMIT;
      item.nextCheck = Date.now() + LATE_STATUS_MS;
    }
  }
  unresolved(board) {
    return [...this.items.values()].filter((i) => i.board === board && startWaiting(i));
  }
  // Those the host is still asked about, by their operation.
  tracked(board) {
    return [...this.items.values()].filter((i) => i.board === board && i.operation && (startWaiting(i) || wakeSettling(i)));
  }
  purge(board) {
    for (const [key, item] of this.items) if (item.board === board) this.items.delete(key);
  }
}
