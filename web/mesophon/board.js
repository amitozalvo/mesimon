// The bounded host projection and local list preferences, one instance per board.
import { LEDGER, claimAt, claimOrder, claimsHolder, claimsOf, holderSince, joinSame, ledgerOf, newerClaim, sameClaim, seatFrom, withClaims } from "./cluster.js";
// A remembered crown carries only this board-owned vocabulary. No pane or
// ticket text and no clock enter saved storage with the reason.
const wakeReasons = new Set([
  "no crown agent", "your ask goes first", "draft in pane", "turn in progress",
  "plan review", "usage limit", "prompt in pane", "agent unavailable",
].map((reason) => `Wake held · ${reason}`));

// An agent whose process ended unasked and is still news (T-1208, T-1219):
// a crash or a logout in the last day, on a ticket outside the board's last
// column. A person's own kill, a quit or a clear is only idle, and so is an
// older stop or one on a finished ticket: each stays resumable on its
// ticket page. An older host says no reason, and its exited agent stays
// idle too. An age it cannot tell keeps it.
const UNASKED = ["crashed", "logged_out"];
export const STOPPED_MS = 86400000;
export function stoppedUnasked(ticket, columns = [], now = Date.now()) {
  const agent = ticket?.agent;
  if (agent?.state !== "exited" || !UNASKED.includes(agent.exit?.reason)) return false;
  if (columns.length > 1 && ticket.column === columns.at(-1)) return false;
  const at = Number.isFinite(agent.exit.at) ? agent.exit.at : agent.since;
  return !(now - at >= STOPPED_MS);
}
// A ticket needs you while its agent waits on a dialog, or while any hand
// is up on it (T-1598), as the terminal lights it: a hand stops no turn, so
// its agent may well be idle, or have none at all.
export const needsYou = (ticket) => ticket?.agent?.state === "needs attention" || !!ticket?.hand || !!ticket?.crown_wake_notice;
const phase = (ticket, columns, now) =>
  needsYou(ticket)
    ? "needs"
    : stoppedUnasked(ticket, columns, now)
      ? "stopped"
      : ["starting", "working", "stopping"].includes(ticket.agent?.state)
        ? "working"
        : "idle";
// How long a stopped agent stays on Now (T-560): about an hour.
export const RECENT_MS = 3600000;
// Which of Now's groups lists a ticket at `now`, if any: an agent that needs
// you or works, always; any other agent only while its state is under an
// hour old, and an age it cannot tell (an older host sends no since) keeps
// it. A ticket Now lists by no agent is listed while it is under an hour
// old (T-668), so one just filed is there to start.
const nowGroup = (ticket, columns, now) => {
  if (needsYou(ticket)) return "needs";
  if (ticket.agent) {
    const age = now - ticket.agent.since;
    const group = phase(ticket, columns, now);
    if (group !== "idle" || !(age >= RECENT_MS)) return group;
  }
  return now - ticket.created < RECENT_MS ? "created" : undefined;
};

// What a joined board refuses (T-1613): every op that needs a session or a
// checkout on the host, which a board joined from another machine lacks.
const CONTENT_ONLY_REFUSES = ["start", "resume", "keys", "workspace", "crown", "park"];

