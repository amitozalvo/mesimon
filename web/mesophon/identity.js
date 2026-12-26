// Device keys and paired boards share one atomic IndexedDB record. Beside it,
// per grant: the last board it saw (titles, columns, tags and agent states,
// never output, prompts or tool input), the tickets this browser sent it, and
// the notes it read and the edits it sent (T-532), and the words for its
// agents waiting for the terminal (T-881), and the board's other computers
// its hosts named, with their pins and their last boards (T-1618). Revoke
// and forget drop them all.
import { isMoment, joinRosters } from "./cluster.js";

const remembered = ["board:", "sent:", "notes:", "prompts:", "peers:"];
const cmp = (a, b) => (a > b) - (a < b);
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

export async function openIdentity() {
  const db = await new Promise((resolve, reject) => {
    const req = indexedDB.open("mesophon", 1);
    req.onupgradeneeded = () => req.result.createObjectStore("device");
    req.onerror = () => reject(req.error);
    req.onsuccess = () => resolve(req.result);
  });
  const run = (mode, act) =>
    new Promise((resolve, reject) => {
      const tx = db.transaction("device", mode);
      const req = act(tx.objectStore("device"));
      tx.oncomplete = () => resolve(req.result);
      tx.onerror = tx.onabort = () => reject(tx.error);
    });
  return {
    read: () => run("readonly", (s) => s.get("identity")),
    save: (identity) => run("readwrite", (s) => s.put(identity, "identity")),
    readBoard: (board) => run("readonly", (s) => s.get(`board:${board}`)),
    saveBoard: (board, value) =>
      run("readwrite", (s) => s.put(value, `board:${board}`)),
    readSent: (board) => run("readonly", (s) => s.get(`sent:${board}`)),
    saveSent: (board, value) =>
      run("readwrite", (s) => s.put(value, `sent:${board}`)),
    readNotes: (board) => run("readonly", (s) => s.get(`notes:${board}`)),
    saveNotes: (board, value) =>
      run("readwrite", (s) => s.put(value, `notes:${board}`)),
    readPrompts: (board) => run("readonly", (s) => s.get(`prompts:${board}`)),
    savePrompts: (board, value) =>
      run("readwrite", (s) => s.put(value, `prompts:${board}`)),
    readPeers: (board) => run("readonly", (s) => s.get(`peers:${board}`)),
    savePeers: (board, value) =>
      run("readwrite", (store) => {
        const key = `peers:${board}`;
        const read = store.get(key);
        read.onsuccess = () => store.put(mergePeerRecords(read.result, value), key);
        return read;
      }).then(() => `peers:${board}`),
    readPush: () => run("readonly", (s) => s.get("push")),
    savePush: (value) => run("readwrite", (s) => s.put(value, "push")),
    dropPush: () => run("readwrite", (s) => s.delete("push")),
    // One board's memory, or every board's when none is named.
    dropBoards: (board) =>
      run("readwrite", (s) => {
        let last;
        for (const prefix of remembered)
          last = s.delete(
            board
              ? IDBKeyRange.only(`${prefix}${board}`)
              : IDBKeyRange.bound(prefix, `${prefix}￿`),
          );
        return last;
      }),
  };
}
