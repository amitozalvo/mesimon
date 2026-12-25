// A TCP shaper in front of the sandbox relay: every byte a browser sends to
// the page's address or gets back (files, the service worker's fetches, the
// /control and mailbox sockets) waits as it would on a phone's network. No
// sudo and no browser interception, so Chromium and WebKit see the same.
//
//   node shaper.mjs [--listen 8454] [--upstream 127.0.0.1:18454]
//                   [--control 18455] [--profile unshaped]
//
// Each direction is one link shared by every socket: a piece waits for the
// link to be free, takes its bytes' time at the profile's rate, then half
// the round trip. A new connection pays one round trip before its first
// byte goes up, as a TCP handshake does. Within a socket each direction is one
// queue: pieces, then the end, leave in the order they came, as TCP keeps them.
// The control port (HTTP, loopback):
//
//   GET  /state                      profile, sockets, bytes, events
//   POST /profile?name=3g            switch profile (PROFILES below)
//   POST /cut?secs=10                reset every socket, refuse new ones
//   POST /cut?secs=10&on=send&mode=forward|drop
//        arm a cut for the next browser frame on a WebSocket: `forward`
//        lets that frame reach the relay first (the ack is lost), `drop`
//        loses the frame too
//   POST /stall?secs=30              hold every byte, both ways, then flush
//
// A host's socket is never shaped, cut or stalled: a mesimon daemon on this
// machine reaches Remote Control at the same address and path as the phone
// (`ws://localhost:<port>/control`, crates/mesimon-team/src/relay.rs), and
// a WebSocket upgrade with no Origin header is a program's, not a page's.
import net from "node:net";
import http from "node:http";

export const PROFILES = {
  unshaped: { rtt: 0, down: Infinity, up: Infinity },
  "4g": { rtt: 80, down: 12e6, up: 3e6 },
  "3g": { rtt: 450, down: 0.75e6, up: 0.2e6 },
};
const PIECE = 8192;

// A length a timer can hold, or an error (the control port's 400): NaN and
// anything past 2^31 ms fire at once, ending the cut they were to extend.
function seconds(given, otherwise) {
  const secs = Number(given || otherwise);
  if (!(secs >= 0 && secs <= 3600)) throw new Error(`secs must be 0 to 3600, not ${given}`);
  return secs;
}

export class Shaper {
  constructor({ upstream, profile = "unshaped", log = () => {} }) {
    this.upstream = upstream;
    this.log = log;
    this.events = [];
    this.set(profile);
    this.links = { up: { busy: 0, bytes: 0 }, down: { busy: 0, bytes: 0 } };
    this.conns = new Set();
    this.stallUntil = 0;
    this.armed = null;
    this.refusing = false;
    this.servers = [];
    this.seq = 0;
  }

  set(name) {
    const p = PROFILES[name];
    if (!p) throw new Error(`no profile ${name}`);
    this.profile = name;
    this.p = p;
    this.event("profile", { name });
  }

  event(kind, detail = {}) {
    const e = { t: Date.now(), kind, ...detail };
    this.events.push(e);
    if (this.events.length > 5000) this.events.shift();
    this.log(e);
  }

  // When a piece of `bytes` handed over now reaches the far side.
  schedule(dir, bytes, conn) {
    const link = this.links[dir];
    const now = Date.now();
    const rate = dir === "up" ? this.p.up : this.p.down;
    const start = Math.max(now, link.busy);
    link.busy = start + (rate === Infinity ? 0 : (bytes * 8 * 1000) / rate);
    link.bytes += bytes;
    let at = link.busy + this.p.rtt / 2;
    if (dir === "up") at = Math.max(at, conn.openAt);
    return at;
  }

  pipe(conn, dir, chunk) {
    const to = dir === "up" ? conn.server : conn.client;
    if (to.destroyed) return;
    for (let i = 0; i < chunk.length; i += PIECE) {
      const piece = chunk.subarray(i, i + PIECE);
      const at = conn.host ? 0 : this.schedule(dir, piece.length, conn);
      this.enqueue(conn, dir, at, () => to.destroyed || to.write(piece));
    }
  }

