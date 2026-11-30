// The agent's conversation, read from its transcript file a page at a time
// (T-626). The file is only appended to, so a row's `at` (its record's byte
// offset) is its place for good: a page wholly before the tail never
// changes, and only what was written since the last ask is asked again.
import { Fragment, html, useLayoutEffect, useRef, useState } from "./html.js";
import { Icon, Tick } from "./icons.js";
import { ghostsOf, receiptTick } from "./sessions.js";
import { Linked, Markdown, tapCopy } from "./markdown.js";
import { keepAtEnd, resizeScroll } from "./viewport.js";
import { startLine } from "./lists.js";

const clock = (at) => new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

// What the page holds of one conversation: its rows oldest first, where the
// held part ends (`end`) and where the page before it does (`floor`, null at
// the file's start).
// The crown's acts on the ticket (T-1264) come whole with every page from
// a host that reads them, and replace what was held; an older host's page
// has none, and `acts` stays undefined.
export function mergePage(chat, asked, reply) {
  const rows = Array.isArray(reply.rows) ? reply.rows : [];
  const floor = Number.isInteger(reply.next_before) ? reply.next_before : null;
  const same = chat && chat.conversation === reply.conversation;
  const acts = Array.isArray(reply.acts) ? reply.acts : same ? chat.acts : undefined;
  if (asked.before != null) {
    // An earlier page joins only where the held part begins.
    if (!same || reply.end !== chat.floor) return chat;
    return { ...chat, rows: [...rows, ...chat.rows], floor, acts };
  }
  // What was written since: the rows past `from` are replaced, the rest kept.
  if (same && asked.after != null && reply.from <= chat.end)
    return { ...chat, rows: [...chat.rows.filter((r) => r.at < reply.from), ...rows], end: reply.end, acts };
  // A new conversation, or more written than one page holds: start over at
  // the tail, and earlier pages are asked again as the reader scrolls.
  return { conversation: reply.conversation, rows, end: reply.end, floor, acts };
}

// The ask for the tail: only what was written since what is held.
export const tailAsk = (chat) => (chat ? { after: chat.end, conversation: chat.conversation } : {});

// A page of what was written since, as the conversation takes it (T-1599).
// A reader scrolled up keeps the rows they are reading when more was
// written than one page holds: the tail starts over beside them
// (`pending`), is asked on from its own end, and replaces them only when
// the reader goes to the end (`promoteTail`). A new conversation is never
// held. `unread` is whether the reader has words below to go to.
export function landTail(chat, pending, asked, reply, following) {
  if (pending) {
    const next = mergePage(pending, asked, reply);
    if (next.conversation === chat?.conversation) return { chat, pending: next, unread: true };
    return { chat: next, pending: undefined, unread: !following };
  }
  const next = mergePage(chat, asked, reply);
  const restarted = !!chat && next !== chat && next.conversation === chat.conversation &&
    asked.after != null && reply.from > chat.end;
  if (restarted && !following) return { chat, pending: next, unread: true };
  return { chat: next, pending: undefined, unread: !following && !!chat && next.rows.length !== chat.rows.length };
}

// A row's key: its record's offset and its place among that record's rows,
// so a page put on top re-keys nothing below it.
// Its kind and its conversation are in it too: a key that came back as
// another kind of row (another conversation's offset, a hand whose call
// landed with an earlier page) was redrawn in place and could land below
// the rows after it.
const rowKey = (rows, i, conversation) => {
  let n = 0;
  while (i - n - 1 >= 0 && rows[i - n - 1].at === rows[i].at) n++;
  return `${conversation}|${rows[i].kind}:${rows[i].at}.${n}`;
};

// A step's line, as the host spells it (`Read src/main.rs`, `Bash(cargo
// test)`), split into the tool's name and what it was given (T-701): the
// name reads in the body face, the argument in mono.
export function stepParts(text) {
  const m = /^([A-Za-z_][\w.-]*)\s*(.*)$/s.exec(text || "");
  if (!m) return { name: "", arg: text || "" };
  let arg = m[2];
  if (arg.startsWith("(") && arg.endsWith(")")) arg = arg.slice(1, -1);
  return { name: m[1], arg };
}

