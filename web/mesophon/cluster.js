// One board on several of the person's computers (T-1612, T-1618). A board
// shared across a seat answers from each computer that holds it, each over its
// own control board: the page keeps one `Connection` per computer (at most
// three) and shows them as one board. Which computer a ticket's session runs
// on decides where its live actions go; the board's own edits go to the first
// computer that is awake. Nothing here owns a socket: the store makes the
// connections and hands this module what each one said.

// The seat's limit (`MAX_SEAT_DEVICES`).
export const MAX_HOSTS = 3;

const hex = (s, len) => typeof s === "string" && (len ? s.length === len : s.length > 0) && /^[0-9a-f]+$/i.test(s);
const cmp = (a, b) => (a > b) - (a < b);
// Whether `v` is a moment a card can carry: a positive, finite number.
export const isMoment = (v) => Number.isFinite(v) && v > 0;

// The pin a discovered computer is reached with (the locked wire contract):
// its control board, its grant and its host keys, with the relay of the
// pairing that named it when it names none. A computer that carries no pin
// material is listed, and reached only through a computer that is awake.
export function peerPin(peer, relay) {
  if (!peer || !hex(peer.control_board) || !hex(peer.grant) || !hex(peer.host_sign) || !hex(peer.host_kex)) return undefined;
  const at = typeof peer.relay === "string" && peer.relay ? peer.relay : relay;
  return {
    board: peer.control_board,
    grant: peer.grant,
    host: { sign: peer.host_sign, kex: peer.host_kex },
    ...(at ? { relay: at } : {}),
  };
}

// The board reply's other computers, as this page keeps them: the device,
// its name, and its pin where there is one. `at` stamps when a shelf or live
// reply supplied that name or pin (T-1682), so newer grants and names
// supersede older ones while older or bare frames never downgrade them.
const realName = (s) => typeof s === "string" && !!s.trim() && s !== "Another computer";
export function peersOf(reply, relay, at = 0) {
  const listed = Array.isArray(reply?.peer_hosts) ? reply.peer_hosts : [];
  const stamp = isMoment(at) ? at : 0;
  const peers = [];
  for (const p of listed) {
    if (!hex(p?.device) || p.device === reply.host_device || peers.some((q) => q.device.toLowerCase() === p.device.toLowerCase())) continue;
    const pin = peerPin(p, relay);
    const name = typeof p.display_name === "string" && p.display_name.trim() ? p.display_name.trim() : "Another computer";
    const hasName = realName(name);
    peers.push({
      device: p.device,
      name,
      online: p.online === true,
      tickets: Array.isArray(p.tickets) ? p.tickets.filter((t) => typeof t === "string") : [],
      ...(pin ? { pin } : {}),
      ...(stamp && hasName ? { name_at: stamp } : {}),
      ...(stamp && pin ? { pin_at: stamp } : {}),
      ...(stamp && !hasName && !pin ? { seen_at: stamp } : {}),
    });
  }
  return peers;
}

const samePeer = (a, b) =>
  (!!a?.pin?.board && a.pin.board === b?.pin?.board) ||
  (typeof a?.device === "string" && typeof b?.device === "string" && a.device.toLowerCase() === b.device.toLowerCase());

const nameAt = (p) => (realName(p?.name) && isMoment(p?.name_at) ? p.name_at : 0);
const pinAt = (p) => (p?.pin && isMoment(p?.pin_at) ? p.pin_at : 0);
export const peerSeenAt = (p) => Math.max(isMoment(p?.seen_at) ? p.seen_at : 0, nameAt(p), pinAt(p));
const pinKey = (p) => (p?.pin ? JSON.stringify([p.pin.board, p.pin.grant, p.pin.host?.sign, p.pin.host?.kex, p.pin.relay || null]) : "");
const nameOrder = (a, b) =>
  Number(realName(a?.name)) - Number(realName(b?.name)) ||
  (realName(a?.name) ? nameAt(a) - nameAt(b) || cmp(a.name, b.name) : cmp(a?.name || "", b?.name || ""));
const pinOrder = (a, b) =>
  Number(!!a?.pin) - Number(!!b?.pin) ||
  (a?.pin ? pinAt(a) - pinAt(b) || cmp(pinKey(a), pinKey(b)) : 0);

function mergePeer(a, b) {
  const [aAt, bAt] = [peerSeenAt(a), peerSeenAt(b)];
  const seen = Math.max(aAt, bAt);
  const device = (bAt - aAt || cmp(b.device || "", a.device || "")) > 0 ? b.device : a.device;
  const [nWin, nSeen] = nameOrder(b, a) > 0 ? [b, nameAt(b)] : [a, nameAt(a)];
  const [pWin, pSeen] = pinOrder(b, a) > 0 ? [b, pinAt(b)] : [a, pinAt(a)];
  const keepName = realName(nWin.name) && nSeen > 0;
  const keepPin = !!pWin.pin && pSeen > 0;
  const out = {
    device,
    name: nWin.name,
    ...(pWin.pin ? { pin: pWin.pin } : {}),
    ...(keepName ? { name_at: nSeen } : {}),
    ...(keepPin ? { pin_at: pSeen } : {}),
  };
  if (seen > Math.max(keepName ? nSeen : 0, keepPin ? pSeen : 0)) out.seen_at = seen;
  return out;
}

// Offline shelves contribute sightings. Absence only has a timestamp on a
// live roster. Transitive closure over `samePeer` keeps the join associative.
export function mergePeers(base = [], incoming = []) {
  const peers = [];
  for (const p of [...(Array.isArray(base) ? base : []), ...(Array.isArray(incoming) ? incoming : [])]) {
    if (typeof p?.device !== "string" || typeof p.name !== "string") continue;
    let merged = mergePeer(p, p);
    for (let i = peers.length - 1; i >= 0; i--)
      if (samePeer(peers[i], merged)) {
        merged = mergePeer(peers[i], merged);
        peers.splice(i, 1);
      }
    peers.push(merged);
  }
  return peers.sort((a, b) => cmp(a.device.toLowerCase(), b.device.toLowerCase()) || cmp(a.device, b.device));
}

// Keep observations newer than the live roster cut. A concurrent roster at
// the same cut confirms only common evidence at that cut (owner decision,
// T-1682), keeping a disputed computer offline until a newer list confirms it.
export function afterRosterCut(peers = [], cutAt = 0, concurrent = null) {
  if (!(cutAt > 0)) return Array.isArray(peers) ? mergePeers(peers) : [];
  const sameCut = Array.isArray(concurrent) ? mergePeers(concurrent) : null;
  const out = [];
  for (const p of mergePeers(peers)) {
    const seen = peerSeenAt(p);
    const agreed = sameCut?.find((other) => samePeer(p, other));
    if (seen <= cutAt && !agreed) continue;
    const [nAt, pAt] = [nameAt(p), pinAt(p)];
    const keepName = realName(p.name) && (nAt > cutAt || realName(agreed?.name));
    const keepPin = !!p.pin && (pAt > cutAt || !!agreed?.pin);
    const next = {
      device: p.device,
      name: keepName ? p.name : "Another computer",
      ...(keepPin ? { pin: p.pin, ...(pAt > 0 ? { pin_at: pAt } : {}) } : {}),
      ...(keepName && nAt > 0 ? { name_at: nAt } : {}),
    };
    if (seen > Math.max(keepName ? nAt : 0, keepPin ? pAt : 0)) next.seen_at = seen;
    out.push(next);
  }
  return out;
}

