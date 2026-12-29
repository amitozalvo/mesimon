// The agent's conversation, read from its transcript file a page at a time
// (T-626). The file is only appended to, so a row's `at` (its record's byte
// offset) is its place for good: a page wholly before the tail never
// changes, and only what was written since the last ask is asked again.
import { Fragment, html, useLayoutEffect, useRef, useState } from "./html.js";
import { Icon, Tick } from "./icons.js";
import { awaitingRows, dropPictures, ghostsOf, isLost, receiptTick } from "./sessions.js";
import { unconfirmed } from "./letters.js";
import { Linked, Markdown, tapCopy, copyText } from "./markdown.js";
import { onPhone, chatGeometry, chatScrollStep } from "./viewport.js";
import { startLine } from "./lists.js";
import { PlainProposal, drawsAttention, noteOver } from "./dialogs.js";
import { ANSWER_MAX_BYTES, ByteCount, answerLines, noteLimit, LineField, oneLine, overBytes } from "./fields.js";

const clock = (at) => new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

// What the page holds of one conversation: its rows oldest first, where the
// held part ends (`end`) and where the page before it does (`floor`, null at
// the file's start).
// The crown's acts on the ticket (T-1264) come whole with every page from
// a host that reads them, and replace what was held; an older host's page
// has none, and `acts` stays undefined. The person's delivered answers
// (T-1610) come and stay the same way.
export function mergePage(chat, asked, reply) {
  const rows = Array.isArray(reply.rows) ? reply.rows : [];
  const floor = Number.isInteger(reply.next_before) ? reply.next_before : null;
  const same = chat && chat.conversation === reply.conversation;
  const acts = Array.isArray(reply.acts) ? reply.acts : same ? chat.acts : undefined;
  const answers = Array.isArray(reply.answers) ? reply.answers : same ? chat.answers : undefined;
  if (asked.before != null) {
    // An earlier page joins only where the held part begins.
    if (!same || reply.end !== chat.floor) return chat;
    return { ...chat, rows: [...rows, ...chat.rows], floor, acts, answers };
  }
  // What was written since: the rows past `from` are replaced, the rest kept.
  if (same && asked.after != null && reply.from <= chat.end)
    return { ...chat, rows: [...chat.rows.filter((r) => r.at < reply.from), ...rows], end: reply.end, acts, answers };
  // A new conversation, or more written than one page holds: start over at
  // the tail, and earlier pages are asked again as the reader scrolls.
  return { conversation: reply.conversation, rows, end: reply.end, floor, acts, answers };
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

// Whether a step names mesimon's `raise_hand`, as Claude Code
// (`mcp__mesimon__raise_hand`) or Codex spells it (core's `is_raise_hand`).
const isRaiseHand = (name) => name === "raise_hand" || name.endsWith("__raise_hand") || name.endsWith(".raise_hand");

// Two steps or more in a row fold to one plain line (T-701, T-1208, T-1926)
// in one order and sentence case, with no internal tool names: files read,
// pages fetched, files edited and files written counted once each, searches,
// commands and board actions by how many, harness plumbing quiet beside real
// work, and anything else counted as steps. A press opens today's rows.
export const FOLD_FROM = 2;
const MESIMON_PREFIX = /^(?:tools\.)?(?:mcp__mesimon__|mcp_mesimon_|mesimon\.)/;
const KIND = {
  Read: "read", NotebookRead: "read", read_file: "read", view_file: "read", view_file_outline: "read", view_code_item: "read", view_image: "read",
  Grep: "search", Glob: "search", LS: "search", WebSearch: "search", LSP: "search",
  grep_search: "search", find_by_name: "search", list_dir: "search", search_web: "search", web_search: "search",
  WebFetch: "fetch", read_url_content: "fetch",
  Edit: "edit", MultiEdit: "edit", NotebookEdit: "edit", apply_patch: "edit",
  edit_file: "edit", replace_file_content: "edit", multi_replace_file_content: "edit",
  Write: "write", write_file: "write", write_to_file: "write",
  Bash: "run", Monitor: "run", shell: "run", exec_command: "run", local_shell: "run", shell_command: "run", exec: "run", run_command: "run",
  BashOutput: "runManage", KillBash: "runManage", KillShell: "runManage", write_stdin: "runManage",
  command_status: "runManage", manage_task: "runManage", send_command_input: "runManage",
  Task: "delegate", Agent: "delegate", invoke_subagent: "delegate", run_workflow: "delegate", browser_subagent: "delegate",
  spawn_agent: "delegate", collab_agent: "delegate",
  SendMessage: "delegateManage", TaskOutput: "delegateManage", TaskStop: "delegateManage",
  define_subagent: "delegateManage", manage_subagents: "delegateManage", send_message: "delegateManage", swarm: "delegateManage",
  send_input: "delegateManage", wait: "delegateManage", close_agent: "delegateManage",
  AskUserQuestion: "ask", request_user_input: "ask", ask_question: "ask",
  ToolSearch: "quiet", TodoWrite: "quiet", TaskCreate: "quiet", TaskUpdate: "quiet", TaskList: "quiet", TaskGet: "quiet",
  EnterPlanMode: "quiet", ExitPlanMode: "quiet", EnterWorktree: "quiet", ExitWorktree: "quiet",
  Skill: "quiet", SlashCommand: "quiet", Config: "quiet",
  update_steps: "quiet", update_plan: "quiet", task_boundary: "quiet", schedule: "quiet",
  list_resources: "quiet", read_resource: "quiet", list_mcp_resources: "quiet", list_mcp_resource_templates: "quiet",
  read_mcp_resource: "quiet", call_mcp_tool: "quiet",
};
const MESIMON = {
  list_board: "board",
  ask_board: "askBoard",
  get_ticket: "ticket",
  read_note: "noteRead",
  read_attachment: "attachment",
  read_shell: "shellRead",
  sample_agent: "sample",
  help: "help",
  write_note: "noteWrite", edit_note: "noteWrite",
  create_ticket: "createTicket",
  move_ticket: "updateTicket", tag_ticket: "updateTicket", rename_ticket: "updateTicket",
  set_workspace: "updateTicket", watch_ticket: "updateTicket", hold_ticket: "updateTicket",
  archive_ticket: "archiveTicket",
  merge_ticket: "mergeTicket",
  start_agent: "startAgent",
  sleep_agent: "sleepAgent",
  ask_agent: "askAgent",
  answer_agent: "answerAgent",
  deny_permission: "denyPermission",
  request_close_shell: "closeShell",
  accept_plan: "plan",
  propose_change: "propose",
  raise_hand: "hand",
  lower_hand: "lowerHand",
};
const count = (n, one, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;
const aOrCount = (n, a, one, many = `${one}s`) => (n === 1 ? `${a} ${one}` : `${n} ${many}`);
const BY_ARG = new Set(["read", "fetch", "edit", "write"]);
const SAID = {
  read: (n) => `read ${count(n, "file")}`,
  search: (n) => (n === 1 ? "searched once" : `searched ${n} times`),
  fetch: (n) => `fetched ${count(n, "page")}`,
  edit: (n) => `edited ${count(n, "file")}`,
  write: (n) => `wrote ${count(n, "file")}`,
  run: (n) => `ran ${count(n, "command")}`,
  runManage: () => "checked a command",
  board: () => "read the board",
  askBoard: (n) => `asked to message ${aOrCount(n, "a", "board")}`,
  ticket: (n) => (n === 1 ? "read the ticket" : `read ${n} tickets`),
  noteRead: (n) => `read ${aOrCount(n, "a", "note")}`,
  attachment: (n) => `read ${aOrCount(n, "an", "attachment")}`,
  shellRead: (n) => `read ${aOrCount(n, "a", "shell")}`,
  sample: (n) => `checked ${aOrCount(n, "an", "agent")}`,
  help: () => "read help",
  noteWrite: (n) => `asked to update ${aOrCount(n, "a", "note")}`,
  createTicket: (n) => `asked to file ${aOrCount(n, "a", "ticket")}`,
  updateTicket: (n) => `asked to update ${aOrCount(n, "a", "ticket")}`,
  archiveTicket: (n) => `asked to archive ${aOrCount(n, "a", "ticket")}`,
  mergeTicket: (n) => `asked to merge ${aOrCount(n, "a", "ticket")}`,
  startAgent: (n) => `asked to start ${aOrCount(n, "an", "agent")}`,
  sleepAgent: (n) => `asked to park ${aOrCount(n, "an", "agent")}`,
  askAgent: (n) => `asked to message ${aOrCount(n, "an", "agent")}`,
  answerAgent: (n) => `asked to answer ${aOrCount(n, "an", "agent")}`,
  denyPermission: (n) => `asked to deny ${aOrCount(n, "a", "permission")}`,
  closeShell: (n) => `asked to close ${aOrCount(n, "a", "shell")}`,
  plan: (n) => `asked to answer ${aOrCount(n, "a", "plan")}`,
  propose: (n) => `asked to propose ${aOrCount(n, "a", "setup change")}`,
  hand: (n) => `asked to raise ${aOrCount(n, "a", "hand")}`,
  lowerHand: (n) => `asked to lower ${aOrCount(n, "a", "hand")}`,
  delegate: (n) => `ran ${aOrCount(n, "a", "helper")}`,
  delegateManage: () => "checked a helper",
  ask: (n) => `asked ${aOrCount(n, "a", "question")}`,
  step: (n) => count(n, "step"),
};
function stepKind(name, arg) {
  if (name === "web" && /^search(?:\s|$)/.test(arg)) return "search";
  if (KIND[name]) return KIND[name];
  const boardTool = name.replace(MESIMON_PREFIX, "");
  if (MESIMON[boardTool]) return MESIMON[boardTool];
  if (isRaiseHand(name)) return "hand";
  return "step";
}
export function foldWords(rows) {
  const seen = new Map();
  for (const row of rows) {
    const { name, arg } = stepParts(row.text);
    const kind = stepKind(name, arg);
    if (kind === "quiet") continue;
    if (!seen.has(kind)) seen.set(kind, { n: 0, args: new Set() });
    const of = seen.get(kind);
    of.n++;
    of.args.add(arg);
  }
  if (seen.has("run")) seen.delete("runManage");
  if (seen.has("delegate")) seen.delete("delegateManage");
  if (!seen.size || (seen.size === 1 && seen.has("step"))) return count(rows.length, "step");
  const parts = [];
  for (const [kind, say] of Object.entries(SAID)) {
    const of = seen.get(kind);
    if (of) parts.push(say(BY_ARG.has(kind) ? of.args.size : of.n));
  }
  const said = parts.join(", ");
  return said ? said[0].toUpperCase() + said.slice(1) : count(rows.length, "step");
}
const isHandReason = (rows, i) => {
  const row = rows[i], step = rows[i - 1];
  return row?.kind === "reply" && step?.kind === "tool" && step.at === row.at && isRaiseHand(stepParts(step.text).name);
};

// An intermediate thought summary (T-1536) is never a row of the
// conversation (T-1601): the rows only ever grow. The newest one after the
// last prompt or non-hand reply (a raised hand is the same turn) is what the
// agent is thinking; the turn's words say it (T-1996, `nowWords`).
export function splitThoughts(rows) {
  let thinking = null;
  for (let i = rows.length - 1; i >= 0; i--) {
    const row = rows[i];
    if (row.kind === "thought") {
      thinking = row;
      break;
    }
    if (row.kind === "prompt" || (row.kind === "reply" && !isHandReason(rows, i))) break;
  }
  const kept = rows.some((r) => r.kind === "thought") ? rows.filter((r) => r.kind !== "thought") : rows;
  return { rows: kept, thinking };
}

// agy dates a step by its start, in whole seconds (T-1549), so its row up
// to a second before the turn's start can still be the turn's.
export const STALE_SLACK_MS = 1000;

// A message's last sentence (T-1996), the one that usually says what comes
// next: its last line that is not a code fence, its list or heading mark
// and inline emphasis taken off, from its last sentence end on. A sentence
// ends at `.`, `!`, `?` or `…` before a space, so `history.rs` is one word.
const FENCE = /^(```|~~~)/;
export function lastSentence(text) {
  const lines = String(text || "").split("\n").map((l) => l.trim()).filter((l) => l && !FENCE.test(l));
  const line = (lines.at(-1) || "").replace(/^(?:[-*+>]|\d+[.)]|#+)\s+/, "").replace(/\*\*|__|`/g, "").trim();
  const end = /[.!?…]["'”’)\]]*\s+(?=\S)/g;
  let from = 0;
  for (let m = end.exec(line); m; m = end.exec(line)) from = m.index + m[0].length;
  return line.slice(from).trim();
}

// The thought agy wrote with the call it is on (T-2009): one record holds
// both, so the thought's row and its calls' share an offset, and the call
// would hide the thought for as long as it runs. Only while the newest rows
// are that record's and one of its calls is the step running: a step whose
// rows are still on their way never borrows an older call's thought.
function stepThought(rows, doing) {
  let i = (rows?.length || 0) - 1;
  const at = rows?.[i]?.at;
  let named = false;
  for (; rows?.[i]?.kind === "tool" && rows[i].at === at; i--) named ||= rows[i].text === doing;
  return named && rows[i]?.kind === "thought" && rows[i].at === at ? rows[i] : null;
}

// What a running turn is on, in words (T-1996), for the bar above the
// field and the live line when the field hides. The newest of: words being
// written now (`live`, newer than anything the file holds: on the mod road a
// note reaches the file only once the call after it ends), the call running
// (for agy, the thought it wrote with that call), and the words the turn wrote last (a reply, a
// progress note, a thought), each as its last sentence. `null` is a turn
// with none of them: Thinking…. A raised hand's reason is the hand's, not
// words of the turn; an earlier turn's words, or any while the person's
// next ones are on their way, are not this turn's. `floor` is the newest
// row held when this turn was seen to begin, if an earlier one was seen:
// that row and those before it were an earlier turn's, unless dated at or
// after the turn's start.
export function nowWords(agent, rows, ghosts, floor) {
  const { doing, live, since, provider } = agent || {};
  const writing = live ? lastSentence(live) : "";
  if (writing) return { words: writing };
  // agy alone dates a step by its start in whole seconds (T-1549): a
  // Claude or Codex row dated before the turn began is an earlier turn's.
  const slack = provider === "agy" ? STALE_SLACK_MS : 0;
  const earlier = (row) => (row.ms != null && since != null && row.ms + slack < since) ||
    (floor != null && row.at <= floor && !(row.ms != null && since != null && row.ms >= since));
  if (doing && doing !== "thinking") {
    const why = !ghosts && provider === "agy" && stepThought(rows, doing);
    const words = why && !earlier(why) ? lastSentence(why.text) : "";
    return words ? { words } : { step: doing };
  }
  if (ghosts || !rows?.length) return null;
  // After a call the transcript still ends in its tool row. Without a
  // running label, look back across calls for dated prose from this turn.
  // Never cross a prompt or a notice, or infer a running call from history.
  let i = rows.length - 1;
  while (rows[i]?.kind === "tool") i--;
  const row = rows[i];
  if (i < rows.length - 1 && (row?.kind !== "reply" || since == null || row.ms == null || row.ms < since)) return null;
  if (!row || (row.kind !== "reply" && row.kind !== "thought") || isHandReason(rows, i)) return null;
  if (earlier(row)) return null;
  const words = lastSentence(row.text);
  return words ? { words } : null;
}

// The words being written now, as the conversation draws them under its
// rows (T-1476), or none once the newest reply drawn is the same words
// (T-2009): the transcript's page and the board's snapshot are two reads, so
// for a moment the board still says what the file already holds, and the
// reply stood there twice. The host's own rule for the handover
// (`AgentPreview::with_said`), over the rows this page draws: a reader held
// above a burst has only the live copy. Words of `LIVE_MAX_BYTES` were cut
// (a character less, at most), so they are the reply's beginning.
export const LIVE_MAX_BYTES = 1200;
export function liveWords(live, rows) {
  if (!live) return undefined;
  let i = (rows?.length || 0) - 1;
  while (rows?.[i]?.kind === "tool" || rows?.[i]?.kind === "thought") i--;
  if (rows?.[i]?.kind !== "reply" || isHandReason(rows, i)) return live;
  const now = words(live), held = words(rows[i].text);
  const cut = new TextEncoder().encode(live).length > LIVE_MAX_BYTES - 4;
  return now === held || (cut && held.startsWith(now)) ? undefined : live;
}

// The rows that say what a turn is on (T-1996): the newest tail, which a
// reader scrolled up past a burst has waiting beside the page they read
// (T-1599's held tail), so the words are current without moving the
// reader; and only rows read on this connection (`chatAt` at or after
// `liveAt`): rows from before a reconnect are as old as the drop, whatever
// the live board says, until the tail asked again lands.
export function turnRows(entry, liveAt) {
  if (!entry?.chat || (liveAt != null && !(entry.chatAt >= liveAt))) return null;
  return (entry.chatPendingTail || entry.chat).rows;
}

// What a turn is on, once for the bar and the fallback live line
// (T-1996): the same newest tail, so the two never disagree. It also marks
// where each turn was seen to begin (`turnMark`, on the conversation's
// entry): a row held then is never this turn's words, which agy's second
// of slack alone would let an earlier turn's last row be. `null` while the
// connection is down, the turn not running, or nothing is known of it.
export function turnWords(store, entry, agent) {
  if (!(store.live || store.steady) || !entry || !agent) return null;
  const busy = agent.state === "working" || agent.state === "starting";
  const was = entry.turnMark;
  if (!was || was.session !== agent.session || was.busy !== busy || (busy && was.since !== agent.since)) {
    const page = entry.chatPendingTail || entry.chat;
    const seen = was?.session === agent.session && busy && page?.rows?.length;
    entry.turnMark = { session: agent.session, since: agent.since, busy,
      floor: seen ? { conversation: page.conversation, at: page.rows.at(-1).at } : undefined };
  }
  if (!busy) return null;
  const rows = turnRows(entry, store.liveAt);
  const page = entry.chatPendingTail || entry.chat;
  const mark = entry.turnMark.floor;
  const floor = mark && mark.conversation === page?.conversation ? mark.at : undefined;
  return nowWords(agent, rows, ghostsOf(entry).length > 0, floor);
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
// A message that did not go (T-2143) stands among them, after what the page
// held when that was known. Unlike a line it holds the person's words, so it
// never waits for an earlier page, and in another conversation it is last.
export function withLines(chat, lines, rows = chat?.rows || [], failed = []) {
  const stood = failed.map((message) => ({ kind: "failed", message,
    after: chat && message.stood?.conversation === chat.conversation ? message.stood.after ?? Infinity : Infinity }));
  if (!chat) return stood.length ? [...rows, ...stood] : rows;
  if (!lines?.length && !stood.length) return rows;
  const due = [...(lines || [])
    .map((line) => ({ kind: "said", line, after: line.conversation === chat.conversation ? line.after ?? Infinity : -1 }))
    .sort((a, b) => a.after - b.after || a.line.id - b.line.id), ...stood].sort((a, b) => (a.after === b.after ? 0 : a.after - b.after));
  const out = [];
  let k = 0;
  const flush = (upTo) => {
    for (; k < due.length && due[k].after <= upTo; k++)
      if (due[k].message || out.length || chat.floor == null) out.push(due[k]);
  };
  for (const row of rows) {
    flush(row.at);
    out.push(row);
  }
  flush(Infinity);
  return out;
}

// This page's own rows among the conversation's: they carry no time.
const isNews = (row) => row.kind === "said" || row.kind === "failed";
const words = (s) => (s || "").split(/\s+/).filter(Boolean).join(" ");
// Whether a crown-routed hand's mark is that call's (`board::mark_is_of`): a
// long one keeps the call's beginning and an ellipsis, 400 bytes in all.
const markOf = (reason, text) => {
  const [mark, whole] = [words(reason), words(text)];
  return mark === whole
    || mark.endsWith("…") && new TextEncoder().encode(reason).length > 360 && whole.startsWith(mark.slice(0, -1));
};

// The raised hands among the rows (T-1304), as the ticket page draws them
// (T-1155): a `raise_hand` call's reason (the agent's words right after the
// call, in the same record) is a hand, lowered unless the board's `hand` is
// up with its words, where the newest such is up. A hand up whose call is not
// among the rows (a Codex call from a code cell, an earlier page still to
// come) is placed by its time: after the last row dated in or before its
// second, and that row's record; last in a conversation with no clock, and
// nowhere when every row is later.
export function withHand(rows, hand, kept, own) {
  if (Array.isArray(hand)) return withHands(rows, hand, kept, own);
  let newest = -1;
  const out = rows.map((row, i) => {
    if (!isHandReason(rows, i)) return row;
    newest = i;
    return { ...row, kind: "hand", up: false };
  });
  if (!hand?.reason) return newest < 0 ? rows : out;
  if (newest >= 0 && markOf(hand.reason, out[newest].text)) {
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

// A hand that waits on no one: closed, or answered and never closed (status
// `delivered` or `acknowledged`: an earlier conversation never closes it,
// T-1866). An applied setup proposal kept open for Undo or Dismiss still
// waits on the person, delivered or not.
const SETTLED = new Set(["delivered", "acknowledged"]);
export const handDone = (h) => !!h.closed_by ||
  (SETTLED.has(h.status) && !(h.can_undo_proposal || h.undo_busy || h.can_dismiss_proposal));

// A conversation's hands from the board (phase 1): `{id, ms, reason}`,
// with `closed_by` and `closed_ms` once closed. Its own (`own`, every hand
// when not given) pair with its calls; the rest (an earlier conversation's,
// another session's: the ticket page's T-1869 placement, as the board's
// ticket page draws a session's hands from every conversation and those
// whose asker is gone) are each placed by its time. The recorded `raise_hand`
// calls (file order) and the hands (raise order) pair without crossing, by
// the terminal's rule (`transcript::pair_in_order` and its window): the
// most pairs, then the least total distance; a board hand from 5 s before
// its call's record to 2 min after it (the record is dated when the call
// finished streaming, the board's when it ran); an undated call by its
// words. A paired call is drawn in the board's current words at the
// board's raise time; a hand with no call is placed by its time, before the
// first row dated after it (and that row's record), last in a conversation
// with no clock. A recorded call no board row names is history, down.
// A closed hand with no call (or one `handDone` reads as settled), raised
// more than the match window before the first held row, is left off (the
// board's T-1643 rule, T-1866): it is an earlier page's, and joins at its
// call when that page lands, or an earlier conversation's (a `/clear` keeps
// the file); with no rows held (reading, away, an error, an empty or
// thought-only page) every closed one waits.
// Before every row, a day's closed hands stood back to back as the page's
// head. An open one stays, so it can still be answered or lowered, and so
// does one `kept` names: seen up on this visit to the ticket page (the
// store's `handSeen`), it stays where it stood once lowered, as the board
// keeps a hand on its visit's list (T-1650).
const MATCH_BEFORE_MS = 5000;
const MATCH_AFTER_MS = 120000;
function withHands(rows, hands, kept, own = () => true) {
  const sorted = [...hands].sort((a, b) => a.ms - b.ms || legacyFirst(a.id, b.id));
  // Only the conversation's own hands are its calls (the board's
  // `place_person_hands`): another asker's hand never pairs with one.
  const mine = sorted.flatMap((h, k) => (own(h) ? [k] : []));
  const out = rows.map((row, i) =>
    isHandReason(rows, i) ? { ...row, kind: "hand", up: false, call: true } : row,
  );
  const calls = out.flatMap((row, i) => (row.call ? [i] : []));
  const near = (c, m) => {
    const row = out[calls[c]], hand = sorted[mine[m]];
    if (row.ms == null) return words(hand.reason) === words(row.text) ? 0 : null;
    const near = hand.ms + MATCH_BEFORE_MS >= row.ms && hand.ms <= row.ms + MATCH_AFTER_MS;
    return near ? Math.abs(hand.ms - row.ms) : null;
  };
  const taken = new Set();
  for (const [c, m] of pairInOrder(calls.length, mine.length, near)) {
    const h = mine[m];
    out[calls[c]] = handRow(out[calls[c]], sorted[h]);
    // The call's step is the hand's record: it reads the board's time too.
    const step = out[calls[c] - 1];
    if (step?.kind === "tool") out[calls[c] - 1] = { ...step, ms: sorted[h].ms };
    taken.add(h);
  }
  for (const row of out) delete row.call;
  const first = out.find((r) => r.ms != null)?.ms;
  sorted.forEach((h, k) => {
    if (taken.has(k)) return;
    // An earlier conversation's hand that waits on no one never shows, where
    // ever its clock falls (T-1858): the host names the conversation, and a
    // clock read across a `/clear` may not. The visit's memory keeps the
    // conversation's own: one answered here and then an earlier
    // conversation's never comes back.
    if (handDone(h) && h.earlier_conversation) return;
    if (handDone(h) && !(kept?.has(h.id) && own(h)) && (!rows.length || (first != null && h.ms + MATCH_BEFORE_MS < first))) return;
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
    return hands.map((h) => ({ id: h.id, ms: h.ms, reason: h.reason, closed_by: h.closed_by, closed_ms: h.closed_ms,
      setup: h.setup, revision: h.revision }));
  return agent?.hand?.reason ? [{ id: "board", ms: agent.hand.ms, reason: agent.hand.reason }] : [];
}

const byRaise = (a, b) => a.ms - b.ms || legacyFirst(a.id, b.id);

// A visit's stops: the hands open when it began and those raised since,
// raise order. An ID missing from a compact snapshot carries no closure.
export function nextVisit(visit, source) {
  if (!visit) return source.filter((h) => !h.closed_by).sort(byRaise);
  const named = new Map(source.map((h) => [h.id, h]));
  const out = visit.filter(v => v.closed_by || named.has(v.id)).map((v) => {
    const now = named.get(v.id);
    if (now) return { ...now, lowering: !now.closed_by && !!v.lowering };
    return v; // Only an explicit host closure survives a truncated projection.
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

function chatBox(node) {
  const view = globalThis.visualViewport;
  return {
    box: node.getBoundingClientRect(),
    outerBottom: node.closest?.(".detail-scroll")?.getBoundingClientRect().bottom,
    visualBottom: view ? view.offsetTop + view.height : Infinity,
    screenHeight: view?.height || globalThis.innerHeight,
    scrollHeight: node.scrollHeight, clientHeight: node.clientHeight, scrollTop: node.scrollTop,
  };
}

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
  let want = row.height <= usable - 24 ? row.top - (lo + (usable - row.height) / 2) : row.top - 12;
  // At 320×280 even the heading can cost Answer its last line. Keep the
  // question and button together when only that pair fits.
  if (row.answerBottom != null && row.answerBottom - want > height && row.answerBottom - row.questionTop <= height) {
    want = row.questionTop - (height - (row.answerBottom - row.questionTop)) / 2;
  }
  return Math.round(Math.max(0, Math.min(max, scrollTop + want)));
}

// Brings a hand's row into the conversation's box: the transcript pane's own
// scroller first, when it scrolls, so the conversation is wholly in view;
// then the row, found by its id as data, never as a selector.
export function revealHand(owner, id, pillShown) {
  const { node } = owner;
  if (!node) return null;
  const outer = node.closest?.(".detail-scroll");
  if (outer && outer.scrollHeight > outer.clientHeight) owner.move(outer.scrollHeight, outer);
  const row = [...node.querySelectorAll("[data-hand]")].find((el) => el.dataset.hand === id);
  if (!row) return null;
  const metrics = chatBox(node);
  const { usableHeight, max, top: offset } = chatGeometry(metrics);
  const r = row.getBoundingClientRect(), origin = metrics.box.top;
  const target = { top: r.top - origin, height: r.height };
  const answer = row.querySelector?.('[data-press="open"]');
  if (answer) {
    target.questionTop = row.querySelector(".chat-hand-body").getBoundingClientRect().top - origin;
    target.answerBottom = answer.getBoundingClientRect().bottom - origin;
  }
  let top = revealTop(target, usableHeight, offset, max, pillShown);
  if (phoneMedia()?.matches && row.querySelector) {
    const q = row.querySelector(".chat-hand-body");
    const first = row.querySelector('label.decision-radio:not(:has(:disabled)), textarea:not(:disabled), button:not(:disabled):not(.hand-more):not([data-press="copy-command"])');
    if (q && first) {
      const base = top ?? offset, delta = base - offset;
      const qTop = q.getBoundingClientRect().top - origin - delta;
      const fBot = first.getBoundingClientRect().bottom - origin - delta;
      if (fBot > usableHeight || qTop < 0) {
        const want = fBot - qTop + 4 <= usableHeight ? qTop - 2 : fBot - usableHeight + 2;
        const next = Math.round(Math.max(0, Math.min(max, base + want)));
        top = next === offset ? null : next;
      }
    }
  }
  if (top == null) return { row, top: null };
  owner.move(top);
  return { row, top: node.scrollTop };
}

const handRow = (row, h) => ({
  ...row, kind: "hand", id: h.id, ms: h.ms, text: h.reason, up: !h.closed_by,
  ...(h.status && { summary:h, up:h.waits }),
  closedBy: h.closed_by, closedMs: h.closed_ms, setup: !!h.setup, revision: h.revision || 0,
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
  const times = rows.map((r) => (isNews(r) ? last : (last = r.ms ?? last)));
  // Where the held page starts is its first message's time: a hand placed
  // by the board (an old one heading the page, T-1869) is not where the
  // conversation held starts.
  const first = rows.find((r) => !r.board && !isNews(r) && r.ms != null)?.ms;
  const marks = new Map();
  const at = [];
  acts.forEach((act, n) => {
    if (act.words && !(chat.floor != null && !(first <= act.ms + ACT_SLACK_MS))) {
      const j = rows.findIndex((r, i) => r.kind === "prompt" && !marks.has(i)
        && (r.ms == null || r.ms + ACT_SLACK_MS >= act.ms) && keyOf(r) === act.words);
      if (j >= 0) return marks.set(j, act);
    }
    if (chat.floor != null && !(first <= act.ms)) return;
    const after = (i) => !isNews(rows[i]) && times[i] > act.ms;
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

// Prompt and command records each yield one input row at their byte offset.
function matchesSend(receipt, row, conversation) {
  const words = receipt.wireText;
  const cleared = words === "/clear" && row.kind === "notice" && row.text === "conversation cleared";
  // The byte offset belongs to one file. The host resets it when the file changes.
  if (receipt.conversation === conversation && row.at < receipt.from) return false;
  if (row.kind === "notice") {
    // command_words joins the command name and its trimmed arguments with one space.
    return cleared || (words.startsWith("/") && row.text === words.replace(/^(\S+)\s+/, "$1 "));
  }
  return row.text === words || (words.startsWith("!") && row.text === `! ${words.slice(1).trimStart()}`);
}

// Reconcile both held pages, including a tail parked beside a reader scrolled
// up. A repeated poll or backfill may bring the same offsets in fresh objects.
// `letters` are the away letters to this agent that may have arrived: like a
// direct send nobody could account for, asked last.
export function land(entry, letters = []) {
  // A queued send's row can beat its submission receipt.
  const waiting = awaitingRows(entry);
  // One nobody could account for arrived after all if its row is here
  // (T-2143). Asked last: a second send of the same words claims its own.
  const unsure = (entry.failed || []).filter(r => r.status === "unknown" && r.conversation != null && r.from != null);
  if (!waiting.length && !unsure.length && !letters.length) return;
  const asked = [...waiting, ...unsure, ...letters];
  for (const page of [entry.chat, entry.chatPendingTail]) {
    if (!page) continue;
    for (const row of withActs(page, page.rows)) {
      if (row.crown || (row.kind !== "prompt" && row.kind !== "notice")) continue;
      const key = `${page.conversation}:${row.at}`;
      const matches = asked.filter(r => !r.landed && !r.claimed?.has(key) && matchesSend(r, row, page.conversation));
      if (!matches.length) continue;
      const [first, ...duplicates] = matches;
      first.landed = true;
      for (const m of entry.failed || [])
        if (m.behind?.includes(first) && m.stood?.conversation === page.conversation) m.stood.after = Math.max(m.stood.after ?? 0, row.at + 1);
      delete first.claimed;
      // Only competing receipts need to remember an already claimed row.
      for (const other of duplicates) (other.claimed ??= new Set()).add(key);
    }
  }
  // Nothing can refuse it now.
  for (const r of waiting) if (r.landed) dropPictures(r);
  entry.ghosts = waiting.filter(r => r !== entry.receipt && !r.landed);
  if (unsure.some(r => r.landed)) {
    for (const r of unsure) if (r.landed) dropPictures(r);
    entry.failed = entry.failed.filter(r => !r.landed || r.status !== "unknown");
  }
}

// How far a delivered answer's prompt may sit from its dispatch and still
// be it (core's `person_hand::DELIVERED_BEFORE_MS`/`_AFTER_MS`): the record
// is dated when the agent took the words.
export const ANSWER_BEFORE_MS = 5000;
export const ANSWER_AFTER_MS = 6 * 60 * 60 * 1000;

// The person's answers to a raised hand (T-1610), as the ticket page shows
// them (T-1607): the daemon composed what the agent got (the note's line,
// a question back's quote of the ask and its tail), so the prompt that holds
// those words, the first not yet claimed whose key is theirs and dated near
// their dispatch, shows the person's own words in their place. A prompt the
// crown's act already claimed stays the crown's.
export function withAnswers(chat, rows) {
  const answers = chat?.answers;
  if (!answers?.length) return rows;
  const marks = new Map();
  for (const a of answers) {
    const j = rows.findIndex((r, i) => r.kind === "prompt" && !r.crown && !marks.has(i)
      && (r.ms == null || (r.ms + ANSWER_BEFORE_MS >= a.ms && r.ms <= a.ms + ANSWER_AFTER_MS))
      && keyOf(r) === a.words);
    if (j >= 0) marks.set(j, a);
  }
  if (!marks.size) return rows;
  // Keep the question in its sent bubble through renewal. Until that prompt
  // is on this page the receipt is the only copy. Match the delivered hand
  // header (T-1868), since two hands can be asked the very same question.
  return rows.map((r, i) => {
    if (marks.has(i)) return { ...r, answer: marks.get(i) };
    const hand = r.summary;
    if (hand?.status !== "waiting" || !hand.option) return r;
    const suffix = hand.kind === "plain" ? ` hand ${hand.id}` : ` ${hand.id} · revision ${hand.revision}`;
    for (const [j, answer] of marks) {
      if (answer.text === hand.option && rows[j].text.split(/\r?\n/, 1)[0].endsWith(suffix))
        return { ...r, questionShown: true };
    }
    return r;
  });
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
    html`<button type="button" class="chat-said-act" data-acts-on=${JSON.stringify(["line", line.id])} data-press="action" onClick=${() => store.lineAction(line)}>${line.action.label}</button>`}</p>`;
}

// A message of the person's that is not in the conversation, and the one
// line under it that says how it stands (T-2143). Not sent: Try again sends
// it as it is, pictures and all, and a press on the message says why and
// offers Edit and Discard. Nobody can tell: it says that, and offers no
// second send, only its words to copy. On its way: the tick alone.
export function SentMessage({ store, entry, message, rk }) {
  const [open, setOpen] = useState(false);
  const text = html`<p dir="auto">${message.text}</p>`;
  const lost = isLost(message);
  if (!message.failed && !lost)
    return html`<div class="chat-row chat-prompt chat-ghost" data-row-key=${rk} aria-label="Sent, not yet in the conversation">
      ${text}<${Tick} state=${receiptTick(message.status) || "clock"} /></div>`;
  const unsure = lost || message.status === "unknown";
  const next = unsure ? "" : store.nextFor(entry, message);
  const act = (name, label, run, off = false) => html`<button type="button" class="message-act" data-press=${name} disabled=${off} onClick=${run}>${label}</button>`;
  const copy = async () => {
    store.say((await copyText(message.text)) ? "Copied" : "Could not copy");
    store.emit();
  };
  const edits = !unsure && next !== "copy" && store.canEditMessage(entry, message);
  const more = open && !unsure && !message.sending;
  return html`<div class="chat-row sent-message" data-row-key=${rk} data-status=${unsure ? "unknown" : "rejected"}
      data-acts-on=${JSON.stringify(["message", message.incarnation, message.id, message.status, lost])} role="group" aria-label=${unsure ? unconfirmed : "Not sent"}>
    ${unsure || message.sending
      ? html`<div class="chat-prompt">${text}</div>`
      : html`<button type="button" class="chat-prompt" data-press="message" aria-expanded=${String(open)} onClick=${() => setOpen(!open)}>${text}</button>`}
    <p class="message-line"><span class="message-state" role="status">${message.sending ? "Sending…" : unsure ? unconfirmed : "Not sent"}</span>${message.sending
      ? null
      : unsure
        ? html`${act("copy", "Copy", copy)}${act("discard", "Discard", () => store.discardMessage(message))}`
        : next === "copy"
          ? act("copy", "Copy", copy)
          : next === "edit"
            ? edits && act("edit", "Edit", () => store.editMessage(entry, message))
            : act("retry", "Try again", () => store.resendMessage(entry, message), next !== "retry")}</p>
    ${more && html`<div class="message-more">${message.why && html`<p dir="auto">${message.why}</p>`}<p class="message-line">
      ${edits && next !== "edit" && act("edit", "Edit", () => store.editMessage(entry, message))}
      ${act("discard", "Discard", () => store.discardMessage(message))}</p></div>`}
  </div>`;
}

// A raised hand (T-1304), as the ticket page draws it (T-1155): who raised
// it over the words, in the needs-you colour while it is up and quiet once
// it is down, so that colour never outlives the need.
// A hand the board names (phase 1) carries its Lower button while it is up
// and the host takes the request, and once closed says who closed it, when.
// The hand bar (T-1598) finds a row by its id (`board` for the one hand an
// older host names) and rings the one it took you to.
const CLOSED_WORDS = { answered: "answered", person: "lowered by you", agent: "withdrawn" };
const phoneMedia = () => globalThis.matchMedia?.("(max-width: 700px)");
function usePhone() {
  const [phone, setPhone] = useState(() => !!phoneMedia()?.matches);
  useLayoutEffect(() => {
    const m = phoneMedia(), sync = () => m && setPhone(m.matches);
    sync();
    m?.addEventListener("change", sync);
    return () => m?.removeEventListener("change", sync);
  }, []);
  return phone;
}

function HandCode({ command }) {
  const ref = useRef();
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    if (await copyText(command)) { setCopied(true); setTimeout(() => setCopied(false), 1500); return; }
    if (!ref.current) return;
    const r = document.createRange();
    r.selectNodeContents(ref.current);
    getSelection()?.removeAllRanges();
    getSelection()?.addRange(r);
  };
  return html`<div class="hand-code"><span ref=${ref}
    onPointerDown=${(e) => { if (e.currentTarget.scrollWidth > e.currentTarget.clientWidth) e.stopPropagation(); }}>${command}</span>
    <button type="button" data-press="copy-command" onClick=${copy}>${copied ? "Copied" : "Copy"}</button></div>`;
}

function HandBody({ why, detail }) {
  const [more, setMore] = useState(false);
  const shown = [why, more && detail].filter(Boolean).join("\n\n");
  if (!shown && !detail) return null;
  return html`${shown && html`<div class="chat-hand-det" dir="auto"><${Markdown} text=${shown} /></div>`}
    ${detail && html`<button type="button" class="hand-more" aria-expanded=${String(more)} data-press="more"
      onClick=${() => setMore((m) => !m)}><span>${more ? "Less" : "More"}</span><${Icon} name=${more ? "chevronUp" : "chevronDown"} size=${15} width=${1.8} /></button>`}`;
}

// A crown's setup proposal (T-1573 S4) is never lowered here: a phone whose
// computer takes the answer decides it in this card (T-2138); elsewhere it
// says where it is answered and opens the sheet of its changes.
function Hand({ row, provider, store, ticket, target, rk }) {
  const phone = usePhone();
  const hand = row.summary;
  const lowers = store.canLowerHand(ticket, hand);
  const proposal = (row.up || hand?.status === "waiting") && row.setup && row.id && ticket;
  const closedText = row.closedBy && !handStatus[hand?.status] && (CLOSED_WORDS[row.closedBy] || "closed");
  const closed = !phone && closedText && html`<span class="chat-hand-closed">${closedText}${row.closedMs != null &&
    html` <${Stamp} ms=${row.closedMs} />`}</span>`;
  const id = row.id || (row.up ? "board" : undefined);
  const waiting = phone && row.up ? (store.currentHands(ticket) || handSource(ticket?.agent)).filter((h) => !h.closed_by && h.waits !== false) : [];
  const pos = waiting.length > 1 && id ? waiting.findIndex((h) => h.id === id) + 1 : 0;
  const asker = hand?.asker || provider || "claude";
  return html`<div class=${`chat-row chat-hand${row.up ? " chat-hand-up" : ""}${id && id === target ? " chat-hand-target" : ""}`}
    onMouseDown=${e => {
      // Touch also sends mousedown before click. Keep focus still through
      // release, even with the keyboard down. WebKit can focus a link's
      // enclosing Markdown table and move the link out from under the tap.
      if (e.button === 0 && e.target.closest("a[href]")) e.preventDefault();
    }}
    data-hand=${id} data-acts-on=${id && ticket ? JSON.stringify(["hand", ticket.id, id, hand?.revision ?? null]) : undefined} data-row-key=${rk} tabindex=${id ? "-1" : undefined} aria-label=${row.up ? "Raised hand, waiting on you" : "Raised hand"}>
    <p class="chat-hand-head" dir="auto"><${Icon} name="hand" size=${phone ? 16 : 13} width=${phone ? 1.8 : 2.2} /><span>${asker} raised a hand${phone && row.up && (hand?.revision ?? 0) > 1 && !hand?.review ? " · renewed" : ""}</span>${pos > 0
      ? html`<span class="chat-hand-n">${pos} of ${waiting.length}</span>`
      : row.ms != null && html`<${Stamp} ms=${row.ms} />`}${closed}</p>
    <p class="chat-hand-body" dir="auto"><${Linked} text=${row.text} /></p>
    ${phone && closedText && html`<div class="hand-receipt"><span>Closed</span><p class="chat-hand-closed">${closedText}${row.closedMs != null &&
      html` · <${Stamp} ms=${row.closedMs} />`}</p></div>`}
    ${!phone && lowers && !(store.handDraft(ticket,hand)?.open && store.handActions(ticket,hand).length) && html`<button data-press="lower" type="button" class="chat-hand-lower" disabled=${!store.live || store.editWaiting(ticket, "lower_hand_by_id") || !!store.handDraft(ticket, hand)?.lowering}
      onClick=${() => store.lowerHand(ticket, hand)}>Lower</button>`}
    ${hand && html`<${Decision} store=${store} ticket=${ticket} hand=${hand} questionShown=${row.questionShown} phone=${phone} lowers=${lowers} />`}
    ${!hand && row.up && !proposal && html`<p class="hand-status">Answer on the board</p>`}
    ${proposal && html`<${SetupLines} store=${store} ticket=${ticket} row=${row} phone=${phone} />`}

  </div>`;
}

const handStatus = {
  queued:"Queued", sending:"Sending…", delivered:"Answered", acknowledged:"Acknowledged",
  delivery_unknown:"Delivery unknown", asker_unavailable:"Asker unavailable", stale:"Target changed",
  unsafe_input:"Answer held", not_sent:"Not sent", cancelled:"Cancelled", withdrawn:"Withdrawn",
};
// An up proposal's sheet is read as its hand is drawn (T-1573 S4), so the
// row can say how many changes it holds and whether it is decided here:
// every one drawn, wherever it stands (T-1869). One applied (it waits on no
// answer, only Undo or Dismiss) has no sheet to read: the host refuses it.
// A computer that comes online later (a seat's other host) reads it too.
export const proposalsToRead = (hands) => (hands || []).filter((h) => h.setup && !h.closed_by && h.waits !== false);
function useProposals(store, ticket, hands) {
  const read = proposalsToRead(hands);
  const ids = read.map((h) => `${h.id}@${h.revision || 0}`).join(",");
  const canRead = !!ticket && store.canReadProposal(ticket);
  const canDecideV1 = !!ticket && !!store.proposalDecisionConnection(ticket);
  useLayoutEffect(() => {
    if (!canRead) return;
    for (const h of read) store.loadProposal(ticket, h.id);
  }, [ids, ticket?.id, canRead, canDecideV1]);
}

// A ticket's hands with no agent to hold them (T-1869): the board's ticket
// page draws them on their own, as it does where no conversation on the
// rail holds them. With an agent, every hand is in its conversation
// (`Chat`), and nothing stands over it.
// A hand that waits on no one has no place here (T-1858, T-1866): a closed
// one, answered from here included, or one whose answer reached it.
export const boxHands = (hands) => hands.filter((h) => !handDone(h));
export function TicketHands({ store, ticket }) {
  const hands = store.currentHands(ticket) || [];
  const box = useRef();
  const visible = boxHands(hands);
  useProposals(store, ticket, visible);
  const reveal = store.entry?.handReveal;
  useLayoutEffect(() => {
    if (!reveal || !visible.some(h => h.id === reveal.id)) return;
    const el = [...box.current.children].find(el => el.dataset.hand === reveal.id);
    if (el) {
      el.scrollIntoView({ block: "nearest" });
      store.handRevealed(store.entry, { row: el, top: null }, reveal);
    }
  }, [reveal]);
  return html`<div ref=${box} class="ticket-hands">${visible
    .map(h => html`<${Hand} key=${h.id} row=${handRow({},h)} provider=${h.asker}
      store=${store} ticket=${ticket} target=${store.entry?.handTarget} />`)}</div>`;
}

// Read the editor that owns the words, even after a snapshot changes the ask.
export function handDraftContent(draft) {
  if (!draft?.detail) return;
  const mode = draft.mode === "edit" ? draft.detail.original?.kind : draft.mode;
  const note = draft.note?.trim() ? draft.note : undefined;
  if (mode === "answer" && draft.handKind === "decision") {
    if (draft.choice || note) return { ...(draft.choice && { text: draft.choice }), ...(note && { note }) };
  } else if (mode === "done") {
    if (draft.report || note) return { ...(draft.report && { text: "I’ve done it" }), ...(note && { note }) };
  } else if (draft.words?.[mode]) {
    return { text: draft.words[mode] };
  }
}

function Decision({ store, ticket, hand, questionShown, phone = false, lowers = false }) {
  const draft = store.handDraft(ticket,hand);
  const actions = store.handActions(ticket, hand);
  const can = actions.length > 0;
  const reviewStatus = ["delivery_unknown","asker_unavailable","stale","unsafe_input"].includes(hand.status);
  const review = reviewStatus || !!hand.review;
  const autoOpen = phone && can && !review && hand.kind !== "plain";
  const open = can && (draft?.open || autoOpen);
  const connected = !!store.decisionConnection(ticket);
  const receiptRow = useRef();
  useLayoutEffect(() => {
    if (!connected || !hand.receipt_omitted || !receiptRow.current) return;
    const visible = new IntersectionObserver(entries => {
      if (entries.some(entry => entry.isIntersecting)) {
        visible.disconnect();
        store.readHandReceipt(ticket, hand);
      }
    });
    visible.observe(receiptRow.current);
    return () => visible.disconnect();
  }, [connected, ticket.id, ticket.hand_board, hand.id, hand.revision, hand.status, hand.receipt_omitted]);
  const group = useRef();
  const answer = useRef();
  const writeRef = useRef();
  const noteWrapRef = useRef();
  const detail = draft?.detail;
  const current = detail?.revision === (hand.revision ?? 0) &&
    detail.review?.action === hand.review?.action && detail.review?.previous === hand.review?.previous;
  const rev = hand.revision ?? 0;
  const textWant = phone ? (hand.waits || hand.status === "waiting") : open;
  const textKey = ticket && hand?.id ? `${store.active?.pin?.board || ""}/${ticket.hand_board || ""}/${ticket.id}/${hand.id}@${rev}` : "";
  const textConn = ticket && (store.decisionConnection(ticket) || store.via?.(ticket.id));
  const textGen = textConn?.generation ?? 0;
  const textReady = !!(textWant && textKey && hand?.has_detail && store.live && textConn?.online && !textConn.nowhere && textConn.features?.includes("hand_text_v1"));
  const handTexts = (store.handTexts ||= new Map());
  useLayoutEffect(() => {
    if (!textReady) return;
    const cached = handTexts.get(textKey);
    if (cached?.done || (cached?.conn === textConn && cached?.gen === textGen)) return;
    if (handTexts.size > 128) handTexts.delete(handTexts.keys().next().value);
    handTexts.set(textKey, { conn: textConn, gen: textGen, done: false });
    const sent = textConn.request({ op: "hand_text", ticket: ticket.id, hand: hand.id, revision: rev }, (reply) => {
      if (reply?.result === "hand_text" && reply.hand === hand.id && reply.revision === rev)
        handTexts.set(textKey, { done: true, data: reply });
      else handTexts.delete(textKey);
      store.emit();
    });
    if (sent == null) handTexts.delete(textKey);
  }, [textReady, textKey, textConn, textGen]);
  const text = hand?.has_detail && textKey ? handTexts.get(textKey)?.data : undefined;
  useLayoutEffect(() => {
    if (!phone || !connected || !can || review || current) return;
    const conn = store.decisionConnection(ticket);
    const d = conn && store.handDraft(ticket, hand, true);
    const stamp = `${rev}:::${conn?.generation ?? 0}`;
    if (!d || (d.loading && d.loadingStamp === stamp) || d.pending || d.error || d.autoRead === stamp || (d.open && d.detail)) return;
    d.loading = true;
    d.loadingStamp = stamp;
    d.autoRead = stamp;
    const req = (d.readSeq = (d.readSeq || 0) + 1);
    const id = conn.request({ op: "hand_detail", ticket: ticket.id, hand: hand.id }, (reply) => {
      if (d.readSeq !== req) return;
      d.loading = false;
      if (conn !== store.decisionConnection(ticket)) return;
      const now = store.liveHand?.(ticket, hand.id) || hand;
      const nowRev = now.revision ?? 0;
      if (reply.result === "hand_detail" && reply.hand === hand.id && reply.revision === rev && nowRev === rev && !reply.review) {
        if (d.detail && d.detail.revision !== rev) {
          d.previousDraft = handDraftContent(d) || d.previousDraft;
          delete d.hidePreview;
        }
        const liveActions = store.handActions(ticket, now);
        const sameRev = d.open && d.detail?.revision === rev;
        const wanted = d.nextMode || (d.open && d.mode);
        delete d.nextMode;
        Object.assign(d, { detail: reply, mode: wanted && liveActions.includes(wanted) ? wanted : liveActions[0],
          handKind: now.kind, error: "", choice: sameRev ? d.choice || "" : "", note: sameRev ? d.note || "" : "",
          noteOpen: sameRev ? !!d.noteOpen : false, words: d.open && (!d.detail || sameRev) ? d.words || {} : {}, report: false, operation: undefined });
      } else if (nowRev !== rev) {
        delete d.autoRead;
      } else {
        d.error = reply.message || "Could not read the hand.";
      }
      store.emit();
    });
    if (id == null) {
      d.loading = false;
      delete d.autoRead;
    }
  }, [phone, connected, can, review, current, ticket.id, ticket.hand_board, hand.id, rev, hand.kind]);
  useLayoutEffect(() => {
    const el = group.current;
    if (!el) return;
    if (phone) { el.classList.remove("compact", "wrapping", "measure"); return; }
    const measure = () => {
      el.classList.add("measure");
      const width = (el.clientWidth - 8) / 2;
      const short = [...el.children].every(row => row.offsetWidth <= width);
      el.classList.remove("measure");
      el.classList.toggle("compact", short && detail.options.length > 5);
      el.classList.toggle("wrapping", !short);
    };
    measure();
    (el.querySelector("input:checked") || el.querySelector("input"))?.focus({ preventScroll: true });
    const watch = new ResizeObserver(measure);
    watch.observe(el);
    document.fonts.ready.then(() => { if (el.isConnected) measure(); });
    return () => watch.disconnect();
  }, [phone, open, detail, draft?.mode]);
  const activeMode = draft?.mode || (autoOpen ? actions[0] : undefined);
  const mode = activeMode === "edit" ? detail?.original?.kind : activeMode;
  const writing = mode === "clarify" || (mode === "answer" && hand.kind !== "decision");
  const decision = mode === "answer" && hand.kind === "decision";
  const report = !phone && mode === "done" && draft?.report;
  const noteShown = phone && (!!draft?.noteOpen || !!draft?.note);
  useLayoutEffect(() => {
    if (!open || !current || !draft?.wantFocus) return;
    const { mode: wantMode, token } = draft.wantFocus;
    delete draft.wantFocus;
    if (token !== focusIntent) return;
    const el = writing && wantMode === activeMode ? writeRef.current
      : noteShown && wantMode === "note" ? noteWrapRef.current?.querySelector("textarea") : null;
    if (!el) return;
    el.focus({ preventScroll: true });
  }, [open, current, writing, noteShown, activeMode, draft?.wantFocus]);
  const ensureDraft = () => {
    const d = store.handDraft(ticket, hand, true);
    if (d && !d.mode) d.mode = actions[0];
    return d;
  };
  // An answer begun here takes the hand bar's place and holds the chat to it.
  const aim = () => {
    if (store.entry) Object.assign(store.entry, { handAt: hand.id, handTarget: hand.id, chatFollowing: false });
  };
  const change = (option) => {
    const d = ensureDraft();
    if (!d || d.choice === option) return;
    const hadChoice = !!d.choice;
    delete d.wantFocus;
    delete d.hidePreview;
    Object.assign(d, { open: true, choice: option, ...(hadChoice && { note: "" }), operation: undefined, error: "" });
    if (phone) aim();
    store.emit();
  };
  const fold = () => {
    if (!draft) return;
    if (!open) draft.hidePreview = true;
    delete draft.wantFocus;
    draft.open = false;
    draft.noteOpen = false;
    draft.error = "";
    const at = focusIntent;
    store.emit();
    requestAnimationFrame(() => { if (focusIntent === at) answer.current?.focus({ preventScroll: true }); });
  };
  const openMode = (nextMode) => {
    const d = ensureDraft();
    const target = nextMode || actions[0];
    if (d) {
      delete d.hidePreview;
      if (target === "clarify" || target === "edit" || (target === "answer" && hand.kind !== "decision"))
        d.wantFocus = claimFocus(target);
      else delete d.wantFocus;
    }
    if (phone && d && !review && (current || (d.loading && d.loadingStamp?.startsWith(`${rev}:::`)))) {
      if (d.mode !== target) d.error = "";
      if (!current && d.detail) d.nextMode = target;
      else d.mode = target;
      d.open = true;
      aim();
      store.emit();
      return;
    }
    store.openDecision(ticket, hand, target);
  };
  const openNote = () => {
    const d = ensureDraft();
    if (!d) return;
    delete d.hidePreview;
    Object.assign(d, { open: true, noteOpen: true, wantFocus: claimFocus("note") });
    aim();
    store.emit();
  };
  const backFromWrite = () => {
    if (!draft) return;
    if (!review && actions[0] && actions[0] !== activeMode) {
      draft.mode = actions[0];
      draft.error = "";
      if (hand.kind === "question") draft.wantFocus = claimFocus("answer");
      else delete draft.wantFocus;
      store.emit();
    } else fold();
  };
  const status = hand.status === "waiting" ? `Waiting for ${hand.asker}` : handStatus[hand.status];
  const label = mode === "clarify" ? `Ask ${hand.asker}` : "Your answer";
  const field = draft?.words?.[mode] || "";
  const wordsSent = field.trim() ? answerLines(field) : "";
  const wordsOver = overBytes(wordsSent, ANSWER_MAX_BYTES);
  // The note as sendDecision sends it: none when blank, else one line.
  const maxNote = noteLimit({ features: store.decisionFeatures(ticket) });
  const noteLine = oneLine(draft?.note);
  const noteSent = noteLine.trim() ? noteLine : "";
  const noteOver = overBytes(noteSent, maxNote);
  // `press`: the button's own action id, so a press that began on it still
  // acts when a connection check draws the editor anew (T-1900, app.js);
  // unique within the hand.
  const button = (name, fn, cls = "btn btn-quiet", disabled = false, press = undefined) =>
    html`<button type="button" class=${cls} disabled=${disabled || !store.live} data-press=${press} onClick=${fn}>${name}</button>`;
  const clarify = actions.includes("clarify") && mode !== "clarify" &&
    button("Clarify…", () => openMode("clarify"), "btn btn-quiet", draft?.pending, "clarify");
  const close = button("Close", fold, "btn btn-quiet decision-close", draft?.pending, "close");
  // Jump and reader scrolls can leave the field focused while releasing the hand.
  const resumeAnswer = e => {
    if (readingHand(e)) return;
    if (store.entry?.handTarget !== hand.id) store.showHand(hand.id, "answer");
  };
  const send = () => { const d = ensureDraft(); if (d) d.open = true; store.sendDecision(ticket, hand); };
  const sendDone = () => {
    const d = ensureDraft();
    if (d) Object.assign(d, { open: true, mode: "done", report: true });
    store.sendDecision(ticket, hand);
  };
  const urls = current ? [...new Set([detail.context_url, detail.resource_url])].filter(
    u => /^https?:\/\//i.test(u) && URL.canParse(u)).map(u => new URL(u)) : [];
  const held = open && current ? draft?.previousDraft : handDraftContent(draft) || draft?.previousDraft;
  const noAsker = connected && ticket.crown && !ticket.agent && hand.earlier_conversation;
  const reviewLabel = { edit: "Edit answer", resend: "Resend…", cancel: "Cancel the undelivered answer", inspect: "See the target" };
  const proposalControls = !!(hand.setup && !hand.closed_by && store.proposalDecisionConnection(ticket) &&
    store.boardAllows("proposal_decisions_v1") && (hand.can_undo_proposal || hand.undo_busy || hand.can_dismiss_proposal));
  const whyText = current ? detail.why : text?.why;
  const detailText = text?.kept !== false ? text?.detail : "";
  const cmdText = text?.command || "";
  const writeDisabled = !field.trim() || wordsOver || draft?.pending || (activeMode === "edit" && field === detail?.original?.text && !draft?.note) || draft?.error?.includes("provider command");
  const canBack = review || mode === "clarify" || (mode === "answer" && hand.kind === "step");
  const noteBlock = noteShown && html`<div ref=${noteWrapRef} class="hand-note">
    <${LineField} aria-label="Optional note" placeholder="A note with your answer (optional)"
      aria-describedby=${"note-bytes-" + hand.id} value=${draft?.note || ""} disabled=${draft?.pending}
      invalid=${noteOver} room=${noteRoom}
      onInput=${value => { const d = ensureDraft(); if (!d) return; delete d.hidePreview; d.open = true; d.note = value; d.operation = undefined; d.error = ""; store.emit(); }} />
    <${ByteCount} id=${"note-bytes-" + hand.id} text=${noteSent} max=${maxNote} /></div>`;
  const quietRow = (!noteShown || clarify || review) && html`<div class="hand-actions hand-actions-quiet">
    ${!noteShown && button("Add a note", openNote, "btn btn-quiet", draft?.pending, "note")}${clarify}${review && close}</div>`;
  const openerLabel = reviewLabel[actions[0]] || (actions[0] === "clarify" ? "Clarify…" : "Answer");
  return html`${status && html`<div class="hand-receipt" ref=${receiptRow}><span>${status}</span>
      ${hand.option && !questionShown && (hand.kind === "decision"
        ? html`<p>${phone ? "Your choice" : "Your answer"}</p><strong><${Linked} text=${hand.option} /></strong>`
        : html`<p class="hand-words" dir="auto"><${Linked} text=${hand.option} /></p>`)}
      ${hand.note && html`<p dir="auto"><${Linked} text=${hand.note} /></p>`}</div>`}
    ${hand.status === "queued" && ticket.agent?.state === "sleeping" && html`<p class="hand-status">Waiting for ${hand.asker} to resume.</p>`}
    ${phone && hand.status === "waiting" && ticket.agent?.state !== "sleeping" && html`<p class="hand-wait"><i class="hand-spin" aria-hidden="true"></i><span>Answering unlocks when ${hand.asker} renews the hand.</span></p>`}
    ${reviewStatus && !can && !proposalControls && hand.action !== "lower" && html`<p class="hand-status">Check on the board</p>`}
    ${!can && !hand.setup && hand.waits && !reviewStatus && hand.action !== "lower" && html`<p class="hand-status">
      ${noAsker ? handStatus.asker_unavailable : "Answer on the board"}</p>`}
    ${proposalControls && html`<${ProposalOutcomeActions} store=${store} ticket=${ticket} hand=${hand} />`}
    ${(open || (!draft?.hidePreview && (draft?.open || phone))) && held && html`<div class="hand-receipt">
      <span>Your draft</span>${held.text && html`<p class="hand-words" dir="auto">${held.text}</p>`}${held.note && html`<p dir="auto">${held.note}</p>`}${!open && close}</div>`}
    ${phone && !open && (lowers || can) && html`<${HandBody} why=${whyText} detail=${detailText} />`}
    ${phone && !open && (lowers || can) && html`<div class="hand-actions">
      ${lowers && html`<button type="button" class="btn chat-hand-lower" disabled=${!store.live || store.editWaiting(ticket, "lower_hand_by_id") || !!store.handDraft(ticket, hand)?.lowering}
        data-press="lower" onClick=${() => store.lowerHand(ticket, hand)}>Lower</button>`}
      ${can && html`<button type="button" class=${review ? "btn" : "btn btn-quiet"} ref=${answer} disabled=${!store.live} data-press=${actions[0] === "clarify" && !review ? "clarify" : "open"}
        onClick=${() => openMode()}>${openerLabel}</button>`}
    </div>`}
    ${!phone && can && !open && html`<button type="button" class="chat-hand-lower" ref=${answer} disabled=${!store.live} data-press="open" onClick=${() => openMode()}>${openerLabel}</button>`}
    ${open && html`<section class="decision-open hand-editor" onMouseDown=${e => {
        // Keep the keyboard and chat in place until the button receives the
        // click. A press that moved the focus onto a button (Chromium does)
        // held the editor in view (`holdEditor`) and scrolled the button
        // from under the press, so the click missed it (T-1888).
        if (e.target.closest("button, .decision-radio, .hand-actions")) e.preventDefault();
      }} onFocusIn=${resumeAnswer} onInput=${resumeAnswer} onKeyDown=${e => {
        const t = e.target;
        if (phone && t?.tagName === "TEXTAREA" && !e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey && (e.key === "Home" || e.key === "End")) {
          e.preventDefault();
          const v = t.value, pos = t.selectionEnd ?? 0;
          const at = e.key === "Home" ? v.lastIndexOf("\n", pos - 1) + 1 : (v.indexOf("\n", pos) + 1 || v.length + 1) - 1;
          t.setSelectionRange(at, at);
          return;
        }
        if (e.key !== "Escape" || draft?.pending) return;
        if (!phone) { e.preventDefault(); e.stopPropagation(); fold(); }
        else if (canBack) { e.preventDefault(); e.stopPropagation(); backFromWrite(); }
        else if (draft?.noteOpen && !draft.note) { e.preventDefault(); e.stopPropagation(); draft.noteOpen = false; store.emit(); }
      }}>
      ${phone ? current && html`<${HandBody} why=${whyText} detail=${detailText} />`
        : current && mode !== "clarify" && detail.why && (report
          ? html`<p class="hand-status">The optional note will go to ${hand.asker} with your report.</p>`
          : html`<div class="hand-status hand-why"><${Markdown} text=${detail.why} /></div>`)}
      ${!phone && current && detailText && html`<${HandBody} detail=${detailText} />`}
      ${urls.map(url => html`<div class="hand-link" key=${url.href}><a href=${url.href} target="_blank" rel="noopener noreferrer">${url.host + url.pathname}</a>
        ${button("Copy link", () => copyText(url.href))}</div>`)}
      ${current && detail.target && html`<div class="hand-status hand-forge-target">${detail.target.project} · ${capital(detail.target.action)} · Head
        <code>${detail.target.head_oid}</code>${detail.target.run && html`<span>Run ${detail.target.run} · ${detail.target.environment}</span>`}</div>`}
      ${current && cmdText && html`<${HandCode} command=${cmdText} />`}
      ${current && mode === "resend" && html`<p class="hand-status">These words may reach ${hand.asker} twice.</p>
        <div class="hand-actions">${button("Send again", send, phone ? "btn btn-pri btn-wide" : "btn btn-pri", draft?.pending, "send-again")}${button("Back", fold, phone ? "btn" : "btn btn-quiet", draft?.pending, "back")}</div>`}
      ${current && mode === "cancel" && html`<div class="hand-actions">${button("Cancel the undelivered answer", send, phone ? "btn" : "chat-hand-lower", draft?.pending, "cancel-confirm")}${close}</div>`}
      ${current && mode === "inspect" && (phone ? html`<div class="hand-actions">${close}</div>` : close)}
      ${current && activeMode === "edit" && html`<p class="hand-status">Edit these words before sending.</p>`}
      ${current && writing && (phone
        ? html`<div class="decision-confirm decision-confirm-controls hand-write">
            <textarea ref=${writeRef} rows="2" dir="auto" value=${field} disabled=${draft?.pending}
              aria-label=${label} placeholder=${mode === "clarify" ? `Ask ${hand.asker}…` : `Write ${hand.asker} an answer…`}
              aria-invalid=${String(wordsOver)} aria-describedby=${"hand-bytes-" + hand.id}
              onInput=${e => { const d = ensureDraft(); if (!d) return; delete d.hidePreview; d.open = true; (d.words ||= {})[mode] = e.currentTarget.value; d.error = ""; store.emit(); }}></textarea>
            <${ByteCount} id=${"hand-bytes-" + hand.id} text=${wordsSent} max=${ANSWER_MAX_BYTES} />
            ${mode === "clarify" && html`<p class="hand-status">${hand.asker} gets this with the ask quoted; the hand goes back to ${hand.asker}.</p>`}
            <div class="hand-actions">${button(mode === "clarify" ? "Send question" : hand.kind === "step" ? "Send reply" : "Send answer", send, canBack ? "btn btn-pri btn-wide" : "btn btn-attn btn-wide", writeDisabled, "send-words")}
              ${canBack && button("Back", backFromWrite, "btn", draft?.pending, "back")}</div>
            ${!canBack && clarify && html`<div class="hand-actions hand-actions-quiet">${clarify}</div>`}</div>`
        : html`<div class="decision-confirm decision-confirm-controls hand-write">
            <label class="field">${label}<textarea ref=${writeRef} rows="2" dir="auto" value=${field} disabled=${draft.pending}
              aria-invalid=${String(wordsOver)} aria-describedby=${"hand-bytes-" + hand.id}
              onInput=${e => { draft.words[mode] = e.currentTarget.value; draft.error = ""; store.emit(); }}></textarea></label>
            <${ByteCount} id=${"hand-bytes-" + hand.id} text=${wordsSent} max=${ANSWER_MAX_BYTES} />
            <div class="hand-actions">${button(mode === "clarify" ? "Send question" : "Send answer", send, "btn btn-pri", writeDisabled, "send-words")}
              ${clarify}${close}</div></div>`)}
      ${current && mode === "acknowledge" && (phone
        ? html`<div class="decision-confirm decision-confirm-controls hand-step-box"><div class="hand-actions">${button("Got it", send, "btn btn-attn btn-wide", draft?.pending, "acknowledge")}</div></div>
            ${(clarify || review) && html`<div class="hand-actions hand-actions-quiet">${clarify}${review && close}</div>`}`
        : html`<div class="hand-actions">${button("Got it", send, "btn btn-pri", draft.pending, "acknowledge")}${clarify}${close}</div>`)}
      ${current && mode === "done" && (phone
        ? html`<div class="decision-confirm decision-confirm-controls hand-step-box">
            ${noteBlock}
            <div class="hand-actions">${button("I’ve done it", sendDone, "btn btn-attn btn-wide", !current || draft?.pending || noteOver, "done")}
              ${actions.includes("answer") && button("Reply…", () => openMode("answer"), "btn", draft?.pending, "reply")}</div>
          </div>${quietRow}`
        : !report && html`<div class="hand-actions">${button("I’ve done it", () => {
            draft.report = true;
            store.showHand(hand.id, "answer");
          }, "chat-hand-lower", false, "report")}${actions.includes("answer") && button("Reply…", () => openMode("answer"), "btn btn-quiet", false, "reply")}${clarify}${close}</div>`)}
      ${current && decision && html`<div ref=${group} class="decision-radios" role="radiogroup" aria-label=${hand.reason}>
        ${detail.options.map(option => html`<label class="decision-radio option-pick" key=${option} aria-checked=${String(draft?.choice === option)}>
          <input type="radio" data-press=${"option:" + option} name=${"decision-" + hand.id} checked=${draft?.choice === option} aria-label=${option}
            disabled=${draft?.pending} onChange=${e => { e.currentTarget.focus({ preventScroll: true }); change(option); }} />
          <span class="option-mark" aria-hidden="true"></span><span class="option-label" dir="auto">${option}</span>
          ${detail.recommend === option && html`<small>recommended</small>`}</label>`)}
      </div>`}
      ${phone && current && decision && html`<div class="decision-confirm decision-confirm-controls hand-choice-box">
        ${noteBlock}
        <div class="hand-actions">${button("Send answer", send, "btn btn-attn btn-wide", !draft?.choice || !current || draft?.pending || noteOver, "send")}</div>
      </div>${quietRow}`}
      ${!phone && current && (decision && draft.choice || report) && html`<section class="decision-confirm" aria-label=${report ? "Confirm your report" : "Confirm your choice"}>
        <div class="decision-confirm-line"><span>${report ? "Your report" : "Your choice"}</span><strong dir="auto">${report ? "I’ve done it" : draft.choice}</strong></div>
        <div class="decision-confirm-controls"><${LineField} aria-label="Optional note" placeholder="Optional note"
          aria-describedby=${"note-bytes-" + hand.id} value=${draft.note || ""} disabled=${draft.pending}
          invalid=${noteOver} room=${noteRoom}
          onInput=${value => { draft.note = value; draft.operation = undefined; draft.error = ""; store.emit(); }} />
          <button class="btn btn-pri" type="button" disabled=${!store.live||!current||draft.pending||noteOver} data-press="send"
            onClick=${()=>store.sendDecision(ticket,hand)}>Send</button>
          <${ByteCount} id=${"note-bytes-" + hand.id} text=${noteSent} max=${maxNote} /></div>
        </section>`}
      ${current && draft?.pending && detail.target && mode !== "clarify" && html`<p class="hand-status" role="status">Checking the forge target…</p>`}
      ${(draft?.loading || draft?.error || (detail && !current)) && html`<p class="hand-status" role="status">${draft?.error || (draft?.loading ? "Reading the hand…" : "The hand changed. Open it again.")}</p>`}
      ${phone
        ? !current && !draft?.loading && (detail || draft?.error) && html`<div class="hand-actions">${button(detail ? "See the new ask" : "Try again", () => openMode(detail ? undefined : activeMode), "btn", false, detail ? "reopen" : "retry")}${(review || !autoOpen) && close}</div>`
        : (!current || decision || report) && html`<div class="hand-actions">${current && clarify}${!current && !draft?.loading && (detail || draft?.error) && button(detail ? "See the new ask" : "Try again", () => openMode(detail ? undefined : activeMode), "btn btn-quiet", false, detail ? "reopen" : "retry")}${close}</div>`}
    </section>`}`;
}

// Following a link or focusing a table to scroll it sideways leaves the
// reader in place. Only resuming the editor should bring its controls back.
function readingHand(event) {
  return event?.target.matches?.("a, .md-table");
}

let focusIntent = 0, focusTracked = false;
function claimFocus(mode) {
  if (!focusTracked && typeof window !== "undefined") {
    focusTracked = true;
    for (const ev of ["pointerdown", "mousedown", "click", "focusin", "keydown"])
      window.addEventListener(ev, () => { focusIntent++; }, true);
  }
  return { mode, token: ++focusIntent };
}

function ProposalOutcomeActions({ store, ticket, hand }) {
  const undoAvailable = !!(hand.can_undo_proposal || hand.undo_busy);
  const confirming = undoAvailable && store.isConfirmingProposalUndo(ticket, hand);
  const busy = !!hand.undo_busy || store.isProposalActionBusy(ticket, hand);
  const err = store.proposalActionError(ticket, hand);
  if (confirming) {
    return html`<div class="hand-undo-confirm">
      <p class="hand-status">Restore what this proposal wrote? Modified settings, playbooks, tiers and occupied columns stay as now.</p>
      <div class="hand-actions">
        <button data-press="undo-confirm" type="button" class="btn btn-pri" disabled=${busy}
          onClick=${() => store.undoProposal(ticket, hand)}>Confirm undo</button>
        <button data-press="undo-cancel" type="button" class="btn btn-quiet" disabled=${busy}
          onClick=${() => store.cancelProposalUndo(ticket, hand)}>Cancel</button>
      </div>
      ${err && html`<p class="compose-error" role="alert">${err}</p>`}
    </div>`;
  }
  return html`<div class="hand-actions">
    ${undoAvailable && html`<button data-press="undo-ask" type="button" class="btn" disabled=${busy || !hand.can_undo_proposal}
      onClick=${() => store.askProposalUndo(ticket, hand)}>Undo settings</button>`}
    ${hand.can_dismiss_proposal && html`<button data-press="dismiss" type="button" class="btn btn-quiet" disabled=${busy}
      onClick=${() => store.dismissProposal(ticket, hand)}>${undoAvailable ? "Dismiss (ends undo)" : "Dismiss"}</button>`}
  </div>
  ${err && html`<p class="compose-error" role="alert">${err}</p>`}`;
}

// A live setup proposal answered in its own card on a phone (T-2138): every
// line of the change, then Reject and Approve, as any other hand. A proposal
// holds twelve changes at most, so all of it is drawn and Approve answers
// what is on the card; only a long CROWN.md diff opens on the sheet. The
// draft and the sending are the sheet's.
function ProposalCard({ store, ticket, row, shown }) {
  const { open, read } = shown;
  const { sheet } = read;
  const asker = row.summary?.asker || ticket.agent?.provider || "claude";
  const maxNote = noteLimit({ features: store.proposalFeatures(ticket) });
  const field = useRef(), wants = useRef(), drawn = useRef();
  const canClarify = store.live ? store.canClarifyProposal(ticket, sheet, shown.row) : !!sheet.can_clarify;
  const clarify = open.mode === "clarify";
  const noteShown = open.noteOpen === "apply" || !!open.notes.apply;
  // Renewed, it says so until the new changes are read: nothing answers the old.
  const renewed = store.live && (shown.row.revision ?? read.revision) !== read.revision;
  const blocked = renewed ? "Reading the changes…" : store.proposalBlocked(sheet, asker) || store.proposalDiffWaiting(shown);
  const off = !store.live || !!open.pending || renewed;
  const over = noteOver(open.notes.apply, maxNote);
  const question = open.clarifyText.trim() ? answerLines(open.clarifyText) : "";
  const tooLong = overBytes(question, ANSWER_MAX_BYTES);
  const connected = !!store.proposalDecisionConnection(ticket);
  // A diff the answer cut is read whole before Approve (T-1836): once per
  // sheet read, so a refused page is not asked for again and again.
  useLayoutEffect(() => {
    if (connected) store.pageCutProposalDiffs(open);
  }, [connected, open, read.revision, sheet.digest, sheet.review_stamp]);
  useLayoutEffect(() => {
    if (!wants.current || wants.current !== focusIntent) return;
    wants.current = undefined;
    field.current?.querySelector("textarea")?.focus({ preventScroll: true });
  }, [clarify, noteShown]);
  // As an ordinary hand's note or question opens: the chat holds to it.
  const write = (change) => {
    wants.current = claimFocus("proposal").token;
    if (store.entry) Object.assign(store.entry, { handAt: row.id, handTarget: row.id, chatFollowing: false });
    change();
  };
  const back = () => {
    if (clarify) {
      open.clarifyRevision = undefined;
      store.setProposalMode("review", open);
    } else if (open.noteOpen && !open.notes.apply) {
      open.noteOpen = null;
      store.emit();
    }
  };
  const resume = e => {
    if (readingHand(e)) return;
    if (store.entry?.handTarget !== row.id) store.showHand(row.id, "answer");
  };
  const button = (name, press, onClick, cls = "btn btn-quiet", disabled = off) =>
    html`<button type="button" class=${cls} data-press=${press} disabled=${disabled} onClick=${onClick}>${name}</button>`;
  // Behind its own sheet the card holds still: they share a note, and every
  // letter written there would size the card and the chat again.
  if (store.proposalOpen === open && drawn.current) return drawn.current;
  return drawn.current = html`<section class="decision-open hand-editor proposal-card" aria-label="Setup change" aria-busy=${String(!!open.pending)}
      data-acts-on=${JSON.stringify(["proposal-card", read.revision, sheet.review_stamp])}
      onMouseDown=${(e) => { if (e.target.closest("button, .hand-actions")) e.preventDefault(); }}
      onFocusIn=${resume} onInput=${resume}
      onKeyDown=${(e) => {
        if (e.key !== "Escape" || open.pending) return;
        e.preventDefault();
        e.stopPropagation();
        back();
      }}>
    ${sheet.why && html`<p class="chat-hand-det" dir="auto">${sheet.why}</p>`}
    <${PlainProposal} store=${store} shown=${shown} sheet=${sheet} onShow=${(line) => store.openProposal(ticket, row.id, line)} />
    ${blocked && html`<p class="hand-status" role="status" dir="auto">${blocked}</p>`}
    ${open.error && html`<p class="compose-error" role="alert" dir="auto">${open.error}</p>`}
    ${clarify && canClarify ? html`<div ref=${field} class="decision-confirm decision-confirm-controls hand-write">
        <textarea rows="2" dir="auto" value=${open.clarifyText} disabled=${!!open.pending} aria-label=${`Ask ${asker}`} placeholder=${`Ask ${asker}…`}
          aria-invalid=${String(tooLong)} aria-describedby=${"proposal-ask-" + row.id}
          onInput=${(e) => store.setProposalClarify(e.currentTarget.value, open)}></textarea>
        <${ByteCount} id=${"proposal-ask-" + row.id} text=${question} max=${ANSWER_MAX_BYTES} />
        <p class="hand-status">${asker} gets this with the ask quoted; the hand goes back to ${asker}.</p>
        <div class="hand-actions">${button(open.pending ? "Sending…" : "Send question", "send-question", () => store.sendProposalClarify(open),
          "btn btn-pri btn-wide", off || !question || tooLong)}${button("Back", "clarify-back", back, "btn", !!open.pending)}</div>
      </div>`
      : html`<div class="decision-confirm decision-confirm-controls hand-choice-box">
        ${noteShown && html`<div ref=${field} class="hand-note">
          <${LineField} aria-label="Optional note" placeholder="A note with your answer (optional)" aria-describedby=${"proposal-note-" + row.id}
            value=${open.notes.apply} disabled=${!!open.pending} invalid=${over} room=${noteRoom}
            onInput=${(v) => { open.noteOpen = "apply"; store.setProposalNote("apply", v, open); }} />
          <${ByteCount} id=${"proposal-note-" + row.id} text=${oneLine(open.notes.apply).trim()} max=${maxNote} /></div>`}
        <div class="hand-actions">
          ${button(open.pending === "reject" ? "Rejecting…" : "Reject", "reject", () => store.submitProposalReject(open), "btn", off || over)}
          ${button(open.pending === "apply" ? "Approving…" : "Approve", "approve", () => store.submitProposalApply(open),
            "btn btn-attn btn-wide", off || over || !!blocked)}</div>
      </div>
      ${(!noteShown || canClarify) && html`<div class="hand-actions hand-actions-quiet">
        ${!noteShown && button("Add a note", "note", () => write(() => { open.noteOpen = "apply"; store.emit(); }), "btn btn-quiet", !!open.pending)}
        ${canClarify && button("Clarify…", "clarify", () => write(() => store.setProposalMode("clarify", open)))}</div>`}`}
  </section>`;
}

function SetupLines({ store, ticket, row, phone }) {
  const read = store.proposalOf(row.id);
  const sheet = read?.sheet;
  const count = sheet?.count;
  const can = store.canReadProposal(ticket);
  const waiting = row.summary?.status === "waiting";
  const decidable = !waiting && !!store.proposalDecisionConnection(ticket) &&
    store.boardAllows("proposal_decisions_v1") && sheet?.can_decide !== false;
  if (phone && !waiting && store.drawsProposalAnswers(ticket, sheet) && store.proposalPlain(sheet)) {
    const shown = store.proposalDrawn(store.proposalCard(ticket, row.id, true));
    if (shown) return html`<${ProposalCard} store=${store} ticket=${ticket} row=${row} shown=${shown} />`;
  }
  if (phone && !waiting && !sheet && can && store.proposalDecisionConnection(ticket)) return read?.refused
    ? html`<p class="hand-status" role="status" dir="auto">${read.refused}</p>
      <div class="hand-actions"><button type="button" class="btn" data-press="retry"
        onClick=${() => store.loadProposal(ticket, row.id, { force: true })}>Try again</button></div>`
    : html`<p class="hand-status" role="status">Reading the changes…</p>`;
  const skipped = sheet?.counts?.skipped ?? (sheet?.skipped?.length || 0);
  const head = count
    ? `${count} ${count === 1 ? "change" : "changes"} to this board's setup${decidable && skipped > 0 ? ` · ${skipped} skipped` : ""}`
    : "Changes to this board's setup";
  return html`<p class="chat-hand-setup">${head}</p>
    ${!waiting && html`<p class="chat-hand-setup">${decidable ? "Nothing changes until you approve." : "Nothing changes until you approve it on the board."}</p>`}
    <button type="button" class="chat-hand-lower chat-hand-see" disabled=${!can}
      onClick=${() => store.openProposal(ticket, row.id)}>${decidable ? "Review proposal" : can ? "See the changes" : "See it on the board"}</button>`;
}

// One tool call, one row (T-1904). Claude writes a call to its transcript
// as the call begins, and the host's live step is read from that same
// record, so the call stood twice: its row and the live row. The host names
// the row its step was read from (`doing_row`: the page's conversation, the
// record's offset, the row's place in the record) where it knows it for
// certain; nothing is guessed from words. The two are drawn as one only
// when that row is the last thing drawn before the live line: the row,
// keeping its key and its place, takes the live row's dot, and the live
// row keeps its line, empty, so nothing on the page moves as the step
// starts, changes or ends. Anything between them (a reply, a sent bubble,
// a hand, a dialog, words being written, a page waiting), a folded run, or
// no name from the host (an older one, another provider) draws both.
// The key of the row the host names, or none.
export function namedKey(named, conversation) {
  if (!named || named.conversation !== conversation || named.at == null || named.n == null) return undefined;
  return `${conversation}|tool:${named.at}.${named.n}`;
}

// A step's line; the running one (Doing) has its dot and no `>` (T-1657).
function Step({ text, mark = true }) {
  const { name, arg } = stepParts(text);
  // The space between the spans keeps the line's text one line.
  return html`${mark && html`<${Icon} name="terminal" size=${12} width=${2.2} />`}${name && html`<span class="step-name">${name}</span>${" "}`}<span class="step-arg" onClick=${tapCopy}>${arg}</span>`;
}

const StepsMark = () =>
  html`<svg class="icon chat-run-mark" width="14" height="14" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M5 7h14M5 12h10M5 17h6" /></svg>`;

function Row({ row, rk, running, inRun = false }) {
  if (row.kind === "prompt" && row.crown) return html`<${Crowned} row=${row} rk=${rk} />`;
  if (row.kind === "prompt")
    return html`<div class="chat-row chat-prompt" data-row-key=${rk}><p dir="auto"><${Linked} text=${row.answer ? row.answer.text : row.text} /></p></div>`;
  if (row.kind === "reply")
    return html`<div class="chat-row chat-reply" data-row-key=${rk}><${Markdown} text=${row.text} /></div>`;
  // The running call carries the live row's dot in its own place (T-1904).
  // Its Step stays unkeyed: the argument keeps its node as the call starts or
  // stops, so a tap across the change still copies it (T-1900).
  const toolCls = `chat-row chat-tool${inRun ? " chat-tool-in-run" : ""}`;
  if (row.kind === "tool" && running)
    return html`<p class=${`${toolCls} chat-tool-live`} dir="auto" data-row-key=${rk}><span class="dot" aria-hidden="true"></span><${Step} text=${row.text} mark=${false} /></p>`;
  if (row.kind === "tool")
    return html`<p class=${toolCls} dir="auto" data-row-key=${rk}><${Step} text=${row.text} /></p>`;
  return html`<p class="chat-row chat-notice" dir="auto" data-row-key=${rk}><span>${row.text}</span></p>`;
}

// A phone's chip already says "as of" the board's time (T-2122): a
// conversation about as fresh does not say it again; an older one does.
const saidByChip = (at, store) =>
  onPhone() && store.outSaid && Math.abs((store.board?.receivedAt || 0) - at) < 10 * 60 * 1000;

// Keep several rows in case one folds away. The pinned hand comes first.
// Their reference edge follows the keyboard but stays fixed on screen
// when the prompt, hand bar, mascot or header changes height.
const ANCHORS = 6;
// The conversation's rows stand in a box of their own inside the scroller
// (T-1601), which clips rows on their way in; a list without one is its own.
export const rowsOf = (node) => (node.querySelector?.(":scope > .chat-rows") || node).children;
export function anchorsOf(node, pin) {
  const box = node.getBoundingClientRect();
  const out = [];
  const at = (el) => ({ key: el.dataset.rowKey, edge: el.getBoundingClientRect().top - box.bottom });
  const active = typeof document !== "undefined" && document.activeElement;
  const focused = active && node.contains?.(active) ? active.closest?.(".decision-open")?.closest?.("[data-hand]")?.dataset.hand : undefined;
  const pinId = focused || pin;
  if (pinId) {
    const row = [...rowsOf(node)].find((el) => el.dataset.hand === pinId && el.dataset.rowKey);
    if (row) out.push({ ...at(row), pin: pinId === pin });
  }
  // The rows stand in order down the box: the first in view is found by
  // halves, so a long conversation reads a few rows per scroll. Only rows
  // are searched: a box with no layout (the dialog's section while it is
  // hidden) measures 0 wherever it stands.
  const kids = [...rowsOf(node)].filter((el) => el.dataset.rowKey && !el.hidden);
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
export function restoreAnchor(owner, anchors, edge) {
  const { node } = owner;
  const keyed = new Map();
  for (const el of rowsOf(node)) if (el.dataset.rowKey) keyed.set(el.dataset.rowKey, el);
  for (const anchor of anchors) {
    const el = keyed.get(anchor.key);
    if (!el) continue;
    const off = () => el.getBoundingClientRect().top - edge - anchor.edge;
    const moved = off();
    if (Math.abs(moved) < 0.5) return { anchor, short: false };
    // WebKit truncates a fractional target. Round once so a 575.75 px
    // prepend settles within half a pixel on both engines.
    owner.move(Math.round(node.scrollTop + moved));
    return { anchor, short: Math.abs(off()) >= 1 };
  }
  return null;
}

// ---- how new words arrive (T-1601) ----------------------------------------
// Rows that land under a reader who follows the end come in line by line: the
// box is placed at its end at once, as before, and then the rows step there
// from where they stood, a line a step, while the new ones are uncovered top
// to bottom. A step is `LINE_MS`; there are never more than `MAX_STEPS`, so the
// last line is in place within 420 ms however much came, several lines to a
// step when more came than that. The rows travel inside `.chat-rows`, which
// clips them and does not scroll: the scroller's height, its offset and its
// scroll events are the ones a still page has, so the reader stays a follower
// (T-1599's `chatScrolled`). Nothing writes a `style` attribute: the motion is
// the Web Animations API's, with no fill.
export const LINE_MS = 35;
export const MAX_STEPS = 12;
const LINE_PX = 22;
const ARRIVE = "arrive";

// How a landing of `newH` px of rows that moved the box `moved` px plays:
// `null` for none.
export function arrivalPlan(moved, newH, height) {
  const span = Math.max(moved, Math.min(newH, height));
  if (!(span > 0)) return null;
  const steps = Math.max(1, Math.min(MAX_STEPS, Math.ceil(span / LINE_PX)));
  return { steps, ms: steps * LINE_MS };
}

const motion = () =>
  typeof Element !== "undefined" && typeof Element.prototype.animate === "function" &&
  !globalThis.matchMedia?.("(prefers-reduced-motion: reduce)").matches;

// Rows still on their way are where they are going: before anything reads a
// row's place, and on the reader's own touch.
export function landArrivals(node) {
  for (const a of node?.getAnimations?.({ subtree: true }) || []) if (a.id === ARRIVE) a.finish();
}

function arrive(node, box, fresh, moved) {
  const newH = fresh.reduce((h, el) => h + el.offsetHeight, 0);
  const plan = arrivalPlan(moved, newH, node.clientHeight);
  if (!plan) return;
  const timing = { duration: plan.ms, easing: `steps(${plan.steps}, jump-start)`, fill: "none", id: ARRIVE };
  if (moved > 0)
    for (const el of box.children) el.animate([{ transform: `translateY(${moved}px)` }, { transform: "none" }], timing);
  if (!newH) return;
  const hid = "inset(0 0 100% 0)", shown = "inset(0 0 0 0)";
  let above = 0;
  for (const el of fresh) {
    const a = above / newH, b = (above + el.offsetHeight) / newH;
    above += el.offsetHeight;
    el.animate([
      { clipPath: hid, offset: 0 }, { clipPath: hid, offset: a },
      { clipPath: shown, offset: Math.max(a, b) }, { clipPath: shown, offset: 1 },
    ], timing);
  }
}

// Words that change in place (T-1601): the new words come up over the old
// ones as those go, never a blank between them. The old words are drawn by
// the element's `::after` from `data-was`, out of its text: a reader copying
// it, a test reading it and a screen reader have the new words alone. The
// element is drawn again under a new key at each change, so the crossfade
// starts over. `scope` is the conversation the words belong to: words of
// another ticket's or another session's conversation never cross over
// from this one's (the page keeps `Chat` mounted across both).
function useSwap(text, scope) {
  const seen = useRef({ scope, text, was: undefined, n: 0 });
  if (seen.current.scope !== scope) seen.current = { scope, text, was: undefined, n: 0 };
  else if (seen.current.text !== text) seen.current = { scope, text, was: seen.current.text, n: seen.current.n + 1 };
  return seen.current;
}

function Swap({ text, scope, children }) {
  const { was, n } = useSwap(text, scope);
  return html`<span key=${`${scope}|${n}`} class=${n ? "swap swapped" : "swap"} data-was=${was || undefined}><span class="swap-now">${children}</span></span>`;
}

// The step the agent is on, or Thinking… while it has none (T-1476), its
// words crossing over in place as they change.
// Given (T-1904), its words and dot are on the call's own row, and it keeps
// its line, empty, so nothing moves as the step starts, changes or ends.
// Said (T-1996), the turn's newest words in place of Thinking… or the step,
// on the step's one line, a slow crest crossing them; they are a row above
// already, so they are not read out again.
// Held (T-1996), with no turn running or no connection, it keeps its line,
// empty and still: the conversation's foot is the same height whatever the
// agent is doing, so no change of activity moves a row.
function Doing({ doing, said, scope, given, held }) {
  // Held, a no-break space holds the line's height and says nothing.
  const step = !held && !said && doing && doing !== "thinking";
  const label = held ? "\u00a0" : said || (step ? doing : "Thinking…");
  if (held) said = undefined;
  const cls = said ? "chat-row chat-doing chat-thinking chat-doing-said" : step ? "chat-row chat-doing" : "chat-row chat-doing chat-thinking";
  const quiet = given || held;
  return html`<p class=${cls + (given ? " chat-doing-given" : "") + (held ? " chat-doing-held" : "")} dir="auto"
      role=${step || said || quiet ? undefined : "status"} aria-hidden=${quiet ? "true" : undefined}>
    <span class="dot" aria-hidden="true"></span><${Swap} text=${label} scope=${scope}>${said ? html`<span class="said-words">${said}</span>` : step ? html`<${Step} text=${doing} mark=${false} />` : html`<span>${label}</span>`}</${Swap}></p>`;
}

function editorGeometry(chat, controls, note, stepBottom) {
  const row = controls.closest(".chat-hand");
  return chatGeometry({ ...chatBox(chat), editor: {
    hand: row.getBoundingClientRect(), first: row === chat.querySelector("[data-row-key]"), stepBottom,
    question: row.querySelector(".chat-hand-body").getBoundingClientRect(),
    controls: controls.getBoundingClientRect(),
    editorFoot: controls.closest(".decision-open").getBoundingClientRect().bottom,
    // Use the same fractional border box as controls. offsetHeight rounds
    // before subtraction and can grow the cap by 1 px on the next render.
    noteOffsetHeight: note?.getBoundingClientRect().height,
  } });
}

function noteRoom(el) {
  const chat = el.closest("#chat");
  const controls = el.closest(".decision-confirm-controls");
  if (chat && controls) return editorGeometry(chat, controls, el).noteMaxHeight;
}

// Whether there is more below (T-1888): Jump to latest and the fade under
// it show only then (style.css), whatever the store's word on following,
// which this never changes. Below is what the box can still scroll to, a
// page waiting beside the rows drawn (T-1599's held tail, reached only by
// Jump), or, while the connection is checked, the live rows a reader kept
// scrolled up will have again (T-1599, S1). A hand pinned at the end, or a
// conversation that fits once the keyboard is down, has nothing below.
export function markMore(node, entry, phase) {
  if (!node?.getClientRects().length || !entry) return;
  // A connection check can briefly remove live rows and clamp the reader
  // to the end. Offline, the store still remembers that reader for the
  // return to live, but the saved place says nothing about overflow now.
  const metrics = { ...chatBox(node), pending: !!entry.chatPendingTail,
    awayReader: phase === "checking" && entry.chatFollowing === false };
  const more = String(chatGeometry(metrics).more);
  if (node.dataset.more !== more) node.dataset.more = more;
  // A page waiting behind Jump (T-1599's held tail) keeps the pill: it is
  // the only way to those words, scroll range or none (the crown's reading
  // of the person's choice, T-1888 round 3). The fade never draws over a
  // hand's control anywhere in its 72 px band (T-1911, the person's choice).
  const foot = more === "true" ? handInFoot(node, metrics) : { underPill: false, inBand: false };
  const strip = String(foot.underPill);
  if (node.dataset.strip !== strip) node.dataset.strip = strip;
  const covers = String(foot.underPill && !entry.chatPendingTail);
  if (node.dataset.covers !== covers) node.dataset.covers = covers;
  const band = String(foot.inBand);
  if (node.dataset.handBand !== band) node.dataset.handBand = band;
}

// What on a hand can be tapped (T-1888): its buttons, fields, options and
// links, on every hand row, a recorded `raise_hand` with no board hand (no
// `data-hand`) included. Message rows, pictures and code are not.
const HAND_CONTROLS = ".chat-hand :is(button, input, textarea, select, a[href], label)";

// Setting data-more above gives the pill its rectangle. A pill hidden by
// visibility still has one, so a control can move out from under it.
function handInFoot(node, metrics) {
  const pill = node.parentElement?.querySelector(":scope > #latest:not([hidden])");
  return chatGeometry({ ...metrics,
    pill: pill?.getClientRects().length ? pill.getBoundingClientRect() : null,
    handControls: Array.from(node.querySelectorAll(HAND_CONTROLS), el => el.getBoundingClientRect()),
  });
}

// One instance per mounted conversation. Record the actual offset before
// returning to the browser. Scroll events can be late, coalesced or absent.
export class ChatViewport {
  constructor(node) {
    this.node = node;
    this.watched = new Set();
  }

  move(top, target = this.node) {
    if (target.scrollTo) target.scrollTo({ top, behavior: "instant" });
    else target.scrollTop = top;
    if (target === this.node) this.commit();
  }

  commit(source = "placement") {
    this.endGesture();
    const metrics = chatBox(this.node);
    this.screenHeight = metrics.screenHeight;
    this.contentHeight = metrics.scrollHeight;
    const frame = chatGeometry(metrics);
    this.position = chatScrollStep({ top: frame.top, following: this.entry?.chatFollowing !== false }, frame, source);
    if (this.entry) this.entry.chatScroll = frame.top;
  }

  place(pin) {
    const { box, screenHeight, scrollHeight, clientHeight } = chatBox(this.node);
    return { key: this.key, anchors: anchorsOf(this.node, pin?.id), bottom: box.bottom, width: box.width,
      screenHeight, scrollHeight, clientHeight, offset: globalThis.visualViewport?.offsetTop || 0 };
  }

  // Capture before Preact diffs the rows. Removing and replacing a tall
  // subtree can clamp the offset mid-diff, then restore the original range.
  sample() {
    const { node, entry, position } = this;
    if (!position || !entry || !node.getClientRects().length) return;
    const active = node.ownerDocument?.activeElement;
    const caret = this.protectCaret && active && node.contains(active) &&
      active.closest("input, textarea, select, [contenteditable], .decision-open, #attention, pre, .md-table");
    const metrics = chatBox(node);
    // WebKit can scroll to an intermediate limit as the keyboard closes
    // and report it before resize, already inside the final range. A pin
    // can move on the width change preceding that resize, too.
    const resizing = !this.gesture && (this.screenHeight !== metrics.screenHeight ||
      (entry.handPin && entry.chatPlace?.width !== metrics.box.width));
    const step = chatScrollStep(position, chatGeometry(metrics), resizing ? "resize" : caret ? "caret" : "observe");
    return { position, step, place: step.reader && this.place() };
  }

  reconcile(sample) {
    const { entry, store } = this;
    if (!sample || sample.position !== this.position || entry !== store.entry || entry.chatJumped || entry.handReveal) return;
    this.position = sample.step;
    if (!sample.step.reader) return;
    this.gesture = false;
    // A scroll can reach us without a preceding input event. Once the
    // reader has moved, an unfocused hand must not pull them back.
    this.released = true;
    this.protectCaret = false;
    this.readingStart = sample.step.top <= 1;
    entry.chatPlace = sample.place;
    store.chatScrolled(sample.step);
  }

  // Reader intent lasts until an editor opens or regains focus. Evidence
  // of a gesture concurrent with a resize lasts only for that gesture.
  release(event) {
    if (!this.released) this.entry.chatPlace = this.place(this.entry.handPin);
    this.released = true;
    this.protectCaret = false;
    this.gesture = event.touches?.length ? "touch" : "frame";
    if (this.gesture === "frame") requestAnimationFrame(() => {
      if (this.gesture === "frame") this.endGesture();
    });
  }

  endGesture() {
    this.gesture = false;
  }

  holdEditor(includeStep) {
    if (this.released) return false;
    const { node, entry } = this;
    const active = node.ownerDocument?.activeElement?.closest(".decision-open");
    let editor = active && node.contains(active) ? active : null;
    if (!editor && entry.chatFollowing === false && entry.handTarget) {
      const hand = [...node.querySelectorAll("[data-hand]")].find(r => r.dataset.hand === entry.handTarget);
      editor = hand?.querySelector(".decision-open");
    }
    const controls = editor?.querySelector(".decision-confirm-controls") ||
      editor?.querySelector(".decision-radios") || editor?.querySelector(".hand-actions");
    if (!controls) return false;
    const step = includeStep ? node.querySelector(".chat-doing:not(.chat-doing-given, .chat-doing-held)") : null;
    const { editorDelta } = editorGeometry(node, controls, null, step?.getBoundingClientRect().bottom);
    if (editorDelta) this.move(node.scrollTop + editorDelta);
    return true;
  }

  // Whether words came in under an open hand whose controls are in view:
  // the end would take them from the reader before they choose (T-2044). A
  // card that grows by its own choices, late or with its foot out of view,
  // follows, as does the chat once the reader went past the hand to the end.
  wordsUnderHand() {
    const { node, entry } = this;
    if (!(node.scrollHeight > this.contentHeight)) return false;
    const { box } = chatBox(node);
    return [...node.querySelectorAll(".decision-open")].some((el) => {
      const row = el.closest("[data-hand]");
      if (!row || entry.handsPassed?.has(row.dataset.hand)) return false;
      // Something to read under the card: a hidden section and the step's
      // line are always there, and are not words.
      let below = row.nextElementSibling;
      while (below && (below.classList.contains("chat-doing") || !below.getClientRects().length)) below = below.nextElementSibling;
      if (!below) return false;
      const { top, bottom, height } = el.getBoundingClientRect();
      return bottom > box.top && bottom <= box.bottom + 1 && (top >= box.top - 1 || height > box.height);
    });
  }

  focus(event) {
    if (readingHand(event)) return;
    if (!this.entry || !event.target.closest(".decision-open, #attention, input, textarea, select, [contenteditable]")) return;
    // A dialog's caret can scroll the chat without reclaiming a released hand.
    this.protectCaret = true;
    if (event.target.closest(".decision-open")) {
      this.released = false;
      this.holdEditor(false);
      this.entry.chatPlace = this.place(this.entry.handPin);
    }
    this.commit("caret");
  }

  // Render and ResizeObserver use the same priority and the same saved
  // place. A resize must hear a pending scroll before it can follow the tail.
  layout(sample, { reopen = false, includeStep = false, reveal } = {}) {
    const { node, entry, store } = this;
    if (!entry || entry !== store.entry || !node.getClientRects().length) return;
    const wasOpened = entry.editorOpened;
    if (wasOpened) {
      entry.editorOpened = false;
      this.released = false;
    } else if (!reopen) this.reconcile(sample);
    const jumped = entry.chatJumped;
    const pin = entry.handPin;
    if (jumped || reveal) {
      this.released = true;
      this.protectCaret = false;
      this.gesture = false;
      this.readingStart = false;
    }
    if (!jumped && !reveal && !wasOpened && !reopen && !this.released) {
      const active = node.ownerDocument?.activeElement?.closest(".decision-open");
      const saved = active && node.contains(active) && entry.chatPlace?.key === this.key ? entry.chatPlace : null;
      if (saved?.anchors && chatBox(node).screenHeight === saved.screenHeight) {
        restoreAnchor(this, saved.anchors, saved.bottom + (globalThis.visualViewport?.offsetTop || 0) - saved.offset);
      }
    }
    let save = true;
    if (jumped) {
      entry.chatJumped = false;
      this.move(node.scrollHeight);
    } else if (reveal) {
      store.handRevealed(entry, revealHand(this, reveal.id, entry.chatFollowing === false), reveal);
    } else if (!this.holdEditor(includeStep)) {
      if (entry.chatFollowing !== false && !reopen && this.wordsUnderHand()) {
        store.chatHeld(entry);
      } else if (entry.chatFollowing !== false) {
        const { remaining, max } = chatGeometry(chatBox(node));
        if (remaining >= 1) this.move(max);
        save = false;
      } else {
        const saved = entry.chatPlace?.key === this.key ? entry.chatPlace : null;
        const { box, screenHeight, clientHeight, scrollHeight } = chatBox(node);
        const keyboard = saved && screenHeight !== saved.screenHeight;
        const edge = !saved || keyboard ? box.bottom : saved.bottom + (globalThis.visualViewport?.offsetTop || 0) - saved.offset;
        const got = saved?.anchors && restoreAnchor(this, saved.anchors, edge);
        // A short viewport can contain only live words, with no keyed
        // row to restore. Keep the content offset at the keyboard edge.
        if (!got && keyboard) this.move(entry.chatScroll + saved.clientHeight - clientHeight);
        else if (!got && reopen) this.move(entry.chatScroll || 0);
        if (pin && (!got?.anchor.pin || saved.clientHeight !== clientHeight || saved.width !== box.width)) {
          revealHand(this, pin.id, true);
        } else if (got) {
          // Keep an unreachable place across a content shrink, never a
          // stale negative target after the keyboard closes at the top.
          const shrank = scrollHeight < saved.scrollHeight && node.scrollTop + clientHeight >= scrollHeight - 1;
          save = got.short ? !shrank || clientHeight > saved.clientHeight :
            keyboard || got.anchor !== saved.anchors[0] || clientHeight !== saved.clientHeight;
        }
      }
    }
    this.commit();
    if (entry.handPin) entry.handPin.top = entry.chatScroll;
    if (save) entry.chatPlace = this.place(entry.handPin);
    markMore(node, entry, store.phase);
  }

  observe(composer, setHidden) {
    this.composer = composer;
    this.watch ??= new ResizeObserver(() => {
      this.layout(this.sample());
      if (this.composer) setHidden(getComputedStyle(this.composer).display === "none");
    });
    const now = new Set([this.node, ...this.node.children, ...rowsOf(this.node)]);
    if (composer) now.add(composer);
    for (const el of this.watched) if (!now.has(el)) this.watch.unobserve(el);
    for (const el of now) if (!this.watched.has(el)) this.watch.observe(el);
    this.watched = now;
  }
}

export function Chat({ store, entry, agent, tail, agentRow }) {
  const { doing, hand, provider } = agent || {};
  // A turn under way says so from its first moment (T-1476): before the
  // transcript holds a step, the agent is thinking.
  const busy = ["starting", "working"].includes(agent?.state);
  const ticket = store.currentTicket;
  const projected = store.currentHands(ticket);
  // The conversation holds every hand of the ticket (T-1869), as the board's
  // ticket page draws the seat's: its session's from every conversation (a
  // `/clear` keeps the session), and those of an asker no longer seated (the
  // phone has no rail, so another session's are the seat's to show too).
  // Each is placed by its time, and only its own conversation's pair with its
  // calls; what `withHands` leaves off waits for its page.
  const own = projected ? (h) => !h.earlier_conversation && h.session === agent?.session : undefined;
  const hands = projected ? (agent ? projected : []) : agent?.hands;
  useProposals(store, ticket, hands);
  const ref = useRef();
  const seen = useRef({});
  // The runs unfolded by a press, by their first row's key.
  const [open, setOpen] = useState(() => new Set());
  const toggled = useRef(false);
  const chat = entry?.chat;
  const live = liveWords(agent?.live, chat?.rows);
  const ghosts = ghostsOf(entry);
  // One that failed behind a message still on its way stays under it.
  const failed = entry?.failed || [];
  const under = failed.filter(m => m.behind?.some(r => ghosts.includes(r)));
  const going = [...ghosts];
  for (const m of [...under].reverse()) going.splice(going.findLastIndex(r => m.behind.includes(r)) + 1, 0, m);
  const key = `${entry?.key}|${chat?.conversation}`;
  const viewport = useRef();
  const pending = viewport.current?.sample();
  const [composerHidden, setComposerHidden] = useState(false);
  // The rows each render left (T-1601), by key, and whether words were
  // being written live under them: what is new is what comes in.
  const arrived = useRef({ key: undefined, keys: new Set(), live: false });
  useLayoutEffect(() => {
    const node = ref.current;
    const visible = !!node?.getClientRects().length;
    const last = seen.current;
    seen.current = { key, visible, composerHidden, floor: chat?.floor };
    const before = arrived.current;
    landArrivals(node);
    if (!visible || !entry) {
      arrived.current = { key: undefined, keys: new Set(), live: false };
      return;
    }
    const owner = viewport.current ??= new ChatViewport(node);
    const reopen = last.key !== key || !last.visible;
    if (reopen) owner.released = owner.protectCaret = owner.gesture = owner.readingStart = false;
    Object.assign(owner, { store, entry, key });
    const from = node.scrollTop;
    const ask = entry.handReveal;
    const reveal = ask && (!projected || hands.some(h => h.id === ask.id)) ? ask : null;
    const moved = entry.chatJumped || reveal;
    owner.layout(pending, { reopen, reveal, includeStep: agentRow && composerHidden && !last.composerHidden });
    entry.chatAway = away;
    const following = entry.chatFollowing !== false;
    const pin = entry.handPin;
    const composer = agentRow && node.closest("#detail")?.querySelector(".composer-area");
    owner.observe(composer, setComposerHidden);
    // A page can land entirely below a hand at the head. A reader who
    // reached zero cannot scroll farther to request the next page.
    const stillAtStart = !reopen && chat?.floor < last.floor && owner.readingStart && !pin && !following && node.scrollTop <= 1;
    if (chat?.floor != null && (stillAtStart || node.scrollHeight <= node.clientHeight)) store.olderSoon();
    // New rows under a follower come in line by line (T-1601): never on the
    // page's first draw, a page drawn away, a pin or a jump, an earlier page
    // put on top, the person's own words, or words already read live.
    const toggledRun = toggled.current;
    toggled.current = false;
    const box = node.firstElementChild;
    const kids = [...(box?.children || [])].filter((el) => el.dataset.rowKey);
    arrived.current = { key, keys: new Set(kids.map((el) => el.dataset.rowKey)), live: !!live && !away };
    if (toggledRun || !following || pin || moved || away || !motion() || before.key !== key || last.key !== key || !last.visible) return;
    let lastOld = -1;
    kids.forEach((el, i) => { if (before.keys.has(el.dataset.rowKey)) lastOld = i; });
    // An earlier page put on top: new rows before the last one known. With
    // none known (a conversation of thoughts alone so far), every row is new
    // and comes in.
    if (lastOld > 0 && kids.slice(0, lastOld).some((el) => !before.keys.has(el.dataset.rowKey))) return;
    let fresh = kids.slice(lastOld + 1);
    if (before.live && !live) fresh = fresh.filter((el, i) => i > 0 || !el.classList.contains("chat-reply"));
    fresh = fresh.filter((el) => !el.classList.contains("chat-prompt"));
    if (fresh.length) arrive(node, box, fresh, node.scrollTop - from);
  });
  useLayoutEffect(() => () => viewport.current?.watch?.disconnect(), []);
  const release = e => viewport.current?.release(e);
  const end = () => viewport.current?.endGesture();
  const land = e => landArrivals(e.currentTarget);
  const focus = e => viewport.current?.focus(e);
  const split = splitThoughts(chat?.rows || []);
  const held = split.rows;
  // Away, the hand the board last said is not known to be up.
  const drawn = projected ? hands : store.steady ? withVisit(hands, entry?.handVisit) : null;
  // The hands seen up on this visit (T-1866, the store's `handSeen`).
  const told = withAnswers(chat, withActs(chat, withLines(chat, store.linesOf(store.board?.current), withHand(held, projected ? drawn : store.steady ? (drawn?.length ? drawn : hand) : null, entry?.handSeen, own), failed.filter(m => !under.includes(m)))));
  // Away (T-698), the conversation is what this page last held or the
  // shelf's newest page: earlier pages wait for the terminal.
  const away = !store.steady;
  // What the turn is on (T-1996), from the newest tail, the bar's
  // words too: a thought is said there or on the live line, never as a
  // block of its own that would open and close under the reader.
  const now = turnWords(store, entry, agent);
  const active = !away && (busy || !!doing);
  const rows = told;
  // The live step, and the call's own row when they are one (T-1904): drawn
  // as one where the row is drawn (a folded run's rows are not).
  const step = !away ? doing : undefined;
  const items = groupRows(rows);
  // The row the host names, when it is the last thing drawn before the
  // live line: no rows, words, bubbles or dialog after it, no page waiting,
  // and not folded away.
  const named = !away && step && step !== "thinking"
    ? namedKey(agent?.doing_row, chat?.conversation) : undefined;
  const lastItem = items.at(-1);
  const lastKey = !lastItem ? undefined : lastItem.run
    ? open.has(rowKey(rows, lastItem.i, chat?.conversation)) ? rowKey(rows, lastItem.i + lastItem.run.length - 1, chat?.conversation) : undefined
    : lastItem.row.kind === "tool" && !lastItem.row.board ? rowKey(rows, lastItem.i, chat?.conversation) : undefined;
  const runningKey = named && named === lastKey && !entry?.chatPendingTail && !ghosts.length && !live && !drawsAttention(agent) ? named : undefined;
  const empty = !chat
    ? entry?.chatError || (away ? `Conversation needs ${store.needs}.` : "Reading the conversation…")
    : held.length || chat.floor != null || split.thinking
      ? ""
      : "Nothing said yet.";
  const toggle = (key) => {
    toggled.current = true;
    setOpen((was) => {
      const now = new Set(was);
      if (!now.delete(key)) now.add(key);
      return now;
    });
  };
  return html`<div id="chat" ref=${ref} class="chat" aria-label="Conversation" tabindex="0"
      onWheel=${e => { land(e); release(e); }} onTouchStart=${land} onTouchMove=${release}
      onTouchEnd=${end} onTouchCancel=${end} onPointerUp=${end} onPointerCancel=${end}
      onPointerDown=${e => {
        land(e);
        const n = e.currentTarget;
        if (e.target === n && e.offsetX >= n.clientWidth) release(e);
      }}
      onKeyDown=${e => {
        land(e);
        if (!e.target.closest("input, textarea, select, [contenteditable]") &&
            ["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End", " "].includes(e.key)) release(e);
      }}
      onFocusIn=${focus} onInput=${focus}
      onScroll=${() => {
        const owner = viewport.current;
        if (!owner) return;
        owner.reconcile(owner.sample());
        markMore(owner.node, entry, store.phase);
      }}><div class="chat-rows">
    ${chat?.floor != null && html`<p class="chat-edge" aria-live="polite">${away ? `Earlier parts need ${store.needs}` : entry.chatOlder ? "Reading earlier…" : "Scroll up for earlier"}</p>`}
    ${chat && chat.floor == null && held.length > 0 && html`<p class="chat-edge">Start of the conversation</p>`}
    ${empty && html`<p class="chat-empty">${empty}</p>`}
    ${items.map((item) => {
      if (item.row?.kind === "said") {
        const k = `said:${item.row.line.id}`;
        return html`<${Said} key=${k} rk=${k} store=${store} line=${item.row.line} />`;
      }
      if (item.row?.kind === "failed") {
        const k = `message:${item.row.message.incarnation}:${item.row.message.id}`;
        return html`<${SentMessage} key=${k} rk=${k} store=${store} entry=${entry} message=${item.row.message} />`;
      }
      if (item.row?.kind === "act") {
        const k = `act:${item.row.act.ms}.${item.row.n}`;
        return html`<${Act} key=${k} rk=${k} act=${item.row.act} />`;
      }
      if (item.row?.board) {
        const k = `${chat?.conversation}|hand:${item.row.id || "board"}`;
        return html`<${Hand} key=${k} rk=${k} row=${item.row} provider=${item.row.summary?.asker || provider} store=${store} ticket=${ticket} target=${entry?.handTarget} />`;
      }
      const key = rowKey(rows, item.i, chat?.conversation);
      if (item.row?.kind === "hand") return html`<${Hand} key=${key} rk=${key} row=${item.row} provider=${provider} store=${store} ticket=${ticket} target=${entry?.handTarget} />`;
      if (!item.run) return html`<${Row} key=${key} rk=${key} row=${item.row} running=${key === runningKey} />`;
      const shown = open.has(key);
      // The fold and its rows are one keyed item: an unkeyed one among
      // keyed siblings was placed above rows it came after (T-1354).
      return html`<${Fragment} key=${`run:${key}`}><button type="button" class="chat-row chat-run" aria-expanded=${String(shown)}
        data-row-key=${`run:${key}`} onClick=${() => toggle(key)}><${StepsMark} /><span dir="auto">${foldWords(item.run)}</span><${Icon} name=${shown ? "chevronUp" : "chevronDown"} size=${14} width=${1.8} /></button>
        ${shown && item.run.map((row, n) => {
          const k = rowKey(rows, item.i + n, chat?.conversation);
          return html`<${Row} key=${k} rk=${k} row=${row} inRun=${true} running=${k === runningKey} />`;
        })}</${Fragment}>`;
    })}
    ${going.map((ghost) => {
      const k = `${ghost.failed ? "message" : "ghost"}:${ghost.incarnation}:${ghost.id}`;
      return html`<${SentMessage} key=${k} rk=${k} store=${store} entry=${entry} message=${ghost} />`;
    })}
    ${live && !away && html`<div class="chat-row chat-reply chat-live" aria-label="Writing now"><${Markdown} text=${live} /></div>`}
    ${tail}
    ${(!agentRow || composerHidden) && agent && html`<${Doing} doing=${doing} said=${now?.words} scope=${key} given=${active && runningKey != null} held=${!active} />`}
    ${away && chat && entry.chatAt && !saidByChip(entry.chatAt, store) && html`<p id="chat-as-of" class="chat-edge">As of ${clock(entry.chatAt)}</p>`}
  </div></div>`;
}
