// Unanswered mail stays readable by older pages. Only identity.js decides
// which of the pairing's two records owns a letter.
export const waitingLetter = item => ["local", "relay"].includes(item?.status);
export const trackingLetter = item => ["queued", "awaiting_delivery", "starting", "submitted"].includes(item?.status);
// Said when nobody can tell (T-2143): never "Not sent", which asks for a
// second send of words the agent may already have.
export const unconfirmed = "Can’t tell if it arrived";

// Submitted, or gone from sight: its row in the conversation settles it
// (T-2143). Without a saved cursor, an identical old row proves nothing.
export const landingLetter = item => ["submitted", "unknown"].includes(item?.status) &&
  item.conversation != null && item.from != null;

export class PromptMail {
  constructor() {
    this.items = [];
  }
  get(id) {
    return this.items.find((i) => i.id === id);
  }
  forBoard(board) {
    return this.items.filter((i) => i.board === board).sort((a, b) => a.at - b.at);
  }
  of(board, ticket, session) {
    const anySession = arguments.length < 3;
    return this.items.find(i => i.board === board && i.ticket === ticket && (anySession || i.session === session));
  }
  add(board, { ticket, key = "", session, provider = "", text, helper }, envelope, at = Date.now()) {
    const item = { id: envelope.id, board, ticket, key, session, provider, text, at, status: "local", envelope, helper };
    this.items.push(item);
    return item;
  }
  deposited(item) {
    if (item.status !== "local") return;
    item.status = "relay";
    item.envelope = undefined;
  }
  gone(item) {
    if (item.status === "relay") item.status = "unknown";
  }
  waiting(board) {
    return this.forBoard(board).filter((i) => i.status === "local");
  }
  atRelay(board) {
    return this.forBoard(board).filter((i) => i.status === "relay");
  }
  remove(id) {
    this.items = this.items.filter((i) => i.id !== id);
  }
  purge(board) {
    this.items = this.items.filter((i) => i.board !== board);
  }
  record(item) {
    const { id, ticket, key, session, provider, text, at, status, envelope, host, grant, hostGrant,
      operation, helper, reason, submittedAt, conversation, from, outcomes, claimed } = item;
    return { id, ticket, key, session, provider, text, at, status, host, grant, hostGrant, operation,
      helper, reason, submittedAt, conversation, from, outcomes, claimed: claimed && [...claimed], envelope: status === "local" ? envelope : undefined };
  }
  stored(board) {
    return this.forBoard(board).map(item => this.record(item));
  }
  restore(board, stored) {
    if (!Array.isArray(stored)) return;
    for (const s of stored) {
      if (!s || typeof s.id !== "string" || typeof s.ticket !== "string" || typeof s.text !== "string") continue;
      if (!waitingLetter(s) && !["unknown", "returned"].includes(s.status) && !(trackingLetter(s) && s.operation)) continue;
      if (this.get(s.id) || this.of(board, s.ticket, s.session)) continue;
      const item = this.record({ ...s, claimed: undefined });
      // The rows that were another message's, for `land`.
      if (Array.isArray(s.claimed)) item.claimed = new Set(s.claimed);
      if (item.status === "local" && typeof item.envelope?.id !== "string") item.status = "unknown";
      this.items.push({ ...item, board, key: s.key || "", provider: s.provider || "", at: Number.isFinite(s.at) ? s.at : 0 });
    }
  }
}

export function letterWords(item) {
  if (item.unconfirmed && trackingLetter(item)) return unconfirmed;
  switch (item.status) {
    case "local": return "Waits in this browser · goes to the relay when it answers";
    case "relay": return "Waits at the relay · queues when your terminal is back";
    case "queued": return "Queued for the agent";
    case "starting": return "Waiting to wake";
    case "awaiting_delivery": return "On its way to the agent";
    case "submitted": return "Submitted · checking delivery";
    case "returned": return item.reason || "Your words came back.";
    default: return unconfirmed;
  }
}
