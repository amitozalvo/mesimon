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
// Which build this page runs (T-1866), and whether the person has words or
// a choice under way that a reload to a newer one would lose.
store.halfWritten = () =>
  [...document.querySelectorAll("textarea, input")].some((el) =>
    el.type === "file" ? el.files?.length > 0 : !["radio", "checkbox", "hidden", "range"].includes(el.type) && el.value.trim() !== "") ||
  !!document.querySelector(".hand-editor, dialog[open]:not(#settings-sheet)");
if (document.documentElement.dataset.page === "kept") store.keptBuild();
store.readBuild();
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
