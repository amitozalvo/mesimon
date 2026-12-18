// The phone walk: Remote Control in a phone-sized Chromium and WebKit,
// through the shaper, against the sandbox's real relay and daemon. Every
// tap is timed and every animation frame sampled (probe.js); each step's
// numbers, screenshots and verdicts land in target/phone-walk/<run>/.
//
//   node ci/phone-walk/walk.mjs [--engines chromium,webkit]
//        [--profiles unshaped,4g,3g] [--flows pair,send,queue,note,offline,cut,stall,scroll,hand,terminal,stop]
//        [--out DIR] [--control 18455]
//
// ci/phone-walk/run.sh brings the sandbox and the shaper up first.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "../..");
const { chromium, webkit, devices } = await import(path.join(root, "web/mesophon/node_modules/playwright/index.mjs"));

const arg = (name, fallback) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
};
const ENGINES = arg("engines", "chromium,webkit").split(",");
const PROFILES = arg("profiles", "unshaped,4g,3g").split(",");
const FLOWS = new Set(arg("flows", "pair,send,queue,note,offline,cut,stall,scroll,hand,terminal,stop").split(","));
const EXPLICIT_FLOWS = process.argv.includes("--flows");
const CONTROL = `http://127.0.0.1:${arg("control", "18455")}`;
const RUN = arg("out", path.join(root, "target/phone-walk", new Date().toISOString().replace(/[:.]/g, "-")));
fs.mkdirSync(RUN, { recursive: true });
const probe = fs.readFileSync(path.join(here, "probe.js"), "utf8");

// The two phones (ticket T-1890's method): Android Chrome and iPhone Safari.
const PHONES = {
  chromium: {
    type: chromium,
    viewport: { width: 393, height: 851 },
    deviceScaleFactor: 2.75,
    isMobile: true,
    hasTouch: true,
    userAgent: devices["Pixel 7"].userAgent,
  },
  webkit: {
    type: webkit,
    viewport: { width: 390, height: 844 },
    deviceScaleFactor: 3,
    isMobile: true,
    hasTouch: true,
    userAgent: devices["iPhone 13"].userAgent,
  },
};

const results = { started: new Date().toISOString(), env: {}, steps: [] };
const save = () => fs.writeFileSync(path.join(RUN, "walk.json"), JSON.stringify(results, null, 1));
const log = (...a) => console.log(new Date().toISOString().slice(11, 23), ...a);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function ctl(p) {
  const r = await fetch(CONTROL + p, { method: p.startsWith("/state") ? "GET" : "POST" });
  return r.json();
}

function sandbox(...args) {
  return execFileSync(path.join(root, "ci/sandbox.sh"), args, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
}
// Where a pairing link comes from: the sandbox's board, or (drive.mjs) another's.
export const hooks = { pairLink: () => /http:\/\/\S+/.exec(sandbox("pair"))[0] };

function git(dir, ...a) {
  try { return execFileSync("git", ["-C", dir, ...a], { encoding: "utf8" }).trim(); } catch { return ""; }
}

// ---------------------------------------------------------------- recording

class Phone {
  constructor(engine, profile) {
    this.engine = engine;
    this.profile = profile;
    this.dir = path.join(RUN, engine, profile);
    fs.mkdirSync(path.join(this.dir, "shots"), { recursive: true });
    this.errors = [];
    this.n = 0;
  }

  async open() {
    const p = PHONES[this.engine];
    this.context = await p.type.launchPersistentContext(path.join(this.dir, "browser-profile"), {
      viewport: p.viewport,
      deviceScaleFactor: p.deviceScaleFactor,
      isMobile: p.isMobile,
      hasTouch: p.hasTouch,
      userAgent: p.userAgent,
      reducedMotion: "no-preference",
      serviceWorkers: "allow",
      recordVideo: { dir: path.join(this.dir, "video"), size: p.viewport },
    });
    await this.context.addInitScript({ content: probe });
    this.page = this.context.pages()[0] || (await this.context.newPage());
    this.page.on("pageerror", (e) => this.errors.push({ t: Date.now(), error: String(e).slice(0, 300) }));
    this.page.on("console", (m) => m.type() === "error" && this.errors.push({ t: Date.now(), console: m.text().slice(0, 300) }));
    results.env[this.engine] = this.context.browser()?.version?.() || p.type.name();
  }

  async close() {
    await this.context?.close().catch(() => {});
  }

  async shot(name) {
    const file = `shots/${String(++this.n).padStart(3, "0")}-${name}.png`;
    await this.page.screenshot({ path: path.join(this.dir, file) }).catch(() => {});
    return path.join(this.engine, this.profile, file);
  }

  // Screenshots as fast as the engine takes them, for `ms`: the "during".
  burst(name, ms, every = 120) {
    const shots = [];
    let stop = false;
    const done = (async () => {
      const end = Date.now() + ms;
      let i = 0;
      while (!stop && Date.now() < end) {
        const t = Date.now();
        const file = `shots/${name}-burst-${String(i++).padStart(3, "0")}.png`;
        await this.page.screenshot({ path: path.join(this.dir, file) }).catch(() => {});
        shots.push({ t, file: path.join(this.engine, this.profile, file) });
        await sleep(Math.max(0, every - (Date.now() - t)));
      }
      return shots;
    })();
    return { done, stop: () => { stop = true; return done; } };
  }

  ev(fn, a) { return this.page.evaluate(fn, a); }
  mark(name) { return this.ev((n) => window.__walk?.mark(n), name); }
  async frames(since) { return this.ev((s) => window.__walk?.take(s), since); }

  async until(fn, a, ms = 30000, every = 50) {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      if (await this.ev(fn, a).catch(() => false)) return Date.now();
      await sleep(every);
    }
    return null;
  }
}

