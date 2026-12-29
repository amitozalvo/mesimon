import assert from "node:assert/strict";
import { test } from "node:test";
import { withHand } from "./transcript.js";

const call = (at, ms, text) => [
  { at, ms, kind: "tool", text: "raise_hand" },
  { at, ms, kind: "reply", text },
];
const hand = (id, ms, reason) => ({ id, ms, reason });
const projected = (rows, hands) => withHand(rows, hands)
  .filter((r) => r.kind === "hand").map((r) => [r.at, r.id, r.text, r.up]);

test("a replay before a newer exact match cannot take the newer hand on the phone", () => {
  const rows = [...call(0, 1000, "Name?"), ...call(20, 1600, "Name?"), ...call(40, 1700, "Name?")];
  const first = { ...hand("a", 1000, "Name?"), closed_by: "asker", closed_ms: 1650 };
  const reopened = hand("b", 1700, "Revised name?");
  assert.deepEqual(projected(rows, [first, reopened]), [
    [0, "a", "Name?", false], [20, undefined, "Name?", false], [40, "b", "Revised name?", true],
  ]);
});

test("two board-only hands before the phone's first record stay oldest first", () => {
  const rows = [{ at: 0, ms: 2000, kind: "prompt", text: "Next" }];
  const hands = [hand("a", 1000, "One?"), hand("b", 1100, "Two?")];
  assert.deepEqual(withHand(rows, hands).map((r) => r.text), ["One?", "Two?", "Next"]);
});

test("phone pairs the nearest candidate even when it is second and has new words", () => {
  const hands = [hand("a", 1000, "First?"), hand("b", 1400, "Changed?")];
  const shown = withHand(call(10, 1399, "Original?"), hands).filter((r) => r.kind === "hand");
  assert.deepEqual(shown.map((r) => [r.id, r.text, Boolean(r.board)]), [
    ["a", "First?", true], ["b", "Changed?", false],
  ]);
});

test("the phone places a board hand after an undated prompt and matches an undated call by words", () => {
  const prompt = { at: 0, kind: "prompt", text: "Start" };
  assert.deepEqual(withHand([prompt], [hand("a", 2000, "Open?")]).map((r) => r.text), ["Start", "Open?"]);
  assert.deepEqual(projected(call(30, null, "Same   words?"), [hand("a", 2000, "Same words?")]),
    [[30, "a", "Same words?", true]]);
});

test("a constant recording clock offset preserves withdrawal and re-raise order on the phone", () => {
  const rows = [...call(0, 100, "Name?"), ...call(20, 250, "Name?")];
  const old = { ...hand("a", 240, "Name?"), closed_by: "asker", closed_ms: 310 };
  assert.deepEqual(projected(rows, [old, hand("b", 390, "Name?")]), [
    [0, "a", "Name?", false], [20, "b", "Name?", true],
  ]);
});

test("a long crown-routed hand is its call's whole words, once, on the phone", () => {
  const whole = `${"word ".repeat(120)}and the end`;
  const mark = { ms: 1000, reason: `${whole.slice(0, 397).trimEnd()}…` };
  assert.deepEqual(projected(call(0, 1000, whole), mark), [[0, undefined, whole, true]]);
  const spaced = `${"a  b  c   ".repeat(60)}end`;
  const cut = { ms: 1000, reason: `${spaced.slice(0, 397).trimEnd()}…` };
  assert.deepEqual(projected(call(0, 1000, spaced), cut), [[0, undefined, spaced, true]]);
  const other = projected(call(0, 1000, `Another ${whole}`), mark);
  assert.equal(other.length, 2);
});
