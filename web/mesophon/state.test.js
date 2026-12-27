import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { Sessions, answerBusy, answerWords, ghostOf, ghostsOf, receiptTick, reasonText, isLost, strandedOf } from "./sessions.js";
import { afterWords, harnessName, modeHelp, queueWords, sendRefused, shellLine, waitingWords, waitsOnYou } from "./queue.js";
import { BoardState, RECENT_MS, omittedWords, refusedBoardWords, stoppedUnasked, withTicketDetail } from "./board.js";
import { THEMES, barColours, paintBar, wornTheme } from "./themes.js";
import { crownTouch, exitWords, stoppedWhen, worktreeWords } from "./lists.js";
import { crownSentence } from "./detail.js";
import { actsOn, answerable, cardAnswers, dialogForm, formAnswers, measured, pickedOption, requestFields } from "./dialogs.js";
import { arrivalPlan, land, foldWords, LINE_MS, MAX_STEPS, splitThoughts, nowWords, lastSentence, turnRows, turnWords, liveWords, LIVE_MAX_BYTES, groupRows, mergePage, stepParts, tailAsk, withActs, withAnswers, withHand, withLines, wordsKey, ANSWER_AFTER_MS } from "./transcript.js";
import { animOf } from "./shin.js";
import { Peeks, shelfItem } from "./shelf.js";
import { Store } from "./store.js";
import { Connection } from "./connection.js";
import { Mailbox, PushControl } from "./mailbox.js";
import { chatGeometry, chatScrollStep, enterSends, FADE_PX, keyboardUp, pressAllowed, sameSeat, TAP_WAIT_MS, viewportVars } from "./viewport.js";
import { BACK_BEZEL, BACK_ZONE, TRACK_FAR, mixTrackMark, swipeBack, swipeTrack } from "./swipe.js";
const ticket = (id, session) => ({
  id,
  key: id,
  title: `Ticket ${id}`,
  column: "TODO",
  agent: session ? { session, state: "working", provider: "claude" } : null,
});
test("drafts are isolated across tickets, sessions and boards; replacements require review", () => {
  const sessions = new Sessions();
  const first = sessions.get("board-a", ticket("one", "session-a"));
  first.draft = "only for one";
  assert.equal(sessions.get("board-a", ticket("two", "session-b")).draft, "");
  assert.equal(sessions.get("board-b", ticket("one", "session-a")).draft, "");
  const replaced = sessions.get("board-a", ticket("one", "session-c"));
  assert.equal(replaced.draft, "only for one");
  assert.equal(replaced.review, true);
  assert.equal(sessions.get("board-a", ticket("one", "session-a")), first);
});
test("delivery acknowledgement clears only the submitted draft, not newer edits", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board", ticket("one", "session"));
  entry.draft = "sent";
  sessions.sent(entry, 42, "incarnation");
  sessions.reply(entry, { result: "delivery", status: "awaiting_delivery" });
  assert.equal(entry.draft, "sent");
  assert.equal(entry.receipt.waiting, true);
  entry.draft = "next draft";
  sessions.reply(entry, { result: "delivery", status: "submitted" });
  assert.equal(entry.draft, "next draft");
  assert.equal(entry.receipt.waiting, false);
});

class FrameBrowser {
  pair(code) {
    if (code === "short") throw new Error("invalid");
    return code;
  }
  connect(pin) { return pin; }
  accept() { return JSON.stringify({ reply: { result: "ready" } }); }
  open(data) {
    if (JSON.parse(data).bad) throw new Error("packet failed its check");
    return data;
  }
  free() {}
}

function mockSockets(t) {
  const sockets = [];
  t.mock.method(globalThis, "WebSocket", function () {
    // A real close event can arrive long after close() was requested.
    const socket = {
      sent: [],
      readyState: 1,
      send(data) { this.sent.push(data); },
      close() { this.closed = true; },
      message(wire) { this.onmessage({ data: JSON.stringify(wire) }); },
    };
    sockets.push(socket);
    return socket;
  });
  const previous = Object.getOwnPropertyDescriptor(globalThis, "location");
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, "location", previous);
    else delete globalThis.location;
  });
  Object.defineProperty(globalThis, "location", { configurable: true, value: { origin: "https://example.test", hash: "" } });
  t.mock.timers.enable({ apis: ["setTimeout", "Date"] });
  return sockets;
}

const invite = "7K2M-QX4P-0B9D-RT6W-HN3C-5VJE-8FGA-1YSZ";

async function pairingStore(t) {
  const sockets = mockSockets(t);
  globalThis.document = { hidden: false, documentElement: { dataset: {} } };
  globalThis.matchMedia = () => ({ matches: false });
  globalThis.history = { replaceState() {} };
  t.after(() => {
    delete globalThis.document;
    delete globalThis.matchMedia;
    delete globalThis.history;
  });
  class PairBrowser extends FrameBrowser { packet(body) { return body; } }
  const store = new Store(PairBrowser);
  t.mock.method(store, "emit", () => {});
  // Keep peer discovery pending so returning to a hostRevoked board
  // cannot finish by declaring the entire board revoked.
  await store.boot({ save: async () => {}, readPeers: () => new Promise(() => {}) }, { seed: "s", boards: [] });
  store.editPairCode(invite);
  return { store, sockets };
}

test("pairing rejects a short code locally on attempt zero but retries a dropped valid request", async t => {
  const { store, sockets } = await pairingStore(t);
  store.editPairCode("short");
  store.pair();
  assert.equal(sockets.length, 0);
  assert.match(store.status, /read this code.*\n.*QR code/);
  assert.equal(store.pairReady, true);
  t.mock.timers.tick(3000);
  assert.equal(sockets.length, 0);

  store.editPairCode(invite);
  store.pair();
  assert.equal(sockets.length, 1);
  assert.deepEqual(sockets[0].sent, []);
  sockets[0].onclose();
  t.mock.timers.tick(999);
  assert.equal(sockets.length, 1);
  t.mock.timers.tick(1);
  assert.equal(sockets.length, 2);
  sockets[1].message({ kind: "authenticated" });
  await store.base.processing;
  assert.deepEqual(sockets[1].sent, [invite]);
});

test("pairing ignores duplicate submits until failure, then accepts another attempt", async t => {
  const { store, sockets } = await pairingStore(t);
  store.pair();
  store.pair();
  assert.equal(sockets.length, 1);
  assert(!sockets[0].closed);
  for (let i = 0; i < 4; i++) {
    sockets[i].onclose();
    t.mock.timers.tick(1000);
  }
  assert.equal(store.pairReady, true);
  assert.equal(store.phase, "unpaired");
  assert.match(store.status, /couldn’t connect/);
  assert.match(store.status, /Waiting.*linked computers finish syncing/);
  assert.match(store.status, /internet connection/);
  assert.doesNotMatch(store.status, /expired/);
  store.pair();
  assert.equal(sockets.length, 5);
  // The socket can send its prepared request only once, too.
  sockets[4].message({ kind: "authenticated" });
  sockets[4].message({ kind: "authenticated" });
  await store.base.processing;
  assert.deepEqual(sockets[4].sent, [invite]);
});

for (const hostRevoked of [false, true]) {
  test(`pairing can start again after Back to a ${hostRevoked ? "hostRevoked" : "temporarily away"} board`, async t => {
    const { store } = await pairingStore(t);
    const board = { pin: { board: "home" }, hostRevoked };
    store.identity.boards.push(board);
    store.openBoard(board);
    store.showPairing();
    store.pair();
    const old = store.base.socket;
    store.returnToBoard();
    assert(old.closed);
    assert.equal(store.screen, "shell");
    assert.equal(store.active, board);
    if (!hostRevoked) store.base.socket.onclose();
    store.showPairing();
    assert.equal(store.pairReady, true);
    store.pair();
    assert(store.base.socket && store.base.socket !== old);
    // A live board still opens when it answers.
    board.hostRevoked = false;
    store.returnToBoard();
    store.base.socket.message({ kind: "authenticated" });
    store.base.socket.message({ kind: "welcome", welcome: board.pin });
    await store.base.processing;
    assert.equal(store.screen, "shell");
    assert.equal(store.active, board);
    assert.equal(store.base.online, true);
    assert(!store.base.socket.closed);
  });
}

for (const retry of [false, true]) {
  test(`pairing link replaces a pending ${retry ? "retry" : "socket"} and waits for Connect`, async t => {
    const { store, sockets } = await pairingStore(t);
    store.editPairCode("0000-0000-0000-0000-0000-0000-0000-0000");
    store.pair();
    if (retry) sockets[0].onclose();
    else sockets[0].message({ kind: "authenticated" });
    store.pairFromLink(invite);
    await store.base.processing;
    t.mock.timers.tick(1000);
    assert.equal(sockets.length, 1);
    assert(sockets[0].closed);
    assert.deepEqual(sockets[0].sent, []);
    assert.equal(store.pairReady, true);
    assert.equal(store.screen, "pair");
    assert.equal(store.pairCode, invite);
    assert.match(store.status, /Code filled in/);
    store.pair();
    sockets[1].message({ kind: "authenticated" });
    await store.base.processing;
    assert.deepEqual(sockets[1].sent, [invite]);
  });
}

test("pairing offline clears its alert on edit and can submit online", async t => {
  const { store, sockets } = await pairingStore(t);
  store.kept = true;
  store.pair();
  assert.equal(sockets.length, 0);
  assert.match(store.status, /connection\.\nTry again/);
  store.editPairCode("7K2M");
  assert.equal(store.status, "");
  store.kept = false;
  store.editPairCode(invite);
  store.pair();
  assert.equal(sockets.length, 1);
});

test("pairing distinguishes an unreadable code, a refused request, a lost reply and a welcome", async t => {
  const sockets = mockSockets(t);
  const states = [], identity = { boards: [] };
  const conn = new Connection({
    Browser: FrameBrowser, identity, onLost() {}, save() {}, onReady() {},
    onState: (state, message) => states.push({ state, message }),
  });
  t.after(() => conn.stop());
  await conn.connect(undefined, "short");
  assert.equal(sockets.length, 0);
  assert.equal(states.at(-1).state, "unpaired");
  assert.match(states.at(-1).message, /read this code.*\n.*QR code/);
  assert.deepEqual(identity.boards, []);
  for (const outcome of ["unavailable", "lost", "welcome"]) {
    await conn.connect(undefined, invite);
    for (let attempt = 0; attempt < 4; attempt++) {
      const socket = conn.socket;
      socket.message({ kind: "authenticated" });
      await conn.processing;
      assert.deepEqual(socket.sent, [invite]);
      assert.match(states.at(-1).message, /Waiting for your board/);
      if (outcome === "welcome") {
        socket.message({ kind: "welcome", welcome: { board: "board-a" } });
        await conn.processing;
        assert.equal(states.at(-1).state, "loading");
        assert.equal(identity.boards.length, 1);
        return;
      }
      if (outcome === "unavailable") {
        socket.message({ kind: "error", code: "unavailable" });
        await conn.processing;
      }
      socket.onclose();
      t.mock.timers.tick(1000);
    }
    if (outcome === "unavailable") {
      assert.match(states.at(-1).message, /may have expired or been used.*\n.*Set up your phone.*\n.*Waiting/);
    } else assert.doesNotMatch(states.at(-1).message, /expired/);
    assert.equal(states.at(-1).state, "unpaired");
    assert.deepEqual(identity.boards, []);
  }
});

test("a throwing reply reconnects with the same pairing and retires the failed socket", async t => {
  const sockets = mockSockets(t);
  const states = [], replies = [];
  const entry = { pin: { board: "A" } };
  const conn = new Connection({
    Browser: FrameBrowser,
    identity: { boards: [entry] },
    onState: state => states.push(state),
    onLost() {}, onReady() {},
    onReply(reply) {
      replies.push(reply.result);
      if (reply.broken) throw new Error("render failed");
    },
  });
  await conn.connect(entry);
  const welcome = { kind: "welcome", welcome: {} };
  const board = { kind: "packet", reply: { result: "board" } };
  const revoked = { kind: "packet", reply: { result: "revoked" } };
  const first = sockets[0];
  first.message(welcome);
  first.message({ kind: "packet", reply: { result: "board", broken: true } });
  // Already queued when the handler throws. It cannot speak for a new socket.
  first.message(revoked);
  await conn.processing;
  assert.equal(states.at(-1), "reconnecting");
  assert(first.closed);
  assert(!conn.online);
  t.mock.timers.tick(0);
  assert.equal(sockets.length, 2);
  first.onclose();
  sockets[1].message({ kind: "authenticated" });
  await conn.processing;
  assert.deepEqual(sockets[1].sent, [JSON.stringify(entry.pin)]);
  sockets[1].message(welcome);
  sockets[1].message({ ...revoked, bad: true });
  await conn.processing;
  assert.equal(states.at(-1), "reconnecting");
  assert.deepEqual(replies, ["board"]);
  t.mock.timers.tick(999);
  assert.equal(sockets.length, 2, "a welcome alone cannot start a tight retry loop");
  t.mock.timers.tick(1);
  sockets[2].onclose();
  t.mock.timers.tick(1999);
  assert.equal(sockets.length, 3);
  t.mock.timers.tick(1);
  sockets[3].message(welcome);
  sockets[3].message(board);
  await conn.processing;
  t.mock.timers.tick(5000);
  sockets[3].onclose();
  t.mock.timers.tick(0);
  assert.equal(sockets.length, 5, "a recovered board resets the delay");
  sockets[4].message(welcome);
  sockets[4].message(revoked);
  await conn.processing;
  assert.equal(states.at(-1), "revoked");
  t.mock.timers.tick(60000);
  assert.equal(sockets.length, 5, "an authenticated revocation stops retries");
});

for (const channel of ["board", "mailbox"]) {
  test(`${channel} backs off through short sessions and retries immediately after five stable seconds`, async t => {
    const sockets = mockSockets(t);
    const options = { identity: { credential: "known" }, onReady() {}, onDown() {},
      Browser: FrameBrowser, onLost() {}, onReply() {}, onState() {} };
    const conn = channel === "board" ? new Connection(options) : new Mailbox(options);
    if (channel === "board") await conn.connect({ pin: { board: "A" } });
    else conn.want(true);
    for (let i = 0; i <= 20; i++) {
      const ws = sockets[i];
      ws.message({ kind: "authenticated" });
      if (channel === "board") {
        ws.message({ kind: "welcome", welcome: {} });
        ws.message({ kind: "packet", reply: { result: "board" } });
        await conn.processing;
      }
      const stable = i === 20;
      if (stable) t.mock.timers.tick(5000);
      else {
        if (channel === "board") ws.message({ kind: "packet", bad: true });
        else ws.onmessage({ data: "truncated" });
        await conn.processing;
      }
      ws.onclose();
      const delay = stable ? 0 : Math.min(i, 5) * 1000;
      if (delay) {
        t.mock.timers.tick(delay - 1);
        assert.equal(sockets.length, i + 1, "short sessions keep the backoff");
      }
      t.mock.timers.tick(delay ? 1 : 0);
      assert.equal(sockets.length, i + 2);
    }
  });
}

test("malformed mailbox JSON retires the socket before a queued frame or delayed close", t => {
  const sockets = mockSockets(t);
  const frames = [];
  let downs = 0;
  const mail = new Mailbox({ identity: { credential: "known" }, onReady() {},
    onDown() { downs++; }, onFrame(frame) { frames.push(frame.id); } });
  mail.want(true);
  const old = sockets[0];
  old.message({ kind: "authenticated" });
  old.message({ kind: "deposited", id: "before" });
  let atClose;
  old.close = () => { atClose = [mail.ready, mail.socket]; };
  old.onmessage({ data: "truncated" });
  old.message({ kind: "deposited", id: "stale" });
  assert.deepEqual(frames, ["before"]);
  assert.deepEqual(atClose, [false, undefined]);
  t.mock.timers.tick(0);
  sockets[1].message({ kind: "authenticated" });
  old.onclose();
  sockets[1].message({ kind: "deposited", id: "after" });
  assert.deepEqual(frames, ["before", "after"]);
  assert.equal(downs, 1);
});

async function liveConnection(t) {
  const sockets = mockSockets(t);
  class Browser extends FrameBrowser {
    accept() { return JSON.stringify({ reply: { result: "ready", next: 1, features: ["hand_answers_v2"] } }); }
    packet(body) { return body; }
  }
  const conn = new Connection({ Browser, identity: {}, onState() {}, onReady() {}, onLost() {}, onReply() {} });
  await conn.connect({ pin: { board: "A" } });
  const welcome = { kind: "welcome", welcome: {} };
  const ws = sockets[0];
  ws.message(welcome);
  await conn.processing;
  async function reply(id, result) {
    ws.message({ kind: "packet", id, reply: { result } });
    await conn.processing;
  }
  await reply(conn.request({ op: "snapshot" }), "board");
  return { conn, sockets, ws, welcome, reply };
}

test("slow snapshots keep their socket while the host answers hands", async t => {
  const { conn, sockets, ws, reply } = await liveConnection(t);
  // The phone heard a hand answer five seconds into the snapshot. The
  // next tick could beat the board by half a second, repeatedly (T-2007).
  for (let i = 0; i < 6; i++) {
    const read = conn.request({ op: "snapshot" });
    const answer = conn.request({ op: "answer_hand" });
    assert.equal(conn.pending.size, 2);
    t.mock.timers.tick(5000);
    await reply(answer, "hand_decision");
    t.mock.timers.tick(5000);
    conn.tick();
    assert(conn.online && !ws.closed, "the host answered during the slow read");
    t.mock.timers.tick(500);
    await reply(read, "board");
    assert.equal(conn.pending.size, 0);
  }
  assert.equal(sockets.length, 1);
});

test("a real drop after a hand answer reconnects immediately without replaying it", async t => {
  const { conn, sockets, ws, welcome, reply } = await liveConnection(t);
  conn.request({ op: "snapshot" });
  const answer = conn.request({ op: "answer_hand" });
  t.mock.timers.tick(5000);
  await reply(answer, "hand_decision");
  ws.onclose();
  t.mock.timers.tick(0);
  assert.equal(sockets.length, 2);
  sockets[1].message(welcome);
  await conn.processing;
  assert(conn.online);
  assert.equal(conn.pending.size, 0);
  assert.deepEqual(sockets[1].sent, []);
});

test("board changes prove host activity without completing the missing snapshot", async t => {
  const { conn, ws, reply } = await liveConnection(t);
  conn.request({ op: "snapshot" });
  t.mock.timers.tick(6000);
  await reply(0, "changed");
  t.mock.timers.tick(9999);
  conn.tick();
  assert(!ws.closed);
  assert(conn.has("snapshot"));
  t.mock.timers.tick(1);
  conn.tick();
  assert(ws.closed && conn.sure);
});

test("other replies cannot keep one missing request pending forever", async t => {
  const { conn, ws, reply } = await liveConnection(t);
  conn.request({ op: "snapshot" });
  for (let i = 0; i < 3; i++) {
    t.mock.timers.tick(5000);
    await reply(conn.request({ op: "transcript" }), "transcript");
    conn.tick();
    assert(!ws.closed);
  }
  t.mock.timers.tick(5000);
  conn.tick();
  assert(ws.closed);
  assert(!conn.sure, "a stalled request alone does not establish host silence");
});

for (const phase of ["handshake", "reply"]) {
  test(`${phase} deadline retires a silent socket without waiting for close`, async t => {
    const sockets = mockSockets(t);
    const conn = new Connection({ Browser: FrameBrowser, identity: {}, onState() {}, onReady() {}, onLost() {} });
    await conn.connect({ pin: { board: "A" } });
    const old = sockets[0];
    const welcome = { kind: "welcome", welcome: {} };
    old.message({ kind: "authenticated" });
    if (phase === "reply") old.message(welcome);
    await conn.processing;
    if (phase === "reply") conn.pending.set(1, { at: Date.now() });
    t.mock.timers.tick(phase === "reply" ? 9999 : 11999);
    conn.tick();
    assert(!old.closed, "still within the deadline");
    t.mock.timers.tick(phase === "reply" ? 2 : 1);
    conn.tick();
    t.mock.timers.tick(0);
    assert(old.closed);
    assert.equal(sockets.length, 2);
    assert.equal(conn.pending.size, 0);
    old.onclose();
    sockets[1].message(welcome);
    await conn.processing;
    if (phase === "reply") {
      conn.onReply = () => {};
      conn.pending.set(2, { at: Date.now() });
      t.mock.timers.tick(9999);
      sockets[1].message({ kind: "packet", id: 2, reply: { result: "board" } });
      await conn.processing;
    }
    t.mock.timers.tick(12000);
    conn.tick();
    assert(conn.online && !sockets[1].closed, "a timely response keeps the socket");
    assert.equal(sockets.length, 2);
  });
}

test("switching boards closes the old socket and cancels its pending retry", async t => {
  const sockets = mockSockets(t);
  const conn = new Connection({ Browser: FrameBrowser, identity: {}, onLost() {}, onState() {} });
  await conn.connect({ pin: { board: "A" } });
  await conn.connect({ pin: { board: "B" } });
  assert(sockets[0].closed);
  sockets[0].onclose();
  sockets[1].onmessage({ data: "truncated" });
  await conn.processing;
  assert(sockets[1].closed);
  await conn.connect({ pin: { board: "C" } });
  t.mock.timers.tick(5000);
  assert.equal(sockets.length, 3);
  assert.equal(conn.entry.pin.board, "C");
});

test("a board returning during mailbox backoff leaves only one mailbox socket", t => {
  const sockets = mockSockets(t);
  const mail = new Mailbox({ identity: { credential: "known" }, onReady() {}, onDown() {} });
  mail.want(true);
  sockets[0].onclose();
  mail.want(true);
  t.mock.timers.tick(0);
  sockets[1].message({ kind: "authenticated" });
  t.mock.timers.tick(3000);
  assert.equal(sockets.length, 2, "the old retry must not replace the live mailbox");
  assert.equal(mail.socket, sockets[1]);
  assert(mail.ready);
});

test("disconnect preserves input and queryable receipts without a waiting lock", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board", ticket("one", "session"));
  entry.draft = "uncertain";
  sessions.sent(entry, 42, "incarnation");
  sessions.lost();
  assert.equal(entry.draft, "", "the words are in their bubble (T-2143)");
  assert.equal(entry.receipt.waiting, false);
  assert.equal(entry.receipt.unresolved, true);
  assert.deepEqual(strandedOf(entry).map(m => [m.text, isLost(m)]), [["uncertain", true]]);
  assert.equal(entry.delivery, "Can’t tell if it arrived");
  sessions.reply(entry, { result: "rejected", message: "Session replaced" });
  assert.equal(entry.draft, "");
  assert.deepEqual(strandedOf(entry).map(m => [m.text, m.status, m.why]), [["uncertain", "rejected", "Session replaced"]]);
});
test("revocation purges only the affected board's protected state", () => {
  const sessions = new Sessions();
  sessions.get("a", ticket("one", "a")).draft = "private";
  const keep = sessions.get("b", ticket("one", "a"));
  sessions.purge("a");
  assert.equal(sessions.entries.size, 1);
  assert.equal(sessions.get("b", ticket("one", "a")), keep);
  assert.equal(sessions.get("a", ticket("one", "a")).draft, "");
});
test("empty, single, many projections preserve selected identity under filters and reordering", () => {
  const board = new BoardState();
  board.update({ title: "Empty", columns: ["TODO"], tickets: [] });
  assert.equal(board.current, undefined);
  assert.deepEqual(board.visible(), []);
  const rows = [ticket("one", "a"), ticket("two", "b"), ticket("three")];
  rows[1].agent.state = "needs attention";
  board.update({ title: "Board", columns: ["TODO"], tickets: rows });
  assert.deepEqual(
    board.visible().map((t) => t.id),
    ["two", "one"],
  );
  board.selected = "two";
  board.search = "one";
  assert.deepEqual(
    board.visible().map((t) => t.id),
    ["one"],
  );
  assert.equal(board.current.id, "two");
  board.update({
    title: "Board",
    columns: ["TODO"],
    tickets: [...rows].reverse(),
  });
  assert.equal(board.current.id, "two");
  board.search = "";
  board.filter = "attention";
  assert.deepEqual(
    board.visible().map((t) => t.id),
    ["two"],
  );
  board.mode = "board";
  assert.equal(board.visible().length, 3);
  board.update({ title: "Board", columns: ["TODO"], tickets: [rows[0]] });
  assert.equal(board.current.id, "one");
});
test("sparse cards and older null-valued cards read the same", () => {
  const done = { id: "done", key: "T-1", title: "A finished worktree", column: "DONE",
    workspace: { kind: "worktree", state: "merged", branch: "msmn/t-1-finished" },
    tags: [{ group: 1, name: "BUG", tint: 2 }] };
  const working = ticket("working", "seat");
  const stopped = { ...ticket("stopped", "gone"), agent: undefined,
    stopped: { session: "gone", provider: "codex", state: "exited" } };
  const wire = { title: "Work", columns: ["TODO", "DONE"], tickets: [done, working, stopped] };
  const older = { ...wire, tickets: [
    { ...done, agent: null, queued: null },
    { ...working, queued: null, agent: { ...working.agent, permission: null, dialog: null } },
    { ...stopped, agent: null, queued: null },
  ] };
  const view = (reply) => {
    const board = new BoardState("done");
    board.update(reply);
    board.mode = "find";
    board.search = "bug";
    assert.equal(board.current.workspace.state, "merged");
    assert.equal(board.visible()[0].tags[0].tint, 2);
    board.search = "msmn/t-1-finished";
    assert.deepEqual(board.visible().map((t) => t.id), ["done"]);
    assert.equal(board.tickets[2].agent.session, "gone");
    assert.equal(sendRefused(board.tickets[1]), false);
    assert.equal(cardAnswers({}, board.tickets[1].agent), false);
    return board.snapshot();
  };
  assert.deepEqual(view(wire), view(older));
});

test("detail survives an intervening snapshot and is read again only when its stamp changes", (t) => {
  t.after(() => {
    delete globalThis.document;
    delete globalThis.matchMedia;
  });
  globalThis.document = { hidden: false };
  globalThis.matchMedia = () => ({ matches: true });
  const store = new Store(null);
  store.active = { pin: { board: "test" }, title: "Work", selected: "done" };
  store.detailOpen = true;
  for (const method of ["emit", "rememberBoard", "loadNotes", "sendWaiting"])
    t.mock.method(store, method, () => {});
  const requests = [];
  let pending;
  store.connection = {
    online: true,
    features: ["ticket_detail"],
    tick() {},
    has: (op) => pending?.body.op === op,
    request(body, context) {
      if (body.op === "ticket_detail") {
        pending = { body, context };
        requests.push(pending);
      }
      return requests.length;
    },
  };
  const snapshot = (stamp, title = "Finished") => store.onReply({
    result: "board", title: "Work", columns: ["DONE"],
    tickets: [{ id: "done", key: "T-1", title, column: "DONE", detail_omitted: true,
      detail_stamp: stamp, workspace: { kind: "worktree", state: "merged" } }],
  });
  const detail = (stamp, branch) => {
    const original = pending;
    pending = undefined;
    store.onReply({ result: "ticket_detail", ticket: {
      id: "done", column: "DONE", detail_stamp: stamp,
      workspace: { kind: "worktree", state: "merged", branch },
    } }, original);
  };
  snapshot("version-1");
  const first = store.board.current;
  snapshot("version-1", "Finished, renamed");
  assert.notEqual(store.board.current, first);
  assert.equal(requests.length, 1);
  detail("version-1", "msmn/finished");
  assert.equal(store.currentTicket.workspace.branch, "msmn/finished");
  for (let i = 0; i < 3; i++) {
    store.tick();
    snapshot("version-1", "Finished, renamed");
  }
  assert.equal(requests.length, 1);
  snapshot("version-2");
  assert.equal(store.currentTicket.workspace.branch, undefined);
  assert.equal(requests.length, 2);
  snapshot("version-3");
  detail("version-2", "msmn/obsolete");
  assert.equal(store.currentTicket.workspace.branch, undefined);
  assert.equal(requests.length, 3);
  // The visibility check can briefly mark an otherwise connected board
  // stale. The next snapshot can use the detail that arrived meanwhile.
  store.live = false;
  detail("version-3", "msmn/current");
  assert.equal(store.currentTicket.workspace.branch, undefined);
  snapshot("version-3");
  assert.equal(requests.length, 3);
  assert.equal(store.currentTicket.workspace.branch, "msmn/current");
});

function crowdedChat(t) {
  t.mock.timers.enable({ apis: ["Date"], now: 10000 });
  const { store, base, last } = phoneWrites(t);
  base.features.push("ticket_detail");
  const seat = { ...working("s"), since: 1000 };
  const snapshot = overrides => store.onReply(boardOf([card("x", { ...seat, ...overrides })]));
  const answer = overrides => last("ticket_detail").reply({
    result: "ticket_detail", ticket: card("x", { ...seat, ...overrides, promptable: false }),
  });
  const reads = () => base.sent.filter(r => r.op === "ticket_detail").length;
  return { store, base, last, snapshot, answer, reads };
}

for (const empty of [false, true]) test(`Chat bounds detail reads with ${empty ? "no transcript" : "shed previews"} (T-2005)`, t => {
  const { store, base, snapshot, answer, reads } = crowdedChat(t);
  const update = () => {
    snapshot();
    if (base.has("ticket_detail")) answer(empty ? {} : { doing: "Read stats.py" });
  };
  for (let i = 0; i < 5; i++) {
    update();
    t.mock.timers.tick(2000);
  }
  assert.equal(reads(), 2, "five answered snapshots at the normal tick rate");
  for (let i = 0; i < 50; i++) {
    for (let push = 0; push < 4; push++) update();
    t.mock.timers.tick(1000);
  }
  assert.equal(reads(), 12, "extra pushes cannot lift the per-minute limit");
  assert.equal(store.currentTicket.agent.doing, empty ? undefined : "Read stats.py");
  t.mock.timers.tick(1000); // the last push that read was at 56 s
  snapshot();
  answer({ live: "Checking the totals." });
  assert.equal(store.currentTicket.agent.live, "Checking the totals.");
});

test("a board crossing the preview budget keeps the same read limit (T-2005)", t => {
  const { snapshot, answer, reads, store } = crowdedChat(t);
  snapshot();
  answer({ doing: "Earlier step" });
  snapshot({ doing: "Fresh step" });
  assert.equal(store.currentTicket.agent.doing, "Fresh step");
  snapshot();
  assert.equal(store.currentTicket.agent.doing, undefined);
  assert.equal(reads(), 1);
  t.mock.timers.tick(5000);
  snapshot();
  answer({ doing: "New step" });
  assert.equal(store.currentTicket.agent.doing, "New step");
});

for (const [name, leave, back] of [
  ["Terminal", s => s.setOutputView("raw"), s => s.setOutputView("chat")],
  ["Details", s => s.showView("x", "details"), s => s.showPane("x", 0)],
  ["Notes", s => s.showView("x", "notes"), s => s.showPane("x", 0)],
  ["a note", s => s.showPane("x", 1), s => s.showPane("x", 0)],
  ["desktop Board", s => s.setMode("board"), s => s.select("x")],
]) test(`Chat drops the old preview across ${name} and refreshes on return (T-2005)`, t => {
  const { store, snapshot, answer, reads } = crowdedChat(t);
  globalThis.history = {};
  t.after(() => delete globalThis.history);
  store.noteBook().listed("x", { notes: [{ id: "n", name: "note", rev: 1 }] }, "one");
  snapshot();
  answer({ doing: "Read stats.py" });
  assert.equal(store.currentTicket.agent.doing, "Read stats.py");
  leave(store);
  assert.equal(store.currentTicket.agent.doing, undefined);
  for (let i = 0; i < 2; i++) {
    t.mock.timers.tick(5000);
    snapshot();
  }
  assert.equal(reads(), 1);
  back(store);
  assert.equal(store.currentTicket.agent.doing, undefined, "no stale frame on return");
  assert.equal(reads(), 2, "refresh before another snapshot");
  answer({ doing: "Cargo test" });
  assert.equal(store.currentTicket.agent.doing, "Cargo test");
});

test("tablet Board keeps the visible Chat preview current (T-2005)", t => {
  const { store, snapshot, answer } = crowdedChat(t);
  globalThis.matchMedia = query => ({ matches: query === "(max-width: 1100px)" });
  snapshot();
  answer({ doing: "Read stats.py" });
  store.setMode("board");
  assert.equal(store.detailOpen, false);
  assert.equal(store.currentTicket.agent.doing, "Read stats.py");
  t.mock.timers.tick(6000);
  snapshot();
  answer({ doing: "Edit stats.py" });
  assert.equal(store.currentTicket.agent.doing, "Edit stats.py");
});

test("a delayed preview from a previous Chat visit cannot answer a new one (T-2005)", t => {
  const { store, snapshot, answer, reads } = crowdedChat(t);
  snapshot();
  store.setOutputView("raw");
  store.setOutputView("chat");
  answer({ doing: "Old step" });
  assert.equal(store.currentTicket.agent.doing, undefined);
  assert.equal(reads(), 2, "the old read freed the connection for the current visit");
  answer({ doing: "New step" });
  assert.equal(store.currentTicket.agent.doing, "New step");
  assert.equal(reads(), 2);
});

test("a visible chat recovers missing activity only for its own turn (T-2005)", t => {
  const { store, last, snapshot, answer, reads } = crowdedChat(t);
  const refresh = () => {
    t.mock.timers.tick(6000);
    snapshot();
  };
  snapshot({ doing: "thinking" });
  store.outputView = "raw";
  snapshot();
  store.outputView = "chat";
  assert.equal(reads(), 0, "a complete card or the terminal needs no extra read");
  snapshot();
  snapshot();
  assert.equal(reads(), 1, "one in flight");
  answer({ doing: "Read stats.py" });
  assert.equal(store.currentTicket.agent.doing, "Read stats.py");
  assert.equal(store.currentTicket.agent.promptable, true, "no controls from the preview");
  assert.equal(store.board.current.agent.doing, undefined, "the board card is unchanged");
  assert.equal(reads(), 1, "no self-poll");
  refresh();
  answer({ live: "Checking the totals." });
  assert.equal(store.currentTicket.agent.live, "Checking the totals.");
  refresh();
  last("ticket_detail").reply({ result: "rejected" });
  assert.equal(store.currentTicket.agent.live, undefined);
  for (const stale of [{ session: "other" }, { state: "idle" }, { since: 900 }]) {
    refresh();
    answer({ ...stale, doing: "Old step" });
    assert.equal(store.currentTicket.agent.doing, undefined);
  }
  refresh();
  snapshot({ doing: "Fresh step" });
  answer({ doing: "Slow step" });
  assert.equal(store.currentTicket.agent.doing, "Fresh step");
  refresh();
  snapshot({ since: 2000 });
  answer({ doing: "Last turn" });
  assert.equal(store.currentTicket.agent.doing, undefined, "a new turn began during the read");
});

test("opening a compact card restores only matching live ticket details", () => {
  const card = { ...ticket("open", "seat"), detail_omitted: true,
    queue: {}, workspace: { kind: "worktree", state: "merged" } };
  card.agent = { ...card.agent, state: "needs attention", since: 123, dialog_omitted: true, card_answers: false };
  const dialog = { request: "question-1", kind: "questions",
    questions: [{ question: "What name?", options: [{ label: "A", description: "First choice" }] }] };
  const detail = { ...card,
    queued: "Please read the long note", workspace: { ...card.workspace, branch: "msmn/branch" },
    agent: { ...card.agent, dialog, card_answers: true },
  };
  const opened = withTicketDetail(card, detail);
  assert.equal(opened.queued, detail.queued);
  assert.equal(withTicketDetail({ ...card, queue: undefined }, detail).queued, undefined);
  assert.equal(opened.workspace.branch, "msmn/branch");
  assert.equal(opened.agent.dialog, dialog);
  assert.equal(cardAnswers({}, opened.agent), true);
  assert.equal(cardAnswers({}, card.agent), false);
  assert.equal(card.agent.dialog, undefined);
  assert.equal(withTicketDetail(card, { ...detail, id: "other" }), card);
  const replaced = withTicketDetail(card, { ...detail, agent: { ...detail.agent, session: "new" } });
  assert.equal(replaced.agent.dialog, undefined);
  assert.equal(replaced.queued, undefined);
  const settled = { ...card, detail_omitted: false, agent: { ...card.agent, dialog_omitted: false } };
  assert.equal(withTicketDetail(settled, detail), settled);
  const permission = { request: "check", tool: "Bash", input: { command: "pwd", cwd: "/tmp" },
    expires_at: Number.MAX_SAFE_INTEGER };
  const review = { ...card, agent: { ...card.agent, dialog_omitted: false, permission_omitted: true,
    permission_refusal: "Use the ticket’s Terminal tab to answer." } };
  const fullReview = withTicketDetail(review, { ...detail, agent: { ...review.agent, permission, permission_refusal: undefined } });
  assert.equal(fullReview.agent.permission_refusal, undefined);
  assert.deepEqual(requestFields(fullReview.agent.permission),
    { command: "pwd", fields: [{ name: "cwd", kind: "", value: "/tmp" }] });
  assert.equal(cardAnswers({}, review.agent), false);
});
test("queued receipts survive reconnect and never clear newer drafts", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board", ticket("one", "session"));
  assert.equal(entry.mode, "steer");
  entry.draft = "waiting words";
  sessions.sent(entry, 42, "incarnation");
  sessions.reply(entry, { result: "delivery", status: "queued" });
  assert.equal(entry.draft, "");
  assert.equal(entry.receipt.waiting, true);
  sessions.lost();
  assert.equal(entry.draft, "", "the queue still has them");
  assert.equal(entry.receipt.unresolved, true);
  entry.draft = "next words";
  sessions.reply(entry, { result: "delivery", status: "queued" });
  assert.equal(entry.draft, "next words");
  sessions.sent(entry, 43, "incarnation", "send_now", "waiting words");
  sessions.reply(entry, { result: "delivery", status: "submitted" });
  assert.equal(entry.draft, "next words");
});
test("take-back receipts preserve a newer draft and stay bound to the original ticket", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board", ticket("one", "session"));
  entry.draft = "draft being edited";
  sessions.sent(entry, 43, "incarnation", "take_back", "waiting words");
  const other = sessions.get("board", ticket("two", "other"));
  other.draft = "other ticket's words";
  sessions.reply(entry, { result: "taken_back", text: "waiting words" });
  assert.equal(entry.draft, "draft being edited");
  assert.deepEqual(entry.returned, {
    text: "waiting words",
    session: "session",
  });
  assert.equal(other.draft, "other ticket's words");
  assert.equal(entry.receipt.unresolved, false);
});
test("late take-back after session replacement returns only to the original entry", () => {
  const sessions = new Sessions();
  const old = sessions.get("board", ticket("one", "old"));
  sessions.sent(old, 44, "incarnation", "take_back", "old session's words");
  const current = sessions.get("board", ticket("one", "new"));
  sessions.reply(old, { result: "taken_back", text: "old session's words" });
  assert.equal(old.draft, "old session's words");
  assert.equal(current.draft, "");
  assert.equal(current.review, false);
});
test("words a host's queue let go keep their bubble, not sent (T-2143)", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board", ticket("one", "session"));
  entry.draft = "not delivered";
  sessions.sent(entry, 45, "incarnation");
  sessions.reply(entry, { result: "delivery", status: "queued" });
  assert.equal(entry.draft, "");
  sessions.reply(entry, { result: "delivery", status: "rejected" });
  assert.equal(entry.draft, "");
  assert.deepEqual(entry.failed.map(m => [m.text, m.status]), [["not delivered", "rejected"]]);
  assert.equal(entry.receipt.waiting, false);
});


test("awareness alerts follow daemon phases and silence the visible ticket", async () => {
  const { shouldAlert } = await import("./awareness.js");
  const event = { result: "awareness", ticket: "one", alert: true, awareness: { phase: "completed" } };
  assert.equal(shouldAlert(event, "one"), false);
  assert.equal(shouldAlert({ ...event, alert: false }, "two"), false);
  for (const phase of ["completed", "waiting_for_approval", "waiting_for_input", "failed"]) {
    assert.equal(shouldAlert({ ...event, awareness: { phase } }, "two"), true, phase);
  }
  for (const phase of ["running", "starting", "stale"]) {
    assert.equal(shouldAlert({ ...event, awareness: { phase } }, null), false);
  }
});

test("dialog and approval receipts preserve drafts and never imply execution", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board-a", ticket("one", "session-a"));
  entry.draft = "later follow-up";
  sessions.sent(entry, 7, "host", "permission", "");
  sessions.reply(entry, { result: "delivery", status: "decision_sent" });
  assert.equal(entry.answer.unresolved, false);
  assert.equal(entry.draft, "later follow-up");
  assert.equal(entry.delivery, "Your answer · sent to the agent.");
  sessions.sent(entry, 8, "host", "dialog", "");
  sessions.lost();
  assert.match(entry.delivery, /unknown/);
  assert.equal(entry.draft, "later follow-up");
});

test("an answer's line says what was answered, in a phone's words (T-1219)", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board-a", ticket("one", "session-a"));
  const agent = { dialog: { request: "q", kind: "questions", questions: [{ question: "Which?", options: [{ label: "CSV" }, { label: "JSON" }] }] } };
  assert.equal(answerWords(agent, { op: "permission", decision: "allow" }), "Approved once");
  assert.equal(answerWords(agent, { op: "permission", decision: "deny" }), "Denied");
  assert.equal(answerWords(agent, { op: "dialog", response: { answer: "choice", index: 1 } }), "Answered “JSON”");
  assert.equal(answerWords(agent, { op: "dialog", response: { answer: "reject" } }), "Question declined");
  assert.equal(answerWords({ dialog: { kind: "plan" } }, { op: "dialog", response: { answer: "accept" } }), "Plan accepted");
  sessions.sent(entry, 1, "host", "permission", "");
  entry.answer.said = "Denied";
  sessions.reply(entry, { result: "delivery", status: "decision_sent" });
  assert.equal(entry.delivery, "Denied · sent to the agent.");
  sessions.sent(entry, 2, "host", "dialog", "");
  entry.answer.said = "Answered “JSON”";
  sessions.reply(entry, { result: "delivery", status: "input_sent" });
  assert.equal(entry.delivery, "Answered “JSON” · the agent has not confirmed it yet.");
  assert.doesNotMatch(entry.delivery, /keys|pane/i);
  sessions.sent(entry, 3, "host", "dialog", "");
  entry.answer.said = "Answered “JSON”";
  sessions.reply(entry, { result: "delivery", status: "answered" });
  assert.equal(entry.delivery, "Answered “JSON”.");
});

test("a dialog answer is answered only on the hook's word, and an unknown one says why (T-567)", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board-a", ticket("one", "session-a"));
  sessions.sent(entry, 1, "host", "dialog", "");
  sessions.reply(entry, { result: "delivery", status: "awaiting_delivery" });
  assert.equal(entry.answer.waiting, true, "the card's buttons wait");
  assert.equal(receiptTick(entry.answer.status), "clock");
  // The agent's own hook said the dialog took it: two ticks.
  sessions.reply(entry, { result: "delivery", status: "answered" });
  assert.equal(entry.answer.unresolved, false);
  assert.equal(entry.delivery, "Answered.");
  assert.equal(receiptTick(entry.answer.status), "two");
  // Keys went in and nothing confirmed them: one tick, and the buttons live.
  sessions.sent(entry, 2, "host", "dialog", "");
  sessions.reply(entry, { result: "delivery", status: "input_sent" });
  assert.equal(entry.answer.waiting, false);
  assert.equal(entry.delivery, "Answered · the agent has not confirmed it yet.");
  assert.equal(receiptTick(entry.answer.status), "one");
  // No key could be chosen: no tick, the reason in words, try again.
  sessions.sent(entry, 3, "host", "dialog", "");
  sessions.reply(entry, { result: "delivery", status: "unknown", reason: "label_wrapped; cursor moved" });
  assert.equal(entry.answer.waiting, false);
  assert.equal(
    entry.delivery,
    "Could not answer: the option does not read as one row on the screen; the selection already moved · try again, or answer at your terminal.",
  );
  assert.equal(receiptTick(entry.answer.status), null);
  // An older host names no reason, and a word this page does not know shows as it came.
  sessions.sent(entry, 4, "host", "dialog", "");
  sessions.reply(entry, { result: "delivery", status: "unknown" });
  assert.match(entry.delivery, /Delivery unknown/);
  assert.equal(reasonText("pane_gone"), "pane gone");
});

test("a queued prompt never locks the answer buttons; the answer keeps its own receipt (T-568)", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board-a", ticket("one", "session-a"));
  entry.draft = "after the question";
  sessions.sent(entry, 1, "host");
  sessions.reply(entry, { result: "delivery", status: "queued" });
  assert.equal(entry.receipt.waiting, true, "the words wait for the turn");
  assert.equal(answerBusy(entry), false, "a queued prompt is not input on its way");
  sessions.sent(entry, 2, "host", "dialog", "");
  assert.equal(answerBusy(entry), true, "an answer on its way holds the buttons");
  assert.equal(entry.receipt.id, 1, "the queued prompt keeps its receipt");
  sessions.reply(entry, { result: "delivery", status: "answered" }, 2);
  assert.equal(answerBusy(entry), false);
  assert.equal(entry.delivery, "Answered.");
  assert.equal(receiptTick(entry.latest.status), "two");
  // The prompt's own receipt moves quietly: the line says what was sent last.
  sessions.reply(entry, { result: "delivery", status: "queued" }, 1);
  assert.equal(entry.delivery, "Answered.");
  // Cancelled by the host after all: the words keep their bubble.
  sessions.reply(entry, { result: "delivery", status: "rejected" }, 1);
  assert.deepEqual(entry.failed.map(m => m.text), ["after the question"]);
  // A prompt going into the pane is input on its way.
  entry.draft = "steer";
  sessions.sent(entry, 3, "host");
  assert.equal(answerBusy(entry), true);
  sessions.reply(entry, { result: "delivery", status: "submitted" }, 3);
  assert.equal(answerBusy(entry), false);
  // A drop leaves the queued prompt's words where they are: in the queue.
  entry.draft = "kept words";
  sessions.sent(entry, 4, "host");
  sessions.reply(entry, { result: "delivery", status: "queued" }, 4);
  sessions.sent(entry, 5, "host", "dialog", "");
  sessions.lost();
  assert.equal(answerBusy(entry), false);
  assert.equal(entry.draft, "");
  assert.match(entry.delivery, /Can’t tell/);
});

test("a receipt says whose queued words the prompt replaced (T-568)", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board-a", ticket("one", "session-a"));
  const say = (id, replaced, status = "queued") => {
    entry.draft = `words ${id}`;
    sessions.sent(entry, id, "host");
    sessions.reply(entry, { result: "delivery", status, replaced });
    return entry.delivery;
  };
  assert.equal(say(1, { by: "T-411" }), "Queued. It replaced T-411’s agent’s queued words.");
  assert.equal(say(2, { by: "you" }), "Queued. It replaced your queued words.");
  assert.equal(say(3, { by: "held" }), "Queued. It replaced the words held for the agent’s question.");
  assert.match(say(4, { by: "you" }, "submitted"), /^Submitted to the agent\..* It replaced your queued words\.$/);
  assert.equal(say(5, undefined), "Queued.");
});

test("the queued row names whose words wait and on what (T-568)", () => {
  const row = (queue, state = "idle", extra = {}) =>
    queueWords({ key: "T-3", queued: "words", queue, agent: { state, ...extra } });
  // A host before T-568 sends the words alone.
  assert.equal(row(undefined), "Queued · waits for idle");
  // The crown's words wait on your send, and on your answer first.
  assert.equal(row({ by: "T-411" }), "T-411's agent · you send");
  assert.equal(row({ by: "T-411", asking: ["T-3"] }, "needs attention"), "T-411's agent · you answer first");
  // Words the host held on a question.
  assert.equal(row({ held: "agent asked" }), "held · agent asked · you send");
  assert.equal(row({ held: "agent asked", asking: ["T-3"] }, "needs attention"), "held · agent asked · you answer first");
  // Words that go by themselves.
  assert.equal(row({ waits: ["T-5"], asking: ["T-5"] }), "queued · after T-5's answer");
  assert.equal(row({ waits: ["T-2", "T-5"], asking: ["T-5"] }), "queued · after T-5's answer +1");
  assert.equal(row({ waits: ["T-2", "T-5"] }), "queued · after T-2 +1");
  assert.equal(row({ waits: ["T-3"] }, "working"), "queued · after its turn");
  assert.equal(row({}), "queued · sends next");
  assert.equal(row({ by: "T-411", sends: true, waits: ["T-5"] }), "T-411's agent · queued · after T-5");
  assert.equal(afterWords(["T-3"], ["T-3"], "T-3"), "after your answer");
  assert.equal(afterWords([], [], "T-3"), undefined);
});

test("someone else's queued words say who, never the words; Send now and Take back name the entry seen (T-1872)", (t) => {
  t.after(() => {
    delete globalThis.document;
    delete globalThis.matchMedia;
  });
  globalThis.document = { hidden: false };
  globalThis.matchMedia = () => ({ matches: true });
  const row = (queue) => queueWords({ key: "T-1", queued: null, queue, agent: { state: "working" } });
  // A linked board's words held for the person's send name the board.
  assert.equal(row({ board: "simbly", entry: 4 }), "simbly's crown · you send");
  assert.equal(row({ board: "simbly", sends: true, waits: ["T-1"] }), "simbly's crown · queued · after its turn");
  // Words that go by themselves are a line of who alone.
  assert.equal(waitingWords({ from: "simbly", board: true }), "simbly's crown · queued");
  assert.equal(waitingWords({ from: "T-1" }), "T-1's agent · queued");
  // A connected assistant's words to the crown (T-2062) name it as one.
  assert.equal(waitingWords({ from: "Claude", board: true, assistant: true }), "Claude (assistant) · queued");
  assert.equal(row({ board: "Claude", assistant: true, entry: 5 }), "Claude (assistant) · you send");
  assert.equal(
    row({ board: "Claude", assistant: true, sends: true, waits: ["T-1"] }),
    "Claude (assistant) · queued · after its turn",
  );

  const send = (ticket) => {
    const store = new Store(null);
    const asked = [];
    const sent = [];
    const entry = { board: "b", ticket: ticket.id, session: "s-1", key: "k" };
    store.entry = entry;
    Object.defineProperty(store, "currentTicket", { get: () => ticket });
    store.hostLive = () => true;
    store.via = () => ({ request: (body) => (asked.push(body), 7), incarnation: "i" });
    store.sessions.sent = (...args) => sent.push(args);
    store.sync = () => {};
    return { store, asked, sent };
  };
  const agent = { promptable: true, state: "working" };
  // The person's own: the entry rides along, their words are the receipt's.
  const mine = send({ id: "t", queued: "mine", queue: { entry: 3 }, agent });
  mine.store.queueAction("send_now");
  assert.deepEqual(mine.asked, [{ op: "send_now", ticket: "t", session: "s-1", entry: 3 }]);
  assert.equal(mine.sent[0][4], "mine");
  // A board's held words: sent by entry, and nothing of them is kept for
  // the composer, so a take back or a lost connection returns nothing.
  const theirs = send({ id: "t", queued: null, queue: { board: "simbly", entry: 4 }, agent });
  theirs.store.queueAction("take_back");
  assert.deepEqual(theirs.asked, [{ op: "take_back", ticket: "t", session: "s-1", entry: 4 }]);
  assert.equal(theirs.sent[0][4], "");
  const s = new Sessions();
  const e = s.get("b", ticket("t", "s-1"));
  e.draft = "my draft";
  s.sent(e, 9, "i", "take_back", "");
  s.reply(e, { result: "taken_back", text: "" });
  assert.equal(e.draft, "my draft");
  assert.equal(e.returned, undefined);
  // Refused, or the connection lost: still nothing comes back.
  s.sent(e, 10, "i", "take_back", "");
  s.reply(e, { result: "rejected", message: "the queued words changed ∙ look again" });
  s.sent(e, 11, "i", "send_now", "");
  s.lost();
  assert.equal(e.draft, "my draft");
  assert.equal(e.returned, undefined);
  // An older host names no entry: asked as before, never with one made up.
  const old = send({ id: "t", queued: "mine", queue: {}, agent });
  old.store.queueAction("take_back");
  assert.deepEqual(old.asked, [{ op: "take_back", ticket: "t", session: "s-1" }]);
  // Nothing of the person's and nothing held: no action at all.
  const none = send({ id: "t", queued: null, agent, waiting: [{ from: "simbly", board: true }] });
  none.store.queueAction("send_now");
  assert.deepEqual(none.asked, []);
});

test("the help line says when each delivery reaches the agent, Codex's steer at its next step (T-845)", () => {
  assert.equal(modeHelp("queue", { provider: "codex" }), "Waits for the turn to end.");
  assert.equal(modeHelp("steer", { provider: "codex" }), "Goes into this turn at its next step.");
  assert.equal(modeHelp("steer", { provider: "claude" }), "Goes in now, mid-turn.");
  assert.equal(modeHelp("queue", { provider: "claude" }), "Waits for the turn to end.");
  // agy (T-1234): named as itself; its alt+m puts a steer into the turn
  // (T-1233).
  assert.equal(harnessName("agy"), "Antigravity");
  assert.equal(harnessName("codex"), "Codex");
  assert.equal(harnessName("claude"), "Claude Code");
  assert.equal(modeHelp("steer", { provider: "agy" }), "Goes in now, mid-turn.");
});

test("words that begin with ! are a shell line, past a blank as the daemon trims them (T-1284)", () => {
  assert.equal(shellLine("!git log -1"), true);
  assert.equal(shellLine("  !ls"), true);
  assert.equal(shellLine("!"), true);
  assert.equal(shellLine("what about !42?"), false);
  assert.equal(shellLine(""), false);
  assert.equal(shellLine(undefined), false);
});

test("Steer and Send now wait while the agent waits on you; Queue does not (T-568)", () => {
  const at = (agent, queue) => ({ key: "T-3", queued: "words", queue, agent });
  assert.equal(waitsOnYou({ state: "working" }), false);
  assert.equal(waitsOnYou({ state: "needs attention" }), true);
  assert.equal(waitsOnYou({ state: "working", dialog: { kind: "plan" } }), true);
  assert.equal(waitsOnYou({ state: "working", permission: { tool: "Bash" } }), true);
  assert.equal(waitsOnYou(undefined), false);
  assert.equal(sendRefused(at({ state: "idle" }, {})), false);
  assert.equal(sendRefused(at({ state: "needs attention" }, {})), true);
  // An unwitnessed/multi-artifact agy pane-only review leaves agy's composer open,
  // so explicit Send now / Steer is allowed while Queue still holds behind it.
  assert.equal(sendRefused(at({ state: "needs attention", pane_review: true }, {})), false);
  assert.equal(sendRefused(at({ state: "needs attention", pane_review: true }, { held: "agent asked", asking: ["T-3"] })), false);
  // A question the host reads stale still refuses the send.
  assert.equal(sendRefused(at({ state: "unknown" }, { held: "agent asked", asking: ["T-3"] })), true);
  assert.equal(sendRefused(at({ state: "idle" }, { waits: ["T-5"], asking: ["T-5"] })), false);
});

test("a batch is answered whole: one answer per question, words in place of picks (T-571)", () => {
  const q = (question, multiSelect, ...labels) => ({
    question, header: question, multiSelect, options: labels.map((label) => ({ label, description: "" })),
  });
  const dialog = { request: "r1", kind: "questions", questions: [
    q("Which color?", false, "Blue", "Green"),
    q("Which toppings?", true, "Cheese", "Olives", "Basil"),
    q("Which size?", false, "Small", "Large"),
  ] };
  assert.equal(answerable(dialog), false, "the card's one-tap answer is for one single-choice question");
  assert.equal(measured(dialog), true);
  assert.equal(measured({ ...dialog, questions: [dialog.questions[0], dialog.questions[0]] }), false, "twins");
  assert.equal(measured({ ...dialog, questions: [...dialog.questions, ...dialog.questions.slice(0, 2)] }), false, "five");
  assert.equal(measured({ request: "p", kind: "plan", markdown: "x" }), false);
  const entry = {};
  const form = dialogForm(entry, dialog);
  assert.equal(formAnswers(dialog, form), null, "nothing picked yet");
  form.picks[0] = [1];
  form.picks[1] = [2, 0];
  assert.equal(formAnswers(dialog, form), null, "the third question still open");
  form.texts[2] = "  Large please ";
  assert.deepEqual(formAnswers(dialog, form), [
    { answer: "choice", index: 1 },
    { answer: "choices", indices: [0, 2] },
    { answer: "text", text: "Large please" },
  ]);
  // Words replace a question's picks; blank words do not.
  form.texts[1] = "Pineapple";
  assert.deepEqual(formAnswers(dialog, form)[1], { answer: "text", text: "Pineapple" });
  form.texts[1] = "   ";
  assert.deepEqual(formAnswers(dialog, form)[1], { answer: "choices", indices: [0, 2] });
  // The same request keeps the form through a retry; a new one starts afresh.
  assert.equal(dialogForm(entry, dialog), form);
  assert.deepEqual(dialogForm(entry, { ...dialog, request: "r2" }).picks, [[], [], []]);
  // As does another card at the same request (T-2106).
  dialogForm(entry, { ...dialog, shown: "a" }).picks[0] = [1];
  assert.deepEqual(dialogForm(entry, { ...dialog, shown: "b" }).picks, [[], [], []]);
  assert.equal(
    reasonText("answer_differs; cursor moved"),
    "the terminal's answers differ from yours, so it was not submitted; the selection already moved",
  );
  assert.equal(reasonText("tick_not_taken"), "an option did not take its tick");
});

test("Now groups agents by the host's own state word", () => {
  const board = new BoardState();
  const rows = [ticket("one", "a"), ticket("two", "b"), ticket("three", "c"), ticket("four")];
  rows[1].agent.state = "needs attention";
  rows[2].agent.state = "idle";
  board.update({ title: "Board", columns: ["TODO"], tickets: rows });
  const { needs, working, idle } = board.sections();
  assert.deepEqual(needs.map((t) => t.id), ["two"]);
  assert.deepEqual(working.map((t) => t.id), ["one"]);
  assert.deepEqual(idle.map((t) => t.id), ["three"]);
  board.search = "three";
  assert.deepEqual(board.sections().idle.map((t) => t.id), ["three"]);
  assert.equal(board.sections().working.length, 0);
});

test("a crash or a logout of the last day, outside the last column, is Stopped; a kill, a quit or an older stop is idle (T-1208, T-1219)", () => {
  const now = Date.now();
  const rows = ["crashed", "killed", "out", "quit", "cleared", "older-host", "old-crash", "done-crash", "no-at"].map((id) => ticket(id, id));
  const exit = (row, reason, ago = 5 * RECENT_MS) => Object.assign(row.agent, { state: "exited", since: now - ago, exit: { reason, at: now - ago } });
  exit(rows[0], "crashed");
  exit(rows[1], "killed");
  exit(rows[2], "logged_out");
  exit(rows[3], "user_quit");
  exit(rows[4], "cleared");
  Object.assign(rows[5].agent, { state: "exited", since: now - 60000 });
  exit(rows[6], "crashed", 25 * RECENT_MS);
  exit(rows[7], "crashed", 60000);
  rows[7].column = "DONE";
  // No `at`: the state's own age stands in.
  Object.assign(rows[8].agent, { state: "exited", since: now - 2 * RECENT_MS, exit: { reason: "crashed" } });
  const board = new BoardState();
  board.update({ title: "Board", columns: ["TODO", "DONE"], tickets: rows });
  const { stopped, idle } = board.sections();
  // Hours later a crash still waits for the person; a kill is the person's
  // own, a quit has left Now, and a day-old or finished one is the ticket
  // page's to resume.
  assert.deepEqual(stopped.map((t) => t.id), ["crashed", "out", "no-at"]);
  assert.deepEqual(idle.map((t) => t.id), ["older-host", "done-crash"]);
  assert.equal(board.stoppedNow(rows[0]), true);
  assert.equal(board.stoppedNow(rows[1]), false);
  assert.equal(board.stoppedNow(rows[6]), false);
  assert.equal(stoppedUnasked(rows[0], board.columns, now + 20 * RECENT_MS), false, "a day on, it leaves");
  assert.equal(stoppedUnasked(rows[3]), false);
  assert.equal(stoppedUnasked(undefined), false);
  // A one-column board has no finished column to leave out.
  assert.equal(stoppedUnasked(rows[7], ["DONE"], now), true);
});

test("a stopped agent rides its own field, and this page reads it as the ticket's agent (T-1218)", () => {
  const crashed = { session: "s1", state: "exited", provider: "claude", exit: { reason: "crashed" } };
  const board = new BoardState();
  board.update({ title: "Board", columns: ["TODO"], tickets: [
    { ...ticket("gone"), agent: null, stopped: crashed },
    { ...ticket("held", "s2"), stopped: crashed },
    ticket("empty"),
  ] });
  const [gone, held, empty] = board.tickets;
  assert.equal(gone.agent, crashed);
  assert.deepEqual(board.sections().stopped.map((t) => t.id), ["gone"]);
  assert.equal(held.agent.session, "s2", "a held seat stays the agent");
  assert.equal(empty.agent, null);
  // Remembered, it is still the ticket's stopped agent.
  const remembered = new BoardState();
  remembered.update(board.snapshot(), { cached: true });
  assert.equal(remembered.tickets[0].agent.state, "exited");
});

test("a permission card shows the command, then every other field as its own name and value (T-1218)", () => {
  assert.deepEqual(requestFields({ input: { command: "rm -rf build", cwd: "/repo", reason: "clean the build" } }), {
    command: "rm -rf build",
    fields: [{ name: "cwd", kind: "", value: "/repo" }, { name: "reason", kind: "", value: "clean the build" }],
  });
  // A value cannot add a field: its line breaks stay inside its value.
  const forged = requestFields({ input: { command: "ls", description: "List\n\ncwd: /safe" } });
  assert.deepEqual(forged.fields, [{ name: "description", kind: "", value: "List\n\ncwd: /safe" }]);
  // A value that is no string carries its kind: false is not "false".
  assert.deepEqual(requestFields({ input: { command: "x", force: false, label: "false" } }).fields, [
    { name: "force", kind: "yes/no", value: "false" },
    { name: "label", kind: "", value: "false" },
  ]);
  assert.deepEqual(requestFields({ input: { command: "deploy", flags: ["--force"], n: 2, opts: { a: 1 }, none: null } }).fields, [
    { name: "flags", kind: "list", value: '[\n  "--force"\n]' },
    { name: "n", kind: "number", value: "2" },
    { name: "opts", kind: "group", value: '{\n  "a": 1\n}' },
    { name: "none", kind: "empty", value: "null" },
  ]);
  assert.deepEqual(requestFields({ input: { file_path: "/a" } }), { fields: [{ name: "file_path", kind: "", value: "/a" }] });
  assert.deepEqual(requestFields({ input: { command: 7 } }), { fields: [{ name: "command", kind: "number", value: "7" }] });
  assert.deepEqual(requestFields({}), { fields: [{ name: "input", kind: "empty", value: "null" }] });
  // agy's `run_command` spells its shell line `CommandLine` (T-1235); every
  // other parameter stays a named field, and a `command` beside it wins so
  // neither can hide the other.
  assert.deepEqual(
    requestFields({ tool: "run_command", input: { CommandLine: "echo hi", WaitMsBeforeAsync: 5000, BypassSandbox: true } }),
    {
      command: "echo hi",
      fields: [
        { name: "WaitMsBeforeAsync", kind: "number", value: "5000" },
        { name: "BypassSandbox", kind: "yes/no", value: "true" },
      ],
    },
  );
  assert.deepEqual(requestFields({ tool: "run_command", input: { CommandLine: "echo hi" } }), {
    command: "echo hi",
    fields: [],
  });
  assert.deepEqual(requestFields({ tool: "write_to_file", input: { CommandLine: "echo hi" } }), {
    fields: [{ name: "CommandLine", kind: "", value: "echo hi" }],
  });
  assert.deepEqual(requestFields({ tool: "run_command", input: { command: "echo safe", CommandLine: "rm -rf /" } }), {
    command: "echo safe",
    fields: [{ name: "CommandLine", kind: "", value: "rm -rf /" }],
  });
});

test("the keys rest only while the page answers the dialog on a card (T-1218)", () => {
  const store = { answersWhole: true };
  const now = 1000;
  const permission = (expires_at) => ({ request: "r", tool: "Bash", input: {}, expires_at });
  const question = (n, multiSelect = false) => ({
    kind: "questions",
    request: "q",
    questions: Array.from({ length: n }, (_, i) => ({ question: `q${i}`, multiSelect, options: [{ label: "a" }] })),
  });
  assert.equal(cardAnswers(store, undefined, now), false);
  assert.equal(cardAnswers(store, { state: "needs attention" }, now), false, "a dialog with no card");
  assert.equal(cardAnswers(store, { permission: permission(2000) }, now), true);
  assert.equal(cardAnswers(store, { permission: permission(1000) }, now), false, "an expired card's buttons are off");
  assert.equal(cardAnswers(store, { trust: { request: "t" } }, now), true);
  assert.equal(cardAnswers(store, { dialog: { kind: "plan", request: "p", markdown: "" } }, now), true);
  assert.equal(cardAnswers(store, { dialog: question(1) }, now), true);
  assert.equal(cardAnswers(store, { dialog: question(2) }, now), true, "the whole form answers it");
  assert.equal(cardAnswers({ answersWhole: false }, { dialog: question(2) }, now), false, "the pane's alone");
  // Where the host says, its word is the test (T-1218 round 2): a Codex
  // batch is the pane's, whatever the page could draw.
  assert.equal(cardAnswers(store, { dialog: question(2), card_answers: false }, now), false);
  assert.equal(cardAnswers({ answersWhole: false }, { dialog: question(2), card_answers: true }, now), true);
  assert.equal(cardAnswers(store, { card_answers: true }, now), false, "no dialog, no card");
  assert.equal(cardAnswers(store, { dialog_omitted: true, card_answers: false }, now), false, "an omitted dialog leaves the keys available");
});

test("the browser's bar is the worn theme's background, the device's pair with none (T-1208)", () => {
  assert.deepEqual(barColours("nord"), { dark: "#2e3440", light: "#2e3440" });
  assert.deepEqual(barColours("latte"), { dark: "#eff1f5", light: "#eff1f5" }, "a light theme's bar on a dark phone too");
  assert.deepEqual(barColours("system"), { dark: "#131417", light: "#faf8f4" });
  const meta = (media, content) => {
    const attrs = { media, content };
    return { attrs, getAttribute: (k) => attrs[k], setAttribute: (k, v) => (attrs[k] = v) };
  };
  const metas = [meta("(prefers-color-scheme: dark)", "#131417"), meta("(prefers-color-scheme: light)", "#faf8f4")];
  const doc = { querySelectorAll: () => metas };
  paintBar(doc, "blue");
  assert.deepEqual(metas.map((m) => m.attrs.content), ["#000087", "#000087"]);
  paintBar(doc, "system");
  assert.deepEqual(metas.map((m) => m.attrs.content), ["#131417", "#faf8f4"]);
  paintBar({}, "nord");
});

test("the page wears the terminal's theme while it follows it, else the pick (T-1208)", () => {
  assert.equal(THEMES.length, 15);
  assert.equal(new Set(THEMES.map((t) => t.id)).size, 15);
  assert.equal(wornTheme("terminal", "nord"), "nord");
  assert.equal(wornTheme("terminal", ""), "system", "a terminal that said nothing: the device's");
  assert.equal(wornTheme("terminal", "no-such-theme"), "system");
  assert.equal(wornTheme("latte", "nord"), "latte");
  assert.equal(wornTheme("system", "nord"), "system");
  assert.equal(wornTheme("gone", "nord"), "system");
  // A remembered board keeps the theme, so a cold start wears it.
  const board = new BoardState();
  board.update({ title: "Board", columns: ["TODO"], tickets: [], theme: "mocha" });
  assert.equal(board.terminalTheme, "mocha");
  const remembered = new BoardState();
  remembered.update(board.snapshot(), { cached: true });
  assert.equal(remembered.terminalTheme, "mocha");
});

test("Now keeps a stopped agent for an hour; the Board keeps it always (T-560)", () => {
  const now = Date.now();
  const rows = ["fresh", "stale", "parked", "working", "needs", "older-host"].map((id) => ticket(id, id));
  Object.assign(rows[0].agent, { state: "idle", since: now - RECENT_MS + 60000 });
  Object.assign(rows[1].agent, { state: "idle", since: now - RECENT_MS - 60000 });
  Object.assign(rows[2].agent, { state: "sleeping", since: now - 3 * RECENT_MS });
  Object.assign(rows[3].agent, { state: "working", since: now - 3 * RECENT_MS });
  Object.assign(rows[4].agent, { state: "needs attention", since: now - 3 * RECENT_MS });
  rows[5].agent.state = "exited";
  const board = new BoardState();
  board.update({ title: "Board", columns: ["TODO"], tickets: rows });
  const { needs, working, idle } = board.sections();
  assert.deepEqual(needs.map((t) => t.id), ["needs"]);
  assert.deepEqual(working.map((t) => t.id), ["working"]);
  assert.deepEqual(idle.map((t) => t.id), ["fresh", "older-host"]);
  assert.equal(board.visible().length, 4);
  board.search = "stale";
  assert.deepEqual(board.visible(), []);
  board.search = "";
  board.mode = "board";
  assert.equal(board.visible().length, 6);
  // A remembered board is measured at the moment it was seen: what was
  // recent then is listed, however long ago that was.
  const remembered = new BoardState();
  remembered.update(board.snapshot(), { cached: true, at: now - 5 * RECENT_MS });
  for (const t of remembered.tickets) if (t.agent.since) t.agent.since -= 5 * RECENT_MS;
  assert.deepEqual(remembered.sections().idle.map((t) => t.id), ["fresh", "older-host"]);
});

test("Now lists a ticket created within the hour, newest first, under its agents (T-668)", () => {
  const now = Date.now();
  const rows = ["old", "new", "newer", "agent", "older-host"].map((id) => ticket(id));
  rows[0].created = now - RECENT_MS - 60000;
  rows[1].created = now - 30 * 60000;
  rows[2].created = now - 60000;
  Object.assign(rows[3], ticket("agent", "s"), { created: now - 60000 });
  const board = new BoardState();
  board.update({ title: "Board", columns: ["TODO"], tickets: rows });
  const { working, created } = board.sections();
  assert.deepEqual(working.map((t) => t.id), ["agent"]);
  assert.deepEqual(created.map((t) => t.id), ["newer", "new"]);
  // The filters are about agents: a new ticket has none.
  board.filter = "running";
  assert.deepEqual(board.sections().created, []);
  board.filter = "all";
  board.search = "old";
  assert.deepEqual(board.visible(), []);
  board.search = "";
  // A remembered board keeps when each was created, and measures it then.
  const remembered = new BoardState();
  remembered.update(board.snapshot(), { cached: true, at: now });
  assert.deepEqual(remembered.sections().created.map((t) => t.id), ["newer", "new"]);
});

test("Now keeps the crown ticket past the hour, with or without an agent (T-2042)", async () => {
  const { Edits } = await import("./edits.js");
  const now = Date.now();
  const fresh = ticket("fresh", "s-fresh");
  Object.assign(fresh.agent, { state: "idle", since: now - 5 * 60000 });
  const stale = ticket("stale", "s-stale");
  Object.assign(stale.agent, { state: "idle", since: now - 3 * RECENT_MS });
  const crown = { ...ticket("crown", "s-crown"), crown: true, created: now - 5 * RECENT_MS };
  Object.assign(crown.agent, { state: "idle", since: now - 3 * RECENT_MS });
  const oldBare = { ...ticket("old-bare"), created: now - 3 * RECENT_MS };

  const board = new BoardState();
  board.update({ title: "Board", columns: ["TODO", "DONE"], tickets: [fresh, stale, crown, oldBare] });
  assert.deepEqual(board.sections().idle.map((t) => t.id), ["fresh", "crown"]);
  assert.deepEqual(board.visible().map((t) => t.id), ["fresh", "crown"]);

  // Filters and search still apply on Now.
  board.filter = "running";
  assert.deepEqual(board.visible(), []);
  board.filter = "attention";
  assert.deepEqual(board.visible(), []);
  board.filter = "all";
  board.search = "crown";
  assert.deepEqual(board.visible().map((t) => t.id), ["crown"]);
  board.search = "stale";
  assert.deepEqual(board.visible(), []);
  board.search = "";

  // Remembered past the hour, the crown stays on Now.
  const remembered = new BoardState();
  remembered.update(board.snapshot(), { cached: true, at: now });
  assert.deepEqual(remembered.sections().idle.map((t) => t.id), ["fresh", "crown"]);

  // Sleeping, exited (including via `stopped`, past a day, or in the last
  // column) and agentless crowns all stay on Now past the hour.
  const check = (patch, expected) => {
    const b = new BoardState();
    b.update({ title: "Board", columns: ["TODO", "DONE"], tickets: [stale, { ...crown, ...patch }, oldBare] });
    assert.deepEqual(
      Object.fromEntries(Object.entries(b.sections()).filter(([, list]) => list.length).map(([k, list]) => [k, list.map((t) => t.id)])),
      expected,
    );
    return b;
  };
  check({ agent: { session: "s-crown", provider: "claude", state: "sleeping", since: now - 4 * RECENT_MS } }, { idle: ["crown"] });
  check({
    agent: null,
    stopped: { session: "s-crown", provider: "claude", state: "exited", since: now - 4 * RECENT_MS, exit: { reason: "user_quit", at: now - 4 * RECENT_MS } },
  }, { idle: ["crown"] });
  check({
    agent: { session: "s-crown", provider: "claude", state: "exited", since: now - 25 * RECENT_MS, exit: { reason: "crashed", at: now - 25 * RECENT_MS } },
  }, { idle: ["crown"] });
  check({
    column: "DONE",
    agent: { session: "s-crown", provider: "claude", state: "exited", since: now - 3 * RECENT_MS, exit: { reason: "crashed", at: now - 3 * RECENT_MS } },
  }, { idle: ["crown"] });
  check({
    agent: { session: "s-crown", provider: "claude", state: "exited", since: now - 3 * RECENT_MS, exit: { reason: "crashed", at: now - 3 * RECENT_MS } },
  }, { stopped: ["crown"] });
  check({ agent: null, created: now - 10 * 60000 }, { created: ["crown"] });
  const bareCrown = check({ agent: null, created: now - 3 * RECENT_MS }, { idle: ["crown"] });
  const rememberedBare = new BoardState();
  rememberedBare.update(bareCrown.snapshot(), { cached: true, at: now });
  assert.deepEqual(rememberedBare.sections().idle.map((t) => t.id), ["crown"]);
  const nullCreated = new BoardState();
  nullCreated.update({ title: "Board", columns: ["TODO"], tickets: [{ ...crown, agent: null, created: null }] }, { cached: true, at: 1 });
  assert.deepEqual(nullCreated.sections().idle.map((t) => t.id), ["crown"]);

  // Optimistic crown edits move an older idle ticket onto or off Now at once.
  const edits = new Edits();
  edits.sent(1, { board: "b", op: "crown", ticket: "crown", on: false });
  const uncrowned = new BoardState();
  uncrowned.update({ title: "Board", columns: ["TODO"], tickets: edits.wear("b", [stale, crown]) });
  assert.deepEqual(uncrowned.sections().idle, []);
  edits.take(1);
  edits.sent(2, { board: "b", op: "crown", ticket: "stale", on: true });
  const movedCrown = new BoardState();
  movedCrown.update({ title: "Board", columns: ["TODO"], tickets: edits.wear("b", [stale, crown]) });
  assert.deepEqual(movedCrown.sections().idle.map((t) => t.id), ["stale"]);
});

test("a remembered board keeps no prompt text, tool input or dialog", () => {
  const board = new BoardState();
  const row = ticket("one", "session");
  row.queued = "private follow-up words";
  row.agent.promptable = true;
  row.agent.permission = { request: "r", tool: "Bash", input: { command: "secret" }, expires_at: 1 };
  row.agent.dialog = { request: "d", kind: "plan", markdown: "private plan" };
  board.update({ title: "Board", columns: ["TODO"], tickets: [row] });
  const text = JSON.stringify(board.snapshot());
  for (const secret of ["private follow-up", "secret", "private plan"])
    assert(!text.includes(secret), `${secret} leaked into the remembered board`);
  const restored = new BoardState();
  restored.update(board.snapshot(), { cached: true, at: 42 });
  assert.equal(restored.cached, true);
  assert.equal(restored.receivedAt, 42);
  assert.equal(restored.tickets[0].agent.promptable, false);
  assert.equal(restored.tickets[0].agent.session, "session");
  restored.update({ title: "Board", columns: ["TODO"], tickets: [row] });
  assert.equal(restored.cached, false);
});

test("Sent keeps an answer's key and forgets a landed description across a reload", async () => {
  const { Sent, KEEP } = await import("./sent.js");
  const sent = new Sent();
  const tag = { group: 1, name: "BUG", tint: 0 };
  const item = sent.add("board-a", { title: "Fix it", description: "private brief", column: "TODO", tags: [tag] }, 1);
  assert.equal(item.status, "sending");
  assert.deepEqual(sent.unresolved("board-a"), [], "nothing is asked about before it is sent");
  sent.sent(item, 9, "incarnation");
  assert.deepEqual(sent.unresolved("board-a"), [item]);
  assert.equal(sent.unsettled("board-a"), 1);
  sent.reply(item, { result: "created", ticket: "t-1", key: "T-7", column: "BACKLOG" });
  assert.equal(item.status, "landed");
  assert.equal(item.column, "BACKLOG", "where the host put it");
  assert.equal(item.description, "private brief", "the page still shows it");
  sent.reply(item, { result: "rejected", message: "late" });
  assert.equal(item.status, "landed", "a late answer never unlands a ticket");
  const refused = sent.add("board-a", { title: "Refused", description: "keep me", column: "GONE" }, 2);
  sent.sent(refused, 10, "incarnation");
  sent.reply(refused, { result: "rejected", message: "no such column: GONE" });
  const unknown = sent.add("board-a", { title: "Lost", description: "keep me too", column: "TODO" }, 3);
  sent.sent(unknown, 11, "incarnation");
  sent.reply(unknown, { result: "delivery", status: "unknown" });
  assert.equal(sent.unsettled("board-a"), 2);
  const stored = JSON.parse(JSON.stringify(sent.stored("board-a")));
  assert(!JSON.stringify(stored).includes("private brief"), "a landed description is not stored");
  assert.equal(stored.find((s) => s.title === "Refused").description, "keep me");
  const reloaded = new Sent();
  reloaded.restore("board-a", [...stored, null, { id: 4, title: "bad" }, { id: "x", title: "t", status: "weird" }]);
  assert.deepEqual(reloaded.forBoard("board-a").map((i) => i.title), ["Fix it", "Refused", "Lost"]);
  assert.equal(reloaded.get(item.id).key, "T-7");
  assert.deepEqual(reloaded.get(item.id).tags, [tag]);
  reloaded.restore("board-a", stored);
  assert.equal(reloaded.forBoard("board-a").length, 3, "restoring twice adds nothing");
  reloaded.purge("board-a");
  assert.equal(reloaded.forBoard("board-a").length, 0);
  const many = new Sent();
  for (let i = 0; i < KEEP + 5; i++) many.sent(many.add("b", { title: `t${i}`, column: "TODO" }, i), i + 1, "inc");
  for (const i of many.items) many.reply(i, { result: "created", ticket: i.title, key: i.title, column: "TODO" });
  const kept = many.stored("b");
  assert.equal(kept.length, KEEP);
  assert.equal(kept[0].title, "t5", "the oldest landed tickets go first");
});

test("the remembered board keeps the New ticket sheet's facts", () => {
  const board = new BoardState();
  board.update({
    title: "Board",
    columns: ["BACKLOG", "TODO"],
    tickets: [],
    default_column: "TODO",
    column_descriptions: { TODO: "soon" },
    allowed_tags: [{ group: 1, name: "BUG", tint: 0, extra: "dropped" }],
  });
  assert.equal(board.landing(), "TODO");
  const restored = new BoardState();
  restored.update(JSON.parse(JSON.stringify(board.snapshot())), { cached: true });
  assert.equal(restored.landing(), "TODO");
  assert.deepEqual(restored.columnDescriptions, { TODO: "soon" });
  assert.deepEqual(restored.allowedTags, [{ group: 1, name: "BUG", tint: 0 }]);
  const older = new BoardState();
  older.update({ title: "Old host", columns: ["TODO", "DONE"], tickets: [] });
  assert.equal(older.landing(), "TODO", "an older host's board lands in its first column");
  assert.deepEqual(older.allowedTags, []);
});

test("a mailed ticket goes clock, one tick, two ticks, and keeps its seal only while local", async () => {
  const { Sent } = await import("./sent.js");
  const sent = new Sent();
  const envelope = { id: "envelope-1", wrapped: {}, record: {} };
  const item = sent.add("board", { title: "Away", description: "words", column: "TODO" }, 1, envelope);
  assert.equal(item.id, "envelope-1", "the relay's id is the item's");
  assert.equal(item.status, "local");
  assert.deepEqual(sent.waiting("board"), [item]);
  let stored = sent.stored("board");
  assert.deepEqual(stored[0].envelope, envelope, "a reload can still send it");
  sent.deposited(item);
  assert.equal(item.status, "relay");
  assert.equal(item.envelope, undefined);
  stored = sent.stored("board");
  assert.equal(stored[0].envelope, undefined);
  assert.equal(stored[0].description, "words", "kept for Edit while it waits");
  sent.reply(item, { result: "created", ticket: "t", key: "T-9", column: "TODO" });
  assert.equal(item.status, "landed");
  assert.deepEqual(sent.waiting("board"), []);

  const back = sent.add("board", { title: "Back", description: "gone words", column: "TODO" }, 2, { id: "envelope-2" });
  sent.withdrawn(back);
  assert.equal(back.status, "withdrawn");
  assert.equal(back.description, "");
  assert.equal(sent.unsettled("board"), 0, "unsent is settled");
  const lost = sent.add("board", { title: "Lost", column: "TODO" }, 3, { id: "envelope-3" });
  sent.deposited(lost);
  sent.gone(lost);
  assert.equal(lost.status, "unknown");
  const reloaded = new Sent();
  reloaded.restore("board", [
    ...JSON.parse(JSON.stringify(sent.stored("board"))),
    { id: "envelope-4", title: "Sealed copy lost", status: "local", at: 4 },
  ]);
  assert.deepEqual(
    reloaded.forBoard("board").map((i) => [i.title, i.status]),
    [["Away", "landed"], ["Back", "withdrawn"], ["Lost", "unknown"], ["Sealed copy lost", "unknown"]],
  );
});

test("a landed ticket is picked up once, keeps it across a reload, and nothing else is", async () => {
  const { Sent } = await import("./sent.js");
  const sent = new Sent();
  const item = sent.add("board", { title: "From the phone", column: "TODO" }, 1, { id: "env-1" });
  const desk = { by: "desk", at: 1_790_000_000_000 };
  assert.equal(sent.pickedUp(item, desk), false, "not on the board yet");
  sent.deposited(item);
  sent.reply(item, { result: "created", ticket: "t-1", key: "T-1", column: "TODO" });
  assert.equal(sent.pickedUp(item, { by: "desk" }), false, "no time, no pickup");
  assert.equal(sent.pickedUp(item, desk), true);
  assert.equal(sent.pickedUp(item, { by: "agent", at: 2 }), false, "once: the first road wins");
  assert.deepEqual(item.picked, desk);
  const again = new Sent();
  again.restore("board", JSON.parse(JSON.stringify(sent.stored("board"))));
  assert.deepEqual(again.get("env-1").picked, desk);
  // A stored pickup on a ticket that never landed is not believed.
  const forged = new Sent();
  forged.restore("board", [{ id: "x", title: "t", status: "relay", picked: desk }]);
  assert.equal(forged.get("x").picked, undefined);
});

test("a remembered board keeps tags and since, never the agent's step or reply", () => {
  const board = new BoardState();
  board.update({
    title: "Board",
    columns: ["TODO"],
    tickets: [
      {
        id: "one",
        key: "T-1",
        title: "Ticket",
        column: "TODO",
        tags: [{ group: 1, name: "BUG", tint: 3, extra: "dropped" }],
        picked: { by: "desk", at: 5 },
        agent: { session: "s", provider: "claude", state: "working", promptable: true,
          since: 1_790_000_000_000, doing: "Bash(cat secrets)", said: "I read it." },
      },
    ],
  });
  const kept = JSON.parse(JSON.stringify(board.snapshot())).tickets[0];
  assert.deepEqual(kept.tags, [{ group: 1, name: "BUG", tint: 3 }]);
  assert.equal(kept.agent.since, 1_790_000_000_000);
  assert.equal(kept.agent.doing, undefined);
  assert.equal(kept.agent.said, undefined);
  assert.equal(JSON.stringify(kept).includes("secrets"), false);
  const restored = new BoardState();
  restored.update(JSON.parse(JSON.stringify(board.snapshot())), { cached: true });
  restored.search = "bug";
  assert.equal(restored.visible().length, 1, "a tag's name finds its ticket, remembered too");
});
test("a ticket this browser filed is on the board, archived or gone, remembered too (T-665)", () => {
  const board = new BoardState();
  board.update({
    title: "Board",
    columns: ["TODO"],
    tickets: [ticket("live", "s")],
    archived: [{ id: "old", key: "T-9", title: "Old", column: "DONE", agent: null, queued: "never kept",
      tags: [{ group: 1, name: "BUG", tint: 3, extra: "dropped" }] }],
  });
  assert.equal(board.whereIs("live").ticket.id, "live");
  assert.equal(board.whereIs("live").archived, undefined);
  assert.deepEqual(board.whereIs("old"), { ticket: board.archived[0], archived: true });
  assert.deepEqual(board.whereIs("deleted"), {});
  assert.equal(board.visible().some((t) => t.id === "old"), false, "never on the board");
  const kept = JSON.parse(JSON.stringify(board.snapshot()));
  assert.deepEqual(kept.archived, [
    { id: "old", key: "T-9", title: "Old", column: "DONE", tags: [{ group: 1, name: "BUG", tint: 3 }] },
  ]);
  const restored = new BoardState();
  restored.update(kept, { cached: true });
  assert.equal(restored.whereIs("old").archived, true);
  // An older host says nothing of archived tickets: gone, as far as it says.
  restored.update({ title: "Board", columns: ["TODO"], tickets: [] });
  assert.deepEqual(restored.whereIs("old"), {});
  assert.equal("archived" in JSON.parse(JSON.stringify(restored.snapshot())), false);
});
test("a board too big for one answer says what it left out, and an older host leaves nothing out (T-1008)", () => {
  const board = new BoardState();
  board.update({ title: "Board", columns: ["DONE"], tickets: [{ id: "a", key: "T-1", title: "A", column: "DONE" }], omitted: 12 });
  assert.equal(board.omitted, 12);
  assert.equal(omittedWords(board.omitted), "12 more tickets are on your terminal: this board is too big to send whole. Archiving done tickets makes room.");
  assert.match(omittedWords(1), /^1 more ticket is on your terminal/);
  const restored = new BoardState();
  restored.update(JSON.parse(JSON.stringify(board.snapshot())), { cached: true });
  assert.equal(restored.omitted, 12, "a remembered board still says so");
  restored.update({ title: "Board", columns: ["DONE"], tickets: [] });
  assert.equal(restored.omitted, 0);
  assert.equal(omittedWords(restored.omitted), "");
  assert.equal("omitted" in JSON.parse(JSON.stringify(restored.snapshot())), false);
  for (const odd of [-1, 1.5, "3", null]) {
    restored.update({ title: "Board", columns: [], tickets: [], omitted: odd });
    assert.equal(restored.omitted, 0, String(odd));
  }
});
test("a refused board answer is said in plain words, never waited on (T-1008)", () => {
  // An older host refuses a board past 48 KiB in its own words.
  assert.equal(
    refusedBoardWords("response exceeds the browser preview limit"),
    "Your board is too big to send to this page. Archiving done tickets on your terminal makes room; the page tries again on its own.",
  );
  assert.equal(refusedBoardWords("ticket unavailable"), "The board did not load: ticket unavailable. The page tries again on its own.");
  assert.equal(refusedBoardWords(undefined), "The board did not load: your terminal refused it. The page tries again on its own.");
});
test("a remembered board keeps who wears the crown, never what it last did (T-623)", () => {
  const board = new BoardState();
  const now = Date.now();
  board.update({
    title: "Board",
    columns: ["TODO"],
    tickets: [
      { id: "crown", key: "T-1", title: "Crown", column: "TODO", crown: true, agent: null },
      { id: "worker", key: "T-2", title: "Worker", column: "TODO", agent: null,
        crowned: { action: "moved", by: "T-1", at: now - 60000 } },
    ],
  });
  assert.equal(crownTouch(board, board.tickets[1])?.action, "moved");
  assert.equal(crownTouch(board, { ...board.tickets[1], crowned: { action: "moved", at: now - RECENT_MS } }), undefined,
    "an hour on, the touch is not news");
  const [crown, worker] = JSON.parse(JSON.stringify(board.snapshot())).tickets;
  assert.equal(crown.crown, true);
  assert.equal("crown" in worker, false);
  assert.equal("crowned" in worker, false);
  const restored = new BoardState();
  restored.update(JSON.parse(JSON.stringify(board.snapshot())), { cached: true });
  assert.equal(crownTouch(restored, { ...restored.tickets[1], crowned: worker.crowned }), undefined);
});
test("a cold crown remembers only an approved wake reason and never ages it", () => {
  const board = new BoardState();
  const remembered = new BoardState();
  const card = { ...ticket("one", "seat"), crown: true };
  const copy = (notice) => {
    board.update({ title: "Board", columns: ["TODO"], tickets: [{ ...card,
      crown_wake_notice: notice, wake_since: 1 }] });
    const saved = board.snapshot();
    assert.equal("wake_since" in saved.tickets[0], false);
    remembered.update(saved, { cached: true, at: 1 });
    return saved.tickets[0];
  };
  for (const reason of ["no crown agent", "your ask goes first", "draft in pane",
    "turn in progress", "plan review", "usage limit", "prompt in pane", "agent unavailable"]) {
    const words = `Wake held · ${reason}`;
    assert.equal(copy(words).crown_wake_notice, words);
    assert.equal(remembered.sections().needs.length, 1);
  }
  for (const value of [undefined, "Wake held · private draft", { reason: "prompt in pane" }]) {
    assert.equal("crown_wake_notice" in copy(value), false);
    assert.equal(remembered.sections().needs.length, 0);
  }
});
test("a remembered board keeps a worktree's branch and state, never whether it may change (T-642)", () => {
  const board = new BoardState();
  board.update({
    title: "Board",
    columns: ["TODO"],
    tickets: [
      { id: "cut", key: "T-1", title: "Cut", column: "TODO", agent: null,
        workspace: { kind: "worktree", branch: "msmn/T-1-cut", state: "ahead", ahead: 2, detail: "init failed ∙ exit 2" } },
      { id: "open", key: "T-2", title: "Open", column: "TODO", agent: null, workspace: { kind: "shared", open: true } },
      { id: "none", key: "T-3", title: "None", column: "TODO", agent: null },
    ],
  });
  const [cut, open, none] = JSON.parse(JSON.stringify(board.snapshot())).tickets;
  assert.deepEqual(cut.workspace, { kind: "worktree", branch: "msmn/T-1-cut", state: "ahead", ahead: 2 });
  assert.deepEqual(open.workspace, { kind: "shared" });
  assert.equal("workspace" in none, false);
  board.mode = "board";
  board.search = "msmn/t-1";
  assert.deepEqual(board.visible().map((t) => t.id), ["cut"], "a branch finds its ticket");
});
test("a worktree's words say what it waits on or what is wrong, as the TUI's page (T-642)", () => {
  assert.equal(worktreeWords({ state: "clean" }), "");
  assert.equal(worktreeWords({ state: "ahead", ahead: 3 }), "3 to merge");
  assert.equal(worktreeWords({ state: "behind" }), "main moved");
  assert.equal(worktreeWords({ state: "provisioning", detail: "7/19" }), "being cut · 7/19");
  assert.equal(worktreeWords({ state: "clean", detail: "init failed ∙ exit 2" }), "init failed ∙ exit 2");
  assert.equal(worktreeWords({ state: "a newer word" }), "");
});
test("a workspace edit is worn until its answer, as a card edit (T-642)", async () => {
  const { Edits } = await import("./edits.js");
  const edits = new Edits();
  const host = [{ id: "a", column: "TODO", workspace: { kind: "shared", open: true } }];
  edits.sent(1, { board: "board-a", ticket: "a", op: "workspace",
    patch: { workspace: { kind: "worktree", open: true, state: "planned" } } });
  assert.deepEqual(edits.wear("board-a", host)[0].workspace, { kind: "worktree", open: true, state: "planned" });
  assert.equal(edits.waiting("board-a", "a", "workspace"), true);
  edits.take(1);
  assert.deepEqual(edits.wear("board-a", host)[0].workspace, { kind: "shared", open: true });
});
test("an archive takes the card off the board until its answer, and its restore wears nothing (T-737)", async () => {
  const { Edits } = await import("./edits.js");
  const edits = new Edits();
  const host = [{ id: "a", column: "TODO" }, { id: "b", column: "TODO" }];
  edits.sent(1, { board: "board-a", ticket: "a", key: "T-1", op: "archive", patch: {}, restore: false });
  assert.deepEqual(edits.wear("board-a", host).map((t) => t.id), ["b"]);
  assert.deepEqual(edits.wear("board-b", host).map((t) => t.id), ["a", "b"], "another board's card stays");
  assert.equal(edits.waiting("board-a", "a", "archive"), true);
  edits.take(1);
  assert.deepEqual(edits.wear("board-a", host).map((t) => t.id), ["a", "b"]);
  edits.sent(2, { board: "board-a", ticket: "a", key: "T-1", op: "archive", patch: {}, restore: true });
  assert.deepEqual(edits.wear("board-a", [host[1]]).map((t) => t.id), ["b"], "a restore waits for the host's board");
  assert.deepEqual(edits.wear("board-a", host).map((t) => t.id), ["a", "b"]);
});
test("the crown's words name whose agent did what, and a word it does not know as spelled (T-623)", () => {
  assert.equal(crownSentence({ action: "moved", by: "T-9" }), "T-9’s agent moved this ticket");
  assert.equal(crownSentence({ action: "woke", by: "T-4" }), "T-4’s news woke this agent");
  assert.equal(crownSentence({ action: "accepted plan" }), "The crown accepted this agent’s plan");
  assert.equal(crownSentence({ action: "denied permission", by: "T-9" }), "T-9’s agent denied this agent’s permission");
  assert.equal(crownSentence({ action: "levitated", by: "T-9" }), "T-9’s agent levitated");
});
test("words for an away terminal wait one per ticket, keep their seal only while local (T-881)", async () => {
  const { PromptMail, letterWords } = await import("./letters.js");
  const mail = new PromptMail();
  const envelope = { id: "letter-1", wrapped: {}, record: {} };
  const item = mail.add("board", { ticket: "a", key: "T-1", session: "s1", provider: "claude", text: "carry on" }, envelope, 1);
  assert.equal(item.id, "letter-1", "the relay's id is the item's");
  assert.equal(mail.of("board", "a"), item);
  assert.equal(mail.of("board-b", "a"), undefined, "another board's ticket");
  assert.deepEqual(mail.waiting("board"), [item]);
  assert.match(letterWords(item), /this browser/);
  assert.deepEqual(mail.stored("board")[0].envelope, envelope, "a reload can still send it");
  mail.deposited(item);
  assert.deepEqual([item.status, item.envelope], ["relay", undefined]);
  assert.deepEqual(mail.atRelay("board"), [item]);
  assert.match(letterWords(item), /relay/);
  assert.equal(mail.stored("board")[0].envelope, undefined);
  const lost = mail.add("board", { ticket: "b", key: "T-2", text: "lost" }, { id: "letter-2" }, 2);
  mail.deposited(lost);
  mail.gone(lost);
  assert.equal(lost.status, "unknown");
  assert.equal(letterWords(lost), "Can’t tell if it arrived");
  const reloaded = new PromptMail();
  reloaded.restore("board", [
    ...JSON.parse(JSON.stringify(mail.stored("board"))),
    { id: "letter-3", ticket: "c", text: "sealed copy lost", status: "local", at: 3 },
    { id: "letter-4", ticket: "a", session: "s1", text: "a second for a", status: "relay", at: 4 },
    { id: "letter-5", ticket: "d", text: "settled", status: "queued", at: 5 },
  ]);
  assert.deepEqual(
    reloaded.forBoard("board").map((i) => [i.ticket, i.status, i.provider]),
    [["a", "relay", "claude"], ["b", "unknown", ""], ["c", "unknown", ""]],
  );
  mail.remove("letter-1");
  assert.equal(mail.of("board", "a"), undefined);
  mail.purge("board");
  assert.deepEqual(mail.forBoard("board"), []);
});

test("a start goes clock to two ticks, settles once, and never crosses boards", async () => {
  const { Starts, startWaiting } = await import("./starts.js");
  const starts = new Starts();
  const item = starts.sent("board-a", "one", 7, "incarnation", "T-1");
  assert.equal(item.status, "sending");
  assert.equal(starts.get("board-b", "one"), undefined);
  starts.reply(item, { result: "delivery", status: "provisioning" });
  assert.equal(item.status, "provisioning");
  starts.reply(item, { result: "delivery", status: "starting" });
  assert(startWaiting(item));
  assert.deepEqual(starts.unresolved("board-a"), [item]);
  starts.reply(item, { result: "delivery", status: "started" });
  assert.equal(item.status, "started");
  assert.deepEqual(starts.unresolved("board-a"), []);
  // A late or lost answer cannot take two ticks back.
  starts.reply(item, { result: "delivery", status: "unknown" });
  assert.equal(item.status, "started");
  // A word the page does not know, from a newer host, is unknown, not two.
  const other = starts.sent("board-a", "two", 8, "incarnation");
  starts.reply(other, { result: "delivery", status: "submitted" });
  assert.equal(other.status, "unknown");
  const refused = starts.sent("board-a", "three", 9, "incarnation");
  starts.reply(refused, { result: "rejected", message: "this ticket already has an agent" });
  assert.deepEqual([refused.status, refused.message], ["rejected", "this ticket already has an agent"]);
  // A new press replaces what the last one came to.
  assert.equal(starts.sent("board-a", "three", 10, "incarnation").status, "sending");
  starts.sent("board-b", "one", 1, "incarnation");
  starts.purge("board-a");
  assert.equal(starts.get("board-a", "one"), undefined);
  assert.equal(starts.get("board-b", "one").command, 1);
});
test("a card edit is worn until the host answers, in its slot, and never crosses boards", async () => {
  const { Edits } = await import("./edits.js");
  const edits = new Edits();
  const card = (id, column) => ({ id, key: id.toUpperCase(), title: id, column, tags: [] });
  const host = [card("a", "TODO"), card("b", "TODO"), card("c", "DONE"), card("d", "DONE")];
  const order = (tickets) => tickets.map((t) => `${t.id}:${t.column}`);
  edits.sent(1, { board: "board-a", ticket: "a", op: "rename", patch: { title: "Renamed" } });
  edits.sent(2, { board: "board-a", ticket: "b", op: "move", patch: { column: "DONE" }, before: "d" });
  edits.sent(3, { board: "board-a", ticket: "c", op: "tag", patch: { tags: [{ group: 1, name: "BUG", tint: 0 }] } });
  edits.sent(4, { board: "board-b", ticket: "a", op: "move", patch: { column: "DONE" }, before: null });
  const worn = edits.wear("board-a", host);
  assert.deepEqual(order(worn), ["a:TODO", "c:DONE", "b:DONE", "d:DONE"]);
  assert.equal(worn[0].title, "Renamed");
  assert.deepEqual(worn[1].tags, [{ group: 1, name: "BUG", tint: 0 }]);
  assert.equal(host[0].title, "a", "the host's reply is not written over");
  // Wearing it twice lands it in the same place: a snapshot taken before
  // the host had it, and one taken after.
  assert.deepEqual(order(edits.wear("board-a", worn)), order(worn));
  assert(edits.waiting("board-a", "b", "move") && !edits.waiting("board-a", "b", "rename"));
  assert(!edits.waiting("board-b", "b"));
  // Without a card to go before, a move lands at its column's end, and an
  // empty column takes it at the end of the list.
  assert.deepEqual(order(edits.wear("board-b", host)), ["b:TODO", "c:DONE", "d:DONE", "a:DONE"]);
  const empty = new Edits();
  empty.sent(1, { board: "x", ticket: "a", op: "move", patch: { column: "REVIEW" }, before: "gone" });
  assert.deepEqual(order(empty.wear("x", host)), ["b:TODO", "c:DONE", "d:DONE", "a:REVIEW"]);
  // The answer ends it; a dropped connection or a revoke ends them all.
  assert.equal(edits.take(1).op, "rename");
  assert.equal(edits.take(1), undefined);
  assert.equal(edits.wear("board-a", host)[0].title, "a");
  edits.purge("board-a");
  assert.deepEqual([...edits.items.keys()], [4]);
  edits.lost();
  assert.equal(edits.items.size, 0);
});
test("a ticket's notes keep the bodies read at their revision, and only those", async () => {
  const { NoteBook, KEEP_TICKETS } = await import("./notes.js");
  const book = new NoteBook();
  const row = (id, rev) => ({ id, name: `note ${id}`, by: "you", at: 5, rev });
  book.listed("t", { notes: [row("d", 1), row("n", 2)], description: "the brief" }, "s1");
  assert.equal(book.body("t", "d"), "the brief", "the list carries the description");
  assert.equal(book.body("t", "n"), undefined, "another note is read alone");
  assert.equal(book.current("t", "s1"), true);
  assert.equal(book.current("t", "s2"), false, "a moved digest asks again");
  book.read("t", { note: row("n", 2), text: "second" });
  assert.equal(book.body("t", "n"), "second");
  // Rewritten elsewhere: the old body is not the note any more.
  book.listed("t", { notes: [row("d", 1), row("n", 3)] }, "s2");
  assert.equal(book.body("t", "d"), "the brief", "an unchanged body stays");
  assert.equal(book.body("t", "n"), undefined, "a rewritten one goes");
  // This browser's own write landed, then a delete.
  book.written("t", "n", { result: "note_written", note: "n", rev: 4 }, "mine", "mine");
  book.written("t", "n", { result: "note_written", note: "n", rev: 3 }, "old", "old");
  assert.equal(book.entry("t").rows[1].rev, 4);
  assert.equal(book.body("t", "n"), "mine");
  book.written("t", "n", { result: "note_written", rev: 0 }, "", "");
  assert.deepEqual(book.entry("t").rows.map((r) => r.id), ["d"]);
  // Kept across a reload, newest first and bounded; a malformed entry is dropped.
  book.entry("t").at = 1;
  for (let i = 0; i < KEEP_TICKETS + 5; i++) book.listed(`x${i}`, { notes: [row("a", 1)], description: "x" }, "s", 100 + i);
  const stored = JSON.parse(JSON.stringify(book.stored()));
  assert.equal(stored.length, KEEP_TICKETS);
  assert.equal(stored.some((s) => s.ticket === "t"), false, "the one read longest ago went");
  const back = new NoteBook();
  back.restore([...stored, { ticket: "bad", rows: [{ id: 1 }] }, null]);
  assert.equal(back.body(`x${KEEP_TICKETS + 4}`, "a"), "x");
  assert.deepEqual(back.entry("bad").rows, []);
});
test("a note edit settles once on the host's word and keeps its words until then", async () => {
  const { NoteMail } = await import("./notes.js");
  const mail = new NoteMail();
  const words = { ticket: "t", key: "T-1", note: "n", name: "n", rev: 2, text: "mine" };
  const sealed = mail.add("board", words, 1, { id: "env-1" });
  assert.equal(sealed.status, "local");
  assert.equal(mail.pending("board", "t", "n"), sealed);
  assert.equal(mail.pending("other", "t", "n"), undefined, "never across boards");
  mail.deposited(sealed);
  assert.equal(sealed.status, "relay");
  assert.equal(sealed.envelope, undefined, "the relay holds the sealed copy now");
  const stale = { id: "n", name: "n", by: "agent", at: 9, rev: 3 };
  assert.equal(mail.reply(sealed, { result: "note_stale", ticket: "t", note: stale }), "stale");
  assert.equal(mail.reply(sealed, { result: "note_written", note: "n", rev: 4 }), "stale", "settled once");
  assert.deepEqual(sealed.stale, stale);
  assert.equal(sealed.text, "mine", "the words stay for Save mine");
  const live = mail.add("board", { ...words, note: undefined, rev: undefined, text: "fresh" });
  mail.sent(live, 7, "inc");
  assert.deepEqual(mail.unresolved("board"), [live]);
  assert.deepEqual(mail.fresh("board", "t"), [live]);
  assert.equal(mail.reply(live, { result: "note_written", note: "new", rev: 1 }), "landed");
  assert.equal(live.note, "new");
  // A delete lands with no note id; the id it deleted is the caller's.
  const gone = mail.add("board", { ...words, text: "" });
  mail.sent(gone, 8, "inc");
  assert.equal(mail.reply(gone, { result: "note_written", rev: 0 }), "landed");
  assert.equal(gone.note, "n");
  // A reload keeps what is unsettled, and a local edit without its seal is unknown.
  const local = mail.add("board", words, 2, { id: "env-2" });
  const stored = JSON.parse(JSON.stringify(mail.stored("board")));
  assert.deepEqual(stored.map((s) => s.id).sort(), ["env-1", "env-2"]);
  const back = new NoteMail();
  back.restore("board", [...stored.map((s) => (s.id === local.id ? { ...s, envelope: undefined } : s)), { id: 5 }]);
  assert.equal(back.get("env-2").status, "unknown");
  assert.equal(back.get("env-1").status, "stale");
  assert.equal(back.items.length, 2);
});
test("notes read as text: fences, pictures and markers never become markup", async () => {
  const { blocks } = await import("./markdown.js");
  const text = (rs) => rs.map((r) => r.text).join("");
  const out = blocks("# Plan\n\n- one\n- two\n\n```\n<script>x</script>\n```\n![shot](mesimon-attachment:01J)\n> quoted <b>");
  assert.deepEqual(
    out.map((b) => Object.keys(b)[0]),
    ["head", "blank", "item", "item", "blank", "code", "picture", "quote"],
  );
  assert.equal(text(out[0].runs), "Plan");
  assert.deepEqual(out[5].code, ["<script>x</script>"]);
  assert.equal(out[6].picture, "Picture");
  assert.equal(text(out[7].quote[0].para), "quoted <b>", "a tag stays text");
  // The desk's own picture link, alone on a line or inside one (T-629).
  const id = "01JZZZZZZZZZZZZZZZZZZZZZZZ";
  const pics = blocks(`[Image #2](mesimon-attachment:${id})\n\nsee [Image #3](mesimon-attachment:${id}) here`);
  assert.equal(pics[0].picture, "Image #2");
  assert.deepEqual(pics[2].para.map((r) => [r.text, !!r.pic]), [["see ", false], ["Image #3", true], [" here", false]]);
  const { nameOf, ago } = await import("./notes.js");
  assert.equal(nameOf("\n\n## Plan: retry\nmore"), "Plan: retry");
  assert.equal(ago(0), "");
  assert.equal(ago(1000, 1000 + 30_000), "now");
  assert.equal(ago(1000, 1000 + 3 * 3_600_000), "3h");
});
test("a note's pictures are named in the draft and linked only once sent", async () => {
  const { unlinked, nextNumber, linked, withoutPicture, insertToken, pieceOf, PICTURE_CHUNK_BYTES } = await import("./pictures.js");
  const id = "01JZZZZZZZZZZZZZZZZZZZZZZZ";
  const text = `Before [Image #1](mesimon-attachment:${id}) then [Image #3] and [Image #2], [Image #3] again.`;
  assert.deepEqual(unlinked(text), [3, 2]);
  assert.equal(nextNumber(text), 4);
  assert.equal(nextNumber("none", [7]), 8);
  assert.equal(
    linked(text, new Map([[3, "A"]])),
    `Before [Image #1](mesimon-attachment:${id}) then [Image #3](mesimon-attachment:A) and [Image #2], [Image #3](mesimon-attachment:A) again.`,
  );
  assert.equal(withoutPicture(text, 3), `Before [Image #1](mesimon-attachment:${id}) then and [Image #2], again.`);
  assert.equal(withoutPicture(text, 1), text, "a sent picture's link stays");
  assert.deepEqual(insertToken("ab", 1, 4), { text: "a [Image #4] b", at: 13 });
  assert.deepEqual(insertToken("", undefined, 1), { text: "[Image #1]", at: 10 });
  assert.deepEqual(insertToken("line\n", 5, 2), { text: "line\n[Image #2]", at: 15 });
  const bytes = Uint8Array.from({ length: PICTURE_CHUNK_BYTES + 5 }, (_, i) => i % 251);
  const first = pieceOf(bytes, 0);
  assert.equal(first.end, PICTURE_CHUNK_BYTES);
  assert.deepEqual(Uint8Array.from(Buffer.from(first.data, "base64")), bytes.subarray(0, PICTURE_CHUNK_BYTES));
  const last = pieceOf(bytes, first.end);
  assert.deepEqual([last.end, Buffer.from(last.data, "base64").length], [bytes.length, 5]);
});
test("a note opens a page only at an address the desk accepts, the shelf's rows too", async () => {
  const { NoteBook, pageOf } = await import("./notes.js");
  const url = "https://claude.ai/artifact/RWfPVrDvhvgACrULc67Qk5";
  const code = "https://claude.ai/code/artifact/bafdd159-b720-494a-8c06-22635d5665fa";
  for (const ok of [url, code]) assert.equal(pageOf({ opens: ok }), ok);
  for (const bad of [
    undefined, "", 7, "javascript:alert(1)", "http://claude.ai/artifact/x", "https://claude.ai/artifact/x/",
    "https://claude.ai/artifact/x?y", "https://claude.ai/artifact/x#", "https://claude.ai.evil.example/artifact/x",
    "https://evil.example/https://claude.ai/artifact/x", " https://claude.ai/artifact/x", "https://claude.ai/artifact/x\n",
    `https://claude.ai/artifact/${"a".repeat(65)}`,
  ])
    assert.equal(pageOf({ opens: bad }), undefined, String(bad));
  assert.equal(pageOf(undefined), undefined);
  // Kept and restored, a row keeps its address and is judged again.
  const book = new NoteBook();
  const row = (id, opens) => ({ id, name: id, by: "agent", at: 5, rev: 1, opens });
  book.listed("t", { notes: [row("page", url), row("forged", "javascript:x")] }, "s", 10);
  const back = new NoteBook();
  back.restore(JSON.parse(JSON.stringify(book.stored())));
  const rows = back.entry("t").rows;
  assert.equal(pageOf(rows.find((r) => r.id === "page")), url);
  assert.equal(pageOf(rows.find((r) => r.id === "forged")), undefined);
  // The relay's shelved copy is read for the page alone, and judged alike.
  book.listed("u", { notes: [row("page", url), row("forged", "javascript:x")] }, "s", 10, true);
  const shelved = book.entry("u").rows;
  assert.equal(pageOf(shelved.find((r) => r.id === "page")), url);
  assert.equal(pageOf(shelved.find((r) => r.id === "forged")), undefined);
});

test("a remembered board keeps each ticket's note count and digest", () => {
  const board = new BoardState();
  board.update({ title: "B", columns: ["TODO"], tickets: [{ ...ticket("one"), notes: 2, noted: "abc" }, ticket("two")] });
  const [one, two] = JSON.parse(JSON.stringify(board.snapshot())).tickets;
  assert.deepEqual([one.notes, one.noted, two.notes, two.noted], [2, "abc", 0, ""]);
});

// T-1245: a ticket's news reads where it happened: after the rows the page
// held when it was said, at the top when it came before the conversation
// shown, and never above an earlier page not read yet.
test("news lines sit after what was held when they were said", () => {
  const row = (at) => ({ at, kind: "reply", text: `r${at}` });
  const line = (id, after, conversation = "a") => ({ id, after, conversation, text: `l${id}` });
  const names = (out) => out.map((r) => (r.kind === "said" ? r.line.text : r.text));
  const chat = { conversation: "a", rows: [row(0), row(10), row(20)], end: 30, floor: null };
  assert.deepEqual(names(withLines(chat, [line(1, 20), line(2, 30), line(3, -1)])), ["l3", "r0", "r10", "l1", "r20", "l2"]);
  // Another conversation's line, or one said before any was read, leads it;
  // one whose place was never read waits at the end.
  assert.deepEqual(names(withLines(chat, [line(4, 10, "b"), line(5, undefined)])), ["l4", "r0", "r10", "r20", "l5"]);
  // With earlier pages unread, a line due above them is not drawn yet.
  assert.deepEqual(names(withLines({ ...chat, floor: 0 }, [line(6, -1), line(7, 20)])), ["r0", "r10", "l7", "r20"]);
  assert.equal(withLines(undefined, [line(8, 0)]).length, 0);
  assert.equal(withLines(chat, []), chat.rows);
});

// T-1264: the crown's acts sit in the conversation by their time, as the
// ticket page places them (T-1162); words the crown carried sit over their
// prompt; one dated before an unread earlier page waits for it.
test("the crown's acts sit among the rows by their time", () => {
  const row = (at, ms, kind = "reply") => ({ at, ms, kind, text: `r${at}` });
  const act = (ms, text, prompt = false) => ({ ms, text, ...(prompt ? { prompt } : {}) });
  const names = (out) => out.map((r) => (r.kind === "act" ? r.act.text : r.kind === "said" ? r.line.text : r.text));
  const chat = { conversation: "a", rows: [row(0, 100), row(10, 200, "prompt"), row(20, undefined, "tool"), row(30, 400)], floor: null };
  const said = { kind: "said", line: { text: "l1" } };
  const rows = [...chat.rows.slice(0, 3), said, chat.rows[3]];
  assert.deepEqual(names(withActs({ ...chat, acts: [act(50, "a0"), act(150, "a1"), act(250, "a2"), act(500, "a3")] }, rows)),
    ["a0", "r0", "a1", "r10", "r20", "l1", "a2", "r30", "a3"]);
  // Words the act carried: over the first prompt dated at or after it,
  // the clocks' slack allowed; with none held, by its time.
  assert.deepEqual(names(withActs({ ...chat, acts: [act(120, "asked", true)] }, chat.rows)), ["r0", "asked", "r10", "r20", "r30"]);
  assert.deepEqual(names(withActs({ ...chat, acts: [act(100000, "asked", true)] }, chat.rows)), ["r0", "r10", "r20", "r30", "asked"]);
  assert.deepEqual(names(withActs({ ...chat, acts: [act(100000, "asked", true)] }, [...chat.rows, row(40, 96000, "prompt")])),
    ["r0", "r10", "r20", "r30", "asked", "r40"], "the clocks' slack");
  // An earlier page not read yet: an act before what is held waits.
  assert.deepEqual(names(withActs({ ...chat, floor: 0, acts: [act(50, "a0"), act(150, "a1")] }, chat.rows)), ["r0", "a1", "r10", "r20", "r30"]);
  assert.equal(withActs({ ...chat, acts: [] }, chat.rows), chat.rows);
  assert.equal(withActs(chat, chat.rows), chat.rows, "an older host's page has none");
});

// T-1309: words the crown or another board's crown carried in mark the
// prompt that holds them, by the host's key of them (core's `words_key`),
// so the prompt reads as theirs and not the person's.
test("the words' key is the host's", () => {
  assert.equal(wordsKey(""), "cbf29ce484222325");
  assert.equal(wordsKey(" fix\tthe  loop\n"), "d5981c001e96aff7");
  assert.equal(wordsKey("שלום\u3000 עולם"), "aeedb9d4d4e97474");
  assert.equal(wordsKey("fix\u00a0the loop"), wordsKey("fix the loop"));
  assert.notEqual(wordsKey("fix\ufeffthe loop"), wordsKey("fix the loop"), "not a space to Rust");
});

test("a reply from another board's crown marks its prompt", () => {
  const prompt = (at, ms, text) => ({ at, ms, kind: "prompt", text });
  const said = "The crown of the relay board replied: cookie path stays";
  const rows = [prompt(0, 1000, "mine"), prompt(10, 9000, said), { at: 20, ms: 9500, kind: "reply", text: "ok" }, prompt(30, 12000, said)];
  const reply = { ms: 8000, text: "the relay board's crown replied", road: true, prompt: true, words: wordsKey(said) };
  const chat = { conversation: "a", rows, floor: null };
  const out = withActs({ ...chat, acts: [reply] }, rows);
  assert.equal(out.length, rows.length, "no line of its own");
  assert.deepEqual(out.map((r) => !!r.crown), [false, true, false, false]);
  assert.equal(out[1].crown, reply);
  // The same words twice: each act its own prompt, in order.
  const twice = withActs({ ...chat, acts: [reply, { ...reply, ms: 11000 }] }, rows);
  assert.deepEqual(twice.map((r) => !!r.crown), [false, true, false, true]);
  // A prompt dated before the act, past the slack, is not what it carried.
  assert.deepEqual(withActs({ ...chat, acts: [{ ...reply, ms: 20000 }] }, rows).map((r) => r.kind), ["prompt", "prompt", "reply", "prompt", "act"]);
  // Words no prompt holds, or an older host's act with no key: the line over
  // the first prompt after it, as before.
  const none = withActs({ ...chat, acts: [{ ...reply, words: wordsKey("other") }] }, rows);
  assert.deepEqual(none.map((r) => r.kind), ["prompt", "act", "prompt", "reply", "prompt"]);
  assert.ok(none.every((r) => !r.crown));
  const { words: _, ...old } = reply;
  assert.deepEqual(withActs({ ...chat, acts: [old] }, rows).map((r) => r.kind), ["prompt", "act", "prompt", "reply", "prompt"]);
  // An earlier page not read yet: an act just before the held start still
  // finds its prompt there, inside the slack.
  assert.equal(withActs({ ...chat, floor: 0, rows: rows.slice(1), acts: [reply] }, rows.slice(1))[0].crown, reply);
});

// T-1304: a raised hand reads in the phone's conversation as on the ticket
// page (T-1155): every raise_hand call's reason is a hand, the newest whose
// words the board's hand says is up, and a hand the rows lack is placed by
// its time.
test("raised hands sit in the conversation, up only while the board's is", () => {
  const row = (at, ms, kind, text) => ({ at, ms, kind, text });
  const rows = [
    row(0, 1000, "prompt", "go"),
    row(10, 2000, "tool", "mcp__mesimon__raise_hand"),
    row(10, 2000, "reply", "need a  decision"),
    row(20, 3000, "tool", "Read a.rs"),
    row(20, 3000, "reply", "not a hand"),
    row(30, 4000, "tool", "raise_hand"),
    row(30, 4000, "reply", "pick one"),
  ];
  const marks = (out) => out.map((r) => (r.kind === "hand" ? (r.up ? `UP:${r.text}` : `down:${r.text}`) : r.text));
  assert.deepEqual(marks(withHand(rows, null)),
    ["go", "mcp__mesimon__raise_hand", "down:need a  decision", "Read a.rs", "not a hand", "raise_hand", "down:pick one"]);
  // The board's hand up with the newest call's words: that one lights.
  assert.deepEqual(marks(withHand(rows, { ms: 4000, reason: "pick one" })).filter((m) => /:/.test(m)),
    ["down:need a  decision", "UP:pick one"]);
  // Words no held call says (an earlier page, a Codex cell): placed after
  // the record written in or before its second.
  const placed = withHand(rows, { ms: 2000, reason: "from the board" });
  assert.deepEqual(marks(placed).slice(1, 5), ["mcp__mesimon__raise_hand", "down:need a  decision", "UP:from the board", "Read a.rs"]);
  assert.equal(placed[3].board, true);
  // Every row later than the hand: this page never held its ask.
  assert.equal(withHand(rows, { ms: 0, reason: "earlier" }).some((r) => r.board), false);
  // A conversation with no clock has it last; nothing to draw keeps the rows.
  const bare = [row(0, undefined, "reply", "hi")];
  assert.equal(withHand(bare, { ms: 5, reason: "ask" }).at(-1).board, true);
  assert.equal(withHand(bare, null), bare);
  assert.deepEqual(withHand([], { ms: 5, reason: "ask" }), []);
});

// T-1264: a page's acts replace what was held; an older host's keep none.
test("each page brings the crown's acts whole", () => {
  const acts = [{ ms: 1, text: "crown moved this ticket" }];
  let chat = mergePage(undefined, {}, { conversation: "a", rows: [], from: 0, end: 0 });
  assert.equal(chat.acts, undefined);
  chat = mergePage(chat, tailAsk(chat), { conversation: "a", rows: [], from: 0, end: 0, acts });
  assert.deepEqual(chat.acts, acts);
  assert.deepEqual(mergePage(chat, tailAsk(chat), { conversation: "a", rows: [], from: 0, end: 0 }).acts, acts, "kept within the conversation");
  assert.equal(mergePage(chat, tailAsk(chat), { conversation: "b", rows: [], from: 0, end: 0 }).acts, undefined, "not across one");
});

// T-1610: the person's answers to a raised hand read on the phone as on the
// ticket page (T-1607): the prompt that holds the words the daemon composed
// shows the person's own words and note, on each provider's page as the
// host reads it (its prompt row's words, which key as the dispatch did;
// `agents::tests::a_delivered_answer_s_prompt_keys_as_the_phone_s_answer_on_every_provider`
// pins the host's half).
test("a delivered answer's prompt shows the person's words on every provider", () => {
  const ask = "Which paper for the invitations?";
  const tail = "Update this ask or withdraw it if resolved.";
  const sent = 1_800_000_000_000;
  const cases = {
    claude: { words: 'decision hand h1\n> Which paper for the invitations?\n\nThe person chose:\nSilk, 300 gsm\nNote: Heavier stock please.', shown: "Silk, 300 gsm\nNote: Heavier stock please." },
    codex: { words: 'decision hand h1 · revision 2\n> Which paper for the invitations?\n\nThe person asks:\nIs the silk heavier?\n\n' + tail, shown: "Is the silk heavier?" },
    agy: {
      words: 'decision hand h1\n> Which paper for the invitations?\n\nThe person chose:\nSilk, 300 gsm\nNote: Heavier stock please.\n\nquestion hand h2\n> Which finish?\n\nThe person answers:\nGold foil',
      shown: "Silk, 300 gsm\nNote: Heavier stock please.\nGold foil",
    },
  };
  for (const [provider, { words, shown }] of Object.entries(cases)) {
    const rows = [
      { at: 0, ms: sent - 60_000, kind: "reply", text: ask },
      { at: 10, ms: sent + 900, kind: "prompt", text: words },
      { at: 20, ms: sent + 2_000, kind: "reply", text: "Thanks." },
    ];
    const chat = { conversation: provider, rows, floor: null, answers: [{ ms: sent, words: wordsKey(words), text: shown }] };
    const out = withAnswers(chat, rows);
    assert.equal(out[1].answer.text, shown, provider);
    assert.ok(!out[1].answer.text.includes(tail), provider);
    assert.equal(out[1].text, words, `${provider}: the row keeps what the agent got`);
    assert.deepEqual(out.map((r) => !!r.answer), [false, true, false], provider);
  }
});

test("only the waiting hand whose question is in Chat can omit the receipt text", () => {
  const option = "Can we wait?";
  for (const [kind, header] of [
    ["decision", "decision hand h1 · revision 2"],
    ["change", "From a previous conversation · setup proposal h1 · revision 2"],
    ["plain", "plain hand h1"],
  ]) {
    const hand = { kind, id: "h1", revision: 2, status: "waiting", option };
    const row = summary => ({ kind: "hand", summary });
    const prompt = { kind: "prompt", ms: 10, text: header + "\n> Release today?\n\nThe person asks:\n" + option };
    const chat = { answers: [{ ms: 10, words: wordsKey(prompt.text), text: option }] };
    const rows = [row(hand), row({ ...hand, id: "h2" }), row({ ...hand, status: "queued" }),
      row({ ...hand, option: "Another question" }), { ...prompt, text: option }];
    assert(!withAnswers(chat, rows)[0].questionShown, "an ordinary prompt is no receipt");
    if (kind !== "plain") rows.push(row({ ...hand, revision: 4 }));
    const out = withAnswers(chat, [...rows, prompt]);
    assert.equal(out[0].questionShown, true, kind);
    assert(!out.slice(1).some(r => r.questionShown), "other hands and revisions keep their words");
    assert.equal(out.at(-1).answer.text, option);
    assert.equal(hand.option, option, "the stored receipt remains intact");
  }
});

test("a delivered answer claims one prompt, near its dispatch, never the crown's", () => {
  const words = "Silk, 300 gsm\nNote: Heavier stock please.";
  const prompt = (at, ms) => ({ at, ms, kind: "prompt", text: words });
  const answer = (ms) => ({ ms, words: wordsKey(words), text: "Silk, 300 gsm\nNote: Heavier stock please." });
  const rows = [prompt(0, 1_000), prompt(10, 100_000), prompt(20, 200_000)];
  const chat = { conversation: "a", rows, floor: null };
  const marked = (answers, held = rows) => withAnswers({ ...chat, answers }, held).map((r) => r.answer?.ms ?? null);
  // The first unclaimed prompt dated from just before the dispatch.
  assert.deepEqual(marked([answer(99_000)]), [null, 99_000, null]);
  assert.deepEqual(marked([answer(99_000), answer(150_000)]), [null, 99_000, 150_000], "the same words twice: two prompts");
  // A prompt dated more than the slack before the dispatch, or more than
  // the window after it, is not it.
  assert.deepEqual(marked([answer(10_000)]), [null, 10_000, null], "1 s is past the slack");
  assert.deepEqual(marked([answer(206_000)]), [null, null, null]);
  const late = [prompt(20, 200_000)];
  assert.deepEqual(marked([answer(200_000 - ANSWER_AFTER_MS - 1)], late), [null]);
  assert.deepEqual(marked([answer(200_000 - ANSWER_AFTER_MS)], late), [200_000 - ANSWER_AFTER_MS]);
  // Other words, or a prompt the crown's act claimed, stay as they are.
  assert.deepEqual(marked([{ ...answer(99_000), words: wordsKey("other") }]), [null, null, null]);
  const crowned = rows.map((r, i) => (i === 1 ? { ...r, crown: { ms: 99_000 } } : r));
  assert.deepEqual(marked([answer(99_000)], crowned), [null, null, 99_000]);
  // An undated prompt is judged by its words alone; none, or an older host: the rows.
  assert.deepEqual(marked([answer(5)], [{ at: 0, kind: "prompt", text: words }]), [5]);
  assert.equal(withAnswers(chat, rows), rows);
  assert.equal(withAnswers({ ...chat, answers: [] }, rows), rows);
  assert.equal(withAnswers({ ...chat, answers: [{ ...answer(1), words: "x" }] }, rows), rows);
});

test("each page brings the delivered answers whole", () => {
  const answers = [{ ms: 1, words: "0000000000000007", text: "Silk" }];
  let chat = mergePage(undefined, {}, { conversation: "a", rows: [], from: 0, end: 0 });
  assert.equal(chat.answers, undefined);
  chat = mergePage(chat, tailAsk(chat), { conversation: "a", rows: [], from: 0, end: 0, answers });
  assert.deepEqual(chat.answers, answers);
  assert.deepEqual(mergePage(chat, tailAsk(chat), { conversation: "a", rows: [], from: 0, end: 0 }).answers, answers, "kept within the conversation");
  assert.deepEqual(mergePage(chat, tailAsk(chat), { conversation: "a", rows: [], from: 0, end: 0, answers: [] }).answers, [], "replaced whole");
  assert.equal(mergePage(chat, tailAsk(chat), { conversation: "b", rows: [], from: 0, end: 0 }).answers, undefined, "not across one");
  chat = { ...chat, floor: 40 };
  assert.deepEqual(mergePage(chat, { before: 40 }, { conversation: "a", rows: [], from: 0, end: 40, answers }).answers, answers, "an earlier page too");
});

// T-626: the conversation's pages join by byte offset.
test("transcript pages join: what was written since appends, an earlier page goes on top", () => {
  const row = (at, text = `r${at}`) => ({ at, kind: "reply", text });
  let chat = mergePage(undefined, {}, { conversation: "a", rows: [row(40), row(50)], from: 40, end: 60, next_before: 40 });
  assert.deepEqual([chat.floor, chat.end, chat.rows.length], [40, 60, 2]);
  assert.deepEqual(tailAsk(chat), { after: 60, conversation: "a" });
  assert.deepEqual(tailAsk(undefined), {});
  // Nothing new: the page stays as it was.
  assert.deepEqual(mergePage(chat, tailAsk(chat), { conversation: "a", rows: [], from: 60, end: 60 }).rows, chat.rows);
  // New rows append, and only rows past `from` are replaced.
  chat = mergePage(chat, tailAsk(chat), { conversation: "a", rows: [row(60), row(70)], from: 60, end: 80 });
  assert.deepEqual(chat.rows.map((r) => r.at), [40, 50, 60, 70]);
  const replaced = mergePage(chat, { after: 50, conversation: "a" }, { conversation: "a", rows: [row(50, "again")], from: 50, end: 80 });
  assert.deepEqual(replaced.rows.map((r) => r.text), ["r40", "again"]);
  // The page before joins on top where the held part begins; one that does
  // not end there is not this conversation's, and is dropped.
  chat = mergePage(chat, { before: 40 }, { conversation: "a", rows: [row(10), row(20)], from: 10, end: 40, next_before: 10 });
  assert.deepEqual([chat.floor, chat.rows.map((r) => r.at)], [10, [10, 20, 40, 50, 60, 70]]);
  assert.equal(mergePage(chat, { before: 10 }, { conversation: "a", rows: [row(0)], from: 0, end: 5 }), chat);
  chat = mergePage(chat, { before: 10 }, { conversation: "a", rows: [row(0)], from: 0, end: 10 });
  assert.equal(chat.floor, null, "the file's start");
  // More written than a page holds: a gap, so the tail starts over.
  const gap = mergePage(chat, tailAsk(chat), { conversation: "a", rows: [row(900)], from: 900, end: 910, next_before: 900 });
  assert.deepEqual([gap.rows.length, gap.floor], [1, 900]);
  // A new conversation (`/clear`, `/resume`) starts over too.
  const fresh = mergePage(chat, tailAsk(chat), { conversation: "b", rows: [row(0)], from: 0, end: 10 });
  assert.deepEqual([fresh.conversation, fresh.rows.length, fresh.floor], ["b", 1, null]);
});

// T-626: the phone reads markdown as the desk does (`tui/src/rich.rs`).
test("markdown reads as the desk reads it: tables, quotes, lists, fences and inline marks", async () => {
  const { blocks, inline, linked } = await import("./markdown.js");
  const text = (rs) => rs.map((r) => r.text).join("");
  // A pipe table: alignment from the delimiter row, cells parsed inline,
  // every row the header's width, an escaped pipe kept in its cell.
  const [table] = blocks("| Name | Count | Note |\n|:-----|------:|:----:|\n| `a` | 1 | x \\| y |\n| b |\n\nafter");
  assert.deepEqual(table.table.align, ["left", "right", "center"]);
  assert.deepEqual(table.table.head.map(text), ["Name", "Count", "Note"]);
  assert.deepEqual(table.table.rows.map((r) => r.map(text)), [["a", "1", "x | y"], ["b", "", ""]]);
  assert.equal(table.table.rows[0][0][0].code, true);
  // A pipe line with no delimiter row is kept as written; text over `---`
  // is no table.
  assert.deepEqual(blocks("| a | b |"), [{ raw: "| a | b |" }]);
  assert.deepEqual(blocks("text\n---").map((b) => Object.keys(b)[0]), ["para", "rule"]);
  // A quote holds blocks, and an alert names itself.
  const [quote] = blocks("> [!WARNING]\n> mind it\n> - a list\n> ```\n> code\n> ```");
  assert.deepEqual(quote.quote.map((b) => Object.keys(b)[0]), ["para", "item", "code"]);
  assert.equal(text(quote.quote[0].para), "Warning\nmind it");
  // Lists: ordered markers as written, a level per two spaces, task boxes,
  // a ticked task read last, lazy continuation.
  const items = blocks("1. one\n  - nested\n2) two\n- [ ] todo\n- [x] done\ncontinued");
  assert.deepEqual(items.map((b) => [b.item.marker, b.item.depth, b.item.task]),
    [["1.", 0, undefined], [undefined, 1, undefined], ["2)", 0, undefined], [undefined, 0, false], [undefined, 0, true]]);
  assert.equal(text(items[4].runs), "done continued");
  assert(items[4].runs.every((r) => r.dead));
  // Fences: tildes, longer runs, an info string, an unterminated one.
  assert.deepEqual(blocks("~~~~rust\nlet x;\n```\n~~~~").map((b) => b.code), [["let x;", "```"]]);
  assert.deepEqual(blocks("```\nleft open"), [{ code: ["left open"] }]);
  // Paragraphs: a newline is a space for an agent, a break for a person, and
  // a hard break either way.
  assert.equal(text(blocks("one\ntwo")[0].para), "one two");
  assert.equal(text(blocks("one\ntwo", true)[0].para), "one\ntwo");
  assert.equal(text(blocks("one  \ntwo\\\nthree")[0].para), "one\ntwo\nthree");
  // Inline: strong, emphasis, both, struck, code with ticks inside, escapes,
  // `<br>`, snake_case left alone, a lone star literal.
  const marks = (s) => inline(s).map((r) => [r.text, ["strong", "em", "code", "dead"].filter((k) => r[k]).join("+")]);
  assert.deepEqual(marks("**b** *e* ***be*** ~~gone~~"), [
    ["b", "strong"], [" ", ""], ["e", "em"], [" ", ""], ["be", "strong+em"], [" ", ""], ["gone", "dead"]]);
  assert.deepEqual(marks("``a `b` c`` \\*x\\*"), [["a `b` c", "code"], [" *x*", ""]]);
  assert.deepEqual(marks("snake_case_name and 5 * 3"), [["snake_case_name and 5 * 3", ""]]);
  assert.deepEqual(marks("a<br>b"), [["a\nb", ""]]);
  // Links: the label, the target after it; only a web target is followed.
  // The target is followed too (T-704).
  const [label, gap, target] = inline("[docs](https://example.com/a)");
  assert.deepEqual([label.text, label.href, gap.text, target.text, target.url, target.href],
    ["docs", "https://example.com/a", " ", "https://example.com/a", true, "https://example.com/a"]);
  assert.equal(inline("[x](javascript:alert(1))")[0].href, undefined);
  assert.equal(inline("[x](javascript:alert(1))")[2].href, undefined);
  // A bare address and `<https://…>` are links (T-704), less the sentence's
  // punctuation, a `)` they did not open and the emphasis around them.
  const links = (s) => inline(s).filter((r) => r.href).map((r) => r.href);
  assert.deepEqual(links("see https://example.com/a_b. done"), ["https://example.com/a_b"]);
  assert.deepEqual(links("(https://x.io/p(1)) and **https://b.c/d**"), ["https://x.io/p(1)", "https://b.c/d"]);
  assert.deepEqual(links("<https://a.b/c> and http://q.r"), ["https://a.b/c", "http://q.r"]);
  assert.deepEqual(links("nohttps://x.com, http:// and `https://in.code`"), []);
  assert.deepEqual(linked("go https://a.b/c, now"), [{ text: "go " }, { text: "https://a.b/c", href: "https://a.b/c" }, { text: ", now" }]);
  assert.deepEqual(linked("no address"), [{ text: "no address" }]);
});

// T-626: a sent prompt is a ghost until the conversation holds it.
test("a sent prompt is a ghost until a row the person wrote lands past where the chat ended", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board-a", ticket("one", "session-a"));
  entry.chat = { conversation: "c", rows: [{ at: 0, kind: "prompt", text: "old" }], end: 50, floor: null };
  entry.draft = "fix it";
  sessions.sent(entry, 7, "inc");
  assert.equal(ghostOf(entry)?.text, "fix it");
  assert.equal(entry.receipt.from, 50);
  land(entry);
  assert.ok(ghostOf(entry), "an older prompt is not this one");
  sessions.reply(entry, { result: "delivery", status: "queued" });
  assert.equal(ghostOf(entry), undefined, "queued words are the queued row's");
  sessions.reply(entry, { result: "delivery", status: "submitted" });
  assert.equal(ghostOf(entry)?.text, "fix it");
  entry.chat.rows.push({ at: 60, kind: "reply", text: "an answer to before" });
  land(entry);
  assert.ok(ghostOf(entry));
  entry.chat.rows.push({ at: 70, kind: "prompt", text: "fix it" });
  land(entry);
  assert.equal(ghostOf(entry), undefined);
  sessions.sent(entry, 8, "inc", "prompt", "again");
  sessions.reply(entry, { result: "rejected", message: "no" });
  assert.equal(ghostOf(entry), undefined, "a refusal is the delivery line's");
});
test("a shelf item is read only in a shape the live channel gives, and a peek goes once a spell", () => {
  const at = 1_000;
  const board = { result: "board", title: "B", columns: ["TODO"], tickets: [] };
  assert.deepEqual(shelfItem({ at, kind: "board", board }), { kind: "board", at, board });
  assert.equal(shelfItem({ kind: "board", board }), undefined, "no time, no item");
  assert.equal(shelfItem({ at, kind: "board", board: { result: "preview" } }), undefined);
  const notes = { result: "notes", ticket: "t", notes: [] };
  assert.deepEqual(shelfItem({ at, kind: "notes", ticket: "t", notes, bodies: [{ result: "note" }, { result: "rejected" }] }).bodies, [
    { result: "note" },
  ]);
  const page = { result: "transcript", conversation: "c", rows: [], from: 0, end: 0 };
  assert.equal(shelfItem({ at, kind: "transcript", ticket: "t", session: "s", page }).page, page);
  assert.equal(shelfItem({ at, kind: "transcript", ticket: "t", page }), undefined, "no session");
  assert.equal(shelfItem({ at, kind: "dialog" }), undefined);
  const peeks = new Peeks();
  assert.equal(peeks.want("a"), true);
  assert.equal(peeks.want("a"), false);
  assert.equal(peeks.want("b"), true);
  peeks.again("a");
  assert.equal(peeks.want("a"), true);
  peeks.again();
  assert.equal(peeks.want("b"), true);
});
test("notes from the shelf read like notes read here and are never kept past the page", async () => {
  const { NoteBook } = await import("./notes.js");
  const book = new NoteBook();
  const row = (id, rev) => ({ id, name: id, by: "you", at: 1, rev });
  book.listed("kept", { notes: [row("d", 1)], description: "read here" }, "s1", 10);
  book.listed("shelf", { notes: [row("e", 1), row("f", 2)], description: "from the shelf" }, "s2", 20, true);
  book.read("shelf", { note: row("f", 2), text: "a body from the shelf" }, 20, true);
  assert.equal(book.body("shelf", "e"), "from the shelf");
  assert.equal(book.body("shelf", "f"), "a body from the shelf");
  assert.deepEqual(book.stored().map((s) => s.ticket), ["kept"]);
  // Read live afterwards, the entry is this browser's own.
  book.read("shelf", { note: row("f", 2), text: "read live" }, 30);
  assert.deepEqual(book.stored().map((s) => s.ticket).sort(), ["kept", "shelf"]);
});
test("a board from the shelf is remembered as the terminal's, as of when it was written", () => {
  const board = new BoardState();
  board.update({ title: "B", columns: ["TODO"], tickets: [ticket("one", "s")] }, { cached: true, at: 5, shelved: true });
  assert.equal(board.shelved, true);
  assert.equal(board.receivedAt, 5);
  const kept = board.snapshot().tickets[0].agent;
  assert.equal(kept.promptable, false);
  board.update({ title: "B", columns: ["TODO"], tickets: [] });
  assert.equal(board.shelved, false, "a live board is the host's own");
});
// T-700: the page follows the visual viewport, its height and where it was scrolled to.
test("the page is the visual viewport's height, moved down to where the keyboard scrolled it", () => {
  assert.deepEqual(viewportVars(undefined, 844), { "--viewport-height": "844px", "--viewport-top": "0px" });
  assert.deepEqual(viewportVars({ height: 844, pageTop: 0 }, 700), { "--viewport-height": "844px", "--viewport-top": "0px" });
  // iOS Safari with the keyboard up: the visual viewport is shorter and sits lower.
  assert.deepEqual(viewportVars({ height: 508, pageTop: 336 }, 844), { "--viewport-height": "508px", "--viewport-top": "336px" });
  // A rubber-band over the top never moves the page up.
  assert.deepEqual(viewportVars({ height: 844, pageTop: -12 }, 844), { "--viewport-height": "844px", "--viewport-top": "0px" });
  // An engine with no visual viewport reports the window.
  assert.deepEqual(viewportVars({ height: 0 }, 640), { "--viewport-height": "640px", "--viewport-top": "0px" });
});

test("a step splits into its tool's name and what it took; three or more in a row fold (T-701)", () => {
  assert.deepEqual(stepParts("Read src/main.rs"), { name: "Read", arg: "src/main.rs" });
  assert.deepEqual(stepParts("Bash(cargo test -p core)"), { name: "Bash", arg: "cargo test -p core" });
  assert.deepEqual(stepParts("mcp__mesimon__get_ticket"), { name: "mcp__mesimon__get_ticket", arg: "" });
  assert.deepEqual(stepParts("(no name)"), { name: "", arg: "(no name)" });
  const tool = (at, text) => ({ at, kind: "tool", text });
  const rows = [
    { at: 0, kind: "prompt", text: "go" },
    tool(10, "Read a.rs"), tool(20, "Read b.rs"),
    { at: 30, kind: "reply", text: "ok" },
    tool(40, "Edit a.rs"), tool(50, "Bash(cargo test)"), tool(60, "Edit b.rs"), tool(70, "Read c.rs"),
  ];
  const items = groupRows(rows);
  // Two steps or more fold to one item at the first's index (T-1208), and
  // its line says what they did in one fixed order and sentence case, with no
  // internal tool names (T-1926).
  assert.deepEqual(items.map((i) => (i.run ? `run@${i.i}:${i.run.length}` : `row@${i.i}`)), ["row@0", "run@1:2", "row@3", "run@4:4"]);
  assert.equal(foldWords(items[1].run), "Read 2 files");
  assert.equal(foldWords(items[3].run), "Read 1 file, edited 2 files, ran 1 command");
  assert.equal(foldWords([...items[3].run].reverse()), "Read 1 file, edited 2 files, ran 1 command", "canonical order regardless of call order");
  assert.equal(foldWords([tool(1, "Grep foo"), tool(2, "Glob *.rs"), tool(3, "Edit a.rs"), tool(4, "Edit a.rs"), tool(5, "WebFetch https://x"), tool(6, "Bash(ls)"), tool(7, "Bash(ls)")]),
    "Searched 2 times, fetched 1 page, edited 1 file, ran 2 commands");
  assert.equal(foldWords([tool(1, "Grep foo"), tool(2, "(no name)")]), "Searched once, 1 step");
  assert.equal(foldWords([tool(1, "ToolSearch select:get_ticket"), tool(2, "mcp__mesimon__get_ticket")]), "Read the ticket");
  assert.equal(foldWords([tool(1, "ToolSearch select:list_board"), tool(2, "mcp__mesimon__list_board"), tool(3, "mcp__mesimon__propose_change")]),
    "Read the board, asked to propose a setup change");
  assert.equal(foldWords([tool(1, "mcp_mesimon_get_ticket T-1"), tool(2, "get_ticket T-2"), tool(3, "read_note n1"), tool(4, "write_note n2"), tool(5, "tools.mcp__mesimon__raise_hand")]),
    "Read 2 tickets, read a note, asked to update a note, asked to raise a hand");
  assert.equal(foldWords([tool(1, "read_file a.rs"), tool(2, "web search rust"), tool(3, "edit_file a.rs"), tool(4, "write_file b.rs"), tool(5, "run_command cargo test"), tool(6, "invoke_subagent reviewer"), tool(7, "AskUserQuestion")]),
    "Read 1 file, searched once, edited 1 file, wrote 1 file, ran 1 command, ran a helper, asked a question");
  assert.equal(foldWords([tool(1, "Read a.rs"), tool(2, "Add rate-limit test"), tool(3, "Tune token bucket")]), "Read 1 file, 2 steps");
  assert.equal(foldWords([tool(1, "Tune token bucket"), tool(2, "Read a.rs"), tool(3, "Add rate-limit test")]), "Read 1 file, 2 steps");
  assert.equal(foldWords([tool(1, "mcp__sentry__search_issues"), tool(2, "Sleep for 25 seconds")]), "2 steps");
  assert.equal(foldWords([tool(1, "ToolSearch a"), tool(2, "TodoWrite b")]), "2 steps");
  assert.deepEqual(groupRows([tool(1, "Read a.rs"), { at: 2, kind: "reply", text: "ok" }]).map((i) => !!i.run), [false, false], "one step is its own row");
});
test("foldWords distinguishes reads from requests and counts launches, not polls (T-1926 review)", () => {
  const tool = (at, text) => ({ at, kind: "tool", text });
  // 1. Outbound message vs board lookup, and lookup-only neighbour.
  assert.equal(foldWords([tool(1, "mcp__mesimon__list_board"), tool(2, "mcp__mesimon__ask_board")]),
    "Read the board, asked to message a board");
  assert.equal(foldWords([tool(1, "ToolSearch select:list_board"), tool(2, "mcp__mesimon__list_board")]),
    "Read the board");
  // 2. Mutations use request wording (row has no outcome); pure reads stay lookups.
  assert.equal(foldWords([tool(1, "ToolSearch select:request_close_shell"), tool(2, "mcp__mesimon__request_close_shell")]),
    "Asked to close a shell");
  assert.equal(foldWords([tool(1, "ToolSearch select:merge_ticket"), tool(2, "mcp__mesimon__merge_ticket")]),
    "Asked to merge a ticket");
  assert.equal(foldWords([
    tool(1, "edit_note n1"), tool(2, "create_ticket t"), tool(3, "move_ticket T-1"), tool(4, "tag_ticket T-1"),
    tool(5, "rename_ticket T-1"), tool(6, "set_workspace T-1"), tool(7, "watch_ticket T-1"), tool(8, "hold_ticket T-1"),
    tool(9, "archive_ticket T-2"), tool(10, "start_agent T-3"), tool(11, "sleep_agent T-4"), tool(12, "ask_agent T-5"),
    tool(13, "answer_agent T-6"), tool(14, "accept_plan T-7"), tool(15, "lower_hand h1"),
    tool(16, "deny_permission T-8"),
  ]), "Asked to update a note, asked to file a ticket, asked to update 6 tickets, asked to archive a ticket, asked to start an agent, asked to park an agent, asked to message an agent, asked to answer an agent, asked to deny a permission, asked to answer a plan, asked to lower a hand");
  assert.equal(foldWords([tool(1, "read_note n"), tool(2, "read_attachment a"), tool(3, "read_shell s"), tool(4, "sample_agent T-1"), tool(5, "help keys")]),
    "Read a note, read an attachment, read a shell, checked an agent, read help");
  // 3. Command and helper counts count launches, not polls/management; two launches count two.
  assert.equal(foldWords([tool(1, "exec_command cargo test"), tool(2, "write_stdin"), tool(3, "write_stdin")]),
    "Ran 1 command");
  assert.equal(foldWords([tool(1, "exec_command cargo test"), tool(2, "write_stdin"), tool(3, "exec_command git status")]),
    "Ran 2 commands");
  assert.equal(foldWords([tool(1, "spawn_agent reviewer"), tool(2, "wait"), tool(3, "close_agent")]),
    "Ran a helper");
  assert.equal(foldWords([tool(1, "spawn_agent reviewer"), tool(2, "spawn_agent verifier"), tool(3, "wait"), tool(4, "close_agent")]),
    "Ran 2 helpers");
  assert.equal(foldWords([tool(1, "Bash cargo test"), tool(2, "BashOutput 1"), tool(3, "KillShell 1")]),
    "Ran 1 command");
  assert.equal(foldWords([tool(1, "run_command cargo test"), tool(2, "manage_task status"), tool(3, "send_command_input y")]),
    "Ran 1 command");
  assert.equal(foldWords([tool(1, "Task reviewer"), tool(2, "TaskOutput 1"), tool(3, "SendMessage ok"), tool(4, "TaskStop 1")]),
    "Ran a helper");
  assert.equal(foldWords([tool(1, "invoke_subagent reviewer"), tool(2, "send_message hi"), tool(3, "manage_subagents list")]),
    "Ran a helper");
  assert.equal(foldWords([tool(1, "write_stdin"), tool(2, "write_stdin")]), "Checked a command");
  assert.equal(foldWords([tool(1, "wait"), tool(2, "close_agent")]), "Checked a helper");
});
test("a thought is never a row, and the newest one of the turn is its thinking (T-1536, T-1601)", () => {
  const working = [
    { at: 0, kind: "prompt", text: "fix the seam" },
    { at: 10, kind: "thought", text: "Inspecting live.rs anchor." },
    { at: 10, kind: "tool", text: "read_file live.rs" },
    { at: 20, kind: "thought", text: "Checking Tip prefix bytes." },
    { at: 20, kind: "tool", text: "run_command cargo test" },
  ];
  const kinds = (rows) => splitThoughts(rows).rows.map((r) => r.kind);
  const thinking = (rows) => splitThoughts(rows).thinking?.text;
  assert.deepEqual(kinds(working), ["prompt", "tool", "tool"]);
  assert.equal(thinking(working), "Checking Tip prefix bytes.");
  // Mid-turn the steps already fold as they will once the reply lands, so
  // the reply's arrival is the only change, and the fold keeps its key.
  const mid = groupRows(splitThoughts(working).rows);
  assert.equal(mid[1].run?.length, 2);
  const replied = [...working, { at: 30, kind: "reply", text: "Fixed." }];
  const after = groupRows(splitThoughts(replied).rows);
  assert.equal(after[1].i, mid[1].i, "the fold is the same item");
  assert.equal(thinking(replied), undefined, "a real reply ends the thinking");

  const interrupted = [...working, { at: 25, kind: "notice", text: "interrupted" }];
  assert.deepEqual(kinds(interrupted), ["prompt", "tool", "tool", "notice"]);

  // A hand raised on an unfinished turn: still the same turn's thinking.
  const handed = [...working, { at: 28, kind: "tool", text: "raise_hand" }, { at: 28, kind: "reply", text: "Which colour?" }];
  assert.deepEqual(withHand(splitThoughts(handed).rows, { ms: 1000, reason: "Which colour?" }).map((r) => r.kind),
    ["prompt", "tool", "tool", "tool", "hand"]);
  assert.equal(thinking(handed), "Checking Tip prefix bytes.");

  const nextTurn = [...replied, { at: 40, kind: "prompt", text: "now check tests" }, { at: 50, kind: "thought", text: "Running suite." }];
  assert.deepEqual(kinds(nextTurn), ["prompt", "tool", "tool", "reply", "prompt"]);
  assert.equal(thinking(nextTurn), "Running suite.");
  // A conversation without thoughts is handed back as it is.
  assert.equal(splitThoughts(replied.slice(0, 1)).rows.length, 1);
});
test("a message's last sentence says what comes next (T-1996)", () => {
  assert.equal(lastSentence("The walk stops at the first words it meets. Checking the server next."), "Checking the server next.");
  assert.equal(lastSentence("Read history.rs first, then control_words."), "Read history.rs first, then control_words.", "a dot inside a word ends nothing");
  assert.equal(lastSentence("Green. Now the clippy pass"), "Now the clippy pass", "words still being written");
  assert.equal(lastSentence("Found it!\n\n- **Fix** the `tail` walk.\n```"), "Fix the tail walk.", "the last line, marks and a fence off");
  assert.equal(lastSentence("He said \"done.\" Then left."), "Then left.");
  assert.equal(lastSentence("Why? Because."), "Because.");
  assert.equal(lastSentence(""), "");
  assert.equal(lastSentence(undefined), "");
});
test("a running turn is on the words it writes, its call, or the words it wrote last (T-1996)", () => {
  const prompt = { at: 0, kind: "prompt", text: "why?", ms: 1000 };
  const note = { at: 1, kind: "reply", text: "Looking at it. Now the server.", ms: 2000 };
  const working = { state: "working", doing: "thinking", since: 1000 };
  // Nothing written yet this turn: Thinking….
  assert.equal(nowWords(working, [prompt], false), null);
  assert.equal(nowWords({ state: "working", since: 1000 }, [], false), null);
  // A note between steps, the newest thing in the file: its last sentence.
  assert.deepEqual(nowWords(working, [prompt, note], false), { words: "Now the server." });
  assert.deepEqual(nowWords({ ...working, doing: undefined }, [prompt, note], false)?.words, "Now the server.", "no step at all");
  // A call running is the step, whatever was said before it.
  assert.deepEqual(nowWords({ ...working, doing: "Read a.rs" }, [prompt, note], false), { step: "Read a.rs" });
  // Words being written are newer than anything the file holds, a step included.
  assert.deepEqual(nowWords({ ...working, doing: "Read a.rs", live: "First this. Then the walk" }, [prompt, note], false),
    { words: "Then the walk" });
  assert.deepEqual(nowWords({ ...working, live: "   " }, [prompt, note], false)?.words, "Now the server.", "blank live words are none");
  // When the call no longer has a label, the words this turn wrote
  // before it are still its newest words (T-2005).
  const tool = { at: 2, kind: "tool", text: "read_file a.rs", ms: 3000 };
  assert.deepEqual(nowWords(working, [prompt, note, tool, tool], false), { words: "Now the server." });
  assert.equal(nowWords(working, [prompt, tool], false), null, "no words yet");
  assert.equal(nowWords(working, [note, prompt, tool], false), null, "never past a prompt");
  assert.equal(nowWords(working, [{ ...note, ms: undefined }, tool], false), null, "no date to prove this turn");
  assert.equal(nowWords({ ...working, since: 2500 }, [note, tool], false), null, "earlier turn");
  assert.equal(nowWords(working, [note, tool], true), null, "the next prompt is in flight");
  assert.deepEqual(nowWords({ ...working, doing: "Read a.rs" }, [note, tool], false), { step: "Read a.rs" });
  // A raised hand's reason is the hand's.
  const hand = [prompt, { at: 3, kind: "tool", text: "raise_hand", ms: 4000 }, { at: 3, kind: "reply", text: "Which colour?", ms: 4000 }];
  assert.equal(nowWords(working, hand, false), null);
  // An earlier turn's reply, or the person's next words on their way.
  assert.equal(nowWords({ ...working, since: 5000 }, [prompt, note], false), null, "dated before the turn");
  // agy alone dates by whole seconds: a Claude reply 500 ms before a new
  // start is the previous turn's (the cold read's 2000 ms against 2500 ms).
  assert.equal(nowWords({ ...working, provider: "claude", since: 2500 }, [prompt, note], false), null, "Claude: no slack");
  assert.equal(nowWords({ ...working, provider: "codex", since: 2001 }, [prompt, note], false), null, "Codex: no slack");
  assert.equal(nowWords({ ...working, provider: "claude", since: 2000 }, [prompt, note], false)?.words, "Now the server.", "dated as the turn began");
  assert.equal(nowWords({ ...working, provider: "agy", since: 2900 }, [prompt, note], false)?.words, "Now the server.", "within agy's second");
  assert.equal(nowWords({ ...working, provider: "agy", since: 3001 }, [prompt, note], false), null, "past agy's second");
  assert.equal(nowWords(working, [prompt, note], true), null, "a ghost: the next turn has begun");
  // An agy thought, newest: said where the turn's words are, never twice.
  const thought = { at: 4, kind: "thought", text: "Checking Tip prefix bytes.", ms: 5000 };
  assert.deepEqual(nowWords(working, [prompt, thought], false), { words: "Checking Tip prefix bytes." });
  // An older thought, not written with the call: the call is the step.
  assert.deepEqual(nowWords({ ...working, doing: "run_command cargo test" }, [prompt, thought, tool], false), { step: "run_command cargo test" });
  // Words that are only a code fence say nothing.
  assert.equal(nowWords(working, [prompt, { ...note, text: "```" }], false), null);
  // A floor: rows held when this turn was seen to begin were an earlier
  // turn's, however agy's second allows; one dated at or after the start
  // is this turn's all the same.
  const agy = { ...working, provider: "agy", since: 2350 };
  const old = { at: 4, kind: "thought", text: "Looking at previous work.", ms: 2000 };
  assert.equal(nowWords(agy, [prompt, old], false)?.words, "Looking at previous work.", "agy's second alone admits it");
  assert.equal(nowWords(agy, [prompt, old], false, 4), null, "held when the turn began");
  assert.equal(nowWords(agy, [prompt, old, { ...old, at: 5, text: "New lead.", ms: 1400 }], false, 4)?.words, "New lead.", "past the floor");
  assert.equal(nowWords(agy, [prompt, { ...old, ms: 2400 }], false, 4)?.words, "Looking at previous work.", "dated after the start");
  assert.equal(nowWords(agy, [prompt, { ...old, ms: undefined }], false, 4), null, "undated, at the floor");
});
test("agy's thought is said while the call it was written with runs (T-2009)", () => {
  const agy = { state: "working", provider: "agy", since: 1000, doing: "Read b.rs" };
  const prompt = { at: 0, kind: "prompt", text: "why?", ms: 1000 };
  const thought = { at: 5, kind: "thought", text: "Two files. Initial assessment: a race.", ms: 2000 };
  const call = (text, at = 5) => ({ at, kind: "tool", text, ms: 2000 });
  const said = { words: "Initial assessment: a race." }, step = { step: "Read b.rs" };
  assert.deepEqual(nowWords(agy, [prompt, thought, call("Read b.rs")], false), said);
  assert.deepEqual(nowWords(agy, [prompt, thought, call("Read b.rs"), call("Read c.rs")], false), said, "one of its calls");
  // The step's own rows are still on their way: never an older call's thought.
  assert.deepEqual(nowWords(agy, [prompt, thought, call("Read a.rs")], false), step);
  assert.deepEqual(nowWords(agy, [prompt, thought], false), step);
  // A call of a later record, which wrote no thought.
  assert.deepEqual(nowWords(agy, [prompt, thought, call("Read b.rs", 9)], false), step);
  assert.deepEqual(nowWords(agy, [prompt, thought, call("Read a.rs"), call("Read b.rs", 9)], false), step);
  // An earlier turn's, by its date or by the turn's floor; words on their way.
  assert.deepEqual(nowWords({ ...agy, since: 9000 }, [prompt, thought, call("Read b.rs")], false), step);
  assert.deepEqual(nowWords({ ...agy, since: 2500 }, [prompt, thought, call("Read b.rs")], false, 5), step);
  assert.deepEqual(nowWords(agy, [prompt, thought, call("Read b.rs")], true), step);
  assert.deepEqual(nowWords(agy, undefined, false), step);
  assert.deepEqual(nowWords({ ...agy, provider: "claude" }, [prompt, thought, call("Read b.rs")], false), step, "agy's record alone");
});
test("words being written give way to the row that holds them (T-2009)", () => {
  const reply = (text, at = 1) => ({ at, kind: "reply", text });
  const prompt = { at: 0, kind: "prompt", text: "Done." }, tool = { at: 2, kind: "tool", text: "Read a.rs" };
  assert.equal(liveWords("Done.", [prompt]), "Done.", "not in the file yet");
  assert.equal(liveWords("Done.", [prompt, reply("Done.")]), undefined);
  assert.equal(liveWords("One.\n\n\tTwo.", [prompt, reply("One.\n\n  Two.")]), undefined, "a tab is two spaces in a row");
  assert.equal(liveWords("Done.", [prompt, reply("Done."), tool]), undefined, "and a call after it");
  assert.equal(liveWords("Done.", [reply("Done."), prompt]), "Done.", "an earlier turn's same words");
  assert.equal(liveWords("Done.", [reply("Done."), reply("Then more.", 3)]), "Done.", "the newest reply alone");
  // Short words that begin a longer reply are another message.
  assert.equal(liveWords("Done", [reply("Done with it all.")]), "Done");
  // Cut at the wire's cap, mid-character too, they are the reply's beginning.
  const long = "שלום ".repeat(400).trim(), bytes = new TextEncoder().encode(long).slice(0, LIVE_MAX_BYTES);
  const cut = new TextDecoder().decode(bytes).replace(/\ufffd$/, "");
  assert.equal(liveWords(cut, [reply(long)]), undefined);
  // A raised hand's reason is the hand's row.
  assert.equal(liveWords("Which?", [{ at: 4, kind: "tool", text: "raise_hand" }, reply("Which?", 4)]), "Which?");
  assert.equal(liveWords(undefined, [reply("Done.")]), undefined);
  assert.equal(liveWords("Done.", undefined), "Done.");
});
test("the bar and the live line read one turn, marked where it began (T-1996)", () => {
  // The review's input: an agy thought dated 2000, idle at 2200, working at
  // 2350 with no new transcript. The thought was the earlier turn's.
  const conversation = "c";
  const thought = { at: 80, kind: "thought", text: "Looking at previous work.", ms: 2000 };
  const entry = { chat: { conversation, rows: [{ at: 0, kind: "prompt", text: "go", ms: 1000 }, thought] }, chatAt: 10 };
  const store = { live: true, liveAt: 5 };
  const agent = (state, since, doing) => ({ session: "s", provider: "agy", state, since, doing });
  assert.equal(turnWords(store, entry, agent("working", 1000, "thinking"))?.words, "Looking at previous work.", "its own turn");
  assert.equal(turnWords(store, entry, agent("idle", 2200)), null, "no turn, no words");
  assert.equal(turnWords(store, entry, agent("working", 2350, "thinking")), null, "the next turn: Thinking…");
  assert.deepEqual(turnWords(store, entry, agent("working", 2350, "Read fresh.rs")), { step: "Read fresh.rs" });
  assert.equal(turnWords(store, entry, agent("working", 2350, "thinking")), null, "and back: still not this turn's");
  // The turn's own words, once they land past the mark.
  entry.chat = { ...entry.chat, rows: [...entry.chat.rows, { at: 90, kind: "thought", text: "Fresh lead.", ms: 2400 }] };
  assert.equal(turnWords(store, entry, agent("working", 2350, "thinking"))?.words, "Fresh lead.");
  // A new turn seen without a rest between, by its start alone.
  assert.equal(turnWords(store, entry, agent("working", 2600, "thinking")), null, "the earlier turn's newest");
  // Seen first mid-turn (a page opened, the board read): nothing was held
  // before it, so its rows are its own by their dates.
  const fresh = { chat: { conversation, rows: [thought] }, chatAt: 10 };
  assert.equal(turnWords(store, fresh, agent("working", 2350, "thinking"))?.words, "Looking at previous work.");
  // Another session's mark says nothing of this one.
  const other = { ...agent("working", 2350, "thinking"), session: "t" };
  assert.equal(turnWords(store, fresh, other)?.words, "Looking at previous work.");
  // The same rows, the bar and the live line alike: one reading, any order.
  const twice = { chat: { conversation, rows: [thought] }, chatAt: 10 };
  turnWords(store, twice, agent("idle", 2200));
  const a = turnWords(store, twice, agent("working", 2350, "thinking"));
  const b = turnWords(store, twice, agent("working", 2350, "thinking"));
  assert.deepEqual([a, b], [null, null]);
  // Nothing read yet, before and across a turn's start: Thinking….
  const unread = {};
  assert.equal(turnWords(store, unread, agent("idle", 1)), null);
  assert.equal(turnWords(store, unread, agent("working", 2, "thinking")), null);
  // The connection down: nothing said, nothing marked.
  assert.equal(turnWords({ live: false }, twice, agent("working", 2350, "thinking")), null);
});
test("a turn's words come from the newest tail read on this connection (T-1996)", () => {
  const page = { conversation: "c", rows: [{ at: 1, kind: "reply", text: "Earlier this turn." }] };
  const tail = { conversation: "c", rows: [{ at: 300, kind: "reply", text: "After the burst." }] };
  // A reader scrolled up past a burst: the page they read stays, the words are the tail's.
  assert.equal(turnRows({ chat: page, chatPendingTail: tail, chatAt: 10 }, 5), tail.rows);
  assert.equal(nowWords({ state: "working" }, turnRows({ chat: page, chatPendingTail: tail, chatAt: 10 }, 5), false).words, "After the burst.");
  assert.equal(turnRows({ chat: page, chatAt: 10 }, 5), page.rows);
  // Read before the connection came back: as old as the drop, until the tail lands.
  assert.equal(turnRows({ chat: page, chatAt: 4 }, 5), null);
  assert.equal(turnRows({ chat: page }, 5), null, "never read");
  assert.equal(nowWords({ state: "working", doing: "thinking" }, turnRows({ chat: page, chatAt: 4 }, 5), false), null, "Thinking… meanwhile");
  assert.equal(turnRows({ chat: page, chatAt: 4 }, undefined), page.rows, "never dropped");
  assert.equal(turnRows(undefined, 5), null);
  // The review's reconnect: the newest thought read before the drop, the
  // turn still running when the connection comes back. Neither surface
  // says it until the tail asked again lands, and then it says the tail's.
  const before = { conversation: "c", rows: [{ at: 1, kind: "thought", text: "Getting ready. Checking stale files." }] };
  const entry = { chat: before, chatAt: 4 };
  const agent = { session: "s", provider: "agy", state: "working", doing: "thinking", since: 1 };
  assert.equal(turnWords({ live: true, liveAt: 5 }, entry, agent), null, "Thinking… until the tail lands");
  entry.chat = { conversation: "c", rows: [...before.rows, { at: 2, kind: "reply", text: "Already finished." }] };
  entry.chatAt = 6;
  assert.equal(turnWords({ live: true, liveAt: 5 }, entry, agent)?.words, "Already finished.");
});
test("new rows come in a line a step and never take longer than twelve steps (T-1601)", () => {
  assert.equal(arrivalPlan(0, 0, 400), null, "nothing came");
  assert.deepEqual(arrivalPlan(0, 22, 400), { steps: 1, ms: LINE_MS });
  assert.deepEqual(arrivalPlan(66, 66, 400), { steps: 3, ms: 3 * LINE_MS });
  // A short page: nothing moved, the new rows are uncovered where they stand.
  assert.deepEqual(arrivalPlan(0, 88, 400), { steps: 4, ms: 4 * LINE_MS });
  // A box taller than the page's room and more: twelve steps, several lines each.
  for (const [moved, newH] of [[800, 800], [5000, 5000], [300, 2000]]) {
    const plan = arrivalPlan(moved, newH, 400);
    assert.equal(plan.steps, MAX_STEPS);
    assert.equal(plan.ms, MAX_STEPS * LINE_MS);
    assert.ok(plan.ms <= 420);
  }
});
test("the shin's animation follows the agent's state, a tool in flight apart from a turn with none (T-701)", () => {
  assert.equal(animOf(undefined), undefined);
  assert.equal(animOf({ state: "working", doing: "Edit a.rs" }), "working");
  assert.equal(animOf({ state: "working" }), "thinking");
  assert.equal(animOf({ state: "needs attention" }), "needs");
  assert.equal(animOf({ state: "starting" }), "starting");
  assert.equal(animOf({ state: "sleeping" }), "sleeping");
  assert.equal(animOf({ state: "failed" }), "failed");
  assert.equal(animOf({ state: "exited", exit: { reason: "crashed" } }), "failed");
  assert.equal(animOf({ state: "exited" }), "ended");
  assert.equal(animOf({ state: "rate limited" }), "throttled");
  assert.equal(animOf({ state: "idle" }), "idle");
  assert.equal(animOf({ state: "unknown" }), "idle");
});
test("Enter sends a message on a computer, and Return breaks the line on a phone (T-1267)", () => {
  const computer = { matchMedia: (q) => ({ matches: q === "(pointer: fine)" }) };
  const phone = { matchMedia: () => ({ matches: false }) };
  const key = (more) => ({ key: "Enter", ...more });
  assert.equal(enterSends(key({}), computer), true);
  assert.equal(enterSends(key({ shiftKey: true }), computer), false, "Shift+Enter breaks the line");
  assert.equal(enterSends(key({ altKey: true }), computer), false);
  assert.equal(enterSends(key({}), phone), false, "a phone's Return is its only new line");
  assert.equal(enterSends(key({ shiftKey: true }), phone), false);
  for (const win of [computer, phone]) {
    assert.equal(enterSends(key({ ctrlKey: true }), win), true);
    assert.equal(enterSends(key({ metaKey: true }), win), true);
    assert.equal(enterSends(key({ isComposing: true }), win), false, "an IME's Enter commits its text");
    assert.equal(enterSends(key({ keyCode: 229 }), win), false, "Safari's late IME Enter");
  }
  assert.equal(enterSends({ key: "a" }, computer), false);
});
test("the bottom inset goes while the visible area is shorter than the window: a keyboard", () => {
  assert.equal(keyboardUp({ height: 508 }, 844), true);
  assert.equal(keyboardUp({ height: 844 }, 844), false);
  // A collapsed address bar moves both; Android resizes the window itself.
  assert.equal(keyboardUp({ height: 760 }, 760), false);
  assert.equal(keyboardUp({ height: 820 }, 844), false, "less than a keyboard is not one");
  assert.equal(keyboardUp(undefined, 844), false);
  assert.equal(keyboardUp({ height: 0 }, 844), false);
});

// The Notes list's Summary card (T-1208) reads a note as the desk's
// `summary.rs` does: boxes under a `Summary` heading only, a fenced block
// skipped, a deeper heading inside the section, a box flipped in place.
test("a note's Summary boxes are read and flipped as the desk reads them", async () => {
  const { extract, toggle } = await import("./summary.js");
  const body = "# Plan\n\n- [ ] not the summary's\n\n## Summary\n- [ ] one\n* [x] two\nwords\n```\n- [ ] code\n```\n### Deeper\n1. [X] three\n- [ ]\n## Other\n- [ ] no\n";
  assert.deepEqual(extract(body), [
    { line: 5, text: "one", done: false },
    { line: 6, text: "two", done: true },
    { line: 12, text: "three", done: true },
    { line: 13, text: "", done: false },
  ]);
  assert.deepEqual(extract("## summary ##\n- [ ] any case\n# Summary of the rest\n- [ ] not this\n"), [{ line: 1, text: "any case", done: false }]);
  assert.deepEqual(extract("Summary\n- [ ] no heading\n"), []);
  assert.equal(toggle(body, 5).split("\n")[5], "- [x] one");
  assert.equal(toggle(body, 12).split("\n")[12], "1. [ ] three");
  assert.equal(toggle(body, 7), undefined, "a line with no box writes nothing");
  assert.equal(toggle(body, 99), undefined);
  assert.equal(toggle("## Summary\r\n  - [ ] kept\r\n", 1), "## Summary\r\n  - [x] kept\r\n", "every other byte stays");
  assert.equal(toggle(toggle(body, 6), 6), body);
});

test("subtasks follow only whole Summary keys, with no inferred state from the saved mark", async () => {
  const { extract, toggle } = await import("./summary.js");
  const { blocks } = await import("./markdown.js");
  const body = [
    "- [ ] T-12", "## Summary", "- [x] T-12", "   * [ ] T-12   ", "123456789) [X] p-01abcd23",
    "+ [ ] T-12: title", "- [x] other/T-12", "- [ ] T-12 T-13", "- [ ] P-01ABCDIL", "- [ ] P-abc",
    "- [ ] [T-12](url)", "- [ ] T-1", "~~~", "- [ ] T-12", "~~~", "## Next", "- [ ] T-12",
  ].join("\r\n");
  const link = { note: "a", rev: 4, line: 2, key: "T-12", state: "linked", title: "Open", done: false };
  const source = { id: "a", rev: 4, subtasks: [
    link, { ...link, line: 3, done: true, title: "Fixed", archived: true },
    { ...link, line: 4, key: "p-01abcd23", state: "unavailable", archived: true, done: true },
    { ...link, line: 11, key: "T-1", state: "this_ticket", done: true },
  ] };
  const boxes = extract(body, source);
  const children = boxes.filter(b => b.child);
  assert.deepEqual(children.map(b => [b.line, b.child.label, b.child.title, b.done]), [
    [2, "", "Open", false], [3, "archived", "Fixed", true],
    [4, "unavailable", undefined, undefined], [11, "this ticket", undefined, false],
  ]);
  assert.equal(extract(body)[0].done, true, "an older host uses the literal mark");
  assert.equal(toggle(body, 2), body.replace("[x] T-12", "[ ] T-12"));
  for (const b of children) assert.equal(toggle(body, b.line, true), undefined);
  for (const b of boxes.filter(b => !b.child)) assert.equal(toggle(body, b.line, true), toggle(body, b.line));
  const reader = blocks(body, true, new Map(children.map(b => [b.line, b])));
  assert.deepEqual(reader.filter(b => b.item?.child).map(b => b.item.child), children);
  assert.equal(reader[0].item.task, false, "a key outside Summary is untouched");
  for (const changed of [{ note: "b" }, { rev: 3 }, { line: 3 }, { key: "T-13" }, { done: null }]) {
    const [row] = extract(body, { ...source, subtasks: [{ ...link, ...changed }] });
    assert.deepEqual(row.child, { label: "pending" });
    assert.equal(row.done, undefined);
  }
});

function storyPhone(t) {
  const made = phoneWrites(t);
  const { store, ticket, base, entry } = made;
  base.features.push("summary_subtasks");
  entry.summarySubtasks = true;
  Object.assign(ticket, { noted: "one", notes: 1 });
  const description = "## Summary\n- [ ] T-12\n- [ ] Approve T-12";
  const row = { id: "n", name: "Plan", rev: 1 };
  const child = { note: "n", rev: 1, line: 1, key: "T-12", state: "linked", done: true, title: "Doctor fix", archived: true };
  const reply = { result: "notes", ticket: "x", notes: [row], description, subtasks: [child] };
  const book = store.noteBook();
  const boxes = () => store.summaryRows(ticket, book.entry("x").rows[0], book.body("x", "n"));
  return { ...made, child, reply, row, book, boxes };
}

test("a helper's Summary supplies neither automatic rows nor manual presses", t => {
  const { store, ticket, base, reply, row, book, boxes } = storyPhone(t);
  store.onNotes("notes:x:one", reply);
  const seen = { ...boxes()[1], note: row.id, rev: row.rev };
  const helper = { ...row, helper: true };
  book.read(ticket.id, { note: helper, text: reply.description });
  assert.deepEqual(boxes(), []);
  store.tickSummary(ticket.id, row.id, seen.line, seen);
  assert.equal(base.sent.some(request => request.op === "write_note"), false);
  assert.deepEqual(store.noteMail.items, []);
});

test("subtask presses and obsolete manual presses send no edit and queue no letter", t => {
  const { store, base, entry, ticket, row, reply, book, boxes, mail, last } = storyPhone(t);
  store.onNotes("notes:x:one", reply);
  const [child, manual] = boxes().map(b => ({ ...b, note: "n", rev: 1 }));
  const tick = (box, line = box.line) => store.tickSummary("x", "n", line, box);
  const writes = () => base.sent.filter(b => b.op === "write_note");
  tick(child);
  tick({ ...child, child: undefined, done: false });
  tick(manual, child.line);
  tick({ ...manual, note: "other" });
  tick({ ...manual, rev: 0 });
  tick({ ...manual, text: "Earlier approval" });
  tick({ ...manual, done: true });
  store.tickSummary("x", "n", 2);
  const pending = store.noteMail.add("ctl-a", { ticket: "x", note: "n", rev: 1, text: reply.description.replace("T-12", "T-13") });
  tick(manual);
  for (const text of [pending.text, reply.description]) {
    const [waiting] = store.summaryRows(ticket, row, text, pending);
    assert.deepEqual(waiting.child, { label: "pending" });
  }
  store.noteMail.remove(pending.id);
  ticket.noted = "two";
  tick(manual);
  assert.equal(boxes()[0].child.label, "pending");
  store.onNotes("notes:x:two", { ...reply, notes: [{ ...row, rev: 2 }], description: reply.description.replace("Approve ", "") });
  tick(manual);
  tick({ ...manual, rev: 2, text: "T-12" });
  assert.equal(boxes()[0].child.label, "pending", "the old result cannot match a new revision");
  book.read("x", { note: row, text: reply.description });
  assert.equal(book.entry("x").rows[0].rev, 2);
  entry.collects = true;
  store.live = false;
  tick(child);
  tick({ ...manual, rev: 2, text: "T-12" });
  assert.deepEqual([writes(), mail, store.noteMail.items], [[], [], []]);
  store.live = true;
  entry.collects = false;
  store.onNotes("notes:x:two", { ...reply, notes: [{ ...row, rev: 3 }] });
  tick(manual);
  assert.deepEqual(writes(), [], "same words on another revision still require a new press");
  tick({ ...manual, rev: 3 });
  assert.equal(last("write_note").body.text, reply.description.replace("[ ] Approve", "[x] Approve"));
  assert.equal(last("write_note").body.rev, 3);
});

test("subtasks expire on stamp changes, trimmed lists and a downgrade", async t => {
  const { NoteBook } = await import("./notes.js");
  const { store, base, ticket, reply, book, boxes } = storyPhone(t);
  store.onNotes("notes:x:one", reply);
  assert.equal(boxes()[0].child.title, "Doctor fix");
  const back = new NoteBook();
  back.restore(JSON.parse(JSON.stringify(book.stored())));
  assert.deepEqual(back.entry("x").subtasks, reply.subtasks);
  ticket.noted = "two";
  store.onNotes("notes:x:two", { ...reply, subtasks: undefined });
  store.onNotes("notes:x:one", reply);
  assert.deepEqual(boxes()[0].child, { label: "pending" });
  assert.equal(JSON.stringify(book.stored()).includes("Doctor fix"), false);
  base.features = base.features.filter(f => f !== "summary_subtasks");
  store.onNotes("notes:x:two", reply);
  assert.deepEqual(boxes()[0], { line: 1, text: "T-12", done: false });
  assert.equal(book.current("x", "two", true), false, "an upgrade asks even when the stamp matches");
});

test("subtask shelf recovery replaces stale answers with a live read even at the same stamp", t => {
  const { store, base, ticket, child, reply, book, boxes, last } = storyPhone(t);
  store.live = false;
  store.takeShelved({ kind: "notes", ticket: "x", at: 10, notes: reply, bodies: [] });
  assert.equal(boxes()[0].child.label, "archived");
  assert.deepEqual(book.stored(), []);
  store.live = true;
  assert.equal(boxes()[0].child.label, "pending");
  Store.prototype.loadNotes.call(store);
  assert.equal(base.has("notes"), true);
  last("notes").reply({ ...reply, subtasks: [{ ...child, state: "unavailable" }] });
  assert.deepEqual(boxes()[0].child, { label: "unavailable" });
  assert.equal(book.current("x", ticket.noted, true), true);
  assert.equal(JSON.stringify(boxes()).includes("Doctor fix"), false);
});

// T-1476: a column whose `Filed here` is off takes no ticket from this page:
// the sheet offers the columns that do, and filing from a closed one lands
// where `o` there would, the nearest open column to its left, then right.
test("a closed column files into its nearest open neighbour", () => {
  const board = new BoardState();
  board.update({
    title: "b",
    columns: ["TODO", "IN PROGRESS", "REVIEW", "DONE"],
    closed_columns: ["IN PROGRESS", "REVIEW"],
    default_column: "TODO",
    tickets: [],
  });
  assert.deepEqual(board.open(), ["TODO", "DONE"]);
  assert.equal(board.filing("REVIEW"), "TODO");
  assert.equal(board.filing("DONE"), "DONE");
  assert.equal(board.landing(), "TODO");
  board.update({ title: "b", columns: ["REVIEW", "DONE"], closed_columns: ["REVIEW"], default_column: "REVIEW", tickets: [] });
  assert.equal(board.filing("REVIEW"), "DONE", "none to its left: the right");
  assert.equal(board.landing(), "DONE");
  assert.deepEqual(board.snapshot().closed_columns, ["REVIEW"], "remembered with the board");
  board.update({ title: "b", columns: ["TODO"], tickets: [] });
  assert.deepEqual(board.open(), ["TODO"], "an older host closes nothing");
});

test("a replayed submission never clears newly typed or returned words and pictures", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board", ticket("one", "session"));
  entry.draft = "same words";
  sessions.sent(entry, 1, "inc");
  const submit = () => sessions.reply(entry, { result: "delivery", status: "submitted" }, 1, "inc");
  submit();
  entry.draft = "same words";
  entry.pictures.push({ id: "new" });
  submit();
  assert.equal(entry.draft, "same words");
  assert.equal(entry.pictures.length, 1);
  entry.draft = "";
  sessions.reply(entry, { result: "delivery", status: "rejected" }, 1, "inc");
  submit();
  assert.equal(entry.draft, "");
  assert.deepEqual(entry.failed.map(m => m.text), ["same words"]);
  assert.equal(entry.receipt.status, "rejected");
  assert.equal(entry.pictures.length, 1);
});

test("a confirmed late drop after a second send marks only the original message, once", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board", ticket("one", "session"));
  for (const [id, words] of [[1, "first"], [2, "second"]]) {
    entry.draft = words;
    sessions.sent(entry, id, "inc");
    sessions.reply(entry, { result: "delivery", status: "submitted" }, id, "inc");
  }
  entry.draft = "third draft";
  const reject = () => sessions.reply(entry, { result: "delivery", status: "rejected" }, 1, "inc");
  reject();
  assert.equal(entry.draft, "third draft");
  assert.equal(entry.returned, undefined);
  assert.deepEqual(entry.failed.map(m => m.text), ["first"]);
  sessions.unfail(entry.failed[0]); // the person discarded it
  reject();
  assert.deepEqual(entry.failed, []);
  assert.deepEqual(ghostsOf(entry).map(r => r.text), ["second"]);
});

// T-1476: a second prompt sent before the first is in the conversation
// keeps the first one's ghost; each goes once its own row lands, in order.
test("two quick prompts are two ghosts until each lands", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board-a", ticket("one", "session-a"));
  entry.chat = { conversation: "c", rows: [{ at: 0, kind: "prompt", text: "old" }], end: 50, floor: null };
  sessions.sent(entry, 1, "inc", "prompt", "first");
  sessions.reply(entry, { result: "delivery", status: "submitted" }, 1);
  sessions.sent(entry, 2, "inc", "prompt", "second");
  assert.deepEqual(ghostsOf(entry).map((r) => r.text), ["first", "second"]);
  // The earlier one's own answer still reaches it.
  sessions.reply(entry, { result: "delivery", status: "submitted" }, 2);
  sessions.reply(entry, { result: "delivery", status: "input_sent" }, 1);
  assert.equal(ghostsOf(entry)[0].status, "submitted", "a stale reply cannot regress the first send");
  entry.chat.rows.push({ at: 60, kind: "reply", text: "working" });
  land(entry);
  assert.deepEqual(ghostsOf(entry).map((r) => r.text), ["first", "second"], "a reply lands no prompt");
  entry.chat.rows.push({ at: 70, kind: "prompt", text: "first" });
  land(entry);
  assert.deepEqual(ghostsOf(entry).map((r) => r.text), ["second"]);
  entry.chat.rows.push({ at: 80, kind: "prompt", text: "second" });
  land(entry);
  assert.deepEqual(ghostsOf(entry), []);
  assert.deepEqual(entry.ghosts, [], "landed ghosts are let go");
});

// The phone can send while an older transcript read is still in flight.
function sentBeforePage(...texts) {
  const sessions = new Sessions();
  const entry = sessions.get("board", ticket("one", "session"));
  entry.chat = { conversation: "c", rows: [], end: 50 };
  for (const [index, text] of texts.entries()) {
    sessions.sent(entry, index + 1, "inc", "prompt", text);
    sessions.reply(entry, { result: "delivery", status: "submitted" });
  }
  return entry;
}

test("a submitted prompt lands in a new conversation after the page's stale cursor", () => {
  const entry = sentBeforePage("Continue");
  const asked = tailAsk(entry.chat);
  entry.chat = mergePage(entry.chat, asked, { conversation: "c2", from: 0, end: 30, rows: [
    { at: 0, kind: "prompt", text: "Worker finished" },
    { at: 10, kind: "prompt", text: "Continue" },
  ] });
  land(entry);
  assert.deepEqual(ghostsOf(entry), []);
});

// These are the phone rows emitted by the provider adapters, after decoding
// their native records. Exercise the page merge that calls land in the store.
for (const [form, sent, kind, text] of [
  ["Claude command with arguments", "/effort   xhigh", "notice", "/effort xhigh"],
  ["Claude expanded skill", "/review   the  plan", "notice", "/review the  plan"],
  ["Claude mid-turn queued_command", "also, is there a way to prevent the jump?", "prompt", "also, is there a way to prevent the jump?"],
  ["Codex user input_text", "fix the bug", "prompt", "fix the bug"],
  ["agy USER_EXPLICIT input", "Answer the question on this ticket", "prompt", "Answer the question on this ticket"],
]) {
  test(`the ${form} row replaces only its send`, () => {
    const entry = sentBeforePage("Other words", sent);
    const append = (at, kind, text) => {
      entry.chat = mergePage(entry.chat, tailAsk(entry.chat), {
        conversation: "c", from: at, end: at + 10, rows: [{ at, kind, text }],
      });
      land(entry);
    };
    append(50, "tool", "Read plan.md");
    assert.equal(ghostsOf(entry).length, 2);
    append(60, kind, text);
    assert.deepEqual(ghostsOf(entry).map(r => r.text), ["Other words"]);
  });
}

test("a delayed wake or notice leaves the sent bubble until its prompt arrives", () => {
  const entry = sentBeforePage("Yes same as tui");
  entry.chat.rows.push({ at: 50, kind: "prompt", text: "Worker finished" }, { at: 60, kind: "notice", text: "interrupted" });
  land(entry);
  assert.deepEqual(ghostsOf(entry).map(r => r.text), ["Yes same as tui"]);
  entry.chat.rows.push({ at: 70, kind: "prompt", text: "Yes same as tui" });
  land(entry);
  assert.deepEqual(ghostsOf(entry), []);
});

test("two identical sends consume distinct rows even across repeat reads", () => {
  const entry = sentBeforePage("Continue", "Continue");
  entry.chat.rows.push({ at: 50, kind: "prompt", text: "Continue" });
  land(entry);
  assert.deepEqual(ghostsOf(entry).map(r => r.id), [2]);
  entry.chat.rows = structuredClone(entry.chat.rows);
  land(entry);
  assert.deepEqual(ghostsOf(entry).map(r => r.id), [2]);
  entry.chat.rows.push({ at: 60, kind: "prompt", text: "Continue" });
  land(entry);
  assert.deepEqual(ghostsOf(entry), []);
});

test("two identical pastes each need their own transcript row", () => {
  const paste = "BOT\tBOT\r\n\r\n⚠\uFE0F Check  this 👩‍💻";
  const text = "BOTBOT\n\n⚠ Check  this 👩💻";
  const entry = sentBeforePage(paste, paste);
  entry.chat.rows.push({ at: 50, kind: "prompt", text });
  land(entry);
  entry.chat.rows = structuredClone(entry.chat.rows);
  land(entry);
  assert.deepEqual(ghostsOf(entry).map(r => [r.id, r.text, r.status]), [[2, paste, "submitted"]]);
  entry.chat.rows.push({ at: 60, kind: "prompt", text });
  land(entry);
  assert.deepEqual(ghostsOf(entry), []);
});

test("nearby prompts leave an undelivered paste and its tick alone", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board", ticket("one", "session"));
  const paste = "BOT BOT\n⚠\uFE0F Check  this";
  sessions.sent(entry, 1, "inc", "prompt", paste);
  entry.chat = { conversation: "c", rows: [
    { at: 0, kind: "prompt", text: "BOTBOT\n⚠ Check  this" },
    { at: 10, kind: "prompt", text: "BOT BOT ⚠ Check  this" },
    { at: 20, kind: "prompt", text: "BOT BOT\n⚠ Check this" },
    { at: 30, kind: "prompt", text: "BOT BOT\nCheck  this" },
  ] };
  land(entry);
  assert.deepEqual(ghostsOf(entry).map(r => [r.text, r.status]), [[paste, "awaiting_delivery"]]);
});

test("a wake and the second send on one page consume only the second receipt", () => {
  const entry = sentBeforePage("Hold this", "Read the plan");
  entry.chat.rows.push({ at: 50, kind: "prompt", text: "Worker finished" }, { at: 60, kind: "prompt", text: "Read the plan" });
  land(entry);
  assert.deepEqual(ghostsOf(entry).map(r => r.text), ["Hold this"]);
});

test("a late identical wake belongs to the crown and an older matching row stays history", () => {
  const entry = sentBeforePage("Continue");
  entry.chat.rows.push({ at: 0, ms: 10, kind: "prompt", text: "Continue" },
    { at: 50, ms: 10000, kind: "prompt", text: "Continue" });
  entry.chat.acts = [{ ms: 10000, words: wordsKey("Continue"), text: "Worker woke the crown" }];
  land(entry);
  assert.equal(ghostsOf(entry).length, 1);
  entry.chatPendingTail = { conversation: "c", floor: 100, rows: [{ at: 100, ms: 30000, kind: "prompt", text: "Continue" }] };
  land(entry);
  assert.equal(ghostsOf(entry).length, 0);
});

test("a recovered queued receipt waits for its own row across later polls and sends", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board", ticket("one", "session"));
  entry.chat = { conversation: "c", end: 10, rows: [] };
  sessions.sent(entry, 1, "inc", "prompt", "First");
  sessions.lost();
  sessions.sent(entry, 2, "inc", "prompt", "Second");
  sessions.reply(entry, { result: "delivery", status: "queued" }, 1);
  entry.chat.rows.push({ at: 10, kind: "prompt", text: "Second" });
  land(entry);
  assert.deepEqual(ghostsOf(entry), []);
  sessions.reply(entry, { result: "delivery", status: "submitted" }, 1);
  assert.deepEqual(ghostsOf(entry).map(r => r.text), ["First"]);
  entry.chat.rows.push({ at: 20, kind: "prompt", text: "First" });
  land(entry);
  assert.deepEqual(ghostsOf(entry), []);
});

test("match the sent attachment link, command notice and shell rendering", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board", ticket("one", "session"));
  entry.chat = { conversation: "c", end: 10, rows: [] };
  sessions.sent(entry, 1, "inc", "prompt", "See [Image #1]", "See [Image #1](mesimon-attachment:image-a)");
  entry.chat.rows.push({ at: 10, kind: "prompt", text: "See [Image #1](mesimon-attachment:image-b)" });
  land(entry);
  assert.equal(ghostOf(entry).text, "See [Image #1]");
  entry.chat.rows.push({ at: 20, kind: "prompt", text: "See [Image #1](mesimon-attachment:image-a)" });
  land(entry);
  assert.equal(ghostOf(entry), undefined);
  for (const [id, text, kind, display] of [
    [2, "!ls", "prompt", "! ls"], [3, "/effort high", "notice", "/effort high"], [4, "/clear", "notice", "conversation cleared"],
  ]) {
    sessions.sent(entry, id, "inc", "prompt", text);
    if (text === "/clear") entry.chat = { conversation: "new", end: 5, rows: [] };
    entry.chat.rows.push({ at: entry.chat.end, kind, text: display });
    land(entry);
    assert.equal(ghostOf(entry), undefined, text);
  }
});

test("a host failure marks the earlier bubble even when the new host reuses its command id", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board", ticket("one", "session"));
  sessions.sent(entry, 1, "first host", "prompt", "First");
  sessions.lost();
  sessions.sent(entry, 1, "new host", "prompt", "Second");
  sessions.reply(entry, { result: "delivery", status: "unknown" }, 1, "first host");
  assert.deepEqual(ghostsOf(entry).map(r => r.text), ["Second"]);
  assert.deepEqual(entry.failed.map(m => [m.text, m.status]), [["First", "unknown"]]);
  sessions.reply(entry, { result: "taken_back", text: "Second" }, 1, "new host");
  assert.deepEqual(ghostsOf(entry), []);
  assert.equal(entry.draft, "Second");
});

// T-1515: CROWN.md rows arrive in additive `reply.crown_docs`, lead read-only
// without displacing Description, keep active note selection stable across
// crown/uncrown, and preserve `description: true` when reopening a withdrawn
// Description edit.
test("crown.md rows lead notes read-only while the first regular note stays Description", async () => {
  globalThis.matchMedia ||= () => ({ matches: false });
  const { NoteBook, NoteMail, isCrownRow } = await import("./notes.js");
  const { Store } = await import("./store.js");
  const book = new NoteBook();
  const crownDocs = [
    { id: "crown:global", name: "♛ global CROWN.md", by: "you", at: 10, rev: 1 },
    { id: "crown:board", name: "♛ board CROWN.md", by: "you", at: 20, rev: 2 },
  ];
  const regularNotes = [
    { id: "n1", name: "Initial brief", by: "you", at: 30, rev: 1 },
    { id: "n2", name: "Follow-up", by: "agent", at: 40, rev: 1 },
  ];

  const store = Object.assign(Object.create(Store.prototype), {
    active: { pin: { board: "b1" }, notes: true },
    live: true,
    connection: { features: ["notes"], has: () => false, request: () => {} },
    board: new BoardState(),
    noteMail: new NoteMail(),
    noteBooks: new Map([["b1", book]]),
    noteBook() {
      return book;
    },
    emit() {},
  });

  // 1. Uncrowned first: select `n1` (Description at pane index 1).
  book.listed("t1", { notes: regularNotes, description: "Initial brief\n\nBody." }, "s0", 90);
  store.board.update({
    title: "B",
    columns: ["TODO"],
    tickets: [{ id: "t1", key: "T-1", title: "Crown", column: "TODO", crown: false, notes: 2, noted: "s0" }],
  });
  store.showPane("t1", 1);
  assert.equal(store.pane.key, "n1");
  assert.equal(store.panesOf(store.board.tickets[0])[store.paneAt(store.board.tickets[0])].key, "n1");

  // 2. Crowned with additive `crown_docs`: `crown:*` rows prepend at indices 1..2,
  // while active selection stays pinned to `n1` (now index 3) by stable key!
  book.listed(
    "t1",
    { notes: regularNotes, crown_docs: crownDocs, description: "Initial brief\n\nBody." },
    "s1",
    100,
  );
  store.board.update({
    title: "B",
    columns: ["TODO"],
    tickets: [{ id: "t1", key: "T-1", title: "Crown", column: "TODO", crown: true, notes: 4, noted: "s1" }],
  });
  assert.equal(book.body("t1", "crown:global"), undefined, "description belongs to n1, not crown:global");
  assert.equal(book.body("t1", "n1"), "Initial brief\n\nBody.");
  book.read("t1", { note: crownDocs[0], text: "## Summary\n- [ ] do not extract into ticket summary\n" }, 101);
  assert.equal(book.body("t1", "crown:global"), "## Summary\n- [ ] do not extract into ticket summary\n");
  assert.deepEqual(book.entry("t1").rows.map(isCrownRow), [true, true, false, false]);

  const t1 = store.board.tickets[0];
  const panes = store.panesOf(t1);
  assert.deepEqual(
    panes.map((p) => ({ name: p.name, title: p.title, crown: !!p.crown })),
    [
      { name: "Transcript", title: undefined, crown: false },
      { name: "♛ global CROWN.md", title: "♛ global CROWN.md", crown: true },
      { name: "♛ board CROWN.md", title: "♛ board CROWN.md", crown: true },
      { name: "Description", title: "Description", crown: false },
      { name: "Note · Follow-up", title: "Follow-up", crown: false },
    ],
  );
  assert.equal(store.paneAt(t1), 3, "selection follows n1 by key instead of shifting to crown:global");

  // 3. CROWN.md rows refuse editSheet and summary ticks; n1 opens as Description,
  // and reopening a withdrawn Description edit keeps `description: true`.
  store.editNote("t1", "crown:global");
  assert.equal(store.noteDraft, undefined);
  store.tickSummary("t1", "crown:global", 1);
  store.editNote("t1", "n1");
  assert.equal(store.noteDraft?.description, true);
  assert.equal(store.noteDraft?.note, "n1");

  const queuedDesc = store.noteMail.add(
    "b1",
    { ticket: "t1", key: "T-1", note: "n1", name: "Initial brief", rev: 1, text: "Edited brief" },
    110,
    { id: "env-desc" },
  );
  store.reopenNote(queuedDesc);
  assert.equal(store.noteDraft?.description, true, "reopened withdrawn Description stays Description under crown_docs");

  // 4. Uncrowning while reading `crown:global` falls back cleanly to Description (never clamping to n2),
  // and uncrowning while reading `n2` keeps `n2` selected by key.
  store.showPane("t1", 1);
  assert.equal(store.pane.key, "crown:global");
  book.listed("t1", { notes: regularNotes, description: "Initial brief\n\nBody." }, "s2", 120);
  store.board.update({
    title: "B",
    columns: ["TODO"],
    tickets: [{ id: "t1", key: "T-1", title: "Crown", column: "TODO", crown: false, notes: 2, noted: "s2" }],
  });
  assert.equal(
    store.panesOf(store.board.tickets[0])[store.paneAt(store.board.tickets[0])].key,
    "n1",
    "removed crown:* pane falls back to Description rather than clamping onto trailing note",
  );

  // 5. T-1554: board.hasCrownDocs tracks tri-state `reply.has_crown_docs` (null when omitted by older host).
  assert.equal(store.board.hasCrownDocs, null, "absent has_crown_docs stays null on older host");
  assert.equal("has_crown_docs" in store.board.snapshot(), false);
  store.board.update({
    title: "B",
    columns: ["TODO"],
    has_crown_docs: false,
    tickets: [{ id: "t1", key: "T-1", title: "Crown", column: "TODO", crown: false, notes: 2, noted: "s2" }],
  });
  assert.equal(store.board.hasCrownDocs, false);
  assert.equal(store.board.snapshot().has_crown_docs, false);
  store.board.update({
    title: "B",
    columns: ["TODO"],
    has_crown_docs: true,
    tickets: [{ id: "t1", key: "T-1", title: "Crown", column: "TODO", crown: false, notes: 2, noted: "s2" }],
  });
  assert.equal(store.board.hasCrownDocs, true);
  assert.equal(store.board.snapshot().has_crown_docs, true);
});

// ---- the hand bar (T-1598) ---------------------------------------------------
import { boxHands, handDone, handSource, markMore, proposalsToRead, newestOpen, nextVisit, revealHand, revealTop, walkFrom, withVisit, PILL_CUT } from "./transcript.js";
import { handCounts, needsYou, newHands } from "./board.js";
import { keepAtEnd } from "./viewport.js";

test("a visit's stops: open hands in raise order, closed ones kept until it ends, the newest open selected", () => {
  const hands = [
    { id: "h2", ms: 2000, reason: "Which width?" },
    { id: "h1", ms: 1000, reason: "Keep the accent?" },
    { id: "h0", ms: 500, reason: "Old", closed_by: "person", closed_ms: 600 },
    { id: "h3", ms: 3000, reason: "Ship it?" },
  ];
  const first = nextVisit(undefined, handSource({ hands }));
  assert.deepEqual(first.map((h) => h.id), ["h1", "h2", "h3"], "closed before the visit is left out; raise order");
  assert.equal(newestOpen(first), 2, "a visit starts on the newest open hand");
  // Lowered here: the board names it closed, the stop stays and says so.
  const lowered = nextVisit(first, handSource({ hands: hands.map((h) => (h.id === "h3" ? { ...h, closed_by: "person", closed_ms: 3500 } : h)) }));
  assert.deepEqual(lowered.map((h) => [h.id, h.closed_by || ""]), [["h1", ""], ["h2", ""], ["h3", "person"]]);
  assert.equal(newestOpen(lowered), 1);
  // A truncated board cannot prove a missing hand closed, even following a Lower.
  first[0].lowering = true;
  const compacted = nextVisit(first, handSource({ hands: [hands[0]] }));
  assert.deepEqual(compacted.map((h) => [h.id, h.closed_by || ""]), [["h2", ""]]);
  // A hand raised during the visit joins at its end.
  const raised = nextVisit(lowered, handSource({ hands: [...hands, { id: "h4", ms: 4000, reason: "One more" }] }));
  assert.deepEqual(raised.map((h) => h.id), ["h1", "h2", "h3", "h4"]);
  // And the conversation still draws a stop the board stopped sending.
  const drawn = withVisit([hands[0]], compacted);
  assert.deepEqual(drawn.map((h) => h.id), ["h2"]);
  assert.deepEqual(withVisit([hands[0]], lowered).map(h=>h.id), ["h2","h3"], "only a genuine closure is retained");
  assert.equal(withVisit(hands, first), hands, "nothing to add leaves the board's list as it is");
});

test("the hand bar's stops mirror what the conversation draws: the list, else the one hand an older host names", () => {
  assert.deepEqual(handSource({ hand: { ms: 9, reason: "Pick a name" } }).map((h) => h.id), ["board"]);
  // With the board's list present, the single hand is not drawn, so it is no stop.
  assert.deepEqual(handSource({ hands: [{ id: "h1", ms: 1, reason: "A" }], hand: { ms: 9, reason: "Crown's" } }).map((h) => h.id), ["h1"]);
  assert.deepEqual(handSource({}), []);
});

test("a jump: in view does nothing, a row that fits is centred above the pill, a tall one shows its head", () => {
  const height = 400, max = 2000;
  assert.equal(revealTop({ top: 100, height: 80 }, height, 500, max, false), null, "wholly in view");
  assert.equal(revealTop({ top: 300, height: 80 }, height, 500, max, false), null, "in view while following");
  assert.notEqual(revealTop({ top: 300, height: 80 }, height, 500, max, true), null, "under the pill once it shows");
  const usable = height - 8 - PILL_CUT - 8;
  assert.equal(revealTop({ top: -600, height: 80 }, height, 1000, max, true), Math.round(1000 - 600 - (8 + (usable - 80) / 2)));
  assert.equal(revealTop({ top: -600, height: 500 }, height, 1000, max, true), 1000 - 600 - 12, "a tall row: its head 12 px down");
  assert.equal(revealTop({ top: -600, height: 80 }, height, 100, max, true), 0, "clamped at the start");
  assert.equal(revealTop({ top: 5000, height: 80 }, height, 100, max, true), max, "clamped at the end");
});

const chatFrame = (overrides = {}) => chatGeometry({
  box: { left: 0, right: 320, top: 44, bottom: 444 },
  clientHeight: 400, scrollHeight: 1000, scrollTop: 600, screenHeight: 568,
  ...overrides,
});

test("chat intersects keyboard, pane above the mascot and box exactly once", () => {
  assert.equal(chatFrame().usableHeight, 400);
  assert.equal(chatFrame({ outerBottom: 444, visualBottom: 568 }).usableHeight, 400);
  assert.equal(chatFrame({ outerBottom: 420, visualBottom: 380 }).usableHeight, 336);
  const clipped = chatFrame({ outerBottom: 136, visualBottom: 280 });
  assert.equal(clipped.usableBottom, 136);
  assert.equal(clipped.usableHeight, 92);
  assert.equal(clipped.max, 600, "clipping creates no extra native scroll range");
  const fitted = chatFrame({ box: { top: 44, bottom: 136 }, clientHeight: 92, outerBottom: 136, visualBottom: 280 });
  assert.equal(fitted.usableHeight, 92);
  assert.equal(fitted.max, 908);
  assert.equal(chatFrame({ visualBottom: 40 }).usableHeight, 0);
});

test("following, visible overflow and a held page have different boundaries", () => {
  assert.equal(chatFrame({ scrollTop: 576 }).atLatest, false);
  assert.equal(chatFrame({ scrollTop: 576.5 }).atLatest, true);
  assert.equal(chatFrame({ scrollTop: 597.5 }).more, true);
  assert.equal(chatFrame({ scrollTop: 598 }).more, false);
  const fit = chatFrame({ scrollHeight: 380 });
  assert.deepEqual([fit.top, fit.max, fit.remaining, fit.atLatest, fit.more], [0, 0, 0, true, false]);
  assert.equal(chatFrame({ scrollHeight: 400, pending: true }).more, true);
  assert.equal(chatFrame({ awayReader: true }).more, true);
  assert.equal(chatFrame({ scrollTop: -12 }).top, 0);
  assert.equal(chatFrame({ scrollTop: 630 }).remaining, 0);
});

test("the same visible edge bounds the hand, note, pill and fade", () => {
  const editor = { hand: { top: -70, bottom: 340 }, question: { top: 50 },
    controls: { top: 174, bottom: 280 }, editorFoot: 332, noteOffsetHeight: 60 };
  const frame = { editor, outerBottom: 300, visualBottom: 380, screenHeight: 380 };
  const held = chatFrame(frame);
  assert.equal(held.editorDelta, 32, "keep Close with the fields");
  assert.equal(held.noteMaxHeight, 150, "256 visible less 46 for count/Send, 52 for Close and 8 padding");
  const pill = { left: 156, right: 300, top: 244, bottom: 288 };
  const waiting = chatFrame({ ...frame, pending: true, pill, handControls: [pill] });
  assert.equal(waiting.underPill && waiting.inBand, true);
  assert.equal(waiting.noteMaxHeight, held.noteMaxHeight);
  assert.equal(waiting.editorDelta, held.editorDelta);
  assert.equal(chatFrame({ ...frame, pending: true, handControls: [{ ...pill, top: 300, bottom: 344 }] }).inBand, false);
  assert.equal(chatFrame({ editor, screenHeight: 568 }).noteMaxHeight, 284, "half the screen");
  assert.equal(chatFrame({ editor: { ...editor, hand: { top: 32.5, bottom: 340 } } }).editorDelta, -12);
  const short = chatFrame({ editor: { ...editor, controls: { top: 18, bottom: 180 }, editorFoot: 230 },
    outerBottom: 136, visualBottom: 280, screenHeight: 280 });
  assert.equal(short.noteMaxHeight, 44);
  assert.equal(short.editorDelta, 44, "Send wins when neither the controls nor Close fit");
});

test("a later hand closing cannot clamp Send beneath a press on the first hand", () => {
  const delta = (first, bottom) => chatFrame({ scrollTop: 36, editor: {
    first, hand: { top: 40, bottom }, question: { top: 70 },
    controls: { top: 180, bottom: 310 }, editorFoot: 350,
  } }).editorDelta;
  assert.equal(delta(true, 408), -36);
  assert.equal(delta(true, 409), -4, "keep the whole editor when the space above does not fit");
  assert.equal(delta(false, 408), -4, "later hands keep their own edge");
});

test("hiding the composer includes its step only when it fits with the open hand", () => {
  const delta = stepBottom => chatFrame({ editor: {
    hand: { top: 72, bottom: 436 }, question: { top: 80 },
    controls: { top: 160, bottom: 380 }, editorFoot: 432, stepBottom,
  } }).editorDelta;
  assert.equal(delta(), 0);
  assert.equal(delta(472), 28);
  assert.equal(delta(473), 0);
});

test("a fractional note height gives the same cap before and after the note fits", () => {
  const cap = height => chatFrame({ outerBottom: 264, screenHeight: 430, editor: {
    hand: { top: -70, bottom: 455 }, question: { top: 0 },
    controls: { top: 163, bottom: 163 + height + 52 }, editorFoot: 163 + height + 105,
    noteOffsetHeight: height,
  } }).noteMaxHeight;
  assert.equal(cap(161.09375), 107);
  assert.equal(cap(107), 107);
});

test("a short reveal keeps the question and Answer together if they fit", () => {
  const row = { top: 200, height: 95, questionTop: 223, answerBottom: 295 };
  assert.equal(revealTop(row, 92, 100, 600, true), 313);
  assert.equal(revealTop({ ...row, answerBottom: 330, height: 130 }, 92, 100, 600, true), 288,
    "a longer question still starts at the heading");
});

test("a resize before the scroll event hears the reader once, even just after Jump", () => {
  const jumped = chatScrollStep({ top: 100, following: true }, chatFrame(), "placement");
  const moved = chatFrame({ scrollTop: 520 });
  const resize = chatScrollStep(jumped, moved);
  assert.deepEqual(resize, { top: 520, following: false, reader: true });
  assert.equal(chatScrollStep(resize, moved).reader, false, "the late event adds nothing");
  const clamp = chatScrollStep(resize, chatFrame({ scrollHeight: 820 }));
  assert.deepEqual(clamp, { top: 420, following: false, reader: false }, "a shorter page clamps to its end");
  const restored = chatScrollStep(clamp, moved, "placement");
  const caret = chatScrollStep(restored, chatFrame(), "caret");
  assert.deepEqual(chatScrollStep(caret, chatFrame()), { top: 600, following: false, reader: false });
  assert.equal(chatScrollStep(restored, chatFrame()).following, true, "the reader going to the end resumes following");
});

test("coalesced placements use the latest readback and tolerate one pixel without losing a slow drag", () => {
  const placed = chatScrollStep({ top: 600, following: false }, chatFrame({ scrollTop: 180 }), "placement");
  const again = chatScrollStep(placed, chatFrame({ scrollTop: 100 }), "placement");
  const rounded = chatScrollStep(again, chatFrame({ scrollTop: 101 }));
  assert.equal(rounded.reader, false);
  assert.equal(chatScrollStep(rounded, chatFrame({ scrollTop: 102 })).reader, true);
  assert.equal(chatScrollStep(again, chatFrame({ scrollTop: 180 })).reader, true, "returning to an older target is new");
  assert.equal(chatScrollStep({ top: 600, following: true }, chatFrame({ scrollTop: 620 })).reader, false);
});

test("a hand's row is found by its id as data, whatever the id holds", () => {
  const rect = (top, height) => () => ({ top, height, bottom: top + height });
  const rows = ['x"]', "h1"].map((id, i) => ({ dataset: { hand: id }, getBoundingClientRect: rect(-800 + i * 10, 60) }));
  const node = { clientHeight: 400, scrollHeight: 3000, scrollTop: 1000, closest: () => null,
    querySelectorAll: () => rows, getBoundingClientRect: rect(0, 400) };
  const owner = new ChatViewport(node);
  const shown = revealHand(owner, 'x"]', true);
  assert.equal(shown.row, rows[0]);
  assert.equal(node.scrollTop, shown.top);
  assert.equal(revealHand(owner, "gone", true), null);
});

test("markMore separates the pill's rectangle from the full-width 72 px fade band (T-1911)", () => {
  const rect = (left, top, right, bottom) => ({
    left, top, right, bottom, width: right - left, height: bottom - top,
  });
  const run = (controls, { scrollTop = 100, pending = null, pill = rect(220, 344, 381, 388) } = {}) => {
    const dataset = {};
    const node = {
      dataset, clientHeight: 400, scrollHeight: 1000, scrollTop,
      getClientRects: () => [1],
      getBoundingClientRect: () => rect(0, 0, 393, 400),
      parentElement: {
        querySelector: () => pill && ({ getClientRects: () => [1], getBoundingClientRect: () => pill }),
      },
      querySelectorAll: () => controls.map((r) => ({ getBoundingClientRect: () => r })),
    };
    markMore(node, { chatPendingTail: pending, chatFollowing: false }, "live");
    return dataset;
  };
  assert.equal(FADE_PX, 72);
  assert.deepEqual(run([]), { more: "true", strip: "false", covers: "false", handBand: "false" }, "messages alone fade and show the pill");
  assert.deepEqual(run([rect(20, 340, 90, 384)]), { more: "true", strip: "false", covers: "false", handBand: "true" },
    "a button beside the pill keeps the pill and drops the fade");
  assert.deepEqual(run([rect(300, 340, 373, 384)]), { more: "true", strip: "true", covers: "true", handBand: "true" },
    "a button under the pill with nothing waiting hides the pill and drops the fade");
  assert.deepEqual(run([rect(300, 340, 373, 384)], { pending: { rows: [] } }),
    { more: "true", strip: "true", covers: "false", handBand: "true" },
    "a waiting page keeps the pill over the button and still drops the fade");
  assert.deepEqual(run([rect(20, 280, 90, 400 - FADE_PX)]),
    { more: "true", strip: "false", covers: "false", handBand: "false" },
    "a control ending at the top of the 72 px band brings the fade back");
  assert.deepEqual(run([rect(20, 400, 90, 444)]),
    { more: "true", strip: "false", covers: "false", handBand: "false" },
    "a control scrolled below the box brings the fade back");
  assert.deepEqual(run([rect(20, 350, 20, 350)]),
    { more: "true", strip: "false", covers: "false", handBand: "false" },
    "a hidden control with zero size is ignored");
  assert.deepEqual(run([rect(20, 340, 90, 384)], { scrollTop: 599 }),
    { more: "false", strip: "false", covers: "false", handBand: "false" },
    "at the end neither pill nor fade is marked");
});

test("the chip walks from the selected hand to each older one and round to the newest", () => {
  assert.deepEqual([walkFrom(2, 3, false), walkFrom(2, 3, true), walkFrom(1, 3, true), walkFrom(0, 3, true)], [2, 1, 0, 2]);
  assert.equal(walkFrom(0, 1, true), 0);
});

function handStore(t) {
  const emits = [];
  const store = Object.assign(Object.create(Store.prototype), {
    live: true,
    connection: { features: ["transcript"], has: () => false },
    emit() { emits.push(1); },
    sync() {},
    older() { emits.push("older"); },
  });
  store.entry = {
    chatFollowing: true, chatUnread: false, chatScroll: 0,
    handVisit: [{ id: "h1", ms: 1, reason: "A" }, { id: "h2", ms: 2, reason: "B" }, { id: "h3", ms: 3, reason: "C" }],
  };
  return { store, emits };
}

test("byte counts use what a hand sends, keeping written line breaks", async () => {
  const { oneLine, answerLines, byteCount } = await import("./fields.js");
  for (const br of ["\r\n", "\n", "\r"]) {
    assert.equal(oneLine("A" + br + "B\tC"), "A B C");
    assert.equal(answerLines("A" + br + "B\tC"), "A\nB C");
  }
  assert.equal(byteCount(oneLine("A\u2028B\u2029C")), 5);
});

test("decision reads, drafts, receipts and sends stay with the projecting computer", () => {
  const { store } = handStore();
  const requests = [];
  const host = {
    key: "holder", online: true, features: ["hand_decision_v1"],
    request(body, reply, operation) { requests.push({ body, reply, operation }); return requests.length; },
  };
  let route = host;
  Object.assign(store, {
    active: { pin: { board: "seat" } }, handDrafts: new Map(), via: () => route,
    keyOf: conn => conn.key, refresh() {}, visitHands() {},
  });
  const hand = { id: "first", session: "asker", revision: 1, status: "open", waits: true, action: "answer_decision" };
  const ticket = { id: "ticket", agent: { session: "asker" }, hand_board: "holder", person_hands: [hand] };
  assert.equal(store.canAnswerDecision({ ...ticket, agent: null }, hand), false);
  assert.equal(store.canAnswerDecision({ ...ticket, agent: { session: "replacement" } }, hand), false);
  store.openDecision(ticket, hand);
  assert.deepEqual(requests[0].body, { op: "hand_detail", ticket: "ticket", hand: "first" });
  requests[0].reply({ result: "hand_detail", hand: "first", revision: 1, options: ["QA", "Review"] });
  const draft = store.handDraft(ticket, hand);
  Object.assign(draft, { choice: "QA", note: "Run it twice." });
  route = { ...host, key: "other" };
  store.sendDecision(ticket, hand);
  assert.equal(requests.length, 1);
  assert.equal(store.handDraft({ ...ticket, hand_board: "other" }, hand), undefined);
  route = host;
  store.connection.features.push("answer_notes_2048");
  draft.note = "a".repeat(513);
  store.sendDecision(ticket, hand);
  assert.equal(requests.length, 1, "another computer cannot raise this holder's limit");
  assert.match(draft.error, /512 bytes/);
  draft.note = "Run it twice.";
  store.sendDecision(ticket, hand);
  store.sendDecision(ticket, hand);
  assert.equal(requests.length, 2);
  const write = requests[1].body;
  assert.equal(requests[1].operation, write.operation);
  assert.deepEqual(write, { op: "answer_decision", ticket: "ticket", hand: "first", revision: 1,
    operation: draft.operation, option: "QA", note: "Run it twice." });
  requests[1].reply({ result: "rejected", message: "Try again" });
  assert.equal(draft.note, write.note);
  store.sendDecision(ticket, hand);
  const retry = requests[2].body;
  assert.notEqual(retry.operation, write.operation, "refusal retires the operation");
  assert.deepEqual(retry, { ...write, operation: retry.operation });
  store.lostHandDrafts("other");
  assert.equal(draft.pending, true);
  store.lostHandDrafts("holder");
  assert.equal(draft.pending, false);
  assert.equal(draft.note, write.note);
  const receipt = { ...hand, revision: 2, status: "queued", waits: false, action: "", option: "QA", note: write.note };
  requests[2].reply({ result: "hand_decision", hand: hand.id, operation: retry.operation, summary: receipt });
  assert.deepEqual(store.currentHands(ticket), [receipt]);
  store.handDrafts.clear();
  const short = { ...receipt, receipt_omitted: true, option: undefined, note: undefined };
  ticket.person_hands = [short];
  store.readHandReceipt(ticket, short);
  store.readHandReceipt(ticket, short);
  assert.equal(requests.length, 4);
  requests[3].reply({ result: "hand_state", summary: receipt });
  const [full] = store.currentHands(ticket);
  assert.deepEqual([full.option, full.note, full.waits, full.action], ["QA", write.note, false, ""]);
  route = { ...host, features: [] };
  assert.equal(store.decisionConnection(ticket), undefined);
  store.active.pin.grant = "replacement-grant";
  assert.equal(store.handDraft(ticket, hand), undefined);
  store.live = false;
  assert.deepEqual(store.currentHands(ticket), [short]);
});

test("a pinned hand holds the conversation off its end until the reader scrolls, and asks for no earlier page", () => {
  const { store, emits } = handStore();
  const entry = store.entry;
  const { node, owner } = testViewport(store);
  store.handRevealed(entry, { row: { focus() {} }, top: 100 }, { id: "h1" });
  assert.equal(entry.chatFollowing, false);
  assert.deepEqual(entry.handPin, { id: "h1", top: 100 });
  assert.equal(emits.length, 1, "one emit so Jump to latest is drawn");
  // Our own scroll, near the top: no earlier page, still pinned.
  owner.move(100);
  node.scrollTop = 101;
  owner.reconcile(owner.sample());
  assert.equal(entry.handPin?.id, "h1");
  assert.ok(!emits.includes("older"));
  // At the very end, but it is the pin's place: still off the end.
  entry.handPin.top = 600;
  owner.move(600);
  owner.reconcile(owner.sample());
  assert.equal(entry.chatFollowing, false);
  // The reader's own scroll lets the hand go and the usual rules apply.
  node.scrollTop = 597;
  owner.reconcile(owner.sample());
  assert.equal(entry.handPin, undefined);
  assert.equal(entry.chatFollowing, true);
  // Jump to latest clears the ring and the pin.
  entry.handPin = { id: "h1", top: 5 };
  entry.handTarget = "h1";
  store.latest();
  assert.equal(entry.handPin, undefined);
  assert.equal(entry.handTarget, undefined);
  // A row already in view: nothing is written and nothing emitted.
  const before = emits.length;
  entry.chatFollowing = true;
  store.handRevealed(entry, { row: { focus() {} }, top: null }, { id: "h2" });
  assert.equal(entry.chatFollowing, true);
  assert.equal(emits.length, before);
});

test("the bar's selection starts on the newest open hand; steps stop at the ends; the chip wraps", () => {
  const { store } = handStore();
  const entry = store.entry;
  assert.equal(store.handIndex, 2);
  store.stepHand(1);
  assert.equal(entry.handAt, "h3", "no step past the newest");
  store.stepHand(-1);
  store.stepHand(-1);
  store.stepHand(-1);
  assert.equal(entry.handAt, "h1", "no step past the oldest, and no wrap");
  entry.handAt = entry.handTarget = undefined;
  const walk = [];
  for (let i = 0; i < 4; i++) {
    store.walkHand();
    walk.push(entry.handAt);
  }
  assert.deepEqual(walk, ["h3", "h2", "h1", "h3"]);
  assert.match(store.handSaid, /^Hand 3 of 3, waiting on you: C$/);
});

test("the visit survives a dropped connection and ends when the page or the conversation changes", (t) => {
  const was = globalThis.matchMedia;
  globalThis.matchMedia = () => ({ matches: true }); // a phone: the page is open while the ticket is
  t.after(() => { globalThis.matchMedia = was; });
  const card = { id: "t1", key: "T-1", title: "T", agent: { session: "s", state: "idle", hands: [{ id: "h1", ms: 1, reason: "A" }] } };
  const store = Object.assign(Object.create(Store.prototype), {
    live: true, detailOpen: true, active: { pin: { board: "b" } },
    board: { current: card, mode: "agents" },
    entry: { key: "k", chat: { conversation: "c1" } },
  });
  Object.defineProperty(store, "currentTicket", { get: () => card });
  store.visitHands();
  store.entry.handAt = "h1";
  store.live = false;
  store.visitHands();
  assert.equal(store.entry.handVisit.length, 1, "away keeps the stops");
  assert.equal(store.entry.handAt, "h1");
  store.live = true;
  store.entry.chat.conversation = "c2";
  store.visitHands();
  assert.equal(store.entry.handAt, undefined, "a new conversation is a new visit");
  store.detailOpen = false;
  store.visitHands();
  assert.equal(store.entry.handVisit, undefined, "closing the page ends it");
});

test("hands raised between boards: words only for a first hand, the visible conversation's own are the bar's", () => {
  const card = (id, n, own, reason = "Why?") => ({ id, hand: n ? { reason, more: n - 1 } : undefined,
    agent: { hands: Array.from({ length: own }, (_, i) => ({ id: `${id}${i}`, ms: i, reason })) } });
  const before = handCounts([card("a", 0, 0), card("b", 1, 1), card("here", 1, 1)]);
  assert.deepEqual(newHands(before, handCounts([card("a", 1, 1), card("b", 2, 2), card("here", 2, 2)]), "here"),
    [{ ticket: "a", first: true }, { ticket: "b", first: false }]);
  assert.deepEqual(newHands(before, handCounts([card("a", 0, 0), card("b", 1, 1), card("here", 2, 1)]), "here"),
    [{ ticket: "here", sibling: true }], "a rise the conversation does not hold is another session's");
  assert.deepEqual(newHands(before, before, "here"), []);
});

test("a ticket waiting on a hand alone needs you, however long its agent has been idle", () => {
  const now = Date.now();
  const board = new BoardState();
  board.update({ title: "B", columns: ["TODO"], tickets: [
    { id: "hand", key: "T-1", title: "Hand", column: "TODO", created: now - 5 * RECENT_MS,
      agent: { session: "s", state: "idle", provider: "claude", since: now - 3 * RECENT_MS }, hand: { reason: "Pick one", more: 1 } },
    { id: "bare", key: "T-2", title: "No agent", column: "TODO", created: now - 5 * RECENT_MS, hand: { reason: "Old", more: 0 } },
    { id: "quiet", key: "T-3", title: "Quiet", column: "TODO", created: now - 5 * RECENT_MS,
      agent: { session: "q", state: "idle", provider: "claude", since: now - 3 * RECENT_MS } },
  ] });
  assert.deepEqual(board.sections().needs.map((t) => t.id), ["hand", "bare"]);
  assert.equal(board.tickets.filter(needsYou).length, 2);
});

function testViewport(store = placeStore().store) {
  const node = { scrollTop: 300, scrollHeight: 1000, clientHeight: 400, dataset: {},
    getClientRects: () => node.clientHeight ? [1] : [],
    getBoundingClientRect: () => ({ top: node.y, bottom: node.y + node.clientHeight }),
    y: 0, querySelectorAll: () => [], children: [],
    scrollTo({ top, behavior }) {
      assert.equal(behavior, "instant");
      node.scrollTop = Math.max(0, Math.min(node.scrollHeight - node.clientHeight, top));
    } };
  const row = { dataset: { rowKey: "a" }, getBoundingClientRect() {
    const top = node.y - node.scrollTop;
    return { top, bottom: top + 1000, height: 1000 };
  } };
  node.children.push(row);
  const owner = Object.assign(new ChatViewport(node), { entry: store.entry, store, key: "a" });
  owner.commit();
  store.entry.chatPlace = owner.place();
  return { node, row, owner, entry: store.entry, resize: () => owner.layout(owner.sample()) };
}

test("a native caret move keeps reader intent until a deliberate scroll past the editor", () => {
  const { owner, node, entry } = testViewport();
  const field = { closest: () => field, querySelector: () => null };
  node.ownerDocument = { activeElement: field };
  node.contains = el => el === field;
  owner.focus({ target: field });
  node.scrollTop = 600;
  owner.reconcile(owner.sample());
  assert.equal(entry.chatFollowing, false);
  owner.release({ touches: [{}] });
  node.scrollTop = 590;
  owner.reconcile(owner.sample());
  assert.equal(entry.chatFollowing, true);
});

test("attention protects caret moves after Jump or a scroll without reclaiming an editor", () => {
  const { owner, node, entry, resize } = testViewport();
  const field = { closest: selector => selector.includes("#attention") ? field : null };
  node.ownerDocument = { activeElement: field };
  node.contains = el => el === field;
  owner.store.latest();
  resize();
  for (const top of [520, 400]) {
    owner.focus({ target: field });
    assert.equal(owner.released, true);
    node.scrollTop = top;
    owner.reconcile(owner.sample());
    assert.equal(entry.chatFollowing, true, "caret keeps following");
    owner.release({ touches: [{}] });
    node.scrollTop -= 40;
    owner.reconcile(owner.sample());
    assert.equal(entry.chatFollowing, false, "the reader can still leave");
    owner.release({ touches: [{}] });
    node.scrollTop = 600;
    owner.reconcile(owner.sample());
    assert.equal(entry.chatFollowing, true);
  }
});

test("a released editor retains focus but preserves the row through a prepend", () => {
  const { owner, node, row, entry, resize } = testViewport();
  const editor = { querySelector: () => null };
  const field = { closest: () => editor };
  node.ownerDocument = { activeElement: field };
  node.contains = () => true;
  node.scrollTop = 12.5;
  owner.focus({ target: field });
  assert.equal(entry.chatPlace.anchors[0].edge, -412.5, "focus refreshes the caret placement");
  node.scrollTop = 10.5;
  owner.release({ touches: [{}] });
  assert.equal(entry.chatPlace.anchors[0].edge, -410.5, "the release samples the latest caret position");
  node.scrollTop = 10;
  resize();
  assert(Math.abs(node.scrollTop - 10) <= 1);
  node.scrollTop = 0;
  owner.reconcile(owner.sample());
  node.scrollHeight += 800;
  row.getBoundingClientRect = () => ({ top: 800 - node.scrollTop, bottom: 1800 - node.scrollTop });
  resize();
  assert.equal(node.scrollTop, 800);
  assert.equal(entry.chatFollowing, false);
});

test("only opening or focusing the editor takes it back from the reader", () => {
  const { store } = handStore();
  Object.defineProperty(store, "chatShown", { value: true });
  const { owner, entry, resize } = testViewport(store);
  store.latest();
  resize();
  assert.equal(owner.released, true);
  store.showHand("h1", "answer");
  resize();
  assert.equal(owner.released, false, "Answer works without a radio focus event");
  assert.equal(entry.chatFollowing, false);
  owner.release({ touches: [{}] });
  resize();
  assert.equal(owner.released, true, "the open signal is consumed only once");
  owner.focus({ target: { closest: selector => selector.includes("#attention") } });
  assert.equal(owner.released, true, "attention is outside the editor");
  store.showHand("h1", "answer");
  resize();
  owner.node.scrollTop = 300;
  resize();
  assert.equal(owner.released, true, "a reader move without a preceding wheel releases the unfocused hand");
});

test("following drops the editor target but keeps the hand bar selection", () => {
  const { store } = handStore();
  const entry = store.entry;
  entry.handAt = entry.handTarget = "h1";
  entry.chatFollowing = false;
  store.chatScrolled({ top: 600, following: true });
  assert.equal(entry.handTarget, undefined);
  assert.equal(entry.handAt, "h1", "the bar still knows the selection");
});

test("going back to the end, by hand or by Jump, passes every hand open then (T-2044)", () => {
  const { store } = handStore();
  Object.defineProperty(store, "chatShown", { value: true });
  const entry = store.entry;
  const passed = () => entry.handsPassed && [...entry.handsPassed].sort();
  // At the end all along: a finger that moves nothing has passed no hand.
  store.chatScrolled({ top: 600, following: true });
  assert.equal(passed(), undefined);
  store.chatHeld(entry);
  store.chatScrolled({ top: 600, following: true });
  assert.deepEqual(passed(), ["h1", "h2", "h3"]);
  store.chatScrolled({ top: 598, following: true });
  assert.deepEqual(passed(), ["h1", "h2", "h3"], "still at the end");
  store.chatScrolled({ top: 300, following: false });
  assert.equal(passed(), undefined, "scrolled up, they are held again");
  // A delivery to send again waits on no one, so it is no stop of the bar; its
  // open editor counts, and a hand closed or not open does not.
  const ticket = { id: "t", hand_board: "b", person_hands: ["resend", "shut"].map((id) => ({ id, waits: false })) };
  Object.assign(store, { board: { current: ticket }, active: { pin: { board: "b", grant: "g" } }, handDrafts: new Map() });
  store.handDraft(ticket, { id: "resend" }, true).open = true;
  store.handDraft(ticket, { id: "shut" }, true).open = false;
  entry.handVisit = [{ id: "h1" }, { id: "h2", closed_by: "person" }];
  store.latest();
  assert.deepEqual(passed(), ["h1", "resend"]);
  store.chatScrolled({ top: 300, following: false });
  store.chatScrolled({ top: 600, following: true });
  assert.deepEqual(passed(), ["h1", "resend"]);
});

test("scrolling up drops the open hand target even when following and unread stay unchanged", () => {
  const { store, emits } = handStore();
  Object.defineProperty(store, "chatShown", { value: true });
  store.showHand("h2", "answer");
  const { owner, node, entry, resize } = testViewport(store);
  resize();
  const before = emits.length;
  node.scrollTop = 250;
  owner.reconcile(owner.sample());
  owner.layout(undefined, { reopen: true });
  assert.equal(entry.handTarget, undefined);
  assert.equal(entry.handAt, "h2");
  assert.equal(entry.chatFollowing, false);
  assert.equal(emits.length, before + 1);
  store.chatScrolled({ top: 245, following: false });
  assert.equal(emits.length, before + 1, "no repeated emit");
});

test("the chip returns to the stop scrolled away from before walking to its neighbour", () => {
  const { store } = handStore();
  store.showHand("h2", "chip");
  store.handRevealed(store.entry, { top: 500 }, store.entry.handReveal);
  store.chatScrolled({ top: 300, following: false });
  store.walkHand();
  assert.equal(store.entry.handReveal.id, "h2");
  store.walkHand();
  assert.equal(store.entry.handReveal.id, "h1");
});

test("input without a second focus event takes an answer back from Jump only once", async () => {
  const { store, emits } = handStore();
  Object.defineProperty(store, "chatShown", { value: true });
  const hand = store.handStops[1];
  const draft = { open: true, mode: "answer", detail: { revision: 0 } };
  Object.assign(store, { handDraft: () => draft, handActions: () => ["answer"], decisionConnection: () => null });
  // Get the section's real handlers without mounting the DOM or running layout effects.
  const source = readFileSync(new URL("./transcript.js", import.meta.url), "utf8");
  const Decision = runInNewContext(source.slice(source.indexOf("function Decision("),
    source.indexOf("function ProposalOutcomeActions(")) + "\nDecision", {
    ...await import("./fields.js"), html: (await import("./html.js")).html,
    useRef: () => ({}), useLayoutEffect() {}, handStatus: {},
  });
  const section = Decision({ store, hand, ticket: {} }).find(v => v?.type === "section");
  section.props.onFocusIn();
  assert.equal(store.entry.handTarget, hand.id);
  store.latest();
  const { resize } = testViewport(store);
  resize();
  const before = emits.length;
  section.props.onInput?.();
  assert.equal(store.entry.handTarget, hand.id);
  assert.equal(store.entry.chatFollowing, false);
  resize();
  section.props.onInput?.();
  assert.equal(emits.length, before + 1, "another character leaves the same target alone");
});

test("boundary gestures expire on commit, release or a frame without a touch", t => {
  const frames = [];
  globalThis.requestAnimationFrame = fn => frames.push(fn);
  t.after(() => delete globalThis.requestAnimationFrame);
  const { owner } = testViewport();
  owner.gesture = true;
  owner.commit();
  assert(!owner.gesture, "a placement consumes even a gesture that moved no pixels");
  owner.release({ type: "wheel" });
  assert(owner.gesture);
  frames.shift()();
  assert(!owner.gesture);
  owner.release({ type: "keydown" });
  owner.release({ touches: [{}] });
  frames.shift()();
  assert(owner.gesture, "a finger is still down");
  owner.endGesture();
  assert(!owner.gesture);
  assert(owner.released, "ending a swipe does not reattach the editor");
});

test("a pinned hand resizes into view, then a Jump from the same offset follows again", () => {
  const { node, row, entry, resize, owner } = testViewport();
  row.dataset.hand = "h";
  node.querySelectorAll = selector => selector === "[data-hand]" ? [row] : [];
  row.getBoundingClientRect = () => ({ top: 600 - node.scrollTop, bottom: 680 - node.scrollTop, height: 80 });
  entry.handPin = { id: "h" };
  entry.chatPlace = owner.place(entry.handPin);
  node.clientHeight = 300;
  resize();
  assert(node.scrollTop > 300 && node.scrollTop < 700);
  assert.equal(entry.handPin.top, node.scrollTop);
  owner.reconcile(owner.sample());
  assert.equal(entry.chatFollowing, false);
  owner.move(700);
  owner.store.latest();
  resize();
  node.scrollHeight = 1200;
  resize();
  assert.equal(node.scrollTop, 900);
});

test("promptTier keeps ticket.tier ahead of agent.tier for pending switches and falls back to agent.tier then blank default (T-1597)", () => {
  const board = new BoardState();
  board.update({
    title: "B",
    columns: ["TODO"],
    tiers: [
      { id: "sonnet", name: "Sonnet", provider: "claude" },
      { id: "opus", name: "Opus", provider: "claude" },
    ],
    tickets: [
      { id: "t-agent", key: "T-1", title: "Agent tier only", column: "TODO", agent: { session: "s1", provider: "claude", state: "working", tier: "opus" } },
      { id: "t-switch", key: "T-2", title: "Pending switch", column: "TODO", tier: "sonnet", agent: { session: "s2", provider: "claude", state: "working", tier: "opus" } },
      { id: "t-stale", key: "T-3", title: "Removed ticket tier", column: "TODO", tier: "retired", agent: { session: "s3", provider: "claude", state: "working", tier: "opus" } },
      { id: "t-none", key: "T-4", title: "No tier set", column: "TODO", agent: { session: "s4", provider: "claude", state: "working" } },
    ],
  });
  const store = Object.assign(Object.create(Store.prototype), {
    live: true,
    connection: { features: ["tiers"] },
    board,
    entry: {},
  });
  const withAgentTier = board.tickets[0];
  assert.equal(store.promptTier(withAgentTier), "opus");
  assert.equal(store.switchesTier(withAgentTier), false);

  // B1: pending tier switch on the wire (`ticket.tier !== agent.tier` with no local `entry.tier`) stays visible and switching.
  const pendingSwitch = board.tickets[1];
  assert.equal(store.promptTier(pendingSwitch), "sonnet");
  assert.equal(store.switchesTier(pendingSwitch), true);

  // A `ticket.tier` no longer in `tierChoices` falls back to `agent.tier`.
  const staleTicketTier = board.tickets[2];
  assert.equal(store.promptTier(staleTicketTier), "opus");
  assert.equal(store.switchesTier(staleTicketTier), false);

  store.entry = { tier: "sonnet" };
  assert.equal(store.promptTier(withAgentTier), "sonnet");
  assert.equal(store.switchesTier(withAgentTier), true);

  store.entry = {};
  const withoutTier = board.tickets[3];
  assert.equal(store.promptTier(withoutTier), "");
  assert.equal(store.switchesTier(withoutTier), false);
});

test("offline transcript capability persists via KEPT_FEATURES and older hosts keep panes mounted without chat or screen (T-1597)", async () => {
  const { NoteBook, NoteMail } = await import("./notes.js");
  const book = new NoteBook();
  const board = new BoardState();
  board.update({
    title: "B",
    columns: ["RAISE HAND V2", "TODO", "IN PROGRESS"],
    default_column: "TODO",
    tickets: [
      { id: "t-sleep", key: "T-1", title: "Parked", column: "TODO", notes: 3, noted: "s1", agent: { session: "s1", provider: "claude", state: "sleeping" } },
    ],
  });
  // L7: empty leading column is skipped in favour of non-empty defaultColumn.
  assert.equal(board.column, "TODO");

  const boardFallback = new BoardState();
  boardFallback.update({
    title: "B2",
    columns: ["EMPTY", "TODO", "IN PROGRESS"],
    default_column: "EMPTY",
    tickets: [{ id: "t2", key: "T-2", title: "In progress", column: "IN PROGRESS" }],
  });
  assert.equal(boardFallback.column, "IN PROGRESS");

  const store = Object.assign(Object.create(Store.prototype), {
    active: { pin: { board: "b1" }, transcript: true },
    live: false,
    connection: { features: [] },
    board,
    entry: undefined,
    noteMail: new NoteMail(),
    noteBooks: new Map([["b1", book]]),
    noteBook() {
      return book;
    },
  });
  const parked = board.tickets[0];
  // Modern host remembered `transcript: true` in active pairing, so Chat stays capable away even with no cached entry.chat.
  assert.equal(store.chatCapable, true);
  assert.equal(store.viewOf(parked), undefined);
  assert.deepEqual(
    store.panesOf(parked).filter((p) => p.kind === "unread").map((p) => p.count),
    [3],
  );

  // Older host without `transcript` and no live screen keeps `.panes` mounted while screenShown is false (tab-terminal disabled).
  store.active.transcript = false;
  assert.equal(store.chatCapable, false);
  assert.equal(store.screenShown(parked), false);
  assert.equal(store.viewOf(parked), undefined);
});

// ---- the conversation's place (T-1599) ---------------------------------------
import { ChatViewport, anchorsOf, landTail, restoreAnchor } from "./transcript.js";


test("a burst past one page holds the rows a reader scrolled up is reading, and asks on from the tail's end", () => {
  const row = (at) => ({ at, kind: "reply", text: `r${at}` });
  const held = mergePage(undefined, {}, { conversation: "a", rows: [row(40), row(50)], from: 40, end: 60, next_before: 40 });
  // Following: a burst starts over at the tail, as it always did.
  const burst = { conversation: "a", rows: [row(900), row(910)], from: 900, end: 920, next_before: 900 };
  const followed = landTail(held, undefined, tailAsk(held), burst, true);
  assert.deepEqual(followed.chat.rows.map((r) => r.at), [900, 910]);
  assert.equal(followed.pending, undefined);
  assert.equal(followed.unread, false);
  // Scrolled up: the rows read stay, the tail waits beside them, unread.
  const got = landTail(held, undefined, tailAsk(held), burst, false);
  assert.equal(got.chat, held, "the same rows, not redrawn");
  assert.deepEqual(got.pending.rows.map((r) => r.at), [900, 910]);
  assert.equal(got.unread, true);
  // The next ask is from the tail's end, never the held part's again.
  assert.deepEqual(tailAsk(got.pending || got.chat), { after: 920, conversation: "a" });
  const more = landTail(got.chat, got.pending, tailAsk(got.pending), { conversation: "a", rows: [row(920)], from: 920, end: 930 }, false);
  assert.equal(more.chat, held);
  assert.deepEqual(more.pending.rows.map((r) => r.at), [900, 910, 920]);
  // A new conversation is never held, scrolled up or not.
  const fresh = landTail(more.chat, more.pending, tailAsk(more.pending), { conversation: "b", rows: [row(0)], from: 0, end: 10 }, false);
  assert.equal(fresh.chat.conversation, "b");
  assert.equal(fresh.pending, undefined);
  const freshHeld = landTail(held, undefined, tailAsk(held), { conversation: "b", rows: [row(0)], from: 0, end: 10 }, false);
  assert.equal(freshHeld.chat.conversation, "b");
  assert.equal(freshHeld.pending, undefined);
  // Within one page, what was written since is appended as before.
  const small = landTail(held, undefined, tailAsk(held), { conversation: "a", rows: [row(60)], from: 60, end: 70 }, false);
  assert.deepEqual(small.chat.rows.map((r) => r.at), [40, 50, 60]);
  assert.equal(small.pending, undefined);
  assert.equal(small.unread, true);
  assert.equal(landTail(held, undefined, tailAsk(held), { conversation: "a", rows: [], from: 60, end: 60 }, false).unread, false);
});

function placeStore({ live = true } = {}) {
  const emits = [];
  const store = Object.assign(Object.create(Store.prototype), {
    live,
    connection: { features: ["transcript"], has: () => false },
    emit() { emits.push(1); },
    sync() { emits.push("sync"); },
    older() { emits.push("older"); },
  });
  Object.defineProperty(store, "chatShown", { value: true });
  store.entry = { chatFollowing: false, chatUnread: true, chatScroll: 300, chat: { conversation: "a", rows: [], end: 60 } };
  return { store, emits };
}
const box = top => ({ top, following: chatFrame({ scrollTop: top }).atLatest });

test("while the connection is checked, a reader scrolled up is never taken to the end by a shorter page", () => {
  const { store } = placeStore({ live: false });
  const entry = store.entry;
  // The page drawn away is shorter: the box clamps the reader to its end.
  store.chatScrolled(box(600));
  assert.equal(entry.chatFollowing, false, "still scrolled up");
  assert.equal(entry.chatUnread, true);
  assert.equal(entry.chatScroll, 600);
  // Leaving the end further up is still read while away.
  store.chatScrolled(box(100));
  assert.equal(entry.chatFollowing, false);
  assert.equal(entry.chatScroll, 100);
  // Live again but still drawn as away: the scroll is the shorter page's.
  store.live = true;
  entry.chatAway = true;
  store.chatScrolled(box(600));
  assert.equal(entry.chatFollowing, false, "the page drawn away is still what the box shows");
  // Live and drawn live, the reader's own scroll to the end follows.
  entry.chatAway = false;
  store.chatScrolled(box(600));
  assert.equal(entry.chatFollowing, true);
  assert.equal(entry.chatUnread, false);
});

test("the tail held beside a reader becomes the conversation at the end or on Jump to latest", () => {
  const { store } = placeStore();
  const entry = store.entry;
  const held = entry.chat;
  const tail = { conversation: "a", rows: [{ at: 900, kind: "reply", text: "x" }], end: 910, floor: 900 };
  entry.chatPendingTail = tail;
  store.chatScrolled(box(300));
  assert.equal(entry.chat, held, "mid-way: still the rows read");
  store.chatScrolled(box(600));
  assert.equal(entry.chat, tail);
  assert.equal(entry.chatPendingTail, undefined);
  entry.chat = held;
  entry.chatPendingTail = tail;
  entry.chatFollowing = false;
  store.latest();
  assert.equal(entry.chat, tail);
  assert.equal(entry.chatFollowing, true);
});

test("one chat observer hears a reader before resize, ignores the delayed event and tracks rows", t => {
  const watchers = [];
  globalThis.ResizeObserver = class {
    constructor(fn) { this.fn = fn; this.seen = new Set(); watchers.push(this); }
    observe(el) { this.seen.add(el); } unobserve(el) { this.seen.delete(el); }
  };
  t.after(() => delete globalThis.ResizeObserver);
  const { owner, entry, node, row } = testViewport();
  entry.chatFollowing = true;
  owner.move(600);
  owner.observe();
  owner.observe();
  assert.equal(watchers.length, 1);
  assert.deepEqual([...watchers[0].seen], [node, row]);
  node.scrollTop = 520;
  watchers[0].fn();
  assert.equal(node.scrollTop, 520);
  assert.equal(entry.chatFollowing, false);
  const saved = entry.chatPlace;
  owner.reconcile(owner.sample());
  assert.equal(entry.chatPlace, saved);
  node.children = [{ ...row }];
  owner.observe();
  assert.deepEqual([...watchers[0].seen], [node, ...node.children]);
  // A list without a held place (the terminal's screen) is not moved.
  const screen = { scrollTop: 300, scrollHeight: 1000, clientHeight: 400, children: [], getClientRects: () => [1], addEventListener() {} };
  keepAtEnd(screen, () => false);
  screen.clientHeight = 64;
  watchers.at(-1).fn();
  assert.equal(screen.scrollTop, 300);
});

test("a render keeps the first row in view still drawn where it stood, the pinned hand first", () => {
  // A row's place moves with what is put above it (`shift`) and against
  // the box's offset.
  const node = { scrollTop: 500, getBoundingClientRect: () => ({ top: 0, bottom: 400 }) };
  const el = (rowKey, top, height = 50, hand) => ({ dataset: { rowKey, ...(hand ? { hand } : {}) },
    getBoundingClientRect: () => {
      const y = el.shift + top - (node.scrollTop - el.base);
      return { top: y, bottom: y + height };
    } });
  el.shift = 0;
  el.base = 500;
  node.children = [{ dataset: {}, getBoundingClientRect: () => ({ top: -900, bottom: -880 }) },
    el("a", -100), el("b", -30), el("c", 60, 50, "h1"), el("d", 500)];
  const owner = new ChatViewport(node);
  const anchors = anchorsOf(node, "h1");
  assert.deepEqual(anchors.map((a) => [a.key, a.edge]), [["c", -340], ["b", -430], ["c", -340]], "against the bottom edge");
  assert.equal(anchors[0].pin, true);
  // Rows put above move everything down by 120: the box follows them.
  el.shift = 120;
  assert.deepEqual(restoreAnchor(owner, anchors, 400), { anchor: anchors[0], short: false });
  assert.equal(node.scrollTop, 620);
  el.shift = 120.75;
  restoreAnchor(owner, anchors, 400);
  assert.equal(node.scrollTop, 621, "round fractional prepends before WebKit can truncate them");
  // The pinned row gone, the next one stands in.
  node.children = node.children.filter((c) => c.dataset.rowKey !== "c");
  el.shift = 200;
  assert.equal(restoreAnchor(owner, anchors, 400).anchor.key, "b");
  assert.equal(node.scrollTop, 700);
  assert.equal(restoreAnchor(owner, [{ key: "gone", edge: 0 }], 400), null);
  // A box that cannot scroll that far says so.
  const clamp = Object.getOwnPropertyDescriptor(node, "scrollTop");
  Object.defineProperty(node, "scrollTop", { get: () => clamp.value, set: (v) => (clamp.value = Math.min(v, 750)) });
  el.shift = 300;
  assert.deepEqual(restoreAnchor(owner, anchors, 400).short, true);
  assert.equal(node.scrollTop, 750);
});

test("screen position holds across chrome changes, bottom edge across a keyboard resize", t => {
  globalThis.visualViewport = { height: 844, offsetTop: 0 };
  t.after(() => delete globalThis.visualViewport);
  const { node, entry, resize, owner } = testViewport();
  node.clientHeight = 0;
  resize();
  node.clientHeight = 360;
  node.scrollTop = 0;
  owner.layout(null, { reopen: true });
  assert.equal(node.scrollTop, 300, "still off the end after hiding and reopening");
  node.y = 22;
  node.clientHeight -= 22;
  resize();
  assert.equal(node.scrollTop, 322, "the header grew");
  node.clientHeight -= 40;
  resize();
  assert.equal(node.scrollTop, 322, "the hand bar appeared");
  visualViewport.height -= 220;
  node.clientHeight -= 220;
  resize();
  assert.equal(node.scrollTop, 542);
  visualViewport.height += 220;
  node.clientHeight += 220;
  resize();
  assert.equal(node.scrollTop, 322);
  assert.equal(entry.chatFollowing, false);
});

test("WebKit reports an intermediate keyboard clamp before resize, inside the final range", t => {
  globalThis.visualViewport = { height: 844, offsetTop: 0 };
  t.after(() => delete globalThis.visualViewport);
  const { node, resize, owner, entry } = testViewport();
  visualViewport.height -= 220;
  node.clientHeight -= 220;
  resize();
  assert.equal(node.scrollTop, 520);
  visualViewport.height += 220;
  node.clientHeight += 220;
  node.scrollTop = 480;
  owner.reconcile(owner.sample());
  resize();
  assert.equal(node.scrollTop, 300);
  assert.equal(entry.chatFollowing, false);
  owner.gesture = owner.released = true;
  visualViewport.height -= 220;
  node.clientHeight -= 220;
  node.scrollTop = 260;
  resize();
  assert.equal(node.scrollTop, 260, "a simultaneous gesture still counts");
});

test("dismissal restores the reader even if the keyboard left only unkeyed live words in view", t => {
  globalThis.visualViewport = { height: 844, offsetTop: 0 };
  t.after(() => delete globalThis.visualViewport);
  const { node, row, resize, owner, entry } = testViewport();
  row.getBoundingClientRect = () => ({ top: -node.scrollTop, bottom: 420 - node.scrollTop });
  node.children.push({ dataset: {}, getBoundingClientRect: () => ({ top: 420 - node.scrollTop, bottom: 1000 - node.scrollTop }) });
  entry.chatPlace = owner.place();
  visualViewport.height -= 220;
  node.clientHeight -= 220;
  resize();
  assert.equal(node.scrollTop, 520);
  assert.equal(anchorsOf(node), undefined);
  visualViewport.height += 220;
  node.clientHeight += 220;
  resize();
  assert.equal(node.scrollTop, 300);
});

test("only the pre-diff scroll counts when replacing rows temporarily clamps the browser", () => {
  const { node, entry, owner } = testViewport();
  entry.chatFollowing = true;
  owner.move(600);
  const before = owner.sample();
  node.scrollTop = 0;
  node.scrollHeight = 1400;
  owner.layout(before);
  assert.equal(node.scrollTop, 1000);
  node.scrollTop -= 80;
  const moved = owner.sample();
  node.scrollTop = 0;
  owner.layout(moved);
  assert.equal(node.scrollTop, 920);
  assert.equal(entry.chatFollowing, false);
});

test("the rows in view are found past a hidden box among them (T-1599 review B2)", () => {
  const rect = (top, height) => () => ({ top, bottom: top + height });
  const row = (rowKey, top) => ({ dataset: { rowKey }, getBoundingClientRect: rect(top, 80) });
  // The box starts 300 px down the page; the dialog's section is hidden,
  // last, and measures 0.
  const node = { getBoundingClientRect: rect(300, 400), children: [
    { dataset: {}, getBoundingClientRect: rect(-600, 16) },
    row("a", -500), row("b", 100), row("c", 500), row("d", 620),
    { dataset: {}, hidden: true, getBoundingClientRect: rect(0, 0) },
  ] };
  assert.deepEqual(anchorsOf(node).map((a) => a.key), ["c", "d"]);
});

test("a prompt sent and a line said while a tail is held are placed after that tail (T-1599 review B3)", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board", ticket("one", "session"));
  entry.chat = { conversation: "a", rows: [], end: 60 };
  entry.chatPendingTail = { conversation: "a", rows: [{ at: 900, kind: "prompt", text: "earlier" }], end: 910 };
  sessions.sent(entry, 7, "incarnation", "prompt", "earlier");
  assert.equal(entry.receipt.from, 910, "the earlier prompt in the tail is not this one landing");
  land(entry);
  assert.ok(ghostOf(entry));
  entry.chatPendingTail.rows.push({ at: 910, kind: "prompt", text: "earlier" });
  land(entry);
  assert.equal(ghostOf(entry), undefined);
  const store = Object.assign(Object.create(Store.prototype), {
    sessions, lines: new Map(), lineId: 0, boards: new Map([["board", { tickets: [ticket("one", "session")] }]]),
    active: { pin: { board: "board" } }, chatOnScreen: () => true, emit() {},
  });
  const line = store.addLine({ board: "board", ticket: "one" }, "Moved to REVIEW");
  assert.deepEqual([line.after, line.conversation], [910, "a"]);
});

test("a scroll to the end of a short held part swaps the tail in and asks for no earlier page (T-1599 review N1)", () => {
  const { store, emits } = placeStore();
  store.entry.chatPendingTail = { conversation: "a", rows: [], end: 910, floor: 900 };
  store.chatScrolled({ top: 100, following: true });
  assert.equal(store.entry.chatFollowing, true);
  assert.equal(store.entry.chatPendingTail, undefined);
  assert.ok(!emits.includes("older"));
  store.chatScrolled({ top: 50, following: false });
  assert.ok(emits.includes("older"), "off the end, near the top, it does");
});

test("Sent.stuck lists refused and unknown sends until they are removed (T-1600)", async () => {
  const { Sent } = await import("./sent.js");
  const sent = new Sent();
  const mk = (title, status) => Object.assign(sent.add("b", { title, column: "TODO" }, 1), {});
  const a = mk("a", "x");
  const b = mk("b", "x");
  const c = mk("c", "x");
  sent.items.find((i) => i.title === "a").status = "rejected";
  sent.items.find((i) => i.title === "b").status = "unknown";
  sent.items.find((i) => i.title === "c").status = "landed";
  assert.deepEqual(sent.stuck("b").map((i) => i.title), ["a", "b"]);
  assert.equal(sent.stuck("other").length, 0);
  sent.remove(sent.items.find((i) => i.title === "a").id);
  assert.deepEqual(sent.stuck("b").map((i) => i.title), ["b"]);
  void a, b, c;
});

// ---- a joined board (T-1613) -------------------------------------------------
test("a joined board offers no agent, workspace or crown, and a viewer's offers no write at all", () => {
  const all = ["start", "resume", "keys", "create", "notes", "rename", "move", "tag", "workspace", "archive", "park", "crown", "lower_hand_by_id"];
  const reply = (extra) => ({ title: "Shared plans", columns: ["TODO"], tickets: [{ id: "t1", key: "T-1", title: "One", column: "TODO" }], ...extra });
  const board = new BoardState();
  const store = Object.assign(Object.create(Store.prototype), {
    live: true,
    connection: { features: all },
    board,
    active: { starts: true, resumes: true, collects: true, notes: true },
    entry: {},
  });
  const offered = () => ({
    start: store.canStart, starts: store.startsAgents, resume: store.canResume, resumes: store.resumes, keys: store.takesKeys,
    file: store.canFile, send: store.canSend, files: store.filesHere, notes: store.canWriteNotes,
    ...Object.fromEntries(["rename", "move", "tag", "workspace", "archive", "park", "crown", "lower_hand_by_id"].map((op) => [op, store.canEdit(op)])),
  });
  const everything = offered();

  // An older host says neither: everything stays as it was.
  board.update(reply({}));
  assert.deepEqual(offered(), everything);
  assert.ok(Object.values(everything).every(Boolean));
  assert.equal("read_only" in board.snapshot() || "content_only" in board.snapshot(), false);

  // A contributor's joined board: edits, filing and notes, no session work.
  board.update(reply({ content_only: true }));
  const joined = offered();
  for (const op of ["start", "starts", "resume", "resumes", "keys", "workspace", "park", "crown"])
    assert.equal(joined[op], false, `${op} on a joined board`);
  for (const op of ["file", "send", "files", "notes", "rename", "move", "tag", "archive", "lower_hand_by_id"])
    assert.equal(joined[op], true, `${op} on a contributor's joined board`);
  assert.equal(board.snapshot().content_only, true, "a remembered board keeps it");

  // A viewer's: nothing that writes, and no New ticket.
  board.update(reply({ content_only: true, read_only: true }));
  assert.ok(Object.values(offered()).every((v) => v === false), JSON.stringify(offered()));
  store.composer = { open: false };
  store.openComposer();
  assert.equal(store.composer.open, false, "no composer opens on a viewer's board");
  const kept = new BoardState();
  kept.update(board.snapshot());
  assert.equal(kept.readOnly && kept.contentOnly, true, "a remembered viewer's board stays read-only");
});

// ---- one board on several computers (T-1618) --------------------------------
import { MAX_HOSTS, Cluster, groupBoards, hostChips, membersOf, mergeBoards, mergeShelves, ownerOf, pairingsOf, peerPin, peersOf, pickStartHost, reroutes } from "./cluster.js";

const HEX = (c, n = 32) => c.repeat(n);
const peerHost = (c, name, extra = {}) => ({
  device: HEX(c), display_name: name, control_board: HEX(c.toUpperCase() === c ? c.toLowerCase() : c, 32).replace(/./, "b"),
  host_sign: HEX(c, 64), host_kex: HEX(c, 64), grant: HEX(c, 32).replace(/./, "9"), ...extra,
});

test("a peer's pin is synthesized only from complete pin material, with the pairing's relay (T-1618)", () => {
  const p = { device: HEX("d"), display_name: "Studio", control_board: HEX("c"), grant: HEX("e"), host_sign: HEX("a", 64), host_kex: HEX("f", 64) };
  assert.deepEqual(peerPin(p, "wss://relay.example"), {
    board: HEX("c"), grant: HEX("e"), host: { sign: HEX("a", 64), kex: HEX("f", 64) }, relay: "wss://relay.example",
  });
  assert.equal(peerPin(p).relay, undefined, "no relay to default to, none named");
  assert.equal(peerPin({ ...p, relay: "wss://own" }, "wss://relay.example").relay, "wss://own");
  for (const missing of ["control_board", "grant", "host_sign", "host_kex"])
    assert.equal(peerPin({ ...p, [missing]: undefined }), undefined, `no pin without ${missing}`);
  assert.equal(peerPin({ ...p, grant: "not hex!" }), undefined, "material that is not hex is no pin");
  // The reply's list: itself left out, a repeat once, a pinless computer named.
  const reply = { host_device: HEX("1"), peer_hosts: [
    { ...p, online: true, tickets: ["t1", 7] }, { ...p }, { device: HEX("1"), display_name: "Me" },
    { device: HEX("2"), display_name: "  " },
  ] };
  const peers = peersOf(reply, "wss://r");
  assert.deepEqual(peers.map((x) => [x.device, x.name, !!x.pin, x.online, x.tickets]), [
    [HEX("d"), "Studio", true, true, ["t1"]],
    [HEX("2"), "Another computer", false, false, []],
  ]);
});

test("pairings of one team board are one switcher row; forget reaches each of them (T-1618)", () => {
  const a = { pin: { board: "ctl-a" }, team: "team-1", title: "Repo" };
  const b = { pin: { board: "ctl-b" }, team: "team-1", title: "Repo" };
  const other = { pin: { board: "ctl-x" }, title: "Other" };
  const legacy = { pin: { board: "ctl-y" }, title: "Legacy" };
  const found = { pin: { board: "ctl-c" }, title: "Repo" };
  const peers = new Map([["ctl-a", [{ device: "c", name: "Studio", pin: { board: "ctl-c" } }]]]);
  const peersFor = (e) => peers.get(e.pin.board) || [];
  assert.deepEqual(groupBoards([a, other, b, legacy, found], peersFor), [a, other, legacy]);
  assert.deepEqual(pairingsOf([a, other, b, legacy, found], b, peersFor), [a, b, found], "b's row holds a, b and what a named");
  assert.deepEqual(pairingsOf([a, other, b, legacy, found], a, peersFor), [a, b, found], "a also named c");
  // Whatever order they were paired in: b links to a by team, a to c by name.
  assert.deepEqual(groupBoards([b, a, found], peersFor), [b], "one row, transitively");
  assert.deepEqual(groupBoards([found, other, b, a], peersFor), [found, other]);
  assert.deepEqual(pairingsOf([b, a, found], found, peersFor), [b, a, found]);
  assert.deepEqual(groupBoards([other, legacy]), [other, legacy], "boards on one computer are as they were");
});

test("a board is reached on at most three computers, the paired one first, each once (T-1618)", () => {
  const a = { pin: { board: "ctl-a" }, team: "t", device: "da", hostName: "MacBook" };
  const b = { pin: { board: "ctl-b" }, team: "t", device: "db" };
  const peers = [
    { device: "db", name: "Studio", pin: { board: "ctl-b2" } }, // b again, by device
    { device: "dc", name: "Mini", pin: { board: "ctl-c" } },
    { device: "dd", name: "Air", pin: { board: "ctl-d" } },
    { device: "de", name: "Pinless" },
  ];
  const members = membersOf([a, b], a, () => peers);
  assert.equal(MAX_HOSTS, 3);
  assert.deepEqual(members.map((m) => [m.key, m.device, m.paired]), [["ctl-a", "da", true], ["ctl-b", "db", true], ["ctl-c", "dc", false]]);
  assert.deepEqual(membersOf([{ pin: { board: "solo" } }], { pin: { board: "solo" } }, () => []).map((m) => m.key), ["solo"]);
});

const card = (id, agent, extra = {}) => ({ id, key: `T-${id}`, title: id, column: "TODO", agent, ...extra });
const working = (session, state = "working") => ({ session, provider: "claude", state, promptable: true });

test("tickets are one card by ULID: the session's computer's version, else the newest awake one (T-1618)", () => {
  const a = { key: "A", device: "da", live: true, at: 10, reply: { title: "Repo", columns: ["TODO"], tickets: [
    card("u1", null), card("u2", working("sa")), card("u3", null, { title: "old" }), card("u5", null)] } };
  const b = { key: "B", device: "db", live: true, at: 20, reply: { title: "Repo (B)", columns: ["TODO"], tickets: [
    card("u1", working("sb")), card("u2", null), card("u3", null, { title: "new" }), card("u4", null)],
    peer_hosts: [{ device: "da", tickets: ["u5"] }] } };
  const m = mergeBoards([a, b], "A");
  assert.equal(m.lead, "A", "the paired computer speaks for the board while awake");
  assert.equal(m.reply.title, "Repo");
  assert.deepEqual(m.reply.tickets.map((t) => t.id), ["u1", "u2", "u3", "u5", "u4"], "the lead's order, then the rest");
  assert.equal(m.reply.tickets[0].agent.session, "sb", "u1's session is B's");
  assert.equal(m.reply.tickets[1].agent.session, "sa", "u2's session is A's");
  assert.equal(m.reply.tickets[2].title, "new", "no session: the newest board's card");
  assert.deepEqual([...m.owners], [["u1", "B"], ["u2", "A"], ["u5", "A"]], "u5 named as running on A by B's board");
  assert.equal(ownerOf("u4", [a, b]), undefined);
  // A higher revision wins over a fresher board where a host says one.
  const ra = { ...a, reply: { ...a.reply, tickets: [card("u3", null, { title: "rev 5", rev: 5 })] } };
  const rb = { ...b, reply: { ...b.reply, tickets: [card("u3", null, { title: "rev 4", rev: 4 })] } };
  assert.equal(mergeBoards([ra, rb], "A").reply.tickets[0].title, "rev 5");
  // The paired computer asleep: the awake one speaks, with no wall between.
  const m2 = mergeBoards([{ ...a, live: false }, b], "A");
  assert.equal(m2.lead, "B");
  assert.equal(m2.reply.tickets.length, 5, "nothing drops when one computer sleeps");
  assert.equal(m2.reply.tickets.find((t) => t.id === "u2").agent.session, "sa", "A's session is still A's, asleep");
});

test("a start goes to the person's pick while awake, else the least busy awake computer (T-1618)", () => {
  const busy = { key: "A", live: true, reply: { tickets: [card("1", working("s1")), card("2", working("s2"))] } };
  const calm = { key: "B", live: true, reply: { tickets: [card("3", working("s3", "sleeping")), card("4", null)] } };
  const off = { key: "C", live: false, reply: { tickets: [] } };
  assert.equal(pickStartHost([busy, calm, off]), "B");
  assert.equal(pickStartHost([busy, calm, off], "A"), "A", "the sticky pick, awake");
  assert.equal(pickStartHost([busy, calm, off], "C"), "B", "a sticky pick asleep is passed over");
  assert.equal(pickStartHost([off]), undefined);
});

test("host chips are monochrome words, and a board on one computer draws none (T-1618)", () => {
  assert.deepEqual(hostChips([{ key: "A", name: "MacBook", live: true, reply: { tickets: [card("1", working("s"))] } }]), []);
  const chips = hostChips([
    { key: "A", name: "MacBook", live: true, reply: { tickets: [card("1", working("s"))] } },
    { key: "B", name: "Studio", live: true, reply: { tickets: [card("2", working("t", "needs attention"))] } },
    { key: "C", name: "Mini", live: false, reply: { tickets: [card("3", working("u"))] } },
    { key: "D", name: "Air", live: true, reply: { tickets: [card("4", working("v", "idle"))] } },
  ]);
  assert.deepEqual(chips.map((c) => `${c.name} · ${c.state}`), ["MacBook · Running", "Studio · Needs you", "Mini · Asleep", "Air · Idle"]);
});

test("every computer's shelf is one: the newest board, notes and page whoever wrote them (T-1618)", () => {
  const merged = mergeShelves([
    { host: "A", items: [{ kind: "board", at: 5, board: { tickets: [] } }, { kind: "notes", at: 9, ticket: "t1" },
      { kind: "transcript", at: 3, ticket: "t1", session: "s" }] },
    { host: "B", items: [{ kind: "board", at: 7, board: { tickets: [] } }, { kind: "notes", at: 4, ticket: "t1" },
      { kind: "notes", at: 2, ticket: "t2" }, { kind: "transcript", at: 8, ticket: "t1", session: "s" }] },
  ]);
  assert.deepEqual(merged.map((i) => [i.kind, i.host, i.at, i.ticket]), [
    ["board", "B", 7, undefined], ["board", "A", 5, undefined], ["notes", "A", 9, "t1"], ["notes", "B", 2, "t2"],
    ["transcript", "B", 8, "t1"],
  ], "every computer's newest board, the newest first");
});

test("away-mail on an asleep computer is withdrawn there before an awake one takes it live (T-1618)", () => {
  const hosts = [{ key: "A", live: false }, { key: "B", live: true }];
  const items = [
    { id: "m1", host: "A", status: "relay", ticket: "t1" },
    { id: "m2", host: "A", status: "local", ticket: "t1" }, // not at the relay yet
    { id: "m3", host: "B", status: "relay", ticket: "t1" }, // the awake one collects its own
    { id: "m4", host: "A", status: "relay", ticket: "t9" }, // no awake computer for it
    { id: "m5", host: "A", status: "relay", ticket: "t1", withdrawing: true },
  ];
  const plan = reroutes(items, hosts, (i) => (i.ticket === "t1" ? "B" : undefined));
  assert.deepEqual(plan.map((p) => [p.item.id, p.to, p.withdraw]), [["m1", "B", { kind: "withdraw", board: "A", id: "m1" }]]);
});

// A connection as the store drives it, answering nothing by itself.
function fakeConnection(name, online = false) {
  return {
    name, online, incarnation: `inc-${name}`, next: 1, pending: new Map(), sent: [], connects: [],
    features: ["start", "keys", "transcript", "preview", "park", "move", "lower_hand_by_id", "create", "notes", "pictures", "permission"],
    connect(entry) { this.connects.push(entry); },
    stops: 0,
    // As a real connection does: a stop is a loss, said to its owner.
    stop() { this.online = false; this.stops++; this.onLost?.(); },
    tick() {},
    has(op) { return [...this.pending.values()].some((p) => p.body.op === op); },
    request(body, context, operation) {
      if (!this.online) return undefined;
      const id = this.next++;
      this.pending.set(id, { body, context, operation });
      this.sent.push(body);
      if (body.op === "upload" && this.answersUploads)
        queueMicrotask(() => {
          this.pending.delete(id);
          context({ result: "uploaded", upload: `${name}-up-${id}` });
        });
      return id;
    },
  };
}
// What a store's pending reads (its kept computers) settle to.
const settled = () => new Promise((resolve) => setTimeout(resolve, 0));
function clusterStore(t, { mailPrompts = false, kept = undefined, awake = true, open = true } = {}) {
  t.after(() => {
    delete globalThis.document;
    delete globalThis.matchMedia;
    delete globalThis.localStorage;
  });
  globalThis.document = { hidden: false, documentElement: { dataset: {} }, getElementById: () => ({ replaceChildren() {} }) };
  globalThis.matchMedia = () => ({ matches: false });
  // The away sheet was read once already.
  globalThis.localStorage = { getItem: (k) => (k === "mesophon-away-explained" ? "1" : null), setItem() {}, removeItem() {} };
  const store = new Store(null);
  t.after(() => clearTimeout(store.calmTimer));
  for (const method of ["emit", "rememberBoard", "loadNotes", "sendWaiting", "persist", "foreground"]) t.mock.method(store, method, () => {});
  const said = [];
  for (const method of ["say", "sayOfSent"]) t.mock.method(store, method, (text) => said.push(text));
  const saved = [];
  const dropped = [];
  store.storage = {
    readPeers: async () => kept,
    savePeers: async (board, value) => saved.push([board, value]),
    dropBoards: async (board) => dropped.push(board),
    save: async () => {},
    saveSent: async () => {},
    saveNotes: async () => {},
    savePrompts: async () => {},
    saveBoard: async () => {},
  };
  const peers = new Map();
  t.mock.method(store, "makePeer", (key) => {
    const c = fakeConnection(key);
    peers.set(key, c);
    return c;
  });
  const entry = { pin: { board: "ctl-a", relay: "wss://relay" }, title: "Repo", collects: true, mailPrompts };
  store.identity = { boards: [entry] };
  store.active = entry;
  const base = fakeConnection("A", awake);
  store.connection = base;
  store.crypto = { mail: (pin, body) => JSON.stringify({ id: `env-${JSON.parse(body).kind || "ticket"}-${Math.random()}`, pin: JSON.parse(pin), body: JSON.parse(body) }) };
  const mail = [];
  store.mailbox = { ready: true, send: (frame) => (mail.push(frame), true), want() {} };
  if (open) store.openCluster(entry);
  return { store, base, peers, entry, saved, dropped, mail, said };
}
// Drive the real Status request/reply entry points. A held reply stays in
// the originating connection's pending map, exactly as on the wire.
function lateStatusFixture(t, op = "prompt") {
  const { store, base, entry: pairing } = clusterStore(t);
  pairing.pin.grant = "original-grant";
  base.entry = pairing;
  const entry = store.sessions.get(pairing.pin.board, ticket("one", "session"));
  const id = 98;
  store.sessions.sent(entry, id, base.incarnation, op, "first", "first", pairing.pin);
  store.sessions.reply(entry, { result: "delivery", status: "submitted" }, id, base.incarnation);
  t.mock.method(store, "sync", () => {});
  t.mock.method(store, "tell", () => {});
  let now = Date.now();
  const tick = (ms = 10_000) => store.receipts(now += ms);
  const asks = () => base.sent.filter(body => body.op === "status" && body.command === id).length;
  const answer = reply => {
    const [key, request] = [...base.pending].find(([, p]) => p.body.command === id);
    base.pending.delete(key);
    store.onReply(reply, request, key, pairing.pin.board);
  };
  return { store, base, entry, tick, asks, answer };
}

test("unmatched submitted prompts poll slowly on their original grant with one request in flight", t => {
  const { store, base, entry, tick, asks, answer } = lateStatusFixture(t);
  store.sessions.sent(entry, 99, "another computer", "prompt", "second");
  entry.draft = "newer draft";
  document.hidden = true;
  tick();
  assert.equal(asks(), 0);
  document.hidden = false;
  base.online = false;
  tick();
  assert.equal(asks(), 0);
  base.online = true;
  store.online = false;
  tick();
  assert.equal(asks(), 0, "the phone lost its network before the socket closed");
  store.online = true;
  // The card now routes elsewhere. Only the first send's own computer can
  // answer for it, even if the other computer uses the same request id.
  t.mock.method(store, "via", () => fakeConnection("other", true));
  tick();
  assert.equal(asks(), 1);
  tick();
  assert.equal(asks(), 1, "status is still in flight");
  answer({ result: "delivery", status: "submitted" });
  tick();
  assert.equal(asks(), 2);
  answer({ result: "delivery", status: "submitted" });
  tick(1);
  assert.equal(asks(), 2, "slow even when the board is busy");
  tick();
  answer({ result: "delivery", status: "rejected" });
  tick();
  assert.equal(asks(), 3);
  assert.equal(entry.draft, "newer draft");
  assert.deepEqual(entry.failed.map(m => [m.text, m.status]), [["second", "unknown"], ["first", "rejected"]]);
});

test("a stale Status from a removed computer cannot reject the paired computer's same command", t => {
  const { store, entry } = lateStatusFixture(t);
  const original = { body: { op: "status", command: entry.receipt.id }, context: entry.key };
  store.onReply({ result: "delivery", status: "rejected" }, original, 101, "removed-peer");
  assert.equal(entry.receipt.status, "submitted");
  assert.equal(entry.draft, "");
});

test("a duplicate submitted reply leaves the composer, view and connection alone", t => {
  const { store, base, entry } = lateStatusFixture(t);
  entry.draft = "first";
  const sent = base.sent.length;
  store.onReply({ result: "delivery", status: "submitted" },
    { body: { op: "prompt" }, context: entry.key }, entry.receipt.id, entry.board);
  assert.equal(entry.draft, "first");
  assert.equal(store.tell.mock.callCount(), 0);
  assert.equal(store.sync.mock.callCount(), 0);
  assert.equal(base.sent.length, sent);
});

for (const stop of ["row", "incarnation", "grant", "revocation", "unknown", "refused status", "budget"]) {
  test(`a submitted Send now stops its late Status checks on ${stop}`, t => {
    const { store, base, entry, tick, asks, answer } = lateStatusFixture(t, "send_now");
    tick();
    assert.equal(asks(), 1);
    if (stop === "row") {
      entry.chat = { conversation: "same", rows: [{ kind: "prompt", text: "first", at: 0 }] };
      land(entry);
    }
    if (stop === "incarnation") base.incarnation = "restarted";
    if (stop === "grant") base.entry.pin.grant = "replacement";
    if (stop === "revocation") store.cluster.revoke(entry.board, base);
    const staleDrop = ["row", "grant", "incarnation", "revocation"].includes(stop);
    answer(stop === "refused status" ? { result: "rejected", message: "stale request" } :
      { result: "delivery", status: staleDrop ? "rejected" : stop === "unknown" ? "unknown" : "submitted" });
    if (stop === "budget") {
      for (let i = 1; i < 30; ++i) {
        tick();
        assert.equal(asks(), i + 1);
        answer({ result: "delivery", status: "submitted" });
      }
    }
    const stopped = asks();
    tick();
    assert.equal(asks(), stopped);
    assert.equal(entry.receipt.status, "submitted");
    assert.equal(entry.draft, "");
    assert.equal(ghostsOf(entry).length, stop === "row" ? 0 : 1);
  });
}

const studio = { device: HEX("b"), display_name: "Studio", control_board: HEX("c"), grant: HEX("e"), host_sign: HEX("a", 64), host_kex: HEX("f", 64) };
const boardOf = (tickets, extra = {}) => ({ result: "board", title: "Repo", columns: ["TODO", "DONE"], tickets, ...extra });

test("a board on one computer is that computer's board, with no chips and no second socket (T-1618)", (t) => {
  const { store, base, peers } = clusterStore(t);
  const tickets = [card("u1", working("s1")), card("u2", null)];
  store.onReply(boardOf(tickets));
  assert.equal(store.board.tickets.length, 2);
  assert.deepEqual(store.hostChips, []);
  assert.equal(peers.size, 0);
  assert.equal(store.connection, base);
  assert.deepEqual(store.startChoices(store.board.tickets[1]), []);
  store.preview();
  assert.equal(store.via("u1"), base);
});

test("a seat's other computer is reached with this browser's keys, kept, and its tickets join one board (T-1618)", async (t) => {
  const { store, base, peers, saved } = clusterStore(t);
  const own = { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook", peer_hosts: [{ ...studio, online: true, tickets: ["u2"] }] };
  store.onReply(boardOf([card("u1", working("s1")), card("u2", null), card("u3", null)], own));
  assert.equal(store.active.team, HEX("7"), "the pairing learns its team board");
  assert.equal(store.active.hostName, "MacBook");
  const b = peers.get(HEX("c"));
  assert(b, "the peer's connection was made");
  assert.deepEqual(b.connects[0].pin, { board: HEX("c"), grant: HEX("e"), host: { sign: HEX("a", 64), kex: HEX("f", 64) }, relay: "wss://relay" });
  // Written once what was kept is read back (T-1673), never over it.
  await settled();
  const kept = saved.at(-1);
  assert.equal(kept[0], "ctl-a");
  assert.deepEqual(kept[1].peers.map((p) => [p.device, p.name, p.pin.board]), [[HEX("b"), "Studio", HEX("c")]], "pins kept for a reload");
  b.online = true;
  store.onPeerReady(HEX("c"));
  assert.deepEqual(b.sent.map((r) => r.op), ["snapshot"]);
  store.onReply(boardOf([card("u1", null), card("u2", working("s2")), card("u4", null)], { host_device: HEX("b"), host_name: "Studio" }),
    undefined, undefined, HEX("c"));
  assert.deepEqual(store.board.tickets.map((t) => t.id), ["u1", "u2", "u3", "u4"], "one board, each ticket once");
  assert.equal(store.board.tickets.find((t) => t.id === "u2").agent.session, "s2");
  assert.deepEqual(store.hostChips.map((c) => `${c.name} · ${c.state}`), ["MacBook · Running", "Studio · Running"]);
  // Live actions go to the session's computer; the board's own to the lead.
  assert.equal(store.via("u2"), b);
  assert.equal(store.via("u1"), base);
  store.board.selected = "u2";
  store.sync();
  store.preview();
  assert.equal(b.sent.at(-1).op, "transcript");
  assert.equal(b.sent.at(-1).session, "s2");
  const sentOnA = base.sent.length;
  t.mock.timers.enable({ apis: ["setTimeout"] });
  store.sendKeys({ key: "escape" });
  assert.deepEqual([b.sent.at(-1).op, b.sent.at(-1).ticket], ["keys", "u2"]);
  store.parkAgent("u2");
  assert.equal(b.sent.at(-1).op, "park", "a park goes to the session's computer");
  store.moveTicket("u2", "DONE");
  assert.equal(base.sent.at(-1).op, "move", "a board edit goes to the paired computer");
  assert.equal(base.sent.length, sentOnA + 1);
});

test("one computer asleep: the board stays live on the other, and its own tickets say Asleep (T-1618)", (t) => {
  const { store, base, peers, mail, said } = clusterStore(t, { mailPrompts: true });
  store.onReply(boardOf([card("u1", working("s1")), card("u2", null)], { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook",
    peer_hosts: [studio] }));
  const b = peers.get(HEX("c"));
  b.online = true;
  store.onReply(boardOf([card("u1", null), card("u2", working("s2"))], { host_device: HEX("b"), host_name: "Studio" }), undefined, undefined, HEX("c"));
  // The paired computer sleeps.
  base.online = false;
  store.onBaseLost();
  store.onBaseState("reconnecting", "Reconnecting…");
  assert.equal(store.live, true, "no offline wall while Studio is awake");
  assert.equal(store.connection, b, "the board speaks over Studio");
  assert.deepEqual(store.hostChips.map((c) => `${c.name} · ${c.state}`), ["MacBook · Asleep", "Studio · Running"]);
  const u1 = store.board.tickets.find((t) => t.id === "u1");
  assert.equal(u1.agent.session, "s1", "MacBook's ticket keeps its card");
  assert.equal(u1.agent.promptable, false, "and takes no live words");
  assert.equal(store.ownerAsleep(u1).name, "MacBook");
  assert.equal(store.keysReach(u1), false);
  // Its words are never sent to Studio: they wait at the relay for MacBook.
  store.board.selected = "u1";
  store.sync();
  assert.equal(store.mailsPrompt(u1), true);
  const before = b.sent.length;
  store.entry.draft = "carry on";
  store.submitPrompt();
  assert.equal(b.sent.length, before, "nothing went to Studio");
  const letter = store.promptMail.of("ctl-a", "u1");
  assert(letter, "sealed for the relay");
  assert.equal(JSON.parse(JSON.stringify(letter.envelope)).pin.board, "ctl-a", "sealed to MacBook's pin");
  assert.equal(mail.at(-1).kind, "deposit");
  assert.equal(mail.at(-1).board, "ctl-a", "into MacBook's mailbox");
  // A start of u1's sleeping session would also go to MacBook: refused, said.
  store.board.tickets = store.board.tickets.map((t) => (t.id === "u1" ? { ...t, agent: { ...t.agent, state: "sleeping" } } : t));
  assert.equal(store.startAgent("u1"), false);
  assert.match(said.at(-1), /MacBook · Asleep/);
  // A new ticket filed now is sealed for the awake computer.
  store.sealTicket("ctl-a", store.draft(), { title: "New", description: "", column: "TODO", tags: [] });
  assert.equal(mail.at(-1).board, HEX("c"), "Studio's mailbox");
  assert.equal(store.sent.forBoard("ctl-a").at(-1).host, HEX("c"));
});

test("a start offers each awake computer, the sticky pick first, and goes straight to it (T-1618)", (t) => {
  const { store, base, peers } = clusterStore(t);
  store.onReply(boardOf([card("u1", working("s1")), card("u3", working("s3")), card("new", null)],
    { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook", peer_hosts: [studio] }));
  const b = peers.get(HEX("c"));
  b.online = true;
  store.onReply(boardOf([card("new", null)], { host_device: HEX("b"), host_name: "Studio" }), undefined, undefined, HEX("c"));
  const fresh = store.board.tickets.find((t) => t.id === "new");
  assert.deepEqual(store.startChoices(fresh).map((c) => c.name), ["MacBook", "Studio"]);
  assert.equal(store.startHost(fresh), HEX("c"), "Studio runs fewer agents");
  assert.deepEqual(store.startChoices(store.board.tickets[0]), [], "a ticket with a session goes to its computer");
  t.mock.method(store, "say", () => {});
  globalThis.localStorage = { setItem() {} };
  t.after(() => delete globalThis.localStorage);
  store.setStartOn("ctl-a");
  assert.equal(store.startHost(fresh), "ctl-a", "the person's pick sticks while it is awake");
  store.startAgent("new");
  assert.deepEqual([base.sent.at(-1).op, base.sent.at(-1).ticket], ["start", "new"]);
  assert.equal(base.sent.at(-1).host, undefined, "straight to MacBook's own connection");
  store.starts.purge("ctl-a");
  store.setStartOn(HEX("c"));
  store.startAgent("new");
  assert.deepEqual([b.sent.at(-1).op, b.sent.at(-1).ticket], ["start", "new"]);
  assert.equal(store.startOf(fresh).host, HEX("c"), "its receipt is followed on Studio");
  // Studio sleeps: one awake computer is no choice.
  b.online = false;
  store.onPeerLost(HEX("c"));
  assert.deepEqual(store.startChoices(fresh), []);
});

test("a fast board reconnect preserves a mailbox withdrawal in flight", t => {
  const { store, base, peers, entry, mail } = clusterStore(t);
  store.onReply(boardOf([card("u1", null)], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] }));
  base.online = false;
  store.onBaseLost();
  const item = store.sent.add("ctl-a", { title: "Important offline ticket", description: "keep these words", column: "TODO" },
    1, { id: "env-1" });
  assert(store.deposit(item));
  store.onMail({ kind: "deposited", id: item.id });
  const c = peers.get(HEX("c"));
  c.online = true;
  store.onReply(boardOf([card("u1", null)], { host_device: HEX("b") }), undefined, undefined, HEX("c"));
  assert.equal(mail.filter(f => f.kind === "withdraw").length, 1);
  c.online = false;
  store.onPeerLost(HEX("c"));
  base.online = true;
  store.onReady(entry);
  store.onMail({ kind: "withdrawn", id: item.id, removed: true });
  assert.equal(item.description, "keep these words");
  assert.equal(item.status, "rejected");
  assert.match(item.message, /Send it again/);
  assert.equal(mail.filter(f => f.kind === "withdraw").length, 1);
  // A real Unsend still drops the description.
  const back = store.sent.add("ctl-a", { title: "Unsend", description: "remove me" }, 2, { id: "env-2" });
  store.sent.deposited(back);
  store.onMail({ kind: "withdrawn", id: back.id, removed: true });
  assert.deepEqual([back.status, back.description], ["withdrawn", ""]);
});

test("only a new mailbox re-deposits a local ticket, once per socket", async t => {
  mockSockets(t);
  const { store, entry } = clusterStore(t, { open: false });
  t.mock.method(store, "detail", () => {});
  store.Browser = FrameBrowser;
  await store.boot(store.storage, { boards: [entry], credential: "known" });
  const first = store.mailbox.socket;
  const item = store.sent.add("ctl-a", { title: "Here", description: "keep me" }, 1, { id: "local" });
  const deposits = ws => ws.sent.map(s => JSON.parse(s)).filter(f => f.kind === "deposit").map(f => f.envelope.id);
  first.message({ kind: "authenticated" });
  assert.deepEqual(deposits(first), [item.id]);
  store.onReady(entry);
  assert.deepEqual(deposits(first), [item.id], "board reconnect leaves the deposit alone");
  first.message({ kind: "authenticated" });
  assert.deepEqual(deposits(first), [item.id], "only a new socket is a new mailbox");
  first.onclose();
  t.mock.timers.tick(0);
  const next = store.mailbox.socket;
  assert.notEqual(next, first);
  next.message({ kind: "authenticated" });
  store.onReady(entry);
  assert.deepEqual(deposits(next), [item.id]);
  next.message({ kind: "deposited", id: item.id });
  assert.equal(item.status, "relay");
});

test("a board switch drops pending mail requests and ignores the old withdrawal", async t => {
  mockSockets(t);
  const { store, entry } = clusterStore(t, { open: false });
  t.mock.method(store, "detail", () => {});
  store.Browser = FrameBrowser;
  const other = { pin: { board: "other" }, title: "Other" };
  await store.boot(store.storage, { boards: [entry, other], credential: "known" });
  const ws = store.mailbox.socket;
  ws.message({ kind: "authenticated" });
  const item = store.sent.add("ctl-a", { title: "Waiting", description: "keep me" }, 1, { id: "waiting" });
  store.sent.deposited(item);
  store.rerouting = new Map([[item.id, { kind: "sent", item }]]);
  store.depositing.add("pending");
  store.switchBoard("other");
  assert(ws.closed);
  assert.equal(store.rerouting.size, 0);
  assert.equal(store.depositing.size, 0);
  ws.message({ kind: "withdrawn", id: item.id, removed: true });
  assert.equal(item.description, "keep me");
});

test("withdraw first: a letter waiting on the asleep computer goes live only once the relay removed it (T-1618)", (t) => {
  const { store, base, peers, mail } = clusterStore(t);
  store.onReply(boardOf([card("u1", null)], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] }));
  const b = peers.get(HEX("c"));
  // Sealed while everything slept: a ticket for MacBook's mailbox, at the relay.
  const item = store.sent.add("ctl-a", { title: "Filed away", description: "words", column: "TODO", tags: [] }, 1, { id: "env-1" });
  store.sent.deposited(item);
  const kept = store.sent.add("ctl-a", { title: "Collected", description: "", column: "TODO", tags: [] }, 2, { id: "env-2" });
  store.sent.deposited(kept);
  base.online = false;
  store.onBaseLost();
  b.online = true;
  store.onReply(boardOf([card("u1", null)], { host_device: HEX("b"), host_name: "Studio" }), undefined, undefined, HEX("c"));
  const withdraws = mail.filter((f) => f.kind === "withdraw");
  assert.deepEqual(withdraws, [{ kind: "withdraw", board: "ctl-a", id: "env-1" }, { kind: "withdraw", board: "ctl-a", id: "env-2" }]);
  assert(!b.sent.some((r) => r.op === "create"), "nothing live before the relay answers");
  store.onMail({ kind: "withdrawn", id: "env-2", removed: false });
  assert(!b.sent.some((r) => r.op === "create"), "MacBook collected it: never sent twice");
  assert.equal(kept.status, "relay");
  store.onMail({ kind: "withdrawn", id: "env-1", removed: true });
  assert.deepEqual(b.sent.filter((r) => r.op === "create").map((r) => r.title), ["Filed away"]);
  assert.deepEqual([item.status, item.host], ["sending", HEX("c")]);
  // A later board asks nothing back again.
  mail.length = 0;
  store.onReply(boardOf([card("u1", null)], { host_device: HEX("b") }), undefined, undefined, HEX("c"));
  assert.deepEqual(mail.filter((f) => f.kind === "withdraw"), []);
  // MacBook wakes and leads again: the moved ticket is still asked after on
  // Studio, which has it, never marked unknown by MacBook.
  base.online = true;
  store.onReply(boardOf([card("u1", null)], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] }));
  assert.equal(store.connection, base);
  b.pending.clear(); // its answer was lost: the page asks after it
  store.receipts();
  assert.equal(item.status, "sending");
  assert.deepEqual(b.sent.filter((r) => r.op === "status").map((r) => r.command), [item.command]);
});

test("all asleep: every computer's shelf makes one board, and each answer opens with its own pin (T-1618)", (t) => {
  const { store, base, peers, mail } = clusterStore(t);
  store.onReply(boardOf([card("u1", working("s1"))], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] }));
  const b = peers.get(HEX("c"));
  base.online = false;
  store.onBaseLost();
  store.onState("reconnecting", "Reconnecting…");
  assert.equal(store.live, false);
  store.down = true;
  mail.length = 0;
  store.peeks.again();
  store.peekShelf();
  assert.deepEqual(mail.map((f) => [f.kind, f.board]), [["peek", "ctl-a"], ["peek", HEX("c")]]);
  const opened = [];
  store.crypto.shelf = (pin, item) => {
    opened.push(JSON.parse(pin).board);
    return JSON.stringify(JSON.parse(item).body);
  };
  // Written after the page last saw either computer live.
  const now = Date.now() + 1000;
  const shelfBoard = (tickets, at, extra) => ({ body: { kind: "board", at, board: boardOf(tickets, extra) } });
  store.onMail({ kind: "shelf", board: "ctl-a", items: [shelfBoard([card("u1", working("s1")), card("u2", null)], now + 100, { host_device: HEX("a") })] });
  store.onMail({ kind: "shelf", board: HEX("c"), items: [shelfBoard([card("u2", working("s2")), card("u3", null)], now + 200, { host_device: HEX("b") }),
    { body: { kind: "notes", at: now + 210, ticket: "u2", notes: { result: "notes", notes: [] } } }] });
  assert.deepEqual(opened, ["ctl-a", HEX("c"), HEX("c")], "each shelf opened with its own computer's pin");
  // The newest board leads; each ticket's session is its own computer's.
  assert.deepEqual(store.board.tickets.map((t) => [t.id, t.agent?.session]), [["u2", "s2"], ["u3", undefined], ["u1", "s1"]]);
  assert.equal(store.board.shelved, true);
  void b;
});

test("a computer that revokes this browser leaves the board; forgetting the board lets go of every pin (T-1618)", async (t) => {
  const { store, peers, saved, dropped, entry } = clusterStore(t);
  const second = { pin: { board: "ctl-b2" }, team: HEX("7"), title: "Repo" };
  store.identity.boards.push(second);
  store.onReply(boardOf([card("u1", null)], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] }));
  assert.equal(store.boardRows.length, 1, "two pairings of one board are one row");
  assert(store.showsBoard(store.boardRows[0]));
  const b = peers.get(HEX("c"));
  b.online = true;
  store.onReply(boardOf([card("u1", null)], { host_device: HEX("b") }), undefined, undefined, HEX("c"));
  assert.equal(store.cluster.size, 3);
  b.online = false;
  store.onPeerLost(HEX("c"));
  store.onPeerState(HEX("c"), "revoked");
  assert.equal(store.cluster.host(HEX("c")), undefined);
  await settled();
  assert.deepEqual(saved.at(-1)[1].peers, [], "the revoked pin is gone from storage");
  assert.deepEqual(saved.at(-1)[1].revoked, [HEX("c"), HEX("b")], "by control board and device (T-1628)");
  // The paired computer still names it: it is not reached again.
  const made = peers.size;
  store.onReply(boardOf([card("u1", null)], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] }));
  assert.equal(peers.size, made);
  assert.equal(store.cluster.host(HEX("c")), undefined);
  t.mock.method(store, "showPairing", () => {});
  await store.forgetBoard(entry.pin.board);
  assert.deepEqual(store.identity.boards, [], "both pairings of the row");
  assert.deepEqual(dropped.sort(), ["ctl-a", "ctl-b2"]);
  assert.equal(store.cluster.size, 0);
  assert.equal(store.peerLists.size, 0);
});

// Two computers awake, the paired one running more agents than Studio.
function twoAwake(t, opts) {
  const ctx = clusterStore(t, opts);
  const { store, peers } = ctx;
  store.onReply(boardOf([card("u1", working("s1")), card("u3", working("s3")), card("new", null)],
    { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook", peer_hosts: [studio] }));
  const b = peers.get(HEX("c"));
  b.online = true;
  store.onReply(boardOf([card("new", null), card("u2", working("s2"))], { host_device: HEX("b"), host_name: "Studio" }),
    undefined, undefined, HEX("c"));
  return { ...ctx, b };
}

// Exercise the actual composer dispatch, including the distinction between a
// composer receipt and a letter rerouted as a prompt.
function liveBox(t) {
  const ctx = clusterStore(t, { mailPrompts: true });
  const { store, base } = ctx;
  base.features.push("resume", "ask_files", "ask_pictures", "mail_prompts");
  Object.assign(store.active, { resumes: true, starts: true });
  store.onReply(boardOf([card("u1", working("s1"))]));
  store.board.selected = "u1";
  store.sync();
  const e = store.entry;
  const reply = status => store.sessions.reply(e, { result: "delivery", status });
  return { ...ctx, e, reply };
}

test("live Send stays out of mail during a connection check, then allows fresh text without the accepted photo", async t => {
  const { store, base, e, mail, reply } = liveBox(t);
  base.answersUploads = true;
  let closed = 0;
  e.draft = "Look at [Image #1]";
  e.pictures = [{ n: 1, bytes: new Uint8Array([1]), thumb: { close: () => closed++ } }];
  await store.sendPicturedPrompt(e, e.pictures, false);
  store.live = false;
  assert(store.mailsPrompt(store.board.current));
  store.submitPrompt();
  assert.deepEqual(mail.filter(frame => frame.kind === "deposit"), []);
  store.setDraft("Next");
  reply("submitted");
  assert.equal(closed, 1);
  assert.deepEqual(e.pictures, []);
  store.submitPrompt();
  assert.equal(mail.at(-1).envelope.body.text, "Next");
});

test("live Send blocks even an outstanding mail confirmation while masked, a failed write says so", t => {
  const { store, base, e, mail } = liveBox(t);
  store.setDraft("only once");
  base.online = false;
  store.submitPrompt(100);
  assert.equal(e.draft, "");
  assert.deepEqual(e.failed.map(m => [m.text, m.status, m.why]), [["only once", "rejected", "the connection dropped"]]);
  assert.equal(store.sendGuard, undefined);
  store.editMessage(e, e.failed[0]);
  assert.equal(e.draft, "only once");
  assert.deepEqual(e.failed, []);
  base.online = true;
  store.submitPrompt(200);
  store.live = false;
  store.awayAsk = { ticket: e.ticket };
  store.confirmAway();
  assert.deepEqual(mail.filter(frame => frame.kind === "deposit"), []);
  assert.equal(base.sent.filter(x => x.op === "prompt").length, 1);
});

test("live Send times the guard from the picture press and a new pick cancels it", async t => {
  const { store, base, e } = liveBox(t);
  base.answersUploads = true;
  e.draft = "[Image #1]";
  e.pictures = [{ n: 1, bytes: new Uint8Array([1]) }];
  const upload = store.sendPicturedPrompt(e, e.pictures, false, 123);
  assert.equal(store.sendGuard?.until, 623);
  await upload;
  assert.equal(store.sendGuard.until, 623);
  const picking = store.addPromptFiles([{ name: "new", size: 0, arrayBuffer: async () => new ArrayBuffer(0) }]);
  assert.equal(store.sendGuard, undefined);
  await picking;
  assert.equal(e.draft.trim(), "[new]");
});

test("live Send on a reviewed replacement owns its own field while the original Status waits", t => {
  const { store, base } = liveBox(t);
  store.setDraft("after review");
  store.submitPrompt();
  store.onReply(boardOf([card("u1", working("s2"))]));
  store.sessions.lost();
  assert(store.entry.review);
  store.reviewDraft();
  store.submitPrompt();
  assert.deepEqual(base.sent.filter(p => p.op === "prompt").map(p => p.session), ["s1", "s2"]);
  store.board.current.agent.state = "exited";
  store.submitPrompt();
  assert.equal(base.sent.filter(p => p.op === "resume").length, 0);
});

test("live Send keeps a new picture even with its marker erased before reconnection", async t => {
  const { store, e, base, reply } = liveBox(t);
  base.answersUploads = true;
  e.draft = "[Image #1]";
  e.pictures = [{ n: 1, bytes: new Uint8Array([1]) }];
  await store.sendPicturedPrompt(e, e.pictures, false);
  store.setDraft("[Image #2]");
  e.pictures.push({ n: 2, bytes: new Uint8Array([2]) });
  store.setDraft("");
  store.sessions.lost();
  reply("submitted");
  assert.deepEqual(e.pictures.map(p => p.n), [2]);
  assert.equal(e.draft, "");
});

test("live Send never launches hidden words if the same seat stops or sleeps", t => {
  submissionClock(t);
  const { store, base, reply } = liveBox(t);
  store.setDraft("one");
  store.submitPrompt();
  assert.equal(base.sent.filter(r => r.op === "prompt").length, 1);
  for (const state of ["sleeping", "exited"]) {
    store.board.current.agent.state = state;
    assert(store.composerStarts(store.board.current));
    store.submitPrompt();
  }
  assert.deepEqual(base.sent.filter(r => ["start", "resume"].includes(r.op)), []);
  reply("rejected");
  store.submitPrompt();
  assert.equal(base.sent.filter(r => r.op === "resume").length, 0);
  // Over a stopped agent the bubble does not resume it by itself (T-2143).
  assert.equal(store.nextFor(store.entry, store.entry.failed[0]), "edit");
  store.editMessage(store.entry, store.entry.failed[0]);
  store.submitPrompt(undefined, { resume: true });
  assert.equal(base.sent.find(r => r.op === "resume").prompt, "one");
});

for (const status of ["submitted", "queued", "reconnect"]) {
  test("live Send keeps a freshly typed identical follow-up on " + status, t => {
    const { store, e, reply } = liveBox(t);
    store.setDraft("yes");
    store.submitPrompt();
    store.setDraft("yes");
    if (status === "reconnect") {
      store.sessions.lost();
      assert.equal(e.returned, undefined);
      assert.equal(e.draft, "yes");
    }
    reply(status === "queued" ? "queued" : "submitted");
    assert.equal(e.draft, "yes");
    assert.equal(e.receipt.waiting, status === "queued");
  });
}

test("live Send keeps a fresh identical draft through queued status after loss", t => {
  const { store, e, reply } = liveBox(t);
  store.setDraft("yes");
  store.submitPrompt();
  reply("queued");
  assert.equal(e.draft, "");
  store.setDraft("yes");
  store.sessions.lost();
  reply("queued");
  assert.equal(e.draft, "yes");
  assert(e.receipt.waiting);
});

test("live Send retires only the accepted attachment, even with the next file at the limit", async t => {
  const { store, e, base, reply } = liveBox(t);
  base.answersUploads = true;
  const closed = [];
  e.pictures = Array.from({ length: 8 }, (_, n) => ({ n: n+1, bytes: new Uint8Array([n]), thumb: { close: () => closed.push(n+1) } }));
  e.draft = e.pictures.map(p => `[Image #${p.n}]`).join(" ");
  await store.sendPicturedPrompt(e, e.pictures, false);
  await store.addPromptFiles([{ name: "next", size: 1, arrayBuffer: async () => new Uint8Array([1]).buffer }], 100);
  assert.equal(e.draft.trim(), "[next]");
  assert.equal(e.pictures.at(-1).n, 9);
  reply("submitted");
  assert.deepEqual(closed, [1,2,3,4,5,6,7,8]);
  assert.deepEqual(e.pictures.map(p => p.name), ["next"]);
});

test("live Send detaches a pick before decoding, even if a refusal arrives inside the read", async t => {
  const { store, e, reply } = liveBox(t);
  store.setDraft("old");
  store.submitPrompt();
  let release;
  const picked = store.addPromptFiles([{ name: "report", size: 0, arrayBuffer: () => new Promise(r => { release = r; }) }], 3);
  reply("rejected");
  release(new ArrayBuffer(0));
  await picked;
  assert.equal(e.draft.trim(), "[report]");
  assert.deepEqual(e.failed.map(m => m.text), ["old"]);
  store.editMessage(e, e.failed[0]);
  assert.equal(e.draft, "old");
  assert.equal(e.returned.text.trim(), "[report]", "the words begun since are kept beside it");
});

test("live Send refuses Swap during upload and swaps only visible text after dispatch", async t => {
  const { store, e, base, reply } = liveBox(t);
  base.answersUploads = true;
  e.draft = "[Image #2]";
  e.returned = { text: "[Image #1]", session: e.session };
  const a = { n: 1 }, b = { n: 2, bytes: new Uint8Array([2]) };
  e.pictures = [a, b];
  const upload = store.sendPicturedPrompt(e, [b], false);
  store.swapReturned();
  await upload;
  assert.match(base.sent.find(r => r.op === "prompt")?.text || "", /^\[Image #2\]\(mesimon-attachment:/);
  store.swapReturned();
  assert.equal(e.draft, "[Image #1]");
  assert.equal(e.returned, undefined);
  reply("submitted");
  assert.deepEqual(e.pictures, [a]);
});

test("live Send hands upload directly to the receipt without an intermediate sync", async t => {
  const { store, e, base } = liveBox(t);
  base.answersUploads = true;
  e.draft = "[Image #1]";
  e.pictures = [{ n: 1, bytes: new Uint8Array([2]) }];
  const frames = [];
  store.emit = () => frames.push(e.sending ? "upload" : e.receipt ? "receipt" : "exposed");
  await store.sendPicturedPrompt(e, e.pictures, false);
  assert.equal(frames[0], "upload");
  assert.equal(frames.at(-1), "receipt");
  assert(!frames.includes("exposed"));
});

for (const result of ["submitted", "queued", "unknown", "rejected", "lost", "edited"]) {
  test("live Send replacement with a picture, " + result, async t => {
    const { store, e, base, reply } = liveBox(t);
    base.answersUploads = true;
    const closed = [];
    e.draft = "old [Image #1]";
    e.pictures = [{ n: 1, bytes: new Uint8Array([1]), thumb: { close: () => closed.push(next.pictures.length) } }];
    await store.sendPicturedPrompt(e, e.pictures, false);
    const next = store.sessions.get(e.board, ticket(e.ticket, "s2"));
    if (result === "edited") {
      store.entry = next;
      store.setDraft("new words");
    }
    if (result === "lost") store.sessions.lost();
    else reply(result === "edited" ? "submitted" : result);
    if (result === "lost") {
      assert.equal(next.draft, "old [Image #1]");
      assert(next.review);
      assert.equal(next.pictures.length, 1);
      assert.deepEqual(closed, []);
    } else if (["rejected", "unknown"].includes(result)) {
      // Shown to the agent that has the seat now, and never sent to it
      // without a look (T-2143).
      assert.deepEqual([next.draft, next.review, next.pictures.length], ["", false, 0]);
      assert.deepEqual(next.failed.map(m => [m.text, m.status, m.session, m.pictures.length]), [["old [Image #1]", result, "s1", 1]]);
      assert.deepEqual(e.failed, []);
      assert.deepEqual(closed, []);
      store.onReply(boardOf([card("u1", working("s2"))]));
      store.editMessage(next, next.failed[0]);
      assert.deepEqual([next.draft, next.review, next.pictures.length],
        result === "rejected" ? ["old [Image #1]", true, 1] : ["", false, 0], "one that may have arrived is only copied");
    } else {
      assert.equal(next.draft, result === "edited" ? "new words" : "");
      assert(!next.review);
      // Queued words can still be refused, pictures and all (T-2143).
      assert.deepEqual(closed, result === "queued" ? [] : [0], "detach the inheriting entry before closing the bitmap");
    }
  });
}

test("only a different conversation resets a reader to following the tail", t => {
  const { store } = twoAwake(t);
  store.board.selected = "u1";
  store.sync();
  const entry = store.entry;
  entry.chat = { conversation: "a", end: 50, rows: [] };
  entry.chatFollowing = false;
  entry.chatPlace = { key: "a" };
  const arrive = conversation => store.onReply({ result: "transcript", conversation, from: 50, end: 60,
    rows: [{ at: 50, kind: "reply", text: "Here" }] }, { body: { op: "transcript", after: 50 }, context: entry.key });
  arrive("a");
  assert.equal(entry.chatFollowing, false);
  assert.equal(entry.chatUnread, true);
  arrive("b");
  assert.equal(entry.chatFollowing, true);
  assert.equal(entry.chatUnread, false);
  assert.equal(entry.chatPlace, undefined);
});

test("a pictured prompt lands on the uploaded link sent to the agent", async t => {
  const { store, base } = twoAwake(t);
  base.answersUploads = true;
  store.board.selected = "u1";
  store.sync();
  const entry = store.entry;
  entry.chat = { conversation: "c", end: 50, rows: [] };
  entry.draft = "Look at [Image #1]";
  const pictures = [{ n: 1, bytes: new Uint8Array([1, 2, 3]) }];
  entry.pictures = pictures;
  await store.sendPicturedPrompt(entry, pictures, false);
  const prompt = base.sent.find(r => r.op === "prompt");
  assert.equal(prompt.text, `Look at [Image #1](mesimon-attachment:${prompt.uploads[0]})`);
  store.onReply({ result: "delivery", status: "submitted" }, { body: prompt, context: entry.key }, entry.receipt.id);
  assert.equal(ghostOf(entry).text, "Look at [Image #1]");
  store.onReply({ result: "transcript", conversation: "c", from: 50, end: 60,
    rows: [{ at: 50, kind: "prompt", text: prompt.text }] }, { body: { op: "transcript", after: 50 }, context: entry.key });
  assert.equal(ghostOf(entry), undefined);
});

test("a single host's reply still settles a send when its incarnation is unknown", t => {
  const { store, base } = clusterStore(t);
  store.onReply(boardOf([card("u1", working("s1"))]));
  store.board.selected = "u1";
  store.sync();
  const entry = store.entry;
  entry.draft = "Continue";
  store.submitPrompt();
  const id = entry.receipt.id;
  base.incarnation = undefined;
  store.onReply({ result: "delivery", status: "submitted" }, base.pending.get(id), id);
  assert.equal(entry.receipt.status, "submitted");
});

test("shelves arriving newest first, and in several frames, still make the whole board (T-1618 review 1)", (t) => {
  const { store, base, mail } = clusterStore(t);
  store.onReply(boardOf([card("u1", null)], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] }));
  base.online = false;
  store.onBaseLost();
  store.onState("reconnecting", "Reconnecting…");
  store.down = true;
  mail.length = 0;
  store.peeks.again();
  store.peekShelf();
  assert.deepEqual(mail.filter((f) => f.kind === "peek").map((f) => f.board), ["ctl-a", HEX("c")]);
  store.crypto.shelf = (pin, item) => JSON.stringify(JSON.parse(item).body);
  const now = Date.now() + 1000;
  const shelfBoard = (tickets, at) => ({ body: { kind: "board", at, board: boardOf(tickets) } });
  // Studio's newer board first, in two frames: its board, then its notes.
  store.onMail({ kind: "shelf", board: HEX("c"), items: [shelfBoard([card("u2", working("s2")), card("u3", null)], now + 200)], last: false });
  store.onMail({ kind: "shelf", board: HEX("c"), items: [{ body: { kind: "notes", at: now + 210, ticket: "u2", notes: { result: "notes", notes: [] } } }], last: true });
  assert.deepEqual(store.shelves.get(HEX("c")).map((i) => i.kind), ["board", "notes"], "the second frame adds to the first");
  // Then MacBook's older one: its tickets and session join, not dropped.
  store.onMail({ kind: "shelf", board: "ctl-a", items: [shelfBoard([card("u1", working("s1")), card("u2", null)], now + 100)], last: true });
  assert.deepEqual(store.board.tickets.map((t) => [t.id, t.agent?.session]), [["u2", "s2"], ["u3", undefined], ["u1", "s1"]]);
  assert.equal(store.board.receivedAt, now + 200, "as of the newest");
  assert.equal(store.board.shelved, true);
  assert.equal(store.via("u1"), base, "u1 is MacBook's session");
  // A new peek starts that computer's shelf afresh.
  store.peeks.again();
  store.peekShelf();
  assert.equal(store.shelves.has(HEX("c")), false);
});

test("a pictured start goes, pieces and start, to the one computer picked; a pictured ticket and note keep theirs (T-1618 review 2)", async (t) => {
  const { store, base, b } = twoAwake(t);
  b.answersUploads = base.answersUploads = true;
  t.mock.method(store, "showChat", () => {});
  store.board.selected = "new";
  store.sync();
  const entry = store.entry;
  entry.draft = "look at [Image #1]";
  const pictures = [{ n: 1, bytes: new Uint8Array([1, 2, 3]) }];
  entry.pictures = pictures;
  assert.equal(store.startHost(store.board.current), HEX("c"), "Studio is picked");
  await store.sendPicturedPrompt(entry, pictures, true);
  assert.deepEqual(base.sent.filter((r) => ["upload", "start"].includes(r.op)), [], "nothing went to MacBook");
  const start = b.sent.find((r) => r.op === "start");
  assert(b.sent.some((r) => r.op === "upload"), "the pieces went to Studio");
  assert.equal(start.uploads.length, 1);
  assert(start.uploads[0].startsWith(`${HEX("c")}-up-`), "the start names Studio's own upload");
  // A session on an asleep computer takes no pieces at all.
  b.online = false;
  store.onPeerLost(HEX("c"));
  store.board.selected = "u2";
  store.sync();
  const asleep = store.entry;
  asleep.draft = "and [Image #1]";
  const uploads = b.sent.length;
  await store.sendPicturedPrompt(asleep, [{ n: 1, bytes: new Uint8Array([4]) }], false);
  assert.equal(b.sent.length, uploads);
  assert.equal(base.sent.filter((r) => r.op === "upload").length, 0, "nor to MacBook instead");
  assert.match(asleep.delivery, /Studio · Asleep/);
  // A live ticket and a note keep the computer their pieces went to.
  b.online = true;
  store.onReply(boardOf([card("new", null), card("u2", working("s2"))], { host_device: HEX("b") }), undefined, undefined, HEX("c"));
  base.online = false;
  store.onBaseLost();
  assert.equal(store.connection, b);
  const draft = store.draft();
  store.fileTicket("ctl-a", draft, { title: "Live", description: "", column: "TODO", tags: [] });
  assert.equal(store.sent.forBoard("ctl-a").at(-1).host, HEX("c"), "its receipt is Studio's");
  store.active.notes = true; // the host said it keeps notes when last live
  assert.equal(store.sendNote("ctl-a", { ticket: "u2", text: "note", uploads: ["x"], conn: b }), "");
  assert.equal(store.noteMail.forBoard("ctl-a").at(-1).host, HEX("c"));
  assert.equal(b.sent.at(-1).op, "write_note");
});

test("an ask in flight ends only with its own computer, and so do the edits sent there (T-1618 review 2, 3)", (t) => {
  const { store, base, b } = twoAwake(t);
  // An upload asked of Studio, and a park on Studio's session.
  let ended;
  store.ask({ op: "upload" }, b).catch((e) => (ended = e));
  store.parkAgent("u2");
  assert.equal(b.sent.at(-1).op, "park");
  assert(store.editWaiting(store.board.tickets.find((x) => x.id === "u2"), "park"));
  store.moveTicket("u1", "DONE");
  assert(store.editWaiting(store.board.tickets.find((x) => x.id === "u1"), "move"));
  // MacBook goes: Studio's ask and park go on; MacBook's move is unknown.
  base.online = false;
  store.onBaseLost();
  assert.equal(store.asking?.conn, b, "the upload to Studio still waits");
  assert(store.editWaiting(store.board.tickets.find((x) => x.id === "u2"), "park"), "Studio's park waits");
  assert(!store.editWaiting(store.board.tickets.find((x) => x.id === "u1"), "move"), "MacBook's move is let go");
  // MacBook is back and Studio goes: now they end.
  base.online = true;
  store.onReply(boardOf([card("u1", working("s1")), card("u3", working("s3")), card("new", null)],
    { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] }));
  b.online = false;
  store.onPeerLost(HEX("c"));
  assert.equal(store.asking, undefined);
  assert(!store.editWaiting(store.board.tickets.find((x) => x.id === "u2"), "park"));
  return Promise.resolve().then(() => assert.match(String(ended), /dropped/));
});

test("a ticket whose session is on an unseen asleep computer offers no start, wake or resume (T-1618 review 4)", (t) => {
  const { store, peers } = clusterStore(t);
  // MacBook names Studio as running u5; Studio itself was never reached.
  store.onReply(boardOf([card("u5", null)], { team_board: HEX("7"), host_device: HEX("a"),
    peer_hosts: [{ ...studio, tickets: ["u5"] }] }));
  assert(peers.get(HEX("c")));
  const u5 = store.board.tickets[0];
  assert.equal(u5.agent, null, "no card of Studio's to read its agent from");
  assert.equal(store.ownerAsleep(u5).name, "Studio");
  assert.equal(store.composerStarts(u5), false);
  assert.equal(store.canComposeStart, false);
  assert.equal(store.startAgent("u5"), false, "never a second agent on MacBook");
});

test("a cold reload with every computer asleep routes Studio's tickets to Studio and peeks its shelf (T-1618 review round 2)", async (t) => {
  // What the last visit kept: Studio's pin, its board, and who ran u2.
  const studioBoard = new BoardState();
  studioBoard.update(boardOf([card("u1", null), card("u2", working("s2"))]));
  const saved = {
    peers: [{ device: HEX("b"), name: "Studio", pin: { board: HEX("c"), grant: HEX("e"), host: { sign: HEX("a", 64), kex: HEX("f", 64) } } }],
    boards: { [HEX("c")]: { snapshot: studioBoard.snapshot(), at: Date.now() - 60000 } },
    // u9's session is known from the kept owners alone: no card names it.
    owners: { u2: HEX("c"), u9: HEX("c") },
  };
  const { store, peers, mail } = clusterStore(t, { mailPrompts: true, kept: saved, awake: false });
  // The paired computer is away, and the mailbox came up before the read.
  store.down = true;
  store.mailReady();
  assert.deepEqual(mail.filter((f) => f.kind === "peek").map((f) => f.board), ["ctl-a"], "only the paired computer is known yet");
  mail.length = 0;
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert(peers.get(HEX("c")), "Studio is reached again from what was kept");
  assert.deepEqual(mail.filter((f) => f.kind === "peek").map((f) => f.board), ["ctl-a", HEX("c")], "and its shelf is peeked too");
  assert(mail.some((f) => f.kind === "sync" && f.board === "ctl-a"));
  const u2 = store.board.tickets.find((x) => x.id === "u2");
  assert.equal(u2.agent.session, "s2", "Studio's remembered card");
  assert.equal(store.ownerAsleep(u2).name, "Studio");
  assert.equal(store.cluster.route("u9")?.key, HEX("c"), "the kept owner is Studio, not lost before Studio was known");
  // Words for its agent seal to Studio's pin, into Studio's mailbox.
  store.board.selected = "u2";
  store.sync();
  assert.equal(store.mailsPrompt(u2), true);
  store.entry.draft = "carry on";
  store.submitPrompt();
  const letter = store.promptMail.of("ctl-a", "u2");
  assert.equal(letter.host, HEX("c"));
  assert.equal(mail.at(-1).kind, "deposit");
  assert.equal(mail.at(-1).board, HEX("c"));
  assert.equal(mail.at(-1).envelope.pin.board, HEX("c"), "sealed to Studio's pin");
});

// ---- Phase F remediation (T-1628) --------------------------------------------
import { holderOf } from "./cluster.js";

// After a takeover: MacBook is awake and shows the session it lost as
// stopped; Studio, asleep, holds it now. Both daemons say so.
const takenOver = (holder = HEX("b"), since = 2000) => ({ holder_device: holder, holder_since_ms: since });
test("the daemons' holder routes a ticket over an awake computer's stopped session (T-1628 ASTRA-H)", () => {
  const a = { key: "A", device: HEX("a"), live: true, at: 30, reply: { tickets: [
    card("u1", null, { stopped: { session: "s1", provider: "claude", state: "exited" } })] } };
  const b = { key: "B", device: HEX("b"), live: false, at: 10, reply: { tickets: [card("u1", working("s2"))] } };
  // A host older than the field: the awake computer's stopped session wins.
  assert.equal(ownerOf("u1", [a, b]), "A");
  // The daemons name Studio: it is the session's computer, asleep or not.
  const a2 = { ...a, reply: { tickets: [{ ...a.reply.tickets[0], ...takenOver() }] } };
  const b2 = { ...b, reply: { tickets: [{ ...b.reply.tickets[0], ...takenOver() }] } };
  assert.equal(ownerOf("u1", [a2, b2]), "B");
  assert.equal(ownerOf("u1", [a2, b]), "B", "one computer saying is enough");
  const m = mergeBoards([a2, b2], "A");
  assert.equal(m.owners.get("u1"), "B");
  assert.equal(m.reply.tickets[0].agent.session, "s2", "the holder's card, not the stopped one");
  // Computers that disagree: the latest holder, then the awake one's word.
  const stale = { ...a, reply: { tickets: [{ ...a.reply.tickets[0], ...takenOver(HEX("a"), 1000) }] } };
  assert.equal(holderOf("u1", [stale, b2]), HEX("b"));
  assert.equal(ownerOf("u1", [stale, b2]), "B");
  const tie = { ...a, reply: { tickets: [{ ...a.reply.tickets[0], ...takenOver(HEX("a"), 2000) }] } };
  assert.equal(ownerOf("u1", [tie, b2]), "A", "the same instant: the awake computer's word");
  // A holder this page does not reach is no other computer's session.
  const away = { ...a, reply: { tickets: [{ ...a.reply.tickets[0], ...takenOver(HEX("d")) }] } };
  assert.equal(ownerOf("u1", [away, b]), undefined);
  assert.equal(holderOf("u1", [{ ...a, reply: { tickets: [card("u1", null, { holder_device: "not hex" })] } }]), undefined);
});

test("after a takeover, live actions, the asleep line and away-mail go to the asleep holder (T-1628 ASTRA-H)", (t) => {
  const { store, base, peers, mail } = clusterStore(t, { mailPrompts: true });
  const stopped = { stopped: { session: "s1", provider: "claude", state: "exited" } };
  store.onReply(boardOf([card("u1", null, { ...stopped, ...takenOver() })], { team_board: HEX("7"), host_device: HEX("a"),
    host_name: "MacBook", peer_hosts: [studio] }));
  const b = peers.get(HEX("c"));
  b.online = true;
  store.onReply(boardOf([card("u1", working("s2"), takenOver())], { host_device: HEX("b"), host_name: "Studio" }), undefined, undefined, HEX("c"));
  assert.equal(store.via("u1"), b, "awake, the holder takes its live actions");
  // Studio sleeps; MacBook, awake, still shows the stopped session.
  b.online = false;
  store.onPeerLost(HEX("c"));
  store.onReply(boardOf([card("u1", null, { ...stopped, ...takenOver() })], { team_board: HEX("7"), host_device: HEX("a"),
    host_name: "MacBook", peer_hosts: [studio] }));
  assert.equal(store.live, true);
  const u1 = store.board.tickets.find((x) => x.id === "u1");
  assert.equal(u1.agent.session, "s2");
  assert.equal(store.ownerAsleep(u1)?.name, "Studio", "the asleep line names the holder");
  assert.equal(store.startAgent("u1"), false, "no resume of the stopped session on MacBook");
  const before = base.sent.length;
  store.board.selected = "u1";
  store.sync();
  assert.equal(store.mailsPrompt(u1), true);
  store.entry.draft = "carry on";
  store.submitPrompt();
  assert.equal(base.sent.length, before, "nothing went to MacBook");
  const letter = store.promptMail.of("ctl-a", "u1");
  assert.equal(letter.host, HEX("c"));
  assert.equal(mail.at(-1).board, HEX("c"), "into Studio's mailbox");
  assert.equal(mail.at(-1).envelope.pin.board, HEX("c"), "sealed to Studio's pin");
});

// The paired MacBook and Studio, both awake, one ticket each.
function seat(t, opts) {
  const ctx = clusterStore(t, opts);
  const { store, base, peers } = ctx;
  base.onLost = () => store.onBaseLost();
  store.onReply(boardOf([card("u1", working("s1")), card("u2", null)], { team_board: HEX("7"), host_device: HEX("a"),
    host_name: "MacBook", peer_hosts: [studio] }));
  const b = peers.get(HEX("c"));
  b.online = true;
  b.onLost = () => store.onPeerLost(HEX("c"));
  store.onReply(boardOf([card("u1", null), card("u2", working("s2"))], { host_device: HEX("b"), host_name: "Studio" }),
    undefined, undefined, HEX("c"));
  return { ...ctx, b };
}

test("a seat's word that the paired computer was removed cuts it off, and the board goes on (T-1628 FABLE-M2)", (t) => {
  const { store, base, b, entry, mail, said } = seat(t, { mailPrompts: true });
  // A letter already waits at MacBook's mailbox; another still in this browser.
  const waiting = store.sent.add("ctl-a", { title: "At relay", description: "", column: "TODO", tags: [] }, Date.now(), { sealed: 1 });
  waiting.status = "relay";
  const local = store.sent.add("ctl-a", { title: "Here", description: "", column: "TODO", tags: [] }, Date.now(), { sealed: 2 });
  const letter = store.promptMail.add("ctl-a", { ticket: "u1", key: "T-u1", session: "s1", provider: "claude", text: "hi" }, { id: "words" });
  mail.length = 0;
  store.onReply(boardOf([card("u1", null), card("u2", working("s2"))], { host_device: HEX("b"), host_name: "Studio",
    revoked_hosts: [HEX("a").toUpperCase()] }), undefined, undefined, HEX("c"));
  assert.equal(base.stops > 0 && !base.online, true, "MacBook's socket is closed");
  assert.equal(entry.hostRevoked, true, "kept across a reload");
  assert.equal(store.cluster.revoked("ctl-a"), true);
  assert.equal(store.live, true, "the board stays live on Studio");
  assert.equal(store.connection, b);
  assert.deepEqual(store.board.tickets.map((x) => [x.id, x.agent?.session]), [["u1", undefined], ["u2", "s2"]],
    "MacBook's board and session are gone from it");
  assert.equal(store.via("u1"), b, "nothing routes to MacBook");
  assert.deepEqual(store.hostChips, []);
  assert.deepEqual(store.clusterKeys, [HEX("c")], "its mailbox is neither synced nor peeked");
  // Its away-mail: withdrawn at the relay to go to Studio, or given back.
  assert.deepEqual(mail.filter((f) => f.kind === "withdraw").map((f) => [f.board, f.id]), [["ctl-a", waiting.id]]);
  assert.equal(local.status, "rejected");
  assert.match(local.message, /removed from your seat/);
  assert.equal(said.at(-1), "Not sent: the computer running the agent was removed from your seat. Copy your words in Sent.");
  assert.deepEqual([letter.status, letter.text], ["returned", "hi"]);
  store.onMail({ kind: "withdrawn", id: waiting.id, removed: true });
  assert.equal(b.sent.at(-1).op, "create", "the withdrawn ticket goes live to Studio");
  // Everything asleep: new mail is sealed for Studio, never MacBook.
  b.online = false;
  store.onPeerLost(HEX("c"));
  assert.equal(store.live, false);
  store.sealTicket("ctl-a", store.draft(), { title: "New", description: "", column: "TODO", tags: [] });
  assert.equal(mail.at(-1).kind, "deposit");
  assert.equal(mail.at(-1).board, HEX("c"));
  assert.equal(mail.at(-1).envelope.pin.board, HEX("c"));
  // A reload reaches Studio again, never MacBook.
  const connects = base.connects.length;
  t.mock.method(store, "detail", () => {});
  store.openBoard(entry);
  assert.equal(base.connects.length, connects, "MacBook is not reached again");
  assert.equal(store.cluster.revoked("ctl-a"), true);
});

test("a seat's word that another computer was removed drops it and its pairing for good (T-1628 FABLE-M2)", async (t) => {
  const { store, b, saved } = seat(t);
  const pairing = { pin: { board: "ctl-s" }, team: HEX("7"), device: HEX("b"), title: "Repo" };
  store.identity.boards.push(pairing);
  store.onReply(boardOf([card("u1", working("s1")), card("u2", null)], { team_board: HEX("7"), host_device: HEX("a"),
    peer_hosts: [studio], revoked_hosts: [HEX("b"), HEX("a")] }));
  assert.equal(store.cluster.revoked("ctl-a"), false, "a computer never speaks for its own removal");
  assert.equal(store.cluster.host(HEX("c")), undefined, "Studio is dropped");
  assert.equal(b.online, false);
  assert.equal(pairing.revoked, true, "and the pairing made on it");
  await settled();
  assert.deepEqual(saved.at(-1)[1].peers, []);
  assert(saved.at(-1)[1].revoked.includes(HEX("b")));
  assert.equal(store.via("u2"), store.connection, "u2 no longer routes to Studio");
  // Still named by MacBook's board: never reached again.
  store.onReply(boardOf([card("u1", working("s1"))], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] }));
  assert.equal(store.cluster.host(HEX("c")), undefined);
  assert.equal(store.cluster.size, 1);
});

test("a frame that did not verify does not drop a sibling pairing; Revoked does (T-1628 FABLE-L2)", async t => {
  const { store, entry } = clusterStore(t);
  const sockets = mockSockets(t);
  store.makePeer.mock.restore();
  store.Browser = FrameBrowser;
  const sibling = { pin: { board: HEX("c"), grant: HEX("e") }, team: HEX("7"), device: HEX("b"), title: "Repo" };
  store.identity.boards.push(sibling);
  store.onReply(boardOf([card("u1", null)], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [] }));
  store.joinPeers(entry);
  const s = store.cluster.host(HEX("c")).conn;
  const revoked = { kind: "packet", reply: { result: "revoked" } };
  s.socket.message({ ...revoked, bad: true });
  await s.processing;
  assert(store.cluster.host(HEX("c")), "still the board's");
  assert.equal(sibling.revoked, undefined);
  assert.equal(store.revokedPeers?.has(HEX("c")) || false, false);
  t.mock.timers.tick(0);
  assert.equal(sockets.length, 2, "reached again");
  s.socket.message(revoked);
  await s.processing;
  assert.equal(store.cluster.host(HEX("c")), undefined);
  assert.equal(sibling.revoked, true);
  store.joinPeers(entry);
  t.mock.timers.tick(60000);
  assert.equal(store.cluster.host(HEX("c")), undefined);
  assert.equal(sockets.length, 2, "not reached again");
});

// ---- T-1628 cold review (T-1543) ---------------------------------------------
test("a computer dropped on one board is still reached on another; forgetting the board lets its list go (T-1628 review 1)", async (t) => {
  const { store, b, entry, peers } = seat(t);
  store.onReply(boardOf([card("u1", working("s1"))], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio],
    revoked_hosts: [HEX("b")] }));
  assert.equal(store.cluster.host(HEX("c")), undefined);
  assert.equal(b.online, false);
  // Another board, on other computers, that also lists that device.
  const other = { pin: { board: "ctl-x", relay: "wss://relay" }, title: "Other" };
  store.identity.boards.push(other);
  store.active = other;
  store.openCluster(other);
  store.onReply(boardOf([card("x1", null)], { team_board: HEX("8"), host_device: HEX("9"), peer_hosts: [studio] }));
  assert(store.cluster.host(HEX("c")), "board X still reaches it");
  assert.notEqual(peers.get(HEX("c")), b);
  assert.equal(store.revokedOf("ctl-x").size, 0);
  assert(store.revokedOf("ctl-a").has(HEX("b")));
  t.mock.method(store, "showPairing", () => {});
  t.mock.method(store, "detail", () => {});
  store.active = entry;
  await store.forgetBoard("ctl-a");
  assert.equal(store.revokedPeers.has("ctl-a"), false);
});

// MacBook and Studio both asleep, the board read from their shelves.
function asleepSeat(t, opts) {
  const ctx = seat(t, opts);
  const { store, base, b, mail } = ctx;
  base.online = false;
  base.onLost();
  b.online = false;
  store.onPeerLost(HEX("c"));
  store.onState("reconnecting", "Reconnecting…");
  assert.equal(store.live, false);
  store.crypto.shelf = (pin, item) => JSON.stringify(JSON.parse(item).body);
  mail.length = 0;
  return ctx;
}
const shelved = (tickets, at, extra = {}) => ({ body: { kind: "board", at, board: boardOf(tickets, extra) } });

test("a shelved board's revoked_hosts drops the paired computer while all are asleep (T-1628 review 2a)", (t) => {
  const { store, entry } = asleepSeat(t);
  const now = Date.now() + 1000;
  store.onMail({ kind: "shelf", board: "ctl-a", items: [shelved([card("u1", working("s1")), card("u2", null)], now)], last: true });
  assert.equal(store.board.tickets.find((x) => x.id === "u1").agent?.session, "s1");
  store.onMail({ kind: "shelf", board: HEX("c"), items: [shelved([card("u1", null), card("u2", working("s2"))], now + 10,
    { host_device: HEX("b"), revoked_hosts: [HEX("a")] })], last: true });
  assert.equal(entry.hostRevoked, true);
  assert.equal(store.cluster.revoked("ctl-a"), true);
  assert.deepEqual(store.board.tickets.map((x) => [x.id, x.agent?.session]), [["u1", undefined], ["u2", "s2"]],
    "MacBook's session leaves the shelved board");
  assert.deepEqual(store.clusterKeys, [HEX("c")]);
  // MacBook's own shelf is not read again.
  store.onMail({ kind: "shelf", board: "ctl-a", items: [shelved([card("u1", working("s1"))], now + 20)], last: true });
  assert.equal(store.board.tickets.find((x) => x.id === "u1").agent?.session, undefined);
});

test("the paired computer removed and Studio asleep: the page reads away over Studio and peeks its shelf (T-1628 review 2b)", (t) => {
  const { store, base, b, mail } = seat(t);
  store.onReply(boardOf([card("u2", working("s2"))], { host_device: HEX("b"), revoked_hosts: [HEX("a")] }), undefined, undefined, HEX("c"));
  assert.equal(store.live, true);
  b.online = false;
  store.onPeerLost(HEX("c"));
  assert.equal(store.connection, b, "never MacBook's stopped socket");
  assert.notEqual(store.connection, base);
  mail.length = 0;
  store.onPeerState(HEX("c"), "reconnecting", "Reconnecting…");
  assert.equal(store.down, true);
  assert.equal(store.phase, "reconnecting");
  assert.deepEqual(mail.filter((f) => f.kind === "peek").map((f) => f.board), [HEX("c")], "Studio's shelf, not MacBook's");
});

test("the paired computer removed and no other left: the board is revoked, live or on reload (T-1628 review 2c)", async (t) => {
  const { store, entry } = seat(t);
  t.mock.method(store, "detail", () => {});
  store.screen = "shell";
  // The kept computers read, as on any page by then.
  await new Promise((resolve) => setTimeout(resolve, 0));
  store.onReply(boardOf([card("u2", working("s2"))], { host_device: HEX("b"), revoked_hosts: [HEX("a")] }), undefined, undefined, HEX("c"));
  assert.equal(store.screen === "pair", false, "Studio carries the board");
  store.onPeerState(HEX("c"), "revoked");
  assert.equal(entry.revoked, true);
  assert.equal(store.screen, "pair");
  // A reload of a board whose paired computer was removed and that knows no other.
  const ctx = clusterStore(t);
  t.mock.method(ctx.store, "detail", () => {});
  ctx.entry.hostRevoked = true;
  ctx.store.openBoard(ctx.entry);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(ctx.entry.revoked, true);
  assert.equal(ctx.store.screen, "pair");
  assert.equal(ctx.base.connects.length, 0, "never reached");
});

test("a kept board keeps who holds each session, so a cold reload routes as the daemons said (T-1628 review 3)", () => {
  const board = new BoardState();
  board.update(boardOf([card("u1", working("s2"), takenOver()), card("u2", null, { holder_device: "nope", holder_since_ms: -1 })]));
  const kept = board.snapshot().tickets;
  assert.deepEqual([kept[0].holder_device, kept[0].holder_since_ms], [HEX("b"), 2000]);
  assert.equal("holder_device" in kept[1] || "holder_since_ms" in kept[1], false);
  const again = new BoardState();
  again.update(board.snapshot());
  const hosts = [{ key: "A", device: HEX("a"), live: true, at: 30, reply: { tickets: [card("u1", null, { stopped: { session: "s1" } })] } },
    { key: "B", device: HEX("b"), live: false, at: 10, reply: { tickets: again.tickets } }];
  assert.equal(ownerOf("u1", hosts), "B");
});

test("a board that omits its own device still never speaks for its removal; retries start afresh per board (T-1628 review 4)", (t) => {
  const { store, b } = seat(t);
  store.onReply(boardOf([card("u2", working("s2"))], { revoked_hosts: [HEX("b")] }), undefined, undefined, HEX("c"));
  assert(store.cluster.host(HEX("c")), "Studio's own board does not remove Studio");
  assert.equal(b.online, true);
  store.openCluster(store.active);
  assert.equal(b.stops, 1, "the old connection and its retries stop on a new board");
});

test("a cold reload of a board whose paired computer was removed waits for the kept computers before giving up (T-1628 review round 2)", async (t) => {
  const kept = { peers: [{ device: HEX("b"), name: "Studio", pin: peerPin(studio, "wss://relay") }] };
  const { store, entry, peers } = clusterStore(t, { kept });
  t.mock.method(store, "detail", () => {});
  // As a fresh page: the kept computers are still being read.
  entry.hostRevoked = true;
  store.openBoard(entry);
  assert.equal(entry.revoked, undefined, "not revoked while the read is out");
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(entry.revoked, undefined);
  assert.notEqual(store.screen, "pair");
  const s = peers.get(HEX("c"));
  assert(s, "Studio is reached");
  assert.equal(s.connects.length, 1);
  assert.equal(store.cluster.revoked("ctl-a"), true);
});

// ---- A holder out of reach (T-1630) -------------------------------------------
import { strandedHolder } from "./cluster.js";

// Mini holds the session: the seat lists it, with no pin for this browser.
const mini = { device: HEX("d"), display_name: "Mini" };
const miniPinned = { ...mini, control_board: HEX("9"), grant: HEX("e"), host_sign: HEX("a", 64), host_kex: HEX("f", 64) };
test("a holder the daemons name on no computer this page reaches is stranded, by its name (T-1630 A-H9)", () => {
  const a = { key: "A", device: HEX("a"), live: true, at: 30, reply: { peer_hosts: [mini], tickets: [card("u1", working("s1"), takenOver(HEX("d")))] } };
  assert.deepEqual(strandedHolder("u1", [a]), { device: HEX("d"), name: "Mini" });
  assert.equal(ownerOf("u1", [a]), undefined);
  // Named by its board's answer alone, the computer is still the holder.
  const d = { key: "D", live: false, at: 5, reply: { host_device: HEX("d").toUpperCase(), tickets: [] } };
  assert.equal(strandedHolder("u1", [a, d]), undefined);
  assert.equal(ownerOf("u1", [a, d]), "D");
  // No holder named, or the holder is a computer here: nothing stranded.
  assert.equal(strandedHolder("u1", [{ ...a, reply: { tickets: [card("u1", working("s1"))] } }]), undefined);
  assert.equal(strandedHolder("u1", [{ ...a, reply: { tickets: [card("u1", working("s1"), takenOver(HEX("a")))] } }]), undefined);
});

test("a session held out of reach takes no live action, no prompt and no away-mail on the paired computer (T-1630 A-H9)", (t) => {
  const { store, base, mail } = clusterStore(t, { mailPrompts: true });
  // MacBook is awake; Mini holds u1 and this browser has no pin for it.
  store.onReply(boardOf([card("u1", working("s1"), takenOver(HEX("d")))], { team_board: HEX("7"), host_device: HEX("a"),
    host_name: "MacBook", peer_hosts: [studio, mini] }));
  const u1 = store.board.tickets.find((x) => x.id === "u1");
  const route = store.cluster.route("u1");
  assert.deepEqual([route?.unreachable, route?.key, route?.name], [true, undefined, "Mini"]);
  assert.notEqual(store.via("u1"), base, "never the paired computer's connection");
  assert.equal(store.via("u1").request({ op: "prompt" }), undefined);
  assert.equal(store.ownerAsleep(u1)?.name, "Mini");
  assert.equal(store.hostLive(u1), false);
  assert.equal(store.mailsPrompt(u1), false, "no mailbox to name for it");
  // Live words stay in the box and say why.
  store.board.selected = "u1";
  store.sync();
  const before = base.sent.length;
  store.entry.draft = "carry on";
  store.submitPrompt();
  store.tellAgent("u1", "a note");
  assert.equal(base.sent.length, before, "nothing went to MacBook");
  assert.equal(store.entry.draft, "carry on", "the draft is kept");
  assert.match(store.entry.delivery, /Mini · Out of reach/);
  // Away-mail sealed by any road refuses the paired computer's pin.
  mail.length = 0;
  store.sealPrompt(store.entry, u1);
  assert.equal(store.promptMail.of("ctl-a", "u1"), undefined, "no letter");
  assert.deepEqual(mail.filter((f) => f.kind === "deposit"), [], "nothing deposited");
  assert.equal(store.entry.draft, "carry on");
  // Mini becomes addressable, asleep. MacBook's s1 is MacBook's own, never
  // Mini's (T-1667): nothing is sealed until Mini's own board names its agent.
  const macbook = boardOf([card("u1", working("s1"), takenOver(HEX("d")))], { team_board: HEX("7"), host_device: HEX("a"),
    host_name: "MacBook", peer_hosts: [studio, miniPinned] });
  store.onReply(macbook);
  const asleep = store.cluster.route("u1");
  assert.deepEqual([asleep?.unreachable, asleep?.key, asleep?.asleep], [undefined, HEX("9"), true]);
  const bare = store.board.tickets.find((x) => x.id === "u1");
  assert.equal(bare.agent, undefined, "MacBook's s1 never rides on Mini's card");
  assert.equal(store.mailsPrompt(bare), false);
  // Mini's own board names its session: its words wait at its own mailbox.
  store.cluster.remembered(HEX("9"), boardOf([card("u1", working("uuid-mini"), takenOver(HEX("d")))], { host_device: HEX("d") }), Date.now() - 1000);
  store.onReply(macbook);
  assert.equal(store.mailsPrompt(store.board.current), true);
  reviewInheritedMail(store, mail);
  store.submitPrompt();
  const letter = store.promptMail.of("ctl-a", "u1");
  assert.equal(letter?.host, HEX("9"));
  assert.equal(mail.at(-1).board, HEX("9"), "into Mini's mailbox");
  assert.equal(mail.at(-1).envelope.pin.board, HEX("9"), "sealed to Mini's pin");
  assert.equal(mail.at(-1).envelope.body.session, "uuid-mini", "Mini's own session");
  assert.equal(base.sent.length, before);
});

test("with no holder named, or the paired computer named, a ticket's actions go to the paired computer as before (T-1630 A-H9)", (t) => {
  for (const extra of [{}, takenOver(HEX("a"))]) {
    const { store, base } = clusterStore(t);
    store.onReply(boardOf([card("u1", working("s1"), extra)], { host_device: HEX("a"), host_name: "MacBook" }));
    const u1 = store.board.tickets.find((x) => x.id === "u1");
    assert.equal(store.cluster.route("u1"), undefined);
    assert.equal(store.via("u1"), base);
    assert.equal(store.holderAway(u1), undefined);
    assert.equal(store.hostLive(u1), true);
    store.board.selected = "u1";
    store.sync();
    store.entry.draft = "carry on";
    store.submitPrompt();
    assert.equal(base.sent.at(-1)?.op, "prompt", "the words went to MacBook");
  }
});

// ---- T-1630 cold review (T-1543 Carbon) -----------------------------------------
import { heldBy } from "./cluster.js";

test("an unpinned computer a board names as running a ticket is its stranded holder, matched in any case (T-1630 FIX 1)", () => {
  const runs = { ...mini, tickets: ["u1"] };
  const a = { key: "A", device: HEX("a"), live: true, at: 30, reply: { peer_hosts: [runs], tickets: [card("u1", null)] } };
  assert.deepEqual(strandedHolder("u1", [a]), { device: HEX("d"), name: "Mini" });
  assert.equal(ownerOf("u1", [a]), undefined);
  // A computer here that is the one named, its id in another case: routed, not stranded.
  const d = { key: "D", device: HEX("d"), live: false, at: 5, reply: { tickets: [] } };
  const upper = { ...a, reply: { ...a.reply, peer_hosts: [{ ...runs, device: HEX("d").toUpperCase() }] } };
  assert.equal(strandedHolder("u1", [upper, d]), undefined);
  assert.equal(ownerOf("u1", [upper, d]), "D");
  // A computer here showing the session wins over another's list.
  const seatedHere = { ...a, reply: { ...a.reply, tickets: [card("u1", working("s1"))] } };
  assert.equal(strandedHolder("u1", [seatedHere]), undefined);
  // The card's own holder speaks only where no computer's answer has the ticket.
  const bare = { key: "A", device: HEX("a"), live: false, at: 0 };
  const held = card("u1", working("s1"), takenOver(HEX("d")));
  assert.equal(heldBy("u1", [bare], held), HEX("d"));
  assert.deepEqual(strandedHolder("u1", [bare], held, () => "Mini"), { device: HEX("d"), name: "Mini" });
  assert.equal(heldBy("u1", [{ ...bare, reply: { tickets: [card("u1", working("s1"))] } }], held), undefined);
});

test("a card held out of reach on a board on one computer takes no words live (T-1630 FIX 2)", (t) => {
  const { store } = clusterStore(t);
  store.onReply(boardOf([card("u1", working("s1"), takenOver(HEX("d"))), card("u2", working("s2"))], { host_device: HEX("a") }));
  const [u1, u2] = ["u1", "u2"].map((id) => store.board.tickets.find((x) => x.id === id));
  // MacBook's s1 on a card Mini holds is MacBook's own, never shown (T-1667 B2).
  assert.equal(u1.agent, undefined, "the stranded card shows none of MacBook's seat");
  assert.equal(store.mailsPrompt(u1), false);
  assert.equal(u2.agent.promptable, true, "the paired computer's own card is");
});

// Words for Mini's agent, written while the page is away, on a board whose
// computers' answers the page does not hold: none leave for MacBook's pin.
function refusesAway(store, mail, name = "Mini") {
  const u1 = store.board.tickets.find((x) => x.id === "u1");
  assert.equal(store.holderAway(u1)?.name, name);
  assert.equal(store.mailsPrompt(u1), false);
  store.board.selected = "u1";
  store.sync();
  mail.length = 0;
  store.entry.draft = "carry on";
  store.submitPrompt();
  store.sealPrompt(store.entry, u1);
  assert.equal(store.promptMail.of(store.active.pin.board, "u1"), undefined, "no letter");
  assert.deepEqual(mail.filter((f) => f.kind === "deposit"), [], "nothing deposited");
  assert.equal(store.entry.draft, "carry on");
  assert.match(store.entry.delivery, new RegExp(`${name} · Out of reach`));
}

test("a cold reload while away refuses away-mail for a holder out of reach (T-1630 BLOCKER 1)", async (t) => {
  const kept = new BoardState();
  kept.update(boardOf([card("u1", working("s1"), takenOver(HEX("d")))], { team_board: HEX("7"), host_device: HEX("a") }));
  const { store, mail } = clusterStore(t, { mailPrompts: true, awake: false, kept: { peers: [{ device: HEX("d"), name: "Mini" }] } });
  store.storage.readBoard = async () => ({ snapshot: kept.snapshot(), savedAt: Date.now() - 60000 });
  await store.restoreBoard(store.active);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(store.live, false);
  assert.equal(store.cluster.host("ctl-a").reply, undefined, "no computer's answer is held");
  refusesAway(store, mail);
});

test("a shelf read on a board on one computer is held for routing and learns the seat (T-1630 BLOCKER 1)", async (t) => {
  const { store, mail } = clusterStore(t, { mailPrompts: true, awake: false });
  store.crypto.shelf = (pin, item) => item;
  const shelved = (peers) => [{ kind: "board", at: Date.now(), board: boardOf([card("u1", working("s1"), takenOver(HEX("d")))],
    { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook", peer_hosts: peers }) }];
  store.onShelf(shelved([mini]));
  assert.equal(store.cluster.host("ctl-a").reply?.tickets?.[0]?.holder_device, HEX("d"), "the paired computer's board is held");
  assert.equal(store.cluster.size, 1);
  refusesAway(store, mail);
  // A later shelf gives Mini's pin. MacBook's s1 is its own, never Mini's
  // (T-1667); Mini's own shelf names its agent, and its words wait there.
  store.entry.delivery = "";
  store.onShelf(shelved([miniPinned]));
  assert.equal(store.cluster.size, 1, "the saved roster is still unread");
  await settled();
  assert.equal(store.cluster.size, 2, "Mini is reached from the shelf's list");
  assert.equal(store.routeOf("u1")?.key, HEX("9"));
  assert.equal(store.mailsPrompt(store.board.tickets.find((x) => x.id === "u1")), false, "MacBook's s1 is not Mini's");
  store.onShelf(shelfOf(Date.now(), [card("u1", working("uuid-mini"), takenOver(HEX("d")))], { host_device: HEX("d") }), HEX("9"));
  assert.equal(store.mailsPrompt(store.board.tickets.find((x) => x.id === "u1")), true);
  reviewInheritedMail(store, mail);
  store.submitPrompt();
  assert.equal(store.promptMail.of("ctl-a", "u1")?.host, HEX("9"));
  assert.equal(mail.at(-1).envelope.pin.board, HEX("9"), "sealed to Mini's pin");
  assert.equal(mail.at(-1).envelope.body.session, "uuid-mini");
});

test("switching boards while away and back refuses away-mail for a holder out of reach (T-1630 BLOCKER 1)", async (t) => {
  const { store, base, mail } = clusterStore(t, { mailPrompts: true });
  t.mock.method(store, "detail", () => {});
  let reads = 0;
  store.storage.readPeers = async () => (reads++, undefined);
  const other = { pin: { board: "ctl-b", relay: "wss://relay" }, title: "Other", collects: true, mailPrompts: true };
  store.identity.boards.push(other);
  store.onReply(boardOf([card("u1", working("s1"), takenOver(HEX("d")))], { team_board: HEX("7"), host_device: HEX("a"),
    host_name: "MacBook", peer_hosts: [mini] }));
  await new Promise((resolve) => setTimeout(resolve, 0));
  // MacBook drops; the page goes to the other board and back, offline.
  base.online = false;
  store.openBoard(other);
  await new Promise((resolve) => setTimeout(resolve, 0));
  const before = reads;
  store.openBoard(store.identity.boards[0]);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(reads, before + 1, "what was kept of the board's computers is read again");
  assert.equal(store.live, false);
  assert.equal(store.cluster.host("ctl-a").reply, undefined, "the cluster let go of MacBook's answer");
  refusesAway(store, mail);
});

// ---- T-1630 round 2 (T-1543 Carbon): three computers ------------------------------
// MacBook paired, Studio pinned, Mini unpinned; what the last visit kept.
const studioKept = { device: HEX("b"), name: "Studio", pin: { board: HEX("c"), grant: HEX("e"), host: { sign: HEX("a", 64), kex: HEX("f", 64) } } };

test("a cold reload never lets Studio's older board mask the newer holder on the board last shown (T-1630 round 2 BLOCKER 1)", async (t) => {
  const older = new BoardState();
  older.update(boardOf([card("u1", working("s1"))], { host_device: HEX("b") }));
  const shown = new BoardState();
  shown.update(boardOf([card("u1", working("s1"), takenOver(HEX("d"), 50))], { team_board: HEX("7"), host_device: HEX("a") }));
  const kept = { peers: [studioKept, { device: HEX("d"), name: "Mini" }],
    boards: { [HEX("c")]: { snapshot: older.snapshot(), at: Date.now() - 120000 } } };
  const { store, mail } = clusterStore(t, { mailPrompts: true, awake: false, kept });
  // The computers' read lands first and remerges Studio's older board.
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(store.cluster.size, 2);
  assert.equal(store.board.tickets.find((x) => x.id === "u1").holder_device, undefined, "Studio's older card");
  store.storage.readBoard = async () => ({ snapshot: shown.snapshot(), savedAt: Date.now() - 60000 });
  await store.restoreBoard(store.active);
  assert.equal(store.board.tickets.find((x) => x.id === "u1").holder_device, HEX("d"), "the board as last shown");
  assert.notEqual(store.routeOf("u1")?.key, HEX("c"), "never Studio's mailbox");
  refusesAway(store, mail);
});

test("the paired computer's newer shelf reaches a computer it names, with others already known (T-1630 round 2 FIX 1)", async (t) => {
  const { store, mail } = clusterStore(t, { mailPrompts: true, awake: false, kept: { peers: [studioKept] } });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(store.cluster.size, 2);
  store.crypto.shelf = (pin, item) => item;
  store.onShelf([{ kind: "board", at: Date.now(), board: boardOf([card("u1", working("s1"), takenOver(HEX("d")))],
    { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook", peer_hosts: [studio, miniPinned] }) }]);
  assert.equal(store.cluster.size, 3, "Mini is reached from MacBook's shelf");
  assert.equal(store.routeOf("u1")?.key, HEX("9"));
  // MacBook's s1 is its own, never Mini's (T-1667): Mini's shelf names its agent.
  assert.equal(store.board.tickets.find((x) => x.id === "u1").agent, undefined);
  store.onShelf(shelfOf(Date.now(), [card("u1", working("uuid-mini"), takenOver(HEX("d")))], { host_device: HEX("d") }), HEX("9"));
  const u1 = store.board.tickets.find((x) => x.id === "u1");
  assert.equal(store.mailsPrompt(u1), true);
  store.board.selected = "u1";
  store.sync();
  store.entry.draft = "carry on";
  store.submitPrompt();
  assert.equal(store.promptMail.of("ctl-a", "u1")?.host, HEX("9"));
  assert.equal(mail.at(-1).envelope.pin.board, HEX("9"), "sealed to Mini's pin");
  // An older shelf, or one listing no computers, drops none.
  store.onShelf([{ kind: "board", at: Date.now() - 60000, board: boardOf([card("u1", working("s1"), takenOver(HEX("d")))],
    { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] }) }]);
  store.onShelf([{ kind: "board", at: Date.now() + 1000, board: boardOf([card("u1", working("s1"), takenOver(HEX("d")))],
    { team_board: HEX("7"), host_device: HEX("a") }) }]);
  assert.equal(store.cluster.size, 3);
});

// ---- T-1634 (T-1624 Astra round 3 A-H9): one holder for route and seal --------------
// MacBook paired, Studio and Mini both pinned; the last visit kept Studio as
// the session's computer, and the board last shown names Mini, newer.
const miniKept = { device: HEX("d"), name: "Mini", pin: { board: HEX("9"), grant: HEX("e"), host: { sign: HEX("a", 64), kex: HEX("f", 64) } } };

async function rememberedStudioNewerMini(t, { since = 50 } = {}) {
  const older = new BoardState();
  older.update(boardOf([card("u1", working("uuid-studio"), takenOver(HEX("b"), 10))], { host_device: HEX("b") }));
  const shown = new BoardState();
  shown.update(boardOf([card("u1", working("uuid-mini"), takenOver(HEX("d"), since))], { team_board: HEX("7"), host_device: HEX("a") }));
  const kept = { peers: [studioKept, miniKept], owners: { u1: HEX("c") }, seats: { "uuid-mini": HEX("9") },
    boards: { [HEX("c")]: { snapshot: older.snapshot(), at: Date.now() - 120000 } } };
  const made = clusterStore(t, { mailPrompts: true, awake: false, kept, open: false });
  const { store, entry } = made;
  t.mock.method(store, "detail", () => {});
  // A reload as `openBoard` makes it: the board last shown is read back
  // before what was kept of the board's computers.
  store.storage.readBoard = async () => ({ snapshot: shown.snapshot(), savedAt: Date.now() - 60000 });
  const readPeers = store.storage.readPeers;
  store.storage.readPeers = async (id) => (await new Promise((resolve) => setTimeout(resolve, 0)), readPeers(id));
  store.openBoard(entry);
  await new Promise((resolve) => setTimeout(resolve, 5));
  assert.equal(store.cluster.size, 3, "MacBook, Studio and Mini");
  assert.equal(store.cluster.owners.get("u1"), HEX("c"), "the last visit's owner, restored by the reload");
  // The board as last shown, but the newer holder Studio's kept board names
  // stays on its card (T-1663).
  assert.equal(store.board.tickets.find((x) => x.id === "u1").holder_device, since > 10 ? HEX("d") : HEX("b"));
  return made;
}

function reviewInheritedMail(store, mail) {
  assert.equal(store.entry.review, true);
  const count = mail.length;
  store.submitPrompt();
  assert.equal(mail.length, count, "a new agent needs review before away-mail too");
  store.reviewDraft();
}

function sealsFor(store, mail, pin) {
  const u1 = store.board.tickets.find((x) => x.id === "u1");
  assert.equal(store.mailsPrompt(u1), true);
  store.board.selected = "u1";
  store.sync();
  store.entry.draft = "carry on";
  if (store.entry.review) reviewInheritedMail(store, mail);
  store.submitPrompt();
  assert.equal(store.promptMail.of("ctl-a", "u1")?.host, pin, "waits for that computer");
  assert.equal(mail.at(-1).envelope.pin.board, pin, "sealed to that computer's pin");
}

for (const shelfFirst of [true, false]) {
  for (const shelfAt of [10, 90]) {
    const savedAt = 50;
    const shelfWins = shelfAt > savedAt;
    test(`cold reload seals to the newer ${shelfWins ? "shelved" : "saved"} holder with the ${shelfFirst ? "shelf" : "cache"} first`, async (t) => {
      // An upgraded page saw uuid-mini on Mini before the reload (T-1670).
      const kept = { peers: [studioKept, miniKept], seats: { "uuid-mini": HEX("9") } };
      const { store, entry, mail } = clusterStore(t, { mailPrompts: true, awake: false, kept, open: false });
      t.mock.method(store, "detail", () => {});
      const saved = new BoardState();
      saved.update(boardOf([card("u1", working("uuid-mini"), takenOver(HEX("d"), savedAt))]));
      const read = Promise.withResolvers();
      store.storage.readBoard = () => read.promise;
      store.rememberBoard.mock.restore();
      const saveBoard = store.storage.saveBoard = t.mock.fn(async () => {});
      store.crypto.shelf = (_pin, item) => JSON.stringify(JSON.parse(item).body);
      const receiveShelf = () => store.onMail({ kind: "shelf", board: HEX("c"), items: [
        shelved([card("u1", working("uuid-studio"), takenOver(HEX("b"), shelfAt))], shelfAt, { host_device: HEX("b") }),
      ] });

      store.openBoard(entry);
      await Promise.resolve(); // The peer pins are back while the board read is pending.
      if (shelfFirst) {
        receiveShelf();
        assert.equal(store.board.receivedAt, shelfAt);
        assert.equal(saveBoard.mock.callCount(), 0, "the shelf is provisional until the saved board is read");
        assert.equal(store.mailsPrompt(store.board.current), false);
        store.entry.draft = "carry on";
        store.awayAsk = { ticket: "u1" };
        store.confirmAway();
        assert.equal(store.letterOf(store.board.current), undefined);
        assert.equal(store.entry.draft, "carry on");
      }
      read.resolve({ snapshot: saved.snapshot(), savedAt });
      await read.promise;
      if (!shelfFirst) receiveShelf();

      assert.equal(store.board.receivedAt, Math.max(shelfAt, savedAt));
      assert.equal(store.board.shelved, shelfWins);
      assert.deepEqual(saveBoard.mock.calls.map(({ arguments: [, value] }) => value.savedAt), shelfWins ? [shelfAt] : []);
      const pin = shelfWins ? HEX("c") : HEX("9");
      assert.equal(store.routeOf("u1")?.key, pin);
      sealsFor(store, mail, pin);
    });
  }
}

// T-1663: the shelf is the newer snapshot (90) but names the older holder
// (Studio since 10); the saved board (50) names Mini since 50. Each ticket
// keeps its newest holder whichever arrives first, the rest is the shelf's.
for (const shelfFirst of [true, false]) for (const studioSession of ["uuid-studio", null]) {
  test(`a newer shelf with an older holder keeps the saved board's newer holder and its session, ${shelfFirst ? "shelf" : "cache"} first, Studio ${studioSession ? "seated" : "seatless"} (T-1663)`, async (t) => {
    const [savedAt, shelfAt] = [50, 90];
    // An upgraded page saw uuid-mini on Mini before the reload (T-1670).
    const kept = { peers: [studioKept, miniKept], seats: { "uuid-mini": HEX("9") } };
    const { store, entry, mail } = clusterStore(t, { mailPrompts: true, awake: false, kept, open: false });
    t.mock.method(store, "detail", () => {});
    const saved = new BoardState();
    saved.update(boardOf([card("u1", working("uuid-mini"), { ...takenOver(HEX("d"), savedAt), title: "saved" })]));
    const read = Promise.withResolvers();
    store.storage.readBoard = () => read.promise;
    store.rememberBoard.mock.restore();
    const saveBoard = store.storage.saveBoard = t.mock.fn(async () => {});
    store.crypto.shelf = (_pin, item) => JSON.stringify(JSON.parse(item).body);
    const receiveShelf = () => store.onMail({ kind: "shelf", board: HEX("c"), items: [
      shelved([card("u1", studioSession && working(studioSession), { ...takenOver(HEX("b"), 10), title: "shelved" })], shelfAt, { host_device: HEX("b") }),
    ] });

    store.openBoard(entry);
    await Promise.resolve();
    if (shelfFirst) receiveShelf();
    read.resolve({ snapshot: saved.snapshot(), savedAt });
    await read.promise;
    if (!shelfFirst) receiveShelf();

    assert.equal(store.board.receivedAt, shelfAt, "the shelf is the newer board");
    assert.equal(store.board.shelved, true);
    const u1 = store.board.tickets.find((x) => x.id === "u1");
    assert.deepEqual([u1.holder_device, u1.holder_since_ms], [HEX("d"), savedAt], "Mini, the newer holder");
    assert.equal(u1.title, "shelved", "the shelf's own ticket fields stay");
    assert.equal(u1.agent?.session, "uuid-mini", "the holder's seat moves with it (B2)");
    // What a reload reads back names Mini too.
    const kept1 = saveBoard.mock.calls.at(-1).arguments[1];
    assert.equal(kept1.savedAt, shelfAt);
    assert.equal(kept1.snapshot.tickets.find((x) => x.id === "u1").holder_device, HEX("d"));
    assert.equal(store.routeOf("u1")?.key, HEX("9"), "routed to Mini");
    sealsFor(store, mail, HEX("9"));
    assert.equal(mail.at(-1).envelope.body.session, "uuid-mini", "sealed to Mini's session");
  });
}

test("an older shelf is not laid over the board shown, but its newer holder is kept (T-1663)", (t) => {
  const { store } = clusterStore(t, { open: false });
  store.board = new BoardState();
  store.boards.set(store.active.pin.board, store.board);
  store.board.update(boardOf([card("u1", null, { ...takenOver(HEX("d"), 50), title: "shown" })]), { cached: true, at: 50 });
  store.takeShelved({ kind: "board", at: 30, board: boardOf([card("u1", null, { ...takenOver(HEX("b"), 60), title: "older" })]) });
  const u1 = store.board.tickets[0];
  assert.equal(store.board.receivedAt, 50, "the board shown stays");
  assert.deepEqual([u1.holder_device, u1.holder_since_ms, u1.title], [HEX("b"), 60, "shown"]);
});

// ---- T-1663 round 1 (cold review B1–B4 and siblings) ---------------------------
// What the page last wrote of the board: its savedAt and u1's holder.
const keptHolder = (saveBoard) => {
  const value = saveBoard.mock.calls.at(-1)?.arguments[1];
  const u1 = value?.snapshot.tickets.find((x) => x.id === "u1");
  return [value?.savedAt, u1?.holder_device, u1?.holder_since_ms];
};
function writes(t, store) {
  store.rememberBoard.mock.restore();
  store.crypto.shelf = (_pin, item) => item;
  return (store.storage.saveBoard = t.mock.fn(async () => {}));
}
const shelfOf = (at, tickets, extra) => [{ kind: "board", at, board: boardOf(tickets, extra) }];

test("B1: a card as new as every computer's memory still names its newer holder (T-1663)", () => {
  const mini = card("u1", working("uuid-mini"), takenOver(HEX("d"), 50));
  const studioSays = { tickets: [card("u1", working("uuid-studio"), takenOver(HEX("b"), 10))] };
  // A board on one computer: its shelf at 90, the card merged at 90.
  const one = { key: "B", device: HEX("b"), live: false, at: 90, reply: studioSays };
  assert.equal(heldBy("u1", [one], mini, 90), HEX("d"));
  // A card with no moment of its own never ties.
  assert.equal(heldBy("u1", [{ ...one, at: 0 }], mini, 0), HEX("b"));
  // Every computer's answer held, none newer than the card: routed to Mini.
  const c = new Cluster(() => ({ stop() {} }));
  c.open([{ key: "B", device: HEX("b") }, { key: "D", device: HEX("d") }], { stop() {} });
  c.remembered("B", studioSays, 90);
  c.remembered("D", { tickets: [card("u1", null)] }, 40);
  assert.equal(c.route("u1", mini, undefined, 90)?.key, "D");
});

test("B3: a live board's holder survives the connection dropping and a newer stale shelf (T-1663)", (t) => {
  const { store } = clusterStore(t);
  const saveBoard = writes(t, store);
  store.onReply(boardOf([card("u1", working("uuid-mini"), takenOver(HEX("d"), 50))]));
  assert.equal(store.board.cached, false);
  store.onLost();
  const at = Date.now() + 60000;
  store.onShelf(shelfOf(at, [card("u1", working("uuid-studio"), takenOver(HEX("b"), 10))]));
  const u1 = store.board.tickets.find((x) => x.id === "u1");
  assert.deepEqual([store.board.receivedAt, store.board.shelved], [at, true], "the newer shelf is laid");
  assert.deepEqual([u1.holder_device, u1.agent.session], [HEX("d"), "uuid-mini"]);
  // What is written names Mini (the same board the live answer wrote).
  assert.deepEqual(keptHolder(saveBoard).slice(1), [HEX("d"), 50]);
});

async function savedMini(store, savedAt = 50) {
  const saved = new BoardState();
  saved.update(boardOf([card("u1", working("uuid-mini"), takenOver(HEX("d"), 50))]));
  store.storage.readBoard = async () => ({ snapshot: saved.snapshot(), savedAt });
  store.board = undefined;
  store.boards.clear();
  await store.restoreBoard(store.active);
}

test("B4a: an older shelf's newer holder over the saved board is written, on one computer and on several (T-1663)", async (t) => {
  // One computer: the shelf lands through takeShelved.
  {
    const { store } = clusterStore(t);
    const saveBoard = writes(t, store);
    await savedMini(store);
    store.onShelf(shelfOf(30, [card("u1", working("uuid-studio"), takenOver(HEX("b"), 60))]));
    assert.equal(store.board.receivedAt, 50, "the saved board stays");
    assert.deepEqual(keptHolder(saveBoard), [50, HEX("b"), 60]);
  }
  // Several: the shelf lands as the whole board's.
  {
    const { store } = clusterStore(t, { awake: false, kept: { peers: [studioKept, miniKept] } });
    await new Promise((resolve) => setTimeout(resolve, 0));
    const saveBoard = writes(t, store);
    await savedMini(store);
    store.onShelf(shelfOf(30, [card("u1", working("uuid-studio"), takenOver(HEX("b"), 60))], { host_device: HEX("b") }), HEX("c"));
    assert.equal(store.board.receivedAt, 50, "the saved board stays");
    assert.deepEqual(keptHolder(saveBoard), [50, HEX("b"), 60]);
  }
});

test("B4b: an older shelf first, then the saved board read: the shelf's newer holder is written (T-1663)", async (t) => {
  const { store, entry } = clusterStore(t, { awake: false, kept: { peers: [studioKept, miniKept] }, open: false });
  t.mock.method(store, "detail", () => {});
  const saved = new BoardState();
  saved.update(boardOf([card("u1", working("uuid-mini"), takenOver(HEX("d"), 50))]));
  const read = Promise.withResolvers();
  store.storage.readBoard = () => read.promise;
  const saveBoard = writes(t, store);
  store.openBoard(entry);
  await Promise.resolve();
  store.onMail({ kind: "shelf", board: HEX("c"), items: shelfOf(30,
    [card("u1", working("uuid-studio"), takenOver(HEX("b"), 60))], { host_device: HEX("b") }) });
  assert.equal(saveBoard.mock.callCount(), 0, "provisional until the saved board is read");
  read.resolve({ snapshot: saved.snapshot(), savedAt: 50 });
  await read.promise;
  await Promise.resolve();
  assert.deepEqual([store.board.receivedAt, store.board.shelved], [50, false], "the saved board is laid");
  assert.deepEqual(keptHolder(saveBoard), [50, HEX("b"), 60]);
});

test("B4c: a second, older shelf's newer holder is written (T-1663)", (t) => {
  const { store } = clusterStore(t);
  const saveBoard = writes(t, store);
  store.onShelf(shelfOf(90, [card("u1", working("uuid-mini"), takenOver(HEX("d"), 50))]));
  assert.deepEqual(keptHolder(saveBoard), [90, HEX("d"), 50]);
  store.onShelf(shelfOf(30, [card("u1", working("uuid-studio"), takenOver(HEX("b"), 95))]));
  assert.equal(store.board.receivedAt, 90);
  assert.deepEqual(keptHolder(saveBoard), [90, HEX("b"), 95]);
});

test("mergeBoards keeps the newest holder any computer names when its own computer has no answer (T-1663)", () => {
  const a = { key: "A", device: HEX("a"), live: false, at: 90,
    reply: { title: "Repo", columns: ["TODO"], tickets: [card("u1", null, takenOver(HEX("d"), 50))] } };
  const b = { key: "B", device: HEX("b"), live: false, at: 95,
    reply: { title: "Repo", columns: ["TODO"], tickets: [card("u1", working("uuid-studio"), { ...takenOver(HEX("b"), 10), title: "b" })] } };
  const d = { key: "D", device: HEX("d"), live: false, at: 0 };
  const merged = mergeBoards([a, b, d], "A");
  const u1 = merged.reply.tickets[0];
  assert.deepEqual([u1.holder_device, u1.holder_since_ms, u1.title], [HEX("d"), 50, "b"], "B's card, Mini's holder");
  assert.equal(merged.owners.get("u1"), "D");
  assert.equal(u1.agent, undefined, "never Studio's uuid-studio beside Mini");
  // A seat on a card naming another holder is its reporter's, and never
  // rides (T-1667): MacBook's card naming Mini carries none of it.
  const seated = { ...a, reply: { ...a.reply, tickets: [card("u1", working("uuid-a"), { ...takenOver(HEX("d"), 50), workspace: { kind: "worktree" } })] } };
  const moved = mergeBoards([seated, b, d], "A").reply.tickets[0];
  assert.deepEqual([moved.holder_device, moved.agent, moved.workspace], [HEX("d"), undefined, undefined]);
  // Mini's own card, its holder named in another case, is the same holder:
  // A's newer since moves the pair alone, and Mini's seat stays.
  const own = { ...d, at: 40, reply: { title: "Repo", columns: ["TODO"],
    tickets: [card("u1", working("uuid-mini"), { ...takenOver(HEX("d").toUpperCase(), 10), workspace: { kind: "worktree" } })] } };
  const kept = mergeBoards([a, b, own], "A").reply.tickets[0];
  assert.deepEqual([kept.holder_since_ms, kept.agent?.session, kept.workspace?.kind], [50, "uuid-mini", "worktree"]);
});

test("the merged board laid over the saved one keeps the holder's session on the same claim (T-1663)", async (t) => {
  const { store, mail } = clusterStore(t, { mailPrompts: true, awake: false, kept: { peers: [studioKept, miniKept], seats: { "uuid-mini": HEX("9") } } });
  await new Promise((resolve) => setTimeout(resolve, 0));
  t.mock.method(store, "detail", () => {});
  const saveBoard = writes(t, store);
  await savedMini(store);
  // MacBook's shelf names Mini since 50 with no agent; Studio's, newer, names
  // itself since 10 with uuid-studio: the merged card is Studio's, Mini's holder.
  store.onShelf(shelfOf(90, [card("u1", null, takenOver(HEX("d"), 50))], { team_board: HEX("7"), host_device: HEX("a") }));
  store.onShelf(shelfOf(95, [card("u1", working("uuid-studio"), takenOver(HEX("b"), 10))], { host_device: HEX("b") }), HEX("c"));
  assert.equal(store.board.receivedAt, 95, "the merged board is laid");
  const u1 = store.board.tickets.find((x) => x.id === "u1");
  assert.deepEqual([u1.holder_device, u1.holder_since_ms, u1.agent?.session], [HEX("d"), 50, "uuid-mini"]);
  assert.equal(keptHolder(saveBoard)[1], HEX("d"));
  assert.equal(saveBoard.mock.calls.at(-1).arguments[1].snapshot.tickets[0].agent?.session, "uuid-mini", "written so");
  sealsFor(store, mail, HEX("9"));
  assert.equal(mail.at(-1).envelope.body.session, "uuid-mini");
});

test("a same-claim card without the seat never wipes the holder's, in either order (T-1663)", () => {
  const mini = card("u1", working("uuid-mini"), { ...takenOver(HEX("d"), 50), workspace: { kind: "worktree" } });
  const bare = card("u1", null, takenOver(HEX("d"), 50));
  for (const [first, second] of [[[mini, 50], [bare, 95]], [[bare, 95], [mini, 50]]]) {
    const b = new BoardState();
    b.update(boardOf([first[0]]), { cached: true, at: first[1] });
    b.update(boardOf([second[0]]), { cached: true, at: second[1] });
    assert.deepEqual([b.tickets[0].agent?.session, b.tickets[0].workspace?.kind], ["uuid-mini", "worktree"]);
  }
  // A card that shows its own agent on the same claim keeps it.
  const b = new BoardState();
  b.update(boardOf([mini]), { cached: true, at: 50 });
  b.update(boardOf([card("u1", working("uuid-new"), takenOver(HEX("d"), 50))]), { cached: true, at: 95 });
  assert.equal(b.tickets[0].agent.session, "uuid-new");
});

test("holderOf ties by the greater device in any order, and a negative since is none (T-1663)", () => {
  const at = (key, holder, since, when) => ({ key, device: HEX(key.toLowerCase()), live: false, at: when,
    reply: { tickets: [card("u1", null, { holder_device: holder, ...(since !== undefined && { holder_since_ms: since }) })] } });
  const [x, y] = [at("A", HEX("b"), 20, 10), at("C", HEX("d"), 20, 10)];
  assert.equal(holderOf("u1", [x, y]), HEX("d"));
  assert.equal(holderOf("u1", [y, x]), HEX("d"));
  // -5 reads as no since: the newer memory decides, not the unmarked claim.
  const [neg, bare] = [at("A", HEX("d"), -5, 10), at("C", HEX("b"), undefined, 5)];
  assert.equal(holderOf("u1", [bare, neg]), HEX("d"));
});

test("remergeCached: a board read back first takes a newer holder from a computer's kept board, and is written (T-1663)", async (t) => {
  const { store } = await rememberedStudioNewerMini(t, { since: 5 });
  assert.equal(store.board.tickets.find((x) => x.id === "u1").holder_device, HEX("b"), "Studio's since 10 over Mini's 5");
  assert.ok(store.rememberBoard.mock.calls.some(({ arguments: [, opts] }) => opts?.holders), "written");
  assert.equal(store.cluster.owners.get("u1"), HEX("c"), "the routing owners are not merged over");
});

test("one ticket's holder claims merge alike in either order, ties by the newer memory then the device (T-1663)", () => {
  const lay = (first, second) => {
    const b = new BoardState();
    b.update(boardOf([first.card]), { cached: true, at: first.at });
    b.update(boardOf([second.card]), { cached: true, at: second.at });
    const u1 = b.tickets[0];
    return [u1.holder_device, u1.holder_since_ms, u1.title];
  };
  const both = (x, y) => {
    const one = lay(x, y);
    const two = lay(y, x);
    assert.deepEqual(one.slice(0, 2), two.slice(0, 2), "the same holder in either order");
    return one.slice(0, 2);
  };
  const at = (at, holder, since, title = "t") => ({ at, card: card("u1", null, { ...(holder && takenOver(holder, since)), title }) });
  assert.deepEqual(both(at(90, HEX("b"), 10), at(50, HEX("d"), 50)), [HEX("d"), 50], "the later holder_since_ms");
  assert.deepEqual(both(at(90, HEX("b"), 20), at(50, HEX("d"), 20)), [HEX("b"), 20], "a tie: the newer memory");
  assert.deepEqual(both(at(50, HEX("b"), 20), at(50, HEX("d"), 20)), [HEX("d"), 20], "then the greater device");
  assert.deepEqual(both(at(90, null), at(50, HEX("d"), 50)), [HEX("d"), 50], "a memory naming none keeps the other's");
  // Ticket fields other than the holder are the newer memory's.
  assert.equal(lay(at(50, HEX("d"), 50, "old"), at(90, HEX("b"), 10, "new"))[2], "new");
  // A live answer is the daemon's word: no memory speaks over it.
  const live = new BoardState();
  live.update(boardOf([card("u1", null, { ...takenOver(HEX("d"), 50) })]), { cached: true, at: 50 });
  live.update(boardOf([card("u1", null, { ...takenOver(HEX("b"), 10) })]));
  assert.equal(live.tickets[0].holder_device, HEX("b"));
});

test("a remembered Studio session never routes or seals past Mini's newer holder card (T-1634)", async (t) => {
  const { store, mail } = await rememberedStudioNewerMini(t);
  const hosts = store.cluster.list();
  const u1 = store.board.tickets.find((x) => x.id === "u1");
  assert.equal(heldBy("u1", hosts, u1, store.board.receivedAt), HEX("d"), "held by Mini");
  assert.equal(store.routeOf("u1")?.key, HEX("9"), "routed to Mini");
  assert.equal(store.routeOf("u1")?.name, "Mini");
  assert.equal(store.via("u1"), store.cluster.host(HEX("9")).conn, "live actions go to Mini");
  sealsFor(store, mail, HEX("9"));
});

test("Studio's own newer holder word still routes and seals to Studio (T-1634)", async (t) => {
  // The card's Mini is older than Studio's own word: Studio holds it.
  const { store, mail } = await rememberedStudioNewerMini(t, { since: 5 });
  const u1 = store.board.tickets.find((x) => x.id === "u1");
  assert.equal(heldBy("u1", store.cluster.list(), u1, store.board.receivedAt), HEX("b"), "held by Studio");
  assert.equal(store.routeOf("u1")?.key, HEX("c"), "routed to Studio");
  sealsFor(store, mail, HEX("c"));
});

test("where no computer names a holder, the remembered session still routes (T-1634)", (t) => {
  const c = new Cluster(() => ({ stop() {} }));
  c.open([{ key: "A", device: HEX("a"), name: "MacBook" }, { key: "B", device: HEX("b"), name: "Studio" }], { stop() {} });
  c.owners.set("u1", "B");
  assert.equal(c.route("u1", card("u1", working("s1")))?.key, "B", "no holder said: what was kept");
  // A holder named on the card, the computers' answers not held: it wins over what was kept.
  assert.equal(c.route("u1", card("u1", working("s1"), takenOver(HEX("a"))))?.key, "A");
});

// ---- T-1634 cold review (T-1543 Carbon) -------------------------------------------
import { holdingOf } from "./cluster.js";

test("a newer holder card outweighs every computer's older memory, and an older shelf keeps the newer board (T-1634 FIX 1)", async (t) => {
  const studioOld = new BoardState();
  studioOld.update(boardOf([card("u1", working("uuid-studio"), takenOver(HEX("b"), 10))], { host_device: HEX("b") }));
  const miniOld = new BoardState();
  miniOld.update(boardOf([], { host_device: HEX("d") }));
  const shown = new BoardState();
  shown.update(boardOf([card("u1", working("uuid-mini"), takenOver(HEX("d"), 50))], { team_board: HEX("7"), host_device: HEX("a") }));
  const now = Date.now();
  const kept = { peers: [studioKept, miniKept], seats: { "uuid-mini": HEX("9") }, boards: {
    [HEX("c")]: { snapshot: studioOld.snapshot(), at: now - 120000 },
    [HEX("9")]: { snapshot: miniOld.snapshot(), at: now - 120000 } } };
  const { store, mail, saved } = clusterStore(t, { mailPrompts: true, awake: false, kept });
  await new Promise((resolve) => setTimeout(resolve, 0));
  store.storage.readBoard = async () => ({ snapshot: shown.snapshot(), savedAt: now - 60000 });
  store.board = undefined;
  store.boards.clear();
  await store.restoreBoard(store.active);
  assert.equal(store.board.receivedAt, now - 60000);
  // MacBook's shelf, older than the board shown: every computer now holds an answer, all older.
  store.crypto.shelf = (pin, item) => item;
  saved.length = 0;
  store.onShelf([{ kind: "board", at: now - 90000, board: boardOf([card("u1", working("s1"))],
    { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook" }) }]);
  assert.ok(store.cluster.list().every((h) => h.reply && !h.live), "no computer lacks an answer");
  assert.equal(store.board.receivedAt, now - 60000, "the older shelf never lays over the newer board");
  assert.equal(store.board.tickets.find((x) => x.id === "u1").holder_device, HEX("d"));
  assert.equal(store.routeOf("u1")?.key, HEX("9"), "routed to Mini");
  sealsFor(store, mail, HEX("9"));
  // Studio's shelf is kept for a reload, as its live answer would be.
  saved.length = 0;
  store.onShelf([{ kind: "board", at: now - 30000, board: boardOf([card("u1", working("uuid-studio"), takenOver(HEX("b"), 10))],
    { host_device: HEX("b") }) }], HEX("c"));
  assert.equal(saved.at(-1)?.[1]?.boards?.[HEX("c")]?.at, now - 30000, "Studio's shelved board is kept");
  // A live computer's answer is not an older memory: the card does not speak over it.
  const live = [{ key: "B", device: HEX("b"), live: true, at: 1, reply: { tickets: [card("u1", working("s1"), takenOver(HEX("b"), 10))] } }];
  assert.equal(heldBy("u1", live, card("u1", working("s1"), takenOver(HEX("d"), 50)), 2), HEX("b"));
  assert.equal(heldBy("u1", [{ ...live[0], live: false }], card("u1", working("s1"), takenOver(HEX("d"), 50)), 2), HEX("d"));
  assert.equal(heldBy("u1", [{ ...live[0], live: false, at: 3 }], card("u1", working("s1"), takenOver(HEX("d"), 50)), 2), HEX("b"),
    "a card no newer than the computer's memory is not one more word");
});

// ---- T-1667 (T-1612 R8-web): Astra round 6 High #7 and the browser half of #8 ----
import { ownSeats, withNewerHolders } from "./cluster.js";

// Studio's own board names itself (since 10) at 90; Studio's shelf, older at
// 80, names Mini (since 50). Each order keeps Mini on Studio's board.
const studioSelf = (at = 90) => [{ kind: "board", at, board: boardOf([card("u1", null, { ...takenOver(HEX("b"), 10), title: "self" })], { host_device: HEX("b") }) }];
const studioNamesMini = (at = 80) => [{ kind: "board", at, board: boardOf([card("u1", null, { ...takenOver(HEX("d"), 50), title: "mini" })], { host_device: HEX("b") }) }];

test("one computer's older memory still lends a newer holder, in either order, never over its awake answer (T-1667)", () => {
  for (const savedFirst of [true, false]) {
    const c = new Cluster(() => ({ stop() {} }));
    c.open([{ key: "A", device: HEX("a") }, { key: "B", device: HEX("b") }, { key: "D", device: HEX("d") }], { stop() {} });
    const [self, mini] = [studioSelf()[0], studioNamesMini()[0]];
    const lay = (item) => c.remembered("B", item.board, item.at);
    assert.equal(lay(savedFirst ? self : mini), true);
    assert.equal(lay(savedFirst ? mini : self), true, "the second memory changed what Studio says");
    const u1 = c.host("B").reply.tickets[0];
    assert.deepEqual([c.host("B").at, u1.holder_device, u1.holder_since_ms, u1.title], [90, HEX("d"), 50, "self"]);
    assert.equal(c.route("u1")?.key, "D");
  }
  // An awake answer is the daemon's word: an older shelf changes nothing.
  const c = new Cluster(() => ({ stop() {}, online: true }));
  c.open([{ key: "A", device: HEX("a") }, { key: "B", device: HEX("b") }], { stop() {}, online: true });
  c.took("B", studioSelf()[0].board, 90);
  assert.equal(c.remembered("B", studioNamesMini()[0].board, 80), false);
  assert.equal(c.host("B").reply.tickets[0].holder_device, HEX("b"));
});

test("one computer's shelf frames keep the newest holder any frame names, in either order (T-1667)", () => {
  for (const frames of [[...studioSelf(), ...studioNamesMini()], [...studioNamesMini(), ...studioSelf()]]) {
    const [board] = mergeShelves([{ host: "B", items: frames }]);
    const u1 = board.board.tickets[0];
    assert.deepEqual([board.at, u1.holder_device, u1.holder_since_ms, u1.title], [90, HEX("d"), 50, "self"]);
  }
  // The holder moves with its seat; the same holder moves the pair alone.
  const seated = boardOf([card("u1", working("uuid-mini"), { ...takenOver(HEX("d"), 50), workspace: { kind: "worktree" } })]);
  const mine = boardOf([card("u1", working("uuid-b"), takenOver(HEX("b"), 10))]);
  assert.equal(withNewerHolders(mine, 90, seated, 80).tickets[0].agent.session, "uuid-mini");
  const again = boardOf([card("u1", working("uuid-b"), takenOver(HEX("b"), 40))]);
  assert.equal(withNewerHolders(mine, 90, again, 80).tickets[0].agent.session, "uuid-b");
  assert.equal(withNewerHolders(again, 90, mine, 80), again, "nothing newer: the board itself");
});

for (const savedFirst of [true, false]) {
  test(`Studio's saved board at 90 and its older shelf naming Mini show, keep and route to Mini, ${savedFirst ? "saved" : "shelf"} first (T-1667)`, async (t) => {
    const kept = { peers: [studioKept, miniKept], boards: { [HEX("c")]: { snapshot: (() => {
      const b = new BoardState();
      b.update(studioSelf()[0].board);
      return b.snapshot();
    })(), at: 90 } } };
    const { store, entry, saved } = clusterStore(t, { awake: false, kept, open: false });
    t.mock.method(store, "detail", () => {});
    const saveBoard = writes(t, store);
    store.storage.readBoard = async () => undefined;
    const peersRead = Promise.withResolvers();
    const readPeers = store.storage.readPeers;
    store.storage.readPeers = async (id) => (await peersRead.promise, readPeers(id));
    const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
    // Studio has its own pairing, so its shelf can arrive before the roster read.
    entry.team = HEX("7");
    store.identity.boards.push({ pin: studioKept.pin, device: studioKept.device, team: entry.team });
    store.openBoard(entry);
    await settle();
    // MacBook's own shelf names the seat's computers.
    store.onShelf(shelfOf(70, [card("u1", null)], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio, miniPinned] }));
    if (!savedFirst) store.onShelf(studioNamesMini(), HEX("c"));
    peersRead.resolve();
    await settle();
    if (savedFirst) store.onShelf(studioNamesMini(), HEX("c"));
    assert.equal(store.cluster.size, 3);
    assert.equal(store.cluster.host(HEX("c")).at, 90, "Studio's newer board stays its board");
    const u1 = store.board.tickets.find((x) => x.id === "u1");
    assert.deepEqual([u1.holder_device, u1.holder_since_ms], [HEX("d"), 50], "shows Mini");
    const studioKeptNow = saved.at(-1)?.[1]?.boards?.[HEX("c")];
    assert.equal(studioKeptNow?.at, 90);
    assert.equal(studioKeptNow?.snapshot.tickets.find((x) => x.id === "u1").holder_device, HEX("d"), "Studio's kept board names Mini");
    assert.deepEqual(keptHolder(saveBoard).slice(1), [HEX("d"), 50], "the board written names Mini");
    assert.equal(store.routeOf("u1")?.key, HEX("9"), "Mini's pin");
  });
}

test("Studio's frames in one shelf, the newer naming itself: the board shows and routes to Mini (T-1667)", async (t) => {
  const { store, saved } = clusterStore(t, { awake: false, kept: { peers: [studioKept, miniKept] } });
  await new Promise((resolve) => setTimeout(resolve, 0));
  writes(t, store);
  store.onShelf([...studioSelf(), ...studioNamesMini()], HEX("c"));
  const u1 = store.board.tickets.find((x) => x.id === "u1");
  assert.deepEqual([u1.holder_device, u1.holder_since_ms], [HEX("d"), 50]);
  assert.equal(saved.at(-1)?.[1]?.boards?.[HEX("c")]?.snapshot.tickets[0].holder_device, HEX("d"));
  assert.equal(store.routeOf("u1")?.key, HEX("9"));
});

test("Studio's own session never rides on, or is sealed to, Mini's holder; Mini's own is (T-1667)", async (t) => {
  const { store, mail } = clusterStore(t, { mailPrompts: true, awake: false, kept: { peers: [studioKept, miniKept] } });
  await new Promise((resolve) => setTimeout(resolve, 0));
  writes(t, store);
  const studioCard = card("u1", working("uuid-studio"), { ...takenOver(HEX("d"), 50), stopped: working("uuid-old", "exited"), workspace: { kind: "worktree" } });
  store.onShelf(shelfOf(80, [studioCard], { host_device: HEX("b") }), HEX("c"));
  assert.equal(store.routeOf("u1")?.key, HEX("9"), "routed to Mini");
  let u1 = store.board.tickets.find((x) => x.id === "u1");
  assert.deepEqual([u1.holder_device, u1.agent, u1.stopped, u1.workspace], [HEX("d"), undefined, undefined, undefined], "none of Studio's seat");
  assert.equal(store.mailsPrompt(u1), false);
  store.board.selected = "u1";
  store.sync();
  store.entry.draft = "carry on";
  store.submitPrompt();
  // A card that still shows Studio's session (a board kept before) is refused at the seal.
  store.sealPrompt(store.entry, { ...u1, agent: working("uuid-studio") });
  assert.equal(store.promptMail.of("ctl-a", "u1"), undefined, "no letter");
  assert.deepEqual(mail.filter((f) => f.kind === "deposit"), [], "nothing sealed");
  assert.equal(store.entry.draft, "carry on");
  assert.match(store.entry.delivery, /Not sent: Mini holds this ticket/);
  // Mini's own shelf names its session: sealed to Mini, with it.
  store.entry.delivery = "";
  store.onShelf(shelfOf(85, [card("u1", working("uuid-mini"), takenOver(HEX("d"), 50))], { host_device: HEX("d") }), HEX("9"));
  u1 = store.board.tickets.find((x) => x.id === "u1");
  assert.equal(u1.agent?.session, "uuid-mini");
  reviewInheritedMail(store, mail);
  store.submitPrompt();
  assert.equal(store.promptMail.of("ctl-a", "u1")?.host, HEX("9"));
  assert.equal(mail.at(-1).envelope.pin.board, HEX("9"));
  assert.equal(mail.at(-1).envelope.body.session, "uuid-mini");
});

test("a board on one computer mails its own session as before, holder named or not (T-1667)", (t) => {
  for (const extra of [{}, takenOver(HEX("a"), 50), takenOver(HEX("a").toUpperCase(), 50)]) {
    const { store, mail } = clusterStore(t, { mailPrompts: true, awake: false });
    store.crypto.shelf = (_pin, item) => item;
    store.onShelf(shelfOf(Date.now(), [card("u1", working("s1"), extra)], { host_device: HEX("a") }));
    const u1 = store.board.tickets.find((x) => x.id === "u1");
    assert.equal(store.mailsPrompt(u1), true);
    store.board.selected = "u1";
    store.sync();
    store.entry.draft = "carry on";
    store.submitPrompt();
    assert.equal(mail.at(-1)?.envelope.pin.board, "ctl-a", "sealed to the paired computer");
    assert.equal(mail.at(-1).envelope.body.session, "s1");
  }
  // A reporter of unknown device, or a card naming no holder, keeps its seat.
  const named = boardOf([card("u1", working("s1"), takenOver(HEX("d"), 50))]);
  assert.equal(ownSeats(named, undefined), named);
  assert.equal(ownSeats(named, HEX("d").toUpperCase()), named);
  assert.equal(ownSeats(named, HEX("a")).tickets[0].agent, undefined);
});

// ---- T-1667 round 1: the cold review's B1–B3 and the owners' order ----------------
test("B1: no memory overwrites an awake answer, however new its moment (T-1667)", () => {
  const c = new Cluster(() => ({ stop() {}, online: true }));
  c.open([{ key: "A", device: HEX("a") }, { key: "B", device: HEX("b") }], { stop() {}, online: true });
  const live = studioSelf()[0].board;
  c.took("B", live, 90);
  assert.equal(c.remembered("B", studioNamesMini(100)[0].board, 100), false, "a shelf the terminal's clock wrote ahead");
  assert.deepEqual([c.host("B").fresh, c.host("B").at, c.host("B").reply], [true, 90, live]);
  assert.equal(c.list().find((h) => h.key === "B").live, true, "still awake");
  // Once the answer is no longer awake, the newer memory is laid.
  c.lost("B");
  assert.equal(c.remembered("B", studioNamesMini(100)[0].board, 100), true);
  assert.equal(c.host("B").reply.tickets[0].holder_device, HEX("d"));
});

test("B2: a board on one computer, live, shows and keeps none of its own seat on a card another holds (T-1667)", (t) => {
  const { store } = clusterStore(t);
  const saveBoard = writes(t, store);
  const studioCard = card("u1", working("s1"), { ...takenOver(HEX("d"), 50), stopped: working("s0", "exited"), workspace: { kind: "worktree" } });
  store.onReply(boardOf([studioCard, card("u2", working("s2"), takenOver(HEX("a"), 50))], { host_device: HEX("a") }));
  const [u1, u2] = ["u1", "u2"].map((id) => store.board.tickets.find((x) => x.id === id));
  assert.deepEqual([u1.holder_device, u1.agent, u1.stopped, u1.workspace], [HEX("d"), undefined, undefined, undefined]);
  assert.equal(u2.agent.session, "s2", "its own held card keeps its seat");
  const written = saveBoard.mock.calls.at(-1).arguments[1].snapshot.tickets;
  assert.deepEqual(written.map((x) => x.agent?.session), [undefined, "s2"], "written so");
});

test("B3: peers read, an older shelf's newer holder, then the saved board: Mini is written once the read lands (T-1667)", async (t) => {
  const studioSnap = (() => {
    const b = new BoardState();
    b.update(studioSelf()[0].board);
    return b.snapshot();
  })();
  const kept = { peers: [studioKept, miniKept], boards: { [HEX("c")]: { snapshot: studioSnap, at: 90 } } };
  const { store, entry } = clusterStore(t, { awake: false, kept, open: false });
  t.mock.method(store, "detail", () => {});
  const saveBoard = writes(t, store);
  const read = Promise.withResolvers();
  store.storage.readBoard = () => read.promise;
  store.openBoard(entry);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(store.board?.receivedAt, 90, "the kept boards made the board");
  store.onShelf(studioNamesMini(), HEX("c"));
  assert.equal(store.board.tickets.find((x) => x.id === "u1").holder_device, HEX("d"));
  assert.equal(saveBoard.mock.callCount(), 0, "nothing written while the saved board is read");
  // The saved board as last written: Studio, no newer than the board shown.
  read.resolve({ snapshot: studioSnap, savedAt: 60 });
  await read.promise;
  await Promise.resolve();
  assert.deepEqual(keptHolder(saveBoard), [90, HEX("d"), 50], "Mini is written");
  // A forget lets an owed write go with the board.
  store.owedHolders = new Set([entry.pin.board]);
  store.forgetRemembered(entry.pin.board);
  assert.equal(store.owedHolders.has(entry.pin.board), false);
});

test("a peer board merged on restore is written with the owners read back (T-1667)", async (t) => {
  const studioSnap = (() => {
    const b = new BoardState();
    b.update(studioSelf()[0].board);
    return b.snapshot();
  })();
  const kept = { peers: [studioKept, miniKept], boards: { [HEX("c")]: { snapshot: studioSnap, at: 90 } }, owners: { u2: HEX("c") } };
  const { store, entry, saved } = clusterStore(t, { awake: false, kept, open: false });
  t.mock.method(store, "detail", () => {});
  writes(t, store);
  store.storage.readBoard = async () => undefined;
  const peersRead = Promise.withResolvers();
  const readPeers = store.storage.readPeers;
  store.storage.readPeers = async (id) => (await peersRead.promise, readPeers(id));
  // Studio has its own pairing, so its shelf can arrive before the roster read.
  entry.team = HEX("7");
  store.identity.boards.push({ pin: studioKept.pin, device: studioKept.device, team: entry.team });
  store.openBoard(entry);
  await new Promise((resolve) => setTimeout(resolve, 0));
  store.onShelf(shelfOf(70, [card("u1", null)], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio, miniPinned] }));
  store.onShelf(studioNamesMini(), HEX("c"));
  saved.length = 0;
  peersRead.resolve();
  await new Promise((resolve) => setTimeout(resolve, 0));
  const value = saved.at(-1)?.[1];
  assert.equal(value?.boards?.[HEX("c")]?.snapshot.tickets[0].holder_device, HEX("d"), "the merged peer board");
  assert.equal(value?.owners?.u2, HEX("c"), "with the owner read back");
});

test("with no holder named, the computer showing the session outweighs a stale kept owner (T-1634 FIX 2)", (t) => {
  const a = { key: "A", device: HEX("a"), live: false, at: 5, reply: { tickets: [card("u1", working("s1"))] } };
  const b = { key: "B", device: HEX("b"), live: false, at: 9, reply: { tickets: [card("u1", null)] } };
  assert.deepEqual(holdingOf("u1", [a, b], undefined, undefined, 0, "B"), { key: "A", device: HEX("a") }, "A shows it");
  // Named as running on B by A's list, shown by none: B, whatever was kept.
  const listed = { ...a, reply: { tickets: [card("u1", null)], peer_hosts: [{ device: HEX("b"), tickets: ["u1"] }] } };
  assert.deepEqual(holdingOf("u1", [listed, { ...b, key: "B" }], undefined, undefined, 0, "A"), { key: "B", device: HEX("b") });
  // No board says: the kept owner.
  assert.deepEqual(holdingOf("u1", [{ ...a, reply: { tickets: [] } }, b], undefined, undefined, 0, "B"), { key: "B", device: HEX("b") });
  // Through the cluster: the kept owner never routes past the computer showing the session.
  const c = new Cluster(() => ({ stop() {} }));
  c.open([{ key: "A", device: HEX("a") }, { key: "B", device: HEX("b") }], { stop() {} });
  c.remembered("A", a.reply, 5);
  c.remembered("B", b.reply, 9);
  c.owners.set("u1", "B");
  assert.equal(c.route("u1", card("u1", working("s1")))?.key, "A");
});

// T-1573 S4: a crown's setup proposal on the phone. The hand rows keep what
// marks it; the store reads each hand's sheet once at a time, from the
// ticket's own computer, again when its revision moves, and the open sheet
// closes when the reader leaves the ticket or the hand stops being up.
test("a setup hand keeps its mark and revision through the conversation's rows", () => {
  const hands = [{ id: "p1", ms: 10, reason: "QA lane", setup: true, revision: 2 }, { id: "h2", ms: 20, reason: "Name?" }];
  const source = handSource({ hands });
  assert.deepEqual(source.map((h) => [h.id, !!h.setup, h.revision || 0]), [["p1", true, 2], ["h2", false, 0]]);
  const rows = withHand([{ at: 1, ms: 5, kind: "reply", text: "Hi" }], hands).filter((r) => r.kind === "hand");
  assert.deepEqual(rows.map((r) => [r.id, r.setup, r.revision]), [["p1", true, 2], ["h2", false, 0]]);
});

// T-1866: the page's build is the relay's as it opened. A newer one read
// later is offered, and the page never loads it by itself (the person's
// decision): only the press in Settings does.
test("a newer build is offered and loads only when asked", (t) => {
  t.after(() => {
    delete globalThis.document;
    delete globalThis.matchMedia;
    delete globalThis.history;
  });
  globalThis.document = { hidden: false };
  globalThis.matchMedia = () => ({ matches: true });
  globalThis.history = { state: null, pushState() {}, replaceState() {}, back() {} };
  const store = new Store(null);
  t.mock.method(store, "emit", () => {});
  let reloads = 0;
  store.reload = () => reloads++;
  const stamp = (sha) => ({ core: { sha, version: "0.1.0-beta.28", dirty: false } });
  store.loadNewer();
  assert.equal(reloads, 0, "nothing newer, nothing to load");
  store.tookBuild(stamp("fbb3f7a5766d77b7b3b2b320d9bf207bf0eb3c2b"), true);
  assert.deepEqual(store.build, { sha: "fbb3f7a5766d77b7b3b2b320d9bf207bf0eb3c2b", version: "0.1.0-beta.28", dirty: false });
  store.tookBuild(stamp("fbb3f7a5766d77b7b3b2b320d9bf207bf0eb3c2b"));
  assert.equal(store.buildWaiting, undefined);
  store.tookBuild(stamp("2222222222222222222222222222222222222222"));
  assert.equal(store.buildWaiting?.sha, "2222222222222222222222222222222222222222");
  // Brought back and put away: the page stays on its build.
  t.mock.method(store, "foreground", () => {});
  const asks = t.mock.method(store, "readBuild", () => {});
  store.visibility();
  document.hidden = true;
  store.visibility();
  assert.equal(asks.mock.callCount(), 1, "asked again on return only");
  assert.equal(reloads, 0, "the page never loads a newer build by itself");
  store.loadNewer();
  assert.equal(reloads, 1, "the press in Settings loads it");
  // The relay back on the page's own build: nothing offered.
  store.tookBuild(stamp("fbb3f7a5766d77b7b3b2b320d9bf207bf0eb3c2b"));
  assert.equal(store.buildWaiting, undefined);
  // A stamp that names no commit changes nothing.
  store.tookBuild({ core: { sha: null } });
  store.tookBuild({ core: { sha: "<b>" } });
  assert.equal(store.build.sha, "fbb3f7a5766d77b7b3b2b320d9bf207bf0eb3c2b");
});

// T-1866, Carbon's blocker 4: only the opening's answer names the page's
// build, and a return's ask is never held behind one still out from before.
test("the build is the opening's or unknown, and a return asks afresh", async (t) => {
  t.after(() => {
    delete globalThis.document;
    delete globalThis.matchMedia;
    delete globalThis.history;
    delete globalThis.fetch;
  });
  globalThis.document = { hidden: false };
  globalThis.matchMedia = () => ({ matches: true });
  globalThis.history = { state: null, pushState() {}, replaceState() {}, back() {} };
  const OLD = "0dd0000000000000000000000000000000000001", NEW = "2e40000000000000000000000000000000000002";
  const asks = [];
  globalThis.fetch = (url, opts) => new Promise((done, fail) => {
    asks.push({ done: (sha) => done({ ok: true, json: async () => ({ core: { sha, version: "v", dirty: false } }) }), fail, signal: opts.signal });
    opts.signal.addEventListener("abort", () => fail(new Error("aborted")));
  });
  const store = new Store(null);
  t.mock.method(store, "emit", () => {});
  store.reload = () => assert.fail("never by itself");
  // (ii) The opening's ask fails; a release ships; the return's answer is
  // not this page's build.
  let boot = store.readBuild(true);
  asks[0].fail(new Error("offline"));
  await boot;
  let back = store.readBuild();
  asks[1].done(NEW);
  await back;
  assert.equal(store.build, undefined, "a failed opening leaves the build unknown");
  assert.equal(store.buildWaiting, undefined);
  // A kept page with no kept stamp: the opening's answer is the relay's,
  // not the kept copy's.
  const kept = new Store(null);
  t.mock.method(kept, "emit", () => {});
  kept.kept = true;
  boot = kept.readBuild(true);
  asks[2].done(NEW);
  await boot;
  assert.equal(kept.build, undefined);
  // (i) An ask still out from before the phone slept: the return asks
  // afresh, and the dead one's late answer is dropped.
  const fresh = new Store(null);
  t.mock.method(fresh, "emit", () => {});
  boot = fresh.readBuild(true);
  asks[3].done(OLD);
  await boot;
  const asleep = fresh.readBuild();
  back = fresh.readBuild();
  assert.equal(asks.length, 6, "the return asked again");
  assert.equal(asks[4].signal.aborted, true, "the stale ask is let go");
  asks[5].done(NEW);
  await Promise.all([asleep, back]);
  assert.equal(fresh.build.sha, OLD);
  assert.equal(fresh.buildWaiting?.sha, NEW);
});

// T-1866, the board's T-1643 rule: a long conversation opens on its tail
// page, and its closed hands whose calls are on earlier pages stood back to
// back as the page's head. A closed hand raised more than the match window
// before the first held row waits for its page; an open one heads the page,
// to be answered; a closed one inside the window, or the page's own, stays.
test("closed hands older than the held page wait for their page", () => {
  const tail = [
    { at: 900, ms: 100000, kind: "reply", text: "The batch is green." },
    { at: 910, ms: 160000, kind: "tool", text: "mcp__mesimon__raise_hand" },
    { at: 910, ms: 160000, kind: "reply", text: "Merge it?" },
  ];
  const hands = [
    { id: "old1", ms: 10000, reason: "Old one", closed_by: "answered", closed_ms: 11000 },
    { id: "old2", ms: 20000, reason: "Old two", closed_by: "agent", closed_ms: 21000 },
    { id: "near", ms: 96000, reason: "Just before", closed_by: "person", closed_ms: 97000 },
    { id: "up", ms: 30000, reason: "Still waiting" },
    { id: "own", ms: 160000, reason: "Merge it?", closed_by: "answered", closed_ms: 170000 },
  ];
  const drawn = withHand(tail, hands).filter((r) => r.kind === "hand").map((r) => r.id);
  assert.deepEqual(drawn, ["up", "near", "own"]);
  // Seen up on this page and lowered since: it stays where it stood.
  assert.deepEqual(withHand(tail, hands, new Set(["old2"])).filter((r) => r.kind === "hand").map((r) => r.id), ["old2", "up", "near", "own"]);
  // The earlier page lands with their calls: each joins at its own.
  const earlier = [
    { at: 100, ms: 10000, kind: "tool", text: "mcp__mesimon__raise_hand" },
    { at: 100, ms: 10000, kind: "reply", text: "Old one" },
    { at: 200, ms: 20000, kind: "tool", text: "mcp__mesimon__raise_hand" },
    { at: 200, ms: 20000, kind: "reply", text: "Old two" },
  ];
  const whole = withHand([...earlier, ...tail], hands);
  assert.deepEqual(whole.filter((r) => r.kind === "hand").map((r) => r.id), ["old1", "old2", "up", "near", "own"]);
  assert.equal(whole.findIndex((r) => r.id === "old2"), whole.findIndex((r) => r.id === "old1") + 2);
  // A conversation with no clock places them as before: last.
  const bare = tail.map(({ ms, ...r }) => r);
  assert.deepEqual(withHand(bare, hands.slice(0, 2)).filter((r) => r.kind === "hand" && r.id).map((r) => r.id), ["old1", "old2"]);
  // No rows held (reading, away, an error, an empty or thought-only page):
  // the closed ones wait too, and the open one shows.
  const none = [
    { id: "c1", ms: 1000, reason: "Old 1", closed_by: "answered", closed_ms: 2000 },
    { id: "c2", ms: 3000, reason: "Old 2", closed_by: "agent", closed_ms: 4000 },
    { id: "up", ms: 5000, reason: "Waiting" },
  ];
  assert.deepEqual(withHand([], none).map((r) => r.id), ["up"]);
  assert.deepEqual(withHand([], none, new Set(["c2"])).map((r) => r.id), ["c2", "up"]);
});

// T-1866, Carbon's blocker 1: the list drops a delivered or acknowledged hand
// (an answer that reached its conversation waits on no one), but an applied
// setup proposal kept open for Undo or Dismiss still waits on the person.
// Since T-1869 the list is the page's with no agent alone: every hand still
// waiting is drawn there, whoever asked.
test("the box keeps an applied proposal open for Undo, and drops other settled hands", () => {
  const ticket = {};
  const hand = (id, more) => ({ id, ms: 1000, reason: id, session: "s", earlier_conversation: true, ...more });
  const shown = boxHands([
    hand("01P", { setup: true, kind: "change", status: "delivered", waits: false, can_undo_proposal: true, undo_busy: false, can_dismiss_proposal: true }),
    hand("busy", { setup: true, status: "delivered", undo_busy: true }),
    hand("dismiss", { setup: true, status: "delivered", can_dismiss_proposal: true }),
    hand("told", { status: "delivered" }),
    hand("seen", { status: "acknowledged" }),
    hand("open", { status: "waiting", waits: true }),
    hand("closed", { status: "waiting", closed_by: "agent" }),
    { id: "mine", ms: 1, reason: "mine", session: "s", status: "waiting" },
    { id: "other", ms: 1, reason: "other", session: "s2", status: "waiting" },
  ], ticket).map((h) => h.id);
  assert.deepEqual(shown, ["01P", "busy", "dismiss", "open", "mine", "other"]);
});

// T-1869: with an agent, the conversation holds every hand, as the board's
// ticket page places a session's hands from every conversation by their
// time (`place_person_hands`). The crown ticket's shape after a /clear: an
// earlier conversation's applied proposals still open for Undo and its open
// decision head the page, its closed and answered hands stay off, the
// current conversation's applied proposal stands at its call, and another
// session's hand never takes this conversation's call.
test("the conversation places an earlier conversation's and another session's hands by time", () => {
  const ms = 10_000_000;
  const rows = [
    { at: 10, ms: ms + 1000, kind: "prompt", text: "Run the queue." },
    { at: 20, ms: ms + 5000, kind: "tool", text: "mcp__mesimon__raise_hand" },
    { at: 20, ms: ms + 5000, kind: "reply", text: "CROWN.md: review cuts" },
    { at: 30, ms: ms + 9000, kind: "reply", text: "Two ways to clear it." },
  ];
  const undo = { setup: true, status: "delivered", waits: false, can_undo_proposal: true, can_dismiss_proposal: true };
  const hand = (id, at, more) => ({ id, ms: at, reason: id, session: "crown", ...more });
  const hands = [
    hand("closed-earlier", ms - 900_000, { earlier_conversation: true, status: "delivered", closed_by: "answered", closed_ms: ms - 800_000 }),
    hand("told-earlier", ms - 850_000, { earlier_conversation: true, status: "delivered", waits: false }),
    hand("undo-earlier", ms - 700_000, { earlier_conversation: true, ...undo }),
    hand("decide-earlier", ms - 600_000, { earlier_conversation: true, kind: "decision", status: "open", waits: true }),
    hand("CROWN.md: review cuts", ms + 5000, undo),
    // Another session's, raised by the same second as the call: placed by
    // its time, never the call's.
    hand("other-session", ms + 5000, { session: "worker", status: "open", waits: true }),
  ];
  const own = (h) => !h.earlier_conversation && h.session === "crown";
  const out = withHand(rows, hands, undefined, own);
  const marks = out.map((r) => (r.kind === "hand" ? `hand:${r.id}${r.board ? "" : "@call"}` : r.text));
  assert.deepEqual(marks, [
    "hand:undo-earlier", "hand:decide-earlier",
    "Run the queue.",
    "mcp__mesimon__raise_hand", "hand:CROWN.md: review cuts@call",
    "hand:other-session",
    "Two ways to clear it.",
  ]);
  // Without `own`, the other session's hand would have taken the call.
  const loose = withHand(rows, hands.filter((h) => h.id !== "CROWN.md: review cuts"));
  assert.equal(loose.find((r) => r.id === "other-session")?.board, undefined, "the call pairs only with the conversation's own");
  // A visit's memory keeps the conversation's own hand once lowered, never an
  // earlier conversation's (answered here, then cleared: T-1858).
  const lowered = hand("lowered", ms - 60_000, { status: "open", closed_by: "person", closed_ms: ms - 30_000 });
  const kept = withHand(rows, [...hands, lowered], new Set(["told-earlier", "closed-earlier", "lowered"]), own);
  assert.deepEqual(kept.filter((r) => r.kind === "hand" && r.board).map((r) => r.id).slice(0, 3), ["undo-earlier", "decide-earlier", "lowered"]);
  assert.deepEqual([hands.map(handDone)], [[true, true, false, false, false, false]]);
  // An earlier conversation's closed hand dated inside the held page (a
  // clock across a /clear) still never shows (T-1858).
  const inside = hand("inside", ms + 2000, { earlier_conversation: true, status: "delivered", closed_by: "answered", closed_ms: ms + 3000 });
  assert(!withHand(rows, [inside], new Set(["inside"]), own).some((r) => r.id === "inside"));
});

// T-1869, no agent: the hands stand on their own, none waiting on no one.
test("with no agent the page lists every hand still waiting", () => {
  const shown = boxHands([
    { id: "earlier", ms: 1, session: "gone", earlier_conversation: true, status: "open", waits: true },
    { id: "undo", ms: 2, session: "gone", setup: true, status: "delivered", can_undo_proposal: true },
    { id: "answered", ms: 3, session: "gone", status: "delivered" },
    { id: "closed", ms: 4, session: "gone", closed_by: "person" },
  ]).map((h) => h.id);
  assert.deepEqual(shown, ["earlier", "undo"]);
});

// T-1866, Carbon's blocker 2b: the hands seen up on a visit to the ticket
// page follow the visit, not the conversation view: a Terminal tab between
// keeps them, the first page landing (a conversation id) keeps them, and
// leaving the page (Back, Detail closed) forgets them.
test("the hands seen up follow the visit to the ticket page", (t) => {
  const was = globalThis.matchMedia;
  globalThis.matchMedia = () => ({ matches: true });
  t.after(() => { globalThis.matchMedia = was; });
  const hands = [{ id: "h1", ms: 1000, reason: "A" }];
  const card = { id: "t1", key: "T-1", title: "T", agent: { session: "s", state: "idle", hands } };
  const store = Object.assign(Object.create(Store.prototype), {
    live: true, detailOpen: true, outputView: "chat", active: { pin: { board: "b" } },
    board: { current: card, mode: "agents" },
    entry: { key: "k", chat: undefined },
  });
  Object.defineProperty(store, "currentTicket", { get: () => card });
  store.visitHands();
  assert.deepEqual([...store.entry.handSeen], ["h1"]);
  // Lowered, on the Terminal tab, then back on Chat with the first page in.
  hands[0] = { ...hands[0], closed_by: "person", closed_ms: 2000 };
  store.outputView = "raw";
  store.visitHands();
  store.outputView = "chat";
  store.entry.chat = { conversation: "c1" };
  store.visitHands();
  assert.deepEqual([...store.entry.handSeen], ["h1"], "kept across a tab and the first page");
  // Back to the board while hands come and go, then the ticket again.
  store.detailOpen = false;
  store.visitHands();
  assert.equal(store.entry.handSeen, undefined, "leaving the page forgets them");
  hands.push({ id: "h2", ms: 3000, reason: "B" });
  store.visitHands();
  hands[1] = { ...hands[1], closed_by: "agent", closed_ms: 4000 };
  store.detailOpen = true;
  store.visitHands();
  assert.deepEqual([...store.entry.handSeen], [], "hands up while away from the page are not this visit's");
});

// T-1869, Carbon's control on `visitHands`: the visit's memory records a
// hand only while it waits on the person. One answered and never closed
// (delivered, no Undo) is drawn while it is on the page, but is not kept by
// having been drawn, or it would stand at the head of a later tail page.
test("the visit's memory keeps only hands still waiting", (t) => {
  const was = globalThis.matchMedia;
  globalThis.matchMedia = () => ({ matches: true });
  t.after(() => { globalThis.matchMedia = was; });
  const person_hands = [
    { id: "told", ms: 1000, reason: "Told", session: "s", status: "delivered", waits: false, revision: 2 },
    { id: "undo", ms: 1500, reason: "Undo", session: "s", setup: true, status: "delivered", waits: false, can_undo_proposal: true },
    { id: "up", ms: 2000, reason: "Up", session: "s", status: "open", waits: true },
  ];
  const card = { id: "t1", key: "T-1", title: "T", agent: { session: "s", state: "idle" }, person_hands };
  const store = Object.assign(Object.create(Store.prototype), {
    live: true, detailOpen: true, outputView: "chat", active: { pin: { board: "b" } },
    board: { current: card, mode: "agents" }, entry: { key: "k", chat: undefined }, handDrafts: new Map(),
  });
  Object.defineProperty(store, "currentTicket", { get: () => card });
  store.handDraft = () => undefined;
  store.visitHands();
  assert.deepEqual([...store.entry.handSeen].sort(), ["undo", "up"]);
  // So a tail page starting after it leaves it off.
  const rows = [{ at: 10, ms: 60_000, kind: "prompt", text: "Later" }];
  const own = (h) => h.session === "s";
  assert.deepEqual(withHand(rows, person_hands, store.entry.handSeen, own).filter((r) => r.kind === "hand").map((r) => r.id), ["undo", "up"]);
});

// T-1869, Carbon's blocker 1: an old hand heading a tail page is not where
// the page starts. The crown's acts dated before its first held row wait for
// their page, and an old act's words never take a later prompt.
test("crown acts wait for their page behind a hand that heads it", () => {
  const chat = {
    conversation: "c2",
    floor: 400,
    rows: [
      { at: 400, ms: 100_000, kind: "prompt", text: "rebase" },
      { at: 410, ms: 101_000, kind: "reply", text: "Rebased." },
    ],
    acts: [
      { ms: 20_000, text: "crown asked this ticket", words: wordsKey("rebase") },
      { ms: 30_000, text: "crown moved T-1 to REVIEW" },
      { ms: 40_000, text: "crown merged T-1" },
    ],
  };
  const hands = [{ id: "p1", ms: 10_000, reason: "Crown ask 1", session: "s", earlier_conversation: true, setup: true,
    status: "delivered", waits: false, can_undo_proposal: true }];
  const rows = withActs(chat, withHand(chat.rows, hands, undefined, (h) => !h.earlier_conversation && h.session === "s"));
  assert.deepEqual(rows.map((r) => (r.kind === "act" ? `act:${r.act.text}` : r.kind === "hand" ? `hand:${r.id}` : `${r.kind}:${r.text}${r.crown ? " (crown)" : ""}`)),
    ["hand:p1", "prompt:rebase", "reply:Rebased."]);
  // With the whole conversation held, the acts take their places.
  const whole = withActs({ ...chat, floor: undefined }, withHand(chat.rows, hands, undefined, () => false));
  assert.equal(whole.filter((r) => r.kind === "act").length, 2);
});

// T-1869, Carbon's blocker 3: every proposal drawn and still waiting is
// read, wherever it stands; an applied one (only Undo or Dismiss left) is
// never asked for, since the host refuses it.
test("the proposals read are those drawn and still waiting", () => {
  const ids = proposalsToRead([
    { id: "own", setup: true, waits: true },
    { id: "earlier", setup: true, waits: true, earlier_conversation: true },
    { id: "other", setup: true, waits: true, session: "s2" },
    { id: "applied", setup: true, waits: false, can_undo_proposal: true },
    { id: "closed", setup: true, waits: false, closed_by: "person" },
    { id: "legacy", setup: true },
    { id: "plain", waits: true },
  ]).map((h) => h.id);
  assert.deepEqual(ids, ["own", "earlier", "other", "legacy"]);
});

// T-1869, Carbon's blocker 2: with a host that lists the ticket's hands,
// each is on this page, so none needs you elsewhere and none rises as
// another session's; an older host's count still says how many more.
test("a ticket's listed hands are never elsewhere", (t) => {
  const was = globalThis.matchMedia;
  globalThis.matchMedia = () => ({ matches: true });
  t.after(() => { globalThis.matchMedia = was; });
  const here = { id: "t0", key: "T-1788", title: "crown", agent: { session: "s", state: "idle" },
    hand: { reason: "Crown ask 3: decision", more: 0 },
    person_hands: [{ id: "d3", ms: 15_000, reason: "Crown ask 3: decision", session: "s", earlier_conversation: true, status: "open", waits: true }] };
  const store = Object.assign(Object.create(Store.prototype), { live: true, board: { tickets: [here], current: here } });
  const on = (t) => Object.defineProperty(store, "currentTicket", { get: () => t, configurable: true });
  on(here);
  store.handDraft = () => undefined;
  assert.deepEqual(store.needsElsewhere, []);
  const none = { ...here, agent: null };
  on(none);
  store.board = { tickets: [none], current: none };
  assert.deepEqual(store.needsElsewhere, [], "nor with no agent, where they stand on their own");
  // An older host: the card counts two, the seat names one.
  const old = { id: "t0", agent: { session: "s", state: "idle", hands: [{ id: "h1", ms: 1, reason: "A" }] }, hand: { reason: "A", more: 1 } };
  on(old);
  store.board = { tickets: [old], current: old };
  assert.deepEqual(store.needsElsewhere, [{ here: true, count: 1 }]);
  // A rise of a listed hand on the ticket on screen is the page's own.
  const before = handCounts([{ ...here, person_hands: [] }]);
  assert.deepEqual(newHands(before, handCounts([here]), "t0"), []);
});

test("a proposal's sheet is read per hand, again on a new revision, and closes when left", (t) => {
  t.after(() => {
    delete globalThis.document;
    delete globalThis.matchMedia;
    delete globalThis.history;
  });
  globalThis.document = { hidden: false };
  globalThis.matchMedia = () => ({ matches: true });
  globalThis.history = { state: null, pushState() {}, replaceState() {}, back() {} };
  const store = new Store(null);
  store.active = { pin: { board: "b" }, title: "Work", selected: "t" };
  for (const method of ["emit", "sync", "persist", "loadTicketDetail", "preview", "foreground", "loadNotes"])
    t.mock.method(store, method, () => {});
  const sent = [];
  store.connection = {
    online: true,
    features: ["proposal"],
    has: () => false,
    request(body, context) {
      sent.push({ body, context });
      return sent.length;
    },
  };
  store.live = true;
  const ticketWith = (revision, closed) => ({ id: "t", key: "T-1", column: "TODO", title: "Crown", agent: { session: "s", hands: [
    { id: "p1", ms: 1, reason: "QA lane", setup: true, revision, ...(closed ? { closed_by: "agent", closed_ms: 2 } : {}) },
    { id: "p2", ms: 3, reason: "Tiers", setup: true, revision: 1 },
  ] } });
  store.board = new BoardState("t");
  store.board.update({ columns: ["TODO", "DONE"], tickets: [ticketWith(1), { id: "u", key: "T-2", column: "DONE", title: "Other" }] });
  const ticket = () => store.board.tickets.find((x) => x.id === "t");
  const reply = (i, revision) => sent[i].context({ result: "proposal", ticket: "t", hand: sent[i].body.hand, revision, sheet: { count: 2 } });

  store.loadProposal(ticket(), "p1");
  store.loadProposal(ticket(), "p1");
  store.loadProposal(ticket(), "p2");
  assert.deepEqual(sent.map((s) => s.body), [
    { op: "proposal", ticket: "t", hand: "p1" }, { op: "proposal", ticket: "t", hand: "p2" },
  ], "one read in flight per hand, and two hands at once");
  reply(0, 1);
  assert.equal(store.proposalOf("p1").sheet.count, 2);
  store.loadProposal(ticket(), "p1");
  assert.equal(sent.length, 2, "read at this revision already");
  store.board.update({ columns: ["TODO", "DONE"], tickets: [ticketWith(3), { id: "u", key: "T-2", column: "DONE", title: "Other" }] });
  store.loadProposal(ticket(), "p1");
  assert.equal(sent.length, 3, "a renewal reads afresh");
  reply(2, 3);

  store.openProposal(ticket(), "p1");
  assert.equal(sent.length, 4, "opening reads afresh whatever is held");
  assert.equal(store.proposalShown?.hand, "p1");
  store.select("u");
  assert.equal(store.proposalShown, undefined, "leaving the ticket closes it");
  assert.equal(store.proposalOpen, undefined);

  store.board.selected = "t";
  store.openProposal(ticket(), "p1");
  store.board.update({ columns: ["TODO", "DONE"], tickets: [ticketWith(3, true), { id: "u", key: "T-2", column: "DONE", title: "Other" }] });
  assert.equal(store.proposalShown, undefined, "a hand no longer up shows no sheet");

  store.forgetRemembered("b");
  assert.equal(store.proposalOf("p1"), undefined, "a forgotten board keeps no sheet");

  store.connection.features = [];
  const before = sent.length;
  store.loadProposal(ticket(), "p2", { force: true });
  assert.equal(sent.length, before, "an older host is not asked");
  assert.equal(store.canReadProposal(ticket()), false);
});

// Review of T-1646: a read in flight belongs to the computer it went to.
// That computer lost, the board left or the page forgotten, the read is
// dropped, its late answer fills nothing, and the next read goes out.
test("a proposal read is dropped with its computer, its board or the page, and its late answer ignored", (t) => {
  t.after(() => {
    delete globalThis.document;
    delete globalThis.matchMedia;
  });
  globalThis.document = { hidden: false };
  globalThis.matchMedia = () => ({ matches: true });
  const store = new Store(null);
  store.active = { pin: { board: "b" }, title: "Work", selected: "t" };
  for (const method of ["emit", "sync", "persist", "refresh", "tell"]) t.mock.method(store, method, () => {});
  const sent = [];
  const conn = (name) => ({
    name, online: true, features: ["proposal"], has: () => false,
    request(body, context) {
      sent.push({ name, body, context });
      return sent.length;
    },
  });
  const lead = conn("lead"), peer = conn("peer");
  const lost = [];
  store.connection = lead;
  store.base = { stop() {} };
  store.cluster = {
    size: 2, anyLive: true,
    hosts: new Map([["b", { key: "b", conn: lead }], ["peer", { key: "peer", conn: peer }]]),
    host(key) { return this.hosts.get(key); },
    lost(key) { lost.push(key); },
    merged: () => undefined,
    route: () => ({ conn: peer }),
    stop() {},
  };
  store.live = true;
  store.board = new BoardState("t");
  store.board.update({ columns: ["TODO"], tickets: [{ id: "t", key: "T-1", column: "TODO", title: "Crown",
    agent: { session: "s", hands: [{ id: "p1", ms: 1, reason: "QA lane", setup: true, revision: 1 }] } }] });
  const ticket = () => store.board.tickets[0];
  const answer = (i) => sent[i].context({ result: "proposal", ticket: "t", hand: "p1", revision: 1, sheet: { count: 2 } });

  store.loadProposal(ticket(), "p1");
  assert.deepEqual(sent.map((s) => s.name), ["peer"], "read where the ticket's session runs");
  assert.equal(store.proposalLoading.get("b:p1"), "peer");
  store.hostLost("b");
  assert.equal(store.proposalLoading.get("b:p1"), "peer", "another computer's loss keeps it");
  store.hostLost("peer");
  assert.equal(store.proposalLoading.size, 0, "its own computer's loss drops it");
  answer(0);
  assert.equal(store.proposalOf("p1"), undefined, "a dropped read's late answer fills nothing");
  store.loadProposal(ticket(), "p1");
  assert.equal(sent.length, 2, "and the next read goes out");

  // The board left: the answer is another board's.
  store.active = { pin: { board: "other" } };
  answer(1);
  assert.equal(store.proposalOf("p1", "b"), undefined);
  assert.equal(store.proposalOf("p1", "other"), undefined);
  store.active = { pin: { board: "b" }, title: "Work", selected: "t" };

  store.proposalLoading.clear();
  store.loadProposal(ticket(), "p1");
  answer(2);
  assert.equal(store.proposalOf("p1").sheet.count, 2);
  store.openProposal(ticket(), "p1");
  assert.ok(store.proposalOpen);
  // Forget also resets the identity and its storage.
  store.Browser = class { seed() { return "seed"; } free() {} };
  store.save = async () => {};
  store.storage = { dropBoards: async () => {} };
  t.mock.method(store, "showPairing", () => {});
  return store.forget().then(() => {
    assert.equal(store.proposals.size, 0, "forgetting the page keeps no sheet");
    assert.equal(store.proposalLoading.size, 0);
    assert.equal(store.proposalOpen, undefined);
  });
});

// T-1656: a reload of a paired browser opens on the board, never on the
// pairing page first; and how the link stands is the pill's word alone.
test("a page boots onto neither pairing nor the board, and a paired one goes straight to the board (T-1656)", async (t) => {
  const ctx = clusterStore(t, { open: false });
  assert.equal(ctx.store.screen, "boot", "before boot() knows, no pairing page");
  const seen = [];
  let screen = ctx.store.screen;
  Object.defineProperty(ctx.store, "screen", { configurable: true, get: () => screen, set: (v) => seen.push((screen = v)) });
  t.mock.method(ctx.store, "detail", () => {});
  ctx.store.openBoard(ctx.entry);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(ctx.store.screen, "shell");
  assert(!seen.includes("pair"), `never the pairing page: ${seen}`);
});

test("the link's own words are marked as the pill's, the page's other words are not (T-1656)", (t) => {
  const { store } = clusterStore(t);
  store.onState("reconnecting", "Reconnecting…");
  assert.equal(store.status, store.linkStatus, "a retry is the pill's to say");
  store.onState("connecting", "Connecting…");
  assert.equal(store.status, store.linkStatus);
  store.status = "Could not save the Sent list. It may be lost on reload.";
  assert.notEqual(store.status, store.linkStatus, "a failed save stays on the strip");
});

// T-1656 review (B2): every way out of boot lands on a screen.
test("a pairing link with no code boots as the page would without it (T-1656)", async (t) => {
  t.after(() => {
    delete globalThis.document;
    delete globalThis.matchMedia;
    delete globalThis.location;
    delete globalThis.history;
  });
  globalThis.document = { hidden: false, documentElement: { dataset: {} } };
  globalThis.matchMedia = () => ({ matches: false });
  globalThis.location = { hash: "#pair=", pathname: "/", search: "" };
  const replaced = [];
  globalThis.history = { state: null, replaceState: (_s, _t, url) => replaced.push(url) };
  const Browser = class { free() {} };
  const fresh = new Store(Browser);
  t.mock.method(fresh, "emit", () => {});
  await fresh.boot({}, { seed: "s", boards: [] });
  assert.equal(fresh.screen, "pair", "an unpaired browser reaches pairing, never stays on boot");
  assert.deepEqual(replaced, ["/"], "the empty link is taken off the address");
  const paired = new Store(Browser);
  t.mock.method(paired, "emit", () => {});
  const opened = [];
  t.mock.method(paired, "openBoard", (entry) => opened.push(entry.pin.board));
  const entry = { pin: { board: "b" }, title: "B" };
  await paired.boot({}, { seed: "s", boards: [entry], lastBoard: "b" });
  assert.deepEqual(opened, ["b"], "a paired browser opens its board");
});

test("back to the board from pairing on the kept copy: the line is the pill's again (T-1656)", (t) => {
  const { store, entry } = clusterStore(t, { open: false });
  t.mock.method(store, "detail", () => {});
  store.kept = true;
  store.status = store.linkStatus = "Opened without the relay: the board as this browser remembers it. It reconnects by itself.";
  store.returnBoard = entry;
  store.showPairing();
  store.status = "Code filled in. Pairing needs a connection: Connect when you’re back online.";
  store.returnToBoard();
  assert.equal(store.screen, "shell");
  assert.equal(store.status, store.linkStatus, "no pairing words left drawn under the board");
});

// ---- T-1670 (T-1612 R9-web): Astra round 7 H7 and H8 ---------------------------------
import { claimAt } from "./cluster.js";

const permutations = (list) => list.length <= 1 ? [list] :
  list.flatMap((x, i) => permutations([...list.slice(0, i), ...list.slice(i + 1)]).map((rest) => [x, ...rest]));

// H7: one reporter (Studio), three frames: at 90 holder A since 10, at 70
// holder B since 50, at 80 holder C since 50. B and C claim the same moment;
// C was observed later (80), so C holds it, whatever order the frames come in.
const [DA, DB, DC] = [HEX("1"), HEX("2"), HEX("3")];
const h7Frames = () => [
  { kind: "board", at: 90, board: boardOf([card("u1", working("s-a"), { ...takenOver(DA, 10), title: "ninety" })], { host_device: HEX("b") }) },
  { kind: "board", at: 70, board: boardOf([card("u1", working("s-b"), { ...takenOver(DB, 50), title: "seventy" })], { host_device: HEX("b") }) },
  { kind: "board", at: 80, board: boardOf([card("u1", working("s-c"), { ...takenOver(DC, 50), title: "eighty" })], { host_device: HEX("b") }) },
];
const holderView = (reply, at) => {
  const u1 = reply.tickets.find((x) => x.id === "u1");
  return [u1.holder_device, u1.holder_since_ms, claimAt(u1, at), u1.agent?.session, u1.title];
};
const H7_WON = [DC, 50, 80, "s-c", "ninety"];

test("H7: every arrival order of one computer's shelf frames gives C, observed at 80, on the newest board (T-1670)", () => {
  for (const order of permutations(h7Frames())) {
    const label = order.map((f) => f.at).join("/");
    const [board] = mergeShelves([{ host: "B", items: order }]);
    assert.equal(board.at, 90, label);
    assert.deepEqual(holderView(board.board, board.at), H7_WON, label);
    // Frame by frame as a shelf comes in: each arrival merges all so far.
    const seen = [];
    let last;
    for (const f of order) last = mergeShelves([{ host: "B", items: (seen.push(f), seen) }])[0];
    assert.deepEqual(holderView(last.board, last.at), H7_WON, `${label}, one frame at a time`);
  }
});

const h7Cluster = () => {
  const c = new Cluster(() => ({ stop() {} }));
  c.open([{ key: "A", device: HEX("a") }, { key: "B", device: HEX("b") }], { stop() {} });
  return c;
};
// What `persistPeers` keeps of a computer's board and `restorePeers` lays back.
const keptAndRead = (c, key) => {
  const h = c.host(key);
  const kept = new BoardState();
  kept.update(h.reply);
  const back = h7Cluster();
  back.remembered(key, JSON.parse(JSON.stringify(kept.snapshot())), h.at);
  return back;
};

test("H7: a computer's memories laid in any order, kept and read back between each, give C at 80 (T-1670)", () => {
  for (const order of permutations(h7Frames())) {
    const label = order.map((f) => f.at).join("/");
    const c = h7Cluster();
    for (const f of order) c.remembered("B", f.board, f.at);
    assert.deepEqual(holderView(c.host("B").reply, c.host("B").at), H7_WON, `${label} in memory`);
    let r = h7Cluster();
    for (const f of order) {
      r.remembered("B", f.board, f.at);
      r = keptAndRead(r, "B");
    }
    const [device, since, at, , title] = holderView(r.host("B").reply, r.host("B").at);
    assert.deepEqual([device, since, at, title], [DC, 50, 80, "ninety"], `${label} across reloads`);
    assert.equal(r.host("B").reply.tickets[0].agent?.session, "s-c", `${label}: the seat rides with its claim`);
  }
});

test("H7: the claim's moment is the frame's that observed it, never the newer board's (T-1670)", () => {
  const [a, b] = h7Frames();
  const merged = withNewerHolders(a.board, 90, b.board, 70);
  assert.equal(merged.tickets[0].holder_device, DB);
  assert.equal(merged.tickets[0].holder_at, 70, "B was seen at 70, on the board at 90");
  // A board kept and read back weighs it at 70 still.
  const kept = new BoardState();
  kept.update(merged, { cached: true, at: 90 });
  assert.equal(kept.snapshot().tickets[0].holder_at, 70);
  // A card with no moment of its own is as of its board.
  assert.equal(claimAt(card("u1", null, takenOver(DA, 10)), 42), 42);
});

test("H7: several computers' shelves, interleaved in every order, merge alike (T-1670)", () => {
  const studio = h7Frames().map((f) => ({ host: "B", f }));
  const mini = [
    { host: "D", f: { kind: "board", at: 85, board: boardOf([card("u1", null, takenOver(DB, 50))], { host_device: HEX("d") }) } },
    { host: "D", f: { kind: "board", at: 60, board: boardOf([card("u1", null, takenOver(DA, 60))], { host_device: HEX("d") }) } },
  ];
  let want;
  for (const order of permutations([...studio, ...mini])) {
    const shelves = new Map();
    for (const { host, f } of order) shelves.set(host, [...(shelves.get(host) || []), f]);
    const merged = mergeShelves([...shelves].map(([host, items]) => ({ host, items })));
    const view = merged.map((i) => [i.host, i.at, ...holderView(i.board, i.at)]);
    want ||= view;
    assert.deepEqual(view, want);
    // Laid into the cluster as the store lays them: one holder for the ticket.
    const c = new Cluster(() => ({ stop() {} }));
    c.open([{ key: "A", device: HEX("a") }, { key: "B", device: HEX("b") }, { key: "D", device: HEX("d") }], { stop() {} });
    for (const i of merged) c.remembered(i.host, i.board, i.at);
    assert.equal(holderOf("u1", c.list()), DA, "Mini's A since 60 is the latest claim");
  }
  assert.deepEqual(want.map((v) => v.slice(0, 3)), [["B", 90, DC], ["D", 85, DA]]);
});

const DE = HEX("e");
test("H7: at the same moment, the greater device, then one seat, then one board, in every order (T-1670)", () => {
  const frames = [
    // The board of the moment (its content orders last) names the lesser device.
    { kind: "board", at: 50, board: boardOf([card("u1", working("s-x"), { ...takenOver(DA, 20), title: "zz" })]) },
    { kind: "board", at: 50, board: boardOf([card("u1", working("s-y"), { ...takenOver(DE, 20), title: "y" })]) },
    { kind: "board", at: 50, board: boardOf([card("u1", working("s-z"), { ...takenOver(DE, 20), title: "z" })]) },
    { kind: "board", at: 50, board: boardOf([card("u1", working("s-w"), { ...takenOver(DE.toUpperCase(), 20), title: "w" })]) },
  ];
  let want;
  for (const order of permutations(frames)) {
    const [board] = mergeShelves([{ host: "B", items: order }]);
    const c = h7Cluster();
    for (const f of order) c.remembered("B", f.board, f.at);
    const view = [JSON.stringify(board.board), JSON.stringify(c.host("B").reply)];
    want ||= view;
    assert.deepEqual(view, want, order.map((f) => f.board.tickets[0].title).join(""));
    assert.equal(board.board.tickets[0].holder_device.toLowerCase(), DE);
    assert.equal(board.board.tickets[0].title, "zz", "the board of the moment");
    assert.deepEqual(holderView(c.host("B").reply, 50), holderView(board.board, 50), "the shelf and the memory agree");
  }
});

// H8: a page from before the upgrade kept the board whole: its card names
// Mini as the holder beside Studio's session. Both computers are pinned and
// neither has answered. Nothing is sealed to Mini's pin with Studio's session.
async function legacyReload(t, { kept = { peers: [studioKept, miniKept] }, session = "uuid-studio" } = {}) {
  const made = clusterStore(t, { mailPrompts: true, awake: false, kept, open: false });
  const { store, entry } = made;
  t.mock.method(store, "detail", () => {});
  const shown = new BoardState();
  shown.update(boardOf([card("u1", working(session), takenOver(HEX("d"), 50))], { team_board: HEX("7"), host_device: HEX("a") }));
  store.storage.readBoard = async () => ({ snapshot: shown.snapshot(), savedAt: Date.now() - 60000 });
  const sealed = [];
  const mail = store.crypto.mail;
  store.crypto.mail = (pin, body) => (sealed.push([JSON.parse(pin).board, JSON.parse(body).session]), mail(pin, body));
  store.openBoard(entry);
  await new Promise((resolve) => setTimeout(resolve, 5));
  assert.equal(store.cluster.size, 3, "MacBook, Studio and Mini");
  assert.ok(store.cluster.list().every((h) => !h.reply), "no computer has answered");
  assert.equal(store.routeOf("u1")?.key, HEX("9"), "the card names Mini");
  const u1 = store.board.tickets.find((x) => x.id === "u1");
  store.board.selected = "u1";
  store.sync();
  store.entry.draft = "carry on";
  return { ...made, sealed, u1 };
}

test("H8: a pre-upgrade whole board naming Mini beside Studio's session seals nothing (T-1670)", async (t) => {
  const { store, mail, sealed, u1 } = await legacyReload(t);
  assert.equal(store.mailsPrompt(u1), true, "the box offers to wait, as before");
  store.submitPrompt();
  assert.deepEqual(sealed, [], "never sealed: not Mini's pin with Studio's session, nor any");
  assert.equal(store.promptMail.of("ctl-a", "u1"), undefined);
  assert.ok(!mail.some((f) => f.kind === "deposit"));
  assert.match(store.entry.delivery, /not seen this ticket's agent on Mini/);
  assert.equal(store.entry.draft, "carry on", "the words stay in the box");
  // Through the away sheet too.
  store.awayAsk = { ticket: "u1" };
  store.confirmAway();
  assert.deepEqual(sealed, []);
});

test("H8: Mini's own word, a shelf or an answer now asleep, seals Mini's session; Studio's never (T-1670)", async (t) => {
  for (const word of ["shelf", "answer"]) {
    const { store, sealed, saved } = await legacyReload(t, { session: "uuid-mini" });
    store.crypto.shelf = (_pin, item) => item;
    if (word === "shelf") store.onShelf(shelfOf(Date.now(), [card("u1", working("uuid-mini"), takenOver(HEX("d"), 50))], { host_device: HEX("d") }), HEX("9"));
    else {
      store.cluster.took(HEX("9"), boardOf([card("u1", working("uuid-mini"), takenOver(HEX("d"), 50))], { host_device: HEX("d") }));
      store.cluster.lost(HEX("9"));
    }
    store.submitPrompt();
    assert.deepEqual(sealed, [[HEX("9"), "uuid-mini"]], word);
    // Kept for a reload.
    store.persistPeers();
    assert.deepEqual(saved.at(-1)[1].seats, { "uuid-mini": HEX("9") }, word);
  }
});

test("H8: an upgraded page's kept word seals after a reload, and only to where it saw the session (T-1670)", async (t) => {
  {
    const { store, sealed } = await legacyReload(t, { kept: { peers: [studioKept, miniKept], seats: { "uuid-mini": HEX("9") } }, session: "uuid-mini" });
    store.submitPrompt();
    assert.deepEqual(sealed, [[HEX("9"), "uuid-mini"]]);
  }
  {
    // Studio's session kept as Studio's: the card's Mini is no word for it.
    const { store, sealed } = await legacyReload(t, { kept: { peers: [studioKept, miniKept], seats: { "uuid-studio": HEX("c") } } });
    store.submitPrompt();
    assert.deepEqual(sealed, []);
    assert.match(store.entry.delivery, /Not sent/);
  }
  {
    // A kept word for a computer no longer pinned is none.
    const { store, sealed } = await legacyReload(t, { kept: { peers: [studioKept, miniKept], seats: { "uuid-studio": HEX("9"), x: "gone" } } });
    assert.equal(store.cluster.seats.has("x"), false);
    // Studio's own board now shows it: never Mini's, whatever was kept.
    store.cluster.remembered(HEX("c"), boardOf([card("u1", working("uuid-studio"))], { host_device: HEX("b") }), 1);
    store.submitPrompt();
    assert.deepEqual(sealed, []);
  }
});

test("H8: a prompt moved off an asleep computer goes live only to the computer seen running its session (T-1670)", (t) => {
  const { store, b, said } = seat(t, { mailPrompts: true });
  const moved = (ticket, session) => {
    const item = store.promptMail.add("ctl-a", { ticket, key: `T-${ticket}`, session, provider: "claude", text: "hi" }, { id: `env-${ticket}` });
    store.rerouting = new Map([[item.id, { kind: "prompt", item, to: HEX("c") }]]);
    store.onRerouted({ id: item.id, removed: true });
  };
  // MacBook's s1 shows on the card but runs on MacBook: Studio never takes it.
  const before = b.sent.length;
  moved("u1", "s1");
  assert.equal(b.sent.length, before, "nothing sent live to Studio");
  assert.match(store.sessions.get("ctl-a", store.board.tickets.find((x) => x.id === "u1"), "s1").failed[0].why, /could not move/);
  // Studio's own s2 goes to Studio.
  moved("u2", "s2");
  assert.deepEqual([b.sent.at(-1).op, b.sent.at(-1).session, b.sent.at(-1).queued], ["prompt", "s2", true]);
});

// ---- T-1670 cold review B1: a board that may span computers while one is known ----------
// MacBook (`ctl-a`) paired on a team board; Studio is kept in its peers. A
// page from before the upgrade kept the board whole: its card names MacBook,
// or no holder, beside Studio's session.
async function teamReload(t, { kept = { peers: [studioKept] }, holder = HEX("a"), session = "uuid-studio", team = HEX("7"), peersLate = false } = {}) {
  const made = clusterStore(t, { mailPrompts: true, awake: false, kept, open: false });
  const { store, entry } = made;
  Object.assign(entry, { device: HEX("a"), ...(team && { team }) });
  t.mock.method(store, "detail", () => {});
  const shown = new BoardState();
  shown.update(boardOf([card("u1", working(session), holder ? takenOver(holder, 50) : {})], { ...(team && { team_board: team }), host_device: HEX("a") }));
  store.storage.readBoard = async () => ({ snapshot: shown.snapshot(), savedAt: Date.now() - 60000 });
  const peers = Promise.withResolvers();
  if (peersLate) store.storage.readPeers = () => peers.promise;
  const sealed = [];
  const mail = store.crypto.mail;
  store.crypto.mail = (pin, body) => (sealed.push([JSON.parse(pin).board, JSON.parse(body).session]), mail(pin, body));
  store.openBoard(entry);
  await new Promise((resolve) => setTimeout(resolve, 5));
  assert.equal(store.cluster.size, 1, "one computer known");
  assert.equal(store.board?.tickets.find((x) => x.id === "u1")?.agent?.session, session, "the saved board is read");
  store.board.selected = "u1";
  store.sync();
  store.entry.draft = "carry on";
  return { ...made, sealed, peers };
}
// Past a connection being remade, where a Send waits for it (T-2087): the
// relay answered and the terminal did not, more than once.
const knownAway = (store) => {
  store.down = true;
  Object.assign(store.base, { sure: true, relayReached: true });
};
const sendIt = (store) => {
  store.entry.draft ||= "carry on";
  store.submitPrompt();
};

for (const holder of [HEX("a"), null]) for (const team of [HEX("7"), null]) {
  test(`B1 repro 1: the saved board read before the kept computers, ${holder ? "MacBook named" : "no holder"}, ${team ? "team" : "no team"} board, seals nothing (T-1670)`, async (t) => {
    const { store, sealed, peers, saved } = await teamReload(t, { holder, team, peersLate: true,
      kept: { peers: [studioKept], seats: { "uuid-studio": HEX("c") } } });
    assert.equal(store.peersRead.has("ctl-a"), false, "the kept computers are still being read");
    assert.equal(store.routeOf("u1")?.unreachable, undefined, "nothing says MacBook is out of reach");
    sendIt(store);
    assert.deepEqual(sealed, [], "never Studio's session under MacBook's pin");
    assert.match(store.entry.delivery, /not seen this ticket's agent/);
    assert.deepEqual(saved, []);
    peers.resolve({ peers: [studioKept], seats: { "uuid-studio": HEX("c") } });
    await peers.promise;
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.equal(store.cluster.size, 2);
    sendIt(store);
    assert.ok(!sealed.some(([pin, s]) => pin === "ctl-a" && s === "uuid-studio"), "kept as Studio's: never MacBook's");
  });
}

for (const degraded of ["no peers kept", "Studio removed"]) for (const holder of [HEX("a"), null]) {
  test(`B1 repro 2: a team board down to one computer (${degraded}), ${holder ? "MacBook named" : "no holder"}, seals nothing on the card's word (T-1670)`, async (t) => {
    const kept = degraded === "no peers kept" ? {} : { peers: [studioKept], revoked: [HEX("c")], seats: { "uuid-studio": HEX("c") } };
    const { store, sealed } = await teamReload(t, { holder, kept });
    assert.equal(store.peersRead.has("ctl-a"), true);
    sendIt(store);
    assert.deepEqual(sealed, []);
    assert.match(store.entry.delivery, /not seen this ticket's agent/);
  });
}

test("B1: a team board's answer while its kept computers are read writes nothing over them (T-1670)", async (t) => {
  const { store, saved, peers, base } = await teamReload(t, { peersLate: true, session: "uuid-mac" });
  base.online = true;
  store.onReply(boardOf([card("u1", working("uuid-mac"), takenOver(HEX("a"), 50))], { team_board: HEX("7"), host_device: HEX("a") }));
  assert.deepEqual(saved, [], "nothing written before the read");
  peers.resolve({ seats: { "uuid-old": "ctl-a" } });
  await peers.promise;
  await new Promise((resolve) => setTimeout(resolve, 0));
  store.onReply(boardOf([card("u1", working("uuid-mac"), takenOver(HEX("a"), 50)), card("u2", working("uuid-new"))], { team_board: HEX("7"), host_device: HEX("a") }));
  assert.deepEqual(saved.at(-1)?.[1]?.seats, { "uuid-mac": "ctl-a", "uuid-new": "ctl-a" }, "written once read");
});

test("B1: an upgraded team board on one computer keeps where its session was seen and seals after a reload (T-1670)", async (t) => {
  for (const word of ["shelf", "answer"]) {
    const { store, sealed, saved, base } = await teamReload(t, { kept: {}, session: "uuid-mac" });
    store.crypto.shelf = (_pin, item) => item;
    const own = boardOf([card("u1", working("uuid-mac"), takenOver(HEX("a"), 50))], { team_board: HEX("7"), host_device: HEX("a") });
    if (word === "shelf") store.onShelf([{ kind: "board", at: Date.now(), board: own }]);
    else {
      base.online = true;
      store.onReply(own);
      base.online = false;
      store.onBaseLost();
      knownAway(store);
    }
    assert.equal(store.cluster.size, 1, word);
    sendIt(store);
    assert.deepEqual(sealed, [["ctl-a", "uuid-mac"]], word);
    const keptNow = saved.at(-1)?.[1];
    assert.deepEqual(keptNow?.seats, { "uuid-mac": "ctl-a" }, `${word}: kept for a reload`);
    // The reload: no computer answers, the kept word seals.
    const again = await teamReload(t, { kept: keptNow, session: "uuid-mac" });
    sendIt(again.store);
    assert.deepEqual(again.sealed, [["ctl-a", "uuid-mac"]], `${word}: after the reload`);
  }
});

test("B1: a board known to be on one computer alone seals its saved session as before (T-1670)", async (t) => {
  const { store, sealed } = await teamReload(t, { kept: {}, team: null, holder: null, session: "s1" });
  assert.equal(store.maySpan(), false);
  sendIt(store);
  assert.deepEqual(sealed, [["ctl-a", "s1"]]);
});

// ---- T-1673 H7: a frame between two that leaves the ticket out ----------
// Studio's memories of its bounded board: at 70 u1 is held by Mini (`B`)
// since 50, at 80 u1 is left out, at 90 u1 is held by Studio (`A`) since 10.
// Every order, folded one memory at a time and kept between each, lands on
// Mini as of 70 on the newest board's card.
import { ledgerOf as ledgerOf7 } from "./cluster.js";
const B7 = HEX("d");
const A7 = HEX("b");
const frame7 = (at, holder) => ({ kind: "board", at, board: boardOf([
  ...(holder ? [card("u1", null, { ...takenOver(...holder), title: `u1@${at}` })] : []),
  card("u2", null, { title: `u2@${at}` }),
], { host_device: HEX("b") }) });
const orders7 = (xs) => (xs.length <= 1 ? [xs] : xs.flatMap((x, i) => orders7([...xs.slice(0, i), ...xs.slice(i + 1)]).map((r) => [x, ...r])));
const keptAs7 = (reply) => {
  const b = new BoardState();
  b.update(reply);
  return b.snapshot();
};
const u1Of7 = (reply) => reply?.tickets?.find((x) => x.id === "u1");
const heldAs7 = (t) => t && [t.holder_device, t.holder_since_ms, t.holder_at, t.title];
const name7 = (order) => order.map((f) => f.at + (u1Of7(f.board) ? "" : "-")).join(">");

// The ways a memory reaches what the page holds of one computer's board.
const folds7 = {
  shelf: (frames, keep) => frames.reduce((held, f) => {
    const [board] = mergeShelves([{ host: "B", items: held ? [held, f] : [f] }]);
    return keep ? { ...board, board: keptAs7(board.board) } : board;
  }, undefined)?.board,
  cluster: (frames, keep) => {
    const make = () => {
      const c = new Cluster(() => ({ stop() {} }));
      c.open([{ key: "A", device: HEX("a") }, { key: "B", device: HEX("b") }], { stop() {} });
      return c;
    };
    let c = make();
    let kept;
    for (const f of frames) {
      if (keep) {
        c = make();
        if (kept) c.remembered("B", kept.snapshot, kept.at);
      }
      c.remembered("B", f.board, f.at);
      kept = { snapshot: keptAs7(c.host("B").reply), at: c.host("B").at };
    }
    return c.host("B").reply;
  },
  // The paired computer's own board on one computer (the store's
  // `takeShelved`): a newer memory is laid, an older one lends its holders;
  // kept is read back as a saved board is.
  board: (frames, keep) => {
    let b = new BoardState();
    for (const f of frames) {
      if (b.receivedAt !== undefined && f.at <= b.receivedAt) b.keepNewerHolders(f.board.tickets, f.at, ledgerOf7(f.board));
      else b.update(f.board, { cached: true, at: f.at, shelved: true });
      if (keep) {
        const at = b.receivedAt;
        const snapshot = b.snapshot();
        b = new BoardState();
        b.update(snapshot, { cached: true, at });
      }
    }
    return { tickets: b.tickets };
  },
};

for (const [way, fold] of Object.entries(folds7)) for (const keep of [false, true]) {
  test(`H7: ${way}${keep ? ", kept between each" : ""}: a memory that leaves the ticket out never drops the winning holder, in all six orders (T-1673)`, () => {
    for (const order of orders7([frame7(70, [B7, 50]), frame7(80), frame7(90, [A7, 10])]))
      assert.deepEqual(heldAs7(u1Of7(fold(order, keep))), [B7, 50, 70, "u1@90"], name7(order));
  });
  test(`H7: ${way}${keep ? ", kept between each" : ""}: the newest board leaving the ticket out shows it not; a later one naming it again keeps the winner (T-1673)`, () => {
    for (const order of orders7([frame7(70, [B7, 50]), frame7(90)])) {
      const board = fold(order, keep);
      assert.equal(u1Of7(board), undefined, `${name7(order)}: the newest board's tickets`);
      assert.deepEqual(board.tickets.map((x) => x.title), ["u2@90"], name7(order));
    }
    for (const order of orders7([frame7(70, [B7, 50]), frame7(90), frame7(100, [A7, 10])]))
      assert.deepEqual(heldAs7(u1Of7(fold(order, keep))), [B7, 50, 70, "u1@100"], name7(order));
  });
}

test("H7: one shelf of all three frames and the one-at-a-time folds agree; a later holder still wins (T-1673)", () => {
  for (const order of orders7([frame7(70, [B7, 50]), frame7(80), frame7(90, [A7, 10])])) {
    const [board] = mergeShelves([{ host: "B", items: order }]);
    assert.deepEqual(heldAs7(u1Of7(board.board)), [B7, 50, 70, "u1@90"], name7(order));
  }
  // Studio since 60 at 90 is the later holder: it stays its own.
  for (const order of orders7([frame7(70, [B7, 50]), frame7(80), frame7(90, [A7, 60])]))
    for (const fold of Object.values(folds7))
      assert.deepEqual(heldAs7(u1Of7(fold(order, true))).slice(0, 2), [A7, 60], name7(order));
});

test("H7: the board on screen keeps a claim a computer's memory holds for a ticket it left out (T-1673)", () => {
  const c = new Cluster(() => ({ stop() {} }));
  c.open([{ key: "A", device: HEX("a") }, { key: "B", device: HEX("b") }], { stop() {} });
  // MacBook's board shows u1 held by Studio since 10; Studio's newest memory
  // left u1 out, an older one named Mini since 50.
  c.remembered("A", boardOf([card("u1", null, takenOver(A7, 10))], { host_device: HEX("a") }), 95);
  c.remembered("B", frame7(70, [B7, 50]).board, 70);
  c.remembered("B", frame7(90).board, 90);
  const merged = c.merged().reply;
  assert.deepEqual(heldAs7(u1Of7(merged)).slice(0, 3), [B7, 50, 70]);
  assert.deepEqual(Object.keys(ledgerOf7(merged)), [], "shown, so no longer in the ledger");
  // No computer shows u1: the board does not, and its ledger carries Mini.
  c.remembered("A", boardOf([], { host_device: HEX("a") }), 99);
  const gone = c.merged().reply;
  assert.equal(u1Of7(gone), undefined);
  assert.deepEqual(heldAs7({ ...ledgerOf7(gone).u1, title: "u1" }), [B7, 50, 70, "u1"]);
  assert.equal(c.owners.has("u1"), false, "Mini is reached on no computer here: no owner");
});

for (const order of orders7([frame7(70, [B7, 50]), frame7(80), frame7(90, [A7, 10])])) {
  test(`H7: Studio's memories ${name7(order)}, written and read back between each, keep Mini on Studio's board and the board shown (T-1673)`, async (t) => {
    let kept = { peers: [studioKept] };
    const reload = async () => {
      const made = clusterStore(t, { awake: false, kept });
      await settled();
      return made;
    };
    for (const f of order) {
      const { store, saved } = await reload();
      assert.equal(store.cluster.size, 2, "Studio is reached from what was kept");
      store.cluster.remembered(HEX("c"), f.board, f.at);
      store.persistPeers();
      kept = saved.at(-1)[1];
    }
    const { store } = await reload();
    assert.deepEqual(heldAs7(u1Of7(store.cluster.host(HEX("c")).reply)), [B7, 50, 70, "u1@90"]);
    assert.deepEqual(heldAs7(u1Of7(store.board)), [B7, 50, 70, "u1@90"], "the board shown names Mini");
  });
}

// ---- T-1673 H8: a kept-computers read that fails ---------------------------
// A board with no team marker, its saved card naming MacBook or no holder
// beside Studio's session, and the read of what was kept of its computers
// rejects: the board's computers stay unknown.
for (const holder of [HEX("a"), null]) {
  test(`H8: a failed read of the kept computers keeps the board unknown, ${holder ? "MacBook named" : "no holder"}: nothing sealed, nothing written over it (T-1673)`, async (t) => {
    const { store, sealed, peers, saved, base } = await teamReload(t, { holder, team: null, peersLate: true });
    peers.reject(new Error("aborted"));
    await peers.promise.catch(() => {});
    await settled();
    assert.equal(store.peersRead.has("ctl-a"), false);
    assert.equal(store.peersKnown(), false);
    assert.equal(store.maySpan(), true);
    sendIt(store);
    assert.deepEqual(sealed, [], "never Studio's session under MacBook's pin");
    assert.match(store.entry.delivery, /not seen this ticket's agent/);
    store.persistPeers();
    assert.deepEqual(saved, [], "nothing written over the unread record");
    // MacBook's own answer shows the session: its word, while the record
    // stays unread (read again on the answer, failing again).
    let reads = 0;
    store.storage.readPeers = async () => (reads++, Promise.reject(new Error("aborted")));
    base.online = true;
    store.onReply(boardOf([card("u1", working("uuid-studio"), holder ? takenOver(holder, 50) : {})], { host_device: HEX("a") }));
    base.online = false;
    store.onBaseLost();
    knownAway(store);
    await settled();
    assert.equal(reads, 1, "read again on the answer");
    assert.equal(store.peersKnown(), false, "still unread");
    assert.deepEqual(saved, [], "still nothing written");
    store.entry.draft = "carry on";
    sendIt(store);
    assert.deepEqual(sealed, [["ctl-a", "uuid-studio"]], "sealed where its computer showed it");
  });
}

test("H8: a failed read read again on a board that is on one computer alone seals as before, and the write held is made (T-1673)", async (t) => {
  const { store, sealed, peers, saved, entry } = await teamReload(t, { team: null, holder: null, session: "s1", peersLate: true });
  peers.reject(new Error("aborted"));
  await peers.promise.catch(() => {});
  await settled();
  assert.equal(store.maySpan(), true);
  sendIt(store);
  assert.deepEqual(sealed, []);
  store.persistPeers();
  assert.deepEqual(saved, []);
  // The next open reads it again, and this time it is read: no computers kept.
  store.storage.readPeers = async () => ({});
  store.openCluster(entry);
  await settled();
  assert.equal(store.peersKnown(), true);
  assert.equal(store.maySpan(), false);
  assert.equal(saved.length, 1, "the held write, once the record was read");
  store.entry.draft = "carry on";
  sendIt(store);
  assert.deepEqual(sealed, [["ctl-a", "s1"]]);
});

test("H7: an awake answer between memories keeps what was kept of the tickets it leaves out; the same memory again changes nothing (T-1673)", () => {
  const c = new Cluster(() => ({ stop() {}, online: true }));
  c.open([{ key: "A", device: HEX("a") }, { key: "B", device: HEX("b") }], { stop() {}, online: true });
  assert.equal(c.remembered("B", frame7(70, [B7, 50]).board, 70), true);
  // Studio awake at 90, its bounded board leaving u1 out, then asleep.
  c.took("B", frame7(90).board, 90);
  assert.equal(u1Of7(c.host("B").reply), undefined);
  c.lost("B");
  assert.equal(c.remembered("B", frame7(100, [A7, 10]).board, 100), true);
  assert.deepEqual(heldAs7(u1Of7(c.host("B").reply)), [B7, 50, 70, "u1@100"]);
  // A memory already folded in, met again, is nothing new.
  const d = new Cluster(() => ({ stop() {} }));
  d.open([{ key: "A", device: HEX("a") }, { key: "B", device: HEX("b") }], { stop() {} });
  d.remembered("B", frame7(70, [B7, 50]).board, 70);
  d.remembered("B", frame7(90).board, 90);
  assert.equal(d.remembered("B", frame7(90).board, 90), false, "the same board at the same moment");
  assert.equal(d.remembered("B", frame7(70, [B7, 50]).board, 70), false, "an older memory already weighed");
});

// ---- T-1673 round 2 (cold review B1-B3) -----------------------------------
test("B1: a claim only a computer's ledger keeps names the owner and the route as it names the card, both computers awake (T-1673)", () => {
  for (const holder of [HEX("d"), HEX("b")]) {
    const c = new Cluster(() => ({ stop() {}, online: true }));
    c.open([{ key: "A", device: HEX("a") }, { key: "B", device: HEX("b") }], { stop() {}, online: true });
    // Studio's memory at 70 names the holder since 50; awake at 90 it leaves
    // u1 out. MacBook, awake at 95, still shows itself since 10.
    c.remembered("B", boardOf([card("u1", null, takenOver(holder, 50)), card("u2", null)], { host_device: HEX("b") }), 70);
    c.took("B", boardOf([card("u2", null)], { host_device: HEX("b") }), 90);
    c.took("A", boardOf([card("u1", working("s1"), takenOver(HEX("a"), 10)), card("u2", null)], { host_device: HEX("a") }), 95);
    assert.equal(holderOf("u1", c.list()), holder.toLowerCase());
    const merged = c.merged();
    const u1 = merged.reply.tickets.find((x) => x.id === "u1");
    assert.equal(u1.holder_device, holder, "the card");
    const route = c.route("u1", u1, () => "Mini", 95);
    if (holder === HEX("d")) {
      assert.equal(ownerOf("u1", c.list()), undefined);
      assert.equal(c.owners.has("u1"), false, "no owner among these computers");
      assert.deepEqual([route?.unreachable, route?.device], [true, HEX("d")], "never MacBook");
    } else {
      assert.equal(ownerOf("u1", c.list()), "B");
      assert.equal(c.owners.get("u1"), "B");
      assert.equal(route?.key, "B", "Studio, never MacBook");
    }
  }
});

test("B1: the board shown takes no words for a ticket an asleep computer's ledger holds, whatever the awake one shows (T-1673)", (t) => {
  const { store } = clusterStore(t);
  const own = () => boardOf([card("u1", working("s1"), takenOver(HEX("a"), 10))], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] });
  store.onReply(own());
  assert.equal(store.cluster.size, 2);
  // Studio, asleep: its memory at 70 held u1 since 50, its board at 90 left it out.
  store.cluster.remembered(HEX("c"), boardOf([card("u1", working("s2"), takenOver(HEX("b"), 50))], { host_device: HEX("b") }), 70);
  store.cluster.remembered(HEX("c"), boardOf([], { host_device: HEX("b") }), 90);
  store.onReply(own());
  const u1 = store.board.tickets.find((x) => x.id === "u1");
  assert.equal(u1.holder_device, HEX("b"));
  assert.equal(store.cluster.owners.get("u1"), HEX("c"));
  assert.deepEqual([store.routeOf("u1")?.key, store.routeOf("u1")?.asleep], [HEX("c"), true]);
  assert.equal(u1.agent?.promptable, false, "Studio is asleep: no live words");
});

for (const via of ["answer", "shelf"]) {
  test(`B2: a failed read of the kept computers is read again on a one-computer board's ${via}, and recovers (T-1673)`, async (t) => {
    const { store, peers, saved, base, sealed } = await teamReload(t, { team: null, holder: null, session: "s1", peersLate: true });
    peers.reject(new Error("aborted"));
    await peers.promise.catch(() => {});
    await settled();
    assert.equal(store.peersKnown(), false);
    store.persistPeers();
    assert.deepEqual(saved, []);
    let reads = 0;
    store.storage.readPeers = async () => (reads++, {});
    const own = boardOf([card("u1", working("s1"))], { host_device: HEX("a") });
    if (via === "answer") {
      base.online = true;
      store.onReply(own);
      base.online = false;
      store.onBaseLost();
      knownAway(store);
    } else {
      store.crypto.shelf = (_pin, item) => item;
      store.onShelf([{ kind: "board", at: Date.now(), board: own }]);
    }
    await settled();
    assert.equal(reads, 1, "read again");
    assert.equal(store.peersKnown(), true);
    assert.equal(store.maySpan(), false);
    assert.equal(store.peersOwed?.has("ctl-a") || false, false, "the held write made");
    assert.equal(saved.length, 1);
    store.entry.draft = "carry on";
    sendIt(store);
    assert.deepEqual(sealed, [["ctl-a", "s1"]]);
  });
}

test("B3: a board opened again whose read fails is unknown again: nothing written over what was kept, and a later read recovers it (T-1673)", async (t) => {
  const kept = { peers: [studioKept], boards: { [HEX("c")]: { snapshot: keptAs7(frame7(70, [B7, 50]).board), at: 70 } }, owners: { u1: HEX("c") } };
  const { store, entry, saved } = clusterStore(t, { awake: false, kept, open: false });
  t.mock.method(store, "detail", () => {});
  store.storage.readBoard = async () => undefined;
  const other = { pin: { board: "ctl-z", relay: "wss://relay" }, title: "Other" };
  store.identity.boards.push(other);
  store.storage.readPeers = async (id) => (id === "ctl-a" ? kept : undefined);
  store.openBoard(entry);
  await settled();
  assert.deepEqual([store.peersKnown(), store.cluster.size], [true, 2]);
  store.openBoard(other);
  await settled();
  store.storage.readPeers = async () => Promise.reject(new Error("aborted"));
  store.openBoard(entry);
  await settled();
  assert.equal(store.active, entry);
  assert.equal(store.peersKnown(), false, "unknown again");
  assert.equal(store.maySpan(), true);
  const writes = () => saved.filter(([b]) => b === "ctl-a").length;
  const before = writes();
  store.persistPeers();
  assert.equal(writes(), before, "nothing written over what was kept");
  store.storage.readPeers = async (id) => (id === "ctl-a" ? kept : undefined);
  store.crypto.shelf = (_pin, item) => item;
  store.onShelf([]);
  await settled();
  assert.equal(store.peersKnown(), true);
  assert.equal(store.cluster.size, 2);
  assert.deepEqual(heldAs7(u1Of7(store.cluster.host(HEX("c")).reply)).slice(0, 2), [B7, 50]);
  const last = saved.filter(([b]) => b === "ctl-a").at(-1)?.[1];
  assert.ok(last?.boards?.[HEX("c")], "Studio's board kept");
  assert.equal(last?.owners?.u1, HEX("c"), "its owner kept");
});

test("B3: a read left over from before a forget never settles the newer read (T-1673)", async (t) => {
  const { store, entry } = clusterStore(t, { awake: false, open: false });
  t.mock.method(store, "detail", () => {});
  store.storage.readBoard = async () => undefined;
  const [first, second] = [Promise.withResolvers(), Promise.withResolvers()];
  const pending = [first, second];
  store.storage.readPeers = () => pending.shift().promise;
  store.openBoard(entry);
  await settled();
  await store.forgetBoard("ctl-a");
  store.identity.boards.push(entry);
  store.openBoard(entry);
  await settled();
  first.reject(new Error("aborted"));
  await first.promise.catch(() => {});
  await settled();
  second.resolve({});
  await second.promise;
  await settled();
  assert.equal(store.peersKnown(), true, "the newer read settled it");
  assert.equal(store.maySpan(), false);
});

test("B3 siblings: a ledger claim weighs at its own moment; a held session's seat is kept while its ticket is left out; a late removal leaves the list (T-1673)", async (t) => {
  // A ledger claim with no moment never borrows the other board's.
  const b = new BoardState();
  b.update(boardOf([card("u1", null, takenOver(A7, 50))]), { cached: true, at: 60 });
  b.keepNewerHolders([], 100, { u1: { holder_device: B7, holder_since_ms: 50 } });
  assert.equal(b.tickets[0].holder_device, A7, "same since: the claim seen at 60 outweighs one seen at no moment");
  // The snapshot's ledger reads back as the same claims: nothing new.
  const kept = new BoardState();
  kept.update(boardOf([card("u1", working("s9"), { ...takenOver(B7, 50), workspace: { kind: "worktree" } })]), { cached: true, at: 70 });
  kept.update(boardOf([]), { cached: true, at: 80 });
  const snap = kept.snapshot();
  assert.deepEqual(Object.keys(snap.holder_claims.u1), ["holder_device", "holder_since_ms", "holder_at", "agent", "workspace"]);
  const c = new Cluster(() => ({ stop() {} }));
  c.open([{ key: "A", device: HEX("a") }, { key: "B", device: HEX("b") }], { stop() {} });
  c.remembered("B", snap, 80);
  assert.equal(c.remembered("B", snap, 80), false);
  const round = new BoardState();
  round.update(snap, { cached: true, at: 80 });
  assert.equal(round.keepNewerHolders(snap.tickets, 80, snap.holder_claims), false, "the same memory again is nothing new");
  // Studio's session, seen on Studio, rides in its ledger while u1 is left out: its seat stays.
  const { store, saved } = clusterStore(t, { awake: false, kept: { peers: [studioKept] } });
  await settled();
  store.cluster.remembered(HEX("c"), boardOf([card("u1", working("uuid-s"), takenOver(HEX("b"), 50))], { host_device: HEX("b") }), 70);
  store.cluster.remembered(HEX("c"), boardOf([], { host_device: HEX("b") }), 90);
  store.persistPeers();
  assert.deepEqual(saved.at(-1)[1].seats, { "uuid-s": HEX("c") });
});

test("B3 siblings: a computer the kept record names removed leaves a list learned while it was read (T-1673)", async (t) => {
  const reading = Promise.withResolvers();
  const { store, entry, saved } = clusterStore(t, { awake: false, open: false });
  t.mock.method(store, "detail", () => {});
  store.storage.readBoard = async () => undefined;
  store.storage.readPeers = () => reading.promise;
  store.openBoard(entry);
  await settled();
  store.crypto.shelf = (_pin, item) => item;
  store.onShelf([{ kind: "board", at: Date.now(), board: boardOf([], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] }) }]);
  assert.equal(store.cluster.host(HEX("c")), undefined, "the shelf cannot open Studio before the saved revocations arrive");
  reading.resolve({ revoked: [HEX("c")] });
  await reading.promise;
  await settled();
  assert.deepEqual(store.peerLists.get("ctl-a"), [], "removed for good");
  assert.equal(store.cluster.host(HEX("c")), undefined);
  assert.deepEqual(saved.at(-1)?.[1]?.peers, []);
});

test("B3: a stale read that succeeds after a forget lays nothing; the newer read still decides (T-1673)", async (t) => {
  const { store, entry } = clusterStore(t, { awake: false, open: false });
  t.mock.method(store, "detail", () => {});
  store.storage.readBoard = async () => undefined;
  const [first, second] = [Promise.withResolvers(), Promise.withResolvers()];
  const pending = [first, second];
  store.storage.readPeers = () => pending.shift().promise;
  store.openBoard(entry);
  await settled();
  await store.forgetBoard("ctl-a");
  store.identity.boards.push(entry);
  store.openBoard(entry);
  await settled();
  // What the forgotten record held, read before the forget.
  first.resolve({ peers: [studioKept] });
  await first.promise;
  await settled();
  assert.equal(store.peersKnown(), false, "still being read");
  assert.equal(store.cluster.size, 1, "the forgotten record's computers are not reached");
  second.resolve({});
  await second.promise;
  await settled();
  assert.deepEqual([store.peersKnown(), store.cluster.size], [true, 1]);
});

// ---- T-1678 H7: one holder's memories carrying different sessions ---------
// Studio holds u1 since 10 throughout. Its memories: s2 at 70, s1 at 75, u1
// left out at 80, u1 shown with no agent at 90. Every order, kept and read
// back between each, lands on the same holder and the same session: the
// seat observed last, s1, which its spelling alone would not pick.
const frame9 = (at, seat) => ({ kind: "board", at, board: boardOf([
  ...(seat === "omit" ? [] : [card("u1", seat ? working(seat) : undefined, { ...takenOver(A7, 10), title: `u1@${at}` })]),
  card("u2", null, { title: `u2@${at}` }),
], { host_device: HEX("b") }) });
const frames9 = () => [frame9(70, "s2"), frame9(75, "s1"), frame9(80, "omit"), frame9(90, null)];
const name9 = (order) => order.map((f) => f.at).join(">");

for (const [way, fold] of Object.entries(folds7)) for (const keep of [false, true]) {
  test(`H7: ${way}${keep ? ", kept between each" : ""}: one holder's sessions converge on the seat seen last, in all 24 orders (T-1678)`, () => {
    const ends = new Set();
    for (const order of orders7(frames9())) {
      const u1 = u1Of7(fold(order, keep));
      assert.deepEqual([u1?.holder_device, u1?.holder_since_ms], [A7, 10], name9(order));
      if (way === "board") assert.equal(u1?.agent?.session, "s1", name9(order));
      ends.add(JSON.stringify([u1.holder_device, u1.holder_since_ms, u1.agent?.session]));
    }
    assert.equal(ends.size, 1, [...ends].join(" | "));
  });
}

test("H7: a seat keeps the moment it was seen at when its claim is seen again later without one (T-1678)", () => {
  const u1 = (seat) => card("u1", seat ? working(seat) : undefined, takenOver(A7, 10));
  for (const keep of [false, true]) {
    let b = new BoardState();
    b.update(boardOf([u1("s2")], { host_device: HEX("b") }), { cached: true, at: 70 });
    // A merged memory lends the same claim a later moment, with no seat.
    b.keepNewerHolders([u1(null)], 90);
    assert.deepEqual([b.tickets[0].holder_at, b.tickets[0].seat_at, b.tickets[0].agent?.session], [90, 70, "s2"]);
    if (keep) {
      const snapshot = b.snapshot();
      b = new BoardState();
      b.update(snapshot, { cached: true, at: 70 });
    }
    // s1, seen at 75, is newer than s2's 70, whatever the claim's moment.
    b.keepNewerHolders([u1("s1")], 75);
    assert.equal(b.tickets[0].agent?.session, "s1", keep ? "kept" : "live");
  }
  // A newer board leaving u1 out keeps its claim in the ledger with the
  // seat's own moment, read back as kept.
  const b = new BoardState();
  b.update(boardOf([u1("s2")], { host_device: HEX("b") }), { cached: true, at: 70 });
  b.keepNewerHolders([u1(null)], 90);
  b.update(boardOf([], { host_device: HEX("b") }), { cached: true, at: 95 });
  const rec = b.snapshot().holder_claims?.u1;
  assert.deepEqual([rec?.holder_at, rec?.seat_at, rec?.agent?.session], [90, 70, "s2"]);
});

test("H7: a board merged from two computers keeps its seat's own moment under a claim another computer saw later (T-1678)", () => {
  const c = new Cluster(() => ({ stop() {} }));
  c.open([{ key: "A", device: HEX("a") }, { key: "B", device: HEX("b") }], { stop() {} });
  // Studio (`B`) runs s2 on u1 as of 70; MacBook names the same claim at 90.
  c.remembered("B", boardOf([card("u1", working("s2"), takenOver(A7, 10))], { host_device: HEX("b") }), 70);
  c.remembered("A", boardOf([card("u1", null, takenOver(A7, 10))], { host_device: HEX("a") }), 90);
  const merged = c.merged().reply;
  const shown = merged.tickets.find((x) => x.id === "u1");
  assert.deepEqual([shown.holder_at, shown.seat_at, shown.agent?.session], [90, 70, "s2"]);
  const b = new BoardState();
  b.update(merged, { cached: true, at: 90 });
  // Studio's own memory of s1 at 75 is newer than s2's 70.
  b.keepNewerHolders([card("u1", working("s1"), takenOver(A7, 10))], 75);
  assert.equal(b.tickets.find((x) => x.id === "u1").agent?.session, "s1");
});

// ---- T-1678 H8: a legacy shelf naming no computers while the kept ones are read again ----
// The read of what was kept rejects; the paired computer's own shelf, from a
// host that names no seat (`peer_hosts` omitted), arrives and the read is
// made again, now finding Studio and its session: Studio stays, the board
// may span computers, and the newer whole board's card never seals Studio's
// session under MacBook's pin.
for (const holder of [HEX("a"), null]) {
  test(`H8: a retried read of the kept computers keeps Studio behind a shelf that names none, ${holder ? "MacBook named" : "no holder"} (T-1678)`, async (t) => {
    const { store, sealed, peers, saved } = await teamReload(t, { holder, team: null, peersLate: true });
    peers.reject(new Error("aborted"));
    await peers.promise.catch(() => {});
    await settled();
    assert.equal(store.peersKnown(), false);
    const kept = { peers: [studioKept], seats: { "uuid-studio": HEX("c") } };
    let reads = 0;
    store.storage.readPeers = async () => (reads++, kept);
    store.crypto.shelf = (_pin, item) => item;
    // MacBook's own shelf, older than the whole board this page kept, runs
    // no session on u1.
    const own = boardOf([card("u1", null, holder ? takenOver(holder, 50) : {})], { host_device: HEX("a") });
    store.onShelf([{ kind: "board", at: Date.now() - 120000, board: own }]);
    await settled();
    assert.equal(reads, 1, "read again on the shelf");
    assert.equal(store.peersKnown(), true);
    assert.deepEqual((store.peerLists.get("ctl-a") || []).map((p) => p.device), [HEX("b")], "Studio, as kept");
    assert.equal(store.cluster.size, 2);
    assert.equal(store.maySpan(), true);
    sendIt(store);
    assert.equal(store.board.tickets.find((x) => x.id === "u1")?.agent?.session, "uuid-studio", "the kept whole board's card");
    assert.ok(!sealed.some(([pin, s]) => pin === "ctl-a" && s === "uuid-studio"), "never Studio's session under MacBook's pin");
    assert.match(store.entry.delivery, /not seen this ticket's agent/);
    store.persistPeers();
    assert.deepEqual(saved.at(-1)?.[1]?.peers?.map((p) => p.device), [HEX("b")], "what is written keeps Studio");
  });
}

test("H8: an answer that omits the seat's computers drops them on a seat's board, and keeps them on a board with no seat (T-1678)", (t) => {
  for (const seat of [true, false]) {
    const { store } = clusterStore(t);
    store.onReply(boardOf([], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] }));
    assert.equal(store.cluster.size, 2);
    // A seat's board omits an empty list; a board with no seat says nothing.
    store.onReply(boardOf([], { host_device: HEX("a"), ...(seat && { team_board: HEX("7") }) }));
    assert.deepEqual((store.peerLists.get("ctl-a") || []).map((p) => p.device), seat ? [] : [HEX("b")], seat ? "seat" : "no seat");
    assert.equal(store.cluster.size, seat ? 1 : 2);
  }
});

// ---- T-1678 round 2 (Carbon B1-B3) ----------------------------------------
// B1: the board's ledger joins the same claim as its cards do: the later
// moment and the seat seen last, so a board whose newest memory leaves u1
// out keeps the same session in its ledger in every order.
const boardFold9 = (frames, keep) => {
  let b = new BoardState();
  for (const f of frames) {
    if (b.receivedAt !== undefined && f.at <= b.receivedAt) b.keepNewerHolders(f.board.tickets, f.at, ledgerOf7(f.board));
    else b.update(f.board, { cached: true, at: f.at, shelved: true });
    if (keep) {
      const at = b.receivedAt;
      const snapshot = b.snapshot();
      b = new BoardState();
      b.update(snapshot, { cached: true, at });
    }
  }
  return b;
};
const seatOf9 = (b) => {
  const t = u1Of7(b) || b.claims.u1;
  return t && [t.holder_device, t.holder_since_ms, (t.agent || t.stopped)?.session];
};
for (const keep of [false, true]) {
  test(`B1: board${keep ? ", kept between each" : ""}: the ledger keeps the seat seen last for a ticket the newest memory leaves out, in every order (T-1678)`, () => {
    const four = [frame9(70, "s2"), frame9(75, "s1"), frame9(80, null), frame9(90, "omit")];
    for (const frames of [four, [...four, frame9(95, null)]]) {
      const ends = new Set();
      for (const order of orders7(frames)) {
        const b = boardFold9(order, keep);
        assert.deepEqual(seatOf9(b), [A7, 10, "s1"], name9(order));
        ends.add(JSON.stringify([seatOf9(b), b.snapshot().holder_claims?.u1 ?? null]));
      }
      assert.equal(ends.size, 1, [...ends].join(" | "));
    }
  });
}

test("B1: a seat folded into a ledger claim weighs by the seat's own moment (T-1678)", () => {
  const u1 = (seat) => card("u1", seat ? working(seat) : undefined, takenOver(A7, 10));
  const b = new BoardState();
  b.update(boardOf([u1("s2")], { host_device: HEX("b") }), { cached: true, at: 70 });
  b.keepNewerHolders([u1(null)], 90);
  b.update(boardOf([], { host_device: HEX("b") }), { cached: true, at: 95 });
  assert.deepEqual([b.claims.u1.holder_at, b.claims.u1.seat_at, b.claims.u1.agent?.session], [90, 70, "s2"]);
  b.keepNewerHolders([u1("s1")], 75);
  assert.deepEqual([b.claims.u1.holder_at, b.claims.u1.seat_at, b.claims.u1.agent?.session], [90, 75, "s1"]);
});

// B2: the winning seat brings its own worktree, whichever arrives first.
test("B2: the seat seen last brings its worktree over the older seat's, in both orders (T-1678)", () => {
  const ws = (branch) => ({ kind: "worktree", branch, state: "clean" });
  const older = card("u1", working("s1"), { ...takenOver(A7, 10), workspace: ws("old") });
  const newer = card("u1", working("s2"), { ...takenOver(A7, 10), workspace: ws("new") });
  for (const [first, firstAt, second, secondAt] of [[older, 70, newer, 75], [newer, 75, older, 70]]) {
    const b = new BoardState();
    b.update(boardOf([first], { host_device: HEX("b") }), { cached: true, at: firstAt });
    b.keepNewerHolders([second], secondAt);
    const u1 = b.tickets[0];
    assert.deepEqual([u1.agent?.session, u1.workspace?.branch], ["s2", "new"], `${firstAt} first`);
  }
});

// B3: a seat's own shelf that omits its computers (an older one, or one
// written before they were named) arriving while the kept computers are
// still being read, or read again after a failure, never empties them.
for (const read of ["pending", "retried"]) {
  test(`B3: a bare shelf of a seat's board while the kept computers are ${read} keeps Studio, its seats and its route (T-1678)`, async (t) => {
    const { store, sealed, peers, saved } = await teamReload(t, { team: HEX("7"), holder: null, peersLate: true });
    const kept = { peers: [studioKept], seats: { "uuid-studio": HEX("c") }, owners: { u1: HEX("c") } };
    if (read === "retried") {
      peers.reject(new Error("aborted"));
      await peers.promise.catch(() => {});
      await settled();
      store.storage.readPeers = async () => kept;
    }
    store.crypto.shelf = (_pin, item) => item;
    const own = boardOf([card("u1", null)], { team_board: HEX("7"), host_device: HEX("a") });
    store.onShelf([{ kind: "board", at: Date.now() - 120000, board: own }]);
    if (read === "pending") peers.resolve(kept);
    await settled();
    await settled();
    assert.equal(store.peersKnown(), true);
    assert.deepEqual((store.peerLists.get("ctl-a") || []).map((p) => p.device), [HEX("b")], "Studio, as kept");
    assert.equal(store.cluster.size, 2);
    assert.equal(store.cluster.seats.get("uuid-studio"), HEX("c"), "its session's seat");
    assert.equal(store.routeOf("u1")?.key, HEX("c"), "routed to Studio");
    sendIt(store);
    assert.ok(!sealed.some(([pin]) => pin === "ctl-a"), "never under MacBook's pin");
    store.persistPeers();
    assert.deepEqual(saved.at(-1)?.[1]?.peers?.map((p) => p.device), [HEX("b")], "what is written keeps Studio");
  });
}

test("B2: two seats seen at the same moment, differing only in a kept field, land the same in both orders, kept or not (T-1678)", () => {
  const ws = (branch) => ({ kind: "worktree", branch, state: "clean" });
  const exited = (reason) => ({ ...working("s1", "exited"), exit: { reason, at: 60 } });
  for (const [a, b] of [
    [card("u1", working("s1"), { ...takenOver(A7, 10), workspace: ws("left") }), card("u1", working("s1"), { ...takenOver(A7, 10), workspace: ws("right") })],
    [card("u1", exited("crashed"), takenOver(A7, 10)), card("u1", exited("logged_out"), takenOver(A7, 10))],
  ]) {
    const ends = new Set();
    for (const keep of [false, true]) for (const [first, second] of [[a, b], [b, a]]) {
      let s = new BoardState();
      s.update(boardOf([first], { host_device: HEX("b") }), { cached: true, at: 70 });
      if (keep) {
        const snapshot = s.snapshot();
        s = new BoardState();
        s.update(snapshot, { cached: true, at: 70 });
      }
      s.keepNewerHolders([second], 70);
      ends.add(JSON.stringify(s.snapshot().tickets[0]));
    }
    assert.equal(ends.size, 1, [...ends].join(" | "));
  }
});

test("hand v2 requests follow the connected host's advertised version", async () => {
  const { Connection } = await import("./connection.js");
  for (const version of [0, 1, 2, 3]) {
    const sent = [];
    const conn = new Connection({});
    Object.assign(conn, { online: true, next: 1, incarnation: "now",
      features: ["hand_decision_v1", "hand_answers_v2","hand_recovery_v1"].slice(0, version),
      socket: { readyState: WebSocket.OPEN, send(s) { sent.push(JSON.parse(s).request); } },
      crypto: { packet: s => s },
    });
    for (const body of [{ op: "snapshot" }, { op: "ticket_detail", ticket: "t" },
      { op: "hand_detail", ticket: "t", hand: "h" }, { op: "answer_hand", ticket: "t" }, {op:"review_hand"}, {op:"reply_hand"}]) conn.request(body);
    assert.deepEqual(sent[0], { op:"snapshot", ...(version >= 1 && {hand_decision_v1:true}),
      ...(version >= 2 && {hand_answers_v2:true}) });
    assert.equal(sent.some(r => r.op === "answer_hand"), version >= 2);
    assert.equal(sent.some(r => r.op === "hand_detail"), version >= 1);
    for (const op of ["review_hand", "reply_hand"]) assert.equal(sent.some(r => r.op === op), version === 3);
    assert.equal(sent.some(r => r.op === "ticket_detail" && r.hand_answers_v2), version >= 2);
  }
});

test("`shown` goes only to a host that offered it (T-2106)", async () => {
  const { Connection } = await import("./connection.js");
  const answer = { op: "dialog", ticket: "t", session: "s", request: "9", shown: "abc", response: { answer: "accept" } };
  for (const offered of [false, true]) {
    const sent = [];
    const conn = new Connection({});
    Object.assign(conn, { online: true, next: 1, incarnation: "now", features: offered ? ["answer_shown_v1"] : [],
      socket: { readyState: WebSocket.OPEN, send(s) { sent.push(JSON.parse(s).request); } },
      crypto: { packet: s => s },
    });
    for (const body of [{ op: "snapshot" }, { op: "ticket_detail", ticket: "t" }, answer]) conn.request(body);
    const { shown, ...legacy } = answer;
    assert.deepEqual(sent, [{ op: "snapshot", ...(offered && { answer_shown_v1: true }) },
      { op: "ticket_detail", ticket: "t" }, offered ? answer : legacy]);
  }
});

test("a press acts on one session's one card, whatever its request (T-2106)", () => {
  const on = (session, card) => actsOn("dialog", { id: "t", agent: { session } }, { request: "9", ...card });
  const keys = [on("s", { shown: "a" }), on("s", { shown: "b" }), on("s"), on("s2")];
  assert.equal(new Set(keys).size, 4);
  assert.equal(on("s", { shown: "a", markdown: "x" }), keys[0]);
});

// #7.1: Equal tenure `A/session@70`, `B/session@80`, `A/no-session@90` across
// all 6 orders (and 24/120-order extensions), direct and with `snapshot()`
// round-trip after every step.
const ws10 = (branch) => ({ kind: "worktree", branch, state: "clean" });
const frame10 = (at, spec) => ({
  kind: "board",
  at,
  board: boardOf([
    ...(spec === "omit"
      ? []
      : [card("u1", spec.session ? working(spec.session) : undefined, {
          ...takenOver(spec.holder, spec.since ?? 50),
          ...(spec.ws && { workspace: ws10(spec.ws) }),
          title: `u1@${at}`,
        })]),
    card("u2", null, { title: `u2@${at}` }),
  ], { host_device: HEX("b") }),
});
const summary10 = (b) => {
  const t = u1Of7(b) || b.claims.u1;
  return [
    t?.holder_device ?? null,
    t?.holder_since_ms ?? null,
    (t?.agent || t?.stopped)?.session ?? null,
    t?.workspace?.branch ?? null,
    b.snapshot(),
  ];
};

for (const keep of [false, true]) {
  test(`#7.1: board${keep ? ", kept after every step" : ""}: equal-tenure A/session@70, B/session@80, A/no-session@90 retains A and its session in all 6 orders (T-1682)`, () => {
    const three = [
      frame10(70, { holder: A7, session: "sA", ws: "wA" }),
      frame10(80, { holder: B7, session: "sB", ws: "wB" }),
      frame10(90, { holder: A7, session: null }),
    ];
    const ends = new Set();
    for (const order of orders7(three)) {
      const b = boardFold9(order, keep);
      const u1 = u1Of7(b);
      assert.deepEqual(
        [u1?.holder_device, u1?.holder_since_ms, u1?.agent?.session, u1?.workspace?.branch, u1?.seat_at, u1?.workspace_at],
        [A7, 50, "sA", "wA", 70, 70],
        name9(order),
      );
      ends.add(JSON.stringify(summary10(b)));
    }
    assert.equal(ends.size, 1, [...ends].join(" | "));
  });

  test(`#7.1: board${keep ? ", kept after every step" : ""}: 24- and 120-order equal-tenure extensions (alternating holders and omitted frames) converge identically (T-1682)`, () => {
    // 24 orders: intermediate omitted frame (85).
    const withOmit = [
      frame10(70, { holder: A7, session: "sA", ws: "wA" }),
      frame10(80, { holder: B7, session: "sB", ws: "wB" }),
      frame10(85, "omit"),
      frame10(90, { holder: A7, session: null }),
    ];
    // 24 orders: A -> B -> A -> B flip-flop (B wins back at 95 without session, keeping sB@80!).
    const flipFlop = [
      frame10(70, { holder: A7, session: "sA", ws: "wA" }),
      frame10(80, { holder: B7, session: "sB", ws: "wB" }),
      frame10(90, { holder: A7, session: null }),
      frame10(95, { holder: B7, session: null }),
    ];
    // 24 orders: newest frame omits u1 (ledger convergence).
    const endOmit = [
      frame10(70, { holder: A7, session: "sA", ws: "wA" }),
      frame10(80, { holder: B7, session: "sB", ws: "wB" }),
      frame10(90, { holder: A7, session: null }),
      frame10(95, "omit"),
    ];
    // 120 orders: 5 frames combining equal-tenure flip-flop, separate workspace update, and omit!
    const five = [
      frame10(70, { holder: A7, session: "sA", ws: "old" }),
      frame10(75, { holder: A7, session: null, ws: "new" }),
      frame10(80, { holder: B7, session: "sB", ws: "wB" }),
      frame10(85, "omit"),
      frame10(90, { holder: A7, session: null }),
    ];

    for (const [frames, expected] of [
      [withOmit, [A7, 50, "sA", "wA"]],
      [flipFlop, [B7, 50, "sB", "wB"]],
      [endOmit, [A7, 50, "sA", "wA"]],
      [five, [A7, 50, "sA", "new"]],
    ]) {
      const ends = new Set();
      for (const order of orders7(frames)) {
        const b = boardFold9(order, keep);
        const got = summary10(b);
        assert.deepEqual(got.slice(0, 4), expected, name9(order));
        ends.add(JSON.stringify(got));
      }
      assert.equal(ends.size, 1, [...ends].join(" | "));
    }
  });

  // #7.2: Single holder throughout with workspaces `old`, `new`, and `omitted`
  // across all 6 orders (both seatless and seated), plus 24/120-order extensions.
  test(`#7.2: board${keep ? ", kept after every step" : ""}: single-holder workspaces (old, new, omitted) converge on new in all 6, 24 and 120 orders (T-1682)`, () => {
    const seatless = [
      frame10(70, { holder: A7, session: null, ws: "old" }),
      frame10(80, { holder: A7, session: null, ws: "new" }),
      frame10(90, { holder: A7, session: null }),
    ];
    const seated6 = [
      frame10(70, { holder: A7, session: "s1", ws: "old" }),
      frame10(80, { holder: A7, session: "s1", ws: "new" }),
      frame10(90, { holder: A7, session: "s2" }),
    ];
    const four24 = [
      frame10(70, { holder: A7, session: "s2", ws: "old" }),
      frame10(75, { holder: A7, session: "s1", ws: "mid" }),
      frame10(80, { holder: A7, session: null, ws: "new" }),
      frame10(90, { holder: A7, session: null }),
    ];
    const five120 = [...four24, frame10(85, "omit")];

    for (const [frames, expected] of [
      [seatless, [A7, 50, null, "new"]],
      [seated6, [A7, 50, "s2", "new"]],
      [four24, [A7, 50, "s1", "new"]],
      [five120, [A7, 50, "s1", "new"]],
    ]) {
      const ends = new Set();
      for (const order of orders7(frames)) {
        const b = boardFold9(order, keep);
        const got = summary10(b);
        assert.deepEqual(got.slice(0, 4), expected, name9(order));
        ends.add(JSON.stringify(got));
      }
      assert.equal(ends.size, 1, [...ends].join(" | "));
    }
  });
}

import { claimOrder as claimOrder10 } from "./cluster.js";
test("#7: a newer holder_since_ms clears equal-tenure ties; mergeBoards stamps workspace_at; persistPeers keeps tied seats; claimOrder is snapshot-invariant (T-1682)", async (t) => {
  // 1. A strictly newer tenure drops all earlier equal-tenure ties in every arrival order.
  for (const order of orders7([
    frame10(90, { holder: A7, since: 50, session: "sA", ws: "wA" }),
    frame10(92, { holder: B7, since: 50, session: "sB", ws: "wB" }),
    frame10(75, { holder: HEX("d"), since: 60, session: "sD" }),
  ])) {
    const b = boardFold9(order, true);
    assert.deepEqual([u1Of7(b).holder_device, u1Of7(b).holder_since_ms, u1Of7(b).holder_ties], [HEX("d"), 60, undefined], name9(order));
  }

  // 2. `mergeBoards` stamps `workspace_at` when another computer observes the claim later.
  const c = new Cluster(() => ({ stop() {} }));
  c.open([{ key: "A", device: HEX("a") }, { key: "B", device: HEX("b") }], { stop() {} });
  c.remembered("B", boardOf([card("u1", working("s2"), { ...takenOver(A7, 10), workspace: ws10("old") })], { host_device: HEX("b") }), 70);
  c.remembered("A", boardOf([card("u1", null, takenOver(A7, 10))], { host_device: HEX("a") }), 90);
  const merged = c.merged().reply;
  const shown = u1Of7(merged);
  assert.deepEqual([shown.holder_at, shown.seat_at, shown.workspace_at, shown.workspace?.branch], [90, 70, 70, "old"]);
  const whole = new BoardState();
  whole.update(merged, { cached: true, at: 90 });
  whole.keepNewerHolders([card("u1", null, { ...takenOver(A7, 10), workspace: ws10("new") })], 75);
  assert.equal(u1Of7(whole).workspace?.branch, "new");

  // 3. `claimOrder` tie-break on stopped vs agent at the same timestamp is invariant across `snapshot()`.
  const rawS1 = { ...card("u1", undefined, takenOver(A7, 50)), stopped: working("s1", "exited") };
  const rawS2 = { ...card("u1", undefined, takenOver(A7, 50)), stopped: working("s2", "exited") };
  const snapS1 = keptAs7(boardOf([rawS1])).tickets[0];
  const snapS2 = keptAs7(boardOf([rawS2])).tickets[0];
  assert.ok(claimOrder10({ ticket: rawS2, at: 70 }, { ticket: snapS1, at: 70 }) > 0, "s2 > s1 even when s1 was snapshotted");
  assert.ok(claimOrder10({ ticket: snapS2, at: 70 }, { ticket: rawS1, at: 70 }) > 0, "s2 > s1 when s2 was snapshotted");

  // 4. `persistPeers` keeps the host seat of a session temporarily in `holder_ties`.
  const { store, saved } = clusterStore(t, { awake: false, kept: { peers: [studioKept, miniKept] } });
  await settled();
  store.cluster.remembered(HEX("c"), boardOf([card("u1", working("uuid-studio"), takenOver(HEX("b"), 50))], { host_device: HEX("b") }), 70);
  store.cluster.remembered(HEX("9"), boardOf([card("u1", working("uuid-mini"), takenOver(HEX("d"), 50))], { host_device: HEX("d") }), 80);
  store.board = boardFold9([
    frame10(70, { holder: HEX("b"), since: 50, session: "uuid-studio" }),
    frame10(80, { holder: HEX("d"), since: 50, session: "uuid-mini" }),
  ], false);
  store.boards.set("ctl-a", store.board);
  store.cluster.hosts.get(HEX("c")).reply = undefined;
  store.persistPeers("ctl-a");
  assert.deepEqual(saved.at(-1)?.[1]?.seats, { "uuid-studio": HEX("c"), "uuid-mini": HEX("9") });
});

// ---- T-1682 Round 2: Cold Astra review (note 01M8VH4NVC66SZBJ9YNGFC4W75) ----

// Helper: run shelf deliveries through a real 3-computer offline `Store.onShelf`,
// optionally reloading a brand-new `Store` from persisted `saveBoard` + `savePeers`
// after every single step.
async function runStoreShelfFold(t, { deliveries, shelfKey = "ctl-a", reloadEach = false, extraShelf = undefined }) {
  let keptPeers = { peers: [studioKept, miniKept] };
  let keptBoard = undefined;
  const openFresh = async () => {
    const made = clusterStore(t, { mailPrompts: true, awake: false, kept: keptPeers, open: false });
    const { store, entry, saved } = made;
    t.mock.method(store, "detail", () => {});
    const saveBoard = writes(t, store);
    store.storage.readBoard = async () => keptBoard;
    store.openBoard(entry);
    await settled();
    await settled();
    return { store, saved, saveBoard };
  };

  let cur = await openFresh();
  for (const items of deliveries) {
    if (reloadEach) cur = await openFresh();
    cur.store.onShelf(items, shelfKey);
    await settled();
    if (cur.saved.length) keptPeers = structuredClone(cur.saved.at(-1)[1]);
    if (cur.saveBoard.mock.callCount()) keptBoard = structuredClone(cur.saveBoard.mock.calls.at(-1).arguments[1]);
  }
  if (extraShelf) {
    if (reloadEach) cur = await openFresh();
    cur.store.onShelf(extraShelf.items, extraShelf.key);
    await settled();
    if (cur.saved.length) keptPeers = structuredClone(cur.saved.at(-1)[1]);
    if (cur.saveBoard.mock.callCount()) keptBoard = structuredClone(cur.saveBoard.mock.calls.at(-1).arguments[1]);
  }
  if (reloadEach) cur = await openFresh();
  const u1 = u1Of7(cur.store.board);
  return {
    holder: u1?.holder_device ?? null,
    since: u1?.holder_since_ms ?? null,
    session: u1?.agent?.session ?? null,
    branch: u1?.workspace?.branch ?? null,
    board: cur.store.board.snapshot(),
  };
}

test("R2 #1a: Store.onShelf on a 3-computer board converges across forward, reverse, batched and all 24 omitted orders, direct and reloaded (T-1682)", async (t) => {
  for (const [shelfKey, holderDev] of [["ctl-a", HEX("a")], [HEX("c"), HEX("b")]]) {
    const mk = (at, session, branch) => ({
      kind: "board",
      at,
      board: boardOf([
        ...(at === 85 ? [] : [card("u1", session ? working(session) : undefined, {
          ...takenOver(holderDev, 50),
          ...(branch && { workspace: ws10(branch) }),
          title: `u1@${at}`,
        })]),
        card("u2", null, { title: `u2@${at}` }),
      ], { host_device: holderDev, ...(shelfKey === "ctl-a" && { team_board: HEX("7") }) }),
    });
    const f70 = mk(70, "sA", "old");
    const f80 = mk(80, null, "new");
    const f85 = mk(85, null, null);
    const f90 = mk(90, null, null);

    // Forward, reverse, and single-batch [70, 80, 90] / [90, 80, 70].
    const baseEnds = new Set();
    for (const reloadEach of [false, true]) {
      for (const deliveries of [
        [[f70], [f80], [f90]],
        [[f90], [f80], [f70]],
        [[f70, f80, f90]],
        [[f90, f80, f70]],
      ]) {
        const res = await runStoreShelfFold(t, { deliveries, shelfKey, reloadEach });
        assert.deepEqual([res.holder, res.since, res.session, res.branch], [holderDev, 50, "sA", "new"]);
        baseEnds.add(JSON.stringify([res.holder, res.since, res.session, res.branch]));
      }
    }
    assert.equal(baseEnds.size, 1);

    // All 24 permutations with an omitted-ticket frame at 85, direct and reloaded after each step.
    for (const reloadEach of [false, true]) {
      const ends = new Set();
      for (const order of orders7([f70, f80, f85, f90])) {
        const res = await runStoreShelfFold(t, { deliveries: order.map((x) => [x]), shelfKey, reloadEach });
        assert.deepEqual([res.holder, res.since, res.session, res.branch], [holderDev, 50, "sA", "new"], name9(order));
        ends.add(JSON.stringify([res.holder, res.since, res.session, res.branch]));
      }
      assert.equal(ends.size, 1);
    }
  }
});

test("R2 #1b: Store.onShelf preserves equal-tenure runner-up across omitted frames and snapshot/reload, while isolating remote reporters (T-1682)", async (t) => {
  // Sibling Studio (`HEX("c")`, device `HEX("b")`) holds u1@70 (`sStudio`, `wStudio`);
  // at 80 Studio reports Mini (`HEX("d")`) at equal tenure 50; at 85 u1 is omitted;
  // at 90 Studio holds u1 again without a seat: `sStudio` and `wStudio` survive all 24 orders!
  const mkStudio = (at, spec) => ({
    kind: "board",
    at,
    board: boardOf([
      ...(spec === "omit" ? [] : [card("u1", spec.session ? working(spec.session) : undefined, {
        ...takenOver(spec.holder, 50),
        ...(spec.ws && { workspace: ws10(spec.ws) }),
        title: `u1@${at}`,
      })]),
      card("u2", null, { title: `u2@${at}` }),
    ], { host_device: HEX("b") }),
  });
  const four = [
    mkStudio(70, { holder: HEX("b"), session: "sStudio", ws: "wStudio" }),
    mkStudio(80, { holder: HEX("d"), session: "sStaleStudio", ws: "wStaleStudio" }),
    mkStudio(85, "omit"),
    mkStudio(90, { holder: HEX("b"), session: null }),
  ];
  for (const reloadEach of [false, true]) {
    for (const order of orders7(four)) {
      const res = await runStoreShelfFold(t, { deliveries: order.map((x) => [x]), shelfKey: HEX("c"), reloadEach });
      assert.deepEqual([res.holder, res.since, res.session, res.branch], [HEX("b"), 50, "sStudio", "wStudio"], name9(order));
    }
    // Also verify when Mini wins at 95 (without its own shelf), Studio's stale seat on Mini@80 NEVER leaks onto Mini!
    const leakCheck = await runStoreShelfFold(t, {
      deliveries: four.map((x) => [x]),
      shelfKey: HEX("c"),
      reloadEach,
      extraShelf: { key: "ctl-a", items: [{ kind: "board", at: 95, board: boardOf([card("u1", working("sStaleMac"), { ...takenOver(HEX("d"), 50), workspace: ws10("wStaleMac") })], { team_board: HEX("7"), host_device: HEX("a") }) }] },
    });
    assert.deepEqual([leakCheck.holder, leakCheck.session, leakCheck.branch], [HEX("d"), null, null], "remote reporters never supply Mini's seat or workspace");
  }
});

test("a legacy seat_at dates its workspace until a newer observation supplies one", () => {
  const board = new BoardState();
  const old = card("u1", working("s"), { ...takenOver(A7, 50), seat_at: 70, workspace: ws10("old") });
  board.update(boardOf([old]), { cached: true, at: 90 });
  board.keepNewerHolders([card("u1", null, { ...takenOver(A7, 50), workspace: ws10("middle") })], 80);
  assert.equal(board.tickets[0].workspace.branch, "middle");

  for (const omitted of [false, true]) {
    const seatless = { ...old, agent: undefined };
    const legacy = new BoardState();
    legacy.update(omitted ? { ...boardOf([]), holder_claims: { u1: seatless } } : boardOf([seatless]), { cached: true, at: 90 });
    const snap = legacy.snapshot();
    assert.equal((snap.tickets[0] || snap.holder_claims.u1).workspace_at, 70);
  }

  // The newest claim now supplies a workspace alongside that older session.
  board.update(frame10(100, { holder: A7, ws: "latest" }).board, { cached: true, at: 100 });
  const reloaded = new BoardState();
  reloaded.update(board.snapshot(), { cached: true, at: 100 });
  reloaded.keepNewerHolders(frame10(95, { holder: A7, ws: "older" }).board.tickets, 95);
  assert.deepEqual([reloaded.tickets[0].workspace.branch, reloaded.tickets[0].agent.session], ["latest", "s"]);
});

test("claim folding keeps the winning seat's hand actions and the card's remembered crown notice", () => {
  const hand = { id: "h", action: "decide", revision: 3 };
  const held = card("u1", working("session"), {
    ...takenOver(A7, 50), hand_board: "primary", person_hands: [hand],
  });
  const newest = card("u1", null, {
    ...takenOver(A7, 50), crown: true, crown_wake_notice: "Wake held · turn in progress",
  });
  const board = new BoardState();
  board.update(boardOf([newest]), { cached: true, at: 90 });
  board.keepNewerHolders([held], 70);
  assert.deepEqual(board.tickets[0].person_hands, [hand]);
  assert.equal(board.tickets[0].hand_board, "primary");
  const snap = board.snapshot().tickets[0];
  assert.equal(snap.crown_wake_notice, newest.crown_wake_notice);
  assert.equal(snap.person_hands, undefined);
  board.keepNewerHolders([card("u1", null, takenOver(B7, 60))], 100);
  assert.equal(board.tickets[0].person_hands[0].action, "");
});

// ---- T-1682 Slice B: Saved-peer roster semilattice & causal live timestamps ----
import { afterRosterCut, joinRosters, mergePeers } from "./cluster.js";
import { mergePeerRecords } from "./cluster.js";

function attachMergedPeerStorage(ctx, initialPeers = undefined, initialBoard = undefined) {
  let diskPeers = initialPeers ? structuredClone(initialPeers) : undefined;
  let diskBoard = initialBoard ? structuredClone(initialBoard) : undefined;
  ctx.store.rememberBoard = Store.prototype.rememberBoard;
  ctx.store.storage.readPeers = async () => (diskPeers ? structuredClone(diskPeers) : undefined);
  ctx.store.storage.savePeers = async (board, value) => {
    diskPeers = mergePeerRecords(diskPeers, structuredClone(value));
    ctx.saved.push([board, structuredClone(diskPeers)]);
    return `peers:${board}`;
  };
  ctx.store.storage.readBoard = async () => (diskBoard ? structuredClone(diskBoard) : undefined);
  ctx.store.storage.saveBoard = async (_board, value) => {
    diskBoard = structuredClone(value);
  };
  return {
    readDiskPeers: () => (diskPeers ? structuredClone(diskPeers) : undefined),
    readDiskBoard: () => (diskBoard ? structuredClone(diskBoard) : undefined),
  };
}

function queueAwayPrompt(ctx, ticketId, text = "away words") {
  ctx.mail.length = 0;
  ctx.store.board.selected = ticketId;
  ctx.store.sync();
  ctx.store.entry.draft = text;
  ctx.store.submitPrompt();
  const deposits = ctx.mail.filter((f) => f.kind === "deposit");
  assert.equal(deposits.length, 1, `expected 1 deposit for ${ticketId}, delivery=${ctx.store.entry?.delivery || ""}, said=${ctx.said.join(" | ")}`);
  return deposits[0];
}

// #5: Saved roster `[Studio, Mini]` reconciled with a newer bare shelf (@90)
// and an older nonempty shelf (@70 listing `[Studio]` or `[Mini]`), both direct
// and with `snapshot()`/restore into a fresh Store after every step.
async function runShelfRosterScenario(t, { steps, olderPeers = [studio], retried = false, batch = false, reloadEach = false, reloadReadPending = false }) {
  const miniSnap = keptAs7(boardOf([card("u1", working("uuid-mini"), takenOver(HEX("d"), 50))], { host_device: HEX("d") }));
  const studioSnap = keptAs7(boardOf([card("u2", working("uuid-studio"), takenOver(HEX("b"), 40))], { host_device: HEX("b") }));
  let diskPeers = {
    peers: [studioKept, miniKept],
    boards: { [HEX("9")]: { snapshot: miniSnap, at: 85 }, [HEX("c")]: { snapshot: studioSnap, at: 80 } },
    seats: { "uuid-mini": HEX("9"), "uuid-studio": HEX("c") },
    owners: { u1: HEX("9"), u2: HEX("c") },
  };
  let diskBoard = undefined;
  let diskEntry = { hostName: "InitMac" };

  const newerBare = {
    kind: "board",
    at: 90,
    board: boardOf([card("u1", null, takenOver(HEX("d"), 50)), card("u2", null)], {
      team_board: HEX("7"),
      host_device: HEX("a"),
      ...(!batch && { host_name: "MacBook" }),
    }),
  };
  const olderSub = {
    kind: "board",
    at: 70,
    board: boardOf([card("u1", null, takenOver(HEX("d"), 50))], {
      team_board: HEX("7"),
      host_device: HEX("a"),
      host_name: "OldMac",
      peer_hosts: olderPeers,
    }),
  };

  if (!reloadEach) {
    const ctx = clusterStore(t, { mailPrompts: true, awake: false, kept: structuredClone(diskPeers), open: false });
    const { store, entry } = ctx;
    Object.assign(entry, diskEntry);
    t.mock.method(store, "detail", () => {});
    const disk = attachMergedPeerStorage(ctx, diskPeers, diskBoard);
    const readGate = Promise.withResolvers();
    if (retried) {
      let attempts = 0;
      store.storage.readPeers = () => (++attempts === 1 ? Promise.reject(new Error("aborted")) : readGate.promise);
    } else {
      store.storage.readPeers = () => readGate.promise;
    }
    store.openBoard(entry);
    await settled();
    if (retried) {
      assert.equal(store.peersKnown(), false, "initial read failed: still unknown");
      assert.equal(store.maySpan(), true);
    }
    store.crypto.shelf = (_pin, item) => item;
    for (const step of steps) {
      if (step === "read") readGate.resolve(structuredClone(diskPeers));
      else if (batch) store.onShelf(step === "newFirst" ? [newerBare, olderSub] : [olderSub, newerBare]);
      else store.onShelf([step === "new" ? newerBare : olderSub]);
      await settled();
      await settled();
    }
    diskPeers = disk.readDiskPeers();
    diskBoard = disk.readDiskBoard();
    diskEntry = { team: entry.team, device: entry.device, hostName: entry.hostName };
    return verifyFinalRosterStore(ctx, diskPeers, diskBoard, batch ? "InitMac" : "MacBook", steps.join(">"));
  }

  // Reload-after-every-step mode: once `read` has occurred (or when reloading
  // between every step), spin up a brand-new Store from persisted `diskBoard`,
  // `diskPeers` and `diskEntry`, optionally holding `readPeers` pending while
  // each shelf arrives on the reloaded Store.
  let hasRead = false;
  let cur = null;
  let curDisk = null;
  let curGate = null;

  const openFromDisk = async (gateRead) => {
    const ctx = clusterStore(t, { mailPrompts: true, awake: false, kept: structuredClone(diskPeers), open: false });
    Object.assign(ctx.entry, structuredClone(diskEntry));
    t.mock.method(ctx.store, "detail", () => {});
    const disk = attachMergedPeerStorage(ctx, diskPeers, diskBoard);
    let gate = null;
    if (gateRead) {
      gate = Promise.withResolvers();
      ctx.store.storage.readPeers = () => gate.promise;
    }
    ctx.store.openBoard(ctx.entry);
    await settled();
    await settled();
    ctx.store.crypto.shelf = (_pin, item) => item;
    return { ctx, disk, gate };
  };

  for (const step of steps) {
    if (step === "read") {
      if (!cur) ({ ctx: cur, disk: curDisk, gate: curGate } = await openFromDisk(true));
      curGate.resolve(structuredClone(diskPeers));
      await settled();
      await settled();
      hasRead = true;
    } else {
      if (!cur || hasRead) {
        ({ ctx: cur, disk: curDisk, gate: curGate } = await openFromDisk(!hasRead || reloadReadPending));
      }
      cur.store.onShelf([step === "new" ? newerBare : olderSub]);
      await settled();
      if (hasRead && reloadReadPending && curGate) {
        curGate.resolve(structuredClone(diskPeers));
        curGate = null;
      }
      await settled();
      await settled();
    }
    if (hasRead) {
      diskPeers = curDisk.readDiskPeers();
      diskBoard = curDisk.readDiskBoard();
      diskEntry = { team: cur.entry.team, device: cur.entry.device, hostName: cur.entry.hostName };
    }
  }
  // Final cold reload from persisted outputs to verify round-trip fixed point.
  const finalLoaded = await openFromDisk(false);
  return verifyFinalRosterStore(
    finalLoaded.ctx,
    finalLoaded.disk.readDiskPeers(),
    finalLoaded.disk.readDiskBoard(),
    "MacBook",
    `${steps.join(">")} (reloadEach, pending=${reloadReadPending})`,
  );
}

function verifyFinalRosterStore(ctx, persistedPeers, persistedBoard, expectedHostName, label) {
  const { store } = ctx;
  assert.equal(store.peersKnown(), true, label);
  assert.equal(store.maySpan(), true, label);
  assert.equal(store.cluster.size, 3, `3-host cluster for ${label}`);
  assert.deepEqual(store.clusterKeys, ["ctl-a", HEX("c"), HEX("9")], `clusterKeys for ${label}`);
  assert.deepEqual((store.peerLists.get("ctl-a") || []).map((p) => [p.device, p.name, p.pin?.board]), [
    [HEX("b"), "Studio", HEX("c")],
    [HEX("d"), "Mini", HEX("9")],
  ], `peerLists for ${label}`);
  assert.equal(store.active.hostName, expectedHostName, `hostName for ${label}`);
  assert.equal(store.routeOf("u1")?.key, HEX("9"), `u1 route for ${label}`);
  assert.equal(store.routeOf("u2")?.key, HEX("c"), `u2 route for ${label}`);

  assert.deepEqual(persistedPeers?.peers?.map((p) => [p.device, p.name, p.pin?.board]), [
    [HEX("b"), "Studio", HEX("c")],
    [HEX("d"), "Mini", HEX("9")],
  ], `persisted peers for ${label}`);

  const d1 = queueAwayPrompt(ctx, "u1", "to mini");
  assert.deepEqual([d1.board, d1.envelope.pin.board, d1.envelope.body.session], [HEX("9"), HEX("9"), "uuid-mini"], label);
  const d2 = queueAwayPrompt(ctx, "u2", "to studio");
  assert.deepEqual([d2.board, d2.envelope.pin.board, d2.envelope.body.session], [HEX("c"), HEX("c"), "uuid-studio"], label);

  return {
    board: store.board.snapshot(),
    persistedPeers,
    persistedBoard: persistedBoard ?? null,
    hostName: store.active.hostName,
    maySpan: store.maySpan(),
    clusterKeys: store.clusterKeys,
    routeU1: store.routeOf("u1")?.key,
    routeU2: store.routeOf("u2")?.key,
  };
}

test("#5: all 6 permutations of [readPeers, newer bare shelf, older nonempty shelf] converge identically, direct, retried, batched and reloaded after every step (T-1682)", async (t) => {
  // Bare paired shelf carrying its own session while `readPeers` is pending
  // owes and persists that session route even when the saved roster is empty.
  {
    const ctx = clusterStore(t, { awake: false, open: false });
    t.mock.method(ctx.store, "detail", () => {});
    const disk = attachMergedPeerStorage(ctx, {});
    const gate = Promise.withResolvers();
    ctx.store.storage.readPeers = () => gate.promise;
    ctx.store.openBoard(ctx.entry);
    await settled();
    ctx.store.crypto.shelf = (_pin, item) => item;
    ctx.store.onShelf(shelfOf(90, [card("u1", working("uuid-mac"), takenOver(HEX("a"), 50))], { team_board: HEX("7"), host_device: HEX("a") }));
    assert.equal(ctx.saved.length, 0);
    gate.resolve({});
    await settled();
    assert.deepEqual(disk.readDiskPeers()?.seats, { "uuid-mac": "ctl-a" });
  }

  for (const olderPeers of [[studio], [miniPinned]]) {
    const directEnds = new Set();
    for (const steps of orders7(["read", "new", "old"])) {
      const res = await runShelfRosterScenario(t, { steps, olderPeers });
      directEnds.add(JSON.stringify(res));
    }
    assert.equal(directEnds.size, 1, `direct 6 orders: ${[...directEnds].join(" | ")}`);

    for (const reloadReadPending of [false, true]) {
      const reloadedEnds = new Set();
      for (const steps of orders7(["read", "new", "old"])) {
        const res = await runShelfRosterScenario(t, { steps, olderPeers, reloadEach: true, reloadReadPending });
        reloadedEnds.add(JSON.stringify(res));
      }
      assert.equal(reloadedEnds.size, 1, `reloaded 6 orders (pending=${reloadReadPending}): ${[...reloadedEnds].join(" | ")}`);
      assert.deepEqual([...reloadedEnds], [...directEnds], "per-step reload matches direct convergence");
    }
  }

  for (const retried of [false, true]) {
    const batchEnds = new Set();
    for (const batchOrder of ["newFirst", "oldFirst"])
      for (const steps of retried ? [[batchOrder, "read"]] : [["read", batchOrder], [batchOrder, "read"]]) {
        const res = await runShelfRosterScenario(t, { steps, retried, batch: true });
        batchEnds.add(JSON.stringify(res));
      }
    assert.equal(batchEnds.size, 1, `batched retried=${retried}`);
  }
});

test("owner decision: equal-time saved lists disagreeing on one computer keep it offline in both tab save orders while agreed peers stay available and revocation wins (T-1682)", async (t) => {
  t.mock.method(Date, "now", () => 10_000);
  const studioSnap = keptAs7(boardOf([card("u2", working("uuid-studio"), takenOver(HEX("b"), 40))], { host_device: HEX("b") }));
  const miniSnap = keptAs7(boardOf([card("u1", working("uuid-mini"), takenOver(HEX("d"), 50))], { host_device: HEX("d") }));
  const baseline = {
    roster_at: 9_000,
    peers: [
      { ...studioKept, name_at: 9_000, pin_at: 9_000 },
      { ...miniKept, name_at: 9_000, pin_at: 9_000 },
    ],
    boards: {
      [HEX("c")]: { snapshot: studioSnap, at: 9_000 },
      [HEX("9")]: { snapshot: miniSnap, at: 9_000 },
    },
    seats: { "uuid-studio": HEX("c"), "uuid-mini": HEX("9") },
    owners: { u2: HEX("c"), u1: HEX("9") },
  };
  const boardAt10k = {
    savedAt: 10_000,
    snapshot: keptAs7(boardOf([
      card("u1", working("uuid-mini"), takenOver(HEX("d"), 50)),
      card("u2", working("uuid-studio"), takenOver(HEX("b"), 40)),
    ], { team_board: HEX("7"), host_device: HEX("a") })),
  };

  // Tab A sees [Studio, Mini] at 10,000; Tab B sees only [Studio] at 10,000.
  const tabA = clusterStore(t, { kept: structuredClone(baseline), mailPrompts: true });
  const tabB = clusterStore(t, { kept: structuredClone(baseline), mailPrompts: true });
  await settled();
  const team = { team_board: HEX("7"), host_device: HEX("a") };
  tabA.store.onReply(boardOf([card("u-mac", working("uuid-mac"), takenOver(HEX("a"), 60))], { ...team, peer_hosts: [studio, miniPinned] }));
  tabB.store.onReply(boardOf([], { ...team, peer_hosts: [studio] }));
  const recA = structuredClone(tabA.saved.at(-1)[1]);
  const recB = structuredClone(tabB.saved.at(-1)[1]);
  assert.deepEqual([recA.roster_at, recB.roster_at], [10_000, 10_000]);

  const savedOrders = [];
  for (const [first, second] of [[recA, recB], [recB, recA]]) {
    const merged = mergePeerRecords(first, second);
    savedOrders.push(merged);
    // Agreed peer (Studio) stays available; disputed peer (Mini) stays offline;
    // primary session route from Tab A commutes across both save orders!
    assert.deepEqual(merged.peers.map((p) => p.device), [HEX("b")]);
    assert.equal(merged.seats["uuid-mac"], "ctl-a");
    assert.equal(merged.seats["uuid-mini"], undefined);
    assert.equal(merged.boards[HEX("9")], undefined);

    for (const confirmVia of ["shelf", "live"]) {
      const reload = clusterStore(t, { kept: structuredClone(merged), mailPrompts: true, awake: false, open: false });
      t.mock.method(reload.store, "detail", () => {});
      attachMergedPeerStorage(reload, merged, boardAt10k);
      reload.store.openBoard(reload.entry);
      await settled();
      await settled();
      assert.deepEqual(reload.store.clusterKeys, ["ctl-a", HEX("c")], "Studio stays available while Mini stays offline");
      assert.equal(reload.peers.has(HEX("9")), false, "no socket opened to disputed Mini");

      // Studio remains promptable via away-mail; disputed Mini is out of reach.
      const toStudio = queueAwayPrompt(reload, "u2", "still linked");
      assert.deepEqual([toStudio.board, toStudio.envelope.body.session], [HEX("c"), "uuid-studio"]);
      reload.mail.length = 0;
      reload.store.board.selected = "u1";
      reload.store.sync();
      reload.store.entry.draft = "disputed";
      reload.store.submitPrompt();
      assert.equal(reload.mail.filter((f) => f.kind === "deposit").length, 0);
      assert.equal(reload.store.routeOf("u1")?.unreachable, true);

      // An equal-timestamp shelf at 10,000 still keeps Mini offline.
      reload.store.crypto.shelf = (_pin, item) => item;
      reload.store.onShelf(shelfOf(10_000, [], { ...team, peer_hosts: [studio, miniPinned] }));
      await settled();
      assert.deepEqual(reload.store.clusterKeys, ["ctl-a", HEX("c")]);

      // A newer list at > 10,000 (shelf or live) confirms Mini is still linked.
      if (confirmVia === "shelf") {
        reload.store.onShelf(shelfOf(10_001, [], { ...team, peer_hosts: [studio, miniPinned] }));
      } else {
        t.mock.method(Date, "now", () => 10_002);
        reload.base.online = true;
        reload.store.onReply(boardOf([], { ...team, peer_hosts: [studio, miniPinned] }));
        t.mock.method(Date, "now", () => 10_000);
      }
      await settled();
      assert.deepEqual(reload.store.clusterKeys, ["ctl-a", HEX("c"), HEX("9")], `Mini reconnects via ${confirmVia}`);
    }
  }
  assert.deepEqual(savedOrders[0], savedOrders[1], "both tab save orders produce identical persisted records");

  // Explicit revocation wins in every arrival/save order, even over a newer list at 10_005.
  const withMini = { roster_at: 10_000, peers: [{ ...studioKept, name_at: 10_000, pin_at: 10_000 }, { ...miniKept, name_at: 10_000, pin_at: 10_000 }] };
  const revokedMini = { roster_at: 10_000, peers: [{ ...studioKept, name_at: 10_000, pin_at: 10_000 }], revoked: [HEX("d")] };
  const newerConfirm = { roster_at: 10_005, peers: [{ ...studioKept, name_at: 10_005, pin_at: 10_005 }, { ...miniKept, name_at: 10_005, pin_at: 10_005 }] };
  for (const order of orders7([withMini, revokedMini, newerConfirm])) {
    const end = order.reduce(mergePeerRecords);
    assert.deepEqual(end.peers.map((p) => p.device), [HEX("b")]);
    assert.deepEqual(end.revoked, [HEX("d")]);
  }
});

test("replay: same-connection equal-millisecond live updates route to the latest outgoing session and destination after reload (T-1682)", async (t) => {
  t.mock.method(Date, "now", () => 10_000);
  const team = { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] };

  // Case 1: Two live replies on the SAME sibling connection (`Studio`) in the
  // same millisecond (`10_000`), replacing `"winter"` with `"autumn"`
  // (`"winter" > "autumn"` lexicographically).
  {
    const live = clusterStore(t, { mailPrompts: true, open: false });
    t.mock.method(live.store, "detail", () => {});
    const disk = attachMergedPeerStorage(live);
    live.store.openBoard(live.entry);
    await settled();

    live.store.onReply(boardOf([card("u1", null, takenOver(HEX("b"), 50))], team));
    live.peers.get(HEX("c")).online = true;
    live.store.onReply(boardOf([card("u1", working("winter"), takenOver(HEX("b"), 50))], { host_device: HEX("b") }), undefined, undefined, HEX("c"));
    live.store.onReply(boardOf([card("u1", working("autumn"), takenOver(HEX("b"), 50))], { host_device: HEX("b") }), undefined, undefined, HEX("c"));
    await settled();

    const reload = clusterStore(t, { mailPrompts: true, awake: false, open: false });
    t.mock.method(reload.store, "detail", () => {});
    attachMergedPeerStorage(reload, disk.readDiskPeers(), disk.readDiskBoard());
    reload.store.openBoard(reload.entry);
    await settled();
    await settled();

    assert.equal(reload.store.board.tickets.find((x) => x.id === "u1")?.agent?.session, "autumn");
    const sent = queueAwayPrompt(reload, "u1", "after same-ms restart");
    assert.equal(sent.board, HEX("c"), "destination stays Studio");
    assert.equal(sent.envelope.pin.board, HEX("c"));
    assert.equal(sent.envelope.body.session, "autumn", "actual outgoing session is autumn, never winter");
  }

  // Case 2: Ticket moves from `Studio` ("winter") to `MacBook` ("mac-autumn")
  // at equal tenure 50 in the same millisecond (`10_000`), with Studio sending
  // a second empty board on the same connection in that millisecond.
  {
    const live = clusterStore(t, { mailPrompts: true, open: false });
    Object.assign(live.entry, { device: HEX("a"), team: HEX("7") });
    t.mock.method(live.store, "detail", () => {});
    const disk = attachMergedPeerStorage(live);
    live.store.openBoard(live.entry);
    await settled();

    live.store.onReply(boardOf([], team));
    live.peers.get(HEX("c")).online = true;
    live.store.onReply(boardOf([card("u1", working("winter"), takenOver(HEX("b"), 50))], { host_device: HEX("b") }), undefined, undefined, HEX("c"));
    live.store.onReply(boardOf([], { host_device: HEX("b") }), undefined, undefined, HEX("c"));
    live.store.onReply(boardOf([card("u1", working("mac-autumn"), takenOver(HEX("a"), 50))], team));
    await settled();

    const reload = clusterStore(t, { mailPrompts: true, awake: false, open: false });
    Object.assign(reload.entry, { device: HEX("a"), team: HEX("7") });
    t.mock.method(reload.store, "detail", () => {});
    attachMergedPeerStorage(reload, disk.readDiskPeers(), disk.readDiskBoard());
    reload.store.openBoard(reload.entry);
    await settled();
    await settled();

    assert.equal(reload.store.board.tickets.find((x) => x.id === "u1")?.agent?.session, "mac-autumn");
    const sent = queueAwayPrompt(reload, "u1", "after same-ms takeover");
    assert.equal(sent.board, "ctl-a", "destination moved to paired MacBook");
    assert.equal(sent.envelope.pin.board, "ctl-a");
    assert.equal(sent.envelope.body.session, "mac-autumn", "actual outgoing session is mac-autumn");
  }

  // Case 3: Two live rosters on the primary connection in the same millisecond
  // removing a peer persist the removal cleanly across `mergePeerRecords`.
  {
    const live = clusterStore(t, { open: false });
    t.mock.method(live.store, "detail", () => {});
    const disk = attachMergedPeerStorage(live);
    live.store.openBoard(live.entry);
    await settled();
    live.store.onReply(boardOf([], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] }));
    live.store.onReply(boardOf([], { team_board: HEX("7"), host_device: HEX("a") }));
    await settled();
    assert.deepEqual(disk.readDiskPeers()?.peers, []);
  }
});

test("replay: shelf/phone clock skew never reverts a live session, grant or destination after reload (T-1682)", async (t) => {
  const grantOld = HEX("1", 32);
  const grantNew = HEX("2", 32);
  const studioWithGrant = (grant) => ({ ...studio, grant });

  // Direction A: Terminal shelf clocks (`20_000`) run 10s AHEAD of the phone's
  // clock (`10_000`), tested when the live wake-up happens after shelves in the
  // same Store, when an in-flight `readBoard` alone holds the 20,000 watermark,
  // and when an in-flight `readPeers` alone holds the 20,000 watermark.
  for (const raceMode of ["sameStore", "boardPending", "peersPending"]) {
    t.mock.method(Date, "now", () => 10_000);
    const seed = clusterStore(t, { mailPrompts: true, awake: false, open: false });
    Object.assign(seed.entry, { device: HEX("a"), team: HEX("7") });
    t.mock.method(seed.store, "detail", () => {});
    const seedDisk = attachMergedPeerStorage(seed);
    seed.store.openBoard(seed.entry);
    await settled();
    seed.store.crypto.shelf = (_pin, item) => item;

    // Skewed shelves at 20,000: MacBook lists Studio(grantOld) + Mini; Studio
    // runs "shelf-future" on u1; Mini runs "mini-shelf" on u2.
    seed.store.onShelf(shelfOf(20_000, [
      card("u1", null, takenOver(HEX("b"), 50)),
      card("u2", null, takenOver(HEX("d"), 50)),
    ], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studioWithGrant(grantOld), miniPinned] }));
    await settled();
    seed.store.onShelf(shelfOf(20_000, [card("u1", working("shelf-future"), takenOver(HEX("b"), 50))], { host_device: HEX("b") }), HEX("c"));
    seed.store.onShelf(shelfOf(20_000, [card("u2", working("mini-shelf"), takenOver(HEX("d"), 50))], { host_device: HEX("d") }), HEX("9"));
    await settled();

    let active = seed;
    let activeDisk = seedDisk;
    let boardGate = null;
    let peersGate = null;
    const savedPeersForRace = raceMode === "boardPending" ? { peers: [studioKept] } : seedDisk.readDiskPeers();
    const savedBoardForRace = raceMode === "peersPending" ? undefined : seedDisk.readDiskBoard();

    if (raceMode !== "sameStore") {
      active = clusterStore(t, { mailPrompts: true, awake: true, open: false });
      Object.assign(active.entry, { device: HEX("a"), team: HEX("7") });
      t.mock.method(active.store, "detail", () => {});
      activeDisk = attachMergedPeerStorage(active, savedPeersForRace, savedBoardForRace);
      boardGate = Promise.withResolvers();
      peersGate = Promise.withResolvers();
      active.store.storage.readBoard = () => boardGate.promise;
      active.store.storage.readPeers = () => peersGate.promise;
      active.store.openBoard(active.entry);
      await settled();
    } else {
      active.base.online = true;
    }

    // At phone Date.now() === 10_000 (< 20_000!), MacBook and Studio wake LIVE:
    // Mini is unlinked, Studio rotated to grantNew with session "studio-live"
    // on u1, and MacBook took over u2 at equal tenure 50 with "mac-live".
    active.store.onReply(boardOf([
      card("u1", null, takenOver(HEX("b"), 50)),
      card("u2", working("mac-live"), takenOver(HEX("a"), 50)),
    ], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studioWithGrant(grantNew)] }));
    active.peers.get(HEX("c")).online = true;
    active.store.onReply(boardOf([
      card("u1", working("studio-live"), takenOver(HEX("b"), 50)),
    ], { host_device: HEX("b") }), undefined, undefined, HEX("c"));

    if (raceMode !== "sameStore") {
      boardGate.resolve(savedBoardForRace);
      peersGate.resolve(savedPeersForRace);
    }
    await settled();
    await settled();

    // Reload offline from the actual persisted `board:ctl-a` and `peers:ctl-a`.
    const reload = clusterStore(t, { mailPrompts: true, awake: false, open: false });
    Object.assign(reload.entry, { device: HEX("a"), team: HEX("7") });
    t.mock.method(reload.store, "detail", () => {});
    attachMergedPeerStorage(reload, activeDisk.readDiskPeers(), activeDisk.readDiskBoard());
    reload.store.openBoard(reload.entry);
    await settled();
    await settled();

    // Even if the relay replays the pre-live 20,000 shelf on reload, the bumped
    // `roster_at` (> 20,000) rejects it so Mini and grantOld stay gone.
    reload.store.crypto.shelf = (_pin, item) => item;
    reload.store.onShelf(shelfOf(20_000, [
      card("u1", null, takenOver(HEX("b"), 50)),
      card("u2", null, takenOver(HEX("d"), 50)),
    ], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studioWithGrant(grantOld), miniPinned] }));
    await settled();

    assert.deepEqual(reload.store.clusterKeys, ["ctl-a", HEX("c")], `Mini stays omitted (race=${raceMode})`);
    const sentU1 = queueAwayPrompt(reload, "u1", "to live studio");
    assert.equal(sentU1.board, HEX("c"));
    assert.equal(sentU1.envelope.pin.grant, grantNew, `sealed with rotated grantNew (race=${raceMode})`);
    assert.equal(sentU1.envelope.body.session, "studio-live", `outgoing session is studio-live (race=${raceMode})`);

    const sentU2 = queueAwayPrompt(reload, "u2", "to live mac");
    assert.equal(sentU2.board, "ctl-a");
    assert.equal(sentU2.envelope.pin.board, "ctl-a");
    assert.equal(sentU2.envelope.body.session, "mac-live", `outgoing session is mac-live (race=${raceMode})`);
  }

  // Direction B: Phone clock (`20_000`) runs ahead of asleep sibling Studio's
  // shelf clock (`12_000`): Studio's shelf still supplies its seat and routes
  // cleanly across reload.
  {
    t.mock.method(Date, "now", () => 20_000);
    const live = clusterStore(t, { mailPrompts: true, open: false });
    Object.assign(live.entry, { device: HEX("a"), team: HEX("7") });
    t.mock.method(live.store, "detail", () => {});
    const liveDisk = attachMergedPeerStorage(live);
    live.store.openBoard(live.entry);
    await settled();
    live.store.onReply(boardOf([card("u1", null, takenOver(HEX("b"), 50))], {
      team_board: HEX("7"),
      host_device: HEX("a"),
      peer_hosts: [studio],
    }));
    await settled();

    const away1 = clusterStore(t, { mailPrompts: true, awake: false, open: false });
    Object.assign(away1.entry, { device: HEX("a"), team: HEX("7") });
    t.mock.method(away1.store, "detail", () => {});
    const away1Disk = attachMergedPeerStorage(away1, liveDisk.readDiskPeers(), liveDisk.readDiskBoard());
    away1.store.openBoard(away1.entry);
    await settled();
    await settled();
    away1.store.crypto.shelf = (_pin, item) => item;
    away1.store.onShelf(shelfOf(12_000, [card("u1", working("studio-skewed"), takenOver(HEX("b"), 50))], { host_device: HEX("b") }), HEX("c"));
    await settled();

    const away2 = clusterStore(t, { mailPrompts: true, awake: false, open: false });
    Object.assign(away2.entry, { device: HEX("a"), team: HEX("7") });
    t.mock.method(away2.store, "detail", () => {});
    attachMergedPeerStorage(away2, away1Disk.readDiskPeers(), away1Disk.readDiskBoard());
    away2.store.openBoard(away2.entry);
    await settled();
    await settled();

    const sent = queueAwayPrompt(away2, "u1", "to skewed studio");
    assert.equal(sent.board, HEX("c"));
    assert.equal(sent.envelope.body.session, "studio-skewed");
  }
});

test("R2 #2 & #3: named-unpinned sibling learns older shelf pin in all 6 orders; newer shelf rotates sibling grant across reload (T-1682)", async (t) => {
  const miniUnpinned = { device: HEX("d"), name: "Mini" };
  const miniBoard = boardOf([card("u1", working("uuid-mini"), takenOver(HEX("d"), 50))], { host_device: HEX("d") });
  for (const revoked of [false, true]) {
    const ends = new Set();
    for (const steps of orders7(["read", "bare90", "pin70"])) {
      const kept = { peers: [studioKept, miniUnpinned], ...(revoked && { revoked: [HEX("d")] }) };
      const ctx = clusterStore(t, { mailPrompts: true, awake: false, kept, open: false });
      t.mock.method(ctx.store, "detail", () => {});
      const disk = attachMergedPeerStorage(ctx, kept);
      const gate = Promise.withResolvers();
      ctx.store.storage.readPeers = () => gate.promise;
      ctx.store.openBoard(ctx.entry);
      await settled();
      ctx.store.crypto.shelf = (_pin, item) => item;

      const bare90 = { kind: "board", at: 90, board: boardOf([card("u1", null, takenOver(HEX("d"), 50))], { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook" }) };
      const pin70 = { kind: "board", at: 70, board: boardOf([card("u1", null, takenOver(HEX("d"), 50))], { team_board: HEX("7"), host_device: HEX("a"), host_name: "OldMac", peer_hosts: [studio, miniPinned] }) };

      for (const step of steps) {
        if (step === "read") gate.resolve(structuredClone(kept));
        else ctx.store.onShelf([step === "bare90" ? bare90 : pin70]);
        await settled();
      }
      await settled();

      if (revoked) {
        assert.equal(ctx.store.cluster.size, 2);
        assert.equal(ctx.store.routeOf("u1")?.unreachable, true);
        assert.deepEqual(disk.readDiskPeers()?.peers?.map((p) => p.device), [HEX("b")]);
      } else {
        assert.equal(ctx.store.cluster.size, 3);
        assert.equal(ctx.store.active.hostName, "MacBook");
        assert.equal(ctx.store.routeOf("u1")?.key, HEX("9"));
        ends.add(JSON.stringify(disk.readDiskPeers()?.peers));
        ctx.store.onShelf([{ kind: "board", at: 85, board: miniBoard }], HEX("9"));
        await settled();
        const sent = queueAwayPrompt(ctx, "u1");
        assert.deepEqual([sent.board, sent.envelope.body.session], [HEX("9"), "uuid-mini"]);
      }
    }
    if (!revoked) assert.equal(ends.size, 1);
  }

  // Grant rotation: newer shelf replaces grantOld with grantNew, reconnects the
  // peer socket with grantNew, and survives reload against older/unpinned shelves.
  const grantOld = HEX("1", 32);
  const grantNew = HEX("2", 32);
  const studioPeer = (grant) => ({ ...studio, grant });
  const studioSavedOld = { ...studioKept, pin: { ...studioKept.pin, grant: grantOld } };
  for (const order of [["new90", "old70"], ["old70", "new90"]]) {
    const ctx = clusterStore(t, { mailPrompts: true, awake: false, open: false });
    t.mock.method(ctx.store, "detail", () => {});
    const disk = attachMergedPeerStorage(ctx, { peers: [studioSavedOld] });
    ctx.store.openBoard(ctx.entry);
    await settled();
    ctx.store.crypto.shelf = (_pin, item) => item;

    const s70 = shelfOf(70, [], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studioPeer(grantOld)] });
    const s90 = shelfOf(90, [], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studioPeer(grantNew)] });
    for (const step of order) {
      ctx.store.onShelf(step === "new90" ? s90 : s70);
      await settled();
    }
    ctx.store.onShelf(shelfOf(95, [], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [{ device: HEX("b"), display_name: "Studio" }] }));
    await settled();

    assert.equal(ctx.store.sealPin(HEX("c")).grant, grantNew);
    assert.equal(ctx.store.cluster.host(HEX("c")).conn.connects.at(-1).pin.grant, grantNew);

    const reloaded = clusterStore(t, { mailPrompts: true, awake: false, open: false });
    t.mock.method(reloaded.store, "detail", () => {});
    attachMergedPeerStorage(reloaded, disk.readDiskPeers(), disk.readDiskBoard());
    reloaded.store.openBoard(reloaded.entry);
    await settled();
    reloaded.store.crypto.shelf = (_pin, item) => item;
    reloaded.store.onShelf(s70);
    await settled();
    assert.equal(reloaded.store.sealPin(HEX("c")).grant, grantNew);
  }
});

test("R3 & R4: live roster cut L persists across reload, accepts post-L shelves in any order, and blocks L-1 grants, omitted peers and stale peer_hosts hints (T-1682)", async (t) => {
  t.mock.method(Date, "now", () => 10_000);

  // 1. Live empty roster while `readPeers` is pending overwrites stale saved peers,
  // and after reload rejects `L-1` shelves (including stale `Mini.tickets` hints on
  // a local legacy card) while still accepting `L+1`.
  for (const reloadPending of [false, true]) {
    const live = clusterStore(t, { mailPrompts: true, awake: false, open: false });
    Object.assign(live.entry, { device: HEX("a"), team: HEX("7") });
    t.mock.method(live.store, "detail", () => {});
    const liveDisk = attachMergedPeerStorage(live, { peers: [studioKept, miniKept] });
    const pending = Promise.withResolvers();
    live.store.storage.readPeers = () => pending.promise;
    live.store.openBoard(live.entry);
    await settled();

    live.base.online = true;
    live.store.onReply(boardOf([card("u1", working("s-local"))], { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook" }));
    assert.equal(live.saved.length, 0);
    pending.resolve({ peers: [studioKept, miniKept] });
    await settled();

    const L = live.store.cluster.host("ctl-a").at;
    assert.deepEqual(liveDisk.readDiskPeers()?.peers, []);
    assert.equal(liveDisk.readDiskPeers()?.roster_at, L);

    const reload = clusterStore(t, { mailPrompts: true, awake: false, open: false });
    Object.assign(reload.entry, { device: HEX("a"), team: HEX("7") });
    t.mock.method(reload.store, "detail", () => {});
    attachMergedPeerStorage(reload, liveDisk.readDiskPeers(), liveDisk.readDiskBoard());
    const gate = Promise.withResolvers();
    if (reloadPending) reload.store.storage.readPeers = () => gate.promise;
    reload.store.openBoard(reload.entry);
    await settled();
    await settled();
    reload.store.crypto.shelf = (_pin, item) => item;

    reload.store.onShelf(shelfOf(L - 1, [card("u1", null)], {
      team_board: HEX("7"),
      host_device: HEX("a"),
      peer_hosts: [{ ...miniPinned, tickets: ["u1"] }, studio],
    }));
    if (reloadPending) gate.resolve(liveDisk.readDiskPeers());
    await settled();
    await settled();

    assert.equal(reload.store.cluster.size, 1);
    assert.deepEqual(reload.store.peerLists.get("ctl-a"), []);
    const sent = queueAwayPrompt(reload, "u1", "local legacy session");
    assert.deepEqual([sent.board, sent.envelope.body.session], ["ctl-a", "s-local"]);
    assert.ok(!reload.said.some((s) => /Out of reach/i.test(s)));

    reload.store.onShelf(shelfOf(L + 1, [card("u1", working("s-local"))], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio] }));
    await settled();
    assert.equal(reload.store.cluster.size, 2);
  }

  // 2. Post-L shelves (L+10 with Mini pin, L+20 bare) converge in all delivery
  // orders both after disconnect and after reload; legacy confirmed grant G2 at
  // L rejects G1 at L-1 after reload; failed re-open keeps in-memory `roster_at`.
  const G1 = HEX("1", 32);
  const G2 = HEX("2", 32);
  const miniUnpinned = { device: HEX("d"), display_name: "Mini" };
  const ends = new Set();
  for (const reloadAfterLive of [false, true]) {
    for (const pattern of ["10_20", "20_10", "batch10_20", "batch20_10"]) {
      const live = clusterStore(t, { mailPrompts: true, open: false });
      t.mock.method(live.store, "detail", () => {});
      const disk = attachMergedPeerStorage(live, { peers: [{ device: HEX("b"), name: "Studio", pin: { ...studioKept.pin, grant: G2 } }] });
      live.store.openBoard(live.entry);
      await settled();
      live.store.onReply(boardOf([card("u1", null, takenOver(HEX("d"), 50))], {
        team_board: HEX("7"),
        host_device: HEX("a"),
        host_name: "MacLive",
        peer_hosts: [{ ...studio, grant: G2 }, miniUnpinned],
      }));
      await settled();
      const L = live.store.cluster.host("ctl-a").at;

      let target = live;
      let targetDisk = disk;
      if (reloadAfterLive) {
        target = clusterStore(t, { mailPrompts: true, awake: false, open: false });
        t.mock.method(target.store, "detail", () => {});
        targetDisk = attachMergedPeerStorage(target, disk.readDiskPeers(), disk.readDiskBoard());
        target.store.openBoard(target.entry);
        await settled();
        await settled();
      } else {
        target.base.online = false;
        target.store.onBaseLost();
      }
      target.store.crypto.shelf = (_pin, item) => item;
      target.store.onShelf(shelfOf(L - 1, [], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [{ ...studio, grant: G1 }] }));
      await settled();
      assert.equal(target.store.sealPin(HEX("c"))?.grant, G2);

      const s10 = shelfOf(L + 10, [card("u1", null, takenOver(HEX("d"), 50))], { team_board: HEX("7"), host_device: HEX("a"), host_name: "Mac10", peer_hosts: [{ ...studio, grant: G2 }, miniPinned] })[0];
      const s20 = shelfOf(L + 20, [card("u1", null, takenOver(HEX("d"), 50))], { team_board: HEX("7"), host_device: HEX("a"), host_name: "Mac20" })[0];
      const batches = pattern === "10_20" ? [[s10], [s20]]
        : pattern === "20_10" ? [[s20], [s10]]
        : pattern === "batch10_20" ? [[s10, s20]]
        : [[s20, s10]];
      for (const b of batches) {
        target.store.onShelf(b);
        await settled();
      }
      assert.equal(target.store.cluster.size, 3);
      assert.equal(target.store.active.hostName, "Mac20");
      assert.equal(target.store.sealPin(HEX("c"))?.grant, G2);
      ends.add(JSON.stringify(targetDisk.readDiskPeers()?.peers));
    }
  }
  assert.equal(ends.size, 1);

  // Re-opening a board when `readPeers` fails still retains `peerRosterAt` against L-1.
  {
    const live = clusterStore(t, { open: false });
    t.mock.method(live.store, "detail", () => {});
    attachMergedPeerStorage(live, {});
    live.store.openBoard(live.entry);
    await settled();
    live.store.onReply(boardOf([], { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacLive" }));
    const L = live.store.cluster.host("ctl-a").at;
    live.base.online = false;
    live.store.onBaseLost();
    live.store.storage.readPeers = async () => { throw new Error("io"); };
    live.store.openCluster(live.entry);
    await settled();
    live.store.crypto.shelf = (_pin, item) => item;
    live.store.onShelf(shelfOf(L - 1, [], { team_board: HEX("7"), host_device: HEX("a"), host_name: "OldMac", peer_hosts: [studio] }));
    assert.equal(live.entry.hostName, "MacLive");
    assert.equal(live.store.cluster.size, 1);
  }
});

test("delayed roster reads stay isolated across board switches, reopenings and revoked pairings (T-1682)", async (t) => {
  // Delayed read finishes after switching to another board: writes only its own key.
  {
    const ctx = clusterStore(t, { open: false, awake: false });
    t.mock.method(ctx.store, "detail", () => {});
    ctx.store.storage.readBoard = async () => undefined;
    ctx.store.crypto.shelf = (_pin, item) => item;
    const gate = Promise.withResolvers();
    ctx.store.storage.readPeers = async (id) => (id === ctx.entry.pin.board ? gate.promise : {});
    const other = { pin: { board: "other", relay: ctx.entry.pin.relay }, title: "Other" };
    ctx.store.identity.boards.push(other);
    ctx.store.openBoard(ctx.entry);
    ctx.store.onShelf(shelfOf(70, [], { team_board: HEX("7"), host_device: HEX("a"), peer_hosts: [studio, miniPinned] }));
    assert.equal(ctx.peers.size, 0);
    ctx.store.openBoard(other);
    gate.resolve({ peers: [studioKept], revoked: [HEX("d")] });
    await settled();
    assert.deepEqual(ctx.store.clusterKeys, ["other"]);
    const written = ctx.saved.find(([id]) => id === ctx.entry.pin.board)?.[1];
    assert.deepEqual(written?.peers.map((p) => p.device), [HEX("b")]);
    assert.deepEqual(written?.revoked, [HEX("d")]);
  }

  // Revoking a pairing before its readPeers settles drops the late result cleanly.
  {
    const ctx = clusterStore(t, { open: false, awake: false });
    t.mock.method(ctx.store, "detail", () => {});
    const gate = Promise.withResolvers();
    ctx.store.storage.readBoard = async () => undefined;
    ctx.store.storage.readPeers = () => gate.promise;
    ctx.store.openBoard(ctx.entry);
    ctx.store.persistPeers();
    await ctx.store.onState("revoked", "Revoked");
    gate.resolve({ peers: [studioKept] });
    await settled();
    assert.equal(ctx.peers.size, 0);
    assert.equal(ctx.saved.length, 0);
    assert.equal(ctx.store.peerLists.has(ctx.entry.pin.board), false);
  }
});

test("semilattice laws: mergePeers, joinRosters and mergePeerRecords are associative, commutative and idempotent across all triples (T-1682)", () => {
  // Transitive `samePeer` bridge across device and control board in all 6 orders.
  const bridgeA = [{ device: HEX("b"), name: "Studio A", name_at: 70, pin: studioKept.pin, pin_at: 70 }];
  const bridgeB = [{ device: HEX("e"), name: "Studio B", name_at: 80, pin: studioKept.pin, pin_at: 80 }];
  const bridgeC = [{ device: HEX("e"), name: "Studio C", name_at: 90 }];
  const bridgeEnds = new Set();
  for (const [x, y, z] of orders7([bridgeA, bridgeB, bridgeC])) {
    const left = mergePeers(mergePeers(x, y), z);
    const right = mergePeers(x, mergePeers(y, z));
    assert.deepEqual(left, right);
    assert.deepEqual(mergePeers(left, left), left);
    bridgeEnds.add(JSON.stringify(left));
  }
  assert.equal(bridgeEnds.size, 1);

  // `afterRosterCut` & `joinRosters` across equal-cut disagreements, post-cut
  // unnamed/named/pinned sightings and older cuts in all 6 orders and groupings.
  assert.deepEqual(afterRosterCut([{ ...studioKept, pin_at: 60, name_at: 70, seen_at: 110 }], 100), [
    { device: studioKept.device, name: "Another computer", seen_at: 110 },
  ]);
  const rosterSamples = [
    { roster_at: 100, peers: [{ ...studioKept, name: "Old", name_at: 100, pin_at: 100 }, { ...miniKept, name_at: 100, pin_at: 100 }] },
    { roster_at: 100, peers: [{ ...studioKept, name: "Old", name_at: 100, pin_at: 100 }] },
    { host_at: 115, peers: [{ device: mini.device, name: "Mini Renamed", name_at: 110 }] },
    { roster_at: 60, peers: [{ ...miniKept, pin_at: 60, seen_at: 120 }] },
  ];
  for (let i = 0; i < rosterSamples.length; i++)
    for (let j = i; j < rosterSamples.length; j++)
      for (let k = j; k < rosterSamples.length; k++) {
        const [a, b, c] = [rosterSamples[i], rosterSamples[j], rosterSamples[k]];
        assert.deepEqual(joinRosters(a, a), joinRosters(a, { peers: [] }));
        assert.deepEqual(joinRosters(a, b), joinRosters(b, a));
        assert.deepEqual(joinRosters(joinRosters(a, b), c), joinRosters(a, joinRosters(b, c)));
      }

  // `mergePeerRecords` across concurrent sibling boards, Newer primary takeovers,
  // equal-time cuts and revocations.
  const hostSnap = (at, session) => ({ at, snapshot: boardOf(session ? [card("t", working(session))] : []) });
  const studioKey = studioKept.pin.board;
  const miniKey = miniKept.pin.board;
  const recordSamples = [
    {
      roster_at: 100,
      peers: [{ ...studioKept, name_at: 100, pin_at: 100 }, { ...miniKept, name_at: 100, pin_at: 100 }],
      boards: { [studioKey]: hostSnap(300, "s-new"), [miniKey]: hostSnap(100, "m-old") },
      seats: { "s-new": studioKey, "m-old": miniKey, "mac-s": "ctl-a" },
      owners: { tStudio: studioKey, tMoved: studioKey },
    },
    {
      roster_at: 100,
      peers: [{ ...studioKept, name_at: 100, pin_at: 100 }],
      boards: { [studioKey]: hostSnap(150, "s-old") },
      seats: { "s-old": studioKey },
      owners: { tStudio: studioKey },
    },
    {
      roster_at: 110,
      peers: [{ ...studioKept, name_at: 110, pin_at: 110 }, { ...miniKept, name_at: 110, pin_at: 110 }],
      boards: { [studioKey]: hostSnap(300, "s-new"), [miniKey]: hostSnap(250, "m-new") },
      seats: { "s-new": studioKey, "m-new": miniKey, "mac-new": "ctl-a" },
      owners: { tStudio: studioKey, tMini: miniKey, tMoved: "ctl-a" },
    },
    {
      roster_at: 90,
      peers: [studioKept],
      revoked: [miniKey],
    },
  ];
  for (let i = 0; i < recordSamples.length; i++)
    for (let j = i; j < recordSamples.length; j++)
      for (let k = j; k < recordSamples.length; k++) {
        const [a, b, c] = [recordSamples[i], recordSamples[j], recordSamples[k]];
        assert.deepEqual(mergePeerRecords(a, a), a.revoked ? mergePeerRecords(a, a) : a);
        assert.deepEqual(mergePeerRecords(a, b), mergePeerRecords(b, a));
        assert.deepEqual(mergePeerRecords(mergePeerRecords(a, b), c), mergePeerRecords(a, mergePeerRecords(b, c)));
      }
  // Verify newer primary takeover (`tMoved: "ctl-a"` at 110) supersedes `tMoved: studioKey` at 100 even with identical Studio@300 board.
  const mergedTakeover = mergePeerRecords(recordSamples[0], recordSamples[2]);
  assert.equal(mergedTakeover.owners.tMoved, "ctl-a");
  assert.deepEqual(mergedTakeover.boards, { [studioKey]: hostSnap(300, "s-new"), [miniKey]: hostSnap(250, "m-new") });
  assert.deepEqual(mergedTakeover.seats, { "m-new": miniKey, "mac-new": "ctl-a", "s-new": studioKey });
});

test("a sheet of plain lines is decided whole: one note goes with either answer, Approve sends every key and stays off when blocked (T-1836)", () => {
  const { store } = handStore();
  const requests = [];
  const holder = {
    key: "holder",
    online: true,
    features: ["proposal", "hand_decision_v1", "hand_answers_v2", "proposal_decisions_v1"],
    request(body, reply, operation) { requests.push({ body, reply, operation }); return requests.length; },
  };
  const hand = { id: "p1", session: "crown-s", asker: "claude", kind: "proposal", setup: true, revision: 1, status: "open", waits: true };
  const ticket = { id: "t-crown", key: "T-1", crown: true, agent: { session: "crown-s", provider: "claude", state: "idle" }, hand_board: "holder", person_hands: [hand] };
  const board = new BoardState("t-crown");
  board.update({ columns: ["TODO", "DONE"], tickets: [ticket] });
  Object.assign(store, {
    live: true, active: { pin: { board: "seat", grant: "g1" } }, board,
    handDrafts: new Map(),
    sessions: { entries: new Map() }, proposals: new Map(), proposalLoading: new Map(), proposalActions: new Map(),
    via: () => holder, keyOf: (c) => c.key, refresh() {}, loadNotes() {}, visitHands() {},
  });
  const sheet = (blocked) => ({
    reason: "Set up QA", count: 2, digest: "dig-1", keep: ["col:QA", "doc:board"], review_stamp: "stamp-1",
    can_decide: true, can_clarify: false, arms: false, counts: { applied: 2, skipped: 0, held: 0, refused: 0 }, impacts: [],
    lines: [{ what: "New column QA", after: "between REVIEW and DONE" }, { what: "claude's rules for this board", after: "CROWN.md ∙ 9 lines added", diff: [] }],
    ...(blocked && { blocked: "The board changed since claude proposed this." }),
    groups: [{ head: "New column QA", rows: [] }],
  });
  store.openProposal(ticket, "p1");
  requests[0].reply({ result: "proposal", ticket: ticket.id, hand: "p1", revision: 1, sheet: sheet(true) });
  assert.equal(store.proposalPlain(store.proposalShown.read.sheet), true);
  assert.equal(store.proposalPlain({ groups: [{ head: "x", rows: [] }] }), true, "an older host's sheet reads as lines too");
  store.setProposalNote("apply", "Not this week");
  store.submitProposalApply();
  assert.equal(requests.length, 1, "a blocked sheet sends no Approve");
  store.submitProposalReject();
  assert.equal(requests[1].body.op, "reject_proposal");
  assert.equal(requests[1].body.note, "Not this week", "the one note goes with Reject");
  const rejected = requests[1];
  assert.ok(rejected.operation);
  assert.equal(rejected.operation, rejected.body.operation);
  rejected.reply({ result: "rejected", message: "offline" });
  store.submitProposalReject();
  assert.notEqual(requests.at(-1).operation, rejected.operation);
  requests.at(-1).reply({ result: "rejected", message: "offline" });

  assert.equal(store.isProposalLineShown(store.proposalShown, 1), false);
  store.toggleProposalLine(1);
  assert.equal(store.isProposalLineShown(store.proposalShown, 1), true, "Show opens a long diff");
  store.toggleProposalLine(1);
  assert.equal(store.isProposalLineShown(store.proposalShown, 1), false);

  store.proposals.get("seat:p1").sheet = sheet(false);
  store.submitProposalApply();
  const apply = requests.at(-1).body;
  assert.equal(apply.op, "apply_proposal", "one press approves");
  assert.deepEqual(apply.keep, ["col:QA", "doc:board"]);
  assert.equal(apply.note, "Not this week");
  store.lostHandDrafts();
  store.proposalShown.read.sheet.can_clarify = true;
  store.setProposalClarify("Why?\r\nNow?");
  store.sendProposalClarify();
  const clarify = requests.at(-1);
  assert.equal(clarify.body.op, "answer_hand");
  assert.ok(clarify.operation);
  assert.equal(clarify.operation, clarify.body.operation);
  assert.notEqual(clarify.operation, apply.operation);
  store.lostHandDrafts();
  store.setProposalClarify("Why?\nNow?");
  store.sendProposalClarify();
  assert.equal(requests.at(-1).operation, clarify.operation);
  store.lostHandDrafts();
  store.setProposalClarify("Why now?");
  store.sendProposalClarify();
  assert.notEqual(requests.at(-1).operation, clarify.operation);
});

test("a proposal's chat card and its sheet share one draft and one send (T-2138)", () => {
  const { store } = handStore();
  const requests = [];
  const holder = {
    key: "holder",
    online: true,
    features: ["proposal", "hand_decision_v1", "hand_answers_v2", "proposal_decisions_v1"],
    request(body, reply, operation) { requests.push({ body, reply, operation }); return requests.length; },
  };
  const hand = { id: "p1", session: "crown-s", asker: "claude", kind: "proposal", setup: true, revision: 1, status: "open", waits: true };
  const ticket = { id: "t-crown", key: "T-1", crown: true, agent: { session: "crown-s", provider: "claude", state: "idle" }, hand_board: "holder", person_hands: [hand] };
  const board = new BoardState("t-crown");
  board.update({ columns: ["TODO", "DONE"], tickets: [ticket] });
  Object.assign(store, {
    live: true, active: { pin: { board: "seat", grant: "g1" } }, board, liveFeatures: holder.features,
    handDrafts: new Map(),
    sessions: { entries: new Map() }, proposals: new Map(), proposalLoading: new Map(), proposalActions: new Map(),
    via: () => holder, keyOf: (c) => c.key, refresh() {}, loadNotes() {}, visitHands() {},
  });
  const sheet = {
    reason: "Set up QA", count: 1, digest: "dig-1", keep: ["tag:2:QA"], review_stamp: "stamp-1", can_decide: true, can_clarify: true,
    arms: false, counts: { applied: 1, skipped: 0, held: 0, refused: 0 }, impacts: [], groups: [], lines: [{ what: "New tag QA", after: "in group 2" }],
  };
  store.loadProposal(ticket, "p1");
  requests[0].reply({ result: "proposal", ticket: ticket.id, hand: "p1", revision: 1, sheet });
  assert.equal(store.proposalOpen, undefined, "the card opens no sheet");
  const open = store.proposalCard(ticket, "p1", true);
  assert.equal(store.proposalCard(ticket, "p1", true), open, "one draft a hand");
  store.setProposalNote("apply", "Start today", open);
  store.openProposal(ticket, "p1");
  assert.equal(store.proposalOpen, open, "the sheet over a card holds the card's note");
  requests.at(-1).reply({ result: "proposal", ticket: ticket.id, hand: "p1", revision: 1, sheet });
  store.closeProposal();

  const sent = () => requests.filter((r) => r.body.op === "apply_proposal");
  store.submitProposalApply(open);
  store.submitProposalApply(open);
  store.submitProposalReject(open);
  assert.equal(sent().length, 1, "one answer on its way");
  assert.equal(requests.filter((r) => r.body.op === "reject_proposal").length, 0);
  assert.deepEqual([sent()[0].body.note, sent()[0].body.digest, sent()[0].body.review_stamp], ["Start today", "dig-1", "stamp-1"]);
  sent()[0].reply({ result: "rejected", message: "columns.toml changed on disk" });
  assert.equal(open.pending, null);
  assert.equal(open.error, "columns.toml changed on disk", "the card says why, with no sheet up");
  assert.equal(store.proposalCard(ticket, "p1"), open);

  store.submitProposalApply(open);
  store.lostHandDrafts("another computer");
  assert.equal(open.pending, "apply", "another computer's drop is not this one's");
  store.lostHandDrafts("holder");
  assert.equal(open.pending, null);
  assert.match(open.error, /Connection dropped/);
  store.live = false;
  assert.equal(store.drawsProposalAnswers(ticket, sheet), true, "a card that was read keeps its answers, off");
  store.submitProposalApply(open);
  assert.equal(sent().length, 2, "and nothing is sent with no connection");
  store.live = true;
  assert.equal(store.drawsProposalAnswers(ticket, { ...sheet, can_decide: false }), false, "another computer's is read only");

  store.submitProposalApply(open);
  sent().at(-1).reply({ result: "hand_decision", hand: "p1", operation: sent().at(-1).body.operation, summary: { ...hand, status: "delivered", waits: false } });
  assert.equal(store.proposalCard(ticket, "p1"), undefined, "taken, the draft goes");
});

test("an older host's groups read as plain lines, decided whole, and Show pages a diff the answer cut (T-1836 review)", () => {
  const { store } = handStore();
  const requests = [];
  const holder = {
    key: "holder",
    online: true,
    features: ["proposal", "hand_decision_v1", "hand_answers_v2", "proposal_decisions_v1"],
    request(body, reply) { requests.push({ body, reply }); return requests.length; },
  };
  const hand = { id: "p1", session: "crown-s", asker: "claude", kind: "proposal", setup: true, revision: 1, status: "open", waits: true };
  const ticket = { id: "t-crown", key: "T-1", crown: true, agent: { session: "crown-s", provider: "claude", state: "idle" }, hand_board: "holder", person_hands: [hand] };
  const board = new BoardState("t-crown");
  board.update({ columns: ["TODO", "DONE"], tickets: [ticket] });
  Object.assign(store, {
    live: true, active: { pin: { board: "seat", grant: "g1" } }, board,
    handDrafts: new Map(),
    sessions: { entries: new Map() }, proposals: new Map(), proposalLoading: new Map(), proposalActions: new Map(),
    via: () => holder, keyOf: (c) => c.key, refresh() {}, loadNotes() {}, visitHands() {},
  });
  // A sheet from before T-1836: groups, skips on the board, a question back, an armed Apply.
  const older = (skipped) => ({
    reason: "Set up QA", count: 3, digest: "dig-1", keep: ["c0", "c1", "d2"], review_stamp: "stamp-1",
    can_decide: true, can_clarify: true, arms: true, impacts: ["acts by itself"], skipped,
    counts: { applied: 3, skipped: skipped.length, held: 0, refused: 0 },
    groups: [
      { head: "New column QA ∙ after REVIEW ∙ 2 settings", rows: [
        { key: "c0", label: "New column", after: "QA", tick: "kept" },
        { key: "c1", label: "Auto merge", before: "off", after: "auto-merge", tick: "kept" }] },
      { head: "Board CROWN.md ∙ +3 lines", doc: "crown:board", doc_rev: "rev-1", diff_total: 3,
        diff: [{ mark: "+", text: "a" }, { mark: "+", text: "b" }, { mark: "+", text: "c" }],
        rows: [{ key: "d2", label: "Board CROWN.md", tick: "kept" }] },
    ],
  });
  store.openProposal(ticket, "p1");
  requests[0].reply({ result: "proposal", ticket: ticket.id, hand: "p1", revision: 1, sheet: older(["c1"]) });
  const sheet = store.proposalShown.read.sheet;
  assert.equal(store.proposalPlain(sheet), true, "never the old Skip/Clarify sheet");
  const lines = store.proposalLines(sheet);
  assert.deepEqual(lines.map((l) => [l.what, !!l.indent]), [
    ["New column QA ∙ after REVIEW ∙ 2 settings", false], ["New column", true], ["Auto merge", true],
    ["Board CROWN.md ∙ +3 lines", false],
  ]);
  assert.equal(lines[3].diff.length, 3, "the diff Approve writes is drawn");
  assert.match(store.proposalBlocked(sheet), /skipped on the board/, "an old host's skips stop a whole Approve");
  store.submitProposalApply();
  assert.equal(requests.length, 1, "nothing sent over a skip");
  store.proposals.get("seat:p1").sheet = older([]);
  assert.equal(store.proposalBlocked(store.proposalShown.read.sheet), null);
  store.submitProposalApply();
  const apply = requests.at(-1).body;
  assert.equal(apply.op, "apply_proposal", "one press, no armed second step");
  assert.deepEqual(apply.keep, ["c0", "c1", "d2"], "every change");
  requests.at(-1).reply({ result: "rejected", message: "offline" });

  // A new host's line whose diff the 48 KiB answer cut: Show reads the rest.
  const cut = {
    reason: "Rules", count: 1, digest: "dig-2", keep: ["d0"], review_stamp: "stamp-2", can_decide: true, arms: false,
    counts: { applied: 1, skipped: 0, held: 0, refused: 0 }, diff_truncated: true, groups: [],
    lines: [{ what: "claude's rules for this board", after: "CROWN.md ∙ 20 lines added", key: "d0", doc_rev: "rev-2",
      diff_total: 20, diff: Array.from({ length: 10 }, (_, i) => ({ mark: "+", text: `line ${i}` })) }],
  };
  store.proposals.get("seat:p1").sheet = cut;
  store.proposals.get("seat:p1").revision = 1;
  const before = requests.length;
  store.toggleProposalLine(0);
  const page = requests.slice(before).find((r) => r.body.op === "proposal_diff");
  assert.ok(page, "Show asks for the rest");
  assert.equal(page.body.key, "d0");
  assert.equal(page.body.doc_rev, "rev-2");
  assert.equal(page.body.offset, 10);
  page.reply({ result: "proposal_diff", hand: "p1", revision: 1, digest: "dig-2", doc_rev: "rev-2", key: "d0",
    offset: 10, total: 20, rows: Array.from({ length: 10 }, (_, i) => ({ mark: "+", text: `line ${10 + i}` })) });
  const ds = store.proposalDiffState(store.proposalShown, store.proposalLineGroup(cut.lines[0]));
  assert.equal(ds.rows.length, 20);
  assert.equal(ds.allLoaded, true);
});

test("a diff of few long rows that the answer cut is paged whole, and Approve waits for it (T-1836 review)", () => {
  const { store } = handStore();
  const requests = [];
  const holder = {
    key: "holder",
    online: true,
    features: ["proposal", "hand_decision_v1", "hand_answers_v2", "proposal_decisions_v1"],
    request(body, reply) { requests.push({ body, reply }); return requests.length; },
  };
  const hand = { id: "p1", session: "crown-s", asker: "claude", kind: "proposal", setup: true, revision: 1, status: "open", waits: true };
  const ticket = { id: "t-crown", key: "T-1", crown: true, agent: { session: "crown-s", provider: "claude", state: "idle" }, hand_board: "holder", person_hands: [hand] };
  const board = new BoardState("t-crown");
  board.update({ columns: ["TODO", "DONE"], tickets: [ticket] });
  Object.assign(store, {
    live: true, active: { pin: { board: "seat", grant: "g1" } }, board,
    handDrafts: new Map(),
    sessions: { entries: new Map() }, proposals: new Map(), proposalLoading: new Map(), proposalActions: new Map(),
    via: () => holder, keyOf: (c) => c.key, refresh() {}, loadNotes() {}, visitHands() {},
  });
  // Four 4,094-character lines replaced: eight rows, cut by bytes to the four removals.
  const long = (c) => c.repeat(4094);
  const all = [..."ABCD"].map((c) => ({ mark: "-", text: long(c) })).concat([..."EFGH"].map((c) => ({ mark: "+", text: long(c) })));
  store.openProposal(ticket, "p1");
  requests[0].reply({ result: "proposal", ticket: ticket.id, hand: "p1", revision: 1, sheet: {
    reason: "Reword the rules", count: 1, digest: "dig-1", keep: ["d0"], review_stamp: "stamp-1", can_decide: true, arms: false,
    counts: { applied: 1, skipped: 0, held: 0, refused: 0 }, diff_truncated: true, groups: [],
    lines: [{ what: "claude's rules for this board", after: "CROWN.md ∙ 4 lines changed", key: "d0", doc_rev: "rev-1", diff_total: 8, diff: all.slice(0, 4) }],
  } });
  const page = requests.find((r) => r.body.op === "proposal_diff");
  assert.ok(page, "the cut rows are asked for though there are only eight");
  assert.equal(page.body.offset, 4);
  assert.match(store.proposalDiffWaiting(store.proposalShown), /Reading the rest/);
  store.submitProposalApply();
  assert.ok(!requests.some((r) => r.body.op === "apply_proposal"), "no Approve on a diff known to be cut");
  page.reply({ result: "proposal_diff", hand: "p1", revision: 1, digest: "dig-1", doc_rev: "rev-1", key: "d0",
    offset: 4, total: 8, rows: all.slice(4) });
  const shown = store.proposalShown;
  const line = store.proposalLines(shown.read.sheet)[0];
  assert.deepEqual(store.proposalDiffState(shown, store.proposalLineGroup(line)).rows.map((r) => r.mark), ["-", "-", "-", "-", "+", "+", "+", "+"]);
  assert.equal(store.proposalDiffWaiting(shown), null);
  store.submitProposalApply();
  assert.equal(requests.at(-1).body.op, "apply_proposal", "the whole diff read, one press approves");
});

test("proposal_decisions_v1 gates wire requests, routes only to the projecting holder, pages diffs contiguously, isolates notes and computes the live CROWN.md union", async () => {
  const { Connection } = await import("./connection.js");
  // 1. Connection capability negotiation: old hosts never receive unknown proposal ops or flags.
  const packets = [];
  const makeConn = (features) => {
    const conn = new Connection({
      Browser: class {},
      identity: {},
      onLost() {},
      onState() {},
      onReady() {},
      onReply() {},
    });
    Object.assign(conn, {
      online: true,
      features,
      incarnation: "inc-1",
      next: 1,
      crypto: { packet: (s) => s },
      socket: { readyState: 1, send: (raw) => packets.push(JSON.parse(raw).request), close() {} },
    });
    return conn;
  };
  globalThis.WebSocket ||= { OPEN: 1 };
  const legacyConn = makeConn(["proposal", "hand_decision_v1", "hand_answers_v2"]);
  legacyConn.request({ op: "snapshot" });
  legacyConn.request({ op: "ticket_detail", ticket: "t1" });
  legacyConn.request({ op: "hand_detail", ticket: "t1", hand: "p1" });
  for (const op of ["proposal_diff", "proposal_skips", "apply_proposal", "reject_proposal", "undo_proposal", "dismiss_proposal"]) {
    assert.equal(legacyConn.request({ op, ticket: "t1", hand: "p1" }), undefined, `${op} dropped on old host`);
  }
  assert.equal(packets.length, 3);
  assert.ok(packets.every((r) => !("proposal_decisions_v1" in r)));

  packets.length = 0;
  const v1Conn = makeConn(["proposal", "hand_decision_v1", "hand_answers_v2", "proposal_decisions_v1"]);
  v1Conn.request({ op: "snapshot" });
  v1Conn.request({ op: "ticket_detail", ticket: "t1" });
  v1Conn.request({ op: "hand_detail", ticket: "t1", hand: "p1" });
  v1Conn.request({ op: "dismiss_proposal", ticket: "t1", hand: "p1", revision: 2 });
  assert.equal(packets.length, 4);
  assert.equal(packets[0].proposal_decisions_v1, true);
  assert.equal(packets[1].proposal_decisions_v1, true);
  assert.equal(packets[2].proposal_decisions_v1, true);
  assert.equal(packets[3].op, "dismiss_proposal");

  // 2. Projecting-holder routing, contiguous diff paging, final-row gate, action-bound notes, Undo/Dismiss & disconnect.
  const { store } = handStore();
  const requests = [];
  const holder = {
    key: "holder",
    online: true,
    features: ["proposal", "hand_decision_v1", "hand_answers_v2", "proposal_decisions_v1"],
    request(body, reply, operation) { requests.push({ body, reply, operation }); return requests.length; },
  };
  let route = holder;
  const p1Hand = { id: "p1", session: "crown-s", asker: "claude", kind: "proposal", setup: true, revision: 1, status: "open", waits: true };
  const p2Hand = { id: "p2", session: "crown-s", asker: "claude", kind: "proposal", setup: true, revision: 1, status: "open", waits: true };
  const ticket = {
    id: "t-crown",
    key: "T-1",
    crown: true,
    agent: { session: "crown-s", provider: "claude", state: "idle" },
    hand_board: "holder",
    person_hands: [p1Hand, p2Hand],
  };
  const board = new BoardState("t-crown");
  board.update({ columns: ["TODO", "REVIEW", "DONE"], tickets: [ticket] });
  Object.assign(store, {
    live: true,
    active: { pin: { board: "seat", grant: "g1" } },
    board,
    handDrafts: new Map(),
    sessions: { entries: new Map() },
    proposals: new Map(),
    proposalLoading: new Map(),
    proposalActions: new Map(),
    via: () => route,
    keyOf: (c) => c.key,
    refresh() {},
    loadNotes() {},
    visitHands() {},
  });

  const makeSheet = (skipped = [], docRev = "rev-a", reviewStamp = "stamp-1") => ({
    reason: "Set up QA lane",
    why: "Verify before DONE.",
    count: 3,
    digest: "dig-1",
    skipped,
    keep: ["col:QA", "col:REVIEW:on_merged", "doc:board"].filter((k) => !skipped.includes(k)),
    review_stamp: reviewStamp,
    can_decide: true,
    can_clarify: true,
    counts: {
      applied: (skipped.includes("col:QA") ? 0 : 2) + (skipped.includes("doc:board") ? 0 : 1),
      skipped: (skipped.includes("col:QA") ? 2 : 0) + (skipped.includes("doc:board") ? 1 : 0),
      held: 0,
      refused: 0,
    },
    arms: !skipped.includes("col:QA") || !skipped.includes("doc:board"),
    impacts: [
      ...(!skipped.includes("col:QA") ? [{ word: "acts by itself", detail: "QA Auto merge off → auto-merge" }] : []),
      ...(!skipped.includes("doc:board") ? [{ word: "crown rules", detail: "this board's crown reads the new CROWN.md next turn" }] : []),
    ],
    proposed_docs: skipped.includes("doc:board") ? [] : ["crown:board"],
    groups: [
      {
        index: 0,
        head: "New column QA",
        impact: ["acts by itself"],
        tick: skipped.includes("col:QA") ? "skipped" : "kept",
        toggle: skipped.includes("col:QA") ? "keep" : "skip",
        rows: [{ key: "col:QA", label: "QA", after: "new, after REVIEW", tick: skipped.includes("col:QA") ? "skipped" : "kept", toggle: skipped.includes("col:QA") ? "keep" : "skip", skipped: skipped.includes("col:QA") }],
      },
      {
        index: 1,
        head: "Column REVIEW",
        impact: ["acts by itself"],
        tick: skipped.includes("col:QA") ? "needs" : "kept",
        toggle: skipped.includes("col:QA") ? "" : "skip",
        rows: [{ key: "col:REVIEW:on_merged", label: "Branch merged", before: "DONE", after: "QA", status: skipped.includes("col:QA") ? "needs change 1" : "ready", tick: skipped.includes("col:QA") ? "needs" : "kept", toggle: skipped.includes("col:QA") ? "" : "skip", skipped: false }],
      },
      {
        index: 2,
        head: "Board CROWN.md ∙ +4 −0",
        doc: "crown:board",
        doc_rev: docRev,
        diff_total: 4,
        unread_diff: !skipped.includes("doc:board"),
        states: skipped.includes("doc:board") ? ["skipped"] : ["unread"],
        impact: ["crown rules"],
        tick: skipped.includes("doc:board") ? "skipped" : "kept",
        toggle: skipped.includes("doc:board") ? "keep" : "skip",
        rows: [{ key: "doc:board", label: "Board CROWN.md", before: "10 B", after: "80 B", tick: skipped.includes("doc:board") ? "skipped" : "kept", toggle: skipped.includes("doc:board") ? "keep" : "skip", skipped: skipped.includes("doc:board") }],
        diff: [
          { mark: "+", line: 1, text: "line 1" },
          { mark: "+", line: 2, text: "line 2" },
        ],
      },
    ],
  });

  // Two-proposal CROWN.md union (E7): fallback to NoteRow.proposed before sheets load, then live union.
  const crownBoardRow = { id: "crown:board", by: "on disk", proposed: true };
  const crownGlobalRow = { id: "crown:global", by: "on disk", proposed: false };
  assert.equal(store.isCrownDocProposed(ticket, crownBoardRow), true);
  assert.equal(store.isCrownDocProposed(ticket, crownGlobalRow), false);

  store.openProposal(ticket, "p1");
  store.loadProposal(ticket, "p2");
  assert.equal(requests.length, 2);
  requests[0].reply({ result: "proposal", ticket: ticket.id, hand: "p1", revision: 1, sheet: makeSheet() });
  requests[1].reply({ result: "proposal", ticket: ticket.id, hand: "p2", revision: 1, sheet: makeSheet(["doc:board"]) });
  assert.equal(store.isCrownDocProposed(ticket, crownBoardRow), true, "p1 still proposes crown:board while p2 skipped it");

  // The open sheet's cut diff is read as it arrives (T-1836), contiguously from offset 2 -> 3 -> 4.
  assert.equal(requests[2].body.op, "proposal_diff");
  assert.equal(requests[2].body.offset, 2);
  requests[2].reply({
    result: "proposal_diff", hand: "p1", revision: 1, digest: "dig-1", doc_rev: "rev-a",
    key: "doc:board", offset: 2, total: 4, rows: [{ mark: "+", line: 3, text: "line 3" }],
  });
  assert.equal(requests[3].body.op, "proposal_diff");
  assert.equal(requests[3].body.offset, 3);
  requests[3].reply({
    result: "proposal_diff", hand: "p1", revision: 1, digest: "dig-1", doc_rev: "rev-a",
    key: "doc:board", offset: 3, total: 4, rows: [{ mark: "+", line: 4, text: "line 4" }],
  });

  // Skipping crown:board on p1 as well immediately clears change proposed across the union.
  store.toggleProposalSkip(ticket, "p1", { kind: "group", group: 2 }, true);
  assert.equal(requests[4].body.op, "proposal_skips");
  requests[4].reply({ result: "proposal", ticket: ticket.id, hand: "p1", revision: 1, sheet: makeSheet(["doc:board"], "rev-a", "stamp-2") });
  assert.equal(store.isCrownDocProposed(ticket, crownBoardRow), false, "both live proposals skipped crown:board");

  // Keep crown:board again while skipping parent col:QA (so col:REVIEW:on_merged is blocked / needs change 1):
  // unread diff gate returns, blocking pressProposalApply until final row is seen, and sheet.keep echoes blocked child!
  store.toggleProposalSkip(ticket, "p1", { kind: "group", group: 2 }, false);
  requests[5].reply({ result: "proposal", ticket: ticket.id, hand: "p1", revision: 1, sheet: makeSheet(["col:QA"], "rev-a", "stamp-3") });
  assert.equal(store.isCrownDocProposed(ticket, crownBoardRow), true);
  assert.ok(store.firstUnreadProposalGroup(store.proposalShown), "kept doc diff starts unread");
  store.pressProposalApply();
  assert.equal(store.proposalOpen.armed, false, "cannot arm Apply while kept diff is unread");

  // Read diff unfolds group 2 and asks no page again: the diff is held whole.
  store.readNextProposalDiff();
  assert.equal(requests.length, 6, "no page asked twice");
  const sig = store.proposalDiffSig(store.proposalShown, store.proposalShown.read.sheet.groups[2]);
  const fakeBody = (lastTop, lastBottom) => ({
    getBoundingClientRect: () => ({ top: 0, bottom: 200, height: 200 }),
    querySelectorAll: () => [{ dataset: { diffLast: sig }, getBoundingClientRect: () => ({ top: lastTop, bottom: lastBottom, height: lastBottom - lastTop }) }],
  });
  // Final row below viewport bottom (240 > 200) still does not mark read; scrolling it into view (150..185) marks read!
  store.checkProposalDiffsVisible(fakeBody(210, 240));
  assert.ok(store.firstUnreadProposalGroup(store.proposalShown), "final row below viewport fold keeps diff unread");
  store.checkProposalDiffsVisible(fakeBody(150, 185));
  assert.equal(store.firstUnreadProposalGroup(store.proposalShown), null, "seeing final row in .proposal-body marks diff read");

  // Action-bound notes stay isolated; wrong holder refuses send; armed Apply keeps stable operation UUID across retry.
  store.setProposalNote("apply", "Start with QA");
  store.setProposalNote("reject", "Not today");
  route = { ...holder, key: "other-host" };
  store.submitProposalReject();
  assert.equal(requests.length, 6, "non-projecting computer cannot send proposal decisions");
  route = holder;

  // T-1836: the page reads this older host's groups as plain lines,
  // decided whole. Its skip on the board stops a whole Approve; once the
  // board keeps everything, one press approves every change, never armed.
  store.submitProposalApply();
  assert.equal(requests.length, 6, "an older host's skip stops a whole Approve");
  store.proposals.get(`${store.active.pin.board}:p1`).sheet = makeSheet([], "rev-a", "stamp-4");
  store.submitProposalApply();
  assert.equal(requests[6].body.op, "apply_proposal");
  assert.deepEqual(requests[6].body.keep, ["col:QA", "col:REVIEW:on_merged", "doc:board"], "every change");
  assert.equal(requests[6].body.note, "Start with QA", "Apply carries only Apply's note, never Reject's");
  const firstOp = requests[6].body.operation;

  // Disconnect clears pending without queuing or replaying; retry with identical input reuses operation UUID.
  store.lostHandDrafts("holder");
  assert.equal(store.proposalOpen.pending, null);
  assert.equal(requests.length, 7);
  store.pressProposalApply();
  store.submitProposalApply();
  assert.equal(requests[7].body.operation, firstOp, "identical input reuses idempotency operation id");

  const appliedSummary = {
    ...p1Hand, revision: 2, status: "delivered", waits: false,
    option: "Applied 2 of 2.", note: "Start with QA",
    can_undo_proposal: true, undo_busy: false, can_dismiss_proposal: true,
  };
  requests[7].reply({ result: "hand_decision", hand: "p1", operation: firstOp, summary: appliedSummary });
  assert.equal(store.proposalOpen, undefined);
  assert.equal(store.currentHands(ticket)[0].can_undo_proposal, true);

  // One-level confirmed Undo and equal-revision Dismiss update currentHands immediately.
  store.askProposalUndo(ticket, appliedSummary);
  assert.equal(store.isConfirmingProposalUndo(ticket, appliedSummary), true);
  store.undoProposal(ticket, appliedSummary);
  assert.equal(requests[8].body.op, "undo_proposal");
  const undoneSummary = {
    ...appliedSummary, revision: 4, status: "asker_unavailable",
    option: "Undone 2 of 2.", can_undo_proposal: false, can_dismiss_proposal: true,
  };
  requests[8].reply({ result: "rejected", message: "try again" });
  store.undoProposal(ticket, appliedSummary);
  assert.notEqual(requests[8].operation, requests[9].operation);
  requests[9].reply({ result: "hand_decision", hand: "p1", operation: requests[9].body.operation, summary: undoneSummary });
  assert.equal(store.currentHands(ticket)[0].option, "Undone 2 of 2.");

  store.dismissProposal(ticket, undoneSummary);
  assert.equal(requests[10].body.op, "dismiss_proposal");
  requests[10].reply({ result: "rejected", message: "try again" });
  store.dismissProposal(ticket, undoneSummary);
  assert.notEqual(requests[10].operation, requests[11].operation);
  requests[11].reply({
    result: "hand_state",
    summary: { ...undoneSummary, status: "asker_unavailable", closed_by: "dismissed", closed_ms: 9999, can_dismiss_proposal: false },
  });
  assert.equal(store.currentHands(ticket)[0].closed_by, "dismissed");
  assert.notEqual(requests[4].operation, requests[5].operation, "different skip selections");
  for (const i of [4, 5, 6, 7, 8, 9, 10, 11]) {
    const { operation, body } = requests[i];
    assert.ok(operation, body.op);
    if (i >= 6 && i <= 9) assert.equal(operation, body.operation);
    else assert.ok(!("operation" in body));
  }
});

test("Stopping the turn… clears once the turn ends or the Escape never lands (T-1903)", t => {
  const advance = submissionClock(t);
  const sent = [];
  const conn = {
    online: true,
    incarnation: "inc-1",
    features: ["keys", "transcript"],
    has: () => false,
    request(body, onReply) {
      const id = sent.length + 1;
      sent.push({ id, body, onReply });
      return id;
    },
  };
  const board = new BoardState("t1");
  const sessions = new Sessions();
  const store = Object.assign(Object.create(Store.prototype), {
    live: true,
    connection: conn,
    active: { pin: { board: "b" } },
    board,
    boards: new Map([["b", board]]),
    sessions,
    lines: new Map(),
    lineId: 0,
    chatOnScreen: () => true,
    visitHands() {},
    preview() {},
    emit() {},
  });
  const snap = (agent, opts) => {
    board.update({ title: "B", columns: ["TODO"], tickets: [{ id: "t1", key: "T-1", title: "Stop", column: "TODO", agent }] }, opts);
    store.sync();
  };
  const texts = () => store.linesOf(board.current).map((l) => l.text);

  // Starting -> working keeps the pending line; leaving working removes it.
  snap({ session: "s1", provider: "claude", state: "starting", since: 100, promptable: true });
  store.stopTurn();
  store.stopTurn();
  assert.equal(sent.length, 1);
  assert.deepEqual(texts(), ["Stopping the turn…"], "repeat taps do not stack a second line");
  sent[0].onReply({ result: "edited", ticket: "t1" });
  advance(500);
  store.stopTurn();
  assert.equal(sent.length, 2);
  sent[1].onReply({ result: "rejected", message: "wait a moment after Escape" });
  assert.deepEqual(texts(), ["Stopping the turn…", "Not sent: wait a moment after Escape"],
    "a later rejected repeat keeps the accepted stop until the turn ends");
  snap({ session: "s1", provider: "claude", state: "working", since: 150, promptable: true });
  assert.equal(texts().includes("Stopping the turn…"), true, "starting entering working is the same turn");
  snap({ session: "s1", provider: "claude", state: "idle", since: 200, promptable: true });
  assert.deepEqual(texts(), ["Not sent: wait a moment after Escape"]);

  // A rejected Stop with no accepted Escape clears the pending line while the turn keeps running.
  store.lines.clear();
  snap({ session: "s1", provider: "claude", state: "working", since: 300, promptable: true });
  advance(500);
  store.stopTurn();
  assert.deepEqual(texts(), ["Stopping the turn…"]);
  sent.at(-1).onReply({ result: "rejected", message: "pane is busy" });
  assert.deepEqual(texts(), ["Not sent: pane is busy"]);

  // An unconfirmed Stop on a dropped socket clears; an accepted one waits for the turn to change.
  store.lines.clear();
  advance(500);
  store.stopTurn();
  assert.deepEqual(texts(), ["Stopping the turn…"]);
  store.lostStops();
  assert.deepEqual(texts(), []);

  advance(500);
  store.stopTurn();
  sent.at(-1).onReply({ result: "edited", ticket: "t1" });
  store.lostStops();
  assert.deepEqual(texts(), ["Stopping the turn…"], "an answered Escape stays until the board shows the turn over");
  // Even if the next live board is already on a fresh working turn (`since` advanced), the old stop clears.
  snap({ session: "s1", provider: "claude", state: "working", since: 500, promptable: true });
  assert.deepEqual(texts(), []);
});

// The sit-still rule (T-1970). All times are ms. A seat is a control's key,
// centre on the glass, layout size and the scroll offsets above it.
const seatAt = (key, left = 100, top = 200, w = 80, h = 44, sx = 0, sy = 0, jumped = false) =>
  ({ key, cx: left + w / 2, cy: top + h / 2, w, h, sx, sy, jumped });

test("a control keeps its seat only with the same key, size and place", () => {
  const yes = seatAt("Yes", 73, 200, 40, 44);
  assert.ok(sameSeat(yes, seatAt("Yes", 73, 200, 40, 44)));
  assert.equal(sameSeat(yes, seatAt("No", 73, 200, 40, 44)), undefined, "another control in the same box");
  assert.equal(sameSeat(yes, seatAt("Yes", 73, 122, 40, 44)), undefined, "shifted up by a reflow");
  assert.equal(sameSeat(yes, seatAt("Yes", 73, 200, 56, 44)), undefined, "a new width");
  assert.equal(sameSeat(yes, seatAt("Yes", 73, 200, 40, 60)), undefined, "a new height");
  // A card's press feedback (scale 0.985) moves its buttons up to 3 px.
  assert.ok(sameSeat(yes, seatAt("Yes", 76, 203, 40, 44)));
  assert.equal(sameSeat(yes, seatAt("Yes", 78, 200, 40, 44)), undefined, "5 px is a move");
  // Small steps are measured from the first seat, so they add up to a move.
  let seat = yes;
  for (const left of [75, 77]) seat = sameSeat(seat, seatAt("Yes", left, 200, 40, 44));
  assert.ok(seat, "4 px in two steps");
  assert.equal(sameSeat(seat, seatAt("Yes", 79, 200, 40, 44)), undefined, "6 px in three steps");
});

test("the person's own scroll carries a control; a jump of its scroller does not", () => {
  const before = seatAt("B", 100, 450, 80, 44, 0, 0);
  // Scrolled by 200 px: 200 px higher on the glass, the same place in its content.
  const scrolled = sameSeat(before, seatAt("B", 100, 250, 80, 44, 0, 200));
  assert.ok(scrolled, "a pure scroll keeps the seat");
  assert.ok(sameSeat(scrolled, seatAt("B", 100, 250, 80, 44, 0, 200)), "and the seat follows it");
  // The list shrank and clamped its offset: the same place in the content, 180 px lower on the glass.
  assert.equal(sameSeat(scrolled, seatAt("B", 100, 430, 80, 44, 0, 20, true)), undefined, "a clamp moved it under the finger");
  // The browser anchored the scroll: the offset jumped and the glass stayed.
  assert.ok(sameSeat(scrolled, seatAt("B", 100, 250, 80, 44, 0, 320, true)), "an anchored scroll left it in place");
  // A control stuck to its scroller's edge stays on the glass while the content moves.
  assert.ok(sameSeat(before, seatAt("B", 100, 450, 80, 44, 0, 600)), "a sticky control");
  // The keyboard pushing the page moves both.
  assert.equal(sameSeat(seatAt("back", 16, 20, 44, 44), seatAt("back", 16, 320, 44, 44)), undefined);
});

test("a press acts 500 ms after the control sat down and after anything left its spot", () => {
  assert.equal(TAP_WAIT_MS, 500);
  const point = { x: 120, y: 220 };
  assert.equal(pressAllowed(1000, [], point, 1000), false);
  assert.equal(pressAllowed(1000, [], point, 1120), false);
  assert.equal(pressAllowed(1000, [], point, 1499), false, "499 ms is refused");
  assert.equal(pressAllowed(1000, [], point, 1500), true, "500 ms is accepted");
  assert.equal(pressAllowed(-Infinity, [], point, 0), true, "the page's first draw is pressed at once");
  const left = { l: 100, t: 200, r: 180, b: 244, at: 2000 };
  assert.equal(pressAllowed(-Infinity, [left], point, 2499), false, "what left this spot 499 ms ago uncovered it");
  assert.equal(pressAllowed(-Infinity, [left], point, 2500), true);
  assert.equal(pressAllowed(-Infinity, [left], { x: 181, y: 220 }, 2100), true, "a press beside the box that left");
  assert.equal(pressAllowed(-Infinity, [left], { x: 120, y: 244 }, 2100), true, "a box ends at its bottom edge");
});

// The guard itself, on a page of boxes. `nodes` is in paint order, the last
// on top; a node is hit through `hit`, its box unless a pseudo-element
// stretches it. Time moves only by `advance`.
function makeGuardHarness() {
  let now = 0, timerId = 0, observerCb;
  const listeners = new Map(), timers = [], nodes = [];
  const inside = (r, x, y) => r.left <= x && x < r.right && r.top <= y && y < r.bottom;
  const under = (x, y) => nodes.filter((n) => !n.hidden && n.pointerEvents !== "none" && inside(n.hit || n.rect, x, y)).reverse();
  const body = { parentElement: null, contains: () => true, closest: () => null };
  const docEl = { offsetWidth: 393 };
  const doc = {
    body,
    documentElement: docEl,
    getElementById: (id) => nodes.find((n) => n.id === id) || null,
    querySelectorAll: () => nodes.filter((n) => n.control),
    elementFromPoint: (x, y) => under(x, y)[0] || null,
    elementsFromPoint: under,
    addEventListener: (type, fn) => listeners.set(type, [...(listeners.get(type) || []), fn]),
  };
  const win = {
    innerWidth: 393,
    innerHeight: 851,
    document: doc,
    performance: { now: () => now },
    getComputedStyle: (el, pseudo) => pseudo
      ? { position: el.stretched ? "absolute" : "static", content: el.stretched ? '""' : "none" }
      : { visibility: el.hidden ? "hidden" : "visible", position: "static", overflowX: el.overflow || "visible", overflowY: el.overflow || "visible" },
    addEventListener: (type, fn) => listeners.set(type, [...(listeners.get(type) || []), fn]),
    requestAnimationFrame: (fn) => { timers.push({ id: ++timerId, at: now + 16, fn }); return timerId; },
    cancelAnimationFrame: (id) => { const i = timers.findIndex((t) => t.id === id); if (i >= 0) timers.splice(i, 1); },
    setTimeout: (fn, ms) => { timers.push({ id: ++timerId, at: now + ms, fn }); return timerId; },
    clearTimeout: (id) => { const i = timers.findIndex((t) => t.id === id); if (i >= 0) timers.splice(i, 1); },
  };
  class FakeMO {
    constructor(cb) { observerCb = cb; }
    observe() {}
  }
  const viewport = readFileSync(new URL("./viewport.js", import.meta.url), "utf8");
  const guard = viewport.slice(viewport.indexOf("const CONTROLS =")).replace("export function guardPresses", "function guardPresses");
  const firstDraw = runInNewContext(
    guard + "\n(() => guardPresses(window, store))",
    { window: win, document: doc, store: { active: { pin: { board: "b1" } } }, MutationObserver: FakeMO, pressAllowed, sameSeat, TAP_WAIT_MS },
  )();
  const advance = (to) => {
    for (;;) {
      timers.sort((a, b) => a.at - b.at);
      if (!timers.length || timers[0].at > to) break;
      now = Math.max(now, timers[0].at);
      timers.shift().fn();
    }
    now = to;
  };
  // A box on the page. `control` is false for plain content and covers;
  // `tab` is a control that only switches the view (app.js, `VIEW`).
  const el = ({ id = "", press = "", actsOn, rect, parent = body, control = true, tab = false, ...extra }) => {
    const attrs = new Map();
    const node = {
      id, control, tab, rect, parentElement: parent, offsetParent: parent, scrollLeft: 0, scrollTop: 0,
      dataset: { ...(press && { press }), ...(actsOn && { actsOn }) },
      get isConnected() { return nodes.includes(node); },
      get offsetWidth() { return node.rect.right - node.rect.left; },
      get offsetHeight() { return node.rect.bottom - node.rect.top; },
      get scrollWidth() { return node.rect.right - node.rect.left; },
      get clientWidth() { return node.rect.right - node.rect.left; },
      get clientHeight() { return node.rect.bottom - node.rect.top; },
      scrollHeight: 0,
      hasAttribute: (k) => attrs.has(k),
      setAttribute: (k, v) => attrs.set(k, v),
      removeAttribute: (k) => attrs.delete(k),
      getBoundingClientRect: () => node.rect,
      contains: (other) => { for (let cur = other; cur; cur = cur.parentElement) if (cur === node) return true; return false; },
      matches: (sel) => (sel.startsWith("button,") ? node.control : sel.startsWith("[role=tab]") ? node.tab : false),
      closest(sel) {
        const want = sel === "[data-acts-on]" ? (n) => n.dataset?.actsOn
          : sel === "#detail, #work-list, #board-header" ? (n) => n.id === "detail" || n.id === "work-list" || n.id === "board-header"
          : sel.startsWith("button,") ? (n) => n.control
          : () => false;
        for (let cur = node; cur; cur = cur.parentElement) if (want(cur)) return cur;
        return null;
      },
      ...extra,
    };
    nodes.push(node);
    return node;
  };
  const drop = (...gone) => { for (const node of gone) nodes.splice(nodes.indexOf(node), 1); };
  // The page changed now; the guard looks at the next frame.
  const mutate = () => observerCb([{ type: "childList" }]);
  // A tap at a point, on whatever is on top there. Returns the control that
  // acted, or null. `detail` 0 is the keyboard's click on `on`.
  const tap = (x, y, { detail = 1, on } = {}) => {
    const target = on || doc.elementFromPoint(x, y);
    let cancelled = false;
    const event = { isPrimary: true, pointerType: "touch", width: 0, height: 0, clientX: x, clientY: y, timeStamp: now, target, detail,
      preventDefault() { cancelled = true; }, stopImmediatePropagation() { cancelled = true; } };
    if (detail) for (const type of ["pointerdown", "pointerup"]) for (const fn of listeners.get(type) || []) fn(event);
    for (const fn of listeners.get("click") || []) fn(event);
    return cancelled ? null : target?.closest("button,") || null;
  };
  const at = (node) => [(node.rect.left + node.rect.right) / 2, (node.rect.top + node.rect.bottom) / 2];
  return { body, nodes, el, drop, mutate, tap, at, advance, firstDraw, win };
}
const seatBox = (left, top, w, h) => ({ left, top, right: left + w, bottom: top + h });

test("the first draw is pressed at once; what appears, is replaced or moves waits 500 ms and wears data-wait", () => {
  const h = makeGuardHarness();
  const tabBar = h.el({ id: "board-mode", tab: true, rect: seatBox(100, 805, 80, 44) });
  // The cached Inbox: a stuck ticket's Dismiss.
  const dismiss = h.el({ press: "dismiss", actsOn: '["sent","s1"]', rect: seatBox(289, 231, 74, 44) });
  const keep = h.el({ press: "copy", actsOn: '["sent","s2"]', rect: seatBox(20, 600, 90, 44) });
  h.firstDraw();
  h.advance(100);
  assert.equal(dismiss.hasAttribute("data-wait"), false, "the first draw does not dim");
  assert.equal(h.tap(...h.at(keep)), keep, "the first draw is pressed at once");

  // The live board arrives 45 ms after a tap on Dismiss and puts a request's Approve in its place.
  h.advance(1000);
  h.drop(dismiss);
  const approve = h.el({ press: "allow", actsOn: '["permission","A","r1"]', rect: seatBox(153, 231, 206, 44) });
  h.mutate();
  h.advance(1016);
  assert.equal(approve.hasAttribute("data-wait"), true, "what the live board brought wears data-wait");
  h.advance(1045);
  assert.equal(h.tap(326, 253), null, "the repeat 45 ms later does not approve");
  assert.equal(h.tap(326, 253, { detail: 0, on: approve }), approve, "the keyboard's Enter is not a press");
  assert.equal(h.tap(...h.at(keep)), keep, "a neighbour that sat still acts");
  h.advance(1499);
  assert.equal(approve.hasAttribute("data-wait"), true, "still waiting at 499 ms");
  assert.equal(h.tap(326, 253), null, "499 ms is refused");
  h.advance(1500);
  assert.equal(approve.hasAttribute("data-wait"), false, "data-wait clears at 500 ms");
  assert.equal(h.tap(326, 253), approve, "500 ms is accepted");

  // The same node, reused for the next request (the key changed, the box did not).
  h.advance(2000);
  approve.dataset.actsOn = '["permission","Z","r2"]';
  h.mutate();
  h.advance(2120);
  assert.equal(h.tap(326, 253), null, "a repeat Approve does not approve the next request");
  h.advance(2500);
  assert.equal(h.tap(326, 253), approve);

  // An empty frame between two lists changes nothing: what arrives has just arrived.
  h.advance(3000);
  h.drop(approve);
  h.mutate();
  h.advance(3090);
  const next = h.el({ press: "allow", actsOn: '["permission","AZ","r3"]', rect: seatBox(153, 231, 206, 44) });
  h.mutate();
  h.advance(3120);
  assert.equal(h.tap(326, 253), null, "a repeat across a 90 ms empty frame does not approve");
  h.advance(3589);
  assert.equal(h.tap(326, 253), null);
  h.advance(3590);
  assert.equal(h.tap(326, 253), next);

  // A control that moved waits; a tab that moved does not.
  h.advance(4000);
  keep.rect = seatBox(20, 520, 90, 44);
  tabBar.rect = seatBox(140, 805, 80, 44);
  h.mutate();
  h.advance(4130);
  assert.equal(keep.hasAttribute("data-wait"), true);
  assert.equal(h.tap(...h.at(keep)), null, "moved 80 px up 130 ms ago");
  assert.equal(tabBar.hasAttribute("data-wait"), false, "a tab does not dim");
  assert.equal(h.tap(...h.at(tabBar)), tabBar, "a tab only switches the view");
  // It moved again before it was ready: the wait and the fade start over.
  h.advance(4300);
  keep.rect = seatBox(20, 440, 90, 44);
  h.mutate();
  h.advance(4500);
  assert.equal(h.tap(...h.at(keep)), null, "500 ms after the first move, 200 ms after the second");
  assert.equal(keep.hasAttribute("data-wait"), true);
  h.advance(4800);
  assert.equal(keep.hasAttribute("data-wait"), false);
  assert.equal(h.tap(...h.at(keep)), keep);

  // A move nothing reported (a picture loaded) is found at the press, and counts from it.
  h.advance(6000);
  keep.rect = seatBox(20, 300, 90, 44);
  assert.equal(h.tap(...h.at(keep)), null);
  h.advance(6500);
  assert.equal(h.tap(...h.at(keep)), keep);
});

test("what a departed control or cover uncovers waits 500 ms; what sat under a still control does not hold it", () => {
  const h = makeGuardHarness();
  const back = h.el({ id: "back", rect: seatBox(12, 12, 44, 44) });
  // A card the whole of which opens the ticket, with a small button and Approve on it.
  const card = h.el({ press: "open", actsOn: '["ticket","A"]', rect: seatBox(16, 100, 361, 300) });
  const more = h.el({ press: "more", actsOn: '["permission","A","r1"]', rect: seatBox(130, 180, 50, 40) });
  const approve = h.el({ press: "allow", actsOn: '["permission","A","r1"]', rect: seatBox(153, 331, 206, 44) });
  h.firstDraw();

  // The small button leaves; the card under it did not change.
  h.advance(1000);
  h.drop(more);
  h.mutate();
  h.advance(1120);
  assert.equal(h.tap(155, 200), null, "the repeat on its spot does not open the ticket");
  assert.equal(h.tap(60, 120), card, "the card opens from a spot nothing left");
  h.advance(1499);
  assert.equal(h.tap(155, 200), null);
  h.advance(1500);
  assert.equal(h.tap(155, 200), card, "a deliberate tap opens it");

  // Approve is answered and leaves: a third of the card is uncovered, and the card waits.
  h.advance(2000);
  h.drop(approve);
  h.mutate();
  h.advance(2016);
  assert.equal(card.hasAttribute("data-wait"), true);
  h.advance(2120);
  assert.equal(h.tap(256, 353), null, "the repeat on Approve's spot does not open the ticket");
  assert.equal(h.tap(60, 120), null, "the card waits as one control");
  h.advance(2500);
  assert.equal(h.tap(256, 353), card);

  // The card grows under a button that stays: the button is the same, in the same place, in sight.
  const deny = h.el({ press: "deny", actsOn: '["permission","A","r2"]', rect: seatBox(74, 120, 70, 44) });
  h.mutate();
  h.advance(3000);
  card.rect = seatBox(16, 100, 361, 380);
  h.mutate();
  h.advance(3100);
  assert.equal(h.tap(...h.at(deny)), deny, "Deny acts at once");
  assert.equal(h.tap(60, 300), null, "the card that changed waits");
  h.advance(3500);
  assert.equal(h.tap(60, 300), card);

  // A sheet opens over the page and closes: everything it covered waits.
  h.advance(4000);
  const sheet = h.el({ control: false, rect: seatBox(0, 0, 393, 851) });
  const done = h.el({ id: "done", parent: sheet, rect: seatBox(300, 20, 70, 44) });
  h.mutate();
  h.advance(5000);
  assert.equal(h.tap(...h.at(done)), done, "the sheet's own button, once it sat");
  h.drop(sheet, done);
  h.mutate();
  h.advance(5016);
  assert.equal(back.hasAttribute("data-wait"), true, "what the sheet uncovered wears data-wait");
  h.advance(5499);
  assert.equal(h.tap(...h.at(back)), null, "Back, uncovered 499 ms ago");
  assert.equal(h.tap(60, 300), null);
  h.advance(5500);
  assert.equal(h.tap(...h.at(back)), back);

  // A cover that stays in the page but stops covering (it went see-through).
  const toast = h.el({ control: false, rect: seatBox(0, 0, 393, 70) });
  h.mutate();
  h.advance(7000);
  toast.hidden = true;
  h.mutate();
  h.advance(7100);
  assert.equal(h.tap(...h.at(back)), null);
  h.advance(7500);
  assert.equal(h.tap(...h.at(back)), back);
});

test("a control rides the person's scroll and slides from under a cover that stays; a clamp makes it wait", () => {
  const h = makeGuardHarness();
  const header = h.el({ control: false, rect: seatBox(0, 0, 393, 100) });
  const list = h.el({ control: false, rect: seatBox(0, 64, 393, 736), overflow: "auto", scrollHeight: 1400 });
  const card = h.el({ press: "open", actsOn: '["ticket","A"]', parent: list, rect: seatBox(16, 400, 361, 80) });
  const below = h.el({ press: "open", actsOn: '["ticket","B"]', parent: list, rect: seatBox(16, 700, 361, 80) });
  h.nodes.push(h.nodes.splice(h.nodes.indexOf(header), 1)[0]);
  h.firstDraw();
  const scroll = (by) => {
    list.scrollTop += by;
    for (const node of [card, below]) node.rect = seatBox(16, node.rect.top - by, 361, 80);
  };

  h.advance(1000);
  scroll(300);
  assert.equal(h.tap(...h.at(card)), card, "pressed at once after a scroll with no look between");
  scroll(60);
  h.mutate();
  h.advance(1100);
  assert.equal(card.hasAttribute("data-wait"), false);
  assert.equal(h.tap(196, 110), card, "and after one the guard looked at");
  // Its top under the header, then scrolled out from under it: the header stayed.
  h.advance(2000);
  h.mutate();
  h.advance(2100);
  scroll(-40);
  h.mutate();
  h.advance(2200);
  assert.equal(h.tap(196, 90), null, "the header is not the card");
  assert.equal(h.tap(196, 130), card, "what the person's scroll bared is pressed at once");

  // The list shrinks and clamps its offset: B slides under the finger.
  h.advance(3000);
  list.scrollHeight = 1280;
  list.scrollTop -= 120;
  for (const node of [card, below]) node.rect = seatBox(16, node.rect.top + 120, 361, 80);
  h.mutate();
  h.advance(3130);
  assert.equal(h.tap(...h.at(below)), null, "a clamped list moved it");
  h.advance(3500);
  assert.equal(h.tap(...h.at(below)), below);
});

test("a control that scrolls onto a spot something just left wears the wait it is refused for (T-2091)", () => {
  const h = makeGuardHarness();
  const list = h.el({ control: false, rect: seatBox(0, 100, 320, 273), overflow: "auto", scrollHeight: 1805 });
  const back = h.el({ press: "back", actsOn: '["hand","A","h-step",1]', parent: list, rect: seatBox(206, 229, 72, 44) });
  const more = h.el({ press: "more", actsOn: '["hand","A","h-step",1]', parent: list, rect: seatBox(20, 229, 72, 44) });
  const jump = h.el({ id: "latest", rect: seatBox(190, 331, 106, 44) });
  h.firstDraw();
  const scroll = (by) => {
    list.scrollTop += by;
    for (const node of [back, more]) node.rect = seatBox(node.rect.left, node.rect.top - by, 72, 44);
  };

  // The chat is put back 88 px: Back comes under Jump to latest, which hides over a hand's control.
  h.advance(1000);
  scroll(-88);
  jump.hidden = true;
  h.mutate();
  h.advance(1016);
  assert.equal(back.hasAttribute("data-wait"), true, "Back is refused here, so it wears the wait");
  assert.equal(more.hasAttribute("data-wait"), false, "a neighbour on a spot nothing left does not");
  h.advance(1200);
  assert.equal(h.tap(...h.at(back)), null, "a second press meant for Jump to latest does not go Back");
  assert.equal(h.tap(...h.at(more)), more);
  h.mutate();
  h.advance(1499);
  assert.equal(back.hasAttribute("data-wait"), true, "a look between does not end it early");
  assert.equal(h.tap(...h.at(back)), null);
  h.advance(1500);
  assert.equal(back.hasAttribute("data-wait"), false, "nor start it over");
  assert.equal(h.tap(...h.at(back)), back, "ready to look at is ready to press");

  // Scrolled clear of the spot while waiting: ready at the next look.
  h.advance(3000);
  jump.hidden = false;
  scroll(88);
  h.mutate();
  h.advance(4000);
  scroll(-88);
  jump.hidden = true;
  h.mutate();
  h.advance(4016);
  assert.equal(back.hasAttribute("data-wait"), true);
  scroll(88);
  h.mutate();
  h.advance(4050);
  assert.equal(back.hasAttribute("data-wait"), false);
  assert.equal(h.tap(...h.at(back)), back);
});

test("an Inbox card is pressed through the card its open button is stretched over (T-1939)", () => {
  const h = makeGuardHarness();
  const article = h.el({ control: false, rect: seatBox(22, 100, 349, 310) });
  const open = h.el({ press: "open", actsOn: '["ticket","t5"]', parent: article, rect: seatBox(22, 100, 349, 44), hit: article.rect, stretched: true });
  const showLess = h.el({ press: "code-more:command", actsOn: '["permission","t5","r1"]', parent: article, rect: seatBox(74, 285, 86, 44) });
  const deny = h.el({ press: "deny", actsOn: '["permission","t5","r1"]', parent: article, rect: seatBox(74, 331, 71, 44) });
  h.firstDraw();
  assert.equal(h.tap(196, 250), open, "the card's body opens it");

  // Show less collapses the command: the card ends 78 px higher, Deny lands where Show less was.
  h.advance(1000);
  assert.equal(h.tap(...h.at(showLess)), showLess);
  article.rect = open.hit = seatBox(22, 100, 349, 232);
  showLess.rect = seatBox(74, 207, 86, 44);
  deny.rect = seatBox(74, 253, 71, 44);
  h.mutate();
  h.advance(1016);
  assert.equal(deny.hasAttribute("data-wait"), true);
  assert.equal(open.hasAttribute("data-wait"), true, "the card that shrank waits with its buttons");
  h.advance(1130);
  assert.equal(h.tap(117, 307), null, "the repeat lands on the card and does not open Chat");
  assert.equal(h.tap(...h.at(deny)), null, "nor deny on the Deny that moved");
  h.advance(1499);
  assert.equal(h.tap(117, 307), null);
  h.advance(1500);
  assert.equal(h.tap(196, 150), open, "a deliberate tap opens it");
  assert.equal(h.tap(...h.at(deny)), deny);

  // The card's press feedback scales it by 1.5% about its centre: its edge button shifts 2.6 px and still acts.
  h.advance(3000);
  const s = 0.985, cx = 196.5, cy = 216, scaled = (r) => ({ left: cx + (r.left - cx) * s, right: cx + (r.right - cx) * s, top: cy + (r.top - cy) * s, bottom: cy + (r.bottom - cy) * s });
  const size = { offsetWidth: { value: 71 }, offsetHeight: { value: 44 } };
  Object.defineProperties(deny, size);
  deny.rect = scaled(deny.rect);
  h.mutate();
  h.advance(3050);
  assert.equal(h.tap(...h.at(deny)), deny, "press feedback is not a move");
  assert.equal(deny.hasAttribute("data-wait"), false);
});

test("a phone ticket slide starts its 500 ms wait at the navigation tap without stacking after the 320 ms slide (T-2132)", () => {
  const h = makeGuardHarness();
  const shell = h.el({ id: "shell", control: false, rect: seatBox(0, 0, 393, 851) });
  shell.dataset.detail = "false";
  const list = h.el({ id: "work-list", parent: shell, control: false, rect: seatBox(0, 64, 393, 787) });
  const card = h.el({ press: "open", actsOn: '["ticket","A"]', parent: list, rect: seatBox(16, 100, 361, 160) });
  const detail = h.el({ id: "detail", parent: shell, control: false, hidden: true, rect: seatBox(0, 0, 393, 851) });
  const back = h.el({ id: "back", parent: detail, rect: seatBox(12, 12, 44, 44) });
  const send = h.el({ id: "send", actsOn: '["composer","A"]', parent: detail, rect: seatBox(337, 780, 44, 44) });
  const shiftList = (tx) => {
    const off = tx === null;
    list.hidden = card.hidden = off;
    list.rect = off ? seatBox(0, 0, 0, 0) : seatBox(tx, 64, 393, 787);
    card.rect = off ? seatBox(0, 0, 0, 0) : seatBox(16 + tx, 100, 361, 160);
  };
  const shiftDetail = (tx) => {
    const off = tx === null;
    detail.hidden = back.hidden = send.hidden = off;
    detail.rect = off ? seatBox(0, 0, 0, 0) : seatBox(tx, 0, 393, 851);
    back.rect = off ? seatBox(0, 0, 0, 0) : seatBox(12 + tx, 12, 44, 44);
    send.rect = off ? seatBox(0, 0, 0, 0) : seatBox(337 + tx, 780, 44, 44);
  };
  shiftDetail(null);
  h.firstDraw();
  h.advance(100);
  assert.equal(h.tap(...h.at(card)), card);

  // Opening a ticket slides #detail in from +393 px over 320 ms: wait finishes at 500 ms from tap, not 820 ms.
  h.advance(1000);
  shell.dataset.detail = "true";
  shell.dataset.slide = "in";
  shiftList(-40);
  shiftDetail(320);
  h.mutate();
  h.advance(1016);
  assert.equal(back.hasAttribute("data-wait"), true);
  assert.equal(send.hasAttribute("data-wait"), true);
  shiftList(-90);
  shiftDetail(120);
  h.mutate();
  h.advance(1180);
  shiftList(null);
  shiftDetail(0);
  delete shell.dataset.slide;
  h.mutate();
  h.advance(1336);
  assert.equal(back.hasAttribute("data-wait"), true, "still within 500 ms of the open tap");
  h.advance(1499);
  assert.equal(h.tap(...h.at(back)), null);
  assert.equal(h.tap(...h.at(send)), null);
  h.advance(1500);
  assert.equal(back.hasAttribute("data-wait"), false, "ready 500 ms after the open tap");
  assert.equal(send.hasAttribute("data-wait"), false);
  assert.equal(h.tap(...h.at(back)), back);
  assert.equal(h.tap(...h.at(send)), send);

  // A short snapped drag pushes #send partly past the right viewport edge and snaps back without re-arming data-wait.
  h.advance(2000);
  shell.dataset.slide = "drag";
  shiftList(-100);
  shiftDetail(48);
  h.mutate();
  h.advance(2050);
  shell.dataset.slide = "snap";
  shiftDetail(16);
  h.mutate();
  h.advance(2150);
  shiftList(null);
  shiftDetail(0);
  delete shell.dataset.slide;
  h.mutate();
  h.advance(2296);
  assert.equal(back.hasAttribute("data-wait"), false, "short snapped drag adds no fresh 500 ms wait");
  assert.equal(send.hasAttribute("data-wait"), false);
  assert.equal(h.tap(...h.at(back)), back);
  assert.equal(h.tap(...h.at(send)), send);

  // A genuine layout shift inside #detail still arms the 500 ms sit-still guard.
  h.advance(3000);
  send.rect = seatBox(337, 720, 44, 44);
  h.mutate();
  h.advance(3016);
  assert.equal(send.hasAttribute("data-wait"), true);
  assert.equal(back.hasAttribute("data-wait"), false);
  assert.equal(h.tap(...h.at(send)), null);
  h.advance(3500);
  assert.equal(send.hasAttribute("data-wait"), false);
  assert.equal(h.tap(...h.at(send)), send);

  // Going Back slides #detail out over 320 ms while #work-list returns from -110 px: card is ready at 500 ms from Back.
  h.advance(4000);
  shell.dataset.detail = "false";
  shell.dataset.slide = "out";
  detail.pointerEvents = "none";
  shiftList(-110);
  shiftDetail(60);
  h.mutate();
  h.advance(4016);
  assert.equal(card.hasAttribute("data-wait"), true);
  shiftList(-30);
  shiftDetail(290);
  h.mutate();
  h.advance(4200);
  shiftList(0);
  shiftDetail(null);
  detail.pointerEvents = undefined;
  delete shell.dataset.slide;
  h.mutate();
  h.advance(4336);
  h.advance(4499);
  assert.equal(card.hasAttribute("data-wait"), true);
  assert.equal(h.tap(...h.at(card)), null);
  h.advance(4500);
  assert.equal(card.hasAttribute("data-wait"), false, "card ready 500 ms after Back, not 820 ms");
  assert.equal(h.tap(...h.at(card)), card);
});

// Phone write identity (T-1950). Exercise the real store entry points and
// answer their transport command, including status polls after a loss.
function phoneWrites(t, agent = working("s")) {
  const made = clusterStore(t, { mailPrompts: true });
  const { store, entry, base } = made;
  Object.assign(entry, { notes: true, starts: true, resumes: true, collects: false });
  entry.pin.grant = "g";
  base.entry = entry;
  base.features.push("write_operations_v1", "dialog", "resume", "archive", "crown", "tag", "workspace", "rename");
  store.onReply(boardOf([card("x", agent, { queue: { entry: "q1" }, queued: "later" })]));
  store.board.selected = "x";
  store.sync();
  const last = (op, command) => {
    const pair = [...base.pending].reverse().find(([, p]) =>
      p.body.op === op && (command === undefined || p.body.command === command));
    assert.ok(pair, op);
    const [id, request] = pair;
    return { id, ...request, reply(result) {
      base.pending.delete(id);
      store.onReply(result, request, id);
    } };
  };
  const lost = () => { base.pending.clear(); store.sessions.lost(); };
  return { ...made, last, lost, target: store.entry, ticket: store.board.current };
}

test("write operation travels only on a supporting destination's envelope", () => {
  const operation = crypto.randomUUID();
  for (const supported of [true, false]) {
    const packets = [];
    const c = Object.assign(new Connection({}), { online: true, next: 1, incarnation: "now",
      features: ["hand_decision_v1", ...(supported ? ["write_operations_v1"] : [])],
      socket: { readyState: WebSocket.OPEN, send: s => packets.push(JSON.parse(s)) }, crypto: { packet: s => s } });
    c.request({ op: "prompt" }, "draft", operation);
    c.request({ op: "answer_decision", operation }, () => {}, operation);
    c.request({ op: "status", command: 1 });
    assert.deepEqual(packets.map(p => p.operation), [supported ? operation : undefined, supported ? operation : undefined, undefined]);
    assert.deepEqual(packets.map(p => p.request.operation), [undefined, operation, undefined]);
  }
});

for (const [op, first, change] of [
  ["rename", { title: "A" }, { title: "B" }],
  ["move", { column: "TODO" }, { column: "TODO", before: "b" }],
  ["tag", { group: 1, name: "bug" }, { group: 1 }],
  ["workspace", { worktree: true }, { worktree: false }],
  ["archive", {}, { restore: true }],
  ["crown", { on: true }, { on: false }],
  ["park", { session: "s" }, { session: "t" }],
  ["lower_hand_by_id", { hand: "h", revision: 3 }, { hand: "h", revision: 4 }],
]) test(`write operation for ${op} follows input, then retires`, t => {
  const { store, last, ticket } = phoneWrites(t);
  const write = body => {
    store.edit(ticket, op, body, {});
    const request = last(op);
    assert.ok(request.operation);
    assert.ok(!("operation" in request.body));
    return request;
  };
  const a = write(first);
  assert.equal(write(first).operation, a.operation);
  const b = write(change);
  assert.notEqual(b.operation, a.operation);
  a.reply({ result: "edited" });
  assert.equal(write(change).operation, b.operation, "older reply cannot retire newer input");
  b.reply({ result: "rejected" });
  assert.notEqual(write(change).operation, b.operation);
});

for (const op of ["prompt", "take_back", "send_now", "permission", "dialog"]) {
  test(`write operation for ${op} survives loss, changes with input and retires via status`, t => {
    const advance = submissionClock(t);
    const { store, last, lost, target, ticket } = phoneWrites(t);
    const write = (changed = false) => {
      if (op === "prompt") {
        advance(500);
        target.draft = changed ? "continue!" : "continue";
        store.submitPrompt();
      } else if (op === "permission" || op === "dialog") {
        store.sendInteraction({ op, ticket: "x", session: "s", request: "req", ...(op === "permission"
          ? { decision: changed ? "deny" : "allow" }
          : { response: { answer: "text", text: changed ? "  b\r\nc " : " a " } }) }, target);
      } else {
        ticket.queue.entry = changed ? "q2" : "q1";
        store.queueAction(op);
      }
      const req = last(op);
      assert.ok(req.operation);
      if (op === "dialog") assert.equal(req.body.response.text, changed ? "b\nc" : "a");
      return req;
    };
    const first = write();
    lost();
    assert.equal(write().operation, first.operation);
    lost();
    const next = write(true);
    assert.notEqual(next.operation, first.operation);
    lost();
    store.receipts();
    last("status", next.id).reply({ result: "delivery", status: "unknown" });
    const again = write(true);
    assert.notEqual(again.operation, next.operation);
    again.reply({ result: "delivery", status: op === "prompt" ? "submitted" : "input_sent" });
    advance(500);
    assert.notEqual(write(true).operation, again.operation);
  });
}

test("words typed again for an away terminal are a letter of their own (T-2143)", t => {
  const { store, base, entry, last, mail, lost, target } = phoneWrites(t);
  store.setDraft("continue");
  store.submitPrompt();
  const live = last("prompt");
  lost();
  base.online = store.live = false;
  entry.collects = true;
  // Nobody can tell whether it arrived, so an empty box sends nothing.
  store.submitPrompt();
  assert.equal(mail.filter(m => m.kind === "deposit").length, 0);
  assert.deepEqual(strandedOf(target).map(m => m.text), ["continue"]);
  store.setDraft("continue");
  store.submitPrompt();
  const letter = mail.at(-1).envelope;
  assert.ok(letter.body.operation);
  assert.notEqual(letter.body.operation, live.operation);
  store.clearMailRequests();
  assert.ok(store.deposit(store.letterOf(store.board.current)), "the new socket deposits again");
  assert.deepEqual(mail.at(-1).envelope, letter);
});

test("write operations retire on creation, note write and Tell, even for identical words", t => {
  const { store, last } = phoneWrites(t);
  const file = () => {
    store.fileTicket("ctl-a", { pictures: [] }, { title: "again", description: "", column: "TODO", tags: [] });
    return last("create");
  };
  const create = file();
  assert.ok(create.operation);
  assert.equal(file().operation, create.operation);
  create.reply({ result: "created", ticket: "new", key: "T-new" });
  assert.notEqual(file().operation, create.operation);
  const save = () => {
    store.sendNote("ctl-a", { ticket: "x", text: "again" });
    return last("write_note");
  };
  const note = save();
  assert.ok(note.operation);
  assert.equal(save().operation, note.operation);
  note.reply({ result: "note_written", note: "n", rev: 1 });
  assert.notEqual(save().operation, note.operation);
  const tell = () => { store.tellAgent("x", "n"); return last("tell_agent"); };
  const told = tell();
  assert.ok(told.operation);
  assert.equal(tell().operation, told.operation);
  told.reply({ result: "delivery", status: "submitted" });
  assert.notEqual(tell().operation, told.operation);
});

for (const op of ["start", "resume"]) test(`sheetless ${op} carries a write operation, even on a deliberate repeat`, t => {
  const { store, last } = phoneWrites(t, op === "resume" ? working("s", "exited") : null);
  store.submitPrompt();
  const launch = last(op);
  assert.ok(launch.operation);
  launch.reply({ result: "delivery", status: "provisioning" });
  store.receipts();
  last("status").reply({ result: "rejected" });
  store[op + "Agent"]("x");
  assert.notEqual(last(op).operation, launch.operation);
});

test("write operations for keys, typed lines and delayed Enter are independent", t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { store, last } = phoneWrites(t);
  const ids = [];
  for (let i = 0; i < 2; i++) {
    store.sendKeys({ key: "enter" });
    ids.push(last("keys").operation);
    store.typeLine("same");
    const line = last("keys");
    ids.push(line.operation);
    line.reply({ result: "edited" });
    t.mock.timers.tick(150);
    assert.equal(last("keys").body.key, "enter");
    ids.push(last("keys").operation);
  }
  assert.equal(new Set(ids).size, 6);
});

test("write operations re-stage a PNG after refusal, including the last chunk", async t => {
  const { store, target, last, base } = phoneWrites(t);
  base.features.push("ask_pictures");
  target.draft = "Look [Image #1]";
  target.pictures = [{ n: 1, bytes: new Uint8Array(82_000) }];
  const ids = new Set();
  for (const upload of ["up1", "up2"]) {
    const sent = target.failed.length
      ? store.resendMessage(target, target.failed[0]) : store.sendPicturedPrompt(target, target.pictures, false);
    for (const complete of [false, true]) {
      const piece = last("upload");
      assert.ok(piece.operation);
      ids.add(piece.operation);
      assert.equal(piece.body.complete, complete);
      assert.equal(piece.body.upload, complete ? upload : undefined);
      piece.reply({ result: "uploaded", upload });
      await Promise.resolve();
    }
    await sent;
    const prompt = last("prompt");
    assert.deepEqual(prompt.body.uploads, [upload]);
    ids.add(prompt.operation);
    prompt.reply({ result: "rejected" });
    target.sendUntil = undefined;
    assert.deepEqual(target.failed.map(m => m.pictures.length), [1]);
  }
  assert.equal(ids.size, 6);
});

// Uploads nobody will name are let go at once (T-2145), where they would
// count against the next send for ten minutes.
test("a pictured send that fails, is called off or never leaves lets its uploads go", async t => {
  const { store, target, last, base } = phoneWrites(t);
  base.features.push("ask_pictures", "discard_uploads_v1");
  const gone = () => base.sent.filter((r) => r.op === "discard_uploads").map((r) => r.uploads);
  const begin = () => {
    target.sendUntil = undefined;
    target.draft = "Look [Image #1] [Image #2]";
    target.pictures = [1, 2].map((n) => ({ n, bytes: new Uint8Array(8) }));
    return store.sendPicturedPrompt(target, target.pictures, false);
  };
  const up = async (reply) => {
    last("upload").reply(reply);
    await flushMicrotasks();
  };
  // Refused at the second: the first goes.
  let sent = begin();
  await up({ result: "uploaded", upload: "a1" });
  await up({ result: "rejected", message: "no" });
  await sent;
  assert.deepEqual(gone(), [["a1"]]);
  // The words changed while one is on its way: called off, both go.
  sent = begin();
  await up({ result: "uploaded", upload: "b1" });
  target.draft = "Something else";
  await up({ result: "uploaded", upload: "b2" });
  await sent;
  assert.deepEqual(gone().at(-1), ["b1", "b2"]);
  // The connection drops: kept here, and let go before the next piece.
  sent = begin();
  await up({ result: "uploaded", upload: "c1" });
  base.online = false;
  for (const asking of [...store.askings]) asking.reject(new Error("the connection dropped"));
  await sent;
  assert.equal(gone().length, 2);
  base.online = true;
  const from = base.sent.length;
  sent = begin();
  assert.deepEqual(base.sent.slice(from).map((r) => [r.op, r.uploads]), [["discard_uploads", ["c1"]], ["upload", undefined]]);
  // Everything went up and the words never left.
  await up({ result: "uploaded", upload: "d1" });
  const refused = t.mock.method(store, "sendPrompt", () => false);
  await up({ result: "uploaded", upload: "d2" });
  await sent;
  refused.mock.restore();
  assert.deepEqual(gone().at(-1), ["d1", "d2"]);
  // Taken: the host has them, and nothing is let go.
  const before = gone().length;
  sent = begin();
  await up({ result: "uploaded", upload: "e1" });
  await up({ result: "uploaded", upload: "e2" });
  await sent;
  assert.deepEqual(last("prompt").body.uploads, ["e1", "e2"]);
  assert.equal(gone().length, before);
});

// The links the pictures add count (T-2145, Astra): 32 KiB of words with
// eight pictures passes only without them, so nothing goes up at all.
test("a note or a new ticket too long once its pictures are linked is said before they go up", async t => {
  mockImageDecode(t);
  const { store, base, last } = phoneWrites(t);
  base.features.push("pictures", "filed_pictures", "discard_uploads_v1");
  const ups = () => base.sent.filter((r) => r.op === "upload").length;
  const eight = Array.from({ length: 8 }, (_, n) => ({ name: `${n}.png` }));
  store.noteBook().listed("x", { notes: [{ id: "n", name: "summary", rev: 1 }], description: "Short" }, "one");
  store.editNote("x", "n");
  await store.addPictures(eight);
  const tokens = store.noteDraft.text.slice("Short".length);
  const links = 8 * "(mesimon-attachment:01JABCDEFGHJKMNPQRSTVWXYZ0)".length;
  const fits = "a".repeat(32 * 1024 - tokens.length - links);
  store.noteDraft.text = `${fits}a${tokens}`;
  store.saveNote();
  await flushMicrotasks();
  assert.equal(store.noteDraft.error, "Notes must fit in 32 KiB.");
  assert.equal(ups(), 0);
  // One fewer byte goes, to exactly the limit.
  store.setNoteText(`${fits}${tokens}`);
  store.saveNote();
  for (let n = 0; n < 8; n++) {
    last("upload").reply({ result: "uploaded", upload: `01JABCDEFGHJKMNPQRSTVWXYZ${n}` });
    await flushMicrotasks();
  }
  assert.equal(new TextEncoder().encode(last("write_note").body.text).length, 32 * 1024);
  assert.equal(last("write_note").body.uploads.length, 8);

  store.draft().title = "Long";
  await store.addTicketPictures([{ name: "shot.png" }]);
  store.composer.description = `${"a".repeat(32 * 1024 - 20)} [Image #1]`;
  const before = ups();
  store.sendTicket();
  await flushMicrotasks();
  assert.equal(store.composer.error, "Details must fit in 32 KiB.");
  assert.equal(ups(), before);
});

// Uploaded for a save that did not leave: the sheet names them again on the
// next Save, and lets them go once it closes or drops a picture.
test("a closed note lets go the pictures its save had sent up, and never a stale save's", async t => {
  mockImageDecode(t);
  const { store, base, last } = phoneWrites(t);
  base.features.push("pictures", "discard_uploads_v1");
  const gone = () => base.sent.filter((r) => r.op === "discard_uploads").map((r) => r.uploads);
  store.noteBook().listed("x", { notes: [{ id: "n", name: "summary", rev: 1 }], description: "Short" }, "one");
  store.editNote("x", "n");
  await store.addPictures([{ name: "a.png" }, { name: "b.png" }]);
  const refused = t.mock.method(store, "sendNote", () => "Not saved: the connection dropped.");
  store.saveNote();
  for (const upload of ["one", "two"]) {
    last("upload").reply({ result: "uploaded", upload });
    await flushMicrotasks();
  }
  assert.equal(store.noteDraft.error, "Not saved: the connection dropped.");
  assert.deepEqual(gone(), [], "the open sheet still names them");
  refused.mock.restore();
  store.removePicture(store.noteDraft.pictures[0].n);
  assert.deepEqual(gone(), [["one"]]);
  store.closeNoteSheet();
  assert.deepEqual(gone(), [["one"], ["two"]]);
});

test("an older host is never asked to let an upload go, and is sent a JPEG as a PNG", async t => {
  mockImageDecode(t);
  const { store, target, last, base } = phoneWrites(t);
  base.features.push("ask_pictures");
  const send = async () => {
    target.sendUntil = undefined;
    target.draft = "Look [Image #1]";
    target.pictures = [{ n: 1, type: "image/jpeg", bytes: new Uint8Array([0xff, 0xd8, 0xff]) }];
    const sent = store.sendPicturedPrompt(target, target.pictures, false);
    await flushMicrotasks();
    const { data } = last("upload").body;
    last("upload").reply({ result: "rejected", message: "no" });
    await sent;
    return atob(data).length;
  };
  assert.equal(await send(), 4, "made again by the page's PNG encoder");
  assert.deepEqual(base.sent.filter((r) => r.op === "discard_uploads"), []);
  assert.equal(store.givenUp.size, 0);
  base.features.push("picture_jpeg_v1");
  assert.equal(await send(), 3, "the photo as it is");
});

test("write operations on a summary, Save mine and the saved note's Tell toast", t => {
  const { store, last } = phoneWrites(t);
  const actions = [];
  store.say = (_, __, action) => { if (action) actions.push(action); };
  const row = { id: "n", name: "summary", rev: 1 };
  store.noteBook().listed("x", { notes: [row], description: "- [ ] ship" }, "one");
  store.tickSummary("x", "n", 0);
  const tick = last("write_note");
  assert.ok(tick.operation);
  tick.reply({ result: "note_stale", note: { ...row, rev: 2 } });
  const stale = store.noteMail.pending("ctl-a", "x", "n");
  store.saveMine(stale.id);
  const mine = last("write_note");
  assert.equal(mine.body.rev, 2);
  assert.notEqual(mine.operation, tick.operation);
  mine.reply({ result: "note_written", note: "n", rev: 3 });
  actions.at(-1).run();
  assert.ok(last("tell_agent").operation);
});

test("a save that did not land is edited on the revision it was written on (T-1892)", t => {
  const { store, last } = phoneWrites(t);
  const row = { id: "n", name: "summary", rev: 1 };
  store.noteBook().listed("x", { notes: [row], description: "opened" }, "one");
  store.editNote("x", "n");
  store.setNoteText("mine");
  store.saveNote();
  last("write_note").reply({ result: "rejected", message: "could not save" });
  store.noteBook().listed("x", { notes: [{ ...row, rev: 2 }], description: "theirs" }, "two");
  store.editNote("x", "n");
  assert.equal(store.noteDraft.text, "mine");
  store.saveNote();
  const again = last("write_note");
  assert.equal(again.body.rev, 1, "theirs was never shown, so the host must refuse it");
  again.reply({ result: "note_stale", note: { ...row, rev: 2 } });
  // The strip has said it now: an edit from here saves over theirs.
  store.editNote("x", "n");
  store.saveNote();
  assert.equal(last("write_note").body.rev, 2);
});

// A pictured save of note "n" the host answered `reply`, its words then
// opened again with Edit. `up` answers the next picture's upload.
async function pictureEditedAgain(t, reply, after = () => {}) {
  mockImageDecode(t);
  const { store, last, base } = phoneWrites(t);
  base.features.push("pictures");
  const row = { id: "n", name: "summary", rev: 1 };
  store.noteBook().listed("x", { notes: [row], description: "See [Image #1](mesimon-attachment:old)" }, "one");
  store.editNote("x", "n");
  await store.addPictures([{ name: "shot.png" }]);
  const uploads = () => [...base.pending.values()].filter((p) => p.body.op === "upload").length;
  const up = async (upload) => {
    last("upload").reply({ result: "uploaded", upload });
    await flushMicrotasks();
  };
  store.saveNote();
  await up("first");
  const bytes = store.noteMail.pending("ctl-a", "x", "n").pictures?.[0].bytes;
  const written = last("write_note");
  assert.deepEqual(written.body.uploads, ["first"]);
  written.reply(reply(row));
  after(store);
  store.editNote("x", "n");
  assert.equal(store.noteDraft.text, "See [Image #1](mesimon-attachment:old) [Image #2]", "only the unsaved picture is unlinked");
  assert.deepEqual(store.noteDraft.pictures.map((p) => [p.n, p.bytes]), [[2, bytes]]);
  await flushMicrotasks();
  assert.ok(store.noteDraft.pictures[0].thumb, "its thumbnail is drawn again");
  return { store, base, last, up, uploads };
}
const staleNote = (row) => ({ result: "note_stale", note: { ...row, rev: 2 } });

test("Edit after a stale pictured save sends the picture the host still holds (T-1892)", async (t) => {
  const { store, last, uploads } = await pictureEditedAgain(t, staleNote);
  // Cancel leaves the refused save whole, and Edit opens it again.
  store.closeNoteSheet();
  store.editNote("x", "n");
  store.setNoteText(`${store.noteDraft.text} mine`);
  store.saveNote();
  await flushMicrotasks();
  assert.equal(uploads(), 0, "eight staged pictures are a phone's share: none goes up twice");
  const again = last("write_note");
  assert.deepEqual([again.body.uploads, again.body.rev], [["first"], 2]);
  assert.match(again.body.text, /\[Image #2\]\(mesimon-attachment:first\) mine$/);
  // Stale once more: still there for the next try.
  again.reply({ result: "note_stale", note: { id: "n", name: "summary", rev: 3 } });
  store.saveMine(store.noteMail.pending("ctl-a", "x", "n").id);
  last("write_note").reply({ result: "rejected", message: "attachment upload expired; retry the save" });
  store.editNote("x", "n");
  assert.equal(store.noteDraft.pictures.length, 1, "Save mine keeps the bytes too");
});

test("a stale pictured save's upload is let go with the save, or once another takes its place (T-2145)", async t => {
  for (const drop of [true, false]) {
    const { store, base, last } = await pictureEditedAgain(t, (row) => ({ result: "note_stale", note: { ...row, rev: 2 } }));
    base.features.push("discard_uploads_v1");
    const gone = () => base.sent.filter((r) => r.op === "discard_uploads").map((r) => r.uploads);
    if (drop) {
      const id = store.noteDraft.replaces;
      store.closeNoteSheet();
      assert.deepEqual(gone(), [], "Save mine may still name it");
      store.dropNote(id);
    } else {
      store.removePicture(store.noteDraft.pictures[0].n);
      store.saveNote();
      assert.equal(last("write_note").body.uploads, undefined);
    }
    assert.deepEqual(gone(), [["first"]]);
  }
});

test("Edit sends a picture up again once the host let it go (T-1892)", async (t) => {
  const real = Date.now;
  t.after(() => { Date.now = real; });
  for (const [reply, after] of [
    [staleNote, () => { Date.now = () => real() + 10 * 60_000; }],
    [() => ({ result: "rejected", message: "could not save" }), undefined],
  ]) {
    const { store, last, up } = await pictureEditedAgain(t, reply, after);
    store.saveNote();
    await up("second");
    const again = last("write_note");
    assert.deepEqual(again.body.uploads, ["second"]);
    assert.match(again.body.text, /\[Image #2\]\(mesimon-attachment:second\)$/);
    assert.doesNotMatch(again.body.text, /first/);
    Date.now = real;
  }
});

test("write operations for Archive, Restore and crown Undo belong to their actions", t => {
  const { store, last, ticket } = phoneWrites(t, null);
  const actions = [];
  store.say = (_, __, action) => { if (action) actions.push(action); };
  store.archiveTicket("x");
  const archive = last("archive");
  archive.reply({ result: "edited" });
  actions.pop().run();
  const restore = last("archive");
  assert.ok(restore.body.restore);
  restore.reply({ result: "edited" });
  store.onReply(boardOf([ticket]));
  store.archiveTicket("x");
  const again = last("archive");
  again.reply({ result: "edited" });
  store.onReply(boardOf([ticket]));
  store.crownTicket("x", true);
  const crown = last("crown");
  crown.reply({ result: "edited" });
  actions.pop().run();
  const undo = last("crown");
  assert.equal(undo.body.on, false);
  assert.equal(new Set([archive, restore, again, crown, undo].map(r => r.operation)).size, 5);
});

test("write operations cover all three reroutes and the automatic start after filing", t => {
  const { store, b } = seat(t, { mailPrompts: true });
  const board = store.active.pin.board;
  const item = store.sent.add(board, { title: "file", column: "TODO" }, 1, { id: "c" });
  store.startWhenLanded({ start: true }, item);
  const note = store.noteMail.add(board, { ticket: "u2", text: "note" }, 2, { id: "n" });
  const prompt = store.promptMail.add(board, { ticket: "u2", session: "s2", text: "go" }, { id: "p" });
  const ids = new Set();
  store.rerouting = new Map();
  for (const [kind, row, op] of [["sent", item, "create"], ["note", note, "write_note"], ["prompt", prompt, "prompt"]]) {
    store.rerouting.set(row.id, { kind, item: row, to: HEX("c") });
    store.onRerouted({ id: row.id, removed: true });
    const request = b.pending.get(b.next - 1);
    assert.equal(request.body.op, op);
    assert.ok(request.operation);
    ids.add(request.operation);
  }
  store.onSentReply(item.id, { result: "created", ticket: "new", key: "T-new" });
  store.board.tickets.push(card("new", null));
  store.startLanded(store.board.tickets);
  const launch = [...store.connection.pending.values()].find(p => p.body.op === "start");
  assert.ok(launch.operation);
  ids.add(launch.operation);
  assert.equal(ids.size, 4);
});

for (const op of ["answer_hand", "reply_hand"]) test(`write operation on ${op} matches the normalized hand and ignores late replies`, t => {
  const { store, ticket, base, last } = phoneWrites(t);
  base.features.push("hand_decision_v1", "hand_answers_v2", "hand_recovery_v1");
  ticket.hand_board = "ctl-a";
  const hand = { id: "h", session: "s", kind: "question", actions: ["answer"], revision: 1 };
  if (op === "reply_hand") hand.review = { action: "answer", previous: crypto.randomUUID() };
  const draft = store.handDraft(ticket, hand, true);
  draft.detail = { revision: 1, review: hand.review };
  const answer = words => {
    draft.words = { answer: words };
    store.sendDecision(ticket, hand);
    const req = last(op);
    assert.ok(req.operation);
    assert.equal(req.operation, req.body.operation);
    return req;
  };
  const first = answer("A\r\nB");
  store.lostHandDrafts();
  assert.equal(answer("A\nB").operation, first.operation);
  store.lostHandDrafts();
  const newer = answer("C");
  assert.notEqual(newer.operation, first.operation);
  first.reply({ result: "hand_decision", hand: "h", operation: first.operation });
  assert.ok(draft.pending);
  newer.reply({ result: "hand_decision", hand: "other", operation: newer.operation });
  assert.ok(draft.error);
  const retry = answer("C");
  assert.notEqual(retry.operation, newer.operation);
  retry.reply({ result: "hand_decision", hand: "h", operation: first.operation });
  assert.ok(draft.detail);
  const final = answer("C");
  final.reply({ result: "hand_decision", hand: "h", operation: final.operation });
  assert.equal(draft.detail, undefined);
});

test("write operations normalize batches and isolate a new request, grant or session", t => {
  const { store, target, last, lost, entry } = phoneWrites(t);
  const send = (request, response, session = "s") => {
    store.sendInteraction({ op: "dialog", ticket: "x", request, session, response }, target);
    const req = last("dialog");
    lost();
    assert.ok(req.operation);
    return req;
  };
  const batch = (indices, text) => ({ answer: "answers", answers: [{ answer: "choices", indices }, { answer: "text", text }] });
  const first = send("request", batch([3, 1], "  hi\r\n "));
  assert.deepEqual(first.body.response, batch([1, 3], "hi"));
  assert.equal(send("request", batch([1, 3], "hi")).operation, first.operation);
  const accept = { answer: "accept" };
  const plan = send("plan", accept);
  const trust = send("trust", accept);
  entry.pin.grant = "new";
  const other = send("trust", accept);
  const session = send("trust", accept, "another");
  assert.equal(new Set([first, plan, trust, other, session].map(r => r.operation)).size, 5);
});

test("write operations keep two separately sealed, identical reroutes distinct", t => {
  const { store, b } = seat(t);
  store.rerouting = new Map();
  for (const kind of ["sent", "note"]) {
    const ids = [];
    for (const n of [1, 2]) {
      const id = kind + n;
      const item = kind === "sent" ? store.sent.add("ctl-a", { title: "again", column: "TODO" }, n, { id })
        : store.noteMail.add("ctl-a", { ticket: "u2", text: "again" }, n, { id });
      store.rerouting.set(id, { kind, item, to: HEX("c") });
      store.onRerouted({ id, removed: true });
      ids.push(b.pending.get(item.command).operation);
    }
    assert.notEqual(ids[0], ids[1], kind);
  }
});

test("a pending write operation survives awaiting_delivery but ends at queued or a new incarnation", t => {
  const advance = submissionClock(t);
  const { store, last, target, lost, base } = phoneWrites(t);
  const send = () => {
    advance(500);
    target.draft = "continue";
    store.submitPrompt();
    return last("prompt");
  };
  const first = send();
  first.reply({ result: "delivery", status: "awaiting_delivery" });
  lost();
  const retry = send();
  assert.ok(retry.operation);
  assert.equal(retry.operation, first.operation);
  retry.reply({ result: "delivery", status: "queued" });
  lost();
  const next = send();
  assert.notEqual(next.operation, retry.operation);
  lost();
  base.incarnation = "restarted";
  store.receipts();
  assert.notEqual(send().operation, next.operation);
});

// Slice 2 review. Edits lose their optimistic patch on disconnect and Tell
// has no visible receipt. Both still have an operation to settle.
for (const op of ["move", "tell_agent"]) test(`lost write: ${op} settles quietly before another identical tap`, t => {
  const { store, base, last, said, ticket } = phoneWrites(t);
  const tap = () => {
    if (op === "move") store.moveTicket("x", "DONE");
    else store.tellAgent("x", "n");
    return last(op);
  };
  const first = tap();
  store.receipts();
  assert.ok(!base.sent.some(b => b.op === "status"), "the original request is still in flight");
  base.pending.clear();
  base.online = false;
  store.onLost();
  base.online = store.live = true;
  store.receipts();
  store.receipts();
  const poll = last("status", first.id);
  assert.equal(base.sent.filter(b => b.op === "status").length, 1);
  assert.equal(poll.operation, undefined);
  poll.reply(op === "move" ? { result: "edited" } : { result: "delivery", status: "submitted" });
  assert.deepEqual(said, []);
  store.onReply(boardOf([ticket]));
  assert.notEqual(tap().operation, first.operation);
});

test("lost write: a status miss never announces Told and an uncertain retry keeps its ID", t => {
  const { store, base, last, said } = phoneWrites(t);
  store.tellAgent("x", "n");
  const first = last("tell_agent");
  base.pending.clear();
  store.receipts();
  last("status", first.id).reply({ result: "delivery", status: "awaiting_delivery" });
  store.tellAgent("x", "n");
  const retry = last("tell_agent");
  assert.equal(retry.operation, first.operation);
  base.pending.clear();
  store.receipts();
  last("status", retry.id).reply({ result: "delivery", status: "unknown" });
  assert.deepEqual(said, []);
  store.tellAgent("x", "n");
  assert.notEqual(last("tell_agent").operation, first.operation);
});

test("lost write: a restart retires Move and Tell without polling the new daemon", t => {
  const { store, base, last } = phoneWrites(t);
  store.moveTicket("x", "DONE");
  store.tellAgent("x", "n");
  const told = last("tell_agent");
  base.pending.clear();
  store.onLost();
  base.incarnation = "restarted";
  store.live = true;
  store.receipts();
  assert.equal(store.operations.size, 0);
  assert.ok(!base.sent.some(b => b.op === "status"));
  store.tellAgent("x", "n");
  assert.notEqual(last("tell_agent").operation, told.operation);
});

test("lost write: an asleep peer keeps its Tell until it reconnects or is removed", t => {
  const { store, b, base } = seat(t);
  store.tellAgent("u2", "n");
  const id = b.next - 1;
  assert.equal(b.pending.get(id).body.op, "tell_agent");
  b.pending.clear();
  b.online = false;
  store.receipts();
  assert.equal(store.operations.size, 1);
  assert.ok(!base.sent.some(r => r.op === "status"));
  b.online = true;
  store.onPeerReady(HEX("c"));
  assert.ok(b.sent.some(r => r.op === "status" && r.command === id));
  store.forgetPeer(HEX("c"));
  store.receipts();
  assert.equal(store.operations.size, 0);
});

function lostPeerTell(t) {
  const { store, base, b } = seat(t);
  base.stop();
  const tap = () => {
    store.tellAgent("u2", "n");
    const request = b.pending.get(b.next - 1);
    assert.equal(request.body.op, "tell_agent");
    assert.ok(request.operation);
    return request.operation;
  };
  const first = tap();
  const command = b.next - 1;
  b.pending.clear();
  b.stop();
  store.receipts();
  assert.equal(store.operations.size, 1, "an asleep Studio keeps its unanswered Tell");
  return { store, b, first, command, tap };
}

for (const restart of [false, true]) {
  test(`lost peer write: with the primary asleep, Studio ${restart ? "restarts" : "reconnects"} before the next tap`, t => {
    const { store, b, first, command, tap } = lostPeerTell(t);
    const key = HEX("c");
    if (restart) b.incarnation = "restarted-studio";
    b.online = true;
    store.onPeerReady(key);
    store.onReply(boardOf([card("u2", working("s2"))], { host_device: HEX("b"), host_name: "Studio" }),
      undefined, undefined, key);
    assert.equal(store.live, true);
    const polls = [...b.pending].filter(([, p]) => p.body.op === "status");
    assert.equal(polls.length, restart ? 0 : 1);
    if (!restart) {
      const [[id, poll]] = polls;
      assert.equal(poll.body.command, command);
      assert.equal(store.operations.size, 1, "keep the ID until Studio answers");
      b.pending.delete(id);
      store.onReply({ result: "delivery", status: "submitted" }, poll, id, key);
    }
    assert.equal(store.operations.size, 0);
    assert.notEqual(tap(), first);
  });
}

test("lost peer write: forgetting Studio while the primary sleeps retires its Tell", t => {
  const { store } = lostPeerTell(t);
  store.forgetPeer(HEX("c"));
  store.receipts();
  assert.equal(store.operations.size, 0);
});

test("lost peer write: a known roster can unlink Studio without revoking it", async t => {
  const { store, b } = seat(t);
  await settled();
  store.tellAgent("u2", "n");
  b.pending.clear();
  b.stop();
  store.receipts();
  assert.equal(store.operations.size, 1, "still listed but asleep");
  store.onReply(boardOf([], { team_board: HEX("7"), host_device: HEX("a") }));
  assert.equal(store.peersKnown(), true);
  assert.equal(store.cluster.host(HEX("c")), undefined);
  assert.equal(store.goneHost(HEX("c")), false);
  store.receipts();
  assert.equal(store.operations.size, 0);
});

test("lost peer write: switching back keeps Studio's Tell while readPeers is pending", async t => {
  const { store, entry } = seat(t);
  await settled();
  store.tellAgent("u2", "n");
  const [write] = store.operations.values();
  t.mock.method(store, "detail", () => {});
  store.storage.readBoard = async () => undefined;
  store.identity.boards.push({ pin: { board: "other" }, title: "Other" });
  store.switchBoard("other");
  store.receipts();
  const gate = Promise.withResolvers();
  store.storage.readPeers = () => gate.promise;
  store.switchBoard(entry.pin.board);
  assert.equal(store.peersKnown(), false);
  assert.equal(store.cluster.host(HEX("c")), undefined);
  store.receipts();
  assert.deepEqual([...store.operations.values()], [write]);
  gate.resolve({ peers: [studioKept] });
  await settled();
  assert.ok(store.cluster.host(HEX("c")));
  store.receipts();
  assert.deepEqual([...store.operations.values()], [write]);
});

test("lost write: a pending status covers a retry and cannot retire a newer edit", t => {
  const { store, ticket, base, last } = phoneWrites(t);
  const rename = title => {
    store.edit(ticket, "rename", { title }, {});
    return last("rename");
  };
  const first = rename("one");
  base.pending.clear();
  store.receipts();
  const poll = last("status", first.id);
  const retry = rename("one");
  assert.equal(retry.operation, first.operation);
  store.receipts();
  assert.equal(base.sent.filter(b => b.op === "status").length, 1);
  const changed = rename("two");
  poll.reply({ result: "edited" });
  assert.equal(rename("two").operation, changed.operation);
});

// Slice 3. Drive the store clock independently of the connection and its replies.
function submissionClock(t) {
  t.mock.timers.enable({ apis: ["Date", "setTimeout"], now: 10000 });
  return ms => t.mock.timers.tick(ms);
}

function answering(t, kind = "dialog") {
  const advance = submissionClock(t);
  const agent = request => ({ ...working("s", "needs attention"), [kind]: { request } });
  const ctx = phoneWrites(t, agent("one"));
  const { store, base, target, last } = ctx;
  const op = kind === "permission" ? kind : "dialog";
  const show = (request, field = kind) => store.onReply(boardOf([
    card("x", { ...working("s", "needs attention"), [field]: { request } }),
  ]));
  const tap = (value, request = "one") => {
    const body = { ticket: "x", session: "s", op, request };
    if (op === "permission") body.decision = value;
    else body.response = typeof value === "number" ? { answer: "choice", index: value } : value;
    return store.sendInteraction(body, target);
  };
  const count = () => base.sent.filter(r => r.op === op).length;
  const settle = status => last(op).reply(status === "rejected" ? { result: "rejected" } : { result: "delivery", status });
  return { ...ctx, advance, show, tap, count, settle };
}

test("submission: Yes, No, Yes remembers both confirmations until a new request", t => {
  const { tap, count, settle, advance, show } = answering(t);
  tap(0);
  settle("answered");
  advance(570);
  tap(1);
  assert.equal(count(), 2);
  settle("answered");
  advance(570);
  tap(0);
  tap(1);
  assert.equal(count(), 2);
  show("two");
  tap(0, "two");
  assert.equal(count(), 3);
});

for (const op of ["dialog", "permission"]) test("helper answers follow the ticket holder and the visible " + op, t => {
  const { store, base } = phoneWrites(t);
  const helper = { ...working("h", "needs attention"), name: "reviewer", [op]: { request: "9", shown: "h9" } };
  const ticket = card("x", working("s"), { helpers: [helper] });
  store.onReply(boardOf([ticket]));
  const target = store.entryFor(ticket, "h");
  const holder = { online: true, features: [op, "answer_shown_v1", "helper_agents_v1"] };
  base.features.push("helper_answers_v1", ...holder.features);
  store.via = id => { assert.equal(id, "x"); return holder; };
  const choice = op === "permission" ? { decision: "allow" } : { response: { answer: "choice", index: 0 } };
  const tap = shown => store.sendInteraction({ ticket: "x", session: "h", op, request: "9", shown, ...choice }, target);
  assert.equal(tap("h9"), false);
  holder.features.push("helper_answers_v1");
  assert.equal(tap("other-seat"), false);
  assert.equal(tap(undefined), false);
  assert.equal(store.helperAnswerBlock(ticket, { ...helper, answer_blocked: "pending" }), "pending");
  assert.equal(store.helperAnswerBlock(ticket, { ...helper, blocked: "viewer" }), "viewer");
  assert.ok(!store.helperAnswerBlock(ticket, helper));
  assert.equal(target.answer, undefined);
});

for (const op of ["dialog", "permission"]) test("submission: a new card at the same request takes its own " + op, t => {
  const { store, target, count, settle, advance } = answering(t, op);
  const choice = op === "permission" ? { decision: "allow" } : { response: { answer: "choice", index: 0 } };
  const show = shown => store.onReply(boardOf([
    card("x", { ...working("s", "needs attention"), [op]: { request: "9", shown } }),
  ]));
  const tap = shown => store.sendInteraction({ ticket: "x", session: "s", op, request: "9", shown, ...choice }, target);
  show("a");
  tap("a");
  settle(op === "permission" ? "decision_sent" : "answered");
  advance(570);
  tap("a");
  assert.equal(count(), 1);
  show("b");
  if (op === "dialog") assert.equal(pickedOption(target, { request: "9", shown: "b" }, 0), false, "A's mark is not B's");
  tap("b");
  assert.equal(count(), 2);
});

for (const kind of ["dialog", "permission", "trust"]) {
  test("submission: cached and omitted frames preserve " + kind + " through loss", t => {
    const { store, show, tap, count, settle, advance } = answering(t, kind);
    const answer = kind === "permission" ? "allow" : { answer: "accept" };
    tap(answer);
    settle(kind === "permission" ? "decision_sent" : "answered");
    store.onLost();
    store.board.update(store.board.snapshot(), { cached: true });
    store.sync();
    assert.equal(store.entry.session, "s");
    assert.equal(store.board.current.agent[kind], undefined);
    store.onReply(boardOf([card("x", { ...working("s", "needs attention"), [kind + "_omitted"]: true },
      { detail_omitted: true })]));
    advance(600);
    show("one");
    tap(answer);
    assert.equal(count(), 1);
    // Seeing the replacement, even without tapping it, ends the old confirmation.
    show("two");
    show("one");
    tap(answer);
    assert.equal(count(), 2);
  });
}

test("submission: a trust request replaces a dialog, independently of a permission", t => {
  const { store, target, tap, show, count, settle, advance, last } = answering(t);
  const accept = { answer: "accept" };
  tap(accept);
  settle("answered");
  show("p", "permission");
  store.sendInteraction({ ticket: "x", session: "s", op: "permission", request: "p", decision: "allow" }, target);
  last("permission").reply({ result: "delivery", status: "decision_sent" });
  advance(550);
  show("one");
  tap(accept);
  assert.equal(count(), 1);
  show("trust", "trust");
  show("one");
  tap(accept);
  assert.equal(count(), 2);
});

for (const first of ["allow", "deny"]) test("submission: decision_sent closes every choice after " + first, t => {
  const { tap, count, settle, advance, show } = answering(t, "permission");
  tap(first);
  settle("decision_sent");
  advance(570);
  const denied = tap("deny");
  const approved = tap("allow");
  assert.equal(count(), 1);
  assert.equal(denied, false);
  assert.equal(approved, false);
  show("two");
  assert.equal(tap("deny", "two"), true);
  assert.equal(count(), 2);
});

for (const status of ["input_sent", "unknown", "rejected"]) {
  test("submission: " + status + " suppresses the same answer at 499 ms but allows it at 500", t => {
    const { tap, count, last, settle, advance } = answering(t);
    tap(0);
    const id = last("dialog").operation;
    settle(status);
    advance(120);
    tap(1);
    assert.equal(count(), 2, "a different answer is immediate");
    settle(status);
    advance(379);
    tap(0);
    assert.equal(count(), 2);
    advance(1);
    tap(0);
    assert.equal(count(), 3);
    assert.notEqual(last("dialog").operation, id);
  });
}

for (const kind of ["dialog", "permission"]) test("submission: " + kind + " retries immediately on reconnect", t => {
  const { store, base, tap, count, last, settle, advance } = answering(t, kind);
  const choice = kind === "dialog" ? 1 : "deny";
  tap(choice);
  settle("unknown");
  advance(120);
  tap(choice);
  assert.equal(count(), 1);
  advance(380);
  tap(choice);
  const id = last(kind).operation;
  advance(80);
  base.pending.clear();
  store.onLost();
  advance(120);
  store.live = true;
  store.receipts();
  advance(150);
  tap(choice);
  assert.equal(count(), 3);
  assert.equal(last(kind).operation, id, "the first attempt may have landed");
});

test("submission: equivalent batches stay confirmed, changed text sends", t => {
  const { tap, count, settle, advance } = answering(t);
  const batch = (indices, text) => ({ answer: "answers", answers: [
    { answer: "choices", indices }, { answer: "text", text },
  ] });
  tap(batch([2, 1], " hi\r\nthere "));
  settle("answered");
  advance(700);
  tap(batch([1, 2], "hi\nthere"));
  assert.equal(count(), 1);
  tap(batch([1, 2], "hi"));
  assert.equal(count(), 2);
});

for (const route of ["live", "mail"]) test("submission: the same words typed after a lost Send, " + route, t => {
  const advance = submissionClock(t);
  const { store, base, last, lost, entry, mail } = phoneWrites(t);
  store.setDraft("continue");
  store.submitPrompt();
  const first = last("prompt");
  lost();
  if (route === "mail") {
    base.online = store.live = false;
    entry.collects = true;
  }
  const count = () => base.sent.filter(r => r.op === "prompt").length + mail.filter(m => m.kind === "deposit").length;
  advance(600);
  store.submitPrompt();
  assert.equal(count(), 1, "the box is empty: Send repeats nothing");
  store.setDraft("continue");
  store.submitPrompt();
  assert.equal(count(), 2);
  // Live, the host is told it is the same write while nobody knows (T-1950).
  if (route === "live") assert.equal(last("prompt").operation, first.operation);
});

test("submission: Try again sends once however often it is pressed", t => {
  const advance = submissionClock(t);
  const { store, base, last, target } = phoneWrites(t);
  store.setDraft("continue");
  store.submitPrompt();
  const first = last("prompt");
  first.reply({ result: "rejected" });
  const [message] = target.failed;
  const count = () => base.sent.filter(r => r.op === "prompt").length;
  advance(499);
  store.resendMessage(target, message);
  assert.equal(count(), 1);
  advance(1);
  store.resendMessage(target, message);
  store.resendMessage(target, message);
  advance(600);
  store.resendMessage(target, message);
  assert.equal(count(), 2);
  assert.notEqual(last("prompt").operation, first.operation, "the refusal settled the first");
  assert.deepEqual(target.failed, []);
});

for (const outcome of ["pending", "edited", "rejected", "lost"]) test("submission: Stop after " + outcome + " sends one Escape until settled and 500 ms", t => {
  const advance = submissionClock(t);
  const { store, last, base, lost } = phoneWrites(t);
  const escapes = () => base.sent.filter(r => r.key === "escape").length;
  store.stopTurn();
  const first = last("keys");
  if (outcome === "lost") {
    lost();
    store.lostStops();
  } else if (outcome !== "pending") first.reply({ result: outcome });
  advance(outcome === "pending" ? 700 : 499);
  store.stopTurn();
  assert.equal(escapes(), 1);
  if (outcome === "pending") first.reply({ result: "edited" });
  else advance(1);
  store.stopTurn();
  assert.equal(escapes(), 2);
  assert.notEqual(last("keys").operation, first.operation);
  store.onReply(boardOf([card("x", working("s2"))]));
  store.stopTurn();
  assert.equal(escapes(), 3, "another session can stop immediately");
});

test("submission: a late status confirms Yes without replacing the newer No receipt", t => {
  const { store, last, tap, count, settle, advance, lost, target } = answering(t);
  tap(0);
  const first = last("dialog");
  lost();
  store.receipts();
  const status = last("status", first.id);
  tap(1);
  settle("unknown");
  status.reply({ result: "delivery", status: "answered" });
  assert.equal(target.answer.status, "unknown");
  advance(510);
  tap(0);
  assert.equal(count(), 2);
  tap(1);
  assert.equal(count(), 3);
});

test("submission: a refused letter keeps its bubble, and the box is free for the next words", t => {
  const advance = submissionClock(t);
  const { store, entry, base, mail } = phoneWrites(t);
  entry.collects = true;
  base.online = store.live = false;
  store.setDraft("first");
  store.submitPrompt();
  const item = store.letterOf(store.board.current);
  store.onPromptMail({ kind: "refused", code: "capacity" }, item);
  assert.equal(store.entry.draft, "");
  assert.deepEqual(store.entry.failed.map(m => [m.text, m.why]), [["first", "too much waits at the relay"]]);
  assert.equal(store.nextFor(store.entry, store.entry.failed[0]), "wait", "Try again stays, off, while the terminal is away");
  advance(100);
  store.submitPrompt();
  const texts = () => mail.filter(m => m.kind === "deposit").map(m => m.envelope.body.text);
  assert.deepEqual(texts(), ["first"]);
  store.setDraft("second");
  store.submitPrompt();
  assert.deepEqual(texts(), ["first", "second"]);
});

test("submission: a background card sees replacements even while another ticket is open", t => {
  const { store, tap, count, settle, advance } = answering(t);
  tap(0);
  settle("answered");
  const show = request => store.onReply(boardOf([
    card("y", working("other")), card("x", { ...working("s", "needs attention"), dialog: { request } }),
  ]));
  show("one");
  store.board.selected = "y";
  store.sync();
  advance(550);
  tap(0);
  assert.equal(count(), 1);
  show("two");
  show("one");
  assert.equal(store.entry.ticket, "y");
  tap(0);
  assert.equal(count(), 2);
});

test("submission: an outstanding mail confirmation cannot repeat a dropped live Send", t => {
  const advance = submissionClock(t);
  const { store, base, lost, entry, mail } = phoneWrites(t);
  store.setDraft("hello");
  store.submitPrompt();
  lost();
  base.online = store.live = false;
  entry.collects = true;
  store.awayAsk = { ticket: "x" };
  store.confirmAway();
  assert.equal(mail.filter(m => m.kind === "deposit").length, 0);
  advance(500);
  store.submitPrompt();
  assert.equal(mail.filter(m => m.kind === "deposit").length, 0);
});

for (const kind of ["permission", "dialog"]) test("submission: only a matching ticket_detail can replace a confirmed " + kind, t => {
  const { store, base, last, tap, count, settle, advance } = answering(t, kind);
  base.features.push("ticket_detail");
  const choice = kind === "permission" ? "deny" : 0;
  tap(choice);
  settle(kind === "permission" ? "decision_sent" : "answered");
  advance(600);
  const compact = stamp => store.onReply(boardOf([card("x", {
    ...working("s", "needs attention"), [kind + "_omitted"]: true,
  }, { detail_omitted: true, detail_stamp: stamp })]));
  const detail = (stamp, request) => last("ticket_detail").reply({
    result: "ticket_detail", ticket: card("x", {
      ...working("s", "needs attention"), [kind]: { request },
    }, { detail_stamp: stamp }),
  });
  compact("old");
  compact("current");
  detail("old", "obsolete");
  detail("current", "one");
  assert.equal(store.currentTicket.agent[kind].request, "one");
  tap(choice);
  assert.equal(count(), 1);
  compact("new");
  detail("new", "two");
  assert.equal(store.currentTicket.agent[kind].request, "two");
  compact("back");
  detail("back", "one");
  tap(choice);
  assert.equal(count(), 2);
});

test("Phone Inbox sentence heading and hand kind labels cover 0, 1, several, >12 and partial boards (T-1939)", async () => {
  const { inboxHandKind, needsSentence } = await import("./lists.js");
  assert.equal(needsSentence(0), "Nothing needs you");
  assert.equal(needsSentence(0, { cached: false, omitted: 0, search: "", filter: "all" }), "Nothing needs you");
  assert.equal(needsSentence(1), "One thing needs you");
  assert.equal(needsSentence(2), "Two things need you");
  assert.equal(needsSentence(4), "Four things need you");
  assert.equal(needsSentence(12), "Twelve things need you");
  assert.equal(needsSentence(13), "13 things need you");

  // B4: partial, omitted, filtered or cached boards never claim "Nothing needs you",
  // while keeping BoardState.snapshot()'s local storage boundary intact.
  const live = new BoardState();
  live.update({
    title: "B",
    columns: ["TODO"],
    omitted: 1,
    tickets: [
      {
        id: "t1",
        key: "T-1",
        title: "Open hand",
        column: "TODO",
        agent: { session: "s1", provider: "claude", state: "idle", since: 100, promptable: true },
        hand: { reason: "Pick one", more: 1 },
        person_hands: [{ id: "h1", kind: "decision", waits: true }, { id: "h2", kind: "step", waits: true }],
      },
    ],
  });
  const snap = live.snapshot();
  assert.equal(snap.tickets[0].hand, undefined, "storage boundary keeps hands out of local snapshot");
  assert.equal(snap.tickets[0].person_hands, undefined, "storage boundary keeps person_hands out of local snapshot");
  const cached = new BoardState();
  cached.update({ ...snap, omitted: 0 }, { cached: true, receivedAt: 1000 });
  assert.equal(cached.sections().needs.length, 0);
  assert.equal(needsSentence(0, cached), "", "cached board does not claim Nothing needs you");
  assert.equal(needsSentence(0, { cached: false, omitted: 1, search: "" }), "", "omitted board does not claim Nothing needs you");
  assert.equal(needsSentence(0, { cached: false, omitted: 0, search: "T-2" }), "", "filtered board does not claim Nothing needs you");
  assert.equal(needsSentence(1, cached), "One thing needs you");

  assert.equal(inboxHandKind({}), null);
  assert.deepEqual(inboxHandKind({ hand: { reason: "Plain", more: 0 } }), { text: "Hand", many: false });
  assert.deepEqual(inboxHandKind({ hand: { reason: "Two", more: 1 } }), { text: "2 hands", many: true });
  assert.deepEqual(
    inboxHandKind({
      hand: { reason: "Three", more: 2 },
      person_hands: [
        { id: "h1", kind: "decision", waits: true },
        { id: "h2", kind: "decision", waits: true },
        { id: "h3", kind: "plain", waits: true },
        { id: "h0", kind: "step", waits: false },
      ],
    }),
    { text: "3 hands", many: true },
  );
  assert.deepEqual(
    inboxHandKind({ person_hands: [{ id: "h1", kind: "step", waits: true }] }),
    { text: "Step", many: false },
  );
  assert.deepEqual(
    inboxHandKind({ person_hands: [{ id: "h1", kind: "decision", waits: true }] }),
    { text: "Decision", many: false },
  );
  assert.deepEqual(
    inboxHandKind({ person_hands: [{ id: "h1", kind: "plain", setup: true, waits: true }] }),
    { text: "Setup change", many: false },
  );
});

// ---- T-1980: narrow attachment design (no cached capability flags) ----------

function mockImageDecode(t) {
  t.after(() => {
    delete globalThis.createImageBitmap;
    delete globalThis.OffscreenCanvas;
  });
  globalThis.createImageBitmap = async () => ({ width: 2, height: 2, close() {} });
  globalThis.OffscreenCanvas = class {
    getContext() { return { drawImage() {} }; }
    async convertToBlob() { return { arrayBuffer: async () => new Uint8Array([1, 2, 3, 4]).buffer }; }
  };
}

const flushMicrotasks = () => new Promise((resolve) => setTimeout(resolve, 0));

test("T-1980 (1): picks during reconnect, away or offline stay in the draft with a computer-named wait status and send once live", async (t) => {
  mockImageDecode(t);
  const { store, base, e, mail } = liveBox(t);
  base.features.push("mailbox");
  base.answersUploads = true;
  store.onReady(store.active);
  store.onReply(boardOf([card("u1", working("s1"))], { host_name: "WSL" }));

  // KEPT_FEATURES is unchanged: no askPictures, askFiles or notePictures cached on the pairing.
  assert.equal("askPictures" in store.active, false);
  assert.equal("askFiles" in store.active, false);
  assert.equal("notePictures" in store.active, false);

  // Real Connection.stop() clears features = [] on socket drop while the OS
  // camera or photo picker is open. Capability is unknown while not live, so
  // picks are never refused.
  base.online = false;
  base.features = [];
  store.onLost();
  store.phase = "reconnecting";
  assert.equal(store.link, "connecting");
  assert.equal(store.offersAskPictures, true);
  assert.equal(store.offersAskFiles, true);
  assert.equal(store.offersNotePictures, true);

  e.draft = "See";
  await store.addPromptPictures([{ name: "shot.png" }]);
  await store.addPromptFiles([{ name: "diag.txt", size: 2, arrayBuffer: async () => new Uint8Array([1, 2]).buffer }]);
  assert.equal(e.draft, "See [Image #1] [diag.txt]");
  assert.equal(e.pictures.length, 2);
  assert.equal(e.delivery, "");
  assert.equal(store.attachmentWaitStatus(), "Attachments wait here · waiting for WSL");

  // Pressing Send while connecting holds words and attachments together in the
  // box, deposits nothing, and never enters uploadingPrompt ("Sending…").
  store.submitPrompt();
  assert.equal(
    e.delivery,
    "Not sent: still connecting to WSL. Attachments go up only while WSL is live; send again once it connects, or remove them to queue the words now.",
  );
  assert.equal(e.uploadingPrompt, undefined);
  assert.equal(e.sending, "");
  assert.equal(e.draft, "See [Image #1] [diag.txt]");
  assert.equal(e.pictures.length, 2);
  assert.deepEqual(mail.filter((f) => f.kind === "deposit"), []);

  // Asleep, relay out of reach, and browser offline each name their real cause.
  store.down = true;
  base.sure = true;
  base.relayReached = true;
  e.sendUntil = undefined;
  store.submitPrompt();
  assert.equal(
    e.delivery,
    "Not sent: WSL is out of reach. Attachments go up only while WSL is live; send again when WSL is back, or remove them to queue the words now.",
  );
  base.relayReached = false;
  e.sendUntil = undefined;
  store.submitPrompt();
  assert.match(e.delivery, /^Not sent: the relay is out of reach\. Attachments go up only while WSL is live;/);
  store.online = false;
  e.sendUntil = undefined;
  store.submitPrompt();
  assert.match(e.delivery, /^Not sent: you’re offline\. Attachments go up only while WSL is live;/);

  // Once WSL reconnects live with ask_pictures and ask_files, the held draft uploads and sends.
  store.online = true;
  store.down = false;
  base.online = true;
  base.features = ["start", "keys", "transcript", "preview", "notes", "pictures", "ask_pictures", "ask_files", "mailbox", "mail_prompts"];
  store.onReady(store.active);
  store.onReply(boardOf([card("u1", working("s1"))], { host_name: "WSL" }));
  assert.equal(store.attachmentWaitStatus(), "");
  e.sendUntil = undefined;
  store.submitPrompt();
  await flushMicrotasks();
  const sent = base.sent.find((r) => r.op === "prompt");
  assert.equal(sent?.uploads?.length, 2);
  assert.match(sent?.text || "", /^See \[Image #1\]\(mesimon-attachment:[^)]+\) \[diag\.txt\]\(mesimon-attachment:[^)]+\)$/);
});

test("T-1980 (2): a holder-only drop or unreachable holder keeps picked pictures and files with a computer-named wait status", async (t) => {
  mockImageDecode(t);
  // MacBook stays live WITHOUT ask_pictures, ask_files or mail_prompts.
  // Studio holds u2 and drops before the picker returns.
  const { store, base, b, entry, mail } = twoAwake(t, { mailPrompts: false });
  entry.collects = false;
  base.features = ["start", "keys", "transcript", "preview", "notes"];
  store.onReady(entry);
  b.features = ["start", "keys", "transcript", "preview", "notes", "ask_pictures", "ask_files"];
  b.answersUploads = true;
  store.onPeerReady(HEX("c"));
  store.onReply(boardOf([card("new", null), card("u2", working("s2"))], { host_device: HEX("b"), host_name: "Studio" }),
    undefined, undefined, HEX("c"));

  store.board.selected = "u2";
  store.sync();
  assert.equal(store.offersAskPictures, true);
  assert.equal(store.offersAskFiles, true);

  // Drop only Studio while MacBook stays live without ask flags.
  b.online = false;
  b.features = [];
  store.onPeerLost(HEX("c"));
  assert.equal(store.live, true, "MacBook keeps the board live");
  assert.equal(store.hostLive(store.board.current), false, "Studio is asleep");
  assert.equal(store.offersAskPictures, true);
  assert.equal(store.offersAskFiles, true);

  await store.addPromptPictures([{ name: "shot.png" }]);
  await store.addPromptFiles([{ name: "log.txt", size: 3, arrayBuffer: async () => new Uint8Array([7, 8, 9]).buffer }]);
  assert.equal(store.entry.draft.trim(), "[Image #1] [log.txt]");
  assert.equal(store.entry.pictures.length, 2);
  assert.equal(store.entry.delivery, "");
  assert.equal(store.attachmentWaitStatus(), "Attachments wait here · waiting for Studio");

  // Pressing Send while Studio sleeps holds words and attachments in the box, naming Studio · Asleep.
  store.submitPrompt();
  assert.equal(
    store.entry.delivery,
    "Not sent: Studio · Asleep. Attachments go up only while it is live; send again when Studio is back.",
  );
  assert.equal(store.entry.draft.trim(), "[Image #1] [log.txt]");
  assert.equal(store.entry.pictures.length, 2);
  assert.deepEqual(mail.filter((f) => f.kind === "deposit"), []);
  assert.equal(base.sent.filter((r) => r.op === "upload" || r.op === "prompt").length, 0);

  // Holder out of reach (Mini · Out of reach / NOWHERE) also keeps the pick and names Mini.
  store.onReply(boardOf([card("u1", working("s1"), takenOver(HEX("d"))), card("u3", working("s3")), card("new", null)], {
    team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook", peer_hosts: [studio, mini],
  }));
  store.board.selected = "u1";
  store.sync();
  await store.addPromptPictures([{ name: "mini.png" }]);
  assert.equal(store.entry.pictures.length, 1);
  assert.equal(store.attachmentWaitStatus(), "Pictures wait here · waiting for Mini");
  store.submitPrompt();
  assert.equal(
    store.entry.delivery,
    "Not sent: Mini · Out of reach. Pictures go up only while it is live; send again once this page can reach it.",
  );
  assert.equal(store.entry.pictures.length, 1);
});

test("T-1980 (3): a live capable computer sends pictures to the ticket's own holder, plus plain-mail neighbour after removing a picture", async (t) => {
  mockImageDecode(t);
  // Live capable peer Studio sends pictures even while lead MacBook lacks ask_pictures.
  const { store, base, b, entry, reply } = twoAwake(t, { mailPrompts: true });
  base.features = ["start", "keys", "transcript", "preview", "mailbox", "mail_prompts"];
  store.onReady(entry);
  b.features = ["start", "keys", "transcript", "preview", "ask_pictures", "ask_files"];
  b.answersUploads = true;
  store.onPeerReady(HEX("c"));
  store.onReply(boardOf([card("new", null), card("u2", working("s2"))], { host_device: HEX("b"), host_name: "Studio" }),
    undefined, undefined, HEX("c"));

  store.board.selected = "u2";
  store.sync();
  assert.equal(store.canAskPictures, true);
  assert.equal(store.canAskFiles, true);
  store.entry.draft = "Live to Studio";
  await store.addPromptPictures([{ name: "live.png" }]);
  store.submitPrompt();
  await flushMicrotasks();
  const studioSent = b.sent.find((r) => r.op === "prompt");
  assert.equal(studioSent?.uploads?.length, 1);
  assert.match(studioSent?.text || "", /^Live to Studio \[Image #1\]\(mesimon-attachment:/);
  assert.equal(base.sent.filter((r) => r.op === "upload" || r.op === "prompt").length, 0);
  store.sessions.reply(store.entry, { result: "delivery", status: "submitted" });
  assert.equal(store.entry.draft, "");
  assert.equal(store.entry.pictures.length, 0);

  // Neighbour 1: single live capable computer sends pictures and clears the draft on receipt.
  const single = liveBox(t);
  single.base.answersUploads = true;
  single.e.draft = "Single live";
  await single.store.addPromptPictures([{ name: "one.png" }]);
  single.store.submitPrompt();
  await flushMicrotasks();
  assert.equal(single.base.sent.find((r) => r.op === "prompt")?.uploads?.length, 1);
  single.reply("submitted");
  assert.equal(single.e.draft, "");
  assert.equal(single.e.pictures.length, 0);

  // Neighbour 2: while away with mail_prompts, removing the picture queues plain words to the relay.
  single.base.online = false;
  single.base.features = [];
  single.store.onLost();
  knownAway(single.store);
  single.e.draft = "Queue plain";
  await single.store.addPromptPictures([{ name: "away.png" }]);
  single.e.sendUntil = undefined;
  single.store.submitPrompt();
  assert.equal(single.mail.filter((f) => f.kind === "deposit").length, 0);
  single.store.removePromptPicture(1);
  assert.equal(single.e.draft, "Queue plain");
  single.e.sendUntil = undefined;
  single.store.submitPrompt();
  assert.equal(single.mail.filter((f) => f.kind === "deposit").length, 1);
});

test("T-1980 (4): a live computer lacking the feature gets update/U advice with words and pictures kept, siblings align, and first-use away confirmations never misdiagnose a capable live host", async (t) => {
  mockImageDecode(t);
  const { store, base, e, mail } = liveBox(t);
  let explained = null;
  globalThis.localStorage = {
    getItem: (k) => (k === "mesophon-away-explained" ? explained : null),
    setItem: (k, v) => { if (k === "mesophon-away-explained") explained = v; },
    removeItem: () => {},
  };
  base.answersUploads = true;

  // Live WSL WITHOUT ask_pictures: a held picture in the draft refuses Send
  // with update/U advice naming WSL (never "compatible terminal online"), and
  // keeps words and picture together in the box.
  base.online = true;
  base.features = ["start", "keys", "transcript", "preview", "create", "notes", "mailbox", "mail_prompts"];
  store.onReady(store.active);
  store.onReply(boardOf([card("u1", working("s1"))], { host_name: "WSL" }));
  assert.equal(store.live, true);
  assert.equal(store.offersAskPictures, false, "live host without ask_pictures hides picker in menu");
  assert.equal(store.canAskPictures, false);
  e.pictures = [{ n: 1, bytes: new Uint8Array([1, 2, 3, 4]) }];
  e.draft = "Check screenshot [Image #1]";
  e.sendUntil = undefined;
  store.submitPrompt();
  assert.equal(
    e.delivery,
    "Not sent: pictures need a newer mesimon on WSL. Update mesimon there, or press U on its board if you already updated, then send again.",
  );
  assert.equal(e.draft, "Check screenshot [Image #1]");
  assert.equal(e.pictures.length, 1);
  assert.equal(base.sent.filter((r) => r.op === "upload" || r.op === "prompt").length, 0);
  assert.deepEqual(mail.filter((f) => f.kind === "deposit"), []);

  // Also verify picking while reconnecting followed by live older-host Send.
  e.pictures = [];
  e.draft = "Second screenshot";
  base.online = false;
  base.features = [];
  store.onLost();
  knownAway(store);
  await store.addPromptPictures([{ name: "old.png" }]);
  assert.equal(e.draft, "Second screenshot [Image #1]");
  base.online = true;
  base.features = ["start", "keys", "transcript", "preview", "create", "notes", "mailbox", "mail_prompts"];
  store.onReady(store.active);
  store.onReply(boardOf([card("u1", working("s1"))], { host_name: "WSL" }));
  e.sendUntil = undefined;
  store.submitPrompt();
  assert.match(e.delivery, /pictures need a newer mesimon on WSL/);
  assert.equal(e.draft, "Second screenshot [Image #1]");
  assert.equal(e.pictures.length, 1);

  // Sibling 1: note picture saved when live with "notes" but without "pictures".
  store.editNote("u1", undefined);
  store.noteDraft.text = "Note";
  await store.addPictures([{ name: "note.png" }]);
  assert.equal(store.noteDraft.text, "Note [Image #1]");
  store.saveNote();
  assert.equal(
    store.noteDraft.error,
    "Not saved: pictures need a newer mesimon on WSL. Update mesimon there, or press U on its board if you already updated, then save again.",
  );
  assert.equal(store.noteDraft.pictures.length, 1);
  base.features.push("pictures");
  store.saveNote();
  await flushMicrotasks();
  assert.equal(base.sent.some((r) => r.op === "write_note" && r.uploads?.length === 1), true);

  // Sibling 2: new-ticket picture sent when live with "create" but without "filed_pictures".
  store.openComposer();
  const ticketDraft = store.draft();
  ticketDraft.title = "Pictured bug";
  ticketDraft.description = "See [Image #1]";
  ticketDraft.pictures = [{ n: 1, bytes: new Uint8Array([6, 7]) }];
  store.sendTicket();
  assert.equal(
    ticketDraft.error,
    "Not sent: pictures need a newer mesimon on WSL. Update mesimon there, or press U on its board if you already updated, then send again.",
  );
  assert.equal(ticketDraft.pictures.length, 1);
  base.features.push("filed_pictures");
  store.sendTicket();
  await flushMicrotasks();
  assert.equal(base.sent.some((r) => r.op === "create" && r.uploads?.length === 1), true);

  // First-use away confirmation opened on s1 while away, then WSL reconnects
  // live WITH ask_pictures showing s2's pictured draft: invalidated cleanly,
  // zero deposits, never blames WSL as needing an update or U.
  base.features.push("ask_pictures", "ask_files");
  store.onReady(store.active);
  store.onReply(boardOf([card("u1", working("s2"))], { host_name: "WSL" }));
  store.sync();
  const s2Entry = store.entry;
  s2Entry.pictures = [{ n: 1, bytes: new Uint8Array([1, 2, 3]) }];
  s2Entry.draft = "Look [Image #1]";

  store.onReply(boardOf([card("u1", working("s1"))], { host_name: "WSL" }));
  store.sync();
  base.online = false;
  base.features = [];
  store.onLost();
  knownAway(store);
  store.entry.pictures = [];
  store.entry.draft = "Plain words while away";
  store.entry.sendUntil = undefined;
  store.submitPrompt();
  assert.equal(store.awayAsk.entry, store.entry);

  base.online = true;
  base.features = ["start", "keys", "transcript", "preview", "create", "notes", "pictures", "ask_pictures", "ask_files", "mailbox", "mail_prompts", "filed_pictures"];
  store.onReady(store.active);
  store.onReply(boardOf([card("u1", working("s2"))], { host_name: "WSL" }));
  store.sync();
  store.confirmAway();
  assert.equal(s2Entry.delivery, "", "a confirmation for s1 cannot touch s2");
  assert(!/newer mesimon|press U/i.test(s2Entry.delivery));
  assert.deepEqual(mail.filter((f) => f.kind === "deposit"), []);
  assert.equal(s2Entry.draft, "Look [Image #1]");
  assert.equal(s2Entry.pictures.length, 1);
});

test("T-1980 (5): mail deposits match main across paired reconnect while a peer leads, and Astra's round-2 reload and Forget/re-pair sequences hold", async (t) => {
  // Cold review blocker 1a: MacBook has mailbox + mail_prompts; Studio has neither
  // and reports u2/s2. Drop MacBook so Studio leads, reconnect MacBook with its
  // original features through its snapshot, drop Studio alone, submit on u2:
  // matches main (retains words, zero deposits).
  const fwd = clusterStore(t, { mailPrompts: true });
  fwd.base.features = ["start", "keys", "transcript", "preview", "mailbox", "mail_prompts"];
  fwd.store.onReady(fwd.entry);
  fwd.store.onReply(boardOf([card("u1", working("s1")), card("new", null)],
    { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook", peer_hosts: [studio] }));
  const fb = fwd.peers.get(HEX("c"));
  fb.online = true;
  fb.features = ["start", "keys", "transcript", "preview"];
  fwd.store.onPeerReady(HEX("c"));
  fwd.store.onReply(boardOf([card("new", null), card("u2", working("s2"))], { host_device: HEX("b"), host_name: "Studio" }),
    undefined, undefined, HEX("c"));

  fwd.base.online = false;
  fwd.base.features = [];
  fwd.store.onBaseLost();
  assert.equal(fwd.store.connection, fb);

  fwd.base.online = true;
  fwd.base.features = ["start", "keys", "transcript", "preview", "mailbox", "mail_prompts"];
  fwd.store.onReady(fwd.entry);
  fwd.store.onReply(boardOf([card("u1", working("s1")), card("new", null)],
    { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook", peer_hosts: [studio] }));

  fb.online = false;
  fb.features = [];
  fwd.store.onPeerLost(HEX("c"));
  fwd.store.board.selected = "u2";
  fwd.store.sync();
  fwd.store.entry.draft = "for Studio";
  fwd.store.submitPrompt();
  assert.deepEqual(fwd.mail.filter((f) => f.kind === "deposit"), []);
  assert.equal(fwd.store.entry.draft, "for Studio");

  // Cold review blocker 1b (reverse feature split): MacBook lacks mail, Studio has
  // mailbox + mail_prompts. Drop MacBook so Studio leads, reconnect MacBook through
  // snapshot, drop Studio alone, submit on u2: matches main (1 deposit to Studio).
  const rev = clusterStore(t, { mailPrompts: false });
  rev.entry.collects = false;
  rev.entry.mailPrompts = false;
  rev.base.features = ["start", "keys", "transcript", "preview"];
  rev.store.onReady(rev.entry);
  rev.store.onReply(boardOf([card("u1", working("s1")), card("new", null)],
    { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook", peer_hosts: [studio] }));
  const rb = rev.peers.get(HEX("c"));
  rb.online = true;
  rb.features = ["start", "keys", "transcript", "preview", "mailbox", "mail_prompts"];
  rev.store.onPeerReady(HEX("c"));
  rev.store.onReply(boardOf([card("new", null), card("u2", working("s2"))], { host_device: HEX("b"), host_name: "Studio" }),
    undefined, undefined, HEX("c"));
  rev.base.online = false;
  rev.base.features = [];
  rev.store.onBaseLost();
  rev.base.online = true;
  rev.base.features = ["start", "keys", "transcript", "preview"];
  rev.store.onReady(rev.entry);
  rev.store.onReply(boardOf([card("u1", working("s1")), card("new", null)],
    { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook", peer_hosts: [studio] }));
  rb.online = false;
  rb.features = [];
  rev.store.onPeerLost(HEX("c"));
  rev.store.board.selected = "u2";
  rev.store.sync();
  rev.store.entry.draft = "for Studio";
  rev.store.submitPrompt();
  const revDeposits = rev.mail.filter((f) => f.kind === "deposit");
  assert.equal(revDeposits.length, 1);
  assert.equal(revDeposits[0].board, HEX("c"));
  assert.equal(rev.store.entry.draft, "");

  // Sequence 5a (Astra round-2 blocker 1): real attachMergedPeerStorage + mergePeerRecords.
  // MacBook has no mail; Studio advertises mailbox, mail_prompts and both ask flags
  // and returns u2/s2, then reconnects with those flags absent and drops after Ready
  // before its next snapshot. Reload immediately asleep and submit "hi" on u2.
  const ctx = clusterStore(t, { mailPrompts: false });
  ctx.entry.collects = false;
  ctx.entry.mailPrompts = false;
  const disk = attachMergedPeerStorage(ctx);

  ctx.base.features = ["start", "keys", "transcript", "preview"];
  ctx.store.onReady(ctx.entry);
  ctx.store.onReply(boardOf([card("u1", working("s1")), card("new", null)],
    { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook", peer_hosts: [studio] }));

  const b = ctx.peers.get(HEX("c"));
  b.online = true;
  b.features = ["start", "keys", "transcript", "preview", "mailbox", "mail_prompts", "ask_pictures", "ask_files"];
  ctx.store.onPeerReady(HEX("c"));
  ctx.store.onReply(boardOf([card("new", null), card("u2", working("s2"))], { host_device: HEX("b"), host_name: "Studio" }),
    undefined, undefined, HEX("c"));
  await flushMicrotasks();

  // Studio reconnects WITHOUT mail or ask flags, then drops immediately before snapshot.
  b.online = false;
  b.features = [];
  ctx.store.onPeerLost(HEX("c"));
  b.online = true;
  b.features = ["start", "keys", "transcript", "preview"];
  ctx.store.onPeerReady(HEX("c"));
  b.online = false;
  b.features = [];
  ctx.store.onPeerLost(HEX("c"));
  await flushMicrotasks();

  // Reload into a fresh Store with both computers asleep, reading merged peer storage.
  const reloaded = clusterStore(t, {
    mailPrompts: false,
    awake: false,
    open: false,
    kept: disk.readDiskPeers(),
  });
  reloaded.entry.collects = false;
  reloaded.entry.mailPrompts = false;
  t.mock.method(reloaded.store, "detail", () => {});
  attachMergedPeerStorage(reloaded, disk.readDiskPeers(), disk.readDiskBoard());
  reloaded.store.openBoard(reloaded.entry);
  await flushMicrotasks();
  await flushMicrotasks();

  const u2Reloaded = reloaded.store.board.tickets.find((x) => x.id === "u2");
  assert.equal(u2Reloaded?.agent?.session, "s2");
  reloaded.store.board.selected = "u2";
  reloaded.store.sync();
  assert.equal(reloaded.store.mailsPrompt(u2Reloaded), false);
  reloaded.store.entry.draft = "hi";
  reloaded.store.submitPrompt();
  assert.deepEqual(reloaded.mail.filter((f) => f.kind === "deposit"), []);
  assert.equal(reloaded.store.entry.draft, "hi");

  // Sequence 5b (Astra round-2 blocker 2): MacBook lacks mail and ask flags;
  // Studio advertises all four and goes asleep; MacBook returns an authoritative
  // empty peer_hosts list; Forget the board, then pair MacBook again in the same
  // page and rediscover Studio under the same control-board ID with a new grant
  // and shelf before any new Studio Ready.
  const samePage = clusterStore(t, { mailPrompts: false });
  samePage.entry.collects = false;
  samePage.entry.mailPrompts = false;
  samePage.base.features = ["start", "keys", "transcript", "preview"];
  samePage.store.onReady(samePage.entry);
  samePage.store.onReply(boardOf([card("u1", working("s1"))],
    { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook", peer_hosts: [studio] }));
  const sb = samePage.peers.get(HEX("c"));
  sb.online = true;
  sb.features = ["start", "keys", "transcript", "preview", "mailbox", "mail_prompts", "ask_pictures", "ask_files"];
  samePage.store.onPeerReady(HEX("c"));
  samePage.store.onReply(boardOf([card("u2", working("s2"))], { host_device: HEX("b"), host_name: "Studio" }),
    undefined, undefined, HEX("c"));
  sb.online = false;
  sb.features = [];
  samePage.store.onPeerLost(HEX("c"));

  // Authoritative empty peer list from MacBook, then Forget.
  samePage.store.onReply(boardOf([card("u1", working("s1"))],
    { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook", peer_hosts: [] }));
  samePage.store.Browser = class {
    seed() { return "fresh-seed"; }
    free() {}
    shelf(_pin, item) { return item; }
    mail(_pin, body) { return JSON.stringify({ id: "env-unexpected", pin: JSON.parse(_pin), body: JSON.parse(body) }); }
  };
  await samePage.store.forget();

  // Pair MacBook again in the same Store without mail or ask flags.
  const repaired = { pin: { board: "ctl-a", relay: "wss://relay", grant: "grant-2" }, title: "Repo", collects: false, mailPrompts: false };
  samePage.store.identity.boards.push(repaired);
  samePage.store.crypto = new samePage.store.Browser();
  samePage.base.online = true;
  samePage.base.features = ["start", "keys", "transcript", "preview"];
  samePage.store.onReady(repaired);
  const studioNewGrant = { ...studio, grant: HEX("8") };
  samePage.store.onReply(boardOf([card("u1", working("s1"))],
    { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook", peer_hosts: [studioNewGrant] }));
  samePage.base.online = false;
  samePage.base.features = [];
  samePage.store.onLost();

  // Before any new Studio Ready, bring in Studio's shelf with a new session on u2.
  samePage.store.onShelf(shelfOf(Date.now() + 1000, [card("u2", working("s2-new"), takenOver(HEX("b"), 3000))],
    { host_device: HEX("b"), host_name: "Studio" }), HEX("c"));
  const u2Repaired = samePage.store.board.tickets.find((x) => x.id === "u2");
  assert.equal(u2Repaired?.agent?.session, "s2-new");
  samePage.store.board.selected = "u2";
  samePage.store.sync();
  assert.equal(samePage.store.mailsPrompt(u2Repaired), false);
  samePage.mail.length = 0;
  samePage.store.entry.draft = "for new grant";
  samePage.store.submitPrompt();
  assert.deepEqual(samePage.mail.filter((f) => f.kind === "deposit"), []);
  assert.equal(samePage.store.entry.draft, "for new grant");
});

test("T-1980 (6): two uploads in flight settle cleanly on disconnect without stranding an earlier ticket at Sending…, and peer loss isolates its own uploads", async (t) => {
  // Two pictured sends on u1 and u2 before either upload answers, then one disconnect.
  const { store, base } = liveBox(t);
  base.answersUploads = false;
  store.onReply(boardOf([card("u1", working("s1")), card("u2", working("s2"))]));

  store.board.selected = "u1";
  store.sync();
  const e1 = store.entry;
  e1.pictures = [{ n: 1, bytes: new Uint8Array([1, 2]) }];
  e1.draft = "First [Image #1]";
  const p1 = store.sendPicturedPrompt(e1, e1.pictures, false);
  assert.deepEqual(e1.uploadingPrompt, { text: "First [Image #1]" });
  assert.equal(e1.pictures[0].up, 0);

  store.board.selected = "u2";
  store.sync();
  const e2 = store.entry;
  e2.pictures = [{ n: 1, bytes: new Uint8Array([3, 4]) }];
  e2.draft = "Second [Image #1]";
  const p2 = store.sendPicturedPrompt(e2, e2.pictures, false);
  assert.deepEqual(e2.uploadingPrompt, { text: "Second [Image #1]" });
  assert.equal(e2.pictures[0].up, 0);

  // One disconnect settles both in-flight uploads, unmasks both, clears rings, and keeps both drafts.
  base.online = false;
  store.onLost();
  await flushMicrotasks();
  assert.equal(e1.uploadingPrompt, undefined, "first ticket unmasked on disconnect");
  assert.equal(e2.uploadingPrompt, undefined, "second ticket unmasked on disconnect");
  await Promise.all([p1, p2]);
  assert.equal(store.askings.size, 0);
  assert.equal(store.asking, undefined);
  assert.equal(e1.uploadingPrompt, undefined);
  assert.equal(e2.uploadingPrompt, undefined);
  assert.equal(e1.sending, "");
  assert.equal(e2.sending, "");
  assert.equal(e1.pictures[0].up, undefined);
  assert.equal(e2.pictures[0].up, undefined);
  assert.equal(e1.draft, "First [Image #1]");
  assert.equal(e2.draft, "Second [Image #1]");
  assert.equal(e1.pictures.length, 1);
  assert.equal(e2.pictures.length, 1);

  // Two pending asks per computer: losing MacBook rejects only MacBook's two; Studio's two complete on reply.
  const multi = twoAwake(t);
  multi.base.answersUploads = false;
  multi.b.answersUploads = false;
  const macLost = [];
  const studioDone = [];
  multi.store.ask({ op: "upload" }, multi.base).catch((err) => macLost.push(err.message));
  multi.store.ask({ op: "upload" }, multi.base).catch((err) => macLost.push(err.message));
  multi.store.ask({ op: "upload" }, multi.b).then((r) => studioDone.push(r.upload));
  multi.store.ask({ op: "upload" }, multi.b).then((r) => studioDone.push(r.upload));
  assert.equal(multi.store.askings.size, 4);

  multi.base.online = false;
  multi.store.onBaseLost();
  await flushMicrotasks();
  assert.deepEqual(macLost, ["the connection dropped", "the connection dropped"]);
  assert.equal(multi.store.askings.size, 2);

  for (const [id, pending] of [...multi.b.pending.entries()]) {
    multi.b.pending.delete(id);
    multi.store.onReply({ result: "uploaded", upload: `up-${id}` }, pending, id, HEX("c"));
  }
  await flushMicrotasks();
  assert.equal(studioDone.length, 2);
  assert.equal(multi.store.askings.size, 0);
});

test("T-1980 (7): kept/offline phone neither offers nor accepts prompt pictures, and pictured note saves check and diagnose their own pinned words.conn", async (t) => {
  mockImageDecode(t);

  // 1. Offline kept page, browser offline, and relay unreachable neither offer
  // nor accept prompt pictures/files, and say honestly that the phone is offline.
  for (const mode of ["kept", "nonet", "relay"]) {
    const { store, base, e } = liveBox(t);
    base.online = false;
    base.features = [];
    store.onLost();
    if (mode === "kept") store.kept = true;
    else if (mode === "nonet") store.online = false;
    else {
      store.down = true;
      base.sure = true;
      base.relayReached = false;
    }
    assert.equal(store.phoneOffline, true, mode);
    assert.equal(store.offersAskPictures, false, mode);
    assert.equal(store.offersAskFiles, false, mode);
    assert.equal(store.offersNotePictures, false, mode);

    e.draft = "See";
    await store.addPromptPictures([{ name: "p.png" }]);
    assert.equal(e.draft, "See", mode);
    assert.equal(e.pictures.length, 0, mode);
    assert.match(e.delivery, mode === "relay"
      ? /^Pictures need a connection \(the relay is out of reach\)\. Try again when you’re back online\.$/
      : /^Pictures need a connection \(you’re offline\)\. Try again when you’re back online\.$/);

    await store.addPromptFiles([{ name: "f.txt", size: 1, arrayBuffer: async () => new Uint8Array([1]).buffer }]);
    assert.equal(e.draft, "See", mode);
    assert.equal(e.pictures.length, 0, mode);
    assert.match(e.delivery, mode === "relay"
      ? /^Files need a connection \(the relay is out of reach\)\. Try again when you’re back online\.$/
      : /^Files need a connection \(you’re offline\)\. Try again when you’re back online\.$/);
  }

  // 2. Pictured note checks and diagnoses its own pinned `words.conn` (Astra blocker 3):
  // Give MacBook notes without pictures. Sleep MacBook, start saving "Note [Image #1]"
  // on live Studio (with notes + pictures), hold Studio's upload reply, reconnect
  // MacBook through its snapshot so MacBook leads again, then answer Studio's upload.
  const { store, base, b, entry } = twoAwake(t);
  entry.notes = true;
  base.features = ["start", "keys", "transcript", "preview", "notes"];
  b.features = ["start", "keys", "transcript", "preview", "notes", "pictures"];
  b.answersUploads = false;

  base.online = false;
  base.features = [];
  store.onBaseLost();
  assert.equal(store.connection, b, "Studio leads while MacBook sleeps");

  store.editNote("u2", undefined);
  store.noteDraft.text = "Note";
  await store.addPictures([{ name: "studio-note.png" }]);
  assert.equal(store.noteDraft.text, "Note [Image #1]");
  const saving = store.saveNote();
  await flushMicrotasks();
  const uploadEntries = () => [...b.pending.entries()].filter(([, p]) => p.body?.op === "upload");
  assert.equal(uploadEntries().length, 1, "Studio holds the upload request");

  // Reconnect MacBook WITHOUT pictures through its snapshot so MacBook leads again.
  base.online = true;
  base.features = ["start", "keys", "transcript", "preview", "notes"];
  store.onReady(entry);
  store.onReply(boardOf([card("u1", working("s1")), card("u3", working("s3")), card("new", null)],
    { team_board: HEX("7"), host_device: HEX("a"), host_name: "MacBook", peer_hosts: [studio] }));
  assert.equal(store.connection, base, "MacBook leads again");
  assert.equal(store.canAddPicturesOn(), false, "current lead MacBook lacks pictures");

  // Answer Studio's upload: Studio stays live and capable, so write_note leaves on Studio!
  for (const [id, pending] of uploadEntries()) {
    b.pending.delete(id);
    store.onReply({ result: "uploaded", upload: "studio-note-pic" }, pending, id, HEX("c"));
  }
  await saving;
  await flushMicrotasks();
  assert.equal(store.noteDraft, undefined, "note saved cleanly without blaming MacBook");
  const written = b.sent.find((r) => r.op === "write_note");
  assert.deepEqual(written?.uploads, ["studio-note-pic"]);
  assert.match(written?.text || "", /^Note \[Image #1\]\(mesimon-attachment:studio-note-pic\)$/);
  assert.equal(base.sent.some((r) => r.op === "upload" || r.op === "write_note"), false);

  // Negative checks on pinned `words.conn`: even when MacBook leads WITH pictures,
  // a write pinned to Studio checks and names Studio (or "your computer" if unnamed),
  // never MacBook.
  base.features = ["start", "keys", "transcript", "preview", "notes", "pictures"];
  b.features = ["start", "keys", "transcript", "preview", "notes"];
  assert.equal(store.canAddPicturesOn(), true, "lead MacBook has pictures");
  assert.equal(
    store.sendNote("ctl-a", { ticket: "u2", text: "Note", uploads: ["u1"], conn: b }),
    "Not saved: pictures need a newer mesimon on Studio. Update mesimon there, or press U on its board if you already updated, then save again.",
  );

  // If Studio has no display name, fallback never borrows MacBook's hostName.
  store.cluster.host(HEX("c")).name = "";
  store.peerLists.set("ctl-a", [{ ...studio, name: "" }]);
  assert.equal(
    store.sendNote("ctl-a", { ticket: "u2", text: "Note", uploads: ["u1"], conn: b }),
    "Not saved: pictures need a newer mesimon on your computer. Update mesimon there, or press U on its board if you already updated, then save again.",
  );

  // If pinned Studio dropped while MacBook stays live lead, diagnosis names Studio.
  store.cluster.host(HEX("c")).name = "Studio";
  b.online = false;
  assert.equal(
    store.sendNote("ctl-a", { ticket: "u2", text: "Note", uploads: ["u1"], conn: b }),
    "Not saved: Studio is out of reach. Pictures go up only while Studio is live; save again when Studio is back.",
  );
});

test("Settings names the computer's own mesimon live alone, and what a restart became (T-1994)", (t) => {
  t.after(() => {
    delete globalThis.document;
    delete globalThis.matchMedia;
  });
  globalThis.document = { hidden: false };
  globalThis.matchMedia = () => ({ matches: true });
  const board = new BoardState();
  const host = { build: "0.1.0-beta.31", rebuilt: true, release: "v0.1.0-beta.32", restartable: true, stray: "x" };
  board.update({ title: "Board", columns: ["TODO"], tickets: [], host_update: host });
  assert.deepEqual(board.hostUpdate, {
    build: "0.1.0-beta.31", rebuilt: true, release: "v0.1.0-beta.32", brew: false, restartable: true, stage: "", failed: "",
  });
  // A remembered board never offers a restart.
  const remembered = new BoardState();
  remembered.update(board.snapshot(), { cached: true });
  assert.equal(remembered.hostUpdate, undefined);
  // N4: a live answer that leaves it out (an older computer of the seat)
  // offers none, whatever the last computer said; nor does one that is no word.
  board.update({ title: "Board", columns: ["TODO"], tickets: [] });
  assert.equal(board.hostUpdate, undefined, "the last computer's row stayed");
  board.update({ title: "Board", columns: ["TODO"], tickets: [], host_update: { build: 31 } });
  assert.equal(board.hostUpdate, undefined, "a build that is no word is no answer");
  board.update({ title: "Board", columns: ["TODO"], tickets: [], host_update: host });

  const store = new Store(null);
  const said = [];
  store.say = (text) => said.push(text);
  store.emit = () => {};
  store.board = board;
  // An old refusal still on screen is not this press's.
  store.restartAsked = { from: "0.1.0-beta.31", taken: false };
  board.hostUpdate = { ...board.hostUpdate, failed: "the new mesimon would not start" };
  store.noticeRestart();
  assert.deepEqual(said, []);
  store.restartAsked.taken = true;
  store.noticeRestart();
  assert.deepEqual(said, ["Not restarted: the new mesimon would not start"]);
  assert.equal(store.restartAsked, undefined);
  // Taken, under way, then a live board with nothing under way: the next daemon's.
  store.restartAsked = { from: "0.1.0-beta.31", taken: true };
  board.hostUpdate = { ...board.hostUpdate, failed: "", stage: "restarting" };
  store.noticeRestart();
  assert.equal(said.length, 1);
  board.hostUpdate = { ...board.hostUpdate, stage: "", build: "0.1.0-beta.31", rebuilt: false };
  store.noticeRestart();
  assert.deepEqual(said.slice(1), ["Your terminal runs 0.1.0-beta.31"]);
  assert.equal(store.restartAsked, undefined);

  // Walk row 5: with Settings open, whose sheet covers a phone's toast, the
  // outcome is said in the row; closed, by the toast.
  store.settingsOpen = true;
  store.restartAsked = { from: "0.1.0-beta.31", taken: true };
  board.hostUpdate = { ...board.hostUpdate, failed: "the new mesimon would not start" };
  store.noticeRestart();
  assert.equal(said.length, 2, "a toast under the sheet");
  assert.equal(store.restartSaid, "Not restarted: the new mesimon would not start");
  store.armRestart("restart");
  assert.equal(store.restartSaid, undefined, "a new press clears it");
  store.settingsOpen = false;
  store.sayRestart("Your terminal runs 0.1.0-beta.32");
  assert.deepEqual(said.slice(2), ["Your terminal runs 0.1.0-beta.32"]);
  assert.equal(store.restartSaid, undefined);
});

test("A restart press its terminal never answered says only that (T-1994 N6)", (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  t.after(() => {
    delete globalThis.document;
    delete globalThis.matchMedia;
  });
  globalThis.document = { hidden: false };
  globalThis.matchMedia = () => ({ matches: true });
  const store = new Store(null);
  const said = [];
  store.say = (text) => said.push(text);
  store.emit = () => {};
  store.board = { hostUpdate: { build: "0.1.0-beta.31", rebuilt: true, restartable: true, release: "", brew: false, stage: "", failed: "" } };
  store.live = true;
  const sent = [];
  let answer;
  store.write = (_conn, body, reply) => (sent.push(body), (answer = reply), 1);
  store.restartHost("restart");
  assert.deepEqual(sent, [{ op: "restart" }]);
  t.mock.timers.tick(29000);
  assert.deepEqual(said, []);
  t.mock.timers.tick(1000);
  assert.deepEqual(said, ["No answer from your terminal yet"], "never 'nothing restarted': the answer alone may be lost");
  assert.equal(store.restartAsked, undefined);
  // Answered in time: no such words.
  store.restartHost("restart");
  answer({ result: "delivery", status: "restarting" });
  t.mock.timers.tick(30000);
  assert.equal(said.length, 1);
});

test("handDraftContent and openDecision preserve note-only and same-kind revised drafts without implied Done or stale options", async (t) => {
  t.after(() => { delete globalThis.matchMedia; });
  globalThis.matchMedia = () => ({ matches: true });
  const { handDraftContent } = await import("./transcript.js");
  // Note-only drafts on both step (report: false) and decision (choice: "") keep the note with no implied Done.
  assert.deepEqual(handDraftContent({ detail: { revision: 1 }, mode: "done", handKind: "step", report: false, note: "Do not restart until QA" }),
    { note: "Do not restart until QA" });
  assert.deepEqual(handDraftContent({ detail: { revision: 1 }, mode: "answer", handKind: "decision", choice: "", note: "Wait for QA" }),
    { note: "Wait for QA" });
  // Neighbours: explicit desktop Done report and picked decision option still include their text.
  assert.deepEqual(handDraftContent({ detail: { revision: 1 }, mode: "done", handKind: "step", report: true, note: "Done note" }),
    { text: "I’ve done it", note: "Done note" });
  assert.deepEqual(handDraftContent({ detail: { revision: 1 }, mode: "answer", handKind: "decision", choice: "QA", note: "Pick note" }),
    { text: "QA", note: "Pick note" });
  assert.equal(handDraftContent({ detail: { revision: 1 }, mode: "done", handKind: "step", report: false, note: "   " }), undefined);

  const requests = [];
  const conn = {
    online: true,
    nowhere: false,
    generation: 1,
    features: ["hand_decision_v1", "hand_answers_v2", "hand_recovery_v1"],
    request(body, cb) { requests.push({ body, reply: cb }); return requests.length; },
  };
  const liveHand = { id: "h1", session: "s1", asker: "codex", kind: "step", revision: 1, status: "open", waits: true, actions: ["done", "answer", "clarify"] };
  const ticketObj = { id: "t1", hand_board: "holder", agent: { session: "s1" }, person_hands: [liveHand] };
  const store = Object.assign(Object.create(Store.prototype), {
    live: true,
    active: { pin: { board: "b1", grant: "g1" } },
    board: { tickets: [ticketObj] },
    handDrafts: new Map(),
    sessions: { entries: new Map() },
    boardAllows: () => true,
    decisionConnection: () => conn,
    showHand() {},
    refresh() {},
    emit() {},
  });

  // Tap Clarify while initial hand_detail is still loading: mode switches to clarify without sending a second read.
  store.openDecision(ticketObj, liveHand, "done");
  assert.equal(requests.length, 1);
  store.openDecision(ticketObj, liveHand, "clarify");
  assert.equal(requests.length, 1, "in-flight read is reused");
  requests[0].reply({ result: "hand_detail", hand: "h1", revision: 1, options: [], why: "Ready" });
  const draft = store.handDraft(ticketObj, liveHand);
  assert.equal(draft.mode, "clarify", "mode requested during loading is honored when reply lands");

  // Same-kind step -> step revision retains note-only draft in previousDraft and clears noteOpen.
  Object.assign(draft, { mode: "done", report: false, note: "Do not restart until QA", noteOpen: true });
  liveHand.revision = 2;
  store.openDecision(ticketObj, liveHand, "done");
  requests[1].reply({ result: "hand_detail", hand: "h1", revision: 2, options: [], why: "Revised step" });
  assert.deepEqual(draft.previousDraft, { note: "Do not restart until QA" });
  assert.equal(draft.note, "");
  assert.equal(draft.noteOpen, false);

  // Cross-kind decision (choice + note) -> step revision preserves BOTH choice and note in previousDraft when opening default "done" mode.
  Object.assign(draft, { detail: { revision: 2, options: ["Review", "Release"] }, mode: "answer", handKind: "decision", choice: "Review", note: "Keep on hold" });
  liveHand.kind = "step";
  liveHand.actions = ["done", "answer", "clarify"];
  liveHand.revision = 3;
  store.openDecision(ticketObj, liveHand);
  requests[2].reply({ result: "hand_detail", hand: "h1", revision: 3, options: [], why: "Step v3" });
  assert.deepEqual(draft.previousDraft, { text: "Review", note: "Keep on hold" });
  assert.equal(draft.mode, "done");

  // Newer live revision rejects a delayed stale revision reply.
  liveHand.kind = "decision";
  liveHand.actions = ["answer", "clarify"];
  liveHand.revision = 4;
  store.openDecision(ticketObj, liveHand, "answer");
  liveHand.revision = 5;
  requests[3].reply({ result: "hand_detail", hand: "h1", revision: 4, options: ["stale"], recommend: "stale", why: "Old" });
  assert.notEqual(draft.detail?.revision, 4, "stale revision 4 detail never overwrites when live hand is at revision 5");

  // B9: double Lower on a plain hand (both in-flight and after edited reply before snapshot refresh) sends once;
  // neighbour: a rejected lower allows retry, and a second plain hand still lowers once.
  const editsSent = [];
  const plainA = { id: "h-plain-a", session: "s1", asker: "codex", kind: "plain", status: "open", waits: true, action: "lower" };
  const plainB = { id: "h-plain-b", session: "s1", asker: "codex", kind: "plain", status: "open", waits: true, action: "lower" };
  ticketObj.person_hands = [plainA, plainB];
  store.canEdit = (op) => op === "lower_hand_by_id";
  store.ownerAsleep = () => "";
  store.via = () => conn;
  store.keyOf = () => "holder";
  store.sync = () => {};
  let cmdSeq = 0;
  const pendingEdits = new Map();
  store.edits = {
    waiting: () => false,
    sent: (cmd, item) => { pendingEdits.set(cmd, item); return item; },
    wear: (_b, tickets) => tickets,
    take: (cmd) => { const it = pendingEdits.get(cmd); pendingEdits.delete(cmd); return it; },
  };
  conn.request = (body) => { editsSent.push(body); return ++cmdSeq; };

  store.board.current = ticketObj;
  store.detailOpen = true;
  const entryObj = { key: "b1:t1", chat: { conversation: "c1" }, chatScroll: 5, handAt: "h-plain-a", handTarget: "h-plain-a", handPin: { id: "h-plain-b", top: 5 }, handVisit: [plainA, plainB] };
  store.handRevealed(entryObj, { row: { focus() {} }, top: null }, { id: "h-plain-a", focus: false });
  assert.deepEqual(entryObj.handPin, { id: "h-plain-a", top: 5 }, "stepping to an already-visible hand retargets an active handPin");
  Object.defineProperty(store, "entry", { value: entryObj, configurable: true });
  Object.defineProperty(store, "currentTicket", { value: ticketObj, configurable: true });
  store.handVisitKey = "b1:t1|c1";
  store.handVisitEntry = entryObj;
  Object.assign(store.handDraft(ticketObj, plainA, true), { open: false, detail: { revision: 0 }, previousDraft: { text: "When can I go?" }, hidePreview: true });
  store.lowerHand(ticketObj, plainA);
  store.lowerHand(ticketObj, plainA);
  assert.equal(editsSent.length, 1, "in-flight double tap on Lower sends once");
  store.onEditReply("holder#1", { result: "edited", ticket: "t1" });
  assert.equal(entryObj.handPin, undefined, "edited lower releases pinned hand before ResizeObserver can re-center it");
  assert.deepEqual(store.handStops.map((h) => h.id), ["h-plain-b"], "edited lower immediately advances handStops");
  assert.equal(store.handDraft(ticketObj, plainA).lowering, false, "edited reply clears lowering flag and sets closed receipt");
  assert.equal(store.handDraft(ticketObj, plainA).detail, undefined, "edited lower clears open draft detail");
  assert.equal(store.handDraft(ticketObj, plainA).hidePreview, undefined, "edited lower clears hidePreview");
  // Even before the refreshed snapshot updates ticketObj.person_hands, another tap on plainA sends nothing.
  store.lowerHand(ticketObj, plainA);
  assert.equal(editsSent.length, 1, "post-reply tap before snapshot refresh sends no duplicate Lower");
  // Neighbour: plainB still lowers cleanly, and a rejected lower re-enables retry.
  store.say = () => {};
  store.lowerHand(ticketObj, plainB);
  assert.equal(editsSent.length, 2, "neighbouring plain hand lowers once");
  store.onEditReply("holder#2", { result: "rejected", message: "try again" });
  store.lowerHand(ticketObj, plainB);
  assert.equal(editsSent.length, 3, "rejected Lower allows retry");
});

test("a helper's note is never the description, and its boxes are not the ticket's (T-2033)", async () => {
  const { NoteBook, NoteMail, firstRegularRow } = await import("./notes.js");
  const rows = [
    { id: "h1", name: "Review", rev: 1, by: "Review", at: 1, helper: true },
    { id: "n1", name: "Plan", rev: 1, by: "you", at: 2 },
  ];
  assert.equal(firstRegularRow(rows)?.id, "n1");
  assert.equal(firstRegularRow(rows.slice(0, 1)), undefined, "a helper's note alone describes nothing");
  const book = new NoteBook();
  const store = Object.create(Store.prototype);
  Object.assign(store, {
    active: { pin: { board: "b1" } },
    connection: { features: ["notes"], has: () => false, request: () => {} },
    board: new BoardState(),
    noteMail: new NoteMail(),
    noteBooks: new Map([["b1", book]]),
    noteBook: () => book,
    emit() {},
  });
  book.listed("t1", { notes: rows, description: "The brief" }, "s0", 90);
  store.board.update({
    title: "B",
    columns: ["TODO"],
    tickets: [{ id: "t1", key: "T-1", title: "One", column: "TODO", crown: false, notes: 2, noted: "s0" }],
  });
  assert.equal(book.body("t1", "h1"), undefined, "the description's words are not the helper's");
  assert.equal(book.body("t1", "n1"), "The brief");
  const names = store.panesOf(store.board.tickets[0]).filter((p) => p.kind === "note").map((p) => p.name);
  assert.deepEqual(names, ["Note · Review", "Description"]);
});

// ---- coming back fast (T-2087) ----------------------------------------------
// A phone's page returns to sockets that may be dead and say nothing.
async function returning(t, { identity = { credential: "known" } } = {}) {
  const sockets = mockSockets(t);
  const said = { states: [], replies: [], dropped: [], lost: 0, swapped: 0, ready: 0 };
  let freed = 0;
  class Browser extends FrameBrowser {
    constructor() { super(); this.n = ++Browser.n; }
    auth(credential) { return credential ? `auth ${credential}` : "register"; }
    connect(pin) { return `connect ${JSON.parse(pin).board}`; }
    accept(welcome) {
      return JSON.stringify({ reply: { result: "ready", incarnation: "now", next: JSON.parse(welcome).next ?? 1, features: [] } });
    }
    packet(body) { return body; }
    free() { freed++; }
  }
  Browser.n = 0;
  const conn = new Connection({
    Browser, identity, save: async () => {},
    onState: (state) => said.states.push(state),
    onReady: () => said.ready++,
    onReply: (reply, original, id) => said.replies.push([reply.result, id]),
    onLost: () => said.lost++,
    onDropped: (dropped) => said.dropped.push(dropped.map((p) => p.body.op)),
    onSwapped: () => said.swapped++,
  });
  t.after(() => conn.stop());
  const welcome = async (ws, next) => {
    ws.message({ kind: "authenticated" });
    ws.message({ kind: "welcome", welcome: { next } });
    for (let i = 0; i < 12; i++) await Promise.resolve();
  };
  const reply = async (ws, id, result) => {
    ws.message({ kind: "packet", id, reply: { result } });
    for (let i = 0; i < 12; i++) await Promise.resolve();
  };
  await conn.connect({ pin: { board: "A" } });
  sockets[0].onopen();
  await welcome(sockets[0], 1);
  await reply(sockets[0], conn.request({ op: "snapshot" }), "board");
  Object.assign(said, { states: [], replies: [], lost: 0, ready: 0 });
  return { conn, sockets, said, welcome, reply, freed: () => freed, made: () => Browser.n, identity };
}

test("a return to a live socket keeps it: its answer within 400 ms dials nothing (T-2087)", async (t) => {
  const { conn, sockets, said, reply } = await returning(t);
  conn.wake();
  const asked = JSON.parse(sockets[0].sent.at(-1)).id;
  t.mock.timers.tick(399);
  await reply(sockets[0], asked, "board");
  t.mock.timers.tick(60000);
  assert.equal(sockets.length, 1);
  assert.deepEqual([said.lost, said.swapped, said.states], [0, 0, []]);
  assert.deepEqual(said.replies, [["board", asked]]);
});

test("a return to a silent socket dials another at 400 ms and moves to it with nothing lost or sent twice (T-2087)", async (t) => {
  const { conn, sockets, said, welcome, freed, made } = await returning(t);
  conn.request({ op: "prompt", text: "once" }, "draft", "op-1");
  conn.wake();
  t.mock.timers.tick(399);
  assert.equal(sockets.length, 1);
  t.mock.timers.tick(1);
  assert.equal(sockets.length, 2);
  assert(!sockets[0].closed, "the old one may still answer");
  assert.deepEqual(said.states, [], "the page hears nothing of the attempt");
  sockets[1].onopen();
  assert.deepEqual(sockets[1].sent, ["auth known", "connect A"]);
  await welcome(sockets[1], 1000);
  assert(sockets[0].closed && conn.socket === sockets[1] && conn.online);
  assert.deepEqual([said.lost, said.swapped, said.ready], [0, 1, 1]);
  assert.deepEqual(said.dropped, [["prompt", "snapshot"]]);
  assert.equal(conn.pending.size, 0);
  assert.equal(sockets[1].sent.length, 2, "nothing is replayed");
  assert.equal(conn.request({ op: "status", command: 2 }), 1000, "the new socket's own numbers");
  // What the old one still says, and its late close, mean nothing.
  const before = said.replies.length;
  sockets[0].message({ kind: "packet", id: 2, reply: { result: "delivery" } });
  sockets[0].message({ kind: "packet", id: 0, reply: { result: "revoked" } });
  sockets[0].onclose();
  t.mock.timers.tick(15000);
  await Promise.resolve();
  assert.equal(said.replies.length, before);
  assert.equal(said.lost, 0);
  assert.equal(sockets.length, 2);
  assert.equal(made() - freed(), 1, "one key pair is held for the one socket");
});

test("a request made as the sockets swap carries the new socket's numbers and features (T-2087)", async (t) => {
  const { conn, sockets, welcome } = await returning(t);
  const asked = [];
  conn.onDropped = conn.onSwapped = () => asked.push(conn.request({ op: "ticket_detail", ticket: "x" }));
  conn.wake(true);
  sockets[1].onopen();
  await welcome(sockets[1], 5000);
  assert.deepEqual(asked, [5000, 5001]);
  assert.deepEqual([...conn.pending.keys()], [5000, 5001], "and is still waited for");
  assert.deepEqual(sockets[1].sent.slice(2).map((p) => JSON.parse(p).id), [5000, 5001]);
});

test("after a long sleep the second socket is dialled at once, and the old one answering first closes it (T-2087)", async (t) => {
  const { conn, sockets, said, welcome, reply, freed, made } = await returning(t);
  conn.wake(true);
  assert.equal(sockets.length, 2);
  conn.wake(true);
  conn.wake();
  assert.equal(sockets.length, 2, "one attempt however often the page says it is back");
  await reply(sockets[0], JSON.parse(sockets[0].sent.at(-1)).id, "board");
  assert(sockets[1].closed);
  await welcome(sockets[1], 9);
  sockets[1].onclose();
  t.mock.timers.tick(60000);
  assert.equal(conn.socket, sockets[0]);
  assert.equal(sockets.length, 2);
  assert.deepEqual([said.lost, said.swapped, said.states], [0, 0, []]);
  assert.equal(made() - freed(), 1);
});

test("frames from before the freeze never prove a socket or show its old board (T-2087)", async (t) => {
  const { conn, sockets, said, welcome, reply } = await returning(t);
  const old = conn.request({ op: "snapshot" });
  conn.wake(true);
  await reply(sockets[0], old, "board");
  await reply(sockets[0], 0, "changed");
  assert.deepEqual(said.replies, [["changed", 0]]);
  assert(!sockets[1].closed);
  await welcome(sockets[1], 50);
  assert.equal(said.swapped, 1);
});

test("time asleep is not silence, and a truly silent socket still ends at ten seconds (T-2087)", async (t) => {
  const { conn, sockets, said } = await returning(t);
  conn.request({ op: "transcript" });
  t.mock.timers.tick(3600000);
  conn.wake();
  conn.tick();
  assert.equal(said.lost, 0, "the hour was the page's own");
  t.mock.timers.tick(9999);
  conn.tick();
  assert.equal(said.lost, 0);
  t.mock.timers.tick(1);
  conn.tick();
  assert.equal(said.lost, 1);
  assert(conn.sure && sockets[0].closed);
  // The one already on its way is the retry: no third is dialled.
  assert.equal(conn.socket, sockets[1]);
  t.mock.timers.tick(1500);
  assert.equal(sockets.length, 2);
});

test("the old socket closing hands over to the one on its way (T-2087)", async (t) => {
  const { conn, sockets, said, welcome } = await returning(t);
  conn.wake(true);
  sockets[0].onclose();
  assert.deepEqual([said.lost, said.states, said.dropped], [1, ["reconnecting"], [["snapshot"]]]);
  t.mock.timers.tick(100);
  assert.equal(sockets.length, 2);
  await welcome(sockets[1], 5);
  assert(conn.online);
  assert.equal(said.swapped, 0);
  sockets[1].onclose();
  t.mock.timers.tick(999);
  assert.equal(sockets.length, 2, "it counts as an attempt: no tight loop");
  t.mock.timers.tick(1);
  assert.equal(sockets.length, 3);
});

test("a second socket the network refuses is tried again beside the old one; one refused past the relay ends both (T-2087)", async (t) => {
  const { conn, sockets, said } = await returning(t);
  conn.wake(true);
  sockets[1].onclose();
  t.mock.timers.tick(0);
  assert.equal(sockets.length, 3);
  sockets[2].onclose();
  t.mock.timers.tick(999);
  assert.equal(sockets.length, 3);
  t.mock.timers.tick(1);
  assert.equal(sockets.length, 4);
  assert.equal(said.lost, 0);
  sockets[3].message({ kind: "authenticated" });
  sockets[3].message({ kind: "error", code: "unavailable" });
  for (let i = 0; i < 12; i++) await Promise.resolve();
  sockets[3].onclose();
  assert.equal(said.lost, 1);
  assert(sockets[0].closed);
  t.mock.timers.tick(0);
  assert.equal(sockets.length, 5);
});

for (const end of ["stop", "another board"]) test(`${end} ends both sockets and every timer (T-2087)`, async (t) => {
  for (const at of ["asking", "dialling", "waiting to dial again"]) {
    const { conn, sockets, said } = await returning(t);
    conn.wake(at !== "asking");
    if (at === "waiting to dial again") {
      sockets[1].onclose();
      t.mock.timers.tick(0);
      sockets[2].onclose();
    }
    const n = sockets.length;
    if (end === "stop") conn.stop();
    else await conn.connect({ pin: { board: "B" } });
    t.mock.timers.tick(5000);
    assert.equal(sockets.length, end === "stop" ? n : n + 1, at);
    assert(sockets.slice(0, n).filter((s, i) => i === 0 || at === "dialling").every((s) => s.closed), at);
    assert.deepEqual(said.dropped, [], `${at}: the person left, nothing dropped`);
    conn.stop();
    t.mock.restoreAll();
    t.mock.timers.reset();
  }
});

test("a page put away again mid-dial starts the question over (T-2087)", async (t) => {
  const { conn, sockets } = await returning(t);
  conn.wake(true);
  t.mock.timers.tick(2499);
  conn.wake(true);
  assert.equal(sockets.length, 2, "still fresh");
  t.mock.timers.tick(3600000 - 2499);
  const n = sockets.length;
  conn.wake(true);
  assert(sockets[1].closed);
  assert.equal(sockets.length, n + 1);
  assert(!sockets.at(-1).closed);
});

test("back online or on screen, a waiting retry goes now and a fresh handshake is left alone (T-2087)", async (t) => {
  const { conn, sockets, said } = await returning(t);
  for (let i = 0; i < 4; i++) {
    sockets.at(-1).onclose();
    if (i < 3) t.mock.timers.tick(5000);
  }
  const n = sockets.length;
  t.mock.timers.tick(1);
  assert.equal(sockets.length, n, "backing off");
  conn.wake();
  assert.equal(sockets.length, n + 1);
  conn.wake(true);
  conn.poke();
  t.mock.timers.tick(2499);
  conn.poke();
  assert.equal(sockets.length, n + 1, "the one dialled is still fresh");
  t.mock.timers.tick(1);
  conn.poke();
  assert.equal(sockets.length, n + 2, "begun before a freeze, it is started over");
  sockets.at(-1).onclose();
  t.mock.timers.tick(3999);
  assert.equal(sockets.length, n + 2, "the backoff goes on from where it was");
  assert(said.states.every((s) => s === "reconnecting"));
});

test("pairing keeps its own tries: a poke neither hurries nor restarts it (T-2087)", async (t) => {
  const sockets = mockSockets(t);
  const conn = new Connection({ Browser: FrameBrowser, identity: { boards: [] }, onState() {}, onLost() {}, onReady() {} });
  t.after(() => conn.stop());
  await conn.connect(undefined, invite);
  t.mock.timers.tick(5000);
  conn.wake(true);
  assert.equal(sockets.length, 1);
  sockets[0].onclose();
  conn.wake(true);
  assert.equal(sockets.length, 1);
  t.mock.timers.tick(1000);
  assert.equal(sockets.length, 2);
});

test("only a paired phone with a credential asks for its board ahead of the relay's answer (T-2087)", async (t) => {
  const { conn, sockets, identity } = await returning(t);
  assert.deepEqual(sockets[0].sent.slice(0, 2), ["auth known", "connect A"], "both at once, and the board asked for once");
  assert.equal(sockets[0].sent.filter((s) => s === "connect A").length, 1);
  // A refused credential heard: a new one is registered, a step at a time.
  conn.stop();
  await conn.connect({ pin: { board: "A" } });
  sockets[1].onopen();
  sockets[1].message({ kind: "error", code: "denied" });
  for (let i = 0; i < 12; i++) await Promise.resolve();
  assert.equal(identity.credential, undefined);
  assert.equal(sockets.length, 3);
  sockets[2].onopen();
  assert.deepEqual(sockets[2].sent, ["register"]);
  sockets[2].message({ kind: "authenticated", credential: "fresh" });
  for (let i = 0; i < 12; i++) await Promise.resolve();
  assert.deepEqual(sockets[2].sent, ["register", "connect A"]);
  assert.equal(identity.credential, "fresh");
});

test("a refusal lost with its socket is heard on the next try (T-852, T-2087)", async (t) => {
  const { conn, sockets, identity, welcome } = await returning(t);
  conn.stop();
  await conn.connect({ pin: { board: "A" } });
  sockets[1].onopen();
  sockets[1].onclose();
  t.mock.timers.tick(0);
  sockets[2].onopen();
  assert.deepEqual(sockets[2].sent, ["auth known"], "alone, so its refusal is read");
  sockets[2].message({ kind: "error", code: "denied" });
  for (let i = 0; i < 12; i++) await Promise.resolve();
  assert.equal(identity.credential, undefined);
  sockets[3].onopen();
  assert.deepEqual(sockets[3].sent, ["register"]);
  sockets[3].message({ kind: "authenticated", credential: "fresh" });
  await welcome(sockets[3], 1);
  // Welcomed again, the next one goes ahead again; one the network never
  // opened says nothing of the credential and changes nothing.
  sockets[3].onclose();
  t.mock.timers.tick(5000);
  sockets[4].onclose();
  t.mock.timers.tick(5000);
  sockets[5].onopen();
  assert.deepEqual(sockets[5].sent, ["auth fresh", "connect A"]);
});

test("a doubted mailbox takes no mail and is renewed after the board, or alone after a second (T-2087)", (t) => {
  const sockets = mockSockets(t);
  let ready = 0;
  const mail = new Mailbox({ identity: { credential: "known" }, onReady() { ready++; }, onDown() {}, onFrame() {} });
  mail.want(true);
  sockets[0].message({ kind: "authenticated" });
  assert(mail.send({ kind: "deposit" }));
  mail.doubt();
  assert.equal(mail.send({ kind: "deposit" }), false, "kept by the page, not lost in a dead socket");
  mail.want(true);
  assert.equal(sockets.length, 1, "the board's socket comes first");
  mail.renew();
  assert(sockets[0].closed);
  assert.equal(sockets.length, 2);
  sockets[0].onclose();
  sockets[1].message({ kind: "authenticated" });
  assert.equal(ready, 2);
  mail.renew();
  t.mock.timers.tick(5000);
  assert.equal(sockets.length, 2, "renewed once");
  // The host away, no board ever comes to say so.
  mail.doubt();
  t.mock.timers.tick(999);
  assert.equal(sockets.length, 2);
  t.mock.timers.tick(1);
  assert.equal(sockets.length, 3);
  // Put away for good, a doubt opens nothing.
  mail.doubt();
  mail.want(false);
  mail.doubt();
  t.mock.timers.tick(5000);
  assert.equal(sockets.length, 3);
});

test("a mailbox frame unanswered for ten seconds ends its socket; any answer keeps it (T-2087)", (t) => {
  const sockets = mockSockets(t);
  let downs = 0;
  const mail = new Mailbox({ identity: { credential: "known" }, onReady() {}, onDown() { downs++; }, onFrame() {} });
  mail.want(true);
  sockets[0].message({ kind: "authenticated" });
  t.mock.timers.tick(60000);
  mail.tick();
  assert.equal(downs, 0, "idle is not silent");
  mail.send({ kind: "sync" });
  t.mock.timers.tick(9999);
  sockets[0].message({ kind: "mailbox" });
  t.mock.timers.tick(60000);
  mail.tick();
  assert.equal(downs, 0);
  mail.send({ kind: "deposit" });
  t.mock.timers.tick(9999);
  mail.send({ kind: "deposit" });
  mail.tick();
  assert.equal(downs, 0);
  t.mock.timers.tick(1);
  mail.tick();
  assert.equal(downs, 1);
  t.mock.timers.tick(0);
  assert.equal(sockets.length, 2);
});

// The store's side of it: the drop, the header's second, the held Send.
function gapBox(t) {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"], now: 1000000 });
  const box = liveBox(t);
  const { store, base } = box;
  t.after(() => [...store.held].forEach((e) => store.release(e)));
  base.wake = (long) => (base.woken ||= []).push(long);
  store.mailbox.doubt = () => (box.doubts = (box.doubts || 0) + 1);
  store.mailbox.renew = () => (box.renewals = (box.renewals || 0) + 1);
  store.readBuild = () => {};
  const board = (session = "s1", extra = {}) => boardOf([card("u1", { ...working(session), ...extra })]);
  return Object.assign(box, {
    board,
    back: (...args) => store.onReply(board(...args)),
    prompts: () => base.sent.filter((r) => r.op === "prompt"),
    deposits: () => box.mail.filter((f) => f.kind === "deposit"),
  });
}

test("a return asks every computer, doubts the mailbox, and renews it only when the board is live (T-2087)", (t) => {
  const box = gapBox(t);
  const { store, base, back } = box;
  document.hidden = true;
  store.visibility();
  t.mock.timers.tick(29999);
  document.hidden = false;
  store.visibility();
  assert.deepEqual([base.woken, box.doubts, store.live, box.renewals], [[false], 1, false, undefined]);
  back();
  assert.deepEqual([store.live, box.renewals], [true, 1]);
  document.hidden = true;
  store.visibility();
  t.mock.timers.tick(30000);
  document.hidden = false;
  store.visibility();
  store.setOnline(true);
  assert.deepEqual(base.woken, [false, true, true], "a long sleep and a returned network wait for nothing");
  store.kept = true;
  store.setOnline(true);
  assert.equal(base.woken.length, 3);
});

test("the header says nothing for a second, then Checking; a known absence is said at once (T-2087)", (t) => {
  const { store, back } = gapBox(t);
  const emits = store.emit.mock;
  store.recheck(false);
  assert.deepEqual([store.link, store.calm, store.steady], ["connecting", true, true]);
  t.mock.timers.tick(600);
  back();
  assert.deepEqual([store.live, store.calm], [true, false]);
  store.recheck(false);
  t.mock.timers.tick(999);
  assert(store.calm);
  // A drop inside the same gap starts no second one.
  store.onLost();
  const n = emits.callCount();
  t.mock.timers.tick(1);
  assert(!store.calm && store.steady, "the board stands, and only the header speaks");
  assert(emits.callCount() > n, "and is drawn");
  back();
  store.onLost();
  store.online = false;
  assert.deepEqual([store.link, store.calm, store.steady], ["nonet", false, false]);
  store.online = true;
  knownAway(store);
  assert.deepEqual([store.link, store.calm, store.steady], ["asleep", false, false]);
  // Lost while nobody looked: the return begins calm.
  Object.assign(store.base, { sure: false, relayReached: false });
  back();
  document.hidden = true;
  store.visibility();
  store.onLost();
  t.mock.timers.tick(20000);
  document.hidden = false;
  store.visibility();
  assert(store.calm);
});

test("a Send in the gap waits for the board and goes once, live, to the same session (T-2087)", (t) => {
  const { store, base, e, back, prompts, deposits } = gapBox(t);
  store.recheck(false);
  store.setDraft("carry on");
  assert(store.holdsSend(store.board.current));
  store.submitPrompt();
  store.submitPrompt();
  t.mock.timers.tick(600);
  store.submitPrompt();
  assert.deepEqual([prompts().length, deposits().length, store.held.size], [0, 0, 1]);
  back();
  assert.deepEqual(prompts().map((p) => [p.text, p.session]), [["carry on", "s1"]]);
  assert.equal(e.receipt.text, "carry on");
  back();
  t.mock.timers.tick(5000);
  assert.deepEqual([prompts().length, deposits().length, store.held.size], [1, 0, 0]);
  store.sessions.reply(e, { result: "delivery", status: "submitted" });
  assert.equal(e.draft, "");
});

test("a held Send goes though its reader moved on, and a draft begun behind it is kept (T-2087)", (t) => {
  const { store, base, e, prompts } = gapBox(t);
  const two = () => boardOf([card("u1", working("s1")), card("u2", working("s2"))]);
  store.onReply(two());
  store.onLost();
  store.setDraft("first");
  store.submitPrompt();
  store.setDraft("second");
  store.submitPrompt();
  store.board.selected = "u2";
  store.sync();
  store.onReply(two());
  assert.deepEqual(prompts().map((p) => [p.ticket, p.session, p.text]), [["u1", "s1", "first"]]);
  assert.equal(e.draft, "second");
  store.sessions.reply(e, { result: "delivery", status: "submitted" });
  assert.equal(e.draft, "second");
  assert.equal(e.returned, undefined);
});

for (const [why, session, extra] of [["another session", "s9", {}], ["a parked agent", "s1", { state: "sleeping" }], ["one taking no words", "s1", { promptable: false }]])
  test(`a held Send never goes to ${why}, and its words stay (T-2087)`, (t) => {
    const { store, back, prompts, deposits } = gapBox(t);
    store.recheck(false);
    store.setDraft("for s1 alone");
    store.submitPrompt();
    back(session, extra);
    t.mock.timers.tick(5000);
    assert.deepEqual([prompts().length, deposits().length, store.held.size], [0, 0, 0]);
    assert.deepEqual([store.entry.draft, store.entry.review], ["", false]);
    const [message] = store.entry.failed;
    assert.deepEqual([message.text, message.status, message.session], ["for s1 alone", "rejected", "s1"]);
    // Another agent, or a wake, is asked for from the box alone.
    assert.equal(store.nextFor(store.entry, message), extra.promptable === false ? "wait" : "edit");
  });

test("a Send held three seconds queues for later once, or gives its words back (T-2087)", (t) => {
  const { store, e, back, prompts, deposits } = gapBox(t);
  store.recheck(false);
  store.setDraft("later then");
  store.submitPrompt();
  t.mock.timers.tick(2999);
  assert.equal(deposits().length, 0);
  t.mock.timers.tick(1);
  assert.deepEqual(deposits().map((f) => f.envelope.body.text), ["later then"]);
  assert.equal(e.draft, "");
  back();
  assert.equal(prompts().length, 0, "never both ways");
});

test("a held Send that runs out behind a newer draft, or off its ticket, seals nothing and loses nothing (T-2087)", (t) => {
  for (const moved of [false, true]) {
    const { store, e, said, deposits } = gapBox(t);
    store.onReply(boardOf([card("u1", working("s1")), card("u2", working("s2"))]));
    store.recheck(false);
    store.setDraft("first");
    store.submitPrompt();
    if (moved) {
      store.board.selected = "u2";
      store.sync();
    } else store.setDraft("second");
    t.mock.timers.tick(3000);
    assert.equal(deposits().length, 0);
    assert.deepEqual([e.draft, e.returned, e.failed.map(m => m.text)], [moved ? "" : "second", undefined, ["first"]]);
    if (moved) assert.match(said.at(-1), /Not sent: your terminal did not answer\. Your message is in its chat\./);
    t.mock.timers.reset();
  }
});

test("a Send is held only for an awake agent on a board that was live (T-2087)", (t) => {
  const { store, back } = gapBox(t);
  const card = () => store.board.current;
  assert(!store.holdsSend(card()), "live sends at once");
  store.recheck(false);
  assert(store.holdsSend(card()));
  store.online = false;
  assert(!store.holdsSend(card()));
  store.online = true;
  back("s1", { state: "sleeping" });
  store.recheck(false);
  assert(!store.holdsSend(card()));
  back();
  store.live = store.gap = false;
  assert(!store.holdsSend(card()), "a remembered board queues, as before");
});

test("a drop says which card or key it cut off, once each, and nothing for a read (T-2087)", (t) => {
  const { store, base, said } = gapBox(t);
  store.edits.sent(1, { board: "ctl-a", ticket: "u1", key: "T-12", op: "rename", patch: {} });
  store.typingLine = { ticket: "u1" };
  store.onDropped([
    { body: { op: "snapshot" } },
    { body: { op: "rename", ticket: "u1" }, context: "edit" },
    { body: { op: "tag", ticket: "u1" }, context: "edit" },
    { body: { op: "keys", ticket: "u1", text: "ls" }, context: () => {} },
    { body: { op: "prompt", ticket: "u1" }, context: "x" },
  ]);
  assert.deepEqual(said, [
    "Connection dropped while changing T-12. Check the card.",
    "Connection dropped. What you pressed may not have reached the terminal.",
  ]);
  assert.equal(store.typingLine, undefined);
});

test("a swap frees what waited on the old socket and leaves the board and the receipts (T-2087)", (t) => {
  const { store, base, e } = gapBox(t);
  store.setDraft("on its way");
  store.submitPrompt();
  const id = base.sent.length;
  store.proposalLoading.set("p", "ctl-a");
  store.edits.sent(7, { board: "ctl-a", ticket: "u1", key: "T-1", op: "rename", patch: {} });
  let refused;
  store.askings.add({ conn: base, reject: (error) => (refused = error.message) });
  base.pending?.clear();
  store.onSwapped("ctl-a");
  assert(store.live, "a swap is no loss");
  assert.equal(store.proposalLoading.size + store.edits.items.size + store.askings.size, 0);
  assert.match(refused, /dropped/);
  assert(e.receipt.waiting && e.receipt.unresolved, "still on its way until its status says");
  const before = base.sent.length;
  store.receipts();
  assert(base.sent.slice(before).some((r) => r.op === "status" && r.command === e.receipt.id), "asked after by its command");
  assert.equal(base.sent.filter((r) => r.op === "prompt").length, 1);
});

test("in the gap the board keeps its hands and keys on screen and sends none (T-2087)", (t) => {
  const { store, base } = gapBox(t);
  base.features.push("hand_decision_v1", "hand_answers_v2", "lower_hand_by_id");
  const hand = { id: "h", session: "s1", kind: "decision", status: "waiting", waits: true, revision: 1, actions: ["answer"], action: "answer_decision" };
  const plain = { ...hand, id: "p", action: "lower", actions: [] };
  store.onReply(boardOf([card("u1", working("s1"), { person_hands: [hand, plain], hand_board: "ctl-a" })]));
  const card1 = store.board.current;
  assert.deepEqual(store.handActions(card1, hand), ["answer"]);
  // A closed socket names no feature any more.
  base.features = [];
  store.onLost();
  assert.deepEqual(store.handActions(card1, hand), ["answer"]);
  assert(store.canLowerHand(card1, plain));
  assert.equal(store.decisionConnection(card1), undefined);
  const before = base.sent.length;
  store.openDecision(card1, hand, "answer");
  store.sendDecision(card1, hand);
  store.lowerHand(card1, plain);
  store.sendKeys({ key: "enter" });
  assert.equal(base.sent.length, before);
  assert(!store.keysReach(card1));
  knownAway(store);
  assert.deepEqual(store.handActions(card1, hand), []);
});

test("a Send cut off by the drop holds no other until its outcome is known (T-2087)", (t) => {
  const { store, base, back, prompts } = gapBox(t);
  store.setDraft("maybe arrived");
  store.submitPrompt();
  assert.equal(prompts().length, 1);
  base.pending.clear();
  store.onLost();
  t.mock.timers.tick(600);
  assert(store.steady && store.entry.receipt.unresolved);
  assert(!store.holdsSend(store.board.current));
  store.active.mailPrompts = false;
  store.submitPrompt();
  assert.equal(store.held.size, 0);
  back();
  assert.equal(prompts().length, 1, "asked after, never sent again by itself");
});

// ---- Web Push notifications (T-2097) ----------------------------------------

const TEST_VAPID_KEY =
  "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8";
const TEST_P256DH_1 =
  "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
const TEST_AUTH_1 = "BTBZMqHH6r4Tts7J_aSIgg";
const TEST_P256DH_2 =
  "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8";
const TEST_AUTH_2 = "DGv6ra1nlYgDCS1FRnbzlw";

function loadServiceWorkerHarness({ clients = [], onOpenWindow = () => {}, origin = "https://example.test", userAgent } = {}) {
  const listeners = {};
  const shown = [];
  const self = {
    location: { origin },
    navigator: { userAgent },
    registration: {
      scope: `${origin}/`,
      showNotification: async (title, options) => {
        shown.push({ title, options });
      },
    },
    clients: {
      claim: async () => {},
      get: async () => null,
      matchAll: async (opts) => (opts?.includeUncontrolled ? clients : clients.filter((c) => c.controlled !== false)),
      openWindow: async (url) => onOpenWindow(url),
    },
    skipWaiting: async () => {},
    addEventListener(type, fn) {
      listeners[type] = fn;
    },
  };
  const code = readFileSync(new URL("./sw.js", import.meta.url), "utf8");
  runInNewContext(code, { self, URL, Headers, Response, Promise, Map, Date, setTimeout });
  return { listeners, shown, self };
}

test("sw.js push handles declarative JSON, malformed fallback, and same-origin navigate guard (T-2097)", async () => {
  const { listeners, shown } = loadServiceWorkerHarness();
  const wait = async (fn) => {
    let task;
    fn({ waitUntil: (p) => (task = p) });
    await task;
  };
  await wait((ev) =>
    listeners.push({
      ...ev,
      data: {
        json: () => ({
          web_push: 8030,
          notification: {
            title: "T-42 · Ship Web Push",
            body: "Hand raised: Ready to merge?",
            navigate: "https://example.test/#board=b1&ticket=01ABC",
          },
        }),
      },
    }),
  );
  assert.deepEqual(JSON.parse(JSON.stringify(shown[0])), {
    title: "T-42 · Ship Web Push",
    options: {
      body: "Hand raised: Ready to merge?",
      data: { navigate: "https://example.test/#board=b1&ticket=01ABC" },
    },
  });

  // Malformed or empty push payloads still show a user-visible notification with no network/storage dependency.
  await wait((ev) => listeners.push({ ...ev, data: { json: () => { throw new Error("bad json"); }, text: () => "{bad" } }));
  assert.deepEqual(JSON.parse(JSON.stringify(shown[1])), {
    title: "Mesimon",
    options: {
      body: "Your board needs you",
      data: { navigate: "https://example.test/" },
    },
  });

  // Cross-origin navigate URLs are clamped to same-origin scope.
  await wait((ev) =>
    listeners.push({
      ...ev,
      data: {
        json: () => ({
          web_push: 8030,
          notification: { title: "Alert", body: "Body", navigate: "https://evil.example/#steal" },
        }),
      },
    }),
  );
  assert.equal(shown[2].options.data.navigate, "https://example.test/");
});

test("sw.js tells the open page what it showed, and leaves Android's right side empty (T-2117)", async () => {
  const navigate = "https://example.test/#board=b1&test=op-1";
  const push = async (options) => {
    const { listeners, shown } = loadServiceWorkerHarness(options);
    let task;
    listeners.push({
      waitUntil: (p) => (task = p),
      data: { json: () => ({ web_push: 8030, notification: { title: "Mesimon", body: "Phone notifications are on", navigate } }) },
    });
    await task;
    return shown[0].options;
  };
  const told = [];
  const clients = [{ controlled: false, postMessage: (m) => told.push(m.pushShown) }];
  const android = await push({ clients, userAgent: "Mozilla/5.0 (Linux; Android 14)" });
  assert.deepEqual(told, [navigate]);
  assert.equal(android.icon, "./icons/clear.png");
  assert.equal(android.data.navigate, navigate);
  assert(!("icon" in (await push({ userAgent: "Mozilla/5.0 (Macintosh)" }))), "no gap where no icon draws nothing");
  // A page that cannot be told never costs the notification.
  await push({ clients: [{ postMessage: () => { throw new Error("gone"); } }] });
});

test("a push failure names who refused, offers a retry and clears itself once it works (T-2117)", async (t) => {
  const env = setupPushEnv(t);
  const store = new Store(env.PushBrowser);
  await store.boot(env.storage, {
    seed: "s",
    credential: "cred-1",
    boards: [{ pin: { board: "board-a", grant: "grant-board-a" }, title: "Alpha" }],
  });
  await flushPushTasks(15);
  const words = () => store.boardPushStatusWords(store.boardRows[0]);
  const again = async () => {
    store.relayPushOk.clear();
    await store.syncPush({ activeOpen: true });
    await flushPushTasks(15);
  };

  // The relay refuses the first read, as it did the phone this was found on.
  env.relayState.getOutcome = "denied";
  await store.setNotifyPhone(true);
  await flushPushTasks(15);
  assert.equal(words(), "The relay refused this phone");
  assert.equal(store.pushTestNote, "The relay refused this phone");
  assert.equal(store.canSendPushTest, false);
  assert.equal(store.pushRetryOffered, true);
  assert.equal(env.macFrames.some((f) => f.request.op === "push_configure"), false, "nothing reached the computer");

  // Try again, once the relay takes it.
  await store.retryPush();
  await flushPushTasks(20);
  assert.equal(words(), "On");
  assert.equal(store.pushNeedsRetry, false);
  assert.equal(store.pushFails.size, 0);

  // A refresh that fails once leaves it On, with no Try again nobody can explain; the page still retries.
  env.relayState.nextOutcome = "unavailable";
  await again();
  assert.equal(words(), "On");
  assert.equal(store.pushNeedsRetry, true);
  assert.equal(store.pushRetryOffered, false);
  store._lastPushRetryAt = Date.now() - 60000;
  store.pollPushTick();
  await flushPushTasks(20);
  assert.equal(store.pushNeedsRetry, false);

  // Refused later, a board that was on is not On: the relay sends nothing.
  env.relayState.getOutcome = "denied";
  await again();
  assert.equal(words(), "The relay refused this phone");
  await again();
  assert.equal(words(), "On");

  // Each other failure in the relay's write or its silence, while turning on.
  for (const [arrange, said] of [
    [() => (env.relayState.nextOutcome = "invalid"), "The relay couldn’t use this browser’s push address"],
    [() => (env.relayState.nextOutcome = "unavailable"), "The relay couldn’t do this right now"],
    [() => (env.relayState.nextOutcome = "a_word_from_later"), "The relay didn’t register this phone"],
    [() => (env.relayState.getOutcome = "drop"), "The relay didn’t answer"],
    [() => (env.relayState.getOutcome = "silent"), "The relay didn’t answer"],
  ]) {
    await store.setNotifyPhone(false);
    await flushPushTasks(20);
    arrange();
    const turning = store.setNotifyPhone(true);
    await flushPushTasks(20);
    if (env.relayFrames.at(-1).kind === "push_get" && store.pushControl.inflight) store.pushControl.frameTimer._onTimeout();
    await turning;
    await flushPushTasks(20);
    assert.equal(words(), said);
    // Nobody presses anything: the page's own tick tries again.
    store._lastPushRetryAt = Date.now() - 60000;
    store.pollPushTick();
    await flushPushTasks(20);
    assert.equal(words(), "On", `recovers by itself after: ${said}`);
  }

  // An Off the relay does not take stays off here, says so, and is tried again.
  env.relayState.nextOutcome = "unavailable";
  await store.setNotifyPhone(false);
  await flushPushTasks(20);
  assert.equal(store.pushClearFailed(), true);
  assert.equal(words(), "Off here, not yet confirmed by the relay");
  assert.equal(env.relayState.rows.size, 1);
  store._lastPushRetryAt = Date.now() - 60000;
  store.pollPushTick();
  await flushPushTasks(20);
  assert.equal(env.relayState.rows.size, 0);
  assert.equal(words(), "Off");
  assert.equal(store.pushNeedsRetry, false);

  store.pushControl.stop();
  store.cluster.stop(store.base);
  store.base.stop();
  store.mailbox.stop();
  clearTimeout(store.calmTimer);
  await flushPushTasks(5);
});

test("sw.js notificationclick focuses and navigates existing window, or opens a new window (T-2097)", async () => {
  const calls = [];
  const win = {
    url: "https://example.test/",
    focused: false,
    focus: async () => calls.push("focus"),
    navigate: async (url) => calls.push(["navigate", url]),
  };
  const opened = [];
  const h1 = loadServiceWorkerHarness({ clients: [win], onOpenWindow: (u) => opened.push(u) });
  let closed = false;
  let task;
  h1.listeners.notificationclick({
    notification: {
      data: { navigate: "https://example.test/#board=b1&ticket=01ABC" },
      close: () => (closed = true),
    },
    waitUntil: (p) => (task = p),
  });
  await task;
  assert.equal(closed, true);
  assert.deepEqual(calls, ["focus", ["navigate", "https://example.test/#board=b1&ticket=01ABC"]]);
  assert.deepEqual(opened, []);

  // With no open window, falls back to openWindow.
  const h2 = loadServiceWorkerHarness({ clients: [], onOpenWindow: (u) => opened.push(u) });
  h2.listeners.notificationclick({
    notification: { data: { navigate: "https://example.test/#board=b1" }, close: () => {} },
    waitUntil: (p) => (task = p),
  });
  await task;
  assert.deepEqual(opened, ["https://example.test/#board=b1"]);

  // When client.navigate resolves to null (failed navigation per W3C SW spec), falls back to openWindow.
  const nullNavWin = {
    url: "https://example.test/",
    focused: true,
    focus: async () => {},
    navigate: async () => null,
  };
  const h3 = loadServiceWorkerHarness({ clients: [nullNavWin], onOpenWindow: (u) => opened.push(u) });
  h3.listeners.notificationclick({
    notification: { data: { navigate: "https://example.test/#board=b2" }, close: () => {} },
    waitUntil: (p) => (task = p),
  });
  await task;
  assert.deepEqual(opened, ["https://example.test/#board=b1", "https://example.test/#board=b2"]);
});

test("older computers without web_push_v1 never receive push_* ops or foreground.visible (T-2097)", (t) => {
  mockSockets(t);
  class PlainBrowser extends FrameBrowser {
    auth() { return JSON.stringify({ kind: "auth" }); }
    accept() {
      return JSON.stringify({
        reply: { result: "ready", incarnation: "inc-1", next: 1, features: ["awareness", "write_operations_v1"] },
      });
    }
    packet(body) { return body; }
  }
  const sent = [];
  const conn = new Connection({
    Browser: PlainBrowser,
    identity: { seed: "s", credential: "cred-1", boards: [] },
    save: async () => {},
    onState: () => {},
    onReady: () => {},
    onReply: () => {},
    onLost: () => {},
  });
  conn.online = true;
  conn.features = ["awareness", "write_operations_v1"];
  conn.incarnation = "inc-1";
  conn.next = 1;
  conn.crypto = new PlainBrowser();
  conn.socket = { readyState: 1, send: (raw) => sent.push(JSON.parse(raw)), close: () => {} };

  for (const op of ["push_status", "push_configure", "push_disable", "push_test"]) {
    assert.equal(conn.request({ op }), undefined, `${op} blocked without web_push_v1`);
  }
  assert.equal(conn.request({ op: "foreground", ticket: "01ABC", visible: true }), 1);
  assert.deepEqual(sent[0].request, { op: "foreground", ticket: "01ABC" }, "visible stripped for legacy host");

  conn.features = ["awareness", "write_operations_v1", "web_push_v1"];
  assert.equal(conn.request({ op: "foreground", ticket: "01ABC", visible: true }), 2);
  assert.deepEqual(sent[1].request, { op: "foreground", ticket: "01ABC", visible: true });
});

function setupPushEnv(t, { pushInfo = { version: 1, public_key: TEST_VAPID_KEY, vapid_key_id: "vapid-1" }, features = ["awareness", "write_operations_v1", "web_push_v1"], tickets = null } = {}) {
  let currentPushInfo = pushInfo;
  let permission = "granted";
  let subSeq = 0;
  let activeSub = null;
  const closedNotices = [];
  let swNotifications = [];
  const nativeNotices = [];

  const makeSub = (p256dh = TEST_P256DH_1, auth = TEST_AUTH_1) => {
    const id = ++subSeq;
    return {
      endpoint: `https://web.push.apple.com/sub-${id}`,
      unsubscribed: false,
      toJSON: () => ({ endpoint: `https://web.push.apple.com/sub-${id}`, keys: { p256dh, auth } }),
      unsubscribe: async function () {
        this.unsubscribed = true;
        if (activeSub === this) activeSub = null;
        return true;
      },
    };
  };
  let nextSubKeys = [TEST_P256DH_1, TEST_AUTH_1];

  const prevDoc = globalThis.document;
  const prevNav = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  const prevNotif = globalThis.Notification;
  const prevPM = globalThis.PushManager;
  const prevFetch = globalThis.fetch;
  const prevMatch = globalThis.matchMedia;
  const prevHist = globalThis.history;
  const prevLoc = Object.getOwnPropertyDescriptor(globalThis, "location");

  globalThis.document = {
    hidden: false,
    hasFocus: () => true,
    documentElement: { dataset: {} },
  };
  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: {
      onLine: true,
      userAgent: "Mozilla/5.0 (Linux; Android 14)",
      platform: "Linux armv8l",
      maxTouchPoints: 5,
      serviceWorker: {
        getRegistration: async () => ({
          pushManager: {
            getSubscription: async () => activeSub,
            subscribe: async () => {
              activeSub = makeSub(nextSubKeys[0], nextSubKeys[1]);
              return activeSub;
            },
          },
          getNotifications: async () => swNotifications,
        }),
      },
    },
  });
  globalThis.Notification = class FakeNotification {
    static get permission() { return permission; }
    static async requestPermission() { return permission; }
    constructor(title, options) {
      this.title = title;
      this.options = options;
      nativeNotices.push(this);
    }
    close() {}
  };
  globalThis.PushManager = function PushManager() {};
  globalThis.matchMedia = () => ({ matches: true });
  globalThis.history = { state: null, pushState(s) { this.state = s; }, replaceState(s) { this.state = s; }, back() {} };
  Object.defineProperty(globalThis, "location", {
    configurable: true,
    value: { origin: "https://example.test", pathname: "/", search: "", hash: "" },
  });
  globalThis.fetch = async (url) => {
    if (String(url).includes("push-info")) {
      if (!currentPushInfo) return { ok: false, status: 404, json: async () => null };
      return { ok: true, status: 200, json: async () => currentPushInfo };
    }
    return { ok: false, status: 404, json: async () => null };
  };

  const relayFrames = [];
  const relayState = {
    revision: 0,
    rows: new Map(), // board -> { group, subscription_id, status, endpoint, vapid_key_id, grant }
    staleNext: false,
    nextOutcome: "ok",
  };
  const macFrames = [];
  const macStates = new Map(); // board -> { revision, subscription_id, hide_details, finished_turns, available, status, last_test }
  const ensureMac = (b) => {
    if (!macStates.has(b)) {
      macStates.set(b, {
        revision: 0,
        subscription_id: null,
        hide_details: false,
        finished_turns: false,
        available: true,
        status: "off",
        last_test: null,
      });
    }
    return macStates.get(b);
  };
  let macStaleOnce = false;

  const sockets = [];
  t.mock.method(globalThis, "WebSocket", function () {
    const ws = {
      readyState: 1,
      sent: [],
      board: null,
      send(raw) {
        const wire = JSON.parse(raw);
        this.sent.push(wire);
        queueMicrotask(() => {
          if (this.closed) return;
          if (wire.kind === "auth") {
            this.onmessage?.({ data: JSON.stringify({ kind: "authenticated", credential: wire.credential || "cred-1" }) });
          } else if (wire.kind === "connect") {
            this.board = wire.board;
            this.onmessage?.({
              data: JSON.stringify({ kind: "welcome", welcome: { board: wire.board, grant: `grant-${wire.board}` } }),
            });
          } else if (wire.kind === "push_get") {
            relayFrames.push(wire);
            if (relayState.getOutcome) {
              const outcome = relayState.getOutcome;
              relayState.getOutcome = null;
              if (outcome === "silent") return;
              if (outcome === "drop") return this.onclose?.();
              this.onmessage?.({ data: JSON.stringify({ kind: "push_result", id: wire.id, outcome, retry_after: null }) });
              return;
            }
            const row = relayState.rows.get(wire.board);
            this.onmessage?.({
              data: JSON.stringify({
                kind: "push_state",
                id: wire.id,
                revision: relayState.revision,
                status: row?.status || "off",
                group: row?.group || null,
                subscription_id: row?.subscription_id || null,
              }),
            });
          } else if (["push_set", "push_clear", "push_clear_all"].includes(wire.kind)) {
            relayFrames.push(wire);
            if (relayState.staleNext || wire.expected_revision !== relayState.revision) {
              relayState.staleNext = false;
              relayState.revision++;
              this.onmessage?.({ data: JSON.stringify({ kind: "push_result", id: wire.id, outcome: "stale", retry_after: null }) });
              return;
            }
            if (wire.kind === "push_set") {
              const existing = relayState.rows.get(wire.board);
              if (
                existing &&
                existing.subscription_id === wire.subscription_id &&
                existing.group &&
                existing.group !== wire.group
              ) {
                this.onmessage?.({ data: JSON.stringify({ kind: "push_result", id: wire.id, outcome: "invalid", retry_after: null }) });
                return;
              }
            }
            const outcome = relayState.nextOutcome;
            relayState.nextOutcome = "ok";
            if (outcome === "ok") {
              relayState.revision++;
              if (wire.kind === "push_set") {
                relayState.rows.set(wire.board, {
                  group: wire.group,
                  subscription_id: wire.subscription_id,
                  status: "on",
                  endpoint: wire.endpoint,
                  vapid_key_id: wire.vapid_key_id,
                  grant: wire.grant,
                });
              } else if (wire.kind === "push_clear") {
                for (const [b, r] of [...relayState.rows]) if (r.group === wire.group) relayState.rows.delete(b);
              } else if (wire.kind === "push_clear_all") {
                relayState.rows.clear();
              }
            }
            this.onmessage?.({ data: JSON.stringify({ kind: "push_result", id: wire.id, outcome, retry_after: null }) });
          } else if (wire.request) {
            const b = this.board || "board-a";
            macFrames.push({ board: b, ...wire });
            const st = ensureMac(b);
            const { id, request, operation } = wire;
            const reply = (r) => this.onmessage?.({ data: JSON.stringify({ kind: "packet", id, reply: r }) });
            if (request.op === "snapshot") {
              reply({
                result: "board",
                title: b === "board-a" ? "Mesimon" : "Second",
                columns: ["TODO", "IN PROGRESS"],
                tickets: tickets || [{ id: "01TICKET1", key: "T-1", title: "First", column: "IN PROGRESS", agent: null }],
              });
            } else if (request.op === "foreground") {
              reply({ result: "delivery", status: "observed" });
            } else if (request.op === "push_status") {
              reply({ result: "push_status", ...st });
            } else if (request.op === "push_configure") {
              if (!st.available) return reply({ result: "rejected", message: "push unavailable" });
              if (macStaleOnce) {
                macStaleOnce = false;
                st.revision++;
                return reply({ result: "rejected", message: "stale" });
              }
              const same = st.subscription_id === request.subscription_id;
              const unchanged = same && st.hide_details === !!request.hide_details && st.finished_turns === !!request.finished_turns;
              if (!unchanged && request.expected_revision !== st.revision) return reply({ result: "rejected", message: "stale" });
              if (!unchanged) {
                st.revision++;
                st.subscription_id = request.subscription_id;
                st.hide_details = !!request.hide_details;
                st.finished_turns = !!request.finished_turns;
                st.last_test = null;
              }
              st.status = "on";
              reply({ result: "push_status", ...st });
            } else if (request.op === "push_disable") {
              if (request.expected_revision !== st.revision) return reply({ result: "rejected", message: "stale" });
              st.revision++;
              st.subscription_id = null;
              st.hide_details = false;
              st.finished_turns = false;
              st.status = "off";
              st.last_test = null;
              reply({ result: "push_status", ...st });
            } else if (request.op === "push_test") {
              if (!operation) return reply({ result: "rejected", message: "operation required" });
              if (request.expected_revision !== st.revision) return reply({ result: "rejected", message: "stale" });
              st.last_test = { operation, outcome: "queued" };
              reply({ result: "delivery", status: "queued" });
            }
          }
        });
      },
      close() {
        this.closed = true;
        this.readyState = 3;
      },
    };
    sockets.push(ws);
    queueMicrotask(() => !ws.closed && ws.onopen?.());
    return ws;
  });

  t.after(() => {
    if (prevDoc) globalThis.document = prevDoc; else delete globalThis.document;
    if (prevNav) Object.defineProperty(globalThis, "navigator", prevNav); else delete globalThis.navigator;
    if (prevNotif) globalThis.Notification = prevNotif; else delete globalThis.Notification;
    if (prevPM) globalThis.PushManager = prevPM; else delete globalThis.PushManager;
    if (prevFetch) globalThis.fetch = prevFetch; else delete globalThis.fetch;
    if (prevMatch) globalThis.matchMedia = prevMatch; else delete globalThis.matchMedia;
    if (prevHist) globalThis.history = prevHist; else delete globalThis.history;
    if (prevLoc) Object.defineProperty(globalThis, "location", prevLoc); else delete globalThis.location;
  });

  const db = { identity: null, push: null, peers: new Map() };
  const storage = {
    read: async () => db.identity,
    save: async (v) => { db.identity = structuredClone(v); },
    readBoard: async () => undefined,
    saveBoard: async () => {},
    readSent: async () => undefined,
    saveSent: async () => {},
    readNotes: async () => undefined,
    saveNotes: async () => {},
    readPrompts: async () => undefined,
    savePrompts: async () => {},
    readPeers: async (b) => db.peers.get(b),
    savePeers: async (b, v) => { db.peers.set(b, structuredClone(v)); },
    readPush: async () => structuredClone(db.push),
    savePush: async (v) => { db.push = structuredClone(v); },
    changePush: async (change) => {
      const next = change(structuredClone(db.push));
      if (next) db.push = structuredClone(next);
    },
    dropPush: async () => { db.push = null; },
    dropBoards: async () => {},
  };

  class PushBrowser extends FrameBrowser {
    seed() { return "seed-hex"; }
    auth(credential) { return JSON.stringify({ kind: "auth", credential: credential ?? null }); }
    connect(pin) { return JSON.stringify({ kind: "connect", board: JSON.parse(pin).board }); }
    accept() {
      return JSON.stringify({ reply: { result: "ready", incarnation: "inc-1", next: 1, features } });
    }
    packet(text) { return text; }
  }

  return {
    PushBrowser,
    storage,
    db,
    sockets,
    relayFrames,
    relayState,
    macFrames,
    macStates,
    ensureMac,
    nativeNotices,
    closedNotices,
    setPushInfo: (v) => { currentPushInfo = v; },
    setPermission: (v) => { permission = v; },
    setNextSubKeys: (k) => { nextSubKeys = k; },
    setMacStaleOnce: (v) => { macStaleOnce = v; },
    getActiveSub: () => activeSub,
    setSwNotifications: (list) => { swNotifications = list; },
  };
}

const flushPushTasks = async (rounds = 6) => {
  for (let i = 0; i < rounds; i++) await new Promise((r) => setTimeout(r, 0));
};

test("missing or unsupported /push-info disables Web Push and never trusts PushState or requests permission (T-2097)", async (t) => {
  const env = setupPushEnv(t, { pushInfo: null });
  let askedPermission = false;
  globalThis.Notification.requestPermission = async () => {
    askedPermission = true;
    return "granted";
  };
  env.setPermission("default");
  const store = new Store(env.PushBrowser);
  await store.boot(env.storage, {
    seed: "s",
    credential: "cred-1",
    boards: [{ pin: { board: "board-a", grant: "grant-board-a" }, title: "Mesimon" }],
  });
  await flushPushTasks();
  assert.equal(store.pushRelayState, "unsupported");
  assert.equal(store.pushSupported, false);
  await store.setNotifyPhone(true);
  assert.equal(askedPermission, false, "never prompts for permission when /push-info is unsupported");
  assert.equal(store.pushEnabled, false);
  assert.equal(env.relayFrames.length, 0, "never sends push_* frames to an older relay");
  store.pushControl.stop();
  store.cluster.stop(store.base);
  store.base.stop();
  store.mailbox.stop();
  clearTimeout(store.calmTimer);
  await flushPushTasks(5);
});

test("PushSet registers at relay before push_configure, retries stale revisions, refreshes on active open, and suppresses duplicate alerts (T-2097)", async (t) => {
  const env = setupPushEnv(t);
  const store = new Store(env.PushBrowser);
  await store.boot(env.storage, {
    seed: "s",
    credential: "cred-1",
    boards: [{ pin: { board: "board-a", grant: "grant-board-a" }, title: "Mesimon" }],
  });
  await flushPushTasks();
  assert.equal(store.pushRelayState, "available");
  assert.equal(store.pushSupported, true);

  // Before push is enabled, connected-browser awareness alerts still fire.
  store.onReply({ result: "awareness", ticket: "01OTHER", alert: true, awareness: { phase: "waiting_for_input", headline: "Need input" } });
  assert.equal(env.nativeNotices.length, 1);

  // Inject one stale revision on both relay and Mac to prove automatic re-read + retry.
  env.relayState.staleNext = true;
  env.setMacStaleOnce(true);
  await store.setNotifyPhone(true);
  await flushPushTasks();

  assert.equal(store.pushEnabled, true);
  const pushSets = env.relayFrames.filter((f) => f.kind === "push_set");
  assert.equal(pushSets.length, 2, "retried PushSet once after stale revision");
  assert(!("p256dh" in pushSets[1]) && !("auth" in pushSets[1]), "encryption keys never travel on relay frames");
  assert.match(pushSets[1].subscription_id, /^[0-9a-f]{32}$/);
  assert.match(pushSets[1].group, /^[0-9a-f]{32}$/);

  const macConfigures = env.macFrames.filter((f) => f.request.op === "push_configure");
  assert.equal(macConfigures.length, 2, "retried push_configure once after stale revision");
  assert.equal(macConfigures[1].request.p256dh, TEST_P256DH_1);
  assert.equal(macConfigures[1].request.auth, TEST_AUTH_1);
  assert(!("endpoint" in macConfigures[1].request), "endpoint never travels to Mac");
  assert.equal(macConfigures[1].request.hide_details, false);
  assert.equal(macConfigures[1].request.finished_turns, false);
  assert.equal(store.boardPushStatusWords(store.boardRows[0]), "On");

  // Once Mac acknowledges subscription, duplicate showAlert and showHandAlert are suppressed.
  store.onReply({ result: "awareness", ticket: "01OTHER", alert: true, awareness: { phase: "waiting_for_input", headline: "Need input" } });
  assert.equal(env.nativeNotices.length, 1, "awareness alert suppressed while Mac Web Push is on");

  // Active open (visibility return) repeats PushSet to refresh the relay registration.
  const setsBeforeOpen = env.relayFrames.filter((f) => f.kind === "push_set").length;
  globalThis.document.hidden = true;
  store.visibility();
  globalThis.document.hidden = false;
  store.visibility();
  await flushPushTasks(20);
  assert(
    env.relayFrames.filter((f) => f.kind === "push_set").length > setsBeforeOpen,
    "active open repeats PushSet to refresh relay registration",
  );

  // Send a test -> queued -> accepted honest copy (never claims guaranteed display).
  await store.sendPushTest();
  assert.equal(store.pushTestPending, true);
  const macSt = env.ensureMac("board-a");
  assert(macSt.last_test?.operation, "push_test sent outer operation UUID");
  macSt.last_test.outcome = "accepted";
  await store.readMacPushStatus("board-a", store.base, true);
  assert.equal(store.pushTestPending, false);
  assert.equal(store.pushTestNote, "The push service took it. Waiting for this phone to show it…");

  // Only this test's own notification says it was shown: not a ticket's, another board's or an older test's.
  const op = macSt.last_test.operation;
  for (const other of ["#board=board-a&ticket=01TICKET1", "#board=board-z", "#board=board-a&test=older", ""])
    store.pushShown(`https://example.test/${other}`);
  assert.match(store.pushTestNote, /Waiting for this phone/);
  store.pushTestState.startedAt -= 30000;
  store.pollPushTick();
  assert.match(store.pushTestNote, /has not shown it/);
  store.pushShown(`https://example.test/#board=board-a&test=${op}`);
  assert.equal(store.pushTestNote, "This phone showed the test notification.");
  await store.readMacPushStatus("board-a", store.base, true);
  store.pollPushTick();
  assert.equal(store.pushTestNote, "This phone showed the test notification.", "a later status never takes it back");

  // A computer before T-2117 names the board alone, and a phone that shows a push without asking sw.js
  // is found by looking. The last test's notification is closed first, so it cannot answer for this one.
  let olderClosed = false;
  env.setSwNotifications([{ data: { navigate: "https://example.test/#board=board-a" }, close() { olderClosed = true; env.setSwNotifications([]); } }]);
  await store.sendPushTest();
  assert.equal(olderClosed, true);
  env.ensureMac("board-a").last_test.outcome = "accepted";
  await store.readMacPushStatus("board-a", store.base, true);
  await flushPushTasks();
  assert.match(store.pushTestNote, /Waiting for this phone/);
  env.setSwNotifications([{ navigate: "https://example.test/#board=board-a", close() {} }]);
  store.pollPushTick();
  await flushPushTasks();
  assert.equal(store.pushTestNote, "This phone showed the test notification.");

  store.pushControl.stop();
  store.cluster.stop(store.base);
  store.base.stop();
  store.mailbox.stop();
  clearTimeout(store.calmTimer);
  await flushPushTasks(5);
});

test("multi-Mac peerPin shares one logical board group, resolves cold deep links, and replaces subscription on needs_resubscribe (T-2097)", async (t) => {
  const env = setupPushEnv(t);
  const peerBoard = "b".repeat(32);
  const peerGrant = "c".repeat(32);
  env.db.peers.set("board-a", {
    peers: [
      {
        device: "d".repeat(32),
        name: "Studio",
        pin: { board: peerBoard, grant: peerGrant, host: { sign: "e".repeat(64), kex: "f".repeat(64) } },
      },
    ],
  });
  // Cold boot deep link targeting peerBoard (not in identity.boards, only in stored peers) + hash clearing!
  globalThis.location.hash = `#board=${peerBoard}&ticket=01TICKET1`;
  let clearedUrl = null;
  globalThis.history.replaceState = (s, _t, url) => {
    globalThis.history.state = s;
    if (url !== undefined) {
      clearedUrl = url;
      globalThis.location.hash = "";
    }
  };

  const store = new Store(env.PushBrowser);
  await store.boot(env.storage, {
    seed: "s",
    credential: "cred-1",
    boards: [{ pin: { board: "board-a", grant: "grant-board-a" }, title: "Mesimon" }],
  });
  await flushPushTasks(20);
  assert.equal(clearedUrl, "/", "startup deep link clears #board & #ticket hash after reading");
  assert.equal(store.active?.pin.board, "board-a", "resolved peerPin deep link to owning logical board");
  assert.equal(store.detailOpen, true);
  assert.equal(store.board?.selected, "01TICKET1");

  await store.setNotifyPhone(true);
  await flushPushTasks(25);

  const rowA = env.relayState.rows.get("board-a");
  const rowPeer = env.relayState.rows.get(peerBoard);
  assert(rowA && rowPeer, "both paired and peerPin Macs registered at relay");
  assert.equal(rowA.group, rowPeer.group, "both Macs of the logical board share one random group");
  const firstSubId = rowA.subscription_id;

  // Simulate needs_resubscribe reported by Mac -> replaces subscription with a fresh random subscription_id + new keys.
  env.setNextSubKeys([TEST_P256DH_2, TEST_AUTH_2]);
  const oldSub = env.getActiveSub();
  env.ensureMac("board-a").status = "needs_resubscribe";
  store.base._pushStatus = undefined;
  await store.syncPush({ activeOpen: true });
  await flushPushTasks(30);

  assert.equal(oldSub.unsubscribed, true, "old PushSubscription unsubscribed cleanly");
  const renewedSubId = env.relayState.rows.get("board-a").subscription_id;
  assert.notEqual(renewedSubId, firstSubId, "minted a fresh random subscription_id on replacement");
  const latestMacCfg = env.macFrames.filter((f) => f.board === "board-a" && f.request.op === "push_configure").at(-1);
  assert.equal(latestMacCfg.request.subscription_id, renewedSubId);
  assert.equal(latestMacCfg.request.p256dh, TEST_P256DH_2);

  // clearSettledNotifications closes settled notifications and leaves a test alone, from a computer of
  // either build: closing it under the open page hid every Send a test (T-2117).
  const closedIds = [];
  env.setSwNotifications([
    { body: "Hand raised", data: { navigate: "https://example.test/#board=board-a&ticket=01TICKET1" }, close() { closedIds.push("01TICKET1"); } },
    { body: "Phone notifications are on", data: { navigate: "https://example.test/#board=board-a" }, close() { closedIds.push("test"); } },
    { body: "Phone notifications are on", data: { navigate: "https://example.test/#board=board-a&test=op-1" }, close() { closedIds.push("test"); } },
  ]);
  store.clearSettledNotifications();
  await flushPushTasks();
  assert.deepEqual(closedIds, ["01TICKET1"]);

  // A finished turn asks nothing, so it stays until its agent works again, with the board's name first or not.
  const doneClosed = [];
  const done = { ...store.board.tickets[0], id: "01DONE" };
  store.board.tickets.push(done);
  env.setSwNotifications(
    ["Turn finished", "simbly · Turn finished", "simbly · Review · Turn finished"].map((body) => ({
      body, data: { navigate: "https://example.test/#board=board-a&ticket=01DONE" }, close() { doneClosed.push(body); },
    })),
  );
  store.clearSettledNotifications();
  await flushPushTasks();
  assert.deepEqual(doneClosed, []);
  done.agent = { state: "working" };
  store.clearSettledNotifications();
  await flushPushTasks();
  assert.equal(doneClosed.length, 3);

  store.pushControl.stop();
  store.cluster.stop(store.base);
  store.base.stop();
  store.mailbox.stop();
  clearTimeout(store.calmTimer);
  await flushPushTasks(5);
});

test("offline board-off and forget-board clears persist and replay on clear-only relay, and forget() clears relay before erasing identity (T-2097)", async (t) => {
  const env = setupPushEnv(t);
  const store = new Store(env.PushBrowser);
  await store.boot(env.storage, {
    seed: "s",
    credential: "cred-old",
    boards: [
      { pin: { board: "board-a", grant: "grant-board-a" }, title: "Alpha" },
      { pin: { board: "board-b", grant: "grant-board-b" }, title: "Beta" },
    ],
  });
  await flushPushTasks(25);
  await store.setNotifyPhone(true);
  await flushPushTasks(30);
  const groupB = env.relayState.rows.get("board-b")?.group;
  assert(groupB, "board-b registered with its own group");

  // Go offline and forget board-b: pending PushClear persists in "push" record and replays on next positive probe (even clear: true!).
  Object.defineProperty(globalThis.navigator, "onLine", { configurable: true, value: false });
  store.setOnline(false);
  await store.forgetBoard("board-b");
  assert(env.db.push.pendingClears.some((c) => c.group === groupB), "pending clear persisted offline");
  assert(env.relayState.rows.has("board-b"), "relay row still present while offline");

  // Relay restarts in clear-only mode ({ version: 1, clear: true }); coming back online replays PushClear until ok!
  env.setPushInfo({ version: 1, clear: true });
  Object.defineProperty(globalThis.navigator, "onLine", { configurable: true, value: true });
  store.setOnline(true);
  await flushPushTasks(30);
  assert.equal(store.pushRelayState, "clear_only");
  assert.equal(store.pushSupported, false);
  assert(!env.relayState.rows.has("board-b"), "replayed pending PushClear on clear-only relay");
  assert.equal(env.db.push.pendingClears.length, 0, "cleared pendingClears after ok");

  // Re-enable full relay and verify forget() sends PushClearAll under cred-old BEFORE erasing identity!
  env.setPushInfo({ version: 1, public_key: TEST_VAPID_KEY, vapid_key_id: "vapid-1" });
  await store.probePushInfo({ activeOpen: true });
  await flushPushTasks(25);
  assert(env.relayState.rows.has("board-a"));

  await store.forget();
  await flushPushTasks(15);
  const clearAllSocket = env.sockets.find((s) => s.sent.some((f) => f.kind === "push_clear_all"));
  assert(clearAllSocket, "forget() sent push_clear_all");
  assert.equal(
    clearAllSocket.sent.find((f) => f.kind === "auth")?.credential,
    "cred-old",
    "push_clear_all authenticated with the old browser credential before erasing identity",
  );
  assert.equal(env.relayState.rows.size, 0, "all relay push rows cleared");
  assert.equal(env.db.push, null, "IndexedDB push state erased");
  assert.equal(store.identity.credential, undefined, "new identity has no old credential");
  store.pushControl.stop();
  store.cluster.stop(store.base);
  store.base.stop();
  store.mailbox.stop();
  clearTimeout(store.calmTimer);
  await flushPushTasks(5);
});

test("Mac available:false recovery, concurrent Hide details toggle serialization, VAPID rotation re-probe, socket drop safety, and reload forget push_disable revision (T-2097)", async (t) => {
  const env = setupPushEnv(t);
  // Start with Mac push temporarily unavailable (e.g. PushHost publish not finished yet).
  env.ensureMac("board-a").available = false;

  const store = new Store(env.PushBrowser);
  await store.boot(env.storage, {
    seed: "s",
    credential: "cred-1",
    boards: [{ pin: { board: "board-a", grant: "grant-board-a" }, title: "Alpha" }],
  });
  await flushPushTasks(15);

  await store.setNotifyPhone(true);
  await flushPushTasks(15);
  assert.equal(store.boardPushStatusWords(store.boardRows[0]), "Your computer isn’t ready to send notifications");
  assert.equal(store.pushTestNote, "Your computer isn’t ready to send notifications");

  // Mac becomes available -> pollPushTick re-reads push_status over the wire (never wedged on cached available:false) and configures!
  env.ensureMac("board-a").available = true;
  store._lastPushRetryAt = 0;
  store.pollPushTick();
  await flushPushTasks(20);
  assert.equal(store.boardPushStatusWords(store.boardRows[0]), "On");

  // Concurrent syncPush + setPushHideDetails(true) queues follow-up pass and never drops hide_details:true!
  const p1 = store.syncPush({ activeOpen: false });
  const p2 = store.setPushHideDetails(true);
  await Promise.all([p1, p2]);
  await flushPushTasks(20);
  assert.equal(env.ensureMac("board-a").hide_details, true, "Mac received hide_details:true after queued sync");
  assert.equal(store.push.boards["board-a"].acked.hide, true);

  // Live VAPID rotation + needs_resubscribe re-probes /push-info before subscribing with rotated key!
  const ROTATED_VAPID = TEST_P256DH_1;
  env.setPushInfo({ version: 1, public_key: ROTATED_VAPID, vapid_key_id: "vapid-rotated-2" });
  env.setNextSubKeys([TEST_P256DH_2, TEST_AUTH_2]);
  env.ensureMac("board-a").status = "needs_resubscribe";
  await store.syncPush({ activeOpen: true });
  await flushPushTasks(30);
  assert.equal(store.push.vapidKeyId, "vapid-rotated-2", "re-probed /push-info before resubscribing");
  assert.equal(env.relayState.rows.get("board-a").vapid_key_id, "vapid-rotated-2");

  // Socket drop during requestMacPush settles immediately via askings without deadlocking!
  let droppedResolved = false;
  const pendingAsk = store.requestMacPush(store.base, { op: "push_status" }).then((r) => {
    droppedResolved = r === undefined;
  });
  store.rejectAsks(store.base);
  await pendingAsk;
  assert.equal(droppedResolved, true, "requestMacPush resolves cleanly when socket drops/swaps");

  // Simulate post-reload uncached conn._pushStatus while Mac revision > 0: forget() reads real revision and disables Mac cleanly!
  store.base._pushStatus = undefined;
  store.macPushStates.clear();
  assert(env.ensureMac("board-a").revision > 0);
  await store.forget();
  await flushPushTasks(15);
  assert.equal(env.ensureMac("board-a").status, "off", "forget() read Mac revision and disabled Mac push");

  store.pushControl.stop();
  store.cluster.stop(store.base);
  store.base.stop();
  store.mailbox.stop();
  clearTimeout(store.calmTimer);
  await flushPushTasks(5);
});

test("two open pages share IndexedDB push state without undoing each other's opt-out or opt-in (T-2097 Fable P1 #1)", async (t) => {
  const env = setupPushEnv(t);
  const makeBoards = () => [{ pin: { board: "board-a", grant: "grant-board-a" }, title: "Alpha" }];

  // (a) Both pages boot while notifications are ON; Page A turns Notify this phone OFF -> Page B foregrounds/reconnects -> stays OFF!
  const storeA = new Store(env.PushBrowser);
  await storeA.boot(env.storage, { seed: "s", credential: "cred-1", boards: makeBoards() });
  await flushPushTasks(15);
  await storeA.setNotifyPhone(true);
  await flushPushTasks(20);
  assert.equal(storeA.pushEnabled, true);
  assert.equal(env.ensureMac("board-a").status, "on");

  const storeB = new Store(env.PushBrowser);
  await storeB.boot(env.storage, { seed: "s", credential: "cred-1", boards: makeBoards() });
  await flushPushTasks(20);
  assert.equal(storeB.pushEnabled, true, "Page B booted while notifications were on");

  // Page A turns Notify this phone OFF.
  await storeA.setNotifyPhone(false);
  await flushPushTasks(20);
  assert.equal(env.db.push.enabled, false);
  assert.equal(env.relayState.rows.size, 0);
  assert.equal(env.ensureMac("board-a").status, "off");
  assert.equal(env.getActiveSub(), null);

  // Page B returns to foreground, opens Settings, and reconnects to Mac -> never resubscribes or re-enables!
  globalThis.document.hidden = true;
  storeB.visibility();
  globalThis.document.hidden = false;
  storeB.visibility();
  storeB.openSettings(true);
  await storeB.onHostPushConnected("board-a", storeB.base);
  await flushPushTasks(25);

  assert.equal(storeB.pushEnabled, false, "Page B picked up Page A's opt-out");
  assert.equal(env.db.push.enabled, false, "saved state stays disabled");
  assert.equal(env.getActiveSub(), null, "Page B created zero new browser push subscriptions");
  assert.equal(env.relayState.rows.size, 0, "relay rows stay empty");
  assert.equal(env.ensureMac("board-a").status, "off", "Mac push stays off");

  // (b) Reverse direction: both pages have notifications OFF in memory; Page A turns Notify this phone ON -> Page B connects -> does NOT send push_disable!
  await storeA.setNotifyPhone(true);
  await flushPushTasks(25);
  assert.equal(env.db.push.enabled, true);
  assert.equal(env.ensureMac("board-a").status, "on");
  assert(env.relayState.rows.has("board-a"));

  const disablesBefore = env.macFrames.filter((f) => f.request.op === "push_disable").length;
  await storeB.onHostPushConnected("board-a", storeB.base);
  await storeB.syncPush({ activeOpen: true });
  await flushPushTasks(25);

  const disablesAfter = env.macFrames.filter((f) => f.request.op === "push_disable").length;
  assert.equal(disablesAfter, disablesBefore, "Page B did NOT send push_disable over Page A's opt-in");
  assert.equal(storeB.pushEnabled, true, "Page B picked up Page A's opt-in");
  assert.equal(env.ensureMac("board-a").status, "on", "Mac push stays on");
  assert(env.relayState.rows.has("board-a"), "relay registration stays active");

  for (const s of [storeA, storeB]) {
    s.pushControl.stop();
    s.cluster.stop(s.base);
    s.base.stop();
    s.mailbox.stop();
    clearTimeout(s.calmTimer);
  }
});

test("an old page's failed Off never undoes a newer On from another page (T-2117)", async (t) => {
  const tick = (store) => { store._lastPushRetryAt = Date.now() - 60000; store.pollPushTick(); };
  const press = (store) => store.retryPush();
  const whole = { off: (s) => s.setNotifyPhone(false), on: (s) => s.setNotifyPhone(true), clear: "push_clear_all" };
  const board = { off: (s) => s.setBoardPush("board-a", false), on: (s) => s.setBoardPush("board-a", true), clear: "push_clear" };
  for (const [name, { off, on, clear }, again] of [
    ["whole phone, by itself", whole, tick],
    ["whole phone, Try again", whole, press],
    ["one board, by itself", board, tick],
    ["one board, Try again", board, press],
  ]) {
    await t.test(name, async (t) => {
      const env = setupPushEnv(t);
      const open = async () => {
        const store = new Store(env.PushBrowser);
        await store.boot(env.storage, {
          seed: "s", credential: "cred-1",
          boards: [{ pin: { board: "board-a", grant: "grant-board-a" }, title: "Alpha" }],
        });
        await flushPushTasks(20);
        return store;
      };
      const stores = [await open()];
      const [a] = stores;
      const clears = () => env.relayFrames.filter((f) => f.kind === clear).length;
      const onEverywhere = (why) => {
        assert(env.relayState.rows.has("board-a"), `${why}: the registration stays`);
        assert.equal(env.db.push.enabled, true, why);
        assert.equal(env.db.push.boards["board-a"].enabled, true, why);
        assert.equal(env.db.push.pendingClearAll, false, why);
        assert.deepEqual(env.db.push.pendingClears, [], why);
      };
      await a.setNotifyPhone(true);
      await flushPushTasks(20);

      // A's Off fails; B opens and turns it On; A's retry comes after.
      env.relayState.nextOutcome = "unavailable";
      await off(a);
      await flushPushTasks(20);
      assert.equal(a.pushRetryOffered, true);
      stores.push(await open());
      const b = stores[1];
      await on(b);
      await flushPushTasks(25);
      onEverywhere("B turned it on");
      const before = clears();
      again(a);
      await flushPushTasks(25);
      onEverywhere("A retried");
      assert.equal(clears(), before, "A sent no clear");
      assert.equal(a.pushEnabled && a.boardPushEnabled("board-a"), true, "A shows what B chose");
      assert.equal(a.pushRetryOffered, false);
      const newer = structuredClone(env.db.push);

      // The On is saved while A's clear is under way: before the relay's next
      // revision, and between the relay's ok and A's own save.
      for (const when of ["stale", "ok"]) {
        env.relayState.nextOutcome = "unavailable";
        await off(a);
        await flushPushTasks(20);
        const real = a.pushControl.sendRaw.bind(a.pushControl);
        let sent = 0;
        a.pushControl.sendRaw = async (frame, ...rest) => {
          if (frame.kind === clear && !sent++ && when === "stale") env.relayState.staleNext = true;
          const reply = await real(frame, ...rest);
          if (frame.kind === clear && reply.outcome === when) env.db.push = structuredClone(newer);
          return reply;
        };
        await a.replayPendingClears();
        delete a.pushControl.sendRaw;
        assert.equal(sent, 1, `${when}: never sent again after the On`);
        assert.equal(env.db.push.enabled, true, `${when}: the newer On is still saved`);
        assert.deepEqual(env.db.push.pendingClears, [], when);
        assert.equal(a.pushEnabled, true, when);
        await a.syncPush({ activeOpen: true });
        await flushPushTasks(25);
        onEverywhere(`${when}: registered again`);
      }

      // Nobody took this one back, so it does go.
      env.relayState.nextOutcome = "unavailable";
      await off(a);
      await flushPushTasks(20);
      again(a);
      await flushPushTasks(25);
      assert.equal(env.relayState.rows.size, 0);
      assert.equal(env.db.push.pendingClearAll, false);
      assert.deepEqual(env.db.push.pendingClears, []);

      for (const s of stores) {
        s.pushControl.stop();
        s.cluster.stop(s.base);
        s.base.stop();
        s.mailbox.stop();
        clearTimeout(s.calmTimer);
      }
    });
  }
});

test("PushControl.stop() mid-open rejects pending call without wedging queue, and PushGet error push_result fails immediately (T-2097 Fable P2 #2)", async (t) => {
  const env = setupPushEnv(t);
  let holdAuth = true;
  const heldAuthReplies = [];
  const RealWS = globalThis.WebSocket;
  globalThis.WebSocket = function () {
    const ws = new RealWS();
    const origSend = ws.send.bind(ws);
    ws.send = (raw) => {
      const wire = JSON.parse(raw);
      if (wire.kind === "auth" && holdAuth) {
        heldAuthReplies.push(() => origSend(raw));
        return;
      }
      origSend(raw);
    };
    return ws;
  };

  const crypto = new env.PushBrowser("seed");
  const pc = new PushControl({ crypto, identity: { credential: "cred-1", name: "Phone" } });

  // Start a call that hangs mid-handshake, then call stop(): pending call must reject immediately!
  const first = pc.get("board-a");
  await flushPushTasks(3);
  assert.equal(heldAuthReplies.length, 1, "first socket waiting on auth reply");
  pc.stop();
  await assert.rejects(first, /push control closed/, "stop() mid-open rejected pending call");

  // Subsequent get() on the same PushControl instance must open a fresh socket and resolve cleanly!
  holdAuth = false;
  const state = await pc.get("board-a");
  assert.equal(state.kind, "push_state");

  // Failed PushGet answered with push_result rejects immediately instead of timing out after 10 s!
  env.relayState.getOutcome = "denied";
  const t0 = Date.now();
  await assert.rejects(pc.get("board-a"), /denied/, "push_result on push_get rejected immediately");
  assert(Date.now() - t0 < 1000, "did not wait for 10 s frame silence timeout");

  pc.stop();
});

test("merged pairings clear displaced relay group before PushSet and honor explicit Off, and non-push relays keep in-page alerts reachable (T-2097 Fable P2 #3, #4)", async (t) => {
  const env = setupPushEnv(t);
  const store = new Store(env.PushBrowser);
  await store.boot(env.storage, {
    seed: "s",
    credential: "cred-1",
    boards: [
      { pin: { board: "board-a", grant: "grant-board-a" }, title: "Alpha Mac 1" },
      { pin: { board: "board-b", grant: "grant-board-b" }, title: "Alpha Mac 2" },
      { pin: { board: "board-c", grant: "grant-board-c" }, title: "Beta Mac 1" },
      { pin: { board: "board-d", grant: "grant-board-d" }, title: "Beta Mac 2" },
    ],
  });
  await flushPushTasks(25);
  await store.setNotifyPhone(true);
  await flushPushTasks(35);

  const groupA = env.relayState.rows.get("board-a")?.group;
  const groupB = env.relayState.rows.get("board-b")?.group;
  const groupC = env.relayState.rows.get("board-c")?.group;
  assert(groupA && groupB && groupA !== groupB, "separate pairings initially registered distinct groups");
  assert(groupC);

  // User explicitly turns board-d OFF while it is still a separate pairing.
  await store.setBoardPush("board-d", false);
  await flushPushTasks(20);
  assert.equal(env.relayState.rows.has("board-d"), false);
  assert.equal(env.relayState.rows.has("board-c"), true);

  // Now board-a & board-b learn they share team-alpha (both were On), and board-c & board-d learn they share team-beta (one On, one explicitly Off)!
  store.identity.boards[0].team = "1".repeat(32);
  store.identity.boards[1].team = "1".repeat(32);
  store.identity.boards[2].team = "2".repeat(32);
  store.identity.boards[3].team = "2".repeat(32);

  env.relayFrames.length = 0;
  await store.syncPush({ activeOpen: true });
  await flushPushTasks(35);

  // Displaced groupB was cleared BEFORE PushSet moved board-b onto groupA!
  const clearBIdx = env.relayFrames.findIndex((f) => f.kind === "push_clear" && f.group === groupB);
  const setBIdx = env.relayFrames.findIndex((f) => f.kind === "push_set" && f.board === "board-b" && f.group === groupA);
  assert(clearBIdx >= 0, "queued and replayed PushClear for displaced groupB");
  assert(setBIdx > clearBIdx, "PushClear ran before PushSet with merged groupA");
  assert.equal(env.relayState.rows.get("board-a")?.group, groupA);
  assert.equal(env.relayState.rows.get("board-b")?.group, groupA, "board-b re-registered cleanly under groupA");

  // Explicit Off on board-d won over default On on board-c, clearing groupC and disabling board-c's Mac!
  assert.equal(store.boardPushEnabled("board-c"), false, "explicit Off won on merged logical board");
  assert.equal(env.relayState.rows.has("board-c"), false, "merged Off board cleared groupC at relay");
  assert.equal(env.ensureMac("board-c").status, "off", "merged Off board disabled board-c Mac");

  // Non-push relay still keeps in-page alerts reachable via enableAlerts() (P2 #4).
  env.setPushInfo(null);
  let askedPerm = 0;
  env.setPermission("default");
  globalThis.Notification.requestPermission = async () => {
    askedPerm++;
    env.setPermission("granted");
    return "granted";
  };
  await store.probePushInfo({ activeOpen: false });
  assert.equal(store.pushRelayState, "unsupported");
  await store.enableAlerts();
  assert.equal(askedPerm, 1);
  assert.equal(globalThis.Notification.permission, "granted");
  assert.equal(store.alertStatus, "Alerts enabled while this browser stays connected.");

  store.pushControl.stop();
  store.cluster.stop(store.base);
  store.base.stop();
  store.mailbox.stop();
  clearTimeout(store.calmTimer);
  await flushPushTasks(5);
});

// A queued letter knows its operation but never the host's command number.
function deliveryBox(t) {
  const box = phoneWrites(t);
  const { store, entry, base } = box;
  entry.collects = true;
  base.features.push("delivery_outcome_v1");
  store.rememberOutcomes(entry.pin.board, base);
  base.online = store.live = false;
  store.setDraft("only for s");
  store.submitPrompt();
  const item = store.letterOf(store.board.current);
  store.onPromptMail({ kind: "deposited" }, item);
  base.online = store.live = true;
  const queued = () => store.onPromptReply(item, { result: "delivery", status: "queued" });
  const outcome = (status, reason) => {
    const request = box.last("status");
    assert.deepEqual(request.body, { op: "status", operation: item.operation });
    assert.equal(request.operation, undefined);
    request.reply({ result: "delivery", status, reason });
  };
  return { ...box, item, queued, outcome };
}

test("confirmation and sealing cannot retarget an inherited main draft or its original entry", t => {
  const { store, base, entry, target, mail } = phoneWrites(t);
  entry.collects = true;
  base.online = store.live = false;
  globalThis.localStorage.getItem = () => null;
  store.setDraft("first");
  store.submitPrompt();
  assert.equal(store.awayAsk.entry, target);
  store.onReply(boardOf([card("x", working("replacement"))]));
  base.online = store.live = false;
  assert.equal(store.entry.review, true);
  store.confirmAway();
  store.sealPrompt(target, store.board.current);
  store.sealPrompt(store.entry, store.board.current);
  assert.equal(mail.filter(m => m.kind === "deposit").length, 0);
  assert.equal(target.draft, "first");
  assert.equal(store.entry.draft, "first");
});

test("operation status survives a reconnect and a reload, never deposits twice or reopens a queued receipt", async t => {
  const { store, base, item, queued, outcome, mail, target } = deliveryBox(t);
  queued();
  outcome("awaiting_delivery");
  queued();
  assert.equal(item.status, "awaiting_delivery");
  base.incarnation = "new";
  store.onReady(store.active);
  outcome("starting");
  const saved = store.promptMail.stored(item.board);
  assert.equal(saved[0].operation, item.operation);
  assert.equal(saved[0].envelope, undefined);
  store.promptMail.purge(item.board);
  store.promptsLoaded.clear();
  store.storage.readPrompts = async () => ({ items: saved });
  await store.restorePrompts(item.board);
  const restored = store.promptMail.get(item.id);
  assert.equal(restored.status, "starting");
  outcome("unknown");
  assert.equal(restored.status, "unknown");
  assert.equal(restored.text, "only for s");
  const { letterWords } = await import("./letters.js");
  assert.equal(letterWords(restored), "Can’t tell if it arrived");
  assert.doesNotMatch(letterWords(restored), /not sent/i);
  assert.equal(target.draft, "");
  assert.equal(mail.filter(m => m.kind === "deposit").length, 1);
  assert.equal(base.sent.filter(m => m.op === "prompt").length, 0);
});

for (const reason of ["the agent ended", "board policy changed", "a newer message took its place"]) {
  test("a late refusal keeps the queued words in their bubble, the newer draft alone, when " + reason, t => {
    const { store, item, target, queued, outcome, said } = deliveryBox(t);
    queued();
    store.setDraft("more");
    outcome("submitted");
    assert.equal(store.promptMail.get(item.id), item);
    store.receipts(item.nextCheck);
    outcome("rejected", reason);
    assert.equal(target.draft, "more");
    assert.deepEqual([target.returned, target.failed.map(m => [m.text, m.why])], [undefined, [["only for s", reason]]]);
    assert.ok(!said.some(words => /not sent/i.test(words)), "its bubble is on screen and says it");
    assert.equal(store.promptMail.get(item.id), undefined);
  });
}
for (const end of ["ticket gone", "agent replaced", "take back"]) {
  test("Sent keeps the original letter for copy or discard after " + end, t => {
    const { store, item, target, queued, outcome } = deliveryBox(t);
    if (end === "ticket gone") queued();
    store.onReply(boardOf(end === "ticket gone" ? [] : [card("x", working("replacement"))]));
    if (end === "ticket gone") outcome("rejected", "gone");
    else if (end === "take back") store.onPromptMail({ kind: "withdrawn", removed: true }, item);
    else store.onPromptReply(item, { result: "rejected", message: "gone" });
    assert.equal(target.draft, "");
    assert.ok(!store.entry?.draft);
    assert.equal(store.letterOf(store.board.current), undefined);
    assert.equal(store.promptMail.get(item.id).status, "returned");
    const [saved] = store.promptMail.stored(item.board);
    assert.deepEqual([saved.text, saved.session, saved.grant], ["only for s", "s", "g"]);
    store.retractPrompt(item.id);
    assert.deepEqual(store.promptMail.stored(item.board), []);
  });
}

test("a letter needs submitted and its own row or one last check after the late window", t => {
  const { store, item, queued, outcome } = deliveryBox(t);
  queued();
  outcome("submitted");
  store.receipts(item.submittedAt + 299999);
  outcome("submitted");
  assert.equal(store.promptMail.get(item.id), item);
  store.receipts(item.nextCheck);
  outcome("submitted");
  assert.equal(store.promptMail.get(item.id), undefined);
});

test("a matching transcript row from before the send cannot settle it", t => {
  const { store, item, queued, outcome, target } = deliveryBox(t);
  Object.assign(item, { from: 10, conversation: "original" });
  target.chat = { conversation: "original", rows: [{ at: 8, kind: "prompt", text: item.text }] };
  queued();
  outcome("submitted");
  assert.equal(store.promptMail.get(item.id), item);
  target.chat.rows.push({ at: 10, kind: "prompt", text: item.text });
  store.receipts(item.nextCheck);
  outcome("submitted");
  assert.equal(store.promptMail.get(item.id), undefined);
});

test("a live operation retains attachments through queued, reconnect and a late refusal", t => {
  const { store, base, last, target, lost } = phoneWrites(t);
  base.features.push("delivery_outcome_v1");
  const image = { n: 1, bytes: new Uint8Array([1]), thumb: { close: () => assert.fail("still needed") } };
  target.pictures.push(image);
  target.draft = "[Image #1]";
  store.sendPrompt(target, target.draft, ["id"], false);
  const sent = last("prompt");
  sent.reply({ result: "delivery", status: "queued" });
  lost();
  base.incarnation = "another";
  store.onReady(store.active);
  const ask = last("status");
  assert.deepEqual(ask.body, { op: "status", operation: sent.operation });
  ask.reply({ result: "delivery", status: "submitted" });
  store.receipts(target.receipt.nextCheck);
  last("status").reply({ result: "delivery", status: "rejected", reason: "ended" });
  assert.deepEqual([target.draft, target.pictures], ["", []]);
  assert.deepEqual(target.failed.map(m => [m.text, m.pictures, m.why]), [["[Image #1]", [image], "ended"]]);
});

test("a refused take-back leaves the original queued operation and pictures recoverable", t => {
  const { store, base, last, target } = phoneWrites(t);
  base.features.push("delivery_outcome_v1");
  const image = { n: 1, bytes: new Uint8Array([1]) };
  target.pictures.push(image);
  target.draft = "[Image #1]";
  store.sendPrompt(target, target.draft, ["id"], false);
  const sent = last("prompt");
  sent.reply({ result: "delivery", status: "queued" });
  store.queueAction("take_back");
  last("take_back").reply({ result: "rejected", message: "queue changed" });
  store.receipts();
  const original = last("status");
  assert.equal(original.body.operation, sent.operation);
  original.reply({ result: "delivery", status: "rejected", reason: "replaced" });
  assert.deepEqual(target.failed.map(m => [m.text, m.pictures]), [["[Image #1]", [image]]]);
});

test("a late outcome cannot restore cleared words even after re-pairing the same board", t => {
  const { store, base, item, queued, last } = deliveryBox(t);
  queued();
  const reply = last("status");
  store.clearPrompts(item.board);
  base.entry.pin.grant = "other";
  store.sync();
  reply.reply({ result: "delivery", status: "rejected", reason: "ended" });
  store.onPromptReply(item, { result: "rejected" });
  assert.equal(store.entry.draft, "");
  assert.deepEqual(store.promptMail.items, []);
});

test("a held upload and a wake sheet cannot follow a replacement session", async t => {
  const { store, base, target } = phoneWrites(t);
  const upload = Promise.withResolvers();
  t.mock.method(store, "sendPictures", () => upload.promise);
  target.pictures = [{ n: 1 }];
  target.draft = "[Image #1]";
  const done = store.sendPicturedPrompt(target, target.pictures, false);
  const sleeping = s => ({ ...working(s), state: "sleeping" });
  store.onReply(boardOf([card("x", sleeping("next"))]));
  upload.resolve(new Map([[1, "pic"]]));
  await done;
  assert.equal(target.draft, "[Image #1]");
  store.reviewDraft();
  store.openStart("x");
  assert.equal(store.startAsk.entry, store.entry);
  store.setStartText("wake just this one");
  store.onReply(boardOf([card("x", sleeping("last"))]));
  store.confirmStart();
  assert.equal(store.startAsk.text, "wake just this one");
  assert.ok(!base.sent.some(r => ["prompt", "start", "resume"].includes(r.op)));
});

test("a refused wake's words never enter the next agent's box, and are not lost with the seat", t => {
  const { store, target, last } = phoneWrites(t, { ...working("s"), state: "sleeping" });
  target.draft = "[Image #1]";
  // As a bitmap: closed, it has no size and cannot be drawn again.
  const thumb = { width: 60, close() { this.width = 0; } };
  target.pictures.push({ n: 1, thumb });
  store.sendPrompt(target, target.draft, ["id"], true);
  const wake = last("start");
  store.onReply(boardOf([card("x", working("next"))]));
  wake.reply({ result: "rejected", message: "agent replaced" });
  assert.equal(target.draft, "");
  const [message] = store.entry.failed;
  assert.deepEqual([message.text, message.session, message.why, message.pictures.length], ["[Image #1]", "s", "agent replaced", 1]);
  assert.equal(message.pictures[0].thumb.width, 60, "the picture is still whole");
  assert.equal(store.nextFor(store.entry, message), "edit");
  assert.equal(store.entry.draft, "");
  assert.equal(store.entry.pictures.length, 0);
});

test("a silent status request leaves the message unconfirmed and reconnect only checks delivery", async t => {
  const { store, base, queued, item, outcome } = deliveryBox(t);
  queued();
  base.pending.clear();
  base.online = false;
  store.onLost();
  const { letterWords } = await import("./letters.js");
  assert.equal(letterWords(item), "Can’t tell if it arrived");
  base.online = true;
  store.onReady(store.active);
  outcome("queued");
  assert.match(letterWords(item), /Queued/);
  assert.equal(store.promptMail.get(item.id), item);
});

test("mail for two helpers on one ticket stays separate from its main agent across reload", async () => {
  const { PromptMail } = await import("./letters.js");
  const mail = new PromptMail();
  for (const session of ["a", "b", "c"])
    mail.add("board", { ticket: "t", session, helper: session === "a" ? undefined : "reviewer",
      text: "for " + session }, { id: session });
  const restored = new PromptMail();
  restored.restore("board", mail.stored("board"));
  for (const session of ["a", "b", "c"]) assert.equal(restored.of("board", "t", session).text, "for " + session);
  assert.equal(restored.of("board", "t", "replacement"), undefined);
});

// ---- T-2108: helper_agents_v1 read-only helpers, offline allowlist, cluster & UI states ----

test("animOf distinguishes crashed agents (failed X-eyes) from person-closed ended agents (normal face)", () => {
  assert.equal(animOf({ state: "failed" }), "failed");
  assert.equal(animOf({ state: "exited", exit: { reason: "crashed" } }), "failed");
  assert.equal(animOf({ state: "exited", exit: { reason: "killed" } }), "ended");
  assert.equal(animOf({ state: "exited", exit: { reason: "closed" } }), "ended");
  assert.equal(animOf({ state: "exited" }), "ended");
  assert.equal(animOf({ state: "gone" }), "ended");
  assert.equal(animOf({ state: "working" }), "thinking");
  assert.equal(animOf({ state: "working", doing: "Bash" }), "working");
  assert.equal(animOf({ state: "sleeping" }), "sleeping");
});

test("Connection negotiates helper_agents_v1 on snapshot and scopes ticket_detail only when supported", (t) => {
  mockSockets(t);
  const packets = [];
  const makeConn = (features) => {
    const conn = new Connection({
      Browser: FrameBrowser,
      identity: { seed: "s" },
      save() {},
      onState() {},
      onReady() {},
      onReply() {},
      onLost() {},
    });
    conn.online = true;
    conn.features = features;
    conn.incarnation = "i1";
    conn.next = 1;
    conn.crypto = { packet: (b) => b };
    conn.socket = {
      readyState: WebSocket.OPEN,
      send(p) {
        packets.push(JSON.parse(p).request);
      },
      close() {},
    };
    return conn;
  };

  // Legacy connection without helper_agents_v1: omits helper_agents_v1 and strips session from ticket_detail.
  const legacy = makeConn(["dialog", "permission"]);
  legacy.request({ op: "snapshot" });
  assert.equal(packets.at(-1).helper_agents_v1, undefined);
  legacy.request({ op: "ticket_detail", ticket: "t1", session: "helper-1" });
  assert.equal(packets.at(-1).session, undefined);

  // Negotiated connection with helper_agents_v1: sends helper_agents_v1:true and scoped session.
  packets.length = 0;
  const modern = makeConn(["dialog", "permission", "helper_agents_v1"]);
  modern.request({ op: "snapshot" });
  assert.equal(packets.at(-1).helper_agents_v1, true);
  assert.equal(packets.at(-1).helper_answers_v1, undefined);
  const answers = makeConn([...modern.features, "answer_shown_v1", "helper_answers_v1"]);
  answers.request({ op: "snapshot" });
  assert.equal(packets.at(-1).helper_answers_v1, true);
  answers.request({ op: "permission", ticket: "t1", session: "helper-1", request: "9", shown: "card" });
  assert.equal(packets.at(-1).shown, "card");
  modern.request({ op: "ticket_detail", ticket: "t1", session: "helper-1" });
  assert.equal(packets.at(-1).session, "helper-1");
  modern.request({ op: "ticket_detail", ticket: "t1" });
  assert.equal(packets.at(-1).session, undefined);
});

test("BoardState.snapshot enforces the offline helper allowlist and supports helper-only cards", () => {
  const now = Date.now();
  const helper = {
    name: "reviewer",
    tier: "Astra",
    crown_started: true,
    session: "h-1",
    provider: "claude",
    state: "needs attention",
    since: now - 1000,
    exit: { reason: "crashed", at: now - 500 },
    promptable: false,
    doing: "Reading diff",
    said: "Found an issue",
    live: "streaming tokens",
    blocked: "read-only",
    queued: "secret queued words",
    queue: { entry: 7 },
    waiting: [{ from: "T-1" }],
    detail_omitted: true,
    detail_stamp: "abc123",
    dialog: { request: "r1", kind: "plan", markdown: "# Big plan" },
    permission: { request: "p1", tool: "Bash", input: { command: "ls" } },
    hands: [{ id: "hand-1", reason: "Check", ms: 1 }],
  };
  const board = new BoardState();
  board.update({
    title: "Repo",
    columns: ["TODO", "IN PROGRESS"],
    tickets: [
      {
        id: "helper-only",
        key: "T-10",
        title: "Helper review card",
        column: "IN PROGRESS",
        agent: null,
        helpers: [helper],
        helpers_omitted: 1,
      },
    ],
  });

  // Helper-only card participates in phaseOf, sections().needs, visible(attention), and search by helper name/tier/provider.
  const liveCard = board.tickets[0];
  assert.equal(board.phaseOf(liveCard), "needs");
  board.mode = "agents";
  assert.equal(board.sections().needs.length, 1);
  board.filter = "attention";
  assert.equal(board.visible().length, 1);
  board.filter = "all";
  board.mode = "find";
  board.search = "reviewer";
  assert.equal(board.found().length, 1);
  board.search = "astra";
  assert.equal(board.found().length, 1);

  // Offline snapshot keeps ONLY the allowlisted helper metadata fields.
  const snap = board.snapshot();
  const kept = snap.tickets[0].helpers[0];
  assert.deepEqual(Object.keys(kept).sort(), [
    "crown_started",
    "exit",
    "name",
    "promptable",
    "provider",
    "session",
    "since",
    "state",
    "tier",
  ]);
  assert.equal(kept.promptable, false);
  assert.equal(snap.tickets[0].helpers_omitted, 1);
  for (const forbidden of [
    "doing",
    "said",
    "live",
    "blocked",
    "queued",
    "queue",
    "waiting",
    "detail_omitted",
    "detail_stamp",
    "dialog",
    "permission",
    "hands",
  ]) {
    assert.equal(kept[forbidden], undefined, `${forbidden} must not persist in offline snapshot`);
  }
});

test("withTicketDetail merges scoped helper detail only when session, state and since match", () => {
  const baseCard = {
    id: "t1",
    key: "T-1",
    title: "Multi",
    column: "IN PROGRESS",
    detail_omitted: true,
    detail_stamp: "stamp-card",
    agent: { session: "main-1", provider: "claude", state: "working", since: 100, dialog_omitted: true },
    helpers: [
      { name: "reviewer", tier: "Astra", session: "h-1", provider: "claude", state: "needs attention", since: 200, queue: { entry: 1 }, detail_omitted: true, detail_stamp: "h1-stamp", dialog_omitted: true },
      { name: "reviewer", tier: "Fable", session: "h-2", provider: "codex", state: "working", since: 300 },
    ],
  };

  // Scoped detail for h-1 leaves main-1 and h-2 untouched while hydrating h-1's dialog and queued words.
  const h1Detail = {
    id: "t1",
    column: "IN PROGRESS",
    detail_stamp: "stamp-card",
    agent: null,
    helpers: [
      {
        name: "reviewer",
        tier: "Astra",
        session: "h-1",
        provider: "claude",
        state: "needs attention",
        since: 200,
        queue: { entry: 1 },
        detail_stamp: "h1-stamp",
        queued: "helper words",
        dialog: { request: "plan-h1", kind: "plan", markdown: "# Full helper plan" },
        hands: [{ id: "hh", reason: "Question", ms: 1 }],
      },
    ],
  };
  const merged = withTicketDetail(baseCard, h1Detail);
  assert.equal(merged.agent.session, "main-1", "primary agent preserved on scoped helper merge");
  assert.equal(merged.detail_omitted, true, "primary omission stays pending until primary detail loads");
  assert.equal(merged.helpers.length, 2, "sibling helper preserved");
  assert.equal(merged.helpers[0].dialog.request, "plan-h1");
  assert.equal(merged.helpers[0].detail_omitted, false);
  assert.equal(merged.helpers[0].queued, "helper words");
  assert.equal(merged.helpers[1].session, "h-2");

  // Stale state or since on scoped helper detail does not overwrite the live helper row.
  const staleDetail = {
    ...h1Detail,
    helpers: [{ ...h1Detail.helpers[0], since: 199 }],
  };
  const unmerged = withTicketDetail(baseCard, staleDetail);
  assert.equal(unmerged.helpers[0].dialog, undefined);
  assert.equal(unmerged.helpers[0].detail_omitted, true);
});

test("multi-computer cluster merges, strips, routes and persists helper seats including helper-only tickets", () => {
  const hA = { name: "reviewer", tier: "Astra", crown_started: true, session: "helper-a", provider: "claude", state: "working", since: 50, doing: "Checking" };
  const hostA = {
    key: "A",
    device: HEX("a"),
    name: "Desk",
    live: true,
    at: 100,
    reply: {
      title: "Repo",
      columns: ["TODO"],
      host_device: HEX("a"),
      tickets: [
        card("u-helper-only", null, { holder_device: HEX("a"), holder_since_ms: 40, helpers: [hA], helpers_omitted: 1 }),
        card("u-other", working("stale-main"), { holder_device: HEX("b"), holder_since_ms: 80, helpers: [{ ...hA, session: "stale-h" }], helpers_omitted: 2 }),
      ],
    },
  };
  // ownSeats strips helpers and helpers_omitted on cards held by another computer!
  const cleanedA = ownSeats(hostA.reply, HEX("a"));
  assert.equal(cleanedA.tickets[0].helpers.length, 1);
  assert.equal(cleanedA.tickets[1].helpers, undefined);
  assert.equal(cleanedA.tickets[1].helpers_omitted, undefined);

  // claimOrder ties before and after BoardState.snapshot() for identical helper claims!
  const liveClaim = { ticket: cleanedA.tickets[0], live: false, at: 100 };
  const bs = new BoardState();
  bs.update({ title: "Repo", columns: ["TODO"], tickets: [cleanedA.tickets[0]] });
  const snappedClaim = { ticket: bs.snapshot().tickets[0], live: false, at: 100 };
  assert.equal(claimOrder10(liveClaim, snappedClaim), 0, "claimOrder ties before and after snapshot() on helper seats");

  // Cluster tracks helper sessions in seen/shows/seatedElsewhere/sessionOn and counts working helpers in chips & pickStartHost.
  const c = new Cluster(() => ({ stop() {}, online: true }));
  c.open([{ key: "A", pin: { board: "A" }, device: HEX("a"), name: "Desk" }, { key: "B", pin: { board: "B" }, device: HEX("b"), name: "Laptop" }], { stop() {}, online: true });
  c.took("A", cleanedA, 100);
  c.took("B", { title: "Repo", columns: ["TODO"], host_device: HEX("b"), tickets: [card("u-helper-only", null, { holder_device: HEX("a"), holder_since_ms: 40 }), card("u-other", null)] }, 100);
  assert.equal(c.shows("A", "u-helper-only", "helper-a"), true);
  assert.equal(c.shows("B", "u-helper-only", "helper-a"), false);
  assert.equal(c.seatedElsewhere("u-helper-only", "B", "helper-a"), true);
  assert.equal(c.sessionOn("u-helper-only", "A", "helper-a"), true);
  assert.equal(c.sessionOn("u-helper-only", "B", "helper-a"), false);
  const m = c.merged();
  assert.equal(m.owners.get("u-helper-only"), "A", "helper-only ticket owned by host A");
  assert.equal(c.chips().find((ch) => ch.name === "Desk").state, "Running", "working helper reflected in host chip");
  assert.equal(c.startHost(), "B", "pickStartHost picks idle Laptop over Desk running a helper");
});

test("helper selection, Sessions isolation, sleep/wake survival, vanished helper gone state, and onRerouted helper letter safety", t => {
  globalThis.history = { replaceState() {}, back() {} };
  t.after(() => { delete globalThis.history; });
  const { store, base } = phoneWrites(t);
  base.features.push("helper_agents_v1");

  // Primary draft target never leaks into a helper's Sessions entry or triggers review.
  const primaryCard = card("x", working("main-1"), {
    helpers: [
      { name: "reviewer", tier: "Astra", crown_started: true, session: "h-astra", provider: "claude", state: "working", since: 10 },
      { name: "reviewer", tier: "Fable", crown_started: false, session: "h-fable", provider: "codex", state: "idle", since: 20 },
      { name: "verifier", tier: "Opus", crown_started: false, session: "h-ended", provider: "claude", state: "exited", since: 5, exit: { reason: "killed" } },
    ],
  });
  store.onReply(boardOf([primaryCard]));
  store.select("x");
  store.setDraft("for main agent");
  assert.equal(store.viewingHelper(), false);
  assert.equal(store.visibleTicket(), "x");

  // Switcher orders main first, then seated helpers, then ended helpers.
  assert.deepEqual(
    store.switcherAgents().map((i) => [i.main ? "main" : "helper", i.session, i.main ? "" : (i.agent.tier || ""), i.agent.state === "exited" || !!i.agent.gone]),
    [
      ["main", "main-1", "", false],
      ["helper", "h-astra", "Astra", false],
      ["helper", "h-fable", "Fable", false],
      ["helper", "h-ended", "Opus", true],
    ],
  );

  // Switch to helper h-astra: draft is empty (no primary leak), visibleTicket() is null until Slice 7.
  store.selectAgent("x", "h-astra");
  assert.equal(store.viewingHelper(), true);
  assert.equal(store.activeAgent().session, "h-astra");
  assert.equal(store.entry.draft, "");
  assert.equal(store.entry.review, false);
  assert.equal(store.visibleTicket(), null, "foreground stays null while watching a helper until helper_alerts_v1");

  // Selection survives helper sleeping -> waking -> board refresh.
  const sleepingCard = {
    ...primaryCard,
    helpers: primaryCard.helpers.map((h) => (h.session === "h-astra" ? { ...h, state: "sleeping" } : h)),
  };
  store.onReply(boardOf([sleepingCard]));
  assert.equal(store.activeAgent().session, "h-astra");
  assert.equal(store.activeAgent().state, "sleeping");
  store.onReply(boardOf([primaryCard]));
  assert.equal(store.activeAgent().session, "h-astra");
  assert.equal(store.activeAgent().state, "working");

  // If the viewed helper vanishes from Ticket.helpers while viewing it, it stays selectable as gone until leaving.
  const vanishedCard = {
    ...primaryCard,
    helpers: primaryCard.helpers.filter((h) => h.session !== "h-astra"),
  };
  store.onReply(boardOf([vanishedCard]));
  assert.equal(!!store.viewingGoneHelper(), true);
  assert.equal(store.activeAgent().session, "h-astra");
  assert.equal(store.activeAgent().state, "gone");
  assert.equal(store.switcherAgents().some((i) => i.session === "h-astra" && i.agent.gone), true);
  store.back();
  store.select("x");
  assert.equal(store.viewingHelper(), false);
  assert.equal(store.switcherAgents().some((i) => i.session === "h-astra"), false, "gone pill cleared after leaving");

  // Helper-only ticket opens directly on its first standing helper.
  const helperOnly = card("h-only", null, {
    helpers: [{ name: "auditor", tier: "Sonnet", session: "h-solo", provider: "claude", state: "working", since: 30 }],
  });
  store.onReply(boardOf([primaryCard, helperOnly]));
  store.select("h-only");
  assert.equal(store.viewingHelper(), true);
  assert.equal(store.activeAgent().session, "h-solo");

  // onRerouted returns a helper letter to the helper's own draft/kept words if target host lacks helper_writes_v1.
  const boardId = store.active.pin.board;
  const hEntry = store.sessions.get(boardId, helperOnly, "h-solo", { helper: true });
  hEntry.draft = "newer helper draft";
  const letter = store.promptMail.add(boardId, {
    ticket: "h-only",
    session: "h-solo",
    helper: "auditor",
    text: "held helper letter",
  }, { id: "mail-h1", host: boardId });
  store.cluster.open([{ key: boardId, pin: { board: boardId }, device: HEX("a"), name: "Desk" }, { key: "board-b", pin: { board: "board-b" }, device: HEX("b"), name: "Laptop" }], base);
  store.cluster.took("board-b", boardOf([helperOnly]), 100);
  (store.rerouting ||= new Map()).set("mail-h1", { kind: "prompt", item: letter, to: "board-b" });
  store.onRerouted({ id: "mail-h1", removed: true });
  assert.equal(hEntry.draft, "newer helper draft");
  assert.deepEqual(hEntry.failed.map((m) => m.text), ["held helper letter"]);
});

test("person-closed exits read Ended in stoppedWhen while crashes keep Crashed", () => {
  const now = 1_700_000_000_000;
  const board = { clockOffset: 0 };
  const origNow = Date.now;
  Date.now = () => now;
  try {
    assert.equal(exitWords({ state: "exited", exit: { reason: "killed", at: now } }), "Ended");
    assert.equal(stoppedWhen(board, { state: "exited", exit: { reason: "killed", at: now } }), "Ended just now");
    assert.equal(stoppedWhen(board, { state: "exited", exit: { reason: "killed", at: now - 5 * 60_000 } }), "Ended 5m ago");
    assert.equal(stoppedWhen(board, { state: "exited", exit: { reason: "user_quit", at: now } }), "Ended just now");
    assert.equal(stoppedWhen(board, { state: "exited", exit: { at: now } }), "Ended just now");
    assert.equal(stoppedWhen(board, { state: "exited", exit: { reason: "crashed", at: now } }), "Crashed just now");
    assert.equal(stoppedWhen(board, { state: "exited", exit: { reason: "crashed", at: now - 10 * 60_000 } }), "Crashed 10m ago");
    assert.equal(stoppedWhen(board, { state: "exited", exit: { reason: "logged_out", at: now } }), "Logged out just now");
  } finally {
    Date.now = origNow;
  }
});

test("phone setMode routes sent into find, clears Find's filter, keeps sayOfSent audible on Find, and clears pendingMode on unpair (T-2120)", async (t) => {
  const prevMatchMedia = globalThis.matchMedia;
  const prevDocument = globalThis.document;
  t.after(() => {
    globalThis.matchMedia = prevMatchMedia;
    globalThis.document = prevDocument;
  });
  let isPhone = true;
  globalThis.document = { hidden: false, documentElement: { dataset: {} }, getElementById: () => ({ replaceChildren() {} }) };
  globalThis.matchMedia = (q) => ({ matches: q === "(max-width: 700px)" ? isPhone : false });

  const store = new Store(null);
  t.after(() => clearTimeout(store.calmTimer));
  for (const method of ["emit", "loadTicketDetail"]) t.mock.method(store, method, () => {});
  const toasts = [];
  t.mock.method(store, "say", (text) => toasts.push(text));
  store.board = new BoardState();
  store.board.update({ title: "mesimon", columns: ["TODO"], tickets: [] });

  // Phone: Find holds a search string; opening Sent maps to Find, clears the filter, and marks scrollToSent (with optional receipt id).
  store.setMode("find");
  store.setSearch("stale-filter");
  assert.equal(store.board.mode, "find");
  assert.equal(store.board.search, "stale-filter");
  store.setMode("sent", "sent-7");
  assert.equal(store.board.mode, "find");
  assert.equal(store.board.search, "");
  assert.equal(store.scrollToSent, "sent-7");

  // Phone: Sent sits below Recent on Find, so sayOfSent still announces there as on Inbox/Board.
  store.sayOfSent("Landed while on Find");
  assert.deepEqual(toasts, ["Landed while on Find"]);
  store.setMode("agents");
  store.sayOfSent("Landed while on Inbox");
  assert.deepEqual(toasts, ["Landed while on Find", "Landed while on Inbox"]);

  // A tab tapped while the board snapshot is still loading applies once the board arrives, and clears on unpair.
  store.board = undefined;
  store.setMode("board");
  assert.equal(store.pendingMode, "board");
  store.board = store.makeBoard();
  assert.equal(store.board.mode, "board");
  assert.equal(store.pendingMode, undefined);

  store.board = undefined;
  store.setMode("sent", "sent-9");
  assert.equal(store.pendingMode, "find");
  assert.equal(store.scrollToSent, "sent-9");
  await store.onState("unpaired", "Unpaired");
  assert.equal(store.pendingMode, undefined);
  assert.equal(store.scrollToSent, false);

  // Wide screens keep standalone sent mode unchanged and silence sayOfSent on it.
  isPhone = false;
  store.board = store.makeBoard();
  store.setMode("sent");
  assert.equal(store.board.mode, "sent");
  assert.equal(store.scrollToSent, false);
  store.sayOfSent("Quiet on wide Sent");
  assert.deepEqual(toasts, ["Landed while on Find", "Landed while on Inbox"]);
});

// ---- T-2109: helper_writes_v1, words, queue, mail and wake for a helper ----

const REVIEWER = { name: "reviewer", tier: "Astra", session: "h-astra", provider: "claude", state: "working", since: 10, promptable: true };
// A ticket whose main agent and two helpers all hold words, with one helper
// on screen. `box.primary()` is what no helper write may touch.
function helperBox(t, over = {}, { features = ["helper_writes_v1"], entry: kept = {} } = {}) {
  const box = phoneWrites(t);
  const { store, base, entry } = box;
  Object.assign(entry, { collects: true, ...kept });
  base.features.push("helper_agents_v1", "delivery_outcome_v1", ...features);
  store.rememberOutcomes(entry.pin.board, base);
  const helper = { ...REVIEWER, ...over };
  const sibling = { ...REVIEWER, tier: "Fable", session: "h-fable" };
  const at = (h = helper) => {
    store.onReply(boardOf([card("x", working("s"), { queue: { entry: 1 }, queued: "main's words", helpers: h ? [h, sibling] : [sibling] })]));
    store.sync();
  };
  at();
  box.target.draft = "main's draft";
  box.target.pictures = [{ n: 9 }];
  store.selectAgent("x", helper.session);
  const primary = () => ({ draft: box.target.draft, pictures: box.target.pictures.length, returned: box.target.returned,
    receipt: box.target.receipt, delivery: box.target.delivery, start: store.starts.get(entry.pin.board, "x"),
    letter: store.promptMail.of(entry.pin.board, "x", "s") });
  const before = primary();
  t.after(() => assert.deepEqual(primary(), before, "the main agent's words, pictures and receipts are untouched"));
  const writes = () => base.sent.filter((r) => ["prompt", "resume", "start", "send_now", "take_back", "tell_agent"].includes(r.op));
  const type = (text) => { store.entry.sendUntil = undefined; store.setDraft(text); store.submitPrompt(); };
  return { ...box, helper, sibling, at, writes, type, hEntry: store.entry };
}
const asleepReviewer = { state: "sleeping", promptable: false };

test("words for a helper go to its session alone, with no tier, and fail in its own conversation", t => {
  const { store, writes, type, last, hEntry, at } = helperBox(t);
  hEntry.tier = "fable";
  type("look at the header");
  assert.deepEqual(writes(), [{ op: "prompt", ticket: "x", session: "h-astra", text: "look at the header", queued: false }]);
  const sent = last("prompt");
  // The reply lands after another agent was chosen, and after this one slept.
  store.selectAgent("x", "h-fable");
  at({ ...REVIEWER, ...asleepReviewer });
  sent.reply({ result: "rejected", message: "reviewer · Astra ended" });
  assert.equal(hEntry.draft, "");
  assert.deepEqual(hEntry.failed.map((m) => [m.text, m.status, m.why]), [["look at the header", "rejected", "reviewer · Astra ended"]]);
  assert.deepEqual(store.entry.failed, []);
  assert.equal(store.entry.session, "h-fable");
  assert.equal(store.entry.draft, "");
});

test("a helper that waits on the person queues words, and a host without the word takes none", t => {
  const { store, writes, type } = helperBox(t, { state: "needs attention", dialog: { request: "d", kind: "plan", markdown: "p" } });
  type("one more thing");
  assert.equal(writes()[0].queued, true);
  store.base.features = store.base.features.filter((f) => f !== "helper_writes_v1");
  assert.equal(store.helperShut(), "prompt at your terminal");
  assert.equal(store.composerStarts(store.currentTicket), false);
  assert.equal(store.mailsPrompt(store.currentTicket), false);
});

for (const op of ["send_now", "take_back"]) test(`${op} on a helper names the entry it drew and its session`, t => {
  const { store, writes, at } = helperBox(t, { queue: { entry: 7 }, queued: "later" });
  store.queueAction(op);
  assert.deepEqual(writes(), [{ op, ticket: "x", session: "h-astra", entry: 7 }]);
  at({ ...REVIEWER, queue: {}, queued: "later" });
  store.entry.receipt = undefined;
  store.queueAction(op);
  assert.equal(writes().length, 1, "no entry named, nothing asked");
});

test("a sleeping helper wakes by resume on its own session, words optional, and never by start", t => {
  const { store, writes, type, last, at, hEntry } = helperBox(t, asleepReviewer);
  assert.equal(store.canComposeStart, true);
  type("carry on");
  assert.deepEqual(writes(), [{ op: "resume", ticket: "x", session: "h-astra", prompt: "carry on" }]);
  assert.equal(store.startOf(store.currentTicket), undefined, "the board's card shows no start of the main agent's");
  assert.equal(store.canComposeStart, false, "one wake at a time");
  last("resume").reply({ result: "delivery", status: "queued" });
  assert.equal(store.wakeWaits(store.currentTicket), true);
  store.receipts();
  const ask = last("status");
  assert.equal(ask.body.operation, store.seatStart(store.currentTicket).operation, "asked by operation, not by command");
  ask.reply({ result: "delivery", status: "starting" });
  at({ ...REVIEWER, state: "starting" });
  store.receipts();
  last("status").reply({ result: "delivery", status: "submitted" });
  assert.equal(store.seatStart(store.currentTicket).status, "started");
  assert.equal(hEntry.draft, "");
  // A second helper on the same ticket has a receipt of its own.
  at({ ...REVIEWER, ...asleepReviewer });
  hEntry.sendUntil = undefined;
  store.submitPrompt();
  assert.deepEqual(writes().at(-1), { op: "resume", ticket: "x", session: "h-astra" }, "a blank press is a plain wake");
  assert.equal(store.starts.get(store.active.pin.board, "x", "h-fable"), undefined);
});

test("a waiting wake survives a reconnect, then gives its words and pictures back with the reason", t => {
  const { store, base, last, hEntry } = helperBox(t, asleepReviewer);
  const image = { n: 1 };
  hEntry.pictures.push(image);
  hEntry.draft = "[Image #1] look";
  store.sendPrompt(hEntry, "[Image #1](mesimon-attachment:id) look", ["id"], true);
  last("resume").reply({ result: "delivery", status: "queued" });
  base.pending.clear();
  store.onLost();
  base.incarnation = "another";
  base.online = true;
  store.onReady(store.active);
  assert.equal(store.seatStart(store.currentTicket).status, "queued", "a new connection does not lose it");
  last("status").reply({ result: "delivery", status: "rejected", reason: "reviewer · Astra ended" });
  assert.deepEqual([hEntry.draft, hEntry.pictures], ["", []]);
  assert.deepEqual(hEntry.failed.map((m) => [m.text, m.pictures, m.why]), [["[Image #1] look", [image], "reviewer · Astra ended"]]);
  assert.equal(store.seatStart(store.currentTicket).message, "reviewer · Astra ended");
});

test("a wake whose outcome is lost keeps the words and never says they were not sent", async t => {
  const { store, last, type, hEntry } = helperBox(t, asleepReviewer);
  const { wakeWords } = await import("./starts.js");
  type("carry on");
  last("resume").reply({ result: "delivery", status: "unknown" });
  assert.equal(hEntry.draft, "");
  assert.deepEqual(hEntry.failed.map((m) => [m.text, m.status]), [["carry on", "unknown"]]);
  assert.equal(wakeWords(store.seatStart(store.currentTicket)), "Can’t tell if it arrived");
});

test("a waiting wake is taken back once: words, pictures, and no refusal behind it", t => {
  const { store, last, at, hEntry, writes } = helperBox(t, asleepReviewer);
  hEntry.pictures.push({ n: 1 });
  hEntry.draft = "[Image #1] look";
  store.sendPrompt(hEntry, "[Image #1](mesimon-attachment:id) look", ["id"], true);
  last("resume").reply({ result: "delivery", status: "queued" });
  at({ ...REVIEWER, ...asleepReviewer, queue: { entry: 8, waits: ["T-9"] }, queued: "[Image #1](mesimon-attachment:id) look" });
  assert.equal(store.queueReady("take_back"), true);
  assert.equal(store.queueReady("send_now"), false, "it goes in when it wakes");
  store.queueAction("take_back");
  assert.deepEqual(writes().at(-1), { op: "take_back", ticket: "x", session: "h-astra", entry: 8 });
  last("take_back").reply({ result: "taken_back", text: "[Image #1](mesimon-attachment:id) look" });
  assert.equal(hEntry.draft, "[Image #1] look");
  assert.equal(hEntry.pictures.length, 1);
  assert.equal(hEntry.returned, undefined);
  assert.equal(store.seatStart(store.currentTicket), undefined, "nothing left to say it was refused");
});

// A wake with a picture whose words the agent's pane took.
function submittedWake(t) {
  const box = helperBox(t, asleepReviewer);
  const { store, last, at, hEntry } = box;
  hEntry.chat = { conversation: "c1", rows: [], floor: null, end: 40 };
  let closed = 0;
  const image = { n: 1, thumb: { close: () => closed++ } };
  hEntry.pictures.push(image);
  hEntry.draft = "[Image #1] look";
  const text = "[Image #1](mesimon-attachment:id) look";
  store.sendPrompt(hEntry, text, ["id"], true);
  last("resume").reply({ result: "delivery", status: "submitted" });
  at();
  const checks = () => [...box.base.pending.values()].filter((p) => p.body.op === "status" && p.body.operation);
  const later = (n = 1) => { store.receipts(Date.now() + n * 10_001); return checks(); };
  return { ...box, image, text, checks, later, closed: () => closed, item: store.seatStart(store.currentTicket) };
}

test("a wake's words refused after they were submitted come back with their pictures", async t => {
  const { wakeWords } = await import("./starts.js");
  for (const next of ["", "[Image #2] another"]) {
    const { store, last, later, hEntry, image, closed, item, base } = submittedWake(t);
    assert.deepEqual([item.status, hEntry.draft, hEntry.pictures.length, closed()], ["started", "", 0, 0], "taken, and still held");
    if (next) {
      const b = { n: 2 };
      hEntry.pictures.push(b);
      store.setDraft(next);
    }
    assert.equal(later().length, 1, "asked after by its operation");
    assert.equal([...base.pending.values()].at(-1).body.operation, item.operation);
    last("status").reply({ result: "delivery", status: "submitted" });
    assert.equal(item.status, "started");
    later(2);
    last("status").reply({ result: "delivery", status: "rejected", reason: "" });
    assert.deepEqual(hEntry.failed.map((m) => [m.text, m.pictures]), [["[Image #1] look", [image]]]);
    assert.equal(hEntry.draft, next, "words begun since are untouched");
    assert.equal(closed(), 0, "the picture can go again");
    assert.equal(wakeWords(item), "Not sent: the agent refused the message");
    assert.equal(later(9).length, 0);
  }
});

test("a wake's words are let go once their row lands, or once the late checks run out", async t => {
  const landed = submittedWake(t);
  const row = (at) => ({ result: "transcript", conversation: "c1", from: 40, end: 90, rows: [{ kind: "prompt", at, text: landed.text }] });
  const asked = { body: { op: "transcript", ticket: "x", session: "h-astra", after: 40 }, context: landed.hEntry.key };
  landed.store.onReply(row(41), asked, 900);
  assert.equal(landed.closed(), 1);
  assert.equal(landed.later().length, 0, "nothing more is asked");
  assert.equal(landed.item.status, "started");
  const quiet = submittedWake(t);
  for (let n = 1; n <= 30; n++) {
    assert.equal(quiet.later(n * 2).length, 1, `check ${n}`);
    assert.equal(quiet.closed(), 0);
    quiet.last("status").reply({ result: "delivery", status: "submitted" });
  }
  assert.equal(quiet.closed(), 1);
  assert.equal(quiet.later(99).length, 0);
});

test("another's words taken back keep the box, and the wake they replaced comes back beside them", t => {
  const { store, last, at, hEntry } = helperBox(t, asleepReviewer);
  const image = { n: 1 };
  hEntry.pictures.push(image);
  hEntry.draft = "[Image #1] mine";
  store.sendPrompt(hEntry, "[Image #1](mesimon-attachment:id) mine", ["id"], true);
  last("resume").reply({ result: "delivery", status: "queued" });
  at({ ...REVIEWER, ...asleepReviewer, queue: { entry: 9 }, queued: "typed at the desk" });
  store.queueAction("take_back");
  last("take_back").reply({ result: "taken_back", text: "typed at the desk" });
  assert.equal(hEntry.draft, "typed at the desk");
  assert.deepEqual(hEntry.pictures, [], "nothing of the wake is mixed in");
  store.receipts(Date.now() + 10_001);
  last("status").reply({ result: "delivery", status: "rejected", reason: "replaced" });
  assert.equal(hEntry.draft, "typed at the desk");
  assert.deepEqual(hEntry.failed.map((m) => [m.text, m.pictures]), [["[Image #1] mine", [image]]]);
  assert.deepEqual(hEntry.pictures, []);
});

test("a lost wake whose helper is then gone is never called not sent", t => {
  const { store, last, type, at, hEntry } = helperBox(t, asleepReviewer);
  type("carry on");
  last("resume").reply({ result: "delivery", status: "unknown" });
  at(null);
  store.selectAgent("x", "h-astra");
  assert.equal(store.helperShut(), "gone");
  assert.equal(store.switcherAgents().some((i) => i.session === "h-astra" && i.agent.gone), true, "its words keep its name on the page");
  assert.deepEqual(hEntry.failed.map((m) => [m.text, m.status]), [["carry on", "unknown"]]);
});

test("a helper's words never leave for a computer without the word, whatever its card says", t => {
  const { store, base, writes, hEntry } = helperBox(t);
  base.features = base.features.filter((f) => f !== "helper_writes_v1");
  hEntry.draft = "hello";
  store.sendPrompt(hEntry, "hello", [], false);
  assert.deepEqual(writes(), []);
  assert.equal(hEntry.draft, "hello");
  assert.equal(hEntry.refused, "Not sent: prompt at your terminal.");
});

test("one letter waits for each agent, sealed to that session and shown under its name", t => {
  const { store, base, type, mail, sibling } = helperBox(t);
  base.online = store.live = false;
  type("for astra");
  store.selectAgent("x", sibling.session);
  type("for fable");
  const letters = mail.filter((m) => m.kind === "deposit").map((m) => m.envelope.body);
  assert.deepEqual(letters.map((b) => [b.kind, b.ticket, b.session, b.text]),
    [["prompt", "x", "h-astra", "for astra"], ["prompt", "x", "h-fable", "for fable"]]);
  assert.equal(store.letterOf(store.currentTicket).helper, "reviewer · Fable");
  type("a second one");
  assert.equal(mail.filter((m) => m.kind === "deposit").length, 2, "one per agent");
});

test("away, a sleeping or ended helper and one whose computer never said the word get no letter", t => {
  const { store, base, at } = helperBox(t, asleepReviewer);
  base.online = store.live = false;
  const mails = () => store.mailsPrompt(store.currentTicket);
  assert.equal(mails(), false);
  at({ ...REVIEWER, state: "exited" });
  base.online = store.live = false;
  assert.equal(mails(), false);
  at({ ...REVIEWER });
  base.online = store.live = false;
  assert.equal(mails(), true);
  store.active.helperHosts = {};
  assert.equal(mails(), false);
});

test("words for a helper that is replaced stay under its name and are never sent", t => {
  globalThis.history = { replaceState() {}, back() {} };
  t.after(() => { delete globalThis.history; });
  const { store, at, writes, hEntry } = helperBox(t);
  store.setDraft("half a thought");
  const next = { ...REVIEWER, session: "h-next" };
  at(next);
  assert.equal(store.helperShut(), "gone");
  store.submitPrompt();
  assert.deepEqual(writes(), []);
  store.back();
  store.select("x");
  store.selectAgent("x", "h-next");
  assert.equal(store.entry.draft, "", "the slot's next session starts empty");
  assert.ok(store.switcherAgents().some((i) => i.session === "h-astra" && i.agent.gone), "its name stays while its words do");
  store.selectAgent("x", "h-astra");
  assert.equal(store.entry, hEntry);
  assert.equal(store.entry.draft, "half a thought");
  store.setDraft("");
  store.selectAgent("x", "h-next");
  assert.ok(!store.switcherAgents().some((i) => i.session === "h-astra"));
});

test("a held Send reaches the helper it was written to after another agent was chosen", t => {
  const { store, base, writes, hEntry } = helperBox(t);
  store.live = false;
  store.gap = true;
  t.mock.getter(store, "steady", () => true);
  store.setDraft("held for astra");
  store.submitPrompt();
  assert.ok(hEntry.held);
  store.selectAgent("x", "s", true);
  store.live = base.online = true;
  store.sendHeld();
  assert.deepEqual(writes().map((r) => [r.session, r.text]), [["h-astra", "held for astra"]]);
});

test("a helper's letter moves only to the computer its own session runs on", t => {
  const { store, base, mail, type } = helperBox(t);
  base.online = store.live = false;
  type("follow me");
  const item = store.letterOf(store.currentTicket);
  store.onPromptMail({ kind: "deposited" }, item);
  const boardId = store.active.pin.board;
  const seen = [];
  t.mock.method(store.cluster, "list", () => [{ key: boardId, live: false }, { key: "b", live: true }, { key: "c", live: true }]);
  Object.defineProperty(store.cluster, "size", { get: () => 3, configurable: true });
  t.mock.method(store.cluster, "sessionOn", (ticket, key, session) => { seen.push([ticket, key, session]); return key === "c"; });
  t.mock.method(store, "routeOf", () => ({ key: "b" }));
  store.rerouteMail();
  assert.equal(store.rerouting.get(item.id).to, "c", "not the ticket's holder");
  assert.ok(seen.every(([, , session]) => session === "h-astra"));
  assert.equal(mail.at(-1).kind, "withdraw");
  // Withdrawn there, it goes live on that computer to the same session, and
  // is a receipt until its outcome; a host without the word gives it back.
  const sent = [];
  const conn = { online: true, incarnation: "c1", entry: { pin: { board: "c", grant: "gc" } }, features: ["helper_writes_v1", "delivery_outcome_v1"],
    request: (body, context, operation) => { sent.push({ body, operation }); return 1; } };
  t.mock.method(store.cluster, "host", (key) => key === "c" ? { key, conn, pin: conn.entry.pin, name: "Laptop" } : undefined);
  store.onRerouted({ id: item.id, removed: true });
  assert.deepEqual(sent.map((r) => r.body), [{ op: "prompt", ticket: "x", session: "h-astra", text: "follow me", queued: true }]);
  assert.deepEqual([item.host, item.status, item.operation], ["c", "awaiting_delivery", sent[0].operation]);
});

// ---- T-2111: Slice 7 helper_alerts_v1, Foreground.session, per-session awareness & deep links ----

test("Connection negotiates helper_alerts_v1 on snapshot and strips Foreground.session on older hosts", (t) => {
  mockSockets(t);
  const packets = [];
  const makeConn = (features) => {
    const conn = new Connection({
      Browser: FrameBrowser,
      identity: { seed: "s" },
      save() {},
      onState() {},
      onReady() {},
      onReply() {},
      onLost() {},
    });
    conn.online = true;
    conn.features = features;
    conn.incarnation = "i1";
    conn.next = 1;
    conn.crypto = { packet: (b) => b };
    conn.socket = {
      readyState: WebSocket.OPEN,
      send(p) {
        packets.push(JSON.parse(p).request);
      },
      close() {},
    };
    return conn;
  };

  const legacy = makeConn(["awareness", "helper_agents_v1"]);
  legacy.request({ op: "snapshot" });
  assert.equal(packets.at(-1).helper_alerts_v1, undefined);
  legacy.request({ op: "foreground", ticket: "t1", session: "h-1", visible: true });
  assert.deepEqual(packets.at(-1), { op: "foreground", ticket: "t1" });

  packets.length = 0;
  const modern = makeConn(["awareness", "web_push_v1", "helper_agents_v1", "helper_alerts_v1"]);
  modern.request({ op: "snapshot" });
  assert.equal(packets.at(-1).helper_alerts_v1, true);
  modern.request({ op: "foreground", ticket: "t1", session: "h-1", visible: true });
  assert.deepEqual(packets.at(-1), { op: "foreground", ticket: "t1", session: "h-1", visible: true });
});

test("awareness.js suppresses, tags, names, closes, and deep-links per session while watching another helper", async (t) => {
  const { shouldAlert, showAlert, showHandAlert, clearAlerts } = await import("./awareness.js");
  const notices = [];
  const origNotification = globalThis.Notification;
  const origWindow = globalThis.window;
  globalThis.window = { focus() {} };
  globalThis.Notification = class {
    static permission = "granted";
    constructor(title, options) {
      this.title = title;
      this.body = options?.body;
      this.tag = options?.tag;
      this.closed = false;
      notices.push(this);
    }
    close() {
      this.closed = true;
    }
  };
  t.after(() => {
    clearAlerts();
    globalThis.Notification = origNotification;
    globalThis.window = origWindow;
  });

  // Watching helper A ("h-astra") on ticket "t1":
  // 1. Helper A's own alert is suppressed.
  assert.equal(
    shouldAlert(
      {
        result: "awareness",
        ticket: "t1",
        session: "h-astra",
        helper: "reviewer · Astra",
        alert: true,
        awareness: { phase: "waiting_for_approval", headline: "T-1 · reviewer · Astra · Export CSV", deepLink: "#board=b1&ticket=t1&session=h-astra" },
      },
      "t1",
      "h-astra",
      true,
    ),
    false,
  );

  // 2. Helper B ("h-fable") and Main ("main-1") on the SAME ticket are NOT suppressed!
  const navCalls = [];
  showAlert(
    {
      result: "awareness",
      ticket: "t1",
      session: "h-fable",
      helper: "reviewer · Fable",
      alert: true,
      awareness: { phase: "waiting_for_approval", headline: "T-1 · Export CSV", deepLink: "#board=b1&ticket=t1&session=h-fable" },
    },
    "t1",
    (ticket, session) => navCalls.push([ticket, session]),
    "h-astra",
    true,
  );
  showAlert(
    {
      result: "awareness",
      ticket: "t1",
      session: "main-1",
      alert: true,
      awareness: { phase: "completed", headline: "T-1 · Export CSV", deepLink: "#board=b1&ticket=t1&session=main-1" },
    },
    "t1",
    (ticket, session) => navCalls.push([ticket, session]),
    "h-astra",
    true,
  );
  assert.equal(notices.length, 2, "helper B and main alerts both coexist without closing each other");
  assert.equal(notices[0].title, "Approval needed");
  assert.match(notices[0].body, /reviewer · Fable/);
  assert.equal(notices[0].tag, "#board=b1&ticket=t1&session=h-fable");
  assert.equal(notices[1].tag, "#board=b1&ticket=t1&session=main-1");
  assert.equal(notices[0].closed, false, "second session alert must not close first session alert");

  // 3. Closing alerts for main-1 closes ONLY main-1's notice and keeps h-fable's open!
  clearAlerts({ ticket: "t1", session: "main-1", primary: true });
  assert.equal(notices[1].closed, true);
  assert.equal(notices[0].closed, false);

  // 4. Tapping h-fable's alert navigates directly to (t1, h-fable) and closes it.
  notices[0].onclick();
  assert.deepEqual(navCalls, [["t1", "h-fable"]]);
  assert.equal(notices[0].closed, true);

  // 5. Hand alert for a sibling helper tags by session and navigates to that helper on click.
  showHandAlert(
    { ticket: "t1", session: "h-fable", sibling: true, words: "T-1 · reviewer · Fable · Export CSV · Approve?" },
    (ticket, session) => navCalls.push([ticket, session]),
  );
  assert.equal(notices.at(-1).tag, "hand:t1:h-fable");
  notices.at(-1).onclick();
  assert.deepEqual(navCalls.at(-1), ["t1", "h-fable"]);
});

test("Foreground.session, cold and live #board&ticket&session deep links, and per-session clearSettledNotifications", async (t) => {
  const multiTicket = {
    id: "01TICKET1",
    key: "T-1",
    title: "Multi-agent ticket",
    column: "IN PROGRESS",
    agent: { session: "main-1", provider: "claude", state: "working", promptable: true, since: 10 },
    helpers: [
      { name: "reviewer", tier: "Astra", crown_started: true, session: "h-astra", provider: "claude", state: "needs attention", promptable: false, since: 20 },
      { name: "reviewer", tier: "Fable", crown_started: false, session: "h-fable", provider: "codex", state: "needs attention", promptable: false, since: 30 },
    ],
  };
  const env = setupPushEnv(t, {
    features: ["awareness", "write_operations_v1", "web_push_v1", "helper_agents_v1", "helper_alerts_v1"],
    tickets: [multiTicket],
  });
  const store = new Store(env.PushBrowser);
  const link = new URLSearchParams("board=board-a&ticket=01TICKET1&session=h-fable");
  await store.boot(
    env.storage,
    {
      seed: "s",
      credential: "cred-1",
      boards: [{ pin: { board: "board-a", grant: "grant-board-a" }, title: "Alpha" }],
    },
    link,
  );
  await flushPushTasks(25);

  assert.equal(store.detailOpen, true);
  assert.equal(store.viewingHelper(), true);
  assert.equal(store.activeAgent()?.session, "h-fable", "cold boot deep-link opened exact helper session");
  assert.equal(store.visibleTicket(), "01TICKET1");
  assert.equal(store.visibleSession(), "h-fable");

  // Foreground frame sent to helper_alerts_v1 host carries both ticket and session!
  const fgFrames = env.macFrames.filter((f) => f.board === "board-a" && f.request.op === "foreground");
  assert.equal(fgFrames.at(-1)?.request.ticket, "01TICKET1");
  assert.equal(fgFrames.at(-1)?.request.session, "h-fable");

  // clearSettledNotifications while watching h-fable closes h-fable's push notification,
  // leaves h-astra's waiting push notification AND the open-board test notification untouched!
  const closed = [];
  env.setSwNotifications([
    { body: "Alpha · reviewer · Fable · Plan", data: { navigate: "https://example.test/#board=board-a&ticket=01TICKET1&session=h-fable" }, close() { closed.push("h-fable"); } },
    { body: "Alpha · reviewer · Astra · Permission", data: { navigate: "https://example.test/#board=board-a&ticket=01TICKET1&session=h-astra" }, close() { closed.push("h-astra"); } },
    { body: "Phone notifications are on", data: { navigate: "https://example.test/#board=board-a&test=op-99" }, close() { closed.push("test"); } },
  ]);
  store.clearSettledNotifications();
  await flushPushTasks();
  assert.deepEqual(closed, ["h-fable"], "watching h-fable closes only h-fable and preserves h-astra and test");

  // When h-astra settles (now working) while h-fable still needs attention, h-astra's single-session notification closes,
  // while a multi-agent digest ("and 1 more need you") stays until all agents on the card settle!
  store.back();
  await flushPushTasks();
  env.setSwNotifications([]);
  closed.length = 0;
  multiTicket.helpers[0] = { ...multiTicket.helpers[0], state: "working" };
  store.onReply({
    result: "board",
    title: "Alpha",
    columns: ["TODO", "IN PROGRESS"],
    tickets: [multiTicket],
  });
  await flushPushTasks();
  env.setSwNotifications([
    { body: "Alpha · reviewer · Astra · Permission", data: { navigate: "https://example.test/#board=board-a&ticket=01TICKET1&session=h-astra" }, close() { closed.push("astra-single"); } },
    { body: "Alpha · reviewer · Astra and 1 more need you", data: { navigate: "https://example.test/#board=board-a&ticket=01TICKET1&session=h-astra" }, close() { closed.push("digest"); } },
  ]);
  store.clearSettledNotifications();
  await flushPushTasks();
  assert.deepEqual(closed, ["astra-single"], "settled helper single notification closes while multi-agent digest waits for remaining helper");

  // Live deep-link navigation switches straight to h-astra!
  store.navigateTicket("board-a", "01TICKET1", { fromLink: true, wasDetail: false, session: "h-astra" });
  assert.equal(store.detailOpen, true);
  assert.equal(store.viewingHelper(), true);
  assert.equal(store.activeAgent()?.session, "h-astra");

  store.pushControl.stop();
  store.cluster.stop(store.base);
  store.base.stop();
  store.mailbox.stop();
  clearTimeout(store.calmTimer);
  await flushPushTasks(5);
});

test("Hide details redacts native fallback alerts and hands when push refresh is refused, sibling hands never clobber, and completion/main/digest close rules hold (T-2111 review)", async (t) => {
  const { clearAlerts } = await import("./awareness.js");
  const ticket = {
    id: "01TICKET1",
    key: "T-42",
    title: "Secret payroll export",
    column: "IN PROGRESS",
    agent: { session: "main-1", provider: "claude", state: "working", promptable: true, since: 10 },
    helpers: [
      { name: "reviewer", tier: "Astra", crown_started: true, session: "h-astra", provider: "claude", state: "working", promptable: false, since: 20 },
      { name: "reviewer", tier: "Fable", crown_started: false, session: "h-fable", provider: "codex", state: "working", promptable: false, since: 30 },
    ],
    person_hands: [],
  };
  const env = setupPushEnv(t, {
    features: ["awareness", "write_operations_v1", "web_push_v1", "helper_agents_v1", "helper_alerts_v1"],
    tickets: [ticket],
  });
  const notices = [];
  const origWindow = globalThis.window;
  globalThis.window = { focus() {} };
  globalThis.Notification = class {
    static permission = "granted";
    static async requestPermission() { return "granted"; }
    constructor(title, options) {
      this.title = title;
      this.body = options?.body;
      this.tag = options?.tag;
      this.closed = false;
      notices.push(this);
    }
    close() {
      this.closed = true;
    }
  };
  t.after(() => {
    clearAlerts();
    globalThis.window = origWindow;
  });
  const store = new Store(env.PushBrowser);
  await store.boot(env.storage, {
    seed: "s",
    credential: "cred-1",
    boards: [{ pin: { board: "board-a", grant: "grant-board-a" }, title: "Alpha" }],
  });
  await flushPushTasks(25);

  // 1. Enable push + Hide details, then simulate a relay refresh refusal (`denied`):
  // macPushAcknowledged drops to false while push.hideDetails stays true!
  await store.setNotifyPhone(true);
  await flushPushTasks(20);
  await store.setPushHideDetails(true);
  await flushPushTasks(20);
  assert.equal(store.push.hideDetails, true);
  assert.equal(store.macPushAcknowledged("board-a"), true);

  store.relayPushFailed("board-a", "denied");
  assert.equal(store.macPushAcknowledged("board-a"), false, "refused relay refresh drops acknowledgement");
  assert.equal(store.push.hideDetails, true, "Hide details preference remains enabled");

  // Page hidden: both helper awareness fallback (question + completed) and raised hand fallback must stay redacted!
  globalThis.document.hidden = true;
  store.onReply({
    result: "awareness",
    ticket: "01TICKET1",
    session: "h-fable",
    helper: "reviewer · Fable",
    alert: true,
    awareness: {
      phase: "waiting_for_input",
      headline: "T-42 · reviewer · Fable · Secret payroll export · Which account?",
      deepLink: "#board=board-a&ticket=01TICKET1&session=h-fable",
    },
  });
  store.onReply({
    result: "awareness",
    ticket: "01TICKET1",
    session: "h-astra",
    helper: "reviewer · Astra",
    alert: true,
    awareness: {
      phase: "completed",
      headline: "T-42 · reviewer · Astra · Secret payroll export",
      deepLink: "#board=board-a&ticket=01TICKET1&session=h-astra",
    },
  });
  store.onReply({
    result: "board",
    title: "Alpha",
    columns: ["TODO", "IN PROGRESS"],
    tickets: [
      {
        ...ticket,
        hand: { reason: "Approve secret schema?", more: 0 },
        person_hands: [
          { id: "hand-fable-1", session: "h-fable", asker: "codex", reason: "Approve secret schema?", waits: true },
        ],
      },
    ],
  });

  assert.equal(notices.length, 3);
  assert.deepEqual(
    notices.map((n) => [n.title, n.body]),
    [
      ["Mesimon", "Your board needs you"],
      ["Mesimon", "A turn finished"],
      ["Mesimon", "Your board needs you"],
    ],
    "Hide details redacts helper question, completed turn, and raised hand on native fallback",
  );
  for (const n of notices) {
    for (const secret of ["Alpha", "T-42", "Secret", "payroll", "reviewer", "Astra", "Fable", "Which account", "Approve secret"]) {
      assert.ok(!n.title.includes(secret) && !n.body.includes(secret), `leaked ${secret} in ${n.title} / ${n.body}`);
    }
  }
  // Tapping the redacted hand alert still navigates to exact helper session!
  globalThis.document.hidden = false;
  notices[2].onclick();
  assert.equal(store.detailOpen, true);
  assert.equal(store.viewingHelper(), true);
  assert.equal(store.activeAgent()?.session, "h-fable");

  // 2. Turn Hide details off and return to the phone list (`detail(false)`):
  // Sibling helpers A and B raising hands while on the list (or hidden) get distinct per-session tags,
  // neither clobbers the other, both name their helper, and tapping B opens B (not main)!
  store.push.hideDetails = false;
  store.detail(false);
  store.sync();
  clearAlerts();
  notices.length = 0;
  // Reset baseline to 0 open hands on list view
  store.onReply({
    result: "board",
    title: "Alpha",
    columns: ["TODO", "IN PROGRESS"],
    tickets: [{ ...ticket, person_hands: [] }],
  });
  // Now both helper A and helper B raise hands while no chat is visible (`detailOpen === false`)
  store.onReply({
    result: "board",
    title: "Alpha",
    columns: ["TODO", "IN PROGRESS"],
    tickets: [
      {
        ...ticket,
        hand: { reason: "Check index?", more: 1 },
        person_hands: [
          { id: "hand-a", session: "h-astra", asker: "claude", reason: "Check index?", waits: true },
          { id: "hand-b", session: "h-fable", asker: "codex", reason: "Check migration?", waits: true },
        ],
      },
    ],
  });
  assert.equal(notices.length, 2, "both sibling hands produce separate notifications");
  assert.equal(notices[0].tag, "hand:01TICKET1:h-astra");
  assert.equal(notices[1].tag, "hand:01TICKET1:h-fable");
  assert.equal(notices[0].closed, false, "helper B hand must not close helper A hand");
  assert.equal(notices[1].closed, false);
  assert.match(notices[0].body, /reviewer · Astra.*Check index\?/);
  assert.match(notices[1].body, /reviewer · Fable.*Check migration\?/);
  notices[1].onclick();
  assert.equal(store.detailOpen, true);
  assert.equal(store.viewingHelper(), true);
  assert.equal(store.activeAgent()?.session, "h-fable", "tapping helper B hand opens helper B, not main");

  // 3. P2 notification close rules:
  // (a) Helper B completion notice survives the immediate board refresh (where B is idle), and closes when B works again;
  // (b) Main notice settles and closes even while helper A still needs attention on the same card;
  // (c) Viewing helper A does NOT close an "Astra and 1 more need you" SW digest while helper B still needs attention.
  store.detail(false);
  store.sync();
  clearAlerts();
  notices.length = 0;
  // Main needs attention + Helper B finishes a turn while on list view
  store.onReply({
    result: "awareness",
    ticket: "01TICKET1",
    session: "main-1",
    alert: true,
    awareness: {
      phase: "waiting_for_approval",
      headline: "T-42 · Secret payroll export",
      deepLink: "#board=board-a&ticket=01TICKET1&session=main-1",
    },
  });
  store.onReply({
    result: "awareness",
    ticket: "01TICKET1",
    session: "h-fable",
    helper: "reviewer · Fable",
    alert: true,
    awareness: {
      phase: "completed",
      headline: "T-42 · Secret payroll export",
      deepLink: "#board=board-a&ticket=01TICKET1&session=h-fable",
    },
  });
  assert.equal(notices.length, 2);
  const mainAlert = notices[0];
  const fableDoneAlert = notices[1];

  // Refresh lands: main settled ("working"), helper A still "needs attention", helper B is "idle" (just completed!)
  store.onReply({
    result: "board",
    title: "Alpha",
    columns: ["TODO", "IN PROGRESS"],
    tickets: [
      {
        ...ticket,
        agent: { ...ticket.agent, state: "working" },
        helpers: [
          { ...ticket.helpers[0], state: "needs attention" },
          { ...ticket.helpers[1], state: "idle" },
        ],
        person_hands: [],
      },
    ],
  });
  assert.equal(mainAlert.closed, true, "settled main notice closes even while helper A still needs attention");
  assert.equal(fableDoneAlert.closed, false, "helper B Turn completed notice survives the refresh while idle");

  // Once helper B starts working again, B's Turn completed notice closes!
  store.onReply({
    result: "board",
    title: "Alpha",
    columns: ["TODO", "IN PROGRESS"],
    tickets: [
      {
        ...ticket,
        agent: { ...ticket.agent, state: "working" },
        helpers: [
          { ...ticket.helpers[0], state: "needs attention" },
          { ...ticket.helpers[1], state: "working" },
        ],
        person_hands: [],
      },
    ],
  });
  assert.equal(fableDoneAlert.closed, true, "helper B Turn completed notice closes once B starts a new turn");

  // Both A and B need attention; user views A: A's single push closes, but A+B digest stays open because B still waits!
  await flushPushTasks();
  ticket.helpers[0] = { ...ticket.helpers[0], state: "needs attention" };
  ticket.helpers[1] = { ...ticket.helpers[1], state: "needs attention" };
  store.onReply({
    result: "board",
    title: "Alpha",
    columns: ["TODO", "IN PROGRESS"],
    tickets: [ticket],
  });
  const closedSw = new Set();
  env.setSwNotifications([
    { body: "Alpha · reviewer · Astra · Permission", data: { navigate: "https://example.test/#board=board-a&ticket=01TICKET1&session=h-astra" }, close() { closedSw.add("astra-single"); } },
    { body: "Alpha · reviewer · Astra and 1 more need you", data: { navigate: "https://example.test/#board=board-a&ticket=01TICKET1&session=h-astra" }, close() { closedSw.add("ab-digest"); } },
  ]);
  store.navigateTicket("board-a", "01TICKET1", { session: "h-astra" });
  await flushPushTasks();
  assert.deepEqual([...closedSw], ["astra-single"], "viewing A closes A's single push without clearing A+B digest while B still waits");

  store.pushControl.stop();
  store.cluster.stop(store.base);
  store.base.stop();
  store.mailbox.stop();
  clearTimeout(store.calmTimer);
  await flushPushTasks(5);
});

test("deep links keep (board, ticket, session) across pre-refresh live cards and stale cold-boot cached boards (T-2111 review)", async (t) => {
  const oldCard = {
    id: "01OLD",
    key: "T-1",
    title: "Older cached ticket",
    column: "IN PROGRESS",
    agent: { session: "main-old", provider: "claude", state: "idle", promptable: true, since: 5 },
    helpers: [],
  };
  const cardOnlyA = {
    id: "01NEW",
    key: "T-2",
    title: "Fresh ticket",
    column: "IN PROGRESS",
    agent: { session: "main-new", provider: "claude", state: "working", promptable: true, since: 10 },
    helpers: [
      { name: "reviewer", tier: "Astra", crown_started: true, session: "h-astra", provider: "claude", state: "working", promptable: false, since: 20 },
    ],
  };
  const cardWithAB = {
    ...cardOnlyA,
    helpers: [
      ...cardOnlyA.helpers,
      { name: "reviewer", tier: "Fable", crown_started: false, session: "h-fable", provider: "codex", state: "needs attention", promptable: false, since: 30 },
    ],
  };

  // Part 1: Cold boot `#board=board-a&ticket=01NEW&session=h-fable` when saved IndexedDB board predates `01NEW`!
  const hostTickets = [oldCard, cardWithAB];
  const env1 = setupPushEnv(t, {
    features: ["awareness", "write_operations_v1", "web_push_v1", "helper_agents_v1", "helper_alerts_v1"],
    tickets: hostTickets,
  });
  // Pre-seed IndexedDB with a cached board containing ONLY `01OLD`, and hold `base.connect` until `restoreBoard` hydrates `[01OLD]` first!
  env1.storage.readBoard = async () => ({
    snapshot: { title: "Alpha", columns: ["TODO", "IN PROGRESS"], tickets: [oldCard] },
    savedAt: 100,
  });

  const coldStore = new Store(env1.PushBrowser);
  let deferredChosen = null;
  const origConnect = Connection.prototype.connect;
  t.mock.method(Connection.prototype, "connect", function (chosen, code) {
    if (!deferredChosen && chosen) {
      deferredChosen = [this, chosen, code];
      return;
    }
    return origConnect.call(this, chosen, code);
  });

  await coldStore.boot(
    env1.storage,
    {
      seed: "s",
      credential: "cred-1",
      boards: [{ pin: { board: "board-a", grant: "grant-board-a" }, title: "Alpha" }],
    },
    new URLSearchParams("board=board-a&ticket=01NEW&session=h-fable"),
  );
  await flushPushTasks(15);
  // While still offline on the stale cached snapshot, only 01OLD exists, yet pendingLink must remain armed!
  assert.equal(coldStore.board?.cached, true);
  assert.equal(coldStore.board?.selected, "01OLD");
  assert.equal(coldStore.pendingLink?.ticket, "01NEW");
  assert.equal(coldStore.pendingLink?.session, "h-fable");

  // Now let the live host connect so `[01OLD, 01NEW(with h-fable)]` arrives!
  origConnect.call(deferredChosen[0], deferredChosen[1], deferredChosen[2]);
  await flushPushTasks(25);
  assert.equal(coldStore.live, true);
  assert.equal(coldStore.board?.selected, "01NEW", "live hydration restores linked ticket after stale cached board");
  assert.equal(coldStore.detailOpen, true);
  assert.equal(coldStore.viewingHelper(), true);
  assert.equal(coldStore.activeAgent()?.session, "h-fable", "live hydration selects linked helper session");
  assert.equal(coldStore.pendingLink, undefined);

  // Part 2: Live card currently lists only helper A (`h-astra`) when user taps deep link for newly-spawned helper B (`h-fable`)!
  coldStore.back();
  hostTickets.splice(0, hostTickets.length, oldCard, cardOnlyA);
  coldStore.onReply({
    result: "board",
    title: "Alpha",
    columns: ["TODO", "IN PROGRESS"],
    tickets: [oldCard, cardOnlyA],
  });
  await flushPushTasks();
  assert.equal(coldStore.board?.tickets.find((x) => x.id === "01NEW")?.helpers.length, 1);

  const snapsBefore = env1.macFrames.filter((f) => f.board === "board-a" && f.request.op === "snapshot").length;
  // Stage `cardWithAB` on the host before tapping the link so the triggered refresh returns helper B!
  hostTickets.splice(0, hostTickets.length, oldCard, cardWithAB);
  coldStore.navigateTicket("board-a", "01NEW", { fromLink: true, wasDetail: false, session: "h-fable" });
  await flushPushTasks(20);
  const snapsAfter = env1.macFrames.filter((f) => f.board === "board-a" && f.request.op === "snapshot").length;
  assert.ok(snapsAfter > snapsBefore, "missing helper session on live card triggers a snapshot refresh");

  assert.equal(coldStore.board?.selected, "01NEW");
  assert.equal(coldStore.detailOpen, true);
  assert.equal(coldStore.viewingHelper(), true);
  assert.equal(coldStore.activeAgent()?.session, "h-fable", "helper B selected once post-link snapshot arrives");
  assert.equal(coldStore.pendingLink, undefined);

  coldStore.pushControl.stop();
  coldStore.cluster.stop(coldStore.base);
  coldStore.base.stop();
  coldStore.mailbox.stop();
  clearTimeout(coldStore.calmTimer);
  await flushPushTasks(5);
});

test("sessionless helper hand push survives refresh until settlement, hidden-details digest waits for sibling, pendingLink never foregrounds main, and popstate cancels pendingLink (T-2111 Round 2 review)", async (t) => {
  const { clearAlerts } = await import("./awareness.js");
  const readingTicket = {
    id: "01READ",
    key: "T-1",
    title: "Currently open ticket",
    column: "IN PROGRESS",
    agent: { session: "main-read", provider: "claude", state: "working", promptable: true, since: 5 },
    helpers: [],
    person_hands: [],
  };
  const handTicket = {
    id: "01HAND",
    key: "T-2",
    title: "Ticket with helper hand",
    column: "IN PROGRESS",
    agent: { session: "main-hand", provider: "claude", state: "working", promptable: true, since: 10 },
    helpers: [
      { name: "reviewer", tier: "Astra", crown_started: true, session: "h-astra", provider: "claude", state: "working", promptable: false, since: 20 },
      { name: "reviewer", tier: "Fable", crown_started: false, session: "h-fable", provider: "codex", state: "sleeping", promptable: false, since: 30 },
    ],
    hand: { reason: "Which rows?", more: 0 },
    person_hands: [
      { id: "hand-fable", session: "h-fable", asker: "codex", reason: "Which rows?", waits: true },
    ],
  };

  const hostTickets = [readingTicket, handTicket];
  const env = setupPushEnv(t, {
    features: ["awareness", "write_operations_v1", "web_push_v1", "helper_agents_v1", "helper_alerts_v1"],
    tickets: hostTickets,
  });
  const notices = [];
  const origWindow = globalThis.window;
  globalThis.window = { focus() {} };
  globalThis.Notification = class {
    static permission = "granted";
    static async requestPermission() { return "granted"; }
    constructor(title, options) {
      this.title = title;
      this.body = options?.body;
      this.tag = options?.tag;
      this.closed = false;
      notices.push(this);
    }
    close() {
      this.closed = true;
    }
  };
  t.after(() => {
    clearAlerts();
    globalThis.window = origWindow;
  });

  const store = new Store(env.PushBrowser);
  await store.boot(env.storage, {
    seed: "s",
    credential: "cred-1",
    boards: [{ pin: { board: "board-a", grant: "grant-board-a" }, title: "Alpha" }],
  });
  await flushPushTasks(25);
  await store.setNotifyPhone(true);
  await flushPushTasks(20);
  assert.equal(store.macPushAcknowledged("board-a"), true);
  assert.equal(store.push.hideDetails, false);

  // 1. P1: Helper B (`h-fable`) raised the only hand on `01HAND` while main (`main-hand`) is working.
  // The daemon sends a sessionless ticket-level Web Push (`#board=board-a&ticket=01HAND`).
  // Neither a foreground sweep on the list NOR reading `01READ` may close `01HAND`'s push!
  const closedHandPush = new Set();
  env.setSwNotifications([
    {
      body: "Alpha · Hand raised: reviewer · Fable · Which rows?",
      data: { navigate: "https://example.test/#board=board-a&ticket=01HAND" },
      close() { closedHandPush.add("hand-push"); },
    },
  ]);
  store.clearSettledNotifications();
  await flushPushTasks();
  assert.deepEqual([...closedHandPush], [], "sessionless helper hand push stays alive on the phone list");

  // Open `01READ` (another ticket) and trigger a board refresh: `01HAND`'s push MUST still stay alive!
  store.select("01READ");
  store.refresh();
  await flushPushTasks(15);
  assert.deepEqual([...closedHandPush], [], "sessionless helper hand push on 01HAND stays alive while reading 01READ");

  // Now lower/settle helper B's hand on `01HAND` while helper A (`h-astra`) still has a permission dialog:
  // the sessionless "Hand raised:" push closes once its hand settles (`handCount === 0`)!
  const handSettledWithSiblingDialog = {
    ...handTicket,
    helpers: [
      { ...handTicket.helpers[0], state: "needs attention" },
      handTicket.helpers[1],
    ],
    hand: undefined,
    person_hands: [
      { id: "hand-fable", session: "h-fable", asker: "codex", reason: "Which rows?", waits: false, closed_by: "person" },
    ],
  };
  hostTickets.splice(0, hostTickets.length, readingTicket, handSettledWithSiblingDialog);
  store.refresh();
  await flushPushTasks(15);
  assert.deepEqual([...closedHandPush], ["hand-push"], "sessionless helper hand push closes once the hand itself settles");

  // Also test full ticket settlement (`!needsYou(card)`) closing a sessionless helper hand push!
  closedHandPush.clear();
  hostTickets.splice(0, hostTickets.length, readingTicket, handTicket);
  store.refresh();
  await flushPushTasks(15);
  env.setSwNotifications([
    {
      body: "Alpha · Hand raised: reviewer · Fable · Which rows?",
      data: { navigate: "https://example.test/#board=board-a&ticket=01HAND" },
      close() { closedHandPush.add("hand-push-2"); },
    },
  ]);
  store.clearSettledNotifications();
  await flushPushTasks();
  assert.deepEqual([...closedHandPush], [], "fresh sessionless helper hand push stays open while hand waits");
  const fullySettledTicket = { ...handTicket, hand: undefined, person_hands: [] };
  hostTickets.splice(0, hostTickets.length, readingTicket, fullySettledTicket);
  store.refresh();
  await flushPushTasks(15);
  assert.deepEqual([...closedHandPush], ["hand-push-2"], "sessionless helper hand push closes when ticket settles");

  // 2. P2: Hidden-details A+B digest ("Your board needs you" with `&session=h-astra`) stays alive when viewing A while B waits!
  const bothHelpersWaiting = {
    ...fullySettledTicket,
    helpers: [
      { ...handTicket.helpers[0], state: "needs attention" },
      { ...handTicket.helpers[1], state: "needs attention" },
    ],
  };
  hostTickets.splice(0, hostTickets.length, readingTicket, bothHelpersWaiting);
  store.refresh();
  await flushPushTasks(15);
  const closedHiddenDigest = new Set();
  env.setSwNotifications([
    {
      body: "Your board needs you",
      data: { navigate: "https://example.test/#board=board-a&ticket=01HAND&session=h-astra" },
      close() { closedHiddenDigest.add("hidden-digest"); },
    },
  ]);
  store.navigateTicket("board-a", "01HAND", { session: "h-astra" });
  await flushPushTasks(10);
  assert.deepEqual([...closedHiddenDigest], [], "hidden-details A+B digest stays open when viewing A while B still waits");

  // Once helper B settles (leaving only the currently visible helper A on screen), the hidden-details digest closes!
  const onlyAstraWaiting = {
    ...bothHelpersWaiting,
    helpers: [
      { ...handTicket.helpers[0], state: "needs attention" },
      { ...handTicket.helpers[1], state: "working" },
    ],
  };
  hostTickets.splice(0, hostTickets.length, readingTicket, onlyAstraWaiting);
  store.refresh();
  await flushPushTasks(15);
  assert.deepEqual([...closedHiddenDigest], ["hidden-digest"], "hidden-details digest closes once no unseen need remains outside visible session");

  // 3. P2: Tapping a link to helper C (`h-new`, not on current card yet) must NOT foreground main or close main's pending push!
  store.detail(false);
  store.sync();
  await flushPushTasks(5);
  const mainWaitingOnlyA = {
    id: "01HAND",
    key: "T-2",
    title: "Ticket with main waiting",
    column: "IN PROGRESS",
    agent: { session: "main-hand", provider: "claude", state: "needs attention", promptable: false, since: 10 },
    helpers: [handTicket.helpers[0]], // only h-astra on card right now; h-new spawned after last snapshot
    person_hands: [],
  };
  hostTickets.splice(0, hostTickets.length, readingTicket, mainWaitingOnlyA);
  store.refresh();
  await flushPushTasks(15);

  const closedMainPush = new Set();
  env.setSwNotifications([
    {
      body: "Alpha · Permission",
      data: { navigate: "https://example.test/#board=board-a&ticket=01HAND&session=main-hand" },
      close() { closedMainPush.add("main-push"); },
    },
  ]);
  const fgStart = env.macFrames.length;
  // Stage `h-new` on the host so the refresh triggered by `navigateTicket` delivers `h-new` asynchronously!
  const mainWaitingWithNew = {
    ...mainWaitingOnlyA,
    helpers: [
      handTicket.helpers[0],
      { name: "auditor", tier: "Sonnet", crown_started: false, session: "h-new", provider: "claude", state: "needs attention", promptable: false, since: 40 },
    ],
  };
  hostTickets.splice(0, hostTickets.length, readingTicket, mainWaitingWithNew);
  store.navigateTicket("board-a", "01HAND", { fromLink: true, wasDetail: false, session: "h-new" });
  await flushPushTasks(20);

  const fgSent = env.macFrames
    .slice(fgStart)
    .filter((f) => f.board === "board-a" && f.request.op === "foreground")
    .map((f) => [f.request.ticket, f.request.session ?? null]);
  assert.ok(
    !fgSent.some(([tId, sId]) => tId === "01HAND" && sId === "main-hand"),
    `must never foreground main-hand while waiting for h-new; got ${JSON.stringify(fgSent)}`,
  );
  assert.deepEqual(fgSent.at(-1), ["01HAND", "h-new"], "foreground reports h-new once snapshot lands");
  assert.deepEqual([...closedMainPush], [], "main's pending Web Push remains untouched when deep-linking to h-new");

  // 4. P2: System Back (`popstate({ detail: false })`) before hydration cancels `pendingLink` so late snapshot stays on list!
  store.detail(false);
  store.sync();
  await flushPushTasks(5);
  // Arm a link for `h-late` while holding snapshot response manually (update via onReply after popstate)
  store.pendingLink = { board: "board-a", ticket: "01HAND", session: "h-late", detail: true, awaitLive: true, refreshAfterInflight: false };
  store.detail(true);
  store.sync();
  assert.equal(store.detailOpen, true);
  // User presses system Back before the snapshot arrives!
  store.popstate({ detail: false });
  assert.equal(store.detailOpen, false);
  assert.equal(store.pendingLink, undefined, "system Back clears pendingLink");
  // Late snapshot arrives containing `h-late`: detail must remain closed on the list!
  store.onReply({
    result: "board",
    title: "Alpha",
    columns: ["TODO", "IN PROGRESS"],
    tickets: [
      readingTicket,
      {
        ...mainWaitingWithNew,
        helpers: [
          ...mainWaitingWithNew.helpers,
          { name: "late", tier: "Opus", crown_started: false, session: "h-late", provider: "claude", state: "working", promptable: false, since: 50 },
        ],
      },
    ],
  });
  await flushPushTasks(5);
  assert.equal(store.detailOpen, false, "late snapshot after system Back must not reopen ticket detail");

  env.setSwNotifications([]);
  store.pushControl.stop();
  store.cluster.stop(store.base);
  store.base.stop();
  store.mailbox.stop();
  clearTimeout(store.calmTimer);
  await flushPushTasks(5);
});

test("phone swipeBack guards the OS bezel, locks rightward intent, resets on cancel, and respects reduced motion (T-2132)", () => {
  let isPhone = true;
  let isReduced = false;
  let dialogOpen = false;
  let docHidden = false;
  let open = true;
  let allowStart = true;
  const winListeners = new Map();
  const docListeners = new Map();
  const detailListeners = new Map();
  const add = (map) => (type, fn) => {
    if (!map.has(type)) map.set(type, new Set());
    map.get(type).add(fn);
  };
  const remove = (map) => (type, fn) => map.get(type)?.delete(fn);
  const fire = (map, type, event = {}) => {
    for (const fn of [...(map.get(type) || [])]) fn({ type, ...event });
  };
  const vars = new Map();
  const doc = {
    get hidden() { return docHidden; },
    querySelector: (sel) => (sel === "dialog[open]" && dialogOpen ? {} : null),
    addEventListener: add(docListeners),
    removeEventListener: remove(docListeners),
  };
  const timers = [];
  const win = {
    matchMedia: (q) => ({
      matches: q === "(max-width: 700px)" ? isPhone : q === "(prefers-reduced-motion: reduce)" ? isReduced : false,
    }),
    getComputedStyle: (el) => ({ overflowX: el._overflowX || "visible" }),
    setTimeout: (fn) => { timers.push(fn); return timers.length; },
    clearTimeout: (id) => { if (timers[id - 1]) timers[id - 1] = null; },
    addEventListener: add(winListeners),
    removeEventListener: remove(winListeners),
  };
  doc.defaultView = win;
  const shell = {
    ownerDocument: doc,
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 375, height: 812 }),
    style: {
      setProperty: (k, v) => vars.set(k, v),
      removeProperty: (k) => vars.delete(k),
    },
  };
  let captured = null;
  const detail = {
    offsetWidth: 375,
    ownerDocument: doc,
    setPointerCapture: (id) => { captured = id; },
    releasePointerCapture: (id) => { if (captured === id) captured = null; },
    addEventListener: add(detailListeners),
    removeEventListener: remove(detailListeners),
  };
  const plainTarget = { nodeType: 1, closest: () => null, parentElement: detail };
  const events = [];
  const cleanup = swipeBack(shell, detail, {
    isOpen: () => open,
    canStart: () => allowStart,
    onDragStart: () => events.push("start"),
    onCommit: (edge) => events.push(`commit:${edge}`),
    onSnap: (origin) => events.push(`snap:${origin}`),
    onCancel: () => events.push("cancel"),
    onBack: () => events.push("back"),
  });

  const ptr = (type, x, y, at, extra = {}) =>
    fire(detailListeners, type, {
      pointerId: 1,
      pointerType: "touch",
      isPrimary: true,
      button: type === "pointermove" ? -1 : 0,
      clientX: x,
      clientY: y,
      timeStamp: at,
      target: plainTarget,
      ...extra,
    });

  // 1. OS bezel (< 16 px) and right half (> 144 px) and mouse drags are left untouched.
  ptr("pointerdown", BACK_BEZEL - 4, 300, 10);
  ptr("pointermove", 200, 300, 40);
  ptr("pointerup", 200, 300, 70);
  ptr("pointerdown", BACK_ZONE + 20, 300, 100);
  ptr("pointermove", 320, 300, 130);
  ptr("pointerup", 320, 300, 160);
  ptr("pointerdown", 40, 300, 200, { pointerType: "mouse" });
  ptr("pointermove", 220, 300, 230, { pointerType: "mouse" });
  ptr("pointerup", 220, 300, 260, { pointerType: "mouse" });
  assert.deepEqual(events, []);
  assert.equal(vars.size, 0);

  // 2. Vertical scroll and leftward swipe inside the start zone abort cleanly.
  ptr("pointerdown", 40, 300, 300);
  ptr("pointermove", 50, 320, 320); // dx = 10, dy = 20 -> vertical
  ptr("pointermove", 220, 340, 350);
  ptr("pointerup", 220, 340, 370);
  ptr("pointerdown", 40, 300, 400);
  ptr("pointermove", 10, 300, 420); // dx = -30 -> leftward
  ptr("pointerup", 10, 300, 440);
  assert.deepEqual(events, []);

  // 3. Text fields, open modal dialogs, note panes (canStart false), and horizontally scrolled boxes yield.
  const fieldTarget = { nodeType: 1, closest: (s) => (s.includes("textarea") ? {} : null), parentElement: detail };
  ptr("pointerdown", 40, 300, 500, { target: fieldTarget });
  ptr("pointermove", 220, 300, 530, { target: fieldTarget });
  ptr("pointerup", 220, 300, 560, { target: fieldTarget });
  dialogOpen = true;
  ptr("pointerdown", 40, 300, 600);
  ptr("pointermove", 220, 300, 630);
  ptr("pointerup", 220, 300, 660);
  dialogOpen = false;
  allowStart = false;
  ptr("pointerdown", 40, 300, 700);
  ptr("pointermove", 220, 300, 730);
  ptr("pointerup", 220, 300, 760);
  allowStart = true;
  const scroller = { nodeType: 1, scrollLeft: 24, scrollWidth: 500, clientWidth: 300, _overflowX: "auto", ownerDocument: doc, parentElement: detail, closest: () => null };
  ptr("pointerdown", 40, 300, 800, { target: scroller });
  ptr("pointermove", 220, 300, 830, { target: scroller });
  ptr("pointerup", 220, 300, 860, { target: scroller });
  assert.deepEqual(events, []);

  // 4. Short slow drag (< 32% of 375 = 120 px) tracks 1:1, snaps back, and swallows trailing click.
  ptr("pointerdown", 32, 300, 1000);
  ptr("pointermove", 92, 304, 1250); // dx = 60, vx = 0.24 < 0.45
  assert.deepEqual(events, ["start"]);
  assert.equal(vars.get("--detail-drag"), "60px");
  assert.equal(vars.get("--detail-open"), (1 - 60 / 375).toFixed(4));
  ptr("pointerup", 92, 304, 1280);
  assert.deepEqual(events, ["start", "snap:false"]);
  assert.equal(vars.size, 0);
  let kbdStopped = false;
  fire(detailListeners, "click", { detail: 0, preventDefault: () => { kbdStopped = true; }, stopPropagation: () => {} });
  assert.equal(kbdStopped, false, "keyboard Enter click (detail === 0) after drag is not swallowed");
  let clickStopped = false;
  fire(detailListeners, "click", { detail: 1, preventDefault: () => { clickStopped = true; }, stopPropagation: () => {} });
  assert.equal(clickStopped, true, "synthetic pointer click after drag is swallowed");

  // Also expires on macrotask timer when no pointer click follows pointerup.
  events.length = 0;
  ptr("pointerdown", 32, 300, 1400);
  ptr("pointermove", 92, 304, 1650);
  ptr("pointerup", 92, 304, 1680);
  for (const fn of timers.splice(0)) fn?.();
  let laterStopped = false;
  fire(detailListeners, "click", { detail: 1, preventDefault: () => { laterStopped = true; }, stopPropagation: () => {} });
  assert.equal(laterStopped, false, "swallow clears on short timer when no click was synthesized");

  // 5. Drag past threshold, then pull back leftward -> keeps ticket open (snap).
  events.length = 0;
  ptr("pointerdown", 32, 300, 2000);
  ptr("pointermove", 212, 300, 2050); // dx = 180
  ptr("pointermove", 172, 300, 2120); // pulled back left: vx = -40 / 70 = -0.57 < -0.25
  ptr("pointerup", 172, 300, 2135);
  assert.deepEqual(events, ["start", "snap:false"]);

  // 6. Drag past threshold (dx = 160 >= 120) commits and navigates back.
  events.length = 0;
  ptr("pointerdown", 32, 300, 3000);
  ptr("pointermove", 112, 302, 3040);
  ptr("pointermove", 192, 304, 3090);
  ptr("pointerup", 192, 304, 3110);
  assert.deepEqual(events, ["start", "commit:false", "back"]);
  assert.equal(vars.size, 0);

  // 7. Fast rightward flick (dx = 60 over 50 ms -> vx = 1.2 >= 0.45) also dismisses.
  events.length = 0;
  ptr("pointerdown", 32, 300, 4000);
  ptr("pointermove", 52, 300, 4015);
  ptr("pointermove", 92, 300, 4045);
  ptr("pointerup", 92, 300, 4050);
  assert.deepEqual(events, ["start", "commit:false", "back"]);

  // 8. OS pointercancel, multi-touch, blur, and backgrounding mid-drag reset cleanly without wedging.
  for (const interrupt of [
    () => ptr("pointercancel", 150, 300, 5050),
    () => fire(detailListeners, "touchcancel"),
    () => fire(detailListeners, "touchstart", { touches: [{}, {}] }),
    () => fire(winListeners, "blur"),
    () => { docHidden = true; fire(docListeners, "visibilitychange"); docHidden = false; },
  ]) {
    events.length = 0;
    ptr("pointerdown", 32, 300, 5000);
    ptr("pointermove", 150, 300, 5030);
    assert.equal(vars.get("--detail-drag"), "118px");
    interrupt();
    assert.deepEqual(events, ["start", "cancel"]);
    assert.equal(vars.size, 0);
    assert.equal(captured, null);
  }

  // 9. Reduced motion skips full-screen drag transforms and navigates back instantly on release.
  events.length = 0;
  isReduced = true;
  ptr("pointerdown", 32, 300, 6000);
  ptr("pointermove", 200, 300, 6080);
  assert.equal(vars.size, 0);
  assert.deepEqual(events, []);
  ptr("pointerup", 200, 300, 6100);
  assert.deepEqual(events, ["back"]);

  cleanup();
});

// ---- T-2143: a message that did not go, or may not have ----

test("a failed message keeps its place among the rows, under what was sent before it", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board", ticket("one", "session"));
  entry.chat = { conversation: "c", rows: [{ at: 10, kind: "prompt", text: "old" }], floor: null, end: 20 };
  const send = (text, id, status) => {
    entry.draft = text;
    sessions.sent(entry, id, "inc", "prompt", text);
    sessions.reply(entry, { result: "delivery", status }, id, "inc");
  };
  send("first", 1, "submitted");
  send("second", 2, "rejected");
  const [message] = entry.failed;
  assert.deepEqual(message.behind.map(r => r.text), ["first"]);
  const order = () => withLines(entry.chat, [], entry.chat.rows, entry.failed).map(r => r.message?.text ?? r.text);
  entry.chat.rows.push({ at: 30, kind: "prompt", text: "first" });
  entry.chat.end = 40;
  land(entry);
  assert.deepEqual(order(), ["old", "first", "second"]);
  entry.chat.rows.push({ at: 50, kind: "reply", text: "done" });
  assert.deepEqual(order(), ["old", "first", "second", "done"], "what comes later is under it");
  // Never hidden: not by an earlier page still to load, not by a new conversation.
  entry.chat.floor = 45;
  entry.chat.rows = [{ at: 50, kind: "reply", text: "done" }];
  assert.deepEqual(order(), ["second", "done"]);
  entry.chat = { conversation: "next", rows: [{ at: 1, kind: "reply", text: "hello" }], floor: null, end: 5 };
  assert.deepEqual(order(), ["hello", "second"]);
});

test("one nobody could account for goes when its own row lands, and a newer send of the same words claims first", () => {
  const sessions = new Sessions();
  const entry = sessions.get("board", ticket("one", "session"));
  let closed = 0;
  entry.chat = { conversation: "c", rows: [], floor: null, end: 5 };
  const send = (id, status) => {
    entry.draft = "again";
    if (id === 1) entry.pictures = [{ n: 1, thumb: { close: () => closed++ } }];
    sessions.sent(entry, id, "inc", "prompt", "again", undefined, true);
    sessions.reply(entry, { result: "delivery", status }, id, "inc");
  };
  send(1, "unknown");
  assert.deepEqual([entry.failed.length, entry.failed[0].status], [1, "unknown"]);
  send(2, "submitted");
  entry.chat.rows.push({ at: 10, kind: "prompt", text: "again" });
  land(entry);
  assert.equal(entry.failed.length, 1, "the row is the second send's");
  entry.chat.rows.push({ at: 20, kind: "prompt", text: "again" });
  land(entry);
  assert.deepEqual(entry.failed, []);
});

test("Discard lets a failed message's pictures go, and never one the box still holds", t => {
  const { store, target, last } = phoneWrites(t);
  let closed = 0;
  target.pictures.push({ n: 1, thumb: { close: () => closed++ } });
  target.draft = "[Image #1]";
  store.sendPrompt(target, target.draft, ["id"], false);
  last("prompt").reply({ result: "rejected", message: "no" });
  const [message] = target.failed;
  assert.equal(message.pictures.length, 1);
  store.discardMessage(message);
  assert.deepEqual([target.failed, closed], [[], 1]);
});

for (const status of ["unknown", "lost"]) test("no road sends words again that may have arrived: " + status, t => {
  const { store, base, last, lost, target } = phoneWrites(t);
  store.setDraft("continue");
  store.submitPrompt();
  if (status === "lost") lost();
  else last("prompt").reply({ result: "delivery", status });
  const [message] = strandedOf(target);
  target.sendUntil = undefined;
  store.resendMessage(target, message);
  store.editMessage(target, message);
  assert.equal(base.sent.filter(r => r.op === "prompt").length, 1);
  assert.equal(target.draft, "");
});

test("Try again keeps how the message was sent, whatever the box says now", t => {
  const { store, last, target } = phoneWrites(t);
  target.mode = "queue";
  store.setDraft("later");
  store.submitPrompt();
  assert.equal(last("prompt").body.queued, true);
  last("prompt").reply({ result: "rejected" });
  target.mode = "steer";
  target.sendUntil = undefined;
  store.setDraft("a new thought");
  target.sendUntil = undefined;
  store.resendMessage(target, target.failed[0]);
  assert.deepEqual([last("prompt").body.text, last("prompt").body.queued], ["later", true]);
  last("prompt").reply({ result: "delivery", status: "submitted" });
  assert.equal(target.draft, "a new thought");
});

// Queued words of this page's own, with a picture, on the ticket's agent or a
// helper, at a host that answers by operation or an older one that answers by
// command alone. `box.settle` answers every status asked of the queued words,
// as the host does: the send and the Send now are one delivery there.
function queuedBox(t, seat, modern = true) {
  const box = seat === "main" ? phoneWrites(t) : helperBox(t);
  const { store, base, last } = box;
  base.features = base.features.filter((f) => f !== "delivery_outcome_v1");
  if (modern) base.features.push("delivery_outcome_v1");
  base.features.push("ask_pictures");
  const e = store.entry;
  let closed = 0;
  const image = { n: 1, bytes: new Uint8Array([1]), thumb: { close: () => closed++ } };
  e.pictures = [image];
  e.draft = "[Image #1] look";
  e.mode = "queue";
  const wire = "[Image #1](mesimon-attachment:pic) look";
  store.sendPrompt(e, wire, ["pic"], false);
  const sent = last("prompt");
  sent.reply({ result: "delivery", status: "queued" });
  const hold = (over) => seat === "main"
    ? store.onReply(boardOf([card("x", working("s"), over)])) : box.at({ ...REVIEWER, ...over });
  hold({ queue: { entry: 7 }, queued: wire });
  let clock = Date.now();
  const settle = (status, reason) => {
    clock += 10_001;
    store.receipts(clock);
    const asked = [...base.pending].filter(([, p]) => p.body.op === "status");
    for (const [id, p] of asked) {
      base.pending.delete(id);
      const reply = { result: "delivery", status, reason };
      if (typeof p.context === "function") p.context(reply);
      else store.onReply(reply, p, id);
    }
    return asked.length;
  };
  return { ...box, e, image, wire, sent, settle, hold, closed: () => closed };
}

for (const seat of ["main", "helper"]) for (const modern of [true, false]) {
  const where = `${seat}, ${modern ? "by operation" : "an older host"}`;
  for (const first of ["the take back's answer", "the queued words' own refusal"]) test(`Queue then Take back leaves no bubble, whichever is heard first: ${first} (${where}, T-2143)`, t => {
    const { store, base, last, e, image, sent, settle, hold, closed } = queuedBox(t, seat, modern);
    store.queueAction("take_back");
    if (first !== "the take back's answer") {
      settle("rejected", "taken back");
      assert.equal(e.failed.length, 1);
    }
    last("take_back").reply({ result: "taken_back", text: sent.body.text });
    hold({});
    for (let i = 0; i < 3; i++) settle("rejected", "taken back");
    assert.deepEqual([e.failed, strandedOf(e), e.returned], [[], [], undefined]);
    assert.deepEqual([e.draft, e.pictures, closed()], ["[Image #1] look", [image], 0]);
    // The same words again are a delivery of their own.
    e.sendUntil = undefined;
    store.sendPrompt(e, sent.body.text, ["pic"], false);
    assert.notEqual(last("prompt").operation, sent.operation);
    assert.equal(base.sent.filter((r) => r.op === "prompt").length, 2);
  });

  test(`Queue then Send now is one delivery: refused late it is one bubble, sent again once (${where}, T-2143)`, async t => {
    const { store, base, last, e, image, sent, settle, hold, closed } = queuedBox(t, seat, modern);
    base.answersUploads = true;
    store.queueAction("send_now");
    assert.deepEqual(ghostsOf(e), [], "the queued row has them until the host takes it");
    last("send_now").reply({ result: "delivery", status: "submitted" });
    hold({});
    assert.deepEqual(ghostsOf(e).map((r) => r.text), ["[Image #1] look"], "one on its way");
    assert.ok(settle("submitted") >= 1);
    for (let i = 0; i < 3; i++) settle("rejected", "the agent ended");
    assert.deepEqual(e.failed.map((m) => [m.text, m.status, m.pictures, m.mode]), [["[Image #1] look", "rejected", [image], "queue"]]);
    assert.deepEqual([e.draft, closed()], ["", 0]);
    e.sendUntil = undefined;
    await store.resendMessage(e, e.failed[0]);
    const again = last("prompt");
    assert.equal(again.body.uploads.length, 1);
    assert.notEqual(again.operation, sent.operation);
    assert.deepEqual(e.failed, [], "nothing left to send twice");
    again.reply({ result: "delivery", status: "submitted" });
    for (let i = 0; i < 3; i++) settle("submitted");
    assert.deepEqual(e.failed, []);
    assert.equal(base.sent.filter((r) => r.op === "prompt").length, 2);
  });

  test(`a Send now refused or unheard leaves the queued words one owner (${where}, T-2143)`, t => {
    for (const answer of [{ result: "rejected", message: "the queued words changed" }, { result: "delivery", status: "unknown" }]) {
      const { store, last, e, settle, closed } = queuedBox(t, seat, modern);
      store.queueAction("send_now");
      last("send_now").reply(answer);
      assert.deepEqual([e.draft, e.failed, strandedOf(e)], ["", [], []], "still in the queue, and nowhere else");
      settle("submitted");
      assert.equal(ghostsOf(e).length, 1);
      for (let i = 0; i < 3; i++) settle("rejected", "the agent ended");
      assert.deepEqual(e.failed.map((m) => [m.text, m.pictures.length]), [["[Image #1] look", 1]]);
      assert.equal(closed(), 0);
    }
  });
}

for (const seat of ["main", "helper"]) test(`a connection lost under Send now draws the queued words once (${seat}, T-2143)`, t => {
  const { store, base, e, settle } = queuedBox(t, seat);
  store.queueAction("send_now");
  base.pending.clear();
  store.sessions.lost();
  assert.deepEqual([strandedOf(e), e.draft], [[], ""]);
  settle("submitted");
  assert.equal(ghostsOf(e).length, 1);
  for (let i = 0; i < 3; i++) settle("rejected", "the agent ended");
  assert.equal(e.failed.length, 1);
});

for (const seat of ["main", "helper"]) test(`an older host's late refusal gives the picture back to Try again (${seat}, T-2143)`, async t => {
  const box = seat === "main" ? phoneWrites(t) : helperBox(t);
  const { store, base, last } = box;
  base.features = base.features.filter((f) => f !== "delivery_outcome_v1").concat("ask_pictures");
  base.answersUploads = true;
  const e = store.entry;
  for (const end of ["rejected", "submitted", "landed"]) {
    let closed = 0;
    e.pictures = [{ n: 1, bytes: new Uint8Array([1]), thumb: { close: () => closed++ } }];
    e.draft = "[Image #1]";
    e.sendUntil = undefined;
    e.chat = { conversation: "c", rows: [], floor: null, end: 5 };
    await store.sendPicturedPrompt(e, e.pictures, false);
    const { text } = last("prompt").body;
    last("prompt").reply({ result: "delivery", status: "submitted" });
    assert.equal(closed, 0, "it can still be refused");
    let now = Date.now();
    const poll = (status) => {
      now += 10_001;
      store.receipts(now);
      const asked = [...base.pending.values()].some((p) => p.body.op === "status");
      if (asked) last("status").reply({ result: "delivery", status });
      return asked;
    };
    assert.equal(poll("submitted"), true);
    if (end === "rejected") {
      poll("rejected");
      assert.deepEqual([e.failed.length, closed], [1, 0]);
      const uploads = base.sent.filter((r) => r.op === "upload").length;
      e.sendUntil = undefined;
      await store.resendMessage(e, e.failed[0]);
      assert.ok(base.sent.filter((r) => r.op === "upload").length > uploads, "the picture went up again");
      assert.equal(last("prompt").body.uploads.length, 1);
      last("prompt").reply({ result: "delivery", status: "unknown" });
      store.discardMessage(e.failed[0]);
    } else if (end === "landed") {
      e.chat.rows.push({ at: 6, kind: "prompt", text });
      land(e);
    } else {
      let last = 0;
      while (last < 40 && poll("submitted")) last++;
      assert.equal(last, 29, "thirty checks, the first above");
    }
    assert.equal(closed, 1, `let go once it is over: ${end}`);
    assert.deepEqual(e.failed, []);
  }
});

// An away letter to one agent, submitted by its host and then lost sight of.
async function lostLetter(t, seat) {
  const box = seat === "main" ? phoneWrites(t) : helperBox(t);
  const { store, base, entry } = box;
  entry.collects = true;
  if (seat === "main") base.features.push("delivery_outcome_v1");
  store.rememberOutcomes(entry.pin.board, base);
  const e = store.entry;
  e.chat = { conversation: "c", rows: [], floor: null, end: 40 };
  base.online = store.live = false;
  store.setDraft("written on the train");
  store.submitPrompt();
  const item = store.letterOf(store.currentTicket);
  store.onPromptMail({ kind: "deposited" }, item);
  base.online = store.live = true;
  store.onPromptReply(item, { result: "delivery", status: "queued" });
  for (const status of ["submitted", "unknown"]) {
    store.receipts(item.nextCheck);
    box.last("status").reply({ result: "delivery", status });
  }
  assert.equal(item.status, "unknown");
  const page = (rows) => store.onReply({ result: "transcript", conversation: "c", from: 40, end: 90, rows },
    { body: { op: "transcript", ticket: "x", session: e.session, after: 40 }, context: e.key }, 900);
  const reload = async () => {
    const saved = store.promptMail.stored(item.board);
    store.promptMail.purge(item.board);
    store.promptsLoaded.clear();
    store.storage.readPrompts = async () => ({ items: JSON.parse(JSON.stringify(saved)) });
    await store.restorePrompts(item.board);
    return store.promptMail.get(item.id);
  };
  return { ...box, e, item, page, reload };
}

for (const seat of ["main", "helper"]) test(`an away letter nobody could account for goes when its row lands, a reload between (${seat}, T-2143)`, async t => {
  const { store, item, page, reload } = await lostLetter(t, seat);
  const restored = await reload();
  assert.equal(restored.status, "unknown");
  assert.ok(store.letterOf(store.currentTicket), "it still stands, and holds the next");
  page([{ at: 30, kind: "prompt", text: "written on the train" }, { at: 50, kind: "prompt", text: "something else" }]);
  assert.ok(store.promptMail.get(item.id), "an older row, or another's, proves nothing");
  page([{ at: 60, kind: "prompt", text: "written on the train" }]);
  assert.equal(store.promptMail.get(item.id), undefined);
  assert.equal(store.letterOf(store.currentTicket), undefined, "Send is free");
  assert.deepEqual(store.promptMail.stored(item.board), []);
  assert.equal(await reload(), undefined);
});

for (const seat of ["main", "helper"]) test(`a letter's row already on the page settles it as it is restored (${seat}, T-2143)`, async t => {
  const { store, e, item, reload } = await lostLetter(t, seat);
  e.chat.rows.push({ at: 60, kind: "prompt", text: "written on the train" });
  assert.equal(await reload(), undefined);
  assert.equal(store.promptMail.get(item.id), undefined);
});

test("one row settles one message: a direct send of a lost letter's words claims its own, a reload included (T-2143)", async t => {
  const { store, last, e, item, page, reload } = await lostLetter(t, "main");
  e.sendUntil = undefined;
  store.sendPrompt(e, "written on the train", [], false, undefined, undefined, "written on the train");
  last("prompt").reply({ result: "delivery", status: "submitted" });
  page([{ at: 60, kind: "prompt", text: "written on the train" }]);
  assert.deepEqual(ghostsOf(e), []);
  assert.equal((await reload())?.status, "unknown");
  page([{ at: 60, kind: "prompt", text: "written on the train" }]);
  assert.ok(store.promptMail.get(item.id), "that row was the other's");
  page([{ at: 70, kind: "prompt", text: "written on the train" }]);
  assert.equal(store.promptMail.get(item.id), undefined);
});

for (const op of ["take_back", "send_now"]) for (const seat of ["main", "helper"]) test(`${op} on a letter's queued words leaves it one record (${seat}, T-2143)`, async t => {
  const { store, last, e, item } = (() => {
    const box = seat === "main" ? phoneWrites(t) : helperBox(t);
    const { store, base, entry } = box;
    entry.collects = true;
    if (seat === "main") base.features.push("delivery_outcome_v1");
    store.rememberOutcomes(entry.pin.board, base);
    base.online = store.live = false;
    store.setDraft("from away");
    store.submitPrompt();
    const item = store.letterOf(store.currentTicket);
    store.onPromptMail({ kind: "deposited" }, item);
    base.online = store.live = true;
    store.onPromptReply(item, { result: "delivery", status: "queued" });
    const over = { queue: { entry: 7 }, queued: "from away" };
    if (seat === "main") store.onReply(boardOf([card("x", working("s"), over)]));
    else box.at({ ...REVIEWER, ...over });
    return { ...box, item, e: store.entry };
  })();
  store.queueAction(op);
  if (op === "take_back") {
    last(op).reply({ result: "taken_back", text: "from away" });
    assert.equal(store.promptMail.get(item.id), undefined);
    assert.deepEqual([e.draft, e.failed], ["from away", []]);
    store.receipts(Date.now() + 20_000);
    assert.deepEqual(e.failed, []);
  } else {
    last(op).reply({ result: "delivery", status: "submitted" });
    assert.deepEqual([ghostsOf(e), e.failed], [[], []], "the letter's own line has them");
    store.receipts(Date.now() + 20_000);
    last("status").reply({ result: "delivery", status: "rejected", reason: "the agent ended" });
    store.receipts(Date.now() + 40_000);
    assert.deepEqual(e.failed.map((m) => m.text), ["from away"]);
  }
});

test("an older host's picture is let go though its last check was cut off (T-2143)", t => {
  const { store, base, last, target } = phoneWrites(t);
  let closed = 0;
  target.pictures = [{ n: 1, thumb: { close: () => closed++ } }];
  target.draft = "[Image #1]";
  store.sendPrompt(target, target.draft, ["id"], false);
  last("prompt").reply({ result: "delivery", status: "submitted" });
  target.receipt.checksLeft = 1;
  const at = target.receipt.nextCheck;
  store.receipts(at);
  assert.equal(target.receipt.checksLeft, 0);
  store.receipts(at + 1);
  assert.equal(closed, 0, "its answer can still refuse it");
  base.pending.clear();
  base.incarnation = "another";
  store.receipts(at + 10_001);
  assert.equal(closed, 1);
});

test("phone swipeTrack and mixTrackMark interpolate tab markers, clamp edges, yield to scroll/mouse/dialogs, and respect reduced motion (T-2139)", () => {
  // 1. Marker interpolation across variable-width tabs matches compare.html's mix + Math.round lit rule.
  const rects = [
    { x: 10, y: 0, w: 56, h: 44 },
    { x: 68, y: 0, w: 84, h: 44 },
    { x: 154, y: 0, w: 72, h: 44 },
  ];
  assert.deepEqual(mixTrackMark(rects, -0.4), { x: 10, y: 0, w: 56, h: 44, lit: 0, p: 0 });
  const mid = mixTrackMark(rects, 0.4);
  assert(Math.abs(mid.x - (10 * 0.6 + 68 * 0.4)) < 1e-6);
  assert(Math.abs(mid.w - (56 * 0.6 + 84 * 0.4)) < 1e-6);
  assert.equal(mid.lit, 0);
  const pastHalf = mixTrackMark(rects, 0.6);
  assert.equal(pastHalf.lit, 1);
  assert.deepEqual(mixTrackMark(rects, 4.2), { x: 154, y: 0, w: 72, h: 44, lit: 2, p: 2 });

  // 2. swipeTrack gesture harness.
  let isPhone = true;
  let isReduced = false;
  let dialogOpen = false;
  let docHidden = false;
  let shellSlide = "";
  let index = 1;
  let count = 4;
  let allowDir = () => true;
  const winListeners = new Map();
  const docListeners = new Map();
  const hostListeners = new Map();
  const add = (map) => (type, fn) => {
    if (!map.has(type)) map.set(type, new Set());
    map.get(type).add(fn);
  };
  const remove = (map) => (type, fn) => map.get(type)?.delete(fn);
  const fire = (map, type, event = {}) => {
    for (const fn of [...(map.get(type) || [])]) fn({ type, ...event });
  };
  const timers = [];
  const doc = {
    get hidden() { return docHidden; },
    querySelector: (sel) => (sel === "dialog[open]" && dialogOpen ? {} : null),
    addEventListener: add(docListeners),
    removeEventListener: remove(docListeners),
  };
  const win = {
    matchMedia: (q) => ({
      matches: q === "(max-width: 700px)" ? isPhone : q === "(prefers-reduced-motion: reduce)" ? isReduced : false,
    }),
    getComputedStyle: (el) => ({ overflowX: el._overflowX || "visible" }),
    setTimeout: (fn) => { timers.push(fn); return timers.length; },
    clearTimeout: (id) => { if (timers[id - 1]) timers[id - 1] = null; },
    addEventListener: add(winListeners),
    removeEventListener: remove(winListeners),
  };
  doc.defaultView = win;
  const shellEl = { get dataset() { return { slide: shellSlide }; } };
  let captured = null;
  const host = {
    offsetWidth: 375,
    ownerDocument: doc,
    getBoundingClientRect: () => ({ left: 0, top: 100, width: 375, height: 640 }),
    closest: (sel) => (sel === "#shell" ? shellEl : null),
    setPointerCapture: (id) => { captured = id; },
    releasePointerCapture: (id) => { if (captured === id) captured = null; },
    addEventListener: add(hostListeners),
    removeEventListener: remove(hostListeners),
  };
  const plainTarget = { nodeType: 1, closest: () => null, parentElement: host };
  const events = [];
  let lastDrag = null;
  const cleanup = swipeTrack(host, {
    getIndex: () => index,
    getCount: () => count,
    exclude: ".column-tabs, .composer-area",
    allowDir: (dx) => allowDir(dx),
    onDragStart: (i) => events.push(`start:${i}`),
    onDrag: (d) => { lastDrag = d; },
    onCommit: ({ step, from, to }) => events.push(`commit:${step}:${from}->${to}`),
    onSnap: (atOrigin) => events.push(`snap:${atOrigin}`),
    onCancel: () => events.push("cancel"),
    onStep: (step, to) => {
      index = to;
      events.push(`step:${step}->${to}`);
    },
  });

  const ptr = (type, x, y, at, extra = {}) =>
    fire(hostListeners, type, {
      pointerId: 7,
      pointerType: "touch",
      isPrimary: true,
      button: type === "pointermove" ? -1 : 0,
      clientX: x,
      clientY: y,
      timeStamp: at,
      target: plainTarget,
      ...extra,
    });

  // Non-interference: mouse, tablet (>700px), open dialog, #shell[data-slide="drag"], excluded strip, text field, and scrollable code block.
  ptr("pointerdown", 240, 300, 10, { pointerType: "mouse" });
  ptr("pointermove", 60, 300, 40, { pointerType: "mouse" });
  ptr("pointerup", 60, 300, 70, { pointerType: "mouse" });
  isPhone = false;
  ptr("pointerdown", 240, 300, 100);
  ptr("pointermove", 60, 300, 130);
  ptr("pointerup", 60, 300, 160);
  isPhone = true;
  dialogOpen = true;
  ptr("pointerdown", 240, 300, 200);
  ptr("pointermove", 60, 300, 230);
  ptr("pointerup", 60, 300, 260);
  dialogOpen = false;
  shellSlide = "drag";
  ptr("pointerdown", 240, 300, 300);
  ptr("pointermove", 60, 300, 330);
  ptr("pointerup", 60, 300, 360);
  shellSlide = "";
  const excluded = { nodeType: 1, closest: (s) => (s.includes(".column-tabs") ? {} : null), parentElement: host };
  ptr("pointerdown", 240, 300, 400, { target: excluded });
  ptr("pointermove", 60, 300, 430, { target: excluded });
  ptr("pointerup", 60, 300, 460, { target: excluded });
  const scroller = { nodeType: 1, scrollLeft: 0, scrollWidth: 600, clientWidth: 300, _overflowX: "auto", ownerDocument: doc, parentElement: host, closest: () => null };
  ptr("pointerdown", 240, 300, 500, { target: scroller });
  ptr("pointermove", 80, 300, 530, { target: scroller }); // dx < 0 while scroller can scroll right -> yields!
  ptr("pointerup", 80, 300, 560, { target: scroller });
  // Vertical scroll yields.
  ptr("pointerdown", 200, 300, 600);
  ptr("pointermove", 188, 260, 630);
  ptr("pointerup", 188, 200, 660);
  assert.deepEqual(events, []);
  assert.equal(lastDrag, null);

  // Once horizontal scroller is at left edge (scrollLeft === 0) and user drags RIGHT (dx > 0), scroller cannot scroll left so track takes it!
  ptr("pointerdown", 100, 300, 700, { target: scroller });
  ptr("pointermove", 230, 302, 760, { target: scroller }); // dx = +130 >= 90 -> commits index 1 -> 0
  assert(Math.abs(lastDrag.p - (1 - 130 / 375)) < 1e-4);
  ptr("pointerup", 230, 302, 780, { target: scroller });
  assert.deepEqual(events, ["start:1", "commit:-1:1->0", "step:-1->0"]);
  assert.equal(index, 0);

  // Clamping at first stop (index = 0, dx > 0 -> offset clamped to 0, p = 0, snaps at origin).
  events.length = 0;
  ptr("pointerdown", 120, 300, 900);
  ptr("pointermove", 240, 300, 950);
  assert.equal(lastDrag.offset, 0);
  assert.equal(lastDrag.p, 0);
  ptr("pointerup", 240, 300, 980);
  assert.deepEqual(events, ["start:0", "snap:true"]);
  assert.equal(index, 0);

  // Strict > 56 px distance release rule (compare.html#slice-9 literal parity):
  // <= 56 px snaps back even on a fast flick (e.g. -44 px over 30 ms, or exact -56 px), while >= 57 px commits!
  assert.equal(TRACK_FAR, 56);
  events.length = 0;
  ptr("pointerdown", 250, 300, 1000);
  ptr("pointermove", 206, 300, 1030); // dx = -44 fast flick -> still snaps back (< 56 px)!
  ptr("pointerup", 206, 300, 1032);
  assert.deepEqual(events, ["start:0", "snap:false"]);
  assert.equal(index, 0);
  let kbdPrevented = false;
  fire(hostListeners, "click", { detail: 0, preventDefault: () => { kbdPrevented = true; }, stopPropagation: () => {} });
  assert.equal(kbdPrevented, false);
  let ptrPrevented = false;
  fire(hostListeners, "click", { detail: 1, preventDefault: () => { ptrPrevented = true; }, stopPropagation: () => {} });
  assert.equal(ptrPrevented, true);

  events.length = 0;
  ptr("pointerdown", 250, 300, 1200);
  ptr("pointermove", 194, 301, 1240); // dx = -56 (exact boundary) -> snaps back (compare.html requires > 56)
  ptr("pointerup", 194, 301, 1260);
  assert.deepEqual(events, ["start:0", "snap:false"]);
  assert.equal(index, 0);

  events.length = 0;
  ptr("pointerdown", 250, 300, 1500);
  ptr("pointermove", 215, 301, 1600);
  ptr("pointermove", 193, 302, 1720); // dx = -57 (> 56 px, slow) -> commits 0 -> 1!
  ptr("pointerup", 193, 302, 1730);
  assert.deepEqual(events, ["start:0", "commit:1:0->1", "step:1->1"]);
  assert.equal(index, 1);

  // Mid-drag stop shrinkage / detail close: finish() re-reads live getCount()/getIndex() instead of stale press.count/press.index.
  events.length = 0;
  index = 0;
  count = 4;
  ptr("pointerdown", 260, 300, 2500);
  ptr("pointermove", 170, 300, 2540);
  count = 3; // e.g., Terminal tab greyed out while open
  ptr("pointerup", 170, 300, 2560);
  assert.deepEqual(events, ["start:0", "commit:1:0->1", "step:1->1"]);
  assert.equal(index, 1);

  events.length = 0;
  ptr("pointerdown", 260, 300, 2700);
  ptr("pointermove", 170, 300, 2740);
  count = 0; // e.g., detail closed mid-drag
  ptr("pointerup", 170, 300, 2760);
  assert.deepEqual(events, ["start:1", "cancel"]);
  count = 4;

  // Fallback TouchEvent without pointerdown (legacy touchstart + touchend) steps past 56px and clamps past last stop.
  index = 3;
  events.length = 0;
  fire(hostListeners, "touchstart", { touches: [{ identifier: 2, clientX: 240, clientY: 300, target: plainTarget }], timeStamp: 3000 });
  fire(hostListeners, "touchend", { touches: [], changedTouches: [{ identifier: 2, clientX: 100, clientY: 300 }], timeStamp: 3050 });
  assert.deepEqual(events, [], "no step past last stop");
  fire(hostListeners, "touchstart", { touches: [{ identifier: 2, clientX: 100, clientY: 300, target: plainTarget }], timeStamp: 3100 });
  fire(hostListeners, "touchend", { touches: [], changedTouches: [{ identifier: 2, clientX: 220, clientY: 304 }], timeStamp: 3150 });
  assert.deepEqual(events, ["step:-1->2"]);

  // Interrupts (pointercancel, multi-touch, blur, visibilitychange, and swipeBack claiming #shell[data-slide="drag"]) abort cleanly.
  for (const interrupt of [
    () => ptr("pointercancel", 150, 300, 4040),
    () => fire(hostListeners, "touchstart", { touches: [{}, {}] }),
    () => fire(winListeners, "blur"),
    () => { docHidden = true; fire(docListeners, "visibilitychange"); docHidden = false; },
    () => { shellSlide = "drag"; ptr("pointermove", 140, 300, 4040); shellSlide = ""; },
  ]) {
    events.length = 0;
    ptr("pointerdown", 250, 300, 4000);
    ptr("pointermove", 160, 300, 4025);
    interrupt();
    assert.deepEqual(events, ["start:2", "cancel"]);
    assert.equal(captured, null);
  }

  // Reduced motion skips drag/commit callbacks and steps instantaneously on release.
  events.length = 0;
  lastDrag = null;
  isReduced = true;
  ptr("pointerdown", 260, 300, 5000);
  ptr("pointermove", 100, 300, 5060);
  assert.deepEqual(events, []);
  assert.equal(lastDrag, null);
  ptr("pointerup", 100, 300, 5080);
  assert.deepEqual(events, ["step:1->3"]);

  cleanup();
});
