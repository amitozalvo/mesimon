// The phone, one step at a time, for the live pass (T-1890): real agents do
// not follow a script, so each step is asked for, looked at, and the next
// chosen from what the page shows. Same phones, probe, shaper and records
// as walk.mjs; steps land in <out>/walk.json beside their screenshots.
//
//   node ci/phone-walk/drive.mjs --out DIR [--port 18456] [--control 18455]
//   curl -s localhost:18456/do -d '{"op":"open","engine":"chromium","profile":"4g"}'
//
// Ops (JSON body of POST /do):
//   open {engine, profile}       a phone, the shaper on that profile
//   pair {link}                  open the link, tap Connect, wait for cards
//   ticket {title}               open a ticket from Now
//   send {words, mode?, settle?} type, Send, follow the words (walk.mjs's sendOnce)
//   tap {sel, text?, nth?}       a finger on the first (or nth) match
//   fill {sel, text}             words into a field, no Send
//   watch {name, ms, every?, until?}  the conversation sampled every 100 ms:
//                                rows, last row, working, hands, toasts, the
//                                connection; screenshots every `every` ms;
//                                stops early when `until` (JS) is true
//   freeze {secs, then?}         backgrounded `secs` with no data (Chromium:
//                                the page frozen; WebKit: hidden), then a watch
//   profile {name}               the shaper's profile
//   shot {name}   text {sel}   eval {js}   close
import http from "node:http";
import { Phone, step, sendOnce, openTicket, home, ctl, results, save, sleep, log, hooks } from "./walk.mjs";

const arg = (name, fallback) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
};
const PORT = Number(arg("port", "18456"));
let phone = null;

// One sample of what a person sees of the conversation.
function sample() {
  const q = (s) => document.querySelector(s);
  const vis = (e) => !!(e && e.offsetParent);
  const rows = [...document.querySelectorAll("#chat > *")].filter(vis);
  const last = rows.at(-1);
  const text = (e) => (e ? e.innerText.replace(/\s+/g, " ").trim().slice(0, 140) : "");
  return {
    rows: rows.length,
    chars: rows.reduce((a, e) => a + e.innerText.length, 0),
    last: text(last),
    lastClass: last ? last.className : "",
    working: vis(q("#stop")) ? text(q("#stop")) || "stop" : "",
    hands: [...document.querySelectorAll(".chat-hand, .hand")].filter(vis).map(text).slice(0, 3),
    toast: text([...document.querySelectorAll(".toast, #toast, [role=status]")].find(vis)),
    connection: text(q("#connection")) || text(q("#link-pill")),
    field: q("#prompt")?.value || "",
    send: q("#send") ? `${q("#send").className} ${q("#send").disabled ? "disabled" : ""} ${q("#send").getAttribute("aria-label") || ""}`.trim() : "",
    dialog: text([...document.querySelectorAll("dialog[open]")].at(-1)),
    pairing: vis(q("#pair")),
  };
}

async function watch({ name = "watch", ms = 20000, every = 2000, until }) {
  const t0 = Date.now();
  const timeline = [];
  const shots = [await phone.shot(`${name}-0`)];
  let lastKey = "";
  let nextShot = t0 + every;
  let done = null;
  while (Date.now() - t0 < ms) {
    const s = await phone.ev(sample).catch((e) => ({ error: String(e).slice(0, 120) }));
    const key = JSON.stringify(s);
    if (key !== lastKey) timeline.push({ dt: Date.now() - t0, ...s });
    lastKey = key;
    if (Date.now() >= nextShot) {
      shots.push(await phone.shot(`${name}-${Math.round((Date.now() - t0) / 1000)}s`));
      nextShot += every;
    }
    if (until && (await phone.ev(until).catch(() => false))) {
      done = Date.now() - t0;
      break;
    }
    await sleep(100);
  }
  shots.push(await phone.shot(`${name}-end`));
  return { untilMs: done, timeline, shots };
}

