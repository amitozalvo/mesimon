// Boot: load the Wasm crypto and the device identity, then hand the page to
// the store and the view. Window-level events are wired here and nowhere else.
import init, { Browser } from "./pkg/mesimon_web.js";
import { openIdentity } from "./identity.js";
import { Store } from "./store.js";
import { html, render } from "./html.js";
import { App } from "./shell.js";
import { paintBar } from "./themes.js";
import { controlMoved, followViewport, pressAllowed, TAP_WAIT_MS } from "./viewport.js";

const store = new Store(Browser);
try {
  store.theme = localStorage.getItem("mesophon-theme") || "terminal";
  store.lastWorn = localStorage.getItem("mesophon-worn") || "";
  store.density = localStorage.getItem("mesophon-density") === "comfortable" ? "comfortable" : "compact";
  store.rail = localStorage.getItem("mesophon-sidebar") === "rail";
  store.haptics = localStorage.getItem("mesophon-haptics") !== "off";
  // The Chat or Terminal choice (T-1208). The raw switch's own key from
  // before it meant something else, and is dropped (T-1219).
  localStorage.removeItem("mesophon-output");
  store.outputView = localStorage.getItem("mesophon-view") === "raw" ? "raw" : "chat";
  // The computer a start went to last, on a board on several (T-1618).
  store.startOn = localStorage.getItem("mesophon-host") || undefined;
} catch {
  /* System appearance remains usable when preferences are unavailable. */
}
document.documentElement.dataset.theme = store.worn;
paintBar(document, (store.barWorn = store.worn));
document.documentElement.dataset.density = store.density;
// Opened from the service worker's kept copy (sw.js), not from the relay:
// it shows what this browser remembers and talks to nothing until the
// relay's own page can be had (T-497).
store.kept = document.documentElement.dataset.page === "kept";

followViewport();
matchMedia("(max-width: 700px)").addEventListener("change", (e) => { if (e.matches) store.clearHiddenSearch(); });
// Let CSS :active feedback paint under a touch on iOS Safari (T-1925).
document.addEventListener("touchstart", () => {}, { passive: true });
// A control acts only on a press that began on it (T-1900), and ignores taps
// for 500 ms after it appears or moves (T-1939): below.
const markBooted = guardPresses(window);
store.resumeVisible = (ticket, started) => {
  const button = document.querySelector(`#tickets .ticket[data-id="${CSS.escape(ticket)}"]`);
  const card = button?.closest(".stopped") || (started && button);
  if (!card) return false;
  const list = card.closest("#tickets").getBoundingClientRect();
  const r = card.getBoundingClientRect();
  return r.height > 0 && r.top < list.bottom && r.bottom > list.top;
};

render(html`<${App} store=${store} />`, document.getElementById("app"));

addEventListener("hashchange", () => {
  const link = new URLSearchParams(location.hash.slice(1));
  if (link.has("pair")) store.pairFromLink(link.get("pair"));
  else store.navigateTicket(link.get("board"), link.get("ticket"));
});
addEventListener("popstate", (event) => store.popstate(event.state));
addEventListener("keydown", (event) => {
  if (event.key !== "Escape") return;
  if (store.boardMenuOpen) {
    store.openBoardMenu(false);
    document.getElementById("board-picker")?.focus();
  } else if (store.sheetOpen) {
    store.openSheet(false);
    document.getElementById("board-menu")?.focus();
  } else if (store.needsOpen) {
    store.openNeeds(false);
    document.getElementById("needs-mark")?.focus();
  }
});
// The board picker (T-510) closes on a press anywhere else.
addEventListener("pointerdown", (event) => {
  if (store.boardMenuOpen && !event.target.closest?.("#board-picker, #board-list")) store.openBoardMenu(false);
  // So does the needs-you list (T-1598).
  if (store.needsOpen && !event.target.closest?.("#needs-mark, #needs-sheet")) store.openNeeds(false);
});
for (const event of ["focus", "blur"]) addEventListener(event, () => store.foreground());
addEventListener("online", () => store.setOnline(true));
addEventListener("offline", () => store.setOnline(false));
document.addEventListener("visibilitychange", () => store.visibility());
// Which build this page runs (T-1866).
if (document.documentElement.dataset.page === "kept") store.keptBuild();
store.readBuild(true);
setInterval(() => store.tick(), 2000);
// A browser that can put the page on the home screen says so once; the
// Settings button asks for it when the person does.
addEventListener("beforeinstallprompt", (event) => {
  event.preventDefault();
  store.installable(event);
});
addEventListener("appinstalled", () => store.installable(undefined, true));
// The kept copy for opening with no signal. A browser without service
// workers, or one that refuses this one, just has no offline page.
navigator.serviceWorker?.register("./sw.js").catch(() => {});