export function joinRosters(base, incoming) {
  const cut = (r) => (isMoment(r?.roster_at) ? r.roster_at : 0);
  const hostCut = (r) => Math.max(isMoment(r?.host_at) ? r.host_at : 0, cut(r));
  const roster_at = Math.max(cut(base), cut(incoming));
  const host_at = Math.max(hostCut(base), hostCut(incoming));
  const list = (r) => (Array.isArray(r?.peers) ? r.peers : []);
  const surviving = (r, other) => {
    if (cut(r) < roster_at) return afterRosterCut(list(r), roster_at);
    if (roster_at && cut(other) === roster_at) return afterRosterCut(list(r), roster_at, list(other));
    return mergePeers(list(r));
  };
  return {
    peers: mergePeers(surviving(base, incoming), surviving(incoming, base)),
    ...(roster_at > 0 && { roster_at }),
    ...(host_at > roster_at && { host_at }),
  };
}

// The board switcher's rows: one per board, however many of its computers
// this browser paired. A pairing that shares a team board with one listed
// before it is that board, not another row; so is one that is a discovered
// computer of a listed board.
// `peersFor(entry)` is what each pairing's computer named.
const named = (b) => b.peers || [];
const together = (a, b, peersFor) =>
  a === b ||
  (!!a.team && a.team === b.team) ||
  peersFor(a).some((p) => p.pin?.board === b.pin.board) ||
  peersFor(b).some((p) => p.pin?.board === a.pin.board);
// The pairings that are one board, whatever order they were paired in:
// linked through any chain of shared team boards and named computers.
function components(boards, peersFor) {
  const groups = [];
  for (const b of boards) {
    const joined = groups.filter((g) => g.some((x) => together(x, b, peersFor)));
    const into = joined[0] || [];
    if (!joined.length) groups.push(into);
    for (const g of joined.slice(1)) {
      into.push(...g);
      groups.splice(groups.indexOf(g), 1);
    }
    into.push(b);
  }
  // Each in the boards' own order.
  return groups.map((g) => boards.filter((b) => g.includes(b)));
}
export function groupBoards(boards = [], peersFor = named) {
  return components(boards, peersFor).map((g) => g[0]).sort((a, b) => boards.indexOf(a) - boards.indexOf(b));
}

// The pairings of one board: `entry` and every other pairing the switcher
// shows as the same row, newest last.
export function pairingsOf(boards = [], entry, peersFor = named) {
  if (!entry) return [];
  return components(boards.includes(entry) ? boards : [...boards, entry], peersFor).find((g) => g.includes(entry)) || [entry];
}

// The computers a board is reached on, at most three: the pairing opened,
// the board's other pairings, then the computers it discovered with a pin.
// A computer is its control board: one pairing's host and a discovered one
// with the same control board are one computer.
export function membersOf(boards = [], entry, peersFor = named) {
  if (!entry) return [];
  const peers = peersFor(entry);
  const members = [];
  const add = (m) => {
    if (members.length >= MAX_HOSTS || !m.pin?.board || members.some((x) => x.key === m.pin.board)) return;
    if (m.device && members.some((x) => x.device === m.device)) return;
    members.push({ key: m.pin.board, pin: m.pin, device: m.device, name: m.name, paired: !!m.paired });
  };
  add({ pin: entry.pin, device: entry.device, name: entry.hostName, paired: true });
  for (const b of pairingsOf(boards, entry, peersFor))
    if (b !== entry && !b.revoked) add({ pin: b.pin, device: b.device, name: b.hostName, paired: true });
  for (const p of peers) if (p.pin) add(p);
  return members;
}

// What a ticket's session reads as on one computer's board: its agent, the
// agent that stopped there, or any standing helpers (T-2108).
export const hasHelpers = (t) =>
  (Array.isArray(t?.helpers) && t.helpers.length > 0) ||
  (Number.isInteger(t?.helpers_omitted) && t.helpers_omitted > 0);
export const seated = (t) => !!(t?.agent || t?.stopped || hasHelpers(t));
export const cardSessions = (t) =>
  [t?.agent, t?.stopped, ...(Array.isArray(t?.helpers) ? t.helpers : [])].filter(
    (a) => typeof a?.session === "string" && a.session,
  );

// Awake first, then the newest board.
const fresher = (a, b) => Number(b.live) - Number(a.live) || (b.at || 0) - (a.at || 0);

// A card's holder claim (T-1628): its `holder_device`, since
// `holder_since_ms` (a missing or non-positive one is 0).
export const claimsHolder = (t) => hex(t?.holder_device);
export const holderSince = (t) => (isMoment(t?.holder_since_ms) ? t.holder_since_ms : 0);

// When a card's holder claim was observed (T-1670): its own `holder_at`,
// stamped where the claim came from another memory than the board it is on,
// else `at`, the moment of that board. A claim keeps its moment wherever it
// is merged, so a newer board never lends an older claim its own.
export const claimAt = (t, at = 0) => (isMoment(t?.holder_at) ? t.holder_at : at || 0);
// When a card's seat was observed (T-1678): its own `seat_at`, stamped where
// the seat and the claim were seen at different moments, else the claim's.
export const seatAt = (t, at = 0) => (isMoment(t?.seat_at) ? t.seat_at : claimAt(t, at));
// When a card's worktree was observed (T-1682): its own `workspace_at`,
// stamped when it differs from the claim or seat. Older snapshots dated
// both components with seat_at.
export const workspaceAt = (t, at = 0) => (isMoment(t?.workspace_at) ? t.workspace_at : seatAt(t, at));

// How claim `a` ({ ticket, live, at }) weighs against claim `b` (T-1663,
// T-1670, T-1682), as a total order: a claim over none, then the latest
// `holder_since_ms`, then an awake computer's word, then the claim observed
// later (`claimAt`), then the greater device, then its spelling and the kept
// seat and worktree it carries. Two claims tie only when they are the same
// claim with the same kept seat and worktree, before or after `snapshot()`.
export function claimOrder(a, b) {
  const [ca, cb] = [claimsHolder(a?.ticket), claimsHolder(b?.ticket)];
  if (!ca || !cb) return Number(ca) - Number(cb);
  const [ta, tb] = [a.ticket, b.ticket];
  return holderSince(ta) - holderSince(tb) || Number(!!a.live) - Number(!!b.live) ||
    claimAt(ta, a.at) - claimAt(tb, b.at) ||
    cmp(ta.holder_device.toLowerCase(), tb.holder_device.toLowerCase()) || cmp(ta.holder_device, tb.holder_device) ||
    seatOrder(ta, seatAt(ta, a.at), tb, seatAt(tb, b.at), workspaceAt(ta, a.at), workspaceAt(tb, b.at));
}
// Whether claim `a` outweighs claim `b`.
export const newerClaim = (a, b) => claimOrder(a, b) > 0;

// Whether two cards name the same holder device, in any case; and the same
// claim, since the same moment too.
export const sameHolder = (a, b) => claimsHolder(a) && claimsHolder(b) &&
  a.holder_device.toLowerCase() === b.holder_device.toLowerCase();
export const sameClaim = (a, b) => sameHolder(a, b) && holderSince(a) === holderSince(b);

// A card's seat (T-1663, T-2108): its agent, the stopped one, any helpers,
// and its worktree, as the computer that wrote it holds them. It moves with
// a holder only, and with each part's own moment where it has one (T-1678, T-1682).
export const SEAT = ["agent", "stopped", "helpers", "helpers_omitted", "workspace"];
export const TIES = "holder_ties";
const hasSeatField = (obj, k) =>
  k === "helpers"
    ? Array.isArray(obj?.helpers) && obj.helpers.length > 0
    : k === "helpers_omitted"
      ? Number.isInteger(obj?.helpers_omitted) && obj.helpers_omitted > 0
      : !!obj?.[k];
