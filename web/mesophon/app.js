// Boot: load the Wasm crypto and the device identity, then hand the page to
// the store and the view. Window-level events are wired here and nowhere else.
import init, { Browser } from "./pkg/mesimon_web.js";
import { openIdentity } from "./identity.js";
import { Store } from "./store.js";
import { html, render } from "./html.js";
import { App } from "./shell.js";
import { paintBar } from "./themes.js";
import { followViewport } from "./viewport.js";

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
// Let CSS :active feedback paint under a touch on iOS Safari (T-1925).
document.addEventListener("touchstart", () => {}, { passive: true });
// A control acts only on a press that began on it (T-1900): below.
guardPresses(window);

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
// "The same control" (`sameControl`): the same node, inside the same board
// objects. A board object says what it is on its element (`data-acts-on`,
// a JSON array: a hand by ticket, id and revision; a permission, a dialog,
// a trust request by ticket and request), and the chain of them around a
// control is compared whole, so a press on permission A's Approve never
// acts for request B behind the same node. A control that is drawn anew
// while a press is down (a hand's editor across a connection check) keeps
// the press only with its own action id (`data-press`), compared with that
// chain: never words, labels or places, which change under a press (a
// Copy's "Copied", a ticket's title) or repeat (two Copy buttons).
//
// Not covered, on purpose: a click with no pointer press (Enter, Space, a
// screen reader's activate, a script's `click()`), which the browser aims
// at the control itself and which leaves a held press alone; a press that
// began on a control and is released on it after it moved; anything that
// acts on other events than click (the hand chip's touch release, swipes,
// drags, keys); fields, whose focus is not an action. Its known limit: a
// contact wide enough to touch two neighbours begins on both.
const CONTROLS = [
  "button", "a[href]", "summary", "select",
  "input:is([type=button], [type=submit], [type=reset], [type=checkbox], [type=radio], [type=image])",
  ":is([role=button], [role=link], [role=tab], [role=radio], [role=checkbox], [role=switch], [role=option], [role=menuitem])",
].join(", ");
const SCOPE = "[data-acts-on]";

function controlOf(el) {
  if (!el?.closest) return null;
  const own = el.closest(CONTROLS);
  if (own) return own;
  const target = el.closest("label")?.control;
  return target?.matches(CONTROLS) ? target : null;
}

// What a control is: its node, the board objects around it, innermost
// first, each as its element says it, and its own action id if it has one.
function pressOf(node) {
  const scope = [];
  for (let s = node.closest(SCOPE); s; s = s.parentElement?.closest(SCOPE)) scope.push(s.dataset.actsOn);
  return { node, scope, action: node.dataset.press || null };
}
const sameControl = (began, now) =>
  began.scope.length === now.scope.length && began.scope.every((object, i) => object === now.scope[i]) &&
  (began.node === now.node || (began.action !== null && began.action === now.action));

// What a press covers: the point, and for a touch its contact's corners and
// edges (half its width and height, as the event reports them).
function pressedAt(doc, event) {
  const found = new Map();
  const rx = event.pointerType === "touch" ? Math.max(0, (event.width || 0) / 2) : 0;
  const ry = event.pointerType === "touch" ? Math.max(0, (event.height || 0) / 2) : 0;
  const points = [[0, 0]];
  if (rx || ry) for (const dx of [-rx, 0, rx]) for (const dy of [-ry, 0, ry]) if (dx || dy) points.push([dx, dy]);
  for (const control of [controlOf(event.target), ...points.map(([dx, dy]) => controlOf(doc.elementFromPoint(event.clientX + dx, event.clientY + dy)))])
    if (control && !found.has(control)) found.set(control, pressOf(control));
  return [...found.values()];
}

function guardPresses(win) {
  const doc = win.document;
  // The press in progress: what it began on. Cleared by the click it makes,
  // or by a cancelled touch or a drag, which make none (on WebKit a card's
  // drag left standing refused the next click, opening a ticket).
  let press = null;
  win.addEventListener("pointerdown", (event) => {
    if (!event.isPrimary) return;
    press = { controls: pressedAt(doc, event), began: event.timeStamp };
  }, true);
  win.addEventListener("pointercancel", (event) => {
    if (event.isPrimary) press = null;
  }, true);
  win.addEventListener("dragstart", () => { press = null; }, true);
  // A click follows its release at once; a press with none (a release off
  // the page, a gesture the engine kept) is forgotten soon after.
  win.addEventListener("pointerup", (event) => {
    if (!event.isPrimary) return;
    const was = press;
    win.setTimeout(() => { if (press === was) press = null; }, 1000);
  }, true);
  win.addEventListener("click", (event) => {
    // `detail` counts the pointer's clicks: a keyboard's or a script's click
    // has none, is not this press's, and leaves it for the release.
    store.sendPress = undefined;
    if (!event.detail) return;
    const down = press;
    press = null;
    const control = controlOf(event.target);
    if (!control) return;
    const cancel = () => {
      event.preventDefault();
      event.stopImmediatePropagation();
    };
    // A second press can start on Stop, retry, mail or a replacement
    // session's launch. Only the two composer buttons share this guard.
    const at = down?.began ?? event.timeStamp;
    const guard = store.sendGuard;
    if (guard && at < guard.until && guard.board === store.active?.pin.board &&
        (control.id === "send" || control.id === "stop") &&
        control.closest(SCOPE)?.dataset.actsOn === JSON.stringify(["composer", guard.ticket])) return cancel();
    const now = pressOf(control);
    if (down && !down.controls.some(p => sameControl(p, now))) return cancel();
    // The submit default action follows click. requestSubmit() from the
    // keyboard has no submitter and must never borrow a pointer's clock.
    if (control.id === "send") store.sendPress = at;
  }, true);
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
}