// Two steps or more in a row fold to one line (T-701, from three; T-1208,
// from two) that says what they did in words: files read, edited and
// written counted once each, searches and commands by how many, any other
// tool by its name. A press unfolds them, and folds them again.
export const FOLD_FROM = 2;
const KIND = {
  Read: "read", Edit: "edit", MultiEdit: "edit", NotebookEdit: "edit", apply_patch: "edit", Write: "write",
  Grep: "search", Glob: "search", WebSearch: "search", Bash: "run", shell: "run", exec_command: "run", local_shell: "run",
};
const files = (n) => `${n} ${n === 1 ? "file" : "files"}`;
const SAID = {
  read: (n) => `read ${files(n)}`,
  edit: (n) => `edited ${files(n)}`,
  write: (n) => `wrote ${files(n)}`,
  search: (n) => (n === 1 ? "searched once" : `searched ${n} times`),
  run: (n) => `ran ${n} ${n === 1 ? "command" : "commands"}`,
};
export function foldWords(rows) {
  const seen = new Map();
  for (const row of rows) {
    const { name, arg } = stepParts(row.text);
    const kind = KIND[name] || `=${name || "step"}`;
    if (!seen.has(kind)) seen.set(kind, { n: 0, args: new Set() });
    const of = seen.get(kind);
    of.n++;
    of.args.add(arg);
  }
  const parts = [...seen].map(([kind, of]) =>
    kind[0] === "="
      ? `${of.n} ${kind.slice(1)}`
      : SAID[kind](["read", "edit", "write"].includes(kind) ? of.args.size : of.n));
  const said = parts.join(", ");
  return said ? said[0].toUpperCase() + said.slice(1) : `${rows.length} steps`;
}

// Whether a step names mesimon's `raise_hand`, as Claude Code
// (`mcp__mesimon__raise_hand`) or Codex spells it (core's `is_raise_hand`).
const isRaiseHand = (name) => name === "raise_hand" || name.endsWith("__raise_hand") || name.endsWith(".raise_hand");
const isHandReason = (rows, i) => {
  const row = rows[i], step = rows[i - 1];
  return row?.kind === "reply" && step?.kind === "tool" && step.at === row.at && isRaiseHand(stepParts(step.text).name);
};

// Intermediate thought summaries stay visible while trailing (including across
// a raised hand), and collapse once a later non-hand reply or prompt
// supersedes them (T-1536).
export function collapseThoughts(rows) {
  let cut = -1;
  for (let i = rows.length - 1; i >= 0; i--) {
    if (rows[i].kind === "prompt" || (rows[i].kind === "reply" && !isHandReason(rows, i))) {
      cut = i;
      break;
    }
  }
  if (cut < 0 || !rows.some((r, i) => i < cut && r.kind === "thought")) return rows;
  return rows.filter((r, i) => r.kind !== "thought" || i > cut);
}

// The rows grouped for drawing: a run of FOLD_FROM or more tool rows is
// one item, the rest are themselves.
export function groupRows(rows) {
  const items = [];
  let i = 0;
  while (i < rows.length) {
    if (rows[i].kind !== "tool") {
      items.push({ row: rows[i], i });
      i++;
      continue;
    }
    let j = i;
    while (j < rows.length && rows[j].kind === "tool") j++;
    if (j - i >= FOLD_FROM) items.push({ run: rows.slice(i, j), i });
    else for (let k = i; k < j; k++) items.push({ row: rows[k], i: k });
    i = j;
  }
  return items;
}

// A ticket's news among the rows (T-1245): each line after the rows the
// page held when it was said, one from another conversation (or before
// any was written) at the top. A line due above what is held waits until
// the start of the conversation is.
// `rows` stand in for the conversation's own (its rows with the hands
// placed).
export function withLines(chat, lines, rows = chat?.rows || []) {
  if (!chat || !lines?.length) return rows;
  const due = lines
    .map((line) => ({ kind: "said", line, after: line.conversation === chat.conversation ? line.after ?? Infinity : -1 }))
    .sort((a, b) => a.after - b.after || a.line.id - b.line.id);
  const out = [];
  let k = 0;
  const flush = (upTo) => {
    for (; k < due.length && due[k].after <= upTo; k++) if (out.length || chat.floor == null) out.push(due[k]);
  };
  for (const row of rows) {
    flush(row.at);
    out.push(row);
  }
  flush(Infinity);
  return out;
}

const words = (s) => (s || "").split(/\s+/).filter(Boolean).join(" ");

// The raised hands among the rows (T-1304), as the ticket page draws them
// (T-1155): a `raise_hand` call's reason (the agent's words right after the
// call, in the same record) is a hand, lowered unless the board's `hand` is
// up with its words, where the newest such is up. A hand up whose call is not
// among the rows (a Codex call from a code cell, an earlier page still to
// come) is placed by its time: after the last row dated in or before its
// second, and that row's record; last in a conversation with no clock, and
// nowhere when every row is later.
export function withHand(rows, hand) {
  if (Array.isArray(hand)) return withHands(rows, hand);
  let newest = -1;
  const out = rows.map((row, i) => {
    if (!isHandReason(rows, i)) return row;
    newest = i;
    return { ...row, kind: "hand", up: false };
  });
  if (!hand?.reason) return newest < 0 ? rows : out;
  if (newest >= 0 && words(out[newest].text) === words(hand.reason)) {
    out[newest] = { ...out[newest], up: true };
    return out;
  }
  const upTo = hand.ms + 999;
  let before = -1;
  for (let i = out.length - 1; i >= 0; i--) if (out[i].ms != null && out[i].ms <= upTo) { before = i; break; }
  if (before < 0) {
    if (!out.length || out.some((r) => r.ms != null)) return out;
    before = out.length - 1;
  }
  let at = before;
  while (at + 1 < out.length && out[at + 1].at === out[before].at) at++;
  out.splice(at + 1, 0, { at: out[before].at, kind: "hand", up: true, board: true, ms: hand.ms, text: hand.reason });
  return out;
}