// A control acts only on a press that began on it (T-1900). When the page
// moves between a finger or a button going down and coming up, the
// browser's click lands on whatever is under the pointer at the end: a
// hand's Send a note grew under, Jump to latest where a withdrawn hand's
// Send was, a permission's Approve when the snapshot put another request
// behind it. One rule for the whole page, wired once here, so no control
// carries its own guard. It lives in this module, not one of its own: a
// worker from before it renews the copy kept for no signal from its own
// file list, so a module that list lacks would leave that copy unable to
// load (T-1900 review, `releaseGraphOn`).
//
// A pointer press records what it began on: the control at its point and,
// for a touch, any within the contact's own size (an engine may give a tap
// near a button to that button). A pointer's click on a control not among
// them is dropped before any handler hears it, with its default action (a
// link, a radio, a label's forward).
//
// A stable action in a scope survives remounts. An unmarked control
// (e.g. one of several Copy buttons) is local to its node. Never use
// changing words or counts to decide what a press meant.
//
// Not covered, on purpose: a click with no pointer press (Enter, Space, a
// screen reader's activate, a script's `click()`), which the browser aims
// at the control itself; anything that acts on other events than click;
// tabs, local form toggles and the first list mount. Action buttons
// ignore pointer taps and fade in for 500 ms after appearing or moving;
// cards, .need-more and Back ignore pointer taps for 500 ms after moving or
// uncovering (and .need-more when newly mounted into a live list).
const CONTROLS = [
  "button", "a[href]", "summary", "select",
  "input:is([type=button], [type=submit], [type=reset], [type=checkbox], [type=radio], [type=image])",
  ":is([role=button], [role=link], [role=tab], [role=radio], [role=checkbox], [role=switch], [role=option], [role=menuitem])",
].join(", ");
const SCOPE = "[data-acts-on]";
const LOCAL_SWITCH = [
  ".option-pick",
  '.chat-hand-lower:is(.chat-hand-see, [data-press="open"], [data-press="report"])',
  '.hand-editor :is([data-press="clarify"], [data-press="reply"], [data-press="close"], [data-press="back"], [data-press="reopen"]), .decision-close',
  ".hand-link .btn, .attach-item, #rename-cancel, .stuck-copy, #find-sent, #new-ticket, .start-agent, #add-note, .notes-add, .note-pic-add, .side-board-no",
  ':is([data-press="archive-ask"], [data-press="archive-cancel"], [data-press="delete-ask"], [data-press="undo-ask"], [data-press="undo-cancel"])',
  '#proposal-sheet :is(.proposal-line-show, [data-press="clarify"], [data-press="clarify-back"], [data-press="edit-note"], [data-press="disarm"], [data-press="diff"], [data-press="apply-note"], [data-press="reject-note"])',
  '#settings-back, #card-done, #needs-close, #cancel-pair, dialog.compose .compose-head .btn-quiet:not([type="submit"]):not(#settings-done)',
].join(", ");
const ACTION_CONTROLS = `:is(.btn, .option, #deny-why, #keys-send, .chat-hand-lower):not(${LOCAL_SWITCH})`;
const MOVE_CONTROLS = '.ticket, .need-open, .need-more, #back, .hand-editor [data-press="reply"], [data-press="archive-ask"]';
const GUARDED_CONTROLS = `${ACTION_CONTROLS}, ${MOVE_CONTROLS}`;
const SUBMIT_CONTROLS = 'button[type="submit"],[data-press="submit"],[data-press="send-words"],[data-press="send"],[data-press="send-question"],[data-press="approve"],[data-press="apply"],[data-press="apply-arm"],[data-press="apply-confirm"],[data-press="reject"],[data-press="reject-proposal"]';
const OVERLAYS = "dialog[open], .toast-body, #sidebar.open, .scrim, #needs-sheet, #latest, #attach-menu, " +
  '#board-list, .detail-scrim, #shell[data-mode="board"][data-detail="true"] #detail';
