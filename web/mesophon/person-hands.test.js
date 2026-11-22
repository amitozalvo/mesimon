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