// A conversation's own hands from the board (phase 1): `{id, ms, reason}`,
// with `closed_by` and `closed_ms` once closed. The recorded `raise_hand`
// calls (file order) and the hands (raise order) pair without crossing, by
// the terminal's rule (`transcript::pair_in_order` and its window): the
// most pairs, then the least total distance; a board hand from 5 s before
// its call's record to 2 min after it (the record is dated when the call
// finished streaming, the board's when it ran); an undated call by its
// words. A paired call is drawn in the board's current words at the
// board's raise time; a hand with no call is placed by its time, before the
// first row dated after it (and that row's record), last in a conversation
// with no clock. A recorded call no board row names is history, down.
const MATCH_BEFORE_MS = 5000;
const MATCH_AFTER_MS = 120000;
function withHands(rows, hands) {
  const sorted = [...hands].sort((a, b) => a.ms - b.ms || legacyFirst(a.id, b.id));
  const out = rows.map((row, i) =>
    isHandReason(rows, i) ? { ...row, kind: "hand", up: false, call: true } : row,
  );
  const calls = out.flatMap((row, i) => (row.call ? [i] : []));
  const near = (c, h) => {
    const row = out[calls[c]], hand = sorted[h];
    if (row.ms == null) return words(hand.reason) === words(row.text) ? 0 : null;
    const near = hand.ms + MATCH_BEFORE_MS >= row.ms && hand.ms <= row.ms + MATCH_AFTER_MS;
    return near ? Math.abs(hand.ms - row.ms) : null;
  };
  const taken = new Set();
  for (const [c, h] of pairInOrder(calls.length, sorted.length, near)) {
    out[calls[c]] = handRow(out[calls[c]], sorted[h]);
    // The call's step is the hand's record: it reads the board's time too.
    const step = out[calls[c] - 1];
    if (step?.kind === "tool") out[calls[c] - 1] = { ...step, ms: sorted[h].ms };
    taken.add(h);
  }
  for (const row of out) delete row.call;
  sorted.forEach((h, k) => {
    if (taken.has(k)) return;
    let at = out.findIndex((r) => r.ms != null && r.ms > h.ms);
    if (at < 0) at = out.length;
    // Back to its record's first row, never past a board row placed before.
    while (at > 0 && at < out.length && !out[at - 1].board && out[at - 1].at === out[at].at) at--;
    const record = (out[at - 1] || out[at])?.at;
    out.splice(at, 0, handRow({ at: record, board: true }, h));
  });
  return out;
}

// A migrated v7 hand (`legacy…`) predates every native one at its time;
// the rest keep the order the board minted their ids in.
const legacyFirst = (a, b) => (b.startsWith("legacy") - a.startsWith("legacy")) || (a < b ? -1 : a > b ? 1 : 0);

// Calls 0..n and hands 0..m paired without crossing: the most pairs, then
// the least total distance; on a tie the earlier hand keeps the call.
function pairInOrder(n, m, near) {
  const best = Array.from({ length: n + 1 }, () => Array.from({ length: m + 1 }, () => [0, 0]));
  const more = (a, b) => (a[0] !== b[0] ? a[0] > b[0] : a[1] > b[1]);
  for (let i = 1; i <= n; i++) for (let j = 1; j <= m; j++) {
    let b = more(best[i][j - 1], best[i - 1][j]) ? best[i][j - 1] : best[i - 1][j];
    const d = near(i - 1, j - 1);
    if (d != null) {
      const p = [best[i - 1][j - 1][0] + 1, best[i - 1][j - 1][1] - d];
      if (more(p, b)) b = p;
    }
    best[i][j] = b;
  }
  const same = (a, b) => a[0] === b[0] && a[1] === b[1];
  const out = [];
  let i = n, j = m;
  while (i > 0 && j > 0) {
    if (same(best[i][j], best[i][j - 1])) j--;
    else if (same(best[i][j], best[i - 1][j])) i--;
    else { out.push([i - 1, j - 1]); i--; j--; }
  }
  return out.reverse();
}

// ---- the hand bar (T-1598) ----------------------------------------------
// The conversation's hands as `Chat` draws them: the board's list, or the
// one hand an older host (or a crown's mark) names, as the stop `board`.
export function handSource(agent) {
  const hands = agent?.hands;
  if (hands?.length)
    return hands.map((h) => ({ id: h.id, ms: h.ms, reason: h.reason, closed_by: h.closed_by, closed_ms: h.closed_ms }));
  return agent?.hand?.reason ? [{ id: "board", ms: agent.hand.ms, reason: agent.hand.reason }] : [];
}