  // Behind everything already queued that way, and no sooner than `at`.
  enqueue(conn, dir, at, act) {
    const lane = conn.lanes[dir];
    lane.queue.push({ at, act });
    if (!lane.timer) this.drain(conn, dir);
  }

  // Lets go what is due, from the head only, and sets the lane's one timer for
  // the first that is not: a later piece waits even when its own time came.
  drain(conn, dir) {
    const lane = conn.lanes[dir];
    lane.timer = null;
    while (lane.queue.length) {
      const due = conn.host ? 0 : Math.max(lane.queue[0].at, this.stallUntil);
      const wait = due - Date.now();
      if (wait > 0) {
        // Whole milliseconds, rounded up: a timer drops the fraction.
        lane.timer = setTimeout(() => this.drain(conn, dir), Math.ceil(wait));
        return;
      }
      lane.queue.shift().act();
    }
  }

  // What was queued that way is lost, and its timer with it.
  drop(conn, dir) {
    const lane = conn.lanes[dir];
    clearTimeout(lane.timer);
    lane.timer = null;
    lane.queue = [];
  }

  accept(client) {
    if (this.refusing) return void client.resetAndDestroy();
    const conn = {
      id: ++this.seq,
      client,
      // Half open, as the client's side is: one side's end leaves the other
      // to finish, where Node would end both and lose what is still queued.
      server: net.connect({ port: this.upstream.port, host: this.upstream.host, allowHalfOpen: true }),
      // SYN, SYN-ACK, then the first bytes ride the ACK: 1.5 round trips.
      openAt: Date.now() + this.p.rtt * 1.5,
      lanes: { up: { queue: [], timer: null }, down: { queue: [], timer: null } },
      head: "",
      ws: false,
      host: false,
      path: "",
    };
    this.conns.add(conn);
    client.on("data", (chunk) => {
      if (!conn.head) {
        conn.head = chunk.subarray(0, 2048).toString("latin1");
        const line = /^([A-Z]+) (\S+) HTTP/.exec(conn.head);
        conn.path = line ? line[2] : "?";
        conn.ws = /\r\nupgrade:\s*websocket/i.test(conn.head);
        conn.host = conn.ws && !/\r\norigin:/i.test(conn.head);
        if (conn.ws) this.event("ws-open", { id: conn.id, path: conn.path, host: conn.host });
      } else if (conn.ws && !conn.host && this.armed) {
        const armed = this.armed;
        this.armed = null;
        this.event("cut-on-send", { id: conn.id, path: conn.path, mode: armed.mode, bytes: chunk.length });
        if (armed.mode === "forward") {
          // Now, but still behind what this socket sent before it.
          for (const { act } of conn.lanes.up.queue) act();
          conn.server.write(chunk);
        }
        this.cut(armed.secs);
        return;
      }
      this.pipe(conn, "up", chunk);
    });
    conn.server.on("data", (chunk) => this.pipe(conn, "down", chunk));
    // An end or a close follows the bytes already on their way, not ahead of
    // them. A closed side takes no more, so what was queued for it is dropped.
    client.on("end", () => this.enqueue(conn, "up", 0, () => conn.server.end()));
    conn.server.on("end", () => this.enqueue(conn, "down", 0, () => client.end()));
    const closed = (toward, away, other) => () => {
      if (!this.conns.has(conn)) return; // cut
      this.drop(conn, toward);
      if (!other.destroyed) return this.enqueue(conn, away, 0, () => other.destroySoon());
      this.conns.delete(conn);
      if (conn.ws) this.event("ws-close", { id: conn.id, path: conn.path });
    };
    client.on("close", closed("down", "up", conn.server));
    conn.server.on("close", closed("up", "down", client));
    // A reset is followed by its close.
    client.on("error", () => {});
    conn.server.on("error", () => {});
  }

