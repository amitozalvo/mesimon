// Run with MESIMON_PHASE1_CONTRACT=1 to compare the current phone to phase 1.
import assert from "node:assert/strict";
import { test } from "node:test";
import { handDraftContent, withHand } from "./transcript.js";

test("a written step reply retains its multiline draft separately from the completion report", () => {
  const draft = { detail: {}, handKind: "step", mode: "answer", words: {answer: "Issuer 17\nStill listed"},
    note: "Moved the key.", report: true };
  assert.deepEqual(handDraftContent(draft), {text: draft.words.answer});
  assert.deepEqual(handDraftContent({...draft, mode: "done"}), {text: "I’ve done it", note: draft.note});
});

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

// T-1573 S4 (R12, E28): a crown's setup proposal is read on the phone and
// answered only on the board. Its row offers no Lower, its sheet lists every
// change with the board's impact words, and the sheet's only button is ✕.
test("a setup proposal opens a read-only sheet: no Lower, no Apply", gated, async () => {
  const { chromium } = await import("playwright");
  const { readFile } = await import("node:fs/promises");
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage({ viewport: { width: 390, height: 844 }, hasTouch: true, timezoneId: "UTC" });
    const errors = [];
    page.on("pageerror", (e) => errors.push(String(e)));
    await page.route("http://mesophon.test/**", async (route) => {
      const path = new URL(route.request().url()).pathname;
      if (path === "/") return route.fulfill({ contentType: "text/html", body: "<main></main>" });
      if (path === "/style.css") return route.fulfill({ contentType: "text/css", body: await readFile(new URL("./style.css", import.meta.url)) });
      if (path.startsWith("/fonts/")) return route.abort();
      assert.match(path, /^\/(?:vendor\/)?[\w.-]+\.js$/);
      const body = await readFile(new URL("." + path, import.meta.url));
      return route.fulfill({ contentType: "text/javascript", body });
    });
    await page.goto("http://mesophon.test/");
    await page.evaluate(async () => {
      const { render, html } = await import("/html.js");
      const { Chat } = await import("/transcript.js");
      const { ProposalSheet } = await import("/dialogs.js");
      const { Store } = await import("/store.js");
      const { BoardState } = await import("/board.js");
      const { Connection } = await import("/connection.js");
      const store = new Store(null);
      const rows = [
        { at: 1, ms: 1000, kind: "tool", text: "propose_change" },
        { at: 2, ms: 2000, kind: "tool", text: "raise_hand" },
        { at: 2, ms: 2000, kind: "reply", text: "Name?" },
      ];
      const entry = { key: "seat", ticket: "t", chat: { conversation: "chat", rows, end: 3 } };
      const sheet = {
        reason: "Set up a QA lane before DONE", why: "Finished work reaches DONE unverified.", count: 3,
        groups: [
          { head: "New column QA", impact: ["acts by itself"], rows: [
            { label: "QA", after: "new, after REVIEW" },
            { section: "FINISHED TICKETS", label: "Auto merge", before: "off", after: "on", impact: ["acts by itself"],
              why: "REVIEW should land by itself.", skipped: true },
          ] },
          { head: "Board CROWN.md ∙ +1 −1", impact: ["crown rules"], rows: [{ label: "Board CROWN.md", before: "12 B", after: "30 B", impact: ["crown rules"] }],
            diff: [
              { mark: "@@", text: "Review & merge" },
              { mark: "-", line: 1, text: "- merge when green" },
              { mark: "+", line: 1, text: "- a ticket leaves REVIEW once the verifier tier read it, which is a long line that wraps" },
            ] },
        ],
      };
      window.requests = [];
      store.live = true;
      store.active = { pin: { board: "board" } };
      store.board = new BoardState("t");
      store.connection = new Connection({});
      store.connection.online = true;
      store.connection.features = ["lower_hand_by_id", "proposal"];
      store.connection.request = (body, context) => {
        window.requests.push(body);
        if (body.op === "proposal") queueMicrotask(() => context({ result: "proposal", ticket: "t", hand: body.hand, revision: 1, sheet }));
        return 17;
      };
      store.sync = () => {};
      window.store = store;
      window.show = (closed = false) => {
        const hands = [
          { id: "p1", ms: 1000, reason: sheet.reason, setup: true, revision: 1, ...(closed ? { closed_by: "agent", closed_ms: 5000 } : {}) },
          { id: "h2", ms: 2000, reason: "Name?" },
        ];
        const agent = { session: "seat", provider: "claude", hands };
        store.board.update({ columns: ["TODO"], tickets: [{ id: "t", key: "T-1", column: "TODO", title: "Labels", agent }] });
        render(html`<${Chat} store=${store} entry=${entry} agent=${agent} /><${ProposalSheet} store=${store} />`, document.querySelector("main"));
      };
      store.emit = () => window.show();
      const link = document.createElement("link");
      link.rel = "stylesheet";
      link.href = "/style.css";
      document.head.append(link);
      window.show();
    });
    const setup = page.locator('.chat-hand[data-hand="p1"]');
    const plain = page.locator('.chat-hand[data-hand="h2"]');
    // Read as the hand is drawn, so the row says how many changes it holds.
    await page.waitForFunction(() => document.querySelector('.chat-hand[data-hand="p1"]')?.textContent.includes("3 changes"));
    assert.equal(await setup.getByRole("button", { name: /lower/i }).count(), 0, "a proposal is never lowered here");
    assert.equal(await plain.getByRole("button", { name: /lower/i }).count(), 1, "a plain hand keeps its Lower");
    assert.match(await setup.innerText(), /Nothing changes until you approve it on the board\./);
    await setup.getByRole("button", { name: "See the changes" }).tap();
    const dialog = page.locator("#proposal-sheet[open]");
    await dialog.waitFor();
    const text = await dialog.innerText();
    for (const words of ["Set up a QA lane before DONE", "claude · 3 changes · nothing applied", "New column QA",
      "acts by itself", "Board CROWN.md", "crown rules", "off → on", "skipped on the board", "Apply or reject it on the board."])
      assert.ok(text.includes(words), `${words}\n${text}`);
    const buttons = await dialog.locator("button").evaluateAll((nodes) => nodes.map((n) => n.getAttribute("aria-label") || n.textContent.trim()));
    assert.deepEqual(buttons, ["Close"], "the sheet's only button is ✕ (E28)");
    // The diff's marks are cells of their own: a wrapped text never sits under `+`.
    await dialog.locator("summary", { hasText: "Board CROWN.md" }).click();
    const marks = await dialog.locator(".proposal-diff-mark").allTextContents();
    assert.deepEqual(marks, ["@@", "-", "+"]);
    const texts = await dialog.locator(".proposal-diff-text").allTextContents();
    assert.ok(texts.every((t) => !/^[+-] /.test(t) || t.startsWith("- ")), texts.join("|"));
    const [markBox, textBox] = await Promise.all([
      dialog.locator(".proposal-diff-mark").nth(2).boundingBox(),
      dialog.locator(".proposal-diff-text").nth(2).boundingBox(),
    ]);
    assert.ok(textBox.x > markBox.x + markBox.width, "the text starts right of its mark");
    const sent = await page.evaluate(() => window.requests.filter((r) => r.op === "proposal"));
    assert.ok(sent.length >= 2, "read as drawn, and again as opened");
    assert.deepEqual(sent.at(-1), { op: "proposal", ticket: "t", hand: "p1" });
    assert.ok(!(await page.evaluate(() => window.requests.some((r) => r.op !== "proposal"))), "nothing but reads was sent");
    await dialog.getByRole("button", { name: "Close" }).tap();
    await page.waitForFunction(() => !document.querySelector("#proposal-sheet[open]"));
    // A closed proposal is an ordinary quiet row: no way into a sheet.
    await page.evaluate(() => window.show(true));
    assert.equal(await setup.getByRole("button").count(), 0);
    assert.doesNotMatch(await setup.innerText(), /Nothing changes until/);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
  }
});