const byRaise = (a, b) => a.ms - b.ms || legacyFirst(a.id, b.id);

// A visit's stops: the hands open when it began and those raised since,
// raise order. A stop the board names again takes its words and its state;
// one it no longer names (a big board sends no closed hands) stays, closed:
// lowered by the person when the person's Lower was on its way.
export function nextVisit(visit, source) {
  if (!visit) return source.filter((h) => !h.closed_by).sort(byRaise);
  const named = new Map(source.map((h) => [h.id, h]));
  const out = visit.map((v) => {
    const now = named.get(v.id);
    if (now) return { ...now, lowering: !now.closed_by && !!v.lowering };
    return v.closed_by ? v : { ...v, closed_by: v.lowering ? "person" : "closed", closed_ms: v.closed_ms ?? null, lowering: false };
  });
  const held = new Set(visit.map((v) => v.id));
  for (const h of source) if (!held.has(h.id) && !h.closed_by) out.push(h);
  return out.sort(byRaise);
}

// The hands `Chat` draws: the board's, and a visit's closed stops the board
// stopped sending, so a hand lowered here stays drawn while the page holds it.
export function withVisit(hands, visit) {
  const list = Array.isArray(hands) ? hands : [];
  const kept = (visit || []).filter((v) => v.id !== "board" && v.closed_by && !list.some((h) => h.id === v.id));
  if (!kept.length) return hands;
  return [...list, ...kept.map(({ lowering, ...h }) => h)];
}

// Where the newest open stop is, else the newest: a visit's first selection.
export function newestOpen(stops) {
  for (let i = stops.length - 1; i >= 0; i--) if (!stops[i].closed_by) return i;
  return stops.length - 1;
}

// The chip's walk: the selected hand first, then each older one, and from
// the oldest round to the newest.
export const walkFrom = (at, n, shown) => (!shown ? at : at === 0 ? n - 1 : at - 1);

// Where a jump puts the conversation (T-1598): null when the row is wholly
// in the box already (8 px in from each edge, and clear of Jump to latest
// while it shows). Otherwise a row that fits is centred in the room above
// the pill, and a taller one has its head 12 px from the top. `row.top` is
// the row's top against the box's, `max` the furthest the box scrolls.
export const PILL_CUT = 56;
export function revealTop(row, height, scrollTop, max, pillShown) {
  const lo = 8;
  if (row.top >= lo && row.top + row.height <= height - 8 - (pillShown ? PILL_CUT : 0)) return null;
  const usable = height - 8 - PILL_CUT - lo;
  const want = row.height <= usable - 24 ? row.top - (lo + (usable - row.height) / 2) : row.top - 12;
  return Math.round(Math.max(0, Math.min(max, scrollTop + want)));
}

// Brings a hand's row into the conversation's box: the transcript pane's own
// scroller first, when it scrolls, so the conversation is wholly in view;
// then the row, found by its id as data, never as a selector.
export function revealHand(node, id, pillShown) {
  if (!node) return null;
  const outer = node.closest?.(".detail-scroll");
  if (outer && outer.scrollHeight > outer.clientHeight) outer.scrollTop = outer.scrollHeight;
  const row = [...node.querySelectorAll("[data-hand]")].find((el) => el.dataset.hand === id);
  if (!row) return null;
  const box = node.getBoundingClientRect(), r = row.getBoundingClientRect();
  const top = revealTop({ top: r.top - box.top, height: r.height }, node.clientHeight, node.scrollTop,
    node.scrollHeight - node.clientHeight, pillShown);
  if (top == null) return { row, top: null };
  node.scrollTop = top;
  return { row, top: node.scrollTop };
}

const handRow = (row, h) => ({
  ...row, kind: "hand", id: h.id, ms: h.ms, text: h.reason, up: !h.closed_by,
  closedBy: h.closed_by, closedMs: h.closed_ms,
});

// How long before an act a prompt it carried may be dated: the act's time
// is the host's clock, the row's the transcript's (T-1162's slack).
export const ACT_SLACK_MS = 5000;