  async listen(port, hosts = ["127.0.0.1", "::1"]) {
    this.port = port;
    this.hosts = hosts;
    for (const host of hosts) {
      const server = net.createServer({ allowHalfOpen: true }, (c) => this.accept(c));
      await new Promise((ok, fail) => {
        server.once("error", fail);
        server.listen(port, host, ok);
      }).catch((e) => {
        if (host === "::1") return; // no IPv6 loopback here
        throw e;
      });
      if (server.listening) this.servers.push(server);
    }
    if (!this.port) this.port = this.servers[0].address().port;
    return this.port;
  }

  // Every socket reset, and the address refusing connections for `secs`.
  cut(secs) {
    const phone = [...this.conns].filter((c) => !c.host);
    this.event("cut", { secs, sockets: phone.length });
    for (const conn of phone) {
      this.drop(conn, "up");
      this.drop(conn, "down");
      conn.client.resetAndDestroy();
      conn.server.destroy();
      this.conns.delete(conn);
    }
    this.refusing = true;
    const servers = this.servers;
    this.servers = [];
    for (const s of servers) s.close();
    // A cut during a cut never shortens it: the address opens at the later
    // of the two ends, in one reopening and never a second listen.
    this.reopenAt = Math.max(this.reopenAt ?? 0, Date.now() + secs * 1000);
    clearTimeout(this.reopen);
    this.reopen = setTimeout(async () => {
      this.refusing = false;
      this.reopenAt = 0;
      await this.listen(this.port, this.hosts);
      this.event("cut-over");
    }, this.reopenAt - Date.now());
  }

  stall(secs) {
    this.stallUntil = Date.now() + secs * 1000;
    this.event("stall", { secs });
  }

  state() {
    return {
      profile: this.profile,
      ...this.p,
      sockets: [...this.conns].map((c) => ({ id: c.id, path: c.path, ws: c.ws, host: c.host })),
      bytes: { up: this.links.up.bytes, down: this.links.down.bytes },
      refusing: this.refusing,
      stalled: Math.max(0, this.stallUntil - Date.now()),
      armed: this.armed,
      events: this.events,
    };
  }

  control(port) {
    const server = http.createServer((req, res) => {
      const url = new URL(req.url, "http://control");
      const q = Object.fromEntries(url.searchParams);
      const reply = (code, body) => {
        res.writeHead(code, { "content-type": "application/json" });
        res.end(JSON.stringify(body));
      };
      try {
        if (url.pathname === "/state") return reply(200, this.state());
        if (req.method !== "POST") return reply(405, { error: "POST" });
        if (url.pathname === "/profile") this.set(q.name);
        else if (url.pathname === "/stall") this.stall(seconds(q.secs, 30));
        else if (url.pathname === "/cut") {
          const secs = seconds(q.secs, 10);
          if (q.on === "send") {
            this.armed = { secs, mode: q.mode === "drop" ? "drop" : "forward" };
            this.event("armed", this.armed);
          } else this.cut(secs);
        } else return reply(404, { error: "no such control" });
        reply(200, { ok: true, profile: this.profile });
      } catch (e) {
        reply(400, { error: String(e.message || e) });
      }
    });
    return new Promise((ok) => server.listen(port, "127.0.0.1", () => ok(server)));
  }
}

function args(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i += 2) out[argv[i].replace(/^--/, "")] = argv[i + 1];
  return out;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const a = args(process.argv.slice(2));
  const [host, port] = (a.upstream || "127.0.0.1:18454").split(":");
  const shaper = new Shaper({
    upstream: { host, port: Number(port) },
    profile: a.profile || "unshaped",
    log: (e) => process.env.SHAPER_QUIET || console.log(JSON.stringify(e)),
  });
  await shaper.listen(Number(a.listen || 8454));
  await shaper.control(Number(a.control || 18455));
  console.log(`shaper: :${shaper.port} -> ${host}:${port}, control :${a.control || 18455}`);
}
