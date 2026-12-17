// The replay half of the phone walk: screens a scripted stand-in agent never
// reaches (a permission card, a batch of questions, a plan), drawn by the
// real page on web/mesophon/ux.test.js's fixture host, at phone size, with
// the profile's round trip added to every socket message both ways and the
// files served through the shaper. No relay, no daemon, no agent.
//
//   node ci/phone-walk/replay.mjs [--engines chromium,webkit] [--profiles 4g,3g] [--out DIR]
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Shaper, PROFILES } from "./shaper.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "../..");
const web = path.join(root, "web/mesophon");
const { chromium, webkit, devices } = await import(path.join(web, "node_modules/playwright/index.mjs"));
const arg = (n, d) => { const i = process.argv.indexOf(`--${n}`); return i > 0 ? process.argv[i + 1] : d; };
const ENGINES = arg("engines", "chromium,webkit").split(",");
const NETS = arg("profiles", "4g,3g").split(",");
const OUT = arg("out", path.join(root, "target/phone-walk", "replay-" + new Date().toISOString().replace(/[:.]/g, "-")));
fs.mkdirSync(OUT, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// The fixture and its stand-in crypto, cut from ux.test.js as remote-shot.mjs does.
const src = fs.readFileSync(path.join(web, "ux.test.js"), "utf8");
const fixtureSrc = src.slice(src.indexOf("function fixture() {"), src.indexOf("\n// Poll until the page says yes."));
const cryptoAt = src.indexOf("const fakeCrypto = `");
const fakeCrypto = src.slice(cryptoAt + "const fakeCrypto = `".length, src.indexOf("`;", cryptoAt));
const probe = fs.readFileSync(path.join(here, "probe.js"), "utf8");
const types = { html: "text/html", css: "text/css", js: "text/javascript", woff2: "font/woff2", webmanifest: "application/manifest+json", png: "image/png", wasm: "application/wasm" };

const server = http.createServer((req, res) => {
  const name = new URL(req.url, "http://x").pathname.slice(1) || "index.html";
  const m = /^(?:vendor\/|fonts\/|icons\/|pkg\/)?[a-z0-9._-]+\.(html|css|js|woff2|webmanifest|png|wasm)$/.exec(name);
  if (!m) return res.writeHead(404).end();
  res.setHeader("Content-Type", types[m[1]]);
  if (name === "pkg/mesimon_web.js") return res.end(fakeCrypto);
  if (name === "pkg/mesimon_web_bg.wasm") return res.end("wasm fixture");
  fs.readFile(path.join(web, name), (e, b) => (e ? res.writeHead(404).end() : res.end(b)));
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const shaper = new Shaper({ upstream: { host: "127.0.0.1", port: server.address().port } });
const port = await shaper.listen(0, ["127.0.0.1"]);
const origin = `http://127.0.0.1:${port}`;

// Every fixture socket message, both ways, late by half the round trip.
const latency = (half) => `(() => {
  const S = window.WebSocket.prototype, send = S.send, message = S.message;
  S.send = function (t) { setTimeout(() => send.call(this, t), ${half}); };
  S.message = function (w) { setTimeout(() => message.call(this, w), ${half}); };
})();`;

const PHONES = {
  chromium: { type: chromium, viewport: { width: 393, height: 851 }, deviceScaleFactor: 2.75, userAgent: devices["Pixel 7"].userAgent },
  webkit: { type: webkit, viewport: { width: 390, height: 844 }, deviceScaleFactor: 3, userAgent: devices["iPhone 13"].userAgent },
};

const BOARD = () => {
  const now = Date.now();
  const q = (question, multiSelect, ...labels) => ({ question, header: question, multiSelect, options: labels.map((label) => ({ label, description: `${label}, said plainly` })) });
  fixture.tickets = [
    { id: "t12", key: "T-12", title: "Add a --version flag", column: "TODO", tags: [{ group: 1, name: "FEATURE" }],
      agent: { session: "s12", provider: "claude", state: "needs attention", promptable: true, since: now - 40000,
        permission: { request: "p1", tool: "Bash", input: { command: "cargo test -p mesimon-core" }, expires_at: now + 600000 } } },
    { id: "batch", key: "T-13", title: "Pick the export format", column: "IN PROGRESS", tags: [{ group: 1, name: "FEATURE" }],
      agent: { session: "s13", provider: "claude", state: "needs attention", promptable: true, since: now - 90000,
        dialog: { request: "toolu_b", kind: "questions", questions: [q("Which format?", false, "CSV", "JSON"), q("Which columns?", true, "Clicks", "Created", "Owner"), q("Header row?", false, "Yes", "No")] } } },
    { id: "t9", key: "T-9", title: "Export the stats table as CSV", column: "IN PROGRESS", tags: [{ group: 1, name: "BUG" }],
      agent: { session: "s9", provider: "claude", state: "working", promptable: true, since: now - 5 * 60000, doing: "Edit(crates/core/src/stats.rs)" } },
    { id: "t7", key: "T-7", title: "Keyboard layouts: Hebrew brackets", column: "IN PROGRESS",
      agent: { session: "s7", provider: "claude", state: "idle", promptable: true, since: now - 25 * 60000, said: "Done, and the goldens are reminted." } },
  ];
  fixture.update();
};

const steps = [];
for (const engine of ENGINES) for (const net of NETS) {
  shaper.set(net);
  const p = PHONES[engine];
  const dir = path.join(OUT, engine, net);
  fs.mkdirSync(dir, { recursive: true });
  const browser = await p.type.launch();
  const context = await browser.newContext({ viewport: p.viewport, deviceScaleFactor: p.deviceScaleFactor, isMobile: true, hasTouch: true, userAgent: p.userAgent, reducedMotion: "no-preference", serviceWorkers: "block" });
  await context.addInitScript({ content: fixtureSrc + "\nfixture();\nwindow.fixture.features.push('transcript');\n" + latency(PROFILES[net].rtt / 2) });
  await context.addInitScript({ content: probe });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  const shot = async (name) => { const f = path.join(engine, net, `${name}.png`); await page.screenshot({ path: path.join(OUT, f) }); return f; };
  const rec = (name, data) => { steps.push({ engine, profile: net, name, ...data }); console.log(engine, net, name, JSON.stringify(data.metrics || "")); };
  const timed = async (name, tap, done, ms = 15000) => {
    const t0 = Date.now();
    await tap();
    const shots = [];
    let feedback = null, ok = null;
    const before = await page.evaluate(() => document.querySelector("#app").innerText);
    while (Date.now() - t0 < ms) {
      if (feedback == null && (await page.evaluate((b) => document.querySelector("#app").innerText !== b, before))) feedback = Date.now() - t0;
      if (await page.evaluate(done).catch(() => false)) { ok = Date.now() - t0; break; }
      if (shots.length < 3) shots.push(await shot(`${name}-${shots.length}`));
      await sleep(40);
    }
    shots.push(await shot(`${name}-done`));
    rec(name, { metrics: { feedbackMs: feedback, doneMs: ok }, shots });
  };
  try {
    await page.goto(origin);
    await page.waitForFunction(() => !document.querySelector("#pair").disabled, null, { timeout: 60000 });
    await page.getByLabel("Pairing code", { exact: true }).fill("fixture-pair-code");
    await page.getByRole("button", { name: "Connect", exact: true }).tap();
    await page.locator(".ticket").first().waitFor({ timeout: 60000 });
    await page.evaluate(BOARD);
    await page.waitForFunction(() => document.body.textContent.includes("Approve once"), null, { timeout: 20000 });
    await sleep(500);
    rec("Now with a permission and a question batch", { shots: [await shot("now-cards")] });
    await timed("approve once on Now", () => page.getByRole("button", { name: "Approve once" }).first().tap(),
      () => !document.body.textContent.includes("cargo test -p mesimon-core") || /Approved|sent/i.test(document.body.textContent));
    await page.locator('.ticket[data-id="batch"]').first().tap().catch(() => {});
    await sleep(800);
    const answer = page.getByRole("button", { name: "Answer in the ticket" });
    if (await answer.isVisible().catch(() => false)) await answer.tap();
    await sleep(800);
    rec("question batch in the ticket", { shots: [await shot("batch-open")] });
    const at = page.locator("#attention");
    await at.getByRole("radio", { name: /JSON/ }).first().tap().catch(() => {});
    await at.getByRole("checkbox", { name: /Clicks/ }).first().tap().catch(() => {});
    await at.getByRole("radio", { name: /Yes/ }).first().tap().catch(() => {});
    await sleep(300);
    rec("question batch answered, before submit", { shots: [await shot("batch-filled")] });
    await timed("submit the batch", () => page.getByRole("button", { name: "Submit answers" }).tap().catch(() => {}),
      () => !document.querySelector("#attention")?.textContent.includes("Which columns?"));
  } catch (e) {
    rec("failed", { note: String(e).slice(0, 400), shots: [await shot("failed").catch(() => "")] });
  }
  rec("errors", { errors });
  await browser.close();
}
fs.writeFileSync(path.join(OUT, "replay.json"), JSON.stringify({ steps }, null, 1));
console.log("replay:", path.join(OUT, "replay.json"));
server.close();
for (const s of shaper.servers) s.close();
process.exit(0);