function step(phone, flow, name, data) {
  const s = { engine: phone.engine, profile: phone.profile, flow, name, at: new Date().toISOString(), ...data };
  results.steps.push(s);
  save();
  log(`${phone.engine}/${phone.profile} ${flow}:${name}`, JSON.stringify(data.metrics || data.note || "").slice(0, 300));
  return s;
}

// What the frames after a tap at `t0` say about the words being followed.
export function sendMetrics(frames, t0) {
  const after = frames.filter((f) => f.t >= t0);
  const at = (pred) => { const f = after.find(pred); return f ? f.t - t0 : null; };
  const base = frames.filter((f) => f.t < t0).at(-1) || after[0] || {};
  const dur = (pred) => {
    let ms = 0, n = 0;
    for (let i = 0; i < after.length; i++) {
      if (!pred(after[i])) continue;
      n++;
      ms += (after[i + 1]?.t ?? after[i].t + 16) - after[i].t;
    }
    return { frames: n, ms };
  };
  const visible = (f) => f.fieldHas || f.ghost || f.row || f.queued || f.letter || f.returned;
  let ghostFlips = 0;
  for (let i = 1; i < after.length; i++) if (!!after[i].ghost !== !!after[i - 1].ghost) ghostFlips++;
  const last = after.at(-1) || {};
  return {
    feedbackMs: at((f) => f.fieldHas !== base.fieldHas || f.ghost !== base.ghost || f.send !== base.send || f.delivery !== base.delivery || f.queued !== base.queued),
    fieldClearMs: at((f) => !f.fieldHas),
    ghostMs: at((f) => f.ghost > 0),
    queuedMs: at((f) => f.queued > 0),
    rowMs: at((f) => f.row > 0),
    // The person's report: the words in the field and in the conversation at once.
    twice: dur((f) => f.fieldHas && (f.ghost || f.row || f.queued)),
    // A ghost and the real row of the same words, both drawn.
    ghostAndRow: dur((f) => f.ghost > 0 && f.row > 0),
    // Nowhere at all, after being sent and before landing.
    gone: dur((f) => !visible(f) && f.t - t0 < 60000),
    ghostFlips,
    maxCopies: Math.max(0, ...after.map((f) => f.ghost + f.row + f.queued + f.letter + (f.fieldHas ? 1 : 0))),
    final: { field: last.field, ghost: last.ghost, row: last.row, queued: last.queued, delivery: last.delivery, connection: last.connection },
    frames: after.length,
  };
}

// ---------------------------------------------------------------- flows

const WORKING = "Rate limiting"; // the demo's ticket the stand-in keeps working
const ASKING = "Stats as JSON"; // the demo's ticket that raises a question