const OPS = {
  async open({ engine = "chromium", profile = "4g" }) {
    await ctl(`/profile?name=${profile}`);
    phone = new Phone(engine, profile);
    await phone.open();
    return { engine, profile, dir: phone.dir };
  },
  async profile({ name }) {
    phone.profile = name;
    return ctl(`/profile?name=${name}`);
  },
  async pair({ link }) {
    const p = phone.page;
    const t0 = Date.now();
    await p.goto(link, { waitUntil: "commit", timeout: 120000 });
    const ready = await phone.until(() => { const b = document.querySelector("#pair"); return b && !b.disabled; }, null, 120000);
    const before = await phone.shot("pair-ready");
    const t1 = Date.now();
    await p.locator("#pair").tap();
    const board = await phone.until(() => document.querySelectorAll(".ticket").length > 0, null, 120000);
    await sleep(500);
    return step(phone, "live", "pair", { metrics: { pairableMs: ready && ready - t0, connectToBoardMs: board && board - t1 }, shots: [before, await phone.shot("now")] });
  },
  async ticket({ title }) {
    const m = await openTicket(phone, title);
    return step(phone, "live", `open ${title}`, { metrics: m, shots: [await phone.shot("ticket")] });
  },
  async home() {
    await home(phone);
    return { shot: await phone.shot("home") };
  },
  async send({ words, mode, settle = 20000, name }) {
    return sendOnce(phone, "live", name || `send ${mode || ""}`.trim(), words, { mode, settle });
  },
  async tap({ sel, text, nth = 0, name }) {
    let loc = phone.page.locator(sel);
    if (text) loc = loc.filter({ hasText: text });
    const t0 = Date.now();
    await phone.mark(`tap ${sel} ${text || ""}`);
    await loc.nth(nth).tap({ timeout: 8000 });
    await sleep(300);
    return { tappedAt: t0, shot: await phone.shot(name || `tap-${(text || sel).replace(/\W+/g, "-").slice(0, 30)}`) };
  },
  async fill({ sel, text }) {
    await phone.page.locator(sel).first().fill(text);
    return { ok: true };
  },
  async watch(o) {
    const r = await watch({ ...o, until: o.until ? new Function(`return (${o.until})`) : undefined });
    return step(phone, "live", o.name || "watch", { metrics: { untilMs: r.untilMs, samples: r.timeline.length }, timeline: r.timeline, shots: r.shots });
  },
  async freeze({ secs = 30, then = 15000, name = "freeze" }) {
    const p = phone.page;
    const before = await phone.shot(`${name}-before`);
    const rows0 = await phone.ev(() => document.querySelectorAll("#chat > *").length);
    let cdp = null;
    if (phone.engine === "chromium") {
      cdp = await phone.context.newCDPSession(p);
      await cdp.send("Page.setWebLifecycleState", { state: "frozen" });
    } else {
      await phone.ev(() => {
        Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
        Object.defineProperty(document, "hidden", { value: true, configurable: true });
        document.dispatchEvent(new Event("visibilitychange"));
      });
    }
    await ctl(`/stall?secs=${secs}`);
    await sleep(secs * 1000);
    const t1 = Date.now();
    if (cdp) await cdp.send("Page.setWebLifecycleState", { state: "active" });
    else
      await phone.ev(() => {
        Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
        Object.defineProperty(document, "hidden", { value: false, configurable: true });
        document.dispatchEvent(new Event("visibilitychange"));
      });
    const r = await watch({ name: `${name}-back`, ms: then, every: 1000 });
    const first = r.timeline.find((s) => s.rows !== rows0);
    return step(phone, "live", name, { metrics: { secs, rowsBefore: rows0, firstNewRowsMs: first ? first.dt : null }, timeline: r.timeline, shots: [before, ...r.shots], resumedAt: t1 });
  },
  async shot({ name = "shot" }) {
    return { shot: await phone.shot(name) };
  },
  async text({ sel = "body" }) {
    return { text: (await phone.page.locator(sel).first().innerText().catch((e) => String(e))).slice(0, 4000) };
  },
  async eval({ js }) {
    return { value: await phone.ev(new Function(`return (async () => { ${js} })()`)) };
  },
  async close() {
    step(phone, "page", "errors", { errors: phone.errors });
    await phone.close();
    phone = null;
    results.finished = new Date().toISOString();
    save();
    return { ok: true };
  },
};

http
  .createServer(async (req, res) => {
    let body = "";
    for await (const c of req) body += c;
    const reply = (code, v) => {
      res.writeHead(code, { "content-type": "application/json" });
      res.end(JSON.stringify(v, null, 1));
    };
    try {
      const o = JSON.parse(body || "{}");
      if (!OPS[o.op]) return reply(404, { error: `no op ${o.op}` });
      if (o.op !== "open" && !phone) return reply(400, { error: "open a phone first" });
      log("drive:", o.op, JSON.stringify(o).slice(0, 160));
      reply(200, await OPS[o.op](o));
    } catch (e) {
      reply(500, { error: String(e.stack || e).slice(0, 800), shot: phone ? await phone.shot("error").catch(() => null) : null });
    }
  })
  .listen(PORT, "127.0.0.1", () => log(`drive: http://127.0.0.1:${PORT}/do`));
export { hooks };