export function seatFrom(card, from) {
  const bare = { ...card };
  for (const k of [...SEAT, "seat_at", "workspace_at"]) delete bare[k];
  for (const k of SEAT) if (hasSeatField(from, k)) bare[k] = from[k];
  // Hand actions and revisions belong to the same holder as its session.
  if (from?.person_hands) {
    bare.person_hands = from.person_hands;
    bare.hand_board = from.hand_board;
  } else if (bare.person_hands) {
    bare.person_hands = bare.person_hands.map(hand => ({ ...hand, action: "" }));
  }
  if (seated(from) && isMoment(from.seat_at)) bare.seat_at = from.seat_at;
  if (from?.workspace && isMoment(from.workspace_at)) bare.workspace_at = from.workspace_at;
  return bare;
}
// How two sessions and two worktrees of the same claim weigh (T-1678, T-1682),
// each with its own moment (`seatAt`, `workspaceAt`), as strict total orders
// over their kept fields: presence first, then the later moment, then the
// spelling. Joining either component in any order lands on the same state,
// kept or not.
const oneAgentSpelling = (a) =>
  a ? [a.session ?? null, a.provider ?? null, a.state ?? null, a.since ?? null, a.exit?.reason ?? null, a.exit?.at ?? null] : null;
const helperSpelling = (h) =>
  [h?.name ?? null, h?.tier ?? null, !!h?.crown_started, ...(oneAgentSpelling(h) || [])];
const agentSpelling = (t) => {
  const a = t?.agent || t?.stopped;
  const hs = Array.isArray(t?.helpers) && t.helpers.length ? t.helpers.map(helperSpelling) : null;
  const om = Number.isInteger(t?.helpers_omitted) && t.helpers_omitted > 0 ? t.helpers_omitted : 0;
  if (!a && !hs && !om) return "";
  return !hs && !om ? JSON.stringify(oneAgentSpelling(a)) : JSON.stringify([oneAgentSpelling(a), hs, om]);
};
const workspaceSpelling = (t) => {
  const w = t?.workspace;
  return w ? JSON.stringify([w.kind ?? null, w.branch || null, w.state || null, w.ahead || null]) : "";
};
export function agentOrder(a, at, b, bt) {
  return Number(seated(a)) - Number(seated(b)) || (seated(a) ? at - bt || cmp(agentSpelling(a), agentSpelling(b)) : 0);
}
export function workspaceOrder(a, at, b, bt) {
  return Number(!!a?.workspace) - Number(!!b?.workspace) || (a?.workspace ? at - bt || cmp(workspaceSpelling(a), workspaceSpelling(b)) : 0);
}
export function seatOrder(a, at, b, bt, awt = at, bwt = bt) {
  return agentOrder(a, at, b, bt) || workspaceOrder(a, awt, b, bwt);
}
// Card `t` (as of `tAt`) joined with another observation `o` (as of `oAt`)
// of the same claim (T-1678, T-1682): the later of their moments, the session
// `agentOrder` puts first with its own moment, and the worktree
// `workspaceOrder` puts first with its own moment.
export function joinSame(t, tAt, o, oAt) {
  const [tClaim, oClaim] = [claimAt(t, tAt), claimAt(o, oAt)];
  const when = Math.max(tClaim, oClaim);
  const holder_device = (oClaim - tClaim || cmp(o.holder_device, t.holder_device)) > 0 ? o.holder_device : t.holder_device;
  const [tSeat, oSeat] = [seatAt(t, tAt), seatAt(o, oAt)];
  const [aWin, aSeen] = agentOrder(o, oSeat, t, tSeat) > 0 ? [o, oSeat] : [t, tSeat];
  const [tWs, oWs] = [workspaceAt(t, tAt), workspaceAt(o, oAt)];
  const [wWin, wSeen] = workspaceOrder(o, oWs, t, tWs) > 0 ? [o, oWs] : [t, tWs];
  const card = seatFrom(
    { ...t, holder_device, ...(when > tClaim && { holder_at: when }) },
    {
      ...aWin,
      workspace: wWin.workspace,
    },
  );
  return stampSeat(card, when, aSeen, wSeen);
}

// Stamp a freshly projected seat. Older records used seat_at for both
// components, so a workspace observed with the claim needs an explicit stamp
// too when the session came from another moment.
function stampSeat(card, claimTime, agentTime, workspaceTime) {
  delete card.seat_at;
  delete card.workspace_at;
  if (seated(card) && agentTime > 0 && agentTime !== claimTime) card.seat_at = agentTime;
  if (card.workspace && workspaceTime > 0 && (workspaceTime !== claimTime || card.seat_at))
    card.workspace_at = workspaceTime;
  return card;
}

// `card` holding the claim `from` (a card) makes, observed at `when`
// (T-1670): the holder pair, its moment, and the claiming card's seat.
export function heldFrom(card, from, when) {
  const { holder_device, holder_since_ms, holder_at, [TIES]: _ties, ...rest } = card;
  const out = seatFrom({ ...rest, holder_device: from.holder_device,
    ...(holderSince(from) && { holder_since_ms: from.holder_since_ms }), ...(when > 0 && { holder_at: when }) }, from);
  if (out.seat_at === when) delete out.seat_at;
  if (!out.seat_at && out.workspace_at === when) delete out.workspace_at;
  return out;
}

// The winning holder claim of each ticket a board does not show (T-1673),
// by ticket id: a memory of a bounded board can leave a ticket out for a
// while, and the claim an earlier memory named for it still weighs when a
// later one names it again, whatever order they came in. Each is a claim as
// a card makes it (`claimRecord`), with its moment always its own. It goes
// with the memory that carries it: a computer revoked or forgotten.
export const LEDGER = "holder_claims";
export const ledgerOf = (reply) => {
  const l = reply?.[LEDGER];
  return l && typeof l === "object" && !Array.isArray(l) ? l : {};
};
// A card's claim, observed at `at`, as the ledger keeps it: the holder pair,
// its moment, and its seat and worktree with their own moments where they
// differ from the claim's (T-1678, T-1682).
export function claimRecord(t, at = 0, ties = undefined) {
  const when = claimAt(t, at);
  const [sAt, wAt] = [seatAt(t, at), workspaceAt(t, at)];
  const rec = { holder_device: t.holder_device, ...(holderSince(t) && { holder_since_ms: t.holder_since_ms }), ...(when > 0 && { holder_at: when }) };
  for (const k of SEAT) if (hasSeatField(t, k)) rec[k] = t[k];
  if (t.person_hands) {
    rec.person_hands = t.person_hands;
    rec.hand_board = t.hand_board;
  }
  if (ties?.length) rec[TIES] = ties;
  return stampSeat(rec, when, sAt, wAt);
}

const claimView = (c) => JSON.stringify([
  c?.holder_device ?? null,
  c?.holder_since_ms ?? null,
  c?.holder_at ?? null,
  c?.seat_at ?? null,
  c?.workspace_at ?? null,
  c?.agent ?? null,
  c?.stopped ?? null,
  hasSeatField(c, "helpers") ? c.helpers : null,
  hasSeatField(c, "helpers_omitted") ? c.helpers_omitted : null,
  c?.workspace ?? null,
  c?.person_hands ?? null,
  c?.hand_board ?? null,
  c?.[TIES] ?? null,
]);