async function home(phone) {
  const p = phone.page;
  // A sheet a flow left open (the away sheet, a note) is closed as a person would.
  for (let i = 0; i < 3 && (await p.locator("dialog[open]").count()); i++) {
    const cancel = p.locator("dialog[open] button").filter({ hasText: /^(Cancel|Close|Done)$/ }).first();
    if (await cancel.isVisible().catch(() => false)) await cancel.tap().catch(() => {});
    else await p.keyboard.press("Escape").catch(() => {});
    await sleep(400);
  }
  if (await p.locator("#back").isVisible().catch(() => false)) await p.locator("#back").tap();
  await p.locator("#agents-mode").tap().catch(() => {});
  await p.locator(".ticket").first().waitFor({ timeout: 30000 });
}

async function openTicket(phone, title) {
  const p = phone.page;
  await home(phone);
  const t0 = Date.now();
  await phone.mark(`open ${title}`);
  await p.locator(".ticket").filter({ hasText: title }).first().tap();
  await p.locator("#detail #selection, #detail .title-button").first().waitFor({ timeout: 30000 });
  const shown = await phone.until(() => document.querySelectorAll("#chat .chat-row, #chat .chat-prompt").length > 0, null, 30000);
  return { openMs: Date.now() - t0, rowsMs: shown ? shown - t0 : null };
}

async function pairFlow(phone) {
  const link = hooks.pairLink();
  const p = phone.page;
  const t0 = Date.now();
  await p.goto(link, { waitUntil: "commit", timeout: 120000 });
  const pairable = await phone.until(() => { const b = document.querySelector("#pair"); return b && !b.disabled; }, null, 120000);
  const before = await phone.shot("pair-ready");
  const t1 = Date.now();
  await p.locator("#pair").tap();
  const board = await phone.until(() => document.querySelectorAll(".ticket").length > 0, null, 120000);
  await sleep(500);
  const after = await phone.shot("now");
  const res = await phone.ev(() => {
    const r = performance.getEntriesByType("resource");
    const nav = performance.getEntriesByType("navigation")[0];
    const wasm = r.find((e) => e.name.includes(".wasm"));
    return {
      files: r.length,
      bytes: r.reduce((a, e) => a + (e.transferSize || e.encodedBodySize || 0), 0) + (nav?.transferSize || 0),
      wasmMs: wasm ? Math.round(wasm.duration) : null,
      wasmBytes: wasm ? wasm.encodedBodySize : null,
      domContentLoadedMs: nav ? Math.round(nav.domContentLoadedEventEnd) : null,
    };
  });
  step(phone, "pair", "cold pair", {
    metrics: { pairableMs: pairable && pairable - t0, connectToBoardMs: board && board - t1, ...res },
    shots: [before, after],
  });
  const open = await openTicket(phone, WORKING);
  step(phone, "pair", "Now to ticket", { metrics: open, shots: [await phone.shot("ticket")] });
}

// Type, tap Send, follow the words until they settle in the conversation.
async function sendOnce(phone, flow, name, words, { mode, burst = 2500, settle = 45000, before, during } = {}) {
  const p = phone.page;
  if (mode) await p.locator("#prompt-mode").selectOption(mode).catch(() => {});
  await phone.ev((w) => window.__walk.follow(w), words);
  await p.locator("#prompt").tap();
  await p.locator("#prompt").fill(words);
  const shotBefore = await phone.shot(`${name}-before`);
  await before?.();
  const t0 = Date.now();
  const b = phone.burst(name.replace(/\W+/g, "-"), burst);
  await phone.mark(`tap send ${name}`);
  await p.locator("#send").tap({ timeout: 5000 }).catch((e) => phone.errors.push({ t: Date.now(), tap: String(e).slice(0, 200) }));
  await during?.();
  const settled = await phone.until(
    (w) => {
      const f = document.getElementById("prompt");
      const rows = [...document.querySelectorAll("#chat .chat-prompt:not(.chat-ghost)")].filter((e) => e.textContent.includes(w));
      const ghosts = [...document.querySelectorAll("#chat .chat-ghost")].filter((e) => e.textContent.includes(w));
      const queued = document.getElementById("queued-row");
      const q = queued && queued.offsetParent && queued.textContent.includes(w);
      return (!f || !f.value.includes(w)) && ((rows.length && !ghosts.length) || q);
    },
    words,
    settle,
    100,
  );
  const shots = await b.stop();
  await sleep(600);
  const shotAfter = await phone.shot(`${name}-after`);
  const f = await phone.frames(t0 - 2000);
  const metrics = { ...sendMetrics(f.frames, t0), settleMs: settled ? settled - t0 : null };
  return step(phone, flow, name, {
    words,
    metrics,
    shots: [shotBefore, ...pick(shots, f.frames, t0), shotAfter],
    framesFile: dumpFrames(phone, name, f, t0),
    errors: phone.errors.filter((e) => e.t >= t0),
  });
}

