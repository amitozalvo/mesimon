// Device keys and paired boards share one atomic IndexedDB record. Beside it,
// per grant: the last board it saw (titles, columns, tags and agent states,
// never output, prompts or tool input), the tickets this browser sent it, and
// the notes it read and the edits it sent (T-532), and the words for its
// agents waiting for the terminal (T-881), and the board's other computers
// its hosts named, with their pins and their last boards (T-1618). Revoke
// and forget drop them all.
const remembered = ["board:", "sent:", "notes:", "prompts:", "peers:"];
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
    savePeers: async (board, value) => {
      const { mergePeerRecords } = await import("./cluster.js");
      await run("readwrite", (store) => {
        const key = `peers:${board}`;
        const read = store.get(key);
        read.onsuccess = () => store.put(mergePeerRecords(read.result, value), key);
        return read;
      });
      return `peers:${board}`;
    },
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