const unpackClaims = (entry, at = 0, live = false) => {
  if (!entry || typeof entry !== "object" || !claimsHolder(entry)) return [];
  const since = holderSince(entry);
  const untied = ({ [TIES]: _ties, ...rest }) => rest;
  const out = [{ ticket: untied(entry), at, live: !!live }];
  for (const r of Array.isArray(entry[TIES]) ? entry[TIES] : [])
    if (r && typeof r === "object" && claimsHolder(r) && holderSince(r) === since)
      out.push({ ticket: untied(r), at: 0, live: false });
  return out;
};

// Join every co-maximal tenure claim observed for one ticket (T-1682): each
// device at the highest `holder_since_ms` is joined by `joinSame`,
// `claimOrder` picks the winner, and any equal-tenure runner-up rides in
// `holder_ties` so a later seatless observation of that claim never loses the
// session or worktree seen on it before.
export function joinTicketClaims(observations) {
  let maxSince = -1;
  const byDevice = new Map();
  for (const obs of observations)
    for (const { ticket, at, live } of unpackClaims(obs?.entry, obs?.at || 0, obs?.live)) {
      const since = holderSince(ticket);
      if (since < maxSince) continue;
      if (since > maxSince) {
        maxSince = since;
        byDevice.clear();
      }
      const dev = ticket.holder_device.toLowerCase();
      const rec = claimRecord(ticket, at);
      const prev = byDevice.get(dev);
      byDevice.set(dev, prev
        ? { rec: claimRecord(joinSame(prev.rec, 0, rec, 0), 0), live: prev.live || live }
        : { rec, live });
    }
  if (!byDevice.size) return undefined;
  const all = [...byDevice.values()];
  let win = all[0];
  for (const c of all.slice(1))
    if (claimOrder({ ticket: c.rec, at: 0, live: c.live }, { ticket: win.rec, at: 0, live: win.live }) > 0) win = c;
  const winner = win.rec;
  const ties = all
    .filter((c) => c !== win)
    .map((c) => c.rec)
    .sort((a, b) => cmp(a.holder_device.toLowerCase(), b.holder_device.toLowerCase()));
  return { winner, ties, live: win.live, record: ties.length ? { ...winner, [TIES]: ties } : winner };
}
// Every claim `reply` (as of `at`, `live`: an awake answer) carries, its
// cards' and its ledger's, joined into `into` (id -> the joined claim record
// with equal-tenure `holder_ties`, T-1682): associative and commutative across
// any arrival order or grouping.
export function claimsOf(reply, at, live = false, into = new Map()) {
  const add = (id, entry, entryAt, entryLive) => {
    if (typeof id !== "string" || !claimsHolder(entry)) return;
    const held = into.get(id);
    const joined = joinTicketClaims([
      ...(held ? [{ entry: held.ticket, at: held.at || 0, live: held.live }] : []),
      { entry, at: entryAt, live: entryLive },
    ]);
    if (joined) into.set(id, { ticket: joined.record, at: 0, live: joined.live });
  };
  for (const [id, rec] of Object.entries(ledgerOf(reply))) if (rec && typeof rec === "object") add(id, rec, 0, false);
  for (const t of Array.isArray(reply?.tickets) ? reply.tickets : []) if (t) add(t.id, t, at, live);
  return into;
}
// `reply` (as of `at`) holding the joined claims `claims` (T-1673, T-1682):
// each card it shows joins with its ticket's claims (carrying `seat_at`,
// `workspace_at` and equal-tenure `holder_ties`), and the claims of tickets it
// does not show ride in its ledger with their `holder_ties` intact.
// `overlay` false keeps its cards as they are (an awake answer is the
// daemon's word) and carries the ledger only. `reply` itself where nothing
// changed.
export function withClaims(reply, at, claims, overlay = true) {
  if (!reply || typeof reply !== "object") return reply;
  let took = false;
  const tickets = (Array.isArray(reply.tickets) ? reply.tickets : []).map((t) => {
    const c = overlay && t && claims.get(t.id);
    if (!c) return t;
    const joined = joinTicketClaims([
      { entry: t, at },
      { entry: c.ticket, at: c.at || 0, live: c.live },
    ]);
    if (!joined) return t;
    const { winner, ties } = joined;
    const when = claimAt(winner);
    const card = heldFrom(t, winner, when);
    if (when === at && !(sameClaim(winner, t) && t.holder_at > 0)) delete card.holder_at;
    if (ties.length) card[TIES] = ties;
    if (claimView(card) === claimView(t)) return t;
    took = true;
    return card;
  });
  const shown = new Set(tickets.map((t) => t?.id));
  const ledger = {};
  for (const id of [...claims.keys()].sort())
    if (!shown.has(id)) {
      const c = claims.get(id);
      ledger[id] = claimRecord(c.ticket, c.at, c.ticket?.[TIES]);
    }
  const same = JSON.stringify(ledger) === JSON.stringify(ledgerOf(reply));
  if (!took && same) return reply;
  const out = { ...reply, ...(took && { tickets }) };
  if (Object.keys(ledger).length) out[LEDGER] = ledger;
  else delete out[LEDGER];
  return out;
}

// A computer's board `reply` (as of `at`) with each ticket's newer holder
// claim from `other`, another memory of the same computer's board as of
// `otherAt` (T-1667): a board is whole by its own moment, but a holder is the
// latest claim either names (`claimOrder`), its card's or its ledger's
// (T-1673), so a memory that left the ticket out between two that name it
// loses neither's claim. The winning claim moves with its own moment and its
// card's seat (T-1670), so folding the same memories in any order lands on
// the same holder, moment and seat. `reply` itself where nothing changed.
export function withNewerHolders(reply, at, other, otherAt) {
  return withClaims(reply, at, claimsOf(other, otherAt, false, claimsOf(reply, at)));
}

// A card as computer `device` reported it (T-1667): one naming another
// computer as its holder carries none of that computer's own agent, stopped
// agent or worktree, which are the reporter's, never the holder's. A card
// naming no holder, or a reporter of unknown device, stays as it is.
export function ownSeat(card, device) {
  if (!hex(device) || !card || typeof card !== "object") return card;
  const ties = Array.isArray(card[TIES]) ? card[TIES].map((r) => ownSeat(r, device)) : undefined;
  const cutTies = ties && ties.some((r, i) => r !== card[TIES][i]);
  const strip = claimsHolder(card) && card.holder_device.toLowerCase() !== device.toLowerCase() && SEAT.some((k) => hasSeatField(card, k));
  if (!strip && !cutTies) return card;
  const next = strip ? seatFrom(card) : { ...card };
  if (cutTies) next[TIES] = ties;
  return next;
}
// The same for every card of a board `reply` from `device`.
export function ownSeats(reply, device) {
  if (!Array.isArray(reply?.tickets)) return reply;
  const tickets = reply.tickets.map((t) => ownSeat(t, device));
  // Its ledger's claims too (T-1673): each was a card of this computer's.
  const ledger = ledgerOf(reply);
  let cut = false;
  const own = {};
  for (const [id, rec] of Object.entries(ledger)) {
    own[id] = rec && typeof rec === "object" ? ownSeat(rec, device) : rec;
    cut ||= own[id] !== rec;
  }
  if (!cut && !tickets.some((t, i) => t !== reply.tickets[i])) return reply;
  return { ...reply, tickets, ...(cut && { [LEDGER]: own }) };
}
// The device a computer's board speaks for: the one it answered with, else
// the one it was named by.
const reporterOf = (h) => [h?.reply?.host_device, h?.device].find((d) => hex(d));

