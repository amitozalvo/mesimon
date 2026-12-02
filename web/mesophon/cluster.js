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
// its name, and its pin where there is one.
export function peersOf(reply, relay) {
  const listed = Array.isArray(reply?.peer_hosts) ? reply.peer_hosts : [];
  const peers = [];
  for (const p of listed) {
    if (!hex(p?.device) || p.device === reply.host_device || peers.some((q) => q.device === p.device)) continue;
    const pin = peerPin(p, relay);
    peers.push({
      device: p.device,
      name: typeof p.display_name === "string" && p.display_name.trim() ? p.display_name.trim() : "Another computer",
      online: p.online === true,
      tickets: Array.isArray(p.tickets) ? p.tickets.filter((t) => typeof t === "string") : [],
      ...(pin ? { pin } : {}),
    });
  }
  return peers;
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

// What a ticket's session reads as on one computer's board: its agent or
// the agent that stopped there.
const seated = (t) => !!(t?.agent || t?.stopped);

// Awake first, then the newest board.
const fresher = (a, b) => Number(b.live) - Number(a.live) || (b.at || 0) - (a.at || 0);

// A card's holder claim (T-1628): its `holder_device`, since
// `holder_since_ms` (a missing or non-positive one is 0).
export const claimsHolder = (t) => hex(t?.holder_device);
export const holderSince = (t) => (Number.isFinite(t?.holder_since_ms) && t.holder_since_ms > 0 ? t.holder_since_ms : 0);

// Whether claim `a` ({ ticket, live, at }) outweighs claim `b` (T-1663): a
// claim over none, then the latest `holder_since_ms`, then an awake
// computer's word, then the newer memory, then the greater device, so the
// order cards arrive in never changes the holder.
export function newerClaim(a, b) {
  if (!claimsHolder(a.ticket)) return false;
  if (!claimsHolder(b?.ticket)) return true;
  const [da, db] = [a.ticket.holder_device.toLowerCase(), b.ticket.holder_device.toLowerCase()];
  return (holderSince(a.ticket) - holderSince(b.ticket) || Number(!!a.live) - Number(!!b.live) ||
    (a.at || 0) - (b.at || 0) || (da > db) - (da < db)) > 0;
}

// Whether two cards name the same holder device, in any case; and the same
// claim, since the same moment too.
export const sameHolder = (a, b) => claimsHolder(a) && claimsHolder(b) &&
  a.holder_device.toLowerCase() === b.holder_device.toLowerCase();
export const sameClaim = (a, b) => sameHolder(a, b) && holderSince(a) === holderSince(b);

// A card's seat (T-1663): its agent, the stopped one, and its worktree, as
// the computer that wrote it holds them. It moves with a holder only.
export const SEAT = ["agent", "stopped", "workspace"];
export function seatFrom(card, from) {
  const bare = { ...card };
  for (const k of SEAT) delete bare[k];
  for (const k of SEAT) if (from?.[k]) bare[k] = from[k];
  return bare;
}

// A computer's board `reply` (as of `at`) with each ticket's newer holder
// claim from `other`, another memory of the same computer's board as of
// `otherAt` (`otherLive`: its awake answer) (T-1667): a board is whole by its
// own moment, but a holder is the latest claim either names. The holder pair
// moves, and the seat with it when the holder changes. `reply` itself where
// no ticket took one.
export function withNewerHolders(reply, at, other, otherAt, otherLive = false) {
  const theirs = new Map((other?.tickets || []).map((t) => [t?.id, t]));
  let took = false;
  const tickets = (reply?.tickets || []).map((t) => {
    const o = t && theirs.get(t.id);
    if (!o || sameClaim(o, t) || !newerClaim({ ticket: o, at: otherAt, live: otherLive }, { ticket: t, at })) return t;
    took = true;
    const { holder_device, holder_since_ms, ...rest } = t;
    const held = { ...rest, holder_device: o.holder_device, ...(holderSince(o) && { holder_since_ms: o.holder_since_ms }) };
    return sameHolder(o, t) ? held : seatFrom(held, o);
  });
  return took ? { ...reply, tickets } : reply;
}

// A card as computer `device` reported it (T-1667): one naming another
// computer as its holder carries none of that computer's own agent, stopped
// agent or worktree, which are the reporter's, never the holder's. A card
// naming no holder, or a reporter of unknown device, stays as it is.
export function ownSeat(card, device) {
  return hex(device) && claimsHolder(card) && card.holder_device.toLowerCase() !== device.toLowerCase() &&
    SEAT.some((k) => card[k]) ? seatFrom(card) : card;
}
// The same for every card of a board `reply` from `device`.
export function ownSeats(reply, device) {
  if (!Array.isArray(reply?.tickets)) return reply;
  const tickets = reply.tickets.map((t) => ownSeat(t, device));
  return tickets.some((t, i) => t !== reply.tickets[i]) ? { ...reply, tickets } : reply;
}
// The device a computer's board speaks for: the one it answered with, else
// the one it was named by.
const reporterOf = (h) => [h?.reply?.host_device, h?.device].find((d) => hex(d));

// The device the daemons name as holding a ticket's session or worktree
// (T-1628): `holder_device` on any computer's card, weighed by `newerClaim`.
// Undefined where no computer says (a host older than the field).
export function holderOf(id, hosts) {
  let best;
  for (const h of hosts) {
    const claim = { ticket: h.reply?.tickets?.find((x) => x?.id === id), live: h.live, at: h.at };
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
    for (const p of Array.isArray(h.reply?.peer_hosts) ? h.reply.peer_hosts : [])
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
  const owners = new Map();
  const tickets = order.map((id) => {
    const versions = byId.get(id);
    const owner = ownerOf(id, hosts);
    if (owner) owners.set(id, owner);
    const mine = owner && versions.find((v) => v.host.key === owner);
    // A session elsewhere: the card a computer without it shows carries no
    // agent, so the newest one that does wins the seat's fields.
    const card = (mine || [...versions].sort((a, b) =>
      (Number(b.ticket.rev) || 0) - (Number(a.ticket.rev) || 0) ||
      Number(b.host.live) - Number(a.host.live) ||
      (b.host.at || 0) - (a.host.at || 0))[0]).ticket;
    // The newest holder any computer names stays on the card (T-1663).
    let claim;
    for (const v of versions) {
      const c = { ticket: v.ticket, live: v.host.live, at: v.host.at };
      if (newerClaim(c, claim)) claim = c;
    }
    if (!claim || sameClaim(claim.ticket, card)) return card;
    const { holder_device, holder_since_ms, ...rest } = card;
    const held = { ...rest, holder_device: claim.ticket.holder_device,
      ...(holderSince(claim.ticket) && { holder_since_ms: claim.ticket.holder_since_ms }) };
    // Another holder than the card's: the card's seat was the superseded
    // one's, so only the claiming card's seat rides, where it has one.
    return sameHolder(claim.ticket, card) ? held : seatFrom(held, claim.ticket);
  });
  return { reply: { ...lead.reply, tickets }, owners, lead: lead.key };
}

// The computer a start goes to when several are awake: the one the person
// picked last, while it is awake, else the awake one running fewest agents.
export function pickStartHost(hosts, preferred) {
  const awake = hosts.filter((h) => h.live);
  if (!awake.length) return undefined;
  if (preferred && awake.some((h) => h.key === preferred)) return preferred;
  const running = (h) => (h.reply?.tickets || []).filter((t) => t.agent && !["sleeping", "exited"].includes(t.agent.state)).length;
  return [...awake].sort((a, b) => running(a) - running(b))[0].key;
}

// The board's computer marks (`MacBook · Running`): none for a board on one
// computer, so its page is as it always was.
export function hostChips(hosts) {
  if (hosts.length <= 1) return [];
  return hosts.map((h) => {
    const mine = (h.reply?.tickets || []).filter((t) => t.agent);
    const state = !h.live
      ? "Asleep"
      : mine.some((t) => t.agent.state === "needs attention" || t.hand)
        ? "Needs you"
        : mine.some((t) => !["sleeping", "exited", "idle"].includes(t.agent.state))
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
  const boards = new Map();
  const notes = new Map();
  const pages = new Map();
  for (const { host, items } of shelves)
    for (const item of items || []) {
      const it = { ...item, host };
      if (it.kind === "board") {
        // The newest frame is that computer's board, each ticket with the
        // newest holder any of its frames names (T-1667).
        const was = boards.get(host);
        if (!was) boards.set(host, it);
        else if (it.at > was.at) boards.set(host, { ...it, board: withNewerHolders(it.board, it.at, was.board, was.at) });
        else boards.set(host, { ...was, board: withNewerHolders(was.board, was.at, it.board, it.at) });
      } else if (it.kind === "notes") {
        if (!notes.has(it.ticket) || it.at > notes.get(it.ticket).at) notes.set(it.ticket, it);
      } else if (it.kind === "transcript") {
        const k = `${it.ticket}\n${it.session}`;
        if (!pages.has(k) || it.at > pages.get(k).at) pages.set(k, it);
      }
    }
  return [...[...boards.values()].sort((a, b) => b.at - a.at), ...notes.values(), ...pages.values()];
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
      }
    const started = [];
    members.forEach((m, i) => {
      let h = this.hosts.get(m.key);
      if (!h) {
        h = { key: m.key, pin: m.pin, device: m.device, name: m.name, conn: i === 0 ? base : this.make(m.key), reply: undefined, at: 0, fresh: false };
        this.hosts.set(m.key, h);
        if (i > 0) started.push(h);
      }
      Object.assign(h, { pin: m.pin, device: m.device || h.device, name: m.name || h.name });
      if (i === 0) h.conn = base;
    });
    this.primary = members[0]?.key;
    return started;
  }
  stop(base) {
    for (const h of this.hosts.values()) if (h.conn !== base) h.conn?.stop();
    this.hosts.clear();
    this.owners.clear();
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
    Object.assign(h, { reply, at, fresh: true });
    if (hex(reply.host_device)) h.device = reply.host_device;
    if (typeof reply.host_name === "string" && reply.host_name.trim()) h.name = reply.host_name.trim();
  }
  // A computer's board from memory or the shelf: known, not awake.
  // Whether it was newer than what the page held for that computer, or
  // gave it a newer holder (T-1667): an older memory is not laid, but a
  // holder it names later than the held board does stays, either way round.
  // An awake answer is the daemon's word, and no memory changes it, however
  // new its moment (a terminal's clock can run ahead of this page's).
  remembered(key, reply, at) {
    const h = this.hosts.get(key);
    if (!h || h.revoked || h.fresh) return false;
    if (h.reply && h.at >= at) {
      const kept = withNewerHolders(h.reply, h.at, reply, at);
      if (kept === h.reply) return false;
      h.reply = kept;
      return true;
    }
    Object.assign(h, { reply: h.reply ? withNewerHolders(reply, at, h.reply, h.at) : reply, at, fresh: false });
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
  // Whether `session` on ticket `id` is another computer's than `key`'s
  // (T-1667): `key`'s own board does not show it and another computer's
  // does, so it is never sealed to `key`.
  seatedElsewhere(id, key, session) {
    const shows = (h) => {
      const t = h.reply?.tickets?.find((x) => x?.id === id);
      return !!session && [t?.agent?.session, t?.stopped?.session].includes(session);
    };
    const hosts = this.list();
    const mine = hosts.find((h) => h.key === key);
    return !(mine && shows(mine)) && hosts.some((h) => h.key !== key && shows(h));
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
