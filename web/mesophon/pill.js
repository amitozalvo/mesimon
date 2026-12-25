// The link's chip (T-1208, T-1219, T-1656): the one place the page draws how
// its link stands. The phone's and tablet's header wear it, the desktop's
// sidebar under the board's name (compact on the rail), and a phone's ticket
// page, which hides the header, a compact one while the link is not live.
import { html } from "./html.js";
import { Icon } from "./icons.js";

export const linkLabel = {
  live: "Live",
  connecting: "Connecting",
  asleep: "Offline",
  relay: "Relay unreachable",
  nonet: "No connection",
};

// The pill's word (T-1219): how the link stands, which the page draws
// nowhere else (T-1656).
const linkWord = (store) =>
  store.calm
    ? linkLabel.live
    : store.link === "connecting" && store.terminalAway
    ? "Terminal away"
    : store.link === "connecting" && store.phase === "reconnecting"
    ? "Reconnecting"
    : store.link === "connecting" && store.phase === "checking"
      ? "Checking"
      : linkLabel[store.link];

function LinkIcon({ link, size = 14 }) {
  if (link === "live") return html`<span class="dot" aria-hidden="true"></span>`;
  if (link === "connecting") return html`<${Icon} name="spinner" size=${size} cls="spin" />`;
  return html`<${Icon} name=${link === "asleep" ? "moon" : "wifiOff"} size=${size} />`;
}

// Only the full desktop sidebar and tablet header show agent counts.
// The phone uses that space for the board name and a single Settings chip.
const PIPS = ["needs", "stopped", "working", "idle"];

function AgentCounts({ board }) {
  const counts = {};
  for (const t of board?.tickets || [])
    if (t.agent) {
      // A parked or an ended agent is counted only while its stop is news.
      const pip = board.phaseOf(t);
      if (pip === "idle" && ["sleeping", "exited"].includes(t.agent.state)) continue;
      counts[pip] = (counts[pip] || 0) + 1;
    }
  const pips = PIPS.filter((p) => counts[p]);
  if (!pips.length) return null;
  return html`<span class="pips" aria-hidden="true">${pips.map((p) => html`<span class=${`pip-count pip-count-${p}`} key=${p}><i class=${`pip pip-${p}`}></i>${counts[p]}</span>`)}</span>`;
}

export function Pill({ store, compact = false, home = false, id }) {
  // A connection just lost and likely back at once keeps its word (T-2087).
  const link = store.calm ? "live" : store.link;
  const word = linkWord(store);
  return html`<button id=${id} type="button" class=${compact ? "pill-button pill-compact" : "pill-button"}
    aria-label=${home ? `${word}. Settings` : `Connection: ${word}`} title=${compact ? word : undefined}
    aria-haspopup="dialog" onClick=${() => store.openSettings(true)}>
    <span class="pill" data-link=${link}>
      ${home || compact || link !== "live"
        ? html`<${LinkIcon} link=${link} />`
        : html`<${AgentCounts} board=${store.board} />`}
      <span class=${compact ? "pill-word sr-only" : "pill-word"}>${word}</span>
      ${home && html`<${Icon} name="settings" size=${17} />`}
    </span>
  </button>`;
}