// The device the daemons name as holding a ticket's session or worktree
// (T-1628): `holder_device` on any computer's card, weighed by `newerClaim`.
// Undefined where no computer says (a host older than the field).
// A claim a computer's memory keeps in its ledger for a ticket its board
// left out (T-1673) weighs too, as `mergeBoards` weighs it, so the card, its
// owner and its route name one holder.
export function holderOf(id, hosts) {
  let best;
  for (const h of hosts) {
    const rec = ledgerOf(h.reply)[id];
    for (const claim of [{ ticket: h.reply?.tickets?.find((x) => x?.id === id), live: h.live, at: h.at },
      ...(rec && typeof rec === "object" ? [{ ticket: rec, live: false, at: 0 }] : [])])
      if (newerClaim(claim, best)) best = claim;
  }
  return best?.ticket.holder_device.toLowerCase();
}

// Whether a computer is `device`: by the id it was named by, or the one its
// board answered with.
const isDevice = (h, device) =>
  [h?.device, h?.reply?.host_device].some((d) => hex(d) && d.toLowerCase() === device);

const peerHosts = (h) => (Array.isArray(h?.reply?.peer_hosts) ? h.reply.peer_hosts : []);

// The holder a ticket is held by (T-1630): the daemons' word on any
// computer's answer (`holderOf`). While a computer's answer is not held (a
// board remembered or shelved whole, before each computer's is read), or a
// computer's answer is no newer a memory than the board's (T-1634; one as
// new too since T-1663, the card can carry a newer holder merged in), the
// board's card (`card`, as of `cardAt`) is one more word, weighed as theirs
// are: the latest `holder_since_ms` first, so an older computer's board
// never masks a newer holder on the card.
export function heldBy(id, hosts, card, cardAt = 0) {
  const extra = card?.id === id && hex(card.holder_device) &&
    hosts.some((h) => !h.reply || (!h.live && (cardAt > (h.at || 0) || (cardAt > 0 && cardAt === h.at))))
    ? [{ live: false, at: cardAt, reply: { tickets: [card] } }]
    : [];
  return holderOf(id, extra.length ? [...hosts, ...extra] : hosts);
}

// What a computer's board, else `nameOf(device)` (what this page kept of the
// seat), calls a computer.
function nameIn(hosts, device, nameOf) {
  for (const h of hosts)
    for (const p of peerHosts(h))
      if (hex(p?.device) && p.device.toLowerCase() === device && typeof p.display_name === "string" && p.display_name.trim())
        return p.display_name.trim();
  return nameOf(device) || "Another computer";
}

// Where no computer names a holder and none here shows the session: the
// computer another computer's board names as running it
// (`peer_hosts[].tickets`), when it is none of `hosts`.
function runningAway(id, hosts) {
  if (hosts.some((h) => seated(h.reply?.tickets?.find((t) => t?.id === id)))) return undefined;
  let running;
  for (const h of [...hosts].sort(fresher))
    for (const p of peerHosts(h))
      if (hex(p?.device) && Array.isArray(p.tickets) && p.tickets.includes(id)) {
        const device = p.device.toLowerCase();
        if (hosts.some((x) => isDevice(x, device))) return undefined;
        running ||= device;
      }
  return running;
}

// The holder of a ticket when it is none of `hosts` (T-1630): a computer
// this page has no pin for, or one the seat removed. Named by the daemons
// (`heldBy`), or, where none names a holder and no computer here shows the
// session, by another computer's board as running it
// (`peer_hosts[].tickets`). Its device and its name: as a computer's board
// gives it, else `nameOf(device)` (what this page kept of the seat). Undefined
// where no holder is known, or it is one of `hosts`, awake or not.
export function strandedHolder(id, hosts, card, nameOf = () => undefined, cardAt = 0) {
  const held = holdingOf(id, hosts, card, nameOf, cardAt);
  return held?.stranded ? { device: held.device, name: held.name } : undefined;
}

// Where a ticket's session is held, resolved once (T-1634) for everything
// aimed at it: its route, its live actions and the pin its away-mail is
// sealed to. The daemons' word (`heldBy`, the card's included) decides
// first: its computer among `hosts` (`{ key, device }`), or, when none of
// them, `{ device, name, stranded }`. Only where no computer names a holder
// does the session's computer by the boards speak (`ownerOf`: the one
// showing it, else the one another's list names), then `kept`, the computer
// this page last knew the session on (a remembered owner), so an older
// remembered session never outweighs what the computers' boards say.
export function holdingOf(id, hosts, card, nameOf = () => undefined, cardAt = 0, kept = undefined) {
  const holder = heldBy(id, hosts, card, cardAt);
  const away = holder ? (hosts.some((h) => isDevice(h, holder)) ? undefined : holder) : runningAway(id, hosts);
  if (away) return { device: away, name: nameIn(hosts, away, nameOf), stranded: true };
  const key = holder ? hosts.find((x) => isDevice(x, holder))?.key : ownerOf(id, hosts) ?? kept;
  const h = key !== undefined && hosts.find((x) => x.key === key);
  return h ? { key: h.key, device: holder || h.device } : undefined;
}

// The computer a ticket's session belongs to, by key, among `hosts` ({ key,
// device, reply, at, live }): the one the daemons name as its holder
// (`holderOf`), awake or not, and none when that one is not among them.
// Only where no computer names one: the computer whose own board shows the
// agent (an awake one first, then the newest), else the one another
// computer's board names as running it (`peer_hosts[].tickets`). Undefined:
// no session anywhere, or one on a computer this page does not reach.
export function ownerOf(id, hosts) {
  const holder = holderOf(id, hosts);
  if (holder) return hosts.find((h) => isDevice(h, holder))?.key;
  const showing = hosts.filter((h) => seated(h.reply?.tickets?.find((t) => t.id === id)));
  if (showing.length) return [...showing].sort(fresher)[0].key;
  for (const h of [...hosts].sort(fresher))
    for (const p of peerHosts(h))
      if (Array.isArray(p?.tickets) && p.tickets.includes(id)) {
        const there = hex(p?.device) && hosts.find((x) => isDevice(x, p.device.toLowerCase()));
        if (there) return there.key;
      }
  return undefined;
}

// The computer that speaks for the board itself: the paired one while it is
// awake, else the first awake one, else the one with the newest board.
export function leadOf(hosts, primary) {
  const awake = hosts.filter((h) => h.live && h.reply);
  return (awake.find((h) => h.key === primary) || awake[0] ||
    [...hosts].filter((h) => h.reply).sort((a, b) => (b.at || 0) - (a.at || 0))[0] ||
    hosts.find((h) => h.key === primary))?.key;
}