// Where words separate, as Rust's `split_whitespace` reads them (Unicode
// White_Space): JS's `\s` also takes U+FEFF and leaves out U+0085.
const SPACE = /[\t\n\v\f\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+/;
const MASK = 0xffffffffffffffffn;
const utf8 = new TextEncoder();

// Words' key, as the host keys the words an act carried (core's
// `crownact::words_key`, T-1309): FNV-1a over the words joined by one
// space, sixteen hex digits.
// A prompt row's key is read once for its life: a row the page keeps is
// the same object, and its words never change.
const KEYS = new WeakMap();
const keyOf = (row) => {
  if (!KEYS.has(row)) KEYS.set(row, wordsKey(row.text));
  return KEYS.get(row);
};
export function wordsKey(text) {
  let h = 0xcbf29ce484222325n;
  for (const b of utf8.encode((text || "").split(SPACE).filter(Boolean).join(" ")))
    h = ((h ^ BigInt(b)) * 0x100000001b3n) & MASK;
  return h.toString(16).padStart(16, "0");
}

// The crown's acts among the rows (T-1264), placed as the ticket page places
// them (T-1162): each before the first row dated after it, one that carried
// words before the first prompt dated at or after it, one dated after every
// row at the end. One dated before what is held waits until the start of
// the conversation is.
// Words whose key the host sent (T-1309) mark the prompt that holds them,
// the first not yet marked and not dated before the act less the slack:
// that prompt is the crown's, or another board's crown's, not the person's.
export function withActs(chat, rows) {
  const acts = chat?.acts;
  if (!acts?.length) return rows;
  // Each row's time: its own, else the one before it's. A news line keeps
  // its place among the rows and dates nothing.
  let last = -Infinity;
  const times = rows.map((r) => (r.kind === "said" ? last : (last = r.ms ?? last)));
  const first = times.find((t) => t > -Infinity);
  const marks = new Map();
  const at = [];
  acts.forEach((act, n) => {
    if (act.words && !(chat.floor != null && !(first <= act.ms + ACT_SLACK_MS))) {
      const j = rows.findIndex((r, i) => r.kind === "prompt" && !marks.has(i)
        && (r.ms == null || r.ms + ACT_SLACK_MS >= act.ms) && keyOf(r) === act.words);
      if (j >= 0) return marks.set(j, act);
    }
    if (chat.floor != null && !(first <= act.ms)) return;
    const after = (i) => rows[i].kind !== "said" && times[i] > act.ms;
    const prompt = (i) => rows[i].kind === "prompt" && times[i] + ACT_SLACK_MS >= act.ms;
    let i = act.prompt ? rows.findIndex((_, i) => prompt(i)) : -1;
    if (i < 0) i = rows.findIndex((_, i) => after(i));
    at.push({ i: i < 0 ? rows.length : i, item: { kind: "act", act, n } });
  });
  if (!at.length && !marks.size) return rows;
  at.sort((a, b) => a.i - b.i || a.item.n - b.item.n);
  const out = [];
  let k = 0;
  rows.forEach((row, i) => {
    for (; k < at.length && at[k].i === i; k++) out.push(at[k].item);
    out.push(marks.has(i) ? { ...row, crown: marks.get(i) } : row);
  });
  for (; k < at.length; k++) out.push(at[k].item);
  return out;
}

// What the crown did, in the crown's ink (T-1264): the ticket page's row,
// its mark, its sentence and its time, then the crown's own words where it
// answered, and what started its turn on a quiet line.
const capital = (s) => (s ? s[0].toUpperCase() + s.slice(1) : s);
const Stamp = ({ ms }) => html`<time datetime=${new Date(ms).toISOString()}>${clock(ms)}</time>`;
// An act's head, as its row and the words it carried both draw it.
const ActHead = ({ act, ms, cls }) =>
  html`<p class=${cls} dir="auto"><${Icon} name=${act.road ? "zap" : "crown"} size=${13} width=${2.2} /><span>${capital(act.text)}</span><${Stamp} ms=${ms} /></p>`;
function Act({ act, rk }) {
  return html`<div class=${`chat-row chat-act${act.road ? " chat-act-road" : ""}`} data-row-key=${rk}>
    <${ActHead} act=${act} ms=${act.ms} />
    ${act.body && html`<p class="chat-act-body" dir="auto">${act.body}</p>`}
    ${act.cause && html`<p class="chat-act-cause" dir="auto">${capital(act.cause)}</p>`}
  </div>`;
}

// Words mesimon carried in (T-1309), headed as the ticket page heads them
// (T-1162): who said them over the words, in the crown's ink, and off the
// person's bubble, since they are not the person's.
function Crowned({ row, rk }) {
  const act = row.crown;
  const ms = row.ms ?? act.ms;
  return html`<div class=${`chat-row chat-crowned${act.road ? " chat-crowned-road" : ""}`} data-row-key=${rk}>
    <${ActHead} act=${act} ms=${ms} cls="chat-crowned-head" />
    <p class="chat-crowned-body" dir="auto"><${Linked} text=${row.text} /></p>
    ${act.cause && html`<p class="chat-crowned-cause" dir="auto">${capital(act.cause)}</p>`}
  </div>`;
}

// One line of news: its words, its tick, its time, and a button while it
// is offered. A start's line reads off the start as it goes.
function Said({ store, line, rk }) {
  const now = line.start ? { ...line, ...startLine(line.start) } : line;
  const offered = !!line.action && Date.now() < line.until;
  return html`<p class=${`chat-row chat-said${now.err ? " chat-said-err" : ""}`} dir="auto" data-row-key=${rk}><span>${now.text}</span>${now.tick &&
    html`<${Tick} state=${now.tick} />`}<${Stamp} ms=${now.at} />${offered &&
    html`<button type="button" class="chat-said-act" onClick=${() => store.lineAction(line)}>${line.action.label}</button>`}</p>`;
}

// A raised hand (T-1304), as the ticket page draws it (T-1155): who raised
// it over the words, in the needs-you colour while it is up and quiet once
// it is down, so that colour never outlives the need.
// A hand the board names (phase 1) carries its Lower button while it is up
// and the host takes the request, and once closed says who closed it, when.
// The hand bar (T-1598) finds a row by its id (`board` for the one hand an
// older host names) and rings the one it took you to.
const CLOSED_WORDS = { person: "lowered by you", agent: "withdrawn" };
function Hand({ row, provider, store, ticket, target, rk }) {
  const lowers = row.up && row.id && ticket && store?.canEdit("lower_hand_by_id");
  const closed = row.closedBy && html`<span class="chat-hand-closed">${CLOSED_WORDS[row.closedBy] || "closed"}${row.closedMs != null &&
    html` <${Stamp} ms=${row.closedMs} />`}</span>`;
  const id = row.id || (row.up ? "board" : undefined);
  return html`<div class=${`chat-row chat-hand${row.up ? " chat-hand-up" : ""}${id && id === target ? " chat-hand-target" : ""}`}
    data-hand=${id} data-row-key=${rk} tabindex=${id ? "-1" : undefined} aria-label=${row.up ? "Raised hand, waiting on you" : "Raised hand"}>
    <p class="chat-hand-head" dir="auto"><${Icon} name="hand" size=${13} width=${2.2} /><span>${provider || "claude"} raised a hand</span>${row.ms != null &&
      html`<${Stamp} ms=${row.ms} />`}${closed}</p>
    <p class="chat-hand-body" dir="auto"><${Linked} text=${row.text} /></p>
    ${lowers && html`<button type="button" class="chat-hand-lower" disabled=${store.editWaiting(ticket, "lower_hand_by_id")}
      onClick=${() => store.lowerHand(ticket, row.id)}>Lower</button>`}
  </div>`;
}

function Step({ text }) {
  const { name, arg } = stepParts(text);
  // The space between the spans keeps the line's text one line.
  return html`<${Icon} name="terminal" size=${12} width=${2.2} />${name && html`<span class="step-name">${name}</span>${" "}`}<span class="step-arg" onClick=${tapCopy}>${arg}</span>`;
}

function Row({ row, rk }) {
  if (row.kind === "prompt" && row.crown) return html`<${Crowned} row=${row} rk=${rk} />`;
  if (row.kind === "prompt")
    return html`<div class="chat-row chat-prompt" data-row-key=${rk}><p dir="auto"><${Linked} text=${row.text} /></p></div>`;
  if (row.kind === "reply")
    return html`<div class="chat-row chat-reply" data-row-key=${rk}><${Markdown} text=${row.text} /></div>`;
  if (row.kind === "thought")
    return html`<div class="chat-row chat-thought" data-row-key=${rk}><${Markdown} text=${row.text} /></div>`;
  if (row.kind === "tool")
    return html`<p class="chat-row chat-tool" dir="auto" data-row-key=${rk}><${Step} text=${row.text} /></p>`;
  return html`<p class="chat-row chat-notice" dir="auto" data-row-key=${rk}><span>${row.text}</span></p>`;
}

// The rows a reader has in view, top first, each with where it stands
// against the box's bottom edge (T-1599): what a render keeps in place. The
// bottom edge, as a resize keeps it (`keepAtEnd`): a render that also
// changed the box (the composer grew) places the rows as the keyboard
// does. A hand the bar pinned (T-1598) comes first, wherever it is. A row
// is a top-level child that carries its key (`data-row-key`).
const ANCHORS = 6;
export function anchorsOf(node, pin) {
  const box = node.getBoundingClientRect();
  const out = [];
  const at = (el) => ({ key: el.dataset.rowKey, edge: el.getBoundingClientRect().top - box.bottom });
  if (pin) {
    const row = [...node.children].find((el) => el.dataset.hand === pin && el.dataset.rowKey);
    if (row) out.push({ ...at(row), pin: true });
  }
  // The rows stand in order down the box: the first in view is found by
  // halves, so a long conversation reads a few rows per scroll. Only rows
  // are searched: a box with no layout (the dialog's section while it is
  // hidden) measures 0 wherever it stands.
  const kids = [...node.children].filter((el) => el.dataset.rowKey && !el.hidden);
  let lo = 0, hi = kids.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (kids[mid].getBoundingClientRect().bottom <= box.top) lo = mid + 1;
    else hi = mid;
  }
  for (let i = lo; i < kids.length && out.length <= ANCHORS; i++) {
    const el = kids[i];
    if (el.getBoundingClientRect().top >= box.bottom) break;
    out.push(at(el));
  }
  return out.length ? out : undefined;
}

