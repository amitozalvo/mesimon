// Run with MESIMON_PHASE1_CONTRACT=1 to compare the current phone to phase 1.
import assert from "node:assert/strict";
import { test } from "node:test";
import { withHand } from "./transcript.js";

const gated = { skip: process.env.MESIMON_PHASE1_CONTRACT !== "1" };

// Host rows belong to this conversation. Some provider records carry a
// tool call, others (including Codex code mode) have no matching transcript row.
test("three phone hand rows retain their identities across ordinary messages", gated, () => {
  const rows = [
    { at: 1, ms: 1000, kind: "prompt", text: "Check the labels." },
    { at: 2, ms: 2000, kind: "tool", text: "mcp__mesimon__raise_hand" },
    { at: 2, ms: 2000, kind: "reply", text: "Old wording" },
    { at: 3, ms: 4000, kind: "reply", text: "The narrow label fits." },
    { at: 4, ms: 7000, kind: "reply", text: "Measurements saved." },
  ];
  const hands = [
    { id: "h1", ms: 2000, reason: "Revised wording" },
    { id: "h2", ms: 3000, reason: "Pick a width" },
    { id: "h3", ms: 6000, reason: "Ship the label?" },
  ];
  const actual = withHand(rows, hands).filter((r) => r.kind !== "tool").map((r) =>
    r.kind === "hand" ? [r.id, r.text, r.up] : r.text);
  assert.deepEqual(actual, [
    "Check the labels.", ["h1", "Revised wording", true], ["h2", "Pick a width", true],
    "The narrow label fits.", ["h3", "Ship the label?", true], "Measurements saved.",
  ]);
});

import { FindList } from "./lists.js";

// Follow the shared ticket card through its pure Preact components.
function visibleText(node) {
  if (node == null || typeof node === "boolean") return "";
  if (Array.isArray(node)) return node.map(visibleText).join(" ");
  if (typeof node !== "object") return String(node);
  if (typeof node.type === "function") return visibleText(node.type(node.props));
  return visibleText(node.props.children);
}

test("a phone ticket card shows the oldest reason and the additional count", gated, () => {
  const ticket = { id: "t", key: "T-1", column: "TODO", title: "Label sizes" };
  const board = { search: "", found: () => [ticket], stoppedNow: () => false };
  const store = { sentHere: () => new Set() };
  for (const [more, expected] of [[0, "Name?"], [2, "Name? +2"]]) {
    ticket.hand = { reason: "Name?", more };
    const words = visibleText(FindList({ store, board })).replace(/\s+/g, " ").trim();
    assert.ok(words.includes(ticket.title), words);
    assert.ok(words.includes(expected), words);
    assert.ok(!words.includes("+0"), words);
  }
});

test("one tap lowers just its named hand, which stays as a quiet row attributed to you", gated, async () => {
  const { chromium } = await import("playwright");
  const { readFile } = await import("node:fs/promises");
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage({ viewport: { width: 390, height: 844 }, hasTouch: true, timezoneId: "UTC" });
    await page.route("http://mesophon.test/**", async (route) => {
      const path = new URL(route.request().url()).pathname;
      if (path === "/") {
        return route.fulfill({ contentType: "text/html", body: "<main></main>" });
      }
      assert.match(path, /^\/(?:vendor\/)?[\w.-]+\.js$/);
      const body = await readFile(new URL("." + path, import.meta.url));
      return route.fulfill({ contentType: "text/javascript", body });
    });
    await page.goto("http://mesophon.test/");
    await page.evaluate(async () => {
      const { render, html } = await import("/html.js");
      const { Chat } = await import("/transcript.js");
      const { Store } = await import("/store.js");
      const { BoardState } = await import("/board.js");
      const { Connection } = await import("/connection.js");
      const store = new Store(null);
      const hands = [
        { id: "h1", reason: "Name?", ms: 1000 },
        { id: "h2", reason: "Date?", ms: 2000 },
        { id: "h3", reason: "Ship?", ms: 3000 },
      ];
      const rows = hands.flatMap(({ ms, reason }, i) => [
        { at: i + 1, ms, kind: "tool", text: "raise_hand" },
        { at: i + 1, ms, kind: "reply", text: reason },
      ]);
      const entry = { key: "seat", ticket: "t", chat: { conversation: "chat", rows, end: 4 } };
      window.requests = [];
      store.live = true;
      store.active = { pin: { board: "board" } };
      store.board = new BoardState("t");
      store.connection = new Connection({});
      store.connection.online = true;
      store.connection.request = (body) => { window.requests.push(body); return 17; };
      store.sync = () => {}; // Host snapshots below drive this isolated conversation.
      window.showHands = (closed, offered = true) => {
        store.connection.features = offered ? ["lower_hand_by_id"] : [];
        const agent = { session: "seat", provider: "claude", hands: hands.map((h) =>
          closed && h.id === "h2" ? { ...h, closed_by: "person", closed_ms: 9000 } : h) };
        const ticket = { id: "t", key: "T-1", column: "TODO", title: "Labels", agent };
        store.board.update({ columns: ["TODO"], tickets: [ticket] });
        render(html`<${Chat} store=${store} entry=${entry} agent=${agent} />`, document.querySelector("main"));
      };
      window.showHands(false);
    });
    const rows = page.locator(".chat-hand");
    const controls = (row) => row.getByRole("button", { name: /lower/i });
    assert.equal(await rows.count(), 3);
    assert.deepEqual(await rows.locator(".chat-hand-body").allTextContents(), ["Name?", "Date?", "Ship?"]);
    for (const row of await rows.all()) assert.equal(await controls(row).count(), 1);
    await controls(rows.nth(1)).tap();
    assert.deepEqual(await page.evaluate(() => window.requests),
      [{ op: "lower_hand_by_id", ticket: "t", hand: "h2" }]);
    await page.evaluate(() => window.showHands(true));
    assert.deepEqual(await rows.locator(".chat-hand-body").allTextContents(), ["Name?", "Date?", "Ship?"]);
    assert.equal(await page.locator(".chat-hand-up").count(), 2);
    assert.equal(await controls(rows.nth(1)).count(), 0);
    assert.match(await rows.nth(1).innerText(), /lowered by you/i);
    assert.equal(await rows.nth(1).locator('time[datetime="1970-01-01T00:00:09.000Z"]').count(), 1);
    for (const index of [0, 2]) assert.equal(await controls(rows.nth(index)).count(), 1);
    await page.evaluate(() => window.showHands(false, false));
    assert.equal(await rows.locator("button:enabled").count(), 0, "older hosts cannot take the request");
  } finally {
    await browser.close();
  }
});
