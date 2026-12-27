// Application state and every action on it. The view reads this object and
// re-renders on `emit`; nothing here touches the DOM except history, focus
// requests and the theme attribute. Transport stays in connection.js.
import { Connection } from "./connection.js";
import { BoardState, handCount, handCounts, needsYou, newHands, refusedBoardWords, withTicketDetail } from "./board.js";
import { LATE_STATUS_MS, LATE_STATUS_LIMIT, Sessions, answerBusy, asPrompt, answerWords, cardKey, nextAnswer, draftPictures, dropPictures, editPrompt, maskedBy, ghostly, receiptTick, saidByBubble, strandedOf } from "./sessions.js";
import { picksDelivery, replacedWords, sendRefused, waitsOnYou } from "./queue.js";
import { Sent } from "./sent.js";
import { Mailbox, PushControl, extractSubscriptionKeys, parsePushInfo, randomObjectId, subscriptionDigest } from "./mailbox.js";
import { Starts, startWaiting, wakeSettling, wakeWords } from "./starts.js";
import { Edits } from "./edits.js";
import { NoteBook, NoteMail, NOTE_MAX_BYTES, firstRegularRow, isCrownId, isCrownRow, nameOf } from "./notes.js";
import { extract, toggle as toggleBox } from "./summary.js";
import { showAlert, showHandAlert, clearAlerts, pruneAlerts } from "./awareness.js";
import { PICTURES_MAX, asLinked, fileLabel, promptFile, promptMarkers, insertToken, linked, nextNumber, picture, pieceOf, pngBytes, relinkable, thumbOf, unlinked, withoutPicture } from "./pictures.js";
import { handDone, handDraftContent, handSource, land, landTail, mergePage, newestOpen, nextVisit, tailAsk, walkFrom } from "./transcript.js";
import { ANSWER_MAX_BYTES, answerLines, byteCount, linkCode, noteLimit, oneLine } from "./fields.js";
import { Peeks, shelfItem } from "./shelf.js";
import { onPhone } from "./viewport.js";
import { Cluster, TIES, cardSessions, claimsOf, groupBoards, isMoment, joinRosters, ledgerOf, membersOf, mergeBoards, mergePeers, mergeShelves, ownSeats, pairingsOf, peerSeenAt, peersOf, reroutes, withClaims } from "./cluster.js";
import { PromptMail, landingLetter, waitingLetter, trackingLetter } from "./letters.js";
import { paintBar, wornTheme } from "./themes.js";

const narrow = () => typeof matchMedia === "function" && matchMedia("(max-width: 700px)").matches;
// What the page says when phone notifications did not turn on (T-2117), by the
// relay's outcome or the computer's refusal. `REFUSED` are the relay outcomes
// that mean it sends nothing for this phone now, whatever was on before; the
// others may be only this try.
const REFUSED = new Set(["denied", "invalid", "lapsed", "expired"]);
const RELAY_FAILED = {
  denied: "The relay refused this phone",
  invalid: "The relay couldn’t use this browser’s push address",
  lapsed: "Your computer’s relay access has lapsed",
  expired: "This phone’s subscription expired",
  unavailable: "The relay couldn’t do this right now",
  rate_limited: "The relay is busy",
  busy: "The relay is busy",
  stale: "The relay is busy",
  timeout: "The relay didn’t answer",
  lost: "The relay didn’t answer",
  offline: "The relay didn’t answer",
};
const COMPUTER_FAILED = {
  old: "Update mesimon on your computer",
  timeout: "Your computer didn’t answer",
  expired: "This phone’s subscription expired",
  "push unavailable": "Your computer isn’t ready to send notifications",
  "could not save notification settings": "Your computer couldn’t save this",
};
const OFF_UNCONFIRMED = "Off here, not yet confirmed by the relay";
// Full ticket reads are expensive. Board pushes can arrive far more
// often than the two-second tick, including on a turn with no words yet.
const PREVIEW_INTERVAL_MS = 5000;
// A crowded snapshot sheds all three previews together, independently of
// detail_omitted. Only a running turn can need them back (T-2005).
function missingPreview(agent) {
  return agent?.state === "working" && !!agent.session && agent.since != null && !agent.doing && !agent.said && !agent.live;
}
// Older hosts that offer detail without a stamp can still use the facts
// carried by the card. Live preview updates never invalidate a detail read.
function ticketDetailKey(ticket, session = undefined) {
  const helper = session && ticket.agent?.session !== session
    ? ticket.helpers?.find((h) => h.session === session)
    : undefined;
  if (helper) {
    return JSON.stringify([ticket.id, session, helper.detail_stamp ?? [
      ticket.column, ticket.workspace, helper.queued, helper.queue,
      helper.session, helper.state, helper.since, cardKey(helper.dialog),
      helper.dialog_omitted, cardKey(helper.permission), helper.permission_omitted, helper.hands,
    ]]);
  }
  const agent = ticket.agent;
  return JSON.stringify([ticket.id, session || null, ticket.detail_stamp ?? [
    ticket.column, ticket.workspace, ticket.queued, ticket.queue,
    agent?.session, agent?.state, agent?.since, cardKey(agent?.dialog),
    agent?.dialog_omitted, cardKey(agent?.permission), agent?.permission_omitted, agent?.hands,
  ]]);
}
export function helperRecipient(helper) {
  if (!helper) return "helper";
  return helper.tier ? `${helper.name} · ${helper.tier}` : helper.name || helper.provider || "helper";
}
const helperSnapshot = (h) => ({ name: h.name, tier: h.tier, crown_started: !!h.crown_started, provider: h.provider, session: h.session });
// A helper's part of the card in a card's own shape (T-2109): what the queue
// words and the prompt roads read of the ticket's agent, read of this one.
const helperSeat = (ticket, helper) => ({ ...ticket, helper: true, agent: helper, tier: undefined,
  queue: helper?.queue, queued: helper?.queued, waiting: helper?.waiting });
export function sessionAgent(ticket, session) {
  if (!ticket || !session) return undefined;
  if (ticket.agent?.session === session) return ticket.agent;
  return ticket.helpers?.find((h) => h?.session === session);
}
export function orderedHelpers(helpers = []) {
  const seated = [];
  const ended = [];
  for (const h of helpers) {
    if (!h) continue;
    if (h.state === "exited" || h.gone) ended.push(h);
    else seated.push(h);
  }
  return [...seated, ...ended];
}
// Why a ticket appears in Needs You.
function needWhy(t) {
  const agent = t.agent;
  if (agent?.state === "needs attention")
    return agent.permission || agent.trust || agent.dialog?.kind === "plan" ? "Approval needed" : "Your input is needed";
  const helper = t.helpers?.find((h) => h.state === "needs attention");
  if (helper) {
    const who = helperRecipient(helper);
    return helper.permission ? `${who} · approval needed` : `${who} · input needed`;
  }
  if (t.hand) return `✋ ${t.hand.reason}${t.hand.more > 0 ? ` +${t.hand.more}` : ""}`;
  return t.crown_wake_notice;
}
function primaryNeedsYou(ticket) {
  if (!ticket) return false;
  if (ticket.agent?.state === "needs attention" || ticket.crown_wake_notice) return true;
  const helperSessions = new Set((ticket.helpers || []).map((h) => h?.session).filter(Boolean));
  if (Array.isArray(ticket.person_hands) && (!ticket.detail_omitted || ticket.person_hands.length)) {
    return ticket.person_hands.some((h) => h.waits && (!h.session || !helperSessions.has(h.session)));
  }
  return !!ticket.hand;
}
function sessionNeedsYou(ticket, session) {
  if (!ticket || !session) return false;
  const seat = sessionAgent(ticket, session);
  if (seat?.state === "needs attention") return true;
  if (Array.isArray(ticket.person_hands) && (!ticket.detail_omitted || ticket.person_hands.length)) {
    if (ticket.person_hands.some((h) => h.waits && h.session === session)) return true;
  } else if (ticket.hand) {
    return true;
  }
  return !!(ticket.crown_wake_notice && ticket.agent?.session === session);
}
const receiptOps = ["prompt", "send_now", "take_back", "permission", "dialog", "status"];
// A retry is the same write only while its outcome is uncertain. Compare
// the body we actually send, before adding any legacy inner operation.
function operationFor(holder, signature) {
  if (!holder.operation || holder.signature !== signature) {
    holder.signature = signature;
    holder.operation = crypto.randomUUID();
  }
  return holder.operation;
}
// How long a restart's press waits for its terminal's answer (T-1994).
const RESTART_ANSWER_MS = 30000;
const innerOperation = ["answer_decision", "answer_hand", "reply_hand", "apply_proposal", "reject_proposal", "undo_proposal"];
const decided = (reply, body) => reply.result === "hand_decision" &&
  reply.hand === (body.hand ?? body.input?.id) && reply.operation === body.operation;
const definitive = reply => reply.result !== "delivery" ||
  !["awaiting_delivery", "provisioning", "starting"].includes(reply.status);

// Why an answer's note cannot go to the computer that owns the hand.
const longNote = (note, conn) =>
  byteCount(note) > noteLimit(conn) ? `Shorten the note to ${noteLimit(conn).toLocaleString("en-US")} bytes.` : "";

function dialogResponse(response) {
  if (response.answer === "text") return { ...response, text: response.text.replace(/\r\n?/g, "\n").trim() };
  if (response.answer === "answers") return { ...response, answers: response.answers.map(dialogResponse) };
  if (response.answer === "choices") return { ...response, indices: [...response.indices].sort((a, b) => a - b) };
  return response;
}

// The edits that act on a ticket's session, sent to its computer (T-1618).
const SESSION_EDITS = ["park", "lower_hand_by_id", "answer_hand"];
// A filed ticket's description is its first note: the host's note limit.
export const DESCRIPTION_MAX_BYTES = 32 * 1024;
// A prompt's cap, the daemon's `PROMPT_MAX_BYTES` (T-510): the note cap
// since T-896, and the daemon refuses past it in words rather than cutting.
export const PROMPT_MAX_BYTES = 32 * 1024;
// The longest envelope the relay keeps (control::MAIL_BYTES).
const MAIL_BYTES = 128 * 1024;
// The longest words that wait at the relay for an away terminal (T-896): half
// a live prompt's. The sealed letter is hex, twice the JSON it seals, and JSON
// doubles a backslash, a quote or a line break, so 16 KiB of the worst such
// text is a 64 KiB envelope, half the mailbox. The envelope's own size is
// checked after sealing as well, for text that escapes worse still.
export const MAIL_PROMPT_MAX_BYTES = 16 * 1024;
const kib = (bytes) => Math.ceil(bytes / 1024);
// Words for a letter too long to wait at the relay: how much to cut, or the
// live road, which takes a whole prompt. The draft stays in the box.
const tooLongToWait = (cut) =>
  `Too long to wait at the relay: cut about ${kib(cut)} KiB, or send it while your terminal is live.`;
// The connection of a ticket's holder this page reaches on no computer
// (T-1630): it takes no request and is never the board's own, so a live
// action for that session goes nowhere rather than to another computer.
const NOWHERE = Object.freeze({ online: false, nowhere: true, features: Object.freeze([]), incarnation: undefined,
  pending: new Map(), has: () => false, request: () => undefined });
// A ticket's setup proposal hands (T-1573 S4, T-1755), from projected
// `person_hands` when available or the legacy agent hand rows.
const setupHandsOf = (store, ticket) => {
  const projected = store.currentHands(ticket);
  if (projected) return projected.filter((h) => h.setup);
  return [ticket?.agent].concat(ticket?.stopped || [])
    .flatMap((a) => a?.hands || []).filter((h) => h.setup);
};
const setupHand = (store, ticket, hand) => setupHandsOf(store, ticket).find((h) => h.id === hand);
// A ticket's computer as its line says it: asleep, or out of this page's reach.
export const hostState = (route) => `${route.name} · ${route.unreachable ? "Out of reach" : "Asleep"}`;
const withoutPeerHosts = (board) => {
  if (!board || typeof board !== "object" || !("peer_hosts" in board)) return board;
  const { peer_hosts: _peers, ...rest } = board;
  return rest;
};
// Why nothing went to a ticket's agent on such a computer.
const awayWords = (verb, route) => `${verb}: ${hostState(route)}. It runs this ticket's agent.`;
// What a letter's record says it came back for, when the person asked.
const TAKEN_BACK = "Taken back.";
const KEPT_IN_CHAT = "Your message is in its chat.";
const attachmentKind = (items) =>
  items.every((p) => !p.name) ? "Pictures" : items.every((p) => p.name) ? "Files" : "Attachments";
// Words for an agent on a computer the seat removed (T-1628).
const REMOVED_WORDS = "the computer running the agent was removed from your seat";
// The build this browser last loaded from the relay (T-1866), for a page
// the worker's kept copy opens.
const BUILD_KEPT = "mesophon-build";
// This browser was told once where words for an away terminal go (T-881).
const AWAY_EXPLAINED = "mesophon-away-explained";
function awayExplained() {
  try {
    return localStorage.getItem(AWAY_EXPLAINED) === "1";
  } catch {
    return false;
  }
}
// A preference kept for the next load. Where storage refuses (a private
// window, a full quota) the choice still holds for this page.
function remember(key, value) {
  try {
    localStorage.setItem(key, value);
  } catch {
    /* In-memory choice still applies. */
  }
}
// What a host says of itself that a pairing keeps for when it is away
// (T-497): the pairing's field, and the feature that sets it.
const KEPT_FEATURES = {
  collects: "mailbox",
  starts: "start",
  notes: "notes",
  summarySubtasks: "summary_subtasks",
  filedPictures: "filed_pictures",
  mailPrompts: "mail_prompts",
  resumes: "resume",
  transcript: "transcript",
};
const sentContext = (item) => `sent:${item.id}`;
// A helper's wake names its session too (T-2109); neither id holds a colon.
const startContext = (ticket, session) => `start:${ticket}${session ? `:${session}` : ""}`;
// The tier a start or a prompt carries (T-643): a pick this ticket may make
// that is not already its own, and only to a host that takes one.
const tierPick = (store, ticket, tier) =>
  tier && tier !== ticket?.tier && store.tierChoices(ticket).some((t) => t.id === tier) ? tier : undefined;
const noteContext = (item) => `notew:${item.id}`;
// The longest line the host types into an agent's pane (T-1218), in UTF-8
// bytes: its `KEYS_TEXT_MAX_BYTES`.
export const KEYS_TEXT_MAX_BYTES = 512;
// How long a typed line's Enter waits behind the host's `edited` (T-1218):
// an Enter in the same burst as the text is swallowed as pasted content
// (measured on Claude Code 2.1.323: in one tmux call, behind 200 bytes),
// while one a separate call later (~5 ms) submits.
export const ENTER_AFTER_TEXT_MS = 150;
// How long a typed line holds the key bar's Send at most (T-1218): an
// answer that never comes (a socket gone quiet) frees it, as the
// connection's own ten-second silence does.
const TYPING_MAX_MS = 10000;
// A ticket's news lines this tab keeps (T-1245), the newest, per ticket.
const LINES_KEPT = 40;
// How long a line's button (an Undo, a Restore) is offered, as a toast's was.
const LINE_ACTION_MS = 6000;
// How often a page opened from the kept copy asks whether the relay is back.
const PROBE_MS = 5000;
// How long a lost connection goes unsaid in the header (T-2087).
const CALM_MS = 1000;
// How long a Send waits for a connection being remade before it queues.
const HOLD_MS = 3000;
// Away this long, a page's sockets are taken for dead: phones freeze pages
// well within it.
const LONG_AWAY_MS = 30000;
// Opened from the home screen, not a browser tab.
const standalone = () =>
  matchMedia("(display-mode: standalone)").matches || navigator.standalone === true;
// iPhone and iPad Safari add to the home screen from the Share sheet only.
const appleTouch = () =>
  /iP(hone|ad|od)/.test(navigator.userAgent) ||
  (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
const emptyDraft = (board) => ({
  open: false,
  board,
  title: "",
  description: "",
  column: "",
  tags: [],
  error: "",
  replaces: undefined,
  // Pictures the details name (T-670), as a note's draft holds them.
  pictures: [],
  reading: 0,
  sending: "",
  // Sent with pictures while the terminal was away (T-705): it goes out,
  // live, when the terminal is back, unless the draft changes first.
  waiting: false,
});
// How long a picture that went up is counted on to be there still: the host
// lets one go ten minutes after its last piece.
const STAGED_MS = 9 * 60_000;
// A draft's held thumbnails, let go with the draft.
const dropThumbs = (draft) => {
  for (const p of draft?.pictures || []) p.thumb?.close?.();
};

export class Store {
  constructor(Browser) {
    this.Browser = Browser;
    this.listeners = new Set();
    this.version = 0;
    this.boards = new Map();
    this.sessions = new Sessions();
    this.sessions.onRetire = (operation) => this.retire(operation);
    this.live = false;
    // A live board lost its connection and is getting it back, what its host
    // could do when live, and until when the loss goes unsaid (T-2087).
    this.gap = false;
    this.liveFeatures = [];
    this.calmUntil = 0;
    this.held = new Set(); // composers whose Send waits for the board (T-2087)
    this.down = false; // the last attempt failed; retries keep that reading
    this.online = navigator.onLine !== false;
    // Until boot() knows whether a board is paired here, neither the
    // pairing page nor the board shows: a paired browser never flashes the
    // pairing page on a reload.
    this.screen = "boot";
    this.status = "Starting…";
    // The status words that only say how the link stands: the header's pill
    // says that, so the strip under it stays for everything else (T-1656).
    this.linkStatus = undefined;
    this.pairReady = false;
    this.pairCode = "";
    this.deviceName = "";
    this.detailOpen = false;
    this.sheetOpen = false;
    // The Settings dialog (T-548), opened from the sidebar's foot or the pill.
    this.settingsOpen = false;
    this.settingsPage = "";
    this.haptics = true;
    // The sidebar's board picker (T-510), open under the board's name.
    this.boardMenuOpen = false;
    // The board a Forget press in that menu asks about (T-673).
    this.forgetting = undefined;
    // The first-prompt sheet a start opens (T-510): the ticket and the words.
    this.startAsk = undefined;
    // What the page wears (T-1208): "terminal" follows the board's theme,
    // "system" the device's appearance, else one of themes.js's.
    this.theme = "terminal";
    // The terminal's theme this device last wore (T-1219).
    this.lastWorn = "";
    // How tight the lists sit: "compact" or "comfortable" (T-1208).
    this.density = "compact";
    this.alertStatus = "";
    // Web Push enrollment, per-board groups, and offline pending clears (T-2097).
    this.push = {
      enabled: false,
      finishedTurns: false,
      hideDetails: false,
      subscriptionId: "",
      vapidKeyId: "",
      keyDigest: "",
      boards: {},
      pendingClears: [],
      pendingClearAll: false,
      clearBoard: "",
    };
    this.pushRelayState = "probing";
    this.pushInfo = undefined;
    this.pushBusy = false;
    this.pushNotice = "";
    this.pushTestState = undefined;
    this.macPushStates = new Map();
    this.macPushSyncing = new Map();
    this.relayPushOk = new Set();
    this.pushFails = new Map();
    this.pushClearFails = new Map();
    this.pushRetrying = false;
    this.pushBgConns = new Map();
    this._pushEpoch = 0;
    this._pushSyncActive = false;
    this._pushSyncQueued = null;
    this._lastPushRetryAt = 0;
    this._pushWriteSeq = 0;
    this._pushWriting = 0;
    this._pushLastWrite = undefined;
    this.allPushPeersLoaded = false;
    // The desktop sidebar folded to a rail of icons (T-506); app.js reads
    // the remembered choice in.
    this.rail = false;
    this.focus = null;
    this.outputKey = undefined;
    // The ticket page's output (T-626): the conversation (`chat`) or the
    // pane's screen (`raw`); app.js reads the remembered choice in.
    this.outputView = "chat";
    this.givenUp = new Map(); // computer key -> uploads there it can let go (T-2145)
    this.remembered = new Map(); // board id -> signature of the stored snapshot
    this.boardReads = new Map(); // board id -> in-flight restore token
    this.sent = new Sent();
    this.sentLoaded = new Set(); // boards whose stored Sent list is read
    this.composer = emptyDraft(undefined);
    this.starts = new Starts(); // agents this tab started (T-498)
    // Card edits waiting on the host (T-530), the title being written over
    // the ticket page's heading, and the column-and-tags sheet's ticket.
    this.edits = new Edits();
    this.renaming = undefined;
    this.cardSheet = undefined;
    this.editError = "";
    // Notes (T-532): what this browser read, per board, and the edits it
    // sent; the note open for reading ({ ticket, note }) and the edit sheet.
    this.noteBooks = new Map();
    // A crown's setup proposals as read (T-1573 S4), by `${board}:${hand}`:
    // `{revision, sheet}` or `{revision, refused}`; and the reads in flight,
    // each by the computer it went to, so that computer's loss frees it.
    this.handDrafts = new Map();
    this.proposals = new Map();
    this.proposalLoading = new Map();
    this.proposalOpen = undefined;
    this.proposalActions = new Map();
    this.proposalCards = new Map();
    this.noteMail = new NoteMail();
    this.notesLoaded = new Set(); // boards whose stored notes are read
    this.reading = undefined;
    this.noteDraft = undefined;
    // The pane the ticket page shows (T-701): { ticket, at }, 0 the
    // transcript and n the nth note; none, and the page picks.
    this.pane = undefined;
    this.toast = undefined;
    this.toastId = 0;
    // A ticket's news as lines in its conversation (T-1245): board id →
    // ticket id → lines, oldest first. In this tab only, until a reload.
    this.lines = new Map();
    this.lineId = 0;
    this.unsentId = 0;
    this.depositing = new Set(); // ids handed to the mailbox socket, unanswered
    // Words for agents sealed while the terminal is away (T-881), and the
    // sheet that says so before the first one goes ({ ticket }).
    this.promptMail = new PromptMail();
    this.promptsLoaded = new Map(); // boards whose stored letters are read
    this.awayAsk = undefined;
    // The shelf (T-698): the boards this away spell asked the relay about.
    this.peeks = new Peeks();
    // True when this page came from the service worker's kept copy (T-497):
    // no socket opens, and the relay's own page replaces it when it can.
    this.kept = false;
    // Home screen (T-497): the browser's own install prompt when it offers
    // one, and whether this page already runs from the home screen.
    this.install = { prompt: undefined, standalone: standalone(), apple: appleTouch() };
    // The board's other computers (T-1618): one connection each beside the
    // paired one (`base`), and what each last said. `peerLists` is what the
    // paired computer named, per board; `peersLoaded` the boards read back.
    this.cluster = new Cluster((key) => this.makePeer(key));
    this.peerLists = new Map();
    this.peersLoaded = new Set();
    // The boards whose read has settled (T-1628): until then, the computers
    // a board is on are not known.
    this.peersRead = new Set();
    // Per board, the computers dropped for good (T-1628): control boards
    // and devices, each board's own.
    this.revokedPeers = new Map();
    // The computer a start goes to when several are awake (sticky).
    this.startOn = undefined;
    this.askings = new Set();
  }
  get asking() {
    return [...this.askings].at(-1);
  }
  rejectAsks(conn = undefined) {
    for (const item of [...this.askings])
      if (!conn || item.conn === conn) {
        this.askings.delete(item);
        item.reject(new Error("the connection dropped"));
      }
  }
  // The connection the board speaks over: the paired computer's, or while it
  // is away and another of the board's computers is awake, that one's.
  get connection() {
    return this.cluster?.lead ? this.cluster.lead(this.base) : this.base;
  }
  set connection(c) {
    this.base = c;
  }
  // Every computer's connection, the board's own first.
  get connections() {
    if (!this.cluster || this.cluster.size <= 1) return this.connection ? [this.connection] : [];
    const all = [...this.cluster.hosts.values()].map((h) => h.conn).filter(Boolean);
    return [this.connection, ...all.filter((c) => c !== this.connection)];
  }
  // Where a ticket's live action goes (T-1618): the computer its session
  // runs on, else the board's own. A holder out of reach (T-1630) is
  // nowhere, never the board's own.
  via(id) {
    const route = this.routeOf(id);
    return route?.unreachable ? NOWHERE : route?.conn || this.connection;
  }
  // The cluster's route for a ticket, told the board's card and the names
  // this page kept of the seat (T-1630): a board remembered, shelved or
  // switched back to holds the card's holder before any computer's answer.
  routeOf(id, card = this.board?.tickets?.find((t) => t.id === id)) {
    return this.cluster?.route(id, card, (device) => this.peerName(device), this.board?.receivedAt || 0);
  }
  // A seat computer's name as the paired one last listed it.
  peerName(device) {
    const p = (this.peerLists.get(this.active?.pin.board) || []).find((x) => typeof x?.device === "string" && x.device.toLowerCase() === device);
    return p?.name;
  }
  // The ticket's session is held on a computer this page has no way to
  // reach (T-1630): its route, so nothing goes to another computer instead.
  holderAway(ticket) {
    const route = ticket && this.routeOf(ticket.id, ticket);
    return route?.unreachable ? route : undefined;
  }
  // The ticket's session is on a computer that is asleep: its name, so the
  // page says so rather than sending the words to another computer.
  ownerAsleep(ticket) {
    const route = ticket && this.routeOf(ticket.id, ticket);
    return route?.asleep ? route : undefined;
  }
  // Whether the ticket's own computer is live, for what only it can do.
  hostLive(ticket) {
    return this.live && !this.ownerAsleep(ticket);
  }
  // What the board draws (T-2087), as `live` is what it may do: a board that
  // was live keeps its layout while its connection is remade, its buttons
  // off, and changes only once the terminal is known to be away.
  get steady() {
    return this.live || (!!this.gap && this.link === "connecting" && !this.terminalAway && !this.board?.cached);
  }
  // Whether what is out of reach is this phone's side, the network or the
  // relay, so no words blame the computer (T-1906).
  get noSignal() {
    return !this.online || ["nonet", "relay"].includes(this.link);
  }
  // What an unread part of the page needs, and when what waits goes on.
  get needs() {
    return this.noSignal ? "a connection" : "your terminal";
  }
  get whenBack() {
    return !this.noSignal ? "when your terminal is back" : this.link === "relay" ? "when the relay is back" : "when you’re back online";
  }
  // A connection just lost and not yet worth a word: most are back within
  // the second, and a header that says so only flickers.
  get calm() {
    return !this.live && this.steady && (document.hidden || Date.now() < this.calmUntil);
  }
  keepCalm() {
    this.calmUntil = Date.now() + CALM_MS;
    clearTimeout(this.calmTimer);
    this.calmTimer = setTimeout(() => this.emit(), CALM_MS);
  }
  // Whether the board's host has `feature`: as it says, or as it said when
  // it was last live, for what is drawn while the connection is remade.
  hostSaid(feature) {
    return !!(this.live ? this.connection?.features : this.steady ? this.liveFeatures : undefined)?.includes(feature);
  }
  hostSteady(ticket) {
    return this.steady && !this.ownerAsleep(ticket);
  }
  subscribe(fn) {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }
  // The theme the page wears (T-1208): the board's own while it follows the
  // terminal, so a new board's snapshot repaints the page. Before a board
  // says one, the terminal's theme this device last wore (T-1219), so a
  // load does not flash the device's appearance first.
  get worn() {
    return wornTheme(this.theme, this.board?.terminalTheme || this.lastWorn);
  }
  emit() {
    // The chip said an outage, until the board is live again (T-2122).
    if (this.live) this.outSaid = false;
    else if (this.terminalAway || ["nonet", "relay", "asleep"].includes(this.link)) this.outSaid = true;
    const worn = this.worn;
    if (document.documentElement.dataset.theme !== worn) document.documentElement.dataset.theme = worn;
    // The browser's bar wears it too (T-1208).
    if (this.barWorn !== worn) paintBar(document, (this.barWorn = worn));
    const terminal = this.board?.terminalTheme;
    if (this.theme === "terminal" && terminal && terminal !== this.lastWorn) {
      this.lastWorn = terminal;
      remember("mesophon-worn", terminal);
    }
    this.version++;
    for (const fn of this.listeners) fn();
  }
  sync() {
    this.settleStops();
    const board = this.active?.pin.board;
    const current = this.board?.current;
    this.reconcileSelectedAgent(board, current);
    const helper = current && this.viewingHelper(current) ? this.activeAgent(current) : undefined;
    this.entry =
      this.board && this.active && current
        ? helper
          ? this.sessions.get(board, current, helper.session, { helper: true })
          : this.sessions.get(board, current)
        : undefined;
    if (helper && this.entry) this.entry.who = helperSnapshot(helper);
    // Back to live, there is nothing left to queue for later (T-1906).
    if (this.awayAsk && (this.live || this.awayAsk.entry !== this.entry)) this.awayAsk = undefined;
    this.visitHands();
    this.emit();
  }
  entryFor(ticket, session = undefined) {
    if (!this.active || !ticket) return undefined;
    if (session && ticket.agent?.session !== session)
      return this.sessions.get(this.active.pin.board, ticket, session, { helper: true });
    if (!session && this.viewingHelper(ticket)) {
      const h = this.activeAgent(ticket);
      return h ? this.sessions.get(this.active.pin.board, ticket, h.session, { helper: true }) : undefined;
    }
    return this.sessions.get(this.active.pin.board, ticket);
  }
  reconcileSelectedAgent(board = this.active?.pin.board, ticket = this.board?.current) {
    if (!board || !ticket) return;
    if (this.pendingLink) {
      if (this.pendingLink.board !== board) {
        this.pendingLink = undefined;
      } else if (this.pendingLink.ticket === ticket.id) {
        const want = this.pendingLink.session;
        if (!want) {
          if (!this.pendingLink.awaitLive && !this.board?.cached) this.pendingLink = undefined;
        } else {
          const prev = this.selectedAgent;
          const h = ticket.helpers?.find((x) => x.session === want);
          if (h) {
            this.pendingLink = undefined;
            this.selectedAgent = {
              board,
              ticket: ticket.id,
              main: false,
              session: h.session,
              snapshot: { name: h.name, tier: h.tier, crown_started: !!h.crown_started, provider: h.provider, session: h.session },
            };
            if (prev?.session !== h.session || prev?.main !== false) {
              this.ticketDetail = this.detailAsked = undefined;
              this.outputKey = undefined;
            }
            if (this.outputView === "raw") {
              this.outputView = "chat";
              remember("mesophon-view", "chat");
            }
            clearAlerts({ ticket: ticket.id, session: h.session, primary: false });
            return;
          }
          if (ticket.agent?.session === want) {
            this.pendingLink = undefined;
            this.selectedAgent = { board, ticket: ticket.id, main: true, session: want };
            if (prev?.session !== want || prev?.main !== true) {
              this.ticketDetail = this.detailAsked = undefined;
              this.outputKey = undefined;
            }
            clearAlerts({ ticket: ticket.id, session: want, primary: true });
            return;
          }
          if (!this.pendingLink.awaitLive && !this.board?.cached) this.pendingLink = undefined;
        }
      } else if (!this.pendingLink.awaitLive && !this.board?.cached) {
        this.pendingLink = undefined;
      }
    }
    const sel = this.selectedAgent;
    if (sel && sel.board === board && sel.ticket === ticket.id) {
      if (!sel.main && sel.session) {
        const live = ticket.helpers?.find((h) => h.session === sel.session);
        if (live) {
          sel.snapshot = helperSnapshot(live);
        }
        return;
      }
      if (sel.main && !ticket.agent && ticket.helpers?.length) {
        const first = orderedHelpers(ticket.helpers)[0];
        this.selectedAgent = {
          board,
          ticket: ticket.id,
          main: false,
          session: first.session,
          snapshot: helperSnapshot(first),
        };
      }
      return;
    }
    if (ticket.agent || !ticket.helpers?.length) {
      this.selectedAgent = { board, ticket: ticket.id, main: true, session: ticket.agent?.session };
    } else {
      const first = orderedHelpers(ticket.helpers)[0];
      this.selectedAgent = {
        board,
        ticket: ticket.id,
        main: false,
        session: first.session,
        snapshot: helperSnapshot(first),
      };
    }
  }
  viewingHelper(ticket = this.currentTicket) {
    if (!ticket || !this.active) return false;
    const sel = this.selectedAgent;
    if (sel && sel.board === this.active.pin.board && sel.ticket === ticket.id) return !sel.main;
    return !ticket.agent && !!ticket.helpers?.length;
  }
  viewingGoneHelper(ticket = this.currentTicket) {
    if (!this.viewingHelper(ticket)) return undefined;
    const sel = this.selectedAgent;
    if (!sel?.session || ticket.helpers?.some((h) => h.session === sel.session)) return undefined;
    return sel.snapshot ? { ...sel.snapshot, state: "gone", gone: true, promptable: false } : undefined;
  }
  activeAgent(ticket = this.currentTicket) {
    if (!ticket) return undefined;
    if (!this.viewingHelper(ticket)) return ticket.agent;
    const sel = this.selectedAgent;
    if (sel?.board === this.active?.pin.board && sel.ticket === ticket.id && sel.session) {
      return ticket.helpers?.find((h) => h.session === sel.session) || this.viewingGoneHelper(ticket);
    }
    return orderedHelpers(ticket.helpers || [])[0];
  }
  // Helpers no longer on the card whose unsent words this page still holds
  // (T-2109): the words stay under their name, to be read and copied.
  keptHelpers(ticket) {
    return [...this.sessions.entries.values()]
      .filter((e) => e.helper && e.who && e.board === this.active?.pin.board && e.ticket === ticket.id &&
        !ticket.helpers?.some((h) => h.session === e.session) && (e.draft.trim() || e.returned || e.pictures.length || strandedOf(e).length))
      .map((e) => ({ ...e.who, state: "gone", gone: true, promptable: false }));
  }
  // The card as the agent on screen reads it: the ticket itself for its main
  // agent, and the same shape for a helper.
  seatOf(ticket = this.currentTicket) {
    return ticket && this.viewingHelper(ticket) ? helperSeat(ticket, this.activeAgent(ticket)) : ticket;
  }
  // The same for the agent an entry was written to, on screen or not.
  seatFor(entry, ticket) {
    return ticket && entry?.helper ? helperSeat(ticket, ticket.helpers?.find((h) => h.session === entry.session)) : ticket;
  }
  // Whether the ticket's computer takes words for helpers (T-2109): what it
  // says while live, what it last said while it is away.
  helperWrites(ticket) {
    if (!ticket || !this.active || !this.boardAllows("prompt")) return false;
    const route = this.routeOf(ticket.id, ticket);
    if (route?.unreachable) return false;
    const key = route?.key || this.active.pin.board;
    const conn = this.outcomeHost(key);
    return conn?.online ? !!conn.features?.includes("helper_writes_v1") : !!this.active.helperHosts?.[key];
  }
  // Why the helper on screen takes no words from here, or "".
  helperShut(ticket = this.currentTicket) {
    const agent = this.activeAgent(ticket);
    if (!agent || agent.gone) return "gone";
    if (!this.helperWrites(ticket)) return "prompt at your terminal";
    if (agent.blocked) return agent.blocked;
    return ["exited", "failed"].includes(agent.state) ? "bring it back at your terminal" : "";
  }
  switcherAgents(ticket = this.currentTicket) {
    if (!ticket) return [];
    const helpers = orderedHelpers(ticket.helpers || []);
    const viewed = this.viewingGoneHelper(ticket);
    const kept = this.keptHelpers(ticket);
    const gone = viewed && !kept.some((h) => h.session === viewed.session) ? [...kept, viewed] : kept;
    if (!helpers.length && !(ticket.helpers_omitted > 0) && !gone.length) return [];
    const items = [];
    if (ticket.agent) items.push({ main: true, session: ticket.agent.session, agent: ticket.agent });
    for (const h of helpers) items.push({ main: false, session: h.session, agent: h });
    for (const h of gone) items.push({ main: false, session: h.session, agent: h });
    return items;
  }
  selectAgent(ticketId, session, main = false) {
    const board = this.active?.pin.board;
    const ticket = this.board?.tickets.find((t) => t.id === ticketId);
    if (!board || !ticket) return;
    this.pendingLink = undefined;
    if (main || (ticket.agent && ticket.agent.session === session && !ticket.helpers?.some((h) => h.session === session))) {
      this.selectedAgent = { board, ticket: ticket.id, main: true, session: ticket.agent?.session };
    } else {
      const h = ticket.helpers?.find((x) => x.session === session) ||
        (this.selectedAgent?.session === session ? this.selectedAgent.snapshot : undefined) ||
        this.keptHelpers(ticket).find((x) => x.session === session);
      if (!h) return;
      this.selectedAgent = {
        board,
        ticket: ticket.id,
        main: false,
        session: h.session,
        snapshot: helperSnapshot(h),
      };
    }
    if (this.viewingHelper(ticket) && this.outputView === "raw") {
      this.outputView = "chat";
      remember("mesophon-view", "chat");
    }
    clearAlerts({
      ticket: ticket.id,
      session: this.selectedAgent?.session,
      primary: !!this.selectedAgent?.main,
    });
    this.ticketDetail = this.detailAsked = undefined;
    this.outputKey = undefined;
    this.sync();
    this.loadTicketDetail();
    this.preview();
    this.foreground();
  }
  // What the header's status pill says.
  // A retry whose last attempt got past the relay and was still closed: the
  // terminal, or its grant, is what is out of reach (T-1219).
  get terminalAway() {
    return this.phase === "reconnecting" && !!this.connection?.relayReached && !!this.connection?.misses;
  }
  get link() {
    // The kept copy loads when the relay's page did not come in time.
    if (this.kept) return this.online ? "relay" : "nonet";
    if (this.live) return "live";
    if (!this.online) return "nonet";
    // A retry is still connecting until it fails too (T-706).
    if (this.down && this.connection?.sure) return this.connection.relayReached ? "asleep" : "relay";
    return "connecting";
  }
  save() {
    return this.storage.save(this.identity);
  }
  persist() {
    this.save().catch(() => {
      this.status = "Could not save browser preferences. They may be lost on reload.";
      this.emit();
    });
  }

  // ---- remembered board ------------------------------------------------
  rememberBoard(id = this.active?.pin.board, { holders = false } = {}) {
    const board = this.boards.get(id);
    // A board from the shelf (T-698) is the terminal's, as of when it wrote
    // it. Wait for the saved board's timestamp before writing the shelf.
    // A remembered board is written again only when another memory gave it
    // a newer holder (`holders`, T-1663).
    if (!board || (board.cached && !(board.shelved || holders))) return;
    // While the saved board is read, a newer holder is owed a write
    // (T-1667): `restoreBoard` makes it once the read lands.
    if (board.cached && this.boardReads.has(id)) {
      if (holders) (this.owedHolders ||= new Set()).add(id);
      return;
    }
    const snapshot = board.snapshot();
    const signature = JSON.stringify(snapshot);
    if (this.remembered.get(id) === signature) return;
    this.remembered.set(id, signature);
    this.storage
      .saveBoard(id, { snapshot, savedAt: board.receivedAt })
      .catch(() => this.remembered.delete(id));
  }
  async restoreBoard(chosen) {
    const id = chosen.pin.board;
    if (this.boardReads.has(id)) return;
    const read = Symbol();
    this.boardReads.set(id, read);
    let saved;
    try {
      saved = await this.storage.readBoard(id);
    } catch {
      // The shelf can stand on its own when the saved board cannot be read.
    }
    if (this.boardReads.get(id) !== read) return;
    this.boardReads.delete(id);
    const owed = !!this.owedHolders?.delete(id);
    // A live answer wins. An offline board, including one from the shelf,
    // gives way to a newer saved board (T-1654).
    const held = this.boards.get(id);
    let holders = false;
    if (saved?.snapshot && (!held || (held.cached && (saved.savedAt || 0) > (held.receivedAt || 0)))) {
      const board = held || this.makeBoard(chosen.selected, this.active === chosen);
      if (this.active === chosen && this.pendingMode) {
        board.mode = this.pendingMode;
        this.pendingMode = undefined;
      }
      holders = board.update(saved.snapshot, { cached: true, at: saved.savedAt });
      if (this.pendingLink?.board === id && board.tickets.some((t) => t.id === this.pendingLink.ticket)) {
        board.selected = this.pendingLink.ticket;
      }
      this.boards.set(id, board);
      this.settleStops(id, board);
      if (this.active === chosen) this.board = board;
    } else if (saved?.snapshot && held?.cached) {
      // An older saved board can still name a ticket's newer holder (T-1663).
      holders = held.keepNewerHolders(saved.snapshot.tickets, saved.savedAt || 0, ledgerOf(saved.snapshot));
    } else if (saved?.snapshot && held && !held.cached) {
      held.keepClaims(saved.snapshot.tickets, saved.savedAt || 0, ledgerOf(saved.snapshot));
      // A saved shelf whose daemon clock ran ahead of this browser's must not
      // outdate a live board already answering on this page (T-1682).
      if ((saved.savedAt || 0) >= (held.receivedAt || 0)) {
        const bumped = this.nextLiveAt(id, saved.savedAt);
        held.receivedAt = bumped;
        if (this.active === chosen) this.bumpLiveHosts(chosen, bumped);
        else {
          for (const t of held.tickets) {
            if (isMoment(t.holder_at) && t.holder_at < bumped) t.holder_at = bumped;
            if (isMoment(t.seat_at) && t.seat_at < bumped) t.seat_at = bumped;
            if (isMoment(t.workspace_at) && t.workspace_at < bumped) t.workspace_at = bumped;
          }
        }
        this.remembered.delete(id);
        this.rememberBoard(id);
        if (this.peersKnown(id)) this.persistPeers(id);
      }
    }
    if (held?.shelved || holders || owed) this.rememberBoard(id, { holders: holders || owed });
    if (this.active === chosen && this.board?.cached) this.sync();
  }
  forgetRemembered(board) {
    this.peerLists.delete(board);
    this.pendingShelfPeers?.delete(board);
    this.pendingShelfHost?.delete(board);
    this.peerRosterAt?.delete(board);
    this.peerShelfAt?.delete(board);
    this.liveClock?.delete(board);
    this.peersLoaded.delete(board);
    this.peersRead.delete(board);
    this.peersOwed?.delete(board);
    this.peerReads?.delete(board);
    this.revokedPeers.delete(board);
    this.peerSigs?.delete(board);
    this.boardReads.delete(board);
    this.owedHolders?.delete(board);
    this.remembered.delete(board);
    this.peeks.again(board);
    for (const [slot, write] of this.operations || [])
      if (write.board === board || write.host === board) this.operations.delete(slot);
    this.sent.purge(board);
    this.sentLoaded.delete(board);
    this.noteBooks.delete(board);
    for (const map of [this.proposals, this.proposalLoading])
      for (const key of [...map.keys()]) if (key.startsWith(`${board}:`)) map.delete(key);
    for (const [key, st] of this.proposalActions || [])
      if (st.board === board || st.host === board) this.proposalActions.delete(key);
    for (const [key, st] of this.proposalCards || [])
      if (st.board === board || st.host === board) this.proposalCards.delete(key);
    if (this.proposalOpen?.board === board) this.proposalOpen = undefined;
    this.noteMail.purge(board);
    this.notesLoaded.delete(board);
    this.clearPrompts(board);
    if (this.noteDraft?.board === board) this.noteDraft = undefined;
    this.reading = undefined;
    return this.storage?.dropBoards(board).catch(() => {});
  }
  get sentCount() {
    const board = this.active?.pin.board;
    return this.sent.forBoard(board).length + this.promptMail.forBoard(board).length;
  }
  get unsettledCount() {
    const board = this.active?.pin.board;
    return this.sent.unsettled(board) + this.promptMail.forBoard(board).length;
  }
  async restoreSent(board) {
    if (!board || this.sentLoaded.has(board)) return;
    this.sentLoaded.add(board);
    let saved;
    try {
      saved = await this.storage.readSent(board);
    } catch {
      return;
    }
    // A revoke or forget while the read was out wins over what it found.
    if (!this.sentLoaded.has(board)) return;
    this.sent.restore(board, saved?.items);
    if (this.active?.pin.board === board && this.connection?.online) this.receipts();
    this.emit();
  }
  persistSent(board = this.active?.pin.board) {
    if (!board || !this.storage) return;
    this.storage.saveSent(board, { items: this.sent.stored(board) }).catch(() => {
      this.status = "Could not save the Sent list. It may be lost on reload.";
      this.emit();
    });
  }

  noteBook(board = this.active?.pin.board) {
    let book = this.noteBooks.get(board);
    if (!book) this.noteBooks.set(board, (book = new NoteBook()));
    return book;
  }
  async restoreNotes(board) {
    if (!board || this.notesLoaded.has(board)) return;
    this.notesLoaded.add(board);
    let saved;
    try {
      saved = await this.storage.readNotes(board);
    } catch {
      return;
    }
    if (!this.notesLoaded.has(board)) return;
    this.noteBook(board).restore(saved?.tickets);
    this.noteMail.restore(board, saved?.outbox);
    if (this.active?.pin.board === board && this.connection?.online) this.receipts();
    if (this.active?.pin.board === board && this.mailbox?.ready) this.mailReady({ peekAgain: false });
    this.emit();
  }
  persistNotes(board = this.active?.pin.board) {
    if (!board || !this.storage) return;
    this.storage
      .saveNotes(board, { tickets: this.noteBook(board).stored(), outbox: this.noteMail.stored(board) })
      .catch(() => {
        this.status = "Could not save notes in this browser. They may be lost on reload.";
        this.emit();
      });
  }

  clearPrompts(board) {
    for (const entry of this.held) if (entry.board === board) this.release(entry);
    if (this.awayAsk?.entry?.board === board) this.awayAsk = undefined;
    if (this.startAsk?.entry?.board === board) this.startAsk = undefined;
    this.promptMail.purge(board);
    this.promptsLoaded.delete(board);
    this.sessions.purge(board);
    this.starts.purge(board);
    for (const [slot, write] of this.operations || [])
      if (write.board === board) this.operations.delete(slot);
    if (this.entry?.board === board) this.entry = undefined;
  }
  async restorePrompts(board) {
    if (!board) return;
    const grant = this.active?.pin.grant;
    const previous = this.promptsLoaded.get(board);
    if (previous) {
      if (previous.grant === grant) return;
      this.clearPrompts(board);
    }
    const load = { grant };
    this.promptsLoaded.set(board, load);
    let saved;
    try {
      saved = await this.storage.readPrompts(board, grant);
    } catch {
      if (this.promptsLoaded.get(board) === load) this.promptsLoaded.delete(board);
      return;
    }
    if (this.promptsLoaded.get(board) !== load) return;
    if (saved === null) return this.checkPairings();
    this.promptMail.restore(board, saved?.items);
    for (const item of this.promptMail.forBoard(board)) item.grant ??= grant;
    if (this.active?.pin.board === board) {
      if (this.mailbox?.ready) this.mailReady({ peekAgain: false });
      this.restoreReturned();
      this.pollLetters(Date.now());
      for (const item of this.promptMail.forBoard(board)) if (landingLetter(item)) this.landWords(this.letterEntry(item));
    }
    this.sync();
  }
  persistPrompt(letter) {
    if (!this.storage?.savePrompts) return;
    const { board, id, grant } = letter;
    const item = this.promptMail.get(id) === letter ? this.promptMail.record(letter) : undefined;
    this.storage.savePrompts(board, grant, { id, item }).then(saved => {
      if (saved === null) return this.checkPairings();
    }).catch(() => {
      this.status = "Could not save your waiting messages in this browser. They may be lost on reload.";
      this.emit();
    });
  }

  // ---- navigation --------------------------------------------------------
  // On a phone the ticket is a screen of its own and the system's Back closes
  // it (T-667): every way it opens (a tap, a notification's link) leaves an
  // entry to go back from, or Back leaves the app. The page opens on the list
  // (T-742): a launch and a board switch keep the selection for the list's
  // pressed card and a wide screen's pane, and open no ticket. A reload keeps
  // `history.state`, so a closed ticket's entry is written over, or the next
  // tap would stack no entry and Back from the list would leave twice.
  detail(open, { replaceHistory = false, skipHistory = false } = {}) {
    if (open && !this.detailOpen) this.outputKey = undefined;
    this.detailOpen = open;
    if (!open) {
      this.needsOpen = false;
      this.focus = "row";
      this.ticketDetail = this.detailAsked = undefined;
      this.proposalOpen = undefined;
      if (this.selectedAgent && this.viewingGoneHelper(this.board?.current)) this.selectedAgent = undefined;
    }
    if (skipHistory) return;
    if (open && narrow() && !history.state?.detail) {
      if (replaceHistory) history.replaceState({ detail: true }, "");
      else history.pushState({ detail: true }, "");
    }
    if (!open && history.state?.detail) history.replaceState({ detail: false }, "");
  }
  select(id, detailOpts) {
    if (!this.board) return;
    const board = this.active?.pin.board;
    const ticket = this.board.tickets.find((t) => t.id === id);
    if (this.board.selected !== id || detailOpts?.session) {
      this.renaming = undefined;
      this.ticketDetail = this.detailAsked = undefined;
      this.proposalOpen = undefined;
      this.selectedAgent = undefined;
      this.outputKey = undefined;
    }
    if (!detailOpts?.keepPendingLink) {
      this.pendingLink = undefined;
    }
    if (detailOpts?.session && board) {
      const h = ticket?.helpers?.find((x) => x.session === detailOpts.session);
      if (h) {
        this.pendingLink = undefined;
        this.selectedAgent = {
          board,
          ticket: id,
          main: false,
          session: h.session,
          snapshot: { name: h.name, tier: h.tier, crown_started: !!h.crown_started, provider: h.provider, session: h.session },
        };
        if (this.outputView === "raw") {
          this.outputView = "chat";
          remember("mesophon-view", "chat");
        }
      } else if (ticket?.agent?.session === detailOpts.session) {
        this.pendingLink = undefined;
        this.selectedAgent = { board, ticket: id, main: true, session: ticket.agent.session };
      } else if (!this.pendingLink) {
        const hadInflight = this.connections.some((c) => c?.online && c.has("snapshot"));
        this.pendingLink = { board, ticket: id, session: detailOpts.session, detail: true, awaitLive: true, refreshAfterInflight: hadInflight };
      }
    }
    this.reading = undefined;
    this.pane = undefined;
    this.view = undefined;
    this.needsOpen = false;
    this.board.selected = id;
    this.active.selected = id;
    this.persist();
    this.detail(true, detailOpts);
    this.focus = "selection";
    this.sync();
    if (!this.awaitingPendingSession(id)) {
      clearAlerts({
        ticket: id,
        session: this.visibleSession(),
        primary: !this.viewingHelper(this.board?.current),
      });
    }
    this.loadTicketDetail();
    this.preview();
    this.foreground();
    this.loadNotes();
  }
  back() {
    this.reading = undefined;
    this.proposalOpen = undefined;
    this.pane = undefined;
    this.view = undefined;
    this.selectedAgent = undefined;
    this.pendingLink = undefined;
    if (history.state?.detail) history.back();
    else this.detail(false);
    this.focus = "row";
    this.sync();
    this.foreground();
  }
  popstate(state) {
    if (this._collapseLinkHistory) {
      const target = this._collapseLinkHistory;
      this._collapseLinkHistory = undefined;
      if (!target.detail) this.pendingLink = undefined;
      history.replaceState({ detail: target.detail }, "");
      if (this.detailOpen !== target.detail) {
        this.detail(target.detail, { skipHistory: true });
        this.sync();
        this.loadTicketDetail();
        this.foreground();
      }
      return;
    }
    if (!state?.detail) {
      this.selectedAgent = undefined;
      this.pendingLink = undefined;
    }
    this.detail(!!state?.detail);
    this.sync();
    this.loadTicketDetail();
    this.foreground();
  }
  makeBoard(selected, applyPending = true) {
    const board = new BoardState(selected);
    if (applyPending && this.pendingMode) {
      board.mode = this.pendingMode;
      this.pendingMode = undefined;
    }
    return board;
  }
  setMode(mode, sentId) {
    const toSent = narrow() && mode === "sent";
    const next = toSent ? "find" : mode;
    const target = sentId || true;
    if (!this.board) {
      this.pendingMode = next;
      if (toSent || sentId) this.scrollToSent = target;
      this.emit();
      return;
    }
    this.pendingMode = undefined;
    // A phone's search is Find's own (T-1208): its words leave with it, or
    // they would narrow an Inbox that shows no field to clear them in.
    // Sent lives under Find on a phone (T-2120): opening Sent clears Find's
    // search and scrolls to Sent from this phone (and the tapped receipt).
    if ((narrow() && this.board.mode === "find" && next !== "find") || toSent) this.board.search = "";
    if (toSent || sentId) this.scrollToSent = target;
    this.board.mode = next;
    // Wide screens show the board as columns; a card opens the side panel.
    if (!narrow()) this.detailOpen = false;
    this.loadTicketDetail();
    this.sync();
  }
  setSearch(value) {
    if (!this.board) return;
    this.board.search = value;
    this.board.scroll[this.board.mode] = 0;
    this.sync();
  }
  setColumn(column) {
    if (!this.board) return;
    this.board.column = column;
    this.board.scroll.board = 0;
    this.sync();
  }
  // A phone's swipe on the Board (T-624): the next or the previous column,
  // stopping at either end.
  stepColumn(step) {
    const columns = this.board?.columns || [];
    const next = columns[columns.indexOf(this.board?.column) + step];
    if (next !== undefined) this.setColumn(next);
  }
  openSheet(open) {
    this.sheetOpen = open;
    this.boardMenuOpen = false;
    this.forgetting = undefined;
    this.emit();
  }
  // Settings' own pages (T-1208): its rows, or the Theme picker.
  showSettingsPage(page) {
    this.settingsPage = page === "theme" ? "theme" : "";
    this.emit();
  }
  openSettings(open) {
    if (this.settingsOpen === open) return;
    this.settingsOpen = open;
    this.settingsPage = "";
    this.restartArmed = undefined;
    this.restartSaid = undefined;
    this.sheetOpen = false;
    this.boardMenuOpen = false;
    if (open) {
      this.restorePush();
      if (!this.kept) this.probePushInfo({ activeOpen: false });
    }
    this.emit();
  }
  openBoardMenu(open) {
    if (this.boardMenuOpen === open) return;
    this.boardMenuOpen = open;
    this.forgetting = undefined;
    this.emit();
  }
  askForget(board) {
    this.forgetting = board;
    this.emit();
  }
  // One paired board forgotten on this browser (T-673): its pairing and
  // everything kept for it go, and the others stay. Nothing tells its host,
  // which may be long gone; a live one still lists this browser until it is
  // revoked there.
  async forgetBoard(id) {
    this.forgetting = undefined;
    const initialChosen = this.identity?.boards.find((b) => b.pin.board === id);
    if (!initialChosen) return this.emit();
    const initialGroup = pairingsOf(this.identity.boards, initialChosen, this.peersFor);
    if (initialGroup.includes(this.active) && this.identity.boards.every((b) => initialGroup.includes(b))) {
      this.pairReady = false;
    }
    this.boardMenuOpen = false;
    this.emit();
    await this.pushLoaded;
    await this.restorePush();
    const chosen = this.identity?.boards.find((b) => b.pin.board === id);
    if (!chosen) {
      this.pairReady = true;
      return this.emit();
    }
    // A board on several computers is one row (T-1618): forgetting it lets
    // go of each pairing of it, and of every computer it named.
    const group = pairingsOf(this.identity.boards, chosen, this.peersFor);
    const shown = group.includes(this.active);
    if (shown && this.identity.boards.every((b) => group.includes(b))) {
      this.pairReady = false;
      this.emit();
    }
    const hadBoardPush = this.boardHasConfiguredPush(group);
    if (shown && hadBoardPush) await this.gracefulDisableLiveMacs();
    const cleanupPush = this.cleanupBoardPushOnExit(chosen, group, false);
    if (shown) {
      this.rejectAsks();
      this.cluster.stop(this.base);
      this.base.stop();
      this.stopMail();
      clearAlerts();
      this.live = false;
      this.active = this.board = this.entry = undefined;
      this.pendingLink = undefined;
      this.pendingMode = undefined;
      this.scrollToSent = false;
    }
    const drops = [];
    for (const b of group) {
      const at = b.pin.board;
      for (const [key, draft] of this.handDrafts || []) {
        if (draft.board === at || draft.host === at) this.handDrafts.delete(key);
      }
      for (const [key, st] of this.proposalActions || []) {
        if (st.board === at || st.host === at) this.proposalActions.delete(key);
      }
      for (const [key, st] of this.proposalCards || []) {
        if (st.board === at || st.host === at) this.proposalCards.delete(key);
      }
      this.sessions.purge(at);
      this.starts.purge(at);
      this.lines.delete(at);
      this.edits.purge(at);
      this.boards.delete(at);
      drops.push(this.forgetRemembered(at));
      if (this.composer.board === at) this.composer = emptyDraft(undefined);
      if (this.returnBoard === b) this.returnBoard = undefined;
      if (this.identity.lastBoard === at) this.identity.lastBoard = undefined;
    }
    const dropped = Promise.all(drops);
    this.identity.boards = this.identity.boards.filter((b) => !group.includes(b));
    this.boardMenuOpen = false;
    const name = chosen.title || "Paired board";
    try {
      await Promise.all([this.save(), dropped]);
      this.status = `Forgot ${name} on this browser.`;
    } catch {
      this.status = `Could not forget ${name}. Clear this site's browser storage.`;
    }
    if (shown) {
      const next = this.identity.boards.find((b) => !b.revoked) || this.identity.boards[0];
      if (next) return this.openBoard(next);
      this.showPairing();
      this.pairReady = true;
    }
    this.emit();
    await cleanupPush;
  }
  resolveBoardEntrySync(boardId) {
    if (!boardId) return undefined;
    const boards = this.identity?.boards || [];
    const direct = boards.find((b) => b.pin.board === boardId && !b.revoked);
    if (direct) return direct;
    return boards.find((b) =>
      !b.revoked &&
      this.peersFor(b).some((p) => p.pin?.board === boardId && !this.peerRevoked(p, b.pin.board)),
    );
  }
  async findStoredPeerBoard(boardId) {
    if (!boardId || typeof this.storage?.readPeers !== "function") return undefined;
    for (const b of this.identity?.boards || []) {
      if (b.revoked) continue;
      let saved;
      try {
        saved = await Promise.race([
          this.storage.readPeers(b.pin.board),
          new Promise((resolve) => setTimeout(resolve, 1500)),
        ]);
      } catch {
        saved = undefined;
      }
      if (!Array.isArray(saved?.peers)) continue;
      const revoked = new Set(Array.isArray(saved.revoked) ? saved.revoked : []);
      if (revoked.has(boardId)) continue;
      const hit = saved.peers.find(
        (p) =>
          p?.pin?.board === boardId &&
          !(typeof p.device === "string" && revoked.has(p.device.toLowerCase())),
      );
      if (hit) return b;
    }
    return undefined;
  }
  applyNavigateTicket(chosen, ticket, { fromLink = false, wasDetail = false, session = undefined } = {}) {
    if (!chosen) return;
    if (this.settingsOpen) this.openSettings(false);
    const phoneLink = fromLink && narrow();
    const collapseTo = (detail) => {
      if (phoneLink && typeof history.back === "function") {
        this._collapseLinkHistory = { detail };
        history.back();
      }
    };
    if (!ticket) {
      this.pendingLink = undefined;
      if (!this.showsBoard(chosen)) this.openBoard(chosen);
      else if (phoneLink && wasDetail) {
        this.detail(false, { skipHistory: true });
        this.sync();
      }
      if (phoneLink) collapseTo(false);
      return;
    }
    const baseOpts = phoneLink
      ? wasDetail
        ? { skipHistory: true }
        : { replaceHistory: true }
      : undefined;
    const liveCard =
      this.showsBoard(chosen) && this.live && !this.board?.cached
        ? this.board?.tickets.find((t) => t.id === ticket)
        : undefined;
    const alreadyPresent = !!liveCard && (!session || !!sessionAgent(liveCard, session));
    if (alreadyPresent) {
      this.pendingLink = undefined;
    } else {
      const hadInflight =
        this.showsBoard(chosen) && this.connections.some((c) => c?.online && c.has("snapshot"));
      this.pendingLink = {
        board: chosen.pin.board,
        ticket,
        session,
        detail: true,
        awaitLive: true,
        refreshAfterInflight: hadInflight,
      };
    }
    const detailOpts = {
      ...baseOpts,
      ...(session && { session }),
      ...(this.pendingLink && { keepPendingLink: true }),
    };
    chosen.selected = ticket;
    if (this.showsBoard(chosen)) {
      if (this.active) this.active.selected = ticket;
      if (this.board?.tickets.some((t) => t.id === ticket)) {
        this.select(ticket, detailOpts);
        if (this.pendingLink && this.live) this.refresh();
      } else {
        if (this.board) this.board.selected = ticket;
        this.persist();
        this.detail(true, baseOpts);
        this.sync();
        if (this.live) this.refresh();
      }
    } else {
      const held = this.boards.get(chosen.pin.board);
      if (held) held.selected = ticket;
      this.openBoard(chosen);
      this.detail(true, baseOpts);
      this.sync();
    }
    if (phoneLink && wasDetail) collapseTo(true);
  }
  navigateTicket(boardId, ticket, opts = undefined) {
    if (!boardId && ticket && this.active && !this.active.revoked) {
      this.applyNavigateTicket(this.active, ticket, opts);
      return;
    }
    const chosen = this.resolveBoardEntrySync(boardId);
    if (chosen) {
      this.applyNavigateTicket(chosen, ticket, opts);
      return;
    }
    if (!boardId || typeof this.storage?.readPeers !== "function") return;
    const token = (this._navToken = Symbol());
    return this.findStoredPeerBoard(boardId).then((found) => {
      if (this._navToken === token && found) this.applyNavigateTicket(found, ticket, opts);
    });
  }
  pageVisible() {
    return !document.hidden && (typeof document.hasFocus !== "function" || document.hasFocus());
  }
  ticketOnScreen() {
    return this.pageVisible() &&
      this.board?.current &&
      (!narrow() || this.detailOpen)
      ? this.board.current
      : null;
  }
  awaitingPendingSession(ticketId = undefined) {
    if (!this.pendingLink || !this.active || this.pendingLink.board !== this.active.pin.board) return false;
    if (ticketId && this.pendingLink.ticket !== ticketId) return false;
    const card = this.board?.tickets.find((t) => t.id === this.pendingLink.ticket);
    if (!card) return true;
    return !!(this.pendingLink.session && !sessionAgent(card, this.pendingLink.session));
  }
  visibleSession() {
    const current = this.ticketOnScreen();
    if (!current || this.awaitingPendingSession(current.id)) return null;
    const active = this.activeAgent(current);
    if (active?.gone) return null;
    return active?.session || null;
  }
  visibleTicket(conn = this.via(this.board?.current?.id)) {
    const current = this.ticketOnScreen();
    if (!current || this.awaitingPendingSession(current.id)) return null;
    if (this.viewingHelper(current)) {
      const active = this.activeAgent(current);
      if (active?.gone || !active?.session || !conn?.features?.includes("helper_alerts_v1")) return null;
    }
    return current.id;
  }

  // ---- host requests -----------------------------------------------------
  get currentTicket() {
    const card = this.board?.current;
    const detail = this.ticketDetail;
    if (!this.steady || !card || !detail || detail.board !== this.active?.pin.board) return card;
    if (detail.card !== card) {
      detail.card = card;
      const session = detail.session;
      const helper = session && card.agent?.session !== session
        ? card.helpers?.find((h) => h.session === session)
        : undefined;
      const omitted = helper ? (helper.detail_omitted || card.detail_omitted) : card.detail_omitted;
      detail.merged = omitted && detail.key === ticketDetailKey(card, session)
        ? withTicketDetail(card, detail.ticket) : card;
      // The detail stamp deliberately excludes activity. Match the ticket,
      // computer, session and turn independently. Never replace a board step
      // or carry the fallback across a snapshot that supplied its own.
      if (helper) {
        const fullH = detail.ticket.helpers?.find((h) => h.session === session);
        if (detail.preview && missingPreview(helper) && card.id === detail.ticket.id &&
            card.holder_device === detail.ticket.holder_device &&
            helper.since === fullH?.since && fullH?.state === "working") {
          const { doing, doing_row, live } = fullH;
          detail.merged = {
            ...detail.merged,
            helpers: detail.merged.helpers.map((h) => (h.session === session ? { ...h, doing, doing_row, live } : h)),
          };
        } else detail.preview = false;
      } else {
        const a = card.agent, full = detail.ticket.agent;
        if (detail.preview && missingPreview(a) && card.id === detail.ticket.id &&
            card.holder_device === detail.ticket.holder_device && a.session === full?.session &&
            a.since === full.since && full.state === "working") {
          const { doing, doing_row, live } = full;
          detail.merged = { ...detail.merged, agent: { ...detail.merged.agent, doing, doing_row, live } };
        } else detail.preview = false;
      }
    }
    return detail.merged;
  }
  get canLoadTicketDetail() {
    return this.live && !!this.connection?.features?.includes("ticket_detail");
  }
  clearPreview(keepLimit = false) {
    // Retire even an in-flight read. Its answer can still supply ordinary
    // stamped detail, but its activity belongs to the previous Chat visit.
    if (this.detailAsked?.nextPreview) {
      // A board can cross the preview budget in either direction on each
      // push. Receiving a step cancels the fallback without buying a read.
      if (keepLimit) this.detailAsked.preview = false;
      else this.detailAsked = undefined;
    }
    if (this.ticketDetail?.preview) {
      this.ticketDetail.preview = false;
      this.ticketDetail.card = undefined;
    }
  }
  loadTicketDetail(refreshPreview = true) {
    const board = this.active?.pin.board;
    const card = this.board?.current;
    const c = card ? this.via(card.id) : this.connection;
    const open = board && this.canLoadTicketDetail && card && !document.hidden && (!narrow() || this.detailOpen);
    const active = card ? this.activeAgent(card) : undefined;
    if (active?.gone) return;
    const scoped = c?.features?.includes("helper_agents_v1") && active?.session ? active.session : undefined;
    const chat = open && active?.state === "working" && c.features?.includes("ticket_detail") &&
      this.chatOnScreen(board, card.id);
    const activity = chat && missingPreview(active);
    if (!activity) this.clearPreview(chat);
    if (!open || c.has("ticket_detail")) return;
    // Read immediately on entry, then at most once per interval. A new
    // detail stamp can still require a read for the card's own fields.
    const preview = activity && refreshPreview && Date.now() >= (this.detailAsked?.nextPreview ?? 0);
    const omitted = this.viewingHelper(card) ? (!!active?.detail_omitted || !!card.detail_omitted) : !!card.detail_omitted;
    if (!preview && !omitted) return;
    const key = ticketDetailKey(card, scoped);
    if (!preview) {
      if (this.detailAsked?.board === board && this.detailAsked.key === key) return;
      if (this.ticketDetail?.board === board && this.ticketDetail.key === key) return;
    }
    const context = { board, key, session: scoped, preview: activity };
    if (activity) context.nextPreview = Date.now() + PREVIEW_INTERVAL_MS;
    if (c.request({ op: "ticket_detail", ticket: card.id, ...(scoped && { session: scoped }) }, context) !== undefined)
      this.detailAsked = context;
  }
  // The output's next ask: what the conversation gained since the last one,
  // or the pane's screen in the raw view and from a host with no transcript.
  preview() {
    const current = this.board?.current;
    const active = current ? this.activeAgent(current) : undefined;
    if (document.hidden || !active || active.gone || !this.entry) return;
    const c = this.via(current.id);
    if (this.chatShown) {
      if (!c.has("transcript"))
        c.request(
          { op: "transcript", ticket: current.id, session: active.session, ...tailAsk(this.entry.chatPendingTail || this.entry.chat) },
          this.entry.key,
        );
    } else if (!this.viewingHelper(current) && active.state !== "sleeping" && !c.has("preview"))
      c.request(
        { op: "preview", ticket: current.id, session: active.session },
        this.entry.key,
      );
  }
  // Does this host read the conversation (T-626)?
  // Away, a conversation this page holds still reads (T-698): one read
  // live before, or the shelf's newest page.
  get chatCapable() {
    return !!this.connection?.features?.includes("transcript") || (!this.live && (!!this.active?.transcript || !!this.entry?.chat));
  }
  // Away, the screen is the terminal's to show: the conversation held reads.
  get chatShown() {
    // No agent, a parked or a stopped one, a helper, or a terminal away has
    // no screen to show: the conversation does, so a tab that cannot be used
    // is never the selected one (T-1219, T-2108).
    return this.chatCapable && (this.outputView !== "raw" || !this.screenShown(this.board?.current));
  }
  // Whether a ticket's agent has a screen this page can show (T-1208).
  // Helpers never have a Terminal tab on the phone (T-2108).
  screenShown(ticket) {
    if (this.viewingHelper(ticket)) return false;
    return !!ticket?.agent && this.hostSteady(ticket) && !["sleeping", "exited", "stopping"].includes(ticket.agent.state);
  }
  // The page before the held part of the conversation, one ask at a time;
  // asked again once the ask in flight lands.
  older() {
    const entry = this.entry;
    const current = this.board?.current;
    const active = current ? this.activeAgent(current) : undefined;
    if (!entry?.chat || entry.chat.floor == null || entry.chatOlder || !active || active.gone || !this.hostLive(current)) return;
    const c = this.via(current.id);
    if (c.has("transcript")) {
      entry.chatWantsOlder = true;
      return;
    }
    entry.chatWantsOlder = false;
    const id = c.request(
      { op: "transcript", ticket: current.id, session: active.session, before: entry.chat.floor },
      entry.key,
    );
    if (id === undefined) return;
    entry.chatOlder = true;
    this.emit();
  }
  // `older`, from a render: after it.
  olderSoon() {
    queueMicrotask(() => this.older());
  }
  setOutputView(view) {
    if (this.outputView === view) return;
    this.outputView = view;
    remember("mesophon-view", view);
    this.loadTicketDetail();
    this.sync();
    this.preview();
  }
  foreground() {
    const visible = this.pageVisible();
    const session = this.visibleSession();
    for (const c of this.connections) {
      if (!c?.online) continue;
      const wp1 = c.features?.includes("web_push_v1");
      if (!c.features?.includes("awareness") && !wp1) continue;
      const ha1 = c.features?.includes("helper_alerts_v1");
      const ticket = this.visibleTicket(c);
      const body = {
        op: "foreground",
        ticket,
        ...(ha1 && ticket && session && { session }),
        ...(wp1 && { visible }),
      };
      const inflight = [...c.pending.values()].find((p) => p.body.op === "foreground");
      if (inflight) {
        c._foregroundWanted = JSON.stringify(inflight.body) !== JSON.stringify(body);
        continue;
      }
      c._foregroundWanted = false;
      c.request(body);
    }
    if (visible && this.live) this.clearSettledNotifications();
  }
  refresh() {
    for (const c of this.connections) if (!c.has("snapshot")) c.request({ op: "snapshot" });
  }
  // The mod may confirm a drop after the phone heard submitted. A Status
  // miss or refusal is about the lookup; only delivery/rejected on this
  // exact grant and command can give the words back.
  pollSubmitted(session, receipt, now) {
    // Its pictures are kept as long as it can still be refused (T-2143),
    // the last check's answer included.
    if (receipt.landed || (!receipt.checksLeft && now >= receipt.nextCheck)) {
      dropPictures(receipt);
      return;
    }
    if (!receipt.checksLeft || now < receipt.nextCheck || !this.online || document.hidden) return;
    const connection = () => this.cluster.host(receipt.host)?.conn ||
      (receipt.host === this.active?.pin.board ? this.base : undefined);
    const host = connection();
    if (!host || this.goneHost(receipt.host)) {
      receipt.checksLeft = 0;
      return;
    }
    if (!host.online) return;
    const pin = host.entry?.pin;
    const original = () => host.entry?.pin?.board === receipt.host &&
      host.entry.pin.grant === receipt.grant && host.incarnation === receipt.incarnation;
    if (!original()) {
      receipt.checksLeft = 0;
      return;
    }
    if ([...host.pending.values()].some(p => p.body.op === "status" && p.body.command === receipt.id)) return;
    const id = host.request({ op: "status", command: receipt.id }, reply => {
      if (receipt.landed || receipt.status !== "submitted" || host !== connection() ||
        this.goneHost(receipt.host) || !original()) return;
      if (reply.result !== "delivery" || reply.status === "unknown") {
        receipt.checksLeft = 0;
      } else if (reply.status === "rejected" && this.sessions.reply(session, reply, receipt.id, receipt.incarnation, pin)) {
        this.tell(session);
        this.sync();
      }
    });
    if (id !== undefined) {
      receipt.checksLeft--;
      receipt.nextCheck = now + LATE_STATUS_MS;
    }
  }
  // Callback writes have their own draft or attempt. The others outlive a
  // sheet or toast, so keep their slots until the command or its status
  // answers. No write is sent automatically on reconnect.
  write(conn, body, context, holder, detail) {
    if (!conn) return;
    const board = this.active?.pin.board;
    const host = conn.entry?.pin?.board ?? this.keyOf(conn);
    const grant = conn.entry?.pin?.grant ?? this.cluster?.host(host)?.pin?.grant ?? this.active?.pin.grant;
    const signature = JSON.stringify([board, host, grant, body, detail]);
    if (typeof context === "function") {
      const operation = operationFor(holder, signature);
      if (innerOperation.includes(body.op)) body.operation = operation;
      return conn.request(body, reply => {
        if (holder.operation !== operation) return;
        if (definitive(reply)) holder.signature = holder.operation = undefined;
        context(reply);
      }, operation);
    }

    const { op, ticket, session, note, hand, group } = body;
    const slot = JSON.stringify([board, host, grant, op, ticket, session, note, hand, group, detail]);
    this.operations ||= new Map();
    // Only replace the previous write if this one actually left.
    const previous = this.operations.get(slot);
    const write = { board, host, grant, ...previous };
    const operation = operationFor(write, signature);
    const command = conn.request(body, context, operation);
    if (command !== undefined) {
      write.incarnation = conn.incarnation;
      write.command = command;
      // A status poll for any alias may be the first to settle the write.
      write.commands = previous?.operation === operation ? previous.commands : new Set();
      write.commands.add(JSON.stringify([conn.incarnation, command, context]));
      this.operations.set(slot, write);
    }
    return command;
  }
  pendingWrite(host, incarnation, command, context) {
    const key = JSON.stringify([incarnation, command, context]);
    const grant = this.cluster?.host(host)?.pin?.grant ?? this.active?.pin.grant;
    for (const write of this.operations?.values() || [])
      if (write.board === this.active?.pin.board && write.host === host && write.grant === grant &&
          write.commands.has(key)) return write;
  }
  retire(operation) {
    if (!operation) return;
    for (const [slot, write] of this.operations || [])
      if (write.operation === operation) this.operations.delete(slot);
  }
  // Keep a live prompt in this tab, tied to the original entry and host.
  // Neither a moved ticket nor the new socket's command numbers identify it.
  trackPrompt(entry, c, id) {
    if (!c.features?.includes("delivery_outcome_v1")) return;
    const host = this.keyOf(c);
    const write = this.pendingWrite(host, c.incarnation, id, entry.key);
    if (write) Object.assign(entry.receipt, { operation: write.operation, host, grant: write.grant });
  }
  pollPrompt(entry, r, now) {
    if (!r.unresolved && r.status !== "submitted") return;
    if (r.status === "submitted" && (r.landed || !r.checksLeft)) {
      dropPictures(r);
      return;
    }
    const host = this.outcomeHost(r.host);
    if (!this.online || document.hidden || !host?.online || now < r.nextCheck) return;
    const pin = host.entry?.pin || this.pinOf(r.host);
    const settle = reply => {
      if (this.sessions.entries.get(entry.key) !== entry || this.outcomeHost(r.host) !== host) return;
      if (reply.result !== "delivery") reply = { result: "delivery", status: "unknown" };
      if (definitive(reply)) this.retire(r.operation);
      if (r.status === "submitted" && reply.status === "submitted") {
        if (--r.checksLeft === 0) dropPictures(r);
        return;
      }
      if (this.sessions.reply(entry, reply, r.id, r.incarnation, { board: r.host, grant: r.grant })) {
        this.tell(entry);
        this.sync();
      }
    };
    if (this.goneHost(r.host) || pin?.grant !== r.grant || !host.features?.includes("delivery_outcome_v1"))
      return settle({ result: "delivery", status: "unknown" });
    if ([...host.pending.values()].some(p => p.operation === r.operation ||
        (p.body.op === "status" && p.body.operation === r.operation))) return;
    r.nextCheck = now + LATE_STATUS_MS;
    host.request({ op: "status", operation: r.operation }, settle);
  }

  // The greeting belongs to one computer. Its letter can be answered
  // while only the mailbox socket is up.
  rememberOutcomes(key, conn) {
    if (!this.active || !conn) return;
    const hosts = this.active.deliveryHosts ||= {};
    const on = !!conn.features?.includes("delivery_outcome_v1");
    // And whether it takes words for helpers, read while it is away (T-2109).
    const helpers = this.active.helperHosts ||= {};
    const writes = !!conn.features?.includes("helper_writes_v1");
    if (hosts[key] !== on || !!helpers[key] !== writes) {
      hosts[key] = on;
      helpers[key] = writes;
      this.persist();
    }
    for (const entry of this.sessions.entries.values())
      for (const r of [entry.receipt, ...(entry.ghosts || [])])
        if (r?.operation && r.host === key) r.nextCheck = 0;
    for (const item of this.promptMail.forBoard(this.active.pin.board))
      if (this.mailHost(item) === key) item.nextCheck = 0;
  }
  outcomeHost(key) {
    return this.cluster.host(key)?.conn || (key === this.active?.pin.board ? this.base : undefined);
  }
  unansweredLetters(key) {
    for (const item of this.promptMail.forBoard(this.active?.pin.board))
      if (trackingLetter(item) && (!key || this.mailHost(item) === key)) item.unconfirmed = true;
  }
  pollLetters(now) {
    const board = this.active?.pin.board;
    for (const item of this.promptMail.forBoard(board)) {
      if (!trackingLetter(item) || !item.operation) continue;
      const key = this.mailHost(item);
      const host = this.outcomeHost(key);
      if (this.goneHost(key)) {
        this.letterOutcome(item, "unknown", now);
        continue;
      }
      if (!host?.online) {
        item.unconfirmed = true;
        continue;
      }
      if (now < item.nextCheck) continue;
      if (!host.features?.includes("delivery_outcome_v1") ||
          (item.hostGrant && (host.entry?.pin || this.pinOf(key))?.grant !== item.hostGrant)) {
        this.letterOutcome(item, "unknown", now);
        continue;
      }
      if ([...host.pending.values()].some(p => p.body.op === "status" && p.body.operation === item.operation)) continue;
      item.nextCheck = now + LATE_STATUS_MS;
      host.request({ op: "status", operation: item.operation }, reply => {
        if (this.promptMail.get(item.id) !== item || !trackingLetter(item) ||
            this.active?.pin.board !== board || host !== this.outcomeHost(key)) return;
        this.letterOutcome(item, reply.result === "delivery" ? reply.status : "unknown", now, reply.reason);
      });
    }
  }
  letterOutcome(item, status, now, reason) {
    const before = item.status;
    item.unconfirmed = false;
    if (status === "rejected") {
      this.failBack(item, reason || "the agent refused the message", true);
    } else if (status === "submitted") {
      item.submittedAt ??= now;
      item.status = status;
      this.landWords(this.letterEntry(item));
      if (now - item.submittedAt >= LATE_STATUS_MS * LATE_STATUS_LIMIT) this.promptMail.remove(item.id);
    } else if (trackingLetter({ status })) item.status = status;
    else item.status = "unknown";
    if (before !== item.status || !this.promptMail.get(item.id)) this.persistPrompt(item);
    this.sync();
  }

  receipts(now = Date.now()) {
    this.pollLetters(now);
    const c = this.connection;
    if (!c) return;
    for (const session of this.sessions.entries.values()) {
      if (session.board !== this.active?.pin.board) continue;
      // Asked of the computer the words went to (T-1618), once it is awake.
      const c = this.via(session.ticket);
      // The prompt's receipt and the answer's (T-568), each asked after
      // while no request about it is on its way.
      for (const receipt of [session.receipt, session.answer, ...(session.earlierAnswers || []), ...(session.ghosts || [])]) {
        if (receipt?.taken) continue;
        if (receipt?.operation) {
          this.pollPrompt(session, receipt, now);
          continue;
        }
        if (receipt?.status === "submitted") this.pollSubmitted(session, receipt, now);
        if (!receipt?.unresolved || ((c.nowhere || this.cluster.size > 1) && !c.online)) continue;
        if (receipt.incarnation !== c.incarnation) {
          this.retire(this.pendingWrite(receipt.host || this.keyOf(c), receipt.incarnation, receipt.id, session.key)?.operation);
          this.sessions.reply(session, { result: "delivery", status: "unknown" }, receipt.id, receipt.incarnation);
          this.tell(session);
        } else if (
          ![...c.pending.entries()].some(
            ([id, p]) =>
              p.context === session.key &&
              receiptOps.includes(p.body.op) &&
              (id === receipt.id || p.body.command === receipt.id),
          )
        ) {
          c.request({ op: "status", command: receipt.id }, session.key);
        }
      }
    }
    // A ticket sent before a drop or a reload: ask what became of it, once.
    // A restarted host kept no receipt, so its answer is unknown.
    // Each asked of the computer it went to (T-1618), once that one is awake.
    const follow = (items, context, settle) => {
      for (const item of items) {
        const at = (item.host && this.cluster.host(item.host)?.conn) || c;
        if (!at.online) continue;
        if (item.incarnation !== at.incarnation) {
          this.retire(this.pendingWrite(item.host || this.keyOf(at), item.incarnation, item.command, context(item))?.operation);
          settle(item, { result: "delivery", status: "unknown" });
        } else if (![...at.pending.values()].some((p) => p.context === context(item)))
          at.request({ op: "status", command: item.command }, context(item));
      }
    };
    const board = this.active?.pin.board;
    follow(this.sent.unresolved(board), sentContext, (item, reply) => this.onSentReply(item.id, reply));
    // A note saved over the live channel before a drop or a reload (T-532).
    follow(this.noteMail.unresolved(board), noteContext, (item, reply) => this.onNoteReply(item.id, reply));
    // A start is followed until its session runs: the host's receipt moves
    // on its own, so it is asked after on every tick until it settles.
    follow(this.starts.unresolved(board).filter((item) => !item.operation), (item) => startContext(item.ticket, item.session),
      (item, reply) => this.onStartReply(item.ticket, reply, item.session));
    this.pollWakes(board, now);

    // Edits lose their optimistic patch on disconnect and Tell has no
    // receipt row. Check anything the visible receipts didn't cover, only
    // on the original computer. A status miss must never announce "Told".
    for (const [slot, write] of this.operations || []) {
      if (write.board !== board) continue;
      const { host, operation, command } = write;
      if ([...this.sessions.entries.values()].some(e => e.receipt?.operation === operation) ||
          this.promptMail.items.some(i => i.operation === operation && trackingLetter(i)) ||
          this.starts.tracked(board).some(i => i.operation === operation)) continue;
      const at = this.cluster.host(host)?.conn || (host === board ? this.base : undefined);
      if (this.goneHost(host) || (!at && this.peersKnown(board)) || (at?.online && (at.incarnation !== write.incarnation ||
          (at.entry?.pin ?? this.pinOf(host))?.grant !== write.grant))) {
        this.operations.delete(slot);
        continue;
      }
      if (!at?.online || [...at.pending.values()].some(p =>
        p.operation === operation || (p.body.op === "status" && p.body.command === command))) continue;
      at.request({ op: "status", command }, reply => {
        if (definitive(reply)) this.retire(operation);
      });
    }
  }
  // A helper card belongs to its holder, which can have a different version
  // than the computer serving the rest of this board.
  helperAnswerBlock(ticket, agent) {
    const features = this.via(ticket.id)?.features;
    const card = agent.permission || agent.dialog;
    if (!card?.shown || !["helper_agents_v1", "answer_shown_v1", "helper_answers_v1", agent.permission ? "permission" : "dialog"]
      .every(word => features?.includes(word))) return "Answer this helper at your terminal.";
    return agent.blocked || agent.answer_blocked;
  }
  // A helper's wake can wait an hour behind another agent, across as many
  // connections (T-2109): asked after by its operation, on the computer it
  // went to, and answered with why it was dropped. Once its words went in
  // they are asked after as a prompt's are, for as long.
  pollWakes(board, now) {
    for (const item of this.starts.tracked(board)) {
      if (wakeSettling(item) && (!this.online || document.hidden || now < item.nextCheck)) continue;
      const host = this.outcomeHost(item.host);
      const settle = (reply) => {
        if (this.active?.pin.board !== board || this.starts.get(board, item.ticket, item.session) !== item) return;
        if (definitive(reply)) this.retire(item.operation);
        this.onStartReply(item.ticket, reply.result === "delivery" ? reply : { result: "delivery", status: "unknown" }, item.session);
      };
      const lost = this.goneHost(item.host) || (host?.online &&
        ((host.entry?.pin || this.pinOf(item.host))?.grant !== item.grant || !host.features?.includes("delivery_outcome_v1")));
      if (lost) settle({ result: "delivery", status: "unknown" });
      else if (host?.online && ![...host.pending.values()].some((p) => p.operation === item.operation ||
          (p.body.op === "status" && p.body.operation === item.operation))) {
        item.nextCheck = now + LATE_STATUS_MS;
        host.request({ op: "status", operation: item.operation }, settle);
      }
    }
  }
  // The row of a wake's own words is in the conversation: they are the
  // agent's, and nothing of the draft is kept for them.
  landWake(entry) {
    const item = entry.wake;
    if (!wakeSettling(item) || item.conversation == null || item.from == null) return;
    const receipt = { op: "prompt", status: "submitted", wireText: asPrompt(item.text), conversation: item.conversation, from: item.from };
    land({ receipt, chat: entry.chat, chatPendingTail: entry.chatPendingTail });
    if (receipt.landed) this.settleWake(item);
  }
  settleWake(item) {
    item.checksLeft = 0;
    dropPictures(item.sentDraft);
    delete item.sentDraft;
    this.retire(item.operation);
  }
  // Permission and dialog answers, bound to the exact ticket, session and card.
  sendInteraction(body, target) {
    const c = this.via(body.ticket);
    if (!this.live || !c.online || !c.features?.includes(body.op) || !target || answerBusy(target))
      return false;
    const current = this.currentTicket;
    const ticket = current?.id === body.ticket ? current : this.board?.tickets.find((t) => t.id === body.ticket);
    const agent = sessionAgent(ticket, body.session);
    if (target.helper || agent && agent !== ticket.agent) {
      const card = agent?.[body.op];
      if (!target.helper || target.session !== body.session || !card || this.helperAnswerBlock(ticket, agent) ||
          card.shown !== body.shown || card.request !== body.request) return false;
    }
    if (body.op === "dialog") body = { ...body, response: dialogResponse(body.response) };
    const record = nextAnswer(target, body);
    if (!record) return false;
    const id = this.write(c, body, target.key);
    if (id === undefined) return false;
    this.sessions.sent(target, id, c.incarnation, body.op, "", "", c.entry?.pin);
    record(target.answer);
    // What was answered (T-1219): the line says it, and the card marks the
    // option picked.
    target.answer.said = answerWords(agent, body);
    if (body.response?.answer === "choice") target.answer.pick = { card: cardKey(body), index: body.response.index };
    this.sync();
    return true;
  }

  // ---- starting an agent (T-498) --------------------------------------------
  // Whether this board's host starts agents from here, as it said when last
  // live: the button stays in place, disabled, while the terminal is away.
  get startsAgents() {
    return !!this.active?.starts && this.boardAllows("start");
  }
  get canStart() {
    return this.live && !!this.connection?.features?.includes("start") && this.boardAllows("start");
  }
  // Whether the board on screen takes `op` (T-1613): a viewer's board no
  // write, a joined board no agent, workspace or crown. No board yet, no
  // refusal: the host still says.
  boardAllows(op) {
    return this.board?.allows(op) !== false;
  }
  // Whether the live host takes a tier with a start or a prompt (T-643):
  // an older one would drop the peer on the field.
  get picksTiers() {
    return this.hostSaid("tiers");
  }
  // The tiers this ticket may pick here, or none when there is no choice.
  tierChoices(ticket) {
    const ring = this.picksTiers && ticket ? this.board?.tierRing(ticket) || [] : [];
    return ring.length > 1 ? ring : [];
  }
  startOf(ticket) {
    return ticket && this.active ? this.starts.get(this.active.pin.board, ticket.id) : undefined;
  }
  // The start or wake of the agent on screen: a helper's wake is its own.
  seatStart(ticket) {
    if (!this.viewingHelper(ticket)) return this.startOf(ticket);
    return this.starts.get(this.active.pin.board, ticket.id, this.activeAgent(ticket)?.session);
  }
  // The seat a start reaches (T-510): empty, or a parked agent it wakes.
  // A stopped agent's seat is free too (T-1208): a start there begins anew.
  startable(ticket) {
    return !!ticket && (!ticket.agent || ["sleeping", "exited"].includes(ticket.agent.state));
  }
  // The words come first (T-510), as at the desk's Shift+Enter field: a
  // sheet asks for the first turn, and a blank one is the ticket's own
  // title and description, or a plain wake.
  openStart(id) {
    const ticket = this.board?.tickets.find((t) => t.id === id);
    if (!this.startable(ticket) || !this.canStart || startWaiting(this.startOf(ticket))) return;
    this.startAsk = { ticket: id, entry: this.sessions.get(this.active.pin.board, ticket), text: "", tier: ticket.tier || "" };
    this.emit();
  }
  // The empty seat's button (T-2137): a start on the ticket's own title and
  // description, on the composer's tier. Words in the box stay there.
  startOnTitle(id) {
    const entry = this.entry;
    const ticket = this.board?.current;
    if (!entry || ticket?.id !== id || !this.pinned(entry, ticket)) return;
    this.showChat(id);
    if (this.startAgent(id, "", entry.tier)) entry.tier = undefined;
    this.sync();
  }
  closeStart() {
    if (!this.startAsk) return;
    this.startAsk = undefined;
    this.emit();
  }
  setStartText(text) {
    if (!this.startAsk) return;
    this.startAsk.text = text;
    this.emit();
  }
  setStartTier(tier) {
    if (!this.startAsk) return;
    this.startAsk.tier = tier;
    this.emit();
  }
  confirmStart() {
    const ask = this.startAsk;
    if (!ask) return;
    const ticket = this.board?.tickets.find(t => t.id === ask.ticket);
    if (!this.pinned(ask.entry, ticket)) return;
    this.startAsk = undefined;
    if (this.startAgent(ask.ticket, ask.text, ask.tier) && ask.entry.session && ask.text.trim())
      this.startOf(ticket).sentDraft = { entry: ask.entry, words: ask.text, pictures: [] };
  }
  // The host picks the provider from the ticket's tier; the words ride only
  // when there are any, so an older host, which knows no `prompt`, still
  // takes a blank start, and a tier only when it changes the ticket's.
  // Answers whether the request left (T-709): the composer clears its draft
  // only then.
  startAgent(id, text = "", tier = "", uploads = [], conn = undefined) {
    const board = this.active?.pin.board;
    const ticket = this.board?.tickets.find((t) => t.id === id);
    if (!board || !this.startable(ticket) || !this.canStart || startWaiting(this.startOf(ticket))) return false;
    const wakes = ticket.agent?.state === "sleeping";
    return this.launch(board, ticket, text, tier, uploads, {
      conn,
      op: "start",
      kind: wakes ? "wake" : "start",
      dropped: `Not started: the connection dropped. Try again ${this.whenBack}.`,
      saying: wakes ? `Waking the agent on ${ticket.key}…` : `Starting an agent on ${ticket.key}…`,
    });
  }
  // The one road a start, a wake and a resume leave by: the words, the tier
  // and the pictures ride only when there are any, and `extra` is what the
  // op names beside the ticket (a resume's session).
  // `helper` is the sleeping one a wake is for (T-2109), else the ticket's seat.
  launch(board, ticket, text, tier, uploads, { conn, op, extra = {}, kind, dropped, saying, helper }) {
    const id = ticket.id;
    const session = helper?.session;
    // A wake or a resume goes to the computer the session is on, and says so
    // when it sleeps; a fresh start to the computer picked (T-1618).
    const route = this.routeOf(id);
    if (route?.asleep) {
      this.say(awayWords("Not started", route), undefined, undefined, { ticket: id, session, err: true });
      this.emit();
      return false;
    }
    const c = conn || this.targetOf(ticket, op === "start");
    const prompt = text.trim();
    const pick = tierPick(this, ticket, tier);
    const command = this.write(c,
      { op, ticket: id, ...extra, ...(prompt ? { prompt } : {}), ...(pick ? { tier: pick } : {}),
        ...(uploads.length ? { uploads } : {}) },
      startContext(id, session), undefined, session || ticket.agent?.session,
    );
    if (command === undefined) {
      this.say(dropped, undefined, undefined, { ticket: id, session, err: true });
      this.emit();
      return false;
    }
    // Asleep again: whatever its last wake carried is past recall.
    const last = helper && this.starts.get(board, id, session);
    if (wakeSettling(last)) this.settleWake(last);
    const item = this.starts.sent(board, id, command, c.incarnation, ticket.key, kind,
      helper && { session, who: helperRecipient(helper) });
    if (this.cluster.size > 1) item.host = this.keyOf(c);
    if (helper) {
      item.text = prompt;
      item.words = !!prompt;
      item.host = this.keyOf(c);
      const write = c.features?.includes("delivery_outcome_v1") &&
        this.pendingWrite(item.host, c.incarnation, command, startContext(id, session));
      if (write) Object.assign(item, { operation: write.operation, grant: write.grant });
    }
    this.say(saying, "clock", undefined, { ticket: id, session, start: item });
    this.emit();
    return true;
  }
  // Whether the composer's press starts or wakes the agent (T-709): the
  // desk's Shift+Enter on an empty or a parked seat, from the same field a
  // live agent is messaged at. The words are the first turn; a blank field
  // is the start on the title, as the page's button is (T-1208).
  // Over a stopped agent (T-1208) the press resumes its conversation with
  // the words, on a host that resumes.
  composerStarts(ticket) {
    if (this.ownerAsleep(ticket)) return false;
    // A sleeping helper wakes on its own session (T-2109); one that ended
    // is brought back at the terminal, and none is ever started from here.
    if (this.viewingHelper(ticket))
      return this.activeAgent(ticket)?.state === "sleeping" && this.resumes && !this.helperShut(ticket);
    return (this.startsAgents && this.startable(ticket)) || (this.stopped(ticket) && this.resumes);
  }
  // A start asked from the field shows where its agent will speak (T-1208):
  // the conversation, whichever note or tab the words were typed under.
  showChat(ticketId) {
    const ticket = this.board?.tickets.find((t) => t.id === ticketId);
    if (!ticket || this.board.current?.id !== ticketId) return;
    if (this.viewOf(ticket) || this.paneAt(ticket) !== 0) this.showPane(ticketId, 0);
    if (this.chatCapable) this.setOutputView("chat");
  }
  // Whether the host resumed agents when last live, as `startsAgents`.
  get resumes() {
    return !!this.active?.resumes && this.boardAllows("resume");
  }
  // ---- the agent's own pane (T-1208) ---------------------------------------
  // Keys typed straight into the agent's pane: the Terminal tab's key bar,
  // its line, and Stop (Escape). Only an agent's session, never a shell:
  // the host refuses any other.
  get takesKeys() {
    return this.live && !!this.connection?.features?.includes("keys") && this.boardAllows("keys");
  }
  keysReach(ticket) {
    if (this.viewingHelper(ticket)) return false;
    const state = ticket?.agent?.state;
    return this.takesKeys && !!state && !["sleeping", "exited", "stopping"].includes(state) && !this.ownerAsleep(ticket);
  }
  // Whether the Terminal tab draws its keys: they stay, off, while the
  // connection is remade (T-2087).
  keysDrawn(ticket) {
    if (this.viewingHelper(ticket)) return false;
    return this.keysReach(ticket) || (!this.live && this.hostSaid("keys") && this.boardAllows("keys") && this.screenShown(ticket));
  }
  // `press` is { key } (a named key) or { text } (typed words).
  sendKeys(press) {
    const ticket = this.board?.current;
    if (!this.keysReach(ticket)) return false;
    if (!this.pressKeys(ticket, press, (reply) => this.onKeysReply(reply, ticket.id))) return false;
    // The screen shows what the keys did on its next read.
    setTimeout(() => this.preview(), 250);
    return true;
  }
  // The request both key roads make, and the words for a connection that
  // dropped under it.
  pressKeys(ticket, press, onReply) {
    const id = this.write(this.via(ticket.id),
      { op: "keys", ticket: ticket.id, session: ticket.agent.session, ...press },
      onReply, {},
    );
    if (id !== undefined) return true;
    this.say("Not sent: the connection dropped.", undefined, undefined, { ticket: ticket.id, err: true });
    this.emit();
    return false;
  }
  onKeysReply(reply, ticket) {
    if (reply.result === "rejected") {
      this.say(`Not sent: ${reply.message || "your terminal refused the keys"}`, undefined, undefined, { ticket, err: true });
      this.emit();
    }
  }
  // A line typed into the pane, then Enter (T-1218): the Enter goes only
  // once the host answered the line `edited`, and a beat behind it, so it
  // submits rather than landing in the line's burst. A refusal sends no
  // Enter, which would submit whatever the agent's box already held. One
  // line at a time (`typing`): a second waits until the first's Enter went;
  // and an Enter whose connection, ticket or session changed meanwhile is
  // dropped. `done(text)` runs once the line went in, for the field.
  get typing() {
    const line = this.typingLine;
    const c = line && this.via(line.ticket);
    return !!line && line.connection === c && line.incarnation === c?.incarnation &&
      Date.now() - line.at < TYPING_MAX_MS;
  }
  typeLine(text, done = () => {}) {
    const ticket = this.board?.current;
    if (!text || this.typing || !this.keysReach(ticket)) return false;
    if (byteCount(text) > KEYS_TEXT_MAX_BYTES) {
      this.say(`Not sent: a line fits ${KEYS_TEXT_MAX_BYTES} bytes.`, undefined, undefined, { ticket: ticket.id, err: true });
      this.emit();
      return false;
    }
    const c = this.via(ticket.id);
    const line = { connection: c, incarnation: c.incarnation, ticket: ticket.id, session: ticket.agent.session, at: Date.now() };
    const finish = () => {
      if (this.typingLine !== line) return;
      this.typingLine = undefined;
      this.emit();
    };
    const sent = this.pressKeys(ticket, { text }, (reply) => {
      if (this.typingLine !== line) return;
      if (reply.result !== "edited") {
        finish();
        this.onKeysReply(reply.result === "rejected" ? reply : { result: "rejected", message: "" }, line.ticket);
        return;
      }
      done(text);
      setTimeout(() => {
        const now = this.board?.current;
        const same = this.typing && this.typingLine === line && now?.id === line.ticket && now.agent?.session === line.session;
        if (same) this.sendKeys({ key: "enter" });
        finish();
      }, ENTER_AFTER_TEXT_MS);
    });
    if (!sent) return false;
    this.typingLine = line;
    this.emit();
    return true;
  }
  // Stop the turn (T-1208): the desk's Escape in the agent's pane.
  stopTurn() {
    const board = this.active?.pin.board;
    const ticket = this.board?.current;
    const agent = ticket?.agent;
    if (!["starting", "working"].includes(agent?.state) || !this.keysReach(ticket)) return;
    // The conversation line can disappear on loss or refusal. The session
    // still owns the repeat window, even when no line was drawn.
    const entry = this.entryFor(ticket);
    if (entry.stop?.pending || Date.now() < entry.stop?.until) return;
    const host = this.cluster?.size > 1 ? this.keyOf(this.via(ticket.id)) : board;
    let line = board && this.linesOf(ticket).find((l) => l.stop?.session === agent.session);
    const stop = line ? line.stop : { session: agent.session, state: agent.state, since: agent.since, host, pending: 0, sent: false };
    stop.pending++;
    const sent = this.pressKeys(ticket, { key: "escape" }, (reply) => {
      stop.pending = Math.max(0, stop.pending - 1);
      if (reply.result === "edited") stop.sent = true;
      const dead = !stop.sent && !stop.pending;
      if (dead && line) this.dropLine(board, ticket.id, line);
      this.onKeysReply(reply, ticket.id);
      if (dead && line && reply.result !== "rejected") this.emit();
    });
    if (!sent) {
      stop.pending = Math.max(0, stop.pending - 1);
      return;
    }
    stop.until = Date.now() + 500;
    entry.stop = stop;
    // The screen shows what the keys did on its next read.
    setTimeout(() => this.preview(), 250);
    if (!line && (stop.sent || stop.pending > 0))
      line = this.say("Stopping the turn…", undefined, undefined, { board, ticket: ticket.id, stop });
    this.emit();
  }
  // An agent whose process ended (T-1208): its conversation is kept, and a
  // resume takes it up again, with words when there are any. Helpers are
  // resumed at the terminal alone (T-2108).
  stopped(ticket) {
    return !this.viewingHelper(ticket) && ticket?.agent?.state === "exited";
  }
  get canResume() {
    return this.live && !!this.connection?.features?.includes("resume") && this.boardAllows("resume");
  }
  resumeAgent(id, text = "", tier = "", uploads = [], conn = undefined, session = undefined) {
    const board = this.active?.pin.board;
    const ticket = this.board?.tickets.find((t) => t.id === id);
    if (!board || !this.stopped(ticket) || (session !== undefined && ticket.agent?.session !== session) ||
        !this.canResume || startWaiting(this.startOf(ticket))) return false;
    return this.launch(board, ticket, text, tier, uploads, {
      conn,
      op: "resume",
      extra: { session: ticket.agent.session },
      kind: "resume",
      dropped: `Not resumed: the connection dropped. Try again ${this.whenBack}.`,
      saying: `Resuming the agent on ${ticket.key}…`,
    });
  }
  // Wake the sleeping helper on screen (T-2109), with words when there are
  // any: the host puts them behind whatever works on its checkout.
  wakeHelper(id, session, text = "", uploads = [], conn = undefined) {
    const board = this.active?.pin.board;
    const ticket = this.board?.tickets.find((t) => t.id === id);
    const helper = ticket?.helpers?.find((h) => h.session === session);
    if (!board || helper?.state !== "sleeping" || !this.canResume || !this.helperWrites(ticket) ||
        startWaiting(this.starts.get(board, id, session))) return false;
    const who = helperRecipient(helper);
    return this.launch(board, ticket, text, "", uploads, {
      conn,
      op: "resume",
      extra: { session },
      kind: "wake",
      helper,
      dropped: `Not woken: the connection dropped. Try again ${this.whenBack}.`,
      saying: `Waking ${who} on ${ticket.key}…`,
    });
  }
  // Whether the sleeping agent on screen has a wake waiting its turn, this
  // page's or another's.
  wakeWaits(ticket) {
    const seat = this.seatOf(ticket);
    return !!seat?.helper && seat.agent?.state === "sleeping" &&
      (seat.queue != null || this.seatStart(ticket)?.status === "queued");
  }
  // A waiting wake taken back (T-2109): its own words are the draft again,
  // pictures and all, and its receipt has nothing more to say.
  wakeTaken(entry, text) {
    const item = entry.helper && this.starts.get(entry.board, entry.ticket, entry.session);
    // Another's words can have taken its place in the queue: those are the
    // ones given back, and this wake's own answer is still to come.
    if (!startWaiting(item) || asPrompt(text) !== asPrompt(item.text)) return;
    const draft = item.sentDraft;
    if (draft && entry.draft === text) entry.draft = entry.pinnedDraft = draft.words;
    if (draft) entry.pictures.push(...draft.pictures);
    this.retire(item.operation);
    this.starts.drop(item);
    const line = this.lines.get(entry.board)?.get(entry.ticket)?.find((l) => l.start === item);
    if (line) this.dropLine(entry.board, entry.ticket, line);
  }
  get canComposeStart() {
    const ticket = this.board?.current;
    if (this.viewingHelper(ticket))
      return this.composerStarts(ticket) && this.canResume && !this.wakeWaits(ticket) && !startWaiting(this.seatStart(ticket));
    return this.composerStarts(ticket) && (this.stopped(ticket) ? this.canResume : this.canStart) &&
      !startWaiting(this.startOf(ticket));
  }
  onStartReply(id, reply, session = undefined) {
    const item = this.starts.get(this.active?.pin.board, id, session);
    if (!item) return;
    const before = item.status;
    this.starts.reply(item, reply);
    if (item.sentDraft && !startWaiting(item) && !wakeSettling(item)) {
      const { entry, words, pictures, tier } = item.sentDraft;
      if (item.status === "started") dropPictures(item.sentDraft);
      else if (!words) entry.pictures.push(...pictures);
      else {
        // The words keep their bubble, which says how they stand (T-2143).
        this.sessions.fail(entry, { op: "prompt", id: item.command, incarnation: `wake:${item.incarnation}`, text: words,
          wireText: asPrompt(item.text ?? words), pictures, tier, wakes: true, conversation: item.conversation, from: item.from },
          item.status === "rejected" ? "rejected" : "unknown", item.message);
        const line = this.lines.get(item.board)?.get(item.ticket)?.find((l) => l.start === item);
        if (line) this.dropLine(item.board, item.ticket, line);
      }
      delete item.sentDraft;
    }
    if (item.fileDraft && ["started", "starting", "provisioning"].includes(item.status)) {
      const { entry, words } = item.fileDraft;
      if (entry.draft === words) {
        entry.draft = "";
        entry.tier = undefined;
        entry.delivery = "";
        dropPictures(entry);
      }
      delete item.fileDraft;
    }
    if (item.status !== before) {
      // The start's own line follows it (T-1245); the pill says the news
      // only where that line and the start's receipt are both off screen.
      const said = (text, tick) => {
        if (!this.paneOnScreen(item.board, id) || !this.seatShown(session)) this.say(text, tick, undefined, { ticket: id, session, start: item });
        else if (tick === "two") this.tap();
      };
      if (session) {
        if (["queued", "started", "rejected", "unknown"].includes(item.status))
          said(`${item.key} · ${wakeWords(item)}`, item.status === "started" ? "two" : undefined);
      } else if (item.status === "started") said(`An agent is working on ${item.key}`, "two");
      else if (item.status === "rejected") said(`Not started: ${item.message || "the terminal refused it"}`);
      else if (item.status === "unknown") said("Start unknown. Check the board before you start it again.");
      // The board shows the new agent; its output follows.
      this.refresh();
    }
    this.emit();
  }

  // Whether the live host answers a batch, or a question that takes several
  // choices, whole (T-571): an older one would drop the peer on `answers`.
  get answersWhole() {
    return this.live && !!this.connection?.features?.includes("dialog_multi");
  }

  // ---- card edits (T-530) ---------------------------------------------------
  // Whether the live host takes this edit: an older one would drop the peer
  // on an op it does not know, so the page offers none while it is away.
  canEdit(op) {
    return this.live && !!this.connection?.features?.includes(op) && this.boardAllows(op);
  }
  editWaiting(ticket, op) {
    return !!ticket && !!this.active && this.edits.waiting(this.active.pin.board, ticket.id, op);
  }
  // Writes and cached drafts belong to the computer that projected this hand.
  decisionConnection(ticket) {
    const conn = this.live && ticket && this.via(ticket.id);
    if (!conn?.online || conn.nowhere || ticket.hand_board !== this.keyOf(conn)) return;
    return conn.features?.includes("hand_decision_v1") ? conn : undefined;
  }
  // What that computer takes, for drawing a hand: the same as it said while
  // the connection is remade (T-2087), when nothing can be sent to it.
  decisionFeatures(ticket) {
    if (this.live) return this.decisionConnection(ticket)?.features;
    return ticket && this.hostSteady(ticket) && this.liveFeatures.includes("hand_decision_v1") &&
      ticket.hand_board === this.keyOf(this.via(ticket.id)) ? this.liveFeatures : undefined;
  }
  canAnswerDecision(ticket, hand) {
    return hand.action === "answer_decision" && !!ticket.agent && hand.session === ticket.agent.session &&
      ticket.agent.state !== "sleeping" && !hand.earlier_conversation && !!this.decisionFeatures(ticket) && this.boardAllows("answer_decision");
  }
  handActions(ticket, hand) {
    if (!ticket || !this.boardAllows("answer_decision")) return [];
    const features = this.decisionFeatures(ticket);
    const review = features?.includes("hand_recovery_v1") && hand.review?.action;
    if (review === "cancel" || review === "inspect") return [review];
    // V2 actions are the holder's allowlist, including an earlier crown hand.
    if (features?.includes("hand_answers_v2")) {
      if (review) return ["answer", "done"].includes(review) ? [review, "clarify"] : [review];
      return hand.setup ? [] : hand.actions || [];
    }
    if (!ticket.agent || hand.session !== ticket.agent.session || hand.earlier_conversation) return [];
    if (review) return ["answer", "done"].includes(review) ? [review, "clarify"] : [review];
    return this.canAnswerDecision(ticket, hand) ? ["answer"] : [];
  }
  handDraft(ticket, hand, create = false) {
    if (!this.active || !ticket.hand_board) return;
    const board = this.active.pin.board;
    const host = ticket.hand_board;
    const grant = this.cluster?.host(host)?.pin?.grant ?? this.active.pin.grant;
    const key = [board, host, grant, ticket.id, hand.id].join("/");
    if (create && !this.handDrafts.has(key)) this.handDrafts.set(key, { board, host });
    return this.handDrafts.get(key);
  }
  lostHandDrafts(host) {
    for (const draft of this.handDrafts?.values() || []) {
      if (host && draft.host !== host) continue;
      delete draft.receiptRead;
      if (draft.pending) draft.error = "Connection dropped. Check the hand before sending again.";
      draft.loading = draft.pending = draft.lowering = false;
    }
    for (const st of this.proposalActions?.values() || []) {
      if (host && st.host !== host) continue;
      if (st.pending) st.error = "Connection dropped. Check the hand before trying again.";
      st.pending = false;
    }
    // A sheet opened from its card holds the card's own draft.
    for (const open of new Set([this.proposalOpen, ...(this.proposalCards?.values() || [])])) {
      if (!open || (host && open.host !== host)) continue;
      if (open.pending) open.error = "Connection dropped. Check the proposal before trying again.";
      open.pending = null;
      for (const page of open.diffPages?.values() || []) page.loading = false;
    }
  }
  liveHand(ticket, id) {
    const cur = this.currentTicket;
    const live = (cur?.id === ticket?.id ? cur : this.board?.tickets?.find(t => t.id === ticket?.id)) || ticket;
    return (this.currentHands(live) || []).find(h => h.id === id);
  }
  openDecision(ticket, hand, mode) {
    const conn = this.decisionConnection(ticket);
    const actions = this.handActions(ticket, hand);
    if (!conn || !actions.length || (mode && !actions.includes(mode))) return;
    const draft = this.handDraft(ticket, hand, true);
    if (draft.pending) return;
    const revision = hand.revision ?? 0;
    const nextMode = mode || actions[0];
    const review = hand.review && conn.features.includes("hand_recovery_v1") ? hand.review : undefined;
    const stamp = `${revision}:${review?.action || ""}:${review?.previous || ""}:${conn.generation ?? 0}`;
    if (draft.mode !== nextMode) draft.error = "";
    draft.open = true;
    this.showHand(hand.id, "answer");
    if (draft.loading && draft.loadingStamp === stamp) {
      if (draft.detail && draft.detail.revision !== revision) draft.nextMode = nextMode;
      else draft.mode = nextMode;
      this.emit();
      return;
    }
    if (draft.detail?.revision !== revision || draft.detail?.review?.action !== review?.action ||
        draft.detail?.review?.previous !== review?.previous) {
      draft.loading = true;
      draft.loadingStamp = stamp;
      draft.error = "";
      if (draft.detail && draft.detail.revision !== revision) draft.nextMode = nextMode;
      else draft.mode = nextMode;
      const req = (draft.readSeq = (draft.readSeq || 0) + 1);
      const body = { op: review ? "review_hand" : "hand_detail", ticket: ticket.id, hand: hand.id };
      const id = conn.request(body, reply => {
        if (draft.readSeq !== req) return;
        draft.loading = false;
        if (conn !== this.decisionConnection(ticket)) return;
        const now = this.liveHand(ticket, hand.id) || hand;
        const nowRev = now.revision ?? 0;
        const nowReview = now.review && conn.features.includes("hand_recovery_v1") ? now.review : undefined;
        if (reply.result === "hand_detail" && reply.hand === hand.id && reply.revision === revision && nowRev === revision &&
            reply.review?.action === review?.action && reply.review?.previous === review?.previous &&
            nowReview?.action === review?.action && nowReview?.previous === review?.previous) {
          const original = review?.action === "edit" && reply.original;
          if (draft.detail && draft.detail.revision !== revision) {
            draft.previousDraft = handDraftContent(draft) || draft.previousDraft;
            delete draft.hidePreview;
          }
          const wanted = draft.nextMode || draft.mode;
          delete draft.nextMode;
          const liveActions = this.handActions(ticket, now);
          const useMode = wanted && liveActions.includes(wanted) ? wanted : nextMode;
          Object.assign(draft, { detail: reply, mode: useMode, handKind: now.kind, error: "", choice: original?.text || "",
            note: original?.note || "", noteOpen: false, words: original ? { [original.kind]: original.text } : {},
            report: original?.kind === "done", operation: undefined });
        } else if (nowRev !== revision || nowReview?.action !== review?.action || nowReview?.previous !== review?.previous) {
          delete draft.autoRead;
          if (!draft.detail) draft.error = "The hand changed. Open it again.";
          this.refresh();
        } else {
          draft.error = reply.message || "The hand changed. Open it again.";
          this.refresh();
        }
        this.emit();
      });
      if (id == null) {
        draft.loading = false;
        draft.error = "Could not read the hand.";
      }
    } else draft.mode = nextMode;
    this.emit();
  }
  sendDecision(ticket, hand) {
    const conn = this.decisionConnection(ticket);
    const draft = this.handDraft(ticket, hand);
    const mode = draft?.mode || "answer";
    const revision = hand.revision ?? 0;
    if (!draft || !conn || !this.handActions(ticket, hand).includes(mode) || draft.pending ||
        !draft.detail || revision !== draft.detail.revision) return;
    const review = draft.detail.review;
    if (review?.previous !== hand.review?.previous || review?.action !== hand.review?.action || mode === "inspect") return;
    const kind = mode === "edit" ? draft.detail.original?.kind : mode;
    const choice = kind === "answer" && (hand.kind === "decision" || !hand.kind);
    const text = choice ? draft.choice : kind === "done" ? "I’ve done it" :
      kind === "resend" ? "Send again" : kind === "cancel" ? "Cancel" :
      kind === "acknowledge" ? "Acknowledge" : answerLines(draft.words?.[kind] || "");
    if (choice && !draft.detail.options.includes(text) || kind === "done" && !draft.report || !text.trim()) return;
    const line = choice || kind === "done" ? oneLine(draft.note) : "";
    const note = line.trim() ? line : undefined;
    const tooLong = byteCount(text) > ANSWER_MAX_BYTES ? "Shorten the answer to 8,192 bytes." : longNote(note, conn);
    if (tooLong) {
      draft.error = tooLong;
      this.emit();
      return;
    }
    const input = { id: hand.id, revision, kind, text, ...(note && {note}) };
    const body = review ? { op: "reply_hand", ticket: ticket.id,
      previous: review.previous, input } : conn.features.includes("hand_answers_v2") ?
      { op: "answer_hand", ticket: ticket.id, input } :
      { op: "answer_decision", ticket: ticket.id, hand: hand.id, revision: hand.revision,
        option: text, ...(note && {note}) };
    draft.pending = true;
    const id = this.write(conn, body, reply => {
      draft.pending = false;
      if (decided(reply, body)) {
        draft.open = false;
        draft.detail = undefined;
        draft.previousDraft = undefined;
        delete draft.hidePreview;
        draft.receipt = reply.summary;
        draft.recovered = review?.previous;
        if (conn === this.decisionConnection(ticket) && this.currentTicket?.id === ticket.id && this.entry) {
          this.entry.handAt = hand.id;
          this.visitHands();
        }
        this.refresh();
      } else {
        draft.error = reply.message || "Check the hand on the board.";
      }
      this.emit();
    }, draft, [hand.session, mode]);
    if (id == null) {
      draft.pending = false;
      draft.error = "Not connected.";
    }
    this.emit();
  }
  readHandReceipt(ticket, hand) {
    const conn = this.decisionConnection(ticket);
    if (!conn || !hand.receipt_omitted) return;
    const draft = this.handDraft(ticket, hand, true);
    const stamp = hand.revision + "/" + hand.status;
    if (draft.receiptRead === stamp) return;
    draft.receiptRead = stamp;
    const body = { op: "hand_detail", ticket: ticket.id, hand: hand.id };
    const id = conn.request(body, reply => {
      if (conn !== this.decisionConnection(ticket)) return;
      if (reply.result === "hand_state" && reply.summary?.id === hand.id) {
        draft.receipt = reply.summary;
        this.emit();
      }
    });
    if (id == null) delete draft.receiptRead;
  }
  currentHands(ticket) {
    const hands = ticket?.person_hands;
    if (!this.steady) return hands;
    return hands?.map(hand => {
      const receipt = this.handDraft(ticket, hand)?.receipt;
      if (receipt && (receipt.revision > (hand.revision ?? 0) ||
          (!hand.closed_by && receipt.closed_by && (receipt.revision ?? 0) >= (hand.revision ?? 0)) ||
          hand.review?.previous && this.handDraft(ticket, hand)?.recovered === hand.review.previous &&
          receipt.revision === hand.revision)) return receipt;
      if (hand.receipt_omitted && receipt?.revision === hand.revision && receipt.status === hand.status) {
        // Only restore the missing words. Eligibility always comes from this snapshot.
        return { ...hand, receipt_omitted: false, option: receipt.option, note: receipt.note };
      }
      return hand;
    });
  }
  // Lower belongs to the ticket's holder even after the asking session leaves.
  canLowerHand(ticket, hand) {
    return hand?.action === "lower" && !hand.closed_by &&
      !!this.decisionFeatures(ticket) && (this.live ? this.canEdit("lower_hand_by_id")
        : this.hostSaid("lower_hand_by_id") && this.boardAllows("lower_hand_by_id"));
  }
  lowerHand(ticket, seen) {
    const hand = seen.id;
    const current = this.currentHands(ticket)?.find(h => h.id === hand);
    if (!this.canLowerHand(ticket, current) || current.revision !== seen.revision) return;
    const draft = this.handDraft(ticket, current, true);
    if (!draft || draft.lowering) return;
    const body = seen.kind && seen.kind !== "plain" ? { hand, revision: seen.revision } : { hand };
    draft.lowering = true;
    const ok = this.edit(ticket, "lower_hand_by_id", body, {}, { hand });
    if (!ok) draft.lowering = false;
    return ok;
  }
  // A crown's setup proposal (T-1573 S4, T-1755): read on the ticket's own
  // computer, and decided or undone there when `proposal_decisions_v1` is
  // negotiated on the computer projecting `hand_board`.
  proposalOf(hand, board = this.active?.pin.board) {
    return board && hand ? this.proposals.get(`${board}:${hand}`) : undefined;
  }
  canReadProposal(ticket) {
    const c = ticket && this.live ? this.via(ticket.id) : undefined;
    return !!c?.online && !c.nowhere && !!c.features?.includes("proposal");
  }
  proposalDecisionConnection(ticket) {
    const conn = this.decisionConnection(ticket);
    return conn?.features?.includes("proposal_decisions_v1") ? conn : undefined;
  }
  canDecideProposal(ticket, sheet) {
    return !!this.proposalDecisionConnection(ticket) && this.boardAllows("proposal_decisions_v1") && !!sheet?.can_decide;
  }
  // Whether a card draws the answers (T-2138): as `canDecideProposal`, and,
  // with no connection, as its computer last said. A card that was read keeps
  // its changes and its buttons, off, through an outage (T-2122).
  proposalFeatures(ticket) {
    return this.live ? this.decisionFeatures(ticket) : this.liveFeatures;
  }
  drawsProposalAnswers(ticket, sheet) {
    return !!this.proposalFeatures(ticket)?.includes("proposal_decisions_v1") &&
      this.boardAllows("proposal_decisions_v1") && !!sheet?.can_decide;
  }
  canClarifyProposal(ticket, sheet, row) {
    if (row?.status === "waiting" && !row.actions?.includes("clarify")) return false;
    return !!this.proposalDecisionConnection(ticket)?.features?.includes("hand_answers_v2") &&
      this.boardAllows("answer_decision") && !!sheet?.can_clarify;
  }
  prefetchProposals(ticket) {
    if (!ticket || !this.canReadProposal(ticket)) return;
    for (const h of setupHandsOf(this, ticket)) {
      if (!h.closed_by && h.waits !== false) this.loadProposal(ticket, h.id);
    }
  }
  isCrownDocProposed(ticket, row) {
    if (!this.live || !ticket?.crown || !isCrownRow(row)) return false;
    const known = !!(ticket.person_hands || ticket.agent?.hands);
    const liveHands = setupHandsOf(this, ticket).filter((h) => !h.closed_by && h.waits !== false);
    if (!liveHands.length) return known ? false : !!row.proposed;
    let allLoaded = true;
    for (const h of liveHands) {
      const read = this.proposalOf(h.id);
      if (read?.sheet && read.revision === (h.revision || 0) && Array.isArray(read.sheet.proposed_docs)) {
        if (read.sheet.proposed_docs.includes(row.id)) return true;
      } else {
        allLoaded = false;
      }
    }
    return allLoaded ? false : !!row.proposed;
  }
  loadProposal(ticket, hand, { force = false } = {}) {
    const board = this.active?.pin.board;
    if (!board || !hand || !this.canReadProposal(ticket)) return;
    const key = `${board}:${hand}`;
    const revision = setupHand(this, ticket, hand)?.revision || 0;
    const have = this.proposals.get(key);
    const needV1 = !!this.proposalDecisionConnection(ticket) && !!have?.sheet && !have.sheet.digest;
    if (this.proposalLoading.has(key) || (!force && !needV1 && have && have.revision === revision)) return;
    const c = this.via(ticket.id);
    const sent = c.request({ op: "proposal", ticket: ticket.id, hand }, (reply) => {
      // An answer to a read since dropped (its computer lost, the board
      // left or forgotten) is not this page's any more.
      if (!this.proposalLoading.delete(key) || this.active?.pin.board !== board) return;
      if (reply.result === "proposal") {
        const nextSheet = reply.sheet || {};
        this.proposals.set(key, { revision: reply.revision || 0, sheet: nextSheet });
        if (this.proposalOpen?.hand === hand) this.pageCutProposalDiffs();
        if (this.proposalOpen?.hand === hand && this.proposalOpen.armed &&
            this.proposalOpen.armedStamp !== nextSheet.review_stamp) {
          this.proposalOpen.armed = false;
          this.proposalOpen.armedStamp = undefined;
        }
      } else if (reply.result === "rejected") {
        this.proposals.set(key, { revision, refused: reply.message || "Not readable here" });
      }
      this.emit();
    });
    if (sent !== undefined) this.proposalLoading.set(key, this.keyOf(c));
  }
  // What the person has begun on a proposal: its note, its question, what
  // they unfolded, an answer on its way and why one was refused.
  newProposalDraft(ticket, hand) {
    return {
      board: this.active?.pin.board,
      host: ticket.hand_board,
      ticket: ticket.id,
      hand,
      openGroups: new Map(),
      wholeDiffs: new Set(),
      cutDiffs: new Map(),
      diffPages: new Map(),
      readDiffs: new Set(),
      scrollGroup: undefined,
      armed: false,
      armedStamp: undefined,
      mode: "review",
      clarifyText: "",
      noteOpen: null,
      notes: { apply: "", reject: "" },
      pending: null,
      error: "",
    };
  }
  // The draft of a proposal answered in its chat card (T-2138), kept as a
  // hand's is. A sheet opened over the card holds this same one, so a note, an
  // answer on its way or a refusal is never in two states.
  proposalCard(ticket, hand, create = false) {
    if (!this.active || !ticket?.hand_board || !hand) return undefined;
    const board = this.active.pin.board, host = ticket.hand_board;
    const grant = this.cluster?.host(host)?.pin?.grant ?? this.active.pin.grant;
    const key = [board, host, grant, ticket.id, hand].join("/");
    this.proposalCards ||= new Map();
    if (create && !this.proposalCards.has(key)) this.proposalCards.set(key, this.newProposalDraft(ticket, hand));
    return this.proposalCards.get(key);
  }
  // Whether a draft is still on screen or kept, for an answer that comes late.
  holdsProposal(open) {
    return !!open && (this.proposalOpen === open || [...(this.proposalCards?.values() || [])].includes(open));
  }
  dropProposal(open) {
    if (this.proposalOpen === open) this.proposalOpen = undefined;
    for (const [key, kept] of this.proposalCards || []) if (kept === open) this.proposalCards.delete(key);
  }
  // `line`: the sheet opens on that line, its long diff unfolded.
  openProposal(ticket, hand, line) {
    if (!ticket || !hand) return;
    const open = this.proposalOpen = this.proposalCard(ticket, hand) || this.newProposalDraft(ticket, hand);
    this.loadProposal(ticket, hand, { force: true });
    if (line !== undefined) {
      if (!open.shownLines?.has(line)) this.toggleProposalLine(line);
      open.scrollGroup = { key: `line:${line}` };
    }
    this.emit();
  }
  closeProposal() {
    if (!this.proposalOpen) return;
    if (this.proposalOpen.pending) return;
    this.proposalOpen = undefined;
    this.emit();
  }
  // The open sheet while its hand is still up on the board on screen.
  get proposalShown() {
    return this.proposalDrawn(this.proposalOpen);
  }
  // A draft with its live hand and sheet, whichever of the two draws it.
  proposalDrawn(open) {
    if (!open || open.board !== this.active?.pin.board) return undefined;
    const ticket = this.currentTicket?.id === open.ticket
      ? this.currentTicket
      : this.board?.tickets?.find((t) => t.id === open.ticket);
    const row = setupHand(this, ticket, open.hand);
    if (!row || row.closed_by || (row.waits === false && row.status !== "waiting")) return undefined;
    return { ...open, open, row, ticket, read: this.proposalOf(open.hand) };
  }
  proposalGroupKey(group, index) {
    return `${group?.index ?? index}:${group?.rows?.[0]?.key || group?.head || ""}`;
  }
  proposalGroupDefaultFolded(group) {
    return !!(group?.diff?.length > 0 || group?.doc || /^(New tier|Tier|Default tier|Board CROWN\.md|Global CROWN\.md)\b/.test(group?.head || ""));
  }
  isProposalGroupOpen(group, index) {
    const open = this.proposalOpen;
    const key = this.proposalGroupKey(group, index);
    return open?.openGroups?.has(key) ? open.openGroups.get(key) : !this.proposalGroupDefaultFolded(group);
  }
  isProposalGroupWhole(group, index) {
    return !!this.proposalOpen?.wholeDiffs?.has(this.proposalGroupKey(group, index));
  }
  setProposalGroupCut(group, index, cut) {
    const open = this.proposalOpen;
    if (!open) return;
    const key = this.proposalGroupKey(group, index);
    const next = !!cut;
    if (!!open.cutDiffs.get(key) === next) return;
    open.cutDiffs.set(key, next);
  }
  toggleProposalGroup(group, index) {
    const shown = this.proposalShown;
    if (!shown) return;
    const key = this.proposalGroupKey(group, index);
    const next = !this.isProposalGroupOpen(group, index);
    shown.open.openGroups.set(key, next);
    shown.open.scrollGroup = undefined;
    if (next && group?.doc) {
      const ds = this.proposalDiffState(shown, group);
      if (!ds.allLoaded && !ds.loading) this.loadProposalDiffPages(shown, group);
    }
    this.emit();
  }
  proposalDiffSig(shown, group) {
    const rowKey = group?.rows?.[0]?.key || group?.head || "";
    return `${shown?.read?.revision || 0}:${shown?.read?.sheet?.digest || ""}:${rowKey}:${group?.doc_rev || ""}`;
  }
  proposalDiffState(shown, group) {
    const initial = group?.diff || [];
    const total = group?.diff_total ?? initial.length;
    if (!shown?.open || !group?.doc) {
      return { rows: initial, total, allLoaded: initial.length >= total, loading: false };
    }
    const sig = this.proposalDiffSig(shown, group);
    const page = shown.open.diffPages.get(sig);
    const rows = page?.rows || initial;
    const effectiveTotal = page?.total ?? total;
    return {
      rows,
      total: effectiveTotal,
      allLoaded: effectiveTotal === 0 || rows.length >= effectiveTotal,
      loading: !!page?.loading,
    };
  }
  isProposalGroupDiffRead(shown, group) {
    if (!group?.unread_diff) return true;
    return !!shown?.open?.readDiffs?.has(this.proposalDiffSig(shown, group));
  }
  // Every proposal is read as plain lines and decided whole, with one note
  // (T-1836), an older host's included: it sends groups alone, and the page
  // reads the same lines from them, never a skip or a question back.
  proposalPlain(sheet) {
    return this.proposalLines(sheet).length > 0;
  }
  proposalLines(sheet) {
    if (Array.isArray(sheet?.lines) && sheet.lines.length > 0) return sheet.lines;
    const out = [];
    // An older host says what acts by itself in impact words and what is
    // skipped in a flag; both stay on the line they belong to.
    const said = (r) => [r.status, r.skipped && "skipped on the board", ...(r.impact || [])].filter(Boolean).join(" · ");
    for (const g of sheet?.groups || []) {
      const rows = g.rows || [];
      const one = rows.length === 1 && !g.doc && rows[0].label === g.head ? rows[0] : null;
      const own = (g.impact || []).filter((w) => !rows.some((r) => (r.impact || []).includes(w)));
      out.push({
        what: g.head,
        head: rows.length > 0 && !one,
        before: one?.before || "",
        after: one?.after || "",
        state: one ? said(one) : own.join(" · "),
        changed: false,
        key: rows[0]?.key || "",
        doc: g.doc || null,
        doc_rev: g.doc_rev || null,
        diff: g.diff || [],
        diff_total: g.diff_total || (g.diff || []).length,
      });
      // A CROWN.md group's one row is its own line again.
      if (!one && !g.doc) for (const r of rows) {
        out.push({ what: r.label, before: r.before || "", after: r.after || "", indent: true, state: said(r) });
      }
    }
    return out;
  }
  // What approving does, in sentences: an older host's impacts stand in.
  proposalNotes(sheet) {
    if (Array.isArray(sheet?.lines) && sheet.lines.length > 0) return sheet.notes || [];
    return (sheet?.impacts || []).map((i) => (i.detail ? `${i.word}: ${i.detail}` : i.word)).filter(Boolean);
  }
  // Why Approve is off, if it is. An older host says it in counts and skips
  // rather than a sentence.
  proposalBlocked(sheet, provider = "claude") {
    if (sheet?.blocked) return sheet.blocked;
    if (Array.isArray(sheet?.lines) && sheet.lines.length > 0) return null;
    if (sheet?.skipped?.length > 0) return "Some of it is skipped on the board: answer it there.";
    const c = sheet?.counts;
    if (c && (c.held > 0 || c.refused > 0 || c.applied === 0)) {
      return `The board changed since ${provider} proposed this. Reject it with a note, and ${provider} can propose again.`;
    }
    return null;
  }
  // The lines whose diff the answer cut, by rows or by bytes (T-1836):
  // each is read whole by pages as the sheet arrives, however few its rows.
  proposalCutLines(shown) {
    return this.proposalLines(shown?.read?.sheet)
      .filter((l) => l.doc_rev && !this.proposalDiffState(shown, this.proposalLineGroup(l)).allLoaded);
  }
  pageCutProposalDiffs(open = this.proposalOpen) {
    const shown = this.proposalDrawn(open);
    if (!shown || !this.proposalPlain(shown.read?.sheet)) return;
    for (const l of this.proposalCutLines(shown)) {
      const g = this.proposalLineGroup(l);
      if (!this.proposalDiffState(shown, g).loading) this.loadProposalDiffPages(shown, g);
    }
  }
  // Why Approve waits on a diff the page does not hold whole, if it does.
  proposalDiffWaiting(shown) {
    const cut = this.proposalCutLines(shown);
    if (cut.length === 0) return null;
    return cut.some((l) => this.proposalDiffState(shown, this.proposalLineGroup(l)).loading)
      ? "Reading the rest of the diff…"
      : "The whole diff could not be read here: answer it on the board.";
  }
  // A CROWN.md line as the diff pages read it (`proposal_diff`).
  proposalLineGroup(l) {
    return {
      doc: l?.doc || (l?.doc_rev ? "doc" : null),
      doc_rev: l?.doc_rev || null,
      rows: [{ key: l?.key || "" }],
      diff: l?.diff || [],
      diff_total: l?.diff_total || (l?.diff || []).length,
      head: l?.what || "",
    };
  }
  isProposalLineShown(shown, k) {
    return !!shown?.open?.shownLines?.has(k);
  }
  toggleProposalLine(k) {
    const shown = this.proposalShown;
    const open = this.proposalOpen;
    if (!open) return;
    open.shownLines ||= new Set();
    if (!open.shownLines.delete(k)) {
      open.shownLines.add(k);
      // Show opens the whole diff: what the answer cut is read by pages.
      const l = this.proposalLines(shown?.read?.sheet)[k];
      const g = this.proposalLineGroup(l);
      if (shown && g.doc && g.rows[0].key) {
        const ds = this.proposalDiffState(shown, g);
        if (!ds.allLoaded && !ds.loading) this.loadProposalDiffPages(shown, g);
      }
    }
    this.emit();
  }
  firstUnreadProposalGroup(shown) {
    const groups = shown?.read?.sheet?.groups || [];
    for (let i = 0; i < groups.length; i++) {
      const group = groups[i];
      if (group.unread_diff && !this.isProposalGroupDiffRead(shown, group)) {
        return { group, index: i, key: this.proposalGroupKey(group, i) };
      }
    }
    return null;
  }
  checkProposalDiffsVisible(bodyEl) {
    const shown = this.proposalShown;
    const groups = shown?.read?.sheet?.groups;
    if (!bodyEl || !shown?.open || !groups?.length) return;
    const bodyRect = bodyEl.getBoundingClientRect();
    if (!(bodyRect.height > 0)) return;
    let changed = false;
    const lasts = [...bodyEl.querySelectorAll("[data-diff-last]")];
    for (let i = 0; i < groups.length; i++) {
      const g = groups[i];
      if (!g.unread_diff) continue;
      const sig = this.proposalDiffSig(shown, g);
      if (shown.open.readDiffs.has(sig)) continue;
      if (!this.isProposalGroupOpen(g, i)) continue;
      const groupKey = this.proposalGroupKey(g, i);
      if (!this.isProposalGroupWhole(g, i) && shown.open.cutDiffs.get(groupKey)) continue;
      const ds = this.proposalDiffState(shown, g);
      if (!ds.allLoaded) continue;
      if (ds.total === 0) {
        shown.open.readDiffs.add(sig);
        changed = true;
        continue;
      }
      const lastEl = lasts.find((el) => el.dataset.diffLast === sig);
      if (!lastEl) continue;
      const lastRect = lastEl.getBoundingClientRect();
      if (lastRect.height > 0 &&
          lastRect.top < bodyRect.bottom - 1 &&
          lastRect.bottom <= bodyRect.bottom + 4 &&
          lastRect.bottom > bodyRect.top + 1) {
        shown.open.readDiffs.add(sig);
        changed = true;
      }
    }
    if (changed) this.emit();
  }
  loadProposalDiffPages(shown, group) {
    const { open, ticket, row, read } = shown || {};
    const sheet = read?.sheet;
    const conn = ticket && this.proposalDecisionConnection(ticket);
    if (!open || !sheet || !conn || !group?.doc || !group.doc_rev) return;
    const board = this.active?.pin.board;
    const hand = row.id;
    const revision = read.revision || 0;
    const digest = sheet.digest;
    const docRev = group.doc_rev;
    const rowKey = group.rows?.[0]?.key || "";
    if (!digest || !rowKey) return;
    const sig = this.proposalDiffSig(shown, group);
    const initial = group.diff || [];
    const total = group.diff_total ?? initial.length;
    let page = open.diffPages.get(sig);
    if (page?.loading || (page ? page.rows.length >= page.total : initial.length >= total)) return;
    if (!page) {
      page = { rows: [...initial], total, loading: false };
      open.diffPages.set(sig, page);
    }
    const fetchNext = () => {
      if (this.active?.pin.board !== board || !this.holdsProposal(open) ||
          conn !== this.proposalDecisionConnection(ticket)) {
        page.loading = false;
        return;
      }
      const current = this.proposalOf(hand, board);
      if (!current || current.revision !== revision || current.sheet?.digest !== digest) {
        page.loading = false;
        return;
      }
      if (page.rows.length >= page.total) {
        page.loading = false;
        this.emit();
        return;
      }
      const offset = page.rows.length;
      page.loading = true;
      const sent = conn.request({
        op: "proposal_diff",
        ticket: ticket.id,
        hand,
        revision,
        digest,
        doc_rev: docRev,
        key: rowKey,
        offset,
      }, (reply) => {
        if (this.active?.pin.board !== board || !this.holdsProposal(open) ||
            conn !== this.proposalDecisionConnection(ticket)) {
          page.loading = false;
          return;
        }
        const liveRead = this.proposalOf(hand, board);
        if (!liveRead || liveRead.revision !== revision || liveRead.sheet?.digest !== digest) {
          page.loading = false;
          return;
        }
        if (reply.result === "proposal_diff" &&
            reply.hand === hand &&
            reply.revision === revision &&
            reply.digest === digest &&
            reply.doc_rev === docRev &&
            reply.key === rowKey &&
            reply.offset === page.rows.length &&
            reply.total === page.total &&
            Array.isArray(reply.rows) &&
            reply.rows.length > 0) {
          page.rows = [...page.rows, ...reply.rows];
          if (page.rows.length < page.total) {
            fetchNext();
            this.emit();
            return;
          }
          page.loading = false;
          this.emit();
          return;
        }
        page.loading = false;
        open.error = reply.message || "The proposal changed since it was shown.";
        this.loadProposal(ticket, hand, { force: true });
        this.emit();
      });
      if (sent === undefined) {
        page.loading = false;
        open.error = "Not connected.";
        this.emit();
      }
    };
    fetchNext();
  }
  readNextProposalDiff() {
    const shown = this.proposalShown;
    const target = this.firstUnreadProposalGroup(shown);
    if (!shown || !target) return;
    shown.open.openGroups.set(target.key, true);
    shown.open.wholeDiffs.add(target.key);
    shown.open.cutDiffs.set(target.key, false);
    shown.open.scrollGroup = { key: target.key, token: Symbol() };
    shown.open.error = "";
    this.loadProposalDiffPages(shown, target.group);
    this.emit();
  }
  toggleProposalSkip(ticket, hand, target, skip) {
    const shown = this.proposalShown;
    const sheet = shown?.read?.sheet;
    const conn = ticket && this.proposalDecisionConnection(ticket);
    const board = this.active?.pin.board;
    if (!shown || !sheet || !conn || !board || shown.open.pending || !this.canDecideProposal(ticket, sheet)) return;
    const open = shown.open;
    const revision = shown.read.revision || 0;
    const digest = sheet.digest;
    open.pending = "skip";
    open.error = "";
    const sent = this.write(conn, {
      op: "proposal_skips",
      ticket: ticket.id,
      hand,
      revision,
      digest,
      expected_skipped: sheet.skipped || [],
      target,
      skip: !!skip,
    }, (reply) => {
      if (this.proposalOpen === open) open.pending = null;
      if (this.active?.pin.board !== board || conn !== this.proposalDecisionConnection(ticket)) return;
      if (reply.result === "proposal") {
        this.proposals.set(`${board}:${hand}`, { revision: reply.revision || 0, sheet: reply.sheet || {} });
        if (this.proposalOpen === open) {
          open.armed = false;
          open.armedStamp = undefined;
          open.error = "";
        }
      } else {
        if (this.proposalOpen === open) open.error = reply.message || "The proposal changed since it was shown.";
        this.loadProposal(ticket, hand, { force: true });
      }
      this.emit();
    }, open, sheet.review_stamp);
    if (sent === undefined) {
      open.pending = null;
      open.error = "Not connected.";
    }
    this.emit();
  }
  toggleProposalNote(which) {
    const open = this.proposalOpen;
    if (!open || open.pending) return;
    // Folding one note leaves the other open while it holds words (T-1887
    // review): its field never disappears under the person's draft.
    const other = which === "apply" ? "reject" : "apply";
    open.noteOpen = open.noteOpen !== which ? which : open.notes[other].trim() ? other : null;
    open.error = "";
    this.emit();
  }
  setProposalNote(which, value, open = this.proposalOpen) {
    if (!open || (which !== "apply" && which !== "reject")) return;
    if (open.notes[which] === value) return;
    open.notes[which] = value;
    // The note being written stays open while it shrinks back (T-1887 review).
    if (open.noteOpen) open.noteOpen = which;
    open.error = "";
    this.emit();
  }
  setProposalMode(mode, open = this.proposalOpen) {
    if (!open || open.pending) return;
    if (mode === "clarify" && (!open.clarifyText || open.clarifyRevision === undefined)) open.clarifyRevision = this.proposalDrawn(open)?.read?.revision;
    open.mode = mode === "clarify" ? "clarify" : "review";
    open.error = "";
    this.emit();
  }
  setProposalClarify(value, open = this.proposalOpen) {
    if (!open) return;
    open.clarifyText = value;
    open.error = "";
    this.emit();
  }
  disarmProposal() {
    const open = this.proposalOpen;
    if (!open || open.pending) return;
    open.armed = false;
    open.armedStamp = undefined;
    open.error = "";
    this.emit();
  }
  pressProposalApply() {
    const shown = this.proposalShown;
    const sheet = shown?.read?.sheet;
    if (!shown || !sheet || shown.open.pending || !this.canDecideProposal(shown.ticket, sheet)) return;
    if (this.firstUnreadProposalGroup(shown)) return;
    if ((sheet.counts?.applied ?? 0) === 0 || (sheet.counts?.refused ?? 0) > 0) return;
    if (sheet.arms && sheet.impacts?.length > 0) {
      shown.open.armed = true;
      shown.open.armedStamp = sheet.review_stamp;
      shown.open.noteOpen = null;
      shown.open.error = "";
      this.emit();
      return;
    }
    this.submitProposalApply();
  }
  // One answer to a proposal, from its sheet or its card. Taken, the sheet
  // closes and the hand wears the receipt; refused, it says why there and the
  // proposal is read again.
  sendProposalAnswer({ open, ticket, row }, conn, body, kind, refused, detail) {
    const board = this.active.pin.board;
    open.pending = kind;
    open.error = "";
    const sent = this.write(conn, body, (reply) => {
      const shown = this.holdsProposal(open);
      if (shown) open.pending = null;
      if (this.active?.pin.board !== board || conn !== this.proposalDecisionConnection(ticket)) return;
      if (decided(reply, body)) {
        const draft = this.handDraft(ticket, row, true);
        if (draft) draft.receipt = reply.summary;
        if (kind !== "clarify") this.proposals.delete(`${board}:${row.id}`);
        if (shown) this.dropProposal(open);
        if (this.currentTicket?.id === ticket.id && this.entry) {
          this.entry.handAt = row.id;
          this.visitHands();
        }
        this.refresh();
        if (kind !== "clarify") this.loadNotes();
      } else {
        if (shown) {
          if (kind === "apply") Object.assign(open, { armed: false, armedStamp: undefined });
          open.error = reply.message || refused;
        }
        this.loadProposal(ticket, row.id, { force: true });
      }
      this.emit();
    }, open, detail);
    if (sent === undefined) {
      open.pending = null;
      open.error = "Not connected.";
    }
    this.emit();
  }
  submitProposalApply(draft = this.proposalOpen) {
    const shown = this.proposalDrawn(draft);
    const sheet = shown?.read?.sheet;
    const conn = shown && this.proposalDecisionConnection(shown.ticket);
    const board = this.active?.pin.board;
    if (!shown || !sheet || !conn || !board || shown.open.pending || !this.canDecideProposal(shown.ticket, sheet)) return;
    const plain = this.proposalPlain(sheet);
    if (plain && (this.proposalBlocked(sheet) || this.proposalDiffWaiting(shown))) return;
    if (!plain && this.firstUnreadProposalGroup(shown)) return;
    if ((sheet.counts?.applied ?? 0) === 0 || (sheet.counts?.refused ?? 0) > 0) return;
    const open = shown.open;
    if (!plain && sheet.arms && sheet.impacts?.length > 0 && (!open.armed || open.armedStamp !== sheet.review_stamp)) {
      open.armed = false;
      open.armedStamp = undefined;
      this.emit();
      return;
    }
    const note = oneLine(open.notes.apply).trim() || undefined;
    const tooLong = longNote(note, conn);
    if (tooLong) {
      open.error = tooLong;
      this.emit();
      return;
    }
    const keep = Array.isArray(sheet.keep)
      ? [...sheet.keep]
      : (sheet.groups || [])
          .flatMap((g) => g.rows || [])
          .filter((r) => r.tick === "kept" || r.tick === "needs")
          .map((r) => r.key)
          .filter(Boolean);
    const revision = shown.read.revision || 0;
    const body = {
      op: "apply_proposal",
      ticket: shown.ticket.id,
      hand: shown.row.id,
      revision,
      digest: sheet.digest,
      review_stamp: sheet.review_stamp,
      keep,
      ...(note && { note }),
    };
    this.sendProposalAnswer(shown, conn, body, "apply", "Could not apply the proposal.");
  }
  submitProposalReject(draft = this.proposalOpen) {
    const shown = this.proposalDrawn(draft);
    const sheet = shown?.read?.sheet;
    const conn = shown && this.proposalDecisionConnection(shown.ticket);
    const board = this.active?.pin.board;
    if (!shown || !sheet || !conn || !board || shown.open.pending || !this.canDecideProposal(shown.ticket, sheet)) return;
    const open = shown.open;
    // A plain sheet's one note goes with either answer (T-1836).
    const which = this.proposalPlain(sheet) ? "apply" : "reject";
    const note = oneLine(open.notes[which]).trim() || undefined;
    const tooLong = longNote(note, conn);
    if (tooLong) {
      open.error = tooLong;
      this.emit();
      return;
    }
    const revision = shown.read.revision || 0;
    const body = {
      op: "reject_proposal",
      ticket: shown.ticket.id,
      hand: shown.row.id,
      revision,
      digest: sheet.digest,
      ...(note && { note }),
    };
    this.sendProposalAnswer(shown, conn, body, "reject", "Could not reject the proposal.", sheet.review_stamp);
  }
  sendProposalClarify(draft = this.proposalOpen) {
    const shown = this.proposalDrawn(draft);
    const sheet = shown?.read?.sheet;
    const conn = shown && this.proposalDecisionConnection(shown.ticket);
    const board = this.active?.pin.board;
    if (!shown || !sheet || !conn || !board || shown.open.pending || !this.canClarifyProposal(shown.ticket, sheet, shown.row)) return;
    if (!conn.features?.includes("hand_answers_v2")) return;
    const open = shown.open;
    const text = answerLines(open.clarifyText || "");
    if (!text.trim()) return;
    if (byteCount(text) > ANSWER_MAX_BYTES) {
      open.error = "Shorten the question to 8,192 bytes.";
      this.emit();
      return;
    }
    const revision = shown.read.revision ?? shown.row.revision ?? 0;
    if ((open.clarifyRevision != null && open.clarifyRevision !== revision) ||
        (shown.row.revision != null && shown.row.revision !== revision)) {
      open.error = "The hand changed. Open it again.";
      this.emit();
      return;
    }
    const input = { id: shown.row.id, revision, kind: "clarify", text };
    const body = { op: "answer_hand", ticket: shown.ticket.id, input };
    this.sendProposalAnswer(shown, conn, body, "clarify", "Could not send the question.", [sheet.digest, sheet.review_stamp]);
  }
  proposalActionState(ticket, hand, create = false) {
    if (!this.active || !ticket?.hand_board || !hand?.id) return undefined;
    const board = this.active.pin.board;
    const host = ticket.hand_board;
    const grant = this.cluster?.host(host)?.pin?.grant ?? this.active.pin.grant;
    const key = [board, host, grant, ticket.id, hand.id].join("/");
    if (create && !this.proposalActions.has(key)) {
      this.proposalActions.set(key, { board, host, confirmingUndo: false, pending: false, error: "" });
    }
    return this.proposalActions.get(key);
  }
  isConfirmingProposalUndo(ticket, hand) {
    return !!this.proposalActionState(ticket, hand)?.confirmingUndo;
  }
  isProposalActionBusy(ticket, hand) {
    return !!this.proposalActionState(ticket, hand)?.pending;
  }
  proposalActionError(ticket, hand) {
    return this.proposalActionState(ticket, hand)?.error || "";
  }
  askProposalUndo(ticket, hand) {
    const conn = this.proposalDecisionConnection(ticket);
    if (!conn || !this.boardAllows("proposal_decisions_v1") || !hand?.can_undo_proposal || hand.undo_busy) return;
    const st = this.proposalActionState(ticket, hand, true);
    if (!st || st.pending) return;
    st.confirmingUndo = true;
    st.error = "";
    this.emit();
  }
  cancelProposalUndo(ticket, hand) {
    const st = this.proposalActionState(ticket, hand);
    if (!st || st.pending) return;
    st.confirmingUndo = false;
    st.error = "";
    this.emit();
  }
  undoProposal(ticket, hand) {
    if (hand?.can_undo_proposal && !hand.undo_busy)
      this.sendProposalAction(ticket, hand, { op: "undo_proposal", ticket: ticket.id, hand: hand.id },
        "Could not undo settings.", hand.revision);
  }
  dismissProposal(ticket, hand) {
    if (hand?.can_dismiss_proposal)
      this.sendProposalAction(ticket, hand, { op: "dismiss_proposal", ticket: ticket.id, hand: hand.id, revision: hand.revision ?? 0 },
        "Could not dismiss.");
  }
  // Undo or Dismiss on an applied proposal's own row.
  sendProposalAction(ticket, hand, body, refused, detail) {
    const conn = this.proposalDecisionConnection(ticket);
    const board = this.active?.pin.board;
    if (!conn || !board || !this.boardAllows("proposal_decisions_v1")) return;
    const st = this.proposalActionState(ticket, hand, true);
    if (!st || st.pending) return;
    const undo = body.op === "undo_proposal";
    st.pending = true;
    st.error = "";
    const sent = this.write(conn, body, (reply) => {
      st.pending = false;
      if (this.active?.pin.board !== board || conn !== this.proposalDecisionConnection(ticket)) return;
      const taken = undo ? decided(reply, body) : reply.result === "hand_state" && reply.summary?.id === hand.id;
      if (taken) {
        st.confirmingUndo = false;
        const draft = this.handDraft(ticket, hand, true);
        if (draft) draft.receipt = reply.summary;
      }
      st.error = taken ? "" : reply.message || refused;
      this.refresh();
      if (taken && undo) this.loadNotes();
      this.emit();
    }, st, detail);
    if (sent === undefined) {
      st.pending = false;
      st.error = "Not connected.";
    }
    this.emit();
  }
  // Send one edit and wear it on the board until the host answers.
  edit(ticket, op, body, patch, extra = {}) {
    const board = this.active?.pin.board;
    if (!board || !ticket || !this.canEdit(op)) return false;
    // A session's own (a park, a hand) goes to its computer (T-1618); the
    // board's edits to the board's lead.
    const asleep = SESSION_EDITS.includes(op) && this.ownerAsleep(ticket);
    if (asleep) {
      this.editError = awayWords("Not sent", asleep);
      this.say(this.editError, undefined, undefined, { ticket: ticket.id, err: true });
      this.emit();
      return false;
    }
    const c = SESSION_EDITS.includes(op) ? this.via(ticket.id) : this.connection;
    const sent = this.write(c, { op, ticket: ticket.id, ...body }, "edit");
    const command = sent === undefined ? undefined : this.editTag(this.keyOf(c), sent);
    if (command === undefined) {
      this.editError = `Not sent: the connection dropped. Try again ${this.whenBack}.`;
      this.say(this.editError, undefined, undefined, { ticket: ticket.id, err: true });
      this.emit();
      return false;
    }
    this.editError = "";
    const item = this.edits.sent(command, { board, ticket: ticket.id, key: ticket.key, op, patch, ...extra, host: this.keyOf(c) });
    this.board.tickets = this.edits.wear(board, this.board.tickets, [item]);
    this.sync();
    return true;
  }
  // An edit's id: the request's, and on another computer than the paired
  // one, that computer's with it, as ids are each connection's own.
  editTag(key, id) {
    return !key || key === this.active?.pin.board ? id : `${key}#${id}`;
  }
  onEditReply(command, reply) {
    const item = this.edits.take(command);
    if (!item) return;
    if (item.op === "lower_hand_by_id") {
      const cur = this.currentTicket;
      const t = cur?.id === item.ticket ? cur : this.board?.tickets?.find((x) => x.id === item.ticket);
      const h = t?.person_hands?.find((x) => x.id === item.hand);
      const d = t && this.handDraft(t, { id: item.hand }, reply.result === "edited" && !!h);
      if (d) {
        d.lowering = false;
        if (reply.result === "edited" && h) {
          Object.assign(d, { open: false, detail: undefined, previousDraft: undefined });
          delete d.hidePreview;
          d.receipt = { ...h, status: "closed", waits: false, action: "", actions: [], closed_by: "person", closed_ms: Date.now() };
          if (this.currentTicket?.id === item.ticket && this.entry) {
            if (this.entry.handPin?.id === item.hand) this.entry.handPin = undefined;
            this.visitHands();
          }
        }
      }
    }
    if (reply.result === "rejected") {
      // A refused lower leaves its hand up, and the bar's stop with it.
      if (item.op === "lower_hand_by_id")
        for (const entry of this.sessions.entries.values()) {
          const stop = entry.handVisit?.find((h) => h.id === item.hand);
          if (stop) stop.lowering = false;
        }
      const what = {
        rename: "Not renamed",
        move: "Not moved",
        tag: "Tags not changed",
        workspace: "Workspace not changed",
        archive: item.restore ? "Not restored" : "Not archived",
        park: "Not parked",
        crown: item.on ? "Not crowned" : "Crown not taken off",
        lower_hand_by_id: "Hand not lowered",
      }[item.op];
      this.editError = `${what}: ${reply.message || "the terminal refused it."}`;
      this.say(this.editError, undefined, undefined, { ticket: item.ticket, board: item.board, err: true });
    } else if (reply.result === "edited" && item.moved)
      this.say(`Moved ${item.key} to ${item.patch.column}`, "two", undefined,
        { ticket: item.ticket, board: item.board, line: `Moved to ${item.patch.column}` });
    else if (reply.result === "edited" && item.op === "park")
      this.say(`Parked ${item.provider} on ${item.key}`, "two", undefined,
        { ticket: item.ticket, board: item.board, line: `Parked ${item.provider}` });
    else if (reply.result === "edited" && item.op === "crown")
      this.say(item.on ? `${item.key} wears the crown` : `Took the crown off ${item.key}`, "two", {
        label: "Undo",
        run: () => (item.was ? this.crownTicket(item.was, true) : this.crownTicket(item.ticket, !item.on)),
      }, { ticket: item.ticket, board: item.board, line: item.on ? "This ticket wears the crown" : "Took the crown off this ticket" });
    else if (reply.result === "edited" && item.op === "archive")
      this.say(`${item.restore ? "Restored" : "Archived"} ${item.key}`, "two", item.restore ? undefined : {
        label: "Restore",
        run: () => this.restoreTicket(item.ticket, item.key),
      }, { ticket: item.ticket, board: item.board, line: item.restore ? "Restored" : "Archived" });
    // The board that follows is the truth, the refusal's included.
    this.refresh();
    this.emit();
  }
  // The title, written over the ticket page's heading.
  startRename() {
    const ticket = this.board?.current;
    if (!ticket || !this.canEdit("rename") || this.editWaiting(ticket, "rename")) return;
    this.renaming = { ticket: ticket.id, text: ticket.title };
    this.focus = "rename";
    this.emit();
  }
  setRename(text) {
    if (!this.renaming) return;
    this.renaming.text = text;
    this.emit();
  }
  cancelRename() {
    if (!this.renaming) return;
    this.renaming = undefined;
    this.focus = "selection";
    this.emit();
  }
  confirmRename() {
    const ask = this.renaming;
    const ticket = ask && this.board?.tickets.find((t) => t.id === ask.ticket);
    const title = ask?.text.replace(/\s+/g, " ").trim();
    if (!ticket || !title) return;
    this.renaming = undefined;
    this.focus = "selection";
    if (title === ticket.title || !this.edit(ticket, "rename", { title }, { title })) this.emit();
  }
  // To another column, or to a slot in one: before the card `before` names,
  // or at the column's end. A drop where the card already is sends nothing.
  moveTicket(id, column, before = null) {
    const ticket = this.board?.tickets.find((t) => t.id === id);
    if (!ticket || !this.board.columns.includes(column) || before === id) return;
    const moved = ticket.column !== column;
    if (!moved) {
      const others = this.board.tickets.filter((t) => t.column === column && t.id !== id);
      const slot = before ? others.findIndex((t) => t.id === before) : others.length;
      const now = this.board.tickets.filter((t) => t.column === column).findIndex((t) => t.id === id);
      if (slot < 0 || slot === now) return;
    }
    this.edit(ticket, "move", { column, ...(before ? { before } : {}) }, { column }, { before, moved });
  }
  // One tag per group, as on the board: another on the group replaces it,
  // the worn one comes off. Only the board's own tags are offered.
  toggleTicketTag(id, tag) {
    const ticket = this.board?.tickets.find((t) => t.id === id);
    if (!ticket) return;
    const worn = (ticket.tags || []).some((t) => t.group === tag.group && t.name === tag.name);
    const tags = (ticket.tags || []).filter((t) => t.group !== tag.group);
    if (!worn) tags.push({ group: tag.group, name: tag.name, tint: tag.tint });
    tags.sort((a, b) => a.group - b.group);
    this.edit(ticket, "tag", { group: tag.group, ...(worn ? {} : { name: tag.name }) }, { tags });
  }
  // Its own worktree or the shared checkout (T-642), while the choice is
  // open: the card wears the pick at once, a worktree as one not cut yet.
  setWorkspace(id, worktree) {
    const ticket = this.board?.tickets.find((t) => t.id === id);
    const ws = ticket?.workspace;
    if (!ws?.open || (ws.kind === "worktree") === worktree) return;
    const workspace = { ...ws, kind: worktree ? "worktree" : "shared", state: worktree ? "planned" : "" };
    this.edit(ticket, "workspace", { worktree }, { workspace });
  }
  // Into the archive (T-737), the board's `a a`: the card leaves at once
  // and the sheet with it, and a page showing it goes back to the list. The
  // host refuses a ticket whose agent is awake, as the desk does.
  archiveTicket(id) {
    const ticket = this.board?.tickets.find((t) => t.id === id);
    if (!ticket || (ticket.agent && ticket.agent.state !== "sleeping") || this.editWaiting(ticket, "archive")) return;
    if (!this.edit(ticket, "archive", {}, {}, { restore: false })) return;
    if (this.cardSheet === id) this.cardSheet = undefined;
    if (this.detailOpen && this.board.selected === id) this.back();
    this.emit();
  }
  // Park the ticket's agent (T-1090), the board's `x`: the card wears it
  // asleep until the host answers, and the sheet stays open, so an archive
  // can follow. The host refuses an agent that is working again.
  parkAgent(id) {
    const ticket = this.board?.tickets.find((t) => t.id === id);
    const agent = ticket?.agent;
    if (!agent || agent.state === "sleeping" || this.editWaiting(ticket, "park")) return;
    if (!this.edit(ticket, "park", { session: agent.session }, { agent: { ...agent, state: "sleeping" } }, { provider: agent.provider }))
      return;
    this.emit();
  }
  // The crown (T-1182), the board's `^o`: on this ticket, taking it from
  // whichever wore it, or off it. The board wears it at once and the sheet
  // closes, as an archive's does, so the toast's Undo is in reach: it gives
  // the crown back to the ticket that wore it before, or takes it off. The
  // host refuses a ticket whose agent the crown started, as the desk does.
  crownTicket(id, on) {
    const ticket = this.board?.tickets.find((t) => t.id === id);
    if (!ticket || !!ticket.crown === on || this.editWaiting(ticket, "crown")) return;
    const was = on ? this.board.tickets.find((t) => t.crown)?.id : undefined;
    if (!this.edit(ticket, "crown", { on }, {}, { on, was })) return;
    if (this.cardSheet === id) this.cardSheet = undefined;
    this.emit();
  }
  // Back from the archive (T-737), the archive toast's Restore: the card
  // returns to the column it left when the host's board says so.
  restoreTicket(id, key) {
    if (!this.edit({ id, key }, "archive", { restore: true }, {}, { restore: true })) return;
    this.emit();
  }
  // The sheet that moves a ticket, sets its tags and, while it is open,
  // its workspace, opened from its line; it also archives it (T-737).
  // Whether a ticket's sheet has anything to offer: an edit this host takes,
  // or a workspace still open.
  opensCardSheet(ticket) {
    const workspace = this.canEdit("workspace") && !!ticket?.workspace?.open;
    // The sheet's crown choice is not drawn while another ticket wears it.
    const crown = this.canEdit("crown") && (!!ticket?.crown || !this.board?.tickets.some((t) => t.crown));
    const edits = ["move", "tag", "archive", "park"].some((op) => this.canEdit(op)) || crown;
    return !!ticket && (edits || workspace);
  }
  openCardSheet(id) {
    const ticket = this.board?.tickets.find((t) => t.id === id);
    if (!this.opensCardSheet(ticket)) return;
    this.cardSheet = id;
    this.needsOpen = false;
    this.editError = "";
    this.emit();
  }
  closeCardSheet() {
    if (!this.cardSheet) return;
    this.cardSheet = undefined;
    this.editError = "";
    this.focus = "card-line";
    this.emit();
  }

  // ---- new tickets -------------------------------------------------------
  // Whether a live host takes the create op now (phase 2's road).
  get canFile() {
    return this.live && !!this.connection?.features?.includes("create") && this.boardAllows("create");
  }
  // Whether this board's host collects mail (T-497), as it said when last
  // live: then a ticket can be written and sealed at any time.
  get collects() {
    return !!this.active?.collects;
  }
  get canSend() {
    return this.filesHere && (this.collects || this.canFile);
  }
  // Whether this board takes a new ticket at all (T-1613): a viewer's
  // does not, so no New ticket is offered.
  get filesHere() {
    return this.boardAllows("create");
  }
  // Whether a ticket's details can carry a picture now (T-670): it goes up
  // live, never through the mailbox, to a host that takes it before the
  // ticket exists.
  get canFilePictures() {
    return this.canFile && !!this.connection?.features?.includes("filed_pictures");
  }
  // Whether the details offer pictures (T-705): also while the terminal is
  // away, when it took them last time it was live. They wait in the draft.
  get offersTicketPictures() {
    return this.canFilePictures || (!this.live && !!this.active?.filedPictures);
  }
  // The one draft, for the board on screen; another board starts afresh.
  draft() {
    const board = this.active?.pin.board;
    if (this.composer.board !== board) {
      dropThumbs(this.composer);
      this.composer = emptyDraft(board);
    }
    const draft = this.composer;
    if (this.board && !this.board.open().includes(draft.column)) draft.column = this.board.landing();
    if (this.board)
      draft.tags = draft.tags.filter((t) =>
        this.board.allowedTags.some((a) => a.group === t.group && a.name === t.name),
      );
    return draft;
  }
  openComposer(column) {
    if (!this.board || !this.filesHere) return;
    const draft = this.draft();
    // A column that takes no new tickets files where `o` there would (T-1476).
    const files = column && this.board.filing(column);
    if (files) draft.column = files;
    draft.error = "";
    draft.open = true;
    this.sheetOpen = false;
    this.emit();
  }
  closeComposer() {
    if (!this.composer.open) return;
    this.composer.open = false;
    this.emit();
  }
  setComposer(field, value) {
    if (this.composer.sending) return;
    this.draft()[field] = value;
    this.composer.error = "";
    this.composer.waiting = false;
    this.emit();
  }
  // One tag per group, as on the board: picking another replaces it.
  toggleTag(tag) {
    const draft = this.draft();
    draft.waiting = false;
    const worn = draft.tags.some((t) => t.group === tag.group && t.name === tag.name);
    draft.tags = draft.tags.filter((t) => t.group !== tag.group);
    if (!worn) draft.tags.push(tag);
    this.emit();
  }
  sendTicket() {
    const draft = this.draft();
    const board = this.active?.pin.board;
    const title = draft.title.trim();
    if (!title || !board || draft.sending || draft.reading) return;
    if (!this.canSend) {
      draft.error = this.live
        ? "This terminal’s mesimon is too old to take tickets from here. Update it, then send again."
        : "Your terminal is out of reach, and its mesimon does not keep tickets while it is away.";
      this.emit();
      return;
    }
    if (byteCount(draft.description) > DESCRIPTION_MAX_BYTES) {
      draft.error = "Details must fit in 32 KiB.";
      this.emit();
      return;
    }
    const ticket = { title, description: draft.description, column: draft.column, tags: draft.tags.slice() };
    const held = new Map(draft.pictures.map((p) => [p.n, p]));
    const pictures = unlinked(ticket.description).filter((n) => held.has(n)).map((n) => held.get(n));
    if (pictures.length) {
      if (byteCount(asLinked(ticket.description, pictures)) > DESCRIPTION_MAX_BYTES) {
        draft.waiting = false;
        draft.error = "Details must fit in 32 KiB.";
        this.emit();
        return;
      }
      if (!this.canFilePictures) {
        if (this.offersTicketPictures) Object.assign(draft, { waiting: true, error: "" });
        else Object.assign(draft, {
          waiting: false,
          error: this.attachmentRefusal("Pictures", { ticket: null, feature: "filed_pictures", onSend: true, mails: this.collects }),
        });
        this.emit();
        return;
      }
      Object.assign(draft, { waiting: false, error: "" });
      return this.sendPicturedTicket(board, draft, ticket, pictures);
    }
    draft.waiting = false;
    if (this.collects) return this.sealTicket(board, draft, ticket);
    this.fileTicket(board, draft, ticket);
  }
  // The pictures the details name go up one by one, then the ticket that
  // links them (T-670), which the host files whole or not at all.
  async sendPicturedTicket(board, draft, ticket, pictures) {
    const current = () => this.composer === draft;
    // The pieces and the ticket go to one computer (T-1618).
    const conn = this.connection;
    const ids = await this.sendPictures(draft, pictures, undefined, current, conn);
    if (!ids) return;
    const uploads = [...ids.values()];
    if (!current()) return this.giveUp(conn, uploads);
    this.fileTicket(board, draft, ticket, linked(ticket.description, ids), uploads, conn);
  }
  // Sent live. Sent keeps the words as written, without the pictures'
  // links: the host lets a refused ticket's pictures go.
  fileTicket(board, draft, ticket, description = ticket.description, uploads = [], conn = this.connection) {
    const item = this.sent.add(board, ticket);
    this.startWhenLanded(draft, item);
    const c = conn;
    const id = this.write(c,
      { op: "create", ...ticket, description, tags: ticket.tags.map(({ group, name }) => ({ group, name })),
        ...(uploads.length ? { uploads } : {}) },
      sentContext(item),
    );
    if (id === undefined) {
      // Nothing left this browser: the draft stays, nothing is listed.
      this.sent.remove(item.id);
      this.giveUp(c, uploads);
      draft.error = `Not sent: the connection dropped. Send it again ${this.whenBack}.`;
      this.emit();
      return;
    }
    this.sent.sent(item, id, c.incarnation);
    // Its receipt is that computer's to give (T-1618).
    if (this.cluster.size > 1) item.host = this.keyOf(c);
    if (draft.replaces) this.sent.remove(draft.replaces);
    // The column stays for the next one; a run of tickets often shares it.
    dropThumbs(draft);
    Object.assign(draft, { open: false, title: "", description: "", tags: [], error: "", replaces: undefined, pictures: [], start: false });
    this.persistSent(board);
    this.sayOfSent("Sending to your board…", "clock");
    this.emit();
  }
  // Start an agent now (T-1208), the New ticket sheet's switch: filing a
  // ticket starts nothing, so the page asks for the start itself once the
  // ticket is on the board, with the same `start` any ticket takes. The
  // wish is this page's alone, kept in memory, and good for two minutes: a
  // ticket that lands tomorrow starts nothing.
  startWhenLanded(draft, item) {
    if (!draft.start || !this.canStart) return;
    (this.startsOnLanding ||= new Map()).set(item.id, Date.now());
  }
  startLanded(tickets) {
    if (!this.startsOnLanding?.size) return;
    const items = this.sent.forBoard(this.active?.pin.board);
    for (const [id, at] of [...this.startsOnLanding]) {
      const item = items.find((i) => i.id === id);
      if (!item || Date.now() - at > 120000 || !["sending", "local", "relay", "sent", "landed"].includes(item.status)) {
        this.startsOnLanding.delete(id);
        continue;
      }
      if (item.status !== "landed" || !item.ticket || !tickets.some((t) => t.id === item.ticket)) continue;
      this.startsOnLanding.delete(id);
      this.startAgent(item.ticket);
    }
  }
  setComposerStart(on) {
    const draft = this.draft();
    draft.start = !!on;
    this.emit();
  }
  onSentReply(id, reply) {
    const item = this.sent.get(id);
    if (!item) return;
    const before = item.status;
    this.sent.reply(item, reply);
    if (item.status !== before) {
      this.persistSent(item.board);
      if (item.status === "landed") this.sayOfSent(`Landed as ${item.key} in ${item.column}`, "two");
      else if (item.status === "rejected") this.sayOfSent(`Not created: ${item.message || "the terminal refused it"}`);
      else this.sayOfSent("Delivery unknown. Check the board before sending it again.");
    }
    if (item.status === "landed") this.refresh();
    this.emit();
  }
  // A ticket this browser filed was picked up at the desk (T-497): opened
  // there, or an agent started on it. Its ticks turn teal, once.
  notePickups(tickets) {
    const board = this.active?.pin.board;
    let last;
    for (const item of this.sent.forBoard(board)) {
      const picked = item.ticket && tickets.find((t) => t.id === item.ticket)?.picked;
      if (picked && this.sent.pickedUp(item, picked)) last = item;
    }
    if (!last) return;
    this.persistSent(board);
    this.sayOfSent(
      last.picked.by === "agent" ? `An agent started on ${last.key}` : `${last.key} was opened at your desk`,
      "picked",
    );
  }
  // ---- the mailbox (T-497): tickets for a host that may be away -----------
  // Sealed here and now, so it can wait in this browser, then at the relay,
  // for as long as the host is away. Only the host can open it.
  sealTicket(board, draft, ticket) {
    // For the board's lead (T-1618): the awake computer, else the paired one.
    const lead = this.mailLead;
    let envelope;
    try {
      const body = { ...ticket, tags: ticket.tags.map(({ group, name }) => ({ group, name })), written_at: Date.now() };
      envelope = JSON.parse(this.crypto.mail(JSON.stringify(this.sealPin(lead)), JSON.stringify(body)));
    } catch {
      draft.error = "Could not seal the ticket in this browser.";
      this.emit();
      return;
    }
    if (JSON.stringify(envelope).length > MAIL_BYTES) {
      draft.error = "Too long to wait at the relay. Shorten the details, or send it while your terminal is live.";
      this.emit();
      return;
    }
    const item = this.sent.add(board, ticket, Date.now(), envelope);
    if (lead !== board) item.host = lead;
    this.startWhenLanded(draft, item);
    if (draft.replaces) this.sent.remove(draft.replaces);
    dropThumbs(draft);
    Object.assign(draft, { open: false, title: "", description: "", tags: [], error: "", replaces: undefined, pictures: [], start: false });
    this.persistSent(board);
    if (!this.deposit(item))
      this.sayOfSent(
        this.link === "nonet"
          ? "Saved in this browser. It goes out when you’re back online."
          : "Saved in this browser. It goes out when the relay answers.",
        "clock",
      );
    else if (this.live) this.sayOfSent("Sending to your board…", "clock");
    this.emit();
  }
  // The computer whose mailbox a letter is in: its own, else the paired one.
  mailHost(item) {
    return item.host || this.active.pin.board;
  }
  // Hand a sealed ticket to the relay, once per socket.
  deposit(item) {
    if (item.status !== "local" || !item.envelope || this.depositing.has(item.id)) return false;
    // Sealed for a computer the seat removed since (T-1628): never left.
    if (this.goneHost(this.mailHost(item))) return false;
    if (!this.mailbox?.send({ kind: "deposit", board: this.mailHost(item), envelope: item.envelope })) return false;
    this.depositing.add(item.id);
    return true;
  }
  // Deposits and withdrawals belong to the mailbox socket. A host can
  // reconnect or a storage read finish while their answers are in flight.
  clearMailRequests() {
    this.depositing.clear();
    this.rerouting?.clear();
  }
  stopMail() {
    this.mailbox?.want(false);
    this.clearMailRequests();
  }
  // Ask what became of what is at the relay and hand over what waited here.
  mailReady({ peekAgain = true } = {}) {
    const board = this.active?.pin.board;
    if (!board || !this.sent) return;
    const atRelay = [...this.sent.forBoard(board), ...this.noteMail.forBoard(board), ...this.promptMail.forBoard(board)]
      .filter((i) => i.status === "relay");
    // Each computer's mailbox is its control board's (T-1618).
    for (const key of this.clusterKeys) {
      const ids = atRelay.filter((i) => (i.host || board) === key).map((i) => i.id).slice(-128);
      if (key === board || ids.length) this.mailbox.send({ kind: "sync", board: key, ids });
    }
    for (const item of this.sent.waiting(board)) this.deposit(item);
    for (const item of this.noteMail.waiting(board)) this.deposit(item);
    for (const item of this.promptMail.waiting(board)) this.deposit(item);
    if (peekAgain) for (const key of this.clusterKeys) this.peeks.again(key);
    this.rerouteMail();
    this.peekShelf();
    this.emit();
  }
  // The terminal is out of reach: ask the relay for what it left this
  // browser (T-698), once a spell.
  peekShelf() {
    const board = this.active?.pin.board;
    if (!board || this.live || !this.down || this.kept || !this.mailbox?.ready) return;
    for (const key of this.clusterKeys)
      if (this.peeks.want(key)) {
        // A new peek's frames replace what the last one gave for that computer.
        this.shelves?.delete(key);
        this.mailbox.send({ kind: "peek", board: key });
      }
  }
  // The computer new away-mail is sealed for: the board's lead.
  get mailLead() {
    const board = this.active?.pin.board;
    if (this.cluster.size > 1 && this.live) return this.keyOf(this.connection) || board;
    // The paired computer removed from the seat (T-1628): one that remains.
    return this.cluster.revoked(board) ? this.cluster.list()[0]?.key : board;
  }
  // The shelf's items, opened with the host key this browser pinned: the
  // board first, since a conversation is laid on its agent.
  onShelf(items, key = this.active?.pin.board) {
    if (this.live || !this.active) return;
    this.retryPeers();
    const pin = JSON.stringify(this.pinOf(key));
    const opened = [];
    for (const item of Array.isArray(items) ? items : []) {
      try {
        const body = shelfItem(JSON.parse(this.crypto.shelf(pin, JSON.stringify(item))));
        if (body) opened.push(body);
      } catch {
        // Not the terminal's seal: not the terminal's words.
      }
    }
    opened.sort((a, b) => Number(b.kind === "board") - Number(a.kind === "board") || (b.at || 0) - (a.at || 0));
    // A shelved board under this computer's seal names the seat's removed
    // computers as a live one does (T-1628).
    let cut = false;
    for (const item of opened)
      if (item.kind === "board" && Array.isArray(item.board.revoked_hosts) && item.board.revoked_hosts.length)
        cut = this.revokeHosts(key, item.board) || cut;
    if (!this.active || this.active.revoked || this.cluster.revoked(key) ||
      (key !== this.active.pin.board && !this.cluster.host(key))) return this.sync();
    // The paired computer's own shelved board says who it is (while at least
    // as new as what this page holds from it) and merges any peer entries it
    // carries by each peer's own timestamp (T-1630, T-1682), so a newer bare
    // shelf never suppresses a sibling pin on an older shelf while older
    // shelves never downgrade newer pins or names, nor override a live answer.
    const own = key === this.active.pin.board;
    const boardId = this.active.pin.board;
    const rosterAt = this.peerRosterAt?.has(boardId) ? this.peerRosterAt.get(boardId) : -1;
    for (const item of opened)
      if (item.kind === "board" && item.at <= rosterAt) item.board = withoutPeerHosts(item.board);
    const beforeSize = this.cluster.size;
    if (own)
      for (const item of opened)
        if (item.kind === "board") {
          if (item.at <= rosterAt) continue;
          const heldAt = Math.max(this.cluster.host(key)?.at || 0, this.peerShelfAt?.get(key) || 0, rosterAt);
          const ownFresh = item.at >= heldAt;
          const ownTie = heldAt > 0 && item.at === heldAt;
          if (this.peersKnown(key)) {
            if (item.at > (this.peerShelfAt?.get(key) || 0)) (this.peerShelfAt ||= new Map()).set(key, item.at);
          } else {
            const prev = this.pendingShelfHost?.get(key);
            if (!prev || item.at > prev.at)
              (this.pendingShelfHost ||= new Map()).set(key, { at: item.at, reply: item.board });
            else if (item.at === prev.at) {
              const mergedReply = { ...prev.reply };
              for (const f of ["team_board", "host_device", "host_name"])
                if (typeof item.board[f] === "string" && item.board[f] && (!mergedReply[f] || item.board[f] > mergedReply[f]))
                  mergedReply[f] = item.board[f];
              this.pendingShelfHost.set(key, { at: item.at, reply: mergedReply });
            }
          }
          if (ownFresh || item.board.peer_hosts?.length)
            this.learnHost(this.active, item.board, { shelved: true, at: item.at, ownFresh, ownTie });
        }
    const shelves = (this.shelves ||= new Map());
    shelves.set(key, [...(shelves.get(key) || []), ...opened]);
    if (this.cluster.size <= 1) {
      for (const item of opened) {
        // Held for routing: its cards name where each session is held.
        if (own && item.kind === "board") this.cluster.remembered(key, item.board, item.at, true);
        this.takeShelved(item);
      }
      // A team board on one computer keeps where its sessions were seen (T-1670).
      if (own && this.active.team) this.persistPeers(key);
      this.sync();
      return;
    }
    // Every computer's shelf as one (T-1618): the boards merged as live
    // ones are, the newest notes and conversation page whoever wrote them.
    // A shelf comes in frames: each adds to what that computer gave.
    const merged = mergeShelves([...shelves].map(([host, items]) => ({ host, items })));
    let grew = this.cluster.size > beforeSize;
    for (const item of merged.filter((i) => i.kind === "board"))
      grew = this.cluster.remembered(item.host, item.board, item.at, true) || grew;
    // A removed computer's tickets and sessions leave the board at once.
    const whole = (grew || cut) && this.cluster.merged();
    // What each computer's shelf gave is kept, as a live answer is, so a
    // reload shows it before the relay is read again (T-1634).
    if (grew) this.persistPeers(this.active.pin.board);
    if (whole) {
      // Laid even when an older computer's board is the one that arrived:
      // it adds its tickets and sessions to the newer one's. Never over a
      // board this page remembered newer than every shelf (T-1634).
      const at = Math.max(...this.cluster.list().map((h) => h.at || 0));
      if (!this.board) {
        this.board = this.makeBoard(this.active.selected);
        this.boards.set(this.active.pin.board, this.board);
      }
      if (this.board.shelved || at > (this.board.receivedAt || 0)) {
        this.board.update(whole.reply, { cached: true, at, shelved: true });
        this.rememberBoard();
      } else if (this.board.cached && this.board.keepNewerHolders(whole.reply.tickets, at, ledgerOf(whole.reply))) this.rememberBoard(undefined, { holders: true });
    }
    for (const item of merged.filter((i) => i.kind !== "board")) this.takeShelved(item);
    this.sync();
  }
  // Each lands where a live answer would, unless this page holds newer.
  takeShelved(item) {
    const board = this.active.pin.board;
    if (item.kind === "board") {
      // The paired computer's own seat only (T-1667): a card naming another
      // holder carries none of the paired computer's agent.
      const shelf = ownSeats(item.board, item.board.host_device || this.active.device);
      if (this.board && item.at <= (this.board.receivedAt || 0)) {
        if (this.board.cached && this.board.keepNewerHolders(shelf.tickets, item.at, ledgerOf(shelf))) this.rememberBoard(undefined, { holders: true });
        return;
      }
      if (!this.board) {
        this.board = this.makeBoard(this.active.selected);
        this.boards.set(board, this.board);
      }
      this.board.update(shelf, { cached: true, at: item.at, shelved: true });
      this.rememberBoard();
    } else if (item.kind === "notes") {
      const book = this.noteBook();
      if ((book.entry(item.ticket)?.at || 0) >= item.at) return;
      const stamp = this.board?.tickets.find((t) => t.id === item.ticket)?.noted;
      book.listed(item.ticket, item.notes, stamp, item.at, true, this.summarySubtasks);
      for (const body of item.bodies) book.read(item.ticket, body, item.at, true);
    } else if (item.kind === "transcript") {
      const ticket = this.board?.tickets.find((t) => t.id === item.ticket);
      if (ticket?.agent?.session !== item.session) return;
      const entry = this.sessions.get(board, ticket);
      if (entry.chat && (entry.chatAt || 0) >= item.at) return;
      entry.chat = mergePage(undefined, {}, item.page);
      entry.chatPendingTail = undefined;
      this.landWords(entry);
      this.placeLines(entry);
      entry.chatAt = item.at;
      entry.chatError = "";
    }
  }
  onMail(wire) {
    // A withdraw this page sent to move the letter to an awake computer.
    if (wire.kind === "withdrawn" && this.rerouting?.has(wire.id)) {
      this.onRerouted(wire);
      return this.sync();
    }
    const note = wire.id && this.noteMail.get(wire.id);
    if (note) return this.onNoteMail(wire, note);
    const letter = wire.id && this.promptMail.get(wire.id);
    if (letter) return this.onPromptMail(wire, letter);
    const item = wire.id && this.sent.get(wire.id);
    if (wire.kind === "deposited" && item) {
      this.depositing.delete(item.id);
      const before = item.status;
      this.sent.deposited(item);
      if (before !== item.status) {
        this.persistSent(item.board);
        if (!this.live) this.sayOfSent("Sent. It waits at the relay, sealed.", "one");
      }
    } else if (wire.kind === "refused" && item) {
      this.depositing.delete(item.id);
      // Transient: it stays in this browser and goes again with the socket.
      if (wire.code === "unavailable") return;
      const why = {
        denied: "this browser may no longer leave tickets for this board. Pair it again.",
        lapsed: "your terminal's access to the relay has lapsed. Enter a new license key in its Sharing dialog.",
        capacity: "too many tickets are waiting at the relay.",
        too_large: "it is too long to wait at the relay. Send it while your terminal is live.",
      }[wire.code] || "the relay did not keep it.";
      this.sent.reply(item, { result: "rejected", message: why });
      this.persistSent(item.board);
      this.sayOfSent(`Not sent: ${why}`);
    } else if (wire.kind === "withdrawn" && item) {
      const editing = item.editing;
      item.editing = false;
      if (wire.removed) {
        this.sent.withdrawn(item);
        this.persistSent(item.board);
        if (editing) this.editWords(item, editing);
        else this.sayOfSent("Unsent. The relay deleted it.");
      } else this.say("Too late to take back: your terminal has it.");
    } else if (wire.kind === "mailbox" && this.clusterKeys.includes(wire.board)) {
      for (const state of wire.items || []) {
        const mine = this.sent.get(state.id) || this.noteMail.get(state.id) || this.promptMail.get(state.id);
        if (!mine) continue;
        if (state.stage === "answered" && state.receipt) this.onReceipt(mine, state.receipt);
        else if (state.stage === "gone" && this.promptMail.get(mine.id)) {
          this.promptMail.gone(mine);
          this.persistPrompt(mine);
        } else if (state.stage === "gone" && this.noteMail.get(mine.id)) {
          this.noteMail.gone(mine);
          this.persistNotes(mine.board);
        } else if (state.stage === "gone") {
          this.sent.gone(mine);
          this.persistSent(mine.board);
        }
      }
    } else if (wire.kind === "shelf" && this.clusterKeys.includes(wire.board)) {
      this.onShelf(wire.items, wire.board);
    } else if (wire.kind === "receipt" && this.clusterKeys.includes(wire.board)) {
      const id = wire.receipt?.id;
      const mine = id && (this.sent.get(id) || this.noteMail.get(id) || this.promptMail.get(id));
      if (mine) this.onReceipt(mine, wire.receipt);
    }
    this.emit();
  }
  // Only the host's own seal counts: a receipt that does not open under the
  // pinned host key is not an answer, whoever sent it.
  onReceipt(item, receipt) {
    let body;
    try {
      body = JSON.parse(this.crypto.receipt(JSON.stringify(this.pinOf(item.host)), JSON.stringify(receipt)));
    } catch {
      return;
    }
    if (this.noteMail.get(item.id)) this.onNoteReply(item.id, body);
    else if (this.promptMail.get(item.id)) this.onPromptReply(item, body);
    else this.onSentReply(item.id, body);
  }
  // Take a ticket back before the host has it: in this browser at once, at
  // the relay on its word.
  unsendSent(id) {
    const item = this.sent.get(id);
    if (!item) return;
    if (item.status === "local") {
      this.sent.withdrawn(item);
      this.persistSent(item.board);
      this.sayOfSent("Unsent. It never left this browser.");
      this.emit();
    } else if (item.status === "relay") {
      if (!this.mailbox?.send({ kind: "withdraw", board: this.mailHost(item), id }))
        this.say("Unsending needs the relay. Try again when you’re back online.");
      this.emit();
    }
  }
  editWords(item, words = item) {
    const draft = this.draft();
    if (draft.sending) return;
    dropThumbs(draft);
    Object.assign(draft, {
      pictures: [],
      title: words.title,
      description: words.description,
      column: words.column,
      tags: words.tags.slice(),
      error: "",
      replaces: item.id,
    });
    this.openComposer(this.board?.columns.includes(words.column) ? words.column : undefined);
  }
  // Unknown or refused: back to the sheet, and the old entry goes once the
  // new one is sent. Still waiting: taken back first, then edited.
  editSent(id) {
    const item = this.sent.get(id);
    if (!item || ["landed", "sending", "withdrawn"].includes(item.status)) return;
    if (item.status === "local") {
      const words = { title: item.title, description: item.description, column: item.column, tags: item.tags };
      this.sent.withdrawn(item);
      this.persistSent(item.board);
      return this.editWords(item, words);
    }
    if (item.status === "relay") {
      const words = { title: item.title, description: item.description, column: item.column, tags: item.tags };
      if (this.mailbox?.send({ kind: "withdraw", board: this.mailHost(item), id })) item.editing = words;
      else this.say("Editing needs the relay. Try again when you’re back online.");
      this.emit();
      return;
    }
    this.editWords(item);
  }
  discardSent(id) {
    const item = this.sent.get(id);
    if (!item || ["sending", "local", "relay"].includes(item.status)) return;
    this.sent.remove(id);
    this.persistSent(item.board);
    this.emit();
  }
  // The tickets this browser filed, by id; one set per render.
  sentHere() {
    if (this.hereAt !== this.version) {
      this.hereAt = this.version;
      const board = this.active?.pin.board;
      this.here = new Set(this.sent.forBoard(board).filter((i) => i.ticket).map((i) => i.ticket));
    }
    return this.here;
  }
  // A toast says what just happened, whichever view is open. The caller emits.
  // News `about` a ticket ({ ticket, board?, line?, err?, start? }) said
  // while its conversation is on screen is a line there instead (T-1245),
  // worded for it (`line`, the toast's own words when none): no pill over
  // the words. Said anywhere else, it is the pill alone, as before.
  say(text, tick, action, about) {
    // Two ticks is "it arrived": the one moment the phone taps.
    if (tick === "two" || tick === "picked") this.tap();
    if (about) {
      const line = this.addLine(about, about.line ?? text, tick, action);
      if (line) return line;
    }
    clearTimeout(this.toastTimer);
    const toast = (this.toast = { id: ++this.toastId, text, tick, action });
    const item = about?.start;
    if (item?.kind === "resume" && this.resumeVisible?.(item.ticket, item.status === "started"))
      toast.inline = item.ticket;
    this.toastTimer = setTimeout(() => {
      if (this.toast === toast) {
        this.toast = undefined;
        this.emit();
      }
    }, action ? 6000 : 2800);
  }
  // What became of a ticket this browser filed: Sent shows that in its feed,
  // so it is said only elsewhere. Anything Sent does not list (a letter for
  // an agent, a note, a start) goes through say() and is said there too (T-902).
  sayOfSent(text, tick) {
    if (this.board?.mode !== "sent") this.say(text, tick);
  }
  // One line of a ticket's news (T-1245), kept when it is said where it is
  // seen: the conversation on screen, or for a start the transcript pane,
  // whose receipt says it until the conversation is drawn. It is placed
  // after what the page held of the conversation: `after` is its end, -1
  // before any of it was written, undefined when none was read yet
  // (`placeLines` sets it at the first read). A start's line holds the
  // start and reads as it goes. The line kept, or false, and nothing kept,
  // when not seen.
  addLine(about, text, tick, action) {
    const board = about.board || this.active?.pin.board;
    if (!board) return false;
    if (!this.seatShown(about.session)) return false;
    if (!(about.start ? this.paneOnScreen(board, about.ticket) : this.chatOnScreen(board, about.ticket))) return false;
    const ticket = this.boards.get(board)?.tickets.find((t) => t.id === about.ticket) ||
      (board === this.active?.pin.board ? this.board?.tickets.find((t) => t.id === about.ticket) : undefined);
    // A tail held beside a reader scrolled up (T-1599) is where it was said.
    const entry = about.answerEntry ? about.answerEntry : about.session ? this.sessions.get(board, ticket, about.session, { helper: true })
      : ticket?.agent ? this.sessions.get(board, ticket) : undefined;
    const chat = entry?.chatPendingTail || entry?.chat;
    const at = Date.now();
    let tickets = this.lines.get(board);
    if (!tickets) this.lines.set(board, (tickets = new Map()));
    const list = tickets.get(about.ticket) || [];
    const line = {
      id: ++this.lineId,
      at,
      // A line from another conversation than the one shown leads it: an
      // empty seat's start, before its agent wrote anything, leads the new one.
      conversation: chat?.conversation,
      after: chat ? chat.end : entry || about.session ? undefined : -1,
      session: about.session,
      answerSession: about.answerEntry?.session,
      text,
      tick,
      err: !!about.err,
      start: about.start,
      stop: about.stop,
      action,
      until: action ? at + LINE_ACTION_MS : 0,
    };
    list.push(line);
    if (list.length > LINES_KEPT) list.splice(0, list.length - LINES_KEPT);
    tickets.set(about.ticket, list);
    if (action) setTimeout(() => this.emit(), LINE_ACTION_MS);
    return line;
  }
  // What the composer's line would say, said in the conversation instead
  // while that is on screen (T-1312): nothing reads under the field there.
  // A receipt keeps one line, which reads on as the receipt moves; what
  // the conversation already shows says nothing: a prompt on its way or
  // in is its ghost, queued words their row, an answer going in its card,
  // words taken back the field holding them again, and one that did not go,
  // or may not have, says so under its own bubble (T-2143).
  tell(entry) {
    const receipt = entry?.latest;
    if (!receipt || !this.chatOnScreen(entry.board, entry.ticket)) return;
    const status = receipt.status;
    const shown = status === "awaiting_delivery" || ghostly(receipt) ||
      (status === "queued" && !receipt.replaced) || receipt.op === "take_back" || receipt.taken || saidByBubble(receipt);
    if (shown || !entry.delivery) return;
    const err = ["rejected", "unknown"].includes(status);
    const tick = err ? null : receiptTick(status);
    const kept = receipt.line && this.lines.get(entry.board)?.get(entry.ticket)?.includes(receipt.line);
    if (kept) Object.assign(receipt.line, { text: entry.delivery, tick, err });
    else receipt.line = this.addLine({
      ...this.aboutEntry(entry), err, answerEntry: receipt.answers ? entry : undefined,
    }, entry.delivery, tick) || undefined;
  }
  // Whose news a line is (T-2109): a helper's by its session, the ticket's
  // own agent's without one. Only the agent on screen shows its own.
  aboutEntry(entry) {
    return { board: entry.board, ticket: entry.ticket, session: entry.helper ? entry.session : undefined };
  }
  seatShown(session) {
    const current = this.board?.current;
    return (this.viewingHelper(current) ? this.activeAgent(current)?.session : undefined) === session;
  }
  // Words that did not go, and why: under the field, or in the
  // conversation while that is on screen (T-1312).
  refuse(entry, words) {
    entry.delivery = entry.refused = words;
    this.addLine({ ...this.aboutEntry(entry), err: true }, words);
    this.sync();
  }
  // A picture refused (`entry.error`), said as words that did not go.
  refuseError(entry) {
    const words = entry.error;
    entry.error = "";
    this.refuse(entry, words);
  }
  linesOf(ticket) {
    const board = this.active?.pin.board;
    const list = (ticket && this.lines.get(board)?.get(ticket.id)) || [];
    const session = this.viewingHelper(ticket) ? this.activeAgent(ticket)?.session : undefined;
    // A wake that waits its turn is the mascot's label and its bubble's words.
    // An answer's line stays with the very session it was given to.
    const seat = this.activeAgent(ticket)?.session;
    const shown = (line) => line.session === session && (!line.answerSession || line.answerSession === seat) &&
      !(line.start?.session && line.start.status === "queued");
    return list.every(shown) ? list : list.filter(shown);
  }
  dropLine(board, ticket, line) {
    const list = this.lines.get(board)?.get(ticket);
    const at = list ? list.indexOf(line) : -1;
    if (at >= 0) list.splice(at, 1);
  }
  // An unconfirmed Stop on a lost socket may never have reached the pane;
  // one the host answered stays until a board shows the turn over.
  lostStops(host) {
    for (const entry of this.sessions.entries.values())
      if (entry.stop && (!host || entry.stop.host === host)) entry.stop.pending = 0;
    for (const tickets of this.lines.values())
      for (const list of tickets.values())
        for (let i = list.length - 1; i >= 0; i--) {
          const stop = list[i].stop;
          if (!stop || (host && stop.host !== host)) continue;
          stop.pending = 0;
          if (!stop.sent) list.splice(i, 1);
        }
  }
  // Once the turn a Stop asked to end is no longer running, its pending line
  // goes: the conversation's own row says what happened.
  settleStops(id = this.active?.pin.board, board = this.board) {
    const tickets = id && board && this.lines.get(id);
    if (!tickets) return;
    for (const [ticketId, list] of tickets) {
      if (!list.some((l) => l.stop)) continue;
      const card = board.tickets.find((t) => t.id === ticketId);
      const agent = card?.agent;
      const memory = board.cached || (id === this.active?.pin.board && !!this.ownerAsleep(card));
      for (let i = list.length - 1; i >= 0; i--) {
        const line = list[i];
        const stop = line.stop;
        if (!stop) continue;
        if (memory && !((board.receivedAt || 0) >= line.at)) continue;
        const running = agent?.session === stop.session && ["starting", "working"].includes(agent.state) &&
          !(stop.state === "working" && stop.since != null && agent.since != null && agent.since !== stop.since);
        if (!running) list.splice(i, 1);
        else if (!memory && stop.state === "starting" && agent.state === "working") {
          stop.state = "working";
          stop.since = agent.since;
        }
      }
    }
  }
  // The first read of a conversation places the lines said before it.
  placeLines(entry) {
    for (const line of this.lines.get(entry.board)?.get(entry.ticket) || [])
      if (line.after === undefined && line.session === (entry.helper ? entry.session : undefined) &&
          (!line.answerSession || line.answerSession === entry.session)) {
        const chat = entry.chatPendingTail || entry.chat;
        line.after = chat.end;
        line.conversation = chat.conversation;
      }
  }
  // A line's button, once and while it is offered.
  lineAction(line) {
    if (!line.action || Date.now() >= line.until) return;
    line.until = 0;
    this.emit();
    line.action.run();
  }
  // Whether `ticket`'s page shows its transcript pane (T-1245): the ticket
  // open on screen, on neither Details nor Notes nor a note.
  paneOnScreen(board, id) {
    const ticket = this.board?.current;
    if (board !== this.active?.pin.board || ticket?.id !== id) return false;
    // Board hides the detail pane behind a drawer only above 1100px.
    const open = narrow() ? this.detailOpen
      : this.board.mode !== "board" || this.detailOpen || matchMedia("(max-width: 1100px)").matches;
    return open && !this.viewOf(ticket) && this.paneAt(ticket) === 0;
  }
  // And whether that pane draws the conversation, where its lines read.
  chatOnScreen(board, id) {
    const current = this.board?.current;
    const agent = current ? this.activeAgent(current) : undefined;
    return this.paneOnScreen(board, id) && !!agent && this.chatShown &&
      (agent.state !== "sleeping" || !!this.entry?.chat);
  }
  // Swiped away (T-628): gone without its button's action.
  dismissToast() {
    clearTimeout(this.toastTimer);
    this.toast = undefined;
    this.emit();
  }
  // The toast's button, once.
  toastAction() {
    const action = this.toast?.action;
    this.toast = undefined;
    this.emit();
    action?.run();
  }

  // ---- notes (T-532) ---------------------------------------------------------
  // Whether this board's host has notes, as it said when last live.
  get notesHere() {
    return !!this.active?.notes;
  }
  get summarySubtasks() {
    return this.live ? !!this.connection?.features?.includes("summary_subtasks") : !!this.active?.summarySubtasks;
  }
  // A local edit, even at the same base revision, has no host answers.
  // While away the last authorized list can still be read as stale.
  summaryRows(ticket, row, body, pending) {
    if (row?.helper || isCrownRow(row)) return [];
    if (!this.summarySubtasks) return extract(body);
    const book = this.noteBook();
    const current = !this.live || book.current(ticket.id, ticket.noted, true);
    const subtasks = !pending && current ? book.entry(ticket.id)?.subtasks : undefined;
    return extract(body, { id: row?.id, rev: row?.rev, subtasks });
  }
  // An edit goes through the mailbox when the host collects mail, live or
  // away, as a ticket does; else over the live channel, while it is live.
  get canWriteNotes() {
    return this.notesHere && this.boardAllows("notes") && (this.collects || (this.live && !!this.connection?.features?.includes("notes")));
  }
  // Whether a picture can go into a note now (T-629): it goes up over the
  // live channel, never through the mailbox, to a host that takes it.
  canAddPicturesOn(conn = this.connection) {
    return this.notesHere && this.boardAllows("notes") && this.live && !!conn?.online &&
      (this.collects || !!conn.features?.includes("notes")) && !!conn.features?.includes("pictures");
  }
  // True when the phone itself has no relay reach (kept offline copy, browser
  // offline, or relay unreachable): picks are neither offered nor accepted.
  get phoneOffline() {
    return this.kept || !this.online || this.link === "relay";
  }
  // The connection a prompt or start on `ticket` and its uploads go over.
  promptConnection(ticket = this.board?.current) {
    return this.targetOf(ticket, this.composerStarts(ticket));
  }
  targetLive(ticket = this.board?.current) {
    const conn = this.promptConnection(ticket);
    return this.hostLive(ticket) && !this.board?.cached && !!conn?.online;
  }
  // Whether the computer the words go to takes `feature`; `away` is the
  // answer while it is not live and cannot say.
  targetTakes(feature, away) {
    const ticket = this.board?.current;
    const conn = this.promptConnection(ticket);
    return this.hostLive(ticket) && conn?.online ? !!conn.features?.includes(feature) : away;
  }
  // The computer's own name: `pinnedConn`'s, else the one the words on
  // `ticket` go to. "" where nobody named it.
  computerName(ticket = this.board?.current, pinnedConn = undefined) {
    const route = !pinnedConn && ticket && this.routeOf(ticket.id, ticket);
    const conn = pinnedConn || (ticket ? this.promptConnection(ticket) : this.connection);
    const key = conn && !conn.nowhere && this.keyOf(conn);
    const board = this.active?.pin?.board;
    const named = route
      ? route.name || (route.key && this.cluster?.host(route.key)?.name)
      : (key && this.cluster?.host(key)?.name) ||
        (pinnedConn && key && this.peerLists.get(board)?.find((p) => p.pin?.board === key)?.name) ||
        ((!key || key === board) ? this.active?.hostName : "");
    const name = typeof named === "string" ? named.trim() : "";
    return ["Computer", "Another computer"].includes(name) ? "" : name;
  }
  attachmentWaitStatus(ticket = this.board?.current, items = draftPictures(this.entry)) {
    if (!items?.length || this.targetLive(ticket)) return "";
    if (this.kept || !this.online) return `${attachmentKind(items)} need a connection · you’re offline`;
    if (this.link === "relay") return `${attachmentKind(items)} need a connection · relay unreachable`;
    const where = this.computerName(ticket) || "your terminal";
    return `${attachmentKind(items)} wait here · waiting for ${where}`;
  }
  // Why pictures or files cannot be added or sent right now, and what to do.
  attachmentRefusal(what, { ticket = this.board?.current, conn: pinnedConn, feature, onSend = false, mails = false, verb = "Not sent", action = "send" } = {}) {
    const Action = action[0].toUpperCase() + action.slice(1);
    const queue = action === "save" ? "save" : "queue";
    const next = (when) => `${action} again ${when}${mails ? `, or remove them to ${queue} the words now` : ""}.`;
    if (this.kept || !this.online) {
      if (!onSend) return `${what} need a connection (you’re offline). Try again when you’re back online.`;
      const target = this.computerName(ticket, pinnedConn) || "your terminal";
      return `${verb}: you’re offline. ${what} go up only while ${target} is live; ${next("when you’re back online")}`;
    }
    if (!pinnedConn) {
      const away = ticket ? this.holderAway(ticket) : undefined;
      if (away)
        return onSend
          ? `${verb}: ${hostState(away)}. ${what} go up only while it is live; ${action} again once this page can reach it.`
          : `${hostState(away)}. ${what} go up only while it is live; try again once this page can reach it.`;
      const asleep = ticket ? this.ownerAsleep(ticket) : undefined;
      if (asleep)
        return onSend
          ? `${verb}: ${hostState(asleep)}. ${what} go up only while it is live; ${next(`when ${asleep.name} is back`)}`
          : `${hostState(asleep)}. ${what} go up only while it is live; try again when ${asleep.name} is back.`;
    }
    const conn = pinnedConn || (ticket ? this.promptConnection(ticket) : this.connection);
    if (!this.live || !conn?.online) {
      const target = this.computerName(ticket, pinnedConn) || "your terminal";
      const connecting = !pinnedConn && this.link === "connecting" && !this.terminalAway;
      const why = this.link === "relay"
        ? "the relay is out of reach"
        : connecting
          ? `still connecting to ${target}`
          : `${target} is out of reach`;
      const when = connecting ? "once it connects" : `when ${target} is back`;
      if (!onSend)
        return this.link === "relay"
          ? `${what} need a connection (the relay is out of reach). Try again when you’re back online.`
          : `${what} need ${target} live (${why}). Try again ${when}.`;
      return `${verb}: ${why}. ${what} go up only while ${target} is live; ${next(when)}`;
    }
    const needed = feature
      ? [feature]
      : what === "Pictures"
        ? ["ask_pictures"]
        : what === "Files"
          ? ["ask_files"]
          : ["ask_pictures", "ask_files"];
    if (needed.every((f) => conn.features?.includes(f))) {
      const target = this.computerName(ticket, pinnedConn) || "your terminal";
      return onSend
        ? `${verb}: ${target} is live now. ${Action} again.`
        : `${target[0].toUpperCase() + target.slice(1)} is live now. Try again.`;
    }
    const where = this.computerName(ticket, pinnedConn) || "your computer";
    return onSend
      ? `${verb}: ${what.toLowerCase()} need a newer mesimon on ${where}. Update mesimon there, or press U on its board if you already updated, then ${action} again.`
      : `${what} need a newer mesimon on ${where}. Update mesimon there, or press U on its board if you already updated, then try again.`;
  }
  // Whether a picture can go with the words to an agent (T-853): over the
  // live channel, to the computer that keeps it with the ticket.
  get canAskPictures() {
    return this.targetTakes("ask_pictures", false);
  }
  get canAskFiles() {
    return this.targetTakes("ask_files", false);
  }
  // Whether a picture can be picked into the words (T-1382, T-1980): offered
  // while the phone is online with the relay whenever the target is not live
  // (capability unknown across camera or reconnect drops) or its live features
  // include `ask_pictures`. Never offered on the offline kept page.
  get offersAskPictures() {
    return !this.phoneOffline && this.targetTakes("ask_pictures", true);
  }
  get offersAskFiles() {
    return !this.phoneOffline && this.targetTakes("ask_files", true);
  }
  // The same for a note's pictures: wherever its words can be saved while
  // away online, or when the live host takes pictures.
  get offersNotePictures() {
    return !this.phoneOffline && this.canWriteNotes && (!this.live || !!this.connection?.features?.includes("pictures"));
  }
  // Pictures picked or pasted into the composer (T-853, T-1980), named in
  // the draft as a note's are; refused when the phone itself is offline or on
  // the kept page, and kept in the draft when the phone is online with the
  // target computer not live.
  async addPromptPictures(files, at) {
    const entry = this.entry;
    if (!entry || !files.length || entry.sending) return;
    if (this.phoneOffline) return this.refuse(entry, this.attachmentRefusal("Pictures"));
    if (this.editDraft(entry)) at = 0;
    const placed = await this.readPictures(entry, "draft", files, at, () => this.entry === entry);
    // A picture this browser cannot read is said where the words' news is.
    if (entry.error) this.refuseError(entry);
    return placed;
  }
  async addPromptFiles(files, at) {
    const entry = this.entry;
    if (!entry || !files.length) return;
    if (this.phoneOffline) return this.refuse(entry, this.attachmentRefusal("Files"));
    if (this.board?.current?.file_tools_off) return this.refuse(entry, "Board tools are off for this ticket.");
    if (entry.sending) return;
    if (this.editDraft(entry)) at = 0;
    const placed = await this.readPictures(entry, "draft", files, at, () => this.entry === entry, true);
    if (entry.error) this.refuseError(entry);
    return placed;
  }
  removePromptPicture(n) {
    if (!draftPictures(this.entry).some(p => p.n === n) || this.entry.sending) return;
    this.editDraft(this.entry);
    this.dropPicture(this.entry, "draft", n);
  }
  // The notes of the ticket on screen, asked for again only when the board's
  // digest of them moved; then the body the page shows and does not hold.
  loadNotes() {
    const c = this.connection;
    const ticket = this.board?.current;
    if (!ticket || !this.live || this.board.cached || !c?.features?.includes("notes")) return;
    if (narrow() && !this.detailOpen) return;
    const book = this.noteBook();
    const stamp = ticket.noted || "";
    if (!ticket.notes) {
      if (!book.current(ticket.id, "")) book.listed(ticket.id, { notes: [] }, "");
    } else if (!book.current(ticket.id, stamp, this.summarySubtasks) && !c.has("notes"))
      c.request({ op: "notes", ticket: ticket.id }, `notes:${ticket.id}:${stamp}`);
    const rows = book.entry(ticket.id)?.rows || [];
    // The body the pane shown wants (T-701); the description's otherwise.
    // The Notes list (T-1208) reads every note's first words and Summary
    // boxes, so it wants each body not read yet, one ask at a time.
    const shown = this.panesOf(ticket)[this.paneAt(ticket)];
    const wanted = this.viewOf(ticket) === "notes"
      ? rows.find((r) => book.body(ticket.id, r.id) === undefined)?.id
      : shown?.kind === "note" ? shown.row.id : (firstRegularRow(rows)?.id ?? rows[0]?.id);
    if (wanted && rows.some((r) => r.id === wanted) && book.body(ticket.id, wanted) === undefined && !c.has("note"))
      c.request({ op: "note", ticket: ticket.id, note: wanted }, `note:${ticket.id}`);
  }
  onNotes(context, reply) {
    const [, ticket, stamp = ""] = context.split(":");
    if (reply.result === "notes") {
      if (this.summarySubtasks) {
        const current = this.board?.tickets.find((t) => t.id === ticket);
        if (!current || (current.noted || "") !== stamp || reply.ticket !== ticket) return this.loadNotes();
      }
      this.noteBook().listed(ticket, reply, stamp, Date.now(), false, this.summarySubtasks);
      if (this.reading?.ticket === ticket) {
        const rows = this.noteBook().entry(ticket)?.rows || [];
        if (!rows.some((r) => r.id === this.reading.note)) this.reading = undefined;
      }
      this.persistNotes();
      this.loadNotes();
    }
    this.emit();
  }
  onNote(context, reply) {
    const ticket = context.slice("note:".length);
    if (reply.result === "note") {
      this.noteBook().read(ticket, reply);
      this.persistNotes();
      this.loadNotes();
    } else if (reply.result === "rejected") {
      // Gone since the list was read: read the list again.
      const entry = this.noteBook().entry(ticket);
      if (entry) entry.stamp = undefined;
    }
    this.emit();
  }
  // The ticket page's panes (T-701): the transcript, then the ticket's
  // notes in their order, the description first, then any note of this
  // browser's still on its way. Notes the host lists but this browser has
  // not read yet are one pane that says so.
  panesOf(ticket) {
    const board = this.active?.pin.board;
    const entry = this.noteBook().entry(ticket.id);
    const rows = entry?.rows || [];
    const panes = [{ kind: "transcript", name: "Transcript", key: "transcript" }];
    // `title` is the note's bare name; any `♛` CROWN.md rows on a crowned
    // ticket lead read-only, and the first note that is no helper's is the
    // description.
    const description = firstRegularRow(rows);
    rows.forEach((row) => {
      if (isCrownRow(row)) {
        const title = row.name || "CROWN.md";
        panes.push({ kind: "note", crown: true, name: title, title, key: row.id, row });
        return;
      }
      const first = row === description;
      const title = first ? "Description" : row.name || "Untitled";
      panes.push({ kind: "note", name: first ? title : `Note · ${title}`, title, key: row.id, row });
    });
    if (!rows.length && ticket.notes > 0) panes.push({ kind: "unread", name: "Notes", key: "unread", count: ticket.notes });
    if (board)
      for (const item of this.noteMail.fresh(board, ticket.id))
        panes.push({ kind: "fresh", name: `Note · ${item.name || "New note"}`, key: item.id, item });
    return panes;
  }
  // Which pane is shown: the one chosen (resolved by stable `key` so prepended
  // or removed `crown:*` rows never shift the active regular note), else the
  // transcript while an agent holds the seat and the description when none does.
  paneAt(ticket) {
    const panes = this.panesOf(ticket);
    const n = panes.length;
    if (this.pane?.ticket === ticket.id) {
      if (this.pane.key) {
        const byKey = panes.findIndex((p) => p.key === this.pane.key);
        if (byKey >= 0) return byKey;
        if (isCrownId(this.pane.key)) {
          const desc = panes.findIndex((p) => p.kind === "note" && !p.crown);
          return desc >= 0 ? desc : 0;
        }
      }
      return Math.max(0, Math.min(n - 1, this.pane.at));
    }
    if (ticket.agent || ticket.person_hands?.some(h => !h.closed_by)) return 0;
    const desc = panes.findIndex((p) => p.kind === "note" && !p.crown);
    return desc >= 0 ? desc : Math.min(1, n - 1);
  }
  // A tab's own view over the panes (T-1208), for one ticket at a time:
  // Details, the ticket's column, tags, agent and workspace in the page.
  viewOf(ticket) {
    return ticket && this.view?.ticket === ticket.id ? this.view.name : undefined;
  }
  showView(ticketId, name) {
    if (!this.board?.tickets.some((t) => t.id === ticketId)) return;
    this.view = { ticket: ticketId, name };
    this.reading = undefined;
    this.editError = "";
    if (name === "notes") this.loadNotes();
    this.loadTicketDetail();
    this.emit();
  }
  // A Summary box ticked from the Notes list (T-1208), the desk's SUMMARY
  // dialog: the note's own text with that one box flipped, saved as any
  // edit of the note is, on the revision this page read. A note with an
  // edit of this browser's still on its way is left alone.
  tickSummary(ticketId, noteId, line, seen) {
    if (isCrownId(noteId)) return;
    const board = this.active?.pin.board;
    const ticket = this.board?.tickets.find((t) => t.id === ticketId);
    if (!board || !ticket || !this.canWriteNotes) return;
    if (this.noteMail.pending(board, ticketId, noteId)) return;
    const book = this.noteBook();
    const row = (book.entry(ticketId)?.rows || []).find((r) => r.id === noteId);
    const body = book.body(ticketId, noteId);
    if (!row || row.helper || isCrownRow(row) || body === undefined) return;
    if (seen && (seen.note !== noteId || seen.rev !== row.rev || seen.busy)) return;
    if (this.summarySubtasks && (!seen || (this.live && !book.current(ticketId, ticket.noted, true)))) return;
    const text = toggleBox(body, line, this.summarySubtasks, seen);
    if (text === undefined) return;
    const error = this.sendNote(board, { ticket: ticketId, key: ticket.key, note: noteId, name: nameOf(text), rev: row.rev, text });
    if (error) this.say(error);
    this.persistNotes(board);
    this.emit();
  }
  showPane(ticketId, at) {
    const ticket = this.board?.tickets.find((t) => t.id === ticketId);
    if (!ticket) return;
    const panes = this.panesOf(ticket);
    at = Math.max(0, Math.min(panes.length - 1, at));
    const pane = panes[at];
    this.pane = { ticket: ticketId, key: pane.key, at };
    this.view = undefined;
    this.reading = pane.kind === "note" ? { ticket: ticketId, note: pane.row.id } : undefined;
    this.focus = at === 0 ? "selection" : "note";
    this.loadNotes();
    this.loadTicketDetail();
    this.emit();
  }
  // A note opened by id: its pane.
  openNote(ticket, note) {
    const t = this.board?.tickets.find((x) => x.id === ticket);
    if (!t) return;
    const at = this.panesOf(t).findIndex((p) => p.kind === "note" && p.row.id === note);
    this.showPane(ticket, at < 0 ? 0 : at);
  }
  closeNote() {
    if (!this.reading) return;
    this.showPane(this.reading.ticket, 0);
  }
  // The edit sheet, on the words the note has, or on an edit of this
  // browser's that did not land. One still on its way is taken back first.
  editNote(ticket, note) {
    if (isCrownId(note)) return;
    const board = this.active?.pin.board;
    const t = this.board?.tickets.find((x) => x.id === ticket);
    if (!board || !t || !this.canWriteNotes) return;
    const pending = note ? this.noteMail.pending(board, ticket, note) : undefined;
    if (pending && ["local", "relay"].includes(pending.status)) return this.retractNote(pending.id, true);
    if (pending?.status === "sending") return;
    const book = this.noteBook();
    const rows = book.entry(ticket)?.rows || [];
    const row = rows.find((r) => r.id === note);
    if (isCrownRow(row)) return;
    let text = "";
    const kept = pending?.pictures || [];
    if (pending) text = relinkable(pending.text, new Set(kept.map((p) => p.put.id)));
    else if (note) {
      text = book.body(ticket, note);
      if (text === undefined) return;
    }
    const firstRegular = firstRegularRow(rows);
    this.noteDraft = {
      board,
      ticket,
      key: t.key,
      note,
      // An edit that did not land keeps the revision it was written on
      // (T-1892): the row's may be one its writer was never shown.
      rev: pending?.stale?.rev ?? pending?.rev ?? row?.rev,
      text,
      error: "",
      confirmDelete: false,
      description: !!note && firstRegular?.id === note,
      replaces: pending?.id,
      // Its pictures come back with its words (T-1892). Only a stale answer
      // leaves them with the host; after any other they go up again.
      pictures: kept.map((p) => ({ ...p, put: pending.status === "stale" ? p.put : undefined })),
      reading: 0,
      sending: "",
    };
    this.drawThumbs(this.noteDraft);
    this.emit();
  }
  // The thumbnails of a draft's pictures that came back without one.
  async drawThumbs(draft) {
    for (const p of draft.pictures.filter((p) => !p.thumb)) {
      const thumb = await thumbOf(p).catch(() => undefined);
      if (this.noteDraft !== draft || !draft.pictures.includes(p)) thumb?.close?.();
      else {
        p.thumb = thumb;
        this.emit();
      }
    }
  }
  closeNoteSheet() {
    if (!this.noteDraft) return;
    dropThumbs(this.noteDraft);
    this.giveUpPut(this.noteDraft);
    this.noteDraft = undefined;
    this.emit();
  }
  setNoteText(text) {
    if (!this.noteDraft || this.noteDraft.sending) return;
    Object.assign(this.noteDraft, { text, error: "", confirmDelete: false });
    this.emit();
  }
  // Pictures picked or pasted into the sheet (T-629), each named
  // `[Image #N]` at `at` in the words (the end without one), as the
  // desk's editor names one. Answers where the next one would go.
  async addPictures(files, at) {
    const draft = this.noteDraft;
    if (!draft || !files.length) return;
    if (this.phoneOffline) {
      draft.error = this.attachmentRefusal("Pictures", { ticket: null, feature: "pictures" });
      this.emit();
      return;
    }
    return this.readPictures(draft, "text", files, at, () => this.noteDraft === draft);
  }
  // The same for a new ticket's details (T-670).
  async addTicketPictures(files, at) {
    const draft = this.draft();
    if (!this.offersTicketPictures) return;
    draft.waiting = false;
    return this.readPictures(draft, "description", files, at, () => this.composer === draft);
  }
  // Each file read into `draft`, named in its `field` while `current()`.
  async readPictures(draft, field, files, at, current, asFile = false) {
    if (draft.sending) return;
    for (const file of files) {
      if (!asFile && draftPictures(draft).length >= PICTURES_MAX) {
        draft.error = "The draft can hold eight attachments.";
        this.emit();
        break;
      }
      draft.reading += 1;
      this.emit();
      let made;
      try {
        made = asFile
          ? await promptFile(file, { pictures: draftPictures(draft) }, this.targetTakes("picture_jpeg_v1", false) ? 40 : 25)
          : await picture(file);
      } catch (e) {
        draft.error = e.message;
      }
      draft.reading -= 1;
      if (!current() || draft.sending) {
        made?.thumb?.close?.();
        return undefined;
      }
      if (made) {
        const reserved = [draft.receipt, ...(draft.ghosts || []), ...(draft.failed || []), draft.wake?.sentDraft].flatMap(r => r?.pictures || []);
        const held = [...draft.pictures, ...reserved];
        const n = nextNumber(draft[field], held.map((p) => p.n));
        if (asFile) made.label = fileLabel(made.name, draft[field], held);
        const placed = insertToken(draft[field], at, n, made.label);
        Object.assign(draft, { [field]: placed.text, error: "", confirmDelete: false });
        at = placed.at;
        draft.pictures.push({ n, ...made });
      }
      this.emit();
    }
    return at;
  }
  removePicture(n) {
    const draft = this.noteDraft;
    if (draft && !draft.sending) this.giveUpPut(draft, draft.pictures.filter((p) => p.n === n));
    this.dropPicture(this.noteDraft, "text", n);
  }
  removeTicketPicture(n) {
    this.composer.waiting = false;
    this.dropPicture(this.composer, "description", n);
  }
  // The ticket sent while the terminal was away goes out now it is back.
  sendWaiting() {
    const draft = this.composer;
    if (!draft.waiting || draft.board !== this.active?.pin.board || !this.canFilePictures) return;
    this.sendTicket();
  }
  dropPicture(draft, field, n) {
    if (!draft || draft.sending) return;
    const at = draft.pictures.findIndex((p) => p.n === n);
    if (at < 0) return;
    const item = draft.pictures[at];
    item.thumb?.close?.();
    draft.pictures.splice(at, 1);
    draft[field] = item.label ? promptMarkers(draft[field], [item], () => "") : withoutPicture(draft[field], n);
    this.emit();
  }
  // One request answered as a promise, for an upload's pieces in turn. A
  // dropped connection answers nothing, so it rejects every one waiting on
  // it (T-1618, T-1980): only that computer's loss ends its own uploads.
  ask(body, conn = this.connection, attempt = {}) {
    return new Promise((resolve, reject) => {
      let item;
      const id = this.write(conn, body, (reply) => {
        if (item) this.askings.delete(item);
        resolve(reply);
      }, attempt);
      if (id === undefined) reject(new Error("the connection dropped"));
      else this.askings.add((item = { conn, reject }));
    });
  }
  // Uploads on `conn`'s computer no message will name (T-2145): a send that
  // failed, was cancelled or never left. It lets them go at once, where they
  // would hold a share of the next send for ten minutes. Out of reach, they
  // wait here for the next one; a page that is gone is the host's to notice.
  giveUp(conn, uploads = []) {
    const key = this.keyOf(conn);
    const ids = new Set([...(this.givenUp.get(key) || []), ...uploads]);
    if (!ids.size) return;
    this.givenUp.set(key, ids);
    if (!conn?.online) return;
    if (!conn.features?.includes("discard_uploads_v1") ||
        this.write(conn, { op: "discard_uploads", uploads: [...ids] }, () => {}, {}) !== undefined)
      this.givenUp.delete(key);
  }
  // One picture's pieces in order, for a note on `ticket`, or with none
  // for a ticket not filed yet (T-670). `went` hears each piece taken, and
  // `begun` the upload's id with the first.
  async uploadPicture(bytes, ticket, current, went = () => {}, attachment, conn = this.connection, begun = () => {}) {
    const attempt = {};
    let upload;
    let offset = 0;
    do {
      if (!current()) throw new Error("cancelled");
      const { data, end } = pieceOf(bytes, offset);
      const reply = await this.ask({ op: "upload", ...(attachment?.name ? { file: attachment.name, ...(!upload && attachment.staged ? { restart: attachment.staged } : {}) } : {}), ...(ticket ? { ticket } : {}), ...(upload ? { upload } : {}),
        offset, data, complete: end >= bytes.length }, conn, attempt);
      if (reply.result !== "uploaded") throw new Error(reply.message || "the terminal refused it");
      if (!upload) begun(reply.upload);
      upload = reply.upload;
      if (attachment?.name) attachment.staged = upload;
      offset = end;
      went(bytes.length ? offset / bytes.length : 1);
    } while (offset < bytes.length);
    return upload;
  }
  // `pictures` up one by one, saying so on `draft`: their host ids by
  // number, or nothing once one failed, which the draft says. Each picture
  // holds how much of it went (`up`, 0 to 1) while they go (T-1312): its
  // thumbnail draws that as a ring.
  async sendPictures(draft, pictures, ticket, current, conn = this.connection) {
    const ids = new Map();
    const begun = [];
    this.giveUp(conn);
    for (const p of pictures) p.up = 0;
    const settle = () => {
      draft.sending = "";
      for (const p of pictures) delete p.up;
    };
    try {
      for (const [i, p] of pictures.entries()) {
        draft.sending = pictures.length > 1 ? `Sending picture ${i + 1} of ${pictures.length}…` : "Sending picture…";
        this.emit();
        const bytes = p.type !== "image/jpeg" || conn?.features?.includes("picture_jpeg_v1") ? p.bytes : await pngBytes(p);
        ids.set(p.n, await this.uploadPicture(bytes, ticket, current, (up) => {
          p.up = up;
          this.emit();
        }, p, conn, (id) => begun.push(id)));
      }
    } catch (e) {
      settle();
      this.giveUp(conn, begun);
      if (current()) {
        draft.error = `${pictures.some(p => p.name) ? "File" : "Picture"} not sent: ${e.message}.`;
        this.emit();
      }
      return undefined;
    }
    settle();
    return ids;
  }
  // The pictures the words name go up one by one, then the note that
  // links them, in one write the host keeps whole or not at all.
  async savePictured(draft, pictures, conn = this.connection) {
    const words = draft.text;
    const current = () => this.noteDraft === draft;
    // The pieces and the note go to one computer (T-1618). One it holds
    // from a save that did not land is named again, not sent again: a phone
    // has a share of eight there.
    const [host, at] = [this.keyOf(conn), Date.now()];
    const there = (p) => p.put?.host === host && at - p.put.at < STAGED_MS;
    const ids = await this.sendPictures(draft, pictures.filter((p) => !there(p)), draft.ticket, current, conn);
    if (!ids) return;
    if (!current()) return this.giveUp(conn, [...ids.values()]);
    for (const p of pictures) {
      if (ids.has(p.n)) p.put = { id: ids.get(p.n), host, at };
      else ids.set(p.n, p.put.id);
    }
    this.finishSave(draft, linked(words, ids), [...ids.values()], conn);
  }
  // Delete asks once more, in place.
  deleteNote() {
    const draft = this.noteDraft;
    if (!draft?.note || draft.description) return;
    if (!draft.confirmDelete) {
      draft.confirmDelete = true;
      this.emit();
      return;
    }
    this.saveNote(true);
  }
  saveNote(deleting = false) {
    const draft = this.noteDraft;
    if (!draft || draft.sending || draft.reading) return;
    const text = deleting ? "" : draft.text;
    const fail = (error) => {
      draft.error = error;
      this.emit();
    };
    if (!deleting && !text.trim()) return fail(draft.note ? "Empty. Delete the note instead." : "Nothing to save.");
    if (byteCount(text) > NOTE_MAX_BYTES) return fail("Notes must fit in 32 KiB.");
    if (!this.canWriteNotes) return fail("Saving needs your terminal.");
    const held = new Map(draft.pictures.map((p) => [p.n, p]));
    const pictures = deleting ? [] : unlinked(text).filter((n) => held.has(n)).map((n) => held.get(n));
    if (pictures.length) {
      if (byteCount(asLinked(text, pictures)) > NOTE_MAX_BYTES) return fail("Notes must fit in 32 KiB.");
      const conn = this.connection;
      if (!this.canAddPicturesOn(conn))
        return fail(this.attachmentRefusal("Pictures", { ticket: null, conn, feature: "pictures", onSend: true, mails: this.collects, verb: "Not saved", action: "save" }));
      draft.error = "";
      return this.savePictured(draft, pictures, conn);
    }
    this.finishSave(draft, text);
  }
  finishSave(draft, text, uploads = [], conn = undefined) {
    const deleting = !text;
    const error = this.sendNote(draft.board, {
      ticket: draft.ticket,
      key: draft.key,
      note: draft.note,
      name: nameOf(text),
      rev: draft.rev,
      text,
      uploads,
      // Their bytes stay with the save until it lands, for Edit.
      pictures: draft.pictures.filter((p) => uploads.includes(p.put?.id)).map(({ thumb, up, ...p }) => p),
      conn,
    });
    if (error) {
      draft.error = error;
      return this.emit();
    }
    dropThumbs(draft);
    this.giveUpPut(draft, draft.pictures.filter((p) => !uploads.includes(p.put?.id)));
    if (draft.replaces) {
      this.giveUpSave(this.noteMail.get(draft.replaces), uploads);
      this.noteMail.remove(draft.replaces);
    }
    this.noteDraft = undefined;
    if (deleting && this.reading?.note === draft.note) this.closeNote();
    this.persistNotes(draft.board);
    this.emit();
  }
  // Sealed for the mailbox, or over the live channel: an error, or nothing.
  sendNote(board, words) {
    const uploads = words.uploads || [];
    const c = words.conn || this.connection;
    if (uploads.length && !this.canAddPicturesOn(c))
      return this.attachmentRefusal("Pictures", { ticket: null, conn: c, feature: "pictures", onSend: true, mails: this.collects, verb: "Not saved", action: "save" });
    if (this.collects && !uploads.length) {
      const lead = this.mailLead;
      let envelope;
      try {
        const body = { kind: "note", ticket: words.ticket, note: words.note, text: words.text, rev: words.rev,
          written_at: Date.now() };
        envelope = JSON.parse(this.crypto.mail(JSON.stringify(this.sealPin(lead)), JSON.stringify(body)));
      } catch {
        return "Could not seal the note in this browser.";
      }
      if (JSON.stringify(envelope).length > MAIL_BYTES) return "Too long to wait at the relay.";
      const item = this.noteMail.add(board, words, Date.now(), envelope);
      if (lead !== board) item.host = lead;
      if (this.deposit(item)) this.say("Saving…", "clock");
      else this.say("Saved in this browser. It goes out when you’re back online.", "clock");
      return "";
    }
    const item = this.noteMail.add(board, words);
    const id = this.write(c,
      { op: "write_note", ticket: words.ticket, note: words.note, text: words.text, rev: words.rev,
        ...(uploads.length ? { uploads } : {}) },
      noteContext(item),
    );
    if (id === undefined) {
      this.noteMail.remove(item.id);
      return "Not saved: the connection dropped.";
    }
    this.noteMail.sent(item, id, c.incarnation);
    if (this.cluster.size > 1) item.host = this.keyOf(c);
    this.say("Saving…", "clock");
    return "";
  }
  onNoteReply(id, reply) {
    const item = this.noteMail.get(id);
    if (!item) return;
    const before = item.status;
    const deleted = item.note;
    const status = this.noteMail.reply(item, reply);
    if (status === before) return this.emit();
    const book = this.noteBook(item.board);
    if (status === "landed") {
      this.noteMail.remove(item.id);
      book.written(item.ticket, deleted, reply, item.text, item.name);
      if (!reply.note && this.reading?.note === deleted) this.closeNote();
      // A note written here is shown once the host lists it (T-701): the
      // last pane, which it will be.
      if (reply.note && !deleted && item.ticket === this.board?.current?.id)
        this.pane = { ticket: item.ticket, key: reply.note, at: Infinity };
      const agent = this.board?.tickets.find((t) => t.id === item.ticket)?.agent;
      const awake = this.live && agent?.promptable && agent.state !== "sleeping";
      if (reply.note && awake)
        this.say("Saved", "two", { label: `Tell ${agent.provider}`, run: () => this.tellAgent(item.ticket, reply.note) });
      else this.say(reply.note ? "Saved" : "Deleted", "two");
      this.refresh();
    } else if (status === "stale") {
      const entry = book.entry(item.ticket);
      const at = entry?.rows.findIndex((r) => r.id === item.stale.id) ?? -1;
      if (at >= 0) entry.rows[at] = item.stale;
      this.say(`Not saved: ${item.stale.by} changed it`);
      this.loadNotes();
    } else if (status === "rejected") this.say(`Not saved: ${item.message || "the terminal refused it"}`);
    else if (status === "unknown") this.say("Save unknown. Check the note before saving again.");
    this.persistNotes(item.board);
    this.emit();
  }
  // Pictures an open note sent up in a save that did not leave, which it now
  // drops (T-2145). Save mine still names the ones a stale save left.
  giveUpPut(draft, pictures = draft.pictures) {
    const stale = this.noteMail.get(draft.replaces)?.uploads || [];
    for (const { put } of pictures)
      if (put && !stale.includes(put.id)) this.giveUp(this.cluster.host(put.host)?.conn || this.connection, [put.id]);
  }
  // The pictures a stale save left with its computer for Save mine, but for
  // those the save that takes its place names.
  giveUpSave(item, kept = []) {
    if (item?.status !== "stale") return;
    const conn = (item.host && this.cluster.host(item.host)?.conn) || this.connection;
    this.giveUp(conn, (item.uploads || []).filter((id) => !kept.includes(id)));
  }
  // A stale edit (T-532): keep the words the note has now, or save these
  // over them. A refused or unknown one is let go the same way.
  dropNote(id) {
    const item = this.noteMail.get(id);
    if (!item || ["sending", "local", "relay"].includes(item.status)) return;
    this.giveUpSave(item);
    this.noteMail.remove(id);
    this.persistNotes(item.board);
    this.loadNotes();
    this.emit();
  }
  saveMine(id) {
    const item = this.noteMail.get(id);
    if (item?.status !== "stale" || !this.canWriteNotes) return;
    const { ticket, key, note, name, text, uploads, pictures } = item;
    const error = this.sendNote(item.board, { ticket, key, note, name, text, uploads, pictures, rev: item.stale.rev });
    if (error) this.say(error);
    else this.noteMail.remove(id);
    this.persistNotes(item.board);
    this.emit();
  }
  // Take back an edit still on its way: here at once, at the relay on its
  // word. With `edit`, its words go back to the sheet.
  retractNote(id, edit = false) {
    const item = this.noteMail.get(id);
    if (!item) return;
    if (item.status === "local") {
      this.noteMail.remove(id);
      this.persistNotes(item.board);
      if (edit) this.reopenNote(item);
      else this.say("Unsent.");
      this.emit();
    } else if (item.status === "relay") {
      if (this.mailbox?.send({ kind: "withdraw", board: this.mailHost(item), id })) item.editing = edit;
      else this.say("Taking it back needs the relay.");
      this.emit();
    }
  }
  reopenNote(item) {
    const rows = this.noteBook(item.board).entry(item.ticket)?.rows || [];
    const firstRegular = firstRegularRow(rows);
    this.noteDraft = {
      board: item.board,
      ticket: item.ticket,
      key: item.key,
      note: item.note,
      rev: item.rev,
      text: item.text,
      error: "",
      confirmDelete: false,
      description: !!item.note && firstRegular?.id === item.note,
      replaces: undefined,
      pictures: [],
      reading: 0,
      sending: "",
    };
  }
  onNoteMail(wire, item) {
    if (wire.kind === "deposited") {
      this.depositing.delete(item.id);
      const before = item.status;
      this.noteMail.deposited(item);
      if (before !== item.status) {
        this.persistNotes(item.board);
        if (!this.live) this.say("Waits at the relay for your terminal.", "one");
      }
    } else if (wire.kind === "refused") {
      this.depositing.delete(item.id);
      if (wire.code === "unavailable") return;
      this.noteMail.reply(item, { result: "rejected", message: "the relay did not keep it" });
      this.persistNotes(item.board);
      this.say("Not sent: the relay did not keep it.");
    } else if (wire.kind === "withdrawn") {
      const edit = item.editing;
      item.editing = false;
      if (wire.removed) {
        this.noteMail.remove(item.id);
        this.persistNotes(item.board);
        if (edit) this.reopenNote(item);
        else this.say("Unsent.");
      } else this.say("Too late: your terminal has it.");
    }
    this.emit();
  }
  tellAgent(ticket, note) {
    const c = this.via(ticket);
    const session = this.board?.tickets.find(t => t.id === ticket)?.agent?.session;
    if (!this.live || !c.online || this.write(c, { op: "tell_agent", ticket, note }, `tell:${ticket}`, undefined, session) === undefined)
      this.say(this.noSignal ? "Not sent: there is no connection." : "Not sent: your terminal is out of reach.");
    this.emit();
  }
  onTold(reply) {
    if (reply.result === "delivery") this.say("Told", "two");
    else if (reply.result === "rejected") this.say(`Not told: ${reply.message}`);
    this.emit();
  }

  // ---- pairing and boards ------------------------------------------------
  showPairing() {
    if (this.active && !this.active.revoked) this.returnBoard = this.active;
    this.screen = "pair";
    this.sheetOpen = this.settingsOpen = false;
    this.boardMenuOpen = false;
    this.focus = "code";
    this.emit();
  }
  get canReturn() {
    return !!this.returnBoard && !this.returnBoard.revoked;
  }
  returnToBoard() {
    if (this.returnBoard) this.openBoard(this.returnBoard);
  }
  // A pairing QR opened this page (T-497): the code is filled in and the
  // link forgotten, and pairing still waits for Connect. A link can come
  // from anyone; the person's tap is what pairs.
  pairFromLink(text) {
    const code = linkCode(text);
    history.replaceState(history.state, "", location.pathname + location.search);
    if (!code) return;
    if (!this.pairReady && !this.active && this.base) {
      this.base.stop();
      this.pairReady = true;
    }
    this.pairCode = code;
    this.showPairing();
    this.status = this.codeNotice = this.kept
      ? "Code filled in. Pairing needs a connection: Connect when you’re back online."
      : "Code filled in from your terminal’s QR code. Connect to pair.";
    this.focus = "pair";
    this.emit();
  }
  editPairCode(code) {
    this.pairCode = code;
    if (this.status === this.codeNotice) this.status = "";
    this.emit();
  }
  pair() {
    if (!this.pairReady) return;
    const code = this.pairCode.trim();
    if (!code || !this.connection) return;
    if (this.kept) {
      this.status = this.codeNotice = "Pairing needs a connection.\nTry again when you’re back online.";
      this.emit();
      return;
    }
    this.identity.name = this.deviceName.trim() || "My browser";
    this.stopMail();
    this.active = this.board = this.entry = undefined;
    this.pendingMode = undefined;
    this.scrollToSent = false;
    this.live = false;
    clearAlerts();
    this.pairReady = false;
    this.cluster.stop(this.base);
    this.emit();
    this.base.connect(undefined, code);
  }
  switchBoard(id) {
    const chosen = this.identity.boards.find((b) => b.pin.board === id);
    if (chosen) {
      this.pendingLink = undefined;
      this.openBoard(chosen);
    }
  }
  openBoard(chosen) {
    // Leaving an unfinished pairing must not depend on this board answering.
    this.pairReady = true;
    if (this.pendingLink && this.pendingLink.board !== chosen.pin.board) {
      this.pendingLink = undefined;
    }
    if (this.active && this.active.pin.board !== chosen.pin.board) {
      this.rejectAsks();
      this.stopMail();
    }
    this.live = this.gap = false;
    this.down = false;
    this.refused = undefined;
    this.active = chosen;
    this.pendingMode = undefined;
    this.scrollToSent = false;
    this.board = this.boards.get(chosen.pin.board);
    this.entry = undefined;
    this.outputKey = undefined;
    this.sheetOpen = this.settingsOpen = false;
    this.boardMenuOpen = false;
    this.composer.open = false;
    this.startAsk = undefined;
    this.renaming = this.cardSheet = this.pane = undefined;
    this.proposalOpen = undefined;
    this.proposalLoading.clear();
    this.proposalActions?.clear();
    this.proposalCards?.clear();
    clearAlerts();
    this.identity.lastBoard = chosen.pin.board;
    this.persist();
    if (chosen.revoked) {
      this.cluster.stop(this.base);
      this.base.stop();
      this.showPairing();
      this.status = "Access revoked. Pair again from the host to restore access.";
      this.emit();
      return;
    }
    this.screen = "shell";
    this.detail(false);
    if (!this.board) this.restoreBoard(chosen);
    this.restoreSent(chosen.pin.board);
    this.restoreNotes(chosen.pin.board);
    this.restorePrompts(chosen.pin.board);
    this.reading = undefined;
    this.noteDraft = undefined;
    this.openCluster(chosen);
    // The kept copy reaches nothing: its line is the pill's again, not the
    // pairing page's words a return to the board leaves behind.
    if (this.kept) this.status = this.linkStatus;
    this.sync();
    if (this.kept) return;
    // The paired computer was removed from the seat (T-1628): never reached
    // again; the board's other computers carry it.
    if (chosen.hostRevoked) {
      this.base.stop();
      if (this.strandIfAlone()) return;
    } else this.base.connect(chosen);
    this.mailbox?.want(true);
    if (this.mailbox?.ready) this.mailReady();
    this.probePushInfo({ activeOpen: true });
  }
  async forget() {
    this.pairReady = false;
    this.emit();
    await this.pushLoaded;
    await this.restorePush();
    // Exit 4 (T-2097): disable connected Macs and clear relay push rows
    // under the current browser credential BEFORE erasing identity.
    const oldCredential = this.identity?.credential;
    const oldName = this.identity?.name || "My browser";
    const oldCrypto = this.crypto;
    const oldBoard =
      this.active?.pin.board ||
      this.identity?.boards?.[0]?.pin.board ||
      this.push.clearBoard ||
      "0".repeat(32);
    const hadPush =
      this.push.enabled ||
      this.push.pendingClearAll ||
      this.push.pendingClears.length > 0 ||
      !!this.push.subscriptionId ||
      Object.keys(this.push.boards).length > 0;
    ++this._pushEpoch;
    this._pushSyncQueued = null;
    if (hadPush) await this.gracefulDisableLiveMacs();
    this.stopPushBgConns();
    clearTimeout(this.calmTimer);
    this.rejectAsks();
    this.cluster.stop(this.base);
    this.base.stop();
    if (oldCredential && oldCrypto && !this.kept && this.online && (hadPush || this.pushRelayState !== "unsupported")) {
      if (this.pushRelayState === "probing" || (hadPush && this.pushRelayState === "unknown")) {
        await Promise.race([
          this.probePushInfo({ activeOpen: false, skipSync: true }),
          new Promise((resolve) => setTimeout(resolve, 1500)),
        ]);
      }
      if (this.pushControl && (this.pushRelayState === "available" || this.pushRelayState === "clear_only")) {
        await Promise.race([
          this.pushControl.mutate(oldBoard, () => ({ kind: "push_clear_all" }), {
            authOverride: { credential: oldCredential, crypto: oldCrypto, name: oldName },
          }),
          new Promise((resolve) => setTimeout(resolve, 2000)),
        ]).catch(() => {});
      }
    }
    this.pushControl?.stop();
    this.unsubscribeBrowserPush();
    this.closeNotifications();
    this.resetPushState();
    this.peerLists.clear();
    this.pendingShelfPeers?.clear();
    this.pendingShelfHost?.clear();
    this.peerRosterAt?.clear();
    this.peerShelfAt?.clear();
    this.liveClock?.clear();
    this.peersLoaded.clear();
    this.peersRead.clear();
    this.peersOwed?.clear();
    this.peerReads?.clear();
    this.revokedPeers.clear();
    this.peerSigs?.clear();
    this.handDrafts?.clear();
    this.operations?.clear();
    this.rejectAsks();
    this.sessions.entries.clear();
    this.sessions.targets.clear();
    this.boards.clear();
    this.boardReads.clear();
    this.forgetting = undefined;
    this.remembered.clear();
    this.sent = new Sent();
    this.sentLoaded.clear();
    this.starts = new Starts();
    this.lines.clear();
    this.edits = new Edits();
    this.renaming = this.cardSheet = this.pane = undefined;
    this.noteBooks.clear();
    this.proposals.clear();
    this.proposalLoading.clear();
    this.proposalActions?.clear();
    this.proposalCards?.clear();
    this.proposalOpen = undefined;
    this.noteMail = new NoteMail();
    this.notesLoaded.clear();
    for (const entry of this.held) this.release(entry);
    this.promptMail = new PromptMail();
    this.promptsLoaded.clear();
    this.awayAsk = undefined;
    this.reading = this.noteDraft = undefined;
    this.composer = emptyDraft(undefined);
    this.active = this.board = this.entry = this.returnBoard = undefined;
    this.pendingMode = undefined;
    this.scrollToSent = false;
    clearAlerts();
    this.stopMail();
    const crypto = new this.Browser();
    this.identity = { seed: crypto.seed(), boards: [] };
    crypto.free();
    this.base.identity = this.identity;
    oldCrypto?.free?.();
    this.crypto = new this.Browser(this.identity.seed);
    if (this.mailbox) Object.assign(this.mailbox, { crypto: this.crypto, identity: this.identity });
    if (this.pushControl) Object.assign(this.pushControl, { crypto: this.crypto, identity: this.identity });
    try {
      await Promise.all([this.save(), this.storage.dropBoards(), this.storage.dropPush?.()]);
      this.status = "Browser forgotten. Pair again to connect.";
    } catch {
      this.status = "Could not forget the saved identity. Clear this site's browser storage.";
    }
    this.showPairing();
    this.pairReady = true;
    this.emit();
  }

  // ---- the board's other computers (T-1618) -------------------------------
  peersFor = (entry) => this.peerLists.get(entry.pin.board) || [];
  // The switcher's rows: one per board, however many computers it is on.
  get boardRows() {
    return groupBoards(this.identity?.boards || [], this.peersFor);
  }
  // Whether a switcher row is the board on screen.
  showsBoard(row) {
    return !!this.active && pairingsOf(this.identity?.boards || [], row, this.peersFor).includes(this.active);
  }
  // The board's computers, the paired one first, as the cluster reaches them.
  members(chosen) {
    return membersOf(this.identity?.boards || [], chosen, this.peersFor).filter(
      (m, i) => i === 0 || !this.peerRevoked({ pin: m.pin, device: m.device }, chosen.pin.board),
    );
  }
  // The cluster key of a connection: the computer's control board.
  keyOf(conn) {
    for (const h of this.cluster?.hosts.values() || []) if (h.conn === conn) return h.key;
    return this.active?.pin.board;
  }
  // The pin a computer is reached and sealed to.
  pinOf(key) {
    return (key && this.cluster.host(key)?.pin) || this.active?.pin;
  }
  // Whether a computer was removed from the seat (T-1628): the paired one
  // marked so, or another this page dropped for it.
  goneHost(key) {
    return !!key && (this.cluster.revoked(key) || (!this.cluster.host(key) && this.revokedOf().has(key)));
  }
  // The pin away-mail is sealed to: never a removed computer's.
  sealPin(key) {
    const at = key || this.active?.pin.board;
    if (this.goneHost(at)) throw new Error("that computer was removed from the seat");
    return this.pinOf(at);
  }
  // The control boards of the board on screen: the paired one first, none
  // the seat removed.
  get clusterKeys() {
    const own = this.active?.pin.board;
    const keys = own ? [own, ...[...this.cluster.hosts.keys()].filter((k) => k !== own)] : [];
    return keys.filter((k) => !this.cluster.revoked(k));
  }
  makePeer(key) {
    return new Connection({
      Browser: this.Browser,
      identity: this.identity,
      save: () => this.save(),
      onState: (state, message) => this.onPeerState(key, state, message),
      onReady: () => this.onPeerReady(key),
      onReply: (reply, original, id) => this.onReply(reply, original, id, key),
      onLost: () => this.onPeerLost(key),
      onDropped: (dropped) => this.onDropped(dropped),
      onSwapped: () => this.onSwapped(key),
    });
  }
  // The board's computers for a board just opened: those it knows now, then
  // those its memory names.
  openCluster(chosen) {
    const id = chosen.pin.board;
    this.cluster.stop(this.base);
    this.shelves = new Map();
    this.pendingShelfPeers?.delete(id);
    this.pendingShelfHost?.delete(id);
    this.cluster.preferred = this.startOn;
    // Recheck stored discoveries on every open: another tab can have a newer
    // roster or revocation. Independent pairings can connect immediately.
    this.joinPeers(chosen, this.storage?.readPeers
      ? membersOf(this.identity?.boards || [], chosen, () => []) : this.members(chosen));
    if (chosen.hostRevoked) this.cluster.revoke(id, this.base);
    // A board opened again (T-1630): what was kept of its computers is read
    // again, since the cluster let go of their boards and owners; until that
    // read is back, they are unknown again (T-1673).
    this.peersLoaded.delete(id);
    this.peersRead.delete(id);
    this.restorePeers(chosen);
  }
  // Reach each named computer not reached yet; stop those no longer named.
  joinPeers(chosen, members = this.members(chosen)) {
    if (!this.base) return;
    const started = this.cluster.open(members, this.base);
    if (this.shelves) for (const k of [...this.shelves.keys()]) if (!this.cluster.host(k)) this.shelves.delete(k);
    if (this.kept) return;
    for (const h of started) h.conn.connect({ pin: h.pin, title: chosen.title });
  }
  async restorePeers(chosen) {
    const id = chosen.pin.board;
    if (!this.storage?.readPeers || this.peersLoaded.has(id)) return;
    this.peersLoaded.add(id);
    // Only the latest read of a board speaks (T-1673): one left over from
    // before a forget or a re-open never settles the newer one.
    const read = Symbol();
    (this.peerReads ||= new Map()).set(id, read);
    let saved;
    try {
      saved = await this.storage.readPeers(id);
    } catch {
      // A read that failed says nothing (T-1673): what was kept of the
      // board's computers stays unknown, so the board may still span
      // computers and nothing is written over the unread record. Any next
      // word from the board, or its next open, reads it again.
      if (this.peerReads.get(id) === read) {
        this.peerReads.delete(id);
        this.peersLoaded.delete(id);
      }
      return;
    }
    if (this.peerReads.get(id) !== read) return;
    this.peerReads.delete(id);
    // A forget while the read was out wins over what it found.
    if (!this.peersLoaded.has(id)) return;
    this.peersRead.add(id);
    for (const key of Array.isArray(saved?.revoked) ? saved.revoked : [])
      if (typeof key === "string") this.revokedOf(id).add(key);

    let savedMax = Math.max(isMoment(saved?.roster_at) ? saved.roster_at : 0, isMoment(saved?.host_at) ? saved.host_at : 0);
    for (const p of Array.isArray(saved?.peers) ? saved.peers : []) savedMax = Math.max(savedMax, peerSeenAt(p));
    for (const b of Object.values(saved?.boards || {})) if (isMoment(b?.at) && b.at > savedMax) savedMax = b.at;
    let liveBumped = false;
    if (this.active === chosen && this.cluster.anyLive) {
      const minLive = Math.min(...this.cluster.list().filter((h) => h.live).map((h) => h.at || 0));
      if (savedMax >= minLive) {
        const bumped = this.nextLiveAt(id, savedMax);
        this.bumpLiveHosts(chosen, bumped);
        if (this.board && !this.board.cached && (this.board.receivedAt || 0) < bumped) {
          this.board.receivedAt = bumped;
          this.remembered.delete(id);
          this.rememberBoard(id);
        }
        liveBumped = true;
      }
    }

    // Shelf discoveries can carry an obsolete pin. Admit them only after the
    // saved roster cut and revocations have arrived, including after a retry.
    const current = {
      roster_at: this.peerRosterAt?.get(id),
      host_at: this.peerShelfAt?.get(id),
      peers: this.peerLists.get(id),
    };
    const pendingHost = this.pendingShelfHost?.get(id);
    this.pendingShelfHost?.delete(id);
    const shelves = {
      peers: this.pendingShelfPeers?.get(id),
      ...(pendingHost && !this.cluster.host(id)?.fresh ? { host_at: pendingHost.at } : {}),
    };
    this.pendingShelfPeers?.delete(id);
    const joined = joinRosters(saved, joinRosters(current, shelves));
    joined.peers = joined.peers.filter((p) => !this.peerRevoked(p, id));
    this.peerLists.set(id, joined.peers);
    if (joined.roster_at) (this.peerRosterAt ||= new Map()).set(id, joined.roster_at);
    const priorHostAt = Math.max(isMoment(saved?.host_at) ? saved.host_at : 0, isMoment(saved?.roster_at) ? saved.roster_at : 0, current.host_at || 0, current.roster_at || 0);
    const nextHostAt = Math.max(joined.host_at || 0, joined.roster_at || 0);
    if (nextHostAt > 0) (this.peerShelfAt ||= new Map()).set(id, nextHostAt);
    if (pendingHost && !this.cluster.host(id)?.fresh && pendingHost.at >= priorHostAt)
      this.applyHostFields(chosen, pendingHost.reply, { tie: priorHostAt > 0 && pendingHost.at === priorHostAt });

    if (this.active !== chosen) {
      // Only this board's record may finish a write owed before the switch.
      if (this.peersOwed?.delete(id)) {
        const revoked = [...this.revokedOf(id)];
        const value = { ...saved, ...joined, ...(revoked.length ? { revoked } : {}) };
        this.storage.savePeers?.(id, value).catch(() => this.peerSigs?.delete(id));
      }
      return;
    }
    // A write held while the record was unread is owed now, merged with it.
    const owed = !!this.peersOwed?.delete(id) || liveBumped;
    this.trimShelfPeerHosts(this.peerRosterAt?.get(id) || 0);
    // The computers first: what follows is about them.
    this.joinPeers(chosen);
    if (this.strandIfAlone()) return;
    // Each computer's last board, so a reload shows the board at once.
    // A shelf read first can lend one a newer holder (T-1667): kept again.
    let merged = false;
    for (const [key, kept] of Object.entries(saved?.boards || {}))
      if (kept?.snapshot && Number.isFinite(kept.at)) {
        const host = this.cluster.host(key);
        if (host?.fresh && host.reply) {
          const withLedger = withClaims(host.reply, host.at, claimsOf(kept.snapshot, kept.at, false, claimsOf(host.reply, host.at, true)), false);
          if (withLedger !== host.reply) {
            host.reply = withLedger;
            merged = true;
          }
        } else {
          const held = !!host?.reply;
          merged = (this.cluster.remembered(key, kept.snapshot, kept.at) && held) || merged;
        }
      }
    // Where each session was seen (T-1670): what this page saw since stands.
    if (saved?.seats && typeof saved.seats === "object")
      for (const [session, key] of Object.entries(saved.seats))
        if (typeof key === "string" && this.cluster.host(key) && !this.cluster.seats.has(session)) this.cluster.seats.set(session, key);
    this.remergeCached();
    // Whose session each ticket was, so words written away go to it: where
    // no live board or remembered card says so already.
    if (!this.live && saved?.owners && typeof saved.owners === "object")
      for (const [ticket, key] of Object.entries(saved.owners))
        if (typeof key === "string" && this.cluster.host(key) && !this.cluster.owners.has(ticket)) this.cluster.owners.set(ticket, key);
    // Written with the owners just read back, never without them.
    if (merged || owed || (this.cluster.size > 1 && this.cluster.host(id)?.reply)) this.persistPeers(id);
    // A mailbox up before this read synced and peeked the paired computer
    // only: the others now too.
    if (this.mailbox?.ready) this.mailReady({ peekAgain: this.cluster.size > 1 });
    this.sync();
  }
  // A kept record whose read failed (T-1673) is read again on any word from
  // the board: an answer, on one computer or several, or a shelf.
  retryPeers() {
    const chosen = this.active;
    if (chosen && !this.peersKnown(chosen.pin.board) && !this.peersLoaded.has(chosen.pin.board)) this.restorePeers(chosen);
  }
  // Whether the board on screen may be on several computers (T-1670): several
  // reached, a team board (a seat's others can be asleep, removed or not yet
  // named), or the kept computers not read back (still being read, or a read
  // that failed, T-1673). Only a board known to be on one computer alone
  // seals a session no computer was seen running.
  maySpan(board = this.active?.pin.board) {
    return this.cluster.size > 1 || !!this.active?.team || !this.peersKnown(board);
  }
  // Whether what was kept of a board's computers is read back, so a write
  // keeps it rather than an empty list.
  peersKnown(board = this.active?.pin.board) {
    return !this.storage?.readPeers || this.peersRead.has(board);
  }
  persistPeers(id = this.active?.pin.board) {
    if (!id || !this.storage?.savePeers) return;
    // Never over a record not read back (T-1673): what it kept would be lost.
    // The write is owed to the read that succeeds.
    if (!this.peersKnown(id)) {
      (this.peersOwed ||= new Set()).add(id);
      return;
    }
    const peers = this.peerLists.get(id) || [];
    const boards = {};
    for (const h of [...this.cluster.hosts.values()].sort((a, b) => (a.key > b.key) - (a.key < b.key)))
      if (h.key !== id && h.reply) {
        const kept = new BoardState();
        kept.update(h.reply);
        boards[h.key] = { snapshot: kept.snapshot(), at: h.at };
      }
    // Which computer each session on the board was seen on (T-1670), so a
    // reload seals a remembered card's session only where it was seen.
    const shown = new Set();
    // A ticket a board leaves out for now keeps its session's word in the
    // claim its ledger keeps (T-1673).
    for (const reply of [this.board, ...[...this.cluster.hosts.values()].map((h) => h.reply)])
      for (const entry of [...(reply?.tickets || []), ...Object.values(reply === this.board ? reply?.claims || {} : ledgerOf(reply))])
        for (const t of [entry, ...(Array.isArray(entry?.[TIES]) ? entry[TIES] : [])])
          for (const a of cardSessions(t)) shown.add(a.session);
    const seats = Object.fromEntries([...this.cluster.seats].filter(([session]) => shown.has(session)).sort(([a], [b]) => (a > b) - (a < b)));
    const owners = Object.fromEntries([...this.cluster.owners].sort(([a], [b]) => (a > b) - (a < b)));
    const rosterAt = this.peerRosterAt?.get(id) || 0;
    const hostAt = Math.max(this.peerShelfAt?.get(id) || 0, rosterAt);
    const revoked = [...this.revokedOf(id)];
    const value = {
      peers,
      ...(rosterAt > 0 ? { roster_at: rosterAt } : {}),
      ...(hostAt > rosterAt ? { host_at: hostAt } : {}),
      boards,
      owners,
      ...(Object.keys(seats).length && { seats }),
      ...(revoked.length ? { revoked } : {}),
    };
    const signature = JSON.stringify(value);
    if (this.peerSigs?.get(id) === signature) return;
    (this.peerSigs ||= new Map()).set(id, signature);
    this.storage.savePeers(id, value).catch(() => this.peerSigs.delete(id));
  }
  boardHighWater(id = this.active?.pin.board) {
    let max = Math.max(
      this.liveClock?.get(id) || 0,
      this.boards.get(id)?.receivedAt || 0,
      this.peerRosterAt?.get(id) || 0,
      this.peerShelfAt?.get(id) || 0,
    );
    if (this.active?.pin.board === id) {
      for (const h of this.cluster.hosts.values()) if ((h.at || 0) > max) max = h.at;
      for (const items of this.shelves?.values() || [])
        for (const item of items) if ((item?.at || 0) > max) max = item.at;
    }
    for (const list of [this.peerLists.get(id), this.pendingShelfPeers?.get(id)])
      for (const p of list || []) {
        const s = peerSeenAt(p);
        if (s > max) max = s;
      }
    return max;
  }
  nextLiveAt(id = this.active?.pin.board, floor = 0) {
    const at = Math.max(Date.now(), this.boardHighWater(id) + 1, (floor || 0) + 1);
    if (id) (this.liveClock ||= new Map()).set(id, at);
    return at;
  }
  bumpLiveHosts(chosen, bumped) {
    const id = chosen.pin.board;
    for (const h of this.cluster.hosts.values()) if (h.fresh && (h.at || 0) < bumped) h.at = bumped;
    if (this.cluster.host(id)?.fresh && this.peerRosterAt?.has(id)) {
      this.peerRosterAt.set(id, bumped);
      (this.peerShelfAt ||= new Map()).set(id, bumped);
      const raw = peersOf(this.cluster.host(id).reply, chosen.pin.relay, bumped).filter((p) => !this.peerRevoked(p, id));
      this.peerLists.set(id, mergePeers([], raw));
    }
    if (this.active === chosen && this.board && !this.board.cached) {
      const merged = this.cluster.merged();
      if (merged) {
        this.leadKey = merged.lead;
        const tickets = this.edits.wear(id, merged.reply.tickets.map((t) => this.asleepCard(t)));
        this.board.update({ ...merged.reply, tickets }, { at: bumped });
      } else {
        this.board.receivedAt = bumped;
      }
      this.remembered.delete(id);
      this.rememberBoard(id);
    }
  }
  applyHostFields(chosen, reply, { tie = false, onlyMissing = false } = {}) {
    let changed = false;
    for (const [field, value] of [["team", reply.team_board], ["device", reply.host_device], ["hostName", reply.host_name]])
      if (typeof value === "string" && value && chosen[field] !== value) {
        if (onlyMissing && chosen[field]) continue;
        if (tie && chosen[field] && value < chosen[field]) continue;
        chosen[field] = value;
        changed = true;
      }
    if (changed) this.persist();
  }
  // What the paired computer says about itself and the seat's others. Its
  // list is the authoritative one: a computer it stops naming is dropped.
  learnHost(chosen, reply, { shelved = false, at = 0, ownFresh = true, ownTie = false } = {}) {
    const id = chosen.pin.board;
    if (ownFresh) {
      if (!shelved || this.peersKnown(id)) {
        this.applyHostFields(chosen, reply, { tie: shelved && ownTie });
        if (at > (this.peerShelfAt?.get(id) || 0)) (this.peerShelfAt ||= new Map()).set(id, at);
      } else {
        this.applyHostFields(chosen, reply, { onlyMissing: true });
        (this.peersOwed ||= new Set()).add(id);
      }
    }
    // A seat's live answer omits an empty list; a reply with no seat that
    // omits it (an older host's) says nothing of the board's other computers
    // (T-1678), and neither does a shelf naming none, a seat's included: it
    // may predate them, or the read of what was kept may still be out. Such
    // a word never stands for a board on one computer, so what was kept, or
    // a read of it still to come, keeps them.
    if ((shelved && !reply.peer_hosts?.length) ||
      (!Array.isArray(reply.peer_hosts) && !(typeof reply.team_board === "string" && reply.team_board))) return;
    const raw = peersOf(reply, chosen.pin.relay, at).filter((p) => !this.peerRevoked(p, id));
    if (shelved && !this.peersKnown(id)) {
      (this.pendingShelfPeers ||= new Map()).set(id, mergePeers(this.pendingShelfPeers.get(id), raw));
      (this.peersOwed ||= new Set()).add(id);
      return;
    }
    const current = {
      peers: this.peerLists.get(id),
      roster_at: this.peerRosterAt?.get(id),
      host_at: this.peerShelfAt?.get(id),
    };
    const next = joinRosters(current, { peers: raw, roster_at: shelved ? 0 : at, host_at: at });
    this.peerLists.set(id, next.peers);
    if (next.roster_at) (this.peerRosterAt ||= new Map()).set(id, next.roster_at);
    if (next.host_at || next.roster_at)
      (this.peerShelfAt ||= new Map()).set(id, Math.max(this.peerShelfAt?.get(id) || 0, next.host_at || 0, next.roster_at || 0));
    if (!shelved) this.trimShelfPeerHosts(next.roster_at);
    this.joinPeers(chosen);
    this.persistPeers(id);
    if (!shelved && this.push.enabled && this.pushRelayState === "available")
      this.syncPush({ activeOpen: false });
  }
  // A board from every computer that answered: the board on screen.
  clusterBoard(key, reply, at = this.nextLiveAt(this.active?.pin.board)) {
    const chosen = this.active;
    if (!chosen || !this.cluster.host(key)) return undefined;
    this.cluster.took(key, reply, at);
    if (key === chosen.pin.board) this.learnHost(chosen, reply, { at: this.cluster.host(key)?.at });
    const merged = this.cluster.merged();
    if (!merged) return undefined;
    this.leadKey = merged.lead;
    // A team board on one computer keeps where its sessions were seen too
    // (T-1670), and owes its cleared roster while `readPeers` is out (T-1682).
    if (this.cluster.size > 1 || chosen.team || this.peerRosterAt?.has(chosen.pin.board)) this.persistPeers(chosen.pin.board);
    return { ...merged.reply, tickets: merged.reply.tickets.map((t) => this.asleepCard(t)) };
  }
  // A card whose session's computer is asleep takes no words live.
  asleepCard(ticket) {
    if (!this.ownerAsleep(ticket)) return ticket;
    const agent = ticket.agent ? { ...ticket.agent, promptable: false } : ticket.agent;
    const helpers = Array.isArray(ticket.helpers) && ticket.helpers.length
      ? ticket.helpers.map((h) => ({ ...h, promptable: false }))
      : ticket.helpers;
    return agent !== ticket.agent || helpers !== ticket.helpers
      ? { ...ticket, ...(agent !== ticket.agent && { agent }), ...(helpers !== ticket.helpers && { helpers }) }
      : ticket;
  }
  // Strip `peer_hosts` from shelved boards at or before an authoritative live
  // roster cut `cutAt` (T-1682), so an omitted sibling on a stale shelf never
  // leaves a `peer_hosts[].tickets` routing hint behind.
  trimShelfPeerHosts(cutAt) {
    if (!(cutAt > 0)) return;
    for (const items of this.shelves?.values() || [])
      for (const item of items)
        if (item.kind === "board" && item.at <= cutAt) item.board = withoutPeerHosts(item.board);
    for (const h of this.cluster.hosts.values())
      if (h.shelved && h.at <= cutAt) h.reply = withoutPeerHosts(h.reply);
  }
  // The board again from what each computer last said, none of it live.
  remergeCached() {
    // The paired computer's remembered board is already the whole board.
    if (this.cluster.size <= 1 || this.live || !this.active) return;
    if (this.board && !this.board.cached) return;
    const at = Math.max(...this.cluster.list().map((h) => h.at || 0));
    // A board read back before what was kept of its computers keeps itself
    // and the owners it routes by, but takes a newer holder any of them
    // names (T-1663). One laid from the paired computer's shelf while the
    // read was out re-merges with the siblings now known (T-1682).
    if (this.board && !this.board.shelved) {
      const kept = mergeBoards(this.cluster.list(), this.cluster.primary);
      if (kept && this.board.keepNewerHolders(kept.reply.tickets, at, ledgerOf(kept.reply))) this.rememberBoard(undefined, { holders: true });
      return;
    }
    const merged = this.cluster.merged();
    if (!merged) return;
    const shelved = !!this.board?.shelved;
    if (!this.board) {
      this.board = new BoardState(this.active.selected);
      this.boards.set(this.active.pin.board, this.board);
    }
    this.board.update(merged.reply, { cached: true, at, shelved });
    if (shelved) this.rememberBoard();
  }
  onPeerReady(key) {
    const h = this.cluster.host(key);
    if (!h) return;
    this.rememberOutcomes(key, h.conn);
    h.conn._pushStatus = undefined;
    this.macPushStates.delete(key);
    h.conn.request({ op: "snapshot" });
    this.receipts();
    this.onHostPushConnected(key, h.conn);
  }
  onPeerState(key, state, message) {
    // A computer that revoked this browser is dropped from the board: the
    // others keep it (T-1618). A frame that did not verify is no word from
    // that computer: it is reached again, never dropped for it (T-1628).
    if (state === "revoked") this.forgetPeer(key);
    // The paired computer removed (T-1628): the others' tries are the
    // page's while none is awake, so it reads away and peeks their shelves.
    else if (this.active?.hostRevoked && !this.cluster.anyLive && ["connecting", "reconnecting", "loading"].includes(state))
      this.onState(state, message);
    else this.emit();
  }
  onPeerLost(key) {
    if (this.cluster.host(key)) this.hostLost(key);
  }
  // One computer went away. While another is awake the board stays live on
  // it: what was on its way to the lost one is unknown until asked again.
  hostLost(key) {
    this.unansweredLetters(key);
    const h = this.cluster.host(key);
    if (h?.conn) h.conn._pushStatus = undefined;
    this.macPushStates.delete(key);
    this.pushSettled(key, "computer");
    // A proposal read that went there is answered by no one now.
    for (const [k, host] of [...this.proposalLoading]) if (host === key) this.proposalLoading.delete(k);
    this.cluster.lost(key);
    this.lostHandDrafts(key);
    if (this.cluster.size <= 1 || !this.cluster.anyLive) return this.onLost();
    this.sessions.lost(h?.conn?.incarnation);
    for (const entry of this.sessions.entries.values()) this.tell(entry);
    // What was on its way to that computer, and only that one's.
    this.edits.lost(key);
    this.lostStops(key);
    if (h) this.rejectAsks(h.conn);
    if (this.leadKey === key) {
      this.handCounts = undefined;
      this.ticketDetail = this.detailAsked = undefined;
    }
    const merged = this.cluster.merged();
    if (merged && this.board) {
      this.leadKey = merged.lead;
      this.board.update({ ...merged.reply, tickets: this.edits.wear(this.active.pin.board, merged.reply.tickets.map((t) => this.asleepCard(t))) });
    }
    this.refresh();
    this.sync();
  }
  forgetPeer(key) {
    const id = this.active?.pin.board;
    const h = this.cluster.host(key);
    if (!id || !h || key === id) return;
    this.rejectAsks(h.conn);
    this.macPushStates.delete(key);
    this.pushFails.delete(key);
    delete this.push.boards[key];
    for (const ok of [...this.relayPushOk]) if (ok.startsWith(`${key}:`)) this.relayPushOk.delete(ok);
    this.persistPush();
    this.peerLists.set(id, (this.peerLists.get(id) || []).filter((p) => p.pin?.board !== key && p.device !== h.device));
    this.cluster.drop(key, this.base);
    this.peeks.again(key);
    // A computer that revoked this browser stays dropped, whatever the
    // paired one still names, until this board is paired again: by its
    // control board and its device. So does a pairing made on it (T-1628).
    const revoked = this.revokedOf(id);
    revoked.add(key);
    if (h.device) revoked.add(h.device.toLowerCase());
    const pairing = this.identity?.boards.find((b) => b.pin.board === key);
    if (pairing && !pairing.revoked) {
      pairing.revoked = true;
      this.persist();
    }
    this.persistPeers(id);
    this.dropRevokedMail();
    if (this.strandIfAlone()) return;
    if (this.live) this.refresh();
    this.sync();
  }
  // The computers board `id` dropped for good.
  revokedOf(id = this.active?.pin.board) {
    if (!id) return new Set();
    let set = this.revokedPeers.get(id);
    if (!set) this.revokedPeers.set(id, (set = new Set()));
    return set;
  }
  peerRevoked(p, id) {
    const revoked = this.revokedOf(id);
    return revoked.has(p.pin?.board) || (typeof p.device === "string" && revoked.has(p.device.toLowerCase()));
  }
  // The seat removed these computers (T-1628): a board answer names each
  // one's device (`revoked_hosts`). Each is cut off at once and for good:
  // its socket closes, its pin and what it said go, and no ticket, note or
  // away-mail is sent or sealed to it again. The paired computer too: the
  // board goes on over those that remain. A computer never speaks for its
  // own removal.
  revokeHosts(key, reply) {
    const id = this.active?.pin.board;
    const named = typeof reply.host_device === "string" ? reply.host_device : this.cluster.host(key)?.device;
    const self = typeof named === "string" ? named.toLowerCase() : undefined;
    const gone = new Set((Array.isArray(reply.revoked_hosts) ? reply.revoked_hosts : [])
      .filter((d) => typeof d === "string" && /^[0-9a-f]+$/i.test(d))
      .map((d) => d.toLowerCase()).filter((d) => d !== self));
    if (!id || !gone.size) return false;
    // The board's other pairings this page has not reached.
    let marked = false;
    for (const b of pairingsOf(this.identity.boards, this.active, this.peersFor))
      if (b !== this.active && !b.revoked && typeof b.device === "string" && gone.has(b.device.toLowerCase()))
        marked = b.revoked = true;
    if (marked) this.persist();
    const revoked = this.revokedOf(id);
    for (const d of gone) revoked.add(d);
    if (this.peerLists.has(id))
      this.peerLists.set(id, this.peerLists.get(id).filter((p) => !this.peerRevoked(p, id)));
    if (this.pendingShelfPeers?.has(id))
      this.pendingShelfPeers.set(id, this.pendingShelfPeers.get(id).filter((p) => !this.peerRevoked(p, id)));
    let cut = false;
    for (const h of [...this.cluster.hosts.values()])
      if (!h.revoked && typeof h.device === "string" && gone.has(h.device.toLowerCase())) {
        cut = true;
        this.revokeHost(h.key);
        // The last computer gone: the board is revoked as a whole.
        if (this.active?.pin.board !== id || this.active.revoked) return true;
      }
    this.persistPeers(id);
    return cut;
  }
  revokeHost(key) {
    const id = this.active?.pin.board;
    this.shelves?.delete(key);
    if (key !== id) return this.forgetPeer(key);
    this.macPushStates.delete(key);
    for (const ok of [...this.relayPushOk]) if (ok.startsWith(`${key}:`)) this.relayPushOk.delete(ok);
    this.active.hostRevoked = true;
    this.persist();
    this.cluster.revoke(key, this.base);
    this.rejectAsks(this.base);
    // Its loss is the board's like any computer's (`onBaseLost`).
    this.base.stop();
    this.dropRevokedMail();
    this.strandIfAlone();
  }
  // The paired computer removed and no other computer left to carry the
  // board, once its computers are known (T-1628): the board is revoked as
  // a whole, as when its computer revokes this browser. Whether it was.
  strandIfAlone() {
    const chosen = this.active;
    if (!chosen?.hostRevoked || chosen.revoked || this.cluster.list().length) return false;
    if (this.storage?.readPeers && !this.peersRead.has(chosen.pin.board)) return false;
    this.onState("revoked", "Access revoked. Pair again from another of your computers to restore access.");
    return true;
  }
  // Away-mail for a computer the seat removed: what still waits in this
  // browser is given back, and what waits at the relay is withdrawn there
  // (`rerouteMail`), to go to one that remains where one is awake.
  dropRevokedMail() {
    const board = this.active?.pin.board;
    if (!board) return;
    const gone = (item) => item.status === "local" && this.goneHost(item.host || board);
    const message = "the computer it was for was removed from your seat. Send it again.";
    const sent = this.sent.forBoard(board).filter(gone);
    for (const item of sent) this.sent.reply(item, { result: "rejected", message });
    if (sent.length) this.persistSent(board);
    const notes = this.noteMail.forBoard(board).filter(gone);
    for (const item of notes) this.noteMail.reply(item, { result: "rejected", message });
    if (notes.length) this.persistNotes(board);
    const prompts = this.promptMail.forBoard(board).filter(gone);
    for (const item of prompts) this.failBack(item, REMOVED_WORDS);
    this.rerouteMail();
  }
  // The computer a start goes to (T-1618): when two or more are awake, the
  // page offers each; the person's last pick while it is awake, else the
  // one running fewest agents. A ticket whose session is on a computer goes
  // there and offers no choice.
  startChoices(ticket) {
    if (!ticket || this.cluster.size <= 1 || this.routeOf(ticket.id, ticket)) return [];
    return this.cluster.startChoices();
  }
  // The one connection a ticket's request and its pictures go over: a fresh
  // start's chosen computer, else the session's own, else the board's.
  targetOf(ticket, starts = false) {
    // A helper wakes where it slept, never on a computer picked for a start.
    const on = starts && ticket && !this.viewingHelper(ticket) && !this.routeOf(ticket.id, ticket) ? this.startHost(ticket) : undefined;
    return (on && this.cluster.host(on)?.conn) || this.via(ticket?.id);
  }
  startHost(ticket) {
    const choices = this.startChoices(ticket);
    if (!choices.length) return undefined;
    this.cluster.preferred = this.startOn;
    return this.cluster.startHost() || choices[0].key;
  }
  setStartOn(key) {
    this.startOn = key;
    this.cluster.preferred = key;
    remember("mesophon-host", key);
    this.emit();
  }
  // The marks for the board's computers: none on a board on one computer.
  get hostChips() {
    return this.cluster.size > 1 ? this.cluster.chips() : [];
  }

  // Away-mail that waits on an asleep computer while another awake one can
  // take it live (T-1618): withdrawn there first, and sent live only once the
  // relay says it removed it, so the asleep one never collects it too.
  rerouteMail() {
    const board = this.active?.pin.board;
    if (!board || this.cluster.size <= 1 || !this.mailbox?.ready) return;
    const own = (item) => ({ ...item, host: item.host || board });
    const hosts = this.cluster.list();
    const lead = this.leadKey;
    const rows = [
      ...this.sent.forBoard(board).map((item) => ({ kind: "sent", item })),
      ...this.noteMail.forBoard(board).map((item) => ({ kind: "note", item })),
      ...this.promptMail.forBoard(board).map((item) => ({ kind: "prompt", item })),
    ];
    (this.rerouting ||= new Map());
    const gone = new Set(this.clusterGone());
    for (const { item, to, withdraw } of reroutes(rows.map(({ kind, item }) => ({ ...own(item), kind, withdrawing: this.rerouting.has(item.id) || !!item.heldThere })), hosts,
      // A helper's letter follows its own session (T-2109), never the ticket.
      (i) => (i.kind !== "prompt" ? lead : !i.helper ? this.routeOf(i.ticket)?.key
        : hosts.find((h) => h.live && this.cluster.sessionOn(i.ticket, h.key, i.session))?.key), gone)) {
      const row = rows.find((r) => r.item.id === item.id);
      if (this.mailbox.send(withdraw)) this.rerouting.set(item.id, { ...row, to });
    }
  }
  // The computers whose mailboxes may still hold this board's mail and
  // which the seat removed (T-1628).
  clusterGone() {
    const board = this.active?.pin.board;
    return [...(this.cluster.revoked(board) ? [board] : []), ...this.revokedOf(board)];
  }
  onRerouted(wire) {
    const reroute = this.rerouting.get(wire.id);
    this.rerouting.delete(wire.id);
    // The asleep computer has it already: its own receipt will say, and
    // nothing asks for it back again.
    if (!wire.removed) {
      reroute.item.heldThere = true;
      return;
    }
    const { kind, item, to } = reroute;
    const c = this.cluster.host(to)?.conn;
    const name = this.cluster.host(to)?.name || "your other computer";
    // Two separate letters may arrive together with identical words.
    if (kind === "sent") {
      const id = this.write(c, { op: "create", title: item.title, description: item.description, column: item.column,
        tags: (item.tags || []).map(({ group, name }) => ({ group, name })) }, sentContext(item), undefined, item.id);
      if (id === undefined) this.sent.reply(item, { result: "rejected", message: to
        ? "the connection dropped while it moved to another computer. Send it again."
        : "the computer it was for was removed from your seat. Send it again." });
      else {
        Object.assign(item, { status: "sending", envelope: undefined, host: to });
        this.sent.sent(item, id, c.incarnation);
        this.sayOfSent(`Sending to ${name}…`, "clock");
      }
      this.persistSent(item.board);
    } else if (kind === "note") {
      const id = this.write(c, { op: "write_note", ticket: item.ticket, note: item.note, text: item.text, rev: item.rev },
        noteContext(item), undefined, item.id);
      if (id === undefined) this.noteMail.reply(item, { result: "rejected", message: to
        ? "the connection dropped while it moved to another computer"
        : "the computer it was for was removed from your seat" });
      else {
        Object.assign(item, { status: "sending", envelope: undefined, host: to });
        this.noteMail.sent(item, id, c.incarnation);
      }
      this.persistNotes(item.board);
    } else {
      if (this.promptMail.get(item.id) !== item || !waitingLetter(item)) return;
      const ticket = this.board?.tickets.find((t) => t.id === item.ticket);
      const seat = sessionAgent(ticket, item.session);
      const isHelper = !!seat && seat !== ticket?.agent;
      const entry = this.letterEntry(item);
      // Only to the computer this page saw the session on (T-1670, T-2108).
      const canSendThere = !!entry && !!seat &&
        (!isHelper || !!c?.features?.includes("helper_writes_v1")) &&
        this.cluster.sessionOn(item.ticket, to, item.session);
      const id = canSendThere
        ? this.write(c, { op: "prompt", ticket: item.ticket, session: item.session, text: item.text, queued: true }, entry.key)
        : undefined;
      if (id === undefined) {
        this.failBack(item, to ? "it could not move to the computer running the agent" : REMOVED_WORDS);
      } else {
        const write = this.pendingWrite(to, c.incarnation, id, entry.key);
        if (write && c.features?.includes("delivery_outcome_v1")) {
          Object.assign(item, { host: to, hostGrant: write.grant, operation: write.operation, status: "awaiting_delivery", entry });
        } else {
          this.promptMail.remove(item.id);
          this.sessions.sent(entry, id, c.incarnation, "prompt", item.text, item.text, c.entry?.pin);
        }
        this.say(`Sending to ${name}…`, "clock", undefined, this.aboutMail(item));
      }
      this.persistPrompt(item);
    }
  }

  // ---- connection callbacks ---------------------------------------------
  // The paired computer's: while another of the board's computers is awake,
  // its loss and its retries are that computer's mark, not the page's.
  onBaseState(state, message) {
    if (this.cluster.size > 1 && this.cluster.anyLive && ["connecting", "reconnecting", "loading"].includes(state)) {
      this.emit();
      return;
    }
    return this.onState(state, message);
  }
  onBaseLost() {
    if (this.cluster.size > 1 && this.active) return this.hostLost(this.active.pin.board);
    this.onLost();
  }
  async onState(state, message) {
    this.phase = state;
    if (state === "reconnecting") {
      this.down = true;
      this.peekShelf();
    }
    this.status = state === "revoked" ? "Removing access…" : message;
    // The relay answered and the terminal did not (T-1219): say that the
    // terminal is away while the page keeps trying, not only "Reconnecting".
    if (state === "reconnecting" && this.terminalAway)
      this.status = "Computer away · waiting for mesimon";
    if (["connecting", "reconnecting", "loading"].includes(state)) this.linkStatus = this.status;
    let revocationSaved;
    if (state === "revoked") {
      this.rejectAsks();
      this.cluster.stop(this.base);
      if (this.active) {
        const revokedEntry = this.active;
        const group = pairingsOf(this.identity.boards, revokedEntry, this.peersFor);
        this.active.revoked = true;
        if (group.every((b) => b.revoked)) this.cleanupBoardPushOnExit(revokedEntry, group, false);
        this.sessions.purge(this.active.pin.board);
        this.starts.purge(this.active.pin.board);
        this.lines.delete(this.active.pin.board);
        this.edits.purge(this.active.pin.board);
        this.boards.delete(this.active.pin.board);
        this.forgetRemembered(this.active.pin.board);
        if (this.composer.board === this.active.pin.board) this.composer = emptyDraft(undefined);
        revocationSaved = this.save();
      }
      this.board = this.entry = undefined;
      this.pendingMode = undefined;
      this.scrollToSent = false;
      this.stopMail();
      clearAlerts();
      this.showPairing();
    }
    if (state === "unpaired") this.codeNotice = message;
    if (["unpaired", "revoked"].includes(state)) {
      this.pairReady = true;
      this.pendingLink = undefined;
      this.pendingMode = undefined;
      this.scrollToSent = false;
    }
    this.sync();
    if (revocationSaved) {
      try {
        await revocationSaved;
        this.status = message;
      } catch {
        this.status = `${message} Could not save the access-removed marker.`;
      }
      this.emit();
    }
  }
  onReady(chosen) {
    this.active = chosen;
    this.returnBoard = undefined;
    if (this.cluster.primary !== chosen.pin.board) this.openCluster(chosen);
    // What the host said about itself, kept for when it is away (T-497).
    this.rememberOutcomes(chosen.pin.board, this.base);
    const features = this.connection.features;
    const said = Object.entries(KEPT_FEATURES).map(([key, feature]) => [key, !!features?.includes(feature)]);
    if (said.some(([key, on]) => !!chosen[key] !== on)) {
      for (const [key, on] of said) chosen[key] = on;
      this.persist();
    }
    this.board = this.boards.get(chosen.pin.board);
    this.pairCode = "";
    this.pairReady = true;
    this.screen = "shell";
    if (!this.board) this.restoreBoard(chosen);
    this.restoreSent(chosen.pin.board);
    this.restoreNotes(chosen.pin.board);
    this.restorePrompts(chosen.pin.board);
    this.sync();
    this.refresh();
    this.receipts();
    this.mailbox?.want(true);
    if (this.mailbox?.ready) this.mailReady();
    if (this.base) this.base._pushStatus = undefined;
    this.macPushStates.delete(chosen.pin.board);
    this.onHostPushConnected(chosen.pin.board, this.base);
  }
  // A connection ended under what this page sent (T-2087). Words, starts and
  // answers have a receipt that is asked after; a card's edit and a key into
  // a pane have none, and a card that just stays as it was says nothing.
  onDropped(dropped) {
    const board = this.active?.pin.board;
    const said = new Set();
    for (const { body, context } of dropped) {
      const { op, ticket } = body;
      if (op !== "keys" && context !== "edit") continue;
      const what = `${op === "keys"}:${ticket}`;
      if (said.has(what)) continue;
      said.add(what);
      if (op === "keys") {
        if (this.typingLine?.ticket === ticket) this.typingLine = undefined;
        this.say("Connection dropped. What you pressed may not have reached the terminal.", undefined, undefined, { ticket, board, err: true });
      } else {
        const key = [...this.edits.items.values()].find((i) => i.board === board && i.ticket === ticket)?.key;
        this.say(`Connection dropped while changing ${key || "a card"}. Check the card.`, undefined, undefined, { ticket, board, err: true });
      }
    }
  }
  // A faster socket took the place of one that may be dead (T-2087): the
  // board never stopped, so nothing is lost but the answers still due on the
  // old one. Reads are free to be asked again, and what was written is asked
  // after by its command (`receipts`), as after any reconnect.
  onSwapped(key) {
    const only = this.cluster.size > 1 ? key : undefined;
    for (const [k, host] of [...this.proposalLoading]) if (!only || host === only) this.proposalLoading.delete(k);
    const swappedConn = this.cluster.host(key)?.conn || this.base;
    if (swappedConn) swappedConn._pushStatus = undefined;
    if (key) this.macPushStates.delete(key);
    this.lostHandDrafts(only);
    this.rejectAsks(this.cluster.host(key)?.conn || this.base);
    this.edits.lost(only);
    this.lostStops(only);
    if (!only || this.leadKey === key) this.detailAsked = undefined;
    this.sync();
  }
  onLost() {
    this.unansweredLetters();
    if (this.live) this.keepCalm();
    this.gap ||= this.live;
    this.live = false;
    for (const c of this.connections) if (c) c._pushStatus = undefined;
    this.macPushStates.clear();
    for (const key of [...this.pushFails.keys()]) this.pushSettled(key, "computer");
    // The next board is a baseline again (T-1598). Its cards and counts
    // already reflect any hands raised while disconnected.
    this.handCounts = undefined;
    this.ticketDetail = this.detailAsked = undefined;
    // A read in flight is not answered now; the next board asks again.
    this.proposalLoading.clear();
    this.lostHandDrafts();
    this.rejectAsks();
    this.sessions.lost();
    for (const entry of this.sessions.entries.values()) this.tell(entry);
    // Whatever took, the next board says; nothing is sent again.
    this.edits.lost();
    this.lostStops();
    this.sync();
  }
  // `key` names the computer that answered (T-1618); absent, the paired one.
  onReply(reply, original, id, key = this.active?.pin.board) {
    if (original?.body.op === "foreground") {
      const source = this.cluster?.host(key)?.conn || this.base;
      if (source?._foregroundWanted) {
        source._foregroundWanted = false;
        this.foreground();
      }
      return;
    }
    if ((original?.operation || original?.body.op === "status") && typeof original.context === "string" && definitive(reply)) {
      const source = this.cluster?.host(key)?.conn || this.base;
      const operation = original.operation ?? this.pendingWrite(key, source?.incarnation,
        original.body.command, original.context)?.operation;
      this.retire(operation);
    }
    if (original?.body.op === "ticket_detail") {
      const board = this.active?.pin.board;
      const card = this.board?.current;
      const ticket = reply.ticket;
      if (card && board && original.context?.board === board &&
          reply.result === "ticket_detail" && ticket?.id === card.id) {
        const session = original.context.session;
        const helper = session && card.agent?.session !== session
          ? card.helpers?.find((h) => h.session === session)
          : undefined;
        const replyHelper = helper ? ticket.helpers?.find((h) => h.session === session) : undefined;
        const stamped = helper ? (helper.detail_stamp && replyHelper?.detail_stamp) : (card.detail_stamp && ticket.detail_stamp);
        const key = stamped ? ticketDetailKey(ticket, session) : original.context.key;
        const preview = original.context.preview && this.detailAsked === original.context;
        this.ticketDetail = { board, key, session, ticket, preview };
        this.sessions.observe(board, this.currentTicket);
        this.visitHands();
        this.emit();
      } else if (original.context?.preview && this.detailAsked === original.context && this.ticketDetail?.preview) {
        // A refused refresh cannot keep a finished step running indefinitely.
        this.ticketDetail.preview = false;
        this.ticketDetail.card = undefined;
        this.emit();
      }
      // A read from an earlier visit may have blocked the first request
      // for the newly visible Chat. Never poll on our own reply.
      this.loadTicketDetail(this.detailAsked !== original.context);
      return;
    }
    if (typeof original?.context === "function") return original.context(reply);
    if (typeof original?.context === "string" && original.context.startsWith("sent:")) {
      this.onSentReply(original.context.slice("sent:".length), reply);
      return;
    }
    if (typeof original?.context === "string" && original.context.startsWith("start:")) {
      const [, id, session] = original.context.split(":");
      this.onStartReply(id, reply, session);
      return;
    }
    if (original?.context === "edit") {
      this.onEditReply(this.editTag(key, id), reply);
      return;
    }
    const context = typeof original?.context === "string" ? original.context : "";
    if (context.startsWith("notes:")) return this.onNotes(context, reply);
    if (context.startsWith("note:")) return this.onNote(context, reply);
    if (context.startsWith("notew:")) return this.onNoteReply(context.slice("notew:".length), reply);
    if (context.startsWith("tell:")) return this.onTold(reply);
    if (reply.result === "awareness") {
      const originBoard = this.active?.pin.board;
      if (!this.macPushAcknowledged(key)) {
        const rawCurrent = this.ticketOnScreen();
        const current = rawCurrent && !this.awaitingPendingSession(rawCurrent.id) ? rawCurrent : null;
        showAlert(
          reply,
          current?.id || null,
          (ticket, session) => this.navigateTicket(originBoard, ticket, session ? { session } : undefined),
          current ? this.visibleSession() : null,
          current ? this.viewingHelper(current) : false,
          !!this.push?.hideDetails,
        );
      }
      this.refresh();
      return;
    }
    if (reply.result === "changed") {
      this.refresh();
      return;
    }
    // A refused board answer (T-1008) is said, never waited on: the next
    // tick asks again, and a board that comes clears it.
    if (reply.result === "rejected" && original?.body.op === "snapshot") {
      // Another computer's refusal is its own; the board's lead speaks.
      if (this.cluster.size > 1 && key !== this.keyOf(this.connection)) return;
      this.refused = this.status = refusedBoardWords(reply.message);
      this.sync();
      return;
    }
    if (reply.result === "board") {
      // A computer the seat removed says nothing more (T-1628); one that
      // remains may name those removed.
      if (this.cluster.revoked(key)) return;
      if (Array.isArray(reply.revoked_hosts) && reply.revoked_hosts.length && this.revokeHosts(key, reply) && this.active?.revoked) return;
      this.retryPeers();
      // A board on several computers is one board (T-1618); a board on one
      // is that computer's answer, as before.
      const here = this.active.pin.board;
      const at = this.nextLiveAt(here);
      if (this.cluster.size > 1 || key !== here || reply.team_board || this.active?.team || Array.isArray(reply.peer_hosts)) {
        reply = this.clusterBoard(key, reply, at);
        if (!reply) return;
      } else {
        this.cluster.took(key, reply, at);
        if (key === here) (this.peerShelfAt ||= new Map()).set(here, at);
        // The paired computer's own seat only (T-1667), and a session held
        // where this page cannot reach takes no words (T-1630).
        reply = ownSeats(reply, reply.host_device || this.active.device);
        if (Array.isArray(reply.tickets)) reply = { ...reply, tickets: reply.tickets.map((t) => this.asleepCard(t)) };
      }
      this.refused = undefined;
      if (!this.board) {
        this.board = this.makeBoard(this.active.selected);
        this.boards.set(here, this.board);
      }
      this.board.update({ ...reply, tickets: this.edits.wear(here, reply.tickets) }, { at });
      if (this.pendingLink?.board === here) {
        const wantTicket = this.pendingLink.ticket;
        const wantSession = this.pendingLink.session;
        const card = this.board.tickets.find((t) => t.id === wantTicket);
        if (card) {
          this.board.selected = wantTicket;
          if (this.pendingLink.detail && !this.detailOpen) {
            this.detail(true, { skipHistory: true });
          }
        }
        const satisfied = !!card && (!wantSession || !!sessionAgent(card, wantSession));
        if (satisfied) {
          if (!wantSession) this.pendingLink = undefined;
          else this.pendingLink.awaitLive = false;
        } else if (this.pendingLink.refreshAfterInflight) {
          this.pendingLink.refreshAfterInflight = false;
          this.refresh();
        } else {
          const source = this.cluster?.host(key)?.conn || this.base;
          const moreInflight = this.connections.some((c) => c?.online && c !== source && c.has("snapshot"));
          if (!moreInflight) {
            this.pendingLink.awaitLive = false;
            if (!card || !wantSession) this.pendingLink = undefined;
          }
        }
      }
      for (const ticket of this.board.tickets) this.sessions.observe(here, ticket);
      this.noticeRestart();
      this.noticeHands(here);
      this.notePickups(reply.tickets);
      this.startLanded(reply.tickets);
      if (this.active.title !== reply.title || this.active.selected !== this.board.selected) {
        this.active.title = reply.title;
        this.active.selected = this.board.selected;
        this.persist();
      }
      // When the connection came back (T-1996): rows read before it are as
      // old as the drop, and say nothing of what a turn is on now.
      if (!this.live) this.liveAt = Date.now();
      this.live = true;
      this.gap = false;
      this.liveFeatures = this.connection?.features || [];
      this.down = false;
      this.peeks.again(this.active.pin.board);
      this.phase = "live";
      this.status = this.linkStatus = "Connected";
      this.rememberBoard();
      this.restoreReturned();
      this.sync();
      this.loadTicketDetail();
      this.preview();
      this.foreground();
      this.loadNotes();
      this.sendHeld();
      this.mailbox?.renew?.();
      this.sendWaiting();
      this.rerouteMail();
    } else if (reply.result === "transcript" && original?.body.op === "transcript") {
      const entry = this.sessions.entries.get(original.context);
      if (entry) {
        if (original.body.before != null) {
          entry.chat = mergePage(entry.chat, original.body, reply);
          entry.chatOlder = false;
        } else {
          // A reader scrolled up keeps what they read past a burst (T-1599).
          const got = landTail(entry.chat, entry.chatPendingTail, original.body, reply, entry.chatFollowing);
          // A new conversation starts at its own tail. A clamp as the old
          // rows disappear no longer looks like the reader scrolling there.
          if (entry.chat && entry.chat.conversation !== got.chat.conversation) {
            entry.chatFollowing = true;
            entry.chatUnread = false;
            entry.chatPlace = undefined;
          } else if (got.unread) entry.chatUnread = true;
          entry.chat = got.chat;
          entry.chatPendingTail = got.pending;
        }
        this.placeLines(entry);
        entry.chatAt = Date.now();
        entry.chatError = "";
        this.landWords(entry);
        this.landWake(entry);
      }
      this.sync();
      if (entry?.chatWantsOlder) this.older();
    } else if (reply.result === "preview" && original?.body.op === "preview") {
      const session = this.sessions.entries.get(original.context);
      if (session) {
        session.output = reply.lines.join("\n");
        session.cols = Number.isInteger(reply.cols) && reply.cols > 0 ? reply.cols : undefined;
        session.receivedAt = Date.now();
        if (session.following) session.displayed = session.output;
        else session.unread = session.output !== session.displayed;
      }
      this.sync();
    } else if (["delivery", "rejected", "taken_back"].includes(reply.result)) {
      const session = this.sessions.entries.get(original?.context);
      const command = ["prompt", "send_now", "take_back", "permission", "dialog"].includes(original?.body.op)
        ? id
        : original?.body.op === "status"
          ? original.body.command
          : undefined;
      // A request id is one computer's: its receipt is the one sent there.
      const source = this.cluster.host(key)?.conn || (key === this.active?.pin.board ? this.base : undefined);
      const inc = source?.incarnation;
      if (command !== undefined) {
        if (!source || this.goneHost(key) || (inc === undefined && this.cluster.size > 1) ||
          !this.sessions.reply(session, reply, command, inc, source.entry?.pin)) return;
        if (reply.result === "taken_back") {
          this.wakeTaken(session, reply.text);
          this.letterTaken(session, reply.text);
        }
        this.tell(session);
      } else if (reply.result === "rejected" && original?.body.op === "transcript" && session) {
        session.chatOlder = false;
        if (!session.chat) session.chatError = `Conversation unavailable: ${reply.message}`;
      } else if (reply.result === "rejected" && original?.body.op === "preview" && session) {
        session.displayed = `Preview unavailable: ${reply.message}`;
        // A rejected preview can indicate session replacement; refresh identity.
        this.refresh();
      }
      this.sync();
      if (["delivery", "taken_back"].includes(reply.result) || ["send_now", "take_back"].includes(original?.body.op))
        this.refresh();
    }
  }

  // ---- the hand bar (T-1598) ---------------------------------------------
  // A visit is one conversation on one open ticket page: its stops are the
  // hands open when it began and those raised since, and a stop lowered or
  // withdrawn stays (quiet) until the page is left. Leaving is closing the
  // page, another ticket or board, or another session or conversation; a
  // dropped connection is not leaving, and away the stops wait unchanged.
  visitHands() {
    const entry = this.entry;
    const ticket = this.board?.current;
    const open = !!ticket && !!entry && (narrow() ? this.detailOpen : this.board.mode !== "board" || this.detailOpen);
    const key = open ? `${entry.key}|${entry.chat?.conversation ?? ""}` : "";
    if (key !== this.handVisitKey) {
      for (const was of [this.handVisitEntry, entry]) {
        if (!was) continue;
        was.handVisit = was.handAt = was.handTarget = was.handReveal = was.handPin = was.handsPassed = undefined;
        was.editorOpened = false;
      }
      this.handVisitKey = key;
      this.handVisitEntry = key ? entry : undefined;
      this.handSaid = "";
    }
    // The hands seen up on this visit to the ticket (T-1866), which `Chat`
    // keeps where they stand once lowered: by the ticket page, not its
    // conversation, so the first page landing keeps them, and a Terminal
    // tab between keeps them too. Leaving the page forgets them.
    const seenKey = open ? entry.key : "";
    if (seenKey !== this.handSeenKey) {
      for (const was of [this.handSeenEntry, entry]) if (was) was.handSeen = undefined;
      this.handSeenKey = seenKey;
      this.handSeenEntry = seenKey ? entry : undefined;
    }
    const projected = open ? this.currentHands(this.currentTicket) : undefined;
    if (seenKey && this.live) {
      entry.handSeen ||= new Set();
      // Seen waiting on the person: an earlier conversation's answered hand
      // (never closed) is not kept by being drawn (T-1869).
      for (const h of projected || handSource(this.currentTicket?.agent)) if (!handDone(h)) entry.handSeen.add(h.id);
    }
    if (!key || !this.live) return;
    const before = entry.handVisit;
    entry.handVisit = projected ? projected.filter(h => h.waits) : nextVisit(before, handSource(this.currentTicket?.agent));
    if (entry.handAt && !this.handStops.some(h => h.id === entry.handAt)) {
      const oldIndex = before?.findIndex(h => h.id === entry.handAt) ?? 0;
      // A completed v2 reply releases the selection. The bar can now prefer
      // the newest actionable hand, including when a board-only stop follows it.
      entry.handAt = this.decisionConnection(ticket)?.features.includes("hand_answers_v2")
        ? undefined : this.handStops[Math.min(Math.max(oldIndex, 0), this.handStops.length - 1)]?.id;
      entry.handTarget = entry.handAt;
      entry.handPin = entry.handReveal = undefined;
    }
    const added = before ? entry.handVisit.filter((h) => !before.some((b) => b.id === h.id)) : [];
    if (added.length) this.handSaid = `A new hand: ${added.at(-1).reason}`;
  }
  // The stops the bar steps through: none away, where no hand is known up.
  get handStops() {
    return this.steady ? (this.entry?.handVisit || []).filter(h => !h.closed_by) : [];
  }
  // The selected stop: the one pressed last, else the newest open one.
  get handIndex() {
    const stops = this.handStops;
    const at = stops.findIndex((s) => s.id === this.entry?.handAt);
    if (at >= 0) return at;
    const ticket = this.currentTicket;
    if (ticket?.person_hands) {
      const actionable = stops.findLastIndex(h => this.handActions(ticket,h).length ||
        (h.setup && h.waits && this.proposalDecisionConnection(ticket) && this.boardAllows("proposal_decisions_v1")) ||
        this.canLowerHand(ticket, h));
      if (actionable >= 0) return actionable;
    }
    return newestOpen(stops);
  }
  // Whether the bar is on the page: the conversation on screen, live, with
  // a stop to show.
  handBarShown(ticket) {
    const active = ticket ? this.activeAgent(ticket) : undefined;
    return !!ticket && this.handStops.length > 0 && (this.currentHands(ticket) ? this.paneOnScreen(this.active?.pin.board, ticket.id) && (this.chatShown || !active) : this.chatOnScreen(this.active?.pin.board, ticket.id));
  }
  // A press on the bar, a step or the chip: the stop becomes the selection,
  // and the conversation shows it in the same commit (`Chat`).
  showHand(id, how = "main") {
    const entry = this.entry;
    const stops = this.handStops;
    const at = stops.findIndex((s) => s.id === id);
    // A question or a mode change can open fields without moving focus.
    // Recovery controls can belong to a hand no longer on the bar.
    if (entry && how === "answer" && this.chatShown) {
      entry.editorOpened = true;
      entry.handTarget = id;
      entry.handPin = entry.handReveal = undefined;
      entry.chatFollowing = false;
    }
    if (!entry || at < 0) {
      if (how === "answer") this.emit();
      return;
    }
    entry.handAt = entry.handTarget = id;
    if (how !== "answer") {
      entry.editorOpened = false;
      entry.handReveal = { id, focus: how === "main" };
    }
    const stop = stops[at];
    const state = !stop.closed_by ? "waiting on you" : stop.closed_by === "person" ? "lowered by you" : stop.closed_by === "agent" ? "withdrawn" : "closed";
    this.handSaid = `Hand ${at + 1} of ${stops.length}, ${state}: ${stop.reason}`;
    this.emit();
  }
  stepHand(step) {
    const stops = this.handStops;
    if (!stops.length) return;
    this.showHand(stops[Math.max(0, Math.min(stops.length - 1, this.handIndex + step))].id, "step");
  }
  // The chip (keyboard up): the selected hand first, then each older one,
  // round to the newest.
  walkHand() {
    const stops = this.handStops;
    if (!stops.length) return;
    const at = this.handIndex;
    this.showHand(stops[walkFrom(at, stops.length, this.entry.handTarget === stops[at].id)].id, "chip");
  }
  // What `Chat` did with a press: nothing to do when the row was in view;
  // a scroll leaves the end, and holds there until the reader scrolls.
  handRevealed(entry, shown, ask) {
    entry.handReveal = undefined;
    if (!shown) return;
    if (ask.focus) shown.row.focus({ preventScroll: true });
    if (shown.top == null) {
      if (entry.handPin && entry.handPin.id !== ask.id)
        entry.handPin = { id: ask.id, top: entry.chatScroll ?? entry.handPin.top };
      return;
    }
    entry.chatFollowing = false;
    entry.chatScroll = shown.top;
    entry.handPin = { id: ask.id, top: shown.top };
    this.emit();
  }
  // The reader went to the end past these hands (T-2044), so words under them
  // are followed: the stops, known away too, and a hand that waits on no one
  // with its editor open (a delivery to send again).
  passHands(entry) {
    const ticket = this.board?.current;
    entry.handsPassed = new Set([
      ...(entry.handVisit || []).filter((h) => !h.closed_by),
      ...(this.currentHands(ticket) || []).filter((h) => this.handDraft(ticket, h)?.open),
    ].map((h) => h.id));
  }
  // Words came in under an open hand in view (T-2044): the chat stays, and
  // Jump to latest goes to them.
  chatHeld(entry) {
    entry.chatFollowing = false;
    entry.chatUnread = true;
    this.emit();
  }
  // System notifications cover new hands outside the conversation on
  // screen. The hand bar covers the conversation's own hands (T-1598).
  noticeHands(board) {
    const counts = handCounts(this.board.tickets);
    const before = this.handCounts?.board === board ? this.handCounts.counts : undefined;
    this.handCounts = { board, counts };
    if (!before) return;
    const ticket = this.board.current;
    const onScreen = !document.hidden && ticket && this.chatOnScreen(board, ticket.id);
    const shown = onScreen ? ticket.id : null;
    const shownSession = onScreen ? (this.activeAgent(ticket)?.session || "") : null;
    for (const rise of newHands(before, counts, shown, shownSession)) {
      const t = this.board.tickets.find((x) => x.id === rise.ticket);
      if (!t || this.macPushAcknowledgedForTicket(t, board)) continue;
      if (rise.sibling && rise.session && !sessionAgent(t, rise.session)) continue;
      const helper = rise.session ? t.helpers?.find((h) => h.session === rise.session) : undefined;
      const who = helper ? helperRecipient(helper) : "";
      const reason = rise.hand?.reason || (rise.first ? t.hand?.reason : "");
      showHandAlert({
        ticket: t.id,
        session: rise.session,
        hand: rise.hand?.id,
        sibling: rise.sibling,
        helper: !!helper,
        hideDetails: !!this.push?.hideDetails,
        words: rise.sibling && !rise.session
          ? (t.person_hands ? "on another session of this ticket" : "on another session of this ticket · your terminal shows it")
          : `${t.key}${who ? ` · ${who}` : ""} · ${t.title.slice(0, 120)}${reason ? ` · ${reason}` : ""}`,
      }, (id, session) => this.navigateTicket(board, id, session ? { session } : undefined));
    }
  }
  // What needs the person outside the conversation on screen: every other
  // ticket that needs you, and, from an older host that names only the
  // seat's own hands, how many more this ticket holds. None away. A host
  // that lists the ticket's hands has every one on its page (T-1869: in the
  // conversation, or on their own with no agent): none is elsewhere.
  get needsElsewhere() {
    if (!this.steady || !this.board) return [];
    const here = this.currentTicket;
    const rows = this.board.tickets.filter((t) => t.id !== here?.id && needsYou(t)).map((t) => ({ ticket: t, why: needWhy(t) }));
    if (here && !this.currentHands(here)) {
      const more = handCount(here) - handSource(here.agent).filter((h) => !h.closed_by).length;
      if (more > 0) rows.push({ here: true, count: more });
    }
    return rows;
  }
  openNeeds(on) {
    this.needsOpen = on;
    this.emit();
  }

  // ---- reading the output --------------------------------------------------
  outputScrolled(node) {
    const entry = this.entry;
    if (!entry || !node.getClientRects().length) return;
    const wasFollowing = entry.following;
    const wasUnread = entry.unread;
    entry.scroll = node.scrollTop;
    entry.following = node.scrollHeight - node.clientHeight - entry.scroll < 24;
    // A paused 50-line window stays frozen until the reader explicitly follows.
    if (entry.following && entry.unread) {
      entry.displayed = entry.output;
      entry.unread = false;
    }
    if (wasFollowing !== entry.following || wasUnread !== entry.unread) this.emit();
  }
  // Only a reader move can break a pin, promote a held page or request
  // older rows. The viewport already classified and measured the scroll.
  chatScrolled({ top, following }) {
    const entry = this.entry;
    if (!entry) return;
    // While the connection is being checked, the conversation is drawn
    // without what only a live page shows (its words being written, its
    // step, the board's hands), and a box that got shorter under a reader
    // just off its end reads as the end: a reader scrolled up stays
    // scrolled up until the page is live again and drawn so (T-1599, S1).
    if ((!this.live || entry.chatAway) && entry.chatFollowing === false && following) {
      if (!entry.handPin) entry.chatScroll = top;
      return;
    }
    const was = [entry.chatFollowing, entry.chatUnread, entry.handTarget];
    // The bar keeps its selection, but the reader has left the shown stop.
    entry.handPin = entry.handTarget = undefined;
    // Back at the end passes the hands up now. A reader who never left it has
    // passed none: a finger resting there still finds the choices held.
    if (!following) entry.handsPassed = undefined;
    else if (entry.chatFollowing === false) this.passHands(entry);
    entry.chatScroll = top;
    entry.chatFollowing = following;
    if (entry.chatFollowing) {
      entry.chatUnread = false;
      this.promoteTail(entry);
    }
    // Near the top asks for the page before; at the end it does not (a short
    // held part, its tail just swapped in, is both).
    if (!following && top < 240) this.older();
    if (was[0] !== entry.chatFollowing || was[1] !== entry.chatUnread || was[2] !== entry.handTarget) this.emit();
  }
  // The tail held beside a reader scrolled up (T-1599) becomes the
  // conversation once they go to its end; the pages above wait for the
  // reader to scroll up again.
  promoteTail(entry) {
    if (!entry.chatPendingTail) return;
    entry.chat = entry.chatPendingTail;
    entry.chatPendingTail = undefined;
    entry.chatWantsOlder = false;
  }
  latest() {
    const entry = this.entry;
    if (!entry) return;
    if (this.chatShown) {
      entry.chatFollowing = true;
      entry.chatJumped = true;
      this.passHands(entry);
      entry.editorOpened = false;
      entry.handReveal = undefined;
      entry.chatUnread = false;
      entry.handPin = entry.handTarget = undefined;
      this.promoteTail(entry);
      this.sync();
      return;
    }
    entry.following = true;
    entry.unread = false;
    entry.displayed = entry.output;
    this.sync();
  }
  setRail(rail) {
    this.rail = rail;
    if (rail) this.boardMenuOpen = false;
    remember("mesophon-sidebar", rail ? "rail" : "full");
    this.emit();
  }

  // ---- composer ------------------------------------------------------------
  editDraft(entry) {
    entry.sendUntil = undefined;
    if (this.sendGuard?.board === entry.board && this.sendGuard.ticket === entry.ticket) this.sendGuard = undefined;
    entry.pinnedDraft = undefined;
    const masked = editPrompt(entry);
    return masked;
  }
  setDraft(text) {
    if (!this.entry || this.entry.sending) return;
    this.editDraft(this.entry);
    this.entry.draft = text;
    this.emit();
  }
  reviewDraft() {
    if (!this.entry) return;
    this.entry.review = false;
    this.focus = "prompt";
    this.sync();
  }
  // Deny and say why (T-1208), the desk's "No, and tell it what to do
  // differently": the deny goes as any other, and the message box takes the
  // cursor for the words, which go to the agent as a prompt does.
  sayWhy() {
    if (!this.entry) return;
    this.entry.why = true;
    this.focus = "prompt";
    this.emit();
  }
  setDelivery(mode) {
    if (!this.entry) return;
    this.entry.mode = mode;
    this.sync();
  }
  // The composer's tier pick (T-643), the desk ask field's `^r`: it rides
  // the next prompt, and a pick the agent did not launch on restarts it on
  // that tier when its turn ends, with the words.
  setPromptTier(tier) {
    if (!this.entry) return;
    this.entry.tier = tier;
    this.sync();
  }
  // The tier the composer shows: its pick, else the ticket's own (including a
  // pending switch), else the running agent's when the ticket names none in the ring.
  promptTier(ticket, entry = this.entry) {
    if (entry?.tier) return entry.tier;
    const choices = this.tierChoices(ticket);
    if (!choices.length) return ticket?.tier || ticket?.agent?.tier || "";
    if (ticket?.tier && choices.some((t) => t.id === ticket.tier)) return ticket.tier;
    if (ticket?.agent?.tier && choices.some((t) => t.id === ticket.agent.tier)) return ticket.agent.tier;
    return "";
  }
  // Whether the next prompt restarts the agent on another tier.
  switchesTier(ticket, entry = this.entry) {
    const pick = this.promptTier(ticket, entry);
    const agent = ticket?.agent;
    return !!pick && !!agent?.tier && this.tierChoices(ticket).length > 0 && pick !== agent.tier;
  }
  // Whether the queued row's button acts now. A helper's needs the entry it
  // drew (T-2109), and words waiting for its wake can still be taken back.
  queueReady(op) {
    const entry = this.entry;
    const ticket = this.currentTicket;
    const seat = this.seatOf(ticket);
    if (!entry || !this.hostLive(ticket) || (seat?.queued == null && seat?.queue == null) ||
        (entry.receipt?.waiting && entry.receipt.status !== "queued") || (op === "send_now" && sendRefused(seat))) return false;
    if (!seat.helper) return !!seat.agent?.promptable;
    return !!this.live && seat.queue?.entry != null && this.helperWrites(ticket) &&
      (!!seat.agent?.promptable || (op === "take_back" && seat.agent?.state === "sleeping"));
  }
  queueAction(op) {
    const entry = this.entry;
    const current = this.seatOf();
    if (!this.queueReady(op)) return;
    const c = this.via(entry.ticket);
    // The entry the page drew, where the host names one (T-1872): a key
    // pressed on words since gone acts on nothing, never the next words.
    // An older host names none and is asked as before.
    const at = current.queue?.entry != null ? { entry: current.queue.entry } : {};
    const id = this.write(c, { op, ticket: entry.ticket, session: entry.session, ...at }, entry.key);
    // Someone else's held words are not the person's: nothing of them is
    // kept to come back to the composer.
    const words = current.queued ?? "";
    if (id !== undefined) {
      this.sessions.sent(entry, id, c.incarnation, op, words, words, c.entry?.pin, this.queuedLetter(entry, words));
      if (op === "send_now") this.trackPrompt(entry, c, id);
    } else return this.refuse(entry, "Delivery unknown. Check the agent before trying again.");
    this.sync();
  }
  swapReturned() {
    const entry = this.entry;
    if (!entry?.returned || entry.sending) return;
    this.editDraft(entry);
    const returned = entry.returned;
    entry.returned = entry.draft ? { text: entry.draft, session: entry.session } : undefined;
    entry.draft = returned.text;
    entry.review ||= returned.session !== entry.session;
    this.focus = "prompt";
    this.sync();
  }
  guardSend(entry, began) {
    // The store also sees keyboard submits and restored drafts. Only the
    // pointer guard uses the press timestamp and covers a move onto Stop.
    entry.sendUntil = Date.now() + 500;
    if (began !== undefined) this.sendGuard = { board: entry.board, ticket: entry.ticket, until: began + 500 };
  }
  submitPrompt(began, { resume = false } = {}) {
    const entry = this.entry;
    if (entry) entry.why = false;
    const agent = this.seatOf(this.board?.current)?.agent;
    // A picture still being read would be left out of the words (T-1219).
    if (!entry || entry.sending || entry.held || entry.reading > 0 || maskedBy(entry) ||
        !this.pinned(entry, this.board?.current)) return;
    // The separate Resume button is a new action, even just after a refusal.
    if (resume ? !this.stopped(this.board?.current) : Date.now() < entry.sendUntil) return;
    // Over an empty, a parked or a stopped seat a blank field is a plain
    // start, wake or resume (T-1208, the person's decision): the ticket's
    // own title and description are the first turn. Everywhere else a
    // press with no words sends nothing.
    const ticket = this.board?.current;
    const starts = this.composerStarts(ticket);
    if (!entry.draft.trim()) {
      if (starts && this.canComposeStart) this.sendPrompt(entry, "", [], true);
      return;
    }
    const picked = new Set();
    promptMarkers(entry.draft, entry.pictures, (marker, item) => { picked.add(item); return marker; });
    const pictures = [...picked];
    const attached = pictures.length ? pictures : entry.pictures;
    // Held on a computer out of reach (T-1630): the words stay in the box.
    const away = this.holderAway(ticket);
    if (away)
      return this.refuse(entry, attached.length
        ? this.attachmentRefusal(attachmentKind(attached), { ticket, onSend: true })
        : awayWords("Not sent", away));
    // Pressed while the connection is remade (T-2087): the words wait for it
    // a moment. Pictures are refused below, words and all kept.
    if (!starts && !attached.length && this.holdsSend(ticket)) return this.holdPrompt(entry, ticket, began);
    if (this.mailsPrompt(ticket)) return this.mailPrompt(entry);
    const asleep = this.ownerAsleep(ticket);
    if (asleep)
      return this.refuse(entry, attached.length
        ? this.attachmentRefusal(attachmentKind(attached), { ticket, onSend: true })
        : awayWords("Not sent", asleep));
    if (!starts && (!this.live || !agent?.promptable ||
      entry.review || entry.receipt?.waiting || entry.answer?.waiting)) {
      if (!this.live && attached.length && !entry.review && !entry.receipt?.waiting && !entry.answer?.waiting)
        this.refuse(entry, this.attachmentRefusal(attachmentKind(attached), { ticket, onSend: true }));
      return;
    }
    // The pictures the words name go up first (T-853), then the words
    // linked to them, as a note's do; the draft keeps its own words and
    // its pictures until the host has taken them.
    if (pictures.length) {
      if (pictures.some(p => p.name ? !this.canAskFiles : !this.canAskPictures)) {
        this.refuse(entry, this.attachmentRefusal(attachmentKind(pictures), { ticket, onSend: true }));
        return;
      }
      this.sendPicturedPrompt(entry, pictures, starts, began);
      return;
    }
    this.sendPrompt(entry, entry.draft, [], starts, undefined, began);
  }
  async sendPicturedPrompt(entry, pictures, starts, began) {
    const words = entry.draft;
    const current = () => this.entry === entry && this.pinned(entry, this.board?.current) && entry.draft === words;
    // Up to the computer the words go to (T-1618), where the agent reads
    // them: a start's chosen one, else the session's; an asleep or offline
    // one takes none, and never enters upload state (T-1980).
    const ticket = this.board?.tickets.find((t) => t.id === entry.ticket);
    const conn = this.targetOf(ticket, starts);
    if (!this.hostLive(ticket) || !conn?.online)
      return this.refuse(entry, this.attachmentRefusal(attachmentKind(pictures), { ticket, onSend: true, mails: this.mailsPrompt(ticket) }));
    if (!starts) {
      entry.uploadingPrompt = { text: words };
      this.guardSend(entry, began);
    }
    const ids = await this.sendPictures(entry, pictures, entry.ticket, current, conn);
    entry.uploadingPrompt = undefined;
    if (!ids && current() && entry.error) return this.refuseError(entry);
    if (!ids) return this.sync();
    const uploads = [...ids.values()];
    const text = promptMarkers(words, pictures, (marker, p) => `${marker}(mesimon-attachment:${ids.get(p.n)})`);
    if (current() ? !this.sendPrompt(entry, text, uploads, starts, conn) : (this.sync(), true)) this.giveUp(conn, uploads);
  }

  // ---- a message that did not go (T-2143) ----------------------------------
  // What its line offers: "retry" sends it again as it was, "wait" is the
  // same button while nothing can go, "edit" puts it back in the box where
  // the press would mean something else (another session, a wake), and
  // "copy" is for an agent that takes no words. One nobody can account for
  // is never sent or edited from here, whatever asks: it may have arrived.
  nextFor(entry, message) {
    if (message.status !== "rejected") return "copy";
    const ticket = this.board?.current;
    if (!entry || entry !== this.entry || !ticket) return "wait";
    if (this.viewingHelper(ticket) && this.helperShut(ticket)) return "copy";
    if (message.session !== entry.session) return "edit";
    const agent = this.seatOf(ticket)?.agent;
    const starts = this.composerStarts(ticket);
    if (!starts && ["sleeping", "exited"].includes(agent?.state) && this.live) return "edit";
    if (starts && !message.wakes) return "edit";
    const ready = starts ? this.canComposeStart
      : this.live && this.hostLive(ticket) && !!agent?.promptable && !entry.receipt?.waiting && !entry.answer?.waiting;
    return ready && !entry.sending && !entry.held && !entry.uploadingPrompt && !message.sending &&
      this.pinned(entry, ticket) ? "retry" : "wait";
  }
  async resendMessage(entry, message) {
    if (Date.now() < entry.sendUntil || !entry.failed.includes(message) || this.nextFor(entry, message) !== "retry") return;
    const ticket = this.board.current;
    const starts = this.composerStarts(ticket);
    const { pictures } = message;
    let ids = new Map(), conn;
    if (pictures.length) {
      conn = this.targetOf(ticket, starts);
      const refused = (why) => {
        message.why = why;
        this.emit();
      };
      if (!conn?.online || pictures.some((p) => (p.name ? !this.canAskFiles : !this.canAskPictures)))
        return refused(this.attachmentRefusal(attachmentKind(pictures), { ticket, onSend: true }));
      const current = () => entry.failed.includes(message) &&
        this.pinned(entry, this.board?.tickets.find((t) => t.id === entry.ticket));
      message.error = "";
      ids = await this.sendPictures(message, pictures, entry.ticket, current, conn);
      if (!ids) return refused(message.error || message.why);
      // The seat can have changed while they went up.
      if (!current() || entry.receipt?.waiting || entry.held || starts !== this.composerStarts(this.seatTicket(entry))) {
        this.giveUp(conn, [...ids.values()]);
        return this.sync();
      }
    }
    const text = promptMarkers(message.text, pictures, (marker, p) => `${marker}(mesimon-attachment:${ids.get(p.n)})`);
    const uploads = [...ids.values()];
    if (!this.sendPrompt(entry, text, uploads, starts, conn, undefined, message.text, message)) this.giveUp(conn, uploads);
  }
  seatTicket(entry) {
    return this.board?.tickets.find((t) => t.id === entry.ticket);
  }
  // Back to the box, pictures and all. Words begun there since are kept
  // beside it, as a take back keeps them, so there must be room for them.
  canEditMessage(entry, message) {
    return entry === this.entry && message.status === "rejected" && !message.sending && !entry.sending && !entry.held && !entry.reading && !maskedBy(entry) &&
      (!entry.draft || entry.draft === message.text || !entry.returned);
  }
  editMessage(entry, message) {
    if (!entry.failed.includes(message) || !this.canEditMessage(entry, message)) return;
    this.sessions.unfail(message);
    this.editDraft(entry);
    if (entry.draft && entry.draft !== message.text) entry.returned = { text: entry.draft, session: entry.session };
    entry.draft = message.text;
    entry.review ||= message.session !== entry.session;
    entry.pictures.push(...message.pictures.splice(0));
    this.focus = "prompt";
    this.sync();
  }
  discardMessage(message) {
    if (message.sending) return;
    message.dropped = true;
    this.sessions.unfail(message);
    this.sessions.letGo(message.pictures?.splice(0) || []);
    this.sync();
  }
  // The words to the agent as the host reads them (`text`, the draft with
  // its pictures linked), with the pictures' ids. The receipt keeps the
  // draft's own words, so a refusal gives them back pictures and all.
  // `conn`, when given, is the computer the pictures already went to.
  // `words` are the composer's own when they are no longer its draft: a
  // held send's, behind which another draft may have begun (T-2087).
  // `again` is a message sent once more from its own bubble (T-2143), with
  // the delivery and tier it had: the box and its draft have no part in it.
  // Answers whether the words left.
  sendPrompt(entry, text, uploads, starts, conn, began, words = entry.draft, again = undefined) {
    const { mode, tier } = again || entry;
    const target = this.board?.tickets.find(t => t.id === entry.ticket);
    if (!this.pinned(entry, target) || (conn && conn !== this.targetOf(target, starts))) return;
    if (byteCount(text) > PROMPT_MAX_BYTES) {
      this.refuse(entry, "Prompt must fit in 32 KiB.");
      return;
    }
    // Asked of the computer, not of the card: an older one would read a
    // helper's session as nobody's.
    if (entry.helper && !this.helperWrites(target)) return this.refuse(entry, "Not sent: prompt at your terminal.");
    if (starts) {
      const wakes = entry.helper;
      const resumes = !wakes && this.resumes && this.stopped(target);
      // The conversation first, so the start's news is said there (T-1245).
      this.showChat(entry.ticket);
      const left = wakes ? this.wakeHelper(entry.ticket, entry.session, text, uploads, conn) : resumes ? this.resumeAgent(entry.ticket, text, tier, uploads, conn, entry.session) : this.startAgent(entry.ticket, text, tier, uploads, conn);
      if (left) {
        const item = wakes ? this.starts.get(entry.board, entry.ticket, entry.session) : this.startOf(target);
        if (!entry.session && entry.pictures.some(p => p.name)) item.fileDraft = { entry, words };
        else {
          // Pictures the item holds go back whole on a refusal, a main
          // agent's wake too: only those nobody holds are let go.
          const pictures = again ? again.pictures : entry.pictures;
          if (entry.session) {
            const chat = entry.chatPendingTail || entry.chat;
            item.sentDraft = { entry, words, pictures, tier };
            Object.assign(item, { conversation: chat?.conversation, from: chat?.end });
          } else dropPictures(entry);
          if (wakes) entry.wake = item;
          if (again) this.sessions.unfail(again);
          else {
            entry.pictures = [];
            entry.draft = "";
            entry.tier = undefined;
          }
          entry.delivery = "";
        }
      }
      this.sync();
      return left;
    }
    const agent = this.seatFor(entry, target).agent;
    // A helper keeps the tier it was started on (T-2109).
    const pick = entry.helper ? undefined : tierPick(this, target, tier);
    const c = conn || this.via(entry.ticket);
    const id = this.write(c,
      // Steer is off while the agent waits on you (T-568), and while a tier
      // switch waits for the turn's end (T-643): the words queue.
      { op: "prompt", ticket: entry.ticket, session: entry.session, text,
        queued: (mode === "queue" && picksDelivery(agent)) || (waitsOnYou(agent) && !agent?.pane_review) || (!entry.helper && this.switchesTier(target, { tier })),
        ...(pick ? { tier: pick } : {}), ...(uploads.length ? { uploads } : {}) },
      entry.key,
    );
    if (id !== undefined) {
      this.sessions.sent(entry, id, c.incarnation, "prompt", words, text, c.entry?.pin);
      // A reviewed retry after loss now has its own live receipt.
      if (!again) entry.inheritedFrom = undefined;
      Object.assign(entry.receipt, { composer: true, mode, tier });
      this.trackPrompt(entry, c, id);
      if (!uploads.length) this.guardSend(entry, began);
      if (again) {
        // What the box holds now is another draft.
        Object.assign(entry.receipt, { edited: true, stranded: true, pictures: again.pictures });
        this.sessions.unfail(again);
      } else entry.tier = undefined; // The pick is the ticket's now; the next board says so.
    } else if (again) again.why = "the connection dropped";
    else {
      // It never left this page, so it is known not to have gone.
      const message = { op: "prompt", id: ++this.unsentId, incarnation: "unsent", text: words, mode, tier, edited: entry.draft !== words };
      this.sessions.strand(entry, message);
      this.sessions.fail(entry, message, "rejected", "the connection dropped");
    }
    this.sync();
    return id !== undefined;
  }

  // ---- Send while the connection is remade (T-2087) -----------------------
  // Whether a press on Send waits for the board instead of going to the
  // relay: the board was live, its connection is being remade, and the
  // agent on the card was awake on a computer this page reaches. Never
  // while an earlier Send's outcome is unknown: the board going live would
  // send again before it had said whether those words arrived.
  holdsSend(ticket) {
    if (this.viewingHelper(ticket) && this.helperShut(ticket)) return false;
    if (this.entry?.receipt?.unresolved && this.entry.ticket === ticket?.id) return false;
    const agent = this.seatOf(ticket)?.agent;
    return !this.live && this.steady && !!agent && !["sleeping", "exited"].includes(agent.state) &&
      !this.ownerAsleep(ticket) && !this.letterOf(ticket);
  }
  holdPrompt(entry, ticket, began) {
    if (!this.seatFor(entry, ticket).agent?.promptable || entry.review || entry.receipt?.waiting || entry.answer?.waiting) return;
    if (byteCount(entry.draft) > PROMPT_MAX_BYTES) return this.refuse(entry, "Prompt must fit in 32 KiB.");
    // Shown as words on their way; they leave this page only from `sendHeld`.
    entry.held = { text: entry.draft, key: ticket.key, timer: setTimeout(() => this.unhold(entry), HOLD_MS) };
    this.held.add(entry);
    this.guardSend(entry, began);
    this.sync();
  }
  // The board is live: each held Send goes once, and only to the session it
  // was written to.
  sendHeld() {
    for (const entry of [...this.held]) {
      if (entry.board !== this.active?.pin.board) continue;
      const ticket = this.board.tickets.find((t) => t.id === entry.ticket);
      const agent = this.seatFor(entry, ticket)?.agent;
      if (!this.pinned(entry, ticket)) this.unhold(entry, "the agent on this ticket changed");
      else if (["sleeping", "exited"].includes(agent.state) || !agent.promptable) this.unhold(entry, "the agent takes no words now");
      // Its own computer may still be on its way back.
      else if (this.hostLive(ticket)) {
        const { text, edited } = this.release(entry);
        const before = entry.receipt;
        this.sendPrompt(entry, text, [], false, undefined, undefined, text);
        if (entry.receipt !== before) entry.receipt.edited ||= edited;
        else if (!entry.failed.some((m) => m.text === text)) this.sessions.retain(entry, text);
        this.sync();
      }
    }
  }
  release(entry) {
    const held = entry.held;
    clearTimeout(held.timer);
    entry.held = undefined;
    this.held.delete(entry);
    return held;
  }
  // A held Send that did not go keeps its bubble (T-2143). With nothing but
  // time against it, it queues for later as a press on Send while the
  // terminal is away does.
  unhold(entry, why) {
    const { text, key, edited } = this.release(entry);
    if (this.sessions.entries.get(entry.key) !== entry) return;
    entry.sendUntil = undefined;
    const shown = this.entry === entry && this.pinned(entry, this.board?.current);
    if (!why && shown && !edited && this.mailsPrompt(this.board.current)) return this.mailPrompt(entry);
    why ||= this.noSignal ? "there is no connection" : "your terminal did not answer";
    const message = { op: "prompt", id: ++this.unsentId, incarnation: "unsent", text, mode: entry.mode, tier: entry.tier, edited };
    this.sessions.strand(entry, message);
    // The agent that has the seat now was handed a copy to review.
    const home = this.sessions.homeOf(entry);
    if (home !== entry && home.review && home.draft === text) {
      home.draft = "";
      home.review = false;
    }
    this.sessions.fail(entry, message, "rejected", why);
    this.sync();
    if (!strandedOf(this.entry).includes(message)) {
      this.say(`${key}: Not sent: ${why}. ${KEPT_IN_CHAT}`);
      this.emit();
    }
  }

  // ---- words while the terminal is away (T-881) ---------------------------
  // Whether the composer seals its words for the relay: the terminal is out
  // of reach, it collected mail and took words for agents when last live,
  // and the ticket's agent was awake then. A parked agent wakes from a live
  // page only: a wake hours later, with nobody watching, is not asked for.
  mailsPrompt(ticket) {
    if (this.viewingHelper(ticket) && this.helperShut(ticket)) return false;
    const agent = this.seatOf(ticket)?.agent;
    // On a board on several computers, the ticket's own computer asleep is
    // away too (T-1618): its words wait for it, never another's agent.
    // A holder out of reach (T-1630) has no mailbox this page can name.
    return !this.boardReads.has(this.active?.pin.board) && !this.hostLive(ticket) && !this.holderAway(ticket) &&
      this.collects && !!this.active?.mailPrompts && !!agent &&
      !["sleeping", "exited"].includes(agent.state);
  }
  // One letter per recipient. A replacement never takes the old one's.
  letterOf(ticket) {
    const active = ticket ? this.activeAgent(ticket) : undefined;
    return ticket && this.active ? this.promptMail.of(this.active.pin.board, ticket.id, active?.session) : undefined;
  }
  // Whether the agent an entry was written to still holds its seat: that
  // session and no other, whichever agent is on screen (T-2109).
  pinned(entry, ticket) {
    const active = this.seatFor(entry, ticket)?.agent;
    return !!entry && !!ticket && !entry.review && entry.board === this.active?.pin.board &&
      entry.ticket === ticket.id && entry.session === active?.session &&
      this.sessions.entries.get(entry.key) === entry;
  }
  mailPrompt(entry) {
    const ticket = this.board?.current;
    if (!this.pinned(entry, ticket) || entry !== this.entry || Date.now() < entry.sendUntil || maskedBy(entry) || !this.mailsPrompt(ticket) || this.letterOf(ticket)) return;
    if (entry.pictures.length) {
      this.refuse(entry, this.attachmentRefusal(attachmentKind(entry.pictures), { ticket, onSend: true, mails: true }));
      return;
    }
    // Too long to wait is said before the sheet explains waiting.
    const bytes = byteCount(entry.draft);
    if (bytes > MAIL_PROMPT_MAX_BYTES) {
      this.refuse(entry, tooLongToWait(bytes - MAIL_PROMPT_MAX_BYTES));
      return;
    }
    // The first one says where the words go, and when, before they go.
    // A phone's chip has said the outage: the words wait, with Take back.
    if (!awayExplained() && (this.live || !onPhone())) {
      this.awayAsk = { ticket: ticket.id, entry, text: entry.draft };
      this.emit();
      return;
    }
    this.sealPrompt(entry, ticket);
  }
  confirmAway() {
    const ask = this.awayAsk;
    this.awayAsk = undefined;
    remember(AWAY_EXPLAINED, "1");
    const ticket = this.board?.current;
    if (ask?.entry && ask.entry === this.entry && ask.entry.draft === ask.text && this.pinned(ask.entry, ticket)) this.sealPrompt(ask.entry, ticket);
    this.sync();
  }
  closeAway() {
    this.awayAsk = undefined;
    this.emit();
  }
  sealPrompt(entry, ticket) {
    if (!entry || entry !== this.entry || ticket?.id !== entry.ticket) return;
    // The shelf can show an older holder while the saved board is loading.
    if (this.boardReads.has(this.active?.pin.board)) return;
    const text = entry.draft;
    // The card can lose its agent while the away sheet is open (T-1667).
    if (Date.now() < entry.sendUntil || maskedBy(entry) || !text.trim() || !this.seatFor(entry, ticket)?.agent || this.letterOf(ticket)) return;
    if (entry.pictures.length) {
      this.refuse(entry, this.attachmentRefusal(attachmentKind(entry.pictures), { ticket, onSend: true, mails: this.mailsPrompt(ticket) }));
      return;
    }
    const bytes = byteCount(text);
    if (bytes > MAIL_PROMPT_MAX_BYTES) {
      this.refuse(entry, tooLongToWait(bytes - MAIL_PROMPT_MAX_BYTES));
      return;
    }
    const { session, provider, ...agent } = this.seatFor(entry, ticket).agent;
    const helper = entry.helper ? helperRecipient(agent) : undefined;
    // For the computer the session runs on (T-1618); never sealed for
    // another when the one holding it is out of reach (T-1630).
    const route = this.routeOf(ticket.id, ticket);
    if (route?.unreachable) {
      this.refuse(entry, awayWords("Not sent", route));
      return;
    }
    const owner = route?.key;
    // Never another computer's session sealed to the holder's pin (T-1667).
    if (owner && this.cluster.seatedElsewhere(ticket.id, owner, session)) {
      this.refuse(entry, `Not sent: ${route.name} holds this ticket now, and this page has not seen its agent there yet.`);
      return;
    }
    // A board that may be on several computers seals a session only to the
    // one this page saw it on (T-1670), never on a remembered card's word
    // alone: a card kept whole by an older page can name one computer beside
    // another's session.
    const board = this.active.pin.board;
    const to = owner || board;
    if (this.maySpan(board) && !this.cluster.sessionOn(ticket.id, to, session)) {
      const name = route?.name || this.cluster.host(to)?.name || "your computer";
      this.refuse(entry, `Not sent: this page has not seen ${helper || "this ticket's agent"} on ${name} yet. Send it again once ${name} answers.`);
      return;
    }
    if (!this.pinned(entry, ticket) || !this.pinned(entry, this.board?.current) || !this.mailsPrompt(ticket)) return;
    let envelope, operation;
    try {
      const pin = this.sealPin(owner);
      operation = crypto.randomUUID();
      const body = { kind: "prompt", ticket: ticket.id, session, text, operation, written_at: Date.now() };
      envelope = JSON.parse(this.crypto.mail(JSON.stringify(pin), JSON.stringify(body)));
    } catch {
      this.refuse(entry, "Could not seal the message in this browser.");
      return;
    }
    // Checked as sealed, as a ticket's is: escaping can grow a text past
    // what its length promised. The cut is in the text's own bytes, scaled
    // by how much this text grew.
    const sealed = JSON.stringify(envelope).length;
    if (sealed > MAIL_BYTES) {
      this.refuse(entry, tooLongToWait(Math.ceil(((sealed - MAIL_BYTES) * bytes) / sealed)));
      return;
    }
    const item = this.promptMail.add(board, { ticket: ticket.id, key: ticket.key, session, provider, text, helper }, envelope);
    this.guardSend(entry);
    const chat = entry.chatPendingTail || entry.chat;
    Object.assign(item, { operation, entry, grant: this.active.pin.grant, hostGrant: this.pinOf(to)?.grant,
      outcomes: this.active.deliveryHosts?.[to], conversation: chat?.conversation, from: chat?.end });
    if (owner && owner !== board) item.host = owner;
    entry.draft = "";
    entry.delivery = "";
    this.persistPrompt(item);
    if (!this.deposit(item) && (this.live || !onPhone()))
      this.say(
        this.link === "nonet"
          ? "Saved in this browser. It goes out when you’re back online."
          : "Saved in this browser. It goes out when the relay answers.",
        "clock",
        undefined,
        this.aboutMail(item),
      );
    this.sync();
  }
  // The ticket is only proof that the original session still exists.
  // Never resolve the recipient through the current selection.
  letterEntry(item) {
    const ticket = this.boards.get(item.board)?.tickets.find(t => t.id === item.ticket);
    const seat = sessionAgent(ticket, item.session);
    if (!seat) return;
    const isHelper = seat !== ticket.agent;
    const entry = item.entry || this.sessions.get(item.board, ticket, item.session, { helper: isHelper });
    if (this.sessions.entries.get(entry.key) === entry) return item.entry = entry;
  }
  restoreReturned() {
    if (!this.live) return;
    for (const item of this.promptMail.forBoard(this.active.pin.board)) {
      if (item.status === "returned" && (item.reason === TAKEN_BACK ? this.giveBack(item) : this.strandLetter(item, item.reason)))
        this.persistPrompt(item);
    }
  }
  // A letter nobody took keeps its bubble in its agent's conversation, with
  // Try again (T-2143). One whose agent is not on the board stays in Sent.
  failBack(item, why, fromHost = false) {
    const kept = this.strandLetter(item, why, fromHost);
    this.persistPrompt(item);
    if (kept && this.chatOnScreen(item.board, item.ticket) && this.seatShown(item.helper ? item.session : undefined)) return;
    this.say(`Not sent: ${why}. ${kept ? KEPT_IN_CHAT : "Copy your words in Sent."}`, undefined, undefined, this.aboutMail(item, true));
  }
  strandLetter(item, why, fromHost = false) {
    item.reason = why;
    // A sealed answer can beat the first fresh board. A cached session
    // alone cannot take the only remaining copy out of Sent.
    const entry = (!fromHost || this.live) && this.letterEntry(item);
    if (!entry) {
      item.status = "returned";
      item.envelope = undefined;
      return false;
    }
    this.sessions.fail(entry, { op: "prompt", id: item.id, incarnation: "letter", text: item.text, wireText: asPrompt(item.text), mode: "queue" }, "rejected", why);
    this.promptMail.remove(item.id);
    return true;
  }
  // The letter whose words the host's queue holds for this agent.
  queuedLetter(entry, words) {
    const item = this.promptMail.of(entry.board, entry.ticket, entry.session);
    return trackingLetter(item) && item.status !== "submitted" && asPrompt(item.text) === asPrompt(words) ? item : undefined;
  }
  // Taken back at the queue, they are the box's again (T-2143).
  letterTaken(entry, words) {
    const item = this.queuedLetter(entry, words);
    if (!item) return;
    this.promptMail.remove(item.id);
    this.persistPrompt(item);
  }
  // The conversation this page holds, asked for the rows of what was sent:
  // live, or by a letter while the terminal was away.
  landWords(entry) {
    if (!entry) return;
    const letters = this.promptMail.items.filter((i) => i.board === entry.board && i.ticket === entry.ticket &&
      i.session === entry.session && landingLetter(i));
    for (const i of letters) i.wireText = asPrompt(i.text);
    const seen = letters.map((i) => i.claimed?.size);
    land(entry, letters);
    letters.forEach((i, n) => {
      if (i.landed) this.promptMail.remove(i.id);
      if (i.landed || i.claimed?.size !== seen[n]) this.persistPrompt(i);
    });
  }
  giveBack(item, reason = TAKEN_BACK) {
    item.reason = reason;
    const entry = this.letterEntry(item);
    if (entry) {
      if (entry.draft && entry.draft !== item.text && entry.returned && entry.returned.text !== item.text) {
        item.status = "returned";
        item.envelope = undefined;
        return false;
      }
      this.sessions.retain(entry, item.text);
      if (entry.draft === item.text) entry.pinnedDraft = item.text;
      this.promptMail.remove(item.id);
      return true;
    }
    item.status = "returned";
    item.envelope = undefined;
    return false;
  }
  returnWords(item) {
    const back = this.giveBack(item);
    this.persistPrompt(item);
    return back ? "Your words are back in the box." : "Copy your words in Sent.";
  }
  aboutMail(item, err = false) {
    return { ticket: item.ticket, board: item.board, session: item.helper ? item.session : undefined, err };
  }
  onPromptMail(wire, item) {
    if (this.promptMail.get(item.id) !== item || !waitingLetter(item)) return;
    if (wire.kind === "deposited") {
      this.retire(item.operation);
      this.depositing.delete(item.id);
      const before = item.status;
      this.promptMail.deposited(item);
      if (before !== item.status) {
        this.persistPrompt(item);
        if (!this.live && !onPhone()) this.say("Waits at the relay for your terminal.", "one", undefined, this.aboutMail(item));
      }
    } else if (wire.kind === "refused") {
      this.depositing.delete(item.id);
      if (wire.code === "unavailable") return;
      const why = wire.code === "capacity" ? "too much waits at the relay" : "the relay did not keep it";
      this.failBack(item, why);
    } else if (wire.kind === "withdrawn") {
      if (wire.removed) {
        this.say(`Taken back. ${this.returnWords(item)}`, undefined, undefined, this.aboutMail(item));
      } else this.say("Too late to take back: your terminal has it.", undefined, undefined, this.aboutMail(item));
    }
    this.sync();
  }
  onPromptReply(item, body) {
    if (this.promptMail.get(item.id) !== item || !waitingLetter(item)) return;
    this.retire(item.operation);
    item.envelope = undefined;
    if (body?.result === "delivery" && body.status === "queued") {
      const key = this.mailHost(item);
      const host = this.outcomeHost(key);
      const outcomes = host?.online ? host.features?.includes("delivery_outcome_v1")
        : this.active?.deliveryHosts?.[key] ?? item.outcomes;
      if (item.operation && outcomes !== false) item.status = "queued";
      else this.promptMail.remove(item.id); // Legacy hosts have only the admission receipt.
      this.persistPrompt(item);
      const replaced = replacedWords(body.replaced);
      const queued = `Queued for ${item.helper || item.provider || "the agent"}`;
      this.say(`${queued} on ${item.key}.${replaced ? ` ${replaced}` : ""}`, "two", undefined,
        { ...this.aboutMail(item), line: `${queued}.${replaced ? ` ${replaced}` : ""}` });
      this.pollLetters(Date.now());
      if (this.live) this.refresh();
    } else if (body?.result === "rejected" || body?.result === "revoked") {
      const why = body.result === "revoked" ? "this browser may no longer prompt it" : body.message || "your terminal refused it";
      this.failBack(item, why, true);
    } else this.letterOutcome(item, "unknown", Date.now());
    this.sync();
  }
  retractPrompt(id) {
    const item = this.promptMail.get(id);
    if (!item || trackingLetter(item)) return;
    if (item.status === "relay") {
      if (!this.mailbox?.send({ kind: "withdraw", board: this.mailHost(item), id }))
        this.say("Taking it back needs the relay. Try again when you’re back online.", undefined, undefined, this.aboutMail(item, true));
      this.emit();
      return;
    }
    if (item.status === "local") {
      this.giveBack(item);
      this.say("Taken back. It never left this browser.", undefined, undefined, this.aboutMail(item));
    } else {
      this.promptMail.remove(id);
      this.retire(item.operation);
    }
    this.persistPrompt(item);
    this.sync();
  }

  // ---- preferences -----------------------------------------------------------
  // "terminal", "system" or a theme's id; `emit` puts it on the page.
  setTheme(theme) {
    this.theme = theme;
    remember("mesophon-theme", theme);
    this.emit();
  }
  // A tap when an answer or a prompt lands (T-1208), where the device has
  // one to give: this browser's own choice, on until turned off.
  get canTap() {
    return typeof navigator !== "undefined" && typeof navigator.vibrate === "function";
  }
  setHaptics(on) {
    this.haptics = !!on;
    remember("mesophon-haptics", this.haptics ? "on" : "off");
    if (this.haptics) this.tap();
    this.emit();
  }
  tap() {
    if (!this.haptics || !this.canTap) return;
    try {
      navigator.vibrate(12);
    } catch {
      /* A device that refuses stays silent. */
    }
  }
  setDensity(density) {
    this.density = density === "comfortable" ? "comfortable" : "compact";
    document.documentElement.dataset.density = this.density;
    remember("mesophon-density", this.density);
    this.emit();
  }
  // The browser offered to install the page, or installed it.
  installable(prompt, installed = false) {
    this.install.prompt = prompt;
    if (installed) this.install.standalone = true;
    this.emit();
  }
  async installApp() {
    const prompt = this.install.prompt;
    if (!prompt) return;
    this.install.prompt = undefined;
    this.emit();
    try {
      await prompt.prompt();
    } catch {
      /* The browser declined to show it; nothing to undo. */
    }
  }
  async enableAlerts() {
    if (typeof Notification === "undefined") {
      this.alertStatus = "System notifications are unavailable in this browser.";
      this.emit();
      return;
    }
    const permission = await Notification.requestPermission();
    this.alertStatus = permission === "granted"
      ? "Alerts enabled while this browser stays connected."
      : "System notifications are disabled in browser settings.";
    this.emit();
  }

  // ---- Web Push notifications (T-2097) ---------------------------------------
  resetPushState() {
    ++this._pushEpoch;
    this._pushSyncQueued = null;
    this.push = {
      enabled: false,
      finishedTurns: false,
      hideDetails: false,
      subscriptionId: "",
      vapidKeyId: "",
      keyDigest: "",
      boards: {},
      pendingClears: [],
      pendingClearAll: false,
      clearBoard: "",
    };
    this.pushBusy = false;
    this.pushNotice = "";
    this.pushTestState = undefined;
    this.macPushStates.clear();
    this.macPushSyncing.clear();
    this.relayPushOk.clear();
    this.pushFails.clear();
    this.pushClearFails.clear();
    this.pushRetrying = false;
    this.allPushPeersLoaded = false;
  }
  parseSavedPush(saved) {
    if (!saved || typeof saved !== "object") {
      return {
        enabled: false,
        finishedTurns: false,
        hideDetails: false,
        subscriptionId: "",
        vapidKeyId: "",
        keyDigest: "",
        boards: {},
        pendingClears: [],
        pendingClearAll: false,
        clearBoard: "",
      };
    }
    const boards = {};
    if (saved.boards && typeof saved.boards === "object") {
      for (const [k, v] of Object.entries(saved.boards)) {
        if (v && typeof v === "object") {
          boards[k] = {
            ...v,
            ...(v.acked && typeof v.acked === "object" ? { acked: { ...v.acked } } : {}),
          };
        }
      }
    }
    return {
      enabled: saved.enabled === true,
      finishedTurns: saved.finishedTurns === true,
      hideDetails: saved.hideDetails === true,
      subscriptionId: typeof saved.subscriptionId === "string" ? saved.subscriptionId : "",
      vapidKeyId: typeof saved.vapidKeyId === "string" ? saved.vapidKeyId : "",
      keyDigest: typeof saved.keyDigest === "string" ? saved.keyDigest : "",
      boards,
      pendingClears: Array.isArray(saved.pendingClears)
        ? saved.pendingClears.filter((c) => typeof c?.group === "string" && c.group).map((c) => ({ ...c }))
        : [],
      pendingClearAll: saved.pendingClearAll === true,
      clearBoard: typeof saved.clearBoard === "string" ? saved.clearBoard : "",
    };
  }
  async restorePush() {
    if (typeof this.storage?.readPush !== "function") return this.push;
    if (this._pushWriting > 0 && this._pushLastWrite) {
      await this._pushLastWrite.catch(() => {});
    }
    const seq = this._pushWriteSeq;
    try {
      const saved = await this.storage.readPush();
      if (this._pushWriteSeq !== seq) return this.push;
      const next = this.parseSavedPush(saved);
      const changed = JSON.stringify(this.push) !== JSON.stringify(next);
      if (this.push.enabled !== next.enabled || this.push.subscriptionId !== next.subscriptionId) {
        this.relayPushOk.clear();
        this.pushFails.clear();
        if (!next.enabled) this.pushTestState = undefined;
      }
      this.push = next;
      if (changed) this.emit();
      return next;
    } catch {
      /* Continue with in-memory state when storage cannot be read. */
      return undefined;
    }
  }
  persistPush() {
    ++this._pushWriteSeq;
    if (typeof this.storage?.savePush !== "function") return Promise.resolve();
    const snapshot = structuredClone(this.push);
    ++this._pushWriting;
    const write = this.storage
      .savePush(snapshot)
      .catch(() => {})
      .finally(() => {
        --this._pushWriting;
      });
    this._pushLastWrite = write;
    return write;
  }
  // Whether an Off still waits for the relay, by what is saved and not only by
  // what this page remembers: another open page may have turned it On since.
  async pushClearWanted(waits) {
    if (!waits(this.push)) return false;
    if (typeof this.storage?.readPush !== "function") return true;
    try {
      await this._pushLastWrite;
      if (waits(this.parseSavedPush(await this.storage.readPush()))) return waits(this.push);
    } catch {
      return waits(this.push);
    }
    await this.restorePush();
    return false;
  }
  // Records that the relay took an Off, unless it was taken back meanwhile.
  async settlePushClear(waits, settle) {
    if (typeof this.storage?.changePush !== "function") {
      if (waits(this.push)) settle(this.push);
      return this.persistPush();
    }
    await this._pushLastWrite;
    const seq = ++this._pushWriteSeq;
    ++this._pushWriting;
    let next;
    const write = this.storage
      .changePush((saved) => {
        next = this.parseSavedPush(saved);
        if (!waits(next)) return undefined;
        settle(next);
        return next;
      })
      .catch(() => {
        next = undefined;
      })
      .finally(() => {
        --this._pushWriting;
      });
    this._pushLastWrite = write;
    await write;
    if (next && this._pushWriteSeq === seq && waits(this.push)) this.push = next;
  }
  get browserSupportsPush() {
    return (
      typeof Notification !== "undefined" &&
      typeof navigator !== "undefined" &&
      !!navigator.serviceWorker &&
      typeof PushManager !== "undefined"
    );
  }
  get pushSupported() {
    if (this.install.apple && !this.install.standalone) return false;
    return this.pushRelayState === "available" && this.browserSupportsPush;
  }
  get pushEnabled() {
    return !!this.push.enabled;
  }
  get pushFinishedTurns() {
    return !!this.push.finishedTurns;
  }
  get pushHideDetails() {
    return !!this.push.hideDetails;
  }
  logicalBoardPins(entry) {
    if (!entry) return [];
    const pairings = pairingsOf(this.identity?.boards || [], entry, this.peersFor);
    const members = membersOf(this.identity?.boards || [], entry, this.peersFor);
    const pins = new Set();
    for (const b of pairings) if (b?.pin?.board) pins.add(b.pin.board);
    for (const m of members) if (m?.pin?.board) pins.add(m.pin.board);
    return [...pins];
  }
  logicalBoardMembers(entry) {
    if (!entry || entry.revoked) return [];
    return membersOf(this.identity?.boards || [], entry, this.peersFor).filter((m) => {
      if (!m?.pin?.board || !m?.pin?.grant) return false;
      if (m.key === entry.pin.board && entry.hostRevoked) return false;
      const pairing = this.identity?.boards?.find((b) => b.pin.board === m.key);
      if (pairing?.revoked || pairing?.hostRevoked) return false;
      return !this.peerRevoked({ pin: m.pin, device: m.device }, entry.pin.board);
    });
  }
  ensureLogicalBoardPush(entry) {
    const pins = this.logicalBoardPins(entry);
    if (!pins.length) return undefined;
    let group = "";
    let explicitOff = false;
    for (const k of pins) {
      const rec = this.push.boards[k];
      if (!group && typeof rec?.group === "string" && /^[0-9a-f]{32}$/.test(rec.group)) group = rec.group;
      if (rec?.enabled === false) explicitOff = true;
    }
    if (!group) group = randomObjectId();
    const enabled = !explicitOff;
    let dirty = false;
    let turnedOff = false;
    for (const k of pins) {
      const prev = this.push.boards[k];
      const ownAck = enabled ? prev?.acked : undefined;
      if (prev?.group && prev.group !== group) {
        this.queueGroupClear(prev.group, k);
        for (const ok of [...this.relayPushOk]) if (ok.startsWith(`${k}:`)) this.relayPushOk.delete(ok);
        dirty = true;
      }
      if (prev?.enabled === true && !enabled) {
        this.queueGroupClear(prev.group || group, k);
        for (const ok of [...this.relayPushOk]) if (ok.startsWith(`${k}:`)) this.relayPushOk.delete(ok);
        turnedOff = true;
        dirty = true;
      }
      if (!prev || prev.group !== group || prev.enabled !== enabled || (!enabled && prev.acked)) {
        this.push.boards[k] = { group, enabled, ...(ownAck ? { acked: ownAck } : {}) };
        dirty = true;
      }
    }
    if (dirty) this.persistPush();
    return { group, enabled, pins, turnedOff };
  }
  boardHasConfiguredPush(pairings) {
    for (const b of pairings || []) {
      const k = b?.pin?.board;
      if (k && this.push.boards[k]) return true;
      for (const p of this.peersFor(b)) if (p?.pin?.board && this.push.boards[p.pin.board]) return true;
    }
    return this.push.enabled;
  }
  boardPushEnabled(boardId) {
    const entry = this.resolveBoardEntrySync(boardId) || this.identity?.boards?.find((b) => b.pin.board === boardId);
    if (!entry || entry.revoked) return false;
    const pins = this.logicalBoardPins(entry);
    if (!pins.length) return false;
    for (const k of pins) {
      if (this.push.boards[k]?.enabled === false) return false;
    }
    return true;
  }
  ackMatchesCurrent(acked) {
    return (
      !!acked &&
      !!this.push.subscriptionId &&
      acked.sub === this.push.subscriptionId &&
      acked.hide === this.push.hideDetails &&
      acked.finished === this.push.finishedTurns
    );
  }
  macPushAcknowledged(hostKey = this.active?.pin.board) {
    if (!this.push.enabled || !hostKey || !this.boardPushEnabled(hostKey)) return false;
    if (REFUSED.has(this.pushFails.get(hostKey)?.relay)) return false;
    const live = this.macPushStates.get(hostKey);
    if (live) {
      return (
        live.available === true &&
        live.status === "on" &&
        !!this.push.subscriptionId &&
        live.subscription_id === this.push.subscriptionId &&
        !!live.hide_details === this.push.hideDetails &&
        !!live.finished_turns === this.push.finishedTurns
      );
    }
    return this.ackMatchesCurrent(this.push.boards[hostKey]?.acked);
  }
  macPushAcknowledgedForTicket(ticket, fallbackBoard) {
    const host = this.keyOf(this.via(ticket?.id)) || fallbackBoard || this.active?.pin.board;
    return this.macPushAcknowledged(host);
  }
  // ---- What went wrong (T-2117) ----------------------------------------------
  // The last failure of each computer's registration: `relay` when the relay
  // did not take this phone, `computer` when the computer did not. It stays
  // until that step succeeds, so a retry never blinks it away, and only in
  // this page: a reload asks again at once, and one more save would race
  // another open page's opt-out.
  pushFailed(key, side, reason) {
    const was = this.pushFails.get(key);
    if (was?.[side] === reason) return;
    this.pushFails.set(key, { ...was, [side]: reason });
    this.emit();
  }
  pushSettled(key, side) {
    const { [side]: was, ...rest } = this.pushFails.get(key) || {};
    if (!was) return;
    if (Object.keys(rest).length) this.pushFails.set(key, rest);
    else this.pushFails.delete(key);
    this.emit();
  }
  relayPushFailed(key, reason) {
    // The next pass must ask the relay again, not trust an older ok.
    for (const ok of [...this.relayPushOk]) if (ok.startsWith(`${key}:`)) this.relayPushOk.delete(ok);
    this.pushFailed(key, "relay", reason || "failed");
  }
  pushFailureWords(key) {
    const fail = this.pushFails.get(key);
    if (fail?.relay) return RELAY_FAILED[fail.relay] || "The relay didn’t register this phone";
    if (fail?.computer) return COMPUTER_FAILED[fail.computer] || "Your computer didn’t turn on notifications";
    return "";
  }
  // The relay has not confirmed an Off: this board's, or the whole phone's.
  pushClearFailed(entry) {
    if (this.push.pendingClearAll) return this.pushClearFails.has("all");
    const groups = entry && this.logicalBoardPins(entry).map((k) => this.push.boards[k]?.group);
    return this.push.pendingClears.some((c) => this.pushClearFails.has(c.group) && (!groups || groups.includes(c.group)));
  }
  get pushNeedsRetry() {
    if (this.kept || !this.online) return false;
    if (this.pushRelayState === "unknown") return this.push.enabled;
    if (this.pushClearFailed()) return true;
    return this.push.enabled && [...this.pushFails.keys()].some((key) => this.boardPushEnabled(key));
  }
  // Try again is offered only beside a row that says what failed. A board that
  // is On stays On through a failed refresh, which the page retries by itself.
  get pushRetryOffered() {
    if (!this.pushNeedsRetry) return false;
    if (this.pushClearFailed()) return true;
    if (this.pushRelayState !== "unknown")
      return [...this.pushFails.keys()].some((key) => this.boardPushEnabled(key) && !this.macPushAcknowledged(key));
    return this.boardRows.some(
      (row) =>
        !row.revoked &&
        this.boardPushEnabled(row.pin.board) &&
        !this.logicalBoardMembers(row).some((m) => this.macPushAcknowledged(m.key)),
    );
  }
  async retryPush() {
    if (this.pushRetrying || this.pushBusy || this.kept || !this.online) return;
    this.pushRetrying = true;
    this._lastPushRetryAt = Date.now();
    this.emit();
    try {
      await this.restorePush();
      if (this.pushRelayState === "unknown") await this.probePushInfo({ activeOpen: true });
      else if (this.push.enabled) await this.syncPush({ activeOpen: true });
      else await this.replayPendingClears();
    } finally {
      this.pushRetrying = false;
      this.emit();
    }
  }
  boardPushStatusWords(entry) {
    if (!this.push.enabled || !this.boardPushEnabled(entry?.pin?.board))
      return this.pushClearFailed(entry) ? OFF_UNCONFIRMED : "Off";
    const members = this.logicalBoardMembers(entry);
    const active = this.showsBoard(entry);
    let anyAcked = false;
    let anyRenewing = false;
    let anyLive = false;
    let allLiveOldMac = active && this.live && members.length > 0;
    let failed = "";
    for (const m of members) {
      const liveConn = active
        ? m.key === this.active?.pin.board
          ? this.base
          : this.cluster.host(m.key)?.conn
        : undefined;
      if (liveConn?.online) {
        anyLive = true;
        if (liveConn.features?.includes("web_push_v1")) allLiveOldMac = false;
      } else {
        allLiveOldMac = false;
      }
      const st = this.macPushStates.get(m.key);
      if (st && (st.status === "needs_resubscribe" || st.status === "gone")) anyRenewing = true;
      if (this.macPushAcknowledged(m.key)) anyAcked = true;
      else failed ||= this.pushFailureWords(m.key);
    }
    if (anyAcked) return failed ? "On, but not for every computer" : "On";
    if (failed) return failed;
    if (anyRenewing) return "Renewing…";
    if (allLiveOldMac) return COMPUTER_FAILED.old;
    if (!members.length) return "Pair this board again to turn on notifications";
    if (this.kept || !this.online) return "Offline";
    if (this.pushRelayState === "unknown") return RELAY_FAILED.timeout;
    return anyLive ? "Turning on…" : "Waiting for your computer";
  }
  get canSendPushTest() {
    if (!this.pushSupported || !this.push.enabled || this.pushBusy || !this.active) return false;
    if (!this.boardPushEnabled(this.active.pin.board)) return false;
    if (this.pushTestState?.pending) return false;
    return this.connections.some(
      (c) =>
        c?.online &&
        c.features?.includes("web_push_v1") &&
        this.macPushAcknowledged(this.keyOf(c)),
    );
  }
  get pushTestPending() {
    return !!this.pushTestState?.pending;
  }
  get pushTestNote() {
    if (!this.push.enabled) return "";
    if (this.pushTestState?.board === this.active?.pin.board && this.pushTestState?.note)
      return this.pushTestState.note;
    if (this.active && !this.boardPushEnabled(this.active.pin.board))
      return "Turn on this board above to send a test";
    if (this.canSendPushTest || !this.active) return "";
    const words = this.boardPushStatusWords(this.active);
    if (words === "Waiting for your computer") return "Available once your computer is connected";
    return ["On", "On, but not for every computer", "Turning on…"].includes(words)
      ? "Available once notifications are on for a connected computer"
      : words;
  }
  async serviceWorkerRegistration() {
    const sw = typeof navigator !== "undefined" ? navigator.serviceWorker : undefined;
    if (!sw) return undefined;
    try {
      const existing = await sw.getRegistration?.("./");
      if (existing) return existing;
      const rootReg = await sw.getRegistration?.();
      if (rootReg) return rootReg;
      if (sw.register) return await sw.register("./sw.js");
    } catch {
      return undefined;
    }
    return undefined;
  }
  async getPushSubscription() {
    const reg = await this.serviceWorkerRegistration();
    return reg?.pushManager?.getSubscription?.().catch(() => null) ?? null;
  }
  unsubscribeBrowserPush() {
    return this.getPushSubscription()
      .then((sub) => sub?.unsubscribe?.())
      .catch(() => {});
  }
  closeNotifications(filterBoards = undefined) {
    return this.serviceWorkerRegistration()
      .then((reg) => reg?.getNotifications?.())
      .then((list) => {
        if (!Array.isArray(list)) return;
        for (const n of list) {
          if (!filterBoards) {
            n?.close?.();
            continue;
          }
          const nav = n?.data?.navigate || n?.navigate || "";
          try {
            const hash = new URL(nav, location.origin).hash.slice(1);
            const b = new URLSearchParams(hash).get("board");
            if (!b || filterBoards.has(b)) n?.close?.();
          } catch {
            /* Ignore malformed notification URLs. */
          }
        }
      })
      .catch(() => {});
  }
  allBoardPeersKnown() {
    if (this.allPushPeersLoaded) return true;
    return (this.identity?.boards || []).every(
      (b) => b.revoked || this.peersKnown(b.pin?.board) || this.peerLists.has(b.pin?.board),
    );
  }
  // Whether a notification's link is the test this page sent. A computer
  // before T-2117 names the board alone; earlier tests are closed first.
  isPushTest(nav, test = this.pushTestState) {
    try {
      const link = new URLSearchParams(new URL(nav, location.origin).hash.slice(1));
      if (!test || link.has("ticket") || !test.pins.has(link.get("board"))) return false;
      return !link.has("test") || link.get("test") === test.operation;
    } catch {
      return false;
    }
  }
  // This phone showed a notification: `sw.js` says so, and `pollPushTick`
  // looks for itself where the phone shows a push without asking `sw.js`.
  pushShown(nav) {
    const test = this.pushTestState;
    if (!test || test.shown || !this.isPushTest(nav)) return;
    test.shown = true;
    test.pending = false;
    test.note = "This phone showed the test notification.";
    this.emit();
  }
  async findShownPushTest() {
    try {
      const reg = await this.serviceWorkerRegistration();
      for (const n of (await reg?.getNotifications?.()) || []) this.pushShown(n?.data?.navigate || n?.navigate || "");
    } catch {
      /* The service worker's own word may still come. */
    }
  }
  async closePushTests(pins) {
    try {
      const reg = await this.serviceWorkerRegistration();
      for (const n of (await reg?.getNotifications?.()) || []) {
        const link = new URLSearchParams(new URL(n?.data?.navigate || n?.navigate || "", location.origin).hash.slice(1));
        if (!link.has("ticket") && pins.has(link.get("board"))) n.close();
      }
    } catch {
      /* A test left over is only clutter. */
    }
  }
  clearSettledNotifications() {
    if (!this.live || !this.board || !this.pageVisible()) return;
    const activePins = new Set(this.logicalBoardPins(this.active));
    const peersReady = this.allBoardPeersKnown();
    const knownPins = new Set();
    for (const b of this.identity?.boards || []) {
      if (!b.revoked) for (const k of this.logicalBoardPins(b)) knownPins.add(k);
    }
    const rawCurrent = this.ticketOnScreen();
    const current = rawCurrent && !this.awaitingPendingSession(rawCurrent.id) ? rawCurrent : null;
    const visibleId = current?.id || null;
    const visibleSession = current ? this.visibleSession() : null;
    const viewingHelper = current ? this.viewingHelper(current) : false;
    if (visibleId) {
      clearAlerts({ ticket: visibleId, session: visibleSession, primary: !viewingHelper });
    }
    pruneAlerts(this.board.tickets);
    for (const card of this.board.tickets) {
      if (!primaryNeedsYou(card)) {
        clearAlerts({ ticket: card.id, session: card.agent?.session, primary: true, onlyNeeds: true });
      }
      if (!card.agent || card.agent.state === "working") {
        clearAlerts({ ticket: card.id, session: card.agent?.session, primary: true, onlyCompleted: true });
      }
      for (const h of card.helpers || []) {
        if (!sessionNeedsYou(card, h.session)) {
          clearAlerts({ ticket: card.id, session: h.session, primary: false, onlyNeeds: true });
        }
        if (h.state === "working") {
          clearAlerts({ ticket: card.id, session: h.session, primary: false, onlyCompleted: true });
        }
      }
    }
    const anyNeeds = this.board.tickets.some(needsYou);
    const visibleCard = visibleId ? this.board.tickets.find((t) => t.id === visibleId) : undefined;
    const otherSessionOnVisibleNeeds =
      !!visibleCard &&
      ((viewingHelper ? primaryNeedsYou(visibleCard) : false) ||
        (visibleCard.helpers || []).some((h) => h.session !== visibleSession && sessionNeedsYou(visibleCard, h.session)));
    const elsewhereNeeds =
      this.board.tickets.some((t) => t.id !== visibleId && needsYou(t)) ||
      (visibleId ? otherSessionOnVisibleNeeds : false);
    this.serviceWorkerRegistration()
      .then((reg) => reg?.getNotifications?.())
      .then((list) => {
        if (!Array.isArray(list) || !list.length) return;
        for (const n of list) {
          const nav = n?.data?.navigate || n?.navigate || "";
          let boardId = null, ticketId = null, sessionId = null;
          try {
            const params = new URLSearchParams(new URL(nav, location.origin).hash.slice(1));
            boardId = params.get("board");
            ticketId = params.get("ticket");
            sessionId = params.get("session");
          } catch {
            continue;
          }
          if (!boardId) {
            n?.close?.();
            continue;
          }
          if (!knownPins.has(boardId)) {
            if (peersReady) n?.close?.();
            continue;
          }
          if (!activePins.has(boardId)) continue;
          // Only a test names a board and no ticket. It is pressed with that
          // board open, so closing it here hid every one (T-2117).
          if (!ticketId) continue;
          const body = typeof n?.body === "string" ? n.body : "";
          const card = this.board.tickets.find((t) => t.id === ticketId);
          const multiAgentNeed = /\band \d+ more need you$/.test(body);
          const multiAgentDone = /\band \d+ more finished a turn$/.test(body);
          const ticketLevelPush =
            !sessionId &&
            (/\bHand raised:/.test(body) || /(^| · )(Snooze ended|Your crown needs you)$/.test(body));
          if (/\btickets need you$/.test(body) || body === "Your board needs you") {
            if (!anyNeeds || (!!visibleId && !elsewhereNeeds)) n?.close?.();
            continue;
          }
          if (ticketId === visibleId) {
            const matchesVisible = sessionId ? sessionId === visibleSession : ticketLevelPush || !viewingHelper;
            const otherStillNeeds =
              multiAgentNeed &&
              !!card &&
              ((viewingHelper && primaryNeedsYou(card)) ||
                (card.helpers || []).some((h) => h.session !== visibleSession && sessionNeedsYou(card, h.session)));
            if (matchesVisible && !otherStillNeeds && !multiAgentDone) {
              n?.close?.();
              continue;
            }
          }
          // The board's name, and a helper's, may come before it.
          if (/(^| · )Turn finished$/.test(body) || body === "A turn finished" || /\bfinished a turn$/.test(body)) {
            if (!card) {
              n?.close?.();
              continue;
            }
            if (/\btickets finished a turn$/.test(body) || multiAgentDone) {
              const all = [card.agent, ...(card.helpers || [])].filter(Boolean);
              if (all.length && all.every((a) => a.state === "working")) n?.close?.();
            } else if (sessionId) {
              const seat = sessionAgent(card, sessionId);
              if (!seat || seat.state === "working") n?.close?.();
            } else if (card.agent?.state === "working") {
              n?.close?.();
            }
            continue;
          }
          if (!card || !needsYou(card)) {
            n?.close?.();
            continue;
          }
          if (!multiAgentNeed) {
            if (sessionId) {
              if (!sessionNeedsYou(card, sessionId)) n?.close?.();
            } else if (ticketLevelPush) {
              if (/\bHand raised:/.test(body) && handCount(card) === 0) n?.close?.();
              else if (/(^| · )Your crown needs you$/.test(body) && !card.crown_wake_notice) n?.close?.();
            } else if (!primaryNeedsYou(card)) {
              n?.close?.();
            }
          }
        }
      })
      .catch(() => {});
  }
  // Always read no-store GET /push-info first (T-2097). Never trust PushState
  // or request push permission when /push-info is missing/disabled/unsupported.
  probePushInfo({ activeOpen = false, skipSync = false } = {}) {
    if (this.kept) return Promise.resolve();
    if (typeof fetch !== "function") {
      this.pushRelayState = "unsupported";
      this.pushInfo = undefined;
      return Promise.resolve();
    }
    const ask = new AbortController();
    this.pushInfoAsk?.abort();
    this.pushInfoAsk = ask;
    const timer = setTimeout(() => ask.abort(), 10000);
    return fetch("./push-info", { cache: "no-store", signal: ask.signal })
      .then(async (res) => {
        await this.pushLoaded;
        if (this.pushInfoAsk !== ask) return;
        if (!res.ok) {
          if (res.status >= 500) {
            if (this.pushRelayState === "probing") this.pushRelayState = "unknown";
          } else {
            this.pushRelayState = "unsupported";
            this.pushInfo = undefined;
            this.pushControl?.stop();
          }
          this.emit();
          return;
        }
        const raw = await res.json().catch(() => null);
        if (this.pushInfoAsk !== ask) return;
        const parsed = parsePushInfo(raw);
        this.pushRelayState = parsed.state;
        this.pushInfo = parsed.state === "available" ? parsed : undefined;
        if (parsed.state === "unsupported") this.pushControl?.stop();
        this.emit();
        if (!skipSync) {
          if (parsed.state === "clear_only") await this.replayPendingClears();
          else if (parsed.state === "available") await this.syncPush({ activeOpen });
        }
      })
      .catch(() => {
        if (this.pushInfoAsk !== ask) return;
        if (this.pushRelayState === "probing") {
          this.pushRelayState = "unknown";
          this.emit();
        }
      })
      .finally(() => {
        clearTimeout(timer);
        if (this.pushInfoAsk === ask) this.pushInfoAsk = undefined;
      });
  }
  queueGroupClear(group, board) {
    if (!group) return;
    if (!this.push.pendingClears.some((c) => c.group === group))
      this.push.pendingClears.push({ group, board: board || this.active?.pin.board || "0".repeat(32) });
  }
  async cleanupBoardPushOnExit(entry, pairings, sendLiveDisable) {
    ++this._pushEpoch;
    const pins = new Set();
    for (const b of pairings) {
      if (b?.pin?.board) pins.add(b.pin.board);
      for (const p of this.peersFor(b)) if (p?.pin?.board) pins.add(p.pin.board);
    }
    if (sendLiveDisable) this.sendDisableToLiveMacs();
    await this.pushLoaded;
    await this.restorePush();
    let group = "";
    for (const k of pins) {
      if (!group && this.push.boards[k]?.group) group = this.push.boards[k].group;
    }
    if (group) {
      for (const [k, rec] of Object.entries(this.push.boards)) {
        if (rec?.group === group) pins.add(k);
      }
    }
    for (const k of pins) {
      delete this.push.boards[k];
      this.macPushStates.delete(k);
      this.pushFails.delete(k);
      const bg = this.pushBgConns.get(k);
      if (bg) {
        this.pushBgConns.delete(k);
        this.rejectAsks(bg);
        bg.stop();
      }
      for (const ok of [...this.relayPushOk]) if (ok.startsWith(`${k}:`)) this.relayPushOk.delete(ok);
    }
    this.closeNotifications(pins);
    if (group) {
      this.queueGroupClear(group, entry?.pin?.board);
      await this.persistPush();
      await this.replayPendingClears();
    } else {
      await this.persistPush();
    }
  }
  async gracefulDisableLiveMacs() {
    const conns = (this.cluster?.lead ? this.connections : [this.base].filter(Boolean)).filter(
      (c) => c?.online && c.features?.includes("web_push_v1"),
    );
    if (!conns.length) return;
    await Promise.race([
      Promise.all(
        conns.map((c) =>
          this.macPushMutate(this.keyOf(c), c, (status) => {
            if (status.status === "off" && !status.subscription_id) return null;
            return {
              body: { op: "push_disable", expected_revision: status.revision },
              operation: crypto.randomUUID(),
            };
          }),
        ),
      ),
      new Promise((resolve) => setTimeout(resolve, 1200)),
    ]).catch(() => {});
  }
  sendDisableToLiveMacs() {
    for (const c of this.cluster?.lead ? this.connections : [this.base].filter(Boolean)) {
      if (!c?.online || !c.features?.includes("web_push_v1")) continue;
      const rev = c._pushStatus?.revision ?? this.macPushStates.get(this.keyOf(c))?.revision ?? 0;
      c.request({ op: "push_disable", expected_revision: rev }, undefined, crypto.randomUUID());
    }
  }
  stopPushBgConns() {
    for (const conn of this.pushBgConns.values()) {
      this.rejectAsks(conn);
      conn.stop();
    }
    this.pushBgConns.clear();
  }
  defaultPushBoardId() {
    return (
      this.active?.pin.board ||
      this.identity?.boards?.find((b) => !b.revoked)?.pin.board ||
      this.identity?.boards?.[0]?.pin.board ||
      this.push.clearBoard ||
      "0".repeat(32)
    );
  }
  async replayPendingClears() {
    await this.pushLoaded;
    if (this.kept || !this.online || !this.identity?.credential || !this.pushControl) return;
    if (this.pushRelayState !== "available" && this.pushRelayState !== "clear_only") return;
    const failed = (what, reason) => {
      this.pushClearFails.set(what, reason || "failed");
      this.emit();
    };
    if (this.push.pendingClearAll) {
      const board = this.defaultPushBoardId();
      try {
        const waits = (push) => push.pendingClearAll;
        // Asked again for every revision the relay gives: `mutate` retries.
        const { result, skipped } = await this.pushControl.mutate(board, async () =>
          (await this.pushClearWanted(waits)) ? { kind: "push_clear_all" } : undefined,
        );
        if (skipped) this.pushClearFails.delete("all");
        else if (result?.outcome === "ok") {
          this.pushClearFails.clear();
          await this.settlePushClear(waits, (push) => {
            push.pendingClearAll = false;
            push.pendingClears = [];
            if (push.enabled) return;
            push.subscriptionId = "";
            push.vapidKeyId = "";
            push.keyDigest = "";
          });
          this.emit();
        } else failed("all", result?.outcome);
      } catch (error) {
        failed("all", error?.outcome);
        return;
      }
    }
    for (const item of [...this.push.pendingClears]) {
      const board = item.board || this.defaultPushBoardId();
      try {
        const waits = (push) => push.pendingClears.some((c) => c.group === item.group);
        const { result, skipped } = await this.pushControl.mutate(board, async () =>
          (await this.pushClearWanted(waits)) ? { kind: "push_clear", group: item.group } : undefined,
        );
        if (skipped) this.pushClearFails.delete(item.group);
        else if (result?.outcome === "ok") {
          this.pushClearFails.delete(item.group);
          await this.settlePushClear(waits, (push) => {
            push.pendingClears = push.pendingClears.filter((c) => c.group !== item.group);
          });
          this.emit();
        } else failed(item.group, result?.outcome);
      } catch (error) {
        // Nothing after this one was asked, so none of them is confirmed.
        for (const c of this.push.pendingClears) failed(c.group, error?.outcome);
        return;
      }
    }
  }
  async loadStoredPeersForPush() {
    if (typeof this.storage?.readPeers !== "function") {
      this.allPushPeersLoaded = true;
      return;
    }
    for (const b of this.identity?.boards || []) {
      const id = b.pin?.board;
      if (!id || b.revoked || this.peersKnown(id) || this.peerLists.has(id)) continue;
      try {
        const saved = await Promise.race([
          this.storage.readPeers(id),
          new Promise((resolve) => setTimeout(resolve, 1500)),
        ]);
        if (Array.isArray(saved?.peers) && !this.peerLists.has(id)) {
          for (const rev of Array.isArray(saved.revoked) ? saved.revoked : [])
            if (typeof rev === "string") this.revokedOf(id).add(rev);
          this.peerLists.set(
            id,
            saved.peers.filter((p) => !this.peerRevoked(p, id)),
          );
        }
      } catch {
        /* Ignore unreadable stored peer records. */
      }
    }
    this.allPushPeersLoaded = true;
  }
  async ensureActiveSubscription({ forceReplace = false, brokenSubId = "", userInitiated = false } = {}) {
    if (this.pushRelayState !== "available" || !this.pushInfo || !this.browserSupportsPush)
      return undefined;
    if (typeof Notification === "undefined" || Notification.permission !== "granted")
      return undefined;
    if (!userInitiated) {
      const fresh = await this.restorePush();
      if (!fresh || fresh.enabled !== true) return undefined;
    }
    if (forceReplace && brokenSubId && this.push.subscriptionId && this.push.subscriptionId !== brokenSubId) {
      forceReplace = false;
    }
    const reg = await this.serviceWorkerRegistration();
    if (!reg?.pushManager) return undefined;
    let sub = await reg.pushManager.getSubscription().catch(() => null);
    let keys = sub ? extractSubscriptionKeys(sub) : undefined;
    const vapidChanged = !!this.push.vapidKeyId && this.push.vapidKeyId !== this.pushInfo.vapidKeyId;
    if (forceReplace || vapidChanged || (sub && !keys)) {
      if (sub) await sub.unsubscribe().catch(() => {});
      sub = null;
      keys = undefined;
    }
    let replaced = false;
    if (!sub) {
      if (!userInitiated) {
        const fresh = await this.restorePush();
        if (!fresh || fresh.enabled !== true) return undefined;
      }
      sub = await reg.pushManager.subscribe({
        userVisibleOnly: true,
        applicationServerKey: this.pushInfo.applicationServerKey,
      });
      keys = extractSubscriptionKeys(sub);
      if (!keys) throw new Error("invalid subscription keys");
      replaced = true;
    }
    const digest = await subscriptionDigest(keys.p256dh, keys.auth);
    if (!userInitiated) {
      const fresh = await this.restorePush();
      if (!fresh || fresh.enabled !== true) {
        if (replaced) await sub.unsubscribe().catch(() => {});
        return undefined;
      }
    }
    if (
      replaced ||
      !this.push.subscriptionId ||
      !/^[0-9a-f]{32}$/.test(this.push.subscriptionId) ||
      (this.push.keyDigest && this.push.keyDigest !== digest)
    ) {
      this.push.subscriptionId = randomObjectId();
      this.relayPushOk.clear();
      for (const rec of Object.values(this.push.boards)) if (rec) delete rec.acked;
    }
    this.push.vapidKeyId = this.pushInfo.vapidKeyId;
    this.push.keyDigest = digest;
    await this.persistPush();
    return {
      subscriptionId: this.push.subscriptionId,
      vapidKeyId: this.pushInfo.vapidKeyId,
      ...keys,
    };
  }
  async setNotifyPhone(on) {
    await this.pushLoaded;
    await this.restorePush();
    if (this.pushBusy) return;
    this.pushNotice = "";
    ++this._pushEpoch;
    if (!on) {
      this._pushSyncQueued = null;
      this.pushBusy = true;
      this.push.enabled = false;
      this.push.clearBoard = this.defaultPushBoardId();
      this.push.pendingClearAll = true;
      this.push.pendingClears = [];
      for (const rec of Object.values(this.push.boards)) if (rec) delete rec.acked;
      this.relayPushOk.clear();
      this.pushFails.clear();
      this.pushClearFails.clear();
      this.pushTestState = undefined;
      await this.persistPush();
      this.emit();
      try {
        await Promise.all([
          this.disableAllMacs(),
          this.replayPendingClears(),
          this.unsubscribeBrowserPush(),
          this.closeNotifications(),
        ]);
      } finally {
        this.pushBusy = false;
        this.emit();
      }
      return;
    }
    if (!this.pushSupported || !this.pushInfo) {
      this.pushNotice = "Not available on this relay";
      this.emit();
      return;
    }
    this.pushBusy = true;
    this.emit();
    try {
      let perm = Notification.permission;
      if (perm === "default") perm = await Notification.requestPermission();
      if (perm !== "granted") {
        this.pushNotice =
          perm === "denied"
            ? "Blocked in browser or phone settings"
            : "Notification permission wasn’t granted";
        return;
      }
      this.push.pendingClearAll = false;
      this.pushFails.clear();
      this.pushClearFails.delete("all");
      const material = await this.ensureActiveSubscription({
        forceReplace: !this.push.subscriptionId,
        userInitiated: true,
      });
      if (!material) {
        this.pushNotice = "Could not create a push subscription in this browser";
        return;
      }
      this.push.enabled = true;
      this.push.pendingClearAll = false;
      ++this._pushEpoch;
      for (const row of this.boardRows) if (!row.revoked) this.ensureLogicalBoardPush(row);
      await this.persistPush();
      this.emit();
      await this.syncPush({ activeOpen: true });
    } catch {
      this.pushNotice = "Could not turn on phone notifications. Try again.";
    } finally {
      this.pushBusy = false;
      this.emit();
    }
  }
  async setBoardPush(boardId, on) {
    await this.pushLoaded;
    await this.restorePush();
    const row = this.resolveBoardEntrySync(boardId) || this.identity?.boards?.find((b) => b.pin.board === boardId);
    if (!row || row.revoked) return;
    const info = this.ensureLogicalBoardPush(row);
    if (!info) return;
    ++this._pushEpoch;
    this.pushClearFails.delete(info.group);
    for (const k of info.pins) {
      this.pushFails.delete(k);
      this.push.boards[k] = {
        group: info.group,
        enabled: !!on,
        ...(on && this.push.boards[k]?.acked ? { acked: this.push.boards[k].acked } : {}),
      };
    }
    if (on) {
      this.push.pendingClears = this.push.pendingClears.filter((c) => c.group !== info.group);
      await this.persistPush();
      this.emit();
      await this.syncPush({ activeOpen: true });
      return;
    }
    if (this.pushTestState?.board === row.pin.board) this.pushTestState = undefined;
    for (const k of info.pins) {
      for (const ok of [...this.relayPushOk]) if (ok.startsWith(`${k}:`)) this.relayPushOk.delete(ok);
    }
    this.queueGroupClear(info.group, row.pin.board);
    await this.persistPush();
    this.closeNotifications(new Set(info.pins));
    this.emit();
    await Promise.all([this.disableBoardMacs(row), this.replayPendingClears()]);
    this.emit();
  }
  async setPushFinishedTurns(on) {
    await this.pushLoaded;
    await this.restorePush();
    const next = !!on;
    if (this.push.finishedTurns === next) return;
    ++this._pushEpoch;
    this.push.finishedTurns = next;
    this.pushTestState = undefined;
    await this.persistPush();
    this.emit();
    if (this.push.enabled) await this.syncPush({ activeOpen: true });
  }
  async setPushHideDetails(on) {
    await this.pushLoaded;
    await this.restorePush();
    const next = !!on;
    if (this.push.hideDetails === next) return;
    ++this._pushEpoch;
    this.push.hideDetails = next;
    this.pushTestState = undefined;
    await this.persistPush();
    this.emit();
    if (this.push.enabled) await this.syncPush({ activeOpen: true });
  }
  requestMacPush(conn, body, operation) {
    return new Promise((resolve) => {
      if (!conn?.online || !conn.features?.includes("web_push_v1")) return resolve(undefined);
      let settled = false;
      let timer;
      const item = {
        conn,
        reject: () => finish(undefined),
      };
      const finish = (value) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        this.askings.delete(item);
        resolve(value);
      };
      this.askings.add(item);
      timer = setTimeout(() => finish(undefined), 12000);
      const id = conn.request(body, (reply) => finish(reply), operation);
      if (id === undefined) finish(undefined);
    });
  }
  async readMacPushStatus(key, conn) {
    if (!conn?.online || !conn.features?.includes("web_push_v1")) return undefined;
    const reply = await this.requestMacPush(conn, { op: "push_status" });
    if (reply?.result === "push_status") {
      conn._pushStatus = reply;
      this.macPushStates.set(key, reply);
      this.observePushTestOutcome(key, reply);
      return reply;
    }
    return undefined;
  }
  async macPushMutate(key, conn, buildOp) {
    for (let attempt = 0; attempt < 3; attempt++) {
      const status = await this.readMacPushStatus(key, conn);
      if (!status) return undefined;
      const spec = buildOp(status);
      if (!spec) return status;
      const reply = await this.requestMacPush(conn, spec.body, spec.operation);
      if (!reply) return undefined;
      if (reply.result === "push_status") {
        conn._pushStatus = reply;
        this.macPushStates.set(key, reply);
        this.observePushTestOutcome(key, reply);
        return reply;
      }
      if (reply.result === "rejected" && reply.message === "stale") {
        conn._pushStatus = undefined;
        continue;
      }
      return reply;
    }
    return undefined;
  }
  async onHostPushConnected(key, conn) {
    if (this.kept || !conn?.online || !conn.features?.includes("web_push_v1")) return;
    await this.pushLoaded;
    await this.restorePush();
    if (this.kept || !conn?.online || !conn.features?.includes("web_push_v1")) return;
    if (this.push.enabled && this.boardPushEnabled(key)) {
      if (this.pushRelayState === "available") this.syncPush({ activeOpen: false });
      else if (this.pushRelayState === "unknown" && !this.pushInfoAsk) this.probePushInfo({ activeOpen: false });
    } else {
      await this.syncMacPushDisableIfNeeded(key, conn);
    }
  }
  async syncMacPushDisableIfNeeded(key, conn) {
    if (!conn?.online || !conn.features?.includes("web_push_v1")) return;
    await this.pushLoaded;
    await this.restorePush();
    if (!conn?.online || !conn.features?.includes("web_push_v1")) return;
    if (this.push.enabled && this.boardPushEnabled(key)) return;
    await this.macPushMutate(key, conn, (status) => {
      if (status.status === "off" && !status.subscription_id) return null;
      return {
        body: { op: "push_disable", expected_revision: status.revision },
        operation: crypto.randomUUID(),
      };
    });
    if (this.push.boards[key]?.acked) {
      delete this.push.boards[key].acked;
      await this.persistPush();
    }
    this.emit();
  }
  async disableBoardMacs(row) {
    const members = this.logicalBoardMembers(row);
    const active = this.showsBoard(row);
    await Promise.all(
      members.map((m) => {
        if (active) {
          const conn = m.key === this.active?.pin.board ? this.base : this.cluster.host(m.key)?.conn;
          return this.syncMacPushDisableIfNeeded(m.key, conn);
        }
        return this.runOneShotMacSync(m, row.title, "disable");
      }),
    );
  }
  async disableAllMacs() {
    const rows = this.boardRows.filter((r) => !r.revoked);
    await Promise.all(rows.map((r) => this.disableBoardMacs(r)));
  }
  runOneShotMacSync(member, title, mode, material) {
    if (this.kept || !this.online || !member?.pin?.board || !this.identity?.credential)
      return Promise.resolve();
    const key = member.pin.board;
    const prev = this.pushBgConns.get(key);
    if (prev) {
      this.pushBgConns.delete(key);
      this.rejectAsks(prev);
      prev.stop();
    }
    return new Promise((resolve) => {
      let settled = false;
      const done = () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        if (this.pushBgConns.get(key) === conn) this.pushBgConns.delete(key);
        this.rejectAsks(conn);
        conn.stop();
        resolve();
      };
      const conn = new Connection({
        Browser: this.Browser,
        identity: this.identity,
        save: () => this.save(),
        onState: (state) => {
          if (state === "revoked") {
            const entry = this.identity?.boards?.find((b) => b.pin.board === key);
            if (entry && !entry.revoked) {
              entry.revoked = true;
              this.persist();
              const group = pairingsOf(this.identity.boards, entry, this.peersFor);
              if (group.every((b) => b.revoked)) this.cleanupBoardPushOnExit(entry, group, false);
            }
            done();
          } else if (state === "reconnecting" || state === "unpaired") {
            done();
          }
        },
        onReady: async () => {
          try {
            if (!conn.features?.includes("web_push_v1")) {
              if (mode === "configure") this.pushFailed(key, "computer", "old");
              return done();
            }
            if (mode === "disable") {
              await this.syncMacPushDisableIfNeeded(key, conn);
            } else if (material) {
              await this.configureMacConnection(key, conn, material, {
                allowResubscribe: false,
                epoch: this._pushEpoch,
              });
            }
          } finally {
            done();
          }
        },
        onReply: (reply, original) => {
          if (typeof original?.context === "function") original.context(reply);
        },
        onLost: () => {
          if (settled || !conn.line) return;
          done();
        },
      });
      const timer = setTimeout(done, 8000);
      this.pushBgConns.set(key, conn);
      conn.connect({ pin: member.pin, title: title || "Paired board" });
    });
  }
  async configureMacConnection(key, conn, material, { allowResubscribe = true, epoch = this._pushEpoch } = {}) {
    if (!conn?.online || !conn.features?.includes("web_push_v1")) return "offline";
    if (this._pushEpoch !== epoch || !this.push.enabled || !this.boardPushEnabled(key)) return "aborted";
    const wantHide = this.push.hideDetails;
    const wantFinished = this.push.finishedTurns;
    const run = (async () => {
      const reply = await this.macPushMutate(key, conn, (status) => {
        if (this._pushEpoch !== epoch || !this.push.enabled || !this.boardPushEnabled(key)) return null;
        if (
          status.subscription_id === material.subscriptionId &&
          (status.status === "needs_resubscribe" || status.status === "gone")
        ) {
          return null;
        }
        if (!status.available) return null;
        return {
          body: {
            op: "push_configure",
            expected_revision: status.revision,
            subscription_id: material.subscriptionId,
            p256dh: material.p256dh,
            auth: material.auth,
            hide_details: wantHide,
            finished_turns: wantFinished,
          },
          operation: crypto.randomUUID(),
        };
      });
      if (this._pushEpoch !== epoch) return "offline";
      if (!reply) {
        // Gone with its connection is only away. Still connected, it was silent.
        if (conn.online) this.pushFailed(key, "computer", "timeout");
        return "offline";
      }
      if (
        reply.result === "push_status" &&
        reply.subscription_id === material.subscriptionId &&
        (reply.status === "needs_resubscribe" || reply.status === "gone")
      ) {
        if (allowResubscribe) return "resubscribe";
        this.pushFailed(key, "computer", "expired");
        return "waiting";
      }
      if (
        reply.result === "rejected" &&
        reply.message === "replacement requires a new subscription id"
      ) {
        if (allowResubscribe) return "resubscribe";
        this.pushFailed(key, "computer", "expired");
        return "waiting";
      }
      if (
        reply.result === "push_status" &&
        reply.available === true &&
        reply.status === "on" &&
        reply.subscription_id === material.subscriptionId
      ) {
        const fresh = await this.restorePush();
        if (fresh?.enabled === true && this.boardPushEnabled(key) && this.push.boards[key]) {
          this.push.boards[key].acked = {
            sub: reply.subscription_id,
            hide: !!reply.hide_details,
            finished: !!reply.finished_turns,
          };
          await this.persistPush();
        }
        this.pushSettled(key, "computer");
        this.emit();
        return "on";
      }
      this.pushFailed(
        key,
        "computer",
        reply.result === "rejected" ? reply.message : reply.available === false ? "push unavailable" : "failed",
      );
      return "waiting";
    })().finally(() => {
      if (this.macPushSyncing.get(key) === run) this.macPushSyncing.delete(key);
    });
    this.macPushSyncing.set(key, run);
    return run;
  }
  async registerBoardMemberAtRelay(member, group, material, { forceRefresh = false } = {}) {
    const key = member.pin.board;
    const stamp = `${key}:${member.pin.grant}:${group}:${material.subscriptionId}:${material.vapidKeyId}`;
    if (!forceRefresh && this.relayPushOk.has(stamp)) return "ok";
    const { state, result, skipped } = await this.pushControl.mutate(key, (pushState) => {
      if (
        pushState.subscription_id === material.subscriptionId &&
        (pushState.status === "needs_resubscribe" || pushState.status === "gone")
      ) {
        return null;
      }
      return {
        kind: "push_set",
        board: member.pin.board,
        grant: member.pin.grant,
        endpoint: material.endpoint,
        vapid_key_id: material.vapidKeyId,
        subscription_id: material.subscriptionId,
        group,
      };
    });
    if (
      skipped ||
      result?.outcome === "needs_resubscribe" ||
      result?.outcome === "gone" ||
      (state &&
        state.subscription_id === material.subscriptionId &&
        (state.status === "needs_resubscribe" || state.status === "gone"))
    ) {
      return "resubscribe";
    }
    if (result?.outcome === "ok") {
      this.relayPushOk.add(stamp);
      return "ok";
    }
    return result?.outcome || "failed";
  }
  // Register with the relay (PushSet) FIRST, then configure each Mac over its
  // sealed connection. Serialized so concurrent switch toggles never race or
  // resurrect an opt-out, and active opens repeat PushSet to refresh the relay registration.
  syncPush({ activeOpen = false, _resubscribed = false } = {}) {
    if (this.kept || !this.online || this.pushRelayState !== "available") return Promise.resolve();
    if (this._pushSyncActive) {
      this._pushSyncQueued = {
        activeOpen: !!(this._pushSyncQueued?.activeOpen || activeOpen),
        _resubscribed: !!(this._pushSyncQueued?._resubscribed && _resubscribed),
      };
      return this._pushSync || Promise.resolve();
    }
    this._pushSyncActive = true;
    const currentSync = (async () => {
      try {
        let next = { activeOpen, _resubscribed };
        while (next) {
          try {
            await this._runSyncPushPass(next);
          } catch {
            this.pushNotice = "Could not update phone notifications. Try again.";
            this.emit();
          }
          next = this._pushSyncQueued;
          this._pushSyncQueued = null;
        }
      } finally {
        this._pushSyncActive = false;
        if (this._pushSync === currentSync) this._pushSync = null;
      }
    })();
    this._pushSync = currentSync;
    return currentSync;
  }
  async _runSyncPushPass({ activeOpen = false, _resubscribed = false } = {}) {
    await this.pushLoaded;
    await this.restorePush();
    if (this.kept || !this.online || this.pushRelayState !== "available") return;
    const epoch = this._pushEpoch;
    const aborted = () => this._pushEpoch !== epoch || this.kept || !this.online;

    await this.replayPendingClears();
    if (aborted()) return;
    if (!this.push.enabled) {
      for (const c of this.connections) {
        if (c?.online) await this.syncMacPushDisableIfNeeded(this.keyOf(c), c);
      }
      return;
    }
    if (typeof Notification === "undefined" || Notification.permission !== "granted") {
      // Exit 6: permission revoked externally in OS/browser settings.
      ++this._pushEpoch;
      this.push.enabled = false;
      this.push.clearBoard = this.defaultPushBoardId();
      this.push.pendingClearAll = true;
      for (const rec of Object.values(this.push.boards)) if (rec) delete rec.acked;
      this.relayPushOk.clear();
      this.pushNotice =
        typeof Notification !== "undefined" && Notification.permission === "denied"
          ? "Blocked in browser or phone settings"
          : "";
      await this.persistPush();
      this.emit();
      await Promise.all([this.disableAllMacs(), this.replayPendingClears()]);
      return;
    }
    await this.loadStoredPeersForPush();
    if (aborted() || !this.push.enabled) return;
    let material;
    try {
      material = await this.ensureActiveSubscription();
    } catch {
      this.pushNotice = "Tap Notify this phone again to renew notifications";
      this.emit();
      return;
    }
    if (aborted() || !this.push.enabled) return;
    if (!material) {
      this.pushNotice = "Could not create a push subscription in this browser";
      this.emit();
      return;
    }
    this.pushNotice = "";

    const rows = this.boardRows.filter((r) => !r.revoked);
    const turnedOffBoards = new Set();
    for (const row of rows) {
      const pre = this.ensureLogicalBoardPush(row);
      if (pre?.turnedOff) turnedOffBoards.add(row.pin.board);
    }
    if (this.push.pendingClears.length) {
      await this.replayPendingClears();
      if (aborted() || !this.push.enabled) return;
    }

    let needsResubscribe = false;
    for (const row of rows) {
      if (aborted() || !this.push.enabled) return;
      const info = this.ensureLogicalBoardPush(row);
      if (!info) continue;
      const active = this.showsBoard(row);
      if (!info.enabled) {
        if (active) {
          for (const c of this.connections) {
            if (c?.online) await this.syncMacPushDisableIfNeeded(this.keyOf(c), c);
          }
        } else if (turnedOffBoards.has(row.pin.board)) {
          await this.disableBoardMacs(row);
        }
        continue;
      }
      const members = this.logicalBoardMembers(row);
      for (const m of members) {
        if (aborted() || !this.push.enabled || !this.boardPushEnabled(m.key)) break;
        if (this.identity?.credential && this.pushControl) {
          try {
            const relayOut = await this.registerBoardMemberAtRelay(m, info.group, material, {
              forceRefresh: activeOpen,
            });
            if (aborted() || !this.push.enabled || !this.boardPushEnabled(m.key)) break;
            if (relayOut === "resubscribe") {
              if (_resubscribed) this.relayPushFailed(m.key, "expired");
              needsResubscribe = true;
              break;
            }
            if (relayOut !== "ok") {
              this.relayPushFailed(m.key, relayOut);
              continue;
            }
            this.pushSettled(m.key, "relay");
          } catch (error) {
            if (aborted() || !this.push.enabled || !this.boardPushEnabled(m.key)) break;
            this.relayPushFailed(m.key, error?.outcome);
            continue;
          }
        } else {
          continue;
        }
        if (active) {
          const conn = m.key === this.active?.pin.board ? this.base : this.cluster.host(m.key)?.conn;
          if (conn?.online && conn.features?.includes("web_push_v1")) {
            const macOut = await this.configureMacConnection(m.key, conn, material, {
              allowResubscribe: !_resubscribed,
              epoch,
            });
            if (aborted()) return;
            if (macOut === "resubscribe") {
              needsResubscribe = true;
              break;
            }
          }
        } else if (!this.ackMatchesCurrent(this.push.boards[m.key]?.acked)) {
          await this.runOneShotMacSync(m, row.title, "configure", material);
          if (aborted()) return;
        }
      }
      if (needsResubscribe) break;
    }

    if (needsResubscribe && !_resubscribed && !aborted() && this.push.enabled) {
      const brokenSubId = material.subscriptionId;
      try {
        await this.probePushInfo({ activeOpen: false, skipSync: true });
        if (aborted() || !this.push.enabled || this.pushRelayState !== "available") return;
        await this.ensureActiveSubscription({ forceReplace: true, brokenSubId });
        if (aborted() || !this.push.enabled) return;
        await this._runSyncPushPass({ activeOpen: true, _resubscribed: true });
      } catch {
        this.pushNotice = "Subscription expired — toggle Notify this phone to reconnect";
        this.emit();
      }
    }
    this.emit();
  }
  testOutcomeMessage(outcome) {
    return {
      queued: "Sending test…",
      accepted: "The push service took it. Waiting for this phone to show it…",
      needs_resubscribe: "Push key changed — renewing subscription…",
      gone: "Subscription expired — renewing subscription…",
      denied: "Not sent: relay access refreshing. Try again.",
      rate_limited: "Not sent yet: rate limited. Try again shortly.",
      busy: "Not sent yet: busy. Try again shortly.",
      lapsed: "Not sent: your computer’s relay access has lapsed.",
      unavailable: "Not sent: push service unavailable right now.",
      signing_error: "Not sent: push service unavailable right now.",
      rejected: "Not sent: the push service rejected the test.",
      invalid: "Not sent: the push service rejected the test.",
    }[outcome] || "Not sent: the push service did not accept the test.";
  }
  observePushTestOutcome(hostKey, status) {
    const test = this.pushTestState;
    if (!test || test.host !== hostKey) return;
    const last = status?.last_test;
    if (!last || last.operation !== test.operation) return;
    if (last.outcome === "queued" || test.shown || test.accepted) return;
    test.pending = false;
    if (last.outcome === "accepted") {
      test.accepted = true;
      test.startedAt = Date.now();
      this.findShownPushTest();
    }
    test.note = this.testOutcomeMessage(last.outcome);
    if (last.outcome === "needs_resubscribe" || last.outcome === "gone") {
      const brokenSubId = this.push.subscriptionId;
      this.probePushInfo({ activeOpen: false, skipSync: true })
        .then(() => this.ensureActiveSubscription({ forceReplace: true, brokenSubId }))
        .then(() => this.syncPush({ activeOpen: true, _resubscribed: true }))
        .catch(() => {});
    } else if (last.outcome === "denied") {
      this.relayPushOk.clear();
      this.syncPush({ activeOpen: true });
    }
    this.emit();
  }
  async sendPushTest() {
    if (!this.canSendPushTest || !this.active) return;
    const conn = this.connections.find(
      (c) =>
        c?.online &&
        c.features?.includes("web_push_v1") &&
        this.macPushAcknowledged(this.keyOf(c)),
    );
    if (!conn) return;
    const host = this.keyOf(conn);
    const board = this.active.pin.board;
    const operation = crypto.randomUUID();
    this.pushTestState = {
      board,
      host,
      operation,
      pins: new Set(this.logicalBoardPins(this.active)),
      pending: true,
      note: "Sending test…",
      startedAt: Date.now(),
    };
    this.emit();
    await this.closePushTests(this.pushTestState.pins);
    if (this.pushTestState?.operation !== operation) return;
    const reply = await this.macPushMutate(host, conn, (status) => ({
      body: { op: "push_test", expected_revision: status.revision },
      operation,
    }));
    if (this.pushTestState?.operation !== operation) return;
    if (reply?.result === "delivery" && reply.status === "queued") {
      this.emit();
      // Poll promptly so a fast local/relay acceptance shows without waiting a full tick.
      setTimeout(() => {
        if (this.pushTestState?.operation === operation && this.pushTestState.pending)
          this.readMacPushStatus(host, conn);
      }, 250);
      return;
    }
    this.pushTestState.pending = false;
    this.pushTestState.note =
      reply?.result === "rejected" && reply.message
        ? `Not sent: ${reply.message}`
        : "Not sent: your computer did not take the test.";
    this.emit();
  }
  pollPushTick() {
    if (this.kept || document.hidden || !this.online) return;
    if (this.pushRelayState === "unknown" && !this.pushInfoAsk && Date.now() - this._lastPushRetryAt >= 10000) {
      this._lastPushRetryAt = Date.now();
      this.probePushInfo({ activeOpen: false });
      return;
    }
    if (!this.push.enabled) {
      if (this.pushClearFailed() && !this.pushBusy && Date.now() - this._lastPushRetryAt >= 60000) {
        this._lastPushRetryAt = Date.now();
        this.replayPendingClears();
      }
      return;
    }
    const test = this.pushTestState;
    if (test?.pending) {
      if (Date.now() - (test.startedAt || 0) >= 60000) {
        test.pending = false;
        test.note = "No delivery report from your computer yet.";
        this.emit();
      } else {
        const conn =
          test.host === this.active?.pin.board ? this.base : this.cluster.host(test.host)?.conn;
        if (conn?.online) this.readMacPushStatus(test.host, conn);
      }
    }
    if (test?.accepted && !test.shown) {
      this.findShownPushTest();
      const late = "The push service took it, but this phone has not shown it. Check that notifications are allowed for this app.";
      if (Date.now() - test.startedAt >= 30000 && test.note !== late) {
        test.note = late;
        this.emit();
      }
    }
    if (
      !this._pushSyncActive &&
      Date.now() - this._lastPushRetryAt >= 10000 &&
      this.active &&
      this.boardPushEnabled(this.active.pin.board) &&
      this.pushRelayState === "available"
    ) {
      for (const c of this.connections) {
        if (!c?.online || !c.features?.includes("web_push_v1")) continue;
        const key = this.keyOf(c);
        if (!this.macPushAcknowledged(key)) {
          this._lastPushRetryAt = Date.now();
          this.syncPush({ activeOpen: false });
          break;
        }
      }
    }
    // A failure elsewhere, another board's or an Off the relay has not
    // confirmed, is tried again too, less often: each pass can dial the
    // computers of every board that is not on.
    if (
      !this._pushSyncActive &&
      this.pushRelayState === "available" &&
      this.pushNeedsRetry &&
      Date.now() - this._lastPushRetryAt >= 60000
    ) {
      this._lastPushRetryAt = Date.now();
      this.syncPush({ activeOpen: false });
    }
  }

  // ---- lifecycle -------------------------------------------------------------
  // The build this page runs (T-1866): the core commit the relay's
  // `/version` names as the page opens (`boot`), or for a page the worker's
  // kept copy opened, the one read when that copy was the relay's. A boot
  // ask that fails leaves it unknown: a later answer may be a newer
  // release's, so it never names this page's. A page held open in the
  // background, an installed app or a tab on a phone, is never opened
  // again, so it runs a release's old modules for as long as it lives. Each
  // time it comes back to the screen it asks again, and a newer build is
  // offered in Settings. The page never loads it by itself (the person's
  // decision): only a press on that row does.
  readBuild(boot) {
    if (typeof fetch !== "function") return Promise.resolve();
    // A return's ask replaces one still out from before (a phone asleep
    // mid-ask holds a dead one), and none waits longer than 10 s.
    const ask = new AbortController();
    if (!boot) {
      this.buildAsk?.abort();
      this.buildAsk = ask;
    }
    const timer = setTimeout(() => ask.abort(), 10000);
    return fetch("./version", { cache: "no-store", signal: ask.signal })
      .then((r) => (r.ok ? r.json() : undefined))
      .then((stamp) => (boot || this.buildAsk === ask) && this.tookBuild(stamp, boot))
      .catch(() => {})
      .finally(() => {
        clearTimeout(timer);
        if (this.buildAsk === ask) this.buildAsk = undefined;
      });
  }
  tookBuild(stamp, boot) {
    const core = stamp?.core;
    if (typeof core?.sha !== "string" || !/^[0-9a-f]{7,64}$/.test(core.sha)) return;
    const build = { sha: core.sha, version: typeof core.version === "string" ? core.version : "", dirty: core.dirty === true };
    if (!this.build) {
      // Only the opening's answer names a page the network served.
      if (!boot || this.kept) return;
      this.build = build;
      try {
        localStorage.setItem(BUILD_KEPT, JSON.stringify(build));
      } catch {}
      this.emit();
      return;
    }
    const newer = build.sha !== this.build.sha ? build : undefined;
    if (newer?.sha === this.buildWaiting?.sha) return;
    this.buildWaiting = newer;
    this.emit();
  }
  // The build a kept page was copied from, as this browser last read it.
  keptBuild() {
    try {
      const build = JSON.parse(localStorage.getItem(BUILD_KEPT) || "null");
      if (typeof build?.sha === "string") this.build = { ...build, kept: true };
    } catch {}
  }
  // The computer's own mesimon from here (T-1994): the board's `U`
  // ("restart") or its update offer ("install"), from a row under About.
  // The first press asks, the second sends, as forgetting a board does.
  armRestart(kind) {
    this.restartArmed = kind;
    this.restartSaid = undefined;
    this.emit();
  }
  // What became of a restart: in its own row while Settings is open, whose
  // sheet covers a phone's toast; a toast once it is closed.
  sayRestart(text, tick) {
    if (this.settingsOpen) this.restartSaid = text;
    else this.say(text, tick);
  }
  restartHost(kind) {
    const host = this.board?.hostUpdate;
    this.restartArmed = undefined;
    this.restartSaid = undefined;
    if (!host || !this.live || this.restartAsked) return this.emit();
    const install = kind === "install" && host.release;
    const body = { op: "restart", ...(install ? { install: host.release } : {}) };
    const asked = (this.restartAsked = { from: host.build, taken: false });
    const sent = this.write(this.connection, body, (reply) => {
      if (this.restartAsked !== asked) return;
      if (reply.result === "rejected") {
        this.restartAsked = undefined;
        this.sayRestart(`Not restarted: ${reply.message}`);
      } else if (reply.result === "delivery") asked.taken = true;
      this.emit();
    }, {});
    if (sent === undefined) {
      this.restartAsked = undefined;
      this.sayRestart(this.noSignal ? "Not sent: there is no connection." : "Not sent: your terminal is out of reach.");
    }
    // A press its terminal never answered: the row stops waiting, and says
    // only that, since a lost answer may hide a restart that happened.
    else
      setTimeout(() => {
        if (this.restartAsked !== asked || asked.taken) return;
        this.restartAsked = undefined;
        this.sayRestart("No answer from your terminal yet");
        this.emit();
      }, RESTART_ANSWER_MS);
    this.emit();
  }
  // What became of the restart this page asked for, said once: a refusal
  // in the board's words, or the build the next daemon runs. Once the old
  // one took the press, a live board with nothing under way and nothing
  // refused is the next one's.
  noticeRestart() {
    const asked = this.restartAsked;
    const host = this.board?.hostUpdate;
    if (!asked || !host) return;
    // A refusal counts once the press was taken: one still on screen from
    // before it is the last restart's.
    if (host.failed && asked.taken) {
      this.restartAsked = undefined;
      this.sayRestart(`Not restarted: ${host.failed}`);
    } else if (!host.stage && (asked.taken || host.build !== asked.from)) {
      this.restartAsked = undefined;
      this.sayRestart(`Your terminal runs ${host.build}`, "two");
    }
  }
  // The newer build, loaded on the person's press in Settings.
  loadNewer() {
    if (this.buildWaiting) {
      this.buildAsk?.abort();
      this.pushInfoAsk?.abort();
      this.reload();
    }
  }
  reload() {
    location.reload();
  }
  async checkPairings() {
    if (!this.storage?.checkPairings) return;
    const loads = [...this.promptsLoaded];
    const identity = await this.storage.checkPairings().catch(() => undefined);
    if (!identity) return;
    for (const [board, load] of loads) {
      if (this.promptsLoaded.get(board) !== load) continue;
      if (!identity.boards.some(b => !b.revoked && b.pin.board === board && b.pin.grant === load.grant)) {
        this.clearPrompts(board);
        if (this.active?.pin.board === board) {
          this.stopMail();
          this.cluster.stop(this.base);
          this.base.stop();
          this.board = this.active = undefined;
          this.pendingMode = undefined;
          this.scrollToSent = false;
          this.showPairing();
        }
      }
    }
    this.emit();
  }
  visibility() {
    if (document.hidden) {
      this.clearPreview();
      this.away = { at: Date.now(), calm: this.live || Date.now() < this.calmUntil };
    }
    this.foreground();
    if (document.hidden) return;
    this.checkPairings();
    this.readBuild();
    this.probePushInfo({ activeOpen: true });
    const away = this.away;
    this.away = undefined;
    this.recheck(!!away && Date.now() - away.at >= LONG_AWAY_MS, away?.calm);
  }
  // The page is back on screen, or back online: what it held may be old and
  // its sockets dead, so nothing acts until the board has answered (T-2087).
  // The board's sockets are asked, and dialled anew beside the old ones,
  // before the mailbox's, which waits for the board. A page away `long`
  // does not wait to see whether the old ones answer.
  recheck(long, calm = false) {
    if (!this.connection) return;
    if (this.live || calm) this.keepCalm();
    this.gap ||= this.live;
    this.live = false;
    // A retry loop already says what it is doing (T-639).
    if (this.phase !== "reconnecting") {
      this.phase = "checking";
      this.status = this.linkStatus = "Checking the connection…";
    }
    this.sync();
    for (const c of this.connections) c.wake(long);
    this.mailbox?.doubt();
    this.refresh();
    this.preview();
  }
  tick() {
    if (!this.connection) return;
    for (const c of this.connections) c.tick();
    this.mailbox?.tick?.();
    this.foreground();
    this.pollPushTick();
    if (!document.hidden && this.connection.online) {
      this.refresh();
      this.preview();
      this.receipts();
      this.loadNotes();
    }
  }
  setOnline(online) {
    this.online = online;
    if (online && !this.kept) {
      this.recheck(true);
      this.probePushInfo({ activeOpen: true });
    }
    this.emit();
  }
  // A page from the kept copy asks the network (past the service worker)
  // whether the relay's page can be had, and becomes it when it can: never
  // while a ticket is being written, whose words live only in this page.
  watchForRelay() {
    const probe = async () => {
      if (this.composer.open || this.noteDraft) return;
      try {
        const response = await fetch("./manifest.webmanifest", { cache: "no-store" });
        if (response.ok && !this.composer.open && !this.noteDraft) location.reload();
      } catch {
        /* Still out of reach. */
      }
    };
    setInterval(probe, PROBE_MS);
    addEventListener("online", probe);
  }
  boot(storage, identity, link = new URLSearchParams(location.hash.slice(1))) {
    this.storage = storage;
    this.identity = identity;
    // Keys for sealing tickets and opening receipts, and the mailbox socket.
    this.crypto = new this.Browser(identity.seed);
    this.pushControl = new PushControl({ crypto: this.crypto, identity });
    this.pushLoaded = Promise.resolve();
    this.mailbox = new Mailbox({
      crypto: this.crypto,
      identity,
      onReady: () => {
        this.clearMailRequests();
        this.mailReady();
      },
      onFrame: (wire) => this.onMail(wire),
      onDown: () => {
        this.clearMailRequests();
        this.emit();
      },
    });
    this.connection = new Connection({
      Browser: this.Browser,
      identity,
      save: () => this.save(),
      onState: (state, message) => this.onBaseState(state, message),
      onReply: (reply, original, id) => this.onReply(reply, original, id),
      onLost: () => this.onBaseLost(),
      onDropped: (dropped) => this.onDropped(dropped),
      onSwapped: () => this.onSwapped(this.active?.pin.board),
      onReady: (chosen) => this.onReady(chosen),
    });
    this.pairReady = true;
    if (this.kept) {
      this.status = this.linkStatus = "Opened without the relay: the board as this browser remembers it. It reconnects by itself.";
      this.watchForRelay();
    }
    // A pairing link with no code in it boots as the page would without it.
    if (link.has("pair") && linkCode(link.get("pair"))) {
      const remembered = identity.boards.find((b) => b.pin.board === identity.lastBoard && !b.revoked);
      if (remembered) this.returnBoard = remembered;
      this.pushLoaded = this.restorePush();
      this.pairFromLink(link.get("pair"));
      return this.pushLoaded;
    }
    const linkBoard = link.get("board");
    const linkTicket = link.get("ticket");
    const linkSession = link.get("session") || undefined;
    if (link.has("pair") || link.has("board") || link.has("ticket") || link.has("session"))
      history.replaceState(history.state, "", location.pathname + location.search);
    const finishBoot = (linked) => {
      if (linked && linkTicket) {
        linked.selected = linkTicket;
        this.pendingLink = {
          board: linked.pin.board,
          ticket: linkTicket,
          session: linkSession,
          detail: true,
          awaitLive: true,
          refreshAfterInflight: false,
        };
      }
      const remembered =
        linked || identity.boards.find((b) => b.pin.board === identity.lastBoard) || identity.boards[0];
      if (remembered) {
        this.openBoard(remembered);
        this.pushLoaded = this.restorePush();
        if (linked && linkTicket) {
          this.detail(true);
          this.sync();
        }
      } else {
        this.screen = "pair";
        this.status = "";
        this.focus = "code";
        this.pushLoaded = this.restorePush();
        if (!this.kept) this.probePushInfo({ activeOpen: false });
        this.emit();
      }
    };
    const linked = linkBoard && identity.boards.find((b) => b.pin.board === linkBoard && !b.revoked);
    if (!linked && linkBoard && typeof storage?.readPeers === "function") {
      return this.findStoredPeerBoard(linkBoard).then((found) => {
        finishBoot(found);
        return this.pushLoaded;
      });
    }
    finishBoot(linked);
    return this.pushLoaded;
  }
}
