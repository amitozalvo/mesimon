import assert from "node:assert/strict";
import { test } from "node:test";
import { withHand } from "./transcript.js";

const question = { id: "h1", ms: 1000, reason: "Which date?" };
const reply = (ms, text) => ({ at: 1, ms, kind: "reply", text });

for (const [name, rows, expected] of [
  ["empty transcript", [], ["Which date?"]],
  ["first message follows the hand", [reply(3000, "Done")], ["Which date?", "Done"]],
  ["later message in the same second", [reply(1500, "Done")], ["Which date?", "Done"]],
]) {
  test(`a board-only hand keeps its place with ${name}`, () => {
    assert.deepEqual(withHand(rows, [question]).map((row) => row.text), expected);
  });
}

test("the recorded call and the board hand straddling a second boundary make one row", () => {
  const rows = [
    { at: 1, ms: 1999, kind: "tool", text: "raise_hand" },
    reply(1999, "Which date?"),
  ];
  const hands = withHand(rows, [{ ...question, ms: 2000 }]).filter((row) => row.kind === "hand");
  assert.deepEqual(hands.map((row) => [row.id, row.text, row.up]), [["h1", "Which date?", true]]);
});
