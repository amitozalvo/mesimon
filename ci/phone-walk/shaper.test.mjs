// node --test ci/phone-walk/shaper.test.mjs — the shaper delays what it
// claims to: a round trip near the profile's, a download near its rate,
// sockets shared on one link, a cut that resets and refuses, a stall, and
// a host's socket (a WebSocket upgrade with no Origin) left alone by all.
// And it only delays: every byte arrives, in the order it was sent.
import test from "node:test";
import assert from "node:assert/strict";
import net from "node:net";
import { Shaper } from "./shaper.mjs";

// Upstream: echoes each line; "BULK n" answers n bytes.
async function upstream() {
  const server = net.createServer((s) => {
    s.on("data", (d) => {
      const m = /^BULK (\d+)/.exec(d.toString());
      s.write(m ? Buffer.alloc(Number(m[1]), 120) : d);
    });
    s.on("error", () => {});
  });
  await new Promise((ok) => server.listen(0, "127.0.0.1", ok));
  return server;
}

async function rig(profile) {
  const up = await upstream();
  const shaper = new Shaper({ upstream: { host: "127.0.0.1", port: up.address().port }, profile });
  await shaper.listen(0, ["127.0.0.1"]);
  return { shaper, done: () => { up.close(); for (const s of shaper.servers) s.close(); } };
}

const connect = (port) => new Promise((ok, fail) => {
  const s = net.connect(port, "127.0.0.1", () => ok(s));
  s.once("error", fail);
});

// Milliseconds from writing `what` until `want` bytes came back.
function timed(socket, what, want) {
  return new Promise((ok) => {
    let got = 0;
    const t = Date.now();
    const on = (d) => {
      got += d.length;
      if (got >= want) {
        socket.off("data", on);
        ok(Date.now() - t);
      }
    };
    socket.on("data", on);
    socket.write(what);
  });
}

test("a round trip on 4g is the handshake, then one RTT", async () => {
  const { shaper, done } = await rig("4g");
  const s = await connect(shaper.port);
  const first = await timed(s, "hi", 2);
  const second = await timed(s, "hi", 2);
  s.destroy();
  done();
  assert.ok(first >= 155 && first < 260, `first ${first}`);
  assert.ok(second >= 78 && second < 160, `second ${second}`);
});

test("a download on 3g takes its bytes at 0.75 Mbit/s plus half the RTT", async () => {
  const { shaper, done } = await rig("3g");
  const s = await connect(shaper.port);
  await timed(s, "x", 1); // past the handshake
  const ms = await timed(s, "BULK 60000", 60000);
  s.destroy();
  done();
  // 10 bytes up at 0.2 Mbit/s, 225 ms, 60000 * 8 / 0.75e6 = 640 ms, 225 ms.
  assert.ok(ms >= 1080 && ms < 1400, `download ${ms}`);
});

test("two sockets share the downlink", async () => {
  const { shaper, done } = await rig("3g");
  const [a, b] = await Promise.all([connect(shaper.port), connect(shaper.port)]);
  await Promise.all([timed(a, "x", 1), timed(b, "x", 1)]);
  const t = Date.now();
  await Promise.all([timed(a, "BULK 30000", 30000), timed(b, "BULK 30000", 30000)]);
  const ms = Date.now() - t;
  a.destroy();
  b.destroy();
  done();
  assert.ok(ms >= 1080, `two halves together took ${ms}`);
});

test("a cut resets every socket and refuses new ones, then admits again", async () => {
  const { shaper, done } = await rig("unshaped");
  const s = await connect(shaper.port);
  const closed = new Promise((ok) => s.on("close", ok));
  s.on("error", () => {});
  shaper.cut(0.3);
  await closed;
  await assert.rejects(connect(shaper.port));
  await new Promise((ok) => setTimeout(ok, 450));
  const again = await connect(shaper.port);
  assert.equal(await timed(again, "ok", 2) < 100, true);
  again.destroy();
  done();
});

test("a cut during a cut extends it and admits again once", async () => {
  const { shaper, done } = await rig("unshaped");
  shaper.cut(0.2);
  await new Promise((ok) => setTimeout(ok, 100));
  shaper.cut(0.3);
  await new Promise((ok) => setTimeout(ok, 200));
  await assert.rejects(connect(shaper.port));
  await new Promise((ok) => setTimeout(ok, 300));
  const again = await connect(shaper.port);
  assert.equal(await timed(again, "ok", 2) < 100, true);
  assert.equal(shaper.servers.length, 1);
  again.destroy();
  done();
});