export class BoardState {
  constructor(selected) {
    this.selected = selected;
    this.tickets = [];
    this.columns = [];
    this.mode = "agents";
    this.filter = "all";
    this.search = "";
    this.column = "";
    this.scroll = { agents: 0, board: 0, sent: 0, find: 0 };
    this.receivedAt = undefined;
    // The winning holder claim of each ticket this board does not show
    // (T-1673, `holder_claims`): kept from the memories laid over it, so a
    // board that left a ticket out loses no claim on it.
    this.claims = {};
    // True while the view comes from this browser's memory, not the host;
    // `shelved` when that memory is the relay's copy (T-698).
    this.cached = false;
    this.shelved = false;
    // What the New ticket sheet offers; absent from an older host's reply.
    this.defaultColumn = "";
    this.columnDescriptions = {};
    // The columns that take no new tickets (T-1476, the column's `Filed
    // here` off): nothing is filed into one. Absent from an older host.
    this.closedColumns = [];
    this.allowedTags = [];
    // The agent tiers a start or a prompt may pick (T-643): live only, as
    // the pick is, so a remembered board has none.
    this.tiers = [];
    // The tickets paired browsers filed that are archived now (T-665):
    // Sent's own, never on the board. Absent from an older host.
    this.archived = [];
    // How many tickets the host left out of a board too big for one answer
    // (T-1008): the end of its board order. Absent from an older host.
    this.omitted = 0;
    // Whether global or board CROWN.md exists on the host (T-1554); null when
    // absent (older host or non-owner principal).
    this.hasCrownDocs = null;
    // A shared board this machine may only view (T-1613): nothing here
    // edits, files, writes notes or starts. Absent from an older host.
    this.readOnly = false;
    // A joined board with no repository on the host (T-1613): no agent,
    // workspace or crown. Absent from an older host.
    this.contentOnly = false;
  }
  // Whether this board takes `op` at all (T-1613), before any feature or
  // liveness check: a viewer's board takes no write, a joined board no
  // agent, workspace or crown, so the page offers none to be refused.
  allows(op) {
    if (this.readOnly) return false;
    return !(this.contentOnly && CONTENT_ONLY_REFUSES.includes(op));
  }
  update(reply, { cached = false, at = Date.now(), shelved = false } = {}) {
    // A memory laid over what this page held, live or not, is whole by its
    // own moment, but each ticket keeps the newest holder either names
    // (T-1663): a newer shelf can still carry an older holder.
    const before = this.receivedAt !== undefined ? { tickets: this.tickets, at: this.receivedAt, claims: this.claims } : undefined;
    const prior = cached ? before : undefined;
    Object.assign(this, {
      title: reply.title,
      // A stopped agent rides `stopped` (T-1218), where no agent holds the
      // seat; this page reads it as the ticket's agent, an exited one.
      tickets: (reply.tickets || []).map((t) => (!t.agent && t.stopped ? { ...t, agent: t.stopped } : t)),
      columns: reply.columns,
      defaultColumn: reply.default_column || "",
      columnDescriptions: reply.column_descriptions || {},
      closedColumns: Array.isArray(reply.closed_columns) ? reply.closed_columns : [],
      allowedTags: Array.isArray(reply.allowed_tags) ? reply.allowed_tags : [],
      tiers: Array.isArray(reply.tiers) ? reply.tiers : [],
      archived: Array.isArray(reply.archived) ? reply.archived : [],
      omitted: Number.isInteger(reply.omitted) && reply.omitted > 0 ? reply.omitted : 0,
      // The theme the terminal wears (T-1208), for a page that follows it.
      terminalTheme: typeof reply.theme === "string" ? reply.theme : "",
      hasCrownDocs: typeof reply.has_crown_docs === "boolean" ? reply.has_crown_docs : null,
      readOnly: reply.read_only === true,
      contentOnly: reply.content_only === true,
      cached,
      shelved,
      receivedAt: at,
      claims: { ...ledgerOf(reply) },
    });
    const kept = !!prior && this.keepNewerHolders(prior.tickets, prior.at, prior.claims);
    // A live answer's cards are the daemon's word; what was kept of the
    // tickets it leaves out stays (T-1673).
    if (!prior && before) this.keepClaims(before.tickets, before.at, before.claims);
    if (!this.columns.includes(this.column)) {
      const hasCards = (col) => this.tickets.some((t) => t.column === col);
      this.column =
        (this.defaultColumn && this.columns.includes(this.defaultColumn) && hasCards(this.defaultColumn) && this.defaultColumn) ||
        this.columns.find(hasCards) ||
        this.columns[0] ||
        "";
    }
    if (!this.tickets.some((t) => t.id === this.selected))
      this.selected = (
        this.tickets.find((t) => t.agent) || this.tickets[0]
      )?.id;
    // Whether a ticket kept the holder the board held before (T-1663).
    return kept;
  }
  // Each ticket's newest holder claim between this board and `tickets`,
  // another memory of it as of `at` (T-1663), whichever arrived first. The
  // holder's seat moves with it: its agent (a stopped one as the board reads
  // it), so a prompt is sealed to the session the holder runs, and its
  // worktree. Whether any ticket took the other's holder.
  // `claims` is the other memory's ledger (T-1673): a claim it kept for a
  // ticket it left out weighs as its card would.
  keepNewerHolders(tickets, at = 0, claims = {}) {
    // Each with its own moment: a card the other board's, a ledger claim
    // only its own, never the board's it rode on.
    const other = new Map((tickets || []).map((t) => [t?.id, { ticket: t, at }]));
    for (const [id, rec] of Object.entries(claims || {})) {
      const o = other.get(id);
      if (rec && claimsHolder(rec) && (!o || claimOrder({ ticket: rec, at: 0 }, o) > 0)) other.set(id, { ticket: { ...rec, id }, at: 0 });
    }
    let kept = false;
    this.tickets = this.tickets.map((t) => {
      const { ticket: o, at: oAt } = other.get(t.id) || {};
      if (!o) return t;
      // Each claim weighs as observed (T-1670), and the moment kept is the
      // later of the two the same claim was seen at.
      const theirs = claimAt(o, oAt);
      // The same claim, the card held now from a computer without the seat:
      // the holder's seat the other card shows stays. Two seats of it weigh
      // by when each was seen (T-1678), which a later moment of the claim
      // keeps, so the session shown is the same in any order.
      if (sameClaim(o, t)) {
        const joined = joinSame(t, this.receivedAt || 0, { ...o, agent: o.agent || o.stopped }, oAt);
        if (JSON.stringify(joined) === JSON.stringify(t)) return t;
        kept = true;
        return joined;
      }
      if (!newerClaim({ ticket: o, at: oAt }, { ticket: t, at: this.receivedAt || 0 })) return t;
      kept = true;
      const { holder_device, holder_since_ms, holder_at, ...rest } = t;
      return seatFrom({ ...rest, holder_device: o.holder_device, ...(holderSince(o) && { holder_since_ms: o.holder_since_ms }),
        ...(theirs > 0 && { holder_at: theirs }) }, { ...o, agent: o.agent || o.stopped });
    });
    return this.keepClaims(tickets, at, claims) || kept;
  }
  // This board's ledger joined with another memory's cards (as of `at`) and
  // ledger `claims` (T-1673), for the tickets this board does not show.
  // Whether it changed.
  keepClaims(tickets, at = 0, claims = {}) {
    const joined = claimsOf({ tickets: tickets || [], [LEDGER]: claims }, at, false, claimsOf({ [LEDGER]: this.claims }, 0, false, new Map(), true), true);
    const next = ledgerOf(withClaims({ tickets: this.tickets, [LEDGER]: this.claims }, this.receivedAt || 0, joined, false));
    if (JSON.stringify(next) === JSON.stringify(this.claims)) return false;
    this.claims = next;
    return true;
  }
  // The board's own moment: a remembered board is measured at the moment
  // it describes, not now.
  get now() {
    return this.cached ? this.receivedAt : Date.now();
  }
  // Whether a ticket's agent stopped unasked and is still news (T-1219).
  stoppedNow(ticket) {
    return stoppedUnasked(ticket, this.columns, this.now);
  }
  // Which of needs / stopped / working / idle a ticket's agent is in: the
  // Inbox's groups and the header's counts.
  phaseOf(ticket) {
    return phase(ticket, this.columns, this.now);
  }
  get current() {
    return this.tickets.find((t) => t.id === this.selected);
  }
  // Where a ticket this browser filed is now (T-665): on the board, archived,
  // or neither (deleted, or a host that does not say).
  whereIs(id) {
    const live = this.tickets.find((t) => t.id === id);
    if (live) return { ticket: live };
    const archived = this.archived.find((t) => t.id === id);
    return archived ? { ticket: archived, archived: true } : {};
  }
  visible() {
    const query = this.search.toLocaleLowerCase().trim();
    const now = this.now;
    const visible = this.tickets.filter(
      (t) =>
        (this.mode === "board" || this.mode === "find" || (this.mode === "agents" ? nowGroup(t, this.columns, now) : t.agent)) &&
        (this.mode !== "agents" ||
          this.filter === "all" ||
          (this.filter === "running"
            ? ["starting", "working"].includes(t.agent?.state)
            : needsYou(t))) &&
        (!query ||
          [t.key, t.title, t.column, t.agent?.provider, t.agent?.state, t.workspace?.branch, ...(t.tags || []).map((g) => g.name)]
            .join(" ")
            .toLocaleLowerCase()
            .includes(query)),
    );
    // Use only the state supplied by the host; no inferred approval/question.
    if (this.mode === "agents")
      visible.sort(
        (a, b) =>
          Number(needsYou(b)) -
          Number(needsYou(a)),
      );
    return visible;
  }
  // What Find lists (T-1208): every ticket the words match, or with no
  // words yet the few last touched, by the agent's state age, else by when
  // the ticket was filed.
  found() {
    if (this.search.trim()) return this.visible();
    const at = (t) => t.agent?.since ?? t.created ?? 0;
    return [...this.tickets].sort((a, b) => at(b) - at(a)).slice(0, 8);
  }
  // Now's groups: the agents by the host's own state word and nothing else,
  // then the tickets created within the hour, newest first (T-668).
  sections() {
    const now = this.now;
    const groups = { needs: [], stopped: [], working: [], idle: [], created: [] };
    for (const ticket of this.visible()) groups[nowGroup(ticket, this.columns, now)].push(ticket);
    groups.created.sort((a, b) => b.created - a.created);
    return groups;
  }
  // The tiers a ticket may pick (T-643), the desk's `^r` ring: a seat that
  // holds an agent, awake or parked, keeps its provider, so it is offered
  // that provider's tiers alone.
  tierRing(ticket) {
    const provider = ticket?.agent?.provider;
    return this.tiers.filter((t) => !provider || t.provider === provider);
  }
  tierNamed(id) {
    return this.tiers.find((t) => t.id === id);
  }
  // The column a new ticket starts in: the host's default, else the first,
  // either one where it files (T-1476).
  landing() {
    return this.filing(this.columns.includes(this.defaultColumn) ? this.defaultColumn : this.columns[0] || "");
  }
  // The columns a ticket may be filed into (T-1476), in board order.
  open() {
    return this.columns.filter((c) => !this.closedColumns.includes(c));
  }
  // Where a ticket filed from `column` goes, as `o` on the terminal files it
  // (T-764): the column itself unless it takes no new tickets, then the
  // nearest to its left that does, then to its right.
  filing(column) {
    const at = this.columns.indexOf(column);
    if (at < 0 || !this.closedColumns.includes(column)) return column;
    const takes = (c) => !this.closedColumns.includes(c);
    return this.columns.slice(0, at).reverse().find(takes) || this.columns.slice(at + 1).find(takes) || "";
  }
  // What this browser may remember: keys, titles, columns, tags, note counts,
  // when each was created, the crown's seat, the worktree's branch and state
  // and agent states.
  // Whether the workspace may still change is the live host's to say. No queued text, tool input, dialogs,
  // the agent's step and reply line (T-497) or the crown's last touch: those
  // are output, shown live and never kept.
  snapshot() {
    const card = ({ id, key, title, column, tags }) => ({
      id,
      key,
      title,
      column,
      tags: (tags || []).map(({ group, name, tint }) => ({ group, name, tint })),
    });
    return {
      // Sent's archived tickets (T-665), as their cards read: no agent.
      ...(this.archived.length && { archived: this.archived.map(card) }),
      ...(this.omitted && { omitted: this.omitted }),
      ...(this.terminalTheme && { theme: this.terminalTheme }),
      ...(typeof this.hasCrownDocs === "boolean" && { has_crown_docs: this.hasCrownDocs }),
      ...(this.readOnly && { read_only: true }),
      ...(this.contentOnly && { content_only: true }),
      title: this.title,
      columns: this.columns,
      default_column: this.defaultColumn,
      column_descriptions: this.columnDescriptions,
      ...(this.closedColumns.length && { closed_columns: this.closedColumns }),
      allowed_tags: this.allowedTags.map(({ group, name, tint }) => ({ group, name, tint })),
      tickets: this.tickets.map(({ id, key, title, column, agent, tags, notes, noted, crown, workspace, created,
        holder_device, holder_since_ms, holder_at, seat_at, crown_wake_notice }) => ({
        id,
        key,
        title,
        column,
        // Which computer holds its session (T-1628), so a cold reload
        // routes as the daemons said.
        ...(typeof holder_device === "string" && /^[0-9a-f]+$/i.test(holder_device) && { holder_device }),
        ...(Number.isFinite(holder_since_ms) && holder_since_ms > 0 && { holder_since_ms }),
        // When that claim was observed (T-1670), where another memory lent it.
        ...(Number.isFinite(holder_at) && holder_at > 0 && { holder_at }),
        // When its seat was observed (T-1678), where not when its claim was.
        ...((agent || workspace) && Number.isFinite(seat_at) && seat_at > 0 && { seat_at }),
        // Who wears the crown is a fact of the board (T-623); what it last
        // did is news, shown live and never kept.
        ...(crown === true && { crown }),
        ...(crown === true && wakeReasons.has(crown_wake_notice) && { crown_wake_notice }),
        tags: (tags || []).map(({ group, name, tint }) => ({ group, name, tint })),
        // How many notes, and their digest (T-532): the notes this browser
        // read are kept apart, in `notes:<grant>`.
        notes: Number.isInteger(notes) ? notes : 0,
        noted: typeof noted === "string" ? noted : "",
        ...(Number.isFinite(created) && { created }),
        // Where its code lives (T-642), as the card marks it.
        ...(workspace && { workspace: keptWorkspace(workspace) }),
        ...(agent && { agent: keptAgent(agent) }),
      })),
      // The winning holder claim of each ticket the board leaves out
      // (T-1673), each kept as a card's is.
      ...(Object.keys(this.claims).length && { [LEDGER]: Object.fromEntries(Object.entries(this.claims).filter(([, c]) => claimsHolder(c)).map(([id, c]) => [id, {
        holder_device: c.holder_device,
        ...(Number.isFinite(c.holder_since_ms) && c.holder_since_ms > 0 && { holder_since_ms: c.holder_since_ms }),
        ...(Number.isFinite(c.holder_at) && c.holder_at > 0 && { holder_at: c.holder_at }),
        ...((c.agent || c.stopped || c.workspace) && Number.isFinite(c.seat_at) && c.seat_at > 0 && { seat_at: c.seat_at }),
        // In the seat's order (`SEAT`), as a claim is recorded.
        ...((c.agent || c.stopped) && { agent: keptAgent(c.agent || c.stopped) }),
        ...(c.workspace && { workspace: keptWorkspace(c.workspace) }),
      }])) }),
    };
  }
}