const NEED_FG = ":is(.need-body, .need-actions) :is(button, a, input, textarea, select, pre, code, .need-code)";
const ENTRANCE_ANIMS = new Set(["sheet", "rise", "drop", "swap-in"]);

function controlOf(el) {
  if (!el?.closest) return null;
  const own = el.closest(CONTROLS);
  if (own) return own;
  const target = el.closest("label")?.control;
  return target?.matches(CONTROLS) ? target : null;
}

const ids = new WeakMap();
let serial = 0;
function nodeId(node) {
  if (!ids.has(node)) ids.set(node, ++serial);
  return ids.get(node);
}

function scopeKeyOf(node) {
  const scope = [store.active?.pin.board];
  for (let s = node.closest(SCOPE); s; s = s.parentElement?.closest(SCOPE)) {
    scope.push(s.dataset.actsOn);
    if (s.dataset.session) scope.push(s.dataset.session);
  }
  return JSON.stringify(scope);
}

function pressKey(node) {
  return JSON.stringify([scopeKeyOf(node), node.dataset.press || node.id || node.dataset.mode || nodeId(node)]);
}

function boxOf(node) {
  const label = node.closest("label");
  return label?.control === node ? label : node.matches?.(".need-rich > .need-open") ? node.parentElement : node;
}

function overlapArea(a, b) {
  const w = Math.min(a.right, b.right) - Math.max(a.left, b.left);
  const h = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
  return w > 0 && h > 0 ? w * h : 0;
}

function editorNodeOf(node) {
  return node.closest(".hand-editor, .proposal-clarify, .proposal-actions, #attention, form");
}