// The burst frames worth a look: the first, the first showing the words
// twice, the first ghost, and the last.
function pick(shots, frames, t0) {
  if (!shots.length) return [];
  const near = (t) => shots.reduce((a, s) => (Math.abs(s.t - t) < Math.abs(a.t - t) ? s : a)).file;
  const out = [shots[0].file];
  const twice = frames.find((f) => f.t >= t0 && f.fieldHas && (f.ghost || f.row || f.queued));
  if (twice) out.push(near(twice.t));
  const ghost = frames.find((f) => f.t >= t0 && f.ghost);
  if (ghost) out.push(near(ghost.t));
  out.push(shots.at(-1).file);
  return [...new Set(out)];
}

function dumpFrames(phone, name, f, t0) {
  const file = path.join(phone.engine, phone.profile, `frames-${name.replace(/\W+/g, "-")}.json`);
  fs.writeFileSync(path.join(RUN, file), JSON.stringify({ t0, ...f, frames: f.frames.map((x) => ({ ...x, dt: x.t - t0 })) }));
  return file;
}

let wordsN = 0;
const fresh = (what) => `${what} ${Date.now().toString(36).slice(-4)}${++wordsN}`;

async function sendFlow(phone) {
  await openTicket(phone, WORKING);
  await sendOnce(phone, "send", "steer while working", fresh("Also log each 429"), { mode: "steer" });
  // Two taps a beat apart: one message, not two.
  const words = fresh("Double tap check");
  await sendOnce(phone, "send", "double tap", words, {
    mode: "steer",
    during: async () => { await phone.page.locator("#send").tap({ timeout: 300 }).catch(() => {}); },
  });
  // A new draft typed while the first is on its way is still there after.
  const next = fresh("Next thought");
  const s = await sendOnce(phone, "send", "new draft at once", fresh("First thought"), {
    mode: "steer",
    during: async () => { await phone.page.locator("#prompt").type(next, { delay: 30 }).catch(() => {}); },
  });
  const field = await phone.page.locator("#prompt").inputValue().catch(() => null);
  s.metrics.draftKept = field === next;
  s.metrics.fieldAfter = field;
  save();
  await phone.page.locator("#prompt").fill("");
}

async function queueFlow(phone) {
  await openTicket(phone, WORKING);
  const s = await sendOnce(phone, "queue", "queue a follow-up", fresh("Then update the README"), { mode: "queue", settle: 15000 });
  const q = await phone.ev(() => document.getElementById("queued-row")?.innerText || "");
  s.queuedText = q;
  // Take it back: the words return to the box.
  const back = phone.page.locator("#take-back");
  if (await back.isVisible().catch(() => false)) {
    const t0 = Date.now();
    await back.tap();
    const ok = await phone.until(() => document.getElementById("prompt")?.value.length > 0, null, 20000);
    step(phone, "queue", "take back", { metrics: { backMs: ok && ok - t0 }, shots: [await phone.shot("taken-back")] });
    await phone.page.locator("#prompt").fill("");
  }
  save();
}

// The connection cut as the send leaves: the words reach the host or not,
// then 10 s with no network. Exactly once, and the page says so.
async function cutFlow(phone) {
  for (const mode of ["forward", "drop", "forward, Send again"]) {
    await openTicket(phone, WORKING);
    const again = mode.endsWith("again");
    const s = await sendOnce(phone, "cut", `cut mid-send (${mode})`, fresh(`Cut ${mode.split(",")[0]}`), {
      mode: "steer",
      burst: 14000,
      settle: 60000,
      before: () => ctl(`/cut?secs=10&on=send&mode=${mode.split(",")[0]}`),
      // The words are still in the box and Send is live: a person taps it again.
      during: again ? async () => { await sleep(2500); await phone.page.locator("#send").tap({ timeout: 2000 }).catch(() => {}); } : undefined,
    });
    if (again) await sleep(20000); // a queued letter lands later
    const copies = await phone.ev((w) => [...document.querySelectorAll("#chat .chat-prompt")].filter((e) => e.textContent.includes(w)).length, s.words);
    if (again) s.shots.push(await phone.shot("cut-again-later"));
    s.metrics.copiesAfter = copies;
    s.shaper = (await ctl("/state")).events.filter((e) => Date.parse(s.at) - 20000 < e.t).slice(-8);
    save();
    await sleep(2000);
  }
}