// Where a kept card's code lives (T-642), as the card marks it.
const keptWorkspace = (workspace) => ({
  kind: workspace.kind,
  ...(workspace.branch && { branch: workspace.branch }),
  ...(workspace.state && { state: workspace.state }),
  ...(workspace.ahead && { ahead: workspace.ahead }),
});
// A kept card's agent: its session, provider, state and since.
const keptAgent = (agent) => ({
  session: agent.session,
  provider: agent.provider,
  state: agent.state,
  since: agent.since,
  // Why it stopped (T-1208), so a cold start still offers the resume.
  ...(agent.exit?.reason && { exit: { reason: agent.exit.reason, ...(Number.isFinite(agent.exit.at) && { at: agent.exit.at }) } }),
  promptable: false,
});

// The live ticket page can fill in details its board card left out. Keep
// the current card's state and edits, and never borrow another seat's dialog.
export function withTicketDetail(card, detail) {
  if (!card?.detail_omitted || card.id !== detail?.id || card.column !== detail.column) return card;
  if (detail.person_hands && card.hand_board === detail.hand_board &&
      (!card.holder_device || card.holder_device === detail.holder_device)) {
    card = { ...card, person_hands: detail.person_hands };
  }
  const ws = card.workspace;
  const full = detail.workspace;
  const workspace = ws && full && ws.kind === full.kind && ws.state === full.state &&
    ws.open === full.open && !ws.branch ? full : ws;
  const base = card.agent;
  const seat = detail.agent || detail.stopped;
  const sameSeat = base?.session === seat?.session;
  const queued = card.queued ?? (card.queue && sameSeat ? detail.queued : undefined);
  if (!base || !seat || !sameSeat || base.state !== seat.state || base.since !== seat.since)
    return { ...card, workspace, queued };
  const dialog = seat.dialog && (base.dialog_omitted || seat.dialog.request === base.dialog?.request);
  const permission = seat.permission && base.permission_omitted;
  return { ...card, workspace, queued, agent: {
    ...base,
    ...(dialog && { dialog: seat.dialog, dialog_omitted: false, card_answers: seat.card_answers }),
    ...(permission && { permission: seat.permission, permission_omitted: false, permission_refusal: seat.permission_refusal }),
    ...(seat.hands?.length && { hands: seat.hands, hand: seat.hand }),
  } };
}