// Puts the first anchor still drawn back where it stood, and says which,
// and whether the box could not scroll far enough to (`short`).
export function restoreAnchor(node, anchors) {
  const keyed = new Map();
  for (const el of node.children) if (el.dataset.rowKey) keyed.set(el.dataset.rowKey, el);
  const box = node.getBoundingClientRect();
  for (const anchor of anchors) {
    const el = keyed.get(anchor.key);
    if (!el) continue;
    const off = () => el.getBoundingClientRect().top - box.bottom - anchor.edge;
    const moved = off();
    if (Math.abs(moved) < 0.5) return { anchor, short: false };
    node.scrollTop += moved;
    return { anchor, short: Math.abs(off()) >= 1 };
  }
  return null;
}

// Newest at the bottom. Scrolling near the top asks for the page before.
// One owner places the box after each render (T-1599), first that applies:
// - opened, or shown again from `display: none` (which forgets the place):
//   the end, or the place the reader left;
// - a hand the bar pinned (T-1598) stays where it stood, else is shown again;
// - a reader scrolled up keeps the rows in view where they were, whatever
//   came or went above them (a page put on top, thoughts folded, a hand or
//   an act placed, a page drawn away);
// - a reader at the end stays at the end.
// `tail` is drawn after the rows: the dialog waiting on you (T-701).
export function Chat({ store, entry, agent, tail }) {
  const { doing, hand, hands, provider, live } = agent || {};
  // A turn under way says so from its first moment (T-1476): before the
  // transcript holds a step, the agent is thinking.
  const busy = ["starting", "working"].includes(agent?.state);
  const ticket = store.board?.tickets?.find((t) => t.id === entry?.ticket);
  const ref = useRef();
  const seen = useRef({});
  // The runs unfolded by a press, by their first row's key.
  const [open, setOpen] = useState(() => new Set());
  const chat = entry?.chat;
  const ghosts = ghostsOf(entry);
  const key = `${entry?.key}|${chat?.conversation}`;
  // The box's offset as this page last left it: a scroll to anywhere else
  // is the reader's (or the keyboard's), and moves the place kept.
  const left = useRef();
  // Where the reader is (`entry.chatPlace`, T-1599): the rows in view as
  // the last placement or the reader's last scroll left them, read once
  // the page is drawn (Preact writes the page as it goes, so a render's own
  // body may see the box half changed). A place the box could not keep
  // (rows drawn away below a reader, as while the connection is checked,
  // clamp it) is kept as it was until it is reached or the reader scrolls.
  const keep = (node, pin) => {
    left.current = node.scrollTop;
    entry.chatPlace = { key, anchors: anchorsOf(node, pin?.id) };
  };
  useLayoutEffect(() => {
    const node = ref.current;
    const visible = !!node?.getClientRects().length;
    const last = seen.current;
    seen.current = { key, visible };
    if (!visible || !entry) return;
    // What the box shows now: the page as drawn away is shorter than the
    // live one, and its scroll is judged by that (`chatScrolled`).
    entry.chatAway = away;
    const following = entry.chatFollowing !== false;
    const pin = entry.handPin;
    const saved = entry.chatPlace?.key === key ? entry.chatPlace.anchors : undefined;
    let got = null;
    if (following) node.scrollTop = node.scrollHeight;
    else {
      // Opened, or shown again from `display: none`, which forgets the
      // offset: the place the reader left, then the rows they were reading.
      if (last.key !== key || !last.visible) node.scrollTop = entry.chatScroll || 0;
      if (saved) got = restoreAnchor(node, saved);
    }
    // A hand the bar took you to (T-1598) that is no longer where it stood
    // (an earlier page brought its call, and it moved there) is shown again.
    // Every move here is the pin's, not the reader's.
    let moved = false;
    if (pin) {
      const again = got?.anchor.pin ? null : revealHand(node, pin.id, true);
      moved = again?.top != null;
      pin.top = again?.top ?? node.scrollTop;
    }
    if (entry.handReveal) {
      moved = true;
      store.handRevealed(entry, revealHand(node, entry.handReveal.id, !following), entry.handReveal);
    }
    // The place is read again only where it changed: the reader's own row
    // is put back each render, so no rounding adds up across them.
    if (!moved && (got?.short || (got && got.anchor === saved[0]))) left.current = node.scrollTop;
    else keep(node, entry.handPin);
    // A page too short to scroll asks for the one before by itself.
    if (chat?.floor != null && node.scrollHeight <= node.clientHeight) store.olderSoon();
  });
  // A resize while a hand is pinned shows the hand again; else the end holds.
  useLayoutEffect(() => keepAtEnd(ref.current, () => entry?.chatFollowing !== false, () => entry?.handPin && (() => {
    const again = revealHand(ref.current, entry.handPin.id, true);
    if (again?.top != null) entry.handPin.top = again.top;
  })));
  const held = collapseThoughts(chat?.rows || []);
  // Away, the hand the board last said is not known to be up.
  const drawn = store.live ? withVisit(hands, entry?.handVisit) : null;
  const rows = withActs(chat, withLines(chat, store.linesOf(store.board?.current), withHand(held, store.live ? (drawn?.length ? drawn : hand) : null)));
  // Away (T-698), the conversation is what this page last held or the
  // shelf's newest page: earlier pages wait for the terminal.
  const away = !store.live;
  const empty = !chat
    ? entry?.chatError || (away ? "Conversation needs your terminal." : "Reading the conversation…")
    : held.length || chat.floor != null
      ? ""
      : "Nothing said yet.";
  const toggle = (key) => setOpen((was) => {
    const now = new Set(was);
    if (!now.delete(key)) now.add(key);
    return now;
  });
  return html`<div id="chat" ref=${ref} class="chat" aria-label="Conversation" tabindex="0"
      onScroll=${(e) => {
        const n = e.currentTarget;
        // A resize's scroll keeps the place: it is held against the bottom
        // edge, which the resize keeps.
        if (entry && n.scrollTop !== left.current && n.getClientRects().length && !resizeScroll(n)) keep(n, entry.handPin);
        store.chatScrolled(n);
      }}>
    ${chat?.floor != null && html`<p class="chat-edge" aria-live="polite">${away ? "Earlier parts need your terminal" : entry.chatOlder ? "Reading earlier…" : "Scroll up for earlier"}</p>`}
    ${chat && chat.floor == null && held.length > 0 && html`<p class="chat-edge">Start of the conversation</p>`}
    ${empty && html`<p class="chat-empty">${empty}</p>`}
    ${groupRows(rows).map((item) => {
      if (item.row?.kind === "said") {
        const k = `said:${item.row.line.id}`;
        return html`<${Said} key=${k} rk=${k} store=${store} line=${item.row.line} />`;
      }
      if (item.row?.kind === "act") {
        const k = `act:${item.row.act.ms}.${item.row.n}`;
        return html`<${Act} key=${k} rk=${k} act=${item.row.act} />`;
      }
      if (item.row?.board) {
        const k = `${chat?.conversation}|hand:${item.row.id || "board"}`;
        return html`<${Hand} key=${k} rk=${k} row=${item.row} provider=${provider} store=${store} ticket=${ticket} target=${entry?.handTarget} />`;
      }
      const key = rowKey(rows, item.i, chat?.conversation);
      if (item.row?.kind === "hand") return html`<${Hand} key=${key} rk=${key} row=${item.row} provider=${provider} store=${store} ticket=${ticket} target=${entry?.handTarget} />`;
      if (!item.run) return html`<${Row} key=${key} rk=${key} row=${item.row} />`;
      const shown = open.has(key);
      // The fold and its rows are one keyed item: an unkeyed one among
      // keyed siblings was placed above rows it came after (T-1354).
      return html`<${Fragment} key=${`run:${key}`}><button type="button" class="chat-row chat-run" aria-expanded=${String(shown)}
        data-row-key=${`run:${key}`} onClick=${() => toggle(key)}><${Icon} name=${shown ? "chevronDown" : "chevronRight"} size=${12} width=${2.4} /><span>${foldWords(item.run)}</span></button>
        ${shown && item.run.map((row, n) => {
          const k = rowKey(rows, item.i + n, chat?.conversation);
          return html`<${Row} key=${k} rk=${k} row=${row} />`;
        })}</${Fragment}>`;
    })}
    ${ghosts.map((ghost) => html`<div key=${`ghost:${ghost.id}`} class="chat-row chat-prompt chat-ghost" data-row-key=${`ghost:${ghost.id}`} aria-label="Sent, not yet in the conversation">
      <p dir="auto">${ghost.text}</p><${Tick} state=${receiptTick(ghost.status) || "clock"} /></div>`)}
    ${live && !away && html`<div class="chat-row chat-reply chat-live" aria-label="Writing now"><${Markdown} text=${live} /></div>`}
    ${tail}
    ${!away && (doing && doing !== "thinking"
      ? html`<p class="chat-row chat-doing" dir="auto"><span class="dot" aria-hidden="true"></span><${Step} text=${doing} /></p>`
      : (doing || busy) && html`<p class="chat-row chat-doing chat-thinking" role="status"><span class="dot" aria-hidden="true"></span><span>Thinking…</span></p>`)}
    ${away && chat && entry.chatAt && html`<p id="chat-as-of" class="chat-edge">As of ${clock(entry.chatAt)}</p>`}
  </div>`;
}