// Backgrounded for 30 s with no network, then back.
async function stallFlow(phone) {
  await openTicket(phone, WORKING);
  const p = phone.page;
  const before = await phone.shot("stall-before");
  const t0 = Date.now();
  let cdp = null;
  if (phone.engine === "chromium") {
    cdp = await phone.context.newCDPSession(p);
    await cdp.send("Page.setWebLifecycleState", { state: "frozen" });
  } else {
    // WebKit has no freeze: the page is told it is hidden, as a tab switch does.
    await phone.ev(() => {
      Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
      Object.defineProperty(document, "hidden", { value: true, configurable: true });
      document.dispatchEvent(new Event("visibilitychange"));
    });
  }
  await ctl("/stall?secs=30");
  await sleep(30000);
  const t1 = Date.now();
  if (cdp) await cdp.send("Page.setWebLifecycleState", { state: "active" });
  else
    await phone.ev(() => {
      Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
      Object.defineProperty(document, "hidden", { value: false, configurable: true });
      document.dispatchEvent(new Event("visibilitychange"));
    });
  const b = phone.burst("resume", 6000, 250);
  const rows0 = await phone.ev(() => document.querySelectorAll("#chat .chat-row").length);
  const fresher = await phone.until((n) => document.querySelectorAll("#chat .chat-row").length !== n, rows0, 30000);
  const shots = await b.stop();
  const f = await phone.frames(t1);
  const conn = [...new Set(f.frames.map((x) => x.connection))];
  step(phone, "stall", "30 s backgrounded, then back", {
    metrics: { resumeToNewRowsMs: fresher && fresher - t1, connectionWords: conn, stalledMs: t1 - t0 },
    shots: [before, ...shots.filter((_, i) => i % 6 === 0).map((s) => s.file), await phone.shot("stall-after")],
    framesFile: dumpFrames(phone, "stall", f, t1),
    errors: phone.errors.filter((e) => e.t >= t0),
  });
}

// Scrolled back to read while the agent keeps adding rows: the row being
// read stays put. The scroll is a finger's on Chromium (a touch swipe);
// WebKit's is the page's own (see swipe).
async function swipe(phone, dy) {
  const p = phone.page;
  const vp = p.viewportSize();
  if (phone.engine === "chromium") {
    const cdp = await phone.context.newCDPSession(p);
    await cdp.send("Input.synthesizeScrollGesture", { x: vp.width / 2, y: vp.height / 2, yDistance: dy, gestureSourceType: "touch", speed: 1200 });
    await cdp.detach();
  } else {
    // Mobile WebKit takes no wheel and Playwright sends it no touch moves:
    // the box is scrolled from the page, in small steps, as a fling would.
    await phone.ev(async (d) => {
      const s = window.__walk.scroller();
      for (let i = 0; i < 10; i++) {
        s.scrollTop -= d / 10;
        await new Promise((r) => requestAnimationFrame(r));
      }
      s.dispatchEvent(new Event("scrollend"));
    }, dy);
  }
}

