import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { withHand } from "./transcript.js";

const call = (ms, text, at = 20) => [
  { at, kind: "tool", text: "raise_hand", ms },
  { at, kind: "reply", text, ms },
];

// These offsets describe one native conversation. Both clients read these expectations.
const epoch = 1730973600000;
const cases = JSON.parse(readFileSync(new URL("./third-read-pairs.test.json", import.meta.url)));
for (const { name, calls, hands, shown } of cases) {
  test(name, () => {
    const rows = calls.flatMap(([ms, reason], i) => call(epoch + ms, reason, i * 20));
    const board = hands.map(([id, ms, reason, closed]) => ({
      id, ms: epoch + ms, reason, closed_by: closed ? "asker" : undefined,
    }));
    const visible = withHand(rows, board).filter(r => r.kind === "hand");
    assert.deepEqual(visible.map(r => [r.id ?? null, r.text, r.up]), shown);
  });
}

test("mutation control: a migrated hand wins an equal-clock tie with a native hand", () => {
  const rows = call(1000, "Before the edit?");
  const hands = [
    { id: "01ARZ3NDEKTSV4RRFFQ69G5FAV", ms: 1000, reason: "Native?" },
    { id: "legacy_", ms: 1000, reason: "Earlier?" },
  ];
  const shown = withHand(rows, hands).filter(r => r.kind === "hand");
  assert.deepEqual(shown.map(r => [r.id, Boolean(r.board)]),
    [["legacy_", false], [hands[0].id, true]]);
});

test("mutation control: an unrelated historical call stays down beside a much later hand", () => {
  const rows = withHand(call(1000, "Historical?"), [{ id: "later", ms: 301000, reason: "Today?" }]);
  assert.deepEqual(rows.filter(r => r.kind === "hand").map(r => [r.text, r.up, Boolean(r.board)]),
    [["Historical?", false, false], ["Today?", true, true]]);
});