test("a shorter cut during a cut does not end it early", async () => {
  const { shaper, done } = await rig("unshaped");
  shaper.cut(0.6);
  await new Promise((ok) => setTimeout(ok, 100));
  shaper.cut(0.1);
  await new Promise((ok) => setTimeout(ok, 250));
  await assert.rejects(connect(shaper.port), "the first cut still has 250 ms to run");
  await new Promise((ok) => setTimeout(ok, 400));
  const again = await connect(shaper.port);
  assert.equal(await timed(again, "ok", 2) < 100, true);
  assert.equal(shaper.servers.length, 1);
  again.destroy();
  done();
});

test("a cut with no usable length is refused and changes no cut under way", async (t) => {
  const { shaper, done } = await rig("unshaped");
  const control = await shaper.control(0);
  t.after(() => {
    clearTimeout(shaper.reopen);
    control.close();
    control.closeAllConnections();
    done();
  });
  const post = (path) => fetch(`http://127.0.0.1:${control.address().port}${path}`, { method: "POST" });
  assert.equal((await post("/cut?secs=0.4")).status, 200);
  const ends = shaper.reopenAt;
  for (const secs of ["bad", "-1", "Infinity", "1e9"]) {
    assert.equal((await post(`/cut?secs=${secs}`)).status, 400, secs);
    assert.equal((await post(`/cut?secs=${secs}&on=send`)).status, 400, secs);
    assert.equal((await post(`/stall?secs=${secs}`)).status, 400, secs);
  }
  assert.equal(shaper.reopenAt, ends);
  assert.equal(shaper.armed, null);
  assert.equal(shaper.stallUntil, 0);
  await new Promise((ok) => setTimeout(ok, 150));
  await assert.rejects(connect(shaper.port), "the cut under way ended early");
  assert.equal((await post("/cut?secs=0.5")).status, 200);
  assert.ok(shaper.reopenAt > ends, "a valid cut extends it");
  await new Promise((ok) => setTimeout(ok, 350));
  await assert.rejects(connect(shaper.port), "the extended cut ended at the first one's end");
  await new Promise((ok) => setTimeout(ok, 300));
  (await connect(shaper.port)).destroy();
});

test("a stall holds bytes until it ends", async () => {
  const { shaper, done } = await rig("unshaped");
  const s = await connect(shaper.port);
  await timed(s, "x", 1);
  shaper.stall(0.5);
  const ms = await timed(s, "hi", 2);
  s.destroy();
  done();
  assert.ok(ms >= 480, `stalled ${ms}`);
});

test("a host's socket is not shaped, cut or stalled", async () => {
  const { shaper, done } = await rig("3g");
  const s = await connect(shaper.port);
  s.on("error", () => {});
  const head = "GET /control HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n";
  assert.ok((await timed(s, head, head.length)) < 100, "the host's upgrade waited");
  shaper.stall(1);
  shaper.cut(0.3);
  assert.ok((await timed(s, "after", 5)) < 100, "the host's bytes waited");
  assert.equal(shaper.state().sockets.filter((c) => c.host).length, 1);
  s.destroy();
  await new Promise((ok) => setTimeout(ok, 400));
  done();
});

// Bytes that name their own position: a piece moved, lost or doubled anywhere
// makes the whole unequal.
function payload(bytes) {
  const out = Buffer.alloc(bytes);
  let x = 2463534242;
  for (let i = 0; i < bytes; i++) {
    x ^= x << 13;
    x ^= x >>> 17;
    x ^= x << 5;
    out[i] = x;
  }
  return out;
}

// Equal, or where they part (a diff of a megabyte helps no one).
function same(got, sent, what) {
  if (got.equals(sent)) return;
  let at = 0;
  while (at < got.length && got[at] === sent[at]) at++;
  assert.fail(`${what}: ${got.length} of ${sent.length} bytes, first wrong at ${at}`);
}

const sleep = (ms) => new Promise((ok) => setTimeout(ok, ms));

// Uneven writes a few at a time, so pieces come in every size and their
// waits are computed in different milliseconds.
async function dribble(socket, bytes) {
  const sizes = [1, 700, 8192, 8193, 333, 20000, 4097, 57, 12289];
  for (let i = 0, n = 0; i < bytes.length; n++) {
    const size = sizes[n % sizes.length];
    socket.write(bytes.subarray(i, i + size));
    i += size;
    if (n % 3 === 2) await sleep(1);
  }
}