async function scrollFlow(phone) {
  await openTicket(phone, WORKING);
  const p = phone.page;
  await sleep(1500);
  const top0 = await phone.ev(() => window.__walk.scroller()?.scrollTop);
  await swipe(phone, 500);
  await sleep(700);
  const target = await phone.ev(() => {
    const rows = [...document.querySelectorAll("#chat .chat-row")];
    const mid = innerHeight * 0.4;
    const row = rows.find((r) => r.getBoundingClientRect().bottom > mid) || rows[0];
    if (!row) return null;
    row.dataset.walkAnchor = "1";
    return { text: row.textContent.slice(0, 40), scrollTop: window.__walk.scroller()?.scrollTop };
  });
  if (target == null) return step(phone, "scroll", "scroll back while it works", { note: "no rows" });
  await phone.ev(() => window.__walk.read("[data-walk-anchor]"));
  const t0 = Date.now();
  const first = await phone.shot("scroll-back");
  const rows0 = await phone.ev(() => document.querySelectorAll("#chat .chat-row").length);
  await sleep(20000);
  const rows1 = await phone.ev(() => document.querySelectorAll("#chat .chat-row").length);
  const f = await phone.frames(t0);
  const tops = f.frames.map((x) => x.anchorTop).filter((x) => x != null);
  const moved = tops.length ? Math.max(...tops) - Math.min(...tops) : null;
  const latest = await p.locator("#latest").isVisible().catch(() => false);
  step(phone, "scroll", "scroll back while it works", {
    metrics: { scrolledPx: top0 - target.scrollTop, anchorMovedPx: moved, anchorChanges: new Set(tops).size, latestShown: latest, rowsAdded: rows1 - rows0 },
    shots: [first, await phone.shot("scroll-20s")],
    framesFile: dumpFrames(phone, "scroll", f, t0),
  });
  await phone.ev(() => window.__walk.read(null));
  if (latest) {
    const t1 = Date.now();
    await p.locator("#latest").tap();
    await sleep(800);
    const atEnd = await phone.ev(() => { const s = window.__walk.scroller(); return s.scrollHeight - s.scrollTop - s.clientHeight; });
    step(phone, "scroll", "Jump to latest", { metrics: { ms: Date.now() - t1, pxFromEnd: Math.round(atEnd) }, shots: [await phone.shot("jumped")] });
  }
}

// The demo's question: start the agent from the phone, wait for its hand,
// answer it.
async function handFlow(phone) {
  await openTicket(phone, ASKING);
  const p = phone.page;
  const asleep = await p.locator("#send").getAttribute("aria-label").catch(() => "");
  if (/start|resume/i.test(asleep || "")) {
    const t0 = Date.now();
    await p.locator("#send").tap();
    const sheet = await p.locator("#start-sheet[open]").isVisible({ timeout: 2000 }).catch(() => false);
    const shots = [await phone.shot("start-tap")];
    if (sheet) {
      const go = p.locator("#start-sheet button[type=submit], #start-sheet .btn-primary").first();
      await go.tap().catch(() => {});
    }
    const working = await phone.until(() => /working|needs/i.test(document.querySelector("#detail")?.innerText || ""), null, 60000);
    shots.push(await phone.shot("started"));
    step(phone, "hand", "start the agent", { metrics: { startMs: working && working - t0, sheet }, shots, label: asleep });
  }
  const t1 = Date.now();
  const hand = await phone.until(() => !!document.querySelector("#chat .chat-hand-up, #chat .chat-hand"), null, 120000);
  const s1 = await phone.shot("hand");
  const desc = await phone.ev(() => [...document.querySelectorAll("#chat .chat-hand")].at(-1)?.innerText.slice(0, 300) || "");
  const actions = await phone.ev(() => [...document.querySelectorAll("#chat .chat-hand button, .composer button")].filter((b) => b.offsetParent).map((b) => b.getAttribute("aria-label") || b.innerText.trim()));
  step(phone, "hand", "the hand arrives", { metrics: { handMs: hand && hand - t1 }, text: desc, actions, shots: [s1] });
  if (!hand) return;
  // Jump to latest with the hand in view (T-1888's report).
  await swipe(phone, 400);
  await sleep(600);
  if (await p.locator("#latest").isVisible().catch(() => false)) {
    const top = await phone.ev(() => [...document.querySelectorAll("#chat .chat-hand")].at(-1)?.getBoundingClientRect().top);
    const before = await phone.shot("hand-scrolled");
    await p.locator("#latest").tap();
    await sleep(800);
    const top2 = await phone.ev(() => [...document.querySelectorAll("#chat .chat-hand")].at(-1)?.getBoundingClientRect().top);
    step(phone, "hand", "Jump to latest with a hand open", { metrics: { handMovedPx: top2 - top }, shots: [before, await phone.shot("hand-jump")] });
  }
  // The answer, typed in the box the hand's chip sits on.
  const s = await sendOnce(phone, "hand", "answer the hand in the box", fresh("Yes, include them"), { settle: 30000 });
  const open = await phone.ev(() => !!document.querySelector("#chat .chat-hand-up"));
  s.metrics.handStillUp = open;
  save();
}