// One board from every computer's: the lead's columns, tags and order, then
// any ticket only another computer has, in its order. A ticket is one card
// by its ULID: its session's computer's version, else the awake computer's
// newest (a higher `rev` first, where a host says one). `owners` maps each
// ticket with a session to its computer's key.
export function mergeBoards(hosts, primary) {
  const lead = hosts.find((h) => h.key === leadOf(hosts, primary));
  if (!lead?.reply) return undefined;
  const byId = new Map();
  const order = [];
  const visit = (h) => {
    for (const t of h.reply?.tickets || []) {
      if (!t || typeof t.id !== "string") continue;
      if (!byId.has(t.id)) {
        byId.set(t.id, []);
        order.push(t.id);
      }
      // Each computer speaks for its own seat only (T-1667).
      byId.get(t.id).push({ host: h, ticket: ownSeat(t, reporterOf(h)) });
    }
  };
  visit(lead);
  for (const h of hosts) if (h !== lead) visit(h);
  // What each computer's memory kept of tickets its board left out
  // (T-1673), each its reporter's own seat only.
  const kept = new Map();
  for (const h of hosts) claimsOf(ownSeats({ tickets: [], [LEDGER]: ledgerOf(h.reply) }, reporterOf(h)), 0, false, kept);
  const owners = new Map();
  const tickets = order.map((id) => {
    const versions = byId.get(id);
    const owner = ownerOf(id, hosts);
    if (owner) owners.set(id, owner);
    const mine = owner && versions.find((v) => v.host.key === owner);
    // A session elsewhere: the card a computer without it shows carries no
    // agent, so the newest one that does wins the seat's fields.
    const pick = mine || [...versions].sort((a, b) =>
      (Number(b.ticket.rev) || 0) - (Number(a.ticket.rev) || 0) ||
      Number(b.host.live) - Number(a.host.live) ||
      (b.host.at || 0) - (a.host.at || 0))[0];
    const card = pick.ticket;
    // The newest holder any computer names stays on the card (T-1663),
    // a claim a computer's memory keeps for it while it left the ticket
    // out included (T-1673), joined across offline memories with its seat,
    // worktree and equal-tenure runner-ups (T-1682).
    let liveClaim;
    for (const v of versions)
      if (v.host.live && claimsHolder(v.ticket)) {
        const c = { ticket: v.ticket, live: true, at: v.host.at };
        if (newerClaim(c, liveClaim)) liveClaim = c;
      }
    const offlineJoined = joinTicketClaims([
      ...(kept.has(id) ? [{ entry: kept.get(id).ticket, at: kept.get(id).at || 0 }] : []),
      ...versions.filter((v) => !v.host.live).map((v) => ({ entry: v.ticket, at: v.host.at })),
    ]);
    const useLive = liveClaim && (!offlineJoined || newerClaim(liveClaim, { ticket: offlineJoined.winner, live: false, at: 0 }));
    if (!useLive && !offlineJoined) return card;
    if (useLive) {
      const when = claimAt(liveClaim.ticket, liveClaim.at);
      const ownMoment = (c) => stampSeat(c, when, seatAt(card, pick.host.at), workspaceAt(card, pick.host.at));
      if (sameClaim(liveClaim.ticket, card)) return card.holder_at === when || !(when > 0) ? card : ownMoment({ ...card, holder_at: when });
      const held = heldFrom(card, liveClaim.ticket, when);
      return sameHolder(liveClaim.ticket, card) ? ownMoment(seatFrom(held, card)) : held;
    }
    const { winner, ties } = offlineJoined;
    const when = claimAt(winner, 0);
    const fallbackOwn = sameHolder(winner, card);
    const agentFrom = seated(winner) ? winner : fallbackOwn && seated(card) ? card : undefined;
    const sAt = seated(winner) ? seatAt(winner, 0) : fallbackOwn && seated(card) ? seatAt(card, pick.host.at) : 0;
    const wsFrom = winner.workspace ? winner : fallbackOwn && card.workspace ? card : undefined;
    const wAt = winner.workspace ? workspaceAt(winner, 0) : fallbackOwn && card.workspace ? workspaceAt(card, pick.host.at) : 0;
    const { holder_device: _hd, holder_since_ms: _hs, holder_at: _ha, [TIES]: _ties, ...rest } = card;
    const out = seatFrom(
      {
        ...rest,
        holder_device: winner.holder_device,
        ...(holderSince(winner) && { holder_since_ms: winner.holder_since_ms }),
        ...(when > 0 && { holder_at: when }),
        ...(ties.length && { [TIES]: ties }),
      },
      {
        ...(agentFrom || winner),
        workspace: wsFrom?.workspace,
      },
    );
    stampSeat(out, when, sAt, wAt);
    return claimView(out) === claimView(card) ? card : out;
  });
  // The winners of tickets no computer shows ride on as the board's ledger.
  return { reply: withClaims({ ...lead.reply, tickets }, 0, kept, false), owners, lead: lead.key };
}

// The computer a start goes to when several are awake: the one the person
// picked last, while it is awake, else the awake one running fewest agents.
export function pickStartHost(hosts, preferred) {
  const awake = hosts.filter((h) => h.live);
  if (!awake.length) return undefined;
  if (preferred && awake.some((h) => h.key === preferred)) return preferred;
  const active = (t) => [t?.agent, ...(Array.isArray(t?.helpers) ? t.helpers : [])].filter(Boolean);
  const running = (h) => (h.reply?.tickets || []).flatMap(active).filter((a) => !["sleeping", "exited"].includes(a.state)).length;
  return [...awake].sort((a, b) => running(a) - running(b))[0].key;
}

// The board's computer marks (`MacBook · Running`): none for a board on one
// computer, so its page is as it always was.
export function hostChips(hosts) {
  if (hosts.length <= 1) return [];
  return hosts.map((h) => {
    const mine = (h.reply?.tickets || []).filter((t) => t.agent || hasHelpers(t));
    const agents = (t) => [t.agent, ...(Array.isArray(t.helpers) ? t.helpers : [])].filter(Boolean);
    const state = !h.live
      ? "Asleep"
      : mine.some((t) => t.hand || agents(t).some((a) => a.state === "needs attention"))
        ? "Needs you"
        : mine.some((t) => agents(t).some((a) => !["sleeping", "exited", "idle"].includes(a.state)))
          ? "Running"
          : "Idle";
    return { key: h.key, name: h.name || "Computer", state };
  });
}

// What every computer left at the relay while all are asleep (T-698), as one
// shelf: each computer's newest board (the store merges them as live ones),
// and per ticket (and session) the newest notes and conversation, whichever
// computer wrote them. Each item keeps its `host`.
export function mergeShelves(shelves) {
  const frames = new Map();
  const notes = new Map();
  const pages = new Map();
  for (const { host, items } of shelves)
    for (const item of items || []) {
      const it = { ...item, host };
      if (it.kind === "board") frames.set(host, [...(frames.get(host) || []), it]);
      else if (it.kind === "notes") {
        if (!notes.has(it.ticket) || laterItem(it, notes.get(it.ticket))) notes.set(it.ticket, it);
      } else if (it.kind === "transcript") {
        const k = `${it.ticket}\n${it.session}`;
        if (!pages.has(k) || laterItem(it, pages.get(k))) pages.set(k, it);
      }
    }
  // A computer's newest frame is its board, each ticket with the winning
  // holder claim any of its frames names (T-1667), one join of every frame's
  // claims, its cards' and its ledger's (T-1670, T-1673): the same whatever
  // order the frames came in, and whether a frame between them left the
  // ticket out. A ticket the newest frame leaves out is not on the board; its
  // winner rides in the board's ledger.
  const boards = [...frames.values()].map((list) => {
    const [base, ...rest] = [...list].sort((a, b) => -laterItem(a, b) || Number(laterItem(b, a)));
    const claims = rest.reduce((into, o) => claimsOf(o.board, o.at, false, into), claimsOf(base.board, base.at));
    return { ...base, board: withClaims(base.board, base.at, claims) };
  });
  return [...boards.sort((a, b) => b.at - a.at || cmp(String(a.host), String(b.host))), ...notes.values(), ...pages.values()];
}
// Whether shelf item `a` is later than `b` (T-1670): by its moment, then, at
// the same moment, by computer and by content, so a tie has one answer.
function laterItem(a, b) {
  return (a.at - b.at || cmp(String(a.host), String(b.host)) ||
    cmp(...[a, b].map((i) => (i.kind === "board" ? frameKey(i.board) : JSON.stringify(i))))) > 0;
}
// A board's content apart from its holder claims and the seats they carry
// (T-1670): what a merge of holders leaves as it was, so a board and the same
// board with merged holders tie, and two boards of one moment order alike.
function frameKey(reply) {
  const bare = (t) => {
    if (!t || typeof t !== "object") return t;
    const { holder_device, holder_since_ms, holder_at, seat_at, workspace_at, [TIES]: _ties, ...rest } = t;
    for (const k of SEAT) delete rest[k];
    return rest;
  };
  const { [LEDGER]: _ledger, ...board } = reply || {};
  return JSON.stringify({ ...board, tickets: Array.isArray(reply?.tickets) ? reply.tickets.map(bare) : reply?.tickets });
}