// A ticket's open hands, as its card counts them (T-1598).
export const handCount = (ticket) => ticket?.person_hands?.filter(h => h.waits).length ?? (ticket?.hand ? 1 + (ticket.hand.more || 0) : 0);
// And how many of them its card's own agent holds open.
const ownOpen = (agent) => (agent?.hands?.length ? agent.hands.filter((h) => !h.closed_by).length : agent?.hand ? 1 : 0);
export const handCounts = (tickets) => new Map((tickets || []).map(t => {
  const own = t.person_hands?.filter(h => h.waits && !h.earlier_conversation && h.session === t.agent?.session);
  return [t.id, { n: handCount(t), own: own?.length ?? ownOpen(t.agent) }];
}));
// The hands raised between two boards, by ticket: the card's count rose.
// The words are the card's only while they are the new hand's (it had
// none). On the ticket whose conversation is `shown`, a rise its own agent
// accounts for is the hand bar's to say; any more is another session's.
export function newHands(before, after, shown) {
  const out = [];
  for (const [ticket, now] of after) {
    const was = before.get(ticket) || { n: 0, own: 0 };
    const rise = now.n - was.n;
    if (rise <= 0) continue;
    if (ticket === shown) {
      if (rise > now.own - was.own) out.push({ ticket, sibling: true });
    } else out.push({ ticket, first: was.n === 0 });
  }
  return out;
}
// The line under a board the host sent without its last tickets (T-1008).
export function omittedWords(omitted) {
  if (!(omitted > 0)) return "";
  const tickets = omitted === 1 ? "1 more ticket is" : `${omitted} more tickets are`;
  return `${tickets} on your terminal: this board is too big to send whole. Archiving done tickets makes room.`;
}

// What a refused board answer says to the person (T-1008), never a wait:
// the page asks again on its own and draws the board once one comes.
export function refusedBoardWords(message) {
  if (/exceeds the browser preview limit/.test(message || ""))
    return "Your board is too big to send to this page. Archiving done tickets on your terminal makes room; the page tries again on its own.";
  return `The board did not load: ${message || "your terminal refused it"}. The page tries again on its own.`;
}