function guardPresses(win) {
  const doc = win.document;
  const states = new WeakMap(), scrollerPrev = new WeakMap(), editedScopes = new Set();
  let prevByKey = new Map(), tracked = new Set();
  let booted = false, prevListKey = "", raf = 0, dirtyAt, press = null;

  const clearWait = (node, st) => {
    if (st?.timer) win.clearTimeout(st.timer);
    if (node.hasAttribute?.("data-wait")) node.removeAttribute("data-wait");
  };
  const syncNow = () => {
    if (raf) { win.cancelAnimationFrame(raf); raf = 0; }
    const mutated = dirtyAt !== undefined;
    const stamp = dirtyAt ?? win.performance.now();
    dirtyAt = undefined;
    syncLayout(stamp, null, mutated);
  };

  function syncLayout(stamp = win.performance.now(), settledRoot = null, mutated = true) {
    const entering = [];
    for (const anim of doc.getAnimations?.() || []) {
      if (ENTRANCE_ANIMS.has(anim.animationName) && anim.playState === "running" && anim.effect?.target) {
        entering.push(anim.effect.target);
      }
    }
    const scrollerCache = new Map(), nextScrollers = [];
    function scrollerInfo(el) {
      if (!el || el === doc.body || el === doc.documentElement) return { sx: 0, sy: 0, clamped: false };
      if (scrollerCache.has(el)) return scrollerCache.get(el);
      let { sx, sy, clamped } = scrollerInfo(el.parentElement);
      const st = win.getComputedStyle(el);
      if (/(auto|scroll)/.test(`${st.overflow || ""}${st.overflowX || ""}${st.overflowY || ""}`)) {
        const cur = { x: el.scrollLeft, y: el.scrollTop, w: el.scrollWidth, h: el.scrollHeight, cw: el.clientWidth, ch: el.clientHeight };
        const old = scrollerPrev.get(el);
        if (old && (old.x !== cur.x || old.y !== cur.y) && (old.w !== cur.w || old.h !== cur.h || old.cw !== cur.cw || old.ch !== cur.ch)) clamped = true;
        sx += cur.x; sy += cur.y;
        nextScrollers.push([el, cur]);
      }
      const res = { sx, sy, clamped };
      scrollerCache.set(el, res);
      return res;
    }

    const layers = [], layerSet = new Set();
    for (const layer of doc.querySelectorAll(OVERLAYS)) {
      const lbox = layer.getBoundingClientRect();
      if (lbox.width <= 0 || lbox.height <= 0) continue;
      layers.push([layer, lbox]);
      layerSet.add(layer);
    }

    const visible = [];
    let hasList = false;
    for (const node of doc.querySelectorAll(GUARDED_CONTROLS)) {
      const box = boxOf(node), r = box.getBoundingClientRect();
      if (r.width <= 0 || r.height <= 0 || win.getComputedStyle(node).visibility !== "visible") {
        clearWait(node, states.get(node));
        states.delete(node);
        continue;
      }
      if (!hasList && node.classList?.contains("ticket") && node.closest("#tickets")) hasList = true;
      visible.push([node, box, r]);
    }
    const ticketsBox = doc.getElementById?.("tickets")?.getBoundingClientRect();
    const ticketsHidden = !!ticketsBox && (ticketsBox.width <= 0 || ticketsBox.height <= 0);
    const modeKey = ticketsHidden ? "" : `${store.active?.pin.board || ""}:${doc.getElementById?.("shell")?.dataset?.mode || ""}:${store.board?.column || ""}:${store.board?.cached ? "cached" : "live"}`;
    const listMounted = !ticketsHidden && (hasList || !!store.board);
    const firstList = listMounted && modeKey !== prevListKey;
    if (firstList) prevByKey.clear();

    const seen = new Set(), nextByKey = new Map();
    for (const [node] of visible) seen.add(node);
    for (const [node, box, r] of visible) {
      const isAction = !!node.matches?.(ACTION_CONTROLS);
      const isRichOpen = !isAction && !!node.classList?.contains("need-open");
      const ticketId = !isAction && node.classList?.contains("ticket") ? node.dataset?.id : undefined;
      const isPlainCard = !!ticketId && !isRichOpen;
      const key = ticketId ? `ticket:${store.active?.pin.board || ""}:${ticketId}` : pressKey(node);
      let prev = states.get(node);
      if (!prev) {
        const old = prevByKey.get(key);
        if (old && !seen.has(old[0])) prev = old[1];
      }
      const w = box.offsetWidth || r.width, h = box.offsetHeight || r.height;
      let cx = (r.left + r.right) / 2, cy = (r.top + r.bottom) / 2;
      const anc = !isPlainCard && !isRichOpen ? box.parentElement?.closest?.(".ticket.card, .need-rich") : null;
      if (anc && anc.offsetWidth > 0 && anc.offsetHeight > 0) {
        const ar = anc.getBoundingClientRect();
        if (ar.width > 0 && Math.abs(ar.width - anc.offsetWidth) > 1) cx = (ar.left + ar.right) / 2 + (cx - (ar.left + ar.right) / 2) * (anc.offsetWidth / ar.width);
        if (ar.height > 0 && Math.abs(ar.height - anc.offsetHeight) > 1) cy = (ar.top + ar.bottom) / 2 + (cy - (ar.top + ar.bottom) / 2) * (anc.offsetHeight / ar.height);
      }
      const ox = isPlainCard ? cx - w / 2 : cx, oy = isPlainCard ? cy - h / 2 : cy;
      const ow = isPlainCard ? 0 : w, oh = isPlainCard ? 0 : h;
      const { sx, sy, clamped } = scrollerInfo(box.parentElement);
      const modal = node.closest("dialog[open]"), overlays = new Set();
      for (const [layer, lbox] of layers) {
        if (layer.contains(node) || (modal && layer !== modal && !modal.contains(layer))) continue;
        if ((layer.matches?.(".scrim") && node.closest("#sidebar")) || (layer.matches?.(".detail-scrim") && node.closest("#detail"))) continue;
        if (overlapArea(r, lbox) > 1) overlays.add(layer);
      }
      let fgArea = 0;
      const rich = isRichOpen ? (box !== node ? box : node.closest?.(".need-rich")) : null;
      if (rich) {
        for (const fg of rich.querySelectorAll(NEED_FG)) {
          const fr = fg.getBoundingClientRect();
          if (fr.width > 0 && fr.height > 0) fgArea += (fg.offsetWidth || fr.width) * (fg.offsetHeight || fr.height);
        }
      }
      let uncovered = false;
      if (prev) {
        if (fgArea < prev.fgArea - 1 || (isPlainCard && (prev.richOpen || w < prev.rawW - 1.5 || h < prev.rawH - 1.5))) uncovered = true;
        else for (const oldLayer of prev.overlays) if (!layerSet.has(oldLayer)) { uncovered = true; break; }
      }

      const curr = { key, richOpen: isRichOpen, rawW: w, rawH: h, screen: { cx: ox, cy: oy, w: ow, h: oh }, content: { cx: ox + sx, cy: oy + sy, w: ow, h: oh }, clamped, uncovered, overlays, fgArea };
      const inEntering = entering.some((root) => root.contains?.(node));
      const settling = !!prev && prev.key === key && !uncovered &&
        (inEntering || !!settledRoot?.contains?.(node) || (prev.entering && !inEntering && !mutated));
      const appears = isAction || !!node.classList?.contains("need-more");
      const moved = !settling && (appears ? controlMoved(prev, curr) : (!!prev && controlMoved(prev, curr)));
      const shouldWait = booted && !(firstList && node.closest("#tickets")) && moved;
      const readyFrom = shouldWait ? stamp : prev ? prev.at : -TAP_WAIT_MS;
      const ed = isAction && node.matches?.(SUBMIT_CONTROLS) ? editorNodeOf(node) : null;
      const submitFor = ed ? nodeId(ed) : undefined;
      const edited = ed && editedScopes.has(scopeKeyOf(ed)) ? submitFor : undefined;
      let timer = states.get(node)?.timer;

      if (shouldWait) {
        if (timer) { win.clearTimeout(timer); timer = undefined; }
        const left = readyFrom + TAP_WAIT_MS - win.performance.now();
        if (isAction && left > 0 && !edited) {
          if (node.hasAttribute("data-wait")) { node.removeAttribute("data-wait"); void node.offsetWidth; }
          node.setAttribute("data-wait", "");
          timer = win.setTimeout(() => node.removeAttribute("data-wait"), Math.ceil(left));
        } else if (node.hasAttribute?.("data-wait")) node.removeAttribute("data-wait");
      } else if (edited && node.hasAttribute?.("data-wait")) {
        clearWait(node, prev);
        timer = undefined;
      }

      const saved = { ...curr, at: readyFrom, entering: inEntering, submitFor, edited, timer };
      states.set(node, saved);
      nextByKey.set(key, [node, saved]);
    }
    for (const old of tracked) if (!seen.has(old)) { clearWait(old, states.get(old)); states.delete(old); }
    tracked = seen; prevByKey = nextByKey;
    if (listMounted) prevListKey = modeKey;
    else if (modeKey !== prevListKey) prevListKey = "";
    for (const [el, cur] of nextScrollers) scrollerPrev.set(el, cur);
  }

  const scheduleSync = () => {
    if (dirtyAt === undefined) dirtyAt = win.performance.now();
    if (!raf) raf = win.requestAnimationFrame(() => { raf = 0; syncNow(); });
  };
  if (typeof MutationObserver === "function") {
    new MutationObserver((records) => {
      if (!records.every((r) => r.type === "attributes" && r.attributeName === "data-wait")) scheduleSync();
    }).observe(doc.documentElement, { subtree: true, childList: true, attributes: true, characterData: true });
  }
  win.addEventListener("resize", scheduleSync);
  win.visualViewport?.addEventListener("resize", scheduleSync);
  win.addEventListener("animationend", (e) => {
    if (ENTRANCE_ANIMS.has(e.animationName)) {
      if (dirtyAt !== undefined) syncNow();
      syncLayout(win.performance.now(), e.target, false);
    }
  }, true);
  win.visualViewport?.addEventListener("scroll", scheduleSync);

  function pressedAt(event, at) {
    const found = new Set(), sampled = new Set();
    const rx = event.pointerType === "touch" ? Math.max(0, (event.width || 0) / 2) : 0;
    const ry = event.pointerType === "touch" ? Math.max(0, (event.height || 0) / 2) : 0;
    const points = [[0, 0]];
    if (rx || ry) for (const dx of [-rx, 0, rx]) for (const dy of [-ry, 0, ry]) if (dx || dy) points.push([dx, dy]);
    const probe = (control) => {
      if (!control || sampled.has(control)) return;
      sampled.add(control);
      if (pressAllowed(states.get(control), at)) found.add(pressKey(control));
    };
    probe(controlOf(event.target));
    for (const [dx, dy] of points) probe(controlOf(doc.elementFromPoint(event.clientX + dx, event.clientY + dy)));
    return found;
  }

  win.addEventListener("pointerdown", (event) => {
    if (!event.isPrimary) return;
    syncNow();
    press = { controls: pressedAt(event, win.performance.now()), began: event.timeStamp };
  }, true);
  const markEdited = ({ target }) => {
    if (!target?.matches?.('textarea,input:is([type="text"],[type="search"],[type="radio"],[type="checkbox"],:not([type]))') &&
        !target?.closest?.('.option-pick,[data-press="report"]')) return;
    const ed = editorNodeOf(target);
    if (!ed) return;
    editedScopes.add(scopeKeyOf(ed));
    for (const btn of ed.querySelectorAll(SUBMIT_CONTROLS)) {
      const st = states.get(btn);
      if (st && st.submitFor === nodeId(ed)) { st.edited = st.submitFor; clearWait(btn, st); st.timer = undefined; }
    }
  };
  win.addEventListener("input", markEdited, true);
  win.addEventListener("change", markEdited, true);
  win.addEventListener("pointercancel", (event) => { if (event.isPrimary) press = null; }, true);
  win.addEventListener("dragstart", () => { press = null; }, true);
  win.addEventListener("pointerup", (event) => {
    if (!event.isPrimary) return;
    const was = press;
    win.setTimeout(() => { if (press === was) press = null; }, 1000);
  }, true);
  win.addEventListener("click", (event) => {
    store.sendPress = undefined;
    if (!event.detail) return;
    const down = press;
    press = null;
    const control = controlOf(event.target);
    if (!control) return;
    const cancel = () => { event.preventDefault(); event.stopImmediatePropagation(); };
    const at = down?.began ?? event.timeStamp;
    const guard = store.sendGuard;
    if (guard && at < guard.until && guard.board === store.active?.pin.board &&
        (control.id === "send" || control.id === "stop") &&
        control.closest(SCOPE)?.dataset.actsOn === JSON.stringify(["composer", guard.ticket])) return cancel();
    if (down) {
      if (!down.controls.has(pressKey(control))) return cancel();
    } else {
      syncNow();
      if (!pressAllowed(states.get(control), win.performance.now())) return cancel();
    }
    if (control.matches?.('.option-pick,[data-press="report"]')) markEdited({ target: control });
    else if (control.matches?.(ACTION_CONTROLS)) editedScopes.clear();
    if (control.id === "send") store.sendPress = at;
  }, true);

  return () => {
    if (raf) { win.cancelAnimationFrame(raf); raf = 0; }
    dirtyAt = undefined;
    syncLayout(-TAP_WAIT_MS);
    booted = true;
  };
}

try {
  await init();
  const storage = await openIdentity();
  let identity = await storage.read();
  if (!identity) {
    const crypto = new Browser();
    identity = { seed: crypto.seed(), boards: [] };
    crypto.free();
    await storage.save(identity);
  }
  await store.boot(storage, identity);
} catch {
  // The pairing page carries the status line the failure is read from.
  store.screen = "pair";
  store.status =
    "Could not load the browser module or device storage. Check the deployment and browser storage permissions.";
  store.emit();
} finally {
  requestAnimationFrame(markBooted);
}
