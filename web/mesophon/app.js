// A first-time phone can enter a code and commit to connecting while the
// board loads. The Store still owns pairing and sends the one request.
const entry = document.getElementById("first-open");
const app = document.getElementById("app");
const kept = document.documentElement.dataset.page === "kept";

function stylesheet(url) {
  return new Promise((resolve, reject) => {
    const link = document.createElement("link");
    link.rel = "stylesheet";
    link.href = url;
    link.onload = resolve;
    link.onerror = reject;
    document.head.append(link);
  });
}

const device = import("./identity.js").then(async ({ openIdentity }) => {
  const storage = await openIdentity();
  return { storage, identity: await storage.read() };
}).catch(() => undefined);

async function firstOpen() {
  if (kept || !matchMedia("(max-width: 700px)").matches) return;
  const [, { linkCode }, saved] = await Promise.all([
    stylesheet("./entry.css"),
    import("./fields.js"),
    device,
  ]);
  if (!saved || saved.identity?.boards.length) return;

  const form = entry.querySelector("form");
  const code = form.elements.pairingCode;
  const name = form.elements.deviceName;
  const button = form.querySelector("button");
  const status = form.querySelector("[role=status]");
  const details = entry.querySelector("details");
  let qr = "", submitted = false;
  const readLink = () => {
    const link = new URLSearchParams(location.hash.slice(1));
    qr = linkCode(link.get("pair"));
    if (!qr) return;
    history.replaceState(history.state, "", location.pathname + location.search);
    code.value = qr;
    status.textContent = "Code filled in from your terminal’s QR code. Connect to pair.";
    code.disabled = name.disabled = button.disabled = submitted = false;
    button.focus({ preventScroll: true });
  };
  form.addEventListener("input", () => { status.textContent = ""; });
  code.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.isComposing) {
      event.preventDefault();
      form.requestSubmit();
    }
  });
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    if (submitted || !code.value.trim()) return;
    submitted = true;
    code.disabled = name.disabled = button.disabled = true;
    status.textContent = "Getting this phone’s keys ready…";
  });
  addEventListener("hashchange", readLink);
  entry.hidden = false;
  app.hidden = true;
  button.disabled = false;
  readLink();
  return () => {
    removeEventListener("hashchange", readLink);
    const focus = entry.contains(document.activeElement) ? document.activeElement : null;
    return { code: code.value, name: name.value, qr, submitted, details: details.open,
      focus: focus === code ? "code" : focus === name ? "device-name" : focus === button ? "pair" : null,
      selection: focus === code || focus === name ? [focus.selectionStart, focus.selectionEnd] : null };
  };
}

async function start() {
  let handoff = await firstOpen().catch(() => undefined);
  if (!handoff) entry.remove();
  const crypto = import("./pkg/mesimon_web.js");
  const cryptoReady = crypto.then(({ default: init }) => init()).then(
    () => true,
    () => false,
  );
  const takeEntry = () => {
    const draft = handoff?.();
    handoff = undefined;
    return draft;
  };
  try {
    await loadApp(crypto, cryptoReady, takeEntry, !!handoff);
  } catch {
    // A module or stylesheet can fail before the app has drawn its own error.
    takeEntry();
    entry.remove();
    app.hidden = false;
    app.textContent = "Could not load Remote Control. Check your connection, then reload.";
  }
}

async function loadApp(crypto, cryptoReady, takeEntry, handoffActive) {
  const [{ Browser }, { Store }, { html, render }, { App }, { paintBar },
    { followViewport, guardPresses }] = await Promise.all([
    crypto,
    import("./store.js"),
    import("./html.js"),
    import("./shell.js"),
    import("./themes.js"),
    import("./viewport.js"),
    stylesheet("./style.css"),
  ]);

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
  store.kept = kept;

  followViewport();
  // Let CSS :active feedback paint under a touch on iOS Safari (T-1925).
  document.addEventListener("touchstart", () => {}, { passive: true });
  // A control acts only on a press that began on it (T-1900), once it has sat
  // still for 500 ms (T-1970): below. The page's first draw is its first screen
  // past starting and loading: a board, remembered or live, or the pairing page.
  const firstDraw = guardPresses(window, store);
  const undrawn = store.subscribe(() => {
    if (store.screen === "boot" || (store.screen === "shell" && !store.board)) return;
    undrawn();
    requestAnimationFrame(firstDraw);
  });
  store.resumeVisible = (ticket, started) => {
    if (matchMedia("(max-width: 700px)").matches && store.detailOpen) return false;
    const button = document.querySelector(`#tickets .ticket[data-id="${CSS.escape(ticket)}"]`);
    const card = button?.closest(".stopped") || (started && button);
    if (!card) return false;
    const list = card.closest("#tickets").getBoundingClientRect();
    const r = card.getBoundingClientRect();
    return r.height > 0 && r.top < list.bottom && r.bottom > list.top;
  };

  if (!handoffActive) render(html`<${App} store=${store} />`, app);

  addEventListener("hashchange", () => {
    const link = new URLSearchParams(location.hash.slice(1));
    if (handoffActive) return;
    if (link.has("pair")) store.pairFromLink(link.get("pair"));
    else if (link.has("board") || link.has("ticket")) {
      const wasDetail = store.detailOpen;
      const session = link.get("session") || undefined;
      history.replaceState(history.state, "", location.pathname + location.search);
      store.navigateTicket(link.get("board"), link.get("ticket"), { fromLink: true, wasDetail, session });
    }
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
  // Restored whole by the browser's back and forward: its sockets are gone (T-2087).
  addEventListener("pageshow", (event) => {
    if (event.persisted && !document.hidden) store.recheck(true);
  });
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
  navigator.serviceWorker?.addEventListener("message", (event) => {
    if (typeof event.data?.pushShown === "string") store.pushShown(event.data.pushShown);
  });
  try {
    if (!await cryptoReady) throw new Error("Browser module did not initialize");
    const saved = await device;
    if (!saved) throw new Error("Device storage did not open");
    const { storage } = saved;
    let { identity } = saved;
    if (!identity) {
      const crypto = new Browser();
      identity = { seed: crypto.seed(), boards: [] };
      crypto.free();
      await storage.save(identity);
    }
    const draft = takeEntry();
    reveal();
    const link = new URLSearchParams(location.hash.slice(1));
    if (draft?.qr && !location.hash) link.set("pair", draft.qr);
    const restored = store.boot(storage, identity, link);
    if (draft && store.screen === "pair") {
      store.deviceName = draft.name;
      if (draft.code !== store.pairCode) store.editPairCode(draft.code);
      if (draft.submitted) store.pair();
      else if (draft.focus) store.focus = draft.focus;
      store.emit();
      requestAnimationFrame(() => {
        const details = document.querySelector("#onboarding details");
        if (details && draft.details) details.open = true;
        if (draft.selection)
          document.getElementById(draft.focus)?.setSelectionRange(...draft.selection);
      });
    }
    await restored;
  } catch {
    // The pairing page carries the status line the failure is read from.
    store.screen = "pair";
    store.status =
      "Could not load the browser module or device storage. Check the deployment and browser storage permissions.";
    takeEntry();
    reveal();
    store.emit();
  }
  // Keep the worker's bulk install behind the foreground browser module.
  navigator.serviceWorker?.register("./sw.js").catch(() => {});

  function reveal() {
    if (!handoffActive) return;
    handoffActive = false;
    entry.remove();
    app.hidden = false;
    render(html`<${App} store=${store} />`, app);
  }
}

await start();
