// A ticket's queued words as the page says them, and what a send meets
// (T-568). The words are the board's own grammar (the TUI's owed row):
// whose they are, whether they wait on your send, and whose turn or answer
// they wait on. A host before T-568 sends the words alone.

// The agent waits on a person: a dialog or a permission is up, or the host
// says it needs attention. A paste there would land in the dialog as its
// answer, so Steer and Send now wait for the answer; Queue does not.
export const waitsOnYou = (agent) =>
  !!agent && (!!agent.dialog || !!agent.permission || agent.state === "needs attention");

// Whether Queue or Steer is a choice (T-2137): only over a turn that runs,
// or a dialog the words queue behind. An agent at rest takes them now.
export const picksDelivery = (agent) =>
  !!agent && (waitsOnYou(agent) || !["idle", "failed", "exited", "stopping"].includes(agent.state));

// The name a harness goes by (T-1234): the daemon's provider word, as the
// person knows the program.
export const harnessName = (provider) =>
  ({ claude: "Claude Code", codex: "Codex", agy: "Antigravity" })[provider] || "the agent";

// Words that run as a shell command (T-1284): a first `!` past any blank,
// as the daemon trims them (`road::is_shell` after `sanitize_prompt`) and
// the TUI's ask field reads them (T-1211). Claude Code and Codex run one in
// their shell mode; the agent reads its output.
export const shellLine = (text) => /^\s*!/.test(text || "");

// What each delivery does, under the Queue / Steer row. Codex reads a
// steer at the turn's next step, a running command left to finish (T-845,
// measured on 0.163): it says so rather than claim "now".
export const modeHelp = (mode, agent) =>
  mode !== "steer"
    ? "Waits for the turn to end."
    : agent?.provider === "codex"
      ? "Goes into this turn at its next step."
      : "Goes in now, mid-turn.";

// The host refuses Send now while the agent waits on you, its own question
// read stale included (`asking` names the ticket's own key then).
// A sleeping helper's words go in when it wakes (T-2109): nothing to send now.
const wakesLater = (ticket) => !!ticket?.helper && ticket.agent?.state === "sleeping";
export const sendRefused = (ticket) =>
  wakesLater(ticket) || (!ticket?.agent?.pane_review &&
  (waitsOnYou(ticket?.agent) || !!ticket?.queue?.asking?.includes(ticket.key)));

// Whose words wait for the turn's end, as `waits` and `asking` name them:
// `after T-3`, `after T-3 +1`, `after its turn` when only its own agent
// works. A question does not end by itself: an asking key reads `T-3's
// answer`, or `your answer` for its own, and is named first.
export function afterWords(waits = [], asking = [], own = "") {
  const asks = (key) => asking.includes(key);
  const others = waits.filter((key) => key !== own);
  const first = others.findIndex(asks);
  if (first > 0) others.unshift(...others.splice(first, 1));
  const name = (key) => (asks(key) ? `${key}'s answer` : key);
  if (!others.length)
    return !waits.length ? undefined : asks(own) ? "after your answer" : "after its turn";
  return others.length === 1 ? `after ${name(others[0])}` : `after ${name(others[0])} +${others.length - 1}`;
}

// Whose words: a connected assistant by its name (T-2062), a linked
// board's crown, or this board's crown by its ticket.
function author(from, board, assistant) {
  if (assistant) return `${from} (assistant)`;
  return board ? `${from}'s crown` : `${from}'s agent`;
}

// The queued row's words. Held words wait on your send: a crown's, named
// by its ticket, a linked board's, named by the board (T-1872), or a
// person's the host held on a question. The rest go by themselves once
// what they wait on is done.
export function queueWords(ticket) {
  const queue = ticket?.queue;
  if (!queue) return "Queued · waits for idle";
  const from =
    queue.board != null ? author(queue.board, true, queue.assistant) : queue.by != null ? author(queue.by) : undefined;
  if (queue.held != null || (from && !queue.sends)) {
    const lead = from ?? `held · ${queue.held}`;
    return `${lead} · ${wakesLater(ticket) ? "release it at your terminal" : sendRefused(ticket) ? "you answer first" : "you send"}`;
  }
  const state = wakesLater(ticket) ? "waiting to wake" : "queued";
  const lead = from ? `${from} · ${state}` : state;
  const after = afterWords(queue.waits, queue.asking, ticket.key);
  return wakesLater(ticket) && !after ? lead : `${lead} · ${after || "sends next"}`;
}

// Words someone other than the person queued that go by themselves
// (T-1872): who, never the words, as the board's corner counts them.
export function waitingWords(waiting) {
  return `${author(waiting.from, waiting.board, waiting.assistant)} · queued`;
}

// Whose queued words a prompt took the place of, from its receipt.
export function replacedWords(replaced) {
  const by = replaced?.by;
  if (!by) return "";
  if (by === "you") return "It replaced your queued words.";
  if (by === "held") return "It replaced the words held for the agent’s question.";
  return `It replaced ${by}’s agent’s queued words.`;
}
