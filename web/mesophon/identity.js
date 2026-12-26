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

const promptRange = (board) => {
  const prefix = board ? `prompts:${board}:` : "prompts:";
  return IDBKeyRange.bound(prefix, prefix + "￿");
};
const grants = (identity) => new Map((identity?.boards || []).filter(b => !b.revoked)
  .map(b => [b.pin.board, b.pin.grant]));

// An older page forgets only the exact key. Sweep even boards that won't
// be opened again, including when this page returns from the background.
function sweepPrompts(store, allowed, board) {
  const keys = store.getAllKeys(promptRange(board));
  keys.onsuccess = () => {
    for (const key of keys.result) {
      const [, id, grant] = key.split(":");
      if (!allowed.has(id) || (grant && grant !== allowed.get(id))) store.delete(key);
    }
  };
}

// Serialize changes to individual envelopes, never replacing another tab's
// list with this tab's snapshot. A moved id wins over an old page's copy.
function promptTransaction(store, board, grant, change) {
  const result = { result: null };
  const identity = store.get("identity");
  identity.onsuccess = () => {
    const allowed = grants(identity.result);
    const key = `prompts:${board}`;
    sweepPrompts(store, allowed, board);
    if (!allowed.has(board)) store.delete(key);
    if (!grant || allowed.get(board) !== grant) return;
    const paired = key + ":" + grant;
    const legacy = store.get(key);
    const kept = store.get(paired);
    kept.onsuccess = () => {
      const items = new Map();
      for (const i of [...(legacy.result?.items || []), ...(kept.result?.items || [])])
        if (i && (!i.grant || i.grant === grant)) items.set(i.id, i);
      if (change) {
        const { id, item } = change;
        const previous = items.get(id);
        if (!item) items.delete(id);
        else {
          // A delayed deposit or queue receipt cannot demote a newer result.
          const stages = ["local", "relay", "queued", "starting", "awaiting_delivery", "submitted", "unknown", "returned"];
          if (!previous || stages.indexOf(item.status) >= stages.indexOf(previous.status))
            items.set(id, { ...item, grant });
        }
      }
      const all = [...items.values()];
      const pending = [], answered = [];
      for (const item of all)
        (!item.helper && ["local", "relay"].includes(item.status) ? pending : answered).push(item);
      if (change || pending.length !== (legacy.result?.items?.length || 0) ||
          answered.length !== (kept.result?.items?.length || 0)) {
        for (const [at, rows] of [[key, pending], [paired, answered]]) {
          if (rows.length) store.put({ items: rows }, at);
          else store.delete(at);
        }
      }
      result.result = { items: all };
    };
  };
  return result;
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
  // A preference save from a stale tab cannot undo a forget or re-pair.
  let known;
  return {
    read: () => run("readwrite", (s) => {
      const read = s.get("identity");
      read.onsuccess = () => {
        known = grants(read.result);
        sweepPrompts(s, known);
      };
      return read;
    }),
    checkPairings: () => run("readwrite", (s) => {
      const read = s.get("identity");
      read.onsuccess = () => sweepPrompts(s, grants(read.result));
      return read;
    }),
    save: (identity) => {
      const next = structuredClone(identity);
      const before = known;
      known = grants(next);
      return run("readwrite", (s) => {
        const read = s.get("identity");
        read.onsuccess = () => {
          const current = grants(read.result);
          if (before && (before.size !== current.size ||
              [...before].some(([board, grant]) => !current.has(board) || current.get(board) !== grant))) {
            s.transaction.abort();
            return;
          }
          const allowed = grants(next);
          for (const [board, grant] of current) {
            if (!allowed.has(board) || grant !== allowed.get(board)) {
              s.delete("prompts:" + board);
              s.delete(promptRange(board));
            }
          }
          s.put(next, "identity");
        };
        return read;
      });
    },
    readBoard: (board) => run("readonly", (s) => s.get(`board:${board}`)),
    saveBoard: (board, value) =>
      run("readwrite", (s) => s.put(value, `board:${board}`)),
    readSent: (board) => run("readonly", (s) => s.get(`sent:${board}`)),
    saveSent: (board, value) =>
      run("readwrite", (s) => s.put(value, `sent:${board}`)),
    readNotes: (board) => run("readonly", (s) => s.get(`notes:${board}`)),
    saveNotes: (board, value) =>
      run("readwrite", (s) => s.put(value, `notes:${board}`)),
    readPrompts: (board, grant) =>
      run("readwrite", (s) => promptTransaction(s, board, grant)),
    savePrompts: (board, grant, change) =>
      run("readwrite", (s) => promptTransaction(s, board, grant, change)),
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
    // One transaction, so another open page's save cannot fall between the
    // read and the write (T-2117). `change` returns nothing to leave it alone.
    changePush: (change) => run("readwrite", (s) => {
      const read = s.get("push");
      read.onsuccess = () => {
        const next = change(read.result);
        if (next) s.put(next, "push");
      };
      return read;
    }),
    dropPush: () => run("readwrite", (s) => s.delete("push")),
    // One board's memory, or every board's when none is named.
    dropBoards: (board) => {
      const grant = known?.get(board);
      return run("readwrite", (s) => {
        const read = s.get("identity");
        read.onsuccess = () => {
          const current = grants(read.result);
          if (board && current.has(board) && current.get(board) !== grant) return;
          if (board) s.delete(promptRange(board));
          for (const prefix of remembered)
            s.delete(board ? IDBKeyRange.only(prefix + board) : IDBKeyRange.bound(prefix, prefix + "￿"));
        };
        return read;
      });
    },
  };
}