// A shaper in front of `serve`, both ends of every connection kept open for
// the other side after one finishes, as TCP allows.
async function between(t, profile, serve) {
  const up = net.createServer({ allowHalfOpen: true }, (s) => {
    s.on("error", () => {});
    serve(s);
  });
  await new Promise((ok) => up.listen(0, "127.0.0.1", ok));
  const shaper = new Shaper({ upstream: { host: "127.0.0.1", port: up.address().port }, profile });
  await shaper.listen(0, ["127.0.0.1"]);
  const s = net.connect({ port: shaper.port, host: "127.0.0.1", allowHalfOpen: true });
  s.on("error", () => {});
  t.after(() => {
    s.destroy();
    clearTimeout(shaper.reopen);
    up.close();
    for (const l of shaper.servers) l.close();
  });
  return { shaper, s };
}

// Everything a socket receives, up to the other side's end.
function collect(socket) {
  const got = { chunks: [], bytes: 0, ended: false };
  got.all = () => Buffer.concat(got.chunks);
  got.done = new Promise((ok) => {
    socket.on("data", (d) => {
      got.chunks.push(d);
      got.bytes += d.length;
    });
    socket.on("end", () => {
      got.ended = true;
      ok();
    });
    socket.on("close", ok);
  });
  return got;
}

for (const [profile, down, up] of [["4g", 1_000_000, 250_000], ["3g", 100_000, 25_000]]) {
  test(`every byte crosses ${profile} in order, both ways at once, and the end comes last`, async (t) => {
    const page = payload(down);
    const sent = payload(up);
    let received;
    const { s } = await between(t, profile, (server) => {
      received = collect(server);
      dribble(server, page).then(() => server.end());
    });
    const got = collect(s);
    await dribble(s, sent);
    s.end();
    await got.done;
    await received.done;
    same(got.all(), page, "down");
    same(received.all(), sent, "up");
    assert.ok(got.ended && received.ended, "each side saw the other finish");
  });
}

test("an answer still arrives whole after the asker finished sending", async (t) => {
  const page = payload(200_000);
  const { s } = await between(t, "4g", (server) => {
    server.on("data", () => {});
    server.on("end", () => server.end(page));
  });
  const got = collect(s);
  s.end("GET");
  await got.done;
  same(got.all(), page, "down");
});

test("a stall mid-transfer keeps the order and holds the end behind the bytes", async (t) => {
  const page = payload(600_000); // 400 ms on 4g
  const { shaper, s } = await between(t, "4g", (server) => {
    server.on("data", () => {});
    server.end(page); // finished long before its bytes are through
  });
  const got = collect(s);
  while (got.bytes < 100_000) await sleep(5);
  shaper.stall(0.8);
  await sleep(50); // what was written before the stall lands
  const held = got.bytes;
  assert.ok(held < page.length, "the stall came too late to test anything");
  await sleep(600);
  assert.equal(got.bytes, held, "bytes crossed a stall");
  assert.equal(got.ended, false, "the end crossed a stall");
  assert.equal(s.destroyed, false);
  await got.done;
  same(got.all(), page, "down");
  assert.ok(got.ended);
});

test("a cut drops what is queued: no timer left, no write after it", async (t) => {
  const { shaper, s } = await between(t, "3g", (server) => {
    server.on("data", () => {});
    server.write(payload(200_000)); // 2 s on 3g
  });
  const got = collect(s);
  s.write(payload(50_000));
  while (got.bytes < 20_000) await sleep(5);
  const [conn] = shaper.conns;
  const timers = () => process.getActiveResourcesInfo().filter((r) => r === "Timeout").length;
  const before = timers();
  shaper.cut(0.2);
  // Down's and up's went; the address's reopening is the one new timer.
  assert.equal(timers(), before - 1);
  let late = 0;
  conn.client.write = conn.server.write = () => void late++;
  await got.done;
  assert.equal(got.ended, false, "a cut is a reset, not an end");
  const cut = got.bytes;
  await sleep(2500);
  assert.equal(late, 0, "a write to a cut socket");
  assert.equal(got.bytes, cut);
  assert.equal(shaper.conns.size, 0);
});

test("a cut armed on send forwards that send behind the bytes before it", async (t) => {
  let received;
  const { shaper, s } = await between(t, "3g", (server) => {
    received = collect(server);
  });
  const head = "GET /control HTTP/1.1\r\nOrigin: http://localhost\r\nUpgrade: websocket\r\n\r\n";
  s.write(head);
  await sleep(50);
  s.write("first ");
  await sleep(50);
  shaper.armed = { secs: 0.1, mode: "forward" };
  s.write("second");
  await collect(s).done;
  await received.done;
  assert.equal(received.all().toString(), `${head}first second`);
});