// Away-mail that waits on a computer while another is awake to take it live
// (T-1618): `items` ({ id, host, status, ticket? }) at the relay for `host`.
// Each comes back as the withdraw to send first, to that computer's own
// mailbox; only a `withdrawn` that says removed lets it go live elsewhere, so
// a letter is never both collected there and sent here.
// A letter waiting on a computer in `gone` (revoked, T-1628) is withdrawn
// whether or not another can take it: `to` is then the awake target, or none.
export function reroutes(items, hosts, target, gone = new Set()) {
  const live = new Set(hosts.filter((h) => h.live).map((h) => h.key));
  const out = [];
  for (const item of items) {
    if (item.status !== "relay" || !item.host || live.has(item.host) || item.withdrawing) continue;
    const to = target(item);
    const there = to && to !== item.host && live.has(to);
    if (there || gone.has(item.host))
      out.push({ item, to: there ? to : undefined, withdraw: { kind: "withdraw", board: item.host, id: item.id } });
  }
  return out;
}

// The computers of the board on screen, each with its connection and what it
// last said. `make(key)` builds a connection for a computer; the paired one's
// is the store's own and is given, not made.
export class Cluster {
  constructor(make) {
    this.make = make;
    this.hosts = new Map();
    this.primary = undefined;
    this.owners = new Map();
    this.preferred = undefined;
    // Which computer each session was seen on (T-1670): a session is the
    // computer's whose own board shows it, awake or remembered. Kept across
    // reloads by the store, so a remembered card's session is sealed only to
    // a computer this page saw it on.
    this.seats = new Map();
  }
  get size() {
    return this.hosts.size;
  }
  // The computers the board is on: a revoked one is none of them.
  list() {
    return [...this.hosts.values()].filter((h) => !h.revoked).map((h) => ({ ...h, live: !!h.conn?.online && !!h.reply && h.fresh }));
  }
  // The computers to reach, the first the paired one on `base`. Computers no
  // longer named stop; their boards go with them.
  open(members, base) {
    const keys = new Set(members.map((m) => m.key));
    for (const [key, h] of this.hosts)
      if (!keys.has(key)) {
        if (h.conn !== base) h.conn?.stop();
        this.hosts.delete(key);
        this.unown(key);
      }
    const started = [];
    const ordered = new Map();
    members.forEach((m, i) => {
      let h = this.hosts.get(m.key);
      if (!h) {
        h = { key: m.key, pin: m.pin, device: m.device, name: m.name, conn: i === 0 ? base : this.make(m.key), reply: undefined, at: 0, fresh: false };
        if (i > 0) started.push(h);
      } else if (i > 0 && pinKey({ pin: h.pin }) !== pinKey({ pin: m.pin })) {
        started.push(h);
      }
      Object.assign(h, { pin: m.pin, device: m.device || h.device, name: m.name || h.name });
      if (i === 0) h.conn = base;
      ordered.set(m.key, h);
    });
    this.hosts = ordered;
    this.primary = members[0]?.key;
    return started;
  }
  stop(base) {
    for (const h of this.hosts.values()) if (h.conn !== base) h.conn?.stop();
    this.hosts.clear();
    this.owners.clear();
    this.seats.clear();
    this.primary = undefined;
  }
  drop(key, base) {
    const h = this.hosts.get(key);
    if (!h || key === this.primary) return false;
    if (h.conn !== base) h.conn?.stop();
    this.hosts.delete(key);
    this.unown(key);
    return true;
  }
  unown(key) {
    for (const [id, k] of this.owners) if (k === key) this.owners.delete(id);
    for (const [session, k] of this.seats) if (k === key) this.seats.delete(session);
  }
  // The sessions computer `key`'s own board `reply` shows are its own.
  seen(key, reply) {
    for (const t of Array.isArray(reply?.tickets) ? reply.tickets : [])
      for (const a of cardSessions(t))
        this.seats.set(a.session, key);
  }
  // A computer the seat removed (T-1628): its socket closes, what it said is
  // dropped, and nothing is merged from or routed to it again. Any other
  // computer goes; the paired one stays as the board's own key, emptied.
  revoke(key, base) {
    const h = this.hosts.get(key);
    if (!h) return false;
    if (key !== this.primary) return this.drop(key, base);
    if (h.conn !== base) h.conn?.stop();
    Object.assign(h, { revoked: true, reply: undefined, at: 0, fresh: false });
    this.unown(key);
    return true;
  }
  revoked(key) {
    return !!this.hosts.get(key)?.revoked;
  }
  host(key) {
    return this.hosts.get(key);
  }
  // A computer's board answer: it is awake, and says who it is.
  took(key, reply, at = Date.now()) {
    const h = this.hosts.get(key);
    if (!h || h.revoked) return;
    // Its cards are the daemon's word; what this page kept of tickets it
    // leaves out stays in its ledger (T-1673).
    if (h.reply) reply = withClaims(reply, at, claimsOf(h.reply, h.at, false, claimsOf(reply, at, true)), false);
    Object.assign(h, { reply, at, fresh: true, shelved: false });
    this.seen(key, reply);
    if (hex(reply.host_device)) h.device = reply.host_device;
    if (typeof reply.host_name === "string" && reply.host_name.trim()) h.name = reply.host_name.trim();
  }
  // A computer's board from memory or the shelf: known, not awake.
  // Whether it was newer than what the page held for that computer, or
  // gave it a newer holder (T-1667): an older memory is not laid, but a
  // holder it names later than the held board does stays, either way round.
  // An awake answer is the daemon's word, and no memory changes it, however
  // new its moment (a terminal's clock can run ahead of this page's).
  remembered(key, reply, at, shelved = false) {
    const h = this.hosts.get(key);
    if (!h || h.revoked) return false;
    // An older memory of the computer's own board still says its sessions.
    this.seen(key, reply);
    if (h.fresh) return false;
    // At the same moment, one of two boards is the base whichever came first.
    if (h.reply && (h.at > at || (h.at === at && frameKey(h.reply) >= frameKey(reply)))) {
      const kept = withNewerHolders(h.reply, h.at, reply, at);
      if (kept === h.reply) return false;
      h.reply = kept;
      return true;
    }
    Object.assign(h, { reply: h.reply ? withNewerHolders(reply, at, h.reply, h.at) : reply, at, fresh: false, shelved });
    return true;
  }
  lost(key) {
    const h = this.hosts.get(key);
    if (h) h.fresh = false;
  }
  merged() {
    const m = mergeBoards(this.list(), this.primary);
    if (m) this.owners = m.owners;
    return m;
  }
  // The connection the board itself speaks over.
  lead(base) {
    if (this.hosts.size <= 1) return base;
    const key = leadOf(this.list().filter((h) => h.live), this.primary);
    if (key) return this.hosts.get(key)?.conn || base;
    // The paired computer removed (T-1628): never its stopped socket while
    // another remains, asleep or not.
    return (this.revoked(this.primary) && this.list()[0]?.conn) || base;
  }
  get anyLive() {
    return this.list().some((h) => h.live);
  }
  // Where a ticket's live action goes: its session's computer, awake or not
  // (`asleep`), or none known (the board's own lead). A holder the daemons
  // name that this page reaches on no computer (T-1630) is `unreachable`,
  // with no key and no connection, and never the board's lead: it is also
  // `asleep`, so every gate that holds an asleep computer's actions holds it.
  // `card` is the board's card for the ticket (as of `cardAt`) and `nameOf`
  // what this page kept of the seat's names: they speak where a computer's
  // answer is not held.
  route(id, card, nameOf, cardAt) {
    const hosts = this.list();
    const several = this.hosts.size > 1;
    const held = holdingOf(id, hosts, card, nameOf, cardAt, several ? this.owners.get(id) : undefined);
    if (held?.stranded) return { key: undefined, conn: undefined, name: held.name, device: held.device, asleep: true, unreachable: true };
    // A board on one computer is that computer's: the board's own route.
    const h = several && held && hosts.find((x) => x.key === held.key);
    return h ? { key: h.key, conn: h.conn, name: h.name || "Computer", asleep: !h.live } : undefined;
  }
  // Whether computer `key`'s own board, awake or remembered, shows
  // `session` on ticket `id`.
  shows(key, id, session) {
    const t = this.list().find((h) => h.key === key)?.reply?.tickets?.find((x) => x?.id === id);
    return !!session && cardSessions(t).some((a) => a.session === session);
  }
  // Whether `session` on ticket `id` is another computer's than `key`'s
  // (T-1667): `key`'s own board does not show it and another computer's
  // does, so it is never sealed to `key`.
  seatedElsewhere(id, key, session) {
    return !this.shows(key, id, session) && this.list().some((h) => h.key !== key && this.shows(h.key, id, session));
  }
  // Whether this page has positive word that `session` on ticket `id` runs on
  // computer `key` (T-1670): `key`'s own board shows it, or this page saw it
  // there before (`seats`), and no other computer's board shows it now. A
  // card remembered whole, naming a holder beside a session no computer was
  // seen with, is no such word: nothing is sealed on it.
  sessionOn(id, key, session) {
    if (!session || this.seatedElsewhere(id, key, session)) return false;
    return this.shows(key, id, session) || (this.seats.get(session) === key && !this.revoked(key) && !!this.hosts.get(key));
  }
  // The awake computers a start may choose, when there is a choice.
  startChoices() {
    const awake = this.list().filter((h) => h.live);
    return awake.length >= 2 ? awake.map((h) => ({ key: h.key, name: h.name || "Computer" })) : [];
  }
  startHost() {
    return pickStartHost(this.list(), this.preferred);
  }
  chips() {
    return hostChips(this.list());
  }
}

