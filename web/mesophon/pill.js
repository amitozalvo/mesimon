// The link's chip (T-1208, T-1219, T-1656): the one place the page draws how
// its link stands. The phone's and tablet's header wear it, the desktop's
// sidebar under the board's name (compact on the rail), and a phone's ticket
// page, which hides the header, a compact one while the link is not live.
import { html, useEffect, useState } from "./html.js";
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
  store.link === "connecting" && store.terminalAway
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

// The header's strip (T-1208): how many agents need you, stopped, work and
// idle, each a dot and its count (T-1219: a dot per agent pushed the board's
// name out), and the link's word. A press opens Settings, where the
// connection's hops are spelled out. On a narrow page the quieter counts
// give way first, so the board's name keeps its room; a count that gives
// way is not drawn at all, so no divider stands beside nothing.
const PIPS = ["needs", "stopped", "working", "idle"];
const pillRoom = () =>
  matchMedia("(max-width: 280px)").matches
    ? []
    : matchMedia("(max-width: 340px)").matches
      ? PIPS.slice(0, 2)
      : matchMedia("(max-width: 420px)").matches
        ? PIPS.slice(0, 3)
        : PIPS;

function usePillRoom() {
  const [room, setRoom] = useState(pillRoom);
  useEffect(() => {
    const update = () => setRoom(pillRoom());
    addEventListener("resize", update);
    return () => removeEventListener("resize", update);
  }, []);
  return room;
}

export function Pill({ store, compact = false, id }) {
  const room = usePillRoom();
  const link = store.link;
  const board = store.board;
  const counts = {};
  for (const t of board?.tickets || [])
    if (t.agent) {
      // A parked or an ended agent is counted only while its stop is news.
      const pip = board.phaseOf(t);
      if (pip === "idle" && ["sleeping", "exited"].includes(t.agent.state)) continue;
      counts[pip] = (counts[pip] || 0) + 1;
    }
  const pips = compact ? [] : room.filter((p) => counts[p]);
  return html`<button id=${id} type="button" class=${compact ? "pill-button pill-compact" : "pill-button"}
    aria-label=${`Connection: ${linkWord(store)}`} title=${compact ? linkWord(store) : undefined}
    aria-haspopup="dialog" onClick=${() => store.openSettings(true)}>
    <span class="pill" data-link=${link}>
      ${link === "live" && pips.length > 0 && html`<span class="pips" aria-hidden="true">${pips.map((p) => html`<span class=${`pip-count pip-count-${p}`} key=${p}><i class=${`pip pip-${p}`}></i>${counts[p]}</span>`)}</span>`}
      ${(link !== "live" || compact) && html`<${LinkIcon} link=${link} />`}<span class=${compact ? "pill-word sr-only" : "pill-word"}>${linkWord(store)}</span></span>
  </button>`;
}
