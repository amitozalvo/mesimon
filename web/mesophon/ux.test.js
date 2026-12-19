// Real browsers, controlled M1 wire replies. Crypto/relay acceptance remains in
// browser.test.js; this fixture exercises timing/failure states deterministically.
import { chromium, webkit } from "playwright";
import { runMatrix } from "./ux-matrix.mjs";
import assert from "node:assert/strict";
import http from "node:http";
import fs from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import zlib from "node:zlib";
import { execFileSync } from "node:child_process";
const root = path.dirname(fileURLToPath(import.meta.url));
// No network at all while set: every request's connection is dropped, as a
// phone with no signal sees it, service worker's requests included.
let networkDown = false;
// A release as the relay serves it (T-1864), while set: every file carries
// this build's Last-Modified and nothing else about caching, answers a
// revalidation with 304, and the page and transcript.js say which build
// they are; `worker`, when given, is the sw.js served; `noCache` adds the
// relay's `Cache-Control: no-cache`; `sha` is what `/version` names;
// `tree`, when given, is another build's files by name (`oldTree`), served in
// place of this checkout's.
let served = null;
// A file of the build being served: another build's own when `served.tree`
// holds it, else this checkout's.
const readServed = (name, encoding) => {
  const kept = served?.tree?.get(name);
  if (kept) return Promise.resolve(encoding ? kept.toString(encoding) : kept);
  return fs.readFile(path.join(root, name), encoding);
};
// What the relay's `/version` names (T-1866): the core commit its files come
// from. A release (`served`) names its own.
let relayBuild = { sha: "f1e2d3c4b5a6978877665544332211aabbccddee", version: "0.1.0-fixture" };
let versionAsks = 0;
const types = {
  html: "text/html",
  css: "text/css",
  js: "text/javascript",
  woff2: "font/woff2",
  webmanifest: "application/manifest+json",
  png: "image/png",
  wasm: "application/wasm",
};
const server = http.createServer(async (req, res) => {
  if (networkDown) {
    req.socket.destroy();
    return;
  }
  try {
    const name = new URL(req.url, "http://fixture").pathname.slice(1) || "index.html";
    if (name === "version") {
      versionAsks++;
      const build = served?.sha ? served : relayBuild;
      res.writeHead(200, { "Content-Type": "application/json", "Cache-Control": "no-store" });
      res.end(JSON.stringify({ core: { sha: build.sha, version: build.version || "0.1.0-fixture", dirty: build.dirty === true } }));
      return;
    }
    const match = /^(?:vendor\/|fonts\/|icons\/|pkg\/)?[a-z0-9._-]+\.(html|css|js|woff2|webmanifest|png|wasm)$/.exec(name);
    if (!match) {
      res.writeHead(404).end();
      return;
    }
    res.setHeader("Content-Type", types[match[1]]);
    if (served) {
      const since = Date.parse(req.headers["if-modified-since"] ?? "");
      if (since >= Math.floor(served.at / 1000) * 1000) {
        res.writeHead(304).end();
        return;
      }
      res.setHeader("Last-Modified", new Date(served.at).toUTCString());
      // The relay since T-1864's relay half: every file asked again before use.
      if (served.noCache) res.setHeader("Cache-Control", "no-cache");
      if (name === "sw.js" && served.worker) {
        res.end(served.worker);
        return;
      }
      if (name === "index.html") {
        const page = await readServed(name, "utf8");
        res.end(page.replace("<head>", `<head>\n    <meta name="fixture-build" content="${served.build}">`));
        return;
      }
      if (name === "transcript.js") {
        // Shown on the page, so the frame says which module is running.
        const mark = `globalThis.transcriptBuild = ${JSON.stringify(served.build)};
addEventListener("DOMContentLoaded", () => {
  const mark = document.createElement("div");
  mark.id = "fixture-build";
  mark.textContent = "transcript.js: build " + globalThis.transcriptBuild;
  Object.assign(mark.style, { position: "fixed", left: "8px", bottom: "8px", zIndex: 99, padding: "4px 8px", background: "#fff", color: "#000", font: "14px monospace" });
  document.body.append(mark);
});
`;
        res.end((await readServed(name, "utf8")) + "\n" + mark);
        return;
      }
    }
    // The fixture's crypto stands in for the generated Wasm glue, served as
    // the relay would serve the real one, so a service worker can keep it.
    if (name === "pkg/mesimon_web.js") res.end(fakeCrypto);
    else if (name === "pkg/mesimon_web_bg.wasm") res.end("wasm fixture");
    else res.end(await readServed(name));
  } catch {
    res.writeHead(404).end();
  }
});
let origin, output; // Set once in each cell process.
const fakeCrypto = `export default async function init() { if (window.walkBootGate) await window.walkBootGate; };
export class Browser {
  seed() { return 'test-seed'; } free() {}
  auth(credential) { return JSON.stringify({kind:'auth', credential: credential ?? null}); }
  pair() { return JSON.stringify({kind:'pair'}); }
  connect(pin) { return JSON.stringify({kind:'connect', board: JSON.parse(pin).board}); }
  accept() { return JSON.stringify({reply:{result:'ready',incarnation:window.fixture.incarnation,next:window.fixture.next,features:window.fixture.features}}); }
  packet(text) { return text; } open(text) { return text; }
  mail(pin, body) { return JSON.stringify({ id: crypto.randomUUID(), body: JSON.parse(body) }); }
  receipt(pin, receipt) {
    const r = JSON.parse(receipt);
    if (!r.sealed) throw new Error('not the host');
    return JSON.stringify(r.answer);
  }
  shelf(pin, item) {
    const r = JSON.parse(item);
    if (!r.sealed) throw new Error('not the host');
    return JSON.stringify(r.body);
  }
}`;
function fixture() {
  const state = (window.fixture = {
    next: 1,
    features: ["permission", "dialog", "awareness", "create", "mailbox", "write_operations_v1"],
    incarnation: "incarnation-a",
    prompts: [],
    requests: [],
    uploads: {},
    holdUploads: false,
    heldUploads: [],
    creates: [],
    answers: {},
    disposition: "submitted",
    createDisposition: "created",
    // A start (T-498): answered `starting` and the agent put on the ticket,
    // `rejected`, or held unanswered; `run` makes its receipt `started`.
    starts: [],
    startCommands: [],
    startDisposition: "starting",
    // Keys into an agent's pane and resumes (T-1208), as the host took them.
    keys: [],
    keysRefusal: "",
    // While set, a `keys` answer waits in `heldKeys` until released.
    holdKeys: false,
    heldKeys: [],
    resumes: [],
    // Requests the host could not parse: the socket closed under them.
    dropped: [],
    resumeRefusal: "",
    // The card edits (T-530): applied and answered `edited`, `rejected`
    // with `editRefusal`, or held unanswered.
    edits: [],
    editDisposition: "edited",
    editRefusal: "worktree unmerged — merge before DONE",
    // The host away; kept across a reload (T-698), as an away host stays away.
    refuse: localStorage.getItem("fixture-refuse") === "1",
    sockets: [],
    // What the host left at the relay for this browser (T-698), and how
    // often the page asked for it.
    shelf: JSON.parse(localStorage.getItem("fixture-shelf") || "[]"),
    peeks: 0,
    // The relay's mailbox, kept across reloads the way a relay would be.
    mail: JSON.parse(localStorage.getItem("fixture-mail") || "{}"),
    deposits: [],
    mailRefusal: "",
    relayDown: localStorage.getItem("fixture-relay-down") === "1",
    // How many of the next sockets the relay fails to open (T-706).
    relayMisses: 0,
    // The credential each authentication carried, and the ones the relay no
    // longer knows (T-852: its database was reset), kept across reloads.
    auths: [],
    forgotten: JSON.parse(localStorage.getItem("fixture-forgotten") || "[]"),
    forget(credential) {
      this.forgotten.push(credential);
      localStorage.setItem("fixture-forgotten", JSON.stringify(this.forgotten));
    },
    // A registration mints a credential no earlier one had.
    register() {
      const n = Number(localStorage.getItem("fixture-registrations") || 0) + 1;
      localStorage.setItem("fixture-registrations", String(n));
      return `fixture-${n}`;
    },
    saveMail() {
      localStorage.setItem("fixture-mail", JSON.stringify(this.mail));
    },
    channel() {
      return this.sockets.filter((s) => s.channel).at(-1);
    },
    mailboxes() {
      return this.sockets.filter((s) => s.mailbox && s.readyState === 1);
    },
    // The host files what waits, as it does when it comes back.
    collect() {
      for (const [id, m] of Object.entries(this.mail)) if (!m.answer) this.file(id, m);
      this.saveMail();
    },
    file(id, m) {
      const body = m.envelope.body;
      // A note's letter (T-532) is written to the note, not filed.
      if (body.kind === "note") {
        this.noteWrites.push(body);
        m.answer = this.writeNote(body);
        m.sent = true;
        for (const socket of this.mailboxes())
          socket.message({ kind: "receipt", board: "board-a", receipt: { id, sealed: true, answer: m.answer } });
        return;
      }
      // Words for an agent (T-881): queued on its ticket, as the host's
      // queued ask, or refused where no awake agent can take them.
      if (body.kind === "prompt") {
        this.mailedPrompts.push(body);
        const t = this.tickets.find((x) => x.id === body.ticket);
        if (t?.agent && t.agent.session !== body.session)
          m.answer = { result: "rejected", message: "the ticket has another agent now: read the words again before sending" };
        else if (t?.agent && t.agent.state !== "sleeping") {
          t.queued = body.text;
          m.answer = { result: "delivery", status: "queued" };
        } else m.answer = { result: "rejected", message: "the agent was asleep: wake it with these words" };
        m.sent = true;
        for (const socket of this.mailboxes())
          socket.message({ kind: "receipt", board: "board-a", receipt: { id, sealed: true, answer: m.answer } });
        return;
      }
      const n = Object.values(this.mail).filter((x) => x.answer && x.answer.result === "created").length + 1;
      const ticket = { id: `mailed-${n}`, key: `T-${199 + n}`, title: body.title, column: body.column || "TODO", agent: null };
      this.tickets.push(ticket);
      m.answer = { result: "created", ticket: ticket.id, key: ticket.key, column: ticket.column };
      m.sent = true;
      const receipt = { id, sealed: true, answer: m.answer };
      for (const socket of this.mailboxes()) socket.message({ kind: "receipt", board: "board-a", receipt });
    },
    // A ticket's notes (T-532), by ticket id, each with its body; what the
    // page wrote, and what it told an agent.
    notes: {},
    noteWrites: [],
    told: [],
    mailedPrompts: [],
    noteRow(n) {
      return { id: n.id, name: n.name, by: n.by, at: n.at, rev: n.rev,
        ...(n.opens ? { opens: n.opens } : {}), ...(n.proposed ? { proposed: true } : {}) };
    },
    stampNotes() {
      for (const t of this.tickets) {
        const list = this.notes[t.id] || [];
        t.notes = list.length;
        t.noted = list.map((n) => `${n.id}.${n.rev}`).join(",");
      }
    },
    // The host's write_note: a stale revision is answered with the note.
    writeNote(r, by = "My browser") {
      const list = (this.notes[r.ticket] ||= []);
      const note = r.note && list.find((n) => n.id === r.note);
      const blank = !r.text.trim();
      if (r.note && !note)
        return blank ? { result: "note_written", ticket: r.ticket, rev: 0 } : { result: "rejected", message: "the note is gone" };
      if (note && r.rev !== undefined && r.rev !== note.rev)
        return { result: "note_stale", ticket: r.ticket, note: this.noteRow(note) };
      if (note && blank) {
        list.splice(list.indexOf(note), 1);
        this.stampNotes();
        return { result: "note_written", ticket: r.ticket, rev: 0 };
      }
      let target = note;
      if (!target) list.push((target = { id: `note-${Date.now()}-${list.length}`, rev: 0 }));
      const name = r.text.split("\n").map((l) => l.replace(/^#+\s*/, "").trim()).find(Boolean) || "";
      Object.assign(target, { name, by, at: Date.now(), rev: target.rev + 1, text: r.text });
      this.stampNotes();
      return { result: "note_written", ticket: r.ticket, note: target.id, rev: target.rev };
    },
    lines: Array.from(
      { length: 50 },
      (_, i) =>
        i === 10
          ? "─".repeat(132)
          : `line ${String(i).padStart(2, "0")} · actual-sized periodic output <script>never execute</script>`,
    ),
    tickets: Array.from({ length: 36 }, (_, i) => ({
      id: `ticket-${i}`,
      key: `T-${i}`,
      title:
        i === 0
          ? "Make remote control comfortable to use"
          : i === 2
            ? "A very long title ".repeat(15)
            : `Agent task ${i}`,
      column: i % 2 ? "TODO" : "IN PROGRESS",
      agent:
        i === 3
          ? null
          : {
              session: `session-${i}`,
              provider: i % 2 ? "codex" : "claude",
              state: i === 1 ? "needs attention" : i === 4 ? "idle" : "working",
              promptable: true,
            },
    })),
    // A transcript as the host reads it (T-626): rows oldest first, `at`
    // ten bytes apart, eight to a page; held asks wait for `releaseTranscript`.
    transcript: [],
    // The crown's acts on the ticket (T-1264), sent whole with each page;
    // undefined is an older host's page, which carries none.
    acts: undefined,
    // The person's delivered answers (T-1610), sent whole with each page.
    handAnswers: undefined,
    conversation: "conversation-a",
    transcriptAsks: [],
    transcriptHold: false,
    heldTranscript: [],
    transcriptPage(r) {
      const end = this.transcript.length ? this.transcript.at(-1).at + 10 : 0;
      const top = r.before ?? end;
      const floor = r.conversation === this.conversation && r.after != null && r.after <= top ? r.after : 0;
      const within = this.transcript.filter((row) => row.at < top && row.at >= floor);
      const rows = within.slice(-8);
      const from = within.length > 8 ? rows[0].at : floor;
      return { result: "transcript", conversation: this.conversation, rows, from, end: top,
        ...(from > 0 ? { next_before: from } : {}), ...(this.acts ? { acts: this.acts } : {}),
        ...(this.handAnswers ? { answers: this.handAnswers } : {}) };
    },
    releaseTranscript() {
      for (const release of this.heldTranscript.splice(0)) release();
    },
    // A second computer of the board's seat (T-1618), unset in every flow
    // but the cluster's: { board, device, name, up, tickets, requests }.
    peer: undefined,
    seat() {
      const p = this.peer;
      return p ? {
        team_board: "7".repeat(32), host_device: "a".repeat(32), host_name: "MacBook",
        peer_hosts: [{ device: p.device, display_name: p.name, online: p.up,
          tickets: p.tickets.filter((t) => t.agent).map((t) => t.id),
          control_board: p.board, grant: "9".repeat(32), host_sign: "b".repeat(64), host_kex: "c".repeat(64) }],
      } : {};
    },
    // The other computer's board: the same tickets, its own agents.
    peerSnapshot() {
      const p = this.peer;
      return { ...this.snapshot(), team_board: "7".repeat(32), host_device: p.device, host_name: p.name, peer_hosts: [],
        tickets: [...this.tickets.map((t) => ({ ...t, agent: null })), ...p.tickets] };
    },
    peerSockets() {
      return this.sockets.filter((s) => s.peerChannel && s.readyState === 1);
    },
    snapshot() {
      return {
        ...this.seat(),
        result: "board",
        title: "Mesimon",
        columns: ["TODO", "IN PROGRESS", "DONE"],
        // The seat's tickets are on each computer; their agents are not.
        tickets: this.peer ? [...this.tickets, ...this.peer.tickets.map((t) => ({ ...t, agent: null }))] : this.tickets,
        ...(this.archived?.length ? { archived: this.archived } : {}),
        ...(this.omitted ? { omitted: this.omitted } : {}),
        ...(this.closedColumns ? { closed_columns: this.closedColumns } : {}),
        ...(typeof this.hasCrownDocs === "boolean" ? { has_crown_docs: this.hasCrownDocs } : {}),
        ...(this.readOnly ? { read_only: true } : {}),
        ...(this.contentOnly ? { content_only: true } : {}),
        default_column: "TODO",
        column_descriptions: { TODO: "for work that can and should be done soon" },
        allowed_tags: [
          { group: 1, name: "BUG", tint: 0 },
          { group: 1, name: "FEATURE", tint: 6 },
          { group: 2, name: "QUESTION", tint: 9 },
        ],
      };
    },
    reply(reply, id = 0) {
      this.channel().message({ kind: "packet", id, reply });
    },
    // The host puts the agent on the ticket, then it takes its first prompt.
    begin(ticketId, command) {
      const ticket = this.tickets.find((t) => t.id === ticketId);
      ticket.agent = { session: `started-${command}`, provider: "claude", state: "starting", promptable: true };
      this.answers[command] = { result: "delivery", status: "starting" };
      this.update();
    },
    run(ticketId) {
      const ticket = this.tickets.find((t) => t.id === ticketId);
      ticket.agent.state = "working";
      this.answers[Number(ticket.agent.session.slice("started-".length))] = { result: "delivery", status: "started" };
      this.update();
    },
    update() {
      this.reply(this.snapshot());
    },
    // The tickets the host archived (T-737), each with where it stood.
    inArchive: [],
    // The host's rename, move, tag, workspace or archive, as the daemon
    // applies it.
    applyEdit(request) {
      if (request.op === "archive" && request.restore) {
        const gone = this.inArchive.findIndex((s) => s.ticket.id === request.ticket);
        if (gone >= 0) this.tickets.splice(this.inArchive[gone].at, 0, this.inArchive.splice(gone, 1)[0].ticket);
        return;
      }
      const at = this.tickets.findIndex((t) => t.id === request.ticket);
      const ticket = this.tickets[at];
      if (request.op === "archive") this.inArchive.push({ at, ticket: this.tickets.splice(at, 1)[0] });
      if (request.op === "rename") ticket.title = request.title;
      // A person's lower (T-1468): the hand closes in place, the card counts the rest.
      if (request.op === "lower_hand_by_id") {
        const hand = ticket.agent?.hands?.find((h) => h.id === request.hand && !h.closed_by);
        if (hand) Object.assign(hand, { closed_by: "person", closed_ms: Date.now() });
        const open = (ticket.agent?.hands || []).filter((h) => !h.closed_by);
        ticket.hand = open.length ? { reason: open[0].reason, more: open.length - 1 + (ticket.handElsewhere || 0) } : undefined;
      }
      if (request.op === "park") ticket.agent = { ...ticket.agent, state: "sleeping" };
      if (request.op === "crown")
        for (const t of this.tickets) t.crown = request.on ? t.id === request.ticket : !!t.crown && t.id !== request.ticket;
      if (request.op === "workspace")
        ticket.workspace = request.worktree
          ? { kind: "worktree", open: true, state: "planned" }
          : { kind: "shared", open: true };
      if (request.op === "tag") {
        const tags = (ticket.tags || []).filter((t) => t.group !== request.group);
        const tag = this.snapshot().allowed_tags.find((t) => t.group === request.group && t.name === request.name);
        if (tag) tags.push(tag);
        ticket.tags = tags.sort((a, b) => a.group - b.group);
      }
      if (request.op === "move") {
        this.tickets.splice(at, 1);
        ticket.column = request.column;
        let to = request.before ? this.tickets.findIndex((t) => t.id === request.before && t.column === ticket.column) : -1;
        if (to < 0) to = this.tickets.findLastIndex((t) => t.column === ticket.column) + 1 || this.tickets.length;
        this.tickets.splice(to, 0, ticket);
      }
    },
  });
  class Socket {
    static OPEN = 1;
    constructor() {
      this.readyState = 0;
      state.sockets.push(this);
      setTimeout(() => {
        // Playwright's setOffline cannot block a simulated WebSocket. The
        // immediate retry must meet the same outage as the real browser.
        if (!navigator.onLine || state.relayDown || state.relayMisses > 0) {
          if (navigator.onLine && !state.relayDown) state.relayMisses--;
          this.readyState = 3;
          this.onclose?.();
          return;
        }
        this.readyState = 1;
        this.onopen?.();
      }, 0);
    }
    message(wire) {
      if (this.readyState === 1)
        this.onmessage?.({ data: JSON.stringify(wire) });
    }
    send(text) {
      const wire = JSON.parse(text);
      queueMicrotask(() => {
        if (wire.kind === "auth") {
          state.auths.push(wire.credential);
          // A credential the relay does not know is refused, and the socket
          // closed (T-852); a registration is answered with a new one.
          if (wire.credential && state.forgotten.includes(wire.credential)) {
            this.message({ kind: "error", code: "denied" });
            this.close();
          } else
            this.message({ kind: "authenticated", credential: wire.credential || state.register() });
        }
        // The seat's other computer (T-1618): its own channel, its own board.
        else if (wire.kind === "connect" && state.peer && wire.board === state.peer.board) {
          if (!state.peer.up) this.message({ kind: "error", code: "unavailable" });
          else {
            this.peerChannel = true;
            this.message({ kind: "welcome", welcome: { board: state.peer.board } });
          }
        }
        // The relay's generic answer while the host is away.
        else if (wire.kind === "connect" && state.refuse)
          this.message({ kind: "error", code: "unavailable" }); else if (["pair", "connect"].includes(wire.kind)) {
          this.channel = true;
          this.message({ kind: "welcome", welcome: { board: "board-a", grant: "fixture-grant" } });
        } else if (wire.kind === "peek") {
          this.mailbox = true;
          state.peeks++;
          this.message({ kind: "shelf", board: wire.board, items: state.shelf, last: true });
        } else if (["deposit", "withdraw", "sync"].includes(wire.kind)) {
          this.mailbox = true;
          if (wire.kind === "deposit") {
            const { envelope } = wire;
            state.deposits.push(envelope.body);
            if (state.mailRefusal) {
              this.message({ kind: "refused", id: envelope.id, code: state.mailRefusal });
              return;
            }
            const m = (state.mail[envelope.id] ||= { envelope });
            this.message({ kind: "deposited", id: envelope.id });
            if (m.answer) this.message({ kind: "receipt", board: "board-a", receipt: { id: envelope.id, sealed: true, answer: m.answer } });
            else if (!state.refuse) state.file(envelope.id, m);
            state.saveMail();
          } else if (wire.kind === "withdraw") {
            const m = state.mail[wire.id];
            const removed = !!m && !m.sent && !m.answer;
            if (removed) delete state.mail[wire.id];
            state.saveMail();
            this.message({ kind: "withdrawn", id: wire.id, removed });
          } else {
            const items = wire.ids.map((id) => {
              const m = state.mail[id];
              return !m
                ? { id, stage: "gone" }
                : m.answer
                  ? { id, stage: "answered", receipt: { id, sealed: true, answer: m.answer } }
                  : { id, stage: m.sent ? "sent" : "waiting" };
            });
            this.message({ kind: "mailbox", board: wire.board, items });
          }
        } else if (this.peerChannel) {
          const { id, request } = wire;
          const p = state.peer;
          p.requests.push(request);
          const answer = (reply) => this.message({ kind: "packet", id, reply });
          if (request.op === "snapshot") answer(state.peerSnapshot());
          else if (request.op === "transcript") answer({ result: "transcript", conversation: "studio", rows: [], from: 0, end: 0 });
          else if (request.op === "preview") answer({ result: "preview", lines: ["studio screen"], cols: 80 });
          else if (request.op === "prompt") answer({ result: "delivery", status: "submitted" });
          else if (request.op === "start") {
            answer({ result: "delivery", status: "starting" });
            const t = state.tickets.find((x) => x.id === request.ticket);
            p.tickets.push({ ...t, agent: { session: `studio-${id}`, provider: "claude", state: "working", promptable: true } });
            state.tickets.splice(state.tickets.indexOf(t), 1);
            for (const s of state.peerSockets()) s.message({ kind: "packet", id: 0, reply: state.peerSnapshot() });
            state.update();
          } else if (request.op === "status") answer({ result: "delivery", status: "started" });
          else if (request.op === "foreground") answer({ result: "delivery", status: "observed" });
        } else {
          const { id, request } = wire;
          state.next = id + 1;
          state.requests.push(request);
          const answer = (reply) => {
            state.answers[id] = reply;
            this.message({ kind: "packet", id, reply });
          };
          if (state.holdAll) return;
          if (request.op === "foreground") answer({ result: "delivery", status: "observed" });
          if (request.op === "permission") answer({ result: "delivery", status: "decision_sent" });
          if (request.op === "dialog") answer(state.dialogReply || { result: "delivery", status: "input_sent" });
          if (request.op === "snapshot")
            answer(state.refuseBoard ? { result: "rejected", message: state.refuseBoard } : state.snapshot());
          if (request.op === "ticket_detail") {
            const reply = () => answer(state.refuseDetail ? { result: "rejected", message: "detail too large" }
              : { result: "ticket_detail", ticket: state.ticketDetails?.[request.ticket] });
            if (state.holdTicketDetail) state.releaseTicketDetail = reply;
            else reply();
          }
          if (request.op === "preview")
            answer({ result: "preview", lines: state.lines, cols: 132 });
          if (request.op === "transcript") {
            state.transcriptAsks.push(request);
            const reply = () => answer(state.transcriptPage(request));
            if (state.transcriptHold || (state.holdOlder && request.before != null)) state.heldTranscript.push(reply);
            else reply();
          }
          if (request.op === "prompt") {
            state.prompts.push(request);
            if (state.disposition === "disconnect") this.close();
            else if (state.disposition === "rejected")
              answer({
                result: "rejected",
                message: "Session is no longer promptable",
              });
            else if (state.disposition === "hold") state.releasePrompt = status => answer({ result: "delivery", status });
            else {
              if (state.disposition === "queued")
                state.tickets.find((t) => t.id === request.ticket).queued =
                  request.text;
              answer({ result: "delivery", status: state.disposition,
                ...(state.replaced ? { replaced: state.replaced } : {}) });
            }
          }
          if (["send_now", "take_back"].includes(request.op)) {
            const ticket = state.tickets.find(
              (t) =>
                t.id === request.ticket && t.agent?.session === request.session,
            );
            if (ticket?.queue?.entry != null && request.entry !== ticket.queue.entry)
              answer({ result: "rejected", message: "the queued words changed" });
            else if (ticket?.queued == null)
              answer({
                result: "rejected",
                message: "nothing queued on this session",
              });
            else {
              const text = ticket.queued;
              ticket.queued = null;
              if (request.op === "send_now")
                answer({ result: "delivery", status: "submitted" });
              else if (state.holdTakeBack)
                state.releaseTakeBack = () =>
                  answer({ result: "taken_back", text });
              else answer({ result: "taken_back", text });
            }
          }
          if (request.op === "create") {
            state.creates.push(request);
            const created = () => {
              const n = state.creates.length;
              const ticket = { id: `new-${n}`, key: `T-${99 + n}`, title: request.title,
                column: request.column || "TODO", agent: null };
              state.tickets.push(ticket);
              return { result: "created", ticket: ticket.id, key: ticket.key, column: ticket.column };
            };
            if (state.createDisposition === "rejected")
              answer({ result: "rejected", message: "no such column: GONE" });
            else if (state.createDisposition === "disconnect") {
              // The host filed it; only the answer is lost with the socket.
              state.answers[id] = created();
              this.close();
            } else if (state.createDisposition !== "hold") answer(created());
          }
          if (request.op === "start") {
            state.starts.push(request);
            state.startCommands.push(id);
            if (state.startDisposition === "rejected")
              answer({ result: "rejected", message: "this ticket already has an agent" });
            else if (state.startDisposition !== "hold") {
              answer({ result: "delivery", status: "starting" });
              state.begin(request.ticket, id);
            }
          }
          if (request.op === "keys") {
            state.keys.push(request);
            const reply = state.keysRefusal ? { result: "rejected", message: state.keysRefusal } : { result: "edited", ticket: request.ticket };
            if (state.holdKeys) state.heldKeys.push(() => answer(reply));
            else answer(reply);
          }
          if (request.op === "resume") {
            // As strict as the host (T-1218): its `Request` denies unknown
            // fields, and a command it cannot parse drops the browser.
            const known = ["op", "ticket", "session", "prompt", "tier", "uploads"];
            const text = (k) => !(k in request) || typeof request[k] === "string";
            const parses = Object.keys(request).every((k) => known.includes(k)) &&
              typeof request.ticket === "string" && typeof request.session === "string" && text("prompt") && text("tier") &&
              (!("uploads" in request) || (Array.isArray(request.uploads) && request.uploads.every((u) => typeof u === "string")));
            if (!parses) {
              state.dropped.push(request);
              this.close();
              return;
            }
            state.resumes.push(request);
            if (state.holdResume) return;
            if (state.resumeRefusal) {
              answer({ result: "rejected", message: state.resumeRefusal });
              return;
            }
            answer({ result: "delivery", status: "starting" });
            // Its session takes the turn at once: the next `status` says so.
            state.answers[id] = { result: "delivery", status: "started" };
            const ticket = state.tickets.find((t) => t.id === request.ticket);
            const stopped = ticket.stopped || ticket.agent;
            ticket.stopped = undefined;
            ticket.agent = { session: stopped.session, provider: stopped.provider, state: "starting", promptable: true };
            state.update();
          }
          if (["rename", "move", "tag", "workspace", "archive", "park", "crown", "lower_hand_by_id"].includes(request.op)) {
            state.edits.push(request);
            if (state.editDisposition === "rejected") answer({ result: "rejected", message: state.editRefusal });
            else if (state.editDisposition !== "hold") {
              state.applyEdit(request);
              answer({ result: "edited", ticket: request.ticket });
            }
          }
          // A crown's setup proposal (T-1573 S4): read, never applied.
          if (request.op === "review_hand") {
            const hand = state.tickets[0].person_hands.find(h => h.id === request.hand);
            answer({ result: "hand_detail", hand: hand.id, revision: hand.revision, review: hand.review,
              options: [], ...state.reviewDetails });
          }
          if (request.op === "reply_hand") {
            (state.handWrites ||= []).push(request);
            const hand = state.tickets[0].person_hands.find(h => h.id === request.input.id);
            const settle = () => {
              const cancel = request.input.kind === "cancel";
              Object.assign(hand, { status: cancel ? "cancelled" : "queued", closed_by: cancel ? "person" : undefined,
                waits: false, actions: [], review: undefined, action: "", option: request.input.kind === "resend" ? hand.option : request.input.text });
              answer({ result: "hand_decision", hand: hand.id, operation: request.operation, summary: hand });
              state.update();
            };
            if (state.holdForge) state.settleForge = settle;
            else settle();
          }
          if (request.op === "hand_detail") {
            (state.detailReads ||= []).push(request.hand);
            const hand=state.tickets.find(t=>t.id===request.ticket)?.person_hands.find(h=>h.id===request.hand);
            if (request.hand_answers_v2 && state.handDetails) {
              const detail = state.handDetails[hand.id];
              answer(hand.actions?.length && detail
                ? {result:"hand_detail",hand:hand.id,revision:hand.revision ?? 0,options:[],...detail}
                : {result:"hand_state",summary:hand});
              return;
            }
            answer({result:"hand_detail",hand:hand.id,revision:hand.revision,options:state.decisionOptions,
              recommend:state.decisionOptions[0],why:"QA adds a second reader."});
          }
          if (request.op === "answer_hand") {
            (state.handWrites ||= []).push(request);
            const input = request.input;
            const ticket = state.tickets.find(t => t.id === request.ticket);
            const hand = ticket.person_hands.find(h => h.id === input.id);
            // The seat can disappear after hand_detail. The paired writer
            // refuses an action outside its allowlist before resolving it.
            if (state.loseCrownSeat) {
              ticket.agent = null;
              for (const h of ticket.person_hands) Object.assign(h, {action:"", actions:[]});
              answer({result:"rejected", message:"Answer on the board"});
              state.update();
              return;
            }
            if (input.text === "/review") {
              answer({result:"rejected", message:"These words would run a provider command. Edit the answer before sending."});
              return;
            }
            const settle = () => {
              const ack = input.kind === "acknowledge";
              Object.assign(hand, {status:ack ? "acknowledged" : "queued", waits:false, actions:[], action:"",
                revision:(hand.revision ?? 0)+1, option:ack ? undefined : input.text, note:input.note,
                closed_by:ack ? "person" : undefined});
              answer({result:"hand_decision",hand:hand.id,operation:request.operation,receipt:{status:hand.status},summary:hand});
              state.update();
            };
            if (state.holdHand === input.id) state.settleHand = settle;
            else settle();
          }
          if (request.op === "answer_decision") {
            (state.decisionWrites ||= []).push(request);
            const hand=state.tickets.find(t=>t.id===request.ticket).person_hands.find(h=>h.id===request.hand);
            const settle = () => {
              Object.assign(hand,{status:"queued",waits:false,action:"",revision:hand.revision+1,option:request.option,note:request.note});
              answer({ result: "hand_decision", hand: hand.id, operation: request.operation, receipt: { status: "queued" }, summary: hand });
              state.update();
            };
            if (state.holdHand === hand.id) state.settleHand = settle;
            else settle();
          }
          if (request.op === "proposal") {
            (state.proposalReads ||= []).push(request);
            if (state.handleProposalOp?.(request, answer)) return;
            const sheet = state.proposals?.[request.hand];
            answer(sheet ? { result: "proposal", ticket: request.ticket, hand: request.hand, revision: 1, sheet }
              : { result: "rejected", message: "no open proposal has that id" });
          }
          if (["proposal_diff", "proposal_skips", "apply_proposal", "reject_proposal", "undo_proposal", "dismiss_proposal"].includes(request.op)) {
            if (state.handleProposalOp?.(request, answer)) return;
            answer({ result: "rejected", message: "unsupported proposal op" });
          }
          if (request.op === "notes") {
            const list = state.notes[request.ticket] || [];
            const crownDocs = (state.crownDocs?.[request.ticket] || []).map((n) => state.noteRow(n));
            answer({ result: "notes", ticket: request.ticket, notes: list.map((n) => state.noteRow(n)),
              ...(crownDocs.length ? { crown_docs: crownDocs } : {}),
              ...(list[0] ? { description: list[0].text } : {}) });
          }
          if (request.op === "note") {
            const n = [...(state.crownDocs?.[request.ticket] || []), ...(state.notes[request.ticket] || [])]
              .find((x) => x.id === request.note);
            answer(n ? { result: "note", ticket: request.ticket, note: state.noteRow(n), text: n.text }
              : { result: "rejected", message: "the note is gone" });
          }
          if (request.op === "write_note") {
            state.noteWrites.push(request);
            answer(state.writeNote(request));
          }
          // The host's upload (T-629): pieces in order, each answered
          // with the upload it belongs to; held while `holdUploads`, each
          // answer waiting in `heldUploads` (T-1312).
          if (request.op === "upload") {
            const id = request.upload || `pic-${Object.keys(state.uploads).length}`;
            if (request.restart && state.uploads[request.restart]) state.uploads[request.restart].discarded = true;
            const u = (state.uploads[id] ||= { bytes: 0, pieces: 0, complete: false });
            const reply = (body) => (state.holdUploads ? state.heldUploads.push(() => answer(body)) : answer(body));
            if (state.interruptFile && request.file && request.offset > 0) {
              state.interruptFile = false;
              state.channel().close();
            } else if (request.offset !== u.bytes || u.complete)
              reply({ result: "rejected", message: "attachment upload offset mismatch" });
            else {
              Object.assign(u, { bytes: u.bytes + atob(request.data).length, pieces: u.pieces + 1, complete: request.complete,
                ticket: request.ticket, file: request.file, last: request.data });
              reply({ result: "uploaded", upload: id });
            }
          }
          if (request.op === "tell_agent") {
            state.told.push(request);
            answer({ result: "delivery", status: "submitted" });
          }
          if (request.op === "status")
            answer(
              state.receipt
                ? { result: "delivery", status: state.receipt }
                : state.answers[request.command] || {
                    result: "delivery",
                    status: "unknown",
                  },
            );
        }
      });
    }
    close() {
      if (this.readyState === 3) return;
      this.readyState = 3;
      queueMicrotask(() => this.onclose?.());
    }
  }
  window.WebSocket = Socket;
}
// Poll until the page says yes. `page.evaluate` awaits a promise the
// predicate returns; `waitForFunction` does not (a pending Promise is
// truthy), which made every "until it is on disk" wait a no-op (T-497). A
// poll that throws, or that a reload cut short, is a no for now.
// A PNG of noise, which no encoder shrinks: a picture several upload
// pieces long once the page has made it its own PNG again.
function noisePng(width, height) {
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type), data]);
    const out = Buffer.alloc(12 + data.length);
    out.writeUInt32BE(data.length, 0);
    body.copy(out, 4);
    out.writeUInt32BE(zlib.crc32(body), 8 + data.length);
    return out;
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(width, 0);
  head.writeUInt32BE(height, 4);
  head.set([8, 2, 0, 0, 0], 8);
  const rows = Buffer.alloc((width * 3 + 1) * height);
  let seed = 7;
  for (let i = 0; i < rows.length; i++) rows[i] = i % (width * 3 + 1) === 0 ? 0 : (seed = (Math.imul(seed, 1103515245) + 12345) >>> 0) >>> 24;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", head),
    chunk("IDAT", zlib.deflateSync(rows)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

// A view by its button: the one on screen, else the sidebar's own. Sent
// has no way in on a narrow screen (T-1208), so the suite reaches it through
// the sidebar's button, which such a screen does not draw.
async function pressMode(page, name) {
  const press = page.locator(`button[data-mode="${name}"]`).locator("visible=true");
  if (await press.count()) return press.click();
  await page.evaluate((name) => document.querySelector(`.side-nav button[data-mode="${name}"]`).click(), name);
}

async function until(page, fn, arg, timeout = 30000) {
  const deadline = Date.now() + timeout;
  let last;
  for (;;) {
    try {
      if (await page.evaluate(fn, arg)) return;
    } catch (error) {
      last = error;
    }
    if (Date.now() > deadline)
      throw new Error(`timed out waiting for ${String(fn).slice(0, 160)}${last ? `: ${last.message}` : ""}`);
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
}

// A finger's swipe as the mouse spells it (T-628): press in the middle,
// slide, let go.
async function swipe(page, locator, dx, dy = 0) {
  const box = await locator.boundingBox();
  const x = box.x + box.width / 2;
  const y = box.y + box.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + dx, y + dy, { steps: 8 });
  await page.mouse.up();
}

// The same swipe as a touchscreen sends it (T-708), in Chromium alone: the
// mouse's never meets `touch-action`, which decides whether the browser
// takes the drag for a pan and cancels the page's pointer. Says whether it
// did.
async function touchSwipe(page, locator, dx) {
  const box = await locator.boundingBox();
  const x = box.x + box.width / 2;
  const y = box.y + Math.min(box.height / 2, 40);
  await page.evaluate(() => {
    window.cancelled = false;
    addEventListener("pointercancel", () => (window.cancelled = true), { capture: true, once: true });
  });
  const cdp = await page.context().newCDPSession(page);
  const touch = (type, at) =>
    cdp.send("Input.dispatchTouchEvent", { type, touchPoints: type === "touchEnd" ? [] : [{ x: at, y }] });
  await touch("touchStart", x);
  for (let i = 1; i <= 8; i++) {
    await touch("touchMove", x + (dx * i) / 8);
    await new Promise((resolve) => setTimeout(resolve, 16));
  }
  await touch("touchEnd", x + dx);
  await cdp.detach();
  return page.evaluate(() => window.cancelled);
}

// Tickets from this browser (T-497): the sheet and Sent over a host that
// keeps mail, live and away; the clock while this browser is offline; a
// reload with tickets on their way; unsend and edit; a forged receipt; a
// refused deposit; an older host's create op; revocation.
async function ticketFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const sheet = page.locator("#new-ticket-sheet");
  const mode = (name) => pressMode(page, name);
  const openSheet = () => page.locator(size === "desktop" ? "#new-ticket" : "#new-ticket-fab").click();
  const connected = () =>
    until(page, () => document.querySelector("#connection").textContent === "Connected");
  const status = (name) => page.locator(`.sent-item[data-status="${name}"]`);
  const count = (name, n) =>
    until(page, ([name, n]) => document.querySelectorAll(`.sent-item[data-status="${name}"]`).length === n, [name, n]);
  const overview = async () => {
    if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
  };
  const shot = (name) =>
    page.screenshot({ path: path.join(output, `${engineName}-${size}-${name}.png`) });
  const theme = (name) =>
    page.evaluate((name) => {
      document.querySelector(`.theme-tile[data-theme-id="${name}"]`).click();
    }, name);
  const quick = async (title) => {
    await page.locator("#quick-title").fill(title);
    await page.locator("#quick-send").click();
  };
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();

    // Live, with a host that keeps mail: sealed, handed to the relay, and
    // answered by the host's own receipt, so two ticks at once.
    if (size === "phone") await page.waitForTimeout(510); // New ticket replaces Connect here.
    await openSheet();
    await sheet.waitFor({ state: "visible" });
    assert.equal(await page.evaluate(() => document.activeElement.id), "new-title");
    assert.equal(await sheet.locator(".compose-dest").count(), 0, "one board, live: nothing to say about where it lands");
    assert(await page.locator("#send-ticket").isDisabled());
    await page.locator("#new-title").fill("Phone ticket <b>stays text</b>");
    await page.locator("#new-description").fill("Line one\nLine two");
    await sheet.getByRole("radio", { name: "IN PROGRESS", exact: true }).check();
    assert(!(await sheet.locator(".field-note").isVisible().catch(() => false)));
    await sheet.getByRole("radio", { name: "TODO", exact: true }).check();
    assert.match(await sheet.locator(".field-note").textContent(), /done soon/);
    for (const name of ["BUG", "FEATURE", "QUESTION"])
      await sheet.getByRole("button", { name, exact: true }).click();
    assert.deepEqual(await sheet.locator(".tag-chip[aria-pressed=true]").allTextContents(), ["FEATURE", "QUESTION"]);
    if (size === "phone") {
      const short = await sheet.evaluate((node) =>
        [...node.querySelectorAll("button, input, textarea")]
          .filter((n) => n.getClientRects().length && n.type !== "radio" && n.getBoundingClientRect().height < 44)
          .map((n) => n.id || n.textContent),
      );
      assert.deepEqual(short, []);
    }
    for (const name of ["graphite", "chalk"]) {
      await theme(name);
      await shot(`sheet-${name}`);
    }
    await theme("graphite");
    await page.locator("#send-ticket").click();
    await sheet.waitFor({ state: "hidden" });
    await until(page, () => document.querySelector("#toast").textContent.includes("Landed as T-200 in TODO"));
    const sealed = await page.evaluate(() => fixture.deposits.at(-1));
    assert.equal(typeof sealed.written_at, "number");
    delete sealed.written_at;
    assert.deepEqual(sealed, {
      title: "Phone ticket <b>stays text</b>",
      description: "Line one\nLine two",
      column: "TODO",
      tags: [
        { group: 1, name: "FEATURE" },
        { group: 2, name: "QUESTION" },
      ],
    });
    assert.equal(await page.evaluate(() => fixture.creates.length), 0, "a mailbox host needs no create op");
    await mode("sent");
    await count("landed", 1);
    assert.match(await status("landed").first().textContent(), /Landed as T-200 in TODO/);
    assert.equal(await page.locator(".sent-feed b").count(), 0);
    // Picked up at the desk (T-497): the host's board says so, and the
    // ticks turn teal, with when and how.
    assert.equal(await page.locator(".sent-item[data-picked]").count(), 0);
    await page.evaluate(() => {
      fixture.tickets.find((t) => t.id === "mailed-1").picked = { by: "desk", at: Date.now() };
      fixture.update();
    });
    await page.locator('.sent-item[data-picked="desk"]').waitFor();
    assert.match(await page.locator('.sent-item[data-picked="desk"]').textContent(), /Opened at your desk · \d/);
    assert.equal(await page.locator('.sent-item[data-picked="desk"] .sent-tick .tick-picked').count(), 1);
    await shot("sent-picked");
    // The board's own card opens the ticket (T-645, T-665): no separate Open.
    assert.doesNotMatch(await status("landed").first().textContent(), /\bOpen\b/);
    await status("landed").first().locator('.ticket.card[data-id="mailed-1"]').click();
    await until(page, () => document.querySelector("#detail .selection-key")?.textContent === "T-200");
    await overview();
    await mode("board");
    if (size === "phone") await page.locator('.column-tab[data-column="TODO"]').click();
    await page.locator('.ticket[data-id="mailed-1"] .from-here').waitFor();
    if (size !== "phone") {
      await page.locator('.add-to-column[data-column="DONE"]').click();
      await sheet.waitFor({ state: "visible" });
      assert(await sheet.locator('input[name="new-column"][value="DONE"]').isChecked());
      await sheet.getByRole("button", { name: "Cancel", exact: true }).click();
      await sheet.waitFor({ state: "hidden" });
      // T-1476: a column whose `Filed here` is off offers no new ticket,
      // and the sheet lists only the columns that take one.
      await page.evaluate(() => {
        fixture.closedColumns = ["IN PROGRESS"];
        fixture.update();
      });
      await until(page, () => !document.querySelector('.add-to-column[data-column="IN PROGRESS"]'));
      await page.locator('.add-to-column[data-column="DONE"]').click();
      await sheet.waitFor({ state: "visible" });
      assert.deepEqual(await sheet.locator('input[name="new-column"]').evaluateAll((all) => all.map((n) => n.value)), ["TODO", "DONE"]);
      await sheet.getByRole("button", { name: "Cancel", exact: true }).click();
      await sheet.waitFor({ state: "hidden" });
      await page.evaluate(() => {
        fixture.closedColumns = undefined;
        fixture.update();
      });
    }
    await mode("sent");
    // A landed ticket is the board's card (T-665): the column it is in now
    // and its agent, not where it was sent.
    const landedCard = page.locator('.sent-item[data-where="board"] .ticket.card[data-id="mailed-1"]');
    await page.evaluate(() => {
      const t = fixture.tickets.find((t) => t.id === "mailed-1");
      t.column = "DONE";
      t.agent = { session: "mailed-agent", provider: "claude", state: "working", promptable: true };
      fixture.update();
    });
    await until(page, () =>
      /DONE/.test(document.querySelector('.sent-item .ticket.card[data-id="mailed-1"] .ticket-meta')?.textContent || ""));
    assert.equal(await landedCard.locator(".spin").count(), 1);
    assert.match(await status("landed").first().textContent(), /Landed as T-200 in TODO/);
    await shot("sent-live-card");
    // Archived, it stays in Sent and says so, and opens nothing.
    await page.evaluate(() => {
      const at = fixture.tickets.findIndex((t) => t.id === "mailed-1");
      const [t] = fixture.tickets.splice(at, 1);
      fixture.parked = { ...t, column: "TODO", agent: null };
      fixture.archived = [{ ...t, agent: null }];
      fixture.update();
    });
    const archived = page.locator('.sent-item[data-where="archived"]');
    await archived.locator('.card-archived[data-id="mailed-1"]').waitFor();
    assert.match(await archived.locator(".ticket-meta").textContent(), /Archived/);
    assert.doesNotMatch(await archived.textContent(), /working/);
    assert.equal(await archived.locator("button").count(), 0);
    await shot("sent-archived");
    // Gone from both, it keeps the words it was sent with.
    await page.evaluate(() => {
      fixture.archived = [];
      fixture.update();
    });
    const gone = page.locator('.sent-item[data-where="gone"]');
    await gone.waitFor();
    assert.match(await gone.textContent(), /Phone ticket <b>stays text<\/b>.*no longer on the board/s);
    await page.evaluate(() => {
      fixture.tickets.push(fixture.parked);
      fixture.update();
    });
    await landedCard.waitFor();
    await page.locator("#quick-column").selectOption("IN PROGRESS");
    await page.locator("#quick-title").fill("Quick one");
    await page.locator("#quick-title").press("Enter");
    await count("landed", 2);
    assert.equal(await page.evaluate(() => fixture.deposits.at(-1).column), "IN PROGRESS");
    assert.equal(await page.locator("#quick-title").inputValue(), "");

    // The terminal away: a ticket still goes, sealed, and waits at the relay
    // with one tick, where it can be taken back or edited.
    await page.evaluate(() => {
      fixture.refuse = true;
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#shell").dataset.link === "asleep");
    // The retry loop holds one line and a spinner through a refused retry,
    // never a "Disconnected" between attempts (T-639).
    const strip = await page.evaluate(
      () =>
        new Promise((done) => {
          const seen = new Set();
          const sample = setInterval(() => {
            const line = document.querySelector("#connection");
            seen.add(`${line.textContent}|${line.className}`);
          }, 50);
          setTimeout(() => (clearInterval(sample), done([...seen])), 3600);
        }),
    );
    // The relay answers and the terminal does not: the line says so (T-1219),
    // to a screen reader; the pill alone draws how the link stands (T-1656).
    assert.deepEqual(strip, ["Terminal away · waiting for mesimon|sr-only"]);
    assert.notEqual(await page.locator("#link-pill .pill-word").textContent(), "Live");
    await page.locator("#quick-more").click();
    await sheet.waitFor({ state: "visible" });
    assert.match(await sheet.locator(".compose-dest").textContent(), /waits at the relay/);
    await page.locator("#new-title").fill("Written while away");
    assert(!(await page.locator("#send-ticket").isDisabled()));
    await page.locator("#send-ticket").click();
    await sheet.waitFor({ state: "hidden" });
    await count("relay", 1);
    assert.match(await status("relay").first().textContent(), /Sealed at the relay/);
    await quick("Take this back");
    await quick("Edit this one");
    await count("relay", 3);
    await page.waitForTimeout(510);
    await status("relay").filter({ hasText: "Take this back" }).getByRole("button", { name: "Unsend" }).click();
    await page.locator(".sent-gone").filter({ hasText: "Take this back" }).waitFor();
    assert.equal(await page.evaluate(() => Object.values(fixture.mail).some((m) => m.envelope.body.title === "Take this back")), false);
    await status("relay").filter({ hasText: "Edit this one" }).getByRole("button", { name: "Edit" }).click();
    await sheet.waitFor({ state: "visible" });
    assert.equal(await sheet.locator("#new-ticket-heading").textContent(), "Edit ticket");
    assert.equal(await page.locator("#new-title").inputValue(), "Edit this one");
    await page.locator("#new-title").fill("Edited while away");
    await page.locator("#send-ticket").click();
    await sheet.waitFor({ state: "hidden" });
    await count("relay", 2);
    assert.equal(await page.locator(".sent-gone").filter({ hasText: "Edit this one" }).count(), 0, "an edit replaces");
    for (const name of ["graphite", "chalk"]) {
      await theme(name);
      await shot(`sent-away-${name}`);
    }
    await theme("graphite");
    // Now and the board show what is on its way, as the same ghost card.
    await mode("agents");
    await page.locator(".ticket.card.ghost").first().waitFor();
    assert.equal(await page.locator(".ticket.card.ghost").count(), 2);
    await mode("board");
    // Both went to IN PROGRESS: the bar keeps the column the last one used.
    if (size === "phone") await page.locator('.column-tab[data-column="IN PROGRESS"]').click();
    assert.equal(await page.locator(".ticket.card.ghost").count(), 2);
    await shot("board-ghosts");
    // A ghost is a narrow screen's one way into Sent (T-1208), where its
    // ticket is taken back or edited; no tab is the open one over it.
    if (size !== "desktop") {
      await page.locator(".ticket.card.ghost").first().click();
      await count("relay", 2);
      assert.equal(await page.locator("#list-title").textContent(), "Sent");
      assert.equal(await page.locator('#modes .mode[aria-pressed="true"]').count(), 0);
      await mode("board");
    }
    // A receipt the relay forges does not count: only the host's seal does.
    await page.evaluate(() => {
      const [id] = Object.keys(fixture.mail).filter((id) => !fixture.mail[id].answer);
      for (const socket of fixture.mailboxes())
        socket.message({ kind: "receipt", board: "board-a", receipt: { id, sealed: false, answer: { result: "created", ticket: "forged", key: "T-666", column: "TODO" } } });
    });
    await mode("sent");
    await count("relay", 2);
    assert.equal(await page.locator(".sent-feed").textContent().then((t) => t.includes("T-666")), false);

    // A reload keeps what is on its way; the relay still has it.
    await page.reload();
    if (size === "phone") await overview();
    await mode("sent");
    await count("relay", 2);
    assert.match(await page.locator(".sent-feed").textContent(), /Phone ticket <b>stays text<\/b>/);
    assert.doesNotMatch(await page.locator(".sent-feed").textContent(), /Line one/, "a landed ticket's words are not kept");
    await page.locator('.sent-item[data-picked="desk"]').waitFor();

    // The terminal back: it files what waited, and the ticks turn to two.
    await page.evaluate(() => {
      fixture.refuse = false;
      fixture.collect();
    });
    await count("landed", 4);
    await count("relay", 0);
    await connected();

    // This browser offline: the ticket stays here, a clock, until it is back.
    await context.setOffline(true);
    await page.evaluate(() => {
      for (const socket of fixture.sockets) socket.close();
    });
    await until(page, () => document.querySelector("#shell").dataset.link === "nonet");
    await page.locator("#quick-more").click();
    await sheet.waitFor({ state: "visible" });
    assert.match(await sheet.locator(".compose-dest").textContent(), /stays in this browser/);
    await page.locator("#new-title").fill("Written with no signal");
    await page.locator("#send-ticket").click();
    await sheet.waitFor({ state: "hidden" });
    await count("local", 1);
    assert.match(await status("local").first().textContent(), /In this browser/);
    await context.setOffline(false);
    await count("landed", 5);
    await connected();

    // One attempt that fails is a network still waking (T-706): the pill
    // says connecting through it, and never that the relay is unreachable.
    await page.evaluate(() => {
      window.seenLinks = new Set();
      const shell = document.querySelector("#shell");
      new MutationObserver(() => window.seenLinks.add(shell.dataset.link)).observe(shell, { attributeFilter: ["data-link"] });
      fixture.relayMisses = 1;
      fixture.channel().close();
    });
    await until(page, () => fixture.relayMisses === 0);
    await connected();
    assert.deepEqual(await page.evaluate(() => [...window.seenLinks].sort()), ["connecting", "live"]);

    // The relay unreachable, across a reload: the sealed ticket waits in
    // this browser and goes out when the relay answers.
    await page.evaluate(() => {
      localStorage.setItem("fixture-relay-down", "1");
      fixture.relayDown = true;
      for (const socket of fixture.sockets) socket.close();
    });
    await until(page, () => document.querySelector("#shell").dataset.link === "relay");
    await page.locator("#quick-more").click();
    await sheet.waitFor({ state: "visible" });
    assert.match(await sheet.locator(".compose-dest").textContent(), /relay is out of reach/);
    await page.locator("#new-title").fill("Written with the relay away");
    await page.locator("#send-ticket").click();
    await sheet.waitFor({ state: "hidden" });
    await count("local", 1);
    // Reload once it is on disk, as a person would, never mid-write.
    await until(
      page,
      () =>
        new Promise((resolve) => {
          const open = indexedDB.open("mesophon", 1);
          open.onsuccess = () => {
            const get = open.result.transaction("device").objectStore("device").get("sent:board-a");
            get.onsuccess = () =>
              resolve((get.result?.items || []).some((i) => i.status === "local" && i.envelope));
          };
        }),
    );
    await page.reload();
    if (size === "phone") await overview();
    await mode("sent");
    await count("local", 1);
    await page.evaluate(() => {
      localStorage.removeItem("fixture-relay-down");
      fixture.relayDown = false;
    });
    await count("landed", 6);
    await connected();

    // The relay refuses: the words come back to the sheet.
    await page.evaluate(() => {
      fixture.mailRefusal = "capacity";
    });
    await quick("Refused one");
    await count("rejected", 1);
    assert.match(await status("rejected").textContent(), /too many tickets are waiting at the relay/);
    await page.evaluate(() => {
      fixture.mailRefusal = "";
    });
    // A refused send stays in the Inbox's Waiting until dismissed (T-1600),
    // its words copyable, and Find reaches Sent on a phone.
    await mode("agents");
    await page.locator(".stuck").waitFor();
    assert.equal(await page.locator(".stuck").count(), 1);
    assert.match(await page.locator(".stuck").textContent(), /Refused one/);
    await page.locator(".stuck-copy").click();
    await until(page, () => /Copied|Could not copy/.test(document.querySelector("#toast")?.textContent || ""));
    if (size === "phone") {
      await mode("find");
      await page.locator("#find-sent").click();
      await page.locator(".sent-feed").waitFor();
    } else await mode("sent");
    await status("rejected").getByRole("button", { name: "Edit and send again" }).click();
    await sheet.waitFor({ state: "visible" });
    assert.equal(await page.locator("#new-title").inputValue(), "Refused one");
    await page.waitForTimeout(510);
    await page.locator("#send-ticket").click();
    await count("landed", 7);
    await count("rejected", 0);
    await mode("agents");
    assert.equal(await page.locator(".stuck").count(), 0, "a landed send leaves Waiting");
    await mode("sent");
    await page.evaluate(() => {
      fixture.mailRefusal = "capacity";
    });
    await quick("Dismiss me");
    await count("rejected", 1);
    await page.evaluate(() => {
      fixture.mailRefusal = "";
    });
    await mode("agents");
    await page.locator(".stuck-dismiss").click();
    await until(page, () => !document.querySelector(".stuck"));
    await mode("sent");
    await count("rejected", 0);

    // An older host, live, without the mailbox: the create op answers, and
    // a lost answer is recovered by its receipt, never sent again.
    await page.evaluate(() => {
      fixture.features = ["permission", "dialog", "awareness", "create"];
      fixture.channel().close();
    });
    await connected();
    await quick("Through the create op");
    await count("landed", 8);
    assert.equal(await page.evaluate(() => fixture.creates.at(-1).title), "Through the create op");
    await page.evaluate(() => {
      fixture.createDisposition = "disconnect";
    });
    await quick("Answer lost");
    await connected();
    await count("landed", 9);
    assert.equal(await page.evaluate(() => fixture.creates.filter((c) => c.title === "Answer lost").length), 1);
    await page.evaluate(() => {
      fixture.createDisposition = "created";
    });
    // Away, the older host keeps nothing for later: the sheet says so.
    await page.evaluate(() => {
      fixture.refuse = true;
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#shell").dataset.link === "asleep");
    await page.locator("#quick-more").click();
    await sheet.waitFor({ state: "visible" });
    assert.match(await sheet.locator(".compose-dest").textContent(), /kept no tickets for later/);
    await page.locator("#new-title").fill("Nowhere to go");
    assert(await page.locator("#send-ticket").isDisabled());
    await page.keyboard.press("Escape");
    await sheet.waitFor({ state: "hidden" });
    await page.evaluate(() => {
      fixture.refuse = false;
      fixture.features = ["permission", "dialog", "awareness", "create", "mailbox"];
    });
    await connected();

    if (size === "phone") {
      // A keyboard-sized viewport keeps the sheet's Send reachable.
      await page.setViewportSize({ width: 390, height: 500 });
      await page.locator("#quick-more").click();
      await sheet.waitFor({ state: "visible" });
      const send = await sheet.locator(".compose-send-top").boundingBox();
      assert(send.y >= 0 && send.y + send.height <= 500);
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
      await page.keyboard.press("Escape");
      await sheet.waitFor({ state: "hidden" });
      await page.setViewportSize(viewport);
    }

    // Revocation forgets what this browser sent.
    await page.evaluate(() => fixture.reply({ result: "revoked" }));
    await until(page, () => document.querySelector("#connection").textContent.includes("Access revoked"));
    const stored = await page.evaluate(
      () =>
        new Promise((resolve) => {
          const open = indexedDB.open("mesophon", 1);
          open.onsuccess = () => {
            const get = open.result.transaction("device").objectStore("device").get("sent:board-a");
            get.onsuccess = () => resolve(get.result ?? null);
          };
        }),
    );
    assert.equal(stored, null);
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: sheet, mailbox live and away, unsend, edit, forged receipt, reload, offline clock, refusal, older host, revocation passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-tickets-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// Starting an agent from here (T-498, T-510): from the ticket page alone,
// through a sheet that asks for the first prompt; a clock while the host
// starts one and two ticks once it runs; a parked agent woken with words; a
// refusal; a lost answer asked after, never sent again; the terminal away;
// an older host, which offers none. Then the board picker under the brand.
// Notes on the ticket page (T-532): the description under the title, a note
// read and walked, an edit saved through the mailbox with Tell, a stale save
// and Save mine, a new note and its delete, the description's own sheet, an
// edit written while the terminal is away, and the notes read kept for then.
async function notesFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    if (localStorage.getItem("fixture-notes")) {
      window.fixture.notes = JSON.parse(localStorage.getItem("fixture-notes"));
    } else {
      const hour = 3_600_000;
      window.fixture.notes = {
        "ticket-0": [
          { id: "desc-0", name: "Make it comfortable", by: "you", at: Date.now() - 2 * hour, rev: 1,
            text: "# Make it comfortable\n\nThe page should read well on a phone.\n\n- one\n- two\n- three\n\n```\n<script>never</script>\n```" },
          { id: "plan-0", name: "Plan: retry the train", by: "agent", at: Date.now() - 14 * 60000, rev: 2,
            text: "# Plan: retry the train\n\n1. Re-read the tip.\n2. Requeue.\n\n![shot](mesimon-attachment:01J)" },
        ],
      };
    }
    window.fixture.features.push("notes", "pictures", "filed_pictures");
    window.fixture.stampNotes();
    addEventListener("beforeunload", () => localStorage.setItem("fixture-notes", JSON.stringify(window.fixture.notes)));
  });
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const toast = (text) => until(page, (text) => document.querySelector("#toast").textContent.includes(text), text);
  const sheet = page.locator("#note-sheet");
  // The notes are panes beside the transcript (T-701): `pane` is the one
  // shown, the bar's right end goes to the next and its left end back,
  // and `at` is where the bar says the page is.
  const pane = page.locator('.pane-note[aria-hidden="false"] .note-pane');
  // The pane shown (T-1208): the transcript under the Chat tab, a note
  // under Notes, where the bar walks the notes.
  const paneAt = () => page.evaluate(() => document.querySelector("#detail .pane-track")?.style.getPropertyValue("--pane"));
  const at = (n) => until(page, (n) => document.querySelector("#detail .pane-track")?.style.getPropertyValue("--pane") === String(n), n);
  // From the transcript the Notes tab is the list (T-1208), whose first row
  // opens the description, or with one note that note (T-1306); from a
  // note the bar goes to the next.
  const next = async () => {
    if ((await paneAt()) !== "0") return page.locator("#pane-next").click();
    const one = (await page.locator("#tab-notes .tab-count").textContent()) === "1";
    await page.locator("#tab-notes").click();
    if (!one) await page.locator("#notes-list .note-row").first().click();
  };
  const back = () => page.locator("#pane-name").click();
  const named = async () => ((await paneAt()) === "0" ? "Transcript" : page.locator("#pane-name").textContent());
  // Back to the transcript, then right until the pane named `text` is shown.
  const goTo = async (text) => {
    for (let i = 0; i < 8 && (await paneAt()) !== "0"; i++) await back();
    for (let i = 0; i < 8 && !(await named()).includes(text); i++) await next();
    assert.match(await named(), new RegExp(text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  };
  const shot = (name) =>
    page.screenshot({ path: path.join(output, `${engineName}-${size}-${name}.png`) });
  const open = async (id) => {
    if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
    await page.locator(`.ticket[data-id="${id}"]`).click();
  };
  const save = async (text) => {
    await sheet.waitFor({ state: "visible" });
    await page.locator("#note-text").fill(text);
    await page.locator("#save-note").click();
    await sheet.waitFor({ state: "hidden" });
  };
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await open("ticket-0");

    // The transcript first while an agent works, the bar counting the notes
    // to its right; a swipe reaches the description, whole, and nothing in
    // a body becomes markup.
    await page.locator("#ticket-tabs").waitFor();
    await at(0);
    assert.equal(await named(), "Transcript");
    assert.match(await page.locator("#tab-notes").textContent(), /Notes2/);
    // The Notes tab is the list (T-1208): a row a note, its name, who wrote
    // it and its first words, the desk's picture marks counted; no message
    // box under it. A Summary's boxes lead it, and a press ticks one in the
    // note's own text, on the revision this page read.
    await page.locator("#tab-notes").click();
    await page.locator("#notes-list").waitFor();
    assert.equal(await page.locator("#tab-notes").getAttribute("aria-selected"), "true");
    assert.deepEqual(await page.locator("#notes-list .note-row b").allTextContents(), ["Description", "Plan: retry the train"]);
    await until(page, () => /read well on a phone/.test(document.querySelector("#notes-list .note-row")?.textContent || ""));
    await until(page, () => /1 picture/.test(document.querySelectorAll("#notes-list .note-row")[1]?.textContent || ""));
    assert.equal(await page.locator("#notes-list script").count(), 0);
    assert.equal(await page.locator("#prompt").count(), 0, "the list has no message box");
    assert.equal(await page.locator("#summary-card").count(), 0, "no Summary, no card");
    const plain = await page.evaluate(() => {
      const note = fixture.notes["ticket-0"][1];
      const was = fixture.notes["ticket-0"].map((n) => ({ ...n }));
      note.text += "\n\n## Summary\n- [x] Re-read the tip\n- [ ] Requeue it\n";
      // Long words everywhere a row has them: nothing may push the page sideways.
      note.name = "A note whose name runs far past the width of any phone that will ever show it";
      fixture.notes["ticket-0"][0].text += "\n\n## Summary\n- [ ] " + "A box whose words run on past the width of the phone and wrap to a second line ".repeat(2) + "\n";
      note.rev += 1;
      fixture.notes["ticket-0"][0].rev += 1;
      fixture.stampNotes();
      fixture.update();
      return was;
    });
    await page.locator("#summary-card").waitFor();
    await until(page, () => document.querySelector(".summary-count")?.textContent === "1/3");
    assert.deepEqual(await page.locator(".summary-box").evaluateAll((all) => all.slice(-2).map((n) => [n.textContent.trim(), n.getAttribute("aria-checked")])),
      [["Re-read the tip", "true"], ["Requeue it", "false"]]);
    // The list is as wide as the page: a long box wraps, a long name ends in
    // an ellipsis, and no row lies over the next.
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), "the page does not scroll sideways");
    assert.deepEqual(await page.evaluate(() => {
      const view = document.querySelector("#notes");
      const wide = [...view.querySelectorAll("*")].filter((n) => n.getBoundingClientRect().right > view.getBoundingClientRect().right + 0.5).map((n) => n.className);
      const texts = [...view.querySelectorAll(".summary-text")].map((n) => n.getBoundingClientRect());
      const over = texts.filter((r, i) => i > 0 && r.top < texts[i - 1].bottom - 0.5).length;
      return { sideways: view.scrollWidth > view.clientWidth, wide, over };
    }), { sideways: false, wide: [], over: 0 });
    if (size === "phone")
      assert.deepEqual(await page.locator(".summary-box, .note-row, #list-add-note").evaluateAll((all) =>
        all.filter((n) => n.getBoundingClientRect().height < 44).map((n) => n.textContent)), []);
    await shot("notes-list");
    await page.locator(".summary-box").nth(2).click();
    await until(page, () => /- \[x\] Requeue it/.test(fixture.notes["ticket-0"][1].text));
    await until(page, () => document.querySelector(".summary-count")?.textContent === "2/3");
    const ticked = await page.evaluate(() => fixture.noteWrites.at(-1));
    assert.deepEqual([ticked.note, ticked.text.includes("- [x] Re-read the tip\n- [x] Requeue it\n")], ["plan-0", true]);
    await page.evaluate((was) => {
      fixture.notes["ticket-0"].forEach((note, i) => Object.assign(note, was[i]));
      fixture.noteWrites.length = 0;
      fixture.stampNotes();
      fixture.update();
    }, plain);
    await page.locator("#summary-card").waitFor({ state: "detached" });
    await page.locator("#tab-chat, #tab-terminal").first().click();
    await at(0);
    await swipe(page, page.locator(".panes"), -200);
    await at(1);
    assert.match(await named(), /Description/);
    await until(page, () => /read well on a phone/.test(document.querySelector('.pane-note[aria-hidden="false"]').textContent));
    assert.equal(await pane.locator("script").count(), 0);
    assert.match(await page.locator("#pane-next").textContent(), /1\/2/);
    assert.match(await pane.locator(".note-pane-meta").textContent(), /you · 2h/);
    if (size === "phone") {
      const short = await page.locator("#detail").evaluate((node) =>
        [...node.querySelectorAll("button")]
          .filter((n) => n.getClientRects().length && n.getBoundingClientRect().height < 44 && !n.closest(".pane-bar"))
          .map((n) => n.id || n.textContent),
      );
      assert.deepEqual(short, []);
    }
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await shot("notes-ticket");

    // The note after it, walked by the bar, and back again; a swipe the
    // other way returns too.
    await next();
    await at(2);
    assert.match(await named(), /Note · Plan: retry the train/);
    await until(page, () => /Re-read the tip/.test(document.querySelector('.pane-note[aria-hidden="false"]').textContent));
    assert.match(await pane.locator(".markdown-picture").textContent(), /open it at your desk/);
    assert.match(await pane.locator(".note-pane-meta").textContent(), /agent · 14m/);
    assert.match(await page.locator("#pane-next").textContent(), /2\/2/);
    assert(await page.locator("#pane-next").isDisabled(), "the last note");
    await back();
    await at(1);
    await swipe(page, page.locator(".panes"), 200);
    await at(0);
    assert.equal(await named(), "Transcript");
    await goTo("Plan: retry the train");
    await at(2);
    await shot("notes-reader");

    // Edited and saved through the mailbox, with the revision it opened;
    // the agent awake on the ticket can be told.
    await page.locator("#edit-note").click();
    await sheet.waitFor({ state: "visible" });
    assert.match(await page.locator("#note-text").inputValue(), /Re-read the tip/);
    assert.equal(await page.locator("#note-heading").textContent(), "Edit note · T-0");
    await shot("notes-sheet");
    await save("# Plan: retry the train\n\n1. Re-read the tip first.");
    await toast("Saved");
    const sent = await page.evaluate(() => fixture.noteWrites.at(-1));
    assert.deepEqual([sent.kind, sent.note, sent.rev], ["note", "plan-0", 2]);
    await page.waitForTimeout(510);
    await page.locator("#toast-action").click();
    await until(page, () => fixture.told.length === 1);
    assert.deepEqual(await page.evaluate(() => fixture.told[0]), { op: "tell_agent", ticket: "ticket-0", note: "plan-0" });
    await until(page, () => /tip first/.test(document.querySelector('.pane-note[aria-hidden="false"] .markdown').textContent));

    // Changed at the terminal while the sheet was open: refused as stale,
    // the words kept, and Save mine writes them over.
    await page.locator("#edit-note").click();
    await sheet.waitFor({ state: "visible" });
    await page.evaluate(() => {
      const note = fixture.notes["ticket-0"][1];
      Object.assign(note, { rev: note.rev + 1, text: "# Plan: retry the train\n\nTheirs.", by: "agent" });
      fixture.stampNotes();
    });
    await save("# Plan: retry the train\n\nMine.");
    await toast("Not saved: agent changed it");
    await pane.locator(".note-strip-conflict").waitFor();
    assert.match(await pane.locator(".markdown").textContent(), /Mine\./);
    await page.waitForTimeout(510);
    await page.locator("#save-mine").click();
    await toast("Saved");
    assert.match(await page.evaluate(() => fixture.notes["ticket-0"][1].text), /Mine\./);
    await pane.locator(".note-strip-conflict").waitFor({ state: "detached" });

    // A new note is the last pane, shown once it lands; then deleted, and
    // the delete asks once more.
    await page.locator("#add-note").click();
    assert.equal(await page.locator("#note-heading").textContent(), "New note · T-0");
    await save("Second thoughts\n\nmore");
    await toast("Saved");
    await until(page, () => /Second thoughts/.test(document.querySelector("#pane-name").textContent));
    await at(3);
    assert.match(await page.locator("#pane-next").textContent(), /3\/3/);
    await page.locator("#edit-note").click();
    await sheet.waitFor({ state: "visible" });
    const del = page.locator("#delete-note");
    await del.scrollIntoViewIfNeeded();
    const box = await del.boundingBox();
    const repeat = async () => {
      const x = box.x + box.width / 2, y = box.y + box.height / 2;
      assert(await del.evaluate((el, [x,y]) => el.contains(document.elementFromPoint(x,y)), [x,y]));
      await page.mouse.click(x,y);
    };
    await repeat();
    assert.match(await page.locator("#delete-note").textContent(), /Delete for good/);
    await page.waitForTimeout(100);
    await repeat();
    assert(await del.isVisible(), "a double tap on Delete leaves the confirmation open");
    assert.equal(await page.evaluate(() => fixture.notes["ticket-0"].length), 3);
    await page.waitForTimeout(510);
    await page.locator("#delete-note").click();
    await sheet.waitFor({ state: "hidden" });
    await toast("Deleted");
    // A short drag puts the toast back; a swipe sends it off before its time.
    await swipe(page, page.locator(".toast-body"), 6);
    assert.equal(await page.locator(".toast-body").evaluate((el) => el.style.translate), "");
    await swipe(page, page.locator(".toast-body"), -160);
    await until(page, () => !document.querySelector(".toast-body"), undefined, 1500);
    await until(page, () => document.querySelectorAll(".pane-note").length === 2);
    assert.equal(await page.evaluate(() => fixture.notes["ticket-0"].length), 2);

    // The description's own sheet has no delete.
    await goTo("Description");
    await page.locator("#edit-note").click();
    await sheet.waitFor({ state: "visible" });
    assert.equal(await page.locator("#note-heading").textContent(), "Description · T-0");
    assert.equal(await page.locator("#delete-note").count(), 0);
    await sheet.getByRole("button", { name: "Cancel" }).click();
    await sheet.waitFor({ state: "hidden" });

    // More notes are more panes, in the host's order, and the bar counts
    // them; one gone takes its pane with it.
    await page.evaluate(() => {
      const hour = 3_600_000;
      fixture.notes["ticket-0"].push(
        { id: "old-1", name: "Older thoughts", by: "you", at: Date.now() - 3 * hour, rev: 1, text: "# Older thoughts" },
        { id: "old-2", name: "Oldest thoughts", by: "agent", at: Date.now() - 4 * hour, rev: 1, text: "# Oldest thoughts" },
      );
      fixture.stampNotes();
    });
    await until(page, () => document.querySelectorAll(".pane-note").length === 4);
    assert.match(await page.locator("#pane-next").textContent(), /1\/4/);
    await goTo("Oldest thoughts");
    await at(4);
    await until(page, () => /Oldest thoughts/.test(document.querySelector('.pane-note[aria-hidden="false"] .markdown')?.textContent));
    await shot("notes-all");
    await page.evaluate(() => {
      fixture.notes["ticket-0"].splice(2);
      fixture.stampNotes();
    });
    await until(page, () => document.querySelectorAll(".pane-note").length === 2);
    await at(2);

    // A picture in a new note (T-629): picked, named [Image #1] in the
    // words, shown as a thumbnail; a second one removed again; then sent
    // in pieces over the live channel ahead of the note that links it.
    await page.locator("#add-note").click();
    await sheet.waitFor({ state: "visible" });
    await page.locator("#note-text").fill("Screenshot of the bug\n\n");
    const png = noisePng(240, 160);
    await page.locator("#note-picture").setInputFiles({ name: "shot.png", mimeType: "image/png", buffer: png });
    await sheet.locator(".note-pic").first().waitFor();
    assert.match(await page.locator("#note-text").inputValue(), /^Screenshot of the bug\n\n\[Image #1\]$/);
    await page.locator("#note-picture").setInputFiles({ name: "two.png", mimeType: "image/png", buffer: png });
    await until(page, () => document.querySelectorAll("#note-sheet .note-pic").length === 2);
    assert.match(await page.locator("#note-text").inputValue(), /\[Image #1\] \[Image #2\]$/);
    await shot("notes-picture");
    await page.getByRole("button", { name: "Remove Image #2" }).click();
    await until(page, () => document.querySelectorAll("#note-sheet .note-pic").length === 1);
    assert.doesNotMatch(await page.locator("#note-text").inputValue(), /Image #2/);
    await page.locator("#save-note").click();
    await sheet.waitFor({ state: "hidden" });
    await toast("Saved");
    const pictured = await page.evaluate(() => fixture.noteWrites.at(-1));
    assert.deepEqual([pictured.op, pictured.uploads], ["write_note", ["pic-0"]]);
    assert.match(pictured.text, /\[Image #1\]\(mesimon-attachment:pic-0\)/);
    const upload = await page.evaluate(() => fixture.uploads["pic-0"]);
    assert(upload.complete && upload.pieces >= 2, JSON.stringify(upload));
    assert.equal(Object.keys(await page.evaluate(() => fixture.uploads)).length, 1, "the removed picture never went up");
    await until(page, () => /Screenshot of the bug/.test(document.querySelector("#pane-name").textContent));
    await until(page, () => /Image #1 · open it at your desk/.test(document.querySelector('.pane-note[aria-hidden="false"]').textContent));
    // Picked before the cursor was ever placed, a picture goes at the end;
    // Cancel sends nothing.
    await page.locator("#edit-note").click();
    await sheet.waitFor({ state: "visible" });
    await page.locator("#note-picture").setInputFiles({ name: "three.png", mimeType: "image/png", buffer: png });
    await sheet.locator(".note-pic").first().waitFor();
    assert.match(await page.locator("#note-text").inputValue(), /\(mesimon-attachment:pic-0\) \[Image #2\]$/);
    await sheet.getByRole("button", { name: "Cancel" }).click();
    await sheet.waitFor({ state: "hidden" });
    assert.equal(Object.keys(await page.evaluate(() => fixture.uploads)).length, 1);
    await page.evaluate(() => {
      fixture.notes["ticket-0"].splice(2);
      fixture.stampNotes();
    });
    await until(page, () => document.querySelectorAll(".pane-note").length === 2);

    // A picture in a new ticket's details (T-670): picked into the New
    // ticket sheet, sent in pieces that name no ticket, then the create
    // that links it, live even to a host that keeps mail.
    if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
    await page.locator(size === "desktop" ? "#new-ticket" : "#new-ticket-fab").click();
    const composer = page.locator("#new-ticket-sheet");
    await composer.waitFor({ state: "visible" });
    await page.locator("#new-title").fill("Pictured ticket");
    await page.locator("#new-description").fill("Looks like this:\n\n");
    // A dismissed picker fires a bubbling `cancel` on its input, which
    // left the sheet closed and the words gone (T-1307).
    await page.evaluate(() =>
      document.querySelector("#new-picture").dispatchEvent(new Event("cancel", { bubbles: true })));
    assert(await composer.isVisible(), "a dismissed picker keeps the New ticket sheet open");
    assert.equal(await page.locator("#new-title").inputValue(), "Pictured ticket");
    const before = Object.keys(await page.evaluate(() => fixture.uploads)).length;
    await page.locator("#new-picture").setInputFiles({ name: "filed.png", mimeType: "image/png", buffer: png });
    await composer.locator(".note-pic").first().waitFor();
    assert.match(await page.locator("#new-description").inputValue(), /^Looks like this:\n\n\[Image #1\]$/);
    await page.locator("#new-picture").setInputFiles({ name: "extra.png", mimeType: "image/png", buffer: png });
    await until(page, () => document.querySelectorAll("#new-ticket-sheet .note-pic").length === 2);
    await shot("ticket-picture");
    await composer.getByRole("button", { name: "Remove Image #2" }).click();
    await until(page, () => document.querySelectorAll("#new-ticket-sheet .note-pic").length === 1);
    const deposits = await page.evaluate(() => fixture.deposits.length);
    await page.locator("#send-ticket").click();
    await composer.waitFor({ state: "hidden" });
    await toast("Landed as");
    const filed = await page.evaluate(() => fixture.creates.at(-1));
    const id = `pic-${before}`;
    assert.deepEqual([filed.title, filed.uploads], ["Pictured ticket", [id]]);
    assert.equal(filed.description, `Looks like this:\n\n[Image #1](mesimon-attachment:${id})`);
    const filedUpload = await page.evaluate((id) => fixture.uploads[id], id);
    assert(filedUpload.complete && filedUpload.pieces >= 2 && filedUpload.ticket === undefined, JSON.stringify(filedUpload));
    assert.equal(Object.keys(await page.evaluate(() => fixture.uploads)).length, before + 1, "the removed picture never went up");
    assert.equal(await page.evaluate(() => fixture.deposits.length), deposits, "a pictured ticket is never sealed");
    // The sheet starts the next ticket empty.
    if (size === "phone") await page.waitForTimeout(510); // New ticket was behind the sheet's Send.
    await page.locator(size === "desktop" ? "#new-ticket" : "#new-ticket-fab").click();
    await composer.waitFor({ state: "visible" });
    assert.equal(await composer.locator(".note-pic").count(), 0);
    assert.equal(await page.locator("#new-description").inputValue(), "");
    await composer.getByRole("button", { name: "Cancel" }).click();
    await composer.waitFor({ state: "hidden" });

    // The terminal away (T-705): the sheet still offers a picture, and a
    // pictured ticket waits in the page, never sealed, then goes out live
    // when the terminal is back.
    await page.evaluate(() => {
      fixture.refuse = true;
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#shell").dataset.link === "asleep");
    await page.locator(size === "desktop" ? "#new-ticket" : "#new-ticket-fab").click();
    await composer.waitFor({ state: "visible" });
    await page.locator("#new-title").fill("Pictured while away");
    await page.locator("#new-picture").setInputFiles({ name: "away.png", mimeType: "image/png", buffer: png });
    await composer.locator(".note-pic").first().waitFor();
    assert.match(await composer.locator(".compose-dest").textContent(), /waits in this page/);
    const creates = await page.evaluate(() => fixture.creates.length);
    const sealed = await page.evaluate(() => fixture.deposits.length);
    await page.locator("#send-ticket").click();
    await page.locator("#ticket-waiting").waitFor();
    await shot("ticket-picture-away");
    await page.evaluate(() => {
      fixture.refuse = false;
    });
    await composer.waitFor({ state: "hidden" });
    await toast("Landed as");
    const away = await page.evaluate(() => fixture.creates.at(-1));
    assert.equal(await page.evaluate(() => fixture.creates.length), creates + 1);
    assert.deepEqual([away.title, away.uploads.length], ["Pictured while away", 1]);
    assert.match(away.description, /^\[Image #1\]\(mesimon-attachment:/);
    assert.equal(await page.evaluate(() => fixture.deposits.length), sealed, "a waiting pictured ticket is never sealed");

    // A ticket without notes has no note pane: the bar's right end adds a
    // description. One without an agent opens on its description.
    await page.waitForTimeout(510);
    await open("ticket-4");
    await at(0);
    assert.equal(await page.locator(".pane-note").count(), 0);
    assert.match(await page.locator("#tab-notes").textContent(), /^Notes$/);
    await page.locator("#tab-notes").click();
    await sheet.waitFor({ state: "visible" });
    assert.equal(await page.locator("#note-heading").textContent(), "Description · T-4");
    await sheet.getByRole("button", { name: "Cancel" }).click();
    await sheet.waitFor({ state: "hidden" });
    await page.evaluate(() => {
      fixture.notes["ticket-3"] = [{ id: "desc-3", name: "Quiet ticket", by: "you", at: Date.now(), rev: 1, text: "# Quiet ticket\n\nNo agent here." }];
      fixture.stampNotes();
    });
    if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
    await page.locator('button[data-mode="board"]').locator("visible=true").click();
    if (size === "phone") await page.locator('.column-tab[data-column="TODO"]').click();
    await page.locator('.ticket[data-id="ticket-3"]').click();
    await at(1);
    assert.match(await named(), /Description/);
    await until(page, () => /No agent here/.test(document.querySelector('.pane-note[aria-hidden="false"]').textContent));
    await back();
    await at(0);
    assert.match(await page.locator("#agent-state").textContent(), /^No agent on this ticket\./);
    if (size === "desktop" && (await page.locator(".detail-scrim").count()))
      await page.locator(".detail-scrim").click({ position: { x: 10, y: 10 } });
    if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
    await page.locator('button[data-mode="agents"]').locator("visible=true").click();

    // The terminal away: the notes read stay readable, as of when, and an
    // edit waits at the relay with one tick until it is back.
    await open("ticket-0");
    await at(0);
    await page.evaluate(() => {
      fixture.refuse = true;
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#shell").dataset.link === "asleep");
    await goTo("Plan: retry the train");
    await until(page, () => /as of/.test(document.querySelector('.pane-note[aria-hidden="false"] .note-pane-meta').textContent));
    await page.locator("#edit-note").click();
    await sheet.waitFor({ state: "visible" });
    assert.match(await sheet.locator(".compose-dest").textContent(), /Saves when your terminal is back/);
    await save("# Plan: retry the train\n\nWritten away.");
    await pane.locator(".note-strip").filter({ hasText: "Waits for your terminal" }).waitFor();
    assert.match(await pane.locator(".markdown").textContent(), /Written away/);
    await shot("notes-away");
    // A reload keeps the notes read and the edit on its way; the page
    // lands on the list (T-742) and the ticket is opened again.
    await page.reload();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await page.waitForTimeout(510);
    await open("ticket-0");
    await page.locator("#ticket-tabs").waitFor();
    await goTo("Plan: retry the train");
    await until(page, () => /Written away/.test(document.querySelector('.pane-note[aria-hidden="false"]').textContent));
    await pane.locator(".note-strip .tick").waitFor();
    await page.evaluate(() => {
      fixture.refuse = false;
      fixture.collect();
    });
    await until(page, () => document.querySelectorAll('.pane-note[aria-hidden="false"] .note-strip').length === 0);
    assert.match(await page.evaluate(() => fixture.notes["ticket-0"][1].text), /Written away/);

    // A host that keeps no mail takes the edit over the live channel.
    await page.evaluate(() => {
      fixture.features = fixture.features.filter((f) => f !== "mailbox");
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#connection").textContent !== "Connected");
    await until(page, () => document.querySelector("#connection").textContent === "Connected");
    await goTo("Plan: retry the train");
    await page.locator("#edit-note").click();
    await save("# Plan: retry the train\n\nLive op.");
    await toast("Saved");
    const live = await page.evaluate(() => fixture.noteWrites.at(-1));
    assert.deepEqual([live.op, live.note, live.text.includes("Live op.")], ["write_note", "plan-0", true]);

    // A page an agent published (T-1410): its note opens it from the first
    // line, in a new tab that holds no handle on this page; a row whose
    // address is not one the desk accepts draws no link at all.
    await page.evaluate(() => {
      const url = "https://claude.ai/artifact/RWfPVrDvhvgACrULc67Qk5";
      fixture.notes["ticket-0"].push(
        { id: "page-0", name: "Proposal page", by: "agent", at: Date.now(), rev: 1, opens: url,
          text: `# Proposal page\n\n${url}\n\nVersion 3\n` },
        { id: "forged-0", name: "Forged page", by: "agent", at: Date.now(), rev: 1,
          opens: "javascript:alert(1)", text: "# Forged page\n" },
      );
      fixture.stampNotes();
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#connection").textContent === "Connected");
    await goTo("Proposal page");
    const link = pane.locator("a.note-open-page");
    await link.waitFor();
    assert.deepEqual(
      await link.evaluate((a) => [a.id, a.textContent, a.getAttribute("href"), a.target, a.rel]),
      ["open-page", "Open page", "https://claude.ai/artifact/RWfPVrDvhvgACrULc67Qk5", "_blank", "noopener noreferrer"],
    );
    await shot("notes-page");
    await goTo("Forged page");
    assert.equal(await pane.locator("a.note-open-page").count(), 0, "a forged address opens nothing");
    assert.equal(await page.locator('a[href^="javascript:"]').count(), 0);
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: notes as panes read, swiped, walked, edited, told, stale, added, deleted, pictured, away, kept, live and page passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-notes-failure.png`) });
    throw error;
  } finally {
    await page.evaluate(() => localStorage.clear()).catch(() => {});
    await context.close();
  }
}

async function startFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    window.fixture.features.push("start", "ask_files");
    window.fixture.tickets[5].agent = null;
    window.fixture.tickets[9].agent.state = "sleeping";
  });
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const mode = (name) => pressMode(page, name);
  const overview = async () => {
    if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
  };
  // A desktop's Board opens the ticket over a backdrop (T-510): the next
  // card is behind it until the backdrop closes the ticket.
  const closeOverlay = async () => {
    if (size === "desktop" && (await page.locator(".detail-scrim").count())) {
      await page.locator(".detail-scrim").click({ position: { x: 10, y: 10 } });
      await page.waitForTimeout(510);
    }
  };
  const open = async (id) => {
    await overview();
    await closeOverlay();
    await page.locator(`.ticket[data-id="${id}"]`).click();
  };
  const connected = () =>
    until(page, () => document.querySelector("#connection").textContent === "Connected");
  const toast = (text) => until(page, (text) => document.querySelector("#toast").textContent.includes(text), text);
  const receiptIs = (status) =>
    until(page, (status) => document.querySelector("#detail .start-receipt")?.dataset.status === status, status);
  const shot = (name) =>
    page.screenshot({ path: path.join(output, `${engineName}-${size}-${name}.png`) });
  const pageStart = page.locator("#detail .start-agent");
  const sheet = page.locator("#start-sheet");
  const receipt = page.locator("#detail .start-receipt");
  // On the ticket's own page a start's news is its receipt (T-1245): no pill
  // over the page says it again. A pill about another ticket may still be up.
  const noPill = async (key, why) => assert(!(await page.locator("#toast").textContent()).includes(key), why);
  // The page's start opens the sheet; the words, if any, and Start.
  const start = async (text = "") => {
    await pageStart.click();
    await sheet.waitFor({ state: "visible" });
    if (text) await page.locator("#start-prompt").fill(text);
    else await page.waitForTimeout(510);
    await page.locator("#start-send").click();
    await sheet.waitFor({ state: "hidden" });
  };
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    // The page hidden for more than a few minutes comes back to the board
    // itself, with no line over the Inbox saying what changed (T-1656).
    assert.equal(await page.locator("#digest").count(), 0);
    await page.evaluate(() => {
      Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
      document.dispatchEvent(new Event("visibilitychange"));
      window.realNow = Date.now;
      Date.now = () => window.realNow.call(Date) + 6 * 60000;
      const done = fixture.tickets.find((t) => t.agent?.state === "working");
      window.digestTicket = done.id;
      done.agent.state = "idle";
      delete document.hidden;
      document.dispatchEvent(new Event("visibilitychange"));
      fixture.update();
    });
    await until(page, () => document.querySelector("#connection").textContent === "Connected");
    assert.equal(await page.locator("#digest").count(), 0, "no since-you-left line");
    await page.evaluate(() => {
      Date.now = window.realNow;
      fixture.tickets.find((t) => t.id === window.digestTicket).agent.state = "working";
      fixture.update();
    });
    await mode("board");
    if (size === "phone") await page.locator('.column-tab[data-column="TODO"]').click();

    // Start an agent now (T-1208): the New ticket sheet's switch, off until
    // asked. The ticket is filed as any other, and once it is on the board
    // the page asks for a plain start on it; the switch is off again after.
    await page.locator(size === "desktop" ? "#new-ticket" : "#new-ticket-fab").click();
    await page.locator("#new-ticket-sheet").waitFor({ state: "visible" });
    await page.locator("#new-title").fill("Started from the sheet");
    assert(!(await page.locator("#new-start").isChecked()), "a ticket starts nothing unasked");
    await page.locator("#new-start").check();
    await shot("new-ticket-start");
    await page.locator("#send-ticket").click();
    await page.locator("#new-ticket-sheet").waitFor({ state: "hidden" });
    await until(page, () => {
      const made = fixture.tickets.find((t) => t.title === "Started from the sheet");
      return !!made && fixture.starts.some((r) => r.ticket === made.id);
    });
    assert.deepEqual(await page.evaluate(() => Object.keys(fixture.starts.at(-1)).sort()), ["op", "ticket"]);
    assert.equal(await page.evaluate(() => fixture.starts.length), 1, "one start, once");
    if (size === "phone") await page.waitForTimeout(510); // The sheet's Send uncovered New ticket.
    await page.locator(size === "desktop" ? "#new-ticket" : "#new-ticket-fab").click();
    await page.locator("#new-ticket-sheet").waitFor({ state: "visible" });
    assert(!(await page.locator("#new-start").isChecked()), "the switch is off again");
    await page.keyboard.press("Escape");
    await page.locator("#new-ticket-sheet").waitFor({ state: "hidden" });
    await page.evaluate(() => {
      fixture.tickets = fixture.tickets.filter((t) => t.title !== "Started from the sheet");
      fixture.starts.length = 0;
      fixture.startCommands.length = 0;
      fixture.update();
    });
    await page.waitForTimeout(510);
    // No card offers a start (T-510): the ticket page does, over an empty
    // seat or a parked agent.
    await page.locator('.ticket[data-id="ticket-3"]').waitFor();
    assert.equal(await page.locator("[data-start]").count(), 0, "a Board card holds no start");
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await page.locator('.ticket[data-id="ticket-3"]').click();
    await pageStart.waitFor();
    assert.equal(await pageStart.getAttribute("aria-label"), "Start agent on T-3");
    assert.equal(await page.locator("#agent-state").textContent(), "No agent on this ticket.");
    if (size === "desktop") {
      // Opened from the Board, the ticket sits on a backdrop that closes it.
      await page.locator(".detail-scrim").waitFor();
      await shot("start-overlay");
      await page.waitForTimeout(510); // The new backdrop covers the card that opened it.
      await closeOverlay();
      await until(page, () => document.querySelector("#shell").dataset.detail === "false");
      await page.locator('.ticket[data-id="ticket-3"]').click();
      await pageStart.waitFor();
    }
    for (const theme of ["graphite", "chalk"]) {
      await page.evaluate((name) => {
        document.querySelector(`.theme-tile[data-theme-id="${name}"]`).click();
      }, theme);
      await shot(`start-ticket-${theme}`);
    }

    // The field at the bottom is the desk's Shift+Enter on an empty seat
    // (T-709): it says so before any words, and the words ride the start as
    // the first prompt. With no words the press is the start on the title
    // (T-1208), and no line beside the plus repeats the field's own words.
    const prompt = page.locator("#prompt");
    assert(await prompt.isEnabled(), "an empty seat takes a first prompt");
    assert.equal(await prompt.getAttribute("placeholder"), "Start an agent with these words…");
    assert.equal(await page.locator("#send").getAttribute("aria-label"), "Start agent on the ticket’s title");
    assert(await page.locator("#send").isEnabled(), "no words: the press is the start on the title");
    assert.equal(await page.locator("#prompt-mode").count(), 0, "no Queue / Steer over an empty seat");
    assert.equal(await page.locator("#start-what").count(), 0, "the field says what the press does, once");
    await page.evaluate(() => {
      fixture.startDisposition = "rejected";
    });
    await page.locator("#send").click();
    await receiptIs("rejected");
    assert.deepEqual(await page.evaluate(() => fixture.starts.at(-1)), { op: "start", ticket: "ticket-3" });
    await prompt.fill("Rebase first.");
    assert.equal(await page.locator("#send").getAttribute("aria-label"), "Start agent with these words");
    assert(await page.locator("#send").isEnabled());
    await shot("start-composer");
    await page.evaluate(() => {
      fixture.startDisposition = "rejected";
    });
    await page.locator("#send").click();
    await receiptIs("rejected");
    assert.match(await receipt.textContent(), /Not started: this ticket already has an agent/);
    await noPill("T-3", "the receipt says why");
    assert.deepEqual(await page.evaluate(() => fixture.starts.at(-1)), { op: "start", ticket: "ticket-3", prompt: "Rebase first." });
    assert.equal(await prompt.inputValue(), "", "the words left with the start");
    assert(await pageStart.isEnabled(), "a refusal leaves the button to try again");

    // A refused first turn gives the person back the selected file.
    await page.locator("#prompt-file").setInputFiles({ name: "trace.log", mimeType: "text/plain", buffer: Buffer.from("trace") });
    await until(page, () => document.querySelector("#prompt").value.includes("[trace.log]"));
    await page.locator("#send").click();
    await until(page, () => fixture.starts.at(-1)?.uploads?.length === 1);
    await receiptIs("rejected");
    assert.match(await prompt.inputValue(), /\[trace\.log\]/);
    await page.getByRole("button", { name: "Remove trace.log" }).click();
    await prompt.fill("");

    // The sheet asks for the first prompt. Blank, the request names the
    // ticket and nothing else: the words and the provider are the host's.
    await page.evaluate(() => {
      fixture.startDisposition = "hold";
    });
    await pageStart.click();
    await sheet.waitFor({ state: "visible" });
    assert.match(await page.locator("#start-heading").textContent(), /^Start agent · T-3$/);
    assert.equal(await page.evaluate(() => document.activeElement.id), "start-prompt");
    await shot("start-sheet");
    await page.waitForTimeout(510);
    await page.locator("#start-send").click();
    await sheet.waitFor({ state: "hidden" });
    await receiptIs("sending");
    assert.equal(await receipt.locator(".tick circle").count(), 1, "a clock");
    await noPill("T-3", "the receipt says it");
    assert.deepEqual(await page.evaluate(() => fixture.starts.at(-1)), { op: "start", ticket: "ticket-3" });
    assert(await pageStart.isDisabled(), "one start at a time");
    const command = await page.evaluate(() => fixture.startCommands.at(-1));
    await page.evaluate((id) => {
      fixture.answers[id] = { result: "delivery", status: "provisioning" };
      fixture.reply(fixture.answers[id], id);
    }, command);
    await receiptIs("provisioning");
    assert.match(await receipt.textContent(), /worktree/);
    assert.equal(await receipt.locator(".tick circle").count(), 1);
    // The agent comes up: the page shows it and offers no start.
    await page.evaluate((id) => fixture.begin("ticket-3", id), command);
    await until(
      page,
      () =>
        !document.querySelector("#detail .start-agent") &&
        document.querySelector("#agent-word")?.textContent.includes("claude · starting"),
    );
    // It took its first prompt: two ticks, found by the receipt's poll.
    await page.evaluate(() => fixture.run("ticket-3"));
    await receiptIs("started");
    await noPill("T-3", "two ticks on the receipt say it");
    assert.match(await receipt.textContent(), /Started from this browser · \d/);
    // A start that took sits at the transcript's top (T-547, T-701).
    assert.equal(await page.locator("#detail .pane-transcript .start-receipt").count(), 1);
    assert.equal(await receipt.locator(".tick path").count(), 2);
    assert.equal(await pageStart.count(), 0, "a ticket with an agent offers no start");
    await shot("start-started");

    // A parked agent (T-510): the page offers a wake, and the field is the
    // wake with words (T-709), which go with the request.
    await page.waitForTimeout(510);
    await open("ticket-9");
    await pageStart.waitFor();
    assert.equal(await pageStart.getAttribute("aria-label"), "Wake agent on T-9");
    assert.equal(await page.locator("#agent-state").textContent(), "codex is asleep on this ticket.");
    assert.equal(await prompt.getAttribute("placeholder"), "Wake codex with these words…");
    assert.equal(await page.locator("#send").getAttribute("aria-label"), "Wake agent");
    assert(await page.locator("#send").isEnabled(), "no words: a plain wake");
    await page.evaluate(() => {
      fixture.startDisposition = "starting";
    });
    await pageStart.click();
    await sheet.waitFor({ state: "visible" });
    assert.match(await page.locator("#start-heading").textContent(), /^Wake agent · T-9$/);
    await shot("wake-sheet");
    await page.locator("#start-sheet .btn-quiet").click();
    await sheet.waitFor({ state: "hidden" });
    await prompt.fill("Rebase first, then run the tests.");
    assert.equal(await page.locator("#send").getAttribute("aria-label"), "Wake agent with these words");
    await shot("wake-composer");
    await page.locator("#send").click();
    await receipt.waitFor();
    await noPill("T-9", "the receipt says it");
    assert.equal(await prompt.inputValue(), "", "the words left with the wake");
    assert.deepEqual(await page.evaluate(() => fixture.starts.at(-1)), {
      op: "start",
      ticket: "ticket-9",
      prompt: "Rebase first, then run the tests.",
    });
    await page.evaluate(() => fixture.run("ticket-9"));
    await receiptIs("started");

    // Refused by the host: why, and the button stays to try again.
    await open("ticket-5");
    await pageStart.waitFor();
    assert.equal(await page.locator("#agent-state").textContent(), "No agent on this ticket.");
    await page.evaluate(() => {
      fixture.startDisposition = "rejected";
    });
    await start();
    await receiptIs("rejected");
    assert.match(await receipt.textContent(), /Not started: this ticket already has an agent/);
    await noPill("T-5", "the receipt says why");
    assert(await pageStart.isEnabled(), "a refusal leaves the button to try again");

    // A lost answer is asked after with `status`, never sent again.
    await page.evaluate(() => {
      fixture.startDisposition = "hold";
    });
    await start();
    await receiptIs("sending");
    assert(await pageStart.isDisabled(), "one start at a time");
    await page.evaluate(() => {
      fixture.begin("ticket-5", fixture.startCommands.at(-1));
      fixture.channel().close();
    });
    await connected();
    await receiptIs("starting");
    await page.evaluate(() => fixture.run("ticket-5"));
    await receiptIs("started");
    assert.equal(
      await page.evaluate(() => fixture.starts.filter((r) => r.ticket === "ticket-5").length),
      2,
      "the refused start and this one, never a resend",
    );

    // The terminal away: the button stays where it is, disabled, and says why.
    await page.evaluate(() => {
      fixture.tickets[7].agent = null;
      fixture.update();
    });
    await page.waitForTimeout(510);
    await open("ticket-7");
    await pageStart.waitFor();
    await page.evaluate(() => {
      fixture.refuse = true;
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#shell").dataset.link === "asleep");
    assert.equal(await pageStart.count(), 0, "the seat's button is not drawn while the terminal is away");
    assert.equal(await page.locator("#agent-state").textContent(), "No agent on this ticket.");
    assert(await prompt.isDisabled(), "the field is off while the terminal is away");
    assert.equal(await prompt.getAttribute("placeholder"), "Needs your terminal connected to start an agent");
    await shot("start-away");

    // An older host, live again, offers no start anywhere.
    await page.evaluate(() => {
      fixture.refuse = false;
      fixture.features = fixture.features.filter((f) => f !== "start");
    });
    await connected();
    assert.equal(await page.locator("[data-start]").count(), 0, "an older host offers no start");
    await open("ticket-7");
    assert.match(await page.locator("#agent-state").textContent(), /Start one at your terminal/);
    assert(await prompt.isDisabled(), "an older host's field is off over an empty seat");
    assert.equal(await prompt.getAttribute("placeholder"), "No agent to message");

    // The board picker (T-510): the board's name under the brand lists every
    // paired board and the way to pair one more; Escape closes it. The
    // drawer a phone or a tablet opens lists them as it opens (T-699).
    await overview();
    if (size !== "desktop") {
      await page.waitForTimeout(510); // The menu covers the former Back button.
      await page.locator("#board-menu").click();
      assert.equal(await page.locator("#board-picker").count(), 0, "the drawer has no picker to press");
    } else await page.locator("#board-picker").click();
    await page.locator("#board-list").waitFor();
    assert.equal(
      await page.locator('#board-list .side-board[aria-current="true"] .side-board-name').textContent(),
      "Mesimon",
    );
    assert(await page.locator("#add-board").isVisible());
    // The board's name is the sidebar's title, said once (T-1219).
    assert.equal(await page.locator("#sidebar .side-brand-text").textContent(), "Mesimon");
    await shot("board-picker");
    await page.keyboard.press("Escape");
    await page.locator("#board-list").waitFor({ state: "hidden" });
    assert.equal(await page.locator("#sidebar .side-pick-name").textContent(), "Mesimon");

    // From a note (T-1208): on a host with notes and the conversation, the
    // press under a ticket's description starts the agent with no words,
    // and the page shows the conversation it will speak in.
    await page.evaluate(() => {
      fixture.features.push("start", "notes", "transcript");
      fixture.startDisposition = "hold";
      fixture.notes["ticket-7"] = [{ id: "desc-7", name: "Quiet ticket", by: "you", at: Date.now(), rev: 1, text: "# Quiet ticket\n\nNo agent here." }];
      fixture.stampNotes();
      fixture.channel().close();
    });
    await connected();
    await page.waitForTimeout(510);
    await open("ticket-7");
    // One note: the tab opens it, with no list to pick from (T-1306).
    await page.locator("#tab-notes").click();
    await until(page, () => /No agent here/.test(document.querySelector('.pane-note[aria-hidden="false"]')?.textContent || ""));
    assert.equal(await page.locator("#notes-list").count(), 0);
    assert.equal(await page.locator("#tab-notes").getAttribute("aria-selected"), "true");
    assert.equal(await page.locator("#tab-chat").getAttribute("aria-selected"), "false");
    assert(await page.locator("#send").isEnabled(), "the press under a note starts too");
    await page.locator("#send").click();
    await receiptIs("sending");
    await noPill("T-7", "the page shows the conversation, where the receipt says it");
    assert.deepEqual(await page.evaluate(() => fixture.starts.at(-1)), { op: "start", ticket: "ticket-7" });
    assert.equal(await page.locator("#tab-chat").getAttribute("aria-selected"), "true", "a start shows the conversation");
    assert.equal(await page.locator("#tab-notes").getAttribute("aria-selected"), "false");
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: start from the ticket's sheet, clock, ticks, wake with words, refusal, lost answer, away, older host, board picker passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-start-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// Agent tiers from here (T-643): the start sheet offers every tier for an
// empty seat and the composer its agent's provider's alone; a pick rides
// the start or the prompt only when it changes the ticket's, a switch queues
// the words, and an older host is sent no tier and offered none.
async function tierFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    const f = window.fixture;
    f.features.push("start", "tiers", "ask_pictures");
    f.tiers = [
      { id: "claude", name: "claude", provider: "claude", summary: "Claude Code ∙ its own model" },
      { id: "01K", name: "coder", provider: "claude", summary: "Claude Code ∙ opus ∙ high" },
      { id: "01M", name: "quick", provider: "codex", summary: "Codex ∙ gpt-5 ∙ low" },
    ];
    for (const t of f.tickets) {
      t.tier = "claude";
      if (t.agent) t.agent.tier = t.agent.provider === "codex" ? "codex" : "claude";
    }
    const snapshot = f.snapshot.bind(f);
    f.snapshot = () => ({ ...snapshot(), ...(f.features.includes("tiers") ? { tiers: f.tiers } : {}) });
  });
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const mode = (name) => pressMode(page, name);
  const overview = async () => {
    if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
  };
  const closeOverlay = async () => {
    if (size === "desktop" && (await page.locator(".detail-scrim").count())) {
      await page.locator(".detail-scrim").click({ position: { x: 10, y: 10 } });
      await page.waitForTimeout(510);
    }
  };
  const shot = (name) =>
    page.screenshot({ path: path.join(output, `${engineName}-${size}-${name}.png`) });
  const sheet = page.locator("#start-sheet");
  const tierInputs = page.locator('#start-sheet input[name="start-tier"]');
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();

    // An empty seat is offered every tier, its own picked; a pick rides.
    await mode("board");
    if (size === "phone") await page.locator('.column-tab[data-column="TODO"]').click();
    await page.locator('.ticket[data-id="ticket-3"]').click();
    await page.locator("#detail .start-agent").click();
    await sheet.waitFor({ state: "visible" });
    assert.equal(await tierInputs.count(), 3);
    assert(await tierInputs.nth(0).isChecked(), "the ticket's own tier is picked");
    assert.match(await sheet.textContent(), /Claude Code ∙ its own model/);
    await sheet.locator("label.choice", { hasText: "coder" }).click();
    assert.match(await sheet.textContent(), /Claude Code ∙ opus ∙ high/);
    assert.doesNotMatch(await sheet.textContent(), /Your terminal picks the provider/);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await shot("tier-start-sheet");
    await page.locator("#start-send").click();
    await sheet.waitFor({ state: "hidden" });
    assert.deepEqual(await page.evaluate(() => fixture.starts.at(-1)),
      { op: "start", ticket: "ticket-3", tier: "01K" });

    // The composer offers the agent's provider's tiers; its own tier rides
    // nothing, and another one queues the words with the pick.
    await overview();
    await closeOverlay();
    await mode("agents");
    await page.locator('.ticket[data-id="ticket-0"]').click();
    const pick = page.locator("#prompt-tier");
    // The box's bar, the tier in it, is there before any words (T-1208).
    assert.equal(await page.locator("#prompt-tier").count(), 1);
    assert(await pick.isVisible(), "the tier pill is in the bar");
    // The plus opens what can go with the words (T-1208): a photo, the
    // library, another ticket. A ticket picked is its key, typed where the
    // cursor was, and the menu folds.
    assert(await page.locator("#attach-menu").isHidden());
    await page.locator("#attach").click();
    assert(await page.locator("#attach-menu").isVisible());
    assert.deepEqual(await page.locator("#attach-menu > .note-pic-add, #attach-menu > .attach-item").evaluateAll((all) => all.map((n) => n.textContent.trim())),
      ["Take a photo", "Choose from library", "Another ticket"]);
    assert.equal(await page.locator("#prompt-camera").getAttribute("capture"), "environment");
    assert.equal(await page.locator("#prompt-file").count(), 0, "an older host only offers supported attachments");
    await page.locator("#attach-ticket").click();
    const other = await page.locator(".attach-pick b").first().textContent();
    assert.notEqual(other, "T-0", "another ticket, never this one");
    if (size === "phone")
      assert.deepEqual(await page.locator("#attach-menu button, #attach").evaluateAll((all) =>
        all.filter((n) => n.getBoundingClientRect().height < 44).map((n) => n.id || n.textContent)), []);
    await shot("attach-menu");
    await page.locator(".attach-pick").first().click();
    assert.equal(await page.locator("#prompt").inputValue(), `${other} `);
    assert(await page.locator("#attach-menu").isHidden());
    assert.equal(await page.locator("#attach").getAttribute("aria-expanded"), "false");
    await page.locator("#prompt").fill("");
    await page.locator("#prompt").fill("same tier");
    await pick.waitFor();
    assert.deepEqual(await pick.locator("option").allTextContents(), ["claude", "coder"]);
    assert.equal(await pick.inputValue(), "claude");
    assert.equal(await page.locator("#steer-why").count(), 0, "nothing reads under the field (T-1312)");
    await page.locator("#send").click();
    await until(page, () => fixture.prompts.length === 1);
    assert.equal(await page.evaluate(() => fixture.prompts[0].tier), undefined);
    await until(page, () => !document.querySelector("#send").disabled || !document.querySelector("#prompt").value);
    await page.locator("#prompt").fill("on coder");
    await pick.selectOption("01K");
    // A switch restarts the agent at its turn's end: the tier's own pill
    // says when, and Steer why it is off (T-1312), with no line under them.
    await until(page, () => document.querySelector("#prompt-tier option:checked")?.textContent === "coder · at the turn’s end");
    assert(await page.locator('#prompt-mode option[value="steer"]').evaluate((n) => n.disabled));
    assert.equal(await page.locator('#prompt-mode option[value="steer"]').textContent(), "Steer · after the restart");
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await shot("tier-composer");
    await page.locator("#prompt").fill("now on coder");
    await until(page, () => !document.querySelector("#send").disabled);
    await page.locator("#send").click();
    await until(page, () => fixture.prompts.length === 2);
    const sent = await page.evaluate(() => fixture.prompts[1]);
    assert.equal(sent.tier, "01K");
    assert.equal(sent.queued, true);

    // A picture with the words (T-853): picked on the composer's own
    // button, named [Image #N] in the draft and shown beneath it; sent, it
    // goes up in pieces for the ticket and the words follow, linked to it,
    // and a taken prompt lets its pictures go.
    await until(page, () => !document.querySelector("#send").disabled || !document.querySelector("#prompt").value);
    await page.locator("#prompt").fill("What is wrong here?");
    const png = noisePng(240, 160);
    const before = Object.keys(await page.evaluate(() => fixture.uploads)).length;
    await page.locator("#prompt-picture").setInputFiles({ name: "shot.png", mimeType: "image/png", buffer: png });
    await page.locator(".composer-pics .note-pic").first().waitFor();
    assert.match(await page.locator("#prompt").inputValue(), /^What is wrong here\? \[Image #1\]$/);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await shot("composer-picture");
    await until(page, () => !document.querySelector("#send").disabled);
    await page.locator("#send").click();
    await until(page, () => fixture.prompts.length === 3);
    const pictured = await page.evaluate(() => fixture.prompts[2]);
    assert.deepEqual(pictured.uploads, [`pic-${before}`]);
    assert.equal(pictured.text, `What is wrong here? [Image #1](mesimon-attachment:pic-${before})`);
    const upload = await page.evaluate((id) => fixture.uploads[id], `pic-${before}`);
    assert(upload.complete && upload.pieces >= 2 && upload.ticket === "ticket-0", JSON.stringify(upload));
    await until(page, () => !document.querySelector("#prompt").value);
    assert.equal(await page.locator(".composer-pics").count(), 0, "a taken prompt lets its pictures go");

    // A photo taken with the camera (T-1382): the page leaves for the
    // camera and, back, checks the connection while the photo arrives.
    // The photo goes into the draft then, and Send waits for the check.
    await page.locator("#prompt").fill("From the camera");
    await page.evaluate(() => {
      fixture.holdAll = true;
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await until(page, () => document.querySelector("#connection").textContent !== "Connected");
    const taken = Object.keys(await page.evaluate(() => fixture.uploads)).length;
    const prompted = await page.evaluate(() => fixture.prompts.length);
    await page.locator("#prompt-camera").setInputFiles({ name: "camera.jpg", mimeType: "image/png", buffer: png });
    await page.locator(".composer-pics .note-pic").first().waitFor();
    assert.match(await page.locator("#prompt").inputValue(), /^From the camera \[Image #1\]$/);
    assert(await page.locator("#send").isDisabled(), "Send waits for the connection");
    await page.evaluate(() => { fixture.holdAll = false; });
    await until(page, () => document.querySelector("#connection").textContent === "Connected");
    await until(page, () => !document.querySelector("#send").disabled);
    await page.locator("#send").click();
    await until(page, (n) => fixture.prompts.length > n, prompted);
    assert.equal(await page.evaluate(() => fixture.prompts.at(-1).text),
      `From the camera [Image #1](mesimon-attachment:pic-${taken})`);
    await until(page, () => !document.querySelector("#prompt").value);

    // Words that begin with `!` (T-1284) run as a shell command in the
    // agent's box: the field says so before the send, and sends them as
    // they are. A `!` further in is plain words.
    await page.locator("#prompt").fill("what about !42?");
    assert(await page.locator("#shell-note").isHidden(), "a `!` past the first word is a plain message");
    await page.locator("#prompt").fill("!git log -1");
    await page.locator("#shell-note").waitFor();
    assert.match(await page.locator("#shell-note").textContent(), /Shell command/);
    assert.equal(await page.locator(".composer").getAttribute("data-shell"), "true");
    assert.match(await page.locator("#send").getAttribute("aria-label"), /shell command$/);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await shot("composer-shell");
    await until(page, () => !document.querySelector("#send").disabled);
    await page.locator("#send").click();
    await until(page, () => fixture.prompts.length === 5);
    assert.equal(await page.evaluate(() => fixture.prompts[4].text), "!git log -1");
    await until(page, () => !document.querySelector("#prompt").value);
    assert(await page.locator("#shell-note").isHidden(), "an empty field marks nothing");

    // An older host is offered no tier and sent none.
    await page.evaluate(() => {
      fixture.features = fixture.features.filter((f) => f !== "tiers");
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#connection").textContent === "Connected");
    await until(page, () => !document.querySelector("#prompt-tier"));
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: tiers picked for a start and a prompt, a switch queued, an older host passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-tier-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

async function detailsFixture(browser, viewport, hasTouch = false) {
  const context = await browser.newContext({ viewport, hasTouch, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    const f = window.fixture;
    f.features.push("rename", "tag", "park", "archive", "workspace", "move", "crown", "transcript", "tiers");
    f.tickets = [{
      id: "csv", key: "T-9", title: "Export the stats table as CSV", column: "IN PROGRESS",
      tags: [{ group: 1, name: "BUG", tint: 0 }],
      workspace: { kind: "worktree", branch: "msmn/T-9" },
      agent: { session: "first", provider: "claude", state: "idle", promptable: true, tier: "low" },
    }];
    f.features.push("notes", "keys");
    f.notes.csv = [{ id: "csv-desc", name: "Description", by: "you", at: Date.now(), rev: 1, text: "Export the stats table as CSV." }];
    f.stampNotes();
    f.transcript = [
      { at: 1, kind: "prompt", text: "Export the stats table as CSV. Scripts scrape the table today. Print the same numbers when --csv is passed, one row per link." },
      { at: 2, kind: "reply", text: "The table is built in `stats::render`, so the flag goes on the same path. I’ll add a `--csv` writer beside it and a test on a three-link fixture." },
    ];
    const snapshot = f.snapshot.bind(f);
    f.snapshot = () => ({ ...snapshot(), host_name: "studio", tiers: [{ id: "low", name: "haiku-low", provider: "claude" }] });
  });
  await context.route("**/pkg/mesimon_web.js", (route) => route.fulfill({ contentType: "text/javascript", body: fakeCrypto }));
  return context;
}

async function openDetails(page) {
  page.setDefaultTimeout(5000);
  await page.goto(origin);
  await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.locator('.ticket[data-id="csv"]:visible').click();
  await page.locator("#tab-details").click();
  await page.locator("#details-park").waitFor();
}

// Two taps at the *same coordinates*. A locator's second click would follow
// the old control or wait for a disabled replacement to become enabled.
async function detailsTouch(browser, engineName) {
  const small = { width: 320, height: 568 }, large = { width: 393, height: 851 };
  const check = async (name, viewport, run) => {
    const context = await detailsFixture(browser, viewport, true);
    const page = await context.newPage();
    const errors = [];
    page.on("pageerror", e => errors.push(e.message));
    const edits = () => page.evaluate(() => fixture.edits);
    const twice = async (node, ms = 60, point) => {
      const box = await node.boundingBox();
      const [x, y] = point || [box.x + box.width / 2, box.y + box.height / 2];
      assert(await node.evaluate((n, [x, y]) => n.contains(document.elementFromPoint(x, y)), [x, y]), name);
      await page.touchscreen.tap(x, y);
      await page.waitForTimeout(ms);
      await page.touchscreen.tap(x, y);
    };
    try {
      await openDetails(page);
      await run(page, edits, twice);
      assert.deepEqual(errors, []);
    } catch (error) {
      await page.screenshot({ path: path.join(output, "details-" + name + "-failure.png") });
      throw new Error(engineName + " Details " + name, { cause: error });
    } finally {
      await context.close();
    }
  };
  const feature = async page => {
    await page.locator("#details summary").filter({ hasText: "Tags" }).tap();
    return page.locator('#details .tag-chip:has-text("FEATURE")');
  };
  const add = { op: "tag", ticket: "csv", group: 1, name: "FEATURE" };
  const remove = { op: "tag", ticket: "csv", group: 1 };
  await check("held-tag", large, async (page, edits) => {
    const chip = await feature(page);
    assert.equal(await chip.getAttribute("aria-pressed"), "false");
    await chip.hover();
    await page.mouse.down();
    await page.evaluate(() => {
      fixture.tickets[0].tags = [{ group: 1, name: "FEATURE", tint: 6 }];
      fixture.update();
    });
    await page.locator('#details .tag-chip[aria-pressed=true]:has-text("FEATURE")').waitFor();
    await page.mouse.up();
    assert.deepEqual(await edits(), [], "an add must not become a removal");
    await chip.tap();
    assert.deepEqual(await edits(), [remove]);
    await chip.tap();
    assert.deepEqual(await edits(), [remove, add]);
  });
  for (const pending of [true, false]) await check(pending ? "pending-tag" : "fast-tag", large, async (page, edits, twice) => {
    const chip = await feature(page);
    if (pending) await page.evaluate(() => { fixture.editDisposition = "hold"; });
    await twice(chip, 120);
    assert.deepEqual(await edits(), [add]);
    const other = page.locator('#details .tag-chip:has-text("QUESTION")');
    assert.equal(await other.isDisabled(), pending, "the whole set waits only for the reply");
    await page.waitForTimeout(1000);
    if (pending) {
      assert(await chip.isDisabled());
      await twice(chip);
      assert.deepEqual(await edits(), [add]);
    } else {
      await chip.tap();
      assert.deepEqual(await edits(), [add, remove]);
    }
  });
  await check("park", large, async (page, edits, twice) => {
    const park = { op: "park", ticket: "csv", session: "first" };
    await page.waitForTimeout(510);
    await twice(page.locator("#details-park"));
    assert.deepEqual(await edits(), [park]);
    await page.waitForTimeout(1000);
    await page.locator("#details-crown").tap();
    assert.deepEqual(await edits(), [park, { op: "crown", ticket: "csv", on: true }]);
  });
  await check("archive", small, async (page, edits, twice) => {
    await page.evaluate(() => { fixture.tickets[0].agent.state = "sleeping"; fixture.update(); });
    const arm = page.locator("#details-archive:enabled");
    await arm.evaluate(n => n.scrollIntoView({ block: "end" }));
    await twice(arm, 120, [160, 526]);
    assert.deepEqual(await edits(), []);
    await page.waitForTimeout(1000);
    await page.getByRole("button", { name: "Archive ticket", exact: true }).tap();
    assert.deepEqual(await edits(), [{ op: "archive", ticket: "csv" }]);
  });
  await check("save", small, async (page, edits, twice) => {
    await page.locator("#details-rename").tap();
    await page.locator("#rename-title").fill("New name");
    await twice(page.locator("#rename-save"));
    const saved = [{ op: "rename", ticket: "csv", title: "New name" }];
    assert.deepEqual(await edits(), saved);
    assert.equal(await page.locator("#rename-form").count(), 0);
    await page.waitForTimeout(1000);
    await page.locator("#details-rename").tap();
    assert.equal(await page.locator("#rename-title").inputValue(), "New name");
    await page.waitForTimeout(510); // Cancel replaces Rename on the small phone.
    await page.locator("#rename-cancel").tap();
    assert.equal(await page.locator("#rename-form").count(), 0);
    assert.deepEqual(await edits(), saved);
  });
  await check("keyboard", small, async (page, edits) => {
    await page.locator("#details-rename").tap();
    const title = "A long title with several lines of text ".repeat(10).trim();
    await page.locator("#rename-title").fill(title);
    // iOS leaves the layout viewport (and dvh) at 568.
    for (const height of [568, 240]) {
      const controls = await page.evaluate(height => {
        Object.defineProperty(visualViewport, "height", { configurable: true, value: height });
        visualViewport.dispatchEvent(new Event("resize"));
        return ["rename-title", "rename-save", "rename-cancel"].map(id => {
          const n = document.getElementById(id);
          const r = n.getBoundingClientRect();
          return [id, r.top, r.bottom, n.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2))];
        });
      }, height);
      assert(controls.every(([, top, bottom, hit]) => top >= 0 && bottom <= height && bottom - top >= 44 && hit),
        "visible and reachable at " + height + " " + JSON.stringify(controls));
    }
    await page.screenshot({ path: path.join(output, "rename-keyboard.png"), clip: { x: 0, y: 0, width: 320, height: 240 } });
    await page.locator("#rename-save").tap();
    assert.deepEqual(await edits(), [{ op: "rename", ticket: "csv", title }]);
  });
  await check("trailing", small, async page => {
    for (const value of ["development branch ".repeat(3).trim(), "בדיקה של ערך ארוך מאוד עם כמה מילים נוספות"]) {
      await page.evaluate(value => { fixture.tickets[0].workspace.branch = value; fixture.update(); }, value);
      const branch = page.locator(".detail-row > span:last-child").filter({ hasText: value });
      const lines = await branch.evaluate(n => {
        const range = document.createRange();
        range.selectNodeContents(n);
        const right = n.getBoundingClientRect().right;
        return [...range.getClientRects()].filter(r => r.width).map(r => right - r.right);
      });
      assert(lines.length > 1 && lines.every(gap => Math.abs(gap) <= 1), value + " line gaps " + lines);
    }
    await page.screenshot({ path: path.join(output, "details-hebrew.png") });
  });
}

// The same Details controls survive board refreshes. Release belongs to
// the session at pointerdown, including edits whose wire op names just a ticket.
async function detailsFlow(browser, engineName, size, viewport) {
  if (size === "phone") await detailsTouch(browser, engineName);
  const context = await detailsFixture(browser, viewport);
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  const edits = () => page.evaluate(() => fixture.edits);
  const expected = [];
  const once = async (control, request) => {
    await page.locator(control).click();
    expected.push({ ticket: "csv", ...request });
    assert.deepEqual(await edits(), expected);
  };
  const hold = async (control, session) => {
    const node = page.locator(control);
    await node.scrollIntoViewIfNeeded();
    await node.hover();
    await page.mouse.down();
    await page.evaluate((session) => {
      fixture.tickets[0].agent.session = session;
      fixture.tickets[0].agent.provider = session;
      fixture.update();
    }, session);
    await until(page, (s) => document.querySelector("#agent-word")?.textContent.startsWith(s), session, 5000);
    await page.mouse.up();
    assert.deepEqual(await edits(), expected, control + " never acts on the replacement session");
    await page.waitForTimeout(510);
  };
  try {
    await openDetails(page);
    const phone = size === "phone";
    const expand = async (name) => {
      if (phone) await page.locator("#details summary").filter({ hasText: name }).click();
    };
    if (!phone) {
      // The modes bar tested by tabsFlow is absent on desktop. Exercise
      // the four ticket tabs on both wide layouts as well.
      for (const tab of ["chat", "terminal", "notes", "details"]) {
        await page.locator("#tab-" + tab).click();
        assert.equal(await page.locator('#ticket-tabs [aria-selected="true"]').getAttribute("id"), "tab-" + tab);
      }
    } else {
      await page.locator("#detail-link").click();
      await page.waitForTimeout(510);
      await page.locator("#settings-sheet[open] #settings-done").click();
      await page.mouse.move(0, 0);
      await page.evaluate(() => document.fonts.ready);
      for (const [width, height] of [[393, 851], [320, 568]]) {
        await page.setViewportSize({ width, height });
        for (const tab of ["chat", "terminal", "notes", "details"]) {
          const target = page.locator("#tab-" + tab);
          assert(await target.isEnabled(), tab);
          await target.click();
          assert.equal(await target.getAttribute("aria-selected"), "true");
          await page.mouse.move(0, 0);
          await page.screenshot({ path: path.join(output, tab + "-" + width + ".png") });
        }
        assert.deepEqual(await page.locator("#details .detail-group:first-child .detail-row").allTextContents(),
          ["Rename", "ColumnIN PROGRESS", "TagsBUG", "Workspaceworktree", "Branchmsmn/T-9", "Computerstudio", "Tierhaiku-low"]);
        assert.deepEqual(await page.evaluate(() => {
          const bad = [];
          for (const n of document.querySelectorAll(".detail-head button, #ticket-tabs button, #details :is(summary,button,input)")) {
            if (!n.getClientRects().length) continue;
            const r = n.getBoundingClientRect();
            if (r.width < 44 || r.height < 44 || r.left < 0 || r.right > innerWidth) bad.push(n.id || n.textContent);
          }
          return bad;
        }), [], "whole 44px targets at " + width);
      }
      for (const name of ["Column", "Tags", "Workspace"]) await expand(name);
      assert.deepEqual(await page.locator("#details").evaluate(view => {
        const bad = [...view.querySelectorAll("input, button, summary")].filter(n => {
          const r = n.getBoundingClientRect();
          return r.width < 44 || r.height < 44 || r.right > innerWidth || r.left < 0;
        });
        return [view.scrollWidth <= view.clientWidth, bad.map(n => n.id || n.textContent)];
      }), [true, []], "expanded editors at 320");
      const contrast = await page.evaluate(async () => {
        const { THEMES } = await import("./themes.js");
        const root = document.documentElement;
        const old = root.dataset.theme;
        const light = (rgb) => rgb.match(/[\d.]+/g).slice(0, 3).reduce((n, v, i) => {
          const c = v / 255;
          return n + [0.2126, 0.7152, 0.0722][i] * (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
        }, 0);
        const failures = [];
        let min = Infinity;
        for (const { id } of THEMES) {
          root.dataset.theme = id;
          for (const n of document.querySelectorAll(".detail-head *, #ticket-tabs *, #details *")) {
            if (!n.getClientRects().length || n.closest(".sr-only") ||
                ![...n.childNodes].some(c => c.nodeType === Node.TEXT_NODE && c.data.trim())) continue;
            // Tag text is a child of the chip whose ::before paints its tint.
            let ground = getComputedStyle(n.closest(".tag-chip") || n, "::before").backgroundColor;
            for (let p = n; p && ground === "rgba(0, 0, 0, 0)"; p = p.parentElement)
              ground = getComputedStyle(p).backgroundColor;
            const a = light(getComputedStyle(n).color), b = light(ground);
            const ratio = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
            if (ratio < 4.5) failures.push([id, n.textContent, ratio]);
            min = Math.min(min, ratio);
          }
        }
        root.dataset.theme = old;
        return { failures, min, count: THEMES.length };
      });
      assert.equal(contrast.count, 15);
      assert.deepEqual(contrast.failures, []);
      console.log(engineName, "phone ticket minimum contrast", contrast.min.toFixed(2));
      for (const name of ["Column", "Tags", "Workspace"]) await expand(name);
      // Long, unbroken names used to widen the card sheet's grid.
      await page.evaluate(() => {
        const t = fixture.tickets[0];
        t.workspace.branch = "msmn/" + "x".repeat(150);
        t.tags.push({ group: 3, name: "תווית".repeat(20), tint: 1 });
        fixture.update();
      });
      await page.locator("#details .detail-row").filter({ hasText: "תווית" }).waitFor();
      await expand("Tags");
      const fits = (el) => el.scrollWidth <= el.clientWidth;
      assert(await page.locator("#details").evaluate(fits));
      await expand("Tags");
      await page.locator("#card-line").click();
      assert(await page.locator("#card-sheet[open] .compose-body").evaluate(fits));
      await page.locator("#card-done").click();
    }
    await page.locator(phone ? "#details-rename" : "#rename").click();
    await page.locator("#rename-title").fill("תיקון CSV לדוח");
    await hold("#rename-save", "agy");
    await once("#rename-save", { op: "rename", title: "תיקון CSV לדוח" });
    assert.equal(await page.locator("#selection").evaluate(n => getComputedStyle(n).direction), "rtl");
    await expand("Tags");
    const tag = '#details .tag-chip:has-text("FEATURE")';
    await hold(tag, "codex");
    await once(tag, { op: "tag", group: 1, name: "FEATURE" });
    await expand("Tags");
    await expand("Column");
    const column = '#details input[value="TODO"]';
    await hold(column, "claude");
    await once(column, { op: "move", column: "TODO" });
    await expand("Column");
    await hold("#details-crown", "agy");
    await once("#details-crown", { op: "crown", on: true });
    if (phone) assert.equal(await page.locator("#selection.crowned").evaluate(n => getComputedStyle(n).direction), "rtl");
    await hold("#details-park", "codex");
    // Same session, ordinary refresh while pressed. The one tap still works.
    await page.locator("#details-park").hover();
    await page.mouse.down();
    await page.evaluate(() => { fixture.tickets[0].title = "New title"; fixture.update(); });
    await until(page, () => document.querySelector("#selection.crowned")?.textContent === "Wears the crown: New title");
    await page.mouse.up();
    expected.push({ op: "park", ticket: "csv", session: "codex" });
    assert.deepEqual(await edits(), expected);
    await page.evaluate(() => {
      fixture.tickets[0].workspace = { kind: "shared", open: true };
      fixture.update();
    });
    await expand("Workspace");
    const workspace = '#details input[value="worktree"]';
    await hold(workspace, "claude");
    await once(workspace, { op: "workspace", worktree: true });
    if (phone) await page.locator("#details-archive").evaluate(n => n.scrollIntoView({ block: "end" }));
    await page.waitForTimeout(510);
    await page.locator("#details-archive").click();
    if (phone) assert(await page.locator("#details .archive-confirm").evaluate(n => {
      const box = n.getBoundingClientRect(), view = n.closest("#details").getBoundingClientRect();
      return box.top >= view.top && box.bottom <= view.bottom + 1;
    }), "Archive reveals the whole question and both buttons at 320");
    const confirm = "#details .archive-confirm button:last-child";
    await page.locator(confirm + ":enabled").waitFor();
    await hold(confirm, "agy");
    assert.equal(await page.locator(confirm).count(), 0, "a changed session disarms the confirmation");
    await page.locator("#details-archive").click();
    if (await page.locator(".toast-body").count()) await until(page, () => !document.querySelector(".toast-body"));
    await page.waitForTimeout(510);
    await once(confirm, { op: "archive" });
    assert.deepEqual(errors, []);
  } catch (error) {
    await page.screenshot({ path: path.join(output, "details-failure.png") });
    throw error;
  } finally {
    await context.close();
  }
}

// After the card sheet closes the backdrop covers the point just pressed.
// Allow a deliberate dismissal before moving to another card.
async function dismissBoardBackdrop(page) {
  const scrim = page.locator(".detail-scrim");
  if (!await scrim.count()) return;
  await page.waitForTimeout(510);
  await scrim.click({ position: { x: 10, y: 10 } });
  await scrim.waitFor({ state: "hidden" });
  await page.waitForTimeout(510);
}

// Editing a card from here (T-530): the title written over itself, the
// line's sheet moving and tagging the ticket a press at a time, a refusal
// in the sheet's own words, drag and drop where the columns sit side by side,
// a reorder and a drop where the card already is; nothing while the
// terminal is away, and nothing from an older host.
async function editFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => window.fixture.features.push("rename", "move", "tag"));
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const mode = (name) => pressMode(page, name);
  const overview = async () => {
    if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
  };
  const closeOverlay = async () => {
    if (size === "desktop") await dismissBoardBackdrop(page);
  };
  const connected = () =>
    until(page, () => document.querySelector("#connection").textContent === "Connected");
  const toast = (text) => until(page, (text) => document.querySelector("#toast").textContent.includes(text), text);
  const shot = (name) =>
    page.screenshot({ path: path.join(output, `${engineName}-${size}-${name}.png`) });
  const edits = () => page.evaluate(() => fixture.edits);
  const lastEdit = () => page.evaluate(() => fixture.edits.at(-1));
  const column = (name) => page.locator(`.column[aria-label="${name}"]`);
  const order = (name) =>
    column(name).locator(".ticket.card").evaluateAll((cards) => cards.map((c) => c.dataset.id));
  const sheet = page.locator("#card-sheet");
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await mode("board");
    if (size === "phone") await page.locator('.column-tab[data-column="TODO"]').click();
    await page.locator('.ticket[data-id="ticket-3"]').click();
    await page.locator(size === "phone" ? "#card-line" : "#rename").waitFor();

    // The crown (T-623): a ticket it touched says what was done and whose
    // agent did it, on its card and its page, for an hour; the ticket that
    // wears it says so.
    await page.evaluate(() => {
      fixture.tickets[0].crown = true;
      fixture.tickets[3].crowned = { action: "moved", by: "T-0", at: Date.now() - 120000 };
      fixture.update();
    });
    await until(page, () => document.querySelector("#crown-line")?.textContent.includes("T-0’s agent moved this ticket · 2m ago"));
    assert.equal(await page.locator('.ticket.card[data-id="ticket-3"] .crown-word').textContent(), "moved · 2m");
    // On the key's line, before the key, never a line of its own (T-886).
    assert.equal(await page.locator('.ticket.card[data-id="ticket-3"] .ticket-meta').textContent(), "moved · 2m·T-3");
    // A phone draws one column at a time, and the crown's is the other one.
    if (size !== "phone")
      // The agent's state glyph leads the title (T-948), the crown after it.
      assert.equal(await page.locator('.ticket.card[data-id="ticket-0"] .ticket-title.crowned > .title-glyph:first-child + .crown-mark').count(), 1);
    await shot("crown-touched");
    // The ticket that wears it: the crown before its title on its card and
    // its page, the title in the crown's ink, and no line about it.
    await page.evaluate(() => {
      fixture.tickets[3].crown = true;
      fixture.update();
    });
    await page.locator(size === "phone" ? "#card-line #selection.crowned > bdi:first-child > .crown-mark:first-child" : "#selection.crowned #rename > .crown-mark:first-child").waitFor();
    assert.equal(await page.locator('.ticket.card[data-id="ticket-3"] .ticket-title.crowned > .crown-mark:first-child').count(), 1);
    assert.equal(
      await page.locator("#selection").evaluate((n) => getComputedStyle(n).color),
      await page.locator("#crown-line > .icon").evaluate((n) => getComputedStyle(n).color),
      "the title is in the crown's ink",
    );
    assert.doesNotMatch(await page.locator("#detail").textContent(), /Wears the crown ·/);
    await shot("crown-worn");
    await page.evaluate(() => {
      fixture.tickets[3].crowned.at = Date.now() - 2 * 3600000;
      fixture.update();
    });
    await until(page, () => !document.querySelector("#crown-line"));
    assert.equal(await page.locator('.ticket.card[data-id="ticket-3"] .crown-word').count(), 0, "an hour on, it is not news");
    await page.evaluate(() => {
      delete fixture.tickets[0].crown;
      delete fixture.tickets[3].crown;
      delete fixture.tickets[3].crowned;
      fixture.update();
    });
    await until(page, () => !document.querySelector(".crown-word, .crown-mark, .crowned"));

    // On phones the compact heading opens the sheet and Details starts Rename.
    const rename = page.locator(size === "phone" ? "#details-rename" : "#rename");
    if (size === "phone") await page.locator("#tab-details").click();
    // The title writes over itself: Escape puts it back and sends nothing.
    await rename.click();
    assert.equal(await page.evaluate(() => document.activeElement.id), "rename-title");
    assert.equal(await page.locator("#rename-title").inputValue(), "Agent task 3");
    assert.deepEqual(
      await page.locator("#rename-title").evaluate((n) => [n.selectionStart, n.selectionEnd]),
      [12, 12],
      "the caret starts at the end",
    );
    await page.locator("#rename-title").fill("");
    assert(await page.locator("#rename-save").isDisabled(), "a ticket needs a title");
    await page.locator("#rename-title").fill("Not this");
    await page.keyboard.press("Escape");
    await page.locator("#rename-form").waitFor({ state: "detached" });
    assert.equal(await page.locator("#selection").textContent(), "Agent task 3");
    assert.deepEqual(await edits(), []);
    // Enter saves: the page wears it at once, and the host's board agrees.
    await rename.click();
    await page.locator("#rename-title").fill("Renamed  from the\nphone");
    await shot("rename");
    await page.keyboard.press("Enter");
    assert.equal(await page.locator("#selection").textContent(), "Renamed from the phone");
    assert.deepEqual(await lastEdit(), { op: "rename", ticket: "ticket-3", title: "Renamed from the phone" });
    if (size !== "phone")
      assert.equal(await page.locator('.ticket[data-id="ticket-3"] .ticket-title').textContent(), "Renamed from the phone");

    // The line opens the sheet. A column moves it at the press; a tag goes
    // on, another on its group replaces it, and a press on the worn one
    // takes it off.
    assert.equal(await page.locator("#card-line .chip-column").textContent(), "TODO");
    if (size === "phone") {
      assert.equal(await page.locator("summary").filter({hasText: "Tags"}).textContent(), "Tagsnone");
      await page.locator("summary").filter({hasText: "Tags"}).click();
      assert.equal(await page.locator("#details-pane .tag-chip:enabled:visible").count(), 3);
    } else assert.equal(await page.locator("#card-line .add-tag").textContent(), "Tag");
    // The Details tab (T-1208) holds the sheet's choices in the page: a press
    // there moves the ticket as the sheet's does, and the tab before it is
    // the page again. The row's end opens the sheet too.
    assert.equal(await page.locator("#card-line .selection-key").textContent(), "T-3");
    await page.locator("#tab-details").click();
    await page.locator("#details-pane").waitFor();
    assert.equal(await page.locator("#tab-details").getAttribute("aria-selected"), "true");
    assert.equal(await page.locator("#prompt").count(), 0, "Details has no message box");
    assert.match(await page.locator("#details-facts").textContent(), /agent/i);
    if (size === "phone") await page.locator("summary").filter({hasText: "Column"}).click();
    assert(await page.locator('#details-pane input[name="details-column"][value="TODO"]').isChecked());
    await page.locator('#details-pane input[name="details-column"][value="IN PROGRESS"]').check();
    assert.deepEqual(await lastEdit(), { op: "move", ticket: "ticket-3", column: "IN PROGRESS" });
    await page.locator('#details-pane input[name="details-column"][value="TODO"]').check();
    assert.deepEqual(await lastEdit(), { op: "move", ticket: "ticket-3", column: "TODO" });
    if (size === "phone") {
      const short = await page.locator("#details-pane").evaluate((node) =>
        [...node.querySelectorAll("button, input")]
          .filter((n) => n.getClientRects().length && n.type !== "radio" && n.getBoundingClientRect().height < 44)
          .map((n) => n.id || n.textContent),
      );
      assert.deepEqual(short, []);
    }
    assert.deepEqual(await page.evaluate(() => {
      const view = document.querySelector("#details");
      return [view.scrollWidth <= view.clientWidth, document.documentElement.scrollWidth <= innerWidth,
        [...view.querySelectorAll("*")].filter((n) => n.getBoundingClientRect().right > view.getBoundingClientRect().right + 0.5).length];
    }), [true, true, 0], "Details is as wide as the page");
    await shot("details-tab");
    await page.locator("#tab-terminal, #tab-chat").first().click();
    await page.locator("#details-pane").waitFor({ state: "detached" });
    await until(page, () => document.querySelector("#card-line .chip-column").textContent === "TODO");
    await page.locator(size === "phone" ? "#card-line" : "#ticket-more").click();
    await sheet.waitFor({ state: "visible" });
    await page.locator("#card-done").click();
    await sheet.waitFor({ state: "hidden" });
    await page.locator("#card-line").click();
    await sheet.waitFor({ state: "visible" });
    assert.equal(await page.locator("#card-heading").textContent(), "T-3");
    assert(await sheet.getByRole("radio", { name: "TODO", exact: true }).isChecked());
    await sheet.getByRole("radio", { name: "DONE", exact: true }).check();
    assert.deepEqual(await lastEdit(), { op: "move", ticket: "ticket-3", column: "DONE" });
    await until(page, () => document.querySelector("#card-line .chip-column").textContent === "DONE");
    await sheet.getByRole("button", { name: "BUG", exact: true }).click();
    assert.deepEqual(await lastEdit(), { op: "tag", ticket: "ticket-3", group: 1, name: "BUG" });
    await sheet.getByRole("button", { name: "FEATURE", exact: true }).click();
    await sheet.getByRole("button", { name: "QUESTION", exact: true }).click();
    await until(page, () => document.querySelectorAll("#card-sheet .tag-chip[aria-pressed=true]").length === 2);
    assert.deepEqual(await sheet.locator(".tag-chip[aria-pressed=true]").allTextContents(), ["FEATURE", "QUESTION"]);
    await sheet.getByRole("button", { name: "QUESTION", exact: true }).click();
    assert.deepEqual(await lastEdit(), { op: "tag", ticket: "ticket-3", group: 2 });
    await until(page, () => document.querySelectorAll("#card-sheet .tag-chip[aria-pressed=true]").length === 1);
    if (size === "phone") {
      const short = await sheet.evaluate((node) =>
        [...node.querySelectorAll("button, input")]
          .filter((n) => n.getClientRects().length && n.type !== "radio" && n.getBoundingClientRect().height < 44)
          .map((n) => n.id || n.textContent),
      );
      assert.deepEqual(short, []);
    }
    await shot("card-sheet");

    // Refused: the sheet says why, and the board's own word puts it back.
    await page.evaluate(() => {
      fixture.editDisposition = "rejected";
    });
    // `check()` would insist it stays checked; a refusal is the board saying no.
    await sheet.getByRole("radio", { name: "IN PROGRESS", exact: true }).click();
    await until(page, () => document.querySelector("#card-sheet .compose-error")?.textContent.includes("Not moved"));
    assert.equal(
      await sheet.locator(".compose-error").textContent(),
      "Not moved: worktree unmerged — merge before DONE",
    );
    await until(page, () => document.querySelector("#card-sheet input[value=DONE]").checked);
    await shot("card-sheet-refused");
    await page.locator("#card-done").click();
    await sheet.waitFor({ state: "hidden" });
    assert.equal(await page.evaluate(() => document.activeElement.id), "card-line");
    if (size === "phone") {
      await page.locator("#tab-details").click();
      assert.equal(await page.locator("summary").filter({hasText: "Tags"}).textContent(), "TagsFEATURE");
      await page.locator("summary").filter({hasText: "Tags"}).click();
      assert.deepEqual(await page.locator('#details-pane .tag-chip[aria-pressed=true]').allTextContents(), ["FEATURE"]);
    } else assert.deepEqual(await page.locator("#card-line .tag").allTextContents(), ["FEATURE"]);
    await page.evaluate(() => {
      fixture.editDisposition = "edited";
    });
    // Two of them the Details tab's moves, there and back.
    assert.equal((await edits()).length, 9);

    // Where the columns sit side by side, a card drags to its place.
    if (size !== "desktop")
      assert.equal(await page.locator(".ticket.card[draggable=true]").count(), 0, "stacked columns move through the sheet");
    else {
      await overview();
      await closeOverlay();
      assert.equal(await page.locator('.ticket.card[data-id="ticket-5"]').getAttribute("draggable"), "true");
      await page.locator('.ticket.card[data-id="ticket-5"]').dragTo(page.locator('.ticket.card[data-id="ticket-0"]'), {
        targetPosition: { x: 40, y: 4 },
      });
      assert.deepEqual(await lastEdit(), { op: "move", ticket: "ticket-5", column: "IN PROGRESS", before: "ticket-0" });
      await until(page, () =>
        document.querySelector('.column[aria-label="IN PROGRESS"] .ticket.card')?.dataset.id === "ticket-5");
      await toast("Moved T-5 to IN PROGRESS");
      // A reorder in its own column is a move to its slot there, and a
      // drop where the card already is sends nothing.
      const todo = await order("TODO");
      await page.locator(`.ticket.card[data-id="${todo[1]}"]`).dragTo(column("TODO").locator(".column-label"));
      assert.deepEqual(await lastEdit(), { op: "move", ticket: todo[1], column: "TODO", before: todo[0] });
      await until(page, (want) => document.querySelector('.column[aria-label="TODO"] .ticket.card')?.dataset.id === want, todo[1]);
      const sent = (await edits()).length;
      await page.locator(`.ticket.card[data-id="${todo[1]}"]`).dragTo(column("TODO").locator(".column-label"));
      assert.equal((await edits()).length, sent, "a drop where the card already is sends nothing");
      assert.equal(await page.locator(".drop-target, .drop-before, .drop-end").count(), 0, "no marker outlives the drag");
      await shot("dragged");
    }

    // The terminal away: no title to press, no line to open.
    await overview();
    await closeOverlay();
    if (size === "phone") await page.locator('.column-tab[data-column="DONE"]').click();
    await page.locator('.ticket[data-id="ticket-3"]').click();
    await page.locator(size === "phone" ? "#card-line" : "#rename").waitFor();
    await page.evaluate(() => {
      fixture.refuse = true;
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#shell").dataset.link === "asleep");
    if (size === "phone") await page.locator("#tab-details").click();
    assert.equal(await page.locator("#rename, #details-rename, #card-line").count(), 0);
    assert.equal(await page.locator("#selection").textContent(), "Renamed from the phone");
    if (size === "desktop")
      assert.equal(await page.locator(".ticket.card[draggable=true]").count(), 0, "nothing drags while away");
    // An older host, live again, offers none of it.
    await page.evaluate(() => {
      fixture.refuse = false;
      fixture.features = fixture.features.filter((f) => !["rename", "move", "tag"].includes(f));
    });
    await connected();
    assert.equal(await page.locator("#rename, #details-rename, #card-line, .ticket.card[draggable=true]").count(), 0);
    assert.deepEqual(await page.locator(size === "phone" ? "#detail .phone-meta .chip-column" : "#detail .chips .chip").allTextContents(), ["DONE"]);
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: rename, the column-and-tags sheet, refusal, drag and drop, away and an older host passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-edit-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// Where a ticket's code lives (T-642), as the TUI says it and sets it: a
// worktree's mark on its card and its branch row on its page, a choice not
// cut yet as a chip, and the card sheet's Workspace choice while it is open,
// refused in the host's words and said rather than offered once settled.
async function workspaceFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    window.fixture.features.push("rename", "move", "tag", "workspace");
    window.fixture.tickets[3].workspace = { kind: "shared", open: true };
    window.fixture.tickets[5].workspace = { kind: "worktree", branch: "msmn/T-5-agent-task-5", state: "ahead", ahead: 2 };
  });
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const overview = async () => {
    if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
    if (size === "desktop") await dismissBoardBackdrop(page);
  };
  const shot = (name) =>
    page.screenshot({ path: path.join(output, `${engineName}-${size}-${name}.png`) });
  const lastEdit = () => page.evaluate(() => fixture.edits.at(-1));
  const sheet = page.locator("#card-sheet");
  const mark = (id) => page.locator(`.ticket.card[data-id="${id}"] .wt-mark`);
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await page.locator('button[data-mode="board"]').locator("visible=true").click();
    if (size === "phone") await page.locator('.column-tab[data-column="TODO"]').click();

    // A cut worktree marks its card as the TUI's does; a shared checkout none.
    assert.equal(await mark("ticket-5").textContent(), "↑commits to merge");
    assert.match(await mark("ticket-5").getAttribute("class"), /wt-ready/);
    assert.equal(await mark("ticket-3").count(), 0);

    // Its page says the branch and what it waits on, and the sheet says
    // why the choice is settled rather than offering it.
    await page.locator('.ticket[data-id="ticket-5"]').click();
    await page.locator("#card-line .wt-mark").waitFor();
    assert.equal(await page.locator("#card-line .wt-mark").textContent(), "↑2commits to merge · msmn/T-5-agent-task-5 · 2 to merge");
    assert.match(await page.locator("#card-line .wt-mark").getAttribute("class"), /wt-ready/);
    await shot("workspace-cut");
    await page.locator("#card-line").click();
    await sheet.waitFor({ state: "visible" });
    await page.locator("#workspace-line").waitFor();
    assert.equal(await page.locator("#workspace-line .workspace-branch").textContent(), "msmn/T-5-agent-task-5");
    assert.equal(await page.locator("#workspace-line .workspace-state").textContent(), "2 to merge");
    assert(await sheet.getByRole("radio", { name: "Shared checkout", exact: true }).isDisabled());
    assert(await sheet.getByRole("radio", { name: "Own worktree", exact: true }).isChecked());
    assert.equal(await page.locator("#card-workspace .field-note").textContent(), "Its worktree is cut, so this stays.");
    await page.locator("#card-done").click();
    await sheet.waitFor({ state: "hidden" });
    await page.waitForTimeout(510);

    // A ticket not started: its choice is a chip, and the sheet sets it at
    // the press. The card wears the pick at once.
    await overview();
    await page.locator('.ticket[data-id="ticket-3"]').click();
    await page.locator("#card-line").waitFor();
    assert.equal(await page.locator("#card-line .wt-mark").count(), 0, "a shared checkout wears no glyph");
    assert.equal(await page.locator("#workspace-line").count(), 0);
    assert.equal(await page.locator("#card-line-hint").textContent(), "Move or tag this ticket, or choose its workspace");
    await page.locator("#card-line").click();
    await sheet.waitFor({ state: "visible" });
    assert.equal(await page.locator("#workspace-line").count(), 0, "no branch yet");
    assert(await sheet.getByRole("radio", { name: "Shared checkout", exact: true }).isChecked());
    await sheet.getByRole("radio", { name: "Own worktree", exact: true }).check();
    assert.deepEqual(await lastEdit(), { op: "workspace", ticket: "ticket-3", worktree: true });
    await until(page, () => document.querySelector("#card-line .wt-mark")?.classList.contains("wt-dormant"));
    assert.equal(await page.locator("#card-workspace .field-note").textContent(), "Its worktree is cut when its agent starts.");
    if (size !== "phone" || !(await page.locator("#back").isVisible()))
      await until(page, () => document.querySelector('.ticket.card[data-id="ticket-3"] .wt-mark')?.classList.contains("wt-dormant"));
    if (size === "phone") {
      const short = await sheet.evaluate((node) =>
        [...node.querySelectorAll("button, input")]
          .filter((n) => n.getClientRects().length && n.type !== "radio" && n.getBoundingClientRect().height < 44)
          .map((n) => n.id || n.textContent),
      );
      assert.deepEqual(short, []);
    }
    await shot("workspace-sheet");

    // Refused: the sheet says why in the host's words, and the board's own
    // word puts the pick back.
    await page.evaluate(() => {
      fixture.editDisposition = "rejected";
      fixture.editRefusal = "workspace locked — an agent is running on this ticket";
    });
    await sheet.getByRole("radio", { name: "Shared checkout", exact: true }).click();
    await until(page, () => document.querySelector("#card-sheet .compose-error")?.textContent.includes("Workspace not changed"));
    assert.equal(
      await sheet.locator(".compose-error").textContent(),
      "Workspace not changed: workspace locked — an agent is running on this ticket",
    );
    await until(page, () => document.querySelector("#card-sheet input[value=worktree]").checked);
    await page.locator("#card-done").click();
    await sheet.waitFor({ state: "hidden" });

    // Once its agent runs the host closes the choice: the chip stays, and
    // the sheet no longer offers it.
    await page.evaluate(() => {
      fixture.tickets[3].workspace.open = false;
      fixture.update();
    });
    await page.locator("#card-line").click();
    await sheet.waitFor({ state: "visible" });
    await until(page, () => document.querySelector("#card-workspace").disabled);
    assert.equal(await page.locator("#card-workspace .field-note").textContent(), "Its agent is running there, so this stays.");
    await page.locator("#card-done").click();
    await sheet.waitFor({ state: "hidden" });

    // An older host sends no workspace and takes none: nothing is said.
    await page.evaluate(() => {
      for (const t of fixture.tickets) delete t.workspace;
      fixture.features = fixture.features.filter((f) => f !== "workspace");
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#connection").textContent === "Connected" && !document.querySelector("#card-line .wt-mark"));
    await page.locator("#card-line").click();
    await sheet.waitFor({ state: "visible" });
    assert.equal(await page.locator("#card-workspace").count(), 0);
    await page.locator("#card-done").click();
    assert.equal(await page.locator(".wt-mark, #workspace-line").count(), 0);
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: the worktree mark, the branch row, the workspace choice, its refusal and lock, and an older host passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-workspace-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// Archive from Actions or Details, the board's `a a`: on confirmation
// the card leaves and the page with it, the toast's Restore brings
// it back, an awake agent holds it on the board, an idle one is parked
// first (T-1090), a refusal is said in the host's words, and an older host
// offers nothing.
async function archiveFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => window.fixture.features.push("rename", "move", "tag", "archive", "park"));
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const overview = async () => {
    if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
    if (size === "desktop") await dismissBoardBackdrop(page);
  };
  const shot = (name) =>
    page.screenshot({ path: path.join(output, `${engineName}-${size}-${name}.png`) });
  const lastEdit = () => page.evaluate(() => fixture.edits.at(-1));
  const sheet = page.locator("#card-sheet");
  const card = (id) => page.locator(`.ticket.card[data-id="${id}"]`);
  const editCount = () => page.evaluate(() => fixture.edits.length);
  const arm = async (surface, key) => {
    const before = await editCount();
    const phonePane = size === "phone" && await surface.getAttribute("id") === "details-pane";
    await surface.getByRole("button", { name: phonePane ? "Archive this ticket" : "Archive", exact: true }).click();
    await surface.getByRole("group", { name: `Archive ${key}?`, exact: true }).waitFor();
    assert.equal(await editCount() - before, 0, "opening the confirmation sends zero edits");
    return before;
  };
  const confirm = async (surface, before) => {
    const surfaceId = await surface.getAttribute("id");
    await page.waitForTimeout(510);
    await surface.getByRole("button", { name: "Archive ticket", exact: true }).click();
    const sent = await editCount() - before;
    assert.equal(sent, 1, "confirm sends exactly one edit");
    assert.deepEqual(await lastEdit(), { op: "archive", ticket: "ticket-3" });
    console.log(`${engineName} ${size} ${surfaceId}: first tap 0 archive requests, confirm ${sent}`);
  };
  const open = async (id) => {
    await overview();
    await card(id).click();
    await page.locator("#card-line").waitFor();
    await page.locator("#card-line").click();
    await sheet.waitFor({ state: "visible" });
  };
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await page.locator('button[data-mode="board"]').locator("visible=true").click();
    if (size === "phone") await page.locator('.column-tab[data-column="TODO"]').click();

    // An agent awake holds its ticket on the board, as at the desk.
    await open("ticket-5");
    assert(await page.locator("#card-archive").isDisabled());
    assert.equal(await page.locator(".card-archive .field-note").textContent(), "Its agent is awake. Archive it once the agent sleeps.");
    assert.equal(await page.locator("#card-park").count(), 0, "a working agent offers no park");
    await page.locator("#card-done").click();
    await sheet.waitFor({ state: "hidden" });

    // Its turn ended: the sheet parks it (T-1090), the card wears it asleep,
    // and the archive the agent held is open in the same sheet.
    await page.evaluate(() => {
      fixture.tickets[5].agent.state = "idle";
      fixture.update();
    });
    await open("ticket-5");
    assert.equal((await page.locator("#card-park").textContent()).trim(), "Park codex");
    assert.equal(await page.locator(".card-archive .field-note").textContent(), "Its agent is awake. Park it first.");
    if (size === "phone") {
      const height = await page.locator("#card-park").evaluate((n) => n.getBoundingClientRect().height);
      assert(height >= 44, `the park press is ${height}px`);
    }
    await shot("park-sheet");
    await page.waitForTimeout(510);
    await page.locator("#card-park").click();
    assert.deepEqual(await lastEdit(), { op: "park", ticket: "ticket-5", session: "session-5" });
    await until(page, () => document.querySelector("#toast")?.textContent.includes("Parked codex on T-5"));
    await page.locator("#card-park").waitFor({ state: "detached" });
    assert.equal(await page.locator("#card-archive").isDisabled(), false);
    assert.equal(await page.locator(".card-archive .field-note").count(), 0);
    await page.waitForTimeout(510);
    const beforeWake = await arm(sheet, "T-5");
    await page.evaluate(() => {
      fixture.tickets[5].agent.state = "working";
      fixture.update();
    });
    await sheet.getByRole("button", { name: "Archive", exact: true, disabled: true }).waitFor();
    assert.equal(await sheet.getByRole("button", { name: "Archive ticket" }).count(), 0);
    assert.equal(await editCount(), beforeWake);
    await page.locator("#card-done").click();
    await sheet.waitFor({ state: "hidden" });
    await page.waitForTimeout(510);

    // A ticket with none: the line says it archives, and the press takes
    // the card off the board, the sheet and the page with it.
    await overview();
    await card("ticket-3").click();
    await page.locator("#card-line").waitFor();
    assert.equal(await page.locator("#card-line-hint").textContent(), "Move, tag or archive this ticket");
    await page.locator(size === "phone" ? "#card-line" : "#ticket-more").click();
    await sheet.waitFor({ state: "visible" });
    assert.equal(await page.locator(".card-archive .field-note").count(), 0);
    if (size === "phone") {
      const height = await page.locator("#card-archive").evaluate((n) => n.getBoundingClientRect().height);
      assert(height >= 44, `the archive press is ${height}px`);
    }
    await shot("archive-sheet");
    const beforeArchive = await arm(sheet, "T-3");
    await shot("archive-confirm");
    await sheet.getByRole("button", { name: "Cancel" }).click();
    await page.waitForTimeout(510); // Archive expands back over Cancel.
    await arm(sheet, "T-3");
    await page.locator("#card-done").click();
    await sheet.waitFor({ state: "hidden" });
    await page.locator(size === "phone" ? "#card-line" : "#ticket-more").click();
    await arm(sheet, "T-3");
    assert.equal(await editCount(), beforeArchive, "cancel and closing the sheet send nothing");
    await confirm(sheet, beforeArchive);
    await sheet.waitFor({ state: "hidden" });
    await card("ticket-3").waitFor({ state: "detached" });
    if (size === "phone") assert.equal(await page.locator("#back").isVisible(), false, "the page went back to the list");
    await until(page, () => document.querySelector("#toast")?.textContent.includes("Archived T-3"));
    await shot("archive-toast");

    // The toast's Restore brings it back to its column.
    await page.waitForTimeout(510);
    await page.locator("#toast-action").click();
    assert.deepEqual(await lastEdit(), { op: "archive", ticket: "ticket-3", restore: true });
    await card("ticket-3").waitFor();
    await until(page, () => document.querySelector("#toast")?.textContent.includes("Restored T-3"));

    // Refused: the card comes back and the toast says why in the host's words.
    await page.evaluate(() => {
      fixture.editDisposition = "rejected";
      fixture.editRefusal = "sessions still awake — sleep them first";
    });
    await overview();
    await card("ticket-3").click();
    await page.locator("#tab-details").click();
    const details = page.locator("#details-pane");
    const beforeDetails = await arm(details, "T-3");
    await page.locator("#tab-terminal, #tab-chat").first().click();
    await page.locator("#tab-details").click();
    await arm(details, "T-3");
    await confirm(details, beforeDetails);
    await until(page, () => document.querySelector("#toast")?.textContent.includes("Not archived"));
    assert.equal(await page.locator("#toast").textContent(), "Not archived: sessions still awake — sleep them first");
    await card("ticket-3").waitFor();
    await page.waitForTimeout(510);
    await page.evaluate(() => {
      fixture.editDisposition = "edited";
    });

    // An older host takes no archive: the sheet offers none.
    await open("ticket-3");
    const beforeReconnect = await arm(sheet, "T-3");
    await page.evaluate(() => {
      fixture.features = fixture.features.filter((f) => f !== "archive");
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#connection").textContent === "Connected" &&
      document.querySelector("#card-line-hint")?.textContent === "Move or tag this ticket");
    if (!await sheet.isVisible()) await page.locator(size === "phone" ? "#card-line" : "#ticket-more").click();
    assert.equal(await sheet.getByRole("button", { name: "Archive ticket" }).count(), 0);
    assert.equal(await editCount(), beforeReconnect);
    assert.equal(await page.locator("#card-archive").count(), 0);
    assert.equal(await page.locator("#card-line-hint").textContent(), "Move or tag this ticket");
    await page.locator("#card-done").click();
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: archive held by an awake agent, an idle one parked, archived, restored, refused, and an older host passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-archive-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// The crown from a ticket's card sheet (T-1182), the board's `^o`: put on,
// moved to another ticket with the one it leaves named, given back by the
// toast's Undo, taken off, refused in the host's words, and an older host
// offers nothing.
async function crownFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => window.fixture.features.push("move", "tag", "crown"));
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const overview = async () => {
    if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
    if (size === "desktop") await dismissBoardBackdrop(page);
  };
  const shot = (name) =>
    page.screenshot({ path: path.join(output, `${engineName}-${size}-${name}.png`) });
  const lastEdit = () => page.evaluate(() => fixture.edits.at(-1));
  const wearers = () => page.evaluate(() => fixture.tickets.filter((t) => t.crown).map((t) => t.id));
  const toast = (words) => until(page, (w) => document.querySelector("#toast")?.textContent.includes(w), words);
  const sheet = page.locator("#card-sheet");
  const press = page.locator("#card-crown");
  const open = async (id) => {
    await overview();
    if (size === "tablet") await page.waitForTimeout(510);
    await page.locator(`.ticket.card[data-id="${id}"]`).click();
    await page.locator("#card-line").waitFor();
    await page.locator("#card-line").click();
    await sheet.waitFor({ state: "visible" });
    await page.waitForTimeout(510);
  };
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    // One running crown with no independent attention. An older host omits
    // the notice. The same card moves between Inbox groups on live updates.
    const crownCard = page.locator('.ticket[data-id="ticket-0"]');
    const need = page.locator('.need').filter({ has: crownCard });
    const reason = "Wake held · turn in progress";
    await page.evaluate(() => {
      const t = fixture.tickets[0];
      fixture.tickets = [t, fixture.tickets[6]];
      Object.assign(t, { crown: true, title: "Fix OSC-11 detection", key: "T-3", tags: [] });
      t.agent.since = Date.now() - 720000;
      fixture.update();
    });
    await until(page, () => document.querySelectorAll(".ticket[data-id]").length === 2);
    assert.equal(await need.count(), 0);
    await page.evaluate((reason) => {
      fixture.tickets[0].crown_wake_notice = reason;
      fixture.update();
    }, reason);
    await need.waitFor();
    assert.equal(await need.locator(".card-hand-text").textContent(), reason);
    assert.equal(await need.locator(".spin").count(), 1);
    assert.equal(await need.locator("button").count(), 1, "only the card opens");
    await shot("wake-held-inbox");
    await page.waitForTimeout(510);
    await page.locator('.ticket[data-id="ticket-6"]').click();
    assert.deepEqual(errors, [], "opening the worker while the crown needs you");
    await page.locator("#needs-mark").click();
    const elsewhere = page.locator("#needs-sheet button.needs-row");
    assert.match(await elsewhere.locator(".needs-row-name").textContent(), /T-3 · Fix OSC-11 detection/);
    assert.equal(await elsewhere.locator(".needs-row-why").textContent(), reason);
    await elsewhere.click();
    await overview();
    await pressMode(page, "board");
    if (size === "phone") await page.locator('.column-tab[data-column="IN PROGRESS"]').click();
    assert.equal(await crownCard.locator(".card-hand-text").textContent(), reason);
    await shot("wake-held-board");
    await pressMode(page, "agents");
    await page.evaluate(() => {
      const t = fixture.tickets[0];
      t.agent.state = "needs attention";
      t.crown_wake_notice = "Wake held · plan review";
      t.hand = { reason: "Which branch?", more: 1 };
      fixture.update();
    });
    await until(page, (want) => document.querySelector(".need .card-hand-more")?.textContent.trim() === want, size === "phone" ? "2 hands" : "+1");
    assert.equal(await need.locator(".card-hand-text").textContent(), "Which branch?");
    assert.equal(await page.locator(".needs .ticket").count(), 1);
    await page.evaluate(() => { delete fixture.tickets[0].hand; fixture.update(); });
    await until(page, () => document.querySelector(".need .card-hand-text")?.textContent === "Wake held · plan review");
    await page.evaluate(() => { delete fixture.tickets[0].crown_wake_notice; fixture.update(); });
    await need.locator(".card-hand-text").waitFor({ state: "detached" });
    assert.equal(await need.count(), 1);
    await page.evaluate((reason) => {
      fixture.tickets[0].agent.state = "working";
      fixture.tickets[0].crown_wake_notice = reason;
      fixture.update();
    }, reason);
    await until(page, (r) => document.querySelector(".need .card-hand-text")?.textContent === r, reason);
    await page.evaluate(() => localStorage.setItem("fixture-relay-down", "1"));
    await page.reload();
    await need.waitFor();
    assert.equal(await need.locator(".card-hand-text").textContent(), reason);
    assert.equal(await need.locator(".need-note, .need-actions").count(), 0);
    await shot("wake-held-offline");
    assert.notEqual(await page.locator("#link-pill .pill-word").textContent(), "Live");
    await page.evaluate(() => localStorage.removeItem("fixture-relay-down"));
    await page.reload();
    await until(page, () => document.querySelector("#link-pill .pill-word")?.textContent === "Live");
    await need.waitFor({ state: "detached" });
    assert.equal(await crownCard.locator(".card-hand-text").count(), 0);
    await page.locator('button[data-mode="board"]').locator("visible=true").click();
    if (size === "phone") await page.locator('.column-tab[data-column="TODO"]').click();

    // Nobody wears it: when the host reports no CROWN.md yet, the sheet notes
    // that the crown gets basic board rules only; once CROWN.md exists (or on
    // an older host), no note is shown, and the press puts the crown on at once.
    await page.evaluate(() => {
      fixture.hasCrownDocs = false;
      fixture.update();
    });
    await open("ticket-3");
    assert.equal(await page.locator("#card-line-hint").textContent(), "Move, tag or crown this ticket");
    assert.equal((await press.textContent()).trim(), "Wear the crown");
    assert.equal(
      await page.locator(".card-crown .field-note").textContent(),
      "No CROWN.md yet — basic board rules only until you add a playbook at the desk.",
    );
    await page.evaluate(() => {
      fixture.hasCrownDocs = true;
      fixture.update();
    });
    await until(page, () => document.querySelectorAll(".card-crown .field-note").length === 0);
    assert.equal(await page.locator(".card-crown .field-note").count(), 0, "nobody wears it to name");
    if (size === "phone") {
      const height = await press.evaluate((n) => n.getBoundingClientRect().height);
      assert(height >= 44, `the crown press is ${height}px`);
    }
    await page.waitForTimeout(510);
    await press.click();
    assert.deepEqual(await lastEdit(), { op: "crown", ticket: "ticket-3", on: true });
    await sheet.waitFor({ state: "hidden" });
    await page.locator("#selection.crowned").waitFor();
    await toast("T-3 wears the crown");
    assert.deepEqual(await wearers(), ["ticket-3"]);

    // Another ticket: the sheet names the one it leaves, and Undo gives it back.
    await open("ticket-5");
    assert.equal(await press.count(), 0, "the sheet offers no move of a crown another ticket wears");
    assert.equal(await page.locator(".card-crown").count(), 0);
    await shot("crown-sheet");
    await page.keyboard.press("Escape");
    await sheet.waitFor({ state: "hidden" });
    assert.deepEqual(await wearers(), ["ticket-3"]);

    // On the ticket that wears it, the press takes it off.
    await open("ticket-3");
    assert.equal((await press.textContent()).trim(), "Take the crown off");
    assert.equal(await page.locator(".card-crown .field-note").count(), 0);
    await press.click();
    assert.deepEqual(await lastEdit(), { op: "crown", ticket: "ticket-3", on: false });
    await toast("Took the crown off T-3");
    assert.deepEqual(await wearers(), []);
    await until(page, () => !document.querySelector("#selection.crowned"));

    // Refused: the host's words, and the crown it never moved stays off.
    await page.evaluate(() => {
      fixture.editDisposition = "rejected";
      fixture.editRefusal = "its agent was started by the crown — a crown-started ticket cannot be crowned";
    });
    await open("ticket-5");
    await press.click();
    await toast("Not crowned");
    assert.equal(await page.locator("#toast").textContent(), "Not crowned: its agent was started by the crown — a crown-started ticket cannot be crowned");
    await until(page, () => !document.querySelector("#selection.crowned"));
    assert.deepEqual(await wearers(), []);
    await page.evaluate(() => {
      fixture.editDisposition = "edited";
    });

    // T-1613: a board joined from another machine has no sessions here, so
    // its sheet offers no crown (nor workspace) though the host's features
    // name them; a viewer's board offers no New ticket either.
    await page.evaluate(() => {
      fixture.contentOnly = true;
      fixture.update();
    });
    await open("ticket-3");
    assert.equal(await press.count(), 0, "a joined board offers no crown");
    assert.equal(await page.locator("#card-workspace").count(), 0, "nor a workspace");
    await page.locator("#card-done").click();
    await sheet.waitFor({ state: "hidden" });
    const news = page.locator("#new-ticket-fab, #empty-new, .new-ticket");
    assert.equal(await news.evaluateAll((all) => all.filter((n) => !n.disabled).length) > 0, true, "a contributor files");
    await page.evaluate(() => {
      fixture.readOnly = true;
      fixture.update();
    });
    await until(page, () => [...document.querySelectorAll("#new-ticket-fab, #empty-new, .new-ticket")].every((n) => n.disabled));
    assert.equal(await page.locator(".add-to-column").count(), 0, "a viewer adds to no column");
    await page.evaluate(() => {
      fixture.readOnly = false;
      fixture.contentOnly = false;
      fixture.update();
    });

    // An older host takes no crown: the sheet offers none.
    await page.evaluate(() => {
      fixture.features = fixture.features.filter((f) => f !== "crown");
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#connection").textContent === "Connected");
    await open("ticket-3");
    assert.equal(await press.count(), 0);
    assert.equal(await page.locator("#card-line-hint").textContent(), "Move or tag this ticket");
    await page.locator("#card-done").click();
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: crown put on, moved, undone, taken off, refused, a joined board, and an older host passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-crown-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// A pairing QR (T-497): the code arrives in the link's fragment, fills the
// field, leaves the address bar, and still waits for Connect.
// A batch, or a question that takes several choices, is answered whole on
// the ticket (T-571): radios and ticks, words in place of either, one Submit
// carrying one answer per question, the T-567 receipts, the form kept through
// a retry, and an older host leaving the dialog to the pane.
// A submit receipt can arrive while the phone still awaits an older page.
// A held reply makes the first paint observable. Count actual writes, including
// Escape and away mail, even when a different button takes Send's place.
async function sendOnceFlow(browser, engine, size, viewport) {
  const failures = [];
  async function check(name, run) {
    const context = await browser.newContext({ viewport, hasTouch: size === "phone", reducedMotion: "reduce", serviceWorkers: "block" });
    await context.addInitScript(fixture);
    await context.addInitScript(name => {
      const f = fixture;
      f.features.push("start", "resume", "mail_prompts", "ask_pictures", "ticket_detail");
      if (name !== "preview") f.features.push("transcript", "keys");
      f.disposition = "hold";
      f.transcript = [{ at: 0, kind: "reply", text: "The patch is ready for review." }];
      localStorage.setItem("mesophon-away-explained", "1");
    }, name);
    const page = await context.newPage();
    page.setDefaultTimeout(6000);
    const errors = [];
    page.on("pageerror", error => errors.push(String(error)));
    const box = page.locator("#prompt"), send = page.locator("#send");
    const shot = label => page.screenshot({ path: path.join(output, `send-once-${label}.png`) });
    const release = status => page.evaluate(s => fixture.releasePrompt(s), status);
    const write = async words => { await box.fill(words); await send.click(); };
    const photo = async () => {
      const before = await box.inputValue();
      await page.locator("#prompt-picture").setInputFiles({ name: "photo.png", mimeType: "image/png", buffer: noisePng(64, 48) });
      await until(page, text => document.querySelector("#prompt").value !== text, before, 5000);
    };
    try {
      await page.goto(origin);
      await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
      await page.getByRole("button", { name: "Connect", exact: true }).click();
      await page.locator('.ticket[data-id="ticket-0"]').first().click();
      await box.waitFor();
      await run({ page, box, send, shot, release, write, photo });
      assert.deepEqual(errors, []);
    } catch (cause) {
      await shot("failed-" + name);
      failures.push(new Error(name, { cause }));
    } finally { await context.close(); }
  }

  await check("first paint", async ({ page, box, send, write, shot, release }) => {
    const text = "Run the checks on this branch";
    await write(text);
    const rows = page.locator("#chat .chat-prompt").filter({ hasText: text });
    assert.equal(await rows.count(), 1);
    assert.equal(await box.inputValue(), "");
    await shot("pending");
    await page.evaluate(text => {
      fixture.transcript.push({ at: 10, kind: "prompt", text });
      fixture.update();
    }, text);
    await page.locator("#chat .chat-prompt:not(.chat-ghost)").waitFor();
    assert.equal(await rows.count(), 1);
    assert.equal(await box.inputValue(), "");
    await box.focus();
    await page.keyboard.insertText("Now run the build");
    await release("submitted");
    assert.equal(await box.inputValue(), "Now run the build");
    await send.click();
    assert.deepEqual(await page.evaluate(() => fixture.prompts.map(p => p.text)), [text, "Now run the build"]);
    await release("rejected");
    assert.equal(await box.inputValue(), "Now run the build");
    await shot("refusal");
  });

  await check("checking", async ({ page, box, send, write }) => {
    await write("Check visibility");
    await page.evaluate(() => { fixture.holdAll = true; document.dispatchEvent(new Event("visibilitychange")); });
    assert.equal(await box.inputValue(), "");
    assert(await send.isDisabled());
    // A submit event, not requestSubmit(): the masked field is empty and
    // `required`, so validation would stop requestSubmit() before the store.
    await page.evaluate(() => document.querySelector("#prompt-form").dispatchEvent(new SubmitEvent("submit", { cancelable: true })));
    assert.deepEqual(await page.evaluate(() => [fixture.prompts.length, fixture.deposits.length]), [1, 0]);
    await page.evaluate(() => { fixture.holdAll = false; fixture.update(); fixture.releasePrompt("unknown"); });
    assert.equal(await box.inputValue(), "Check visibility");
  });

  await check("stopped", async ({ page, box, send, write, release }) => {
    await write("Do not resume");
    await page.evaluate(() => {
      Object.assign(fixture.tickets[0].agent, { state: "exited", promptable: false });
      fixture.update();
    });
    const resume = page.locator("#resume-agent");
    await resume.waitFor();
    assert(await resume.isDisabled());
    assert(await send.isDisabled());
    assert.equal(await box.inputValue(), "");
    await release("rejected");
    await page.waitForTimeout(510);
    await resume.click();
    assert.equal(await page.evaluate(() => fixture.resumes[0].prompt), "Do not resume");
  });

  await check("preview", async ({ page, box, write, release, shot }) => {
    await write("Check the preview");
    assert.equal(await page.locator("#sending-row:visible").count(), 1);
    assert.equal(await page.locator("#sending-text").textContent(), "Check the preview");
    assert(await page.locator("#delivery").isHidden());
    assert.equal(await box.inputValue(), "");
    await shot("preview");
    await release("submitted");
    assert(await page.locator("#sending-row").isHidden());
    assert(await page.locator("#delivery").isVisible());
  });

  await check("photos", async ({ page, box, send, photo, release, shot }) => {
    await photo();
    await send.click();
    await until(page, () => fixture.prompts.length === 1);
    assert.equal(await page.locator(".composer-pics").count(), 0);
    await photo();
    assert.equal((await box.inputValue()).trim(), "[Image #2]");
    await release("rejected");
    const swap = page.locator("#swap-returned");
    assert.equal((await page.locator("#returned-text").textContent()).trim(), "[Image #1]");
    await page.evaluate(() => fixture.holdUploads = true);
    await send.click();
    await until(page, () => fixture.heldUploads.length === 1);
    assert(await swap.isDisabled());
    assert.equal(await box.inputValue(), "");
    assert.equal((await page.locator("#sending-text").textContent()).trim(), "[Image #2]");
    assert.equal(await page.locator("#sending-row button").count(), 0);
    await shot("upload");
    await page.evaluate(() => fixture.heldUploads.shift()());
    await until(page, () => fixture.prompts.length === 2);
    assert.match(await page.evaluate(() => fixture.prompts[1].text), /\[Image #2\]\(mesimon-attachment:pic-1\)/);
    assert(await page.locator("#sending-row").isHidden());
    await page.waitForTimeout(510);
    await swap.click();
    assert(await page.locator("#returned-row").isHidden());
    await release("submitted");
    assert.equal((await box.inputValue()).trim(), "[Image #1]");
    assert.equal(await page.locator(".composer-pics canvas").count(), 1);
  });

  await check("replacement", async ({ page, box, send, photo, release }) => {
    await box.fill("S1 only");
    await photo();
    await send.click();
    await until(page, () => fixture.prompts.length === 1);
    await page.evaluate(() => { fixture.tickets[0].agent.session = "second"; fixture.update(); });
    assert.equal(await box.inputValue(), "");
    await release("submitted");
    assert.equal(await box.inputValue(), "");
    assert(await page.locator("#session-warning").isHidden());
    assert.equal(await page.locator(".composer-pics").count(), 0);
    await box.fill("For S2");
    await send.click();
    assert.equal(await page.evaluate(() => fixture.prompts[1].session), "second");
  });

  for (const mode of ["accepted", "replacement", "drop", "held"]) {
    await check("repeat " + mode, async ({ page, box, send, shot, release }) => {
      await box.fill("Run the tests");
      const r = await send.boundingBox();
      const x = r.x + r.width / 2, y = r.y + r.height / 2;
      const tap = () => size === "phone" ? page.touchscreen.tap(x, y) : page.mouse.click(x, y);
      await tap();
      await page.evaluate(mode => {
        if (mode === "held") return;
        if (mode === "drop") {
          fixture.refuse = true;
          fixture.channel().close();
          return;
        }
        fixture.releasePrompt("submitted");
        if (mode === "replacement") { fixture.tickets[0].agent.session = "second"; fixture.update(); }
      }, mode);
      await page.waitForTimeout(80);
      await tap();
      assert.deepEqual(await page.evaluate(() => [fixture.prompts.length, fixture.keys.length, fixture.starts.length,
        fixture.resumes.length, fixture.deposits.length]), [1, 0, 0, 0, 0]);
      if (mode === "drop") {
        await box.press("Control+Enter");
        assert.deepEqual(await page.evaluate(() => [fixture.prompts.length, fixture.deposits.length]), [1, 0]);
        await box.fill("Fresh away mail");
        await send.click();
        await until(page, () => fixture.deposits.length > 0);
        assert.deepEqual(await page.evaluate(() => fixture.deposits.map(d => d.text)), ["Fresh away mail"]);
      } else {
        if (mode === "held") await release("submitted");
        if (mode === "accepted") await shot("repeat");
        await page.waitForTimeout(510);
        await page.locator("#stop").click();
        assert.equal(await page.evaluate(() => fixture.keys[0].key), "escape");
        await page.locator("#stop").press("Enter");
        assert.equal(await page.evaluate(() => fixture.keys.length), 1);
        await page.waitForTimeout(510); // A deliberate second Stop, immediately after keyboard Send.
        await box.fill("By keyboard");
        await box.press("Control+Enter");
        await release("submitted");
        await page.waitForTimeout(510);
        await page.locator("#stop").click();
        assert.equal(await page.evaluate(() => fixture.keys.length), 2);
      }
    });
  }

  await check("keyboard drop", async ({ page, box, send }) => {
    await box.fill("Send once by keyboard");
    await box.press("Control+Enter");
    await until(page, () => fixture.prompts.length === 1);
    await page.evaluate(() => { fixture.refuse = true; fixture.channel().close(); });
    await until(page, () => document.querySelector("#prompt").value === "Send once by keyboard");
    await send.click();
    assert.equal(await page.evaluate(() => fixture.deposits.length), 0);
    await page.waitForTimeout(510);
    await box.press("Control+Enter");
    await until(page, () => fixture.deposits.length === 1);
    assert.equal(await page.evaluate(() => fixture.deposits[0].text), "Send once by keyboard");
  });

  await check("queue", async ({ page, box, write, release, shot }) => {
    await page.locator("#prompt-mode").selectOption("queue");
    await write("Queue this follow-up");
    await release("queued");
    assert(await page.locator("#queued-row").isHidden());
    await page.evaluate(() => {
      fixture.refuseDetail = true;
      Object.assign(fixture.tickets[0], { queued: "Queue this follow-up", queue: { entry: 37 }, detail_omitted: true, detail_stamp: "large" });
      fixture.update();
    });
    await page.locator("#queued-row").waitFor();
    await until(page, () => fixture.requests.some(r => r.op === "ticket_detail"));
    await shot("queue");
    // Another computer replaces the head before this page has its snapshot.
    await page.evaluate(() => { fixture.tickets[0].queue.entry = 38; });
    await page.waitForTimeout(510);
    await page.locator("#send-now").click();
    await page.locator("#chat").getByText(/the queued words changed/).waitFor();
    assert.equal(await page.evaluate(() => fixture.requests.find(r => r.op === "send_now").entry), 37);
    await page.waitForTimeout(510);
    await page.locator("#take-back").click();
    assert.equal(await page.evaluate(() => fixture.requests.find(r => r.op === "take_back").entry), 38);
    assert.equal(await box.inputValue(), "Queue this follow-up");
    await page.evaluate(() => {
      Object.assign(fixture.tickets[0], { queued: "Legacy prompt", queue: undefined, detail_omitted: false });
      fixture.update();
    });
    await page.waitForTimeout(510);
    await page.locator("#send-now").click();
    assert(!("entry" in await page.evaluate(() => fixture.requests.filter(r => r.op === "send_now").at(-1))));
    assert.equal(await box.inputValue(), "Queue this follow-up");
  });
  if (failures.length) throw new AggregateError(failures, "send-once regressions");
}

async function sentBubblesFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    fixture.features.push("transcript");
    fixture.transcript = [{ at: 0, kind: "reply", text: "The plan is ready for review." }];
  });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", error => errors.push(String(error)));
  const open = () => page.locator('.ticket[data-id="ticket-0"]').first().click();
  const chat = page.locator("#chat");
  const words = "Yes same as tui";
  const bubbles = chat.locator(".chat-ghost").filter({ hasText: words });
  const rows = chat.locator(".chat-prompt:not(.chat-ghost)").filter({ hasText: words });
  const send = async () => {
    await page.locator("#prompt").fill(words);
    await page.locator("#send").click();
    await until(page, () => document.querySelector("#prompt").value === "");
  };
  const shot = name => page.screenshot({ path: path.join(output, `${engineName}-${size}-bubble-${name}.png`) });
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await open();
    await chat.getByText("The plan is ready for review.").waitFor();
    await page.evaluate(() => {
      fixture.transcriptHold = true;
      fixture.transcript.push({ at: 10, kind: "prompt", text: "A worker finished its turn." });
      fixture.update();
    });
    await until(page, () => fixture.heldTranscript.length > 0);
    await send();
    await page.evaluate(() => { fixture.transcriptHold = false; fixture.releaseTranscript(); });
    await chat.getByText("A worker finished its turn.").waitFor();
    assert.equal(await bubbles.count(), 1, "the delayed wake leaves the sent words");
    assert.equal(await bubbles.getAttribute("aria-label"), "Sent, not yet in the conversation");
    assert.equal(await bubbles.locator(".tick path").count(), 2, "the host acknowledged the send");
    await shot("wake");

    if (await page.locator("#back").isVisible()) {
      await page.waitForTimeout(510);
      await page.locator("#back").click();
    } else if (await page.locator("#close-detail").isVisible()) {
      await page.locator("#close-detail").click();
      await page.waitForTimeout(510);
    }
    else await page.locator('.ticket[data-id="ticket-1"]').first().click();
    await open();
    await bubbles.waitFor();
    await shot("reopened");

    // Change the fake host incarnation as on a restart. The acknowledged
    // send still waits on the same conversation on reconnection.
    await page.evaluate(() => { fixture.incarnation = "restarted"; fixture.channel().close(); });
    await until(page, () => fixture.channel()?.readyState === 1 && document.querySelector("#connection").textContent === "Connected");
    await send();
    assert.equal(await bubbles.count(), 2);
    await page.evaluate(text => {
      fixture.transcript.push({ at: 20, kind: "notice", text: "interrupted" }, { at: 30, kind: "prompt", text });
      fixture.update();
    }, words);
    await rows.waitFor();
    assert.equal(await bubbles.count(), 1, "one identical send remains pending");
    // The next poll carries no rows. It cannot spend the first match again.
    await until(page, () => fixture.transcriptAsks.some(a => a.after === 40));
    assert.equal(await bubbles.count(), 1);
    await shot("one-pending");

    await page.evaluate(text => {
      fixture.transcript.push({ at: 40, kind: "prompt", text: "Another worker finished." }, { at: 50, kind: "prompt", text });
      fixture.update();
    }, words);
    await rows.nth(1).waitFor();
    assert.equal(await bubbles.count(), 0);
    assert.equal(await rows.count(), 2);
    await shot("matched");

    // A pasted email as sent, then as recorded in Claude's transcript (T-1965).
    await page.locator("#prompt").fill("Expected?\nBOT\tBOT mentioned you\non the test run\n⚠\uFE0F Automation failed.");
    await page.locator("#send").click();
    const paste = chat.locator(".chat-prompt").filter({ hasText: "Automation failed." });
    await paste.locator(".tick path").nth(1).waitFor();
    await page.evaluate(() => {
      fixture.transcript.push(
        { at: 60, kind: "prompt", text: "Expected?\nBOTBOT mentioned you\non the test run\n⚠ Automation failed." },
        { at: 70, kind: "tool", text: "Read log.txt" },
        { at: 80, kind: "tool", text: "Read run.txt" },
      );
      fixture.update();
    });
    await chat.getByText(/BOTBOT mentioned you/).waitFor();
    await shot("paste");
    assert.equal(await paste.count(), 1, "the transcript replaces the acknowledged paste");

    // The bridge took this one. Only a later Status answer reports its drop.
    await page.locator("#prompt").fill("Try the other branch");
    await page.locator("#send").click();
    await until(page, () => document.querySelector("#prompt").value === "");
    await chat.locator(".chat-ghost").getByText("Try the other branch").waitFor();
    await page.evaluate(() => { fixture.receipt = "rejected"; });
    await chat.getByText("Prompt rejected. Check the agent before trying again.").waitFor();
    assert.equal(await page.locator("#prompt").inputValue(), "Try the other branch");
    assert.equal(await chat.locator(".chat-ghost").count(), 0);
    await shot("late-drop");
    await page.locator("#prompt").fill("Editing after the drop");
    await page.evaluate(() => fixture.update());
    assert.equal(await page.locator("#prompt").inputValue(), "Editing after the drop");
    assert.equal(await chat.getByText("Prompt rejected. Check the agent before trying again.").count(), 1);
    await page.evaluate(() => { fixture.disposition = "rejected"; });
    await page.locator("#prompt").fill("Refused at send");
    await page.locator("#send").click();
    await chat.getByText(/Rejected: Session is no longer promptable/).waitFor();
    assert.equal(await page.locator("#prompt").inputValue(), "Refused at send");
    assert.equal(await chat.locator(".chat-ghost").count(), 0);
    await shot("rejected");
    assert.deepEqual(errors, []);
  } finally {
    await context.close();
  }
}

// The conversation (T-626): a page at a time from the transcript, newest at
// the bottom; scrolling up puts the page before on top without moving what
// the reader looks at; the tail ask brings only what was written since; and
// the pane's screen is one toggle away.
async function chatFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  // The walk specifies a blue running dot. Nord supplies it through the
  // normal theme preference (Graphite's running dot is teal).
  if (process.env.MESOPHON_WALK_BOARD)
    await context.addInitScript(() => localStorage.setItem("mesophon-theme", "nord"));
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    window.fixture.features.push("transcript");
    // The raw switch's choice from before T-1208 opens no ticket on the
    // Terminal tab (T-1219).
    if (!sessionStorage.getItem("old-choice")) {
      sessionStorage.setItem("old-choice", "1");
      localStorage.setItem("mesophon-output", "raw");
    }
    // Tall enough that one page overflows the panel at every size: a page
    // that does not is followed by the one before it by itself.
    const words = (i) => i === 37
      ? `Reply ${i}: the table.\n\n| Check | Result |\n|:--|--:|\n| \`cargo ut\` | **green** |\n| clippy | ~~red~~ green |\n| integration | ${"a result long enough to run past the panel's edge ".repeat(3)}|\n\n> [!NOTE]\n> quoted\n\n- [x] built\n  - nested\n\nLog at https://example.com/run.\n\n\`\`\`\ncargo ut --run\n\`\`\`\n\n${"Long enough to wrap across the panel. ".repeat(16)}`
      : `Reply ${i}: **done** with part ${i}.\n\n${"Long enough to wrap across the panel. ".repeat(16)}`;
    window.fixture.transcript = Array.from({ length: 40 }, (_, i) => ({
      at: i * 10,
      kind: i % 4 === 0 ? "prompt" : i % 4 === 3 ? "tool" : "reply",
      text: i % 4 === 0 ? `Prompt ${i}${i === 36 ? " see https://example.com/ask" : ""}` : i % 4 === 3 ? `Bash cargo test ${i}` : words(i),
    }));
  });
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const chat = page.locator("#chat");
  const rowCount = () => page.evaluate(() => document.querySelectorAll("#chat .chat-row:not(.chat-doing)").length);
  const asks = () => page.evaluate(() => fixture.transcriptAsks);
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await page.evaluate(() => {
      fixture.tickets[0].agent.doing = "Run the whole suite";
      fixture.update();
    });
    await page.locator('.ticket[data-id="ticket-0"]').click();
    await until(page, () => document.querySelector("#chat")?.textContent.includes("Bash cargo test 39"));
    // The tail page: eight rows and one step, beside the shin on phones
    // and under the last row elsewhere.
    assert.equal(await rowCount(), 8);
    const phone = size === "phone";
    const activity = page.locator(phone ? ".agent-row .agent-activity" : "#chat .chat-doing");
    assert(await activity.isVisible());
    assert((await activity.textContent()).includes("Run the whole suite"));
    if (phone) {
      assert.equal(await chat.locator(".chat-doing").count(), 0);
    } else {
      assert(await chat.locator(".chat-doing .dot").isVisible());
      assert.equal(await chat.locator(".chat-doing svg").count(), 0);
    }
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-doing.png`) });
    // T-1476: a turn with no step yet reads as thinking, and the words the
    // agent is writing show under the rows before the transcript has them.
    const state = await page.evaluate(() => fixture.tickets[0].agent.state);
    await page.evaluate(() => {
      Object.assign(fixture.tickets[0].agent, { doing: undefined, state: "working", live: "Reading **the code**.\n\nThen the fix." });
      fixture.update();
    });
    await until(page, () => document.querySelector("#chat .chat-live strong")?.textContent === "the code");
    assert.equal(await activity.textContent(), "Thinking…");
    assert.deepEqual(await page.locator("#chat .chat-doing, .agent-row .agent-activity").allTextContents(), ["Thinking…"]);
    assert.equal(await chat.locator(".chat-row").last().getAttribute("class"),
      phone ? "chat-row chat-reply chat-live" : "chat-row chat-doing chat-thinking");
    await page.evaluate((was) => {
      Object.assign(fixture.tickets[0].agent, { doing: "Run the whole suite", state: was, live: undefined });
      fixture.update();
    }, state);
    await until(page, () => !document.querySelector("#chat .chat-live, #chat .chat-thinking"));
    assert(await chat.locator(".chat-reply strong").first().isVisible());
    // A reply's markdown reads as at the desk: a table, a quote, a list.
    assert.deepEqual(await chat.locator(".md-table th").allTextContents(), ["Check", "Result"]);
    assert.equal(await chat.locator(".md-table td.md-right").first().textContent(), "green");
    assert.equal(await chat.locator(".md-table td code").textContent(), "cargo ut");
    // A table wider than the panel scrolls in its box and never splits a
    // word across lines to fit: the short first column keeps its words whole
    // beside a long one (T-1637).
    assert.deepEqual(await chat.evaluate((n) => {
      const split = [];
      for (const cell of n.querySelectorAll(".md-table th, .md-table td")) {
        const walk = document.createTreeWalker(cell, NodeFilter.SHOW_TEXT);
        for (let t = walk.nextNode(); t; t = walk.nextNode()) {
          for (const m of t.data.matchAll(/\S+/g)) {
            const r = document.createRange();
            r.setStart(t, m.index);
            r.setEnd(t, m.index + m[0].length);
            if (new Set([...r.getClientRects()].map((q) => Math.round(q.top))).size > 1) split.push(m[0]);
          }
        }
      }
      return split;
    }), [], "no word split inside a table cell");
    assert.equal(await chat.locator(".md-quote strong").textContent(), "Note");
    assert.equal(await chat.locator(".md-item.md-d1").textContent(), "•nested");
    // The newest row sits on the panel's floor, no gap under it.
    assert(await chat.evaluate((n) => {
      const last = [...n.querySelectorAll(".chat-row")].at(-1).getBoundingClientRect();
      return n.getBoundingClientRect().bottom - last.bottom < 24;
    }), "no gap under the newest row");
    assert((await chat.textContent()).includes("Scroll up for earlier"));
    assert.equal((await asks())[0].before, undefined);
    assert.equal(await page.locator("#preview").count(), 0, "the conversation, not the screen");
    assert(await chat.evaluate((n) => n.scrollHeight - n.clientHeight - n.scrollTop < 24), "newest at the bottom");
    // Nothing in the transcript's pane stands past its edges, so it never
    // scrolls sideways; a finger's sideways drag on the conversation is the
    // swipe between panes, not a pan the browser takes (T-708).
    assert.deepEqual(await page.evaluate(() => {
      const pane = document.querySelector(".pane-transcript").getBoundingClientRect();
      const scroll = document.querySelector(".pane-transcript .detail-scroll");
      return [...scroll.querySelectorAll("*")]
        .filter((n) => !n.parentElement.closest(".markdown-code, .md-table, .md-raw") && n.getClientRects().length)
        .map((n) => n.getBoundingClientRect())
        .filter((r) => r.width && (r.left < pane.left - 0.5 || r.right > pane.right + 0.5)).length +
        (scroll.scrollWidth > scroll.clientWidth ? 1 : 0);
    }), 0, "nothing past the pane's edges");
    if (engineName === "chromium") assert.equal(await touchSwipe(page, chat, -160), false, "the swipe is the page's");
    // A bare address is a link, in a reply and in a prompt (T-704), and a
    // fenced block carries its Copy: copied where the clipboard allows,
    // else selected for the phone's own Copy.
    assert.equal(await chat.locator('.chat-reply a[href="https://example.com/run"]').textContent(), "https://example.com/run");
    assert.equal(await chat.locator('.chat-prompt a[href="https://example.com/ask"]').count(), 1);
    await chat.locator(".markdown-code-box .code-copy").click();
    await until(page, () =>
      document.querySelector(".code-copy")?.getAttribute("aria-label") === "Copied" ||
      getSelection().toString().includes("cargo ut --run"));
    // A tap on inline code or a step's argument copies it whole (T-1261):
    // a phone's tap selects such a span but offers no Copy for it.
    await page.evaluate(() => Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: async (text) => void (window.copiedText = text) },
    }));
    await chat.locator(".chat-reply .md-table code").click();
    await until(page, () => window.copiedText === "cargo ut" && document.querySelector(".md-table code")?.hasAttribute("data-copied"));
    const arg = chat.locator(".chat-tool .step-arg").last();
    await arg.click();
    assert.equal(await page.evaluate(() => window.copiedText), await arg.textContent(), "a step's argument is copied");
    // Scrolling up asks for the page before; it lands on top, and the row
    // the reader had in view stays where it was.
    await page.evaluate(() => (fixture.transcriptHold = true));
    const before = await chat.evaluate((n) => {
      n.scrollTop = 0;
      const first = n.querySelector(".chat-row");
      first.dataset.mark = "kept";
      return first.getBoundingClientRect().top - n.getBoundingClientRect().top;
    });
    await until(page, () => fixture.heldTranscript.length > 0);
    await page.evaluate(() => {
      fixture.transcriptHold = false;
      fixture.releaseTranscript();
    });
    await until(page, () => document.querySelectorAll("#chat .chat-row:not(.chat-doing)").length >= 16);
    const older = (await asks()).find((a) => a.before != null);
    assert.equal(older.before, 320, "the page before the held one");
    const after = await chat.evaluate((n) =>
      n.querySelector('[data-mark="kept"]').getBoundingClientRect().top - n.getBoundingClientRect().top);
    assert(Math.abs(after - before) < 2, `the row stayed put: ${before} → ${after}`);
    // What was written since is asked by itself and appended; the rows held
    // stay the same elements.
    await chat.evaluate((n) => (n.scrollTop = n.scrollHeight));
    const held = await rowCount();
    await page.evaluate(() => {
      fixture.transcript.push({ at: 400, kind: "reply", text: "The newest words" }, { at: 410, kind: "tool", text: "Read main.rs" });
    });
    await until(page, () => document.querySelector("#chat").textContent.includes("The newest words"));
    const tail = (await asks()).filter((a) => a.after != null).at(-1);
    assert.deepEqual([tail.after, tail.conversation], [400, "conversation-a"]);
    assert.equal(await rowCount(), held + 2);
    assert.equal(await chat.locator('[data-mark="kept"]').count(), 1, "the held rows were kept, not redrawn");
    // A prompt sent from here is a ghost under the last row, with no
    // "submitted" line, until the conversation holds it.
    await page.locator("#prompt").fill("ghost-canary");
    await page.locator("#prompt-mode").selectOption("steer");
    await page.locator("#send").click();
    await until(page, () => document.querySelector("#chat .chat-ghost")?.textContent.includes("ghost-canary"));
    assert(await page.locator("#delivery").isHidden());
    await page.evaluate(() => fixture.transcript.push({ at: 420, kind: "prompt", text: "ghost-canary" }));
    await until(page, () => !document.querySelector("#chat .chat-ghost"));
    assert.equal(await chat.locator(".chat-prompt").last().textContent(), "ghost-canary");
    assert(await page.locator("#delivery").isHidden());
    // Two steps or more in a row fold to one line that says what they did
    // (T-701, T-1208); a press opens them and another folds them. A step
    // reads as its tool's name and what it took.
    await page.evaluate(() => fixture.transcript.push(
      { at: 430, kind: "tool", text: "Read src/main.rs" },
      { at: 440, kind: "tool", text: "Edit src/main.rs" },
      { at: 450, kind: "tool", text: "Bash(cargo test fold-canary)" },
    ));
    const run = chat.locator(".chat-run").last();
    await until(page, () => [...document.querySelectorAll("#chat .chat-run")].at(-1)?.textContent === "Read 1 file, edited 1 file, ran 1 command");
    assert(!(await chat.textContent()).includes("fold-canary"), "folded steps are not drawn");
    await run.click();
    await until(page, () => document.querySelector("#chat").textContent.includes("fold-canary"));
    assert.equal(await run.getAttribute("aria-expanded"), "true");
    assert.deepEqual(await chat.locator(".chat-tool").last().locator("span").allTextContents(), ["Bash", "cargo test fold-canary"]);
    await run.click();
    await until(page, () => !document.querySelector("#chat").textContent.includes("fold-canary"));
    await run.click();
    await until(page, () => document.querySelector("#chat").textContent.includes("fold-canary"));
    // More written than a page holds, while a step runs: the conversation
    // starts over at a tail page that opens on a fold, and every row stays
    // in its place, the step under the last (T-1354: Preact drew a fold
    // with no key of its own above the rows it came after).
    await page.evaluate(() => fixture.transcript.push(
      ...[460, 470, 480].map((at) => ({ at, kind: "reply", text: `Before the page ${at}` })),
      ...[490, 500, 510, 520, 530, 540, 550, 560].map((at) => ({ at, kind: "tool", text: `Bash cargo test ${at}` })),
      { at: 570, kind: "reply", text: "order-canary" },
    ));
    await until(page, () => document.querySelector("#chat").textContent.includes("order-canary"));
    const order = await page.locator("#chat > .chat-rows > .chat-row, .agent-activity").evaluateAll(rows =>
      rows.slice(-3).map(c => c.className.replace("chat-row chat-", "") + ":" + c.textContent.slice(0, 12)));
    assert.deepEqual(order, ["run:Ran 8 comman", "reply:order-canary", phone ? "agent-activity:Run the whol" : "doing:Run the whol"],
      "the fold, the reply after it, then the step");
    // A run of tool calls across providers and MCP tools reads as one plain
    // line with no internal tool names and opens to today's rows; its
    // neighbours, a single tool call and ordinary messages, read as before
    // (T-1926).
    await page.evaluate(() => {
      fixture.conversation = "conversation-plain-tools";
      fixture.transcript = [
        { at: 0, kind: "prompt", text: "Export the stats table as CSV." },
        { at: 10, kind: "tool", text: "ToolSearch select:get_ticket" },
        { at: 20, kind: "tool", text: "run_command cargo test --lib" },
        { at: 30, kind: "tool", text: "mcp__mesimon__get_ticket" },
        { at: 40, kind: "tool", text: "Read src/stats.rs" },
        { at: 50, kind: "tool", text: "read_file src/render.rs" },
        { at: 60, kind: "tool", text: "Read src/csv.rs" },
        { at: 70, kind: "tool", text: "Bash(cargo test plain-run-canary)" },
        { at: 80, kind: "reply", text: "The table is built in `stats::render`, with **three** columns." },
        { at: 90, kind: "tool", text: "Read solo-neighbour.rs" },
      ];
    });
    await until(page, () => document.querySelector("#chat")?.textContent.includes("solo-neighbour.rs"));
    const plainRun = chat.locator(".chat-run");
    assert.equal(await plainRun.count(), 1, "only the multi-call run folds");
    assert.equal(await plainRun.textContent(), "Read 3 files, ran 2 commands, read the ticket");
    assert.equal(await plainRun.getAttribute("aria-expanded"), "false");
    assert.equal(await plainRun.locator("svg").count(), 2, "steps mark and chevron");
    const runBox = await plainRun.boundingBox();
    assert(runBox.height >= 44 && runBox.width >= 44, `44 px press: ${runBox.width}x${runBox.height}`);
    assert(!(await chat.textContent()).includes("plain-run-canary"), "folded rows are hidden");
    assert.equal(await chat.locator(".chat-prompt").textContent(), "Export the stats table as CSV.");
    assert.equal(await chat.locator(".chat-reply code").textContent(), "stats::render");
    assert.equal(await chat.locator(".chat-reply strong").textContent(), "three");
    assert.equal(await chat.locator(".chat-tool").count(), 1, "a single tool call stays its own row");
    assert.deepEqual(await chat.locator(".chat-tool span").allTextContents(), ["Read", "solo-neighbour.rs"]);
    await plainRun.click();
    await until(page, () => document.querySelector("#chat")?.textContent.includes("plain-run-canary"));
    assert.equal(await plainRun.getAttribute("aria-expanded"), "true");
    assert.equal(await chat.locator(".chat-tool").count(), 8, "opens to today's seven rows plus the single-call neighbour");
    assert.deepEqual(await chat.locator(".chat-tool").nth(6).locator("span").allTextContents(), ["Bash", "cargo test plain-run-canary"]);
    const [runLeft, unfoldedLeft, soloLeft] = await chat.evaluate((n) => [
      n.querySelector(".chat-run").getBoundingClientRect().left,
      n.querySelector(".chat-tool").getBoundingClientRect().left,
      [...n.querySelectorAll(".chat-tool")].at(-1).getBoundingClientRect().left,
    ]);
    assert(unfoldedLeft > runLeft + 16 && soloLeft === runLeft, `unfolded rows indent under the plain line: ${runLeft}, ${unfoldedLeft}, ${soloLeft}`);
    await plainRun.click();
    await until(page, () => !document.querySelector("#chat")?.textContent.includes("plain-run-canary"));
    assert.equal(await chat.locator(".chat-tool").count(), 1);
    // Review siblings (T-1926): outbound messages vs lookups, request words for
    // mutations whose outcome the row cannot know (while confirmed Act rows
    // stay completed facts), launch vs poll/management counts, and 320x568
    // unfolded long tool names keeping a visible, tappable argument without
    // horizontal scroll.
    await page.evaluate(() => {
      const t0 = Date.now() - 120000;
      fixture.conversation = "conversation-review-siblings";
      fixture.transcript = [
        { at: 0, ms: t0, kind: "tool", text: "mcp__mesimon__list_board" },
        { at: 10, ms: t0 + 1000, kind: "tool", text: "mcp__mesimon__ask_board" },
        { at: 20, ms: t0 + 2000, kind: "reply", text: "Asked the linked board." },
        { at: 30, ms: t0 + 3000, kind: "tool", text: "ToolSearch select:request_close_shell" },
        { at: 40, ms: t0 + 4000, kind: "tool", text: "mcp__mesimon__request_close_shell" },
        { at: 50, ms: t0 + 5000, kind: "reply", text: "Requested confirmation." },
        { at: 60, ms: t0 + 6000, kind: "tool", text: "ToolSearch select:merge_ticket" },
        { at: 70, ms: t0 + 7000, kind: "tool", text: "mcp__mesimon__merge_ticket" },
        { at: 80, ms: t0 + 8000, kind: "reply", text: "Checked merge." },
        { at: 90, ms: t0 + 9000, kind: "tool", text: "exec_command cargo test" },
        { at: 100, ms: t0 + 10000, kind: "tool", text: "write_stdin" },
        { at: 110, ms: t0 + 11000, kind: "tool", text: "write_stdin" },
        { at: 120, ms: t0 + 12000, kind: "reply", text: "Command finished." },
        { at: 130, ms: t0 + 13000, kind: "tool", text: "spawn_agent reviewer" },
        { at: 140, ms: t0 + 14000, kind: "tool", text: "wait" },
        { at: 150, ms: t0 + 15000, kind: "tool", text: "close_agent" },
      ];
      fixture.acts = [{ ms: t0 + 7500, text: "crown merged T-2" }];
      fixture.update();
    });
    await until(page, () => document.querySelectorAll("#chat .chat-run").length === 5);
    assert.deepEqual(await chat.locator(".chat-run").allTextContents(), [
      "Read the board, asked to message a board",
      "Asked to close a shell",
      "Asked to merge a ticket",
      "Ran 1 command",
      "Ran a helper",
    ]);
    assert.equal(await chat.locator(".chat-act span").textContent(), "Crown merged T-2", "confirmed Act row stays as before");
    await page.evaluate(() => { fixture.acts = undefined; fixture.update(); });
    if (size === "phone") await page.setViewportSize({ width: 320, height: 568 });
    try {
      for (const [label, call, wantArg, fitName, fitArg] of [
        ["attachment", "mcp__mesimon__read_attachment 01MA4GNMTZP4JAJ1B9Y8D6WQ5B", "01MA4GNMTZP4JAJ1B9Y8D6WQ5B", false, false],
        ["long-mcp", "mcp__github__list_pull_request_reviews 123", "123", false, true],
        ["neighbour-fit", "mcp__mesimon__get_ticket T-1", "T-1", true, true],
        ["neighbour-short-name", "Bash cargo test --workspace --no-fail-fast --test agents", "cargo test --workspace --no-fail-fast --test agents", true, false],
      ]) {
        await page.evaluate(({ label, call }) => {
          window.copiedText = undefined;
          fixture.conversation = `conversation-320-${label}`;
          fixture.transcript = [
            { at: 0, kind: "tool", text: "Read x" },
            { at: 10, kind: "tool", text: call },
          ];
        }, { label, call });
        await until(page, (label) =>
          document.querySelector(`#chat [data-row-key="run:conversation-320-${label}|tool:0.0"]`)?.getAttribute("aria-expanded") === "false", label);
        await chat.locator(".chat-run").click();
        await until(page, () => document.querySelectorAll("#chat .chat-tool").length === 2);
        const geom = await chat.evaluate((n) => {
          const scroll = document.querySelector(".pane-transcript .detail-scroll");
          const row = n.querySelectorAll(".chat-tool")[1];
          const name = row.querySelector(".step-name");
          const arg = row.querySelector(".step-arg");
          const ar = arg.getBoundingClientRect();
          return {
            chatScroll: n.scrollWidth, chatClient: n.clientWidth,
            outerScroll: scroll.scrollWidth, outerClient: scroll.clientWidth,
            nameClipped: name.scrollWidth > name.clientWidth,
            argClipped: arg.scrollWidth > arg.clientWidth,
            argWidth: ar.width, argHeight: ar.height,
            x: ar.left + ar.width / 2, y: ar.top + ar.height / 2,
          };
        });
        assert.equal(geom.chatScroll, geom.chatClient, `${label}: #chat never scrolls sideways (${geom.chatScroll}/${geom.chatClient})`);
        assert.equal(geom.outerScroll, geom.outerClient, `${label}: outer scroller never scrolls sideways`);
        assert(geom.argWidth >= 20 && geom.argHeight > 0, `${label}: argument stays visible (${geom.argWidth}x${geom.argHeight})`);
        if (label === "attachment") assert(geom.argWidth >= 28, `attachment ID keeps a tappable box: ${geom.argWidth}`);
        if (fitName) assert.equal(geom.nameClipped, false, `${label}: fitting tool name stays unclipped`);
        if (fitArg) assert.equal(geom.argClipped, false, `${label}: short argument stays unclipped`);
        await page.mouse.click(geom.x, geom.y);
        await until(page, (wantArg) => window.copiedText === wantArg, wantArg);
      }
    } finally {
      if (size === "phone") await page.setViewportSize(viewport);
    }
    // A new conversation (`/clear`) starts over at its tail.
    await page.evaluate(() => {
      fixture.conversation = "conversation-b";
      fixture.transcript = [{ at: 0, kind: "notice", text: "conversation cleared" }, { at: 10, kind: "prompt", text: "Fresh start" }];
    });
    await until(page, () => document.querySelector("#chat").textContent.includes("Fresh start"));
    assert.equal(await rowCount(), 2);
    assert((await chat.textContent()).includes("Start of the conversation"));
    // The crown's acts (T-1264): an older host's page says the crown's last
    // touch over the conversation; one that reads the acts says each in the
    // conversation at its time, as the ticket page does, and no banner.
    await page.evaluate(() => {
      fixture.tickets[0].crowned = { action: "moved", by: "T-3", at: Date.now() - 60000 };
      fixture.update();
    });
    await page.locator("#crown-line").waitFor();
    await page.evaluate(() => {
      const t0 = Date.now() - 600000;
      fixture.conversation = "conversation-c";
      fixture.transcript = [
        { at: 0, kind: "notice", text: "conversation cleared", ms: t0 },
        { at: 10, kind: "prompt", text: "Crown's words", ms: t0 + 60000 },
        { at: 20, kind: "reply", text: "On it", ms: t0 + 120000 },
        { at: 30, kind: "prompt", text: "Cookie path stays, the relay's crown says.", ms: t0 + 180000 },
      ];
      fixture.acts = [
        { ms: t0 + 30000, text: "crown started this ticket's agent on Opus", cause: "after you asked the crown" },
        { ms: t0 + 50000, text: "crown asked", prompt: true },
        { ms: t0 + 90000, text: "crown renamed this ticket", body: "Before  **Fix login**\nAfter   Fix `redirect`", cause: "after you asked the crown" },
        // Another board's crown's reply with its words' key (T-1309): the
        // prompt that holds them is that crown's, not a bubble of yours.
        { ms: t0 + 179000, text: "the relay board's crown replied", road: true, prompt: true, words: "898653eb37d6cc01" },
        { ms: Date.now() - 60000, text: "crown moved this ticket to REVIEW" },
      ];
    });
    await until(page, () => document.querySelectorAll("#chat .chat-act").length === 4);
    await until(page, () => document.querySelectorAll("#chat .chat-crowned").length === 1);
    assert.equal(await page.locator("#crown-line").count(), 0, "no banner over a conversation that says it");
    assert.deepEqual(
      await chat.locator(".chat-row:not(.chat-doing)").evaluateAll((rows) => rows.map((r) => r.querySelector("span")?.textContent ?? r.textContent)),
      ["conversation cleared", "Crown started this ticket's agent on Opus", "Crown asked", "Crown's words", "Crown renamed this ticket", "On it",
        "The relay board's crown replied", "Crown moved this ticket to REVIEW"],
    );
    const rename = chat.locator(".chat-act", { hasText: "Crown renamed this ticket" });
    assert.equal(await rename.count(), 1);
    assert.equal(await rename.locator(".chat-act-body").innerText(), "Before  **Fix login**\nAfter   Fix `redirect`");
    assert(await rename.locator("time").innerText());
    assert.equal(await rename.locator(".chat-act-cause").innerText(), "After you asked the crown");
    const crowned = chat.locator(".chat-crowned");
    assert.equal(await crowned.locator(".chat-crowned-body").textContent(), "Cookie path stays, the relay's crown says.");
    assert.equal(await chat.locator(".chat-prompt", { hasText: "Cookie path" }).count(), 0, "off the person's bubble");
    assert.equal(
      await crowned.locator(".chat-crowned-head").evaluate((n) => getComputedStyle(n).color),
      await chat.locator(".chat-act > p:first-child").first().evaluate((n) => getComputedStyle(n).color),
      "the crown's ink",
    );
    assert.equal(await chat.locator(".chat-act-cause").first().textContent(), "After you asked the crown");
    assert.equal(
      await chat.locator(".chat-act > p:first-child").first().evaluate((n) => getComputedStyle(n).color),
      await chat.locator(".chat-act .icon").first().evaluate((n) => getComputedStyle(n).color),
      "the crown's ink, its mark and its words",
    );
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-chat-crown-acts.png`) });
    await page.evaluate(() => {
      delete fixture.tickets[0].crowned;
      fixture.acts = undefined;
      fixture.update();
    });
    // The person's answer to a raised hand (T-1610), as the ticket page
    // shows it (T-1607): the prompt holding the words the daemon composed
    // (a question back with the ask quoted) reads as the person's question,
    // and a noted choice as the choice and its note.
    await page.evaluate(() => {
      const t0 = Date.now() - 300000;
      fixture.conversation = "conversation-answers";
      fixture.transcript = [
        { at: 0, kind: "reply", text: "Which paper for the invitations?", ms: t0 },
        { at: 10, kind: "prompt", text: "decision hand h1 · revision 2\n> Which paper for the invitations?\n\nThe person asks:\nIs the silk heavier?\n\nUpdate this ask or withdraw it if resolved.", ms: t0 + 60000 },
        { at: 20, kind: "reply", text: "Yes, 300 gsm.", ms: t0 + 90000 },
        { at: 30, kind: "prompt", text: "decision hand h1\n> Which paper for the invitations?\n\nThe person chose:\nSilk, 300 gsm\nNote: Heavier stock please.", ms: t0 + 120000 },
      ];
      fixture.handAnswers = [
        { ms: t0 + 59000, words: "8464bd16cab6c80d", text: "Is the silk heavier?" },
        { ms: t0 + 119000, words: "2eb22e52d9a1a28e", text: "Silk, 300 gsm\nNote: Heavier stock please." },
      ];
    });
    await until(page, () => document.querySelector("#chat").textContent.includes("Yes, 300 gsm."));
    assert.deepEqual(await chat.locator(".chat-prompt:not(.chat-ghost) p").evaluateAll((ps) => ps.map((p) => p.innerText)),
      ["Is the silk heavier?", "Silk, 300 gsm\nNote: Heavier stock please."]);
    assert.equal(await chat.getByText("Update this ask", { exact: false }).count(), 0, "the daemon's quote never shows");
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-chat-hand-answers.png`) });
    await page.evaluate(() => {
      fixture.handAnswers = undefined;
      fixture.update();
    });
    // A raised hand (T-1304), as the ticket page draws it (T-1155): each
    // raise_hand call's reason under "claude raised a hand", in the
    // needs-you colour only while the board's hand is up with its words.
    await page.evaluate(() => {
      const t0 = Date.now() - 300000;
      fixture.conversation = "conversation-d";
      fixture.transcript = [
        { at: 0, kind: "prompt", text: "Ship it", ms: t0 },
        { at: 10, kind: "tool", text: "mcp__mesimon__raise_hand", ms: t0 + 1000 },
        { at: 10, kind: "reply", text: "Old ask", ms: t0 + 1000 },
        { at: 20, kind: "reply", text: "Back at it", ms: t0 + 2000 },
        { at: 30, kind: "tool", text: "mcp__mesimon__raise_hand", ms: t0 + 3000 },
        { at: 30, kind: "reply", text: "Pick a name", ms: t0 + 3000 },
      ];
      fixture.tickets[0].agent.hand = { ms: t0 + 3000, reason: "Pick a name" };
      fixture.update();
    });
    await until(page, () => document.querySelectorAll("#chat .chat-hand").length === 2);
    assert.deepEqual(await chat.locator(".chat-hand-head span").allTextContents(), ["claude raised a hand", "claude raised a hand"]);
    assert.deepEqual(await chat.locator(".chat-hand-body").allTextContents(), ["Old ask", "Pick a name"]);
    assert.equal(await chat.locator(".chat-hand-up .chat-hand-body").textContent(), "Pick a name");
    const attn = await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--attn").trim());
    const ink = (sel) => chat.locator(sel).first().evaluate((n) => getComputedStyle(n).color);
    assert.equal(await ink(".chat-hand-up .chat-hand-head"),
      await page.evaluate((c) => { const n = document.createElement("i"); n.style.color = c; document.body.append(n); const v = getComputedStyle(n).color; n.remove(); return v; }, attn),
      "an up hand is in the needs-you colour");
    assert.notEqual(await ink(".chat-hand:not(.chat-hand-up) .chat-hand-head"), await ink(".chat-hand-up .chat-hand-head"));
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-chat-hand.png`) });
    // Lowered: every hand stays, none in the needs-you colour.
    await page.evaluate(() => {
      delete fixture.tickets[0].agent.hand;
      fixture.update();
    });
    await until(page, () => !document.querySelector("#chat .chat-hand-up"));
    assert.equal(await chat.locator(".chat-hand").count(), 2);
    // The raw view is the pane's screen, the Terminal tab (T-1208); the
    // choice is remembered.
    assert.equal(await page.locator("#tab-chat").getAttribute("aria-selected"), "true");
    await page.locator("#tab-terminal").click();
    await until(page, () => document.querySelector("#preview")?.textContent.includes("line 49"));
    assert.equal(await chat.count(), 0);
    assert.equal(await page.evaluate(() => localStorage.getItem("mesophon-view")), "raw");
    assert.equal(await page.evaluate(() => localStorage.getItem("mesophon-output")), null, "the old key is gone");
    assert.equal(await page.locator("#tab-terminal").getAttribute("aria-selected"), "true");
    // A host that takes no keys keeps the composer under the screen.
    assert.equal(await page.locator("#keys-form").count(), 0);
    await page.locator("#prompt").waitFor();
    await page.locator("#tab-chat").click();
    await chat.waitFor();
    // A parked agent's conversation is still its file; its screen is gone.
    await page.locator("#tab-terminal").click();
    await page.locator("#preview").waitFor();
    await page.evaluate(() => {
      fixture.tickets[0].agent.state = "sleeping";
      fixture.update();
    });
    await chat.waitFor();
    assert(await page.locator("#tab-terminal").isDisabled());
    assert(await chat.isVisible());
    // A tab that cannot be used is never the selected one (T-1219).
    assert.equal(await page.locator("#tab-terminal").getAttribute("aria-selected"), "false");
    assert.equal(await page.locator("#tab-chat").getAttribute("aria-selected"), "true");
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: conversation pages, prepend, tail, new conversation and the Terminal tab passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-chat-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// The reader's place in the conversation (T-1599): one owner keeps the rows
// a reader scrolled up is reading where they are through a connection
// check, rows folded or placed above them, a burst past one page, the
// keyboard and a tab away; a reader at the end stays at the end.
async function scrollFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, hasTouch: size === "phone", colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    window.fixture.features.push("transcript");
    localStorage.setItem("mesophon-view", "chat");
    // Deliver the actual chat observer callbacks synchronously, before the
    // engine can deliver a queued scroll (the WebKit ordering under load).
    const observers = new Map();
    window.ResizeObserver = class extends ResizeObserver {
      constructor(callback) { super(callback); this.callback = callback; }
      observe(el, options) {
        if (el.id === "chat") observers.set(this, el);
        super.observe(el, options);
      }
      unobserve(el) { if (observers.get(this) === el) observers.delete(this); super.unobserve(el); }
      disconnect() { observers.delete(this); super.disconnect(); }
    };
    window.resizeChat = node => {
      const active = [...observers].filter(([, el]) => el === node);
      for (const [observer] of active) observer.callback([{ target: node }], observer);
      return active.length;
    };
    // The visual viewport, so a keyboard can take its height (T-700).
    class Visual extends EventTarget {
      constructor() {
        super();
        Object.assign(this, { width: innerWidth, height: innerHeight, offsetTop: 0, pageTop: 0 });
      }
      keyboard(px) {
        this.height = innerHeight - px;
        this.dispatchEvent(new Event("resize"));
      }
    }
    Object.defineProperty(window, "visualViewport", { value: new Visual(), configurable: true });
    const long = (i) => `${"Long enough to wrap across the panel. ".repeat(14)}(${i})`;
    const t0 = Date.now() - 3600000;
    // Pages of eight; the tail page ends on two thoughts, a raised hand
    // and notices, so a later reply folds the thoughts above a reader
    // reading the notices (T-1536).
    window.fixture.transcript = [
      ...Array.from({ length: 24 }, (_, i) => ({ at: i * 10, ms: t0 + i * 60000, kind: i % 2 ? "reply" : "prompt", text: `Row ${i}. ${long(i)}` })),
      { at: 240, ms: t0 + 24 * 60000, kind: "thought", text: `Thought one. ${long(240)}` },
      { at: 250, ms: t0 + 25 * 60000, kind: "thought", text: `Thought two. ${long(250)}` },
      { at: 260, ms: t0 + 26 * 60000, kind: "tool", text: "mcp__mesimon__raise_hand" },
      { at: 260, ms: t0 + 26 * 60000, kind: "reply", text: "Which name?" },
      ...[270, 280, 290, 300].map((at, n) => ({ at, ms: t0 + (27 + n) * 60000, kind: "notice", text: `Notice ${at}. ${long(at)}` })),
    ];
  });
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const chat = page.locator("#chat");
  const frames = () => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(done, 50)))));
  // Marks the first row in view, the one the reader is reading, and says
  // where it stands.
  const mark = () => chat.evaluate((n) => {
    for (const el of n.querySelectorAll("[data-mark]")) delete el.dataset.mark;
    const box = n.getBoundingClientRect();
    const row = [...n.querySelector(".chat-rows").children].find((el) => el.dataset.rowKey && el.getBoundingClientRect().bottom > box.top);
    row.dataset.mark = "kept";
    return row.getBoundingClientRect().top - box.top;
  });
  const where = () => chat.evaluate((n) => {
    const row = n.querySelector('[data-mark="kept"]');
    return row ? row.getBoundingClientRect().top - n.getBoundingClientRect().top : null;
  });
  const offEnd = () => chat.evaluate((n) => n.scrollHeight - n.clientHeight - n.scrollTop);
  const near = (a, b, what) => assert(a !== null && Math.abs(a - b) <= 1, `${what}: ${b} → ${a}`);
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await page.evaluate(() => {
      // At 320 the long live reply fills the entire chat even 80 px up.
      // Leave a saved row visible for S1 while still forcing its clamp.
      Object.assign(fixture.tickets[0].agent, { state: "working", doing: "Run the whole suite",
        live: `Writing now. ${"More words being written. ".repeat(innerWidth <= 320 ? 9 : 30)}` });
      fixture.update();
    });
    await page.locator('.ticket[data-id="ticket-0"]').click();
    await until(page, () => document.querySelector("#chat .chat-live") && document.querySelector("#chat")?.textContent.includes("Notice 300"));
    assert(await chat.evaluate((n) => n.scrollHeight - n.clientHeight - n.scrollTop < 24), "opened at the end");
    // Every row the reader can be reading carries its key.
    assert.equal(await chat.evaluate((n) => [...n.querySelectorAll(":scope > .chat-rows > .chat-row:not(.chat-live, .chat-doing, .chat-thought-live)")].filter((el) => !el.dataset.rowKey).length), 0);

    const race = await chat.evaluate(n => {
      n.scrollTop = n.scrollHeight - n.clientHeight - 80;
      const count = resizeChat(n);
      return { count, gap: n.scrollHeight - n.clientHeight - n.scrollTop };
    });
    assert(race.count > 0);
    near(race.gap, 80, "resize before the scroll event keeps the reader");
    await page.locator("#latest").click();
    await until(page, () => document.querySelector("#latest").hidden);

    // S0 (T-1869): a render between the reader's scroll and its scroll
    // event (WebKit hears a scroll at the next frame; a busy page renders
    // in between) keeps the reader's place. The render read the box as
    // still following and took it back to the end, then took the late
    // event for its own placement: no Jump to latest, and the tail held.
    await chat.evaluate((n) => {
      n.scrollTop = n.scrollHeight - n.clientHeight - 80;
      const field = document.querySelector("#prompt");
      field.value = "s0";
      field.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await page.locator("#latest").waitFor({ timeout: 5000 });
    assert((await offEnd()) > 24, "the reader's scroll held through a render before its event");
    await page.locator("#prompt").fill("");
    await page.locator("#latest").click();
    await until(page, () => document.querySelector("#latest").hidden);

    // S1: the page comes back to the front with the reader just off the end
    // (more than the 24 px that is the end, less than what only a live page
    // shows). The check draws those away and the box clamps the reader to
    // its end; that is not the reader going there.
    await chat.evaluate((n) => (n.scrollTop = n.scrollHeight - n.clientHeight - 80));
    await page.locator("#latest").waitFor();
    assert(await chat.evaluate(n => n.querySelector(".chat-live").getBoundingClientRect().height > 80),
      "drawing the live reply away will clamp the reader to the end");
    const s1 = await mark();
    await page.evaluate(() => {
      fixture.holdAll = true;
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await until(page, () => !document.querySelector("#chat .chat-live"));
    await frames();
    assert(await page.locator("#latest").isVisible(), "still scrolled up while the connection is checked");
    await page.evaluate(() => {
      fixture.holdAll = false;
      fixture.update();
    });
    await until(page, () => document.querySelector("#chat .chat-live"));
    await frames();
    assert(await page.locator("#latest").isVisible(), "still scrolled up once live");
    assert((await offEnd()) > 24, "not taken to the end");
    near(await where(), s1, "the row read stayed in view");

    // S2: rows placed above the reader leave the rows in view where they
    // were. Thoughts are never rows (T-1601): nothing folds when a reply
    // lands.
    await chat.evaluate((n) => {
      const notice = [...n.querySelector(".chat-rows").children].find((el) => el.textContent.startsWith("Notice 280"));
      const want = n.scrollTop + notice.getBoundingClientRect().top - n.getBoundingClientRect().top - 10;
      n.scrollTop = Math.min(want, n.scrollHeight - n.clientHeight - 100);
    });
    await frames();
    const s2 = await mark();
    assert.equal(await chat.locator(".chat-thought").count(), 0, "a thought is never a row");
    await page.evaluate(() => fixture.transcript.push({ at: 310, ms: Date.now() - 1000, kind: "reply", text: "A later reply" }));
    await until(page, () => document.querySelector("#chat").textContent.includes("A later reply"));
    await frames();
    assert.equal(await chat.locator(".chat-thought").count(), 0, "still none");
    near(await where(), s2, "a reply under the reader");
    assert(await page.locator("#latest").isVisible());
    // A crown's act placed among the rows above, by its time.
    await page.evaluate(() => {
      fixture.acts = [{ ms: fixture.transcript[27].ms + 1000, text: "crown renamed this ticket", body: "Before  x\nAfter   y" }];
      fixture.transcript.push({ at: 320, ms: Date.now() - 500, kind: "notice", text: "Another notice" });
    });
    await until(page, () => document.querySelector("#chat .chat-act"));
    await frames();
    near(await where(), s2, "an act placed above");

    // S3: more written than a page holds while the reader is scrolled up:
    // the rows read stay, the words below wait behind Jump to latest, and
    // the next ask is from the waiting tail's end.
    const asked = await page.evaluate(() => fixture.transcriptAsks.length);
    await page.evaluate(() => fixture.transcript.push(
      ...Array.from({ length: 12 }, (_, i) => ({ at: 330 + i * 10, kind: i % 2 ? "reply" : "tool", text: `Burst ${i}` }))));
    await until(page, (n) => fixture.transcriptAsks.length > n + 1, asked);
    await frames();
    near(await where(), s2, "a burst past one page");
    assert.equal(await chat.locator(".chat-act").count(), 1, "the rows read are still drawn");
    await until(page, () => document.querySelector("#latest span").textContent === "New words · Jump to latest");
    await page.evaluate(() => fixture.transcript.push({ at: 450, kind: "reply", text: "After the burst" }));
    await until(page, () => fixture.transcriptAsks.some((a) => a.after === 450));
    assert(!(await page.evaluate(() => fixture.transcriptAsks.slice(-1)[0].after === 330)), "the held part's end is not asked again");
    await until(page, () => fixture.transcriptAsks.at(-1).after === 460);
    near(await where(), s2, "a page after the burst");
    await page.locator("#latest").click();
    await until(page, () => document.querySelector("#chat").textContent.includes("After the burst"));
    await frames();
    assert((await offEnd()) < 24, "Jump to latest: the newest");
    assert(await page.locator("#latest").isHidden());

    // S4: a row that grows at the end, a picture loading, keeps the end;
    // one added since is watched too.
    await chat.evaluate((n) => {
      const last = [...n.querySelectorAll(":scope > .chat-rows > .chat-row:not(.chat-live, .chat-doing, .chat-thought-live)")].at(-1);
      last.style.minHeight = `${last.offsetHeight + 300}px`;
    });
    await frames();
    assert((await offEnd()) < 24, "a row grown at the end");
    await page.evaluate(() => fixture.transcript.push({ at: 460, kind: "reply", text: "Newest row" }));
    await until(page, () => document.querySelector("#chat").textContent.includes("Newest row"));
    await frames();
    await chat.evaluate((n) => {
      const row = [...n.querySelector(".chat-rows").children].find((el) => el.textContent.includes("Newest row"));
      row.style.minHeight = "500px";
    });
    await frames();
    assert((await offEnd()) < 24, "a row added since, grown");

    // S4: the keyboard takes 336 px from a reader scrolled up: the lines at
    // the bottom of the box stay in view, and the reader stays scrolled up.
    assert.equal(await page.evaluate(() => getComputedStyle(document.querySelector(".detail-scroll")).overflowY), "auto");
    await chat.evaluate((n) => (n.scrollTop = Math.round(n.scrollHeight / 2)));
    await page.locator("#latest").waitFor();
    await frames();
    const bottom = () => chat.evaluate((n) => n.scrollTop + n.clientHeight);
    const [before, top] = [await bottom(), await chat.evaluate((n) => n.scrollTop)];
    const height = await chat.evaluate((n) => n.clientHeight);
    await page.evaluate(() => window.visualViewport.keyboard(336));
    await until(page, (h) => document.querySelector("#chat").clientHeight < h, height);
    await frames();
    near(await bottom(), before, "the box's bottom edge with the keyboard up");
    assert(await page.locator("#latest").isVisible(), "still scrolled up");
    await page.evaluate(() => window.visualViewport.keyboard(0));
    await until(page, (h) => document.querySelector("#chat").clientHeight === h, height);
    await frames();
    near(await chat.evaluate((n) => n.scrollTop), top, "back where it was with the keyboard down");

    // S5: Details and back to Chat finds the reader where they were.
    const tabbed = await page.locator("#tab-details").isVisible();
    if (tabbed) {
      const s5 = await mark();
      await page.locator("#tab-details").click();
      await page.locator("#details").waitFor();
      await page.locator("#tab-chat").click();
      await chat.waitFor();
      await frames();
      near(await where(), s5, "back from Details");
      assert(await page.locator("#latest").isVisible());
    }
    if (size === "phone") {
      // At the first row the keyboard closing cannot preserve the old
      // bottom edge. An earlier page must restore the settled top instead.
      await page.evaluate(() => { fixture.holdOlder = true; visualViewport.keyboard(220); });
      await frames();
      await chat.evaluate(n => { n.scrollTop = 0; });
      await until(page, () => fixture.heldTranscript.length > 0);
      await page.evaluate(() => visualViewport.keyboard(0));
      await frames();
      const atTop = await mark();
      await page.evaluate(() => {
        fixture.holdOlder = false;
        fixture.releaseTranscript();
      });
      await until(page, () => document.querySelector("#chat").scrollTop > 0);
      await frames();
      near(await where(), atTop, "prepend after keyboard dismissal at zero");
      const beforeSend = await mark();
      await page.evaluate(() => { fixture.disposition = "queued"; });
      await page.locator("#prompt").fill("one\ntwo\nthree");
      await frames();
      assert.equal(await where(), beforeSend, "prompt wraps below the reader");
      await page.locator("#send").click();
      await page.locator("#queued-row").waitFor();
      await frames();
      assert.equal(await where(), beforeSend, "Send clears the prompt and queues without moving a row");

      // The final swipe at the end does not move the scroller. Deliver
      // WebKit's intermediate clamp before the dismissal resize callback.
      await page.locator("#latest").click();
      await page.evaluate(() => visualViewport.keyboard(220));
      await frames();
      near(await offEnd(), 0, "following with the keyboard up");
      await chat.evaluate(n => {
        for (const type of ["touchstart", "touchmove", "touchend"])
          n.dispatchEvent(new Event(type, { bubbles: true }));
        visualViewport.keyboard(0);
        n.scrollTop = n.scrollHeight - n.clientHeight - 42;
        n.dispatchEvent(new Event("scroll"));
      });
      await frames();
      near(await offEnd(), 0, "a boundary swipe ends before the dismissal clamp");
      assert(await page.locator("#latest").isHidden());

      // A question at latest has no hand editor. After a scroll back to
      // latest or Jump, the browser can still scroll to its caret.
      await page.evaluate(() => {
        Object.assign(fixture.tickets[0].agent, { state: "needs attention",
          dialog: { request: "colour", kind: "questions", questions: [{ question: "Which colour?",
            options: [{ label: "Green" }, { label: "Blue" }] }] } });
        fixture.update();
      });
      const input = chat.locator("#attention input");
      await input.fill("Purple");
      await frames();
      near(await offEnd(), 0, "typing at latest without a hand");
      const move = (reader, delta) => chat.evaluate((n, { reader, delta }) => {
        if (reader) n.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaY: delta }));
        n.scrollTop += delta;
        n.dispatchEvent(new Event("scroll"));
      }, { reader, delta });
      for (const via of ["Jump", "scroll"]) {
        await move(true, -80);
        await page.locator("#latest").waitFor();
        if (via === "Jump") await page.locator("#latest").click();
        else await move(true, 80);
        await frames();
        near(await offEnd(), 0, via);
        await input.focus();
        await page.keyboard.insertText("!");
        await frames();
        await move(false, -40);
        await frames();
        assert(await page.locator("#latest").evaluate(el => el.hidden), `caret after ${via} keeps following`);
        await page.evaluate(() => fixture.update());
        await frames();
        near(await offEnd(), 0, "the next render follows the tail");
      }
    }
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: the reader's place through a check, folds, a burst, the keyboard${tabbed ? " and a tab" : ""} passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-scroll-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// A phone shows the current step beside the shin. Wider layouts put it in Chat.
function waitForStep(page, text) {
  return until(page, text => document.querySelector(".agent-activity, #chat .chat-doing")?.textContent.includes(text), text);
}

// New words arriving (T-1601), with motion on as a person's browser has it:
// thoughts are never rows, the newest is one bounded block at the foot whose
// words cross over in place, rows landing under a follower come in line by
// line and leave the follower one, all without a `style` attribute or a CSP
// report; and with motion reduced, none of it moves.
async function arriveFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "no-preference", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    window.fixture.features.push("transcript", "hand_decision_v1");
    localStorage.setItem("mesophon-view", "chat");
    window.violations = [];
    document.addEventListener("securitypolicyviolation", (e) => window.violations.push(e.violatedDirective));
    const t0 = Date.now() - 600000;
    window.fixture.transcript = Array.from({ length: 8 }, (_, i) => ({ at: i * 10, ms: t0 + i * 1000,
      kind: i % 2 ? "reply" : "prompt", text: `Row ${i}. ${"Words enough to wrap a line or two on a phone. ".repeat(4)}` }));
  });
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const chat = page.locator("#chat");
  const frames = () => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(done, 50)))));
  const push = (rows) => page.evaluate((rows) => {
    const at = fixture.transcript.at(-1).at;
    fixture.transcript.push(...rows.map((row, i) => ({ at: at + (i + 1) * 10, ms: Date.now(), ...row })));
  }, rows);
  const agent = (fields) => page.evaluate((fields) => {
    Object.assign(fixture.tickets[0].agent, fields);
    fixture.update();
  }, fields);
  // Every frame from now: arrivals running, the box's height and offset, the
  // jump pill, the `style` attributes inside the conversation and its scroll
  // events.
  const record = () => chat.evaluate((n) => {
    const rec = (window.rec = { frames: [], scrolls: 0, stop: false });
    n.addEventListener("scroll", () => rec.scrolls++);
    const tick = () => {
      const running = n.getAnimations({ subtree: true }).filter((a) => a.id === "arrive" && a.playState === "running").length;
      rec.frames.push({ running, height: n.scrollHeight, off: n.scrollHeight - n.clientHeight - n.scrollTop,
        latest: !!document.querySelector("#latest")?.getClientRects().length, styled: n.querySelectorAll("[style]").length });
      if (!rec.stop) requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  });
  const recorded = () => page.evaluate(() => {
    window.rec.stop = true;
    return window.rec;
  });
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await agent({ state: "working", doing: "Read live.rs", since: Date.now() - 5000, live: undefined });
    await page.locator('.ticket[data-id="ticket-0"]').click();
    await until(page, () => document.querySelector("#chat")?.textContent.includes("Row 7."));
    await frames();

    if (size === "phone") {
      // The top clamp (T-1947), then away from it so a shift with the
      // mascot row is visible in both directions.
      for (const offset of [0, 250]) {
        await agent({ state: "working", doing: "Run the whole suite" });
        await waitForStep(page, "Run the whole suite");
        await chat.evaluate((n, offset) => { n.scrollTop = offset; }, offset);
        await page.locator("#latest").waitFor();
        const layout = () => chat.evaluate(n => ({
          height: n.scrollHeight,
          tops: [...n.querySelectorAll("[data-row-key]")].map(row => row.getBoundingClientRect().top),
        }));
        const working = await layout();
        await agent({ state: "idle", doing: undefined });
        await waitForStep(page, "Idle");
        await frames();
        assert.deepEqual(await layout(), working, "ending a turn without a thought keeps the transcript height and row tops");
      }
      await page.locator("#latest").click();
      await agent({ state: "working", doing: "Read live.rs", since: Date.now() });
      await waitForStep(page, "Read live.rs");
    }

    // The thinking block: the newest thought alone, never a row, two lines'
    // room whatever its length, its colour the resting ink.
    await push([{ kind: "thought", text: "Checking the schema." }, { kind: "tool", text: "Read schema.rs" }]);
    await until(page, () => document.querySelector("#chat .chat-thought-live p")?.textContent === "Checking the schema.");
    await frames();
    assert.equal(await chat.locator(".chat-thought").count(), 0, "a thought is never a row");
    const block = chat.locator(".chat-thought-live");
    const shortHeight = await block.evaluate((n) => n.getBoundingClientRect().height);
    const lineHeight = await block.evaluate((n) => parseFloat(getComputedStyle(n).lineHeight));
    assert(Math.abs(shortHeight - 2 * lineHeight) <= 1, `two lines' room: ${shortHeight} vs ${lineHeight}`);
    const look = await block.evaluate((n) => ({ color: getComputedStyle(n).color,
      fill: getComputedStyle(n.querySelector("p")).webkitTextFillColor }));
    assert(!/rgba\(0, 0, 0, 0\)/.test(look.color), `a solid resting ink: ${look.color}`);
    assert.equal(look.fill, "rgba(0, 0, 0, 0)", "the crest paints the words where motion is welcome");
    // A longer thought: its words cross over in place, clamped, and the
    // block's height does not move.
    const long = `Binary inspection confirms Tip lines start with U+2514 rather than U+23BF. ${"More reasoning. ".repeat(40)}`;
    await push([{ kind: "thought", text: long }, { kind: "tool", text: "Bash(strings agy)" }]);
    await until(page, (long) => document.querySelector("#chat .chat-thought-live p")?.textContent === long, long);
    const swap = await block.evaluate((n) => ({ was: n.dataset.was, text: n.textContent,
      after: getComputedStyle(n, "::after").content, height: n.getBoundingClientRect().height }));
    assert.equal(swap.was, "Checking the schema.", "the old words cross over");
    assert.equal(swap.text, long, "the new words alone are the block's text");
    assert(swap.after.includes("Checking the schema."), `drawn under the new: ${swap.after}`);
    assert(Math.abs(swap.height - shortHeight) <= 0.5, `clamped to two lines: ${swap.height} vs ${shortHeight}`);
    assert.equal(await chat.locator(".chat-thought-live").count(), 1);
    // Only the transcript's step line crosses over.
    await agent({ doing: "Edit live.rs" });
    if (size === "phone") {
      await waitForStep(page, "Edit live.rs");
      assert.equal(await chat.locator(".chat-doing").count(), 0);
    } else {
      await until(page, () => document.querySelector("#chat .chat-doing .swap")?.dataset.was === "Read live.rs");
      assert.equal((await chat.locator(".chat-doing").textContent()).trim(), "Edit live.rs");
    }
    // Another working ticket's conversation, and back: its words are simply
    // there, never crossing over from the ticket left (the page keeps the
    // conversation mounted across tickets where it can).
    const crossovers = () => page.evaluate(() => document.querySelectorAll("#chat .swapped, #chat [data-was]").length);
    const open = async (id) => {
      if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
      await page.locator(`.ticket[data-id="${id}"]`).click();
    };
    await page.evaluate(() => {
      Object.assign(fixture.tickets[2].agent, { state: "working", doing: "Run the other suite", since: Date.now() - 5000 });
      fixture.update();
    });
    await open("ticket-2");
    await waitForStep(page, "Run the other suite");
    assert.equal(await crossovers(), 0, "no words cross over from another ticket's conversation");
    await open("ticket-0");
    await waitForStep(page, "Edit live.rs");
    assert.equal(await crossovers(), 0, "nor back");
    await until(page, () => document.querySelector("#chat")?.textContent.includes("Row 7."));
    await until(page, () => { const n = document.querySelector("#chat"); return n.scrollHeight - n.clientHeight - n.scrollTop < 24; });

    // Rows landing under a follower come in line by line, and the follower
    // stays one: the box's height holds while they travel, there is one
    // scroll (the placement), no jump pill, no `style` attribute.
    await frames();
    await record();
    await push([
      { kind: "reply", text: `A reply with words. ${"Enough words to take several lines on any screen. ".repeat(6)}` },
      { kind: "tool", text: "Read a.rs" }, { kind: "tool", text: "Read b.rs" },
      { kind: "reply", text: `Another reply. ${"And more lines under it. ".repeat(8)}` },
    ]);
    await until(page, () => document.querySelector("#chat").textContent.includes("Another reply."));
    await page.waitForTimeout(700);
    const run = await recorded();
    const moving = run.frames.filter((f) => f.running > 0);
    assert(moving.length >= 2, `the rows came in over several frames: ${moving.length}`);
    assert(moving.length * 16 <= 700, "and landed within the ceiling");
    assert.equal(new Set(moving.map((f) => f.height)).size, 1, "the box's height holds while rows travel");
    assert(run.frames.every((f) => !f.latest), "a follower is never offered the way to the end");
    assert(run.frames.every((f) => f.styled === 0), "no style attribute, ever");
    assert(run.scrolls <= 2, `the placement's scroll alone: ${run.scrolls}`);
    assert(run.frames.at(-1).off < 24, "at the end");
    assert(!(await page.locator("#latest").isVisible()));
    // A reader who scrolls up while rows travel has them land where they are
    // going first, and their place is theirs.
    await record();
    await push([{ kind: "reply", text: `Yet more. ${"Lines and lines. ".repeat(20)}` }]);
    await until(page, () => window.rec.frames.some((f) => f.running > 0));
    await chat.evaluate((n) => n.dispatchEvent(new WheelEvent("wheel", { deltaY: -200 })));
    await chat.evaluate((n) => (n.scrollTop -= 200));
    await frames();
    const after = await recorded();
    assert.equal(after.frames.at(-1).running, 0, "landed at the reader's touch");
    await page.locator("#latest").waitFor();
    await page.locator("#latest").click();
    await until(page, () => { const n = document.querySelector("#chat"); return n.scrollHeight - n.clientHeight - n.scrollTop < 24; });

    // A reply ended the thinking; the next thought brings the block back.
    assert.equal(await chat.locator(".chat-thought-live").count(), 0, "a reply ends the thinking");
    await push([{ kind: "thought", text: "Writing it up." }, { kind: "tool", text: "Read notes.md" }]);
    await until(page, () => document.querySelector("#chat .chat-thought-live p")?.textContent === "Writing it up.");
    // The turn ends: the block holds, still, until its reply lands in its
    // place; then the next turn shows no earlier turn's thought.
    await frames();
    const tail = () => chat.evaluate(n => ({
      height: n.scrollHeight, end: Math.round(n.scrollHeight - n.clientHeight - n.scrollTop),
    }));
    const beforeEnd = await tail();
    await agent({ state: "idle", doing: undefined, since: Date.now() });
    await until(page, () => document.querySelector("#chat .chat-thought-live.chat-thought-held"));
    await frames();
    assert.deepEqual(await tail(), beforeEnd, "the held thought keeps the transcript height and distance to the end");
    await push([{ kind: "reply", text: "The tip row is fixed." }]);
    await until(page, () => document.querySelector("#chat").textContent.includes("The tip row is fixed.") && !document.querySelector("#chat .chat-thought-live"));
    await agent({ state: "working", doing: undefined, since: Date.now() + 5000 });
    await push([{ kind: "prompt", text: "and the narrow width?" }]);
    await waitForStep(page, "Thinking…");
    assert.equal(await chat.locator(".chat-thought-live").count(), 0, "no thought yet this turn");
    // One call is one row (T-1904): the transcript holds the call from its
    // start and the live step names the same call. While it runs its own row
    // carries the live row's dot; once the step moves on, the same row is
    // the finished one. The `one-call` flow holds the rest.
    const sleep = "Sleep for 25 seconds";
    const drawnAs = () => page.evaluate((sleep) => [...document.querySelectorAll("#chat .chat-row")]
      .filter((r) => r.textContent.includes(sleep) && getComputedStyle(r).visibility !== "hidden")
      .map((r) => r.classList.contains("chat-doing") ? "live" : r.dataset.rowKey + (r.classList.contains("chat-tool-live") ? "*" : "")), sleep);
    await push([{ kind: "tool", text: sleep }]);
    await until(page, (sleep) => [...document.querySelectorAll("#chat .chat-tool")].some((r) => r.textContent.includes(sleep)), sleep);
    const [callKey] = await drawnAs();
    assert(callKey && callKey !== "live", `the call's row: ${callKey}`);
    await agent({ doing: sleep, doing_row: { conversation: "conversation-a", at: Number(callKey.split(":").at(-1).split(".")[0]), n: 0 } });
    await waitForStep(page, sleep);
    await frames();
    assert.deepEqual(await drawnAs(), [`${callKey}*`], "a running call is its own row, with the live row's dot");
    await agent({ doing: "thinking", doing_row: undefined });
    await waitForStep(page, "Thinking…");
    await frames();
    assert.deepEqual(await drawnAs(), [callKey], "and once it finished, the same row alone");
    // A new conversation of thoughts alone so far: its first rows (a fold
    // and a reply, every one of them new) come in too.
    await page.evaluate(() => {
      fixture.conversation = "conversation-b";
      fixture.transcript = [{ at: 0, ms: Date.now(), kind: "thought", text: "Reading the ticket." }];
    });
    await agent({ state: "working", doing: "Read live.rs", since: Date.now() - 1000 });
    await until(page, () => document.querySelector("#chat .chat-thought-live p")?.textContent === "Reading the ticket.");
    await frames();
    assert.equal(await chat.evaluate((n) => n.querySelectorAll(".chat-rows > [data-row-key]").length), 0, "thoughts alone so far");
    await record();
    await push([{ kind: "tool", text: "Read a.rs" }, { kind: "tool", text: "Read b.rs" },
      { kind: "reply", text: `First words. ${"Lines that come in. ".repeat(12)}` }]);
    await until(page, () => document.querySelector("#chat .chat-run") && document.querySelector("#chat").textContent.includes("First words."));
    await page.waitForTimeout(500);
    const first = await recorded();
    assert(first.frames.some((f) => f.running > 0), "a conversation's first rows come in line by line");
    // Toggling a folded run open or closed is a local press, never a streamed
    // arrival (T-1926 review).
    await frames();
    await record();
    await chat.locator(".chat-run").click();
    await until(page, () => document.querySelectorAll("#chat .chat-tool").length === 2);
    await page.waitForTimeout(200);
    const openedRun = await recorded();
    assert(openedRun.frames.every((f) => f.running === 0), "opening a tool run starts no arrive animation");
    await record();
    await chat.locator(".chat-run").click();
    await until(page, () => document.querySelectorAll("#chat .chat-tool").length === 0);
    await page.waitForTimeout(200);
    const closedRun = await recorded();
    assert(closedRun.frames.every((f) => f.running === 0), "closing a tool run starts no arrive animation");
    // Motion reduced: the same words, nothing moving.
    await page.emulateMedia({ reducedMotion: "reduce" });
    await push([{ kind: "thought", ms: Date.now() + 6000, text: "Measuring at 80 columns." }, { kind: "tool", text: "Read live.rs" },
      { kind: "reply", text: `Measured. ${"Words. ".repeat(30)}` }]);
    await record();
    await until(page, () => document.querySelector("#chat").textContent.includes("Measured."));
    await page.waitForTimeout(300);
    const still = await recorded();
    assert(still.frames.every((f) => f.running === 0), "no rows travel with motion reduced");
    if (size === "phone") {
      // A running turn can have an open hand. Typing its note hides the
      // whole composer, so the transcript must carry the step until it returns.
      await page.evaluate(() => {
        const t = fixture.tickets[0];
        fixture.conversation = "working-hand";
        fixture.transcript = [];
        fixture.decisionOptions = ["QA", "Review"];
        t.hand_board = "board-a";
        t.person_hands = [{ id: "lane", session: t.agent.session, asker: t.agent.provider, kind: "decision",
          reason: "Which lane?", revision: 1, ms: Date.now(), status: "open", waits: true, action: "answer_decision" }];
        fixture.update();
      });
      const lane = chat.locator('[data-hand="lane"]');
      await lane.getByRole("button", { name: "Answer", exact: true }).click();
      const options = lane.locator(".decision-radios");
      await options.waitFor();
      await frames();
      const choicesTop = (await options.boundingBox()).y;
      await agent({ live: "While choosing. ".repeat(80) });
      await chat.locator(".chat-live").waitFor();
      await frames();
      assert.equal((await options.boundingBox()).y, choicesTop, "arriving text leaves the unchosen options in view");
      await agent({ live: undefined });
      await chat.locator(".chat-live").waitFor({ state: "detached" });
      await lane.getByRole("radio", { name: "QA", exact: true }).check();
      const note = lane.getByRole("textbox", { name: "Optional note" });
      const keyboard = height => page.evaluate(height => {
        Object.defineProperty(visualViewport, "height", { configurable: true, value: height });
        visualViewport.dispatchEvent(new Event("resize"));
      }, height);
      const checkStep = async hidden => {
        await frames();
        assert.equal(await page.locator(".agent-row").isHidden(), hidden);
        assert.deepEqual(await chat.locator(".chat-doing").allTextContents(), hidden ? ["Read live.rs"] : []);
        assert(await inView(page.locator(hidden ? "#chat .chat-doing" : ".agent-activity"), hidden ? "#chat" : "#detail"));
      };
      await note.focus();
      await keyboard(Math.min(500, viewport.height - 120));
      await checkStep(true);
      await note.blur();
      await checkStep(false);
      await note.focus();
      await checkStep(true);
      await keyboard(viewport.height);
      await checkStep(false);
      const radio = lane.getByRole("radio", { name: "QA", exact: true });
      await radio.focus();
      await frames();
      const radioTop = (await radio.boundingBox()).y;
      const outerTop = () => page.locator(".pane-transcript .detail-scroll").evaluate(n => n.scrollTop);
      const outer = await outerTop();
      await page.evaluate(() => {
        fixture.transcript.push(...Array.from({ length: 12 }, (_, i) => ({
          at: 20 + i * 10, ms: Date.now(), kind: "reply", text: "Waiting reply " + i + ". " + "words ".repeat(28),
        })));
        fixture.update();
      });
      await until(page, () => document.querySelector("#latest span").textContent.startsWith("New words"));
      await frames();
      assert.equal((await radio.boundingBox()).y, radioTop, "words wait while the radio stays focused");
      const padding = () => chat.evaluate(n => getComputedStyle(n).scrollPaddingBottom);
      assert.notEqual(await padding(), "56px", "the waiting pill takes no caret room");
      await radio.blur();
      assert.equal(await padding(), "56px", "outside the editor leave room for Jump");
      await radio.focus();
      await page.locator("#latest").click();
      await until(page, () => document.querySelector("#chat").textContent.includes("Waiting reply 11"));
      await frames();
      assert(await chat.evaluate(n => n.scrollHeight - n.clientHeight - n.scrollTop < 2), "one Jump reaches the tail");
      await push([{ kind: "reply", text: "After the jump" }]);
      await until(page, () => document.querySelector("#chat").textContent.includes("After the jump"));
      await frames();
      assert(await chat.evaluate(n => n.scrollHeight - n.clientHeight - n.scrollTop < 2), "a later render cannot bounce to the editor");
      assert.equal(await outerTop(), outer, "Jump did not move the outer pane");
      await agent({ live: "Writing more. ".repeat(70) + " `tail`" });
      await chat.locator(".chat-live code").click();
      await agent({ live: undefined });
      await push([{ kind: "reply", text: "Final after copy. " + "words ".repeat(120) }]);
      await until(page, () => document.querySelector("#chat").textContent.includes("Final after copy."));
      await frames();
      assert(await chat.evaluate(n => n.scrollHeight - n.clientHeight - n.scrollTop < 2), "copying at the end does not interrupt following");
    }
    assert.equal(await page.evaluate(() => window.violations.length), 0, "no CSP report");
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: the thinking block, words crossing over, rows line by line under a follower and reduced motion passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-arrive-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// One tool call, one row (T-1904). Claude writes a call as it begins and
// the host's live step is read from the same record, so the call is a row
// and the live step at once. The host names the step's row (`doing_row`);
// when that row is the last thing drawn before the live line the two are
// one in the row's place (the row takes the dot, the live row keeps its
// line, empty): no row leaves, nothing moves, the height is the unnamed
// page's, no arrival replays. Otherwise (no name, another record named,
// anything between them) both are drawn, as before, and the running call's
// words are at the end of the chat. On phones the step stays beside the
// shin even when the tool row carries the dot.
async function oneCallFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "no-preference", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    window.fixture.features.push("transcript");
    localStorage.setItem("mesophon-view", "chat");
    window.fixture.transcript = [{ at: 0, ms: Date.now(), kind: "prompt", text: "Start." }];
  });
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const chat = page.locator("#chat");
  const frames = () => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(done, 80)))));
  const agent = (fields) => page.evaluate((fields) => {
    Object.assign(fixture.tickets[0].agent, fields);
    fixture.update();
  }, fields);
  // Long enough that every case's conversation overflows its box.
  const words = (i) => `Reply ${i}. ${"Words enough to wrap a line or two on a phone. ".repeat(size === "phone" ? 3 : 18)}`;
  // A conversation of its own per case: replies, then `tail` (rows dated now,
  // in this spell of work).
  let n = 0;
  const start = async (tail, replies = 6) => {
    const name = `one-call-${++n}`;
    await page.evaluate(({ name, tail, replies, words }) => {
      const now = Date.now();
      fixture.transcriptHold = false;
      fixture.releaseTranscript();
      fixture.conversation = name;
      fixture.transcript = [
        ...Array.from({ length: replies }, (_, i) => ({ at: i * 10, ms: now - 1000, kind: i % 2 ? "reply" : "prompt", text: words[i] })),
        ...tail.map((row, i) => ({ at: (replies + i) * 10, ms: now, ...row })),
      ];
      Object.assign(fixture.tickets[0].agent, { state: "working", provider: "claude", doing: "thinking", doing_row: undefined,
        since: now - 60000, live: undefined, hands: [] });
      delete fixture.tickets[0].hand;
      fixture.update();
    }, { name, tail, replies, words: Array.from({ length: replies }, (_, i) => words(i)) });
    // The newest row's key, or its fold's.
    const lastAt = (replies + tail.length - 1) * 10;
    await until(page, ({ name, lastAt }) => [...document.querySelectorAll("#chat [data-row-key]")].some((el) =>
      el.dataset.rowKey.startsWith(`${name}|`) && el.dataset.rowKey.endsWith(`:${lastAt}.0`)) ||
      [...document.querySelectorAll("#chat .chat-run")].some((el) => el.dataset.rowKey.startsWith(`run:${name}|`)), { name, lastAt });
    await waitForStep(page, "Thinking…");
    await frames();
    return name;
  };
  const push = (rows) => page.evaluate((rows) => {
    const at = fixture.transcript.at(-1).at;
    fixture.transcript.push(...rows.map((row, i) => ({ at: at + (i + 1) * 10, ms: Date.now(), ...row })));
  }, rows);
  // Where everything stands: every keyed row's top in the box, the live
  // row's, the distance to the end, Jump to latest, and every visible line
  // with the step's words (a row's key, `*` when it carries the dot, `live`
  // for the separate live row, including the phone's agent row).
  const phoneStep = size === "phone" ? ["live"] : [];
  const snap = (text) => chat.evaluate((n, text) => {
    const box = n.getBoundingClientRect();
    const top = (el) => Math.round((el.getBoundingClientRect().top - box.top) * 2) / 2;
    const doing = document.querySelector(".agent-activity, #chat .chat-doing");
    const latest = document.querySelector("#latest");
    return {
      rows: [...n.querySelectorAll(".chat-rows > [data-row-key]")].map((el) => `${el.dataset.rowKey}@${top(el)}`),
      doing: doing ? top(doing) : null,
      end: Math.round(n.scrollHeight - n.clientHeight - n.scrollTop),
      latest: !!latest && !latest.hidden && latest.getClientRects().length > 0,
      shown: [...document.querySelectorAll("#chat .chat-row, .agent-activity")].filter((el) => el.getClientRects().length && getComputedStyle(el).visibility !== "hidden" &&
        el.textContent.includes(text)).map((el) => el.matches(".chat-doing, .agent-activity") ? "live" : `${el.dataset.rowKey}${el.classList.contains("chat-tool-live") ? "*" : ""}`),
    };
  }, text);
  const read = async (fromEnd) => {
    await chat.evaluate((n) => n.dispatchEvent(new WheelEvent("wheel", { deltaY: -100 })));
    await chat.evaluate((n, d) => { n.scrollTop = n.scrollHeight - n.clientHeight - d; }, fromEnd);
    await frames();
    await frames();
  };
  // Arrivals running from now on, and whether a row element was replaced.
  const watch = () => chat.evaluate((n) => {
    window.arrivals = 0;
    for (const el of n.querySelectorAll("[data-row-key]")) el.dataset.kept = "1";
    const tick = () => {
      window.arrivals += n.getAnimations({ subtree: true }).filter((a) => a.id === "arrive").length;
      if (window.arrivals >= 0) requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  });
  const kept = (key) => page.evaluate((key) => document.querySelector(`#chat [data-row-key="${key}"]`)?.dataset.kept === "1", key);
  // Each case on its own, so a run names every one that fails.
  const failures = [];
  const kase = async (name, fn) => {
    try {
      await fn();
    } catch (error) {
      failures.push(`${name}: ${String(error.message).split("\n").slice(0, 3).join(" ")}`);
      await page.screenshot({ path: path.join(output, `${engineName}-${size}-one-call-${name}.png`) });
    }
  };
  const sleep = "Bash sleep 25";
  let c;
  // The host's step, naming the row it was read from.
  const step = (text, at, n = 0, conversation = c) => agent({ doing: text, doing_row: { conversation, at, n } });
  const stepShown = text => waitForStep(page, text);
  // A reader at the end can see the step, even below a bubble or hands.
  const stepInView = (text) => page.evaluate(text => {
    const el = document.querySelector(".agent-activity, #chat .chat-doing");
    const box = el.closest("#chat")?.getBoundingClientRect() ?? { top: 0, bottom: innerHeight };
    const r = el.getBoundingClientRect();
    return getComputedStyle(el).visibility !== "hidden" && el.textContent.includes(text) && r.bottom > box.top && r.top < box.bottom;
  }, text);
  const atEnd = () => until(page, () => { const n = document.querySelector("#chat"); return n.scrollHeight - n.clientHeight - n.scrollTop < 2; });
  // The transcript's answers held from now: what is pushed waits.
  const hold = async () => {
    await page.evaluate(() => { fixture.transcriptHold = true; });
    await until(page, () => fixture.heldTranscript.length > 0);
  };
  const release = () => page.evaluate(() => { fixture.transcriptHold = false; fixture.releaseTranscript(); });
  const same = (a, b, what) => {
    assert.deepEqual(b.rows, a.rows, `${what}: every row keeps its key and its place`);
    assert.equal(b.doing, a.doing, `${what}: the live row's line stays`);
    assert.equal(b.end, a.end, `${what}: the distance to the end holds`);
    assert.equal(b.latest, a.latest, `${what}: Jump to latest stays as it was`);
  };
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await agent({ state: "working", doing: "thinking", since: Date.now() - 60000 });
    await page.locator('.ticket[data-id="ticket-0"]').click();
    await until(page, () => document.querySelector("#chat")?.textContent.includes("Start."));

    // The reviewer's first: two calls folded, opened, a reader 32 px above
    // the end; the step names the newest. Nothing moves, Jump stays, the
    // height is the unnamed page's (main's picture), and back at thinking
    // nothing moves again and nothing arrives again.
    await kase("reader-32", async () => {
      c = await start([{ kind: "tool", text: "Read main.rs" }, { kind: "tool", text: sleep }]);
      await chat.locator(".chat-run").evaluate((el) => el.click());
      await until(page, (sleep) => [...document.querySelectorAll("#chat .chat-tool")].some((el) => el.textContent.includes(sleep)), sleep);
      await read(32);
      const call = `${c}|tool:70.0`;
      const before = await snap(sleep);
      assert.deepEqual(before.shown, [call], "the call's row");
      assert(before.end >= 30 && before.latest, `a reader above the end: ${before.end}`);
      await watch();
      await step(sleep, 70);
      await stepShown(sleep);
      await frames();
      const running = await snap(sleep);
      same(before, running, "the step starts");
      assert.deepEqual(running.shown, [`${call}*`, ...phoneStep], "one row for the running call: its own, with the dot");
      assert(await kept(call), "the row's element stayed");
      const height = await chat.evaluate((n) => n.scrollHeight);
      await agent({ doing_row: undefined });
      await frames();
      const unnamed = await snap(sleep);
      same(running, unnamed, "unnamed (main's picture)");
      assert.deepEqual(unnamed.shown, [call, "live"], "unnamed, both");
      assert.equal(await chat.evaluate((n) => n.scrollHeight), height, "the height is main's");
      await step(sleep, 70);
      await frames();
      await agent({ doing: "thinking", doing_row: undefined });
      await stepShown("Thinking…");
      await frames();
      const after = await snap(sleep);
      same(before, after, "the step ends");
      assert.deepEqual(after.shown, [call], "the same row, finished");
      assert(await kept(call), "the row's element stayed");
      assert.equal(await page.evaluate(() => window.arrivals), 0, "nothing arrived again");
    });

    // The reviewer's second: a reader 130 px up, the same words on an older
    // row, and a newer page waiting with the named call: both drawn.
    await kase("newer-page", async () => {
      c = await start([{ kind: "tool", text: "Read live.rs" }], 7);
      await read(130);
      const first = `${c}|tool:70.0`;
      await push([...Array.from({ length: 10 }, (_, i) => ({ kind: "reply", text: words(20 + i) })), { kind: "tool", text: "Read live.rs" }]);
      await until(page, () => document.querySelector("#latest")?.textContent.includes("New"));
      await frames();
      const waiting = await snap("Read live.rs");
      await watch();
      await step("Read live.rs", 180);
      await stepShown("Read live.rs");
      await frames();
      const older = await snap("Read live.rs");
      same(waiting, older, "a newer page waits");
      assert.deepEqual(older.shown, [first, "live"], "the finished call stays, and the live row names the step");
      assert(await kept(first));
    });

    // The same command again after words: the first stays finished; the
    // second, once it lands, is the running row; a third, its record held
    // back, leaves the second finished.
    await kase("same-command", async () => {
      c = await start([{ kind: "tool", text: sleep }, { kind: "reply", text: "Slept. Again." }]);
      await step(sleep, 80);
      await stepShown(sleep);
      await frames();
      assert.deepEqual((await snap(sleep)).shown, [`${c}|tool:60.0`, "live"], "the step before its row: both");
      await read(60);
      const second = await snap(sleep);
      await watch();
      await push([{ kind: "tool", text: sleep }]);
      await until(page, (key) => document.querySelector(`#chat [data-row-key="${key}"]`), `${c}|tool:80.0`);
      await frames();
      const again = await snap(sleep);
      assert.deepEqual(again.shown, [`${c}|tool:60.0`, `${c}|tool:80.0*`, ...phoneStep], "the second call's row is the running one");
      assert.deepEqual(again.rows.slice(0, second.rows.length), second.rows, "nothing above moved");
      assert(await kept(`${c}|tool:60.0`));
      await hold();
      await push([{ kind: "reply", text: "Slept twice." }, { kind: "tool", text: sleep }]);
      await step(sleep, 100);
      await frames();
      assert.deepEqual((await snap(sleep)).shown, [`${c}|tool:60.0`, `${c}|tool:80.0`, "live"], "a finished call never keeps the dot");
      await release();
      await until(page, (key) => document.querySelector(`#chat [data-row-key="${key}"]`), `${c}|tool:100.0`);
      await frames();
      assert.deepEqual((await snap(sleep)).shown, [`${c}|tool:60.0`, `${c}|tool:80.0`, `${c}|tool:100.0*`, ...phoneStep]);
    });

    // Round 2's first: the same command run again in a new turn while the
    // transcript's answer is held. The finished call never takes the dot.
    await kase("held-again", async () => {
      c = await start([{ kind: "tool", text: sleep }]);
      await step(sleep, 60);
      await stepShown(sleep);
      await until(page, () => document.querySelector("#chat .chat-tool-live"));
      await hold();
      await push([{ kind: "reply", text: "Finished." }]);
      await agent({ state: "idle", doing: undefined, doing_row: undefined, since: Date.now() });
      await frames();
      await push([{ kind: "prompt", text: "Again, please." }]);
      await agent({ state: "working", doing: "thinking", since: Date.now() });
      await push([{ kind: "tool", text: sleep }]);
      await step(sleep, 90);
      await stepShown(sleep);
      await frames();
      assert.deepEqual((await snap(sleep)).shown, [`${c}|tool:60.0`, "live"], "no dot on the finished call");
      await release();
      await until(page, (key) => document.querySelector(`#chat [data-row-key="${key}"]`), `${c}|tool:90.0`);
      await frames();
      assert.deepEqual((await snap(sleep)).shown, [`${c}|tool:60.0`, `${c}|tool:90.0*`, ...phoneStep]);
    });

    // After `/clear`: the new conversation's step never lights the old one's
    // row, before its page or after.
    await kase("clear", async () => {
      c = await start([{ kind: "tool", text: sleep }]);
      await step(sleep, 60);
      await until(page, () => document.querySelector("#chat .chat-tool-live"));
      await hold();
      const fresh = `${c}-cleared`;
      await page.evaluate(({ fresh, sleep }) => {
        fixture.conversation = fresh;
        fixture.transcript = [{ at: 0, ms: Date.now(), kind: "notice", text: "conversation cleared" },
          { at: 10, ms: Date.now(), kind: "prompt", text: "Sleep again." }, { at: 20, ms: Date.now(), kind: "tool", text: sleep }];
      }, { fresh, sleep });
      await agent({ since: Date.now() });
      await step(sleep, 20, 0, fresh);
      await frames();
      assert.deepEqual((await snap(sleep)).shown, [`${c}|tool:60.0`, "live"], "the old conversation's call stays finished");
      await release();
      await until(page, (key) => document.querySelector(`#chat [data-row-key="${key}"]`), `${fresh}|tool:20.0`);
      await frames();
      assert.deepEqual((await snap(sleep)).shown, [`${fresh}|tool:20.0*`, ...phoneStep]);
    });

    // A reconnect with a later spell and a new call whose row has not come:
    // the old call stays finished.
    await kase("reconnect-later", async () => {
      c = await start([{ kind: "tool", text: sleep }]);
      await step(sleep, 60);
      await until(page, () => document.querySelector("#chat .chat-tool-live"));
      await hold();
      await push([{ kind: "reply", text: "Once more." }, { kind: "tool", text: sleep }]);
      await page.evaluate(({ sleep, c }) => {
        Object.assign(fixture.tickets[0].agent, { since: Date.now(), doing: sleep, doing_row: { conversation: c, at: 80, n: 0 } });
        window.links = new Set();
        const shell = document.querySelector("#shell");
        new MutationObserver(() => window.links.add(shell.dataset.link)).observe(shell, { attributeFilter: ["data-link"] });
        fixture.channel().close();
      }, { sleep, c });
      await until(page, () => window.links.size > 0 && document.querySelector("#shell").dataset.link === "live");
      await stepShown(sleep);
      await frames();
      assert.deepEqual((await snap(sleep)).shown, [`${c}|tool:60.0`, "live"], "back, the finished call has no dot");
      await release();
    });

    // A different step seen in between, then the same words again: the
    // older call never takes the dot.
    await kase("step-between", async () => {
      c = await start([{ kind: "tool", text: sleep }]);
      await hold();
      await push([{ kind: "tool", text: "Read notes.md" }]);
      await step("Read notes.md", 70);
      await stepShown("Read notes.md");
      await push([{ kind: "reply", text: "Noted." }, { kind: "tool", text: sleep }]);
      await step(sleep, 90);
      await stepShown(sleep);
      await frames();
      assert.deepEqual((await snap(sleep)).shown, [`${c}|tool:60.0`, "live"], "no dot on the older call");
      await release();
    });

    // A sent bubble under the running call: the call's words stay at the
    // end of the chat (the live line), never only on a row scrolled away.
    await kase("bubble", async () => {
      c = await start([{ kind: "tool", text: sleep }]);
      await step(sleep, 60);
      await until(page, () => document.querySelector("#chat .chat-tool-live"));
      const said = `Consider this too. ${"Here is another line to review. ".repeat(40)}`.trim();
      await page.locator("#prompt").fill(said);
      await page.locator("#send").click();
      await chat.locator(".chat-ghost").waitFor();
      await atEnd();
      await frames();
      assert.deepEqual((await snap(sleep)).shown, [`${c}|tool:60.0`, "live"], "no dot over the bubble");
      assert(await stepInView(sleep), "the running call's words at the end");
      await push([{ kind: "prompt", text: said }]);
      await until(page, () => !document.querySelector("#chat .chat-ghost"));
    });

    // Three hands drawn under the running call: the same.
    await kase("hands", async () => {
      c = await start([{ kind: "tool", text: sleep }]);
      await step(sleep, 60);
      await until(page, () => document.querySelector("#chat .chat-tool-live"));
      await page.evaluate(() => {
        const now = Date.now();
        const reason = (i) => `Question ${i}: ${"which of the two widths should the narrow label keep? ".repeat(6)}`;
        fixture.tickets[0].agent.hands = [1, 2, 3].map((i) => ({ id: `t1904-h${i}`, ms: now + i * 1000, reason: reason(i) }));
        fixture.tickets[0].hand = { reason: reason(1), more: 2 };
        fixture.update();
      });
      await until(page, () => document.querySelectorAll("#chat [data-hand]").length >= 3);
      await atEnd();
      await frames();
      assert.deepEqual((await snap(sleep)).shown, [`${c}|tool:60.0`, "live"], "no dot over the hands");
      assert(await stepInView(sleep), "the running call's words at the end");
    });

    // Parallel calls in one record: Claude names the first, which is not the
    // last thing drawn, so both; a named call that is the last is one row.
    await kase("parallel", async () => {
      c = await start([{ kind: "reply", text: "Two at once." }]);
      await page.evaluate(() => {
        const at = fixture.transcript.at(-1).at + 10;
        fixture.transcript.push({ at, ms: Date.now(), kind: "tool", text: "Read a.rs" }, { at, ms: Date.now(), kind: "tool", text: "Read b.rs" });
      });
      await until(page, () => document.querySelector("#chat .chat-run"));
      await chat.locator(".chat-run").evaluate((el) => el.click());
      await until(page, () => document.querySelectorAll("#chat .chat-tool").length === 2);
      await frames();
      const parallel = await snap("Read");
      await step("Read a.rs", 70, 0);
      await stepShown("Read a.rs");
      await frames();
      const first = await snap("Read a.rs");
      same(parallel, first, "the first of two named");
      assert.deepEqual(first.shown, [`${c}|tool:70.0`, "live"], "the first call is not the last drawn: both");
      await step("Read b.rs", 70, 1);
      await stepShown("Read b.rs");
      await frames();
      const last = await snap("Read b.rs");
      same(parallel, last, "the second of two named");
      assert.deepEqual(last.shown, [`${c}|tool:70.1*`, ...phoneStep], "a named parallel call, the last drawn: one row");
    });

    // The same, with one label for both calls: the name, never the words,
    // says which row runs.
    await kase("parallel-same", async () => {
      c = await start([{ kind: "reply", text: "Two at once." }]);
      await page.evaluate(() => {
        const at = fixture.transcript.at(-1).at + 10;
        fixture.transcript.push({ at, ms: Date.now(), kind: "tool", text: "Read main.rs" }, { at, ms: Date.now(), kind: "tool", text: "Read main.rs" });
      });
      await until(page, () => document.querySelector("#chat .chat-run"));
      await chat.locator(".chat-run").evaluate((el) => el.click());
      await until(page, () => document.querySelectorAll("#chat .chat-tool").length === 2);
      await frames();
      const parallel = await snap("Read main.rs");
      await agent({ doing: "Read main.rs", doing_row: undefined });
      await stepShown("Read main.rs");
      await frames();
      const unnamed = await snap("Read main.rs");
      same(parallel, unnamed, "unnamed");
      assert.deepEqual(unnamed.shown, [`${c}|tool:70.0`, `${c}|tool:70.1`, "live"], "unnamed: both, no dot");
      await step("Read main.rs", 70, 0);
      await frames();
      const first = await snap("Read main.rs");
      same(parallel, first, "the first named");
      assert.deepEqual(first.shown, [`${c}|tool:70.0`, `${c}|tool:70.1`, "live"], "the first named is not the last drawn: both");
      await step("Read main.rs", 70, 1);
      await until(page, () => document.querySelector("#chat .chat-tool-live"));
      await frames();
      const last = await snap("Read main.rs");
      same(parallel, last, "the second named");
      assert.deepEqual(last.shown, [`${c}|tool:70.0`, `${c}|tool:70.1*`, ...phoneStep], "the second named, the last drawn: one row");
    });

    // Two calls of one label in two records, the fold open; B came back while
    // A runs on. The host names no row (B returned) or A's (not the last
    // drawn): the returned B never takes the dot, the step stays its own line.
    await kase("returned", async () => {
      c = await start([{ kind: "reply", text: "Reading both." }]);
      await page.evaluate(() => {
        const at = fixture.transcript.at(-1).at;
        fixture.transcript.push({ at: at + 10, ms: Date.now(), kind: "tool", text: "Read main.rs" }, { at: at + 20, ms: Date.now(), kind: "tool", text: "Read main.rs" });
      });
      await until(page, () => document.querySelector("#chat .chat-run"));
      await chat.locator(".chat-run").evaluate((el) => el.click());
      await until(page, () => document.querySelectorAll("#chat .chat-tool").length === 2);
      await frames();
      const before = await snap("Read main.rs");
      await agent({ doing: "Read main.rs", doing_row: undefined });
      await stepShown("Read main.rs");
      await frames();
      const back = await snap("Read main.rs");
      same(before, back, "B returned, unnamed");
      assert.deepEqual(back.shown, [`${c}|tool:70.0`, `${c}|tool:80.0`, "live"], "B returned: no dot, the step its own line");
      await step("Read main.rs", 70, 0);
      await frames();
      const a = await snap("Read main.rs");
      same(before, a, "A named");
      assert.deepEqual(a.shown, [`${c}|tool:70.0`, `${c}|tool:80.0`, "live"], "A named, B after it: both, no dot on B");
      assert.equal(await page.locator("#chat .chat-tool-live").count(), 0, "no row carries the dot");
    });

    // Another provider's step comes unnamed: both drawn.
    for (const provider of ["codex", "agy"]) await kase(provider, async () => {
      c = await start([{ kind: "tool", text: "Write notes.md" }]);
      await agent({ provider });
      await frames();
      const other = await snap("Write notes.md");
      await agent({ doing: "Write notes.md", doing_row: undefined });
      await stepShown("Write notes.md");
      await frames();
      const drawn = await snap("Write notes.md");
      same(other, drawn, provider);
      assert.deepEqual(drawn.shown, [`${c}|tool:60.0`, "live"], `${provider}: both drawn`);
    });

    // The step before its row: the live row names it; once the row lands,
    // the row is the running one and the live row gives way, in place.
    await kase("step-first", async () => {
      c = await start([{ kind: "reply", text: "Reading it." }]);
      await step("Read b.rs", 70);
      await stepShown("Read b.rs");
      await frames();
      const first = await snap("Read b.rs");
      assert.deepEqual(first.shown, ["live"]);
      await push([{ kind: "tool", text: "Read b.rs" }]);
      await until(page, (key) => document.querySelector(`#chat [data-row-key="${key}"]`), `${c}|tool:70.0`);
      await frames();
      const landed = await snap("Read b.rs");
      assert.deepEqual(landed.shown, [`${c}|tool:70.0*`, ...phoneStep], "one row");
      assert.equal(landed.rows.length, first.rows.length + 1, "the row came in, none left");
    });

    // A cold open mid-call: the call is its row, with the dot, at once.
    await kase("cold", async () => {
      if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
      else await page.locator('.ticket[data-id="ticket-2"]').click();
      await page.evaluate((sleep) => {
        const now = Date.now();
        fixture.conversation = "one-call-cold";
        fixture.transcript = [{ at: 0, ms: now - 1000, kind: "prompt", text: "Sleep." }, { at: 10, ms: now, kind: "tool", text: sleep }];
        Object.assign(fixture.tickets[0].agent, { state: "working", provider: "claude", doing: sleep, since: now - 60000,
          doing_row: { conversation: "one-call-cold", at: 10, n: 0 } });
        fixture.update();
      }, sleep);
      await page.locator('.ticket[data-id="ticket-0"]').click();
      await until(page, () => document.querySelector('#chat [data-row-key="one-call-cold|tool:10.0"]'));
      await frames();
      assert.deepEqual((await snap(sleep)).shown, ["one-call-cold|tool:10.0*", ...phoneStep], "a cold open mid-call");
    });

    // The connection checked and back mid-call: the same row, never drawn
    // away, where it stood, nothing arriving again.
    await kase("back", async () => {
      c = await start([{ kind: "tool", text: sleep }]);
      await step(sleep, 60);
      await stepShown(sleep);
      await frames();
      const call = `${c}|tool:60.0`;
      const steady = await snap(sleep);
      assert.deepEqual(steady.shown, [`${call}*`, ...phoneStep]);
      await watch();
      await page.evaluate(() => {
        window.links = new Set();
        const shell = document.querySelector("#shell");
        new MutationObserver(() => window.links.add(shell.dataset.link)).observe(shell, { attributeFilter: ["data-link"] });
        fixture.channel().close();
      });
      await until(page, () => window.links.size > 0 && document.querySelector("#shell").dataset.link === "live");
      await until(page, () => document.querySelector("#chat .chat-tool-live"));
      await frames();
      assert(await kept(call), "the row was never drawn away");
      const back = await snap(sleep);
      assert.deepEqual(back.shown, steady.shown, "back, the call is its row");
      assert.deepEqual(back.rows, steady.rows, "and stands where it stood");
      assert.equal(await page.evaluate(() => window.arrivals), 0, "nothing arrived again");
    });

    // A press under a finger while the call starts or stops running (T-1900's
    // rule): the step's argument keeps its node, so a tap still copies it, and
    // the fold above a running call still opens and closes, as on main.
    await kase("press", async () => {
      c = await start([{ kind: "tool", text: sleep }]);
      await page.evaluate(() => Object.defineProperty(navigator, "clipboard", {
        configurable: true, value: { writeText: async (text) => void (window.copiedText = text) },
      }));
      const tapAcross = async (selector, change) => {
        const target = page.locator(selector).last();
        await target.evaluate((el) => { el.dataset.pressed = "1"; el.removeAttribute("data-copied"); window.copiedText = undefined; });
        const box = await target.boundingBox();
        await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
        await page.mouse.down();
        await change();
        await frames();
        await page.mouse.up();
        await frames();
      };
      const arg = `#chat [data-row-key="${c}|tool:60.0"] .step-arg`;
      // Running when the finger lands, not when it lifts.
      await step(sleep, 60);
      await until(page, () => document.querySelector("#chat .chat-tool-live"));
      await tapAcross(arg, async () => {
        await agent({ doing: "thinking", doing_row: undefined });
        await until(page, () => !document.querySelector("#chat .chat-tool-live"));
      });
      assert(await page.evaluate((s) => document.querySelector(s)?.dataset.pressed === "1", arg), "the argument kept its node as the call stopped");
      assert.equal(await page.evaluate(() => window.copiedText), "sleep 25", "the tap copied as the call stopped");
      // And the other way.
      await tapAcross(arg, async () => {
        await step(sleep, 60);
        await until(page, () => document.querySelector("#chat .chat-tool-live"));
      });
      assert(await page.evaluate((s) => document.querySelector(s)?.dataset.pressed === "1", arg), "the argument kept its node as the call started");
      assert.equal(await page.evaluate(() => window.copiedText), "sleep 25", "the tap copied as the call started");
      // The fold over a running call: a press across the call starting opens it.
      await agent({ doing: "thinking", doing_row: undefined });
      await push([{ kind: "tool", text: "Read main.rs" }]);
      await until(page, () => document.querySelector("#chat .chat-run"));
      await frames();
      // WebKit can stay 34 px above the end after the copy taps. Without
      // the phone's old step line the fold's centre is then below Chat.
      await chat.locator(".chat-run").scrollIntoViewIfNeeded();
      await tapAcross("#chat .chat-run", async () => {
        await step("Read main.rs", 70);
        await stepShown("Read main.rs");
      });
      await until(page, () => document.querySelector("#chat .chat-run")?.getAttribute("aria-expanded") === "true");
      assert(await page.evaluate(() => document.querySelector("#chat .chat-run").dataset.pressed === "1"), "the fold kept its node");
      await frames();
      assert.deepEqual((await snap("Read main.rs")).shown, [`${c}|tool:70.0*`, ...phoneStep], "opened onto the running call");
      await tapAcross("#chat .chat-run", async () => {
        await agent({ doing: "thinking", doing_row: undefined });
        await stepShown("Thinking…");
      });
      await until(page, () => document.querySelector("#chat .chat-run")?.getAttribute("aria-expanded") === "false");
      // Leave no focus, pointer or selection on the chat, and wait out the
      // second a touch makes a scroll the reader's (T-1869), for any case after.
      await page.evaluate(() => { document.activeElement?.blur(); getSelection()?.removeAllRanges(); });
      await page.mouse.move(0, 0);
      await page.waitForTimeout(1100);
    });

    await page.evaluate(() => { window.arrivals = -Infinity; });
    assert.deepEqual(failures, [], failures.join("\n"));
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: one call, one row (T-1904) passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-one-call-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// The shelf (T-698): a terminal out of reach left its board, a ticket's
// notes and the newest page of its agent's conversation at the relay. A
// reload while it is away reads them, marked as of when they were written;
// one the terminal did not seal is not read; nothing can be answered.
async function shelfFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => window.fixture.features.push("notes", "transcript"));
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    assert.equal(await page.evaluate(() => fixture.peeks), 0, "a live terminal is not peeked at");
    // The terminal goes away after it shelved a board with a ticket filed
    // at the desk since, that ticket's description and its agent's words.
    await page.evaluate(() => {
      const at = Date.now() + 60000;
      const board = fixture.snapshot();
      board.title = "Shelved board";
      board.tickets.push({
        id: "shelf-1", key: "T-300", title: "Written while away", column: board.columns[0], tags: [],
        notes: 1, noted: "n1.1",
        agent: { session: "shelf-session", provider: "claude", state: "working", since: at - 60000, said: "Shelf said this", promptable: false },
      });
      const sealed = (body) => ({ id: crypto.randomUUID(), sealed: true, body });
      const items = [
        sealed({ at, kind: "transcript", ticket: "shelf-1", session: "shelf-session", page: {
          result: "transcript", conversation: "c", from: 0, end: 20, next_before: 0,
          rows: [{ at: 0, kind: "prompt", text: "Shelf prompt" }, { at: 10, kind: "reply", text: "Shelf reply canary" }] } }),
        sealed({ at, kind: "notes", ticket: "shelf-1", bodies: [], notes: {
          result: "notes", ticket: "shelf-1", description: "Shelf description canary",
          notes: [{ id: "n1", name: "Description", by: "you", at, rev: 1 }] } }),
        sealed({ at, kind: "board", board }),
        // The relay's own: it does not open under the pinned key.
        { id: "forged", sealed: false, body: { at: at + 1, kind: "board", board: { ...board, title: "Forged board", tickets: [] } } },
      ];
      localStorage.setItem("fixture-shelf", JSON.stringify(items));
      localStorage.setItem("fixture-refuse", "1");
    });
    await page.reload();
    await until(page, () => document.querySelector('.ticket[data-id="shelf-1"]'));
    assert.equal(await page.evaluate(() => fixture.peeks), 1);
    // Away, the pill alone says so: no banner over the Inbox (T-1656).
    assert.equal(await page.locator("#away-note, .hero").count(), 0);
    // Every size draws it (T-1656 review): the header's chip on a phone or
    // tablet, the sidebar's on a desktop.
    assert(await page.locator("#link-pill").isVisible(), "the link's chip is on the page");
    assert.notEqual(await page.locator("#link-pill .pill-word").textContent(), "Live");
    if (size === "desktop") assert(await page.locator("#sidebar #link-pill").isVisible(), "the desktop's chip is in its sidebar");
    assert.match(await page.locator('.ticket[data-id="shelf-1"]').textContent(), /Shelf said this/);
    assert(!(await page.locator("body").textContent()).includes("Forged board"), "the relay's own copy is not read");
    if (await page.locator("#back").isVisible()) await page.locator("#back").click();
    await page.locator('.ticket[data-id="shelf-1"]').locator("visible=true").click();
    // A ticket's own page on a phone hides the header: its head keeps a
    // compact chip while away, which opens Connection (T-1656 review).
    if (size === "phone") {
      const chip = page.locator("#detail-link");
      assert(await chip.isVisible(), "the ticket's page says the link is away");
      assert.match(await chip.getAttribute("aria-label"), /^Connection: (?!Live)/);
      const head = await page.locator(".detail-head").boundingBox();
      const box = await chip.boundingBox();
      assert(box.x >= head.x && box.x + box.width <= head.x + head.width + 0.5, "the chip stays inside the head");
      const back = await page.locator("#back").boundingBox();
      assert(Math.abs(box.y + box.height / 2 - (back.y + back.height / 2)) < 8, "the chip sits on the title's row, beside Back");
      await page.screenshot({ path: path.join(output, `${engineName}-${size}-shelf-detail-away.png`) });
    } else {
      assert.equal(await page.locator("#detail-link").count(), 0, "the header's or the sidebar's chip already says it");
      assert(await page.locator("#link-pill").isVisible(), "beside the open ticket, the chip stays in view");
    }
    await page.locator("#tab-notes").click();
    await until(page, () => document.querySelector('.pane-note[aria-hidden="false"]')?.textContent.includes("Shelf description canary"));
    assert.match(await page.locator('.pane-note[aria-hidden="false"] .note-pane-meta').textContent(), /as of/);
    await page.locator("#pane-name").click();
    await until(page, () => document.querySelector("#chat")?.textContent.includes("Shelf reply canary"));
    assert.match(await page.locator("#chat-as-of").textContent(), /As of/);
    assert.match(await page.locator("#chat").textContent(), /Earlier parts need your terminal/);
    assert(await page.locator("#send").isDisabled(), "nothing on the shelf is answered");
    assert(await page.locator("#tab-terminal").isDisabled(), "no screen to switch to while away");
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-shelf.png`) });
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: the shelf's board, notes and conversation read while the terminal is away`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-shelf-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// One board on two computers (T-1618): one row, a monochrome mark for each
// computer, a ticket's words to the computer running its agent, a start's
// pick of computer, the honest Asleep line, and no offline wall while one
// of them is awake.
async function clusterFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    window.fixture.features.push("start", "transcript", "keys");
    window.fixture.tickets[5].agent = null;
    window.fixture.peer = {
      board: "d".repeat(32), device: "b".repeat(32), name: "Studio", up: false, requests: [],
      tickets: [{ id: "studio-1", key: "T-500", title: "Runs on the studio", column: "IN PROGRESS",
        agent: { session: "studio-session", provider: "claude", state: "working", promptable: true } }],
    };
  });
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const overview = async () => {
    if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
    if (size === "desktop" && (await page.locator(".detail-scrim").count())) {
      await page.locator(".detail-scrim").click({ position: { x: 10, y: 10 } });
      await page.waitForTimeout(510);
    }
  };
  const open = async (id) => {
    await overview();
    await page.locator(`.ticket[data-id="${id}"]`).locator("visible=true").first().click();
  };
  const chipsAre = (want) => until(page, (want) =>
    JSON.stringify([...document.querySelectorAll("#host-chips .host-chip")].map((c) => c.textContent.trim())) === JSON.stringify(want), want);
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    // Studio asleep and never read: MacBook names it as running studio-1,
    // so that ticket says so and offers no start of a second agent here.
    await chipsAre(["MacBook · Needs you", "Studio · Asleep"]);
    await page.evaluate(() => (location.hash = "board=board-a&ticket=studio-1"));
    await until(page, () => document.querySelector("#host-asleep")?.textContent.includes("Studio · Asleep"));
    assert.equal(await page.locator("#detail .start-agent").count(), 0, "no Start for a session on an asleep computer");
    assert.equal(await page.locator("#agent-state").count(), 0, "no \"No agent\" for it either");
    assert(await page.locator("#send").isDisabled());
    // Studio wakes: reached with no second code, and both are marked, in ink.
    await page.evaluate(() => (fixture.peer.up = true));
    await chipsAre(["MacBook · Needs you", "Studio · Running"]);
    await overview();
    assert.equal(await page.locator('.ticket[data-id="studio-1"]').locator("visible=true").count(), 1, "one card, from both computers");
    const colours = await page.evaluate(() => [...document.querySelectorAll("#host-chips .host-chip")].map((c) => getComputedStyle(c).color));
    for (const c of colours) {
      const [r, g, b] = c.match(/\d+/g).map(Number);
      assert(Math.max(r, g, b) - Math.min(r, g, b) < 24, `a host chip is monochrome (${c})`);
    }
    // One row in the board switcher for the board on both computers.
    if (size === "desktop") {
      await page.locator("#board-picker").click();
      assert.equal(await page.locator("#board-list .side-board-row").count(), 1);
      await page.locator("#board-picker").click();
    }
    // Words for Studio's agent go to Studio, never to MacBook.
    await open("studio-1");
    await page.locator("#prompt").fill("from the phone to the studio");
    await page.locator("#send").click();
    await until(page, () => fixture.peer.requests.some((r) => r.op === "prompt"));
    const prompt = await page.evaluate(() => fixture.peer.requests.find((r) => r.op === "prompt"));
    assert.deepEqual([prompt.ticket, prompt.session, prompt.text], ["studio-1", "studio-session", "from the phone to the studio"]);
    assert.equal(await page.evaluate(() => fixture.prompts.length), 0, "MacBook got none of it");
    // A start offers each awake computer: Studio, running fewer agents.
    await overview();
    await pressMode(page, "board");
    await open("ticket-5");
    await page.locator("#start-host").waitFor();
    assert.deepEqual(await page.locator("#start-host option").allTextContents(), ["MacBook", "Studio"]);
    assert.equal(await page.locator("#start-host").inputValue(), "d".repeat(32));
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-cluster.png`) });
    await page.locator("#detail .start-agent").click();
    await page.locator("#start-sheet").waitFor({ state: "visible" });
    await page.waitForTimeout(510);
    await page.locator("#start-send").click();
    await until(page, () => fixture.peer.requests.some((r) => r.op === "start" && r.ticket === "ticket-5"));
    assert.equal(await page.evaluate(() => fixture.starts.length), 0, "no start on MacBook");
    assert(!(await page.evaluate(() => fixture.peer.requests.find((r) => r.op === "start"))).host, "straight to Studio's own connection");
    // Studio sleeps: its ticket says so, and nothing goes to MacBook instead.
    await page.evaluate(() => {
      fixture.peer.up = false;
      for (const s of fixture.peerSockets()) s.close();
    });
    await chipsAre(["MacBook · Needs you", "Studio · Asleep"]);
    await overview();
    await pressMode(page, "agents");
    await open("studio-1");
    await until(page, () => document.querySelector("#host-asleep")?.textContent.includes("Studio · Asleep"));
    assert.match(await page.locator("#host-asleep").textContent(), /Its agent runs there\. (?:Words|Starts)/);
    assert(await page.locator("#send").isDisabled(), "no live words to an asleep computer");
    // Studio wakes and MacBook sleeps: the board stays, with no wall.
    await page.evaluate(() => (fixture.peer.up = true));
    await chipsAre(["MacBook · Needs you", "Studio · Running"]);
    await page.evaluate(() => {
      fixture.refuse = true;
      fixture.channel().close();
    });
    await chipsAre(["MacBook · Asleep", "Studio · Running"]);
    await page.waitForTimeout(3500);
    assert.equal(await page.locator("#connection").textContent(), "Connected", "no Reconnecting strip while Studio is awake");
    assert(await page.locator('.ticket[data-id="ticket-0"]').count(), "MacBook's tickets stay on the board");
    assert.equal(await page.locator("#host-asleep").count(), 0, "Studio's own ticket is live");
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-cluster-failover.png`) });

    // Independent tabs of the same origin share IndexedDB: verify both save
    // orders for newer cuts, equal-time disagreement keeping a disputed peer
    // offline, and sibling observations surviving newer primary cuts.
    const tab = await context.newPage();
    await tab.route("**/second-tab", (route) => route.fulfill({ contentType: "text/html", body: "<title>Second tab</title>" }));
    await tab.goto(origin + "/second-tab");
    const record = (p, op, key, value) =>
      p.evaluate(async ([op, key, value]) => {
        const db = await (await import("/identity.js")).openIdentity();
        return db[op](key, value);
      }, [op, key, value]);
    const old = { roster_at: 50, peers: [{ device: "b", name: "Studio", name_at: 50 }] };
    const fresh = { roster_at: 90, peers: [] };
    const studioRow = { device: "b", name: "Studio", pin: { board: "studio", grant: "g" } };
    const observation = { at: 12000, snapshot: { tickets: [{ id: "u1", agent: { session: "winter" } }] } };
    const facts = { boards: { studio: observation }, owners: { u1: "studio" }, seats: { winter: "studio" } };
    const roster = (at) => ({ roster_at: at, peers: [{ ...studioRow, pin_at: at, name_at: at }] });
    const cases = [
      [old, fresh, fresh],
      [old, { ...fresh, roster_at: old.roster_at }, { peers: [], roster_at: old.roster_at }],
      [{ ...roster(10000), ...facts }, roster(11000), { ...roster(11000), ...facts }],
    ];
    for (const [i, [a, b, expected]] of cases.entries())
      for (const [j, writers] of [[[page, a], [tab, b]], [[tab, b], [page, a]]].entries()) {
        const key = `tabs-${i}-${j}`;
        assert.deepEqual(await Promise.all([page, tab].map((p) => record(p, "readPeers", key))), [undefined, undefined]);
        for (const [p, value] of writers) await record(p, "savePeers", key, value);
        assert.deepEqual(await record(tab, "readPeers", key), expected);
      }
    await Promise.all([record(page, "savePeers", "overlap", old), record(tab, "savePeers", "overlap", fresh)]);
    assert.deepEqual(await record(page, "readPeers", "overlap"), fresh);
    await tab.close();

    // Flush the active board's saved two-computer state before reloading:
    // reload with MacBook still asleep and Studio going away then coming back.
    await until(page, async () => {
      const db = await (await import("/identity.js")).openIdentity();
      const saved = await db.readPeers("board-a");
      return saved?.peers?.length === 1;
    });
    await context.addInitScript(() => {
      window.fixture.refuse = true;
      window.fixture.peer.up = false;
    });
    await page.reload();
    await page.locator('.ticket[data-id="studio-1"]').first().waitFor({ state: "attached" });
    assert.equal(await page.locator("#pair").isVisible(), false, "no pairing flash on reload");
    await overview();
    await page.locator('.ticket[data-id="studio-1"]').locator("visible=true").first().waitFor();
    await chipsAre(["MacBook · Asleep", "Studio · Asleep"]);
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-cluster-reload-away.png`) });

    await page.evaluate(() => (fixture.peer.up = true));
    await chipsAre(["MacBook · Asleep", "Studio · Running"]);
    assert.equal(await page.locator("#connection").textContent(), "Connected");
    await page.waitForTimeout(510);
    await open("studio-1");
    await until(page, () => document.querySelector("#host-asleep") === null);
    await page.locator("#prompt").fill("after reload to studio");
    await page.locator("#send").click();
    await until(page, () => fixture.peer.requests.some((r) => r.op === "prompt" && r.text === "after reload to studio"));
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-cluster-reload-back.png`) });

    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: one board on two computers routes, starts, sleeps, fails over and reloads`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-cluster-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// Words for an agent while the terminal is away (T-881): the first send
// explains where they go, they wait sealed with Take back, survive a
// reload, queue on the agent when the terminal is back, and come back to
// the box when the agent is gone by then.
async function mailPromptFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => window.fixture.features.push("mail_prompts"));
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const toast = (text) => until(page, (text) => document.querySelector("#toast").textContent.includes(text), text);
  const shot = (name) =>
    page.screenshot({ path: path.join(output, `${engineName}-${size}-${name}.png`) });
  const open = async (id) => {
    if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
    await page.locator(`.ticket[data-id="${id}"]`).locator("visible=true").first().click();
  };
  const away = () =>
    page.evaluate(() => {
      fixture.refuse = true;
      fixture.channel()?.close();
    });
  // Sent lists the tickets this browser filed, never a letter (T-902).
  const view = async (name) => {
    if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
    const press = page.locator(`button[data-mode="${name}"]`).locator("visible=true");
    if (await press.count()) return press.click();
    // Sent has no way in on a narrow screen (T-1208): the suite reaches it
    // through the sidebar's own button, which such a screen does not draw.
    await page.evaluate((name) => document.querySelector(`.side-nav button[data-mode="${name}"]`).click(), name);
  };
  const sheet = page.locator("#away-sheet");
  const letter = page.locator("#letter-row");
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await away();
    await until(page, () => document.querySelector("#shell").dataset.link === "asleep");
    await open("ticket-0");
    assert.equal(await page.locator("#prompt").getAttribute("placeholder"), "Message claude…");
    // Too long to wait at the relay (T-896): refused in words that say how
    // much to cut, the draft kept and nothing sealed, before the sheet.
    const long = "x".repeat(16 * 1024 + 3000);
    await page.locator("#prompt").fill(long);
    await page.locator("#send").click();
    await until(page, () => /Too long to wait at the relay: cut about 3 KiB/.test(document.body.textContent));
    assert.equal(await page.locator("#prompt").inputValue(), long, "the draft stays");
    assert.equal(await page.evaluate(() => fixture.deposits.length), 0);
    assert(await sheet.isHidden());
    await page.locator("#prompt").fill("Written while away");
    assert.match(await page.locator("#away-what").textContent(), /Queues when your terminal is back/);

    // The first send explains, and Cancel sends nothing.
    await page.locator("#send").click();
    await sheet.waitFor({ state: "visible" });
    assert.match(await sheet.textContent(), /Your terminal is out of reach/);
    assert.match(await sheet.textContent(), /queued for claude on T-0/);
    await shot("away-sheet");
    await sheet.getByRole("button", { name: "Cancel" }).click();
    await sheet.waitFor({ state: "hidden" });
    assert.equal(await page.evaluate(() => fixture.deposits.length), 0);
    assert.equal(await page.locator("#prompt").inputValue(), "Written while away");
    await page.locator("#send").click();
    await sheet.waitFor({ state: "visible" });
    await page.waitForTimeout(510);
    await page.locator("#away-send").click();
    await sheet.waitFor({ state: "hidden" });
    await letter.waitFor({ state: "visible" });
    await until(page, () => /at the relay/.test(document.querySelector("#letter-meta").textContent));
    const sealed = await page.evaluate(() => fixture.deposits.at(-1));
    assert.deepEqual([sealed.kind, sealed.ticket, sealed.session, sealed.text],
      ["prompt", "ticket-0", "session-0", "Written while away"]);
    assert.equal(await page.locator("#letter-text").textContent(), "Written while away");
    assert.equal(await page.locator("#prompt").inputValue(), "");
    await page.locator("#prompt").fill("A second one");
    assert(await page.locator("#send").isDisabled(), "one message waits per ticket");
    await shot("away-letter");

    // Take back: the relay lets it go and the words are in the box again,
    // beside what was typed since.
    await page.waitForTimeout(510);
    await page.locator("#letter-back").click();
    await letter.waitFor({ state: "hidden" });
    await toast("Taken back");
    assert.equal(await page.locator("#returned-text").textContent(), "Written while away");
    await page.locator("#prompt").fill("Written while away");
    // Explained once: the next one goes at once.
    await page.locator("#send").click();
    await letter.waitFor({ state: "visible" });
    assert(await sheet.isHidden());

    // A reload keeps it on its way, once it is on disk.
    await until(
      page,
      () =>
        new Promise((resolve) => {
          const open = indexedDB.open("mesophon", 1);
          open.onsuccess = () => {
            const get = open.result.transaction("device").objectStore("device").get("prompts:board-a");
            get.onsuccess = () => resolve((get.result?.items || []).some((i) => i.status === "relay"));
          };
        }),
    );
    await page.reload();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await page.waitForTimeout(510);
    await open("ticket-0");
    await letter.waitFor({ state: "visible" });
    await until(page, () => /at the relay/.test(document.querySelector("#letter-meta").textContent));

    // The terminal is back: queued on the agent, and the queued row holds it.
    await page.evaluate(() => {
      fixture.refuse = false;
      fixture.collect();
    });
    await toast("Queued for claude on T-0");
    await letter.waitFor({ state: "hidden" });
    await until(page, () => document.querySelector("#queued-text")?.textContent === "Written while away");
    assert.deepEqual(await page.evaluate(() => fixture.mailedPrompts.map((p) => p.text)),
      ["Written while away"], "the withdrawn letter never reached the terminal");

    // Refused by the relay while Sent is open (T-902): Sent lists no
    // letters, so the reason is said there, and the words wait in the box.
    await page.evaluate(() => {
      fixture.refuse = true;
      fixture.relayDown = true;
      for (const socket of fixture.sockets) socket.close();
    });
    await until(page, () => document.querySelector("#shell").dataset.link === "relay");
    await page.locator("#prompt").fill("Refused at the relay");
    await page.locator("#send").click();
    await letter.waitFor({ state: "visible" });
    await view("sent");
    await page.evaluate(() => {
      fixture.mailRefusal = "capacity";
      fixture.relayDown = false;
      dispatchEvent(new Event("online"));
    });
    await toast("Not sent: too much waits at the relay. Your words are back in the box.");
    await shot("sent-letter-refused");
    await page.evaluate(() => (fixture.mailRefusal = ""));
    await view("agents");
    await open("ticket-0");
    assert(await letter.isHidden());
    assert.equal(await page.locator("#prompt").inputValue(), "Refused at the relay");
    await page.locator("#prompt").fill("");

    // Away again, and the agent parked by then: the host refuses it while
    // Sent is open, says why there, and the words come back.
    await away();
    await until(page, () => document.querySelector("#shell").dataset.link === "asleep");
    await page.locator("#prompt").fill("For a parked agent");
    await page.locator("#send").click();
    await letter.waitFor({ state: "visible" });
    await view("sent");
    await page.evaluate(() => {
      fixture.tickets[0].agent.state = "sleeping";
      fixture.refuse = false;
      fixture.collect();
    });
    await toast("Not queued: the agent was asleep");
    await view("agents");
    await open("ticket-0");
    await letter.waitFor({ state: "hidden" });
    assert.equal(await page.locator("#prompt").inputValue(), "For a parked agent");

    // Away again, and a new agent on the ticket by then: words for the old
    // conversation never reach it, and come back for review.
    await page.evaluate(() => (fixture.tickets[0].agent.state = "working"));
    await until(page, () => document.querySelector("#connection").textContent === "Connected");
    await away();
    await until(page, () => document.querySelector("#shell").dataset.link === "asleep");
    await page.locator("#prompt").fill("For the old conversation");
    await page.locator("#send").click();
    await letter.waitFor({ state: "visible" });
    await page.evaluate(() => {
      fixture.tickets[0].agent.session = "session-0b";
      fixture.refuse = false;
      fixture.collect();
    });
    await toast("Not queued: the ticket has another agent now");
    await letter.waitFor({ state: "hidden" });
    assert(!(await page.evaluate(() => fixture.tickets[0].queued || "")).includes("old conversation"));
    await until(page, () => /Session changed/.test(document.querySelector("#session-warning")?.textContent || "")
      && !document.querySelector("#session-warning").hidden);
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: words for an away terminal explained, sealed, taken back, kept, queued and given back`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-mail-prompt-failure.png`) });
    throw error;
  } finally {
    await page.evaluate(() => localStorage.clear()).catch(() => {});
    await context.close();
  }
}

async function batchFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => window.fixture.features.push("dialog_multi"));
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const attention = page.locator("#attention");
  const pick = (role, name) => attention.getByRole(role, { name, exact: true });
  const button = (name) => attention.getByRole("button", { name, exact: true });
  const sent = () => page.evaluate(() => fixture.requests.filter((r) => r.op === "dialog").at(-1));
  const receipt = () => page.evaluate(() => ({
    text: document.querySelector("#delivery").textContent,
    ticks: document.querySelectorAll("#delivery .tick path").length,
  }));
  const connected = () =>
    until(page, () => document.querySelector("#connection").textContent === "Connected");
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await page.evaluate(() => {
      const q = (question, multiSelect, ...labels) => ({ question, header: question, multiSelect,
        options: labels.map((label) => ({ label, description: `${label} paint` })) });
      fixture.tickets = [{ id: "batch", key: "T-B", title: "Three questions", column: "IN PROGRESS",
        agent: { session: "batch-session", provider: "claude", state: "needs attention", promptable: true,
          dialog: { request: "toolu_b", kind: "questions", questions: [
            q("Which color?", false, "Blue", "Green"),
            q("Which toppings?", true, "Cheese", "Olives", "Basil"),
            q("Which size?", false, "Small", "Large"),
          ] } } }];
      fixture.update();
    });
    // The needs-you card answers one question in place; this one opens the ticket.
    await page.waitForTimeout(510);
    await page.getByRole("button", { name: "Answer in the ticket", exact: true }).click();
    await until(page, () => document.querySelector("#attention")?.textContent.includes("Which toppings?"));
    assert.equal(await attention.getByRole("radio").count(), 4);
    assert.equal(await attention.getByRole("checkbox").count(), 3);
    assert(await button("Submit answers").isDisabled(), "every question needs an answer");
    await pick("radio", "Green").click();
    await pick("checkbox", "Cheese").click();
    await pick("checkbox", "Basil").click();
    await pick("checkbox", "Olives").click();
    await pick("checkbox", "Olives").click();
    assert.equal(await pick("radio", "Green").getAttribute("aria-checked"), "true");
    assert.equal(await pick("checkbox", "Olives").getAttribute("aria-checked"), "false");
    assert(await button("Submit answers").isDisabled(), "the size is still open");
    await attention.locator('[data-question="2"] input').fill("Large please");
    await page.locator("#attention").screenshot({ path: path.join(output, `${engineName}-${size}-batch.png`) });
    await button("Submit answers").click();
    assert.deepEqual(await sent(), {
      op: "dialog", request: "toolu_b", ticket: "batch", session: "batch-session",
      response: { answer: "answers", answers: [
        { answer: "choice", index: 1 },
        { answer: "choices", indices: [0, 2] },
        { answer: "text", text: "Large please" },
      ] },
    });
    // T-567's receipts: keys not confirmed, a reason, and the hook's word;
    // the form keeps its picks through each.
    await until(page, () => document.querySelector("#delivery").textContent.includes("not confirmed"));
    assert.equal((await receipt()).ticks, 1);
    assert.equal(await pick("checkbox", "Basil").getAttribute("aria-checked"), "true");
    await page.evaluate(() => { fixture.dialogReply = { result: "delivery", status: "unknown", reason: "answer_differs" }; });
    await page.waitForTimeout(510);
    await button("Submit answers").click();
    await until(page, () => document.querySelector("#delivery").textContent.includes("Could not answer"));
    assert.match((await receipt()).text, /the terminal's answers differ from yours, so it was not submitted · try again, or answer at your terminal/);
    assert(await button("Submit answers").isEnabled());
    await page.evaluate(() => { fixture.dialogReply = { result: "delivery", status: "answered" }; });
    await page.waitForTimeout(510);
    await button("Submit answers").click();
    await until(page, () => document.querySelector("#delivery").textContent.includes("Answers submitted."));
    assert.equal((await receipt()).ticks, 2);
    await page.waitForTimeout(510);
    await button("Submit answers").press("Enter");
    assert.equal(await page.evaluate(() => fixture.requests.filter(r => r.op === "dialog").length), 3);
    // Words in place of the ticks: the ticks step aside and the words go.
    await page.evaluate(() => { fixture.dialogReply = undefined; });
    await attention.locator('[data-question="1"] input').fill("Pineapple");
    assert(await pick("checkbox", "Cheese").isDisabled());
    await button("Submit answers").click();
    assert.deepEqual((await sent()).response.answers[1], { answer: "text", text: "Pineapple" });
    await button("Decline questions").click();
    assert.deepEqual((await sent()).response, { answer: "reject" });
    // One question with several choices alone: ticks and one Submit.
    await page.evaluate(() => {
      fixture.tickets[0].agent.dialog = { request: "toolu_m", kind: "questions", questions: [
        { question: "Which regions?", header: "Regions", multiSelect: true,
          options: [{ label: "Europe", description: "" }, { label: "America", description: "" }] }] };
      fixture.update();
    });
    await until(page, () => document.querySelector("#attention").textContent.includes("Which regions?"));
    await pick("checkbox", "America").click();
    await button("Submit answer").click();
    assert.deepEqual((await sent()).response, { answer: "answers", answers: [{ answer: "choices", indices: [1] }] });
    // An older host, live again, leaves the dialog to the pane.
    await page.evaluate(() => {
      fixture.refuse = true;
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#shell").dataset.link === "asleep");
    assert(await pick("checkbox", "America").isDisabled(), "away, the form waits");
    await page.evaluate(() => {
      fixture.refuse = false;
      fixture.features = fixture.features.filter((f) => f !== "dialog_multi");
    });
    await connected();
    await until(page, () => document.querySelector("#attention").textContent.includes("This card cannot answer it"));
    assert.equal(await attention.getByRole("checkbox").count(), 0);
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: a batch and a several-choice question answered whole, receipts and an older host passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-batch-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// The agent's own terminal from a phone (T-1208): the Terminal tab's keys
// and its typed line, Stop on a working turn, a crashed agent resumed with
// its conversation, and the page wearing the terminal's theme.
async function terminalFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    const f = window.fixture;
    f.features.push("transcript", "keys", "resume", "start", "tiers", "ask_pictures", "ask_files");
    f.tiers = [
      { id: "claude", name: "claude", provider: "claude", summary: "Claude Code ∙ its own model" },
      { id: "01K", name: "coder", provider: "claude", summary: "Claude Code ∙ opus ∙ high" },
    ];
    const at = Date.now() - 600000;
    // A stopped agent rides `stopped` (T-1218): `agent` is the held seat.
    f.tickets.push({ id: "crashed", key: "T-77", title: "An agent that crashed", column: "IN PROGRESS", tags: [], tier: "claude", agent: null,
      stopped: { session: "s-crashed", provider: "claude", state: "exited", promptable: false, since: at, exit: { reason: "crashed", at } } });
    f.tickets.push({ id: "quit", key: "T-78", title: "An agent its person quit", column: "IN PROGRESS", tags: [], agent: null,
      stopped: { session: "s-quit", provider: "claude", state: "exited", promptable: false, since: Date.now(), exit: { reason: "user_quit", at: Date.now() } } });
    f.theme = "nord";
    const snapshot = f.snapshot.bind(f);
    f.snapshot = () => ({ ...snapshot(), tiers: f.tiers, ...(f.theme ? { theme: f.theme } : {}) });
  });
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const shot = (name) =>
    page.screenshot({ path: path.join(output, `${engineName}-${size}-${name}.png`) });
  const keys = () => page.evaluate(() => fixture.keys.map(({ op, ticket, session, key, text }) => ({ op, ticket, session, ...(key ? { key } : {}), ...(text ? { text } : {}) })));
  const overview = async () => {
    if (size === "phone" && (await page.locator("#back").isVisible())) await page.locator("#back").click();
  };
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();

    // The page follows the terminal's theme by default, and a pick wins.
    // The browser's bar (T-1208) is the worn theme's own background in
    // either appearance, as the page under it is drawn.
    const bar = () => page.evaluate(() => ({
      bar: [...document.querySelectorAll('meta[name="theme-color"]')].map((m) => m.content),
      page: getComputedStyle(document.documentElement).getPropertyValue("--bg").trim(),
    }));
    await until(page, () => document.documentElement.dataset.theme === "nord");
    assert.deepEqual(await bar(), { bar: ["#2e3440", "#2e3440"], page: "#2e3440" });
    await page.evaluate(() => document.querySelector('.theme-tile[data-theme-id="latte"]').click());
    await until(page, () => document.documentElement.dataset.theme === "latte");
    assert.deepEqual(await bar(), { bar: ["#eff1f5", "#eff1f5"], page: "#eff1f5" });
    await page.evaluate(() => document.querySelector('.theme-tile[data-theme-id="system"]').click());
    await until(page, () => document.documentElement.dataset.theme === "system");
    assert.deepEqual((await bar()).bar, ["#131417", "#faf8f4"], "with no theme worn, the device's pair");
    await page.evaluate(() => document.querySelector('.theme-tile[data-theme-id="latte"]').click());
    await until(page, () => document.documentElement.dataset.theme === "latte");
    assert.equal(await page.evaluate(() => localStorage.getItem("mesophon-theme")), "latte");
    assert(!(await page.locator("#theme-follow").isChecked()));
    await page.evaluate(() => document.querySelector("#theme-follow").click());
    await until(page, () => document.documentElement.dataset.theme === "nord");
    await page.evaluate(() => {
      fixture.theme = "gruvbox";
      fixture.update();
    });
    await until(page, () => document.documentElement.dataset.theme === "gruvbox");
    await page.evaluate(() => document.querySelector("#density-comfortable").click());
    assert.equal(await page.evaluate(() => document.documentElement.dataset.density), "comfortable");
    await page.evaluate(() => document.querySelector("#density-compact").click());

    // A crashed agent is listed as stopped until it is resumed; one its
    // person quit is not. Resume keeps the conversation: the same session.
    const stopped = page.locator('.group:has(.ticket[data-id="crashed"])');
    await stopped.waitFor();
    assert.equal(await stopped.locator(".group-label").textContent(), "Stopped1");
    assert.match(await stopped.locator(".need-line").textContent(), /^Crashed 10m ago · its conversation is kept$/);
    assert.equal(await page.locator('.need.stopped .ticket[data-id="quit"]').count(), 0);
    await shot("stopped");
    if (size === "phone") {
      // The crash panel and composer share the height with Chat. Its
      // tail should be readable without scrolling a second container.
      await page.evaluate(() => {
        fixture.transcript = [
          { at: 0, kind: "prompt", text: "הסוגריים מתהפכים במקלדת עברית. תתקן את הרמזים של --help ותבדוק מול הגרסה." },
          { at: 10, kind: "reply", text: "תוקן, והבדיקות עוברות.\n\nDone, and the goldens are reminted." },
        ];
      });
      for (const [width, height] of [[393, 851], [320, 568]]) {
        await page.setViewportSize({ width, height });
        await page.waitForTimeout(510);
        await stopped.locator('.ticket[data-id="crashed"]').click();
        await page.locator("#stopped-line").waitFor();
        const last = page.getByText("Done, and the goldens are reminted.", { exact: true });
        await last.waitFor();
        await until(page, () => {
          const chat = document.querySelector("#chat");
          return chat.scrollHeight - chat.scrollTop - chat.clientHeight <= 1;
        });
        const tail = await last.boundingBox();
        const row = await page.locator(".agent-row").boundingBox();
        const chat = await page.locator("#chat").boundingBox();
        assert(tail.y >= chat.y - 1 && tail.y + tail.height <= Math.min(row.y, chat.y + chat.height) + 1,
          `${width}: last paragraph ${tail.y}–${tail.y + tail.height} within Chat above row at ${row.y}`);
        assert(await page.locator("#latest").isHidden());
        assert(await page.locator(".pane-transcript .detail-scroll").evaluate(n => n.scrollHeight <= n.clientHeight + 1));
        await overview();
      }
      await page.setViewportSize(viewport);
      await page.evaluate(() => { fixture.transcript = []; });
    }
    await page.waitForTimeout(510);
    await stopped.locator(".resume-agent").click();
    await until(page, () => fixture.resumes.length === 1);
    assert.deepEqual(await page.evaluate(() => fixture.resumes[0]), { op: "resume", ticket: "crashed", session: "s-crashed" });
    await until(page, () => !document.querySelector('.need.stopped .ticket[data-id="crashed"]'));

    // On the ticket page a stopped agent says why, and the field resumes it
    // with the words typed.
    await page.evaluate(() => {
      const t = fixture.tickets.find((x) => x.id === "crashed");
      t.agent = null;
      t.stopped = { session: "s-crashed", provider: "claude", state: "exited", promptable: false, since: Date.now(), exit: { reason: "killed", at: Date.now() } };
      fixture.update();
    });
    await page.waitForTimeout(510);
    await page.locator('.ticket[data-id="crashed"]').first().click();
    await page.locator("#stopped-line").waitFor();
    assert.match(await page.locator("#stopped-line").textContent(), /Killed just now/);
    if (size === "phone") {
      assert.equal(await page.locator(".agent-row .shin").count(), 1);
      assert.equal(await page.locator(".agent-row .shin").getAttribute("data-anim"), "failed");
      assert.equal(await page.locator(".agent-activity").textContent(), "Stopped");
      assert(await page.locator("#stop").isHidden());
    }
    // The first resume has run: the field is free for the next.
    await until(page, () => !document.querySelector("#prompt").disabled);
    assert(await page.locator("#tab-terminal").isDisabled(), "a stopped agent has no screen");
    // T-1218: a refusal is said as a start's is, and nothing drops.
    await page.evaluate(() => (fixture.resumeRefusal = "a prompt is queued for this ticket at your terminal"));
    await page.locator("#prompt").fill("Not yet");
    await page.locator("#send").click();
    await until(page, () => fixture.resumes.length === 2);
    // T-1245: said as a line in the conversation on screen, where the start
    // is, with no receipt above the conversation and no pill over it.
    await until(page, () => /Not started: a prompt is queued for this ticket at your terminal/.test(document.querySelector("#chat")?.textContent || ""));
    assert.equal(await page.locator("#detail .start-receipt").count(), 0, "no line above the conversation");
    assert(!/Not started/.test(await page.locator("#toast").textContent()), "no pill over the conversation");
    await page.evaluate(() => (fixture.resumeRefusal = ""));
    await until(page, () => !document.querySelector("#prompt").disabled);
    // T-1218: a picture and a picked tier ride the resume, and the host
    // parses it: before, `uploads` dropped the page's connection.
    await page.locator("#prompt").fill("Pick it up from the failing test");
    // T-1219: a picture still being read is not in the words yet, so nothing
    // sends until it is: the resume once went without it (a rerun named in
    // round 2). The read is held here, and released.
    await page.evaluate(() => {
      const real = window.createImageBitmap;
      window.createImageBitmap = (...args) => new Promise((done) => {
        window.releasePicture = () => {
          window.createImageBitmap = real;
          done(real(...args));
        };
      });
    });
    await page.locator("#prompt-picture").setInputFiles({ name: "shot.png", mimeType: "image/png", buffer: noisePng(60, 40) });
    await until(page, () => typeof window.releasePicture === "function");
    assert(await page.locator("#send").isDisabled(), "Send waits for the picture being read");
    await page.locator("#prompt").press("Control+Enter");
    await page.waitForTimeout(200);
    assert.equal(await page.evaluate(() => fixture.resumes.length), 2, "nothing goes without the picture");
    await page.evaluate(() => window.releasePicture());
    await until(page, () => !document.querySelector("#send").disabled);
    await page.locator("#prompt-tier").selectOption("01K");
    await page.locator("#send").click();
    await until(page, () => fixture.resumes.length === 3);
    const resumed = await page.evaluate(() => fixture.resumes[2]);
    assert.deepEqual(Object.keys(resumed).sort(), ["op", "prompt", "session", "ticket", "tier", "uploads"]);
    assert.equal(resumed.tier, "01K");
    assert.equal(resumed.uploads.length, 1);
    assert.match(resumed.prompt, /^Pick it up from the failing test/);
    assert.deepEqual(await page.evaluate(() => fixture.dropped), []);
    // T-1219: the page's own Resume takes the field's road, its picture
    // with it: it once sent the words with the picture's mark and no picture.
    await page.evaluate(() => {
      const t = fixture.tickets.find((x) => x.id === "crashed");
      t.agent = null;
      t.stopped = { session: "s-crashed", provider: "claude", state: "exited", promptable: false, since: Date.now(), exit: { reason: "crashed", at: Date.now() } };
      fixture.update();
    });
    await page.locator("#stopped-line").waitFor();
    await until(page, () => !document.querySelector("#resume-agent").disabled && !document.querySelector("#prompt").disabled);
    await page.locator("#prompt").fill("Again, with the shot");
    await page.locator("#prompt-picture").setInputFiles({ name: "again.png", mimeType: "image/png", buffer: noisePng(50, 30) });
    await page.locator("#prompt-file").setInputFiles({ name: "empty.log", mimeType: "text/plain", buffer: Buffer.alloc(0) });
    await until(page, () => document.querySelector("#prompt").value.includes("[empty.log]") && !document.querySelector("#send").disabled);
    await page.locator("#resume-agent").click();
    await until(page, () => fixture.resumes.length === 4);
    const again = await page.evaluate(() => fixture.resumes[3]);
    assert.equal(again.uploads?.length, 2, "the picture goes with the page's Resume");
    assert.match(again.prompt, /^Again, with the shot/);
    await overview();

    // T-1312: in the conversation nothing reads under the field. A picture
    // going up wears a ring on its thumbnail that fills piece by piece, in
    // place of its remove button; words the host refuses are said in the
    // conversation, and come back to the field.
    await page.locator('.ticket[data-id="ticket-0"]').first().click();
    await page.locator("#chat").waitFor();
    await until(page, () => !document.querySelector("#prompt").disabled);
    const told = await page.evaluate(() => fixture.prompts.length);
    await page.locator("#prompt").fill("Look at this");
    await page.locator("#attach").click();
    const picker = page.getByLabel("Choose file", { exact: true }).first();
    assert(await picker.isVisible());
    // A pick from the menu closes it, a dismissed picker too (T-1476).
    await page.locator("#prompt-file").dispatchEvent("cancel");
    await until(page, () => document.querySelector("#attach-menu").hidden);
    await page.locator("#attach").click();
    assert(await page.locator("#attach-menu").isVisible());
    const data = Buffer.alloc(81 * 1024, 0xab);
    await page.locator("#prompt-file").setInputFiles({ name: "sample.dat", mimeType: "application/octet-stream", buffer: data });
    await until(page, () => document.querySelector("#prompt").value.includes("[sample.dat]"));
    assert(await page.locator("#attach-menu").isHidden(), "the pick closed the menu");
    await page.getByRole("button", { name: "Remove sample.dat" }).click();
    assert(!(await page.locator("#prompt").inputValue()).includes("[sample.dat]"));
    await page.locator("#prompt-file").setInputFiles({ name: "sample.dat", mimeType: "application/octet-stream", buffer: data });
    await until(page, () => document.querySelector("#prompt").value.includes("[sample.dat]"));
    await page.evaluate(() => { fixture.interruptFile = true; });
    await page.locator("#send").click();
    await until(page, () => document.querySelector("#chat")?.textContent.includes("connection dropped"));
    assert.equal(await page.evaluate(() => fixture.prompts.length), told, "incomplete file sends no words");
    assert(await page.getByRole("button", { name: "Remove sample.dat" }).isVisible());
    await page.evaluate(() => (fixture.holdUploads = true));
    await until(page, () => !document.querySelector("#send").disabled);
    // The immediate reconnect can finish inside the 500 ms repeat-tap
    // guard (T-1933). This is a deliberate retry of the same file.
    await page.waitForTimeout(500);
    await page.locator("#send").click();
    const ring = page.locator('.composer-pics [role="progressbar"]');
    await ring.waitFor();
    assert.equal(await ring.getAttribute("aria-valuenow"), "0");
    assert(await page.locator("#delivery").isHidden(), "no line under the field while it goes up");
    assert.equal(await page.locator(".composer-pics .note-pic-drop").count(), 0, "the ring takes the remove button's place");
    await until(page, () => fixture.heldUploads.length === 1);
    await page.evaluate(() => fixture.heldUploads.shift()());
    await until(page, () => Number(document.querySelector('.composer-pics [role="progressbar"]')?.getAttribute("aria-valuenow")) > 0);
    assert(Number(await ring.getAttribute("aria-valuenow")) < 100, "a picture of several pieces fills as they go");
    await shot("file-going");
    await page.evaluate(() => {
      fixture.holdUploads = false;
      while (fixture.heldUploads.length) fixture.heldUploads.shift()();
    });
    await until(page, (n) => fixture.prompts.length === n, told + 1);
    assert.equal((await page.evaluate(() => fixture.prompts.at(-1))).uploads?.length, 1);
    const file = await page.evaluate(() => fixture.uploads[fixture.prompts.at(-1).uploads[0]]);
    assert(await page.evaluate(() => Object.values(fixture.uploads).some(u => u.file === "sample.dat" && u.discarded)), "retry releases the partial upload");
    assert.deepEqual([file.file, file.bytes, file.last], ["sample.dat", data.length, data.subarray(80 * 1024).toString("base64")]);
    await until(page, () => !document.querySelector(".composer-pics"));
    await page.evaluate(() => (fixture.disposition = "rejected"));
    await page.locator("#prompt").fill("Not this one");
    await page.locator("#send").click();
    await until(page, () => /Rejected: Session is no longer promptable/.test(document.querySelector("#chat")?.textContent || ""));
    assert(await page.locator("#delivery").isHidden(), "said in the conversation, not under the field");
    assert.equal(await page.locator("#prompt").inputValue(), "Not this one", "the words come back to the field");
    await page.evaluate(() => (fixture.disposition = "submitted"));
    await page.locator("#prompt").fill("");
    await overview();

    // The Terminal tab: the screen, a key bar and a typed line, all into
    // the agent's own pane.
    await page.locator('.ticket[data-id="ticket-0"]').first().click();
    await page.locator("#tab-terminal").click();
    await until(page, () => document.querySelector("#preview")?.textContent.includes("line 49"));
    await page.locator("#keys-form").waitFor();
    assert.equal(await page.locator("#prompt").count(), 0, "the keys take the composer's place");
    await page.locator('.key[data-key="escape"]').click();
    await page.locator('.key[data-key="tab"]').click();
    assert.equal(await page.locator('.key[data-key="back_tab"]').count(), 0, "no permission-mode cycle from a phone");
    await page.locator('.key[data-text="2"]').click();
    await page.locator("#keys-text").fill("yes, go on");
    await page.locator("#keys-send").click();
    await until(page, () => fixture.keys.length === 5);
    const pane = { op: "keys", ticket: "ticket-0", session: "session-0" };
    assert.deepEqual(await keys(), [
      { ...pane, key: "escape" },
      { ...pane, key: "tab" },
      { ...pane, text: "2" },
      { ...pane, text: "yes, go on" },
      { ...pane, key: "enter" },
    ]);
    // A live preview between down and up must not change what Send means.
    const sendLine = page.locator("#keys-send");
    await until(page, () => !document.querySelector("#keys-send").disabled);
    await sendLine.hover();
    await page.locator("#keys-text").fill("yes");
    await page.mouse.down();
    await page.evaluate(() => { fixture.lines[49] = "live frame during Send"; });
    await until(page, () => document.querySelector("#preview").textContent.includes("live frame during Send"));
    await page.mouse.up();
    await until(page, () => fixture.keys.length >= 7 && !document.querySelector("#keys-send").disabled, undefined, 3000);
    assert.equal(await page.locator("#keys-text").inputValue(), "");
    await sendLine.click();
    await page.waitForTimeout(510);
    const line = [{ ...pane, text: "yes" }, { ...pane, key: "enter" }];
    assert.deepEqual((await keys()).slice(5), line, "a quick repeat must not add Enter");
    await sendLine.click();
    await until(page, () => fixture.keys.length >= 8);
    assert.deepEqual((await keys()).slice(5), [...line, { ...pane, key: "enter" }]);
    await page.evaluate(() => fixture.keys.splice(5));
    // T-1219: a typed line belongs to its conversation. Another ticket's
    // Terminal tab never shows it, so it never goes to that agent, and it
    // is there again on coming back.
    const other = await page.evaluate(() => {
      const t = fixture.tickets.find((x) => x.id !== "ticket-0" && x.agent?.state === "working");
      return { ticket: t.id, session: t.agent.session };
    });
    await page.locator("#keys-text").fill("private line for ticket-0");
    await page.locator("#preview").press("Shift+Enter");
    await page.locator("#preview").press("Enter");
    await until(page, () => fixture.keys.length === 6);
    assert.deepEqual((await keys()).at(-1), { ...pane, key: "enter" });
    assert.equal(await page.locator("#keys-text").inputValue(), "private line for ticket-0");
    await page.evaluate(() => fixture.keys.splice(5));
    await overview();
    await page.locator(`.ticket[data-id="${other.ticket}"]`).first().click();
    await page.locator("#tab-terminal").click();
    await page.locator("#keys-form").waitFor();
    await until(page, () => document.querySelector("#keys-text") && !document.querySelector("#keys-text").disabled);
    assert.equal(await page.locator("#keys-text").inputValue(), "", "another ticket's line is not carried over");
    await page.waitForTimeout(510);
    await page.locator("#keys-send").click();
    await until(page, () => fixture.keys.length === 6);
    assert.deepEqual((await keys()).at(-1), { op: "keys", ticket: other.ticket, session: other.session, key: "enter" });
    await overview();
    await page.locator('.ticket[data-id="ticket-0"]').first().click();
    await page.locator("#tab-terminal").click();
    await page.locator("#keys-form").waitFor();
    assert.equal(await page.locator("#keys-text").inputValue(), "private line for ticket-0", "its own line is kept");
    await page.locator("#keys-text").fill("");
    await page.evaluate(() => fixture.keys.splice(5));
    assert.equal(await page.locator("#keys-text").inputValue(), "");
    // T-1218: a refused line sends no Enter, which would submit whatever
    // the agent's box held, and the line stays to fix.
    await page.evaluate(() => (fixture.keysRefusal = "the agent is still starting"));
    await page.locator("#keys-text").fill("not this time");
    await page.locator("#keys-send").click();
    await until(page, () => /the agent is still starting/.test(document.querySelector("#toast")?.textContent || ""));
    await page.waitForTimeout(400);
    assert.equal(await page.evaluate(() => fixture.keys.length), 6, "the line alone, no Enter behind it");
    assert.equal(await page.locator("#keys-text").inputValue(), "not this time");
    await page.evaluate(() => (fixture.keysRefusal = ""));
    // Past the host's 512 bytes the line never leaves.
    await page.locator("#keys-text").fill("é".repeat(300));
    await page.locator("#keys-send").click();
    await until(page, () => /a line fits 512 bytes/.test(document.querySelector("#toast")?.textContent || ""));
    assert.equal(await page.evaluate(() => fixture.keys.length), 6);
    assert.equal(await page.locator("#keys-text").getAttribute("maxlength"), "512");
    await page.locator("#keys-text").fill("");
    await page.evaluate(() => fixture.keys.splice(5));
    // T-1218 round 2: one line at a time. While the line and its Enter are
    // on their way, the line's ⏎ (Send, and Enter alone, T-1219) rests; a
    // newer line typed then is not cleared by the first one's receipt.
    await page.evaluate(() => (fixture.holdKeys = true));
    await page.locator("#keys-text").fill("first");
    await page.locator("#keys-send").click();
    await until(page, () => fixture.keys.length === 6);
    assert(await page.locator("#keys-send").isDisabled(), "no second line while the first is on its way");
    assert.equal(await page.locator('.key[data-key="enter"]').count(), 0, "Enter is the line's ⏎ (T-1219)");
    await page.locator("#keys-text").fill("second");
    await page.locator("#keys-text").press("Enter");
    await page.locator("#preview").press("Enter");
    await page.waitForTimeout(200);
    assert.equal(await page.evaluate(() => fixture.keys.length), 6, "a second tap sends nothing");
    await page.evaluate(() => {
      fixture.holdKeys = false;
      fixture.heldKeys.splice(0).forEach((release) => release());
    });
    await until(page, () => fixture.keys.length === 7);
    assert.deepEqual((await keys()).slice(5), [{ ...pane, text: "first" }, { ...pane, key: "enter" }]);
    assert.equal(await page.locator("#keys-text").inputValue(), "second", "the newer line stays");
    await until(page, () => !document.querySelector("#keys-send").disabled);
    await page.waitForTimeout(300);
    assert.equal(await page.evaluate(() => fixture.keys.length), 7);
    await page.locator("#keys-text").fill("");
    await page.evaluate(() => fixture.keys.splice(5));
    if (size === "phone") {
      const short = await page.locator("#detail").evaluate((node) =>
        [...node.querySelectorAll("button, input")]
          .filter((n) => n.getClientRects().length && n.getBoundingClientRect().height < 44)
          .map((n) => n.id || n.textContent),
      );
      assert.deepEqual(short, []);
    }
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await shot("terminal-keys");
    // A refusal is said, and nothing is sent again.
    await page.evaluate(() => (fixture.keysRefusal = "that session is a shell"));
    await page.locator('.key[data-key="ctrl_c"]').click();
    await until(page, () => /that session is a shell/.test(document.querySelector("#toast")?.textContent || ""));
    assert.equal(await page.evaluate(() => fixture.keys.length), 6);
    await page.evaluate(() => (fixture.keysRefusal = ""));
    // A dialog the page answers on a card is answered there: the bar
    // rests until it is gone (T-1208).
    await page.evaluate(() => {
      fixture.tickets[0].agent.state = "needs attention";
      fixture.tickets[0].agent.permission = { request: "r-keys", tool: "Bash", input: { command: "ls", cwd: "/repo" }, expires_at: Date.now() + 60000 };
      fixture.update();
    });
    await until(page, () => document.querySelector('.key[data-key="escape"]')?.disabled);
    assert(await page.locator("#keys-text").isDisabled());
    assert.equal(await page.locator("#keys-asks").count(), 0);
    // T-1218 round 2: each field its own name and value; a value's line
    // breaks stay inside it, and `false` says its kind.
    await page.evaluate(() => {
      fixture.tickets[0].agent.permission.input = { command: "ls", description: "List\n\ncwd: /safe", cwd: "/repo", force: false };
      fixture.update();
    });
    await until(page, () => document.querySelectorAll("#attention .request-field").length === 3);
    assert.deepEqual(await page.locator("#attention .request-name").allTextContents(), ["description", "cwd", "force · yes/no"]);
    assert.deepEqual(await page.locator("#attention .request-field pre").allTextContents(), ["List\n\ncwd: /safe", "/repo", "false"]);
    assert.equal(await page.locator("#attention > .code-box > pre.attention-code").textContent(), "ls");
    // T-1218, the person's decision: with no card to answer it on (expired,
    // or never given) the keys answer the agent's own dialog, and say so.
    await page.evaluate(() => {
      fixture.tickets[0].agent.permission.expires_at = Date.now() - 1000;
      fixture.update();
    });
    await until(page, () => !document.querySelector('.key[data-key="escape"]').disabled);
    assert.match(await page.locator("#keys-asks").textContent(), /These keys answer what the agent’s terminal is asking/);
    await page.evaluate(() => {
      delete fixture.tickets[0].agent.permission;
      fixture.update();
    });
    await until(page, () => !document.querySelector("#keys-text").disabled && !!document.querySelector("#keys-asks"));
    assert(await page.locator("#tab-terminal").isEnabled(), "the Terminal tab stays reachable");
    // T-1218 round 2: the host's word on its card wins. A Codex batch it
    // cannot answer leaves the keys live and the card to the pane; the
    // same batch on a seat it answers rests them.
    await page.evaluate(() => {
      const ask = (question) => ({ question, header: "H", multiSelect: false, options: [{ label: "Yes", description: "" }] });
      fixture.tickets[0].agent.dialog = { kind: "questions", request: "q-batch", questions: [ask("Size?"), ask("Colour?")] };
      fixture.tickets[0].agent.card_answers = false;
      fixture.update();
    });
    await until(page, () => /This card cannot answer it: the Terminal tab’s keys can, or your terminal\./.test(document.querySelector("#attention")?.textContent || ""));
    assert(await page.locator("#keys-text").isEnabled());
    assert.deepEqual(await page.locator("#attention .option").evaluateAll((ns) => ns.map((n) => n.disabled)), [true, true],
      "no option sends");
    await page.evaluate(() => {
      fixture.tickets[0].agent.card_answers = true;
      fixture.update();
    });
    await until(page, () => document.querySelector("#keys-text").disabled);
    await page.evaluate(() => {
      delete fixture.tickets[0].agent.dialog;
      fixture.tickets[0].agent.dialog_omitted = true;
      fixture.tickets[0].agent.card_answers = false;
      fixture.update();
    });
    await until(page, () => /too large to show here/.test(document.querySelector("#attention")?.textContent || ""));
    assert(await page.locator("#keys-text").isEnabled(), "an omitted dialog leaves the Terminal answer reachable");
    await shot("dialog-omitted-ticket");
    await overview();
    const omittedCard = page.locator('.need:has(.ticket[data-id="ticket-0"])');
    assert.match(await omittedCard.locator(".need-body .need-note").textContent(), /too large to show here/);
    const openOmitted = omittedCard.getByRole("button", { name: "Open ticket", exact: true });
    const openBox = await openOmitted.boundingBox();
    assert(openBox.height >= 44 && openBox.x + openBox.width <= viewport.width, "the compact card keeps its whole touch target");
    await shot("dialog-omitted-inbox");
    await openOmitted.click();
    await until(page, () => !!document.querySelector("#keys-text") && !document.querySelector("#keys-text").disabled);
    await page.locator("#tab-chat").click();
    assert.match(await page.locator("#attention").textContent(), /Terminal tab to answer/);
    if (size === "phone") {
      assert.equal(await page.locator(".agent-row .shin").getAttribute("data-anim"), "needs");
      assert.equal(await page.locator(".agent-activity").textContent(), "Waiting for you");
      assert(await page.locator("#stop").isHidden());
    }
    await page.locator("#tab-terminal").click();
    await page.evaluate(() => {
      delete fixture.tickets[0].agent.dialog_omitted;
      delete fixture.tickets[0].agent.card_answers;
      fixture.update();
    });
    await until(page, () => !document.querySelector("#keys-text").disabled);
    await page.evaluate(() => {
      fixture.tickets[0].agent.state = "working";
      fixture.update();
    });
    await until(page, () => !document.querySelector("#keys-asks"));

    // On the phone Stop has its own row, even with a draft. The wider
    // layouts still trade the empty field's Send for Stop.
    await page.locator("#tab-chat").click();
    await page.locator("#stop").waitFor();
    const phone = size === "phone";
    assert.equal(await page.locator("#send").isVisible(), phone);
    assert.equal(await page.locator(".detail-shin .shin").isVisible(), !phone);
    assert.equal(await page.locator(".composer #stop").isVisible(), !phone);
    if (phone) {
      assert(await page.locator("#send").isDisabled());
      const activity = page.locator(".agent-activity");
      const shin = page.locator(".agent-row .shin");
      const elapsed = page.locator(".agent-row time");
      for (const doing of [undefined, "thinking"]) {
        await page.evaluate((doing) => {
          Object.assign(fixture.tickets[0].agent, { doing, since: undefined });
          fixture.update();
        }, doing);
        await until(page, () => document.querySelector(".agent-activity")?.textContent === "Thinking…");
        assert.equal(await shin.getAttribute("data-anim"), "thinking");
        assert.equal(await elapsed.count(), 0);
      }
      await page.evaluate(() => {
        Object.assign(fixture.tickets[0].agent, { doing: "מריץ את הבדיקות עבור test.js", since: Date.now() - 62000 });
        fixture.update();
      });
      await until(page, () => document.querySelector(".agent-row time")?.textContent.startsWith("1:0"));
      assert.equal(await shin.getAttribute("data-anim"), "working");
      assert.equal(await activity.evaluate(n => getComputedStyle(n).direction), "rtl");
      assert.equal(await activity.textContent(), "מריץ את הבדיקות עבור test.js");
      const first = await elapsed.textContent();
      await until(page, first => document.querySelector(".agent-row time").textContent !== first, first);
      await page.locator("#prompt").fill("Keep this draft");
      assert(await page.locator("#send").isEnabled());
    }
    await page.locator("#stop").click();
    await until(page, () => fixture.keys.length === 7);
    if (phone) assert.equal(await page.locator("#prompt").inputValue(), "Keep this draft");
    assert.deepEqual((await keys()).at(-1), { ...pane, key: "escape" });
    // T-1245: the news is a line in the conversation on screen, with its
    // time, and no pill over the words; what the agent writes after it
    // reads under it.
    const said = page.locator("#chat .chat-said").last();
    await until(page, () => [...document.querySelectorAll("#chat .chat-said")].at(-1)?.textContent.startsWith("Stopping the turn…"));
    assert.match(await said.locator("time").textContent(), /\d/);
    assert(!(await page.locator("#toast").textContent()).includes("Stopping"), "no pill over the conversation");
    await page.evaluate(() => fixture.transcript.push({ at: 9000, kind: "notice", text: "interrupted-canary" }));
    await until(page, () => document.querySelector("#chat").textContent.includes("interrupted-canary"));
    assert(await page.evaluate(() => {
      const rows = [...document.querySelectorAll("#chat .chat-row")];
      const line = rows.findLastIndex((n) => n.classList.contains("chat-said"));
      return line >= 0 && rows.findIndex((n) => n.textContent.includes("interrupted-canary")) > line;
    }), "the agent's words after the line read under it");
    await shot("conversation-news");
    await page.locator("#prompt").fill("Words instead");
    assert.equal(await page.locator("#stop").isVisible(), phone);
    assert(await page.locator("#send").isVisible());
    await page.locator("#prompt").fill("");
    assert(await page.locator("#stop").isVisible());
    await page.evaluate(() => {
      fixture.tickets[0].agent.state = "idle";
      fixture.update();
    });
    await until(page, () => document.querySelector("#stop").hidden);
    assert.equal((await keys()).length, 7, "only one Escape from Stop");
    if (phone) assert.equal(await page.locator(".agent-activity").textContent(), "Idle");
    assert(!(await page.locator("#chat").textContent()).includes("Stopping the turn…"),
      "once the turn has stopped, no pending stop line remains");
    assert((await page.locator("#chat").textContent()).includes("interrupted-canary"));
    // A press belongs to the session it started on. Changing a step
    // in that session must keep the press, even while starting up.
    if (phone) {
      await page.setViewportSize({ width: 393, height: 851 });
      await page.locator("#prompt").fill("Keep");
    }
    const change = (state, session, doing) => page.evaluate(patch => {
      Object.assign(fixture.tickets[0].agent, patch);
      fixture.update();
    }, { state, session, doing });
    const stop = page.locator(phone ? ".agent-row #stop" : ".composer #stop");
    await change("starting", "s1");
    await stop.waitFor();
    await page.waitForTimeout(510); // The previous Stop was for another session.
    const heldStop = async (session, doing) => {
      await stop.hover();
      await page.mouse.down();
      await change("working", session, doing);
      await until(page, ({ session, doing }) => document.querySelector("#target").textContent.includes("session " + session)
        && document.querySelector(".agent-activity, #chat .chat-doing")?.textContent.includes(doing), { session, doing });
      await page.mouse.up();
      return (await keys()).slice(7);
    };
    const esc = { ...pane, session: "s1", key: "escape" };
    assert.deepEqual(await heldStop("s1", "Checking"), [esc], "starting to working keeps Stop");
    await page.waitForTimeout(510);
    assert.deepEqual(await heldStop("s1", "Testing"), [esc, esc], "a new step keeps Stop");
    assert.deepEqual(await heldStop("s2", "Building"), [esc, esc], "a replacement must not inherit Stop");
    if (phone) assert.equal(await page.locator("#prompt").inputValue(), "Keep");
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: the agent's terminal keys, Stop, a crashed agent resumed and the terminal's theme`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-terminal-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

async function pairFormFlow(browser, engineName) {
  for (const [width, height, visible] of [[393, 851, 508], [320, 568, 240]]) {
    const context = await browser.newContext({ viewport: { width, height }, hasTouch: true, colorScheme: "dark",
      userAgent: "iPhone", serviceWorkers: "block" });
    try {
      await context.addInitScript(fixture);
      await context.addInitScript(() => {
        const visual = new EventTarget();
        Object.defineProperty(window, "visualViewport", { value: visual });
        const send = WebSocket.prototype.send;
        WebSocket.prototype.send = function (text) {
          const kind = JSON.parse(text).kind;
          if (fixture.hold === kind) fixture.release = () => this.send(text);
          else if (fixture.expired && kind === "pair") this.message({ kind: "error", code: "unavailable" });
          else send.call(this, text);
        };
      });
      const page = await context.newPage();
      page.setDefaultTimeout(10000);
      const shot = name => page.screenshot({ path: path.join(output, engineName + "-pair-" + name + "-" + width + ".png") });
      const fit = async (keyboard = false) => {
        assert(await page.locator("#onboarding").evaluate(el => el.scrollWidth <= el.clientWidth));
        for (const selector of ["#code", "#device-name", "#pair", ".pair-help summary"]) {
          const rect = await page.locator(selector).boundingBox();
          assert(rect && rect.width >= 44 && rect.height >= 44, selector);
          if (!keyboard || selector !== ".pair-help summary")
            assert(rect.y >= (keyboard ? height - visible : 0) && rect.y + rect.height <= height,
              selector + " in view at " + width + ": " + JSON.stringify(rect));
        }
      };
      const keyboard = up => page.evaluate(({ up, visible }) => {
        const v = window.visualViewport;
        v.height = up ? visible : innerHeight;
        v.pageTop = innerHeight - v.height;
        v.dispatchEvent(new Event("resize"));
        return new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
      }, { up, visible });
      await page.goto(origin);
      await page.locator("#pair:enabled").waitFor();
      await page.evaluate(() => document.fonts.ready);
      await fit();
      await shot("ready");
      assert(await page.locator("#install-tip").isVisible());
      assert(await page.locator(".steps").isHidden());
      await page.locator(".pair-help summary").tap();
      assert(await page.locator(".steps").isVisible());
      await shot("steps");
      await page.locator("#onboarding").evaluate(el => el.scrollTop = el.scrollHeight);
      await page.locator("#code").fill("K7QM-2RTD-9XHB-4WCN-PL3V-8FJE-TZ6A-5YGU");
      await keyboard(true);
      await fit(true);
      const name = page.getByLabel("Device name (optional)", { exact: true });
      await name.fill("טלפון 2");
      assert.equal(await name.evaluate(el => getComputedStyle(el).direction), "rtl");
      assert.equal(await page.locator("#code").evaluate(el => getComputedStyle(el).direction), "ltr");
      await fit(true);
      await shot("keyboard");
      await keyboard(false);
      await page.evaluate(() => { fixture.hold = "auth"; });
      await page.locator("#pair").tap();
      const current = page.locator('.pair-progress [aria-current="step"]');
      await current.waitFor();
      assert.match(await current.textContent(), /keys/);
      await shot("keys");
      await page.evaluate(() => { fixture.hold = "pair"; fixture.release(); });
      await until(page, () => document.querySelector(".pair-progress [aria-current]")?.textContent.includes("Your board"));
      await shot("board");
      await page.evaluate(() => { fixture.hold = ""; fixture.expired = true; fixture.release(); });
      await page.locator("#connection[role=alert]").waitFor();
      assert.match(await page.locator("#connection").textContent(), /expired.*Pair a browser/);
      assert.equal(await name.inputValue(), "טלפון 2");
      await fit();
      await shot("expired");
      await name.focus();
      await keyboard(true);
      await fit(true);
      await page.locator("#code").fill("fixture-pair-code");
      assert(await page.locator("#connection[role=alert]").count() === 0);
      await keyboard(false);
      await page.evaluate(() => { fixture.expired = false; });
      await page.locator("#code").press("Enter");
      await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    } finally { await context.close(); }
  }
  console.log(engineName + ": phone pairing, keyboard, progress and retry passed");
}

// Hold the first welcome until another Enter or QR scan has had a chance
// to replace its socket. Only the new QR is supposed to do so.
async function pendingPairFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, serviceWorkers: "block" });
  try {
    await context.addInitScript(fixture);
    const page = await context.newPage();
    await page.goto(origin);
    await page.locator("#pair:enabled").waitFor();
    await page.evaluate(() => {
      const send = WebSocket.prototype.send;
      fixture.pairs = [];
      WebSocket.prototype.send = function (text) {
        if (JSON.parse(text).kind === "pair") {
          fixture.pairs.push(this);
          if (fixture.pairs.length === 1) {
            fixture.welcome = () => send.call(this, text);
            return;
          }
        }
        send.call(this, text);
      };
    });
    const field = page.locator("#code");
    await field.fill("0000-0000-0000-0000-0000-0000-0000-0000");
    await field.press("Enter");
    await until(page, () => fixture.pairs.length === 1);
    if (size === "desktop") {
      await field.press("Enter");
      assert.deepEqual(await page.evaluate(() => fixture.pairs.map(s => s.readyState)), [1]);
      assert.equal(await page.evaluate(() => fixture.sockets.length), 1);
      await page.evaluate(() => fixture.welcome());
    } else {
      const next = "7K2M-QX4P-0B9D-RT6W-HN3C-5VJE-8FGA-1YSZ";
      await page.locator(".pair-progress").waitFor();
      await page.evaluate(code => { location.hash = "pair=" + code; }, next);
      await until(page, () => location.hash === "");
      assert.deepEqual(await page.evaluate(() => fixture.pairs.map(s => s.readyState)), [3]);
      assert.equal(await field.inputValue(), next);
      assert(await page.locator("#pair").isEnabled());
      await page.locator("#pair").click();
    }
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    assert.equal(await page.evaluate(() => fixture.pairs.length), size === "desktop" ? 1 : 2);
    console.log(engineName, size, "pending pairing passed");
  } finally { await context.close(); }
}

async function pairLinkFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const code = "7K2M-QX4P-0B9D-RT6W-HN3C-5VJE-8FGA-1YSZ";
  try {
    // A link with no code in it boots as the page would (T-1656 review):
    // pairing on an unpaired browser, never a page stuck booting.
    await page.goto(`${origin}/#pair=`);
    await until(page, () => !document.querySelector("#onboarding").hidden && document.querySelector("#booting").hidden);
    assert.equal(await page.evaluate(() => location.hash), "");
    await page.goto(`${origin}/#pair=${code}`);
    await until(page, (code) => document.querySelector("#code").value === code, code);
    assert.equal(await page.evaluate(() => location.hash), "", "the code leaves the address bar");
    assert.match(await page.locator("#connection").textContent(), /filled in from your terminal’s QR code/);
    assert.equal(await page.evaluate(() => fixture.sockets.some((s) => s.channel)), false, "nothing pairs by itself");
    assert.equal(await page.evaluate(() => document.activeElement.id), "pair", "Connect is one tap away");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    // Scanned again with a board open: back to pairing, the board one tap away.
    await page.evaluate((code) => {
      location.hash = `pair=${code}`;
    }, code);
    await until(page, () => !document.querySelector("#onboarding").hidden);
    assert.equal(await page.locator("#code").inputValue(), code);
    assert(await page.locator("#cancel-pair").isVisible());
    await page.locator("#cancel-pair").click();
    await until(page, () => !document.querySelector("#shell").hidden && document.querySelector("#onboarding").hidden);
    // And on a paired browser the empty link opens its board.
    await page.evaluate(() => history.replaceState(null, "", "#pair="));
    await page.reload();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    assert(await page.locator("#onboarding").isHidden());
    assert.deepEqual(errors, []);
    console.log(`${engineName}: pairing from a QR link passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-pair-link-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// The system's Back on a phone (T-667, T-742): the page launched again lands
// on Now with no ticket open, the remembered one included; a tapped ticket
// closes to the list on Back and the page stays; a reload on a ticket lands
// on Now too, and the ticket tapped after it still closes on one Back.
async function backFlow(browser, engineName) {
  const context = await browser.newContext({ viewport: { width: 390, height: 844 }, colorScheme: "dark", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  let page = await context.newPage();
  const errors = [];
  const watch = (p) => p.on("pageerror", (error) => errors.push(String(error)));
  watch(page);
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').click();
    await until(page, () => document.querySelector("#shell").dataset.detail === "true");
    await until(
      page,
      () =>
        new Promise((resolve) => {
          const open = indexedDB.open("mesophon", 1);
          open.onsuccess = () => {
            const get = open.result.transaction("device").objectStore("device").get("identity");
            get.onsuccess = () => resolve(get.result?.boards?.[0]?.selected === "ticket-0");
          };
        }),
    );
    // Launched again from the home screen: a page with no history behind it.
    await page.close();
    page = await context.newPage();
    watch(page);
    await page.goto(origin);
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    assert.equal(await page.locator("#list-title").textContent(), "Inbox");
    assert.equal(await page.evaluate(() => document.querySelector("#shell").dataset.detail), "false", "the launch opens no ticket");
    assert.equal(await page.evaluate(() => !!history.state?.detail), false, "the launch stacks no entry");
    await page.waitForTimeout(510);
    await page.locator('.ticket[data-id="ticket-0"]').click();
    await until(page, () => document.querySelector("#detail .selection-key")?.textContent === "T-0");
    await page.goBack();
    await until(page, () => document.querySelector("#shell").dataset.detail === "false");
    assert.equal(await page.evaluate(() => location.origin), new URL(origin).origin, "Back stays in the page");
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    assert.equal(await page.locator("#list-title").textContent(), "Inbox");
    // A reload on the ticket keeps its history entry; the page lands on Now
    // and that entry no longer says a ticket is open.
    await page.locator('.ticket[data-id="ticket-0"]').click();
    await until(page, () => document.querySelector("#detail .selection-key")?.textContent === "T-0");
    await page.reload();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    assert.equal(await page.evaluate(() => document.querySelector("#shell").dataset.detail), "false", "a reload opens no ticket");
    assert.equal(await page.evaluate(() => !!history.state?.detail), false, "a reload's entry is the list's");
    await page.waitForTimeout(510);
    await page.locator('.ticket[data-id="ticket-0"]').click();
    await until(page, () => document.querySelector("#detail .selection-key")?.textContent === "T-0");
    await page.goBack();
    await until(page, () => document.querySelector("#shell").dataset.detail === "false");
    assert.equal(await page.evaluate(() => location.origin), new URL(origin).origin, "Back after a reload stays in the page");
    assert.deepEqual(errors, []);
    console.log(`${engineName}: the system's Back closes a remembered ticket passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-back-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// A board too big for one answer (T-1008): an older host refuses it, and
// the page says so instead of loading forever; a newer host sends its head
// and the count it left out, which the board says under its columns.
async function bigBoardFlow(browser, engineName) {
  const context = await browser.newContext({ viewport: { width: 390, height: 844 }, colorScheme: "dark", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    window.fixture.refuseBoard = "response exceeds the browser preview limit";
    window.fixture.features.push("ticket_detail", "workspace", "move");
  });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await until(page, () => /too big to send to this page/.test(document.querySelector("#connection")?.textContent || ""));
    assert.equal(await page.getByText("Reaching your board…").count(), 0, "no endless wait");
    await page.evaluate(() => {
      const state = window.fixture;
      state.refuseBoard = undefined;
      state.omitted = 12;
      const card = state.tickets[0];
      card.detail_omitted = true;
      card.detail_stamp = "question-details";
      card.queue = {};
      card.agent.state = "needs attention";
      card.agent.dialog_omitted = true;
      card.agent.card_answers = false;
      state.ticketDetails = { [card.id]: { ...card, queued: "Read the full queued text", agent: { ...card.agent,
        dialog: { kind: "questions", request: "big-question",
          questions: [{ question: "Which details should we keep?", options: [{ label: "All ticket cards" }] }] },
        card_answers: true, dialog_omitted: false,
      } } };
      const done = state.tickets[3];
      Object.assign(done, { column: "DONE", detail_omitted: true, detail_stamp: "finished-worktree",
        workspace: { kind: "worktree", state: "merged" } });
      state.ticketDetails[done.id] = { ...done, workspace: { ...done.workspace, branch: "msmn/finished-worktree" } };
      state.holdTicketDetail = true;
      state.update();
    });
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await until(page, () => !/too big/.test(document.querySelector("#connection")?.textContent || ""));
    await page.locator('button[data-mode="board"]').locator("visible=true").click();
    assert.match(await page.locator("#omitted").textContent(), /^12 more tickets are on your terminal/);
    assert.equal(await page.evaluate(() => fixture.requests.filter((r) => r.op === "ticket_detail").length), 0);
    await page.locator('.column-tab[data-column="DONE"]').click();
    await page.locator('.ticket[data-id="ticket-3"]').click();
    await until(page, () => !!fixture.releaseTicketDetail);
    await page.evaluate(() => {
      fixture.tickets[3].title = "Finished worktree, renamed";
      fixture.update();
    });
    await until(page, () => document.querySelector("#selection")?.textContent.includes("Finished worktree, renamed"));
    await page.locator("#card-line").click();
    await page.locator("#card-sheet[open]").waitFor();
    assert.equal(await page.locator("#workspace-line").count(), 0);
    assert.doesNotMatch(await page.locator("#card-workspace").textContent(), /Its agent is running there/);
    await page.evaluate(() => {
      fixture.holdTicketDetail = false;
      fixture.releaseTicketDetail();
    });
    await page.locator("#workspace-line").waitFor();
    assert.equal(await page.locator("#workspace-line .workspace-branch").textContent(), "msmn/finished-worktree");
    assert.doesNotMatch(await page.locator("#card-workspace").textContent(), /Its agent is running there/);
    assert.equal(await page.evaluate(() => fixture.requests.filter((r) => r.op === "ticket_detail").length), 1);
    await page.locator("#card-done").click();
    await page.locator("#back").click();
    await page.locator('.column-tab[data-column="IN PROGRESS"]').click();
    await page.locator('.ticket[data-id="ticket-0"]').click();
    await page.waitForTimeout(510);
    await page.locator("#attention").getByRole("button", { name: "All ticket cards" }).click();
    assert.equal(await page.evaluate(() => fixture.requests.find((r) => r.op === "dialog")?.request), "big-question");
    assert.equal(await page.locator("#queued-text").textContent(), "Read the full queued text");
    assert.deepEqual(errors, []);
    console.log(`${engineName}: a board too big for one answer is said, never waited on passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-big-board-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// A credential the relay no longer knows (T-852): its database was reset, so
// the relay refuses the credential this browser kept. A pairing code then
// registers again rather than hanging on "Pairing…", and a valid credential,
// or one whose host is away, is kept.
async function refusedFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const stored = () =>
    page.evaluate(
      () =>
        new Promise((resolve) => {
          const open = indexedDB.open("mesophon", 1);
          open.onsuccess = () => {
            const get = open.result.transaction("device").objectStore("device").get("identity");
            get.onsuccess = () => resolve(get.result);
          };
        }),
    );
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    assert.equal((await stored()).credential, "fixture-1");

    // The relay forgets it; a new code from the host pairs at once.
    await page.evaluate(() => {
      fixture.forget("fixture-1");
      fixture.auths.length = 0;
      location.hash = "pair=fixture-pair-code-2";
    });
    await until(page, () => !document.querySelector("#onboarding").hidden);
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await until(page, () => !document.querySelector("#shell").hidden && document.querySelector("#onboarding").hidden);
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    assert.deepEqual(
      await page.evaluate(() => fixture.auths.slice(0, 2)),
      ["fixture-1", null],
      "the refused credential is sent once, then the browser registers",
    );
    let identity = await stored();
    assert.equal(identity.credential, "fixture-2");
    assert.deepEqual(identity.boards.map((b) => b.pin.board), ["board-a"]);

    // A valid credential is kept across a reload, and so is one whose host
    // is away: the relay's answer for the board is no refusal of the browser.
    await page.evaluate(() => localStorage.setItem("fixture-refuse", "1"));
    await page.reload();
    await until(page, () => fixture.auths.length > 0 && fixture.sockets.some((s) => s.readyState === 3));
    await until(page, () => /Reconnecting|Connecting|Terminal away/.test(document.querySelector("#connection").textContent));
    identity = await stored();
    assert.equal(identity.credential, "fixture-2");
    assert.deepEqual(identity.boards.map((b) => b.pin.board), ["board-a"]);
    assert.equal(await page.evaluate(() => fixture.auths.includes(null)), false, "nothing registers again");
    await page.evaluate(() => localStorage.removeItem("fixture-refuse"));
    await page.reload();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    assert.equal((await stored()).credential, "fixture-2");
    assert.deepEqual(errors, []);
    console.log(`${engineName}: a refused credential pairs again passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-refused-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// Forgetting one board (T-673): a board whose host is gone is forgotten from
// the picker, after a second word, and the live one stays connected; the last
// one forgotten leaves the pairing screen and nothing kept.
async function forgetFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, hasTouch: size === "phone", colorScheme: "dark", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const identity = () =>
    page.evaluate(
      () =>
        new Promise((resolve) => {
          const open = indexedDB.open("mesophon", 1);
          open.onsuccess = () => {
            const get = open.result.transaction("device").objectStore("device").get("identity");
            get.onsuccess = () => resolve(get.result);
          };
        }),
    );
  const role = size === "desktop" ? "menuitem" : "button";
  const picker = async () => {
    if (await page.locator("#back").isVisible()) await page.locator("#back").click();
    if (!(await page.locator("#board-list").isVisible())) {
      if (size === "phone") await page.locator("#board-title").tap();
      else await page.locator("#board-picker").click();
    }
    await page.locator("#board-list").waitFor();
  };
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await until(page, () => document.querySelector("#shell")?.dataset.link === "live");
    // A board paired by an earlier test, whose host is gone.
    await page.evaluate(
      () =>
        new Promise((resolve) => {
          const open = indexedDB.open("mesophon", 1);
          open.onsuccess = () => {
            const store = open.result.transaction("device", "readwrite").objectStore("device");
            const get = store.get("identity");
            get.onsuccess = () => {
              const identity = get.result;
              identity.boards.push({ pin: { board: "board-gone" }, title: "Old test board" });
              store.put(identity, "identity").onsuccess = () =>
                store.put({ items: [] }, "sent:board-gone").onsuccess = resolve;
            };
          };
        }),
    );
    await page.reload();
    await until(page, () => document.querySelector("#shell")?.dataset.link === "live");
    if (size === "phone") {
      await page.setViewportSize({ width: 393, height: 851 });
      await page.evaluate(() => fixture.reply({ ...fixture.snapshot(), title: "mesimon" }));
      await until(page, () => document.querySelector("#board-title").textContent === "mesimon");
      // A tap aimed at the wider outage chip must not open boards once Live returns.
      await page.touchscreen.tap(235, 34);
      assert.equal(await page.locator("#board-list").isVisible(), false, "the gap does not open boards");
    }
    await picker();
    if (size === "phone") await page.setViewportSize(viewport);
    const rows = page.locator("#board-list .side-board-row");
    assert.equal(await rows.count(), 2);
    await page.screenshot({ path: path.join(output, `${engineName}-forget-list.png`) });
    await page.getByRole(role, { name: "Forget Old test board on this browser" }).click();
    assert.match(await page.locator("#board-list .side-board-ask").textContent(), /Forget Old test board here\?/);
    await page.screenshot({ path: path.join(output, `${engineName}-forget-ask.png`) });
    const yes = page.locator("#board-list .side-board-yes");
    await page.waitForTimeout(510);
    await page.locator("#board-list .side-board-no").click();
    assert.equal(await rows.count(), 2, "Keep forgets nothing");
    // Align the two presses over Switch, whose node Preact recycles for
    // Forget. Neither the opener nor Switch can own the new confirmation.
    const forget = page.getByRole(role, { name: "Forget Old test board on this browser" });
    const board = await rows.filter({ has: forget }).locator(".side-board").boundingBox();
    const x = board.x + board.width / 2, y = board.y + board.height / 2;
    await page.waitForTimeout(510);
    for (const target of [forget, yes]) {
      await target.evaluate((el, [x,y]) => {
        const r = el.getBoundingClientRect();
        el.style.transition = "none";
        el.style.transform = `translate(${x-r.left-r.width/2}px,${y-r.top-r.height/2}px)`;
      }, [x,y]);
      assert(await target.evaluate((el, [x,y]) => el.contains(document.elementFromPoint(x,y)), [x,y]));
      await page.mouse.click(x,y);
      if (target === forget) await page.locator(".side-board-no").evaluate(n => n.style.removeProperty("transform"));
      await page.waitForTimeout(100);
    }
    assert(await yes.isVisible(), "a double tap does not forget the board");
    assert.equal((await identity()).boards.length, 2);
    await page.waitForTimeout(510);
    await page.locator("#board-list .side-board-yes").click();
    await until(page, () => document.querySelector("#connection").textContent.includes("Forgot Old test board"));
    assert.match(await page.locator("#connection").textContent(), /Forgot Old test board/);
    assert.deepEqual((await identity()).boards.map((b) => b.pin.board), ["board-a"]);
    assert.equal(
      await page.evaluate(
        () =>
          new Promise((resolve) => {
            const open = indexedDB.open("mesophon", 1);
            open.onsuccess = () => {
              const get = open.result.transaction("device").objectStore("device").get("sent:board-gone");
              get.onsuccess = () => resolve(get.result ?? null);
            };
          }),
      ),
      null,
    );
    assert.equal(await page.evaluate(() => document.querySelector("#shell").dataset.link), "live", "the live board stays");

    // The last board forgotten: the pairing screen, and nothing kept.
    await picker();
    assert.equal(await rows.count(), 1);
    assert(!(await page.locator("#board-list").textContent()).includes("Old test board"));
    await page.getByRole(role, { name: /^Forget .* on this browser$/ }).click();
    await page.waitForTimeout(510);
    await page.locator("#board-list .side-board-yes").click();
    await until(page, () => !document.querySelector("#pair").disabled);
    assert.deepEqual((await identity()).boards, []);
    assert.deepEqual(errors, []);
    console.log(`${engineName}: forget one board, then the last passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-forget-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// A phone's keyboard (T-700): iOS Safari shrinks the visual viewport and scrolls
// it down the layout viewport to show the focused field, resizing nothing else.
// The page follows it, height and offset both, so the board stays in view with
// the keyboard up and comes back whole when it goes.
async function keyboardFlow(browser, engineName, size, viewport) {
  // A touch screen: its primary pointer is coarse.
  const context = await browser.newContext({ viewport, hasTouch: true, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    class Visual extends EventTarget {
      constructor() {
        super();
        this.width = innerWidth;
        this.height = innerHeight;
        this.offsetTop = 0;
        this.pageTop = 0;
      }
      // What iOS does on focus: a shorter visual viewport, scrolled down.
      keyboard(up) {
        this.height = up ? innerHeight - 336 : innerHeight;
        this.offsetTop = this.pageTop = up ? 336 : 0;
        this.dispatchEvent(new Event("resize"));
        this.dispatchEvent(new Event("scroll"));
      }
    }
    Object.defineProperty(window, "visualViewport", { value: new Visual(), configurable: true });
  });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const body = () =>
    page.evaluate(() => {
      const rect = document.body.getBoundingClientRect();
      return { top: Math.round(rect.top), height: Math.round(rect.height) };
    });
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    assert.deepEqual(await body(), { top: 0, height: viewport.height });
    await page.locator('.ticket[data-id="ticket-0"]').click();
    await page.locator("#prompt").waitFor();
    await page.locator("#prompt").focus();
    await page.evaluate(() => window.visualViewport.keyboard(true));
    // The page is exactly the visible area: as tall, and as far down.
    assert.deepEqual(await body(), { top: 336, height: viewport.height - 336 });
    // The home indicator's inset is under the keyboard, so the composer has none below it.
    assert.equal(await page.evaluate(() => document.documentElement.dataset.keyboard), "up");
    assert.equal(await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--safe-bottom").trim()), "0px");
    const prompt = await page.locator("#prompt").boundingBox();
    assert(prompt.y >= 336 && prompt.y + prompt.height <= viewport.height, `the composer is in view: ${JSON.stringify(prompt)}`);
    const back = await page.locator(size === "phone" ? "#back" : "#board-picker").boundingBox();
    assert(back && back.y >= 336, `the page's top is in view: ${JSON.stringify(back)}`);
    // A phone's Return is its only new line (T-1267): it never sends; Send does.
    const sent = await page.evaluate(() => fixture.prompts.length);
    await page.locator("#prompt").fill("one");
    await page.locator("#prompt").press("Enter");
    await page.locator("#prompt").press("t");
    assert.equal(await page.locator("#prompt").inputValue(), "one\nt");
    assert.equal(await page.evaluate(() => fixture.prompts.length), sent, "Return sent nothing");
    await page.evaluate(() => window.visualViewport.keyboard(false));
    assert.deepEqual(await body(), { top: 0, height: viewport.height });
    assert.equal(await page.evaluate(() => document.documentElement.dataset.keyboard), undefined);
    assert.deepEqual(errors, []);
    console.log(`${engineName}: the page follows the keyboard's viewport passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-keyboard-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// The tab bar under a phone's page (T-950): the open view is plain at a
// glance in both schemes. Its label is the ink at a heavier weight and its
// icon sits on a filled pill, the pressed colour the column tabs use; the
// other two are the quieter ink on nothing. Choosing a view moves and
// resizes nothing in the bar.
async function tabsFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const theme = (name) =>
    page.evaluate((name) => {
      document.querySelector(`.theme-tile[data-theme-id="${name}"]`).click();
    }, name);
  // Each tab's label, icon and pill as drawn, and every box in the bar.
  const bar = () =>
    page.evaluate(() => {
      const rgb = (text) => {
        const m = /rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)(?:,\s*([\d.]+))?\)/.exec(text);
        return m ? { c: [+m[1], +m[2], +m[3]], a: m[4] === undefined ? 1 : +m[4] } : null;
      };
      const box = (n) => {
        const r = n.getBoundingClientRect();
        return [r.x, r.y, r.width, r.height].map((v) => Math.round(v * 10) / 10);
      };
      const modes = document.querySelector("#modes");
      return {
        ground: rgb(getComputedStyle(modes).backgroundColor),
        // A label's own width follows its weight, centred in its tab; its
        // height and line do not.
        boxes: [
          ...[modes, ...modes.querySelectorAll(".mode, .mode > .icon, .mode > .badge")].map(box),
          ...[...modes.querySelectorAll(".mode > span:not(.badge)")].map((n) => box(n).filter((_, i) => i % 2)),
        ],
        tabs: [...modes.querySelectorAll(".mode")].map((n) => {
          const label = n.querySelector("span:not(.badge):not(.count)");
          const icon = n.querySelector(".icon");
          return {
            mode: n.dataset.mode,
            pressed: n.getAttribute("aria-pressed") === "true",
            ink: rgb(getComputedStyle(label).color),
            weight: Number(getComputedStyle(label).fontWeight),
            stroke: rgb(getComputedStyle(icon).color),
            pill: rgb(getComputedStyle(icon).backgroundColor),
          };
        }),
      };
    });
  const luminance = ({ c }) => {
    const [r, g, b] = c.map((v) => {
      v /= 255;
      return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const contrast = (a, b) => {
    const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
    return (hi + 0.05) / (lo + 0.05);
  };
  const measured = [];
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await page.locator("#modes").waitFor();
    for (const name of ["graphite", "chalk"]) {
      await theme(name);
      let boxes;
      for (const mode of ["board", "find", "agents"]) {
        await page.locator(`#${mode}-mode`).click();
        await until(page, (mode) => document.querySelector(`#${mode}-mode`).getAttribute("aria-pressed") === "true", mode);
        const drawn = await bar();
        const open = drawn.tabs.filter((t) => t.pressed);
        assert.deepEqual(open.map((t) => t.mode), [mode]);
        const [on] = open;
        for (const off of drawn.tabs.filter((t) => !t.pressed)) {
          measured.push(`${name} ${mode}: label ${contrast(on.ink, off.ink).toFixed(2)}:1 apart, weight ${on.weight} to ${off.weight}`);
          assert(on.weight - off.weight >= 100, `${name}, ${mode} open: its label is heavier than ${off.mode}'s (${on.weight} to ${off.weight})`);
          assert(contrast(on.ink, drawn.ground) > contrast(off.ink, drawn.ground), `${name}, ${mode} open: its label reads stronger than ${off.mode}'s`);
          assert(!off.pill || off.pill.a === 0, `${name}, ${mode} open: ${off.mode}'s icon has no pill (${JSON.stringify(off.pill)})`);
        }
        // The pill stands off the bar as a control's edge must (3:1), and
        // the icon off the pill.
        assert(on.pill && on.pill.a === 1, `${name}, ${mode} open: its icon has a filled pill (${JSON.stringify(on.pill)})`);
        const pill = contrast(on.pill, drawn.ground);
        const stroke = contrast(on.stroke, on.pill);
        measured.push(`${name} ${mode}: pill ${pill.toFixed(2)}:1 on the bar, icon ${stroke.toFixed(2)}:1 on the pill`);
        assert(pill >= 3, `${name}, ${mode} open: the pill against the bar is ${pill.toFixed(2)}:1`);
        assert(stroke >= 3, `${name}, ${mode} open: the icon against its pill is ${stroke.toFixed(2)}:1`);
        if (boxes) assert.deepEqual(drawn.boxes, boxes, `${name}: choosing ${mode} moved or resized nothing in the bar`);
        boxes = drawn.boxes;
      }
      if (size === "phone") await page.locator("#modes").screenshot({ path: path.join(output, `${engineName}-phone-tabs-${name}.png`) });
    }
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: the open tab is marked in both schemes and the bar holds still passed`);
  } catch (error) {
    console.log(measured.join("\n"));
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-tabs-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// Home screen and no signal (T-497): the service worker keeps the page, so a
// load with no network opens the kept copy. It shows the remembered board,
// takes a ticket with a clock, opens no socket, and becomes the relay's own
// page when the network is back, where the ticket goes out.
async function keptFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce" });
  await context.addInitScript(fixture);
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const sheet = page.locator("#new-ticket-sheet");
  try {
    await page.goto(origin);
    const manifest = await page.evaluate(async () => (await fetch(document.querySelector('link[rel="manifest"]').href)).json());
    assert.equal(manifest.display, "standalone");
    assert.deepEqual(manifest.icons.map((i) => i.purpose), ["any", "any", "maskable"]);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await until(page, async () =>
      !!navigator.serviceWorker.controller && (await caches.keys()).some((name) => name.startsWith("mesophon-page-")),
    );
    // The board is remembered on disk before the network goes.
    await until(
      page,
      () =>
        new Promise((resolve) => {
          const open = indexedDB.open("mesophon", 1);
          open.onsuccess = () => {
            const get = open.result.transaction("device").objectStore("device").get("board:board-a");
            get.onsuccess = () => resolve(!!get.result?.snapshot);
          };
        }),
    );
    networkDown = true;
    await page.evaluate(() => localStorage.setItem("fixture-relay-down", "1"));
    await page.reload();
    await until(page, () => document.documentElement.dataset.page === "kept");
    // The list, from memory, with no ticket open (T-742).
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    assert.equal(await page.evaluate(() => document.querySelector("#shell").dataset.detail), "false", "the kept copy opens on the list");
    // The relay out of reach is the pill's word alone (T-1656): no banner
    // over the Inbox, and the strip's line is read, not drawn.
    assert.equal(await page.locator("#away-note, .hero").count(), 0);
    assert.equal(await page.locator("#shell").getAttribute("data-link"), "relay");
    assert.equal(await page.locator("#link-pill .pill-word").textContent(), "Relay unreachable");
    if (size === "phone") {
      for (const [width, height] of [[195, 422], [280, 568], [281, 568], [320, 568], [393, 851]]) {
        await page.setViewportSize({ width, height });
        const room = await page.locator("#link-pill").evaluate(el => {
          const chip = el.getBoundingClientRect(), name = document.querySelector("#board-title").getBoundingClientRect();
          const word = el.querySelector(".pill-word").getBoundingClientRect();
          return name.width >= 44 && name.right <= chip.left && chip.right <= innerWidth &&
            word.top >= chip.top && word.bottom <= chip.bottom && word.right <= chip.right &&
            document.documentElement.scrollWidth <= innerWidth;
        });
        assert(room, `the board and the full outage word fit at ${width}`);
      }
      await page.setViewportSize(viewport);
    }
    assert.equal(await page.locator("#connection").getAttribute("class"), "sr-only");
    assert(await page.locator(".chip.chip-quiet", { hasText: /^As of / }).first().isVisible(), "the Inbox still says when it was read");
    assert.equal(await page.evaluate(() => fixture.sockets.length), 0, "the kept page opens no socket");
    // The kept page can show a scanned code, but needs the network to pair.
    await page.evaluate(() => { location.hash = "pair=fixture-pair-code"; });
    await page.locator("#pair").click();
    const status = page.locator("#connection");
    assert.equal(await status.getAttribute("role"), "alert");
    assert.equal(await status.locator("strong").textContent(), "Pairing needs a connection.");
    assert.match(await status.textContent(), /Try again when you’re back online/);
    for (const [width, height] of [[393, 851], [320, 568]]) {
      await page.setViewportSize({ width, height });
      await page.screenshot({ path: path.join(output, engineName + "-pair-kept-" + width + ".png") });
    }
    await page.setViewportSize(viewport);
    await page.locator("#code").fill("7K2M");
    assert.equal(await status.getAttribute("role"), "status");
    assert.doesNotMatch(await status.textContent(), /back online/);
    assert.equal(await page.evaluate(() => fixture.sockets.length), 0);
    await page.locator("#cancel-pair").click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    await page.locator(size === "desktop" ? "#new-ticket" : "#new-ticket-fab").click();
    await sheet.waitFor({ state: "visible" });
    assert.match(await sheet.locator(".compose-dest").textContent(), /stays in this browser/);
    await page.locator("#new-title").fill("Written on the kept page");
    await page.locator("#send-ticket").click();
    await sheet.waitFor({ state: "hidden" });
    await page.evaluate(() => document.querySelector('.side-nav button[data-mode="sent"]').click());
    await page.locator('.sent-item[data-status="local"]').waitFor();
    await page.screenshot({ path: path.join(output, `${engineName}-kept-page.png`) });
    await page.evaluate(() => localStorage.removeItem("fixture-relay-down"));
    // The page asks past the worker every few seconds, and reloads itself.
    const reloaded = page.waitForEvent("load", { timeout: 20000 });
    networkDown = false;
    await reloaded;
    assert.equal(await page.evaluate(() => document.documentElement.dataset.page), undefined);
    await until(page, () => document.querySelector("#detail .selection-key")?.textContent === "T-0");
    if (await page.locator("#back").isVisible()) await page.locator("#back").click();
    await page.evaluate(() => document.querySelector('.side-nav button[data-mode="sent"]').click());
    await page.locator('.sent-item[data-status="landed"]').filter({ hasText: "Written on the kept page" }).waitFor();
    assert.deepEqual(errors, []);
    console.log(`${engineName}: the kept page opens with no network and hands its ticket over passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-kept-failure.png`) });
    throw error;
  } finally {
    networkDown = false;
    await context.close();
  }
}

// A release reaches a phone that already has the page (T-1864). The relay
// says only Last-Modified, which lets a browser keep a file it fetched for a
// tenth of that file's age without asking; the old build's files are ten
// days old here, so a day. The next opening after a release, in a new tab
// as from the home screen, runs the new page and the new modules, and the
// copy kept for no signal becomes the new build too. A phone still running
// the worker from before this fix takes the new worker on that opening and
// runs the new build from the one after.
async function releaseFlow(browser, engineName) {
  await releaseOn(browser, engineName, false);
  await releaseOn(browser, engineName, true);
  await releaseGraphOn(browser, engineName);
  await resumedOn(browser, engineName);
  console.log(`${engineName}: the opening after a release runs the new page and modules, and keeps them passed; a page held open offers it and loads it on a press`);
}

// The page put away and brought back, as a phone's app switcher does: no
// navigation, the same document and modules.
const putAway = (page, hidden) => page.evaluate((hidden) => {
  Object.defineProperty(document, "hidden", { value: hidden, configurable: true });
  Object.defineProperty(document, "visibilityState", { value: hidden ? "hidden" : "visible", configurable: true });
  document.dispatchEvent(new Event("visibilitychange"));
}, hidden);

// A release reaches a page held open (T-1866). An installed app or a phone's
// tab is brought back from the background, never opened again, so the
// worker and the relay's headers never come into it: the page runs the
// build it opened on for as long as it lives. Brought back, it asks the
// relay's build and offers the newer one in Settings; it never loads it by
// itself (the person's decision), on return or when put away, and the press
// on that row does. The relay is served as it is since T-1864 (`no-cache`):
// with Last-Modified alone, Chromium's memory cache hands a reloaded page a
// module a few seconds old without asking.
async function resumedOn(browser, engineName) {
  const profile = await fs.mkdtemp(path.join(output, "resumed-profile-"));
  const context = await browser.browserType().launchPersistentContext(profile, {
    viewport: { width: 390, height: 844 }, colorScheme: "dark", reducedMotion: "reduce",
  });
  await context.addInitScript(fixture);
  const errors = [];
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  // WebKit reports the build ask a reload cuts short as a page error.
  page.on("pageerror", (error) => /\/version due to access control checks/.test(String(error)) || errors.push(String(error)));
  let loads = 0;
  page.on("load", () => loads++);
  const build = () => page.evaluate(() => globalThis.transcriptBuild);
  // The relay's build asked and answered since `asks`.
  const asked = async (asks) => {
    for (let t = 0; versionAsks === asks && t < 100; t++) await new Promise((r) => setTimeout(r, 50));
    assert.notEqual(versionAsks, asks, "the page asks the relay's build");
    await page.waitForTimeout(150);
  };
  const settings = async () => {
    await page.locator("#settings-mode:visible, #settings:visible").first().click();
    await page.locator("#build").scrollIntoViewIfNeeded();
  };
  const value = () => page.locator("#build .set-value").textContent().then((t) => t.trim());
  const OLD = "0dd0000000000000000000000000000000000001", NEW = "2e40000000000000000000000000000000000002";
  try {
    served = { build: "old", sha: OLD, version: "0.1.0-old", noCache: true, at: Date.now() - 10 * 24 * 60 * 60 * 1000 };
    let asks = versionAsks;
    await page.goto(origin);
    await until(page, () => !!globalThis.transcriptBuild);
    await asked(asks);
    await until(page, async () => !!navigator.serviceWorker.controller);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').first().waitFor();
    const opened = loads;
    // The release, while the page is open; brought back, put away, brought
    // back again: the page stays on its build.
    served = { build: "new", sha: NEW, version: "0.1.0-new", noCache: true, at: Date.now() - 60 * 1000 };
    await putAway(page, true);
    asks = versionAsks;
    await putAway(page, false);
    await asked(asks);
    await putAway(page, true);
    await page.waitForTimeout(800);
    await putAway(page, false);
    await page.waitForTimeout(800);
    assert.equal(loads, opened, "the page never loads by itself, on return or when put away");
    assert.equal(await build(), "old");
    // Settings offers the newer build, and the press loads it.
    await settings();
    await until(page, () => document.querySelector("#build")?.textContent.includes("Load the new version"));
    assert.equal(await value(), "0.1.0-new · 2e400000");
    await page.mouse.move(0, 0);
    await page.screenshot({ path: path.join(output, `${engineName}-resumed-offered.png`) });
    const loaded = page.waitForEvent("load", { timeout: 10000 });
    asks = versionAsks;
    await page.locator("#build").click();
    await loaded;
    await until(page, () => !!globalThis.transcriptBuild);
    await asked(asks);
    assert.equal(await build(), "new", "the press loads the build the relay serves");
    await page.locator('.ticket[data-id="ticket-0"]').first().waitFor();
    await settings();
    await until(page, () => document.querySelector("#build .set-value")?.textContent.trim() === "0.1.0-new · 2e400000");
    await page.mouse.move(0, 0);
    await page.screenshot({ path: path.join(output, `${engineName}-resumed.png`) });
    assert.deepEqual(errors, []);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-resumed-failure.png`) }).catch(() => {});
    throw error;
  } finally {
    served = null;
    await context.close();
    await fs.rm(profile, { recursive: true, force: true });
  }
}

// The build a phone's worker came from (T-1900 review): the files of
// MESOPHON_UX_OLD_BUILD, else of where this branch left main (on main
// itself, the commit before), by name. Text files only; fonts and icons
// are this checkout's. Null with no main to find.
function oldTree() {
  const git = (...args) => execFileSync("git", args, { cwd: root, maxBuffer: 256 << 20, stdio: ["ignore", "pipe", "ignore"] });
  let ref = process.env.MESOPHON_UX_OLD_BUILD;
  try {
    if (!ref) {
      const head = git("rev-parse", "HEAD").toString().trim();
      for (const main of ["main", "origin/main"]) {
        try { ref = git("merge-base", "HEAD", main).toString().trim(); break; } catch { /* the next name */ }
      }
      if (!ref) return null;
      if (ref === head) ref = git("rev-parse", "HEAD^").toString().trim();
    }
    const tree = new Map();
    for (const name of git("ls-tree", "-r", "--name-only", ref, "--", ".").toString().split("\n"))
      if (/^(?:vendor\/)?[a-z0-9._-]+\.(?:html|css|js|webmanifest)$/.test(name) && !/\.test\.|ux-matrix|remote-shot/.test(name))
        tree.set(name, git("show", `${ref}:./${name}`));
    return { ref, tree };
  } catch {
    return null;
  }
}

// A release reaches a phone whose worker is the old build's, and the
// signal goes before the new worker takes over (T-1900 review). The old
// worker renews the copy kept for no signal from its own file list: every
// file the new page needs must be on it, or the kept page, opened with no
// signal, cannot load its modules and draws nothing. The old worker is held
// through the renewal (the relay serves its very bytes, so no new worker
// installs), the old build's whole file graph is served first, and the
// reopened page is the kept copy of the new build.
async function releaseGraphOn(browser, engineName) {
  const old = oldTree();
  if (!old) {
    console.log(`${engineName}: no older build to upgrade from (no main in this checkout); the kept page's file graph is not checked`);
    return;
  }
  const profile = await fs.mkdtemp(path.join(output, "release-graph-profile-"));
  const context = await browser.browserType().launchPersistentContext(profile, {
    viewport: { width: 390, height: 844 }, colorScheme: "dark", reducedMotion: "reduce",
  });
  await context.addInitScript(fixture);
  const errors = [];
  let page;
  const open = async () => {
    await page?.close();
    page = await context.newPage();
    page.setDefaultTimeout(10000);
    page.on("pageerror", (error) => errors.push(String(error)));
    await page.goto(origin);
  };
  const keptHolds = (words) => page.evaluate(async (words) => {
    const names = (await caches.keys()).filter((name) => name.startsWith("mesophon-page-")).sort();
    const kept = names.length && (await (await caches.open(names.at(-1))).match("./"));
    return !!kept && (await kept.text()).includes(words);
  }, words);
  try {
    served = { build: "old", tree: old.tree, at: Date.now() - 10 * 24 * 60 * 60 * 1000 };
    await open();
    await until(page, async () =>
      !!navigator.serviceWorker.controller && (await caches.keys()).some((name) => name.startsWith("mesophon-page-")));
    for (let t = 0; !(await keptHolds('content="old"')) && t < 100; t++) await page.waitForTimeout(100);
    assert(await keptHolds('content="old"'), `the old build (${old.ref.slice(0, 8)}) is kept`);
    // The release, its worker not taken yet: the old one renews the kept
    // copy from its own list.
    served = { build: "new", at: Date.now() - 60 * 1000, worker: old.tree.get("sw.js") };
    await open();
    for (let t = 0; !(await keptHolds('content="new"')) && t < 100; t++) await page.waitForTimeout(100);
    assert(await keptHolds('content="new"'), "the old worker renewed the kept copy");
    // No signal before the new worker takes over; the page opened again.
    networkDown = true;
    errors.length = 0;
    await open();
    await until(page, () => document.documentElement.dataset.page === "kept");
    await until(page, () => document.querySelector("#app")?.childElementCount > 0);
    assert.equal(await page.evaluate(() => globalThis.transcriptBuild), "new", "the kept page is the new build");
    assert.deepEqual(errors, [], "every module of the kept page loads");
    await page.screenshot({ path: path.join(output, `${engineName}-release-graph-kept.png`) });
    console.log(`${engineName}: a release kept by the worker from ${old.ref.slice(0, 8)} opens with no signal`);
  } catch (error) {
    await page?.screenshot({ path: path.join(output, `${engineName}-release-graph-failure.png`) }).catch(() => {});
    throw error;
  } finally {
    networkDown = false;
    served = null;
    await context.close();
    await fs.rm(profile, { recursive: true, force: true });
  }
}

async function releaseOn(browser, engineName, oldWorker) {
  const label = oldWorker ? "release-old-worker" : "release";
  // A profile on disk, as a phone has: WebKit's throwaway contexts keep no
  // HTTP cache at all.
  const profile = await fs.mkdtemp(path.join(output, `${label}-profile-`));
  const context = await browser.browserType().launchPersistentContext(profile, {
    viewport: { width: 390, height: 844 },
    colorScheme: "dark",
    reducedMotion: "reduce",
  });
  await context.addInitScript(fixture);
  await context.addInitScript(() =>
    navigator.serviceWorker?.addEventListener("controllerchange", () => (window.workerChanged = true)),
  );
  const errors = [];
  let page;
  const open = async () => {
    await page?.close();
    page = await context.newPage();
    page.on("pageerror", (error) => errors.push(String(error)));
    await page.goto(origin);
    await until(page, () => !!globalThis.transcriptBuild);
  };
  const build = () =>
    page.evaluate(() => ({ page: document.querySelector('meta[name="fixture-build"]')?.content, transcript: globalThis.transcriptBuild }));
  try {
    let worker;
    if (oldWorker) {
      // The worker as it was: every file through the HTTP cache.
      const now = await fs.readFile(path.join(root, "sw.js"), "utf8");
      worker = now.replace('fetch(request, { cache: "no-cache" })', "fetch(request)");
      assert.notEqual(worker, now, "the worker asks the relay past the HTTP cache");
    }
    served = { build: "old", at: Date.now() - 10 * 24 * 60 * 60 * 1000, worker };
    await open();
    await until(page, async () =>
      !!navigator.serviceWorker.controller && (await caches.keys()).some((name) => name.startsWith("mesophon-page-")),
    );
    assert.deepEqual(await build(), { page: "old", transcript: "old" });
    // Opened again under the worker, still the old build.
    await open();
    assert.deepEqual(await build(), { page: "old", transcript: "old" });
    // The release: every file newer, the relay asked nothing yet.
    served = { build: "new", at: Date.now() - 60 * 1000 };
    await open();
    if (oldWorker) {
      // This opening was the old worker's; the new one takes the page over.
      await until(page, () => window.workerChanged === true);
      await open();
    }
    await page.locator("#fixture-build").waitFor();
    await page.screenshot({ path: path.join(output, `${engineName}-${label}-opened.png`) });
    assert.deepEqual(await build(), { page: "new", transcript: "new" }, "the opening after a release runs the new build");
    // The copy kept for no signal is the new build as well.
    await until(page, async () => {
      const names = (await caches.keys()).filter((name) => name.startsWith("mesophon-page-")).sort();
      const kept = names.length && (await (await caches.open(names.at(-1))).match("./transcript.js"));
      return !!kept && (await kept.text()).includes('transcriptBuild = "new"');
    });
    assert.deepEqual(errors, []);
  } catch (error) {
    await page?.screenshot({ path: path.join(output, `${engineName}-${label}-failure.png`) }).catch(() => {});
    throw error;
  } finally {
    served = null;
    await context.close();
    await fs.rm(profile, { recursive: true, force: true });
  }
}

// Observe every change of screen through reload, including before the test can query it.
function watchPairing() {
  window.pairingShown = false;
  new MutationObserver(() => {
    const pair = document.querySelector("#onboarding");
    if (pair && !pair.hidden) window.pairingShown = true;
  }).observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: ["hidden"] });
}

// Hold the paired reload at the real app's asynchronous crypto initialization.
// This makes the first rendered screen observable for a whole screenshot.
async function emptyBootFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, serviceWorkers: "block" });
  try {
    await context.addInitScript(fixture);
    const page = await context.newPage();
    const shot = (name) => page.screenshot({ path: path.join(output, `${engineName}-${size}-${name}.png`) });
    // The testboard driver supplies the empty daemon snapshot's columns and tickets.
    // The same flow can run directly in the UX matrix with its usual wire fixture.
    const empty = JSON.parse(process.env.MESOPHON_WALK_BOARD || '{"tickets":[]}');
    assert.deepEqual(empty.tickets, []);
    const setEmpty = ({ tickets, ...board }) => {
      const snapshot = fixture.snapshot.bind(fixture);
      fixture.tickets = tickets;
      fixture.snapshot = () => ({ ...snapshot(), ...board });
    };
    const liveAndEmpty = () => document.querySelector("#shell")?.dataset.link === "live" &&
      document.querySelector("#tickets")?.textContent.includes("no tickets yet");
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.evaluate(setEmpty, empty);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await until(page, liveAndEmpty);
    await page.addInitScript(() => {
      window.walkBootGate = new Promise(resolve => { window.resumeBoot = resolve; });
    });
    await page.addInitScript(watchPairing);
    await page.reload({ waitUntil: "commit" });
    await page.locator("#booting").waitFor();
    assert(await page.locator("#shell").isHidden());
    assert(await page.locator("#onboarding").isHidden());
    await until(page, () => Number(getComputedStyle(document.querySelector("#booting")).opacity) === 1);
    await shot("paired-boot");
    await page.evaluate(setEmpty, empty);
    await page.evaluate(() => window.resumeBoot());
    await until(page, liveAndEmpty);
    assert.equal(await page.evaluate(() => window.pairingShown), false, "no pairing flash across reload");
    const pill = page.locator("#link-pill:visible .pill");
    assert.equal(await pill.innerText(), "Live");
    assert.equal(await pill.locator(".pips").count(), 0);
    assert.equal(await pill.locator(".pill-word").evaluate(n => getComputedStyle(n).borderLeftWidth), "0px");
    await shot("zero-running");
    // The old digest counted an agent that finished while the Inbox was hidden.
    await page.evaluate(() => {
      fixture.tickets = [{ id: "proof", key: "T-1", title: "Review the proof", column: "IN PROGRESS",
        agent: { session: "proof-agent", provider: "claude", state: "working", promptable: true } }];
      fixture.update();
    });
    const proofIn = (group) => page.locator("#tickets .group")
      .filter({ has: page.getByText(group, { exact: true }) }).locator('.ticket[data-id="proof"]');
    await proofIn("Working").waitFor();
    await page.evaluate(() => {
      Object.defineProperty(document, "hidden", { configurable: true, value: true });
      document.dispatchEvent(new Event("visibilitychange"));
      window.walkRealNow = Date.now;
      Date.now = () => window.walkRealNow() + 6 * 60000;
      fixture.tickets[0].agent.state = "idle";
      delete document.hidden;
      document.dispatchEvent(new Event("visibilitychange"));
      fixture.update();
    });
    // The idle card is evidence that the returning snapshot has rendered.
    await proofIn("Idle").waitFor();
    await until(page, () => document.querySelector("#shell").dataset.link === "live");
    assert.equal(await page.locator("#digest").count(), 0, "no return digest after one working agent finishes");
    await page.evaluate(() => { Date.now = window.walkRealNow; });
    if (size === "phone") {
      const border = await pill.locator(".pill-word").evaluate(n => getComputedStyle(n).borderLeftWidth);
      assert.equal(border, "0px", "one idle agent at 390 px leaves no divider before Live");
      assert.equal(await pill.locator(".pips").count(), 0, "the hidden idle count takes no space");
      await shot("idle-only");
    }
    await page.evaluate(() => {
      fixture.tickets = [];
      fixture.update();
    });
    await until(page, liveAndEmpty);
    await page.evaluate(() => {
      fixture.relayDown = true;
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#shell").dataset.link === "relay");
    assert.equal(await pill.innerText(), "Relay unreachable");
    assert.equal(await page.locator("#away-note:visible, .hero:visible").count(), 0);
    await shot("relay-unreachable");
  } finally {
    await context.close();
  }
}

async function homeHeader(page, viewport) {
  const title = page.locator("#board-title");
  const chip = page.locator("#board-header .pill-button");
  for (const [width, height, name, dir, clipped] of [
    [393, 851, "Mesimon", "ltr", false],
    [320, 568, "לוח", "rtl", false],
    [320, 568, "לוח משימות ארוך מאוד עבור Mesimon", "rtl", true],
  ]) {
    await page.setViewportSize({ width, height });
    await page.evaluate(title => fixture.reply({ ...fixture.snapshot(), title }), name);
    await until(page, expected => document.querySelector("#board-title").textContent === expected, name);
    const sprite = await page.locator("#board-menu .shin svg").evaluate(el => {
      const { x, y, width, height } = el.getBoundingClientRect();
      return [el.getAttribute("viewBox"), width, height, Number.isInteger(x), Number.isInteger(y)];
    });
    assert.deepEqual(sprite, ["0 0 20 16", 40, 32, true, true], "medium shin on whole pixels");
    assert.equal(await title.evaluate(el => getComputedStyle(el).direction), dir);
    assert.equal(await title.evaluate(el => el.scrollWidth > el.clientWidth), clipped);
    if (clipped) {
      assert.deepEqual(await title.evaluate(el => {
        const style = getComputedStyle(el);
        return [style.direction, style.overflowX, style.textOverflow];
      }), ["rtl", "hidden", "ellipsis"], "long Hebrew truncates on the left");
    } else {
      // The title box spans the subtitle. Measure the text inside it.
      const offset = await title.evaluate(el => {
        const range = document.createRange();
        range.selectNodeContents(el);
        return range.getBoundingClientRect().left - el.parentElement.querySelector(".label").getBoundingClientRect().left;
      });
      assert(Math.abs(offset) < 1, `${name} starts at the label's left edge (offset ${offset}px)`);
    }
    assert.equal(await page.locator("#board-menu .label").textContent(), "Remote Control");
    assert.equal(await chip.getAttribute("aria-label"), "Live. Settings");
    assert.equal(await chip.count(), 1);
    assert.equal(await chip.innerText(), "Live");
    assert.equal(await chip.locator(".dot:visible").count(), 1);
    assert.equal(await chip.locator(".pips").count(), 0);
    assert.equal(await chip.locator("svg path").getAttribute("d"), await page.locator("#settings svg path").getAttribute("d"));
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  }
  await title.click();
  await page.locator("#board-list").waitFor();
  await page.locator(".side-close").click();
  await page.locator("#sidebar").waitFor({ state: "hidden" });
  const gear = chip.locator("svg");
  const box = await gear.boundingBox();
  const point = { x: Math.floor(box.x + box.width / 2), y: Math.floor(box.y + box.height / 2) };
  await gear.click();
  const done = page.locator("#settings-done");
  await done.waitFor();
  // At 320 px Done opens over the gear. A repeat must leave Settings open.
  assert(await done.evaluate((el, p) => el.contains(document.elementFromPoint(p.x, p.y)), point));
  await page.mouse.click(point.x, point.y);
  assert(await done.isVisible());
  await page.waitForTimeout(510);
  await done.click();
  await page.locator("#settings-sheet").waitFor({ state: "hidden" });
  await page.evaluate(() => fixture.update());
  await page.setViewportSize(viewport);
}

// The two taps are real viewport coordinates. Prove the second hit before
// counting requests, so a layout change cannot turn a collision into a miss.
async function tapWalk(browser, engine, size, viewport) {
  const phone = size === "phone";
  const context = await browser.newContext({ viewport, hasTouch: phone, serviceWorkers: "block", reducedMotion: "reduce" });
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    fixture.features.push("archive", "resume", "start", "transcript", "keys", "hand_decision_v1", "hand_answers_v2", "lower_hand_by_id");
    // The desktop delayed-receipt walk uses the original answer_decision road.
    if (innerWidth >= 1200) {
      fixture.features.splice(fixture.features.indexOf("hand_answers_v2"), 1);
      fixture.decisionOptions = ["QA","Ship"];
    }
    fixture.permission = (id, review) => ({
      id, key: "T-" + id, title: "Ticket " + id, column: "IN PROGRESS",
      agent: { session: "s-" + id, provider: "claude", state: "needs attention", promptable: true,
        permission: { request: fixture.walk + "-" + id, tool: "Bash", input: { command: "echo OK", ...(review && { foo: "bar" }) },
          expires_at: Date.now() + 600000 } },
    });
    fixture.crash = id => ({
      id, key: "T-" + id, column: "IN PROGRESS", title: id === "A"
        ? "Restore crashed session layout stability when Working appears above Stopped on narrow phones" : "Crash " + id,
      tags: id === "A" ? ["LONG LABEL FOR THE FIRST", "LONG LABEL IN THE SECOND"].map((name,i) => ({group:i+1,name,tint:i})) :
        [{ group: 1, name: "FEATURE", tint: 1 }],
      stopped: { session: "s-" + id, provider: "claude", state: "exited", since: Date.now() - 300000,
        exit: { reason: "crashed", at: Date.now() - 300000 } },
    });
  });
  await context.route("**/pkg/mesimon_web.js", r => r.fulfill({ contentType: "text/javascript", body: fakeCrypto }));
  // Drive the real receipt poll on demand, so Resume can't race the 2 s timer.
  await context.route("**/app.js", async route => {
    const response = await route.fetch();
    const body = (await response.text()).replace("setInterval(() => store.tick(), 2000);", "fixture.store = store;");
    await route.fulfill({ response, body });
  });
  const page = await context.newPage(), failures = [];
  page.setDefaultTimeout(4000);
  page.on("pageerror", e => failures.push(e));
  const frame = () => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))));
  const centre = async el => {
    const b = await el.boundingBox();
    return { x: Math.round(b.x + b.width / 2), y: Math.round(b.y + b.height / 2) };
  };
  const hit = async (el, p) => assert(await el.evaluate((n, p) => n.contains(document.elementFromPoint(p.x,p.y)), p),
    `${el} owns ${JSON.stringify(p)}`);
  const tap = async (el, p, touch = phone) => {
    await hit(el, p);
    if (touch) await page.touchscreen.tap(p.x, p.y);
    else await page.mouse.click(p.x, p.y);
  };
  const row = id => page.locator(`#tickets .need:has(.ticket[data-id="${id}"])`);
  const allow = id => row(id).getByRole("button", { name: "Approve once" });
  const writes = () => page.evaluate(() => fixture.requests.filter(r => ["permission","dialog"].includes(r.op))
    .map(r => [r.ticket, r.decision ?? r.response.index]));
  const show = async (ids, review = false) => {
    await page.evaluate(([ids, review]) => {
      fixture.tickets = [...ids].map(id => fixture.permission(id, review));
      fixture.update();
    }, [ids, review]);
    await row(ids[0]).waitFor();
    await frame();
  };
  const check = async (name, fn) => {
    try {
      if (phone && await page.locator("#back").isVisible()) await page.locator("#back").click();
      if (await page.locator("#shell").getAttribute("data-mode") !== "agents") await pressMode(page, "agents");
      await page.evaluate(name => {
        fixture.walk = name; // A fresh request per walk, stable across its snapshots.
        fixture.holdResume = false;
        fixture.store.dismissToast();
        fixture.requests.length = fixture.resumes.length = 0;
        fixture.tickets = [];
        fixture.update();
      }, name);
      await page.waitForTimeout(510);
      await fn();
    } catch (e) {
      failures.push(new Error(name, { cause: e }));
    }
  };
  try {
    await page.goto(origin);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').first().waitFor();
    if (phone) await page.setViewportSize({ width: 393, height: 900 });
    await check("independent approvals", async () => {
      await show("AB");
      await page.waitForTimeout(510);
      await tap(allow("B"), await centre(allow("B")));
      await page.waitForTimeout(180);
      await tap(allow("A"), await centre(allow("A")));
      assert.deepEqual(await writes(), [["B","allow"],["A","allow"]]);
      await page.evaluate(() => {
        const a = fixture.tickets[0].agent.permission;
        a.request = "new-A";
        a.input.command = "echo NEXT";
        fixture.update();
      });
      await page.waitForTimeout(180);
      await row("A").getByText("Deny", { exact: true }).click();
      assert.deepEqual(await writes(), [["B","allow"],["A","allow"]]);
      await page.waitForTimeout(335);
      await row("A").getByText("Deny", { exact: true }).click();
      assert.deepEqual((await writes()).at(-1), ["A","deny"]);
      if (phone) {
        await pressMode(page, "find");
        await page.locator("#find-sent").click();
        assert.equal(await page.locator("#shell").getAttribute("data-mode"), "sent");
      }
    });
    await check("Inbox approval closes Chat", async () => {
      await show("P");
      await page.waitForTimeout(510);
      await allow("P").click();
      await page.waitForTimeout(570);
      assert(await allow("P").isDisabled());
      assert(await row("P").getByText("Deny", { exact: true }).isDisabled());
      await row("P").locator(".need-open").press("Enter");
      const why = page.locator("#deny-why");
      await why.waitFor();
      assert.equal(await page.locator("#attention .attention-actions button:disabled").count(), 3);
      await why.evaluate(button => button.click());
      assert.deepEqual(await writes(), [["P","allow"]]);
      assert.notEqual(await page.locator("#prompt").getAttribute("placeholder"), "Say what to do differently…");
      assert.equal(await page.evaluate(() => document.activeElement?.id === "prompt"), false);
      await page.evaluate(() => {
        fixture.tickets[0].agent.permission.request = "another";
        fixture.update();
      });
      await page.waitForTimeout(510);
      await why.click();
      assert.deepEqual(await writes(), [["P","allow"],["P","deny"]]);
      await until(page, () => document.activeElement?.id === "prompt");
    });
    await check("confirmed choices and reconnect retry", async () => {
      await page.evaluate(() => {
        const t = fixture.permission("Q");
        delete t.agent.permission;
        t.agent.dialog = { request:"yes-no", kind:"questions", questions:[{question:"Pick?", options:[{label:"Yes"},{label:"No"}]}] };
        fixture.dialogReply = { result:"delivery", status:"answered" };
        fixture.tickets = [t];
        fixture.update();
      });
      const yes = row("Q").getByRole("button", { name:"Yes" });
      await yes.waitFor();
      await page.waitForTimeout(510);
      await yes.click();
      await page.waitForTimeout(570);
      await row("Q").getByRole("button", { name:"No" }).click();
      await page.waitForTimeout(570);
      await yes.press("Enter");
      assert.deepEqual(await writes(), [["Q",0],["Q",1]]);
      await page.evaluate(() => {
        fixture.tickets[0].agent.dialog.request = "again";
        fixture.dialogReply = { result:"delivery", status:"input_sent" };
        fixture.update();
      });
      await frame();
      await page.waitForTimeout(510);
      await yes.click();
      await until(page, () => document.querySelector(".need-delivery")?.textContent.includes("not confirmed"));
      await page.evaluate(() => fixture.channel().close());
      await until(page, () => fixture.store.live);
      await yes.press("Enter");
      assert.deepEqual(await writes(), [["Q",0],["Q",1],["Q",0],["Q",0]]);
      await page.evaluate(() => fixture.dialogReply = undefined);
    });
    await check("stable press during a late removal", async () => {
      await show("GH");
      await page.waitForTimeout(510);
      await allow("G").click();
      await page.waitForTimeout(600);
      await show("FGH");
      await page.waitForTimeout(580);
      const p = await centre(allow("F"));
      await page.mouse.move(p.x,p.y);
      await page.mouse.down();
      await show("FH");
      await page.waitForTimeout(80);
      await hit(allow("F"), p);
      await page.mouse.up();
      assert.deepEqual(await writes(), [["G","allow"],["F","allow"]]);
    });
    const hand = id => page.locator(`#chat [data-hand="${id}"]`);
    const button = (id, name) => hand(id).getByRole("button", { name, exact:true });
    const openPair = async (kind, second) => {
      await page.evaluate(([kind, second]) => {
        const id = "pair-" + crypto.randomUUID(), session = "s-" + id;
        const make = (name, type, actions) => ({
          id:name, session, asker:"codex", kind:type, ms:Date.now() - (name === "lane" ? 90000 : 60000),
          revision:1, status:"open", waits:true, action:actions.length ? "answer_decision" : "lower",
          actions, reason:"Check " + name,
        });
        fixture.handWrites = [];
        fixture.decisionWrites = [];
        fixture.holdHand = null;
        fixture.handDetails = { lane:{ options:["QA","Ship"], why:"" }, reviewer:{ options:["QA","Ship"], why:"" } };
        fixture.transcript = [];
        fixture.tickets = [{ id, key:"T-H", title:"Check hands", column:"REVIEW", hand_board:"board-a",
          agent:{session,provider:"codex",state:"idle",since:Date.now()-100000,promptable:true},
          hand:{ reason:"Check lane", more:1 },
          person_hands:[make("lane",kind,["answer","clarify"]),
            make("reviewer",second,second === "plain" ? [] : second === "step" ? ["done","answer","clarify"] : ["answer","clarify"])] }];
        fixture.update();
      }, [kind,second]);
      await page.locator('#tickets .ticket:visible').first().press("Enter");
      await button("lane","Answer").press("Enter");
      if (kind === "decision") await hand("lane").getByRole("radio",{name:"QA"}).check();
      if (second !== "plain") await button("reviewer","Answer").press("Enter");
    };
    // Main has the same controls on separate hands. Align the second by
    // translation, keeping native hit testing, sizes and the real handlers.
    const align = async (target,p) => {
      await target.evaluate((b,p) => {
        const r = b.getBoundingClientRect();
        b.style.transform = `translate(${p.x-r.x-r.width/2}px,${p.y-r.y-r.height/2}px)`;
        b.style.position = "relative";
        b.style.zIndex = 2;
      }, p);
      await frame();
      await hit(target,p);
    };
    // The approval remains mounted the whole time behind the overlay.
    for (const overlay of phone ? ["Restore", "sidebar close"] : ["Restore"]) {
      await check(overlay + " over approval", async () => {
        if (phone) await page.setViewportSize({ width:393, height:820 });
        await show("ABCDEFG");
        const restore = overlay === "Restore";
        if (restore) {
          await page.evaluate(() => {
            fixture.tickets.push({ id:"filed", key:"T-3", title:"Filed", column:"TODO" });
            fixture.update();
          });
          await until(page, () => fixture.store.board.tickets.some(t => t.id === "filed"));
          await page.evaluate(() => fixture.store.archiveTicket("filed"));
        } else await page.locator("#board-menu").press("Enter");
        const top = page.locator(restore ? "#toast-action" : ".side-close");
        await top.waitFor();
        const id = phone ? "D" : "E";
        const approve = allow(id);
        // Desktop's toast normally floats to the right of the Inbox.
        if (!phone) await top.evaluate((el,x) => {
          const r = el.getBoundingClientRect();
          el.closest(".toast-body").style.translate = (x-r.left-r.width/2) + "px 0";
        }, (await centre(approve)).x);
        const p = await centre(top);
        if (restore) {
          const box = await top.boundingBox();
          p.x = Math.floor(box.x + box.width - 10); // clear of the smaller Restored message
        }
        await approve.evaluate((el,y) => {
          const r = el.getBoundingClientRect();
          el.closest("#tickets").scrollTop += r.top + r.height/2 - y;
        },p.y);
        await frame();
        assert(await approve.evaluate((el,p) => document.elementsFromPoint(p.x,p.y).includes(el),p));
        const neighbour = { ...p };
        if (restore) {
          const box = await approve.boundingBox();
          neighbour.x = Math.floor(box.x + box.width - 12);
          await hit(approve,neighbour); // exposed alongside Restore before dismissal
        }
        if (restore) await page.waitForTimeout(510);
        await tap(top,p);
        await page.waitForTimeout(100);
        await tap(approve,p);
        assert.deepEqual(await writes(),[]);
        if (restore) assert(await page.evaluate(() => fixture.edits.some(w => w.restore && w.ticket === "filed")));
        await page.waitForTimeout(510);
        await tap(approve,neighbour);
        assert.deepEqual(await writes(),[[id,"allow"]]);
      });
    }
    if (size === "desktop") await check("reviewer reply during lane Send", async () => {
      await openPair("decision","decision");
      await hand("reviewer").getByRole("radio",{name:"QA"}).check();
      const note = id => hand(id).getByRole("textbox",{ name:"Optional note" });
      await note("lane").fill("A note");
      await note("reviewer").fill("B note");
      await page.evaluate(() => fixture.holdHand = "reviewer");
      await button("reviewer","Send").click();
      await note("lane").fill("A notex");
      await page.waitForTimeout(400);
      const send = button("lane","Send"), p = await centre(send);
      await page.mouse.move(p.x,p.y);
      await page.mouse.down();
      await page.evaluate(() => fixture.settleHand());
      await page.waitForTimeout(65);
      await hit(send,p);
      await page.mouse.up();
      assert.deepEqual(await page.evaluate(() => fixture.decisionWrites.map(w => w.note)), ["B note","A notex"]);
    });
    if (!phone) return;
    for (const hold of [390,525]) await check("hold " + hold, async () => {
      await show("AB");
      await page.waitForTimeout(510);
      const p = await centre(allow("A"));
      await hit(allow("A"), p);
      const cdp = engine === "chromium" && await context.newCDPSession(page);
      if (cdp) await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [p] });
      else { await page.mouse.move(p.x,p.y); await page.mouse.down(); }
      await page.waitForTimeout(hold);
      if (cdp) {
        await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
        await cdp.detach();
      } else await page.mouse.up();
      await show("B");
      await page.waitForTimeout(120);
      await tap(allow("B"), p);
      assert.deepEqual(await writes(), [["A","allow"]]);
      await page.waitForTimeout(510);
      await tap(allow("B"), p);
      assert.deepEqual(await writes(), [["A","allow"],["B","allow"]]);
    });
    await check("review becomes approval during press", async () => {
      await show("A", true);
      await page.waitForTimeout(510);
      const p = await centre(row("A").getByText("Review to approve"));
      await page.mouse.move(p.x,p.y);
      await page.mouse.down();
      await show("A");
      await allow("A").evaluate((b,y) => {
        const r = b.getBoundingClientRect();
        b.style.transform = `translateY(${y-r.y-r.height/2}px)`;
      }, p.y);
      await hit(allow("A"), p);
      await page.mouse.up();
      assert.deepEqual(await writes(), []);
      await page.waitForTimeout(510);
      await tap(allow("A"), p);
      assert.deepEqual(await writes(), [["A","allow"]]);
    });
    await check("review opens Chat", async () => {
      await show("ABCDEF", true);
      await page.waitForTimeout(510);
      const review = row("B").getByText("Review to approve");
      // Locate Chat's approval, then align the review using actual list scroll.
      await review.press("Enter");
      const chat = page.locator("#attention").getByText("Approve once");
      await chat.waitFor();
      const p = await centre(chat);
      await page.locator("#back").press("Enter");
      await review.evaluate((b, y) => {
        const r = b.getBoundingClientRect();
        b.closest("#tickets").scrollTop += r.top + r.height/2 - y;
      }, p.y);
      await tap(review, p);
      await page.waitForTimeout(120);
      await tap(chat, p);
      assert.deepEqual(await writes(), []);
      await chat.press("Space");
      assert.deepEqual(await writes(), [["B","allow"]]);
      await page.locator("#back").click();
      await page.waitForTimeout(150);
      await row("C").locator(".ticket").click();
      await page.locator("#tab-terminal").click();
      await page.waitForTimeout(100);
      await page.locator("#tab-details").click();
      assert.equal(await page.locator("#tab-details").getAttribute("aria-selected"),"true");
      await page.locator("#tab-chat").press("Enter");
      assert.equal(await page.locator("#tab-chat").getAttribute("aria-selected"),"true");
    });
    await check("touch-adjusted double tap before review", async () => {
      const freshCtx = await browser.newContext({
        viewport: { width: 393, height: 851 }, hasTouch: true, serviceWorkers: "block", reducedMotion: "reduce",
      });
      await freshCtx.addInitScript(fixture);
      await freshCtx.addInitScript(() => {
        fixture.features.push("transcript");
        fixture.permission = (id, review) => ({
          id, key: "T-" + id, title: "Ticket " + id, column: "IN PROGRESS",
          agent: {
            session: "s-" + id, provider: "claude", state: "needs attention", promptable: true,
            permission: {
              request: fixture.walk + "-" + id, tool: "Bash", input: { command: "echo OK", ...(review && { foo: "bar" }) },
              expires_at: Date.now() + 600000,
            },
          },
        });
      });
      await freshCtx.route("**/pkg/mesimon_web.js", (r) => r.fulfill({ contentType: "text/javascript", body: fakeCrypto }));
      const fresh = await freshCtx.newPage();
      fresh.setDefaultTimeout(4000);
      fresh.on("pageerror", (e) => failures.push(e));
      try {
        await fresh.goto(origin);
        await fresh.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
        await fresh.getByRole("button", { name: "Connect", exact: true }).click();
        await fresh.locator('.ticket[data-id="ticket-0"]').first().waitFor();
        const freshFrame = () => fresh.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
        const freshRow = (id) => fresh.locator(`#tickets .need:has(.ticket[data-id="${id}"])`);
        const freshHit = async (el, p) => assert(
          await el.evaluate((n, p) => n.contains(document.elementFromPoint(p.x, p.y)), p),
          `${el} owns ${JSON.stringify(p)}`,
        );
        const freshWrites = () => fresh.evaluate(() =>
          fixture.requests.filter((r) => ["permission", "dialog"].includes(r.op)).map((r) => [r.ticket, r.decision ?? r.response.index]),
        );
        for (const [scrollTop, secondY] of [[152, 443], [152, 442], [124, 443], [124, 442], [116, 443]]) {
          if (await fresh.locator("#back").isVisible()) await fresh.locator("#back").click();
          await fresh.evaluate(([y, y2]) => {
            fixture.walk = `fresh-b1-${y}-${y2}`;
            fixture.requests.length = 0;
            fixture.transcript = [];
            fixture.tickets = [..."ABCDEF"].map((id) => fixture.permission(id, true));
            fixture.update();
          }, [scrollTop, secondY]);
          await freshRow("A").waitFor();
          await fresh.waitForTimeout(520);
          await fresh.evaluate((y) => { document.querySelector("#tickets").scrollTop = y; }, scrollTop);
          await freshFrame();
          const firstTarget = scrollTop === 152
            ? freshRow("B").locator(".need-open")
            : freshRow("B").getByRole("button", { name: "Review to approve" });
          await freshHit(firstTarget, { x: 197, y: 443 });
          await fresh.touchscreen.tap(197, 443);
          const chatApprove = fresh.locator("#attention").getByRole("button", { name: "Approve once" });
          await chatApprove.waitFor();
          await fresh.waitForTimeout(120);
          await fresh.touchscreen.tap(197, secondY);
          await freshFrame();
          assert.deepEqual(await freshWrites(), [], `scrollTop ${scrollTop} -> (197,${secondY}): double tap must not approve before review`);
          if (scrollTop === 152 && secondY === 442) {
            // Deliberate tap at 500 ms after Approve once appeared works (120 ms already elapsed + 385 ms >= 500 ms; also tested fresh at 500 ms below).
            await fresh.waitForTimeout(400);
            if (engine === "chromium") await fresh.touchscreen.tap(197, 442);
            else {
              const b = await chatApprove.boundingBox();
              await fresh.touchscreen.tap(Math.round(b.x + b.width / 2), Math.round(b.y + b.height / 2));
            }
            await until(fresh, () => fixture.requests.some((r) => r.op === "permission" && r.ticket === "B"));
            assert.deepEqual(await freshWrites(), [["B", "allow"]]);
          } else if (scrollTop === 152) {
            // Deliberate tap 500 ms after opening Chat approves directly.
            await fresh.locator("#back").click();
            await fresh.evaluate(() => {
              fixture.walk = "fresh-b1-500";
              fixture.requests.length = 0;
              fixture.tickets = [..."ABCDEF"].map((id) => fixture.permission(id, true));
              fixture.update();
            });
            await freshRow("A").waitFor();
            await fresh.waitForTimeout(520);
            await fresh.evaluate(() => { document.querySelector("#tickets").scrollTop = 152; });
            await freshFrame();
            await fresh.touchscreen.tap(197, 443);
            await chatApprove.waitFor();
            await fresh.waitForTimeout(505);
            const b = await chatApprove.boundingBox();
            await fresh.touchscreen.tap(Math.round(b.x + b.width / 2), Math.round(b.y + b.height / 2));
            await until(fresh, () => fixture.requests.some((r) => r.op === "permission" && r.ticket === "B"));
            assert.deepEqual(await freshWrites(), [["B", "allow"]]);
          } else if (scrollTop === 124 && secondY === 442) {
            // Valid neighbour: keyboard activation immediately after the refused repeat still approves.
            await chatApprove.press("Space");
            assert.deepEqual(await freshWrites(), [["B", "allow"]]);
          }
        }
      } finally {
        await freshCtx.close();
      }
    });
    await check("newly exposed Open after Show less or replaced question", async () => {
      await page.setViewportSize({ width: 393, height: 851 });
      const showBuild = async (title = "Build", extraIds = "") => {
        if (await page.locator("#back").isVisible()) await page.locator("#back").click();
        await page.waitForTimeout(540);
        await page.evaluate(([title, extraIds]) => {
          fixture.requests.length = 0;
          fixture.store.toast = null;
          fixture.tickets = [
            {
              id: "build", key: "T-1", title, column: "TODO",
              agent: {
                session: "s-build", provider: "claude", state: "needs attention", promptable: true,
                permission: {
                  request: "req-build", tool: "Bash",
                  input: { command: "echo one\necho two\necho three\necho four\necho five\necho six" },
                  expires_at: Date.now() + 600000,
                },
              },
            },
            ...[...extraIds].map((id) => ({
              id, key: "T-" + id, title: "Ticket " + id, column: "TODO",
              agent: {
                session: "s-" + id, provider: "claude", state: "needs attention", promptable: true,
                permission: { request: "req-" + id, tool: "Bash", input: { command: "echo OK" }, expires_at: Date.now() + 600000 },
              },
            })),
          ];
          document.querySelector("#tickets").scrollTop = 0;
          fixture.update();
        }, [title, extraIds]);
        const more = row("build").locator(".code-more");
        await more.waitFor();
        await more.click();
        await row("build").getByRole("button", { name: "Show less" }).waitFor();
        await page.waitForTimeout(540);
      };

      // Input 2a: Show less at (117, 331) twice, ~130 ms apart -> Inbox stays open, zero writes.
      await showBuild();
      const showLess = row("build").getByRole("button", { name: "Show less" });
      await hit(showLess, { x: 117, y: 331 });
      await page.touchscreen.tap(117, 331);
      await row("build").locator('.code-more[aria-expanded="false"]').waitFor();
      await hit(row("build").locator(".need-open"), { x: 117, y: 331 });
      await page.waitForTimeout(130);
      await page.touchscreen.tap(117, 331);
      await frame();
      assert.equal(await page.locator("#back").isVisible(), false, "Show less repeat at (117,331) must keep Inbox open");
      assert.deepEqual(await writes(), []);
      // Deliberate tap at 500 ms (130 + 375 >= 500 ms) at (117,331) opens Chat, and keyboard Enter opens Chat.
      await page.waitForTimeout(375);
      await page.touchscreen.tap(117, 331);
      await page.locator("#back").waitFor();
      await page.locator("#back").press("Enter");
      await row("build").locator(".need-open").press("Enter");
      await page.locator("#back").waitFor();

      // Input 2d (Astra Round 2 B2): partly clipped Show less at scrollTop = 270, tapped twice at (117, 70) 130 ms apart -> Inbox stays open, zero writes.
      await showBuild("Build", "CDEFGH");
      await page.evaluate(() => { document.querySelector("#tickets").scrollTop = 270; });
      await frame();
      await hit(row("build").getByRole("button", { name: "Show less" }), { x: 117, y: 70 });
      await page.touchscreen.tap(117, 70);
      await row("build").locator('.code-more[aria-expanded="false"]').waitFor();
      await page.waitForTimeout(130);
      await page.touchscreen.tap(117, 70);
      await frame();
      assert.equal(await page.locator("#back").isVisible(), false, "clipped Show less repeat at scrollTop 270 (117,70) must keep Inbox open");
      assert.deepEqual(await writes(), []);
      await page.waitForTimeout(380);
      await page.touchscreen.tap(117, 70);
      await page.locator("#back").waitFor();
      await page.locator("#back").press("Enter");

      // Input 2c: Show less repeat 4.2 px below collapsed Deny: both at this branch's (75, 326) and main's +28 px (75, 354) on 393x851.
      for (const [padTop, pt] of [["", { x: 75, y: 326 }], ["28px", { x: 75, y: 354 }]]) {
        await showBuild();
        await page.evaluate((pad) => { document.querySelector("#tickets").style.paddingTop = pad; }, padTop);
        await frame();
        await hit(row("build").getByRole("button", { name: "Show less" }), pt);
        await page.touchscreen.tap(pt.x, pt.y);
        await page.waitForTimeout(130);
        await page.touchscreen.tap(pt.x, pt.y);
        await frame();
        assert.deepEqual(await writes(), [], `393x851 (${pt.x},${pt.y}): Show less repeat must not send Deny`);
        assert.equal(await page.locator("#back").isVisible(), false, `393x851 (${pt.x},${pt.y}): Inbox stays open`);
        if (padTop) {
          // Deliberate tap on Deny after 500 ms works.
          await page.waitForTimeout(380);
          const denyBtn = row("build").getByRole("button", { name: "Deny", exact: true });
          await tap(denyBtn, await centre(denyBtn));
          assert.deepEqual(await writes(), [["build", "deny"]]);
        }
        await page.evaluate(() => { document.querySelector("#tickets").style.paddingTop = ""; });
      }

      // Input 2b: Yes at (100, 219) on "Pick?" (Yes/No), confirm q1, replace with Astra's exact long q2, tap (100, 219) 120 ms later -> Inbox stays open.
      await page.setViewportSize({ width: 393, height: 851 });
      await page.waitForTimeout(540);
      await page.evaluate(() => {
        fixture.requests.length = 0;
        fixture.dialogReply = { result: "delivery", status: "answered" };
        fixture.tickets = [{
          id: "pick", key: "T-1", title: "Pick card", column: "TODO",
          agent: {
            session: "s-pick", provider: "claude", state: "needs attention", promptable: true,
            dialog: {
              request: "q1", kind: "questions",
              questions: [{ question: "Pick?", options: [{ label: "Yes" }, { label: "No" }] }],
            },
          },
        }];
        document.querySelector("#tickets").scrollTop = 0;
        fixture.update();
      });
      const yes = row("pick").getByRole("button", { name: "Yes" });
      await yes.waitFor();
      await page.waitForTimeout(510);
      await hit(yes, { x: 100, y: 219 });
      await page.touchscreen.tap(100, 219);
      await until(page, () => fixture.requests.some((r) => r.op === "dialog" && r.request === "q1"));
      await page.evaluate(() => {
        fixture.tickets[0].agent.dialog = {
          request: "q2", kind: "questions",
          questions: [{
            question: "Would you like to include the other changes in the release before we run the full set of checks on the current branch?",
            options: [{ label: "Yes" }, { label: "No" }],
          }],
        };
        fixture.update();
      });
      await frame();
      await hit(row("pick").locator(".need-open"), { x: 100, y: 219 });
      await page.waitForTimeout(120);
      await page.touchscreen.tap(100, 219);
      await frame();
      assert.equal(await page.locator("#back").isVisible(), false, "replaced question repeat at (100,219) must keep Inbox open");
      assert.deepEqual(await writes(), [["pick", 0]]);
      // Valid neighbour: deliberate tap after 500 ms at (100, 219) opens Chat.
      await page.waitForTimeout(390);
      await page.touchscreen.tap(100, 219);
      await page.locator("#back").waitFor();
      await page.locator("#back").click();
      await page.evaluate(() => { fixture.dialogReply = undefined; });

      // Action button 0.5 s fade-in and prefers-reduced-motion behavior.
      await show("M");
      await page.evaluate(() => {
        fixture.tickets[0].agent.permission.request = "m-reduce";
        fixture.update();
      });
      await until(page, () => document.querySelector('#tickets .need button[data-press="allow"]')?.hasAttribute("data-wait"));
      const reducedStyle = await allow("M").evaluate((el) => {
        const s = getComputedStyle(el);
        return { opacity: s.opacity, anim: s.animationName, trans: s.transitionDuration };
      });
      assert.equal(reducedStyle.anim, "none", "no animation under reduced motion");
      assert.equal(reducedStyle.trans, "0s", "no transition under reduced motion");
      assert.equal(reducedStyle.opacity, "0.35", "dim during the half-second wait under reduced motion");
      await until(page, () => !document.querySelector('#tickets .need button[data-press="allow"]')?.hasAttribute("data-wait"));
      const reducedFull = await allow("M").evaluate((el) => ({
        wait: el.hasAttribute("data-wait"),
        opacity: getComputedStyle(el).opacity,
        trans: getComputedStyle(el).transitionDuration,
      }));
      assert.deepEqual(reducedFull, { wait: false, opacity: "1", trans: "0s" });

      const fadeCtx = await browser.newContext({
        viewport: { width: 393, height: 851 }, hasTouch: true, serviceWorkers: "block", reducedMotion: "no-preference",
      });
      await fadeCtx.addInitScript(fixture);
      await fadeCtx.addInitScript(() => {
        fixture.permission = (id) => ({
          id, key: "T-" + id, title: "Ticket " + id, column: "IN PROGRESS",
          agent: {
            session: "s-" + id, provider: "claude", state: "needs attention", promptable: true,
            permission: { request: "fade-" + id, tool: "Bash", input: { command: "echo OK" }, expires_at: Date.now() + 600000 },
          },
        });
      });
      await fadeCtx.route("**/pkg/mesimon_web.js", (r) => r.fulfill({ contentType: "text/javascript", body: fakeCrypto }));
      const fp = await fadeCtx.newPage();
      try {
        await fp.goto(origin);
        await fp.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
        await fp.getByRole("button", { name: "Connect", exact: true }).click();
        await fp.locator('.ticket[data-id="ticket-0"]').first().waitFor();
        await fp.evaluate(() => {
          fixture.tickets = [fixture.permission("M")];
          fixture.update();
        });
        const fadeAllow = fp.locator('#tickets .need:has(.ticket[data-id="M"])').getByRole("button", { name: "Approve once" });
        await until(fp, () => document.querySelector('#tickets .need button[data-press="allow"]')?.hasAttribute("data-wait"));
        await fp.waitForTimeout(180);
        const midFade = await fadeAllow.evaluate((el) => {
          const s = getComputedStyle(el);
          return { anim: s.animationName, opacity: Number(s.opacity) };
        });
        assert.equal(midFade.anim, "tap-ready");
        assert(midFade.opacity > 0.35 && midFade.opacity < 0.99, `expected mid-fade opacity in (0.35, 0.99), got ${midFade.opacity}`);
        await until(fp, () => !document.querySelector('#tickets .need button[data-press="allow"]')?.hasAttribute("data-wait"));
        await fp.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
        assert.equal(await fadeAllow.evaluate((el) => Number(getComputedStyle(el).opacity)), 1);
      } finally {
        await fadeCtx.close();
      }
    });
    await check("empty Inbox keeps first-mount history", async () => {
      // Round-3 HOLD case 1: Approve AZ, AZ leaves, "Nothing needs you" shows for ~90 ms,
      // then Z lands in the same place. Z gets the wait and fade; tap at 110 ms is refused.
      for (const withBacklog of [true, false]) {
        await page.setViewportSize({ width: 393, height: 851 });
        const azId = withBacklog ? "AZ" : "AZ0", zId = withBacklog ? "Z" : "Z0";
        await page.evaluate(([azId, withBacklog]) => {
          fixture.requests.length = 0;
          const old = { id: "old-backlog", key: "T-0", title: "Backlog", column: "TODO", agent: null, created: Date.now() - 7200000 };
          fixture.oldBacklog = withBacklog ? [old] : [];
          fixture.tickets = [...fixture.oldBacklog, fixture.permission(azId)];
          document.querySelector("#tickets").scrollTop = 0;
          fixture.update();
        }, [azId, withBacklog]);
        await allow(azId).waitFor();
        await page.waitForTimeout(520);
        const azPt = await centre(allow(azId));
        await hit(allow(azId), azPt);
        await page.touchscreen.tap(azPt.x, azPt.y);
        await page.waitForTimeout(45);
        await page.evaluate(() => {
          fixture.tickets = [...fixture.oldBacklog];
          fixture.update();
        });
        await until(page, () => document.querySelector("#tickets .inbox-sentence")?.textContent === "Nothing needs you" &&
          document.querySelectorAll("#tickets .ticket").length === 0);
        await page.waitForTimeout(90);
        await page.evaluate((zId) => {
          fixture.tickets = [...fixture.oldBacklog, fixture.permission(zId)];
          fixture.update();
        }, zId);
        await allow(zId).waitFor();
        await frame();
        const woreWait = await allow(zId).evaluate((el) => el.hasAttribute("data-wait"));
        await hit(allow(zId), azPt);
        await page.waitForTimeout(110);
        await page.touchscreen.tap(azPt.x, azPt.y);
        await frame();
        assert.deepEqual(await writes(), [[azId, "allow"]],
          `${zId}: second tap 110 ms after appearing across empty Inbox must not approve ${zId}`);
        assert.equal(woreWait, true, `${zId}: request arriving after empty Inbox must wear data-wait`);
        // Neighbour: a tap on Z after its 500 ms wait approves Z only.
        await page.evaluate(() => { fixture.requests.length = 0; });
        await page.waitForTimeout(410);
        assert.equal(await allow(zId).evaluate((el) => el.hasAttribute("data-wait")), false);
        await page.touchscreen.tap(azPt.x, azPt.y);
        await until(page, (id) => fixture.requests.some((r) => r.op === "permission" && r.ticket === id), zId);
        assert.deepEqual(await writes(), [[zId, "allow"]], `${zId}: deliberate tap after wait approves ${zId} only`);
      }
    });
    for (const [lines, tapY] of [[6, 314], [5, 305]]) {
      await check(`Show less repeat onto shifted .need-more (${lines} lines)`, async () => {
        // Round-3 HOLD case 2: Bash permission with 5–6 lines + extra field. Expand, wait 560 ms,
        // tap twice 130 ms apart where Show less was (117,314 with 6 lines, 117,305 with 5).
        await page.setViewportSize({ width: 393, height: 851 });
        const id = `more-${lines}`;
        await page.evaluate(([id, lines]) => {
          fixture.requests.length = 0;
          const t = fixture.permission(id, true);
          t.agent.permission.input.command = Array.from({ length: lines }, (_, i) => `echo ${i}`).join("\n");
          fixture.tickets = [t];
          document.querySelector("#tickets").scrollTop = 0;
          fixture.update();
        }, [id, lines]);
        const toggle = row(id).locator(".code-more"), moreFields = row(id).locator(".need-more");
        await moreFields.waitFor();
        await toggle.click();
        await row(id).getByRole("button", { name: "Show less" }).waitFor();
        await page.waitForTimeout(560);
        const pt = { x: 117, y: tapY };
        await hit(row(id).getByRole("button", { name: "Show less" }), pt);
        await page.touchscreen.tap(pt.x, pt.y);
        await row(id).locator('.code-more[aria-expanded="false"]').waitFor();
        await hit(moreFields, pt);
        await page.waitForTimeout(130);
        await page.touchscreen.tap(pt.x, pt.y);
        await frame();
        assert.equal(await page.locator("#back").isVisible(), false,
          `${lines} lines (117,${tapY}): Show less repeat onto shifted .need-more must keep Inbox open`);
        assert.deepEqual(await writes(), []);
        await page.waitForTimeout(390);
        await page.touchscreen.tap(pt.x, pt.y);
        await page.locator("#back").waitFor();
        await page.locator("#back").press("Enter");
      });
    }
    await check("unmoved .need-more opens at once", async () => {
      await page.setViewportSize({ width: 393, height: 851 });
      await page.evaluate(() => {
        const a = fixture.permission("more-still", true);
        a.agent.permission.input.command = "echo 0\necho 1\necho 2\necho 3\necho 4";
        fixture.tickets = [a, fixture.permission("below-still")];
        document.querySelector("#tickets").scrollTop = 0;
        fixture.update();
      });
      const stillMore = row("more-still").locator(".need-more");
      await stillMore.waitFor();
      const beforeBox = await stillMore.boundingBox();
      const stillPt = await centre(stillMore);
      await hit(stillMore, stillPt);
      await page.touchscreen.tap(stillPt.x, stillPt.y);
      await page.locator("#back").waitFor();
      await page.locator("#back").press("Enter");
      await page.evaluate(() => {
        const a2 = fixture.permission("more-still-2", true);
        a2.agent.permission.input.command = "echo 0\necho 1\necho 2\necho 3\necho 4";
        fixture.tickets = [a2, fixture.permission("below-still")];
        document.querySelector("#tickets").scrollTop = 0;
        fixture.update();
      });
      const stillMore2 = row("more-still-2").locator(".need-more");
      await stillMore2.waitFor();
      await page.evaluate(() => {
        fixture.tickets[1] = fixture.permission("below-replaced");
        fixture.update();
      });
      await row("below-replaced").waitFor();
      await frame();
      assert.deepEqual(await stillMore2.boundingBox(), beforeBox);
      await hit(stillMore2, stillPt);
      await page.touchscreen.tap(stillPt.x, stillPt.y);
      await page.locator("#back").waitFor();
      await page.locator("#back").press("Enter");
    });
    await check("adjacent choices", async () => {
      await page.evaluate(() => {
        const t = fixture.permission("Q");
        delete t.agent.permission;
        t.agent.dialog = { request:"pick", kind:"questions", questions:[{question:"Pick?", options:[{label:"Yes"},{label:"No"}]}] };
        fixture.dialogReply = { result:"delivery", status:"unknown", reason:"label_wrapped" };
        fixture.tickets = [t];
        fixture.update();
      });
      const yes = row("Q").getByRole("button", { name:"Yes" }), no = row("Q").getByRole("button", { name:"No" });
      await no.waitFor();
      await page.waitForTimeout(510);
      const p = await centre(no);
      p.x = Math.ceil((await no.boundingBox()).x) + 2;
      const q = { ...p, x: p.x - 18 };
      await hit(yes, q);
      await tap(no, p);
      await page.waitForTimeout(180);
      await tap(yes, q);
      assert.deepEqual(await writes(), [["Q",1],["Q",0]]);
      await page.evaluate(() => { fixture.dialogReply = undefined; });
    });
    await check("scroll to another card", async () => {
      await show("ABCDEFG");
      await page.waitForTimeout(510);
      const p = await centre(allow("A"));
      await tap(allow("A"), p);
      await frame();
      await allow("C").evaluate((b,y) => {
        const r = b.getBoundingClientRect();
        b.closest("#tickets").scrollTop += r.top + r.height/2 - y;
      }, p.y);
      await tap(allow("C"), p);
      assert.deepEqual(await writes(), [["A","allow"],["C","allow"]]);
    });
    await check("stopped session replaced", async () => {
      await page.evaluate(() => { fixture.tickets = [fixture.crash("X")]; fixture.update(); });
      const resume = row("X").locator(".resume-agent");
      await resume.waitFor();
      await page.waitForTimeout(510);
      const p = await centre(resume);
      await page.mouse.move(p.x,p.y);
      await page.mouse.down();
      await page.evaluate(() => { fixture.tickets[0].stopped.session = "s2"; fixture.update(); });
      await frame();
      await page.mouse.up();
      assert.equal(await page.evaluate(() => fixture.resumes.length),0);
      await page.waitForTimeout(510);
      await tap(resume,p);
      assert.equal(await page.evaluate(() => fixture.resumes[0].session),"s2");
      // Finish this request before the inline-status walk reuses X.
      await page.locator('#tickets .ticket.card[data-id="X"]').waitFor();
      await page.evaluate(() => fixture.store.tick());
      await until(page, () => fixture.store.starts.get("board-a","X")?.status === "started");
    });
    for (const width of [320,393]) await check("Close → Lower " + width, async () => {
      await page.setViewportSize({width,height:width === 320 ? 568 : 851});
      await openPair("question","plain");
      await button("lane","Clarify…").press("Enter");
      await hand("lane").getByRole("textbox",{name:"Ask codex"}).fill("When can I go?");
      await page.evaluate(() => {
        Object.assign(fixture.tickets[0].person_hands[0], { revision:2, actions:[], action:"lower" });
        fixture.edits = [];
        fixture.update();
      });
      const close = hand("lane").locator(".hand-receipt .decision-close");
      await close.scrollIntoViewIfNeeded();
      const p = await centre(close);
      p.y = Math.round((await close.boundingBox()).y) + 4;
      await tap(close,p);
      await close.waitFor({state:"hidden"});
      const lower = button("lane","Lower");
      // Each hand is a separate stacking context. Keep the translated
      // control above the next row when its preview folds.
      await hand("lane").evaluate(n => n.style.zIndex = 1);
      await align(lower,p);
      await page.waitForTimeout(120);
      await tap(lower,p);
      assert.equal(await page.evaluate(() => fixture.edits.length),0);
      await page.waitForTimeout(510);
      await tap(lower,p);
      assert.deepEqual(await page.evaluate(() => fixture.edits.map(e => e.hand)),["lane"]);
    });
    const cases = ["wheel","Shift","delayed","reply","wide"];
    if (engine === "chromium") cases.push("pen");
    for (const between of cases) await check("Send → " + between, async () => {
      await page.setViewportSize(between === "wide" ? {width:393,height:851} : {width:320,height:568});
      await openPair("decision","step");
      if (between !== "reply") await button("reviewer","I’ve done it").press("Enter");
      if (between === "delayed") await page.evaluate(() => fixture.holdHand = "lane");
      const send = button("lane","Send");
      await page.evaluate(() => { document.querySelector("#chat").scrollTop = 0; });
      await page.waitForTimeout(510);
      const p = await centre(send);
      const fire = async (target, at) => {
        if (between !== "pen") return tap(target,at,between !== "wheel");
        await hit(target, at);
        const cdp = await context.newCDPSession(page);
        for (const type of ["mousePressed","mouseReleased"])
          await cdp.send("Input.dispatchMouseEvent", { type, pointerType:"pen", ...at, button:"left", clickCount:1 });
        await cdp.detach();
      };
      await fire(send,p);
      if (between === "delayed") {
        await page.waitForTimeout(560);
        await hit(send,p);
        await page.evaluate(() => fixture.settleHand());
      }
      await hand("lane").getByText("Queued",{exact:true}).waitFor();
      const reply = between === "reply", next = button("reviewer", reply ? "Reply…" : "Send");
      const q = { x:p.x - (reply ? 42 : 0), y:p.y };
      await align(next,q);
      await page.waitForTimeout(120);
      if (between === "wheel") await page.mouse.wheel(0,1);
      if (between === "Shift") await page.keyboard.press("Shift");
      await page.waitForTimeout(38);
      await fire(next,q);
      assert.deepEqual(await page.evaluate(() => fixture.handWrites.map(w => w.input.id)),["lane"]);
      if (reply) {
        assert.equal(await hand("reviewer").getByRole("textbox",{name:"Your answer"}).count(), 0);
        await page.waitForTimeout(510);
        await fire(next,q);
        await hand("reviewer").getByRole("textbox",{name:"Your answer"}).waitFor();
      } else {
        await page.waitForTimeout(510);
        await fire(next,p);
        assert.deepEqual(await page.evaluate(() => fixture.handWrites.map(w => w.input.kind)),["answer","done"]);
      }
    });
    for (const cardTap of [false,true]) await check(cardTap ? "shifted ticket" : "shifted dialog", async () => {
      await page.setViewportSize({ width:320, height:568 });
      await page.evaluate(() => {
        fixture.tickets = [..."ABC"].map(id => {
          const t = fixture.permission(id);
          delete t.agent.permission;
          t.agent.dialog = { request:"pick-" + id, kind:"questions", questions:[{question:"Pick?", options:[{label:"Yes"},{label:"No"}]}] };
          return t;
        });
        fixture.update();
      });
      const yes = id => row(id).getByRole("button",{name:"Yes"});
      await yes("A").waitFor();
      await page.waitForTimeout(510);
      const p = await centre(yes("A"));
      await tap(yes("A"),p);
      await page.evaluate(() => { fixture.tickets.shift(); fixture.update(); });
      await page.waitForTimeout(120);
      if (!cardTap) {
        await tap(yes("B"),p);
        assert.deepEqual(await writes(),[["A",0]]);
        await yes("B").evaluate(el => el.click());
        assert.deepEqual(await writes(),[["A",0],["B",0]]);
        return;
      }
      const card = row("B").locator(".ticket");
      await align(card,p);
      await tap(card,p);
      assert(!(await page.locator("#back").isVisible()));
      await card.press("Enter");
      await page.locator("#back").waitFor();
    });
    for (const inline of [true,false]) await check(inline ? "inline Resume" : "opaque message over approval", async () => {
      await page.setViewportSize({width:393,height:820});
      await page.evaluate(() => {
        fixture.tickets = [...[..."ABCD"].map(id => fixture.permission(id)), ...[..."XYZ"].map(fixture.crash)];
        fixture.holdResume = true;
        fixture.update();
      });
      await allow("A").waitFor();
      await page.waitForTimeout(510);
      if (inline) {
        const resume = row("X").locator(".resume-agent");
        await resume.scrollIntoViewIfNeeded();
        const p = await centre(resume);
        await tap(resume,p);
        await page.waitForTimeout(760);
        await hit(resume,p);
        assert.match(await row("X").innerText(),/Resuming the agent/);
        assert.equal(await page.locator("#toast").textContent(),"");
        return;
      }
      // A status for an offscreen card still floats. Put a live approval
      // behind it, as in the 393×820 Resume walk.
      await page.locator("#tickets").evaluate(n => n.scrollTop = 0);
      await row("Z").locator(".resume-agent").evaluate(n => n.click());
      const toast = page.locator(".toast-body");
      await toast.waitFor();
      const q = await centre(toast), approve = allow("D");
      await approve.evaluate((b,y) => {
        const r = b.getBoundingClientRect();
        b.closest("#tickets").scrollTop += r.top + r.height/2 - y;
      },q.y);
      await page.waitForTimeout(130);
      q.x = (await centre(approve)).x;
      assert(await approve.evaluate((b,p) => {
        const r = b.getBoundingClientRect();
        return r.left <= p.x && p.x < r.right && r.top <= p.y && p.y < r.bottom;
      },q));
      await tap(toast,q);
      assert.deepEqual(await writes(),[]);
      await approve.scrollIntoViewIfNeeded();
      await page.locator("#tickets").evaluate(n => n.scrollTop += 100);
      await tap(approve,await centre(approve));
      assert.deepEqual(await writes(),[["D","allow"]]);
      await page.evaluate(() => fixture.holdResume = false);
    });
    await check("Resume does not cover its neighbour", async () => {
      await page.setViewportSize({ width:320, height:568 });
      await frame();
      await page.emulateMedia({ reducedMotion: "no-preference" });
      await page.evaluate(() => { fixture.tickets = [..."BACDEF"].map(fixture.crash); fixture.update(); });
      const a = row("A").locator(".resume-agent"), b = row("B").locator(".resume-agent");
      await a.waitFor();
      await page.waitForTimeout(510);
      await tap(a, await centre(a));
      await row("A").locator(".resume-agent").waitFor({ state:"hidden" });
      // Main puts Working below Stopped. Recreate the reviewed order so A
      // is visible when its receipt arrives, with Resume B at the foot.
      const working = page.locator('#tickets .ticket.card[data-id="A"]');
      await working.evaluate(n => n.closest(".group").style.order = "-1");
      await page.waitForTimeout(510); // deliberate second Resume after the list moves
      await hit(working, await centre(working));
      await page.evaluate(() => fixture.store.tick());
      await until(page, () => fixture.store.starts.get("board-a","A")?.status === "started");
      await frame();
      assert.equal(await page.locator("#toast").textContent(), "");
      await tap(b, await centre(b));
      assert.deepEqual(await page.evaluate(() => fixture.resumes.map(r => r.ticket)), ["A","B"]);
      // A visible Working card can replace a success message, never an error.
      await page.locator('#tickets .ticket.card[data-id="B"]').waitFor();
      await page.evaluate(() => { fixture.receipt = "unknown"; fixture.store.tick(); });
      await until(page, () => document.querySelector("#toast").textContent.includes("Start unknown"));
      const c = row("C").locator(".resume-agent");
      await c.evaluate(n => n.scrollIntoView({ block:"center" }));
      await page.evaluate(() => { fixture.resumeRefusal = "try again"; });
      await c.press("Enter");
      await row("C").getByText(/Not started: try again/).waitFor();
    });
  } finally {
    await context.close();
    if (failures.length) throw new AggregateError(failures, "Tap walk");
  }
}

async function navigationFlow(browser, engineName, size, viewport, fullThemes) {
  await tapWalk(browser, engineName, size, viewport);
  const context = await browser.newContext({
    viewport,
    colorScheme: "dark",
    reducedMotion: "reduce",
    // `route` does not see a service worker's requests.
    serviceWorkers: "block",
  });
  await context.addInitScript(fixture);
  await context.addInitScript(watchPairing);
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const overview = async () => {
    if (size === "phone" && (await page.locator("#back").isVisible())) {
      await page.locator("#back").click();
      await page.locator("#list-title").waitFor();
    }
  };
  // The header's pill (T-1656): a divider before the link's word only
  // beside a drawn count, and no blank room where none is.
  const pillDrawn = () => page.evaluate(() => {
    const pill = document.querySelector("#board-header #link-pill .pill");
    const pips = pill.querySelector(".pips");
    const word = pill.querySelector(".pill-word");
    const children = pips ? [...pips.children] : [];
    return {
      drawn: children.length,
      shown: children.filter((n) => n.getClientRects().length && n.getBoundingClientRect().width > 0).length,
      border: parseFloat(getComputedStyle(word).borderLeftWidth),
      inset: word.getBoundingClientRect().left - pill.getBoundingClientRect().left,
      pad: parseFloat(getComputedStyle(pill).paddingLeft),
    };
  });
  const pillClean = async (why) => {
    const at = await pillDrawn();
    assert.equal(at.shown, at.drawn, `${why}: every count drawn is seen (${JSON.stringify(at)})`);
    assert.equal(at.border > 0, at.shown > 0, `${why}: a divider only beside a count (${JSON.stringify(at)})`);
    if (!at.shown) assert(at.inset <= at.pad + 1, `${why}: no blank room before the word (${JSON.stringify(at)})`);
    return at;
  };
  const select = async (id) => {
    await overview();
    await page.locator(`.ticket[data-id="ticket-${id}"]`).click();
  };
  const mode = (name) => pressMode(page, name);
  // The delivery pill sits in the box's bar (T-1208).
  const delivery = (value) => page.locator("#prompt-mode").selectOption(value);
  const attention = (name) =>
    page.locator("#attention").getByRole("button", { name, exact: true });
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    assert(await page.locator("#shell").isHidden());
    await page
      .getByLabel("Pairing code", { exact: true })
      .fill("fixture-pair-code");
    await page
      .getByRole("button", { name: "Connect", exact: true })
      .click();
    await page.locator('.ticket[data-id="ticket-0"]').waitFor();
    if (size === "phone") await homeHeader(page, viewport);
    // The projection's newer facts (T-497): how long an agent has been
    // at it, the step it is on or its last reply line, and tags.
    await page.evaluate(() => {
      fixture.tickets[0].tags = [{ group: 1, name: "BUG", tint: 0 }];
      fixture.tickets[1].tags = [{ group: 1, name: "FEATURE", tint: 6 }];
      Object.assign(fixture.tickets[0].agent, { since: Date.now() - 5 * 60000, doing: "Bash(cargo test -p mesimon-daemon)" });
      Object.assign(fixture.tickets[4].agent, { since: Date.now() - 40 * 60000, said: "Fixed, and three tests pass." });
      Object.assign(fixture.tickets[6].agent, { state: "idle", since: Date.now() - 2 * 3600000 });
      fixture.update();
    });
    await until(page, () =>
      document.querySelector('.ticket[data-id="ticket-0"] .headline-step')?.textContent.includes("cargo test"),
    );
    // The age stands in the card's corner, as the TUI's (T-855), and
    // the agent's state is its mark, never words (T-886).
    assert.equal(await page.locator('.ticket[data-id="ticket-0"] .spin').count(), 1);
    assert.equal(await page.locator('.ticket[data-id="ticket-0"] .card-age').textContent(), "5m");
    assert.equal(await page.locator('.ticket[data-id="ticket-4"] .headline').textContent(), "Fixed, and three tests pass.");
    // A working agent's card says what it last said over its step, as the
    // TUI's card does (T-1476): the step never hides the words.
    await page.evaluate(() => {
      fixture.tickets[0].agent.said = "Reading the board's code.";
      fixture.update();
    });
    await until(page, () => document.querySelectorAll('.ticket[data-id="ticket-0"] .headline').length === 2);
    assert.deepEqual(await page.locator('.ticket[data-id="ticket-0"] .headline').allTextContents(),
      ["Reading the board's code.", "› Bash(cargo test -p mesimon-daemon)"]);
    assert.equal(await page.locator('.ticket[data-id="ticket-4"] .mark-idle').count(), 1);
    assert.equal(await page.locator('.ticket[data-id="ticket-4"] .card-age').textContent(), "40m");
    // Now lists a stopped agent for an hour (T-560); the Board, always.
    assert.equal(
      await page.locator('.group:has(.ticket[data-id="ticket-4"]) .group-label').textContent(),
      "Idle1",
    );
    assert.equal(await page.locator('.ticket[data-id="ticket-6"]').count(), 0);
    // A ticket created within the hour is listed under the agents
    // (T-668), and counted as new.
    await page.evaluate(() => {
      fixture.tickets.push({ id: "ticket-new", key: "T-99", title: "Just filed", column: "TODO", agent: null, created: Date.now() - 60000 });
      fixture.update();
    });
    await page.locator('.ticket[data-id="ticket-new"]').waitFor();
    assert.equal(
      await page.locator('.group:has(.ticket[data-id="ticket-new"]) .group-label').textContent(),
      "Recently created1",
    );
    assert.match(await page.locator("#count").textContent(), / · 1 new$/);
    // A ticket's shells are the terminal's alone (T-1208): a shell open
    // on it, busy or at its prompt, draws nothing on its card.
    const card = (id) => `.ticket[data-id="${id}"]`;
    const glyphs = (id) =>
      page.locator(`${card(id)} .title-glyph`).evaluateAll((ns) =>
        ns.map((n) => [n.parentElement.classList.contains("ticket-title"), n.querySelector(".spin") ? "spin" : n.firstElementChild.classList[1]]),
      );
    const FILE_PATH = "M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7ZM14 2v4a2 2 0 0 0 2 2h4M16 13H8m8 4H8m2-8H8";
    const CHECK_PATH = "M20 6 9 17l-5-5";
    const inboxMarks = (id) =>
      page.locator(`${card(id)} > .inbox-mark`).evaluateAll((ns) =>
        ns.map((n) => [
          n.parentElement.matches("button.ticket") && n.nextElementSibling?.classList.contains("face"),
          n.getAttribute("class"),
          n.querySelector("svg > path")?.getAttribute("d"),
        ]),
      );
    await page.evaluate(() => {
      fixture.tickets.at(-1).shell = { busy: true };
      fixture.tickets[4].shell = { busy: true };
      fixture.update();
    });
    await page.locator(`${card("ticket-4")} .mark-idle`).waitFor();
    if (size === "phone") {
      assert.equal(await page.locator(`${card("ticket-new")} .inbox-mark`).count(), 1, "agentless phone Inbox card wears the file mark");
      assert.equal(await page.locator(`${card("ticket-4")} .inbox-mark.mark-idle`).count(), 1);
      assert.equal(await page.locator("#tickets .title-glyph").count(), 0, "phone Inbox uses leading surface marks");
      assert.deepEqual(await inboxMarks("ticket-new"), [[true, "inbox-mark", FILE_PATH]], "agentless phone Inbox card wears the real file glyph");
      assert.deepEqual(await inboxMarks("ticket-4"), [[true, "inbox-mark mark-idle", CHECK_PATH]]);
      assert.deepEqual(await glyphs("ticket-new"), []);
      assert.deepEqual(await glyphs("ticket-4"), []);
    } else {
      assert.deepEqual(await glyphs("ticket-new"), [], "a busy shell is no work of the agent's");
      assert.deepEqual(await glyphs("ticket-4"), [[true, "mark-idle"]]);
      assert.equal(await page.locator("#tickets .inbox-mark").count(), 0);
    }
    assert.equal(await page.locator(".shell-mark").count(), 0);
    await page.evaluate(() => {
      delete fixture.tickets[4].shell;
      fixture.tickets.pop();
      fixture.update();
    });
    await until(page, () => !document.querySelector('.ticket[data-id="ticket-new"]'));
    // A ticket is one card in Now and on the Board (T-533) on desktop and
    // tablet; on phone Inbox (T-1939, slice 2) key, column and tag sit in one
    // bottom line while Board cards await slice 13.
    assert.equal(await page.locator('.ticket[data-id="ticket-0"] .tag').textContent(), "BUG");
    assert.equal(
      await page.locator('.ticket[data-id="ticket-0"] .ticket-meta').textContent(),
      size === "phone" ? "T-0·IN PROGRESS·BUG" : "IN PROGRESS·T-0",
    );
    assert.equal(await page.locator('.need .ticket[data-id="ticket-1"] .tag').textContent(), "FEATURE");
    if (size === "phone") {
      assert.equal(await page.locator('.need .ticket[data-id="ticket-1"] .ticket-meta').textContent(), "T-1·TODO·FEATURE");
    }
    assert.equal(await page.locator('.need .ticket[data-id="ticket-1"] .mark-attn').count(), 1);
    // Needs-you cards have a raised surface with no coloured edge on every
    // screen size; Board cards keep their tag edge until slice 13 (T-1939).
    const needEdge = await page.locator('.need:has(.ticket[data-id="ticket-1"])').evaluate((el) => ({
      after: getComputedStyle(el, "::after").content,
      shadow: getComputedStyle(el).boxShadow,
    }));
    assert.deepEqual(needEdge, { after: "none", shadow: "none" });
    // No word on a card breaks across lines (T-855): the tags, the
    // crown's word, the column, the key and the corner each keep to
    // one, on a card that carries all of them at once, and the key's
    // line stays inside the card (T-886).
    const title0 = await page.evaluate(() => fixture.tickets[0].title);
    await page.evaluate(() => {
      Object.assign(fixture.tickets[0], {
        title: "pictures inside ask agent prompt, and the ones a phone sends",
        tags: [{ group: 1, name: "IMPROVEMENT", tint: 0 }, { group: 3, name: "REMOTE CONTROL", tint: 2 }],
        workspace: { kind: "worktree", branch: "msmn/T-0-pictures", state: "behind" },
        crowned: { action: "moved", by: "T-3", at: Date.now() - 120000 },
      });
      fixture.update();
    });
    await page.locator('#tickets .ticket[data-id="ticket-0"] .wt-mark').waitFor();
    await page.locator('#tickets .ticket[data-id="ticket-0"] .ticket-meta .crown-word').waitFor();
    assert.ok(
      await page.locator('#tickets .ticket[data-id="ticket-0"]').evaluate((card) =>
        card.querySelector(".ticket-meta").getBoundingClientRect().right <= card.getBoundingClientRect().right),
      "the key's line ran out of the card",
    );
    const broken = await page.locator('#tickets .ticket[data-id="ticket-0"]').evaluate((card) =>
      [...card.querySelectorAll(".tag, .ticket-meta, .card-corner")].flatMap((el) => {
        const walk = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
        const words = [];
        for (let n = walk.nextNode(); n; n = walk.nextNode()) {
          if (n.parentElement.closest(".sr-only") || !n.textContent.trim()) continue;
          const range = document.createRange();
          range.selectNodeContents(n);
          if (range.getClientRects().length > 1) words.push(n.textContent);
        }
        return words;
      }),
    );
    assert.deepEqual(broken, [], "a word on a card wrapped onto a second line");
    await page.evaluate((title) => {
      Object.assign(fixture.tickets[0], { title, tags: [{ group: 1, name: "BUG", tint: 0 }], workspace: undefined, crowned: undefined });
      fixture.update();
    }, title0);
    await until(page, () => !document.querySelector('#tickets .ticket[data-id="ticket-0"] .wt-mark'));
    const anatomy = () =>
      page.locator('#tickets .ticket[data-id="ticket-0"]').evaluate((n) =>
        [n, ...n.querySelectorAll("[class]")].map((c) => c.getAttribute("class")),
      );
    const PHONE_INBOX_ANATOMY = [
      "ticket card",
      "inbox-mark mark-work",
      "icon spin",
      "face",
      "ticket-title",
      "card-corner",
      "card-age",
      "headline",
      "headline headline-step",
      "ticket-meta",
      "ticket-key",
      "tag",
    ];
    const BOARD_CARD_ANATOMY = [
      "ticket card",
      "face",
      "ticket-title",
      "title-glyph",
      "icon spin mark-icon",
      "card-corner",
      "card-age",
      "card-line",
      "tags",
      "tag tint-0",
      "ticket-meta",
      "ticket-key",
      "headline",
      "headline headline-step",
    ];
    const inNow = await anatomy();
    await mode("board");
    if (size === "phone") await page.locator('.column-tab[data-column="IN PROGRESS"]').click();
    const onBoard = await anatomy();
    if (size === "phone") {
      assert.deepEqual(inNow, PHONE_INBOX_ANATOMY);
      assert.deepEqual(onBoard, BOARD_CARD_ANATOMY);
    } else {
      assert.deepEqual(inNow, BOARD_CARD_ANATOMY);
      assert.deepEqual(onBoard, BOARD_CARD_ANATOMY);
    }
    // The quiet statistic belongs only to the live Board card.
    const askLine = page.locator('#tickets .ticket[data-id="ticket-0"] .repeated-asks');
    await page.evaluate(() => {
      fixture.tickets[0].repeated_asks = { count: 3, minutes: 93, cost: "$26" };
      fixture.update();
    });
    await askLine.waitFor();
    assert.equal((await askLine.textContent()).trim(), "3 asks · 1h · ~$26");
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-repeated-asks.png`) });
    await mode("agents");
    assert.equal(await page.locator(".repeated-asks").count(), 0);
    await mode("board");
    if (size === "phone") await page.locator('.column-tab[data-column="IN PROGRESS"]').click();
    await askLine.waitFor();
    await context.setOffline(true);
    await page.evaluate(() => { for (const socket of fixture.sockets) socket.close(); });
    await until(page, () => document.querySelector("#shell").dataset.link === "nonet");
    await askLine.waitFor({ state: "detached" });
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-repeated-asks-offline.png`) });
    await context.setOffline(false);
    await askLine.waitFor();
    await page.evaluate(() => { fixture.tickets[0].work_notice = "2 reopens"; fixture.update(); });
    const workNotice = page.locator('#tickets .ticket[data-id="ticket-0"] .work-notice');
    await workNotice.waitFor();
    assert.equal(await workNotice.textContent(), "2 reopens");
    assert.equal(await askLine.count(), 0);
    await page.evaluate(() => { delete fixture.tickets[0].work_notice; fixture.update(); });
    await askLine.waitFor();
    await page.evaluate(() => { delete fixture.tickets[0].repeated_asks; fixture.update(); });
    await askLine.waitFor({ state: "detached" });
    // A glyph never moves a card's lower lines (T-948): two neighbouring
    // cards, one with the agent's mark and a shell's glyph and one with
    // neither, hold their tags' line at the same place in the card, and
    // side by side, in two columns, at the same y.
    const rows = (ids) =>
      page.evaluate(
        (ids) =>
          ids.map((id) => {
            const c = document.querySelector(`#tickets .ticket[data-id="${id}"]`).getBoundingClientRect();
            const l = document.querySelector(`#tickets .ticket[data-id="${id}"] .card-line`).getBoundingClientRect();
            return { card: c.top, x: l.left - c.left, dy: l.top - c.top, y: l.top, h: c.height, left: c.left };
          }),
        ids,
      );
    const pair = (other) =>
      page.evaluate((other) => {
        const card = (id, title, column, agent, shell) => ({ id, key: id === "glyph-on" ? "T-90" : "T-91", title, column, agent, shell,
          tags: [{ group: 1, name: "BUG", tint: 0 }] });
        fixture.tickets.unshift(
          card("glyph-on", "Glyph", "IN PROGRESS", { session: "s-on", provider: "claude", state: "working", promptable: true }, { busy: false }),
          card("glyph-off", "Glyph", other, null, undefined),
        );
        fixture.update();
      }, other);
    const unpair = () =>
      page.evaluate(() => {
        fixture.tickets.splice(0, 2);
        fixture.update();
      });
    await pair("IN PROGRESS");
    await page.locator('#tickets .ticket[data-id="glyph-off"]').waitFor();
    assert.deepEqual(await glyphs("glyph-on"), [[true, "spin"]]);
    assert.deepEqual(await glyphs("glyph-off"), []);
    {
      const [on, off] = await rows(["glyph-on", "glyph-off"]);
      assert.deepEqual([on.x, on.dy, on.h], [off.x, off.dy, off.h], "the same lines in the same places, glyph or none");
    }
    await unpair();
    if (size === "desktop") {
      await pair("TODO");
      await page.locator('#tickets .ticket[data-id="glyph-off"]').waitFor();
      const [on, off] = await rows(["glyph-on", "glyph-off"]);
      assert.notEqual(on.left, off.left, "two columns, side by side");
      assert.deepEqual([on.card, on.y], [off.card, off.y], "the tags' lines at the same y");
      await unpair();
    }
    await until(page, () => !document.querySelector('#tickets .ticket[data-id="glyph-on"]'));
    if (size === "phone") {
      // A swipe across the Board steps the columns (T-624): left for
      // the next, right for the previous, nothing past either end, and
      // a mostly vertical drag is a scroll.
      const swipe = (dx, dy = 0) =>
        page.locator("#tickets").evaluate(
          (node, [dx, dy]) => {
            const box = node.getBoundingClientRect();
            const x = box.left + box.width / 2;
            const y = box.top + 120;
            const touch = (cx, cy) => ({ clientX: cx, clientY: cy, identifier: 1, target: node });
            const fire = (type, touches, changed) => {
              const e = new Event(type, { bubbles: true, cancelable: true });
              Object.defineProperty(e, "touches", { value: touches });
              Object.defineProperty(e, "changedTouches", { value: changed });
              node.dispatchEvent(e);
            };
            const start = touch(x, y);
            fire("touchstart", [start], [start]);
            fire("touchend", [], [touch(x + dx, y + dy)]);
          },
          [dx, dy],
        );
      const pressed = () => page.locator('.column-tab[aria-pressed="true"]').getAttribute("data-column");
      assert.equal(await page.locator("#tickets").evaluate((n) => getComputedStyle(n).touchAction), "pan-y pinch-zoom");
      await swipe(-120);
      await until(page, () => document.querySelector('.column-tab[aria-pressed="true"]')?.dataset.column === "DONE");
      await swipe(-120);
      await swipe(30, -200);
      await swipe(-20);
      assert.equal(await pressed(), "DONE", "no column past the last, and a scroll or a nudge is not a swipe");
      await swipe(120);
      await swipe(120);
      await until(page, () => document.querySelector('.column-tab[aria-pressed="true"]')?.dataset.column === "TODO");
      await swipe(120);
      assert.equal(await pressed(), "TODO", "no column before the first");
      await swipe(-120);
      await until(page, () => document.querySelector('.column-tab[aria-pressed="true"]')?.dataset.column === "IN PROGRESS");
      assert.deepEqual(await anatomy(), BOARD_CARD_ANATOMY);
    }
    assert.equal(await page.locator('.ticket[data-id="ticket-0"] .ticket-meta').textContent(), "T-0");
    assert.notEqual(
      await page.locator('.ticket.card[data-id="ticket-0"]').evaluate((el) => getComputedStyle(el, "::after").content),
      "none",
      "Board card neighbour keeps its tag edge until slice 13",
    );
    assert.equal(await page.locator('.ticket[data-id="ticket-6"] .mark-idle').count(), 1);
    assert.equal(await page.locator('.ticket[data-id="ticket-6"] .card-age').textContent(), "2h");
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-board.png`) });
    await mode("agents");
    await page.locator(".need").first().waitFor();
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-now.png`) });
    await select(0);
    if (size === "phone") {
      assert.equal(await page.locator("#line-open").getAttribute("aria-expanded"), "false");
      await page.locator("#line-open").click();
    }
    assert.match(await page.locator("#detail .chips").textContent(), /BUG/);
    // The heading is the title alone; the key sits at the right of the
    // tags' line (T-510), and a tag wears its tint as the square before
    // its name (T-1208). No provider chip: the shin and the output say so.
    assert.equal(await page.locator("#detail .selection-key").textContent(), "T-0");
    assert(!(await page.locator("#selection").textContent()).endsWith("T-0"), "the key left the heading");
    assert.deepEqual(await page.locator(size === "phone" ? "#detail .phone-meta .chip-column" : "#detail .chips .chip").allTextContents(), ["IN PROGRESS"]);
    assert.equal(await page.locator("#detail .agent-line").count(), 0, "a seated agent needs no line");
    const [tagGround, tint] = await page.locator("#detail .chips .tag.tint-0").evaluate((n) => {
      const hex = getComputedStyle(document.documentElement).getPropertyValue("--tag-0").trim().slice(1);
      const [r, g, b] = hex.match(/../g).map((c) => parseInt(c, 16));
      return [getComputedStyle(n, "::before").backgroundColor, `rgb(${r}, ${g}, ${b})`];
    });
    assert.equal(tagGround, tint);
    if (size === "phone") {
      await page.locator("#line-open").click();
      await page.waitForTimeout(510);
    }
    await until(page, () =>
      document.querySelector("#preview").textContent.includes("line 49"),
    );
    assert.equal(await page.locator("#preview script").count(), 0);
    // The pane as a screen (T-506): the host's width sizes the type,
    // the legend is the time alone, and there is no wrap switch.
    assert.equal(await page.locator("#preview").evaluate((n) => n.style.getPropertyValue("--cols")), "132");
    assert.equal(await page.locator("#preview .screen-rule").count(), 1);
    assert.equal(await page.locator("#wrap").count(), 0);
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-ticket.png`) });
    // No legend over the output (T-626): the connection strip says
    // when it is stale, and an older host has no view switch.
    assert.equal(await page.locator(".output .label").count(), 0);
    assert.equal(await page.locator("#output-view").count(), 0);
    await page.locator("#prompt").fill("draft for the first agent");
    await select(1);
    assert.equal(await page.locator("#prompt").inputValue(), "");
    await page.locator("#prompt").fill("draft for the second agent");
    await select(0);
    assert.equal(
      await page.locator("#prompt").inputValue(),
      "draft for the first agent",
    );
    // A periodic 50-line window must not dislodge a reader who scrolled up.
    await page.locator("#preview").evaluate((n) => {
      n.scrollTop = 100;
      n.dispatchEvent(new Event("scroll"));
    });
    const oldOutput = await page.locator("#preview").textContent();
    await page.evaluate(() => {
      fixture.lines = fixture.lines.map((line) => `new ${line}`);
    });
    await until(page, () =>
      document
        .querySelector("#latest")
        .textContent.includes("New preview"),
    );
    assert.equal(await page.locator("#preview").textContent(), oldOutput);
    await select(1);
    await select(0);
    assert(
      Math.abs(
        (await page.locator("#preview").evaluate((n) => n.scrollTop)) -
          100,
      ) < 3,
    );
    await page.locator("#latest").click();
    assert.match(
      await page.locator("#preview").textContent(),
      /^new line/,
    );
    // A delayed reply belongs to its original target, even after switching.
    await page.evaluate(() => {
      fixture.disposition = "hold";
    });
    await page.locator("#send").click();
    await select(1);
    // Reconnect resolves the original receipt; second agent's draft stays intact.
    await page.evaluate(() => {
      fixture.receipt = "submitted";
      fixture.channel().close();
    });
    await until(
      page,
      () =>
        document.querySelector("#connection").textContent === "Connected",
    );
    assert.equal(
      await page.locator("#prompt").inputValue(),
      "draft for the second agent",
    );
    await page.waitForTimeout(510);
    await select(0);
    await until(page, () =>
      document
        .querySelector("#delivery")
        .textContent.includes("Submitted"),
    );
    assert.equal(await page.locator("#prompt").inputValue(), "");
    assert.equal(await page.evaluate(() => fixture.prompts.length), 1);
    // Lost receipt: retain text, query once connected, never replay input.
    // On a computer Shift+Enter breaks the line and Enter sends (T-1267).
    await page.locator("#prompt").fill("uncertain delivery");
    await page.locator("#prompt").press("Shift+Enter");
    assert.equal(
      await page.locator("#prompt").inputValue(),
      "uncertain delivery\n",
    );
    await page.evaluate(() => {
      fixture.disposition = "disconnect";
      fixture.receipt = "unknown";
      // Hold the outage through the offline assertions, even if the
      // browser tries a new socket before the next paint.
      fixture.relayDown = true;
    });
    await page.locator("#prompt").press("Enter");
    await until(page, () =>
      document
        .querySelector("#delivery")
        .textContent.includes("Delivery unknown"),
    );
    assert(await page.locator("#send").isDisabled());
    assert(await page.locator("#preview").isVisible());
    await page.evaluate(() => { fixture.relayDown = false; });
    await until(
      page,
      () =>
        document.querySelector("#connection").textContent === "Connected",
    );
    assert.equal(
      await page.locator("#prompt").inputValue(),
      "uncertain delivery\n",
    );
    assert.equal(await page.evaluate(() => fixture.prompts.length), 2);
    if (engineName === "chromium" && size === "desktop") {
      // Silent host sleep: an open socket alone is not proof of freshness.
      await page.evaluate(() => {
        fixture.holdAll = true;
        fixture.refuse = true;
      });
      // The relay answered and the terminal fell silent: the retry's
      // line says the terminal is away (T-1219).
      await until(page, () =>
        /Reconnecting|Terminal away/.test(document.querySelector("#connection").textContent),
      );
      assert(await page.locator("#send").isDisabled());
      await page.evaluate(() => {
        fixture.holdAll = false;
        fixture.refuse = false;
      });
      await until(
        page,
        () =>
          document.querySelector("#connection").textContent ===
          "Connected",
      );
      assert.equal(await page.evaluate(() => fixture.prompts.length), 2);
    }
    await page.evaluate(() => {
      fixture.tickets[0].agent.session = "replacement";
      fixture.update();
    });
    await page.locator("#review-draft").waitFor();
    assert(await page.locator("#send").isDisabled());
    await page.waitForTimeout(510);
    await page.locator("#review-draft").click();
    await page.evaluate(() => {
      fixture.disposition = "rejected";
    });
    await page.locator("#send").click();
    await until(page, () =>
      document
        .querySelector("#delivery")
        .textContent.includes("Session is no longer promptable"),
    );
    assert.equal(
      await page.locator("#prompt").inputValue(),
      "uncertain delivery\n",
    );
    // Main's queued follow-ups keep their session binding in the split UI.
    await select(1);
    assert.equal(await page.locator("#prompt-mode").inputValue(), "queue");
    await page.locator("#prompt").fill("queued follow-up");
    await page.evaluate(() => {
      fixture.disposition = "queued";
      fixture.receipt = undefined;
    });
    await page.locator("#send").click();
    await page.locator("#queued-row").waitFor({ state: "visible" });
    assert.equal(
      await page.locator("#queued-text").textContent(),
      "queued follow-up",
    );
    // T-568: this agent needs attention, so the host would refuse a
    // send: Send now is not offered, and an older host's words stand.
    assert(await page.locator("#send-now").isHidden());
    assert.equal(await page.locator("#queued-meta").textContent(), "Queued · waits for idle");
    assert.equal(await page.locator("#prompt").inputValue(), "");
    await page.evaluate(() => fixture.channel().close());
    await until(
      page,
      () =>
        document.querySelector("#connection").textContent === "Connected",
    );
    await until(page, () =>
      document.querySelector("#delivery").textContent.includes("Queued"),
    );
    assert.equal(
      await page.evaluate(
        () =>
          fixture.prompts.filter((p) => p.text === "queued follow-up")
            .length,
      ),
      1,
    );
    await page.locator("#prompt").fill("newer draft");
    await page.evaluate(() => {
      fixture.holdTakeBack = true;
    });
    await page.waitForTimeout(510);
    await page.locator("#take-back").click();
    await select(0);
    await page.evaluate(() => fixture.releaseTakeBack());
    assert.equal(
      await page.locator("#prompt").inputValue(),
      "uncertain delivery\n",
    );
    await select(1);
    assert.equal(
      await page.locator("#prompt").inputValue(),
      "newer draft",
    );
    assert.equal(
      await page.locator("#returned-text").textContent(),
      "queued follow-up",
    );
    await page.waitForTimeout(510);
    await page.locator("#swap-returned").click();
    assert.equal(
      await page.locator("#prompt").inputValue(),
      "queued follow-up",
    );
    assert.equal(
      await page.locator("#returned-text").textContent(),
      "newer draft",
    );
    // T-568: at a stop a steer would be the dialog's answer: Steer is
    // off and says why in its own words (T-1312), until the agent
    // works again.
    const steer = page.locator('#prompt-mode option[value="steer"]');
    assert(await steer.evaluate((n) => n.disabled));
    assert.equal(await steer.textContent(), "Steer · answer first");
    await page.evaluate(() => {
      fixture.tickets[1].agent.state = "working";
      fixture.update();
    });
    await until(page, () => document.querySelector('#prompt-mode option[value="steer"]').textContent === "Steer");
    await delivery("steer");
    // This seat is Codex's, whose steer waits for the turn's next
    // step (T-845); the line says so, and Queue's says its own.
    assert.equal(await page.locator(".mode-help").textContent(), "Goes into this turn at its next step.");
    await page.evaluate(() => {
      fixture.disposition = "submitted";
    });
    await page.locator("#send").click();
    await until(page, () =>
      document
        .querySelector("#delivery")
        .textContent.includes("Submitted"),
    );
    assert.equal(
      await page.evaluate(() => fixture.prompts.at(-1).queued),
      false,
    );
    await delivery("queue");
    await page.locator("#prompt").fill("explicit send now");
    await page.evaluate(() => {
      fixture.disposition = "queued";
    });
    await page.locator("#send").click();
    await page.locator("#queued-row").waitFor({ state: "visible" });
    await page.locator("#prompt").fill("keep this draft");
    await page.waitForTimeout(510);
    await page.locator("#send-now").click();
    await until(page, () =>
      document
        .querySelector("#delivery")
        .textContent.includes("Submitted"),
    );
    assert.equal(
      await page.locator("#prompt").inputValue(),
      "keep this draft",
    );
    assert.deepEqual(
      await page.evaluate(() =>
        fixture.requests.filter((r) => r.op === "send_now").at(-1),
      ),
      { op: "send_now", ticket: "ticket-1", session: "session-1" },
    );
    // Search does not change selection; Board exposes tickets without agents.
    await overview();
    // A phone searches in Find (T-1208), whose words leave with it; a
    // wider page keeps the field over its lists.
    if (size === "phone") {
      assert.equal(await page.locator("#search").count(), 0, "no field over a phone's Inbox");
      await mode("find");
      assert.equal(await page.locator("#list-title").textContent(), "Find");
      // Find lists tickets and Sent's way in (T-1600, the person's
      // decision overturning T-1208's): no other things to do.
      assert.equal(await page.locator(".find-do, #find-new, #find-theme").count(), 0);
      assert.equal(await page.locator("#find-sent").count(), 1, "Sent's way in, from Find");
      assert.equal(await page.locator('button[data-mode="sent"]').locator("visible=true").count(), 0, "Sent has no tab on a phone, only its entry in Find");
      assert(await page.locator(".ticket").count() > 0, "the last few touched, before any words");
    }
    await page.locator("#search").fill("nothing-matches");
    assert.equal(await page.locator(".ticket").count(), 0);
    if (size === "phone") {
      assert.match(await page.locator("#tickets").textContent(), /No tickets match your search/);
      await page.screenshot({ path: path.join(output, `${engineName}-${size}-find.png`) });
    }
    await page.locator("#search").fill("Agent task 3");
    if (size !== "phone") await mode("board");
    if (size !== "phone") {
      // A column's purpose is its title's hover (T-506): no blurb under
      // the title and no "empty" line, so every column's cards start level.
      assert.equal(
        await page.locator('.column[aria-label="TODO"] .column-label').getAttribute("title"),
        "for work that can and should be done soon",
      );
      assert.equal(await page.locator(".column-about, .column-empty").count(), 0);
      // T-1476: a column's title sticks flush to the list's top edge, with
      // no strip of the cards scrolling under it showing above it.
      await page.locator("#search").fill("");
      const stuck = await page.evaluate(() => {
        const list = document.querySelector("#tickets");
        list.style.maxHeight = "140px";
        list.scrollTop = 80;
        const edge = list.getBoundingClientRect().top;
        const label = document.querySelector('.column[aria-label="TODO"] .column-label').getBoundingClientRect();
        const above = document.elementFromPoint(label.left + 4, edge + 1);
        const out = { gap: label.top - edge, scrolled: list.scrollTop, hit: above?.closest(".column-label") ? "label" : above?.className };
        list.style.maxHeight = "";
        list.scrollTop = 0;
        return out;
      });
      assert(stuck.scrolled > 0, "the list scrolled");
      assert.deepEqual({ gap: Math.round(stuck.gap), hit: stuck.hit }, { gap: 0, hit: "label" }, JSON.stringify(stuck));
      await page.locator("#search").fill("Agent task 3");
    }
    await page.waitForTimeout(510);
    await select(3);
    assert.equal(
      await page.locator("#agent-state").textContent(),
      "No agent on this ticket. Start one at your terminal.",
    );
    assert.equal(await page.locator("[data-start]").count(), 0, "a host without `start`");
    assert(await page.locator("#send").isDisabled());
    await overview();
    if (size !== "phone") await page.locator("#search").fill("");
    await mode("agents");
    if (size === "phone") {
      await mode("find");
      assert.equal(await page.locator("#search").inputValue(), "", "Find's words left with it");
      await mode("agents");
    }
    await overview();
    const lowerRow = page.locator('.ticket[data-id="ticket-20"]');
    await lowerRow.scrollIntoViewIfNeeded();
    const listPosition = await page
      .locator("#tickets")
      .evaluate((n) => n.scrollTop);
    await lowerRow.click();
    await overview();
    assert(
      Math.abs(
        (await page.locator("#tickets").evaluate((n) => n.scrollTop)) -
          listPosition,
      ) < 3,
    );
    const responds = async (selector, what) => {
      const loc = page.locator(selector).first();
      await loc.scrollIntoViewIfNeeded();
      const rect = await loc.evaluate((el) => {
        const r = el.getClientRects()[0] || el.getBoundingClientRect();
        return r.width && r.height ? { x: r.left, y: r.top, width: r.width, height: r.height } : null;
      });
      assert(rect, `${what} (${selector}) is visible`);
      const read = () =>
        loc.evaluate(
          (el) =>
            new Promise((resolve) =>
              requestAnimationFrame(() => {
                const target = el.querySelector(".pill, .mode-disc") || el;
                const s = getComputedStyle(target);
                const es = getComputedStyle(el);
                resolve({
                  transform: s.transform,
                  elTransform: es.transform,
                  opacity: Number(s.opacity) * Number(es.opacity),
                });
              }),
            ),
        );
      const rest = await read();
      const isLink = await loc.evaluate((el) => el.tagName === "A" || !!el.closest("a"));
      if (isLink) {
        await page.evaluate(() =>
          addEventListener("click", (e) => { if (e.target.closest?.("a")) e.preventDefault(); }, { capture: true, once: true }),
        );
      }
      await page.mouse.move(rect.x + rect.width / 2, rect.y + rect.height / 2);
      await page.mouse.down();
      const held = await read();
      if (!isLink) await page.mouse.move(0, 0);
      await page.mouse.up();
      assert(
        held.transform !== rest.transform || held.elTransform !== rest.elTransform || held.opacity < rest.opacity - 0.05,
        `${what} (${selector}) responds to a press: rest=${JSON.stringify(rest)} held=${JSON.stringify(held)}`,
      );
    };
    const hitIssues = (selectors) =>
      page.evaluate((sels) => {
        const bad = [];
        for (const sel of sels) {
          for (const el of document.querySelectorAll(sel)) {
            if (!el.getClientRects().length || getComputedStyle(el).visibility === "hidden") continue;
            const r = el.getBoundingClientRect();
            const name = el.id || el.textContent.trim().slice(0, 18) || el.className || el.tagName;
            if (r.width < 44 || r.height < 44) {
              bad.push(`${name}:size(${Math.round(r.width * 10) / 10}x${Math.round(r.height * 10) / 10})`);
              continue;
            }
            const insetX = Math.min(3, r.width / 4);
            const insetY = Math.min(3, r.height / 4);
            const pts = [
              ["center", r.left + r.width / 2, r.top + r.height / 2],
              ["top", r.left + r.width / 2, r.top + insetY],
              ["bottom", r.left + r.width / 2, r.bottom - insetY],
              ["left", r.left + insetX, r.top + r.height / 2],
              ["right", r.right - insetX, r.top + r.height / 2],
            ];
            for (const [where, x, y] of pts) {
              if (x < 0 || y < 0 || x > innerWidth || y > innerHeight) continue;
              const hit = document.elementFromPoint(x, y);
              if (!hit || (!el.contains(hit) && !hit.contains(el))) {
                const owner = hit ? hit.id || hit.closest("[id]")?.id || hit.className || hit.tagName : "none";
                bad.push(`${name}:${where}->${owner}`);
              }
            }
          }
        }
        return bad;
      }, selectors);
    if (size === "desktop") {
      await responds('#sidebar .mode[data-mode="agents"][aria-pressed="true"]', "desktop sidebar selected Inbox");
      await responds('#sidebar .mode[data-mode="board"][aria-pressed="false"]', "desktop sidebar unselected Board");
    } else {
      await responds('#modes .mode[data-mode="agents"][aria-pressed="true"]', "bar selected Inbox");
      await responds('#modes .mode[data-mode="board"]', "bar unselected Board");
    }
    if (size === "phone") {
      // No browser tap highlight over a rounded control (T-1908), and every
      // kind of press answers under the finger (T-1925, redesign slice 1).
      if (engineName === "chromium") {
        const tap = await page.evaluate(() =>
          [...document.querySelectorAll("button, a[href], select, summary")]
            .filter((b) => b.getClientRects().length)
            .map((b) => getComputedStyle(b).webkitTapHighlightColor),
        );
        assert(tap.length > 0, "a control is drawn");
        for (const c of tap)
          assert(/rgba\(0, 0, 0, 0\)|transparent/.test(c), `tap highlight is transparent (${c})`);
      }
      await responds('.need-actions .btn, #new-ticket-fab', "button");
      await responds('.ticket.card[data-id="ticket-4"]', "ticket card");
      await responds("#board-mode", "tab");
      await responds("#board-header #link-pill", "connection chip");

      // Strict 44 px presses (height and width) and 320-wide fit on Inbox, Board and a ticket (T-1925).
      const auditPhone = async (where, width, height) => {
        await page.setViewportSize({ width, height });
        await page.waitForTimeout(60);
        const res = await page.evaluate(() => {
          const small = [
            ...document.querySelectorAll(
              "button, a[href], input:not([type=hidden]), textarea, select, summary",
            ),
          ]
            .filter((n) => {
              if (!n.getClientRects().length || getComputedStyle(n).visibility === "hidden") return false;
              const r = n.getBoundingClientRect();
              return r.height < 44 || r.width < 44;
            })
            .map((n) => {
              const r = n.getBoundingClientRect();
              return `${n.id || n.className || n.tagName}(${Math.round(r.width * 10) / 10}x${Math.round(r.height * 10) / 10})`;
            });
          return {
            small,
            scrollWidth: document.documentElement.scrollWidth,
            innerWidth,
          };
        });
        assert.deepEqual(res.small, [], `${where} at ${width}x${height}: every control >= 44 px`);
        assert(
          res.scrollWidth <= res.innerWidth,
          `${where} at ${width}x${height}: no sideways scroll (${res.scrollWidth} > ${res.innerWidth})`,
        );
      };
      // One density on phones: toggling density leaves phone card title size unchanged.
      const phoneTitlePx = () =>
        page.locator('.ticket.card[data-id="ticket-4"] .ticket-title').evaluate((n) => parseFloat(getComputedStyle(n).fontSize));
      const compactPx = await phoneTitlePx();
      assert(compactPx >= 17, `phone card title uses larger type (${compactPx}px)`);
      await page.evaluate(() => { document.documentElement.dataset.density = "comfortable"; });
      assert.equal(await phoneTitlePx(), compactPx, "one density on phones");
      await page.evaluate(() => { document.documentElement.dataset.density = "compact"; });

      for (const [w, h] of [[viewport.width, viewport.height], [393, 851], [320, 568]]) {
        await mode("agents");
        await auditPhone("Inbox", w, h);
        await mode("board");
        await auditPhone("Board", w, h);
      }
      await mode("agents");
      await select(2);
      for (const [w, h] of [[viewport.width, viewport.height], [393, 851], [320, 568]]) {
        await auditPhone("Ticket", w, h);
      }
      await responds("#attach", "composer chip");
      await responds("#line-open, #card-line", "ticket line press");
      // Hebrew reads right, mixed English paragraphs keep LTR order, and inline code stays isolated left-to-right.
      const bidi = await page.evaluate(() => {
        const probe = document.createElement("div");
        probe.className = "markdown";
        probe.setAttribute("dir", "auto");
        probe.innerHTML = "<p>תתקן את הרמזים של <code>--help</code> ותבדוק.</p><p>Done, and the goldens are reminted.</p>";
        document.body.append(probe);
        const [p1, p2] = probe.querySelectorAll("p");
        const c = probe.querySelector("code");
        const attachBeforeZ = Number(getComputedStyle(document.querySelector("#attach"), "::before").zIndex);
        const out = {
          rootDir: getComputedStyle(probe).direction,
          pBidi: getComputedStyle(p1).unicodeBidi,
          p2Align: getComputedStyle(p2).textAlign,
          codeDir: getComputedStyle(c).direction,
          codeBidi: getComputedStyle(c).unicodeBidi,
          attachBeforeZ,
        };
        probe.remove();
        return out;
      });
      assert.deepEqual(bidi, { rootDir: "rtl", pBidi: "plaintext", p2Align: "start", codeDir: "ltr", codeBidi: "isolate", attachBeforeZ: -1 });
      await page.setViewportSize(viewport);
      await overview();

      // Slice 2 (T-1939): Phone Inbox sentence heading, raised needs-you surface
      // without coloured edges, unified KEY · COLUMN · TAG line, "N hands" and
      // single-hand kind labels, Hebrew RTL title alignment, and Stopped Resume.
      const savedInbox = await page.evaluate(() => ({
        tickets: structuredClone(fixture.tickets),
        features: [...fixture.features],
        resumes: [...fixture.resumes],
      }));
      await page.evaluate(() => {
        if (!fixture.features.includes("resume")) fixture.features.push("resume");
        fixture.resumes.length = 0;
        window.s2BaseSnapshot = fixture.snapshot;
        fixture.snapshot = () => ({
          ...window.s2BaseSnapshot.call(fixture),
          columns: ["TODO", "IN PROGRESS", "REVIEW", "CROWN WORK", "DONE"],
        });
        const now = Date.now();
        fixture.tickets = [
          {
            id: "t12",
            key: "T-12",
            title: "Add a --version flag",
            column: "TODO",
            tags: [{ group: 1, name: "FEATURE", tint: 6 }],
            agent: { session: "s-t12", provider: "claude", state: "idle", since: now - 120000, promptable: true },
            hand: { reason: "Should --version print the commit too?", more: 2 },
            person_hands: [
              { id: "h1", kind: "decision", waits: true },
              { id: "h2", kind: "decision", waits: true },
              { id: "h5", kind: "plain", waits: true },
            ],
          },
          {
            id: "t11",
            key: "T-11",
            title: "Publish the docs package",
            column: "IN PROGRESS",
            tags: [{ group: 1, name: "CHANGE", tint: 5 }],
            agent: { session: "s-t11", provider: "codex", state: "idle", since: now - 180000, promptable: true },
            hand: { reason: "Sign in to npm on your computer", more: 0 },
            person_hands: [{ id: "h3", kind: "step", waits: true }],
          },
          {
            id: "t2",
            key: "T-2",
            title: "Run this board",
            column: "CROWN WORK",
            crown: true,
            tags: [],
            agent: { session: "s-t2", provider: "claude", state: "idle", since: now - 240000, promptable: true },
            hand: { reason: "Add a tag: QA", more: 0 },
            person_hands: [{ id: "h4", kind: "proposal", setup: true, waits: true }],
          },
          {
            id: "t5",
            key: "T-5",
            title: "Bump the minimum Rust version",
            column: "IN PROGRESS",
            tags: [{ group: 1, name: "MAINTENANCE", tint: 3 }],
            agent: {
              session: "s-t5",
              provider: "claude",
              state: "needs attention",
              since: now - 60000,
              promptable: true,
              permission: {
                request: "perm-t5",
                tool: "Bash",
                input: { command: "cargo update -p syn --precise 2.0.87" },
                expires_at: now + 600000,
              },
            },
          },
          {
            id: "t9",
            key: "T-9",
            title: "Export the stats table as CSV",
            column: "IN PROGRESS",
            tags: [{ group: 1, name: "BUG", tint: 0 }],
            agent: { session: "s-t9", provider: "claude", state: "working", since: now - 300000, doing: "Running the tests", promptable: true },
          },
          {
            id: "t7",
            key: "T-7",
            title: "סוגריים הפוכים במקלדת עברית",
            column: "REVIEW",
            tags: [{ group: 1, name: "BUG", tint: 0 }],
            agent: null,
            stopped: { session: "s-t7", provider: "claude", state: "exited", promptable: false, since: now - 1500000, exit: { reason: "crashed", at: now - 1500000 } },
          },
          {
            id: "t8",
            key: "T-8",
            title: "Keep quiet idle row",
            column: "REVIEW",
            tags: [{ group: 1, name: "CHANGE", tint: 5 }],
            agent: { session: "s-t8", provider: "claude", state: "idle", since: now - 600000, promptable: true },
          },
          {
            id: "t14",
            key: "T-14",
            title: "Write the release notes",
            column: "TODO",
            tags: [{ group: 1, name: "CHANGE", tint: 5 }],
            agent: null,
            created: now - 300000,
          },
        ];
        fixture.channel().close();
      });
      await until(page, () => document.querySelector(".inbox-sentence")?.textContent === "Four things need you");
      for (const [w, h] of [[393, 851], [320, 568]]) {
        await auditPhone("Inbox slice 2 full", w, h);
        const s2 = await page.evaluate(() => {
          const brief = document.querySelector("#tickets .inbox-brief");
          const s1 = getComputedStyle(document.documentElement).getPropertyValue("--s1").trim();
          const probe = document.createElement("div");
          probe.style.background = s1;
          document.body.append(probe);
          const s1Rgb = getComputedStyle(probe).backgroundColor;
          probe.remove();
          const needs = [...brief.querySelectorAll(":scope > .need")];
          const groups = [...document.querySelectorAll("#tickets .group .group-label > span:first-child")].map((n) => n.textContent);
          const countRects = [...document.querySelectorAll("#tickets .group .group-count")].map((n) => {
            const r = n.getBoundingClientRect();
            return [Math.round(r.width), Math.round(r.height)];
          });
          const cardOf = (id) => document.querySelector(`.ticket[data-id="${id}"]`)?.closest(".need") || document.querySelector(`.ticket[data-id="${id}"]`);
          const metaOf = (id) => cardOf(id)?.querySelector(".ticket-meta")?.textContent;
          const kindOf = (id) => cardOf(id)?.querySelector(".card-kind")?.textContent || "";
          const t12Title = document.querySelector('.ticket[data-id="t12"] .ticket-title').getBoundingClientRect();
          const t12Kind = document.querySelector('.ticket[data-id="t12"] .card-kind.card-hand-more').getBoundingClientRect();
          const t5Acts = cardOf("t5").querySelector(".need-actions").getBoundingClientRect();
          const t5Meta = cardOf("t5").querySelector(".need-meta").getBoundingClientRect();
          const t7Acts = cardOf("t7").querySelector(".need-actions").getBoundingClientRect();
          const t7Meta = cardOf("t7").querySelector(".need-meta").getBoundingClientRect();
          const textBox = (id) => {
            const title = document.querySelector(`.ticket[data-id="${id}"] .ticket-title`);
            const box = title.getBoundingClientRect();
            const range = document.createRange();
            range.selectNodeContents(title.lastChild);
            const tr = range.getBoundingClientRect();
            return { dir: getComputedStyle(title).direction, leftGap: tr.left - box.left, rightGap: box.right - tr.right };
          };
          return {
            toolsH: Math.round(document.querySelector("#work-list .list-tools").getBoundingClientRect().height),
            needsGroupLabels: [...document.querySelectorAll("#tickets .group-label")].filter((n) => /needs you/i.test(n.textContent)).length,
            briefBgMatchesS1: getComputedStyle(brief).backgroundColor === s1Rgb,
            briefRadius: getComputedStyle(brief).borderRadius,
            needAfters: needs.map((n) => getComputedStyle(n, "::after").content),
            needBorders: needs.map((n) => Math.round(parseFloat(getComputedStyle(n).borderTopWidth))),
            tagBefores: [...document.querySelectorAll("#tickets .tag")].map((t) => getComputedStyle(t, "::before").content),
            groups,
            countRects,
            kinds: [kindOf("t12"), kindOf("t11"), kindOf("t2"), kindOf("t5")],
            t12KindBesideTitle: t12Kind.top < t12Title.bottom && t12Kind.left >= t12Title.right - 2,
            metas: [metaOf("t12"), metaOf("t11"), metaOf("t2"), metaOf("t5"), metaOf("t9"), metaOf("t7"), metaOf("t8"), metaOf("t14")],
            t2CornerMeta: document.querySelector('.ticket[data-id="t2"] .card-corner .ticket-meta') !== null,
            t5Line: cardOf("t5").querySelector(".need-line").textContent,
            t5MetaBelowActions: t5Meta.top >= t5Acts.bottom - 1,
            t7MetaBelowActions: t7Meta.top >= t7Acts.bottom - 1,
            t7FreshCount: cardOf("t7").querySelectorAll(".fresh-agent").length,
            t7ResumeGrow: getComputedStyle(cardOf("t7").querySelector(".resume-agent")).flexGrow,
            t8Sub: cardOf("t8").querySelector(".inbox-sub")?.textContent,
            t14Sub: cardOf("t14").querySelector(".inbox-sub")?.textContent,
            t14SubBelowTitle:
              cardOf("t14").querySelector(".inbox-sub").getBoundingClientRect().top >=
              cardOf("t14").querySelector(".ticket-title").getBoundingClientRect().bottom - 1,
            t7AgeCount: cardOf("t7").querySelectorAll(".card-age").length,
            hebrew: textBox("t7"),
            english: textBox("t9"),
          };
        });
        assert.equal(s2.toolsH, 0, `${w}x${h}: list-tools collapses when live single-host`);
        assert.equal(s2.needsGroupLabels, 0, `${w}x${h}: sentence replaces Needs you group label`);
        assert(s2.briefBgMatchesS1 && s2.briefRadius === "22px", `${w}x${h}: raised needs-you surface`);
        assert.deepEqual(s2.needAfters, ["none", "none", "none", "none"], `${w}x${h}: no coloured edge on needs-you cards`);
        assert.deepEqual(s2.needBorders, [0, 1, 1, 1], `${w}x${h}: hairline divider only between stacked needs-you cards`);
        assert(s2.tagBefores.every((c) => c === "none"), `${w}x${h}: no tag colour dot on phone Inbox`);
        assert.deepEqual(s2.groups, ["Working", "Stopped", "Idle", "Recently created"]);
        assert(s2.countRects.every(([cw, ch]) => cw <= 1 && ch <= 1), `${w}x${h}: group counts hidden visually`);
        assert.deepEqual(s2.kinds, ["3 hands", "Step", "Setup change", ""]);
        assert(s2.t12KindBesideTitle, `${w}x${h}: "3 hands" stays on row 1 beside title`);
        assert.deepEqual(s2.metas, [
          "T-12·TODO·FEATURE",
          "T-11·IN PROGRESS·CHANGE",
          "T-2·CROWN WORK",
          "T-5·IN PROGRESS·MAINTENANCE",
          "T-9·IN PROGRESS·BUG",
          "T-7·REVIEW·BUG",
          "T-8·REVIEW·CHANGE",
          "T-14·TODO·CHANGE",
        ]);
        assert.equal(s2.t2CornerMeta, false, `${w}x${h}: untagged card puts key and column in bottom meta, never corner`);
        assert.equal(s2.t5Line, "Permission · wants to use Bash");
        assert(s2.t5MetaBelowActions && s2.t7MetaBelowActions, `${w}x${h}: rich card meta sits below actions`);
        assert.equal(s2.t7FreshCount, 0, `${w}x${h}: Stopped Inbox card shows Resume alone`);
        assert.equal(s2.t7ResumeGrow, "0", `${w}x${h}: Stopped Resume pill is sized to its label`);
        assert.equal(s2.t8Sub, "Idle");
        assert.equal(s2.t14Sub, "No agent yet");
        assert(s2.t14SubBelowTitle, `${w}x${h}: quiet subtitle sits on row 2 below title`);
        assert.equal(s2.t7AgeCount, 0, `${w}x${h}: Stopped card omits duplicate corner age above stoppedWhen`);
        assert(s2.hebrew.dir === "rtl" && s2.hebrew.rightGap <= 4, `${w}x${h}: Hebrew title reads right (${JSON.stringify(s2.hebrew)})`);
        assert(s2.english.dir === "ltr" && s2.english.leftGap <= 4, `${w}x${h}: English neighbour reads left (${JSON.stringify(s2.english)})`);
        await page.evaluate(() => { document.querySelector("#tickets").scrollTop = 0; });
        assert.deepEqual(
          await hitIssues(['.ticket[data-id="t12"]', '.ticket[data-id="t11"]', '.ticket[data-id="t2"]']),
          [],
          `${w}x${h}: top Phone Inbox cards >= 44x44 and hit-owned`,
        );
        await page.locator('.need:has(.ticket[data-id="t5"])').scrollIntoViewIfNeeded();
        assert.deepEqual(
          await hitIssues(['.ticket[data-id="t5"]', '.need:has(.ticket[data-id="t5"]) .need-actions .btn']),
          [],
          `${w}x${h}: permission Phone Inbox card and buttons >= 44x44 and hit-owned`,
        );
        await page.locator(".need.stopped").scrollIntoViewIfNeeded();
        assert.deepEqual(
          await hitIssues(['.ticket[data-id="t7"]', '.need.stopped .resume-agent']),
          [],
          `${w}x${h}: Stopped Phone Inbox card and Resume >= 44x44 and hit-owned`,
        );
        await page.locator('.ticket[data-id="t14"]').scrollIntoViewIfNeeded();
        assert.deepEqual(
          await hitIssues(['.ticket[data-id="t14"]']),
          [],
          `${w}x${h}: bottom Phone Inbox card >= 44x44 and hit-owned`,
        );
        await page.evaluate(() => { document.querySelector("#tickets").scrollTop = 0; });
      }
      // Resume on the Stopped Inbox card sends resume for that session.
      await page.waitForTimeout(510);
      await page.locator('.need.stopped:has(.ticket[data-id="t7"]) .resume-agent').click();
      await until(page, () => fixture.resumes.length === 1);
      assert.deepEqual(await page.evaluate(() => fixture.resumes[0]), { op: "resume", ticket: "t7", session: "s-t7" });
      // Singular ("One thing needs you") and zero/empty ("Nothing needs you") neighbours.
      await page.evaluate(() => {
        fixture.tickets = [fixture.tickets[1], fixture.tickets[4]];
        fixture.update();
      });
      await until(page, () => document.querySelector(".inbox-sentence")?.textContent === "One thing needs you");
      assert.equal(
        await page.locator("#tickets .inbox-brief > .need").evaluate((n) => Math.round(parseFloat(getComputedStyle(n).borderTopWidth))),
        0,
        "single needs-you card has no top divider",
      );
      await page.evaluate(() => {
        fixture.tickets = [fixture.tickets[1]];
        fixture.update();
      });
      await until(page, () => document.querySelector(".inbox-sentence")?.textContent === "Nothing needs you");
      assert.equal(await page.locator("#tickets .inbox-brief").count(), 0);
      await page.evaluate(() => {
        fixture.tickets = [{ id: "old", key: "T-1", title: "Older idle", column: "DONE", agent: { session: "s-old", provider: "claude", state: "idle", since: Date.now() - 7200000, promptable: true } }];
        fixture.update();
      });
      await until(page, () => /Nothing in the last hour/.test(document.querySelector("#tickets")?.textContent || ""));
      assert.equal(await page.locator(".inbox-sentence").textContent(), "Nothing needs you");
      for (const [w, h] of [[393, 851], [320, 568]]) await auditPhone("Inbox slice 2 empty", w, h);

      // Astra review regressions (B1 repeat taps across reflow/quick receipt,
      // B2 held press on rich-card metadata and replaced stopped session,
      // B3 full tool-name and logged_out wrapping, B4 hidden search / omitted /
      // cached board all-clear) using real touch events and recorded requests.
      const touchCtx = await browser.newContext({
        viewport: { width: 393, height: 851 },
        hasTouch: true,
        colorScheme: "dark",
        reducedMotion: "reduce",
        serviceWorkers: "block",
      });
      const reviewFailures = [];
      const sub = async (label, fn) => {
        try {
          if (tp && (await tp.locator("#back").isVisible())) {
            await tp.locator("#back").click();
            await tp.locator("#list-title").waitFor();
          }
          if (tp && (await tp.locator("#shell").getAttribute("data-mode")) !== "agents") await pressMode(tp, "agents");
          if (tp) {
            await tp.evaluate(() => {
              fixture.store?.dismissToast();
              fixture.tickets = [];
              fixture.update();
            });
          }
          await fn();
        } catch (err) {
          reviewFailures.push(`${label}: ${err.message}`);
        }
      };
      let tp;
      try {
        await touchCtx.addInitScript(fixture);
        await touchCtx.addInitScript(() => {
          fixture.features.push("resume", "ticket_detail", "hand_decision_v1", "hand_answers_v2", "transcript", "lower_hand_by_id");
          const base = fixture.snapshot.bind(fixture);
          fixture.snapshot = () => ({
            ...base(),
            omitted: fixture.omitted,
            columns: ["TODO", "IN PROGRESS", "REVIEW", "DONE"],
            allowed_tags: [
              { group: 1, name: "IMPROVEMENT", tint: 0 },
              { group: 3, name: "REMOTE CONTROL", tint: 2 },
            ],
          });
        });
        await touchCtx.route("**/pkg/mesimon_web.js", (route) =>
          route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
        );
        tp = await touchCtx.newPage();
        tp.setDefaultTimeout(6000);
        await tp.goto(origin);
        await until(tp, () => !document.querySelector("#pair").disabled);
        await tp.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
        await tp.getByRole("button", { name: "Connect", exact: true }).click();
        await tp.locator('.ticket[data-id="ticket-0"]').waitFor();
        const settleTouch = () =>
          tp.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 60)))));
        const splitTouch = async (pt, detachedFallback = false) => {
          const cdp = engineName === "chromium" ? await touchCtx.newCDPSession(tp) : null;
          if (cdp) {
            await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: pt.x, y: pt.y }] });
            return async () => {
              await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
              await cdp.detach();
              await settleTouch();
            };
          }
          if (!detachedFallback) {
            await tp.mouse.move(pt.x, pt.y);
            await tp.mouse.down();
            return async () => {
              await tp.mouse.up();
              await settleTouch();
            };
          }
          await tp.evaluate(({ x, y }) => {
            const el = document.elementFromPoint(x, y);
            el?.dispatchEvent(new PointerEvent("pointerdown", {
              bubbles: true, cancelable: true, composed: true, pointerId: 1, pointerType: "touch", isPrimary: true, clientX: x, clientY: y,
            }));
          }, pt);
          return async () => {
            await tp.evaluate(({ x, y }) => {
              const el = document.elementFromPoint(x, y);
              el?.dispatchEvent(new PointerEvent("pointerup", {
                bubbles: true, cancelable: true, composed: true, pointerId: 1, pointerType: "touch", isPrimary: true, clientX: x, clientY: y,
              }));
              el?.dispatchEvent(new MouseEvent("click", {
                bubbles: true, cancelable: true, composed: true, detail: 1, clientX: x, clientY: y,
              }));
            }, pt);
            await settleTouch();
          };
        };

        // B1(a): six recent crashes B, A, C, D, E, F with no Working cards; A has a
        // 3-line title and two long tags. Double-tap A's Resume across reflow at 393 and 320.
        for (const [w, h, gapMs, useFixedPt] of [[393, 851, 150, true], [320, 568, 115, false]]) {
          await sub(`B1a_${w}`, async () => {
            const idA = `A_${w}`, idB = `B_${w}`;
            await tp.setViewportSize({ width: w, height: h });
            await tp.evaluate(([idA, idB, w]) => {
              const now = Date.now();
              fixture.resumes.length = 0;
              fixture.omitted = 0;
              const crash = (id, key, title, tags = []) => ({
                id,
                key,
                title,
                column: "TODO",
                tags,
                agent: null,
                stopped: {
                  session: `s${id}`,
                  provider: "claude",
                  state: "exited",
                  promptable: false,
                  since: now - 300000,
                  exit: { reason: "crashed", at: now - 300000 },
                },
              });
              fixture.tickets = [
                crash(idB, "T-B", "Short crash B"),
                crash(
                  idA,
                  "T-A",
                  "Restore crashed session layout stability when Working appears above Stopped on narrow phones",
                  [{ group: 1, name: "IMPROVEMENT", tint: 0 }, { group: 3, name: "REMOTE CONTROL", tint: 2 }],
                ),
                crash(`C_${w}`, "T-C", "Crash C"),
                crash(`D_${w}`, "T-D", "Crash D"),
                crash(`E_${w}`, "T-E", "Crash E"),
                crash(`F_${w}`, "T-F", "Crash F"),
              ];
              document.querySelector("#tickets").scrollTop = 0;
              fixture.update();
            }, [idA, idB, w]);
            const resumeA = tp.locator(`.need.stopped:has(.ticket[data-id="${idA}"]) .resume-agent`);
            await resumeA.waitFor();
            await tp.waitForTimeout(520);
            if (w === 320) await tp.evaluate(() => { document.querySelector("#tickets").scrollTop = 80; });
            await settleTouch();
            const box = await resumeA.boundingBox();
            const pt = useFixedPt && box.x <= 126 && 126 <= box.x + box.width && box.y <= 433 && 433 <= box.y + box.height
              ? { x: 126, y: 433 }
              : { x: Math.round(box.x + box.width / 2), y: Math.round(box.y + box.height / 2) };
            await tp.touchscreen.tap(pt.x, pt.y);
            await tp.waitForTimeout(gapMs);
            await tp.touchscreen.tap(pt.x, pt.y);
            await settleTouch();
            assert.equal(await tp.locator("#back").isVisible(), false, `${w}: repeat tap across reflow must not open shifted neighbour`);
            assert.deepEqual(
              await tp.evaluate(() => fixture.resumes),
              [{ op: "resume", ticket: idA, session: `s${idA}` }],
              `second tap at (${pt.x},${pt.y}) after ${gapMs}ms must not resume B`,
            );
            // Deliberate later tap neighbour: after the repeat window, tapping B's Resume works.
            await tp.waitForTimeout(520);
            const resumeB = tp.locator(`.need.stopped:has(.ticket[data-id="${idB}"]) .resume-agent`);
            await resumeB.scrollIntoViewIfNeeded();
            const boxB = await resumeB.boundingBox();
            await tp.touchscreen.tap(boxB.x + boxB.width / 2, boxB.y + boxB.height / 2);
            await until(tp, () => fixture.resumes.length === 2);
            assert.deepEqual(
              await tp.evaluate(() => fixture.resumes),
              [
                { op: "resume", ticket: idA, session: `s${idA}` },
                { op: "resume", ticket: idB, session: `s${idB}` },
              ],
            );
          });
        }

        // B1(b): at 320, two stacked single-choice cards and two stacked Bash permission cards.
        await sub("B1b_dialog_320", async () => {
          await tp.setViewportSize({ width: 320, height: 568 });
          await tp.evaluate(() => {
            fixture.requests.length = 0;
            const askCard = (id, key, req) => ({
              id,
              key,
              title: `Choice ${id}`,
              column: "IN PROGRESS",
              agent: {
                session: `s-${id}`,
                provider: "claude",
                state: "needs attention",
                promptable: true,
                dialog: {
                  request: req,
                  kind: "questions",
                  questions: [{ question: "Pick?", header: "Pick", multiSelect: false, options: [{ label: "Yes" }, { label: "No" }] }],
                },
              },
            });
            fixture.tickets = [askCard("q1", "T-Q1", "req-q1"), askCard("q2", "T-Q2", "req-q2")];
            document.querySelector("#tickets").scrollTop = 0;
            fixture.update();
          });
          const yes1 = tp.locator('.need:has(.ticket[data-id="q1"]) .option', { hasText: "Yes" });
          await yes1.waitFor();
          await tp.waitForTimeout(520);
          await settleTouch();
          const box = await yes1.boundingBox();
          const pt = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
          await tp.touchscreen.tap(pt.x, pt.y);
          await tp.evaluate(() => {
            fixture.tickets = fixture.tickets.filter((t) => t.id !== "q1");
            fixture.update();
          });
          await tp.waitForTimeout(120);
          await tp.touchscreen.tap(pt.x, pt.y);
          await settleTouch();
          assert.deepEqual(
            await tp.evaluate(() => fixture.requests.filter((r) => r.op === "dialog")),
            [{ op: "dialog", ticket: "q1", session: "s-q1", request: "req-q1", response: { answer: "choice", index: 0 } }],
          );
          // Valid neighbour: deliberate tap after repeat window answers q2.
          await tp.waitForTimeout(520);
          await tp.touchscreen.tap(pt.x, pt.y);
          await until(tp, () => fixture.requests.filter((r) => r.op === "dialog").length === 2);
          assert.equal(await tp.evaluate(() => fixture.requests.filter((r) => r.op === "dialog")[1].ticket), "q2");
        });

        await sub("B1b_perm_320", async () => {
          await tp.setViewportSize({ width: 320, height: 568 });
          await tp.evaluate(() => {
            fixture.requests.length = 0;
            const permCard = (id, key, req) => ({
              id,
              key,
              title: `Allow ${id}`,
              column: "IN PROGRESS",
              agent: {
                session: `s-${id}`,
                provider: "claude",
                state: "needs attention",
                promptable: true,
                permission: { request: req, tool: "Bash", input: { command: "echo OK" }, expires_at: Date.now() + 600000 },
              },
            });
            fixture.tickets = [permCard("p1", "T-P1", "req-p1"), permCard("p2", "T-P2", "req-p2")];
            document.querySelector("#tickets").scrollTop = 0;
            fixture.update();
          });
          const allow1 = tp.locator('.need:has(.ticket[data-id="p1"])').getByRole("button", { name: "Approve once", exact: true });
          await allow1.waitFor();
          await tp.waitForTimeout(520);
          await settleTouch();
          const box = await allow1.boundingBox();
          const pt = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
          await tp.touchscreen.tap(pt.x, pt.y);
          await tp.evaluate(() => {
            fixture.tickets = fixture.tickets.filter((t) => t.id !== "p1");
            fixture.update();
          });
          await tp.waitForTimeout(120);
          await tp.touchscreen.tap(pt.x, pt.y);
          await settleTouch();
          assert.deepEqual(
            await tp.evaluate(() => fixture.requests.filter((r) => r.op === "permission")),
            [{ op: "permission", ticket: "p1", session: "s-p1", request: "req-p1", decision: "allow" }],
          );
          await tp.waitForTimeout(520);
          await tp.touchscreen.tap(pt.x, pt.y);
          await until(tp, () => fixture.requests.filter((r) => r.op === "permission").length === 2);
          assert.equal(await tp.evaluate(() => fixture.requests.filter((r) => r.op === "permission")[1].ticket), "p2");
        });

        // B1(c): quick receipt with the same card still present sends no duplicate for that id.
        await sub("B1c_same_card_receipt", async () => {
          await tp.setViewportSize({ width: 393, height: 851 });
          await tp.evaluate(() => {
            fixture.requests.length = 0;
            fixture.tickets = [
              {
                id: "p-same",
                key: "T-PS",
                title: "Same permission card",
                column: "IN PROGRESS",
                agent: {
                  session: "s-ps",
                  provider: "claude",
                  state: "needs attention",
                  promptable: true,
                  permission: { request: "req-same", tool: "Bash", input: { command: "echo OK" }, expires_at: Date.now() + 600000 },
                },
              },
            ];
            document.querySelector("#tickets").scrollTop = 0;
            fixture.update();
          });
          const allow = tp.locator('.need:has(.ticket[data-id="p-same"])').getByRole("button", { name: "Approve once", exact: true });
          await allow.waitFor();
          await tp.waitForTimeout(520);
          await settleTouch();
          const box = await allow.boundingBox();
          const pt = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
          await tp.touchscreen.tap(pt.x, pt.y);
          await until(tp, () => !!document.querySelector(".need-delivery")?.textContent.trim());
          await tp.waitForTimeout(120);
          await tp.touchscreen.tap(pt.x, pt.y);
          await settleTouch();
          assert.equal(
            await tp.evaluate(() => fixture.requests.filter((r) => r.op === "permission" && r.request === "req-same").length),
            1,
            "quick receipt on same permission card sends no duplicate",
          );
          // Even after the repeat window, an already-delivered permission request id stays answered until replaced.
          await tp.waitForTimeout(520);
          await tp.touchscreen.tap(pt.x, pt.y);
          await settleTouch();
          assert.equal(
            await tp.evaluate(() => fixture.requests.filter((r) => r.op === "permission" && r.request === "req-same").length),
            1,
            "delivered permission request id does not send a second allow",
          );
          // Valid neighbour: when a new permission request id arrives on the card, tapping Approve once sends it.
          await tp.evaluate(() => {
            fixture.tickets[0].agent.permission = { request: "req-next", tool: "Bash", input: { command: "echo NEXT" }, expires_at: Date.now() + 600000 };
            fixture.update();
          });
          await until(tp, () => document.querySelector(".need-code")?.textContent.includes("echo NEXT"));
          await tp.waitForTimeout(510);
          await tp.touchscreen.tap(pt.x, pt.y);
          await until(tp, () => fixture.requests.some((r) => r.op === "permission" && r.request === "req-next"));
        });

        // B2(a): touch down at centre of alpha's bottom metadata, remove alpha, release without moving.
        for (const kind of ["perm", "stop"]) {
          await sub(`B2a_${kind}`, async () => {
            await tp.waitForTimeout(520);
            await tp.setViewportSize({ width: 393, height: 851 });
            if (await tp.locator("#back").isVisible()) {
              await tp.locator("#back").click();
              await tp.locator("#list-title").waitFor();
            }
            await tp.evaluate((kind) => {
              const now = Date.now();
              const card = (id, key, title) =>
                kind === "perm"
                  ? {
                      id,
                      key,
                      title,
                      column: "IN PROGRESS",
                      tags: [{ group: 1, name: "IMPROVEMENT", tint: 0 }],
                      agent: {
                        session: `s-${id}`,
                        provider: "claude",
                        state: "needs attention",
                        promptable: true,
                        permission: { request: `r-${id}`, tool: "Bash", input: { command: "echo OK" }, expires_at: now + 600000 },
                      },
                    }
                  : {
                      id,
                      key,
                      title,
                      column: "IN PROGRESS",
                      tags: [{ group: 1, name: "IMPROVEMENT", tint: 0 }],
                      agent: null,
                      stopped: {
                        session: `s-${id}`,
                        provider: "claude",
                        state: "exited",
                        promptable: false,
                        since: now - 120000,
                        exit: { reason: "crashed", at: now - 120000 },
                      },
                    };
              fixture.tickets = [card("alpha", "T-10", "Ticket alpha"), card("beta", "T-11", "Ticket beta")];
              document.querySelector("#tickets").scrollTop = 0;
              fixture.update();
            }, kind);
            const metaAlpha = tp.locator('.need:has(.ticket[data-id="alpha"]) .need-meta');
            await metaAlpha.waitFor();
            await settleTouch();
            const box = await metaAlpha.boundingBox();
            const pt = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
            const release = await splitTouch(pt, true);
            await tp.evaluate(() => {
              fixture.tickets = fixture.tickets.filter((t) => t.id !== "alpha");
              fixture.update();
            });
            await until(tp, () => !document.querySelector('.ticket[data-id="alpha"]'));
            await settleTouch();
            await release();
            assert.equal(await tp.locator("#back").isVisible(), false, `${kind}: releasing on shifted beta metadata must not open Ticket beta`);
            // Valid neighbour: a normal touch tap on beta's bottom metadata after 500 ms opens Ticket beta.
            await tp.waitForTimeout(510);
            const boxBeta = await tp.locator('.need:has(.ticket[data-id="beta"]) .need-meta').boundingBox();
            await tp.touchscreen.tap(boxBeta.x + boxBeta.width / 2, boxBeta.y + boxBeta.height / 2);
            await tp.locator("#back").waitFor({ state: "visible" });
            assert.match(await tp.locator("#selection").textContent(), /Ticket beta/);
            await tp.locator("#back").click();
            await tp.locator("#list-title").waitFor();
          });
        }

        // B2(b): press Resume for ticket 1 stopped on s1, replace stopped session with s2, release.
        await sub("B2b_resume_session_swap", async () => {
          await tp.setViewportSize({ width: 393, height: 851 });
          await tp.evaluate(() => {
            const now = Date.now();
            fixture.resumes.length = 0;
            fixture.tickets = [
              {
                id: "1",
                key: "T-1",
                title: "Stopped session swap",
                column: "TODO",
                agent: null,
                stopped: { session: "s1", provider: "claude", state: "exited", promptable: false, since: now - 60000, exit: { reason: "crashed", at: now - 60000 } },
              },
            ];
            document.querySelector("#tickets").scrollTop = 0;
            fixture.update();
          });
          const btn = tp.locator('.need.stopped:has(.ticket[data-id="1"]) .resume-agent');
          await btn.waitFor();
          await tp.waitForTimeout(520);
          await settleTouch();
          const box = await btn.boundingBox();
          const pt = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
          const release = await splitTouch(pt, false);
          await tp.evaluate(() => {
            fixture.tickets[0].stopped = { ...fixture.tickets[0].stopped, session: "s2" };
            fixture.update();
          });
          await settleTouch();
          await release();
          assert.deepEqual(await tp.evaluate(() => fixture.resumes), [], "held press on s1 must not resume replacement session s2");
          // Valid neighbour: fresh tap on s2's Resume sends resume(1, s2).
          await tp.waitForTimeout(520);
          await tp.touchscreen.tap(pt.x, pt.y);
          await until(tp, () => fixture.resumes.length === 1);
          assert.deepEqual(await tp.evaluate(() => fixture.resumes), [{ op: "resume", ticket: "1", session: "s2" }]);
        });

        // B3 + logged_out wrapping: long MCP tool names and fresh logged_out text stay whole at 320 and 393.
        await sub("B3_tool_and_logout_wrap", async () => {
          await tp.evaluate(() => {
            const now = Date.now();
            const perm = (id, key, tool) => ({
              id,
              key,
              title: `Tool ${id}`,
              column: "IN PROGRESS",
              agent: {
                session: `s-${id}`,
                provider: "claude",
                state: "needs attention",
                promptable: true,
                permission: { request: `r-${id}`, tool, input: { command: "echo OK" }, expires_at: now + 600000 },
              },
            });
            fixture.tickets = [
              perm("stg", "T-S", "mcp__remote__exec_staging"),
              perm("prd", "T-P", "mcp__remote__exec_production"),
              perm("bsh", "T-B", "Bash"),
              {
                id: "out",
                key: "T-O",
                title: "Logged out stop",
                column: "TODO",
                agent: null,
                stopped: { session: "s-out", provider: "claude", state: "exited", promptable: false, since: now - 30000, exit: { reason: "logged_out", at: now - 30000 } },
              },
            ];
            document.querySelector("#tickets").scrollTop = 0;
            fixture.update();
          });
          await tp.locator('.need:has(.ticket[data-id="out"]) .need-line').waitFor();
          for (const [w, h] of [[320, 568], [393, 851]]) {
            await tp.setViewportSize({ width: w, height: h });
            await settleTouch();
            const lines = await tp.evaluate(() =>
              ["stg", "prd", "bsh", "out"].map((id) => {
                const card = document.querySelector(`.ticket[data-id="${id}"]`).closest(".need");
                const line = card.querySelector(".need-line");
                const style = getComputedStyle(line);
                const approve = [...card.querySelectorAll(".need-actions button")].find((b) => b.textContent.trim() === "Approve once");
                return {
                  id,
                  text: line.textContent,
                  ws: style.whiteSpace,
                  clipped: line.scrollWidth > line.clientWidth + 1,
                  approveEnabled: approve ? !approve.disabled : null,
                };
              }),
            );
            for (const row of lines) {
              assert.notEqual(row.ws, "nowrap", `${w}x${h} ${row.id}: .need-line wraps instead of nowrap truncation`);
              assert.equal(row.clipped, false, `${w}x${h} ${row.id}: full line fits without horizontal clipping (${row.text})`);
            }
            assert.match(lines[0].text, /mcp__remote__exec_staging$/);
            assert.match(lines[1].text, /mcp__remote__exec_production$/);
            assert.equal(lines[2].text, "Permission · wants to use Bash");
            assert.equal(lines[2].approveEnabled, true);
            assert.match(lines[3].text, /log in at your terminal first, then Resume$/);
          }
        });

        // B4(a): search at 900x900, then narrow to 393x851 clears hidden Inbox search instead of claiming Nothing needs you.
        await sub("B4a_narrow_clears_hidden_search", async () => {
          await tp.setViewportSize({ width: 900, height: 900 });
          await tp.evaluate(() => {
            const now = Date.now();
            fixture.omitted = 0;
            fixture.tickets = [
              {
                id: "t1",
                key: "T-1",
                title: "Two open hands",
                column: "IN PROGRESS",
                agent: { session: "s1", provider: "claude", state: "idle", since: now - 60000, promptable: true },
                hand: { reason: "Pick option", more: 1 },
                person_hands: [{ id: "h1", kind: "decision", waits: true }, { id: "h2", kind: "step", waits: true }],
              },
              {
                id: "t2",
                key: "T-2",
                title: "Working worker",
                column: "IN PROGRESS",
                agent: { session: "s2", provider: "claude", state: "working", since: now - 60000, doing: "cargo test", promptable: true },
              },
            ];
            fixture.update();
          });
          await tp.locator("#search").waitFor({ state: "visible" });
          await tp.locator("#search").fill("T-2");
          assert.equal(await tp.locator('#tickets .ticket[data-id="t1"]').count(), 0, "900x900 search filters Inbox while field is shown");
          await tp.setViewportSize({ width: 393, height: 851 });
          await settleTouch();
          assert.equal(await tp.locator("#search").count(), 0);
          assert.equal(await tp.locator(".inbox-sentence").textContent(), "One thing needs you");
          assert.equal(await tp.locator('#tickets .ticket[data-id="t1"]').count(), 1);
          // Valid neighbour: phone Find keeps its own search input and filters there.
          await pressMode(tp, "find");
          await tp.locator("#search").fill("T-2");
          assert.equal(await tp.locator('#tickets .ticket[data-id="t1"]').count(), 0);
          assert.equal(await tp.locator('#tickets .ticket[data-id="t2"]').count(), 1);
          await pressMode(tp, "agents");
          assert.equal(await tp.locator(".inbox-sentence").textContent(), "One thing needs you");
        });

        // Round 2 #2 & Round 3 ("Yes, No, Yes resends a confirmed choice" & "same-spot repeat sends the same trust or choice twice"):
        // Single-choice "Pick?" Yes/No card stays on screen with {result:"delivery",status:"answered"}.
        // Tap Yes, then again at 120 ms, then again after +540 ms — only the first sends;
        // then tap No (sends once), then past 540 ms tap Yes again — Yes is remembered as confirmed and not resent.
        // Neighbour: with unconfirmed status "input_sent", a same-spot repeat at 120 ms is suppressed while a tap after 540 ms retries deliberately (T-567).
        await sub("R2_dialog_confirmed_choice_no_resend", async () => {
          await tp.setViewportSize({ width: 393, height: 851 });
          await tp.evaluate(() => {
            fixture.requests.length = 0;
            fixture.dialogReply = { result: "delivery", status: "answered" };
            fixture.tickets = [
              {
                id: "dq",
                key: "T-DQ",
                title: "Confirmed choice card",
                column: "IN PROGRESS",
                agent: {
                  session: "s-dq",
                  provider: "claude",
                  state: "needs attention",
                  promptable: true,
                  dialog: {
                    request: "req-dq-1",
                    kind: "questions",
                    questions: [{ question: "Pick?", header: "Pick", multiSelect: false, options: [{ label: "Yes" }, { label: "No" }] }],
                  },
                },
              },
            ];
            document.querySelector("#tickets").scrollTop = 0;
            fixture.update();
          });
          const yes = tp.locator('.need:has(.ticket[data-id="dq"]) .option', { hasText: "Yes" });
          const no = tp.locator('.need:has(.ticket[data-id="dq"]) .option', { hasText: "No" });
          await yes.waitFor();
          await tp.waitForTimeout(550);
          await settleTouch();
          const tapOpt = async (loc) => {
            const b = await loc.boundingBox();
            await tp.touchscreen.tap(b.x + b.width / 2, b.y + b.height / 2);
          };
          await tapOpt(yes);
          await tp.waitForTimeout(120);
          await tapOpt(yes);
          await tp.waitForTimeout(540);
          await tapOpt(yes);
          await settleTouch();
          assert.equal(
            await tp.evaluate(() => fixture.requests.filter((r) => r.op === "dialog").length),
            1,
            "answered single-choice dialog sends Yes only once across 120ms and +540ms taps",
          );
          // Picking a different choice ("No") sends, and tapping "Yes" again after "No" does NOT resend confirmed "Yes".
          await tapOpt(no);
          await until(tp, () => fixture.requests.filter((r) => r.op === "dialog").length === 2, undefined, 1500);
          await tp.waitForTimeout(540);
          await tapOpt(yes);
          await settleTouch();
          assert.deepEqual(
            await tp.evaluate(() => fixture.requests.filter((r) => r.op === "dialog").map((r) => r.response.index)),
            [0, 1],
            "Yes, No, Yes never resends the already-confirmed Yes",
          );
          // Unconfirmed ("input_sent") same-spot repeat at 120 ms sends once, while a different option or +540 ms retry sends.
          await tp.evaluate(() => {
            fixture.requests.length = 0;
            fixture.dialogReply = { result: "delivery", status: "input_sent" };
            fixture.tickets[0].agent.dialog = {
              request: "req-dq-2",
              kind: "questions",
              questions: [{ question: "Pick?", header: "Pick", multiSelect: false, options: [{ label: "Yes" }, { label: "No" }] }],
            };
            fixture.update();
          });
          await tp.waitForTimeout(550);
          await settleTouch();
          await tapOpt(yes);
          await tp.waitForTimeout(120);
          await tapOpt(yes);
          await settleTouch();
          assert.equal(
            await tp.evaluate(() => fixture.requests.filter((r) => r.op === "dialog").length),
            1,
            "same-spot repeat at 120ms on unconfirmed choice sends once",
          );
          await tp.waitForTimeout(440);
          await tapOpt(yes);
          await until(tp, () => fixture.requests.filter((r) => r.op === "dialog").length === 2, undefined, 1500);
          await tp.evaluate(() => { fixture.dialogReply = undefined; });
        });

        // Round 3 ("a same-spot repeat sends the same trust or choice twice"):
        // Same-spot repeat tap on Phone Inbox TrustAccept ("Yes, I trust this folder") at 120 ms sends once
        // under default input_sent (with deliberate retry past 500 ms allowed), and once confirmed ("answered")
        // never resends until a new trust request arrives.
        await sub("R3_same_spot_repeat_trust", async () => {
          await tp.setViewportSize({ width: 393, height: 851 });
          await tp.evaluate(() => {
            fixture.requests.length = 0;
            fixture.dialogReply = undefined;
            fixture.tickets = [
              {
                id: "tr",
                key: "T-TR",
                title: "Trust card repeat",
                column: "TODO",
                agent: {
                  session: "s-tr",
                  provider: "claude",
                  state: "needs attention",
                  promptable: false,
                  trust: { request: "req-tr-1", folder: "/srv/mesimon" },
                },
              },
            ];
            document.querySelector("#tickets").scrollTop = 0;
            fixture.update();
          });
          const trustBtn = tp.locator('.need:has(.ticket[data-id="tr"])').getByRole("button", { name: "Yes, I trust this folder", exact: true });
          await trustBtn.waitFor();
          await tp.waitForTimeout(550);
          await settleTouch();
          const box = await trustBtn.boundingBox();
          const pt = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
          await tp.touchscreen.tap(pt.x, pt.y);
          await tp.waitForTimeout(120);
          await tp.touchscreen.tap(pt.x, pt.y);
          await settleTouch();
          assert.equal(
            await tp.evaluate(() => fixture.requests.filter((r) => r.op === "dialog" && r.request === "req-tr-1").length),
            1,
            "same-spot repeat at 120ms on trust button sends once",
          );
          // Valid neighbour 1: deliberate retry past 500 ms on unconfirmed input_sent trust sends again.
          await tp.waitForTimeout(440);
          await tp.touchscreen.tap(pt.x, pt.y);
          await until(tp, () => fixture.requests.filter((r) => r.op === "dialog" && r.request === "req-tr-1").length === 2, undefined, 1500);
          // Confirmed trust ("answered") never resends at 120 ms or +540 ms, while neighbour req-tr-3 sends.
          await tp.evaluate(() => {
            fixture.requests.length = 0;
            fixture.dialogReply = { result: "delivery", status: "answered" };
            fixture.tickets[0].agent.trust = { request: "req-tr-2", folder: "/srv/mesimon" };
            fixture.update();
          });
          await tp.waitForTimeout(550);
          await settleTouch();
          const box2 = await trustBtn.boundingBox();
          const pt2 = { x: box2.x + box2.width / 2, y: box2.y + box2.height / 2 };
          await tp.touchscreen.tap(pt2.x, pt2.y);
          await tp.waitForTimeout(120);
          await tp.touchscreen.tap(pt2.x, pt2.y);
          await tp.waitForTimeout(540);
          const box3 = await trustBtn.boundingBox();
          await tp.touchscreen.tap(box3.x + box3.width / 2, box3.y + box3.height / 2);
          await settleTouch();
          assert.equal(
            await tp.evaluate(() => fixture.requests.filter((r) => r.op === "dialog" && r.request === "req-tr-2").length),
            1,
            "confirmed trust request never resends across 120ms and +540ms repeats",
          );
          await tp.evaluate(() => {
            fixture.tickets[0].agent.trust = { request: "req-tr-3", folder: "/srv/mesimon-next" };
            fixture.update();
          });
          await until(tp, () => document.querySelector(".need-code")?.textContent.includes("/srv/mesimon-next"));
          await tp.waitForTimeout(520);
          const box4 = await trustBtn.boundingBox();
          await tp.touchscreen.tap(box4.x + box4.width / 2, box4.y + box4.height / 2);
          await until(tp, () => fixture.requests.some((r) => r.op === "dialog" && r.request === "req-tr-3"), undefined, 1500);
          await tp.evaluate(() => { fixture.dialogReply = undefined; });
        });

        // Round 2 #3(c): #tickets > :is(.inbox-sentence + .group, .group:first-child) gives 4px top margin
        // to the leading group when .inbox-sentence is omitted, while the second group keeps 22px.
        await sub("R2_first_group_spacing_selector", async () => {
          await tp.setViewportSize({ width: 393, height: 851 });
          await tp.evaluate(() => {
            const now = Date.now();
            fixture.omitted = 1;
            fixture.tickets = [
              {
                id: "g1",
                key: "T-G1",
                title: "Working group first",
                column: "IN PROGRESS",
                agent: { session: "sg1", provider: "claude", state: "working", since: now - 60000, doing: "cargo test", promptable: true },
              },
              {
                id: "g2",
                key: "T-G2",
                title: "Idle group second",
                column: "IN PROGRESS",
                agent: { session: "sg2", provider: "claude", state: "idle", since: now - 60000, promptable: true },
              },
            ];
            fixture.update();
          });
          await until(tp, () => document.querySelectorAll("#tickets > .group").length === 2);
          const margins = await tp.evaluate(() =>
            [...document.querySelectorAll("#tickets > .group")].map((g) => getComputedStyle(g).marginTop),
          );
          assert.deepEqual(margins, ["4px", "22px"]);
          await tp.evaluate(() => {
            fixture.omitted = 0;
            fixture.update();
          });
          await until(tp, () => document.querySelector(".inbox-sentence")?.textContent === "Nothing needs you");
          const withSentence = await tp.evaluate(() =>
            [...document.querySelectorAll("#tickets > .group")].map((g) => getComputedStyle(g).marginTop),
          );
          assert.deepEqual(withSentence, ["4px", "22px"]);
        });

        // Round 2 #3(a): motion on, 320x568, six recent crashes B, A, C, D, E, F, with A's long title
        // and two long tags. Tap A's Resume, then B's Resume centre ~910 ms later while the wrapped
        // "Resuming the agent on …" status line is shown: B's Resume is not covered and sends.
        await sub("R2_motion_320_resume_toast_overlay", async () => {
          const motionCtx = await browser.newContext({
            viewport: { width: 320, height: 568 },
            hasTouch: true,
            colorScheme: "dark",
            reducedMotion: "no-preference",
            serviceWorkers: "block",
          });
          try {
            await motionCtx.addInitScript(fixture);
            await motionCtx.addInitScript(() => {
              fixture.features.push("resume", "archive");
              const base = fixture.snapshot.bind(fixture);
              fixture.snapshot = () => ({
                ...base(),
                columns: ["TODO", "IN PROGRESS", "REVIEW", "DONE"],
                allowed_tags: [
                  { group: 1, name: "IMPROVEMENT", tint: 0 },
                  { group: 3, name: "REMOTE CONTROL", tint: 2 },
                ],
              });
            });
            await motionCtx.route("**/pkg/mesimon_web.js", (route) =>
              route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
            );
            const mp = await motionCtx.newPage();
            mp.setDefaultTimeout(6000);
            await mp.goto(origin);
            await until(mp, () => !document.querySelector("#pair").disabled);
            await mp.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
            await mp.getByRole("button", { name: "Connect", exact: true }).click();
            await mp.locator('.ticket[data-id="ticket-0"]').waitFor();
            for (const [keyA, titleB] of [
              ["T-A-320", "Short crash B"],
              ["T-A", "Crashed worker on narrow phone B"],
            ]) {
              await mp.waitForTimeout(550);
              await mp.evaluate(([keyA, titleB]) => {
                const now = Date.now();
                fixture.resumes.length = 0;
                const crash = (id, key, title, tags = []) => ({
                  id,
                  key,
                  title,
                  column: "IN PROGRESS",
                  tags,
                  agent: null,
                  stopped: {
                    session: `s-${id}`,
                    provider: "claude",
                    state: "exited",
                    promptable: false,
                    since: now - 300000,
                    exit: { reason: "crashed", at: now - 300000 },
                  },
                });
                fixture.tickets = [
                  crash("B", "T-B", titleB),
                  crash(
                    "A",
                    keyA,
                    "Restore crashed session layout stability when Working appears above Stopped on narrow phones",
                    [{ group: 1, name: "IMPROVEMENT", tint: 0 }, { group: 3, name: "REMOTE CONTROL", tint: 2 }],
                  ),
                  crash("C", "T-C", "Crash C"),
                  crash("D", "T-D", "Crash D"),
                  crash("E", "T-E", "Crash E"),
                  crash("F", "T-F", "Crash F"),
                ];
                document.querySelector("#tickets").scrollTop = 0;
                fixture.update();
              }, [keyA, titleB]);
              const resumeA = mp.locator('.need.stopped:has(.ticket[data-id="A"]) .resume-agent');
              await resumeA.waitFor();
              await mp.waitForTimeout(510);
              const boxA = await resumeA.boundingBox();
              await mp.touchscreen.tap(boxA.x + boxA.width / 2, boxA.y + boxA.height / 2);
              await mp.waitForTimeout(910);
              const resumeB = mp.locator('.need.stopped:has(.ticket[data-id="B"]) .resume-agent');
              const boxB = await resumeB.boundingBox();
              const hitOk = await mp.evaluate(({ x, y }) => {
                const rb = document.querySelector('.need.stopped .ticket[data-id="B"]')?.closest(".need")?.querySelector(".resume-agent");
                const hit = document.elementFromPoint(x, y);
                return !!rb && rb.contains(hit);
              }, { x: boxB.x + boxB.width / 2, y: boxB.y + boxB.height / 2 });
              assert.equal(hitOk, true, `${keyA}: status toast must not cover B's Resume centre`);
              await mp.touchscreen.tap(boxB.x + boxB.width / 2, boxB.y + boxB.height / 2);
              await until(mp, () => fixture.resumes.length === 2, undefined, 1500);
              assert.deepEqual(
                await mp.evaluate(() => fixture.resumes.map((r) => r.ticket)),
                ["A", "B"],
              );
            }
            // Neighbour: an action toast (Archive -> Restore) on Phone Inbox still receives taps on #toast-action.
            await mp.waitForTimeout(2100);
            await mp.evaluate(() => {
              fixture.tickets.push({ id: "N", key: "T-N", title: "Archive neighbour", column: "TODO", created: Date.now() - 1000, agent: null });
              fixture.update();
            });
            const openN = mp.locator('#tickets .ticket[data-id="N"]');
            await openN.waitFor();
            await openN.scrollIntoViewIfNeeded();
            await openN.click();
            await mp.locator("#back").waitFor({ state: "visible" });
            if (await mp.locator("#card-line").isVisible()) {
              await mp.locator("#card-line").click();
              const cardSheet = mp.locator("#card-sheet");
              await cardSheet.getByRole("button", { name: "Archive", exact: true }).click();
              await mp.waitForTimeout(520);
              await cardSheet.getByRole("button", { name: "Archive ticket", exact: true }).click();
            } else {
              await mp.locator("#tab-details").click();
              await mp.locator("#details-archive").click();
              await mp.waitForTimeout(520);
              await mp.locator("#details-pane").getByRole("button", { name: "Archive ticket", exact: true }).click();
            }
            await until(mp, () => document.querySelector("#toast-action")?.textContent.trim() === "Restore");
            assert.equal(await mp.locator("#shell").getAttribute("data-detail"), "false");
            await mp.waitForTimeout(510);
            const restoreBox = await mp.locator("#toast-action").boundingBox();
            await mp.touchscreen.tap(restoreBox.x + restoreBox.width / 2, restoreBox.y + restoreBox.height / 2);
            await until(mp, () => document.querySelector("#toast")?.textContent.includes("Restored T-N"), undefined, 1500);
          } finally {
            await motionCtx.close();
          }
        });

        // B4(b): omitted:1 and cached boards never claim "Nothing needs you".
        await sub("B4b_omitted_and_cached", async () => {
          await tp.setViewportSize({ width: 393, height: 851 });
          await tp.evaluate(() => {
            const now = Date.now();
            fixture.omitted = 1;
            fixture.tickets = [
              {
                id: "t2",
                key: "T-2",
                title: "Working worker",
                column: "IN PROGRESS",
                agent: { session: "s2", provider: "claude", state: "working", since: now - 60000, doing: "cargo test", promptable: true },
              },
            ];
            fixture.update();
          });
          await until(tp, () => document.querySelector("#tickets #omitted")?.textContent.includes("1 more ticket is on your terminal"));
          assert.equal(await tp.locator(".inbox-sentence").count(), 0, "omitted:1 board does not claim Nothing needs you");
          // Valid neighbour: once omitted clears to 0 with no needs, "Nothing needs you" returns.
          await tp.evaluate(() => {
            fixture.omitted = 0;
            fixture.update();
          });
          await until(tp, () => document.querySelector(".inbox-sentence")?.textContent === "Nothing needs you");

          // Cached board (BoardState.snapshot round trip across reload while host is away):
          // T-1 has two open hands live, which are deliberately omitted from local storage.
          await tp.evaluate(() => {
            const now = Date.now();
            fixture.tickets = [
              {
                id: "t1",
                key: "T-1",
                title: "Unstored open hands",
                column: "IN PROGRESS",
                agent: { session: "s1", provider: "claude", state: "idle", since: now - 60000, promptable: true },
                hand: { reason: "Pick option", more: 1 },
                person_hands: [{ id: "h1", kind: "decision", waits: true }, { id: "h2", kind: "step", waits: true }],
              },
            ];
            fixture.update();
          });
          await until(tp, () => document.querySelector(".inbox-sentence")?.textContent === "One thing needs you");
          await tp.evaluate(() => {
            localStorage.setItem("fixture-refuse", "1");
          });
          await tp.reload();
          await tp.locator(".chip-quiet").waitFor({ state: "visible" });
          assert.equal(await tp.locator(".inbox-sentence").count(), 0, "cached board does not claim Nothing needs you");
        });
      } finally {
        await touchCtx.close();
      }
      assert.deepEqual(reviewFailures, []);

      // Restore original navigation fixture before continuing.
      await page.evaluate((saved) => {
        fixture.snapshot = window.s2BaseSnapshot;
        delete window.s2BaseSnapshot;
        fixture.tickets = saved.tickets;
        fixture.features = saved.features;
        fixture.resumes = saved.resumes;
        fixture.channel().close();
      }, savedInbox);
      await page.setViewportSize(viewport);
      await page.locator('.ticket[data-id="ticket-0"]').waitFor();
      await page.waitForTimeout(510);
    }
    await select(2); // long title and 50-line output at every width/theme
    await page.locator("#prompt").fill("A comfortable composer");
    // Every theme the terminal has (T-1208) reads at AA on the page.
    const themes = fullThemes ? ["graphite", "void", "nord", "mocha", "tokyo", "rose", "gruvbox", "blue", "amber", "green", "ice", "solarized", "latte", "gruvbox-light", "chalk"] : ["chalk"];
    for (const theme of themes) {
      await page.evaluate((theme) => {
        document.querySelector(`.theme-tile[data-theme-id="${theme}"]`).click();
      }, theme);
      // Probe real hovered + resting Notes row and Settings row alongside hovered + resting + selected Inbox cards.
      await page.evaluate(() => {
        let p = document.querySelector("#theme-hover-probe");
        if (!p) {
          p = document.createElement("div");
          p.id = "theme-hover-probe";
          Object.assign(p.style, { position: "fixed", left: "0", top: "0", zIndex: "9999" });
          p.innerHTML =
            '<div class="note-rows"><button type="button" class="note-row" id="p-note-hover"><span class="note-row-by">agent · 10m</span><span class="note-row-pics">1 picture</span></button>' +
            '<button type="button" class="note-row" id="p-note-rest"><span class="note-row-by">you · 2h</span><span class="note-row-pics">1 picture</span></button></div>';
          document.body.append(p);
        }
      });
      let noteHoverRatios = [];
      if (size !== "phone") {
        await page.locator("#p-note-hover").hover();
        noteHoverRatios = await page.evaluate(() => {
          const rgb = (text) => {
            const [r, g, b] = /rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)/.exec(text).slice(1).map(Number);
            return [r, g, b]
              .map((c) => c / 255)
              .map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))
              .reduce((sum, c, i) => sum + c * [0.2126, 0.7152, 0.0722][i], 0);
          };
          const hov = document.querySelector("#p-note-hover");
          const rest = document.querySelector("#p-note-rest");
          const rows = hov.parentElement;
          return [
            [hov.querySelector(".note-row-by"), hov],
            [hov.querySelector(".note-row-pics"), hov],
            [rest.querySelector(".note-row-by"), rows],
            [rest.querySelector(".note-row-pics"), rows],
          ].map(([fg, bg]) => {
            const x = rgb(getComputedStyle(fg).color);
            const y = rgb(getComputedStyle(bg).backgroundColor);
            return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
          });
        });
        await page.locator('#tickets .ticket.card:not([aria-pressed="true"])').first().hover();
      }
      await page.evaluate(() => document.querySelector("#theme-hover-probe")?.remove());
      const contrast = await page.evaluate((hasSidebarList) => {
        const style = getComputedStyle(document.documentElement);
        const luminance = (name) => {
          const hex = style.getPropertyValue(name).trim().slice(1);
          const rgb = (
            hex.length === 3 ? [...hex].map((c) => c + c).join("") : hex
          )
            .match(/../g)
            .map((c) => parseInt(c, 16) / 255)
            .map((c) =>
              c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4,
            );
          return rgb[0] * 0.2126 + rgb[1] * 0.7152 + rgb[2] * 0.0722;
        };
        const tokens = [
          ["--ink", "--bg"],
          ["--ink3", "--s1"],
          // Muted words on the ground (T-1219): group labels, counts,
          // the tabs at rest, a card's key and its tag names.
          ["--ink3", "--bg"],
          ["--ink2", "--s2"],
          ["--pri-ink", "--pri"],
          ["--attn-ink", "--attn"],
        ].map(([a, b]) => {
          const x = luminance(a),
            y = luminance(b);
          return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
        });
        // Two kinds of text as drawn (T-1219): an option's description
        // on its option, and the conversation's edge words on the page.
        const rgb = (text) => {
          const [r, g, b] = /rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)/.exec(text).slice(1).map(Number);
          return [r, g, b]
            .map((c) => c / 255)
            .map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))
            .reduce((sum, c, i) => sum + c * [0.2126, 0.7152, 0.0722][i], 0);
        };
        const livePairs = [];
        if (hasSidebarList) {
          const hovered = document.querySelector('#tickets .ticket.card:not([aria-pressed="true"]):hover');
          const resting = [...document.querySelectorAll('#tickets .ticket.card:not([aria-pressed="true"])')].find((c) => c !== hovered);
          const selected = document.querySelector('#tickets .ticket.card[aria-pressed="true"]');
          for (const card of [hovered, resting, selected]) {
            if (!card) continue;
            for (const sub of card.querySelectorAll(".tag, .ticket-meta")) {
              livePairs.push([sub, card]);
            }
          }
        }
        const probe = document.createElement("div");
        probe.innerHTML = '<button class="option"><span class="option-desc">x</span></button><div class="chat"><p class="chat-edge">x</p>' +
          // The thinking block's resting ink (T-1601), as its solid colour reads.
          '<div class="chat-row chat-thought-live" id="p-thought"><p>x</p></div></div>' +
          // The hand bar (T-1598): its count and words open and quiet on the
          // bar, the Chat tab's count and the header's mark on the page.
          '<div class="hand-bar" id="p-bar"><span class="hand-bar-count">1/3</span><span class="hand-bar-words">x</span><span class="hand-bar-state">x</span></div>' +
          '<div class="hand-bar hand-bar-quiet" id="p-quiet"><span class="hand-bar-count">1/3</span><span class="hand-bar-words">x</span></div>' +
          '<div class="agent-row running"><span class="agent-activity">Checking</span><time>1:02</time><button class="btn">Stop</button></div>' +
          '<div class="agent-row running"><button class="btn" disabled>Stop</button></div>' +
          '<div class="agent-row"><span class="agent-activity">Waiting for you</span></div>' +
          '<span class="tab-count tab-count-hand">2</span><span class="needs-mark"><span class="needs-mark-pill">!2</span></span>' +
          '<div class="needs-sheet"><div class="needs-row" id="p-need-row"><span class="needs-row-why">x</span><span class="needs-why">x</span></div></div>' +
          // The chip (keyboard up) on the composer's ground, open and quiet.
          '<div class="composer" id="p-composer"><div class="composer-bar"><button class="hand-chip" id="p-chip"><span class="hand-chip-pill">1/3</span></button>' +
          '<button class="hand-chip hand-chip-quiet" id="p-chip-quiet"><span class="hand-chip-pill">1/3</span></button></div></div>' +
          '<div class="note-rows"><button class="note-row" id="p-note-rest"><span class="note-row-by">you · 2h</span><span class="note-row-pics">1 picture</span></button></div>' +
          '<h2 class="inbox-sentence" id="p-inbox-sentence">Four things need you</h2>';
        document.body.append(probe);
        let inboxProbe = null;
        if (!hasSidebarList) {
          inboxProbe = document.createElement("div");
          inboxProbe.className = "ticket card";
          inboxProbe.innerHTML =
            '<span class="inbox-mark mark-attn" id="p-mark-attn">!</span><span class="inbox-mark" id="p-mark-rest">✓</span>' +
            '<span class="card-kind" id="p-card-kind">3 hands</span><span class="inbox-sub" id="p-inbox-sub">No agent yet</span>';
          document.querySelector("#tickets").append(inboxProbe);
        }
        const bar = probe.querySelector("#p-bar"), quiet = probe.querySelector("#p-quiet"), row = probe.querySelector("#p-need-row");
        const composer = probe.querySelector("#p-composer"), noteRest = probe.querySelector("#p-note-rest");
        if (matchMedia("(max-width: 700px)").matches) {
          const running = probe.querySelector(".agent-row.running"), stop = running.querySelector(".btn");
          const off = probe.querySelector(".agent-row button:disabled");
          livePairs.push([running.querySelector(".agent-activity"), running], [running.querySelector("time"), running],
            [stop, stop], [off, off], [probe.querySelector(".agent-row:not(.running) .agent-activity"), document.body]);
        }
        const pairs = [
          ...livePairs,
          [probe.querySelector(".option-desc"), probe.querySelector(".option")],
          [probe.querySelector(".chat-edge"), document.body],
          [probe.querySelector("#p-thought"), document.body],
          [bar.querySelector(".hand-bar-count"), bar],
          [bar.querySelector(".hand-bar-words"), bar],
          [bar.querySelector(".hand-bar-state"), bar],
          [quiet.querySelector(".hand-bar-count"), quiet],
          [quiet.querySelector(".hand-bar-words"), quiet],
          [probe.querySelector(".tab-count-hand"), document.body],
          [probe.querySelector(".needs-mark-pill"), document.body],
          [row.querySelector(".needs-row-why"), row],
          [row.querySelector(".needs-why"), row],
          [probe.querySelector("#p-chip"), composer],
          [probe.querySelector("#p-chip-quiet"), composer],
          [noteRest.querySelector(".note-row-by"), probe.querySelector(".note-rows")],
          [noteRest.querySelector(".note-row-pics"), probe.querySelector(".note-rows")],
        ];
        if (inboxProbe) {
          pairs.push(
            [probe.querySelector("#p-inbox-sentence"), document.body],
            [inboxProbe.querySelector("#p-mark-attn"), inboxProbe.querySelector("#p-mark-attn")],
            [inboxProbe.querySelector("#p-mark-rest"), inboxProbe.querySelector("#p-mark-rest")],
            [inboxProbe.querySelector("#p-card-kind"), inboxProbe],
            [inboxProbe.querySelector("#p-inbox-sub"), inboxProbe],
          );
        }
        const drawn = pairs.map(([text, ground]) => {
          const x = rgb(getComputedStyle(text).color),
            y = rgb(getComputedStyle(ground).backgroundColor);
          return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
        });
        inboxProbe?.remove();
        probe.remove();
        return [...tokens, ...drawn];
      }, size !== "phone");
      assert(
        [...contrast, ...noteHoverRatios].every((ratio) => ratio >= 4.5),
        `${theme} text contrast: ${[...contrast, ...noteHoverRatios]}`,
      );
      assert(
        await page.evaluate(
          () => document.documentElement.scrollWidth <= innerWidth,
        ),
      );
      await page.screenshot({
        path: path.join(
          output,
          `${engineName}-${size}-${theme}.png`,
        ),
      });
    }
    if (size === "desktop") {
      await page.evaluate(() => {
        document.documentElement.style.fontSize = "200%";
      });
      assert(
        await page.evaluate(
          () => document.documentElement.scrollWidth <= innerWidth,
        ),
      );
      await page.locator("#send").scrollIntoViewIfNeeded();
      const zoomed = await page.locator("#send").boundingBox();
      assert(
        zoomed.y >= 0 && zoomed.y + zoomed.height <= viewport.height,
      );
      await page.screenshot({
        path: path.join(output, `${engineName}-zoomed.png`),
      });
      await page.evaluate(() => {
        document.documentElement.style.fontSize = "";
      });
    }
    if (size === "phone") {
      await page.setViewportSize({ width: 390, height: 500 }); // keyboard-sized viewport, not a physical phone claim
      await page.locator("#prompt").focus();
      await page.waitForFunction(
        () =>
          document.querySelector("#send").getBoundingClientRect()
            .bottom <= innerHeight,
      );
      const box = await page.locator("#send").boundingBox();
      assert(box.y >= 0 && box.y + box.height <= 500);
      assert(
        await page
          .locator("#prompt")
          .evaluate((n) => parseFloat(getComputedStyle(n).fontSize) >= 17),
      );
      assert(box.height >= 44);
      await page.screenshot({
        path: path.join(
          output,
          `${engineName}-keyboard-viewport.png`,
        ),
      });
      await page.setViewportSize(viewport);
    }
    // Settings is a dialog (T-548): the sidebar's foot opens it, and so
    // does the pill below the desktop breakpoint; the hops are in it.
    await overview();
    const settings = page.locator("#settings-sheet");
    assert(!(await page.locator("#about .hops").isVisible()));
    if (size === "desktop") {
      const foot = await page.locator("#settings").boundingBox();
      const side = await page.locator("#sidebar").boundingBox();
      assert(side.y + side.height - (foot.y + foot.height) < 40, "Settings sits at the sidebar's foot");
      await page.locator("#settings").click();
    } else {
      if (size === "phone") await page.waitForTimeout(510); // Board menu is under Back.
      await page.locator("#board-menu").click();
      await page.locator("#settings").click();
      await page.locator("#sidebar").waitFor({ state: "hidden" });
    }
    await settings.waitFor({ state: "visible" });
    assert.equal(await settings.locator("#about .hop").count(), 3);
    // Settings is rows (T-1208); the Theme row opens the picker's own
    // page, and its Back is the rows again.
    for (const id of ["settings-theme", ...(size === "phone" ? [] : ["density-compact"]), "alerts", "forget"])
      assert(await settings.locator(`#${id}`).isVisible(), id);
    if (size === "phone")
      assert(!(await settings.locator("#density-compact").isVisible()), "density row is off on phones");
    assert(!(await settings.locator("#theme-follow").isVisible()), "the picker is its own page");
    await settings.locator("#settings-theme").click();
    assert.equal(await page.locator("#settings-heading").textContent(), "Theme");
    assert(await settings.locator("#theme-follow").isVisible());
    assert(await settings.locator('.theme-tile[data-theme-id="nord"]').isVisible());
    assert(!(await settings.locator("#forget").isVisible()));
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-settings-theme.png`) });
    await settings.locator("#settings-back").click();
    assert.equal(await page.locator("#settings-heading").textContent(), "Settings");
    assert(await settings.locator("#forget").isVisible());
    if (size === "phone") {
      assert.deepEqual(await settings.locator("button, a[href], input").evaluateAll((all) =>
        all.filter((n) => {
          if (!n.getClientRects().length) return false;
          const r = n.getBoundingClientRect();
          return r.height < 44 || r.width < 44;
        }).map((n) => n.id || n.textContent)), []);
      const rowLoc = settings.locator("#settings-theme");
      const rowBox = await rowLoc.boundingBox();
      const rowRest = await rowLoc.evaluate((el) => Number(getComputedStyle(el).opacity));
      await page.mouse.move(rowBox.x + rowBox.width / 2, rowBox.y + rowBox.height / 2);
      await page.mouse.down();
      const rowHeld = await rowLoc.evaluate((el) => Number(getComputedStyle(el).opacity));
      await page.mouse.move(0, 0);
      await page.mouse.up();
      assert(rowHeld < rowRest - 0.1, `Settings row responds to a press (${rowRest} -> ${rowHeld})`);
      await page.setViewportSize({ width: 320, height: 568 });
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), "Settings fits at 320x568");
      await page.setViewportSize(viewport);
    }
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-settings.png`) });
    await page.keyboard.press("Escape");
    await settings.waitFor({ state: "hidden" });
    if (size === "tablet") {
      await pillClean("the board's own agents");
      // Tablets retain the agent counts, including idle on its own.
      await page.evaluate(() => {
        window.keptTickets = structuredClone(fixture.tickets);
        for (const t of fixture.tickets) {
          delete t.hand;
          if (t.agent) t.agent = { ...t.agent, state: "idle", hands: [], dialog: undefined };
        }
        fixture.update();
      });
      await until(page, () => !document.querySelector("#board-header .pip-count-working, #board-header .pip-count-needs"));
      const idle = await pillClean("no agent running");
      assert.equal(idle.drawn, 1);
      await page.evaluate(() => {
        fixture.tickets = window.keptTickets;
        fixture.update();
      });
      await until(page, () => !!document.querySelector("#board-header .pip-count-working, #board-header .pip-count-needs"));
      await page.locator("#link-pill").click();
      await settings.waitFor({ state: "visible" });
      await page.waitForTimeout(510);
      await page.locator("#settings-done").click();
      await settings.waitFor({ state: "hidden" });
    }
    if (size === "desktop") {
      // The sidebar folds to a rail that stays folded across a reload,
      // and Settings stays at its foot as an icon.
      // The link's chip sits under the board's name (T-1656 review), whole
      // on the full sidebar and its icon alone on the rail, inside it.
      assert.equal(await page.locator("#sidebar #link-pill .pill-word").textContent(), "Live");
      assert(await page.locator("#sidebar #link-pill .pill-word").isVisible());
      await page.locator("#side-toggle").click();
      await until(page, () => document.querySelector("#shell").dataset.side === "rail");
      assert((await page.locator("#sidebar").boundingBox()).width < 80);
      assert(await page.locator('#sidebar .mode[data-mode="board"]').isVisible());
      assert(await page.locator("#settings").isVisible());
      const rail = await page.locator("#sidebar").boundingBox();
      const chip = await page.locator("#sidebar #link-pill").boundingBox();
      assert(chip && chip.x >= rail.x && chip.x + chip.width <= rail.x + rail.width, "the rail's chip fits the rail");
      assert.equal(await page.locator("#sidebar #link-pill").getAttribute("aria-label"), "Connection: Live");
      await page.screenshot({ path: path.join(output, `${engineName}-${size}-rail.png`) });
    }
    await page.reload();
    // A reload lands on the list (T-742); a wide screen's pane keeps
    // the selection.
    if (size === "phone") {
      await page.locator('.ticket[data-id="ticket-2"]').waitFor();
      assert.equal(await page.evaluate(() => document.querySelector("#shell").dataset.detail), "false", "a reload opens no ticket");
    } else {
      await until(page, () =>
        document.querySelector("#detail .selection-key")?.textContent === "T-2",
      );
    }
    assert(await page.locator("#onboarding").isHidden());
    // A paired browser's reload never drew the pairing page on its way to
    // the board (T-1656).
    assert.equal(await page.evaluate(() => window.pairingShown), false, "no pairing page before the board");
    assert.equal(
      await page.locator("html").getAttribute("data-theme"),
      "chalk",
    );
    if (size === "desktop") {
      assert.equal(await page.evaluate(() => document.querySelector("#shell").dataset.side), "rail");
      await page.locator("#side-toggle").click();
      await until(page, () => document.querySelector("#shell").dataset.side === "full");
    }
    assert.equal(await page.locator("#prompt").inputValue(), "");
    // M2 cards keep untrusted tool/plan text inert and bind each action
    // to the exact projected session and request.
    await page.evaluate(() => {
      fixture.tickets = [{ id: "m2", key: "T-M2", title: "Needs your answer", column: "IN PROGRESS",
        agent: { session: "m2-session", provider: "claude", state: "needs attention", promptable: true,
          permission: { request: "permission-1", tool: "Bash", input: { command: "<script>window.bad=true</script>" }, expires_at: Date.now() + 40000 } } }];
      fixture.update();
    });
    // Approve once wears neutral primary (--pri) like the approved prototype, while Deny stays --s2 (T-1925 review).
    if (size === "phone" && (await page.locator("#back").isVisible())) await overview();
    await page.locator("#tickets .need-actions button", { hasText: "Approve once" }).waitFor();
    const inboxPermColors = await page.evaluate(() => {
      const probe = document.createElement("div");
      probe.style.background = "var(--pri)";
      probe.style.color = "var(--pri-ink)";
      const s2Probe = document.createElement("div");
      s2Probe.style.background = "var(--s2)";
      s2Probe.style.color = "var(--ink)";
      document.body.append(probe, s2Probe);
      const wantPriBg = getComputedStyle(probe).backgroundColor;
      const wantPriInk = getComputedStyle(probe).color;
      const wantS2Bg = getComputedStyle(s2Probe).backgroundColor;
      const wantS2Ink = getComputedStyle(s2Probe).color;
      probe.remove();
      s2Probe.remove();
      const btns = [...document.querySelectorAll("#tickets .need-actions button")];
      const approve = btns.find((b) => b.textContent.trim() === "Approve once");
      const deny = btns.find((b) => b.textContent.trim() === "Deny");
      return {
        approveBg: getComputedStyle(approve).backgroundColor,
        approveInk: getComputedStyle(approve).color,
        denyBg: getComputedStyle(deny).backgroundColor,
        denyInk: getComputedStyle(deny).color,
        wantPriBg,
        wantPriInk,
        wantS2Bg,
        wantS2Ink,
      };
    });
    assert.deepEqual(
      [inboxPermColors.approveBg, inboxPermColors.approveInk, inboxPermColors.denyBg, inboxPermColors.denyInk],
      [inboxPermColors.wantPriBg, inboxPermColors.wantPriInk, inboxPermColors.wantS2Bg, inboxPermColors.wantS2Ink],
      "Inbox Approve once wears neutral primary and Deny wears --s2",
    );
    // Inbox single-choice options with 1-char labels ("A" / "B" / "Review") keep >= 44x44 px and hit ownership while sharing a row.
    await page.evaluate(() => {
      fixture.tickets.push({
        id: "m2-short",
        key: "T-M3",
        title: "Short options",
        column: "IN PROGRESS",
        agent: {
          session: "m3-session",
          provider: "claude",
          state: "needs attention",
          promptable: true,
          dialog: {
            request: "q-short",
            kind: "questions",
            questions: [{ question: "Which lane?", header: "Lane", multiSelect: false, options: [{ label: "A" }, { label: "B" }, { label: "Review" }] }],
          },
        },
      });
      fixture.update();
    });
    await page.locator("#tickets .option", { hasText: "Review" }).waitFor();
    for (const [w, h] of size === "phone" ? [[320, 568], [viewport.width, viewport.height]] : [[viewport.width, viewport.height]]) {
      if (size === "phone") await page.setViewportSize({ width: w, height: h });
      assert.deepEqual(await hitIssues(["#tickets .option"]), [], `Inbox single-choice options >= 44x44 and hit-owned at ${w}x${h}`);
      const sameRow = await page.evaluate(() => {
        const opts = [...document.querySelectorAll("#tickets .option")].map((n) => n.getBoundingClientRect());
        return opts.length === 3 && Math.abs(opts[0].top - opts[2].top) <= 1;
      });
      assert(sameRow, `Inbox A / B / Review share one row at ${w}x${h}`);
    }
    await page.evaluate(() => {
      fixture.tickets = fixture.tickets.filter((t) => t.id !== "m2-short");
      fixture.update();
    });
    if (size === "phone" && !(await page.locator("#back").isVisible())) {
      await page.waitForTimeout(510);
      await page.locator("#tickets button").first().click();
    }
    await until(page, () => document.querySelector("#attention").textContent.includes("Approve once"));
    const chatPermColors = await page.evaluate(() => {
      const probe = document.createElement("div");
      probe.style.background = "var(--pri)";
      document.body.append(probe);
      const wantPriBg = getComputedStyle(probe).backgroundColor;
      probe.remove();
      const approve = [...document.querySelectorAll("#attention button")].find((b) => b.textContent.trim() === "Approve once");
      return [getComputedStyle(approve).backgroundColor, wantPriBg];
    });
    assert.equal(chatPermColors[0], chatPermColors[1], "Ticket Approve once wears neutral primary");
    assert.equal(await page.locator("#attention script").count(), 0);
    await page.waitForTimeout(510);
    await attention("Approve once").click();
    assert.deepEqual(await page.evaluate(() => fixture.requests.filter((r) => r.op === "permission").at(-1)),
      { op: "permission", request: "permission-1", decision: "allow", ticket: "m2", session: "m2-session" });
    // Once allow was sent for permission-1, Deny, Deny and say why, and Approve once lock until a new request arrives.
    assert.deepEqual(
      await page.evaluate(() => [...document.querySelectorAll("#attention button")].map((b) => b.disabled)),
      [true, true, true],
      "chat permission buttons disable once allow is sent for that request",
    );
    await page.evaluate(() => {
      const btn = document.querySelector("#deny-why");
      btn.disabled = false;
      btn.click();
    });
    assert.equal(await page.evaluate(() => fixture.requests.filter((r) => r.op === "permission").length), 1);
    assert.notEqual(await page.locator("#prompt").getAttribute("placeholder"), "Say what to do differently…");
    // The card counts the request's time down, and Deny and say why
    // (T-1208) is a deny as any other, after which the message box
    // takes the cursor for the words.
    await page.evaluate(() => {
      fixture.tickets[0].agent.permission = { request: "permission-why", tool: "Bash", input: { command: "rm -r build" }, expires_at: Date.now() + 601000 };
      fixture.update();
    });
    await until(page, () => /^(10:0\d|9:5\d) left$/.test(document.querySelector("#attention .time-left")?.textContent || ""));
    await until(page, () => !document.querySelector("#deny-why").disabled);
    await page.waitForTimeout(510);
    await page.locator("#deny-why").click();
    assert.deepEqual(await page.evaluate(() => fixture.requests.filter((r) => r.op === "permission").at(-1)),
      { op: "permission", request: "permission-why", decision: "deny", ticket: "m2", session: "m2-session" });
    await until(page, () => document.activeElement?.id === "prompt");
    assert.equal(await page.locator("#prompt").getAttribute("placeholder"), "Say what to do differently…");
    // T-1219 round 2: a permission with fields past its description is
    // answered on its ticket page, where each is drawn; its Inbox card
    // names how many and offers no Approve once.
    await page.evaluate(() => {
      fixture.tickets[0].agent.permission = { request: "permission-2", tool: "Bash", input: { command: "ls", cwd: "/repo", force: true }, expires_at: Date.now() + 40000 };
      fixture.update();
    });
    if (size === "phone") await page.locator("#back").click();
    await page.locator('.mode[data-mode="agents"]:visible').first().click();
    const fieldsCard = page.locator('.need:has(.ticket[data-id="m2"])');
    await until(page, () => /2 more fields/.test(document.querySelector(".need .need-more")?.textContent || ""));
    assert.equal(await fieldsCard.getByRole("button", { name: "Approve once" }).count(), 0);
    await fieldsCard.locator(".need-more").click();
    await until(page, () => document.querySelectorAll("#attention .request-field").length === 2 && document.querySelector("#attention").textContent.includes("Approve once"));
    // T-1235: an agy `run_command` permission shows `CommandLine` in the
    // command box and keeps its extra fields visible above Approve once.
    await page.evaluate(() => {
      fixture.tickets[0].agent.provider = "agy";
      fixture.tickets[0].agent.permission = {
        request: "agy-perm-1",
        tool: "run_command",
        input: { CommandLine: "echo agy-ok", WaitMsBeforeAsync: 5000 },
        expires_at: Date.now() + 40000,
      };
      fixture.update();
    });
    await until(page, () =>
      document.querySelector("#attention")?.textContent.includes("echo agy-ok") &&
      document.querySelectorAll("#attention .request-field").length === 1,
    );
    await page.waitForTimeout(510);
    await attention("Approve once").click();
    assert.deepEqual(
      await page.evaluate(() => fixture.requests.filter((r) => r.op === "permission").at(-1)),
      { op: "permission", request: "agy-perm-1", decision: "allow", ticket: "m2", session: "m2-session" },
    );
    const refusal = "This command asks to run outside agy's sandbox. Review it in Terminal.";
    await page.evaluate((reason) => {
      fixture.tickets[0].agent.permission = null;
      fixture.tickets[0].agent.permission_refusal = reason;
      fixture.update();
    }, refusal);
    await until(page, (reason) => document.querySelector("#attention")?.textContent.includes(reason), refusal);
    assert.equal(await page.locator("#attention button").count(), 0);
    if (size === "phone") await page.locator("#back").click();
    await fieldsCard.getByText(refusal).waitFor();
    assert.equal(await fieldsCard.getByRole("button", { name: /Approve once|Deny/ }).count(), 0);
    await fieldsCard.locator(".need-open").click();
    await page.evaluate(() => {
      fixture.tickets[0].agent.provider = "claude";
      delete fixture.tickets[0].agent.permission_refusal;
      fixture.tickets[0].agent.permission = null;
      fixture.tickets[0].agent.dialog = { request: "question-1", kind: "questions", questions: [{ question: "Which color?", header: "Color",
        multiSelect: false, options: [{ label: "Blue", description: "First color" }, { label: "Green", description: "Second color" }] }] };
      fixture.update();
    });
    await page.waitForTimeout(510);
    await attention("Green").click();
    assert.deepEqual(await page.evaluate(() => fixture.requests.filter((r) => r.op === "dialog").at(-1).response), { answer: "choice", index: 1 });
    // T-567: keys nothing confirmed are one tick, and the question
    // stays answerable; a reason keeps it answerable too; only the
    // agent's own hook makes two ticks.
    const receiptLine = () => page.evaluate(() => ({
      text: document.querySelector("#delivery").textContent,
      ticks: document.querySelectorAll("#delivery .tick path").length,
    }));
    await until(page, () => document.querySelector("#delivery").textContent.includes("not confirmed"));
    assert.equal((await receiptLine()).ticks, 1);
    assert(await attention("Green").isEnabled());
    await page.evaluate(() => { fixture.dialogReply = { result: "delivery", status: "unknown", reason: "label_wrapped" }; });
    await attention("Blue").click();
    await until(page, () => document.querySelector("#delivery").textContent.includes("Could not answer"));
    assert.match((await receiptLine()).text, /the option does not read as one row on the screen · try again, or answer at your terminal/);
    assert.equal((await receiptLine()).ticks, 0);
    assert(await attention("Blue").isEnabled());
    await page.evaluate(() => { fixture.dialogReply = { result: "delivery", status: "answered" }; });
    const blues = () => page.evaluate(() => fixture.requests.filter(r => r.op === "dialog" &&
      r.request === "question-1" && r.response.index === 0).length);
    await attention("Blue").click();
    assert.equal(await blues(), 1, "under 500 ms, keep the failed receipt");
    await page.waitForTimeout(510);
    await attention("Blue").click();
    await until(page, () => document.querySelector("#delivery").textContent.includes("Answered “Blue”."));
    assert.equal(await blues(), 2);
    assert.equal((await receiptLine()).ticks, 2);
    await page.evaluate(() => { fixture.dialogReply = undefined; });
    await page.locator("#attention input").fill("Purple");
    await page.evaluate(() => fixture.update());
    assert.equal(await page.locator("#attention input").inputValue(), "Purple");
    await attention("Send answer").click();
    assert.equal(await page.locator("#attention input").inputValue(), "Purple");
    assert.deepEqual(await page.evaluate(() => fixture.requests.filter((r) => r.op === "dialog").at(-1).response), { answer: "text", text: "Purple" });
    const lastReview = () => page.evaluate(() => {
      const { request, response } = fixture.requests.filter((r) => r.op === "dialog").at(-1);
      return [request, response];
    });
    await page.evaluate(() => {
      fixture.tickets[0].agent.dialog = { request: "plan-1", kind: "plan", markdown: "# Plan\\nReview <img src=x onerror=alert(1)> then implement." };
      fixture.update();
    });
    await until(page, () => document.querySelector("#attention").textContent.includes("Review plan"));
    assert.equal(await page.locator("#attention img").count(), 0);
    assert.equal(await page.locator("#attention .attention-note").count(), 0);
    const claudePlanText = await page.locator("#attention").textContent();
    assert(!claudePlanText.includes("Never auto-accept") && !claudePlanText.includes("manually"));
    await page.locator("#attention").screenshot({ path: path.join(output, `${engineName}-${size}-plan.png`) });
    await page.waitForTimeout(510);
    await attention("Accept plan").click();
    assert.deepEqual(await lastReview(), ["plan-1", { answer: "accept" }]);
    await attention("Reject plan").click();
    assert.deepEqual(await lastReview(), ["plan-1", { answer: "reject" }]);
    await page.evaluate(() => {
      fixture.tickets[0].agent.provider = "agy";
      fixture.tickets[0].agent.dialog.request = "agy-review";
      fixture.update();
    });
    await page.getByLabel("Feedback if rejecting").fill("Keep the existing title");
    await page.waitForTimeout(510);
    await attention("Reject plan").click();
    assert.deepEqual(await lastReview(), ["agy-review", { answer: "text", text: "Keep the existing title" }]);
    await page.evaluate(() => {
      fixture.tickets[0].agent.dialog = { request: "agy-rewrite", kind: "plan", markdown: "Revised greeting" };
      fixture.update();
    });
    await until(page, () => document.querySelector("#attention").textContent.includes("Revised greeting"));
    assert.equal(await page.getByLabel("Feedback if rejecting").inputValue(), "");
    await page.waitForTimeout(510);
    await attention("Accept plan").click();
    assert.deepEqual(await lastReview(), ["agy-rewrite", { answer: "accept" }]);
    await page.evaluate(() => {
      fixture.tickets[0].agent.pane_review = true;
      fixture.tickets[0].agent.dialog = undefined;
      fixture.update();
    });
    await until(page, () => document.querySelector("#attention").textContent.includes("Review in agy's pane"));
    assert.equal(await page.locator("#attention button").count(), 0);
    await page.evaluate(() => {
      delete fixture.tickets[0].agent.pane_review;
      fixture.tickets[0].agent.provider = "claude";
    });
    // T-844: the folder trust dialog rides its own field, with one
    // button, and its answer is the dialog road's `accept`.
    await page.evaluate(() => {
      fixture.tickets[0].agent.dialog = undefined;
      fixture.tickets[0].agent.trust = { request: "trust-1", folder: "/Users/me/code/app" };
      fixture.dialogReply = { result: "delivery", status: "answered" };
      fixture.update();
    });
    await until(page, () => document.querySelector("#attention").textContent.includes("Trust this folder"));
    assert((await page.locator("#attention").textContent()).includes("/Users/me/code/app"));
    assert.equal(await page.locator("#attention button").count(), 1);
    await page.waitForTimeout(510); // Replaces Accept plan on the same spot.
    await attention("Yes, I trust this folder").click();
    assert.deepEqual(
      await page.evaluate(() => { const r = fixture.requests.filter((r) => r.op === "dialog").at(-1); return [r.request, r.response]; }),
      ["trust-1", { answer: "accept" }]);
    await page.waitForTimeout(510);
    await attention("Yes, I trust this folder").click();
    assert.equal(await page.evaluate(() => fixture.requests.filter(r => r.request === "trust-1").length), 1);
    await page.evaluate(() => { fixture.tickets[0].agent.trust.request = "trust-2"; fixture.update(); });
    await until(page, () => document.querySelector("#attention").dataset.actsOn.includes("trust-2"));
    await attention("Yes, I trust this folder").press("Enter");
    assert.deepEqual(await lastReview(), ["trust-2", { answer: "accept" }]);
    await page.evaluate(() => {
      fixture.dialogReply = undefined;
      fixture.tickets[0].agent.trust = undefined;
      fixture.tickets[0].agent.startup_notice = "agy asks you to sign in ∙ open its pane";
      fixture.update();
    });
    await page.getByRole("status").filter({ hasText: "agy asks you to sign in" }).waitFor({ state: "visible" });
    assert.equal(await page.locator("#attention button").count(), 0);
    const repositoryNotice = "trust repository? ∙ open pane to answer";
    await page.evaluate((notice) => {
      fixture.tickets[0].agent.startup_notice = notice;
      fixture.update();
    }, repositoryNotice);
    await overview();
    await fieldsCard.getByText(repositoryNotice, { exact: true }).waitFor();
    assert.equal(await fieldsCard.locator(".need-actions button").count(), 0);
    await fieldsCard.locator(".need-open").click();
    const chatNotice = page.locator(".pane-transcript").getByText(repositoryNotice, { exact: true });
    await chatNotice.waitFor();
    assert.equal(await page.locator("#attention button").count(), 0);
    // The person answered Yes in Claude's pane and the launch brief is running.
    await page.evaluate(() => {
      delete fixture.tickets[0].agent.startup_notice;
      Object.assign(fixture.tickets[0].agent, { state: "working", doing: "Reading the brief" });
      fixture.update();
    });
    await chatNotice.waitFor({ state: "detached" });
    await overview();
    const workingCard = page.locator('.ticket.card[data-id="m2"]');
    await workingCard.getByText("› Reading the brief", { exact: true }).waitFor();
    assert.equal(await workingCard.getByText(repositoryNotice, { exact: true }).count(), 0);
    await workingCard.click();
    // T-568: words queued for the turn never lock the answer. At the
    // question Steer is off, so the words queue; the receipt says whose
    // words they replaced, and the answer still goes.
    await page.evaluate(() => {
      fixture.tickets[0].agent.state = "needs attention";
      delete fixture.tickets[0].agent.doing;
      fixture.tickets[0].agent.dialog = { request: "question-2", kind: "questions", questions: [{ question: "Which shade?", header: "Shade",
        multiSelect: false, options: [{ label: "Light", description: "" }, { label: "Dark", description: "" }] }] };
      fixture.disposition = "queued";
      fixture.replaced = { by: "T-411" };
      fixture.update();
    });
    await until(page, () => document.querySelector("#attention").textContent.includes("Which shade?"));
    await page.locator("#prompt").fill("after the answer");
    assert.equal(await page.locator('#prompt-mode option[value="steer"]').textContent(), "Steer · answer first");
    await page.locator("#send").click();
    await page.locator("#queued-row").waitFor({ state: "visible" });
    assert.equal(await page.evaluate(() => fixture.prompts.at(-1).queued), true);
    await until(page, () => document.querySelector("#delivery").textContent.includes("It replaced T-411’s agent’s queued words."));
    assert(await page.locator("#send-now").isHidden());
    assert(await attention("Dark").isEnabled(), "a queued prompt does not lock the answer");
    await page.evaluate(() => { fixture.dialogReply = { result: "delivery", status: "answered" }; });
    await page.waitForTimeout(510);
    await attention("Dark").click();
    await until(page, () => document.querySelector("#delivery").textContent.includes("Answered “Dark”."));
    assert.deepEqual(await page.evaluate(() => fixture.requests.filter((r) => r.op === "dialog").at(-1)),
      { op: "dialog", request: "question-2", response: { answer: "choice", index: 1 }, ticket: "m2", session: "m2-session" });
    // The row says whose words wait and on what, as the host says it.
    const queuedMeta = (queue, agent) => page.evaluate(([queue, agent]) => {
      Object.assign(fixture.tickets[0], { queue });
      Object.assign(fixture.tickets[0].agent, agent);
      fixture.update();
    }, [queue, agent]);
    const meta = (words) => until(page, (w) => document.querySelector("#queued-meta").textContent === w, words);
    await queuedMeta({ held: "agent asked", asking: ["T-M2"] }, {});
    await meta("held · agent asked · you answer first");
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-queued-at-question.png`) });
    await queuedMeta({ held: "agent asked" }, { state: "idle", dialog: null });
    await meta("held · agent asked · you send");
    assert(await page.locator("#send-now").isVisible());
    await queuedMeta({ by: "T-411" }, {});
    await meta("T-411's agent · you send");
    await queuedMeta({ waits: ["T-3"], asking: ["T-3"] }, {});
    await meta("queued · after T-3's answer");
    // T-1872: someone else's words are never drawn as the person's. Words
    // that go by themselves are a line of who; a board's held words show
    // who and their keys, never the words.
    await page.evaluate(() => {
      Object.assign(fixture.tickets[0], {
        queued: "and tell simbly the cutover date",
        queue: { waits: ["T-M2"], entry: 3 },
        waiting: [{ from: "simbly", board: true }],
      });
      Object.assign(fixture.tickets[0].agent, { state: "working" });
      fixture.update();
    });
    await until(page, () => document.querySelector("#waiting-row")?.textContent.includes("simbly's crown · queued"));
    assert.equal(await page.locator("#queued-text").textContent(), "and tell simbly the cutover date");
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-queued-beside-a-board.png`) });
    await page.evaluate(() => {
      Object.assign(fixture.tickets[0], { queued: null, queue: undefined });
      fixture.update();
    });
    await until(page, () => document.querySelector("#queued-row").hidden);
    assert(await page.locator("#waiting-row").isVisible());
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-queued-by-a-board.png`) });
    await page.evaluate(() => {
      Object.assign(fixture.tickets[0], { queued: null, queue: { board: "simbly", entry: 4 }, waiting: [] });
      fixture.update();
    });
    await meta("simbly's crown · you send");
    assert(await page.locator("#queued-text").isHidden(), "the words are not drawn");
    assert(await page.locator("#waiting-row").isHidden());
    assert(await page.locator("#take-back").isEnabled());
    await page.evaluate(() => {
      fixture.tickets[0].waiting = undefined;
      fixture.update();
    });
    await page.evaluate(() => {
      fixture.dialogReply = undefined;
      fixture.replaced = undefined;
      fixture.tickets[0].queued = null;
      fixture.tickets[0].queue = undefined;
      fixture.update();
    });
    // Live awareness refreshes the board quietly and can send an opted-in
    // system notification that opens the originating ticket.
    await page.evaluate(() => {
      window.Notification = class {
        static permission = "denied";
        constructor(title, options) {
          Object.assign(this, { title, ...options });
          fixture.notice = this;
        }
        close() {}
      };
      fixture.tickets.push({ id: "other", key: "T-OTHER", title: "The other ticket", column: "TODO", agent: null, created: Date.now() });
      fixture.awareness = { result: "awareness", ticket: "other", alert: true,
        awareness: { phase: "completed", headline: "The other turn finished", deepLink: "#ticket=other" } };
      fixture.reply(fixture.awareness);
    });
    await page.locator('#tickets [data-id="other"]').waitFor({ state: "attached" });
    assert.equal(await page.locator("#awareness").count(), 0);
    assert.equal(await page.getByText("The other turn finished").count(), 0);
    assert.equal(await page.evaluate(() => fixture.notice), undefined);
    await page.evaluate(() => {
      Notification.permission = "granted";
      fixture.reply(fixture.awareness);
    });
    await until(page, () => fixture.notice?.title === "Turn completed" && fixture.notice.body === "The other turn finished");
    await page.evaluate(() => fixture.notice.onclick());
    await until(page, () => document.querySelector("#selection")?.textContent.includes("The other ticket"));
    // Reply and prompt links plus desktop/tablet/phone Rename + card-line hit ownership (T-1925 review).
    await page.evaluate(() => {
      window.prevNavFeatures = [...fixture.features];
      for (const f of ["rename", "move", "tag", "transcript"])
        if (!fixture.features.includes(f)) fixture.features.push(f);
      const t = fixture.tickets.find((x) => x.id === "other") || fixture.tickets[0];
      t.agent = { session: "other-s", provider: "claude", state: "idle", promptable: true };
      t.tags = [{ group: 1, name: "BUG", tint: 0 }];
      fixture.transcript = [
        { at: 1, kind: "prompt", text: "Open https://example.org/spec" },
        { at: 2, kind: "reply", text: "See https://example.org/review before shipping." },
      ];
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#shell").dataset.link === "live" && !!document.querySelector("#rename, .phone-heading #card-line") && !!document.querySelector("#tab-chat"));
    await page.locator("#tab-chat").click();
    await until(page, () => !!document.querySelector('.chat-reply .markdown a[href="https://example.org/review"]'));
    await responds('.chat-reply .markdown a[href="https://example.org/review"]', "normal reply link");
    await responds('.chat-prompt a[href="https://example.org/spec"]', "prompt bubble link");
    assert.deepEqual(
      await hitIssues(["#rename", "#card-line", ".ticket-tabs button"]),
      [],
      `${size} Rename, card-line, and tabs >= 44x44 and hit-owned`,
    );
    // Neighbour: 1-character title still gives Rename >= 44x44 px and full hit ownership.
    await page.evaluate(() => {
      const t = fixture.tickets.find((x) => x.id === "other") || fixture.tickets[0];
      window.prevOtherTitle = t.title;
      t.title = "A";
      fixture.update();
    });
    await until(page, () => document.querySelector("#rename, .phone-heading #selection")?.textContent.trim() === "A");
    assert.deepEqual(await hitIssues(["#rename", "#card-line"]), [], `${size} 1-char Rename >= 44x44 and hit-owned`);
    if (size === "phone") {
      await page.locator("#tab-details").click();
      await page.locator("#details-rename").waitFor();
      assert.deepEqual(await hitIssues(["#details-rename", "#card-line", "#detail-link"]), [], "phone Rename, title and chip own their presses");
    }
    await page.locator("#tab-terminal").click();
    await page.evaluate(() => {
      const t = fixture.tickets.find((x) => x.id === "other") || fixture.tickets[0];
      t.title = window.prevOtherTitle;
      t.agent = null;
      fixture.features = window.prevNavFeatures;
      fixture.channel().close();
    });
    await until(page, () => document.querySelector("#shell").dataset.link === "live" && !!document.querySelector("#preview"));
    // Zero and one ticket snapshots; selected identity falls back cleanly.
    await page.evaluate(() => {
      fixture.tickets = [];
      fixture.update();
    });
    await until(page, () =>
      document
        .querySelector("#tickets")
        .textContent.includes("no tickets yet"),
    );
    await page.evaluate(() => {
      fixture.tickets = [
        {
          id: "only",
          key: "T-99",
          title: "Only ticket",
          column: "TODO",
          agent: null,
        },
      ];
      fixture.update();
    });
    await until(page, () =>
      document
        .querySelector("#selection")
        .textContent.includes("Only ticket"),
    );
    await page.evaluate(() => fixture.reply({ result: "revoked" }));
    await until(page, () =>
      document
        .querySelector("#connection")
        .textContent.includes("Access revoked"),
    );
    assert.equal(await page.locator("#preview").textContent(), "");
    assert.equal(await page.locator("#queued-text").textContent(), "");
    assert.equal(await page.locator("#returned-text").textContent(), "");
    assert.equal(await page.locator("#tickets").textContent(), "");
    await page.reload();
    await until(page, () =>
      document
        .querySelector("#connection")
        .textContent.includes("Access revoked"),
    );
    assert(await page.locator("#onboarding").isVisible());
    assert.deepEqual(errors, []);
    console.log(
      `${engineName} ${size}: navigation, drafts, scrolling, receipts, reconnect, replacement, themes, empty and revoked passed`,
    );
  } catch (error) {
    await page.screenshot({
      path: path.join(
        output,
        `${engineName}-${size}-failure.png`,
      ),
    });
    throw error;
  } finally {
    await context.close();
  }
}

// The hand bar (T-1598): a ticket's three hands, one line over the field.
// It starts on the newest; the steps walk older and newer and stop at the
// ends; a press shows the hand in the conversation, rings it and holds the
// reader there through the agent's next words. A lowered hand stays in the
// bar until the page is left and in the conversation for good. The header's
// mark and list cover other tickets and other sessions on this ticket.
function handsFixture() {
  window.fixture.features.push("transcript", "lower_hand_by_id");
  const t0 = Date.now() - 3600000;
  const long = (i) => `Reply ${i}: ${"Long enough to wrap across the panel. ".repeat(10)}`;
  // Forty rows, eight to a page: only the newest hand's call is on the
  // tail page, so the two older hands are placed by their time.
  window.fixture.transcript = Array.from({ length: 40 }, (_, i) => {
    const at = i * 10, ms = t0 + i * 60000;
    if (i === 37) return { at, ms, kind: "tool", text: "mcp__mesimon__raise_hand" };
    if (i === 38) return { at: 370, ms: t0 + 37 * 60000, kind: "reply", text: "Ship it?" };
    return { at, ms, kind: i % 4 === 0 ? "prompt" : "reply", text: i % 4 === 0 ? `Prompt ${i}` : long(i) };
  });
  window.fixture.handsAt = t0;
}
const threeHands = () => {
  const t0 = fixture.handsAt;
  fixture.tickets[0].agent.hands = [
    { id: "h1", ms: t0 + 5 * 60000, reason: "Keep the accent on the narrow label?" },
    { id: "h2", ms: t0 + 20 * 60000, reason: "Which width should the proof use?" },
    { id: "h3", ms: t0 + 37 * 60000, reason: "Ship it?" },
  ];
  fixture.tickets[0].agent.state = "idle";
  fixture.tickets[0].hand = { reason: "Keep the accent on the narrow label?", more: 2 };
  fixture.update();
};

// A crown's setup proposal on the phone (T-1573 S4, D4): its hand offers no
// Lower, says where it is answered and opens a sheet of the changes whose
// one button is ✕; the host is asked to read, never to apply.
function proposalFixture() {
  if (innerWidth === 390) {
    const visual = Object.assign(new EventTarget(), { width: 390, height: 844, pageTop: 0, offsetTop: 0 });
    Object.defineProperty(window, "visualViewport", { value: visual, configurable: true });
  }
  window.fixture.features.push("proposal");
  window.fixture.proposals = {
    p1: {
      reason: "Set up a QA lane before DONE", why: "Finished work reaches DONE unverified.", count: 4,
      groups: [
        { head: "New tag QA ∙ group 2", rows: [
          { label: "Group 2", before: "absent", after: "QA", why: "Mark tickets that need a check." },
        ] },
        { head: "New column QA", impact: ["acts by itself"], rows: [
          { label: "QA", after: "new, after REVIEW" },
          { section: "GOING OUT", label: "Branch merged", before: "stays", after: "QA", impact: ["acts by itself"], why: "QA reads it next." },
        ] },
        { head: "Board CROWN.md ∙ +1 −1", impact: ["crown rules"], rows: [{ label: "Board CROWN.md", before: "12 B", after: "60 B", impact: ["crown rules"] }],
          diff: [
            { mark: "@@", text: "Review & merge" },
            { mark: "-", line: 1, text: "- merge when green" },
            { mark: "+", line: 1, text: "- a ticket leaves REVIEW once the verifier tier read it ".repeat(3) },
          ] },
      ],
    },
  };
}

// The decidable proposals of T-1755 on a paired page: p1 and p2, both
// plain unless `fixture.groupedSheet` (run inside the page).
const decidableProposals = (large = false) => {
      if (large) fixture.features.push("answer_notes_2048");
      fixture.features.push("notes", "hand_decision_v1", "hand_answers_v2", "proposal_decisions_v1");
      fixture.hasCrownDocs = true;
      fixture.proposalWrites = [];
      const boardDiff = Array.from({ length: 16 }, (_, i) => ({
        mark: i === 0 ? "@@" : "+",
        ...(i > 0 ? { line: i } : {}),
        text: i === 0 ? "QA verification lane" : `- board rule ${i}: verify merged work in QA before DONE`,
      }));
      const globalDiff = Array.from({ length: 14 }, (_, i) => ({
        mark: i === 0 ? "@@" : "+",
        ...(i > 0 ? { line: i } : {}),
        text: i === 0 ? "Global defaults" : `- global rule ${i}: keep setup changes small and reversible`,
      }));
      const stateByHand = {
        p1: { revision: 1, digest: "dig-p1", reason: "Set up a QA lane before DONE", why: "Finished work reaches DONE unverified." },
        p2: { revision: 1, digest: "dig-p2", reason: "Tighten Board CROWN.md wording", why: "Follow-up playbook wording." },
      };
      const rows = (diff) => diff.filter((d) => d.mark !== "@@").map((d) => ({ mark: d.mark, text: d.text }));
      // A host since T-1836: plain lines, decided whole, groups kept for an
      // older page.
      // A sheet without lines or groups is decided by its old grouped
      // footer: Apply and Reject, each with its own note (T-1887 review).
      const buildSheet = (handId) => {
        const sheet = plainSheet(handId);
        return sheet && fixture.groupedSheet && handId === "p1" ? { ...sheet, lines: [], groups: [], notes: [] } : sheet;
      };
      const plainSheet = (handId) => {
        const st = stateByHand[handId];
        if (!st) return null;
        if (handId === "p2") {
          return {
            reason: st.reason, why: st.why, count: 1, digest: st.digest, keep: ["doc:board:2"],
            review_stamp: "stamp-p2", can_decide: true, can_clarify: true, arms: false,
            counts: { applied: 1, skipped: 0, held: 0, refused: 0 }, impacts: [], proposed_docs: ["crown:board"],
            lines: [{ what: "claude's rules for this board", after: "CROWN.md ∙ 1 line added",
              state: "changed since claude asked: now 120 B", changed: true,
              key: "doc:board:2", doc_rev: "rev-b1", diff_total: 1, diff: [{ mark: "+", text: "- extra note" }] }],
            blocked: "The board changed since claude proposed this. Reject it with a note, and claude can propose again.",
            groups: [{ head: "claude's rules for this board  CROWN.md ∙ 1 line added", rows: [] }],
          };
        }
        const keep = ["tag:2:QA", "col:QA", "set:QA:auto_merge", "set:REVIEW:on_merged", "doc:board", "doc:global"];
        return {
          reason: st.reason, why: st.why, count: 6, digest: st.digest, keep,
          review_stamp: `stamp-p1-r${st.revision}`, can_decide: true, can_clarify: true, arms: false,
          counts: { applied: 6, skipped: 0, held: 0, refused: 0 }, impacts: [],
          proposed_docs: ["crown:board", "crown:global"],
          lines: [
            { what: "New tag QA", after: "in group 2" },
            { what: "New column QA", after: "between REVIEW and DONE" },
            { what: "Auto merge", after: "auto-merge", indent: true },
            { what: "REVIEW ∙ After its branch merges", before: "stays", after: "moves to QA" },
            { what: "claude's rules for this board", after: "CROWN.md ∙ 15 lines added", key: "doc:board", doc_rev: "rev-b1", diff_total: 15, diff: rows(boardDiff) },
            { what: "claude's rules for every board", after: "CROWN.md ∙ 13 lines added", key: "doc:global", doc_rev: "rev-g1", diff_total: 13, diff: rows(globalDiff) },
          ],
          notes: [
            "After approving, QA merges branches and REVIEW moves tickets to QA without asking you.",
            "This changes every board on this machine.",
          ],
          groups: [{ head: "New tag QA  in group 2", rows: [] }],
        };
      };

      const t = fixture.tickets[0];
      t.crown = true;
      t.hand_board = "board-a";
      t.person_hands = [
        { id: "p1", ms: fixture.handsAt + 37 * 60000, reason: "Set up a QA lane before DONE", session: t.agent.session, asker: "claude", kind: "change", setup: true, revision: 1, status: "open", waits: true, actions: [] },
        { id: "p2", ms: fixture.handsAt + 38 * 60000, reason: "Tighten Board CROWN.md wording", session: t.agent.session, asker: "claude", kind: "change", setup: true, revision: 1, status: "open", waits: true, actions: [] },
      ];
      t.agent.hands = [];
      t.hand = { reason: "Set up a QA lane before DONE", more: 1 };
      fixture.crownDocs = {
        [t.id]: [
          { id: "crown:board", name: "♛ Board CROWN.md", by: "on disk", at: Date.now() - 120000, rev: 1, proposed: true, text: "# QA workflow\nTickets move through REVIEW before QA." },
          { id: "crown:global", name: "♛ Global CROWN.md", by: "on disk", at: Date.now() - 86400000, rev: 1, proposed: true, text: "# Defaults\nKeep changes small and tested." },
        ],
      };
      t.notes = (fixture.notes[t.id] || []).length + fixture.crownDocs[t.id].length;
      t.noted = `crown-${Date.now()}`;

      fixture.questionState = (status, revision, recovery) => {
        stateByHand.p2.revision = revision;
        Object.assign(t.person_hands.find(h => h.id === "p2"), {
          status, revision, waits:status === "open",
          option:status === "waiting" ? fixture.handWrites.at(-1).input.text : undefined,
          actions:recovery === "clear" ? ["clarify"] : [], action:recovery === "gone" ? "lower" : "",
        });
        fixture.update();
      };
      fixture.handleProposalOp = (req, answer) => {
        if (req.op === "proposal") {
          const sheet = buildSheet(req.hand);
          answer(sheet ? { result: "proposal", ticket: req.ticket, hand: req.hand, revision: stateByHand[req.hand].revision, sheet }
            : { result: "rejected", message: "no open proposal has that id" });
          return true;
        }
        if (req.op === "proposal_diff") {
          fixture.proposalWrites.push(req);
          const full = req.key === "doc:board" ? boardDiff : globalDiff;
          const slice = full.slice(req.offset, req.offset + 5);
          answer({ result: "proposal_diff", ticket: req.ticket, hand: req.hand, revision: req.revision, digest: req.digest, doc_rev: req.doc_rev, key: req.key, offset: req.offset, total: full.length, rows: slice });
          return true;
        }
        if (req.op === "apply_proposal") {
          fixture.proposalWrites.push(req);
          const expected = buildSheet(req.hand);
          if (!expected || req.review_stamp !== expected.review_stamp || JSON.stringify(req.keep) !== JSON.stringify(expected.keep)) {
            answer({ result: "rejected", message: "this proposal changed since it was shown ∙ look again" });
            return true;
          }
          const hand = t.person_hands.find((h) => h.id === req.hand);
          delete stateByHand[req.hand];
          Object.assign(hand, {
            revision: 3,
            status: "delivered",
            waits: false,
            option: "Approved: Set up a QA lane before DONE. Applied all 6 changes.",
            note: req.note,
            can_undo_proposal: true,
            undo_busy: false,
            can_dismiss_proposal: true,
          });
          fixture.crownDocs[t.id][1].proposed = false;
          t.noted = `applied-${Date.now()}`;
          answer({ result: "hand_decision", hand: hand.id, operation: req.operation, summary: { ...hand } });
          fixture.update();
          return true;
        }
        if (req.op === "reject_proposal") {
          fixture.proposalWrites.push(req);
          const hand = t.person_hands.find((h) => h.id === req.hand);
          delete stateByHand[req.hand];
          Object.assign(hand, {
            revision: 3,
            status: "delivered",
            waits: false,
            closed_by: "answered",
            closed_ms: Date.now(),
            option: "Rejected: Tighten Board CROWN.md wording. Nothing changed.",
            note: req.note,
            can_undo_proposal: false,
            undo_busy: false,
            can_dismiss_proposal: false,
          });
          fixture.crownDocs[t.id][0].proposed = false;
          t.hand = null;
          t.noted = `rejected-${Date.now()}`;
          answer({ result: "hand_decision", hand: hand.id, operation: req.operation, summary: { ...hand } });
          fixture.update();
          return true;
        }
        if (req.op === "undo_proposal") {
          fixture.proposalWrites.push(req);
          const hand = t.person_hands.find((h) => h.id === req.hand);
          Object.assign(hand, {
            revision: 5,
            status: "asker_unavailable",
            waits: false,
            option: "Undone 4 of 5.\n- left as it is: REVIEW Branch merged",
            note: undefined,
            can_undo_proposal: false,
            undo_busy: false,
            can_dismiss_proposal: true,
          });
          answer({ result: "hand_decision", hand: hand.id, operation: req.operation, summary: { ...hand } });
          fixture.update();
          return true;
        }
        if (req.op === "dismiss_proposal") {
          fixture.proposalWrites.push(req);
          const hand = t.person_hands.find((h) => h.id === req.hand);
          Object.assign(hand, {
            closed_by: "dismissed",
            closed_ms: Date.now(),
            can_undo_proposal: false,
            undo_busy: false,
            can_dismiss_proposal: false,
          });
          answer({ result: "hand_state", summary: { ...hand } });
          fixture.update();
          return true;
        }
        return false;
      };
      // The crown renews p1 (`propose_change` with its id, T-1859): a new
      // revision, digest and stamp.
      fixture.renewP1 = () => {
        Object.assign(stateByHand.p1, { revision: 2, digest: "dig-p1-r2" });
        t.person_hands.find((h) => h.id === "p1").revision = 2;
        fixture.update();
      };
      // Reconnect so Connection learns `proposal_decisions_v1` from `welcome`.
      for (const s of fixture.sockets) if (s.readyState === 1) s.close();
};

// The grouped footer's two notes (T-1887 review): each over-limit note
// holds only its own answer, stays open while it is written, and "+ Note"
// says what is shown.
async function groupedNoteWalk(context, engineName, size, max) {
  const page = await context.newPage();
  try {
    await page.goto(origin);
    // The context's first page paired this browser already.
    await page.locator('.ticket[data-id="ticket-0"]').first().waitFor();
    await page.evaluate(decidableProposals, max === 2048);
    await page.evaluate(() => { fixture.groupedSheet = true; });
    await page.waitForTimeout(510);
    await page.locator('.ticket[data-id="ticket-0"]').first().click();
    const row = page.locator('#chat [data-hand="p1"]');
    await until(page, () => document.querySelector('#chat [data-hand="p1"]')?.textContent.includes("Review proposal"));
    await row.getByRole("button", { name: "Review proposal", exact: true }).click();
    const sheet = page.locator("#proposal-sheet[open]");
    const apply = sheet.getByRole("button", { name: "Apply 6 changes", exact: true });
    const reject = sheet.getByRole("button", { name: "Reject proposal", exact: true });
    const [applyNote, rejectNote] = [0, 1].map((i) => sheet.getByRole("button", { name: "+ Note", exact: true }).nth(i));
    await apply.waitFor();
    await applyNote.click();
    const applyField = sheet.getByLabel("Note for Apply");
    const n = x => x.toLocaleString("en-US");
    await applyField.fill("y".repeat(max + 48));
    await sheet.locator(".field-bytes").getByText(`${n(max + 48)} of ${n(max)} bytes · 48 over`, { exact: true }).waitFor();
    assert(await apply.isDisabled(), "an over-limit Apply note holds Apply");
    assert(!await reject.isDisabled(), "and only Apply");
    assert.deepEqual([await applyNote.getAttribute("aria-expanded"), await applyNote.isDisabled()], ["true", true],
      "an over-limit note cannot be folded away");
    for (const control of [sheet.locator(".field-bytes"), apply, reject]) assert(await inView(control, "#proposal-sheet"));
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-proposal-grouped-over-${max}.png`) });
    // Open the Reject note and fold it again: the Apply note still holds
    // words, so it stays open as it shrinks back under the limit.
    await rejectNote.click();
    await rejectNote.click();
    await applyField.fill("y".repeat(max));
    await sheet.locator(".field-bytes").getByText(`${n(max)} of ${n(max)} bytes`, { exact: true }).waitFor();
    assert(await applyField.isVisible(), "the Apply note stays open after the Reject note folds");
    assert.equal(await applyNote.getAttribute("aria-expanded"), "true");
    await applyField.fill("y".repeat(max + 48));
    // The Reject note opened beside it; the Apply note, written shorter, stays.
    await rejectNote.click();
    await sheet.getByLabel("Note for Reject").waitFor();
    await applyField.fill("Ship it");
    assert.equal(await applyField.inputValue(), "Ship it", "the note being written stays open");
    assert(!await apply.isDisabled());
    assert.equal(await applyNote.getAttribute("aria-expanded"), "true");
    await rejectNote.click();
    const rejectField = sheet.getByLabel("Note for Reject");
    await rejectField.fill("z".repeat(max) + " ");
    await sheet.locator(".field-bytes").getByText(`${n(max)} of ${n(max)} bytes`, { exact: true }).waitFor();
    assert(!await reject.isDisabled(), "a trailing space is not sent");
    await rejectField.fill("z".repeat(max + 1));
    await sheet.locator(".field-bytes").getByText(`${n(max + 1)} of ${n(max)} bytes · 1 over`, { exact: true }).waitFor();
    assert(await reject.isDisabled(), "an over-limit Reject note holds Reject");
    assert(!await apply.isDisabled(), "and only Reject");
    assert(await inView(reject, "#proposal-sheet"));
  } finally { await page.close(); }
}

// Check both edges against the footer clip before any scroll or button click.
async function shortProposal(page, sheet, max, blocked) {
  const note = sheet.locator(".proposal-note-field textarea");
  const count = sheet.locator(".field-bytes");
  const keyboard = h => page.evaluate(h => {
    visualViewport.height = h;
    visualViewport.dispatchEvent(new Event("resize"));
  }, h);
  const n = x => x.toLocaleString("en-US");
  for (const [width, height, shown] of [[320,568,280], [375,667,310], [390,568,235], [393,851,430]]) {
    await page.setViewportSize({width, height});
    await note.fill("");
    await note.focus();
    await keyboard(shown);
    await until(page, () => document.documentElement.dataset.keyboard === "up");
    const near = Math.ceil(max * 0.8);
    for (const bytes of [near - 1, near, max, max + 1, max + 48]) {
      if (bytes === max + 1) await page.keyboard.type("W");
      else await note.fill("W".repeat(bytes));
      const at = `${width}×${height} showing ${shown}, blocked=${blocked}, bytes=${bytes}`;
      const over = bytes > max;
      if (bytes >= near) {
        const label = `${n(bytes)} of ${n(max)} bytes` + (over ? ` · ${bytes - max} over` : "");
        await count.getByText(label, {exact:true}).waitFor();
      } else assert.equal(await count.count(), 0);
      await page.waitForTimeout(120);
      for (const el of bytes >= near ? [note, count] : [note]) {
        assert(await inView(el, ".proposal-actions"), at + " inside footer " + el);
        assert(await inView(el, "#proposal-sheet"), at + " inside dialog " + el);
      }
      if (bytes === max || bytes === max + 1) {
        const end = await note.evaluate(el => ({
          caret: document.activeElement === el && el.selectionEnd === el.value.length,
          below: el.scrollHeight - el.scrollTop - el.clientHeight,
          padding: parseFloat(getComputedStyle(el).paddingBottom),
          line: parseFloat(getComputedStyle(el).lineHeight),
        }));
        assert(end.caret && end.below <= end.padding + 1, at + " last typed line visible " + JSON.stringify(end));
      }
      for (const name of ["Approve", "Reject", "Clarify…"]) {
        const button = sheet.getByRole("button", {name, exact:true});
        assert(await inView(button, "#proposal-sheet"), at + " " + name);
        assert.equal(await button.isDisabled(), name !== "Clarify…" && (over || (blocked && name === "Approve")), at + " " + name);
      }
    }
    await keyboard(height);
    await until(page, () => !document.documentElement.dataset.keyboard);
  }
  await page.setViewportSize(viewports.phone);
}

async function proposalFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(handsFixture);
  await context.addInitScript(proposalFixture);
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').first().waitFor();
    await page.evaluate(() => {
      const t = fixture.tickets[0];
      t.agent.state = "idle";
      t.agent.hands = [{ id: "p1", ms: fixture.handsAt + 37 * 60000, reason: "Set up a QA lane before DONE", setup: true, revision: 1 }];
      t.hand = { reason: "Set up a QA lane before DONE", more: 0 };
      fixture.update();
    });
    await page.waitForTimeout(510);
    await page.locator('.ticket[data-id="ticket-0"]').first().click();
    const row = page.locator('#chat [data-hand="p1"]');
    await row.waitFor();
    await until(page, () => document.querySelector('#chat [data-hand="p1"]')?.textContent.includes("4 changes"));
    assert.equal(await row.locator(".chat-hand-lower", { hasText: "Lower" }).count(), 0, "a proposal is never lowered here");
    assert.match(await row.innerText(), /Nothing changes until you approve it on the board\./);
    const see = row.getByRole("button", { name: "See the changes" });
    assert((await see.boundingBox()).height >= 44, "a 44 px press");
    await see.click();
    const sheet = page.locator("#proposal-sheet[open]");
    await sheet.waitFor();
    // Since T-1836 an older host's groups read as the same plain lines.
    await until(page, () => document.querySelector("#proposal-sheet .proposal-lines"));
    assert.match(await sheet.locator(".proposal-line-sub", { hasText: "Group 2" }).innerText(), /absent → QA/);
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-tag-proposal.png`) });
    const words = await sheet.innerText();
    for (const w of ["New tag QA ∙ group 2", "New column QA", "acts by itself", "crown rules", "stays → QA",
      "• a ticket leaves REVIEW", "Approve or reject it on the board."])
      assert(words.includes(w), `${w}\n${words}`);
    assert.equal(await sheet.locator("details").count(), 0, "never the old grouped sheet");
    const buttons = await sheet.locator("button").evaluateAll((nodes) => nodes.map((n) => n.getAttribute("aria-label") || n.textContent.trim()));
    assert(buttons.every((b) => b === "Close" || /^(show|hide)$/i.test(b)), buttons.join("|"));
    assert(!buttons.some((b) => /apply|reject|lower/i.test(b)), "nothing on the sheet answers it (E28)");
    // The sheet stays inside the screen, its foot reachable.
    const box = await sheet.boundingBox();
    assert(box.x >= 0 && box.x + box.width <= viewport.width + 1, "the sheet fits the width");
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-proposal-sheet.png`) });
    await sheet.getByRole("button", { name: "Close" }).click();
    await until(page, () => !document.querySelector("#proposal-sheet[open]"));
    const asked = await page.evaluate(() => (fixture.proposalReads || []).map((r) => r.op));
    assert(asked.length >= 2 && asked.every((op) => op === "proposal"), asked.join(","));
    assert.equal(await page.evaluate(() => fixture.edits.length), 0, "nothing was sent to change the board");

    // ---- Slice 3 (T-1755): decidable proposal_decisions_v1 flow (phone + desktop) ----
    for (const max of [512, 2048]) await groupedNoteWalk(page.context(), engineName, size, max);
    const large = await context.newPage();
    try {
      await large.goto(origin);
      const card = large.locator('.ticket[data-id="ticket-0"]').first();
      await card.waitFor();
      await large.evaluate(decidableProposals, true);
      await large.waitForTimeout(510);
      await card.click();
      for (const id of ["p1", "p2"]) {
        await large.locator('#chat [data-hand="' + id + '"]').getByRole("button", {name:"Review proposal", exact:true}).click();
        const dialog = large.locator("#proposal-sheet[open]");
        const field = dialog.locator(".proposal-note-field textarea");
        await atLimit(dialog, field, 2048, "Reject");
        if (size === "phone") await shortProposal(large, dialog, 2048, id === "p2");
        const text = "ש".repeat(1024);
        await field.fill(text);
        const op = id === "p1" ? "Approve" : "Reject";
        await dialog.getByRole("button", {name:op, exact:true}).click();
        await dialog.waitFor({state:"hidden"});
        assert.equal(await large.evaluate(() => fixture.proposalWrites.at(-1).note), text);
      }
    } finally { await large.close(); }
    await page.evaluate(decidableProposals);

    await until(page, () => {
      const text = document.querySelector('#chat [data-hand="p1"]')?.textContent || "";
      return text.includes("Review proposal") && text.includes("6 changes");
    });
    assert.match(await row.innerText(), /6 changes to this board's setup/);
    assert.match(await row.innerText(), /Nothing changes until you approve\./);
    assert.doesNotMatch(await row.innerText(), /Answer on the board/);
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-proposal-card-v1.png`) });

    // Check Notes tab `change proposed` on BOTH CROWN.md entries in neutral meta colour (never `--attn`).
    const openNotesTab = async () => {
      await page.locator("#tab-notes:visible").click();
      await page.locator('#notes-list [data-note="crown:board"]').waitFor();
    };
    const openChatTab = async () => {
      await page.locator("#tab-chat:visible").click();
      await row.waitFor();
    };
    await openNotesTab();
    const boardNoteRow = page.locator('#notes-list [data-note="crown:board"]');
    const globalNoteRow = page.locator('#notes-list [data-note="crown:global"]');
    assert.match(await boardNoteRow.innerText(), /change proposed/);
    assert.match(await globalNoteRow.innerText(), /change proposed/);
    const neutralMeta = await page.evaluate(() => {
      const attn = getComputedStyle(document.documentElement).getPropertyValue("--attn").trim();
      const probe = document.createElement("span");
      probe.style.color = attn;
      document.body.append(probe);
      const attnRgb = getComputedStyle(probe).color;
      probe.remove();
      const byColor = getComputedStyle(document.querySelector('#notes-list [data-note="crown:board"] .note-row-by')).color;
      return byColor !== attnRgb;
    });
    assert(neutralMeta, "Notes change proposed uses neutral meta ink, never --attn");
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-proposal-notes.png`) });

    await openChatTab();
    await row.getByRole("button", { name: "Review proposal", exact: true }).click();
    await sheet.waitFor();

    // One line per change (T-1836): nothing to skip, read first or ask.
    const text = await sheet.innerText();
    for (const w of ["New tag QA", "in group 2", "New column QA", "Auto merge:", "stays → moves to QA",
      "claude's rules for this board", "After approving, QA merges branches", "This changes every board on this machine."]) {
      assert(text.includes(w), `${w}: ${text}`);
    }
    for (const w of ["Skip", "Keep", "Read diff", "Confirm", "kept", "+ Note"]) {
      assert.equal(await sheet.getByRole("button", { name: w }).count(), 0, w);
    }
    assert.match(await sheet.locator(".proposal-sub").innerText(), /^claude · 6 changes$/);
    // Long diffs wait behind Show, a 44px target.
    assert.equal(await sheet.locator(".proposal-line-diff").count(), 0, "long diffs folded");
    const show = sheet.getByRole("button", { name: "Show", exact: true }).first();
    assert((await show.boundingBox()).height >= 44, "Show is a 44px target");
    await show.click();
    await until(page, () => document.querySelectorAll("#proposal-sheet .proposal-line-diff .proposal-diff-row").length === 15);
    assert.match(await sheet.locator(".proposal-line-diff").first().innerText(), /• board rule 15/);
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-proposal-open.png`) });

    const onlyNeedsYouUseAttn = await page.evaluate(() => {
      const attn = getComputedStyle(document.documentElement).getPropertyValue("--attn").trim();
      const probe = document.createElement("span");
      probe.style.color = attn;
      document.body.append(probe);
      const attnRgb = getComputedStyle(probe).color;
      probe.remove();
      for (const el of document.querySelectorAll("#proposal-sheet *")) {
        if (getComputedStyle(el).color === attnRgb) return `${el.tagName}.${el.className}`;
      }
      return "";
    });
    assert.equal(onlyNeedsYouUseAttn, "", `unexpected --attn element: ${onlyNeedsYouUseAttn}`);

    // One note, sent with either answer; on a phone it and Approve stay above the keyboard.
    const note = sheet.getByLabel("Note to claude (optional), sent with your answer");
    if (size === "phone") await shortProposal(page, sheet, 512, false);
    // Past its 512 bytes the note holds both answers and says by how much
    // (T-1887); Hebrew is two bytes a letter.
    await note.fill("ש".repeat(300));
    await sheet.locator(".field-bytes").getByText("600 of 512 bytes · 88 over", { exact: true }).waitFor();
    assert.equal(await note.getAttribute("aria-invalid"), "true");
    for (const name of ["Approve", "Reject"]) assert(await sheet.getByRole("button", { name, exact: true }).isDisabled(), name);
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-proposal-note-over.png`) });
    // The store sends the note trimmed, so a trailing space counts for nothing.
    await note.fill("x".repeat(512) + " ");
    await sheet.locator(".field-bytes").getByText("512 of 512 bytes", { exact: true }).waitFor();
    assert.equal(await note.getAttribute("aria-invalid"), "false");
    for (const name of ["Approve", "Reject"]) assert(!await sheet.getByRole("button", { name, exact: true }).isDisabled(), name);
    if (size === "phone") {
      // The keyboard up: the field gives way so the count and the answers
      // stay on the sheet, seen where the page put them (T-1887 review).
      await note.focus();
      const keyboard = (h) => page.evaluate((h) => { visualViewport.height = h; visualViewport.dispatchEvent(new Event("resize")); }, h);
      await keyboard(500);
      await until(page, () => document.documentElement.dataset.keyboard === "up");
      for (const [n, said] of [[512, "512 of 512 bytes"], [560, "560 of 512 bytes · 48 over"]]) {
        await note.fill("W".repeat(n));
        await sheet.locator(".field-bytes").getByText(said, { exact: true }).waitFor();
        await page.waitForTimeout(100);
        for (const control of [sheet.locator(".field-bytes"), sheet.getByRole("button", { name: "Approve", exact: true }),
          sheet.getByRole("button", { name: "Reject", exact: true })])
          assert(await inView(control, "#proposal-sheet"), `${said}: ${await control.textContent()} on the sheet`);
      }
      await page.screenshot({ path: path.join(output, `${engineName}-${size}-proposal-note-keyboard.png`), clip: { x: 0, y: 0, width: 390, height: 500 } });
      await keyboard(844);
      await until(page, () => !document.documentElement.dataset.keyboard);
    }
    await note.fill("Start with QA today");
    assert.equal(await sheet.locator(".field-bytes").count(), 0);
    if (size === "phone") {
      await note.focus();
      await page.evaluate((h) => {
        visualViewport.height = h;
        visualViewport.dispatchEvent(new Event("resize"));
      }, 500);
      await until(page, () => document.documentElement.dataset.keyboard === "up");
      const reach = await page.evaluate(() => {
        const body = document.querySelector("#proposal-sheet .proposal-body");
        const noteRect = document.querySelector("#proposal-sheet .proposal-note-field textarea").getBoundingClientRect();
        const approve = [...document.querySelectorAll("#proposal-sheet button")].find((b) => b.textContent.trim() === "Approve").getBoundingClientRect();
        return {
          bodyTall: body.getBoundingClientRect().height >= 80,
          noteAboveKeyboard: noteRect.top >= 0 && noteRect.bottom <= 500,
          approveAboveKeyboard: approve.top >= 0 && approve.bottom <= 500,
        };
      });
      assert.deepEqual(reach, { bodyTall: true, noteAboveKeyboard: true, approveAboveKeyboard: true });
      await page.screenshot({ path: path.join(output, `${engineName}-${size}-proposal-keyboard.png`), clip: { x: 0, y: 0, width: 390, height: 500 } });
      await page.evaluate((h) => {
        visualViewport.height = h;
        visualViewport.dispatchEvent(new Event("resize"));
      }, 844);
      await until(page, () => !document.documentElement.dataset.keyboard);
    }

    // Renewed while its sheet is open (T-1859): the sheet reads revision 2,
    // and Approve names what revision 2 shows.
    const reads = await page.evaluate(() => fixture.proposalReads.length);
    await page.evaluate(() => fixture.renewP1());
    await until(page, (n) => fixture.proposalReads.length > n, reads);
    // One press approves the whole proposal.
    await page.waitForTimeout(510);
    await sheet.getByRole("button", { name: "Approve", exact: true }).click();
    await until(page, () => !document.querySelector("#proposal-sheet[open]"));
    const applyReq = await page.evaluate(() => fixture.proposalWrites.find((r) => r.op === "apply_proposal"));
    assert.deepEqual([applyReq.revision, applyReq.digest, applyReq.review_stamp], [2, "dig-p1-r2", "stamp-p1-r2"]);
    assert.equal(applyReq.note, "Start with QA today");
    assert.deepEqual(applyReq.keep, ["tag:2:QA", "col:QA", "set:QA:auto_merge", "set:REVIEW:on_merged", "doc:board", "doc:global"]);

    // Decided receipt shows Undo settings and visible "Dismiss (ends undo)".
    await until(page, () => document.querySelector('#chat [data-hand="p1"]')?.textContent.includes("Undo settings"));
    assert.match(await row.innerText(), /Dismiss \(ends undo\)/);
    assert.match(await row.innerText(), /Start with QA today/);
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-proposal-applied.png`) });
    // After a /clear the applied proposal is an earlier conversation's: the
    // conversation keeps it while Undo and Dismiss are open, delivered or not
    // (T-1866), and nothing stands over the conversation (T-1869).
    await page.evaluate(() => {
      fixture.tickets[0].person_hands.find((h) => h.id === "p1").earlier_conversation = true;
      fixture.update();
    });
    await until(page, () => document.querySelector('#chat [data-hand="p1"]')?.textContent.includes("Undo settings"));
    assert.match(await page.locator('#chat [data-hand="p1"]').innerText(), /Dismiss \(ends undo\)/);
    assert.equal(await page.locator(".ticket-hands").count(), 0, "no hands box over the conversation");
    await page.evaluate(() => {
      fixture.tickets[0].person_hands.find((h) => h.id === "p1").earlier_conversation = false;
      fixture.update();
    });
    await until(page, () => document.querySelector('#chat [data-hand="p1"]')?.textContent.includes("Undo settings"));

    // Two-proposal Notes union: p1 applied, p2 still live on Board CROWN.md -> Board stays proposed, Global clears!
    await openNotesTab();
    assert.match(await boardNoteRow.innerText(), /change proposed/, "p2 still proposes Board CROWN.md");
    assert.doesNotMatch(await globalNoteRow.innerText(), /change proposed/, "Global CROWN.md cleared once p1 applied");

    // Reject p2 with action-bound Reject note -> Board CROWN.md clears change proposed too.
    await openChatTab();
    const row2 = page.locator('#chat [data-hand="p2"]');
    await row2.getByRole("button", { name: "Review proposal", exact: true }).click();
    await sheet.waitFor();
    // The board moved since: the line says so and Approve is off, with one sentence.
    await until(page, () => document.querySelector("#proposal-sheet .proposal-blocked"));
    assert.match(await sheet.innerText(), /changed since claude asked: now 120 B/);
    assert.match(await sheet.locator(".proposal-blocked").innerText(), /The board changed since claude proposed this\./);
    assert(await sheet.getByRole("button", { name: "Approve", exact: true }).isDisabled());
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-proposal-blocked.png`) });
    if (size === "phone") await shortProposal(page, sheet, 512, true);
    await sheet.getByLabel("Note to claude (optional), sent with your answer").fill("Covered by first lane");
    const clarify = sheet.getByRole("button", { name: "Clarify…", exact: true });
    await clarify.click();
    await atLimit(sheet, sheet.getByLabel("Ask claude"), 8192, "Send question");
    await sheet.getByLabel("Ask claude").fill("Why\tthis rule?");
    await sheet.getByRole("button", { name: "Back", exact: true }).click();
    assert.equal(await sheet.locator(".proposal-note-field textarea").inputValue(), "Covered by first lane");
    await clarify.click();
    await sheet.getByRole("button", { name: "Send question" }).click();
    await until(page, () => !document.querySelector("#proposal-sheet[open]"));
    assert.deepEqual(await page.evaluate(() => fixture.handWrites.at(-1).input),
      {id:"p2",revision:1,kind:"clarify",text:"Why this rule?"});
    await page.evaluate(() => fixture.questionState("waiting", 2));
    await row2.getByText("Waiting for claude", {exact:true}).waitFor();
    assert.match(await row2.innerText(), /Why this rule/);
    // The board receipt can arrive first. The next transcript page carries
    // both the quoted prompt and the host's delivered-answer key (T-1610).
    await page.evaluate(async () => {
      const { wordsKey } = await import("./transcript.js");
      const ms = Date.now();
      const question = fixture.handWrites.at(-1).input.text;
      const text = "setup proposal p2 · revision 2\n> Tighten Board CROWN.md wording\n> 1. board crown instructions" +
        "\n\nThe person asks:\n" + question + "\n\nUpdate this proposal or withdraw it if resolved.";
      fixture.transcript.push({ at: 400, ms, kind: "prompt", text });
      fixture.handAnswers = [{ ms, words: wordsKey(text), text: question }];
      fixture.update();
    });
    const chat = page.locator("#chat");
    const once = async (stage) => {
      await chat.locator(".chat-prompt").getByText("Why this rule?", {exact:true}).waitFor();
      assert.equal((await chat.innerText()).split("Why this rule?").length - 1, 1, stage);
    };
    await once("one question while waiting");
    const prose = "I recommend a second read.";
    await page.evaluate(text => {
      fixture.transcript.push({ at: 410, ms: Date.now(), kind: "reply", text });
      fixture.update();
    }, prose);
    await chat.getByText(prose, {exact:true}).waitFor();
    await once("one question after prose");
    await page.waitForTimeout(510);
    if (await page.locator("#back").isVisible()) await page.locator("#back").click();
    else await page.locator('.ticket:visible:not([data-id="ticket-0"])').first().click();
    await row2.waitFor({state:"hidden"});
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    await chat.getByText(prose, {exact:true}).waitFor();
    await row2.getByText("Waiting for claude", {exact:true}).waitFor();
    await once("one question after reopening");
    await row2.getByRole("button", {name:"See the changes"}).click();
    await sheet.waitFor();
    assert.equal(await sheet.getByRole("button", {name:/Approve|Reject|Clarify/}).count(), 0);
    await page.keyboard.press("Escape");
    // A clear on the same seat allows one new question. If that seat
    // disappears, only Lower remains. Neither case enables a decision.
    await page.evaluate(() => fixture.questionState("waiting", 2, "clear"));
    await row2.getByRole("button", {name:"See the changes"}).click();
    await clarify.waitFor();
    assert.equal(await sheet.getByRole("button", {name:/Approve|Reject/}).count(), 0);
    await clarify.click();
    await sheet.getByLabel("Ask claude").fill("Why here?");
    await sheet.getByRole("button", {name:"Send question"}).click();
    await sheet.waitFor({state:"hidden"});
    assert.deepEqual(await page.evaluate(() => fixture.handWrites.at(-1).input),
      {id:"p2",revision:2,kind:"clarify",text:"Why here?"});
    await page.evaluate(() => fixture.questionState("waiting", 3, "gone"));
    await row2.getByRole("button", {name:"Lower", exact:true}).waitFor();
    await row2.getByRole("button", {name:"See the changes"}).click();
    await sheet.waitFor();
    assert.equal(await sheet.getByRole("button", {name:/Approve|Reject|Clarify/}).count(), 0);
    await page.keyboard.press("Escape");
    await page.evaluate(() => fixture.questionState("open", 4));
    await row2.getByRole("button", {name:"Review proposal"}).waitFor();
    await once("one question after renewal");
    await row2.getByRole("button", {name:"Review proposal"}).click();
    await sheet.getByLabel("Note to claude (optional), sent with your answer").fill("Covered by first lane");
    await sheet.getByRole("button", { name: "Reject", exact: true }).click();
    await until(page, () => !document.querySelector("#proposal-sheet[open]"));
    const rejectReq = await page.evaluate(() => fixture.proposalWrites.find((r) => r.op === "reject_proposal"));
    assert.equal(rejectReq.note, "Covered by first lane");

    await openNotesTab();
    assert.doesNotMatch(await boardNoteRow.innerText(), /change proposed/, "Board CROWN.md cleared once p2 rejected");

    // One-level confirmed Undo settings -> terminal Dismiss -> closed ("closed", never "lowered by you").
    await openChatTab();
    await row.getByRole("button", { name: "Undo settings", exact: true }).click();
    assert.match(await row.innerText(), /Restore what this proposal wrote\? Modified settings, playbooks, tiers and occupied columns stay as now\./);
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-proposal-undo-confirm.png`) });
    await page.waitForTimeout(510); // Confirm undo replaces Undo settings.
    await row.getByRole("button", { name: "Confirm undo", exact: true }).click();
    await until(page, () => document.querySelector('#chat [data-hand="p1"]')?.textContent.includes("Undone 4 of 5."));
    assert.equal(await row.getByRole("button", { name: "Undo settings" }).count(), 0);
    await page.waitForTimeout(510); // Dismiss replaces the confirmation.
    await row.getByRole("button", { name: "Dismiss", exact: true }).click();
    await until(page, () => document.querySelectorAll('#chat [data-hand="p1"] button').length === 0);
    assert.match(await row.innerText(), /Asker unavailable/);
    assert.match(await row.innerText(), /Undone 4 of 5\./);
    assert.doesNotMatch(await row.innerText(), /lowered by you/);

    // T-1836 review: this page on a host from before T-1836. Its sheet has
    // groups only, a skip made on the board, and a 2000-line CROWN.md diff
    // the answer cut at 40: the page draws plain lines (never the old
    // Skip/Clarify sheet), Approve stays off over the skip, and Show reads
    // the rest of the diff by pages.
    await page.evaluate(() => {
      const t = fixture.tickets[0];
      const full = Array.from({ length: 2000 }, (_, i) => ({ mark: "+", line: i + 1, text: `- rule ${i + 1}` }));
      let skipped = ["c1"];
      const older = () => ({
        reason: "Rules for the release train", count: 3, digest: "dig-p3", keep: ["c0", "c1", "d2"].filter((k) => !skipped.includes(k)),
        review_stamp: `stamp-p3-${skipped.length}`, can_decide: true, can_clarify: true, arms: true, impacts: [{ word: "acts by itself" }],
        skipped, counts: { applied: 3 - skipped.length, skipped: skipped.length, held: 0, refused: 0 },
        groups: [
          { head: "New column QA ∙ after REVIEW", rows: [
            { key: "c0", label: "New column", after: "QA", tick: "kept" },
            { key: "c1", label: "Auto merge", before: "off", after: "auto-merge", tick: skipped.includes("c1") ? "skipped" : "kept",
              skipped: skipped.includes("c1") }] },
          { head: "Board CROWN.md ∙ +2000 lines", doc: "crown:board", doc_rev: "rev-p3", diff_total: 2000, diff: full.slice(0, 40),
            rows: [{ key: "d2", label: "Board CROWN.md", tick: "kept" }] },
        ],
      });
      // Kept again on the board: a new revision of the hand, read again.
      let rev = 1;
      fixture.p3 = { keepAll() {
        skipped = [];
        rev = 2;
        t.person_hands.find((h) => h.id === "p3").revision = 2;
        fixture.update();
      } };
      t.person_hands.push({ id: "p3", ms: fixture.handsAt + 40 * 60000, reason: "Rules for the release train", session: t.agent.session,
        asker: "claude", kind: "proposal", setup: true, revision: 1, status: "open", waits: true, actions: [] });
      t.hand = { reason: "Rules for the release train", more: 0 };
      const prior = fixture.handleProposalOp;
      fixture.handleProposalOp = (req, answer) => {
        if (req.hand !== "p3") return prior(req, answer);
        if (req.op === "proposal") {
          answer({ result: "proposal", ticket: req.ticket, hand: "p3", revision: rev, sheet: older() });
          return true;
        }
        if (req.op === "proposal_diff") {
          fixture.proposalWrites.push(req);
          answer({ result: "proposal_diff", ticket: req.ticket, hand: "p3", revision: 1, digest: "dig-p3", doc_rev: "rev-p3", key: req.key,
            offset: req.offset, total: full.length, rows: full.slice(req.offset, req.offset + 500), revision: rev });
          return true;
        }
        if (req.op === "apply_proposal") {
          fixture.proposalWrites.push(req);
          answer({ result: "rejected", message: "held for the test" });
          return true;
        }
        return prior(req, answer);
      };
      t.noted = `p3-${Date.now()}`;
      fixture.update();
    });
    const row3 = page.locator('#chat [data-hand="p3"]');
    await until(page, () => document.querySelector('#chat [data-hand="p3"]')?.textContent.includes("Review proposal"));
    await row3.getByRole("button", { name: "Review proposal", exact: true }).click();
    await sheet.waitFor();
    await until(page, () => document.querySelector("#proposal-sheet")?.textContent.includes("Board CROWN.md ∙ +2000 lines"));
    const older = await sheet.innerText();
    for (const w of ["New column QA ∙ after REVIEW", "Auto merge", "off → auto-merge", "skipped on the board", "Board CROWN.md ∙ +2000 lines"]) {
      assert(older.includes(w), `${w}: ${older}`);
    }
    for (const w of ["Skip", "Keep", "Read diff", "Confirm"]) {
      assert.equal(await sheet.getByRole("button", { name: w }).count(), 0, w);
    }
    assert.match(await sheet.locator(".proposal-blocked").innerText(), /skipped on the board/);
    assert(await sheet.getByRole("button", { name: "Approve", exact: true }).isDisabled(), "a skip stops a whole Approve");
    await sheet.getByRole("button", { name: "Show", exact: true }).first().click();
    await until(page, () => document.querySelectorAll("#proposal-sheet .proposal-line-diff .proposal-diff-row").length === 2000);
    assert.match(await sheet.locator(".proposal-line-diff").first().innerText(), /rule 2000/);
    assert.doesNotMatch(await sheet.innerText(), /The whole diff is on the board\./);
    const pages = await page.evaluate(() => fixture.proposalWrites.filter((r) => r.op === "proposal_diff" && r.hand === "p3").map((r) => r.offset));
    assert.deepEqual(pages, [40, 540, 1040, 1540], "read on from where the answer cut");
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-proposal-older-host.png`) });
    await page.evaluate(() => fixture.p3.keepAll());
    await until(page, () => !document.querySelector("#proposal-sheet .proposal-blocked"));
    await page.waitForTimeout(510);
    await sheet.getByRole("button", { name: "Approve", exact: true }).click();
    await until(page, () => fixture.proposalWrites.some((r) => r.op === "apply_proposal" && r.hand === "p3"));
    const older_apply = await page.evaluate(() => fixture.proposalWrites.find((r) => r.op === "apply_proposal" && r.hand === "p3"));
    assert.deepEqual(older_apply.keep, ["c0", "c1", "d2"], "one press approves every change");

    assert.deepEqual(errors, []);
  } finally {
    await context.close();
  }
}



// A question has no radio to autofocus. Opening it and leaving it to read
// are distinct even if the field keeps DOM focus through the whole swipe.
async function editorScrollWalk(page) {
  const chat = page.locator("#chat");
  const hand = chat.locator('[data-hand="ask"]');
  const settle = () => page.evaluate(() => new Promise(done =>
    requestAnimationFrame(() => requestAnimationFrame(() => done()))));
  const scroll = async top => {
    await chat.evaluate((n, top) => {
      n.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaY: top - n.scrollTop }));
      n.scrollTop = top;
    }, top);
    await settle();
  };
  const gap = () => chat.evaluate(n => n.scrollHeight - n.clientHeight - n.scrollTop);
  await page.goto(origin + "/?editor-scroll");
  await page.locator('.ticket[data-id="ticket-0"]').first().waitFor();
  await page.waitForTimeout(510);
  await page.locator('.ticket[data-id="ticket-0"]').first().click();
  const answer = hand.getByRole("button", { name: "Answer", exact: true });
  await answer.waitFor();
  await scroll(300);
  await page.locator("#latest").click();
  await settle();
  assert(await gap() < 2 && await inView(answer, "#chat"), "Jump shows the collapsed question");
  await answer.click();
  const field = hand.locator("textarea");
  await field.waitFor();
  await settle();
  const send = hand.getByRole("button", { name: "Send answer" });
  const opened = await inView(send, "#chat");
  await field.focus();
  await settle();
  assert(await inView(send, "#chat"), "the focused answer fits");

  await page.evaluate(() => { fixture.holdOlder = true; });
  await scroll(0);
  await until(page, () => fixture.heldTranscript.length > 0);
  assert(await field.evaluate(el => el === document.activeElement));
  const watched = chat.getByText("Pass 24.", { exact: false });
  const y = async () => (await watched.boundingBox()).y;
  const before = await y();
  await page.evaluate(() => fixture.releaseTranscript());
  await chat.getByText("Pass 16.", { exact: false }).waitFor({ state: "attached" });
  await settle();
  const shift = await y() - before;
  const pages = await page.evaluate(() => fixture.transcriptAsks.filter(a => a.before != null).length);
  const returns = {};
  for (const tab of ["details", "notes"]) {
    await field.focus();
    await settle();
    await scroll(300);
    const top = await chat.evaluate(n => n.scrollTop);
    assert.equal(top, 300);
    assert(!await inView(send, "#chat"));
    await page.locator("#tab-" + tab).click();
    await chat.waitFor({ state: "hidden" });
    await page.locator("#tab-chat").click();
    await chat.waitFor();
    await settle();
    returns[tab] = await chat.evaluate(n => n.scrollTop) - top;
  }
  await page.evaluate(() => {
    fixture.holdOlder = false;
    fixture.releaseTranscript();
    fixture.transcript.push({ kind: "reply", text: "Below the editor. " + "More words. ".repeat(200), at: 320, ms: Date.now() });
    fixture.update();
  });
  await chat.getByText("Below the editor.", { exact: false }).waitFor({ state: "attached" });
  await scroll(await chat.evaluate(n => n.scrollHeight));
  assert(await gap() < 2, "a deliberate scroll reaches latest");
  await page.locator("#tab-details").click();
  await page.locator("#details").waitFor();
  await page.locator("#tab-chat").click();
  await chat.waitFor();
  await settle();
  assert(opened, "Answer after Jump shows Send without waiting for field focus");
  assert(Math.abs(shift) <= 0.5, `the focused prepend moved the row by ${shift}px`);
  assert.equal(pages, 1, "one scroll to zero requests one page");
  assert(await gap() < 2, "the open hand stays behind when returning to Chat at latest");

  // Keep DOM focus through Jump, as on WebKit. Typing must reclaim
  // the hand without a second focusin, even after the keyboard closes.
  const keyboard = height => page.evaluate(height => {
    visualViewport.height = innerHeight - height;
    visualViewport.dispatchEvent(new Event("resize"));
  }, height);
  await field.focus();
  await keyboard(page.viewportSize().height > 600 ? 300 : 180);
  await settle();
  assert(await gap() > 100, "the question is above newer words");
  await page.locator("#latest").evaluate(button => button.click());
  await settle();
  assert(await gap() < 2 && await field.evaluate(el => el === document.activeElement));
  await page.keyboard.insertText("Check this");
  await settle();
  assert.equal(await field.inputValue(), "Check this");
  const targeted = await hand.evaluate(row => row.classList.contains("chat-hand-target"));
  const following = await page.locator("#latest").evaluate(el => el.hidden);
  await field.blur();
  await keyboard(0);
  await settle();
  const sendVisible = await inView(send, "#chat");
  await page.evaluate(() => fixture.update());
  await settle();
  assert.deepEqual({ ...returns, targeted, following, sendVisible, stillVisible: await inView(send, "#chat") },
    { details: 0, notes: 0, targeted: true, following: false, sendVisible: true, stillVisible: true });
}

async function handsFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(handsFixture);
  await context.addInitScript(() => {
    fixture.features.push("hand_decision_v1");
    if (location.search === "?editor-scroll") {
      const visual = Object.assign(new EventTarget(), { width: innerWidth, height: innerHeight, offsetTop: 0, pageTop: 0 });
      Object.defineProperty(window, "visualViewport", { value: visual, configurable: true });
      fixture.features.push("hand_answers_v2", "notes");
      fixture.notes = { "ticket-0": ["Description", "Plan"].map(name =>
        ({ id: name, name, text: name, by: "you", at: Date.now(), rev: 1 })) };
      fixture.stampNotes();
      const t = fixture.tickets[0], now = Date.now();
      t.agent.state = "idle";
      t.hand_board = "board-a";
      t.person_hands = [{ id: "ask", session: t.agent.session, asker: t.agent.provider,
        kind: "question", actions: ["answer"], reason: "What should I check?", revision: 1,
        ms: now, status: "open", waits: true }];
      fixture.handDetails = { ask: { why: "I can check that next." } };
      fixture.transcript = Array.from({ length: 32 }, (_, i) => ({ kind: "reply", at: i * 10,
        ms: now - (32 - i) * 1000, text: "Pass " + i + ". " + "Several lines of the transcript. ".repeat(9) }));
      return;
    }
    const snapshot=fixture.snapshot.bind(fixture);
    fixture.snapshot=()=>{
      const board=snapshot();
      return {...board,tickets:board.tickets.map(t=>t.id!=="ticket-0"?t:({...t,hand_board:"board-a",person_hands:[
        ...(t.agent?.hands||[]).map(h=>({...h,session:t.agent.session,asker:t.agent.provider,kind:"plain",
          waits:!h.closed_by,status:h.closed_by?"closed":"open",action:h.closed_by?"":"lower"})),
        ...(t.handElsewhere ? [{id:"former",reason:"Review the previous session",ms:0,session:"former",asker:"codex",
          kind:"decision",status:"open",waits:true,action:""}] : []),
      ]}))};
    };
  });
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const bar = page.locator("#hand-bar");
  const main = page.locator("#hand-bar-main");
  const scrollTop = () => page.evaluate(() => document.querySelector("#chat").scrollTop);
  // Whether a row is wholly in the conversation's box, its ring included.
  const inBox = (id) => page.evaluate((id) => {
    const row = [...document.querySelectorAll("#chat [data-hand]")].find((n) => n.dataset.hand === id);
    if (!row) return false;
    const r = row.getBoundingClientRect(), b = document.querySelector("#chat").getBoundingClientRect();
    return r.top - 4 >= b.top && r.bottom + 4 <= b.bottom;
  }, id);
  const before = () => page.evaluate(() => fixture.transcriptAsks.filter((a) => a.before != null).length);
  const composerTop = () => page.evaluate(() => Math.round(document.querySelector(".composer-area").getBoundingClientRect().top));
  const open = async () => {
    await page.locator('.ticket[data-id="ticket-0"]').first().click();
    await until(page, () => document.querySelector("#selection")?.textContent.includes(fixture.tickets[0].title) &&
      document.querySelector("#chat")?.textContent.includes("Ship it?"));
  };
  // Leaving: Back or Close where the page has one; beside the list, the
  // page is left by opening another ticket.
  const leave = async () => {
    if (await page.locator("#back").isVisible()) {
      await page.waitForTimeout(510);
      await page.locator("#back").click();
    } else if (await page.locator("#close-detail").isVisible()) {
      await page.locator("#close-detail").click();
      await page.waitForTimeout(510);
    }
    else {
      await page.locator('.ticket[data-id="ticket-1"]').first().click();
      await until(page, () => document.querySelector("#selection")?.textContent.includes(fixture.tickets[1].title));
      return;
    }
    await until(page, () => !document.querySelector("#chat")?.getClientRects().length || !document.querySelector("#detail")?.getClientRects().length);
  };
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').first().waitFor();
    await open();
    // No hands: no bar, and the composer where it always is.
    await page.evaluate(() => { fixture.tickets[0].agent.state = "idle"; fixture.update(); });
    await page.waitForTimeout(200);
    assert.equal(await bar.count(), 0);
    const baseline = await composerTop();
    const watched = page.locator("#chat .chat-row").filter({ hasText: "Reply 35:" }).first();
    const screenY = async () => watched.evaluate(async row => {
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      return row.getBoundingClientRect().top;
    });
    let reading;
    if (size === "phone") {
      await watched.evaluate(row => {
        const chat = row.closest("#chat");
        chat.scrollTop += row.getBoundingClientRect().top - chat.getBoundingClientRect().top - 10;
      });
      await page.locator("#latest").waitFor();
      reading = await screenY();
      assert(reading > 0 && reading < viewport.height);
    }
    await page.evaluate(threeHands);
    await bar.waitFor();
    if (size === "phone") {
      const withHands = await screenY();
      // New rows above the reader have fractional heights, scrollTop rounds.
      assert(Math.abs(withHands - reading) <= 0.5, "the first hand bar leaves the row still");
      reading = withHands;
      const field = page.locator("#prompt");
      const initial = (await field.boundingBox()).height;
      await field.fill("one\ntwo\nthree");
      assert((await field.boundingBox()).height > initial);
      assert.equal(await screenY(), reading, "wrapping the prompt leaves the row still");
      await field.fill("");
      assert.equal(await screenY(), reading, "clearing the prompt leaves the row still");
    }
    assert.match(await main.textContent(), /3\/3\s*Ship it\?/, "the newest hand first");
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-hands-bar.png`) });
    assert(await page.locator("#hand-newer").isDisabled());
    // Every control on a phone is at least 44 px.
    for (const id of ["#hand-bar-main", "#hand-older", "#hand-newer"])
      assert((await page.locator(id).boundingBox()).height >= 44, `${id} is a 44 px press`);
    // ⌃⌃: the oldest, out of view, placed at its time near the top.
    const asked = await before();
    await page.locator("#hand-older").click();
    await page.locator("#hand-older").click();
    await until(page, () => document.querySelector('#chat [data-hand="h1"]')?.classList.contains("chat-hand-target"));
    assert.match(await main.textContent(), /1\/3/);
    assert(await page.locator("#hand-older").isDisabled(), "no step past the oldest");
    assert(await inBox("h1"), "the hand is in view, its ring whole");
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-hands-jump.png`) });
    await page.locator("#latest").waitFor();
    await page.waitForTimeout(300);
    assert.equal(await before(), asked, "a jump asks for no earlier page");
    // The agent writes more: the reader stays on the hand.
    const kept = await scrollTop();
    await page.evaluate(() => {
      const last = fixture.transcript.at(-1);
      fixture.transcript.push({ at: last.at + 10, ms: Date.now(), kind: "reply", text: "Still measuring." });
      fixture.update();
    });
    await until(page, () => document.querySelector("#chat").textContent.includes("Still measuring."));
    assert(Math.abs((await scrollTop()) - kept) <= 1, "new words do not pull the reader down");
    assert(await inBox("h1"));
    assert.match(await page.locator("#latest").textContent(), /New words/);
    // Lower it: the head stays put, the bar says it is lowered, and the
    // count keeps its place.
    const head = () => page.locator('#chat [data-hand="h1"] .chat-hand-head').boundingBox();
    const was = await head();
    await page.waitForTimeout(510);
    await page.locator('#chat [data-hand="h1"] .chat-hand-lower').click();
    await until(page, () => !document.querySelector('#chat [data-hand="h1"] .chat-hand-lower'));
    assert(Math.abs((await head()).y - was.y) <= 1, "the lowered row did not move");
    assert.match(await main.textContent(), /1\/2.*Which width/, "Lower advances to the next waiting hand");
    assert.equal(await page.locator('#chat [data-hand="h1"] .chat-hand-closed').textContent().then((t) => t.startsWith("lowered by you")), true);
    // A refused lower leaves the hand up.
    await main.click();
    await until(page, () => document.querySelector('#chat [data-hand="h2"]')?.classList.contains("chat-hand-target"));
    await page.evaluate(() => { fixture.editDisposition = "rejected"; fixture.editRefusal = "hand is not open on this ticket"; });
    await page.waitForTimeout(510);
    await page.locator('#chat [data-hand="h2"] .chat-hand-lower').click();
    await until(page, () => document.querySelector("#chat").textContent.includes("Hand not lowered"));
    assert(!(await bar.evaluate((n) => n.classList.contains("hand-bar-quiet"))), "a refused lower keeps the hand open");
    await page.evaluate(() => { fixture.editDisposition = "edited"; });
    // Quick presses end where the last one points.
    await page.locator("#hand-newer").click();
    await page.locator("#hand-older").click();
    await page.locator("#hand-newer").click();
    await until(page, () => document.querySelector('#chat [data-hand="h3"]')?.classList.contains("chat-hand-target"));
    assert.match(await main.textContent(), /2\/2/);
    // A new hand here joins the end and is said aloud.
    await page.evaluate(() => {
      fixture.tickets[0].agent.hands.push({ id: "h4", ms: Date.now(), reason: "Delete the old proof note?" });
      fixture.tickets[0].hand.more += 1;
      fixture.update();
    });
    await until(page, () => /2\/3/.test(document.querySelector("#hand-bar-main").textContent));
    assert.match(await page.locator("#hand-said").textContent(), /A new hand: Delete the old proof note\?/);
    // Another ticket raises its first hand and increments the header's mark.
    const marked = async () => Number(((await page.locator("#needs-mark").textContent().catch(() => "!0")) || "!0").slice(1));
    const beforeMark = await marked();
    const other = await page.evaluate(() => fixture.tickets.findIndex((t, i) => i > 0 && t.agent?.state !== "needs attention" && !t.hand));
    await page.evaluate((i) => {
      fixture.tickets[i].hand = { reason: "Keep the Hebrew screenshot?", more: 0 };
      fixture.update();
    }, other);
    await until(page, (count) => document.querySelector("#needs-mark")?.textContent === `!${count}`, beforeMark + 1);
    assert.equal(await page.getByText(/Hand raised · .*Keep the Hebrew screenshot/).count(), 0);
    // A hand on another session of this ticket is in this conversation
    // (T-1869): it needs you here, not elsewhere, and the mark stays.
    await page.evaluate(() => {
      fixture.tickets[0].handElsewhere = 1;
      fixture.tickets[0].hand.more += 1;
      fixture.update();
    });
    await page.locator('#chat [data-hand="former"]').waitFor();
    await page.waitForTimeout(150);
    assert.equal(await marked(), beforeMark + 1, "a hand inline on this page is not elsewhere");
    await page.locator("#needs-mark").click();
    await page.locator("#needs-sheet").waitFor();
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-hands-sheet.png`) });
    assert.equal(await page.locator("#needs-sheet .needs-row-here").count(), 0);
    assert.doesNotMatch(await page.locator("#needs-sheet").textContent(), /Review the previous session/);
    assert.match(await page.locator("#needs-sheet").textContent(), /Keep the Hebrew screenshot\?/);
    await page.keyboard.press("Escape");
    await page.locator("#needs-sheet").waitFor({ state: "detached" });
    // Terminal shows the preview while Chat keeps the waiting hands.
    await page.locator("#tab-terminal").click();
    await page.locator("#preview").waitFor();
    await until(page, () => !document.querySelector("#hand-bar"));
    assert.equal(await page.locator(".pane-transcript [data-hand]").count(), 0, "no raised-hand cards in Terminal");
    assert.equal(await page.locator("#tab-chat .tab-count-hand").textContent(), "4");
    await page.locator("#tab-chat").click();
    await bar.waitFor();
    // Another session's hand is the conversation's to show (T-1869).
    await page.locator('#chat [data-hand="former"]').waitFor();
    await page.locator('#chat [data-hand="h4"]').waitFor();
    // The hand lowered on this visit, raised before the held page, is still
    // where it stood after the Terminal tab (T-1866).
    await page.locator('#chat [data-hand="h1"] .chat-hand-closed').waitFor({ timeout: 3000 });
    // Lower the rest, leave and come back: no bar, and every lowered hand
    // whose call is on the held page still in the conversation.
    await page.evaluate(() => {
      for (const h of fixture.tickets[0].agent.hands) if (!h.closed_by) Object.assign(h, { closed_by: "person", closed_ms: Date.now() });
      fixture.tickets[0].hand = undefined;
      fixture.tickets[0].handElsewhere = 0;
      fixture.update();
    });
    await until(page, () => !document.querySelector("#hand-bar"));
    await page.waitForTimeout(510);
    await leave();
    await open();
    await page.waitForTimeout(200);
    assert.equal(await bar.count(), 0, "a new visit lists only open hands");
    assert.equal(await composerTop(), baseline, "no hands, no extra height");
    assert(await page.locator('#chat [data-hand="h3"] .chat-hand-closed').count() === 1, "lowered hands stay in the conversation");
    // A new visit leaves the closed hands raised before the held page to
    // their own page (T-1866): only the one whose call is here shows.
    assert.equal(await page.locator('#chat [data-hand="h1"], #chat [data-hand="h2"]').count(), 0, "an earlier page's closed hands wait for it");
    // Two hands, by keyboard: a step that reaches its end hands the focus to
    // the other step, which the same step turned on.
    await page.evaluate(() => {
      const now = Date.now();
      fixture.tickets[0].agent.hands.push({ id: "h5", ms: now - 2000, reason: "First of two" }, { id: "h6", ms: now - 1000, reason: "Second of two" });
      fixture.tickets[0].hand = { reason: "First of two", more: 1 };
      fixture.update();
    });
    await until(page, () => /2\/2/.test(document.querySelector("#hand-bar-main")?.textContent || ""));
    await page.locator("#hand-older").focus();
    await page.keyboard.press("Enter");
    await until(page, () => /1\/2/.test(document.querySelector("#hand-bar-main").textContent));
    await page.waitForTimeout(100);
    assert.equal(await page.evaluate(() => document.activeElement?.id), "hand-newer", "the focus moved to the other step");
    await page.keyboard.press("Enter");
    await until(page, () => /2\/2/.test(document.querySelector("#hand-bar-main").textContent));
    await page.waitForTimeout(100);
    assert.equal(await page.evaluate(() => document.activeElement?.id), "hand-older", "and back again");
    // The needs-you list closes on a press outside it.
    await page.locator("#needs-mark").click();
    await page.locator("#needs-sheet").waitFor();
    await page.locator("#prompt").click();
    await page.locator("#needs-sheet").waitFor({ state: "detached" });
    // The sheet's other ticket opens it.
    await page.locator("#needs-mark").click();
    await page.locator("#needs-sheet button.needs-row", { hasText: "Keep the Hebrew screenshot?" }).click();
    await until(page, (i) => document.querySelector("#selection")?.textContent.includes(fixture.tickets[i].title), other);
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-hands.png`) });
    if (size === "phone") await editorScrollWalk(page);
    assert.deepEqual(errors, []);
    console.log(`${engineName} ${size}: the hand bar, its steps, Lower and the needs-you list passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-${size}-hands-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

// The hand bar with the keyboard up (T-1598, a phone): folded into a chip
// beside Send that walks the hands and wraps, the field keeping its focus.
async function handKeysFlow(browser, engineName, size, viewport) {
  const context = await browser.newContext({ viewport: { width: 375, height: 667 }, hasTouch: true, colorScheme: "dark", reducedMotion: "reduce", serviceWorkers: "block" });
  await context.addInitScript(fixture);
  await context.addInitScript(handsFixture);
  await context.addInitScript(() => {
    class Visual extends EventTarget {
      constructor() {
        super();
        Object.assign(this, { width: 375, height: 667, offsetTop: 0, pageTop: 0 });
      }
      keyboard(up) {
        this.height = up ? 407 : 667;
        this.offsetTop = this.pageTop = up ? 260 : 0;
        this.dispatchEvent(new Event("resize"));
        this.dispatchEvent(new Event("scroll"));
      }
    }
    Object.defineProperty(window, "visualViewport", { value: new Visual(), configurable: true });
  });
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  const target = () => page.evaluate(() => document.querySelector("#chat .chat-hand-target")?.dataset.hand);
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="ticket-0"]').first().click();
    await until(page, () => document.querySelector("#chat")?.textContent.includes("Ship it?"));
    await page.evaluate(threeHands);
    await page.locator("#hand-bar").waitFor();
    assert.equal(await page.locator(".agent-activity").textContent(), "Waiting for you");
    await page.locator("#prompt").focus();
    await page.evaluate(() => window.visualViewport.keyboard(true));
    await until(page, () => getComputedStyle(document.querySelector("#hand-bar")).display === "none");
    const chip = page.locator("#hand-chip");
    assert(await chip.isVisible());
    // Room for the chip: nothing overflows, and every press is 44 px.
    // Room for the chip at 375 and at 320: every press inside the composer,
    // and the page never wider than the screen.
    const fits = () => page.evaluate(() => {
      const box = document.querySelector(".composer").getBoundingClientRect();
      const kids = [...document.querySelector(".composer-bar").children].filter((n) => n.getClientRects().length)
        .map((n) => [n.id || n.className, Math.round(n.getBoundingClientRect().left), Math.round(n.getBoundingClientRect().right)]);
      return { fits: kids.every(([, l, r]) => l >= box.left - 1 && r <= box.right + 1) && document.documentElement.scrollWidth <= innerWidth,
        box: [Math.round(box.left), Math.round(box.right)], kids };
    });
    for (const width of [375, 320]) {
      await page.setViewportSize({ width, height: 667 });
      await page.waitForTimeout(150);
      const fit = await fits();
      assert(fit.fits, `the composer's bar fits at ${width}: ${JSON.stringify(fit)}`);
    }
    await page.setViewportSize({ width: 375, height: 667 });
    const short = await page.evaluate(() => [...document.querySelectorAll("button, select, textarea")]
      .filter((n) => n.getClientRects().length && n.getBoundingClientRect().height < 44).map((n) => n.id || n.className));
    assert.deepEqual(short, []);
    const walked = [];
    for (let i = 0; i < 4; i++) {
      await chip.tap();
      await page.waitForTimeout(100);
      walked.push(await target());
      assert.equal(await page.evaluate(() => document.activeElement?.id), "prompt", "the field keeps the keyboard");
    }
    assert.deepEqual(walked, ["h3", "h2", "h1", "h3"]);
    await page.screenshot({ path: path.join(output, `${engineName}-hand-keys-up.png`) });
    const setVisual = (w, h, viewH) =>
      page.evaluate(
        ([vw, vh]) => {
          Object.assign(window.visualViewport, { width: vw, height: vh, offsetTop: 0, pageTop: 0 });
          window.visualViewport.dispatchEvent(new Event("resize"));
          window.visualViewport.dispatchEvent(new Event("scroll"));
        },
        [w, viewH ?? h],
      );
    // Reading above the selected hand makes it the next stop again.
    await page.setViewportSize(viewport);
    await setVisual(viewport.width, viewport.height, viewport.width <= 320 ? 280 : 440);
    const selected = page.locator('#chat [data-hand="h3"]');
    const below = () => selected.evaluate(async row => {
      await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
      return row.getBoundingClientRect().top > row.closest("#chat").getBoundingClientRect().bottom;
    });
    assert(!await below());
    await page.locator("#chat").evaluate(n => {
      n.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaY: -600 }));
      n.scrollTop -= 600;
    });
    assert(await below());
    await chip.tap();
    const stillBelow = await below();
    assert.equal(await target(), "h3", "return to the scrolled-away selection before walking older");
    assert(!stillBelow);
    await page.setViewportSize({ width: 375, height: 667 });
    await page.evaluate(() => {
      visualViewport.width = 375;
      visualViewport.keyboard(true);
    });
    // The chip shows the oldest; then the keyboard closes and the hand stays shown.
    await chip.tap();
    await chip.tap();
    await until(page, () => document.querySelector("#chat .chat-hand-target")?.dataset.hand === "h1");
    await page.evaluate(() => window.visualViewport.keyboard(false));
    await page.waitForTimeout(300);
    assert(await page.evaluate(() => {
      const row = document.querySelector('#chat [data-hand="h1"]').getBoundingClientRect(), b = document.querySelector("#chat").getBoundingClientRect();
      return row.top >= b.top && row.bottom <= b.bottom;
    }), "a resize keeps the pinned hand in view");

    // Keyboard up at 320x568 (visual viewport 280 px) with two tiers, Attach, Steer, and a single decision hand:
    // hand-bar's last 4 px stay owned when keyboard is down, single #hand-chip stays >= 44x44 when keyboard is up,
    // and Answer + question remain fully exposed in #chat (T-1925 review, plus 393x851@440 and keyboard-dismissed neighbours).
    await page.evaluate(() => {
      for (const f of ["tiers", "ask_pictures", "hand_decision_v1", "keys"])
        if (!fixture.features.includes(f)) fixture.features.push(f);
      fixture.tiers = [
        { id: "sonnet", name: "Sonnet", provider: "claude" },
        { id: "opus", name: "Opus", provider: "claude" },
      ];
      const snap = fixture.snapshot.bind(fixture);
      fixture.snapshot = () => ({ ...snap(), tiers: fixture.tiers });
      const now = Date.now();
      const t = fixture.tickets[0];
      t.agent.state = "working";
      t.agent.doing = "Checking lanes";
      t.agent.tier = "sonnet";
      t.hand_board = "board-a";
      t.person_hands = [
        {
          id: "h-lane",
          session: t.agent.session,
          asker: "claude",
          kind: "decision",
          ms: now - 1000,
          revision: 1,
          status: "open",
          waits: true,
          action: "answer_decision",
          reason: "Which lane gets the review?",
        },
      ];
      delete t.agent.hands;
      fixture.decisionOptions = ["QA", "Review"];
      t.hand = { reason: "Which lane gets the review?", more: 0 };
      fixture.transcript = [
        { at: 1, ms: now - 5000, kind: "prompt", text: "Check the lanes" },
        { at: 2, ms: now - 1000, kind: "tool", text: "mcp__mesimon__raise_hand" },
      ];
      fixture.channel().close();
    });
    await until(page, () => !!document.querySelector('#chat [data-hand="h-lane"] [data-press="open"]') && !!document.querySelector("#prompt-tier"));
    await page.setViewportSize({ width: 320, height: 568 });
    await setVisual(320, 568, 568);
    await page.waitForTimeout(100);
    // Keyboard down at 320x568: hand bar's last 4 px hit #hand-bar-main (never #prompt), and tier-pick wraps to row 2.
    const barDown = await page.evaluate(() => {
      const main = document.querySelector("#hand-bar-main");
      const prompt = document.querySelector("#prompt");
      const mr = main.getBoundingClientRect();
      const pr = prompt.getBoundingClientRect();
      const hitLast4 = document.elementFromPoint(mr.left + mr.width / 2, mr.bottom - 2);
      const hitPromptTop = document.elementFromPoint(pr.left + pr.width / 2, pr.top + 2);
      const modeR = document.querySelector(".mode-pick").getBoundingClientRect();
      const tierR = document.querySelector(".tier-pick").getBoundingClientRect();
      return {
        mainSize: [mr.width >= 44, mr.height >= 44],
        promptSize: [pr.width >= 44, pr.height >= 44],
        barOwnsLast4: main.contains(hitLast4),
        last4Owner: hitLast4?.id || hitLast4?.className || "none",
        promptOwnsTop: hitPromptTop === prompt,
        tierWrapped: tierR.top >= modeR.bottom - 1,
      };
    });
    // Keyboard up at 320x568 with visualViewport = 280 px: type "Hello", tap single #hand-chip -> Answer stays 100% exposed.
    await page.locator("#prompt").fill("Hello");
    await page.locator("#prompt").focus();
    await setVisual(320, 568, 280);
    await until(page, () => document.documentElement.dataset.keyboard === "up");
    await page.waitForTimeout(100);
    // Check before the chip can scroll the outer pane to reveal the hand.
    const chatFits = async () => {
      const bounds = await page.locator("#chat").evaluate(chat => {
        const outer = chat.closest(".detail-scroll");
        const box = chat.getBoundingClientRect();
        return { top: box.top, bottom: box.bottom, pane: outer.getBoundingClientRect().bottom,
          mascot: document.querySelector(".agent-row").getBoundingClientRect().top,
          overflow: outer.scrollHeight - outer.clientHeight, visible: visualViewport.height };
      });
      assert(bounds.bottom > bounds.top && bounds.bottom <= Math.min(bounds.pane, bounds.mascot) + 1 &&
        bounds.overflow <= 1, `the chat fits above the mascot without an outer scroll: ${JSON.stringify(bounds)}`);
    };
    await chatFits();
    await chip.tap();
    await page.waitForTimeout(120);
    const probeAnswer = () =>
      page.evaluate(() => {
        const chipEl = document.querySelector("#hand-chip");
        const cr = chipEl.getBoundingClientRect();
        const chipHit = document.elementFromPoint(cr.left + cr.width / 2, cr.top + cr.height / 2);
        const tabs = document.querySelector(".ticket-tabs").getBoundingClientRect();
        const chatTop = Math.max(tabs.bottom, document.querySelector("#chat").getBoundingClientRect().top);
        const comp = document.querySelector(".composer-area").getBoundingClientRect();
        const ans = document.querySelector('#chat [data-hand="h-lane"] [data-press="open"]');
        const ar = ans.getBoundingClientRect();
        const q = document.querySelector('#chat [data-hand="h-lane"] .chat-hand-body').getBoundingClientRect();
        const hitMid = document.elementFromPoint(ar.left + ar.width / 2, ar.top + ar.height / 2);
        const hitTop = document.elementFromPoint(ar.left + ar.width / 2, ar.top + 3);
        const hitBot = document.elementFromPoint(ar.left + ar.width / 2, ar.bottom - 3);
        const barSmall = [...document.querySelectorAll(".composer-bar button, .composer-bar select")]
          .filter((n) => n.getClientRects().length)
          .filter((n) => {
            const r = n.getBoundingClientRect();
            return r.width < 44 || r.height < 44;
          })
          .map((n) => `${n.id || n.className}(${Math.round(n.getBoundingClientRect().width)}x${Math.round(n.getBoundingClientRect().height)})`);
        return {
          chipW: Math.round(cr.width * 10) / 10,
          chipH: Math.round(cr.height * 10) / 10,
          chipOwned: chipEl.contains(chipHit),
          barSmall,
          exposedH: Math.round((Math.min(ar.bottom, comp.top) - Math.max(ar.top, chatTop)) * 10) / 10,
          questionVisible: q.top >= chatTop && q.bottom <= comp.top,
          ownsMid: ans.contains(hitMid),
          ownsTop: ans.contains(hitTop),
          ownsBot: ans.contains(hitBot),
          midOwner: hitMid?.id || hitMid?.className || "none",
          draft: document.querySelector("#prompt").value,
        };
      });
    const kb280 = await probeAnswer();
    await page.screenshot({ path: path.join(output, `${engineName}-hand-keys-stop-320.png`), clip: { x: 0, y: 0, width: 320, height: 280 } });
    assert(kb280.chipW >= 44 && kb280.chipH >= 44 && kb280.chipOwned, `single #hand-chip >= 44x44 and hit-owned: ${JSON.stringify(kb280)}`);
    assert.deepEqual(kb280.barSmall, [], `320x280 keyboard-up composer-bar controls >= 44x44: ${JSON.stringify(kb280)}`);
    const checkStop = async () => {
      const stop = page.locator(".agent-row #stop");
      assert(await stop.isEnabled());
      assert(await stop.evaluate(n => {
        const r = n.getBoundingClientRect(), row = n.parentElement.getBoundingClientRect();
        const prompt = document.querySelector("#prompt").getBoundingClientRect();
        return r.height >= 44 && r.width >= 44 && r.top >= 0 && r.bottom <= visualViewport.height &&
          r.left >= 0 && r.right <= innerWidth && row.bottom <= prompt.top &&
          n.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2)) &&
          n.parentElement.scrollWidth <= n.parentElement.clientWidth && document.documentElement.scrollWidth <= innerWidth;
      }), "Stop owns a full press above the draft, within the visual viewport");
    };
    await checkStop();
    await page.locator("#prompt").fill("Hello\nA second line\nA third line");
    await checkStop();
    const multiline = await probeAnswer();
    assert(multiline.exposedH >= 44 && multiline.ownsMid && multiline.ownsTop && multiline.ownsBot && multiline.questionVisible,
      `a multiline draft leaves Answer exposed: ${JSON.stringify(multiline)}`);
    await page.locator("#prompt").fill("Hello");
    await page.waitForTimeout(510);
    await page.locator("#stop").tap();
    await until(page, () => fixture.keys.length > 0);
    assert.deepEqual(await page.evaluate(() => fixture.keys.map(k => k.key)), ["escape"]);
    assert.equal(await page.locator("#prompt").inputValue(), "Hello");
    assert(
      kb280.exposedH >= 44 && kb280.ownsMid && kb280.ownsTop && kb280.ownsBot && kb280.questionVisible && kb280.draft === "Hello",
      `320x280 keyboard-up Answer and question fully reachable: ${JSON.stringify(kb280)}`,
    );
    assert.deepEqual(
      barDown,
      { mainSize: [true, true], promptSize: [true, true], barOwnsLast4: true, last4Owner: barDown.last4Owner, promptOwnsTop: true, tierWrapped: true },
      `320x568 keyboard-down hand-bar & prompt ownership: ${JSON.stringify(barDown)}`,
    );
    // Wider keyboard-up neighbour: 393x851 with 440 px visible.
    await page.setViewportSize({ width: 393, height: 851 });
    await setVisual(393, 851, 440);
    await page.waitForTimeout(100);
    const kb440 = await probeAnswer();
    await chatFits();
    await checkStop();
    assert(kb440.exposedH >= 44 && kb440.ownsMid && kb440.ownsTop && kb440.ownsBot, `393x440 neighbour Answer reachable: ${JSON.stringify(kb440)}`);
    // Dismissed-keyboard neighbour at 320x568.
    await page.setViewportSize({ width: 320, height: 568 });
    await page.evaluate(() => document.activeElement?.blur());
    await setVisual(320, 568, 568);
    await until(page, () => document.documentElement.dataset.keyboard !== "up");
    await page.waitForTimeout(100);
    await chatFits();
    const kbDown = await page.evaluate(() => {
      const tabs = document.querySelector(".ticket-tabs").getBoundingClientRect();
      const comp = document.querySelector(".composer-area").getBoundingClientRect();
      const ans = document.querySelector('#chat [data-hand="h-lane"] [data-press="open"]');
      const ar = ans.getBoundingClientRect();
      return {
        exposedH: Math.min(ar.bottom, comp.top) - Math.max(ar.top, tabs.bottom),
        owned: ans.contains(document.elementFromPoint(ar.left + ar.width / 2, ar.top + ar.height / 2)),
        draft: document.querySelector("#prompt").value,
      };
    });
    assert(kbDown.exposedH >= 44 && kbDown.owned && kbDown.draft === "Hello", `320x568 keyboard-dismissed Answer reachable: ${JSON.stringify(kbDown)}`);
    await checkStop();
    await page.screenshot({ path: path.join(output, `${engineName}-hand-keys.png`) });
    assert.deepEqual(errors, []);
    console.log(`${engineName}: the hand chip walks with the keyboard up passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-hand-keys-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

async function layoutBatch1Flow(browser, engineName) {
  const context = await browser.newContext({
    viewport: { width: 430, height: 932 },
    colorScheme: "dark",
    reducedMotion: "reduce",
    serviceWorkers: "block",
  });
  await context.addInitScript(fixture);
  await context.addInitScript(() => {
    for (const f of ["transcript", "tiers", "rename", "move", "tag", "notes", "keys"])
      if (!window.fixture.features.includes(f)) window.fixture.features.push(f);
    window.fixture.columns = ["RAISE HAND V2", "TODO", "IN PROGRESS", "♛ CROWN WORK", "REVIEW", "DONE"];
    window.fixture.defaultColumn = "TODO";
    window.fixture.tiers = [
      { id: "sonnet", name: "Sonnet", provider: "claude" },
      { id: "opus", name: "Opus", provider: "claude" },
    ];
    const baseSnapshot = window.fixture.snapshot.bind(window.fixture);
    window.fixture.snapshot = () => ({
      ...baseSnapshot(),
      columns: window.fixture.columns,
      default_column: window.fixture.defaultColumn,
      tiers: window.fixture.tiers,
    });
    const now = Date.now();
    window.fixture.tickets = [
      {
        id: "t-807",
        key: "T-807",
        title: "coordinator",
        column: "♛ CROWN WORK",
        crown: true,
        crowned: { action: "woke", at: now - 33 * 60000 },
        tags: [],
        agent: { session: "s-807", provider: "claude", state: "working", since: 33 * 60, promptable: true },
        hand: {
          reason:
            "Waiting on owner decision across a long raised-hand summary that previously wrapped into fourteen narrow lines inside Column 1 while leaving seventy percent of the card empty.",
          more: 1,
        },
      },
      {
        id: "t-worker",
        key: "T-1596",
        title: "Scout remote control layout and touch polish",
        column: "IN PROGRESS",
        crowned: { action: "started", at: now - 5 * 60000 },
        tags: [
          { group: 1, name: "IMPROVEMENT", tint: 1 },
          { group: 2, name: "RESEARCH", tint: 2 },
          { group: 3, name: "REMOTE CONTROL", tint: 3 },
        ],
        notes: 2,
        noted: "stamp-w",
        agent: { session: "s-worker", provider: "claude", state: "working", tier: "opus", since: 300, promptable: true },
      },
      {
        id: "t-sleep",
        key: "T-900",
        title: "Phase two parked session",
        column: "TODO",
        tags: [{ group: 1, name: "BUG", tint: 3 }],
        notes: 3,
        noted: "stamp-s",
        agent: { session: "s-sleep", provider: "claude", state: "sleeping", since: 600, promptable: false },
      },
      {
        id: "t-empty",
        key: "T-901",
        title: "Agentless ticket with three tags on phone",
        column: "TODO",
        tags: [
          { group: 1, name: "IMPROVEMENT", tint: 1 },
          { group: 2, name: "RESEARCH", tint: 2 },
        ],
        agent: null,
      },
    ];
    window.fixture.notes["t-worker"] = [
      { id: "nw-1", name: "Description", by: "you", at: now - 1000, rev: 1, text: "Initial brief" },
      { id: "nw-2", name: "Audit", by: "agent", at: now - 500, rev: 1, text: "Second note" },
    ];
  });
  await context.route("**/pkg/mesimon_web.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
  );
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  try {
    await page.goto(origin);
    await until(page, () => !document.querySelector("#pair").disabled);
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.locator('.ticket[data-id="t-807"]').waitFor();

    // L1, L2, C1 (T-1596): check card-hand full-width 2-line clamp, +1 visibility, title room, and single crown glyph across 430x932, 768x1024, and 1440x950.
    for (const vp of [
      { width: 430, height: 932 },
      { width: 768, height: 1024 },
      { width: 1440, height: 950 },
    ]) {
      await page.setViewportSize(vp);
      const m = await page.evaluate(() => {
        const card = document.querySelector('.ticket[data-id="t-807"]');
        const face = card.querySelector(".face");
        const title = card.querySelector(".ticket-title");
        const hand = card.querySelector(".card-hand");
        const handText = card.querySelector(".card-hand-text");
        const more = card.querySelector(".card-hand-more");
        const crownWords = card.querySelectorAll(".crown-word").length;
        const lh = parseFloat(getComputedStyle(handText).lineHeight) || 18;
        const worker = document.querySelector('.ticket[data-id="t-worker"]');
        const workerAgeShown = worker?.querySelector(".crown-word-age")
          ? getComputedStyle(worker.querySelector(".crown-word-age")).display !== "none"
          : false;
        return {
          faceW: face.getBoundingClientRect().width,
          handW: hand.getBoundingClientRect().width,
          handH: hand.getBoundingClientRect().height,
          lh,
          moreW: more.getBoundingClientRect().width,
          moreRight: more.getBoundingClientRect().right,
          faceRight: face.getBoundingClientRect().right,
          titleW: title.getBoundingClientRect().width,
          crownWords,
          workerAgeShown,
        };
      });
      assert(m.handW >= m.faceW * 0.9, `${vp.width}: card-hand spans full face width (${m.handW}/${m.faceW})`);
      assert(m.handH <= m.lh * 2.6, `${vp.width}: card-hand clamps to <= 2 lines (${m.handH}px vs lh ${m.lh}px)`);
      assert(m.moreW > 12 && m.moreRight <= m.faceRight + 1.5, `${vp.width}: +1 remains visible (${m.moreW}px)`);
      assert(m.titleW >= 140, `${vp.width}: T-807 title keeps room (${m.titleW}px)`);
      assert.equal(m.crownWords, 0, `${vp.width}: crowned card omits redundant CrownWord`);
      assert.equal(m.workerAgeShown, false, `${vp.width}: duplicate CrownWord age omitted when matching stateAge`);
    }

    // L5 (N4): on 768x1024 portrait tablet, .composer-area container query hides .mode-help while #attach-menu still opens cleanly.
    await page.setViewportSize({ width: 768, height: 1024 });
    await page.waitForTimeout(510); // This card now covers the phone's Connect point.
    await page.locator('.ticket[data-id="t-worker"]').click();
    await page.locator("#prompt-tier").waitFor();
    assert.equal(await page.evaluate(() => getComputedStyle(document.querySelector(".mode-help")).display), "none");
    assert.equal(await page.locator("#prompt-tier").inputValue(), "opus", "promptTier falls back to ticket.agent.tier");
    await page.evaluate(() => {
      delete fixture.tickets[1].agent.tier;
      fixture.update();
    });
    await until(page, () => document.querySelector("#prompt-tier")?.value === "");
    assert.equal(await page.locator('#prompt-tier option[value=""]').textContent(), "Default");
    await page.evaluate(() => {
      fixture.tickets[1].agent.tier = "opus";
      fixture.update();
    });

    // L7: at 390x844 phone, Board skips empty col 0 ("RAISE HAND V2") to non-empty default/first ("TODO") and marks .column-tabs edge fade.
    await page.setViewportSize({ width: 390, height: 844 });
    if (await page.locator("#back").isVisible()) await page.locator("#back").click();
    await pressMode(page, "board");
    await until(page, () => document.querySelector('.column-tab[aria-pressed="true"]')?.dataset.column === "TODO");
    assert(
      ["right", "both"].includes(await page.locator(".column-tabs").getAttribute("data-fade")),
      "overflowing .column-tabs sets data-fade",
    );
    await pressMode(page, "agents");

    // L4, P3, P4 & R5 (15-theme contrast + single-accent sweep): at 375x667 phone on t-worker.
    await page.setViewportSize({ width: 375, height: 667 });
    await page.locator('.ticket[data-id="t-worker"]').click();
    await page.locator("#selection").waitFor({ state: "visible" });
    // The old second line moved into the sheet. All three tags must
    // fit whole there even at zoom, and no header button steals title space.
    for (const width of [375, 195]) {
      await page.setViewportSize({ width, height: 667 });
      const head = await page.evaluate(() => {
        const box = (id) => document.querySelector(id).getBoundingClientRect();
        const back = box("#back"), title = box("#card-line"), chip = box("#detail-link");
        return {
          compact: innerWidth < 320 || (box(".detail-head").height === 64 && title.right <= chip.left && chip.right <= innerWidth),
          fits: back.right <= title.left && title.width >= 44 && title.right <= innerWidth,
          targets: [back, title, chip].every(r => r.height >= 44 && r.width >= 44),
        };
      });
      assert.deepEqual(head, { compact: true, fits: true, targets: true }, "one compact header at " + width);
      await page.locator("#card-line").click();
      const whole = await page.locator("#card-sheet .tag-chip[aria-pressed=true]").evaluateAll(nodes =>
        nodes.filter(n => n.scrollWidth <= n.clientWidth + 1).map(n => n.textContent));
      assert.deepEqual(whole.sort(), ["IMPROVEMENT", "REMOTE CONTROL", "RESEARCH"]);
      await page.locator("#card-done").click();
    }

    // Strict 44 px + hit-ownership check across Chat, Notes, and Details at 393x851 and 320x568 (T-1925 review).
    const auditEditable = async (where, w, h) => {
      await page.setViewportSize({ width: w, height: h });
      await page.waitForTimeout(60);
      const check = await page.evaluate(() => {
        const small = [...document.querySelectorAll("button, a[href], input:not([type=hidden]), textarea, select, summary")]
          .filter((n) => {
            if (!n.getClientRects().length || getComputedStyle(n).visibility === "hidden") return false;
            const r = n.getBoundingClientRect();
            return r.height < 44 || r.width < 44;
          })
          .map((n) => `${n.id || n.className}(${Math.round(n.getBoundingClientRect().width * 10) / 10}x${Math.round(n.getBoundingClientRect().height * 10) / 10})`);
        const stolen = [];
        for (const el of document.querySelectorAll("#back, #details-rename, #detail-link, #needs-mark, #card-line, #line-open, .ticket-tabs button")) {
          if (!el.getClientRects().length) continue;
          const r = el.getBoundingClientRect();
          const ix = Math.min(3, r.width / 4);
          const iy = Math.min(3, r.height / 4);
          for (const [tag, x, y] of [
            ["mid", r.left + r.width / 2, r.top + r.height / 2],
            ["top", r.left + r.width / 2, r.top + iy],
            ["bot", r.left + r.width / 2, r.bottom - iy],
            ["left", r.left + ix, r.top + r.height / 2],
            ["right", r.right - ix, r.top + r.height / 2],
          ]) {
            const hit = document.elementFromPoint(x, y);
            if (!hit || (!el.contains(hit) && !hit.contains(el))) {
              stolen.push(`${el.id || el.textContent.trim()}:${tag}->${hit?.id || hit?.closest("[id]")?.id || hit?.className || "none"}`);
            }
          }
        }
        return { small, stolen, scrollWidth: document.documentElement.scrollWidth, innerWidth };
      });
      assert.deepEqual(check.small, [], `layout-batch1 ${where} at ${w}x${h}: every control >= 44 px`);
      assert.deepEqual(check.stolen, [], `layout-batch1 ${where} at ${w}x${h}: every header/tab control owns its hit box`);
      assert(check.scrollWidth <= check.innerWidth, `layout-batch1 ${where} at ${w}x${h}: no sideways scroll`);
    };
    for (const [w, h] of [[393, 851], [320, 568]]) {
      await page.locator("#tab-chat").click();
      await auditEditable("Chat", w, h);
      await page.locator("#tab-notes").click();
      await page.locator("#notes-list").waitFor({ state: "visible" });
      await auditEditable("Notes", w, h);
      await page.locator("#tab-details").click();
      await page.locator(".details-pane").waitFor({ state: "visible" });
      await auditEditable("Details", w, h);
    }
    // Read-only header neighbour at 320x568: static title and #line-open also keep >= 44 px and full hit ownership.
    await page.evaluate(() => {
      window.prevBatchFeatures = [...fixture.features];
      fixture.features = fixture.features.filter((f) => f !== "rename" && f !== "move" && f !== "tag");
      fixture.channel().close();
    });
    await until(page, () => !document.querySelector("#rename") && !!document.querySelector("#line-open"));
    await page.locator("#tab-chat").click();
    await auditEditable("Chat-readonly", 320, 568);
    await page.evaluate(() => {
      fixture.features = window.prevBatchFeatures;
      fixture.channel().close();
    });
    await page.locator("#card-line").waitFor();
    await page.locator("#tab-details").click();
    await page.locator("#details-rename").waitFor();
    await page.setViewportSize({ width: 375, height: 667 });

    // P3: PaneBar buttons >= 44px height.
    await page.locator("#tab-notes").click();
    await page.locator("#notes .note-row").first().click();
    await page.locator("#pane-bar").waitFor({ state: "visible" });
    const paneHeights = await page.evaluate(() => ({
      nameH: document.querySelector("#pane-name").getBoundingClientRect().height,
      nextH: document.querySelector("#pane-next").getBoundingClientRect().height,
    }));
    assert(paneHeights.nameH >= 44 && paneHeights.nextH >= 44, `PaneBar buttons >= 44px (${JSON.stringify(paneHeights)})`);

    // P4 + R5: Terminal tab .keys-prompt uses --ink3 when working and --attn only when needs-attention, with >= 4.5:1 AA contrast across all 15 themes.
    await page.locator("#tab-terminal").click();
    await page.locator(".keys-prompt").waitFor({ state: "visible" });
    for (const sel of ["#keys-send", '.key[data-key="escape"]']) {
      const loc = page.locator(sel);
      const box = await loc.boundingBox();
      const rest = await loc.evaluate((el) => getComputedStyle(el).transform);
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      await page.mouse.down();
      const held = await loc.evaluate((el) => getComputedStyle(el).transform);
      await page.mouse.move(0, 0);
      await page.mouse.up();
      assert.notEqual(held, rest, `${sel} responds to a press`);
    }
    for (const [w, h] of [[393, 851], [320, 568]]) {
      await page.setViewportSize({ width: w, height: h });
      const termFit = await page.evaluate(() => ({
        small: [...document.querySelectorAll(".keys-area button, .keys-area input")]
          .filter((n) => n.getClientRects().length && (n.getBoundingClientRect().height < 44 || n.getBoundingClientRect().width < 44))
          .map((n) => n.id || n.className),
        scrollWidth: document.documentElement.scrollWidth,
        innerWidth,
      }));
      assert.deepEqual(termFit.small, [], `Terminal keys >= 44 px at ${w}x${h}`);
      assert(termFit.scrollWidth <= termFit.innerWidth, `Terminal fits at ${w}x${h}`);
    }
    // Normal motion + real touch-down press check (alongside reducedMotion: "reduce" neighbour on the main context).
    assert(
      await page.locator("#tab-terminal").evaluate((el) => parseFloat(getComputedStyle(el).transitionDuration) <= 0.002),
      "reduced-motion neighbour zeroes press transition duration",
    );
    const touchCtx = await browser.newContext({
      viewport: { width: 393, height: 851 },
      hasTouch: true,
      colorScheme: "dark",
      reducedMotion: "no-preference",
      serviceWorkers: "block",
    });
    try {
      await touchCtx.addInitScript(fixture);
      await touchCtx.route("**/pkg/mesimon_web.js", (route) =>
        route.fulfill({ contentType: "text/javascript", body: fakeCrypto }),
      );
      const tp = await touchCtx.newPage();
      let passiveTouchRegistered = false;
      await tp.addInitScript(() => {
        const orig = Document.prototype.addEventListener;
        Document.prototype.addEventListener = function (type, fn, opts) {
          if (type === "touchstart" && opts && opts.passive === true) window.hasPassiveTouchStart = true;
          return orig.call(this, type, fn, opts);
        };
      });
      await tp.goto(origin);
      await until(tp, () => !document.querySelector("#pair").disabled);
      passiveTouchRegistered = await tp.evaluate(() => !!window.hasPassiveTouchStart);
      assert(passiveTouchRegistered, "document registers passive touchstart listener for iOS :active");
      const dur = await tp.locator("#pair").evaluate((el) => parseFloat(getComputedStyle(el).transitionDuration));
      assert(dur >= 0.1, `normal motion keeps press transition duration (${dur}s)`);
      await tp.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
      await tp.getByRole("button", { name: "Connect", exact: true }).click();
      await tp.locator("#board-mode").waitFor();
      await tp.evaluate(() => {
        window.touchStarts = 0;
        document.addEventListener("touchstart", () => { window.touchStarts++; }, { passive: true });
      });
      const tb = await tp.locator("#board-mode").boundingBox();
      const restT = await tp.locator("#board-mode").evaluate((el) => getComputedStyle(el).transform);
      await tp.mouse.move(tb.x + tb.width / 2, tb.y + tb.height / 2);
      await tp.mouse.down();
      await until(tp, (r) => getComputedStyle(document.querySelector("#board-mode")).transform !== r, restT);
      await tp.mouse.move(0, 0);
      await tp.mouse.up();
      await tp.touchscreen.tap(tb.x + tb.width / 2, tb.y + tb.height / 2);
      assert((await tp.evaluate(() => window.touchStarts)) > 0, "touch tap triggers passive touchstart listener");
    } finally {
      await touchCtx.close();
    }
    await page.setViewportSize({ width: 375, height: 667 });
    const themeCheck = await page.evaluate(async () => {
      const { THEMES } = await import("./themes.js");
      const parseRgb = (s) => {
        const m = s.match(/rgba?\(([^)]+)\)/);
        if (!m) return [0, 0, 0];
        return m[1].split(/[,\s/]+/).filter(Boolean).slice(0, 3).map(Number);
      };
      const lum = ([r, g, b]) => {
        const f = (c) => {
          const v = c / 255;
          return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
        };
        return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
      };
      const ratio = (a, b) => {
        const l1 = lum(parseRgb(a));
        const l2 = lum(parseRgb(b));
        return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
      };
      const failures = [];
      const promptEl = document.querySelector(".keys-prompt");
      const lineEl = document.querySelector(".keys-line");
      for (const t of THEMES) {
        document.documentElement.dataset.theme = t.id;
        const promptColor = getComputedStyle(promptEl).color;
        const lineBg = getComputedStyle(lineEl).backgroundColor;
        const c = ratio(promptColor, lineBg);
        if (c < 4.5) failures.push(`${t.id}: keys-prompt contrast ${c.toFixed(2)}`);
        if (promptEl.classList.contains("keys-prompt-attn")) failures.push(`${t.id}: unexpected keys-prompt-attn`);
      }
      return failures;
    });
    assert.deepEqual(themeCheck, []);
    await page.evaluate(() => {
      fixture.tickets[1].agent.state = "needs attention";
      fixture.update();
    });
    await until(page, () => document.querySelector(".keys-prompt")?.classList.contains("keys-prompt-attn"));

    // L3 & L6: open t-sleep offline, then reconnect to check the sleeping shin.
    await page.waitForTimeout(510);
    await page.locator("#back").click();
    const cardHandThemeFailures = await page.evaluate(async () => {
      const { THEMES } = await import("./themes.js");
      const parseRgb = (s) => {
        const m = s.match(/rgba?\(([^)]+)\)/);
        if (!m) return [0, 0, 0];
        return m[1].split(/[,\s/]+/).filter(Boolean).slice(0, 3).map(Number);
      };
      const lum = ([r, g, b]) => {
        const f = (c) => {
          const v = c / 255;
          return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
        };
        return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
      };
      const ratio = (a, b) => {
        const l1 = lum(parseRgb(a));
        const l2 = lum(parseRgb(b));
        return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
      };
      const effectiveBg = (node) => {
        for (let cur = node; cur; cur = cur.parentElement) {
          const bg = getComputedStyle(cur).backgroundColor;
          if (bg && bg !== "transparent" && bg !== "rgba(0, 0, 0, 0)") return bg;
        }
        return getComputedStyle(document.documentElement).backgroundColor;
      };
      const card = document.querySelector('.ticket[data-id="t-807"]');
      const hand = card.querySelector(".card-hand");
      const failures = [];
      for (const t of THEMES) {
        document.documentElement.dataset.theme = t.id;
        const c = ratio(getComputedStyle(hand).color, effectiveBg(hand));
        if (c < 4.5) failures.push(`${t.id}: card-hand contrast ${c.toFixed(2)}`);
      }
      return failures;
    });
    assert.deepEqual(cardHandThemeFailures, []);

    await pressMode(page, "find");
    // B2: on an agent-less phone ticket (375x667), the title must not steal `#back` or `#detail-link`'s bottom 10px hit-box.
    await page.locator('.ticket[data-id="t-empty"]').click();
    await page.locator("#selection").waitFor({ state: "visible" });
    const hitTargets = await page.evaluate(() => {
      const back = document.querySelector("#back").getBoundingClientRect();
      const more = document.querySelector("#detail-link").getBoundingClientRect();
      const atBackBottom = document.elementFromPoint(back.left + back.width / 2, back.bottom - 2)?.closest("button")?.id;
      const atMoreBottom = document.elementFromPoint(more.left + more.width / 2, more.bottom - 2)?.closest("button")?.id;
      return { atBackBottom, atMoreBottom };
    });
    assert.deepEqual(hitTargets, { atBackBottom: "back", atMoreBottom: "detail-link" });
    assert.equal(await page.locator(".agent-row").count(), 0, "no agent, no row");
    await page.locator("#back").click();

    // Go offline (away) BEFORE opening t-sleep so neither its transcript nor its 3 notes are cached in memory.
    await context.setOffline(true);
    await page.evaluate(() => {
      fixture.relayDown = true;
      fixture.channel()?.close();
    });
    await until(page, () => document.querySelector("#shell")?.dataset.link !== "live");

    await page.locator('.ticket[data-id="t-sleep"]').click();
    await page.locator("#selection").waitFor({ state: "visible" });
    assert.equal(await page.locator(".agent-row .shin").getAttribute("data-anim"), "stale");
    assert.equal(await page.locator(".agent-row time, .detail-head .shin").count(), 0);
    assert.equal(await page.locator(".agent-activity").textContent(), "Sleeping");
    assert.equal(await page.locator(".agent-row .shin-z").count(), 0, "the stale face has no z");
    assert.equal(await page.locator("#tab-terminal").isDisabled(), true, "tab-terminal disabled away");
    assert.equal(await page.locator("#tab-terminal").evaluate((el) => el.classList.contains("on")), false);
    assert.equal(await page.locator("#tab-chat").isVisible(), true, "KEPT_FEATURES.transcript keeps Chat tab away");
    assert.equal(await page.locator("#chat .chat-empty").textContent(), "Conversation needs your terminal.");
    assert.equal(await page.locator("#tab-notes .tab-count").textContent(), "3", "unread collapsed notes badge shows 3");

    await context.setOffline(false);
    await page.evaluate(() => {
      fixture.relayDown = false;
      dispatchEvent(new Event("online"));
    });
    const checkSleep = async (where) => {
      const face = page.locator(where + ' .shin[data-anim="sleeping"]');
      await face.waitFor();
      const z = face.locator(".shin-z:not(.shin-z2)");
      assert(await z.isVisible(), "sleep has a visible z");
      assert.equal(await face.locator(".shin-z2").evaluate(n => getComputedStyle(n).display), "none");
      const title = await page.locator("#selection").boundingBox();
      const mark = await z.boundingBox();
      assert(mark.y >= title.y + title.height - 0.5, "sleep mark clears the title");
      assert.equal(mark.y, (await face.boundingBox()).y, "the first z stays level with the shin");
    };
    await checkSleep(".agent-row");
    await page.locator("#tab-details").click();
    await checkSleep(".detail-shin");
    await page.locator("#tab-chat").click();
    const checkEdges = async (selector, expected) => {
      for (const dir of ["ltr", "rtl"]) {
        const edges = await page.locator(selector).evaluate((row, dir) => {
          row.dir = dir;
          const style = getComputedStyle(row);
          const z = row.querySelector(".shin-z");
          return [style.paddingInlineStart, style.paddingInlineEnd, z && getComputedStyle(z).insetInlineEnd];
        }, dir);
        assert.deepEqual(edges, expected, selector + " " + dir);
      }
    };
    await checkEdges(".agent-row", ["8px", "0px", "-5px"]);
    await page.evaluate(() => {
      Object.assign(fixture.tickets.find(t => t.id === "t-sleep").agent, { state: "working", doing: "Testing" });
      fixture.update();
    });
    await checkEdges(".agent-row.running", ["14px", "2px", null]);

    assert.deepEqual(errors, []);
    console.log(`${engineName}: Batch 1 card-hand clamp, container queries, header grid, tier fallback, offline tabs, and 15-theme sweep passed`);
  } catch (error) {
    await page.screenshot({ path: path.join(output, `${engineName}-layout-batch1-failure.png`) });
    throw error;
  } finally {
    await context.close();
  }
}

const engines = { chromium, webkit };
const [phoneW, phoneH] = (process.env.MESOPHON_PHONE_VIEWPORT || "").split("x").map(Number);
const viewports = {
  desktop: { width: 1440, height: 950 },
  tablet: { width: 900, height: 900 },
  phone: phoneW > 0 && phoneH > 0 ? { width: phoneW, height: phoneH } : { width: 390, height: 844 },
};
// Exercise the served page with the negotiated host contract. Only transport is faked.
// Directly answer an older hand in a conversation short enough to follow its tail.
async function shortDecisionChat(context, size) {
  const page = await context.newPage();
  try {
    await page.goto(origin + "/?short-decisions");
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    const lane = page.locator('#chat [data-hand="lane"]');
    await lane.getByRole("button", { name: "Answer", exact: true }).click();
    await lane.getByRole("radio", { name: "QA", exact: true }).check();
    const read = hand => hand.evaluate(async row => {
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      const chat = row.closest("#chat").getBoundingClientRect();
      const question = row.querySelector(".chat-hand-body").getBoundingClientRect();
      const controls = row.querySelector(".decision-confirm-controls").getBoundingClientRect();
      const bottom = Math.min(chat.bottom, visualViewport.height);
      return {
        question: question.top >= chat.top && question.bottom <= bottom,
        controls: controls.top >= chat.top && controls.bottom <= bottom,
        fits: controls.bottom - question.top <= bottom - chat.top,
        count: document.querySelector(".hand-bar-count").textContent,
        words: document.querySelector(".hand-bar-words").textContent,
      };
    });
    const expected = { question: true, controls: true, fits: true, count: "1/4", words: "Which lane gets the review?" };
    assert.deepEqual(await read(lane), expected, "direct pick keeps the short decision and its bar together");
    if (size === "phone") {
      await lane.getByRole("textbox", { name: "Optional note" }).fill("Run the smoke test first.");
      const resize = height => page.evaluate(h => {
        visualViewport.height = h;
        visualViewport.dispatchEvent(new Event("resize"));
      }, height);
      await resize(500);
      await until(page, () => document.documentElement.dataset.keyboard === "up");
      assert.deepEqual(await read(lane), expected, "the short decision fits above the keyboard");

      await resize(844);
      await lane.getByRole("button", { name: "Close", exact: true }).click();
      await page.evaluate(() => { fixture.decisionOptions = Array.from({ length: 9 }, (_, i) => `Review the proposal with working group ${i + 1}`); });
      const reviewer = page.locator('#chat [data-hand="reviewer"]');
      await reviewer.getByRole("button", { name: "Answer", exact: true }).click();
      await reviewer.getByRole("radio").first().check();
      await reviewer.getByRole("textbox", { name: "Optional note" }).fill("Hold for review.");
      await resize(500);
      await until(page, () => document.documentElement.dataset.keyboard === "up");
      const tall = await read(reviewer);
      assert(!tall.fits && tall.controls, "a tall list keeps the note and Send above the keyboard");
    }
  } finally { await page.close(); }
}

// Whether a control is where the person sees it: inside `box` and the
// visual viewport, the topmost thing at its centre (nothing over it), and
// not see-through (a disabled button's 0.45 passes; a faded-out one fails).
async function inView(locator, box) {
  return locator.evaluate((el, box) => {
    const r = el.getBoundingClientRect();
    const b = el.closest(box)?.getBoundingClientRect() || { top: 0, bottom: innerHeight };
    const bottom = Math.min(b.bottom, visualViewport.height);
    const top = el.ownerDocument.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    let seen = 1;
    for (let at = el; at; at = at.parentElement) seen *= Number(getComputedStyle(at).opacity);
    return r.top >= b.top - 1 && r.bottom <= bottom + 1 && !!top && (el === top || el.contains(top)) &&
      seen >= 0.4 && getComputedStyle(el).visibility === "visible";
  }, box);
}

async function fullNoteWalk(context) {
  const page = await context.newPage();
  try {
    await page.goto(origin + "/?answer=step&pill&large-note");
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    for (const id of ["lane", "reviewer"]) {
      const row = page.locator('#chat [data-hand="' + id + '"]');
      await row.getByRole("button", {name:"Answer",exact:true}).click();
      await page.waitForTimeout(510); // The first choice or report button can replace Answer.
      if (id === "lane") await row.getByRole("radio").first().check();
      else await row.getByRole("button", {name:"I’ve done it",exact:true}).click();
      const note = row.getByRole("textbox", {name:"Optional note"});
      await atLimit(row, note, 2048, "Send");
      const prefix = id === "lane" ? "ש".repeat(1022) + "x" : "x".repeat(2045);
      await note.fill(prefix);
      await page.keyboard.insertText("A\r\nB");
      await row.getByText("2,048 of 2,048 bytes", {exact:true}).waitFor();
      await row.getByRole("button", {name:"Send",exact:true}).click();
      const receipt = row.locator(".hand-receipt").getByText(prefix + "A B", {exact:true});
      await receipt.waitFor();
      assert(await receipt.evaluate(el => el.scrollWidth <= el.clientWidth + 1), "note wraps within receipt");
      assert.equal(await page.evaluate(() => fixture.handWrites.at(-1).input.note), prefix + "A B");
    }
  } finally { await page.close(); }
}

// A decision's note is one line of at most 512 bytes (T-1887): the person
// sees the count near the limit and why Send is off past it, the whole note
// stays readable, and the draft survives until it fits and goes.
async function longNoteWalk(context, engine, size) {
  const page = await context.newPage();
  try {
    await page.goto(origin);
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    const lane = page.locator('#chat [data-hand="lane"]');
    await lane.getByRole("button", { name: "Answer", exact: true }).click();
    if (size === "phone") await page.waitForTimeout(510); // QA opens over Answer.
    await lane.getByRole("radio", { name: "QA", exact: true }).check();
    const note = lane.getByRole("textbox", { name: "Optional note" });
    const send = lane.getByRole("button", { name: "Send", exact: true });
    const count = lane.locator(".decision-confirm .field-bytes");
    const shot = async name => {
      await (await lane.locator(".decision-confirm").count() ? lane.locator(".decision-confirm") : lane)
        .evaluate(el => el.scrollIntoView({ block: "center" }));
      await page.screenshot({ path: path.join(output, `${size}-long-note-${name}.png`), animations: "disabled" });
    };
    const sentence = "The release waits for the phone layout check, then the store review. ";
    const words = bytes => (sentence.repeat(10)).slice(0, bytes);
    await note.fill("Run the smoke test first.");
    assert.equal(await count.count(), 0, "a short note shows no count");
    await shot("before");
    await note.fill(words(430));
    await count.getByText("430 of 512 bytes", { exact: true }).waitFor();
    assert(!await send.isDisabled(), "a note under the limit can go");
    // The whole note is readable in the field, not its first few words.
    const fits = () => note.evaluate(el => el.scrollHeight <= el.clientHeight + 1 && el.scrollWidth <= el.clientWidth + 1);
    assert(await fits(), "the field shows the whole note near the limit");
    await shot("near");
    const long = words(560);
    await note.fill(long);
    await count.getByText("560 of 512 bytes · 48 over", { exact: true }).waitFor();
    assert.equal(await note.getAttribute("aria-invalid"), "true");
    assert(await send.isDisabled(), "Send is off while the daemon would refuse the note");
    const near = await page.evaluate(() => {
      const row = document.querySelector('#chat [data-hand="lane"] .decision-confirm-controls').getBoundingClientRect();
      const bytes = document.querySelector('#chat [data-hand="lane"] .decision-confirm .field-bytes').getBoundingClientRect();
      const tone = getComputedStyle(document.querySelector('#chat [data-hand="lane"] .decision-confirm .field-bytes')).color;
      const probe = document.createElement("span");
      probe.style.color = "var(--err)";
      document.body.append(probe);
      const err = getComputedStyle(probe).color;
      probe.remove();
      return { inside: bytes.top >= row.top - 1 && bytes.bottom <= row.bottom + 1, error: tone === err };
    });
    assert.deepEqual(near, { inside: true, error: true }, "the over-limit count stands with the field and Send, in the error tone");
    // Past the limit it keeps growing to half the screen, then scrolls, as the ask field does.
    assert(await fits() || await note.evaluate(el => el.clientHeight >= innerHeight / 2 - 4),
      "the field grows with an over-limit note");
    await send.click({ force: true });
    assert.equal(await note.inputValue(), long, "the draft is never lost");
    assert.equal(await page.evaluate(() => fixture.decisionWrites?.length || 0), 0);
    await shot("over");
    // Line breaks cannot reach the daemon's one-line note.
    await note.fill("");
    await note.pressSequentially("First line");
    await note.press("Enter");
    await note.pressSequentially("still one line");
    assert.equal(await note.inputValue(), "First linestill one line");
    // The draft is the browser's own edit (T-1887, the crown's decision):
    // the same paste, paste over a selection, undo, redo and inserted
    // breaks give the note exactly what they give a plain textarea. Breaks
    // and tabs stay in the draft; only what is sent is one line.
    await page.evaluate(() => {
      for (const id of ["ref-clip", "ref-field"]) {
        const el = document.createElement("textarea");
        el.id = id;
        document.body.append(el);
      }
    });
    const clip = page.locator("#ref-clip");
    await clip.fill("one\ntwo\tthree");
    await clip.focus();
    await page.keyboard.press("ControlOrMeta+A");
    await page.keyboard.press("ControlOrMeta+C");
    const edits = async field => {
      const seen = [];
      const look = async () => seen.push(await field.evaluate(el => [el.value, el.selectionStart, el.selectionEnd]));
      const command = name => field.evaluate((el, name) => { el.focus(); document.execCommand(name); }, name);
      await field.fill("Keep THIS draft");
      await field.press("End");
      await page.keyboard.press("ControlOrMeta+V");
      await look();
      await field.evaluate(el => el.setSelectionRange(5, 9));
      await page.keyboard.press("ControlOrMeta+V");
      await look();
      await command("undo");
      await look();
      await command("redo");
      await look();
      await field.evaluate(el => el.setSelectionRange(el.value.length, el.value.length));
      await page.keyboard.insertText("A\nB\tC");
      await look();
      return seen;
    };
    const ours = await edits(note);
    const theirs = await edits(page.locator("#ref-field"));
    assert.deepEqual(ours, theirs, "the note's draft is the browser's own");
    assert.match(ours.at(-1)[0], /one\ntwo\tthree.*A\nB\tC$/s, "breaks and tabs stay in the draft");
    await page.evaluate(() => { for (const id of ["ref-clip", "ref-field"]) document.getElementById(id).remove(); });
    // Hebrew is two bytes a letter: 300 letters pass 512 bytes.
    await note.fill("ש".repeat(300));
    await count.getByText("600 of 512 bytes · 88 over", { exact: true }).waitFor();
    assert(await send.isDisabled());
    // What would be sent decides (T-1887 review): a blank note is not sent,
    // so 513 spaces are no note; the chat sends a note as written.
    await note.fill(" ".repeat(513));
    assert.equal(await count.count(), 0);
    assert.equal(await note.getAttribute("aria-invalid"), "false");
    assert(!await send.isDisabled(), "a blank note goes as no note");
    await note.fill("x".repeat(512) + " ");
    await count.getByText("513 of 512 bytes · 1 over", { exact: true }).waitFor();
    assert(await send.isDisabled());
    if (size === "phone") {
      // The keyboard up: the field gives way, the count and Send stay in the
      // chat, seen where the page put them, with no scroll of the test's.
      await note.focus();
      const keyboard = h => page.evaluate(h => { visualViewport.height = h; visualViewport.dispatchEvent(new Event("resize")); }, h);
      await keyboard(500);
      await until(page, () => document.documentElement.dataset.keyboard === "up");
      for (const [fill, more, said] of [[words(560), "abc", "563 of 512 bytes · 51 over"], [words(440), "abc", "443 of 512 bytes"]]) {
        await note.fill(fill);
        await note.press("End");
        await note.pressSequentially(more);
        await count.getByText(said, { exact: true }).waitFor();
        await page.waitForTimeout(100);
        for (const control of [count, send]) assert(await inView(control, "#chat"), `${said}: ${await control.textContent()} in view`);
      }
      await page.screenshot({ path: path.join(output, `${size}-long-note-keyboard.png`), clip: { x: 0, y: 0, width: 390, height: 500 }, animations: "disabled" });
      await keyboard(844);
      await until(page, () => !document.documentElement.dataset.keyboard);
    }
    // A pasted line break and a tab in the draft go out as spaces: one
    // byte each, so the count is the same either way.
    for (const br of ["\r\n", "\n"]) {
      await note.fill("x".repeat(509));
      await page.keyboard.insertText("A" + br + "B");
      await count.getByText("512 of 512 bytes", {exact:true}).waitFor();
      assert(await send.isEnabled());
    }
    const fitting = words(500);
    const drafted = fitting.slice(0, 200) + "\n" + fitting.slice(201, 400) + "\t" + fitting.slice(401);
    await note.fill(drafted);
    await count.getByText("500 of 512 bytes", { exact: true }).waitFor();
    assert.equal(await note.getAttribute("aria-invalid"), "false");
    await shot("shortened");
    await send.click();
    await lane.getByText("Queued", { exact: true }).waitFor();
    const [write] = await page.evaluate(() => fixture.decisionWrites);
    assert.equal(write.note, drafted.replace(/[\n\t]/g, " "), "the note goes out as one line");
    assert.doesNotMatch(write.note, /[\r\n\t\u2028\u2029]/);
    await shot("sent");
    if (engine === "chromium") {
      // A composition the browser commits is one edit, and the note goes
      // out as the person wrote it, its tab a space (CDP: Chromium only).
      const reviewer = page.locator('#chat [data-hand="reviewer"]');
      await reviewer.getByRole("button", { name: "Answer", exact: true }).click();
      await page.waitForTimeout(510); // QA opens over Answer.
      await reviewer.getByRole("radio").first().check();
      const typed = reviewer.getByRole("textbox", { name: "Optional note" });
      await typed.fill("old");
      await typed.press("End");
      const cdp = await page.context().newCDPSession(page);
      await cdp.send("Input.imeSetComposition", { text: "A\tB", selectionStart: 3, selectionEnd: 3 });
      await cdp.send("Input.insertText", { text: "A\tB" });
      assert.equal(await typed.inputValue(), "oldA\tB");
      await reviewer.getByRole("button", { name: "Send", exact: true }).click();
      await until(page, () => fixture.decisionWrites?.length === 2);
      assert.equal(await page.evaluate(() => fixture.decisionWrites[1].note), "oldA B");
    }
  } finally { await page.close(); }
}

// Jump to latest is drawn over the conversation (T-1888, the person's
// design): it takes no room, so showing or hiding it moves no row; the box's
// bottom edge fades while there is more below and never at the end. The
// person saw the jump on a ticket with an open hand: here three are up, the
// hands bar over the field, each hand inline in the chat. With the hands up
// and none answered nothing moved; with a hand's answer open the pill was a
// row of its own, the box lost its height when it showed, and keeping the
// bottom edge on that resize moved every row up under the reader (48 px),
// and down again when it hid.
async function pillOverWalk(context, size) {
  const page = await context.newPage();
  page.setDefaultTimeout(6000);
  try {
    await page.goto(origin + "/?answer=question&pill");
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    await until(page, () => document.querySelector(".hand-bar-count")?.textContent === "2/3");
    const chat = page.locator("#chat"), jump = page.locator("#latest");
    const settle = () => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 80)))));
    const fade = () => chat.evaluate(n => { const s = getComputedStyle(n); return (s.maskImage || s.webkitMaskImage || "none") !== "none"; });
    const offEnd = () => chat.evaluate(n => n.scrollHeight - n.clientHeight - n.scrollTop);
    // The reader scrolls to `off` px from the end; a row in the middle of
    // the box is watched from that moment until the page has drawn.
    const scrollTo = async (off, what) => {
      const before = await chat.evaluate((n, off) => {
        n.scrollTop = n.scrollHeight - n.clientHeight - off;
        n.dispatchEvent(new WheelEvent("wheel"));
        for (const el of n.querySelectorAll("[data-watch]")) delete el.dataset.watch;
        const box = n.getBoundingClientRect(), mid = box.top + box.height / 2;
        const row = [...n.querySelectorAll("[data-row-key]")].find(el => el.getBoundingClientRect().bottom > mid);
        row.dataset.watch = "1";
        return { top: row.getBoundingClientRect().top, height: n.clientHeight };
      }, off);
      await settle();
      await settle();
      const after = await chat.evaluate(n => ({ top: n.querySelector("[data-watch]").getBoundingClientRect().top, height: n.clientHeight }));
      assert(Math.abs(after.top - before.top) <= 1, `${what}: the row read stays where it is (${before.top} → ${after.top})`);
      assert.equal(after.height, before.height, `${what}: the conversation keeps its height`);
    };
    for (const open of [false, true]) {
      const where = open ? "with a hand's answer open" : "with the hands up";
      assert(await page.locator("#hand-bar-main").isVisible(), `the hands bar shows ${where}`);
      if (open) {
        const row = page.locator('#chat [data-hand="reviewer"]');
        await row.getByRole("button", { name: "Answer", exact: true }).click();
        await row.locator(".decision-open").waitFor();
        await settle();
      }
      await scrollTo(0, `at the end ${where}`);
      assert(await jump.isHidden(), `no pill at the end ${where}`);
      assert(!(await fade()), `no fade at the end ${where}`);
      await scrollTo(600, `the pill shows ${where}`);
      assert(await jump.isVisible(), `the pill shows scrolled up ${where}`);
      assert(await fade(), `the bottom fades scrolled up ${where}`);
      const [pill, box, body] = [await jump.boundingBox(), await chat.boundingBox(), await page.locator(".output-body").boundingBox()];
      assert(pill.y >= box.y && pill.y + pill.height <= box.y + box.height, `the pill is drawn over the conversation ${where}`);
      assert(Math.abs(box.y + box.height - (body.y + body.height)) <= 1, `the pill takes no room ${where}`);
      if (open) await page.screenshot({ path: path.join(output, size + "-pill-over-hand.png"), animations: "disabled" });
      await scrollTo(0, `the pill hides ${where}`);
      assert(await jump.isHidden(), `the pill hides at the end ${where}`);
      await scrollTo(600, `the pill shows again ${where}`);
      const height = await chat.evaluate(n => n.clientHeight);
      await jump.click();
      await until(page, () => document.querySelector("#latest").hidden);
      await settle();
      assert((await offEnd()) < 24, `Jump to latest goes to the end ${where}`);
      assert.equal(await chat.evaluate(n => n.clientHeight), height, `Jump to latest keeps the height ${where}`);
      assert(!(await fade()), `no fade after Jump to latest ${where}`);
    }
    // A hand's control in the pill's strip (T-1888, the person's choice):
    // the pill hides there and so does the fade, so a tap on the control is
    // the control's, on both axes, and no row moves as the pill hides or
    // comes back. With only messages in the strip the pill shows and a tap
    // on it goes to the end. Where a tap lands is read from the tap itself,
    // taken before any button acts on it. A decision's Send is at the right,
    // as the pill is.
    const lane = page.locator('#chat [data-hand="lane"]');
    await lane.getByRole("button", { name: "Answer", exact: true }).click();
    await lane.getByRole("radio", { name: "QA", exact: true }).check();
    const note = lane.getByRole("textbox", { name: "Optional note" });
    const send = lane.getByRole("button", { name: "Send", exact: true });
    const centre = async (loc) => { const b = await loc.boundingBox(); return { x: b.x + b.width / 2, y: b.y + b.height / 2 }; };
    const tapAt = async ({ x, y }) => {
      await page.evaluate(() => {
        window.tapped = null;
        addEventListener("click", (e) => {
          const b = e.target.closest("button,input,textarea");
          window.tapped = b?.id || b?.getAttribute("aria-label") || b?.textContent.trim() || e.target.tagName;
          e.stopPropagation();
          e.preventDefault();
        }, { capture: true, once: true });
      });
      if (size === "phone") await page.touchscreen.tap(x, y);
      else await page.mouse.click(x, y);
      return page.evaluate(() => window.tapped);
    };
    const hit = (p) => page.evaluate(({ x, y }) => {
      const el = document.elementFromPoint(x, y);
      return el?.closest("#latest") ? "latest" : el?.closest("button")?.textContent.trim() || el?.tagName;
    }, p);
    // Scrolls so Send's foot stands `above` px over the box's foot, and
    // checks that the rows stay where that scroll put them.
    const sendAt = async (above, what) => {
      const before = await chat.evaluate((n, above) => {
        const b = [...n.querySelectorAll('[data-hand="lane"] button')].find(el => el.textContent.trim() === "Send");
        n.scrollTop += b.getBoundingClientRect().bottom - (n.getBoundingClientRect().bottom - above);
        n.dispatchEvent(new WheelEvent("wheel"));
        return { top: b.getBoundingClientRect().top, height: n.clientHeight };
      }, above);
      await settle();
      await settle();
      const after = await send.evaluate(b => ({ top: b.getBoundingClientRect().top, height: b.closest("#chat").clientHeight }));
      assert(Math.abs(after.top - before.top) <= 1, `${what}: no row moves (${before.top} → ${after.top})`);
      assert.equal(after.height, before.height, `${what}: the conversation keeps its height`);
    };
    const pillShown = () => jump.evaluate(el => !!el.getClientRects().length && getComputedStyle(el).visibility === "visible");
    await page.evaluate(() => document.activeElement?.blur());
    await sendAt(140, "Send above the strip");
    assert(await pillShown(), "the pill shows with no control in its strip");
    await sendAt(12, "Send in the strip");
    assert(!(await pillShown()), "the pill hides over Send");
    assert(!(await fade()), "no fade where the pill hides over a hand's control");
    assert.equal(await hit(await centre(send)), "Send", "Send in the strip is Send's");
    assert.equal(await tapAt(await centre(send)), "Send", "a tap on Send in the strip is Send's");
    await page.screenshot({ path: path.join(output, size + "-pill-over-send.png"), animations: "disabled" });
    await tapAt(await centre(note));
    await settle();
    assert(await note.evaluate(el => el === document.activeElement), "the tap focused the note");
    assert.equal(await tapAt(await centre(send)), "Send", "with the note focused a tap on Send is Send's");
    await page.evaluate(() => document.activeElement?.blur());
    await sendAt(140, "Send out of the strip again");
    assert(await pillShown(), "the pill comes back once no control is in its strip");
    // Only messages in the strip: far up the conversation, above every hand.
    await chat.evaluate(n => { n.scrollTop = 200; n.dispatchEvent(new WheelEvent("wheel")); });
    await settle();
    assert(await pillShown(), "the pill shows over messages");
    assert.equal(await hit(await centre(jump)), "latest", "the pill over messages is the pill's");
    const p = await centre(jump);
    if (size === "phone") await page.touchscreen.tap(p.x, p.y);
    else await page.mouse.click(p.x, p.y);
    await until(page, () => document.querySelector("#latest").hidden);
    await settle();
    assert((await offEnd()) < 24, "a tap on the pill over messages goes to the end");
    // At the end a new row is followed, the hand still open.
    await page.evaluate(() => {
      const f = fixture, last = f.transcript.at(-1);
      f.transcript.push({ at: last.at + 10, ms: Date.now(), kind: "reply", text: "The newest row arrives at the tail." });
      f.update();
    });
    await until(page, () => document.querySelector("#chat")?.textContent.includes("The newest row arrives at the tail."));
    await settle();
    assert((await offEnd()) < 24, "the tail follows the newest row");
    assert(await jump.isHidden() && !(await fade()), "no pill and no fade at the tail");
    await page.screenshot({ path: path.join(output, size + "-pill-tail.png"), animations: "disabled" });
  } finally { await page.close(); }
}

// A hand pinned at the end with a page waiting (T-1888 review, T-1599 S3):
// more is written than one page holds while the bar's last hand is pinned at
// the conversation's end. The new page waits beside the rows drawn, so the
// rows never move, and Jump to latest is the only way to it: it shows, and
// takes the reader to the newest words.
async function pinnedBurstWalk(context, size) {
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  try {
    await page.goto(origin + "/?answer=question&pill");
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    await until(page, () => document.querySelector(".hand-bar-count")?.textContent === "2/3");
    const chat = page.locator("#chat"), jump = page.locator("#latest");
    const settle = () => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 80)))));
    const b = await chat.boundingBox();
    await page.mouse.move(b.x + b.width / 2, b.y + b.height / 2);
    await page.mouse.wheel(0, -800);
    await settle();
    assert(await jump.isVisible(), "scrolled up from the end");
    await page.locator("#hand-newer").click();
    await until(page, () => document.querySelector(".hand-bar-count")?.textContent === "3/3");
    await settle();
    assert(await chat.evaluate(n => n.scrollHeight - n.clientHeight - n.scrollTop < 24), "the last hand is pinned at the end");
    assert(await jump.isHidden(), "nothing waits: no pill at the pinned end");
    const asked = await page.evaluate(() => fixture.transcriptAsks.length);
    await page.evaluate(() => {
      fixture.transcript.push(...Array.from({ length: 12 }, (_, i) => ({ at: 300 + i * 10, ms: Date.now(), kind: "reply", text: `Burst ${i}` })));
      fixture.update();
    });
    await until(page, (n) => fixture.transcriptAsks.length > n + 1, asked);
    await settle();
    await until(page, () => document.querySelector("#latest span")?.textContent === "New words · Jump to latest");
    assert(await jump.isVisible(), "a page waiting below a pinned hand shows Jump to latest");
    await jump.click();
    await until(page, () => document.querySelector("#chat").textContent.includes("Burst 11"));
    await settle();
    assert(await chat.evaluate(n => n.scrollHeight - n.clientHeight - n.scrollTop < 24), "Jump to latest: the newest");
    assert(await jump.isHidden(), "no pill at the newest");
  } finally { await page.close(); }
}

// These two walks need exactly the old conversation height: the last
// control fits but lies in the Jump strip. The resting shin adds 28 + 6,
// the compact header and tab padding take 64 + 6 in place of 88.
const fitHandViewport = { width: 390, height: 844 + 28 + 6 + 64 + 6 - 88 };

// The fade is what is below (T-1888 review): the keyboard closed under a
// reader at the top of a conversation that now fits leaves nothing below,
// though the reader no longer follows. Nothing fades over the last reply.
async function fadeFitsWalk(context, size) {
  if (size !== "phone") return;
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  try {
    await page.setViewportSize(fitHandViewport);
    await page.goto(origin + "/?short-decisions");
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    const chat = page.locator("#chat");
    const settle = () => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 80)))));
    await page.evaluate(() => {
      const f = fixture;
      f.tickets[0].agent.state = "idle";
      f.transcript.push({ at: 10, ms: Date.now(), kind: "reply", text: "The complete answer ends here. ".repeat(5).trim() });
      f.update();
    });
    await until(page, () => document.querySelector("#chat")?.textContent.includes("The complete answer ends here."));
    const resize = h => page.evaluate(h => { visualViewport.height = h; visualViewport.dispatchEvent(new Event("resize")); }, h);
    await page.locator("#prompt").focus();
    await resize(345);
    await until(page, () => document.documentElement.dataset.keyboard === "up");
    await settle();
    await chat.evaluate(n => { n.scrollTop = 0; n.dispatchEvent(new WheelEvent("wheel")); });
    await settle();
    assert(await chat.evaluate(n => n.scrollHeight > n.clientHeight), "keyboard up: the reply extends below the reader");
    await page.evaluate(() => document.activeElement?.blur());
    await resize(fitHandViewport.height);
    await until(page, () => document.documentElement.dataset.keyboard !== "up");
    await settle();
    const box = await chat.evaluate(n => ({ below: n.scrollHeight - n.clientHeight - n.scrollTop, top: n.scrollTop }));
    assert(box.below <= 2, `the conversation fits: ${JSON.stringify(box)}`);
    const fade = await chat.evaluate(n => { const s = getComputedStyle(n); return (s.maskImage || s.webkitMaskImage || "none") !== "none"; });
    assert(!fade, "nothing below: no fade over the last reply");
    await page.screenshot({ path: path.join(output, size + "-pill-fits.png"), animations: "disabled" });
  } finally { await page.close(); }
}

// A page of new words waiting while the pill's strip holds a hand's control
// (T-1888 review round 2, Astra's fixture): the pill hides over a hand's
// control only while nothing waits; with a page waiting it is the only way
// to it (no scroll range here), so it shows and a tap shows the newest. The
// crown's reading of the person's choice.
async function strandedPageWalk(context, size) {
  if (size !== "phone") return;
  for (const variant of ["proposal", "question"]) {
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    try {
      await page.setViewportSize(fitHandViewport);
      await page.goto(origin + "/?answer=question&pill&stranded=" + variant);
      await page.locator('button[data-mode="board"]:visible').first().click();
      const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
      if (await column.count()) await column.click();
      await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
      // An applied proposal is no hand waiting, and the question variant
      // has two hands: the bar counts two.
      await until(page, () => document.querySelector(".hand-bar-count")?.textContent === "2/2");
      const chat = page.locator("#chat"), jump = page.locator("#latest");
      const settle = () => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 80)))));
      if (variant === "proposal") await page.locator('#chat [data-hand="record"]').getByRole("button", { name: "Dismiss (ends undo)", exact: true }).waitFor();
      else await page.locator('#chat [data-hand="reviewer"]').getByRole("button", { name: "Answer", exact: true }).click();
      const resize = h => page.evaluate(h => { visualViewport.height = h; visualViewport.dispatchEvent(new Event("resize")); }, h);
      await page.locator("#prompt").focus();
      await resize(345);
      await until(page, () => document.documentElement.dataset.keyboard === "up");
      const reviewer = "What should I verify on the phone?";
      // Astra's three presses; with two hands, on until the reviewer.
      const words = () => page.locator(".hand-bar-words").textContent();
      for (let i = 0; i < 3 || (i < 5 && await words() !== reviewer); i++) {
        await page.locator("#hand-chip").click();
        await settle();
      }
      assert.equal(await page.locator(".hand-bar-words").textContent(), "What should I verify on the phone?", `${variant}: the chip ended on the reviewer`);
      assert(await chat.evaluate(n => n.scrollHeight > n.clientHeight), "keyboard up: the hands need scrolling");
      await page.evaluate(() => document.activeElement?.blur());
      await resize(fitHandViewport.height);
      await until(page, () => document.documentElement.dataset.keyboard !== "up");
      await settle();
      const last = variant === "proposal" ? "Dismiss" : "Close";
      const range = await chat.evaluate(n => n.scrollHeight - n.clientHeight);
      assert(range <= 2, `${variant}: the conversation fits (${range})`);
      await page.evaluate(() => {
        fixture.transcript.push(...Array.from({ length: 12 }, (_, i) => ({ at: 300 + i * 10, ms: Date.now(), kind: "reply", text: `Burst ${i}` })));
        fixture.update();
      });
      await until(page, () => document.querySelector("#latest span")?.textContent === "New words · Jump to latest");
      await settle();
      // The case means it: the pill stands over the hand's last control.
      const over = await page.evaluate(last => {
        const p = document.querySelector("#latest").getBoundingClientRect();
        const b = [...document.querySelectorAll("#chat .chat-hand button")].find(el => el.textContent.trim().startsWith(last)).getBoundingClientRect();
        return b.right > p.left && b.left < p.right && b.bottom > p.top && b.top < p.bottom;
      }, last);
      assert(over, `${variant}: "New words" stands over ${last}`);
      assert(await jump.evaluate(el => getComputedStyle(el).visibility === "visible"), `${variant}: a waiting page keeps the pill over ${last}`);
      const b = await jump.boundingBox();
      await page.touchscreen.tap(b.x + b.width / 2, b.y + b.height / 2);
      await until(page, () => document.querySelector("#chat").textContent.includes("Burst 11"));
      await settle();
      assert(await chat.evaluate(n => n.scrollHeight - n.clientHeight - n.scrollTop < 24), `${variant}: the tap shows the newest`);
    } finally { await page.close(); }
  }
}

// A hand row with no board hand (T-1888 review round 2): a recorded
// raise_hand drawn as "Raised hand", its words a link. The link is a hand's
// control: in the strip the pill hides and a tap there is the link's. At
// the phone's width, where the link reaches under the pill (Astra's case).
async function handLinkWalk(context, size) {
  if (size !== "phone") return;
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  try {
    await page.goto(origin + "/?answer=question&pill&linkhand");
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    await until(page, () => document.querySelector(".hand-bar-count")?.textContent === "2/3");
    await page.locator('#chat [data-hand="reviewer"]').getByRole("button", { name: "Answer", exact: true }).click();
    const chat = page.locator("#chat"), jump = page.locator("#latest");
    const link = chat.locator(".chat-hand:not([data-hand]) a[href]");
    await link.waitFor();
    const settle = () => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 80)))));
    await chat.evaluate(n => {
      const a = n.querySelector(".chat-hand:not([data-hand]) a[href]");
      n.scrollTop += a.getBoundingClientRect().bottom - (n.getBoundingClientRect().bottom - 23);
      n.dispatchEvent(new WheelEvent("wheel"));
    });
    await settle();
    await settle();
    const under = await page.evaluate(() => {
      const a = document.querySelector("#chat .chat-hand:not([data-hand]) a[href]").getBoundingClientRect();
      const p = document.querySelector("#latest").getBoundingClientRect();
      return a.right - 20 > p.left && a.bottom > p.top;
    });
    assert(under, "the link reaches under the pill's place");
    assert(!(await jump.evaluate(el => !!el.getClientRects().length && getComputedStyle(el).visibility === "visible")), "the pill hides over a recorded hand's link");
    const r = await link.boundingBox();
    const x = r.x + r.width - 20, y = r.y + r.height / 2;
    await page.evaluate(() => {
      window.tapped = null;
      addEventListener("click", (e) => { window.tapped = e.target.closest("#latest") ? "latest" : e.target.closest("a")?.href || e.target.tagName; e.stopPropagation(); e.preventDefault(); }, { capture: true, once: true });
    });
    if (size === "phone") await page.touchscreen.tap(x, y);
    else await page.mouse.click(x, y);
    assert.equal(await page.evaluate(() => window.tapped), "https://example.org/review/long-path", "a tap on the hand's link is the link's");
  } finally { await page.close(); }
}

// The verifier's row 5(a) on T-1887 (T-1888): at the person's phone size,
// 393×851, a decision's note open with the keyboard up, Close and Send are
// each in view and each takes a real tap. The taller note put Close on the
// pill's row and the pill took the tap; the pill now yields over a hand's
// controls. At 380 visible Close was covered on main too.
async function noteCloseWalk(context, size) {
  if (size !== "phone") return;
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  try {
    await page.setViewportSize({ width: 393, height: 851 });
    await page.goto(origin + "/");
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    const lane = page.locator('#chat [data-hand="lane"]');
    const note = lane.getByRole("textbox", { name: "Optional note" });
    const send = lane.getByRole("button", { name: "Send", exact: true });
    const close = lane.getByRole("button", { name: "Close", exact: true });
    const keyboard = h => page.evaluate(h => { visualViewport.height = h; visualViewport.dispatchEvent(new Event("resize")); }, h);
    const settle = () => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 80)))));
    await keyboard(851);
    const sentence = "The release waits for the phone layout check, then the store review. ";
    const words = bytes => sentence.repeat(10).slice(0, bytes);
    const centre = async (loc) => { const b = await loc.boundingBox(); return { x: b.x + b.width / 2, y: b.y + b.height / 2 }; };
    const hit = (p) => page.evaluate(({ x, y }) => {
      const el = document.elementFromPoint(x, y);
      return el?.closest("#latest") ? "latest" : el?.closest("button")?.textContent.trim() || el?.tagName;
    }, p);
    // A tap taken before any button acts on it: where it lands.
    const tapAt = async (p) => {
      await page.evaluate(() => {
        window.tapped = null;
        addEventListener("click", (e) => { window.tapped = e.target.closest("#latest") ? "latest" : e.target.closest("button")?.textContent.trim() || e.target.tagName;
          e.stopPropagation(); e.preventDefault(); }, { capture: true, once: true });
      });
      await page.touchscreen.tap(p.x, p.y);
      return page.evaluate(() => window.tapped);
    };
    for (const shown of [430, 500, 380]) {
      for (const bytes of [400, 512, 513]) {
        const where = `${shown} visible, ${bytes} bytes`;
        await lane.getByRole("button", { name: "Answer", exact: true }).click();
        await lane.getByRole("radio", { name: "QA", exact: true }).check();
        await note.fill(words(bytes));
        await keyboard(shown);
        await until(page, () => document.documentElement.dataset.keyboard === "up");
        await settle();
        await settle();
        assert(await inView(send, "#chat"), `${where}: Send is in view`);
        assert(await inView(close, "#chat"), `${where}: Close is in view`);
        assert.equal(await hit(await centre(send)), "Send", `${where}: Send is Send's`);
        assert.equal(await hit(await centre(close)), "Close", `${where}: Close is Close's`);
        assert.equal(await send.isDisabled(), bytes > 512, `${where}: Send is ${bytes > 512 ? "off" : "on"}`);
        if (bytes > 512) {
          const before = await page.evaluate(() => (fixture.decisionWrites?.length || 0) + (fixture.handWrites?.length || 0));
          const p = await centre(send);
          await page.touchscreen.tap(p.x, p.y);
          await settle();
          assert.equal(await page.evaluate(() => (fixture.decisionWrites?.length || 0) + (fixture.handWrites?.length || 0)), before, `${where}: a tap on Send that is off sends nothing`);
        } else assert.equal(await tapAt(await centre(send)), "Send", `${where}: a real tap on Send is Send's`);
        if (shown === 430 && bytes === 512) await page.screenshot({ path: path.join(output, "393x851-note-close-430.png"), clip: { x: 0, y: 0, width: 393, height: 430 }, animations: "disabled" });
        const p = await centre(close);
        await page.touchscreen.tap(p.x, p.y);
        await until(page, () => !document.querySelector('#chat [data-hand="lane"] .decision-open'));
        await page.evaluate(() => document.activeElement?.blur());
        await keyboard(851);
        await until(page, () => document.documentElement.dataset.keyboard !== "up");
        await settle();
      }
    }
  } finally { await page.close(); }
}

// Arriving words never move an open hand's editor (T-1888, the crown's
// decision on Astra's split tap): the editor's place (the note's cap, the
// hold, where Send and Close stand) follows the viewport, the keyboard and
// the note alone. A page waiting does not charge the pill's strip to it:
// the pill is drawn over the editor's foot, a tap on it is the pill's and
// writes nothing. Routes, each at 430, 500 and 380 px showing on the
// person's 393×851: `still`, a burst with no touch, nothing moves, then
// the pill over the editor and Close and Send after it; `down-burst`, a
// finger down on the note 56 px above Send while a burst lands; `down-update`,
// the burst first, then one more reply while the finger is down. Chromium
// touches through CDP; WebKit has no touch press, so a mouse press stands in.
async function editorStillWalk(context, engine, size) {
  if (size !== "phone") return;
  const sentence = "The release waits for the phone layout check, then the store review. ";
  const words = bytes => sentence.repeat(10).slice(0, bytes);
  for (const shown of [430, 500, 380]) {
    for (const route of ["still", "down-burst", "down-update"]) {
      const where = `${route} at ${shown}`;
      const page = await context.newPage();
      page.setDefaultTimeout(8000);
      try {
        await page.setViewportSize({ width: 393, height: 851 });
        await page.goto(origin + "/?answer=question&pill");
        await page.locator('button[data-mode="board"]:visible').first().click();
        const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
        if (await column.count()) await column.click();
        await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
        await until(page, () => document.querySelector(".hand-bar-count")?.textContent === "2/3");
        const lane = page.locator('#chat [data-hand="lane"]');
        const note = lane.getByRole("textbox", { name: "Optional note" });
        const send = lane.getByRole("button", { name: "Send", exact: true });
        const close = lane.getByRole("button", { name: "Close", exact: true });
        const jump = page.locator("#latest");
        const keyboard = h => page.evaluate(h => { visualViewport.height = h; visualViewport.dispatchEvent(new Event("resize")); }, h);
        const settle = () => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 80)))));
        // A lane decision goes out as `answer_hand`; either write counts.
        const writes = () => page.evaluate(() => (fixture.decisionWrites?.length || 0) + (fixture.handWrites?.length || 0));
        const burst = () => page.evaluate(() => {
          fixture.transcript.push(...Array.from({ length: 12 }, (_, i) => ({ at: 300 + i * 10, ms: Date.now(), kind: "reply", text: `Burst ${i}` })));
          fixture.update();
        });
        const rects = () => page.evaluate(() => {
          const btn = t => [...document.querySelectorAll('#chat [data-hand="lane"] button')].find(b => b.textContent.trim() === t)?.getBoundingClientRect();
          const r = b => b && [b.top, b.bottom, b.left, b.right].map(v => Math.round(v * 2) / 2);
          return { send: r(btn("Send")), close: r(btn("Close")) };
        });
        await keyboard(851);
        await lane.getByRole("button", { name: "Answer", exact: true }).click();
        await lane.getByRole("radio", { name: "QA", exact: true }).check();
        await note.fill(words(route === "down-update" ? 40 : 512));
        await keyboard(shown);
        await until(page, () => document.documentElement.dataset.keyboard === "up");
        await settle();
        await settle();
        const waiting = () => until(page, () => document.querySelector("#latest span")?.textContent === "New words · Jump to latest");
        if (route === "down-update") { await burst(); await waiting(); await settle(); await settle(); }
        const before = await rects();
        const s = await send.boundingBox();
        const p = { x: s.x + s.width / 2, y: s.y + s.height / 2 - 56 };
        if (route !== "still") {
          // The finger's place: where Send would stand had it moved up the
          // pill's strip; on the note or above it, never on a button.
          const under = await page.evaluate(({ x, y }) => { const el = document.elementFromPoint(x, y); return el?.closest("button") ? "button" : el?.tagName; }, p);
          assert.notEqual(under, "button", `${where}: the finger is not on a button`);
          const cdp = engine === "chromium" ? await context.newCDPSession(page) : null;
          if (cdp) await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: p.x, y: p.y }] });
          else { await page.mouse.move(p.x, p.y); await page.mouse.down(); }
          if (route === "down-burst") { await burst(); await waiting(); }
          else await page.evaluate(() => { fixture.transcript.push({ at: 500, ms: Date.now(), kind: "reply", text: "One more reply" }); fixture.update(); });
          await settle();
          await settle();
          if (cdp) await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
          else await page.mouse.up();
          await settle();
          assert.equal(await writes(), 0, `${where}: the tap placed the caret and sent nothing`);
          assert(await lane.locator(".decision-open").count(), `${where}: the editor is still open`);
          if (route === "down-burst") assert(await note.evaluate(el => el === document.activeElement), `${where}: the caret is in the note`);
          assert.deepEqual(await rects(), before, `${where}: Send and Close did not move`);
          continue;
        }
        await burst();
        await waiting();
        await settle();
        await settle();
        assert.deepEqual(await rects(), before, `${where}: arriving words moved nothing in the editor`);
        // A page waiting: the pill is drawn over the editor's foot, with no
        // fade over the hand's controls (T-1911); a tap on the pill shows the
        // newest and writes nothing.
        assert(await jump.evaluate(el => getComputedStyle(el).visibility === "visible"), `${where}: the pill shows over a waiting page`);
        assert(!(await page.locator("#chat").evaluate(n => (getComputedStyle(n).maskImage || getComputedStyle(n).webkitMaskImage || "none") !== "none")), `${where}: no fade over the editor's controls`);
        if (shown === 430) await page.screenshot({ path: path.join(output, "393x851-waiting-over-editor.png"), clip: { x: 0, y: 0, width: 393, height: 430 }, animations: "disabled" });
        // With the note focused the first tap blurs it and the page moves
        // under the finger, so the tap misses the pill (older, on main too,
        // not this ticket); it must still reach no control. The next tap,
        // where the pill now is, is the pill's.
        for (let tries = 0; tries < 2; tries++) {
          const j = await jump.boundingBox();
          await page.touchscreen.tap(j.x + j.width / 2, j.y + j.height / 2);
          await settle();
          await settle();
          assert.equal(await writes(), 0, `${where}: a tap on the pill wrote nothing`);
          assert(await lane.locator(".decision-open").count(), `${where}: a tap on the pill left the editor open`);
          if (await jump.isHidden()) break;
        }
        await until(page, () => document.querySelector("#chat").textContent.includes("Burst 11") && document.querySelector("#latest").hidden);
        // After it Close and Send take their taps: Close closes, Send sends.
        await note.focus();
        await settle();
        await settle();
        const c = await close.boundingBox();
        await page.touchscreen.tap(c.x + c.width / 2, c.y + c.height / 2);
        await until(page, () => !document.querySelector('#chat [data-hand="lane"] .decision-open'));
        await lane.getByRole("button", { name: "Answer", exact: true }).click();
        await lane.getByRole("radio", { name: "QA", exact: true }).check();
        await note.fill(words(512));
        await settle();
        await settle();
        const b = await send.boundingBox();
        await page.touchscreen.tap(b.x + b.width / 2, b.y + b.height / 2);
        await until(page, () => (fixture.decisionWrites?.length || 0) + (fixture.handWrites?.length || 0) === 1);
        await settle();
        assert.equal(await writes(), 1, `${where}: Send sent once`);
        const sent = await page.evaluate(() => fixture.handWrites.at(-1));
        assert.equal(sent.op, "answer_hand");
        assert.equal(sent.input.id, "lane");
        assert.equal(sent.input.text, "QA", `${where}: the option went`);
        assert.equal(sent.input.note, words(512), `${where}: the whole note went`);
      } finally { await page.close(); }
    }
  }
}

// A control acts only on a press that began on it (T-1900, the cold reviews
// of T-1888). The reviewer's five roads on which the page moved between a
// finger going down and coming up, on the decision fixture with the lane
// hand's answer open (QA and a note). Each road runs twice: a dry run finds
// where the change puts Send (or, for a hand withdrawn under a press on its
// Send, Jump to latest); a fresh page then presses there before the change,
// off any control (or on Send), and releases after it. The release writes
// nothing, leaves the editor open where the press began off it, and
// activates no other control. Roads 1 and 2 (the keyboard down, new words)
// also hold Send still: an open hand's editor never moves because of the
// pill, so there a release is a press on blank space. Chromium presses
// through CDP touch events, so the click lands where the finger ends, as on
// a phone; WebKit has no split touch, so a mouse press stands in, and a
// mouse's click goes to what both ends share: there the walk proves the
// geometry and the zero writes.
async function splitPressWalk(context, engine, size) {
  if (size !== "phone") return;
  const sentence = "The release waits for the phone layout check, then the store review. ";
  const words = bytes => sentence.repeat(10).slice(0, bytes);
  const roads = [
    // 1. The keyboard down, a page of new words during the press: "New
    // words" is wider than "Jump to latest" and reached Close's margin, the
    // pill's strip stopped being set aside, the note grew under the finger.
    { name: "1 burst, 768×700", width: 768, height: 700, during: "burst", still: true },
    { name: "1 burst, 393×680", width: 393, height: 680, during: "burst", still: true },
    // On the person's phone the burst moves nothing, but "New words" comes
    // up under a finger on blank space below Send: Jump took the release.
    { name: "1 burst, 393×851", width: 393, height: 851, during: "burst", still: true },
    // 2. One ordinary reply, the keyboard down.
    { name: "2 reply, 393×680", width: 393, height: 680, during: "reply", still: true },
    // 3. A connection check with the keyboard up: the editor goes while it
    // is checked and comes back with the live state before the release.
    { name: "3 check, 393×851, 430 showing", width: 393, height: 851, shown: 430, during: "check" },
    // 4. The keyboard down on the person's phone, through a connection
    // check: Send came back 56 px higher, under a finger on the note.
    { name: "4 check, 393×851", width: 393, height: 851, during: "check" },
    // 5. The hand withdrawn, or reworded, under a press on its Send, which
    // the person had scrolled into the pill's strip.
    { name: "5 withdrawn, 393×680", width: 393, height: 680, during: "withdraw", onSend: true, strip: true },
    { name: "5 reworded, 393×680", width: 393, height: 680, during: "reword", onSend: true, strip: true },
    // Road 3 with another activation between the press and its release (the
    // review's fourth finding): Enter on a focused tab, or a script's click.
    // Neither is the press's click, and neither may use the press up.
    { name: "3 check, Enter between", width: 393, height: 851, shown: 430, during: "check", between: "Enter" },
    { name: "3 check, a script's click between", width: 393, height: 851, shown: 430, during: "check", between: "script" },
    // The same Send rebuilt under a still finger (the review's first
    // finding): a connection check takes the editor away and brings it back
    // where it was, the same hand, revision and draft, a new node. The press
    // began on Send and is released on it: it sends, once, the whole note.
    // Chromium only: WebKit's mouse stand-in sends no click once the node it
    // went down on is gone, on main too.
    { name: "rebuilt, 393×851, 430 showing", width: 393, height: 851, shown: 430, during: "hold-check", onSend: true, sends: true },
    { name: "rebuilt, 393×680", width: 393, height: 680, during: "hold-check", onSend: true, sends: true },
    { name: "rebuilt, 393×851", width: 393, height: 851, during: "hold-check", onSend: true, sends: true },
  ];
  const settle = page => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 80)))));
  const box = (page, what) => page.evaluate(what => {
    const el = what === "latest" ? document.querySelector("#latest")
      : what === "note" ? document.querySelector('#chat [data-hand="lane"] textarea')
      : [...document.querySelectorAll('#chat [data-hand="lane"] button')].find(b => b.textContent.trim() === what);
    if (!el?.getClientRects().length || getComputedStyle(el).visibility !== "visible" && what !== "latest") return null;
    const r = el.getBoundingClientRect();
    return { x: r.left, y: r.top, width: r.width, height: r.height };
  }, what);
  const centre = b => ({ x: b.x + b.width / 2, y: b.y + b.height / 2 });
  const at = (page, p) => page.evaluate(({ x, y }) => {
    const c = document.elementFromPoint(x, y)?.closest("button, a[href], label, input, textarea, select");
    return !c ? "none" : c.closest("#latest") ? "latest" : c.matches("textarea") ? "note" : c.textContent.trim() || c.tagName;
  }, p);
  // No control within `m` px of the point (the note is not one), so no
  // touch adjustment can give the press to a control.
  const clear = async (page, p, m = 14) => {
    for (const [dx, dy] of [[0, 0], [-m, 0], [m, 0], [0, -m], [0, m]])
      if (!["none", "note"].includes(await at(page, { x: p.x + dx, y: p.y + dy }))) return false;
    return true;
  };
  const open = async (road) => {
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    await page.setViewportSize({ width: road.width, height: road.height });
    await page.goto(origin + "/?answer=question&pill");
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    await until(page, () => document.querySelector(".hand-bar-count")?.textContent === "2/3");
    const lane = page.locator('#chat [data-hand="lane"]');
    // The fixture's visual viewport stands in for the keyboard at 393 wide.
    const keyboard = h => page.evaluate(h => {
      if (window.visualViewport instanceof VisualViewport) return;
      visualViewport.height = h;
      visualViewport.dispatchEvent(new Event("resize"));
    }, h);
    await keyboard(road.height);
    await lane.getByRole("button", { name: "Answer", exact: true }).click();
    await lane.getByRole("radio", { name: "QA", exact: true }).check();
    await lane.getByRole("textbox", { name: "Optional note" }).fill(words(512));
    if (road.shown) {
      await keyboard(road.shown);
      await until(page, () => document.documentElement.dataset.keyboard === "up");
    } else await page.evaluate(() => document.activeElement?.blur());
    await settle(page);
    await settle(page);
    if (road.sends) {
      // One check first, so the restored layout is the one pressed.
      await holdCheck(page);
      assert(await box(page, "Send"), "Send is back after a check");
    }
    if (road.strip) {
      // The person scrolls Send down into the pill's strip: the pill hides
      // over it (T-1888), its place still read.
      await page.evaluate(() => {
        const chat = document.querySelector("#chat");
        const send = [...chat.querySelectorAll('[data-hand="lane"] button')].find(b => b.textContent.trim() === "Send").getBoundingClientRect();
        const pill = document.querySelector("#latest").getBoundingClientRect();
        chat.scrollTop -= (pill.top + pill.height / 2) - (send.top + send.height / 2);
        chat.dispatchEvent(new WheelEvent("wheel"));
      });
      await settle(page);
      await settle(page);
    }
    return { page, lane };
  };
  // A connection check as the review ran it: everything held while the page
  // is put back, then the live state returns.
  const holdCheck = async (page) => {
    await page.evaluate(() => { fixture.holdAll = true; document.dispatchEvent(new Event("visibilitychange")); });
    await settle(page);
    await page.evaluate(() => { fixture.holdAll = false; dispatchEvent(new Event("online")); fixture.update(); fixture.update(); });
    await settle(page);
    await until(page, () => !!document.querySelector('#chat [data-hand="lane"] .decision-open button'));
    await settle(page);
  };
  const change = async (page, road) => {
    if (road.during === "hold-check") return holdCheck(page);
    if (road.during === "burst") await page.evaluate(() => {
      fixture.transcript.push(...Array.from({ length: 12 }, (_, i) => ({ at: 300 + i * 10, ms: Date.now(), kind: "reply", text: `Burst ${i}` })));
      fixture.update();
    });
    if (road.during === "reply") await page.evaluate(() => {
      fixture.transcript.push({ at: 500, ms: Date.now(), kind: "reply", text: "One more reply" });
      fixture.update();
    });
    if (road.during === "check") {
      await putAway(page, true);
      await settle(page);
      await putAway(page, false);
      await until(page, () => !!document.querySelector('#chat [data-hand="lane"] .decision-open button'));
    }
    if (road.during === "withdraw" || road.during === "reword") await page.evaluate((reword) => {
      const hand = fixture.tickets[0].person_hands.find(h => h.id === "lane");
      const revision = (hand.revision ?? 0) + 1;
      if (reword) Object.assign(hand, { reason: "Which lane gets the second review?", revision });
      else Object.assign(hand, { status: "withdrawn", closed_by: "agent", closed_ms: Date.now(), waits: false, action: "", actions: [], revision });
      fixture.update();
    }, road.during === "reword");
    await settle(page);
    await settle(page);
  };
  const cdpOf = engine === "chromium" ? page => context.newCDPSession(page) : async () => null;
  const down = async (page, cdp, p) => {
    if (cdp) await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: p.x, y: p.y }] });
    else { await page.mouse.move(p.x, p.y); await page.mouse.down(); }
  };
  const up = async (page, cdp) => {
    if (cdp) await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    else await page.mouse.up();
  };
  for (const road of roads) {
    if (road.sends && engine !== "chromium") continue;
    const where = `road ${road.name} (${engine})`;
    if (process.env.T1900_DEBUG) console.log("START", where);
    // The dry run: where the change puts Send, or the pill.
    let p, moved = false;
    {
      const { page } = await open(road);
      try {
        const send = await box(page, "Send");
        if (road.sends) p = centre(send);
        else if (road.onSend) {
          // On Send, where the pill will stand once Send is gone.
          const pill = await box(page, "latest");
          assert(pill, `${where}: the pill's place is read`);
          const x0 = Math.max(send.x, pill.x), x1 = Math.min(send.x + send.width, pill.x + pill.width);
          p = { x: x1 > x0 ? (x0 + x1) / 2 : send.x + send.width / 2, y: send.y + send.height / 2 };
        } else {
          await change(page, road);
          const after = await box(page, "Send");
          moved = !!after && (Math.round(after.y) !== Math.round(send.y) || Math.round(after.x) !== Math.round(send.x));
          if (moved) p = after;
        }
      } finally { await page.close(); }
    }
    const { page, lane } = await open(road);
    try {
      const writes = () => page.evaluate(() => (fixture.decisionWrites?.length || 0) + (fixture.handWrites?.length || 0));
      const send = await box(page, "Send");
      if (p?.width) {
        // Where Send lands: a point there that no control stands at or near
        // before the change.
        const r = p;
        p = undefined;
        for (let dy = 4; dy < r.height - 3 && !p; dy += 4)
          for (let dx = 4; dx < r.width - 3 && !p; dx += 4)
            if (await clear(page, { x: r.x + dx, y: r.y + dy }, 6)) p = { x: r.x + dx, y: r.y + dy };
        assert(p, `${where}: a point where Send lands that is clear before the change`);
      }
      if (!p) {
        // Nothing moved: blank space near Send, the release a plain press.
        for (let d = 0; d < 200 && !p; d += 4)
          for (const q of [{ x: send.x + send.width / 2, y: send.y + send.height + 16 + d }, { x: send.x - 16 - d, y: send.y + send.height / 2 }])
            if (!p && q.x > 0 && await clear(page, q)) p = q;
        assert(p, `${where}: blank space near Send`);
      }
      const began = await at(page, p);
      if (road.onSend) assert.equal(began, "Send", `${where}: the press begins on Send`);
      else assert(await clear(page, p, 6), `${where}: the press begins clear of any control (${began} at ${JSON.stringify(p)})`);
      // A click that gets past the window's capture reaches its control.
      await page.evaluate(() => {
        window.activated = [];
        document.addEventListener("click", e => {
          const c = e.target.closest?.("button, a[href], input, label, select");
          // The chat tab is the activation between, not the press's.
          if (c && c.id !== "tab-chat") activated.push(c.closest("#latest") ? "latest" : c.textContent.trim() || c.tagName);
        }, true);
      });
      const cdp = await cdpOf(page);
      await down(page, cdp, p);
      await change(page, road);
      if (road.between === "Enter") await page.evaluate(() => {
        const tab = document.querySelector("#tab-chat");
        tab.focus({ preventScroll: true });
        window.betweenTarget = document.activeElement === tab;
      });
      if (road.between === "Enter") {
        assert(await page.evaluate(() => window.betweenTarget), `${where}: the chat tab has the focus`);
        await page.keyboard.press("Enter");
      }
      if (road.between === "script") await page.evaluate(() => document.querySelector("#tab-chat").click());
      if (road.between) await settle(page);
      const under = await at(page, p);
      await up(page, cdp);
      await settle(page);
      await settle(page);
      if (road.sends) {
        assert.equal(under, "Send", `${where}: Send is back under the finger`);
        await until(page, () => (fixture.handWrites?.length || 0) > 0);
        await settle(page);
        assert.equal(await writes(), 1, `${where}: the press on Send sent once`);
        const sent = await page.evaluate(() => fixture.handWrites[0]);
        assert.deepEqual([sent.op, sent.input.id, sent.input.text, sent.input.note], ["answer_hand", "lane", "QA", words(512)], `${where}: the lane's answer with the whole note`);
        continue;
      }
      if (moved || road.onSend) assert.equal(under, road.onSend ? "latest" : "Send", `${where}: the change put ${road.onSend ? "the pill" : "Send"} under the finger`);
      assert.equal(await writes(), 0, `${where}: the press began on ${began} and wrote nothing (released over ${under})`);
      assert.deepEqual(await page.evaluate(() => activated), [], `${where}: no control was activated (released over ${under})`);
      if (!road.onSend) assert(await lane.locator(".decision-open").count(), `${where}: the editor is still open`);
      if (road.still) {
        assert(!moved, `${where}: new words moved Send in the dry run`);
        assert.deepEqual(await box(page, "Send"), send, `${where}: Send did not move`);
      }
    } finally { await page.close(); }
  }
  // A real press still acts: the keyboard's Enter and Space on Send (a
  // click with no pointer press before it), and on Chromium a touch whose
  // contact reaches Send though its centre is just under it, which the
  // engine gives to Send (touch adjustment) and the guard counts as begun
  // on Send. Each writes once.
  for (const how of ["Enter", "Space", ...(engine === "chromium" ? ["edge"] : [])]) {
    const where = `${how} on Send (${engine})`;
    const { page, lane } = await open({ width: 393, height: 851, shown: 430 });
    try {
      const writes = () => page.evaluate(() => fixture.handWrites?.length || 0);
      const send = lane.getByRole("button", { name: "Send", exact: true });
      if (how === "edge") {
        const b = await box(page, "Send");
        const q = { x: b.x + b.width / 2, y: b.y + b.height + 4 };
        assert.notEqual(await at(page, q), "Send", `${where}: the contact's centre is off Send`);
        const cdp = await cdpOf(page);
        await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: q.x, y: q.y, radiusX: 10, radiusY: 10 }] });
        await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      } else {
        await send.focus();
        await page.keyboard.press(how);
      }
      await until(page, () => (fixture.handWrites?.length || 0) > 0);
      await settle(page);
      assert.equal(await writes(), 1, `${where}: one write`);
      assert.equal(await page.evaluate(() => fixture.handWrites[0].input.note), words(512), `${where}: the whole note went`);
    } finally { await page.close(); }
  }
}

// A request changed under a still press (T-1900 review, on main before this
// ticket): Approve once on permission A, Accept plan on plan A, the option
// Blue on question A. While the finger is down the snapshot puts request B
// behind the same button, the same node. The release answers nothing: the
// press began on A's control (`data-acts-on` names the request). A plain
// tap on B's control after it answers B once. Chromium splits a touch;
// WebKit's mouse goes down and up on the same button, so it reaches it too.
async function changedRequestWalk(context, engine, size) {
  if (size !== "phone") return;
  const cases = [
    { name: "a permission", control: "Approve once", op: "permission",
      a: { permission: { request: "perm-a", tool: "Bash", input: { command: "ls src" }, expires_at: Date.now() + 600000 } },
      b: { permission: { request: "perm-b", tool: "Bash", input: { command: "ls lib" }, expires_at: Date.now() + 600000 } },
      shows: "ls lib", want: { request: "perm-b", decision: "allow" } },
    { name: "a plan", control: "Accept plan", op: "dialog",
      a: { dialog: { request: "plan-a", kind: "plan", markdown: "Plan A: rename the lanes." } },
      b: { dialog: { request: "plan-b", kind: "plan", markdown: "Plan B: delete the lanes." } },
      shows: "Plan B", want: { request: "plan-b", response: { answer: "accept" } } },
    { name: "a question", control: "Blue", op: "dialog",
      a: { dialog: { request: "q-a", kind: "questions", questions: [{ question: "Which colour?", header: "Colour", multiSelect: false,
        options: [{ label: "Blue", description: "First" }, { label: "Green", description: "Second" }] }] } },
      b: { dialog: { request: "q-b", kind: "questions", questions: [{ question: "Which colour now?", header: "Colour", multiSelect: false,
        options: [{ label: "Pink", description: "First" }, { label: "Green", description: "Second" }] }] } },
      after: "Pink", shows: "Which colour now?", want: { request: "q-b", response: { answer: "choice", index: 0 } } },
  ];
  const settle = page => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 80)))));
  for (const c of cases) {
    const where = `${c.name} changed under a press (${engine})`;
    if (process.env.T1900_DEBUG) console.log("START", where);
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    try {
      await page.setViewportSize({ width: 393, height: 851 });
      await page.goto(origin + "/");
      const set = (agent) => page.evaluate((agent) => {
        const a = fixture.tickets[0].agent;
        delete a.permission; delete a.dialog;
        Object.assign(a, { state: "needs attention" }, agent);
        fixture.update();
      }, agent);
      await page.locator('button[data-mode="board"]:visible').first().click();
      const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
      if (await column.count()) await column.click();
      await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
      await set(c.a);
      const button = (name) => page.locator("#attention").getByRole("button", { name, exact: true });
      await button(c.control).scrollIntoViewIfNeeded();
      await settle(page);
      const sent = () => page.evaluate((op) => fixture.requests.filter((r) => r.op === op).map(({ request, decision, response }) =>
        op === "permission" ? { request, decision } : { request, response }), c.op);
      const node = await button(c.control).elementHandle();
      const b = await button(c.control).boundingBox();
      const p = { x: b.x + b.width / 2, y: b.y + b.height / 2 };
      const cdp = engine === "chromium" ? await context.newCDPSession(page) : null;
      if (cdp) await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: p.x, y: p.y }] });
      else { await page.mouse.move(p.x, p.y); await page.mouse.down(); }
      await set(c.b);
      await until(page, (words) => document.querySelector("#attention")?.textContent.includes(words), c.shows);
      await settle(page);
      // The same node, now B's.
      assert(await node.evaluate((el, p) => el.isConnected && document.elementFromPoint(p.x, p.y)?.closest("button") === el, p), `${where}: B is behind the same button under the finger`);
      if (cdp) await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      else await page.mouse.up();
      await settle(page);
      await settle(page);
      assert.deepEqual(await sent(), [], `${where}: the press that began on A answered nothing`);
      // A tap on B's own control answers B once.
      await page.waitForTimeout(510);
      await button(c.after || c.control).click();
      await until(page, (op) => fixture.requests.some((r) => r.op === op), c.op);
      await settle(page);
      assert.deepEqual(await sent(), [c.want], `${where}: a tap on B answers B once`);
    } finally { await page.close(); }
  }
}

// Another hand's Send under a press on this one's (T-1900 review): two
// decision hands alike, "lane" and a second, "lane-2", each answer open; a
// finger on the lane's Send; while it is down the lane hand goes and the
// conversation stands lane-2's Send, the same words in the same place,
// under the finger. The release answers neither: the press began on the
// lane's Send (`data-acts-on`: ticket, hand, revision), never lane-2's.
async function alignedSendWalk(context, engine, size) {
  if (size !== "phone") return;
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  const settle = () => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 80)))));
  try {
    await page.setViewportSize({ width: 393, height: 851 });
    await page.goto(origin + "/?answer=question&pill");
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    await until(page, () => document.querySelector(".hand-bar-count")?.textContent === "2/3");
    await page.evaluate(() => {
      const hands = fixture.tickets[0].person_hands;
      const lane = hands.find((h) => h.id === "lane");
      hands.push({ ...lane, id: "lane-2", ms: lane.ms + 1000, reason: "Which lane gets the second review?" });
      if (fixture.handDetails?.lane) fixture.handDetails["lane-2"] = fixture.handDetails.lane;
      fixture.update();
    });
    const hand = (id) => page.locator(`#chat [data-hand="${id}"]`);
    for (const id of ["lane-2", "lane"]) {
      await hand(id).getByRole("button", { name: "Answer", exact: true }).click();
      await hand(id).getByRole("radio", { name: "QA", exact: true }).check();
      await hand(id).getByRole("textbox", { name: "Optional note" }).fill(`The note on ${id}.`);
    }
    await page.evaluate(() => document.activeElement?.blur());
    await settle();
    const send = (id) => hand(id).getByRole("button", { name: "Send", exact: true });
    assert(await send("lane-2").isEnabled(), "lane-2's Send is ready");
    await send("lane").scrollIntoViewIfNeeded();
    await settle();
    const b = await send("lane").boundingBox();
    const p = { x: b.x + b.width / 2, y: b.y + b.height / 2 };
    const writes = () => page.evaluate(() => (fixture.decisionWrites?.length || 0) + (fixture.handWrites?.length || 0));
    const cdp = engine === "chromium" ? await context.newCDPSession(page) : null;
    if (cdp) await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: p.x, y: p.y }] });
    else { await page.mouse.move(p.x, p.y); await page.mouse.down(); }
    await page.evaluate(() => {
      const hands = fixture.tickets[0].person_hands;
      hands.splice(hands.findIndex((h) => h.id === "lane"), 1);
      fixture.update();
    });
    await until(page, () => !document.querySelector('#chat [data-hand="lane"]'));
    await settle();
    await page.evaluate((y) => {
      const send = [...document.querySelectorAll('#chat [data-hand="lane-2"] button')].find((el) => el.textContent.trim() === "Send").getBoundingClientRect();
      document.querySelector("#chat").scrollTop += send.top + send.height / 2 - y;
    }, p.y);
    await settle();
    const under = await page.evaluate(({ x, y }) => {
      const el = document.elementFromPoint(x, y)?.closest("button");
      return el && el.closest("[data-hand]")?.dataset.hand + " " + el.textContent.trim();
    }, p);
    assert.equal(under, "lane-2 Send", "lane-2's Send stands under the finger");
    if (cdp) await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    else await page.mouse.up();
    await settle();
    await settle();
    assert.equal(await writes(), 0, `the press on the lane's Send answered no other hand (${engine})`);
  } finally { await page.close(); }
}

// Presses that must keep working, and two more that must not (T-1900 review
// round 2). A control is the same when it is the same node in the same
// board objects, or carries the same action id (`data-press`) in them;
// never by its words or its place among its likes. Each case splits a
// press: down, a change, up. Chromium touches through CDP; WebKit's mouse
// stands in, and its click reaches the node it went down on when that
// node is still there.
// - The second Copy in a plan pressed while the first one's "Copied"
//   resets: both blocks copied, in order (red at 97d207c2, both engines).
// - A ticket key in the composer's Another ticket list pressed while that
//   ticket's title changes: the key goes into the prompt (red at
//   97d207c2, both engines).
// - The Inbox's Approve once, Deny and Yes, I trust this folder pressed on
//   request A while B replaces it on the same buttons: nothing answered, a
//   tap answers B once (red on main and at 97d207c2, both engines).
// - "Cancel the undelivered answer", the opener, pressed and opened by
//   Enter under the finger: the confirmation that takes its place cancels
//   nothing (red on main and at 97d207c2, Chromium; WebKit's mouse gives
//   the replaced node no click).
async function samePressWalk(context, engine, size) {
  if (size !== "phone") return;
  const settle = page => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 80)))));
  const fresh = async (url = "/") => {
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    await page.setViewportSize({ width: 393, height: 851 });
    await page.goto(origin + url);
    return page;
  };
  const ticketPage = async (page) => {
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
  };
  const centre = async (loc) => { const b = await loc.boundingBox(); return { x: b.x + b.width / 2, y: b.y + b.height / 2 }; };
  const down = async (page, p) => {
    const cdp = engine === "chromium" ? await context.newCDPSession(page) : null;
    if (cdp) await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: p.x, y: p.y }] });
    else { await page.mouse.move(p.x, p.y); await page.mouse.down(); }
    return async () => {
      if (cdp) await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      else await page.mouse.up();
      await settle(page);
      await settle(page);
    };
  };
  const setAgent = (page, agent) => page.evaluate((agent) => {
    const a = fixture.tickets[0].agent;
    delete a.permission; delete a.dialog; delete a.trust;
    Object.assign(a, { provider: "claude", state: "needs attention" }, agent);
    fixture.update();
  }, agent);
  const requests = (page, op) => page.evaluate((op) => fixture.requests.filter((r) => r.op === op)
    .map(({ request, decision, response }) => op === "permission" ? { request, decision } : { request, response }), op);

  // The second Copy across the first one's reset.
  {
    const where = `the second Copy in a plan (${engine})`;
    const page = await fresh();
    try {
      await ticketPage(page);
      await page.evaluate(() => {
        window.copied = [];
        Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (t) => { copied.push(t); } } });
      });
      await setAgent(page, { dialog: { request: "plan-copy", kind: "plan", markdown: "Two commands.\n\n```sh\nls src\n```\n\n```sh\nls lib\n```" } });
      const copies = page.locator("#attention .code-copy");
      await until(page, () => document.querySelectorAll("#attention .code-copy").length === 2);
      await copies.nth(1).scrollIntoViewIfNeeded();
      await settle(page);
      await copies.nth(0).click();
      await until(page, () => document.querySelector("#attention .code-copy").getAttribute("aria-label") === "Copied");
      const second = await copies.nth(1).elementHandle();
      const up = await down(page, await centre(copies.nth(1)));
      await until(page, () => document.querySelector("#attention .code-copy").getAttribute("aria-label") === "Copy");
      assert(await second.evaluate((el) => el.isConnected && el.getAttribute("aria-label") === "Copy"), `${where}: the same button, still Copy`);
      await up();
      assert.deepEqual(await page.evaluate(() => copied), ["ls src", "ls lib"], `${where}: both blocks copied, in order`);
    } finally { await page.close(); }
  }

  // A ticket key whose title changes under the press.
  {
    const where = `a ticket key whose title changed (${engine})`;
    const page = await fresh();
    try {
      await ticketPage(page);
      await page.locator("#attach").click();
      await page.locator("#attach-ticket").click();
      const pick = page.locator(".attach-pick").first();
      await pick.waitFor();
      const key = (await pick.locator("b").textContent()).trim();
      const node = await pick.elementHandle();
      const up = await down(page, await centre(pick));
      await page.evaluate((key) => {
        fixture.tickets.find((t) => t.key === key).title = "New title";
        fixture.update();
      }, key);
      await until(page, () => document.querySelector(".attach-pick")?.textContent.includes("New title"));
      assert(await node.evaluate((el) => el.isConnected), `${where}: the same row`);
      await up();
      assert((await page.locator("#prompt").inputValue()).includes(key), `${where}: ${key} went into the prompt`);
    } finally { await page.close(); }
  }

  // The Inbox: A replaced by B behind the same button.
  const inbox = [
    { name: "Approve once", op: "permission",
      a: { permission: { request: "perm-a", tool: "Bash", input: { command: "ls src" }, expires_at: Date.now() + 600000 } },
      b: { permission: { request: "perm-b", tool: "Bash", input: { command: "ls lib" }, expires_at: Date.now() + 600000 } },
      shows: "ls lib", want: { request: "perm-b", decision: "allow" } },
    { name: "Deny", op: "permission",
      a: { permission: { request: "perm-a", tool: "Bash", input: { command: "ls src" }, expires_at: Date.now() + 600000 } },
      b: { permission: { request: "perm-b", tool: "Bash", input: { command: "ls lib" }, expires_at: Date.now() + 600000 } },
      shows: "ls lib", want: { request: "perm-b", decision: "deny" } },
    { name: "Yes, I trust this folder", op: "dialog",
      a: { trust: { request: "trust-a", folder: "/path/A" } }, b: { trust: { request: "trust-b", folder: "/path/B" } },
      shows: "/path/B", want: { request: "trust-b", response: { answer: "accept" } } },
  ];
  for (const c of inbox) {
    const where = `the Inbox's ${c.name}, A replaced by B (${engine})`;
    const page = await fresh();
    try {
      await ticketPage(page);
      await setAgent(page, c.a);
      if (await page.locator("#back").isVisible()) await page.locator("#back").click();
      await page.locator('button[data-mode="agents"]:visible').first().click();
      const card = page.locator("article.need").filter({ has: page.locator('.need-open[data-id="ticket-0"]') });
      const button = card.getByRole("button", { name: c.name, exact: true });
      await button.scrollIntoViewIfNeeded();
      await settle(page);
      const node = await button.elementHandle();
      const p = await centre(button);
      const up = await down(page, p);
      await setAgent(page, c.b);
      await until(page, (words) => [...document.querySelectorAll("article.need")].some((a) => a.textContent.includes(words)), c.shows);
      await settle(page);
      assert(await node.evaluate((el, p) => el.isConnected && document.elementFromPoint(p.x, p.y)?.closest("button") === el, p), `${where}: B is behind the same button under the finger`);
      await up();
      assert.deepEqual(await requests(page, c.op), [], `${where}: the press that began on A answered nothing`);
      await page.waitForTimeout(510);
      await button.click();
      await until(page, (op) => fixture.requests.some((r) => r.op === op), c.op);
      await settle(page);
      assert.deepEqual(await requests(page, c.op), [c.want], `${where}: a tap on B answers B once`);
    } finally { await page.close(); }
  }

  // The cancel opener, opened by Enter under a held press.
  {
    const where = `"Cancel the undelivered answer" opened under the press (${engine})`;
    const page = await fresh("/?review=cancel");
    try {
      await ticketPage(page);
      const row = page.locator('[data-hand="reviewer"]:visible').first();
      const opener = row.getByRole("button", { name: "Cancel the undelivered answer", exact: true });
      await opener.scrollIntoViewIfNeeded();
      await settle(page);
      const p = await centre(opener);
      const up = await down(page, p);
      await opener.focus();
      await page.keyboard.press("Enter");
      await row.locator(".hand-editor").waitFor();
      await page.waitForTimeout(400);
      const under = await page.evaluate(({ x, y }) => {
        const el = document.elementFromPoint(x, y)?.closest("button");
        return el ? `${el.closest(".hand-editor") ? "editor" : "row"}: ${el.textContent.trim()}` : "none";
      }, p);
      assert.equal(under, "editor: Cancel the undelivered answer", `${where}: the confirmation stands under the finger`);
      await up();
      assert.deepEqual(await page.evaluate(() => (fixture.handWrites || []).filter((w) => w.op === "reply_hand")), [], `${where}: nothing was cancelled`);
      // A tap on the confirmation cancels, once.
      await page.waitForTimeout(510);
      await row.locator(".hand-editor").getByRole("button", { name: "Cancel the undelivered answer", exact: true }).click();
      await until(page, () => (fixture.handWrites || []).some((w) => w.op === "reply_hand"));
      assert.equal(await page.evaluate(() => fixture.handWrites.filter((w) => w.op === "reply_hand" && w.input.kind === "cancel").length), 1, `${where}: a tap on the confirmation cancels once`);
    } finally { await page.close(); }
  }
}

// Contrast from the pixels a screenshot actually drew, mask and theme ground
// included: a computed style cannot see `.chat`'s `mask-image`.
function pngContrast(buf) {
  let off = 8, width = 0, height = 0, bpp = 4;
  const idats = [];
  while (off < buf.length) {
    const len = buf.readUInt32BE(off);
    const type = buf.toString("ascii", off + 4, off + 8);
    const data = buf.subarray(off + 8, off + 8 + len);
    off += 12 + len;
    if (type === "IHDR") {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      assert.equal(data[8], 8, "8-bit screenshot PNG");
      bpp = data[9] === 2 ? 3 : 4;
    } else if (type === "IDAT") idats.push(data);
    else if (type === "IEND") break;
  }
  const raw = zlib.inflateSync(Buffer.concat(idats));
  const stride = width * bpp;
  const px = new Uint8Array(height * stride);
  for (let y = 0; y < height; y++) {
    const f = raw[y * (stride + 1)], src = y * (stride + 1) + 1, dst = y * stride;
    for (let i = 0; i < stride; i++) {
      const x = raw[src + i];
      const a = i >= bpp ? px[dst + i - bpp] : 0;
      const b = y > 0 ? px[dst - stride + i] : 0;
      const c = i >= bpp && y > 0 ? px[dst - stride + i - bpp] : 0;
      let pr = 0;
      if (f === 1) pr = a;
      else if (f === 2) pr = b;
      else if (f === 3) pr = (a + b) >> 1;
      else if (f === 4) {
        const p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
        pr = pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      }
      px[dst + i] = (x + pr) & 0xff;
    }
  }
  const lin = (c) => { const v = c / 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
  let lo = Infinity, hi = -Infinity;
  for (let i = 0; i < px.length; i += bpp) {
    const lum = 0.2126 * lin(px[i]) + 0.7152 * lin(px[i + 1]) + 0.0722 * lin(px[i + 2]);
    if (lum < lo) lo = lum;
    if (lum > hi) hi = lum;
  }
  return (hi + 0.05) / (lo + 0.05);
}

// No fade over a hand's buttons (T-1911, the person's choice): whenever any
// tappable part of a hand sits in the 72 px band the fade would cover, the
// fade is off — beside the pill while nothing waits, and over Send, Close, an
// option or a note field while a page of new words waits with the pill shown.
// As soon as no hand control sits in the band, the fade comes back over plain
// messages and code blocks, and no row moves across any transition.
async function handFadeWalk(context, engine, size) {
  if (size !== "phone" && size !== "desktop") return;
  const cases = size === "desktop"
    ? [{ label: "desktop", width: 1440, height: 950 }]
    : [
      { label: "393x851-430", width: 393, height: 851, shown: 430 },
      { label: "393x851-500", width: 393, height: 851, shown: 500 },
      { label: "393x851-380", width: 393, height: 851, shown: 380 },
      { label: "393x680", width: 393, height: 680 },
    ];
  const wrappedNote = "The release waits for the phone layout check, then the store review. ".repeat(4).slice(0, 220);
  for (const c of cases) {
    const where = `${engine} ${c.label}`;
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    try {
      await page.setViewportSize({ width: c.width, height: c.height });
      await page.goto(origin + "/?answer=question&pill&fadeband");
      await page.locator('button[data-mode="board"]:visible').first().click();
      const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
      if (await column.count()) await column.click();
      await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
      await until(page, () => document.querySelector(".hand-bar-count")?.textContent === "2/2");
      const chat = page.locator("#chat"), jump = page.locator("#latest");
      const settle = () => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 80)))));
      const keyboard = h => page.evaluate(h => {
        if (window.visualViewport instanceof VisualViewport) return;
        visualViewport.height = h;
        visualViewport.dispatchEvent(new Event("resize"));
      }, h);
      if (size === "phone") await keyboard(c.height);
      if (c.shown) {
        await page.locator("#prompt").focus();
        await keyboard(c.shown);
        await until(page, () => document.documentElement.dataset.keyboard === "up");
        await page.evaluate(() => document.activeElement?.blur());
      }
      await settle();
      await settle();

      const fade = () => chat.evaluate(n => { const s = getComputedStyle(n); return (s.maskImage || s.webkitMaskImage || "none") !== "none"; });
      const pillShown = () => jump.evaluate(el => !!el.getClientRects().length && getComputedStyle(el).visibility === "visible");
      const layout = () => chat.evaluate(n => ({
        scrollTop: Math.round(n.scrollTop * 2) / 2,
        clientHeight: n.clientHeight,
        scrollHeight: n.scrollHeight,
        tops: [...n.querySelectorAll("[data-row-key]")].map(el => [el.dataset.rowKey, Math.round(el.getBoundingClientRect().top * 2) / 2]),
      }));
      const controlsInBand = () => chat.evaluate(n => {
        const box = n.getBoundingClientRect(), top = Math.max(box.top, box.bottom - 72);
        return [...n.querySelectorAll(".chat-hand :is(button, input, textarea, select, a[href], label)")].filter(el => {
          const r = el.getBoundingClientRect();
          return r.width > 0 && r.height > 0 && r.right > box.left && r.left < box.right && r.bottom > top && r.top < box.bottom;
        }).map(el => el.getAttribute("aria-label") || el.textContent.trim() || el.tagName);
      });
      const placeDelta = async (delta) => {
        await chat.evaluate((n, d) => {
          n.scrollTop = Math.round(n.scrollTop + d);
          n.dispatchEvent(new WheelEvent("wheel"));
        }, delta);
        await settle();
        await settle();
      };
      // Measure a slice of `selector` (clear of `#latest` and its 44 px drop
      // shadow) in place and again shifted `lift` integer px above the 72 px band.
      const assertUnmaskedContrast = async (what, selector, sliceOf, lift = 96) => {
        const inClip = await page.evaluate(({ selector, sliceOf }) => {
          const el = document.querySelector(selector), r = el.getBoundingClientRect();
          const pill = document.querySelector("#latest").getBoundingClientRect();
          const box = document.querySelector("#chat").getBoundingClientRect();
          return sliceOf === "above-pill"
            ? { x: Math.ceil(r.left + 4), y: Math.ceil(Math.max(r.top + 2, box.bottom - 70)),
                width: Math.floor(r.width - 8), height: Math.floor(Math.min(r.bottom, pill.top - 3) - Math.ceil(Math.max(r.top + 2, box.bottom - 70))) }
            : sliceOf === "left-of-pill"
              ? { x: Math.ceil(r.left + 3), y: Math.ceil(Math.max(r.top + 3, box.bottom - 46)),
                  width: Math.floor(Math.min(r.right - 3, pill.left - 50) - Math.ceil(r.left + 3)),
                  height: Math.floor(Math.min(r.bottom - 3, box.bottom - 6) - Math.ceil(Math.max(r.top + 3, box.bottom - 46))) }
              : { x: Math.ceil(r.left + 2), y: Math.ceil(r.top + 3), width: Math.floor(r.width - 4), height: Math.floor(r.height - 6) };
        }, { selector, sliceOf });
        assert(inClip.width >= 16 && inClip.height >= 6, `${where} (${what}): uncovered slice ${JSON.stringify(inClip)}`);
        const relY = await page.evaluate(({ selector, y }) => y - document.querySelector(selector).getBoundingClientRect().top, { selector, y: inClip.y });
        const inBand = pngContrast(await page.screenshot({ clip: inClip, animations: "disabled" }));
        const wasTop = await chat.evaluate(n => n.scrollTop);
        await placeDelta(lift);
        const aboveY = await page.evaluate(({ selector, relY, height }) => {
          const r = document.querySelector(selector).getBoundingClientRect();
          const box = document.querySelector("#chat").getBoundingClientRect();
          const y = Math.round(r.top + relY);
          return { y, clear: y >= box.top + 2 && y + height <= box.bottom - 72 };
        }, { selector, relY, height: inClip.height });
        assert(aboveY.clear, `${where} (${what}): lifted slice stands clear of the 72 px band`);
        const noMask = pngContrast(await page.screenshot({ clip: { ...inClip, y: aboveY.y }, animations: "disabled" }));
        await chat.evaluate((n, top) => { n.scrollTop = top; n.dispatchEvent(new WheelEvent("wheel")); }, wasTop);
        await settle();
        await settle();
        assert(inBand >= 4.5, `${where} (${what}): contrast ${inBand.toFixed(2)}:1 >= 4.5:1`);
        const tol = sliceOf === "above-pill" ? 0.45 : 0.25;
        assert(Math.abs(inBand - noMask) < tol, `${where} (${what}): contrast ${inBand.toFixed(2)}:1 matches no-mask ${noMask.toFixed(2)}:1`);
      };

      // 1. A button beside the pill (nothing waiting): `reviewer`'s left-aligned
      // Answer sits inside the 72 px band and strictly left of Jump to latest.
      const answerSel = '#chat [data-hand="reviewer"] button';
      await chat.evaluate((n, sel) => {
        const b = n.querySelector(sel).getBoundingClientRect(), box = n.getBoundingClientRect();
        n.scrollTop = Math.round(n.scrollTop + b.bottom - (box.bottom - 16));
        n.dispatchEvent(new WheelEvent("wheel"));
      }, answerSel);
      await settle();
      await settle();
      const beside = await page.evaluate((sel) => {
        const b = document.querySelector(sel).getBoundingClientRect();
        const p = document.querySelector("#latest").getBoundingClientRect();
        const box = document.querySelector("#chat").getBoundingClientRect();
        return { leftOfPill: b.right < p.left - 8, inBand: b.bottom > box.bottom - 72 && b.bottom <= box.bottom };
      }, answerSel);
      assert(beside.leftOfPill && beside.inBand, `${where}: Answer sits in the band beside the pill (${JSON.stringify(beside)})`);
      assert(await pillShown(), `${where}: pill stays shown beside Answer`);
      assert(!(await fade()), `${where}: no fade over a button beside the pill`);
      await assertUnmaskedContrast("Answer beside pill", answerSel, "whole");
      if (c.label === "393x851-430" || c.label === "desktop")
        await page.screenshot({ path: path.join(output, `${c.label}-hand-beside-pill.png`), ...(c.shown && { clip: { x: 0, y: 0, width: c.width, height: c.shown } }), animations: "disabled" });

      // Crossing the 72 px threshold (2 px inside -> 2 px above -> back, and
      // 2 px below the box's foot): the fade returns immediately over the plain
      // message, and no layout changes across the transition.
      await chat.evaluate((n, sel) => {
        const b = n.querySelector(sel).getBoundingClientRect(), box = n.getBoundingClientRect();
        n.scrollTop = Math.round(n.scrollTop + b.bottom - (box.bottom - 70));
        n.dispatchEvent(new WheelEvent("wheel"));
      }, answerSel);
      await settle();
      await settle();
      assert(!(await fade()), `${where}: 2 px in the band keeps the fade off`);
      const beforeCross = await layout();
      await placeDelta(4);
      assert.deepEqual(await controlsInBand(), [], `${where}: 2 px above the band leaves no control in it`);
      assert(await fade(), `${where}: the fade is back over a plain message as soon as no control is in the band`);
      const crossed = await layout();
      assert.equal(crossed.scrollTop, beforeCross.scrollTop + 4, `${where}: scroll moved by exact 4 px`);
      assert.equal(crossed.clientHeight, beforeCross.clientHeight, `${where}: height unchanged across fade on`);
      assert.equal(crossed.scrollHeight, beforeCross.scrollHeight, `${where}: scrollHeight unchanged across fade on`);
      for (let i = 0; i < beforeCross.tops.length; i++)
        assert(Math.abs((crossed.tops[i][1] - beforeCross.tops[i][1]) + 4) <= 0.5, `${where}: row ${beforeCross.tops[i][0]} did not reflow`);
      await placeDelta(-4);
      assert(!(await fade()), `${where}: returning 2 px into the band drops the fade again`);
      assert.deepEqual(await layout(), beforeCross, `${where}: every row's top and scrollTop equal before and after`);

      // Leaving out the bottom of `.chat` (`r.top >= box.bottom`) also brings the fade back.
      await chat.evaluate((n, sel) => {
        const b = n.querySelector(sel).getBoundingClientRect(), box = n.getBoundingClientRect();
        n.scrollTop = Math.round(n.scrollTop + b.top - (box.bottom + 3));
        n.dispatchEvent(new WheelEvent("wheel"));
      }, answerSel);
      await settle();
      await settle();
      assert.deepEqual(await controlsInBand(), [], `${where}: Answer scrolled below the box's foot`);
      assert(await fade(), `${where}: the fade is back once the control drops below the box`);

      // 2. Open `lane` (options, wrapped note, Send and Close), scroll Send into
      // the pill's strip (pill hidden, fade off), then land a waiting page:
      // pill appears ("New words"), fade stays off, zero layout change.
      const lane = page.locator('#chat [data-hand="lane"]');
      await lane.getByRole("button", { name: "Answer", exact: true }).click();
      await lane.getByRole("radio", { name: "QA", exact: true }).check();
      await lane.getByRole("textbox", { name: "Optional note" }).fill(wrappedNote);
      await page.evaluate(() => document.activeElement?.blur());
      if (c.shown) await keyboard(c.shown);
      await settle();
      await settle();
      const sendSel = '#chat [data-hand="lane"] [data-press="send"]';
      const closeSel = '#chat [data-hand="lane"] [data-press="close"]';
      const optSel = '#chat [data-hand="lane"] .decision-radio';
      const noteSel = '#chat [data-hand="lane"] textarea.line-field';
      await chat.evaluate((n, sel) => {
        const s = n.querySelector(sel).getBoundingClientRect(), p = document.querySelector("#latest").getBoundingClientRect();
        n.scrollTop = Math.round(n.scrollTop + s.bottom - p.bottom);
        n.dispatchEvent(new WheelEvent("wheel"));
      }, sendSel);
      await settle();
      await settle();
      assert(!(await fade()), `${where}: no fade before the waiting page`);
      const beforeBurst = await layout();
      await page.evaluate(() => {
        fixture.transcript.push(...Array.from({ length: 12 }, (_, i) => ({ at: 900 + i * 10, ms: Date.now(), kind: "reply", text: `Burst ${i}` })));
        fixture.update();
      });
      await until(page, () => document.querySelector("#latest span")?.textContent === "New words · Jump to latest");
      await settle();
      await settle();
      assert(await pillShown(), `${where}: waiting page shows New words`);
      assert(!(await fade()), `${where}: waiting page keeps the fade off over the hand's controls`);
      assert.deepEqual(await layout(), beforeBurst, `${where}: waiting page moved no row and changed no scrollTop`);

      // Each of the four controls in the band with a page waiting, and its contrast:
      // (a) Option alone in the band (note, Send and Close below the box's foot).
      await chat.evaluate((n, sel) => {
        const o = n.querySelector(sel).getBoundingClientRect(), box = n.getBoundingClientRect();
        n.scrollTop = Math.round(n.scrollTop + o.bottom - (box.bottom - 14));
        n.dispatchEvent(new WheelEvent("wheel"));
      }, optSel);
      await settle();
      await settle();
      assert((await controlsInBand()).every(name => name === "QA" || name.startsWith("QA") || name === "Review"), `${where}: only options in the band`);
      assert(await pillShown() && !(await fade()), `${where}: option in the band with a page waiting keeps pill and drops fade`);
      await assertUnmaskedContrast("option with page waiting", optSel, "left-of-pill");

      // (b) Note field alone in the band (options >40 px above the band; wrapped Send and Close below the box, even at 380 visible).
      await chat.evaluate((n, sel) => {
        const t = n.querySelector(sel).getBoundingClientRect(), box = n.getBoundingClientRect();
        n.scrollTop = Math.round(n.scrollTop + t.top - (box.bottom - 34));
        n.dispatchEvent(new WheelEvent("wheel"));
      }, noteSel);
      await settle();
      await settle();
      assert.deepEqual(await controlsInBand(), ["Optional note"], `${where}: only the note field in the band`);
      assert(await pillShown() && !(await fade()), `${where}: note field in the band with a page waiting keeps pill and drops fade`);
      await assertUnmaskedContrast("note field with page waiting", noteSel, "left-of-pill");

      // (c) Send in the band with a page waiting, its glyphs uncovered above `#latest`.
      await chat.evaluate((n, sel) => {
        const s = n.querySelector(sel).getBoundingClientRect(), box = n.getBoundingClientRect();
        n.scrollTop = Math.round(n.scrollTop + s.bottom - (box.bottom - 44));
        n.dispatchEvent(new WheelEvent("wheel"));
      }, sendSel);
      await settle();
      await settle();
      assert((await controlsInBand()).includes("Send"), `${where}: Send is in the band`);
      assert(await pillShown() && !(await fade()), `${where}: Send in the band with a page waiting keeps pill and drops fade`);
      await assertUnmaskedContrast("Send with page waiting", sendSel, "above-pill");

      // (d) Close in the band with a page waiting: both alone at the top of the
      // band and at the foot beside "New words" (the cold review's 2.3–3.0 case).
      await chat.evaluate((n, sel) => {
        const cl = n.querySelector(sel).getBoundingClientRect(), box = n.getBoundingClientRect();
        n.scrollTop = Math.round(n.scrollTop + cl.top - (box.bottom - 68));
        n.dispatchEvent(new WheelEvent("wheel"));
      }, closeSel);
      await settle();
      await settle();
      assert.deepEqual(await controlsInBand(), ["Close"], `${where}: only Close in the band`);
      assert(await pillShown() && !(await fade()), `${where}: Close alone in the band drops the fade`);
      await chat.evaluate((n, sel) => {
        const cl = n.querySelector(sel).getBoundingClientRect(), box = n.getBoundingClientRect();
        n.scrollTop = Math.round(n.scrollTop + cl.bottom - (box.bottom - 14));
        n.dispatchEvent(new WheelEvent("wheel"));
      }, closeSel);
      await settle();
      await settle();
      assert(await pillShown() && !(await fade()), `${where}: Close at the foot with a page waiting drops the fade`);
      await assertUnmaskedContrast("Close with page waiting", closeSel, "whole");
      if (c.label === "393x851-430" || c.label === "desktop")
        await page.screenshot({ path: path.join(output, `${c.label}-hand-waiting-no-fade.png`), ...(c.shown && { clip: { x: 0, y: 0, width: c.width, height: c.shown } }), animations: "disabled" });

      // 3. Neighbours with the waiting page still up: scroll Close 3 px above
      // the band into the plain message, then into the fenced code block —
      // both fade, and returning Close into the band leaves layout identical.
      const atClose = await layout();
      const toOut = await chat.evaluate((n, sel) => {
        const cl = n.querySelector(sel).getBoundingClientRect(), box = n.getBoundingClientRect();
        return Math.round(cl.bottom - (box.bottom - 75));
      }, closeSel);
      await placeDelta(toOut);
      assert.deepEqual(await controlsInBand(), [], `${where}: Close cleared the band above the plain message`);
      assert(await pillShown() && await fade(), `${where}: plain message under a waiting page still fades`);
      await chat.evaluate(n => {
        const pre = n.querySelector("pre").getBoundingClientRect(), box = n.getBoundingClientRect();
        n.scrollTop = Math.round(n.scrollTop + pre.bottom - (box.bottom - 8));
        n.dispatchEvent(new WheelEvent("wheel"));
      });
      await settle();
      await settle();
      assert.deepEqual(await controlsInBand(), [], `${where}: no hand control beside the code block`);
      assert(await pillShown() && await fade(), `${where}: code block under a waiting page still fades`);
      if (c.label === "393x851-430" || c.label === "desktop")
        await page.screenshot({ path: path.join(output, `${c.label}-code-still-fades.png`), ...(c.shown && { clip: { x: 0, y: 0, width: c.width, height: c.shown } }), animations: "disabled" });
      await chat.evaluate((n, top) => { n.scrollTop = top; n.dispatchEvent(new WheelEvent("wheel")); }, atClose.scrollTop);
      await settle();
      await settle();
      assert(!(await fade()), `${where}: returning to Close drops the fade again`);
      assert.deepEqual(await layout(), atClose, `${where}: returning across the transition leaves every row's top and scrollTop equal`);
    } finally { await page.close(); }
  }
}

async function earlierCrownWalk(context, size) {
  const question = "was it merged and shipped already?";
  for (const scenario of ["wake", "clear", "no-seat"]) {
    const page = await context.newPage();
    page.setDefaultTimeout(6000);
    try {
      await page.goto(origin + "/?answer=plain&earlier-crown=" + scenario);
      await page.locator('button[data-mode="board"]:visible').first().click();
      const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
      if (await column.count()) await column.click();
      await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
      // In the conversation while the seat holds it (T-1869), and on the
      // page's own list once no agent does.
      const row = page.locator('[data-hand="reviewer"]');
      const button = name => row.getByRole("button", {name, exact:true});
      const field = row.getByRole("textbox", {name:"Ask codex"});
      const writes = () => page.evaluate(() => fixture.handWrites || []);
      const shot = async (name, target = row) => {
        await target.scrollIntoViewIfNeeded();
        await page.screenshot({path:path.join(output, size+"-earlier-crown-"+name+".png"), animations:"disabled"});
      };
      await button("Clarify…").click();
      await field.fill(question);
      if (scenario === "wake") {
        // Disconnect while editing. A reconnect must never submit the draft.
        await page.evaluate(() => {
          fixture.relayDown = true;
          dispatchEvent(new Event("offline"));
          for (const socket of fixture.sockets) socket.close();
        });
        await page.locator('#shell[data-link="nonet"]').waitFor({state:"attached"});
        await row.getByText("Your draft", {exact:true}).waitFor();
        await row.getByText(question, {exact:true}).waitFor();
        assert.equal(await button("Send question").count(), 0);
        assert.deepEqual(await writes(), []);
        await shot("offline");
        await page.evaluate(() => {
          fixture.relayDown = false;
          dispatchEvent(new Event("online"));
        });
        await field.waitFor();
        assert.equal(await field.inputValue(), question);
        assert.deepEqual(await writes(), []);
        await shot("reconnected");
      }
      await button("Send question").click();
      if (scenario === "no-seat") {
        await row.getByText("Your draft", {exact:true}).waitFor();
        await row.getByText(question, {exact:true}).waitFor();
        assert.equal(await button("Send question").count(), 0);
        await row.getByText("Asker unavailable", {exact:true}).waitFor();
        await shot("no-seat");
        assert.deepEqual(await page.evaluate(() => {
          const ticket = fixture.tickets[0], h = ticket.person_hands[1];
          return [ticket.agent, h.status, h.option, fixture.handWrites.length];
        }), [null, "open", undefined, 1]);
        continue;
      }
      await row.getByText("Queued", {exact:true}).waitFor();
      const submitted = await writes();
      assert.equal(submitted.length, 1);
      const [initial] = submitted;
      assert.equal(initial.op, "answer_hand");
      assert.deepEqual(initial.input, {id:"reviewer", revision:0, kind:"clarify", text:question});
      if (scenario === "clear") {
        // The old submission has no receipt. Another clear leaves the
        // question for review until the person accepts the duplicate risk.
        await page.evaluate(() => {
          const h = fixture.tickets[0].person_hands[1];
          h.status = "sending";
          fixture.update();
        });
        await row.getByText("Sending…", {exact:true}).waitFor();
        await page.evaluate(() => {
          const h = fixture.tickets[0].person_hands[1];
          fixture.conversation = "conversation-c";
          fixture.transcript = [{at:0, ms:Date.now(), kind:"reply", text:"New conversation."}];
          h.status = "delivery_unknown";
          h.review = {action:"resend", previous:fixture.handWrites[0].operation};
          fixture.reviewDetails = {original:{id:h.id, revision:h.revision, kind:"clarify", text:h.option}};
          fixture.update();
        });
        await page.locator("#chat").getByText("New conversation.", {exact:true}).waitFor();
        await row.getByText("Delivery unknown", {exact:true}).waitFor();
        await button("Resend…").click();
        await row.getByText("These words may reach codex twice.").waitFor();
        await row.getByText(question, {exact:true}).waitFor();
        await shot("confirm-resend");
        await button("Back").click();
        await button("Resend…").click();
        assert.deepEqual(await writes(), [initial]);
        await page.waitForTimeout(510);
        await button("Send again").click();
        await row.getByText("Queued", {exact:true}).waitFor();
        await row.getByText(question, {exact:true}).waitFor();
        const sent = await writes();
        assert.equal(sent.length, 2);
        assert.equal(sent[1].op, "reply_hand");
        assert.equal(sent[1].previous, initial.operation);
        assert.notEqual(sent[1].operation, initial.operation);
        assert.deepEqual(sent[1].input, {id:"reviewer", revision:1, kind:"resend", text:"Send again"});
        await shot("resent");
        continue;
      }

      await row.getByText("Waiting for codex to resume.").waitFor();
      await shot("sleeping");
      await page.evaluate(() => fixture.wakeCrown());
      await row.getByText("Waiting for codex", {exact:true}).waitFor();
      await shot("waiting");
      await page.evaluate(() => {
        fixture.wakeCrown(); // Another idle sample must not deliver again.
        const h = fixture.tickets[0].person_hands[1];
        Object.assign(h, {reason:"Already shipped in the last release.", status:"open", waits:true,
          revision:h.revision+1, earlier_conversation:false, actions:["clarify"], option:undefined, ms:Date.now()});
        fixture.update();
      });
      const renewed = page.locator('#chat [data-hand="reviewer"]');
      await renewed.getByText("Already shipped in the last release.", {exact:true}).waitFor();
      await renewed.getByRole("button", {name:"Clarify…"}).waitFor();
      assert.equal(await page.locator('[data-hand="reviewer"]').count(), 1);
      assert.equal(await page.locator("#chat").getByText(question, {exact:true}).count(), 1);
      assert.deepEqual(await writes(), [initial]);
      await shot("renewed", renewed);
    } catch (error) {
      await page.screenshot({path:path.join(output, size+"-earlier-crown-"+scenario+"-failure.png")});
      throw error;
    } finally { await page.close(); }
  }
}

async function atLimit(row, field, max, name) {
  const button = name => row.getByRole("button", {name, exact:true});
  const n = v => v.toLocaleString("en-US");
  await field.fill("x".repeat(max + 1));
  await row.locator(".field-bytes").getByText(`${n(max + 1)} of ${n(max)} bytes · 1 over`, { exact: true }).waitFor();
  assert.equal(await field.getAttribute("aria-invalid"), "true");
  assert(await button(name).isDisabled(), name + " is off one byte over");
  await field.fill("x".repeat(max));
  await row.locator(".field-bytes").getByText(`${n(max)} of ${n(max)} bytes`, { exact: true }).waitFor();
  assert.equal(await field.getAttribute("aria-invalid"), "false");
  assert(!await button(name).isDisabled(), name + " goes at the limit");
}

async function ordinaryHandWalk(context, size) {
  for (const kind of ["question", "plain", "step", "step-reply", "notice"]) {
    const page = await context.newPage();
    page.setDefaultTimeout(6000);
    try {
      await page.goto(origin + "/?answer=" + kind);
      await page.locator('button[data-mode="board"]:visible').first().click();
      const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
      if (await column.count()) await column.click();
      await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
      await until(page, () => document.querySelector(".hand-bar-count")?.textContent === "2/3");
      const row = page.locator('#chat [data-hand="reviewer"]');
      const button = name => row.getByRole("button",{name,exact:true});
      await button(kind === "plain" ? "Clarify…" : "Answer").click();
      const shot = async (name, keyboard = false) => {
        await page.mouse.move(0,0);
        await page.evaluate(async () => { await document.fonts.ready; await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))); });
        await page.screenshot({path:path.join(output,size+"-hand-"+name+".png"),animations:"disabled",
          ...(keyboard && {clip:{x:0,y:0,width:390,height:500}})});
      };
      const words = kind === "step-reply" ? "Issuer\t17\nStill listed" : kind === "plain" ? "Which phone should I check first?" :
        kind === "question" ? "Start with the keyboard flow.\nCheck that Send stays visible." : undefined;
      // At the limit the words go; one byte past, the count says so and
      // the action is off (T-1887 review).
      const action = kind === "plain" ? "Send question" : (kind === "question" || kind === "step-reply") ? "Send answer" : kind === "notice" ? "Got it" : "Send";
      let field;
      if (kind === "step") {
        assert.equal(await button("Reply…").count(), 0); // Older host advertises only completion and clarification.
        await button("I’ve done it").click();
        field = row.getByRole("textbox",{name:"Optional note"});
        await atLimit(row, field, 512, "Send");
        await field.fill("Checked on the small phone.");
      } else if (words) {
        if (kind === "step-reply") await button("Reply…").click();
        field = row.getByRole("textbox",{name:kind === "plain" ? "Ask codex" : "Your answer"});
        assert(await button(action).isDisabled());
        if (kind === "question") {
          await field.fill("/review");
          await button(action).click();
          await row.getByText(/would run a provider command/).waitFor();
          assert.equal(await field.inputValue(), "/review");
          assert(await button(action).isDisabled());
          await row.getByRole("link").waitFor();
        }
        await atLimit(row, field, 8192, action);
        await field.fill(words);
      }
      await button(action).scrollIntoViewIfNeeded();
      await shot(kind);
      if (field && size === "phone") {
        await field.focus();
        await page.evaluate(()=>{visualViewport.height=500;visualViewport.dispatchEvent(new Event("resize"));});
        await until(page,()=>document.documentElement.dataset.keyboard==="up");
        await until(page,()=> {
          const editor=document.querySelector(".hand-editor");
          const rect=editor?.querySelector(".decision-confirm-controls")?.getBoundingClientRect();
          return rect && rect.top >= editor.closest("#chat").getBoundingClientRect().top-1 && rect.bottom <= 501;
        });
        await shot(kind+"-keyboard",true);
        await page.evaluate(()=>{visualViewport.height=844;visualViewport.dispatchEvent(new Event("resize"));});
      }
      if (kind === "question") {
        await field.focus();
        const chat=page.locator("#chat");
        // Check a snapshot alone, then the earlier page separately. A
        // prepend changes scrollTop to keep the row at the same screen y.
        await chat.evaluate(el=>{
          fixture.holdOlder = true;
          el.dispatchEvent(new WheelEvent("wheel",{bubbles:true,deltaY:-300}));
          el.scrollTop=12;
        });
        await until(page,()=>document.querySelector("#chat").scrollTop < 25);
        await page.evaluate(()=>{fixture.tickets[0].person_hands[2].reason="Review on the board";fixture.update();});
        await page.locator('#chat [data-hand="record"]').getByText("Review on the board",{exact:true}).waitFor({state:"attached"});
        assert(await chat.evaluate(el=>el.scrollTop < 30), "new snapshot respects deliberate scroll with a focused answer");
        await until(page,()=>fixture.heldTranscript.length > 0);
        const first = await chat.locator("[data-row-key]").first().elementHandle();
        const y = (await first.boundingBox()).y;
        await page.evaluate(()=>{fixture.holdOlder=false; fixture.releaseTranscript();});
        await until(page,el=>document.querySelector("#chat [data-row-key]") !== el, first);
        const shift = (await first.boundingBox()).y - y;
        assert(Math.abs(shift) <= 0.5, `the earlier page moved the row by ${shift}px`);
        await field.press("End"); await field.press("!");
      }
      assert.equal(await row.getByRole("button",{name:"Copy words"}).count(),0);
      if (kind === "notice") await page.waitForTimeout(510);
      await button(action).click();
      await row.getByText(kind === "notice" ? "Acknowledged" : "Queued", {exact:true}).waitFor();
      assert.equal(await page.locator(".hand-bar-count").textContent(), "1/2",
        "after sending, prefer the remaining actionable hand to the newer board-only stop");
      const writes=await page.evaluate(()=>fixture.handWrites);
      const accepted=writes.filter(r=>r.input.text !== "/review");
      assert.equal(accepted.length,1);
      assert.equal(accepted[0].input.kind, {question:"answer",plain:"clarify",step:"done","step-reply":"answer",notice:"acknowledge"}[kind]);
      assert.equal(accepted[0].input.text, words ? words.replace(/\t/g, " ") + (kind === "question" ? "!" : "") : kind === "step" ? "I’ve done it" : "Acknowledge");
      if (kind === "step") assert.equal(accepted[0].input.note,"Checked on the small phone.");
      await row.scrollIntoViewIfNeeded(); await shot(kind+"-receipt");
    } finally { await page.close(); }
  }
}

// Every box of a hand row that reaches past the row, and whether the row,
// the conversation, the hand bar and the page stay inside the page's width
// (T-1785).
function handSpill(el) {
  const box = el.getBoundingClientRect(), width = document.documentElement.clientWidth;
  const out = [...el.querySelectorAll("*")].filter(n => n.getClientRects().length).map(n => {
    const r = n.getBoundingClientRect();
    return { what: n.tagName.toLowerCase() + (n.className && typeof n.className === "string" ? "." + n.className.split(" ")[0] : ""),
      left: Math.round(r.left), right: Math.round(r.right) };
  }).filter(r => r.left < box.left - 0.5 || r.right > box.right + 0.5);
  const bar = document.querySelector("#hand-bar")?.getBoundingClientRect();
  return { out, row: box.right <= width, chat: document.querySelector("#chat").scrollWidth <= document.querySelector("#chat").clientWidth,
    bar: !bar || bar.right <= width, page: document.documentElement.scrollWidth <= width };
}
const fits = { out: [], row: true, chat: true, bar: true, page: true };

// A hand whose words hold a long path (T-1785): the card, its words, the
// answer box and its buttons stay inside the row and the page; the hand bar
// keeps its one line.
async function longPathHandWalk(context, size) {
  const page = await context.newPage();
  page.setDefaultTimeout(6000);
  try {
    await page.goto(origin + "/?answer=question&long-path");
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    const row = page.locator('#chat [data-hand="reviewer"]');
    await row.getByRole("button", { name: "Answer", exact: true }).click();
    await row.getByRole("textbox", { name: "Your answer" }).waitFor();
    await row.getByText(/backend-monolith-service-account/).waitFor();
    await row.getByRole("button", { name: "Send answer", exact: true }).scrollIntoViewIfNeeded();
    await page.evaluate(async () => { await document.fonts.ready; await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))); });
    const spill = await row.evaluate(handSpill);
    await page.mouse.move(0, 0);
    await page.screenshot({ path: path.join(output, size + "-hand-long-path.png"), animations: "disabled" });
    assert.deepEqual(spill, fits, "a hand with a long path stays inside its card and the page");
  } finally { await page.close(); }
}

// A chosen option no line can break (T-1785 review): the queued and the
// delivered receipt keep it inside the card.
async function longOptionReceiptWalk(context, size) {
  const page = await context.newPage();
  page.setDefaultTimeout(6000);
  const option = "W".repeat(80);
  try {
    await page.goto(origin + "/");
    await page.evaluate(option => { fixture.decisionOptions = [option, "Review"]; }, option);
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    const lane = page.locator('#chat [data-hand="lane"]');
    await lane.getByRole("button", { name: "Answer", exact: true }).click();
    await lane.getByRole("radio", { name: option, exact: true }).check();
    await lane.getByRole("button", { name: "Send", exact: true }).click();
    const receipt = async (label) => {
      await lane.getByText(label, { exact: true }).waitFor();
      assert.equal(await lane.locator(".hand-receipt strong").textContent(), option);
      await lane.scrollIntoViewIfNeeded();
      await page.mouse.move(0, 0);
      await page.evaluate(async () => { await document.fonts.ready; await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))); });
      await page.screenshot({ path: path.join(output, size + "-hand-long-option-" + label.toLowerCase() + ".png"), animations: "disabled" });
      assert.deepEqual(await lane.evaluate(handSpill), fits, `the ${label.toLowerCase()} receipt keeps a long option inside its card`);
    };
    await receipt("Queued");
    await page.evaluate(() => {
      const hand = fixture.tickets[0].person_hands[0];
      Object.assign(hand, { status: "delivered", waits: false, action: "", closed_by: "answered", revision: hand.revision + 1 });
      fixture.update();
    });
    await receipt("Answered");
  } finally { await page.close(); }
}

// Leaving the ticket page: Back or Close where the page has one; beside
// the list (a tablet), by opening another ticket.
async function leaveTicket(page) {
  let closedOverlay = false;
  if (await page.locator("#back").isVisible()) await page.locator("#back").click();
  else if (await page.locator("#close-detail").isVisible()) {
    await page.locator("#close-detail").click();
    closedOverlay = true;
  }
  else {
    const column = page.locator('button.column-tab[data-column="TODO"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="background-0"]:visible').first().click();
    await until(page, () => document.querySelector("#selection")?.textContent.includes("Recheck the release notes"));
    return;
  }
  await until(page, () => !document.querySelector("#chat")?.getClientRects().length);
  if (closedOverlay) await page.waitForTimeout(510);
}

// An earlier conversation's hands (T-1858): the crown's closed hands of its
// earlier conversation stay off the page (T-1643's rule on the board), so
// they never pile over the conversation; one still waiting heads it, each
// hand its own entry, and the conversation keeps the pane.
async function earlierHandsWalk(context, size) {
  const page = await context.newPage();
  page.setDefaultTimeout(6000);
  const open = async () => {
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    await page.locator('#chat [data-hand="h-last"]').waitFor();
    await page.locator("#chat .chat-act").waitFor();
    await page.evaluate(async () => { await document.fonts.ready; await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))); });
  };
  // Since T-1869 the earlier conversation's hands are the conversation's:
  // no box stands over it, and the conversation owns the pane.
  const read = () => page.evaluate(() => {
    const pane = document.querySelector(".pane-transcript .detail-scroll").getBoundingClientRect();
    const chat = document.querySelector("#chat").getBoundingClientRect();
    const earlier = new Set(fixture.tickets[0].person_hands.filter(h => h.earlier_conversation).map(h => h.id));
    const rows = [...document.querySelectorAll("#chat .chat-rows > [data-row-key]")];
    const hands = rows.filter(el => earlier.has(el.dataset.hand));
    const gaps = hands.slice(1).map((h, i) => Math.round(h.getBoundingClientRect().top - hands[i].getBoundingClientRect().bottom));
    return { drawn: hands.map(h => h.dataset.hand), head: rows.slice(0, hands.length).every(el => earlier.has(el.dataset.hand)),
      separate: gaps.every(g => g >= 8), box: document.querySelectorAll(".ticket-hands").length,
      chat: chat.height >= (pane.height - 1) * 0.85 };
  });
  const expected = { drawn: ["h-waiting", "h-waiting-2"], head: true, separate: true, box: 0, chat: true };
  const why = "an earlier conversation's closed hands stay off the page; its waiting hands head the conversation, apart, and the conversation owns the pane";
  try {
    await page.goto(origin + "/?swallow");
    await open();
    await page.mouse.move(0, 0);
    await page.screenshot({ path: path.join(output, size + "-hands-earlier.png"), animations: "disabled" });
    assert.deepEqual(await read(), expected, why);
    // Left and opened again, then the page loaded afresh: the same page.
    // Reached from the hand bar, each earlier hand stands whole between the
    // tabs and the bar (T-1869): the bar names the hand, the page shows it.
    for (const id of ["h-waiting-2", "h-waiting"]) {
      if (id === "h-waiting") await page.locator("#hand-older").click();
      else await page.locator("#hand-bar-main").click();
      await until(page, (id) => document.querySelector(`#chat [data-hand="${id}"]`)?.classList.contains("chat-hand-target"), id);
      await page.waitForTimeout(400);
      const fit = await page.evaluate((id) => {
        const row = document.querySelector(`#chat [data-hand="${id}"]`).getBoundingClientRect();
        const tabs = document.querySelector("#tab-chat").getBoundingClientRect();
        const bar = document.querySelector("#hand-bar").getBoundingClientRect();
        return { below: Math.round(row.top - tabs.bottom), above: Math.round(bar.top - row.bottom) };
      }, id);
      assert(fit.below >= 0 && fit.above >= 0, `${id} reached from the bar is whole below the tabs: ${JSON.stringify(fit)}`);
    }
    await page.screenshot({ path: path.join(output, size + "-hands-earlier-reached.png"), animations: "disabled" });
    await leaveTicket(page);
    await open();
    assert.deepEqual(await read(), expected, why + " (reopened)");
    await page.reload();
    await open();
    assert.deepEqual(await read(), expected, why + " (reloaded)");
  } finally { await page.close(); }
  // The same tab across a /clear: hands answered, peeked at and read in
  // this conversation never come back once they are an earlier one's.
  const tab = await context.newPage();
  tab.setDefaultTimeout(6000);
  try {
    await tab.goto(origin + "/?swallow&live");
    await tab.locator('button[data-mode="board"]:visible').first().click();
    const column = tab.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    const card = tab.locator('.ticket[data-id="ticket-0"]:visible').first();
    await card.click();
    const hand = id => tab.locator(`#chat [data-hand="${id}"]`);
    // Answered.
    await hand("h-build").getByRole("button", { name: "Answer", exact: true }).click();
    await hand("h-build").getByRole("radio", { name: "QA", exact: true }).check();
    await hand("h-build").getByRole("button", { name: "Send", exact: true }).click();
    await hand("h-build").getByText("Queued", { exact: true }).waitFor();
    // Peeked at.
    await hand("h-merge").getByRole("button", { name: "Answer", exact: true }).click();
    await hand("h-merge").getByRole("button", { name: "Close", exact: true }).click();
    // Read as it scrolled into view.
    // Its page is an earlier one: the conversation owns the pane (T-1869),
    // so read up to its start first.
    // A reader's scroll, down then up: the hand the press pinned at the top
    // lets go, and the top asks for the page before.
    for (let i = 0; i < 40 && !(await tab.locator("#chat").textContent()).includes("Start of the conversation"); i++) {
      await tab.locator("#chat").evaluate((n) => { n.scrollTop = 120; });
      await tab.waitForTimeout(50);
      await tab.locator("#chat").evaluate((n) => { n.scrollTop = 0; });
      await tab.waitForTimeout(100);
    }
    await hand("h-simbly").scrollIntoViewIfNeeded();
    await until(tab, () => fixture.detailReads?.includes("h-simbly"));
    assert.deepEqual(await tab.evaluate(() => [fixture.decisionWrites.map(w => w.hand), [...new Set(fixture.detailReads)].sort()]),
      [["h-build"], ["h-build", "h-merge", "h-simbly"]], "the hands were answered, peeked at and read on this tab");
    // Delivered and withdrawn, then the agent's conversation is cleared.
    await tab.evaluate(() => {
      const t = fixture.tickets[0], [merge, , build] = t.person_hands;
      Object.assign(build, { status: "delivered", closed_by: "answered", closed_ms: Date.now(), revision: build.revision + 1 });
      Object.assign(merge, { status: "withdrawn", closed_by: "agent", closed_ms: Date.now(), waits: false, action: "", revision: merge.revision + 1 });
      fixture.update();
      fixture.conversation = "conversation-b";
      fixture.transcript = [{ at: 0, ms: Date.now() - 1000, kind: "prompt", text: "Fresh start." },
        { at: 10, ms: Date.now(), kind: "reply", text: "Cleared and ready." }];
      for (const h of t.person_hands.slice(0, 4)) h.earlier_conversation = true;
      fixture.update();
    });
    await until(tab, () => document.querySelector("#chat")?.textContent.includes("Cleared and ready."));
    // Every hand still up heads the new conversation, none of the closed.
    const drawn = () => tab.evaluate(() => [...document.querySelectorAll("#chat [data-hand], .ticket-hands [data-hand]")].map(h => h.dataset.hand));
    assert.deepEqual(await drawn(), ["h-waiting", "h-waiting-2", "h-crown", "h-last"], "after the /clear, only the hands still up");
    await leaveTicket(tab);
    const back = tab.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await back.count()) await back.click();
    await card.click();
    await until(tab, () => document.querySelector("#chat")?.textContent.includes("Cleared and ready."));
    await tab.mouse.move(0, 0);
    await tab.screenshot({ path: path.join(output, size + "-hands-earlier-cleared.png"), animations: "disabled" });
    assert.deepEqual(await drawn(), ["h-waiting", "h-waiting-2", "h-crown", "h-last"], "reopened, none of this tab's hands come back");
  } finally { await tab.close(); }
}

// The crown ticket's own hands as the phone received them on 2026-12-13
// (T-1866, `crown-hands.test.json`): 88 closed and 4 open over two
// conversations, the earlier one /clear'ed. No closed hand of the earlier
// conversation is drawn anywhere, closed hands never stand back to back over
// the conversation, and the conversation keeps the pane.
async function crownHandsWalk(context, size) {
  const page = await context.newPage();
  page.setDefaultTimeout(6000);
  try {
    // While the conversation is still being read, no rows are held: the
    // closed hands wait for their page, and the waiting one shows (T-1866).
    await page.addInitScript(() => { window.fixture.transcriptHold = true; });
    await page.goto(origin + "/?crown-hands");
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    await until(page, () => fixture.heldTranscript.length > 0 && !!document.querySelector("#chat"));
    await page.waitForTimeout(150);
    const reading = await page.evaluate(() => {
      const hands = fixture.tickets[0].person_hands;
      const drawn = [...document.querySelectorAll("#chat [data-hand]")].map((el) => el.dataset.hand);
      return { closed: drawn.filter((id) => hands.find((h) => h.id === id)?.closed_by).length, open: drawn.length,
        rows: document.querySelectorAll("#chat .chat-row:not(.chat-hand)").length };
    });
    assert.equal(reading.closed, 0, "no closed hands stacked while the conversation is read");
    assert.equal(reading.rows, 0, "no rows held yet");
    assert(reading.open > 0, "the waiting hand shows while the conversation is read");
    await page.evaluate(() => { fixture.transcriptHold = false; fixture.releaseTranscript(); });
    await until(page, () => document.querySelector("#chat")?.textContent.includes("Close it fully"));
    await page.evaluate(async () => { await document.fonts.ready; await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))); });
    await page.mouse.move(0, 0);
    await page.screenshot({ path: path.join(output, size + "-crown-hands.png"), animations: "disabled" });
    // The tail page alone: the hands still up head it, but the acts of days
    // ago wait for their page, and none takes the person's prompt (T-1869).
    const tail = await page.evaluate(() => ({
      acts: [...document.querySelectorAll("#chat .chat-act")].map(el => el.textContent).filter(t => /T-1772|asked this ticket/.test(t)),
      crowned: document.querySelectorAll("#chat .chat-crowned").length,
      prompt: [...document.querySelectorAll("#chat .chat-prompt")].some(el => el.textContent.includes("Still seeing the bug.")),
      mark: document.querySelector("#needs-mark")?.textContent || "",
    }));
    assert.deepEqual(tail, { acts: [], crowned: 0, prompt: true, mark: "" },
      "the tail page: no acts of days ago at its head, the person's prompt their own, nothing needs you elsewhere");
    // Read up to the start of the conversation: the earlier pages land, and
    // with them each hand's call.
    for (let i = 0; i < 40 && !(await page.locator("#chat").textContent()).includes("Start of the conversation"); i++) {
      await page.locator("#chat").evaluate((n) => { n.scrollTop = 0; n.dispatchEvent(new Event("scroll")); });
      await page.waitForTimeout(100);
    }
    assert((await page.locator("#chat").textContent()).includes("Start of the conversation"), "the whole conversation read");
    await page.evaluate(async () => { await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))); });
    const read = await page.evaluate(() => {
      const hands = fixture.tickets[0].person_hands;
      const closed = new Set(hands.filter(h => h.closed_by).map(h => h.id));
      const earlier = new Set(hands.filter(h => h.earlier_conversation).map(h => h.id));
      const drawn = [...document.querySelectorAll("[data-hand]")].map(el => el.dataset.hand);
      // The longest run of closed hands with nothing else between.
      let run = 0, longest = 0;
      for (const el of document.querySelectorAll("#chat .chat-row, #chat .chat-fold, #chat .chat-act")) {
        run = closed.has(el.dataset.hand) ? run + 1 : 0;
        longest = Math.max(longest, run);
      }
      const pane = document.querySelector(".pane-transcript .detail-scroll").getBoundingClientRect();
      const chat = document.querySelector("#chat").getBoundingClientRect();
      const rows = [...document.querySelectorAll("#chat .chat-rows > [data-row-key]")];
      const first = rows.findIndex(el => el.textContent.includes("Run the queue."));
      const undo = new Set(hands.filter(h => h.can_undo_proposal).map(h => h.id));
      return {
        earlierClosed: drawn.filter(id => closed.has(id) && earlier.has(id)),
        // Answered and never closed, with no Undo: nothing left to the person.
        settled: drawn.filter(id => !undo.has(id) && ["delivered", "acknowledged"].includes(hands.find(h => h.id === id)?.status) && !closed.has(id)).length,
        box: document.querySelectorAll(".ticket-hands").length,
        // The earlier conversation's hands still up head the page, raise
        // order: two applied proposals and the open decision (T-1869).
        head: rows.slice(0, first).filter(el => el.dataset.hand).map(el => hands.find(h => h.id === el.dataset.hand)?.reason),
        // With the start held, the move and the merge of days ago stand
        // among them. The ask's words mark the prompt that holds them, as
        // on the ticket page (T-1309: no bound on how much later).
        acts: rows.slice(0, first).filter(el => el.classList.contains("chat-act")).length,
        // Undo stays reachable on every applied proposal, in the conversation.
        undo: [...undo].filter(id => document.querySelector(`#chat [data-hand="${id}"]`)?.textContent.includes("Undo settings")).length,
        piled: longest > 1,
        chat: chat.height >= (pane.height - 1) * 0.85,
      };
    });
    // The held page's head, where hands with no call among its rows stand.
    await page.evaluate(() => document.querySelector("#chat [data-hand]")?.scrollIntoView({ block: "start" }));
    await page.screenshot({ path: path.join(output, size + "-crown-hands-head.png"), animations: "disabled" });
    assert.deepEqual(read, { earlierClosed: [], settled: 0, box: 0,
      head: ["Crown ask 1: notice", "Crown ask 2: notice", "Crown ask 3: decision"], acts: 2, undo: 3, piled: false, chat: true },
      "the crown's real hands: no earlier conversation's closed hand, its hands still up heading the conversation with Undo, no two closed hands back to back, and the conversation owns the pane");
    // The open decision and the current conversation's applied proposal at its call.
    const decision = page.locator('#chat [data-hand="01M9DBHW884WZ0V8MN3VRYAJ5F"]');
    await decision.scrollIntoViewIfNeeded();
    await page.screenshot({ path: path.join(output, size + "-crown-hands-decision.png"), animations: "disabled" });
    const call = await page.evaluate(() => {
      const rows = [...document.querySelectorAll("#chat .chat-rows > [data-row-key]")];
      const row = rows.find(el => el.dataset.hand === "01M9N87M7BEKZG91RGR342V5T1");
      // A hand placed by its time is keyed `…|hand:<id>`; one at its call by its row's place.
      return !!row && !row.dataset.rowKey.endsWith("|hand:" + row.dataset.hand) && row.textContent.includes("Undo settings");
    });
    assert(call, "the current conversation's applied proposal stands at its call");
  } finally { await page.close(); }
}

// The crown ticket's hands with no agent seated (T-1869): no conversation
// holds them, so the page lists them on their own, as the board's ticket page
// draws a ticket's hands when no conversation on its rail does. Every hand
// still waiting stands there, Undo kept on each applied proposal, and none
// that waits on no one.
async function noAgentHandsWalk(context, size) {
  const page = await context.newPage();
  page.setDefaultTimeout(6000);
  try {
    await page.goto(origin + "/?crown-hands&no-agent");
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    await page.locator('.ticket-hands [data-hand="01M9DBHW884WZ0V8MN3VRYAJ5F"]').waitFor();
    await until(page, () => document.querySelectorAll(".ticket-hands [data-hand]").length === 4 &&
      [...document.querySelectorAll(".ticket-hands [data-hand]")].filter(el => el.textContent.includes("Undo settings")).length === 3);
    await page.evaluate(async () => { await document.fonts.ready; await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))); });
    await page.mouse.move(0, 0);
    await page.screenshot({ path: path.join(output, size + "-crown-hands-no-agent.png"), animations: "disabled" });
    const read = await page.evaluate(() => ({
      drawn: [...document.querySelectorAll(".ticket-hands [data-hand]")].map(el => fixture.tickets[0].person_hands.find(h => h.id === el.dataset.hand)?.reason),
      chat: !!document.querySelector("#chat")?.getClientRects().length,
    }));
    assert.deepEqual(read, { drawn: ["Crown ask 1: notice", "Crown ask 2: notice", "Crown ask 3: decision", "Crown ask 4: notice"], chat: false },
      "with no agent, the hands still waiting stand on their own, and nothing closed or answered");
    // The holder can lower a plain hand even after its asker has left.
    await page.evaluate(() => {
      const ticket = fixture.tickets[0];
      ticket.person_hands.push({ id: "left", ms: 1, reason: "Review the earlier build", session: "former",
        kind: "plain", status: "open", waits: true, action: "lower" });
      const old = ticket.person_hands.find(h => h.id === "01M9DBHW884WZ0V8MN3VRYAJ5F");
      Object.assign(old, { kind: "decision", earlier_conversation: true, action: "lower", revision: 3 });
      ticket.person_hands.push({ id: "receipt", ms: 2, kind: "question", status: "asker_unavailable",
        reason: "One answer of a batch", waits: true, revision: 2, action: "lower" });
      fixture.applyEdit = request => {
        const hand = ticket.person_hands.find(h => h.id === request.hand);
        Object.assign(hand, { closed_by: "person", status: "closed", action: "", waits: false });
        fixture.update();
      };
      fixture.update();
    });
    const left = page.locator('.ticket-hands [data-hand="left"]');
    await page.waitForTimeout(510);
    await left.getByRole("button", { name: "Lower", exact: true }).click();
    await left.waitFor({ state: "detached" });
    const old = "01M9DBHW884WZ0V8MN3VRYAJ5F";
    for (const id of [old, "receipt"]) {
      const row = page.locator(`.ticket-hands [data-hand="${id}"]`);
      await page.waitForTimeout(510);
      await row.getByRole("button", { name: "Lower", exact: true }).click();
      await row.waitFor({ state: "detached" });
    }
    assert.deepEqual(await page.evaluate(() => fixture.edits), [
      { op: "lower_hand_by_id", ticket: "ticket-0", hand: "left" },
      { op: "lower_hand_by_id", ticket: "ticket-0", hand: old, revision: 3 },
      { op: "lower_hand_by_id", ticket: "ticket-0", hand: "receipt", revision: 2 },
    ]);
  } finally { await page.close(); }
}

// Which build the page runs (T-1866): Settings' About names the release and
// core commit the relay's `/version` gave as the page opened. A newer one
// read on the page's return is offered there; the page never loads it by
// itself (the person's decision), and the row is the press that does (`resumedOn` presses it).
async function buildStampWalk(context, size) {
  const page = await context.newPage();
  page.setDefaultTimeout(6000);
  let loads = 0;
  page.on("load", () => loads++);
  const settings = async () => {
    await page.locator("#settings-mode:visible, #settings:visible").first().click();
    await page.locator("#build").scrollIntoViewIfNeeded();
  };
  const value = () => page.locator("#build .set-value").textContent().then((t) => t.trim());
  try {
    await page.goto(origin);
    await page.locator('button[data-mode="board"]:visible').first().waitFor();
    await settings();
    await until(page, () => document.querySelector("#build")?.textContent.includes("f1e2d3c4"));
    await page.mouse.move(0, 0);
    await page.screenshot({ path: path.join(output, size + "-build.png"), animations: "disabled" });
    assert.equal(await value(), "0.1.0-fixture · f1e2d3c4");
    await page.waitForTimeout(510);
    await page.locator("#settings-done").click();
    // A release while the page is away: brought back and put away again,
    // it stays on its build, and Settings offers the new one.
    const opened = loads;
    relayBuild = { sha: "a9b8c7d6e5f40000000000000000000000000000", version: "0.1.0-next", dirty: true };
    const asks = versionAsks;
    await putAway(page, true);
    await putAway(page, false);
    for (let t = 0; versionAsks === asks && t < 100; t++) await new Promise((r) => setTimeout(r, 50));
    await putAway(page, true);
    await putAway(page, false);
    await page.waitForTimeout(600);
    assert.equal(loads, opened, "the page never loads a newer build by itself");
    await settings();
    await until(page, () => document.querySelector("#build")?.textContent.includes("Load the new version"));
    await page.mouse.move(0, 0);
    await page.screenshot({ path: path.join(output, size + "-build-newer.png"), animations: "disabled" });
    assert.equal(await value(), "0.1.0-next · a9b8c7d6 · modified");
    assert(await page.locator("#build").evaluate((n) => n.tagName === "BUTTON"), "the row is the press that loads it");
    assert(await page.locator("#build .set-value").evaluate((n) => n.scrollWidth <= n.clientWidth), "the build's words are never cut");
    // The press itself is `resumedOn`'s (the release flow), in a profile of
    // its own, so this cell's browser loads no page twice.
  } finally {
    relayBuild = { sha: "f1e2d3c4b5a6978877665544332211aabbccddee", version: "0.1.0-fixture" };
    await page.close();
  }
}

async function revisedHandDraftWalk(context) {
  const page = await context.newPage();
  try {
    await page.goto(origin + "/?answer=question");
    await page.locator('button[data-mode="board"]:visible').first().click();
    const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await column.count()) await column.click();
    await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
    const row = page.locator('#chat [data-hand="reviewer"]');
    const button = name => row.getByRole("button", {name, exact:true});
    const field = row.getByRole("textbox", {name:"Your answer"});
    const question = "Check the green build first";
    const note = "Keep the release on hold";
    const missing = [];
    async function revise(kind, words) {
      await page.evaluate(kind => {
        const hand = fixture.tickets[0].person_hands[1];
        hand.kind = kind;
        hand.revision++;
        fixture.handDetails.reviewer.options = kind === "decision" ? ["Review", "Release"] : [];
        fixture.update();
      }, kind);
      const reopen = button("See the new ask");
      await reopen.waitFor();
      for (const stage of ["before reopening", "after reopening"]) {
        if (stage === "after reopening") {
          await reopen.click();
          await reopen.waitFor({state:"hidden"});
        }
        const draft = row.locator(".hand-receipt").filter({hasText:"Your draft"});
        for (const text of words) {
          if (!await draft.getByText(text,{exact:true}).isVisible()) missing.push({kind,stage,text});
        }
      }
    }
    await button("Answer").click();
    await field.fill(question);
    await revise("decision", [question]);
    assert.equal(await row.locator("input:checked").count(), 0);
    await row.getByRole("radio", {name:"Review",exact:true}).check();
    await row.getByRole("textbox", {name:"Optional note"}).fill(note);
    await revise("question", ["Review", note]);
    assert.equal(await field.inputValue(), "");
    assert(await button("Send answer").isDisabled());
    assert.equal(await page.evaluate(()=>fixture.handWrites?.length || 0), 0);
    assert.deepEqual(missing, [], "each revised ask retains the words from the previous editor");
  } finally { await page.close(); }
}

async function reviewedHandWalk(context, size) {
  for (const mode of ["forge", "step", "resend", "cancel", "edit", "inspect", "clarify-draft"]) {
    const page = await context.newPage();
    try {
      const scenario = mode === "clarify-draft" ? "step" : mode;
      await page.goto(origin + "/?review=" + scenario);
      await page.locator('button[data-mode="board"]:visible').first().click();
      const column = page.locator('button.column-tab[data-column="REVIEW"]:visible');
      if (await column.count()) await column.click();
      await page.locator('.ticket[data-id="ticket-0"]:visible').first().click();
      const row = page.locator('[data-hand="reviewer"]:visible').first();
      const button = name => row.getByRole("button", {name, exact:true});
      const shot = async name => {
        await row.locator(".hand-editor").scrollIntoViewIfNeeded();
        await page.screenshot({path:path.join(output,size+"-hand-"+name+".png"), animations:"disabled"});
      };
      const opener = {resend:"Resend…",cancel:"Cancel the undelivered answer",edit:"Edit answer",inspect:"See the target"}[mode] || "Answer";
      if (mode === "edit") {
        await page.locator('#chat [data-hand="reviewer"]').getByText("Answer held", {exact:true}).waitFor();
        await row.getByText("/review", {exact:true}).waitFor();
      }
      await button(opener).click();
      if (["forge","step","inspect","clarify-draft"].includes(mode)) {
        await row.locator("code").getByText("71bc".repeat(10), {exact:true}).waitFor();
        await row.getByRole("link", {name:"github.com/studio/site/pull/42"}).waitFor();
      }
      if (mode === "inspect") {
        assert.equal(await button("Send").count() + await button("Send again").count(), 0);
        await shot(mode);
        await button("Close").click();
        continue;
      }
      if (mode === "forge") await row.getByRole("radio").first().check();
      if (mode === "step" || mode === "clarify-draft") await button("I’ve done it").click();
      if (mode === "step" || mode === "forge" || mode === "clarify-draft") {
        await row.getByRole("textbox",{name:"Optional note"}).fill("Checked the release.");
      }
      if (mode === "clarify-draft") {
        await button("Clarify…").click();
        await row.getByRole("textbox",{name:"Ask codex"}).fill("Which branch?");
        await page.evaluate(()=> { fixture.tickets[0].person_hands[1].revision++; fixture.update(); });
        await row.getByText("Your draft",{exact:true}).waitFor();
        await row.getByText("Which branch?",{exact:true}).waitFor();
        assert.equal(await row.getByText("Checked the release.",{exact:true}).count(),0);
        continue;
      }
      if (mode === "edit") {
        await row.getByText("Edit these words before sending.").waitFor();
        const field = row.getByRole("textbox",{name:"Your answer"});
        assert.equal(await field.inputValue(),"/review");
        assert(await button("Send answer").isDisabled());
        await shot("earlier-crown-held");
        await field.fill("Review the keyboard flow.");
      }
      if (mode === "resend") {
        await row.getByText("These words may reach codex twice.").waitFor();
        await button("Back").click();
        await button("Resend…").click();
      }
      assert.equal(await row.getByRole("button",{name:"Copy words",exact:true}).count(),0);
      assert.equal(await page.evaluate(()=>fixture.handWrites?.length || 0),0);
      await shot(mode);
      if (size === "phone" && (mode === "forge" || mode === "step")) {
        await row.getByRole("textbox",{name:"Optional note"}).focus();
        await page.evaluate(() => { visualViewport.height=500; visualViewport.dispatchEvent(new Event("resize")); });
        await until(page,() => {
          const box = document.querySelector(".hand-editor .decision-confirm-controls")?.getBoundingClientRect();
          return box && box.top >= document.querySelector("#chat").getBoundingClientRect().top - 1 && box.bottom <= 501;
        });
        await page.screenshot({path:path.join(output,"phone-hand-"+mode+"-keyboard.png"),clip:{x:0,y:0,width:390,height:500},animations:"disabled"});
      }
      const submit = button(({resend:"Send again",edit:"Send answer",cancel:"Cancel the undelivered answer"})[mode] || "Send");
      if (mode === "cancel" || mode === "resend") await page.waitForTimeout(510); // The confirmation covers its opener.
      if (size === "phone" && mode === "forge") await submit.tap();
      else await submit.click();
      if (mode === "forge" || mode === "step") {
        await row.getByText("Checking the forge target…").waitFor();
        await shot(mode+"-checking");
        await page.evaluate(()=>fixture.settleForge());
      }
      // The cancelled hand is an earlier conversation's: closed, it leaves
      // the page, raised before its first row (T-1858, the board's T-1643 rule).
      if (mode === "cancel") await until(page, () => !document.querySelector('[data-hand="reviewer"]'));
      else await row.getByText("Queued", {exact:true}).waitFor();
      const [write] = await page.evaluate(()=>fixture.handWrites);
      assert.equal(write.op, "reply_hand");
      if (mode === "edit") assert.equal(write.input.text, "Review the keyboard flow.");
      assert.equal(write.input.kind, ({edit:"answer",step:"done",forge:"answer"})[mode] || mode);
      if (["edit","cancel","resend"].includes(mode)) assert.equal(write.previous,"a376f24d-0617-431d-8ce1-009ba6ee4f4d");
    } finally { await page.close(); }
  }
}

async function decisionFlow(browser, engine, size, viewport) {
  const context = await browser.newContext({ viewport, deviceScaleFactor:1, hasTouch:size==="phone",
    timezoneId:"UTC", locale:"en-GB", colorScheme:"dark", reducedMotion:"reduce", serviceWorkers:"block" });
  await context.addInitScript(fixture);
  const crownHands = JSON.parse(await fs.readFile(path.join(root, "crown-hands.test.json"), "utf8")).hands;
  await context.addInitScript(hands => { window.crownHandsFixture = hands; }, crownHands);
  await context.addInitScript(() => {
    const f=window.fixture, t=f.tickets[0], ms=Date.UTC(2026,11,2,22,21);
    f.features.push("hand_decision_v1","transcript","lower_hand_by_id","move","tag","rename","notes","pictures","keys","archive","crown");
    Object.assign(t,{key:"T-1695",title:"Route the review",column:"REVIEW",crown:true,notes:1,
      tags:[{name:"FEATURE",group:1,tint:6}],hand:{reason:"Which lane gets the review?",more:2}});
    Object.assign(t.agent,{provider:"codex",state:"idle"});
    t.hand_board = "board-a";
    t.person_hands=["Which lane gets the review?","Who should review the change?","Where should I record the result?"].map((reason,i)=>({
      id:["lane","reviewer","record"][i], session:t.agent.session, asker:"codex", kind:"decision", ms:ms+i*60000,
      revision:1, status:"open", waits:true, action:"answer_decision", reason,
    }));
    f.tickets=[t,...["Recheck the release notes","Review the setup sheet","Verify the phone layout","Record the review outcome"].map((title,i)=>({
      id:"background-"+i,key:"T-"+(1688+i),title,column:["TODO","TODO","IN PROGRESS","DONE"][i],
    }))];
    f.decisionOptions=["QA","Review"];
    f.transcript=[{at:0,ms:ms-90000,kind:"prompt",text:"Choose a review lane before we move the ticket."},
      {at:10,ms:ms-60000,kind:"reply",text:"The change is ready for a second reader."}];
    if (location.search === "?short-decisions") {
      f.transcript = [];
      t.hand.more = 3;
      const last = t.person_hands.at(-1);
      t.person_hands.splice(2, 0, { ...last, id: "pictures", reason: "Approve the pictures?" });
      Object.assign(last, { kind: "question", action: "", ms: last.ms + 60000 });
      t.agent.state = "working";
    }
    if (location.search.includes("large-note")) f.features.push("answer_notes_2048");
    const scenario = new URLSearchParams(location.search).get("answer");
    const kind = scenario === "step-reply" ? "step" : scenario;
    if (kind) {
      f.features.push("hand_answers_v2");
      const [primary,reason,why] = {
        question:["answer","What should I verify on the phone?","The next pass starts with your answer."],
        plain:["clarify","I need a second look at the keyboard.",""],
        notice:["acknowledge","The review build is ready.","The build is available for the phone check."],
        step:["done","Can you check the phone keyboard?","Open a hand and check its Send button above the keyboard."],
      }[kind];
      const [first, target, board] = t.person_hands;
      first.actions = ["answer","clarify"];
      Object.assign(target,{kind,reason,actions:scenario === "step-reply" ? ["done","answer","clarify"] : [...new Set([primary,"clarify"])],action:kind === "plain" ? "lower" : ""});
      if (new URLSearchParams(location.search).has("earlier-crown")) {
        const road = new URLSearchParams(location.search).get("earlier-crown") || "wake";
        Object.assign(target,{earlier_conversation:true, action:"", reason:"Build the narrower pointer plan?"});
        f.features.push("hand_recovery_v1");
        f.conversation = "conversation-b";
        f.loseCrownSeat = road === "no-seat";
        if (road === "wake") t.agent.state = "sleeping";
        f.wakeCrown = () => {
          t.agent.state = "idle";
          if (target.status === "queued") {
            f.transcript.push({at:f.transcript.at(-1).at+10, ms:Date.now(), kind:"prompt", text:target.option});
            target.status = "waiting";
          }
          f.update();
        };
      }
      if (kind === "plain") delete target.revision; // Native plain hands begin at the omitted zero revision.
      Object.assign(board,{action:"",actions:[]});
      f.handDetails = {reviewer:{why,context_url:kind === "question" ? "https://example.org/review/brief" : undefined}};
      if (kind === "question") f.transcript = Array.from({length:18},(_,i)=>({at:i*10,ms:ms-(18-i)*60000,
        kind:i%2 ? "reply":"prompt",text:"Review pass "+(i+1)+" checked the keyboard and the ticket panel."}));
      // A long conversation under the open hand (T-1888): enough to scroll
      // well off its end at every size.
      if (new URLSearchParams(location.search).has("pill")) f.transcript = Array.from({length:30},(_,i)=>({at:i*10,ms:ms-(30-i)*60000,
        kind:i%2 ? "reply":"prompt",text:"Pass "+(i+1)+". "+"The phone check reads the conversation through to its end. ".repeat(4)}));
      // Its decision answers with options, Send at the right (T-1888).
      if (new URLSearchParams(location.search).has("pill")) f.handDetails.lane = {options:f.decisionOptions,recommend:"QA",why:"QA adds a second reader."};
      // A page stranded behind a hidden pill (T-1888 review round 2): a
      // conversation that fits once the keyboard is down, its last hand's
      // control in the strip. The proposal variant ends on Dismiss, the
      // question variant on the open answer's Close.
      const stranded = new URLSearchParams(location.search).get("stranded");
      if (stranded) {
        f.transcript = [{...f.transcript[0], text:"Check it. ".repeat(14)}];
        if (stranded === "proposal") {
          f.features.push("proposal_decisions_v1");
          Object.assign(t.person_hands[2], {reason:"Set up a QA lane before DONE", setup:true, kind:"change", status:"delivered",
            waits:false, action:"", actions:[], revision:3, option:"Approved: Set up a QA lane before DONE. Applied all 6 changes.",
            can_undo_proposal:true, undo_busy:false, can_dismiss_proposal:true});
        }
        // The open question is the last hand: its Close ends the conversation.
        if (stranded === "question") { t.person_hands.splice(2, 1); t.hand.more = 1; }
      }
      // A recorded raise_hand with no board hand (T-1888 review round 2): a
      // hand row with a link and no `data-hand`.
      if (new URLSearchParams(location.search).has("linkhand")) {
        const at = f.transcript.at(-4);
        f.transcript.splice(-4, 1, {...at, kind:"tool", text:"mcp__mesimon__raise_hand"},
          {...at, kind:"reply", text:"See https://example.org/review/long-path"});
      }
      // Eight tail rows spanning both hands (`lane` and `reviewer`) with plain
      // messages and a fenced code block between and around them (T-1911), so
      // every control can stand alone in the 72 px band at phone and desktop.
      if (new URLSearchParams(location.search).has("fadeband")) {
        first.actions = ["answer"];
        t.person_hands.splice(2, 1);
        t.hand.more = 1;
        const code = "```js\n" + Array.from({ length: 12 }, (_, k) => `const line${k} = "code in the band still fades";`).join("\n") + "\n```";
        f.transcript = [
          { at: 10, ms: ms - 180000, kind: "reply", text: "Earlier conversation above the hand. ".repeat(24).trim() },
          { at: 20, ms: ms - 120000, kind: "prompt", text: "Keep checking the conversation above the hand. ".repeat(16).trim() },
          { at: 30, ms: ms - 60000, kind: "reply", text: "More words above the hand so it scrolls anywhere. ".repeat(24).trim() },
          { at: 40, ms: ms + 10000, kind: "reply", text: "The plain message under the hand still fades. ".repeat(24).trim() },
          { at: 50, ms: ms + 20000, kind: "reply", text: code },
          { at: 60, ms: ms + 70000, kind: "reply", text: "Trailing conversation below the second hand. ".repeat(28).trim() },
          { at: 70, ms: ms + 80000, kind: "reply", text: "More trailing conversation below the second hand. ".repeat(28).trim() },
          { at: 80, ms: ms + 90000, kind: "reply", text: "Final trailing conversation below the second hand. ".repeat(28).trim() },
        ];
      }
      // The owner's hand (T-1785): words that hold a path no line can break.
      if (new URLSearchParams(location.search).has("long-path")) {
        target.reason = "Local stack now runs without the v1 key: your step, move backend-monolith.json out of the workspace";
        f.handDetails.reviewer.why = "Switch-over done: six local containers recreated on a generated fake credential, all healthy. " +
          "Your step, when convenient: move /Users/person/code/studio/infrastructure/environments/staging/gcp_credentials/backend-monolith-service-account.json " +
          "out of the workspace. Reply 'moved' and I close the ticket's last box.";
        t.hand.reason = target.reason + " " + "/Users/person/code/studio/gcp_credentials/backend-monolith.json";
      }
    }
    // The owner's crown chat (T-1858): closed hands in a row, each with its
    // receipt, then the crown's act and ordinary rows, two hands still up.
    if (new URLSearchParams(location.search).has("swallow")) {
      const at0 = ms - 4 * 3600000, m = n => at0 + n * 60000;
      const closed = [
        ["h-merge", "T-1837: merge now with three rare faults left?", "decision", "withdrawn", "agent"],
        ["h-press", "Press U to load the hand preview and trust dialog fixes", "notice", "acknowledged", "person"],
        ["h-build", "T-1854: build the fix for the 10-minute \"background\" wait now?", "decision", "delivered", "answered"],
        ["h-simbly", "Press U on the simbly board only: it loaded before the fix was built", "notice", "acknowledged", "person"],
      ];
      const open = [["h-crown", "CROWN.md: the review and doc-rule cuts"], ["h-last", "CROWN.md: the review and doc-rule cuts, second part"]];
      f.transcript = [];
      let at = 0;
      const say = (kind, text, when) => f.transcript.push({ at: at += 10, ms: m(when), kind, text });
      say("prompt", "Run the queue.", 0);
      say("reply", "Starting the review batch.", 1);
      // The closed hands were raised in the crown's earlier conversation:
      // their calls are in no row of this one.
      open.forEach(([, reason], i) => {
        const when = 10 + (closed.length + i) * 20;
        say("reply", `Pass ${i + 1}: the batch is green so far.`, when - 2);
        f.transcript.push({ at: at += 10, ms: m(when), kind: "tool", text: "mcp__mesimon__raise_hand" });
        f.transcript.push({ at, ms: m(when), kind: "reply", text: reason });
      });
      say("reply", "T-1857 is finished and its agent is parked; its AGENTS.md change is on main.", 200);
      say("reply", "T-1856 is still running its extra test runs.", 201);
      f.acts = [{ ms: m(199), text: "crown parked T-1857 “Apply the review and doc-rule cuts”", cause: "agent" }];
      t.person_hands = [
        ...closed.map(([id, reason, kind, status, by], i) => ({ id, reason, kind, status, closed_by: by, closed_ms: m(10 + i * 20 + 5),
          session: t.agent.session, asker: "claude", ms: m(10 + i * 20), revision: 2, waits: false, action: "", earlier_conversation: true,
          ...(status === "delivered" && { option: "Build it now (recommended)" }) })),
        ...open.map(([id, reason], i) => ({ id, reason, kind: "notice", status: "open", waits: true, action: "",
          session: t.agent.session, asker: "claude", ms: m(10 + (closed.length + i) * 20), revision: 1 })),
        // Still up from the earlier conversation, raised before this one
        // began: answered on the board.
        ...["h-waiting", "h-waiting-2"].map((id, i) => ({ id, reason: `Earlier ask ${i + 1}: keep the old branch?`, kind: "decision",
          status: "open", waits: true, action: "", earlier_conversation: true, session: t.agent.session, asker: "claude",
          ms: m(-3 + i), revision: 1 })),
      ];
      Object.assign(t.agent, { provider: "claude" });
      t.hand = { reason: open.at(-1)[1], more: 1 };
      // The same hands while this conversation is the current one: two
      // still up to be answered and peeked at, one closed whose receipt is
      // read when it scrolls into view.
      if (new URLSearchParams(location.search).has("live")) {
        for (const h of t.person_hands.slice(0, closed.length)) h.earlier_conversation = false;
        const [merge, , build, simbly] = t.person_hands;
        for (const h of [merge, build]) Object.assign(h, { kind: "decision", status: "open", waits: true,
          action: "answer_decision", closed_by: undefined, closed_ms: undefined, option: undefined });
        Object.assign(simbly, { receipt_omitted: true });
      }
    }
    // The crown ticket's real hands (T-1866): see `crownHandsWalk`.
    if (new URLSearchParams(location.search).has("crown-hands")) {
      const real = window.crownHandsFixture;
      Object.assign(t, { key: "T-1788", title: "crown - claude", hand_board: "board-a" });
      Object.assign(t.agent, { provider: "claude", state: "idle" });
      t.person_hands = real.map(({ conversation, ...h }) => ({ ...h, session: t.agent.session, asker: "claude",
        action: "", waits: !!h.waits, earlier_conversation: conversation === "earlier" }));
      // Its three open answered hands are applied setup proposals still open
      // for Undo and Dismiss (the board's `proposals/` holds each one's
      // applied outcome; the summary copy kept no `setup`), two of them the
      // earlier conversation's (T-1869).
      f.features.push("proposal_decisions_v1");
      for (const h of t.person_hands) if (!h.closed_by && h.status === "delivered")
        Object.assign(h, { setup: true, kind: "change", can_undo_proposal: true, undo_busy: false, can_dismiss_proposal: true });
      if (new URLSearchParams(location.search).has("no-agent")) t.agent = null;
      const waiting = t.person_hands.find(h => h.waits);
      t.hand = { reason: waiting.reason, more: 0 };
      // The conversation after the /clear: each of its hands raised by a
      // call among its rows, then the crown's latest words. Four rows a
      // hand and four at the end, so the fixture's eight-row pages never
      // part a call from its words, as the host's pages never part a record.
      const current = real.filter(h => h.conversation === "current");
      f.transcript = [];
      let at = 0;
      const push = (ms, kind, text) => f.transcript.push({ at: at += 10, ms, kind, text });
      push(current[0].ms - 120000, "prompt", "Run the queue.");
      for (const h of current) {
        push(h.ms - 90000, "reply", "Checked the next ticket.");
        push(h.ms - 60000, "reply", "The batch is green so far.");
        f.transcript.push({ at: at += 10, ms: h.ms, kind: "tool", text: "mcp__mesimon__raise_hand" });
        f.transcript.push({ at, ms: h.ms, kind: "reply", text: h.reason });
      }
      const end = current.at(-1).ms;
      push(end + 30000, "prompt", "Still seeing the bug.");
      push(end + 40000, "reply", "The relay serves the new build.");
      push(end + 50000, "reply", "Your page may be the one it opened before.");
      push(end + 60000, "reply", "Two ways to clear it:\n\n1. Reload the page once.\n2. Close it fully and open it again.");
      // The crown's acts on the ticket over the days, as the host sends them
      // whole with every page (T-1869): an ask days ago whose words are the
      // tail page's prompt's, moves and a merge, then one in this conversation.
      const day = 24 * 3600000, from = current[0].ms;
      f.acts = [
        { ms: from - 4 * day, text: "crown asked this ticket", prompt: true, words: "aebf7f737cf2246f" },
        { ms: from - 3 * day, text: "crown moved T-1772 to REVIEW" },
        { ms: from - 2 * day, text: "crown merged T-1772" },
        { ms: from + 30000, text: "crown moved T-1857 to REVIEW" },
      ];
    }
    const recovery = new URLSearchParams(location.search).get("review");
    if (recovery) {
      f.features.push("hand_answers_v2", "hand_recovery_v1");
      t.person_hands[0].actions = ["answer","clarify"];
      const hand = t.person_hands[1];
      const forge = recovery === "forge" || recovery === "step" || recovery === "inspect";
      const head = "71bc".repeat(10);
      const grant = "Approve the merge at " + head;
      const previous = "a376f24d-0617-431d-8ce1-009ba6ee4f4d";
      const action = recovery === "forge" ? "answer" : recovery === "step" ? "done" : recovery;
      Object.assign(hand, { kind: forge ? (recovery === "step" ? "step" : "decision") : "question",
        reason: forge ? "May I merge PR #42?" : "What should I verify on the phone?",
        action: "", actions: [], waits: !["resend","inspect"].includes(recovery), review: { action, ...(!forge && {previous}) },
        status: ({resend:"delivery_unknown",edit:"unsafe_input",cancel:"asker_unavailable",inspect:"stale"})[recovery] || "open",
        option: recovery === "edit" ? "/review" : !forge ? "Start with the keyboard flow." : undefined });
      f.reviewDetails = forge ? { why: "Checks passed. The merge needs your decision.",
        context_url:"https://github.com/studio/site/pull/42", target:{project:"studio/site", head_oid:head, action:"merge"},
        options: recovery === "step" ? [] : [grant, "Do not merge"], recommend:"Do not merge" } :
        { original: {id:hand.id,revision:hand.revision,kind:"answer",text:hand.option} };
      f.holdForge = ["forge","step"].includes(recovery);
      // Raised in the conversation before a /clear: before every row of
      // this one, so the page's head while it waits (T-1869).
      if (["cancel","resend","edit"].includes(recovery)) Object.assign(hand, { earlier_conversation: true, ms: ms - 120000 });
    }
    const snapshot=f.snapshot.bind(f);
    f.snapshot=()=>({...snapshot(),theme:"blue",columns:["TODO","IN PROGRESS","REVIEW","DONE"]});
    // The phone, and the person's own phone (393×851, T-1888's noteCloseWalk).
    if (innerWidth===390 || innerWidth===393) {
      const visual=Object.assign(new EventTarget(),{width:innerWidth,height:innerHeight,pageTop:0,offsetTop:0});
      Object.defineProperty(window,"visualViewport",{value:visual,configurable:true});
    }
  });
  await context.route("**/pkg/mesimon_web.js",route=>route.fulfill({contentType:"text/javascript",body:fakeCrypto}));
  const page=await context.newPage();
  page.setDefaultTimeout(5000);
  const errors=[];
  page.on("pageerror",e=>errors.push(e.message));
  const shot=async(name,clip)=>{
    await page.mouse.move(0,0);
    await page.evaluate(()=>document.fonts.ready);
    await page.screenshot({path:path.join(output,size+"-"+name+".png"),animations:"disabled",...(clip&&{clip})});
  };
  try {
    await page.goto(origin);
    await page.getByLabel("Pairing code",{exact:true}).fill("fixture-pair-code");
    await page.getByRole("button",{name:"Connect",exact:true}).click();
    const card=page.locator('.ticket[data-id="ticket-0"]:visible').first();
    await page.locator('.ticket[data-id="ticket-0"]').first().waitFor();
    await crownHandsWalk(context, size);
    await noAgentHandsWalk(context, size);
    await buildStampWalk(context, size);
    await earlierHandsWalk(context, size);
    await shortDecisionChat(context, size);
    await longNoteWalk(context, engine, size);
    await fullNoteWalk(context);
    await pillOverWalk(context, size);
    await pinnedBurstWalk(context, size);
    await fadeFitsWalk(context, size);
    await strandedPageWalk(context, size);
    await handLinkWalk(context, size);
    await noteCloseWalk(context, size);
    await editorStillWalk(context, engine, size);
    await splitPressWalk(context, engine, size);
    await changedRequestWalk(context, engine, size);
    await alignedSendWalk(context, engine, size);
    await samePressWalk(context, engine, size);
    await handFadeWalk(context, engine, size);
    await ordinaryHandWalk(context, size);
    await earlierCrownWalk(context, size);
    await longPathHandWalk(context, size);
    await longOptionReceiptWalk(context, size);
    await revisedHandDraftWalk(context);
    await reviewedHandWalk(context, size);
    await page.locator('button[data-mode="board"]:visible').first().click();
    const col=page.locator('button.column-tab[data-column="REVIEW"]:visible');
    if (await col.count()) await col.click();
    await card.click();
    const lane=page.locator('#chat [data-hand="lane"]');
    const bar=page.locator("#hand-bar-main");
    await page.locator("#prompt-mode").selectOption("queue");
    await page.locator("#hand-older").click();
    await page.locator("#hand-older").click();
    const answer=lane.getByRole("button",{name:"Answer",exact:true});
    const options=lane.getByRole("radiogroup");
    const close=lane.getByRole("button",{name:"Close",exact:true});
    const note=lane.getByRole("textbox",{name:"Optional note"});
    const send=lane.getByRole("button",{name:"Send",exact:true});
    const snapHand=async(name)=>{
      await lane.evaluate(el=>{const chat=el.closest("#chat");chat.scrollTop+=el.getBoundingClientRect().top-chat.getBoundingClientRect().top-12;});
      await page.waitForTimeout(100);
      const jump=page.locator("#latest");
      if (await jump.isVisible()) {
        // Drawn over the conversation's foot, taking no room (T-1888).
        const r=await jump.boundingBox(), chat=await page.locator("#chat").boundingBox(), body=await page.locator(".output-body").boundingBox();
        assert(r.y>=chat.y && r.y+r.height<=chat.y+chat.height,"Jump is drawn over the conversation");
        assert(Math.abs(chat.y+chat.height-(body.y+body.height))<=1,"Jump takes no room beside an open hand");
      }
      await shot(name);
    };
    await answer.click();
    await options.waitFor();
    assert.equal(await lane.getByRole("radio").count(),2);
    assert.equal(await lane.locator("input:checked").count(),0);
    await snapHand("2-options");
    await lane.getByRole("radio",{name:"QA",exact:true}).check();
    assert.equal(await lane.locator(".decision-confirm strong").textContent(),"QA");
    await snapHand("selected-confirm-a");
    await note.fill("Only for QA");
    await lane.getByRole("radio",{name:"Review",exact:true}).check();
    assert.equal(await note.inputValue(),"");
    assert.equal(await page.evaluate(()=>fixture.decisionWrites?.length||0),0);
    await lane.getByRole("radio",{name:"Review",exact:true}).press("Escape");
    await answer.waitFor();
    assert.equal(await options.count(),0,"Escape folds only the hand");
    const changeOptions=async(words)=>{
      await page.evaluate(words=>{fixture.decisionOptions=words;fixture.tickets[0].person_hands[0].revision++;fixture.update();},words);
      await answer.click();await options.waitFor();
      await lane.getByRole("radio",{name:words.at(-1),exact:true}).waitFor();
    };
    await changeOptions(["QA","Review","Design","Docs","Web","Mobile","Release","Support","Core"]);
    assert((await options.boundingBox()).height<=240);
    await snapHand("9-options");
    await lane.getByRole("radio",{name:"QA",exact:true}).check();
    await snapHand("9-selected-confirm");
    await close.click();
    const long=["Yes: build it as pictured, a tap sends at once","Yes, but on the phone a tap asks to confirm before sending","Changes needed","Park it until the release is out"];
    await changeOptions(long);
    const rows=await lane.locator(".decision-radio").evaluateAll(nodes=>nodes.map(n=>{
      const mark=n.querySelector(".option-mark").getBoundingClientRect(), label=n.querySelector(".option-label").getBoundingClientRect();
      return {x:mark.x,h:n.clientHeight,lines:label.height,offset:mark.y+mark.height/2-label.y};
    }));
    assert(rows.every(r=>r.h>=44 && r.x===rows[0].x && Math.abs(r.offset-10)<=1));
    if (size==="phone") assert(rows[1].lines>=40);
    await snapHand("long-options");
    await page.waitForTimeout(510); // The second long option covers Answer.
    await lane.getByRole("radio",{name:long[1],exact:true}).check();
    assert.equal(await lane.locator(".decision-confirm strong").textContent(),long[1]);
    await snapHand("long-selected-confirm");
    await close.click();
    await changeOptions(["QA","Review"]);
    await lane.getByRole("radio",{name:"QA",exact:true}).check();
    await note.fill("Run the smoke test first.");
    if (size==="phone") {
      await page.evaluate(()=>{visualViewport.height=500;visualViewport.dispatchEvent(new Event("resize"));});
      await until(page,()=>document.documentElement.dataset.keyboard==="up");
      await page.waitForTimeout(150);
      for (const control of [send,note]) {
        const r=await control.boundingBox();
        assert(r.y>=0 && r.y+r.height<=500,"confirmation stays above the keyboard");
      }
      await shot("note-keyboard-up",{x:0,y:0,width:390,height:500});
      await page.evaluate(()=>{visualViewport.height=844;visualViewport.dispatchEvent(new Event("resize"));});
    }
    await send.click();
    await until(page,()=>document.querySelector("#hand-bar-main")?.textContent.includes("1/2"));
    assert.match(await lane.innerText(),/Queued[\s\S]*QA[\s\S]*Run the smoke test first/);
    assert.equal(await lane.getByRole("radio").count(),0);
    await until(page,()=>document.querySelector('.chat-hand-target')?.dataset.hand==="reviewer");
    const [write]=await page.evaluate(()=>fixture.decisionWrites);
    assert.equal(write.hand,"lane");assert.equal(write.option,"QA");assert.equal(write.note,"Run the smoke test first.");
    await lane.scrollIntoViewIfNeeded();
    await shot("queued");
    if (await page.locator("#back").isVisible()) {
      await page.waitForTimeout(510);
      await page.locator("#back").click();
    } else if (await page.locator("#close-detail").isVisible()) {
      await page.locator("#close-detail").click();
      await page.waitForTimeout(510);
    }
    else await page.locator('.ticket[data-id="background-2"]:visible').first().click();
    await card.click();
    assert.match(await lane.innerText(),/Queued/);
    for (const [status, label, waits] of [
      ["sending", "Sending…", false], ["waiting", "Waiting for codex", false],
      ["delivery_unknown", "Delivery unknown", false], ["asker_unavailable", "Asker unavailable", true],
      ["stale", "Target changed", false], ["unsafe_input", "Answer held", true],
      ["delivered", "Answered", false],
    ]) {
      await page.evaluate(({ status, waits }) => {
        const hand = fixture.tickets[0].person_hands[0];
        Object.assign(hand, { status, waits, action: "", revision: hand.revision + 1 });
        if (status === "delivered") hand.closed_by = "answered";
        fixture.update();
      }, { status, waits });
      await lane.getByText(label, { exact: true }).waitFor();
      assert.equal(await lane.getByRole("button").count(), 0);
      if (["delivery_unknown", "asker_unavailable", "stale", "unsafe_input"].includes(status))
        await lane.getByText("Check on the board", { exact: true }).waitFor();
    }
    await page.evaluate(()=>{
      const h=fixture.tickets[0].person_hands[0];Object.assign(h,{status:"open",waits:true,action:"",revision:h.revision+1,session:"former",closed_by:undefined,option:undefined,note:undefined});
      fixture.tickets[0].person_hands = [h];
      fixture.tickets[0].hand = { reason: h.reason, more: 0 };
      fixture.tickets[0].agent = null;
      fixture.update();
    });
    const previous=page.locator('.detail-scroll [data-hand="lane"]:visible');
    await previous.getByText("Answer on the board",{exact:true}).waitFor();
    assert.equal(await previous.getByRole("button").count(),0);
    await until(page, () => document.querySelector("#tab-chat")?.getAttribute("aria-selected") === "true");
    await previous.getByText("Answer on the board", { exact: true }).scrollIntoViewIfNeeded();
    assert(await previous.isVisible());
    await shot("answer-on-the-board");
    // Reconnect this page to a host without the decision feature. Even an
    // addressable legacy row cannot distinguish a typed ask from a plain hand.
    await page.evaluate(() => {
      const t = fixture.tickets[0];
      delete t.person_hands;
      delete t.hand_board;
      t.agent = { session:"older-agent", provider:"claude", state:"idle", hands:[
        {id:"old", reason:"Which lane gets the review?", ms:1},
      ] };
      fixture.features = fixture.features.filter(f => f !== "hand_decision_v1");
      fixture.requests.length = 0;
      fixture.channel().close();
    });
    const old = page.locator('#chat [data-hand="old"]');
    await old.getByText("Answer on the board",{exact:true}).waitFor();
    assert.equal(await old.getByRole("button").count(),0);
    const reads=await page.evaluate(()=>fixture.requests.filter(r=>r.op==="snapshot"));
    assert(reads.some(r=>!r.hand_decision_v1),"older host receives the legacy snapshot request");
    assert(!await page.evaluate(()=>fixture.requests.some(r=>["hand_detail","answer_decision"].includes(r.op))));
    assert.deepEqual(errors,[]);
  } catch (e) {
    await shot("decision-failure");
    console.error(errors);
    throw e;
  } finally { await context.close(); }
}

const flows = {
  decision: decisionFlow,
  "empty-boot": emptyBootFlow, navigation: navigationFlow, ticket: ticketFlow, start: startFlow, tier: tierFlow,
  edit: editFlow, details: detailsFlow, workspace: workspaceFlow, archive: archiveFlow, crown: crownFlow,
  batch: batchFlow, notes: notesFlow, chat: chatFlow, "sent-bubbles": sentBubblesFlow, "send-once": sendOnceFlow, terminal: terminalFlow,
  shelf: shelfFlow, cluster: clusterFlow, "mail-prompt": mailPromptFlow, hands: handsFlow, proposal: proposalFlow, scroll: scrollFlow, arrive: arriveFlow, "one-call": oneCallFlow,
};
const pairFlows = { "pair-pending": pendingPairFlow, "pair-link": pairLinkFlow, keyboard: keyboardFlow, refused: refusedFlow, forget: forgetFlow };
const phoneFlows = {
  ...pairFlows, "pair-form": pairFormFlow, back: backFlow, kept: keptFlow, release: releaseFlow,
  "big-board": bigBoardFlow, "hand-keys": handKeysFlow, "layout-batch1": layoutBatch1Flow,
};
const bySize = {
  desktop: { ...flows, ...pairFlows, kept: keptFlow },
  tablet: { ...flows, tabs: tabsFlow },
  phone: { ...flows, tabs: tabsFlow, ...phoneFlows },
};

if (process.argv[2] === "--cell") {
  const [, , , screenshots, engine, size, themes, ...names] = process.argv;
  output = path.join(screenshots, engine, size);
  await fs.mkdir(output, { recursive: true });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  origin = `http://127.0.0.1:${server.address().port}`;
  try {
    const browser = await engines[engine].launch();
    try {
      for (const name of names) {
        try {
          await bySize[size][name](browser, engine, size, viewports[size], themes === "all");
        } catch (cause) {
          throw new Error(`${engine} ${size} ${name} failed`, { cause });
        }
      }
    } finally {
      await browser.close();
    }
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
} else {
  await runMatrix(root, Object.keys(engines), bySize);
}