const hasBoard = (board) => !!board?.snapshot && Number.isFinite(board.at);

// Each sibling dates its own board. Equal observation times across concurrent
// tabs break ties canonically so either transaction order lands on one record.
function comparePeerBoards(a, b) {
  const present = Number(hasBoard(a)) - Number(hasBoard(b));
  if (present || !hasBoard(a)) return present;
  if (a.at !== b.at) return a.at - b.at;
  return cmp(JSON.stringify(a.snapshot), JSON.stringify(b.snapshot));
}

const primaryAt = (r) => Math.max(isMoment(r?.host_at) ? r.host_at : 0, isMoment(r?.roster_at) ? r.roster_at : 0);

// Two tabs may both finish readPeers before either writes. Join membership,
// revocations, per-host snapshots and routes inside the write transaction.
export function mergePeerRecords(stored, written) {
  if (!stored) return written;
  if (!written) return stored;
  const roster = joinRosters(stored, written);
  const revoked = new Set([stored, written].flatMap((r) => (Array.isArray(r?.revoked) ? r.revoked : [])).filter((k) => typeof k === "string"));
  roster.peers = roster.peers.filter((p) => !revoked.has(p.pin?.board) && !revoked.has(p.device.toLowerCase()));

  const pins = (record) =>
    new Map(
      (Array.isArray(record?.peers) ? record.peers : [])
        .filter((p) => p?.pin?.board && typeof p.device === "string")
        .map((p) => [p.pin.board, p.device.toLowerCase()]),
    );
  const storedPins = pins(stored);
  const writtenPins = pins(written);
  const rosterPins = pins(roster);
  const excluded = new Set([...storedPins.keys(), ...writtenPins.keys(), ...revoked]);
  for (const key of rosterPins.keys()) excluded.delete(key);

  const pOrder = primaryAt(stored) - primaryAt(written);
  const primarySources = pOrder > 0 ? [stored] : pOrder < 0 ? [written] : [stored, written];

  const sourcesFor = (key, field) => {
    if (excluded.has(key)) return [];
    if (rosterPins.has(key)) {
      const device = rosterPins.get(key);
      const inStored = storedPins.get(key) === device;
      const inWritten = writtenPins.get(key) === device;
      if (inStored && inWritten) {
        const bOrder = comparePeerBoards(stored.boards?.[key], written.boards?.[key]);
        if (bOrder > 0) return [stored];
        if (bOrder < 0) return [written];
        // When both records carry the exact same sibling board and one has a
        // strictly newer primary merge, its ticket-owner projection supersedes
        // the older merge while both still contribute confirmed session seats.
        if (field === "owners" && hasBoard(stored.boards?.[key]) && pOrder !== 0) return primarySources;
        return [stored, written];
      }
      return inStored ? [stored] : inWritten ? [written] : [];
    }
    if (hasBoard(stored.boards?.[key]) || hasBoard(written.boards?.[key])) {
      const bOrder = comparePeerBoards(stored.boards?.[key], written.boards?.[key]);
      if (bOrder > 0) return [stored];
      if (bOrder < 0) return [written];
      if (field === "owners" && hasBoard(stored.boards?.[key]) && pOrder !== 0) return primarySources;
      return [stored, written];
    }
    return primarySources;
  };

  const value = { ...roster };
  if (stored.boards || written.boards) {
    const boards = {};
    const keys = [...new Set([...Object.keys(stored.boards || {}), ...Object.keys(written.boards || {})])].sort();
    for (const key of keys) {
      const allowed = sourcesFor(key, "boards");
      const picked = allowed.map((r) => r.boards?.[key]).find(hasBoard);
      if (picked) boards[key] = picked;
    }
    value.boards = boards;
  }

  const hostMoment = (host) => (hasBoard(value.boards?.[host]) ? value.boards[host].at : primaryAt(value));
  for (const field of ["owners", "seats"]) {
    if (!stored[field] && !written[field]) continue;
    const best = new Map();
    for (const record of [stored, written]) {
      for (const [id, host] of Object.entries(record[field] || {})) {
        if (typeof host !== "string" || !sourcesFor(host, field).includes(record)) continue;
        const at = hasBoard(record.boards?.[host]) ? record.boards[host].at : primaryAt(record);
        const prev = best.get(id);
        if (!prev || (at - prev.at || hostMoment(host) - hostMoment(prev.host) || cmp(host, prev.host)) > 0)
          best.set(id, { host, at });
      }
    }
    const entries = [...best.entries()].sort(([a], [b]) => cmp(a, b)).map(([id, { host }]) => [id, host]);
    if (field === "owners" || entries.length || (stored.seats && !Object.keys(stored.seats).length) || (written.seats && !Object.keys(written.seats).length))
      value[field] = Object.fromEntries(entries);
  }

  if (revoked.size) value.revoked = [...revoked].sort();
  return value;
}