async function terminalFlow(phone) {
  await openTicket(phone, WORKING);
  const p = phone.page;
  const t0 = Date.now();
  await p.locator("#tab-terminal").tap();
  const shown = await phone.until(() => (document.querySelector("#preview")?.textContent || "").trim().length > 20, null, 30000);
  await sleep(500);
  const s = await phone.shot("terminal");
  const keys = await phone.ev(() => [...document.querySelectorAll("#detail button")].filter((b) => b.offsetParent).map((b) => b.getAttribute("aria-label") || b.innerText.trim()).filter(Boolean).slice(0, 30));
  step(phone, "terminal", "open the Terminal tab", { metrics: { firstPaintMs: shown && shown - t0 }, buttons: keys, shots: [s] });
  await p.locator("#tab-chat").tap().catch(() => {});
}

async function stopFlow(phone) {
  await openTicket(phone, WORKING);
  const p = phone.page;
  await p.locator("#prompt").fill("");
  if (!(await p.locator("#stop").isVisible().catch(() => false))) return step(phone, "stop", "stop the turn", { note: "no Stop shown" });
  const t0 = Date.now();
  const b = phone.burst("stop", 4000);
  await p.locator("#stop").tap();
  const confirm = p.locator("dialog[open] button").filter({ hasText: /stop/i }).first();
  if (await confirm.isVisible({ timeout: 800 }).catch(() => false)) await confirm.tap();
  const stopped = await phone.until(() => !/working/i.test(document.querySelector("#detail .ticket-line, #detail")?.innerText.split("\n").slice(0, 4).join(" ") || "working"), null, 30000);
  const shots = await b.stop();
  step(phone, "stop", "stop the turn", { metrics: { stoppedMs: stopped && stopped - t0 }, shots: [shots[0]?.file, shots.at(-1)?.file, await phone.shot("stopped")].filter(Boolean) });
  // Resume: the send button names it once stopped.
  const label = await p.locator("#send").getAttribute("aria-label").catch(() => "");
  await sendOnce(phone, "stop", "message after stop", fresh("Carry on with the tests"), { settle: 60000 });
  step(phone, "stop", "send label after stop", { note: label });
}

// A note at exactly 32 KiB, then one byte over (T-1887's report: Send
// looked dead).
async function noteFlow(phone) {
  const p = phone.page;
  for (const [name, bytes] of [["note one byte over", 32 * 1024 + 1], ["note at 32 KiB", 32 * 1024]]) {
    await openTicket(phone, WORKING);
    await p.locator("#tab-notes").tap();
    await sleep(600);
    await p.locator('.pane-note[aria-hidden="false"] .notes-add, .notes-add:visible').first().tap();
    await p.locator("#note-sheet[open] #note-text").waitFor({ timeout: 10000 });
    const head = `Walk ${name} ${Date.now().toString(36)}\n`;
    await p.locator("#note-text").fill(head + "x".repeat(bytes - head.length));
    await sleep(300);
    const before = await phone.shot(`${name}-filled`);
    const ui = await phone.ev(() => ({
      counter: document.querySelector(".note-bytes")?.textContent,
      over: document.querySelector(".note-bytes")?.dataset.over,
      save: (() => { const b = document.getElementById("save-note"); return b && { disabled: b.disabled, text: b.innerText.trim(), visible: !!b.offsetParent }; })(),
    }));
    const t0 = Date.now();
    const b = phone.burst(name.replace(/\W+/g, "-"), 2500);
    await p.locator("#save-note").tap({ timeout: 3000 }).catch((e) => (ui.tapError = String(e).slice(0, 120)));
    const closed = await phone.until(() => !document.querySelector("#note-sheet[open]"), null, 30000);
    const shots = await b.stop();
    const after = await phone.ev(() => ({
      error: document.querySelector("#note-sheet .compose-error")?.textContent || "",
      sending: document.querySelector("#note-sheet .note-sending")?.textContent || "",
      toast: document.getElementById("toast")?.textContent || "",
    }));
    step(phone, "note", name, {
      metrics: { bytes, closedMs: closed && closed - t0, ...ui, ...after },
      shots: [before, shots[1]?.file, shots.at(-1)?.file, await phone.shot(`${name}-after`)].filter(Boolean),
    });
    if (!closed) {
      await p.keyboard.press("Escape").catch(() => {});
      await sleep(500);
      if (await p.locator("#note-sheet[open]").isVisible().catch(() => false)) await p.locator("#note-sheet [aria-label=Close], #note-sheet .sheet-close").first().tap().catch(() => {});
    }
  }
}

// No network for 25 s: the page says so, a message typed meanwhile waits
// and goes once the network is back.
async function offlineFlow(phone) {
  await openTicket(phone, WORKING);
  const p = phone.page;
  await ctl("/cut?secs=25");
  const t0 = Date.now();
  const noticed = await phone.until(() => !/^Connected$/.test((document.getElementById("connection")?.textContent || document.getElementById("link-pill")?.textContent || "").trim()), null, 20000);
  const s1 = await phone.shot("offline-noticed");
  const label = await p.locator("#send").getAttribute("aria-label").catch(() => "");
  let sheet = null;
  const s = await sendOnce(phone, "offline", "send while offline", fresh("Sent with no signal"), {
    settle: 60000,
    burst: 4000,
    // The page offers to queue it for an away terminal: take the offer.
    during: async () => {
      const away = p.locator("#away-sheet[open]");
      if (!(await away.isVisible({ timeout: 1500 }).catch(() => false))) return;
      sheet = { title: (await away.locator("h2, h3").first().innerText().catch(() => "")).trim(), shot: await phone.shot("away-sheet") };
      // Still up once the network is back?
      await phone.until(() => (document.getElementById("connection")?.textContent || "").trim() === "Connected", null, 40000);
      await sleep(1500);
      sheet.openAfterReconnect = await away.isVisible().catch(() => false);
      sheet.shotAfter = await phone.shot("away-sheet-after-reconnect");
      await away.locator("button").filter({ hasText: /Queue for later/ }).first().tap().catch(() => {});
      sheet.queuedAt = Date.now();
    },
  });
  s.metrics.awaySheet = sheet;
  s.metrics.noticedMs = noticed && noticed - t0;
  s.metrics.sendLabelOffline = label;
  s.shots.unshift(s1);
  const copies = await phone.ev((w) => [...document.querySelectorAll("#chat .chat-prompt:not(.chat-ghost)")].filter((e) => e.textContent.includes(w)).length, s.words);
  s.metrics.copiesAfter = copies;
  save();
}

// ---------------------------------------------------------------- run

const FLOW_FNS = { pair: pairFlow, note: noteFlow, offline: offlineFlow, send: sendFlow, queue: queueFlow, cut: cutFlow, stall: stallFlow, scroll: scrollFlow, hand: handFlow, terminal: terminalFlow, stop: stopFlow };
// Which flows each profile walks: the cut and the stall once, on good 4G.
const ONLY = { cut: ["4g"], stall: ["4g"], stop: ["4g"], hand: ["4g"], note: ["3g"], offline: ["4g"] };

results.env.core = git(root, "rev-parse", "HEAD") + (git(root, "status", "--porcelain") ? "+dirty" : "");
results.env.relay = git(path.join(path.dirname(git(root, "rev-parse", "--path-format=absolute", "--git-common-dir")), "../mesimon-relay"), "rev-parse", "HEAD");
results.env.assets = execFileSync("sh", ["-c", `cd "${root}/web/mesophon" && cat index.html *.js style.css pkg/mesimon_web_bg.wasm | shasum -a 256 | cut -c1-16`], { encoding: "utf8" }).trim();

// What drive.mjs (the live pass, one step at a time) reuses.
export { Phone, step, sendOnce, openTicket, home, pick, dumpFrames, ctl, results, save, sleep, log, swipe, RUN };

if (import.meta.url === `file://${process.argv[1]}`) {
for (const engine of ENGINES) {
  for (const profile of PROFILES) {
    await ctl(`/profile?name=${profile}`);
    const phone = new Phone(engine, profile);
    await phone.open();
    try {
      for (const name of Object.keys(FLOW_FNS)) {
        if (!FLOWS.has(name) || (!EXPLICIT_FLOWS && ONLY[name] && !ONLY[name].includes(profile))) continue;
        if (name !== "pair" && !FLOWS.has("pair") && phone.n === 0) await pairFlow(phone);
        try {
          await FLOW_FNS[name](phone);
        } catch (e) {
          step(phone, name, "flow failed", { note: String(e.stack || e).slice(0, 600), shots: [await phone.shot(`${name}-failed`)] });
        }
      }
    } finally {
      results.env[engine] = phone.context.browser()?.version?.() || results.env[engine];
      await phone.close();
      step(phone, "page", "errors", { errors: phone.errors });
    }
  }
}
await ctl("/profile?name=unshaped");
results.finished = new Date().toISOString();
save();
log("walk:", path.join(RUN, "walk.json"));
}
